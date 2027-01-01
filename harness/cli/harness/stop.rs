//! Stop hook handler: delegated subagent completion, reply sync, stop-gate evaluation, rule/diff/bloat checks, and inbox wake.
// @synthesis: gate long_echo_remind and DONE_INVARIANT on hive_app_channel so external-harness chat replies are not flagged (supersedes 8dc851df).
use super::context::{inbox_texts, inbox_url, prompt_tracked_in_session, send_telemetry, SeenCache};
use super::dispatch::{first_str, HookCtx};
use super::hook_state::{self, fnv1a, sync_transfer_flag};
use super::{detect_agy_latest_reply, detect_agy_model_effort, detect_agy_subagent_origin, mcp::Hive, post_edit, preferences, subagent_owner, urlencode, DONE_INVARIANT, EXTERNAL_CHAT_DONE_INVARIANT};
use hive_rules::{bloat_report_scoped, run_check_cmd, when_matches};
use serde_json::{json, Value};
use std::path::Path;

fn stop_msg_reply(agy: bool, msgs: &[String]) -> Option<Value> {
    (!msgs.is_empty()).then(|| json!({
        "decision": if agy { "continue" } else { "block" },
        "reason": format!("{}New Hive message arrived — respond before stopping:\n{}",
            if msgs.iter().any(|m| m.starts_with("From owner")) { format!("{}\n", hook_state::HIVE_APP_CHANNEL_TAG) } else { String::new() },
            msgs.join("\n"))
    }))
}

pub(super) fn sync_agy_reply_with(session: &str, seen: &mut SeenCache, hive: Hive, open_tasks: &Value, latest: Option<(i64, String)>) {
    let Some((step, reply)) = latest else { return };
    let open = open_tasks.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let open_empty = open.is_empty();
    // Concise-reply parity: when all tasks are closed via end_tasks, do not echo a long chat wall back into Hive Logs.
    if open_empty && reply.chars().count() > 280 { return; }
    let (prefix, val) = (format!("agy_reply:{session}="), format!("{step}:{:016x}", fnv1a(&reply)));
    if seen.has(&format!("{prefix}{val}")) { return; }
    let target = if open_empty {
        hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None).ok().and_then(|v| v.as_array()?.first()?.get("id")?.as_i64().filter(|&n| n > 0)).map(|id| (id, true))
    } else {
        hook_state::select_reply_sync_target(open, &reply)
    };
    let Some((tid, log_only)) = target else { return };
    let capped = if open_empty { hive_protocol::short(&reply, 280) } else { hive_protocol::short(&reply, 6000) };
    let body = if log_only { json!({"who": "agent", "text": capped, "log_only": true}) } else { json!({"who": "agent", "text": capped}) };
    if hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&body)).is_ok() { let _ = seen.key_repeated(&prefix, &val); }
}

fn check_stop_inbox(hive: Hive, state_path: &Path, prompt_sid: &str, session: &str, agy: bool, rt: (&str, bool, &str, bool), mark_idle: bool) -> Option<Option<Value>> {
    if let Ok(r) = hive("GET", &inbox_url(session, agy, rt, ""), None) {
        if r["coordinator_conflict"] == true || hook_state::inbox_ownership_transferred(&r) { return Some(None); }
        let t = inbox_texts(&r);
        hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &t);
        if let Some(reply) = stop_msg_reply(agy, &t) { return Some(Some(reply)); }
    }
    mark_idle.then(|| {
        hive("GET", &inbox_url(session, agy, rt, "idle=1"), None).ok().and_then(|r| {
            if r["coordinator_conflict"] == true || hook_state::inbox_ownership_transferred(&r) { None } else {
                let t = inbox_texts(&r);
                hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &t);
                stop_msg_reply(agy, &t)
            }
        })
    }).flatten().map(Some)
}

pub(super) fn handle_stop(ctx: &HookCtx<'_>, hive: Hive, seen: &mut SeenCache) -> Option<Value> {
    let (e, agy, raw_sid, session, prompt_sid, folder, project, base_head, state_path, rt_ctx) = (ctx.e, ctx.agy, ctx.raw_sid, ctx.session, ctx.prompt_sid, ctx.folder, ctx.project, ctx.base_head, ctx.state_path, ctx.rt_ctx);
    let reason = e["terminationReason"].as_str().unwrap_or("");
    if ctx.delegated {
        if e["continuationActive"] != true && e["stop_hook_active"] != true && (reason.is_empty() || matches!(reason, "NO_TOOL_CALL" | "ERROR")) && !raw_sid.is_empty() {
            let (orig_p, prompt) = if agy { detect_agy_subagent_origin(raw_sid).unwrap_or_default() } else { (String::new(), String::new()) };
            let parent = if ctx.parent_sid != raw_sid && !ctx.parent_sid.is_empty() { ctx.parent_sid } else { orig_p.as_str() };
            if !parent.is_empty() && parent != raw_sid {
                let is_err = reason == "ERROR" || e["error"].as_str().is_some_and(|s| !s.trim().is_empty());
                if !is_err { if let Some(msg) = subagent_owner::check_delegated_stop(state_path, hive, parent, raw_sid) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg})); } }
                hook_state::track_subagent_end(state_path, parent, raw_sid);
                let (model, effort) = if agy { detect_agy_model_effort(raw_sid).unwrap_or_default() } else { (String::new(), String::new()) };
                let sum = if agy { detect_agy_latest_reply(raw_sid).map(|(_, t)| hive_protocol::short(&t, 2000)).unwrap_or_default() } else { hive_protocol::short(&first_str(&[e], &["last_assistant_message", "transcript_last_reply", "summary"]), 2000) };
                subagent_owner::post_subagent(hive, state_path, parent, json!({"id": raw_sid, "name": hive_protocol::short(&first_str(&[e], &["role", "Role", "agent_type"]), 72), "status": if is_err { "error" } else { "done" }, "model": model, "effort": effort, "prompt": prompt, "summary": sum}));
            }
        }
        return None;
    }
    if e["continuationActive"] == true || e["stop_hook_active"] == true || (!reason.is_empty() && reason != "NO_TOOL_CALL") || session.is_empty() { return None; }
    if let Ok(r) = hive("GET", &inbox_url(session, agy, rt_ctx, "peek=1"), None) {
        sync_transfer_flag(state_path, &[session, raw_sid, prompt_sid], &r);
        if hook_state::inbox_must_stand_down(&r, ctx.primary) { hook_state::mark_task_recorded(state_path, prompt_sid, false); hook_state::prune_prompts(state_path, session); hook_state::clear_stop_blocks(state_path, session); return None; }
    }
    if let Err(reason) = preferences::check(state_path, session) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": reason})); }
    let open_res = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None);
    let latest_reply = if agy { detect_agy_latest_reply(raw_sid).or_else(|| detect_agy_latest_reply(session)) } else {
        e["last_assistant_message"].as_str().or(e["transcript_last_reply"].as_str()).map(str::trim).filter(|s| !s.is_empty()).map(|s| (0i64, s.to_string()))
    };
    if agy { if let Ok(v) = &open_res { sync_agy_reply_with(session, seen, hive, v, latest_reply.clone()); } }
    let open_slice = open_res.as_ref().ok().and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let is_hive_app = hook_state::has_flag(state_path, session, "hive_app_channel");
    if is_hive_app && open_res.is_ok() && hook_state::actionable_open_tasks(open_slice).is_empty() {
        if let Some((step, ref rep)) = latest_reply {
            if rep.chars().count() > 500 && !seen.mark_once(&format!("long_echo:{session}:{step}:{:016x}", fnv1a(rep))) {
                hook_state::set_flag_val(state_path, session, "long_echo_remind", true);
            }
        }
    }
    let pending_untracked = open_res.is_ok().then(|| hook_state::pending_prompt_full(state_path, prompt_sid)).flatten().and_then(|(preview, full)| if prompt_tracked_in_session(hive, session, open_slice, &full) { hook_state::mark_prompt_cleared(state_path, prompt_sid, &full); None } else { Some(preview) });
    let stop_mark_idle = match hook_state::evaluate_stop_gate_for(state_path, raw_sid, session, open_res.is_ok(), open_slice, pending_untracked.as_deref(), if is_hive_app { DONE_INVARIANT } else { EXTERNAL_CHAT_DONE_INVARIANT }) {
        hook_state::StopDecision::Block(reason) => return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": reason})),
        hook_state::StopDecision::Allow { mark_idle, skip_checks } => {
            if agy && ctx.primary { if let Some(r) = hook_state::desktop_wait_inbox_stop_nudge_for(state_path, raw_sid, session, open_slice) { return Some(json!({"decision": "continue", "reason": r})); } }
            if !skip_checks { if let Some(r) = hook_state::stop_rule_cue_nudge(state_path, session) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": r})); } }
            if skip_checks { return check_stop_inbox(hive, state_path, prompt_sid, session, agy, rt_ctx, mark_idle).flatten(); }
            mark_idle
        }
    };
    if !folder.is_empty() && Path::new(folder).is_dir() {
        let touched = hook_state::touched_files(state_path, session);
        let check_paths = post_edit::stop_check_paths(folder, &touched);
        if let Ok(rv) = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None) {
            for r in rv.as_array().into_iter().flatten() {
                let cmd = r["check_cmd"].as_str().unwrap_or("").trim();
                if cmd.is_empty() || (!when_matches(r, "Stop", folder, "") && !check_paths.iter().any(|p| when_matches(r, "Stop", p, ""))) { continue; }
                let rid = r["id"].as_i64().unwrap_or(0);
                match run_check_cmd(cmd, Path::new(folder), 30) {
                    Ok(()) => send_telemetry(hive, &[rid], "check_cmd", session, cmd, true),
                    Err(err) => { send_telemetry(hive, &[rid], "check_cmd", session, cmd, false); return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("Executable Hive rule R{rid} failed (`{cmd}`):\n{err}\nFix before stopping.")})); }
                }
            }
            if !touched.is_empty() {
                let cviols = hive_rules::evaluate_diff_checks(&hive_rules::compile_rule_checks(rv.as_array().map(Vec::as_slice).unwrap_or(&[])), Path::new(folder), base_head, &touched);
                if !cviols.is_empty() { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("Compiled Hive rule checks failed:\n{}\nFix before stopping.", cviols.iter().take(4).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n"))})); }
            }
        }
        if !touched.is_empty() {
            let repo_dir = Path::new(folder);
            let scoped: Vec<String> = touched.iter().map(|p| hive_rules::rationale::normalize_repo_rel(repo_dir, p)).filter(|p| !p.is_empty()).collect();
            let repo_viols = hive_rules::verifiers::check_repo_rules_json_scoped(repo_dir, base_head, &scoped);
            if !repo_viols.is_empty() {
                let msg = repo_viols.iter().take(4).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n");
                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("Repo `rules.json` checks failed:\n{msg}\nFix before stopping.")}));
            }
        }
        if !touched.is_empty() { if let Some(msg) = bloat_report_scoped(folder, base_head, &[], &touched) { if !seen.mark_once(&format!("bloat:{session}:{:016x}", fnv1a(&msg))) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg})); } } }
        if !touched.is_empty() { if let Some(w) = hive_rules::rationale::check_diff_reversal(Path::new(folder), &touched, base_head) { let msg = w.format_message(); if !seen.mark_once(&format!("diffrev:{session}:{:016x}", fnv1a(&msg))) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg})); } } }
        if let Some(reason) = post_edit::check_scoped_commit_stop(state_path, session, folder) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": reason})); }
    }
    hook_state::set_flag_val(state_path, session, "edited", false);
    if let Some(wake) = check_stop_inbox(hive, state_path, prompt_sid, session, agy, rt_ctx, false) { return wake; }
    if open_res.is_ok() && stop_mark_idle {
        hook_state::prune_prompts(state_path, session);
        hook_state::mark_task_recorded(state_path, prompt_sid, false);
        if !folder.is_empty() { hook_state::advance_base_head_if_clean(state_path, folder, session); }
    }
    if !stop_mark_idle { return None; }
    hive("GET", &inbox_url(session, agy, rt_ctx, "idle=1"), None).ok().and_then(|r| {
        sync_transfer_flag(state_path, &[session, raw_sid, prompt_sid], &r);
        let t = inbox_texts(&r);
        if !hook_state::inbox_must_stand_down(&r, ctx.primary) { hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &t); stop_msg_reply(agy, &t) } else { None }
    })
}
