//! Git commit diff & metadata endpoint (`GET /api/projects/:slug/commits/:sha`, `GET /api/commits/:sha`).

use super::files::resolve_project_root;
use super::git_changes::{run_git_with_timeout, unquote_git_path};
use super::s;
use crate::{api::file_preview::is_blocked_fs_path, hive::Hive, http::{Req, Res}};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

const GIT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_FILE_DIFF_BYTES: usize = 64 * 1024;
const MAX_COMMIT_DIFF_BYTES: usize = 512 * 1024;
const PATHSPEC_CHUNK: usize = 80;

struct CommitFileEntry { path: String, old_path: Option<String>, status: String, added: u64, removed: u64, binary: bool }

fn is_valid_sha(raw: &str) -> bool { (6..=40).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_hexdigit()) }

fn probe_repo(root: &Path, spec: &str, seen: &mut HashSet<PathBuf>) -> bool {
    root.is_dir() && seen.insert(std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()))
        && run_git_with_timeout(root, &["cat-file", "-e", spec], GIT_TIMEOUT).is_ok()
}

fn resolve_commit_repo(hive: &Hive, slug_opt: Option<&str>, sha: &str) -> Option<(String, PathBuf)> {
    let (spec, mut seen) = (format!("{sha}^{{commit}}"), HashSet::new());
    if let Some(raw_slug) = slug_opt.map(str::trim).filter(|x| !x.is_empty()) {
        let root = resolve_project_root(hive, raw_slug).0?;
        let canon = crate::hive::project_lead::canonical_project_slug(hive, raw_slug);
        return probe_repo(&root, &spec, &mut seen).then(|| (if canon.is_empty() { raw_slug.into() } else { canon }, root));
    }
    let db_projs = hive.db.all("select slug, path from projects where coalesce(status,'active')!='archived' and trim(coalesce(path,''))!='' order by updated desc", &[]);
    if let Some(r) = hive.repo.as_deref().filter(|p| p.is_dir()) {
        if probe_repo(r, &spec, &mut seen) {
            let canon = std::fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf());
            let slug = db_projs.iter().find_map(|row| {
                let p = PathBuf::from(s(&row["path"]));
                (p.is_dir() && std::fs::canonicalize(&p).unwrap_or(p) == canon).then(|| s(&row["slug"])).filter(|x| !x.trim().is_empty())
            }).unwrap_or_else(|| "hive".into());
            return Some((slug, r.to_path_buf()));
        }
    }
    for row in db_projs {
        let path = PathBuf::from(s(&row["path"]));
        if probe_repo(&path, &spec, &mut seen) { return Some((s(&row["slug"]), path)); }
    }
    for ent in std::fs::read_dir(hive.state.join("work")).into_iter().flatten().flatten() {
        let p = ent.path();
        if p.is_dir() && probe_repo(&p, &spec, &mut seen) { return Some((ent.file_name().to_string_lossy().into_owned(), p)); }
    }
    None
}

fn parse_name_status_z(raw: &str) -> Vec<CommitFileEntry> {
    let (toks, mut out, mut i): (Vec<&str>, Vec<CommitFileEntry>, usize) = (raw.split('\0').collect(), Vec::new(), 0);
    while i < toks.len() {
        if toks[i].is_empty() { i += 1; continue; }
        let ch = toks[i].chars().next().unwrap_or('M');
        let (old_p, new_p, step) = if matches!(ch, 'R' | 'C') {
            if i + 2 >= toks.len() { break; }
            (Some(toks[i + 1].to_string()), toks[i + 2].to_string(), 3)
        } else {
            if i + 1 >= toks.len() { break; }
            (None, toks[i + 1].to_string(), 2)
        };
        i += step;
        if !is_blocked_fs_path(&new_p) && !old_p.as_deref().is_some_and(is_blocked_fs_path) {
            out.push(CommitFileEntry { path: new_p, old_path: old_p, status: ch.to_string(), added: 0, removed: 0, binary: false });
        }
    }
    out
}

fn parse_numstat_z(raw: &str) -> HashMap<String, (u64, u64, bool)> {
    let toks: Vec<&str> = raw.split('\0').collect();
    let (mut out, mut i) = (HashMap::new(), 0usize);
    while i < toks.len() {
        if toks[i].is_empty() { i += 1; continue; }
        let mut c = toks[i].splitn(3, '\t');
        let (Some(a), Some(r), Some(rest)) = (c.next(), c.next(), c.next()) else { i += 1; continue; };
        let path = if rest.is_empty() { if i + 2 >= toks.len() { break; } let p = toks[i + 2].to_string(); i += 3; p } else { i += 1; rest.to_string() };
        out.insert(path, (a.parse().unwrap_or(0), r.parse().unwrap_or(0), a == "-" && r == "-"));
    }
    out
}

fn section_path(lines: &[&str], entries: &[CommitFileEntry]) -> Option<String> {
    let mut del_path = None;
    for &l in lines.iter().take(12) {
        if l.starts_with("@@ ") { break; }
        if let Some(p) = l.strip_prefix("rename to ").or_else(|| l.strip_prefix("copy to ")).or_else(|| l.strip_prefix("+++ b/")) { return Some(unquote_git_path(p)); }
        if let Some(p) = l.strip_prefix("--- a/") { del_path = Some(unquote_git_path(p)); }
    }
    del_path.or_else(|| {
        let hdr = lines.first().copied().unwrap_or("");
        entries.iter().find(|e| hdr == format!("diff --git a/{} b/{}", e.old_path.as_deref().unwrap_or(&e.path), e.path)).map(|e| e.path.clone())
    })
}

fn collect_patch_map(root: &Path, full_sha: &str, entries: &[CommitFileEntry]) -> (HashMap<String, String>, HashSet<String>) {
    let (mut diffs, mut bins) = (HashMap::new(), HashSet::new());
    let targets: Vec<&CommitFileEntry> = entries.iter().filter(|e| !e.binary).collect();
    for chunk in targets.chunks(PATHSPEC_CHUNK) {
        let mut args = vec!["-c", "core.quotePath=false", "diff-tree", "-p", "--no-commit-id", "--no-ext-diff", "--no-color", "--no-textconv", "--root", "-M", "-m", "--first-parent", full_sha, "--"];
        for e in chunk { if let Some(old) = e.old_path.as_deref() { args.push(old); } args.push(&e.path); }
        let Ok(raw) = run_git_with_timeout(root, &args, GIT_TIMEOUT) else { continue; };
        let mut sections: Vec<Vec<&str>> = Vec::new();
        for line in raw.lines() {
            if line.starts_with("diff --git ") { sections.push(vec![line]); } else if let Some(cur) = sections.last_mut() { cur.push(line); }
        }
        for sec in sections {
            let Some(p) = section_path(&sec, entries) else { continue; };
            if sec.iter().take(12).any(|l| l.starts_with("Binary files ") || *l == "GIT binary patch") { bins.insert(p); } else { diffs.insert(p, sec.join("\n")); }
        }
    }
    (diffs, bins)
}

fn truncate_utf8(mut text: String, limit: usize) -> (String, bool) {
    if text.len() <= limit { return (text, false); }
    if limit == 0 { return (String::new(), true); }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) { end -= 1; }
    text.truncate(end);
    (text, true)
}

fn commit_diff_response(hive: &Hive, slug_opt: Option<&str>, sha: &str) -> Res {
    if !is_valid_sha(sha) { return Res::err(400, "Invalid commit SHA (expected 6-40 hexadecimal characters)."); }
    let Some((project, root)) = resolve_commit_repo(hive, slug_opt, sha) else { return Res::err(404, "Commit not found."); };
    let Ok(meta_raw) = run_git_with_timeout(&root, &["show", "-s", "--format=%H%x00%h%x00%s%x00%b%x00%an%x00%ae%x00%at%x00%P", sha], GIT_TIMEOUT) else { return Res::err(404, "Commit not found."); };
    let f: Vec<&str> = meta_raw.split('\0').collect();
    if f.len() < 8 { return Res::err(500, "Could not parse commit metadata."); }
    let (full_sha, short_sha) = (f[0].trim(), f[1].trim());
    let (subject, body) = (f[2].trim_end_matches(['\r', '\n']), f[3].trim_end_matches(['\r', '\n']));
    let (author, author_email, authored_at) = (f[4].trim(), f[5].trim(), f[6].trim().parse::<i64>().unwrap_or(0).saturating_mul(1000));
    let parents: Vec<String> = f[7].split_whitespace().map(String::from).collect();
    let ns_raw = run_git_with_timeout(&root, &["diff-tree", "--no-commit-id", "--name-status", "-r", "--root", "-M", "-m", "--first-parent", "-z", full_sha], GIT_TIMEOUT).unwrap_or_default();
    let num_raw = run_git_with_timeout(&root, &["diff-tree", "--no-commit-id", "--numstat", "-r", "--root", "-M", "-m", "--first-parent", "-z", full_sha], GIT_TIMEOUT).unwrap_or_default();
    let (mut entries, stats_map) = (parse_name_status_z(&ns_raw), parse_numstat_z(&num_raw));
    for e in &mut entries { if let Some(&(a, r, bin)) = stats_map.get(&e.path) { e.added = a; e.removed = r; e.binary = bin; } }
    let (mut diffs, extra_bins) = if entries.is_empty() { (HashMap::new(), HashSet::new()) } else { collect_patch_map(&root, full_sha, &entries) };
    let (mut remaining, mut total_added, mut total_removed) = (MAX_COMMIT_DIFF_BYTES, 0u64, 0u64);
    let files: Vec<Value> = entries.into_iter().map(|mut e| {
        if extra_bins.contains(&e.path) { e.binary = true; }
        total_added = total_added.saturating_add(e.added); total_removed = total_removed.saturating_add(e.removed);
        let (diff, truncated) = if e.binary { (String::new(), false) } else {
            let (d, tr) = truncate_utf8(diffs.remove(&e.path).unwrap_or_default(), MAX_FILE_DIFF_BYTES.min(remaining));
            remaining = remaining.saturating_sub(d.len()); (d, tr)
        };
        json!({"path": e.path, "old_path": e.old_path, "status": e.status, "added": e.added, "removed": e.removed, "binary": e.binary, "truncated": truncated, "diff": diff})
    }).collect();
    Res::json(&json!({"ok": true, "project": project, "sha": full_sha, "short_sha": short_sha, "subject": subject, "body": body, "author": author, "author_email": author_email, "authored_at": authored_at, "parents": parents, "stats": {"files": files.len(), "added": total_added, "removed": total_removed}, "files": files}))
}

/// `GET /api/projects/:slug/commits/:sha`
pub(crate) fn handle_project_commit_diff(hive: &Hive, slug: &str, sha: &str) -> Res { commit_diff_response(hive, Some(slug), sha) }

/// `GET /api/commits/:sha` (optional `?project=<slug>`)
pub(crate) fn handle_commit_diff(hive: &Hive, sha: &str, req: &Req) -> Res {
    let proj = req.q("project").trim();
    commit_diff_response(hive, (!proj.is_empty()).then_some(proj), sha)
}
