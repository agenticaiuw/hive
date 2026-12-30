use super::VerifierViolation;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

fn is_prohib_rule(low: &str) -> bool {
    ["never ", "do not ", "don't ", "must not ", "must never ", "forbid", "prohibit", "ban ", "no ", "avoid ", "replace "].iter().any(|p| low.contains(p))
}

/// Auto-compiles plain-English owner rules into deterministic built-in verifier metadata when saved.
pub fn compile_verifier_for_rule(text: &str) -> Option<(&'static str, Value)> {
    let low = text.to_ascii_lowercase();
    let prohib = is_prohib_rule(&low);
    if prohib && (low.contains("git worktree") || low.contains("worktree")) { return Some(("cmd_guard", json!({"deny_patterns": ["git worktree add", "git worktree move", "git worktree repair"]}))); }
    if low.contains("dark-mode only") || low.contains("strictly dark mode") || (low.contains("dark mode") && (low.contains("no light") || low.contains("ban light") || low.contains("never shift between dark mode and light"))) { return Some(("css_dark_mode", json!({"max_bg_luminance": 0.055}))); }
    if prohib && (low.contains("middle-dot") || low.contains("middle dot")) { return Some(("diff_ban", json!({"literals": [" · "], "path_glob": "**/*.{css,html,htm,js,mjs,jsx,ts,tsx,swift,vue,svelte,py}"}))); }
    if prohib && (low.contains("<select") || low.contains("nspopupbutton") || (low.contains("dropdown") && low.contains("default os"))) {
        let mut pats = vec!["<select", "NSPopUpButton"];
        if low.contains(".sheet(") { pats.push(".sheet("); }
        return Some(("no_native_dropdown", json!({"patterns": pats})));
    }
    crate::compiler::compile_verifier_metadata(text)
}

/// Loads repo-level `rules.json` (falling back to `.hive-rules.json` wrapped as `{"rules": [...]}`).
pub fn load_rules_json(repo_dir: &Path) -> Option<Value> {
    if let Ok(v) = std::fs::read_to_string(repo_dir.join("rules.json")).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()).ok_or(()) {
        if v["rules"].is_array() { return Some(v); }
    }
    if let Some(Value::Array(arr)) = std::fs::read_to_string(repo_dir.join(".hive-rules.json")).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()) {
        return Some(json!({"version": 1, "rules": arr}));
    }
    None
}

pub(crate) fn git_added_lines(repo_dir: &Path, base_ref: &str) -> Vec<(String, usize, String)> {
    let out = Command::new("git").args(["-C", &repo_dir.to_string_lossy(), "diff", "--unified=0", base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let (mut file, mut line_no, mut rows) = (String::new(), 0usize, Vec::new());
    for l in out.lines() {
        if let Some(p) = l.strip_prefix("+++ b/") { file = p.to_string(); }
        else if let Some(rest) = l.strip_prefix("@@ ") {
            if let Some(plus) = rest.split_whitespace().find(|t| t.starts_with('+')) { line_no = plus.trim_start_matches('+').split(',').next().unwrap_or("0").parse().unwrap_or(0); }
        } else if let Some(added) = l.strip_prefix('+').filter(|_| !l.starts_with("+++") && !file.is_empty()) {
            rows.push((file.clone(), line_no, added.to_string())); line_no += 1;
        }
    }
    rows
}

/// Evaluates declarative rules in `<repo>/rules.json` (`path_guard`, `diff_ban`, `file_budget`) against the git diff.
pub fn check_repo_rules_json(repo_dir: &Path, base_ref: &str) -> Vec<VerifierViolation> {
    check_repo_rules_json_scoped(repo_dir, base_ref, &[])
}

/// Evaluates `<repo>/rules.json` rules scoped to `scoped` relative/absolute paths when non-empty,
/// so parallel subagents never fail on sibling files edited concurrently in the same checkout.
pub fn check_repo_rules_json_scoped(repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<VerifierViolation> {
    let mut violations = crate::secret_guard::check_diff_for_secrets(repo_dir, base_ref, scoped);
    let Some(doc) = load_rules_json(repo_dir) else { return violations };
    let Some(rules) = doc["rules"].as_array() else { return violations };
    let dir_s = repo_dir.to_string_lossy();
    let scope_set = if scoped.is_empty() {
        None
    } else {
        let (nf, cf) = (hive_protocol::normalize_rel_path(&dir_s), hive_protocol::normalize_rel_path(&hive_protocol::canonical_folder(&dir_s)));
        Some(
            scoped
                .iter()
                .map(|p| crate::bloat::norm_scope_rel(&nf, &cf, p))
                .filter(|p| !p.is_empty())
                .collect::<std::collections::HashSet<_>>(),
        )
    };
    let in_scope = |rel: &str| scope_set.as_ref().is_none_or(|s| s.contains(&hive_protocol::normalize_rel_path(rel)));
    let changed: Vec<String> = crate::diff_files_from(&dir_s, base_ref).into_iter().filter(|f| in_scope(f)).collect();
    if changed.is_empty() {
        return violations;
    }
    let added: Vec<(String, usize, String)> = git_added_lines(repo_dir, base_ref).into_iter().filter(|(f, _, _)| in_scope(f)).collect();
    for rule in rules {
        if rule["severity"].as_str().unwrap_or("block") != "block" {
            continue;
        }
        let evs: Vec<&str> = rule["when"]["events"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !evs.is_empty() && !evs.iter().any(|e| matches!(*e, "stop" | "pre_commit" | "ci")) {
            continue;
        }
        let id = rule["id"].as_str().unwrap_or("repo.rule").to_string();
        let summary = rule["summary"].as_str().unwrap_or("").to_string();
        let exempt_ok = rule["exempt_tag"].as_bool().unwrap_or(false);
        let diff_glob = rule["when"]["diff_glob"].as_str().unwrap_or("*");
        let check = &rule["check"];
        match check["kind"].as_str().unwrap_or("") {
            "path_guard" => {
                for g in check["deny_write_globs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    for f in &changed {
                        if crate::glob_matches(g, f) || g.strip_prefix("**/").is_some_and(|s| crate::glob_matches(s, f)) {
                            violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: 0, message: summary.clone() });
                        }
                    }
                }
            }
            "diff_ban" => {
                let lits: Vec<&str> = check["added_literals"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                for (f, ln, txt) in &added {
                    if !crate::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| crate::glob_matches(s, f)) {
                        continue;
                    }
                    if exempt_ok && txt.contains(&format!("@rule-exempt:{id}")) {
                        continue;
                    }
                    let low = txt.to_ascii_lowercase();
                    if let Some(hit) = lits.iter().find(|lit| low.contains(&lit.to_ascii_lowercase())) {
                        violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: *ln, message: format!("{summary} (matched `{hit}`)") });
                    }
                }
            }
            "file_budget" => {
                let base_max_loc = check["max_file_loc"].as_u64().unwrap_or(1500) as usize;
                let test_max_loc = check["max_test_file_loc"].as_u64().map(|v| v as usize).unwrap_or(base_max_loc);
                let is_test_file = |p: &str| {
                    let norm = p.replace('\\', "/").to_ascii_lowercase();
                    let base = norm.rsplit('/').next().unwrap_or(&norm);
                    let stem = base.rsplit_once('.').map(|(st, _)| st).unwrap_or(base);
                    norm.contains("/tests/") || norm.starts_with("tests/") || norm.contains("/__tests__/")
                        || stem == "test" || stem == "tests" || stem.starts_with("tests_") || stem.starts_with("test_")
                        || stem.ends_with("_test") || stem.ends_with("_tests")
                        || stem.ends_with(".test") || stem.ends_with(".tests") || stem.ends_with(".spec")
                };
                let sups: Vec<&str> = check["ban_suppressions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                for f in &changed {
                    if !crate::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| crate::glob_matches(s, f)) {
                        continue;
                    }
                    let max_loc = if is_test_file(f) { test_max_loc } else { base_max_loc };
                    if let Ok(raw) = std::fs::read_to_string(repo_dir.join(f)) {
                        let loc = raw.lines().count();
                        if loc > max_loc && !raw.contains(&format!("@rule-exempt:{id}")) {
                            violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: loc, message: format!("{summary} ({loc} LOC > {max_loc})") });
                        }
                    }
                }
                for (f, ln, txt) in &added {
                    if !crate::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| crate::glob_matches(s, f)) {
                        continue;
                    }
                    if exempt_ok && txt.contains(&format!("@rule-exempt:{id}")) { continue; }
                    if let Some(sup) = sups.iter().find(|s| txt.contains(**s)) {
                        violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: *ln, message: format!("{summary} (lint suppression `{sup}`)") });
                    }
                }
            }
            _ => {}
        }
    }
    violations
}

/// Counts uncommitted (modified, staged, untracked) files in a git repo via `git status --porcelain`.
pub fn git_dirty_file_count(dir: &Path) -> usize {
    if !dir.is_dir() { return 0; }
    Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "status", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

/// Formats an atomic local git commit reminder when `dirty >= threshold`.
pub fn format_commit_reminder(dirty: usize, threshold: usize) -> Option<String> {
    (dirty >= threshold).then(|| {
        format!("{dirty} uncommitted files in workspace — run a focused atomic local git commit (no push needed) for this verified slice before starting unrelated work.")
    })
}

/// Runs all pure-Rust repo verifiers (`rules.json` + anti-bloat guard) for `hive verify`.
pub fn run_cli_verify(repo_dir: &Path, base_ref: &str) -> Result<String, String> {
    let dir_s = repo_dir.to_string_lossy();
    let mut lines = Vec::new();
    for v in check_repo_rules_json(repo_dir, base_ref) {
        let loc = if v.line > 0 { format!("{}:{}", v.file, v.line) } else { v.file };
        lines.push(format!("[{}] {} — {}", v.rule_id, loc, v.message));
    }
    if let Some(bloat) = crate::bloat_report_from(&dir_s, base_ref, &[]) {
        lines.push(format!("[anti-bloat] {bloat}"));
    }
    if lines.is_empty() {
        Ok(format!("hive verify passed ({})", repo_dir.display()))
    } else {
        Err(format!("hive verify failed ({} issue(s)):\n- {}", lines.len(), lines.join("\n- ")))
    }
}
