//! `hive connect` cross-agent immune bundle fetch/cache, `.hive/guards/` export,
//! and deterministic PreToolUse / PostToolUse / Stop / SessionStart guard enforcement.

use super::{canonical_folder, hook::SeenCache, hook_state, infer_project, mcp::Hive, urlencode};
use hive_protocol::rules::immune::{
    evaluate_immune_guards_on_cmd, evaluate_immune_guards_on_diff, evaluate_immune_guards_on_edit,
    export_guards_manifest, file_matches_ast_grep, format_immune_jit_alert,
    format_immune_session_brief, load_guards_manifest, text_matches_pattern, ImmuneGuardHit,
};
use hive_protocol::rules::{glob_matches, read_text_file, run_check_cmd};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn fetch_immune_bundle(state_path: &Path, hive: Hive, folder: &str, project: &str, ttl: u64) -> Value {
    let key = format!("immune:{folder}:{project}");
    let url = format!("/api/immune/bundle?folder={}&project={}", urlencode(folder), urlencode(project));
    let fetched = hook_state::cached_get(state_path, &key, ttl, || hive("GET", &url, None));
    if fetched.is_object() && (fetched["guards"].is_array() || fetched["meta_classes"].is_array()) {
        return fetched;
    }
    if !folder.is_empty() {
        if let Some(local) = load_guards_manifest(Path::new(folder)) {
            return local;
        }
    }
    json!({"guards": [], "meta_classes": [], "jit_alerts": [], "project_lineage": []})
}

fn post_event(hive: Hive, harness: &str, session: &str, kind: &str, hit: &ImmuneGuardHit, detail: &str) {
    let _ = hive(
        "POST",
        "/api/immune/events",
        Some(&json!({
            "event_kind": kind,
            "guard_id": hit.guard_id,
            "bug_class_id": hit.bug_class_id,
            "meta_class_id": hit.meta_class_id,
            "harness": harness,
            "session_key": session,
            "detail": detail,
        })),
    );
}

/// Exports active deterministic immune guards to `<folder>/.hive/guards/manifest.json`.
pub(super) fn export_repo_guards(folder: &str, hive: Hive) -> Result<usize, String> {
    let dir = Path::new(folder);
    if !dir.is_dir() { return Err("folder does not exist".into()); }
    let project = infer_project(folder);
    let url = format!("/api/immune/bundle?folder={}&project={}", urlencode(folder), urlencode(&project));
    let bundle = hive("GET", &url, None)?;
    export_guards_manifest(dir, &bundle)
}

/// Best-effort sync during `hive connect` when invoked inside a git workspace.
pub(super) fn sync_workspace_guards_on_connect() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    if !cwd.join(".git").exists() { return None; }
    let folder = canonical_folder(&cwd.to_string_lossy());
    let hive_fn = |m: &str, p: &str, b: Option<&Value>| super::mcp::call(m, p, b, 3);
    match export_repo_guards(&folder, &hive_fn) {
        Ok(n) if n > 0 => Some(format!("Immune guards: exported {n} active guard(s) to .hive/guards/manifest.json")),
        _ => None,
    }
}

/// Compact `<=400`-char session-start immune meta-class brief (once per session).
pub(super) fn on_session_start(
    state_path: &Path,
    hive: Hive,
    seen: &mut SeenCache,
    harness: &str,
    session: &str,
    folder: &str,
    project: &str,
    ttl: u64,
) -> Option<String> {
    if !session.is_empty() && seen.mark_once(&format!("immune_meta:{session}")) {
        return None;
    }
    let bundle = fetch_immune_bundle(state_path, hive, folder, project, ttl);
    let brief = format_immune_session_brief(&bundle);
    if brief.is_empty() { return None; }
    for m in bundle["meta_classes"].as_array().into_iter().flatten().take(3) {
        if let Some(mid) = m["id"].as_i64().filter(|&i| i > 0) {
            let _ = hive("POST", "/api/immune/events", Some(&json!({"event_kind":"injected","meta_class_id":mid,"harness":harness,"session_key":session,"detail":"session_start"})));
        }
    }
    Some(brief)
}

/// Evaluates immune guards & JIT file alerts on `PreToolUse`.
/// Returns `Err(block_msg)` when a blocking guard matches, or `Ok(Some(note))` for shadow warnings/JIT alerts.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_pre_tool(
    state_path: &Path,
    hive: Hive,
    seen: &mut SeenCache,
    harness: &str,
    session: &str,
    folder: &str,
    project: &str,
    is_edit: bool,
    target: &str,
    tname: &str,
    cmd_s: &str,
    added_txt: &str,
    ttl: u64,
) -> Result<Option<String>, String> {
    let bundle = fetch_immune_bundle(state_path, hive, folder, project, ttl);
    let guards = bundle["guards"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut notes = Vec::new();
    let rel = if !folder.is_empty() && !target.is_empty() {
        hive_protocol::rules::rationale::normalize_repo_rel(Path::new(folder), target)
    } else {
        target.to_string()
    };

    if is_edit && !added_txt.trim().is_empty() {
        let hits = evaluate_immune_guards_on_edit(guards, &rel, tname, added_txt);
        for h in &hits {
            if h.is_blocking() {
                post_event(hive, harness, session, "blocked", h, &format!("pre_tool:{rel}:{}", h.line));
                return Err(format!("Blocked by immune guard {}: add `@rule-exempt:immune-{}` only if genuinely false positive.", h.format_line(), h.guard_id));
            }
            post_event(hive, harness, session, "caught", h, &format!("pre_tool_shadow:{rel}:{}", h.line));
            notes.push(format!("Immune guard warning (shadow): {}", h.format_line()));
        }
    }
    if !cmd_s.trim().is_empty() {
        let hits = evaluate_immune_guards_on_cmd(guards, tname, cmd_s);
        for h in &hits {
            if h.is_blocking() {
                post_event(hive, harness, session, "blocked", h, "pre_tool_cmd");
                return Err(format!("Blocked command by immune guard {}.", h.format_line()));
            }
            post_event(hive, harness, session, "caught", h, "pre_tool_cmd_shadow");
            notes.push(format!("Immune command warning (shadow): {}", h.format_line()));
        }
    }
    if is_edit && !rel.is_empty() && (session.is_empty() || !seen.mark_once(&format!("immune_jit:{session}:{rel}"))) {
        let jit = format_immune_jit_alert(&bundle, &rel);
        if !jit.is_empty() {
            notes.push(jit);
        }
    }
    Ok((!notes.is_empty()).then(|| notes.join("\n")))
}

/// Fast incremental `PostToolUse` immune guard evaluation on modified files (regex/literal/ast_grep).
pub(super) fn on_post_tool(
    state_path: &Path,
    hive: Hive,
    harness: &str,
    session: &str,
    folder: &str,
    project: &str,
    files: &[String],
    ttl: u64,
) -> Vec<String> {
    if files.is_empty() { return vec![]; }
    let bundle = fetch_immune_bundle(state_path, hive, folder, project, ttl);
    let guards = bundle["guards"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if guards.is_empty() { return vec![]; }
    let mut notes = Vec::new();
    for raw in files {
        let abs = Path::new(raw);
        if !abs.is_file() { continue; }
        let rel = if !folder.is_empty() {
            hive_protocol::rules::rationale::normalize_repo_rel(Path::new(folder), raw)
        } else {
            raw.clone()
        };
        let Some(txt) = read_text_file(abs) else { continue };
        for g in guards {
            if g["enabled"].as_i64().unwrap_or(1) == 0 { continue; }
            let eng = g["engine"].as_str().unwrap_or("regex");
            if matches!(eng, "cmd_guard" | "check_cmd") { continue; }
            let pg = g["path_glob"].as_str().unwrap_or("").trim();
            if !pg.is_empty() && pg != "*" && !glob_matches(pg, &rel) { continue; }
            let pat = g["pattern"].as_str().unwrap_or("").trim();
            if pat.is_empty() { continue; }
            let gid = g["id"].as_i64().unwrap_or(0);
            let matched = if eng == "ast_grep" {
                !txt.contains("@rule-exempt:immune") && file_matches_ast_grep(abs, pat)
            } else {
                txt.lines().any(|ln| {
                    let tr = ln.trim();
                    !tr.starts_with("//") && !tr.starts_with('#') && !ln.contains("@rule-exempt:immune") && !ln.contains(&format!("@rule-exempt:immune-{gid}")) && text_matches_pattern(ln, pat, eng)
                })
            };
            if matched {
                let hit = ImmuneGuardHit {
                    guard_id: gid,
                    bug_class_id: g["bug_class_id"].as_i64().unwrap_or(0),
                    meta_class_id: g["meta_class_id"].as_i64().unwrap_or(0),
                    title: g["title"].as_str().unwrap_or("Immune guard").into(),
                    severity: g["severity"].as_str().unwrap_or("warn").into(),
                    stage: g["stage"].as_str().unwrap_or("shadow").into(),
                    file: rel.clone(),
                    line: 0,
                    fix_hint: g["fix_hint"].as_str().or_else(|| g["invariant"].as_str()).unwrap_or("").into(),
                };
                post_event(hive, harness, session, "caught", &hit, &format!("post_tool:{rel}"));
                notes.push(format!("Post-edit immune check: {}", hit.format_line()));
            }
        }
    }
    notes
}

/// Stop-hook enforcement: evaluates blocking `immune_guards` on touched diff lines,
/// runs `check_cmd` immune guards, and checks repo `rules.json` on touched files.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_stop(
    state_path: &Path,
    hive: Hive,
    harness: &str,
    session: &str,
    folder: &str,
    project: &str,
    base_head: &str,
    touched: &[String],
    ttl: u64,
) -> Option<String> {
    if folder.is_empty() || !Path::new(folder).is_dir() || touched.is_empty() { return None; }
    let repo_dir = Path::new(folder);
    let scoped: Vec<String> = touched
        .iter()
        .map(|p| hive_protocol::rules::rationale::normalize_repo_rel(repo_dir, p))
        .filter(|p| !p.is_empty())
        .collect();
    let repo_viols = hive_protocol::rules::verifiers::check_repo_rules_json_scoped(repo_dir, base_head, &scoped);
    if !repo_viols.is_empty() {
        let msg = repo_viols.iter().take(4).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n");
        return Some(format!("Repo `rules.json` checks failed:\n{msg}\nFix before stopping."));
    }
    let bundle = fetch_immune_bundle(state_path, hive, folder, project, ttl);
    let guards = bundle["guards"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if guards.is_empty() { return None; }
    let hits = evaluate_immune_guards_on_diff(guards, repo_dir, base_head, &scoped);
    let mut blocking = Vec::new();
    for h in &hits {
        let kind = if h.is_blocking() { "blocked" } else { "caught" };
        post_event(hive, harness, session, kind, h, &format!("stop:{}:{}", h.file, h.line));
        if h.is_blocking() { blocking.push(h.format_line()); }
    }
    if !blocking.is_empty() {
        return Some(format!("Immune bug-class guard(s) failed on your diff:\n{}\nFix before stopping.", blocking.iter().take(4).map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")));
    }
    for g in guards {
        if g["enabled"].as_i64().unwrap_or(1) == 0 || g["engine"].as_str().unwrap_or("") != "check_cmd" { continue; }
        if g["stage"].as_str().unwrap_or("shadow") != "blocking" && g["severity"].as_str().unwrap_or("warn") != "block" { continue; }
        let cmd = g["pattern"].as_str().unwrap_or("").trim();
        if cmd.is_empty() { continue; }
        if let Err(err) = run_check_cmd(cmd, repo_dir, 30) {
            let hit = ImmuneGuardHit {
                guard_id: g["id"].as_i64().unwrap_or(0),
                bug_class_id: g["bug_class_id"].as_i64().unwrap_or(0),
                meta_class_id: g["meta_class_id"].as_i64().unwrap_or(0),
                title: g["title"].as_str().unwrap_or("Immune check_cmd").into(),
                severity: "block".into(),
                stage: "blocking".into(),
                file: String::new(),
                line: 0,
                fix_hint: g["fix_hint"].as_str().unwrap_or("").into(),
            };
            post_event(hive, harness, session, "blocked", &hit, "stop_check_cmd");
            return Some(format!("Immune guard check_cmd failed ({}):\n{err}\nFix before stopping.", hit.format_line()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn mcp_exposes_bug_class_schema_and_forwards_bug_class_on_end_tasks() {
        let tools = crate::mcp::tools();
        let end = tools.iter().find(|t| t["name"] == "end_tasks").unwrap();
        assert!(end["inputSchema"]["properties"]["bug_class"].is_object());
        assert!(end["inputSchema"]["properties"]["not_a_bug_class_reason"].is_object());
        assert!(end["inputSchema"]["properties"]["tasks"]["items"]["properties"]["bug_class"].is_object());
        let objs = tools.iter().find(|t| t["name"] == "objects").unwrap();
        assert!(objs["description"].as_str().unwrap().contains("bug_class"));
        assert!(objs["description"].as_str().unwrap().contains("project_lineage"));

        let captured: RefCell<Option<Value>> = RefCell::new(None);
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "POST" && p == "/api/tasks/77/end" {
                *captured.borrow_mut() = b.cloned();
            }
            Ok(json!({"ok": true}))
        };
        let me = crate::mcp::Session::claude(Some("sess-bc".into()), "/repo/demo").unwrap();
        crate::mcp::run("end_tasks", &json!({
            "task": 77,
            "done": true,
            "outcome": "Fixed regex matcher gap.",
            "bug_class": {
                "title": "Regex pattern ignored by literal matcher",
                "invariant": "All immune detection patterns must execute through unified regex/AST matching.",
                "category": "code_pattern",
                "detection_pattern": r"reviewed_at\s*=\s*0",
                "prevention_guard": "Unit test covering regex and literal patterns."
            }
        }), &me, &hive).unwrap();
        let body = captured.borrow().clone().unwrap();
        assert_eq!(body["bug_class"]["title"], "Regex pattern ignored by literal matcher");
    }

    #[test]
    fn harness_hooks_enforce_immune_bundle_in_session_pretool_posttool_stop_and_offline_manifest() {
        let dir = std::env::temp_dir().join(format!("hive-harness-imm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let dir_s = dir.to_string_lossy().into_owned();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &dir_s]).args(a).status().unwrap().success());
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("src/tasks.rs"), "pub fn keep() {}\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);

        let bundle = json!({
            "version": 999,
            "meta_classes": [{"id": 11, "slug": "state-machine", "title": "State Machine", "root_invariant": "Never reset reviewed_at to zero"}],
            "guards": [
                {"id": 5, "bug_class_id": 42, "meta_class_id": 11, "title": "No reviewed_at reset", "engine": "regex", "scope": "global", "path_glob": "**/*.rs", "tool_glob": "*", "pattern": r"reviewed_at\s*=\s*(0|NULL)", "fix_hint": "Keep reviewed_at monotonic", "severity": "block", "stage": "blocking", "enabled": 1, "precision_ema": 1.0},
                {"id": 6, "bug_class_id": 43, "meta_class_id": 11, "title": "GPU OOM download", "engine": "cmd_guard", "scope": "global", "path_glob": "", "tool_glob": "*", "pattern": r"gpu-cli.*download.*\.pt", "fix_hint": "Stream checkpoint via object storage instead of base64", "severity": "block", "stage": "blocking", "enabled": 1, "precision_ema": 1.0}
            ],
            "jit_alerts": [{"id": 44, "title": "Task status alert", "invariant": "Check upstream state transitions", "promotion_stage": "prose", "upstream_source": "src/tasks.rs"}],
            "project_lineage": []
        });

        let events: RefCell<Vec<Value>> = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "GET" && p.starts_with("/api/immune/bundle") { return Ok(bundle.clone()); }
            if m == "POST" && p == "/api/immune/events" {
                events.borrow_mut().push(b.cloned().unwrap_or(Value::Null));
                return Ok(json!({"ok": true}));
            }
            if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([])); }
            if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
            if m == "GET" && p.starts_with("/api/locks") { return Ok(json!([])); }
            if m == "GET" && p.starts_with("/api/inbox") { return Ok(json!({"messages": [], "tasks": []})); }
            Ok(json!({}))
        };

        let seen = dir.join("hook-seen.json");
        // 1. SessionStart injects immune meta-classes brief
        let ss = super::super::hook::handle_with_seen(&json!({"hook_event_name":"SessionStart","session_id":"s-imm","cwd":&dir_s}), "claude", "SessionStart", &hive, Some(&seen)).unwrap();
        assert!(ss["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("Immune meta-classes:"));

        // 2. PreToolUse blocks edit matching blocking regex guard & cmd_guard
        let blocked_edit = super::super::hook::handle_with_seen(&json!({
            "hook_event_name":"PreToolUse","session_id":"s-imm","cwd":&dir_s,
            "tool_name":"Edit","tool_input":{"file_path":dir.join("src/tasks.rs").to_string_lossy(),"new_string":"let q = \"reviewed_at = 0\";"}
        }), "claude", "PreToolUse", &hive, Some(&seen)).unwrap();
        assert_eq!(blocked_edit["decision"], "block");
        assert!(blocked_edit["reason"].as_str().unwrap().contains("No reviewed_at reset"));

        let blocked_cmd = super::super::hook::handle_with_seen(&json!({
            "hook_event_name":"PreToolUse","session_id":"s-imm","cwd":&dir_s,
            "tool_name":"Bash","tool_input":{"command":"gpu-cli download model.pt"}
        }), "claude", "PreToolUse", &hive, Some(&seen)).unwrap();
        assert_eq!(blocked_cmd["decision"], "block");
        assert!(blocked_cmd["reason"].as_str().unwrap().contains("GPU OOM download"));

        // 3. PostToolUse catches violation in modified file
        std::fs::write(dir.join("src/tasks.rs"), "pub fn bad() { let q = \"reviewed_at = NULL\"; }\n").unwrap();
        let post = super::super::hook::handle_with_seen(&json!({
            "hook_event_name":"PostToolUse","session_id":"s-imm","cwd":&dir_s,
            "tool_name":"Edit","tool_input":{"file_path":dir.join("src/tasks.rs").to_string_lossy()}
        }), "claude", "PostToolUse", &hive, Some(&seen)).unwrap();
        assert!(post["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("Post-edit immune check:"));

        // 4. Export to `.hive/guards/manifest.json` and enforce offline on Stop when server is unreachable
        assert_eq!(export_repo_guards(&dir_s, &hive).unwrap(), 2);
        assert!(dir.join(".hive/guards/manifest.json").exists());
        let offline = |_m: &str, _p: &str, _b: Option<&Value>| -> Result<Value, String> { Err("offline".into()) };
        let st_path = dir.join("hook-state.json");
        let stop_msg = on_stop(&st_path, &offline, "claude", "s-imm", &dir_s, "demo", "HEAD", &[dir.join("src/tasks.rs").to_string_lossy().into()], 0);
        assert!(stop_msg.unwrap().contains("No reviewed_at reset"));

        // Telemetry events recorded across SessionStart/PreToolUse/PostToolUse
        assert!(events.borrow().iter().any(|e| e["event_kind"] == "blocked" && e["guard_id"] == 5));
        assert!(events.borrow().iter().any(|e| e["event_kind"] == "caught" && e["guard_id"] == 5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
