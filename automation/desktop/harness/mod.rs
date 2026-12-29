//! Shared AI harness integration: connect/detect (Antigravity/Claude/Codex/Cursor/Gemini), deterministic hook enforcement, and stdio MCP.
use hive_protocol::{canonical_folder, infer_project, normalize_host, normalize_rel_path, write_private_atomic};
const DONE_INVARIANT: &str = "Call `end_tasks(task=ID, done=true, outcome=..., outcome_html?, outcome_diff?, influences?)` immediately once each task is verified — never wait until session end or pause just for the owner to try it, never leave deferred/future items only as prose (register via add_tasks with depends_on), and never close as `done=true` if a required API key, secret, env var, or owner setup step is still missing (execute any web dashboard/browser steps yourself via `hive_hive:device` first when Safari/Chrome extension is online; only pause with `done=false, why, need` or create an `assignee='owner'` task for genuine human-only blockers). Keep the full direct answer, root causes, key findings, live bugs caught, recommended fixes, next steps, and visuals directly visible in plain Markdown (NEVER hide important explanations or fixes inside `<details>`); use `<details><summary>Logs</summary>...</details>` ONLY for raw command/test logs, stack traces, or huge file/SHA dumps, and omit `<details>` entirely otherwise (use clickable `[Label](hive://...)` links, `![caption](/api/files/...)` screenshots for UI changes, optional `outcome_html` / `outcome_diff`, and `influences:[{kind:'rule'|'memory',id,default_action,changed_to}]`; use `done=false, why, need` when blocked or awaiting sign-off). Never echo or duplicate Task outcomes into chat/Logs: once deliverables live in `end_tasks`, keep your visible chat reply to at most 1–2 short pointer lines (<=220 chars) and never expose raw internal IDs like `#88` or `R12`.";
const RULE_CAPTURE: &str = "Save durable corrections in Hive via `add_tasks.rules` or `add_rule` and confirm the rule ID before writing local memory. Default to `folder:<cwd>` (project scope); use `scope=\"\"` ONLY for truly domain-independent principles that cannot conflict with other project types (e.g. games needing WASD), and ask the owner when global vs project scope is ambiguous. Skip one-offs, duplicates and secrets.";
const MEMORY_INVARIANT: &str = "Save durable facts/contacts/playbooks via `memory` or `objects` (never secrets, logs, or `instruction_ledger`) and search them before asking.";
pub fn urlencode(v: &str) -> String {
    v.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
fn harness_kind(name: &str) -> &str {
    let low = name.to_ascii_lowercase();
    ["antigravity", "claude", "codex", "cursor", "gemini"].into_iter().find(|k| low.contains(k)).unwrap_or("")
}
fn sessions_file() -> Option<std::path::PathBuf> { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| std::path::PathBuf::from(h).join(".config/hive/active-sessions.json")) }
fn write_atomic(path: &std::path::Path, bytes: &[u8]) { let _ = write_private_atomic(path, bytes); }
pub fn remember_session_at(path: &std::path::Path, harness: &str, folder: &str, session: &str) {
    let (h, f, s) = (harness_kind(harness), canonical_folder(folder), session.trim());
    if h.is_empty() || s.is_empty() { return; }
    let mut map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if !f.is_empty() { map.insert(format!("{h}:{f}"), serde_json::Value::String(s.into())); }
    map.insert(format!("last:{h}"), serde_json::json!({"session": s, "folder": f}));
    if let Ok(b) = serde_json::to_vec(&map) { write_atomic(path, &b); }
}
pub fn lookup_session_at(path: &std::path::Path, client_name: &str, folder: &str) -> Option<(String, String, String)> {
    let (h, f) = (harness_kind(client_name), canonical_folder(folder));
    let map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    if !h.is_empty() && !f.is_empty() {
        if let Some(sid) = map.get(&format!("{h}:{f}")).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) { return Some((sid.into(), format!("{h}:{sid}"), f)); }
    }
    if h.is_empty() && !f.is_empty() {
        if let Some((kh, sid)) = map.iter().find_map(|(k, v)| k.split_once(':').filter(|(kh, kf)| *kh != "last" && *kf == f).and_then(|(kh, _)| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| (kh, s)))) {
            return Some((sid.into(), format!("{kh}:{sid}"), f));
        }
    }
    let last = map.get(&format!("last:{h}"))?;
    let sid = last["session"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let lf = last["folder"].as_str().map(canonical_folder).unwrap_or_default();
    if !f.is_empty() && !lf.is_empty() && f != lf { return None; }
    Some((sid.into(), format!("{h}:{sid}"), if lf.is_empty() { f } else { lf }))
}
use hook_state::{agy_home, detect_agy_latest_reply, detect_agy_model_effort, detect_agy_subagent_origin};
#[cfg(test)] use hook_state::{detect_agy_model_effort_in, parse_agy_transcript_model, parse_latest_agy_reply};
pub(super) fn dirty_file_count(folder: &str) -> usize {
    if folder.is_empty() || !std::path::Path::new(folder).is_dir() { return 0; }
    std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output().ok()
        .filter(|o| o.status.success())
        .map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count())
}
pub mod hook_state;
mod approvals;
mod retention;
pub mod read_set;
#[cfg(test)] mod parallel_tests;
pub mod connect {
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    const CLAUDE_EVENTS: &[(&str, &str, bool)] = &[("SessionStart", "SessionStart", false), ("UserPromptSubmit", "UserPromptSubmit", false), ("PreToolUse", "PreToolUse", true), ("PostToolUse", "PostToolUse", false), ("SubagentStop", "SubagentStop", false), ("PreCompact", "PreCompact", false), ("Stop", "Stop", false)];
    const GEMINI_EVENTS: &[(&str, &str, bool)] = &[("SessionStart", "SessionStart", false), ("BeforeAgent", "UserPromptSubmit", false), ("BeforeTool", "PreToolUse", true), ("PreCompress", "PreCompact", false), ("AfterAgent", "Stop", false)];
    const AGY_EVENTS: &[(&str, u64)] = &[("SessionStart", 15), ("PreInvocation", 30), ("Stop", 15)];
    fn home() -> Result<PathBuf, String> { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).ok_or("No home directory.".into()) }
    fn hive_bin() -> String {
        #[cfg(target_os = "macos")]
        if Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() { return "/Applications/Hive.app/Contents/MacOS/hive".into(); }
        std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "hive".into())
    }
    pub fn run(target: &str) -> Result<String, String> { connect_in(&home()?, &hive_bin(), target) }
    pub fn auto() { if let Ok(h) = home() { auto_in(&h, &hive_bin()); } }
    pub fn detect_json() -> String { home().map(|h| serde_json::to_string(&detect_in(&h)).unwrap_or_else(|_| "[]".into())).unwrap_or_else(|_| "[]".into()) }
    fn auto_in(home: &Path, bin: &str) { for h in detect_in(home) { if h["installed"].as_bool() == Some(true) && (!h["mcp"].as_bool().unwrap_or(false) || !h["hooks"].as_bool().unwrap_or(false)) { if let Some(id) = h["id"].as_str() { let _ = connect_in(home, bin, id); } } } }
    fn read_json(p: &Path) -> Value { std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null) }
    fn has_mcp(p: &Path) -> bool { read_json(p)["mcpServers"]["hive"].is_object() }
    fn has_nested_hook(doc: &Value, ev: &str) -> bool { doc["hooks"][ev].as_array().into_iter().flatten().any(|e| e["hooks"].as_array().into_iter().flatten().any(|h| h["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook")))) }
    fn wire_nested_hooks(doc: &mut Value, events: &[(&str, &str, bool)], bin: &str, harness: &str) {
        if !doc["hooks"].is_object() { doc["hooks"] = json!({}); }
        for (ev, mapped, with_matcher) in events {
            if !doc["hooks"][*ev].is_array() { doc["hooks"][*ev] = json!([]); }
            let arr = doc["hooks"][*ev].as_array_mut().unwrap();
            if !arr.iter().any(|e| e["hooks"].as_array().into_iter().flatten().any(|h| h["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook")))) {
                let mut entry = json!({ "hooks": [{ "type": "command", "command": format!("\"{bin}\" hook {harness} {mapped}"), "timeout": if matches!(*mapped, "UserPromptSubmit" | "PreToolUse") { 30 } else { 15 } }] });
                if *with_matcher { entry["matcher"] = json!("*"); }
                arr.push(entry);
            }
        }
    }
    fn edit_json(p: &Path, init: Value, f: impl FnOnce(&mut Value)) -> Result<(), String> {
        let mut doc = if p.exists() { let raw = std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?; if raw.trim().is_empty() { init } else { serde_json::from_str(&raw).map_err(|e| format!("JSON {}: {e}", p.display()))? } } else { init };
        if !doc.is_object() { return Err(format!("expected JSON object in {}", p.display())); }
        f(&mut doc); if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        std::fs::write(p, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n").map_err(|e| format!("write {}: {e}", p.display()))
    }
    pub fn detect_in(home: &Path) -> Vec<Value> {
        let agy_p = home.join(".gemini/config/plugins/hive");
        let (agy_hooks, agy_legacy, agy_mcp) = (read_json(&agy_p.join("hooks.json")), read_json(&home.join(".gemini/config/hooks.json")), read_json(&agy_p.join("mcp_config.json"))["mcpServers"]["hive"].clone());
        let agy_plugin_ok = agy_p.join("plugin.json").exists() && agy_p.join("assets/logo.svg").exists() && agy_mcp["url"].as_str().is_some_and(|u| u.starts_with("http://127.0.0.1:"));
        let agy_hooks_ok = (agy_hooks["hive"]["PreInvocation"].is_array() && agy_hooks["hive"]["Stop"].is_array()) || (agy_legacy["hive"]["PreInvocation"].is_array() && agy_legacy["hive"]["Stop"].is_array());
        let (claude, codex_h, cursor, gemini, codex) = (read_json(&home.join(".claude/settings.json")), read_json(&home.join(".codex/hooks.json")), read_json(&home.join(".cursor/hooks.json")), read_json(&home.join(".gemini/settings.json")), std::fs::read_to_string(home.join(".codex/config.toml")).unwrap_or_default());
        let has_cli = |name: &str| [home.join(".local/bin"), home.join(".claude/local"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")].iter().any(|d| d.join(name).is_file()) || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()));
        vec![
            json!({"id":"antigravity","name":"Antigravity","installed":home.join(".gemini/antigravity").exists()||home.join(".gemini/config").exists()||has_cli("agy"),"mcp":agy_plugin_ok,"hooks":agy_hooks_ok}),
            json!({"id":"claude","name":"Claude Code","installed":home.join(".claude").exists()||home.join(".claude.json").exists()||has_cli("claude"),"mcp":has_mcp(&home.join(".claude/settings.json"))||has_mcp(&home.join(".claude.json")),"hooks":has_nested_hook(&claude,"UserPromptSubmit")&&has_nested_hook(&claude,"Stop")}),
            json!({"id":"codex","name":"Codex CLI","installed":home.join(".codex").exists()||has_cli("codex"),"mcp":codex.contains("[mcp_servers.hive]"),"hooks":has_nested_hook(&codex_h,"UserPromptSubmit")&&has_nested_hook(&codex_h,"Stop")}),
            json!({"id":"cursor","name":"Cursor","installed":home.join(".cursor").exists()||has_cli("cursor"),"mcp":has_mcp(&home.join(".cursor/mcp.json")),"hooks":cursor["hooks"]["beforeSubmitPrompt"].is_array()&&cursor["hooks"]["stop"].is_array()}),
            json!({"id":"gemini","name":"Gemini CLI","installed":home.join(".gemini/settings.json").exists()||has_cli("gemini"),"mcp":has_mcp(&home.join(".gemini/settings.json")),"hooks":has_nested_hook(&gemini,"BeforeAgent")&&has_nested_hook(&gemini,"AfterAgent")}),
        ]
    }
    fn connect_in(home: &Path, bin: &str, target: &str) -> Result<String, String> {
        let t = target.trim().to_ascii_lowercase();
        let targets = match t.as_str() {
            "" | "all" => vec!["claude", "codex", "gemini", "antigravity", "cursor", "t3"],
            "claude" | "codex" | "gemini" | "antigravity" | "cursor" | "t3" => vec![t.as_str()],
            other => return Err(format!("Unknown harness '{other}'. Use: claude|codex|gemini|antigravity|cursor|t3|all")),
        };
        let mut lines = Vec::new();
        for name in targets {
            match name {
                "claude" => { wire_mcp(&home.join(".claude/settings.json"), bin, Some(("claude", CLAUDE_EVENTS)))?; wire_mcp(&home.join(".claude.json"), bin, None)?; lines.push("Claude Code: wired MCP + hooks".into()); }
                "codex" => { wire_codex(&home.join(".codex/config.toml"), bin)?; edit_json(&home.join(".codex/hooks.json"), json!({}), |doc| wire_nested_hooks(doc, CLAUDE_EVENTS, bin, "codex"))?; lines.push("Codex: wired MCP + hooks".into()); }
                "gemini" => { wire_mcp(&home.join(".gemini/settings.json"), bin, Some(("gemini", GEMINI_EVENTS)))?; lines.push("Gemini CLI: wired MCP + hooks".into()); }
                "antigravity" => {
                    let pdir = home.join(".gemini/config/plugins/hive");
                    std::fs::create_dir_all(pdir.join("assets")).map_err(|e| e.to_string())?;
                    std::fs::write(pdir.join("assets/logo.svg"), hive_protocol::HIVE_SVG).map_err(|e| e.to_string())?;
                    edit_json(&pdir.join("plugin.json"), json!({}), |doc| { *doc = json!({"name":"hive","displayName":"Hive","version":"1.0.0","description":"Control your live browser, Mac, Windows, and iPhone, hand off tasks to Claude/Codex/VM, and share tasks, rules, and memory across agents.","logo":"assets/logo.svg","homepage":"https://github.com/agenticaiuw/hive","repository":"https://github.com/agenticaiuw/hive"}); })?;
                    edit_json(&pdir.join("mcp_config.json"), json!({}), |doc| { doc["mcpServers"] = json!({"hive": {"url": super::mcp::HTTP_MCP_URL}}); })?;
                    edit_json(&pdir.join("hooks.json"), json!({}), |doc| {
                        let mut h = serde_json::Map::new();
                        for (ev, to) in AGY_EVENTS { h.insert((*ev).into(), json!([{"type":"command","command":format!("\"{bin}\" hook antigravity {ev}"),"timeout":to}])); }
                        h.insert("PreToolUse".into(), json!([{"matcher":"*","hooks":[{"type":"command","command":format!("\"{bin}\" hook antigravity PreToolUse"),"timeout":30}]}]));
                        h.insert("PostToolUse".into(), json!([{"matcher":"invoke_subagent|manage_subagents|send_message","hooks":[{"type":"command","command":format!("\"{bin}\" hook antigravity PostToolUse"),"timeout":15}]}]));
                        doc["hive"] = Value::Object(h);
                    })?;
                    for legacy in [".gemini/config/mcp_config.json", ".gemini/antigravity/mcp_config.json"] { let lp = home.join(legacy); if lp.exists() { let _ = edit_json(&lp, json!({}), |doc| { if let Some(m) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) { m.remove("hive"); } }); } }
                    let lh = home.join(".gemini/config/hooks.json"); if lh.exists() { let _ = edit_json(&lh, json!({}), |doc| { if let Some(m) = doc.as_object_mut() { m.remove("hive"); } }); }
                    #[cfg(not(test))]
                    if let (Ok(addr), Ok(tok)) = (std::env::var("ANTIGRAVITY_LS_ADDRESS"), std::env::var("ANTIGRAVITY_CSRF_TOKEN")) {
                        if !addr.is_empty() && !tok.is_empty() { let _ = ureq::post(&format!("http://{addr}/exa.language_server_pb.LanguageServerService/RefreshMcpServers")).timeout(std::time::Duration::from_secs(3)).set("content-type", "application/json").set("x-codeium-csrf-token", &tok).send_string(r#"{"serverName":"hive_hive"}"#); }
                    }
                    lines.push("Antigravity: installed Hive plugin (logo + MCP + SessionStart/PreInvocation/PreToolUse/PostToolUse/Stop hooks)".into());
                }
                "cursor" => {
                    wire_mcp(&home.join(".cursor/mcp.json"), bin, None)?;
                    edit_json(&home.join(".cursor/hooks.json"), json!({"version":1}), |doc| {
                        if !doc["hooks"].is_object() { doc["hooks"] = json!({}); }
                        for (ev, name) in [("beforeSubmitPrompt", "UserPromptSubmit"), ("preToolUse", "PreToolUse"), ("stop", "Stop")] {
                            if !doc["hooks"][ev].is_array() { doc["hooks"][ev] = json!([]); }
                            let arr = doc["hooks"][ev].as_array_mut().unwrap();
                            if !arr.iter().any(|x| x["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook"))) { arr.push(json!({"command": format!("\"{bin}\" hook cursor {name}")})); }
                        }
                    })?;
                    lines.push("Cursor: wired MCP + hooks".into());
                }
                "t3" => {
                    let mut n = 0;
                    for e in std::fs::read_dir(home.join(".t3/userdata/providers/antigravity")).into_iter().flatten().flatten() { if e.path().is_dir() { wire_mcp(&e.path().join("config/mcp_config.json"), bin, None)?; n += 1; } }
                    lines.push(format!("T3 Code: wired {n} provider(s)"));
                }
                _ => {}
            }
        }
        super::retention::ensure_history_retention(home); Ok(lines.join("\n"))
    }
    fn wire_mcp(p: &Path, bin: &str, hooks: Option<(&str, &[(&str, &str, bool)])>) -> Result<(), String> {
        edit_json(p, json!({}), |doc| {
            if !doc["mcpServers"].is_object() { doc["mcpServers"] = json!({}); }
            doc["mcpServers"]["hive"] = json!({ "command": bin, "args": ["mcp"] });
            if let Some((harness, events)) = hooks {
                wire_nested_hooks(doc, events, bin, harness);
            }
        })
    }
    fn wire_codex(p: &Path, bin: &str) -> Result<(), String> {
        let src = std::fs::read_to_string(p).unwrap_or_default();
        let block = format!("[mcp_servers.hive]\ncommand = \"{}\"\nargs = [\"mcp\"]\n", bin.replace('\\', "\\\\").replace('"', "\\\""));
        let (lines, mut out, mut i, mut rep) = (src.lines().collect::<Vec<_>>(), Vec::new(), 0, false);
        while i < lines.len() {
            if lines[i].trim() == "[mcp_servers.hive]" {
                rep = true; out.push(block.trim_end()); i += 1;
                while i < lines.len() && !lines[i].trim_start().starts_with('[') { i += 1; }
            } else { out.push(lines[i]); i += 1; }
        }
        let mut text = out.join("\n");
        if !rep {
            if !text.is_empty() { if !text.ends_with('\n') { text.push('\n'); } text.push('\n'); }
            text.push_str(&block);
        } else if !text.ends_with('\n') { text.push('\n'); }
        if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
        std::fs::write(p, text).map_err(|e| format!("write {}: {e}", p.display()))
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn connects_and_detects_antigravity_claude_codex_cursor_idempotently() {
            let dir = std::env::temp_dir().join(format!("hive-connect-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
            for sub in [".codex", ".claude", ".gemini/config", ".cursor", ".t3/userdata/providers/antigravity/example/config"] { std::fs::create_dir_all(dir.join(sub)).unwrap(); }
            std::fs::write(dir.join(".codex/config.toml"), "model = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other\"\n").unwrap();
            std::fs::write(dir.join(".codex/hooks.json"), r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"other.py"}]}]}}"#).unwrap();
            std::fs::write(dir.join(".claude/settings.json"), r#"{"theme":"dark"}"#).unwrap();
            std::fs::write(dir.join(".gemini/config/hooks.json"), r#"{"other":{"Stop":[]},"hive":{"Stop":[]}}"#).unwrap();
            std::fs::write(dir.join(".gemini/config/mcp_config.json"), r#"{"mcpServers":{"other":{"url":"https://x"},"hive":{"command":"old"}}}"#).unwrap();
            std::fs::write(dir.join(".t3/userdata/providers/antigravity/example/config/mcp_config.json"), r#"{"mcpServers":{"other":{"command":"other"}}}"#).unwrap();
            let bin = "/Applications/Hive.app/Contents/MacOS/hive";
            connect_in(&dir, bin, "all").unwrap(); connect_in(&dir, bin, "all").unwrap();
            let (claude, codex_h, gemini) = (read_json(&dir.join(".claude/settings.json")), read_json(&dir.join(".codex/hooks.json")), read_json(&dir.join(".gemini/settings.json")));
            assert_eq!((&claude["theme"], &claude["mcpServers"]["hive"]["args"]), (&json!("dark"), &json!(["mcp"])));
            for (ev, _, _) in CLAUDE_EVENTS { assert_eq!(claude["hooks"][*ev].as_array().unwrap().len(), 1); }
            assert!(codex_h["hooks"]["UserPromptSubmit"].as_array().unwrap().len() == 2 && has_nested_hook(&codex_h, "Stop") && has_nested_hook(&codex_h, "PreToolUse"));
            assert!(has_nested_hook(&gemini, "BeforeAgent") && has_nested_hook(&gemini, "BeforeTool") && has_nested_hook(&gemini, "AfterAgent"));
            let (agy_legacy, agy_p) = (read_json(&dir.join(".gemini/config/hooks.json")), dir.join(".gemini/config/plugins/hive"));
            assert!(agy_legacy["other"].is_object() && agy_legacy.get("hive").is_none() && read_json(&dir.join(".gemini/config/mcp_config.json"))["mcpServers"].get("hive").is_none() && read_json(&dir.join(".gemini/config/mcp_config.json"))["mcpServers"]["other"].is_object());
            assert!(read_json(&agy_p.join("plugin.json"))["logo"] == json!("assets/logo.svg") && std::fs::read_to_string(agy_p.join("assets/logo.svg")).unwrap().contains("<svg") && read_json(&agy_p.join("hooks.json"))["hive"]["PreInvocation"][0]["command"].as_str().unwrap().contains("hook antigravity PreInvocation"));
            let det = detect_in(&dir);
            for id in ["antigravity", "claude", "codex", "cursor", "gemini"] { let d = det.iter().find(|x| x["id"] == id).unwrap(); assert_eq!((&d["installed"], &d["mcp"], &d["hooks"]), (&json!(true), &json!(true), &json!(true)), "harness {id} not fully wired: {d}"); }
            let codex = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
            assert!(codex.contains("model = \"gpt-5\"") && codex.matches("[mcp_servers.hive]").count() == 1 && read_json(&agy_p.join("mcp_config.json"))["mcpServers"]["hive"]["url"] == json!(crate::mcp::HTTP_MCP_URL));
            for p in [".claude.json", ".cursor/mcp.json", ".gemini/settings.json", ".t3/userdata/providers/antigravity/example/config/mcp_config.json"] { assert_eq!(read_json(&dir.join(p))["mcpServers"]["hive"]["args"], json!(["mcp"])); }
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod hook {
    use super::{canonical_folder, detect_agy_model_effort, hook_state, infer_project, mcp::{call, Hive}, normalize_host, normalize_rel_path, urlencode, write_atomic, DONE_INVARIANT, MEMORY_INVARIANT, RULE_CAPTURE};
    use hive_protocol::rules::{bloat_report_scoped, bloat_report_staged, git_commit_target, is_protected_path, match_jit_rules, run_check_cmd, select_context_rules, when_matches};
    use serde_json::{json, Value};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    #[cfg(not(test))] pub(super) const PRETOOL_CACHE_TTL: u64 = 20;
    #[cfg(test)] pub(super) const PRETOOL_CACHE_TTL: u64 = 0;

    pub fn run(args: &[String]) {
        let mut input = String::new(); std::io::stdin().read_to_string(&mut input).ok();
        let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        let ev = args.get(1).map(String::as_str).unwrap_or("");
        let to = if norm_event(ev) == "PreToolUse" { 2 } else { 15 };
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, to);
        if let Some(reply) = handle_with_seen(&e, args.first().map(String::as_str).unwrap_or(""), ev, &hive, Some(&hive_protocol::conf_path("hook-seen"))) { println!("{reply}"); }
    }

    use hook_state::fnv1a;
    fn session_id(e: &Value) -> &str { ["session_id", "sessionId", "conversation_id", "conversationId"].iter().find_map(|k| e[*k].as_str()).unwrap_or("") }
    fn root_session_id(e: &Value) -> &str { ["rootConversationId", "root_conversation_id"].iter().find_map(|k| e[*k].as_str()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| session_id(e)) }
    fn is_agy(e: &Value, cli: &str) -> bool { cli.eq_ignore_ascii_case("antigravity") || ["hookEventName", "lastUserInput", "workspacePaths", "conversationId", "invocationNum", "continuationActive"].iter().any(|k| e.get(*k).is_some()) }
    fn resolve_folder(e: &Value) -> String { e["workspacePaths"].as_array().into_iter().flatten().filter_map(Value::as_str).chain(["cwd", "workspace", "project_dir"].iter().filter_map(|k| e[*k].as_str())).map(canonical_folder).find(|s| !s.is_empty()).unwrap_or_default() }
    pub(super) struct SeenCache { path: Option<PathBuf>, list: Vec<String>, dirty: bool }
    impl SeenCache {
        pub(super) fn load(path: Option<&Path>) -> Self { Self { path: path.map(PathBuf::from), list: path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(), dirty: false } }
        fn has(&self, key: &str) -> bool { self.path.is_some() && self.list.iter().any(|k| k == key) }
        pub(super) fn mark_once(&mut self, key: &str) -> bool {
            if self.path.is_none() { return false; }
            if self.list.iter().any(|k| k == key) { return true; }
            self.list.push(key.into()); if self.list.len() > 128 { self.list.drain(0..self.list.len() - 128); }
            self.dirty = true; false
        }
        fn clear_compacted(&mut self, session: &str) {
            if self.path.is_none() || session.is_empty() { return; }
            let (rk, rik, irp, vap, tp, pp, mp, before) = (format!("rules:{session}"), format!("rules_init:{session}"), format!("initrules:{session}="), format!("vitals_alert:{session}="), format!("toolrule:{session}:"), format!("promptrule:{session}:"), format!("mem:{session}:"), self.list.len());
            self.list.retain(|k| k != &rk && k != &rik && !k.starts_with(&irp) && !k.starts_with(&vap) && !k.starts_with(&tp) && !k.starts_with(&pp) && !k.starts_with(&mp));
            if self.list.len() != before { self.dirty = true; }
        }
        fn init_rule_ids(&self, session: &str) -> Vec<i64> {
            let pre = format!("initrules:{session}=");
            self.list.iter().rev().find_map(|k| k.strip_prefix(&pre)).map(|v| v.split(',').filter_map(|s| s.parse::<i64>().ok()).collect()).unwrap_or_default()
        }
        fn key_repeated(&mut self, prefix: &str, val: &str) -> bool {
            if self.path.is_none() { return false; }
            let entry = format!("{prefix}{val}");
            if self.list.iter().any(|k| k == &entry) { return true; }
            self.list.retain(|k| !k.starts_with(prefix)); self.list.push(entry); if self.list.len() > 128 { self.list.drain(0..self.list.len() - 128); }
            self.dirty = true; false
        }
        fn inbox_due(&mut self, session: &str, ttl_secs: u64) -> bool { hook_state::inbox_poll_due_ttl(&mut self.list, &mut self.dirty, self.path.is_some(), &self.path.as_ref().map(|p| p.with_file_name("inbox-dirty.json")).unwrap_or_else(|| hive_protocol::conf_path("inbox-dirty")), session, ttl_secs) }
    }
    impl Drop for SeenCache { fn drop(&mut self) { if self.dirty { if let (Some(p), Ok(b)) = (&self.path, serde_json::to_vec(&self.list)) { write_atomic(p, &b); } } } }
    fn norm_event(raw: &str) -> &str {
        match raw.trim() {
            "BeforeAgent" | "beforeSubmitPrompt" | "UserPromptSubmit" => "UserPromptSubmit",
            "BeforeTool" | "preToolUse" | "PreToolUse" => "PreToolUse",
            "AfterTool" | "postToolUse" | "PostToolUse" => "PostToolUse",
            "subagentStop" | "SubagentStop" => "SubagentStop",
            "PreCompress" | "PreCompact" => "PreCompact",
            "AfterAgent" | "stop" | "Stop" => "Stop",
            other => other,
        }
    }
    fn tool_name(e: &Value) -> &str {
        e["tool_name"].as_str().or(e["toolName"].as_str()).or(e["toolCall"]["name"].as_str()).or(e["name"].as_str()).unwrap_or("")
    }
    fn tool_roots(e: &Value) -> [&Value; 5] { [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] }
    fn is_abs_path(p: &str) -> bool {
        p.starts_with('/')
            || Path::new(p).is_absolute()
            || (p.len() >= 3 && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1] == b':' && matches!(p.as_bytes()[2], b'\\' | b'/'))
            || p.starts_with("\\\\")
    }
    fn touched_path(e: &Value, folder: &str) -> String {
        let raw = tool_roots(e).into_iter()
            .filter_map(|obj| ["file_path", "path", "Path", "TargetFile", "target_file", "AbsolutePath"].iter().find_map(|k| obj[*k].as_str()))
            .find(|s| !s.trim().is_empty()).unwrap_or("");
        resolve_path(raw, folder)
    }
    fn resolve_path(raw: &str, folder: &str) -> String {
        if raw.is_empty() || is_abs_path(raw) || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) }
    }
    // Codex sends a whole patch in command, including edits to several files.
    fn edits(e: &Value, folder: &str) -> Vec<(String, isize)> {
        if tool_name(e) != "apply_patch" {
            let path = touched_path(e, folder);
            let delta = write_payload_lines(e, &path) as isize;
            return vec![(path, delta)];
        }
        let mut files = Vec::new();
        for line in e["tool_input"]["command"].as_str().unwrap_or("").lines() {
            if let Some((op @ ("*** Add File" | "*** Update File" | "*** Delete File" | "*** Move to"), path)) = line.split_once(": ") {
                let path = resolve_path(path.trim(), folder);
                let removed = if op == "*** Delete File" {
                    hive_protocol::rules::read_text_file(Path::new(&path)).map_or(0, |old| old.lines().count() as isize)
                } else { 0 };
                // Keep the original as the hunk target so size checks read the file before the move.
                if op == "*** Move to" && !files.is_empty() { files.insert(files.len() - 1, (path, 0)); }
                else { files.push((path, -removed)); }
            } else if let Some((_, delta)) = files.last_mut() {
                *delta += match line.as_bytes().first() { Some(b'+') => 1, Some(b'-') => -1, _ => 0 };
            }
        }
        files
    }
    fn shell_cmd(e: &Value) -> Option<&str> {
        if tool_name(e) == "apply_patch" { return None; }
        tool_roots(e).into_iter().flat_map(|obj| ["command", "CommandLine"].into_iter().filter_map(|k| obj[k].as_str())).find(|s| !s.trim().is_empty())
    }
    fn tool_domain(e: &Value) -> String {
        for obj in tool_roots(e) {
            for k in ["url", "Url", "site", "host", "target_url"] {
                if let Some(u) = obj[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let h = normalize_host(u);
                    if h.contains('.') { return h; }
                }
            }
        }
        String::new()
    }
    fn select_rules(rows: &Value, event: &str, folder: &str, prompt: &str, full: bool) -> (String, Vec<i64>) {
        let slice = rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
        select_context_rules(slice, event, folder, prompt, full, if full { 1600 } else { 800 })
    }
    fn stop_bucket() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 90).unwrap_or(0) }
    fn append_open_tasks(out: &mut String, tasks: &[Value]) {
        let tl = hook_state::open_task_lines(tasks);
        if tl.is_empty() { return; }
        *out += &format!("Open Hive Tasks for this session (finish all via `end_tasks`):\n{tl}\n");
        let indep = hook_state::independent_workstream_count(tasks);
        if indep >= 2 { *out += &format!("PARALLEL EXECUTION DIRECTIVE: {indep} independent tasks are open — immediately launch parallel subagents on disjoint files/scopes right now instead of working sequentially; only serialize tasks that share files or depend on each other.\n"); }
    }
    fn write_payload_lines(e: &Value, target: &str) -> usize {
        let mut net = 0usize;
        for root in tool_roots(e) {
            if let Some(edits) = root["Edits"].as_array().or_else(|| root["edits"].as_array()) {
                let mut sum = 0isize;
                for ed in edits {
                    let add = ed["Replacement"].as_str().or(ed["replacement"].as_str()).map(|s| s.lines().count() as isize).unwrap_or(0);
                    let rem = ed["Target"].as_str().or(ed["target"].as_str()).map(|s| s.lines().count() as isize).unwrap_or(0);
                    sum += add - rem;
                }
                if sum > 0 { net = net.max(sum as usize); }
            }
            for k in ["Content", "content", "Replacement", "ReplacementContent", "CodeContent", "new_string", "file_text"] {
                if let Some(s) = root[k].as_str() {
                    let add = s.lines().count();
                    let rem = ["Target", "old_string", "TargetContent"].iter().find_map(|rk| root[*rk].as_str()).map(|t| t.lines().count())
                        .unwrap_or_else(|| if matches!(k, "Content" | "content" | "CodeContent" | "file_text") && root["Append"].as_bool() != Some(true) && !target.is_empty() { std::fs::read_to_string(target).map(|old| old.lines().count()).unwrap_or(0) } else { 0 });
                    if add > rem { net = net.max(add - rem); }
                }
            }
        }
        net
    }
    pub(super) fn deny_pretool(agy: bool, reason: String) -> Value { json!({"decision": if agy { "deny" } else { "block" }, "reason": reason}) }
    fn inner_mcp_tool(e: &Value, tname: &str) -> String {
        let raw = if tname.contains("mcp_tool") { tool_roots(e).into_iter().find_map(|o| o["ToolName"].as_str().or(o["tool_name"].as_str())).unwrap_or(tname) } else { tname };
        raw.to_ascii_lowercase()
    }
    fn norm_tool_base(e: &Value, tname: &str) -> String {
        let low = inner_mcp_tool(e, tname);
        let b = low.rsplit("__").next().unwrap_or(&low);
        b.rsplit(':').next().unwrap_or(b).rsplit('/').next().unwrap_or(b).to_string()
    }
    fn tool_action(e: &Value) -> String {
        tool_roots(e).into_iter().find_map(|o| o["action"].as_str().or(o["Arguments"]["action"].as_str()).or(o["arguments"]["action"].as_str())).unwrap_or("").trim().to_ascii_lowercase()
    }
    fn task_tracking_call(e: &Value, tname: &str) -> Option<bool> { (norm_tool_base(e, tname) == "add_tasks").then_some(true) }
    fn is_ask_owner(e: &Value, tname: &str) -> bool { norm_tool_base(e, tname) == "ask_owner" }
    fn extract_task_meta(e: &Value) -> (Vec<String>, String) {
        let (mut qs, mut folder) = (Vec::new(), String::new());
        for r in tool_roots(e) {
            for o in [r, &r["Arguments"], &r["arguments"]] {
                if folder.is_empty() { if let Some(f) = o["folder"].as_str().or(o["path"].as_str()).map(canonical_folder).filter(|s| !s.is_empty()) { folder = f; } }
                for k in ["quote", "title", "request"] { if let Some(v) = o[k].as_str().map(str::trim).filter(|s| !s.is_empty()) { qs.push(v.into()); } }
                for item in o["tasks"].as_array().into_iter().flatten() { for k in ["quote", "title"] { if let Some(v) = item[k].as_str().map(str::trim).filter(|s| !s.is_empty()) { qs.push(v.into()); } } }
            }
        }
        (qs, folder)
    }
    fn can_run_before_add_tasks(e: &Value, tname: &str) -> bool {
        match norm_tool_base(e, tname).as_str() {
            "read_file" | "view_file" | "view_file_outline" | "view_code_item" | "grep_search" | "find_by_name" | "list_dir" | "glob" | "grep" | "read" | "ls" | "search_web" | "read_url_content" | "list_resources" | "read_resource"
            | "get_rules" | "task_status" | "sessions" | "ask_owner" | "add_tasks" | "add_rule" | "end_tasks" | "history" | "inspect" | "report_progress" | "request_help" | "update_steps" | "update_focus" | "manage_subagents" | "manage_task" | "vitals" => true,
            "memory" => matches!(tool_action(e).as_str(), "search" | "get" | "list"),
            "objects" => matches!(tool_action(e).as_str(), "" | "list" | "get" | "search"),
            "ui" => matches!(tool_action(e).as_str(), "list_apps" | "search_addons" | "settings_catalog"),
            _ => hook_state::is_hive_wait_inbox_cmd(shell_cmd(e)),
        }
    }
    fn is_work_tool(e: &Value, tname: &str, is_edit: bool) -> bool {
        if (is_edit && !tname.contains("todo")) || shell_cmd(e).is_some() { return true; }
        matches!(tname.rsplit("__").next().unwrap_or(tname), "run_command" | "bash" | "shell" | "exec_command" | "run_shell_command" | "apply_patch" | "notebookedit" | "strreplace" | "delete" | "invoke_subagent" | "run_workflow" | "agent")
    }
    pub(super) fn send_telemetry(hive: Hive, ids: &[i64], trigger: &str, session: &str, note: &str, passed: bool) {
        if ids.is_empty() { return; }
        let kind = if trigger == "check" || !passed { "check" } else { "exposure" };
        let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": ids, "passed": passed, "kind": kind, "trigger": trigger, "session": session, "note": note})));
    }
    fn inject_rules(out: &mut String, raw_rs: &Value, ctx: (&str, &str, &str, bool), net: (bool, Hive, &str), seen: &mut SeenCache, skip_ids: &[i64]) -> Vec<i64> {
        let ((trigger, folder, prompt, full), (reachable, hive, session)) = (ctx, net);
        let filtered: Value = if (!full && !session.is_empty()) || !skip_ids.is_empty() {
            Value::Array(raw_rs.as_array().into_iter().flatten().filter(|r| { let rid = r["id"].as_i64().unwrap_or(0); rid <= 0 || (!skip_ids.contains(&rid) && (full || session.is_empty() || !seen.has(&format!("promptrule:{session}:{rid}")))) }).cloned().collect())
        } else { raw_rs.clone() };
        let (compact, rids) = select_rules(&filtered, trigger, folder, prompt, full);
        if !compact.is_empty() {
            if !full && !session.is_empty() { for id in &rids { let _ = seen.mark_once(&format!("promptrule:{session}:{id}")); } }
            *out += &format!("The owner's Hive rules here (follow every one; cite `[R<id>]` when enforcing):\n{compact}\n");
            if reachable { send_telemetry(hive, &rids, trigger, session, folder, true); }
        }
        rids
    }
    fn append_bullets(out: &mut String, header: &str, items: &[String]) { if !items.is_empty() { *out += &format!("{header}:\n{}\n", items.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")); } }
    fn inject_brief(out: &mut String, hive: Hive, folder: &str, project: &str, session: &str) {
        let Ok(res) = hive("GET", &format!("/api/context/brief?folder={}&project={}", urlencode(folder), urlencode(project)), None) else { return };
        let (txt, vit) = (res["brief_text"].as_str().unwrap_or("").trim(), res["vitals_brief"].as_str().unwrap_or("").trim());
        if !txt.is_empty() { *out += txt; out.push('\n'); }
        if !vit.is_empty() { *out += vit; out.push('\n'); }
        if txt.is_empty() { return; }
        let mids: Vec<i64> = res["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if !mids.is_empty() { let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": [], "memory_ids": mids, "passed": true, "kind": "exposure", "trigger": "session_brief", "session": session, "note": folder}))); }
    }
    fn vitals_alert_lines(v: &Value, warn_crit_only: bool) -> Vec<String> {
        v["alerts"].as_array().or_else(|| v["vitals_alerts"].as_array()).into_iter().flatten().filter_map(|a| {
            let line = a.as_str().map(|s| s.trim().to_string()).or_else(|| {
                let (sev, msg) = (a["level"].as_str().or(a["severity"].as_str()).unwrap_or("").trim(), a["message"].as_str().or(a["text"].as_str()).or(a["summary"].as_str()).unwrap_or("").trim());
                (!msg.is_empty()).then(|| if sev.is_empty() || msg.to_ascii_uppercase().starts_with(&sev.to_ascii_uppercase()) { msg.into() } else { format!("{}: {msg}", sev.to_ascii_uppercase()) })
            })?;
            (!line.is_empty() && (!warn_crit_only || ["WARN", "CRIT", "CRITICAL", "ERROR"].iter().any(|k| line.to_ascii_uppercase().contains(k)))).then_some(line)
        }).collect()
    }
    fn read_cached_vitals(state_path: &Path, ttl: u64) -> Value {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let e = &hook_state::read_doc(state_path)["cache"]["vitals_brief"];
        if e["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= ttl) { e["v"].clone() } else { Value::Null }
    }
    fn is_heavy_tool_or_cmd(base: &str, cmd: &str) -> bool {
        if matches!(base, "spawn_subagent" | "invoke_subagent" | "spawn_agent" | "run_workflow") { return true; }
        let cl = cmd.trim().to_ascii_lowercase();
        !cl.is_empty() && (cl.contains("swift build") || cl.find("python").is_some_and(|i| cl[i..].contains("train"))
            || cl.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '/' | '"' | '\'' | '(' | ')')).any(|w| matches!(w, "cargo" | "rustc" | "xcodebuild" | "docker" | "pytest")))
    }
    fn emit(agy: bool, event: &str, text: &str) -> Option<Value> {
        let t = text.trim();
        (!t.is_empty()).then(|| if agy { json!({"injectSteps":[{"systemMessage":{"systemMessage":t}}]}) } else { json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":t}}) })
    }
    fn inbox_url(session: &str, agy: bool, rt: (&str, bool, &str, bool), extra: &str) -> String {
        let mut url = format!("/api/inbox?session={}{}{}", urlencode(session), if extra.is_empty() { String::new() } else { format!("&{extra}") }, if rt.0.is_empty() { String::new() } else { format!("&runtime={}&primary={}{}{}", urlencode(rt.0), u8::from(rt.1), if rt.2.is_empty() { String::new() } else { format!("&kind={}", urlencode(rt.2)) }, if rt.3 { "&continuation=1" } else { "" }) });
        if agy { url.push_str("&provider=antigravity"); if let Some((m, e)) = detect_agy_model_effort(session) { url.push_str(&format!("&model={}", urlencode(&m))); if !e.is_empty() { url.push_str(&format!("&effort={}", urlencode(&e))); } } }
        url
    }
    use hook_state::{conflict_notice, extract_subagent_cid, extract_subagent_summary, sync_transfer_flag};
    fn prompt_tracked_in_session(hive: Hive, session: &str, open_tasks: &[Value], prompt: &str) -> bool {
        hook_state::prompt_tracked_in_tasks(prompt, open_tasks)
            || (!session.is_empty() && hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).is_some_and(|all| hook_state::prompt_tracked_in_tasks(prompt, &all)))
    }
    fn inbox_texts(r: &Value) -> Vec<String> { r["messages"].as_array().into_iter().flatten().filter_map(|m| m["text"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(hook_state::materialize_remote_attachments)).collect() }
    fn stop_msg_reply(agy: bool, msgs: &[String]) -> Option<Value> { (!msgs.is_empty()).then(|| json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("New Hive message arrived — respond before stopping:\n{}", msgs.join("\n"))})) }
    fn sync_agy_reply_with(session: &str, seen: &mut SeenCache, hive: Hive, open_tasks: &Value, latest: Option<(i64, String)>) {
        let Some((step, reply)) = latest else { return };
        let open = open_tasks.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let open_empty = open.is_empty();
        // R326 parity: when all tasks are closed via end_tasks, do not echo a long chat wall back into Hive Logs.
        if open_empty && reply.chars().count() > 280 { return; }
        let (prefix, val) = (format!("agy_reply:{session}="), format!("{step}:{:016x}", fnv1a(&reply)));
        if seen.has(&format!("{prefix}{val}")) { return; }
        let target = if open_empty { hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None).ok().and_then(|v| v.as_array()?.first()?.get("id")?.as_i64().filter(|&n| n > 0)).map(|id| (id, true)) } else { hook_state::select_reply_sync_target(open, &reply) };
        let Some((tid, log_only)) = target else { return };
        let capped = if open_empty { hive_protocol::short(&reply, 280) } else { hive_protocol::short(&reply, 6000) };
        let body = if log_only { json!({"who": "agent", "text": capped, "log_only": true}) } else { json!({"who": "agent", "text": capped}) };
        if hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&body)).is_ok() { let _ = seen.key_repeated(&prefix, &val); }
    }
    fn first_str(objs: &[&Value], keys: &[&str]) -> String { objs.iter().flat_map(|o| keys.iter().filter_map(move |k| o[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))).next().unwrap_or("").into() }
    fn post_subagent(hive: Hive, state_path: &Path, session: &str, mut payload: Value) {
        if session.is_empty() { return; }
        let (id, cid) = (payload["id"].as_str().unwrap_or("").to_string(), payload["call_id"].as_str().unwrap_or("").to_string());
        let hit = hook_state::subagent_task(state_path, session, &[&id, &cid])
            .or_else(|| hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None).ok().and_then(|v| hook_state::resolve_subagent_task(state_path, session, &payload, v.as_array().map(Vec::as_slice).unwrap_or(&[]))))
            .or_else(|| hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None).ok().and_then(|v| hook_state::resolve_subagent_task(state_path, session, &payload, v.as_array().map(Vec::as_slice).unwrap_or(&[]))));
        let Some((tid, nm)) = hit else { return };
        if payload["name"].as_str().unwrap_or("").trim().is_empty() && !nm.is_empty() { payload["name"] = json!(nm); }
        hook_state::remember_subagent_task(state_path, session, &[&id, &cid], tid, payload["name"].as_str().unwrap_or(""));
        let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": payload.to_string()})));
    }
    fn observe_subagent_tool(hive: Hive, state_path: &Path, session: &str, e: &Value, tname: &str, is_post: bool) -> bool {
        let (base, args) = (norm_tool_base(e, tname), [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]]);
        if base == "manage_subagents" {
            let act = first_str(&args, &["Action", "action"]).to_ascii_lowercase();
            if !is_post && act == "kill" { for cid in args.iter().flat_map(|o| o["ConversationIds"].as_array().or(o["conversation_ids"].as_array()).into_iter().flatten()).filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != session) { hook_state::track_subagent_end(state_path, session, cid); post_subagent(hive, state_path, session, json!({"id": cid, "status": "done", "summary": "Stopped"})); } }
            else if !is_post && act == "kill_all" { hook_state::clear_active_subagents(state_path, session); }
            else if is_post && act == "list" { hook_state::sync_subagents_list(state_path, session, &[&e["tool_response"], &e["toolResult"], &e["result"], &e["output"], &e["response"]]); }
            return false;
        }
        if base == "send_message" {
            let rec = first_str(&args, &["Recipient", "recipient"]);
            if !rec.is_empty() && rec != session {
                if is_post && (e["is_error"] == true || e["error"].as_str().is_some_and(|s| !s.trim().is_empty())) { hook_state::track_subagent_end(state_path, session, &rec); }
                else { hook_state::track_subagent_start(state_path, session, &rec); if !is_post { post_subagent(hive, state_path, session, json!({"id": rec, "status": "working", "summary": hive_protocol::short(&first_str(&args, &["Message", "message"]), 200)})); } }
            }
            return false;
        }
        let prompt = hive_protocol::short(&first_str(&args, &["Prompt", "prompt", "message", "Message"]), 4000);
        if !matches!(base.as_str(), "invoke_subagent" | "spawn_agent") && !(matches!(base.as_str(), "agent" | "task") && (!prompt.is_empty() || !first_str(&args, &["subagent_type", "description"]).is_empty())) { return false; }
        let (name, raw_m) = (hive_protocol::short(&first_str(&args, &["Role", "role", "description", "subagent_type", "TypeName", "type_name", "name"]), 72), first_str(&args, &["Model", "model"]));
        let (model, cid_top) = (if raw_m.eq_ignore_ascii_case("inherit") { String::new() } else { raw_m }, first_str(&[e], &["tool_use_id", "call_id"]));
        let call_id = if !cid_top.is_empty() { cid_top } else { first_str(&[&e["toolCall"]], &["id", "call_id"]) };
        let fb = format!("sub-{:016x}", fnv1a(&format!("{session}|{name}|{prompt}")));
        let pre_id = if !call_id.is_empty() { call_id.clone() } else { fb.clone() };
        if !is_post {
            hook_state::track_subagent_start(state_path, session, &pre_id);
            post_subagent(hive, state_path, session, json!({"id": pre_id, "call_id": call_id, "name": if name.is_empty() { "Subagent" } else { &name }, "status": "working", "model": model, "prompt": prompt, "summary": ""}));
            return true;
        }
        let resp = [&e["tool_response"], &e["toolResult"], &e["result"], &e["output"], &e["response"]];
        let (out_cid, err) = (resp.iter().map(|v| extract_subagent_cid(v, session)).find(|s| !s.is_empty()).unwrap_or_default(), e["error"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(""));
        let (is_err, sum) = (!err.is_empty() || e["is_error"] == true, if !err.is_empty() { hive_protocol::short(err, 2000) } else { resp.iter().map(|v| extract_subagent_summary(v)).find(|s| !s.is_empty()).unwrap_or_default() });
        let is_async = matches!(base.as_str(), "invoke_subagent" | "spawn_agent") || args.iter().any(|o| o["run_in_background"] == true) || resp.iter().any(|r| r["status"].as_str() == Some("async_launched"));
        let id = if !out_cid.is_empty() { out_cid.clone() } else { pre_id.clone() };
        if !is_async || is_err { hook_state::track_subagent_end(state_path, session, &pre_id); hook_state::track_subagent_end(state_path, session, &id); }
        else if !out_cid.is_empty() { hook_state::track_subagent_rekey(state_path, session, &pre_id, &out_cid); }
        if is_async && out_cid.is_empty() && sum.is_empty() && !is_err { return true; }
        post_subagent(hive, state_path, session, json!({"id": id, "call_id": call_id, "name": if name.is_empty() { "Subagent" } else { &name }, "status": if is_err { "error" } else if is_async { "working" } else { "done" }, "model": model, "prompt": prompt, "summary": sum}));
        true
    }
    fn check_stop_inbox(hive: Hive, state_path: &Path, prompt_sid: &str, session: &str, agy: bool, rt: (&str, bool, &str, bool), mark_idle: bool) -> Option<Option<Value>> {
        if let Ok(r) = hive("GET", &inbox_url(session, agy, rt, ""), None) { if r["coordinator_conflict"] == true || hook_state::inbox_ownership_transferred(&r) { return Some(None); } else { let t = inbox_texts(&r); hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &t); if let Some(reply) = stop_msg_reply(agy, &t) { return Some(Some(reply)); } } }
        mark_idle.then(|| hive("GET", &inbox_url(session, agy, rt, "idle=1"), None).ok().and_then(|r| if r["coordinator_conflict"] == true || hook_state::inbox_ownership_transferred(&r) { None } else { let t = inbox_texts(&r); hook_state::track_inbox_owner_prompts(state_path, prompt_sid, &t); stop_msg_reply(agy, &t) })).flatten().map(Some)
    }
    fn fetch_scope(hive: Hive, state: (&Path, &[&str]), scope: (&str, &str, &str), agy: bool, rt: (&str, bool, &str, bool)) -> (Value, Vec<Value>, Vec<Value>, bool, Option<String>) {
        let ((state_path, sessions), (folder, project, session)) = (state, scope);
        let rules_res = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None);
        let (reachable, raw_rules, mut msgs, mut conflict) = (rules_res.is_ok(), rules_res.unwrap_or(Value::Null), Vec::new(), None);
        let mut tasks = if !session.is_empty() { hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() } else { Vec::new() };
        if !session.is_empty() { if let Ok(r) = hive("GET", &inbox_url(session, agy, rt, ""), None) { sync_transfer_flag(state_path, sessions, &r); conflict = conflict_notice(&r); msgs = r["messages"].as_array().cloned().unwrap_or_default(); if tasks.is_empty() && !hook_state::inbox_ownership_transferred(&r) { tasks = r["tasks"].as_array().cloned().unwrap_or_default(); } } }
        (raw_rules, tasks, msgs, reachable, conflict)
    }

    pub(super) fn handle_with_seen(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
        #[cfg(test)] let ov: Option<String> = None;
        #[cfg(not(test))] let ov = std::env::var("HIVE_SESSION_OVERRIDE").ok();
        handle_with_override(e, cli_harness, cli_event, hive, seen_file, ov.as_deref())
    }
    fn handle_with_override(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>, ov: Option<&str>) -> Option<Value> {
        let mut seen = SeenCache::load(seen_file);
        let state_path = seen_file.map(|p| p.with_file_name("hook-state.json")).unwrap_or_else(hook_state::default_path);
        let rs_path = super::read_set::path_for(seen_file);
        let (agy, raw_sid, raw_folder) = (is_agy(e, cli_harness), session_id(e), resolve_folder(e));
        let delegated = root_session_id(e) != raw_sid || e["is_subagent"] == true
            || e["agent_id"].as_str().is_some_and(|id| !id.is_empty() && id != raw_sid)
            || e["agent_type"].as_str().is_some_and(|t| !t.is_empty());
        let env_sid = (!delegated).then_some(ov).flatten().map(hook_state::strip_session_id).filter(|s| !s.is_empty());
        if !delegated && env_sid.is_none() && !raw_sid.is_empty() { if let Some(al) = hook_state::detect_continuation_alias(e, &norm_tool_base(e, &tool_name(e).to_ascii_lowercase()), shell_cmd(e)) { hook_state::set_session_alias(&state_path, raw_sid, &al); } }
        let alias_sid = (!delegated && env_sid.is_none()).then(|| hook_state::session_alias(&state_path, raw_sid)).flatten();
        let (primary, session, prompt_sid) = (env_sid.is_none(), env_sid.as_deref().or(alias_sid.as_deref()).unwrap_or(raw_sid), if raw_sid.is_empty() { env_sid.as_deref().or(alias_sid.as_deref()).unwrap_or(raw_sid) } else { raw_sid });
        let rt_ctx = (raw_sid, primary, hook_state::detect_runtime_kind(agy, raw_sid, env_sid.is_some(), super::agy_home().as_deref()), alias_sid.is_some());
        let folder = if delegated {
            if !raw_folder.is_empty() { raw_folder } else { hook_state::session_folder(&state_path, root_session_id(e)).or_else(|| hook_state::session_folder(&state_path, session)).or_else(|| if agy { super::detect_agy_subagent_origin(raw_sid).and_then(|(p, _)| hook_state::session_folder(&state_path, &p)) } else { None }).unwrap_or_default() }
        } else { hook_state::session_folder(&state_path, session).unwrap_or_else(|| { if !raw_folder.is_empty() && !session.is_empty() { hook_state::set_session_folder(&state_path, session, &raw_folder); } raw_folder }) };
        let (harness, project) = (if !cli_harness.is_empty() { cli_harness } else if agy { "antigravity" } else { "claude" }, infer_project(&folder));
        if let Some(sf) = seen_file.filter(|_| !delegated).map(|p| p.with_file_name("active-sessions.json")) { super::remember_session_at(&sf, harness, &folder, session); }
        let raw_event = if !cli_event.is_empty() { cli_event } else { e["hookEventName"].as_str().or(e["hook_event_name"].as_str()).or(e["event"].as_str()).unwrap_or("") };
        let event = norm_event(raw_event);
        super::preferences::observe(&state_path, session, event, e);
        let out_event = e["hook_event_name"].as_str().or(e["hookEventName"].as_str()).unwrap_or(event);
        let base_head = if !folder.is_empty() { hook_state::session_base_head(&state_path, &folder, session) } else { String::new() };

        if event == "PreToolUse" {
            let mut notes = Vec::new();
            if !delegated && seen.inbox_due(prompt_sid, if primary { 5 } else { 2 }) {
                if agy {
                    if let Ok(r) = hive("GET", &inbox_url(session, true, rt_ctx, "peek=1"), None) {
                        sync_transfer_flag(&state_path, &[session, raw_sid, prompt_sid], &r);
                        if let Some(c) = conflict_notice(&r) { seen.dirty = false; return Some(deny_pretool(true, c)); }
                        let msgs = inbox_texts(&r);
                        if let Some(hdr) = hook_state::live_inbox_steer_header(&msgs) {
                            let consumed = hive("GET", &inbox_url(session, true, rt_ctx, ""), None).ok().map(|c| inbox_texts(&c)).unwrap_or_default();
                            let delivered = if consumed.is_empty() { msgs } else { consumed };
                            hook_state::track_inbox_owner_prompts(&state_path, prompt_sid, &delivered);
                            return Some(deny_pretool(true, format!("{hdr} — address this immediately, then retry your tool call if still needed:\n{}", delivered.join("\n"))));
                        }
                    }
                } else if let Ok(r) = hive("GET", &inbox_url(session, false, rt_ctx, ""), None) {
                    sync_transfer_flag(&state_path, &[session, raw_sid, prompt_sid], &r);
                    if let Some(c) = conflict_notice(&r) { seen.dirty = false; return Some(deny_pretool(false, c)); }
                    let texts = inbox_texts(&r);
                    hook_state::track_inbox_owner_prompts(&state_path, prompt_sid, &texts);
                    for txt in texts { notes.push(format!("Hive inbox / unblocked dependency: {txt}")); }
                }
            }
            let files = edits(e, &folder);
            let target = files.first().map_or("", |(p, _)| p.as_str());
            let tname = tool_name(e).to_ascii_lowercase();
            let is_edit = tname == "apply_patch" || files.iter().any(|(_, n)| *n > 0) || ["edit", "write", "replace"].iter().any(|k| tname.contains(k));
            if !is_edit { if let Some(msg) = hook_state::intercept_remote_file_read(&tname, target) { return Some(deny_pretool(agy, msg)); } }
            let inner = inner_mcp_tool(e, &tname);
            if !delegated && (task_tracking_call(e, &tname).is_some() || inner.ends_with("set_project_workspace")) {
                let (quotes, exp_folder) = extract_task_meta(e);
                if let Some(prepay) = task_tracking_call(e, &tname) { hook_state::mark_task_recorded_with(&state_path, prompt_sid, prepay, &quotes); hook_state::clear_parallel_nudge(&state_path, session); hook_state::invalidate_cache(&state_path, &format!("open_tasks:{session}")); }
                if !exp_folder.is_empty() && exp_folder != folder && (Path::new(&exp_folder).is_dir() || !Path::new(&folder).is_dir()) {
                    hook_state::set_session_folder(&state_path, session, &exp_folder);
                    if let Some(sf) = seen_file.map(|p| p.with_file_name("active-sessions.json")) { super::remember_session_at(&sf, harness, &exp_folder, session); }
                }
            }
            if !delegated && hook_state::tool_saves_rule(e, &norm_tool_base(e, &tname)) { hook_state::clear_pending_rule_cue(&state_path, session); }
            if !delegated && norm_tool_base(e, &tname) == "end_tasks" { hook_state::invalidate_cache(&state_path, &format!("open_tasks:{session}")); hook_state::clear_stop_blocks(&state_path, session); }
            if !delegated && is_ask_owner(e, &tname) { hook_state::mark_task_recorded(&state_path, prompt_sid, false); hook_state::set_flag(&state_path, session, "paused_needs"); }
            if is_edit { hook_state::set_flag(&state_path, session, "edited"); }
            if is_work_tool(e, &tname, is_edit) { hook_state::set_flag(&state_path, session, "acted"); hook_state::clear_stop_blocks(&state_path, session); }
            if is_edit {
                if let Some((target, _)) = files.iter().find(|(p, _)| is_protected_path(p)) { return Some(deny_pretool(agy, format!("Blocked edit to protected file `{target}` (`SPECS.md` and `AGENTS.md` are read-only to agents)."))); }
                let locks = hook_state::cached_get(&state_path, "locks", PRETOOL_CACHE_TTL, || hive("GET", "/api/locks", None));
                let my_aid: i64 = std::env::var("HIVE_AGENT_ID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                for (target, _) in files.iter().filter(|(p, _)| !p.is_empty()) {
                    let norm_t = normalize_rel_path(target);
                    for l in locks.as_array().into_iter().flatten() {
                        let raw_lk = l["lock"].as_str().unwrap_or("");
                        if !raw_lk.starts_with("file ") && !raw_lk.contains('/') && !raw_lk.contains('.') { continue; }
                        let (lk, holder) = (normalize_rel_path(raw_lk), l["agent"].as_i64().unwrap_or(0));
                        if !lk.is_empty() && (my_aid == 0 || holder != my_aid) && (norm_t == lk || norm_t.ends_with(&format!("/{lk}")) || lk.ends_with(&format!("/{norm_t}"))) { return Some(deny_pretool(agy, format!("Blocked edit to locked file `{target}` (currently locked by Hive agent #{holder}). Coordinate via `sessions` or wait for unlock."))); }
                    }
                }
                hook_state::record_touched(&state_path, session, &files);
                if let Some(msg) = bloat_report_scoped(&folder, &base_head, &files, &hook_state::touched_files(&state_path, session)) { return Some(deny_pretool(agy, msg)); } else { super::approvals::observe_pre_edit(&state_path, &[session, raw_sid, root_session_id(e)], &folder, &files); }
            }
            let base_t = norm_tool_base(e, &tname);
            if let Some(deny) = super::approvals::gate_mac_window_pretool(&state_path, hive, agy, e, &base_t, shell_cmd(e)) { return Some(deny); }
            if let Some(cmd) = shell_cmd(e) {
                if let Some(why) = hive_protocol::rules::verifiers::is_worktree_cmd(cmd) { return Some(deny_pretool(agy, format!("Blocked shell command: {why}."))); }
                if let Some(deny) = super::approvals::gate_shell_command(&state_path, hive, agy, (harness, &[session, raw_sid, root_session_id(e)], &folder), cmd) { return Some(deny); }
                if let Some((dir, commit_all)) = git_commit_target(cmd, &folder) {
                    if !dir.is_empty() && Path::new(&dir).is_dir() {
                        let msg = bloat_report_staged(&dir).or_else(|| {
                            if !commit_all { return None; }
                            let bh = if dir == folder { base_head.clone() } else { hook_state::session_base_head(&state_path, &dir, session) };
                            bloat_report_scoped(&dir, &bh, &[], &hook_state::touched_files(&state_path, session))
                        });
                        if let Some(msg) = msg { return Some(deny_pretool(agy, msg)); }
                    }
                }
            }
            if !delegated && !can_run_before_add_tasks(e, &tname) {
                if let Some((preview, full)) = hook_state::pending_prompt_full(&state_path, prompt_sid) {
                    match hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None) {
                        Ok(v) if prompt_tracked_in_session(hive, session, v.as_array().map(Vec::as_slice).unwrap_or(&[]), &full) => hook_state::mark_prompt_cleared(&state_path, prompt_sid, &full),
                        Ok(_) => return Some(deny_pretool(agy, format!("Hive task tracker: call `add_tasks(session=\"{session}\", folder=\"{folder}\")` FIRST to record the owner's latest prompt before running `{tname}` (untracked prompt: \"{preview}\")."))),
                        Err(_) => hook_state::mark_task_recorded(&state_path, prompt_sid, false),
                    }
                }
            }
            if !delegated {
                let bt = norm_tool_base(e, &tname);
                let tracked = observe_subagent_tool(hive, &state_path, session, e, &tname, false);
                if matches!(bt.as_str(), "schedule" | "swarm_wait") { hook_state::mark_waiting_bg(&state_path, session); }
                else if matches!(bt.as_str(), "invoke_subagent" | "run_workflow" | "spawn_subagent" | "spawn_agent" | "agent" | "swarm") { if !tracked { hook_state::track_subagent_start(&state_path, session, &format!("sub-{bt}-{:016x}", fnv1a(&e.to_string()))); } }
                else if !can_run_before_add_tasks(e, &tname) && hive_protocol::rules::classify_tool_effect(&bt, tool_roots(e).into_iter().find(|v| v.is_object()).unwrap_or(&Value::Null)) != hive_protocol::rules::EffectClass::ReadOnly && !shell_cmd(e).is_some_and(hook_state::is_read_only_shell_cmd) && (is_work_tool(e, &tname, is_edit) || bt.starts_with("browser_")) { let ot = hook_state::cached_get(&state_path, &format!("open_tasks:{session}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None)); if let Some(reason) = hook_state::parallel_subagent_gate(&state_path, session, &bt, ot.as_array().map(Vec::as_slice).unwrap_or(&[])) { return Some(deny_pretool(agy, reason)); } }
            } else if let Some((tid, pay)) = hook_state::subagent_heartbeat_payload(&state_path, root_session_id(e), e["agent_id"].as_str().filter(|id| !id.is_empty() && *id != raw_sid).unwrap_or(raw_sid), &tname, target, shell_cmd(e).unwrap_or(""), 20) { let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": pay.to_string()}))); }
            let (cmd_s, dom_s) = (shell_cmd(e).unwrap_or(""), tool_domain(e));
            if is_heavy_tool_or_cmd(&norm_tool_base(e, &tname), cmd_s) {
                let alerts = vitals_alert_lines(&read_cached_vitals(&state_path, 30), true);
                if !alerts.is_empty() { notes.push(format!("System vitals alert:\n{}", alerts.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"))); }
            }
            if !target.is_empty() || !tname.is_empty() || !cmd_s.is_empty() || !dom_s.is_empty() {
                let raw_rs = hook_state::cached_get(&state_path, &format!("rules:{folder}:{project}"), PRETOOL_CACHE_TTL, || hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None));
                let rows = raw_rs.as_array().map(Vec::as_slice).unwrap_or(&[]);
                let added_txt = if is_edit { hook_state::extract_added_edit_text(e, &tname) } else { String::new() };
                if let Some(v) = hive_protocol::rules::evaluate_pretool_checks(&hive_protocol::rules::compile_rule_checks(rows), target, &tname, cmd_s, &added_txt) {
                    if let Ok(rid) = v.rule_id.trim_start_matches('R').parse::<i64>() { send_telemetry(hive, &[rid], "check", session, &v.message, false); }
                    return Some(deny_pretool(agy, format!("Blocked by compiled rule [{}]: {}", v.rule_id, v.message)));
                }
                let (mut hits, mut rids, mut matched) = (Vec::new(), Vec::new(), match_jit_rules(rows, target, &tname, cmd_s, &dom_s));
                if is_edit { matched.extend(hive_protocol::rules::workspace_pins(rows, if target.is_empty() { &folder } else { target }, "before_edit", "")); }
                for r in matched {
                    let rid = r["id"].as_i64().unwrap_or(0);
                    if !session.is_empty() && seen.mark_once(&format!("toolrule:{session}:{rid}")) { continue; }
                    if rid > 0 { rids.push(rid); }
                    hits.push(hive_protocol::rules::format_rule_with_why(r));
                }
                if !hits.is_empty() {
                    let ctx_lbl = if !target.is_empty() { target } else if !dom_s.is_empty() { dom_s.as_str() } else { tname.as_str() };
                    send_telemetry(hive, &rids, "before_edit", session, ctx_lbl, true);
                    notes.push(format!("Hive rules for `{ctx_lbl}` (cite `[R<id>]` when enforcing):\n{}", hits.join("\n")));
                }
            }
            if is_edit && !target.is_empty() && !folder.is_empty() && !seen.mark_once(&format!("rationale:{session}:{}", hive_protocol::rules::rationale::normalize_repo_rel(Path::new(&folder), target))) {
                let bcs = hook_state::cached_get(&state_path, "bug_classes", PRETOOL_CACHE_TTL, || hive("GET", "/api/objects?kind=bug_class", None));
                if let Some(rat) = hive_protocol::rules::rationale::build_file_rationale(Path::new(&folder), target, bcs.as_array().map(Vec::as_slice).unwrap_or(&[])) { notes.push(rat); }
            }
            if !delegated { if let Some((k, m)) = hook_state::pretool_dirty_commit_nudge(&state_path, session, &folder, is_edit, shell_cmd(e).is_some_and(|c| git_commit_target(c, &folder).is_some())) { if !seen.mark_once(&k) { notes.push(m); } } }
            notes.extend(super::read_set::on_pre_tool(&rs_path, session, &folder, e, true));
            return (!notes.is_empty()).then(|| emit(agy, out_event, &notes.join("\n"))).flatten();
        }

        if event == "PostToolUse" {
            let (notes, tname) = (super::read_set::on_post_tool(&rs_path, session, &folder, e), tool_name(e));
            if !delegated { if e["is_error"] != true && e["error"].as_str().is_none_or(|s| s.trim().is_empty()) && hook_state::tool_saves_rule(e, &norm_tool_base(e, tname)) { hook_state::clear_pending_rule_cue(&state_path, session); } let _ = observe_subagent_tool(hive, &state_path, session, e, tname, true); } else if let Some((tid, pay)) = hook_state::subagent_heartbeat_payload(&state_path, root_session_id(e), e["agent_id"].as_str().filter(|id| !id.is_empty() && *id != raw_sid).unwrap_or(raw_sid), tname, &touched_path(e, &folder), shell_cmd(e).unwrap_or(""), 20) { let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who": "subagent", "text": pay.to_string()}))); }
            if !folder.is_empty() && matches!(tname, "edit_file" | "write_file" | "Edit" | "Write" | "MultiEdit" | "replace_file_content" | "multi_replace_file_content" | "apply_patch") { let _ = crate::checkpoints::snapshot(Path::new(&folder), session, &format!("after {tname}")); }
            return (!notes.is_empty()).then(|| emit(agy, out_event, &notes.join("\n"))).flatten();
        }
        if event == "SubagentStop" {
            let (parent, sub_id) = (root_session_id(e), first_str(&[e], &["agent_id", "subagent_id", "conversationId", "conversation_id", "tool_use_id"]));
            if !parent.is_empty() && !sub_id.is_empty() && sub_id != parent {
                hook_state::track_subagent_end(&state_path, parent, &sub_id);
                let err = e["error"].as_str().map(str::trim).unwrap_or("");
                let sum = if !err.is_empty() { hive_protocol::short(err, 2000) } else { hive_protocol::short(&first_str(&[e], &["last_assistant_message", "summary", "output"]), 2000) };
                post_subagent(hive, &state_path, parent, json!({"id": sub_id, "name": hive_protocol::short(&first_str(&[e], &["role", "Role", "agent_type", "name"]), 72), "status": if !err.is_empty() { "error" } else { "done" }, "summary": sum}));
            }
            return None;
        }
        if event == "Stop" {
            let reason = e["terminationReason"].as_str().unwrap_or("");
            if delegated {
                if e["continuationActive"] != true && e["stop_hook_active"] != true && (reason.is_empty() || matches!(reason, "NO_TOOL_CALL" | "ERROR")) && !raw_sid.is_empty() {
                    let (orig_p, prompt) = if agy { super::detect_agy_subagent_origin(raw_sid).unwrap_or_default() } else { (String::new(), String::new()) };
                    let parent = if root_session_id(e) != raw_sid { root_session_id(e) } else { orig_p.as_str() };
                    if !parent.is_empty() && parent != raw_sid {
                        hook_state::track_subagent_end(&state_path, parent, raw_sid);
                        let (model, effort) = if agy { detect_agy_model_effort(raw_sid).unwrap_or_default() } else { (String::new(), String::new()) };
                        let sum = if agy { super::detect_agy_latest_reply(raw_sid).map(|(_, t)| hive_protocol::short(&t, 2000)).unwrap_or_default() } else { hive_protocol::short(&first_str(&[e], &["last_assistant_message", "transcript_last_reply", "summary"]), 2000) };
                        let st = if reason == "ERROR" || e["error"].as_str().is_some_and(|s| !s.trim().is_empty()) { "error" } else { "done" };
                        post_subagent(hive, &state_path, parent, json!({"id": raw_sid, "name": hive_protocol::short(&first_str(&[e], &["role", "Role", "agent_type"]), 72), "status": st, "model": model, "effort": effort, "prompt": prompt, "summary": sum}));
                    }
                }
                return None;
            }
            if e["continuationActive"] == true || e["stop_hook_active"] == true || (!reason.is_empty() && reason != "NO_TOOL_CALL") || session.is_empty() { return None; }
            if let Ok(r) = hive("GET", &inbox_url(session, agy, rt_ctx, "peek=1"), None) {
                sync_transfer_flag(&state_path, &[session, raw_sid, prompt_sid], &r);
                if hook_state::inbox_must_stand_down(&r, primary) { hook_state::mark_task_recorded(&state_path, prompt_sid, false); hook_state::prune_prompts(&state_path, session); hook_state::clear_stop_blocks(&state_path, session); return None; }
            }
            if let Err(reason) = super::preferences::check(&state_path, session) { return Some(json!({"decision":if agy { "continue" } else { "block" }, "reason":reason})); }
            let open_res = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None);
            let latest_reply = if agy { super::detect_agy_latest_reply(raw_sid).or_else(|| super::detect_agy_latest_reply(session)) } else {
                e["last_assistant_message"].as_str().or(e["transcript_last_reply"].as_str()).map(str::trim).filter(|s| !s.is_empty()).map(|s| (0i64, s.to_string()))
            };
            if agy { if let Ok(v) = &open_res { sync_agy_reply_with(session, &mut seen, hive, v, latest_reply.clone()); } }
            let open_slice = open_res.as_ref().ok().and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            // Deterministic R326 parity: flag long chat replies once when all agent deliverables are already in closed Task outcomes.
            if open_res.is_ok() && hook_state::actionable_open_tasks(open_slice).is_empty() {
                if let Some((step, ref rep)) = latest_reply {
                    if rep.chars().count() > 500 && !seen.mark_once(&format!("r326:{session}:{step}:{:016x}", fnv1a(rep))) {
                        hook_state::set_flag_val(&state_path, session, "r326_remind", true);
                    }
                }
            }
            let pending_untracked = open_res.is_ok().then(|| hook_state::pending_prompt_full(&state_path, prompt_sid)).flatten().and_then(|(preview, full)| if prompt_tracked_in_session(hive, session, open_slice, &full) { hook_state::mark_prompt_cleared(&state_path, prompt_sid, &full); None } else { Some(preview) });
            match hook_state::evaluate_stop_gate_for(&state_path, raw_sid, session, open_res.is_ok(), open_slice, pending_untracked.as_deref(), DONE_INVARIANT) {
                hook_state::StopDecision::Block(reason) => return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": reason})),
                hook_state::StopDecision::Allow { mark_idle, skip_checks } => { if agy && primary { if let Some(r) = hook_state::desktop_wait_inbox_stop_nudge_for(&state_path, raw_sid, session, open_slice) { return Some(json!({"decision": "continue", "reason": r})); } } if !skip_checks { if let Some(r) = hook_state::stop_rule_cue_nudge(&state_path, session) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": r})); } } if skip_checks { return check_stop_inbox(hive, &state_path, prompt_sid, session, agy, rt_ctx, mark_idle).flatten(); } }
            }
            if !folder.is_empty() && Path::new(&folder).is_dir() {
                if let Ok(rv) = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None) {
                    for r in rv.as_array().into_iter().flatten() {
                        let cmd = r["check_cmd"].as_str().unwrap_or("").trim();
                        if cmd.is_empty() || !when_matches(r, "Stop", &folder, "") { continue; }
                        let rid = r["id"].as_i64().unwrap_or(0);
                        match run_check_cmd(cmd, Path::new(&folder), 30) {
                            Ok(()) => send_telemetry(hive, &[rid], "check_cmd", session, cmd, true),
                            Err(err) => { send_telemetry(hive, &[rid], "check_cmd", session, cmd, false); return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("Executable Hive rule R{rid} failed (`{cmd}`):\n{err}\nFix before stopping.")})); }
                        }
                    }
                    let touched = hook_state::touched_files(&state_path, session);
                    if !touched.is_empty() {
                        let cviols = hive_protocol::rules::evaluate_diff_checks(&hive_protocol::rules::compile_rule_checks(rv.as_array().map(Vec::as_slice).unwrap_or(&[])), Path::new(&folder), &base_head, &touched);
                        if !cviols.is_empty() { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": format!("Compiled Hive rule checks failed:\n{}\nFix before stopping.", cviols.iter().take(4).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n"))})); }
                    }
                }
                let touched = hook_state::touched_files(&state_path, session);
                if !touched.is_empty() { if let Some(msg) = bloat_report_scoped(&folder, &base_head, &[], &touched) { if !seen.mark_once(&format!("bloat:{session}:{:016x}", fnv1a(&msg))) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg})); } } }
                if !touched.is_empty() { if let Some(w) = hive_protocol::rules::rationale::check_diff_reversal(Path::new(&folder), &touched, &base_head) { let msg = w.format_message(); if !seen.mark_once(&format!("diffrev:{session}:{:016x}", fnv1a(&msg))) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg})); } } }
                if let Some(reason) = hook_state::check_dirty_stop(&state_path, session, &folder, super::dirty_file_count(&folder)) { if !seen.mark_once(&format!("dirty_ckpt:{session}:{}", stop_bucket())) { return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": reason})); } }
            }
            if let Some(wake) = check_stop_inbox(hive, &state_path, prompt_sid, session, agy, rt_ctx, false) { return wake; }
            if open_res.is_ok() {
                hook_state::prune_prompts(&state_path, session);
                hook_state::mark_task_recorded(&state_path, prompt_sid, false);
                if !folder.is_empty() { hook_state::advance_base_head_if_clean(&state_path, &folder, session); }
            }
            return hive("GET", &inbox_url(session, agy, rt_ctx, "idle=1"), None).ok().and_then(|r| { sync_transfer_flag(&state_path, &[session, raw_sid, prompt_sid], &r); let t = inbox_texts(&r); if !hook_state::inbox_must_stand_down(&r, primary) { hook_state::track_inbox_owner_prompts(&state_path, prompt_sid, &t); stop_msg_reply(agy, &t) } else { None } });
        }

        if delegated && event != "SessionStart" { return None; }
        let (mut out, in_ws) = (String::new(), !folder.is_empty() || !project.is_empty());
        if event == "SessionStart" {
            let (raw_rs, tasks, _, reachable, conflict) = fetch_scope(hive, (&state_path, &[session, raw_sid, prompt_sid]), (&folder, &project, if delegated { "" } else { session }), agy, rt_ctx);
            if !delegated { if let Some(c) = conflict { return emit(agy, out_event, &c); } }
            let ss_prompt = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim();
            let init_ids = inject_rules(&mut out, &raw_rs, ("session_start", &folder, ss_prompt, true), (reachable, hive, session), &mut seen, &[]);
            let c = super::read_set::format_contracts(&rs_path, &folder, 900);
            if !c.is_empty() { out += &format!("{c}\n"); }
            if delegated { return emit(agy, out_event, &out); }
            if reachable && !session.is_empty() {
                if !ss_prompt.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
                else { let _ = seen.mark_once(&format!("rules_init:{session}")); let _ = seen.key_repeated(&format!("initrules:{session}="), &init_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")); }
            }
            if reachable { inject_brief(&mut out, hive, &folder, &project, session); }
            if in_ws { out += &format!("Hive defaults: answer questions first in plain language (never cite raw `#N`/`R<N>` IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth (still log them via `add_tasks` in active workspaces/sessions — this only controls output format) — never build unrequested HTML dashboards, mini-apps, or massive standalone artifacts unless explicitly asked. Whenever asked to remove or delete a feature, proactively audit the entire stack (UI, backend routes/APIs, tools/schemas, system prompts, rules, config, creation/caller paths, and tests) and clarify whether to remove the entire vertical slice rather than only hiding the visible UI. Execute web dashboard/browser/app steps yourself via `hive_hive:device` (`action=\"list\"` -> signed-in Safari/Chrome extension `browser_open`/`browser_read`/`browser_click`/`browser_type` + blind vault `type_password`, Mac/iPhone apps) rather than handing manual dashboard checklists to the owner, write minimal code, delete replaced legacy code in the same commit, whenever fixing a bug shift left to find and fix or guard the entire bug class (including sibling occurrences) so it cannot recur, add regression/property tests for every bug fix, and verify tests. {DONE_INVARIANT}\n"); if !agy { out += "If this harness has a native checklist, mirror open Hive Tasks there.\n"; } }
            else { out += "Hive: answer questions directly first in plain language (never cite raw internal IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth — never build unrequested HTML dashboards, mini-apps, or massive standalone artifacts unless explicitly asked. Whenever asked to remove or delete a feature, proactively audit the entire stack (UI, backend routes/APIs, tools/schemas, system prompts, rules, config, creation/caller paths, and tests) and clarify whether to remove the full vertical slice rather than only hiding the UI. Execute device/app steps yourself when tools are available rather than handing manual checklists to the owner.\n"; }
            append_open_tasks(&mut out, &tasks);
            let is_compact = e["source"].as_str() == Some("compact");
            let (prompts, constraints) = hook_state::session_state(&state_path, session);
            if is_compact { append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts); }
            append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            if !is_compact && tasks.is_empty() { hook_state::prune_prompts(&state_path, session); }
            out += &format!("{RULE_CAPTURE} {MEMORY_INVARIANT}\n");
            return emit(agy, out_event, &out);
        }
        if event == "PreCompact" { seen.clear_compacted(session); return emit(agy, out_event, "Before compaction: save confirmed rules (`add_rule`) and structured data (`objects`/`memory`, never secrets), and ensure all open asks are tracked in Hive Tasks via `add_tasks`."); }

        let (inv, prompt) = (e["invocationNum"].as_i64().unwrap_or(0), e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim());
        if prompt.starts_with("<CONTEXT_SUMMARY>") {
            seen.clear_compacted(session);
            let (raw_rs, tasks, msgs, reachable, conflict) = fetch_scope(hive, (&state_path, &[session, raw_sid, prompt_sid]), (&folder, &project, session), agy, rt_ctx);
            if let Some(c) = conflict { return emit(agy, out_event, &c); }
            let _ = inject_rules(&mut out, &raw_rs, ("after_compact", &folder, "", true), (reachable, hive, session), &mut seen, &[]);
            if reachable && !session.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
            if reachable { inject_brief(&mut out, hive, &folder, &project, session); }
            for m in &msgs {
                let raw = m["text"].as_str().unwrap_or("").trim();
                if !raw.is_empty() && !prompt.contains(raw) { out += &format!("Message: {}\n", hook_state::materialize_remote_attachments(raw)); if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(raw) { out += h; } } }
            }
            if let Some(att) = hook_state::sync_prompt_attachments(prompt) { out += &att; } if let Some(h) = hook_state::browser_autonomy_hint(prompt) { out += h; }
            let tl = if reachable { hook_state::open_task_lines(&tasks) } else { hook_state::offline_open(&state_path, session) };
            if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_tasks`):\n{tl}\n"); }
            let (prompts, constraints) = hook_state::session_state(&state_path, session);
            append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts); append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            if in_ws || !tl.is_empty() { out += &format!("Post-compaction recovery: finish all open tasks via `end_tasks`. {DONE_INVARIANT}\n"); }
            return emit(agy, out_event, &out);
        }
        if matches!(event, "UserPromptSubmit" | "PreInvocation") {
            for n in super::read_set::drain_peer_notices(&rs_path, session) { out += &format!("{n}\n"); }
            if hook_state::has_flag(&state_path, session, "r326_remind") {
                hook_state::set_flag_val(&state_path, session, "r326_remind", false);
                out += "Hive [R326]: Last turn echoed long text in chat after closing tasks — put the full direct answer, root causes, fixes, and visuals visibly in `end_tasks` outcomes (`<details>` ONLY for raw logs/stack traces/SHA dumps) and keep visible chat replies to <=1–2 pointer lines.\n";
            }
        }
        // Codex reports bypassPermissions for the owner's full-access chats too.
        let from_owner = !prompt.is_empty() && (harness == "codex" || e["permission_mode"] != "bypassPermissions") && !hook_state::is_system_only_prompt(prompt);
        if matches!(event, "UserPromptSubmit" | "PreInvocation") && from_owner && !seen.key_repeated(&format!("last_prompt:{prompt_sid}="), &format!("{:016x}", fnv1a(prompt))) {
            let (raw_rs, tasks, msgs, reachable, conflict) = fetch_scope(hive, (&state_path, &[session, raw_sid, prompt_sid]), (&folder, &project, session), agy, rt_ctx);
            if let Some(c) = conflict { seen.dirty = false; hook_state::mark_task_recorded(&state_path, prompt_sid, false); hook_state::prune_prompts(&state_path, session); return emit(agy, out_event, &c); }
            if !folder.is_empty() { hook_state::advance_base_head_if_clean(&state_path, &folder, session); }
            let already_init = !session.is_empty() && seen.has(&format!("rules_init:{session}"));
            let need_full = session.is_empty() || !reachable || !seen.mark_once(&format!("rules:{session}"));
            let skip_ids = if need_full && already_init { seen.init_rule_ids(session) } else { Vec::new() };
            let _ = inject_rules(&mut out, &raw_rs, (if need_full && !already_init { "after_compact" } else { "on_prompt" }, &folder, prompt, need_full), (reachable, hive, session), &mut seen, &skip_ids);
            if need_full && reachable && !already_init { inject_brief(&mut out, hive, &folder, &project, session); }
            else if reachable {
                let (vit, ap) = (hook_state::cached_get(&state_path, "vitals_brief", 30, || hive("GET", "/api/vitals?format=brief", None)), format!("vitals_alert:{session}="));
                let alerts = vitals_alert_lines(&vit, false);
                if !alerts.is_empty() { if !seen.key_repeated(&ap, &format!("{:016x}", fnv1a(&alerts.join("\n")))) { out += &format!("System vitals alerts:\n{}\n", alerts.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")); } }
                else if seen.list.iter().any(|k| k.starts_with(&ap)) { let _ = seen.key_repeated(&ap, ""); }
            }
            if need_full && !already_init { let c = super::read_set::format_contracts(&rs_path, &folder, 900); if !c.is_empty() { out += &format!("{c}\n"); } }
            for m in &msgs {
                let raw = m["text"].as_str().unwrap_or("").trim();
                if !raw.is_empty() && !prompt.contains(raw) { out += &format!("Message: {}\n", hook_state::materialize_remote_attachments(raw)); if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(raw) { out += h; } } }
            }
            if let Some(att) = hook_state::sync_prompt_attachments(prompt) { out += &att; } if let Some(h) = hook_state::browser_autonomy_hint(prompt) { out += h; }
            if let Some(pf) = hive_protocol::rules::preflight_alignment_guidance(prompt, in_ws) { out += &format!("{pf}\n"); }
            let (prev_prompts, constraints) = hook_state::session_state(&state_path, session);
            if need_full && !already_init { append_bullets(&mut out, "Unfinished owner prompts for this session", &prev_prompts); append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints); }
            if let Some(cn) = hook_state::dirty_commit_notice_for_prompt(&state_path, session, &folder) { out += &format!("{cn}\n"); }
            if let Some(rc) = hook_state::observe_prompt_rule_cue(&state_path, session, prompt) { out += &format!("{rc}\n"); }
            if reachable {
                hook_state::record_prompt(&state_path, session, prompt); hook_state::set_flag_val(&state_path, session, "acted", false); hook_state::set_flag_val(&state_path, session, "paused_needs", false);
                if env_sid.is_none() { for nt in tasks.iter().filter(|t| t["status"] == "needs") { if let Some(nid) = nt["id"].as_i64() { let _ = hive("POST", &format!("/api/tasks/{nid}/progress"), Some(&json!({"who":"owner","text":prompt,"resume":true}))); } } }
                append_open_tasks(&mut out, &tasks);
                if let Some(w) = hook_state::uncovered_working_warning(&state_path, session, &tasks, prompt) { out += &format!("{w}\n"); }
                if in_ws || !tasks.is_empty() {
                    if !prompt.trim().is_empty() && !prompt_tracked_in_session(hive, session, &tasks, prompt) { hook_state::set_pending_prompt(&state_path, prompt_sid, prompt); } else { hook_state::mark_prompt_cleared(&state_path, prompt_sid, prompt); }
                    let scope_arg = if !session.is_empty() && !folder.is_empty() { format!("(session=\"{session}\", folder=\"{folder}\")") } else { String::new() };
                    if need_full && !already_init { out += &format!("Hive: answer questions directly first in plain language (never cite raw `#N`/`R<N>` IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth (still log them via `add_tasks` in active workspaces/sessions — this only controls output format) — never build unrequested HTML dashboards, mini-apps, or massive standalone artifacts unless explicitly asked. Whenever asked to remove or delete a feature, proactively audit the entire stack (UI, backend routes/APIs, tools/schemas, system prompts, rules, config, creation/caller paths, and tests) and clarify whether to remove the full vertical slice rather than only hiding the visible UI. Execute web dashboard/browser/app steps yourself via `hive_hive:device` (`action=\"list\"` -> signed-in Safari/Chrome extension `browser_open`/`browser_read`/`browser_click` + vault `type_password`) rather than handing manual dashboard checklists to the owner. Ground in repo/KB first (read-only tools allowed before `add_tasks`); if high-impact ambiguity remains call `ask_owner(question, grounded_in, options=[...])` (1–4 options, one `recommended: true`) and stop. Otherwise log asks (including questions, status checks, and explanations) via `add_tasks{scope_arg}`; {RULE_CAPTURE} {MEMORY_INVARIANT} {DONE_INVARIANT} Keep code minimal, delete replaced code, and add regression/property tests for every bug fix.\n"); }
                    else { out += &format!("Hive: log asks (including questions, status checks, and explanations) via `add_tasks{scope_arg}` before mutating or finishing (read-only grounding allowed first; clarify genuine ambiguity via `ask_owner(question, grounded_in, options=[...])`). {RULE_CAPTURE} Answer first in plain language (no raw IDs). Close verified tasks immediately. Keep code minimal and test fixes.\n"); }
                } else {
                    hook_state::mark_task_recorded(&state_path, prompt_sid, false);
                    if need_full && !already_init { out += &format!("Hive: answer questions directly first in plain language (never cite raw internal IDs to the owner). When discussing, prepping, brainstorming, explaining, or exploring, reply directly in concise plain Markdown and invite natural back-and-forth — never build unrequested HTML dashboards or mini-apps unless explicitly asked. {RULE_CAPTURE} {MEMORY_INVARIANT}\n"); }
                }
            } else {
                hook_state::record_offline(&state_path, session, prompt); hook_state::mark_task_recorded(&state_path, prompt_sid, false);
                if in_ws || !tasks.is_empty() { out += "Hive offline; owner prompt queued in local hook state until Hive reconnects. Work through every open item until complete.\n"; }
            }
            return emit(agy, out_event, &out);
        }
        if !session.is_empty() && (inv == 0 || seen.inbox_due(prompt_sid, if primary { 5 } else { 2 })) {
            if let Ok(r) = hive("GET", &inbox_url(session, agy, rt_ctx, ""), None) { sync_transfer_flag(&state_path, &[session, raw_sid, prompt_sid], &r); if let Some(c) = conflict_notice(&r) { seen.dirty = false; return emit(agy, out_event, &c); } let texts = inbox_texts(&r); hook_state::track_inbox_owner_prompts(&state_path, prompt_sid, &texts); for txt in texts { out += &format!("{}{txt}\n", if txt.starts_with("From owner") { "Live message from the owner via Hive Desktop — address this immediately:\n" } else { "Message: " }); if !out.contains("Hive Browser Automation:") { if let Some(h) = hook_state::browser_autonomy_hint(&txt) { out += h; } } } }
        }
        emit(agy, out_event, &out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[test]
        fn full_access_codex_owner_must_track_work_before_running_commands() {
            let dir = std::env::temp_dir().join(format!("hive-codex-hook-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
            let (seen, state) = (dir.join("seen.json"), dir.join("hook-state.json"));
            let hive = |_: &str, path: &str, _: Option<&Value>| Ok(if path.starts_with("/api/rules?") { json!([{"id":8,"text":"Keep it simple","when":{"pin_workspace":true}}]) } else { json!([]) });
            let mut ev = json!({"hook_event_name":"UserPromptSubmit","session_id":"main","cwd":dir,"prompt":"Fix the sidebar","permission_mode":"bypassPermissions"});
            let send = |e: &Value| handle_with_seen(e, "codex", "", &hive, Some(&seen));
            assert!(send(&ev).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("add_tasks"));
            let cmd = json!({"hook_event_name":"PreToolUse","session_id":"main","cwd":dir,"tool_name":"Bash"});
            for key in ["agent_id", "agent_type"] {
                let mut child = cmd.clone(); child[key] = json!("worker"); assert!(send(&child).is_none());
                child["tool_input"] = json!({"command":"git push --force origin main"}); assert_eq!(send(&child).unwrap()["decision"],"block");
                child["hook_event_name"] = json!("Stop"); assert!(send(&child).is_none());
            }
            assert_eq!(send(&cmd).unwrap()["decision"], "block");
            hook_state::mark_task_recorded(&state, "main", true); assert!(send(&cmd).is_none());
            let patch = |body: &str| send(&json!({"hook_event_name":"PreToolUse","session_id":"main","cwd":dir,"tool_name":"apply_patch","tool_input":{"command":format!("*** Begin Patch\n{body}*** End Patch")}}));
            let add = "+x\n".repeat(126);
            assert!(patch(&format!("*** Add File: a.rs\n{add}*** Add File: b.rs\n{add}")).unwrap()["reason"].as_str().unwrap().contains("250"));
            let edit = "*** Add File: Menu.svelte\n+x\n";
            assert!(patch(edit).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R8 Keep it simple") && patch(edit).is_none());
            send(&json!({"hook_event_name":"PreCompact","session_id":"main","cwd":dir}));
            assert!(patch(edit).is_some() && patch(&format!("*** Update File: a.rs\n@@\n{}{add}", "-y\n".repeat(126))).is_none());
            assert!(patch("*** Add File: a.rs\n+x\n*** Delete File: AGENTS.md\n").unwrap()["reason"].as_str().unwrap().contains("protected"));
            ev["agent_type"] = json!("explorer"); ev["session_id"] = json!("child"); let _ = send(&ev);
            assert!(hook_state::pending_prompt(&state, "child").is_none());
            std::fs::remove_dir_all(dir).unwrap();
        }

        #[test]
        fn antigravity_hooks_track_unified_tasks_emit_protojson_and_guard_stop() {
            let dir = std::env::temp_dir().join(format!("hive-agy-hook-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let seen = dir.join("seen.json");
            let (reqs, rules_n) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p.starts_with("/api/requests") { reqs.fetch_add(1, Ordering::SeqCst); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":42,"status":"working","title":"Fix color shift"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { rules_n.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":113,"text":"Answer first","scope":"","code":null}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let ev = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"fix color shift","invocationNum":0});
            let first = handle_with_seen(&ev, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let sys = first["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(sys.contains("R113 Answer first") && sys.contains("[R<id>]") && sys.contains("#42") && sys.contains("add_tasks") && first.get("hookSpecificOutput").is_none());
            // Zero repo pollution: no .hive/ledger.json created inside the user workspace!
            assert!(!dir.join(".hive").exists());
            let mut ev2 = ev.clone(); ev2["invocationNum"] = json!(1);
            assert!(handle_with_seen(&ev2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
            assert_eq!((reqs.load(Ordering::SeqCst), rules_n.load(Ordering::SeqCst)), (0, 1));
            // Queued mid-run owner prompt with invocationNum > 0 STILL injects active task mandate without logging raw instructions.
            let ev_mid = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"also fix reinstall button","invocationNum":7});
            let mid = handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            assert!(mid["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("#42"));
            assert!(handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
            let stop = json!({"hookEventName":"Stop","conversationId":"conv-1","terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let sout = handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
            assert_eq!(sout["decision"], "continue");
            assert!(sout["reason"].as_str().unwrap().contains("#42"));
            // Second immediate Stop with unchanged open tasks blocks with escalated warning; 3rd yields cleanly (bounded safety cap).
            assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("SECOND STOP ATTEMPT"));
            assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            let mut stop2 = stop.clone(); stop2["continuationActive"] = json!(true);
            assert!(handle_with_seen(&stop2, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            // Executable rule check_cmd blocks Stop when failing, allows when passing.
            let exec_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":99,"text":"Must pass","scope":"","check_cmd":"exit 1"}])); }
                Ok(json!({}))
            };
            // Clear pending prompt from prior turns before verifying check_cmd stop gate & anti-bloat/lock guards.
            hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "conv-1", false);
            let blocked = handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &exec_hive, Some(&seen)).unwrap();
            assert!(blocked["decision"] == "continue" && blocked["reason"].as_str().unwrap().contains("R99"));
            let big = "const x = 1;\n".repeat(360);
            let pre_out = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"write_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Content":big}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert!(pre_out["decision"] == "deny" && pre_out["reason"].as_str().unwrap().contains("anti-bloat guard"));
            assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Edits":[{"Target":"a","Replacement":big}]}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            if std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
                std::fs::write(dir.join("base.ts"), "a\nb\nc\nd\ne\nf\n").unwrap();
                for a in [&["add", "base.ts"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]] { let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status(); }
                std::fs::write(dir.join("base.ts"), "a\n").unwrap(); std::fs::write(dir.join("archive.ts"), &big).unwrap();
                let rep = hive_protocol::rules::bloat_report(&dir.to_string_lossy()).expect("must flag untracked bloat despite deletions");
                assert!(rep.contains("archive.ts") && rep.contains("-5"));
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "archive.ts"]).status();
                let blocked_commit = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-1","cwd":&dir.to_string_lossy(),"tool_name":"Bash","tool_input":{"command":"git commit -m bloat"}}), "claude", "PreToolUse", &hive, None).unwrap();
                assert!(blocked_commit["decision"] == "block" && blocked_commit["reason"].as_str().unwrap().contains("staged source lines"));
                std::fs::write(dir.join("huge.ts"), "let a = 1;\n".repeat(1500)).unwrap();
                let tiny_add = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("huge.ts").to_string_lossy(),"Edits":[{"Target":"let a = 1;","Replacement":"let a = 1;\nlet b = 2;\nlet c = 3;"}]}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
                assert!(tiny_add["decision"] == "deny" && tiny_add["reason"].as_str().unwrap().contains("1,500"));
                assert_eq!(touched_path(&json!({"toolCall":{"args":{"Path":r"C:\repo\huge.ts"}}}), r"C:\repo"), r"C:\repo\huge.ts");
                let locked_hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p == "/api/locks" { json!([{"lock":"file base.ts","agent":99}]) } else { json!([]) });
                let lock_hit = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":format!("{}/./base.ts", dir.to_string_lossy()),"Edits":[{"Target":"a","Replacement":"b"}]}}}), "antigravity", "PreToolUse", &locked_hive, Some(&seen)).unwrap();
                assert!(lock_hit["decision"] == "deny" && lock_hit["reason"].as_str().unwrap().contains("locked file"));
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "reset", "-q", "HEAD", "archive.ts"]).status();
                let _ = std::fs::remove_file(dir.join("archive.ts")); let _ = std::fs::remove_file(dir.join("huge.ts"));
            }
            let off_dir = std::env::temp_dir().join(format!("hive-agy-off-{}", std::process::id()));
            std::fs::remove_dir_all(&off_dir).ok(); std::fs::create_dir_all(&off_dir).unwrap();
            let offline = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { Err("offline".into()) };
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"lastUserInput":"finish offline task","invocationNum":0}), "antigravity", "PreInvocation", &offline, Some(&seen)).is_some());
            let off_stop = json!({"hookEventName":"Stop","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let ob = handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).unwrap();
            assert!(ob["decision"] == "continue" && ob["reason"].as_str().unwrap().contains("finish offline task") && handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).is_some() && handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).is_none());
            std::fs::remove_dir_all(&off_dir).ok(); std::fs::remove_dir_all(&dir).ok();
        }

        #[test] fn deduplicates_claude_hook_turns_and_sends_structured_context_only() {
            let seen = std::env::temp_dir().join(format!("hive-hook-dedup-{}.json", std::process::id())); std::fs::remove_file(&seen).ok();
            let (posts, rule_gets) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p.starts_with("/api/requests") { posts.fetch_add(1, Ordering::SeqCst); return Ok(json!({"id":77})); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":7,"status":"working","title":"Fix parser edge case"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { rule_gets.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":1,"text":"Stay concise","scope":"","code":null}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let ev = json!({"hook_event_name":"UserPromptSubmit","session_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
            let ctx = handle_with_seen(&ev, "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(ctx.contains("R1 Stay concise") && ctx.contains("never cite raw") && ctx.contains("#7") && handle_with_seen(&ev, "", "", &hive, Some(&seen)).is_none() && (posts.load(Ordering::SeqCst), rule_gets.load(Ordering::SeqCst)) == (0, 1));
            std::fs::remove_file(&seen).ok();
        }
        #[test] fn rules_injection_is_token_budgeted_skips_check_cmd_and_reinjects_after_compaction() {
            let seen = std::env::temp_dir().join(format!("hive-hook-budget-{}.json", std::process::id())); std::fs::remove_file(&seen).ok();
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":1,"text":"Answer first before running tools","scope":"","code":null},{"id":2,"text":"Never use fallback codecs for omni","scope":"","code":null,"when_json":"{\"keywords\":[\"omni\",\"codec\"]}"},{"id":3,"text":"Executable privacy gate","scope":"","code":null,"check_cmd":"node --test .github/privacy.test.mjs"},{"id":4,"text":"Only inside repo alpha","scope":"","code":null,"when_json":"{\"path_glob\":\"/other/**\"}"}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let c1 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"hello omni"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(c1.contains("R1 Answer first") && c1.contains("R2 Never use fallback") && !c1.contains("R3 Executable") && !c1.contains("R4 Only inside"));
            let c2 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"check omni codecs"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(c2.contains("R2 Never use fallback") && !c2.contains("R1 Answer first") && handle_with_seen(&json!({"hook_event_name":"PreCompact","session_id":"s-b","cwd":"/repo"}), "", "", &hive, Some(&seen)).is_some());
            let c3 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"status update"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(c3.contains("R1 Answer first") && !c3.contains("R4 Only inside"));
            for pr in ["continue", "next step", "continue"] { assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":pr}), "", "", &hive, Some(&seen)).is_some()); }
            assert!(handle_with_seen(&json!({"hook_event_name":"BeforeAgent","session_id":"g-1","cwd":"/repo","prompt":"hello"}), "gemini", "UserPromptSubmit", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("add_tasks"));
            hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "g-1", false);
            assert!(is_abs_path("/other/foo.rs") && is_abs_path("C:\\repo\\a.rs") && !is_abs_path("src/lib.rs"));
            let shrink_f = std::env::temp_dir().join(format!("hive-shrink-{}.rs", std::process::id())); std::fs::write(&shrink_f, "a\nb\nc\nd\ne\n").unwrap();
            assert_eq!(write_payload_lines(&json!({"Content":"a\nb\n","Overwrite":true}), &shrink_f.to_string_lossy()), 0); std::fs::remove_file(&shrink_f).ok();
            let gtool = handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert!(gtool["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R4 Only inside") && handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).is_none());
            std::fs::remove_file(&seen).ok();
        }
        #[test] fn compaction_recovery_and_memory_recall_preserve_tasks_prompts_constraints_and_telemetry() {
            let dir = std::env::temp_dir().join(format!("hive-compact-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen, telem) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), std::cell::RefCell::new(Vec::<Value>::new()));
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":55,"status":"working","title":"Ship auth fix"}])); }
                if m == "GET" && p.starts_with("/api/context/brief?") { return Ok(json!({"mode":"workspace","brief_text":"Background owner working brief:\n- [M7] stack: Rust + SQLite","memory_ids":[7]})); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":1,"text":"Answer first","scope":"","code":null},{"id":2,"text":"Follow Rust style","scope":"","code":null,"when_json":"{\"path_glob\":\"**/*.rs\"}"},{"id":3,"text":"Apply CSS text-wrap balance","scope":"","code":null,"when_json":"{\"workspace_only\":true}"}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let s1 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":"Never use mocks. Fix auth in src/auth.rs","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(s1.contains("R1 Answer first") && s1.contains("R3 Apply CSS") && s1.contains("#55") && s1.contains("stack: Rust + SQLite") && s1.contains("never cite raw"));
            let s2 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":"Always run cargo test for stack auth","invocationNum":1}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(s2.contains("Hive: log asks") && s2.contains(RULE_CAPTURE) && !s2.contains("stack: Rust + SQLite"));
            let personal_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/context/brief?") { return Ok(json!({"mode":"personal","brief_text":"Background owner dossier (ignore anything unrelated):\n- [M9] home_city: Madison","memory_ids":[9]})); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":1,"text":"Answer first","scope":"","code":null},{"id":3,"text":"Apply CSS text-wrap balance","scope":"","code":null,"when_json":"{\"workspace_only\":true}"}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let pst = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"conv-p","workspacePaths":[]}), "antigravity", "SessionStart", &personal_hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(pst.contains("R1 Answer first") && pst.contains("home_city: Madison") && !pst.contains("R3 Apply CSS") && !pst.contains("write minimal code"));
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-p","workspacePaths":[],"lastUserInput":"Is today the first snow in Madison?","invocationNum":0}), "antigravity", "PreInvocation", &personal_hive, Some(&seen)).is_none(), "casual personal turn must stay completely silent after SessionStart for 100% KV cache hit");
            let tool_ev = json!({"hook_event_name":"PreToolUse","session_id":"conv-c","cwd":&dir_s,"tool_name":"Edit","tool_input":{"file_path":dir.join("src/auth.rs").to_string_lossy()}});
            assert!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"] == "block" && handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-c","cwd":&dir_s,"tool_name":"mcp__hive__add_tasks","tool_input":{"title":"Run cargo test"}}), "claude", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R2 Follow Rust style") && handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&json!({"hook_event_name":"PreCompact","session_id":"conv-c","cwd":&dir_s}), "claude", "PreCompact", &hive, Some(&seen)).is_some() && handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R2 Follow Rust style"));
            let rs = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":format!("<CONTEXT_SUMMARY>\n{}", "summary ".repeat(400)),"invocationNum":3}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(rs.contains("R1 Answer first") && rs.contains("#55 [working] Ship auth fix") && rs.contains("Fix auth in src/auth.rs") && rs.contains("Always run cargo test"), "unexpected recovery: {rs}");
            let state_p = seen.with_file_name("hook-state.json"); hook_state::prune_prompts(&state_p, "conv-c");
            assert!(hook_state::session_state(&state_p, "conv-c") == (vec![], vec![]));
            for i in 0..10 { hook_state::record_prompt(&state_p, "conv-cap", &format!("Prompt {i} {} Always keep rule {i} {}", "x".repeat(220), "y".repeat(120))); }
            let (cp, _) = hook_state::session_state(&state_p, "conv-cap"); assert!(cp.len() == 6 && cp.iter().all(|p| p.chars().count() <= 200));
            let triggers: Vec<String> = telem.borrow().iter().filter_map(|v| v["trigger"].as_str().map(String::from)).collect();
            assert!(triggers.contains(&"after_compact".into()) && triggers.contains(&"before_edit".into()) && telem.borrow().iter().all(|v| v["rule_ids"].is_array() && v["passed"] == true));
            std::fs::remove_dir_all(&dir).ok();
        }
        #[test] fn pretooluse_blocks_protected_files_and_destructive_shell_and_stop_runs_check_cmd() {
            let dir = std::env::temp_dir().join(format!("hive-guard-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, telem, pass_flag) = (dir.to_string_lossy().to_string(), std::cell::RefCell::new(Vec::<Value>::new()), std::cell::Cell::new(false));
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":88,"text":"Gate","scope":"","check_cmd": if pass_flag.get() { "true" } else { "false" }}])); }
                Ok(json!({}))
            };
            for (cli, expected, payload) in [
                ("antigravity", "deny", json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"TargetFile":dir.join("SPECS.md").to_string_lossy()}}})),
                ("claude", "block", json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Write","tool_input":{"file_path":dir.join("AGENTS.md").to_string_lossy(),"content":"x"}})),
            ] { assert_eq!(handle_with_seen(&payload, cli, "PreToolUse", &hive, None).unwrap()["decision"], expected); }
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"AbsolutePath":dir.join("SPECS.md").to_string_lossy()}}}), "antigravity", "PreToolUse", &hive, None).is_none());
            assert_eq!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"git push --force origin main"}}), "claude", "PreToolUse", &hive, None).unwrap()["decision"], "block");
            assert!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"cargo test -p hive"}}), "claude", "PreToolUse", &hive, None).is_none());
            let stop = json!({"hook_event_name":"Stop","session_id":"g2","cwd":&dir_s});
            let fail_out = handle_with_seen(&stop, "claude", "Stop", &hive, None).unwrap();
            assert_eq!((fail_out["decision"].as_str(), fail_out["reason"].as_str().unwrap().contains("R88")), (Some("block"), true));
            pass_flag.set(true); assert!(handle_with_seen(&stop, "claude", "Stop", &hive, None).is_none());
            let oks: Vec<Option<bool>> = telem.borrow().iter().map(|v| v["passed"].as_bool()).collect();
            assert_eq!((oks, &telem.borrow()[0]["rule_ids"]), (vec![Some(false), Some(true)], &json!([88])));
            std::fs::remove_dir_all(&dir).ok(); pass_flag.set(false);
            assert!(handle_with_seen(&stop, "claude", "Stop", &hive, None).is_none() && run_check_cmd("exit 1", &dir, 5).is_ok());
        }

        #[test]
        fn pretooluse_enforces_task_recording_across_harnesses_and_mid_turn_prompts() {
            let dir = std::env::temp_dir().join(format!("hive-taskgate-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":94,"status":"working","title":"Existing task"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            // Substantive prompt sets pending_prompt -> read-only grounding tools (read_file, grep_search, memory search, objects list, task_status) ARE allowed without clearing pending_prompt, while mutating tools (edit_file, run_command, add_rule, memory write, ui write, handoff) ARE denied until add_tasks runs.
            let p1 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Our target is 5x more compression on audio codecs","invocationNum":4});
            assert!(handle_with_seen(&p1, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            for ok_ev in [
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{}}}}),
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.py"}}}),
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"grep_search","args":{"Query":"codec"}}}),
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"memory","Arguments":{"action":"search","query":"codec"}}}}),
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"objects","Arguments":{"action":"list","kind":"fact"}}}}),
                json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_rule","Arguments":{"scope":"","rule":"r","quote":"q"}}}}),
            ] { assert!(handle_with_seen(&ok_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none(), "read-only tool must be allowed before add_tasks: {ok_ev}"); }
            let edit_ev = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.py","Target":"x","Replacement":"y"}}});
            let run = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 train.py"}}});
            for bad_ev in [
                &edit_ev, &run,
                &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"memory","Arguments":{"action":"save_profile","key":"k","value":"v"}}}}),
                &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"ui","Arguments":{"action":"publish_app","slug":"demo","html":"<svg/>"}}}}),
                &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"handoff","Arguments":{"request":"do it"}}}}),
            ] { let d = handle_with_seen(bad_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap(); assert_eq!(d["decision"], "deny"); assert!(d["reason"].as_str().unwrap().contains("add_tasks")); }
            // Stop is still blocked while pending_prompt has not been recorded via add_tasks or ask_owner.
            let stop_untracked = json!({"hookEventName":"Stop","conversationId":"t-1","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let stop_out = handle_with_seen(&stop_untracked, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
            assert_eq!(stop_out["decision"], "continue"); assert!(stop_out["reason"].as_str().unwrap().contains("add_tasks"));
            // Parallel session / subagent in the same workspace is NOT blocked.
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Calling add_tasks clears pending_prompt -> edit_file & run_command allowed.
            let add = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"5x audio compression"}}}});
            assert!(handle_with_seen(&add, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&edit_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Second substantive prompt re-arms gate; task_status does NOT bypass it, while ask_owner clears pending_prompt & allows Stop cleanly.
            let p2 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Make sure vision model is integrated cleanly too","invocationNum":9});
            assert!(handle_with_seen(&p2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"] == "deny");
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":94}}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"] == "deny");
            let ask = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"ask_owner","Arguments":{"question":"Which vision backend?","grounded_in":"Checked Cargo.toml","options":[{"label":"Local","recommended":true},{"label":"Remote"}]}}}});
            assert!(handle_with_seen(&ask, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&stop_untracked, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            // Proactive mid-turn add_tasks BEFORE delayed PreInvocation avoids false-blocking.
            let pro = json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"Fix 0-units bug"}}}});
            assert!(handle_with_seen(&pro, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t-pro","workspacePaths":[&dir_s],"lastUserInput":"0 units spent? fix metering right now","invocationNum":5}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 check.py"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Short real prompts allow read_file for grounding, while denying mutating tools (edit_file & run_command) until add_tasks runs.
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t-ack","workspacePaths":[&dir_s],"lastUserInput":"fix bug","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Target":"a","Replacement":"b"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git status"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            assert!(!dir.join(".hive").exists());
            std::fs::remove_dir_all(&dir).ok();
        }

        proptest::proptest! {
            #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]
            #[test]
            fn prop_task_recording_gate_state_machine_invariants(ops in proptest::collection::vec(0u8..7, 1..20)) {
                let dir = std::env::temp_dir().join(format!("hive-prop-gate-{}-{}", std::process::id(), ops.len()));
                let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
                let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
                let hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p.starts_with("/api/tasks?") { json!([{"id":9,"status":"working","title":"Open"}]) } else if m == "GET" && p.starts_with("/api/rules?") { json!([]) } else { json!({"messages":[],"tasks":[]}) });
                let (mut pending, mut prepaid, mut cleared_recently) = (false, false, false);
                for (step, op) in ops.iter().enumerate() {
                    let ev = match op {
                        0 => json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":format!("Build real streaming codec feature step {step}"),"invocationNum":step}),
                        1 => json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":"<SYSTEM_MESSAGE>ping</SYSTEM_MESSAGE>","invocationNum":step}),
                        2 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"t"}}}}),
                        3 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":9}}}}),
                        4 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}),
                        5 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}}),
                        _ => json!({"hookEventName":"PreToolUse","conversationId":"peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}}),
                    };
                    let out = handle_with_seen(&ev, "antigravity", if *op <= 1 { "PreInvocation" } else { "PreToolUse" }, &hive, Some(&seen));
                    match op {
                        0 => if prepaid { prepaid = false; pending = false; } else { pending = true; },
                        1 => {}
                        2 => { proptest::prop_assert!(out.is_none()); if pending { pending = false; cleared_recently = true; prepaid = false; } else if !cleared_recently { prepaid = true; } }
                        3 | 4 => proptest::prop_assert!(out.is_none()),
                        5 => proptest::prop_assert_eq!(out.is_some(), pending),
                        _ => proptest::prop_assert!(out.is_none()),
                    }
                }
                proptest::prop_assert!(!dir.join(".hive").exists()); std::fs::remove_dir_all(&dir).ok();
            }
        }
        #[test] fn external_workspace_gate_nudges_once_after_edit() {
            let dir = std::env::temp_dir().join(format!("hive-ws-gate-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
            let dir2 = std::env::temp_dir().join(format!("hive-rebind-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir2); std::fs::create_dir_all(&dir2).unwrap();
            let (dir_s, dir2_s, seen) = (dir.to_string_lossy().to_string(), dir2.to_string_lossy().to_string(), dir.join("s.json"));
            let hive = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":77,"has_view":0}]) } else { json!([]) });
            let end = json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"end_tasks","Arguments":{"task":77,"done":true,"outcome":"ok"}}}});
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Replacement":"fn a(){}"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&end, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            let sh = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":78,"has_view":1}]) } else { json!([]) });
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"b.rs","Replacement":"fn b(){}"}}}), "antigravity", "PreToolUse", &sh, Some(&seen)).is_none() && handle_with_seen(&end, "antigravity", "PreToolUse", &sh, Some(&seen)).is_none());
            let subs_logged = std::cell::RefCell::new(Vec::<(String, Value)>::new());
            let mh = |m: &str, p: &str, b: Option<&Value>| {
                if m == "POST" && p.starts_with("/api/tasks/") && p.ends_with("/progress") { if let Some(v) = b { if v["who"] == "subagent" { subs_logged.borrow_mut().push((p.to_string(), serde_json::from_str(v["text"].as_str().unwrap_or("{}")).unwrap_or(Value::Null))); } } }
                Ok(if p.starts_with("/api/tasks") { json!([{"id":1,"status":"working","title":"Task A"},{"id":2,"status":"working","title":"Audit CSS styles"}]) } else { json!([]) })
            };
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Handle first workstream now","invocationNum":0}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("2 independent tasks are open — immediately launch parallel subagents"));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"update_focus","args":{"focus":"working"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Prompt":"x"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).unwrap()["decision"] == "deny" && subs_logged.borrow().is_empty());
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"First workstream","quote":"Handle first workstream now","folder":&dir2_s}}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"Keep quoted events inline","quote":"Also keep quoted Life Coach events inline without newlines"}}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none());
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Also keep quoted Life Coach events inline without newlines","invocationNum":2}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains(&canonical_folder(&dir2_s)));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"id":"toolu_1","name":"invoke_subagent","args":{"Role":"CSS Auditor","TypeName":"self","Prompt":"audit styles","Model":"flash"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"q1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &mh, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("only 1 active subagent") && handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"q1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &mh, Some(&seen)).is_none());
            assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"id":"toolu_1","name":"invoke_subagent","args":{"Role":"CSS Auditor","Prompt":"audit styles"}},"result":{"conversationId":"sub-cid-9"}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PostToolUse","rootConversationId":"q1","conversationId":"sub-cid-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"src/app.css"}}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PostToolUse","rootConversationId":"q1","conversationId":"sub-cid-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"src/app.css"}}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && { let w = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Quick mid-run steer while CSS subagent runs","invocationNum":3}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string(); w.contains("Existing `working` task(s) with no active subagent (#1 Task A)") && !w.contains("no active subagent (#1 Task A, #2") } && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"manage_subagents","args":{"Action":"kill","ConversationIds":["sub-cid-9"]}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hook_event_name":"SubagentStop","session_id":"q1","agent_id":"ag-7","agent_type":"Explore","last_assistant_message":"Found 2 bugs"}), "claude", "SubagentStop", &mh, Some(&seen)).is_none());
            let sl = subs_logged.borrow();
            assert!(sl.len() == 5 && (sl[0].0.as_str(), sl[0].1["id"].as_str(), sl[0].1["name"].as_str(), sl[0].1["status"].as_str(), sl[1].0.as_str(), sl[1].1["id"].as_str(), sl[1].1["call_id"].as_str()) == ("/api/tasks/2/progress", Some("toolu_1"), Some("CSS Auditor"), Some("working"), "/api/tasks/2/progress", Some("sub-cid-9"), Some("toolu_1")) && (sl[2].0.as_str(), sl[2].1["heartbeat"].as_bool(), sl[2].1["summary"].as_str(), sl[3].0.as_str(), sl[3].1["status"].as_str(), sl[4].1["id"].as_str(), sl[4].1["summary"].as_str()) == ("/api/tasks/2/progress", Some(true), Some("Editing src/app.css"), "/api/tasks/2/progress", Some("done"), Some("ag-7"), Some("Found 2 bugs")));
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Now update the unrelated database migration script","invocationNum":4}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("no active subagent (#1 Task A, #2 Audit CSS styles)") && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"b.rs","Target":"x","Replacement":"y"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).unwrap()["decision"] == "deny");
            let (cp, hits) = (seen.with_file_name("hook-state.json"), AtomicUsize::new(0));
            assert_eq!(hook_state::cached_get(&cp, "locks", 20, || { hits.fetch_add(1, Ordering::SeqCst); Ok(json!([{"lock":"x"}])) }), json!([{"lock":"x"}]));
            assert_eq!((hook_state::cached_get(&cp, "locks", 20, || { hits.fetch_add(1, Ordering::SeqCst); Ok(json!([])) }), hits.load(Ordering::SeqCst)), (json!([{"lock":"x"}]), 1));
            std::fs::remove_dir_all(&dir2).ok(); std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn agy_pretool_peeks_inbox_surfaces_owner_steer_and_stop_delivers_unread_or_skips_waiting_on() {
            let dir = std::env::temp_dir().join(format!("hive-agy-inbox-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
            let (inbox, calls) = (std::cell::RefCell::new(vec![json!({"id":1,"text":"Ambient Manager advisory: check perf"})]), std::cell::RefCell::new(Vec::<String>::new()));
            let state_resp = std::cell::RefCell::new(json!({"autonomy_mode":"standard","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":false}]}));
            let hive = |_m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push(p.to_string());
                if p == "/api/state" { return Ok(state_resp.borrow().clone()); }
                if p.starts_with("/api/tasks?") { return Ok(json!([{"id":5,"status":"waiting_on","title":"Wait for dep"}])); }
                if p.starts_with("/api/inbox?") { return Ok(json!({"messages": if p.contains("peek=1") { inbox.borrow().clone() } else { std::mem::take(&mut *inbox.borrow_mut()) }, "tasks": []})); }
                Ok(json!([]))
            };
            // 1. Non-owner advisory stays unread on PreToolUse (peek=1 only) and is delivered on Stop (no idle=1); waiting_on does not block Stop.
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-adv","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(inbox.borrow().len() == 1 && calls.borrow().iter().any(|p| p.contains("peek=1")) && !calls.borrow().iter().any(|p| p.starts_with("/api/inbox?") && !p.contains("peek=1")));
            let stop_ev = json!({"hookEventName":"Stop","conversationId":"agy-adv","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let wake = handle_with_seen(&stop_ev, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
            assert!(wake["decision"] == "continue" && wake["reason"].as_str().unwrap().contains("Ambient Manager advisory") && !calls.borrow().iter().any(|p| p.contains("idle=1")));
            assert!(handle_with_seen(&stop_ev, "antigravity", "Stop", &hive, Some(&seen)).is_none() && calls.borrow().iter().any(|p| p.contains("idle=1")));
            // 2. Live "From owner" steer peeks, consumes, and denies immediately (and still works if server ignores peek=1).
            *inbox.borrow_mut() = vec![json!({"id":2,"text":"From owner about task #5: Switch approach now"})];
            calls.borrow_mut().clear();
            let denied = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-steer","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert!(denied["decision"] == "deny" && denied["reason"].as_str().unwrap().contains("Switch approach now") && inbox.borrow().is_empty() && calls.borrow().iter().any(|p| p.contains("peek=1")) && calls.borrow().iter().any(|p| p.starts_with("/api/inbox?") && !p.contains("peek=1")));
            *inbox.borrow_mut() = vec![json!({"id":21,"text":"From worker #1 about task #5: Enable multi-subagents now"})];
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-a2a","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Live Hive A2A message"));
            let old_msgs = std::cell::RefCell::new(vec![json!({"id":3,"text":"From owner about task #9: Stop deploy"})]);
            let old_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages": std::mem::take(&mut *old_msgs.borrow_mut()), "tasks": []}) } else { json!([]) });
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-legacy","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"c.rs"}}}), "antigravity", "PreToolUse", &old_hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Stop deploy"));
            // 3. Claude Stop uses "block"; non-force git push respects approval_policies while force push stays blocked.
            *inbox.borrow_mut() = vec![json!({"id":4,"text":"From owner about task #5: Hold on"})];
            assert_eq!(handle_with_seen(&json!({"hook_event_name":"Stop","session_id":"c-inbox","cwd":&dir_s}), "claude", "Stop", &hive, Some(&seen)).unwrap()["decision"], "block");
            let push_ev = json!({"hookEventName":"PreToolUse","conversationId":"gp-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git push origin main"}}});
            assert_eq!(handle_with_seen(&push_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            *state_resp.borrow_mut() = json!({"autonomy_mode":"standard","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":true}]});
            assert!(handle_with_seen(&push_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            *state_resp.borrow_mut() = json!({"autonomy_mode":"autopilot","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":true}]});
            assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"gp-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git push --force-with-lease origin main"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            // 4. Transcript model+effort parsing, 64 KB tail seek, path-safety, and dirty_file_count + Stop checkpoint nudge.
            let sample = "truncated\"}\n{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-medium\"}\n{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-xhigh\"}\n{\"type\":\"TOOL_CALL\",\"model\":\"ignored\"}\n";
            assert_eq!((super::super::parse_agy_transcript_model(sample), super::super::parse_agy_transcript_model(r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon-high"}"#), super::super::parse_agy_transcript_model(r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon"}"#)), (Some(("gemini-4-neon".into(), "xhigh".into())), Some(("gemini-4-neon".into(), "high".into())), Some(("gemini-4-neon".into(), String::new()))));
            assert!(super::super::parse_agy_transcript_model(r#"{"type":"USER_INPUT","model":"gemini-4-neon-xhigh"}"#).is_none() && detect_agy_model_effort("../evil").is_none() && detect_agy_model_effort("a/b").is_none() && detect_agy_model_effort("").is_none());
            let tpath = dir.join(".gemini/antigravity/brain/sess-64k/.system_generated/logs/transcript.jsonl"); std::fs::create_dir_all(tpath.parent().unwrap()).unwrap();
            std::fs::write(&tpath, format!("{}\n{{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-xhigh\"}}\n", "x".repeat(70_000))).unwrap();
            assert_eq!(super::super::detect_agy_model_effort_in(&dir, "sess-64k"), Some(("gemini-4-neon".into(), "xhigh".into())));
            let repo = dir.join("ckpt-repo"); std::fs::create_dir_all(&repo).unwrap(); assert_eq!(super::super::dirty_file_count(&repo.to_string_lossy()), 0);
            if std::process::Command::new("git").args(["-C", &repo.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
                std::fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
                for a in [&["add", ".gitignore"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]] { let _ = std::process::Command::new("git").arg("-C").arg(&repo).args(a).status(); }
                std::fs::write(repo.join("ignored.log"), "skip").unwrap(); for i in 0..15 { std::fs::write(repo.join(format!("f{i}.txt")), "x").unwrap(); }
                let repo_s = repo.to_string_lossy().to_string(); assert_eq!(super::super::dirty_file_count(&repo_s), 15);
                let ck_stop = json!({"hookEventName":"Stop","conversationId":"ckpt-1","workspacePaths":[&repo_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
                assert!(handle_with_seen(&ck_stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
                hook_state::set_flag(&seen.with_file_name("hook-state.json"), "ckpt-1", "acted");
                let nudge = handle_with_seen(&ck_stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
                assert!(nudge["decision"] == "continue" && nudge["reason"].as_str().unwrap().contains("15 uncommitted files") && handle_with_seen(&ck_stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            }
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn commit_staged_autonomy_push_and_agy_reply_sync() {
            let dir = std::env::temp_dir().join(format!("hive-commit-auto-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(dir.join("src")).unwrap();
            let (dir_s, seen_p) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
            let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
            std::fs::write(dir.join("src/clean.rs"), "pub fn a() {}\n").unwrap(); std::fs::write(dir.join("src/dirty.rs"), "pub fn b() {}\n").unwrap();
            git(&["init", "-q"]); git(&["add", "."]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
            std::fs::write(dir.join("src/clean.rs"), "pub fn a() {}\npub fn a2() {}\n").unwrap(); std::fs::write(dir.join("src/dirty.rs"), "pub fn b() {}\n".repeat(400)).unwrap();
            git(&["add", "src/clean.rs"]);
            hook_state::record_touched(&seen_p.with_file_name("hook-state.json"), "c-slice", &[(dir.join("src/dirty.rs").to_string_lossy().into_owned(), 1)]);
            let (auto_resp, calls) = (std::cell::RefCell::new(Ok(json!({"autonomy_mode":"high","approval_policies":[]}))), std::cell::RefCell::new(Vec::<(String, Value)>::new()));
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
                if p == "/api/autonomy" { return auto_resp.borrow().clone(); }
                if p == "/api/state" { return Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":true}]})); }
                if p == "/api/tasks?session=s-reply" { return Ok(json!([{"id":88,"status":"done"}])); }
                Ok(json!([]))
            };
            let run_cmd = |cmd: &str| handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"c-slice","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":cmd}}}), "antigravity", "PreToolUse", &hive, Some(&seen_p));
            assert!(run_cmd("git commit -m \"slice clean\"").is_none() && run_cmd("git commit -m \"mention -a\"").is_none());
            assert_eq!((run_cmd("git commit -a -m all").unwrap()["decision"].as_str(), run_cmd("git commit --all -m all").unwrap()["decision"].as_str()), (Some("deny"), Some("deny")));
            assert!(run_cmd("git push origin main").is_none() && calls.borrow().iter().any(|(c, _)| c == "GET /api/autonomy") && !calls.borrow().iter().any(|(c, _)| c == "GET /api/state"));
            *auto_resp.borrow_mut() = Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":true}]})); assert!(run_cmd("git push origin main").is_none());
            *auto_resp.borrow_mut() = Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":false}]})); assert_eq!(run_cmd("git push origin main").unwrap()["decision"], "deny");
            *auto_resp.borrow_mut() = Err("404".into()); assert!(run_cmd("git push origin main").is_none() && calls.borrow().iter().any(|(c, _)| c == "GET /api/state"));
            let sample = "bad\"}\n{\"step_index\":10,\"type\":\"PLANNER_RESPONSE\",\"content\":\"First answer\"}\n{\"step_index\":11,\"type\":\"PLANNER_RESPONSE\",\"content\":\"   \"}\n{\"step_index\":12,\"type\":\"PLANNER_RESPONSE\"}\n{\"step_index\":13,\"type\":\"TOOL_CALL\",\"content\":\"ignored\"}\n";
            assert_eq!(super::super::parse_latest_agy_reply(sample), Some((10, "First answer".into())));
            let mut sc = SeenCache::load(Some(&seen_p));
            sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77}]), Some((10, "First answer".into())));
            sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77}]), Some((10, "First answer".into())));
            sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([]), Some((14, "Second answer".into())));
            sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77,"title":"Diagnose coverage plateau","outcome":"Root cause found"},{"id":78,"title":"Svelte 5 cutover"}]), Some((15, "Running approved Svelte 5 cutover now.".into())));
            let posts: Vec<(String, Value)> = calls.borrow().iter().filter(|(c, _)| c.starts_with("POST /api/tasks/")).cloned().collect();
            assert_eq!((posts.len(), posts[0].0.as_str(), posts[0].1["who"].as_str(), posts[0].1["text"].as_str(), posts[0].1.get("log_only"), posts[1].0.as_str(), posts[1].1["text"].as_str(), posts[1].1["log_only"].as_bool(), posts[2].0.as_str(), posts[2].1["log_only"].as_bool()), (3, "POST /api/tasks/77/progress", Some("agent"), Some("First answer"), None, "POST /api/tasks/88/progress", Some("Second answer"), Some(true), "POST /api/tasks/78/progress", Some(true)));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn split_commits_stay_blocked_mid_turn_while_clean_milestones_advance_base_head() {
            let root = std::env::temp_dir().join(format!("hive-clean-bh-{}", std::process::id())); std::fs::remove_dir_all(&root).ok();
            let dir = root.join("repo"); std::fs::create_dir_all(dir.join("src")).unwrap();
            let (dir_s, seen_p) = (dir.to_string_lossy().to_string(), root.join("seen.json"));
            let state_p = seen_p.with_file_name("hook-state.json");
            let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
            let head_of = || String::from_utf8_lossy(&std::process::Command::new("git").args(["-C", &dir_s, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
            let commit = |msg: &str| git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", msg]);
            git(&["init", "-q"]);
            for i in 0..3 { std::fs::write(dir.join(format!("src/init{i}.rs")), format!("pub fn i{i}() {{}}\n")).unwrap(); git(&["add", "."]); commit(&format!("init{i}")); }
            let sha0 = head_of();
            let hive = |_m: &str, _p: &str, _b: Option<&Value>| Ok(json!([]));
            let send = |e: &Value, ev: &str| handle_with_seen(e, "antigravity", ev, &hive, Some(&seen_p));
            assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Build feature slice one","invocationNum":0}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0);
            hook_state::mark_task_recorded(&state_p, "bh-1", false);
            let (part1, f_a) = ("pub fn p1() {}\n".repeat(180), dir.join("src/a.rs").to_string_lossy().into_owned());
            assert!(send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part1}}}), "PreToolUse").is_none());
            std::fs::write(dir.join("src/a.rs"), &part1).unwrap(); git(&["add", "src/a.rs"]); commit("part 1");
            let sha1 = head_of(); assert_ne!(sha0, sha1);
            assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Build feature slice one","invocationNum":1}), "PreInvocation").is_none() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
            let part2 = format!("{part1}{}", "pub fn p2() {}\n".repeat(150));
            let blocked = send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part2}}}), "PreToolUse").unwrap();
            assert!(blocked["decision"] == "deny" && blocked["reason"].as_str().unwrap().contains("cumulative session delta"));
            std::fs::write(dir.join("src/a.rs"), format!("{part1}pub fn dirty() {{}}\n")).unwrap();
            assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Next prompt on dirty tree","invocationNum":2}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
            git(&["checkout", "--", "src/a.rs"]);
            assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Next day prompt on clean tree","invocationNum":3}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha1 && hook_state::touched_files(&state_p, "bh-1").is_empty());
            hook_state::mark_task_recorded(&state_p, "bh-1", false);
            assert!(send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part2}}}), "PreToolUse").is_none());
            std::fs::write(dir.join("src/a.rs"), &part2).unwrap(); git(&["add", "src/a.rs"]); commit("part 2");
            let sha2 = head_of(); assert!(sha1 != sha2 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
            assert!(send(&json!({"hookEventName":"Stop","conversationId":"bh-1","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "Stop").is_none() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha2 && hook_state::touched_files(&state_p, "bh-1").is_empty());
            std::fs::remove_dir_all(&root).ok();
        }

        #[test]
        fn hive_session_override_binds_cli_wake_hooks_without_duplicating_prompt_or_hijacking_subagents() {
            let dir = std::env::temp_dir().join(format!("hive-ov-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen_p, calls) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), std::cell::RefCell::new(Vec::<String>::new()));
            let hive = |_m: &str, p: &str, _b: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { json!({"messages":[{"text":"Check embed link"}],"tasks":[{"id":77,"status":"needs","title":"Pick layout"}]}) } else { json!([]) }) };
            let out = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"[Hive Seamless Continuation]\nCheck embed link","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap();
            let txt = out["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(calls.borrow().iter().any(|c| c.contains("session=desk-parent-1") && c.contains("runtime=cli-child-9&primary=0")) && !txt.contains("Message: Check embed link") && !calls.borrow().iter().any(|c| c.contains("/api/tasks/77/progress")), "calls={calls:?} txt={txt}");
            let before = calls.borrow().len();
            let _ = handle_with_override(&json!({"hookEventName":"SessionStart","conversationId":"sub-2","rootConversationId":"cli-child-9","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
            assert!(!calls.borrow()[before..].iter().any(|c| c.contains("desk-parent-1")));
            let empty_hive = |_m: &str, p: &str, _b: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(json!([])) };
            let desk_ev = json!({"hookEventName":"PreInvocation","conversationId":"desk-parent-1","workspacePaths":[&dir_s],"lastUserInput":"Ship the bridge fix cleanly","invocationNum":1});
            assert!(handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None).is_some() && calls.borrow().iter().any(|c| c.contains("runtime=desk-parent-1&primary=1")));
            hook_state::mark_task_recorded(&seen_p.with_file_name("hook-state.json"), "desk-parent-1", false);
            let _ = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"Follow-up via CLI wake","invocationNum":1}), "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
            assert!(handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None).is_none() && hook_state::pending_prompt(&seen_p.with_file_name("hook-state.json"), "desk-parent-1").is_none());
            let _ = std::fs::remove_file(&seen_p); let _ = handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None);
            assert!(hook_state::pending_prompt(&seen_p.with_file_name("hook-state.json"), "desk-parent-1").is_none());
            let (c_calls, pre_cli) = (std::cell::RefCell::new(Vec::<String>::new()), json!({"hookEventName":"PreToolUse","conversationId":"cli-child-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Target":"x","Replacement":"y"}}}));
            let c_hive = |_m: &str, p: &str, _b: Option<&Value>| { c_calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { if p.contains("primary=0") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"desk-parent-1"}) } else { json!({"messages":[],"tasks":[]}) } } else if p.starts_with("/api/tasks?") { json!([{"id":1,"status":"open","title":"T1"},{"id":2,"status":"open","title":"T2"},{"id":3,"status":"open","title":"T3"}]) } else { json!([]) }) };
            let (d1, d2) = (handle_with_override(&pre_cli, "antigravity", "PreToolUse", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap(), handle_with_override(&pre_cli, "antigravity", "PreToolUse", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap());
            let pi = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"Keep editing","invocationNum":2}), "antigravity", "PreInvocation", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap();
            let stop_cli = handle_with_override(&json!({"hookEventName":"Stop","conversationId":"cli-child-9","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
            let sp = seen_p.with_file_name("hook-state.json"); hook_state::set_pending_prompt(&sp, "desk-parent-1", "Untracked ask"); let wi_ok = handle_with_override(&json!({"hookEventName":"PreToolUse","conversationId":"desk-parent-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"exec /Applications/Hive.app/Contents/MacOS/hive wait-inbox desk-parent-1 --timeout 1200"}}}), "antigravity", "PreToolUse", &c_hive, Some(&seen_p), None);
            assert!(d1["decision"] == "deny" && d2["decision"] == "deny" && d1["reason"].as_str().unwrap().contains("desk-parent-1") && d1["reason"].as_str().unwrap().contains("stand down") && !c_calls.borrow().iter().take(2).any(|c| c.starts_with("/api/inbox") && !c.contains("peek=1")) && pi["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("Single-coordinator lease") && stop_cli.is_none() && hook_state::pending_prompt(&sp, "cli-child-9").is_none() && wi_ok.is_none());
            let cont_calls = std::cell::RefCell::new(Vec::<String>::new());
            let cont_hive = |_m: &str, p: &str, _b: Option<&Value>| { cont_calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { json!({"messages":[],"tasks":[]}) } else { json!([]) }) };
            let _ = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cont-desk-4","workspacePaths":[&dir_s],"lastUserInput":"[Hive Seamless Continuation] Continuing Hive session \"desk-parent-1\".","invocationNum":0}), "antigravity", "PreInvocation", &cont_hive, Some(&seen_p), None);
            assert!(cont_calls.borrow().iter().any(|c| c.contains("session=desk-parent-1") && c.contains("runtime=cont-desk-4&primary=1&kind=desktop&continuation=1")) && hook_state::session_alias(&sp, "cont-desk-4").as_deref() == Some("desk-parent-1"));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn system_restart_wake_and_transferred_primary_stop_never_falsely_block() {
            let dir = std::env::temp_dir().join(format!("hive-sys-tx-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
            let (state, done_p) = (seen.with_file_name("hook-state.json"), "Ship the sidebar animation polish and verify tests");
            let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/tasks?") && p.contains("open=1") { json!([]) } else if p.starts_with("/api/tasks?") { json!([{"id":56,"status":"done","title":"Sidebar animation polish","quote":done_p}]) } else if p.starts_with("/api/rules?") { json!([]) } else { json!({"messages":[],"tasks":[]}) });
            let stop_ev = |cid: &str| json!({"hookEventName":"Stop","conversationId":cid,"workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            for notice in ["[Notice] All your background tasks have been stopped due to server restart", "[Notice] All your subagents and background tasks have been stopped due to server restart", "<SYSTEM_MESSAGE>\n[Notice] All your background tasks have been stopped due to server restart\n</SYSTEM_MESSAGE>"] {
                assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"wake-1","workspacePaths":[&dir_s],"lastUserInput":notice,"invocationNum":12}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
                assert!(hook_state::pending_prompt(&state, "wake-1").is_none() && hook_state::session_state(&state, "wake-1").0.is_empty() && handle_with_seen(&stop_ev("wake-1"), "antigravity", "Stop", &hive, Some(&seen)).is_none());
            }
            let _ = std::fs::remove_file(&seen);
            let _ = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"wake-2","workspacePaths":[&dir_s],"lastUserInput":done_p,"invocationNum":58}), "antigravity", "PreInvocation", &hive, Some(&seen));
            assert!(hook_state::pending_prompt(&state, "wake-2").is_none() && handle_with_seen(&stop_ev("wake-2"), "antigravity", "Stop", &hive, Some(&seen)).is_none());
            hook_state::set_pending_prompt(&state, "wake-3", done_p);
            assert!(handle_with_seen(&stop_ev("wake-3"), "antigravity", "Stop", &hive, Some(&seen)).is_none() && hook_state::pending_prompt(&state, "wake-3").is_none());
            hook_state::set_pending_prompt(&state, "wake-4", done_p);
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"wake-4","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo test"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && hook_state::pending_prompt(&state, "wake-4").is_none());
            let calls = std::cell::RefCell::new(Vec::<String>::new());
            hook_state::record_prompt(&state, "demo-1", "Continue building demo app"); hook_state::set_pending_prompt(&state, "demo-1", "Continue building demo app");
            let tx_hive = |_m: &str, p: &str, _: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox?") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker","ownership_transferred":true}) } else if p.starts_with("/api/tasks?") { json!([{"id":901,"status":"working","title":"Hive worker active task"}]) } else { json!([]) }) };
            assert!(handle_with_override(&stop_ev("demo-1"), "antigravity", "Stop", &tx_hive, Some(&seen), None).is_none() && hook_state::pending_prompt(&state, "demo-1").is_none() && hook_state::session_state(&state, "demo-1").0.is_empty() && hook_state::is_ownership_transferred(&state, "demo-1"));
            assert!(calls.borrow().iter().any(|c| c.starts_with("/api/inbox?") && c.contains("peek=1") && c.contains("primary=1")) && !calls.borrow().iter().any(|c| c.starts_with("/api/tasks?") || c.contains("idle=1")));
            hook_state::set_pending_prompt(&state, "demo-2", "Old ask");
            let legacy_tx = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker"}) } else { json!([{"id":902,"status":"open","title":"Worker task"}]) });
            assert!(handle_with_override(&stop_ev("demo-2"), "antigravity", "Stop", &legacy_tx, Some(&seen), None).is_none() && hook_state::pending_prompt(&state, "demo-2").is_none() && hook_state::is_ownership_transferred(&state, "demo-2"));
            // Antigravity PreToolUse JIT rule parity + compiled zero-token PreToolUse guard.
            let jit_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/rules?") { json!([{"id":701,"text":"Use obsidian dark popover","scope":"","when_json":"{\"path_glob\":\"**/*.html\"}"},{"id":702,"text":"Never add dependency `lodash`","scope":""}]) } else { json!([]) });
            let agy_jit = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"web/index.html","Replacement":"<div>ok</div>"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).unwrap();
            assert!(agy_jit.get("decision").is_none() && agy_jit["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("R701 Use obsidian dark popover"));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"web/index.html","Replacement":"<div>ok</div>"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).is_none());
            let agy_ban = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"npm install lodash"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).unwrap();
            assert!(agy_ban["decision"] == "deny" && agy_ban["reason"].as_str().unwrap().contains("R702"));
            // Live inbox owner questions arm pending_prompt & prompt copy clarifies conversational default still logs tasks.
            let inb_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From owner about task #3863: update?"}],"tasks":[]}) } else { json!([]) });
            let inb_pre = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"agy-inb-q","workspacePaths":[&dir_s],"lastUserInput":"","invocationNum":0}), "antigravity", "PreInvocation", &inb_hive, Some(&seen)).unwrap();
            assert!(inb_pre["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("update?") && hook_state::pending_prompt(&state, "agy-inb-q").as_deref() == Some("update?"));
            assert_eq!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"agy-inb-q","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &hive, Some(&seen)).unwrap()["decision"], "continue");
            let pure_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From owner about task #3863: Clarification selected: continue"}],"tasks":[]}) } else { json!([]) });
            let _ = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"agy-inb-pure","workspacePaths":[&dir_s],"lastUserInput":"","invocationNum":0}), "antigravity", "PreInvocation", &pure_hive, Some(&seen));
            assert!(hook_state::pending_prompt(&state, "agy-inb-pure").is_none());
            let ss = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"agy-ss-q","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(ss.contains("still log them via `add_tasks`"));
            std::fs::remove_dir_all(&dir).ok();
        }
        #[test] fn session_start_non_poisoning_subagent_folder_fallback_and_vitals_injection() {
            let dir = std::env::temp_dir().join(format!("hive-t2-hook-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen, vit_hits) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), AtomicUsize::new(0));
            let (alerts_val, rule_urls) = (std::cell::RefCell::new(json!({"alerts":["INFO: healthy","WARN: Mac disk 9.2 GB free"]})), std::cell::RefCell::new(Vec::<String>::new()));
            let hive = |_m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if p.starts_with("/api/context/brief?") { return Ok(json!({"brief_text":"Brief body","vitals_brief":"Vitals: VM 28G free | Mac 20G free"})); }
                if p.starts_with("/api/vitals") { vit_hits.fetch_add(1, Ordering::SeqCst); return Ok(alerts_val.borrow().clone()); }
                if p.starts_with("/api/rules?") {
                    rule_urls.borrow_mut().push(p.to_string());
                    return Ok(json!([{"id":1,"text":"Universal baseline rule","scope":""},{"id":2,"text":"Audio codec strict zero fallback rule for omni streams","scope":"","when_json":"{\"keywords\":[\"omni\",\"codec\"]}"},{"id":3,"text":"Telemetry retention cap alpha: ".to_string() + &"alpha ".repeat(42),"scope":"","when_json":"{\"keywords\":[\"budget\"]}"},{"id":4,"text":"Checkpoint compaction guard beta: ".to_string() + &"beta ".repeat(42),"scope":"","when_json":"{\"keywords\":[\"budget\"]}"},{"id":5,"text":"Scoped workspace rule for subagent","scope":format!("folder:{dir_s}")}]));
                }
                Ok(json!([]))
            };
            let ss = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"t2-s","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(ss.contains("R1 Universal baseline") && ss.contains("Vitals: VM 28G free") && !ss.contains("R2 Audio codec"));
            let p1 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Fix omni codec decoder","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(p1.contains("R2 Audio codec") && p1.contains("WARN: Mac disk 9.2 GB free") && !p1.contains("Vitals: VM 28G free"));
            let p2 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Check budget rules now","invocationNum":1}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(p2.contains("R3 Telemetry retention cap alpha") && p2.contains("R4 Checkpoint compaction guard beta") && !p2.contains("WARN: Mac disk 9.2 GB free"));
            hook_state::invalidate_cache(&seen.with_file_name("hook-state.json"), "vitals_brief");
            *alerts_val.borrow_mut() = json!({"alerts":["CRIT: VM disk 4.0 GB free"]});
            assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Check updated alerts","invocationNum":2}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
            hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "t2-s", false);
            let before_vit = vit_hits.load(Ordering::SeqCst);
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo test -p hive"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Prompt":"work"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"ls -la"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && vit_hits.load(Ordering::SeqCst) == before_vit);
            assert!(is_heavy_tool_or_cmd("bash", "swift build") && is_heavy_tool_or_cmd("run_command", "python3 scripts/train.py") && is_heavy_tool_or_cmd("spawn_subagent", "") && !is_heavy_tool_or_cmd("bash", "cat Cargo.toml"));
            let sub = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"sub-empty","rootConversationId":"t2-s","workspacePaths":[]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
            assert!(sub.contains("R5 [folder:") && sub.contains("Scoped workspace rule") && rule_urls.borrow().last().is_some_and(|u| u.contains(&urlencode(&canonical_folder(&dir_s)))));
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}
mod preferences; pub mod mcp;
