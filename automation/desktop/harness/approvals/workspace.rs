//! Workspace-safety checks, session-created file tracking, and shell command gate classification.
use super::super::{canonical_folder, hook::PRETOOL_CACHE_TTL, hook_state, mcp::Hive};
use hive_protocol::rules::{
    analyze_shell_paths, git_push_target, has_sql_drop, is_hive_restart_shell, is_one_way_shell_in,
    is_production_deploy_shell_in, is_protected_path,
};
use serde_json::json;
use std::path::{Path, PathBuf};

pub(super) fn action_auto_allowed(state_path: &Path, hive: Hive, action: &str) -> bool {
    if matches!(action, "destructive_shell" | "outbound_message" | "one_way_door" | "publish_action") { return false; }
    let st = hook_state::cached_get(state_path, "autonomy_policies", PRETOOL_CACHE_TTL, || {
        let v = match hive("GET", "/api/autonomy", None) {
            Ok(v) if v.get("autonomy_mode").is_some() || v.get("approval_policies").is_some() => v,
            _ => hive("GET", "/api/state", None)?,
        };
        Ok(json!({"autonomy_mode": v["autonomy_mode"], "approval_policies": v["approval_policies"]}))
    });
    matches!((action, st["autonomy_mode"].as_str().unwrap_or("standard")), ("git_push", "high" | "autopilot") | ("restart_hive", "autopilot"))
        || st["approval_policies"].as_array().into_iter().flatten().any(|p| {
            let a = p["action"].as_str().unwrap_or("");
            (a == action || (action == "git_push" && a == "non_force_git_push")) && (p["allowed"] == true || p["allow"] == true)
        })
}

fn is_strictly_within(target: &str, folder: &str) -> bool {
    !target.is_empty() && !folder.is_empty() && target != folder
        && target.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}

pub(super) fn highest_nonexistent_within(target: &str, folder_norm: &str) -> Option<String> {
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
    let rel = target.strip_prefix(folder).and_then(|r| r.strip_prefix('/').or_else(|| r.strip_prefix('\\')))
        .unwrap_or(target.strip_prefix(r"\\?\").unwrap_or(target)).replace('\\', "/");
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

pub(super) fn is_workspace_safe_rm(state_path: &Path, sessions: &[&str], folder_norm: &str, rm_idx: usize, res: &str, same_cmd_new: &[(usize, String)]) -> bool {
    if folder_norm.is_empty() { return false; }
    let norm = hook_state::normalize_path_prefix(res);
    if !is_strictly_within(&norm, folder_norm) || is_protected_path(&norm) { return false; }
    let created_earlier_in_cmd = same_cmd_new.iter().any(|(c_idx, c)| *c_idx < rm_idx && (norm == *c || norm.strip_prefix(c.as_str()).is_some_and(|r| r.starts_with('/') || r.starts_with('\\'))));
    let created_in_session = hook_state::is_session_created(state_path, sessions, &norm) && !has_git_tracked_files(&norm, folder_norm);
    created_earlier_in_cmd || created_in_session || is_gitignored_build_target(&norm, folder_norm)
}

pub(in super::super) fn observe_pre_edit(state_path: &Path, sessions: &[&str], folder: &str, files: &[(String, isize)]) {
    let folder_norm = hook_state::normalize_path_prefix(folder);
    if folder_norm.is_empty() { return; }
    let created: Vec<String> = files.iter().filter_map(|(raw, _)| {
        let abs = if Path::new(raw).is_absolute() { raw.clone() } else { PathBuf::from(&folder_norm).join(raw.trim_start_matches("./")).to_string_lossy().into_owned() };
        highest_nonexistent_within(&abs, &folder_norm)
    }).collect();
    if !created.is_empty() { hook_state::record_created(state_path, sessions, &created); }
}

pub(super) fn classify_gated_shell(state_path: &Path, hive: Hive, sessions: &[&str], folder: &str, cmd: &str) -> (Option<(&'static str, String, String)>, Vec<String>) {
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
