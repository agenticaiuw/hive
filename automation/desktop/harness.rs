//! Shared AI harness integration: connect/detect (Antigravity/Claude/Codex/Cursor/Gemini), deterministic instruction ledger hooks, and stdio MCP.
use hive_protocol::{canonical_folder, infer_project};

pub fn urlencode(v: &str) -> String {
    v.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn harness_kind(name: &str) -> &str {
    let low = name.to_ascii_lowercase();
    for k in ["antigravity", "claude", "codex", "cursor", "gemini"] {
        if low.starts_with(k) { return k; }
    }
    ""
}

fn sessions_file() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| std::path::PathBuf::from(h).join(".config/hive/active-sessions.json"))
}

pub fn remember_session_at(path: &std::path::Path, harness: &str, folder: &str, session: &str) {
    let (h, f, s) = (harness_kind(harness), canonical_folder(folder), session.trim());
    if h.is_empty() || f.is_empty() || s.is_empty() { return; }
    let mut map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    map.insert(format!("{h}:{f}"), serde_json::Value::String(s.into()));
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
    if let Ok(b) = serde_json::to_vec(&map) { let tmp = path.with_extension("tmp"); if std::fs::write(&tmp, b).is_ok() { std::fs::rename(&tmp, path).ok(); } }
}

pub fn lookup_session_at(path: &std::path::Path, client_name: &str, folder: &str) -> Option<(String, String)> {
    let (h, f) = (harness_kind(client_name), canonical_folder(folder));
    if h.is_empty() || f.is_empty() { return None; }
    let map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    let sid = map.get(&format!("{h}:{f}")).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    Some((sid.into(), format!("{h}:{sid}")))
}

pub mod ledger {
    use super::canonical_folder;
    use serde_json::Value;
    use std::path::{Path, PathBuf};

    fn prepare(folder: &str) -> Option<PathBuf> {
        let c = canonical_folder(folder);
        let root = Path::new(&c);
        if c.is_empty() || !root.is_dir() { return None; }
        let dir = root.join(".hive");
        std::fs::create_dir_all(&dir).ok()?;
        let info = root.join(".git/info");
        if info.is_dir() {
            let ex = info.join("exclude");
            let cur = std::fs::read_to_string(&ex).unwrap_or_default();
            if !cur.lines().any(|l| matches!(l.trim(), ".hive" | ".hive/")) {
                std::fs::write(ex, format!("{cur}{}.hive/\n", if cur.is_empty() || cur.ends_with('\n') { "" } else { "\n" })).ok();
            }
        }
        Some(dir.join("ledger.md"))
    }

    pub fn sync(folder: &str, project: &str, rules: &str, instructions: &[Value], tasks: &[Value]) -> Option<PathBuf> {
        let path = prepare(folder)?;
        let mut md = format!("# Hive Ledger{}\n<!-- Auto-managed by Hive hooks. Teammates share repo rules in AGENTS.md. -->\n\n## Open Owner Instructions (complete all before stopping)\n",
            if project.is_empty() { String::new() } else { format!(" ({project})") });
        let open: Vec<&Value> = instructions.iter().filter(|i| i["status"].as_str().unwrap_or("open") == "open").collect();
        if open.is_empty() { md.push_str("- _(none)_\n"); }
        for i in open { md.push_str(&format!("- [ ] #I{} {}\n", i["id"], i["text"].as_str().unwrap_or("").trim().replace('\n', " "))); }
        if !tasks.is_empty() {
            md.push_str("\n## Active Hive Tasks\n");
            for t in tasks { md.push_str(&format!("- [ ] #{} [{}] {}\n", t["id"], t["status"].as_str().unwrap_or("open"), t["title"].as_str().unwrap_or(""))); }
        }
        if !rules.trim().is_empty() { md.push_str(&format!("\n## Active Rules\n{}\n", rules.trim())); }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, md).is_ok() { std::fs::rename(&tmp, &path).ok(); }
        let jp = path.with_extension("json");
        let jtmp = jp.with_extension("tmp");
        let jv = serde_json::json!({"project":project,"instructions":instructions,"tasks":tasks});
        if let Ok(jb) = serde_json::to_vec_pretty(&jv) {
            if std::fs::write(&jtmp, jb).is_ok() { std::fs::rename(&jtmp, &jp).ok(); }
        }
        Some(path)
    }

    pub fn record_offline(folder: &str, session: &str, prompt: &str) -> Option<PathBuf> {
        let path = prepare(folder)?;
        let cur = std::fs::read_to_string(&path).unwrap_or_else(|_| "# Hive Ledger (offline)\n\n## Open Owner Instructions\n".into());
        let line = format!("- [ ] [{}] {}", if session.is_empty() { "local" } else { session }, prompt.trim().replace('\n', " "));
        if !cur.contains(&line) {
            std::fs::write(&path, format!("{cur}{}{line}\n", if cur.ends_with('\n') { "" } else { "\n" })).ok();
        }
        Some(path)
    }

    pub fn offline_open(folder: &str, session: &str) -> String {
        let p = Path::new(folder).join(".hive/ledger.md");
        let Ok(raw) = std::fs::read_to_string(&p) else { return String::new() };
        let tag = format!("- [ ] [{session}] ");
        raw.lines().filter(|l| l.starts_with(&tag)).take(10).collect::<Vec<_>>().join("\n")
    }
}

pub mod connect {
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    const CLAUDE_EVENTS: &[(&str, &str, bool)] = &[
        ("SessionStart", "SessionStart", false),
        ("UserPromptSubmit", "UserPromptSubmit", false),
        ("PreToolUse", "PreToolUse", true),
        ("PostToolUse", "PostToolUse", false),
        ("PreCompact", "PreCompact", false),
        ("Stop", "Stop", false),
    ];
    const GEMINI_EVENTS: &[(&str, &str, bool)] = &[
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
    fn wire_nested_hooks(doc: &mut Value, events: &[(&str, &str, bool)], bin: &str, harness: &str) {
        if !doc["hooks"].is_object() { doc["hooks"] = json!({}); }
        for (ev, mapped, with_matcher) in events {
            if !doc["hooks"][*ev].is_array() { doc["hooks"][*ev] = json!([]); }
            let arr = doc["hooks"][*ev].as_array_mut().unwrap();
            let has = arr.iter().any(|e| e["hooks"].as_array().into_iter().flatten().any(|h| h["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook"))));
            if !has {
                let cmd = format!("\"{bin}\" hook {harness} {mapped}");
                let mut entry = json!({ "hooks": [{ "type": "command", "command": cmd, "timeout": if *mapped == "UserPromptSubmit" { 30 } else { 15 } }] });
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
        let agy = read_json(&home.join(".gemini/config/hooks.json"));
        let claude = read_json(&home.join(".claude/settings.json"));
        let codex_h = read_json(&home.join(".codex/hooks.json"));
        let cursor = read_json(&home.join(".cursor/hooks.json"));
        let gemini = read_json(&home.join(".gemini/settings.json"));
        let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap_or_default();
        vec![
            json!({"id":"antigravity","name":"Antigravity","installed":home.join(".gemini/antigravity").exists()||home.join(".gemini/config").exists(),"mcp":has_mcp(&home.join(".gemini/config/mcp_config.json"))||has_mcp(&home.join(".gemini/antigravity/mcp_config.json")),"hooks":agy["hive"]["PreInvocation"].is_array()&&agy["hive"]["Stop"].is_array()}),
            json!({"id":"claude","name":"Claude Code","installed":home.join(".claude").exists()||home.join(".claude.json").exists(),"mcp":has_mcp(&home.join(".claude/settings.json"))||has_mcp(&home.join(".claude.json")),"hooks":has_nested_hook(&claude,"UserPromptSubmit")&&has_nested_hook(&claude,"Stop")}),
            json!({"id":"codex","name":"Codex","installed":home.join(".codex").exists(),"mcp":codex.contains("[mcp_servers.hive]"),"hooks":has_nested_hook(&codex_h,"UserPromptSubmit")&&has_nested_hook(&codex_h,"Stop")}),
            json!({"id":"cursor","name":"Cursor","installed":home.join(".cursor").exists(),"mcp":has_mcp(&home.join(".cursor/mcp.json")),"hooks":cursor["hooks"]["beforeSubmitPrompt"].is_array()&&cursor["hooks"]["stop"].is_array()}),
            json!({"id":"gemini","name":"Gemini CLI","installed":home.join(".gemini/settings.json").exists(),"mcp":has_mcp(&home.join(".gemini/settings.json")),"hooks":has_nested_hook(&gemini,"BeforeAgent")&&has_nested_hook(&gemini,"AfterAgent")}),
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
                "claude" => {
                    wire_mcp(&home.join(".claude/settings.json"), bin, Some(("claude", CLAUDE_EVENTS)))?;
                    wire_mcp(&home.join(".claude.json"), bin, None)?;
                    lines.push("Claude Code: wired MCP + hooks".into());
                }
                "codex" => {
                    wire_codex(&home.join(".codex/config.toml"), bin)?;
                    edit_json(&home.join(".codex/hooks.json"), json!({}), |doc| wire_nested_hooks(doc, CLAUDE_EVENTS, bin, "codex"))?;
                    lines.push("Codex: wired MCP + hooks".into());
                }
                "gemini" => {
                    wire_mcp(&home.join(".gemini/settings.json"), bin, Some(("gemini", GEMINI_EVENTS)))?;
                    lines.push("Gemini CLI: wired MCP + hooks".into());
                }
                "antigravity" => {
                    wire_mcp(&home.join(".gemini/config/mcp_config.json"), bin, None)?;
                    wire_mcp(&home.join(".gemini/antigravity/mcp_config.json"), bin, None)?;
                    edit_json(&home.join(".gemini/config/hooks.json"), json!({}), |doc| {
                        let mut h = serde_json::Map::new();
                        for (ev, to) in AGY_EVENTS { h.insert((*ev).into(), json!([{"type":"command","command":format!("\"{bin}\" hook antigravity {ev}"),"timeout":to}])); }
                        h.insert("PreToolUse".into(), json!([{"matcher":"*","hooks":[{"type":"command","command":format!("\"{bin}\" hook antigravity PreToolUse"),"timeout":15}]}]));
                        doc["hive"] = Value::Object(h);
                    })?;
                    lines.push("Antigravity: wired MCP + hooks (SessionStart, PreInvocation, PreToolUse, Stop)".into());
                }
                "cursor" => {
                    wire_mcp(&home.join(".cursor/mcp.json"), bin, None)?;
                    edit_json(&home.join(".cursor/hooks.json"), json!({"version":1}), |doc| {
                        if !doc["hooks"].is_object() { doc["hooks"] = json!({}); }
                        for (ev, name) in [("beforeSubmitPrompt", "UserPromptSubmit"), ("stop", "Stop")] {
                            if !doc["hooks"][ev].is_array() { doc["hooks"][ev] = json!([]); }
                            let arr = doc["hooks"][ev].as_array_mut().unwrap();
                            if !arr.iter().any(|x| x["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook"))) {
                                arr.push(json!({"command": format!("\"{bin}\" hook cursor {name}")}));
                            }
                        }
                    })?;
                    lines.push("Cursor: wired MCP + hooks".into());
                }
                "t3" => {
                    let mut n = 0;
                    for e in std::fs::read_dir(home.join(".t3/userdata/providers/antigravity")).into_iter().flatten().flatten() {
                        if e.path().is_dir() { wire_mcp(&e.path().join("config/mcp_config.json"), bin, None)?; n += 1; }
                    }
                    lines.push(format!("T3 Code: wired {n} provider(s)"));
                }
                _ => {}
            }
        }
        Ok(lines.join("\n"))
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
            let dir = std::env::temp_dir().join(format!("hive-connect-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(dir.join(".codex")).unwrap();
            std::fs::write(dir.join(".codex/config.toml"), "model = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other\"\n").unwrap();
            std::fs::write(dir.join(".codex/hooks.json"), r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"other.py"}]}]}}"#).unwrap();
            std::fs::create_dir_all(dir.join(".claude")).unwrap();
            std::fs::write(dir.join(".claude/settings.json"), r#"{"theme":"dark"}"#).unwrap();
            std::fs::create_dir_all(dir.join(".gemini/config")).unwrap();
            std::fs::write(dir.join(".gemini/config/hooks.json"), r#"{"other":{"Stop":[]}}"#).unwrap();
            std::fs::create_dir_all(dir.join(".cursor")).unwrap();
            std::fs::create_dir_all(dir.join(".t3/userdata/providers/antigravity/example/config")).unwrap();
            std::fs::write(dir.join(".t3/userdata/providers/antigravity/example/config/mcp_config.json"), r#"{"mcpServers":{"other":{"command":"other"}}}"#).unwrap();
            let bin = "/Applications/Hive.app/Contents/MacOS/hive";
            connect_in(&dir, bin, "all").unwrap();
            connect_in(&dir, bin, "all").unwrap();
            let claude = read_json(&dir.join(".claude/settings.json"));
            assert_eq!((&claude["theme"], &claude["mcpServers"]["hive"]["args"]), (&json!("dark"), &json!(["mcp"])));
            for (ev, _, _) in CLAUDE_EVENTS { assert_eq!(claude["hooks"][*ev].as_array().unwrap().len(), 1); }
            let codex_h = read_json(&dir.join(".codex/hooks.json"));
            assert_eq!(codex_h["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 2);
            assert!(has_nested_hook(&codex_h, "Stop") && has_nested_hook(&codex_h, "PreToolUse"));
            let gemini = read_json(&dir.join(".gemini/settings.json"));
            assert!(has_nested_hook(&gemini, "BeforeAgent") && has_nested_hook(&gemini, "BeforeTool") && has_nested_hook(&gemini, "AfterAgent"));
            let agy = read_json(&dir.join(".gemini/config/hooks.json"));
            assert!(agy["other"].is_object() && agy["hive"]["PreInvocation"][0]["command"].as_str().unwrap().contains("hook antigravity PreInvocation"));
            let det = detect_in(&dir);
            for id in ["antigravity", "claude", "codex", "cursor", "gemini"] {
                let d = det.iter().find(|x| x["id"] == id).unwrap();
                assert_eq!((&d["installed"], &d["mcp"], &d["hooks"]), (&json!(true), &json!(true), &json!(true)), "harness {id} not fully wired: {d}");
            }
            let codex = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
            assert!(codex.contains("model = \"gpt-5\"") && codex.matches("[mcp_servers.hive]").count() == 1);
            for p in [".gemini/config/mcp_config.json", ".gemini/antigravity/mcp_config.json", ".claude.json", ".cursor/mcp.json", ".gemini/settings.json", ".t3/userdata/providers/antigravity/example/config/mcp_config.json"] {
                assert_eq!(read_json(&dir.join(p))["mcpServers"]["hive"]["args"], json!(["mcp"]));
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod hook {
    use super::{canonical_folder, infer_project, ledger, mcp::{call, rules, Hive}, urlencode};
    use serde_json::{json, Value};
    use std::io::Read;
    use std::path::Path;

    pub fn run(args: &[String]) {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).ok();
        let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, 15);
        if let Some(reply) = handle_with_seen(&e, args.first().map(String::as_str).unwrap_or(""), args.get(1).map(String::as_str).unwrap_or(""), &hive, Some(&hive_protocol::conf_path("hook-seen"))) {
            println!("{reply}");
        }
    }

    fn fnv1a(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }
    fn session_id(e: &Value) -> &str { ["session_id", "sessionId", "conversation_id", "conversationId"].iter().find_map(|k| e[*k].as_str()).unwrap_or("") }
    fn is_agy(e: &Value, cli: &str) -> bool {
        cli.eq_ignore_ascii_case("antigravity") || ["hookEventName", "lastUserInput", "workspacePaths", "conversationId", "invocationNum", "continuationActive"].iter().any(|k| e.get(*k).is_some())
    }
    fn resolve_folder(e: &Value) -> String {
        e["workspacePaths"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .chain(["cwd", "workspace", "project_dir"].iter().filter_map(|k| e[*k].as_str()))
            .map(canonical_folder).find(|s| !s.is_empty()).unwrap_or_default()
    }
    fn already_seen(path: &Path, key: &str) -> bool {
        let mut list: Vec<String> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if list.iter().any(|k| k == key) { return true; }
        list.push(key.into());
        if list.len() > 128 { list.drain(0..list.len() - 128); }
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
        if let Ok(b) = serde_json::to_vec(&list) { let tmp = path.with_extension("tmp"); if std::fs::write(&tmp, b).is_ok() { std::fs::rename(&tmp, path).ok(); } }
        false
    }
    fn clear_seen(path: &Path, key: &str) {
        let Ok(b) = std::fs::read(path) else { return };
        let Ok(mut list) = serde_json::from_slice::<Vec<String>>(&b) else { return };
        let before = list.len();
        list.retain(|k| k != key);
        if list.len() != before {
            if let Ok(nb) = serde_json::to_vec(&list) { let tmp = path.with_extension("tmp"); if std::fs::write(&tmp, nb).is_ok() { std::fs::rename(&tmp, path).ok(); } }
        }
    }
    fn norm_event(raw: &str) -> &str {
        match raw.trim() {
            "BeforeAgent" | "beforeSubmitPrompt" | "UserPromptSubmit" => "UserPromptSubmit",
            "BeforeTool" | "preToolUse" | "PreToolUse" => "PreToolUse",
            "PreCompress" | "PreCompact" => "PreCompact",
            "AfterAgent" | "stop" | "Stop" => "Stop",
            other => other,
        }
    }
    fn prompt_repeated(path: &Path, session: &str, hash: u64) -> bool {
        let prefix = format!("last_prompt:{session}=");
        let entry = format!("{prefix}{hash:016x}");
        let mut list: Vec<String> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if list.iter().any(|k| k == &entry) { return true; }
        list.retain(|k| !k.starts_with(&prefix));
        list.push(entry);
        if list.len() > 128 { list.drain(0..list.len() - 128); }
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
        if let Ok(b) = serde_json::to_vec(&list) { let tmp = path.with_extension("tmp"); if std::fs::write(&tmp, b).is_ok() { std::fs::rename(&tmp, path).ok(); } }
        false
    }
    fn glob_matches(glob: &str, path: &str) -> bool {
        let g = glob.trim();
        if g.is_empty() || g == "*" || g == "**" { return true; }
        let p = path.trim();
        if p.is_empty() { return false; }
        if let Some(ext) = g.strip_prefix("**/*.") { return p.ends_with(&format!(".{ext}")); }
        if let Some(ext) = g.strip_prefix("*.") { return p.ends_with(&format!(".{ext}")); }
        let needle = g.trim_end_matches("/**").trim_end_matches("/*").trim_end_matches('*');
        !needle.is_empty() && (p.starts_with(needle) || p.contains(&format!("/{needle}")) || p == needle)
    }
    fn touched_path(e: &Value, folder: &str) -> String {
        let raw = ["tool_input", "toolCall"]
            .iter()
            .filter_map(|root| {
                let obj = if *root == "toolCall" { &e["toolCall"]["args"] } else { &e[*root] };
                ["file_path", "path", "Path", "TargetFile", "target_file", "AbsolutePath"].iter().find_map(|k| obj[*k].as_str())
            })
            .find(|s| !s.trim().is_empty())
            .unwrap_or("");
        if raw.is_empty() { String::new() } else if raw.starts_with('/') || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) }
    }
    fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
        let raw = r["when_json"].as_str().unwrap_or("").trim();
        let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
        let Some(obj) = w.as_object() else { return true };
        if let Some(ev) = obj.get("event").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !ev.split('|').any(|e| e.trim().eq_ignore_ascii_case(event)) { return false; }
        }
        if let Some(glob) = obj.get("path_glob").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !glob_matches(glob, target_path) { return false; }
        }
        if let Some(kws) = obj.get("keywords").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            if !prompt_low.is_empty() && !kws.iter().filter_map(Value::as_str).any(|k| !k.is_empty() && prompt_low.contains(&k.to_lowercase())) {
                return false;
            }
        }
        true
    }
    fn select_rules(rows: &Value, event: &str, folder: &str, prompt: &str, full: bool) -> String {
        let prompt_low = prompt.to_lowercase();
        let prose: Vec<&Value> = rows.as_array().into_iter().flatten().filter(|x| {
            (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
                && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
                && when_matches(x, event, folder, &prompt_low)
        }).collect();
        if prose.is_empty() { return String::new(); }
        let words: Vec<String> = prompt_low.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 4).map(String::from).collect();
        let score = |r: &&Value| -> usize {
            let has_when = !r["when_json"].as_str().unwrap_or("").trim().is_empty() || r["when"].is_object();
            let hay = format!("{} {}", r["scope"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or("")).to_lowercase();
            words.iter().filter(|w| hay.contains(w.as_str())).count() + if has_when { 2 } else { 0 }
        };
        let rid = |r: &&Value| r["id"].as_i64().unwrap_or(0);
        let fmt = |r: &Value| {
            let sc = r["scope"].as_str().unwrap_or("").trim();
            if sc.is_empty() { format!("- R{} {}", r["id"], r["text"].as_str().unwrap_or("")) } else { format!("- R{} [{sc}] {}", r["id"], r["text"].as_str().unwrap_or("")) }
        };
        if !full {
            let mut hits: Vec<(usize, i64, &Value)> = prose.iter().copied().filter_map(|r| {
                let sc = score(&r);
                (sc > 0).then_some((sc, rid(&r), r))
            }).collect();
            hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            let (mut lines, mut used) = (Vec::new(), 0usize);
            for (_, _, r) in hits.into_iter().take(4) {
                let line = fmt(r);
                if used + line.len() + 1 > 600 && !lines.is_empty() { break; }
                used += line.len() + 1;
                lines.push(line);
            }
            return lines.join("\n");
        }
        // Full compact kernel (SessionStart / post-compaction): balance newest project/scoped rules (~800 chars) + newest global rules (~600 chars), prioritizing prompt matches.
        let (mut scoped, mut global): (Vec<&Value>, Vec<&Value>) = prose.into_iter().partition(|r| !r["scope"].as_str().unwrap_or("").trim().is_empty());
        let ord = |a: &&Value, b: &&Value| score(b).cmp(&score(a)).then_with(|| rid(b).cmp(&rid(a)));
        scoped.sort_by(ord);
        global.sort_by(ord);
        let (mut lines, mut omitted) = (Vec::new(), 0usize);
        let mut pack = |items: Vec<&Value>, cap: usize| {
            let mut used = 0usize;
            for r in items {
                let line = fmt(r);
                if used + line.len() + 1 > cap && used > 0 { omitted += 1; continue; }
                used += line.len() + 1;
                lines.push(line);
            }
        };
        pack(scoped, 800);
        pack(global, 600);
        if omitted > 0 { lines.push(format!("(+{omitted} more rules via get_rules)")); }
        lines.join("\n")
    }
    fn stop_bucket() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 90).unwrap_or(0)
    }
    fn open_lines(rows: &[Value]) -> String {
        rows.iter().filter(|r| r["status"].as_str().unwrap_or("open") == "open").take(15)
            .map(|r| format!("- [ ] #I{} {}", r["id"], r["text"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>()))
            .collect::<Vec<_>>().join("\n")
    }
    fn bloat_warning(folder: &str) -> bool {
        let Ok(o) = std::process::Command::new("git").args(["-C", folder, "diff", "--shortstat"]).output() else { return false };
        let s = String::from_utf8_lossy(&o.stdout);
        let num = |kw: &str| s.split(',').find(|p| p.contains(kw)).and_then(|p| p.split_whitespace().next()).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        num("insertion") > 300 && num("deletion") == 0
    }
    fn emit(agy: bool, event: &str, text: &str) -> Option<Value> {
        let t = text.trim();
        (!t.is_empty()).then(|| if agy { json!({"injectSteps":[{"systemMessage":{"systemMessage":t}}]}) } else { json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":t}}) })
    }
    fn fetch_scope(hive: Hive, folder: &str, project: &str, session: &str) -> (Value, String, Vec<Value>, Vec<Value>, Vec<Value>) {
        let raw_rules = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None).unwrap_or(Value::Null);
        let rs = rules(&raw_rules);
        let ins = hive("GET", &format!("/api/instructions?folder={}&project={}&session={}&status=open", urlencode(folder), urlencode(project), urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        let (mut msgs, mut tasks) = (Vec::new(), Vec::new());
        if !session.is_empty() {
            if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                msgs = r["messages"].as_array().cloned().unwrap_or_default();
                tasks = r["tasks"].as_array().cloned().unwrap_or_default();
            }
        }
        (raw_rules, rs, ins, msgs, tasks)
    }

    fn handle_with_seen(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
        let (agy, session, folder) = (is_agy(e, cli_harness), session_id(e), resolve_folder(e));
        let (harness, project) = (if !cli_harness.is_empty() { cli_harness } else if agy { "antigravity" } else { "claude" }, infer_project(&folder));
        if !session.is_empty() && !folder.is_empty() {
            if let Some(sf) = seen_file.map(|p| p.with_file_name("active-sessions.json")).or_else(super::sessions_file) {
                super::remember_session_at(&sf, harness, &folder, session);
            }
        }
        let raw_event = if !cli_event.is_empty() { cli_event } else { e["hookEventName"].as_str().or(e["hook_event_name"].as_str()).or(e["event"].as_str()).unwrap_or("") };
        let event = norm_event(raw_event);
        let out_event = e["hook_event_name"].as_str().or(e["hookEventName"].as_str()).unwrap_or(event);

        if event == "PreToolUse" {
            if agy { return None; }
            let target = touched_path(e, &folder);
            if target.is_empty() { return None; }
            let raw_rs = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None).unwrap_or(Value::Null);
            let mut hits = Vec::new();
            for r in raw_rs.as_array().into_iter().flatten() {
                if !r["code"].is_null() && !r["code"].as_str().unwrap_or("").is_empty() { continue; }
                let raw_w = r["when_json"].as_str().unwrap_or("").trim();
                let w = if !raw_w.is_empty() { serde_json::from_str::<Value>(raw_w).unwrap_or(Value::Null) } else { r["when"].clone() };
                let Some(obj) = w.as_object() else { continue };
                let has_glob = obj.get("path_glob").and_then(Value::as_str).is_some_and(|g| !g.is_empty() && g != "*");
                let has_tool_ev = obj.get("event").and_then(Value::as_str).is_some_and(|ev| ev.split('|').any(|x| matches!(x.trim().to_ascii_lowercase().as_str(), "pre_tool" | "before_edit")));
                if !(has_glob || has_tool_ev) { continue; }
                if has_glob && !glob_matches(obj["path_glob"].as_str().unwrap_or(""), &target) { continue; }
                let rid = r["id"].as_i64().unwrap_or(0);
                if seen_file.is_some_and(|p| !session.is_empty() && already_seen(p, &format!("toolrule:{session}:{rid}"))) { continue; }
                hits.push(format!("- R{rid} {}", r["text"].as_str().unwrap_or("")));
                if hits.len() >= 4 { break; }
            }
            if hits.is_empty() { return None; }
            return emit(false, out_event, &format!("Path-matched Hive rule(s) for `{target}`:\n{}", hits.join("\n")));
        }

        if event == "Stop" {
            let reason = e["terminationReason"].as_str().unwrap_or("");
            if e["continuationActive"].as_bool().unwrap_or(false) || e["stop_hook_active"].as_bool().unwrap_or(false) || (!reason.is_empty() && reason != "NO_TOOL_CALL") || session.is_empty() {
                return None;
            }
            let open_res = hive("GET", &format!("/api/instructions?session={}&status=open", urlencode(session)), None);
            let list = match open_res {
                Ok(v) => open_lines(&v.as_array().cloned().unwrap_or_default()),
                Err(_) if !folder.is_empty() => ledger::offline_open(&folder, session),
                Err(_) => String::new(),
            };
            if !list.is_empty() {
                if seen_file.is_some_and(|p| already_seen(p, &format!("stop:{session}:{:016x}:{}", fnv1a(&list), stop_bucket()))) {
                    return None;
                }
                let msg = format!("Unfinished logged instructions remain for this session:\n{list}\nKeep working through EVERY unchecked item and mark each complete via Hive `instructions(action=\"done\", id=...)` (or drop/explain exact owner blocker) before stopping.");
                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
            }
            if !folder.is_empty() {
                if let Ok(rv) = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None) {
                    for r in rv.as_array().into_iter().flatten() {
                        let cmd = r["check_cmd"].as_str().unwrap_or("").trim();
                        if cmd.is_empty() { continue; }
                        let out = if cfg!(windows) {
                            std::process::Command::new("cmd").args(["/C", cmd]).current_dir(&folder).output()
                        } else {
                            std::process::Command::new("sh").args(["-c", cmd]).current_dir(&folder).output()
                        };
                        if let Ok(o) = out {
                            if !o.status.success() {
                                let err = String::from_utf8_lossy(&o.stderr);
                                let msg = format!("Executable Hive rule R{} failed (`{cmd}`):\n{}\nFix before stopping.", r["id"], err.chars().take(400).collect::<String>());
                                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
                            }
                        }
                    }
                }
            }
            if !folder.is_empty() && bloat_warning(&folder) {
                let msg = "Your uncommitted diff adds >300 lines with 0 deletions. Run a quick code-simplifier pass: consolidate repeated helpers, remove replaced/legacy code, and verify tests before stopping.";
                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
            }
            return None;
        }

        let mut out = String::new();
        if event == "SessionStart" {
            let (raw_rs, rs, ins, _, tasks) = fetch_scope(hive, &folder, &project, session);
            let compact = select_rules(&raw_rs, "session_start", &folder, "", true);
            if !compact.is_empty() {
                if let Some(p) = seen_file { if !session.is_empty() { let _ = already_seen(p, &format!("rules:{session}")); } }
                out += &format!("The owner's Hive rules here (follow every one):\n{compact}\n");
            }
            out += "Hive default engineering invariant: write the minimum code necessary, reuse/consolidate existing helpers instead of duplicating, delete replaced/legacy code in the same commit, and verify all tests before stopping.\n";
            let il = open_lines(&ins);
            if !il.is_empty() { out += &format!("Open logged owner instructions (finish all & mark done via `instructions`):\n{il}\n"); }
            ledger::sync(&folder, &project, &rs, &ins, &tasks);
            if let Ok(m) = hive("GET", "/api/memory?tier=profile", None) {
                let keys: Vec<&str> = m["profile"].as_array().into_iter().flatten().filter_map(|r| r["key"].as_str()).take(25).collect();
                if !keys.is_empty() { out += &format!("Hive profile keys via `memory`: {}.\n", keys.join(", ")); }
            }
            return emit(agy, out_event, &out);
        }
        if event == "PreCompact" {
            if let Some(p) = seen_file { if !session.is_empty() { clear_seen(p, &format!("rules:{session}")); } }
            return emit(agy, out_event, "Before compaction: save confirmed rules (`add_rule`), structured data (`objects`/`memory`, never secrets), and check `.hive/ledger.md` so no open instructions are lost.");
        }

        let inv = e["invocationNum"].as_i64().unwrap_or(0);
        let prompt = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim();
        if prompt.starts_with("<CONTEXT_SUMMARY>") {
            if let Some(p) = seen_file { if !session.is_empty() { clear_seen(p, &format!("rules:{session}")); } }
        }
        let is_subagent = e["permission_mode"].as_str() == Some("bypassPermissions") || prompt.len() > 2500;
        let from_owner = !prompt.is_empty() && !is_subagent && !["<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message", "<SYSTEM_MESSAGE>", "<CONTEXT_SUMMARY>"].iter().any(|t| prompt.starts_with(t));
        if matches!(event, "UserPromptSubmit" | "PreInvocation") && from_owner && !seen_file.is_some_and(|p| prompt_repeated(p, session, fnv1a(prompt))) {
            let rec = hive("POST", "/api/instructions", Some(&json!({"text":prompt,"folder":folder,"project":project,"session":session,"harness":harness})));
            let (raw_rs, rs, ins, msgs, tasks) = fetch_scope(hive, &folder, &project, session);
            let need_full = seen_file.is_none_or(|p| session.is_empty() || !already_seen(p, &format!("rules:{session}")));
            let ev_tag = if need_full { "after_compact" } else { "on_prompt" };
            let compact = select_rules(&raw_rs, ev_tag, &folder, prompt, need_full);
            if !compact.is_empty() { out += &format!("The owner's Hive rules here (follow every one):\n{compact}\n"); }
            for m in &msgs { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            if let Ok(r) = &rec {
                ledger::sync(&folder, &project, &rs, &ins, &tasks);
                out += &format!("Owner prompt immediately logged externally as Hive instruction #I{} (and synced to `.hive/ledger.md`).\n", r["id"]);
                let il = open_lines(&ins);
                if !il.is_empty() { out += &format!("Open instructions:\n{il}\n"); }
                out += "Immediate capture default: if this prompt sets any standing preference/rule, call `add_rule` now (with deterministic `when` JSON or `check_cmd`); if it opens distinct tracked work, call `add_task`. Keep working through EVERY open instruction/task until all are done; mark each complete via `instructions(action=\"done\", id=...)` / `end_task`. Keep code minimal (reuse helpers, delete replaced legacy code in the same commit). Stay in this session; use `hand_off` only when you need Hive's orchestrator or another device.\n";
            } else if let Some(p) = ledger::record_offline(&folder, session, prompt) {
                out += &format!("Hive offline; owner prompt logged locally to {}. Work through every open item until complete.\n", p.display());
            }
            if !tasks.is_empty() {
                let tl: Vec<String> = tasks.iter().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
                out += &format!("Your Hive tasks:\n{}\nCall end_task when one ends.\n", tl.join("\n"));
            }
            return emit(agy, out_event, &out);
        }
        if !session.is_empty() && inv == 0 {
            if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                for m in r["messages"].as_array().into_iter().flatten() { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            }
        }
        emit(agy, out_event, &out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[test]
        fn antigravity_hooks_record_instructions_emit_protojson_and_guard_stop() {
            let dir = std::env::temp_dir().join(format!("hive-agy-hook-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let seen = dir.join("seen.json");
            let (reqs, ins_n, rules_n) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p.starts_with("/api/requests") { reqs.fetch_add(1, Ordering::SeqCst); }
                if m == "POST" && p == "/api/instructions" { ins_n.fetch_add(1, Ordering::SeqCst); return Ok(json!({"id":42,"status":"open","text":"fix color shift"})); }
                if m == "GET" && p.starts_with("/api/instructions?") { return Ok(json!([{"id":42,"status":"open","text":"fix color shift"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { rules_n.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":113,"text":"Answer first","scope":"","code":null}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let ev = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"fix color shift","invocationNum":0});
            let first = handle_with_seen(&ev, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let sys = first["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(sys.contains("R113 Answer first") && sys.contains("#I42") && sys.contains("ledger.md") && first.get("hookSpecificOutput").is_none());
            let md = std::fs::read_to_string(dir.join(".hive/ledger.md")).unwrap();
            assert!(md.contains("#I42 fix color shift") && md.contains("R113 Answer first"));
            let mut ev2 = ev.clone(); ev2["invocationNum"] = json!(1);
            assert!(handle_with_seen(&ev2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
            assert_eq!((reqs.load(Ordering::SeqCst), ins_n.load(Ordering::SeqCst), rules_n.load(Ordering::SeqCst)), (0, 1, 1));
            // Queued mid-run owner prompt with invocationNum > 0 STILL records immediately (deduped by content hash, not inv == 0).
            let ev_mid = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"also fix reinstall button","invocationNum":7});
            let mid = handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            assert!(mid["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("#I42"));
            assert_eq!(ins_n.load(Ordering::SeqCst), 2);
            assert!(handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
            let stop = json!({"hookEventName":"Stop","conversationId":"conv-1","terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let sout = handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
            assert_eq!(sout["decision"], "continue");
            assert!(sout["reason"].as_str().unwrap().contains("#I42"));
            // Second immediate Stop with unchanged open instructions yields cleanly (no infinite Stop loop while waiting on async tasks).
            assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            let mut stop2 = stop.clone(); stop2["continuationActive"] = json!(true);
            assert!(handle_with_seen(&stop2, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            // Executable rule check_cmd blocks Stop when failing, allows when passing.
            let exec_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/instructions?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":99,"text":"Must pass","scope":"","check_cmd":"exit 1"}])); }
                Ok(json!({}))
            };
            let stop_exec = json!({"hookEventName":"Stop","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let blocked = handle_with_seen(&stop_exec, "antigravity", "Stop", &exec_hive, Some(&seen)).unwrap();
            assert_eq!(blocked["decision"], "continue");
            assert!(blocked["reason"].as_str().unwrap().contains("R99"));
            // Offline Stop hook still guards local .hive/ledger.md open items without looping.
            let off_dir = std::env::temp_dir().join(format!("hive-agy-off-{}", std::process::id()));
            std::fs::remove_dir_all(&off_dir).ok();
            std::fs::create_dir_all(&off_dir).unwrap();
            let offline = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { Err("offline".into()) };
            let off_ev = json!({"hookEventName":"PreInvocation","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"lastUserInput":"finish offline task","invocationNum":0});
            assert!(handle_with_seen(&off_ev, "antigravity", "PreInvocation", &offline, Some(&seen)).is_some());
            let off_stop = json!({"hookEventName":"Stop","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let ob = handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).unwrap();
            assert!(ob["decision"] == "continue" && ob["reason"].as_str().unwrap().contains("finish offline task"));
            assert!(handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).is_none());
            std::fs::remove_dir_all(&off_dir).ok();
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn deduplicates_claude_hook_turns_and_sends_structured_context_only() {
            let seen = std::env::temp_dir().join(format!("hive-hook-dedup-{}.json", std::process::id()));
            std::fs::remove_file(&seen).ok();
            let (posts, rule_gets) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p.starts_with("/api/requests") { posts.fetch_add(1, Ordering::SeqCst); return Ok(json!({"id":77})); }
                if m == "POST" && p == "/api/instructions" { return Ok(json!({"id":7,"status":"open","text":"yes fix it"})); }
                if m == "GET" && p.starts_with("/api/instructions?") { return Ok(json!([{"id":7,"status":"open","text":"yes fix it"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { rule_gets.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":1,"text":"Stay concise","scope":"","code":null}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let ev = json!({"hook_event_name":"UserPromptSubmit","session_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
            let ctx = handle_with_seen(&ev, "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(ctx.contains("R1 Stay concise") && ctx.contains("hand_off") && ctx.contains("#I7"));
            assert!(handle_with_seen(&ev, "", "", &hive, Some(&seen)).is_none());
            assert_eq!((posts.load(Ordering::SeqCst), rule_gets.load(Ordering::SeqCst)), (0, 1));
            std::fs::remove_file(&seen).ok();
        }

        #[test]
        fn rules_injection_is_token_budgeted_skips_check_cmd_and_reinjects_after_compaction() {
            let seen = std::env::temp_dir().join(format!("hive-hook-budget-{}.json", std::process::id()));
            std::fs::remove_file(&seen).ok();
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p == "/api/instructions" { return Ok(json!({"id":9,"status":"open","text":"ok"})); }
                if m == "GET" && p.starts_with("/api/instructions?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") {
                    return Ok(json!([
                        {"id":1,"text":"Answer first before running tools","scope":"","code":null},
                        {"id":2,"text":"Never use fallback codecs for omni","scope":"","code":null,"when_json":"{\"keywords\":[\"omni\",\"codec\"]}"},
                        {"id":3,"text":"Executable privacy gate","scope":"","code":null,"check_cmd":"node --test .github/privacy.test.mjs"},
                        {"id":4,"text":"Only inside repo alpha","scope":"","code":null,"when_json":"{\"path_glob\":\"/other/**\"}"}
                    ]));
                }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            // Turn 1 (first prompt): gets matching compact rules, skips zero-token check_cmd R3 & unmatched path_glob R4.
            let t1 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"hello omni"}), "", "", &hive, Some(&seen)).unwrap();
            let c1 = t1["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(c1.contains("R1 Answer first") && c1.contains("R2 Never use fallback") && !c1.contains("R3 Executable") && !c1.contains("R4 Only inside"));
            // Turn 2 (follow-up without compaction): only prompt-matched rule R2 injected, not unrelated R1.
            let t2 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"check omni codecs"}), "", "", &hive, Some(&seen)).unwrap();
            let c2 = t2["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(c2.contains("R2 Never use fallback") && !c2.contains("R1 Answer first"));
            // Turn 3 automatically re-injects full compact kernel!
            assert!(handle_with_seen(&json!({"hook_event_name":"PreCompact","session_id":"s-b","cwd":"/repo"}), "", "", &hive, Some(&seen)).is_some());
            let t3 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"status update"}), "", "", &hive, Some(&seen)).unwrap();
            let c3 = t3["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(c3.contains("R1 Answer first") && !c3.contains("R4 Only inside"));
            // Repeated short prompts on non-consecutive turns still record (last_prompt dedup, not permanent set).
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"continue"}), "", "", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"next step"}), "", "", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"continue"}), "", "", &hive, Some(&seen)).is_some());
            // Gemini CLI BeforeAgent / BeforeTool path_glob / PreCompress / AfterAgent parity.
            let g1 = handle_with_seen(&json!({"hook_event_name":"BeforeAgent","session_id":"g-1","cwd":"/repo","prompt":"hello"}), "gemini", "UserPromptSubmit", &hive, Some(&seen)).unwrap();
            assert!(g1["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("#I9"));
            let gtool = handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert!(gtool["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R4 Only inside"));
            assert!(handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).is_none());
            std::fs::remove_file(&seen).ok();
        }
    }
}

pub mod mcp {
    use super::{canonical_folder, infer_project, ledger, urlencode};
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    const INSTRUCTIONS: &str = "Use Hive MCP tools: instructions(list|add|done|drop) to track and check off every owner instruction until zero open items remain, objects(list|search|put|update|delete|feedback) for structured JSON collections and core bug/gap feedback, add_task/end_task for tracked work, add_rule/get_rules for scoped rules, memory for facts/contacts/playbooks (never secrets), sessions(list|message) for A2A coordination, hand_off for orchestrator/other devices, task_status for replies, reinstall to test/build/restart Hive Server.";

    pub type Hive<'a> = &'a dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String>;

    pub fn call(method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<Value, String> {
        let c = crate::p2p::load().ok_or("This computer hasn't joined a Hive yet: open the Hive app.")?;
        match hive_protocol::call(&c, method, path, body, secs).map_err(|e| format!("Couldn't reach Hive: {e}"))? {
            (200, v) => Ok(v),
            (_, v) => Err(v["error"].as_str().unwrap_or("Hive refused").to_string()),
        }
    }

    pub fn rules(rows: &Value) -> String {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for x in rows.as_array().into_iter().flatten().filter(|x| x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty)) {
            let sc = x["scope"].as_str().unwrap_or("").trim();
            let label = if sc.is_empty() { "global" } else { sc }.to_string();
            let line = format!("- R{} {}", x["id"], x["text"].as_str().unwrap_or(""));
            if let Some((_, ls)) = groups.iter_mut().find(|(k, _)| k == &label) { ls.push(line); } else { groups.push((label, vec![line])); }
        }
        if groups.len() <= 1 { return groups.into_iter().flat_map(|(_, ls)| ls).collect::<Vec<_>>().join("\n"); }
        groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
    }

    fn tools() -> Vec<Value> {
        vec![
            tool("instructions", "List, log, or check off owner instructions (syncs Hive & .hive/ledger.md).", json!({"action":s("list|add|done|drop"),"id":n("Instruction id"),"text":s("Instruction"),"folder":s("Folder"),"project":s("Project"),"session":s("Optional session/conversation id"),"note":s("Note")}), &["action"]),
            tool("add_task", "Save new work from the owner as a Hive task.", json!({"title":s("Title"),"quote":s("Owner's words"),"request":n("Request id"),"folder":s("Optional workspace folder"),"project":s("Optional project slug"),"session":s("Optional session/conversation id")}), &["title", "quote"]),
            tool("hand_off", "Hand work to Hive's orchestrator/agents (other devices or follow-up).", json!({"request":s("What to do"),"task":n("Existing task id"),"goal":s("Goal"),"decisions":s("Decisions"),"done":s("Done"),"open":s("Open"),"context":s("Context (never raw transcripts)")}), &["request"]),
            tool("sessions", "Agent-to-agent bus: list live Hive sessions or send a message.", json!({"action":s("list|message"),"task":n("Session/task id"),"text":s("Message")}), &["action"]),
            tool("end_task", "Finish a Hive task (done+outcome or not done+why+need).", json!({"task":n("Task id"),"done":{"type":"boolean"},"outcome":s("Outcome"),"why":s("Why stopped"),"need":s("Owner action needed")}), &["task", "done"]),
            tool("task_status", "Inspect a task, request reply, or all open tasks.", json!({"task":n("Task id"),"request":n("Request id")}), &[]),
            tool("add_rule", "Save a deterministic standing rule (scope: project:/folder:/node:/site:/app: or \"\"; optional `when` trigger JSON {event,path_glob,keywords} and executable `check_cmd` verified by Stop hooks).", json!({"scope":s("Scope"),"rule":s("Rule"),"quote":s("Quote"),"replaces":n("Rule id"),"check_cmd":s("Optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON {event, path_glob, keywords}"}}), &["scope", "rule", "quote"]),
            tool("get_rules", "Get applicable owner rules for a folder or project.", json!({"folder":s("Folder"),"project":s("Project")}), &[]),
            tool("memory", "Read/write structured facts, contacts, and verified site playbooks (never secrets).", json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"),"tier":s("profile|contact|playbook"),"query":s("Query"),"key":s("Key"),"value":s("Value"),"id":n("Id"),"name":s("Name"),"relation":s("Relation"),"email":s("Email"),"phone":s("Phone"),"org":s("Org"),"notes":s("Notes"),"host":s("Host"),"title":s("Title"),"steps":s("Steps"),"selectors":s("Selectors"),"ok":{"type":"boolean"}}), &["action"]),
            tool("objects", "Generalized structured JSON object store (built-in or custom kinds with FTS5 search, scoping, optional HTML views) and privacy-scrubbed core feedback (action='feedback').", json!({"action":s("list|search|put|update|delete|feedback"),"id":n("Id"),"kind":s("Kind slug"),"scope":s("Scope"),"status":s("Status"),"title":s("Title"),"query":s("Query"),"data":{"type":"object"},"when":{"type":"object"},"check_cmd":s("Command"),"view_html":s("HTML view"),"category":s("bug|ux|gap|perf|harness"),"component":s("Component"),"detail":s("Details")}), &["action"]),
            tool("reinstall", "Test, build, and restart Hive Server from any node.", json!({"pull":{"type":"boolean","description":"Pull origin/main before building when clean on main (default true)."}}), &[]),
        ]
    }

    pub struct Session { pub name: String, pub folder: String }
    impl Session {
        fn claude(id: Option<String>, folder: &str) -> Option<Session> {
            let id = id?;
            (!id.trim().is_empty()).then(|| Session { name: format!("claude:{}", id.trim()), folder: folder.into() })
        }
        fn new(client: &str, folder: String) -> Session {
            let c: String = client.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            Session { name: format!("{}:{}-{at}", if c.is_empty() { "agent" } else { &c }, std::process::id()), folder }
        }
    }

    fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<String, String> {
        let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
        let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
        let scope = || {
            let f = { let c = canonical_folder(&text("folder")); if !c.is_empty() { c } else { canonical_folder(&me.folder) } };
            let p = { let p = text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
            (f, p)
        };
        let resolve_sess = |folder: &str| -> (String, String) {
            let raw = text("session");
            if !raw.trim().is_empty() {
                let s = raw.trim().to_string();
                let h = super::harness_kind(&me.name);
                let agent = if s.contains(':') || h.is_empty() { s.clone() } else { format!("{h}:{s}") };
                let bare = s.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(s);
                return (bare, agent);
            }
            if let Some((bare, agent)) = super::sessions_file().and_then(|p| super::lookup_session_at(&p, &me.name, folder)) {
                return (bare, agent);
            }
            let bare = me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| me.name.clone());
            (bare, me.name.clone())
        };
        match name {
            "instructions" => {
                let (folder, project) = scope();
                let (sess_id, _) = resolve_sess(&folder);
                let act = text("action");
                let res = match act.trim() {
                    "" | "list" => {
                        let items = hive("GET", &format!("/api/instructions?folder={}&project={}&session={}&status=open", urlencode(&folder), urlencode(&project), urlencode(&sess_id)), None)?.as_array().cloned().unwrap_or_default();
                        return Ok(if items.is_empty() { "No open logged instructions for this session.".into() } else { items.iter().map(|r| format!("- [ ] #I{} {}", r["id"], r["text"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n") });
                    }
                    "add" => format!("Logged instruction #I{}.", hive("POST", "/api/instructions", Some(&json!({"text":text("text"),"folder":folder,"project":project,"session":sess_id,"harness":"mcp"})))?["id"]),
                    "done" | "open" | "drop" | "dropped" => {
                        let (iid, st) = (id("id")?, if act.trim() == "drop" { "dropped" } else { act.trim() });
                        hive("PATCH", &format!("/api/instructions/{iid}"), Some(&json!({"status":st,"note":text("note")})))?;
                        format!("Instruction #I{iid} marked {st}.")
                    }
                    other => return Err(format!("Unknown instructions action '{other}' (use list|add|done|drop).")),
                };
                if !folder.is_empty() {
                    let ins = hive("GET", &format!("/api/instructions?folder={}&project={}&session={}&status=open", urlencode(&folder), urlencode(&project), urlencode(&sess_id)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                    let rs = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None).map(|r| rules(&r)).unwrap_or_default();
                    ledger::sync(&folder, &project, &rs, &ins, &[]);
                }
                Ok(res)
            }
            "sessions" => match text("action").trim() {
                "" | "list" => Ok(serde_json::to_string(&hive("GET", "/api/sessions", None)?).unwrap_or_default()),
                "message" => {
                    let tid = id("task")?;
                    hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text":format!("[from {}]: {}", me.name, text("text"))})))?;
                    Ok(format!("Delivered message to session #{tid}."))
                }
                other => Err(format!("Unknown sessions action '{other}' (use list|message).")),
            },
            "add_task" => {
                let (folder, project) = scope();
                let (_, agent_name) = resolve_sess(&folder);
                let req = match a["request"].as_i64() {
                    Some(r) => r,
                    None => hive("POST", "/api/requests", Some(&json!({"text":text("quote"),"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
                };
                let t = hive("POST", "/api/tasks", Some(&json!({"request":req,"project":project,"mode":"external","title":text("title"),"quote":text("quote"),"nodes":[crate::os::KIND]})))?;
                Ok(format!("Task #{} is saved in Hive, and it's yours. When it ends, call end_task.", t["id"]))
            }
            "hand_off" => {
                let (folder, _) = scope();
                let ctx = text("context");
                let words = if ctx.trim().is_empty() { text("request") } else { format!("{}\n\nContext: {ctx}", text("request")) };
                if words.trim().is_empty() { return Err("Say what Hive should do.".into()); }
                let target = match a.get("task") {
                    Some(v) => format!("Message Hive task #{}: ", v.as_i64().filter(|n| *n > 0).ok_or("give task as a positive number")?),
                    None => String::new(),
                };
                let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"].iter().filter(|k| !text(k).trim().is_empty()).map(|k| ((*k).into(), json!(text(k)))).collect();
                let r = hive("POST", "/api/requests?wait=1", Some(&json!({"text":format!("External agent {} sends on the owner's behalf: {target}{words}", me.name),"node":crate::os::KIND,"context":{"folder":folder,"external_agent":me.name,"target_task":a["task"],"handoff":handoff}})))?;
                let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
                let mut out = format!("Hive has it as request #{}. Its orchestrator says: {}", r["id"], r["reply"].as_str().unwrap_or("(still planning)"));
                if !tasks.is_empty() { out += &format!("\nTasks:\n{}", tasks.join("\n")); }
                Ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
            }
            "end_task" => { hive("POST", &format!("/api/tasks/{}/end", id("task")?), Some(&json!({"done":a["done"]==true,"outcome":text("outcome"),"why":text("why"),"need":text("need")})))?; Ok("Recorded in Hive.".into()) }
            "task_status" => {
                let line = |t: &Value| format!("#{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
                let Some(task) = a["task"].as_i64() else {
                    if let Some(req) = a["request"].as_i64() { return Ok(hive("GET", &format!("/api/requests/{req}"), None)?.to_string()); }
                    let open: Vec<String> = hive("GET", "/api/state", None)?["tasks"].as_array().into_iter().flatten().map(line).collect();
                    return Ok(if open.is_empty() { "The owner has no open tasks.".into() } else { open.join("\n") });
                };
                let r = hive("GET", &format!("/api/tasks/{task}"), None)?;
                let t = &r["task"];
                if t.is_null() { return Err(format!("There's no task #{task}.")); }
                let mut out = line(t);
                for (k, lbl) in [("outcome", "Outcome"), ("why", "Why it stopped"), ("need", "Needs from the owner")] {
                    if let Some(v) = t[k].as_str().filter(|v| !v.is_empty()) { out += &format!("\n{lbl}: {v}"); }
                }
                let log = r["log"].as_array().cloned().unwrap_or_default();
                for l in &log[log.len().saturating_sub(10)..] { out += &format!("\n{}: {}", l["who"].as_str().unwrap_or(""), l["text"].as_str().unwrap_or("").chars().take(500).collect::<String>()); }
                Ok(out)
            }
            "add_rule" => {
                let mut body = json!({"scope":text("scope"),"text":text("rule"),"quote":text("quote")});
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
                let chk = text("check_cmd");
                if !chk.trim().is_empty() { body["check_cmd"] = json!(chk.trim()); }
                if a["when"].is_object() { body["when"] = a["when"].clone(); }
                Ok(format!("Rule R{} is saved; every agent follows it now.", hive("POST", "/api/rules", Some(&body))?["id"]))
            }
            "get_rules" => {
                let (folder, project) = scope();
                let r = rules(&hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None)?);
                Ok(if r.is_empty() { "The owner has no rules for here.".into() } else { format!("The owner's rules here (follow every one):\n{r}") })
            }
            "memory" => Ok(serde_json::to_string(&hive("POST", "/api/memory", Some(a))?).unwrap_or_default()),
            "objects" => match text("action").trim() {
                "" | "list" | "search" => Ok(serde_json::to_string(&hive("GET", &format!("/api/objects?kind={}&scope={}&status={}&q={}", urlencode(&text("kind")), urlencode(&text("scope")), urlencode(&text("status")), urlencode(&text("query"))), None)?).unwrap_or_default()),
                "put" => Ok(serde_json::to_string(&hive("POST", "/api/objects", Some(a))?).unwrap_or_default()),
                "update" => Ok(serde_json::to_string(&hive("PATCH", &format!("/api/objects/{}", id("id")?), Some(a))?).unwrap_or_default()),
                "delete" => { hive("DELETE", &format!("/api/objects/{}", id("id")?), None)?; Ok("Deleted object.".into()) }
                "feedback" => Ok(format!("Logged feedback #{}.", hive("POST", "/api/feedback", Some(&json!({"category":text("category"),"summary":text("title"),"detail":text("detail"),"component":text("component")})))?["id"])),
                other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
            },
            "reinstall" => {
                let r = hive("POST", "/api/reinstall", Some(&json!({"pull": a["pull"].as_bool().unwrap_or(true)})))?;
                Ok(r["text"].as_str().or(r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
            }
            _ => Err(format!("Hive has no tool {name}")),
        }
    }

    pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
        if me.is_none() {
            let client = m["params"]["clientInfo"]["name"].as_str().or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
            if client.is_some() || m["method"] == "tools/call" { *me = Some(Session::new(client.unwrap_or(""), folder.into())); }
        }
        hive_protocol::mcp::answer(m, INSTRUCTIONS, tools, |name, a| match run(name, a, me.as_ref().expect("named"), hive) {
            Ok(t) => (true, t, vec![]),
            Err(e) => (false, e, vec![]),
        })
    }

    pub fn serve() {
        let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else { 30 });
        let mut me = Session::claude(std::env::var("CLAUDE_CODE_SESSION_ID").ok(), &folder);
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim().is_empty() { continue; }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(m) => handle(&m, &mut me, &folder, &hive),
                Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}})),
            };
            if let Some(r) = reply { if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() { return; } }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::RefCell;
        #[test]
        fn tools_call_the_servers_api() {
            let calls = RefCell::new(Vec::new());
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
                Ok(match p {
                    "/api/requests" => json!({"id":7}),
                    "/api/requests?wait=1" => json!({"id":8,"reply":"Phone will do it.","tasks":[{"id":13,"status":"working","title":"Book"}]}),
                    "/api/requests/8" => json!({"request":{"id":8},"tasks":[{"id":13,"status":"done","outcome":"Booked"}]}),
                    "/api/tasks" => json!({"id":12}),
                    "/api/tasks/12" => json!({"task":{"id":12,"status":"needs","title":"Fix","why":"no key","need":"add"},"log":[{"who":"owner","text":"old"}]}),
                    "/api/sessions" => json!([{"id":12,"title":"Fix","mode":"direct"}]),
                    "/api/tasks/12/message" => json!({"ok":true}),
                    "/api/instructions" => json!({"id":5,"status":"open"}),
                    "/api/instructions/5" => json!({"id":5,"status":"done"}),
                    p if p.starts_with("/api/instructions?") => json!([{"id":5,"status":"open","text":"check tests"}]),
                    p if p.starts_with("/api/rules?") => json!([{"id":3,"text":"Use tabs","code":null},{"id":4,"text":"x","code":"js"}]),
                    "/api/tasks/12/end" => json!({"ok":true}),
                    "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"UW Madison"}]}),
                    "/api/objects" => json!({"id":19,"kind":"flight_watch","title":"MSN-SFO"}),
                    p if p.starts_with("/api/objects?") => json!({"objects":[{"id":19,"kind":"flight_watch","title":"MSN-SFO"}]}),
                    "/api/feedback" => json!({"id":21}),
                    "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
                    _ => return Err("Hive refused".into()),
                })
            };
            let mut me = None;
            let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
            assert!(send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}})).to_string().contains("instructions"));
            assert_eq!(send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().len(), 11);
            let mut tool = |n: &str, a: Value| {
                let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}}));
                (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string())
            };
            assert!(!tool("add_task", json!({"title":"Fix","quote":"fix"})).0);
            assert!(tool("task_status", json!({"task":12})).1.contains("no key"));
            assert!(!tool("end_task", json!({"task":12,"done":true,"outcome":"ok"})).0);
            assert!(tool("end_task", json!({"done":true})).0);
            assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs"));
            assert!(tool("instructions", json!({"action":"list"})).1.contains("#I5 check tests"));
            assert!(tool("instructions", json!({"action":"done","id":5})).1.contains("#I5 marked done"));
            assert!(tool("sessions", json!({"action":"list"})).1.contains("direct"));
            assert!(tool("sessions", json!({"action":"message","task":12,"text":"hi"})).1.contains("Delivered"));
            assert!(tool("hand_off", json!({"request":"book","goal":"A table for six","open":"No time picked"})).1.contains("request #8"));
            assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
            assert!(tool("add_rule", json!({"scope":"","rule":"r","quote":"q"})).0);
            assert!(tool("memory", json!({"action":"search","query":"Madison"})).1.contains("UW Madison"));
            assert!(tool("objects", json!({"action":"put","kind":"flight_watch","title":"MSN-SFO"})).1.contains("MSN-SFO"));
            assert!(tool("objects", json!({"action":"feedback","title":"Hook gap","component":"hooks"})).1.contains("#21"));
            assert!(tool("reinstall", json!({})).1.contains("abc123"));
            let calls = calls.into_inner();
            assert!(calls[0].1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
            let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
            assert_eq!((&sent["handoff"], sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:")), (&json!({"goal":"A table for six","open":"No time picked"}), true));
            assert_eq!(calls[4].0, format!("GET /api/rules?folder=/work/my%20app&project=my%20app&node={}", crate::os::KIND));
        }

        #[test]
        fn a_claude_code_session_keeps_the_id_its_hooks_report() {
            assert!(Session::claude(None, "/x").is_none() && Session::claude(Some(" ".into()), "/x").is_none());
            let me = Session::claude(Some("sess-1".into()), "/repo/hive").unwrap();
            assert_eq!(me.name, "claude:sess-1");
            let calls = RefCell::new(Vec::new());
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id":7})) };
            run("add_task", &json!({"title":"Fix","quote":"fix"}), &me, &hive).unwrap();
            run("hand_off", &json!({"request":"book","done":"Found the bug"}), &me, &hive).unwrap();
            let calls = calls.into_inner();
            assert_eq!((&calls[0].1["agent"], &calls[2].1["context"]["external_agent"], &calls[2].1["context"]["handoff"]), (&json!("claude:sess-1"), &json!("claude:sess-1"), &json!({"done":"Found the bug"})));
            // Separate folders under the same Antigravity MCP process resolve to distinct conversation IDs.
            let sf = std::env::temp_dir().join(format!("hive-sess-map-{}.json", std::process::id()));
            std::fs::remove_file(&sf).ok();
            crate::harness::remember_session_at(&sf, "antigravity", "/tmp/hive", "conv-hive");
            crate::harness::remember_session_at(&sf, "antigravity", "/tmp/omni_codec", "conv-omni");
            assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/hive"), Some(("conv-hive".into(), "antigravity:conv-hive".into())));
            assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/omni_codec"), Some(("conv-omni".into(), "antigravity:conv-omni".into())));
            std::fs::remove_file(&sf).ok();
        }
    }
}
