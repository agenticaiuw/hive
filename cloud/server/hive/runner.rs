//! Unified Codex/Claude/Antigravity subprocess runner, stream parser, and worker turn execution.

use super::{end_schema, ended, names, Engine, Hive, MCP_NOTES, NO_HOOKS};
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
pub(crate) fn unique_tag() -> String {
    format!("{}-{}", std::process::id(), TEMP_SEQ.fetch_add(1, Ordering::Relaxed))
}
type AgyEnvResult = Result<(Option<PathBuf>, Vec<(String, String)>), String>;

#[derive(Debug, PartialEq)]
pub enum Ev {
    Session(String),
    Usage(String, Value),
    Text(String),
    Command { text: String, failed: bool },
    Log(&'static str, String),
    Error(String),
}

pub fn worker_hook_settings() -> String {
    let bin = if cfg!(target_os = "macos") && Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() {
        Some("/Applications/Hive.app/Contents/MacOS/hive".to_string())
    } else {
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("hive"))).filter(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned())
    };
    let Some(b) = bin else { return NO_HOOKS.into(); };
    json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":format!("\"{b}\" hook claude PreToolUse"),"timeout":15}]}]}}).to_string()
}

pub fn base_cmd(cmd: &str, env: &[(String, String)], cwd: &Path) -> Command {
    let mut c = Command::new(cmd);
    c.envs(env.iter().cloned())
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

pub fn parse_json_text(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Ok(v);
    }
    if let Some(rest) = t.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        if let Ok(v) = serde_json::from_str::<Value>(body.rsplit_once("```").map(|(b, _)| b).unwrap_or(body).trim())
        {
            return Ok(v);
        }
    }
    serde_json::from_str::<Value>(t).map_err(|e| {
        if t.is_empty() {
            "empty planner answer".into()
        } else {
            format!("planner answer wasn't JSON ({e})")
        }
    })
}

pub fn agy_env(
    state: &Path,
    env: &[(String, String)],
    token: &str,
    mcp_url: Option<&str>,
) -> AgyEnvResult {
    let Some(url) = mcp_url else { return Ok((None, env.to_vec())) };
    let real = env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| state.to_path_buf());
    let tmp = state.join(format!("agy-home-{token}"));
    let link_except = |src: &Path, dst: &Path, skip: &[&str]| {
        std::fs::create_dir_all(dst).ok();
        #[cfg(unix)]
        if let Ok(rd) = std::fs::read_dir(src) {
            for ent in rd.flatten() {
                let name = ent.file_name();
                if !skip.iter().any(|s| name.to_string_lossy() == *s) {
                    std::os::unix::fs::symlink(ent.path(), dst.join(&name)).ok();
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (src, skip);
    };
    link_except(&real, &tmp, &[".gemini"]);
    link_except(&real.join(".gemini"), &tmp.join(".gemini"), &["antigravity", "config"]);
    let mcp_cfg = json!({"mcpServers":{"hive":{"disabled":false,"url":url,"serverUrl":url}}}).to_string();
    for sub in ["config", "antigravity"] {
        let dir = tmp.join(".gemini").join(sub);
        link_except(&real.join(".gemini").join(sub), &dir, &["mcp_config.json"]);
        std::fs::write(dir.join("mcp_config.json"), &mcp_cfg)
            .map_err(|e| format!("couldn't write agy {sub}/mcp_config.json: {e}"))?;
    }
    let mut next: Vec<(String, String)> = env.iter().filter(|(k, _)| k != "HOME" && k != "BROWSER").cloned().collect();
    next.push(("HOME".into(), tmp.to_string_lossy().into()));
    next.push(("BROWSER".into(), "/usr/bin/false".into()));
    Ok((Some(tmp), next))
}

fn usage_obj(u: &Value) -> Option<Value> {
    let o = u.as_object()?;
    let g = |k: &str| o.get(k).and_then(Value::as_i64).unwrap_or(0);
    let (i, out) = (g("input_tokens"), g("output_tokens"));
    let c = g("cached_input_tokens")
        + g("cache_read_tokens")
        + g("cache_read_input_tokens")
        + g("cache_creation_input_tokens");
    let tot = g("total_tokens").max(i + out + g("cache_read_input_tokens") + g("cache_creation_input_tokens"));
    (tot > 0).then(|| json!({"totalTokens": tot, "inputTokens": i, "outputTokens": out, "cachedInputTokens": c}))
}

#[derive(Default)]
pub struct StreamParser {
    session: String,
    bash: HashMap<String, String>,
    subagents: HashMap<String, String>,
}

fn file_change_summary(it: &Value) -> String {
    let tail = |p: &str| {
        let segs: Vec<&str> = p.split(['/', '\\']).filter(|x| !x.is_empty()).collect();
        if segs.len() >= 2 { format!("{}/{}", segs[segs.len() - 2], segs[segs.len() - 1]) } else { segs.last().copied().unwrap_or(p).into() }
    };
    if let Some(arr) = it["changes"].as_array().filter(|a| !a.is_empty()) {
        let mut parts = Vec::new();
        for ch in arr.iter().take(6) {
            let p = s(&ch["path"]);
            if p.is_empty() { continue; }
            let verb = match s(&ch["kind"]).to_ascii_lowercase().as_str() {
                "add" | "create" | "created" => "Created",
                "delete" | "remove" | "deleted" => "Deleted",
                "move" | "rename" | "renamed" => "Moved",
                _ => "Updated",
            };
            parts.push(format!("{verb} {}", tail(&p)));
        }
        if !parts.is_empty() {
            let more = if arr.len() > 6 { format!(" (+{} more)", arr.len() - 6) } else { String::new() };
            return format!("{}{more}", parts.join(", "));
        }
    }
    let p = ["path", "file_path", "filePath"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_default();
    if p.is_empty() { String::new() } else { format!("Updated {}", tail(&p)) }
}

fn subagent_status(raw: &str) -> &'static str {
    let low = raw.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "completed" | "done" | "closed" | "shutdown" | "succeeded") { "done" }
    else if matches!(low.as_str(), "failed" | "errored" | "error" | "interrupted" | "not_found") { "error" }
    else if matches!(low.as_str(), "idle" | "waiting") { "idle" }
    else { "working" }
}

impl StreamParser {
    fn session(&mut self, id: Option<&str>, out: &mut Vec<Ev>) {
        if let Some(id) = id {
            self.session = id.into();
            out.push(Ev::Session(id.into()));
        }
    }

    pub fn parse(&mut self, m: &Value) -> Vec<Ev> {
        let mut out = vec![];
        match m["type"].as_str().unwrap_or("") {
            "thread.started" => self.session(m["thread_id"].as_str(), &mut out),
            "item.started" | "item.updated" | "item.completed" => {
                let is_done = m["type"] == "item.completed";
                let it = &m["item"];
                match it["type"].as_str().unwrap_or("") {
                    "agent_message" | "agentMessage" if is_done => {
                        let t = text_of(&it["text"]);
                        if !t.is_empty() {
                            out.push(Ev::Text(t));
                        }
                    }
                    "reasoning" if is_done => {
                        let mut t = text_of(&it["text"]);
                        if t.trim().is_empty() {
                            t = text_of(&it["summary"]);
                        }
                        if !t.trim().is_empty() {
                            out.push(Ev::Log("thinking", t));
                        }
                    }
                    "command_execution" | "commandExecution" if is_done => {
                        let failed = it["exit_code"].as_i64().or(it["exitCode"].as_i64()).is_some_and(|c| c != 0)
                            || s(&it["status"]) == "failed";
                        let agg = {
                            let a = s(&it["aggregated_output"]);
                            if a.is_empty() {
                                s(&it["aggregatedOutput"])
                            } else {
                                a
                            }
                        };
                        out.push(Ev::Command {
                            text: format!("$ {}\n{}", s(&it["command"]), short(&agg, 3000)),
                            failed,
                        });
                    }
                    "file_change" | "fileChange" if is_done => {
                        let summary = file_change_summary(it);
                        if !summary.is_empty() { out.push(Ev::Log("files", summary)); }
                    }
                    "collab_agent_tool_call" | "collabToolCall" | "collab_tool_call" => {
                        let (tool, prompt, iid) = (s(&it["tool"]), short(s(&it["prompt"]).trim(), 320), s(&it["id"]));
                        let mut label = |tid: &str, nick: &str| {
                            let cur = self.subagents.entry(tid.into()).or_insert_with(|| {
                                let p = prompt.lines().next().unwrap_or("").trim();
                                if !nick.is_empty() { nick.into() } else if !p.is_empty() { short(p, 72) } else { format!("Subagent {}", short(tid, 12)) }
                            });
                            if !nick.is_empty() && cur.starts_with("Subagent ") { *cur = nick.into(); }
                            cur.clone()
                        };
                        if let Some(states) = it["agents_states"].as_object().or_else(|| it["agentsStates"].as_object()).filter(|m| !m.is_empty()) {
                            for (tid, st) in states {
                                let nick = ["nickname", "agent_nickname", "name"].iter().map(|k| s(&st[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                                let name = label(tid, &nick);
                                let msg = s(&st["message"]).trim().to_string();
                                out.push(Ev::Log("subagent", json!({"id":tid,"tool":tool,"name":name,"status":subagent_status(&s(&st["status"])),"prompt":prompt,"summary":short(&msg, 360)}).to_string()));
                            }
                        } else if !(it["receiver_thread_ids"].as_array().or_else(|| it["receiverThreadIds"].as_array()).is_none_or(|a| a.is_empty()) && (tool == "wait" || iid.starts_with("item_"))) {
                            let ids: Vec<String> = it["receiver_thread_ids"].as_array().or_else(|| it["receiverThreadIds"].as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
                            let st = if tool == "close_agent" { "done" } else if is_done && !matches!(tool.as_str(), "spawn_agent" | "send_input" | "send_message") { subagent_status(&s(&it["status"])) } else { "working" };
                            let nick = ["nickname", "agent_nickname", "receiver_agent_nickname"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                            for tid in if ids.is_empty() { vec![if iid.is_empty() { "subagent".into() } else { iid }] } else { ids } {
                                out.push(Ev::Log("subagent", json!({"id":tid,"tool":tool,"name":label(&tid, &nick),"status":st,"prompt":prompt,"summary":""}).to_string()));
                            }
                        }
                    }
                    "sub_agent_activity" | "subAgentActivity" => {
                        let tid = ["thread_id", "threadId", "agent_id", "agentId", "id"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_else(|| "subagent".into());
                        let summary = ["summary", "message", "text", "activity", "output_preview"].iter().map(|k| s(&it[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        let name = self.subagents.get(&tid).cloned().unwrap_or_else(|| { let t = s(&it["task_name"]); if !t.is_empty() { short(&t, 72) } else { format!("Subagent {}", short(&tid, 12)) } });
                        out.push(Ev::Log("subagent", json!({"id":tid,"tool":"activity","name":name,"status":subagent_status(&s(&it["status"])),"summary":short(summary.trim(), 360)}).to_string()));
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                if !self.session.is_empty() {
                    if let Some(u) = usage_obj(&m["usage"]) {
                        out.push(Ev::Usage(self.session.clone(), u));
                    }
                }
            }
            "turn.failed" => out.push(Ev::Error(s(&m["error"]["message"]))),
            "system" if m["subtype"] == "init" => self.session(m["session_id"].as_str(), &mut out),
            "assistant" if m["parent_tool_use_id"].is_null() => {
                for b in m["message"]["content"].as_array().into_iter().flatten() {
                    let i = &b["input"];
                    match (b["type"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")) {
                        ("text", _) => {
                            let t = text_of(&b["text"]);
                            if !t.trim().is_empty() {
                                out.push(Ev::Text(t));
                            }
                        }
                        ("thinking", _) => {
                            let t = text_of(&b["thinking"]);
                            if !t.trim().is_empty() {
                                out.push(Ev::Log("thinking", t));
                            }
                        }
                        ("tool_use", "Bash") => {
                            self.bash.insert(text_of(&b["id"]), text_of(&i["command"]));
                        }
                        ("tool_use", "Edit" | "Write" | "MultiEdit") => {
                            out.push(Ev::Log("files", text_of(&i["file_path"])))
                        }
                        ("tool_use", "WebSearch") => out.push(Ev::Log("search", text_of(&i["query"]))),
                        ("tool_use", "Agent" | "Task") => {
                            let sid = text_of(&b["id"]);
                            let desc = text_of(&i["description"]);
                            let prompt = short(text_of(&i["prompt"]).trim(), 320);
                            let name = if !desc.trim().is_empty() { short(desc.trim(), 72) } else if !prompt.is_empty() { short(prompt.lines().next().unwrap_or(&prompt), 72) } else { "Subagent".into() };
                            if !sid.is_empty() { self.subagents.insert(sid.clone(), name.clone()); }
                            out.push(Ev::Log("subagent", json!({"id":sid,"tool":"spawn_agent","name":name,"status":"working","prompt":prompt,"summary":text_of(&i["subagent_type"])}).to_string()));
                        }
                        _ => {}
                    }
                }
            }
            "assistant" => {
                let pid = s(&m["parent_tool_use_id"]);
                if !pid.is_empty() {
                    let name = self.subagents.get(&pid).cloned().unwrap_or_else(|| format!("Subagent {}", short(&pid, 12)));
                    for b in m["message"]["content"].as_array().into_iter().flatten() {
                        let summary = match b["type"].as_str().unwrap_or("") {
                            "text" => short(text_of(&b["text"]).trim(), 320),
                            "tool_use" => format!("Running {}", s(&b["name"])),
                            _ => String::new(),
                        };
                        if !summary.is_empty() {
                            out.push(Ev::Log("subagent", json!({"id":pid,"tool":"activity","name":name,"status":"working","summary":summary}).to_string()));
                        }
                    }
                }
            }
            "user" if m["parent_tool_use_id"].is_null() => {
                for b in m["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] == "tool_result" {
                        let tuid = text_of(&b["tool_use_id"]);
                        if let Some(cmd) = self.bash.remove(&tuid) {
                            out.push(Ev::Command {
                                text: format!("$ {cmd}\n{}", short(&text_of(&b["content"]), 3000)),
                                failed: b["is_error"] == true,
                            });
                        } else if let Some(name) = self.subagents.get(&tuid).cloned() {
                            let status = if b["is_error"] == true { "error" } else { "done" };
                            out.push(Ev::Log("subagent", json!({"id":tuid,"tool":"result","name":name,"status":status,"summary":short(text_of(&b["content"]).trim(), 360)}).to_string()));
                        }
                    }
                }
            }
            "result" => {
                let sub = m["subtype"].as_str().unwrap_or("");
                if m["is_error"] == true || sub.starts_with("error") {
                    let r = text_of(&m["result"]);
                    out.push(Ev::Error(if r.is_empty() { sub.into() } else { r }));
                }
            }
            "" => match m["event"].as_str().unwrap_or("") {
                "init" => self.session(m["conversation_id"].as_str(), &mut out),
                "step_update" if m["step_update"]["state"] == "DONE" => {
                    let su = &m["step_update"];
                    match su["step_type"].as_str().unwrap_or("") {
                        "run_command" => out.push(Ev::Command {
                            text: format!("$ {}", s(&su["command"])),
                            failed: su["exit_code"].as_i64().is_some_and(|c| c != 0),
                        }),
                        "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
                            out.push(Ev::Log("files", s(&su["path"])))
                        }
                        "thinking" | "thought" => {
                            let t = ["thinking", "thought", "text", "message"]
                                .into_iter()
                                .map(|k| text_of(&su[k]))
                                .find(|v| !v.trim().is_empty())
                                .unwrap_or_default();
                            if !t.is_empty() {
                                out.push(Ev::Log("thinking", t));
                            }
                        }
                        _ => {
                            let thought = ["thinking", "thought"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            if !thought.is_empty() { out.push(Ev::Log("thinking", thought)); }
                            let stype = su["step_type"].as_str().unwrap_or("").to_ascii_lowercase();
                            if !stype.contains("tool") && !stype.contains("command") && !stype.contains("file") {
                                let resp = ["response", "assistant_response", "message", "text"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                if !resp.is_empty() && ended(&resp).is_none() { out.push(Ev::Text(resp)); }
                            }
                        }
                    }
                }
                "result" => {
                    let r = &m["result"];
                    if self.session.is_empty() {
                        self.session(r["conversation_id"].as_str(), &mut out);
                    }
                    if !self.session.is_empty() {
                        if let Some(u) = usage_obj(&r["usage"]) {
                            out.push(Ev::Usage(self.session.clone(), u));
                        }
                    }
                    let st = s(&r["status"]);
                    if !st.is_empty() && st != "SUCCESS" {
                        let err = s(&r["error"]);
                        out.push(Ev::Error(if err.is_empty() { st } else { err }));
                    } else {
                        let resp = text_of(&r["response"]);
                        if !resp.trim().is_empty() && ended(&resp).is_none() { out.push(Ev::Text(resp)); }
                        if r["structured_output"].is_object() { out.push(Ev::Text(r["structured_output"].to_string())); }
                        else if !text_of(&r["response"]).trim().is_empty() && ended(&text_of(&r["response"])).is_some() { out.push(Ev::Text(text_of(&r["response"]))); }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        out
    }
}

fn plan_err(who: &str, out: &str, err: &str, e: String) -> String {
    if out.trim().is_empty() && !err.trim().is_empty() {
        format!("{who} failed: {}", err.trim())
    } else {
        e
    }
}

pub struct PlanOpts<'a> {
    pub prompt: &'a str,
    pub schema: &'a Value,
    pub input: &'a str,
    pub mcp_url: Option<&'a str>,
    pub selection: (&'a str, &'a str),
    pub timeout_secs: u64,
    pub read_only: bool,
}

pub(super) fn agy_model_args(cmd: &mut Command, model: &str, effort: &str) {
    cmd.args(["--model", model]);
    if super::agy_needs_effort_flag(model) {
        cmd.args(["--effort", effort]);
    }
}

pub fn plan(eng: &Engine, cwd: &Path, state: &Path, o: PlanOpts<'_>) -> Result<(Value, Option<Value>), String> {
    let (prompt, schema, input, mcp_url, selection, timeout_secs, read_only) =
        (o.prompt, o.schema, o.input, o.mcp_url, o.selection, o.timeout_secs, o.read_only);
    let sf = state.join(format!("plan-schema-{}.json", unique_tag()));
    match eng {
        Engine::Claude { cmd, env } => {
            let mut c = base_cmd(cmd, env, cwd);
            c.args([
                "-p",
                "--output-format",
                "json",
                "--json-schema",
                &schema.to_string(),
                "--model",
                selection.0,
                "--effort",
                selection.1,
                "--append-system-prompt",
                prompt,
                "--strict-mcp-config",
                "--no-session-persistence",
                "--settings",
                NO_HOOKS,
            ]);
            if read_only {
                c.args(["--tools", ""]);
            } else {
                c.args(["--permission-mode", "bypassPermissions", "--dangerously-skip-permissions"]);
            }
            if let Some(u) = mcp_url {
                c.args(["--mcp-config", &json!({"mcpServers":{"hive":{"type":"http","url":u}}}).to_string()]);
            }
            let (out, err) = run_timed(c, input, timeout_secs)?;
            parse_claude_plan(&out).map_err(|e| plan_err("Claude Code", &out, &err, e))
        }
        Engine::Codex { cmd, env } => {
            std::fs::write(&sf, schema.to_string()).map_err(|e| e.to_string())?;
            let mut c = base_cmd(cmd, env, cwd);
            c.args([
                "exec",
                "--json",
                "--ignore-user-config",
                "--ephemeral",
                "--skip-git-repo-check",
                "-C",
                &cwd.to_string_lossy(),
                "-m",
                selection.0,
                "-c",
                &format!("model_reasoning_effort=\"{}\"", selection.1),
                "--output-schema",
                &sf.to_string_lossy(),
            ]);
            if read_only {
                c.args(["--sandbox", "read-only"]);
            } else {
                c.arg("--dangerously-bypass-approvals-and-sandbox");
            }
            if let Some(u) = mcp_url {
                c.args([
                    "-c",
                    &format!("mcp_servers.hive.url=\"{u}\""),
                    "-c",
                    "mcp_servers.hive.tool_timeout_sec=1200",
                ]);
            }
            c.arg("-");
            let res = run_timed(c, &format!("{prompt}\n\n{input}"), timeout_secs);
            std::fs::remove_file(&sf).ok();
            let (out, err) = res?;
            let (mut p, mut last, mut usage, mut fail) = (StreamParser::default(), String::new(), None, None);
            for ev in out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).flat_map(|v| p.parse(&v)) {
                match ev {
                    Ev::Text(t) => last = t,
                    Ev::Usage(_, u) => usage = Some(u),
                    Ev::Error(e) => fail = Some(e),
                    _ => {}
                }
            }
            if let Some(e) = fail {
                return Err(format!("planner error: {e}"));
            }
            parse_json_text(&last).map(|v| (v, usage)).map_err(|e| plan_err("Codex", &last, &err, e))
        }
        Engine::Antigravity { cmd, env } => {
            std::fs::write(&sf, schema.to_string()).map_err(|e| e.to_string())?;
            let (agy_home, e) = agy_env(state, env, &crate::api::random(12), mcp_url)?;
            let mut c = base_cmd(cmd, &e, cwd);
            c.args(["--output-format", "json", "--json-schema", &sf.to_string_lossy(), "--disable-slash-commands"]);
            agy_model_args(&mut c, selection.0, selection.1);
            c.args(["--print", &short(&format!("{prompt}\n\n{input}"), 110_000)]);
            if !read_only {
                c.arg("--dangerously-skip-permissions");
            }
            let res = run_timed(c, "", timeout_secs);
            std::fs::remove_file(&sf).ok();
            if let Some(h) = agy_home {
                std::fs::remove_dir_all(h).ok();
            }
            let (out, err) = res?;
            parse_agy_plan(&out).map_err(|e| plan_err("Antigravity", &out, &err, e))
        }
    }
}

fn run_timed(mut c: Command, input: &str, secs: u64) -> Result<(String, String), String> {
    if input.is_empty() {
        return hive_protocol::run_timed_cmd(c, secs)
            .map(|(_, o, e)| (o, e))
            .map_err(|e| if e.starts_with("timed out") { "the planner took too long".into() } else { format!("couldn't spawn planner: {e}") });
    }
    let mut child = c.spawn().map_err(|e| format!("couldn't spawn planner: {e}"))?;
    let (mut stdin, mut stdout, mut stderr) =
        (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let data = input.to_string();
    std::thread::spawn(move || {
        if !data.is_empty() {
            stdin.write_all(data.as_bytes()).ok();
        }
    });
    let ((tx, rx), (etx, erx)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || {
        let mut s = String::new();
        stdout.read_to_string(&mut s).ok();
        tx.send(s).ok();
    });
    std::thread::spawn(move || {
        let mut s = String::new();
        stderr.read_to_string(&mut s).ok();
        etx.send(s).ok();
    });
    let got = rx.recv_timeout(Duration::from_secs(secs));
    child.kill().ok();
    child.wait().ok();
    Ok((
        got.map_err(|_| "the planner took too long".to_string())?,
        erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default(),
    ))
}

fn extract_plan(r: &Value, key: &str) -> Result<(Value, Option<Value>), String> {
    let usage = usage_obj(&r["usage"]);
    if r["structured_output"].is_object() {
        Ok((r["structured_output"].clone(), usage))
    } else {
        parse_json_text(&text_of(&r[key])).map(|v| (v, usage))
    }
}

pub fn parse_agy_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    let r: Value = serde_json::from_str(t).or_else(|_| {
        t.lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .ok_or_else(|| format!("Antigravity said: {t}"))
    })?;
    let st = s(&r["status"]);
    if !st.is_empty() && st != "SUCCESS" {
        let msg = s(&r["error"]);
        return Err(format!("planner error: {}", if msg.is_empty() { st } else { msg }));
    }
    extract_plan(&r, "response")
}

pub fn parse_claude_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    let parsed: Value = serde_json::from_str(t).or_else(|_| {
        t.lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v["type"] == "result"))
            .ok_or_else(|| format!("Claude Code said: {t}"))
    })?;
    let r = match &parsed {
        Value::Array(items) => {
            items.iter().rev().find(|v| v["type"] == "result").or_else(|| items.last()).ok_or("empty event list")?
        }
        other => other,
    };
    let sub = r["subtype"].as_str().unwrap_or("");
    if r["is_error"] == true || sub.starts_with("error") {
        let msg = text_of(&r["result"]);
        return Err(format!("planner error: {}", if msg.is_empty() { sub } else { &msg }));
    }
    extract_plan(r, "result")
}

impl Hive {
    pub(super) fn spawn_turn(self: &Arc<Self>, agent: i64, text: String) {
        if self.is_stub() {
            let tid = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).unwrap_or(0);
            self.log(agent, tid, 0, "model input", &text);
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = me.run_worker_turn(agent, &text) {
                let tid = me
                    .db
                    .get("select task_id from agents where id=?", args!(agent))
                    .and_then(|r| r["task_id"].as_i64())
                    .unwrap_or(0);
                me.db.run(
                    "update tasks set status='needs', why=?, need='Send a message to retry.', updated=? where id=?",
                    args!(format!("Hive couldn't run worker: {e}"), now(), tid),
                );
                me.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                me.log(agent, tid, 0, "hive", &format!("Couldn't run the worker: {e}"));
                me.bump();
            }
        });
    }

    fn run_worker_turn(self: &Arc<Self>, agent: i64, text: &str) -> Result<(), String> {
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let task = self.db.get("select * from tasks where id=?", args!(a["task_id"].clone())).ok_or("no such task")?;
        let tid = task["id"].as_i64().unwrap_or(0);
        let eng = self.resolve_engine(&s(&task["provider"]))?;
        let (cwd, token) = (self.cwd(&task), crate::api::random(24));
        if let Ok(o) = Command::new("git").args(["-C", &cwd.to_string_lossy(), "rev-parse", "HEAD"]).output() {
            if o.status.success() {
                let sha = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !sha.is_empty() {
                    let mut m = self.evidence.lock().unwrap();
                    let ev = m.entry(agent).or_default();
                    if ev.base_head.is_none() {
                        ev.base_head = Some(sha);
                    }
                }
            }
        }
        let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
        let want_tools = names(&self.tools_for(&self.task_kinds(&task)));
        let thread = s(&a["thread"]);
        let thread_tok = (!thread.is_empty()).then(|| serde_json::from_str::<Value>(&s(&a["usage"])).ok().and_then(|u| u[&thread]["total"].as_i64()).unwrap_or(0)).unwrap_or(0);
        let rollover = matches!(eng, Engine::Antigravity { .. }) && thread_tok > 700_000;
        let fresh = thread.is_empty() || rollover || s(&a["tools"]) != want_tools;
        if rollover {
            self.db.run("update agents set thread=NULL where id=?", args!(agent));
            self.log(agent, tid, 0, "hive", &format!("Context reached {}k tokens — rolling over cleanly to a fresh thread.", thread_tok / 1000));
        }
        let sys = if !fresh {
            self.db
                .get("select text from log where agent_id=? and task_id=? and who='session input' order by id desc limit 1", args!(agent, tid))
                .map(|r| s(&r["text"]))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("{}\n\n{MCP_NOTES}", self.instructions(&task)))
        } else {
            let s = format!("{}\n\n{MCP_NOTES}", self.instructions(&task));
            self.log(agent, tid, 0, "session input", &s);
            s
        };
        self.log(agent, tid, 0, "model input", text);
        let family = super::model_family(&eng, &model);
        self.db
            .run("update agents set tools=?, model=?, effort=?, status='working', updated=? where id=?", args!(want_tools, family, effort, now(), agent));
        self.mcp.lock().unwrap().insert(token.clone(), agent);
        let mcp_url = format!("{}/mcp/{token}", self.local);
        let schema_file = self.state.join(format!("end-schema-{agent}-{}.json", unique_tag()));
        let mut agy_home: Option<PathBuf> = None;
        let (mut cmd, prompt) = match &eng {
            Engine::Claude { cmd, env } => {
                let mut c = base_cmd(cmd, env, &cwd);
                let worker_settings = worker_hook_settings();
                c.env("HIVE_AGENT_ID", agent.to_string());
                c.args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                    "--strict-mcp-config",
                    "--settings",
                    &worker_settings,
                    "--model",
                    &model,
                    "--effort",
                    &effort,
                    "--append-system-prompt",
                    &sys,
                    "--mcp-config",
                    &json!({"mcpServers":{"hive":{"type":"http","url":mcp_url}}}).to_string(),
                ]);
                if !fresh {
                    c.args(["--resume", &thread]);
                }
                (c, text.to_string())
            }
            Engine::Codex { cmd, env } => {
                std::fs::write(&schema_file, end_schema().to_string()).ok();
                let mut c = base_cmd(cmd, env, &cwd);
                c.arg("exec");
                if !fresh {
                    c.arg("resume");
                }
                c.args([
                    "--json",
                    "--ignore-user-config",
                    "--skip-git-repo-check",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "-m",
                    &model,
                    "-c",
                    &format!("model_reasoning_effort=\"{effort}\""),
                    "-c",
                    &format!("mcp_servers.hive.url=\"{mcp_url}\""),
                    "-c",
                    "mcp_servers.hive.tool_timeout_sec=1200",
                    "--output-schema",
                    &schema_file.to_string_lossy(),
                ]);
                if fresh {
                    c.args(["-C", &cwd.to_string_lossy(), "-"]);
                    (c, format!("{sys}\n\n{text}"))
                } else {
                    c.args([&thread, "-"]);
                    (c, text.to_string())
                }
            }
            Engine::Antigravity { cmd, env } => {
                std::fs::write(&schema_file, end_schema().to_string()).ok();
                let (h, e) = agy_env(&self.state, env, &token, Some(&mcp_url))?;
                agy_home = h;
                let mut c = base_cmd(cmd, &e, &cwd);
                c.args(["--output-format", "stream-json", "--dangerously-skip-permissions", "--disable-slash-commands", "--json-schema", &schema_file.to_string_lossy()]);
                agy_model_args(&mut c, &model, &effort);
                if !fresh {
                    c.args(["--conversation", &thread]);
                }
                let body = if rollover { format!("Context rolled over cleanly to a fresh thread — check saved Hive objects/memory/files and continue without duplicating saved items.\n\n{text}") } else { text.to_string() };
                let msg = if fresh { format!("{sys}\n\n{body}") } else { body };
                c.args(["--print", &short(&msg, 110_000)]);
                (c, String::new())
            }
        };
        let mut child = cmd.spawn().map_err(|e| {
            self.mcp.lock().unwrap().remove(&token);
            std::fs::remove_file(&schema_file).ok();
            if let Some(h) = &agy_home {
                std::fs::remove_dir_all(h).ok();
            }
            format!("couldn't start {}: {e}", Self::engine_id(&eng))
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            if !prompt.is_empty() {
                std::thread::spawn(move || {
                    stdin.write_all(prompt.as_bytes()).ok();
                });
            }
        }
        let stdout = child.stdout.take().unwrap();
        let stderr_join = child.stderr.take().map(|err| {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = Vec::new();
                err.take(4096).read_to_end(&mut buf).ok();
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });
        let slot = Arc::new(Mutex::new(Some(child)));
        self.running.lock().unwrap().insert(agent, slot.clone());
        let mut parser = StreamParser::default();
        let mut err_msg: Option<String> = None;
        let mut raw_out = String::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                let t = line.trim();
                if !t.is_empty() && !t.starts_with("Warning:") {
                    raw_out = short(t, 400);
                }
                continue;
            };
            for ev in parser.parse(&v) {
                match ev {
                    Ev::Session(sid) => {
                        self.db.run("update agents set thread=? where id=?", args!(sid, agent));
                    }
                    Ev::Usage(sid, u) => self.db.save_usage(&sid, agent, &u),
                    Ev::Text(t) => {
                        let (clean, end_json) = crate::hive::split_trailing_end_turn(&t);
                        if let Some(j) = end_json {
                            self.last.lock().unwrap().insert(agent, j);
                        }
                        if !clean.is_empty() {
                            let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(tid)).map(|r| s(&r["text"])).unwrap_or_default();
                            if prev.trim() != clean { self.log(agent, tid, 0, "agent", clean); }
                        }
                    }
                    Ev::Command { text, failed } => {
                        let cmd_line = text.lines().next().unwrap_or("").trim_start_matches("$ ");
                        self.record_evidence(agent, false, cmd_line, failed.then(|| short(&text, 200)));
                        if !text.is_empty() {
                            self.log(agent, tid, 0, "command", &text);
                        }
                    }
                    Ev::Log(who, t) => {
                        if who == "files" {
                            self.record_evidence(agent, true, "", None);
                        }
                        if !t.is_empty() {
                            self.log(agent, tid, 0, who, &t);
                        }
                    }
                    Ev::Error(e) => err_msg = Some(e),
                }
            }
        }
        let interrupted = {
            let mut running = self.running.lock().unwrap();
            if running.get(&agent).is_some_and(|current| Arc::ptr_eq(current, &slot)) {
                running.remove(&agent);
                false
            } else {
                true
            }
        };
        let exit_ok = slot.lock().unwrap().take().and_then(|mut c| c.wait().ok()).is_none_or(|st| st.success());
        let stderr_tail = stderr_join.and_then(|h| h.join().ok()).unwrap_or_default();
        self.mcp.lock().unwrap().remove(&token);
        std::fs::remove_file(&schema_file).ok();
        if let Some(h) = &agy_home {
            std::fs::remove_dir_all(h).ok();
        }
        if !interrupted {
            self.release_all(agent);
        }
        let turn_err = err_msg.or_else(|| {
            (!interrupted && !exit_ok).then(|| {
                if !stderr_tail.is_empty() {
                    short(&stderr_tail, 600)
                } else if !raw_out.is_empty() {
                    raw_out
                } else {
                    "Agent process exited with a non-zero status".into()
                }
            })
        });
        if let Some(e) = &turn_err {
            self.log(agent, tid, 0, "hive", &format!("Turn failed: {e}"));
        }
        self.after_turn(agent, tid, if interrupted { "interrupted" } else { "completed" }, turn_err.as_deref());
        Ok(())
    }

}
