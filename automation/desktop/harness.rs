//! Shared AI harness integration: connect (Claude/Codex/Antigravity), lifecycle hooks, and stdio MCP server.

pub fn urlencode(v: &str) -> String {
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

pub mod connect {
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};

    const CLAUDE_EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit", "PostToolUse", "PreCompact"];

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
        std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "hive".into())
    }

    pub fn run(target: &str) -> Result<String, String> {
        connect_in(&home()?, &hive_bin(), target)
    }

    fn connect_in(home: &Path, bin: &str, target: &str) -> Result<String, String> {
        let t = target.trim().to_ascii_lowercase();
        let targets = match t.as_str() {
            "" | "all" => vec!["claude", "codex", "gemini", "antigravity", "t3"],
            "claude" | "codex" | "gemini" | "antigravity" | "t3" => vec![t.as_str()],
            other => return Err(format!("Unknown harness '{other}'. Use: claude|codex|gemini|antigravity|t3|all")),
        };
        let mut lines = Vec::new();
        for name in targets {
            match name {
                "claude" => {
                    wire_json(&home.join(".claude/settings.json"), bin, true)?;
                    wire_json(&home.join(".claude.json"), bin, false)?;
                    lines.push("Claude Code: wired MCP + hooks".into());
                }
                "codex" => {
                    wire_codex(&home.join(".codex/config.toml"), bin)?;
                    lines.push("Codex: wired [mcp_servers.hive]".into());
                }
                "gemini" => {
                    wire_json(&home.join(".gemini/settings.json"), bin, false)?;
                    lines.push("Gemini CLI: wired MCP".into());
                }
                "antigravity" => {
                    wire_json(&home.join(".gemini/config/mcp_config.json"), bin, false)?;
                    wire_json(&home.join(".gemini/antigravity/mcp_config.json"), bin, false)?;
                    lines.push("Antigravity: wired MCP".into());
                }
                "t3" => {
                    let root = home.join(".t3/userdata/providers/antigravity");
                    let mut n = 0;
                    if let Ok(rd) = std::fs::read_dir(root) {
                        for e in rd.flatten() {
                            if e.path().is_dir() {
                                wire_json(&e.path().join("config/mcp_config.json"), bin, false)?;
                                n += 1;
                            }
                        }
                    }
                    lines.push(format!("T3 Code: wired {n} provider(s)"));
                }
                _ => {}
            }
        }
        Ok(lines.join("\n"))
    }

    fn wire_json(p: &Path, bin: &str, hooks: bool) -> Result<(), String> {
        let mut doc: Value = if p.exists() {
            let raw = std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?;
            if raw.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&raw).map_err(|e| format!("JSON {}: {e}", p.display()))?
            }
        } else {
            json!({})
        };
        if !doc.is_object() {
            return Err(format!("expected JSON object in {}", p.display()));
        }
        if !doc["mcpServers"].is_object() {
            doc["mcpServers"] = json!({});
        }
        doc["mcpServers"]["hive"] = json!({ "command": bin, "args": ["mcp"] });
        if hooks {
            if !doc["hooks"].is_object() {
                doc["hooks"] = json!({});
            }
            let cmd = format!("\"{bin}\" hook");
            for ev in CLAUDE_EVENTS {
                if !doc["hooks"][*ev].is_array() {
                    doc["hooks"][*ev] = json!([]);
                }
                let arr = doc["hooks"][*ev].as_array_mut().unwrap();
                let has = arr.iter().any(|e| {
                    e["hooks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|h| h["command"].as_str().is_some_and(|c| c.contains("hive") && c.contains("hook")))
                });
                if !has {
                    arr.push(json!({ "hooks": [{ "type": "command", "command": cmd }] }));
                }
            }
        }
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n")
            .map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn wire_codex(p: &Path, bin: &str) -> Result<(), String> {
        let src = std::fs::read_to_string(p).unwrap_or_default();
        let block = format!(
            "[mcp_servers.hive]\ncommand = \"{}\"\nargs = [\"mcp\"]\n",
            bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let (lines, mut out, mut i, mut rep) = (src.lines().collect::<Vec<_>>(), Vec::new(), 0, false);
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
            std::fs::create_dir_all(dir.join(".t3/userdata/providers/antigravity/example/config")).unwrap();
            std::fs::write(
                dir.join(".t3/userdata/providers/antigravity/example/config/mcp_config.json"),
                r#"{"mcpServers":{"other":{"command":"other"}}}"#,
            )
            .unwrap();
            let bin = "/Applications/Hive.app/Contents/MacOS/hive";
            connect_in(&dir, bin, "all").unwrap();
            connect_in(&dir, bin, "all").unwrap();
            let claude: Value =
                serde_json::from_str(&std::fs::read_to_string(dir.join(".claude/settings.json")).unwrap()).unwrap();
            assert_eq!((&claude["theme"], &claude["mcpServers"]["hive"]["args"]), (&json!("dark"), &json!(["mcp"])));
            for ev in CLAUDE_EVENTS {
                assert_eq!(claude["hooks"][*ev].as_array().unwrap().len(), 1);
            }
            let codex = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
            assert!(
                codex.contains("model = \"gpt-5\"")
                    && codex.contains("[mcp_servers.other]")
                    && codex.matches("[mcp_servers.hive]").count() == 1
            );
            for path in [
                ".gemini/config/mcp_config.json",
                ".gemini/antigravity/mcp_config.json",
                ".claude.json",
                ".gemini/settings.json",
                ".t3/userdata/providers/antigravity/example/config/mcp_config.json",
            ] {
                let c: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(path)).unwrap()).unwrap();
                assert_eq!(c["mcpServers"]["hive"]["args"], json!(["mcp"]));
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod hook {
    use super::{
        mcp::{call, rules, Hive},
        urlencode,
    };
    use serde_json::{json, Value};
    use std::io::Read;
    use std::path::Path;

    pub fn run() {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).ok();
        let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, 15);
        if let Some(reply) = handle_with_seen(&e, &hive, Some(&hive_protocol::conf_path("hook-seen"))) {
            println!("{reply}");
        }
    }

    fn fnv1a(s: &str) -> u64 {
        s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    }

    fn session_id(e: &Value) -> &str {
        ["session_id", "sessionId", "conversation_id", "conversationId"]
            .iter()
            .find_map(|k| e[*k].as_str())
            .unwrap_or("")
    }

    fn already_seen(path: &Path, key: &str) -> bool {
        let mut list: Vec<String> =
            std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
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
            e["hook_event_name"].as_str().or(e["event"].as_str()).unwrap_or(""),
            e["cwd"].as_str().or(e["workspace"].as_str()).unwrap_or(""),
        );
        let mut out = String::new();
        if event == "SessionStart" {
            if let Ok(r) =
                hive("GET", &format!("/api/rules?folder={}&node={}", urlencode(folder), crate::os::KIND), None)
            {
                let rs = rules(&r);
                if !rs.is_empty() {
                    out += &format!("The owner's Hive rules here (follow every one):\n{rs}\n");
                }
            }
            if let Ok(m) = hive("GET", "/api/memory?tier=profile", None) {
                let keys: Vec<&str> =
                    m["profile"].as_array().into_iter().flatten().filter_map(|r| r["key"].as_str()).take(25).collect();
                if !keys.is_empty() {
                    out += &format!("Hive Tier 1 profile keys via `memory`: {}.\n", keys.join(", "));
                }
            }
        } else if event == "PreCompact" {
            out += "Before compaction: save confirmed owner preferences (`add_rule`) and facts/contacts/playbooks (`memory`, never secrets). Keep raw transcripts local.\n";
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
                && !seen_file.is_some_and(|p| already_seen(p, &format!("{session}:{:016x}", fnv1a(prompt))))
            {
                if let Ok(r) =
                    hive("GET", &format!("/api/rules?folder={}&node={}", urlencode(folder), crate::os::KIND), None)
                {
                    let rs = rules(&r);
                    if !rs.is_empty() {
                        out += &format!("The owner's rules here:\n{rs}\n");
                    }
                    out += "Stay in this session. Use `add_task`, `add_rule`, `memory`, or `hand_off` (with relevant context) only when you need Hive's orchestrator or another device.\n";
                }
            }
            if !session.is_empty() {
                if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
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
                            out += &format!("Your Hive tasks:\n{}\nCall end_task when one ends.\n", tasks.join("\n"));
                        }
                    }
                }
            }
        }
        (!out.is_empty())
            .then(|| json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": out.trim_end()}}))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        #[test]
        fn deduplicates_hook_turns_and_sends_structured_context_only() {
            let seen = std::env::temp_dir().join(format!("hive-hook-dedup-{}.json", std::process::id()));
            std::fs::remove_file(&seen).ok();
            let (posts, rule_gets) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let hive = |method: &str, path: &str, _body: Option<&Value>| -> Result<Value, String> {
                if method == "POST" && path.starts_with("/api/requests") {
                    posts.fetch_add(1, Ordering::SeqCst);
                    return Ok(json!({"id": 77, "reply": "Got it", "rules": []}));
                }
                if method == "GET" && path.starts_with("/api/rules?") {
                    rule_gets.fetch_add(1, Ordering::SeqCst);
                    return Ok(json!([{"id": 1, "text": "Stay concise", "scope": "", "code": null}]));
                }
                Ok(json!({"messages": [], "tasks": []}))
            };
            let ev =
                json!({"hook_event_name":"PreInvocation","conversation_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
            let first = handle_with_seen(&ev, &hive, Some(&seen)).unwrap();
            let ctx = first["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
            assert!(ctx.contains("R1 Stay concise") && ctx.contains("hand_off"));
            assert!(handle_with_seen(&ev, &hive, Some(&seen)).is_none());
            assert_eq!(posts.load(Ordering::SeqCst), 0);
            assert_eq!(rule_gets.load(Ordering::SeqCst), 1);
            std::fs::remove_file(&seen).ok();
        }
    }
}

pub mod mcp {
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    const INSTRUCTIONS: &str = "Use Hive MCP tools: add_task before new work, end_task when done, add_rule for standing instructions, get_rules on start, memory for profile/contacts/playbooks (never secrets), hand_off for Hive agents on other devices, task_status(request|task) for replies, reinstall to test/build/restart Hive Server from any node.";

    pub type Hive<'a> = &'a dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String>;

    pub fn call(method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<Value, String> {
        let c = crate::tailnet::load().ok_or("This computer hasn't joined a Hive yet: open the Hive app.")?;
        match hive_protocol::call(&c, method, path, body, secs).map_err(|e| format!("Couldn't reach Hive: {e}"))? {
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
            .filter(|x| x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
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
            return groups.into_iter().flat_map(|(_, ls)| ls).collect::<Vec<_>>().join("\n");
        }
        groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
    }

    fn tools() -> Vec<Value> {
        vec![
            tool(
                "add_task",
                "Save new work from the owner as a Hive task.",
                json!({"title":s("Title"),"quote":s("Owner's words"),"request":n("Request id")}),
                &["title", "quote"],
            ),
            tool(
                "hand_off",
                "Hand work to Hive's orchestrator/agents (other devices or task follow-up). Say goal, decisions, done and open so it stands alone.",
                json!({"request":s("What to do"),"task":n("Existing task id"),"goal":s("What the owner wants"),"decisions":s("Decisions made"),"done":s("Completed work"),"open":s("Unresolved issues"),"context":s("Other background, paths and IDs (never raw transcripts)")}),
                &["request"],
            ),
            tool(
                "end_task",
                "Finish a Hive task (done+outcome or not done+why+need).",
                json!({"task":n("Task id"),"done":{"type":"boolean"},"outcome":s("Outcome"),"why":s("Why stopped"),"need":s("Owner action needed")}),
                &["task", "done"],
            ),
            tool(
                "task_status",
                "Inspect a task, request reply, or all open tasks.",
                json!({"task":n("Task id"),"request":n("Request id")}),
                &[],
            ),
            tool(
                "add_rule",
                "Save a standing rule (scope: project:/folder:/node:/site:/app: or \"\").",
                json!({"scope":s("Scope"),"rule":s("Rule"),"quote":s("Quote"),"replaces":n("Rule id")}),
                &["scope", "rule", "quote"],
            ),
            tool("get_rules", "Get applicable owner rules for a folder.", json!({"folder":s("Folder")}), &[]),
            tool(
                "memory",
                "Read/write shared 3-tier memory (profile/contacts/playbooks, never secrets).",
                json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|delete"),"tier":s("profile|contact|playbook"),"query":s("Query"),"key":s("Key"),"value":s("Value"),"id":n("Id"),"name":s("Name"),"relation":s("Relation"),"email":s("Email"),"phone":s("Phone"),"org":s("Org"),"notes":s("Notes"),"host":s("Host"),"title":s("Title"),"steps":s("Steps"),"selectors":s("Selectors"),"ok":{"type":"boolean"}}),
                &["action"],
            ),
            tool(
                "reinstall",
                "Test, build, and restart Hive Server from any node (pulls origin/main when clean on main if pull=true).",
                json!({"pull":{"type":"boolean","description":"Pull origin/main before building when clean on main (default true)."}}),
                &[],
            ),
        ]
    }

    pub struct Session {
        pub name: String,
        pub folder: String,
    }
    impl Session {
        // Claude Code gives its MCP servers the session id its hooks report. Under that name, tasks made here show up
        // in the same session's hook inbox and a hand-off says which session it came from.
        fn claude(id: Option<String>, folder: &str) -> Option<Session> {
            let id = id?;
            (!id.trim().is_empty()).then(|| Session { name: format!("claude:{}", id.trim()), folder: folder.into() })
        }
        fn new(client: &str, folder: String) -> Session {
            let c: String =
                client.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
            let at =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            Session { name: format!("{}:{}-{at}", if c.is_empty() { "agent" } else { &c }, std::process::id()), folder }
        }
    }

    fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<String, String> {
        let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
        let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
        match name {
            "add_task" => {
                let req = match a["request"].as_i64() {
                    Some(r) => r,
                    None => hive("POST", "/api/requests", Some(&json!({"text":text("quote"),"node":crate::os::KIND,"agent":me.name,"context":{"folder":me.folder}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
                };
                let t = hive(
                    "POST",
                    "/api/tasks",
                    Some(&json!({"request":req,"title":text("title"),"quote":text("quote"),"nodes":[crate::os::KIND]})),
                )?;
                Ok(format!("Task #{} is saved in Hive, and it's yours. When it ends, call end_task.", t["id"]))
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
                        v.as_i64().filter(|n| *n > 0).ok_or("give task as a positive number")?
                    ),
                    None => String::new(),
                };
                let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"]
                    .iter()
                    .filter(|k| !text(k).trim().is_empty())
                    .map(|k| (k.to_string(), json!(text(k))))
                    .collect();
                let r = hive(
                    "POST",
                    "/api/requests?wait=1",
                    Some(
                        &json!({"text":format!("External agent {} sends on the owner's behalf: {target}{words}", me.name),"node":crate::os::KIND,"context":{"folder":me.folder,"external_agent":me.name,"target_task":a["task"],"handoff":handoff}}),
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
                Ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
            }
            "end_task" => {
                hive(
                    "POST",
                    &format!("/api/tasks/{}/end", id("task")?),
                    Some(
                        &json!({"done":a["done"]==true,"outcome":text("outcome"),"why":text("why"),"need":text("need")}),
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
                    let open: Vec<String> =
                        hive("GET", "/api/state", None)?["tasks"].as_array().into_iter().flatten().map(line).collect();
                    return Ok(if open.is_empty() { "The owner has no open tasks.".into() } else { open.join("\n") });
                };
                let r = hive("GET", &format!("/api/tasks/{task}"), None)?;
                let t = &r["task"];
                if t.is_null() {
                    return Err(format!("There's no task #{task}."));
                }
                let mut out = line(t);
                for (k, lbl) in [("outcome", "Outcome"), ("why", "Why it stopped"), ("need", "Needs from the owner")] {
                    if let Some(v) = t[k].as_str().filter(|v| !v.is_empty()) {
                        out += &format!("\n{lbl}: {v}");
                    }
                }
                let log = r["log"].as_array().cloned().unwrap_or_default();
                for l in &log[log.len().saturating_sub(10)..] {
                    out += &format!(
                        "\n{}: {}",
                        l["who"].as_str().unwrap_or(""),
                        l["text"].as_str().unwrap_or("").chars().take(500).collect::<String>()
                    );
                }
                Ok(out)
            }
            "add_rule" => {
                let mut body = json!({"scope":text("scope"),"text":text("rule"),"quote":text("quote")});
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) {
                    body["replaces"] = json!(rep);
                }
                let r = hive("POST", "/api/rules", Some(&body))?;
                Ok(format!("Rule R{} is saved; every agent follows it now.", r["id"]))
            }
            "get_rules" => {
                let folder = Some(text("folder")).filter(|f| !f.is_empty()).unwrap_or(me.folder.clone());
                let r = rules(&hive(
                    "GET",
                    &format!("/api/rules?folder={}&node={}", super::urlencode(&folder), crate::os::KIND),
                    None,
                )?);
                Ok(if r.is_empty() {
                    "The owner has no rules for here.".into()
                } else {
                    format!("The owner's rules here (follow every one):\n{r}")
                })
            }
            "memory" => Ok(serde_json::to_string(&hive("POST", "/api/memory", Some(a))?).unwrap_or_default()),
            "reinstall" => {
                let pull = a["pull"].as_bool().unwrap_or(true);
                let r = hive("POST", "/api/reinstall", Some(&json!({"pull": pull})))?;
                Ok(r["text"].as_str().or_else(|| r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
            }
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
            match run(name, a, me.as_ref().expect("named"), hive) {
                Ok(t) => (true, t, vec![]),
                Err(e) => (false, e, vec![]),
            }
        })
    }

    pub fn serve() {
        let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let hive = |m: &str, p: &str, b: Option<&Value>| {
            let secs = if p == "/api/reinstall" {
                600
            } else if p.ends_with("wait=1") {
                430
            } else {
                30
            };
            call(m, p, b, secs)
        };
        let mut me = Session::claude(std::env::var("CLAUDE_CODE_SESSION_ID").ok(), &folder);
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(m) => handle(&m, &mut me, &folder, &hive),
                Err(e) => {
                    Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}}))
                }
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
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
                Ok(match p {
                    "/api/requests" => json!({"id":7}),
                    "/api/requests?wait=1" => {
                        json!({"id":8,"reply":"Phone will do it.","tasks":[{"id":13,"status":"working","title":"Book"}]})
                    }
                    "/api/requests/8" => {
                        json!({"request":{"id":8},"tasks":[{"id":13,"status":"done","outcome":"Booked"}]})
                    }
                    "/api/tasks" => json!({"id":12}),
                    "/api/tasks/12" => {
                        json!({"task":{"id":12,"status":"needs","title":"Fix","why":"no key","need":"add"},"log":[{"who":"owner","text":"old"}]})
                    }
                    p if p.starts_with("/api/rules?") => {
                        json!([{"id":3,"text":"Use tabs","code":null},{"id":4,"text":"x","code":"js"}])
                    }
                    "/api/tasks/12/end" => json!({"ok":true}),
                    "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"UW Madison"}]}),
                    "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
                    _ => return Err("Hive refused".into()),
                })
            };
            let mut me = None;
            let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
            assert!(send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}})).to_string().contains("add_task"));
            assert_eq!(send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().len(), 8);
            let mut tool = |n: &str, a: Value| {
                let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}}));
                (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string())
            };
            assert!(!tool("add_task", json!({"title":"Fix","quote":"fix"})).0);
            assert!(tool("task_status", json!({"task":12})).1.contains("no key"));
            assert!(!tool("end_task", json!({"task":12,"done":true,"outcome":"ok"})).0);
            assert!(tool("end_task", json!({"done":true})).0);
            assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs"));
            assert!(tool("hand_off", json!({"request":"book","goal":"A table for six","open":"No time picked"}))
                .1
                .contains("request #8"));
            assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
            assert!(tool("add_rule", json!({"scope":"","rule":"r","quote":"q"})).0);
            assert!(tool("memory", json!({"action":"search","query":"Madison"})).1.contains("UW Madison"));
            assert!(tool("reinstall", json!({})).1.contains("abc123"));
            let calls = calls.into_inner();
            assert!(calls[0].1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
            let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
            assert_eq!(sent["handoff"], json!({"goal":"A table for six","open":"No time picked"}));
            assert!(sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:"));
            assert_eq!(calls[4].0, format!("GET /api/rules?folder=/work/my%20app&node={}", crate::os::KIND));
        }

        #[test]
        fn a_claude_code_session_keeps_the_id_its_hooks_report() {
            assert!(Session::claude(None, "/x").is_none() && Session::claude(Some(" ".into()), "/x").is_none());
            let me = Session::claude(Some("sess-1".into()), "/repo/hive").unwrap();
            assert_eq!(me.name, "claude:sess-1");
            let calls = RefCell::new(Vec::new());
            let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
                calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
                Ok(json!({"id":7}))
            };
            run("add_task", &json!({"title":"Fix","quote":"fix"}), &me, &hive).unwrap();
            run("hand_off", &json!({"request":"book","done":"Found the bug"}), &me, &hive).unwrap();
            let calls = calls.into_inner();
            assert_eq!(calls[0].1["agent"], "claude:sess-1");
            assert_eq!(calls[2].1["context"]["external_agent"], "claude:sess-1");
            assert_eq!(calls[2].1["context"]["handoff"], json!({"done":"Found the bug"}));
        }
    }
}
