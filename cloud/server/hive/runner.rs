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
    if super::Hive::test_engine_isolated() || std::env::var_os("HIVE_DISABLE_HOOKS").is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false")) { return NO_HOOKS.into(); }
    let bin = if cfg!(target_os = "macos") && Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() {
        Some("/Applications/Hive.app/Contents/MacOS/hive".to_string())
    } else {
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("hive"))).filter(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned())
    };
    let Some(b) = bin else { return NO_HOOKS.into(); };
    json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":format!("\"{b}\" hook claude PreToolUse"),"timeout":15}]}]}}).to_string()
}

pub const DEFAULT_SHARED_SCCACHE_DIR: &str = "/var/cache/hive-sccache";
pub const DEFAULT_SCCACHE_CACHE_SIZE: &str = "4G";

#[derive(Debug, Clone)]
pub struct BuildEnvConfig {
    pub sccache_bin: Option<PathBuf>,
    pub shared_sccache_dir: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub cpu_count: usize,
    pub is_linux: bool,
}

fn is_exec_file(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    if !m.is_file() { return false; }
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; m.permissions().mode() & 0o111 != 0 }
    #[cfg(not(unix))]
    { true }
}

pub fn find_sccache_in(path_var: Option<&std::ffi::OsStr>, extra: &[PathBuf]) -> Option<PathBuf> {
    let bin = if cfg!(windows) { "sccache.exe" } else { "sccache" };
    if let Some(paths) = path_var {
        if let Some(found) = std::env::split_paths(paths).filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(bin)).find(|c| is_exec_file(c)) {
            return Some(found);
        }
    }
    extra.iter().find(|p| is_exec_file(p)).cloned()
}

fn detect_sccache_bin(env: &[(String, String)]) -> Option<PathBuf> {
    let get = |k: &str| env.iter().rev().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    let path = get("PATH").map(std::ffi::OsString::from);
    let home = get("HOME").or_else(|| get("USERPROFILE")).unwrap_or("");
    let mut extra: Vec<PathBuf> = if cfg!(unix) {
        ["/usr/local/bin/sccache", "/opt/homebrew/bin/sccache", "/usr/bin/sccache", "/usr/local/cargo/bin/sccache"].into_iter().map(PathBuf::from).collect()
    } else { vec![] };
    if !home.is_empty() { extra.push(PathBuf::from(home).join(if cfg!(windows) { ".cargo\\bin\\sccache.exe" } else { ".cargo/bin/sccache" })); }
    find_sccache_in(path.as_deref(), &extra)
}

fn dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() { return false; }
    let probe = dir.join(format!(".hive-sccache-probe-{}", unique_tag()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).map(|_| { let _ = std::fs::remove_file(&probe); true }).unwrap_or(false)
}

pub fn compute_build_env(existing: &[(String, String)], cfg: &BuildEnvConfig) -> Vec<(String, String)> {
    let get = |k: &str| existing.iter().rev().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    let unset = |k: &str| get(k).is_none_or(|v| v.trim().is_empty());
    let mut out = Vec::new();
    if get("RUSTC_WRAPPER").is_none() {
        if let Some(bin) = cfg.sccache_bin.as_ref().filter(|p| is_exec_file(p)) {
            out.push(("RUSTC_WRAPPER".into(), bin.to_string_lossy().into_owned()));
            if unset("SCCACHE_DIR") {
                let dir = cfg.shared_sccache_dir.as_ref().filter(|d| dir_writable(d)).cloned().unwrap_or_else(|| {
                    let fb = cfg.state_dir.join("sccache");
                    let _ = std::fs::create_dir_all(&fb);
                    fb
                });
                out.push(("SCCACHE_DIR".into(), dir.to_string_lossy().into_owned()));
            }
            if unset("SCCACHE_CACHE_SIZE") { out.push(("SCCACHE_CACHE_SIZE".into(), DEFAULT_SCCACHE_CACHE_SIZE.into())); }
            if unset("CARGO_INCREMENTAL") { out.push(("CARGO_INCREMENTAL".into(), "0".into())); }
        }
    }
    if cfg.is_linux && (1..=2).contains(&cfg.cpu_count) && unset("CARGO_BUILD_JOBS") {
        out.push(("CARGO_BUILD_JOBS".into(), cfg.cpu_count.to_string()));
    }
    out
}

pub fn build_env_for_host(state: &Path, caller_env: &[(String, String)]) -> Vec<(String, String)> {
    let mut combined: Vec<(String, String)> = std::env::vars().collect();
    combined.extend(caller_env.iter().cloned());
    let cfg = BuildEnvConfig {
        sccache_bin: detect_sccache_bin(&combined),
        shared_sccache_dir: cfg!(unix).then(|| PathBuf::from(DEFAULT_SHARED_SCCACHE_DIR)),
        state_dir: state.to_path_buf(),
        cpu_count: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        is_linux: cfg!(target_os = "linux"),
    };
    compute_build_env(&combined, &cfg)
}

pub fn base_cmd(cmd: &str, env: &[(String, String)], cwd: &Path) -> Command {
    let mut c = Command::new(cmd);
    c.envs(env.iter().cloned()).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if super::Hive::test_engine_isolated() { c.env("HIVE_DISABLE_HOOKS", "1"); }
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    c
}

fn worker_cmd(cmd: &str, env: &[(String, String)], src_env: &[(String, String)], cwd: &Path, state: &Path) -> Command {
    let mut c = base_cmd(cmd, env, cwd);
    c.envs(super::warm_pool::shared_for_state(state).cached_build_env(src_env));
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
    if let Ok(v) = serde_json::from_str::<Value>(t) { return Ok(v); }
    let (mut fenced, mut p) = (None, 0usize);
    while let Some(rel) = t[p..].find("```") {
        let rest = &t[p + rel + 3..];
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        let (inside, next) = match body.find("```") {
            Some(c) => (body[..c].trim(), (body.as_ptr() as usize - t.as_ptr() as usize) + c + 3),
            None => (body.trim(), t.len()),
        };
        if let Ok(v) = serde_json::from_str::<Value>(inside) { fenced = Some(v); }
        p = next;
    }
    if let Some(v) = fenced { return Ok(v); }
    if let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) {
        if b > a { if let Ok(v) = serde_json::from_str::<Value>(&t[a..=b]) { return Ok(v); } }
    }
    let (mut best, mut pos) = (None, 0usize);
    while let Some(rel) = t[pos..].find('{') {
        let idx = pos + rel;
        let mut st = serde_json::Deserializer::from_str(&t[idx..]).into_iter::<Value>();
        if let Some(Ok(v)) = st.next() {
            if v.is_object() { best = Some(v); pos = idx + st.byte_offset().max(1); continue; }
        }
        pos = idx + 1;
    }
    if let Some(v) = best { return Ok(v); }
    serde_json::from_str::<Value>(t).map_err(|e| if t.is_empty() { "empty planner answer".into() } else { format!("planner answer wasn't JSON ({e})") })
}

pub fn agy_env(
    state: &Path,
    env: &[(String, String)],
    token: &str,
    mcp_url: Option<&str>,
) -> AgyEnvResult {
    super::warm_pool::prepare_ephemeral_agy_home(state, env, token, mcp_url)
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
    started_steps: std::collections::HashSet<String>,
    started_cmds: HashMap<String, String>,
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

fn enrich_live_files_log(cwd: &Path, raw: String) -> String {
    if raw.trim_start().starts_with('{') {
        if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
            if v["added"].as_u64().unwrap_or(0) == 0 && v["removed"].as_u64().unwrap_or(0) == 0 {
                let p = hive_protocol::edit_diff::extract_edit_path(&v);
                if let Some((gd, ga, gr)) = (!p.is_empty()).then(|| crate::hive::catchup_view::git_diff_for_file(Some(cwd), &p, None)).flatten() {
                    if ga > 0 || gr > 0 { v["added"] = json!(ga); v["removed"] = json!(gr); }
                    if v["diff"].as_str().unwrap_or("").trim().is_empty() && !gd.is_empty() { v["diff"] = json!(gd); }
                    return v.to_string();
                }
            }
        }
        return raw;
    }
    let l0 = raw.trim().lines().next().unwrap_or("").trim();
    let fp = ["Edited ", "Updated ", "Created ", "Wrote ", "Modified ", "Patched "].iter().find_map(|p| l0.strip_prefix(p)).and_then(|r| r.split(',').next().unwrap_or(r).trim().split_whitespace().next()).filter(|t| t.contains('/') || t.contains('.')).unwrap_or("");
    if let Some((gd, ga, gr)) = (!fp.is_empty()).then(|| crate::hive::catchup_view::git_diff_for_file(Some(cwd), fp, None)).flatten() {
        return json!({"path": fp, "file_path": fp, "kind": if l0.starts_with("Created ") || l0.starts_with("Wrote ") { "create" } else { "edit" }, "label": l0, "added": ga, "removed": gr, "diff": gd}).to_string();
    }
    raw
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
                        let p = it["changes"].as_array().and_then(|c| c.first()).map(|c| s(&c["path"])).filter(|x| !x.is_empty()).unwrap_or_else(|| hive_protocol::edit_diff::extract_edit_path(it));
                        let (d, a, r) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, it, false, "");
                        let has_rich = !d.is_empty() || a > 0 || r > 0 || it["changes"].as_array().is_some_and(|arr| arr.iter().any(|c| !s(&c["diff"]).is_empty() || !s(&c["patch"]).is_empty() || c["added"].as_u64().is_some() || c["removed"].as_u64().is_some()));
                        if has_rich {
                            out.push(Ev::Log("files", json!({"path": p, "file_path": p, "kind": "edit", "label": summary, "added": a, "removed": r, "diff": d, "changes": it["changes"]}).to_string()));
                        } else if !summary.is_empty() {
                            out.push(Ev::Log("files", summary));
                        }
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
                        ("tool_use", "Edit" | "Write" | "MultiEdit" | "NotebookEdit") => {
                            let path = ["file_path", "notebook_path", "path", "Path"].iter().map(|k| text_of(&i[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                            let kind = if b["name"] == "Write" { "create" } else { "edit" };
                            let (diff, add, rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, i, kind == "create", "");
                            out.push(Ev::Log("files", json!({"path": path, "file_path": path, "kind": kind, "added": add, "removed": rem, "diff": diff}).to_string()));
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
                    let raw_args = if !tinfo["parameters"].is_null() { &tinfo["parameters"] }
                        else if !tinfo["arguments"].is_null() { &tinfo["arguments"] }
                        else if !su["arguments"].is_null() { &su["arguments"] }
                        else if !su["args"].is_null() { &su["args"] }
                        else { su };
                    let decoded_args = hive_protocol::edit_diff::decode_json_args(raw_args);
                    let args = if decoded_args.is_object() { &decoded_args } else { su };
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
                    } else if !matches!(state.as_str(), "DONE" | "ERROR") {
                        let tool_key = if !tname.is_empty() { tname.as_str() } else { stype_raw.as_str() };
                        if tool_key == "run_command" {
                            let cmd = ["CommandLine", "command", "toolSummary"].iter().map(|k| s(&args[*k])).chain(["command", "CommandLine", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            if !cmd.is_empty() {
                                let cmd_key = short(&cmd, 600);
                                let explicit = ["step_id", "id", "call_id"].iter().map(|k| s(&su[*k])).chain(["id", "call_id"].iter().map(|k| s(&tinfo[*k]))).find(|v| !v.is_empty()).or_else(|| su["step_index"].as_i64().map(|n| format!("run_command-{n}")));
                                let step_id = if let Some(id) = explicit { id } else if let Some(existing) = self.started_cmds.get(&cmd_key) { existing.clone() } else { self.step_seq += 1; let id = format!("run_command-{}", self.step_seq); self.started_cmds.insert(cmd_key.clone(), id.clone()); id };
                                if self.started_steps.insert(step_id.clone()) {
                                    out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":"run_command","arguments":{"command":cmd_key},"status":"inProgress"}).to_string()));
                                }
                            }
                        }
                    } else {
                        let tool_key = if !tname.is_empty() { tname.as_str() } else { stype_raw.as_str() };
                        let cmd_hint = if tool_key == "run_command" { ["CommandLine", "command", "toolSummary"].iter().map(|k| s(&args[*k])).chain(["command", "CommandLine", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default() } else { String::new() };
                        let cmd_key = if cmd_hint.is_empty() { String::new() } else { short(&cmd_hint, 600) };
                        let explicit = ["step_id", "id", "call_id"].iter().map(|k| s(&su[*k])).chain(["id", "call_id"].iter().map(|k| s(&tinfo[*k]))).find(|v| !v.is_empty()).or_else(|| su["step_index"].as_i64().map(|n| format!("{tool_key}-{n}")));
                        let step_id = explicit.or_else(|| (!cmd_key.is_empty()).then(|| self.started_cmds.remove(&cmd_key)).flatten()).unwrap_or_else(|| { self.step_seq += 1; format!("{tool_key}-{}", self.step_seq) });
                        self.started_steps.remove(&step_id);
                        let is_err = state == "ERROR" || su["exit_code"].as_i64().is_some_and(|c| c != 0) || res["error"].is_object();
                        let raw_out = ["output", "stdout", "result", "text"].iter().map(|k| text_of(&res[*k])).chain(std::iter::once(s(&res["error"]["message"]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        match tool_key {
                            "run_command" => {
                                let is_bg = raw_out.contains("Tool is running as a background task");
                                let cmd_args = if !cmd_key.is_empty() { json!({"command":cmd_key}) } else { args.clone() };
                                let st = if is_err { "failed" } else if is_bg { "inProgress" } else { "completed" };
                                out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":"run_command","arguments":cmd_args,"output":short(&raw_out, if is_bg { 2000 } else { 6000 }),"status":st}).to_string()));
                            }
                            tk if hive_protocol::edit_diff::is_edit_tool(tk) => {
                                let path = ["Path", "path", "TargetFile", "AbsolutePath", "file_path", "notebook_path"].iter().map(|k| s(&args[*k])).chain(["path", "Path", "TargetFile", "AbsolutePath", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_else(|| { let p = hive_protocol::edit_diff::extract_edit_path(args); if !p.is_empty() { p } else { hive_protocol::edit_diff::extract_edit_path(su) } });
                                let low_tk = tk.to_ascii_lowercase();
                                let kind = if low_tk.starts_with("write") || low_tk.ends_with("_put_file") || low_tk == "create_file" { "create" } else { "edit" };
                                let (mut diff, mut add, mut rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, args, kind == "create", &raw_out);
                                if diff.is_empty() || (add == 0 && rem == 0) { for fb in [res, su] { let (fd, fa, fr) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, fb, kind == "create", &raw_out); if diff.is_empty() && !fd.is_empty() { diff = fd; } if add == 0 && rem == 0 && (fa > 0 || fr > 0) { add = fa; rem = fr; } } }
                                if !path.is_empty() { out.push(Ev::Log("files", json!({"path": path, "file_path": path, "kind": kind, "added": add, "removed": rem, "diff": diff, "output": short(&raw_out, 2000)}).to_string())); }
                                else { out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tk,"arguments":{"added":add,"removed":rem,"diff":diff},"added":add,"removed":rem,"diff":diff,"output":short(&raw_out, 2000),"status":if is_err { "failed" } else { "completed" }}).to_string())); }
                            }
                            "read_file" | "view_file" | "search_web" | "grep_search" | "find_by_name" | "list_dir" => {
                                let target = ["Path", "path", "file_path", "query", "Query", "Pattern", "SearchPath", "DirectoryPath", "summary", "title"].iter().map(|k| s(&args[*k])).chain(["path", "query", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                let mut arg_obj = serde_json::Map::new();
                                if !target.is_empty() { arg_obj.insert("path".into(), json!(short(&target, 240))); }
                                if let Some(sl) = args["StartLine"].as_i64() { arg_obj.insert("start_line".into(), json!(sl)); }
                                if let Some(el) = args["EndLine"].as_i64() { arg_obj.insert("end_line".into(), json!(el)); }
                                out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tool_key,"arguments":Value::Object(arg_obj),"output":short(&raw_out, 6000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                            }
                            "thinking" | "thought" => {
                                let t = ["thinking", "thought", "text", "message"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                if !t.is_empty() { out.push(Ev::Log("thinking", t)); }
                            }
                            _ => {
                                let thought = ["thinking", "thought"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                if !thought.is_empty() { out.push(Ev::Log("thinking", thought)); }
                                if stype == "tool" && !tname.is_empty() && !matches!(tname.as_str(), "call_mcp_tool" | "finish" | "update_steps" | "update_focus") {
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
    let (att_dirs, att_imgs) = extract_attachment_paths(prompt, input);
    match eng {
        Engine::Claude { cmd, env } => {
            let mut c = worker_cmd(cmd, env, env, cwd, state);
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
                let needs_read = !att_dirs.is_empty()
                    || input.contains("Attachment:")
                    || prompt.contains("ATTACHED OWNER IMAGES/FILES")
                    || prompt.contains("inspect the listed changed files")
                    || prompt.contains("read_file")
                    || prompt.contains("inspect files");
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
            let pool = super::warm_pool::shared_for_state(state);
            let sf = pool.cached_schema("plan", &schema.to_string())?;
            let mut c = worker_cmd(cmd, env, env, cwd, state);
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
            let (out, err) = run_timed(c, &format!("{prompt}\n\n{input}"), timeout_secs)?;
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
            let pool = super::warm_pool::shared_for_state(state);
            let sf = pool.cached_schema("plan", &schema.to_string())?;
            let (_agy_lease, e) = pool.acquire_agy_home(env, &crate::util::random(12), mcp_url)?;
            let mut c = worker_cmd(cmd, &e, env, cwd, state);
            c.env("BROWSER", "/usr/bin/false");
            c.args(["--output-format", "json", "--json-schema", &sf.to_string_lossy(), "--disable-slash-commands"]);
            agy_model_args(&mut c, selection.0, selection.1);
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
            c.args(["--print", &short(&format!("{prompt}\n\n{input}"), 110_000)]);
            if !read_only {
                c.arg("--dangerously-skip-permissions");
            }
            let (out, err) = run_timed(c, "", timeout_secs)?;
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
        candidates.push(parse_json_text(t).map_err(|_| format!("Antigravity said: {}", short(t, 240)))?);
    }
    let mut last_err = "empty planner answer".to_string();
    for r in &candidates {
        let st = s(&r["status"]);
        if !st.is_empty() && st != "SUCCESS" {
            let msg = [s(&r["error"]), s(&r["error"]["message"])].into_iter().find(|m| !m.is_empty())
                .unwrap_or_else(|| if r["error"].is_null() { String::new() } else { r["error"].to_string() });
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

impl Hive {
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
        if !["Message from owner", "[URGENT LIVE OWNER MESSAGE", "Start on your task", "Hive restarted", "Model/provider switched", "Resumed on "].iter().any(|p| text.starts_with(p)) {
            let tid = self.db.get("select task_id from agents where id=?", args!(agent)).and_then(|r| r["task_id"].as_i64()).unwrap_or(0);
            if tid > 0 { if let Err(reason) = self.check_spin_breaker(tid) { self.trip_spin_breaker(agent, tid, &reason); return; } }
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
                let (ts, why, need) = (now(), format!("Hive couldn't run worker: {e}"), "Send a message to retry.");
                me.db.run(
                    "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status!='dropped'",
                    args!(why.clone(), need, format!("[needs] {}", short(&why, 220)), ts, tid),
                );
                me.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
                me.close_agent_tabs(tid, "worker_crash");
                me.close_agent_tabs_for_agent(agent, "worker_crash", false);
                me.demote_assigned_target_tasks(tid, ts);
                if me.is_subagent_task(agent, tid) { me.notify_parent_subagent_paused(tid, "error", &why, need); }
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
        let (cwd, token) = (self.cwd(&task), crate::util::random(24));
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
                .unwrap_or_else(|| format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task)))
        } else {
            let s = format!("{}\n\n{WORKER_TASK_GROUNDING_NOTE}\n\n{MCP_NOTES}", self.instructions(&task));
            if self.db.get("select text from log where agent_id=? and task_id=? and who='session input' order by id desc limit 1", args!(agent, tid)).is_none_or(|r| super::s(&r["text"]) != s) {
                self.log(agent, tid, 0, "session input", &s);
            }
            s
        };
        let turn_text = if !fresh {
            self.with_followup_rules(&task, &sys, text)
        } else {
            let hf_block = self.collect_pending_handoffs_for_fresh_turn(agent, tid, rollover);
            if hf_block.is_empty() { text.to_string() } else { format!("{hf_block}\n\n{text}") }
        };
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
        if !still_active() || self.runner_epoch(agent) != epoch { return Ok(()); }
        self.log(agent, tid, 0, "model input", text);
        let family = super::model_family(&eng, &model);
        {
            let running = self.running.lock().unwrap();
            if !running.get(&agent).is_some_and(|cur| Arc::ptr_eq(cur, &slot)) || self.runner_epoch(agent) != epoch { return Ok(()); }
            self.db.run("update agents set tools=?, model=?, effort=?, status='working', updated=? where id=?", args!(want_tools, family, effort, now(), agent));
        }
        self.bump();
        {
            let mut mcp = self.mcp.lock().unwrap();
            if mcp.len() > 256 {
                mcp.retain(|_, (a, ep)| *a == 0 || *ep == self.runner_epoch(*a));
            }
            mcp.insert(token.clone(), (agent, epoch));
        }
        let mcp_url = format!("{}/mcp/{token}", self.local);
        let mut agy_lease: Option<super::warm_pool::AgyHomeLease> = None;
        let (mut cmd, prompt) = match &eng {
            Engine::Claude { cmd, env } => {
                let mut c = base_cmd(cmd, env, &cwd);
                c.envs(self.warm_pool.cached_build_env(env));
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
                let schema_file = self.warm_pool.cached_schema("end", &end_schema().to_string())?;
                let mut c = base_cmd(cmd, env, &cwd);
                c.envs(self.warm_pool.cached_build_env(env));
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
                let schema_file = self.warm_pool.cached_schema("end", &end_schema().to_string())?;
                let (lease, e) = self.warm_pool.acquire_agy_home(env, &token, Some(&mcp_url))?;
                agy_lease = lease;
                let mut c = base_cmd(cmd, &e, &cwd);
                c.envs(self.warm_pool.cached_build_env(env));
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
        let cleanup = |tok: &str, al: &mut Option<super::warm_pool::AgyHomeLease>| {
            self.mcp.lock().unwrap().remove(tok);
            let _ = al.take();
        };
        if !still_active() || self.runner_epoch(agent) != epoch {
            cleanup(&token, &mut agy_lease);
            return Ok(());
        }
        hive_protocol::process::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| {
            cleanup(&token, &mut agy_lease);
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
            cleanup(&token, &mut agy_lease);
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
                    Ev::Log(who, mut t) => {
                        if who == "files" {
                            self.record_evidence_for_epoch(agent, epoch, true, &t, None);
                            t = enrich_live_files_log(&cwd, t);
                        } else if who == "tool-item" && t.contains("\"run_command\"") {
                            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                let st = s(&v["status"]);
                                if s(&v["tool"]) == "run_command" && st != "inProgress" {
                                    let cmd_line = s(&v["arguments"]["command"]);
                                    if !cmd_line.is_empty() {
                                        let err = (st == "failed").then(|| short(&format!("$ {cmd_line}\n{}", s(&v["output"])), 200));
                                        self.record_evidence_for_epoch(agent, epoch, false, cmd_line.lines().next().unwrap_or(&cmd_line), err);
                                    }
                                }
                            }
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
        let _ = agy_lease.take();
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

    /// Collects all undelivered (`seen=0`) handoff payloads addressed to `tid` OR any task belonging to `agent`
    /// (and recent handoffs on thread rollover) so pending `handoff(kind="fact"|"artifact"|"question"|"lock_release")`
    /// payloads are never lost when a parent agent rolls over or starts a fresh conversation thread.
    pub(crate) fn collect_pending_handoffs_for_fresh_turn(&self, agent: i64, tid: i64, rollover: bool) -> String {
        let mut rows = self.db.all(
            "select id, from_task, kind, text from messages where seen=0 and kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by id asc limit 20",
            args!(tid, agent),
        );
        let mark_ids: Vec<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        for id in mark_ids {
            self.db.run("update messages set seen=1 where id=?", args!(id));
        }
        if rows.is_empty() && rollover {
            rows = self.db.all(
                "select id, from_task, kind, text from messages where kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by id desc limit 8",
                args!(tid, agent),
            );
            rows.reverse();
        }
        if rows.is_empty() {
            return String::new();
        }
        let max_each = if rollover { 2400 } else { 4000 };
        let items: Vec<String> = rows
            .into_iter()
            .map(|r| format!("- [handoff:{} from #{}]: {}", s(&r["kind"]), r["from_task"], short(&s(&r["text"]), max_each)))
            .collect();
        let hdr = if rollover {
            "Pending & recent handoffs preserved across thread rollover"
        } else {
            "Pending handoffs preserved on fresh thread"
        };
        format!("[{hdr}:\n{}\n]", items.join("\n"))
    }
}

fn merge_end_turn(prev: Option<&str>, next: &str) -> String {
    let Some(prev_str) = prev else { return next.to_string(); };
    let (Ok(pv), Ok(mut nv)) = (serde_json::from_str::<Value>(prev_str), serde_json::from_str::<Value>(next)) else {
        return next.to_string();
    };
    if let (Some(po), Some(no)) = (pv.as_object(), nv.as_object_mut()) {
        let from_mcp = po.get("_from_mcp_end_turn").and_then(Value::as_bool) == Some(true);
        if from_mcp {
            no.insert("_from_mcp_end_turn".into(), json!(true));
        }
        if po.get("done") == no.get("done") {
            let p_out = po.get("outcome").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let n_out = no.get("outcome").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let n_adds_new_media = (n_out.contains("![") && !p_out.contains("!["))
                || (n_out.contains("/api/files/") && !p_out.contains("/api/files/"));
            let preserve_out = !p_out.is_empty()
                && (n_out.is_empty()
                    || (from_mcp && p_out.len() >= 20 && n_out.len() < p_out.len() && !n_adds_new_media)
                    || (p_out.len() > n_out.len()
                        && p_out.len() >= 40
                        && !n_adds_new_media
                        && (n_out.split_whitespace().count() <= 24
                            || n_out.len() * 3 <= p_out.len() * 2
                            || (p_out.contains("![") && !n_out.contains("![")))));
            if preserve_out { no.insert("outcome".into(), json!(p_out)); }
            for k in ["outcome_html", "outcome_diff", "reply", "why", "need"] {
                let p_s = po.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
                let n_s = no.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
                if !p_s.is_empty() && (n_s.is_empty() || (from_mcp && matches!(k, "why" | "need") && n_s.len() < p_s.len())) {
                    no.insert(k.into(), json!(p_s));
                }
            }
            for k in ["setting_controls", "influences", "fields"] {
                let n_empty = no.get(k).and_then(Value::as_array).is_none_or(Vec::is_empty);
                if n_empty {
                    if let Some(arr) = po.get(k).filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) { no.insert(k.into(), arr.clone()); }
                }
            }
        }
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
#[path = "tests_runner.rs"]
mod plan_parse_tests;
