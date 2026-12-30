//! 1:1 external subagent task binding, SessionStart ownership directive, and Stop enforcement.
use super::hook::{first_str, norm_tool_base};
use super::{hook_state, hook_state::{extract_subagent_cid, extract_subagent_summary, fnv1a}, mcp::Hive, urlencode};
use serde_json::{json, Value};
use std::path::Path;

fn explicit_task_id(text: &str, tasks: &[Value]) -> Option<i64> {
    let open: Vec<i64> = tasks.iter().filter(|t| matches!(t["status"].as_str().unwrap_or("open"), "open" | "working" | "")).filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
    let (bs, mut i) = (text.as_bytes(), 0);
    while i < bs.len() {
        if bs[i] == b'#' && (i == 0 || !bs[i - 1].is_ascii_alphanumeric()) {
            let mut e = i + 1; while e < bs.len() && bs[e].is_ascii_digit() { e += 1; }
            if let Ok(id) = text[i + 1..e].parse::<i64>() { if open.contains(&id) { return Some(id); } }
            i = e;
        } else { i += 1; }
    }
    None
}

pub fn bind_subagent_task(p: &Path, session: &str, ids: &[&str], name: &str, prompt: &str, tasks: &[Value]) -> Option<(i64, String)> {
    if session.trim().is_empty() { return None; }
    if let Some(cur) = hook_state::subagent_task(p, session, ids) { return Some(cur); }
    let (pinned, open): (_, Vec<Value>) = (hook_state::active_pinned_task_ids(p, session), tasks.iter().filter(|t| matches!(t["status"].as_str().unwrap_or("open"), "open" | "working" | "")).cloned().collect());
    let unowned: Vec<Value> = open.iter().filter(|t| t["id"].as_i64().is_some_and(|id| id > 0 && !pinned.contains(&id))).cloned().collect();
    let tid = explicit_task_id(&format!("{name}\n{prompt}"), &open).or_else(|| hook_state::best_matching_task_id(&unowned, name, prompt)).or_else(|| unowned.iter().find(|t| t["status"] == "open").or_else(|| unowned.first()).and_then(|t| t["id"].as_i64()).filter(|&n| n > 0))?;
    hook_state::remember_subagent_task(p, session, ids, tid, name); Some((tid, name.trim().into()))
}

fn fallback_host_task(tasks: &[Value], name: &str, prompt: &str) -> Option<(i64, String)> {
    let live: Vec<Value> = tasks.iter().filter(|t| t["status"].as_str() != Some("dropped") && t["id"].as_i64().is_some_and(|n| n > 0)).cloned().collect();
    let open: Vec<Value> = live.iter().filter(|t| matches!(t["status"].as_str().unwrap_or("open"), "open" | "working" | "")).cloned().collect();
    let tid = explicit_task_id(&format!("{name}\n{prompt}"), &live).or_else(|| hook_state::best_matching_task_id(&open, name, prompt))
        .or_else(|| open.iter().find(|t| t["status"] == "working").or_else(|| open.first()).and_then(|t| t["id"].as_i64()))
        .or_else(|| live.iter().find(|t| matches!(t["status"].as_str().unwrap_or(""), "working" | "open" | "needs" | "idle")).or_else(|| live.first()).and_then(|t| t["id"].as_i64()))?;
    Some((tid, name.trim().into()))
}

pub(super) fn post_subagent(hive: Hive, state_path: &Path, session: &str, mut payload: Value) {
    if session.is_empty() { return; }
    let (id, cid) = (payload["id"].as_str().unwrap_or("").to_string(), payload["call_id"].as_str().unwrap_or("").to_string());
    let (nm_in, pr_in) = (payload["name"].as_str().unwrap_or("").to_string(), format!("{}\n{}", payload["prompt"].as_str().unwrap_or(""), payload["summary"].as_str().unwrap_or("")));
    let mut owned = true;
    let hit = if let Some(cur) = hook_state::subagent_task(state_path, session, &[&id, &cid]) {
        owned = hook_state::owned_subagent_task(state_path, session, &[&id, &cid]).is_some(); Some(cur)
    } else {
        let mut try_url = |url: String| -> Option<(i64, String)> {
            let v = hive("GET", &url, None).ok()?; let arr = v.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if let Some(b) = hook_state::resolve_subagent_task(state_path, session, &payload, arr) { owned = true; Some(b) }
            else { owned = false; fallback_host_task(arr, &nm_in, &pr_in) }
        };
        try_url(format!("/api/tasks?session={}&open=1", urlencode(session))).or_else(|| try_url(format!("/api/tasks?session={}", urlencode(session))))
    };
    let Some((tid, nm)) = hit else { return };
    if payload["name"].as_str().unwrap_or("").trim().is_empty() && !nm.is_empty() { payload["name"] = json!(nm); }
    if owned && payload["target_task_ids"].as_array().is_none_or(Vec::is_empty) { payload["target_task_ids"] = json!([tid]); }
    hook_state::remember_subagent_task_mode(state_path, session, &[&id, &cid], tid, payload["name"].as_str().unwrap_or(""), owned);
    let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": payload.to_string()})));
}

pub(super) fn observe_subagent_tool(hive: Hive, state_path: &Path, session: &str, e: &Value, tname: &str, is_post: bool) -> bool {
    let (base, args) = (norm_tool_base(e, tname), [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]]);
    let resp = [&e["tool_response"], &e["toolResponse"], &e["toolResult"], &e["tool_output"], &e["toolOutput"], &e["result"], &e["output"], &e["response"], &e["toolCall"]["result"], &e["toolCall"]["output"]];
    if base == "manage_subagents" {
        let act = first_str(&args, &["Action", "action"]).to_ascii_lowercase();
        if !is_post && act == "kill" { for cid in args.iter().flat_map(|o| o["ConversationIds"].as_array().or(o["conversation_ids"].as_array()).into_iter().flatten()).filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != session) { hook_state::track_subagent_end(state_path, session, cid); post_subagent(hive, state_path, session, json!({"id": cid, "status": "done", "summary": "Stopped"})); } }
        else if !is_post && act == "kill_all" { let act_ids = hook_state::active_subagent_ids(state_path, session); hook_state::clear_active_subagents(state_path, session); for cid in act_ids { post_subagent(hive, state_path, session, json!({"id": cid, "status": "done", "summary": "Stopped"})); } }
        else if is_post && act == "list" {
            let was: std::collections::HashSet<String> = hook_state::active_subagent_ids(state_path, session).into_iter().collect();
            let (live, idle) = hook_state::sync_subagents_list(state_path, session, &resp);
            for cid in idle { if was.contains(&cid) { post_subagent(hive, state_path, session, json!({"id": cid, "status": "done"})); } }
            for cid in live { post_subagent(hive, state_path, session, json!({"id": cid, "status": "working", "heartbeat": true})); }
        }
        return false;
    }
    if base == "send_message" {
        let rec = first_str(&args, &["Recipient", "recipient"]);
        if !rec.is_empty() && rec != session {
            if is_post && (e["is_error"] == true || e["error"].as_str().is_some_and(|s| !s.trim().is_empty())) { hook_state::track_subagent_end(state_path, session, &rec); }
            else { hook_state::track_subagent_start(state_path, session, &rec); if !is_post { post_subagent(hive, state_path, session, json!({"id": rec, "status": "working", "summary": hive_protocol::short(&first_str(&args, &["Message", "message"]), 200)})); } }
        }
        return false;
    }
    let prompt = hive_protocol::short(&first_str(&args, &["Prompt", "prompt", "message", "Message"]), 4000);
    if !matches!(base.as_str(), "invoke_subagent" | "spawn_agent") && !(matches!(base.as_str(), "agent" | "task") && (!prompt.is_empty() || !first_str(&args, &["subagent_type", "description"]).is_empty())) { return false; }
    let (name, raw_m) = (hive_protocol::short(&first_str(&args, &["Role", "role", "description", "subagent_type", "TypeName", "type_name", "name"]), 72), first_str(&args, &["Model", "model"]));
    let (model, cid_top) = (if raw_m.eq_ignore_ascii_case("inherit") { String::new() } else { raw_m }, first_str(&[e], &["tool_use_id", "call_id"]));
    let call_id = if !cid_top.is_empty() { cid_top } else { first_str(&[&e["toolCall"]], &["id", "call_id"]) };
    let pre_id = if !call_id.is_empty() { call_id.clone() } else { format!("sub-{:016x}", fnv1a(&format!("{session}|{name}|{prompt}"))) };
    if !is_post {
        hook_state::track_subagent_start(state_path, session, &pre_id);
        post_subagent(hive, state_path, session, json!({"id": pre_id, "call_id": call_id, "name": if name.is_empty() { "Subagent" } else { &name }, "status": "working", "model": model, "prompt": prompt, "summary": ""}));
        return true;
    }
    let (out_cid, err) = (resp.iter().map(|v| extract_subagent_cid(v, session)).find(|s| !s.is_empty()).unwrap_or_default(), e["error"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(""));
    let (is_err, sum) = (!err.is_empty() || e["is_error"] == true, if !err.is_empty() { hive_protocol::short(err, 2000) } else { resp.iter().map(|v| extract_subagent_summary(v)).find(|s| !s.is_empty()).unwrap_or_default() });
    let is_async = matches!(base.as_str(), "invoke_subagent" | "spawn_agent") || args.iter().any(|o| o["run_in_background"] == true) || resp.iter().any(|r| r["status"].as_str() == Some("async_launched"));
    let (id, eff_cid) = (if !out_cid.is_empty() { out_cid.clone() } else { pre_id.clone() }, if !call_id.is_empty() { call_id } else if !out_cid.is_empty() && pre_id != out_cid { pre_id.clone() } else { String::new() });
    if !is_async || is_err { hook_state::track_subagent_end(state_path, session, &pre_id); hook_state::track_subagent_end(state_path, session, &id); }
    else if !out_cid.is_empty() { hook_state::track_subagent_rekey(state_path, session, &pre_id, &out_cid); }
    if is_async && out_cid.is_empty() && sum.is_empty() && !is_err { return true; }
    post_subagent(hive, state_path, session, json!({"id": id, "call_id": eff_cid, "name": if name.is_empty() { "Subagent" } else { &name }, "status": if is_err { "error" } else if is_async { "working" } else { "done" }, "model": model, "prompt": prompt, "summary": sum}));
    true
}

pub(super) fn delegated_ownership_directive(p: &Path, hive: Hive, parent: &str, sub_id: &str, name: &str, prompt: &str) -> Option<String> {
    if parent.trim().is_empty() || sub_id.trim().is_empty() || parent == sub_id { return None; }
    let (tid, _) = hook_state::owned_subagent_task(p, parent, &[sub_id]).or_else(|| { let v = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(parent)), None).ok()?; bind_subagent_task(p, parent, &[sub_id], name, prompt, v.as_array().map(Vec::as_slice).unwrap_or(&[])) })?;
    Some(format!("Hive Task Ownership: you own task #{tid}. Once verified, close it directly via `end_tasks(task={tid}, done=true, outcome=...)` (or `done=false, why, need` if blocked)."))
}

pub(super) fn check_delegated_stop(p: &Path, hive: Hive, parent: &str, sub_id: &str) -> Option<String> {
    let (tid, _) = hook_state::owned_subagent_task(p, parent, &[sub_id])?;
    let tasks = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(parent)), None).ok()?;
    if !tasks.as_array().is_some_and(|arr| arr.iter().any(|t| t["id"].as_i64() == Some(tid) && matches!(t["status"].as_str().unwrap_or(""), "open" | "working"))) { return None; }
    let mut attempt = 0u64;
    hook_state::mutate(p, parent, |s, _| { let b = s.entry("subagent_stop_blocks").or_insert_with(|| json!({})); if !b.is_object() { *b = json!({}); } let m = b.as_object_mut().unwrap(); attempt = m.get(sub_id).and_then(Value::as_u64).unwrap_or(0) + 1; m.insert(sub_id.into(), json!(attempt)); });
    (attempt <= 2).then(|| format!("Hive Task #{tid} is still open/working. Verify your work and close it directly via `end_tasks(task={tid}, done=true, outcome=...)` (or `done=false, why, need` if blocked) before stopping."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_binds_1_to_1_injects_session_start_and_enforces_stop_with_cap() {
        let dir = std::env::temp_dir().join(format!("hive-own-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (st, tasks) = (dir.join("hook-state.json"), std::cell::RefCell::new(vec![json!({"id":11,"status":"open","title":"Fix sidebar"}), json!({"id":12,"status":"open","title":"Fix footer"})]));
        let hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p.starts_with("/api/tasks?") { json!(*tasks.borrow()) } else { json!({"ok":true}) });
        assert!(observe_subagent_tool(&hive, &st, "lead", &json!({"toolCall":{"id":"c1","name":"invoke_subagent","args":{"Role":"W1","Prompt":"Work on #12"}}}), "invoke_subagent", false));
        assert!(observe_subagent_tool(&hive, &st, "lead", &json!({"toolCall":{"id":"c1","name":"invoke_subagent","args":{"Role":"W1","Prompt":"Work on #12"}},"result":{"conversationId":"sub-1"}}), "invoke_subagent", true));
        assert!(observe_subagent_tool(&hive, &st, "lead", &json!({"toolCall":{"id":"c2","name":"spawn_agent","args":{"role":"W2","prompt":"Other"}}}), "spawn_agent", false));
        assert_eq!((hook_state::subagent_task(&st, "lead", &["sub-1"]).map(|x| x.0), hook_state::subagent_task(&st, "lead", &["c2"]).map(|x| x.0)), (Some(12), Some(11)));
        assert!(delegated_ownership_directive(&st, &hive, "lead", "sub-1", "W1", "").unwrap().contains("end_tasks(task=12"));
        assert!(check_delegated_stop(&st, &hive, "lead", "sub-1").unwrap().contains("#12") && check_delegated_stop(&st, &hive, "lead", "sub-1").unwrap().contains("#12") && check_delegated_stop(&st, &hive, "lead", "sub-1").is_none());
        hook_state::remember_subagent_task(&st, "lead", &["sub-done"], 12, "W1"); tasks.borrow_mut().retain(|t| t["id"] != 12);
        assert!(check_delegated_stop(&st, &hive, "lead", "sub-done").is_none()); let _ = std::fs::remove_dir_all(&dir);
    }
}
