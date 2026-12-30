//! PreToolUse tool-classification, patch/edit delta extraction, and deny-payload helpers.
use super::dispatch::{resolve_path, shell_cmd, tool_name, tool_roots, touched_path};
use super::{canonical_folder, hook_state};
use serde_json::{json, Value};
use std::path::Path;

#[cfg(not(test))]
pub(super) const PRETOOL_CACHE_TTL: u64 = 20;
#[cfg(test)]
pub(super) const PRETOOL_CACHE_TTL: u64 = 0;

pub(super) fn deny_pretool(agy: bool, reason: String) -> Value {
    json!({"decision": if agy { "deny" } else { "block" }, "reason": reason})
}

pub(super) fn inner_mcp_tool(e: &Value, tname: &str) -> String {
    let raw = if tname.contains("mcp_tool") {
        tool_roots(e).into_iter().find_map(|o| o["ToolName"].as_str().or(o["tool_name"].as_str())).unwrap_or(tname)
    } else { tname };
    raw.to_ascii_lowercase()
}

pub(super) fn norm_tool_base(e: &Value, tname: &str) -> String {
    let low = inner_mcp_tool(e, tname);
    let b = low.rsplit("__").next().unwrap_or(&low);
    b.rsplit(':').next().unwrap_or(b).rsplit('/').next().unwrap_or(b).to_string()
}

fn tool_action(e: &Value) -> String {
    tool_roots(e).into_iter().find_map(|o| o["action"].as_str().or(o["Arguments"]["action"].as_str()).or(o["arguments"]["action"].as_str())).unwrap_or("").trim().to_ascii_lowercase()
}

pub(super) fn task_tracking_call(e: &Value, tname: &str) -> Option<bool> { (norm_tool_base(e, tname) == "add_tasks").then_some(true) }
pub(super) fn is_ask_owner(e: &Value, tname: &str) -> bool { norm_tool_base(e, tname) == "ask_owner" }

pub(super) fn extract_task_meta(e: &Value) -> (Vec<String>, String) {
    let (mut qs, mut folder) = (Vec::new(), String::new());
    for r in tool_roots(e) {
        for o in [r, &r["Arguments"], &r["arguments"]] {
            if folder.is_empty() { if let Some(f) = o["folder"].as_str().or(o["path"].as_str()).map(canonical_folder).filter(|s| !s.is_empty()) { folder = f; } }
            for k in ["quote", "title", "request"] { if let Some(v) = o[k].as_str().map(str::trim).filter(|s| !s.is_empty()) { qs.push(v.into()); } }
            for item in o["tasks"].as_array().into_iter().flatten() { for k in ["quote", "title"] { if let Some(v) = item[k].as_str().map(str::trim).filter(|s| !s.is_empty()) { qs.push(v.into()); } } }
        }
    }
    (qs, folder)
}

pub(super) fn can_run_before_add_tasks(e: &Value, tname: &str) -> bool {
    match norm_tool_base(e, tname).as_str() {
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" | "grep_search" | "find_by_name" | "list_dir" | "glob" | "grep" | "read" | "ls" | "search_web" | "read_url_content" | "list_resources" | "read_resource"
        | "get_rules" | "task_status" | "sessions" | "ask_owner" | "add_tasks" | "add_rule" | "end_tasks" | "history" | "inspect" | "report_progress" | "request_help" | "update_steps" | "update_focus" | "manage_subagents" | "manage_task" | "vitals" => true,
        "memory" => matches!(tool_action(e).as_str(), "search" | "get" | "list"),
        "objects" => matches!(tool_action(e).as_str(), "" | "list" | "get" | "search"),
        "ui" => matches!(tool_action(e).as_str(), "list_apps" | "search_addons" | "settings_catalog"),
        _ => hook_state::is_hive_wait_inbox_cmd(shell_cmd(e)),
    }
}

pub(super) fn is_work_tool(e: &Value, tname: &str, is_edit: bool) -> bool {
    if (is_edit && !tname.contains("todo")) || shell_cmd(e).is_some() { return true; }
    matches!(tname.rsplit("__").next().unwrap_or(tname), "run_command" | "bash" | "shell" | "exec_command" | "run_shell_command" | "apply_patch" | "notebookedit" | "strreplace" | "delete" | "invoke_subagent" | "run_workflow" | "agent")
}

pub(super) fn write_payload_lines(e: &Value, target: &str) -> usize {
    let mut net = 0usize;
    for root in tool_roots(e) {
        if let Some(edits) = root["Edits"].as_array().or_else(|| root["edits"].as_array()) {
            let mut sum = 0isize;
            for ed in edits {
                let add = ed["Replacement"].as_str().or(ed["replacement"].as_str()).map(|s| s.lines().count() as isize).unwrap_or(0);
                let rem = ed["Target"].as_str().or(ed["target"].as_str()).map(|s| s.lines().count() as isize).unwrap_or(0);
                sum += add - rem;
            }
            if sum > 0 { net = net.max(sum as usize); }
        }
        for k in ["Content", "content", "Replacement", "ReplacementContent", "CodeContent", "new_string", "file_text"] {
            if let Some(s) = root[k].as_str() {
                let add = s.lines().count();
                let rem = ["Target", "old_string", "TargetContent"].iter().find_map(|rk| root[*rk].as_str()).map(|t| t.lines().count())
                    .unwrap_or_else(|| if matches!(k, "Content" | "content" | "CodeContent" | "file_text") && root["Append"].as_bool() != Some(true) && !target.is_empty() { std::fs::read_to_string(target).map(|old| old.lines().count()).unwrap_or(0) } else { 0 });
                if add > rem { net = net.max(add - rem); }
            }
        }
    }
    net
}

// Codex sends a whole patch in command, including edits to several files.
pub(super) fn edits(e: &Value, folder: &str) -> Vec<(String, isize)> {
    if tool_name(e) != "apply_patch" {
        let path = touched_path(e, folder);
        let delta = write_payload_lines(e, &path) as isize;
        return vec![(path, delta)];
    }
    let mut files = Vec::new();
    for line in e["tool_input"]["command"].as_str().unwrap_or("").lines() {
        if let Some((op @ ("*** Add File" | "*** Update File" | "*** Delete File" | "*** Move to"), path)) = line.split_once(": ") {
            let path = resolve_path(path.trim(), folder);
            let removed = if op == "*** Delete File" {
                hive_protocol::rules::read_text_file(Path::new(&path)).map_or(0, |old| old.lines().count() as isize)
            } else { 0 };
            if op == "*** Move to" && !files.is_empty() { files.insert(files.len() - 1, (path, 0)); }
            else { files.push((path, -removed)); }
        } else if let Some((_, delta)) = files.last_mut() {
            *delta += match line.as_bytes().first() { Some(b'+') => 1, Some(b'-') => -1, _ => 0 };
        }
    }
    files
}
