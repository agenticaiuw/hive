//! Auto-capture exact unified git diffs per task on `end_tasks(done=true)` (#4738).
use super::canonical_folder;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

const MAX_DIFF_BYTES: usize = 40_000;
const FALLBACK_SMALL_DIFF_BYTES: usize = 12_000;
const FALLBACK_MAX_DIRTY_FILES: usize = 3;
const TRUNC_SUFFIX: &str = "\n... (diff truncated to 40 KB)";
const LOCKFILES: &[&str] = &["Cargo.lock", "package-lock.json", "yarn.lock", "pnpm-lock.yaml"];
const FILE_EXTS: &[&str] = &[".swift", ".rs", ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".svelte", ".css", ".html", ".py", ".sh", ".json", ".jsonl", ".toml", ".md", ".yml", ".yaml", ".sql", ".txt", ".c", ".cc", ".cpp", ".h", ".hpp", ".go", ".cs", ".kt", ".java", ".rb", ".xml", ".plist"];

fn git_out(dir: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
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

fn extract_file_hints(outcome: &str) -> Vec<String> {
    let mut hints = Vec::new();
    for raw in outcome.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | ',' | ';')) {
        let mut s = raw.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '*' | '_' | '~')).replace('\\', "/");
        if let Some(rest) = s.strip_prefix("file://") { s = rest.to_string(); }
        if let Some((before_hash, _)) = s.split_once('#') { s = before_hash.to_string(); }
        loop {
            let Some((h, t)) = s.rsplit_once(':') else { break };
            if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit() || b == b'-') && t.bytes().any(|b| b.is_ascii_digit()) {
                s = h.to_string();
            } else { break; }
        }
        let clean = s.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '*' | '_' | '~')).trim_start_matches("./");
        let ext_check = clean.trim_start_matches('/');
        if !ext_check.is_empty() && FILE_EXTS.iter().any(|ext| ext_check.to_ascii_lowercase().ends_with(ext)) && !hints.iter().any(|h| h == clean) {
            hints.push(clean.to_string());
        }
    }
    hints
}

/// Resolves outcome file hints against candidate repo-relative paths:
/// - Exact repo-relative paths and explicit path suffixes (containing `/`) match directly.
/// - Bare basenames (no `/`, e.g. `Composer.swift`) match ONLY when unique among candidates,
///   avoiding misattribution when multiple dirty files share a common name like `mod.rs`.
fn resolve_mentioned_files(candidates: &[String], hints: &[String], top: &str, folder: &str) -> Vec<String> {
    if candidates.is_empty() || hints.is_empty() { return Vec::new(); }
    let mut matched = HashSet::new();
    for raw_hint in hints {
        let h = normalize_repo_rel(raw_hint, top, folder);
        if h.is_empty() { continue; }
        if h.contains('/') {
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

fn truncate_diff(mut diff: String) -> String {
    if diff.len() <= MAX_DIFF_BYTES { return diff; }
    let mut cap = MAX_DIFF_BYTES.saturating_sub(TRUNC_SUFFIX.len());
    while cap > 0 && !diff.is_char_boundary(cap) { cap -= 1; }
    let cut = diff[..cap].rfind('\n').unwrap_or(cap);
    diff.truncate(cut); diff.push_str(TRUNC_SUFFIX); diff
}

/// Captures exact unified git diffs for a finished task:
/// 1. Cited commit SHAs (scoped to mentioned files when present).
/// 2. Uncommitted dirty files explicitly mentioned in `outcome` (exact repo-relative path or unique basename),
///    strictly excluding unrelated parent/sibling `touched_files`.
/// 3. Fallback to `touched_files` intersected with `git diff --name-only HEAD` when `outcome` mentions zero dirty files.
/// 4. Small single-task fallback to all dirty files ONLY when `hints` & `touched_files` are both empty and the dirty set is small; otherwise omit rather than misattributing.
pub fn capture_task_diff(folder: &str, _task_id: i64, outcome: &str, touched_files: &[String]) -> String {
    if folder.trim().is_empty() || !Path::new(folder).is_dir() { return String::new(); }
    let Some(top_raw) = git_out(folder, &["rev-parse", "--show-toplevel"]) else { return String::new() };
    let top = canonical_folder(top_raw.trim());
    if top.is_empty() { return String::new(); }
    let (hints, mut verified, mut seen_full, mut out) = (extract_file_hints(outcome), Vec::new(), HashSet::new(), String::new());
    for cand in extract_commit_shas(outcome) {
        if let Some(full) = git_out(&top, &["rev-parse", "--verify", &format!("{cand}^{{commit}}")]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if seen_full.insert(full.clone()) { verified.push(full); }
            if verified.len() >= 3 { break; }
        }
    }
    for sha in &verified {
        let Some(names) = git_out(&top, &["diff-tree", "--root", "--no-commit-id", "--name-only", "-r", sha]) else { continue };
        let non_lock: Vec<String> = names.lines().map(str::trim).filter(|f| !f.is_empty() && !is_excluded_lock(f, outcome)).map(|f| f.replace('\\', "/")).collect();
        if non_lock.is_empty() { continue; }
        let matched = resolve_mentioned_files(&non_lock, &hints, &top, folder);
        let chosen = if !matched.is_empty() { matched } else if non_lock.len() <= 12 { non_lock } else { continue };
        let mut args = vec!["show", "--format=", "--unified=3", sha.as_str(), "--"];
        args.extend(chosen.iter().map(String::as_str));
        if let Some(d) = git_out(&top, &args).filter(|d| !d.trim().is_empty()) {
            if !out.is_empty() && !out.ends_with('\n') { out.push('\n'); }
            out.push_str(&d);
            if out.len() >= MAX_DIFF_BYTES { break; }
        }
    }
    if out.trim().is_empty() {
        let dirty_files: Vec<String> = git_out(&top, &["diff", "--name-only", "HEAD"])
            .map(|s| s.lines().map(str::trim).filter(|f| !f.is_empty() && !is_excluded_lock(f, outcome)).map(|f| f.replace('\\', "/")).collect())
            .unwrap_or_default();
        if !dirty_files.is_empty() {
            let dirty_set: HashSet<&str> = dirty_files.iter().map(String::as_str).collect();
            let mentioned_dirty = resolve_mentioned_files(&dirty_files, &hints, &top, folder);
            let mut touched_dirty = Vec::new();
            for f in touched_files {
                let rel = normalize_repo_rel(f, &top, folder);
                if !rel.is_empty() && dirty_set.contains(rel.as_str()) && !touched_dirty.contains(&rel) { touched_dirty.push(rel); }
            }
            let (chosen, require_small) = if !mentioned_dirty.is_empty() {
                (mentioned_dirty, false)
            } else if !touched_dirty.is_empty() {
                (touched_dirty, false)
            } else if touched_files.is_empty() && hints.is_empty() && dirty_files.len() <= FALLBACK_MAX_DIRTY_FILES {
                (dirty_files, true)
            } else {
                (Vec::new(), false)
            };
            if !chosen.is_empty() {
                let mut args = vec!["diff", "--unified=3", "HEAD", "--"];
                args.extend(chosen.iter().map(String::as_str));
                if let Some(d) = git_out(&top, &args).filter(|d| !d.trim().is_empty()) {
                    if !require_small || d.len() <= FALLBACK_SMALL_DIFF_BYTES { out = d; }
                }
            }
        }
    }
    truncate_diff(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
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
        let big: String = (0..1800).map(|i| format!("pub fn fn_{i:04}() -> i32 {{ {i} }}\n")).collect();
        std::fs::write(dir.join("src/a.rs"), big).unwrap();
        let capped = capture_task_diff(&dir.to_string_lossy(), 5, "Large patch", &[dir.join("src/a.rs").to_string_lossy().into()]);
        assert!(capped.len() <= MAX_DIFF_BYTES && capped.ends_with(TRUNC_SUFFIX.trim_start_matches('\n')));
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
}
