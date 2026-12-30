//! Pure-Rust counterfactual dry-run evaluator for proposed rules (zero external crates, zero regex synthesis).
use super::compiler::{compile_single_rule_check, CompiledCheck, CompiledCheckKind};
use super::guards::{git_push_target, is_destructive_shell, is_one_way_shell, run_check_cmd};
use super::{glob_matches, rule_when_obj};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".next", ".cache", "vendor", ".venv", "__pycache__", "DerivedData", "Pods"];

#[derive(Debug, Clone)]
pub struct DryRunOptions { pub max_commits: usize, pub max_files: usize, pub run_check_cmd: bool, pub timeout_secs: u64 }
impl Default for DryRunOptions {
    fn default() -> Self { Self { max_commits: 20, max_files: 400, run_check_cmd: false, timeout_secs: 15 } }
}

fn now_ms() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }
fn glob_hit(g: &str, rel: &str) -> bool {
    let g = g.trim();
    g.is_empty() || g == "*" || (!rel.is_empty() && (glob_matches(g, rel) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, rel))))
}
fn is_manifest(p: &str) -> bool {
    matches!(p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase().as_str(), "cargo.toml" | "package.json" | "pyproject.toml" | "requirements.txt" | "go.mod" | "podfile")
}
fn manifest_adds(line: &str, pkg: &str) -> bool {
    let (low, pl) = (line.trim().to_ascii_lowercase(), pkg.trim().to_ascii_lowercase());
    !low.is_empty() && !pl.is_empty() && !low.starts_with('#') && !low.starts_with("//")
        && (low.starts_with(&format!("\"{pl}\"")) || low.starts_with(&format!("{pl} ")) || low.starts_with(&format!("{pl}=")) || low.starts_with(&format!("{pl}>=")) || low.contains(&format!("\"{pl}\":")))
}
fn route_sig(line: &str) -> Option<String> {
    let t = line.trim();
    if t.starts_with("//") || t.starts_with('#') || t.starts_with('*') { return None; }
    for p in [".route(", "app.get(", "app.post(", "app.put(", "app.delete(", "router.get(", "router.post(", "router.put(", "router.delete("] {
        if let Some(i) = t.find(p) {
            let after = &t[i + p.len()..];
            let q = after.chars().find(|c| matches!(c, '"' | '\''))?;
            let rest = &after[after.find(q)? + 1..];
            let r = rest[..rest.find(q)?].trim();
            if r.starts_with('/') { return Some(format!("{}:{r}", p.trim_end_matches('(').rsplit('.').next().unwrap_or("route"))); }
        }
    }
    None
}
fn match_line(chk: &CompiledCheck, rel: &str, line: &str) -> Option<String> {
    if line.contains("@rule-exempt:") { return None; }
    let low = line.to_ascii_lowercase();
    match &chk.kind {
        CompiledCheckKind::DependencyBan { packages } if is_manifest(rel) => packages.iter().find(|p| manifest_adds(line, p)).map(|p| format!("dependency_ban `{p}`")),
        CompiledCheckKind::DiffBan { literals, path_glob } if glob_hit(path_glob, rel) => literals.iter().find(|l| low.contains(&l.to_ascii_lowercase())).map(|l| format!("diff_ban `{l}`")),
        CompiledCheckKind::DomAssert { forbidden_tags, forbidden_css, path_glob, .. } if glob_hit(path_glob, rel) => forbidden_tags.iter().chain(forbidden_css.iter()).find(|x| low.contains(&x.to_ascii_lowercase())).map(|x| format!("dom_assert `{x}`")),
        _ => None,
    }
}
fn normalize_rule_for_compile(rule: &Value) -> (Value, String) {
    let (mut r, top_glob) = (rule.clone(), rule["path_glob"].as_str().map(str::trim).unwrap_or("").to_string());
    let mut when = rule_when_obj(rule).unwrap_or_default();
    if !top_glob.is_empty() && !when.contains_key("path_glob") { when.insert("path_glob".into(), json!(top_glob)); }
    if !when.is_empty() { r["when_json"] = json!(Value::Object(when.clone()).to_string()); }
    let glob = if !top_glob.is_empty() && top_glob != "*" { top_glob } else { when.get("path_glob").or_else(|| when.get("diff_glob")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "*").unwrap_or("").into() };
    (r, glob)
}
fn scan_commits(repo: &Path, max_commits: usize, chk: Option<&CompiledCheck>) -> (usize, Vec<Value>, usize) {
    let n = max_commits.clamp(1, 50).to_string();
    let Ok(out) = Command::new("git").args(["-C", &repo.to_string_lossy(), "log", "-n", &n, "--no-merges", "--unified=0", "-p", "--format=HIVE_COMMIT:%h:%s"]).output() else { return (0, vec![], 0); };
    if !out.status.success() { return (0, vec![], 0); }
    let (mut scanned, mut hits, mut total, mut sha, mut subj, mut cur_file, mut line_no) = (0usize, Vec::new(), 0usize, String::new(), String::new(), String::new(), 0usize);
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(meta) = line.strip_prefix("HIVE_COMMIT:") {
            scanned += 1;
            let (h, s) = meta.split_once(':').unwrap_or((meta, ""));
            sha = h.trim().into(); subj = s.trim().into(); cur_file.clear(); line_no = 0;
        } else if let Some(p) = line.strip_prefix("+++ b/") { cur_file = p.trim().into(); }
        else if line.starts_with("+++ ") { cur_file.clear(); }
        else if let Some(hunk) = line.strip_prefix("@@ ") {
            if let Some(plus) = hunk.split_whitespace().find(|t| t.starts_with('+')) { line_no = plus.trim_start_matches('+').split(',').next().unwrap_or("0").parse().unwrap_or(0); }
        } else if let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++") && !cur_file.is_empty()) {
            if let Some(reason) = chk.and_then(|c| match_line(c, &cur_file, added)) {
                total += 1;
                if hits.len() < 25 { hits.push(json!({"commit": sha, "subject": hive_protocol::short(&subj, 80), "file": cur_file, "line": line_no, "snippet": hive_protocol::short(added.trim(), 120), "reason": reason})); }
            }
            line_no += 1;
        }
    }
    (scanned, hits, total)
}
fn scan_workspace(repo: &Path, max_files: usize, eff_glob: &str, chk: Option<&CompiledCheck>) -> (usize, usize, Vec<Value>, usize) {
    let (has_glob, cap) = (!eff_glob.is_empty() && eff_glob != "*", max_files.clamp(1, 400));
    let (mut scanned, mut glob_n, mut hits, mut total, mut visited, mut stack) = (0usize, 0usize, Vec::new(), 0usize, 0usize, vec![(repo.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if visited >= 4000 || scanned >= cap { break; }
            visited += 1;
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() { continue; }
            let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            if ft.is_dir() { if depth < 8 && !SKIP_DIRS.iter().any(|d| d.eq_ignore_ascii_case(&name)) { stack.push((path, depth + 1)); } continue; }
            if !ft.is_file() { continue; }
            let rel = path.strip_prefix(repo).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            if has_glob && !glob_hit(eff_glob, &rel) { continue; }
            glob_n += 1;
            if !entry.metadata().is_ok_and(|m| m.len() <= 262_144) { continue; }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            if bytes.iter().take(1024).any(|&b| b == 0) { continue; }
            let Ok(text) = std::str::from_utf8(&bytes) else { continue };
            scanned += 1;
            let Some(c) = chk else { continue };
            let mut in_file = 0usize;
            for (idx, line) in text.lines().enumerate() {
                if let Some(reason) = match_line(c, &rel, line) {
                    total += 1; in_file += 1;
                    if hits.len() < 25 { hits.push(json!({"file": rel, "line": idx + 1, "snippet": hive_protocol::short(line.trim(), 120), "reason": reason})); }
                    if in_file >= 3 { break; }
                }
            }
            match &c.kind {
                CompiledCheckKind::DomAssert { required_attr: Some(req), path_glob, .. } if glob_hit(path_glob, &rel) && !text.contains("@rule-exempt:") && !text.contains(req.as_str()) => {
                    total += 1; if hits.len() < 25 { hits.push(json!({"file": rel, "line": 1, "snippet": "", "reason": format!("dom_assert missing `{req}`")})); }
                }
                CompiledCheckKind::RouteUnique { path_glob } if glob_hit(path_glob, &rel) => {
                    let mut seen = HashMap::new();
                    for (idx, line) in text.lines().enumerate() {
                        if !line.contains("@rule-exempt:") { if let Some(sig) = route_sig(line) { if let Some(prev) = seen.insert(sig.clone(), idx + 1) { total += 1; if hits.len() < 25 { hits.push(json!({"file": rel, "line": idx + 1, "snippet": hive_protocol::short(line.trim(), 120), "reason": format!("duplicate route `{sig}` (line {prev})")})); } } } }
                    }
                }
                _ => {}
            }
        }
    }
    (scanned, glob_n, hits, total)
}
fn eval_check_cmd(cmd: &str, repo: Option<&Path>, opts: &DryRunOptions) -> (bool, Value, String) {
    let cmd = cmd.trim();
    if !opts.run_check_cmd || cmd.is_empty() { return (false, Value::Null, String::new()); }
    if let Some(why) = is_destructive_shell(cmd).or_else(|| is_one_way_shell(cmd)).or_else(|| git_push_target(cmd).map(|_| "git push")) {
        return (false, json!(false), format!("Rejected unsafe check_cmd ({why})"));
    }
    let Some(dir) = repo.filter(|d| d.is_dir()) else { return (false, Value::Null, "No local repository resolved for check_cmd.".into()); };
    match run_check_cmd(cmd, dir, opts.timeout_secs.clamp(1, 60)) { Ok(()) => (true, json!(true), "ok".into()), Err(e) => (true, json!(false), e) }
}

pub fn dry_run_rule(rule: &Value, repo_dir: Option<&Path>, opts: DryRunOptions) -> Value {
    let (norm_rule, explicit_glob) = normalize_rule_for_compile(rule);
    let compiled = compile_single_rule_check(&norm_rule);
    let check_cmd = norm_rule["check_cmd"].as_str().unwrap_or("").trim();
    let eff_glob = if !explicit_glob.is_empty() { explicit_glob.clone() } else {
        match compiled.as_ref().map(|c| &c.kind) {
            Some(CompiledCheckKind::DiffBan { path_glob, .. } | CompiledCheckKind::DomAssert { path_glob, .. } | CompiledCheckKind::RouteUnique { path_glob }) if !path_glob.trim().is_empty() && path_glob.trim() != "*" => path_glob.trim().into(),
            _ => String::new(),
        }
    };
    let mode = match (compiled.as_ref(), !check_cmd.is_empty()) {
        (Some(c), true) => format!("{}+check_cmd", c.check_type), (Some(c), false) => c.check_type.into(), (None, true) => "check_cmd".into(), (None, false) => "prose_only".into(),
    };
    let valid_repo = repo_dir.filter(|d| d.is_dir());
    let (commits_scanned, commit_hits, commit_hit_total) = valid_repo.map(|d| scan_commits(d, opts.max_commits, compiled.as_ref())).unwrap_or((0, vec![], 0));
    let (files_scanned, path_glob_matches, file_hits, file_hit_total) = valid_repo.map(|d| scan_workspace(d, opts.max_files, &eff_glob, compiled.as_ref())).unwrap_or((0, 0, vec![], 0));
    let (check_cmd_ran, check_cmd_passed, check_cmd_output) = eval_check_cmd(check_cmd, valid_repo, &opts);
    let fp = commit_hit_total + file_hit_total;
    let dead_glob = !explicit_glob.is_empty() && valid_repo.is_some() && path_glob_matches == 0;
    let cmd_failed = check_cmd_passed == json!(false);
    let clean = fp == 0 && !cmd_failed && !dead_glob;
    let summary = if cmd_failed { format!("check_cmd failed: {}", hive_protocol::short(&check_cmd_output, 140)) }
        else if fp > 0 { format!("Found {fp} hit(s) ({commit_hit_total} in {commits_scanned} recent commits, {file_hit_total} in {files_scanned} files)") }
        else if dead_glob { format!("Dead path_glob `{explicit_glob}` matched 0 files across repo") }
        else if valid_repo.is_none() { format!("Static dry-run ({mode}): no local repo resolved") }
        else { format!("Clean ({mode}): 0 hits across {commits_scanned} commits and {files_scanned} files") };
    json!({
        "ran_at": now_ms(), "mode": mode, "repo_path": valid_repo.map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
        "commits_scanned": commits_scanned, "files_scanned": files_scanned, "path_glob_matches": path_glob_matches,
        "commit_hits": commit_hits, "file_hits": file_hits, "false_positive_count": fp,
        "check_cmd_ran": check_cmd_ran, "check_cmd_passed": check_cmd_passed, "check_cmd_output": check_cmd_output,
        "clean": clean, "summary": summary
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mk_git_repo(tag: &str, commits: &[(&str, &str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hive-dry-run-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        git(&["init", "-q"]); git(&["config", "user.name", "t"]); git(&["config", "user.email", "t@example.com"]);
        for (rel, body, msg) in commits {
            let p = dir.join(rel); if let Some(par) = p.parent() { std::fs::create_dir_all(par).unwrap(); }
            std::fs::write(p, body).unwrap(); git(&["add", rel]); git(&["commit", "-qm", msg]);
        }
        dir
    }
    #[test]
    fn dry_run_covers_clean_noisy_dead_glob_and_check_cmd_safety() {
        let dir = mk_git_repo("all", &[("src/app.rs", "pub fn ok() { legacy_bad_fn(); }\n", "add app"), ("src/clean.rs", "pub fn safe() -> i32 { 42 }\n", "add clean")]);
        let r_clean = dry_run_rule(&json!({"text": "Never use `forbidden_token()`", "path_glob": "**/*.rs"}), Some(&dir), DryRunOptions::default());
        assert_eq!((&r_clean["clean"], &r_clean["false_positive_count"], &r_clean["commits_scanned"], &r_clean["files_scanned"]), (&json!(true), &json!(0), &json!(2), &json!(2)));
        let r_noisy = dry_run_rule(&json!({"text": "Never use `legacy_bad_fn()`", "path_glob": "**/*.rs"}), Some(&dir), DryRunOptions::default());
        assert_eq!(r_noisy["clean"], json!(false));
        assert!(r_noisy["commit_hits"].as_array().is_some_and(|a| !a.is_empty() && a[0]["file"] == "src/app.rs") && r_noisy["false_positive_count"].as_u64().unwrap() >= 1);
        let r_dead = dry_run_rule(&json!({"text": "Never use `forbidden_token()`", "path_glob": "**/*.nonexistent"}), Some(&dir), DryRunOptions::default());
        assert_eq!((&r_dead["clean"], &r_dead["path_glob_matches"]), (&json!(false), &json!(0)));
        assert!(r_dead["summary"].as_str().unwrap().contains("Dead path_glob"));
        let run_opts = DryRunOptions { run_check_cmd: true, ..Default::default() };
        for bad in ["rm -rf ./src", "git push origin main", "sendmail team@example.com"] {
            let r_bad = dry_run_rule(&json!({"text": "Check", "check_cmd": bad}), Some(&dir), run_opts.clone());
            assert_eq!((&r_bad["check_cmd_ran"], &r_bad["check_cmd_passed"], &r_bad["clean"]), (&json!(false), &json!(false), &json!(false)));
            assert!(r_bad["check_cmd_output"].as_str().unwrap().contains("Rejected unsafe"));
        }
        let r_ok = dry_run_rule(&json!({"text": "Check", "check_cmd": "true"}), Some(&dir), run_opts.clone());
        assert_eq!((&r_ok["check_cmd_ran"], &r_ok["check_cmd_passed"], &r_ok["clean"]), (&json!(true), &json!(true), &json!(true)));
        let r_fail = dry_run_rule(&json!({"text": "Check", "check_cmd": "false"}), Some(&dir), run_opts);
        assert_eq!((&r_fail["check_cmd_ran"], &r_fail["check_cmd_passed"], &r_fail["clean"]), (&json!(true), &json!(false), &json!(false)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
