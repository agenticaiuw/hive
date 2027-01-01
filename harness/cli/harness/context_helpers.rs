//! Shared context helpers: SeenCache, rule/brief/vitals formatting, inbox URLs, and workspace defaults.
use super::hook_state::{self, conflict_notice, sync_transfer_flag};
use super::{detect_agy_model_effort, mcp::Hive, urlencode, write_atomic, DONE_INVARIANT, EXTERNAL_CHAT_DONE_INVARIANT, MEMORY_INVARIANT, RULE_CAPTURE};
// @synthesis: branch ws_defaults on hive_app_channel so external-harness prompts reply directly in chat (supersedes 8dc851df).
use hive_rules::select_context_rules;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SEEN_CACHE_CAP: usize = 256;

pub(super) struct SeenCache { pub(super) path: Option<PathBuf>, pub(super) list: Vec<String>, pub(super) dirty: bool }
impl SeenCache {
    pub(super) fn load(path: Option<&Path>) -> Self {
        Self { path: path.map(PathBuf::from), list: path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(), dirty: false }
    }
    pub(super) fn has(&self, key: &str) -> bool { self.path.is_some() && self.list.iter().any(|k| k == key) }
    pub(super) fn mark_once(&mut self, key: &str) -> bool {
        if self.path.is_none() { return false; }
        if let Some(pos) = self.list.iter().position(|k| k == key) {
            if pos + 1 < self.list.len() { let item = self.list.remove(pos); self.list.push(item); self.dirty = true; }
            return true;
        }
        self.list.push(key.into());
        if self.list.len() > SEEN_CACHE_CAP { self.list.drain(0..self.list.len() - SEEN_CACHE_CAP); }
        self.dirty = true; false
    }
    pub(super) fn clear_compacted(&mut self, session: &str) {
        if self.path.is_none() || session.is_empty() { return; }
        let (rk, rik, irp, vap, tp, pp, mp, ot, bp, before) = (format!("rules:{session}"), format!("rules_init:{session}"), format!("initrules:{session}="), format!("vitals_alert:{session}="), format!("toolrule:{session}:"), format!("promptrule:{session}:"), format!("mem:{session}:"), format!("opentasks:{session}="), format!("boilerplate:{session}"), self.list.len());
        self.list.retain(|k| k != &rk && k != &rik && k != &bp && !k.starts_with(&irp) && !k.starts_with(&vap) && !k.starts_with(&tp) && !k.starts_with(&pp) && !k.starts_with(&mp) && !k.starts_with(&ot));
        if self.list.len() != before { self.dirty = true; }
    }
    pub(super) fn init_rule_ids(&self, session: &str) -> Vec<i64> {
        let pre = format!("initrules:{session}=");
        self.list.iter().rev().find_map(|k| k.strip_prefix(&pre)).map(|v| v.split(',').filter_map(|s| s.parse::<i64>().ok()).collect()).unwrap_or_default()
    }
    pub(super) fn key_repeated(&mut self, prefix: &str, val: &str) -> bool {
        if self.path.is_none() { return false; }
        let entry = format!("{prefix}{val}");
        if let Some(pos) = self.list.iter().position(|k| k == &entry) {
            if pos + 1 < self.list.len() { let item = self.list.remove(pos); self.list.push(item); self.dirty = true; }
            return true;
        }
        self.list.retain(|k| !k.starts_with(prefix));
        self.list.push(entry);
        if self.list.len() > SEEN_CACHE_CAP { self.list.drain(0..self.list.len() - SEEN_CACHE_CAP); }
        self.dirty = true; false
    }
    pub(super) fn inbox_check(&mut self, sessions: &[&str], ttl_secs: u64) -> (bool, Vec<(String, u64)>) {
        let dp = self.path.as_ref().map(|p| p.with_file_name("inbox-dirty.json")).unwrap_or_else(|| hive_protocol::conf_path("inbox-dirty"));
        hook_state::inbox_poll_check_ttl(&mut self.list, &mut self.dirty, self.path.is_some(), &dp, sessions, ttl_secs)
    }
    pub(super) fn ack_inbox_dirty(&mut self, primary_sid: &str, hits: &[(String, u64)], ttl_secs: u64) {
        hook_state::inbox_poll_ack(&mut self.list, &mut self.dirty, self.path.is_some(), primary_sid, hits, ttl_secs);
    }
    pub(super) fn defer_inbox_dirty(&mut self, primary_sid: &str, hits: &[(String, u64)], ttl_secs: u64) {
        hook_state::inbox_poll_defer(&mut self.list, &mut self.dirty, self.path.is_some(), primary_sid, hits, ttl_secs);
    }
}
impl Drop for SeenCache { fn drop(&mut self) { if self.dirty { if let (Some(p), Ok(b)) = (&self.path, serde_json::to_vec(&self.list)) { write_atomic(p, &b); } } } }

fn select_rules(rows: &Value, event: &str, folder: &str, prompt: &str, full: bool) -> (String, Vec<i64>) {
    select_context_rules(rows.as_array().map(Vec::as_slice).unwrap_or(&[]), event, folder, prompt, full, if full { 1600 } else { 800 })
}

pub(super) fn append_open_tasks(out: &mut String, tasks: &[Value]) {
    let tl = hook_state::open_task_lines(tasks);
    if tl.is_empty() { return; }
    *out += &format!("Open Hive Tasks for this session (finish all via `end_tasks`):\n{tl}\n");
    let indep = hook_state::independent_workstream_count(tasks);
    if indep >= 2 { *out += &format!("PARALLEL EXECUTION DIRECTIVE: {indep} independent tasks are open — immediately launch parallel subagents on disjoint files/scopes right now instead of working sequentially; only serialize tasks that share files or depend on each other.\n"); }
}

pub(super) fn send_telemetry(hive: Hive, ids: &[i64], trigger: &str, session: &str, note: &str, passed: bool) {
    if ids.is_empty() { return; }
    let kind = if trigger == "check" || !passed { "check" } else { "exposure" };
    let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": ids, "passed": passed, "kind": kind, "trigger": trigger, "session": session, "note": note})));
}

pub(super) fn inject_rules(out: &mut String, raw_rs: &Value, ctx: (&str, &str, &str, bool), net: (bool, Hive, &str), seen: &mut SeenCache, skip_ids: &[i64]) -> Vec<i64> {
    let ((trigger, folder, prompt, full), (reachable, hive, session)) = (ctx, net);
    let filtered: Value = if (!full && !session.is_empty()) || !skip_ids.is_empty() {
        Value::Array(raw_rs.as_array().into_iter().flatten().filter(|r| { let rid = r["id"].as_i64().unwrap_or(0); rid <= 0 || (!skip_ids.contains(&rid) && (full || session.is_empty() || !seen.has(&format!("promptrule:{session}:{rid}")))) }).cloned().collect())
    } else { raw_rs.clone() };
    let (compact, rids) = select_rules(&filtered, trigger, folder, prompt, full);
    if !compact.is_empty() {
        if !full && !session.is_empty() { for id in &rids { let _ = seen.mark_once(&format!("promptrule:{session}:{id}")); } }
        *out += &format!("The owner's Hive rules here (follow every one; cite `[R<id>]` when enforcing):\n{compact}\n");
        if reachable { send_telemetry(hive, &rids, trigger, session, folder, true); }
    }
    rids
}

pub(super) fn append_bullets(out: &mut String, header: &str, items: &[String]) {
    if !items.is_empty() { *out += &format!("{header}:\n{}\n", items.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")); }
}

pub(super) fn inject_brief(out: &mut String, hive: Hive, folder: &str, project: &str, session: &str) {
    let Ok(res) = hive("GET", &format!("/api/context/brief?folder={}&project={}", urlencode(folder), urlencode(project)), None) else { return };
    let (txt, vit) = (res["brief_text"].as_str().unwrap_or("").trim(), res["vitals_brief"].as_str().unwrap_or("").trim());
    if !txt.is_empty() { *out += txt; out.push('\n'); }
    if !vit.is_empty() { *out += vit; out.push('\n'); }
    if txt.is_empty() { return; }
    let mids: Vec<i64> = res["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
    if !mids.is_empty() { let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": [], "memory_ids": mids, "passed": true, "kind": "exposure", "trigger": "session_brief", "session": session, "note": folder}))); }
}

pub(super) fn vitals_alert_lines(v: &Value, warn_crit_only: bool) -> Vec<String> {
    v["alerts"].as_array().or_else(|| v["vitals_alerts"].as_array()).into_iter().flatten().filter_map(|a| {
        let line = a.as_str().map(|s| s.trim().to_string()).or_else(|| {
            let (sev, msg) = (a["level"].as_str().or(a["severity"].as_str()).unwrap_or("").trim(), a["message"].as_str().or(a["text"].as_str()).or(a["summary"].as_str()).unwrap_or("").trim());
            (!msg.is_empty()).then(|| if sev.is_empty() || msg.to_ascii_uppercase().starts_with(&sev.to_ascii_uppercase()) { msg.into() } else { format!("{}: {msg}", sev.to_ascii_uppercase()) })
        })?;
        (!line.is_empty() && (!warn_crit_only || ["WARN", "CRIT", "CRITICAL", "ERROR"].iter().any(|k| line.to_ascii_uppercase().contains(k)))).then_some(line)
    }).collect()
}

pub(super) fn read_cached_vitals(state_path: &Path, ttl: u64) -> Value {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let e = &hook_state::read_doc(state_path)["cache"]["vitals_brief"];
    if e["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= ttl) { e["v"].clone() } else { Value::Null }
}

pub(super) fn is_heavy_tool_or_cmd(base: &str, cmd: &str) -> bool {
    if matches!(base, "spawn_subagent" | "invoke_subagent" | "spawn_agent" | "run_workflow") { return true; }
    let cl = cmd.trim().to_ascii_lowercase();
    !cl.is_empty() && (cl.contains("swift build") || cl.find("python").is_some_and(|i| cl[i..].contains("train"))
        || cl.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '/' | '"' | '\'' | '(' | ')')).any(|w| matches!(w, "cargo" | "rustc" | "xcodebuild" | "docker" | "pytest")))
}

pub(super) fn emit(agy: bool, event: &str, text: &str) -> Option<Value> {
    let t = text.trim();
    (!t.is_empty()).then(|| if agy { json!({"injectSteps":[{"systemMessage":{"systemMessage":t}}]}) } else { json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":t}}) })
}

pub(super) fn inbox_url(session: &str, agy: bool, rt: (&str, bool, &str, bool), extra: &str) -> String {
    let mut url = format!("/api/inbox?session={}{}{}", urlencode(session), if extra.is_empty() { String::new() } else { format!("&{extra}") }, if rt.0.is_empty() { String::new() } else { format!("&runtime={}&primary={}{}{}", urlencode(rt.0), u8::from(rt.1), if rt.2.is_empty() { String::new() } else { format!("&kind={}", urlencode(rt.2)) }, if rt.3 { "&continuation=1" } else { "" }) });
    if agy { url.push_str("&provider=antigravity"); if let Some((m, e)) = detect_agy_model_effort(session) { url.push_str(&format!("&model={}", urlencode(&m))); if !e.is_empty() { url.push_str(&format!("&effort={}", urlencode(&e))); } } }
    url
}

pub(super) fn prompt_tracked_in_session(hive: Hive, session: &str, open_tasks: &[Value], prompt: &str) -> bool {
    hook_state::prompt_tracked_in_tasks(prompt, open_tasks)
        || (!session.is_empty() && hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).is_some_and(|all| hook_state::prompt_tracked_in_tasks(prompt, &all)))
}

pub(super) fn inbox_texts(r: &Value) -> Vec<String> {
    r["messages"].as_array().into_iter().flatten().filter_map(|m| m["text"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(hook_state::materialize_remote_attachments)).collect()
}

pub(super) fn ws_defaults(agy: bool, in_ws: bool, scope_arg: &str, hive_app: bool) -> String {
    let done_inv = if hive_app { DONE_INVARIANT } else { EXTERNAL_CHAT_DONE_INVARIANT };
    if in_ws {
        format!("Hive defaults: answer questions first in plain language (never cite raw `#N`/`R<N>` IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth (still log them via `add_tasks` in active workspaces/sessions — this only controls output format) — never build unrequested HTML dashboards, mini-apps, or massive standalone artifacts unless explicitly asked. Whenever an audit, coverage check, research report, or proposal uncovers actionable gaps or next-step options, proactively call `ask_owner` or `end_tasks(status=\"waiting_for_owner\", options=[...])` with concrete next steps plus a low-pressure \"Not now — keep report\" option instead of closing silently as text-only done. Whenever asked to remove or delete a feature, proactively audit the entire stack (UI, backend routes/APIs, tools/schemas, system prompts, rules, config, creation/caller paths, and tests) and clarify whether to remove the entire vertical slice rather than only hiding the visible UI. Execute web dashboard/browser/app steps yourself via `hive_hive:device` (`action=\"list\"` -> signed-in Safari/Chrome extension `browser_open`/`browser_read`/`browser_click`/`browser_type` + blind vault `type_password`, Mac/iPhone apps) rather than handing manual dashboard checklists to the owner, write minimal code, delete replaced legacy code in the same commit, whenever fixing a bug shift left to find and fix or guard the entire bug class (including sibling occurrences) so it cannot recur, add regression/property tests for every bug fix, and verify tests. Log asks via `add_tasks{scope_arg}` (or clarify genuine ambiguity via `ask_owner`). {RULE_CAPTURE} {MEMORY_INVARIANT} {done_inv}{}", if !agy { "\nIf this harness has a native checklist, mirror open Hive Tasks there." } else { "" })
    } else {
        format!("Hive: answer questions directly first in plain language (never cite raw internal IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth — never build unrequested HTML dashboards, mini-apps, or massive standalone artifacts unless explicitly asked. Whenever asked to remove or delete a feature, proactively audit the entire stack (UI, backend routes/APIs, tools/schemas, system prompts, rules, config, creation/caller paths, and tests) and clarify whether to remove the full vertical slice rather than only hiding the UI. Execute device/app steps yourself when tools are available rather than handing manual checklists to the owner. {RULE_CAPTURE} {MEMORY_INVARIANT}")
    }
}

pub(super) fn fetch_scope(hive: Hive, state: (&Path, &[&str]), scope: (&str, &str, &str), agy: bool, rt: (&str, bool, &str, bool)) -> (Value, Vec<Value>, Vec<Value>, bool, Option<String>) {
    let ((state_path, sessions), (folder, project, session)) = (state, scope);
    let rules_res = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None);
    let (reachable, raw_rules, mut msgs, mut conflict) = (rules_res.is_ok(), rules_res.unwrap_or(Value::Null), Vec::new(), None);
    let mut tasks = if !session.is_empty() { hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() } else { Vec::new() };
    if !session.is_empty() { if let Ok(r) = hive("GET", &inbox_url(session, agy, rt, ""), None) { sync_transfer_flag(state_path, sessions, &r); conflict = conflict_notice(&r); msgs = r["messages"].as_array().cloned().unwrap_or_default(); if tasks.is_empty() && !hook_state::inbox_ownership_transferred(&r) { tasks = r["tasks"].as_array().cloned().unwrap_or_default(); } } }
    (raw_rules, tasks, msgs, reachable, conflict)
}
