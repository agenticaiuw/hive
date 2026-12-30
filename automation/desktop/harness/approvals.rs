//! External-harness PreToolUse floating 1-click Approval HUD gate (`POST /api/approvals` + poll).
use super::{hook::deny_pretool, hook_state, mcp::Hive, urlencode};
use hive_protocol::rules::{classify_external_mcp_outbound, sha256_hex};
use serde_json::{json, Value};
use std::{path::Path, time::{Duration, Instant}};

mod guards;
#[cfg(test)]
mod tests;
mod workspace;

pub use guards::check_bloat_staged_cli;
#[cfg(test)]
pub use guards::check_bloat_staged_with_hive;
pub(super) use guards::{check_bloat_staged_for_cmd, gate_mac_window_pretool};
#[cfg(test)]
pub(super) use guards::extract_shell_env_var;
pub(super) use workspace::observe_pre_edit;

#[cfg(not(test))] const POLL: (Duration, Duration, usize) = (Duration::from_millis(500), Duration::from_secs(12), 32);
#[cfg(test)] const POLL: (Duration, Duration, usize) = (Duration::from_millis(0), Duration::from_millis(0), 2);

fn payload_hash(session: &str, cmd: &str) -> String {
    sha256_hex(format!("shell\0{}\0{}", session.trim(), cmd.replace("\\\r\n", " ").replace("\\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ")).as_bytes())
}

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

fn harness_label(h: &str) -> &str {
    match h.trim().to_ascii_lowercase().as_str() {
        "antigravity" => "Antigravity", "claude" => "Claude Code", "codex" => "Codex", "cursor" => "Cursor", "gemini" => "Gemini CLI",
        _ if !h.trim().is_empty() => h.trim(), _ => "External Agent",
    }
}

fn session_ref(h: &str, s: &str) -> String {
    let s = s.trim();
    if s.is_empty() || s.contains(':') || h.trim().is_empty() { s.into() } else { format!("{}:{s}", h.trim()) }
}

enum PollRow { Found(Value), Missing, Unreachable }

fn fetch_approval(hive: Hive, aid: &str) -> PollRow {
    if let Ok(v) = hive("GET", &format!("/api/approvals/{}", urlencode(aid)), None) {
        if v.is_object() && (v["id"].as_str() == Some(aid) || v["status"].is_string()) { return PollRow::Found(v); }
    }
    match hive("GET", "/api/approvals", None) {
        Ok(list) => if let Some(arr) = list.as_array() { arr.iter().find(|r| r["id"].as_str() == Some(aid)).cloned().map_or(PollRow::Missing, PollRow::Found) }
            else if list.is_object() && list["id"].as_str() == Some(aid) { PollRow::Found(list) } else { PollRow::Unreachable },
        Err(_) => PollRow::Unreachable,
    }
}

enum Decision { Allow, Deny(Value), Pending }

fn waiting_deny(agy: bool, why: &str) -> Value {
    deny_pretool(agy, format!("Waiting for your 1-click approval in Hive's floating HUD ({why}) — click Approve there and retry, or confirm here."))
}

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

pub(super) fn gate_shell_command(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), cmd: &str, purpose: &str) -> Option<Value> {
    gate_shell_command_with(state_path, hive, agy, ctx, cmd, purpose, POLL)
}

pub(super) fn gate_shell_command_with(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), cmd: &str, purpose: &str, poll: (Duration, Duration, usize)) -> Option<Value> {
    let (_, sessions, folder) = ctx;
    let session = sessions.iter().copied().find(|s| !s.trim().is_empty()).unwrap_or("");
    let (gated, created_paths) = workspace::classify_gated_shell(state_path, hive, sessions, folder, cmd);
    let Some((action, why, summary)) = gated else {
        if !created_paths.is_empty() { hook_state::record_created(state_path, sessions, &created_paths); }
        return None;
    };
    run_approval_hud_gate(state_path, hive, agy, ctx, ("shell", action, &why, &summary, cmd.trim(), &payload_hash(session, cmd), purpose), poll)
}

pub(super) fn gate_external_mcp_outbound(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), e: &Value, raw_tool: &str) -> Option<Value> {
    gate_external_mcp_outbound_with(state_path, hive, agy, ctx, e, raw_tool, POLL)
}

pub(super) fn gate_external_mcp_outbound_with(state_path: &Path, hive: Hive, agy: bool, ctx: (&str, &[&str], &str), e: &Value, raw_tool: &str, poll: (Duration, Duration, usize)) -> Option<Value> {
    let args = [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]].into_iter().find(|v| v.is_object()).unwrap_or(e);
    let (summary, detail) = classify_external_mcp_outbound(raw_tool, args)?;
    let (session, tool_lbl) = (ctx.1.iter().copied().find(|s| !s.trim().is_empty()).unwrap_or(""), super::hook::norm_tool_base(e, &raw_tool.to_ascii_lowercase()));
    let hash = sha256_hex(format!("mcp_outbound\0{}\0{}\0{}", session.trim(), tool_lbl, detail).as_bytes());
    run_approval_hud_gate(state_path, hive, agy, ctx, (&tool_lbl, "outbound_message", &summary, &summary, &detail, &hash, &extract_tool_purpose(e)), poll)
}
