//! Claude Code as an agent engine: one `claude -p` process per agent while it works, speaking stream-json over stdio, with
//! Hive's tools served to it over MCP (`POST /mcp/<token>`, api.rs). The other engine is Codex (codex.rs).
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The owner's own hooks don't run in Hive's agents: on their own Claude Code sign-in, Hive's hook (desktop/, `hive hook`) would
/// send each agent's prompts back to Hive.
const NO_HOOKS: &str = r#"{"disableAllHooks": true}"#;

/// What an agent's process says, already in Hive's terms.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// Its session, which `--resume` picks up after a restart.
    Session(String),
    /// A line for the task's log: who (agent, files, search) and the text.
    Log(&'static str, String),
    /// A Bash command and its output, plus whether the tool result reported an error.
    Command { text: String, failed: bool },
    /// A turn ended, with the failure if it failed; `queued` turns are still to run (steers it hadn't taken yet).
    Ended { error: Option<String>, queued: u64 },
}

pub struct Claude {
    stdin: Mutex<Option<ChildStdin>>,
    /// The agent's MCP secret, which also tells this process apart from the agent's earlier ones.
    pub token: String,
    /// Mid-turn: a user message went in and its result hasn't come out.
    pub busy: AtomicBool,
    pub interrupted: AtomicBool,
}

fn command(cmd: &str, env: &[(String, String)], cwd: &Path) -> Command {
    let mut c = Command::new(cmd);
    c.envs(env.iter().cloned()).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    #[cfg(windows)] // no console window
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    c
}

impl Claude {
    /// Starts an agent's process; `on` hears everything it says, then None once it has exited.
    pub fn spawn(cmd: &str, args: &[String], env: &[(String, String)], cwd: &Path, token: String,
        on: impl Fn(&Claude, Option<Out>) + Send + 'static) -> Result<Arc<Claude>, String> {
        let mut child = command(cmd, env, cwd).args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
            "--permission-mode", "bypassPermissions", "--dangerously-skip-permissions", "--strict-mcp-config", "--settings", NO_HOOKS]).args(args)
            .spawn().map_err(|e| format!("couldn't start Claude Code ({cmd}): {e}"))?;
        let stdout = child.stdout.take().unwrap();
        let c = Arc::new(Claude { stdin: Mutex::new(child.stdin.take()), token, busy: AtomicBool::new(false), interrupted: AtomicBool::new(false) });
        let me = c.clone();
        std::thread::spawn(move || {
            let mut p = Parser::default();
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
                for out in p.read(&m) { on(&me, Some(out)); }
            }
            child.wait().ok();
            on(&me, None);
        });
        Ok(c)
    }

    fn send(&self, m: &Value) -> Result<(), String> {
        let mut s = self.stdin.lock().unwrap();
        let s = s.as_mut().ok_or("Claude Code was stopped")?;
        writeln!(s, "{m}").and_then(|_| s.flush()).map_err(|e| format!("Claude Code stopped ({e})"))
    }

    /// A user message: a new turn, or, mid-turn, a steer it reads once its current tool calls finish.
    pub fn say(&self, text: &str) -> Result<(), String> {
        self.send(&json!({ "type": "user", "message": { "role": "user", "content": text } }))?;
        self.busy.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
        self.send(&json!({ "type": "control_request", "request_id": crate::api::random(8), "request": { "subtype": "interrupt" } })).ok();
    }

    /// Ends the process once it's done with what it has: it exits when its input closes.
    pub fn close(&self) { self.stdin.lock().unwrap().take(); }
}

/// Turns stream-json messages into Hive's log lines, remembering each Bash call until its output comes back.
#[derive(Default)]
pub struct Parser { bash: HashMap<String, String> }

fn text_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

impl Parser {
    pub fn read(&mut self, m: &Value) -> Vec<Out> {
        // A subagent's own messages stay inside its Task call, as a Codex agent's do.
        if !m["parent_tool_use_id"].is_null() { return vec![]; }
        let mut out = vec![];
        match (m["type"].as_str().unwrap_or(""), m["subtype"].as_str().unwrap_or("")) {
            ("system", "init") => if let Some(id) = m["session_id"].as_str() { out.push(Out::Session(id.into())) },
            ("assistant", _) => for b in m["message"]["content"].as_array().into_iter().flatten() {
                let input = &b["input"];
                match (b["type"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")) {
                    ("text", _) => { let t = text_of(&b["text"]); if !t.trim().is_empty() { out.push(Out::Log("agent", t)) } }
                    ("tool_use", "Bash") => { self.bash.insert(text_of(&b["id"]), text_of(&input["command"])); }
                    ("tool_use", "Edit" | "Write" | "MultiEdit") => out.push(Out::Log("files", text_of(&input["file_path"]))),
                    ("tool_use", "NotebookEdit") => out.push(Out::Log("files", text_of(&input["notebook_path"]))),
                    ("tool_use", "WebSearch") => out.push(Out::Log("search", text_of(&input["query"]))),
                    _ => {}
                }
            },
            ("user", _) => for b in m["message"]["content"].as_array().into_iter().flatten() {
                if b["type"] != "tool_result" { continue }
                if let Some(cmd) = self.bash.remove(&text_of(&b["tool_use_id"])) {
                    let output = text_of(&b["content"]);
                    let text = format!("$ {cmd}\n{}", if output.chars().count() > 3000 { output.chars().take(3000).collect::<String>() + "…" } else { output });
                    out.push(Out::Command { text, failed: b["is_error"] == true });
                }
            },
            ("result", sub) => {
                let error = (m["is_error"] == true || sub.starts_with("error")).then(|| {
                    let r = text_of(&m["result"]);
                    if r.is_empty() { sub.to_string() } else { r }
                });
                out.push(Out::Ended { error, queued: m["queued_turn_count"].as_u64().unwrap_or(0) });
            }
            _ => {}
        }
        out
    }
}

/// The orchestrator planner: one `claude -p` with a JSON schema for its answer and optional read-only MCP tools.
/// Returns `(plan_json, optional_usage)` so the dashboard can track orchestrator token usage too.
pub fn plan(cmd: &str, env: &[(String, String)], cwd: &Path, model: (&str, &str), prompt: &str, schema: &Value, input: &str, mcp: Option<&str>) -> Result<(Value, Option<Value>), String> {
    let mut cmd_exec = command(cmd, env, cwd);
    cmd_exec.args(["-p", "--output-format", "json", "--json-schema", &schema.to_string(), "--model", model.0,
        "--effort", model.1, "--append-system-prompt", prompt, "--strict-mcp-config", "--permission-mode", "plan", "--no-session-persistence", "--settings", NO_HOOKS])
        .stderr(Stdio::piped());
    if let Some(cfg) = mcp { cmd_exec.args(["--mcp-config", cfg]); }
    let mut child = cmd_exec.spawn().map_err(|e| format!("couldn't start Claude Code ({cmd}): {e}"))?;
    // The input goes in as the prompt on stdin, which has no length limit the way a command line does.
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_string();
    std::thread::spawn(move || { stdin.write_all(input.as_bytes()).ok(); });
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let (etx, erx) = mpsc::channel();
    std::thread::spawn(move || { let mut s = String::new(); stdout.read_to_string(&mut s).ok(); tx.send(s).ok(); });
    std::thread::spawn(move || { let mut s = String::new(); stderr.read_to_string(&mut s).ok(); etx.send(s).ok(); });
    let got = rx.recv_timeout(Duration::from_secs(240));
    child.kill().ok();
    child.wait().ok();
    let out = got.map_err(|_| "the planner took too long".to_string())?;
    let err = erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    planned(&out).map_err(|e| if out.trim().is_empty() && !err.trim().is_empty() { format!("Claude Code failed: {}", err.trim()) } else { e })
}

/// Extracts a JSON value from model text, tolerating ```json code fences if wrapped.
pub(crate) fn parse_json_text(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) { return Ok(v); }
    if let Some(rest) = t.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        let body = body.rsplit_once("```").map(|(b, _)| b).unwrap_or(body).trim();
        if let Ok(v) = serde_json::from_str::<Value>(body) { return Ok(v); }
    }
    serde_json::from_str::<Value>(t).map_err(|e| if t.is_empty() {
        "the planner returned an empty answer".into()
    } else {
        format!("the planner's answer wasn't JSON ({e})")
    })
}

fn claude_usage(r: &Value) -> Option<Value> {
    let u = r.get("usage")?.as_object()?;
    let input = u.get("input_tokens").and_then(Value::as_i64).unwrap_or(0);
    let output = u.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);
    let cached = u.get("cache_read_input_tokens").and_then(Value::as_i64).unwrap_or(0)
        + u.get("cache_creation_input_tokens").and_then(Value::as_i64).unwrap_or(0);
    let total = input + output + cached;
    (total > 0).then(|| json!({ "totalTokens": total, "inputTokens": input, "outputTokens": output, "cachedInputTokens": cached }))
}

/// The planner's answer from `claude -p --output-format json`: supports both the single result object
/// and the newer JSON array of turn events `[system, assistant, ..., result]`, plus NDJSON lines.
fn planned(out: &str) -> Result<(Value, Option<Value>), String> {
    let trimmed = out.trim();
    let parsed: Value = serde_json::from_str(trimmed).or_else(|_| {
        trimmed.lines().rev().find_map(|l| {
            let v = serde_json::from_str::<Value>(l.trim()).ok()?;
            (v["type"] == "result").then_some(v)
        }).ok_or_else(|| format!("Claude Code said: {trimmed}"))
    })?;
    let r = match &parsed {
        Value::Array(items) => items.iter().rev().find(|v| v["type"] == "result")
            .or_else(|| items.last())
            .ok_or_else(|| "Claude Code returned an empty event list".to_string())?,
        other => other,
    };
    let sub = r["subtype"].as_str().unwrap_or("");
    if r["is_error"] == true || sub.starts_with("error") {
        let msg = text_of(&r["result"]);
        return Err(format!("planner error: {}", if msg.is_empty() { sub.to_string() } else { msg }));
    }
    let usage = claude_usage(r);
    if r["structured_output"].is_object() { return Ok((r["structured_output"].clone(), usage)); }
    parse_json_text(&text_of(&r["result"])).map(|v| (v, usage))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_stream_json() {
        let mut p = Parser::default();
        let lines = [
            json!({ "type": "system", "subtype": "init", "session_id": "s1", "tools": ["Bash"], "mcp_servers": [{ "name": "hive", "status": "connected" }] }),
            json!({ "type": "assistant", "parent_tool_use_id": null, "session_id": "s1", "message": { "role": "assistant", "content": [
                { "type": "text", "text": "I'll look." },
                { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "ls", "description": "list" } },
                { "type": "tool_use", "id": "t2", "name": "Write", "input": { "file_path": "/w/a.txt", "content": "x" } },
                { "type": "tool_use", "id": "t3", "name": "WebSearch", "input": { "query": "rust mcp" } },
                { "type": "tool_use", "id": "t4", "name": "mcp__hive__info", "input": { "key": "", "value": "" } }] } }),
            json!({ "type": "user", "parent_tool_use_id": null, "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "a.txt\nb.txt", "is_error": false },
                { "type": "tool_result", "tool_use_id": "t4", "content": [{ "type": "text", "text": "home: x" }] }] } }),
            json!({ "type": "assistant", "parent_tool_use_id": "t9", "message": { "content": [{ "type": "text", "text": "subagent" }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "session_id": "s1", "queued_turn_count": 0 }),
        ];
        let out: Vec<Out> = lines.iter().flat_map(|l| p.read(l)).collect();
        assert_eq!(out, vec![
            Out::Session("s1".into()), Out::Log("agent", "I'll look.".into()), Out::Log("files", "/w/a.txt".into()),
            Out::Log("search", "rust mcp".into()), Out::Command { text: "$ ls\na.txt\nb.txt".into(), failed: false },
            Out::Ended { error: None, queued: 0 },
        ]);
        let err_cmd = [
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": "t5", "name": "Bash", "input": { "command": "false" } }] } }),
            json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": "t5", "content": "exit 1", "is_error": true }] } }),
        ];
        let err_out: Vec<Out> = err_cmd.iter().flat_map(|l| p.read(l)).collect();
        assert_eq!(err_out, vec![Out::Command { text: "$ false\nexit 1".into(), failed: true }]);
        // As the CLI really ends a turn it couldn't run (signed out): subtype success, is_error true.
        let failed = json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login", "queued_turn_count": 0 });
        assert_eq!(p.read(&failed), vec![Out::Ended { error: Some("Not logged in · Please run /login".into()), queued: 0 }]);
        assert_eq!(p.read(&json!({ "type": "result", "subtype": "error_max_turns", "queued_turn_count": 1 })),
            vec![Out::Ended { error: Some("error_max_turns".into()), queued: 1 }]);
    }

    #[test]
    fn reads_the_planners_answer() {
        assert_eq!(planned(r#"{"type":"result","is_error":false,"result":"","structured_output":{"reply":"ok"}}"#).unwrap().0, json!({ "reply": "ok" }));
        assert_eq!(planned(r#"{"type":"result","is_error":false,"result":"{\"reply\":\"ok\"}"}"#).unwrap().0, json!({ "reply": "ok" }));
        // Newer Claude Code CLI returns a JSON array of turn events with the result object at the end.
        let arr = r#"[{"type":"system","subtype":"init"},{"type":"assistant"},{"type":"result","subtype":"success","is_error":false,"result":"","structured_output":{"reply":"hi"},"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}]"#;
        let (plan, usage) = planned(arr).unwrap();
        assert_eq!(plan, json!({ "reply": "hi" }));
        assert_eq!(usage.unwrap()["totalTokens"], 115);
        // Fenced JSON text fallback also parses cleanly.
        let fenced = r#"[{"type":"result","subtype":"success","is_error":false,"result":"```json\n{\"reply\":\"fenced\"}\n```"}]"#;
        assert_eq!(planned(fenced).unwrap().0, json!({ "reply": "fenced" }));
        assert!(planned(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#).unwrap_err().contains("Not logged in"));
        assert!(planned(r#"[{"type":"result","subtype":"error_max_structured_output_retries","is_error":false,"result":""}]"#).unwrap_err().contains("error_max_structured_output_retries"));
    }
}
