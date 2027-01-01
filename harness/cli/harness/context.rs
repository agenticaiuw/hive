//! SessionStart, PreCompact, post-compaction recovery, UserPromptSubmit/PreInvocation, and steady-state inbox hooks.
// @synthesis: track hive_app_channel per session so direct external-harness prompts reply in chat instead of end_tasks (supersedes 8dc851df).
pub(super) use super::context_helpers::{
    emit, inbox_texts, inbox_url, is_heavy_tool_or_cmd, prompt_tracked_in_session,
    read_cached_vitals, send_telemetry, vitals_alert_lines, SeenCache,
};
use super::context_helpers::{append_bullets, append_open_tasks, fetch_scope, inject_brief, inject_rules, ws_defaults};
use super::dispatch::{first_str, HookCtx};
use super::hook_state::{self, conflict_notice, fnv1a, sync_transfer_flag};
use super::{detect_agy_latest_reply, live_sync, mcp::Hive, post_edit, read_set, subagent_owner, DONE_INVARIANT, EXTERNAL_CHAT_DONE_INVARIANT};
use serde_json::{json, Value};

pub(super) fn handle_context_events(ctx: &HookCtx<'_>, hive: Hive, seen: &mut SeenCache) -> Option<Value> {
    if ctx.delegated && ctx.event != "SessionStart" { return None; }
    let (e, agy, raw_sid, session, prompt_sid, folder, project, out_event, state_path, rs_path, rt_ctx) = (ctx.e, ctx.agy, ctx.raw_sid, ctx.session, ctx.prompt_sid, ctx.folder, ctx.project, ctx.out_event, ctx.state_path, ctx.rs_path, ctx.rt_ctx);
    let (mut out, in_ws) = (String::new(), !folder.is_empty() || !project.is_empty());
    if ctx.event == "SessionStart" {
        let (raw_rs, tasks, _, reachable, conflict) = fetch_scope(hive, (state_path, &[session, raw_sid, prompt_sid]), (folder, project, if ctx.delegated { "" } else { session }), agy, rt_ctx);
        if !ctx.delegated { if let Some(c) = conflict { return emit(agy, out_event, &c); } }
        let ss_prompt = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim();
        let init_ids = inject_rules(&mut out, &raw_rs, ("session_start", folder, ss_prompt, true), (reachable, hive, session), seen, &[]);
        let c = read_set::format_contracts(rs_path, folder, 900);
        if !c.is_empty() { out += &format!("{c}\n"); }
        if ctx.delegated {
            let (par, nm) = (ctx.parent_sid, first_str(&[e], &["role", "Role", "agent_type"]));
            if let Some(dir) = subagent_owner::delegated_ownership_directive(state_path, hive, par, raw_sid, &nm, ss_prompt) { out += &format!("{dir}\n"); }
            if !par.is_empty() && !raw_sid.is_empty() && par != raw_sid {
                hook_state::track_subagent_start(state_path, par, raw_sid);
                if hook_state::subagent_task(state_path, par, &[raw_sid]).is_some() { subagent_owner::post_subagent(hive, state_path, par, json!({"id": raw_sid, "name": nm, "status": "working", "heartbeat": true, "prompt": hive_protocol::short(ss_prompt, 4000)})); }
            }
            return emit(agy, out_event, &out);
        }
        if reachable && !session.is_empty() {
            if !ss_prompt.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
            else { let _ = seen.mark_once(&format!("rules_init:{session}")); let _ = seen.key_repeated(&format!("initrules:{session}="), &init_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")); }
            let _ = seen.mark_once(&format!("boilerplate:{session}"));
            let _ = seen.key_repeated(&format!("opentasks:{session}="), &hook_state::tasks_list_sig(&tasks));
        }
        if reachable { inject_brief(&mut out, hive, folder, project, session); }
        out += &format!("{}\n", ws_defaults(agy, in_ws, "", hook_state::has_flag(state_path, session, "hive_app_channel")));
        append_open_tasks(&mut out, &tasks);
        let is_compact = e["source"].as_str() == Some("compact");
        let (prompts, constraints) = hook_state::session_state(state_path, session);
        if is_compact { append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts); }
        append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
        if !is_compact && tasks.is_empty() { hook_state::prune_prompts(state_path, session); }
        return emit(agy, out_event, &out);
    }
    if ctx.event == "PreCompact" {
        seen.clear_compacted(session);
        return emit(agy, out_event, "Before compaction: save confirmed rules (`add_rule`) and structured data (`objects`/`memory`, never secrets), and ensure all open asks are tracked in Hive Tasks via `add_tasks`.");
    }
    let (inv, prompt) = (e["invocationNum"].as_i64().unwrap_or(0), e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim());
    if prompt.starts_with("<CONTEXT_SUMMARY>") {
        seen.clear_compacted(session);
        let (raw_rs, tasks, msgs, reachable, conflict) = fetch_scope(hive, (state_path, &[session, raw_sid, prompt_sid]), (folder, project, session), agy, rt_ctx);
        if let Some(c) = conflict { return emit(agy, out_event, &c); }
        let _ = inject_rules(&mut out, &raw_rs, ("after_compact", folder, "", true), (reachable, hive, session), seen, &[]);
        if reachable && !session.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
        if reachable { inject_brief(&mut out, hive, folder, project, session); }
        let mut is_hive_app = false;
        for m in &msgs {
            let raw = m["text"].as_str().unwrap_or("").trim();
            if raw.starts_with("From owner") { is_hive_app = true; }
            if !raw.is_empty() && !prompt.contains(raw) { out += &format!("{}Message: {}\n", if raw.starts_with("From owner") { format!("{}\n", hook_state::HIVE_APP_CHANNEL_TAG) } else { String::new() }, hook_state::materialize_remote_attachments(raw)); if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(raw) { out += h; } } }
        }
        hook_state::set_flag_val(state_path, session, "hive_app_channel", is_hive_app);
        if let Some(att) = hook_state::sync_prompt_attachments(prompt) { out += &att; }
        if let Some(h) = hook_state::browser_autonomy_hint(prompt) { out += h; }
        let tl = if reachable { hook_state::open_task_lines(&tasks) } else { hook_state::offline_open(state_path, session) };
        if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_tasks`):\n{tl}\n"); }
        let (prompts, constraints) = hook_state::session_state(state_path, session);
        append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts);
        append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
        if !session.is_empty() { let _ = seen.mark_once(&format!("boilerplate:{session}")); let _ = seen.key_repeated(&format!("opentasks:{session}="), &hook_state::tasks_list_sig(&tasks)); }
        if in_ws || !tl.is_empty() {
            let inv = if hook_state::has_flag(state_path, session, "hive_app_channel") { DONE_INVARIANT } else { EXTERNAL_CHAT_DONE_INVARIANT };
            out += &format!("Post-compaction recovery: finish all open tasks via `end_tasks`. {inv}\n");
        }
        return emit(agy, out_event, &out);
    }
    if matches!(ctx.event, "UserPromptSubmit" | "PreInvocation") {
        for n in read_set::drain_peer_notices(rs_path, session) { out += &format!("{n}\n"); }
        if hook_state::has_flag(state_path, session, "long_echo_remind") {
            hook_state::set_flag_val(state_path, session, "long_echo_remind", false);
            out += "Hive: Last turn echoed long text in chat after closing tasks — put the full direct answer, root causes, fixes, and visuals visibly in `end_tasks` outcomes (`<details>` ONLY for raw logs/stack traces/SHA dumps) and keep visible chat replies to <=1–2 pointer lines.\n";
        }
    }
    let from_owner = !prompt.is_empty()
        && (ctx.harness == "codex" || e["permission_mode"] != "bypassPermissions")
        && !(ctx.event == "PreInvocation" && e["continuationActive"] == true)
        && !hook_state::is_system_only_prompt(prompt);
    let prompt_hash = if from_owner { format!("{:016x}", fnv1a(prompt)) } else { String::new() };
    let prompt_seen = matches!(ctx.event, "UserPromptSubmit" | "PreInvocation") && from_owner && (
        seen.key_repeated(&format!("last_prompt:{prompt_sid}="), &prompt_hash)
        || (ctx.event == "PreInvocation" && seen.path.is_some() && hook_state::is_repeated_owner_prompt(state_path, prompt_sid, session, prompt, &prompt_hash, inv > 0))
    );
    if matches!(ctx.event, "UserPromptSubmit" | "PreInvocation") && from_owner && !prompt_seen {
        let (raw_rs, tasks, msgs, reachable, conflict) = fetch_scope(hive, (state_path, &[session, raw_sid, prompt_sid]), (folder, project, session), agy, rt_ctx);
        if let Some(c) = conflict { seen.dirty = false; hook_state::mark_task_recorded(state_path, prompt_sid, false); hook_state::prune_prompts(state_path, session); return emit(agy, out_event, &c); }
        if ctx.event == "PreInvocation" && seen.path.is_some() { hook_state::record_last_owner_prompt(state_path, prompt_sid, &prompt_hash); }
        if !folder.is_empty() { hook_state::advance_base_head_if_clean(state_path, folder, session); }
        let already_init = !session.is_empty() && seen.has(&format!("rules_init:{session}"));
        let need_full = session.is_empty() || !reachable || !seen.mark_once(&format!("rules:{session}"));
        let skip_ids = if need_full && already_init { seen.init_rule_ids(session) } else { Vec::new() };
        let _ = inject_rules(&mut out, &raw_rs, (if need_full && !already_init { "after_compact" } else { "on_prompt" }, folder, prompt, need_full), (reachable, hive, session), seen, &skip_ids);
        if need_full && reachable && !already_init { inject_brief(&mut out, hive, folder, project, session); }
        else if reachable {
            let (vit, ap) = (hook_state::cached_get(state_path, "vitals_brief", 30, || hive("GET", "/api/vitals?format=brief", None)), format!("vitals_alert:{session}="));
            let alerts = vitals_alert_lines(&vit, false);
            if !alerts.is_empty() { if !seen.key_repeated(&ap, &format!("{:016x}", fnv1a(&alerts.join("\n")))) { out += &format!("System vitals alerts:\n{}\n", alerts.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")); } }
            else if seen.list.iter().any(|k| k.starts_with(&ap)) { let _ = seen.key_repeated(&ap, ""); }
        }
        if need_full && !already_init { let c = read_set::format_contracts(rs_path, folder, 900); if !c.is_empty() { out += &format!("{c}\n"); } }
        let mut is_hive_app = false;
        for m in &msgs {
            let raw = m["text"].as_str().unwrap_or("").trim();
            if raw.starts_with("From owner") { is_hive_app = true; }
            if !raw.is_empty() && !prompt.contains(raw) { out += &format!("{}Message: {}\n", if raw.starts_with("From owner") { format!("{}\n", hook_state::HIVE_APP_CHANNEL_TAG) } else { String::new() }, hook_state::materialize_remote_attachments(raw)); if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(raw) { out += h; } } }
        }
        hook_state::set_flag_val(state_path, session, "hive_app_channel", is_hive_app);
        if let Some(att) = hook_state::sync_prompt_attachments(prompt) { out += &att; }
        if let Some(h) = hook_state::browser_autonomy_hint(prompt) { out += h; }
        if let Some(pf) = hive_rules::preflight_alignment_guidance(prompt, in_ws) { out += &format!("{pf}\n"); }
        let (prev_prompts, constraints) = hook_state::session_state(state_path, session);
        if need_full && !already_init { append_bullets(&mut out, "Unfinished owner prompts for this session", &prev_prompts); append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints); }
        if let Some(cn) = post_edit::pretool_scoped_commit_gate(state_path, session, folder, "") { out += &format!("{cn}\n"); }
        if let Some(rc) = hook_state::observe_prompt_rule_cue(state_path, session, prompt) { out += &format!("{rc}\n"); }
        if reachable {
            hook_state::record_prompt(state_path, session, prompt); hook_state::set_flag_val(state_path, session, "acted", false); hook_state::set_flag_val(state_path, session, "paused_needs", false);
            if !ctx.env_override {
                if agy { live_sync::flush_agy_reply_mid_turn(session, seen, hive, &tasks, detect_agy_latest_reply(raw_sid).or_else(|| detect_agy_latest_reply(session))); }
                for nt in tasks.iter().filter(|t| t["status"] == "needs") { if let Some(nid) = nt["id"].as_i64() { let _ = hive("POST", &format!("/api/tasks/{nid}/progress"), Some(&json!({"who":"owner","text":prompt,"resume":true}))); } }
            }
            if session.is_empty() || !seen.key_repeated(&format!("opentasks:{session}="), &hook_state::tasks_list_sig(&tasks)) { append_open_tasks(&mut out, &tasks); }
            if let Some(w) = hook_state::uncovered_working_warning(state_path, session, &tasks, prompt) { out += &format!("{w}\n"); }
            let need_bp = session.is_empty() || !seen.mark_once(&format!("boilerplate:{session}"));
            let scope_arg = if !session.is_empty() && !folder.is_empty() { format!("(session=\"{session}\", folder=\"{folder}\")") } else { String::new() };
            if in_ws || !tasks.is_empty() {
                let untracked = !prompt.trim().is_empty() && !prompt_tracked_in_session(hive, session, &tasks, prompt);
                if untracked { hook_state::set_pending_prompt(state_path, prompt_sid, prompt); } else { hook_state::mark_prompt_cleared(state_path, prompt_sid, prompt); }
                let still_untracked = untracked && hook_state::pending_prompt_full(state_path, prompt_sid).is_some();
                if need_full && !already_init && need_bp { out += &format!("{}\n", ws_defaults(agy, true, &scope_arg, is_hive_app)); }
                else if still_untracked { out += &format!("Hive: log new ask via `add_tasks{scope_arg}` before mutating or finishing (clarify genuine ambiguity via `ask_owner`).\n"); }
            } else {
                hook_state::mark_task_recorded(state_path, prompt_sid, false);
                if need_full && !already_init && need_bp { out += &format!("{}\n", ws_defaults(agy, false, "", is_hive_app)); }
            }
        } else {
            hook_state::record_offline(state_path, session, prompt); hook_state::mark_task_recorded(state_path, prompt_sid, false);
            if in_ws || !tasks.is_empty() { out += "Hive offline; owner prompt queued in local hook state until Hive reconnects. Work through every open item until complete.\n"; }
        }
        return emit(agy, out_event, &out);
    }
    let inbox_ttl = if ctx.primary { 5 } else { 2 };
    let (due, dirty_hits) = if !session.is_empty() && inv != 0 { seen.inbox_check(&[prompt_sid, session], inbox_ttl) } else { (false, Vec::new()) };
    if !session.is_empty() && (inv == 0 || due) {
        match hive("GET", &inbox_url(session, agy, rt_ctx, ""), None) {
            Ok(r) => { sync_transfer_flag(state_path, &[session, raw_sid, prompt_sid], &r); if let Some(c) = conflict_notice(&r) { seen.dirty = false; return emit(agy, out_event, &c); } seen.ack_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl); let texts = inbox_texts(&r); hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &texts); for txt in texts { out += &if txt.starts_with("From owner") { format!("{}\nLive message from the owner via Hive Desktop — address this immediately:\n{txt}\n", hook_state::HIVE_APP_CHANNEL_TAG) } else { format!("Message: {txt}\n") }; if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(&txt) { out += h; } } } }
            Err(_) => seen.defer_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl),
        }
    }
    emit(agy, out_event, &out)
}
