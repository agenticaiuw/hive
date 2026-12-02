//! Shared AI harness integration: connect (Claude/Codex/Antigravity), lifecycle hooks, stdio MCP server, and transcript mirroring.

pub mod connect {
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    const CLAUDE_EVENTS: &[&str] = &[
        "SessionStart",
        "UserPromptSubmit",
        "PostToolUse",
        "PreCompact",
    ];

    fn home() -> Result<PathBuf, String> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .ok_or("Could not determine home directory.".into())
    }
    fn hive_bin() -> String {
        #[cfg(target_os = "macos")]
        if Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() {
            return "/Applications/Hive.app/Contents/MacOS/hive".into();
        }
        std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "hive".into())
    }

    pub fn run(target: &str) -> Result<String, String> {
        connect_in(&home()?, &hive_bin(), target)
    }

    fn connect_in(home: &Path, bin: &str, target: &str) -> Result<String, String> {
        let target = target.trim().to_ascii_lowercase();
        let targets = match target.as_str() {
            "" | "all" => vec!["claude", "codex", "gemini", "antigravity", "t3"],
            "claude" | "codex" | "gemini" | "antigravity" | "t3" => vec![target.as_str()],
            other => {
                return Err(format!(
                "Unknown harness '{other}'. Use: claude | codex | gemini | antigravity | t3 | all"
            ))
            }
        };
        let mut lines = Vec::new();
        for t in targets {
            match t {
                "claude" => {
                    let p = home.join(".claude/settings.json");
                    wire_claude(&p, bin)?;
                    wire_mcp(&home.join(".claude.json"), bin)?;
                    lines.push(format!("Claude Code: wired MCP + hooks in {}", p.display()));
                }
                "codex" => {
                    let p = home.join(".codex/config.toml");
                    wire_codex(&p, bin)?;
                    lines.push(format!(
                        "Codex: wired [mcp_servers.hive] in {}",
                        p.display()
                    ));
                }
                "gemini" => {
                    wire_mcp(&home.join(".gemini/settings.json"), bin)?;
                    lines.push("Gemini CLI connected.".into());
                }
                "t3" => {
                    let root = home.join(".t3/userdata/providers/antigravity");
                    let mut n = 0;
                    if root.exists() {
                        for e in std::fs::read_dir(root).map_err(|e| e.to_string())? {
                            let p = e.map_err(|e| e.to_string())?.path();
                            if p.is_dir() {
                                wire_mcp(&p.join("config/mcp_config.json"), bin)?;
                                n += 1;
                            }
                        }
                    }
                    lines.push(format!("T3 Code: connected {n} provider(s)."));
                }
                "antigravity" => {
                    let p = home.join(".gemini/antigravity/mcp_config.json");
                    wire_mcp(&p, bin)?;
                    lines.push(format!(
                        "Antigravity: wired mcpServers.hive in {}",
                        p.display()
                    ));
                }
                _ => {}
            }
        }
        Ok(lines.join("\n"))
    }

    fn read_json(p: &Path) -> Result<Value, String> {
        if !p.exists() {
            return Ok(json!({}));
        }
        let raw = std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?;
        if raw.trim().is_empty() {
            return Ok(json!({}));
        }
        let v: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("invalid JSON in {}: {e}", p.display()))?;
        if v.is_object() {
            Ok(v)
        } else {
            Err(format!("expected JSON object in {}", p.display()))
        }
    }
    fn write_json(p: &Path, v: &Value) -> Result<(), String> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(
            p,
            serde_json::to_string_pretty(v).map_err(|e| e.to_string())? + "\n",
        )
        .map_err(|e| format!("write {}: {e}", p.display()))
    }
    fn wire_mcp(p: &Path, bin: &str) -> Result<(), String> {
        let mut doc = read_json(p)?;
        if !doc["mcpServers"].is_object() {
            doc["mcpServers"] = json!({});
        }
        doc["mcpServers"]["hive"] = json!({ "command": bin, "args": ["mcp"] });
        write_json(p, &doc)
    }
    fn wire_claude(p: &Path, bin: &str) -> Result<(), String> {
        let mut doc = read_json(p)?;
        if !doc["mcpServers"].is_object() {
            doc["mcpServers"] = json!({});
        }
        doc["mcpServers"]["hive"] = json!({ "command": bin, "args": ["mcp"] });
        if !doc["hooks"].is_object() {
            doc["hooks"] = json!({});
        }
        let cmd = format!("\"{bin}\" hook");
        for ev in CLAUDE_EVENTS {
            if !doc["hooks"][*ev].is_array() {
                doc["hooks"][*ev] = json!([]);
            }
            let arr = doc["hooks"][*ev].as_array_mut().unwrap();
            if !arr.iter().any(|e| {
                e["hooks"].as_array().into_iter().flatten().any(|h| {
                    h["command"]
                        .as_str()
                        .is_some_and(|c| c.contains("hive") && c.contains("hook"))
                })
            }) {
                arr.push(json!({ "hooks": [{ "type": "command", "command": cmd }] }));
            }
        }
        write_json(p, &doc)
    }
    fn wire_codex(p: &Path, bin: &str) -> Result<(), String> {
        let src = if p.exists() {
            std::fs::read_to_string(p).map_err(|e| e.to_string())?
        } else {
            String::new()
        };
        let block = format!(
            "[mcp_servers.hive]\ncommand = \"{}\"\nargs = [\"mcp\"]\n",
            bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let (lines, mut out, mut i, mut rep) =
            (src.lines().collect::<Vec<_>>(), Vec::new(), 0, false);
        while i < lines.len() {
            if lines[i].trim() == "[mcp_servers.hive]" {
                rep = true;
                out.push(block.trim_end());
                i += 1;
                while i < lines.len() && !lines[i].trim_start().starts_with('[') {
                    i += 1;
                }
            } else {
                out.push(lines[i]);
                i += 1;
            }
        }
        let mut text = out.join("\n");
        if !rep {
            if !text.is_empty() {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push('\n');
            }
            text.push_str(&block);
        } else if !text.ends_with('\n') {
            text.push('\n');
        }
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, text).map_err(|e| format!("write {}: {e}", p.display()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn connects_claude_codex_and_antigravity_idempotently() {
            let dir = std::env::temp_dir().join(format!("hive-connect-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(dir.join(".codex")).unwrap();
            std::fs::write(
                dir.join(".codex/config.toml"),
                "model = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other\"\n",
            )
            .unwrap();
            std::fs::create_dir_all(dir.join(".claude")).unwrap();
            std::fs::write(dir.join(".claude/settings.json"), r#"{"theme":"dark"}"#).unwrap();
            std::fs::create_dir_all(dir.join(".t3/userdata/providers/antigravity/example/config"))
                .unwrap();
            std::fs::write(
                dir.join(".t3/userdata/providers/antigravity/example/config/mcp_config.json"),
                r#"{"mcpServers":{"other":{"command":"other"}}}"#,
            )
            .unwrap();
            connect_in(&dir, "/Applications/Hive.app/Contents/MacOS/hive", "all").unwrap();
            connect_in(&dir, "/Applications/Hive.app/Contents/MacOS/hive", "all").unwrap();
            let claude: Value = serde_json::from_str(
                &std::fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(claude["theme"], "dark");
            assert_eq!(claude["mcpServers"]["hive"]["args"], json!(["mcp"]));
            for ev in CLAUDE_EVENTS {
                assert_eq!(
                    claude["hooks"][*ev].as_array().unwrap().len(),
                    1,
                    "event {ev}"
                );
            }
            let codex = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
            assert!(
                codex.contains("model = \"gpt-5\"")
                    && codex.contains("[mcp_servers.other]")
                    && codex.matches("[mcp_servers.hive]").count() == 1
            );
            let ag: Value = serde_json::from_str(
                &std::fs::read_to_string(dir.join(".gemini/antigravity/mcp_config.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                ag["mcpServers"]["hive"]["command"],
                "/Applications/Hive.app/Contents/MacOS/hive"
            );
            for path in [
                ".claude.json",
                ".gemini/settings.json",
                ".t3/userdata/providers/antigravity/example/config/mcp_config.json",
            ] {
                let config: Value =
                    serde_json::from_str(&std::fs::read_to_string(dir.join(path)).unwrap())
                        .unwrap();
                assert_eq!(config["mcpServers"]["hive"]["args"], json!(["mcp"]));
                if path.starts_with(".t3") {
                    assert_eq!(config["mcpServers"]["other"]["command"], "other");
                }
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod hook {
    use super::mcp::{call, rules, Hive};
    use hive_protocol::transcript::parse_conversation as conversation;
    use serde_json::{json, Value};
    use std::io::Read;
    use std::path::{Path, PathBuf};

    pub fn run() {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).ok();
        let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        let hive = |m: &str, p: &str, b: Option<&Value>| {
            call(m, p, b, if p.ends_with("wait=1") { 180 } else { 15 })
        };
        if let Some(reply) =
            handle_with_seen(&e, &hive, Some(&hive_protocol::conf_path("hook-seen")))
        {
            println!("{reply}");
        }
    }

    fn urlencode(v: &str) -> String {
        v.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect()
    }
    fn fnv1a(s: &str) -> u64 {
        s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        })
    }
    fn session_id(e: &Value) -> &str {
        [
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
        ]
        .iter()
        .find_map(|k| e[*k].as_str())
        .unwrap_or("")
    }

    fn harness(e: &Value, tp: &str) -> &'static str {
        let (ev, tp) = (
            e["hook_event_name"]
                .as_str()
                .or(e["event"].as_str())
                .unwrap_or(""),
            tp.to_ascii_lowercase(),
        );
        if tp.contains("antigravity")
            || ev == "PreInvocation"
            || e["conversation_id"].is_string()
            || e["conversationId"].is_string()
        {
            "antigravity"
        } else if tp.contains(".codex") || e["codex_session_id"].is_string() {
            "codex"
        } else {
            "claude"
        }
    }

    fn already_seen(path: &Path, key: &str) -> bool {
        let mut list: Vec<String> = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if list.iter().any(|k| k == key) {
            return true;
        }
        list.push(key.into());
        if list.len() > 64 {
            list.drain(0..list.len() - 64);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        if let Ok(b) = serde_json::to_vec(&list) {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                std::fs::rename(&tmp, path).ok();
            }
        }
        false
    }

    fn handle_with_seen(e: &Value, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
        let (session, event, folder) = (
            session_id(e),
            e["hook_event_name"]
                .as_str()
                .or(e["event"].as_str())
                .unwrap_or(""),
            e["cwd"].as_str().or(e["workspace"].as_str()).unwrap_or(""),
        );
        let mut out = String::new();
        if event == "SessionStart" {
            if let Ok(r) = hive(
                "GET",
                &format!(
                    "/api/rules?folder={}&node={}",
                    urlencode(folder),
                    crate::os::KIND
                ),
                None,
            ) {
                let rs = rules(&r);
                if !rs.is_empty() {
                    out += &format!("The owner's Hive rules here (follow every one):\n{rs}\n");
                }
            }
            if let Ok(m) = hive("GET", "/api/memory?tier=profile", None) {
                let keys: Vec<&str> = m["profile"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["key"].as_str())
                    .take(25)
                    .collect();
                if !keys.is_empty() {
                    out += &format!(
                        "Hive Tier 1 profile keys available via `memory` MCP tool: {}.\n",
                        keys.join(", ")
                    );
                }
            }
        } else if event == "PreCompact" {
            out += "Before compaction: save newly confirmed owner preferences as a rule (`add_rule`) and facts/contacts/playbooks via `memory` (never secrets). Keep raw transcripts local.\n";
        } else {
            let prompt = e["prompt"].as_str().unwrap_or("").trim();
            let from_owner = !prompt.is_empty()
                && ![
                    "<task-notification>",
                    "<side-sessions-event>",
                    "<ci-monitor-event>",
                    "<cross-session-message",
                    "<SYSTEM_MESSAGE>",
                ]
                .iter()
                .any(|t| prompt.starts_with(t));
            let is_prompt = matches!(event, "UserPromptSubmit" | "PreInvocation");
            if is_prompt
                && from_owner
                && !seen_file
                    .is_some_and(|p| already_seen(p, &format!("{session}:{:016x}", fnv1a(prompt))))
            {
                if let Ok(r) = hive("POST", "/api/requests?wait=1", Some(&request(e))) {
                    out += &format!("Hive (the owner's orchestrator) saved this prompt as request #{id}. It says: {}\nUse Hive MCP tools: `add_task` (request {id}) for new work, `add_rule` (scope \"folder:{folder}\" or \"\" only if universal) for standing instructions, `memory` for shared profile/contacts/playbooks.\n", r["reply"].as_str().unwrap_or(""), id = r["id"]);
                    let rs = rules(&r["rules"]);
                    if !rs.is_empty() {
                        out += &format!("The owner's rules here (follow every one):\n{rs}\n");
                    }
                }
            }
            if !session.is_empty() {
                if let Ok(r) = hive(
                    "GET",
                    &format!("/api/inbox?session={}", urlencode(session)),
                    None,
                ) {
                    for m in r["messages"].as_array().into_iter().flatten() {
                        out += &format!("Message: {}\n", m["text"].as_str().unwrap_or(""));
                    }
                    if is_prompt {
                        let tasks: Vec<String> = r["tasks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|t| {
                                format!(
                                    "- #{} [{}] {}",
                                    t["id"],
                                    t["status"].as_str().unwrap_or(""),
                                    t["title"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        if !tasks.is_empty() {
                            out += &format!(
                                "Your tasks in Hive:\n{}\nCall end_task when one ends.\n",
                                tasks.join("\n")
                            );
                        }
                    }
                }
            }
        }
        (!out.is_empty()).then(|| json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": out.trim_end() } }))
    }

    fn resolve_transcript_path(event: &Value, session: &str) -> Option<PathBuf> {
        if let Some(p) = event["transcript_path"]
            .as_str()
            .or(event["transcriptPath"].as_str())
            .filter(|s| !s.is_empty())
        {
            let pb = PathBuf::from(p);
            if pb.exists() {
                return Some(pb);
            }
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        if session.is_empty() {
            return None;
        }
        let agy = home
            .join(".gemini/antigravity/brain")
            .join(session)
            .join(".system_generated/logs/transcript.jsonl");
        if agy.exists() {
            return Some(agy);
        }
        let codex = std::env::var("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join(".codex"))
            .join("sessions");
        find_jsonl(&codex, session, 4)
            .or_else(|| find_jsonl(&home.join(".claude/projects"), session, 3))
    }

    fn find_jsonl(dir: &Path, needle: &str, depth: usize) -> Option<PathBuf> {
        if depth == 0 || needle.is_empty() {
            return None;
        }
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if entry.file_name() != "subagents" {
                    if let Some(f) = find_jsonl(&path, needle, depth - 1) {
                        return Some(f);
                    }
                }
            } else if path.extension().is_some_and(|e| e == "jsonl")
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(needle))
            {
                return Some(path);
            }
        }
        None
    }

    fn request(event: &Value) -> Value {
        let (session, folder) = (
            session_id(event),
            event["cwd"]
                .as_str()
                .or(event["workspace"].as_str())
                .unwrap_or(""),
        );
        let resolved = resolve_transcript_path(event, session);
        let kind = harness(
            event,
            &resolved
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let mut ctx = json!({ "folder": folder, "session": session, "harness": kind });
        match resolved
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|raw| conversation(&raw))
            .filter(|c| c.as_array().is_some_and(|a| !a.is_empty()))
        {
            Some(conv) => ctx["conversation"] = conv,
            None => ctx["conversation_unavailable"] = json!(true),
        }
        json!({ "text": event["prompt"], "node": crate::os::KIND, "agent": format!("{kind}:{session}"), "context": ctx })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        #[test]
        fn parses_antigravity_and_codex_transcripts_and_deduplicates_turns() {
            let agy_raw = [
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nold prompt\n</USER_REQUEST>"}),
            json!({"type":"CHECKPOINT","content":"Compacted summary: building AXUIElement"}),
            json!({"type":"SYSTEM_MESSAGE","content":"Hive saved this prompt as request #99"}),
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nyes build these\n</USER_REQUEST>\n<ADDITIONAL_METADATA>time</ADDITIONAL_METADATA>"}),
            json!({"type":"PLANNER_RESPONSE","thinking":"private","tool_calls":[{"name":"read_file"}]}),
            json!({"type":"PLANNER_RESPONSE","content":"Built AXUIElement support."}),
        ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
            let agy = conversation(&agy_raw);
            let arr = agy.as_array().unwrap();
            assert_eq!(arr.len(), 3);
            assert!(arr[0]["content"]
                .as_str()
                .unwrap()
                .contains("Compacted summary"));
            assert_eq!(arr[1]["content"], "yes build these");
            assert_eq!(arr[2]["content"], "Built AXUIElement support.");
            assert!(!agy.to_string().contains("request #99"));

            let seen =
                std::env::temp_dir().join(format!("hive-hook-dedup-{}.json", std::process::id()));
            std::fs::remove_file(&seen).ok();
            let posts = AtomicUsize::new(0);
            let hive = |method: &str, path: &str, _b: Option<&Value>| -> Result<Value, String> {
                if method == "POST" && path.starts_with("/api/requests") {
                    posts.fetch_add(1, Ordering::SeqCst);
                    return Ok(json!({"id": 77, "reply": "Got it", "rules": []}));
                }
                Ok(json!({"messages": [], "tasks": []}))
            };
            let ev = json!({"hook_event_name":"PreInvocation","conversation_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
            assert!(handle_with_seen(&ev, &hive, Some(&seen)).is_some());
            assert!(handle_with_seen(&ev, &hive, Some(&seen)).is_none());
            assert_eq!(posts.load(Ordering::SeqCst), 1);
            std::fs::remove_file(&seen).ok();
        }
    }
}

pub mod mcp {
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    const INSTRUCTIONS: &str = "Use Hive MCP tools: add_task before new work, end_task when done, add_rule for standing instructions, get_rules on start, memory for profile/contacts/playbooks (never secrets), hand_off for Hive agents on other devices (include task for follow-ups), task_status(request|task) for replies.";

    pub fn call(
        method: &str,
        path: &str,
        body: Option<&Value>,
        secs: u64,
    ) -> Result<Value, String> {
        let c = crate::tailnet::load()
            .ok_or("This computer hasn't joined a Hive yet: open the Hive app.")?;
        match hive_protocol::call(&c, method, path, body, secs)
            .map_err(|e| format!("Couldn't reach Hive: {e}"))?
        {
            (200, v) => Ok(v),
            (_, v) => Err(v["error"].as_str().unwrap_or("Hive refused").to_string()),
        }
    }

    pub fn rules(rows: &Value) -> String {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for x in rows
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["code"].is_null() || x["code"].as_str().is_some_and(|c| c.is_empty()))
        {
            let sc = x["scope"].as_str().unwrap_or("").trim();
            let label = if sc.is_empty() { "global" } else { sc }.to_string();
            let line = format!("- R{} {}", x["id"], x["text"].as_str().unwrap_or(""));
            if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) {
                list.push(line);
            } else {
                groups.push((label, vec![line]));
            }
        }
        if groups.len() <= 1 {
            return groups
                .into_iter()
                .flat_map(|(_, ls)| ls)
                .collect::<Vec<_>>()
                .join("\n");
        }
        groups
            .into_iter()
            .map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n")))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn ask(
        hive: Hive,
        text: &str,
        folder: &str,
        agent: Option<&str>,
        wait: bool,
    ) -> Result<Value, String> {
        let mut body =
            json!({ "text": text, "node": crate::os::KIND, "context": { "folder": folder } });
        if let Some(a) = agent {
            body["agent"] = json!(a);
        }
        hive(
            "POST",
            if wait {
                "/api/requests?wait=1"
            } else {
                "/api/requests"
            },
            Some(&body),
        )
    }

    fn tools() -> Vec<Value> {
        vec![
            tool(
                "add_task",
                "Save new work from the owner as a Hive task.",
                json!({ "title": s("Title"), "quote": s("Owner's words"), "request": n("Request id") }),
                &["title", "quote"],
            ),
            tool(
                "hand_off",
                "Hand work to Hive's orchestrator/agents (other devices or follow-up to task).",
                json!({ "request": s("What to do"), "task": n("Existing task id"), "context": s("Context") }),
                &["request"],
            ),
            tool(
                "end_task",
                "Finish a Hive task (done+outcome or not done+why+need).",
                json!({ "task": n("Task id"), "done": {"type":"boolean"}, "outcome": s("Outcome"), "why": s("Why stopped"), "need": s("Owner action needed") }),
                &["task", "done"],
            ),
            tool(
                "task_status",
                "Inspect a task, request reply, or all open tasks.",
                json!({ "task": n("Task id"), "request": n("Request id") }),
                &[],
            ),
            tool(
                "add_rule",
                "Save a standing rule (scope: project:/folder:/node:/site:/app: or \"\").",
                json!({ "scope": s("Scope"), "rule": s("Rule"), "quote": s("Quote"), "replaces": n("Rule id to replace") }),
                &["scope", "rule", "quote"],
            ),
            tool(
                "get_rules",
                "Get applicable owner rules for a folder.",
                json!({ "folder": s("Folder") }),
                &[],
            ),
            tool(
                "memory",
                "Read/write shared 3-tier memory (profile/contacts/playbooks, never secrets).",
                json!({ "action": s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"), "tier": s("profile|contact|playbook"), "query": s("Query"), "key": s("Key"), "value": s("Value"), "id": n("Id"), "name": s("Name"), "relation": s("Relation"), "email": s("Email"), "phone": s("Phone"), "org": s("Org"), "notes": s("Notes"), "host": s("Host"), "title": s("Title"), "steps": s("Steps"), "selectors": s("Selectors"), "ok": {"type":"boolean"} }),
                &["action"],
            ),
        ]
    }

    pub struct Session {
        pub name: String,
        pub folder: String,
    }
    impl Session {
        fn new(client: &str, folder: String) -> Session {
            let client: String = client
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            Session {
                name: format!(
                    "{}:{}-{at}",
                    if client.is_empty() { "agent" } else { &client },
                    std::process::id()
                ),
                folder,
            }
        }
    }

    pub type Hive<'a> = &'a dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String>;

    fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<String, String> {
        let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
        let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
        match name {
            "add_task" => {
                let req = match a["request"].as_i64() {
                    Some(r) => r,
                    None => ask(hive, &text("quote"), &me.folder, Some(&me.name), false)?["id"]
                        .as_i64()
                        .ok_or("Hive didn't save the request")?,
                };
                let t = hive(
                    "POST",
                    "/api/tasks",
                    Some(
                        &json!({ "request": req, "title": text("title"), "quote": text("quote"), "nodes": [crate::os::KIND] }),
                    ),
                )?;
                Ok(format!(
                    "Task #{} is saved in Hive, and it's yours. When it ends, call end_task.",
                    t["id"]
                ))
            }
            "hand_off" => {
                let ctx = text("context");
                let words = if ctx.trim().is_empty() {
                    text("request")
                } else {
                    format!("{}\n\nContext: {ctx}", text("request"))
                };
                if words.trim().is_empty() {
                    return Err("Say what Hive should do.".into());
                }
                let target = match a.get("task") {
                    Some(v) => format!(
                        "Message Hive task #{}: ",
                        v.as_i64()
                            .filter(|n| *n > 0)
                            .ok_or("give task as a positive number")?
                    ),
                    None => String::new(),
                };
                let r = hive(
                    "POST",
                    "/api/requests?wait=1",
                    Some(
                        &json!({"text": format!("External agent {} sends on the owner's behalf: {target}{words}", me.name), "node": crate::os::KIND, "context": {"folder": me.folder, "external_agent": me.name, "target_task": a["task"]}}),
                    ),
                )?;
                let tasks: Vec<String> = r["tasks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| {
                        format!(
                            "- #{} [{}] {}",
                            t["id"],
                            t["status"].as_str().unwrap_or(""),
                            t["title"].as_str().unwrap_or("")
                        )
                    })
                    .collect();
                let mut out = format!(
                    "Hive has it as request #{}. Its orchestrator says: {}",
                    r["id"],
                    r["reply"].as_str().unwrap_or("(still planning)")
                );
                if !tasks.is_empty() {
                    out += &format!("\nTasks:\n{}", tasks.join("\n"));
                }
                Ok(out
                    + &format!(
                        "\nFollow it with task_status (request {}, or a task's id).",
                        r["id"]
                    ))
            }
            "end_task" => {
                hive(
                    "POST",
                    &format!("/api/tasks/{}/end", id("task")?),
                    Some(
                        &json!({ "done": a["done"] == true, "outcome": text("outcome"), "why": text("why"), "need": text("need") }),
                    ),
                )?;
                Ok("Recorded in Hive.".into())
            }
            "task_status" => {
                let line = |t: &Value| {
                    format!(
                        "#{} [{}] {}",
                        t["id"],
                        t["status"].as_str().unwrap_or(""),
                        t["title"].as_str().unwrap_or("")
                    )
                };
                let Some(task) = a["task"].as_i64() else {
                    if let Some(req) = a["request"].as_i64() {
                        return Ok(hive("GET", &format!("/api/requests/{req}"), None)?.to_string());
                    }
                    let open: Vec<String> = hive("GET", "/api/state", None)?["tasks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(line)
                        .collect();
                    return Ok(if open.is_empty() {
                        "The owner has no open tasks.".into()
                    } else {
                        open.join("\n")
                    });
                };
                let r = hive("GET", &format!("/api/tasks/{task}"), None)?;
                let t = &r["task"];
                if t.is_null() {
                    return Err(format!("There's no task #{task}."));
                }
                let mut out = line(t);
                for (k, lbl) in [
                    ("outcome", "Outcome"),
                    ("why", "Why it stopped"),
                    ("need", "Needs from the owner"),
                ] {
                    if let Some(v) = t[k].as_str().filter(|v| !v.is_empty()) {
                        out += &format!("\n{lbl}: {v}");
                    }
                }
                let log = r["log"].as_array().cloned().unwrap_or_default();
                for l in &log[log.len().saturating_sub(10)..] {
                    out += &format!(
                        "\n{}: {}",
                        l["who"].as_str().unwrap_or(""),
                        l["text"]
                            .as_str()
                            .unwrap_or("")
                            .chars()
                            .take(500)
                            .collect::<String>()
                    );
                }
                Ok(out)
            }
            "add_rule" => {
                let mut body =
                    json!({ "scope": text("scope"), "text": text("rule"), "quote": text("quote") });
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) {
                    body["replaces"] = json!(rep);
                }
                let r = hive("POST", "/api/rules", Some(&body))?;
                Ok(format!(
                    "Rule R{} is saved; every agent follows it now.",
                    r["id"]
                ))
            }
            "get_rules" => {
                let folder = Some(text("folder"))
                    .filter(|f| !f.is_empty())
                    .unwrap_or(me.folder.clone());
                let q: String = folder
                    .bytes()
                    .map(|b| {
                        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                            (b as char).to_string()
                        } else {
                            format!("%{b:02X}")
                        }
                    })
                    .collect();
                let r = rules(&hive(
                    "GET",
                    &format!("/api/rules?folder={q}&node={}", crate::os::KIND),
                    None,
                )?);
                Ok(if r.is_empty() {
                    "The owner has no rules for here.".into()
                } else {
                    format!("The owner's rules here (follow every one):\n{r}")
                })
            }
            "memory" => Ok(
                serde_json::to_string(&hive("POST", "/api/memory", Some(a))?).unwrap_or_default(),
            ),
            _ => Err(format!("Hive has no tool {name}")),
        }
    }

    pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
        if me.is_none() {
            let client = m["params"]["clientInfo"]["name"]
                .as_str()
                .or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
            if client.is_some() || m["method"] == "tools/call" {
                *me = Some(Session::new(client.unwrap_or(""), folder.into()));
            }
        }
        hive_protocol::mcp::answer(m, INSTRUCTIONS, tools, |name, a| {
            match run(name, a, me.as_ref().expect("named above"), hive) {
                Ok(t) => (true, t, vec![]),
                Err(e) => (false, e, vec![]),
            }
        })
    }

    pub fn serve() {
        let folder = std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let hive = |m: &str, p: &str, b: Option<&Value>| {
            call(m, p, b, if p.ends_with("wait=1") { 180 } else { 30 })
        };
        let (mut me, mut out) = (None, std::io::stdout().lock());
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(m) => handle(&m, &mut me, &folder, &hive),
                Err(e) => Some(
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("not JSON: {e}") } }),
                ),
            };
            if let Some(r) = reply {
                if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                    return;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::RefCell;
        #[test]
        fn tools_call_the_servers_api() {
            let calls = RefCell::new(Vec::new());
            let hive = |method: &str, path: &str, body: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push((
                    format!("{method} {path}"),
                    body.cloned().unwrap_or(Value::Null),
                ));
                Ok(match path {
                    "/api/requests" => json!({ "id": 7 }),
                    "/api/requests?wait=1" => {
                        json!({ "id": 8, "reply": "Your phone will do it.", "tasks": [{ "id": 13, "status": "working", "title": "Book it" }] })
                    }
                    "/api/requests/8" => {
                        json!({"request":{"id":8,"reply":"Your phone will do it."},"tasks":[{"id":13,"status":"done","outcome":"Booked"}]})
                    }
                    "/api/state" => {
                        json!({ "tasks": [{ "id": 13, "request_id": 8, "status": "working", "title": "Book it" }, { "id": 12, "request_id": 7, "status": "needs", "title": "Fix it" }] })
                    }
                    "/api/tasks" => json!({ "id": 12 }),
                    "/api/tasks/12" => {
                        json!({ "task": { "id": 12, "status": "needs", "title": "Fix it", "why": "no key", "need": "add one" }, "log": [{ "who": "owner", "text": "use the old one" }] })
                    }
                    p if p.starts_with("/api/rules?") => {
                        json!([{ "id": 3, "text": "Use tabs", "code": null }, { "id": 4, "text": "x", "code": "js" }])
                    }
                    "/api/tasks/12/end" => json!({ "ok": true }),
                    "/api/memory" => {
                        json!({ "results": [{ "tier": "profile", "key": "school", "value": "UW Madison" }] })
                    }
                    _ => return Err("Hive refused".into()),
                })
            };
            let mut me = None;
            let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
            let init = send(
                json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "Codex MCP" } } }),
            );
            assert!(init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("add_task"));
            let names: Vec<Value> = send(json!({ "id": 2, "method": "tools/list" }))["result"]
                ["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].clone())
                .collect();
            assert_eq!(
                names,
                [
                    "add_task",
                    "hand_off",
                    "end_task",
                    "task_status",
                    "add_rule",
                    "get_rules",
                    "memory"
                ]
            );
            let tool = |send: &mut dyn FnMut(Value) -> Value, name: &str, a: Value| {
                let r = send(
                    json!({ "id": 3, "method": "tools/call", "params": { "name": name, "arguments": a } }),
                );
                (
                    r["result"]["isError"] == true,
                    r["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                )
            };
            assert_eq!(
                tool(
                    &mut send,
                    "add_task",
                    json!({ "title": "Fix it", "quote": "fix the build" })
                ),
                (
                    false,
                    "Task #12 is saved in Hive, and it's yours. When it ends, call end_task."
                        .into()
                )
            );
            tool(
                &mut send,
                "add_task",
                json!({ "title": "Fix it", "quote": "fix the build", "request": 5 }),
            );
            assert_eq!(tool(&mut send, "task_status", json!({ "task": 12 })).1, "#12 [needs] Fix it\nWhy it stopped: no key\nNeeds from the owner: add one\nowner: use the old one");
            assert_eq!(
                tool(
                    &mut send,
                    "end_task",
                    json!({ "task": 12, "done": true, "outcome": "fixed" })
                ),
                (false, "Recorded in Hive.".into())
            );
            assert!(tool(&mut send, "end_task", json!({ "done": true })).0);
            assert_eq!(
                tool(&mut send, "get_rules", json!({})).1,
                "The owner's rules here (follow every one):\n- R3 Use tabs"
            );
            assert_eq!(tool(&mut send, "hand_off", json!({ "request": "book the table on my phone", "context": "for 4 at 7pm" })),
            (false, "Hive has it as request #8. Its orchestrator says: Your phone will do it.\nTasks:\n- #13 [working] Book it\nFollow it with task_status (request 8, or a task's id).".into()));
            assert!(tool(&mut send, "task_status", json!({ "request": 8 }))
                .1
                .contains("Booked"));
            assert_eq!(
                tool(
                    &mut send,
                    "add_rule",
                    json!({ "scope": "", "rule": "r", "quote": "q" })
                ),
                (true, "Hive refused".into())
            );
            assert!(tool(
                &mut send,
                "memory",
                json!({ "action": "search", "query": "Madison" })
            )
            .1
            .contains("UW Madison"));
            let calls = calls.into_inner();
            let session = calls[0].1["agent"].as_str().unwrap();
            assert!(session.starts_with("codex-mcp:"), "{session}");
            assert_eq!(
                (calls[0].0.as_str(), &calls[0].1["context"]["folder"]),
                ("POST /api/requests", &json!("/work/my app"))
            );
            assert_eq!(calls[1].1["request"], 7);
            assert_eq!(
                (calls[2].0.as_str(), &calls[2].1["request"]),
                ("POST /api/tasks", &json!(5))
            );
            assert_eq!(
                (calls[4].0.as_str(), &calls[4].1),
                (
                    "POST /api/tasks/12/end",
                    &json!({ "done": true, "outcome": "fixed", "why": "", "need": "" })
                )
            );
            assert_eq!(
                calls[5].0,
                format!(
                    "GET /api/rules?folder=/work/my%20app&node={}",
                    crate::os::KIND
                )
            );
            assert_eq!(calls[6].0, "POST /api/requests?wait=1");
            assert!(calls[6].1["text"]
                .as_str()
                .unwrap()
                .contains("sends on the owner's behalf"));
            assert_eq!(calls[6].1["context"]["external_agent"], session);
            assert!(calls[6].1["agent"].is_null());
        }
    }
}

pub mod sessions {
    use hive_protocol::transcript::text_content as content;
    use serde_json::{json, Value};
    use std::{
        collections::HashMap,
        fs,
        io::{BufRead, BufReader, Seek, SeekFrom},
        path::{Path, PathBuf},
        time::Duration,
    };

    pub fn start(c: hive_protocol::Conf) {
        std::thread::spawn(move || run(c));
    }

    fn meta(v: &Value, provider: &str, state: &mut (u64, String, String)) {
        if provider == "claude" {
            if let Some(id) = v["sessionId"].as_str() {
                state.1 = format!("claude:{id}");
            }
            if let Some(cwd) = v["cwd"].as_str() {
                state.2 = cwd.into();
            }
        } else if v["type"] == "session_meta" {
            state.1 = format!("codex:{}", v["payload"]["id"].as_str().unwrap_or(""));
            state.2 = v["payload"]["cwd"].as_str().unwrap_or("").into();
        }
    }

    pub fn run(c: hive_protocol::Conf) {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        let roots = [
            ("claude", PathBuf::from(&home).join(".claude/projects")),
            (
                "codex",
                std::env::var("CODEX_HOME")
                    .map(PathBuf::from)
                    .unwrap_or(PathBuf::from(&home).join(".codex"))
                    .join("sessions"),
            ),
        ];
        let saved = hive_protocol::conf_path("session-cursors");
        let mut cursors: HashMap<PathBuf, (u64, String, String)> = fs::read(&saved)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        loop {
            let mut files = Vec::new();
            for (prov, root) in &roots {
                let mut ps = Vec::new();
                collect(root, &mut ps);
                files.extend(ps.into_iter().map(|p| (*prov, p)));
            }
            files.sort_by_key(|(_, p)| {
                std::cmp::Reverse(fs::metadata(p).and_then(|m| m.modified()).ok())
            });
            for (prov, path) in files {
                let st = cursors.entry(path.clone()).or_default();
                let Ok(file) = fs::File::open(&path) else {
                    continue;
                };
                if file.metadata().map(|m| m.len() < st.0).unwrap_or(false) {
                    *st = Default::default();
                }
                let mut r = BufReader::new(file);
                if st.0 == 0 {
                    for _ in 0..30 {
                        let mut l = String::new();
                        if r.read_line(&mut l).unwrap_or(0) == 0 {
                            break;
                        }
                        if let Ok(v) = serde_json::from_str::<Value>(&l) {
                            meta(&v, prov, st);
                        }
                    }
                    let len = r.get_ref().metadata().map(|m| m.len()).unwrap_or(0);
                    if len > 1_048_576 {
                        r.seek(SeekFrom::Start(len - 1_048_576)).ok();
                        let mut p = String::new();
                        r.read_line(&mut p).ok();
                        st.0 = r.stream_position().unwrap_or(0);
                    }
                }
                if r.seek(SeekFrom::Start(st.0)).is_err() {
                    continue;
                }
                let (mut off, mut evs) = (st.0, Vec::new());
                for _ in 0..500 {
                    let mut l = String::new();
                    let Ok(n) = r.read_line(&mut l) else { break };
                    if n == 0 || !l.ends_with('\n') {
                        break;
                    }
                    let key = off;
                    off += n as u64;
                    let Ok(v) = serde_json::from_str::<Value>(&l) else {
                        continue;
                    };
                    meta(&v, prov, st);
                    if let Some(mut e) = event(&v, prov) {
                        e["key"] = json!(key);
                        evs.push(e);
                    }
                }
                if st.1.is_empty() || evs.is_empty() {
                    st.0 = off;
                    continue;
                }
                if matches!(
                    hive_protocol::call(
                        &c,
                        "POST",
                        "/api/sessions/stream",
                        Some(
                            &json!({"session":st.1,"folder":st.2,"source":path.to_string_lossy(),"events":evs})
                        ),
                        30
                    ),
                    Ok((200, _))
                ) {
                    st.0 = off;
                }
            }
            if let Ok(d) = serde_json::to_vec(&cursors) {
                let tmp = saved.with_extension("tmp");
                if fs::write(&tmp, d).is_ok() {
                    fs::rename(&tmp, &saved).ok();
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if e.file_name() != "subagents" {
                    collect(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                out.push(p);
            }
        }
    }

    fn event(v: &Value, provider: &str) -> Option<Value> {
        let (mut who, mut text, mut status) = ("", String::new(), "working");
        if provider == "claude" {
            let m = &v["message"];
            if v["type"] == "assistant" || v["type"] == "user" {
                who = if v["type"] == "assistant" {
                    "agent"
                } else {
                    "owner"
                };
                text = content(&m["content"]);
                for b in m["content"].as_array().into_iter().flatten() {
                    if b["type"] == "tool_use" {
                        who = "tool";
                        text +=
                            &format!("\n{} {}", b["name"].as_str().unwrap_or("tool"), b["input"]);
                    }
                    if b["type"] == "tool_result" {
                        who = "tool result";
                        text += &content(&b["content"]);
                    }
                }
                if m["stop_reason"] == "end_turn" {
                    status = "idle";
                }
            } else if v["type"] == "system" && v["subtype"] == "turn_duration" {
                status = "idle";
            } else {
                return None;
            }
        } else {
            let p = &v["payload"];
            if v["type"] == "response_item" {
                match p["type"].as_str().unwrap_or("") {
                    "message" => {
                        who = match p["role"].as_str()? {
                            "user" => "owner",
                            "assistant" => "agent",
                            _ => return None,
                        };
                        text = content(&p["content"]);
                    }
                    "function_call" | "custom_tool_call" => {
                        who = "tool";
                        text = format!(
                            "{} {}",
                            p["name"].as_str().unwrap_or("tool"),
                            p["arguments"]
                                .as_str()
                                .or(p["input"].as_str())
                                .unwrap_or("")
                        );
                    }
                    "function_call_output" | "custom_tool_call_output" => {
                        who = "tool result";
                        text = content(&p["output"]);
                    }
                    _ => return None,
                }
            } else if v["type"] == "event_msg" {
                match p["type"].as_str().unwrap_or("") {
                    "task_complete" | "turn_aborted" => status = "idle",
                    "task_started" => {}
                    _ => return None,
                }
            } else {
                return None;
            }
        }
        if text.len() > 32_000 {
            let mut end = 32_000;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("\n[output truncated]");
        }
        Some(json!({"who":who,"text":text,"status":status,"timestamp":v["timestamp"]}))
    }
}
