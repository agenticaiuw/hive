//! Task workstream grouping, parallel subagent gating, session aliases, wait-inbox watchers, and stop-gate evaluation.
use super::git_state::touched_files;
use super::prompts::is_ownership_transferred;
use super::store::{cap_chars, clear_stop_blocks, fnv1a, has_flag, mutate, now_secs, offline_open, read_doc, set_flag_val, sid_key, str_list};
use super::subagents::{active_pinned_task_ids, active_subagent_count, has_waiting_bg_timer};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn is_actionable_agent_task(t: &Value) -> bool {
    let st = t["status"].as_str().unwrap_or("");
    t["assignee"].as_str() != Some("owner")
        && matches!(st, "open" | "working" | "idle")
        && !(st == "idle" && t["progress"].as_str().map(str::trim) == Some("Paused by owner."))
        && t["blocked_by"].as_array().is_none_or(|b| b.is_empty())
}

pub fn actionable_open_tasks(tasks: &[Value]) -> Vec<Value> {
    tasks.iter().filter(|t| is_actionable_agent_task(t)).cloned().collect()
}

pub fn independent_open_tasks(tasks: &[Value]) -> Vec<(i64, String)> {
    tasks.iter().filter(|t| is_actionable_agent_task(t))
        .map(|t| (t["id"].as_i64().unwrap_or(0), cap_chars(&t["title"].as_str().unwrap_or("").trim().replace('\n', " "), 90)))
        .filter(|(id, title)| *id > 0 || !title.is_empty()).collect()
}

fn task_footprints(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let arr: Vec<&str> = v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).or_else(|| v.as_str().map(|s| vec![s])).unwrap_or_default();
    for raw in arr {
        let t = raw.trim();
        let n = if t.is_empty() { continue } else if t == "." || t == "./" { ".".into() } else { hive_protocol::normalize_rel_path(t).to_ascii_lowercase().trim_start_matches("./").trim_end_matches('/').to_string() };
        if !n.is_empty() && !out.contains(&n) { out.push(n); }
    }
    out
}

/// Groups actionable tasks with overlapping `writes`/`reads` (or `files`) into connected workstreams.
pub fn independent_workstream_count(tasks: &[Value]) -> usize {
    let fps: Vec<(Vec<String>, Vec<String>)> = tasks.iter()
        .filter(|t| is_actionable_agent_task(t) && (t["id"].as_i64().unwrap_or(0) > 0 || !t["title"].as_str().unwrap_or("").trim().is_empty()))
        .map(|t| { let mut w = task_footprints(&t["writes"]); w.extend(task_footprints(&t["files"])); (w, task_footprints(&t["reads"])) })
        .collect();
    let n = fps.len(); if n < 2 { return n; }
    let ov = |a: usize, b: usize| fps[a].0.iter().any(|x| fps[b].0.iter().chain(&fps[b].1).any(|y| hive_protocol::rules::verifiers::footprints_overlap(x, y))) || fps[b].0.iter().any(|x| fps[a].1.iter().any(|y| hive_protocol::rules::verifiers::footprints_overlap(x, y)));
    let (mut vis, mut count) = (vec![false; n], 0usize);
    for i in 0..n {
        if vis[i] { continue; }
        count += 1; vis[i] = true; let mut st = vec![i];
        while let Some(u) = st.pop() { for (v, seen) in vis.iter_mut().enumerate() { if !*seen && ov(u, v) { *seen = true; st.push(v); } } }
    }
    count
}

pub fn open_task_lines(rows: &[Value]) -> String {
    rows.iter().map(|t| {
        let bl: Vec<String> = t["blocked_by"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|d| format!("#{d}")).collect();
        let suf = if bl.is_empty() { String::new() } else { format!(" (waiting on {})", bl.join(", ")) };
        format!("- [ ] #{} [{}] {}{}", t["id"], t["status"].as_str().unwrap_or("open"), t["title"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>(), suf)
    }).collect::<Vec<_>>().join("\n")
}

pub fn tasks_list_sig(tasks: &[Value]) -> String {
    let mut parts: Vec<String> = tasks.iter().map(|t| format!("{}:{}:{}", t["id"].as_i64().unwrap_or(0), t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or("").trim())).collect();
    parts.sort(); format!("{:016x}", fnv1a(&parts.join("|")))
}

fn tasks_sig(indep: &[(i64, String)]) -> String {
    let mut p: Vec<String> = indep.iter().map(|(id, t)| if *id > 0 { format!("{id}") } else { t.clone() }).collect();
    p.sort(); format!("{:016x}", fnv1a(&p.join(",")))
}

pub fn parallel_subagent_gate(p: &Path, session: &str, tool: &str, tasks: &[Value]) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let active_bg = active_subagent_count(p, session);
    if active_bg == 0 && has_waiting_bg_timer(p, session) { return None; }
    let (indep, workstreams) = (independent_open_tasks(tasks), independent_workstream_count(tasks));
    if workstreams < 2 || active_bg >= 2 || active_bg >= workstreams { return None; }
    let sig = tasks_sig(&indep);
    if read_doc(p)["sessions"][sid_key(session)]["parallel_nudged_sig"].as_str() == Some(sig.as_str()) { return None; }
    mutate(p, session, |s, _| { s.insert("parallel_nudged_sig".into(), json!(sig)); });
    let pinned = active_pinned_task_ids(p, session);
    let shown: Vec<&(i64, String)> = { let u: Vec<_> = indep.iter().filter(|(id, _)| *id <= 0 || !pinned.contains(id)).collect(); if u.is_empty() { indep.iter().collect() } else { u } };
    let list = shown.iter().take(4).map(|(id, t)| if *id > 0 { format!("#{id} {t}") } else { t.clone() }).collect::<Vec<_>>().join("; ");
    let bg = if active_bg == 0 { "zero active subagents running".into() } else { format!("only {active_bg} active subagent(s) running") };
    let scope = if workstreams == indep.len() { format!("{workstreams} independent open tasks") } else { format!("{workstreams} independent workstreams ({} tasks)", indep.len()) };
    Some(format!("Parallel subagent gate: {scope} are queued with {bg} ({list}). Launch parallel subagents right now via `invoke_subagent` (one per independent task/workstream) instead of serializing them in one thread — or retry `{tool}` only if these tasks share files/state and must run sequentially."))
}

pub(super) fn wait_inbox_bin_for(mac_bundle: Option<&Path>, exe: Option<&Path>) -> String {
    let pick = mac_bundle.filter(|p| p.is_file())
        .or_else(|| exe.filter(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("hive"))))
        .map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "hive".into());
    if pick.contains(' ') { format!("'{pick}'") } else { pick }
}

pub fn resolved_hive_bin() -> String {
    let mac = cfg!(target_os = "macos").then(|| Path::new("/Applications/Hive.app/Contents/MacOS/hive"));
    let exe = std::env::current_exe().ok();
    wait_inbox_bin_for(mac, exe.as_deref())
}

pub fn is_hive_wait_inbox_cmd(cmd: Option<&str>) -> bool { cmd.is_some_and(|c| c.contains("wait-inbox")) }

pub fn strip_session_id(raw: &str) -> String {
    let s = raw.trim(); s.split_once(':').map(|(_, r)| r).unwrap_or(s).trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(96).collect()
}

pub fn set_session_alias(p: &Path, runtime_id: &str, target_session: &str) {
    let (rt, tgt) = (strip_session_id(runtime_id), strip_session_id(target_session));
    if rt.is_empty() || tgt.is_empty() || rt == tgt { return; }
    mutate(p, &rt, |s, _| { s.insert("session_alias".into(), json!(tgt)); });
    mutate(p, &tgt, |s, _| { let mut cur = str_list(s.get("runtime_aliases").unwrap_or(&Value::Null)); cur.retain(|x| x != &rt); cur.push(rt.clone()); if cur.len() > 8 { cur.drain(0..cur.len() - 8); } s.insert("runtime_aliases".into(), json!(cur)); });
}

pub fn session_alias(p: &Path, runtime_id: &str) -> Option<String> {
    let rt = strip_session_id(runtime_id);
    (!rt.is_empty()).then(|| read_doc(p)["sessions"][&rt]["session_alias"].as_str().map(strip_session_id)).flatten().filter(|t| !t.is_empty() && t != &rt)
}

pub fn session_runtime_aliases(p: &Path, session: &str) -> Vec<String> {
    let sid = strip_session_id(session); if sid.is_empty() { return Vec::new(); }
    let (doc, mut out) = (read_doc(p), vec![sid.clone()]);
    let e = &doc["sessions"][&sid];
    for a in str_list(&e["runtime_aliases"]).into_iter().chain(e["session_alias"].as_str().map(String::from)) { let c = strip_session_id(&a); if !c.is_empty() && !out.contains(&c) { out.push(c); } }
    for (k, v) in doc["sessions"].as_object().into_iter().flatten() { if v["session_alias"].as_str().map(strip_session_id).as_deref() == Some(sid.as_str()) && !out.contains(k) { out.push(k.clone()); } }
    out
}

pub fn extract_continuation_session(prompt: &str) -> Option<String> {
    prompt.contains("[Hive Seamless Continuation]").then(|| ["Continuing Hive session \"", "session=\""].into_iter().find_map(|pat| prompt.split(pat).nth(1).map(|r| strip_session_id(r.split('"').next().unwrap_or(""))).filter(|s| s.len() >= 4))).flatten()
}

pub fn detect_continuation_alias(e: &Value, base_tool: &str, cmd: Option<&str>) -> Option<String> {
    if let Some(p) = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).and_then(extract_continuation_session) { return Some(p); }
    if matches!(base_tool, "add_tasks" | "end_tasks" | "start_tasks" | "task_status" | "ask_owner" | "ui" | "handoff" | "get_rules" | "add_rule" | "tasks_panel_action") {
        for r in [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]] {
            for o in [r, &r["Arguments"], &r["arguments"]] { if let Some(sid) = o["session"].as_str().map(strip_session_id).filter(|s| s.len() >= 4) { return Some(sid); } }
        }
    }
    let mut after = cmd.filter(|c| c.contains("wait-inbox"))?.split("wait-inbox").nth(1)?.split_whitespace();
    while let Some(tok) = after.next() {
        if tok == "--timeout" { let _ = after.next(); continue; }
        if !tok.starts_with('-') && !tok.chars().all(|c| c.is_ascii_digit()) { let sid = strip_session_id(tok.trim_matches(|c| matches!(c, '"' | '\'' | ';' | '&' | '|'))); if sid.len() >= 4 { return Some(sid); } }
    }
    None
}

pub fn detect_runtime_kind(agy: bool, raw_sid: &str, has_env_override: bool, home: Option<&Path>) -> &'static str {
    if !agy { return if has_env_override { "cli" } else { "harness" }; }
    let sid = strip_session_id(raw_sid);
    if let Some(h) = home.filter(|_| !sid.is_empty()) {
        if h.join(".gemini/antigravity/brain").join(&sid).is_dir() { return "desktop"; }
        if has_env_override || h.join(".gemini/antigravity-cli/brain").join(&sid).is_dir() { return "cli"; }
    }
    if has_env_override { "cli" } else { "desktop" }
}

pub fn format_wait_inbox_cmd(bin: &str, raw_sid: &str, session: &str) -> String {
    let (rt, sid) = (raw_sid.trim(), session.trim());
    if !rt.is_empty() && rt != sid { format!("{bin} wait-inbox {rt} {sid} --timeout 1200") } else { format!("{bin} wait-inbox {sid} --timeout 1200") }
}

pub fn wait_inbox_watcher_alive(p: &Path, session: &str) -> bool {
    let Some(dir) = p.parent() else { return false; };
    session_runtime_aliases(p, session).into_iter().any(|id| {
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
        let Some(pid) = (!safe.is_empty()).then(|| std::fs::read_to_string(dir.join(format!("wait-inbox-{safe}.pid"))).ok()).flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) else { return false; };
        #[cfg(unix)] { std::process::Command::new("kill").args(["-0", &pid]).status().is_ok_and(|s| s.success()) }
        #[cfg(not(unix))] { true }
    })
}

#[cfg(test)]
pub(super) fn desktop_wait_inbox_stop_nudge_at(p: &Path, brain_dir: &Path, session: &str, tasks: &[Value]) -> Option<String> { desktop_wait_inbox_stop_nudge_for_at(p, brain_dir, session, session, tasks) }
pub fn desktop_wait_inbox_stop_nudge_for_at(p: &Path, brain_dir: &Path, raw_sid: &str, session: &str, tasks: &[Value]) -> Option<String> {
    let (rt, sid) = (raw_sid.trim(), session.trim());
    if sid.is_empty() || is_ownership_transferred(p, sid) || (!rt.is_empty() && is_ownership_transferred(p, rt)) || !(brain_dir.join(sid).is_dir() || (!rt.is_empty() && brain_dir.join(rt).is_dir())) || wait_inbox_watcher_alive(p, sid) || (!rt.is_empty() && wait_inbox_watcher_alive(p, rt)) { return None; }
    if !tasks.iter().any(|t| matches!(t["status"].as_str().unwrap_or(""), "open" | "working" | "needs" | "waiting_on")) || now_secs().saturating_sub(read_doc(p)["sessions"][sid_key(sid)]["wait_inbox_nudged_at"].as_u64().unwrap_or(0)) <= 120 { return None; }
    mutate(p, sid, |s, now| { s.insert("wait_inbox_nudged_at".into(), json!(now)); });
    Some(format!("Before pausing with open/waiting Hive tasks, start a zero-CPU background inbox watcher via `run_command(CommandLine=\"{}\", WaitMsBeforeAsync=500, NotificationTimeoutSeconds=1200)` so Hive messages and approvals wake Antigravity Desktop in <250ms across Spaces.", format_wait_inbox_cmd(&resolved_hive_bin(), rt, sid)))
}

pub fn desktop_wait_inbox_stop_nudge_for(p: &Path, raw_sid: &str, session: &str, tasks: &[Value]) -> Option<String> {
    desktop_wait_inbox_stop_nudge_for_at(p, &std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".gemini/antigravity/brain"))?, raw_sid, session, tasks)
}

pub enum StopDecision { Allow { mark_idle: bool, skip_checks: bool }, Block(String) }

#[cfg(test)]
pub fn evaluate_stop_gate(p: &Path, session: &str, open_ok: bool, tasks: &[Value], pending_untracked: Option<&str>, done_invariant: &str) -> StopDecision { evaluate_stop_gate_for(p, session, session, open_ok, tasks, pending_untracked, done_invariant) }
pub fn evaluate_stop_gate_for(p: &Path, raw_sid: &str, session: &str, open_ok: bool, tasks: &[Value], pending_untracked: Option<&str>, done_invariant: &str) -> StopDecision {
    if is_ownership_transferred(p, session) || (!raw_sid.is_empty() && is_ownership_transferred(p, raw_sid)) { return StopDecision::Allow { mark_idle: false, skip_checks: true }; }
    if has_flag(p, session, "paused_needs") { set_flag_val(p, session, "paused_needs", false); return StopDecision::Allow { mark_idle: true, skip_checks: true }; }
    let agent_open = if open_ok { actionable_open_tasks(tasks) } else { Vec::new() };
    let (indep, workstreams, list) = (independent_open_tasks(&agent_open), independent_workstream_count(&agent_open), if open_ok { open_task_lines(&agent_open) } else { offline_open(p, session) });
    if list.is_empty() && pending_untracked.is_none() { clear_stop_blocks(p, session); return StopDecision::Allow { mark_idle: true, skip_checks: false }; }
    let edited = has_flag(p, session, "edited") || !touched_files(p, session).is_empty();
    if pending_untracked.is_none() {
        let active_bg = active_subagent_count(p, session);
        if active_bg > 0 || has_waiting_bg_timer(p, session) {
            if has_waiting_bg_timer(p, session) { return StopDecision::Allow { mark_idle: false, skip_checks: !edited }; }
            if open_ok && workstreams >= 2 && active_bg < workstreams.min(3) {
                let bg_sig = tasks_sig(&indep);
                if read_doc(p)["sessions"][sid_key(session)]["bg_parallel_sig"].as_str() != Some(bg_sig.as_str()) {
                    mutate(p, session, |s, _| { s.insert("bg_parallel_sig".into(), json!(bg_sig)); });
                    return StopDecision::Block(format!("Parallel execution check: only {active_bg} active subagent(s) running while {workstreams} independent actionable tasks remain:\n{list}\nLaunch parallel subagents right now via `invoke_subagent` for any remaining independent tasks (disjoint files/scopes) instead of serializing them; stop again only if the running subagent(s) already cover every remaining task."));
                }
            }
            if !session.trim().is_empty() && workstreams.min(3) <= active_bg && !wait_inbox_watcher_alive(p, session) && !wait_inbox_watcher_alive(p, raw_sid) && now_secs().saturating_sub(read_doc(p)["sessions"][sid_key(session)]["wait_inbox_nudged_at"].as_u64().unwrap_or(0)) > 120 {
                mutate(p, session, |s, now| { s.insert("wait_inbox_nudged_at".into(), json!(now)); });
                let cmd = format_wait_inbox_cmd(&resolved_hive_bin(), raw_sid, session);
                return StopDecision::Block(format!("Before parking to wait on {active_bg} background subagent(s), start a zero-CPU background inbox watcher via `run_command(CommandLine=\"{cmd}\", WaitMsBeforeAsync=500, NotificationTimeoutSeconds=1200)` so any new owner message wakes you in <1s to delegate immediately."));
            }
            return StopDecision::Allow { mark_idle: false, skip_checks: !edited };
        }
    }
    let (sig, mut attempt) = (format!("{:016x}", fnv1a(&format!("{list}|{}", pending_untracked.unwrap_or("")))), 0u64);
    mutate(p, session, |s, now| {
        let cur = s.get("stop_blocks");
        let same = cur.and_then(|v| v["sig"].as_str()) == Some(sig.as_str()) && cur.and_then(|v| v["at"].as_u64()).is_some_and(|at| now.saturating_sub(at) <= 180);
        attempt = if same { cur.and_then(|v| v["count"].as_u64()).unwrap_or(0).saturating_add(1) } else { 1 };
        s.insert("stop_blocks".into(), json!({"sig": sig, "count": attempt, "at": now}));
    });
    if attempt > 2 { return StopDecision::Allow { mark_idle: true, skip_checks: !edited }; }
    let mut parts: Vec<String> = Vec::new();
    if attempt >= 2 { parts.push("SECOND STOP ATTEMPT BLOCKED — actionable unfinished tasks are STILL open with zero active subagents running. Do NOT output a text-only reply; immediately call `invoke_subagent` / work tools / `end_tasks` in this turn.".into()); }
    if let Some(preview) = pending_untracked { parts.push(format!("Hive task tracker: you haven't recorded the owner's latest prompt via `add_tasks` yet (\"{preview}\"). Record it with `add_tasks` immediately.")); }
    if !list.is_empty() {
        let par = if workstreams >= 2 { format!("\nPARALLEL SUBAGENT COMMAND: {workstreams} independent actionable tasks remain with zero active subagents — immediately launch parallel subagents via `invoke_subagent` RIGHT NOW (one per independent task/workstream on disjoint files/scopes) instead of stopping or working sequentially.") } else { String::new() };
        parts.push(format!("Unfinished Hive Tasks remain for this session:\n{list}{par}\nClose EVERY already-completed task immediately via `end_tasks(task=ID, done=true, outcome=...)` (or batch `end_tasks(tasks=[{{task, done:true, outcome}}, ...])`), finish remaining work, or pause cleanly via `end_tasks(task=ID, done=false, why=..., need=...)`. {done_invariant}"));
    }
    StopDecision::Block(parts.join("\n\n"))
}
