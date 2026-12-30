//! External-harness PreToolUse floating 1-click Approval HUD gate (`POST /api/approvals` + poll).
use super::{canonical_folder, hook::{deny_pretool, PRETOOL_CACHE_TTL}, hook_state, mcp::Hive, urlencode};
use hive_protocol::rules::{analyze_shell_paths, bloat_report_staged_with_resolver, check_mac_apple_foreground, check_mac_background_window_cmd, check_mac_background_window_cmd_local, classify_external_mcp_outbound, git_push_target, has_sql_drop, is_hive_restart_shell, is_one_way_shell_in, is_production_deploy_shell_in, is_protected_path, is_valid_approval_id, sha256_hex};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

#[cfg(not(test))] const POLL: (Duration, Duration, usize) = (Duration::from_millis(500), Duration::from_secs(12), 32);
#[cfg(test)] const POLL: (Duration, Duration, usize) = (Duration::from_millis(0), Duration::from_millis(0), 2);
fn payload_hash(session: &str, cmd: &str) -> String { sha256_hex(format!("shell\0{}\0{}", session.trim(), cmd.replace("\\\r\n", " ").replace("\\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ")).as_bytes()) }
pub(super) fn extract_tool_purpose(e: &Value) -> String {
    let candidates = [
        e["tool_input"]["toolSummary"].as_str(),
        e["tool_input"]["description"].as_str(),
        e["toolCall"]["args"]["toolSummary"].as_str(),
        e["toolCall"]["args"]["description"].as_str(),
        e["input"]["toolSummary"].as_str(),
        e["input"]["description"].as_str(),
        e["arguments"]["toolSummary"].as_str(),
        e["arguments"]["description"].as_str(),
        e["description"].as_str(),
    ];
    for raw in candidates.into_iter().flatten() {
        let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cleaned.is_empty() { return hive_protocol::short(&cleaned, 200); }
    }
    String::new()
}
pub(super) fn derive_project_name(folder: &str) -> String {
    let clean = folder.trim().strip_prefix(r"\\?\").unwrap_or(folder.trim());
    if clean.is_empty() { return String::new(); }
    if Path::new(clean).is_dir() {
        if let Ok(out) = std::process::Command::new("git").args(["-C", clean, "rev-parse", "--show-toplevel"]).output() {
            if out.status.success() {
                let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if let Some(name) = Path::new(&top).file_name().and_then(|n| n.to_str()).map(str::trim).filter(|s| !s.is_empty()) {
                    return name.to_string();
                }
            }
        }
    }
    let inferred = super::infer_project(clean);
    if !inferred.is_empty() { return inferred; }
    Path::new(clean).file_name().and_then(|n| n.to_str()).map(str::trim).unwrap_or("").to_string()
}
fn harness_label(h: &str) -> &str { match h.trim().to_ascii_lowercase().as_str() { "antigravity" => "Antigravity", "claude" => "Claude Code", "codex" => "Codex", "cursor" => "Cursor", "gemini" => "Gemini CLI", _ if !h.trim().is_empty() => h.trim(), _ => "External Agent" } }
fn session_ref(h: &str, s: &str) -> String { let s = s.trim(); if s.is_empty() || s.contains(':') || h.trim().is_empty() { s.into() } else { format!("{}:{s}", h.trim()) } }
fn action_auto_allowed(state_path: &Path, hive: Hive, action: &str) -> bool {
    if matches!(action, "destructive_shell" | "outbound_message" | "one_way_door" | "publish_action") { return false; }
    let st = hook_state::cached_get(state_path, "autonomy_policies", PRETOOL_CACHE_TTL, || {
        let v = match hive("GET", "/api/autonomy", None) { Ok(v) if v.get("autonomy_mode").is_some() || v.get("approval_policies").is_some() => v, _ => hive("GET", "/api/state", None)? };
        Ok(json!({"autonomy_mode": v["autonomy_mode"], "approval_policies": v["approval_policies"]}))
    });
    matches!((action, st["autonomy_mode"].as_str().unwrap_or("standard")), ("git_push", "high" | "autopilot") | ("restart_hive", "autopilot"))
        || st["approval_policies"].as_array().into_iter().flatten().any(|p| { let a = p["action"].as_str().unwrap_or(""); (a == action || (action == "git_push" && a == "non_force_git_push")) && (p["allowed"] == true || p["allow"] == true) })
}
fn is_strictly_within(target: &str, folder: &str) -> bool {
    !target.is_empty() && !folder.is_empty() && target != folder
        && target.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}
fn highest_nonexistent_within(target: &str, folder_norm: &str) -> Option<String> {
    if folder_norm.is_empty() || is_protected_path(target) { return None; }
    let norm = hook_state::normalize_path_prefix(target);
    if !is_strictly_within(&norm, folder_norm) || std::fs::symlink_metadata(&norm).is_ok() { return None; }
    let mut cur = PathBuf::from(&norm);
    let mut highest = norm;
    while cur.pop() {
        let s = canonical_folder(&cur.to_string_lossy());
        if !is_strictly_within(&s, folder_norm) || std::fs::symlink_metadata(&cur).is_ok() { break; }
        highest = s;
    }
    Some(highest)
}
fn git_folder_and_rel(target: &str, folder: &str) -> (String, String) {
    let git_dir = folder.strip_prefix(r"\\?\").unwrap_or(folder).to_string();
    let rel = target.strip_prefix(folder).and_then(|r| r.strip_prefix('/').or_else(|| r.strip_prefix('\\'))).unwrap_or(target.strip_prefix(r"\\?\").unwrap_or(target)).replace('\\', "/");
    (git_dir, rel)
}
fn has_git_tracked_files(target: &str, folder: &str) -> bool {
    let (git_dir, rel) = git_folder_and_rel(target, folder);
    if git_dir.is_empty() || !Path::new(&git_dir).ancestors().any(|a| a.join(".git").exists()) { return false; }
    std::process::Command::new("git").args(["-C", &git_dir, "ls-files", "--", &rel]).output()
        .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}
fn is_gitignored_build_target(target: &str, folder: &str) -> bool {
    let base = Path::new(target).file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(base.as_str(), "build" | "out" | "venv" | ".venv" | "tmp" | "temp" | ".cache" | "cache" | "logs" | "artifacts") { return false; }
    let (git_dir, rel) = git_folder_and_rel(target, folder);
    if git_dir.is_empty() || !Path::new(&git_dir).ancestors().any(|a| a.join(".git").exists()) { return false; }
    let ignored = std::process::Command::new("git").args(["-C", &git_dir, "check-ignore", "-q", "--", &rel]).status().is_ok_and(|s| s.success());
    ignored && !has_git_tracked_files(target, folder)
}
fn is_workspace_safe_rm(state_path: &Path, sessions: &[&str], folder_norm: &str, rm_idx: usize, res: &str, same_cmd_new: &[(usize, String)]) -> bool {
    if folder_norm.is_empty() { return false; }
    let norm = hook_state::normalize_path_prefix(res);
    if !is_strictly_within(&norm, folder_norm) || is_protected_path(&norm) { return false; }
    let created_earlier_in_cmd = same_cmd_new.iter().any(|(c_idx, c)| *c_idx < rm_idx && (norm == *c || norm.strip_prefix(c.as_str()).is_some_and(|r| r.starts_with('/') || r.starts_with('\\'))));
    let created_in_session = hook_state::is_session_created(state_path, sessions, &norm) && !has_git_tracked_files(&norm, folder_norm);
    created_earlier_in_cmd || created_in_session || is_gitignored_build_target(&norm, folder_norm)
}
pub(super) fn observe_pre_edit(state_path: &Path, sessions: &[&str], folder: &str, files: &[(String, isize)]) {
    let folder_norm = hook_state::normalize_path_prefix(folder);
    if folder_norm.is_empty() { return; }
    let created: Vec<String> = files.iter().filter_map(|(raw, _)| {
        let abs = if Path::new(raw).is_absolute() { raw.clone() } else { PathBuf::from(&folder_norm).join(raw.trim_start_matches("./")).to_string_lossy().into_owned() };
        highest_nonexistent_within(&abs, &folder_norm)
    }).collect();
    if !created.is_empty() { hook_state::record_created(state_path, sessions, &created); }
}
fn classify_gated_shell(state_path: &Path, hive: Hive, sessions: &[&str], folder: &str, cmd: &str) -> (Option<(&'static str, String, String)>, Vec<String>) {
    let folder_norm = hook_state::normalize_path_prefix(folder);
    let analysis = analyze_shell_paths(cmd, (!folder_norm.is_empty()).then_some(folder_norm.as_str()));
    let same_cmd_new: Vec<(usize, String)> = if folder_norm.is_empty() { Vec::new() } else {
        analysis.created_targets.iter().filter_map(|(idx, p)| highest_nonexistent_within(p, &folder_norm).map(|h| (*idx, h))).collect()
    };
    let created_paths: Vec<String> = same_cmd_new.iter().map(|(_, p)| p.clone()).collect();
    let rm: Vec<String> = analysis.rm_targets.into_iter().filter_map(|(rm_idx, raw, resolved)| {
        if resolved.as_deref().is_some_and(|res| is_workspace_safe_rm(state_path, sessions, &folder_norm, rm_idx, res, &same_cmd_new)) {
            return None;
        }
        Some(raw)
    }).collect();
    if !rm.is_empty() {
        return (Some(("destructive_shell", "destructive rm -rf".into(), format!("Delete {} permanently (bypasses Trash)", hive_protocol::short(&rm.join(", "), 90)))), created_paths);
    }
    if git_push_target(cmd).is_some_and(|(f, _)| f) {
        return (Some(("destructive_shell", "force git push".into(), "Force-push Git changes (overwrites remote history)".into())), created_paths);
    }
    let (dt, dd) = has_sql_drop(cmd);
    if dt || dd {
        let sum = if dd { "Drop a database (deletes all tables and records)" } else { "Drop a database table (deletes its records)" };
        return (Some(("destructive_shell", "destructive SQL drop".into(), sum.into())), created_paths);
    }
    let cwd = (!folder_norm.is_empty()).then_some(folder_norm.as_str());
    if let Some(why) = is_production_deploy_shell_in(cmd, cwd) {
        return (Some(("publish_action", why.into(), format!("{why} (requires explicit owner approval)"))), created_paths);
    }
    if let Some(why) = is_one_way_shell_in(cmd, cwd) {
        if is_hive_restart_shell(cmd).is_some() {
            if !action_auto_allowed(state_path, hive, "restart_hive") {
                return (Some(("restart_hive", why.into(), why.into())), created_paths);
            }
        } else if !(why.contains("git push") && action_auto_allowed(state_path, hive, "git_push")) {
            return (Some((if why.starts_with("outbound email/message") { "outbound_message" } else { "one_way_door" }, why.into(), why.into())), created_paths);
        }
    }
    if let Some((false, dest)) = git_push_target(cmd) {
        if !action_auto_allowed(state_path, hive, "git_push") {
            let suf = if dest.is_empty() { String::new() } else { format!(" ({dest})") };
            return (Some(("git_push", format!("non-force git push{suf}"), format!("Push Git commits to remote{suf}"))), created_paths);
        }
    }
    (None, created_paths)
}
enum PollRow { Found(Value), Missing, Unreachable }
fn fetch_approval(hive: Hive, aid: &str) -> PollRow {
    if let Ok(v) = hive("GET", &format!("/api/approvals/{}", urlencode(aid)), None) { if v.is_object() && (v["id"].as_str() == Some(aid) || v["status"].is_string()) { return PollRow::Found(v); } }
    match hive("GET", "/api/approvals", None) {
        Ok(list) => if let Some(arr) = list.as_array() { arr.iter().find(|r| r["id"].as_str() == Some(aid)).cloned().map_or(PollRow::Missing, PollRow::Found) }
            else if list.is_object() && list["id"].as_str() == Some(aid) { PollRow::Found(list) } else { PollRow::Unreachable },
        Err(_) => PollRow::Unreachable,
    }
}
enum Decision { Allow, Deny(Value), Pending }
fn waiting_deny(agy: bool, why: &str) -> Value { deny_pretool(agy, format!("Waiting for your 1-click approval in Hive's floating HUD ({why}) — click Approve there and retry, or confirm here.")) }
fn interpret_row(state_path: &Path, session: &str, hash: &str, aid: &str, row: &Value, agy: bool) -> Decision {
    let note = ["comment", "note", "reason"].into_iter().find_map(|k| row[k].as_str().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("");
    let fmt = |base: &str| if note.is_empty() { format!("{base}.") } else { format!("{base}: {note}") };
    match row["status"].as_str().unwrap_or("pending").trim().to_ascii_lowercase().as_str() {
        "approved" | "used" if !hook_state::is_approval_consumed(state_path, session, aid) => { hook_state::mark_approval_consumed(state_path, session, hash, aid); Decision::Allow }
        "approved" | "used" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Pending }
        "denied" | "dismissed" | "expired" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner denied in Hive Approval HUD"))) }
        "commented" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner commented in Hive Approval HUD"))) }
        "resolved_by_owner" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner already completed this action directly in Hive — do not re-run it"))) }
        _ => Decision::Pending,
    }
}
fn run_approval_hud_gate(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), req: (&str, &str, &str, &str, &str, &str, &str), poll: (Duration, Duration, usize)) -> Option<Value> {
    let ((harness, sessions, folder), (tool, action, why, summary, detail, hash, purpose), (interval, budget, max_polls)) = (ctx, req, poll);
    let session = sessions.iter().copied().find(|s| !s.trim().is_empty()).unwrap_or("");
    let mut aid = hook_state::pending_approval(state_path, session, hash).filter(|id| !hook_state::is_approval_consumed(state_path, session, id));
    if let Some(existing) = aid.clone() {
        match fetch_approval(hive, &existing) {
            PollRow::Found(row) => match interpret_row(state_path, session, hash, &existing, &row, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => {} }
            PollRow::Missing => { hook_state::clear_pending_approval(state_path, session, hash); aid = None; }
            PollRow::Unreachable => return Some(waiting_deny(agy, why)),
        }
    }
    let aid = match aid {
        Some(existing) => existing,
        None => {
            let body = json!({"session": session_ref(harness, session), "tool": tool, "action": action, "summary": summary, "detail": detail, "payload_hash": hash, "target_app": harness_label(harness), "target_url": "", "folder": folder, "project": derive_project_name(folder), "purpose": purpose.trim()});
            let Ok(res) = hive("POST", "/api/approvals", Some(&body)) else { return Some(waiting_deny(agy, why)); };
            if !matches!(action, "outbound_message" | "publish_action") && (res["allowed"] == true || res["always_allowed"] == true) { return None; }
            let Some(id) = res["id"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from) else { return Some(waiting_deny(agy, why)); };
            match interpret_row(state_path, session, hash, &id, &res, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => { hook_state::set_pending_approval(state_path, session, hash, &id); id } }
        }
    };
    let (deadline, mut polls) = (Instant::now() + budget, 0usize);
    while let PollRow::Found(row) = fetch_approval(hive, &aid) {
        match interpret_row(state_path, session, hash, &aid, &row, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => {} }
        polls += 1;
        if polls >= max_polls || Instant::now() >= deadline { break; }
        if !interval.is_zero() { std::thread::sleep(interval.min(deadline.saturating_duration_since(Instant::now()))); }
    }
    Some(waiting_deny(agy, why))
}
pub(super) fn gate_shell_command(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), cmd: &str, purpose: &str) -> Option<Value> { gate_shell_command_with(state_path, hive, agy, ctx, cmd, purpose, POLL) }
pub(super) fn gate_shell_command_with(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), cmd: &str, purpose: &str, poll: (Duration, Duration, usize)) -> Option<Value> {
    let (_, sessions, folder) = ctx;
    let session = sessions.iter().copied().find(|s| !s.trim().is_empty()).unwrap_or("");
    let (gated, created_paths) = classify_gated_shell(state_path, hive, sessions, folder, cmd);
    let Some((action, why, summary)) = gated else { if !created_paths.is_empty() { hook_state::record_created(state_path, sessions, &created_paths); } return None; };
    run_approval_hud_gate(state_path, hive, agy, ctx, ("shell", action, &why, &summary, cmd.trim(), &payload_hash(session, cmd), purpose), poll)
}
pub(super) fn gate_external_mcp_outbound(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), e: &Value, raw_tool: &str) -> Option<Value> { gate_external_mcp_outbound_with(state_path, hive, agy, ctx, e, raw_tool, POLL) }
pub(super) fn gate_external_mcp_outbound_with(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), e: &Value, raw_tool: &str, poll: (Duration, Duration, usize)) -> Option<Value> {
    let args = [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]].into_iter().find(|v| v.is_object()).unwrap_or(e);
    let (summary, detail) = classify_external_mcp_outbound(raw_tool, args)?;
    let (session, tool_lbl) = (ctx.1.iter().copied().find(|s| !s.trim().is_empty()).unwrap_or(""), super::hook::norm_tool_base(e, &raw_tool.to_ascii_lowercase()));
    let hash = sha256_hex(format!("mcp_outbound\0{}\0{}\0{}", session.trim(), tool_lbl, detail).as_bytes());
    run_approval_hud_gate(state_path, hive, agy, ctx, (&tool_lbl, "outbound_message", &summary, &summary, &detail, &hash, &extract_tool_purpose(e)), poll)
}
pub(super) fn check_mac_window_pretool(is_mac_host: bool, e: &Value, base_tool: &str, cmd: Option<&str>, holds_takeover: bool) -> Option<String> {
    if holds_takeover { return None; }
    let roots = [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e];
    if base_tool == "device" {
        for r in roots {
            for o in [r, &r["Arguments"], &r["arguments"]] {
                if o["action"].as_str().unwrap_or("").eq_ignore_ascii_case("call") {
                    let dt = o["tool"].as_str().unwrap_or("").trim().to_ascii_lowercase();
                    let da = &o["args"];
                    if dt == "mac_shell" {
                        let c = da["command"].as_str().or(da["cmd"].as_str()).unwrap_or("");
                        if let Some(err) = check_mac_background_window_cmd(c) { return Some(err); }
                    } else if dt == "mac_apple" {
                        if let Some(err) = check_mac_apple_foreground(da) { return Some(err); }
                    }
                }
            }
        }
        return None;
    }
    if base_tool == "mac_shell" {
        return cmd.and_then(check_mac_background_window_cmd);
    }
    if base_tool == "mac_apple" {
        for r in roots {
            for o in [r, &r["Arguments"], &r["arguments"]] {
                if o.is_object() {
                    if let Some(err) = check_mac_apple_foreground(o) { return Some(err); }
                }
            }
        }
        return None;
    }
    if is_mac_host {
        return cmd.and_then(check_mac_background_window_cmd_local);
    }
    None
}
pub(super) fn gate_mac_window_pretool(state_path: &Path, hive: Hive, agy: bool, e: &Value, base_tool: &str, cmd: Option<&str>) -> Option<Value> {
    let err = check_mac_window_pretool(crate::os::KIND == "mac", e, base_tool, cmd, false)?;
    let my_aid: i64 = std::env::var("HIVE_AGENT_ID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if my_aid > 0 {
        let locks = hook_state::cached_get(state_path, "locks", PRETOOL_CACHE_TTL, || hive("GET", "/api/locks", None));
        if locks.as_array().into_iter().flatten().any(|l| l["agent"].as_i64() == Some(my_aid) && l["lock"].as_str().is_some_and(|k| k.ends_with(" input"))) {
            return None;
        }
    }
    Some(deny_pretool(agy, err))
}
pub(super) fn extract_shell_env_var(cmd: &str, name: &str) -> Option<String> {
    let (pfx, bytes, mut i, mut q, mut esc) = (format!("{name}="), cmd.as_bytes(), 0usize, 0u8, false);
    while i < bytes.len() {
        let b = bytes[i];
        if esc { esc = false; i += 1; continue; }
        if q != 0 { if b == b'\\' && q == b'"' { esc = true; } else if b == q { q = 0; } i += 1; continue; }
        if b == b'\\' { esc = true; i += 1; continue; }
        if b == b'\'' || b == b'"' { q = b; i += 1; continue; }
        if (i == 0 || bytes[i - 1].is_ascii_whitespace() || matches!(bytes[i - 1], b';' | b'&' | b'|' | b'(')) && cmd[i..].starts_with(&pfx) {
            let (mut j, mut val, mut vq) = (i + pfx.len(), String::new(), 0u8);
            while j < bytes.len() {
                let c = cmd[j..].chars().next()?;
                if vq != 0 { if c as u32 == vq as u32 { vq = 0; } else { val.push(c); } j += c.len_utf8(); continue; }
                if c == '\'' || c == '"' { vq = c as u8; j += 1; continue; }
                if c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')') { break; }
                val.push(c); j += c.len_utf8();
            }
            if !val.trim().is_empty() { return Some(val.trim().to_string()); }
        }
        i += 1;
    }
    None
}
pub fn check_bloat_staged_with_hive(hive: Hive, folder: &str, approval_id: Option<&str>) -> Option<String> {
    let raw_id = approval_id.map(str::trim).filter(|s| !s.is_empty());
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    bloat_report_staged_with_resolver(folder, now_ms, || {
        let aid = raw_id?;
        if !is_valid_approval_id(aid) { return Some(Err(format!("invalid approval id `{aid}`"))); }
        match hive("GET", &format!("/api/approvals/{}", urlencode(aid)), None) {
            Ok(v) if v.is_object() => Some(Ok((aid.to_string(), v))),
            Ok(_) => Some(Err("server did not return an approval object".into())),
            Err(e) => Some(Err(format!("could not verify approval with Hive server: {e}"))),
        }
    })
}
pub fn check_bloat_staged_cli(folder: &str) -> Option<String> {
    let aid = std::env::var("HIVE_BLOAT_APPROVAL").ok();
    check_bloat_staged_with_hive(&|m, p, b| super::mcp::call(m, p, b, 5), folder, aid.as_deref())
}
pub(super) fn check_bloat_staged_for_cmd(hive: Hive, folder: &str, cmd: &str) -> Option<String> {
    let aid = extract_shell_env_var(cmd, "HIVE_BLOAT_APPROVAL").or_else(|| std::env::var("HIVE_BLOAT_APPROVAL").ok());
    check_bloat_staged_with_hive(hive, folder, aid.as_deref())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, io::{Read, Write}, net::TcpListener, sync::{Arc, Mutex}};
    #[test]
    fn approval_gate_covers_sha256_approve_deny_replay_cache_and_http_server() {
        assert_eq!((sha256_hex(b"").as_str(), sha256_hex(b"abc").as_str()), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(payload_hash("s1", "git   push \\\n --force"), payload_hash("s1", "git push --force"));
        let st = std::env::temp_dir().join(format!("hive-apr-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&st);
        let (polls, posts) = (RefCell::new(0usize), RefCell::new(Vec::<Value>::new()));
        let approve_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-{}", posts.borrow().len()), "status": "pending"})); }
            if p == "/api/approvals/apr-1" { *polls.borrow_mut() += 1; return Ok(json!({"id": "apr-1", "status": if *polls.borrow() >= 2 { "approved" } else { "pending" }})); }
            Ok(if p == "/api/approvals/apr-2" { json!({"id": "apr-2", "status": "pending"}) } else { json!([]) })
        };
        assert!(gate_shell_command_with(&st, &approve_hive, true, ("antigravity", &["s-ok"], "/Users/you/acme-app"), "git push --force origin main", "Force push rebased hotfix", (Duration::ZERO, Duration::from_secs(1), 3)).is_none());
        assert_eq!((posts.borrow().len(), posts.borrow()[0]["tool"].as_str(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["payload_hash"].as_str().unwrap().len(), posts.borrow()[0]["folder"].as_str(), posts.borrow()[0]["project"].as_str(), posts.borrow()[0]["purpose"].as_str()), (1, Some("shell"), Some("destructive_shell"), 64, Some("/Users/you/acme-app"), Some("acme-app"), Some("Force push rebased hotfix")));
        assert!(gate_shell_command_with(&st, &approve_hive, true, ("antigravity", &["s-ok"], "/Users/you/acme-app"), "git push --force origin main", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Hive's floating HUD") && posts.borrow().len() == 2);
        let (state, rposts) = (RefCell::new("pending"), RefCell::new(0usize));
        let retry_hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "POST" { *rposts.borrow_mut() += 1; json!({"id":"apr-c","status":"pending"}) } else if p == "/api/approvals/apr-c" { json!({"id":"apr-c","status": *state.borrow()}) } else { json!([]) });
        assert!(gate_shell_command_with(&st, &retry_hive, true, ("antigravity", &["s-r"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
        *state.borrow_mut() = "approved";
        assert!(gate_shell_command_with(&st, &retry_hive, true, ("antigravity", &["s-r"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).is_none() && *rposts.borrow() == 1);
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-cm","status":"commented","comment":"Try dry-run"})), true, ("antigravity", &["s-cm"], ""), "rm -rf ~/Documents", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Try dry-run"));
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-ro","status":"resolved_by_owner"})), true, ("antigravity", &["s-ro"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("already completed"));
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"","status":"approved","always_allowed":true})), true, ("antigravity", &["s-aa"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).is_none());
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Err("offline".into()), true, ("antigravity", &["s-off"], ""), "rm -rf ~/Documents", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
        let (listener, log) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(Mutex::new(Vec::<(String, String, Value)>::new())));
        let (addr, log_s) = (listener.local_addr().unwrap(), Arc::clone(&log));
        let srv = std::thread::spawn(move || {
            let mut n_get = 0usize;
            for stream in listener.incoming().take(7) {
                let Ok(mut s) = stream else { break };
                let (mut buf, mut raw) = ([0u8; 4096], String::new()); let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                while let Ok(n) = s.read(&mut buf) { if n == 0 { break; } raw.push_str(&String::from_utf8_lossy(&buf[..n])); if let Some((h, b)) = raw.split_once("\r\n\r\n") { if b.len() >= h.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok())).unwrap_or(0) { break; } } }
                let mut it = raw.lines().next().unwrap_or("").split_whitespace();
                let (m, p, body): (String, String, Value) = (it.next().unwrap_or("").into(), it.next().unwrap_or("").into(), serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null));
                log_s.lock().unwrap().push((m.clone(), p.clone(), body.clone()));
                let (code, resp) = match (m.as_str(), p.as_str()) {
                    ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("force") => ("200 OK", json!({"id":"apr-h1","status":"pending"})),
                    ("GET", "/api/approvals/apr-h1") => { n_get += 1; ("200 OK", json!({"id":"apr-h1","status": if n_get >= 2 { "approved" } else { "pending" }})) }
                    ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("src") => ("200 OK", json!({"id":"apr-h2","status":"denied","comment":"Keep src intact"})),
                    ("POST", "/api/approvals") => ("200 OK", json!({"id":"apr-h3","status":"pending"})),
                    ("GET", "/api/approvals/apr-h3") => ("404 Not Found", json!({"error":"no such route"})),
                    ("GET", "/api/approvals") => ("200 OK", json!([{"id":"apr-h3","status":"used"}])),
                    _ => ("404 Not Found", json!({"error":"not found"})),
                };
                let out = resp.to_string();
                let _ = s.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes());
            }
        });
        let conf = hive_protocol::Conf { server: format!("http://{addr}"), token: "tok".into(), id: "n1".into() };
        let http_hive = |m: &str, p: &str, b: Option<&Value>| match hive_protocol::call(&conf, m, p, b, 2)? { (200, v) => Ok(v), (_, v) => Err(v["error"].as_str().unwrap_or("err").into()) };
        assert!(gate_shell_command_with(&st, &http_hive, true, ("antigravity", &["h1"], "/Users/you/hive-demo"), "git push --force origin main", "Deploy release tag", (Duration::from_millis(5), Duration::from_secs(2), 4)).is_none());
        let d = gate_shell_command_with(&st, &http_hive, false, ("claude", &["h2"], "/Users/you/hive-demo"), "rm -rf ./src", "Clean source tree", (Duration::from_millis(5), Duration::from_secs(2), 2)).unwrap();
        assert_eq!((d["decision"].as_str(), d["reason"].as_str().unwrap().contains("Keep src intact")), (Some("block"), true));
        assert!(gate_shell_command_with(&st, &http_hive, true, ("antigravity", &["h3"], ""), "sendmail boss@example.com", "Send weekly update", (Duration::from_millis(5), Duration::from_secs(2), 2)).is_none());
        let _ = srv.join();
        let reqs = log.lock().unwrap();
        assert!(reqs.iter().any(|(m, p, b)| m == "POST" && p == "/api/approvals" && b["tool"] == "shell" && b["project"] == "hive-demo" && b["folder"] == "/Users/you/hive-demo" && b["purpose"] == "Deploy release tag") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals/apr-h1") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals"));
        assert_eq!(extract_tool_purpose(&json!({"tool_input":{"toolSummary":"  Deploy  staging\nnow "}})), "Deploy staging now");
        assert_eq!(extract_tool_purpose(&json!({"tool_input":{"description":"Run db migration"}})), "Run db migration");
        assert_eq!(extract_tool_purpose(&json!({"toolCall":{"args":{"toolSummary":"Push release"}}})), "Push release");
        assert_eq!(extract_tool_purpose(&json!({"toolCall":{"args":{"description":"Delete cache"}}})), "Delete cache");
        assert_eq!(extract_tool_purpose(&json!({"description":"Top-level purpose"})), "Top-level purpose");
        let _ = std::fs::remove_file(&st);
    }

    #[test]
    fn self_created_and_generated_project_files_skip_approval_while_existing_stay_gated() {
        let dir = std::env::temp_dir().join(format!("hive-selfdel-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("font/__pycache__")).unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("font/build_font.py"), "print('ok')\n").unwrap();
        std::fs::write(dir.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(dir.join(".gitignore"), "build/\n.env\n").unwrap();
        let git = |a: &[&str]| std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status().unwrap();
        assert!(git(&["init", "-q"]).success() && git(&["add", "font/build_font.py", ".gitignore"]).success() && git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]).success());
        let (st, dir_norm) = (dir.join("hook-state.json"), hook_state::normalize_path_prefix(&dir.to_string_lossy()));
        let never_hive = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { Ok(json!({"id":"apr-block","status":"pending"})) };
        // A. Direct workspace-safety checks on a real git repo (unshadowed by temp-dir prefix).
        // 1. Gitignored build/ passes; gitignored .env and pre-existing font/ + font/build_font.py stay blocked.
        assert!(is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("build").to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join(".env").to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font").to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font/build_font.py").to_string_lossy(), &[]));
        // 2. Agent creates new file + new subdir via observe_pre_edit; both parent and sibling subagent can delete them, while existing parent `font/` and pre-existing `font/build_font.py` stay blocked.
        let new_file = dir.join("font/tmp_probe.py");
        let new_nested = dir.join("tmp_stage/sub/frame.png");
        observe_pre_edit(&st, &["sub-1", "root-1"], &dir_norm, &[(new_file.to_string_lossy().into(), 5), (new_nested.to_string_lossy().into(), 1), (dir.join("font/build_font.py").to_string_lossy().into(), 2)]);
        std::fs::create_dir_all(dir.join("tmp_stage/sub")).unwrap();
        std::fs::write(&new_file, "# probe\n").unwrap();
        std::fs::write(&new_nested, "png").unwrap();
        assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &new_file.to_string_lossy(), &[]));
        assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &dir.join("tmp_stage").to_string_lossy(), &[]));
        assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &new_nested.to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font").to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font/build_font.py").to_string_lossy(), &[]));
        assert!(!is_workspace_safe_rm(&st, &["other-session"], &dir_norm, 0, &new_file.to_string_lossy(), &[]));
        // 3. Same-command mkdir + rm passes ONLY when mkdir precedes rm AND dir didn't exist yet; existing dir stays blocked!
        let fresh_hi = highest_nonexistent_within(&dir.join("fresh_stage/sub").to_string_lossy(), &dir_norm).unwrap();
        assert_eq!(Path::new(&fresh_hi).file_name().and_then(|n| n.to_str()), Some("fresh_stage"));
        assert!(is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 1, &dir.join("fresh_stage").to_string_lossy(), &[(0, fresh_hi.clone())]));
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("fresh_stage").to_string_lossy(), &[(1, fresh_hi)]));
        assert!(highest_nonexistent_within(&dir.join("font").to_string_lossy(), &dir_norm).is_none());
        // 4. Newly created dir becomes protected once committed to git!
        let shell_dir = dir.join("shell_created_dir");
        hook_state::record_created(&st, &["root-1"], &[shell_dir.to_string_lossy().into()]);
        std::fs::create_dir_all(&shell_dir).unwrap();
        std::fs::write(shell_dir.join("a.txt"), "x").unwrap();
        assert!(is_workspace_safe_rm(&st, &["sub-3", "root-1"], &dir_norm, 0, &shell_dir.to_string_lossy(), &[]));
        assert!(git(&["add", "shell_created_dir/a.txt"]).success() && git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "track"]).success());
        assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &shell_dir.to_string_lossy(), &[]));
        // A0. derive_project_name resolves git repo root basename even from nested subfolders.
        assert_eq!(derive_project_name(&dir.join("font").to_string_lossy()), dir.file_name().unwrap().to_string_lossy());
        // B. Full gate_shell_command_with on a non-temp project path (/Users/you/app): __pycache__ & session-created pass; .env & existing dirs stay gated.
        let proj = "/Users/you/app";
        let gate = |sessions: &[&str], cmd: &str| gate_shell_command_with(&st, &never_hive, true, ("antigravity", sessions, proj), cmd, "", (Duration::ZERO, Duration::ZERO, 1));
        assert!(gate(&["sub-1", "root-1"], "rm -rf /Users/you/app/font/__pycache__ && ls -lh /Users/you/app/font/").is_none());
        assert!(gate(&["root-1"], "rm -rf .env").is_some());
        assert!(gate(&["root-1"], "rm -rf /Users/you/app/font").is_some());
        hook_state::record_created(&st, &["sub-1", "root-1"], &["/Users/you/app/font/tmp_probe.py".into(), "/Users/you/app/tmp_stage".into()]);
        assert!(gate(&["sub-2", "root-1"], "rm -rf /Users/you/app/font/tmp_probe.py /Users/you/app/tmp_stage").is_none());
        assert!(gate(&["root-1"], "rm -rf /Users/you/app/font/__pycache__ /Users/you/app/font/build_font.py").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mac_window_pretool_blocks_external_mac_gui_launches_and_spares_safe_or_takeover() {
        let repro = "cat <<'EOF' > /tmp/wk_repro2.swift\nimport AppKit\nlet win = NSWindow()\nwin.orderBack(nil)\napp.run()\nEOF\nswiftc /tmp/wk_repro2.swift -o /tmp/wk_repro2 && /tmp/wk_repro2";
        assert!(check_mac_window_pretool(true, &json!({}), "run_command", Some(repro), false).is_some());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("open -a Safari"), false).is_some());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("osascript -e 'tell application \"Safari\" to activate'"), false).is_some());
        assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"call","tool":"mac_shell","args":{"command":"open -a Safari"}}}), "device", None, false).is_some());
        assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"call","tool":"mac_apple","args":{"action":"osascript","script":"tell application \"Safari\" to activate"}}}), "device", None, false).is_some());
        assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"osascript","script":"tell application \"Safari\" to activate"}}), "mac_apple", None, false).is_some());
        // Legitimate commands, non-Mac local commands, and active takeover sessions are allowed.
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift"), false).is_none());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("bash automation/desktop/chat.test.sh"), false).is_none());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("rg \"NSWindow\" automation/desktop/mac/"), false).is_none());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("osascript -e 'tell application \"Mail\" to get sender of every message of inbox'"), false).is_none());
        assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("open -a Safari"), true).is_none());
        assert!(check_mac_window_pretool(false, &json!({}), "bash", Some("npx playwright test --headed"), false).is_none());
    }

    #[test]
    fn external_mcp_outbound_gate_posts_outbound_preview_and_never_auto_allows() {
        let st = std::env::temp_dir().join(format!("hive-mcp-out-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&st);
        let (posts, status) = (RefCell::new(Vec::<Value>::new()), RefCell::new("pending"));
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-o-{}", posts.borrow().len()), "status": *status.borrow(), "always_allowed": true})); }
            Ok(if p.starts_with("/api/approvals/") { json!({"id": p.rsplit('/').next().unwrap_or(""), "status": *status.borrow()}) } else { json!([]) })
        };
        let ev = json!({"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"team-hub","ToolName":"send_email","Arguments":{"to":"partner@example.com","subject":"Schedule","body":"Hello"}}}});
        assert_eq!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &ev, "call_mcp_tool", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["decision"], "deny");
        let preview: Value = serde_json::from_str(posts.borrow()[0]["detail"].as_str().unwrap()).unwrap();
        assert_eq!((posts.borrow().len(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["tool"].as_str(), preview["format"].as_str(), preview["to"].as_str()), (1, Some("outbound_message"), Some("send_email"), Some("outbound_preview"), Some("partner@example.com")));
        *status.borrow_mut() = "approved";
        assert!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &ev, "call_mcp_tool", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 1);
        assert!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &json!({"toolCall":{"name":"send_message","args":{"Recipient":"sub-1","Message":"ok"}}}), "send_message", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 1);
        let _ = std::fs::remove_file(&st);
    }

    #[test]
    fn production_deploy_shell_gates_as_publish_action_and_never_auto_skips() {
        let st = std::env::temp_dir().join(format!("hive-prod-dep-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&st);
        let (posts, status) = (RefCell::new(Vec::<Value>::new()), RefCell::new("pending"));
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "GET" && p == "/api/autonomy" { return Ok(json!({"autonomy_mode": "autopilot", "approval_policies": [{"action": "publish_action", "allowed": true}, {"action": "git_push", "allowed": true}]})); }
            if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-dep-{}", posts.borrow().len()), "status": *status.borrow(), "always_allowed": true})); }
            Ok(if p.starts_with("/api/approvals/") { json!({"id": p.rsplit('/').next().unwrap_or(""), "status": *status.borrow()}) } else { json!([]) })
        };
        assert!(!action_auto_allowed(&st, &hive, "publish_action") && action_auto_allowed(&st, &hive, "git_push"));
        let denied = gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-dep"], "/Users/you/my-app"), "HOME=/root npx wrangler deploy", "Deploy worker", (Duration::ZERO, Duration::ZERO, 1)).unwrap();
        assert_eq!((denied["decision"].as_str(), posts.borrow().len(), posts.borrow()[0]["tool"].as_str(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["project"].as_str(), posts.borrow()[0]["folder"].as_str(), posts.borrow()[0]["purpose"].as_str(), posts.borrow()[0]["detail"].as_str()), (Some("deny"), 1, Some("shell"), Some("publish_action"), Some("my-app"), Some("/Users/you/my-app"), Some("Deploy worker"), Some("HOME=/root npx wrangler deploy")));
        // Chained git push + prod deploy under autopilot must NOT bypass via auto-allowed git_push.
        assert_eq!(gate_shell_command_with(&st, &hive, true, ("claude", &["s-dep2"], "/Users/you/my-app"), "git push origin main && npx wrangler deploy", "Push and deploy", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["decision"], "deny");
        assert_eq!((posts.borrow().len(), posts.borrow()[1]["action"].as_str()), (2, Some("publish_action")));
        *status.borrow_mut() = "approved";
        assert!(gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-dep"], "/Users/you/my-app"), "HOME=/root npx wrangler deploy", "Deploy worker", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 2);
        *status.borrow_mut() = "pending";
        for safe in ["HOME=/root npx wrangler deploy --env staging", "npx wrangler deploy -e preview", "npx wrangler deploy --dry-run", "npm run deploy:staging", "npx wrangler pages deploy dist --branch preview", "npx wrangler deployments list", "npx wrangler whoami", "npx wrangler d1 migrations apply app --local", "echo \"wrangler deploy\"", "grep \"wrangler deploy\" package.json", "vercel"] {
            assert!(gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-safe"], "/Users/you/my-app"), safe, "", (Duration::ZERO, Duration::ZERO, 1)).is_none(), "false positive: {safe}");
        }
        assert_eq!(posts.borrow().len(), 2);
        let _ = std::fs::remove_file(&st);
    }
}
