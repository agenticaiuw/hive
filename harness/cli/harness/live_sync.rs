//! Mid-turn live trace heartbeats and deduplicated intermediate reply syncing for external Lead sessions.
use super::{hook::SeenCache, hook_state, mcp::Hive};
use serde_json::{json, Value};
use std::path::Path;

pub(super) const LEAD_HEARTBEAT_SECS: u64 = 15;
const SUBAGENT_STEP_DEDUP_SECS: u64 = 5;
fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn sid_key(s: &str) -> &str { let t = s.trim(); if t.is_empty() { "local" } else { t } }
fn strip_folder_prefix(p: &str, f: &str) -> Option<String> {
    let f = f.trim().trim_end_matches(&['/', '\\'][..]);
    if f.is_empty() { return None; }
    let try_strip = |path: &str, base: &str| -> Option<String> {
        if let Some(r) = path.strip_prefix(base).and_then(|x| x.strip_prefix('/').or_else(|| x.strip_prefix('\\'))) {
            if !r.is_empty() { return Some(r.into()); }
        }
        let (np, nf) = (path.replace('\\', "/"), base.replace('\\', "/"));
        np.strip_prefix(&nf).and_then(|x| x.strip_prefix('/')).filter(|r| !r.is_empty()).map(str::to_string)
    };
    if let Some(r) = try_strip(p, f) { return Some(r); }
    let (p_np, f_np) = (p.strip_prefix("/private").unwrap_or(p), f.strip_prefix("/private").unwrap_or(f));
    if p_np != p || f_np != f { if let Some(r) = try_strip(p_np, f_np) { return Some(r); } }
    if let Ok(cf) = std::fs::canonicalize(f) {
        if let Some(r) = try_strip(p, &cf.to_string_lossy()) { return Some(r); }
        let pp = Path::new(p);
        let cp = std::fs::canonicalize(pp).ok().or_else(|| pp.parent().and_then(|d| std::fs::canonicalize(d).ok()).zip(pp.file_name()).map(|(d, n)| d.join(n)));
        if let Some(rs) = cp.and_then(|c| c.strip_prefix(&cf).ok().map(|r| r.to_string_lossy().replace('\\', "/"))).filter(|s| !s.is_empty()) { return Some(rs); }
    }
    None
}
fn canonical_step_path(path: &str, folder: &str) -> String {
    let p = path.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\''));
    if p.is_empty() { return String::new(); }
    if p.starts_with("/api/files/") { return p.into(); }
    if let Some(r) = p.strip_prefix("api/files/") {
        let rest = r.trim_start_matches('/');
        if !rest.is_empty() { return format!("/api/files/{rest}"); }
    }
    let norm_p = p.replace('\\', "/");
    if let Some((_, r)) = norm_p.split_once("/.config/hive/attachments/") {
        let rest = r.trim_start_matches('/');
        if !rest.is_empty() { return format!("/api/files/{rest}"); }
    }
    if let Some(r) = norm_p.strip_prefix(".config/hive/attachments/")
        .or_else(|| norm_p.strip_prefix("/var/lib/hive/files/"))
        .or_else(|| norm_p.strip_prefix("var/lib/hive/files/"))
    {
        let rest = r.trim_start_matches('/');
        if !rest.is_empty() { return format!("/api/files/{rest}"); }
    }
    if let Some(r) = strip_folder_prefix(p, folder) { return r; }
    p.into()
}
fn short_rel(path: &str, folder: &str) -> String {
    let canon = canonical_step_path(path, folder);
    if let Some(rest) = canon.strip_prefix("/api/files/") { return rest.into(); }
    let p = path.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\''));
    if p.is_empty() { return String::new(); }
    if let Some(r) = strip_folder_prefix(p, folder) { return r; }
    p.rsplit(['/', '\\']).take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/")
}
pub(super) fn classify_lead_step(base_tool: &str, target: &str, folder: &str, cmd: &str) -> Option<(&'static str, String, String, String)> {
    let b = base_tool.trim().to_ascii_lowercase();
    if b.is_empty() || hook_state::is_hive_wait_inbox_cmd(Some(cmd)) { return None; }
    let (rel, canon) = (short_rel(target, folder), canonical_step_path(target, folder));
    if matches!(b.as_str(), "edit_file" | "write_file" | "replace_file_content" | "multi_replace_file_content" | "apply_patch" | "edit" | "write" | "strreplace" | "notebookedit") {
        return Some(("edit", if rel.is_empty() { format!("edit {b}") } else { format!("edit {rel}") }, canon, String::new()));
    }
    if !cmd.trim().is_empty() && matches!(b.as_str(), "run_command" | "bash" | "shell" | "exec_command" | "run_shell_command") {
        let line = hive_protocol::short(cmd.trim().lines().next().unwrap_or("").trim(), 96);
        return (!line.is_empty()).then(|| ("command", format!("exec {line}"), String::new(), line));
    }
    if matches!(b.as_str(), "read_file" | "view_file" | "view_file_outline" | "view_code_item" | "read") { return Some(("read", if rel.is_empty() { "read file".into() } else { format!("read {rel}") }, canon, String::new())); }
    if matches!(b.as_str(), "grep_search" | "find_by_name" | "glob" | "grep" | "search_web" | "read_url_content") { return Some(("search", if rel.is_empty() { format!("search ({b})") } else { format!("search {rel}") }, canon, String::new())); }
    (b == "device" || b.starts_with("browser_")).then(|| ("tool", format!("run {b}"), String::new(), String::new()))
}
pub(super) fn lead_heartbeat_due(state_path: &Path, session: &str, interval_secs: u64) -> bool {
    if session.trim().is_empty() { return false; }
    if interval_secs == 0 { return true; }
    let last = hook_state::read_doc(state_path)["sessions"][sid_key(session)]["lead_step_hb"]["at"].as_u64().unwrap_or(0);
    last == 0 || now_secs().saturating_sub(last) >= interval_secs
}
fn active_tid(open: &[Value]) -> Option<i64> {
    open.iter().rev().find(|t| t["status"].as_str() == Some("working") && t["id"].as_i64().is_some_and(|n| n > 0))
        .or_else(|| open.iter().find(|t| t["id"].as_i64().is_some_and(|n| n > 0))).and_then(|t| t["id"].as_i64())
}
pub(super) fn emit_lead_step_heartbeat(state_path: &Path, session: &str, open: &[Value], (base, target, folder, cmd): (&str, &str, &str, &str), interval: u64, hive: Hive) -> bool {
    let (Some((kind, label, path, command)), Some(tid)) = ((!session.trim().is_empty()).then(|| classify_lead_step(base, target, folder, cmd)).flatten(), active_tid(open)) else { return false };
    let (sig, now, hb) = (format!("{tid}:{kind}:{label}"), now_secs(), hook_state::read_doc(state_path)["sessions"][sid_key(session)]["lead_step_hb"].clone());
    let (last_at, last_sig) = (hb["at"].as_u64().unwrap_or(0), hb["sig"].as_str().unwrap_or(""));
    if last_at > 0 && (now.saturating_sub(last_at) < interval || (last_sig == sig && now.saturating_sub(last_at) < 60)) { return false; }
    let mut step = json!({"tool": kind, "label": label, "status": "completed"});
    if !path.is_empty() { step["path"] = json!(path); }
    if !command.is_empty() { step["command"] = json!(command); }
    if hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "tool-item", "text": step.to_string(), "log_only": true}))).is_ok() {
        hook_state::mutate(state_path, session, |s, ts| { s.insert("lead_step_hb".into(), json!({"at": ts, "sig": sig})); });
        return true;
    }
    false
}
fn classify_subagent_tool_steps(base_tool: &str, files: &[String], folder: &str, cmd: &str) -> Vec<(&'static str, &'static str, String, String, String)> {
    let b = base_tool.trim().to_ascii_lowercase();
    if b.is_empty() || hook_state::is_hive_wait_inbox_cmd(Some(cmd)) { return Vec::new(); }
    if matches!(b.as_str(), "write_file" | "write_to_file" | "write" | "edit_file" | "replace_file_content" | "multi_replace_file_content" | "apply_patch" | "edit" | "multiedit" | "strreplace" | "notebookedit") {
        let (tool, kind, verb) = if matches!(b.as_str(), "write_file" | "write_to_file" | "write") { ("write_file", "create", "create") } else { ("edit_file", "edit", "edit") };
        let mut out = Vec::new();
        for f in files {
            let (rel, canon) = (short_rel(f, folder), canonical_step_path(f, folder));
            if !canon.is_empty() && !out.iter().any(|(_, _, _, p, _): &(&str, &str, String, String, String)| p == &canon) {
                let lbl = if rel.is_empty() { canon.clone() } else { rel };
                out.push((tool, kind, format!("{verb} {lbl}"), canon, String::new()));
                if out.len() >= 12 { break; }
            }
        }
        return out;
    }
    if !cmd.trim().is_empty() && matches!(b.as_str(), "run_command" | "bash" | "shell" | "exec_command" | "run_shell_command") {
        let line = hive_protocol::short(cmd.trim().lines().next().unwrap_or("").trim(), 120);
        if !line.is_empty() { return vec![("run_command", "command", format!("exec {line}"), String::new(), line)]; }
    }
    if b == "device" || b.starts_with("browser_") { return vec![("tool", "tool", format!("run {b}"), String::new(), String::new())]; }
    Vec::new()
}
pub(super) fn emit_subagent_tool_step(state_path: &Path, parent_hint: &str, sub_id: &str, (base, files, folder, cmd): (&str, &[String], &str, &str), failed: bool, hive: Hive) -> usize {
    let sid = sub_id.trim();
    let Some((owner, tid, sub_name)) = (!sid.is_empty()).then(|| hook_state::resolve_subagent_owner_task(state_path, parent_hint, sid)).flatten() else { return 0 };
    hook_state::touch_subagent_active(state_path, &owner, sid);
    let items = classify_subagent_tool_steps(base, files, folder, cmd);
    if items.is_empty() { return 0; }
    let (now, prev_seen, mut emitted) = (now_secs(), hook_state::read_doc(state_path)["sessions"][sid_key(sid)]["sub_step_seen"].clone(), Vec::new());
    for (tool, kind, label, path, command) in items {
        let sig = format!("{tid}:{tool}:{}", if !path.is_empty() { path.as_str() } else if !command.is_empty() { command.as_str() } else { label.as_str() });
        if !failed && prev_seen[&sig].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) < SUBAGENT_STEP_DEDUP_SECS) { continue; }
        let mut step = json!({"tool": tool, "kind": kind, "label": label, "status": if failed { "failed" } else { "completed" }, "subagent_id": sid});
        if !sub_name.is_empty() { step["subagent_name"] = json!(sub_name); }
        if !path.is_empty() { step["path"] = json!(path); step["file_path"] = json!(path); }
        if !command.is_empty() { step["command"] = json!(command); }
        if hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "tool-item", "text": step.to_string(), "log_only": true}))).is_ok() { emitted.push(sig); }
    }
    if !emitted.is_empty() {
        hook_state::mutate(state_path, sid, |s, ts| {
            let e = s.entry("sub_step_seen").or_insert_with(|| json!({})); if !e.is_object() { *e = json!({}); }
            let m = e.as_object_mut().unwrap();
            m.retain(|_, v| v.as_u64().is_some_and(|t| ts.saturating_sub(t) <= 300));
            for sig in &emitted { m.insert(sig.clone(), json!(ts)); }
            if m.len() > 64 { let mut all: Vec<_> = m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect(); all.sort_by_key(|(_, t)| *t); for (k, _) in all.into_iter().take(m.len() - 64) { m.remove(&k); } }
        });
    }
    emitted.len()
}
pub(super) fn flush_agy_reply_mid_turn(session: &str, seen: &mut SeenCache, hive: Hive, open: &[Value], latest: Option<(i64, String)>) -> bool {
    let Some((step, reply)) = latest.filter(|_| !session.trim().is_empty()) else { return false };
    let (trimmed, open_empty) = (reply.trim(), open.is_empty());
    if trimmed.chars().count() < 2 || (open_empty && trimmed.chars().count() > 280) { return false; }
    let (prefix, val) = (format!("agy_reply:{session}="), format!("{step}:{:016x}", hook_state::fnv1a(trimmed)));
    if seen.has(&format!("{prefix}{val}")) { return false; }
    let tid = if open_empty { hive("GET", &format!("/api/tasks?session={}", super::urlencode(session)), None).ok().and_then(|v| v.as_array()?.first()?.get("id")?.as_i64().filter(|&n| n > 0)) }
        else { hook_state::select_reply_sync_target(open, trimmed).map(|(id, _)| id).or_else(|| active_tid(open)) };
    let Some(tid) = tid else { return false };
    if hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "agent", "text": hive_protocol::short(trimmed, if open_empty { 280 } else { 6000 }), "log_only": true}))).is_ok() { let _ = seen.key_repeated(&prefix, &val); return true; }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[test]
    fn mid_turn_reply_flush_and_throttled_lead_step_heartbeat_sync_without_duplication() {
        let dir = std::env::temp_dir().join(format!("hive-live-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (state_p, seen_p, posts) = (dir.join("hook-state.json"), dir.join("seen.json"), RefCell::new(Vec::<(String, Value)>::new()));
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { posts.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"ok": true})) };
        let (open, mut sc) = (vec![json!({"id": 51, "status": "working", "title": "Fix routing bug"})], SeenCache::load(Some(&seen_p)));
        assert!(flush_agy_reply_mid_turn("s-live", &mut sc, &hive, &open, Some((12, "Checking footprint isolation now.".into()))) && !flush_agy_reply_mid_turn("s-live", &mut sc, &hive, &open, Some((12, "Checking footprint isolation now.".into()))) && !flush_agy_reply_mid_turn("s-live", &mut sc, &hive, &[], Some((13, "x".repeat(320)))) && flush_agy_reply_mid_turn("s-live", &mut sc, &hive, &open, Some((18, "Fix verified on cargo test.".into()))));
        assert!(!emit_lead_step_heartbeat(&state_p, "s-live", &open, ("add_tasks", "", "/repo", ""), 0, &hive) && !emit_lead_step_heartbeat(&state_p, "s-live", &open, ("run_command", "", "/repo", "hive wait-inbox s-live"), 0, &hive) && emit_lead_step_heartbeat(&state_p, "s-live", &open, ("edit_file", "/repo/src/lib.rs", "/repo", ""), 15, &hive) && !emit_lead_step_heartbeat(&state_p, "s-live", &open, ("run_command", "", "/repo", "cargo test"), 15, &hive) && !emit_lead_step_heartbeat(&state_p, "s-live", &open, ("edit_file", "/repo/src/lib.rs", "/repo", ""), 0, &hive) && emit_lead_step_heartbeat(&state_p, "s-live", &open, ("run_command", "", "/repo", "cargo test"), 0, &hive));
        let ps = posts.borrow();
        let (step_edit, step_cmd): (Value, Value) = (serde_json::from_str(ps[2].1["text"].as_str().unwrap()).unwrap(), serde_json::from_str(ps[3].1["text"].as_str().unwrap()).unwrap());
        assert_eq!((ps.len(), ps[0].1["who"].as_str(), ps[0].1["log_only"].as_bool(), ps[2].1["who"].as_str(), step_edit["path"].as_str(), step_edit["status"].as_str(), step_cmd["command"].as_str()), (4, Some("agent"), Some(true), Some("tool-item"), Some("src/lib.rs"), Some("completed"), Some("cargo test")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delegated_subagent_tool_steps_log_unthrottled_creates_edits_commands_and_dedup_pre_post() {
        let dir = std::env::temp_dir().join(format!("hive-sub-steps-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (state_p, posts) = (dir.join("hook-state.json"), RefCell::new(Vec::<(String, Value)>::new()));
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { posts.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"ok": true})) };
        hook_state::remember_subagent_task(&state_p, "lead-1", &["sub-42"], 42, "Svelte UI Builder");
        // 1. 28 rapid write_file calls in the same second MUST ALL emit unthrottled who="tool-item" rows onto task #42!
        for i in 0..28 {
            let fp = format!("/repo/app/src/C{i:02}.svelte");
            assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("write_file", &[fp], "/repo", ""), false, &hive), 1);
        }
        // 2. Immediate PostToolUse repeat of the exact same write_file is deduplicated (0 emitted), while edit_file & run_command emit cleanly.
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("write_file", &["/repo/app/src/C00.svelte".into()], "/repo", ""), false, &hive), 0);
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("edit_file", &["/repo/app/src/App.svelte".into()], "/repo", ""), false, &hive), 1);
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("run_command", &[], "/repo", "npm run build && npm test"), false, &hive), 1);
        // 3. Read/bookkeeping/wait-inbox calls are skipped so reads don't flood the 120-step window.
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("read_file", &["/repo/README.md".into()], "/repo", ""), false, &hive), 0);
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("run_command", &[], "/repo", "hive wait-inbox sub-42"), false, &hive), 0);
        // 4. Failed PostToolUse always records status="failed" even immediately after PreToolUse.
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-1", "sub-42", ("run_command", &[], "/repo", "npm run build && npm test"), true, &hive), 1);
        let ps = posts.borrow();
        assert_eq!(ps.len(), 31);
        assert!(ps.iter().all(|(ep, b)| ep == "POST /api/tasks/42/progress" && b["who"] == "tool-item" && b["log_only"] == true));
        let first: Value = serde_json::from_str(ps[0].1["text"].as_str().unwrap()).unwrap();
        let edit: Value = serde_json::from_str(ps[28].1["text"].as_str().unwrap()).unwrap();
        let cmd: Value = serde_json::from_str(ps[29].1["text"].as_str().unwrap()).unwrap();
        let fail: Value = serde_json::from_str(ps[30].1["text"].as_str().unwrap()).unwrap();
        assert_eq!((first["tool"].as_str(), first["kind"].as_str(), first["path"].as_str(), first["subagent_name"].as_str()), (Some("write_file"), Some("create"), Some("app/src/C00.svelte"), Some("Svelte UI Builder")));
        assert_eq!((edit["tool"].as_str(), edit["path"].as_str()), (Some("edit_file"), Some("app/src/App.svelte")));
        assert_eq!((cmd["tool"].as_str(), cmd["command"].as_str(), cmd["status"].as_str(), fail["status"].as_str()), (Some("run_command"), Some("npm run build && npm test"), Some("completed"), Some("failed")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonical_step_path_maps_attachments_to_api_files_and_preserves_external_absolute_paths() {
        let folder = "/Users/you/demo-app";
        let att = "/Users/you/.config/hive/attachments/9912-Screenshot 2026-01-01 at 12.00.00.png";
        let (kind, lbl, path, _) = classify_lead_step("read_file", att, folder, "").unwrap();
        assert_eq!((kind, lbl.as_str(), path.as_str()), ("read", "read 9912-Screenshot 2026-01-01 at 12.00.00.png", "/api/files/9912-Screenshot 2026-01-01 at 12.00.00.png"));
        assert!(!path.starts_with("attachments/") && !lbl.contains("attachments/"));

        let win_att = r"C:\Users\you\.config\hive\attachments\9912-shot.png";
        assert_eq!(canonical_step_path(win_att, r"C:\Users\you\demo-app"), "/api/files/9912-shot.png");
        assert_eq!(canonical_step_path("/var/lib/hive/files/9912-shot.png", folder), "/api/files/9912-shot.png");
        assert_eq!(canonical_step_path("/api/files/9912-shot.png", folder), "/api/files/9912-shot.png");

        let ext = "/tmp/external-dir/report.md";
        let (ekind, elbl, epath, _) = classify_lead_step("read_file", ext, folder, "").unwrap();
        assert_eq!((ekind, elbl.as_str(), epath.as_str()), ("read", "read external-dir/report.md", "/tmp/external-dir/report.md"));

        let rel_f = "/Users/you/demo-app/src/main.rs";
        let (rkind, rlbl, rpath, _) = classify_lead_step("read_file", rel_f, folder, "").unwrap();
        assert_eq!((rkind, rlbl.as_str(), rpath.as_str()), ("read", "read src/main.rs", "src/main.rs"));

        // Subagent write_file/edit_file uses the exact same canonical_step_path and clean display label.
        let dir = std::env::temp_dir().join(format!("hive-sub-canon-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (state_p, posts) = (dir.join("hook-state.json"), RefCell::new(Vec::<Value>::new()));
        let hive = |_m: &str, _p: &str, b: Option<&Value>| -> Result<Value, String> { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); Ok(json!({"ok": true})) };
        hook_state::remember_subagent_task(&state_p, "lead-2", &["sub-99"], 99, "Media Worker");
        assert_eq!(emit_subagent_tool_step(&state_p, "lead-2", "sub-99", ("write_file", &[att.into(), ext.into()], folder, ""), false, &hive), 2);
        let ps = posts.borrow();
        let s0: Value = serde_json::from_str(ps[0]["text"].as_str().unwrap()).unwrap();
        let s1: Value = serde_json::from_str(ps[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!((s0["path"].as_str(), s0["file_path"].as_str(), s0["label"].as_str()), (Some("/api/files/9912-Screenshot 2026-01-01 at 12.00.00.png"), Some("/api/files/9912-Screenshot 2026-01-01 at 12.00.00.png"), Some("create 9912-Screenshot 2026-01-01 at 12.00.00.png")));
        assert_eq!((s1["path"].as_str(), s1["file_path"].as_str(), s1["label"].as_str()), (Some("/tmp/external-dir/report.md"), Some("/tmp/external-dir/report.md"), Some("create external-dir/report.md")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
