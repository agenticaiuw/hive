//! Shared AI harness integration: connect/detect (Antigravity/Claude/Codex/Cursor/Gemini), deterministic hook enforcement, and stdio/HTTP MCP.
use hive_protocol::{canonical_folder, infer_project, normalize_host, normalize_rel_path, write_private_atomic};

const DONE_INVARIANT: &str = "Call `end_tasks(task=ID, done=true, outcome=..., outcome_diff?, influences?)` immediately once each task is verified — never wait until session end or pause just for the owner to try it, never leave deferred/future items only as prose (register via add_tasks with depends_on), and never close as `done=true` if a required API key, secret, env var, or owner setup step is still missing (execute any web dashboard/browser steps yourself via `hive_hive:device` first when Safari/Chrome extension is online; only pause with `done=false, why, need` or create an `assignee='owner'` task for genuine human-only blockers). Keep the full direct answer, root causes, key findings, live bugs caught, recommended fixes, next steps, and visuals directly visible in plain Markdown (NEVER hide important explanations or fixes inside `<details>`); use `<details><summary>Logs</summary>...</details>` ONLY for raw command/test logs, stack traces, or huge file/SHA dumps, and omit `<details>` entirely otherwise (use clickable `[Label](hive://...)` links, fresh task-specific `![caption](/api/files/...)` screenshots ONLY for genuine visual/UI changes — NEVER recycle a screenshot from another task, optional `outcome_diff`, and `influences:[{kind:'rule'|'memory',id,default_action,changed_to}]`; use `done=false, why, need` when blocked or awaiting sign-off). Never echo or duplicate Task outcomes into chat/Logs: once deliverables live in `end_tasks`, keep your visible chat reply to at most 1–2 short pointer lines (<=220 chars) and never expose raw internal IDs like `#88` or `R12`.";
const EXTERNAL_CHAT_DONE_INVARIANT: &str = "When the owner's prompt came directly from this external harness (not Hive App), respond directly inside the chat with your full answer/explanation — you do NOT need to write a full task outcome into `end_tasks` or truncate your chat reply (if a tracked task is open, close it via `end_tasks` with a brief 1-line summary/status).";
const RULE_CAPTURE: &str = "Save durable corrections in Hive via `add_tasks.rules` or `add_rule` and confirm the rule ID before writing local memory. Default to `folder:<cwd>` (project scope); use `scope=\"\"` ONLY for truly domain-independent principles that cannot conflict with other project types (e.g. games needing WASD), and ask the owner when global vs project scope is ambiguous. Skip one-offs, duplicates and secrets.";
const MEMORY_INVARIANT: &str = "Save durable facts/contacts/playbooks via `memory` or `objects` (never secrets, logs, or `instruction_ledger`) and search them before asking.";

pub fn urlencode(v: &str) -> String {
    v.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn harness_kind(name: &str) -> &str {
    let low = name.to_ascii_lowercase();
    ["antigravity", "claude", "codex", "cursor", "gemini"].into_iter().find(|k| low.contains(k)).unwrap_or("")
}

fn sessions_file() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| std::path::PathBuf::from(h).join(".config/hive/active-sessions.json"))
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) { let _ = write_private_atomic(path, bytes); }

pub fn remember_session_at(path: &std::path::Path, harness: &str, folder: &str, session: &str) {
    let (h, f, s) = (harness_kind(harness), canonical_folder(folder), session.trim());
    if h.is_empty() || s.is_empty() { return; }
    let mut map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if !f.is_empty() { map.insert(format!("{h}:{f}"), serde_json::Value::String(s.into())); }
    map.insert(format!("last:{h}"), serde_json::json!({"session": s, "folder": f}));
    if let Ok(b) = serde_json::to_vec(&map) { write_atomic(path, &b); }
}

pub fn lookup_session_at(path: &std::path::Path, client_name: &str, folder: &str) -> Option<(String, String, String)> {
    let (h, f) = (harness_kind(client_name), canonical_folder(folder));
    let map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    if !h.is_empty() && !f.is_empty() {
        if let Some(sid) = map.get(&format!("{h}:{f}")).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) { return Some((sid.into(), format!("{h}:{sid}"), f)); }
    }
    if h.is_empty() && !f.is_empty() {
        if let Some((kh, sid)) = map.iter().find_map(|(k, v)| k.split_once(':').filter(|(kh, kf)| *kh != "last" && *kf == f).and_then(|(kh, _)| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| (kh, s)))) {
            return Some((sid.into(), format!("{kh}:{sid}"), f));
        }
    }
    let last = map.get(&format!("last:{h}"))?;
    let sid = last["session"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let lf = last["folder"].as_str().map(canonical_folder).unwrap_or_default();
    if !f.is_empty() && !lf.is_empty() && f != lf { return None; }
    Some((sid.into(), format!("{h}:{sid}"), if lf.is_empty() { f } else { lf }))
}

use hook_state::{agy_home, detect_agy_latest_reply, detect_agy_model_effort, detect_agy_subagent_origin};
#[cfg(test)]
use hook_state::{detect_agy_model_effort_in, parse_agy_transcript_model, parse_latest_agy_reply};

pub(super) fn dirty_file_count(folder: &str) -> usize {
    if folder.is_empty() || !std::path::Path::new(folder).is_dir() { return 0; }
    std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output().ok()
        .filter(|o| o.status.success())
        .map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count())
}

pub mod approvals;
pub mod connect;
mod context;
mod context_helpers;
mod dispatch;
pub mod hook_state;
mod live_sync;
pub mod mcp;
mod outcome_media;
#[cfg(test)]
mod parallel_tests;
mod post_edit;
mod preferences;
mod pretool;
mod pretool_util;
pub mod read_set;
mod retention;
mod stop;
mod subagent_owner;
mod task_diff;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_gate;
#[cfg(test)]
mod tests_inbox;
#[cfg(test)]
mod tests_policy;

/// Public hook module facade preserving `harness::hook::*` imports across CLI, submodules, and tests.
pub mod hook {
    pub(super) use super::context::{send_telemetry, SeenCache};
    pub use super::dispatch::run;
    pub(super) use super::dispatch::first_str;
    #[cfg(test)]
    pub(super) use super::dispatch::handle_with_seen;
    pub(super) use super::pretool::{deny_pretool, norm_tool_base, PRETOOL_CACHE_TTL};
}
