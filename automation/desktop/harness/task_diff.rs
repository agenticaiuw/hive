//! Auto-capture exact unified git diffs per task on `end_tasks(done=true)`.
use super::canonical_folder;
use hive_protocol::diff_budget::{
    assemble_budgeted_diff, extract_file_hints, split_diff_sections, wildcard_match,
    LOCKFILES, MAX_UNHINTED_COMMIT_FILES,
};
#[cfg(test)]
use hive_protocol::diff_budget::MAX_DIFF_BYTES;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

const MAX_UNTRACKED_FILE_BYTES: u64 = 1_048_576;
const FALLBACK_SMALL_DIFF_BYTES: usize = 12_000;
const FALLBACK_MAX_DIRTY_FILES: usize = 3;

fn git_out(dir: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn untracked_file_diff(top: &str, rel: &str) -> Option<String> {
    let rel_clean = rel.replace('\\', "/").trim_start_matches("./").trim_start_matches('/').to_string();
    let full = Path::new(top).join(&rel_clean);
    let meta = (!rel_clean.is_empty()).then(|| std::fs::metadata(&full).ok()).flatten()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_UNTRACKED_FILE_BYTES { return None; }
    let mut buf = [0u8; 8192];
    let n = std::io::Read::read(&mut std::fs::File::open(&full).ok()?, &mut buf).unwrap_or(0);
    if n == 0 || buf[..n].contains(&0) { return None; }
    let out = Command::new("git").arg("-C").arg(top).args(["-c", "core.quotepath=false", "diff", "--no-index", "--unified=3", "--", "/dev/null", &rel_clean]).output().ok()?;
    if !matches!(out.status.code(), Some(0 | 1)) || out.stdout.is_empty() { return None; }
    let raw = String::from_utf8_lossy(&out.stdout);
    if raw.trim().is_empty() || (raw.contains("Binary files ") && !raw.contains("\n@@ ")) { return None; }
    let (mut lines, mut saw_git, mut saw_plus) = (Vec::new(), false, false);
    for l in raw.lines() {
        if !saw_git && l.starts_with("diff --git ") { lines.push(format!("diff --git a/{rel_clean} b/{rel_clean}")); saw_git = true; }
        else if l.starts_with("--- ") { lines.push("--- /dev/null".into()); }
        else if !saw_plus && l.starts_with("+++ ") { lines.push(format!("+++ b/{rel_clean}")); saw_plus = true; }
        else { lines.push(l.to_string()); }
    }
    if !saw_git { lines.insert(0, format!("diff --git a/{rel_clean} b/{rel_clean}")); }
    let mut joined = lines.join("\n");
    if !joined.ends_with('\n') { joined.push('\n'); }
    Some(joined)
}

fn is_excluded_lock(path: &str, outcome: &str) -> bool {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    LOCKFILES.iter().any(|l| base.eq_ignore_ascii_case(l)) && !outcome.contains(base)
}

fn extract_commit_shas(outcome: &str) -> Vec<String> {
    let (bs, mut out, mut i) = (outcome.as_bytes(), Vec::new(), 0);
    let hex = |b: u8| b.is_ascii_digit() || matches!(b, b'a'..=b'f');
    while i < bs.len() {
        if hex(bs[i]) && (i == 0 || (!bs[i - 1].is_ascii_alphanumeric() && bs[i - 1] != b'#')) {
            let mut e = i; while e < bs.len() && hex(bs[e]) { e += 1; }
            if (e == bs.len() || !bs[e].is_ascii_alphanumeric()) && (7..=40).contains(&(e - i)) {
                let s = &outcome[i..e];
                if s.bytes().any(|b| matches!(b, b'a'..=b'f')) && !out.iter().any(|x| x == s) { out.push(s.to_string()); }
            }
            i = e;
        } else { i += 1; }
    }
    out
}

/// Resolves outcome file hints against candidate repo-relative paths:
/// - Wildcard hints (containing `*`, e.g. `CalmRail*.swift`, `product-design/web/*`) match all matching candidates.
/// - Exact repo-relative paths and explicit path suffixes (containing `/`) match directly.
/// - Bare basenames (no `/`, e.g. `Composer.swift`) match ONLY when unique among candidates,
///   avoiding misattribution when multiple dirty files share a common name like `mod.rs`.
fn resolve_mentioned_files(candidates: &[String], hints: &[String], top: &str, folder: &str) -> Vec<String> {
    if candidates.is_empty() || hints.is_empty() { return Vec::new(); }
    let mut matched = HashSet::new();
    for raw_hint in hints {
        let h = normalize_repo_rel(raw_hint, top, folder);
        if h.is_empty() { continue; }
        if h.contains('*') {
            let suffix_pat = format!("*/{h}");
            for c in candidates {
                let rel = c.replace('\\', "/");
                let hit = if h.contains('/') {
                    wildcard_match(&h, &rel) || wildcard_match(&suffix_pat, &rel)
                } else {
                    let base = rel.rsplit('/').next().unwrap_or(rel.as_str());
                    wildcard_match(&h, base)
                };
                if hit { matched.insert(rel); }
            }
        } else if h.contains('/') {
            let suffix = format!("/{h}");
            for c in candidates {
                let rel = c.replace('\\', "/");
                if rel == h || rel.ends_with(&suffix) || h.ends_with(&format!("/{rel}")) {
                    matched.insert(rel);
                }
            }
        } else {
            let mut hits = candidates.iter().filter_map(|c| {
                let rel = c.replace('\\', "/");
                let base = rel.rsplit('/').next().unwrap_or(rel.as_str());
                (rel == h || base == h).then_some(rel)
            });
            if let Some(first) = hits.next() {
                if hits.next().is_none() { matched.insert(first); }
            }
        }
    }
    candidates.iter().map(|c| c.replace('\\', "/")).filter(|rel| matched.contains(rel)).collect()
}

fn normalize_repo_rel(raw: &str, top: &str, folder: &str) -> String {
    let fwd = |p: &str| p.trim().replace('\\', "/").trim_end_matches('/').to_string();
    let (top_f, fold_f, raw_f, can_f) = (fwd(top), fwd(folder), fwd(raw), fwd(&canonical_folder(raw)));
    for cand in [&can_f, &raw_f] {
        for base in [&top_f, &fold_f] {
            if !base.is_empty() {
                if let Some(r) = cand.strip_prefix(base.as_str()).or_else(|| (cfg!(windows) || base.contains(':')).then(|| cand.to_ascii_lowercase().starts_with(&base.to_ascii_lowercase()).then(|| &cand[base.len()..])).flatten()) {
                    let t = r.trim_start_matches('/'); if !t.is_empty() { return t.to_string(); }
                }
            }
        }
    }
    raw_f.trim_start_matches("./").trim_start_matches('/').to_string()
}

/// Captures exact unified git diffs for a finished task:
/// 1. Cited commit SHAs (scoped to mentioned files when present; when a cited tip SHA has zero overlap
///    with mentioned/subagent files, searches recent commits `git log -n 25` instead of stamping an unrelated commit).
/// 2. Uncommitted dirty files explicitly mentioned in `outcome` (exact repo-relative path or unique basename),
///    strictly excluding unrelated parent/sibling `touched_files`.
/// 3. Fallback to `touched_files` intersected with `git diff --name-only HEAD` when `outcome` mentions zero dirty files
///    (and when `hints` is empty or `touched_files` belongs to a task-bound subagent).
/// 4. Small single-task fallback to all dirty files ONLY when `hints` & `touched_files` are both empty and the dirty set is small; otherwise omit rather than misattributing.
#[cfg(test)]
pub fn capture_task_diff(folder: &str, task_id: i64, outcome: &str, touched_files: &[String]) -> String {
    capture_task_diff_scoped(folder, task_id, outcome, touched_files, false)
}

fn append_commit_diff_sections(top: &str, sha: &str, files: &[String], sections: &mut Vec<String>) {
    if files.is_empty() { return; }
    let mut args = vec!["-c", "core.quotepath=false", "show", "--format=", "--unified=3", sha, "--"];
    args.extend(files.iter().map(String::as_str));
    if let Some(d) = git_out(top, &args).filter(|d| !d.trim().is_empty()) {
        sections.extend(split_diff_sections(&d));
    }
}

pub fn capture_task_diff_scoped(folder: &str, _task_id: i64, outcome: &str, touched_files: &[String], touched_from_subagent: bool) -> String {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() { return String::new(); }
    let Some(top_raw) = git_out(folder, &["rev-parse", "--show-toplevel"]) else { return String::new() };
    let top = canonical_folder(top_raw.trim());
    if top.is_empty() { return String::new(); }
    let (hints, mut verified, mut seen_full, mut sections) = (extract_file_hints(outcome), Vec::new(), HashSet::new(), Vec::new());
    for cand in extract_commit_shas(outcome) {
        if let Some(full) = git_out(&top, &["rev-parse", "--verify", &format!("{cand}^{{commit}}")]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if seen_full.insert(full.clone()) { verified.push(full); }
            if verified.len() >= 3 { break; }
        }
    }
    let mut seen_hist_files = HashSet::new();
    for sha in &verified {
        let Some(names) = git_out(&top, &["-c", "core.quotepath=false", "diff-tree", "--root", "--no-commit-id", "--name-only", "-r", sha]) else { continue };
        let non_lock: Vec<String> = names.lines().map(str::trim).filter(|f| !f.is_empty() && !is_excluded_lock(f, outcome)).map(|f| f.replace('\\', "/")).collect();
        if non_lock.is_empty() { continue; }
        let matched = resolve_mentioned_files(&non_lock, &hints, &top, folder);
        let sub_matched = if matched.is_empty() && hints.is_empty() && touched_from_subagent && !touched_files.is_empty() {
            resolve_mentioned_files(&non_lock, touched_files, &top, folder)
        } else { Vec::new() };
        if !matched.is_empty() {
            // Preserve single-file isolation when only 1 file of a multi-file commit is cited;
            // when 2+ files match (or a wildcard expands to 2+ files), treat the cited commit as this task's commit.
            let scoped: &[String] = if matched.len() >= 2 { &non_lock } else { &matched };
            append_commit_diff_sections(&top, sha, scoped, &mut sections);
            for f in scoped { seen_hist_files.insert(f.clone()); }
        } else if !sub_matched.is_empty() {
            append_commit_diff_sections(&top, sha, &sub_matched, &mut sections);
            for f in sub_matched { seen_hist_files.insert(f); }
        } else if !hints.is_empty() || (touched_from_subagent && !touched_files.is_empty()) {
            // Never stamp an unrelated tip/deploy commit across tasks when file hints or subagent touched files didn't match it.
            let targets: &[String] = if !hints.is_empty() { &hints } else { touched_files };
            if let Some(log) = git_out(&top, &["log", "-n", "25", "--format=%H", sha.as_str()]) {
                for anc in log.lines().map(str::trim).filter(|c| !c.is_empty() && *c != sha.as_str()) {
                    let Some(anames) = git_out(&top, &["-c", "core.quotepath=false", "diff-tree", "--root", "--no-commit-id", "--name-only", "-r", anc]) else { continue };
                    let a_non_lock: Vec<String> = anames.lines().map(str::trim).filter(|f| !f.is_empty() && !is_excluded_lock(f, outcome)).map(|f| f.replace('\\', "/")).collect();
                    let a_hit: Vec<String> = resolve_mentioned_files(&a_non_lock, targets, &top, folder).into_iter().filter(|f| !seen_hist_files.contains(f)).collect();
                    if !a_hit.is_empty() {
                        let a_scoped: Vec<String> = if a_hit.len() >= 2 && !hints.is_empty() {
                            a_non_lock.into_iter().filter(|f| !seen_hist_files.contains(f)).collect()
                        } else {
                            a_hit
                        };
                        append_commit_diff_sections(&top, anc, &a_scoped, &mut sections);
                        for f in a_scoped { seen_hist_files.insert(f); }
                    }
                }
            }
        } else if non_lock.len() <= MAX_UNHINTED_COMMIT_FILES {
            append_commit_diff_sections(&top, sha, &non_lock, &mut sections);
            for f in non_lock { seen_hist_files.insert(f); }
        }
    }
    if !sections.is_empty() {
        return assemble_budgeted_diff(sections);
    }
    let parse_paths = |raw: Option<String>| -> Vec<String> { raw.map(|s| s.lines().map(str::trim).filter(|f| !f.is_empty() && !is_excluded_lock(f, outcome)).map(|f| f.replace('\\', "/")).collect()).unwrap_or_default() };
    let tracked_dirty = parse_paths(git_out(&top, &["-c", "core.quotepath=false", "diff", "--name-only", "HEAD"]).or_else(|| Some(format!("{}\n{}", git_out(&top, &["-c", "core.quotepath=false", "diff", "--cached", "--name-only"]).unwrap_or_default(), git_out(&top, &["-c", "core.quotepath=false", "diff", "--name-only"]).unwrap_or_default()))));
    let untracked = parse_paths(git_out(&top, &["-c", "core.quotepath=false", "ls-files", "--others", "--exclude-standard"]));
    let untracked_set: HashSet<String> = untracked.iter().cloned().collect();
    let (mut dirty_files, mut seen_dirty) = (Vec::with_capacity(tracked_dirty.len() + untracked.len()), HashSet::new());
    for f in tracked_dirty.into_iter().chain(untracked) { if seen_dirty.insert(f.clone()) { dirty_files.push(f); } }
    if !dirty_files.is_empty() {
        let dirty_set: HashSet<&str> = dirty_files.iter().map(String::as_str).collect();
        let mentioned_dirty = resolve_mentioned_files(&dirty_files, &hints, &top, folder);
        let mut touched_dirty = Vec::new();
        for f in touched_files { let rel = normalize_repo_rel(f, &top, folder); if !rel.is_empty() && dirty_set.contains(rel.as_str()) && !touched_dirty.contains(&rel) { touched_dirty.push(rel); } }
        let (chosen, require_small) = if !mentioned_dirty.is_empty() && touched_from_subagent && !touched_dirty.is_empty() {
            let mut m = mentioned_dirty; for f in touched_dirty { if !m.contains(&f) { m.push(f); } } (m, false)
        } else if !mentioned_dirty.is_empty() { (mentioned_dirty, false) }
        else if !touched_dirty.is_empty() && (hints.is_empty() || touched_from_subagent) { (touched_dirty, false) }
        else if touched_files.is_empty() && hints.is_empty() && dirty_files.len() <= FALLBACK_MAX_DIRTY_FILES { (dirty_files, true) }
        else { (Vec::new(), false) };
        if !chosen.is_empty() {
            let (chosen_untracked, chosen_tracked): (Vec<_>, Vec<_>) = chosen.into_iter().partition(|f| untracked_set.contains(f));
            if !chosen_tracked.is_empty() {
                let mut args = vec!["-c", "core.quotepath=false", "diff", "--unified=3", "HEAD", "--"]; args.extend(chosen_tracked.iter().map(String::as_str));
                let d = git_out(&top, &args).filter(|d| !d.trim().is_empty()).or_else(|| { let mut ca = vec!["-c", "core.quotepath=false", "diff", "--cached", "--unified=3", "--"]; ca.extend(chosen_tracked.iter().map(String::as_str)); git_out(&top, &ca).filter(|d| !d.trim().is_empty()) });
                if let Some(d) = d { sections.extend(split_diff_sections(&d)); }
            }
            for rel in &chosen_untracked { if let Some(ud) = untracked_file_diff(&top, rel) { sections.push(ud); } }
            if !sections.is_empty() && (!require_small || sections.iter().map(String::len).sum::<usize>() <= FALLBACK_SMALL_DIFF_BYTES) {
                return assemble_budgeted_diff(sections);
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git").arg("-C").arg(dir).args(args)
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z").env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z").output().unwrap();
        assert!(o.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    #[test]
    fn commit_sha_scoping_css_hex_exclusion_lockfiles_touched_fallback_and_end_tasks() {
        let dir = std::env::temp_dir().join(format!("hive-tdiff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        assert_eq!(capture_task_diff(&dir.to_string_lossy(), 1, "abc1234", &["src/a.rs".into()]), "");
        git(&dir, &["init", "-q"]); git(&dir, &["config", "user.email", "t@t"]); git(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("src/a.rs"), "pub fn a() -> i32 { 1 }\n").unwrap(); std::fs::write(dir.join("src/b.rs"), "pub fn b() -> i32 { 1 }\n").unwrap(); std::fs::write(dir.join("Cargo.lock"), "v1\n").unwrap();
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "init"]);
        std::fs::write(dir.join("src/a.rs"), "pub fn a() -> i32 { 42 }\n").unwrap(); std::fs::write(dir.join("src/b.rs"), "pub fn b() -> i32 { 99 }\n").unwrap(); std::fs::write(dir.join("Cargo.lock"), "v2\n").unwrap();
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "multi"]);
        let sha = git(&dir, &["rev-parse", "--short=7", "HEAD"]);
        let out1 = capture_task_diff(&dir.to_string_lossy(), 2, &format!("Fixed #0b0d12 & #eab354 color in `src/a.rs` at {sha}"), &[]);
        assert!(out1.contains("src/a.rs") && out1.contains("+pub fn a() -> i32 { 42 }") && !out1.contains("src/b.rs") && !out1.contains("Cargo.lock"));
        assert_eq!(extract_commit_shas(&format!("Colors #0b0d12 #eab354 and commit {sha}")), vec![sha.clone()]);
        let out2 = capture_task_diff(&dir.to_string_lossy(), 3, &format!("Landed {sha}"), &[]);
        assert!(out2.contains("src/a.rs") && out2.contains("src/b.rs") && !out2.contains("Cargo.lock"));
        let bodies = std::cell::RefCell::new(Vec::<Value>::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { if m == "POST" && p.ends_with("/end") { bodies.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); } Ok(json!({"ok":true})) };
        let me = super::super::mcp::Session { name: "claude:tdiff".into(), folder: dir.to_string_lossy().into_owned(), pinned: false };
        super::super::mcp::run("end_tasks", &json!({"task":12,"done":true,"outcome":format!("Fixed src/a.rs at {sha}"),"folder":dir.to_string_lossy()}), &me, &hive).unwrap();
        super::super::mcp::run("end_tasks", &json!({"task":13,"done":true,"outcome":"Manual","outcome_diff":"custom diff","folder":dir.to_string_lossy()}), &me, &hive).unwrap();
        assert!(bodies.borrow()[0]["outcome_diff"].as_str().unwrap().contains("+pub fn a() -> i32 { 42 }") && bodies.borrow()[1]["outcome_diff"] == "custom diff");
        std::fs::write(dir.join("src/a.rs"), "pub fn a() -> i32 { 100 }\n").unwrap(); std::fs::write(dir.join("src/b.rs"), "pub fn b() -> i32 { 200 }\n").unwrap();
        let out_unc = capture_task_diff(&dir.to_string_lossy(), 4, "Updated helper #0b0d12", &[format!(r"{}\src\b.rs", dir.display())]);
        assert!(out_unc.contains("src/b.rs") && out_unc.contains("+pub fn b() -> i32 { 200 }") && !out_unc.contains("src/a.rs"));
        let big: String = (0..4500).map(|i| format!("pub fn fn_{i:04}() -> i32 {{ {i} }}\n")).collect();
        std::fs::write(dir.join("src/a.rs"), big).unwrap();
        let capped = capture_task_diff(&dir.to_string_lossy(), 5, "Large patch", &[dir.join("src/a.rs").to_string_lossy().into()]);
        assert!(capped.len() <= MAX_DIFF_BYTES && capped.contains("... (file diff truncated: +4500/-1 lines total)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn outcome_mentioned_dirty_files_override_unrelated_parent_session_dirty_files() {
        let dir = std::env::temp_dir().join(format!("hive-tdiff-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("automation/desktop/mac")).unwrap();
        std::fs::create_dir_all(dir.join("cloud/server/api")).unwrap();
        std::fs::create_dir_all(dir.join("automation/desktop/harness")).unwrap();
        git(&dir, &["init", "-q"]); git(&dir, &["config", "user.email", "t@t"]); git(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("automation/desktop/mac/Composer.swift"), "let v = 1\n").unwrap();
        std::fs::write(dir.join("automation/desktop/mac/IdeStore.swift"), "let s = 1\n").unwrap();
        std::fs::write(dir.join("cloud/server/api/tests_extra.rs"), "fn t() { assert!(true); }\n").unwrap();
        std::fs::write(dir.join("cloud/server/api/mod.rs"), "pub fn api() {}\n").unwrap();
        std::fs::write(dir.join("automation/desktop/harness/mod.rs"), "pub fn harness() {}\n").unwrap();
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "init"]);

        // Subagent edited Composer.swift + IdeStore.swift; parent's hook-state only recorded tests_extra.rs; both mod.rs files are dirty.
        std::fs::write(dir.join("automation/desktop/mac/Composer.swift"), "let v = 2\n").unwrap();
        std::fs::write(dir.join("automation/desktop/mac/IdeStore.swift"), "let s = 2\n").unwrap();
        std::fs::write(dir.join("cloud/server/api/tests_extra.rs"), "fn t() { assert_eq!(1, 1); }\n").unwrap();
        std::fs::write(dir.join("cloud/server/api/mod.rs"), "pub fn api() { let _ = 1; }\n").unwrap();
        std::fs::write(dir.join("automation/desktop/harness/mod.rs"), "pub fn harness() { let _ = 2; }\n").unwrap();

        let parent_touched = vec![dir.join("cloud/server/api/tests_extra.rs").to_string_lossy().into_owned()];
        let outcome = "Updated `Composer.swift` and [IdeStore.swift](file:///repo/automation/desktop/mac/IdeStore.swift#L1-L2) (skipped bare `mod.rs` ambiguity).";
        let diff = capture_task_diff(&dir.to_string_lossy(), 4807, outcome, &parent_touched);
        assert!(diff.contains("automation/desktop/mac/Composer.swift") && diff.contains("+let v = 2"), "must include Composer.swift: {diff}");
        assert!(diff.contains("automation/desktop/mac/IdeStore.swift") && diff.contains("+let s = 2"), "must include IdeStore.swift: {diff}");
        assert!(!diff.contains("tests_extra.rs"), "must exclude unrelated parent touched file tests_extra.rs: {diff}");
        assert!(!diff.contains("mod.rs"), "ambiguous bare basename mod.rs must not match either dirty mod.rs: {diff}");

        // Explicit path suffix `api/mod.rs` disambiguates cleanly.
        let disambig = capture_task_diff(&dir.to_string_lossy(), 4808, "Updated `cloud/server/api/mod.rs:1` cleanly.", &parent_touched);
        assert!(disambig.contains("cloud/server/api/mod.rs") && !disambig.contains("harness/mod.rs") && !disambig.contains("tests_extra.rs"));

        // When outcome mentions zero dirty files and touched_files is empty, omit large multi-file dirty tree (>3 files) rather than misattributing.
        let omitted = capture_task_diff(&dir.to_string_lossy(), 4809, "Verified runtime metrics.", &[]);
        assert_eq!(omitted, "", "large multi-task dirty tree must be omitted when neither outcome nor session touched files identify scope");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cited_tip_sha_never_stamps_unrelated_commit_and_uses_subagent_touched_history() {
        let dir = std::env::temp_dir().join(format!("hive-tdiff-tip-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        git(&dir, &["init", "-q"]); git(&dir, &["config", "user.email", "t@t"]); git(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("src/feature.rs"), "pub fn feat() -> i32 { 1 }\n").unwrap();
        std::fs::write(dir.join("src/tests.rs"), "pub fn t() -> i32 { 1 }\n").unwrap();
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "init"]);
        // Commit 1: actual feature work in src/feature.rs.
        std::fs::write(dir.join("src/feature.rs"), "pub fn feat() -> i32 { 77 }\n").unwrap();
        git(&dir, &["add", "src/feature.rs"]); git(&dir, &["commit", "-qm", "feature work"]);
        // Commit 2 (tip/deploy commit): unrelated 1-line flake fix in src/tests.rs.
        std::fs::write(dir.join("src/tests.rs"), "pub fn t() -> i32 { 2 }\n").unwrap();
        git(&dir, &["add", "src/tests.rs"]); git(&dir, &["commit", "-qm", "flake fix"]);
        let tip = git(&dir, &["rev-parse", "--short=7", "HEAD"]);
        // 1. Outcome cites tip SHA alongside file hint src/feature.rs -> must pull earlier feature commit, NOT tests.rs!
        let d_hint = capture_task_diff(&dir.to_string_lossy(), 101, &format!("Shipped `src/feature.rs` fix; deployed at {tip}."), &[]);
        assert!(d_hint.contains("src/feature.rs") && d_hint.contains("+pub fn feat() -> i32 { 77 }") && !d_hint.contains("src/tests.rs"), "must find earlier commit matching hints and never stamp tip tests.rs: {d_hint}");
        // 2. Outcome cites tip SHA with NO hints, but subagent bound to tid=102 touched src/feature.rs -> must pull src/feature.rs, NOT tests.rs!
        let st = dir.join("hook-state.json");
        super::super::hook_state::remember_subagent_task(&st, "lead-s", &["sub-102"], 102, "Feature worker");
        super::super::hook_state::record_touched(&st, "sub-102", &[(dir.join("src/feature.rs").to_string_lossy().into(), 1)]);
        super::super::hook_state::record_touched(&st, "lead-s", &[(dir.join("src/tests.rs").to_string_lossy().into(), 1)]);
        let (sub_files, from_sub) = super::super::hook_state::touched_files_for_task(&st, "lead-s", 102);
        assert!(from_sub && sub_files.iter().any(|f| f.ends_with("src/feature.rs")));
        let d_sub = capture_task_diff_scoped(&dir.to_string_lossy(), 102, &format!("Deployed at {tip}."), &sub_files, from_sub);
        assert!(d_sub.contains("src/feature.rs") && d_sub.contains("+pub fn feat() -> i32 { 77 }") && !d_sub.contains("src/tests.rs"), "must scope to subagent touched history: {d_sub}");
        // 3. Uncommitted unrelated parent file must NOT attach when outcome mentions a non-dirty file hint and no subagent matched!
        std::fs::write(dir.join("src/tests.rs"), "pub fn t() -> i32 { 3 }\n").unwrap();
        let d_unrelated = capture_task_diff_scoped(&dir.to_string_lossy(), 103, "Reviewed `src/nonexistent_other.rs`.", &[dir.join("src/tests.rs").to_string_lossy().into()], false);
        assert_eq!(d_unrelated, "", "unrelated parent dirty file must not attach when hints didn't match: {d_unrelated}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untracked_created_files_capture_unified_diffs_skip_binaries_and_keep_all_multifile_headers() {
        let dir = std::env::temp_dir().join(format!("hive-tdiff-untracked-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app/src/components")).unwrap();
        git(&dir, &["init", "-q"]); git(&dir, &["config", "user.email", "t@t"]); git(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "init"]);

        // 1. Brand-new untracked files matched via outcome hints AND via touched_files (+ binary & lockfile skipped).
        let f_app = dir.join("app/src/App.svelte");
        let f_util = dir.join("app/src/diff.ts");
        let f_bin = dir.join("app/src/logo.png");
        let f_lock = dir.join("package-lock.json");
        std::fs::write(&f_app, "<script>export let count = 1;</script>\n<main>{count}</main>\n").unwrap();
        std::fs::write(&f_util, "export const sum = (a: number, b: number) => a + b;\n").unwrap();
        std::fs::write(&f_bin, b"\x89PNG\r\n\x1a\n\x00\x00\x00IHDR").unwrap();
        std::fs::write(&f_lock, "{\"lockfileVersion\":3}\n").unwrap();

        let by_hint = capture_task_diff(&dir.to_string_lossy(), 4824, "Created `app/src/App.svelte` cleanly.", &[]);
        assert!(by_hint.contains("diff --git a/app/src/App.svelte b/app/src/App.svelte"), "got: {by_hint}");
        assert!(by_hint.contains("--- /dev/null") && by_hint.contains("+++ b/app/src/App.svelte") && by_hint.contains("+<main>{count}</main>"));
        assert!(!by_hint.contains("diff.ts") && !by_hint.contains("logo.png") && !by_hint.contains("package-lock.json"));

        let by_touched = capture_task_diff_scoped(
            &dir.to_string_lossy(), 4824, "Built frontend shell.",
            &[f_app.to_string_lossy().into(), f_util.to_string_lossy().into(), f_bin.to_string_lossy().into(), f_lock.to_string_lossy().into()],
            true,
        );
        assert!(by_touched.contains("diff --git a/app/src/App.svelte b/app/src/App.svelte") && by_touched.contains("diff --git a/app/src/diff.ts b/app/src/diff.ts"));
        assert!(by_touched.contains("+export const sum") && !by_touched.contains("logo.png") && !by_touched.contains("package-lock.json"));

        // Subagent partial mention + full touched_files merges both so created files aren't dropped!
        let merged = capture_task_diff_scoped(
            &dir.to_string_lossy(), 4824, "Created `App.svelte` and helper modules.",
            &[f_app.to_string_lossy().into(), f_util.to_string_lossy().into()],
            true,
        );
        assert!(merged.contains("diff --git a/app/src/App.svelte b/app/src/App.svelte") && merged.contains("diff --git a/app/src/diff.ts b/app/src/diff.ts"));

        // 2. 28 brand-new files totaling >60 KB stay <= MAX_DIFF_BYTES and keep headers + `+` lines for EVERY file!
        let mut many = Vec::new();
        for i in 0..28 {
            let p = dir.join(format!("app/src/components/Widget{i:02}.svelte"));
            let body: String = (0..55).map(|ln| format!("export const w{i:02}_line_{ln:02} = 'widget-payload-{i:02}-{ln:02}';\n")).collect();
            std::fs::write(&p, body).unwrap();
            many.push(p.to_string_lossy().into_owned());
        }
        let multi = capture_task_diff_scoped(&dir.to_string_lossy(), 4824, "Created 28 Svelte components.", &many, true);
        assert!(multi.len() <= MAX_DIFF_BYTES, "len={} exceeded {MAX_DIFF_BYTES}", multi.len());
        for i in 0..28 {
            let hdr = format!("diff --git a/app/src/components/Widget{i:02}.svelte b/app/src/components/Widget{i:02}.svelte");
            assert!(multi.contains(&hdr), "missing header {hdr} in multi-file diff");
            assert!(multi.contains(&format!("+export const w{i:02}_line_00")), "missing + line for Widget{i:02}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_multifile_commit_budgets_all_55_files_preserves_exact_totals_and_expands_wildcards() {
        let dir = std::env::temp_dir().join(format!("hive-tdiff-55-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("mac")).unwrap();
        std::fs::create_dir_all(dir.join("web")).unwrap();
        git(&dir, &["init", "-q"]); git(&dir, &["config", "user.email", "t@t"]); git(&dir, &["config", "user.name", "t"]);
        let init_big: String = (0..1226).map(|i| format!("echo old_script_line_{i:04}_padding_payload_content\n")).collect();
        std::fs::write(dir.join("00_first_huge.sh"), &init_big).unwrap();
        let big_del: String = (0..1500).map(|i| format!("let retired_view_line_{i:04} = \"payload_{i:04}\"\n")).collect();
        std::fs::write(dir.join("mac/CalmRailAlpha.swift"), &big_del).unwrap();
        std::fs::write(dir.join("mac/CalmRailBeta.swift"), &big_del).unwrap();
        for i in 0..52 { std::fs::write(dir.join(format!("web/file_{i:02}.ts")), format!("export const v{i:02} = 1;\n")).unwrap(); }
        git(&dir, &["add", "."]); git(&dir, &["commit", "-qm", "base"]);

        let next_big: String = (0..449).map(|i| format!("echo new_script_line_{i:04}_padding_payload_content\n")).collect();
        std::fs::write(dir.join("00_first_huge.sh"), &next_big).unwrap();
        std::fs::remove_file(dir.join("mac/CalmRailAlpha.swift")).unwrap();
        std::fs::remove_file(dir.join("mac/CalmRailBeta.swift")).unwrap();
        for i in 0..52 { std::fs::write(dir.join(format!("web/file_{i:02}.ts")), format!("export const v{i:02} = 2;\n")).unwrap(); }
        git(&dir, &["add", "-A"]); git(&dir, &["commit", "-qm", "cutover"]);
        let sha = git(&dir, &["rev-parse", "--short=8", "HEAD"]);

        // 1. Wildcard hint (`CalmRail*.swift`) expands to all 55 files with exact untruncated totals and <= 120 KB.
        let d_wild = capture_task_diff(&dir.to_string_lossy(), 81, &format!("Cut over (`{sha}`): deleted `CalmRail*.swift`."), &[]);
        assert!(d_wild.len() <= MAX_DIFF_BYTES, "len {} > {}", d_wild.len(), MAX_DIFF_BYTES);
        assert!(d_wild.contains("diff --git a/00_first_huge.sh b/00_first_huge.sh"));
        assert!(d_wild.contains("+449/-1226 lines total"), "exact untruncated first-file counts missing: {}", &d_wild[..d_wild.len().min(600)]);
        assert!(d_wild.contains("diff --git a/mac/CalmRailAlpha.swift b/mac/CalmRailAlpha.swift") && d_wild.contains("+0/-1500 lines total"));
        for i in 0..52 { assert!(d_wild.contains(&format!("diff --git a/web/file_{i:02}.ts b/web/file_{i:02}.ts")), "missing web/file_{i:02}.ts"); }

        // 2. Unhinted cited commit with 55 files (<= 80) includes all 55 files.
        let d_unhint = capture_task_diff(&dir.to_string_lossy(), 82, &format!("Shipped {sha}."), &[]);
        assert!(d_unhint.len() <= MAX_DIFF_BYTES && d_unhint.matches("diff --git ").count() == 55);

        // 3. Single-file citation still isolates to ONLY that 1 file.
        let d_one = capture_task_diff(&dir.to_string_lossy(), 83, &format!("Updated `web/file_00.ts` in {sha}."), &[]);
        assert!(d_one.matches("diff --git ").count() == 1 && d_one.contains("web/file_00.ts"));

        // 4. 220-section extreme budget never chops off trailing files.
        let secs: Vec<String> = (0..220).map(|i| format!("diff --git a/mod/f_{i:03}.rs b/mod/f_{i:03}.rs\n--- a/mod/f_{i:03}.rs\n+++ b/mod/f_{i:03}.rs\n@@ -1,20 +1,20 @@\n{}", "-old_line_payload_for_budget_check();\n+new_line_payload_for_budget_check();\n".repeat(20))).collect();
        let budgeted = assemble_budgeted_diff(secs);
        assert!(budgeted.len() <= MAX_DIFF_BYTES && budgeted.matches("diff --git ").count() == 220);
        assert!(budgeted.contains("mod/f_219.rs") && budgeted.contains("+20/-20 lines total"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
