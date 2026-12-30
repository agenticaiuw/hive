//! Shared pre-edit rationale engine, `.hive/decisions.jsonl` reader, and 10-commit diff-reversal oscillation guard.
use super::glob_matches;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

pub const DEFAULT_POLICY_GLOBS: &[&str] = &[
    "**/prompts/**",
    "rules.json",
    ".hive/**",
    "**/scheduler*.rs",
    "**/gates.rs",
    "**/tool_schema.rs",
    "**/rules_ops.rs",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffReversalWarning {
    pub file: String,
    pub reverted_count: usize,
    pub commit_sha: String,
    pub commit_date: String,
    pub commit_subject: String,
    pub sample_lines: Vec<String>,
}

impl DiffReversalWarning {
    pub fn format_message(&self) -> String {
        let samples = self.sample_lines.iter().take(2).map(|l| format!("`{}`", hive_protocol::short(l.trim(), 70))).collect::<Vec<_>>().join(", ");
        format!(
            "Oscillation warning on `{}`: deleting {} substantive policy line(s) added in recent commit {} ({} \"{}\"; e.g. {}). Add a synthesis entry to `.hive/decisions.jsonl` (or `@synthesis:` note) explaining how the prior failure mode remains prevented.",
            self.file, self.reverted_count, self.commit_sha, self.commit_date, hive_protocol::short(&self.commit_subject, 64), samples
        )
    }
}

pub fn normalize_repo_rel(repo_dir: &Path, raw_path: &str) -> String {
    let raw = raw_path.trim().replace('\\', "/");
    if raw.is_empty() { return String::new(); }
    let repo_s = repo_dir.to_string_lossy().replace('\\', "/");
    let repo_trim = repo_s.trim_end_matches('/');
    let rel = if !repo_trim.is_empty() && raw.starts_with(repo_trim) {
        raw[repo_trim.len()..].trim_start_matches('/')
    } else if let (Ok(cr), Ok(cp)) = (std::fs::canonicalize(repo_dir), std::fs::canonicalize(raw_path.trim())) {
        let crs = cr.to_string_lossy().replace('\\', "/");
        let cps = cp.to_string_lossy().replace('\\', "/");
        if cps.starts_with(crs.as_str()) {
            return hive_protocol::normalize_rel_path(cps[crs.len()..].trim_start_matches('/'));
        }
        raw.as_str()
    } else {
        raw.as_str()
    };
    hive_protocol::normalize_rel_path(rel.trim_start_matches("./"))
}

pub fn load_config_globs(repo_dir: &Path) -> Vec<String> {
    let cfg = repo_dir.join(".hive/config.json");
    let Ok(raw) = std::fs::read_to_string(cfg) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return vec![] };
    v["rationale_globs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

pub fn is_policy_path(repo_dir: &Path, rel: &str) -> bool {
    if rel.trim().is_empty() { return false; }
    let extra = load_config_globs(repo_dir);
    DEFAULT_POLICY_GLOBS.iter().copied().chain(extra.iter().map(String::as_str)).any(|g| {
        glob_matches(g, rel) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, rel))
    })
}

pub fn load_decisions_jsonl(repo_dir: &Path) -> Vec<Value> {
    let p = repo_dir.join(".hive/decisions.jsonl");
    let Ok(raw) = std::fs::read_to_string(p) else { return vec![] };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('#'))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

pub fn matching_decisions<'a>(decisions: &'a [Value], rel: &str) -> Vec<&'a Value> {
    if rel.trim().is_empty() { return vec![]; }
    decisions.iter().filter(|d| {
        d["files"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|g| {
            glob_matches(g, rel) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, rel))
        })
    }).collect()
}

pub fn recent_commits_for_file(repo_dir: &Path, rel: &str, since_days: Option<u32>, limit: usize) -> Vec<(String, String, String)> {
    if rel.trim().is_empty() || !repo_dir.join(".git").exists() { return vec![]; }
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_dir).arg("log").arg("-n").arg(limit.to_string());
    if let Some(days) = since_days {
        cmd.arg(format!("--since={days} days ago"));
    }
    cmd.args(["--date=short", "--format=%h\t%ad\t%s", "--", rel]);
    let Some(out) = cmd.output().ok().filter(|o| o.status.success()) else { return vec![] };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut p = line.splitn(3, '\t');
            let (sha, dt, sub) = (p.next()?.trim().to_string(), p.next()?.trim().to_string(), p.next()?.trim().to_string());
            (!sha.is_empty()).then_some((sha, dt, sub))
        })
        .collect()
}

fn bug_class_matches_path(bc: &Value, rel: &str) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    let rel_low = rel.to_ascii_lowercase();
    let list_matches = |arr: Option<&Vec<Value>>| {
        arr.into_iter().flatten().filter_map(Value::as_str).any(|m| {
            let ml = m.trim().replace('\\', "/").to_ascii_lowercase();
            !ml.is_empty() && (ml.starts_with(&rel_low) || rel_low.ends_with(&ml) || (!base.is_empty() && base.len() >= 5 && ml.contains(&base)))
        })
    };
    if list_matches(bc["matched_in_project"].as_array()) || list_matches(bc["sibling_sweep"].as_array()) {
        return true;
    }
    let up = bc["upstream_source"].as_str().unwrap_or("").trim().replace('\\', "/").to_ascii_lowercase();
    if !up.is_empty() && (up == rel_low || up.ends_with(&rel_low) || rel_low.ends_with(&up) || (!base.is_empty() && base.len() >= 5 && up.contains(&base))) {
        return true;
    }
    let hay = format!(
        "{} {} {} {}",
        bc["title"].as_str().unwrap_or(""),
        bc["invariant"].as_str().unwrap_or(""),
        bc["detection_pattern"].as_str().unwrap_or(""),
        bc["stack_layers"].as_str().unwrap_or("")
    ).to_ascii_lowercase();
    hay.contains(&rel_low) || (!base.is_empty() && base.len() >= 5 && hay.contains(&base))
}

/// Builds a compact `<= 650`-char JIT rationale for `raw_path` when it is a policy file,
/// matches `.hive/decisions.jsonl`, matches a recorded `bug_class`, or has `>= 2` commits in the last 21 days.
pub fn build_file_rationale(repo_dir: &Path, raw_path: &str, bug_classes: &[Value]) -> Option<String> {
    let rel = normalize_repo_rel(repo_dir, raw_path);
    if rel.is_empty() || !repo_dir.is_dir() { return None; }
    let decisions = load_decisions_jsonl(repo_dir);
    let dec_hits = matching_decisions(&decisions, &rel);
    let is_pol = is_policy_path(repo_dir, &rel);
    let bc_hits: Vec<&Value> = bug_classes.iter().filter(|b| bug_class_matches_path(b, &rel)).take(2).collect();
    let churn_hits = if repo_dir.join(".git").exists() {
        recent_commits_for_file(repo_dir, &rel, Some(21), 4)
    } else {
        vec![]
    };
    if !is_pol && dec_hits.is_empty() && bc_hits.is_empty() && churn_hits.len() < 2 {
        return None;
    }
    let commits = if churn_hits.is_empty() {
        recent_commits_for_file(repo_dir, &rel, None, 4)
    } else {
        churn_hits
    };
    if commits.is_empty() && dec_hits.is_empty() && bc_hits.is_empty() {
        return None;
    }
    let mut parts = vec![format!("Pre-edit rationale ({rel}):")];
    for d in dec_hits.iter().take(2) {
        let id = d["id"].as_str().unwrap_or("D");
        let dec = hive_protocol::short(d["decision"].as_str().unwrap_or(""), 120);
        let fm = hive_protocol::short(d["failure_mode_prevented"].as_str().unwrap_or(""), 90);
        let tr = hive_protocol::short(d["tradeoff"].as_str().unwrap_or(""), 60);
        let mut line = format!("- [{id}] {dec}");
        if !fm.is_empty() { line.push_str(&format!(" (prevents: {fm})")); }
        if !tr.is_empty() { line.push_str(&format!(" [tradeoff: {tr}]")); }
        parts.push(line);
    }
    if !commits.is_empty() {
        let clines: Vec<String> = commits.iter().take(3).map(|(sha, dt, sub)| format!("{sha} {dt} {}", hive_protocol::short(sub, 58))).collect();
        parts.push(format!("- Recent commits: {}", clines.join(" | ")));
    }
    for bc in bc_hits {
        let title = hive_protocol::short(bc["title"].as_str().unwrap_or(""), 50);
        let inv = hive_protocol::short(bc["invariant"].as_str().unwrap_or(""), 90);
        parts.push(format!("- Bug class ({title}): {inv}"));
    }
    let joined = parts.join("\n");
    Some(hive_protocol::short(&joined, 650))
}

pub fn extract_repo_paths_from_text(repo_dir: &Path, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | ':')) {
        let tok = raw.trim_matches(['.', '*', '?', '!']);
        if tok.len() < 4 || !tok.contains('/') { continue; }
        let rel = normalize_repo_rel(repo_dir, tok);
        if !rel.is_empty() && repo_dir.join(&rel).exists() && !out.contains(&rel) {
            out.push(rel);
            if out.len() >= 8 { break; }
        }
    }
    out
}

fn is_substantive_policy_line(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 12 { return false; }
    if t.starts_with("//") || t.starts_with('#') || t.starts_with("/*") || t.starts_with('*') || t.starts_with("<!--") {
        return false;
    }
    t.chars().filter(|c| c.is_alphanumeric()).count() >= 6
}

fn diff_has_synthesis_for(repo_dir: &Path, base_ref: &str, rel: &str, decisions: &[Value], min_date: &str) -> bool {
    let dir_s = repo_dir.to_string_lossy();
    let decisions_dirty = Command::new("git")
        .args(["-C", &dir_s, "status", "--porcelain", "--", ".hive/decisions.jsonl"])
        .output()
        .ok()
        .is_some_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
    if decisions.iter().any(|d| {
        let dt = d["date"].as_str().unwrap_or("");
        (dt > min_date || (decisions_dirty && dt >= min_date))
            && d["files"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|g| {
                glob_matches(g, rel) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, rel))
            })
    }) {
        return true;
    }
    let Ok(out) = Command::new("git")
        .args(["-C", &repo_dir.to_string_lossy(), "diff", "--unified=0", base_ref, "--", ".hive/decisions.jsonl"])
        .output()
    else { return false };
    if out.status.success() {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines().filter_map(|l| l.strip_prefix('+')).filter(|l| !l.starts_with("++")) {
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if !matching_decisions(&[v], rel).is_empty() {
                    return true;
                }
            }
        }
    }
    let Ok(full) = Command::new("git")
        .args(["-C", &repo_dir.to_string_lossy(), "diff", "--unified=0", base_ref, "--", rel])
        .output()
    else { return false };
    String::from_utf8_lossy(&full.stdout).to_ascii_lowercase().contains("@synthesis:")
}

/// Checks whether the current diff against `base_ref` deletes `>= 2` substantive policy lines
/// added within the last 10 commits on any policy/decision-tracked file without a `.hive/decisions.jsonl` synthesis entry.
pub fn check_diff_reversal(repo_dir: &Path, scoped: &[String], base_ref: &str) -> Option<DiffReversalWarning> {
    if !repo_dir.join(".git").exists() { return None; }
    let decisions = load_decisions_jsonl(repo_dir);
    let dir_s = repo_dir.to_string_lossy();
    let scope_set: Option<HashSet<String>> = (!scoped.is_empty()).then(|| {
        scoped.iter().map(|p| normalize_repo_rel(repo_dir, p)).filter(|p| !p.is_empty()).collect()
    });
    let diff_out = Command::new("git")
        .args(["-C", &dir_s, "diff", "--unified=0", base_ref, "--"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;

    let mut deleted_by_file: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    let mut cur_file = String::new();
    for line in String::from_utf8_lossy(&diff_out.stdout).lines() {
        if let Some(p) = line.strip_prefix("+++ b/") {
            cur_file = normalize_repo_rel(repo_dir, p);
        } else if let Some(rem) = line.strip_prefix('-').filter(|_| !line.starts_with("---") && !cur_file.is_empty()) {
            if scope_set.as_ref().is_some_and(|s| !s.contains(&cur_file)) { continue; }
            if !is_policy_path(repo_dir, &cur_file) && matching_decisions(&decisions, &cur_file).is_empty() { continue; }
            let trimmed = rem.trim().to_string();
            if is_substantive_policy_line(&trimmed) {
                deleted_by_file.entry(cur_file.clone()).or_default().push(trimmed);
            }
        }
    }

    for (rel, deleted) in deleted_by_file {
        if deleted.len() < 2 { continue; }
        let Some(log_out) = Command::new("git")
            .args(["-C", &dir_s, "log", "-n", "10", "-p", "-U0", "--format=HIVE_COMMIT:%h\t%ad\t%s", "--date=short", "--", &rel])
            .output()
            .ok()
            .filter(|o| o.status.success())
        else { continue };

        let mut added_by_commit: Vec<(String, String, String, HashSet<String>)> = Vec::new();
        for line in String::from_utf8_lossy(&log_out.stdout).lines() {
            if let Some(hdr) = line.strip_prefix("HIVE_COMMIT:") {
                let mut p = hdr.splitn(3, '\t');
                let sha = p.next().unwrap_or("").trim().to_string();
                let dt = p.next().unwrap_or("").trim().to_string();
                let sub = p.next().unwrap_or("").trim().to_string();
                added_by_commit.push((sha, dt, sub, HashSet::new()));
            } else if let Some(add) = line.strip_prefix('+').filter(|_| !line.starts_with("+++")) {
                let t = add.trim().to_string();
                if is_substantive_policy_line(&t) {
                    if let Some(cur) = added_by_commit.last_mut() {
                        cur.3.insert(t);
                    }
                }
            }
        }
        let mut matched_lines = Vec::new();
        let mut top_commit: Option<(String, String, String)> = None;
        for dline in &deleted {
            if let Some((sha, dt, sub, _)) = added_by_commit.iter().find(|(_, _, _, set)| set.contains(dline)) {
                matched_lines.push(dline.clone());
                if top_commit.is_none() {
                    top_commit = Some((sha.clone(), dt.clone(), sub.clone()));
                }
            }
        }
        if matched_lines.len() >= 2 {
            if let Some((sha, dt, sub)) = top_commit {
                if !diff_has_synthesis_for(repo_dir, base_ref, &rel, &decisions, &dt) {
                    return Some(DiffReversalWarning {
                        file: rel,
                        reverted_count: matched_lines.len(),
                        commit_sha: sha,
                        commit_date: dt,
                        commit_subject: sub,
                        sample_lines: matched_lines,
                    });
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn git(dir: &Path, args: &[&str]) {
        let st = Command::new("git").arg("-C").arg(dir).args(args).status().unwrap();
        assert!(st.success(), "git {args:?} failed");
    }

    #[test]
    fn rationale_engine_surfaces_churn_decisions_bug_classes_and_catches_diff_reversals() {
        let dir = std::env::temp_dir().join(format!("hive-rationale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cloud/prompts")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".hive")).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        git(&dir, &["config", "user.name", "Test"]);

        std::fs::write(dir.join("src/cold.rs"), "pub fn cold() -> i32 { 1 }\n").unwrap();
        std::fs::write(
            dir.join("cloud/prompts/worker.md"),
            "Pure non-blocking lead manager delegates coding tracks.\nLead keeps short Q&A direct.\n",
        ).unwrap();
        std::fs::write(
            dir.join(".hive/decisions.jsonl"),
            r#"{"id":"D-001","date":"2026-12-27","files":["cloud/prompts/**"],"decision":"Split lead vs subagent blocks","failure_mode_prevented":"blocking lead interruptions","tradeoff":"small triage stays inline"}"#.to_string() + "\n",
        ).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "Add lead delegation synthesis"]);

        // 2nd commit on prompts + churny hot file
        std::fs::write(dir.join("src/hot.rs"), "pub fn v1() -> i32 { 1 }\n").unwrap();
        git(&dir, &["add", "src/hot.rs"]);
        git(&dir, &["commit", "-q", "-m", "Add hot module v1"]);
        std::fs::write(dir.join("src/hot.rs"), "pub fn v2() -> i32 { 2 }\n").unwrap();
        git(&dir, &["add", "src/hot.rs"]);
        git(&dir, &["commit", "-q", "-m", "Tune hot module v2"]);

        // Cold 1-commit file returns None; hot >=2-commit file and policy file return <=650 char rationale
        assert!(build_file_rationale(&dir, "src/cold.rs", &[]).is_none());
        let hot_r = build_file_rationale(&dir, "src/hot.rs", &[]).expect("hot file must surface rationale");
        assert!(hot_r.contains("Tune hot module v2") && hot_r.chars().count() <= 650);

        let bcs = vec![json!({"title": "Prompt drift", "invariant": "Never drop lead block in worker.md", "detection_pattern": "worker.md"})];
        let pol_r = build_file_rationale(&dir, &dir.join("cloud/prompts/worker.md").to_string_lossy(), &bcs).unwrap();
        assert!(pol_r.contains("[D-001]") && pol_r.contains("blocking lead interruptions") && pol_r.contains("Prompt drift") && pol_r.chars().count() <= 650);

        // Reversing >= 2 policy lines added in last 10 commits triggers DiffReversalWarning
        std::fs::write(dir.join("cloud/prompts/worker.md"), "Do everything solo.\n").unwrap();
        let warn = check_diff_reversal(&dir, &[], "HEAD").expect("reversal must warn without synthesis");
        assert!(warn.reverted_count >= 2 && warn.format_message().contains("Add lead delegation synthesis"));

        // Adding a synthesis entry in .hive/decisions.jsonl clears the oscillation warning
        std::fs::write(
            dir.join(".hive/decisions.jsonl"),
            format!(
                "{}{}\n",
                std::fs::read_to_string(dir.join(".hive/decisions.jsonl")).unwrap(),
                r#"{"id":"D-002","date":"2026-12-28","files":["cloud/prompts/worker.md"],"decision":"Synthesis update","failure_mode_prevented":"blocking lead interruptions"}"#
            ),
        ).unwrap();
        assert!(check_diff_reversal(&dir, &[], "HEAD").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
