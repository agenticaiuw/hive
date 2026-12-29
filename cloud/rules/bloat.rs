use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
pub(super) const RULE_TAG: &str = concat!("@hive-rule", ":R");
pub(super) fn is_skipped_rel(rel: &str) -> bool {
    let low = rel.trim().trim_matches('"').to_ascii_lowercase();
    low.is_empty() || low.ends_with(".lock") || low.ends_with("-lock.json") || low.contains(".min.") || low.starts_with(".hive/")
}
pub fn is_source_file(rel: &str) -> bool {
    if is_skipped_rel(rel) { return false; }
    let low = rel.trim().trim_matches('"').to_ascii_lowercase();
    [".rs", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".swift", ".cs", ".go",
     ".java", ".kt", ".c", ".cc", ".cpp", ".h", ".hpp", ".m", ".mm", ".sh", ".bash", ".zsh", ".ps1",
     ".html", ".css", ".scss", ".less", ".vue", ".svelte", ".rb", ".zig", ".dart", ".lua", ".php", ".sql"]
        .iter().any(|e| low.ends_with(e))
}
pub fn is_test_source_file(rel: &str) -> bool {
    let raw = rel.trim().trim_matches('"').replace('\\', "/");
    let low = raw.to_ascii_lowercase();
    let mut parts = low.split('/').filter(|s| !s.is_empty());
    let Some(fname) = parts.next_back() else { return false };
    if parts.any(|s| matches!(s, "test" | "tests" | "__tests__" | "__mocks__" | "spec" | "specs")) || fname.contains(".test.") || fname.contains(".spec.") { return true; }
    let stem = fname.rsplit_once('.').map_or(fname, |(s, _)| s);
    if matches!(stem, "test" | "tests" | "spec" | "specs") || stem.starts_with("test_") || stem.starts_with("tests_") || ["_test", "_tests", "-test", "-tests", "_spec", "-spec"].iter().any(|s| stem.ends_with(s)) { return true; }
    let orig = raw.rsplit('/').next().unwrap_or(&raw);
    let os = orig.rsplit_once('.').map_or(orig, |(s, _)| s);
    ["Tests", "Test", "Specs", "Spec"].iter().any(|s| os.ends_with(s))
}
pub fn read_text_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 { return None; }
    let bytes = std::fs::read(path).ok()?;
    (!bytes.iter().take(1024).any(|&b| b == 0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
}
pub(super) fn tracked_text_files(folder: &str) -> Vec<(String, String)> {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() { return vec![]; }
    let Some(o) = Command::new("git").args(["-C", folder, "ls-files", "-z"]).output().ok().filter(|o| o.status.success()) else { return vec![] };
    o.stdout.split(|&b| b == 0).filter_map(|raw| {
        let rel = String::from_utf8_lossy(raw).into_owned();
        (!is_skipped_rel(&rel)).then(|| read_text_file(&Path::new(folder).join(&rel)).map(|t| (rel, t))).flatten()
    }).collect()
}
fn has_dead_code_allow(line: &str) -> bool {
    let code = line.trim_start().split("//").next().unwrap_or("");
    code.contains("#[") && code.contains("allow(") && code.contains(concat!("dead_", "code"))
}
pub(super) fn suppression_hack_kind(rel: &str, line: &str) -> Option<&'static str> {
    let low = rel.trim().to_ascii_lowercase();
    if low.ends_with(".rs") { has_dead_code_allow(line).then_some("dead-code suppression attribute") }
    else if [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".html", ".vue", ".svelte"].iter().any(|e| low.ends_with(e)) {
        [concat!("eslint", "-disable"), concat!("@ts", "-ignore"), concat!("@ts", "-nocheck")].iter().any(|p| line.contains(p)).then_some("lint/type suppression comment")
    } else if low.ends_with(".py") && (line.contains(concat!("# type:", " ignore")) || line.contains(concat!("# ", "noqa"))) {
        Some("lint/type suppression comment")
    } else { None }
}
pub(super) fn norm_scope_rel(norm_f: &str, canon_f: &str, raw: &str) -> String {
    let strip = |p: &str| [canon_f, norm_f].into_iter().filter(|b| !b.is_empty()).find_map(|b| p.strip_prefix(b).and_then(|r| r.strip_prefix('/')).map(String::from));
    let n = crate::normalize_rel_path(raw);
    if let Some(r) = strip(&n) { return r; }
    let p = Path::new(raw.trim());
    if p.is_absolute() {
        let canon = std::fs::canonicalize(p).ok().or_else(|| Some(std::fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?)));
        if let Some(r) = canon.as_deref().and_then(|c| c.to_str()).map(crate::normalize_rel_path).and_then(|c| strip(&c)) { return r; }
    }
    n.trim_start_matches('/').into()
}
fn in_scope(scope: Option<&HashSet<String>>, rel: &str) -> bool { scope.is_none_or(|s| s.contains(&crate::normalize_rel_path(rel))) }
fn scan_diff_added_lines(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>, mut pred: impl FnMut(&str, &str) -> bool) -> Option<String> {
    let o = Command::new("git").args(["-C", folder, "diff", "-U0"]).args(diff_args).output().ok().filter(|o| o.status.success())?;
    let mut cur = String::new();
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(p) = line.strip_prefix("+++ b/") { cur = p.to_string(); }
        else if line.starts_with("+++ ") { cur.clear(); }
        else if let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++ ")) {
            if !cur.is_empty() && !is_skipped_rel(&cur) && in_scope(scope, &cur) && pred(&cur, added) { return Some(cur); }
        }
    }
    None
}
fn diff_suppression_file(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>) -> Option<(String, &'static str)> {
    let mut hit = None;
    let file = scan_diff_added_lines(folder, diff_args, scope, |rel, line| { hit = suppression_hack_kind(rel, line); hit.is_some() })?;
    hit.map(|kind| (file, kind))
}
fn numstat_target_path(raw: &str) -> String {
    let s = raw.trim().trim_matches('"');
    if let (Some(l), Some(r)) = (s.find('{'), s.rfind('}')) {
        if l < r { if let Some((_, dst)) = s[l + 1..r].split_once(" => ") { return format!("{}{}{}", &s[..l], dst.trim(), &s[r + 1..]).replace("//", "/").trim_start_matches('/').into(); } }
    }
    s.split_once(" => ").map_or_else(|| s.into(), |(_, dst)| dst.trim().trim_matches('"').into())
}
fn git_numstat_rows(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> Option<Vec<(usize, usize, String)>> {
    let o = Command::new("git").arg("-C").arg(folder).args(args).output().ok()?;
    if !(o.status.success() || args.contains(&"--no-index") && o.status.code() == Some(1)) { return None; }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let mut cols = line.split('\t');
        let (Some(a), Some(d), Some(raw_path)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let path = numstat_target_path(raw_path);
        if !is_source_file(&path) || !in_scope(scope, &path) { continue; }
        rows.push((a.parse().unwrap_or(0), d.parse().unwrap_or(0), path));
    }
    Some(rows)
}
fn git_numstat_source(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> Option<(usize, usize)> {
    git_numstat_rows(folder, args, scope).map(|rs| rs.into_iter().fold((0, 0), |(sa, sd), (a, d, _)| (sa + a, sd + d)))
}
fn is_established_repo(folder: &str) -> bool {
    Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output().ok()
        .is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().unwrap_or(0) >= 3)
}
pub(super) fn is_over_budget(added: usize, deleted: usize, established: bool) -> bool {
    if added.saturating_sub(deleted) > 1500 { return true; }
    if established { added > 300 && added > deleted.saturating_mul(3) } else { added > 350 && added > deleted.saturating_mul(4) }
}
fn prod_totals(rows: &[(usize, usize, String)]) -> (usize, usize) {
    rows.iter().filter(|(_, _, p)| !is_test_source_file(p)).fold((0, 0), |(sa, sd), (a, d, _)| (sa + a, sd + d))
}
fn git_added_file_set(folder: &str, args: &[&str], scope: Option<&HashSet<String>>) -> HashSet<String> {
    Command::new("git").arg("-C").arg(folder).args(args).output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| crate::normalize_rel_path(l.trim().trim_matches('"'))).filter(|p| !p.is_empty() && is_source_file(p) && in_scope(scope, p)).collect()).unwrap_or_default()
}
fn oversized_growing_file(folder: &str, diff_args: &[&str], scope: Option<&HashSet<String>>) -> Option<(String, usize)> {
    let mut worst: Option<(String, usize)> = None;
    for (a, d, path) in git_numstat_rows(folder, diff_args, scope)? {
        if a <= d { continue; }
        if let Some(loc) = read_text_file(&Path::new(folder).join(&path)).map(|t| t.lines().count()).filter(|&n| n > 1500) {
            if worst.as_ref().is_none_or(|(_, n)| loc > *n) { worst = Some((path, loc)); }
        }
    }
    worst
}
fn monolith_growth_file(folder: &str, rows: &[(usize, usize, String)], incoming: &[(String, isize)]) -> Option<(String, usize, usize)> {
    let (mut worst, mut seen): (Option<(String, usize, usize)>, HashSet<String>) = (None, HashSet::new());
    for (a, d, path) in rows.iter().filter(|(_, _, p)| !is_test_source_file(p)) {
        let norm = crate::normalize_rel_path(path); seen.insert(norm.clone());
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
fn all_small_new_modules(folder: &str, rows: &[(usize, usize, String)], added_set: &HashSet<String>, untracked: &[(String, usize)], incoming_new: &[(String, usize)], total_net: usize, disk: bool) -> bool {
    if total_net > 1500 { return false; }
    let mut locs: Vec<(String, usize)> = Vec::new();
    for (a, d, path) in rows.iter().filter(|(a, _, p)| *a > 0 && !is_test_source_file(p)) {
        let norm = crate::normalize_rel_path(path);
        if *d > 0 || !added_set.contains(&norm) { return false; }
        let loc = if disk { read_text_file(&Path::new(folder).join(path)).map(|t| t.lines().count()).unwrap_or(*a) } else { *a };
        locs.push((norm, loc));
    }
    for (path, lines) in untracked.iter().chain(incoming_new.iter()).filter(|(p, _)| !is_test_source_file(p)) {
        let norm = crate::normalize_rel_path(path);
        if let Some(e) = locs.iter_mut().find(|(p, _)| *p == norm) { e.1 = e.1.max(*lines); } else { locs.push((norm, *lines)); }
    }
    locs.is_empty() || if locs.len() == 1 { locs[0].1 < 350 } else { locs.iter().all(|(_, n)| *n < 300) }
}
struct UntrackedScan { prod_lines: usize, prod_files: Vec<(String, usize)>, biggest_any: Option<(String, usize)>, biggest_prod: Option<(String, usize)>, sup: Option<(String, &'static str)> }
fn scan_untracked(folder: &str, scope: Option<&HashSet<String>>, check_sup: bool) -> UntrackedScan {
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
fn untracked_lines_in(folder: &str, scope: Option<&HashSet<String>>) -> usize { scan_untracked(folder, scope, false).prod_lines }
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
fn committed_slice_bloat(folder: &str, base_ref: &str, sc: Option<&HashSet<String>>, established: bool) -> Option<String> {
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
pub fn bloat_report_staged(folder: &str) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    if let Some((file, kind)) = diff_suppression_file(folder, &["--cached"], None) { return Some(format!("Anti-bloat guard: staged diff in `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    if let Some((file, loc)) = oversized_growing_file(folder, &["diff", "--cached", "--numstat"], None) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code before committing.")); }
    let Some(rows) = git_numstat_rows(folder, &["diff", "--cached", "--numstat"], None) else { return Some("Anti-bloat guard: cannot read the Git index. Check git status before committing.".into()); };
    if git_merge_in_progress(folder) { return None; }
    if let Some((file, prior, net)) = monolith_growth_file(folder, &rows, &[]) { return Some(format!("Anti-bloat guard: existing large file `{file}` ({prior} lines > 1,000) grew by +{net} net staged production lines (limit 80). Split along a natural module seam or delete dead code before committing.")); }
    let (added, deleted) = prod_totals(&rows);
    let added_set = git_added_file_set(folder, &["diff", "--cached", "--diff-filter=A", "--name-only"], None);
    if is_over_budget(added, deleted, is_established_repo(folder)) && !all_small_new_modules(folder, &rows, &added_set, &[], &[], added.saturating_sub(deleted), true) {
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests before committing."));
    }
    None
}
pub fn bloat_report_scoped(folder: &str, base_ref: &str, edits: &[(String, isize)], scoped: &[String]) -> Option<String> {
    let (nf, cf) = (crate::normalize_rel_path(folder), crate::normalize_rel_path(&crate::canonical_folder(folder)));
    let (mut growth, mut all_new_small) = (0isize, true);
    let (mut inc_prod, mut inc_new) = (Vec::<(String, isize)>::new(), Vec::<(String, usize)>::new());
    for (path, delta) in edits {
        if !is_source_file(path) || path.to_ascii_lowercase().contains("/.gemini/") { continue; }
        let p = Path::new(path);
        let full = if p.is_absolute() || folder.trim().is_empty() { p.to_path_buf() } else { Path::new(folder).join(p) };
        let existing_loc = read_text_file(&full).map(|t| t.lines().count());
        if *delta > 0 {
            if let Some(size) = existing_loc.map(|n| n + *delta as usize).filter(|&n| n > 1500) { return Some(format!("Anti-bloat guard: `{path}` would grow to {size} lines (limit 1,500). Split along a natural module seam or delete code first.")); }
            if existing_loc.is_none() && (*delta as usize) > 1500 { return Some(format!("Anti-bloat guard: new file `{path}` is {} lines (limit 1,500). Split along a natural module seam.", *delta)); }
        }
        if is_test_source_file(path) { continue; }
        growth += delta;
        let rel = if folder.trim().is_empty() { crate::normalize_rel_path(path) } else { norm_scope_rel(&nf, &cf, path) };
        if let Some(cur) = existing_loc {
            all_new_small = false;
            if cur > 1000 && *delta > 80 { return Some(format!("Anti-bloat guard: existing large file `{path}` ({cur} lines > 1,000) would grow by +{delta} net production lines (limit 80). Split along a natural module seam or delete dead code first.")); }
            if !rel.is_empty() { inc_prod.push((rel, *delta)); }
        } else if *delta > 0 {
            if (*delta as usize) >= 350 { all_new_small = false; }
            if !rel.is_empty() { inc_new.push((rel, *delta as usize)); }
        }
    }
    if !edits.is_empty() && growth <= 0 { return None; }
    if growth > 250 { return Some(format!("Blocked by Hive anti-bloat guard: adding {growth} net lines in one call (limit 250). Reuse existing code and remove replaced logic.")); }
    if folder.trim().is_empty() { return None; }
    let scope_set = if scoped.is_empty() { None } else {
        Some(scoped.iter().map(String::as_str).chain(edits.iter().map(|(p, _)| p.as_str())).map(|p| norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>())
    };
    let (sc, incoming_net) = (scope_set.as_ref(), growth.max(0) as usize);
    let head_rows = git_numstat_rows(folder, &["diff", "HEAD", "--numstat"], sc);
    let has_head = head_rows.is_some();
    let rows = head_rows.or_else(|| git_numstat_rows(folder, &["diff", "--cached", "--numstat"], sc)).unwrap_or_default();
    let (mut added, deleted) = prod_totals(&rows);
    let mut sup_hit = diff_suppression_file(folder, if has_head { &["HEAD"] } else { &["--cached"] }, sc);
    let UntrackedScan { prod_lines: u_lines, prod_files: u_prod, biggest_any, biggest_prod, sup: u_sup } = scan_untracked(folder, sc, sup_hit.is_none());
    sup_hit = sup_hit.or(u_sup);
    let br = base_ref.trim();
    if sup_hit.is_none() && !br.is_empty() && !br.starts_with('-') { sup_hit = diff_suppression_file(folder, &[br], sc); }
    added += u_lines + incoming_net;
    if let Some((file, kind)) = sup_hit { return Some(format!("Anti-bloat guard: `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    let diff_args: &[&str] = if has_head { &["diff", "HEAD", "--numstat"] } else { &["diff", "--cached", "--numstat"] };
    if let Some((file, loc)) = oversized_growing_file(folder, diff_args, sc) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code first.")); }
    if let Some((ref f, n)) = biggest_any { if n > 1500 { return Some(format!("Anti-bloat guard: new file `{f}` is {n} lines (limit 1,500). Split along a natural module seam.")); } }
    if git_merge_in_progress(folder) { return None; }
    if let Some((file, prior, net)) = monolith_growth_file(folder, &rows, &inc_prod) { return Some(format!("Anti-bloat guard: existing large file `{file}` ({prior} lines > 1,000) grew by +{net} net production lines (limit 80). Split along a natural module seam or delete dead code first.")); }
    let established = is_established_repo(folder);
    let added_set = git_added_file_set(folder, if has_head { &["diff", "HEAD", "--diff-filter=A", "--name-only"] } else { &["diff", "--cached", "--diff-filter=A", "--name-only"] }, sc);
    if is_over_budget(added, deleted, established) && !(all_new_small && all_small_new_modules(folder, &rows, &added_set, &u_prod, &inc_new, added.saturating_sub(deleted), true)) {
        let extra = biggest_prod.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted source lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
    }
    if incoming_net > 0 && !br.is_empty() && !br.starts_with('-') && br != "HEAD" {
        if let Some(br_rows) = git_numstat_rows(folder, &["diff", br, "--numstat"], sc) {
            let (b_add, b_del) = prod_totals(&br_rows);
            let tot_add = b_add + u_lines + incoming_net;
            let br_added = git_added_file_set(folder, &["diff", br, "--diff-filter=A", "--name-only"], sc);
            if is_over_budget(tot_add, b_del, established) && !(all_new_small && all_small_new_modules(folder, &br_rows, &br_added, &u_prod, &inc_new, tot_add.saturating_sub(b_del), true)) {
                return Some(format!("Anti-bloat guard: cumulative session delta since {br} is +{tot_add} / -{b_del} source lines (splitting commits does not reset the budget mid-turn). Delete/consolidate code before adding more."));
            }
        }
    }
    committed_slice_bloat(folder, br, sc, established)
}
pub fn bloat_report_from(folder: &str, base_ref: &str, edits: &[(String, isize)]) -> Option<String> { bloat_report_scoped(folder, base_ref, edits, &[]) }
pub fn bloat_report(folder: &str) -> Option<String> { bloat_report_from(folder, "", &[]) }

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RepoCheckpointHealth { pub dirty_files: usize, pub dirty_lines: usize, pub secs_since_last_commit: Option<u64>, pub commits_ahead: usize, pub secs_since_last_push: Option<u64> }
fn fmt_age_hours(secs: u64) -> String { if secs >= 48 * 3600 { format!("{}d", secs / 86_400) } else if secs >= 3600 { format!("{}h", secs / 3600) } else { format!("{}m", (secs / 60).max(1)) } }
pub fn inspect_repo_checkpoint_health(dir: &Path) -> Option<RepoCheckpointHealth> {
    if !dir.is_dir() { return None; }
    let d = dir.to_string_lossy();
    let go = |a: &[&str]| Command::new("git").args(["-C", &d]).args(a).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    if go(&["rev-parse", "--is-inside-work-tree"]).as_deref().map(str::trim) != Some("true") { return None; }
    let mut h = RepoCheckpointHealth { dirty_files: go(&["status", "--porcelain"]).map_or(0, |s| s.lines().filter(|l| !l.trim().is_empty()).count()), ..Default::default() };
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
        if h.dirty_files >= 8 || require_on_any_dirty { cr.push(format!("{} dirty file(s)", h.dirty_files)); }
        if h.dirty_lines >= 250 { cr.push(format!("{} uncommitted lines", h.dirty_lines)); }
        if let Some(age) = h.secs_since_last_commit.filter(|&s| s > 12 * 3600) { cr.push(format!("last commit {} ago", fmt_age_hours(age))); }
    }
    if h.commits_ahead >= 10 { pr.push(format!("{} commits ahead of upstream", h.commits_ahead)); }
    if h.commits_ahead > 0 { if let Some(age) = h.secs_since_last_push.filter(|&s| s > 4 * 3600) { pr.push(format!("unpushed for {}", fmt_age_hours(age))); } }
    if cr.is_empty() && pr.is_empty() { return None; }
    let via = remote_device.filter(|d| !d.trim().is_empty()).map(|d| format!(" via `{d}_shell`")).unwrap_or_default();
    let mut parts = Vec::new();
    if !cr.is_empty() { parts.push(format!("Checkpoint commit required in `{f}` ({}): run `git -C \"{f}\" status --short` then `git -C \"{f}\" add <verified-files> && git -C \"{f}\" commit -m \"<focused summary>\"`{via} (never stage secrets or build artifacts).", cr.join(", "))); }
    if !pr.is_empty() { parts.push(format!("Push reminder for `{f}` ({}): run a non-force `git -C \"{f}\" push`{via} (NEVER force-push).", pr.join(", "))); }
    Some((!cr.is_empty(), parts.join(" ")))
}
pub fn format_remote_checkpoint_fallback(folder: &str, device: &str, edited_count: usize) -> String {
    let (f, cnt) = (folder.trim(), if edited_count > 0 { format!("{edited_count} remote edit(s)") } else { "remote edits".into() });
    format!("Remote workspace checkpoint required in `{f}` ({cnt} via `{device}` with no subsequent commit): run `git -C \"{f}\" status --short && git -C \"{f}\" add <verified-files> && git -C \"{f}\" commit -m \"<focused summary>\"` via `{device}_shell` (never stage secrets/build artifacts; non-force `git -C \"{f}\" push` only when ready, NEVER force-push).")
}
pub fn is_remote_shell_mutating(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() || git_commit_target(t, "").is_some() { return false; }
    let low = t.to_ascii_lowercase();
    let stripped = low.replace("2>&1", "").replace("2>/dev/null", "").replace("2> /dev/null", "").replace(">/dev/null", "").replace("> /dev/null", "");
    if stripped.contains('>') || stripped.contains("<<") { return true; }
    for seg in low.split([';', '\n', '|']).flat_map(|s| s.split("&&")) {
        let mut toks = seg.split_whitespace().peekable();
        while toks.peek().is_some_and(|w| *w == "sudo" || *w == "env" || (w.contains('=') && !w.starts_with('-'))) { toks.next(); }
        let Some(b) = toks.next().map(|w| w.rsplit('/').next().unwrap_or(w)) else { continue };
        if matches!(b, "tee" | "cp" | "mv" | "rm" | "mkdir" | "touch" | "patch" | "apply_patch" | "install" | "chmod" | "ln" | "rsync") || (matches!(b, "sed" | "perl") && seg.contains(" -i")) { return true; }
        if b == "git" {
            let mut sub = "";
            while let Some(a) = toks.next() { if matches!(a, "-c" | "-C" | "--git-dir" | "--work-tree") { toks.next(); } else if !a.starts_with('-') { sub = a; break; } }
            if matches!(sub, "apply" | "merge" | "rebase" | "cherry-pick" | "am" | "revert" | "rm" | "mv" | "checkout" | "restore" | "reset" | "stash") { return true; }
        }
        if matches!(b, "python" | "python3" | "node" | "ruby") && ["write_text", "writefilesync", "open(", "fs.write"].iter().any(|k| seg.contains(k)) { return true; }
    }
    false
}
pub fn extract_remote_repo_folder(path_or_cmd: &str, fallback_folder: &str) -> Option<String> {
    let clean = |raw: &str| { let s = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`')).trim_end_matches('/'); (!s.is_empty() && s != "/" && s != "." && !s.starts_with("/tmp") && !s.starts_with("/var/tmp")).then(|| s.to_string()) };
    let (mut prev_cd, mut prev_c) = (false, false);
    for raw in path_or_cmd.trim().split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|')) {
        let tok = raw.trim_matches(|c| matches!(c, '"' | '\''));
        if tok.is_empty() { continue; }
        if prev_cd { prev_cd = false; if !tok.starts_with('-') { if let Some(d) = clean(tok) { return Some(d); } } continue; }
        if prev_c { prev_c = false; if let Some(d) = clean(tok) { return Some(d); } continue; }
        if tok == "cd" { prev_cd = true; } else if tok == "-C" { prev_c = true; } else if let Some(r) = tok.strip_prefix("-C").filter(|r| r.starts_with('/') || r.starts_with('~')) { if let Some(d) = clean(r) { return Some(d); } }
    }
    if let Some(fb) = clean(fallback_folder) { return Some(fb); }
    let p = path_or_cmd.trim().trim_matches(|c| matches!(c, '"' | '\''));
    if let Some(rest) = p.strip_prefix("/Users/") { let mut s = rest.split('/').filter(|x| !x.is_empty()); if let (Some(u), Some(r)) = (s.next(), s.next()) { return Some(format!("/Users/{u}/{r}")); } }
    p.strip_prefix("~/").and_then(|rest| rest.split('/').find(|x| !x.is_empty())).map(|r| format!("~/{r}"))
}
pub fn remote_repo_probe_command(folder: &str) -> String {
    let esc = folder.trim().replace('\'', "'\\''");
    format!("d='{esc}'; git -C \"$d\" rev-parse --is-inside-work-tree >/dev/null 2>&1 || {{ printf 'HIVE_NOT_GIT\\n'; exit 0; }}; df=$(git -C \"$d\" status --porcelain | wc -l | tr -d ' '); dl=$(git -C \"$d\" diff HEAD --numstat 2>/dev/null | awk '$1 ~ /^[0-9]+$/ {{s+=$1+$2}} END {{print s+0}}'); lc=$(git -C \"$d\" log -1 --format=%ct 2>/dev/null || echo 0); ah=$(git -C \"$d\" rev-list --count @{{u}}..HEAD 2>/dev/null || echo 0); pu=$(if [ \"${{ah:-0}}\" -gt 0 ]; then git -C \"$d\" rev-list --reverse --format=%ct @{{u}}..HEAD 2>/dev/null | awk '/^[0-9]+$/ {{print; exit}}'; else echo 0; fi); printf 'HIVE_GIT %s %s %s %s %s %s\\n' \"$df\" \"${{dl:-0}}\" \"${{lc:-0}}\" \"${{ah:-0}}\" \"${{pu:-0}}\" \"$(date +%s)\"")
}
pub fn parse_remote_repo_probe(output: &str) -> Option<RepoCheckpointHealth> {
    let cols: Vec<&str> = output.lines().find(|l| l.trim_start().starts_with("HIVE_GIT "))?.split_whitespace().collect();
    if cols.len() < 7 { return None; }
    let (df, dl, lc, ah, pu, now_s): (usize, usize, u64, usize, u64, u64) = (cols[1].parse().ok()?, cols[2].parse().ok()?, cols[3].parse().ok()?, cols[4].parse().ok()?, cols[5].parse().ok()?, cols[6].parse().ok()?);
    Some(RepoCheckpointHealth { dirty_files: df, dirty_lines: dl, secs_since_last_commit: (lc > 0).then(|| now_s.saturating_sub(lc)), commits_ahead: ah, secs_since_last_push: (ah > 0 && pu > 0).then(|| now_s.saturating_sub(pu)) })
}

#[cfg(test)]
mod scoped_tests {
    use super::*;
    fn mk_repo(tag: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        for (rel, body) in files { let p = dir.join(rel); if let Some(par) = p.parent() { std::fs::create_dir_all(par).unwrap(); } std::fs::write(p, body).unwrap(); }
        for a in [&["init", "-q"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["add", "."], &["commit", "-qm", "init"]] { assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success()); }
        let ds = dir.to_string_lossy().into_owned(); (dir, ds)
    }
    #[test] fn scoped_isolation_test_exclusion_and_source_filtering() {
        for t in ["src/a.test.ts", "src/a.spec.js", "src/a_test.rs", "src/a_tests.rs", "cloud/tests/e2e.rs", "cloud/server/hive/tests_gates.rs", "app/ChatTests.swift", "web/__tests__/nav.tsx", "cloud/rules/tests.rs"] { assert!(is_test_source_file(t), "{t}"); }
        for p in ["src/bloat.rs", "src/contest.rs", "src/latest.ts", "src/manifest.rs", "app/Chat.swift", "web/chat.js"] { assert!(!is_test_source_file(p), "{p}"); }
        for s in ["src/lib.rs", "app/Main.swift", "web/app.js", "web/m.mjs", "web/c.cjs", "web/i.html", "web/a.css", "s.sh", "m.go"] { assert!(is_source_file(s), "{s}"); }
        for d in ["addons/demo.hive-addon.json", "README.md", "n.txt", "c.xml", "c.yaml", "c.yml", "Cargo.toml", "Cargo.lock", "i.svg", "b.min.js"] { assert!(!is_source_file(d), "{d}"); }
        let (dir, ds) = mk_repo("scoped-iso", &[("src/mine.rs", "pub fn a() {}\n"), ("src/sib1.rs", "pub fn s1() {}\n"), ("src/sib2.rs", "pub fn s2() {}\n"), ("src/sib3.rs", "pub fn s3() {}\n")]);
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        for i in 1..=2 { std::fs::write(dir.join(format!("src/seed{i}.rs")), "pub fn s() {}\n").unwrap(); git(&["add", "."]); git(&["commit", "-qm", &format!("s{i}")]); }
        for s in ["src/sib1.rs", "src/sib2.rs", "src/sib3.rs"] { std::fs::write(dir.join(s), format!("{}\n{}", concat!("#[allow(", "dead_", "code)]"), "pub fn x() {}\n".repeat(500))).unwrap(); }
        std::fs::write(dir.join("src/huge_sib.rs"), "pub fn u() {}\n".repeat(1600)).unwrap();
        assert!(bloat_report(&ds).is_some());
        let mine_abs = dir.join("src/mine.rs").to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.join("tests")).unwrap(); std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("src/mine.rs"), "pub fn a() {}\n".repeat(120)).unwrap();
        std::fs::write(dir.join("tests/regression.rs"), "fn r() {}\n".repeat(450)).unwrap();
        std::fs::write(dir.join("app/ChatTests.swift"), "func testA() {}\n".repeat(400)).unwrap();
        let sc = vec![mine_abs.clone(), "tests/regression.rs".into(), "app/ChatTests.swift".into()];
        assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs.clone(), 10)], &sc).is_none() && bloat_report_scoped(&ds, "HEAD", &[("tests/regression.rs".into(), 320)], &sc).is_none());
        assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs, 260)], &sc).is_some() && bloat_report_scoped(&ds, "HEAD", &[("tests/regression.rs".into(), 1200)], &sc).unwrap().contains("1,500"));
        std::fs::write(dir.join("tests/regression.rs"), format!("{}\nfn r() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &sc).unwrap().contains("dead-code suppression"));
        std::fs::write(dir.join("tests/regression.rs"), "fn r() {}\n".repeat(1510)).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &sc).unwrap().contains("1,500"));
        std::fs::write(dir.join("GUIDE.md"), "doc\n".repeat(500)).unwrap();
        assert_eq!(untracked_lines_in(&ds, Some(&["GUIDE.md".into()].into_iter().collect())), 0);
        assert_eq!((git_commit_target("git commit -m \"feat: -a\"", "/r"), git_commit_target("git commit -ma", "/r"), git_commit_target("git commit -am x", "/r"), git_commit_target("git -C /o commit --all", "/r"), git_commit_target("echo 'git commit -a'", "/r")), (Some(("/r".into(), false)), Some(("/r".into(), false)), Some(("/r".into(), true)), Some(("/o".into(), true)), None));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn clean_commits_reset_modular_files_allowed_monolith_and_merge_guards_enforced() {
        let mono = (0..1050).map(|i| format!("pub fn m{i}() -> i32 {{ {i} }}\n")).collect::<String>();
        let (dir, ds) = mk_repo("mono-merge", &[("src/monolith.rs", &mono), ("src/base.rs", "pub fn a() {}\n")]);
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        for i in 1..=2 { std::fs::write(dir.join(format!("src/c{i}.rs")), format!("pub fn c{i}() {{}}\n")).unwrap(); git(&["add", "."]); git(&["commit", "-qm", &format!("c{i}")]); }
        let main_br = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "--abbrev-ref", "HEAD"]).output().unwrap().stdout).trim().to_string();
        let base_sha = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
        for f in ["src/mod_a.rs", "src/mod_b.rs", "src/mod_c.rs"] { std::fs::write(dir.join(f), "pub fn f() {}\n".repeat(220)).unwrap(); git(&["add", f]); assert!(bloat_report_staged(&ds).is_none()); git(&["commit", "-qm", f]); }
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none());
        for f in ["src/part1.rs", "src/part2.rs"] { std::fs::write(dir.join(f), "pub fn p() {}\n".repeat(210)).unwrap(); }
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none());
        git(&["add", "src/part1.rs", "src/part2.rs"]); assert!(bloat_report_staged(&ds).is_none());
        git(&["reset", "-q", "HEAD", "src/part1.rs", "src/part2.rs"]); let _ = std::fs::remove_file(dir.join("src/part1.rs")); let _ = std::fs::remove_file(dir.join("src/part2.rs"));
        assert!(bloat_report_scoped(&ds, "HEAD", &[("src/monolith.rs".into(), 85)], &[]).unwrap().contains("1,000"));
        std::fs::write(dir.join("src/monolith.rs"), format!("{mono}{}", (0..90).map(|i| format!("pub fn e{i}() -> i32 {{ {i} }}\n")).collect::<String>())).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &[]).unwrap().contains("1,000"));
        git(&["add", "src/monolith.rs"]); assert!(bloat_report_staged(&ds).unwrap().contains("1,000"));
        git(&["reset", "-q", "HEAD", "src/monolith.rs"]); git(&["checkout", "HEAD", "--", "src/monolith.rs"]);
        std::fs::write(dir.join("src/normal.rs"), "pub fn n() {}\n".repeat(360)).unwrap(); git(&["add", "src/normal.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("staged source lines"));
        git(&["reset", "-q", "HEAD", "src/normal.rs"]); let _ = std::fs::remove_file(dir.join("src/normal.rs"));
        git(&["checkout", "-qb", "upstream-pr"]); std::fs::write(dir.join("src/up.rs"), "pub fn u() {}\n".repeat(380)).unwrap(); git(&["add", "src/up.rs"]); git(&["commit", "-qm", "up"]);
        git(&["checkout", "-q", &main_br]); std::fs::write(dir.join("src/local.rs"), "pub fn l() {}\n").unwrap(); git(&["add", "src/local.rs"]); git(&["commit", "-qm", "loc"]);
        git(&["merge", "--no-commit", "--no-ff", "upstream-pr"]);
        assert!(git_merge_in_progress(&ds) && bloat_report_staged(&ds).is_none() && bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none() && bloat_report_scoped(&ds, &base_sha, &[("src/local.rs".into(), 260)], &[]).unwrap().contains("250"));
        std::fs::write(dir.join("src/local.rs"), format!("{}\npub fn l() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap(); git(&["add", "src/local.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("dead-code suppression") && bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("dead-code suppression"));
        git(&["checkout", "HEAD", "--", "src/local.rs"]); std::fs::write(dir.join("src/local.rs"), "pub fn l() {}\n".repeat(1510)).unwrap(); git(&["add", "src/local.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("1,500") && bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("1,500"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn repo_checkpoint_health_and_remote_probe_format_exact_commands() {
        let (dir, ds) = mk_repo("ckpt-health", &[("src/a.rs", "pub fn a() {}\n")]);
        let h0 = inspect_repo_checkpoint_health(&dir).unwrap();
        assert!(h0.dirty_files == 0 && format_repo_checkpoint_notice(&ds, &h0, None, false).is_none());
        std::fs::write(dir.join("src/a.rs"), "pub fn a() {}\n".repeat(260)).unwrap();
        let h1 = inspect_repo_checkpoint_health(&dir).unwrap();
        let (nc, msg) = format_repo_checkpoint_notice(&ds, &h1, None, false).unwrap();
        assert!(nc && h1.dirty_lines >= 250 && msg.contains(&format!("git -C \"{ds}\"")) && msg.contains("uncommitted lines"));
        let stale = RepoCheckpointHealth { dirty_files: 2, dirty_lines: 20, secs_since_last_commit: Some(15 * 3600), commits_ahead: 12, secs_since_last_push: Some(5 * 3600) };
        let (nc2, m2) = format_repo_checkpoint_notice("/Users/you/demo-app", &stale, Some("mac"), false).unwrap();
        assert!(nc2 && m2.contains("15h") && m2.contains("mac_shell") && m2.contains("12 commits ahead") && m2.contains("NEVER force-push"));
        let pr = parse_remote_repo_probe("HIVE_GIT 9 310 1000 11 2000 60000\n").unwrap();
        assert_eq!((pr.dirty_files, pr.dirty_lines, pr.commits_ahead, pr.secs_since_last_commit, pr.secs_since_last_push), (9, 310, 11, Some(59000), Some(58000)));
        assert!(!is_remote_shell_mutating("git -C /Users/you/demo-app status && cargo test") && !is_remote_shell_mutating("git -C /Users/you/demo-app commit -m 'ok'") && is_remote_shell_mutating("cd /Users/you/demo-app && sed -i '' 's/a/b/' src/app.rs"));
        assert_eq!((extract_remote_repo_folder("git -C /Users/you/demo-app status", ""), extract_remote_repo_folder("/Users/you/demo-app/src/lib.rs", "")), (Some("/Users/you/demo-app".into()), Some("/Users/you/demo-app".into())));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
