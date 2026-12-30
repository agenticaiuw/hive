//! Top-level hook CLI runner, payload parsing helpers, and event dispatcher (PreToolUse, PostToolUse, SubagentStop, Stop, context).
use super::context::{emit, handle_context_events, SeenCache};
use super::pretool::{handle_pretool, norm_tool_base, PRETOOL_CACHE_TTL};
use super::stop::handle_stop;
use super::{agy_home, canonical_folder, detect_agy_subagent_origin, hook_state, infer_project, live_sync, mcp::{call, Hive}, normalize_host, post_edit, preferences, read_set, remember_session_at, subagent_owner, urlencode};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

pub(super) struct HookCtx<'a> {
    pub(super) e: &'a Value,
    pub(super) agy: bool,
    pub(super) raw_sid: &'a str,
    pub(super) session: &'a str,
    pub(super) prompt_sid: &'a str,
    pub(super) primary: bool,
    pub(super) delegated: bool,
    pub(super) parent_sid: &'a str,
    pub(super) env_override: bool,
    pub(super) rt_ctx: (&'a str, bool, &'static str, bool),
    pub(super) harness: &'a str,
    pub(super) folder: &'a str,
    pub(super) project: &'a str,
    pub(super) event: &'a str,
    pub(super) out_event: &'a str,
    pub(super) base_head: &'a str,
    pub(super) seen_file: Option<&'a Path>,
    pub(super) state_path: &'a Path,
    pub(super) rs_path: &'a Path,
}

pub(super) fn hooks_disabled_env() -> bool {
    ["HIVE_DISABLE_HOOKS", "HIVE_TEST_NO_HOOKS"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false")))
}

fn is_test_temp_workspace(folder: &str) -> bool {
    let low = folder.replace('\\', "/").to_ascii_lowercase();
    low.split('/').any(|s| s.starts_with("hive-e2e-")) || ((low.starts_with("/var/folders/") || low.starts_with("/private/var/folders/")) && low.contains("/state/work/"))
}

pub(super) fn dispatch_hook(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
    if hooks_disabled_env() || is_test_temp_workspace(&resolve_folder(e)) { return None; }
    handle_with_seen(e, cli_harness, cli_event, hive, seen_file)
}

pub fn run(args: &[String]) {
    if hooks_disabled_env() { return; }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).ok();
    let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let ev = args.get(1).map(String::as_str).unwrap_or("");
    let to = if norm_event(ev) == "PreToolUse" { 2 } else { 15 };
    let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, to);
    if let Some(reply) = dispatch_hook(&e, args.first().map(String::as_str).unwrap_or(""), ev, &hive, Some(&hive_protocol::conf_path("hook-seen"))) {
        println!("{reply}");
    }
}

fn session_id(e: &Value) -> &str { ["session_id", "sessionId", "conversation_id", "conversationId"].iter().find_map(|k| e[*k].as_str()).unwrap_or("") }
pub(super) fn root_session_id(e: &Value) -> &str { ["rootConversationId", "root_conversation_id"].iter().find_map(|k| e[*k].as_str()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| session_id(e)) }
fn is_agy(e: &Value, cli: &str) -> bool { cli.eq_ignore_ascii_case("antigravity") || ["hookEventName", "lastUserInput", "workspacePaths", "conversationId", "invocationNum", "continuationActive"].iter().any(|k| e.get(*k).is_some()) }
fn resolve_folder(e: &Value) -> String { e["workspacePaths"].as_array().into_iter().flatten().filter_map(Value::as_str).chain(["cwd", "workspace", "project_dir"].iter().filter_map(|k| e[*k].as_str())).map(canonical_folder).find(|s| !s.is_empty()).unwrap_or_default() }

fn norm_event(raw: &str) -> &str {
    match raw.trim() {
        "BeforeAgent" | "beforeSubmitPrompt" | "UserPromptSubmit" => "UserPromptSubmit",
        "BeforeTool" | "preToolUse" | "PreToolUse" => "PreToolUse",
        "AfterTool" | "postToolUse" | "PostToolUse" => "PostToolUse",
        "subagentStop" | "SubagentStop" => "SubagentStop",
        "PreCompress" | "PreCompact" => "PreCompact",
        "AfterAgent" | "stop" | "Stop" => "Stop",
        other => other,
    }
}

pub(super) fn tool_name(e: &Value) -> &str {
    e["tool_name"].as_str().or(e["toolName"].as_str()).or(e["toolCall"]["name"].as_str()).or(e["name"].as_str()).unwrap_or("")
}

pub(super) fn tool_roots(e: &Value) -> [&Value; 5] { [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] }

pub(super) fn is_abs_path(p: &str) -> bool {
    p.starts_with('/')
        || Path::new(p).is_absolute()
        || (p.len() >= 3 && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1] == b':' && matches!(p.as_bytes()[2], b'\\' | b'/'))
        || p.starts_with("\\\\")
}

pub(super) fn touched_path(e: &Value, folder: &str) -> String {
    let raw = tool_roots(e).into_iter()
        .filter_map(|obj| ["file_path", "path", "Path", "TargetFile", "target_file", "AbsolutePath"].iter().find_map(|k| obj[*k].as_str()))
        .find(|s| !s.trim().is_empty()).unwrap_or("");
    resolve_path(raw, folder)
}

pub(super) fn resolve_path(raw: &str, folder: &str) -> String {
    if raw.is_empty() || is_abs_path(raw) || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) }
}

pub(super) fn shell_cmd(e: &Value) -> Option<&str> {
    if tool_name(e) == "apply_patch" { return None; }
    tool_roots(e).into_iter().flat_map(|obj| ["command", "CommandLine"].into_iter().filter_map(|k| obj[k].as_str())).find(|s| !s.trim().is_empty())
}

pub(super) fn tool_domain(e: &Value) -> String {
    for obj in tool_roots(e) {
        for k in ["url", "Url", "site", "host", "target_url"] {
            if let Some(u) = obj[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let h = normalize_host(u);
                if h.contains('.') { return h; }
            }
        }
    }
    String::new()
}

pub(super) fn first_str(objs: &[&Value], keys: &[&str]) -> String {
    objs.iter().flat_map(|o| keys.iter().filter_map(move |k| o[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))).next().unwrap_or("").into()
}

pub(super) fn handle_with_seen(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
    #[cfg(test)] let ov: Option<String> = None;
    #[cfg(not(test))] let ov = std::env::var("HIVE_SESSION_OVERRIDE").ok();
    handle_with_override(e, cli_harness, cli_event, hive, seen_file, ov.as_deref())
}

pub(super) fn handle_with_override(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>, ov: Option<&str>) -> Option<Value> {
    let (agy, raw_sid, raw_folder) = (is_agy(e, cli_harness), session_id(e), resolve_folder(e));
    if is_test_temp_workspace(&raw_folder) { return None; }
    let mut seen = SeenCache::load(seen_file);
    let state_path = seen_file.map(|p| p.with_file_name("hook-state.json")).unwrap_or_else(hook_state::default_path);
    let rs_path = read_set::path_for(seen_file);
    let root_sid = root_session_id(e);
    let known_parent = (!raw_sid.is_empty() && root_sid == raw_sid && e["is_subagent"] != true).then(|| hook_state::resolve_subagent_owner_task(&state_path, "", raw_sid).map(|(p, _, _)| p).filter(|p| p != raw_sid)).flatten();
    let delegated = root_sid != raw_sid || e["is_subagent"] == true || known_parent.is_some()
        || e["agent_id"].as_str().is_some_and(|id| !id.is_empty() && id != raw_sid)
        || e["agent_type"].as_str().is_some_and(|t| !t.is_empty());
    let parent_sid = if root_sid != raw_sid { root_sid } else { known_parent.as_deref().unwrap_or(root_sid) };
    let env_sid = (!delegated).then_some(ov).flatten().map(hook_state::strip_session_id).filter(|s| !s.is_empty());
    if !delegated && env_sid.is_none() && !raw_sid.is_empty() {
        if let Some(al) = hook_state::detect_continuation_alias(e, &norm_tool_base(e, &tool_name(e).to_ascii_lowercase()), shell_cmd(e)) {
            hook_state::set_session_alias(&state_path, raw_sid, &al);
        }
    }
    let alias_sid = (!delegated && env_sid.is_none()).then(|| hook_state::session_alias(&state_path, raw_sid)).flatten();
    let primary = env_sid.is_none();
    let session = env_sid.as_deref().or(alias_sid.as_deref()).unwrap_or(raw_sid);
    let prompt_sid = if raw_sid.is_empty() { session } else { raw_sid };
    let rt_ctx = (raw_sid, primary, hook_state::detect_runtime_kind(agy, raw_sid, env_sid.is_some(), agy_home().as_deref()), alias_sid.is_some());
    let folder = if delegated {
        if !raw_folder.is_empty() { raw_folder } else {
            hook_state::session_folder(&state_path, parent_sid)
                .or_else(|| hook_state::session_folder(&state_path, session))
                .or_else(|| if agy { detect_agy_subagent_origin(raw_sid).and_then(|(p, _)| hook_state::session_folder(&state_path, &p)) } else { None })
                .unwrap_or_default()
        }
    } else {
        hook_state::session_folder(&state_path, session).unwrap_or_else(|| {
            if !raw_folder.is_empty() && !session.is_empty() { hook_state::set_session_folder(&state_path, session, &raw_folder); }
            raw_folder
        })
    };
    let harness = if !cli_harness.is_empty() { cli_harness } else if agy { "antigravity" } else { "claude" };
    let project = infer_project(&folder);
    if let Some(sf) = seen_file.filter(|_| !delegated).map(|p| p.with_file_name("active-sessions.json")) {
        remember_session_at(&sf, harness, &folder, session);
    }
    let raw_event = if !cli_event.is_empty() { cli_event } else { e["hookEventName"].as_str().or(e["hook_event_name"].as_str()).or(e["event"].as_str()).unwrap_or("") };
    let event = norm_event(raw_event);
    preferences::observe(&state_path, session, event, e, &folder);
    let out_event = e["hook_event_name"].as_str().or(e["hookEventName"].as_str()).unwrap_or(event);
    let base_head = if !folder.is_empty() { hook_state::session_base_head(&state_path, &folder, session) } else { String::new() };
    let ctx = HookCtx { e, agy, raw_sid, session, prompt_sid, primary, delegated, parent_sid, env_override: env_sid.is_some(), rt_ctx, harness, folder: &folder, project: &project, event, out_event, base_head: &base_head, seen_file, state_path: &state_path, rs_path: &rs_path };
    match event {
        "PreToolUse" => handle_pretool(&ctx, hive, &mut seen),
        "PostToolUse" => handle_posttool(&ctx, hive, &mut seen),
        "SubagentStop" => handle_subagent_stop(&ctx, hive),
        "Stop" => handle_stop(&ctx, hive, &mut seen),
        _ => handle_context_events(&ctx, hive, &mut seen),
    }
}

fn handle_posttool(ctx: &HookCtx<'_>, hive: Hive, seen: &mut SeenCache) -> Option<Value> {
    let (e, session, folder, state_path, rs_path) = (ctx.e, ctx.session, ctx.folder, ctx.state_path, ctx.rs_path);
    let (mut notes, tname) = (read_set::on_post_tool(rs_path, session, folder, e), tool_name(e));
    let ok = e["is_error"] != true && e["error"].as_str().is_none_or(|s| s.trim().is_empty());
    let sub_sid = e["agent_id"].as_str().filter(|id| !id.is_empty() && *id != ctx.raw_sid).unwrap_or(ctx.raw_sid);
    if !ctx.delegated {
        if ok && hook_state::tool_saves_rule(e, &norm_tool_base(e, tname)) { hook_state::clear_pending_rule_cue(state_path, session); }
        let _ = subagent_owner::observe_subagent_tool(hive, state_path, session, e, tname, true);
    } else {
        let (pt_cmd, pt_files) = (shell_cmd(e).unwrap_or(""), post_edit::post_edit_paths(e, tname, folder));
        let pt_target = pt_files.first().cloned().unwrap_or_else(|| touched_path(e, folder));
        if let Some((tid, pay)) = hook_state::subagent_heartbeat_payload(state_path, ctx.parent_sid, sub_sid, tname, &pt_target, pt_cmd, 20) {
            let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": pay.to_string()})));
        }
        let step_files = if !pt_files.is_empty() { pt_files } else if !pt_target.is_empty() { vec![pt_target] } else { Vec::new() };
        live_sync::emit_subagent_tool_step(state_path, ctx.parent_sid, sub_sid, (&norm_tool_base(e, tname), &step_files, folder, pt_cmd), !ok, hive);
    }
    if ok && post_edit::is_post_edit_tool(&tname.to_ascii_lowercase()) {
        let pe_files = post_edit::post_edit_paths(e, tname, folder);
        notes.extend(post_edit::check_edited_files(folder, &pe_files));
        if !pe_files.is_empty() {
            let pe_pairs: Vec<(String, isize)> = pe_files.iter().map(|p| (p.clone(), 0)).collect();
            hook_state::record_touched(state_path, if ctx.delegated { sub_sid } else { session }, &pe_pairs);
            if !ctx.delegated {
                let act_subs = hook_state::active_subagent_count(state_path, session);
                let ot = if act_subs > 0 { Value::Null } else { hook_state::cached_get(state_path, &format!("open_tasks:{session}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None)) };
                if let Some(adv) = post_edit::lead_direct_write_advisory(state_path, session, folder, &pe_files, ot.as_array().map(Vec::as_slice).unwrap_or(&[]), act_subs) {
                    if !seen.mark_once(&format!("lead_dw_adv:{session}")) { notes.push(adv); }
                }
            }
        }
        if !folder.is_empty() { let _ = crate::checkpoints::snapshot(Path::new(folder), session, &format!("after {tname}")); }
    }
    (!notes.is_empty()).then(|| emit(ctx.agy, ctx.out_event, &notes.join("\n"))).flatten()
}

fn handle_subagent_stop(ctx: &HookCtx<'_>, hive: Hive) -> Option<Value> {
    let e = ctx.e;
    let (parent, sub_id) = (root_session_id(e), first_str(&[e], &["agent_id", "subagent_id", "conversationId", "conversation_id", "tool_use_id"]));
    if !parent.is_empty() && !sub_id.is_empty() && sub_id != parent {
        hook_state::track_subagent_end(ctx.state_path, parent, &sub_id);
        let err = e["error"].as_str().map(str::trim).unwrap_or("");
        let sum = if !err.is_empty() { hive_protocol::short(err, 2000) } else { hive_protocol::short(&first_str(&[e], &["last_assistant_message", "summary", "output"]), 2000) };
        subagent_owner::post_subagent(hive, ctx.state_path, parent, json!({"id": sub_id, "name": hive_protocol::short(&first_str(&[e], &["role", "Role", "agent_type", "name"]), 72), "status": if !err.is_empty() { "error" } else { "done" }, "summary": sum}));
    }
    None
}
