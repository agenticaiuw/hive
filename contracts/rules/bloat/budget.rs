//! File-growth checks, untracked file scanning, git commit target parsing, and committed-slice bloat.

use super::files::{
    git_added_file_set, git_numstat_rows, git_numstat_source, in_scope, is_over_budget,
    is_source_file, is_test_source_file, prod_totals, read_text_file, suppression_hack_kind,
};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

pub(super) fn oversized_growing_file(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>) -> Option<(String, usize)> {
    let mut worst: Option<(String, usize)> = None;
    for (a, d, path) in git_numstat_rows(folder, diff_args, scope)? {
        if a <= d { continue; }
        if let Some(loc) = read_text_file(&Path::new(folder).join(&path)).map(|t| t.lines().count()).filter(|&n| n > 1500) {
            if worst.as_ref().is_none_or(|(_, n)| loc > *n) { worst = Some((path, loc)); }
        }
    }
    worst
}

pub(super) fn monolith_growth_file(folder: &str, rows: &[(usize, usize, String)], incoming: &[(String, isize)]) -> Option<(String, usize, usize)> {
    let (mut worst, mut seen): (Option<(String, usize, usize)>, HashSet<String>) = (None, HashSet::new());
    for (a, d, path) in rows.iter().filter(|(_, _, p)| !is_test_source_file(p)) {
        let norm = hive_protocol::normalize_rel_path(path); seen.insert(norm.clone());
        let diff_net = a.saturating_sub(*d);
        let extra: isize = incoming.iter().filter(|(p, _)| *p == norm).map(|(_, d)| *d).sum();
        let net = (diff_net as isize + extra).max(0) as usize;
        if net <= 80 { continue; }
        if let Some(prior) = read_text_file(&Path::new(folder).join(path)).map(|t| t.lines().count().saturating_sub(diff_net)).filter(|&p| p > 1000) {
            if worst.as_ref().is_none_or(|(_, _, n)| net > *n) { worst = Some((path.clone(), prior, net)); }
        }
    }
    for (norm, delta) in incoming.iter().filter(|(p, d)| *d > 80 && !seen.contains(p) && !is_test_source_file(p)) {
        if let Some(cur) = read_text_file(&Path::new(folder).join(norm)).map(|t| t.lines().count()).filter(|&n| n > 1000) {
            let net = *delta as usize;
            if worst.as_ref().is_none_or(|(_, _, n)| net > *n) { worst = Some((norm.clone(), cur, net)); }
        }
    }
    worst
}

pub(super) fn all_small_new_modules(folder: &str, rows: &[(usize, usize, String)], added_set: &HashSet<String>, untracked: &[(String, usize)], incoming_new: &[(String, usize)], total_net: usize, disk: bool) -> bool {
    if total_net > 1500 { return false; }
    let mut locs: Vec<(String, usize)> = Vec::new();
    for (a, d, path) in rows.iter().filter(|(a, _, p)| *a > 0 && !is_test_source_file(p)) {
        let norm = hive_protocol::normalize_rel_path(path);
        if *d > 0 || !added_set.contains(&norm) { return false; }
        let loc = if disk { read_text_file(&Path::new(folder).join(path)).map(|t| t.lines().count()).unwrap_or(*a) } else { *a };
        locs.push((norm, loc));
    }
    for (path, lines) in untracked.iter().chain(incoming_new.iter()).filter(|(p, _)| !is_test_source_file(p)) {
        let norm = hive_protocol::normalize_rel_path(path);
        if let Some(e) = locs.iter_mut().find(|(p, _)| *p == norm) { e.1 = e.1.max(*lines); } else { locs.push((norm, *lines)); }
    }
    locs.is_empty() || if locs.len() == 1 { locs[0].1 < 350 } else { locs.iter().all(|(_, n)| *n < 300) }
}

pub(super) struct UntrackedScan {
    pub(super) prod_lines: usize,
    pub(super) prod_files: Vec<(String, usize)>,
    pub(super) biggest_any: Option<(String, usize)>,
    pub(super) biggest_prod: Option<(String, usize)>,
    pub(super) sup: Option<(String, &'static str)>,
}

pub(super) fn scan_untracked(folder: &str, scope: Option<&HashSet<String>>, check_sup: bool) -> UntrackedScan {
    let mut out = UntrackedScan { prod_lines: 0, prod_files: Vec::new(), biggest_any: None, biggest_prod: None, sup: None };
    let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() else { return out; };
    for rel in String::from_utf8_lossy(&o.stdout).lines().filter(|r| is_source_file(r) && in_scope(scope, r)) {
        let (is_test, file) = (is_test_source_file(rel), Path::new(folder).join(rel));
        let txt_opt = read_text_file(&file);
        let lines = match &txt_opt {
            Some(t) => t.lines().count(),
            None if file.is_file() && !file.is_symlink() && file.metadata().is_ok_and(|m| m.len() > 512 * 1024) => git_numstat_source(folder, &["diff", "--no-index", "--numstat", "--", "/dev/null", rel], None).unwrap_or_default().0,
            None => continue,
        };
        if out.biggest_any.as_ref().is_none_or(|(_, n)| lines > *n) { out.biggest_any = Some((rel.into(), lines)); }
        if !is_test {
            out.prod_lines += lines; out.prod_files.push((rel.into(), lines));
            if out.biggest_prod.as_ref().is_none_or(|(_, n)| lines > *n) { out.biggest_prod = Some((rel.into(), lines)); }
        }
        if check_sup && out.sup.is_none() { if let Some(kind) = txt_opt.as_deref().and_then(|t| t.lines().find_map(|l| suppression_hack_kind(rel, l))) { out.sup = Some((rel.into(), kind)); } }
    }
    out
}

#[cfg(test)]
pub(super) fn untracked_lines_in(folder: &str, scope: Option<&HashSet<String>>) -> usize {
    scan_untracked(folder, scope, false).prod_lines
}

fn commit_has_all_flag(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" { break; }
        if a == "--all" || a == "-a" { return true; }
        if matches!(a, "-m" | "-F" | "-C" | "-c" | "-t" | "--message" | "--file" | "--author" | "--date" | "--template" | "--fixup" | "--squash" | "--cleanup" | "--trailer" | "--pathspec-from-file") { i += 2; continue; }
        if let Some(rest) = a.strip_prefix('-').filter(|r| !r.is_empty() && !r.starts_with('-')) {
            for ch in rest.chars() { if ch == 'a' { return true; } else if matches!(ch, 'm' | 'F' | 'C' | 'c' | 't') { break; } }
        }
        i += 1;
    }
    false
}

pub fn git_commit_target(cmd: &str, default_folder: &str) -> Option<(String, bool)> {
    let (mut segs, mut cur, mut tok, mut q, mut esc) = (Vec::new(), Vec::new(), String::new(), None::<char>, false);
    let flush = |segs: &mut Vec<Vec<String>>, cur: &mut Vec<String>, tok: &mut String| {
        if !tok.is_empty() { cur.push(std::mem::take(tok)); }
        if !cur.is_empty() { segs.push(std::mem::take(cur)); }
    };
    let mut it = cmd.chars().peekable();
    while let Some(c) = it.next() {
        if esc { tok.push(c); esc = false; continue; }
        if let Some(qc) = q { if c == '\\' && qc == '"' { esc = true; } else if c == qc { q = None; } else { tok.push(c); } continue; }
        match c {
            '\\' => esc = true, '\'' | '"' => q = Some(c),
            ';' | '\n' | '|' => flush(&mut segs, &mut cur, &mut tok),
            '&' if it.peek() == Some(&'&') => { it.next(); flush(&mut segs, &mut cur, &mut tok); }
            c if c.is_whitespace() => { if !tok.is_empty() { cur.push(std::mem::take(&mut tok)); } }
            _ => tok.push(c),
        }
    }
    flush(&mut segs, &mut cur, &mut tok);
    let (mut cur_dir, mut found) = (default_folder.trim().to_string(), None::<(String, bool)>);
    for toks in segs {
        let mut i = 0;
        while i < toks.len() && (matches!(toks[i].as_str(), "sudo" | "env") || (toks[i].contains('=') && !toks[i].starts_with('-'))) { i += 1; }
        if i >= toks.len() { continue; }
        if toks[i] == "cd" && i + 1 < toks.len() { let d = toks[i + 1].trim(); if !d.is_empty() && !d.starts_with('-') { cur_dir = d.to_string(); } continue; }
        if toks[i].rsplit('/').next().unwrap_or(&toks[i]) != "git" { continue; }
        let (mut j, mut c_dir, mut sub) = (i + 1, String::new(), "");
        while j < toks.len() {
            let a = toks[j].as_str();
            if a == "-C" && j + 1 < toks.len() { c_dir = toks[j + 1].clone(); j += 2; continue; }
            if let Some(r) = a.strip_prefix("-C").filter(|r| !r.is_empty()) { c_dir = r.into(); j += 1; continue; }
            if matches!(a, "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") && j + 1 < toks.len() { j += 2; continue; }
            if a.starts_with('-') { j += 1; continue; }
            sub = a; break;
        }
        if sub == "commit" {
            let (target, all) = (if c_dir.is_empty() { cur_dir.clone() } else { c_dir }, commit_has_all_flag(&toks[j + 1..]));
            match &mut found { Some((_, pa)) => *pa |= all, None => found = Some((target, all)) }
        }
    }
    found
}

pub fn git_merge_in_progress(folder: &str) -> bool {
    let f = folder.trim();
    !f.is_empty() && Command::new("git").args(["-C", f, "rev-parse", "-q", "--verify", "MERGE_HEAD"]).output().is_ok_and(|o| o.status.success())
}

pub(super) fn committed_slice_bloat(folder: &str, base_ref: &str, sc: Option<&HashSet<String>>, established: bool) -> Option<String> {
    let br = base_ref.trim();
    if br.is_empty() || br.starts_with('-') || br == "HEAD" { return None; }
    let range = format!("{br}..HEAD");
    let (b_add, b_del) = prod_totals(&git_numstat_rows(folder, &["diff", &range, "--numstat"], sc)?);
    if !is_over_budget(b_add, b_del, established) { return None; }
    let rev_o = Command::new("git").args(["-C", folder, "rev-list", "--no-merges", "--max-count=20", &range]).output().ok().filter(|o| o.status.success())?;
    for sha in String::from_utf8_lossy(&rev_o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(c_rows) = git_numstat_rows(folder, &["diff-tree", "--no-commit-id", "--numstat", "-r", sha], sc) else { continue };
        let (c_add, c_del) = prod_totals(&c_rows);
        if !is_over_budget(c_add, c_del, established) { continue; }
        let added_set = git_added_file_set(folder, &["diff-tree", "--no-commit-id", "--name-only", "-r", "--diff-filter=A", sha], sc);
        if !all_small_new_modules(folder, &c_rows, &added_set, &[], &[], c_add.saturating_sub(c_del), false) {
            return Some(format!("Anti-bloat guard: commit {} added +{c_add} / -{c_del} production lines without offsetting deletions. Consolidate repeated logic or split into small modular files.", &sha[..sha.len().min(8)]));
        }
    }
    None
}
