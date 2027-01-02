//! Git working-tree checkpoint health inspection, porcelain parsing, and commit reminder formatting.

use super::files::{is_skipped_rel, numstat_target_path, read_text_file};
use std::path::Path;
use std::process::Command;

/// Default uncommitted-file threshold for atomic commit reminders and scoped commit gates.
pub const DIRTY_FILE_COMMIT_THRESHOLD: usize = 8;
/// Higher uncommitted-file threshold when a turn did not directly edit files in the repo.
pub const DIRTY_FILE_PASSIVE_THRESHOLD: usize = 15;
/// Default net changed-line threshold for atomic commit reminders and scoped commit gates.
pub const DIRTY_LINE_COMMIT_THRESHOLD: usize = 250;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyStatusEntry {
    pub code: String,
    pub path: String,
    pub untracked: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RepoCheckpointHealth {
    pub dirty_files: usize,
    pub dirty_lines: usize,
    pub secs_since_last_commit: Option<u64>,
    pub commits_ahead: usize,
    pub secs_since_last_push: Option<u64>,
    pub dirty_entries: Vec<DirtyStatusEntry>,
}

fn is_porcelain_code_byte(b: u8) -> bool {
    matches!(b, b' ' | b'M' | b'T' | b'A' | b'D' | b'R' | b'C' | b'U' | b'?' | b'!')
}

pub fn parse_git_status_porcelain(raw: &str) -> Vec<DirtyStatusEntry> {
    let mut out = Vec::new();
    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() { continue; }
        let b = line.as_bytes();
        let (code, path_raw) = if b.len() >= 4 && b[2] == b' ' && is_porcelain_code_byte(b[0]) && is_porcelain_code_byte(b[1]) {
            (line[..2].to_string(), &line[3..])
        } else if b.len() >= 3 && b[1] == b' ' && is_porcelain_code_byte(b[0]) && !matches!(b[0], b' ' | b'?' | b'!') {
            (format!(" {}", b[0] as char), &line[2..])
        } else { continue; };
        if code == "!!" { continue; }
        let mut rp = path_raw.trim();
        if code.contains('R') || code.contains('C') { if let Some((_, dst)) = rp.split_once(" -> ") { rp = dst.trim(); } }
        let clean = rp.trim_matches('"').replace('\\', "/");
        let path = clean.trim_start_matches("./").to_string();
        if !path.is_empty() { out.push(DirtyStatusEntry { untracked: code == "??", code, path }); }
    }
    out
}

pub fn format_dirty_file_list(entries: &[DirtyStatusEntry], total: usize) -> String {
    let mut items: Vec<String> = entries.iter().map(|e| e.path.trim()).filter(|p| !p.is_empty()).take(6).map(|p| format!("`{p}`")).collect();
    if items.is_empty() { return String::new(); }
    let rem = total.max(entries.len()).saturating_sub(items.len());
    if rem > 0 { items.push(format!("+{rem} more")); }
    items.join(", ")
}

fn home_tail(p: &str) -> Option<&str> {
    p.strip_prefix("~/").or_else(|| p.strip_prefix("/Users/").and_then(|r| r.split_once('/').map(|(_, a)| a)))
}

pub fn repo_relative_path(folder: &str, raw: &str) -> Option<String> {
    let f = folder.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`')).replace('\\', "/");
    let f_trim = f.trim_end_matches('/');
    let r = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`')).replace('\\', "/");
    if r.is_empty() { return None; }
    let is_abs = r.starts_with('/') || r.starts_with("~/") || (r.len() >= 3 && r.as_bytes()[0].is_ascii_alphabetic() && r.as_bytes()[1] == b':');
    if !is_abs { let rel = r.trim_start_matches("./").trim_end_matches('/'); return (!rel.is_empty()).then(|| rel.to_string()); }
    if f_trim.is_empty() { return None; }
    let strip_base = |cand: &str, base: &str| -> Option<String> {
        let b = base.trim_end_matches('/');
        if b.is_empty() { return None; }
        if cand.eq_ignore_ascii_case(b) { return Some(String::new()); }
        (cand.len() > b.len() && cand.is_char_boundary(b.len()) && cand[..b.len()].eq_ignore_ascii_case(b) && cand.as_bytes()[b.len()] == b'/')
            .then(|| cand[b.len() + 1..].trim_end_matches('/').to_string())
    };
    let canon_f = Path::new(f_trim).exists().then(|| hive_protocol::canonical_folder(f_trim).replace('\\', "/"));
    let canon_r = Path::new(&r).exists().then(|| hive_protocol::canonical_folder(&r).replace('\\', "/"));
    for cand in [Some(r.as_str()), canon_r.as_deref()].into_iter().flatten() {
        for base in [Some(f_trim), canon_f.as_deref()].into_iter().flatten() {
            if let Some(rel) = strip_base(cand, base) { return Some(rel); }
        }
    }
    if r.starts_with("~/") != f_trim.starts_with("~/") {
        if let (Some(rt), Some(ft)) = (home_tail(&r), home_tail(f_trim)) { if let Some(rel) = strip_base(rt, ft) { return Some(rel); } }
    }
    None
}

fn dirty_entry_matches_touched(entry: &DirtyStatusEntry, touched_rel: &str) -> bool {
    let (ep, tp) = (entry.path.trim_end_matches('/'), touched_rel.trim_end_matches('/'));
    if ep.is_empty() || tp.is_empty() { return false; }
    if ep.eq_ignore_ascii_case(tp) { return true; }
    let pfx = |c: &str, d: &str| c.len() > d.len() && c.is_char_boundary(d.len()) && c[..d.len()].eq_ignore_ascii_case(d) && c.as_bytes()[d.len()] == b'/';
    (entry.untracked && entry.path.ends_with('/') && pfx(tp, ep)) || pfx(ep, tp)
}

pub fn filter_checkpoint_health_for_agent(folder: &str, h: &RepoCheckpointHealth, touched_paths: &[String], repo_shell_mutated: bool) -> RepoCheckpointHealth {
    let (mut rel_files, mut has_root) = (Vec::<String>::new(), repo_shell_mutated);
    for p in touched_paths {
        if let Some(rel) = repo_relative_path(folder, p) { if rel.is_empty() { has_root = true; } else if !rel_files.contains(&rel) { rel_files.push(rel); } }
    }
    if rel_files.is_empty() && !has_root { return RepoCheckpointHealth { dirty_files: 0, dirty_lines: 0, dirty_entries: Vec::new(), ..h.clone() }; }
    if h.dirty_entries.is_empty() { return h.clone(); }
    let kept: Vec<DirtyStatusEntry> = h.dirty_entries.iter().filter(|e| rel_files.iter().any(|t| dirty_entry_matches_touched(e, t)) || (!e.untracked && has_root)).cloned().collect();
    let dirty_files = if kept.len() == h.dirty_entries.len() { h.dirty_files.max(kept.len()) } else { kept.len() };
    let dirty_lines = if dirty_files == 0 { 0 } else if kept.len() == h.dirty_entries.len() || kept.iter().any(|e| !e.untracked) { h.dirty_lines } else { 0 };
    RepoCheckpointHealth { dirty_files, dirty_lines, dirty_entries: kept, ..h.clone() }
}

fn fmt_age_hours(secs: u64) -> String {
    if secs >= 48 * 3600 { format!("{}d", secs / 86_400) } else if secs >= 3600 { format!("{}h", secs / 3600) } else { format!("{}m", (secs / 60).max(1)) }
}

pub fn inspect_repo_checkpoint_health(dir: &Path) -> Option<RepoCheckpointHealth> {
    if !dir.is_dir() { return None; }
    let d = dir.to_string_lossy();
    let go = |a: &[&str]| Command::new("git").args(["-C", &d]).args(a).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    if go(&["rev-parse", "--is-inside-work-tree"]).as_deref().map(str::trim) != Some("true") { return None; }
    let dirty_entries = go(&["status", "--porcelain"]).map(|s| parse_git_status_porcelain(&s)).unwrap_or_default();
    let mut h = RepoCheckpointHealth { dirty_files: dirty_entries.len(), dirty_entries, ..Default::default() };
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|x| x.as_secs()).unwrap_or(0);
    if h.dirty_files > 0 {
        if let Some(ns) = go(&["diff", "HEAD", "--numstat"]).or_else(|| go(&["diff", "--cached", "--numstat"])) {
            for l in ns.lines() { let mut c = l.split('\t'); if let (Some(a), Some(del), Some(rp)) = (c.next(), c.next(), c.next()) { if !is_skipped_rel(&numstat_target_path(rp)) { h.dirty_lines += a.parse::<usize>().unwrap_or(0) + del.parse::<usize>().unwrap_or(0); } } }
        }
        if let Some(u) = go(&["ls-files", "--others", "--exclude-standard"]) { for rel in u.lines().take(64).filter(|r| !is_skipped_rel(r)) { h.dirty_lines += read_text_file(&dir.join(rel)).map_or(0, |t| t.lines().count()); } }
        if let Some(ts) = go(&["log", "-1", "--format=%ct"]).and_then(|s| s.trim().parse::<u64>().ok()).filter(|&t| t > 0) { h.secs_since_last_commit = Some(now_s.saturating_sub(ts)); }
    }
    if let Some(ah) = go(&["rev-list", "--count", "@{u}..HEAD"]).and_then(|s| s.trim().parse::<usize>().ok()) {
        h.commits_ahead = ah;
        if ah > 0 { if let Some(ts) = go(&["rev-list", "--reverse", "--format=%ct", "@{u}..HEAD"]).and_then(|s| s.lines().find_map(|l| l.trim().parse::<u64>().ok())).filter(|&t| t > 0) { h.secs_since_last_push = Some(now_s.saturating_sub(ts)); } }
    }
    Some(h)
}

pub fn format_repo_checkpoint_notice(folder: &str, h: &RepoCheckpointHealth, remote_device: Option<&str>, require_on_any_dirty: bool) -> Option<(bool, String)> {
    let f = folder.trim();
    if f.is_empty() { return None; }
    let (mut cr, mut pr) = (Vec::new(), Vec::new());
    if h.dirty_files > 0 {
        if h.dirty_files >= DIRTY_FILE_COMMIT_THRESHOLD || require_on_any_dirty { cr.push(format!("{} dirty file(s)", h.dirty_files)); }
        if h.dirty_lines >= DIRTY_LINE_COMMIT_THRESHOLD { cr.push(format!("{} uncommitted lines", h.dirty_lines)); }
        if let Some(age) = h.secs_since_last_commit.filter(|&s| s > 12 * 3600) { cr.push(format!("last commit {} ago", fmt_age_hours(age))); }
    }
    if h.commits_ahead >= 10 { pr.push(format!("{} commits ahead of upstream", h.commits_ahead)); }
    if h.commits_ahead > 0 { if let Some(age) = h.secs_since_last_push.filter(|&s| s > 4 * 3600) { pr.push(format!("unpushed for {}", fmt_age_hours(age))); } }
    if cr.is_empty() && pr.is_empty() { return None; }
    let via = remote_device.filter(|d| !d.trim().is_empty()).map(|d| format!(" via `{d}_shell`")).unwrap_or_default();
    let flist = format_dirty_file_list(&h.dirty_entries, h.dirty_files);
    let lp = if flist.is_empty() { String::new() } else { format!("{flist} — ") };
    let mut parts = Vec::new();
    if !cr.is_empty() { parts.push(format!("Checkpoint commit required in `{f}` ({}): {lp}run `git -C \"{f}\" status --short` then `git -C \"{f}\" add <verified-files> && git -C \"{f}\" commit -m \"<focused summary>\"`{via} (never stage secrets or build artifacts).", cr.join(", "))); }
    if !pr.is_empty() { parts.push(format!("Push reminder for `{f}` ({}): run a non-force `git -C \"{f}\" push`{via} (NEVER force-push).", pr.join(", "))); }
    Some((!cr.is_empty(), parts.join(" ")))
}

pub fn format_remote_checkpoint_fallback(folder: &str, device: &str, edited_count: usize) -> String {
    let (f, cnt) = (folder.trim(), if edited_count > 0 { format!("{edited_count} remote edit(s)") } else { "remote edits".into() });
    format!("Remote workspace checkpoint required in `{f}` ({cnt} via `{device}` with no subsequent commit): run `git -C \"{f}\" status --short && git -C \"{f}\" add <verified-files> && git -C \"{f}\" commit -m \"<focused summary>\"` via `{device}_shell` (never stage secrets/build artifacts; non-force `git -C \"{f}\" push` only when ready, NEVER force-push).")
}
