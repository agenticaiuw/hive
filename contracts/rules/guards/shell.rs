use super::is_destructive_shell;
use super::outbound::{classify_browser_js_publish, classify_ui_publish_action, is_one_way_shell};
use super::paths::{is_safe_temp_target, parse_rm_args};
use super::shell_parse::{git_subcommand, has_word, is_readonly_inspect_seg, parse_env_assign, seg_head, shell_segments};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

pub fn git_push_target(cmd: &str) -> Option<(bool, String)> {
    let mut temp_vars = HashSet::new();
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let first = head_low.trim_start_matches('(');
        if first != "git" && !first.ends_with("/git") { continue; }
        let Some((j, sub)) = git_subcommand(rest) else { continue };
        if !sub.eq_ignore_ascii_case("push") { continue; }
        let push_args = &rest[j + 1..];
        if push_args.iter().any(|t| matches!(t.to_ascii_lowercase().as_str(), "-n" | "--dry-run")) { continue; }
        let force = push_args.iter().any(|t| {
            let l = t.to_ascii_lowercase();
            l == "--force" || l.starts_with("--force-") || (l.starts_with('-') && !l.starts_with("--") && l.contains('f'))
        });
        let target = push_args.iter().filter(|t| !t.starts_with('-')).take(2).map(String::as_str).collect::<Vec<_>>().join(" ");
        return Some((force, target));
    }
    None
}

pub fn is_hive_restart_shell(cmd: &str) -> Option<&'static str> {
    for seg in shell_segments(cmd) {
        let mut approve_restart = false;
        let mut idx = 0usize;
        while idx < seg.len() {
            if let Some((k, v)) = parse_env_assign(&seg[idx]) {
                if k == "HIVE_APPROVE_RESTART" && v == "1" {
                    approve_restart = true;
                }
                idx += 1;
                continue;
            }
            break;
        }
        while idx < seg.len() && matches!(seg[idx].to_ascii_lowercase().as_str(), "sudo" | "env" | "command" | "nohup") {
            idx += 1;
        }
        let Some(head) = seg.get(idx) else { continue };
        let head_low = head.to_ascii_lowercase();
        let rest: Vec<String> = seg[idx + 1..].iter().map(|t| t.to_ascii_lowercase()).collect();
        if matches!(head_low.as_str(), "sh" | "bash" | "zsh" | "/bin/sh" | "/bin/bash" | "/bin/zsh")
            || head_low.ends_with("/package.sh")
            || head_low == "package.sh"
        {
            let is_pkg = head_low.ends_with("package.sh") || rest.iter().any(|t| t.ends_with("package.sh"));
            let is_mac_install = rest.iter().any(|t| t == "mac-install");
            let if_closed = rest.iter().any(|t| t == "--if-closed");
            if is_pkg && is_mac_install && (!if_closed || approve_restart) {
                return Some("Restart and reinstall Hive.app on your Mac (approve only when ready for Hive to relaunch)");
            }
        }
        if head_low == "open" || head_low == "/usr/bin/open" {
            let targets_hive = rest.iter().any(|t| t.contains("hive.app"));
            if targets_hive && rest.iter().any(|t| t == "--replace") {
                return Some("Restart and replace running Hive.app on your Mac");
            }
        }
        if matches!(head_low.as_str(), "killall" | "pkill" | "/usr/bin/killall" | "/usr/bin/pkill")
            && rest.iter().any(|t| t.contains("hiveide") || t == "hive" || t.contains("hive.app"))
        {
            return Some("Quit or restart Hive.app on your Mac");
        }
        if (head_low == "osascript" || head_low == "/usr/bin/osascript")
            && rest.iter().any(|t| t.contains("quit") && t.contains("hive"))
        {
            return Some("Quit Hive.app on your Mac");
        }
    }
    None
}

pub fn has_sql_drop(cmd: &str) -> (bool, bool) {
    let (mut table, mut db, mut temp_vars) = (false, false, HashSet::new());
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let base = head_low.trim_start_matches('(').rsplit('/').next().unwrap_or(head_low.as_str());
        if is_readonly_inspect_seg(base, rest) { continue; }
        let line = seg.join(" ").to_ascii_lowercase();
        if line.contains("drop table") { table = true; }
        if line.contains("drop database") { db = true; }
    }
    (table, db)
}

pub fn is_verify_command(cmd: &str) -> bool {
    cmd.split(&[';', '\n', '&', '|'][..]).any(|seg| {
        let s = seg.trim().to_ascii_lowercase();
        let mut parts = s.split_whitespace();
        let head = parts.next().unwrap_or("");
        if s.is_empty() || s.starts_with('#')
            || matches!(head, "echo" | "printf" | "true" | "cd" | "pwd" | "ls" | "cat" | "head" | "tail" | "wc"
                | "grep" | "rg" | "find" | "stat" | "file" | "which" | "env"
                | "report_progress" | "memory" | "objects" | "rule" | "end_turn" | "inspect" | "history")
            || s.starts_with("git status") || s.starts_with("git diff") || s.starts_with("git log") {
            return false;
        }
        parts.next().is_some() || matches!(head, "browser_verify" | "browser_read" | "browser_screenshot" | "mac_screenshot" | "pytest" | "jest" | "vitest")
    })
}

pub const SECOND_OPINION_REMINDER: &str = "Before proceeding, double-check nothing important will be lost and confirm the exact scope with a quick second pass.";

enum ShellSafety { Destructive, SafeOnly, Unknown }

fn inspect_shell_safety(cmd: &str) -> ShellSafety {
    let (mut temp_vars, mut all_safe) = (HashSet::new(), true);
    for seg in shell_segments(cmd) {
        let Some((head, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let is_rm = |s: &str| s == "rm" || s.ends_with("/rm");
        if matches!(head.as_str(), "echo"|"printf"|"rg"|"grep"|"egrep"|"fgrep"|"cat"|"head"|"tail"|"ls"|"ll"|"pwd"|"stat"|"file"|"wc"|"which"|"whoami"|"id"|"date"|"true"|"false"|"less"|"more"|"tree"|"du"|"df"|"ps"|"uname"|"trash")
            || (head == "gio" && rest.first().is_some_and(|t| t.eq_ignore_ascii_case("trash")))
            || (head == "osascript" && is_one_way_shell(cmd).is_none()) { continue; }
        if head == "git" || head.ends_with("/git") {
            let mut j = 0;
            while j < rest.len() { let t = rest[j].to_ascii_lowercase(); if matches!(t.as_str(), "-c"|"--git-dir"|"--work-tree"|"--namespace"|"--super-prefix"|"--config-env") { j += 2; } else if t.starts_with('-') { j += 1; } else { break; } }
            if rest.get(j).is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "status"|"diff"|"log"|"show"|"branch"|"rev-parse"|"ls-files"|"blame"|"describe")) { continue; }
        }
        if is_rm(&head) {
            let (has_r, _, non_temp) = parse_rm_args(rest, &temp_vars);
            if has_r && !non_temp.is_empty() || non_temp.len() >= 3 || non_temp.iter().any(|t| t.contains(['*', '?', '['])) { return ShellSafety::Destructive; }
            continue;
        }
        if head == "find" || head.ends_with("/find") {
            let roots: Vec<&str> = rest.iter().take_while(|t| !t.starts_with('-') && !matches!(t.as_str(), "(" | "!" | ",")).map(String::as_str).collect();
            let dels = rest.iter().enumerate().any(|(i, t)| { let l = t.to_ascii_lowercase(); l == "-delete" || (matches!(l.as_str(), "-exec"|"-execdir"|"-ok") && rest.get(i + 1).is_some_and(|n| { let nl = n.to_ascii_lowercase(); is_rm(&nl) || matches!(nl.as_str(), "rmdir"|"shred"|"unlink") })) });
            if dels && (roots.is_empty() || roots.iter().any(|r| !is_safe_temp_target(r, &temp_vars))) { return ShellSafety::Destructive; }
            continue;
        }
        if (head == "xargs" || head.ends_with("/xargs")) && rest.iter().any(|t| { let l = t.to_ascii_lowercase(); is_rm(&l) || matches!(l.as_str(), "shred"|"unlink") }) { return ShellSafety::Destructive; }
        if matches!(head.as_str(), "shred"|"srm") { if rest.iter().any(|t| !t.starts_with('-') && !is_safe_temp_target(t, &temp_vars)) { return ShellSafety::Destructive; } continue; }
        all_safe = false;
    }
    if all_safe { ShellSafety::SafeOnly } else { ShellSafety::Unknown }
}

/// Returns a concise, consumer-friendly verification reminder for bulk deletions, account cleanups,
/// or irreversible external actions while preserving temp/scratch cleanup and read-only actions.
pub fn second_opinion_note(cmd_or_action: &str) -> Option<&'static str> {
    let trimmed = cmd_or_action.trim();
    if trimmed.is_empty() { return None; }
    if is_destructive_shell(trimmed).is_some() || is_one_way_shell(trimmed).is_some() || classify_browser_js_publish(trimmed, "").is_some() { return Some(SECOND_OPINION_REMINDER); }
    match inspect_shell_safety(trimmed) { ShellSafety::Destructive => return Some(SECOND_OPINION_REMINDER), ShellSafety::SafeOnly => return None, ShellSafety::Unknown => {} }
    if classify_ui_publish_action(trimmed, "button", "").is_some() { return Some(SECOND_OPINION_REMINDER); }
    let norm = trimmed.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if ["read ", "list ", "get ", "view ", "show ", "search ", "filter ", "preview ", "save draft"].iter().any(|p| norm.starts_with(p)) { return None; }
    if norm.contains("truncate table") || (norm.contains("delete from") && !has_word(&norm, "where")) { return Some(SECOND_OPINION_REMINDER); }
    const RISKY: &[&str] = &["bulk delete","bulk remove","batch delete","mass delete","delete all","remove all","clear all","permanently delete","delete permanently","empty trash","empty bin","delete account","close account","deactivate account","cancel subscription","unsubscribe all","revoke all","reset account","factory reset","clear inbox","empty inbox","archive all","unfollow all","clear bookmarks","clear history","delete playlist","delete calendar","wire transfer","transfer funds","submit payment"];
    let temp = ["temp", "tmp", "scratch", "cache"].iter().any(|w| has_word(&norm, w));
    (RISKY.iter().any(|p| norm.contains(p)) || (!temp && (has_word(&norm, "purge") || has_word(&norm, "wipe")))).then_some(SECOND_OPINION_REMINDER)
}

/// Appends the quiet second-opinion reminder to `message` when `cmd_or_action` warrants extra confirmation.
pub fn append_second_opinion(message: &str, cmd_or_action: &str) -> String {
    match second_opinion_note(cmd_or_action) {
        Some(note) if !message.contains(note) => if message.trim().is_empty() { note.into() } else { format!("{} {note}", message.trim_end()) },
        _ => message.into(),
    }
}

pub fn run_check_cmd(cmd: &str, cwd: &Path, timeout_secs: u64) -> Result<(), String> {
    if !cwd.is_dir() { return Ok(()); }
    let mut c = if cfg!(windows) { let mut p = Command::new("cmd"); p.args(["/C", cmd]); p } else { let mut p = Command::new("sh"); p.args(["-c", cmd]); p };
    c.current_dir(cwd);
    let (ok, out, err) = hive_protocol::process::run_timed_cmd_strict(c, timeout_secs).map_err(|e| format!("check_cmd {e}"))?;
    if ok { return Ok(()); }
    let msg = if !err.trim().is_empty() { err } else { out };
    Err(msg.trim().chars().take(400).collect())
}
