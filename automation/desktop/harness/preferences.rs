//! A local memory write is not a Hive rule receipt. Never import note contents.
//! Watches private metadata-only `(len, mtime)` hashes across Codex, Claude, and Antigravity memory stores.
use super::hook_state::{mutate, read_doc};
use serde_json::{json, Value};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

const NOTES: &str = "extensions/ad_hoc/notes";
const REVIEW: &str = "Local memory changed without a confirmed Hive rule. Save the owner's durable correction via add_rule. If already covered, call get_rules(memory_review=\"R123\") with the matching ID. For facts or other non-rules use memory_review=\"fact\". Never upload private note contents.";

fn home_dir() -> PathBuf { PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default()) }
fn codex_home() -> PathBuf { std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home_dir().join(".codex")) }
struct WatchRoots<'a> { codex: &'a Path, home: &'a Path, cwd: Option<&'a Path> }

fn record_md(files: &mut serde_json::Map<String, Value>, path: &Path) {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) { return; }
    let Ok(meta) = std::fs::metadata(path) else { return };
    if !meta.is_file() { return; }
    let mut key = DefaultHasher::new();
    path.hash(&mut key);
    files.insert(key.finish().to_string(), json!([meta.len(), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())]));
}

fn scan_dir(files: &mut serde_json::Map<String, Value>, dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() { record_md(files, &e.path()); }
}

fn scan_recursive(files: &mut serde_json::Map<String, Value>, dir: &Path, depth: usize, budget: &mut usize) {
    if depth > 8 || *budget == 0 { return; }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *budget == 0 { break; }
        *budget -= 1;
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() { continue; }
        if ft.is_dir() { scan_recursive(files, &e.path(), depth + 1, budget); } else if ft.is_file() { record_md(files, &e.path()); }
    }
}

fn snapshot(r: &WatchRoots) -> Value {
    let mut files = serde_json::Map::new();
    record_md(&mut files, &r.codex.join("MEMORY.md"));
    for store in ["memories", "memories_v2"] { let b = r.codex.join(store); scan_dir(&mut files, &b.join(NOTES)); record_md(&mut files, &b.join("MEMORY.md")); }
    if !r.home.as_os_str().is_empty() {
        let claude = r.home.join(".claude");
        record_md(&mut files, &claude.join("CLAUDE.md"));
        for p in std::fs::read_dir(claude.join("projects")).into_iter().flatten().flatten() { if p.file_type().is_ok_and(|ft| ft.is_dir()) { scan_dir(&mut files, &p.path().join("memory")); } }
        let gemini = r.home.join(".gemini");
        record_md(&mut files, &gemini.join("GEMINI.md"));
        let mut budget = 2048usize;
        scan_recursive(&mut files, &gemini.join("antigravity/knowledge"), 0, &mut budget);
    }
    if let Some(cwd) = r.cwd.filter(|c| !c.as_os_str().is_empty()) { scan_dir(&mut files, &cwd.join(".claude/memory")); }
    Value::Object(files)
}

fn matches_memory_path(input: &Value, codex_dir: &Path) -> bool {
    let raw = input.to_string().replace(r"\\", "/").replace('\\', "/").to_ascii_lowercase();
    if [NOTES, "memories/memory.md", "memories_v2/memory.md", ".codex/memory.md", ".claude/claude.md", ".claude/memory", ".gemini/antigravity/knowledge", ".gemini/gemini.md"].iter().any(|k| raw.contains(k)) || (raw.contains(".claude/projects/") && raw.contains("/memory")) { return true; }
    let custom = codex_dir.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
    !custom.is_empty() && raw.contains(&format!("{custom}/memory.md"))
}

fn resolve_cwd(state: &Path, session: &str, input: &Value, folder: &str) -> Option<PathBuf> {
    if !folder.trim().is_empty() { return Some(PathBuf::from(folder.trim())); }
    if let Some(p) = input["workspacePaths"].as_array().and_then(|a| a.first()).and_then(Value::as_str).or_else(|| ["cwd", "workspace", "project_dir"].iter().find_map(|k| input[*k].as_str())).map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(p));
    }
    read_doc(state)["sessions"][session]["folder"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from)
}

// Observe just the tool touching a memory store. Concurrent conversations don't own unrelated note changes.
pub(super) fn observe(state: &Path, session: &str, event: &str, input: &Value, folder: &str) {
    if session.is_empty() { return; }
    let (codex, home) = (codex_home(), home_dir());
    let watch = event == "PreToolUse" && matches_memory_path(input, &codex);
    if watch || read_doc(state)["sessions"][session]["note_watch"].is_object() {
        let cwd = resolve_cwd(state, session, input, folder);
        observe_at(state, session, watch, &WatchRoots { codex: &codex, home: &home, cwd: cwd.as_deref() });
    }
}

fn observe_at(state: &Path, session: &str, watch: bool, roots: &WatchRoots) {
    let current = snapshot(roots);
    mutate(state, session, |s, _| {
        if let Some(previous) = s.remove("note_watch") {
            if current.as_object().unwrap().iter().any(|(k, v)| previous[k] != *v) && s.remove("rule_receipt").is_none() {
                s.insert("note_pending".into(), json!(true));
            }
        }
        if watch { s.insert("note_watch".into(), current); }
    });
}

pub(super) fn confirmed(state: &Path, session: &str, id: i64) {
    if session.is_empty() || id <= 0 { return; }
    mutate(state, session, |s, _| { if s.remove("note_pending").is_none() { s.insert("rule_receipt".into(), json!(id)); } });
}

pub(super) fn review(state: &Path, session: &str, decision: &str, rows: &Value) -> Result<(), String> {
    let id = match decision.trim() {
        "" => return Ok(()),
        "fact" => { mutate(state, session, |s, _| { s.remove("note_pending"); }); return Ok(()); }
        other => other.trim_start_matches('R').parse::<i64>().ok()
            .filter(|&id| id > 0 && rows.as_array().is_some_and(|rs| rs.iter().any(|r| r["id"] == id)))
            .ok_or("Give an existing applicable Hive rule ID or fact for a non-rule.")?,
    };
    confirmed(state, session, id);
    Ok(())
}

pub(super) fn check(state: &Path, session: &str) -> Result<(), String> {
    observe(state, session, "", &Value::Null, "");
    if super::hook_state::has_flag(state, session, "note_pending") { return Err(REVIEW.into()); }
    Ok(())
}

#[test]
fn note_reviews_are_private_scoped_to_one_turn_and_cover_codex_claude_and_antigravity() {
    let base = std::env::temp_dir().join(format!("hive-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (codex, home, cwd, state, rows) = (base.join("codex"), base.join("home"), base.join("repo"), base.join("state.json"), json!([{"id": 42}]));
    let roots = WatchRoots { codex: &codex, home: &home, cwd: Some(&cwd) };
    for hit in [json!({"p":"/u/.codex/memories/extensions/ad_hoc/notes/p.md"}), json!({"p":"/u/.codex/MEMORY.md"}), json!({"p":"/u/.claude/projects/d/memory/s.md"}), json!({"p":"/u/.claude/CLAUDE.md"}), json!({"p":"/r/.claude/memory/l.md"}), json!({"p":"/u/.gemini/antigravity/knowledge/k/i.md"}), json!({"p":"/u/.gemini/GEMINI.md"})] {
        assert!(matches_memory_path(&hit, &codex), "missed: {hit}");
    }
    assert!(!matches_memory_path(&json!({"p":"/repo/src/main.rs"}), &codex));
    for (i, target) in [codex.join("memories").join(NOTES).join("private-1.md"), codex.join("memories_v2").join(NOTES).join("private-2.md"), codex.join("MEMORY.md"), home.join(".claude/projects/demo/memory/private-c.md"), home.join(".claude/CLAUDE.md"), cwd.join(".claude/memory/private-w.md"), home.join(".gemini/antigravity/knowledge/topic/sub/private-a.md"), home.join(".gemini/GEMINI.md")].iter().enumerate() {
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let s = format!("s-{i}");
        observe_at(&state, &s, true, &roots); observe_at(&state, &s, false, &roots); assert!(check(&state, &s).is_ok());
        observe_at(&state, &s, true, &roots); std::fs::write(target, format!("private note #{i}")).unwrap(); observe_at(&state, &s, false, &roots);
        confirmed(&state, "other", 42); confirmed(&state, &s, 0);
        assert!(review(&state, &s, "R999", &rows).is_err() && check(&state, &s).is_err() && check(&state, "other").is_ok());
        review(&state, &s, "R42", &rows).unwrap(); assert!(check(&state, &s).is_ok());
    }
    let p = codex.join("memories").join(NOTES).join("private-turn.md");
    confirmed(&state, "t", 42); observe_at(&state, "t", true, &roots); std::fs::write(&p, "private 1").unwrap(); observe_at(&state, "t", false, &roots); assert!(check(&state, "t").is_ok());
    confirmed(&state, "t", 42); super::hook_state::record_prompt(&state, "t", "next");
    observe_at(&state, "t", true, &roots); std::fs::write(&p, "private 2 updated").unwrap(); observe_at(&state, "t", false, &roots);
    assert!(check(&state, "t").is_err() && review(&state, "t", "fact", &rows).is_ok() && check(&state, "t").is_ok());
    let raw = std::fs::read_to_string(&state).unwrap();
    assert!(!raw.contains("private") && !raw.contains("CLAUDE.md") && !raw.contains("GEMINI.md"));
    let _ = std::fs::remove_dir_all(&base);
}
