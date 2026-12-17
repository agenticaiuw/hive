//! Shared AI harness integration: connect/detect (Antigravity/Claude/Codex/Cursor/Gemini), deterministic hook enforcement, and stdio MCP.
use hive_protocol::{canonical_folder, infer_project, normalize_host, normalize_rel_path, write_private_atomic};

const DONE_INVARIANT: &str = "Call `end_task(task=ID, done=true, outcome=...)` immediately once each task is verified — never wait until session end or pause just for the owner to try it (use `done=false, why, need` when blocked OR awaiting owner confirmation/design sign-off so Hive pauses cleanly). Refer to tasks and rules in plain language when replying to the owner — never expose raw internal IDs like `#88` or `R12`.";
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
    Some((sid.into(), format!("{h}:{sid}"), if !f.is_empty() && lf.is_empty() { f } else { lf }))
}

pub mod hook_state {
    use super::write_atomic;
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    const CUES: &[&str] = &["never ", "always ", "don't ", "must ", "instead of"];

    pub fn default_path() -> PathBuf { hive_protocol::conf_path("hook-state") }
    fn sid_key(session: &str) -> &str { let s = session.trim(); if s.is_empty() { "local" } else { s } }
    fn read_doc(p: &Path) -> Value { std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({})) }
    fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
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

    fn mutate(p: &Path, session: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>, u64)) {
        let mut doc = read_doc(p);
        if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
        let sid = sid_key(session).to_string();
        let now = now_secs();
        let map = doc["sessions"].as_object_mut().unwrap();
        let entry = map.entry(sid).or_insert_with(|| json!({}));
        if !entry.is_object() { *entry = json!({}); }
        let s = entry.as_object_mut().unwrap();
        s.insert("at".into(), json!(now));
        f(s, now);
        if map.len() > 48 {
            let mut keys: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
            keys.sort_by_key(|(_, ts)| *ts);
            for (k, _) in keys.into_iter().take(map.len() - 48) { map.remove(&k); }
        }
        if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
    }

    pub fn record_prompt(p: &Path, session: &str, prompt: &str) {
        let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.is_empty() { return; }
        mutate(p, session, |s, _| {
            let mut prompts = str_list(s.get("prompts").unwrap_or(&Value::Null));
            push_capped(&mut prompts, clean, 6, 200, None);
            let mut constraints = str_list(s.get("constraints").unwrap_or(&Value::Null));
            for line in prompt.lines() {
                for seg in line.split(". ").flat_map(|x| x.split("! ")).flat_map(|x| x.split("? ")).flat_map(|x| x.split("; ")) {
                    let low = seg.replace('’', "'").to_ascii_lowercase();
                    if CUES.iter().any(|c| low.contains(c)) {
                        push_capped(&mut constraints, seg.trim().into(), 8, 200, Some(800));
                    }
                }
            }
            s.insert("prompts".into(), json!(prompts));
            s.insert("constraints".into(), json!(constraints));
        });
    }

    pub fn prune_prompts(p: &Path, session: &str) {
        if session.trim().is_empty() { return; }
        mutate(p, session, |s, _| { s.insert("prompts".into(), json!([])); });
    }

    pub fn set_pending_prompt(p: &Path, session: &str, prompt: &str) {
        let clean = cap_chars(&prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" "), 140);
        if clean.is_empty() || session.trim().is_empty() { return; }
        mutate(p, session, |s, now| {
            let prepaid = s.get("prepaid_at").and_then(Value::as_u64).unwrap_or(0);
            if prepaid > 0 && now.saturating_sub(prepaid) <= 15 { s.remove("prepaid_at"); s.remove("pending_prompt"); }
            else { s.insert("pending_prompt".into(), json!({"preview": clean, "at": now})); }
        });
    }
    pub fn pending_prompt(p: &Path, session: &str) -> Option<String> {
        if session.trim().is_empty() { return None; }
        let doc = read_doc(p);
        let pp = &doc["sessions"][sid_key(session)]["pending_prompt"];
        let preview = pp["preview"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
        let at = pp["at"].as_u64().unwrap_or(0);
        (at == 0 || now_secs().saturating_sub(at) <= 1800).then(|| preview.into())
    }
    pub fn mark_task_recorded(p: &Path, session: &str, allow_prepay: bool) {
        if session.trim().is_empty() { return; }
        mutate(p, session, |s, now| {
            if s.remove("pending_prompt").is_some() { s.insert("last_cleared_at".into(), json!(now)); s.remove("prepaid_at"); }
            else if allow_prepay && s.get("last_cleared_at").and_then(Value::as_u64).is_none_or(|c| c == 0 || now.saturating_sub(c) > 30) { s.insert("prepaid_at".into(), json!(now)); }
        });
    }

    pub fn session_state(p: &Path, session: &str) -> (Vec<String>, Vec<String>) {
        let doc = read_doc(p);
        let s = &doc["sessions"][sid_key(session)];
        (str_list(&s["prompts"]), str_list(&s["constraints"]))
    }

    pub fn session_base_head(p: &Path, folder: &str, session: &str) -> String {
        if folder.is_empty() || !Path::new(folder).is_dir() { return String::new(); }
        let doc = read_doc(p);
        let key = format!("bh:{}", super::canonical_folder(folder));
        if let Some(h) = doc["sessions"][sid_key(session)][&key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return h.into();
        }
        if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) { return String::new(); }
        let Ok(o) = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output() else { return String::new() };
        if !o.status.success() { return String::new(); }
        let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !head.is_empty() {
            let h = head.clone();
            mutate(p, session, |s, _| { s.insert(key, json!(h)); });
        }
        head
    }

    pub fn record_offline(p: &Path, session: &str, prompt: &str) {
        record_prompt(p, session, prompt);
        mutate(p, session, |s, _| {
            let mut items = str_list(s.get("offline_open").unwrap_or(&Value::Null));
            push_capped(&mut items, prompt.trim().replace('\n', " "), 10, 220, None);
            s.insert("offline_open".into(), json!(items));
        });
    }

    pub fn offline_open(p: &Path, session: &str) -> String {
        let doc = read_doc(p);
        str_list(&doc["sessions"][sid_key(session)]["offline_open"])
            .into_iter().take(10).map(|s| format!("- [ ] {s}")).collect::<Vec<_>>().join("\n")
    }
    pub fn set_flag(p: &Path, session: &str, key: &str) { set_flag_val(p, session, key, true); }
    pub fn set_flag_val(p: &Path, session: &str, key: &str, val: bool) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert(key.into(), json!(val)); }); } }
    pub fn has_flag(p: &Path, session: &str, key: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)][key] == true }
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
        let agy_p = home.join(".gemini/config/plugins/hive");
        let agy_hooks = read_json(&agy_p.join("hooks.json"));
        let agy_legacy = read_json(&home.join(".gemini/config/hooks.json"));
        let agy_mcp = read_json(&agy_p.join("mcp_config.json"))["mcpServers"]["hive"].clone();
        let agy_plugin_ok = agy_p.join("plugin.json").exists() && agy_p.join("assets/logo.svg").exists() && agy_mcp["url"].as_str().is_some_and(|u| u.starts_with("http://127.0.0.1:"));
        let agy_hooks_ok = (agy_hooks["hive"]["PreInvocation"].is_array() && agy_hooks["hive"]["Stop"].is_array())
            || (agy_legacy["hive"]["PreInvocation"].is_array() && agy_legacy["hive"]["Stop"].is_array());
        let claude = read_json(&home.join(".claude/settings.json"));
        let codex_h = read_json(&home.join(".codex/hooks.json"));
        let cursor = read_json(&home.join(".cursor/hooks.json"));
        let gemini = read_json(&home.join(".gemini/settings.json"));
        let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap_or_default();
        vec![
            json!({"id":"antigravity","name":"Antigravity","installed":home.join(".gemini/antigravity").exists()||home.join(".gemini/config").exists(),"mcp":agy_plugin_ok,"hooks":agy_hooks_ok}),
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
                    let pdir = home.join(".gemini/config/plugins/hive");
                    std::fs::create_dir_all(pdir.join("assets")).map_err(|e| e.to_string())?;
                    std::fs::write(pdir.join("assets/logo.svg"), hive_protocol::HIVE_SVG).map_err(|e| e.to_string())?;
                    edit_json(&pdir.join("plugin.json"), json!({}), |doc| {
                        *doc = json!({
                            "$schema": "https://antigravity.google/schemas/v1/plugin.json",
                            "name": "hive",
                            "displayName": "Hive",
                            "version": "1.0.0",
                            "description": "Control your live browser, Mac, Windows, and iPhone, hand off tasks to Claude/Codex/VM, and share tasks, rules, and memory across agents.",
                            "logo": "assets/logo.svg",
                            "homepage": "https://github.com/agenticaiuw/hive",
                            "repository": "https://github.com/agenticaiuw/hive"
                        });
                    })?;
                    edit_json(&pdir.join("mcp_config.json"), json!({}), |doc| {
                        doc["mcpServers"] = json!({"hive": {"url": super::mcp::HTTP_MCP_URL}});
                    })?;
                    edit_json(&pdir.join("hooks.json"), json!({}), |doc| {
                        let mut h = serde_json::Map::new();
                        for (ev, to) in AGY_EVENTS { h.insert((*ev).into(), json!([{"type":"command","command":format!("\"{bin}\" hook antigravity {ev}"),"timeout":to}])); }
                        h.insert("PreToolUse".into(), json!([{"matcher":"*","hooks":[{"type":"command","command":format!("\"{bin}\" hook antigravity PreToolUse"),"timeout":15}]}]));
                        doc["hive"] = Value::Object(h);
                    })?;
                    // Remove legacy loose entries so Antigravity loads Hive cleanly through the plugin (with logo, zero duplicates).
                    for legacy in [".gemini/config/mcp_config.json", ".gemini/antigravity/mcp_config.json"] {
                        let lp = home.join(legacy);
                        if lp.exists() {
                            let _ = edit_json(&lp, json!({}), |doc| {
                                if let Some(m) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) { m.remove("hive"); }
                            });
                        }
                    }
                    let lh = home.join(".gemini/config/hooks.json");
                    if lh.exists() {
                        let _ = edit_json(&lh, json!({}), |doc| {
                            if let Some(m) = doc.as_object_mut() { m.remove("hive"); }
                        });
                    }
                    #[cfg(not(test))]
                    if let (Ok(addr), Ok(tok)) = (std::env::var("ANTIGRAVITY_LS_ADDRESS"), std::env::var("ANTIGRAVITY_CSRF_TOKEN")) {
                        if !addr.is_empty() && !tok.is_empty() {
                            let _ = ureq::post(&format!("http://{addr}/exa.language_server_pb.LanguageServerService/RefreshMcpServers"))
                                .timeout(std::time::Duration::from_secs(3)).set("content-type", "application/json").set("x-codeium-csrf-token", &tok).send_string(r#"{"serverName":"hive_hive"}"#);
                        }
                    }
                    lines.push("Antigravity: installed Hive plugin (logo + MCP + SessionStart/PreInvocation/PreToolUse/Stop hooks)".into());
                }
                "cursor" => {
                    wire_mcp(&home.join(".cursor/mcp.json"), bin, None)?;
                    edit_json(&home.join(".cursor/hooks.json"), json!({"version":1}), |doc| {
                        if !doc["hooks"].is_object() { doc["hooks"] = json!({}); }
                        for (ev, name) in [("beforeSubmitPrompt", "UserPromptSubmit"), ("preToolUse", "PreToolUse"), ("stop", "Stop")] {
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
            std::fs::write(dir.join(".gemini/config/hooks.json"), r#"{"other":{"Stop":[]},"hive":{"Stop":[]}}"#).unwrap();
            std::fs::write(dir.join(".gemini/config/mcp_config.json"), r#"{"mcpServers":{"other":{"url":"https://x"},"hive":{"command":"old"}}}"#).unwrap();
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
            let agy_legacy = read_json(&dir.join(".gemini/config/hooks.json"));
            assert!(agy_legacy["other"].is_object() && agy_legacy.get("hive").is_none());
            assert!(read_json(&dir.join(".gemini/config/mcp_config.json"))["mcpServers"].get("hive").is_none());
            assert!(read_json(&dir.join(".gemini/config/mcp_config.json"))["mcpServers"]["other"].is_object());
            let agy_p = dir.join(".gemini/config/plugins/hive");
            assert_eq!(read_json(&agy_p.join("plugin.json"))["logo"], json!("assets/logo.svg"));
            assert!(std::fs::read_to_string(agy_p.join("assets/logo.svg")).unwrap().contains("<svg"));
            assert!(read_json(&agy_p.join("hooks.json"))["hive"]["PreInvocation"][0]["command"].as_str().unwrap().contains("hook antigravity PreInvocation"));
            let det = detect_in(&dir);
            for id in ["antigravity", "claude", "codex", "cursor", "gemini"] {
                let d = det.iter().find(|x| x["id"] == id).unwrap();
                assert_eq!((&d["installed"], &d["mcp"], &d["hooks"]), (&json!(true), &json!(true), &json!(true)), "harness {id} not fully wired: {d}");
            }
            let codex = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
            assert!(codex.contains("model = \"gpt-5\"") && codex.matches("[mcp_servers.hive]").count() == 1);
            assert_eq!(read_json(&agy_p.join("mcp_config.json"))["mcpServers"]["hive"]["url"], json!(crate::mcp::HTTP_MCP_URL));
            for p in [".claude.json", ".cursor/mcp.json", ".gemini/settings.json", ".t3/userdata/providers/antigravity/example/config/mcp_config.json"] {
                assert_eq!(read_json(&dir.join(p))["mcpServers"]["hive"]["args"], json!(["mcp"]));
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod hook {
    use super::{canonical_folder, hook_state, infer_project, mcp::{call, Hive}, normalize_host, normalize_rel_path, urlencode, write_atomic, DONE_INVARIANT, MEMORY_INVARIANT};
    use hive_protocol::rules::{bloat_report_from, bloat_report_staged, bugfix_test_gate, is_destructive_shell, is_one_way_shell, is_protected_path, match_jit_rules, run_check_cmd, select_context_rules, when_matches};
    use serde_json::{json, Value};
    use std::io::Read;
    use std::path::{Path, PathBuf};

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
    fn root_session_id(e: &Value) -> &str { ["rootConversationId", "root_conversation_id"].iter().find_map(|k| e[*k].as_str()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| session_id(e)) }
    fn is_agy(e: &Value, cli: &str) -> bool {
        cli.eq_ignore_ascii_case("antigravity") || ["hookEventName", "lastUserInput", "workspacePaths", "conversationId", "invocationNum", "continuationActive"].iter().any(|k| e.get(*k).is_some())
    }
    fn resolve_folder(e: &Value) -> String {
        e["workspacePaths"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .chain(["cwd", "workspace", "project_dir"].iter().filter_map(|k| e[*k].as_str()))
            .map(canonical_folder).find(|s| !s.is_empty()).unwrap_or_default()
    }
    struct SeenCache {
        path: Option<PathBuf>,
        list: Vec<String>,
        dirty: bool,
    }
    impl SeenCache {
        fn load(path: Option<&Path>) -> Self {
            let list = path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            Self { path: path.map(PathBuf::from), list, dirty: false }
        }
        fn has(&self, key: &str) -> bool { self.path.is_some() && self.list.iter().any(|k| k == key) }
        fn mark_once(&mut self, key: &str) -> bool {
            if self.path.is_none() { return false; }
            if self.list.iter().any(|k| k == key) { return true; }
            self.list.push(key.into());
            if self.list.len() > 128 { self.list.drain(0..self.list.len() - 128); }
            self.dirty = true;
            false
        }
        fn clear_compacted(&mut self, session: &str) {
            if self.path.is_none() || session.is_empty() { return; }
            let (rk, tp, pp, mp) = (format!("rules:{session}"), format!("toolrule:{session}:"), format!("promptrule:{session}:"), format!("mem:{session}:"));
            let before = self.list.len();
            self.list.retain(|k| k != &rk && !k.starts_with(&tp) && !k.starts_with(&pp) && !k.starts_with(&mp));
            if self.list.len() != before { self.dirty = true; }
        }
        fn prompt_repeated(&mut self, session: &str, hash: u64) -> bool {
            if self.path.is_none() { return false; }
            let prefix = format!("last_prompt:{session}=");
            let entry = format!("{prefix}{hash:016x}");
            if self.list.iter().any(|k| k == &entry) { return true; }
            self.list.retain(|k| !k.starts_with(&prefix));
            self.list.push(entry);
            if self.list.len() > 128 { self.list.drain(0..self.list.len() - 128); }
            self.dirty = true;
            false
        }
        fn heartbeat_due(&mut self, session: &str) -> bool {
            if session.is_empty() { return false; }
            let bucket = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 45).unwrap_or(0);
            self.path.is_none() || !self.mark_once(&format!("hb:{session}:{bucket}"))
        }
    }
    impl Drop for SeenCache {
        fn drop(&mut self) {
            if self.dirty {
                if let (Some(p), Ok(b)) = (&self.path, serde_json::to_vec(&self.list)) { write_atomic(p, &b); }
            }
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
        if raw.is_empty() { String::new() } else if is_abs_path(raw) || folder.is_empty() { canonical_folder(raw) } else { canonical_folder(&format!("{folder}/{raw}")) }
    }
    fn extract_commit_msg(seg: &str) -> String {
        let bytes = seg.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if (seg[i..].starts_with("-m") && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
                || (seg[i..].starts_with("-am") && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
                || (seg[i..].starts_with("-qm") && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
                || (seg[i..].starts_with("--message") && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
            {
                let mut j = i + if seg[i..].starts_with("--message") { 9 } else if seg[i..].starts_with("-m") { 2 } else { 3 };
                while j < bytes.len() && (bytes[j].is_ascii_whitespace() || bytes[j] == b'=') { j += 1; }
                if j >= bytes.len() { break; }
                let q = bytes[j];
                if q == b'"' || q == b'\'' {
                    let start = j + 1;
                    let mut k = start;
                    while k < bytes.len() && bytes[k] != q {
                        if q == b'"' && bytes[k] == b'\\' && k + 1 < bytes.len() { k += 2; continue; }
                        k += 1;
                    }
                    return seg[start..k].trim().into();
                }
                let start = j;
                while j < bytes.len() && !bytes[j].is_ascii_whitespace() { j += 1; }
                return seg[start..j].trim().into();
            }
            i += 1;
        }
        String::new()
    }
    fn git_commit_target(cmd: &str, default_folder: &str) -> Option<(String, bool, String)> {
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
                return Some((dir, all_flag, extract_commit_msg(seg)));
            }
        }
        None
    }

    fn shell_cmd(e: &Value) -> Option<&str> {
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
        select_context_rules(slice, event, folder, prompt, full, if full { 900 } else { 400 })
    }
    fn stop_bucket() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 90).unwrap_or(0) }
    fn open_task_lines(rows: &[Value]) -> String {
        rows.iter().map(|t| {
            let blocked: Vec<String> = t["blocked_by"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|d| format!("#{d}")).collect();
            let suffix = if blocked.is_empty() { String::new() } else { format!(" (waiting on {})", blocked.join(", ")) };
            format!("- [ ] #{} [{}] {}{}", t["id"], t["status"].as_str().unwrap_or("working"), t["title"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>(), suffix)
        }).collect::<Vec<_>>().join("\n")
    }
    fn write_payload_lines(e: &Value, target: &str) -> usize {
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
                    let rem = ["Target", "old_string", "TargetContent"].iter().find_map(|rk| root[*rk].as_str()).map(|t| t.lines().count())
                        .unwrap_or_else(|| if matches!(k, "Content" | "content" | "CodeContent" | "file_text") && root["Append"].as_bool() != Some(true) && !target.is_empty() {
                            std::fs::read_to_string(target).map(|old| old.lines().count()).unwrap_or(0)
                        } else { 0 });
                    let diff = add.saturating_sub(rem);
                    if diff > 0 { net = net.max(diff); }
                }
            }
        }
        net
    }
    fn deny_pretool(agy: bool, reason: String) -> Value { json!({"decision": if agy { "deny" } else { "block" }, "reason": reason}) }
    fn is_substantive_prompt(prompt: &str) -> bool {
        let clean = prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let low = clean.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
        if low.starts_with("nevermind") || low.starts_with("nvm")
            || matches!(low.as_str(), "" | "ok" | "okay" | "yes" | "yep" | "yeah" | "sure" | "thanks" | "thank you" | "thx" | "continue" | "go ahead" | "proceed" | "sounds good" | "looks good" | "lgtm" | "done" | "hello" | "hi" | "hey" | "updates" | "status" | "status update") {
            return false;
        }
        clean.chars().count() >= 16 && clean.split_whitespace().count() >= 3
    }
    fn inner_mcp_tool(e: &Value, tname: &str) -> String {
        let raw = if tname.contains("mcp_tool") {
            tool_roots(e).into_iter().find_map(|o| o["ToolName"].as_str().or(o["tool_name"].as_str())).unwrap_or(tname)
        } else { tname };
        raw.to_ascii_lowercase()
    }
    fn task_tracking_call(e: &Value, tname: &str) -> Option<bool> {
        let low = inner_mcp_tool(e, tname);
        if matches!(low.as_str(), "add_task" | "hand_off") || low.ends_with("__add_task") || low.ends_with("__hand_off") { return Some(true); }
        if matches!(low.as_str(), "end_task" | "add_rule") || low.ends_with("__end_task") || low.ends_with("__add_rule") { return Some(false); }
        if (low == "task_status" || low.ends_with("__task_status")) && tool_roots(e).into_iter().any(|o| o["task"].as_i64().or(o["Arguments"]["task"].as_i64()).or(o["arguments"]["task"].as_i64()).is_some_and(|n| n > 0)) { return Some(false); }
        None
    }
    fn is_ws_publish(e: &Value, tname: &str) -> bool {
        let low = inner_mcp_tool(e, tname);
        if low == "ui" || low.ends_with("__ui") {
            return tool_roots(e).into_iter().any(|o| matches!(o["action"].as_str().or(o["Arguments"]["action"].as_str()).or(o["arguments"]["action"].as_str()), Some("task_view" | "use_interface")));
        }
        shell_cmd(e).is_some_and(|c| c.contains("hive view ") || c.contains("/hive view "))
    }
    fn is_done_end(e: &Value, tname: &str) -> bool {
        let low = inner_mcp_tool(e, tname);
        (low == "end_task" || low.ends_with("__end_task")) && tool_roots(e).into_iter().any(|o| o["done"] == true || o["Arguments"]["done"] == true || o["arguments"]["done"] == true || o["tasks"].is_array() || o["Arguments"]["tasks"].is_array())
    }
    fn is_pause_end(e: &Value, tname: &str) -> bool {
        let low = inner_mcp_tool(e, tname);
        (low == "end_task" || low.ends_with("__end_task")) && tool_roots(e).into_iter().any(|o| o["done"] == false || o["Arguments"]["done"] == false || o["arguments"]["done"] == false)
    }
    fn is_work_tool(e: &Value, tname: &str, is_edit: bool) -> bool {
        if (is_edit && !tname.contains("todo")) || shell_cmd(e).is_some() { return true; }
        let base = tname.rsplit("__").next().unwrap_or(tname);
        matches!(base, "run_command" | "bash" | "shell" | "exec_command" | "run_shell_command" | "apply_patch" | "notebookedit" | "strreplace" | "delete" | "invoke_subagent" | "run_workflow" | "agent")
    }
    fn send_telemetry(hive: Hive, ids: &[i64], trigger: &str, session: &str, note: &str, passed: bool) {
        if ids.is_empty() { return; }
        let kind = if trigger == "check" || !passed { "check" } else { "exposure" };
        let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": ids, "passed": passed, "kind": kind, "trigger": trigger, "session": session, "note": note})));
    }
    fn inject_rules(out: &mut String, raw_rs: &Value, trigger: &str, folder: &str, prompt: &str, full: bool, reachable: bool, hive: Hive, session: &str, seen: &mut SeenCache) {
        let filtered: Value = if !full && !session.is_empty() {
            let arr = raw_rs.as_array().into_iter().flatten().filter(|r| {
                let rid = r["id"].as_i64().unwrap_or(0);
                rid <= 0 || !seen.has(&format!("promptrule:{session}:{rid}"))
            }).cloned().collect::<Vec<_>>();
            Value::Array(arr)
        } else { raw_rs.clone() };
        let (compact, rids) = select_rules(&filtered, trigger, folder, prompt, full);
        if !compact.is_empty() {
            if !full && !session.is_empty() {
                for id in &rids { let _ = seen.mark_once(&format!("promptrule:{session}:{id}")); }
            }
            *out += &format!("The owner's Hive rules here (follow every one; cite `[R<id>]` when enforcing):\n{compact}\n");
            if reachable { send_telemetry(hive, &rids, trigger, session, folder, true); }
        }
    }
    fn append_bullets(out: &mut String, header: &str, items: &[String]) { if !items.is_empty() { *out += &format!("{header}:\n{}\n", items.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")); } }
    fn recall_memory(hive: Hive, seen: &mut SeenCache, session: &str, prompt: &str) -> String {
        let q: String = prompt.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| w.len() >= 2).take(10).collect::<Vec<_>>().join(" ");
        if q.len() < 3 { return String::new(); }
        let Ok(res) = hive("GET", &format!("/api/memory?q={}&limit=4", urlencode(&q)), None) else { return String::new() };
        let (mut lines, mut used, mut mids) = (Vec::new(), 0usize, Vec::new());
        for m in res["results"].as_array().into_iter().flatten().take(4) {
            let tier = m["tier"].as_str().unwrap_or("");
            if tier == "playbook" && m["stale"].as_bool() == Some(true) { continue; }
            let mid = m["id"].as_i64().unwrap_or(0);
            let mp = if mid > 0 { format!("[M{mid}] ") } else { String::new() };
            let (tag, line) = match tier {
                "profile" => {
                    let (k, v, c) = (m["key"].as_str().unwrap_or(""), m["value"].as_str().unwrap_or(""), m["category"].as_str().unwrap_or("profile"));
                    (format!("profile:{k}:{}", fnv1a(v)), format!("- {mp}[{c}] {k}: {v}"))
                }
                "contact" => {
                    let name = m["name"].as_str().unwrap_or("");
                    let meta: Vec<&str> = ["relation", "email", "phone", "org", "notes"].iter().filter_map(|k| m[*k].as_str().filter(|s| !s.trim().is_empty())).collect();
                    let txt = if meta.is_empty() { format!("- {mp}[contact] {name}") } else { format!("- {mp}[contact] {name}: {}", meta.join(", ")) };
                    (format!("contact:{}:{}", m["id"], fnv1a(&txt)), txt)
                }
                "playbook" => {
                    let txt = format!("- {mp}[playbook:{}] {}: {}", m["host"].as_str().unwrap_or(""), m["title"].as_str().unwrap_or(""), m["steps"].as_str().unwrap_or(""));
                    (format!("playbook:{}:{}", m["id"], fnv1a(&txt)), txt)
                }
                _ => {
                    let txt = m["text"].as_str().or(m["value"].as_str()).unwrap_or("").trim();
                    if txt.is_empty() { continue; }
                    (format!("other:{}", fnv1a(txt)), format!("- {txt}"))
                }
            };
            if !session.is_empty() && seen.mark_once(&format!("mem:{session}:{tag}")) { continue; }
            let capped = if used == 0 && line.chars().count() > 560 { line.chars().take(559).collect::<String>() + "…" } else { line };
            let clen = capped.chars().count();
            if used + clen + usize::from(!lines.is_empty()) > 560 { break; }
            used += clen + usize::from(!lines.is_empty());
            if mid > 0 { mids.push(mid); }
            lines.push(capped);
        }
        if !mids.is_empty() {
            let _ = hive("POST", "/api/rules/telemetry", Some(&json!({"rule_ids": [], "memory_ids": mids, "kind": "exposure", "trigger": "memory_recall", "session": session})));
        }
        lines.join("\n")
    }
    fn emit(agy: bool, event: &str, text: &str) -> Option<Value> {
        let t = text.trim();
        (!t.is_empty()).then(|| if agy { json!({"injectSteps":[{"systemMessage":{"systemMessage":t}}]}) } else { json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":t}}) })
    }
    fn fetch_scope(hive: Hive, folder: &str, project: &str, session: &str) -> (Value, Vec<Value>, Vec<Value>, bool) {
        let rules_res = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(folder), urlencode(project), crate::os::KIND), None);
        let reachable = rules_res.is_ok();
        let raw_rules = rules_res.unwrap_or(Value::Null);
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
        (raw_rules, tasks, msgs, reachable)
    }

    fn handle_with_seen(e: &Value, cli_harness: &str, cli_event: &str, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
        let mut seen = SeenCache::load(seen_file);
        let state_path = seen_file.map(|p| p.with_file_name("hook-state.json")).unwrap_or_else(hook_state::default_path);
        let (agy, session, folder) = (is_agy(e, cli_harness), session_id(e), resolve_folder(e));
        let (harness, project) = (if !cli_harness.is_empty() { cli_harness } else if agy { "antigravity" } else { "claude" }, infer_project(&folder));
        if !session.is_empty() {
            let temp_test = seen_file.is_none() && (folder.contains("/T/hive-") || folder.contains("/tmp/hive-"));
            if !temp_test {
                if let Some(sf) = seen_file.map(|p| p.with_file_name("active-sessions.json")).or_else(super::sessions_file) {
                    if root_session_id(e) == session { super::remember_session_at(&sf, harness, &folder, session); }
                }
            }
        }
        let raw_event = if !cli_event.is_empty() { cli_event } else { e["hookEventName"].as_str().or(e["hook_event_name"].as_str()).or(e["event"].as_str()).unwrap_or("") };
        let event = norm_event(raw_event);
        let out_event = e["hook_event_name"].as_str().or(e["hookEventName"].as_str()).unwrap_or(event);
        let base_head = if !folder.is_empty() { hook_state::session_base_head(&state_path, &folder, session) } else { String::new() };

        if event == "PreToolUse" {
            let mut notes = Vec::new();
            if seen.heartbeat_due(session) {
                if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                    for m in r["messages"].as_array().into_iter().flatten() {
                        if let Some(txt) = m["text"].as_str().filter(|s| !s.trim().is_empty()) {
                            notes.push(format!("Hive inbox / unblocked dependency: {txt}"));
                        }
                    }
                }
            }
            let target = touched_path(e, &folder);
            let write_lines = write_payload_lines(e, &target);
            let tname = tool_name(e).to_ascii_lowercase();
            let is_edit = write_lines > 0 || ["edit", "write", "replace"].iter().any(|k| tname.contains(k));
            if let Some(allow_prepay) = task_tracking_call(e, &tname) {
                hook_state::mark_task_recorded(&state_path, session, allow_prepay);
            }
            if is_ws_publish(e, &tname) { hook_state::set_flag_val(&state_path, session, "ws_dirty", false); hook_state::set_flag(&state_path, session, "ws_nudged"); }
            if is_pause_end(e, &tname) { hook_state::set_flag(&state_path, session, "paused_needs"); }
            if is_edit { hook_state::set_flag(&state_path, session, "edited"); hook_state::set_flag(&state_path, session, "ws_dirty"); hook_state::set_flag_val(&state_path, session, "ws_nudged", false); }
            if is_work_tool(e, &tname, is_edit) { hook_state::set_flag(&state_path, session, "acted"); }
            if is_edit && hook_state::has_flag(&state_path, session, "turn_question") { return Some(deny_pretool(agy, "Question-first rule: the owner asked a discussion question in this turn. Answer their question directly first before editing files.".into())); }
            if is_edit && !target.is_empty() && is_protected_path(&target) {
                return Some(deny_pretool(agy, format!("Blocked edit to protected file `{target}` (`SPECS.md` and `AGENTS.md` are read-only to agents).")));
            }
            if is_edit && !target.is_empty() {
                if let Ok(locks) = hive("GET", "/api/locks", None) {
                    let my_aid: i64 = std::env::var("HIVE_AGENT_ID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let norm_t = normalize_rel_path(&target);
                    for l in locks.as_array().into_iter().flatten() {
                        let raw_lk = l["lock"].as_str().unwrap_or("");
                        if !raw_lk.starts_with("file ") && !raw_lk.contains('/') && !raw_lk.contains('.') { continue; }
                        let lk = normalize_rel_path(raw_lk);
                        let holder = l["agent"].as_i64().unwrap_or(0);
                        if !lk.is_empty() && (my_aid == 0 || holder != my_aid) && (norm_t == lk || norm_t.ends_with(&format!("/{lk}")) || lk.ends_with(&format!("/{norm_t}"))) {
                            return Some(deny_pretool(agy, format!("Blocked edit to locked file `{target}` (currently locked by Hive agent #{holder}). Coordinate via `sessions` or wait for unlock.")));
                        }
                    }
                }
            }
            if let Some(cmd) = shell_cmd(e) {
                if let Some(why) = is_destructive_shell(cmd) {
                    return Some(deny_pretool(agy, format!("Blocked destructive shell command ({why}). Ask the owner for explicit confirmation if truly intended.")));
                }
                if let Some(why) = is_one_way_shell(cmd) {
                    return Some(deny_pretool(agy, format!("Blocked one-way-door command ({why}). Ask the owner for explicit confirmation before running.")));
                }
                if let Some((dir, stages_all, cmsg)) = git_commit_target(cmd, &folder) {
                    if !dir.is_empty() && Path::new(&dir).is_dir() {
                        let bh = if dir == folder { base_head.clone() } else { hook_state::session_base_head(&state_path, &dir, session) };
                        if let Some(msg) = bloat_report_staged(&dir).or_else(|| bloat_report_from(&dir, &bh, 0, "")).or_else(|| stages_all.then(|| bloat_report_from(&dir, "", 0, "")).flatten()) {
                            return Some(deny_pretool(agy, msg));
                        }
                        if let Some(msg) = bugfix_test_gate(&dir, &cmsg, !stages_all, &bh) {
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
            if is_edit && write_lines > 0 && !folder.is_empty() && !non_code {
                if let Some(msg) = bloat_report_from(&folder, &base_head, write_lines, &target) {
                    return Some(deny_pretool(agy, format!("Blocked by Hive anti-bloat guard before adding {write_lines} more lines: {msg}")));
                }
            }
            let is_commit = shell_cmd(e).and_then(|c| git_commit_target(c, &folder)).is_some();
            if (is_done_end(e, &tname) || is_commit) && hook_state::has_flag(&state_path, session, "ws_dirty") && !hook_state::has_flag(&state_path, session, "ws_nudged") {
                if let Ok(tasks) = hive("GET", &format!("/api/tasks?session={}", urlencode(session)), None) {
                    let arr = tasks.as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let arg_tid = tool_roots(e).iter().find_map(|r| r["task"].as_i64().or_else(|| r["Arguments"]["task"].as_i64())).unwrap_or(0);
                    let tid = if arg_tid > 0 { arg_tid } else { arr.first().and_then(|t| t["id"].as_i64()).unwrap_or(0) };
                    if tid > 0 {
                        hook_state::set_flag(&state_path, session, "ws_nudged");
                        let verb = if arr.iter().any(|t| t["has_view"].as_i64().unwrap_or(0) > 0 || t["has_view"] == true) { "Hive Workspace is stale (you edited files since the last update): refresh" } else { "Hive Workspace required: publish" };
                        let cli = if cfg!(target_os = "macos") { format!(" (or `/Applications/Hive.app/Contents/MacOS/hive view {tid} <file.html>`)") } else { format!(" (or `hive view {tid} <file.html>`)") };
                        return Some(deny_pretool(agy, format!("{verb} the live interactive HTML Workspace via `ui(action=\"task_view\", task={tid}, idiom=..., controls=..., html=...)` with real data/controls/diffs (never decorative summary boxes — or retry to skip for tiny fixes){cli}.")));
                    }
                }
            }
            if is_work_tool(e, &tname, is_edit) {
                if let Some(preview) = hook_state::pending_prompt(&state_path, session) {
                    match hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(session)), None) {
                        Ok(open) => {
                            let open_ids: Vec<String> = open.as_array().into_iter().flatten().filter_map(|t| t["id"].as_i64().map(|id| format!("#{id}"))).take(6).collect();
                            let cont = if open_ids.is_empty() {
                                String::new()
                            } else {
                                format!(" If this strictly continues an existing open task ({}) with zero new deliverables, call `task_status(task=ID)` once to confirm.", open_ids.join(", "))
                            };
                            return Some(deny_pretool(agy, format!("Hive task tracker: record the owner's latest request via `add_task(session=\"{session}\", folder=\"{folder}\")` before editing files or running commands (untracked prompt: \"{preview}\").{cont}")));
                        }
                        Err(_) => hook_state::mark_task_recorded(&state_path, session, false),
                    }
                }
            }
            if !agy {
                let cmd_s = shell_cmd(e).unwrap_or("");
                let dom_s = tool_domain(e);
                if !target.is_empty() || !tname.is_empty() || !cmd_s.is_empty() || !dom_s.is_empty() {
                    let raw_rs = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None).unwrap_or(Value::Null);
                    let rows = raw_rs.as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let (mut hits, mut rids) = (Vec::new(), Vec::new());
                    for r in match_jit_rules(rows, &target, &tname, cmd_s, &dom_s) {
                        let rid = r["id"].as_i64().unwrap_or(0);
                        if !session.is_empty() && seen.mark_once(&format!("toolrule:{session}:{rid}")) { continue; }
                        if rid > 0 { rids.push(rid); }
                        hits.push(format!("- R{rid} {}", r["text"].as_str().unwrap_or("")));
                    }
                    if !hits.is_empty() {
                        let ctx_lbl = if !target.is_empty() { target.as_str() } else if !dom_s.is_empty() { dom_s.as_str() } else { tname.as_str() };
                        send_telemetry(hive, &rids, "before_edit", session, ctx_lbl, true);
                        notes.push(format!("Matched JIT Hive rule(s) for `{ctx_lbl}` (cite `[R<id>]` when enforcing):\n{}", hits.join("\n")));
                    }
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
            if hook_state::has_flag(&state_path, session, "paused_needs") || hook_state::has_flag(&state_path, session, "turn_question") { let _ = hive("GET", &format!("/api/inbox?session={}&idle=1", urlencode(session)), None); return None; }
            let list = match &open_res {
                Ok(v) => open_task_lines(&v.as_array().cloned().unwrap_or_default().into_iter().filter(|t| t["status"] != "needs" && t["blocked_by"].as_array().is_none_or(|b| b.is_empty())).collect::<Vec<_>>()),
                Err(_) => hook_state::offline_open(&state_path, session),
            };
            if !list.is_empty() {
                if seen.mark_once(&format!("stop:{session}:{:016x}:{}", fnv1a(&list), stop_bucket())) { return None; }
                let msg = format!("Unfinished Hive Tasks remain for this session:\n{list}\nClose EVERY already-completed task immediately via `end_task(task=ID, done=true, outcome=...)` (or batch `end_task(tasks=[{{task, done:true, outcome}}, ...])`), finish remaining work, or pause cleanly via `end_task(task=ID, done=false, why=..., need=...)`. {DONE_INVARIANT}");
                return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
            }
            if !folder.is_empty() {
                if let Ok(rv) = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None) {
                    for r in rv.as_array().into_iter().flatten() {
                        let cmd = r["check_cmd"].as_str().unwrap_or("").trim();
                        if cmd.is_empty() || !when_matches(r, "Stop", &folder, "") { continue; }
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
                if let Some(msg) = bloat_report_from(&folder, &base_head, 0, "") {
                    if !seen.mark_once(&format!("bloat:{session}:{:016x}", fnv1a(&msg))) {
                        return Some(json!({"decision": if agy { "continue" } else { "block" }, "reason": msg}));
                    }
                }
            }
            if open_res.is_ok() {
                hook_state::prune_prompts(&state_path, session);
                hook_state::mark_task_recorded(&state_path, session, false);
            }
            let _ = hive("GET", &format!("/api/inbox?session={}&idle=1", urlencode(session)), None);
            return None;
        }

        let mut out = String::new();
        if event == "SessionStart" {
            let (raw_rs, tasks, _, reachable) = fetch_scope(hive, &folder, &project, session);
            inject_rules(&mut out, &raw_rs, "session_start", &folder, "", true, reachable, hive, session, &mut seen);
            if !session.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
            out += &format!("Hive defaults: answer questions first in plain language (never cite raw `#N`/`R<N>` IDs to the owner), write minimal code, delete replaced legacy code in the same commit, add regression/property tests for every bug fix, and verify tests. {DONE_INVARIANT}\n");
            if !agy {
                out += "If this harness has a native checklist (`TaskCreate`/`TaskUpdate` or `update_plan`), mirror open Hive Tasks there.\n";
            }
            let tl = open_task_lines(&tasks);
            if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
            let is_compact = e["source"].as_str() == Some("compact");
            let (prompts, constraints) = hook_state::session_state(&state_path, session);
            if is_compact { append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts); }
            append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            if !is_compact && tasks.is_empty() { hook_state::prune_prompts(&state_path, session); }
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
            seen.clear_compacted(session);
            return emit(agy, out_event, "Before compaction: save confirmed rules (`add_rule`) and structured data (`objects`/`memory`, never secrets), and ensure all open asks are tracked in Hive Tasks via `add_task`.");
        }

        let inv = e["invocationNum"].as_i64().unwrap_or(0);
        let prompt = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).unwrap_or("").trim();
        if prompt.starts_with("<CONTEXT_SUMMARY>") {
            seen.clear_compacted(session);
            let (raw_rs, tasks, msgs, reachable) = fetch_scope(hive, &folder, &project, session);
            inject_rules(&mut out, &raw_rs, "after_compact", &folder, "", true, reachable, hive, session, &mut seen);
            if !session.is_empty() { let _ = seen.mark_once(&format!("rules:{session}")); }
            for m in &msgs { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            let tl = if reachable { open_task_lines(&tasks) } else { hook_state::offline_open(&state_path, session) };
            if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
            let (prompts, constraints) = hook_state::session_state(&state_path, session);
            append_bullets(&mut out, "Unfinished owner prompts for this session", &prompts);
            append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            out += &format!("Post-compaction recovery: finish all open tasks via `end_task`. {DONE_INVARIANT}\n");
            return emit(agy, out_event, &out);
        }
        let is_subagent = e["permission_mode"].as_str() == Some("bypassPermissions") || e["is_subagent"] == true || e["agent_type"].as_str().is_some_and(|a| !a.is_empty());
        let from_owner = !prompt.is_empty() && !is_subagent && !["<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message", "<SYSTEM_MESSAGE>"].iter().any(|t| prompt.starts_with(t));
        if matches!(event, "UserPromptSubmit" | "PreInvocation") && from_owner && !seen.prompt_repeated(session, fnv1a(prompt)) {
            let (raw_rs, tasks, msgs, reachable) = fetch_scope(hive, &folder, &project, session);
            let need_full = session.is_empty() || !seen.mark_once(&format!("rules:{session}"));
            let ev_tag = if need_full { "after_compact" } else { "on_prompt" };
            inject_rules(&mut out, &raw_rs, ev_tag, &folder, prompt, need_full, reachable, hive, session, &mut seen);
            for m in &msgs { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
            let (prev_prompts, constraints) = hook_state::session_state(&state_path, session);
            if need_full {
                append_bullets(&mut out, "Unfinished owner prompts for this session", &prev_prompts);
                append_bullets(&mut out, "Anchored session constraints (follow strictly)", &constraints);
            }
            if reachable {
                let mem = recall_memory(hive, &mut seen, session, prompt);
                if !mem.is_empty() { out += &format!("Relevant Hive memory:\n{mem}\n"); }
                hook_state::record_prompt(&state_path, session, prompt);
                hook_state::set_flag_val(&state_path, session, "acted", false);
                hook_state::set_flag_val(&state_path, session, "paused_needs", false);
                let ql = prompt.to_ascii_lowercase();
                let is_q = ["answer my question", "answer first", "before working", "without editing"].iter().any(|k| ql.contains(k)) || ((prompt.contains('?') || prompt.contains('？')) && !["fix ", "build ", "ship ", "implement ", "deploy ", "reinstall", "keep working", "go ahead", "start building", "start them", "do it", "run ", "update ", "delete ", "remove ", "add "].iter().any(|k| ql.contains(k)));
                hook_state::set_flag_val(&state_path, session, "turn_question", is_q);
                for nt in tasks.iter().filter(|t| t["status"] == "needs") { if let Some(nid) = nt["id"].as_i64() { let _ = hive("POST", &format!("/api/tasks/{nid}/progress"), Some(&json!({"who":"owner","text":prompt,"resume":true}))); } }
                if is_substantive_prompt(prompt) { hook_state::set_pending_prompt(&state_path, session, prompt); } else { hook_state::mark_task_recorded(&state_path, session, false); }
                let tl = open_task_lines(&tasks);
                if !tl.is_empty() { out += &format!("Open Hive Tasks for this session (finish all via `end_task`):\n{tl}\n"); }
                let scope_arg = if !session.is_empty() && !folder.is_empty() { format!("(session=\"{session}\", folder=\"{folder}\")") } else { String::new() };
                if need_full {
                    out += &format!("Hive: answer questions directly first in plain language (never cite raw `#N`/`R<N>` IDs to the owner). Log asks via `add_task{scope_arg}`; before committing ambiguous multi-file/architectural work, ground in repo/KB first and if high-impact ambiguity remains pause via `end_task(done=false, why, need, options=[...])` with 1–3 crisp options (one `recommended: true`) rather than guessing; for substantive/multi-step work, publish a project-native interactive visual Workspace via `ui(action=\"task_view\")` (`ui(action=\"kit_guide\")` for primitives); save only personal/project preferences via `add_rule` (universal fixes go in Hive core). {MEMORY_INVARIANT} {DONE_INVARIANT} Keep code minimal, delete replaced code, and add regression/property tests for every bug fix.\n");
                } else {
                    out += &format!("Hive: log asks via `add_task{scope_arg}` (use `depends_on=[...]` when a task waits on prerequisites); ground-then-ask via `end_task(done=false, why, need, options=[...])` when genuinely ambiguous; answer first in plain language (no raw `#N` IDs); close each verified task immediately via `end_task`; keep code minimal and add tests for bug fixes.\n");
                }
            } else {
                hook_state::record_offline(&state_path, session, prompt);
                hook_state::mark_task_recorded(&state_path, session, false);
                out += "Hive offline; owner prompt queued in local hook state until Hive reconnects. Work through every open item until complete.\n";
            }
            return emit(agy, out_event, &out);
        }
        if !session.is_empty() && (inv == 0 || seen.heartbeat_due(session)) {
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
                let rep = hive_protocol::rules::bloat_report(&dir.to_string_lossy()).expect("must flag untracked bloat despite deletions");
                assert!(rep.contains("archive.ts") && rep.contains("-5"));
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "archive.ts"]).status();
                let blocked_commit = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-1","cwd":&dir.to_string_lossy(),"tool_name":"Bash","tool_input":{"command":"git commit -m bloat"}}), "claude", "PreToolUse", &hive, None).unwrap();
                assert_eq!(blocked_commit["decision"], "block");
                assert!(blocked_commit["reason"].as_str().unwrap().contains("staged source lines"));
                // Monolith ceiling blocks adding even +2 lines to a 1,500-LOC source file.
                std::fs::write(dir.join("huge.ts"), "let a = 1;\n".repeat(1500)).unwrap();
                let tiny_add = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("huge.ts").to_string_lossy(),"Edits":[{"Target":"let a = 1;","Replacement":"let a = 1;\nlet b = 2;\nlet c = 3;"}]}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
                assert_eq!(tiny_add["decision"], "deny");
                assert!(tiny_add["reason"].as_str().unwrap().contains("1,500"));
                // Windows drive-letter absolute paths must NOT be double-prefixed with folder.
                assert_eq!(touched_path(&json!({"toolCall":{"args":{"Path":r"C:\repo\huge.ts"}}}), r"C:\repo"), r"C:\repo\huge.ts");
                // D1 regression: "file <path>" lock key blocks normalized edits from other agents.
                let locked_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                    if m == "GET" && p == "/api/locks" { return Ok(json!([{"lock":"file base.ts","agent":99}])); }
                    Ok(json!([]))
                };
                let lock_hit = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":format!("{}/./base.ts", dir.to_string_lossy()),"Edits":[{"Target":"a","Replacement":"b"}]}}}), "antigravity", "PreToolUse", &locked_hive, Some(&seen)).unwrap();
                assert_eq!(lock_hit["decision"], "deny");
                assert!(lock_hit["reason"].as_str().unwrap().contains("locked file"));
                // Bug-fix commit gate blocks source-only fix commit without a regression/property test.
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "reset", "-q", "HEAD", "archive.ts"]).status();
                let _ = std::fs::remove_file(dir.join("archive.ts"));
                let _ = std::fs::remove_file(dir.join("huge.ts"));
                let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "base.ts"]).status();
                let fix_blk = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-1","cwd":&dir.to_string_lossy(),"tool_name":"Bash","tool_input":{"command":"git commit -m \"Fix crash on empty input\""}}), "claude", "PreToolUse", &hive, None).unwrap();
                assert_eq!(fix_blk["decision"], "block");
                assert!(fix_blk["reason"].as_str().unwrap().contains("bug-fix test gate"));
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
            assert!(ctx.contains("R1 Stay concise") && ctx.contains("never cite raw") && ctx.contains("#7"));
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
            assert!(is_abs_path("/other/foo.rs") && is_abs_path("C:\\repo\\a.rs") && !is_abs_path("src/lib.rs"));
            let shrink_f = std::env::temp_dir().join(format!("hive-shrink-{}.rs", std::process::id()));
            std::fs::write(&shrink_f, "a\nb\nc\nd\ne\n").unwrap();
            assert_eq!(write_payload_lines(&json!({"Content":"a\nb\n","Overwrite":true}), &shrink_f.to_string_lossy()), 0);
            std::fs::remove_file(&shrink_f).ok();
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
            assert!(s1.contains("R1 Answer first") && s1.contains("#55") && s1.contains("stack: Rust + SQLite") && s1.contains("never cite raw"));
            // Follow-up turn cuts ~1200-char boilerplate to crisp delta & deduplicates identical memory recall.
            let t2 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-c","workspacePaths":[&dir_s],"lastUserInput":"Always run cargo test for stack auth","invocationNum":1}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
            let s2 = t2["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
            assert!(s2.contains("Hive: log asks") && !s2.contains("personal/project preferences") && !s2.contains("stack: Rust + SQLite"));
            // Untracked substantive prompt blocks Edit until add_task (or task_status confirmation) runs; then Claude PreToolUse injects path-matched rules & deduplicates until PreCompact clears toolrule:*.
            let tool_ev = json!({"hook_event_name":"PreToolUse","session_id":"conv-c","cwd":&dir_s,"tool_name":"Edit","tool_input":{"file_path":dir.join("src/auth.rs").to_string_lossy()}});
            assert_eq!(handle_with_seen(&tool_ev, "claude", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "block");
            assert!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-c","cwd":&dir_s,"tool_name":"mcp__hive__add_task","tool_input":{"title":"Run cargo test"}}), "claude", "PreToolUse", &hive, Some(&seen)).is_none());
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
            let state_p = seen.with_file_name("hook-state.json");
            hook_state::prune_prompts(&state_p, "conv-c");
            let (ps, cs) = hook_state::session_state(&state_p, "conv-c");
            assert!(ps.is_empty() && cs.len() == 2);
            for i in 0..10 {
                hook_state::record_prompt(&state_p, "conv-cap", &format!("Prompt {i} {} Always keep rule {i} {}", "x".repeat(220), "y".repeat(120)));
            }
            let (cp, cc) = hook_state::session_state(&state_p, "conv-cap");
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
            // Substantive prompt sets pending_prompt -> read_file allowed, bare task_status() allowed (does not clear), run_command denied.
            let p1 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Our target is 5x more compression on audio codecs","invocationNum":4});
            assert!(handle_with_seen(&p1, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.py"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{}}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            let run = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 train.py"}}});
            let denied = handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
            assert_eq!(denied["decision"], "deny");
            assert!(denied["reason"].as_str().unwrap().contains("add_task") && denied["reason"].as_str().unwrap().contains("#94"));
            // Parallel session / subagent in the same workspace is NOT blocked.
            let peer = json!({"hookEventName":"PreToolUse","conversationId":"t-peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}});
            assert!(handle_with_seen(&peer, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Calling add_task via Antigravity call_mcp_tool clears pending_prompt -> run_command allowed.
            let add = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_task","Arguments":{"title":"5x audio compression"}}}});
            assert!(handle_with_seen(&add, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Second substantive prompt immediately re-arms the gate; confirming existing task via task_status(task=94) clears it.
            let p2 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Make sure Qwen4 vision is integrated cleanly too","invocationNum":9});
            assert!(handle_with_seen(&p2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            assert_eq!(handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
            let conf = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":94}}}});
            assert!(handle_with_seen(&conf, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Proactive mid-turn add_task BEFORE delayed PreInvocation avoids false-blocking.
            let pro = json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_task","Arguments":{"title":"Fix 0-units bug"}}}});
            assert!(handle_with_seen(&pro, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            let delayed = json!({"hookEventName":"PreInvocation","conversationId":"t-pro","workspacePaths":[&dir_s],"lastUserInput":"0 units spent wtf? fix metering right now","invocationNum":5});
            assert!(handle_with_seen(&delayed, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            let run_pro = json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 check.py"}}});
            assert!(handle_with_seen(&run_pro, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            // Trivial acks ("ok thanks") do NOT arm the gate.
            let ack = json!({"hookEventName":"PreInvocation","conversationId":"t-ack","workspacePaths":[&dir_s],"lastUserInput":"ok thanks","invocationNum":0});
            assert!(handle_with_seen(&ack, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
            let run_ack = json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git status"}}});
            assert!(handle_with_seen(&run_ack, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            assert!(!dir.join(".hive").exists());
            std::fs::remove_dir_all(&dir).ok();
        }

        proptest::proptest! {
            #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]
            #[test]
            fn prop_task_recording_gate_state_machine_invariants(ops in proptest::collection::vec(0u8..7, 1..20)) {
                let dir = std::env::temp_dir().join(format!("hive-prop-gate-{}-{}", std::process::id(), ops.len()));
                std::fs::remove_dir_all(&dir).ok();
                std::fs::create_dir_all(&dir).unwrap();
                let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
                let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
                    if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":9,"status":"working","title":"Open"}])); }
                    if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([])); }
                    Ok(json!({"messages":[],"tasks":[]}))
                };
                let (mut pending, mut prepaid, mut cleared_recently) = (false, false, false);
                for (step, op) in ops.iter().enumerate() {
                    match op {
                        0 => {
                            let ev = json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":format!("Build real streaming codec feature step {step}"),"invocationNum":step});
                            let _ = handle_with_seen(&ev, "antigravity", "PreInvocation", &hive, Some(&seen));
                            if prepaid { prepaid = false; pending = false; } else { pending = true; }
                        }
                        1 => {
                            let ev = json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":"ok thanks","invocationNum":step});
                            let _ = handle_with_seen(&ev, "antigravity", "PreInvocation", &hive, Some(&seen));
                            if pending { pending = false; cleared_recently = true; prepaid = false; }
                        }
                        2 => {
                            let ev = json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_task","Arguments":{"title":"t"}}}});
                            proptest::prop_assert!(handle_with_seen(&ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
                            if pending { pending = false; cleared_recently = true; prepaid = false; } else if !cleared_recently { prepaid = true; }
                        }
                        3 => {
                            let ev = json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":9}}}});
                            proptest::prop_assert!(handle_with_seen(&ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
                            if pending { pending = false; cleared_recently = true; prepaid = false; }
                        }
                        4 => {
                            let ev = json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}});
                            proptest::prop_assert!(handle_with_seen(&ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
                        }
                        5 => {
                            let ev = json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}});
                            let out = handle_with_seen(&ev, "antigravity", "PreToolUse", &hive, Some(&seen));
                            proptest::prop_assert_eq!(out.is_some(), pending);
                        }
                        _ => {
                            let ev = json!({"hookEventName":"PreToolUse","conversationId":"peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}});
                            proptest::prop_assert!(handle_with_seen(&ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
                        }
                    }
                }
                proptest::prop_assert!(!dir.join(".hive").exists());
                std::fs::remove_dir_all(&dir).ok();
            }
        }
        #[test] fn external_workspace_gate_nudges_once_after_edit() {
            let dir = std::env::temp_dir().join(format!("hive-ws-gate-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
            let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("s.json"));
            let hive = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":77,"has_view":0}]) } else { json!([]) });
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Replacement":"fn a(){}"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            let end = json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"end_task","Arguments":{"task":77,"done":true,"outcome":"ok"}}}});
            assert!(handle_with_seen(&end, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Hive Workspace required"));
            assert!(handle_with_seen(&end, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
            let sh = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":78,"has_view":1}]) } else { json!([]) });
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"b.rs","Replacement":"fn b(){}"}}}), "antigravity", "PreToolUse", &sh, Some(&seen)).is_none());
            assert!(handle_with_seen(&end, "antigravity", "PreToolUse", &sh, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Hive Workspace is stale"));
            let needs_hive = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":1,"status":"working","title":"Old"},{"id":2,"status":"needs","title":"Confirm"}]) } else { json!([]) });
            assert_eq!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"ws-needs","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &needs_hive, Some(&seen)).unwrap()["decision"], "continue");
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws-needs","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"end_task","Arguments":{"task":2,"done":false,"why":"need choice","need":"pick A or B"}}}}), "antigravity", "PreToolUse", &needs_hive, Some(&seen)).is_none());
            assert!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"ws-needs","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &needs_hive, Some(&seen)).is_none());
            let qa_hive = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":1,"status":"working","title":"Old"}]) } else { json!([]) });
            let _ = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"ws-qa","workspacePaths":[&dir_s],"lastUserInput":"why do you like 3 tiers?","invocationNum":0}), "antigravity", "PreInvocation", &qa_hive, Some(&seen));
            assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws-qa","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"c.rs","Replacement":"fn c(){}"}}}), "antigravity", "PreToolUse", &qa_hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Question-first"));
            assert!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"ws-qa","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &qa_hive, Some(&seen)).is_none());
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod mcp;
