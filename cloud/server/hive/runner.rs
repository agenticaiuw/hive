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

fn pair_diff_lines(old_s: &str, new_s: &str) -> (usize, usize) {
    if old_s.is_empty() && new_s.is_empty() { return (0, 0); }
    let old_lines: Vec<&str> = old_s.lines().collect();
    let new_lines: Vec<&str> = new_s.lines().collect();
    let mut pre = 0usize;
    while pre < old_lines.len() && pre < new_lines.len() && old_lines[pre] == new_lines[pre] { pre += 1; }
    let mut suf = 0usize;
    while pre + suf < old_lines.len() && pre + suf < new_lines.len()
        && old_lines[old_lines.len() - 1 - suf] == new_lines[new_lines.len() - 1 - suf] { suf += 1; }
    (new_lines.len().saturating_sub(pre + suf), old_lines.len().saturating_sub(pre + suf))
}

fn diff_line_counts(args: &Value) -> (usize, usize) {
    fn str_of(v: &Value) -> &str { v.as_str().unwrap_or("") }
    if let Some(arr) = args["Edits"].as_array().or_else(|| args["edits"].as_array()) {
        return arr.iter().fold((0, 0), |(a, r), e| {
            let old_s = [str_of(&e["Target"]), str_of(&e["old_string"]), str_of(&e["TargetContent"])].into_iter().find(|x| !x.is_empty()).unwrap_or("");
            let new_s = [str_of(&e["Replacement"]), str_of(&e["new_string"]), str_of(&e["ReplacementContent"])].into_iter().find(|x| !x.is_empty()).unwrap_or("");
            let (da, dr) = pair_diff_lines(old_s, new_s);
            (a + da, r + dr)
        });
    }
    let old_s = [str_of(&args["Target"]), str_of(&args["old_string"]), str_of(&args["TargetContent"])].into_iter().find(|x| !x.is_empty()).unwrap_or("");
    let new_s = [str_of(&args["Replacement"]), str_of(&args["new_string"]), str_of(&args["ReplacementContent"]), str_of(&args["Content"]), str_of(&args["content"])].into_iter().find(|x| !x.is_empty()).unwrap_or("");
    pair_diff_lines(old_s, new_s)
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
    if let Some(start) = t.find("```") {
        let rest = &t[start + 3..];
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        let inside = body.split("```").next().unwrap_or(body).trim();
        if let Ok(v) = serde_json::from_str::<Value>(inside) {
            return Ok(v);
        }
    }
    if let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) {
        if b > a {
            if let Ok(v) = serde_json::from_str::<Value>(&t[a..=b]) {
                return Ok(v);
            }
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
    step_seq: u64,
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
            "turn.failed" => {
                // Codex sometimes wraps the provider's JSON error in a string.
                // Surface its message instead of a payload hidden by task previews.
                let raw = s(&m["error"]["message"]);
                let message = serde_json::from_str::<Value>(&raw).ok()
                    .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                    .filter(|msg| !msg.trim().is_empty());
                out.push(Ev::Error(message.unwrap_or(raw)));
            }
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
                            let path = text_of(&i["file_path"]);
                            let (add, rem) = diff_line_counts(i);
                            let kind = if b["name"] == "Write" { "create" } else { "edit" };
                            out.push(Ev::Log("files", json!({"path": path, "kind": kind, "added": add, "removed": rem}).to_string()));
                        }
                        ("tool_use", "Read" | "Grep" | "Glob") => {
                            let target = ["file_path", "pattern", "path"].iter().map(|k| s(&i[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            let mut a = serde_json::Map::new();
                            if !target.is_empty() { a.insert("path".into(), json!(short(&target, 160))); }
                            out.push(Ev::Log("tool-item", json!({"id": text_of(&b["id"]), "tool": s(&b["name"]).to_ascii_lowercase(), "arguments": Value::Object(a), "status": "completed"}).to_string()));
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
                "step_update" => {
                    let su = &m["step_update"];
                    let state = s(&su["state"]);
                    let stype_raw = s(&su["step_type"]);
                    let stype = stype_raw.to_ascii_lowercase();
                    let tinfo = if su["tool_info"].is_object() { &su["tool_info"] } else { &Value::Null };
                    let tname = ["tool_name", "tool", "name"].iter().map(|k| s(&su[*k]))
                        .chain(["name", "tool_name"].iter().map(|k| s(&tinfo[*k])))
                        .find(|v| !v.is_empty()).unwrap_or_default();
                    let args = if tinfo["parameters"].is_object() { &tinfo["parameters"] }
                        else if tinfo["arguments"].is_object() { &tinfo["arguments"] }
                        else if su["arguments"].is_object() { &su["arguments"] }
                        else if su["args"].is_object() { &su["args"] }
                        else { su };
                    let res = if tinfo.is_object() { tinfo }
                        else if su["result"].is_object() { &su["result"] }
                        else { su };
                    let is_agy_sub = matches!(stype.as_str(), "invoke_subagent" | "subagent" | "sub_agent" | "send_message")
                        || matches!(tname.as_str(), "invoke_subagent" | "send_message" | "manage_subagents");
                    if is_agy_sub {
                        let parent_id = self.session.trim();
                        let res_text = ["output", "response", "text", "content"].iter().map(|k| text_of(&res[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        let parsed_cid = serde_json::from_str::<Value>(&res_text).ok().and_then(|v| {
                            ["conversationId", "conversation_id", "subagent_conversation_id"].iter().map(|k| s(&v[*k])).find(|x| !x.is_empty() && x != parent_id)
                        }).unwrap_or_default();
                        let cid = ["subagent_conversation_id", "conversationId", "conversation_id", "recipient", "Recipient", "id"]
                            .iter().map(|k| s(&res[*k])).chain(["Recipient", "recipient", "conversationId", "conversation_id"].iter().map(|k| s(&args[*k])))
                            .chain(std::iter::once(parsed_cid))
                            .find(|v| !v.trim().is_empty() && v.trim() != parent_id)
                            .unwrap_or_default();
                        if !cid.is_empty() {
                            let role = ["Role", "role", "TypeName", "type_name", "name"].iter().map(|k| s(&args[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            let prompt = short(["Prompt", "prompt", "Message", "message"].iter().map(|k| s(&args[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default().trim(), 320);
                            let name = self.subagents.entry(cid.clone()).or_insert_with(|| {
                                if !role.is_empty() { short(&role, 72) }
                                else if !prompt.is_empty() { short(prompt.lines().next().unwrap_or(&prompt), 72) }
                                else { format!("Subagent {}", short(&cid, 10)) }
                            }).clone();
                            let st = if state == "DONE" { subagent_status(&s(&res["status"])) } else { "working" };
                            let sum = ["summary", "output", "response", "text", "message"].iter().map(|k| text_of(&res[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            out.push(Ev::Log("subagent", json!({"id":cid,"tool":if tname.is_empty() { stype_raw } else { tname },"name":name,"status":st,"prompt":prompt,"summary":short(sum.trim(), 360)}).to_string()));
                        }
                    } else if matches!(state.as_str(), "DONE" | "ERROR") {
                        let tool_key = if !tname.is_empty() { tname.as_str() } else { stype_raw.as_str() };
                        self.step_seq += 1;
                        let step_id = ["step_id", "id"].iter().map(|k| s(&su[*k])).find(|v| !v.is_empty())
                            .unwrap_or_else(|| format!("{tool_key}-{}", su["step_index"].as_i64().unwrap_or(self.step_seq as i64)));
                        let is_err = state == "ERROR" || su["exit_code"].as_i64().is_some_and(|c| c != 0) || res["error"].is_object();
                        let raw_out = ["output", "stdout", "result", "text"].iter().map(|k| text_of(&res[*k]))
                            .chain(std::iter::once(s(&res["error"]["message"])))
                            .find(|v| !v.trim().is_empty()).unwrap_or_default();
                        match tool_key {
                            "run_command" => {
                                let cmd = ["CommandLine", "command", "toolSummary"].iter().map(|k| s(&args[*k]))
                                    .chain(["command", "CommandLine", "summary", "title"].iter().map(|k| s(&su[*k])))
                                    .find(|v| !v.trim().is_empty()).unwrap_or_default();
                                if !cmd.is_empty() {
                                    let body = if raw_out.is_empty() { format!("$ {}", short(&cmd, 600)) } else { format!("$ {}\n{}", short(&cmd, 600), short(&raw_out, 12_000)) };
                                    out.push(Ev::Command { text: body, failed: is_err });
                                } else {
                                    out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":"run_command","arguments":args,"output":short(&raw_out, 12_000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                                }
                            }
                            "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
                                let path = ["Path", "path", "TargetFile", "file_path"].iter().map(|k| s(&args[*k]))
                                    .chain(["path", "Path", "TargetFile", "summary", "title"].iter().map(|k| s(&su[*k])))
                                    .find(|v| !v.trim().is_empty()).unwrap_or_default();
                                let (add, rem) = diff_line_counts(args);
                                let kind = if tool_key.starts_with("write") { "create" } else { "edit" };
                                if !path.is_empty() {
                                    out.push(Ev::Log("files", json!({"path": path, "kind": kind, "added": add, "removed": rem, "output": short(&raw_out, 2000)}).to_string()));
                                } else {
                                    out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tool_key,"arguments":{"added":add,"removed":rem},"output":short(&raw_out, 2000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                                }
                            }
                            "read_file" | "view_file" | "search_web" | "grep_search" | "find_by_name" | "list_dir" => {
                                let target = ["Path", "path", "file_path", "query", "Query", "Pattern", "SearchPath", "DirectoryPath", "summary", "title"].iter().map(|k| s(&args[*k]))
                                    .chain(["path", "query", "summary", "title"].iter().map(|k| s(&su[*k])))
                                    .find(|v| !v.trim().is_empty()).unwrap_or_default();
                                let mut arg_obj = serde_json::Map::new();
                                if !target.is_empty() { arg_obj.insert("path".into(), json!(short(&target, 240))); }
                                if let Some(sl) = args["StartLine"].as_i64() { arg_obj.insert("start_line".into(), json!(sl)); }
                                if let Some(el) = args["EndLine"].as_i64() { arg_obj.insert("end_line".into(), json!(el)); }
                                out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tool_key,"arguments":Value::Object(arg_obj),"output":short(&raw_out, 6000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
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
                                if stype == "tool" && !tname.is_empty() && tname != "call_mcp_tool" && tname != "finish" {
                                    out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tname,"arguments":args,"output":short(&raw_out, 6000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                                } else if !stype.contains("tool") && !stype.contains("command") && !stype.contains("file") {
                                    let resp = ["response", "assistant_response", "message", "text"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                    if !resp.is_empty() && ended(&resp).is_none() { out.push(Ev::Text(resp)); }
                                }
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
    let err_t = err.trim();
    if !err_t.is_empty() && (out.trim().is_empty() || e == "empty planner answer") {
        format!("{who} failed: {}", short(err_t, 200))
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

fn extract_attachment_paths(prompt: &str, input: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut imgs: Vec<PathBuf> = Vec::new();
    let mut add = |raw: &str| {
        let p = PathBuf::from(raw.trim().trim_matches('"').trim_matches('\''));
        if !p.is_file() { return; }
        if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
            let pb = parent.to_path_buf();
            if !dirs.contains(&pb) { dirs.push(pb); }
        }
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "heic" | "heif" | "bmp") && !imgs.contains(&p) {
            imgs.push(p);
        }
    };
    for text in [prompt, input] {
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("Attachment:") { add(rest); }
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(input) {
        for path in v["EXPLICIT_OWNER_COMMITMENTS"]["attached_files"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            add(path);
        }
    }
    (dirs, imgs)
}

pub(super) fn agy_model_args(cmd: &mut Command, model: &str, effort: &str) {
    let clean = super::model_routing::canonicalize_display_model(model);
    let eff = super::model_routing::extract_inline_effort(model).unwrap_or(effort);
    let final_model = if clean != model && !eff.is_empty() && super::agy_needs_effort_flag(&clean) {
        format!("{clean}-{eff}")
    } else {
        clean
    };
    cmd.args(["--model", &final_model]);
    if super::agy_needs_effort_flag(&final_model) {
        cmd.args(["--effort", eff]);
    }
}

pub fn plan(eng: &Engine, cwd: &Path, state: &Path, o: PlanOpts<'_>) -> Result<(Value, Option<Value>), String> {
    let (prompt, schema, input, mcp_url, selection, timeout_secs, read_only) =
        (o.prompt, o.schema, o.input, o.mcp_url, o.selection, o.timeout_secs, o.read_only);
    let sf = state.join(format!("plan-schema-{}.json", unique_tag()));
    let (att_dirs, att_imgs) = extract_attachment_paths(prompt, input);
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
                let needs_read = !att_dirs.is_empty() || input.contains("Attachment:") || prompt.contains("ATTACHED OWNER IMAGES/FILES") || prompt.contains("inspect the listed changed files");
                c.args(["--tools", if needs_read { "Read" } else { "" }]);
            } else {
                c.args(["--permission-mode", "bypassPermissions", "--dangerously-skip-permissions"]);
            }
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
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
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
            for img in &att_imgs {
                c.args(["-i", &img.to_string_lossy()]);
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
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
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

fn run_timed(c: Command, input: &str, secs: u64) -> Result<(String, String), String> {
    if input.is_empty() {
        return hive_protocol::run_timed_cmd(c, secs)
            .map(|(_, o, e)| (o, e))
            .map_err(|e| if e.starts_with("timed out") { "the planner took too long".into() } else { format!("couldn't spawn planner: {e}") });
    }
    let mut guard = hive_protocol::process::ProcessGroupGuard::spawn(c)
        .map_err(|e| format!("couldn't spawn planner: {e}"))?;
    let (mut stdin, mut stdout, mut stderr) = {
        let child = guard.child_mut().unwrap();
        (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap())
    };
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
    guard.terminate_now();
    Ok((
        got.map_err(|_| "the planner took too long".to_string())?,
        erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default(),
    ))
}

fn extract_plan(r: &Value, key: &str) -> Result<(Value, Option<Value>), String> {
    let usage = usage_obj(&r["usage"]);
    if r["structured_output"].is_object() {
        return Ok((r["structured_output"].clone(), usage));
    }
    let mut last_err = None;
    for k in [key, "response", "result", "output", "data", "text", "message"] {
        let v = &r[k];
        if v.is_object() {
            return Ok((v.clone(), usage));
        }
        let txt = text_of(v);
        if !txt.trim().is_empty() {
            match parse_json_text(&txt) {
                Ok(parsed) => return Ok((parsed, usage)),
                Err(e) => {
                    if last_err.is_none() { last_err = Some(e); }
                }
            }
        }
    }
    if r.is_object() && r["status"].is_null() && r["type"].is_null() && r["is_error"].is_null() && r["error"].is_null() && r.as_object().is_some_and(|o| !o.is_empty()) {
        return Ok((r.clone(), usage));
    }
    Err(last_err.unwrap_or_else(|| "empty planner answer".into()))
}

pub fn parse_agy_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    if t.is_empty() {
        return Err("empty planner answer".into());
    }
    let mut candidates: Vec<Value> = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        candidates.push(v);
    } else {
        for l in t.lines().rev() {
            if let Ok(v) = serde_json::from_str::<Value>(l.trim()) {
                candidates.push(v);
            }
        }
    }
    if candidates.is_empty() {
        return parse_json_text(t).map(|v| (v, None)).map_err(|_| format!("Antigravity said: {}", short(t, 240)));
    }
    let mut last_err = "empty planner answer".to_string();
    for r in &candidates {
        let st = s(&r["status"]);
        if !st.is_empty() && st != "SUCCESS" {
            let msg = s(&r["error"]);
            return Err(format!("planner error: {}", if msg.is_empty() { st } else { msg }));
        }
        match extract_plan(r, "response") {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

pub fn parse_claude_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    if t.is_empty() {
        return Err("empty planner answer".into());
    }
    let parsed: Value = serde_json::from_str(t).or_else(|_| {
        t.lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v["type"] == "result"))
            .or_else(|| t.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()))
            .ok_or_else(|| format!("Claude Code said: {}", short(t, 240)))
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

pub(crate) const WORKER_TASK_GROUNDING_NOTE: &str = "Task grounding rule: every `add_tasks` entry MUST map 1:1 to a discrete ask in the owner's prompt (including owner questions, status checks, and explanations) with a verbatim owner `quote` — NEVER invent subtasks for internal engineering phases, experiments, waves, or verification steps (use `spawn_subagent` for parallel execution workstreams instead). Subagent sessions are already tracked in the Subagents tab and should not call `add_tasks` for internal steps.";

fn is_fast_takeover_model(eng: &Engine, base_low: &str) -> bool {
    match eng {
        Engine::Antigravity { .. } => base_low.contains("helium") || base_low.contains("flash") || base_low.contains("lite") || base_low.contains("haiku"),
        Engine::Claude { .. } => base_low.contains("haiku") || base_low.contains("sonnet"),
        Engine::Codex { .. } => base_low.contains("mini") || base_low.contains("nano") || base_low.contains("flash") || base_low.contains("5.6") || base_low.contains("fast"),
    }
}

pub(super) fn fast_takeover_selection(eng: &Engine, cur_model: &str, cur_effort: &str) -> (String, String) {
    let raw = { let t = cur_model.trim(); if t.is_empty() { Hive::default_for_engine(eng).0 } else { t } };
    let eff_low = cur_effort.trim().to_ascii_lowercase();
    let base = if matches!(eng, Engine::Antigravity { .. }) { super::strip_effort_suffix(raw) } else { raw };
    let base_low = base.to_ascii_lowercase();
    if is_fast_takeover_model(eng, &base_low) {
        return if matches!(eff_low.as_str(), "low" | "minimal" | "none") { (raw.into(), eff_low) } else { (base.into(), "low".into()) };
    }
    let fast_model = match eng {
        Engine::Antigravity { .. } => "gemini-helium",
        Engine::Claude { .. } => if base_low.contains("opus") { super::CLAUDE_PLANNER.0 } else { raw },
        Engine::Codex { .. } => if base_low == "gpt-6-luna" { "gpt-5.6-luna" } else { raw },
    };
    (fast_model.into(), "low".into())
}

impl Hive {
    pub fn activate_takeover_fast_mode(&self, agent: i64, duration_ms: i64) {
        if agent > 0 { self.takeover_fast_until.lock().unwrap().insert(agent, now().saturating_add(duration_ms.clamp(60_000, 900_000))); }
    }
    pub fn clear_takeover_fast_mode(&self, agent: i64) {
        if agent > 0 { self.takeover_fast_until.lock().unwrap().remove(&agent); }
    }
    pub fn is_takeover_fast_active(&self, agent: i64) -> bool {
        if agent <= 0 { return false; }
        let (t, mut g) = (now(), self.takeover_fast_until.lock().unwrap());
        g.retain(|_, &mut until| until > t);
        g.get(&agent).is_some_and(|&until| until > t)
    }

    pub(super) fn resolve_takeover_fast_selection(&self, eng: &Engine, cur_model: &str, cur_effort: &str) -> (String, String) {
        let ((want_m, want_e), prov) = (fast_takeover_selection(eng, cur_model, cur_effort), Self::engine_id(eng));
        let catalog = self.raw_provider_models(prov);
        let pick = if catalog.is_empty() { cur_model.trim().to_string() }
            else if super::model_routing::match_catalog_model(prov, &catalog, &want_m, &want_e).is_some() { want_m.clone() }
            else if let Some(alt) = catalog.iter().find(|m| is_fast_takeover_model(eng, &super::strip_effort_suffix(m).to_ascii_lowercase())) { super::model_family(eng, alt).to_string() }
            else { cur_model.trim().to_string() };
        self.resolve_worker_selection(eng, &pick, &want_e).unwrap_or((pick, want_e))
    }

    pub fn run_fast_takeover_subturn(self: &Arc<Self>, agent: i64, tid: i64, goal: &str) -> Result<String, String> {
        let goal = goal.trim();
        if goal.is_empty() { return Err("Foreground takeover subturn requires a non-empty goal.".into()); }
        let task = self.db.get("select * from tasks where id=?", args!(tid)).ok_or("no such task")?;
        let eng = self.resolve_engine(&s(&task["provider"]))?;
        let (cur_m, cur_e) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))
            .unwrap_or_else(|_| { let (dm, de) = Self::default_for_engine(&eng); (dm.into(), de.into()) });
        let (fast_m, fast_e) = self.resolve_takeover_fast_selection(&eng, &cur_m, &cur_e);
        let fam = super::model_family(&eng, &fast_m);
        self.log(agent, tid, 0, "hive", &format!("Running foreground takeover subturn on fast low-latency model ({fam}, {fast_e} effort)."));
        if self.is_stub() {
            self.clear_takeover_fast_mode(agent);
            return Ok(format!("Completed fast takeover subturn on {fam} ({fast_e}): {}", short(goal, 160)));
        }
        let (cwd, token, epoch) = (self.cwd(&task), crate::api::random(24), self.runner_epoch(agent));
        self.mcp.lock().unwrap().insert(token.clone(), (agent, epoch));
        let (mcp_url, schema) = (format!("{}/mcp/{token}", self.local), json!({"type":"object","additionalProperties":false,"required":["done","summary"],"properties":{"done":{"type":"boolean"},"summary":{"type":"string"}}}));
        let sys = "Foreground mouse/keyboard takeover is LIVE right now (auto-closes after 45s idle). Execute ONLY the requested GUI steps via Hive MCP tools (`mac_screenshot`, `mac_input`, `mac_type_password`) — no shell commands while holding control. Call `mac_input(action=\"hand_back\")` immediately when finished, then return {\"done\":true,\"summary\":\"...\"}.";
        let res = plan(&eng, &cwd, &self.state, PlanOpts { prompt: sys, schema: &schema, input: goal, mcp_url: Some(&mcp_url), selection: (&fast_m, &fast_e), timeout_secs: 180, read_only: false });
        self.mcp.lock().unwrap().remove(&token);
        let macs: Vec<(String, Value)> = self.locks.lock().unwrap().iter()
            .filter(|(k, (h, _))| *h == agent && k.ends_with(" input"))
            .filter_map(|(k, _)| k.strip_suffix(" input").and_then(|id| self.db.get("select * from nodes where id=? and kind='mac'", args!(id))).map(|n| (k.clone(), n))).collect();
        for (lock, node) in macs {
            let _ = self.call_node(&node, "mac_hand_back", &json!({}), agent, 20);
            self.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent));
        }
        crate::ops::expire_takeover_approvals(self, agent);
        let (val, _) = res?;
        let summary = s(&val["summary"]);
        Ok(if summary.trim().is_empty() { val.to_string() } else { summary })
    }

    pub(crate) fn is_subagent_session(&self, agent: i64, task: &Value, ctx: &Value) -> bool {
        ctx["parent_task_id"].as_i64().unwrap_or(0) > 0
            || ctx["monitor_task"].as_i64().unwrap_or(0) > 0
            || !s(&ctx["handoff_from"]).trim().is_empty()
            || s(&task["mode"]) == "subagent"
            || (agent > 0
                && self
                    .db
                    .get("select coalesce(role,'') as role from agents where id=?", args!(agent))
                    .is_some_and(|r| s(&r["role"]) == "subagent"))
    }

    pub(crate) fn resolve_needs_add_task_prompt(
        &self,
        agent: i64,
        task: &Value,
        req: &Value,
        ctx: &Value,
        fresh_initial: bool,
        text: &str,
    ) -> Option<String> {
        if self.is_subagent_session(agent, task, ctx) {
            return None;
        }
        if let Some(followup) = super::gates::extract_substantive_owner_prompt(text, true) {
            return Some(followup);
        }
        if super::gates::is_owner_followup_turn(text) {
            return None;
        }
        if !fresh_initial || s(&task["status"]) == "done" {
            return None;
        }
        if ctx["transferred_at"].as_i64().unwrap_or(0) > 0 {
            return None;
        }
        let tid = task["id"].as_i64().unwrap_or(0);
        let rid = task["request_id"].as_i64().unwrap_or(0);
        let has_checklist = self
            .db
            .get(
                "select 1 from tasks where ((?1>0 and request_id=?1) or (?2>0 and agent_id=?2)) and mode='checklist' and status!='dropped' limit 1",
                args!(rid, agent),
            )
            .is_some();
        if has_checklist {
            return None;
        }
        let has_other_session_task = agent > 0
            && self
                .db
                .get(
                    "select 1 from tasks where agent_id=? and id!=? and status!='dropped' limit 1",
                    args!(agent, tid),
                )
                .is_some();
        if has_other_session_task {
            return None;
        }
        let has_prior_work = self
            .db
            .get(
                "select 1 from log where (task_id=?1 or (?2>0 and agent_id=?2)) and who in ('agent','done','handoff') limit 1",
                args!(tid, agent),
            )
            .is_some();
        if has_prior_work {
            return None;
        }
        super::gates::extract_substantive_owner_prompt(&s(&task["quote"]), false)
            .or_else(|| super::gates::extract_substantive_owner_prompt(&s(&req["text"]), false))
    }

    pub(super) fn spawn_turn(self: &Arc<Self>, agent: i64, text: String) {
        if self.is_external_agent(agent) {
            return;
        }
        if self.is_stub() {
            let tid = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).unwrap_or(0);
            self.log(agent, tid, 0, "model input", &text);
            return;
        }
        // Reserve the agent's running slot synchronously before spawning the launch thread so rapid
        // back-to-back launches (e.g. grant + message) cannot race and spawn duplicate child processes.
        let slot: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
        let prev = self.running.lock().unwrap().insert(agent, slot.clone());
        let me = self.clone();
        std::thread::spawn(move || {
            if let Some(old_slot) = prev {
                if let Some(mut child) = old_slot.lock().unwrap().take() {
                    hive_protocol::process::kill_process_tree(&mut child, Duration::from_millis(300));
                }
            }
            if let Err(e) = me.run_worker_turn(agent, &text, slot.clone()) {
                let still_current = {
                    let mut running = me.running.lock().unwrap();
                    if running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) {
                        running.remove(&agent);
                        true
                    } else {
                        false
                    }
                };
                if !still_current {
                    return;
                }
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

    fn run_worker_turn(self: &Arc<Self>, agent: i64, text: &str, slot: Arc<Mutex<Option<std::process::Child>>>) -> Result<(), String> {
        let still_active = || self.running.lock().unwrap().get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot));
        if !still_active() || self.is_external_agent(agent) {
            return Ok(());
        }
        let epoch = self.runner_epoch(agent);
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            return Ok(());
        }
        let task = self.db.get("select * from tasks where id=?", args!(a["task_id"].clone())).ok_or("no such task")?;
        let tid = task["id"].as_i64().unwrap_or(0);
        self.with_evidence_mut(agent, |ev| {
            ev.turn_started_at = now();
            ev.created_approvals.clear();
        });
        let eng = self.resolve_engine(&s(&task["provider"]))?;
        let (cwd, token) = (self.cwd(&task), crate::api::random(24));
        if let Ok(o) = Command::new("git").args(["-C", &cwd.to_string_lossy(), "rev-parse", "HEAD"]).output() {
            if o.status.success() {
                let sha = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !sha.is_empty() {
                    self.with_evidence_mut(agent, |ev| {
                        if ev.base_head.is_none() {
                            ev.base_head = Some(sha.clone());
                        }
                        if ev.protected_baseline.is_none() {
                            let base_ref = ev.base_head.as_deref().unwrap_or(&sha);
                            ev.protected_baseline = Some(Self::snapshot_protected_files(&cwd, base_ref));
                            ev.had_baseline_diff = !hive_protocol::rules::diff_files_from(&cwd.to_string_lossy(), base_ref).is_empty();
                        }
                    });
                }
            }
        }
        let (mut model, mut effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
        if self.is_takeover_fast_active(agent) {
            (model, effort) = self.resolve_takeover_fast_selection(&eng, &model, &effort);
            self.log(agent, tid, 0, "hive", &format!(
                "Foreground takeover active — running on fast low-latency model ({}, {effort} effort) until hand_back.",
                super::model_family(&eng, &model)
            ));
        }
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
                .unwrap_or_else(|| format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task)))
        } else {
            let s = format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task));
            self.log(agent, tid, 0, "session input", &s);
            s
        };
        let turn_text = if !fresh { self.with_followup_rules(&task, &sys, text) } else { text.to_string() };
        if !self.is_stub() && agent > 0 && tid > 0 {
            let req = self.db.get("select context, text from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
            let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
            let is_subagent = s(&a["role"]) == "subagent" || self.is_subagent_session(agent, &task, &ctx);
            let is_bg = super::gates::is_bg_service_task(&task, &ctx);
            if !is_subagent && !is_bg {
                if let Some(preview) = self.resolve_needs_add_task_prompt(agent, &task, &req, &ctx, fresh && !rollover, text) {
                    self.with_evidence_mut(agent, |ev| ev.needs_add_task = Some(preview));
                }
            }
        }
        self.log(agent, tid, 0, "model input", text);
        let family = super::model_family(&eng, &model);
        self.db
            .run("update agents set tools=?, model=?, effort=?, status='working', updated=? where id=?", args!(want_tools, family, effort, now(), agent));
        self.bump();
        {
            let mut mcp = self.mcp.lock().unwrap();
            if mcp.len() > 256 {
                mcp.retain(|_, (a, ep)| *a == 0 || *ep == self.runner_epoch(*a));
            }
            mcp.insert(token.clone(), (agent, epoch));
        }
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
                (c, turn_text)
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
                    (c, format!("{sys}\n\n{turn_text}"))
                } else {
                    c.args([&thread, "-"]);
                    (c, turn_text)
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
                let body = if rollover { format!("Context rolled over cleanly to a fresh thread — check saved Hive objects/memory/files and continue without duplicating saved items.\n\n{turn_text}") } else { turn_text };
                let msg = if fresh {
                    // Always preserve the full latest owner turn (`body`); trim only excess historical `sys` prefix when hitting argv size limits.
                    let max_total = 110_000usize;
                    let body_len = body.chars().count();
                    let sys_budget = max_total.saturating_sub(body_len.min(95_000) + 4);
                    let sys_fit = if sys.chars().count() > sys_budget { short(&sys, sys_budget) } else { sys.clone() };
                    let body_fit = if body_len > max_total.saturating_sub(sys_fit.chars().count() + 4) {
                        short(&body, max_total.saturating_sub(sys_fit.chars().count() + 4))
                    } else {
                        body
                    };
                    format!("{sys_fit}\n\n{body_fit}")
                } else {
                    short(&body, 110_000)
                };
                c.args(["--print", &msg]);
                (c, String::new())
            }
        };
        let cleanup = |tok: &str, sf: &PathBuf, ah: &Option<PathBuf>| {
            self.mcp.lock().unwrap().remove(tok);
            std::fs::remove_file(sf).ok();
            if let Some(h) = ah {
                std::fs::remove_dir_all(h).ok();
            }
        };
        if !still_active() || self.runner_epoch(agent) != epoch {
            cleanup(&token, &schema_file, &agy_home);
            return Ok(());
        }
        hive_protocol::process::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| {
            cleanup(&token, &schema_file, &agy_home);
            format!("couldn't start {}: {e}", Self::engine_id(&eng))
        })?;
        let stdin_opt = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr_opt = child.stderr.take();
        let orphan = {
            let running = self.running.lock().unwrap();
            if running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) {
                *slot.lock().unwrap() = Some(child);
                None
            } else {
                Some(child)
            }
        };
        if let Some(mut orphan) = orphan {
            hive_protocol::process::kill_process_tree(&mut orphan, Duration::from_millis(300));
            cleanup(&token, &schema_file, &agy_home);
            return Ok(());
        }
        if let Some(mut stdin) = stdin_opt {
            if !prompt.is_empty() {
                std::thread::spawn(move || {
                    stdin.write_all(prompt.as_bytes()).ok();
                });
            }
        }
        let stderr_join = stderr_opt.map(|err| {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = Vec::new();
                err.take(4096).read_to_end(&mut buf).ok();
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });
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
                if self.runner_epoch(agent) != epoch {
                    continue;
                }
                match ev {
                    Ev::Session(sid) => {
                        if !self.is_external_agent(agent) {
                            self.db.run("update agents set thread=? where id=?", args!(sid, agent));
                        }
                    }
                    Ev::Usage(sid, u) => self.db.save_usage(&sid, agent, &u),
                    Ev::Text(t) => {
                        let (clean, end_json) = crate::hive::split_trailing_end_turn(&t);
                        if let Some(j) = end_json {
                            let mut last = self.last.lock().unwrap();
                            let merged = merge_end_turn(last.get(&agent).map(String::as_str), &j);
                            last.insert(agent, merged);
                        }
                        if !clean.is_empty() {
                            let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(tid)).map(|r| s(&r["text"])).unwrap_or_default();
                            if prev.trim() != clean { self.log(agent, tid, 0, "agent", clean); }
                        }
                    }
                    Ev::Command { text, failed } => {
                        let cmd_line = text.lines().next().unwrap_or("").trim_start_matches("$ ");
                        self.record_evidence_for_epoch(agent, epoch, false, cmd_line, failed.then(|| short(&text, 200)));
                        if !text.is_empty() {
                            self.log(agent, tid, 0, "command", &text);
                        }
                    }
                    Ev::Log(who, t) => {
                        if who == "files" {
                            self.record_evidence_for_epoch(agent, epoch, true, &t, None);
                        }
                        if !t.is_empty() {
                            self.log(agent, tid, 0, who, &t);
                        }
                    }
                    Ev::Error(e) => err_msg = Some(e),
                }
            }
        }
        let (interrupted, running_empty) = {
            let mut running = self.running.lock().unwrap();
            let int = if running.get(&agent).is_some_and(|current| Arc::ptr_eq(current, &slot)) {
                running.remove(&agent);
                false
            } else {
                true
            };
            (int, running.is_empty())
        };
        if running_empty && !self.is_stub() && self.pending_restart.load(std::sync::atomic::Ordering::SeqCst) {
            self.restart_after_turn();
        }
        let exit_ok = slot.lock().unwrap().take().and_then(|mut c| c.wait().ok()).is_none_or(|st| st.success());
        let stderr_tail = stderr_join.and_then(|h| h.join().ok()).unwrap_or_default();
        self.mcp.lock().unwrap().remove(&token);
        std::fs::remove_file(&schema_file).ok();
        if let Some(h) = &agy_home {
            std::fs::remove_dir_all(h).ok();
        }
        let superseded = interrupted || self.runner_epoch(agent) != epoch;
        if !superseded {
            self.release_all(agent);
        }
        let turn_err = err_msg.or_else(|| {
            (!superseded && !exit_ok).then(|| {
                if !stderr_tail.is_empty() {
                    short(&stderr_tail, 600)
                } else if !raw_out.is_empty() {
                    raw_out
                } else {
                    "Agent process exited with a non-zero status".into()
                }
            })
        });
        if !superseded {
            if let Some(e) = &turn_err {
                if !e.trim().eq_ignore_ascii_case("interrupted") {
                    self.log(agent, tid, 0, "hive", &format!("Turn failed: {e}"));
                }
            }
        }
        let eff_status = if superseded || turn_err.as_deref().is_some_and(|e| e.trim().eq_ignore_ascii_case("interrupted")) {
            "interrupted"
        } else {
            "completed"
        };
        self.after_turn(agent, tid, eff_status, turn_err.as_deref());
        Ok(())
    }

}

fn merge_end_turn(prev: Option<&str>, next: &str) -> String {
    let Some(prev_str) = prev else { return next.to_string(); };
    let (Ok(pv), Ok(mut nv)) = (serde_json::from_str::<Value>(prev_str), serde_json::from_str::<Value>(next)) else {
        return next.to_string();
    };
    if let (Some(po), Some(no)) = (pv.as_object(), nv.as_object_mut()) {
        let next_has_opts = no.get("options").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        if !next_has_opts {
            if let Some(opts) = po.get("options").filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
                no.insert("options".into(), opts.clone());
            }
        }
        if no.get("human_required").and_then(Value::as_bool) != Some(true)
            && po.get("human_required").and_then(Value::as_bool) == Some(true)
        {
            no.insert("human_required".into(), json!(true));
        }
        for k in ["task", "handled_by_ask_owner", "already_paused_checklist"] {
            if no.get(k).is_none_or(Value::is_null) {
                if let Some(v) = po.get(k).filter(|v| !v.is_null()) {
                    no.insert(k.into(), v.clone());
                }
            }
        }
        return nv.to_string();
    }
    next.to_string()
}

#[cfg(test)]
mod plan_parse_tests {
    use super::*;

    #[test]
    fn merge_end_turn_preserves_mcp_options_and_goal_cmd_ignores_quotes() {
        let mcp_end = json!({"done":false,"reply":"Pick one","outcome":"Ready","why":"Needs choice","need":"Pick","options":[{"label":"A","recommended":true}],"human_required":true}).to_string();
        let finish_json = json!({"done":false,"reply":"Pick one","outcome":"Ready","why":"Needs choice","need":"Pick"}).to_string();
        let merged: Value = serde_json::from_str(&merge_end_turn(Some(&mcp_end), &finish_json)).unwrap();
        assert_eq!(merged["options"][0]["label"], "A");
        assert_eq!(merged["human_required"], true);
        assert!(Hive::has_goal_command("/goal ship this"));
        assert!(Hive::has_goal_command("note\n  /GOAL keep working"));
        assert!(!Hive::has_goal_command("> because gates.rs restricted failover to /goal tasks\nWe gotta fix this"));
        assert!(!Hive::has_goal_command("Can you explain how /goal works?"));
    }

    #[test]
    fn parse_plan_handles_prose_fences_object_responses_and_trailing_events() {
        let wrapped = "Updated your schedule:\n```json\n{\"coach_reply\":\"Done\",\"blocks\":[]}\n```\nHope that helps!";
        assert_eq!(parse_json_text(wrapped).unwrap()["coach_reply"], "Done");
        let obj_resp = r#"{"status":"SUCCESS","response":{"coach_reply":"Direct object","blocks":[]}}"#;
        assert_eq!(parse_agy_plan(obj_resp).unwrap().0["coach_reply"], "Direct object");
        let ndjson = "{\"status\":\"SUCCESS\",\"response\":\"{\\\"coach_reply\\\":\\\"Earlier line\\\"}\"}\n{\"status\":\"SUCCESS\",\"usage\":{\"total_tokens\":42}}";
        assert_eq!(parse_agy_plan(ndjson).unwrap().0["coach_reply"], "Earlier line");
    }

    #[test]
    fn extract_attachment_paths_finds_images_and_parent_dirs() {
        let dir = std::env::temp_dir().join(format!("hive-att-test-{}", unique_tag()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("note1.png");
        let txt = dir.join("notes.txt");
        std::fs::write(&img, b"png").unwrap();
        std::fs::write(&txt, b"txt").unwrap();
        let prompt = format!("Attachment: {}\nAttachment: /nonexistent/file.png", img.display());
        let input = json!({"EXPLICIT_OWNER_COMMITMENTS":{"attached_files":[img.to_string_lossy(), txt.to_string_lossy()]}}).to_string();
        let (dirs, imgs) = extract_attachment_paths(&prompt, &input);
        assert_eq!(dirs, vec![dir.clone()]);
        assert_eq!(imgs, vec![img]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fast_takeover_selection_and_lease_lifecycle() {
        let (agy, claude, codex) = (Engine::Antigravity { cmd: String::new(), env: vec![] }, Engine::Claude { cmd: String::new(), env: vec![] }, Engine::Codex { cmd: String::new(), env: vec![] });
        assert_eq!(fast_takeover_selection(&agy, "gemini-4-neon", "xhigh"), ("gemini-helium".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&agy, "gemini-helium", "low"), ("gemini-helium".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&agy, "gemini-helium", "high"), ("gemini-helium".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&claude, "claude-opus-5-5", "high"), ("claude-sonnet-5-5".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&claude, "claude-sonnet-5-5", "low"), ("claude-sonnet-5-5".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&codex, "gpt-6-luna", "xhigh"), ("gpt-5.6-luna".into(), "low".into()));
        assert_eq!(fast_takeover_selection(&codex, "gpt-5.6-luna", "low"), ("gpt-5.6-luna".into(), "low".into()));
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, agy.clone(), String::new(), String::new());
        hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-helium-low", "gemini-helium-medium"]);
        assert_eq!(hive.resolve_takeover_fast_selection(&agy, "gemini-4-neon-xhigh", "xhigh"), ("gemini-helium-low".into(), "low".into()));
        assert!(!hive.is_takeover_fast_active(42));
        hive.activate_takeover_fast_mode(42, 300_000);
        assert!(hive.is_takeover_fast_active(42));
        hive.clear_takeover_fast_mode(42);
        assert!(!hive.is_takeover_fast_active(42));
        hive.takeover_fast_until.lock().unwrap().insert(42, now() - 1);
        assert!(!hive.is_takeover_fast_active(42) && !hive.takeover_fast_until.lock().unwrap().contains_key(&42));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,provider,model,effort,at,updated) values(0,'hive','T','Q','[]','normal','working','antigravity','gemini-4-neon','xhigh',?,?)", args!(now(), now()));
        hive.activate_takeover_fast_mode(42, 120_000);
        let sub = hive.run_fast_takeover_subturn(42, tid, "Click Allow button").unwrap();
        assert!(sub.contains("gemini-helium") && sub.contains("low") && !hive.is_takeover_fast_active(42));
    }
}
