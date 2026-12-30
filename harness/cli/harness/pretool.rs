//! PreToolUse hook handler: inbox steering, lock/bloat/protected-file guards, approvals, task-tracker gate, JIT rules, and rationale.
pub(super) use super::pretool_util::{deny_pretool, norm_tool_base, PRETOOL_CACHE_TTL};
use super::context::{emit, inbox_texts, inbox_url, is_heavy_tool_or_cmd, prompt_tracked_in_session, read_cached_vitals, send_telemetry, vitals_alert_lines, SeenCache};
use super::dispatch::{root_session_id, shell_cmd, tool_domain, tool_name, tool_roots, HookCtx};
use super::hook_state::{self, conflict_notice, fnv1a, sync_transfer_flag};
use super::pretool_util::{can_run_before_add_tasks, edits, extract_task_meta, inner_mcp_tool, is_ask_owner, is_work_tool, task_tracking_call};
use super::{approvals, detect_agy_latest_reply, live_sync, mcp::Hive, normalize_rel_path, post_edit, read_set, remember_session_at, subagent_owner, urlencode};
use hive_rules::{bloat_report_scoped, git_commit_target, is_protected_path, match_jit_rules};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn handle_pretool(ctx: &HookCtx<'_>, hive: Hive, seen: &mut SeenCache) -> Option<Value> {
    let (e, agy, raw_sid, session, prompt_sid, folder, project, base_head, state_path, rs_path, rt_ctx) = (ctx.e, ctx.agy, ctx.raw_sid, ctx.session, ctx.prompt_sid, ctx.folder, ctx.project, ctx.base_head, ctx.state_path, ctx.rs_path, ctx.rt_ctx);
    let mut notes = Vec::new();
    let inbox_ttl = if ctx.primary { 5 } else { 2 };
    let (inbox_due, dirty_hits) = if !ctx.delegated { seen.inbox_check(&[prompt_sid, session], inbox_ttl) } else { (false, Vec::new()) };
    if inbox_due {
        if agy {
            match hive("GET", &inbox_url(session, true, rt_ctx, "peek=1"), None) {
                Ok(r) => {
                    sync_transfer_flag(state_path, &[session, raw_sid, prompt_sid], &r);
                    if let Some(c) = conflict_notice(&r) { seen.dirty = false; return Some(deny_pretool(true, c)); }
                    seen.ack_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl);
                    let msgs = inbox_texts(&r);
                    if let Some(hdr) = hook_state::live_inbox_steer_header(&msgs) {
                        let consumed = hive("GET", &inbox_url(session, true, rt_ctx, ""), None).ok().map(|c| inbox_texts(&c)).unwrap_or_default();
                        let delivered = if consumed.is_empty() { msgs } else { consumed };
                        hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &delivered);
                        let is_owner = hdr.starts_with("Live message from the owner");
                        if ctx.primary && is_owner {
                            let ot = hook_state::cached_get(state_path, &format!("open_tasks:{session}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None));
                            live_sync::flush_agy_reply_mid_turn(session, seen, hive, ot.as_array().map(Vec::as_slice).unwrap_or(&[]), detect_agy_latest_reply(raw_sid).or_else(|| detect_agy_latest_reply(session)));
                        }
                        let ch = if is_owner { format!("{}\n", hook_state::HIVE_APP_CHANNEL_TAG) } else { String::new() };
                        return Some(deny_pretool(true, format!("{ch}{hdr} — address this immediately, then retry your tool call if still needed:\n{}", delivered.join("\n"))));
                    }
                }
                Err(_) => seen.defer_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl),
            }
        } else {
            match hive("GET", &inbox_url(session, false, rt_ctx, ""), None) {
                Ok(r) => {
                    sync_transfer_flag(state_path, &[session, raw_sid, prompt_sid], &r);
                    if let Some(c) = conflict_notice(&r) { seen.dirty = false; return Some(deny_pretool(false, c)); }
                    seen.ack_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl);
                    let texts = inbox_texts(&r);
                    hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &texts);
                    for txt in texts { notes.push(if txt.starts_with("From owner") { format!("{}\nHive inbox: {txt}", hook_state::HIVE_APP_CHANNEL_TAG) } else { format!("Hive inbox / unblocked dependency: {txt}") }); }
                }
                Err(_) => seen.defer_inbox_dirty(prompt_sid, &dirty_hits, inbox_ttl),
            }
        }
    }
    let sub_sid = e["agent_id"].as_str().filter(|id| !id.is_empty() && *id != raw_sid).unwrap_or(raw_sid);
    let touch_sid = if ctx.delegated { sub_sid } else { session };
    let files = edits(e, folder);
    let target = files.first().map_or("", |(p, _)| p.as_str());
    let tname = tool_name(e).to_ascii_lowercase();
    let is_edit = tname == "apply_patch" || files.iter().any(|(_, n)| *n > 0) || ["edit", "write", "replace"].iter().any(|k| tname.contains(k));
    if !is_edit { if let Some(msg) = hook_state::intercept_remote_file_read(&tname, target) { return Some(deny_pretool(agy, msg)); } }
    let inner = inner_mcp_tool(e, &tname);
    if !ctx.delegated && (task_tracking_call(e, &tname).is_some() || inner.ends_with("set_project_workspace")) {
        let (quotes, exp_folder) = extract_task_meta(e);
        if let Some(prepay) = task_tracking_call(e, &tname) { hook_state::mark_task_recorded_with(state_path, prompt_sid, prepay, &quotes); hook_state::clear_parallel_nudge(state_path, session); hook_state::invalidate_cache(state_path, &format!("open_tasks:{session}")); }
        if !exp_folder.is_empty() && exp_folder != folder && (Path::new(&exp_folder).is_dir() || !Path::new(folder).is_dir()) {
            hook_state::set_session_folder(state_path, session, &exp_folder);
            if let Some(sf) = ctx.seen_file.map(|p| p.with_file_name("active-sessions.json")) { remember_session_at(&sf, ctx.harness, &exp_folder, session); }
        }
    }
    if !ctx.delegated && hook_state::tool_saves_rule(e, &norm_tool_base(e, &tname)) { hook_state::clear_pending_rule_cue(state_path, session); }
    if !ctx.delegated && norm_tool_base(e, &tname) == "end_tasks" { hook_state::invalidate_cache(state_path, &format!("open_tasks:{session}")); hook_state::clear_stop_blocks(state_path, session); }
    if !ctx.delegated && is_ask_owner(e, &tname) { hook_state::mark_task_recorded(state_path, prompt_sid, false); hook_state::set_flag(state_path, session, "paused_needs"); }
    if is_edit { hook_state::set_flag(state_path, session, "edited"); }
    if is_work_tool(e, &tname, is_edit) { hook_state::set_flag(state_path, session, "acted"); hook_state::clear_stop_blocks(state_path, session); }
    if is_edit {
        if let Some((target, _)) = files.iter().find(|(p, _)| is_protected_path(p)) { return Some(deny_pretool(agy, format!("Blocked edit to protected file `{target}` (`SPECS.md` and `AGENTS.md` are read-only to agents)."))); }
        let locks = hook_state::cached_get(state_path, "locks", PRETOOL_CACHE_TTL, || hive("GET", "/api/locks", None));
        let my_aid: i64 = std::env::var("HIVE_AGENT_ID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        for (target, _) in files.iter().filter(|(p, _)| !p.is_empty()) {
            let norm_t = normalize_rel_path(target);
            for l in locks.as_array().into_iter().flatten() {
                let raw_lk = l["lock"].as_str().unwrap_or("");
                if !raw_lk.starts_with("file ") && !raw_lk.contains('/') && !raw_lk.contains('.') { continue; }
                let (lk, holder) = (normalize_rel_path(raw_lk), l["agent"].as_i64().unwrap_or(0));
                if !lk.is_empty() && (my_aid == 0 || holder != my_aid) && (norm_t == lk || norm_t.ends_with(&format!("/{lk}")) || lk.ends_with(&format!("/{norm_t}"))) { return Some(deny_pretool(agy, format!("Blocked edit to locked file `{target}` (currently locked by Hive agent #{holder}). Coordinate via `sessions` or wait for unlock."))); }
            }
        }
        hook_state::record_touched(state_path, touch_sid, &files);
        if let Some(msg) = bloat_report_scoped(folder, base_head, &files, &hook_state::touched_files(state_path, touch_sid)) { return Some(deny_pretool(agy, msg)); }
        if !ctx.delegated {
            let gate_target = files.iter().map(|(p, _)| p.as_str()).find(|p| !post_edit::is_scoped_commit_gate_exempt(p)).unwrap_or(target);
            if let Some(msg) = post_edit::pretool_scoped_commit_gate(state_path, session, folder, gate_target) { return Some(deny_pretool(agy, msg)); }
        }
        approvals::observe_pre_edit(state_path, &[session, raw_sid, root_session_id(e)], folder, &files);
    }
    let base_t = norm_tool_base(e, &tname);
    if let Some(deny) = approvals::gate_mac_window_pretool(state_path, hive, agy, e, &base_t, shell_cmd(e)) { return Some(deny); }
    if let Some(deny) = approvals::gate_external_mcp_outbound(state_path, hive, agy, (ctx.harness, &[session, raw_sid, root_session_id(e)], folder), e, tool_name(e)) { return Some(deny); }
    if let Some(cmd) = shell_cmd(e) {
        if let Some(deny) = approvals::gate_shell_command(state_path, hive, agy, (ctx.harness, &[session, raw_sid, root_session_id(e)], folder), cmd, &approvals::extract_tool_purpose(e)) { return Some(deny); }
        if let Some((dir, commit_all)) = git_commit_target(cmd, folder) {
            if !dir.is_empty() && Path::new(&dir).is_dir() {
                let msg = approvals::check_bloat_staged_for_cmd(hive, &dir, cmd).or_else(|| {
                    if !commit_all { return None; }
                    let bh = if dir == folder { base_head.to_string() } else { hook_state::session_base_head(state_path, &dir, session) };
                    bloat_report_scoped(&dir, &bh, &[], &hook_state::touched_files(state_path, session))
                });
                if let Some(msg) = msg { return Some(deny_pretool(agy, msg)); }
            }
        }
    }
    if !ctx.delegated && !can_run_before_add_tasks(e, &tname) {
        if let Some((preview, full)) = hook_state::pending_prompt_full(state_path, prompt_sid) {
            match hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None) {
                Ok(v) if prompt_tracked_in_session(hive, session, v.as_array().map(Vec::as_slice).unwrap_or(&[]), &full) => hook_state::mark_prompt_cleared(state_path, prompt_sid, &full),
                Ok(_) => return Some(deny_pretool(agy, format!("Hive task tracker: call `add_tasks(session=\"{session}\", folder=\"{folder}\")` FIRST to record the owner's latest prompt before running `{tname}` (untracked prompt: \"{preview}\")."))),
                Err(_) => hook_state::mark_task_recorded(state_path, prompt_sid, false),
            }
        }
    }
    if !ctx.delegated {
        let tracked = subagent_owner::observe_subagent_tool(hive, state_path, session, e, &tname, false);
        if matches!(base_t.as_str(), "schedule" | "swarm_wait") { hook_state::mark_waiting_bg(state_path, session); }
        else if matches!(base_t.as_str(), "invoke_subagent" | "run_workflow" | "spawn_subagent" | "spawn_agent" | "agent" | "swarm") { if !tracked { hook_state::track_subagent_start(state_path, session, &format!("sub-{base_t}-{:016x}", fnv1a(&e.to_string()))); } }
        else if !can_run_before_add_tasks(e, &tname) && hive_rules::classify_tool_effect(&base_t, tool_roots(e).into_iter().find(|v| v.is_object()).unwrap_or(&Value::Null)) != hive_rules::EffectClass::ReadOnly && !shell_cmd(e).is_some_and(hook_state::is_read_only_shell_cmd) && (is_work_tool(e, &tname, is_edit) || base_t.starts_with("browser_")) {
            let ot = hook_state::cached_get(state_path, &format!("open_tasks:{session}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None));
            if let Some(reason) = hook_state::parallel_subagent_gate(state_path, session, &base_t, ot.as_array().map(Vec::as_slice).unwrap_or(&[])) { return Some(deny_pretool(agy, reason)); }
        }
    } else if let Some((tid, pay)) = hook_state::subagent_heartbeat_payload(state_path, ctx.parent_sid, sub_sid, &tname, target, shell_cmd(e).unwrap_or(""), 20) {
        let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": pay.to_string()})));
    }
    let (cmd_s, dom_s) = (shell_cmd(e).unwrap_or(""), tool_domain(e));
    if is_heavy_tool_or_cmd(&base_t, cmd_s) {
        let alerts = vitals_alert_lines(&read_cached_vitals(state_path, 30), true);
        if !alerts.is_empty() { notes.push(format!("System vitals alert:\n{}", alerts.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"))); }
    }
    if !target.is_empty() || !tname.is_empty() || !cmd_s.is_empty() || !dom_s.is_empty() {
        let raw_rs = hook_state::cached_get(state_path, &format!("rules:{folder}:{project}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None));
        let rows = raw_rs.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let added_txt = if is_edit { hook_state::extract_added_edit_text(e, &tname) } else { String::new() };
        if let Some(v) = hive_rules::evaluate_pretool_checks(&hive_rules::compile_rule_checks(rows), target, &tname, cmd_s, &added_txt) {
            if let Ok(rid) = v.rule_id.trim_start_matches('R').parse::<i64>() { send_telemetry(hive, &[rid], "check", session, &v.message, false); }
            return Some(deny_pretool(agy, format!("Blocked by compiled rule [{}]: {}", v.rule_id, v.message)));
        }
        let (mut hits, mut rids, mut matched) = (Vec::new(), Vec::new(), match_jit_rules(rows, target, &tname, cmd_s, &dom_s));
        if is_edit { matched.extend(hive_rules::workspace_pins(rows, if target.is_empty() { folder } else { target }, "before_edit", "")); }
        for r in matched {
            let rid = r["id"].as_i64().unwrap_or(0);
            if !session.is_empty() && seen.mark_once(&format!("toolrule:{session}:{rid}")) { continue; }
            if rid > 0 { rids.push(rid); }
            hits.push(hive_rules::format_rule_with_why(r));
        }
        if !hits.is_empty() {
            let ctx_lbl = if !target.is_empty() { target } else if !dom_s.is_empty() { dom_s.as_str() } else { tname.as_str() };
            send_telemetry(hive, &rids, "before_edit", session, ctx_lbl, true);
            notes.push(format!("Hive rules for `{ctx_lbl}` (cite `[R<id>]` when enforcing):\n{}", hits.join("\n")));
        }
    }
    if is_edit && !target.is_empty() && !folder.is_empty() && !seen.mark_once(&format!("rationale:{session}:{}", hive_rules::rationale::normalize_repo_rel(Path::new(folder), target))) {
        let bcs = hook_state::cached_get(state_path, "bug_classes", PRETOOL_CACHE_TTL, || hive("GET", "/api/objects?kind=bug_class", None));
        if let Some(rat) = hive_rules::rationale::build_file_rationale(Path::new(folder), target, bcs.as_array().map(Vec::as_slice).unwrap_or(&[])) { notes.push(rat); }
    }
    notes.extend(read_set::on_pre_tool(rs_path, session, folder, e, true));
    if ctx.delegated {
        let fpaths: Vec<String> = files.iter().map(|(p, _)| p.clone()).filter(|p| !p.is_empty()).collect();
        live_sync::emit_subagent_tool_step(state_path, ctx.parent_sid, sub_sid, (&base_t, &fpaths, folder, cmd_s), false, hive);
    } else if ctx.primary && !session.is_empty() && live_sync::classify_lead_step(&base_t, target, folder, cmd_s).is_some() && live_sync::lead_heartbeat_due(state_path, session, live_sync::LEAD_HEARTBEAT_SECS) {
        let ot = hook_state::cached_get(state_path, &format!("open_tasks:{session}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None));
        let open_slice = ot.as_array().map(Vec::as_slice).unwrap_or(&[]);
        live_sync::emit_lead_step_heartbeat(state_path, session, open_slice, (&base_t, target, folder, cmd_s), live_sync::LEAD_HEARTBEAT_SECS, hive);
        if agy { live_sync::flush_agy_reply_mid_turn(session, seen, hive, open_slice, detect_agy_latest_reply(raw_sid).or_else(|| detect_agy_latest_reply(session))); }
    }
    (!notes.is_empty()).then(|| emit(agy, ctx.out_event, &notes.join("\n"))).flatten()
}
