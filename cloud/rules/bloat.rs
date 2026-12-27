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
    if established { added > 250 && added > deleted.saturating_mul(3) } else { added > 350 && added > deleted.saturating_mul(4) }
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
struct UntrackedScan { lines: usize, biggest: Option<(String, usize)>, sup: Option<(String, &'static str)> }
fn scan_untracked(folder: &str, scope: Option<&HashSet<String>>, check_sup: bool) -> UntrackedScan {
    let mut out = UntrackedScan { lines: 0, biggest: None, sup: None };
    let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() else { return out; };
    for rel in String::from_utf8_lossy(&o.stdout).lines() {
        if !is_source_file(rel) || !in_scope(scope, rel) { continue; }
        let file = Path::new(folder).join(rel);
        let Some(txt) = read_text_file(&file) else {
            if file.is_file() && !file.is_symlink() && file.metadata().is_ok_and(|m| m.len() > 512 * 1024) {
                out.lines += git_numstat_source(folder, &["diff", "--no-index", "--numstat", "--", "/dev/null", rel], None).unwrap_or_default().0;
            }
            continue;
        };
        let lines = txt.lines().count();
        out.lines += lines;
        if out.biggest.as_ref().is_none_or(|(_, n)| lines > *n) { out.biggest = Some((rel.into(), lines)); }
        if check_sup && out.sup.is_none() { if let Some(kind) = txt.lines().find_map(|l| suppression_hack_kind(rel, l)) { out.sup = Some((rel.into(), kind)); } }
    }
    out
}
fn untracked_lines_in(folder: &str, scope: Option<&HashSet<String>>) -> usize { scan_untracked(folder, scope, false).lines }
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
pub fn bloat_report_staged(folder: &str) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    if let Some((file, kind)) = diff_suppression_file(folder, &["--cached"], None) { return Some(format!("Anti-bloat guard: staged diff in `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    if let Some((file, loc)) = oversized_growing_file(folder, &["diff", "--cached", "--numstat"], None) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code before committing.")); }
    let Some((added, deleted)) = git_numstat_source(folder, &["diff", "--cached", "--numstat"], None) else { return Some("Anti-bloat guard: cannot read the Git index. Check git status before committing.".into()); };
    if !git_merge_in_progress(folder) && is_over_budget(added, deleted, is_established_repo(folder)) { return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests before committing.")); }
    None
}
pub fn bloat_report_scoped(folder: &str, base_ref: &str, edits: &[(String, isize)], scoped: &[String]) -> Option<String> {
    let mut growth = 0;
    for (path, delta) in edits {
        if !is_source_file(path) || path.to_ascii_lowercase().contains("/.gemini/") { continue; }
        growth += delta;
        if *delta > 0 {
            let p = Path::new(path);
            let full = if p.is_absolute() || folder.trim().is_empty() { p.to_path_buf() } else { Path::new(folder).join(p) };
            if let Some(size) = read_text_file(&full).map(|t| t.lines().count() + *delta as usize).filter(|&n| n > 1500) {
                return Some(format!("Anti-bloat guard: `{path}` would grow to {size} lines (limit 1,500). Split along a natural module seam or delete code first."));
            }
        }
    }
    if !edits.is_empty() && growth <= 0 { return None; }
    if growth > 250 { return Some(format!("Blocked by Hive anti-bloat guard: adding {growth} net lines in one call (limit 250). Reuse existing code and remove replaced logic.")); }
    if folder.trim().is_empty() { return None; }
    let scope_set = if scoped.is_empty() { None } else {
        let (nf, cf) = (crate::normalize_rel_path(folder), crate::normalize_rel_path(&crate::canonical_folder(folder)));
        Some(scoped.iter().map(String::as_str).chain(edits.iter().map(|(p, _)| p.as_str())).map(|p| norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>())
    };
    let sc = scope_set.as_ref();
    let incoming_net = growth as usize;
    let has_head = git_numstat_source(folder, &["diff", "HEAD", "--numstat"], sc);
    let (mut added, deleted) = has_head.or_else(|| git_numstat_source(folder, &["diff", "--cached", "--numstat"], sc)).unwrap_or((0, 0));
    let mut sup_hit = diff_suppression_file(folder, if has_head.is_some() { &["HEAD"] } else { &["--cached"] }, sc);
    let UntrackedScan { lines: untracked_lines, biggest, sup: u_sup } = scan_untracked(folder, sc, sup_hit.is_none());
    sup_hit = sup_hit.or(u_sup);
    let br = base_ref.trim();
    if sup_hit.is_none() && !br.is_empty() && !br.starts_with('-') { sup_hit = diff_suppression_file(folder, &[br], sc); }
    added += untracked_lines + incoming_net;
    if let Some((file, kind)) = sup_hit { return Some(format!("Anti-bloat guard: `{file}` introduces a {kind}. Fix or delete unused items instead of suppressing warnings.")); }
    let diff_args: &[&str] = if has_head.is_some() { &["diff", "HEAD", "--numstat"] } else { &["diff", "--cached", "--numstat"] };
    if let Some((file, loc)) = oversized_growing_file(folder, diff_args, sc) { return Some(format!("Anti-bloat guard: `{file}` grew to {loc} lines (limit 1,500). Split along a natural module seam or delete dead code first.")); }
    if let Some((ref f, n)) = biggest { if n > 1500 { return Some(format!("Anti-bloat guard: new file `{f}` is {n} lines (limit 1,500). Split along a natural module seam.")); } }
    if git_merge_in_progress(folder) { return None; }
    let established = is_established_repo(folder);
    let mut whole_untracked_cache: Option<usize> = None;
    let mut whole_over = |args: &[&str]| -> bool {
        if sc.is_none() { return true; }
        let wu = *whole_untracked_cache.get_or_insert_with(|| untracked_lines_in(folder, None));
        let (wa, wd) = git_numstat_source(folder, args, None).unwrap_or((0, 0));
        is_over_budget(wa + wu + incoming_net, wd, established)
    };
    if is_over_budget(added, deleted, established) && whole_over(diff_args) {
        let extra = biggest.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
        return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted source lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
    }
    if !br.is_empty() && !br.starts_with('-') {
        let br_args = ["diff", br, "--numstat"];
        if let Some((b_add, b_del)) = git_numstat_source(folder, &br_args, sc) {
            let tot_add = b_add + untracked_lines + incoming_net;
            if is_over_budget(tot_add, b_del, established) && whole_over(&br_args) {
                return Some(format!("Anti-bloat guard: cumulative session delta since {br} is +{tot_add} / -{b_del} source lines (splitting commits does not reset the budget). Delete/consolidate code before adding more."));
            }
        }
    }
    None
}
pub fn bloat_report_from(folder: &str, base_ref: &str, edits: &[(String, isize)]) -> Option<String> { bloat_report_scoped(folder, base_ref, edits, &[]) }
pub fn bloat_report(folder: &str) -> Option<String> { bloat_report_from(folder, "", &[]) }

#[cfg(test)]
mod scoped_tests {
    use super::*;
    fn mk_repo(tag: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        for (rel, body) in files { let p = dir.join(rel); if let Some(par) = p.parent() { std::fs::create_dir_all(par).unwrap(); } std::fs::write(p, body).unwrap(); }
        for a in [&["init", "-q"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["add", "."], &["commit", "-qm", "init"]] { assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success()); }
        let ds = dir.to_string_lossy().into_owned();
        (dir, ds)
    }
    #[test] fn scoped_bloat_ignores_unrelated_dirty_files_but_catches_session_bloat() {
        let (dir, ds) = mk_repo("scoped-bloat", &[("src/mine.rs", "pub fn a() {}\n"), ("src/other.rs", "pub fn b() {}\n")]);
        std::fs::write(dir.join("src/other.rs"), format!("{}\n{}", concat!("#[allow(", "dead_", "code)]"), "pub fn x() {}\n".repeat(400))).unwrap();
        std::fs::write(dir.join("src/huge_untracked.rs"), "pub fn u() {}\n".repeat(1600)).unwrap();
        assert!(bloat_report(&ds).is_some());
        let mine_abs = dir.join("src/mine.rs").to_string_lossy().into_owned();
        assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs.clone(), 10)], &["./src/mine.rs".into()]).is_none());
        std::fs::write(dir.join("src/mine.rs"), "pub fn a() {}\npub fn a2() {}\n").unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], std::slice::from_ref(&mine_abs)).is_none());
        assert!(bloat_report_scoped(&ds, "HEAD", &[(mine_abs, 260)], &["src/mine.rs".into()]).is_some());
        std::fs::write(dir.join("src/mine.rs"), "pub fn a() {}\n".repeat(400)).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &["src/mine.rs".into()]).is_some());
        std::fs::write(dir.join("src/mine.rs"), format!("{}\npub fn a() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &["src/mine.rs".into()]).unwrap().contains("dead-code suppression"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn subagent_deletions_outside_scope_rescue_budget_while_dirty_bloat_ignored() {
        let big = "pub fn old() {}\n".repeat(1200);
        let (dir, ds) = mk_repo("subagent-bloat", &[("src/mine.rs", "pub fn a() {}\n"), ("src/legacy_subagent.rs", &big), ("src/unrelated.rs", "pub fn u() {}\n")]);
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        let base_sha = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
        std::fs::write(dir.join("src/mine.rs"), "pub fn a() {}\n".repeat(400)).unwrap();
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &["src/mine.rs".into()]).is_some());
        std::fs::remove_file(dir.join("src/legacy_subagent.rs")).unwrap();
        assert!(bloat_report_scoped(&ds, "HEAD", &[], &["src/mine.rs".into()]).is_none() && bloat_report_scoped(&ds, &base_sha, &[], &["src/mine.rs".into()]).is_none());
        git(&["add", "-A"]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "subagent-and-parent"]);
        std::fs::write(dir.join("src/unrelated.rs"), "pub fn u() {}\n".repeat(1600)).unwrap();
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &["src/mine.rs".into()]).is_none() && bloat_report_scoped(&ds, "HEAD", &[], &["src/mine.rs".into()]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn non_source_files_do_not_inflate_bloat_counts_while_source_files_do() {
        for s in ["src/lib.rs", "app/Main.swift", "web/app.js", "web/m.mjs", "web/c.cjs", "web/i.html", "web/a.css", "s.sh", "m.go"] { assert!(is_source_file(s), "{s}"); }
        for d in ["addons/demo.hive-addon.json", "README.md", "n.txt", "c.xml", "c.yaml", "c.yml", "Cargo.toml", "Cargo.lock", "i.svg", "b.min.js"] { assert!(!is_source_file(d), "{d}"); }
        let (dir, ds) = mk_repo("source-filter", &[("src/lib.rs", "pub fn init() {}\n")]);
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        std::fs::create_dir_all(dir.join("addons")).unwrap();
        std::fs::write(dir.join("addons/demo.hive-addon.json"), "{\n\"k\": \"v\",\n".repeat(450) + "}\n").unwrap();
        std::fs::write(dir.join("GUIDE.md"), "doc line\n".repeat(500)).unwrap();
        std::fs::write(dir.join("schema.yaml"), "k: v\n".repeat(400)).unwrap();
        std::fs::write(dir.join("icon.svg"), "<svg/>\n".repeat(400)).unwrap();
        assert!(untracked_lines_in(&ds, None) == 0 && bloat_report(&ds).is_none() && bloat_report_scoped(&ds, "HEAD", &[("addons/demo.hive-addon.json".into(), 900)], &[]).is_none());
        git(&["add", "addons/demo.hive-addon.json", "GUIDE.md", "schema.yaml", "icon.svg"]);
        assert!(git_numstat_source(&ds, &["diff", "--cached", "--numstat"], None) == Some((0, 0)) && bloat_report_staged(&ds).is_none());
        for rel in ["src/extra.rs", "src/View.swift", "src/ui.js"] {
            std::fs::write(dir.join(rel), "let x = 1;\n".repeat(400)).unwrap();
            assert!(untracked_lines_in(&ds, None) >= 400 && bloat_report(&ds).is_some());
            git(&["add", rel]); assert!(bloat_report_staged(&ds).is_some());
            git(&["reset", "-q", "--", rel]); std::fs::remove_file(dir.join(rel)).unwrap();
        }
        assert_eq!((git_commit_target("git commit -m \"feat: -a\"", "/r"), git_commit_target("git commit -ma", "/r"), git_commit_target("git commit -m ok -- -a", "/r")), (Some(("/r".into(), false)), Some(("/r".into(), false)), Some(("/r".into(), false))));
        assert_eq!((git_commit_target("git commit -a -m x", "/r"), git_commit_target("git commit -am x", "/r"), git_commit_target("git -C /o commit --all", "/r"), git_commit_target("echo 'git commit -a'", "/r")), (Some(("/r".into(), true)), Some(("/r".into(), true)), Some(("/o".into(), true)), None));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn merge_in_progress_exempts_line_budget_but_enforces_size_and_suppressions() {
        let (dir, ds) = mk_repo("merge-bloat", &[("src/base.rs", "pub fn a() {}\n")]);
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        let commit = |msg: &str| git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", msg]);
        assert!(!git_merge_in_progress("") && !git_merge_in_progress(&ds));
        for i in 1..=2 {
            std::fs::write(dir.join(format!("src/c{i}.rs")), format!("pub fn c{i}() {{}}\n")).unwrap();
            git(&["add", "."]); commit(&format!("c{i}"));
        }
        let main_branch = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "--abbrev-ref", "HEAD"]).output().unwrap().stdout).trim().to_string();
        let base_sha = String::from_utf8_lossy(&Command::new("git").args(["-C", &ds, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
        // Normal (non-merge) commits in an established repo still block > 250 net staged lines.
        std::fs::write(dir.join("src/normal.rs"), "pub fn n() {}\n".repeat(260)).unwrap();
        git(&["add", "src/normal.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("staged source lines"));
        git(&["reset", "-q", "HEAD", "src/normal.rs"]); std::fs::remove_file(dir.join("src/normal.rs")).unwrap();
        // Create an upstream branch with > 300 lines and diverge main so merging creates an active MERGE_HEAD.
        git(&["checkout", "-qb", "upstream-pr"]);
        std::fs::write(dir.join("src/upstream.rs"), "pub fn up() {}\n".repeat(380)).unwrap();
        git(&["add", "src/upstream.rs"]); commit("upstream pr");
        git(&["checkout", "-q", &main_branch]);
        std::fs::write(dir.join("src/local.rs"), "pub fn loc() {}\n").unwrap();
        git(&["add", "src/local.rs"]); commit("local commit");
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "merge", "--no-commit", "--no-ff", "upstream-pr"]);
        assert!(git_merge_in_progress(&ds));
        // Active merge with > 300 staged lines passes both bloat_report_staged and bloat_report_scoped.
        assert!(bloat_report_staged(&ds).is_none());
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).is_none());
        assert!(bloat_report_scoped(&ds, &base_sha, &[("src/local.rs".into(), 10)], &["src/local.rs".into()]).is_none());
        assert!(bloat_report_scoped(&ds, &base_sha, &[("src/local.rs".into(), 260)], &[]).unwrap().contains("250"));
        // Active merge still blocks dead-code suppressions.
        std::fs::write(dir.join("src/local.rs"), format!("{}\npub fn loc() {{}}\n", concat!("#[allow(", "dead_", "code)]"))).unwrap();
        git(&["add", "src/local.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("dead-code suppression"));
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("dead-code suppression"));
        git(&["checkout", "HEAD", "--", "src/local.rs"]);
        // Active merge still blocks files growing over 1,500 LOC.
        std::fs::write(dir.join("src/local.rs"), "pub fn loc() {}\n".repeat(1510)).unwrap();
        git(&["add", "src/local.rs"]);
        assert!(bloat_report_staged(&ds).unwrap().contains("1,500"));
        assert!(bloat_report_scoped(&ds, &base_sha, &[], &[]).unwrap().contains("1,500"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
