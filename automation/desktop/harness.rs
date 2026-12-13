//! Shared AI harness integration: connect/detect (Antigravity/Claude/Codex/Cursor/Gemini), deterministic instruction ledger hooks, and stdio MCP.
use hive_protocol::{canonical_folder, infer_project};

const DONE_INVARIANT: &str = "Call `end_task(task=ID, done=true, outcome=...)` immediately as soon as each individual task's actual observable deliverable is completed, rendered/delivered, and verified — never wait until session end to check off finished tasks, never mark done beforehand, and never leave a built & verified task waiting just for the owner to try it (stop with `done=false, why, need` only when genuinely blocked on owner action).";
const MEMORY_INVARIANT: &str = "Proactively organize and retrieve the owner's durable context: whenever the owner shares stable facts (orgs, roles, handles, devices, recurring preferences, workflows — never secrets or one-off task logs), save concise structured entries via `memory` (`save_profile`/`save_contact`/`save_playbook`) or `objects` (never `instruction_ledger`), and search `memory`/`objects` first before asking the owner.";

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

fn write_atomic(path: &std::path::Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() { std::fs::rename(&tmp, path).ok(); }
}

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
    if h.is_empty() { return None; }
    let map: serde_json::Map<String, serde_json::Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    if !f.is_empty() {
        if let Some(sid) = map.get(&format!("{h}:{f}")).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some((sid.into(), format!("{h}:{sid}"), f));
        }
    }
    let last = map.get(&format!("last:{h}"))?;
    let sid = last["session"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let lf = last["folder"].as_str().map(canonical_folder).unwrap_or_default();
    Some((sid.into(), format!("{h}:{sid}"), if !f.is_empty() && lf.is_empty() { f } else { lf }))
}

pub mod ledger {
    use super::{canonical_folder, write_atomic};
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    const CUES: &[&str] = &["never ", "always ", "don't ", "stop doing", "minimum lines", "remember to", "instead of"];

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

    fn sid_key(session: &str) -> &str { let s = session.trim(); if s.is_empty() { "local" } else { s } }
    fn read_doc(jp: &Path) -> Value { std::fs::read(jp).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({})) }
    fn cap_chars(s: &str, max: usize) -> String {
        if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" }
    }
    fn push_capped(arr: &mut Vec<String>, item: String, max_items: usize, max_item: usize, max_total: Option<usize>) {
        let clean = cap_chars(&item.split_whitespace().collect::<Vec<_>>().join(" "), max_item);
        if clean.is_empty() { return; }
        arr.retain(|x| !x.eq_ignore_ascii_case(&clean));
        arr.push(clean);
        if arr.len() > max_items { arr.drain(0..arr.len() - max_items); }
        if let Some(cap) = max_total {
            while arr.len() > 1 && arr.iter().map(|s| s.chars().count() + 3).sum::<usize>() > cap { arr.remove(0); }
            if let Some(only) = arr.first_mut().filter(|s| s.chars().count() + 3 > cap) { *only = cap_chars(only, cap.saturating_sub(3)); }
        }
    }
    fn str_list(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }

    pub fn sync(folder: &str, project: &str, session: &str, rules: &str, tasks: &[Value], prune_prompts: bool) -> Option<PathBuf> {
        let path = prepare(folder)?;
        let mut md = format!("# Hive Tasks{}\n<!-- Auto-managed by Hive hooks. -->\n\n## Open Tasks (complete all before stopping)\n",
            if project.is_empty() { String::new() } else { format!(" ({project})") });
        if tasks.is_empty() { md.push_str("- _(none)_\n"); }
        for t in tasks { md.push_str(&format!("- [ ] #{} [{}] {}\n", t["id"], t["status"].as_str().unwrap_or("open"), t["title"].as_str().unwrap_or(""))); }
        if !rules.trim().is_empty() { md.push_str(&format!("\n## Active Rules\n{}\n", rules.trim())); }
        write_atomic(&path, md.as_bytes());
        let jp = path.with_extension("json");
        let mut doc = read_doc(&jp);
        let had_tasks = doc["tasks"].as_array().is_some_and(|a| !a.is_empty());
        doc["project"] = json!(project);
        doc["tasks"] = json!(tasks);
        if (prune_prompts || had_tasks) && tasks.is_empty() && !session.trim().is_empty() {
            if let Some(s) = doc.get_mut("sessions").and_then(|x| x.get_mut(sid_key(session))).and_then(Value::as_object_mut) {
                s.insert("prompts".into(), json!([]));
            }
        }
        if let Ok(jb) = serde_json::to_vec_pretty(&doc) { write_atomic(&jp, &jb); }
        Some(path)
    }

    pub fn record_prompt(folder: &str, session: &str, prompt: &str) {
        let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.is_empty() { return; }
        let Some(jp) = prepare(folder).map(|p| p.with_extension("json")) else { return };
        let mut doc = read_doc(&jp);
        if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
        let sid = sid_key(session);
        if !doc["sessions"][sid].is_object() { doc["sessions"][sid] = json!({}); }
        let mut prompts = str_list(&doc["sessions"][sid]["prompts"]);
        push_capped(&mut prompts, clean.clone(), 6, 200, None);
        let mut constraints = str_list(&doc["sessions"][sid]["constraints"]);
        for line in prompt.lines() {
            for seg in line.split(". ").flat_map(|s| s.split("! ")).flat_map(|s| s.split("? ")).flat_map(|s| s.split("; ")) {
                let low = seg.replace('’', "'").to_ascii_lowercase();
                if CUES.iter().any(|c| low.contains(c)) {
                    push_capped(&mut constraints, seg.trim().into(), 8, 200, Some(800));
                }
            }
        }
        doc["sessions"][sid]["prompts"] = json!(prompts);
        doc["sessions"][sid]["constraints"] = json!(constraints);
        if let Ok(jb) = serde_json::to_vec_pretty(&doc) { write_atomic(&jp, &jb); }
    }

    pub fn prune_prompts(folder: &str, session: &str) {
        if session.trim().is_empty() { return; }
        let Some(jp) = prepare(folder).map(|p| p.with_extension("json")) else { return };
        let mut doc = read_doc(&jp);
        if let Some(s) = doc.get_mut("sessions").and_then(|x| x.get_mut(sid_key(session))).and_then(Value::as_object_mut) {
            if !s.get("prompts").and_then(Value::as_array).is_none_or(Vec::is_empty) {
                s.insert("prompts".into(), json!([]));
                if let Ok(jb) = serde_json::to_vec_pretty(&doc) { write_atomic(&jp, &jb); }
            }
        }
    }

    pub fn session_state(folder: &str, session: &str) -> (Vec<String>, Vec<String>) {
        let Some(jp) = prepare(folder).map(|p| p.with_extension("json")) else { return (vec![], vec![]) };
        let doc = read_doc(&jp);
        let s = &doc["sessions"][sid_key(session)];
        (str_list(&s["prompts"]), str_list(&s["constraints"]))
    }

    pub fn record_offline(folder: &str, session: &str, prompt: &str) -> Option<PathBuf> {
        let path = prepare(folder)?;
        let cur = std::fs::read_to_string(&path).unwrap_or_else(|_| "# Hive Ledger (offline)\n\n## Open Owner Instructions\n".into());
        let line = format!("- [ ] [{}] {}", sid_key(session), prompt.trim().replace('\n', " "));
        if !cur.contains(&line) {
            std::fs::write(&path, format!("{cur}{}{line}\n", if cur.ends_with('\n') { "" } else { "\n" })).ok();
        }
        record_prompt(folder, session, prompt);
        Some(path)
    }

    pub fn offline_open(folder: &str, session: &str) -> String {
        let p = Path::new(folder).join(".hive/ledger.md");
        let Ok(raw) = std::fs::read_to_string(&p) else { return String::new() };
        let tag = format!("- [ ] [{}] ", sid_key(session));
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
    use super::{canonical_folder, infer_project, ledger, mcp::{call, rules, Hive}, urlencode, write_atomic, DONE_INVARIANT, MEMORY_INVARIANT};
    use hive_protocol::rules::{bloat_report, bloat_report_staged, glob_matches, is_destructive_shell, is_one_way_shell, is_protected_path, run_check_cmd, when_matches};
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
        if let Ok(b) = serde_json::to_vec(&list) { write_atomic(path, &b); }
        false
    }
    fn clear_compacted(path: &Path, session: &str) {
        if session.is_empty() { return; }
        let Ok(b) = std::fs::read(path) else { return };
        let Ok(mut list) = serde_json::from_slice::<Vec<String>>(&b) else { return };
        let (rk, tp, mp) = (format!("rules:{session}"), format!("toolrule:{session}:"), format!("mem:{session}:"));
        let before = list.len();
        list.retain(|k| k != &rk && !k.starts_with(&tp) && !k.starts_with(&mp));
        if list.len() != before {
            if let Ok(nb) = serde_json::to_vec(&list) { write_atomic(path, &nb); }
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
        if let Ok(b) = serde_json::to_vec(&list) { write_atomic(path, &b); }
        false
    }
    fn tool_name(e: &Value) -> &str {
        e["tool_name"].as_str().or(e["toolName"].as_str()).or(e["toolCall"]["name"].as_str()).or(e["name"].as_str()).unwrap_or("")
    }
    fn tool_roots(e: &Value) -> [&Value; 5] { [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] }
    fn touched_path(e: &Value, folder: &str) -> String {
        let raw = tool_roots(e).into_iter()
            .filter_map(|obj| ["file_path", "path", "Path", "TargetFile", "target_file", "AbsolutePath"].iter().find_map(|k| obj[*k].as_str()))
            .find(|s| !s.trim().is_empty()).unwrap_or("");
        if raw.is_empty() { String::new() } else if raw.starts_with('/') || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) }
    }
    fn git_commit_target(cmd: &str, default_folder: &str) -> Option<(String, bool)> {
        let (mut cur_dir, mut saw_add_all) = (default_folder.trim().to_string(), false);
        for seg in cmd.split([';', '\n', '|']).flat_map(|s| s.split("&&")) {
            let toks: Vec<&str> = seg.split_whitespace().collect();
            let mut i = 0;
            while i < toks.len() && toks[i].contains('=') && !toks[i].starts_with('-') { i += 1; }
            if i >= toks.len() { continue; }
            if toks[i] == "cd" && i + 1 < toks.len() {
                let d = toks[i + 1].trim_matches(&['"', '\''][..]);
                if !d.is_empty() && !d.starts_with('-') { cur_dir = d.to_string(); }
                continue;
            }
            let bin = toks[i].rsplit('/').next().unwrap_or(toks[i]);
            if bin != "git" { continue; }
            let (mut j, mut c_dir, mut sub) = (i + 1, String::new(), "");
            while j < toks.len() {
                let a = toks[j];
                if a == "-C" && j + 1 < toks.len() { c_dir = toks[j + 1].trim_matches(&['"', '\''][..]).into(); j += 2; continue; }
                if (a == "-c" || a == "--git-dir" || a == "--work-tree") && j + 1 < toks.len() { j += 2; continue; }
                if a.starts_with('-') { j += 1; continue; }
                sub = a;
                break;
            }
            if sub == "add" && toks[j + 1..].iter().any(|a| matches!(*a, "-A" | "--all" | ".")) {
                saw_add_all = true;
            } else if sub == "commit" {
                let all_flag = saw_add_all || toks[j + 1..].iter().any(|a| *a == "--all" || (a.starts_with('-') && !a.starts_with("--") && a.contains('a')));
                let dir = if !c_dir.is_empty() { c_dir } else { cur_dir };
                return Some((dir, all_flag));
            }
        }
        None
    }

    fn shell_cmd(e: &Value) -> Option<&str> {
        tool_roots(e).into_iter().flat_map(|obj| ["command", "CommandLine"].into_iter().filter_map(|k| obj[k].as_str())).find(|s| !s.trim().is_empty())
    }
    fn select_rules(rows: &Value, event: &str, folder: &str, prompt: &str, full: bool) -> (String, Vec<i64>) {
        let prompt_low = prompt.to_lowercase();
        let prose: Vec<&Value> = rows.as_array().into_iter().flatten().filter(|x| {
            (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
                && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
                && when_matches(x, event, folder, &prompt_low)
        }).collect();
        if prose.is_empty() { return (String::new(), vec![]); }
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
            let (mut lines, mut ids, mut used) = (Vec::new(), Vec::new(), 0usize);
            for (_, id, r) in hits.into_iter().take(4) {
                let line = fmt(r);
                if used + line.len() + 1 > 600 && !lines.is_empty() { break; }
                used += line.len() + 1;
                if id > 0 { ids.push(id); }
                lines.push(line);
            }
            return (lines.join("\n"), ids);
        }
        // Full compact kernel (SessionStart / post-compaction): balance newest project/scoped rules (~800 chars) + newest global rules (~600 chars), prioritizing prompt matches.
        let (mut scoped, mut global): (Vec<&Value>, Vec<&Value>) = prose.into_iter().partition(|r| !r["scope"].as_str().unwrap_or("").trim().is_empty());
        let ord = |a: &&Value, b: &&Value| score(b).cmp(&score(a)).then_with(|| rid(b).cmp(&rid(a)));
        scoped.sort_by(ord);
        global.sort_by(ord);
        let (mut lines, mut ids, mut omitted) = (Vec::new(), Vec::new(), 0usize);
        let mut pack = |items: Vec<&Value>, cap: usize| {
            let mut used = 0usize;
            for r in items {
                let line = fmt(r);
                if used + line.len() + 1 > cap && used > 0 { omitted += 1; continue; }
                used += line.len() + 1;
                if rid(&r) > 0 { ids.push(rid(&r)); }
                lines.push(line);
            }
        };
        pack(scoped, 800);
        pack(global, 600);
        if omitted > 0 { lines.push(format!("(+{omitted} more rules via get_rules)")); }
        (lines.join("\n"), ids)
    }
    fn stop_bucket() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 90).unwrap_or(0)
    }
    fn heartbeat_due(seen_file: Option<&Path>, session: &str) -> bool {
        if session.is_empty() { return false; }
        let bucket = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 45).unwrap_or(0);
        seen_file.is_none_or(|p| !already_seen(p, &format!("hb:{session}:{bucket}")))
    }
    fn open_task_lines(rows: &[Value]) -> String {
        rows.iter()
            .map(|t| {
                let blocked: Vec<String> = t["blocked_by"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|d| format!("#{d}")).collect();
                let suffix = if blocked.is_empty() { String::new() } else { format!(" (waiting on {})", blocked.join(", ")) };
                format!("- [ ] #{} [{}] {}{}", t["id"], t["status"].as_str().unwrap_or("working"), t["title"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>(), suffix)
            })
            .collect::<Vec<_>>().join("\n")
    }
    fn write_payload_lines(e: &Value) -> usize {
        let mut net = 0usize;
        for root in tool_roots(e) {
            if let Some(edits) = root["Edits"].as_array().or_else(|| root["edits"].as_array()) {
                let mut sum = 0usize;
                for ed in edits {
                    let add = ed["Replacement"].as_str().or(ed["replacement"].as_str()).map(|s| s.lines().count()).unwrap_or(0);
                    let rem = ed["Target"].as_str().or(ed["target"].as_str()).map(|s| s.lines().count()).unwrap_or(0);
                    sum += add.saturating_sub(rem);
                }
                if sum > 0 { net = net.max(sum); }
            }
            for k in ["Content", "content", "Replacement", "ReplacementContent", "CodeContent", "new_string", "file_text"] {
                if let Some(s) = root[k].as_str() {
                    let add = s.lines().count();
                    let rem = ["Target", "old_string", "TargetContent"].iter().find_map(|rk| root[*rk].as_str()).map(|t| t.lines().count()).unwrap_or(0);
                    let diff = add.saturating_sub(rem);
                    if diff > 0 { net = net.max(diff); }
                }
            }
        }
        net
    }
    fn deny_pretool(agy: bool, reason: String) -> Value {
        json!({"decision": if agy { "deny" } else { "block" }, "reason": reason})
    }
    fn send_telemetry(hive: Hive, ids: &[i64], trigger: &str, session: &str, note: &str, passed: bool) {
        if ids.is_empty() { return; }
        let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": ids, "passed": passed, "trigger": trigger, "session": session, "note": note})));
    }
    fn inject_rules(out: &mut String, raw_rs: &Value, trigger: &str, folder: &str, prompt: &str, full: bool, reachable: bool, hive: Hive, session: &str) {
        let (compact, rids) = select_rules(raw_rs, trigger, folder, prompt, full);
        if !compact.is_empty() {
            *out += &format!("The owner's Hive rules here (follow every one; cite `[R<id>]` and original quote when enforcing or justifying a tradeoff for an injected rule or memory):\n{compact}\n");
            if reachable { send_telemetry(hive, &rids, trigger, session, folder, true); }
        }
    }
    fn append_bullets(out: &mut String, header: &str, items: &[String]) {
        if !items.is_empty() {
            *out += &format!("{header}:\n{}\n", items.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"));
        }
    }
    fn recall_memory(hive: Hive, seen_file: Option<&Path>, session: &str, prompt: &str) -> String {
        let q: String = prompt.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| w.len() >= 2).take(10).collect::<Vec<_>>().join(" ");
        if q.len() < 3 { return String::new(); }
        let Ok(res) = hive("GET", &format!("/api/memory?q={}&limit=3", urlencode(&q)), None) else { return String::new() };
        let (mut lines, mut used) = (Vec::new(), 0usize);
        for m in res["results"].as_array().into_iter().flatten().take(3) {
            let tier = m["tier"].as_str().unwrap_or("");
            if tier == "playbook" && m["stale"].as_bool() == Some(true) { continue; }
            let (tag, line) = match tier {
                "profile" => {
                    let (k, v) = (m["key"].as_str().unwrap_or(""), m["value"].as_str().unwrap_or(""));
                    (format!("profile:{k}:{}", fnv1a(v)), format!("- [profile] {k}: {v}"))
                }
                "contact" => {
                    let name = m["name"].as_str().unwrap_or("");
                    let meta: Vec<&str> = ["relation", "email", "phone", "org", "notes"].iter().filter_map(|k| m[*k].as_str().filter(|s| !s.trim().is_empty())).collect();
                    let txt = if meta.is_empty() { format!("- [contact] {name}") } else { format!("- [contact] {name}: {}", meta.join(", ")) };
                    (format!("contact:{}:{}", m["id"], fnv1a(&txt)), txt)
                }
                "playbook" => {
                    let txt = format!("- [playbook:{}] {}: {}", m["host"].as_str().unwrap_or(""), m["title"].as_str().unwrap_or(""), m["steps"].as_str().unwrap_or(""));
                    (format!("playbook:{}:{}", m["id"], fnv1a(&txt)), txt)
                }
                _ => {
                    let txt = m["text"].as_str().or(m["value"].as_str()).unwrap_or("").trim();
                    if txt.is_empty() { continue; }
                    (format!("other:{}", fnv1a(txt)), format!("- {txt}"))
                }
            };
            if seen_file.is_some_and(|p| !session.is_empty() && already_seen(p, &format!("mem:{session}:{tag}"))) { continue; }
            let capped = if used == 0 && line.chars().count() > 400 { line.chars().take(399).collect::<String>() + "…" } else { line };
            let clen = capped.chars().count();
            if used + clen + usize::from(!lines.is_empty()) > 400 { break; }
            used += clen + usize::from(!lines.is_empty());
            lines.push(capped);
        }
        lines.join("\n")
    }
    fn emit(agy: bool, event: &str, text: &str) -> Option<Value> {
        let t = text.trim();
        (!t.is_empty()).then(|| if agy { json!({"injectSteps":[{"systemMessage":{"systemMessage":t}}]}) } else { json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":t}}) })
    }
    fn fetch_scope(hive: Hive, folder: &str, project: &str, session: &str) -> (Value, String, Vec<Value>, Vec<Value>, bool) {
        let rules_res = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None);
        let reachable = rules_res.is_ok();
        let raw_rules = rules_res.unwrap_or(Value::Null);
        let rs = rules(&raw_rules);
        let mut tasks = if !session.is_empty() {
            hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
        } else { Vec::new() };
        let mut msgs = Vec::new();
        if !session.is_empty() {
            if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                msgs = r["messages"].as_array().cloned().unwrap_or_default();
                if tasks.is_empty() { tasks = r["tasks"].as_array().cloned().unwrap_or_default(); }
            }
        }
        (raw_rules, rs, tasks, msgs, reachable)
    }

    fn handle_with_seen(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
        let (agy, session, folder) = (is_agy(e, cli_harness), session_id(e), resolve_folder(e));
        let (harness, project) = (if !cli_harness.is_empty() { cli_harness } else if agy { "antigravity" } else { "claude" }, infer_project(&folder));
        if !session.is_empty() {
            if let Some(sf) = seen_file.map(|p| p.with_file_name("active-sessions.json")).or_else(super::sessions_file) {
                super::remember_session_at(&sf, harness, &folder, session);
            }
        }
        let raw_event = if !cli_event.is_empty() { cli_event } else { e["hookEventName"].as_str().or(e["hook_event_name"].as_str()).or(e["event"].as_str()).unwrap_or("") };
        let event = norm_event(raw_event);
        let out_event = e["hook_event_name"].as_str().or(e["hookEventName"].as_str()).unwrap_or(event);

        if event == "PreToolUse" {
            let mut notes = Vec::new();
            if heartbeat_due(seen_file, session) {
                if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                    for m in r["messages"].as_array().into_iter().flatten() {
                        if let Some(txt) = m["text"].as_str().filter(|s| !s.trim().is_empty()) {
                            notes.push(format!("Hive inbox / unblocked dependency: {txt}"));
                        }
                    }
                }
            }
            let target = touched_path(e, &folder);
            let write_lines = write_payload_lines(e);
            let tname = tool_name(e).to_ascii_lowercase();
            let is_edit = write_lines > 0 || ["edit", "write", "replace"].iter().any(|k| tname.contains(k));
            if is_edit && !target.is_empty() && is_protected_path(&target) {
                return Some(deny_pretool(agy, format!("Blocked edit to protected file `{target}` (`SPECS.md` and `AGENTS.md` are read-only to agents).")));
            }
            if let Some(cmd) = shell_cmd(e) {
                if let Some(why) = is_destructive_shell(cmd) {
                    return Some(deny_pretool(agy, format!("Blocked destructive shell command ({why}). Ask the owner for explicit confirmation if truly intended.")));
                }
                if let Some(why) = is_one_way_shell(cmd) {
                    return Some(deny_pretool(agy, format!("Blocked one-way-door command ({why}). Ask the owner for explicit confirmation before running.")));
                }
                if let Some((dir, stages_all)) = git_commit_target(cmd, &folder) {
                    if !dir.is_empty() && Path::new(&dir).is_dir() {
                        if let Some(msg) = bloat_report_staged(&dir).or_else(|| stages_all.then(|| bloat_report(&dir)).flatten()) {
                            return Some(deny_pretool(agy, msg));
                        }
                    }
                }
            }
            let target_low = target.to_ascii_lowercase();
            let non_code = target_low.ends_with(".lock") || target_low.ends_with(".md") || target_low.contains("/.gemini/");
            if write_lines > 250 && !target.is_empty() && !non_code {
                return Some(deny_pretool(agy, format!("Blocked by Hive anti-bloat guard: adding {write_lines} net lines to `{target}` in one call (limit 250). Reuse existing code, cut boilerplate, or split into smaller verified edits.")));
            }
            if is_edit && write_lines > 40 && !folder.is_empty() && !non_code {
                if let Some(msg) = bloat_report(&folder) {
                    return Some(deny_pretool(agy, format!("Blocked by Hive anti-bloat guard before adding {write_lines} more lines: {msg}")));
                }
            }
            if !target.is_empty() {
                let raw_rs = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None).unwrap_or(Value::Null);
                let (mut hits, mut rids) = (Vec::new(), Vec::new());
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
                    if rid > 0 { rids.push(rid); }
                    hits.push(format!("- R{rid} {}", r["text"].as_str().unwrap_or("")));
                    if hits.len() >= 4 { break; }
                }
                if !hits.is_empty() {
                    send_telemetry(hive, &rids, "before_edit", session, &target, true);
                    notes.push(format!("Path-matched Hive rule(s) for `{target}` (cite `[R<id>]` when enforcing):\n{}", hits.join("\n")));
                }
            }
            if notes.is_empty() || agy { return None; }
            return emit(false, out_event, &notes.join("\n"));
        }

        if event == "Stop" {
            let reason = e["terminationReason"].as_str().unwrap_or("");
            if e["continuationActive"].as_bool().unwrap_or(false) || e["stop_hook_active"].as_bool().unwrap_or(false) || (!reason.is_empty() && reason != "NO_TOOL_CALL") || session.is_empty() {
                return None;
            }
            let open_res = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None);
            let list = match &open_res {
                Ok(v) => {
                    let actionable: Vec<Value> = v.as_array().cloned().unwrap_or_default().into_iter().filter(|t| {
                        t["blocked_by"].as_array().is_none_or(|b| b.is_empty())
                    }).collect();
                    open_task_lines(&actionable)
                }
                Err(_) if !folder.is_empty() => ledger::offline_open(&folder, session),
                Err(_) => String::new(),
            };
            if !list.is_empty() {
                if seen_file.is_some_and(|p| already_seen(p, &format!("stop:{session}:{:016x}:{}", fnv1a(&list), stop_bucket()))) {
                    return None;
                }
                let msg = format!("Unfinished Hive Tasks remain for this session:\n{list}\nKeep working through EVERY open Task and call `end_task(task=ID, done=true, outcome=...)` (or `done=false, why=..., need=...` if blocked on the owner) before stopping. {DONE_INVARIANT}");
                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
            }
            if !folder.is_empty() {
                if let Ok(rv) = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None) {
                    for r in rv.as_array().into_iter().flatten() {
                        let cmd = r["check_cmd"].as_str().unwrap_or("").trim();
                        if cmd.is_empty() { continue; }
                        let rid = r["id"].as_i64().unwrap_or(0);
                        match run_check_cmd(cmd, Path::new(&folder), 30) {
                            Ok(()) => send_telemetry(hive, &[rid], "check_cmd", session, cmd, true),
                            Err(err) => {
                                send_telemetry(hive, &[rid], "check_cmd", session, cmd, false);
                                let msg = format!("Executable Hive rule R{rid} failed (`{cmd}`):\n{err}\nFix before stopping.");
                                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
                            }
                        }
                    }
                }
                if let Some(msg) = bloat_report(&folder) {
                    if !seen_file.is_some_and(|p| already_seen(p, &format!("bloat:{session}:{:016x}", fnv1a(&msg)))) {
                        return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
                    }
                }
                if open_res.is_ok() { ledger::prune_prompts(&folder, session); }
            }
            let _ = hive("GET", &format!("/api/inbox?session={}&idle=1", urlencode(session)), None);
            return None;
        }

        let mut out = String::new();
        if event == "SessionStart" {
            let (raw_rs, rs, tasks, _, reachable) = fetch_scope(hive, &folder, &project, session);
            inject_rules(&mut out, &raw_rs, "session_start", &folder, "", true, reachable, hive, session);
            if let Some(p) = seen_file { if !session.is_empty() { let _ = already_seen(p, &format!("rules:{session}")); } }
            out += &format!("Hive built-in defaults: answer the owner's questions directly first; write the minimum code necessary, reuse/consolidate existing helpers instead of duplicating, delete replaced/legacy code in the same commit, and verify all tests before stopping. {DONE_INVARIANT}\n");
            if !agy {
                out += "If this harness has a native checklist (`TaskCreate`/`TaskUpdate` or `update_plan`), mirror your open Hive Tasks there so the owner sees them live.\n";
            }
            let tl = open_task_lines(&tasks);
            if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
            let is_compact = e["source"].as_str() == Some("compact");
            let (prompts, constraints) = ledger::session_state(&folder, session);
            if is_compact { append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts); }
            append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            ledger::sync(&folder, &project, session, &rs, &tasks, !is_compact);
            if let Ok(m) = hive("GET", "/api/memory?tier=profile", None) {
                let keys: Vec<&str> = m["profile"].as_array().into_iter().flatten().filter_map(|r| r["key"].as_str()).filter(|k| !k.starts_with("chat.")).take(25).collect();
                if !keys.is_empty() { out += &format!("Hive profile keys via `memory`: {}.\n", keys.join(", ")); }
            }
            if let Ok(o) = hive("GET", "/api/objects", None) {
                let mut kinds: Vec<&str> = o["objects"].as_array().into_iter().flatten().filter_map(|r| r["kind"].as_str()).collect();
                kinds.sort_unstable(); kinds.dedup();
                if !kinds.is_empty() { out += &format!("Hive Data collections via `objects`: {}.\n", kinds.join(", ")); }
            }
            out += &format!("{MEMORY_INVARIANT}\n");
            return emit(agy, out_event, &out);
        }
        if event == "PreCompact" {
            if let Some(p) = seen_file { clear_compacted(p, session); }
            return emit(agy, out_event, "Before compaction: save confirmed rules (`add_rule`), structured data (`objects`/`memory`, never secrets), and check `.hive/ledger.md` so no open Tasks are lost.");
        }

        let inv = e["invocationNum"].as_i64().unwrap_or(0);
        let prompt = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim();
        if prompt.starts_with("<CONTEXT_SUMMARY>") {
            if let Some(p) = seen_file { clear_compacted(p, session); }
            let (raw_rs, _, tasks, msgs, reachable) = fetch_scope(hive, &folder, &project, session);
            inject_rules(&mut out, &raw_rs, "after_compact", &folder, "", true, reachable, hive, session);
            if let Some(p) = seen_file { if !session.is_empty() { let _ = already_seen(p, &format!("rules:{session}")); } }
            for m in &msgs { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            let tl = if reachable { open_task_lines(&tasks) } else { ledger::offline_open(&folder, session) };
            if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
            let (prompts, constraints) = ledger::session_state(&folder, session);
            append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts);
            append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            out += &format!("Post-compaction recovery: finish all open tasks via `end_task`. {DONE_INVARIANT}\n");
            return emit(agy, out_event, &out);
        }
        let is_subagent = e["permission_mode"].as_str() == Some("bypassPermissions") || prompt.len() > 2500;
        let from_owner = !prompt.is_empty() && !is_subagent && !["<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message", "<SYSTEM_MESSAGE>"].iter().any(|t| prompt.starts_with(t));
        if matches!(event, "UserPromptSubmit" | "PreInvocation") && from_owner && !seen_file.is_some_and(|p| prompt_repeated(p, session, fnv1a(prompt))) {
            let (raw_rs, rs, tasks, msgs, reachable) = fetch_scope(hive, &folder, &project, session);
            let need_full = seen_file.is_none_or(|p| session.is_empty() || !already_seen(p, &format!("rules:{session}")));
            let ev_tag = if need_full { "after_compact" } else { "on_prompt" };
            inject_rules(&mut out, &raw_rs, ev_tag, &folder, prompt, need_full, reachable, hive, session);
            for m in &msgs { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            let (prev_prompts, constraints) = ledger::session_state(&folder, session);
            if need_full {
                append_bullets(&mut out, "Unfinished owner prompts for this session", &prev_prompts);
                append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            }
            if reachable {
                let mem = recall_memory(hive, seen_file, session, prompt);
                if !mem.is_empty() { out += &format!("Relevant Hive memory:\n{mem}\n"); }
                ledger::sync(&folder, &project, session, &rs, &tasks, false);
                ledger::record_prompt(&folder, session, prompt);
                let tl = open_task_lines(&tasks);
                if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
                if need_full {
                    let ctx_hint = if !session.is_empty() && !folder.is_empty() {
                        format!(" — ALWAYS pass `session=\"{session}\"` and `folder=\"{folder}\"` so parallel conversations stay in separate Hive sessions")
                    } else { String::new() };
                    out += &format!("Active Hive Tasks (single unified tracker): Answer the owner's questions directly first. Immediately call `add_task` right now to record clean, context-aware Task(s) for any actionable ask in this prompt{ctx_hint} — pass `tasks: [{{title, quote}}, ...]` when multiple tasks are in one prompt (skip only pure 1-word acks). Save ONLY owner-specific personal/project/site preferences via `add_rule` (never universal Hive behaviors or Hive bugs — those belong in Hive core). {MEMORY_INVARIANT} Finish EVERY open Task in this session via `end_task` — {DONE_INVARIANT} Keep code minimal (reuse helpers, delete replaced legacy code in the same commit). Stay in this session; use `hand_off` only when you need Hive's orchestrator or another device.\n");
                } else {
                    let scope_arg = if !session.is_empty() && !folder.is_empty() { format!("(session=\"{session}\", folder=\"{folder}\")") } else { String::new() };
                    out += &format!("Hive: log new asks via `add_task{scope_arg}`; answer questions directly first; call `end_task` immediately as each task is verified; save only personal/project preferences via `add_rule`.\n");
                }
            } else if let Some(p) = ledger::record_offline(&folder, session, prompt) {
                out += &format!("Hive offline; owner prompt logged locally to {}. Work through every open item until complete.\n", p.display());
            }
            return emit(agy, out_event, &out);
        }
        if !session.is_empty() && (inv == 0 || heartbeat_due(seen_file, session)) {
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
            assert!(sys.contains("R113 Answer first") && sys.contains("[R<id>]") && sys.contains("#42") && sys.contains("add_task") && first.get("hookSpecificOutput").is_none());
            let md = std::fs::read_to_string(dir.join(".hive/ledger.md")).unwrap();
            assert!(md.contains("#42 [working] Fix color shift") && md.contains("R113 Answer first"));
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
            // Second immediate Stop with unchanged open tasks yields cleanly (no infinite Stop loop while waiting on async tasks).
            assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            let mut stop2 = stop.clone(); stop2["continuationActive"] = json!(true);
            assert!(handle_with_seen(&stop2, "antigravity", "Stop", &hive, Some(&seen)).is_none());
            // Executable rule check_cmd blocks Stop when failing, allows when passing.
            let exec_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":99,"text":"Must pass","scope":"","check_cmd":"exit 1"}])); }
                Ok(json!({}))
            };
            let stop_exec = json!({"hookEventName":"Stop","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
            let blocked = handle_with_seen(&stop_exec, "antigravity", "Stop", &exec_hive, Some(&seen)).unwrap();
            assert_eq!(blocked["decision"], "continue");
            assert!(blocked["reason"].as_str().unwrap().contains("R99"));
            // Anti-bloat guard HARD-BLOCKS large Antigravity/Claude PreToolUse writes (incl. Edits[]), untracked bloat, AND mid-turn git commit bloat.
            let big = "const x = 1;\n".repeat(360);
            let pre_big = json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"write_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Content":big}}});
            let pre_out = handle_with_seen(&pre_big, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert_eq!(pre_out["decision"], "deny");
            assert!(pre_out["reason"].as_str().unwrap().contains("anti-bloat guard"));
            let pre_edits = json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Edits":[{"Target":"a","Replacement":big}]}}});
            assert_eq!(handle_with_seen(&pre_edits, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            let git_ok = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success());
            if git_ok {
                std::fs::write(dir.join("base.ts"), "a\nb\nc\nd\ne\nf\n").unwrap();
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "base.ts"]).status();
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]).status();
                std::fs::write(dir.join("base.ts"), "a\n").unwrap(); // -5 deletions
                std::fs::write(dir.join("archive.ts"), &big).unwrap(); // +360 untracked lines
                let rep = bloat_report(&dir.to_string_lossy()).expect("must flag untracked bloat despite deletions");
                assert!(rep.contains("archive.ts") && rep.contains("-5"));
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "archive.ts"]).status();
                let blocked_commit = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-1","cwd":&dir.to_string_lossy(),"tool_name":"Bash","tool_input":{"command":"git commit -m bloat"}}), "claude", "PreToolUse", &hive, None).unwrap();
                assert_eq!(blocked_commit["decision"], "block");
                assert!(blocked_commit["reason"].as_str().unwrap().contains("staged lines"));
            }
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
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":7,"status":"working","title":"Fix parser edge case"}])); }
                if m == "GET" && p.starts_with("/api/rules?") { rule_gets.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":1,"text":"Stay concise","scope":"","code":null}])); }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let ev = json!({"hook_event_name":"UserPromptSubmit","session_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
            let ctx = handle_with_seen(&ev, "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
            assert!(ctx.contains("R1 Stay concise") && ctx.contains("hand_off") && ctx.contains("#7"));
            assert!(handle_with_seen(&ev, "", "", &hive, Some(&seen)).is_none());
            assert_eq!((posts.load(Ordering::SeqCst), rule_gets.load(Ordering::SeqCst)), (0, 1));
            std::fs::remove_file(&seen).ok();
        }

        #[test]
        fn rules_injection_is_token_budgeted_skips_check_cmd_and_reinjects_after_compaction() {
            let seen = std::env::temp_dir().join(format!("hive-hook-budget-{}.json", std::process::id()));
            std::fs::remove_file(&seen).ok();
            let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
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
            // Repeated short prompts on non-consecutive turns still trigger (last_prompt dedup, not permanent set).
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"continue"}), "", "", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"next step"}), "", "", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"continue"}), "", "", &hive, Some(&seen)).is_some());
            // Gemini CLI BeforeAgent / BeforeTool path_glob / PreCompress / AfterAgent parity.
            let g1 = handle_with_seen(&json!({"hook_event_name":"BeforeAgent","session_id":"g-1","cwd":"/repo","prompt":"hello"}), "gemini", "UserPromptSubmit", &hive, Some(&seen)).unwrap();
            assert!(g1["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("add_task"));
            let gtool = handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert!(gtool["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R4 Only inside"));
            assert!(handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).is_none());
            std::fs::remove_file(&seen).ok();
        }

        #[test]
        fn compaction_recovery_and_memory_recall_preserve_tasks_prompts_constraints_and_telemetry() {
            let dir = std::env::temp_dir().join(format!("hive-compact-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
            let telem = std::cell::RefCell::new(Vec::<Value>::new());
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":55,"status":"working","title":"Ship auth fix"}])); }
                if m == "GET" && p.starts_with("/api/memory?") { return Ok(json!({"results":[{"tier":"profile","key":"stack","value":"Rust + SQLite"}]})); }
                if m == "GET" && p.starts_with("/api/rules?") {
                    return Ok(json!([
                        {"id":1,"text":"Answer first","scope":"","code":null},
                        {"id":2,"text":"Follow Rust style","scope":"","code":null,"when_json":"{\"path_glob\":\"**/*.rs\"}"}
                    ]));
                }
                Ok(json!({"messages":[],"tasks":[]}))
            };
            let t1 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":"Never use mocks. Fix auth in src/auth.rs","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let s1 = t1["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(s1.contains("R1 Answer first") && s1.contains("#55") && s1.contains("stack: Rust + SQLite") && s1.contains("Active Hive Tasks"));
            // Follow-up turn cuts ~1200-char boilerplate to crisp delta & deduplicates identical memory recall.
            let t2 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":"Always run cargo test for stack auth","invocationNum":1}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let s2 = t2["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(s2.contains("Hive: log new asks") && !s2.contains("Active Hive Tasks") && !s2.contains("stack: Rust + SQLite"));
            // Claude PreToolUse injects path-matched rules & deduplicates until PreCompact clears toolrule:*; Antigravity PreToolUse stays protojson-valid (no injectSteps).
            let tool_ev = json!({"hook_event_name":"PreToolUse","session_id":"conv-c","cwd":&dir_s,"tool_name":"Edit","tool_input":{"file_path":dir.join("src/auth.rs").to_string_lossy()}});
            assert!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R2 Follow Rust style"));
            assert!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&json!({"hook_event_name":"PreCompact","session_id":"conv-c","cwd":&dir_s}), "claude", "PreCompact", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R2 Follow Rust style"));
            // <CONTEXT_SUMMARY> (>2500 chars) immediately emits rules, open tasks, unfinished prompts, and anchored constraints.
            let summary = format!("<CONTEXT_SUMMARY>\n{}", "summary ".repeat(400));
            let rec = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":summary,"invocationNum":3}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let rs = rec["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(rs.contains("R1 Answer first") && rs.contains("#55 [working] Ship auth fix") && rs.contains("Fix auth in src/auth.rs") && rs.contains("Never use mocks") && rs.contains("Always run cargo test"), "unexpected recovery: {rs}");
            // Clearing all open tasks prunes unfinished prompts while preserving standing constraints.
            ledger::sync(&dir_s, "hive", "conv-c", "", &[], true);
            let (ps, cs) = ledger::session_state(&dir_s, "conv-c");
            assert!(ps.is_empty() && cs.len() == 2);
            for i in 0..10 {
                ledger::record_prompt(&dir_s, "conv-cap", &format!("Prompt {i} {} Always keep rule {i} {}", "x".repeat(220), "y".repeat(120)));
            }
            let (cp, cc) = ledger::session_state(&dir_s, "conv-cap");
            assert!(cp.len() == 6 && cp.iter().all(|p| p.chars().count() <= 200));
            assert!(cc.len() <= 8 && cc.iter().map(|c| c.chars().count() + 3).sum::<usize>() <= 800);
            let triggers: Vec<String> = telem.borrow().iter().filter_map(|v| v["trigger"].as_str().map(String::from)).collect();
            assert!(triggers.contains(&"after_compact".into()) && triggers.contains(&"before_edit".into()));
            assert!(telem.borrow().iter().all(|v| v["rule_ids"].is_array() && v["passed"] == true));
            std::fs::remove_dir_all(&dir).ok();
        }

        #[test]
        fn pretooluse_blocks_protected_files_and_destructive_shell_and_stop_runs_check_cmd() {
            let dir = std::env::temp_dir().join(format!("hive-guard-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let dir_s = dir.to_string_lossy().to_string();
            let telem = std::cell::RefCell::new(Vec::<Value>::new());
            let pass_flag = std::cell::Cell::new(false);
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
                if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
                if m == "GET" && p.starts_with("/api/rules?") {
                    return Ok(json!([{"id":88,"text":"Gate","scope":"","check_cmd": if pass_flag.get() { "true" } else { "false" }}]));
                }
                Ok(json!({}))
            };
            // Blocks editing SPECS.md & AGENTS.md (Antigravity uses "deny", Claude uses "block"), allows reading SPECS.md.
            for (cli, expected, payload) in [
                ("antigravity", "deny", json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"TargetFile":dir.join("SPECS.md").to_string_lossy()}}})),
                ("claude", "block", json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Write","tool_input":{"file_path":dir.join("AGENTS.md").to_string_lossy(),"content":"x"}})),
            ] {
                let b = handle_with_seen(&payload, cli, "PreToolUse", &hive, None).unwrap();
                assert_eq!(b["decision"], expected);
            }
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"AbsolutePath":dir.join("SPECS.md").to_string_lossy()}}}), "antigravity", "PreToolUse", &hive, None).is_none());
            // Blocks destructive shell commands, allows safe commands.
            let bad_sh = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"git push --force origin main"}}), "claude", "PreToolUse", &hive, None).unwrap();
            assert_eq!(bad_sh["decision"], "block");
            assert!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"cargo test -p hive"}}), "claude", "PreToolUse", &hive, None).is_none());
            // Stop check_cmd blocks when failing and succeeds when passing, reporting telemetry both times.
            let stop = json!({"hook_event_name":"Stop","session_id":"g2","cwd":&dir_s});
            let fail_out = handle_with_seen(&stop, "claude", "Stop", &hive, None).unwrap();
            assert_eq!(fail_out["decision"], "block");
            assert!(fail_out["reason"].as_str().unwrap().contains("R88"));
            pass_flag.set(true);
            assert!(handle_with_seen(&stop, "claude", "Stop", &hive, None).is_none());
            let oks: Vec<Option<bool>> = telem.borrow().iter().map(|v| v["passed"].as_bool()).collect();
            assert_eq!(oks, vec![Some(false), Some(true)]);
            assert_eq!(telem.borrow()[0]["rule_ids"], json!([88]));
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod addon {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const PARAKEET_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
    const PARAKEET_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";

    fn conf_root() -> Result<PathBuf, String> {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(".config/hive")).ok_or("No home directory.".into())
    }

    pub fn write_parakeet_runner(root: &Path, py: &Path) -> Result<PathBuf, String> {
        let model = root.join("addons/parakeet-voice").join(PARAKEET_DIR);
        let cmd = root.join("stt-cmd");
        let script = format!(
            "#!/bin/sh\nexec \"{}\" -u - \"{}\" \"$1\" <<'PY'\nimport array, json, sys, wave, sherpa_onnx\nd, arg = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else \"\")\nr = sherpa_onnx.OfflineRecognizer.from_transducer(encoder=f\"{{d}}/encoder.int8.onnx\", decoder=f\"{{d}}/decoder.int8.onnx\", joiner=f\"{{d}}/joiner.int8.onnx\", tokens=f\"{{d}}/tokens.txt\", num_threads=4, provider=\"cpu\", decoding_method=\"greedy_search\", model_type=\"nemo_transducer\")\ndef decode(wav):\n    with wave.open(wav, \"rb\") as w:\n        sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())\n    pcm = array.array(\"h\", raw)\n    s = r.create_stream()\n    s.accept_waveform(sr, [pcm[i] / 32768.0 for i in range(0, len(pcm), ch)])\n    r.decode_stream(s)\n    return s.result.text.strip()\nif arg == \"--serve\":\n    print(\"READY\", flush=True)\n    for line in sys.stdin:\n        wav = line.strip()\n        if not wav:\n            continue\n        try:\n            print(json.dumps({{\"text\": decode(wav)}}), flush=True)\n        except Exception as e:\n            print(json.dumps({{\"error\": str(e)}}), flush=True)\nelse:\n    print(decode(arg))\nPY\n",
            py.display(), model.display()
        );
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        std::fs::write(&cmd, script).map_err(|e| format!("write {}: {e}", cmd.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        Ok(cmd)
    }

    pub fn status_json(slug: &str) -> String {
        let Ok(root) = conf_root() else { return r#"{"installed":false}"#.into() };
        let cmd = root.join("stt-cmd");
        let model = root.join("addons/parakeet-voice").join(PARAKEET_DIR).join("encoder.int8.onnx");
        serde_json::json!({"slug": if slug.is_empty() { "parakeet-voice" } else { slug }, "installed": cmd.exists() && model.exists(), "model": PARAKEET_DIR, "size_mb": 640, "cmd": cmd.to_string_lossy()}).to_string()
    }

    pub fn install(slug: &str) -> Result<String, String> {
        if !slug.trim().eq_ignore_ascii_case("parakeet-voice") {
            return Err(format!("Unknown local add-on '{slug}'. Supported: parakeet-voice"));
        }
        let root = conf_root()?;
        let base = root.join("addons/parakeet-voice");
        let venv = base.join(".venv");
        let py = if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python3") };
        std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        if !py.exists() {
            let ok = Command::new("uv").args(["venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success())
                || Command::new("python3").args(["-m", "venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success());
            if !ok { return Err("Need python3 or uv installed to set up Parakeet local voice.".into()); }
        }
        let pip_ok = Command::new("uv").args(["pip", "install", "--python", &py.to_string_lossy(), "sherpa-onnx"]).status().is_ok_and(|s| s.success())
            || Command::new(&py).args(["-m", "pip", "install", "-q", "sherpa-onnx"]).status().is_ok_and(|s| s.success());
        if !pip_ok { return Err("Failed to install sherpa-onnx into ~/.config/hive/addons/parakeet-voice/.venv.".into()); }
        let model_dir = base.join(PARAKEET_DIR);
        if !model_dir.join("encoder.int8.onnx").exists() {
            let tar = base.join("parakeet.tar.bz2");
            let dl = Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tar.to_string_lossy(), PARAKEET_URL]).status().map_err(|e| format!("curl: {e}"))?;
            if !dl.success() { return Err("Failed downloading NVIDIA Parakeet TDT 0.6B v3 INT8 (~465 MB).".into()); }
            let ex = Command::new("tar").args(["-xjf", &tar.to_string_lossy(), "-C", &base.to_string_lossy()]).status().map_err(|e| format!("tar: {e}"))?;
            let _ = std::fs::remove_file(&tar);
            if !ex.success() || !model_dir.join("encoder.int8.onnx").exists() { return Err("Failed extracting Parakeet model archive.".into()); }
        }
        let cmd = write_parakeet_runner(&root, &py)?;
        Ok(format!("Installed NVIDIA Parakeet TDT 0.6B v3 INT8 (~640 MB) at {}. Press fn and click mic to dictate locally.", cmd.display()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn writes_executable_parakeet_v3_int8_runner() {
            let dir = std::env::temp_dir().join(format!("hive-addon-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            let cmd = write_parakeet_runner(&dir, Path::new("/tmp/venv/bin/python3")).unwrap();
            let body = std::fs::read_to_string(&cmd).unwrap();
            assert!(body.contains("sherpa_onnx.OfflineRecognizer.from_transducer") && body.contains("nemo_transducer") && body.contains("encoder.int8.onnx") && body.contains("--serve") && body.contains("READY"));
            assert!(install("unknown").is_err());
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod mcp {
    use super::{canonical_folder, infer_project, ledger, urlencode, DONE_INVARIANT};
    use hive_protocol::{mcp::{CallResult, Resource}, n, s, tool, tool_with_meta};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    const MCP_TASKS_URI: &str = "ui://hive/tasks.html";
    const MCP_TASKS_HTML: &str = include_str!("../../product-design/web/mcp-tasks.html");

    const INSTRUCTIONS: &str = "Use Hive MCP tools: device(action='list'|'call') to directly inspect/control the owner's live Safari/Chrome browser, Mac desktop/Calendar, iPhone, and Windows devices (returns screenshots inline) instead of asking the owner to check manually; add_task (single {title,quote} or batch tasks:[{title,quote},...] for multi-task prompts) and end_task as the single unified Task tracker for this session; hand_off to delegate to another agent (pass provider='codex'|'claude'|'antigravity' + optional model/effort/folder to spawn GPT/Claude/Antigravity directly and visibly in Hive; when the owner is closing their laptop or wants work moved to their always-on Hive Server, pass remote=true, sync_workspace=true, folder=..., and optional delay_minutes — NEVER hunt for SSH keys, manually clone, or SCP files); add_rule/get_rules for scoped rules; objects for structured JSON collections & core feedback; memory for facts/contacts/playbooks (never secrets); sessions for A2A coordination (when waiting on another agent across projects, run `hive wait --task <your_task_id>` in the background so incoming `sessions(action='message')` wakes you automatically with zero human typing 'continue'); task_status to inspect tasks; reinstall to test/build/restart Hive Server.";

    pub type Hive<'a> = &'a dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String>;

    pub fn call(method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<Value, String> {
        let c = crate::p2p::load().ok_or("This computer hasn't joined a Hive yet: open the Hive app.")?;
        match hive_protocol::call(&c, method, path, body, secs).map_err(|e| format!("Couldn't reach Hive: {e}"))? {
            (200, v) => Ok(v),
            (_, v) => Err(v["error"].as_str().unwrap_or("Hive refused").to_string()),
        }
    }

    pub fn rules(rows: &Value) -> String {
        hive_protocol::rules::format_rules_organized(rows.as_array().map(Vec::as_slice).unwrap_or(&[]))
    }

    fn tools() -> Vec<Value> {
        let tasks_ui = json!({
            "ui": { "resourceUri": MCP_TASKS_URI },
            "com.google.antigravity/ui": {
                "entrypoints": [{ "type": "aux_pane", "title": "Hive Tasks" }]
            }
        });
        let app_only = json!({ "ui": { "visibility": ["app"] } });
        vec![
            tool("device", "Control the owner's live connected devices directly from this session — Safari/Chrome browser (browser_tabs, browser_open, browser_read, browser_screenshot, browser_click, browser_type, browser_js, browser_devices), Mac desktop & Apple Calendar/Reminders (mac_ui, mac_screenshot, mac_input, mac_apple, mac_take_over), iPhone (phone_*), Windows (windows_*), and blind vault type_password. Call action='list' first to see online devices & exact tool schemas, then action='call' with tool and args. Screenshots are returned inline as images.", json!({"action":s("list|call"),"tool":s("Device tool name when action='call', e.g. browser_tabs, browser_screenshot, mac_ui, mac_apple, phone_screen"),"args":{"type":"object","description":"Tool arguments object when action='call'"}}), &["action"]),
            tool("add_task", "Save one or more context-aware Tasks for this session (pass {title, quote} for one task, or tasks: [{title, quote}, ...] for multi-task prompts; ALWAYS pass session and folder from your Hive hook context so parallel conversations stay isolated; pass optional replaces=<task_id> to supersede an outdated task, and optional depends_on=[task_id, ...] so Hive auto-triggers this task into your context/inbox the moment all prerequisites complete).", json!({"title":s("Task title (for single task)"),"quote":s("Owner's words (for single task)"),"replaces":n("Optional task id superseded by this new task"),"depends_on":{"type":"array","description":"Optional prerequisite task IDs that must finish before this task auto-triggers","items":{"type":"integer"}},"tasks":{"type":"array","description":"Batch list of {title, quote} objects when a prompt contains multiple tasks","items":{"type":"object","properties":{"title":s("Task title"),"quote":s("Owner's words"),"replaces":n("Optional task id superseded by this task"),"depends_on":{"type":"array","items":{"type":"integer"}}},"required":["title"]}},"request":n("Request id"),"folder":s("Workspace folder path (always pass from hook context)"),"project":s("Optional project slug"),"session":s("Conversation/session id (always pass from hook context to keep parallel sessions separate)")}), &[]),
            tool("hand_off", "Hand work to another AI agent (set provider='codex'|'claude'|'antigravity' with optional model/effort/folder to spawn a live GPT/Claude/Antigravity agent visible on Hive's Board, locally in your repo or on Hive Server; set remote=true to move local coding work to your always-on Hive Server — automatically syncs branch, uncommitted diff, and untracked files over Iroh P2P when sync_workspace is not false, and optional delay_minutes schedules the start on the always-on server so it survives laptop sleep — never hunt for SSH/SCP) or omit provider to route through Hive's orchestrator.", json!({"request":s("What to do"),"title":s("Optional concise title for Hive's Board"),"provider":s("Optional target agent: codex (or gpt) | claude | antigravity"),"model":s("Optional exact model, e.g. gpt-6.3-astra, claude-fable-5-2, claude-opus-5-5-high, gemini-4-neon"),"effort":s("Optional reasoning effort: low|medium|high|xhigh"),"folder":s("Optional local workspace folder for direct local execution or remote sync"),"project":s("Optional project slug"),"remote":{"type":"boolean","description":"Run on your always-on Hive Server instead of this local laptop (auto-syncs local workspace over Iroh P2P when folder is set)"},"sync_workspace":{"type":"boolean","description":"When remote=true and folder is set, sync branch + uncommitted edits to Hive Server first (default true)"},"delay_minutes":n("Optional delay in minutes before starting on the always-on Hive Server (e.g. wait for quota reset while laptop sleeps)"),"task":n("Existing task id"),"goal":s("Goal"),"decisions":s("Decisions"),"done":s("Done"),"open":s("Open"),"context":s("Context (never raw transcripts)")}), &["request"]),
            tool("sessions", "Agent-to-agent bus: list live Hive sessions or send a message (wakes Hive workers, resumes idle Claude/Codex CLI sessions, and immediately wakes any agent running `hive wait --task <id>` in the background).", json!({"action":s("list|message"),"task":n("Session/task id"),"text":s("Message")}), &["action"]),
            tool("end_task", &format!("Finish a Hive task (done+outcome or not done+why+need). {DONE_INVARIANT}"), json!({"task":n("Task id"),"done":{"type":"boolean"},"outcome":s("Concrete verified deliverable that already happened (rendered, built, tested, or live)"),"why":s("Why stopped"),"need":s("Owner action needed"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["task", "done"]),
            tool_with_meta("task_status", "Inspect a task, request reply, or this session's active tasks (renders live Hive Tasks side panel).", json!({"task":n("Task id"),"request":n("Request id"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[], Some(tasks_ui)),
            tool_with_meta("tasks_panel_action", "Side-panel UI actions (list, done, add) for this agent's Hive Tasks.", json!({"action":s("list|done|add"),"task":n("Task id"),"title":s("Task title"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["action"], Some(app_only)),
            tool("add_rule", "Save a deterministic personal/project standing rule (scope: project:/folder:/node:/site:/app: or \"\" ONLY for personal global preferences; NEVER save universal Hive agent behaviors or Hive bugs as personal rules — fix Hive core or log objects(action='feedback') instead; optional `when` trigger JSON {event,path_glob,keywords} and executable `check_cmd` verified by Stop hooks).", json!({"scope":s("Scope"),"rule":s("Rule"),"quote":s("Quote"),"replaces":n("Rule id"),"check_cmd":s("Optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON {event, path_glob, keywords}"}}), &["scope", "rule", "quote"]),
            tool("get_rules", "Get applicable owner rules for a folder or project.", json!({"folder":s("Folder"),"project":s("Project")}), &[]),
            tool("memory", "Proactively save & search durable, concise facts about the owner (`save_profile`: orgs, roles, handles, devices, stable preferences — never secrets or one-off task logs), people (`save_contact`), and verified site workflows (`save_playbook`). Search here first before asking the owner.", json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"),"tier":s("profile|contact|playbook"),"query":s("Query"),"key":s("Key"),"value":s("Value"),"id":n("Id"),"name":s("Name"),"relation":s("Relation"),"email":s("Email"),"phone":s("Phone"),"org":s("Org"),"notes":s("Notes"),"host":s("Host"),"title":s("Title"),"steps":s("Steps"),"selectors":s("Selectors"),"ok":{"type":"boolean"}}), &["action"]),
            tool("objects", "Generalized structured JSON collections in Hive Data (custom durable kinds with FTS5 search, scoping, optional HTML views — never task/instruction ledgers, which belong in Tasks) and privacy-scrubbed core feedback (action='feedback').", json!({"action":s("list|search|put|update|delete|feedback"),"id":n("Id"),"kind":s("Kind slug"),"scope":s("Scope"),"status":s("Status"),"title":s("Title"),"query":s("Query"),"data":{"type":"object"},"when":{"type":"object"},"check_cmd":s("Command"),"view_html":s("HTML view"),"category":s("bug|ux|gap|perf|harness"),"component":s("Component"),"detail":s("Details")}), &["action"]),
            tool("reinstall", "Test, build, and restart Hive Server from any node.", json!({"pull":{"type":"boolean","description":"Pull origin/main before building when clean on main (default true)."}}), &[]),
        ]
    }

    pub struct Session { pub name: String, pub folder: String, pub pinned: bool }
    impl Session {
        fn claude(id: Option<String>, folder: &str) -> Option<Session> {
            let id = id?;
            (!id.trim().is_empty()).then(|| Session { name: format!("claude:{}", id.trim()), folder: folder.into(), pinned: true })
        }
        fn new(client: &str, folder: String) -> Session {
            let c: String = client.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            Session { name: format!("{}:{}-{at}", if c.is_empty() { "agent" } else { &c }, std::process::id()), folder, pinned: false }
        }
    }

    fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<(String, Vec<String>, Option<Value>), String> {
        let ok = |s: String| Ok((s, vec![], None));
        let ok_panel = |s: String, panel: Value| Ok((s, vec![], Some(panel)));
        let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
        let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
        let scope = || {
            let f = { let c = canonical_folder(&text("folder")); if !c.is_empty() { c } else { canonical_folder(&me.folder) } };
            let p = { let p = text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
            (f, p)
        };
        let resolve_ctx = || -> (String, String, String, String) {
            let explicit_f = canonical_folder(&text("folder"));
            let me_f = canonical_folder(&me.folder);
            let mut f = if !explicit_f.is_empty() { explicit_f } else { me_f };
            let raw = text("session");
            let (bare, agent) = if !raw.trim().is_empty() {
                let s = raw.trim().to_string();
                let h = super::harness_kind(&me.name);
                let ag = if s.contains(':') || h.is_empty() { s.clone() } else { format!("{h}:{s}") };
                let b = s.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(s);
                (b, ag)
            } else if !me.pinned {
                if let Some((b, ag, lf)) = super::sessions_file().and_then(|p| super::lookup_session_at(&p, &me.name, &f)) {
                    if !lf.is_empty() && canonical_folder(&text("folder")).is_empty() { f = lf; }
                    (b, ag)
                } else {
                    let b = me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| me.name.clone());
                    (b, me.name.clone())
                }
            } else {
                let b = me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| me.name.clone());
                (b, me.name.clone())
            };
            let p = { let p = text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
            (f, p, bare, agent)
        };
        let sync_ledger = |folder: &str, project: &str, sess_id: &str, prune: bool| {
            if folder.is_empty() || sess_id.is_empty() { return; }
            let tasks_res = hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(sess_id)), None);
            let tasks_ok = tasks_res.is_ok();
            let tasks = tasks_res.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
            let rs = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None).map(|r| rules(&r)).unwrap_or_default();
            ledger::sync(folder, project, sess_id, &rs, &tasks, prune && tasks_ok);
        };
        let panel_state = |folder: &str, project: &str, sess_id: &str| -> Value {
            let rows = if !sess_id.is_empty() {
                hive("GET", &format!("/api/tasks?session={}", urlencode(sess_id)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
            } else { Vec::new() };
            json!({"session": sess_id, "project": project, "folder": folder, "tasks": rows})
        };
        match name {
            "device" => match text("action").trim() {
                "" | "list" => ok(serde_json::to_string(&hive("GET", "/api/device/tools", None)?).unwrap_or_default()),
                "call" => {
                    let tname = text("tool");
                    if tname.trim().is_empty() { return Err("Give tool name (call device(action=\"list\") to see available tools).".into()); }
                    let (_, _, _, agent_name) = resolve_ctx();
                    let args = if a["args"].is_object() { a["args"].clone() } else { json!({}) };
                    let r = hive("POST", "/api/device/call", Some(&json!({"tool": tname.trim(), "args": args, "session": agent_name})))?;
                    let imgs: Vec<String> = r["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                    Ok((r["text"].as_str().unwrap_or("OK").into(), imgs, None))
                }
                other => Err(format!("Unknown device action '{other}' (use list|call).")),
            },
            "sessions" => match text("action").trim() {
                "" | "list" => ok(serde_json::to_string(&hive("GET", "/api/sessions", None)?).unwrap_or_default()),
                "message" => {
                    let tid = id("task")?;
                    hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text":format!("[from {}]: {}", me.name, text("text"))})))?;
                    ok(format!("Delivered message to session #{tid}."))
                }
                other => Err(format!("Unknown sessions action '{other}' (use list|message).")),
            },
            "add_task" => {
                let (folder, project, sess_id, agent_name) = resolve_ctx();
                if let Some(items) = a["tasks"].as_array().filter(|v| !v.is_empty()) {
                    let summary = items.iter().filter_map(|x| x["quote"].as_str().or(x["title"].as_str())).take(4).collect::<Vec<_>>().join("; ");
                    let req = match a["request"].as_i64() {
                        Some(r) => r,
                        None => hive("POST", "/api/requests", Some(&json!({"text":summary,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
                    };
                    let res = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","nodes":[crate::os::KIND],"tasks":items})))?;
                    sync_ledger(&folder, &project, &sess_id, false);
                    let list: Vec<String> = res["tasks"].as_array().into_iter().flatten().map(|t| format!("#{} {}", t["id"], t["title"].as_str().unwrap_or(""))).collect();
                    let label = if !list.is_empty() { list.join(", ") } else { format!("#{}", res["id"]) };
                    return ok(format!("Saved {} task(s) in Hive for this session: {label}. Call end_task immediately as soon as each deliverable is completed, rendered/delivered, and verified (never wait for session end).", items.len()));
                }
                let title = text("title");
                if title.trim().is_empty() { return Err("Give title (or tasks: [{title, quote}, ...]).".into()); }
                let quote = { let q = text("quote"); if q.trim().is_empty() { title.clone() } else { q } };
                let req = match a["request"].as_i64() {
                    Some(r) => r,
                    None => hive("POST", "/api/requests", Some(&json!({"text":quote,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
                };
                let mut body = json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":title,"quote":quote,"nodes":[crate::os::KIND]});
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
                if !a["depends_on"].is_null() { body["depends_on"] = a["depends_on"].clone(); }
                let t = hive("POST", "/api/tasks", Some(&body))?;
                sync_ledger(&folder, &project, &sess_id, false);
                ok(format!("Task #{} is saved in Hive, and it's yours. Call end_task immediately once its deliverable is completed, rendered/delivered, and verified.", t["id"]))
            }
            "hand_off" => {
                let (folder, project, _, _) = resolve_ctx();
                let ctx = text("context");
                let words = if ctx.trim().is_empty() { text("request") } else { format!("{}\n\nContext: {ctx}", text("request")) };
                if words.trim().is_empty() { return Err("Say what Hive should do.".into()); }
                let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"].iter().filter(|k| !text(k).trim().is_empty()).map(|k| ((*k).into(), json!(text(k)))).collect();
                let prov = normalize_provider(&text("provider"));
                if !prov.is_empty() && a.get("task").is_none() {
                    let (model, effort) = (text("model"), text("effort"));
                    let title = {
                        let t = text("title");
                        if !t.trim().is_empty() { t.trim().into() } else { hive_protocol::short(text("request").lines().next().unwrap_or(&words).trim(), 72) }
                    };
                    let mut full_prompt = words.clone();
                    for k in ["goal", "decisions", "done", "open"] {
                        let v = text(k);
                        if !v.trim().is_empty() { full_prompt.push_str(&format!("\n{}: {}", k, v.trim())); }
                    }
                    let remote = a["remote"].as_bool().unwrap_or(false);
                    let local_dir = !remote && !folder.is_empty() && std::path::Path::new(&folder).is_dir();
                    if local_dir {
                        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                        let agent = format!("{prov}:handoff-{}-{ts}", std::process::id());
                        let req = hive("POST", "/api/requests", Some(&json!({"text":full_prompt,"node":crate::os::KIND,"agent":agent,"context":{"folder":folder,"project":project,"provider":prov,"model":model,"effort":effort,"handoff_from":me.name}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
                        let tid = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent,"project":project,"mode":"direct","provider":prov,"title":title,"quote":text("request"),"nodes":[crate::os::KIND]})))?["id"].as_i64().ok_or("Hive didn't save the task")?;
                        let spec = format!("{prov}{}{}", if model.is_empty() { String::new() } else { format!(" ({model}") }, if model.is_empty() { String::new() } else if effort.is_empty() { ")".into() } else { format!(", {effort})") });
                        let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"progress","progress":format!("Running local {spec} in {folder}…"),"text":format!("Handed off from {} to local {spec} in `{folder}`.", me.name)})));
                        #[cfg(not(test))]
                        spawn_local_agent(tid, prov.to_string(), model, effort, folder.clone(), full_prompt);
                        return ok(format!("Spawned local {spec} agent as Hive task #{tid} in `{folder}` — visible live on Hive's Board. Check progress/result with task_status(task={tid})."));
                    }
                    let mut target_folder = folder.clone();
                    let mut sync_note = String::new();
                    if remote && a["sync_workspace"].as_bool().unwrap_or(true) && !folder.is_empty() && !project.is_empty() && std::path::Path::new(&folder).is_dir() {
                        if let Ok(snap) = hive_protocol::sync::pack(std::path::Path::new(&folder)) {
                            let sr = hive("POST", &format!("/api/projects/{}/sync", urlencode(&project)), Some(&snap))?;
                            if let Some(sp) = sr["path"].as_str().filter(|s| !s.is_empty()) {
                                target_folder = sp.to_string();
                                sync_note = format!(" (workspace synced to `{sp}` over Iroh P2P)");
                            }
                        }
                    }
                    let delay_mins = a["delay_minutes"].as_i64().unwrap_or(0).max(0);
                    let mut s_body = json!({"prompt":full_prompt,"title":title,"folder":target_folder,"project":project,"provider":prov,"model":model,"effort":effort,"node":crate::os::KIND});
                    if delay_mins > 0 { s_body["delay_minutes"] = json!(delay_mins); }
                    let s_res = hive("POST", "/api/sessions", Some(&s_body))?;
                    let tid = s_res["id"].as_i64().unwrap_or(0);
                    let delay_note = if delay_mins > 0 { format!(", scheduled to start in {delay_mins}m on the always-on server") } else { String::new() };
                    return ok(format!("Spawned Hive direct {prov} agent as task #{tid}{sync_note}{delay_note} — visible live on Hive's Board. Follow it with task_status(task={tid}) or message via sessions(action=\"message\", task={tid})."));
                }
                let target = match a.get("task") {
                    Some(v) => format!("Message Hive task #{}: ", v.as_i64().filter(|n| *n > 0).ok_or("give task as a positive number")?),
                    None => String::new(),
                };
                let r = hive("POST", "/api/requests?wait=1", Some(&json!({"text":format!("External agent {} sends on the owner's behalf: {target}{words}", me.name),"node":crate::os::KIND,"context":{"folder":folder,"external_agent":me.name,"target_task":a["task"],"handoff":handoff}})))?;
                let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
                let mut out = format!("Hive has it as request #{}. Its orchestrator says: {}", r["id"], r["reply"].as_str().unwrap_or("(still planning)"));
                if !tasks.is_empty() { out += &format!("\nTasks:\n{}", tasks.join("\n")); }
                ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
            }
            "end_task" => {
                let done = a["done"] == true;
                let outcome = text("outcome");
                if done && outcome.trim().is_empty() {
                    return Err("Cannot mark done without a concrete `outcome` describing what has ALREADY been delivered, rendered, or verified.".into());
                }
                hive("POST", &format!("/api/tasks/{}/end", id("task")?), Some(&json!({"done":done,"outcome":outcome,"why":text("why"),"need":text("need")})))?;
                let (folder, project, sess_id, _) = resolve_ctx();
                sync_ledger(&folder, &project, &sess_id, true);
                ok("Recorded in Hive.".into())
            }
            "task_status" => {
                let (folder, project, sess_id, _) = resolve_ctx();
                let panel = panel_state(&folder, &project, &sess_id);
                let line = |t: &Value| format!("#{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
                let Some(task) = a["task"].as_i64() else {
                    if let Some(req) = a["request"].as_i64() { return ok_panel(hive("GET", &format!("/api/requests/{req}"), None)?.to_string(), panel); }
                    let sess_lines: Vec<String> = panel["tasks"].as_array().into_iter().flatten().map(line).collect();
                    if !sess_lines.is_empty() { return ok_panel(sess_lines.join("\n"), panel); }
                    let open: Vec<String> = hive("GET", "/api/state", None)?["tasks"].as_array().into_iter().flatten().map(line).collect();
                    return ok_panel(if open.is_empty() { "This agent has no open tasks.".into() } else { open.join("\n") }, panel);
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
                ok_panel(out, panel)
            }
            "tasks_panel_action" => {
                let (folder, project, sess_id, agent_name) = resolve_ctx();
                match text("action").trim() {
                    "list" | "" => ok_panel("Refreshed session tasks.".into(), panel_state(&folder, &project, &sess_id)),
                    "done" => {
                        hive("POST", &format!("/api/tasks/{}/end", id("task")?), Some(&json!({"done":true,"outcome":"Completed from side panel"})))?;
                        sync_ledger(&folder, &project, &sess_id, true);
                        ok_panel("Marked done.".into(), panel_state(&folder, &project, &sess_id))
                    }
                    "add" => {
                        let title = text("title");
                        if title.trim().is_empty() { return Err("Give a task title.".into()); }
                        let req = hive("POST", "/api/requests", Some(&json!({"text":title,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
                        let _ = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":title,"quote":title,"nodes":[crate::os::KIND]})))?;
                        sync_ledger(&folder, &project, &sess_id, false);
                        ok_panel("Added task.".into(), panel_state(&folder, &project, &sess_id))
                    }
                    other => Err(format!("Unknown panel action '{other}' (use list|done|add).")),
                }
            }
            "add_rule" => {
                let mut body = json!({"scope":text("scope"),"text":text("rule"),"quote":text("quote")});
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
                let chk = text("check_cmd");
                if !chk.trim().is_empty() { body["check_cmd"] = json!(chk.trim()); }
                if a["when"].is_object() { body["when"] = a["when"].clone(); }
                ok(format!("Rule R{} is saved; every agent follows it now.", hive("POST", "/api/rules", Some(&body))?["id"]))
            }
            "get_rules" => {
                let (folder, project) = scope();
                let r = rules(&hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None)?);
                ok(if r.is_empty() { "The owner has no rules for here.".into() } else { format!("The owner's rules here (follow every one):\n{r}") })
            }
            "memory" => ok(serde_json::to_string(&hive("POST", "/api/memory", Some(a))?).unwrap_or_default()),
            "objects" => match text("action").trim() {
                "" | "list" | "search" => ok(serde_json::to_string(&hive("GET", &format!("/api/objects?kind={}&scope={}&status={}&q={}", urlencode(&text("kind")), urlencode(&text("scope")), urlencode(&text("status")), urlencode(&text("query"))), None)?).unwrap_or_default()),
                "put" => ok(serde_json::to_string(&hive("POST", "/api/objects", Some(a))?).unwrap_or_default()),
                "update" => ok(serde_json::to_string(&hive("PATCH", &format!("/api/objects/{}", id("id")?), Some(a))?).unwrap_or_default()),
                "delete" => { hive("DELETE", &format!("/api/objects/{}", id("id")?), None)?; ok("Deleted object.".into()) }
                "feedback" => ok(format!("Logged feedback #{}.", hive("POST", "/api/feedback", Some(&json!({"category":text("category"),"summary":text("title"),"detail":text("detail"),"component":text("component")})))?["id"])),
                other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
            },
            "reinstall" => {
                let r = hive("POST", "/api/reinstall", Some(&json!({"pull": a["pull"].as_bool().unwrap_or(true)})))?;
                ok(r["text"].as_str().or(r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
            }
            _ => Err(format!("Hive has no tool {name}")),
        }
    }

    fn normalize_provider(raw: &str) -> &'static str {
        match raw.trim().to_ascii_lowercase().as_str() {
            "codex" | "gpt" | "openai" => "codex",
            "claude" | "anthropic" | "claude-code" => "claude",
            "antigravity" | "agy" | "gemini" => "antigravity",
            _ => "",
        }
    }

    fn claude_settings_json() -> String {
        let dead_local = || -> bool {
            let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) else { return false };
            let p = std::path::PathBuf::from(home).join(".claude/settings.json");
            let Ok(txt) = std::fs::read_to_string(p) else { return false };
            let Ok(v) = serde_json::from_str::<Value>(&txt) else { return false };
            let Some(url) = v["env"]["ANTHROPIC_BASE_URL"].as_str() else { return false };
            let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or("");
            let host_port = rest.split('/').next().unwrap_or("");
            if !(host_port.starts_with("127.0.0.1:") || host_port.starts_with("localhost:")) { return false; }
            let addr = host_port.replacen("localhost:", "127.0.0.1:", 1);
            addr.parse().ok().is_some_and(|sa| std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(150)).is_err())
        };
        if dead_local() {
            r#"{"disableAllHooks":true,"env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com"}}"#.into()
        } else {
            r#"{"disableAllHooks":true}"#.into()
        }
    }

    pub(crate) fn build_local_agent_cmd(provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) -> (String, Vec<String>) {
        match provider {
            "codex" => {
                let mut args = vec!["exec".into(), "-c".into(), "features.hooks=false".into(), "--skip-git-repo-check".into(), "--dangerously-bypass-approvals-and-sandbox".into(), "-C".into(), folder.into()];
                if !model.trim().is_empty() { args.extend(["-m".into(), model.trim().into()]); }
                if !effort.trim().is_empty() { args.extend(["-c".into(), format!("model_reasoning_effort=\"{}\"", effort.trim())]); }
                args.extend(["--".into(), prompt.into()]);
                ("codex".into(), args)
            }
            "claude" => {
                let mut args = vec!["-p".into(), "--dangerously-skip-permissions".into(), "--settings".into(), claude_settings_json()];
                if !model.trim().is_empty() { args.extend(["--model".into(), model.trim().into()]); }
                if !effort.trim().is_empty() { args.extend(["--effort".into(), effort.trim().into()]); }
                args.push(prompt.into());
                ("claude".into(), args)
            }
            _ => {
                let mut args = vec!["--dangerously-skip-permissions".into(), "--disable-slash-commands".into()];
                if !model.trim().is_empty() { args.extend(["--model".into(), model.trim().into()]); }
                if !effort.trim().is_empty() { args.extend(["--effort".into(), effort.trim().into()]); }
                args.extend(["-p".into(), prompt.into()]);
                ("agy".into(), args)
            }
        }
    }

    #[cfg(not(test))]
    fn maybe_update_local_cli(provider: &str) {
        let pkg = match provider {
            "claude" => "@anthropic-ai/claude-code@latest",
            "codex" => "@openai/codex@latest",
            _ => return,
        };
        let stamp = hive_protocol::conf_path(&format!("cli-update-{provider}")).with_extension("stamp");
        let recent = stamp.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < std::time::Duration::from_secs(12 * 3600));
        if recent { return; }
        let _ = std::fs::write(&stamp, "1");
        let _ = std::process::Command::new("npm").args(["install", "-g", pkg]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }

    #[cfg(not(test))]
    fn spawn_local_agent(tid: i64, provider: String, model: String, effort: String, folder: String, prompt: String) {
        maybe_update_local_cli(&provider);
        let spec = std::env::temp_dir().join(format!("hive-handoff-{tid}-{}.json", std::process::id()));
        let payload = json!({"tid":tid,"provider":provider,"model":model,"effort":effort,"folder":folder,"prompt":prompt});
        if std::fs::write(&spec, payload.to_string()).is_ok() {
            if let Ok(exe) = std::env::current_exe() {
                if std::process::Command::new(exe)
                    .args(["handoff-worker", &spec.to_string_lossy()])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
            let _ = std::fs::remove_file(&spec);
        }
        std::thread::spawn(move || execute_local_agent(tid, &provider, &model, &effort, &folder, &prompt));
    }

    pub fn run_handoff_worker(spec_path: &str) {
        let Ok(raw) = std::fs::read_to_string(spec_path) else { return };
        let _ = std::fs::remove_file(spec_path);
        let Ok(v) = serde_json::from_str::<Value>(&raw) else { return };
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        execute_local_agent(v["tid"].as_i64().unwrap_or(0), &s("provider"), &s("model"), &s("effort"), &s("folder"), &s("prompt"));
    }

    fn execute_local_agent(tid: i64, provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) {
        let (bin, args) = build_local_agent_cmd(provider, model, effort, folder, prompt);
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hb_done = done.clone();
        let hb_label = if model.trim().is_empty() { provider.to_string() } else { format!("{provider} ({})", model.trim()) };
        std::thread::spawn(move || {
            let mut mins = 0u64;
            while !hb_done.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(60));
                if hb_done.load(std::sync::atomic::Ordering::Relaxed) { break; }
                mins += 1;
                let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"progress":format!("Working in local {hb_label} ({mins}m)…")})), 10);
            }
        });
        let mut cmd = std::process::Command::new(&bin);
        cmd.args(&args).current_dir(folder).stdin(std::process::Stdio::null());
        let res = cmd.output();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        match res {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let tail = |s: &str, n: usize| { let cs: Vec<char> = s.chars().collect(); cs[cs.len().saturating_sub(n)..].iter().collect::<String>() };
                if !stdout.is_empty() {
                    let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"agent","text":tail(&stdout, 4000)})), 15);
                }
                if out.status.success() {
                    let summary = if !stdout.is_empty() { tail(&stdout, 600) } else { format!("Local {provider} run finished.") };
                    let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":true,"outcome":summary})), 15);
                } else {
                    let err = if !stderr.is_empty() { tail(&stderr, 600) } else { tail(&stdout, 600) };
                    let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("{bin} exited {}: {err}", out.status),"need":"Inspect error or retry."})), 15);
                }
            }
            Err(e) => {
                let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("Could not run local `{bin}`: {e}"),"need":format!("Install `{bin}` or hand off with remote=true.")})), 15);
            }
        }
    }

    pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
        if me.is_none() {
            let client = m["params"]["clientInfo"]["name"].as_str().or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
            if client.is_some() || m["method"] == "tools/call" { *me = Some(Session::new(client.unwrap_or(""), folder.into())); }
        }
        let resources = [Resource {
            uri: MCP_TASKS_URI,
            name: "Hive Tasks",
            mime: "text/html;profile=mcp-app",
            text: MCP_TASKS_HTML,
            meta: json!({"ui":{"prefersBorder":false}}),
        }];
        hive_protocol::mcp::answer_with_apps(m, INSTRUCTIONS, tools, &resources, |name, a| match run(name, a, me.as_ref().expect("named"), hive) {
            Ok((text, images, structured)) => CallResult { ok: true, text, images, structured },
            Err(text) => CallResult { ok: false, text, images: vec![], structured: None },
        })
    }

    pub fn serve() {
        let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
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
                    "/api/tasks" => if b.is_some_and(|v| v["tasks"].is_array()) { json!({"id":12,"ids":[12,13],"tasks":[{"id":12,"title":"A"},{"id":13,"title":"B"}]}) } else { json!({"id":12}) },
                    "/api/tasks/12" => json!({"task":{"id":12,"status":"needs","title":"Fix","why":"no key","need":"add"},"log":[{"who":"owner","text":"old"}]}),
                    p if p.starts_with("/api/tasks?") => json!([{"id":12,"status":"working","title":"Fix"}]),
                    "/api/sessions" => json!([{"id":12,"title":"Fix","mode":"direct"}]),
                    "/api/tasks/12/message" => json!({"ok":true}),
                    "/api/tasks/12/progress" => json!({"ok":true}),
                    "/api/rules" => json!({"id":9}),
                    p if p.starts_with("/api/rules?") => json!([{"id":3,"text":"Use tabs","code":null},{"id":4,"text":"x","code":"js"}]),
                    "/api/tasks/12/end" => json!({"ok":true}),
                    "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"UW Madison"}]}),
                    "/api/objects" => json!({"id":19,"kind":"flight_watch","title":"MSN-SFO"}),
                    p if p.starts_with("/api/objects?") => json!({"objects":[{"id":19,"kind":"flight_watch","title":"MSN-SFO"}]}),
                    "/api/feedback" => json!({"id":21}),
                    "/api/device/tools" => json!({"devices":[{"id":"b1","kind":"browser","name":"Safari on Mac","online":true}],"tools":[{"name":"browser_screenshot"}]}),
                    "/api/device/call" => json!({"ok":true,"text":"Captured Safari tab.","images":["data:image/png;base64,iVBORw0KGgo="]}),
                    "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
                    _ => return Err("Hive refused".into()),
                })
            };
            let mut me = None;
            let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
            let init = send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}}));
            assert!(init.to_string().contains("add_task") && init["result"]["capabilities"]["resources"].is_object());
            let tlist = send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().clone();
            assert_eq!(tlist.len(), 12);
            // Only task_status exposes the aux_pane entrypoint so add_task/end_task never hijack the user's side-pane tab.
            let status_meta = &tlist.iter().find(|t| t["name"] == "task_status").unwrap()["_meta"];
            assert_eq!(status_meta["ui"]["resourceUri"], MCP_TASKS_URI);
            assert_eq!(status_meta["com.google.antigravity/ui"]["entrypoints"][0]["type"], "aux_pane");
            assert!(tlist.iter().find(|t| t["name"] == "add_task").unwrap().get("_meta").is_none());
            assert!(tlist.iter().find(|t| t["name"] == "end_task").unwrap().get("_meta").is_none());
            assert_eq!(tlist.iter().find(|t| t["name"] == "tasks_panel_action").unwrap()["_meta"]["ui"]["visibility"][0], "app");
            let rlist = send(json!({"id":20,"method":"resources/list"}));
            assert_eq!(rlist["result"]["resources"][0]["uri"], MCP_TASKS_URI);
            let rread = send(json!({"id":21,"method":"resources/read","params":{"uri":MCP_TASKS_URI}}));
            assert_eq!(rread["result"]["contents"][0]["mimeType"], "text/html;profile=mcp-app");
            assert!(rread["result"]["contents"][0]["text"].as_str().unwrap().contains("ui/initialize"));
            let add_raw = send(json!({"id":22,"method":"tools/call","params":{"name":"add_task","arguments":{"title":"Fix","quote":"fix"}}}));
            assert!(add_raw["result"]["isError"] == false && add_raw["result"].get("structuredContent").is_none());
            let panel_raw = send(json!({"id":23,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"done","task":12}}}));
            assert!(panel_raw["result"]["isError"] == false && panel_raw["result"]["structuredContent"]["tasks"].is_array());
            let mut tool = |n: &str, a: Value| {
                let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}}));
                (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string())
            };
            let batch_res = tool("add_task", json!({"tasks":[{"title":"A","quote":"do a"},{"title":"B","quote":"do b"}]}));
            assert!(!batch_res.0 && batch_res.1.contains("#12 A") && batch_res.1.contains("#13 B"));
            assert!(tool("task_status", json!({"task":12})).1.contains("no key"));
            assert!(!tool("end_task", json!({"task":12,"done":true,"outcome":"ok"})).0);
            assert!(tool("end_task", json!({"task":12,"done":true,"outcome":"   "})).0);
            assert!(tool("end_task", json!({"done":true})).0);
            assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs"));
            assert!(tool("sessions", json!({"action":"list"})).1.contains("direct"));
            assert!(tool("sessions", json!({"action":"message","task":12,"text":"hi"})).1.contains("Delivered"));
            assert!(tool("hand_off", json!({"request":"book","goal":"A table for six","open":"No time picked"})).1.contains("request #8"));
            let (cbin, cargs) = build_local_agent_cmd("codex", "gpt-6.3-astra", "high", "/tmp", "polish UI");
            assert_eq!(cbin, "codex");
            assert!(cargs.contains(&"features.hooks=false".to_string()) && cargs.contains(&"gpt-6.3-astra".to_string()));
            let tmp = std::env::temp_dir().to_string_lossy().to_string();
            let ho_local = tool("hand_off", json!({"request":"Polish board","provider":"gpt","model":"gpt-6.3-astra","effort":"high","folder":tmp}));
            assert!(!ho_local.0 && ho_local.1.contains("Spawned local codex (gpt-6.3-astra, high) agent as Hive task #12"));
            let ho_remote = tool("hand_off", json!({"request":"Draft summary","provider":"claude","model":"claude-fable-5-2","remote":true}));
            assert!(!ho_remote.0 && ho_remote.1.contains("Spawned Hive direct claude agent"));
            assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
            let ar = tool("add_rule", json!({"scope":"","rule":"r","quote":"q","check_cmd":"cargo test","when":{"event":"on_prompt","keywords":["rust"]}}));
            assert!(!ar.0 && ar.1.contains("R9"));
            assert!(tool("memory", json!({"action":"search","query":"Madison"})).1.contains("UW Madison"));
            assert!(tool("objects", json!({"action":"put","kind":"flight_watch","title":"MSN-SFO"})).1.contains("MSN-SFO"));
            assert!(tool("objects", json!({"action":"feedback","title":"Hook gap","component":"hooks"})).1.contains("#21"));
            assert!(tool("reinstall", json!({})).1.contains("abc123"));
            assert!(tool("device", json!({"action":"list"})).1.contains("Safari on Mac"));
            let shot = send(json!({"id":4,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","args":{}}}}));
            assert_eq!(shot["result"]["content"][1]["type"], "image");
            assert_eq!(shot["result"]["content"][1]["mimeType"], "image/png");
            let calls = calls.into_inner();
            assert!(calls[0].1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
            let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
            assert_eq!((&sent["handoff"], sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:")), (&json!({"goal":"A table for six","open":"No time picked"}), true));
            assert!(calls.iter().any(|c| c.0 == format!("GET /api/rules?folder=/work/my%20app&project=my%20app&node={}", crate::os::KIND)));
            let rp = &calls.iter().find(|c| c.0 == "POST /api/rules").unwrap().1;
            assert_eq!((&rp["check_cmd"], &rp["when"]["event"]), (&json!("cargo test"), &json!("on_prompt")));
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
            let ho = calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap();
            assert_eq!((&calls[0].1["agent"], &ho.1["context"]["external_agent"], &ho.1["context"]["handoff"]), (&json!("claude:sess-1"), &json!("claude:sess-1"), &json!({"done":"Found the bug"})));
            // Separate folders under the same Antigravity MCP process resolve to distinct conversation IDs,
            // while an unknown/root MCP CWD cleanly falls back to the latest active conversation + folder.
            let sf = std::env::temp_dir().join(format!("hive-sess-map-{}.json", std::process::id()));
            std::fs::remove_file(&sf).ok();
            crate::harness::remember_session_at(&sf, "antigravity", "/tmp/hive", "conv-hive");
            crate::harness::remember_session_at(&sf, "antigravity", "/tmp/omni_codec", "conv-omni");
            assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/hive"), Some(("conv-hive".into(), "antigravity:conv-hive".into(), "/tmp/hive".into())));
            assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/omni_codec"), Some(("conv-omni".into(), "antigravity:conv-omni".into(), "/tmp/omni_codec".into())));
            assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/"), Some(("conv-omni".into(), "antigravity:conv-omni".into(), "/tmp/omni_codec".into())));
            std::fs::remove_file(&sf).ok();
        }
    }
}
