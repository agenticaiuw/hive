//! Harness detection and MCP/hook configuration wiring for Antigravity, Claude Code, Codex, Cursor, Gemini, and T3.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

type HookEventSpec = (&'static str, &'static str, bool);

const CLAUDE_EVENTS: &[HookEventSpec] = &[
    ("SessionStart", "SessionStart", false),
    ("UserPromptSubmit", "UserPromptSubmit", false),
    ("PreToolUse", "PreToolUse", true),
    ("PostToolUse", "PostToolUse", false),
    ("SubagentStop", "SubagentStop", false),
    ("PreCompact", "PreCompact", false),
    ("Stop", "Stop", false),
];
const GEMINI_EVENTS: &[HookEventSpec] = &[
    ("SessionStart", "SessionStart", false),
    ("BeforeAgent", "UserPromptSubmit", false),
    ("BeforeTool", "PreToolUse", true),
    ("PreCompress", "PreCompact", false),
    ("AfterAgent", "Stop", false),
];
const AGY_EVENTS: &[(&str, u64)] = &[("SessionStart", 15), ("PreInvocation", 30), ("Stop", 15)];

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).ok_or("No home directory.".into())
}

fn hive_bin() -> String {
    #[cfg(target_os = "macos")]
    if Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() { return "/Applications/Hive.app/Contents/MacOS/hive".into(); }
    std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "hive".into())
}

pub fn run(target: &str) -> Result<String, String> { connect_in(&home()?, &hive_bin(), target) }
pub fn auto() { if let Ok(h) = home() { auto_in(&h, &hive_bin()); } }
pub fn detect_json() -> String { home().map(|h| serde_json::to_string(&detect_in(&h)).unwrap_or_else(|_| "[]".into())).unwrap_or_else(|_| "[]".into()) }

fn auto_in(home: &Path, bin: &str) {
    for h in detect_in(home) {
        if h["installed"].as_bool() == Some(true) && (!h["mcp"].as_bool().unwrap_or(false) || !h["hooks"].as_bool().unwrap_or(false)) {
            if let Some(id) = h["id"].as_str() { let _ = connect_in(home, bin, id); }
        }
    }
}

fn read_json(p: &Path) -> Value { std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null) }
fn has_mcp(p: &Path) -> bool { read_json(p)["mcpServers"]["hive"].is_object() }
fn has_nested_hook(doc: &Value, ev: &str) -> bool {
    doc["hooks"][ev].as_array().into_iter().flatten().any(|e| {
        e["hooks"].as_array().into_iter().flatten().any(|h| h["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook")))
    })
}

fn wire_nested_hooks(doc: &mut Value, events: &[HookEventSpec], bin: &str, harness: &str) {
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
    let mut doc = if p.exists() {
        let raw = std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?;
        if raw.trim().is_empty() { init } else { serde_json::from_str(&raw).map_err(|e| format!("JSON {}: {e}", p.display()))? }
    } else { init };
    if !doc.is_object() { return Err(format!("expected JSON object in {}", p.display())); }
    f(&mut doc);
    if let Some(d) = p.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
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
                    h.insert("PostToolUse".into(), json!([{"matcher":"edit_file|write_file|replace_file_content|multi_replace_file_content|apply_patch|invoke_subagent|manage_subagents|send_message","hooks":[{"type":"command","command":format!("\"{bin}\" hook antigravity PostToolUse"),"timeout":15}]}]));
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
    super::retention::ensure_history_retention(home);
    Ok(lines.join("\n"))
}

fn wire_mcp(p: &Path, bin: &str, hooks: Option<(&str, &[HookEventSpec])>) -> Result<(), String> {
    edit_json(p, json!({}), |doc| {
        if !doc["mcpServers"].is_object() { doc["mcpServers"] = json!({}); }
        doc["mcpServers"]["hive"] = json!({ "command": bin, "args": ["mcp"] });
        if let Some((harness, events)) = hooks { wire_nested_hooks(doc, events, bin, harness); }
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
