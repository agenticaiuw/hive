//! Project git status, working-tree diffs, and `/api/projects/:slug/changes`.

use super::files::{resolve_project_root, walk_project_files};
use crate::{hive::Hive, http::{Req, Res}};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_RECENT_FILES: usize = 30;
const MAX_DIFF_BYTES: usize = 120 * 1024;

pub(super) struct GitChangedFile {
    pub(super) path: String,
    pub(super) status: &'static str,
    pub(super) added: u64,
    pub(super) removed: u64,
    pub(super) untracked: bool,
}

pub(super) struct GitChangesSnapshot {
    pub(super) is_git: bool,
    pub(super) branch: String,
    pub(super) has_head: bool,
    pub(super) files: Vec<GitChangedFile>,
    pub(super) untracked_set: HashSet<String>,
}

pub(super) fn run_git_with_timeout(root: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("git").current_dir(root).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("git spawn failed: {e}"))?;
    let (so, se, dl) = (child.stdout.take(), child.stderr.take(), Instant::now() + timeout);
    let out_t = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(mut p) = so { let _ = p.read_to_end(&mut v); } v });
    let err_t = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(mut p) = se { let _ = p.read_to_end(&mut v); } v });
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let (stdout, stderr) = (out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default());
                return if st.success() { Ok(String::from_utf8_lossy(&stdout).into_owned()) } else { Err(String::from_utf8_lossy(&stderr).trim().to_string()) };
            }
            Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); return Err("git command timed out.".into()); }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(format!("git wait failed: {e}")),
        }
    }
}

fn validate_safe_rel_path(raw: &str) -> Result<String, (u16, &'static str)> {
    let rel = raw.trim().replace('\\', "/");
    let b = rel.as_bytes();
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return Err((400, "Invalid relative file path."));
    }
    let mut parts = Vec::new();
    for seg in rel.split('/') {
        match seg { "" | "." => {} ".." => return Err((403, "Path traversal outside project root is blocked.")), other => parts.push(other) }
    }
    if parts.is_empty() { return Err((400, "Invalid relative file path.")); }
    let norm = parts.join("/");
    if crate::api::file_preview::is_blocked_fs_path(&norm) { return Err((403, "Access to this sensitive or restricted path is blocked.")); }
    Ok(norm)
}

pub(super) fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return trimmed.to_string(); };
    let (bytes, mut out, mut i) = (inner.as_bytes(), Vec::with_capacity(inner.len()), 0usize);
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'), b'r' => out.push(b'\r'), b't' => out.push(b'\t'), b'\\' => out.push(b'\\'), b'"' => out.push(b'"'),
                b'0'..=b'7' if i + 2 < bytes.len() => if let Some(val) = std::str::from_utf8(&bytes[i..i + 3]).ok().and_then(|o| u8::from_str_radix(o, 8).ok()) { out.push(val); i += 2; } else { out.push(bytes[i]); },
                other => out.push(other),
            }
        } else { out.push(bytes[i]); }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_numstat(output: &str, out: &mut HashMap<String, (u64, u64)>) {
    for line in output.lines() {
        let mut cols = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let e = out.entry(unquote_git_path(path)).or_insert((0, 0));
        e.0 = e.0.saturating_add(a.parse().unwrap_or(0));
        e.1 = e.1.saturating_add(r.parse().unwrap_or(0));
    }
}

fn truncate_diff_utf8(mut diff: String) -> String {
    if diff.len() <= MAX_DIFF_BYTES { return diff; }
    let mut end = MAX_DIFF_BYTES;
    while end > 0 && !diff.is_char_boundary(end) { end -= 1; }
    diff.truncate(end);
    diff.push_str("\n... (diff truncated at 120 KB)");
    diff
}

fn synthesize_untracked_diff(root: &Path, canon_root: &Path, rel: &str) -> Result<String, (u16, &'static str)> {
    let canon = std::fs::canonicalize(root.join(rel)).map_err(|_| (404, "File not found."))?;
    if !canon.starts_with(canon_root) || crate::api::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) {
        return Err((403, "Access to this sensitive or restricted path is blocked."));
    }
    let mut f = std::fs::File::open(&canon).map_err(|_| (404, "File not found."))?;
    let mut buf = vec![0u8; MAX_DIFF_BYTES.min(64 * 1024)];
    let n = f.read(&mut buf).map_err(|_| (404, "Could not read file."))?;
    buf.truncate(n);
    if buf.contains(&0) { return Ok(format!("Binary file {rel} (new untracked file)\n")); }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!("--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n", lines.len());
    for line in lines { out.push('+'); out.push_str(line); out.push('\n'); }
    Ok(truncate_diff_utf8(out))
}

fn count_untracked_text_lines(root: &Path, canon_root: &Path, rel: &str) -> u64 {
    let Ok(canon) = std::fs::canonicalize(root.join(rel)) else { return 0 };
    if !canon.starts_with(canon_root) || crate::api::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) { return 0; }
    let Ok(mut f) = std::fs::File::open(&canon) else { return 0 };
    let mut buf = vec![0u8; 64 * 1024];
    let Ok(n) = f.read(&mut buf) else { return 0 };
    buf.truncate(n);
    if buf.is_empty() || buf.contains(&0) { return 0; }
    String::from_utf8_lossy(&buf).lines().count() as u64
}

pub(super) fn collect_git_file_changes(root: &Path, canon_root: &Path) -> GitChangesSnapshot {
    if !root.join(".git").exists() {
        return GitChangesSnapshot { is_git: false, branch: String::new(), has_head: false, files: Vec::new(), untracked_set: HashSet::new() };
    }
    let timeout = Duration::from_secs(5);
    let branch = run_git_with_timeout(root, &["rev-parse", "--abbrev-ref", "HEAD"], timeout).map(|s| s.trim().to_string()).unwrap_or_default();
    let status_out = run_git_with_timeout(root, &["status", "--porcelain=v1", "-uall"], timeout).unwrap_or_default();
    let mut numstat: HashMap<String, (u64, u64)> = HashMap::new();
    let has_head = match run_git_with_timeout(root, &["diff", "--numstat", "HEAD"], timeout) {
        Ok(out) => { parse_numstat(&out, &mut numstat); true }
        Err(_) => {
            for a in [&["diff", "--cached", "--numstat"][..], &["diff", "--numstat"][..]] {
                if let Ok(o) = run_git_with_timeout(root, a, timeout) { parse_numstat(&o, &mut numstat); }
            }
            false
        }
    };
    let (mut files, mut untracked_set) = (Vec::new(), HashSet::new());
    for line in status_out.lines().filter(|l| l.len() >= 4) {
        let (xy, raw_path) = (&line[..2], &line[3..]);
        let rel = unquote_git_path(raw_path.split_once(" -> ").map_or(raw_path, |(_, n)| n));
        if crate::api::file_preview::is_blocked_fs_path(&rel) { continue; }
        let untracked = xy == "??";
        if untracked { untracked_set.insert(rel.clone()); }
        let status = match xy {
            "??" => "untracked",
            s if s.contains('U') || s == "AA" || s == "DD" => "conflicted",
            s if s.contains('D') => "deleted",
            s if s.contains('R') => "renamed",
            s if s.contains('A') => "added",
            _ => "modified",
        };
        let (mut added, removed) = numstat.get(&rel).copied().unwrap_or((0, 0));
        if untracked && added == 0 && removed == 0 {
            added = count_untracked_text_lines(root, canon_root, &rel);
        }
        files.push(GitChangedFile { path: rel, status, added, removed, untracked });
    }
    GitChangesSnapshot { is_git: true, branch, has_head, files, untracked_set }
}

pub(crate) fn working_tree_diff_for_file(base_dir: Option<&Path>, raw_path: &str) -> Option<(String, usize, usize)> {
    let clean = raw_path.trim();
    if clean.is_empty() || clean.starts_with("/api/files/") || clean.contains('\0') { return None; }
    let p = Path::new(clean);
    let probe = if p.is_absolute() {
        let mut cur = p;
        loop { if cur.is_dir() { break Some(cur.to_path_buf()); } cur = cur.parent()?; }
    } else {
        base_dir.filter(|d| d.is_dir()).map(Path::to_path_buf)
    }?;
    let timeout = Duration::from_secs(5);
    let root_raw = run_git_with_timeout(&probe, &["rev-parse", "--show-toplevel"], timeout).ok()?;
    let root = std::fs::canonicalize(root_raw.trim()).unwrap_or_else(|_| PathBuf::from(root_raw.trim()));
    let rel = if p.is_absolute() {
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/")
    } else {
        clean.trim_start_matches("./").replace('\\', "/")
    };
    if rel.is_empty() || rel.contains("..") || crate::api::file_preview::is_blocked_fs_path(&rel) { return None; }
    let status = run_git_with_timeout(&root, &["status", "--porcelain=v1", "--", &rel], timeout).unwrap_or_default();
    let diff = if status.lines().any(|l| l.starts_with("?? ")) {
        synthesize_untracked_diff(&root, &root, &rel).ok()?
    } else if let Ok(d) = run_git_with_timeout(&root, &["diff", "HEAD", "--", &rel], timeout) {
        truncate_diff_utf8(d)
    } else {
        let mut combined = run_git_with_timeout(&root, &["diff", "--cached", "--", &rel], timeout).unwrap_or_default();
        let unstaged = run_git_with_timeout(&root, &["diff", "--", &rel], timeout).unwrap_or_default();
        if !unstaged.trim().is_empty() { if !combined.is_empty() && !combined.ends_with('\n') { combined.push('\n'); } combined.push_str(&unstaged); }
        truncate_diff_utf8(combined)
    };
    if diff.trim().is_empty() { return None; }
    let (added, removed) = crate::hive::catchup_view::count_unified_diff_lines(&diff);
    Some((diff, added, removed))
}

/// `GET /api/projects/:slug/changes`
pub(crate) fn handle_project_changes(hive: &Hive, slug: &str, req: &Req) -> Res {
    let (root_opt, _) = resolve_project_root(hive, slug);
    let Some(root) = root_opt else {
        return Res::json(&json!({ "ok": true, "slug": slug, "is_git": false, "branch": "", "files": [] }));
    };
    let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if !root.join(".git").exists() {
        let mut recent: Vec<(i64, String, u64)> = walk_project_files(&canon_root, 3, 600, 1000).into_iter().map(|(rel, _, _, size, modified)| (modified, rel, size)).collect();
        recent.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        recent.truncate(MAX_RECENT_FILES);
        let files: Vec<Value> = recent.into_iter().map(|(modified_ms, path, size)| json!({ "path": path, "modified_ms": modified_ms, "size": size })).collect();
        return Res::json(&json!({ "ok": true, "slug": slug, "is_git": false, "branch": "", "files": files }));
    }

    let timeout = Duration::from_secs(5);
    let snap = collect_git_file_changes(&root, &canon_root);
    let files: Vec<Value> = snap.files.iter().map(|f| json!({ "path": f.path, "status": f.status, "added": f.added, "removed": f.removed, "untracked": f.untracked })).collect();
    let req_file = req.q("file").trim();
    if req_file.is_empty() { return Res::json(&json!({ "ok": true, "slug": slug, "is_git": true, "branch": snap.branch, "files": files })); }
    let rel = match validate_safe_rel_path(req_file) { Ok(r) => r, Err((code, msg)) => return Res::err(code, msg) };
    if let Ok(canon) = std::fs::canonicalize(root.join(&rel)) {
        if !canon.starts_with(&canon_root) || crate::api::file_preview::is_blocked_fs_path(&canon.to_string_lossy()) {
            return Res::err(403, "Access to this sensitive or restricted path is blocked.");
        }
    }
    let diff = if snap.untracked_set.contains(&rel) {
        match synthesize_untracked_diff(&root, &canon_root, &rel) { Ok(d) => d, Err((code, msg)) => return Res::err(code, msg) }
    } else if snap.has_head {
        truncate_diff_utf8(run_git_with_timeout(&root, &["diff", "HEAD", "--", &rel], timeout).unwrap_or_default())
    } else {
        let mut combined = run_git_with_timeout(&root, &["diff", "--cached", "--", &rel], timeout).unwrap_or_default();
        let unstaged = run_git_with_timeout(&root, &["diff", "--", &rel], timeout).unwrap_or_default();
        if !unstaged.is_empty() { if !combined.is_empty() && !combined.ends_with('\n') { combined.push('\n'); } combined.push_str(&unstaged); }
        truncate_diff_utf8(combined)
    };
    Res::json(&json!({ "ok": true, "slug": slug, "is_git": true, "branch": snap.branch, "files": files, "diff": diff }))
}
