use super::coalesce::{add_thinking, push_child_sub, push_trace_row};
use super::parse::{norm_ts, parse_prompt_id, task_ts};
use super::prompts::build_prompts;
use super::scope::{load_project_scope, load_task_scope, resolve_prompt_scope};
use super::{build_slice_traces, collect_agy_transcript, query_trace_logs, render_timeline, trace_json, Trace};
use crate::api::s;
use crate::{
    hive::{project_lead, Hive},
    http::{Req, Res},
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_TERM: usize = 32 * 1024;
type TimelineCacheKey = (usize, PathBuf, String, usize, i64);
struct TimelineCacheEntry { ver: u64, at: i64, etag: String, body: Arc<[u8]> }
static TIMELINE_CACHE: OnceLock<Mutex<HashMap<TimelineCacheKey, TimelineCacheEntry>>> = OnceLock::new();
static TIMELINE_BUILD_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
static TIMELINE_BUILD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub(super) static TIMELINE_BUILD_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn project_timeline_lock(hive: &Hive, slug_key: &str) -> Arc<Mutex<()>> {
    let lock_key = format!("{}|{}|{slug_key}", hive as *const Hive as usize, hive.state.display());
    let mut map = TIMELINE_BUILD_LOCKS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if map.len() > 256 { map.retain(|_, v| Arc::strong_count(v) > 1); }
    Arc::clone(map.entry(lock_key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

pub(in crate::api) fn handle_project_timeline(hive: &Hive, raw_slug: &str, req: &Req) -> Res {
    let slug = raw_slug.trim();
    if slug.is_empty() { return Res::err(400, "Project slug is required."); }
    let (limit, before_at, slug_key) = (req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0), slug.to_ascii_lowercase());
    let (key, cache) = ((hive as *const Hive as usize, hive.state.clone(), slug_key.clone(), limit, before_at), TIMELINE_CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    let serve = |ver: u64, wait_at: Option<i64>| -> Option<Res> {
        let et = format!("\"tl-{ver}-{slug_key}-{limit}-{before_at}\"");
        if crate::api::state::etag_matches(req, &et) { return Some(Res::new(304, "application/json", "").header("ETag", &et).header("Cache-Control", "no-cache")); }
        let g = cache.lock().ok()?;
        let h = g.get(&key).filter(|h| h.ver == ver || wait_at.is_some_and(|r| h.at >= r))?;
        Some(if crate::api::state::etag_matches(req, &h.etag) { Res::new(304, "application/json", "").header("ETag", &h.etag) } else { Res::new(200, "application/json", h.body.as_ref()).header("ETag", &h.etag) }.header("Cache-Control", "no-cache"))
    };
    if let Some(res) = serve(hive.state_ver(), None) { return res; }
    let (req_at, seq_before) = (crate::db::now(), TIMELINE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire));
    let slug_lock = project_timeline_lock(hive, &slug_key);
    let _g = slug_lock.lock().unwrap_or_else(|e| e.into_inner());
    let ver = hive.state_ver();
    if let Some(res) = serve(ver, (TIMELINE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire) != seq_before).then_some(req_at)) { return res; }
    let etag = format!("\"tl-{ver}-{slug_key}-{limit}-{before_at}\"");
    #[cfg(test)] TIMELINE_BUILD_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let body: Arc<[u8]> = Arc::from(serde_json::to_vec(&render_timeline(hive, &load_project_scope(hive, slug), limit, before_at)).unwrap_or_default());
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 64 { guard.retain(|_, v| v.ver == ver); if guard.len() >= 64 { guard.clear(); } }
        guard.insert(key, TimelineCacheEntry { ver, at: crate::db::now(), etag: etag.clone(), body: Arc::clone(&body) });
    }
    TIMELINE_BUILD_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release);
    Res::new(200, "application/json", body.as_ref()).header("ETag", &etag).header("Cache-Control", "no-cache")
}

pub(in crate::api) fn handle_task_timeline(hive: &Hive, tid: i64, req: &Req) -> Res {
    let Some(sc) = (tid > 0).then(|| load_task_scope(hive, tid)).flatten() else { return Res::err(404, "There is no such task."); };
    Res::json(&render_timeline(hive, &sc, req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}

pub(in crate::api) fn handle_prompt_trace(hive: &Hive, raw_id: &str, req: &Req) -> Res {
    let (raw, (kind, num_id)) = (raw_id.trim(), parse_prompt_id(raw_id.trim()));
    if num_id <= 0 { return Res::err(400, "Valid prompt id is required."); }
    let (q_tid, q_at, q_next) = (req.q("task_id").parse::<i64>().unwrap_or(0), norm_ts(req.q("at").parse::<i64>().unwrap_or(0)), norm_ts(req.q("next_at").parse::<i64>().unwrap_or(0)));
    let Some(sc) = (if q_tid > 0 { load_task_scope(hive, q_tid) } else if !req.q("project").trim().is_empty() { Some(load_project_scope(hive, req.q("project").trim())) } else { resolve_prompt_scope(hive, kind, num_id) }) else { return Res::err(404, "Prompt not found."); };
    let prompts = build_prompts(hive, &sc);
    let idx = prompts.iter().position(|p| p.id == raw).or_else(|| match kind {
        Some("req") => prompts.iter().position(|p| p.request_id == num_id),
        Some("log") => prompts.iter().position(|p| p.anchor_log_id == num_id),
        Some("task") => prompts.iter().position(|p| p.anchor_task_id == num_id || p.derived.iter().any(|&ti| sc.derived.get(ti).and_then(|t| t["id"].as_i64()) == Some(num_id))),
        _ => prompts.iter().position(|p| p.num_id == num_id || p.request_id == num_id || p.anchor_log_id == num_id || p.anchor_task_id == num_id),
    });
    let scope_working = sc.all_tasks.iter().any(|t| s(&t["status"]) == "working") || sc.child_subs.iter().any(|t| s(&t["status"]) == "working");
    if let Some(idx) = idx {
        return Res::json(&trace_json(&prompts[idx].id, build_slice_traces(hive, &sc, &prompts, &[idx], true).swap_remove(0), scope_working && idx + 1 == prompts.len()));
    }
    if q_at > 0 {
        let (end, rids, mut tr) = (if q_next > q_at { q_next } else { i64::MAX }, (!matches!(kind, Some("log" | "task" | "msg"))).then_some(num_id).into_iter().collect::<HashSet<i64>>(), Trace::default());
        for r in &query_trace_logs(hive, &sc, q_at.saturating_sub(5_000), end, &rids, true) {
            let (at, rid) = (norm_ts(r["at"].as_i64().unwrap_or(0)), r["request_id"].as_i64().unwrap_or(0));
            if (at >= q_at && at < end) || (rids.contains(&rid) && at < end) { push_trace_row(hive, &sc, &mut tr, r, true); }
        }
        for (_, at, txt, dur) in collect_agy_transcript(hive, &sc, Some((q_at.saturating_sub(600_000), end))).0 { if (q_at..end).contains(&at) { add_thinking(&mut tr, at, txt, dur); } }
        for ch in &sc.child_subs { if (q_at..end).contains(&task_ts(ch)) { push_child_sub(&mut tr, ch); } }
        return Res::json(&trace_json(raw, tr, scope_working && end == i64::MAX));
    }
    Res::err(404, "Prompt not found in timeline.")
}

pub(in crate::api) fn handle_project_terminal(hive: &Hive, raw_slug: &str, b: &Value) -> Res {
    let (slug, cmd) = (raw_slug.trim(), { let c = s(&b["cmd"]); if !c.trim().is_empty() { c } else { s(&b["command"]) } }.trim().to_string());
    if slug.is_empty() || cmd.is_empty() { return Res::err(400, "Project slug and command are required."); }
    let (canon, _, stored) = project_lead::project_aliases(hive, slug);
    let Some(dir) = (!stored.is_empty()).then(|| PathBuf::from(&stored)).filter(|d| d.is_dir()).or_else(|| hive.project_dir(&canon).ok().filter(|d| d.is_dir())).or_else(|| canon.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten()) else { return Res::err(400, "Project folder does not exist."); };
    let cwd = std::fs::canonicalize(&dir).unwrap_or(dir);
    let Ok(mut child) = Command::new("/bin/sh").args(["-lc", &cmd]).current_dir(&cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else { return Res::err(500, "Failed to start shell."); };
    let (so, se) = (child.stdout.take(), child.stderr.take());
    let t_out = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = so { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let t_err = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = se { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let (dl, mut code, mut tout) = (Instant::now() + Duration::from_secs(15), -1i32, false);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => { code = st.code().unwrap_or(-1); break; }
            Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); tout = true; break; }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let fmt = |mut v: Vec<u8>| { let tr = v.len() > MAX_TERM; if tr { v.truncate(MAX_TERM); } let mut t = String::from_utf8_lossy(&v).into_owned(); if tr { t.push_str("\n...[truncated]"); } t };
    let (stdout, mut stderr) = (fmt(t_out.join().unwrap_or_default()), fmt(t_err.join().unwrap_or_default()));
    if tout { if !stderr.is_empty() { stderr.push('\n'); } stderr.push_str("Command timed out after 15s."); }
    Res::json(&json!({"ok": !tout && code == 0, "exit_code": code, "stdout": stdout, "stderr": stderr, "cwd": cwd.to_string_lossy()}))
}
