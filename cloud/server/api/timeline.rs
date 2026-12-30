//! Prompt-centric Timeline, Historical Backfill Query, Per-Prompt Trace/Thinking, and Project Terminal API.
// @synthesis: replaced global-limit timeline scans and eager per-prompt git diff enrichment with indexed bounded project queries, response caching per state_ver, messages owner_steer/queued_owner recovery, clean wrapper unwrapping, paginated lazy trace summaries, and pure task-centric zero Lead prose replies
use super::s;
use crate::{args, hive::{project_lead, Hive}, http::{Req, Res}};
use hive_protocol::short;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::PathBuf, process::{Command, Stdio}, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};

const MAX_TERM: usize = 32 * 1024;
const TASK_COLS: &str = "t.id, coalesce(t.request_id,0) as request_id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.assignee,'agent') as assignee, coalesce(t.mode,'worker') as mode, case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')!='checklist' then 'idle' else t.status end as status, coalesce(t.agent_id,0) as agent_id, coalesce(a.role,'') as agent_role, coalesce(a.name,'') as agent_name, coalesce(a.status,'') as agent_status, coalesce(a.thread,'') as agent_thread, coalesce(a.model,'') as agent_model, coalesce(a.effort,'') as agent_effort, substr(coalesce(t.outcome,''),1,1024) as outcome, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, case when length(r.context)<=32768 and (instr(r.context,'parent_task_id')>0 or instr(r.context,'monitor_task')>0) then coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) else 0 end as parent_task_id, case when length(r.context)<=32768 and instr(r.context,'handoff_from')>0 then coalesce(json_extract(r.context,'$.handoff_from'), '') else '' end as handoff_from, case when length(r.context)<=32768 and instr(r.context,'target_tasks')>0 then coalesce(json_extract(r.context,'$.target_tasks'), '') else '' end as target_tasks, case when length(r.context)<=32768 and instr(r.context,'backing_task_id')>0 then coalesce(cast(json_extract(r.context,'$.backing_task_id') as integer), 0) else 0 end as backing_task_id";
const REQ_COLS: &str = "id, at, coalesce(node,'') as node, coalesce(agent,'') as agent, substr(coalesce(text,''),1,4000) as text, coalesce(status,'') as status, coalesce(project,'') as project, case when length(context)<=32768 and instr(context,'parent_task_id')>0 then coalesce(cast(json_extract(context,'$.parent_task_id') as integer),0) else 0 end as parent_task_id, case when length(context)<=32768 and instr(context,'monitor_task')>0 then coalesce(cast(json_extract(context,'$.monitor_task') as integer),0) else 0 end as monitor_task, case when length(context)<=32768 and instr(context,'backing_task_id')>0 then coalesce(cast(json_extract(context,'$.backing_task_id') as integer),0) else 0 end as backing_task_id, case when length(context)<=32768 and instr(context,'handoff_from')>0 then coalesce(json_extract(context,'$.handoff_from'),'') else '' end as handoff_from, case when length(context)<=32768 and instr(context,'\"internal\"')>0 then coalesce(cast(json_extract(context,'$.internal') as integer),0) else 0 end as is_internal, case when length(context)<=32768 and instr(context,'\"kind\"')>0 then coalesce(json_extract(context,'$.kind'),'') else '' end as ctx_kind, case when length(context)<=32768 and instr(context,'follows_up_task_id')>0 then coalesce(cast(json_extract(context,'$.follows_up_task_id') as integer),0) else 0 end as follows_up_task_id, case when length(context)<=32768 and instr(context,'\"attachments\"')>0 then coalesce(json_extract(context,'$.attachments'),'[]') when length(context)<=32768 and instr(context,'\"files\"')>0 then coalesce(json_extract(context,'$.files'),'[]') else '[]' end as ctx_attachments";
const TRACE_WHO_SQL: &str = "who in ('thinking','subagent','tool','tool-item','command','files','edit','read','file','search','error')";
const TRACE_TEXT_COMPACT_SQL: &str = "case when length(text)>4000 and substr(ltrim(text),1,1)='{' then json_object('id',coalesce(json_extract(text,'$.id'),json_extract(text,'$.item_id'),json_extract(text,'$.call_id'),''),'tool',coalesce(json_extract(text,'$.tool'),''),'kind',coalesce(json_extract(text,'$.kind'),''),'label',substr(coalesce(json_extract(text,'$.label'),''),1,240),'command',substr(coalesce(json_extract(text,'$.command'),''),1,240),'status',coalesce(json_extract(text,'$.status'),''),'name',substr(coalesce(json_extract(text,'$.name'),json_extract(text,'$.role'),json_extract(text,'$.title'),''),1,160),'task_id',coalesce(json_extract(text,'$.task_id'),0),'backing_task_id',coalesce(json_extract(text,'$.backing_task_id'),0),'parent_task_id',coalesce(json_extract(text,'$.parent_task_id'),0),'summary',substr(coalesce(json_extract(text,'$.summary'),''),1,240),'path',coalesce(json_extract(text,'$.path'),json_extract(text,'$.file'),json_extract(text,'$.file_path'),'')) else substr(text,1,4000) end as text";
const TRACE_TEXT_FULL_SQL: &str = "case when length(text)>16000 and substr(ltrim(text),1,1)='{' then json_object('id',coalesce(json_extract(text,'$.id'),json_extract(text,'$.item_id'),json_extract(text,'$.call_id'),''),'tool',coalesce(json_extract(text,'$.tool'),''),'kind',coalesce(json_extract(text,'$.kind'),''),'label',substr(coalesce(json_extract(text,'$.label'),''),1,240),'command',substr(coalesce(json_extract(text,'$.command'),''),1,400),'status',coalesce(json_extract(text,'$.status'),''),'name',substr(coalesce(json_extract(text,'$.name'),json_extract(text,'$.role'),json_extract(text,'$.title'),''),1,160),'task_id',coalesce(json_extract(text,'$.task_id'),0),'backing_task_id',coalesce(json_extract(text,'$.backing_task_id'),0),'parent_task_id',coalesce(json_extract(text,'$.parent_task_id'),0),'summary',substr(coalesce(json_extract(text,'$.summary'),''),1,240),'path',coalesce(json_extract(text,'$.path'),json_extract(text,'$.file'),json_extract(text,'$.file_path'),''),'output',substr(coalesce(json_extract(text,'$.output'),''),1,2000),'diff',substr(coalesce(json_extract(text,'$.diff'),''),1,2000)) else substr(text,1,16000) end as text";

type TimelineCacheKey = (usize, PathBuf, String, usize, i64);
struct TimelineCacheEntry { ver: u64, at: i64, etag: String, body: Arc<[u8]> }
static TIMELINE_CACHE: OnceLock<Mutex<HashMap<TimelineCacheKey, TimelineCacheEntry>>> = OnceLock::new();
static TIMELINE_BUILD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static TIMELINE_BUILD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
type AgyTxEntry = (u128, u64, Vec<(i64, String, i64)>, Vec<(i64, String)>);
static AGY_TX_CACHE: OnceLock<Mutex<HashMap<PathBuf, AgyTxEntry>>> = OnceLock::new();
#[cfg(test)]
static TIMELINE_BUILD_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Scope {
    project: String,
    project_dir: Option<PathBuf>,
    task_id: i64,
    lead_agent_id: i64,
    all_tasks: Vec<Value>,
    derived: Vec<Value>,
    child_subs: Vec<Value>,
    requests: Vec<Value>,
    prompt_logs: Vec<Value>,
    owner_messages: Vec<Value>,
    non_sub_aids: HashSet<i64>,
    non_sub_tids: HashSet<i64>,
    sub_tids: HashSet<i64>,
    proj_titles: HashMap<String, String>,
}
struct Prompt {
    id: String,
    num_id: i64,
    at: i64,
    text: String,
    clean_key: String,
    who: &'static str,
    sender_name: String,
    sender_project: String,
    sender_task_id: i64,
    followup_task_id: i64,
    followup_task_title: String,
    attachments: Vec<Value>,
    request_id: i64,
    anchor_log_id: i64,
    anchor_task_id: i64,
    derived: Vec<usize>,
}
#[derive(Default)]
struct Trace {
    thinking: Vec<(i64, String, i64)>,
    steps: Vec<Value>,
    step_idx: HashMap<String, usize>,
    sub_ord: Vec<String>,
    sub_map: HashMap<String, Value>,
    git_cache: HashMap<String, Option<(String, usize, usize)>>,
}

fn norm_ts(ts: i64) -> i64 {
    if ts > 1_000_000_000 && ts < 100_000_000_000 { ts * 1000 } else { ts }
}
fn parse_prompt_id(raw: &str) -> (Option<&str>, i64) {
    let t = raw.trim().strip_prefix("syn:").unwrap_or(raw.trim());
    if let Some((k, rest)) = t.rsplit_once(':') {
        return (match k { "req" | "log" | "task" | "msg" | "ext" => Some(k), "t" => Some("task"), _ => None }, rest.parse::<i64>().unwrap_or(0));
    }
    (None, t.parse::<i64>().unwrap_or(0))
}

pub(super) fn handle_project_timeline(hive: &Hive, raw_slug: &str, req: &Req) -> Res {
    let slug = raw_slug.trim();
    if slug.is_empty() { return Res::err(400, "Project slug is required."); }
    let (limit, before_at, slug_key) = (req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0), slug.to_ascii_lowercase());
    let (key, cache) = ((hive as *const Hive as usize, hive.state.clone(), slug_key.clone(), limit, before_at), TIMELINE_CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    let serve = |ver: u64, wait_at: Option<i64>| -> Option<Res> {
        let et = format!("\"tl-{ver}-{slug_key}-{limit}-{before_at}\"");
        if super::state::etag_matches(req, &et) { return Some(Res::new(304, "application/json", "").header("ETag", &et).header("Cache-Control", "no-cache")); }
        let g = cache.lock().ok()?;
        let h = g.get(&key).filter(|h| h.ver == ver || wait_at.is_some_and(|r| h.at >= r))?;
        Some(if super::state::etag_matches(req, &h.etag) { Res::new(304, "application/json", "").header("ETag", &h.etag) } else { Res::new(200, "application/json", h.body.as_ref()).header("ETag", &h.etag) }.header("Cache-Control", "no-cache"))
    };
    if let Some(res) = serve(hive.state_ver(), None) { return res; }
    let (req_at, seq_before) = (crate::db::now(), TIMELINE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire));
    let _g = TIMELINE_BUILD_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    let ver = hive.state_ver();
    if let Some(res) = serve(ver, (TIMELINE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire) != seq_before).then_some(req_at)) { return res; }
    let etag = format!("\"tl-{ver}-{slug_key}-{limit}-{before_at}\"");
    #[cfg(test)] TIMELINE_BUILD_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let body: Arc<[u8]> = Arc::from(serde_json::to_vec(&render_timeline(hive, &load_project_scope(hive, slug), limit, before_at)).unwrap_or_default());
    if let Ok(mut guard) = cache.lock() { if guard.len() >= 64 { guard.retain(|_, v| v.ver == ver); if guard.len() >= 64 { guard.clear(); } } guard.insert(key, TimelineCacheEntry { ver, at: crate::db::now(), etag: etag.clone(), body: Arc::clone(&body) }); }
    TIMELINE_BUILD_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release);
    Res::new(200, "application/json", body.as_ref()).header("ETag", &etag).header("Cache-Control", "no-cache")
}
pub(super) fn handle_task_timeline(hive: &Hive, tid: i64, req: &Req) -> Res {
    let Some(sc) = (tid > 0).then(|| load_task_scope(hive, tid)).flatten() else { return Res::err(404, "There is no such task."); };
    Res::json(&render_timeline(hive, &sc, req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}
pub(super) fn handle_prompt_trace(hive: &Hive, raw_id: &str, req: &Req) -> Res {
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
    if let Some(idx) = idx { return Res::json(&trace_json(&prompts[idx].id, build_slice_traces(hive, &sc, &prompts, &[idx], true).swap_remove(0), scope_working && idx + 1 == prompts.len())); }
    if q_at > 0 {
        let (end, rids, mut tr) = (if q_next > q_at { q_next } else { i64::MAX }, (!matches!(kind, Some("log" | "task" | "msg"))).then_some(num_id).into_iter().collect::<HashSet<i64>>(), Trace::default());
        for r in &query_trace_logs(hive, &sc, q_at.saturating_sub(5_000), end, &rids, true) { let (at, rid) = (norm_ts(r["at"].as_i64().unwrap_or(0)), r["request_id"].as_i64().unwrap_or(0)); if (at >= q_at && at < end) || (rids.contains(&rid) && at < end) { push_trace_row(hive, &sc, &mut tr, r, true); } }
        for (_, at, txt, dur) in collect_agy_transcript(hive, &sc, Some((q_at.saturating_sub(600_000), end))).0 { if (q_at..end).contains(&at) { add_thinking(&mut tr, at, txt, dur); } }
        for ch in &sc.child_subs { if (q_at..end).contains(&task_ts(ch)) { push_child_sub(&mut tr, ch); } }
        return Res::json(&trace_json(raw, tr, scope_working && end == i64::MAX));
    }
    Res::err(404, "Prompt not found in timeline.")
}
pub(super) fn handle_project_terminal(hive: &Hive, raw_slug: &str, b: &Value) -> Res {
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
    loop { match child.try_wait() { Ok(Some(st)) => { code = st.code().unwrap_or(-1); break; } Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); tout = true; break; } Ok(None) => std::thread::sleep(Duration::from_millis(25)), Err(_) => break } }
    let fmt = |mut v: Vec<u8>| { let tr = v.len() > MAX_TERM; if tr { v.truncate(MAX_TERM); } let mut t = String::from_utf8_lossy(&v).into_owned(); if tr { t.push_str("\n...[truncated]"); } t };
    let (stdout, mut stderr) = (fmt(t_out.join().unwrap_or_default()), fmt(t_err.join().unwrap_or_default()));
    if tout { if !stderr.is_empty() { stderr.push('\n'); } stderr.push_str("Command timed out after 15s."); }
    Res::json(&json!({"ok": !tout && code == 0, "exit_code": code, "stdout": stdout, "stderr": stderr, "cwd": cwd.to_string_lossy()}))
}

fn task_ts(t: &Value) -> i64 { norm_ts(t["at"].as_i64().filter(|&v| v > 0).unwrap_or_else(|| t["updated"].as_i64().unwrap_or(0))) }
fn is_sub(t: &Value) -> bool { t["parent_task_id"].as_i64().unwrap_or(0) > 0 || !s(&t["handoff_from"]).trim().is_empty() || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent" }
fn norm(raw: &str) -> String { raw.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase() }
fn fold_key(raw: &str) -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }
fn hash_id(txt: &str) -> Option<i64> { txt.trim_start().strip_prefix('#')?.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok().filter(|&n| n > 0) }
fn sql_quote(val: &str) -> String { format!("'{}'", val.replace('\'', "''")) }
fn join_i64(set: &HashSet<i64>) -> String { set.iter().filter(|&&n| n > 0).map(i64::to_string).collect::<Vec<_>>().join(",") }

fn strip_ids(raw: &str) -> String {
    let (b, mut out, mut i) = (raw.as_bytes(), String::with_capacity(raw.len()), 0);
    while i < b.len() {
        if b[i] == b'(' && i + 2 < b.len() && b[i + 1] == b'#' { let mut j = i + 2; while j < b.len() && (b[j].is_ascii_digit() || matches!(b[j], b',' | b' ' | b'#' | b'/')) { j += 1; } if j < b.len() && b[j] == b')' { i = j + 1; continue; } }
        if b[i] == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) { i += 1; while i < b.len() && b[i].is_ascii_digit() { i += 1; } continue; }
        let ch = raw[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c| matches!(c, ' ' | '-' | ':' | '(' | ')')).into()
}
fn is_img(p: &str) -> bool { let c = p.split('?').next().unwrap_or(p).split('#').next().unwrap_or(p).to_ascii_lowercase(); [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".svg"].iter().any(|e| c.ends_with(e)) }
fn is_hive_id_leaf(rest: &str) -> bool {
    let leaf = rest.trim_start_matches('/');
    let d = leaf.bytes().take_while(u8::is_ascii_digit).count();
    !leaf.is_empty() && !leaf.contains(['/', '\\']) && d > 0 && leaf.as_bytes().get(d) == Some(&b'-') && leaf.len() > d + 1
}
fn normalize_trace_path(raw: &str, project_dir: Option<&std::path::Path>) -> String {
    let p = raw.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\''));
    if p.is_empty() || p.starts_with("/api/files/") || p.starts_with("http://") || p.starts_with("https://") { return p.into(); }
    if let Some(r) = p.strip_prefix("api/files/").map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) { return format!("/api/files/{r}"); }
    let np = p.replace('\\', "/");
    if let Some(r) = np.strip_prefix("/var/lib/hive/files/").or_else(|| np.strip_prefix("var/lib/hive/files/")).or_else(|| np.strip_prefix(".config/hive/attachments/")).or_else(|| np.split_once("/.config/hive/attachments/").map(|(_, r)| r)).map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) {
        return format!("/api/files/{r}");
    }
    let rel = np.strip_prefix("./").unwrap_or(&np);
    if let Some(r) = rel.strip_prefix("attachments/").or_else(|| rel.strip_prefix("files/")).filter(|r| is_hive_id_leaf(r) && !project_dir.is_some_and(|d| d.join(rel).is_file())) {
        return format!("/api/files/{}", r.trim_start_matches('/'));
    }
    p.into()
}
fn file_url(raw: &str) -> String { normalize_trace_path(raw, None) }
fn normalize_trace_step_paths(obj: &mut Value, project_dir: Option<&std::path::Path>) {
    let mut api_leaf: Option<(String, String)> = None;
    for k in ["path", "file", "file_path"] {
        if let Some(raw) = obj.get(k).and_then(Value::as_str).map(str::to_string).filter(|r| !r.trim().is_empty()) {
            let np = normalize_trace_path(&raw, project_dir);
            if np != raw {
                if api_leaf.is_none() { if let Some(l) = np.strip_prefix("/api/files/") { api_leaf = Some((raw.trim().into(), l.into())); } }
                obj[k] = json!(np);
            }
        }
    }
    if let Some(arr) = obj.get_mut("changes").and_then(Value::as_array_mut) {
        for ch in arr.iter_mut() { for k in ["path", "file"] { if let Some(raw) = ch.get(k).and_then(Value::as_str).map(str::to_string).filter(|r| !r.trim().is_empty()) { let np = normalize_trace_path(&raw, project_dir); if np != raw { ch[k] = json!(np); } } } }
    }
    if !["path", "file", "file_path"].iter().any(|k| !s(&obj[*k]).trim().is_empty()) {
        let probe = { let l = s(&obj["label"]); if !l.trim().is_empty() { l } else { let tx = s(&obj["text"]); if tx.trim_start().starts_with('{') { String::new() } else { tx } } };
        if let Some((v, r)) = probe.trim().lines().next().unwrap_or("").trim().split_once(char::is_whitespace) {
            if matches!(v.to_ascii_lowercase().as_str(), "read" | "edit" | "write" | "patch" | "create" | "update" | "open" | "view" | "modified" | "edited" | "wrote") {
                let np = normalize_trace_path(r.trim(), project_dir);
                if let Some(l) = np.strip_prefix("/api/files/") { obj["path"] = json!(np); api_leaf = Some((r.trim().into(), l.into())); }
            }
        }
    }
    if let Some((raw_orig, leaf)) = api_leaf {
        if let Some(lbl) = obj.get("label").and_then(Value::as_str).map(str::to_string) {
            let (fa, ff) = (format!("attachments/{leaf}"), format!("files/{leaf}"));
            let pfx = [raw_orig.as_str(), fa.as_str(), ff.as_str()].into_iter().find_map(|sf| lbl.strip_suffix(sf)).filter(|p| !p.is_empty() && p.ends_with(char::is_whitespace)).map(str::to_string);
            if let Some(pfx) = pfx { obj["label"] = json!(format!("{pfx}{leaf}")); }
        }
    }
}
fn push_att(atts: &mut Vec<Value>, seen: &mut HashSet<String>, raw_p: &str, hint: &str) {
    let p = raw_p.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\'')); if p.is_empty() { return; }
    let u = file_url(p); let leaf = u.rsplit('/').next().unwrap_or(&u).split('?').next().unwrap_or(&u);
    if !seen.insert(leaf.to_ascii_lowercase()) { return; }
    let nm = if !hint.trim().is_empty() { hint.trim() } else { leaf };
    atts.push(json!({"name": nm, "path": u, "url": u, "is_image": is_img(&u) || is_img(nm)}));
}

/// Unwrap historical harness/client envelopes (`<pasted_content>`, `<!-- reply N -->` quoted replies,
/// `External agent ... sends on the owner's behalf:`, trailing `[System Vitals]`, `<system-reminder>`)
/// and reject pure system/internal notices so only real owner prompt text surfaces.
fn clean_owner_text(raw: &str) -> String {
    let mut t = raw.replace("\r\n", "\n").trim().to_string();
    if t.is_empty() { return String::new(); }
    // Drop pure non-owner Claude/Codex system payloads.
    let low0 = t.to_ascii_lowercase();
    if low0.starts_with("<cross-session-message")
        || low0.starts_with("<task-notification")
        || low0.starts_with("<local-command-")
        || low0.starts_with("<command-name>")
    {
        return String::new();
    }
    // Strip embedded <system-reminder>...</system-reminder> blocks.
    loop {
        let low = t.to_ascii_lowercase();
        let Some(st) = low.find("<system-reminder>") else { break };
        if let Some(en) = low[st..].find("</system-reminder>") {
            t.replace_range(st..st + en + "</system-reminder>".len(), "");
        } else {
            t.truncate(st);
            break;
        }
    }
    t = t.trim().to_string();
    // Unwrap <pasted_content ...>...</pasted_content> keeping the owner's actual pasted prompt.
    loop {
        let low = t.to_ascii_lowercase();
        let Some(st) = low.find("<pasted_content") else { break };
        let Some(gt) = t[st..].find('>') else { break };
        t.replace_range(st..st + gt + 1, "");
    }
    if t.to_ascii_lowercase().contains("</pasted_content>") {
        let mut out = String::with_capacity(t.len());
        let mut rest = t.as_str();
        while let Some(idx) = rest.to_ascii_lowercase().find("</pasted_content>") {
            out.push_str(&rest[..idx]);
            rest = &rest[idx + "</pasted_content>".len()..];
        }
        out.push_str(rest);
        t = out.trim().to_string();
    }
    // Unwrap Claude Desktop `<!-- reply N -->\n> quoted...\n\nactual owner reply`.
    if t.starts_with("<!-- reply ") {
        let mut lines = t.lines().peekable();
        lines.next();
        while let Some(l) = lines.peek() {
            let tr = l.trim();
            if tr.is_empty() || tr.starts_with('>') { lines.next(); } else { break; }
        }
        t = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    }
    // Reject external-agent envelopes (handled as attributed handoffs, never owner prompts).
    if t.starts_with("External agent ") && t.to_ascii_lowercase().contains("sends on the owner's behalf:") {
        return String::new();
    }
    // Strip trailing [System Vitals | ...] lines.
    if t.contains("[System Vitals") {
        t = t.lines().filter(|l| !l.trim_start().starts_with("[System Vitals")).collect::<Vec<_>>().join("\n").trim().to_string();
    }
    if t.is_empty() { return String::new(); }
    let low = t.to_ascii_lowercase();
    let trimmed_rec = low.trim_start_matches(|c: char| matches!(c, '*' | '[' | '_' | ' ' | '\t'));
    if trimmed_rec.starts_with("urgent recovery")
        || trimmed_rec.starts_with("recovery (")
        || is_chatter(&low)
        || [
            "hook check from the mac:",
            "watchdog:",
            "run a harness retrospective",
            "owner approved approval ",
            "owner already approved approval ",
            "owner ignored approval ",
            "approved approval ",
            "approved & running apr-",
            "ignored approval ",
            "rejected approval ",
        ].iter().any(|p| low.starts_with(p))
    {
        return String::new();
    }
    t
}

fn is_subagent_dispatch_text(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    low.starts_with("you own task #")
        || low.starts_with("you own **stage ")
        || low.starts_with("you are a hive specialist subagent")
        || low.starts_with("implement and verify task #")
        || low.starts_with("own and complete task #")
        || (low.starts_with("you are the ") && (low.contains(" specialist for ") || low.contains(" engineer owning task #")))
}

fn extract_followup(raw: &str, all_tasks: &[Value], anchor_tid: i64) -> (i64, String, String) {
    let (mut fu, mut kept) = (String::new(), Vec::new());
    for l in raw.lines() {
        let t = l.trim(); let low = t.to_ascii_lowercase();
        if fu.is_empty() {
            if let Some(r) = low.strip_prefix("> follow up on ").or_else(|| low.strip_prefix("follow up on ")) {
                let o = t[t.len() - r.len()..].trim().trim_matches(|c| matches!(c, '"' | '“' | '”' | '\'' | ' '));
                if !o.is_empty() { fu = o.into(); continue; }
            }
        }
        kept.push(l);
    }
    if fu.is_empty() { return (0, String::new(), raw.trim().into()); }
    let nf = norm(&strip_ids(&fu));
    let mut tid = all_tasks.iter().rev().find(|t| {
        let tt = norm(&strip_ids(&s(&t["title"])));
        !tt.is_empty() && (tt == nf || (nf.len() >= 14 && (tt.contains(&nf) || nf.contains(&tt))))
    }).and_then(|t| t["id"].as_i64()).unwrap_or(0);
    if tid == 0 && anchor_tid > 0 { tid = anchor_tid; }
    let ttl = all_tasks.iter().find(|t| t["id"].as_i64() == Some(tid)).map(|t| strip_ids(&s(&t["title"]))).filter(|x| !x.is_empty()).unwrap_or_else(|| strip_ids(&fu));
    let body = kept.join("\n").trim().to_string();
    (tid, ttl.clone(), if body.is_empty() { format!("Follow up on {ttl}") } else { body })
}
fn clean_body_atts(raw: &str, existing: Vec<Value>) -> (String, Vec<Value>) {
    let (mut atts, mut seen, mut lines, mut tags) = (Vec::new(), HashSet::new(), Vec::new(), Vec::new());
    for el in existing {
        if let Some(p) = el.as_str() { push_att(&mut atts, &mut seen, p, ""); }
        else if let Some(m) = el.as_object() { push_att(&mut atts, &mut seen, m.get("url").or_else(|| m.get("path")).and_then(Value::as_str).unwrap_or(""), m.get("name").or_else(|| m.get("title")).and_then(Value::as_str).unwrap_or("")); }
    }
    for l in raw.replace("\r\n", "\n").lines() {
        let t = l.trim();
        if let Some(r) = t.strip_prefix("Attachment:").or_else(|| t.strip_prefix("attachment:")) { push_att(&mut atts, &mut seen, r, ""); continue; }
        if t.starts_with("[Image ") && t.ends_with(']') { tags.push(lines.len()); lines.push(t.to_string()); continue; }
        let mut sl = l.to_string();
        while let Some(st) = sl.find("![") {
            let after = &sl[st + 2..]; let Some(mid) = after.find("](") else { break }; let rest = &after[mid + 2..]; let Some(end) = rest.find(')') else { break };
            let url = rest[..end].trim();
            if url.starts_with("/api/files/") || url.contains("/var/lib/hive/files/") || is_img(url) { push_att(&mut atts, &mut seen, url, &after[..mid]); sl.replace_range(st..st + 2 + mid + 2 + end + 1, ""); } else { break; }
        }
        let tr = sl.trim_end(); if !tr.is_empty() || !lines.last().is_some_and(String::is_empty) { lines.push(tr.to_string()); }
    }
    if !atts.is_empty() && !tags.is_empty() { let ds: HashSet<usize> = tags.into_iter().collect(); lines = lines.into_iter().enumerate().filter(|(i, _)| !ds.contains(i)).map(|(_, l)| l).collect(); }
    let mut paras: Vec<String> = Vec::new();
    for c in lines.join("\n").split("\n\n").map(str::trim).filter(|c| !c.is_empty()) { if !paras.last().is_some_and(|p| norm(p) == norm(c)) { paras.push(c.into()); } }
    (paras.join("\n\n").trim().into(), atts)
}
fn resolve_prompt_scope(hive: &Hive, kind: Option<&str>, id: i64) -> Option<Scope> {
    let pick = |p: &str, tid: i64, aid: i64| -> Option<Scope> {
        let c = project_lead::canonical_project_slug(hive, p);
        if project_lead::is_named_project(&c) { Some(load_project_scope(hive, &c)) }
        else if tid > 0 { load_task_scope(hive, tid) }
        else { load_task_scope(hive, (aid > 0).then(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).flatten()?) }
    };
    let by_req = || -> Option<Scope> {
        if let Some(t) = hive.db.get("select id, coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where request_id=? and status!='dropped' order by id asc limit 1", args!(id)) {
            return pick(&s(&t["p"]), t["id"].as_i64().unwrap_or(0), t["a"].as_i64().unwrap_or(0));
        }
        let r = hive.db.get("select coalesce(agent,'') as ag, coalesce(context,'{}') as ctx, coalesce(project,'') as proj from requests where id=?", args!(id))?;
        let aid = (!s(&r["ag"]).trim().is_empty()).then(|| hive.db.get("select id from agents where name=? order by id desc limit 1", args!(s(&r["ag"]))).and_then(|x| x["id"].as_i64())).flatten().unwrap_or(0);
        let p = if !s(&r["proj"]).trim().is_empty() { s(&r["proj"]) } else { s(&serde_json::from_str::<Value>(&s(&r["ctx"])).unwrap_or(json!({}))["project"]) };
        pick(&p, 0, aid)
    };
    let by_log = || -> Option<Scope> {
        let l = hive.db.get("select coalesce(task_id,0) as tid, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from log where id=?", args!(id))?;
        let (tid, aid, rid) = (l["tid"].as_i64().unwrap_or(0), l["aid"].as_i64().unwrap_or(0), l["rid"].as_i64().unwrap_or(0));
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(aid)); } }
        if rid > 0 && rid != id { if let Some(sc) = resolve_prompt_scope(hive, Some("req"), rid) { return Some(sc); } }
        pick("", 0, aid)
    };
    let by_msg = || -> Option<Scope> {
        let m = hive.db.get("select coalesce(to_task,0) as tt, coalesce(from_task,0) as ft, coalesce(to_agent,0) as ta from messages where id=?", args!(id))?;
        let tid = m["tt"].as_i64().filter(|&n| n > 0).or_else(|| m["ft"].as_i64().filter(|&n| n > 0)).unwrap_or(0);
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(0)); } }
        pick("", 0, m["ta"].as_i64().unwrap_or(0))
    };
    let by_task = || -> Option<Scope> { let t = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(id))?; pick(&s(&t["p"]), id, t["a"].as_i64().unwrap_or(0)) };
    match kind {
        Some("log") => by_log().or_else(by_req).or_else(by_task),
        Some("msg") => by_msg().or_else(by_log).or_else(by_task),
        Some("task") => by_task().or_else(by_req).or_else(by_log),
        _ => by_req().or_else(by_log).or_else(by_msg).or_else(by_task),
    }
}
fn matches_proj(raw: &str, keys: &HashSet<String>, paths: &[String]) -> bool {
    let t = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    if t.is_empty() { return false; }
    let has = |x: &str| keys.contains(x) || { let fk = fold_key(x); fk.len() >= 3 && keys.contains(&fk) };
    has(&t) || paths.iter().any(|p| t == *p || t.starts_with(&format!("{p}/"))) || t.contains('/').then(|| t.rsplit('/').next().unwrap_or("")).is_some_and(|b| !b.is_empty() && has(b))
}

fn load_project_scope(hive: &Hive, raw_slug: &str) -> Scope {
    let (canon, pt, pp) = project_lead::project_aliases(hive, raw_slug);
    let (mut keys, mut paths) = (HashSet::new(), Vec::new());
    for c in [raw_slug, canon.as_str(), pt.as_str()] {
        let t = c.trim();
        if !t.is_empty() {
            keys.insert(t.to_ascii_lowercase());
            let fk = fold_key(t);
            if fk.len() >= 3 { keys.insert(fk); }
        }
    }
    let mut add_p = |p: &str| {
        let t = p.trim().trim_end_matches('/').to_ascii_lowercase();
        if !t.is_empty() && !paths.contains(&t) {
            if let Some(b) = t.rsplit('/').next().filter(|x| !x.is_empty()) {
                keys.insert(b.into());
                let fk = fold_key(b);
                if fk.len() >= 3 { keys.insert(fk); }
            }
            paths.push(t);
        }
    };
    add_p(&pp);
    if let Ok(d) = hive.project_dir(&canon) { add_p(&d.to_string_lossy()); }
    if canon.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.as_deref() { add_p(&r.to_string_lossy()); } }
    for b in [&canon, &pt] {
        let t = b.trim();
        if !t.is_empty() && !t.contains('/') {
            add_p(&format!("/opt/{t}"));
            add_p(&format!("/home/ubuntu/{t}"));
        }
    }
    let (laid, ltid) = project_lead::resolve_project_lead(hive, &canon).unwrap_or((0, 0));

    // 1. Indexed lookup of ALL historical requests for this project (zero global limit truncation).
    let mut rmap: HashMap<i64, Value> = HashMap::new();
    let req_projs: Vec<String> = hive.db.all("select distinct project from requests where trim(coalesce(project,''))!=''", &[])
        .into_iter().map(|r| s(&r["project"])).filter(|p| matches_proj(p, &keys, &paths)).collect();
    if !req_projs.is_empty() {
        let in_p = req_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' and project in ({in_p})"), &[]) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }
    // Live fallback for newly inserted requests whose `project` column was not yet populated (uses `requests_project_at`).
    for r in hive.db.all(&format!("select {REQ_COLS}, case when length(context)<=32768 then coalesce(json_extract(context,'$.project'),'') else '' end as ctx_proj, case when length(context)<=32768 then coalesce(json_extract(context,'$.folder'),'') else '' end as ctx_folder from requests where (project is null or project='') and status!='dropped' and length(context)<=32768 and (instr(coalesce(context,''),'project')>0 or instr(coalesce(context,''),'folder')>0)"), &[]) {
        if matches_proj(&s(&r["ctx_proj"]), &keys, &paths) || matches_proj(&s(&r["ctx_folder"]), &keys, &paths) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }

    // 2. Indexed lookup of ALL project tasks via distinct matching `tasks.project` literals + lead agent + project requests.
    let task_projs: Vec<String> = hive.db.all("select distinct project from tasks where trim(coalesce(project,''))!=''", &[])
        .into_iter().map(|r| s(&r["project"])).filter(|p| matches_proj(p, &keys, &paths)).collect();
    let mut conds: Vec<String> = Vec::new();
    if !task_projs.is_empty() {
        let in_tp = task_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(",");
        conds.push(format!("t.project in ({in_tp})"));
    }
    if laid > 0 { conds.push(format!("(t.agent_id={laid} and trim(coalesce(t.project,''))='')")); }
    let init_rids: HashSet<i64> = rmap.keys().copied().collect();
    if !init_rids.is_empty() { conds.push(format!("t.request_id in ({})", join_i64(&init_rids))); }
    let mut tasks = if conds.is_empty() {
        Vec::new()
    } else {
        hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and ({}) order by t.id asc", conds.join(" or ")), &[])
    };
    // Also recover historical request_ids from dropped tasks belonging to this project (e.g., dropped-only projects like `pnp`).
    if !task_projs.is_empty() {
        let in_tp = task_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(",");
        let drop_rids: HashSet<i64> = hive.db.all(&format!("select distinct request_id from tasks where status='dropped' and request_id>0 and project in ({in_tp})"), &[])
            .into_iter().filter_map(|r| r["request_id"].as_i64().filter(|&n| n > 0 && !rmap.contains_key(&n))).collect();
        if !drop_rids.is_empty() {
            for r in hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' and id in ({})", join_i64(&drop_rids)), &[]) {
                if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
            }
        }
    }
    tasks.sort_by_key(|t| t["id"].as_i64().unwrap_or(0));
    finish_scope(hive, canon, ltid, laid, true, tasks, rmap.into_values().collect())
}
fn load_task_scope(hive: &Hive, tid: i64) -> Option<Scope> {
    let t = hive.db.get(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?"), args!(tid))?;
    let (aid, proj) = (t["agent_id"].as_i64().unwrap_or(0), project_lead::canonical_project_slug(hive, &s(&t["project"])));
    let tasks = if aid > 0 {
        hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and (t.agent_id=?1 or t.id=?2) order by t.id asc"), args!(aid, tid))
    } else { vec![t] };
    Some(finish_scope(hive, proj, tid, aid, false, tasks, vec![]))
}
fn finish_scope(hive: &Hive, project: String, task_id: i64, lead_agent_id: i64, is_project_scope: bool, all_tasks: Vec<Value>, extra_reqs: Vec<Value>) -> Scope {
    let (mut cand_aids, mut agent_in_proj, mut agent_names_by_id, mut non_sub_tids, mut sub_tids, mut all_rids, mut ck_a, mut wck, mut ck_rids) = (HashSet::new(), HashMap::<i64, usize>::new(), HashMap::<i64, String>::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    if lead_agent_id > 0 { cand_aids.insert(lead_agent_id); }
    for t in &all_tasks {
        let (tid, aid, rq) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0));
        if is_sub(t) {
            if tid > 0 { sub_tids.insert(tid); }
            continue;
        }
        if tid > 0 { non_sub_tids.insert(tid); }
        if aid > 0 {
            cand_aids.insert(aid);
            *agent_in_proj.entry(aid).or_insert(0) += 1;
            if !s(&t["agent_name"]).trim().is_empty() { agent_names_by_id.entry(aid).or_insert_with(|| s(&t["agent_name"])); }
        }
        if rq > 0 { all_rids.insert(rq); }
        if aid > 0 && s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" {
            ck_a.insert(aid);
            if rq > 0 { ck_rids.insert(rq); }
            if s(&t["status"]) == "working" { wck.insert(aid); }
        }
    }
    // Prevent cross-project prompt leakage: in project scope, only expand agent-wide logs/requests
    // for agents not owned as another project's lead AND with >=50% of their named-project tasks here.
    let non_sub_aids: HashSet<i64> = if is_project_scope && !cand_aids.is_empty() {
        let other_leads: HashSet<i64> = hive.db
            .all("select slug, coalesce(lead_agent_id,0) as laid from projects where coalesce(lead_agent_id,0)>0", &[])
            .into_iter()
            .filter(|r| !s(&r["slug"]).eq_ignore_ascii_case(&project))
            .filter_map(|r| r["laid"].as_i64().filter(|&n| n > 0))
            .collect();
        let mut tot_by_aid: HashMap<i64, usize> = HashMap::new();
        for r in hive.db.all(&format!("select agent_id, count(*) as n from tasks where status!='dropped' and trim(coalesce(project,''))!='' and agent_id in ({}) group by agent_id", join_i64(&cand_aids)), &[]) {
            tot_by_aid.insert(r["agent_id"].as_i64().unwrap_or(0), r["n"].as_u64().unwrap_or(0) as usize);
        }
        cand_aids.into_iter().filter(|&aid| {
            if other_leads.contains(&aid) { return false; }
            let in_p = agent_in_proj.get(&aid).copied().unwrap_or(0);
            let tot = tot_by_aid.get(&aid).copied().unwrap_or(in_p);
            tot == 0 || in_p * 2 >= tot
        }).collect()
    } else { cand_aids };
    let names: HashSet<String> = non_sub_aids.iter().filter_map(|aid| agent_names_by_id.get(aid).cloned()).collect();
    let (mut derived, mut child_subs, mut seen_ch) = (Vec::new(), Vec::new(), HashSet::new());
    let skip_life = |t: &Value| s(&t["title"]).starts_with("Index My Life (Incremental") || s(&t["agent_name"]).starts_with("Index My Life (Incremental");
    for t in &all_tasks {
        if skip_life(t) { continue; }
        let (tid, aid, rq, mode) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0), s(&t["mode"]));
        if is_sub(t) { if tid > 0 && seen_ch.insert(tid) { child_subs.push(t.clone()); } continue; }
        if s(&t["assignee"]) == "owner" || s(&t["quote"]) == "Imported session" { continue; }
        let is_root = aid > 0 && ((mode != "checklist" && rq > 0 && ck_rids.contains(&rq)) || (mode == "external" && s(&t["status"]) == "working" && wck.contains(&aid)) || (!matches!(mode.as_str(), "checklist" | "external") && ck_a.contains(&aid) && s(&t["outcome"]).trim().is_empty()));
        if !is_root { derived.push(t.clone()); }
    }
    if derived.is_empty() {
        for t in &all_tasks { if !is_sub(t) && !skip_life(t) && s(&t["assignee"]) != "owner" { derived.push(t.clone()); } }
    }
    let (tid_in, aid_in) = (join_i64(&non_sub_tids), join_i64(&non_sub_aids));
    if !tid_in.is_empty() {
        for ch in hive.db.all(&format!("select {TASK_COLS} from requests r join tasks t on t.request_id=r.id left join agents a on a.id=t.agent_id where length(r.context)<=32768 and (instr(r.context,'parent_task_id')>0 or instr(r.context,'monitor_task')>0) and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in ({tid_in}) and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' order by t.id desc limit 400"), &[]) {
            let cid = ch["id"].as_i64().unwrap_or(0);
            if cid > 0 && !non_sub_tids.contains(&cid) && seen_ch.insert(cid) {
                sub_tids.insert(cid);
                child_subs.push(ch);
            }
        }
    }
    child_subs.sort_by_key(|c| (task_ts(c), c["id"].as_i64().unwrap_or(0)));

    let mut rmap: HashMap<i64, Value> = extra_reqs.into_iter().filter_map(|r| Some((r["id"].as_i64().filter(|&n| n > 0)?, r))).collect();
    let miss_rids: HashSet<i64> = all_rids.iter().copied().filter(|id| !rmap.contains_key(id)).collect();
    if !miss_rids.is_empty() {
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where id in ({}) and status!='dropped'", join_i64(&miss_rids)), &[]) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }
    if !names.is_empty() {
        let in_an = names.iter().map(|n| sql_quote(n)).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where agent in ({in_an}) and status!='dropped'"), &[]) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }
    let mut requests: Vec<Value> = rmap.into_values().collect();
    requests.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));
    for r in &requests { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { all_rids.insert(id); } }

    // Fetch ONLY prompt/handoff log rows via compact exact-IN indexed queries (~11 owner/handoff
    // `who` strings) plus a tiny `log_who_id` range scan for `worker #*` (~400 rows DB-wide), avoiding N*M seeks.
    let mut prompt_whos: Vec<String> = vec!["owner".into(), "handoff".into()];
    for w in hive.db.all("select distinct who from log where who>='owner ' and who<'owner!'", &[]) {
        let sw = s(&w["who"]);
        if !sw.is_empty() && !prompt_whos.contains(&sw) { prompt_whos.push(sw); }
    }
    let who_in = prompt_whos.iter().map(|w| sql_quote(w)).collect::<Vec<_>>().join(",");
    let mut lmap: HashMap<i64, Value> = HashMap::new();
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    if !aid_in.is_empty() {
        put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where agent_id in ({aid_in}) and who in ({who_in}) order by id desc limit 1200"), &[]));
    }
    if !tid_in.is_empty() {
        put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where task_id in ({tid_in}) and who in ({who_in}) order by id desc limit 1200"), &[]));
    }
    if !all_rids.is_empty() {
        put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where request_id in ({}) and task_id=0 and who in ({who_in}) order by id desc limit 600", join_i64(&all_rids)), &[]));
    }
    if !aid_in.is_empty() || !tid_in.is_empty() {
        let mut wc = Vec::new();
        if !aid_in.is_empty() { wc.push(format!("agent_id in ({aid_in})")); }
        if !tid_in.is_empty() { wc.push(format!("task_id in ({tid_in})")); }
        put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where who>='worker #' and who<'worker $' and ({}) order by id desc limit 400", wc.join(" or ")), &[]));
    }
    let mut prompt_logs: Vec<Value> = lmap.into_values().collect();
    prompt_logs.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));

    // Fetch historical owner_steer & queued_owner messages targeting this project's non-subagent tasks or lead agent.
    let mut mmap: HashMap<i64, Value> = HashMap::new();
    let mut put_m = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { mmap.insert(id, r); } };
    if !tid_in.is_empty() {
        put_m(hive.db.all(&format!("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and to_task in ({tid_in})"), &[]));
        put_m(hive.db.all(&format!("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and from_task in ({tid_in})"), &[]));
    }
    if lead_agent_id > 0 && non_sub_aids.contains(&lead_agent_id) {
        put_m(hive.db.all("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and to_agent=?", args!(lead_agent_id)));
    }
    let mut owner_messages: Vec<Value> = mmap.into_values().collect();
    owner_messages.sort_by_key(|m| (norm_ts(m["at"].as_i64().unwrap_or(0)), m["id"].as_i64().unwrap_or(0)));

    let proj_titles = hive.db.all("select slug, coalesce(title,'') as title from projects", &[]).into_iter().map(|r| (s(&r["slug"]).to_ascii_lowercase(), s(&r["title"]))).collect();
    let (_, _, stored_dir) = project_lead::project_aliases(hive, &project);
    let project_dir = (!stored_dir.is_empty()).then(|| PathBuf::from(&stored_dir)).filter(|d| d.is_dir())
        .or_else(|| hive.project_dir(&project).ok().filter(|d| d.is_dir()))
        .or_else(|| project.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten());
    Scope { project, project_dir, task_id, lead_agent_id, all_tasks, derived, child_subs, requests, prompt_logs, owner_messages, non_sub_aids, non_sub_tids, sub_tids, proj_titles }
}

fn query_trace_logs(hive: &Hive, sc: &Scope, min_at: i64, end_at: i64, page_rids: &HashSet<i64>, full_payload: bool) -> Vec<Value> {
    let (mut lmap, aid_in, tid_in) = (HashMap::<i64, Value>::new(), join_i64(&sc.non_sub_aids), join_i64(&sc.non_sub_tids));
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    let text_sql = if full_payload { TRACE_TEXT_FULL_SQL } else { TRACE_TEXT_COMPACT_SQL };
    let tc = if min_at > 0 && end_at < i64::MAX { format!(" and at>={min_at} and at<{end_at}") } else if min_at > 0 { format!(" and at>={min_at}") } else { String::new() };
    let fetch = |w: &str, lim: usize| hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, {text_sql} from log where id in (select id from log where {w} order by id desc limit {lim})"), &[]);
    for (col, ids) in [("agent_id", aid_in.as_str()), ("task_id", tid_in.as_str())] {
        if ids.is_empty() { continue; }
        put(fetch(&format!("{col} in ({ids}) and {TRACE_WHO_SQL}{tc}"), 1200));
        if min_at > 0 { put(fetch(&format!("{col} in ({ids}) and who='subagent'"), 200)); }
    }
    if !page_rids.is_empty() { put(fetch(&format!("request_id in ({}) and {TRACE_WHO_SQL}{tc}", join_i64(page_rids)), 1200)); }
    let mut rows: Vec<Value> = lmap.into_values().collect();
    rows.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));
    rows
}

fn is_internal_req(r: &Value) -> bool {
    let n = s(&r["node"]).trim().to_ascii_lowercase();
    if n.starts_with("monitor:") || n.starts_with("vitals") || n.starts_with("worker:") || n.starts_with("scheduler")
        || matches!(n.as_str(), "monitor" | "system" | "manager" | "cron" | "scheduler" | "scheduler_notice" | "continuous" | "life_os")
    {
        return true;
    }
    if r["parent_task_id"].as_i64().unwrap_or(0) > 0
        || r["monitor_task"].as_i64().unwrap_or(0) > 0
        || r["backing_task_id"].as_i64().unwrap_or(0) > 0
        || !s(&r["handoff_from"]).trim().is_empty()
        || r["is_internal"].as_i64().unwrap_or(0) != 0
        || matches!(s(&r["ctx_kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal")
    {
        return true;
    }
    if n == "direct" && is_subagent_dispatch_text(&s(&r["text"])) { return true; }
    false
}
fn is_internal_who(who: &str) -> bool {
    let w = who.trim().to_ascii_lowercase();
    w == "orchestrator" || w == "scheduler" || w.starts_with("scheduler") || matches!(w.as_str(), "hive" | "hive-dependency" | "vitals" | "system")
}
fn is_chatter(low: &str) -> bool {
    if low.trim_start().starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(low) {
            if v["internal"] == true || matches!(s(&v["kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal") { return true; }
        }
    }
    ["routed to lead agent", "from hive ", "from hive-dependency", "from orchestrator", "from scheduler", "scheduler_notice", "ambient manager advisory:", "dropped prerequisite ", "session went idle with unfinished actionable tasks", "[handoff] dropped prerequisite ", "[scheduler]", "[wave progress]"].iter().any(|p| low.starts_with(p))
        || (low.contains("dropped prerequisite") && low.contains("automatically cleared"))
        || (low.contains("was automatically cleared from") && low.contains("reconcile autonomously"))
        || low.contains("[fact hop ")
        || low.contains("[handoff:fact ")
}
fn resolve_sender(hive: &Hive, sc: &Scope, t_memo: &mut HashMap<i64, Option<(String, String, String, String)>>, stid: i64, fb: &str) -> (String, String, i64) {
    if stid > 0 {
        let row = t_memo.entry(stid).or_insert_with(|| {
            sc.all_tasks.iter().chain(sc.child_subs.iter()).find(|t| t["id"].as_i64() == Some(stid)).map(|st| (s(&st["project"]), s(&st["title"]), s(&st["agent_role"]), s(&st["agent_name"])))
                .or_else(|| hive.db.get("select coalesce(t.project,'') as p, coalesce(t.title,'') as t, coalesce(a.role,'') as r, coalesce(a.name,'') as an from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(stid)).map(|st| (s(&st["p"]), s(&st["t"]), s(&st["r"]), s(&st["an"]))))
        }).clone();
        if let Some((rp, rt, rr, ran)) = row {
            let sp = { let l = rp.trim().to_ascii_lowercase(); if sc.proj_titles.contains_key(&l) { l } else { project_lead::canonical_project_slug(hive, &rp) } };
            let ct = strip_ids(&rt);
            let is_s = rr == "subagent" || (!sp.is_empty() && sp.eq_ignore_ascii_case(&sc.project));
            let pl = sc.proj_titles.get(&sp.to_ascii_lowercase()).filter(|t| !t.trim().is_empty()).cloned().unwrap_or_else(|| sp.clone());
            let nm = if is_s && !ct.is_empty() { short(&ct, 70) } else if !sp.is_empty() { format!("{pl} Lead") } else if !ct.is_empty() { short(&ct, 70) } else { short(&strip_ids(&ran), 60) };
            return (if nm.is_empty() { short(&strip_ids(fb), 70) } else { nm }, if is_s { String::new() } else { sp }, stid);
        }
    }
    let f = short(&strip_ids(fb), 70); (if f.is_empty() { "Lead Agent".into() } else { f }, String::new(), stid)
}
fn parse_from_prefix(hive: &Hive, sc: &Scope, tm: &mut HashMap<i64, Option<(String, String, String, String)>>, am: &mut HashMap<String, Option<(i64, String, String)>>, raw: &str) -> Option<(String, String, i64, String)> {
    let mut trimmed = raw.trim();
    loop {
        if let Some(r) = trimmed.strip_prefix("[agent]").or_else(|| trimmed.strip_prefix("[Agent]")).or_else(|| trimmed.strip_prefix("[owner]")).or_else(|| trimmed.strip_prefix("[handoff]")).or_else(|| trimmed.strip_prefix("[Handoff]")) { trimmed = r.trim_start(); continue; }
        break;
    }
    let mut lookup_ag = |name: &str| am.entry(name.to_string()).or_insert_with(|| hive.db.get("select t.id, coalesce(t.project,'') as p, coalesce(t.title,'') as title from agents a join tasks t on t.agent_id=a.id where a.name=? or a.thread=? order by t.id desc limit 1", args!(name.to_string(), name.trim_start_matches("antigravity:").to_string())).map(|r| (r["id"].as_i64().unwrap_or(0), s(&r["p"]), s(&r["title"])))).clone();
    if let Some(after_ext) = trimmed.strip_prefix("External agent ") {
        let low = after_ext.to_ascii_lowercase();
        if let Some(idx) = low.find("sends on the owner's behalf:") {
            let sender_raw = after_ext[..idx].trim();
            let mut body = after_ext[idx + "sends on the owner's behalf:".len()..].trim().to_string();
            if let Some(rest) = body.strip_prefix("Message Hive task #").or_else(|| body.strip_prefix("message hive task #")) { if let Some((_, after_colon)) = rest.split_once(':') { body = after_colon.trim().to_string(); } }
            if !body.is_empty() && !is_chatter(&body.to_ascii_lowercase()) {
                if !sender_raw.is_empty() { if let Some((rtid, rp, rtitle)) = lookup_ag(sender_raw) { let (sn, sp, tid) = resolve_sender(hive, sc, tm, rtid, &rtitle); return Some((sn, if !sp.is_empty() { sp } else { project_lead::canonical_project_slug(hive, &rp) }, tid, strip_ids(&body))); } }
                let fallback = if sender_raw.is_empty() { "External Agent".into() } else if sender_raw.starts_with("antigravity:") { "Hive Session".into() } else { short(&strip_ids(sender_raw), 60) };
                return Some((fallback, String::new(), 0, strip_ids(&body)));
            }
            return None;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Message Hive task #").or_else(|| trimmed.strip_prefix("message hive task #")) {
        if let Some((_, after_colon)) = rest.split_once(':') { let body = after_colon.trim().to_string(); return (!body.is_empty() && !is_chatter(&body.to_ascii_lowercase())).then(|| ("External Agent".into(), String::new(), 0, strip_ids(&body))); }
    }
    let (who, body) = trimmed.strip_prefix("[from ")?.split_once("]:")?;
    let (w, b) = (who.trim(), strip_ids(body.trim()));
    if w.is_empty() || is_internal_who(w) || is_chatter(&b.to_ascii_lowercase()) { return None; }
    if let Some((rtid, rp, rtitle)) = lookup_ag(w) {
        let (sn, sp, tid) = resolve_sender(hive, sc, tm, rtid, &rtitle);
        return Some((sn, if !sp.is_empty() { sp } else { project_lead::canonical_project_slug(hive, &rp) }, tid, b));
    }
    Some((if w.starts_with("antigravity:") { "Hive Session".into() } else { short(&strip_ids(w), 60) }, String::new(), 0, b))
}
fn is_subagent_lifecycle_notice(rest: &str) -> bool {
    let low = rest.trim().to_ascii_lowercase();
    low.starts_with("finished") || low.starts_with("paused (") || low.starts_with("paused —") || low.starts_with("paused -") || low.starts_with("is waiting for owner input:")
}
fn parse_handoff(hive: &Hive, sc: &Scope, tm: &mut HashMap<i64, Option<(String, String, String, String)>>, am: &mut HashMap<String, Option<(i64, String, String)>>, row: &Value) -> Option<(String, String, i64, String)> {
    let (who_raw, raw, low) = (s(&row["who"]), s(&row["text"]).trim().to_string(), s(&row["text"]).trim().to_ascii_lowercase());
    if raw.is_empty() || is_internal_who(&who_raw) || is_chatter(&low) { return None; }
    if let Some(h) = parse_from_prefix(hive, sc, tm, am, &raw) { return Some(h); }
    let who = who_raw.trim().to_ascii_lowercase();
    if who.starts_with("worker #") { let (sn, sp, tid) = resolve_sender(hive, sc, tm, hash_id(who.trim_start_matches("worker ")).unwrap_or(0), ""); return Some((sn, sp, tid, raw)); }
    if who == "handoff" || low.starts_with("[handoff]") || low.starts_with("from worker #") {
        let bt = raw.strip_prefix("[handoff]").or_else(|| raw.strip_prefix("[Handoff]")).unwrap_or(&raw).trim();
        if is_chatter(&bt.to_ascii_lowercase()) || (bt.starts_with('#') && bt.contains(" -> #")) { return None; }
        if let Some(a) = bt.strip_prefix("Subagent #").or_else(|| bt.strip_prefix("subagent #")) {
            let ids: String = a.chars().take_while(char::is_ascii_digit).collect();
            let (stid, mut rest, mut pn) = (ids.parse::<i64>().unwrap_or(0), a[ids.len()..].trim_start(), String::new());
            if rest.starts_with('(') {
                let (mut d, mut ei) = (0i32, None);
                for (i, ch) in rest.char_indices() { if ch == '(' { d += 1; } else if ch == ')' { d -= 1; if d == 0 { ei = Some(i); break; } } }
                if let Some(e) = ei { pn = rest[1..e].trim().into(); rest = rest[e + 1..].trim_start(); }
            }
            if is_subagent_lifecycle_notice(rest) { return None; }
            let (sn, sp, tid) = resolve_sender(hive, sc, tm, stid, &pn);
            let cb = rest.trim_start_matches(|c| matches!(c, ':' | '-' | ' ')).to_string();
            return Some((sn, sp, tid, if cb.is_empty() { bt.into() } else { cb }));
        }
        let stid = bt.split("worker #").nth(1).and_then(|x| x.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok()).unwrap_or(0);
        let (sn, sp, tid) = resolve_sender(hive, sc, tm, stid, "");
        return Some((sn, sp, tid, bt.into()));
    }
    None
}
fn compute_shared_rids(sc: &Scope, prompt_count: usize) -> HashSet<i64> {
    let (mut counts, mut shared) = (HashMap::<i64, usize>::new(), HashSet::new());
    for t in &sc.all_tasks {
        let rq = t["request_id"].as_i64().unwrap_or(0);
        if rq <= 0 { continue; }
        let c = counts.entry(rq).or_insert(0);
        *c += 1;
        if *c >= 2 || (prompt_count > 1 && matches!(s(&t["mode"]).as_str(), "checklist" | "external")) { shared.insert(rq); }
    }
    shared
}
fn rid_prompt_slot(ps: &[Prompt], shared_rids: &HashSet<i64>, rid: i64, at: i64) -> Option<usize> {
    if rid <= 0 { return None; }
    let pi = ps.iter().position(|p| p.request_id == rid)?;
    (!shared_rids.contains(&rid) || ps.get(pi + 1).is_none_or(|n| at < n.at)).then_some(pi)
}
fn ts_slot(ps: &[Prompt], at: i64, skew: i64) -> Option<usize> {
    ps.iter().enumerate().rev().find(|(_, p)| p.at <= at).or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= at + skew)).map(|(i, _)| i)
}

fn is_joined_task_titles(raw: &str, titles: &HashSet<String>) -> bool {
    let t = raw.trim();
    if titles.len() < 2 || t.is_empty() { return false; }
    for sep in ["; ", "\n", " · ", " | ", " / "] {
        if !t.contains(sep) { continue; }
        let parts: Vec<String> = t.split(sep).map(|p| norm(p.trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' ')))).filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 && parts.iter().all(|p| titles.contains(p)) { return true; }
    }
    false
}

fn build_prompts(hive: &Hive, sc: &Scope) -> Vec<Prompt> {
    let mut ps: Vec<Prompt> = Vec::new();
    let (mut by_rid, mut by_key): (HashMap<i64, usize>, HashMap<String, Vec<usize>>) = (HashMap::new(), HashMap::new());
    let mut merge = |c: Prompt| {
        let mut hit = (c.request_id > 0).then(|| by_rid.get(&c.request_id).copied()).flatten().filter(|&i| ps[i].who == c.who);
        if hit.is_none() && !c.clean_key.is_empty() {
            if let Some(idxs) = by_key.get(&c.clean_key) {
                hit = idxs.iter().copied().rev().find(|&i| ps[i].who == c.who && (ps[i].at - c.at).abs() <= 600_000);
            }
        }
        if hit.is_none() && c.clean_key.len() >= 24 {
            hit = ps.iter().enumerate().rev().find(|(_, p)| {
                p.who == c.who && (p.at - c.at).abs() <= 600_000 && p.clean_key.len() >= 24 && (p.clean_key.contains(&c.clean_key) || c.clean_key.contains(&p.clean_key))
            }).map(|(i, _)| i);
        }
        if let Some(idx) = hit {
            let ex = &mut ps[idx];
            if c.at > 0 && (ex.at == 0 || c.at < ex.at) { ex.at = c.at; }
            if ex.anchor_log_id == 0 { ex.anchor_log_id = c.anchor_log_id; }
            if ex.anchor_task_id == 0 { ex.anchor_task_id = c.anchor_task_id; }
            if ex.request_id == 0 && c.request_id > 0 { ex.request_id = c.request_id; ex.id = format!("req:{}", c.request_id); ex.num_id = c.request_id; by_rid.insert(c.request_id, idx); }
            if ex.followup_task_id == 0 && c.followup_task_id > 0 { ex.followup_task_id = c.followup_task_id; ex.followup_task_title = c.followup_task_title; }
            let mut seen: HashSet<String> = ex.attachments.iter().filter_map(|a| a["url"].as_str().or_else(|| a["path"].as_str())).map(|u| u.rsplit('/').next().unwrap_or(u).to_ascii_lowercase()).collect();
            for a in c.attachments { let u = s(&a["url"]); if seen.insert(u.rsplit('/').next().unwrap_or(&u).to_ascii_lowercase()) { ex.attachments.push(a); } }
            if c.text.len() > ex.text.len() && !c.text.contains("Attachment:") { ex.text = c.text; ex.clean_key = norm(&ex.text); by_key.entry(ex.clean_key.clone()).or_default().push(idx); }
            return;
        }
        let mut c = c;
        if c.clean_key.is_empty() { c.clean_key = norm(&c.text); }
        let idx = ps.len();
        if c.request_id > 0 { by_rid.entry(c.request_id).or_insert(idx); }
        if !c.clean_key.is_empty() { by_key.entry(c.clean_key.clone()).or_default().push(idx); }
        ps.push(c);
    };
    let mk = |id: String, num_id: i64, at: i64, text: String, who: &'static str, sn: String, sp: String, stid: i64, fuid: i64, fut: String, atts: Vec<Value>, rid: i64, lid: i64, tid: i64| Prompt {
        id, num_id, at: norm_ts(at), clean_key: norm(&text), text, who, sender_name: sn, sender_project: sp, sender_task_id: stid,
        followup_task_id: fuid, followup_task_title: fut, attachments: atts, request_id: rid, anchor_log_id: lid, anchor_task_id: tid, derived: vec![],
    };

    let derived_titles: HashSet<String> = sc.derived.iter().map(|d| norm(&s(&d["title"]))).filter(|x| !x.is_empty()).collect();
    let (mut tm, mut am) = (HashMap::new(), HashMap::new());
    // 1. Historical & live requests.
    for r in &sc.requests {
        if is_internal_req(r) { continue; }
        let (rid, at, raw) = (r["id"].as_i64().unwrap_or(0), norm_ts(r["at"].as_i64().unwrap_or(0)), s(&r["text"]).trim().to_string());
        if rid <= 0 || raw.is_empty() { continue; }
        let ca = serde_json::from_str::<Value>(&s(&r["ctx_attachments"])).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw) {
            let (cb, atts) = clean_body_atts(&body, ca);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("req:{rid}"), rid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, 0, 0)); }
            continue;
        }
        let cleaned = clean_owner_text(&raw);
        if cleaned.is_empty() && ca.is_empty() { continue; }
        let (fuid, fut, nf) = extract_followup(&cleaned, &sc.all_tasks, r["follows_up_task_id"].as_i64().unwrap_or(0));
        let (cb, atts) = clean_body_atts(&nf, ca);
        if cb.is_empty() && atts.is_empty() { continue; }
        merge(mk(format!("req:{rid}"), rid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, 0, 0));
    }

    // 2. Historical & live owner / handoff log rows (excluding subagent dispatch logs).
    for row in &sc.prompt_logs {
        let (who, lid, at, tid, rid) = (s(&row["who"]), row["id"].as_i64().unwrap_or(0), norm_ts(row["at"].as_i64().unwrap_or(0)), row["task_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
        if is_internal_who(&who) || who == "agent" { continue; }
        if who == "owner" || who.starts_with("owner ") {
            if tid > 0 && sc.sub_tids.contains(&tid) { continue; }
            let raw = s(&row["text"]).trim().to_string();
            if raw.is_empty() { continue; }
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("log:{lid}"), lid) };
            if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw) {
                let (cb, atts) = clean_body_atts(&body, vec![]);
                if !cb.is_empty() || !atts.is_empty() { merge(mk(pid, nid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid)); }
                continue;
            }
            if is_subagent_dispatch_text(&raw) { continue; }
            let cleaned = clean_owner_text(&raw);
            if cleaned.is_empty() || (rid == 0 && is_joined_task_titles(&cleaned, &derived_titles)) { continue; }
            let (fuid, fut, nf) = extract_followup(&cleaned, &sc.all_tasks, tid);
            let (cb, atts) = clean_body_atts(&nf, vec![]);
            if cb.is_empty() && atts.is_empty() { continue; }
            merge(mk(pid, nid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, lid, tid));
        } else if let Some((sn, sp, stid, body)) = parse_handoff(hive, sc, &mut tm, &mut am, row) {
            let (cb, atts) = clean_body_atts(&body, vec![]);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("log:{lid}"), lid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid)); }
        }
    }

    // 3. Historical owner_steer & queued_owner messages (recovers prompts never written to requests/log).
    for m in &sc.owner_messages {
        let (mid, at, raw) = (m["id"].as_i64().unwrap_or(0), norm_ts(m["at"].as_i64().unwrap_or(0)), s(&m["text"]).trim().to_string());
        let anchor_tid = m["to_task"].as_i64().filter(|&n| n > 0).or_else(|| m["from_task"].as_i64().filter(|&n| n > 0)).unwrap_or(0);
        if mid <= 0 || raw.is_empty() || (anchor_tid > 0 && sc.sub_tids.contains(&anchor_tid)) { continue; }
        if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw) {
            let (cb, atts) = clean_body_atts(&body, vec![]);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("msg:{mid}"), mid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, 0, 0, anchor_tid)); }
            continue;
        }
        if is_subagent_dispatch_text(&raw) { continue; }
        let cleaned = clean_owner_text(&raw);
        if cleaned.is_empty() { continue; }
        let (fuid, fut, nf) = extract_followup(&cleaned, &sc.all_tasks, anchor_tid);
        let (cb, atts) = clean_body_atts(&nf, vec![]);
        if cb.is_empty() && atts.is_empty() { continue; }
        merge(mk(format!("msg:{mid}"), mid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, 0, 0, anchor_tid));
    }

    drop(merge);
    if !ps.iter().any(|p| p.who == "owner") {
        for (i, (_, at, txt)) in collect_agy_transcript(hive, sc, None).1.into_iter().enumerate() {
            ps.push(mk(format!("ext:{}", i + 1), (i + 1) as i64, at, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], 0, 0, 0));
        }
    }

    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    let (shared_rids, had_real_prompts) = (compute_shared_rids(sc, ps.len()), !ps.is_empty());
    let mut owner_by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in ps.iter().enumerate() { if p.who == "owner" && !p.clean_key.is_empty() { owner_by_key.entry(p.clean_key.clone()).or_default().push(i); } }

    // 4. Link derived tasks to their actual owning prompt (O(1) exact key lookup + 24h-bounded substring fallback).
    for (ti, t) in sc.derived.iter().enumerate() {
        let (rid, tid, tat, rqt, mode) = (t["request_id"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0), task_ts(t), s(&t["quote"]).trim().to_string(), s(&t["mode"]));
        let cleaned_qt = if rqt == "Imported session" { String::new() } else { clean_owner_text(&rqt) };
        let (cqt, _) = clean_body_atts(&extract_followup(&cleaned_qt, &sc.all_tasks, 0).2, vec![]);
        let nq = norm(&cqt);
        let hit = (!nq.is_empty()).then(|| {
            owner_by_key.get(&nq).and_then(|idxs| idxs.iter().copied().min_by_key(|&i| (u8::from(ps[i].at > tat + 15_000), (ps[i].at - tat).abs())))
                .or_else(|| (nq.len() >= 14).then(|| ps.iter().enumerate()
                    .filter(|(_, p)| p.who == "owner" && (ps.len() <= 120 || (p.at - tat).abs() <= 86_400_000) && p.clean_key.len() >= 14 && (p.clean_key.contains(&nq) || nq.contains(&p.clean_key)))
                    .min_by_key(|(_, p)| (u8::from(p.at > tat + 15_000), (p.at - tat).abs())).map(|(i, _)| i)).flatten())
        }).flatten()
            .or_else(|| rid_prompt_slot(&ps, &shared_rids, rid, tat))
            .or_else(|| ps.iter().enumerate().rev().find(|(i, p)| p.who == "owner" && p.at <= tat && tat < ps.get(i + 1).map_or(i64::MAX, |n| n.at)).map(|(i, _)| i))
            .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.who == "owner" && p.at <= tat + 5_000).map(|(i, _)| i))
            .or_else(|| (tid > 0).then(|| ps.iter().enumerate().rev().find(|(_, p)| p.anchor_task_id == tid && p.followup_task_id != tid).map(|(i, _)| i)).flatten())
            .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= tat).map(|(i, _)| i))
            .or_else(|| ps.iter().position(|p| p.who == "owner"))
            .or_else(|| had_real_prompts.then_some(0));
        if let Some(pi) = hit {
            ps[pi].derived.push(ti);
        } else if !had_real_prompts && mode != "checklist" && !is_joined_task_titles(&cqt, &derived_titles) && !is_joined_task_titles(&rqt, &derived_titles) {
            let txt = if !cqt.is_empty() { cqt } else { let tl = s(&t["title"]).trim().to_string(); if tl.is_empty() { "Task".into() } else { tl } };
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("task:{tid}"), tid) };
            let mut p = mk(pid, nid, tat, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], rid, 0, tid);
            p.derived.push(ti);
            ps.push(p);
        }
    }

    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    ps
}

fn add_thinking(tr: &mut Trace, at: i64, raw: String, dur_ms: i64) {
    let txt = raw.trim().to_string(); if txt.is_empty() || tr.thinking.len() >= 60 { return; }
    let nt = norm(&txt); if !tr.thinking.iter().any(|(t, x, _)| (*t - at).abs() <= 5_000 && norm(x) == nt) { tr.thinking.push((at, short(&txt, 1600), dur_ms.max(0))); }
}
fn clean_sub_name(raw: &str) -> String { let c = strip_ids(raw); if c.is_empty() || c.eq_ignore_ascii_case("subagent") || c.eq_ignore_ascii_case("agent") { String::new() } else { short(&c, 120) } }
fn norm_sub_st(raw: &str) -> &'static str { match raw.trim().to_ascii_lowercase().as_str() { "" | "working" | "running" | "active" | "in_progress" | "inprogress" => "working", "done" | "completed" | "complete" => "done", "error" | "failed" => "error", "needs" | "paused" => "needs", _ => "other" } }
fn canon_sub_key(id: &str, tid: i64) -> String { if tid > 0 { format!("task:{tid}") } else { let t = id.trim(); t.strip_prefix("task:").or_else(|| t.strip_prefix("task-")).unwrap_or(t).parse::<i64>().ok().filter(|&n| n > 0).map_or_else(|| t.into(), |n| format!("task:{n}")) } }
fn upsert_trace_subagent(tr: &mut Trace, entry: Value, db_auth: bool) {
    let (e_id, e_tid, e_nm, e_st) = (s(&entry["id"]), entry["task_id"].as_i64().unwrap_or(0), clean_sub_name(&s(&entry["name"])), norm_sub_st(&s(&entry["status"])));
    let (ec, enk, is_syn) = (canon_sub_key(&e_id, e_tid), norm(&e_nm), |id: &str| id.trim().is_empty() || ["sub-", "s-", "toolu_", "call_", "ext-"].iter().any(|p| id.trim().starts_with(p)));
    let Some(pos) = tr.sub_ord.iter().position(|k| tr.sub_map.get(k).is_some_and(|ex| { let (x_id, x_tid, x_nm) = (s(&ex["id"]), ex["task_id"].as_i64().unwrap_or(0), clean_sub_name(&s(&ex["name"]))); k == &ec || (!e_id.is_empty() && x_id == e_id) || (!ec.is_empty() && canon_sub_key(&x_id, x_tid) == ec) || (e_tid > 0 && x_tid == e_tid) || (!enk.is_empty() && !x_nm.is_empty() && norm(&x_nm) == enk && (norm_sub_st(&s(&ex["status"])) == e_st || x_tid == 0 || e_tid == 0)) })) else { let k = if ec.is_empty() { format!("sub-{}", tr.sub_ord.len()) } else { ec }; if !tr.sub_map.contains_key(&k) { tr.sub_ord.push(k.clone()); } tr.sub_map.insert(k, entry); return; };
    let old_k = tr.sub_ord[pos].clone(); let mut ex = tr.sub_map.remove(&old_k).unwrap_or_else(|| json!({}));
    let (x_id, x_tid, x_upd, e_upd) = (s(&ex["id"]), ex["task_id"].as_i64().unwrap_or(0), ex["updated"].as_i64().unwrap_or(0), entry["updated"].as_i64().unwrap_or(0));
    let (mtid, p_nid) = (if e_tid > 0 { e_tid } else { x_tid }, (e_tid > 0 && x_tid == 0) || (e_tid > 0 && x_tid == e_tid && e_id == e_tid.to_string()) || (!is_syn(&e_id) && is_syn(&x_id)));
    let mid = if p_nid && !e_id.is_empty() { e_id } else if !x_id.is_empty() { x_id } else { e_id };
    if clean_sub_name(&s(&ex["name"])).is_empty() || (!e_nm.is_empty() && e_upd >= x_upd && s(&entry["name"]).len() > s(&ex["name"]).len()) { ex["name"] = entry["name"].clone(); }
    let p_st = db_auth || e_upd > x_upd || (e_upd == x_upd && norm_sub_st(&s(&ex["status"])) == "working" && e_st != "working") || (s(&ex["status"]).is_empty() && !s(&entry["status"]).is_empty());
    if p_st { if !s(&entry["status"]).is_empty() { ex["status"] = entry["status"].clone(); }; if e_upd > 0 { ex["updated"] = json!(e_upd); } }
    for f in ["model", "effort"] { if s(&ex[f]).trim().is_empty() && !s(&entry[f]).trim().is_empty() { ex[f] = entry[f].clone(); } }
    for f in ["summary", "activity"] { let (xs, es) = (s(&ex[f]), s(&entry[f])); if !es.trim().is_empty() && (xs.trim().is_empty() || (p_st && es.len() >= xs.len())) { ex[f] = json!(es); } }
    ex["id"] = json!(mid.clone()); ex["task_id"] = json!(mtid); let fk = { let nk = canon_sub_key(&mid, mtid); if nk.is_empty() { old_k } else { nk } }; tr.sub_ord[pos] = fk.clone(); tr.sub_map.insert(fk, ex);
}
fn push_child_sub(tr: &mut Trace, ch: &Value) {
    let cid = ch["id"].as_i64().unwrap_or(0); if cid <= 0 { return; }
    let nm = { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { let a = clean_sub_name(&s(&ch["agent_name"])); if !a.is_empty() { a } else { "Worker".into() } } };
    let sum = short({ let p = s(&ch["progress"]); if !p.trim().is_empty() { p } else { s(&ch["outcome"]) } }.trim(), 240);
    upsert_trace_subagent(tr, json!({"id": cid.to_string(), "name": nm, "status": s(&ch["status"]), "task_id": cid, "model": s(&ch["agent_model"]), "effort": s(&ch["agent_effort"]), "summary": sum, "activity": sum, "updated": norm_ts(ch["updated"].as_i64().unwrap_or_else(|| task_ts(ch)))}), true);
}
fn is_bookkeeping_step(tool: &str, label: &str, text: &str) -> bool {
    let (tl, ll, tx) = (tool.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase(), text.trim().to_ascii_lowercase());
    const TOOLS: &[&str] = &["add_tasks", "start_tasks", "end_tasks", "task_status", "report_progress"];
    let is_tool = |v: &str| TOOLS.iter().any(|k| v == *k || ['_', ':', '.'].iter().any(|sep| v.ends_with(&format!("{sep}{k}"))));
    let l0 = ll.split([' ', '(']).next().unwrap_or("");
    is_tool(&tl) || is_tool(l0) || matches!(tl.as_str(), "progress" | "update_steps" | "update_focus")
        || ["created task:", "start_tasks", "add_tasks", "end_tasks", "task_status", "report_progress", "progress working", "progress open", "progress done", "progress needs", "progress waiting", "progress idle", "started #"].iter().any(|p| ll.starts_with(p) || tx.starts_with(p))
}
fn is_running_step_status(st: &str) -> bool { matches!(st.trim().to_ascii_lowercase().as_str(), "running" | "working" | "in_progress" | "inprogress" | "pending" | "started") }
fn step_kind_bucket(v: &Value) -> &'static str {
    let (w, k, t) = (s(&v["who"]).to_ascii_lowercase(), s(&v["kind"]).to_ascii_lowercase(), s(&v["tool"]).to_ascii_lowercase());
    let l = t.rsplit([':', '/', '.']).next().unwrap_or(&t);
    if w == "command" || matches!(k.as_str(), "cmd" | "command") || matches!(l, "run_command" | "bash" | "shell" | "exec" | "mac_shell" | "vm_shell" | "windows_shell") { "cmd" }
    else if matches!(w.as_str(), "files" | "edit") || k == "edit" || l.contains("edit") || l.contains("write") || l.contains("patch") { "edit" }
    else if w == "search" || k == "search" || l.contains("grep") || l.contains("search") { "search" }
    else if matches!(w.as_str(), "read" | "file") || k == "read" || l.starts_with("read") || l.starts_with("view") { "read" } else { "other" }
}
fn step_match_label(v: &Value) -> String {
    let raw = [s(&v["label"]), s(&v["command"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_else(|| { let t = s(&v["text"]); if s(&v["who"]) == "command" { t.lines().next().unwrap_or("").into() } else { t } });
    let mut n = norm(&raw);
    while let Some(r) = n.strip_prefix("$ ").or_else(|| n.strip_prefix("ran ")).or_else(|| n.strip_prefix("exec ")) { n = r.trim_start().into(); }
    n
}
fn step_labels_match(a: &str, b: &str) -> bool {
    fn se(r: &str) -> (&str, bool) { let t = r.trim_end(); t.strip_suffix("...").map(|p| (p.trim_end(), true)).or_else(|| t.strip_suffix('…').map(|p| (p.trim_end(), true))).unwrap_or((t, false)) }
    if a.is_empty() || b.is_empty() { return false; }
    if a == b { return true; }
    let ((sa, ea), (sb, eb)) = (se(a), se(b));
    if !sa.is_empty() && sa == sb { return true; }
    let (sh, ell, lg) = if sa.len() <= sb.len() { (sa, ea, sb) } else { (sb, eb, sa) };
    let body = ["read ", "edited ", "wrote ", "created ", "patched ", "searched ", "web search: ", "browsed "].iter().find_map(|p| sh.strip_prefix(p)).unwrap_or(sh).trim();
    ((ell && body.chars().count() >= 24) || body.chars().count() >= 80) && lg.starts_with(sh)
}
fn prefer_fuller_str(prev: &str, next: &str) -> bool { let (p, n) = (prev.trim(), next.trim()); if n.is_empty() { false } else if p.is_empty() { true } else { let (pe, ne) = (p.ends_with("...") || p.ends_with('…'), n.ends_with("...") || n.ends_with('…')); (pe && !ne) || (pe == ne && n.chars().count() >= p.chars().count()) } }
fn settle_stale_running_steps(steps: &mut [Value], live: bool) {
    let tail = if live { steps.iter().rposition(|st| !is_running_step_status(&s(&st["status"]))).map_or(0, |i| i + 1) } else { steps.len() };
    for st in &mut steps[..tail] { if is_running_step_status(&s(&st["status"])) { st["status"] = json!("completed"); } }
}
fn push_trace_row(hive: &Hive, sc: &Scope, tr: &mut Trace, row: &Value, enrich_git: bool) {
    let who = s(&row["who"]);
    if is_internal_who(&who) || who == "owner" || who.starts_with("owner ") || who == "agent" || who == "handoff" || who.starts_with("worker #") { return; }
    let (at, txt) = (norm_ts(row["at"].as_i64().unwrap_or(0)), s(&row["text"]));
    if who == "thinking" { add_thinking(tr, at, txt, 0); return; }
    if who == "subagent" {
        if let Ok(o) = serde_json::from_str::<Value>(&txt) {
            let (sid, stid) = ({ let id = s(&o["id"]); if !id.is_empty() { id } else { format!("sub-{}", row["id"].as_i64().unwrap_or(0)) } }, o["task_id"].as_i64().unwrap_or(0));
            let mut nm = [s(&o["name"]), s(&o["role"]), s(&o["title"])].into_iter().map(|x| clean_sub_name(&x)).find(|x| !x.is_empty()).unwrap_or_default();
            if nm.is_empty() && stid > 0 { nm = sc.child_subs.iter().chain(sc.all_tasks.iter()).find(|t| t["id"].as_i64() == Some(stid)).map(|t| clean_sub_name(&s(&t["title"]))).filter(|x| !x.is_empty()).or_else(|| hive.db.get("select coalesce(title,'') as t from tasks where id=?", args!(stid)).map(|r| clean_sub_name(&s(&r["t"])))).unwrap_or_default(); }
            if nm.is_empty() { let sh = clean_sub_name(&s(&o["summary"])); if !sh.is_empty() { nm = short(&sh, 60); } }
            let sum = short(s(&o["summary"]).trim(), 240);
            let raw_st = if s(&o["status"]).is_empty() { "working".into() } else { s(&o["status"]) };
            let eff_st = if stid == 0 && norm_sub_st(&raw_st) == "working" && at > 0 && crate::db::now().saturating_sub(at) >= 120_000 { "done".into() } else { raw_st };
            upsert_trace_subagent(tr, json!({"id": sid, "name": if nm.is_empty() { "Subagent".into() } else { nm }, "status": eff_st, "task_id": stid, "model": s(&o["model"]), "effort": s(&o["effort"]), "summary": sum, "activity": sum, "updated": at}), false);
        }
        return;
    }
    if matches!(who.as_str(), "tool" | "tool-item" | "command" | "files" | "edit" | "read" | "file" | "search" | "error") {
        let mut obj = json!({"id": row["id"].as_i64().unwrap_or(0), "at": at, "who": who, "text": txt});
        let mut ext_id = String::new();
        if txt.trim_start().starts_with('{') {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&txt) {
                for ik in ["item_id", "call_id", "step_id", "id"] {
                    if let Some(v) = m.get(ik) { let sv = v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())).unwrap_or_default(); if !sv.trim().is_empty() { ext_id = sv; break; } }
                }
                for k in ["tool", "kind", "label", "path", "file", "file_path", "command", "output", "status", "added", "removed", "diff", "duration_ms", "changes"] { if let Some(v) = m.get(k) { obj[k] = v.clone(); } }
                if s(&obj["command"]).trim().is_empty() { if let Some(cmd) = ["arguments", "args"].iter().filter_map(|ak| m.get(*ak)?.as_object()).find_map(|am| ["command", "CommandLine", "cmd", "toolSummary"].iter().filter_map(|k| am.get(*k)?.as_str()).find(|v| !v.trim().is_empty())) { obj["command"] = json!(cmd.trim()); } }
                if !["path", "file", "file_path"].iter().any(|k| !s(&obj[*k]).trim().is_empty()) {
                    if let Some(raw) = ["arguments", "args"].iter().filter_map(|ak| m.get(*ak)?.as_object()).find_map(|am| ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "target_file"].iter().filter_map(|k| am.get(*k)?.as_str()).find(|v| !v.trim().is_empty())) {
                        let np = normalize_trace_path(raw, sc.project_dir.as_deref());
                        if np != raw.trim() { obj["path"] = json!(np); }
                    }
                }
            }
        }
        normalize_trace_step_paths(&mut obj, sc.project_dir.as_deref());
        let (tl, lbl) = (s(&obj["tool"]), { let l = s(&obj["label"]); if !l.is_empty() { l } else { s(&obj["command"]) } });
        if is_bookkeeping_step(&tl, &lbl, &txt) { return; }
        if enrich_git {
            crate::hive::catchup_view::enrich_step_edit_fields(sc.project_dir.as_deref(), &mut obj, &mut tr.git_cache);
            normalize_trace_step_paths(&mut obj, sc.project_dir.as_deref());
        }
        let (cur_lbl, cur_bucket) = (step_match_label(&obj), step_kind_bucket(&obj));
        let mut hit = (!ext_id.is_empty()).then(|| tr.step_idx.get(&format!("id:{ext_id}")).copied()).flatten();
        if hit.is_none() && !cur_lbl.is_empty() {
            hit = tr.steps.iter().rposition(|prev| {
                let (pb, pl) = (step_kind_bucket(prev), step_match_label(prev));
                let kind_ok = pb == cur_bucket || pb == "other" || cur_bucket == "other";
                kind_ok && step_labels_match(&pl, &cur_lbl) && (is_running_step_status(&s(&prev["status"])) || (at - prev["at"].as_i64().unwrap_or(0)).abs() <= 15_000)
            });
        }
        if let Some(idx) = hit {
            if let Some(prev) = tr.steps.get_mut(idx) {
                let (prev_at, prev_run, next_st, pa, pr) = (prev["at"].as_i64().unwrap_or(at), is_running_step_status(&s(&prev["status"])), s(&obj["status"]), prev["added"].as_u64().unwrap_or(0), prev["removed"].as_u64().unwrap_or(0));
                if let (Some(pm), Some(nm)) = (prev.as_object_mut(), obj.as_object()) {
                    for (k, v) in nm {
                        if v.is_null() || v.as_str() == Some("") { continue; }
                        if !matches!(k.as_str(), "label" | "command") || prefer_fuller_str(pm.get(k).and_then(Value::as_str).unwrap_or(""), v.as_str().unwrap_or("")) { pm.insert(k.clone(), v.clone()); }
                    }
                    if prev_run && next_st.is_empty() { pm.insert("status".into(), json!("completed")); }
                    if pa > pm.get("added").and_then(Value::as_u64).unwrap_or(0) { pm.insert("added".into(), json!(pa)); }
                    if pr > pm.get("removed").and_then(Value::as_u64).unwrap_or(0) { pm.insert("removed".into(), json!(pr)); }
                    pm.insert("at".into(), json!(prev_at));
                }
            }
            if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
            return;
        }
        if tr.steps.len() >= 120 { return; }
        let idx = tr.steps.len();
        tr.steps.push(obj);
        if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
    }
}
fn parse_iso_ms(raw: &str) -> i64 {
    let b = raw.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' { return 0; }
    let p = |r: std::ops::Range<usize>| std::str::from_utf8(&b[r]).ok()?.parse::<i64>().ok();
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (p(0..4), p(5..7), p(8..10), p(11..13), p(14..16), p(17..19)) else { return 0; };
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (if y >= 0 { y } else { y - 399 } / 400, y - (if y >= 0 { y } else { y - 399 } / 400) * 400);
    ((era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 719469) * 86400 + h * 3600 + mi * 60 + se) * 1000
}
type AgyTranscript = (Vec<(String, i64, String, i64)>, Vec<(String, i64, String)>);
fn collect_agy_transcript(hive: &Hive, sc: &Scope, window: Option<(i64, i64)>) -> AgyTranscript {
    let mut threads: HashSet<String> = HashSet::new();
    for t in &sc.all_tasks {
        if let Some((w_min, w_max)) = window {
            let t_at = task_ts(t);
            let t_upd = norm_ts(t["updated"].as_i64().unwrap_or(0)).max(t_at);
            if t_upd > 0 && t_upd < w_min { continue; }
            if w_max < i64::MAX && t_at > w_max + 600_000 { continue; }
        }
        let th = s(&t["agent_thread"]).trim().to_string(); if !th.is_empty() { threads.insert(th); }
        if let Some(rest) = s(&t["agent_name"]).strip_prefix("antigravity:") { if !rest.trim().is_empty() { threads.insert(rest.trim().to_string()); } }
    }
    if threads.is_empty() { return (vec![], vec![]); }
    let mut roots: Vec<PathBuf> = vec![hive.state.join(".gemini/antigravity-cli/brain"), hive.state.join(".gemini/antigravity/brain")];
    if let Ok(home) = std::env::var("HOME") { let hb = PathBuf::from(home); roots.push(hb.join(".gemini/antigravity-cli/brain")); roots.push(hb.join(".gemini/antigravity/brain")); }
    let (mut thoughts, mut inputs, tx_cache) = (Vec::new(), Vec::new(), AGY_TX_CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    for tid in threads.into_iter().take(12) {
        for r in &roots {
            let ld = r.join(&tid).join(".system_generated/logs");
            let Some(p) = [ld.join("transcript_full.jsonl"), ld.join("transcript.jsonl")].into_iter().find(|c| c.is_file()) else { continue };
            let Ok(meta) = std::fs::metadata(&p) else { continue };
            let (mt, fl, cp) = (meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), meta.len(), std::fs::canonicalize(&p).unwrap_or(p));
            if let Some((cth, cin)) = tx_cache.lock().ok().and_then(|g| g.get(&cp).filter(|e| e.0 == mt && e.1 == fl).map(|e| (e.2.clone(), e.3.clone()))) { thoughts.extend(cth.into_iter().map(|(a, t, d)| (tid.clone(), a, t, d))); inputs.extend(cin.into_iter().map(|(a, s)| (tid.clone(), a, s))); break; }
            let Ok(mut f) = std::fs::File::open(&cp) else { continue };
            if fl > 1_048_576 { let _ = f.seek(SeekFrom::Start(fl - 1_048_576)); }
            let (mut fth, mut fin, mut prev_at) = (Vec::new(), Vec::new(), 0i64);
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let at = norm_ts(v["at"].as_i64().filter(|&n| n > 0).unwrap_or_else(|| parse_iso_ms(&s(&v["created_at"]))));
                if s(&v["type"]) == "USER_INPUT" { let raw = s(&v["content"]); let cleaned = clean_owner_text(raw.split("<USER_REQUEST>").nth(1).and_then(|x| x.split("</USER_REQUEST>").next()).unwrap_or(&raw).trim()); if !cleaned.is_empty() { fin.push((at, short(&cleaned, 1600))); } }
                let th = s(&v["thinking"]);
                if !th.trim().is_empty() { let dur = v["duration_ms"].as_i64().or_else(|| v["thinking_duration_ms"].as_i64()).filter(|&d| d > 0).unwrap_or_else(|| if prev_at > 0 && at > prev_at && at - prev_at <= 600_000 { at - prev_at } else { 0 }); fth.push((at, th, dur)); }
                if at > 0 { prev_at = at; }
            }
            thoughts.extend(fth.iter().map(|(a, t, d)| (tid.clone(), *a, t.clone(), *d))); inputs.extend(fin.iter().map(|(a, s)| (tid.clone(), *a, s.clone())));
            if let Ok(mut g) = tx_cache.lock() { if g.len() >= 64 { g.clear(); } g.insert(cp, (mt, fl, fth, fin)); }
            break;
        }
    }
    (thoughts, inputs)
}
fn extract_hash_task_ids(raw: &str) -> Vec<i64> { raw.match_indices('#').filter(|&(i, _)| i == 0 || (!raw.as_bytes()[i - 1].is_ascii_alphanumeric() && !matches!(raw.as_bytes()[i - 1], b'/' | b'&'))).filter_map(|(i, _)| hash_id(&raw[i..])).collect() }
fn parse_i64_list(val: &Value) -> Vec<i64> { match val { Value::Number(n) => n.as_i64().filter(|&v| v > 0).into_iter().collect(), Value::Array(a) => a.iter().filter_map(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|&n| n > 0).collect(), Value::String(st) => serde_json::from_str::<Value>(st.trim()).ok().filter(|v| !v.is_string()).map_or_else(|| st.split(|c: char| !c.is_ascii_digit()).filter_map(|t| t.parse::<i64>().ok()).filter(|&n| n > 0).collect(), |v| parse_i64_list(&v)), _ => vec![] } }
fn sub_prompt_slot(ps: &[Prompt], tid_map: &HashMap<i64, usize>, shared_rids: &HashSet<i64>, dtids: &[i64], texts: &[String], fb_tid: i64, rid: i64, at: i64) -> Option<usize> { dtids.iter().copied().filter(|&t| t > 0).find_map(|t| tid_map.get(&t).copied()).or_else(|| texts.iter().flat_map(|tx| extract_hash_task_ids(tx)).find_map(|t| tid_map.get(&t).copied())).or_else(|| (fb_tid > 0).then(|| tid_map.get(&fb_tid).copied()).flatten()).or_else(|| rid_prompt_slot(ps, shared_rids, rid, at)).or_else(|| ts_slot(ps, at, 2_000)) }
fn build_slice_traces(hive: &Hive, sc: &Scope, ps: &[Prompt], slice: &[usize], enrich_git: bool) -> Vec<Trace> {
    let mut trs: Vec<Trace> = (0..slice.len()).map(|_| Trace::default()).collect(); if slice.is_empty() || ps.is_empty() { return trs; }
    let idx_to_pos: HashMap<usize, usize> = slice.iter().enumerate().map(|(pos, &pi)| (pi, pos)).collect();
    let (min_at, end_at, page_rids) = (slice.iter().filter_map(|&pi| (ps[pi].at > 0).then_some(ps[pi].at)).min().unwrap_or(0), slice.last().and_then(|&last| ps.get(last + 1).map(|n| n.at)).unwrap_or(i64::MAX), slice.iter().filter_map(|&pi| (ps[pi].request_id > 0).then_some(ps[pi].request_id)).collect::<HashSet<i64>>());
    let (shared_rids, mut tid_map) = (compute_shared_rids(sc, ps.len()), HashMap::new());
    for (pi, p) in ps.iter().enumerate() { for &ti in &p.derived { if let Some(tid) = sc.derived.get(ti).and_then(|t| t["id"].as_i64()).filter(|&n| n > 0) { tid_map.entry(tid).or_insert(pi); } } }
    for (pi, p) in ps.iter().enumerate() { if p.anchor_task_id > 0 && p.followup_task_id != p.anchor_task_id { tid_map.entry(p.anchor_task_id).or_insert(pi); } }
    let child_by_id: HashMap<i64, &Value> = sc.child_subs.iter().filter_map(|c| c["id"].as_i64().filter(|&n| n > 0).map(|id| (id, c))).collect();
    let slot = |at: i64, rid: i64| rid_prompt_slot(ps, &shared_rids, rid, at).or_else(|| ts_slot(ps, at, 2_000)).and_then(|pi| idx_to_pos.get(&pi).copied());
    for r in &query_trace_logs(hive, sc, min_at.saturating_sub(5_000), end_at, &page_rids, enrich_git) {
        if s(&r["who"]) == "subagent" {
            let Ok(o) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let (stid, ch) = (o["task_id"].as_i64().unwrap_or(0), o["task_id"].as_i64().filter(|&n| n > 0).and_then(|id| child_by_id.get(&id).copied()));
            let mut dtids: Vec<i64> = [stid, o["backing_task_id"].as_i64().unwrap_or(0), o["parent_task_id"].as_i64().unwrap_or(0)].into_iter().chain(["target_task_ids", "target_tasks", "target_task_id"].into_iter().flat_map(|k| parse_i64_list(&o[k]))).collect();
            if let Some(c) = ch { dtids.extend([c["backing_task_id"].as_i64().unwrap_or(0), c["parent_task_id"].as_i64().unwrap_or(0)]); dtids.extend(parse_i64_list(&c["target_tasks"])); }
            let mut txts: Vec<String> = ["prompt", "name", "title", "summary", "activity"].into_iter().map(|k| s(&o[k])).collect();
            if let Some(c) = ch { txts.extend(["quote", "title", "progress", "outcome"].into_iter().map(|k| s(&c[k]))); }
            if let Some(pos) = sub_prompt_slot(ps, &tid_map, &shared_rids, &dtids, &txts, r["task_id"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0), norm_ts(r["at"].as_i64().unwrap_or(0))).and_then(|pi| idx_to_pos.get(&pi).copied()) { push_trace_row(hive, sc, &mut trs[pos], r, enrich_git); }
        } else if let Some(pos) = slot(norm_ts(r["at"].as_i64().unwrap_or(0)), r["request_id"].as_i64().unwrap_or(0)) { push_trace_row(hive, sc, &mut trs[pos], r, enrich_git); }
    }
    for (_, at, txt, dur) in collect_agy_transcript(hive, sc, (min_at > 0).then_some((min_at.saturating_sub(600_000), end_at))).0 { if let Some(pos) = slot(at, 0) { add_thinking(&mut trs[pos], at, txt, dur); } }
    for ch in &sc.child_subs {
        let mut dtids = vec![ch["backing_task_id"].as_i64().unwrap_or(0), ch["parent_task_id"].as_i64().unwrap_or(0), ch["id"].as_i64().unwrap_or(0)]; dtids.extend(parse_i64_list(&ch["target_tasks"]));
        let txts: Vec<String> = ["quote", "title", "progress", "outcome"].into_iter().map(|k| s(&ch[k])).collect();
        if let Some(pos) = sub_prompt_slot(ps, &tid_map, &shared_rids, &dtids, &txts, 0, ch["request_id"].as_i64().unwrap_or(0), task_ts(ch)).and_then(|pi| idx_to_pos.get(&pi).copied()) { push_child_sub(&mut trs[pos], ch); }
    }
    trs
}
fn trace_json(prompt_id: &str, mut tr: Trace, allow_tail_running: bool) -> Value {
    tr.thinking.sort_by_key(|(at, _, _)| *at);
    settle_stale_running_steps(&mut tr.steps, allow_tail_running);
    let thinking: Vec<Value> = tr.thinking.into_iter().map(|(at, text, duration_ms)| json!({"at": at, "text": text, "duration_ms": duration_ms})).collect();
    let subagents: Vec<Value> = tr.sub_ord.into_iter().filter_map(|k| tr.sub_map.remove(&k)).collect();
    json!({"prompt_id": prompt_id, "thinking": thinking, "steps": tr.steps, "subagents": subagents})
}
fn render_timeline(hive: &Hive, sc: &Scope, limit: usize, before_at: i64) -> Value {
    let (ps, mut sub_by_target) = (build_prompts(hive, sc), HashMap::<i64, (String, String)>::new());
    let total_prompts = ps.len();
    let elig: Vec<usize> = ps.iter().enumerate().filter(|(_, p)| before_at <= 0 || p.at < before_at).map(|(i, _)| i).collect();
    let (has_more, slice) = (elig.len() > limit, &elig[elig.len().saturating_sub(limit)..]);
    let next_before_at = slice.first().map(|&i| ps[i].at).unwrap_or(0);
    // Compute lightweight trace summaries ONLY for the paginated slice (zero git subprocesses).
    let trs = build_slice_traces(hive, sc, &ps, slice, false);
    let derived_tids: HashSet<i64> = sc.derived.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
    let mut unbound_working: Vec<&Value> = Vec::new();
    for ch in &sc.child_subs {
        if s(&ch["status"]) == "working" {
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { clean_sub_name(&s(&ch["agent_name"])) } });
            let bt = ch["backing_task_id"].as_i64().unwrap_or(0);
            let primary = if bt > 0 { Some(bt) } else { parse_i64_list(&ch["target_tasks"]).into_iter().next().or_else(|| ch["parent_task_id"].as_i64().filter(|&n| n > 0 && derived_tids.contains(&n))) };
            if let Some(tid) = primary.filter(|t| derived_tids.contains(t)) { sub_by_target.entry(tid).or_insert((cid.to_string(), nm)); } else { unbound_working.push(ch); }
        }
    }
    if !unbound_working.is_empty() {
        let mut cands: Vec<Value> = sc.derived.iter().filter(|t| { let tid = t["id"].as_i64().unwrap_or(0); tid > 0 && s(&t["mode"]) == "checklist" && matches!(s(&t["status"]).as_str(), "open" | "queued" | "idle" | "working") && !matches!(s(&t["progress"]).trim(), "Paused by owner." | "Parked for later") && !sub_by_target.contains_key(&tid) }).cloned().collect();
        for ch in unbound_working {
            let Some(ck_tid) = Hive::pick_best_checklist_for_subagent(&s(&ch["title"]), &s(&ch["quote"]), ch["request_id"].as_i64().unwrap_or(0), &cands) else { break };
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { clean_sub_name(&s(&ch["agent_name"])) } });
            sub_by_target.entry(ck_tid).or_insert((cid.to_string(), nm));
            cands.retain(|c| c["id"].as_i64() != Some(ck_tid));
        }
    }
    let ts_now = crate::db::now();
    let prompts: Vec<Value> = slice.iter().enumerate().map(|(pos, &i)| {
        let (p, tr) = (&ps[i], &trs[pos]);
        let tasks: Vec<Value> = p.derived.iter().filter_map(|&ti| sc.derived.get(ti)).map(|t| {
            let (tid, mut st) = (t["id"].as_i64().unwrap_or(0), s(&t["status"]));
            let (sid, snm) = sub_by_target.get(&tid).cloned().unwrap_or_default();
            if !sid.is_empty() && matches!(st.as_str(), "open" | "queued" | "idle") { st = "working".into(); }
            else if st == "working" && sid.is_empty() && s(&t["mode"]) == "checklist" && !hive.has_active_checklist_subagent(tid, ts_now) && (hive.is_pure_lead_agent(t["agent_id"].as_i64().unwrap_or(0)) || s(&t["agent_status"]) != "working") { st = "open".into(); }
            let unread = st == "done" && t["reviewed_at"].as_i64().unwrap_or(0) == 0 && !s(&t["outcome"]).trim().is_empty();
            json!({"id": tid, "title": s(&t["title"]), "status": st, "updated": norm_ts(t["updated"].as_i64().unwrap_or_else(|| task_ts(t))), "unread": unread, "active_subagent_id": sid, "active_subagent_name": snm})
        }).collect();
        let active_ucnt = tr.sub_map.values().filter(|v| norm_sub_st(&s(&v["status"])) == "working").count();
        let (scnt, ucnt, tcnt, tdur) = (tr.steps.len(), tr.sub_ord.len(), tr.thinking.len(), tr.thinking.iter().map(|(_, _, d)| *d).sum::<i64>());
        json!({"id": p.id, "at": p.at, "text": p.text, "who": p.who, "sender_name": p.sender_name, "sender_project": p.sender_project, "sender_task_id": p.sender_task_id, "followup_task_id": p.followup_task_id, "followup_task_title": p.followup_task_title, "attachments": p.attachments, "tasks": tasks, "replies": [], "trace_summary": {"steps": scnt, "subagents": ucnt, "active_subagents": active_ucnt, "thinking": tcnt, "thinking_duration_ms": tdur, "has_trace": scnt + ucnt + tcnt > 0}})
    }).collect();
    json!({"project": sc.project, "task_id": sc.task_id, "lead_agent_id": sc.lead_agent_id, "total_prompts": total_prompts, "has_more": has_more, "next_before_at": next_before_at, "prompts": prompts})
}

#[cfg(test)]
mod timeline_perf_and_sender_tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    static TIMELINE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn system_recovery_messages_never_render_as_owner_and_timeline_cache_invalidates_on_bump() {
        let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hive-tl-cache-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (crate::db::now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:tl-test','idle',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'cache-proj','Main Session','Initial owner prompt','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('cache-proj','Cache Proj','active',?,?,?)", args!(aid, tid, ts));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','URGENT RECOVERY: session stalled, resume immediately')", args!(ts + 100, aid, tid));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','RECOVERY (timeout): restart worker loop')", args!(ts + 200, aid, tid));
        let post_msg = |body: Value| crate::api::handle(&hive, Req { method: "POST".into(), path: format!("/api/tasks/{tid}/message"), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into() });
        assert_eq!(post_msg(json!({"text": "Automated recovery nudge", "sender": "system", "delivery": "desktop_ui"})).status, 200);
        assert_eq!(post_msg(json!({"text": "Hive watchdog heartbeat", "sender": "hive", "delivery": "desktop_ui"})).status, 200);
        assert_eq!(post_msg(json!({"text": "Real human prompt here", "delivery": "desktop_ui"})).status, 200);
        let get_tl = |inm: Option<&str>| { let mut h: HashMap<String, String> = [("authorization".into(), format!("Bearer {tok}"))].into(); if let Some(et) = inm { h.insert("if-none-match".into(), et.into()); } handle_project_timeline(&hive, "cache-proj", &Req { method: "GET".into(), path: "/api/projects/cache-proj/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: h, body: vec![], peer: "127.0.0.1".into() }) };
        let b0 = TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        let r1 = get_tl(None);
        let b1 = TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!((r1.status, b1), (200, b0 + 1));
        let etag1 = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).unwrap().1.clone();
        let owner_texts: Vec<String> = serde_json::from_slice::<Value>(&r1.body).unwrap()["prompts"].as_array().unwrap().iter().filter(|p| s(&p["who"]) == "owner").map(|p| s(&p["text"])).collect();
        assert!(owner_texts.iter().any(|t| t.contains("Real human prompt here")) && !owner_texts.iter().any(|t| t.contains("URGENT RECOVERY") || t.contains("RECOVERY (") || t.contains("Automated recovery") || t.contains("Hive watchdog")), "owner_texts={owner_texts:?}");
        let r2 = get_tl(None);
        assert_eq!((r2.status, TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst), r2.body == r1.body, get_tl(Some(&etag1)).status), (200, b1, true, 304));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Second real prompt after bump')", args!(ts + 5000, aid, tid));
        hive.bump();
        let r3 = get_tl(Some(&etag1));
        assert_eq!((r3.status, TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst)), (200, b1 + 1));
        assert!(serde_json::from_slice::<Value>(&r3.body).unwrap()["prompts"].as_array().unwrap().iter().any(|p| s(&p["text"]).contains("Second real prompt after bump")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn derived_add_tasks_never_synthesize_fake_owner_prompts_and_attach_to_preceding_prompt() {
        let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hive-tl-no-fake-you-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (crate::db::now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','DemoLead','working',?,?)", args!(ts, ts));
        let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Ship v2 onboarding flow',?,'direct','demo-onboard')", args!(ts - 1_800_000, json!({"project":"demo-onboard"}).to_string()));
        let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-onboard','Onboarding session','Ship v2 onboarding flow','[\"vm\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts - 1_800_000, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root_t, aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-onboard','Demo Onboard','active',?,?,?)", args!(aid, root_t, ts));
        // Derived add_tasks checklist rows created >20 minutes later with joined task titles as quote, plus a synthetic joined-titles owner log.
        let t_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Add welcome modal','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, ts - 300_000, ts - 300_000));
        let t_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Wire analytics events','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, ts - 200_000, ts - 200_000));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Add welcome modal; Wire analytics events')", args!(ts - 299_000, aid, t_a));
        let res = handle_project_timeline(&hive, "demo-onboard", &Req { method: "GET".into(), path: "/api/projects/demo-onboard/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        let prompts = v["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 1, "must not synthesize fake owner prompts from joined add_tasks titles: {prompts:?}");
        assert_eq!(s(&prompts[0]["text"]), "Ship v2 onboarding flow");
        let attached: Vec<i64> = prompts[0]["tasks"].as_array().unwrap().iter().filter_map(|t| t["id"].as_i64()).collect();
        assert!(attached.contains(&t_a) && attached.contains(&t_b), "derived tasks must attach under preceding real owner prompt: {attached:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn external_agent_handoff_renders_as_handoff_not_owner() {
        let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hive-tl-ext-handoff-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (crate::db::now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','AlphaLead','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Alpha session','Real owner request','[\"mac\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('alpha','Alpha','active',?,?,?)", args!(aid, tid, ts));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','External agent claude sends on the owner''s behalf: Message Hive task #42: Please verify staging build')", args!(ts + 1000, aid, tid));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Direct owner follow up')", args!(ts + 2000, aid, tid));
        let res = handle_project_timeline(&hive, "alpha", &Req { method: "GET".into(), path: "/api/projects/alpha/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        let prompts = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().clone();
        let ext = prompts.iter().find(|p| s(&p["text"]).contains("Please verify staging build")).expect("handoff prompt present");
        assert_eq!(s(&ext["who"]), "handoff", "external agent message must be attributed as handoff, not owner: {ext:?}");
        assert_eq!(s(&ext["sender_name"]), "claude");
        assert!(!s(&ext["text"]).contains("Message Hive task #42:"), "internal prefix stripped from body");
        assert!(prompts.iter().any(|p| s(&p["who"]) == "owner" && s(&p["text"]).contains("Direct owner follow up")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_trace_attachment_paths_normalize_to_api_files() {
        let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hive-tl-att-trace-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (crate::db::now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','TraceLead','working',?,?)", args!(ts, ts));
        let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Check attached screenshot',?,'direct','trace-proj')", args!(ts, json!({"project":"trace-proj"}).to_string()));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'trace-proj','Inspect screenshot','Check attached screenshot','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('trace-proj','Trace Proj','active',?,?,?)", args!(aid, tid, ts));
        for (off, step) in [(100, json!({"tool":"read","label":"read attachments/9912-Screenshot 2026-01-01.png","path":"attachments/9912-Screenshot 2026-01-01.png","status":"completed"})), (200, json!({"tool":"read","label":"read /Users/you/.config/hive/attachments/9913-Diagram.png","path":"/Users/you/.config/hive/attachments/9913-Diagram.png","status":"completed"})), (300, json!({"tool":"read","label":"read /var/lib/hive/files/9914-Clip.mp4","path":"/var/lib/hive/files/9914-Clip.mp4","status":"completed"})), (400, json!({"tool":"read","label":"read attachments/logo.png","path":"attachments/logo.png","status":"completed"}))] {
            hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'tool-item',?)", args!(ts + off, aid, tid, req1, step.to_string()));
        }
        let res = handle_prompt_trace(&hive, &format!("req:{req1}"), &Req { method: "GET".into(), path: format!("/api/prompts/req:{req1}/trace"), query: [("project".into(), "trace-proj".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        let steps = serde_json::from_slice::<Value>(&res.body).unwrap()["steps"].as_array().unwrap().clone();
        assert_eq!((steps.len(), s(&steps[0]["path"]).as_str(), s(&steps[0]["label"]).as_str(), s(&steps[1]["path"]).as_str(), s(&steps[2]["path"]).as_str(), s(&steps[3]["path"]).as_str()), (4, "/api/files/9912-Screenshot 2026-01-01.png", "read 9912-Screenshot 2026-01-01.png", "/api/files/9913-Diagram.png", "/api/files/9914-Clip.mp4", "attachments/logo.png"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn run_command_coalesces_truncated_twins_and_clears_stale_running() {
        let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let long_cmd = "ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec_name /tmp/demo/clip.mp4";
        let mut sp = crate::hive::runner::StreamParser::default();
        let pti = |evs: Vec<crate::hive::runner::Ev>| evs.into_iter().find_map(|e| match e { crate::hive::runner::Ev::Log("tool-item", r) => serde_json::from_str::<Value>(&r).ok(), _ => None }).unwrap();
        let st_v = pti(sp.parse(&json!({"event":"step_update","step_update":{"step_id":"cmd-1","step_type":"TOOL","state":"RUNNING","tool_info":{"name":"run_command","parameters":{"CommandLine":long_cmd}}}})));
        let dn_v = pti(sp.parse(&json!({"event":"step_update","step_update":{"step_id":"cmd-1","step_type":"TOOL","state":"DONE","tool_info":{"name":"run_command","parameters":{"CommandLine":long_cmd},"output":"ok"}}})));
        assert_eq!((s(&st_v["id"]).as_str(), s(&dn_v["id"]).as_str(), s(&st_v["status"]).as_str(), s(&dn_v["status"]).as_str()), ("cmd-1", "cmd-1", "inProgress", "completed"));
        assert_eq!(s(&st_v["arguments"]["command"]), s(&dn_v["arguments"]["command"]));
        let dir = std::env::temp_dir().join(format!("hive-tl-coalesce-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (crate::db::now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','MediaWorker','working',?,?)", args!(ts, ts));
        let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Probe clip',?,'direct','media-proj')", args!(ts, json!({"project":"media-proj"}).to_string()));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'media-proj','Probe clip','Probe clip','[\"vm\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('media-proj','Media','active',?,?,?)", args!(aid, tid, ts));
        for (off, who, text) in [(100, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -show_entries format=duration,size,bit_rat...","status":"running"}).to_string()), (65_000, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec","status":"completed","output":"h264"}).to_string()), (66_000, "tool-item", json!({"tool":"run_command","label":"$ ls -la /tmp/workspace/output/work /tmp/workspace...","status":"inProgress"}).to_string()), (67_000, "command", "$ ls -la /tmp/workspace/output/work /tmp/workspace/output/final\nok".into()), (68_000, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -select_streams v:0 -read_intervals 38.6%3...","status":"running"}).to_string()), (69_000, "tool-item", json!({"tool":"read_file","label":"Read output/report.json","status":"completed"}).to_string()), (70_000, "tool-item", json!({"tool":"read_file","label":"Read output/a.json","status":"inProgress"}).to_string()), (70_500, "tool-item", json!({"tool":"read_file","label":"Read output/b.json","status":"inProgress"}).to_string())] {
            hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,?,?)", args!(ts + off, aid, tid, req1, who, text));
        }
        let get_tr = || serde_json::from_slice::<Value>(&handle_prompt_trace(&hive, &format!("req:{req1}"), &Req { method: "GET".into(), path: format!("/api/prompts/req:{req1}/trace"), query: [("project".into(), "media-proj".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() }).body).unwrap()["steps"].as_array().unwrap().clone();
        let steps = get_tr();
        assert_eq!((steps.len(), s(&steps[0]["label"]).contains("stream=codec"), is_running_step_status(&s(&steps[0]["status"])), is_running_step_status(&s(&steps[1]["status"])), is_running_step_status(&s(&steps[2]["status"])), is_running_step_status(&s(&steps[4]["status"])), is_running_step_status(&s(&steps[5]["status"]))), (6, true, false, false, false, true, true));
        hive.db.run("update tasks set status='done' where id=?", args!(tid));
        assert!(get_tr().iter().all(|st| !is_running_step_status(&s(&st["status"]))));
        std::fs::remove_dir_all(&dir).ok();
    }
}
