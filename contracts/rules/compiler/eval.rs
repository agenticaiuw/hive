//! Runtime evaluation of compiled pre-tool and diff checks, native JIT matching, and pre-flight alignment.

use super::super::verifiers::{git_added_lines, VerifierViolation};
use super::super::{bloat, glob_matches, is_ui_file, match_jit_rules, workspace_pins};
use super::{CompiledCheck, CompiledCheckKind};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

fn is_manifest(p: &str) -> bool { matches!(p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase().as_str(), "cargo.toml" | "package.json" | "pyproject.toml" | "requirements.txt" | "go.mod" | "podfile") }
fn glob_hit(g: &str, p: &str) -> bool { g.trim().is_empty() || g.trim() == "*" || (!p.trim().is_empty() && (glob_matches(g, p) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, p)))) }
fn normalize_git_global_flags(toks: &[&str]) -> String {
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i].trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')'));
        if t == "git" || t.ends_with("/git") {
            out.push("git");
            i += 1;
            while i < toks.len() && toks[i].starts_with('-') {
                let fl = toks[i];
                if matches!(fl, "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { i += 2; } else { i += 1; }
            }
        } else {
            out.push(toks[i]);
            i += 1;
        }
    }
    out.join(" ")
}
fn cmd_hit(cmd_low: &str, pat: &str) -> bool {
    let pl = pat.trim().to_ascii_lowercase();
    if pl.is_empty() { return false; }
    let seg_matches = |s: &str| s == pl || s.starts_with(&format!("{pl} ")) || s.contains(&format!(" {pl} ")) || s.ends_with(&format!(" {pl}"));
    cmd_low.split([';', '\n', '|', '&']).any(|seg| {
        let toks: Vec<&str> = seg.split_whitespace().collect();
        if toks.is_empty() { return false; }
        let raw = toks.join(" ");
        seg_matches(&raw) || seg_matches(&normalize_git_global_flags(&toks))
    })
}
fn cmd_installs(cmd_low: &str, pkg: &str) -> bool {
    const INS: &[&str] = &["npm install ", "npm i ", "npm add ", "pnpm add ", "pnpm install ", "yarn add ", "bun add ", "cargo add ", "pip install ", "pip3 install ", "uv add ", "uv pip install ", "poetry add ", "go get "];
    let pl = pkg.trim().to_ascii_lowercase();
    !pl.is_empty() && cmd_low.split([';', '\n', '|', '&']).any(|seg| { let n = seg.split_whitespace().collect::<Vec<_>>().join(" "); INS.iter().any(|i| n.find(i).is_some_and(|p| n[p + i.len()..].split_whitespace().filter(|t| !t.starts_with('-')).any(|t| t == pl || t.split(['@', '=', '>', '<', '~', '^']).next() == Some(pl.as_str())))) })
}
fn manifest_adds(line: &str, pkg: &str) -> bool {
    let (low, pl) = (line.trim().to_ascii_lowercase(), pkg.trim().to_ascii_lowercase());
    !low.is_empty() && !pl.is_empty() && !low.starts_with('#') && !low.starts_with("//") && (low.starts_with(&format!("\"{pl}\"")) || low.starts_with(&format!("{pl} ")) || low.starts_with(&format!("{pl}=")) || low.starts_with(&format!("{pl}==")) || low.starts_with(&format!("{pl}>=")) || low.contains(&format!("\"{pl}\":")))
}
fn is_test_or_verifier_path(file: &str) -> bool {
    let low = file.to_ascii_lowercase();
    low.contains(".test.") || low.contains("_test.") || low.contains(".spec.") || low.contains("-verify.") || low.ends_with("style-pack-checks.mjs")
}
fn check_line_match(chk: &CompiledCheck, file: &str, ln: usize, line: &str) -> Option<VerifierViolation> {
    let (rid, low) = (format!("R{}", chk.rule_id), line.to_ascii_lowercase());
    if line.contains(&format!("@rule-exempt:{rid}")) { return None; }
    let mk = |msg: String| Some(VerifierViolation { rule_id: rid.clone(), file: file.into(), line: ln, message: msg });
    match &chk.kind {
        CompiledCheckKind::DependencyBan { packages } if is_manifest(file) => packages.iter().find(|p| manifest_adds(line, p)).and_then(|p| mk(format!("Compiled dependency_ban blocked `{p}` ({})", chk.summary))),
        CompiledCheckKind::DiffBan { literals, path_glob } if !is_test_or_verifier_path(file) && glob_hit(path_glob, file) => literals.iter().find(|l| low.contains(&l.to_ascii_lowercase())).and_then(|l| mk(format!("Compiled diff_ban matched `{l}` ({})", chk.summary))),
        CompiledCheckKind::DomAssert { forbidden_tags, forbidden_css, path_glob, .. } if glob_hit(path_glob, file) => forbidden_tags.iter().chain(forbidden_css.iter()).find(|x| low.contains(&x.to_ascii_lowercase())).and_then(|x| mk(format!("Compiled dom_assert blocked `{x}` ({})", chk.summary))),
        _ => None,
    }
}
pub fn evaluate_pretool_checks(checks: &[CompiledCheck], target_path: &str, _tool_name: &str, cmd: &str, added: &str) -> Option<VerifierViolation> {
    let cmd_low = cmd.trim().to_ascii_lowercase();
    for chk in checks {
        let rid = format!("R{}", chk.rule_id);
        match &chk.kind {
            CompiledCheckKind::CmdGuard { deny_patterns } if !cmd_low.is_empty() => {
                if let Some(p) = deny_patterns.iter().find(|p| cmd_hit(&cmd_low, p)) {
                    return Some(VerifierViolation { rule_id: rid, file: String::new(), line: 0, message: format!("Compiled cmd_guard blocked `{p}` ({})", chk.summary) });
                }
            }
            CompiledCheckKind::DependencyBan { packages } if !cmd_low.is_empty() => if let Some(p) = packages.iter().find(|p| cmd_installs(&cmd_low, p)) { return Some(VerifierViolation { rule_id: rid, file: String::new(), line: 0, message: format!("Compiled dependency_ban blocked installing `{p}` ({})", chk.summary) }); }
            _ => {}
        }
        if !added.is_empty() { for (i, line) in added.lines().enumerate() { if let Some(v) = check_line_match(chk, target_path, i + 1, line) { return Some(v); } } }
    }
    None
}
fn route_sig(line: &str) -> Option<String> {
    let t = line.trim();
    if t.starts_with("//") || t.starts_with('#') || t.starts_with('*') { return None; }
    for p in [".route(", "app.get(", "app.post(", "app.put(", "app.delete(", "router.get(", "router.post(", "router.put(", "router.delete("] {
        if let Some(i) = t.find(p) { let after = &t[i + p.len()..]; let q = after.chars().find(|c| matches!(c, '"' | '\''))?; let rest = &after[after.find(q)? + 1..]; let r = rest[..rest.find(q)?].trim(); if r.starts_with('/') { return Some(format!("{}:{r}", p.trim_end_matches('(').rsplit('.').next().unwrap_or("route"))); } }
    }
    None
}
pub fn evaluate_diff_checks(checks: &[CompiledCheck], repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<VerifierViolation> {
    if checks.is_empty() || (!repo_dir.is_dir() && scoped.is_empty()) { return vec![]; }
    let dir_s = repo_dir.to_string_lossy();
    let scope_set = (!scoped.is_empty()).then(|| { let (nf, cf) = (hive_protocol::normalize_rel_path(&dir_s), hive_protocol::normalize_rel_path(&hive_protocol::canonical_folder(&dir_s))); scoped.iter().map(|p| bloat::norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>() });
    let mut added: Vec<_> = if repo_dir.is_dir() { git_added_lines(repo_dir, base_ref).into_iter().filter(|(f, _, _)| scope_set.as_ref().is_none_or(|s| s.contains(&hive_protocol::normalize_rel_path(f)))).collect() } else { vec![] };
    let seen_git: HashSet<String> = added.iter().map(|(f, _, _)| hive_protocol::normalize_rel_path(f)).collect();
    for sp in scoped {
        let p = if Path::new(sp).is_absolute() { Path::new(sp).to_path_buf() } else { repo_dir.join(sp) };
        let norm = hive_protocol::normalize_rel_path(sp);
        if seen_git.contains(&norm) || !p.is_file() || std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > 262_144 { continue; }
        if let Ok(body) = std::fs::read_to_string(&p) { for (i, l) in body.lines().enumerate() { added.push((sp.clone(), i + 1, l.to_string())); } }
    }
    if added.is_empty() { return vec![]; }
    let mut viols = Vec::new();
    for chk in checks {
        let (rid, exempt) = (format!("R{}", chk.rule_id), format!("@rule-exempt:R{}", chk.rule_id));
        for (f, ln, txt) in &added { if let Some(v) = check_line_match(chk, f, *ln, txt) { viols.push(v); } }
        match &chk.kind {
            CompiledCheckKind::RouteUnique { path_glob } => for rel in added.iter().filter(|(f, _, _)| glob_hit(path_glob, f)).map(|(f, _, _)| f.as_str()).collect::<HashSet<_>>() {
                if let Ok(body) = std::fs::read_to_string(repo_dir.join(rel)) { let mut seen = HashMap::new(); for (i, l) in body.lines().enumerate() { if !l.contains(&exempt) { if let Some(sig) = route_sig(l) { if let Some(prev) = seen.insert(sig.clone(), i + 1) { viols.push(VerifierViolation { rule_id: rid.clone(), file: rel.into(), line: i + 1, message: format!("Duplicate route `{sig}` (line {prev}; {})", chk.summary) }); } } } } }
            },
            CompiledCheckKind::DomAssert { required_attr: Some(req), path_glob, .. } => for rel in added.iter().filter(|(f, _, _)| glob_hit(path_glob, f)).map(|(f, _, _)| f.as_str()).collect::<HashSet<_>>() {
                if let Ok(body) = std::fs::read_to_string(repo_dir.join(rel)) { if !body.contains(&exempt) && !body.contains(req.as_str()) { viols.push(VerifierViolation { rule_id: rid.clone(), file: rel.into(), line: 1, message: format!("Compiled dom_assert missing `{req}` ({})", chk.summary) }); } }
            },
            _ => {}
        }
    }
    viols
}
pub fn match_native_jit_rules(rows: &[Value], paths: &[String], tool_name: &str, cmd: &str, is_edit: bool, seen: &mut HashSet<i64>) -> Vec<Value> {
    let eff = if !tool_name.trim().is_empty() { tool_name } else if is_edit { "edit_file" } else { "run_command" };
    let mut out = Vec::new();
    for t in if paths.is_empty() { vec![""] } else { paths.iter().map(String::as_str).collect() } {
        for r in match_jit_rules(rows, t, eff, cmd, "") { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && seen.insert(id) { out.push(r.clone()); } }
        if is_edit && (!t.is_empty() || is_ui_file(t)) { for r in workspace_pins(rows, t, "before_edit", "") { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && seen.insert(id) { out.push(r.clone()); } } }
    }
    out
}
pub fn preflight_alignment_guidance(prompt: &str, in_workspace: bool) -> Option<&'static str> {
    let low = prompt.to_ascii_lowercase();
    if !in_workspace || low.trim().len() < 12 { return None; }
    const CUES: &[&str] = &["new page", "new route", "new view", "new screen", "new tab", "new dashboard", "redesign", "build a ui", "build ui", "create a page", "add a page", "choose a stack", "pick a stack", "which framework", "which database", "migrate to ", "rewrite in ", "switch database", "architecture for", "deploy to prod", "production deploy", "ship to prod", "publish to ", "release to prod", "drop table", "delete database", "migrate prod", "remove the ", "delete the ", "deprecate ", "rip out ", "sunset ", "remove feature", "delete feature"];
    CUES.iter().any(|k| low.contains(k)).then_some("Pre-flight alignment: this task touches a high-blast-radius or underspecified surface (new UI/route, stack choice, prod deploy, or feature removal). Ground in the repo first; if scope, UX, or tradeoffs are ambiguous, pause BEFORE coding with one concise `ask_owner(question, grounded_in, options=[...])` (or `fields=[...]`) pre-filled with your recommended default so the owner can align in 1 click.")
}
