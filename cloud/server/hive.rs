//! Hive's brain: task scheduling, unified Codex/Claude subprocess runner, HTTP MCP server, and orchestrator planner.
use crate::{
    args,
    db::{now, Db},
    ops::{self, Actor, Role},
    tools,
};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug)]
struct TurnEvidence {
    last_failed: Option<String>,
    edited: bool,
    gate_rejections: u8,
    last_gate_tag: String,
    verifier_done: bool,
}

#[derive(Clone)]
pub enum Engine {
    Codex { cmd: String, env: Vec<(String, String)> },
    Claude { cmd: String, env: Vec<(String, String)> },
    Antigravity { cmd: String, env: Vec<(String, String)> },
}

pub struct Hive {
    pub db: Db,
    pub state: PathBuf,
    pub repo: Option<PathBuf>,
    pub engine: Engine,
    pub version: String,
    pub local: String,
    running: Mutex<HashMap<i64, Arc<Mutex<Option<Child>>>>>,
    nudges: Mutex<HashMap<i64, u32>>,
    rechecked: Mutex<HashSet<i64>>,
    evidence: Mutex<HashMap<i64, TurnEvidence>>,
    last: Mutex<HashMap<i64, String>>,
    monitors: Mutex<HashMap<i64, (i64, u8)>>,
    pub(crate) locks: Mutex<HashMap<String, (i64, i64)>>,
    assignments: Mutex<()>,
    planning: AtomicBool,
    pub(crate) pending_restart: AtomicBool,
    pub(crate) reinstall_lock: Mutex<()>,
    changed: (Mutex<u64>, Condvar),
    pub(crate) mcp: Mutex<HashMap<String, i64>>,
    pub moved_to: Mutex<Option<String>>,
    model_cache: Mutex<HashMap<String, (Instant, Vec<String>)>>,
    call_loops: Mutex<HashMap<i64, Vec<(String, bool)>>>,
}

pub const LEVELS: [(&str, &str, &str); 4] = [
    ("easy", "gpt-6-luna", "low"),
    ("normal", "gpt-6.1-terra", "low"),
    ("hard", "gpt-6.1-sol", "medium"),
    ("hardest", "gpt-6-astra", "high"),
];
pub(crate) const PLANNER_MODEL: (&str, &str) = ("gpt-6.1-sol", "medium");
pub fn strip_effort_suffix(model: &str) -> &str {
    ["-xhigh", "-high", "-medium", "-low"]
        .into_iter()
        .find_map(|s| model.strip_suffix(s))
        .unwrap_or(model)
}

const CODEX_EXTRA_MODELS: &[&str] = &["gpt-6.3-astra"];
const CLAUDE_EXTRA_MODELS: &[&str] = &["claude-fable-5-1", "claude-fable-5-2"];
const AGY_EXTRA_MODELS: &[&str] = &[
    "gemini-4-carbon-medium",
    "gemini-4-carbon-high",
    "gemini-4-neon-low",
    "gemini-4-hydrogen-low",
    "gemini-4-hydrogen-medium",
    "gemini-4-hydrogen-high",
    "gemini-4-hydrogen-xhigh",
];
const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

fn push_unique(out: &mut Vec<String>, item: impl Into<String>) {
    let s = item.into();
    if !s.is_empty() && !out.iter().any(|x| x == &s) {
        out.push(s);
    }
}

pub fn parse_agy_models(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let id = line.split_whitespace().next().unwrap_or("");
        if id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            push_unique(&mut out, id);
        }
    }
    out
}

pub fn parse_codex_models(json_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(json_text) else { return out };
    let Some(models) = v["models"].as_array() else { return out };
    for m in models {
        if m["visibility"].as_str() == Some("hide") {
            continue;
        }
        if let Some(slug) = m["slug"].as_str().or_else(|| m["id"].as_str()) {
            push_unique(&mut out, slug);
        }
    }
    out
}

fn static_raw_models(provider: &str) -> Vec<String> {
    let mut out = Vec::new();
    match provider {
        "codex" => {
            for (_, m, _) in LEVELS {
                push_unique(&mut out, m);
            }
            for &m in CODEX_EXTRA_MODELS {
                push_unique(&mut out, m);
            }
        }
        "claude" => {
            for (_, m, _) in CLAUDE_LEVELS {
                push_unique(&mut out, m);
            }
            for &m in CLAUDE_EXTRA_MODELS {
                push_unique(&mut out, m);
            }
        }
        "antigravity" => {
            for (_, m, _) in AGY_LEVELS {
                push_unique(&mut out, m);
            }
            for &m in AGY_EXTRA_MODELS {
                push_unique(&mut out, m);
            }
        }
        _ => {}
    }
    out
}

fn display_models(provider: &str, raw: &[String]) -> Vec<String> {
    let strip = provider == "antigravity";
    let mut models = Vec::new();
    for m in raw {
        push_unique(&mut models, if strip { strip_effort_suffix(m) } else { m.as_str() });
    }
    models
}

pub fn provider_default(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "codex" => Some(PLANNER_MODEL),
        "claude" => Some(CLAUDE_PLANNER),
        "antigravity" => Some((strip_effort_suffix(AGY_PLANNER.0), AGY_PLANNER.1)),
        _ => None,
    }
}

fn resolve_agy_model(raw_models: &[String], base: &str, effort: &str) -> Option<String> {
    if !raw_models.iter().any(|m| strip_effort_suffix(m) == base) {
        return None;
    }
    let exact = format!("{base}-{effort}");
    if raw_models.iter().any(|m| m == &exact) {
        return Some(exact);
    }
    if effort == "xhigh" {
        let high = format!("{base}-high");
        if raw_models.iter().any(|m| m == &high) {
            return Some(high);
        }
    }
    if raw_models.iter().any(|m| m == base) {
        return Some(base.to_string());
    }
    let med = format!("{base}-medium");
    if raw_models.iter().any(|m| m == &med) {
        return Some(med);
    }
    raw_models.iter().find(|m| strip_effort_suffix(m) == base).cloned()
}

pub fn chat_selection_with_models(eng: &Engine, context: &Value, raw_models: &[String]) -> Result<(String, String), String> {
    let default = match eng {
        Engine::Codex { .. } => PLANNER_MODEL,
        Engine::Claude { .. } => CLAUDE_PLANNER,
        Engine::Antigravity { .. } => AGY_PLANNER,
    };
    let effort = match context["effort"].as_str().unwrap_or("default") {
        "default" | "" => default.1,
        "fast" => "low",
        "deep" => "high",
        e @ ("low" | "medium" | "high" | "xhigh") => e,
        _ => return Err("Unknown reasoning effort.".into()),
    };
    if matches!(eng, Engine::Antigravity { .. }) {
        let raw = context["model"].as_str().filter(|s| !s.is_empty());
        let base = raw.map(strip_effort_suffix).unwrap_or_else(|| strip_effort_suffix(default.0));
        let resolved = resolve_agy_model(raw_models, base, effort)
            .ok_or_else(|| format!("Model '{}' is not available for this provider.", raw.unwrap_or(base)))?;
        return Ok((resolved, effort.into()));
    }
    let model = context["model"].as_str().filter(|s| !s.is_empty()).unwrap_or(default.0);
    if model != default.0 && !raw_models.iter().any(|m| m == model) {
        return Err(format!("Model '{model}' is not available for this provider."));
    }
    Ok((model.into(), effort.into()))
}

pub const CLAUDE_LEVELS: [(&str, &str, &str); 4] = [
    ("easy", "claude-haiku-5-5", "low"),
    ("normal", "claude-sonnet-5-5", "medium"),
    ("hard", "claude-opus-5-5", "high"),
    ("hardest", "claude-opus-5-5", "xhigh"),
];
pub(crate) const CLAUDE_PLANNER: (&str, &str) = ("claude-sonnet-5-5", "medium");
pub const AGY_LEVELS: [(&str, &str, &str); 4] = [
    ("easy", "gemini-4-carbon-low", "low"),
    ("normal", "gemini-4-neon-medium", "medium"),
    ("hard", "gemini-4-neon-high", "high"),
    ("hardest", "gemini-4-neon-xhigh", "xhigh"),
];
pub(crate) const AGY_PLANNER: (&str, &str) = ("gemini-4-neon-medium", "medium");
const CLAUDE_AGENT: &str = "claude-agent";
const AGY_AGENT: &str = "agy";
const STALL_MS: i64 = 240_000;
const MAX_STALL_CHECKS: u8 = 2;
pub(crate) const PHONE_ID: &str = "phone-iphone";
const NO_HOOKS: &str = r#"{"disableAllHooks": true}"#;
const RECHECK: &str = "Before stopping for the owner: is this truly only theirs (a decision, one-way door, or biometric)? If you need another device node, call request_help(kind=\"capability\", ...). Otherwise keep going; if truly theirs, end the same way again.";
const MCP_NOTES: &str = "Hive tools are exposed via the `hive` MCP server. End every turn by calling `end_turn` (or outputting the end JSON) with done=true+outcome ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified; otherwise use done=false+why+need.";
const VM_NOTES: &str = "- VM shell (Ubuntu, root). Screen Xvfb :99 (`DISPLAY=:99 XAUTHORITY=/home/ubuntu/.Xauthority-99`; `vm-chrome`, `vm-shot`, xdotool). Credential vault: `hive-cred list`, `type_password`. Shared files: /var/lib/hive/files.";

pub(crate) fn node_online(n: &Value) -> bool {
    n["seen"].as_i64().unwrap_or(0) > now() - 90_000 && (n["id"] != PHONE_ID || hive_phone::connected())
}

fn auto_update_clis(state: &std::path::Path) {
    let stamp = state.join("cli-update.stamp");
    let recent = stamp
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|e| e < Duration::from_secs(12 * 3600));
    if recent {
        return;
    }
    let _ = std::fs::write(&stamp, now().to_string());
    let mut args = vec!["install", "-g", "@anthropic-ai/claude-code@latest", "@openai/codex@latest"];
    if std::path::Path::new("/root/.local/lib/node_modules").is_dir() {
        args.splice(1..1, ["--prefix", "/root/.local"]);
    }
    let _ = std::process::Command::new("npm")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::process::Command::new("agy")
        .arg("update")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

pub(crate) fn list_values(v: &Value) -> Vec<Value> {
    match v {
        Value::String(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        o => o.clone(),
    }
    .as_array()
    .cloned()
    .unwrap_or_default()
}

pub fn list(v: &Value) -> Vec<String> {
    list_values(v).iter().filter_map(|x| x.as_str().map(String::from)).collect()
}

fn names(tools: &[Value]) -> String {
    let mut n: Vec<String> = tools.iter().map(|t| s(&t["name"])).collect();
    n.sort();
    n.join(",")
}

fn end_schema() -> Value {
    let st = |d: &str| json!({ "type": "string", "description": d });
    json!({
        "type": "object", "additionalProperties": false, "required": ["done", "outcome", "why", "need"],
        "properties": {
            "done": { "type": "boolean", "description": "True ONLY after every requested observable deliverable has already happened, been delivered/rendered, and been verified." },
            "outcome": st("Concrete verified deliverable that already happened (never pending or unrendered work)."), "why": st("Why you stopped."), "need": st("What you need from owner.")
        }
    })
}

fn ended(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).ok().filter(|v| v["done"].is_boolean())
}

fn gate_completion(end: &Value, ev: &TurnEvidence) -> Option<(&'static str, String)> {
    if end["done"] != true {
        return None;
    }
    if s(&end["outcome"]).trim().is_empty() {
        return Some((
            "done:true empty outcome",
            "You ended with done=true and an empty outcome. Verify the deliverable and state the exact verified outcome.".into(),
        ));
    }
    if let Some(err) = &ev.last_failed {
        return Some((
            "done:true unrecovered failure",
            format!("Last action failed ({err}) with no verifying step afterward. Verify recovery, then end again."),
        ));
    }
    if ev.edited {
        return Some((
            "done:true unverified edit",
            "Files were edited without a verifying command/check afterward. Verify it, then end again.".into(),
        ));
    }
    None
}

fn format_memory_hit(m: &Value) -> String {
    match s(&m["tier"]).as_str() {
        "profile" => format!("- [profile] {}: {}\n", s(&m["key"]), short(&s(&m["value"]), 200)),
        "contact" => format!(
            "- [contact] {} ({}, {}): {}\n",
            s(&m["name"]), s(&m["relation"]), s(&m["email"]), short(&s(&m["notes"]), 160)
        ),
        "playbook" => format!("- [playbook] {} ({}): {}\n", s(&m["host"]), s(&m["title"]), short(&s(&m["steps"]), 200)),
        _ => String::new(),
    }
}

fn active_session_state(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, proj: &str) -> (usize, String) {
    let eff_proj = ops::resolve_project(hive, folder, proj);
    let objs: Vec<Value> = ops::list_objects(hive, "session_state", "", "", "", 20)
        .into_iter()
        .filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "archived" | "deleted"))
        .filter(|o| {
            let sc = s(&o["scope"]);
            sc.trim().is_empty() || crate::db::scope_applies(&sc, nodes, site, app, folder, &eff_proj)
        })
        .take(6)
        .collect();
    let mut out = String::new();
    for o in &objs {
        let d = if o["data"].as_object().is_none_or(|m| m.is_empty()) {
            String::new()
        } else {
            format!(": {}", short(&o["data"].to_string(), 240))
        };
        out += &format!("- {}{d}\n", s(&o["title"]));
    }
    (objs.len(), out)
}

impl Hive {
    pub fn new(
        db: Db,
        state: PathBuf,
        repo: Option<PathBuf>,
        engine: Engine,
        version: String,
        local: String,
    ) -> Arc<Hive> {
        Arc::new(Hive {
            db,
            state,
            repo,
            engine,
            version,
            local,
            running: Mutex::new(HashMap::new()),
            nudges: Mutex::new(HashMap::new()),
            rechecked: Mutex::new(HashSet::new()),
            evidence: Mutex::new(HashMap::new()),
            last: Mutex::new(HashMap::new()),
            monitors: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            assignments: Mutex::new(()),
            planning: AtomicBool::new(false),
            pending_restart: AtomicBool::new(false),
            reinstall_lock: Mutex::new(()),
            changed: (Mutex::new(0), Condvar::new()),
            mcp: Mutex::new(HashMap::new()),
            moved_to: Mutex::new(None),
            model_cache: Mutex::new(HashMap::new()),
            call_loops: Mutex::new(HashMap::new()),
        })
    }

    fn is_stub(&self) -> bool {
        matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty())
            && self.local.is_empty()
    }

    pub fn raw_provider_models(&self, provider: &str) -> Vec<String> {
        if let Some((at, list)) = self.model_cache.lock().unwrap().get(provider) {
            if at.elapsed() < MODEL_CACHE_TTL {
                return list.clone();
            }
        }
        let mut out = Vec::new();
        match provider {
            "antigravity" if !self.is_stub() => {
                if let Some(bin) = crate::setup::find_bin(&self.state, "antigravity") {
                    let mut cmd = Command::new(bin);
                    cmd.arg("models").envs(crate::setup::engine_env(&self.state, "antigravity"));
                    if let Ok(res) = cmd.output() {
                        if res.status.success() {
                            out = parse_agy_models(&String::from_utf8_lossy(&res.stdout));
                        }
                    }
                }
            }
            "codex" => {
                let mut paths = vec![self.state.join("codex/models_cache.json")];
                for (k, v) in crate::setup::engine_env(&self.state, "codex") {
                    if k == "CODEX_HOME" && !v.is_empty() {
                        paths.insert(0, PathBuf::from(v).join("models_cache.json"));
                    }
                }
                if !self.is_stub() {
                    if let Ok(home) = std::env::var("HOME") {
                        paths.push(PathBuf::from(home).join(".codex/models_cache.json"));
                    }
                }
                for path in paths {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        out = parse_codex_models(&text);
                        if !out.is_empty() {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
        for m in static_raw_models(provider) {
            push_unique(&mut out, m);
        }
        self.model_cache.lock().unwrap().insert(provider.to_string(), (Instant::now(), out.clone()));
        out
    }

    pub fn provider_models(&self, provider: &str) -> Vec<String> {
        display_models(provider, &self.raw_provider_models(provider))
    }

    pub fn planning_folders(&self) -> Vec<String> {
        self.db
            .all(
                "select distinct coalesce(json_extract(context,'$.folder'),'') as folder from requests where status in ('new','planning') and coalesce(agent,'')='' and node not like 'monitor:#%' and node not like 'worker:#%'",
                &[],
            )
            .into_iter()
            .map(|r| s(&r["folder"]))
            .collect()
    }

    pub fn is_planning(&self) -> bool {
        !self.planning_folders().is_empty()
    }

    pub fn engine_name(&self) -> &'static str {
        Self::engine_id(&self.engine)
    }
    fn engine_id(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => "claude",
            Engine::Antigravity { .. } => "antigravity",
            Engine::Codex { .. } => "codex",
        }
    }
    fn worker_kind_for(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => CLAUDE_AGENT,
            Engine::Antigravity { .. } => AGY_AGENT,
            Engine::Codex { .. } => "codex",
        }
    }
    pub fn model_for_engine(e: &Engine, level: &str) -> (&'static str, &'static str) {
        let t = match e {
            Engine::Claude { .. } => &CLAUDE_LEVELS,
            Engine::Antigravity { .. } => &AGY_LEVELS,
            Engine::Codex { .. } => &LEVELS,
        };
        let (_, m, eff) = t.iter().find(|l| l.0 == level).copied().unwrap_or(t[1]);
        (m, eff)
    }
    pub fn model_for(&self, level: &str) -> (&'static str, &'static str) {
        Self::model_for_engine(&self.engine, level)
    }
    fn mk_engine(state: &Path, id: &str, bin: &Path) -> Engine {
        let (cmd, env) = (bin.to_string_lossy().into(), crate::setup::engine_env(state, id));
        match id {
            "claude" => Engine::Claude { cmd, env },
            "antigravity" => Engine::Antigravity { cmd, env },
            _ => Engine::Codex { cmd, env },
        }
    }
    pub fn resolve_engine(&self, requested: &str) -> Result<Engine, String> {
        let req = requested.trim();
        let target = if req.is_empty() || req.eq_ignore_ascii_case("auto") {
            let def = crate::setup::engine(&self.state);
            if def != self.engine_name() {
                if let Some(bin) = crate::setup::find_bin(&self.state, &def) {
                    if crate::setup::probe_account(&self.state, &def).1 {
                        return Ok(Self::mk_engine(&self.state, &def, &bin));
                    }
                }
            }
            return Ok(self.engine.clone());
        } else {
            crate::setup::normalize_engine(req)
                .ok_or_else(|| format!("Unknown AI provider '{req}' (use codex|claude|antigravity)."))?
        };
        let stub = match &self.engine {
            Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } => cmd.is_empty(),
        };
        if target == self.engine_name() && stub {
            return Ok(self.engine.clone());
        }
        let bin = crate::setup::find_bin(&self.state, target)
            .ok_or_else(|| format!("{} is not installed on this Hive Server.", crate::setup::label(target)))?;
        if !crate::setup::probe_account(&self.state, target).1 {
            return Err(format!(
                "{} is not signed in on this Hive Server. Open Accounts to sign in on the server.",
                crate::setup::label(target)
            ));
        }
        Ok(Self::mk_engine(&self.state, target, &bin))
    }

    pub fn start_phone(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let token = crate::api::random(24);
            self.db.run("delete from tokens where node='phone:iPhone'", &[]);
            self.db.run(
                "insert into tokens(hash, node, at) values(?,?,?)",
                args!(crate::api::hash(&token), "phone:iPhone", now()),
            );
            hive_phone::start(
                self.state.clone(),
                hive_protocol::Conf { server: self.local.clone(), token, id: PHONE_ID.into() },
            );
        });
    }

    pub fn bump(&self) {
        *self.changed.0.lock().unwrap() += 1;
        self.changed.1.notify_all();
    }

    pub fn wait_until<T>(&self, ms: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            let seen = *self.changed.0.lock().unwrap();
            if let Some(v) = f() {
                return Some(v);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let g = self.changed.0.lock().unwrap();
            if *g != seen {
                continue;
            }
            let _ = self.changed.1.wait_timeout(g, left.min(Duration::from_secs(5))).unwrap();
        }
    }

    pub fn log(&self, agent: i64, task: i64, request: i64, who: &str, text: &str) {
        let t_now = now();
        let body = if matches!(who, "tool-item" | "orchestrator input" | "session input" | "model input") {
            text.to_string()
        } else {
            short(text, 20000)
        };
        self.db.run(
            "insert into log(at, agent_id, task_id, request_id, who, text) values(?,?,?,?,?,?)",
            args!(t_now, agent, task, request, who, body),
        );
        if agent > 0 && task > 0 && matches!(who, "agent" | "thinking" | "command" | "tool-item" | "files" | "progress") {
            self.db.run("update tasks set updated=? where id=? and status='working'", args!(t_now, task));
        }
        self.bump();
    }

    pub(crate) fn maybe_schedule_monitor(&self, task: i64, reason: &str, prompt: &str) -> bool {
        if task <= 0 {
            return false;
        }
        let node = format!("monitor:#{task}");
        if self
            .db
            .get("select 1 from requests where node=? and status in ('new','planning')", args!(node.clone()))
            .is_some()
        {
            return false;
        }
        let t_now = now();
        if reason == "stall" {
            let last_act = self
                .db
                .get("select coalesce(updated,at,0) as u from tasks where id=?", args!(task))
                .and_then(|r| r["u"].as_i64())
                .unwrap_or(0);
            let mut m = self.monitors.lock().unwrap();
            let e = m.entry(task).or_insert((0, 0));
            if last_act > e.0 {
                e.1 = 0;
            }
            if e.1 >= MAX_STALL_CHECKS || (e.0 > 0 && t_now - e.0 < STALL_MS) {
                return false;
            }
            *e = (t_now, e.1 + 1);
        }
        let rid = self.db.run(
            "insert into requests(at,node,agent,text,context) values(?,?,'',?,?)",
            args!(t_now, node, prompt, json!({"monitor_task":task,"reason":reason}).to_string()),
        );
        self.log(0, task, rid, "monitor", &format!("Orchestrator check-in ({reason}) scheduled for task #{task}."));
        true
    }

    pub fn run(self: &Arc<Self>) {
        self.db.run(
            "update requests set status='dropped', reply='Skipped stale check-in from before restart.' where status in ('new','planning') and node like 'monitor:#%'",
            &[],
        );
        self.db.run(
            "update requests set status='external', reply='Handled in source session.' where status in ('new','planning') and coalesce(agent,'')!=''",
            &[],
        );
        self.db.run("update requests set status='new' where status='planning'", &[]);
        self.reconcile_statuses();
        {
            let me = self.clone();
            std::thread::spawn(move || me.resume_working());
        }
        {
            let state = self.state.clone();
            std::thread::spawn(move || loop {
                auto_update_clis(&state);
                std::thread::sleep(Duration::from_secs(12 * 3600));
            });
        }
        loop {
            self.tick();
            let seen = *self.changed.0.lock().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            self.wait_until(3000, || (*self.changed.0.lock().unwrap() != seen).then_some(()));
        }
    }

    pub fn external_check_in(&self, agent: i64) {
        let was_idle = self.db.get("select status from agents where id=? and kind='claude'", args!(agent)).is_some_and(|r| s(&r["status"]) != "working");
        self.db.run("update agents set status='working', updated=? where id=? and kind='claude' and exists (select 1 from tasks where agent_id=agents.id and status in ('idle','working'))", args!(now(), agent));
        self.db.run("update tasks set status='working', updated=? where agent_id=? and status in ('idle','working')", args!(now(), agent));
        if was_idle { self.bump(); }
    }

    pub fn external_idle(&self, agent: i64) {
        self.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working'", args!(now(), agent));
        self.db.run("update agents set status='idle', updated=? where id=? and kind='claude' and status='working'", args!(now(), agent));
        self.bump();
    }

    pub(crate) fn reconcile_statuses(&self) {
        // A stopped worker cannot leave its task claiming to be running. Keep the
        // activity timestamp so the watchdog can still supervise unfinished work.
        self.db.run(
            "update tasks set status='idle' where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where status='idle')",
            args!(now() - 120_000),
        );
        self.db.run(
            "update agents set status=case when (select status from tasks where id=agents.task_id)='done' then 'done' else 'idle' end where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs'))",
            &[],
        );
    }

    pub(crate) fn next_request_to_plan(&self) -> Option<i64> {
        self.db
            .get(
                "select id from requests where status='new' and coalesce(agent,'')='' order by case when node like 'monitor:#%' then 2 when node like 'worker:#%' then 1 else 0 end, id limit 1",
                &[],
            )
            .and_then(|r| r["id"].as_i64())
    }

    /// Starts the next planning turn and returns the request it answers. Messages the owner sent to the same chat while
    /// the planner was busy ride along with the newest of them, so a burst costs one turn instead of one each.
    pub(crate) fn start_turn(&self) -> Option<i64> {
        const BURST: &str = "status='new' and coalesce(agent,'')='' and id>=?1 and node not like 'monitor:#%' and node not like 'worker:#%' and node=(select node from requests where id=?1) and coalesce(context,'')=(select coalesce(context,'') from requests where id=?1)";
        let first = self.next_request_to_plan()?;
        let id = self
            .db
            .get(&format!("select max(id) id from requests where {BURST}"), args!(first))
            .and_then(|r| r["id"].as_i64())
            .unwrap_or(first);
        self.db.run(&format!("update requests set status='planning' where id=?1 or ({BURST})"), args!(first));
        Some(id)
    }

    /// Closes the messages that rode along with request `id`: answered by its reply, or back in line if it failed.
    pub(crate) fn settle_burst(&self, id: i64, answered: bool) {
        if answered {
            self.db.run(
                "update requests set status='planned', reply=? where status='planning' and id<>?",
                args!(format!("Answered together with request #{id}."), id),
            );
        } else {
            self.db.run("update requests set status='new' where status='planning' and id<>?", args!(id));
        }
    }

    /// Restarts the server now, or right after the planning turn in flight has saved its reply: a restart that kills
    /// a turn makes it run again from the start. True when the restart is waiting for a turn.
    pub(crate) fn restart_after_turn(&self) -> bool {
        self.pending_restart.store(true, Ordering::SeqCst);
        if self.planning.load(Ordering::SeqCst) {
            return true;
        }
        if self.pending_restart.swap(false, Ordering::SeqCst) {
            crate::vm::restart_server();
        }
        false
    }

    fn tick(self: &Arc<Self>) {
        self.reconcile_statuses();
        self.db.run("update tasks set status='idle', updated=? where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where kind='claude')", args!(now(), now() - 300_000));
        self.db.run(
            "update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?",
            args!(now() - 300_000),
        );
        self.db.run(
            "update tasks set status='dropped', updated=? where status='idle' and coalesce(updated,at,0)<?",
            args!(now(), now() - 7 * 86_400_000),
        );

        if self.planning.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            if let Some(id) = self.start_turn() {
                self.bump();
                let me = self.clone();
                std::thread::spawn(move || me.plan(id));
            } else {
                self.planning.store(false, Ordering::SeqCst);
            }
        }
        for t in
            self.db.all("select id, depends_on from tasks where status='open' and agent_id is null order by id", &[])
        {
            let (id, dep) = (t["id"].as_i64().unwrap_or(0), t["depends_on"].as_i64().unwrap_or(0));
            if dep > 0 {
                let st = self
                    .db
                    .get("select status from tasks where id=?", args!(dep))
                    .map(|r| s(&r["status"]))
                    .unwrap_or_default();
                if st == "dropped" {
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                        args!(
                            format!("Prerequisite task #{dep} was dropped."),
                            "Drop this task or tell Hive how to proceed.",
                            now(),
                            id
                        ),
                    );
                    self.bump();
                    continue;
                }
                if st != "done" {
                    continue;
                }
            }
            self.db.run("update tasks set status='working', updated=? where id=?", args!(now(), id));
            let me = self.clone();
            std::thread::spawn(move || me.start_agent(id));
        }
        for a in self.db.all("select id from agents where kind!='claude' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks where agent_id=agents.id and status='queued')", &[]) {
            if let Some(t) = self.db.get("select id from tasks where agent_id=? and status='queued' order by id limit 1", args!(a["id"].as_i64().unwrap_or(0))) {
                self.start_agent(t["id"].as_i64().unwrap_or(0));
            }
        }
        for t in self.db.all(
            "select id, every from tasks where every>0 and status='done' and updated<=?-every*3600000",
            args!(now()),
        ) {
            let (id, every) = (t["id"].as_i64().unwrap_or(0), t["every"].as_i64().unwrap_or(0));
            if let Err(e) = self.message_task(
                id,
                0,
                &format!("Time for this task's next run (repeats every {every}h): do it again."),
                "hive",
            ) {
                eprintln!("couldn't repeat task {id}: {e}");
                self.db.run("update tasks set updated=? where id=?", args!(now(), id));
            }
        }
        for t in self.db.all("select t.id, t.agent_id, t.title, coalesce(t.updated,t.at,0) as last_act from tasks t join agents a on a.id=t.agent_id where t.status='working' and a.kind!='claude' and coalesce(t.updated,t.at,0)<=?", args!(now() - STALL_MS)) {
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            if !self.running.lock().unwrap().contains_key(&aid) {
                continue;
            }
            let (id, title, mins) = (t["id"].as_i64().unwrap_or(0), s(&t["title"]), ((now() - t["last_act"].as_i64().unwrap_or(0)).max(0) / 60_000).max(1));
            self.maybe_schedule_monitor(id, "stall", &format!("Watchdog: task #{id} ({title}) silent for ~{mins}m. Inspect live logs via inspect(kind=\"task\", id={id}), steer/unblock with manage_worker, or update the owner."));
        }
    }

    fn resume_working(self: &Arc<Self>) {
        for a in
            self.db.all("select id from agents where kind!='claude' and status='working' and thread is not null", &[])
        {
            self.spawn_turn(
                a["id"].as_i64().unwrap_or(0),
                "Hive restarted while you were working. Carry on with your task.".into(),
            );
        }
    }

    pub fn add_task(self: &Arc<Self>, request: i64, t: &Value) -> i64 {
        let level = {
            let l = s(&t["level"]);
            if LEVELS.iter().any(|x| x.0 == l) {
                l
            } else {
                "normal".into()
            }
        };
        let nodes = if t["nodes"].is_array() { t["nodes"].clone() } else { json!(["vm"]) };
        let req_row = self.db.get("select agent, context from requests where id=?", args!(request));
        let req_ctx = req_row
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .unwrap_or(Value::Null);
        let model = {
            let m = s(&t["model"]);
            if !m.trim().is_empty() { m.trim().to_string() } else { s(&req_ctx["model"]).trim().to_string() }
        };
        let effort = {
            let e = s(&t["effort"]);
            if !e.trim().is_empty() { e.trim().to_string() } else { s(&req_ctx["effort"]).trim().to_string() }
        };
        let prov = {
            let p = s(&t["provider"]);
            let raw = if !p.trim().is_empty() { p.trim().to_string() } else { s(&req_ctx["provider"]).trim().to_string() };
            if !raw.is_empty() {
                raw
            } else {
                let low = model.to_ascii_lowercase();
                if low.starts_with("claude") || low.contains("fable") || low.contains("opus") || low.contains("sonnet") || low.contains("haiku") {
                    "claude".into()
                } else if low.starts_with("gpt") || low.starts_with("o1") || low.starts_with("o3") || low.starts_with("o4") || low.contains("codex") || low.contains("astra") {
                    "codex".into()
                } else if low.starts_with("gemini") || low.contains("neon") || low.contains("agy") {
                    "antigravity".into()
                } else {
                    String::new()
                }
            }
        };
        let (every, dep, cont, proj) = (
            t["every"].as_i64().unwrap_or(0).max(0),
            t["depends_on"].as_i64().unwrap_or(0).max(0),
            t["continue_worker"].as_i64().or_else(|| t["continue_agent"].as_i64()).unwrap_or(0).max(0),
            s(&t["project"]).trim().to_string(),
        );
        ops::touch_project(self, &proj, &nodes);
        let mode = match s(&t["mode"]).trim() {
            "direct" => "direct",
            "external" => "external",
            _ => "worker",
        };
        let tid = self.db.run("insert into tasks(request_id,project,title,quote,nodes,level,every,depends_on,continue_agent,at,updated,provider,model,effort,mode) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)", args!(request, proj, s(&t["title"]), s(&t["quote"]), nodes, level, every, dep, cont, now(), now(), prov, model, effort, mode));
        if let Some(old_id) = t["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
            let note = format!("Superseded by task #{tid}: {}", short(&s(&t["title"]), 120));
            self.db.run("update tasks set status='done', outcome=?, progress=?, updated=? where id=? and status!='done'", args!(note.clone(), note, now(), old_id));
        }
        if let Some(req) = req_row
            .map(|r| s(&r["agent"]))
            .filter(|x| !x.is_empty())
            .or_else(|| {
                let a = s(&t["agent"]);
                (!a.trim().is_empty()).then(|| a.trim().to_string())
            })
        {
            let aid = self.agent_for_session(&req, tid);
            self.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));
            let quote = s(&t["quote"]);
            if !quote.trim().is_empty() {
                self.log(aid, tid, request, "owner", &quote);
            }
        }
        self.log(0, tid, request, "hive", &format!("New task #{tid}: {}", s(&t["title"])));
        self.bump();
        tid
    }

    pub fn start_direct_session(self: &Arc<Self>, b: &Value) -> Result<Value, String> {
        let prompt = {
            let p = s(&b["prompt"]);
            if p.trim().is_empty() { s(&b["text"]) } else { p }
        };
        if prompt.trim().is_empty() {
            return Err("Give a starting prompt for the session.".into());
        }
        let folder = crate::db::canonical_folder(&s(&b["folder"]));
        let proj = ops::resolve_project(self, &folder, &s(&b["project"]));
        let title = {
            let t = s(&b["title"]);
            if t.trim().is_empty() {
                short(prompt.lines().next().unwrap_or(&prompt).trim(), 72)
            } else {
                t.trim().into()
            }
        };
        let mut nodes = if b["nodes"].is_array() { list(&b["nodes"]) } else { vec!["vm".into()] };
        if nodes.is_empty() {
            nodes.push("vm".into());
        }
        if !folder.is_empty() && self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") {
            nodes.push("hive".into());
        }
        let ctx = json!({
            "folder": folder,
            "project": proj,
            "provider": s(&b["provider"]),
            "model": s(&b["model"]),
            "effort": s(&b["effort"]),
            "direct": true,
        });
        let rid = self.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,?,'',?,?,'direct','')",
            args!(now(), if s(&b["node"]).is_empty() { "direct".into() } else { s(&b["node"]) }, prompt.trim(), ctx),
        );
        let delay_mins = b["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 1440);
        let tid = self.add_task(
            rid,
            &json!({
                "title": title,
                "quote": prompt.trim(),
                "project": proj,
                "nodes": nodes,
                "level": s(&b["level"]),
                "provider": s(&b["provider"]),
                "model": s(&b["model"]),
                "effort": s(&b["effort"]),
                "mode": "direct",
            }),
        );
        self.log(0, tid, 0, "owner", prompt.trim());
        if delay_mins > 0 {
            let msg = format!("[queued] Scheduled on always-on server (starts in {delay_mins}m)");
            self.db.run("update tasks set status='queued', progress=?, updated=? where id=?", args!(msg.clone(), now(), tid));
            self.log(0, tid, 0, "hive", &msg);
            self.bump();
            let me = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs((delay_mins as u64) * 60));
                if me.db.get("select status from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["status"]) == "queued") {
                    me.start_agent(tid);
                }
            });
            return Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "mode": "direct", "status": "queued", "delay_minutes": delay_mins}));
        }
        self.bump();
        let me = self.clone();
        std::thread::spawn(move || me.start_agent(tid));
        Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "mode": "direct", "status": "open", "delay_minutes": 0}))
    }

    fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        if let Some(a) = self.db.get("select id from agents where kind='claude' and name=?", args!(name)) {
            let id = a["id"].as_i64().unwrap_or(0);
            self.db.run(
                "update agents set task_id=?, role='external', status='working', updated=? where id=?",
                args!(task, now(), id),
            );
            return id;
        }
        self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'working',?,?)", args!(task, name, now(), now()))
    }

    fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req =
            self.db.get("select * from requests where id=?", args!(task["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, app, folder) =
            (s(&task["project"]).trim().to_string(), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]));
        let mut t = format!(
            "{}\n\nTask #{} {}\nOwner words: \"{}\"\nRequest (from {}): {}\n",
            self.prompt("worker").unwrap_or_default(),
            task["id"],
            s(&task["title"]),
            s(&task["quote"]),
            s(&req["node"]),
            s(&req["text"])
        );
        if !proj.is_empty() {
            t += &format!("Project: {proj}\n");
        }
        for e in self.db.all(
            "select who,text from log where task_id=? and who in ('owner','orchestrator') order by id",
            args!(task["id"].clone()),
        ) {
            t += &format!(
                "\n{} follow-up: {}\n",
                if e["who"] == "owner" { "Owner" } else { "Orchestrator" },
                s(&e["text"])
            );
        }
        for m in self.db.all(
            "select from_task, kind, text from messages where to_task=? and kind!='inbox' order by id limit 10",
            args!(task["id"].clone()),
        ) {
            t += &format!("\nHandoff [{}] from #{}: {}\n", s(&m["kind"]), m["from_task"], s(&m["text"]));
        }
        if !ctx.as_object().is_none_or(|o| o.is_empty()) {
            t += &format!("Context: {ctx}\n");
        }
        if !proj.is_empty() {
            if let Some(sum) = self
                .db
                .get("select summary from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["summary"]))
                .filter(|x| !x.is_empty())
            {
                t += &format!("\nProject summary: {sum}\n");
            }
            for r in self.db.all("select id, title, outcome from tasks where lower(project)=lower(?) and status='done' and id!=? order by id desc limit 2", args!(proj.clone(), task["id"].clone())).iter().rev() {
                t += &format!("- Done #{} {}: {}\n", r["id"], s(&r["title"]), short(&s(&r["outcome"]), 240));
            }
        }
        t += "\nUse `memory`, `history`, `handoff` (action='list'|'send'), `ui` (live HTML task dashboard / shareable apps), `request_help` on demand.\n";
        let prompt_low = format!("{} {} {} {}", s(&task["title"]), s(&task["quote"]), s(&req["text"]), proj).to_lowercase();
        let target_path = if !folder.trim().is_empty() {
            folder.clone()
        } else if !proj.is_empty() {
            self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone()))
                .map(|r| s(&r["path"])).unwrap_or_default()
        } else {
            String::new()
        };
        let matched_rules: Vec<Value> = ops::rules_for(self, &nodes, &site, &app, &folder, &proj)
            .into_iter()
            .filter(|r| {
                s(&r["code"]).trim().is_empty()
                    && s(&r["check_cmd"]).trim().is_empty()
                    && hive_protocol::rules::when_matches(r, "task_start", &target_path, &prompt_low)
            })
            .collect();
        let rule_ids: Vec<i64> = matched_rules.iter().filter_map(|r| r["id"].as_i64()).collect();
        if !rule_ids.is_empty() {
            ops::record_rule_telemetry(self, &rule_ids, true);
        }
        t += "\nRules (most-specific first):\n";
        let rules = ops::format_rules_organized(&matched_rules);
        if !rules.is_empty() {
            t += &rules;
            t.push('\n');
        }
        let mem_hits = crate::memory::search(&self.db, &format!("{} {} {}", s(&task["title"]), s(&task["quote"]), proj), "", 3);
        if !mem_hits.is_empty() {
            t += "\nRelevant memory:\n";
            for m in &mem_hits {
                t += &format_memory_hit(m);
            }
        }
        let (ss_count, ss_text) = active_session_state(self, &nodes, &site, &app, &folder, &proj);
        if ss_count > 0 {
            t += &format!("\nActive session constraints (`session_state`):\n{ss_text}");
        }
        let tid = task["id"].as_i64().unwrap_or(0);
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if tid > 0 || !rule_ids.is_empty() {
            let note = format!("rules:{}, memory:{}, session_state:{ss_count}", rule_ids.len(), mem_hits.len());
            ops::record_context_inject(self, tid, aid, "task_start", &rule_ids, &note);
        }
        if nodes.iter().any(|n| n == "browser") {
            let mut hosts: Vec<String> =
                (!site.is_empty()).then(|| crate::memory::normalize_host(&site)).into_iter().collect();
            for h in crate::memory::extract_hosts(&format!(
                "{} {} {}",
                s(&task["title"]),
                s(&task["quote"]),
                s(&req["text"])
            )) {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            let mut pbs = Vec::new();
            for h in hosts {
                for p in crate::memory::playbooks_for_host(&self.db, &h) {
                    if !pbs.iter().any(|m: &Value| m["id"] == p["id"]) {
                        pbs.push(p);
                    }
                }
            }
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                t += &format!("\nVerified site playbook(s):\n{hint}\n");
            }
        }
        t += "\nWhere you work:\n";
        if nodes.iter().any(|n| n == "vm" || n == "hive") {
            t += &if self.repo.is_some() {
                VM_NOTES.into()
            } else {
                format!("- Shell. Shared files: {}.", self.state.join("files").display())
            };
            if !proj.is_empty() && self.project_dir(&proj).is_ok_and(|d| d.is_dir()) {
                t += &format!("\n- Synced project workspace (`{proj}`) is already checked out in your working directory ({}).", self.cwd(task).display());
            }
        }
        if nodes.iter().any(|n| n == "hive") {
            if let Some(repo) = &self.repo {
                t += &format!("\n- Hive repo at {}; lock files before editing, then reinstall. Push a feature branch `hive/<slug>` and open a draft PR (`gh pr create --draft`).", repo.display());
            }
        }
        for n in self.db.all("select kind, notes from nodes order by seen desc", &[]) {
            if nodes.contains(&s(&n["kind"])) && !s(&n["notes"]).is_empty() {
                t += &format!("\n- {}", s(&n["notes"]));
            }
        }
        t
    }

    fn ready_for_task(&self, agent: i64) -> bool {
        self.db.get("select 1 from agents a join tasks t on t.id=a.task_id where a.id=? and a.status in ('idle','done') and t.status='done'", args!(agent)).is_some()
            && !self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn start_agent(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let Some(task) = self.db.get("select * from tasks where id=?", args!(task_id)) else {
            return;
        };
        if !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued") {
            return;
        }
        let eng = match self.resolve_engine(&s(&task["provider"])) {
            Ok(e) => e,
            Err(e) => {
                self.db.run(
                    "update tasks set status='needs', why=?, need='Sign in on Accounts or choose another AI provider.', updated=? where id=?",
                    args!(e.clone(), now(), task_id),
                );
                self.log(0, task_id, 0, "hive", &e);
                self.bump();
                return;
            }
        };
        let ((def_model, def_effort), kind) = (Self::model_for_engine(&eng, &s(&task["level"])), Self::worker_kind_for(&eng));
        let model = { let m = s(&task["model"]); if !m.trim().is_empty() { m.trim().to_string() } else { def_model.to_string() } };
        let effort = { let e = s(&task["effort"]); if !e.trim().is_empty() { e.trim().to_string() } else { def_effort.to_string() } };
        let owner = task["agent_id"].as_i64().or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self.db.get("select 1 from agents where id=? and kind=?", args!(cont, kind)).is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        let agent = if let Some(aid) = owner {
            self.db.run("update tasks set agent_id=?, status='queued' where id=?", args!(aid, task_id));
            if !self.ready_for_task(aid) {
                self.bump();
                return;
            }
            self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            aid
        } else {
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,'worker',?,'working',?,?,?,?)",
                args!(task_id, kind, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        self.db
            .run("update tasks set agent_id=?, status='working', updated=? where id=?", args!(agent, now(), task_id));
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }

    pub fn project_dir(&self, slug: &str) -> Result<PathBuf, String> {
        let clean = slug.trim();
        if clean.is_empty() || clean.contains("..") || clean.contains('/') || clean.contains('\\') {
            return Err("Give a valid project slug.".into());
        }
        Ok(self.state.join("work").join(clean))
    }

    fn cwd(&self, task: &Value) -> PathBuf {
        let proj = s(&task["project"]);
        let cwd = if let Some(r) = &self.repo {
            if list(&task["nodes"]).iter().any(|n| n == "hive") { r.clone() } else { self.project_cwd(&proj, &s(&task["id"])) }
        } else {
            self.project_cwd(&proj, &s(&task["id"]))
        };
        std::fs::create_dir_all(&cwd).ok();
        cwd
    }

    fn project_cwd(&self, proj: &str, task_id: &str) -> PathBuf {
        if !proj.is_empty() {
            if let Ok(dir) = self.project_dir(proj) {
                if dir.is_dir() {
                    return dir;
                }
            }
            if let Some(p) = self.db.get("select path from projects where lower(slug)=lower(?)", args!(proj)).map(|r| s(&r["path"])).filter(|p| !p.is_empty()) {
                let pb = PathBuf::from(&p);
                if pb.is_dir() {
                    return pb;
                }
            }
        }
        self.state.join("work").join(task_id)
    }

    fn kill_running(&self, agent: i64) {
        if let Some(slot) = self.running.lock().unwrap().remove(&agent) {
            if let Some(mut child) = slot.lock().unwrap().take() {
                child.kill().ok();
                child.wait().ok();
            }
        }
    }

    fn spawn_turn(self: &Arc<Self>, agent: i64, text: String) {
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
        let ((def_model, def_effort), cwd, token) =
            (Self::model_for_engine(&eng, &s(&task["level"])), self.cwd(&task), crate::api::random(24));
        let model = { let m = s(&task["model"]); if !m.trim().is_empty() { m.trim().to_string() } else { def_model.to_string() } };
        let effort = { let e = s(&task["effort"]); if !e.trim().is_empty() { e.trim().to_string() } else { def_effort.to_string() } };
        let want_tools = names(&self.tools_for(&self.task_kinds(&task)));
        let thread = s(&a["thread"]);
        let fresh = thread.is_empty() || s(&a["tools"]) != want_tools;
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
        self.db
            .run("update agents set tools=?, status='working', updated=? where id=?", args!(want_tools, now(), agent));
        self.mcp.lock().unwrap().insert(token.clone(), agent);
        let mcp_url = format!("{}/mcp/{token}", self.local);
        let schema_file = self.state.join(format!("end-schema-{agent}-{}.json", now()));
        let mut agy_home: Option<PathBuf> = None;
        let (mut cmd, prompt) = match &eng {
            Engine::Claude { cmd, env } => {
                let mut c = runner::base_cmd(cmd, env, &cwd);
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
                    NO_HOOKS,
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
                let mut c = runner::base_cmd(cmd, env, &cwd);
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
                let (h, e) = runner::agy_env(&self.state, env, &token, Some(&mcp_url))?;
                agy_home = h;
                let mut c = runner::base_cmd(cmd, &e, &cwd);
                c.args([
                    "--output-format",
                    "stream-json",
                    "--dangerously-skip-permissions",
                    "--disable-slash-commands",
                    "--model",
                    &model,
                    "--effort",
                    &effort,
                    "--json-schema",
                    &schema_file.to_string_lossy(),
                ]);
                if !fresh {
                    c.args(["--conversation", &thread]);
                }
                let msg = if fresh { format!("{sys}\n\n{text}") } else { text.to_string() };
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
        let mut parser = runner::StreamParser::default();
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
                    runner::Ev::Session(sid) => {
                        self.db.run("update agents set thread=? where id=?", args!(sid, agent));
                    }
                    runner::Ev::Usage(sid, u) => self.db.save_usage(&sid, agent, &u),
                    runner::Ev::Text(t) => {
                        if ended(&t).is_some() {
                            self.last.lock().unwrap().insert(agent, t);
                        } else if !t.trim().is_empty() {
                            self.log(agent, tid, 0, "agent", &t);
                        }
                    }
                    runner::Ev::Command { text, failed } => {
                        let cmd_line = text.lines().next().unwrap_or("").trim_start_matches("$ ");
                        self.record_evidence(agent, false, cmd_line, failed.then(|| short(&text, 200)));
                        if !text.is_empty() {
                            self.log(agent, tid, 0, "command", &text);
                        }
                    }
                    runner::Ev::Log(who, t) => {
                        if who == "files" {
                            self.record_evidence(agent, true, "", None);
                        }
                        if !t.is_empty() {
                            self.log(agent, tid, 0, who, &t);
                        }
                    }
                    runner::Ev::Error(e) => err_msg = Some(e),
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

    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        let task = self
            .db
            .get("select * from tasks where id=?", args!(task_id))
            .ok_or(format!("there's no task #{task_id}"))?;
        let Some(agent) = task["agent_id"].as_i64() else {
            self.log(0, task_id, request, from, text);
            if matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done") {
                let dep = task["depends_on"].as_i64().unwrap_or(0);
                let dep_dropped = dep > 0
                    && self
                        .db
                        .get("select status from tasks where id=?", args!(dep))
                        .is_some_and(|r| s(&r["status"]) == "dropped");
                if dep_dropped {
                    self.db.run(
                        "update tasks set status='open', depends_on=0, why=null, need=null, updated=? where id=?",
                        args!(now(), task_id),
                    );
                } else {
                    self.db.run(
                        "update tasks set status='open', why=null, need=null, updated=? where id=?",
                        args!(now(), task_id),
                    );
                }
            } else {
                self.db.run("update tasks set updated=? where id=?", args!(now(), task_id));
            }
            self.bump();
            return Ok(());
        };
        self.log(agent, task_id, request, from, text);
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        if s(&a["kind"]) == "claude" {
            self.db.run("update tasks set status='idle', why=null, need=null, updated=? where id=? and status in ('needs','done','dropped')", args!(now(), task_id));
            let msg_text = format!("From {from} about task #{task_id}: {text}");
            let msg_id = self.db.run(
                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)",
                args!(now(), agent, task_id, &msg_text),
            );
            self.bump();
            #[cfg(not(test))]
            self.maybe_resume_external_cli(&s(&a["name"]), task_id, msg_id, &msg_text);
            #[cfg(test)]
            let _ = msg_id;
            return Ok(());
        }
        if matches!(s(&task["status"]).as_str(), "idle" | "needs" | "done" | "dropped") {
            self.db.run(
                "update tasks set status='working', why=null, need=null, updated=? where id=?",
                args!(now(), task_id),
            );
        }
        if a["task_id"] != task["id"] {
            self.db.run("update tasks set status='queued', updated=? where id=?", args!(now(), task_id));
            self.bump();
            return Ok(());
        }
        self.kill_running(agent);
        self.nudges.lock().unwrap().remove(&agent);
        if let Some(ev) = self.evidence.lock().unwrap().get_mut(&agent) {
            ev.gate_rejections = 0;
            ev.last_gate_tag.clear();
        }
        self.spawn_turn(agent, format!("Message from {from}: {text}"));
        Ok(())
    }

    pub fn cli_resume_args(agent_name: &str, msg: &str) -> Option<(&'static str, Vec<String>)> {
        let (prefix, sid) = agent_name.split_once(':')?;
        let sid = sid.trim();
        if sid.is_empty() || sid.chars().any(char::is_whitespace) || sid.starts_with('-') {
            return None;
        }
        match prefix {
            "claude" => Some(("claude", vec!["--resume".into(), sid.into(), "-p".into(), msg.into()])),
            "codex" => Some(("codex", vec!["exec".into(), "resume".into(), sid.into(), msg.into()])),
            _ => None,
        }
    }

    #[cfg(not(test))]
    fn maybe_resume_external_cli(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) {
        let Some((cli, args_vec)) = Self::cli_resume_args(agent_name, msg) else { return };
        let Some(bin) = crate::setup::find_bin(&self.state, cli) else { return };
        let cwd = self.db.get("select r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id))
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .and_then(|c| c["folder"].as_str().map(String::from))
            .filter(|f| std::path::Path::new(f).is_dir());
        let Some(cwd) = cwd else { return };
        let me = self.clone();
        std::thread::spawn(move || {
            // Yield 600ms so an active `hive wait` long-poll consumes the message first without double-waking.
            std::thread::sleep(Duration::from_millis(600));
            if !me.db.get("select seen from messages where id=?", args!(msg_id)).is_some_and(|r| r["seen"].as_i64() == Some(0)) {
                return;
            }
            me.db.run("update messages set seen=1 where id=? and seen=0", args!(msg_id));
            let _ = std::process::Command::new(&bin)
                .args(&args_vec)
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        });
    }

    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self.db.get("select status from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if s(&t["status"]) != "queued" {
            return Err(format!("it's {}, not waiting", s(&t["status"])));
        }
        self.db.run("update tasks set agent_id=null, status='open', updated=? where id=?", args!(now(), task_id));
        self.bump();
        Ok(())
    }

    pub fn drop_task(self: &Arc<Self>, task_id: i64) {
        let Some(task) = self.db.get("select status from tasks where id=?", args!(task_id)) else {
            return;
        };
        if !matches!(s(&task["status"]).as_str(), "open" | "queued" | "working" | "needs" | "idle") {
            return;
        }
        self.db.run("update tasks set status='dropped', updated=? where id=?", args!(now(), task_id));
        if let Some(a) = self.db.get(
            "select a.id from agents a join tasks t on t.agent_id=a.id where t.id=? and a.task_id=t.id",
            args!(task_id),
        ) {
            let aid = a["id"].as_i64().unwrap_or(0);
            self.kill_running(aid);
            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), aid));
        }
        self.bump();
    }

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, cmd: &str, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        let mut map = self.evidence.lock().unwrap();
        let ev = map.entry(agent).or_default();
        if edited {
            ev.edited = true;
        } else if let Some(e) = failed {
            ev.last_failed = Some(e);
        } else if hive_protocol::rules::is_verify_command(cmd) {
            ev.last_failed = None;
            ev.edited = false;
        }
    }

    fn verify_diff_tier2(&self, cwd: &Path, title: &str, quote: &str) -> Option<(bool, String)> {
        if self.is_stub() {
            return None;
        }
        let diff = Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", "HEAD"]).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if diff.trim().is_empty() {
            return None;
        }
        let cur = self.engine_name();
        let eng = ["claude", "codex", "antigravity"]
            .into_iter()
            .filter(|&p| p != cur)
            .chain(std::iter::once(cur))
            .find_map(|p| self.resolve_engine(p).ok())?;
        let sel = match &eng {
            Engine::Codex { .. } => PLANNER_MODEL,
            Engine::Claude { .. } => CLAUDE_PLANNER,
            Engine::Antigravity { .. } => AGY_PLANNER,
        };
        let schema = json!({
            "type": "object", "additionalProperties": false, "required": ["approve", "issues"],
            "properties": {"approve": {"type": "boolean"}, "issues": {"type": "string"}}
        });
        let input = format!("Task: {title}\nRequest: {}\n\nGit diff (HEAD):\n{}", short(quote, 500), short(&diff, 12_000));
        let (v, _) = runner::plan_with_timeout(
            &eng, cwd, &self.state,
            "Read-only independent code reviewer. Check ONLY whether the diff satisfies the task safely without bugs, missing edge cases, or weakened tests. Do not run commands or edit files. Return JSON {approve, issues}.",
            &schema, &input, None, sel, 90,
        ).ok()?;
        Some((v["approve"].as_bool().unwrap_or(true), s(&v["issues"])))
    }

    fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        if let Some(hit) = {
            let m = self.evidence.lock().unwrap();
            let ev = m.get(&agent).cloned().unwrap_or_default();
            gate_completion(end, &ev)
        } {
            return Err(hit);
        }
        let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let cwd = self.cwd(&task_row);
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = Command::new("git")
            .args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"])
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let diff_files: Vec<String> = if is_git {
            let o = Command::new("git").args(["-C", &cwd_str, "diff", "--name-only", "HEAD"]).output();
            let raw = match o {
                Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
                _ => Command::new("git").args(["-C", &cwd_str, "diff", "--name-only"]).output()
                    .map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default(),
            };
            raw.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
        } else {
            vec![]
        };
        if let Some(prot) = diff_files.iter().find(|f| hive_protocol::rules::is_protected_path(f)) {
            return Err((
                "protected path modified",
                format!("Blocked: protected file `{prot}` was modified (`SPECS.md` and `AGENTS.md` are human-owned). Revert changes to `{prot}` and verify again."),
            ));
        }
        let req = self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (nodes, site, app, folder, proj) = (
            self.task_kinds(&task_row), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&task_row["project"]),
        );
        let prompt_low = format!("{} {} {}", s(&task_row["title"]), s(&task_row["quote"]), proj).to_lowercase();
        for r in ops::rules_for(self, &nodes, &site, &app, &folder, &proj) {
            let cmd = s(&r["check_cmd"]);
            if cmd.trim().is_empty() {
                continue;
            }
            let matches_when = hive_protocol::rules::when_matches(&r, "Stop", &cwd_str, &prompt_low)
                || diff_files.iter().any(|f| hive_protocol::rules::when_matches(&r, "Stop", f, &prompt_low));
            if !matches_when {
                continue;
            }
            let rid = r["id"].as_i64().unwrap_or(0);
            match hive_protocol::rules::run_check_cmd(&cmd, &cwd, 30) {
                Ok(()) => {
                    self.log(agent, task, 0, "check", &format!("pass: R{rid} `{}`", short(cmd.trim(), 80)));
                    ops::record_rule_telemetry(self, &[rid], true);
                }
                Err(err) => {
                    self.log(agent, task, 0, "check", &format!("fail: R{rid} `{}`: {}", short(cmd.trim(), 80), short(&err, 240)));
                    ops::record_rule_telemetry(self, &[rid], false);
                    return Err((
                        "check_cmd failed",
                        format!("Rule R{rid} check_cmd (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(cmd.trim(), 80)),
                    ));
                }
            }
        }
        let mut diff_stat = String::new();
        if is_git {
            if let Some(report) = hive_protocol::rules::bloat_report(&cwd_str) {
                return Err(("anti-bloat guard", report));
            }
            let (tier, stat, _) = hive_protocol::rules::diff_risk_tier(&cwd_str);
            diff_stat = stat;
            let need_verifier = tier == 2 && {
                let mut m = self.evidence.lock().unwrap();
                let ev = m.entry(agent).or_default();
                if !ev.verifier_done {
                    ev.verifier_done = true;
                    true
                } else {
                    false
                }
            };
            if need_verifier {
                match self.verify_diff_tier2(&cwd, &s(&task_row["title"]), &s(&task_row["quote"])) {
                    Some((false, issues)) => {
                        self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240)));
                        return Err((
                            "tier-2 verifier rejected",
                            format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."),
                        ));
                    }
                    _ => {
                        self.log(agent, task, 0, "check", "pass: verifier");
                    }
                }
            }
        }
        Ok(diff_stat)
    }

    fn needs_action_for(err: &str) -> &'static str {
        let low = err.to_ascii_lowercase();
        if ["limit", "quota", "429", "rate_limit", "overloaded", "billing"].iter().any(|k| low.contains(k)) {
            "Wait for the usage limit reset, switch model/provider, or reply to retry."
        } else if ["auth", "login", "sign in", "unauthorized", "401", "token", "expired", "api key"].iter().any(|k| low.contains(k)) {
            "Sign in to this provider again in Devices, or switch provider and reply to retry."
        } else {
            "Review the error above and reply to retry, switch model/provider, or drop this task."
        }
    }

    fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: &str, err: Option<&str>) {
        // The caller that interrupted this turn owns the replacement/drop state.
        // A superseded turn must not mark the new turn idle or consume its result.
        if status == "interrupted" {
            return;
        }
        let t = self
            .db
            .get("select status from tasks where id=?", args!(task))
            .map(|r| s(&r["status"]))
            .unwrap_or_default();
        let end = self.last.lock().unwrap().remove(&agent).and_then(|m| ended(&m));
        if t != "working" {
            self.db.run(
                "update agents set status=?, updated=? where id=?",
                args!(if t == "done" { "done" } else { "idle" }, now(), agent),
            );
            self.bump();
            return;
        }
        let total_tokens = self.db.usage_for(agent).and_then(|u| u["total"].as_i64()).unwrap_or(0);
        let gate = end.as_ref().filter(|e| e["done"] == true).map(|e| self.check_completion_gates(agent, task, e));
        match (end, gate) {
            (Some(_), Some(Err((tag, mut msg)))) => {
                let (rejections, same_twice) = {
                    let mut m = self.evidence.lock().unwrap();
                    let ev = m.entry(agent).or_default();
                    ev.gate_rejections = ev.gate_rejections.saturating_add(1);
                    let same = ev.last_gate_tag == tag && ev.gate_rejections >= 2;
                    ev.last_gate_tag = tag.into();
                    (ev.gate_rejections, same)
                };
                self.log(agent, task, 0, "gate", tag);
                if rejections >= 3 || total_tokens > 600_000 {
                    let why = short(&msg, 600);
                    let need = if total_tokens > 600_000 {
                        "Agent exceeded 600k token limit while failing completion gate; inspect output and reply to retry or drop."
                    } else {
                        "3 completion gate attempts failed; fix the failing check or reply to retry/drop."
                    };
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=?",
                        args!(why.clone(), need, format!("[needs] {}", short(&why, 220)), now(), task),
                    );
                    self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                    self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
                    self.evidence.lock().unwrap().remove(&agent);
                } else {
                    if same_twice {
                        msg = format!("Attack the Premise: two attempts failed the same gate — stop patching symptoms and challenge the underlying assumption.\n\n{msg}");
                    }
                    self.spawn_turn(agent, msg);
                }
            }
            (Some(e), None) if e["done"] != true && total_tokens <= 600_000 && self.rechecked.lock().unwrap().insert(agent) => {
                self.log(agent, task, 0, "gate", "done:false recheck");
                self.spawn_turn(agent, RECHECK.into());
            }
            (Some(e), Some(Ok(diff_stat))) => {
                if !diff_stat.is_empty() {
                    self.log(agent, task, 0, "diff", &diff_stat);
                }
                let _ = self.finish(agent, task, &e);
            }
            (Some(e), None) if self.finish(agent, task, &e) => {}
            _ if err.is_some_and(|e| !e.trim().is_empty()) => {
                let why = short(err.unwrap().trim(), 600);
                let need = Self::needs_action_for(&why);
                self.db.run(
                    "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=?",
                    args!(why, need, format!("[needs] {}", short(&why, 220)), now(), task),
                );
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
            }
            _ => {
                let n = {
                    let mut m = self.nudges.lock().unwrap();
                    let e = m.entry(agent).or_insert(0);
                    *e += 1;
                    *e
                };
                if n <= 2 && total_tokens <= 600_000 {
                    self.log(agent, task, 0, "gate", "missing structured end_turn");
                    self.spawn_turn(
                        agent,
                        "The task isn't finished and you didn't say why you stopped and what you need. Keep going."
                            .into(),
                    );
                } else {
                    let words = self
                        .db
                        .get(
                            "select text from log where agent_id=? and who in ('agent','hive','progress','command') and trim(text)!='' order by id desc limit 1",
                            args!(agent),
                        )
                        .map(|r| s(&r["text"]))
                        .unwrap_or_default();
                    let why = if words.trim().is_empty() {
                        "Agent exited 3 times without producing output or calling end_turn.".into()
                    } else {
                        format!("Agent stopped 3 times without finishing: {}", short(words.trim(), 500))
                    };
                    let need = "Check provider sign-in/usage limits in Devices, or reply to retry, switch model, or drop.";
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=?",
                        args!(why, need, format!("[needs] {}", short(&why, 220)), now(), task),
                    );
                    self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                }
            }
        }
        self.bump();
    }

    fn finish(&self, agent: i64, task: i64, e: &Value) -> bool {
        let info =
            self.db.get("select request_id, project, title from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let (req_id, proj, title) = (info["request_id"].as_i64().unwrap_or(0), s(&info["project"]), s(&info["title"]));
        if e["done"] == true {
            let out = s(&e["outcome"]);
            let prog = format!("[done] {}", short(&out, 240));
            self.db.run(
                "update tasks set status='done', outcome=?, progress=?, updated=? where id=?",
                args!(out, prog, now(), task),
            );
            if let Some(next_id) = self
                .db
                .get("select id from tasks where agent_id=? and status='working' order by id desc limit 1", args!(agent))
                .and_then(|r| r["id"].as_i64())
            {
                self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent));
            } else {
                self.db.run("update agents set status='done', updated=? where id=?", args!(now(), agent));
            }
            self.log(agent, task, 0, "done", &out);
            ops::record_project_outcome(self, &proj, task, &title, &out);
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) done: {}", short(&title, 100), short(&out, 240)));
            if !self.local.is_empty() && req_id > 0 {
                let total = self
                    .db
                    .get("select count(*) as n from tasks where request_id=?", args!(req_id))
                    .and_then(|r| r["n"].as_i64())
                    .unwrap_or(0);
                let left = self.db.get("select count(*) as n from tasks where request_id=? and status in ('open','queued','working','needs')", args!(req_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
                if total > 1 && left == 0 {
                    self.maybe_schedule_monitor(task, "complete", &format!("All {total} tasks for request #{req_id} finished (last #{task}: {title}). Inspect outcomes, verify quality, and synthesize a concise update (or reply empty string if already clear)."));
                }
            }
        } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
            let (why, need) = (s(&e["why"]), s(&e["need"]));
            let prog = format!("[blocked] {}", short(&need, 240));
            self.db.run(
                "update tasks set status='needs', why=?, need=?, progress=?, updated=? where id=?",
                args!(why, need, prog, now(), task),
            );
            if let Some(next_id) = self
                .db
                .get("select id from tasks where agent_id=? and status='working' order by id desc limit 1", args!(agent))
                .and_then(|r| r["id"].as_i64())
            {
                self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent));
            } else {
                self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
            }
            self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) needs owner: {}", short(&title, 100), short(&need, 200)));
            if !self.local.is_empty() {
                self.maybe_schedule_monitor(task, "needs", &format!("Task #{task} ({}) stopped needing help: {why} | Needs: {need}. Inspect task #{task}; unblock via manage_worker if you can, else leave a clear note (or empty reply if already clear).", short(&title, 100)));
            }
        } else {
            return false;
        }
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        true
    }

    pub fn end_task(&self, task: i64, e: &Value) -> Result<(), String> {
        let agent = self
            .db
            .get("select agent_id from tasks where id=?", args!(task))
            .and_then(|r| r["agent_id"].as_i64())
            .ok_or(format!("there's no task #{task} with an agent"))?;
        if self.finish(agent, task, e) {
            Ok(())
        } else {
            Err("Say done with outcome, or needs with why and need.".into())
        }
    }

    pub fn mcp(self: &Arc<Self>, token: &str, m: &Value) -> Result<Option<Value>, String> {
        let agent = self.mcp.lock().unwrap().get(token).copied().ok_or("no such agent")?;
        if agent == 0 {
            return Ok(hive_protocol::mcp::answer(
                m,
                "",
                || tools::orchestrator().iter().map(tools::for_mcp).collect(),
                |n, a| self.run_orchestrator_tool(n, a),
            ));
        }
        let task = self
            .db
            .get("select t.* from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent))
            .unwrap_or(json!({}));
        let tid = task["id"].as_i64().unwrap_or(0);
        let tools = || {
            let mut t: Vec<Value> = self.tools_for(&self.task_kinds(&task)).iter().map(tools::for_mcp).collect();
            t.push(json!({"name":"end_turn","description":"Say how your turn ended; call as your last action ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified.","inputSchema":end_schema()}));
            t
        };
        Ok(hive_protocol::mcp::answer(m, "", tools, |name, a| {
            if name != "end_turn" {
                return self.run_tool(name, a, agent, tid);
            }
            if !a["done"].is_boolean() {
                return (false, "Give done (true/false), with outcome or why+need.".into(), vec![]);
            }
            self.last.lock().unwrap().insert(
                agent,
                json!({"done":a["done"],"outcome":s(&a["outcome"]),"why":s(&a["why"]),"need":s(&a["need"])})
                    .to_string(),
            );
            (true, "Recorded. End your turn now.".into(), vec![])
        }))
    }

    // --- Locks & Tool Dispatch ---

    pub(crate) fn take_lock(&self, name: &str, agent: i64) -> Result<(), String> {
        let got = self.wait_until(120_000, || {
            let mut l = self.locks.lock().unwrap();
            match l.get(name) {
                Some((h, _)) if *h != agent => None,
                _ => {
                    l.insert(name.into(), (agent, now()));
                    Some(())
                }
            }
        });
        got.ok_or_else(|| {
            let h = self.locks.lock().unwrap().get(name).map(|x| x.0).unwrap_or(0);
            let holder = self
                .db
                .get("select t.id, t.title from agents a join tasks t on t.id=a.task_id where a.id=?", args!(h))
                .map(|r| format!("#{} {}", r["id"], s(&r["title"])))
                .unwrap_or_default();
            format!("The {name} is in use by task {holder}; try again or handoff to that task.")
        })
    }

    fn lock_files(&self, files: &[String], agent: i64) -> Result<Value, String> {
        let root = self.repo.as_ref().map(|r| format!("{}/", r.display())).unwrap_or_default();
        let files: Vec<String> = files
            .iter()
            .map(|f| f.trim().strip_prefix(root.as_str()).unwrap_or(f.trim()).trim_start_matches("./").into())
            .filter(|f: &String| !f.is_empty())
            .collect();
        if files.is_empty() {
            return Err("Name the files to lock.".into());
        }
        let mut locks = self.locks.lock().unwrap();
        if let Some((f, h)) = files
            .iter()
            .find_map(|f| locks.get(&format!("file {f}")).filter(|h| h.0 != agent).map(|h| (f.clone(), h.0)))
        {
            drop(locks);
            return Err(format!("{f} is locked by agent {h}; wait or handoff."));
        }
        for f in &files {
            locks.insert(format!("file {f}"), (agent, now()));
        }
        drop(locks);
        self.bump();
        Ok(json!(format!("Locked {}. No other worker can lock them until your turn ends.", files.join(", "))))
    }

    pub(crate) fn release_all(self: &Arc<Self>, agent: i64) {
        let (t0, mut macs) = (now(), vec![]);
        self.locks.lock().unwrap().retain(|lock, v| {
            if v.0 != agent {
                return true;
            }
            lock.strip_suffix(" input")
                .and_then(|id| self.db.get("select * from nodes where id=? and kind='mac'", args!(id)))
                .map(|node| macs.push((lock.clone(), node)))
                .is_some()
        });
        for (lock, node) in macs {
            let me = self.clone();
            std::thread::spawn(move || {
                me.call_node(&node, "mac_hand_back", &json!({}), agent, 30).ok();
                me.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent && v.1 <= t0));
                me.bump();
            });
        }
        self.bump();
    }

    pub fn locks(&self) -> Value {
        json!(self
            .locks
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| json!({ "lock": k, "agent": v.0, "since": v.1 }))
            .collect::<Vec<_>>())
    }

    pub(crate) fn kinds(&self) -> Vec<String> {
        let mut k = vec!["vm".to_string()];
        if self.repo.is_some() {
            k.push("hive".into());
        }
        k.extend(self.db.all("select distinct kind from nodes order by kind", &[]).iter().map(|r| s(&r["kind"])));
        k
    }

    pub(crate) fn task_kinds(&self, task: &Value) -> Vec<String> {
        let k = list(&task["nodes"]);
        if k.is_empty() {
            vec!["vm".into()]
        } else {
            k
        }
    }

    pub(crate) fn tools_for(&self, kinds: &[String]) -> Vec<Value> {
        const HIDDEN: &[&str] = &[
            "browser_type_password",
            "mac_type_password",
            "windows_type_password",
            "mac_hand_back",
            "mac_restore_phone_passcode",
        ];
        let mut out = tools::worker(kinds);
        let mut seen: HashSet<String> = out.iter().map(|t| s(&t["name"])).collect();
        for n in self.db.all("select kind, tools from nodes order by seen desc", &[]) {
            if !kinds.contains(&s(&n["kind"])) {
                continue;
            }
            for mut t in list_values(&n["tools"]) {
                let name = s(&t["name"]);
                if HIDDEN.contains(&name.as_str()) {
                    continue;
                }
                if n["kind"] == "browser" {
                    t["inputSchema"]["properties"]["browser"] =
                        json!({"type":"string","description":"Browser device ID from browser_devices."});
                }
                if seen.insert(name) {
                    out.push(t);
                }
            }
        }
        out
    }

    pub fn device_tools(&self) -> Value {
        let devices: Vec<Value> = self
            .db
            .all("select id, kind, coalesce(display_name,name) as name, seen from nodes order by seen desc", &[])
            .into_iter()
            .map(|n| json!({"id": n["id"], "kind": n["kind"], "name": n["name"], "online": node_online(&n)}))
            .collect();
        let kinds = ["browser", "mac", "phone", "windows"].map(String::from);
        let tools: Vec<Value> = self
            .tools_for(&kinds)
            .into_iter()
            .filter(|t| {
                let n = s(&t["name"]);
                n.starts_with("browser_") || n.starts_with("mac_") || n.starts_with("phone_") || n.starts_with("windows_") || matches!(n.as_str(), "type_password" | "page_code")
            })
            .collect();
        json!({"devices": devices, "tools": tools})
    }

    pub fn call_device_tool(self: &Arc<Self>, tool: &str, args: &Value, session: &str) -> Result<(String, Vec<String>), String> {
        let name = tool.trim();
        let allowed = (name.starts_with("browser_") || name.starts_with("mac_") || name.starts_with("phone_") || name.starts_with("windows_") || matches!(name, "type_password" | "page_code"))
            && !matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password" | "mac_restore_phone_passcode");
        if !allowed {
            return Err(format!("'{name}' is not an exposed device tool. Call device(action=\"list\") to see available browser/mac/phone/windows tools."));
        }
        let sname = if session.trim().is_empty() { "external:mcp" } else { session.trim() };
        let (aid, tid) = self
            .db
            .get("select id, task_id from agents where kind='claude' and name in (?1,'claude:'||?1,'codex:'||?1,'antigravity:'||?1,'cursor:'||?1,'gemini:'||?1) order by id desc limit 1", args!(sname))
            .and_then(|r| Some((r["id"].as_i64()?, r["task_id"].as_i64().unwrap_or(0))))
            .unwrap_or_else(|| (self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'idle',?,?)", args!(sname, now(), now())), 0));
        let had_lock = self.locks.lock().unwrap().values().any(|(h, _)| *h == aid);
        let (ok, text, images) = self.run_tool(name, args, aid, tid);
        let hand_back = args["action"].as_str() == Some("hand_back") || name == "mac_hand_back";
        if hand_back || (!had_lock && name != "mac_take_over") {
            self.locks.lock().unwrap().retain(|_, (h, _)| *h != aid);
        }
        if ok { Ok((text, images)) } else { Err(text) }
    }

    pub fn call_node(&self, node: &Value, tool: &str, args: &Value, agent: i64, secs: u64) -> Result<Value, String> {
        let (id, kind) = (s(&node["id"]), s(&node["kind"]));
        if id == PHONE_ID && !hive_phone::connected() {
            return Err("The iPhone is offline. Open Hive Phone first.".into());
        }
        let seen = || {
            self.db.get("select seen from nodes where id=?", args!(id)).and_then(|n| n["seen"].as_i64()).unwrap_or(0)
        };
        let here = || {
            let t = seen();
            (t >= now() - 90_000).then_some(t)
        };
        if here().is_none() {
            let wait = if seen() >= now() - 300_000 { 30_000 } else { 0 };
            if wait == 0 || self.wait_until(wait, here).is_none() {
                return Err(format!(
                    "The owner's {kind} ({}) is offline, so {tool} can't run right now.",
                    s(&node["name"])
                ));
            }
        }
        let call = self.db.run(
            "insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)",
            args!(id, tool, args.clone(), agent, now()),
        );
        self.bump();
        let done = self.wait_until(secs * 1000, || {
            self.db.get("select result from calls where id=? and status='done'", args!(call)).map(|r| s(&r["result"]))
        });
        self.db.run("update calls set args='{}' where id=?", args!(call));
        match done {
            Some(r) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
            None => {
                self.db.run("update calls set status='timeout' where id=?", args!(call));
                Err(if here().is_none() {
                    format!("The {kind} went offline during {tool}: check, then try again.")
                } else {
                    format!("The {kind} didn't answer {tool} within {secs}s.")
                })
            }
        }
    }

    pub(crate) fn run_orchestrator_tool(self: &Arc<Self>, name: &str, a: &Value) -> (bool, String, Vec<String>) {
        let id = crate::api::random(12);
        let rec = |st: &str, out: &str| {
            self.log(
                0,
                0,
                0,
                "tool-item",
                &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":a,"status":st,"output":short(out, 2000)})
                    .to_string(),
            )
        };
        rec("inProgress", "");
        let res = match name {
            "inspect" => {
                ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"])).map(|v| v.to_string())
            }
            "history" => Ok(serde_json::to_string(&self.history(
                &s(&a["query"]),
                &s(&a["project"]),
                a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX),
                10,
            ))
            .unwrap_or_default()),
            "memory" => ops::memory(self, a).map(|v| v.to_string()),
            "objects" => self.run_objects_tool(a),
            "manage_worker" => {
                let (act, tid) = (s(&a["action"]), a["task"].as_i64().unwrap_or(0));
                match act.trim() {
                    "check_in" => {
                        let msg = {
                            let t = s(&a["text"]);
                            if t.trim().is_empty() {
                                "Orchestrator check-in: call report_progress with your current phase, progress, and any blockers.".into()
                            } else {
                                t
                            }
                        };
                        self.message_task(tid, 0, &msg, "orchestrator")
                            .map(|_| format!("Check-in sent to task #{tid}."))
                    }
                    "message" => self
                        .message_task(tid, 0, &s(&a["text"]), "orchestrator")
                        .map(|_| format!("Sent message to task #{tid}.")),
                    "grant" => ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&a["nodes"])).map(|ns| {
                        let _ = self.message_task(
                            tid,
                            0,
                            "Orchestrator granted additional device nodes; updated tools are active.",
                            "hive",
                        );
                        format!("Task #{tid} nodes: {}", ns.join(", "))
                    }),
                    "start" => self.start_now(tid).map(|_| format!("Started queued task #{tid}.")),
                    "drop" => {
                        self.drop_task(tid);
                        Ok(format!("Dropped task #{tid}."))
                    }
                    other => {
                        Err(format!("Unknown manage_worker action '{other}' (use check_in|message|grant|start|drop)."))
                    }
                }
            }
            "rule" => match s(&a["action"]).trim() {
                "" | "add" => ops::add_rule_replacing(
                    self,
                    &s(&a["text"]),
                    &s(&a["quote"]),
                    &s(&a["scope"]),
                    a["replaces"].as_i64().unwrap_or(0),
                )
                .map(|r| {
                    ops::set_rule_meta(self, r, &s(&a["check_cmd"]), &a["when"]);
                    format!("Saved as R{r}.")
                }),
                "update" => ops::update_rule(
                    self,
                    Actor::orchestrator(),
                    a["id"].as_i64().unwrap_or(0),
                    a["text"].as_str(),
                    a["scope"].as_str(),
                )
                .map(|v| {
                    let rid = v["id"].as_i64().unwrap_or(0);
                    ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]);
                    format!("Updated R{rid}.")
                }),
                "delete" => ops::delete_rule(self, Actor::orchestrator(), a["id"].as_i64().unwrap_or(0))
                    .map(|_| "Deleted rule.".into()),
                other => Err(format!("Unknown rule action '{other}' (use add|update|delete).")),
            },
            "lock" => self.lock_files(&list(&a["files"]), 0).map(|v| s(&v)),
            "reinstall" => {
                ops::reinstall(self, Actor::orchestrator(), a["pull"].as_bool().unwrap_or(false)).map(|r| r.message)
            }
            "ui" => self.run_ui_tool(a, a["task"].as_i64().unwrap_or(0)),
            _ => Err(format!("Orchestrator agent cannot invoke tool '{name}'; delegate device execution to a worker.")),
        };
        match res {
            Ok(t) => {
                rec("completed", &t);
                (true, t, vec![])
            }
            Err(e) => {
                rec("failed", &e);
                (false, e, vec![])
            }
        }
    }

    pub(crate) fn run_tool(
        self: &Arc<Self>,
        name: &str,
        a: &Value,
        agent: i64,
        task: i64,
    ) -> (bool, String, Vec<String>) {
        let (id, arguments) = (crate::api::random(12), if name.contains("password") { json!({}) } else { a.clone() });
        let rec = |st: &str, out: &str| {
            self.log(
                agent,
                task,
                0,
                "tool-item",
                &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":arguments,"status":st,"output":out})
                    .to_string(),
            )
        };
        rec("inProgress", "");
        let ev_cmd = if matches!(name, "vm_shell" | "mac_shell" | "windows_shell") { s(&a["command"]) } else { name.into() };
        match self.tool_inner(name, a, agent, task).and_then(|v| {
            if v["error"].is_null() {
                Ok(v)
            } else {
                Err(s(&v["error"]))
            }
        }) {
            Ok(v) => {
                self.record_evidence(agent, false, &ev_cmd, None);
                let images: Vec<String> = v["images"]
                    .as_array()
                    .map(|i| i.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                for img in &images {
                    if let Some((hdr, enc)) = img.split_once(',') {
                        let ext = match hdr {
                            "data:image/png;base64" => "png",
                            "data:image/jpeg;base64" => "jpg",
                            "data:image/webp;base64" => "webp",
                            _ => continue,
                        };
                        if let Some(bytes) = b64::decode(enc) {
                            let p = self.save_file(&format!("{name}.{ext}"), &bytes, "agent");
                            if let Some(fid) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('-').next())
                            {
                                self.log(
                                    agent,
                                    task,
                                    0,
                                    "image",
                                    &json!({"url": format!("api/files/{fid}"), "tool": name}).to_string(),
                                );
                            }
                        }
                    }
                }
                let raw = if v.is_string() { s(&v) } else { s(&v["text"]) };
                let text = if raw.chars().count() <= 6_000 {
                    raw
                } else {
                    let path = self.save_file(&format!("{name}-output.txt"), raw.as_bytes(), "tool");
                    format!(
                        "{}\n\n[Output truncated: full {} chars saved at {}.]",
                        raw.chars().take(5_000).collect::<String>(),
                        raw.chars().count(),
                        path.display()
                    )
                };
                rec("completed", &text);
                (true, text, images)
            }
            Err(e) => {
                self.record_evidence(agent, false, &ev_cmd, Some(format!("{name}: {}", short(&e, 200))));
                rec("failed", &e);
                (false, e, vec![])
            }
        }
    }

    fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
        if task <= 0 {
            return Ok(());
        }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else {
            return Ok(());
        };
        if self.task_kinds(&trow).iter().any(|k| k == node) {
            Ok(())
        } else {
            Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator."))
        }
    }

    fn classify_one_way_door(name: &str, a: &Value) -> Option<(&'static str, String)> {
        if name == "type_password" && s(&a["kind"]).trim().eq_ignore_ascii_case("card") {
            let site = s(&a["site"]);
            return Some(("payment_card", format!("Enter saved payment card for {}. This shares payment information.", if site.is_empty() { "the current site" } else { &site })));
        }
        if name == "mac_apple" && matches!(s(&a["action"]).trim(), "delete_reminder" | "delete_event") {
            return Some(("delete_apple", format!("Delete an Apple {}. This removes it from your synced devices.", s(&a["action"]).trim_start_matches("delete_"))));
        }
        if matches!(name, "mac_shell" | "windows_shell" | "vm_shell") {
            let cmd = s(&a["command"]);
            let low = cmd.to_ascii_lowercase();
            let rm = low.find("rm -rf").or_else(|| low.find("rm -fr")).filter(|_| {
                [" /", " ~", "$home", "..", "\"/", "'/"].iter().any(|p| low.contains(p))
            });
            let force_push = low.contains("git push") && (low.contains(" --force") || low.contains(" -f ") || low.ends_with(" -f"));
            let outbound_send = (low.contains("osascript") && (low.contains("messages") || low.contains("mail")) && low.contains("send"))
                || low.contains("sendmail ");
            let mut effects = Vec::new();
            if let Some(start) = rm {
                let target = cmd[start + 6..].split([';', '&', '|', '\n', '>', '<']).next().unwrap_or("").trim();
                effects.push(format!("Delete files with {} ({}). This bypasses Trash.", &cmd[start..start + 6], short(target.trim_start_matches("-- "), 90)));
            }
            if force_push {
                effects.push("Force-push Git changes. This can overwrite remote history.".into());
            }
            if low.contains("drop table") {
                effects.push("Drop a database table. This deletes its records.".into());
            }
            if low.contains("drop database") {
                effects.push("Drop a database. This deletes all its tables and records.".into());
            }
            if outbound_send {
                effects.push("Send an outbound email or message. It may not be possible to recall it.".into());
            }
            if !effects.is_empty() {
                return Some(("destructive_shell", effects.join(" ")));
            }
        }
        if name == "ui" && s(&a["action"]).trim() == "install_addon" {
            return Some(("install_addon", format!("Install the Hive add-on '{}'. This adds external code to Hive.", s(&a["slug"]))));
        }
        if a["one_way_door"] == true {
            return Some(("one_way_door", format!("Run {name}. The agent flagged this action as irreversible.")));
        }
        None
    }

    fn one_way_hash(name: &str, a: &Value) -> String {
        let mut clean = a.clone();
        if let Some(m) = clean.as_object_mut() {
            m.remove("approval_id");
            m.remove("confirmed");
        }
        crate::api::hash(&format!("{name}:{clean}"))
    }

    fn check_loop_breaker(&self, agent: i64, sig: &str) -> Result<(), String> {
        if agent <= 0 {
            return Ok(());
        }
        let loops = self.call_loops.lock().unwrap();
        let Some(hist) = loops.get(&agent) else { return Ok(()) };
        let same_fail = hist.iter().rev().take_while(|(k, ok)| k == sig && !*ok).count();
        let same_any = hist.iter().rev().take_while(|(k, _)| k == sig).count();
        if same_fail >= 3 || same_any >= 5 {
            return Err("LOOP_CIRCUIT_BREAKER: Repeated identical tool call without progress. Change strategy or escalate via request_help.".into());
        }
        Ok(())
    }

    fn record_loop_call(&self, agent: i64, sig: String, ok: bool) {
        if agent <= 0 {
            return;
        }
        let mut loops = self.call_loops.lock().unwrap();
        let hist = loops.entry(agent).or_default();
        hist.push((sig, ok));
        if hist.len() > 8 {
            hist.drain(0..hist.len() - 8);
        }
    }

    pub(crate) fn tool_inner(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        let loop_sig = crate::api::hash(&format!("{name}:{a}"));
        self.check_loop_breaker(agent, &loop_sig)?;
        if let Some((action, summary)) = Self::classify_one_way_door(name, a) {
            let ph = Self::one_way_hash(name, a);
            if !ops::consume_approval(self, &s(&a["approval_id"]), task, &ph) {
                let detail = a["command"].as_str().map(str::to_owned).unwrap_or_else(|| a.to_string());
                let row = ops::create_approval(self, task, agent, name, action, &summary, &detail, &ph, &s(&a["target_app"]), &s(&a["target_url"]));
                let aid = s(&row["id"]);
                return Err(format!("Blocked one-way door [approval={aid}]: {summary}. Wait for the owner to approve in Hive, then retry with approval_id=\"{aid}\"."));
            }
        }
        let res = self.tool_dispatch(name, a, agent, task);
        self.record_loop_call(agent, loop_sig, res.is_ok());
        res
    }

    fn tool_dispatch(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        let actor = if agent == 0 && task == 0 { Actor::orchestrator() } else { Actor::worker(agent, task) };
        match name {
            "inspect" => {
                if !actor.is_control_plane() {
                    return Err(
                        "Only the orchestrator agent can call inspect; workers use history or request_help.".into()
                    );
                }
                return ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                    .map(|v| json!(v.to_string()));
            }
            "browser_devices" => {
                self.require_node(task, "browser")?;
                return Ok(json!(serde_json::to_string(&self.db.all("select id, coalesce(display_name,name) as name, seen from nodes where kind='browser' order by seen desc", &[])).unwrap()));
            }
            "handoff" => {
                if s(&a["action"]).trim() == "list" {
                    return Ok(json!(serde_json::to_string(&ops::list_sessions(self)).unwrap_or_default()));
                }
                return ops::handoff(
                    self,
                    actor,
                    a["task"].as_i64().ok_or("give the task id")?,
                    &s(&a["kind"]),
                    &s(&a["text"]),
                )
                .map(|m| json!(m))
            }
            "ui" => {
                let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(task);
                return self.run_ui_tool(a, target_tid).map(|m| json!(m));
            }
            "request_help" => {
                let node_or_target = if s(&a["kind"]).trim() == "rescue" {
                    format!("{}|{}", s(&a["target_app"]), s(&a["target_url"]))
                } else {
                    s(&a["node"])
                };
                return ops::request_help(self, actor, &s(&a["kind"]), &s(&a["text"]), &node_or_target).map(|m| json!(m));
            }
            "report_progress" => {
                return ops::report_progress(self, actor, &s(&a["phase"]), &s(&a["summary"]), &s(&a["blocker"]))
                    .map(|m| json!(m))
            }
            "history" => {
                return Ok(json!(serde_json::to_string(&self.history(
                    &s(&a["query"]),
                    &s(&a["project"]),
                    a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX),
                    10
                ))
                .unwrap()))
            }
            "memory" => return ops::memory(self, a).map(|v| json!(v.to_string())),
            "objects" => return self.run_objects_tool(a).map(|v| json!(v)),
            "type_password" => {
                let kind = match s(&a["kind"]).trim().to_ascii_lowercase().as_str() {
                    "" | "login" => "login",
                    "card" => "card",
                    o => return Err(format!("kind must be 'login' or 'card', got '{o}'")),
                };
                let (site, user, tool, field) = (s(&a["site"]), s(&a["username"]), s(&a["tool"]), s(&a["field"]));
                if kind == "card" && field.trim().is_empty() {
                    return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into());
                }
                if tool.is_empty() {
                    return (if kind == "card" {
                        crate::vm::type_card_field(&site, &field)
                    } else {
                        crate::vm::type_password(&site, &user)
                    })
                    .map(|m| json!(m));
                }
                let target = match tool.as_str() {
                    "browser_type" => "browser_type_password",
                    "mac_type" | "mac_input" => "mac_type_password",
                    "windows_type" | "windows_input" => "windows_type_password",
                    _ => {
                        return Err(
                            "tool must be browser_type, mac_type/mac_input, or windows_type/windows_input".into()
                        )
                    }
                };
                let mut args =
                    serde_json::from_str::<Value>(&s(&a["args"])).ok().filter(Value::is_object).unwrap_or(json!({}));
                for (k, v) in [("kind", kind), ("site", &site), ("username", &user), ("field", &field)] {
                    args[k] = json!(v);
                }
                let r = self.tool_inner(target, &args, agent, task)?;
                return Ok(if r["error"].is_null() {
                    json!(format!(
                        "Typed saved {kind} for {} with {tool}.",
                        if site.is_empty() { "default" } else { &site }
                    ))
                } else {
                    r
                });
            }
            "lock" => return self.lock_files(&list(&a["files"]), agent),
            "reinstall" => {
                self.require_node(task, "hive")?;
                return ops::reinstall(self, actor, a["pull"].as_bool().unwrap_or(false)).map(|r| json!(r.message));
            }
            "rule" => {
                let rid = ops::add_rule(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]))?;
                ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]);
                return Ok(json!(format!("Saved as R{rid}.")));
            }
            "page_code" => {
                self.require_node(task, "browser")?;
                return ops::set_page_code(self, a["rule"].as_i64().unwrap_or(0), &s(&a["css"]), &s(&a["js"]))
                    .map(|m| json!(m));
            }
            _ => {}
        }
        if actor.role == Role::Orchestrator {
            return Err(format!(
                "Orchestrator agent cannot invoke execution tool '{name}'; dispatch a worker instead."
            ));
        }
        let selected = a["browser"].as_str().filter(|id| !id.is_empty());
        let internal_kind = match name {
            "browser_type_password" => Some("browser"),
            "mac_type_password" | "mac_hand_back" => Some("mac"),
            "windows_type_password" => Some("windows"),
            _ => None,
        };
        let (node, decl) = if name.starts_with("browser_") {
            let devices = self
                .db
                .all("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc", &[]);
            let online: Vec<Value> =
                devices.iter().filter(|n| n["seen"].as_i64().unwrap_or(0) > now() - 90_000).cloned().collect();
            if selected.is_none() && online.len() > 1 {
                return Err("Choose a browser device ID with browser_devices and pass browser on every call.".into());
            }
            let pool = if selected.is_some() || online.is_empty() { devices } else { online };
            pool.into_iter().filter(|n| selected.is_none_or(|id| n["id"] == id)).find_map(|n| {
                list_values(&n["tools"])
                    .into_iter()
                    .find(|t| t["name"] == name)
                    .or_else(|| internal_kind.map(|_| json!({})))
                    .map(|t| (n, t))
            })
        } else if let Some(kind) = internal_kind {
            self.db
                .get(
                    "select id, kind, name, seen, tools from nodes where kind=? order by seen desc limit 1",
                    args!(kind),
                )
                .map(|n| {
                    let d = list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).unwrap_or(json!({}));
                    (n, d)
                })
        } else {
            self.db
                .all(
                    "select id, kind, coalesce(display_name,name) as name, seen, tools from nodes order by seen desc",
                    &[],
                )
                .into_iter()
                .find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).map(|t| (n.clone(), t)))
        }
        .ok_or(format!("Hive has no tool called {name}"))?;
        self.require_node(task, &s(&node["kind"]))?;
        if node["name"] == "Safari on iPhone" {
            self.take_lock(&format!("{PHONE_ID} touch"), agent)?;
        }
        let mac_input = node["kind"] == "mac"
            && matches!(
                name,
                "mac_screenshot"
                    | "mac_take_over"
                    | "mac_input"
                    | "mac_click"
                    | "mac_drag"
                    | "mac_scroll"
                    | "mac_key"
                    | "mac_type"
                    | "mac_type_password"
                    | "mac_authenticate"
            );
        if let Some(lock) = if mac_input { Some("input") } else { decl["lock"].as_str() } {
            self.take_lock(&format!("{} {lock}", s(&node["id"])), agent)?;
        }
        let mut args = if matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password") {
            let mut safe = json!({ "kind": s(&a["kind"]), "site": s(&a["site"]), "username": s(&a["username"]), "field": s(&a["field"]) });
            if name == "browser_type_password" {
                safe["tab"] = a["tab"].clone();
                safe["i"] = a["i"].clone();
            }
            safe
        } else {
            a.clone()
        };
        if let Some(p) = a["vm_path"].as_str() {
            args["data"] = json!(b64::encode(&std::fs::read(p).map_err(|e| format!("couldn't read {p}: {e}"))?));
        }
        let secs = a["timeout"].as_u64().map(|t| t.clamp(1, 1800) + 15).or(decl["timeout"].as_u64()).unwrap_or(120);
        let mut r = self.call_node(&node, name, &args, agent, secs)?;
        if name == "browser_open" && r["error"].is_null() {
            let pbs = crate::memory::playbooks_for_host(&self.db, &s(&a["url"]));
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                for p in &pbs {
                    if let Some(pid) = p["id"].as_i64() {
                        self.db.run("update memory set uses=uses+1 where id=? and tier='playbook'", args!(pid));
                    }
                }
                r["text"] = json!(format!(
                    "{}\n\n{hint}",
                    r["text"].as_str().map(String::from).unwrap_or_else(|| r.to_string())
                ));
            }
        }
        if name == "mac_apple" && r["error"].is_null() {
            let act = s(&a["action"]);
            if matches!(act.as_str(), "delete_reminder" | "delete_event") && !s(&a["external_id"]).is_empty() {
                self.db.run(
                    "update tasks set external_ref='' where external_ref like ?",
                    args!(format!("%:{}", s(&a["external_id"]))),
                );
            } else if task > 0 {
                if let Some(ext) = r["external_id"].as_str().filter(|v| !v.is_empty()) {
                    self.db.run(
                        "update tasks set external_ref=? where id=?",
                        args!(format!("{}:{ext}", r["apple_kind"].as_str().unwrap_or("reminder")), task),
                    );
                }
            }
        }
        if name == "mac_hand_back" || (name == "mac_input" && a["action"] == "hand_back") {
            let lock = format!("{} input", s(&node["id"]));
            self.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent));
            self.bump();
        }
        if let (Some(data), Some(fname)) = (r["data"].as_str(), r["name"].as_str()) {
            let path =
                self.save_file(fname, &b64::decode(data).ok_or("the device sent a broken file")?, &s(&node["kind"]));
            r = json!({ "text": format!("{}Saved at {}", r["text"].as_str().map(|t| format!("{t}\n")).unwrap_or_default(), path.display()) });
        }
        Ok(r)
    }

    fn run_objects_tool(&self, a: &Value) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "" | "list" | "search" => Ok(serde_json::to_string(&ops::list_objects(
                self,
                &s(&a["kind"]),
                &s(&a["scope"]),
                &s(&a["status"]),
                &s(&a["query"]),
                a["limit"].as_i64().unwrap_or(50),
            ))
            .unwrap_or_default()),
            "put" => ops::put_object(self, a).map(|v| v.to_string()),
            "update" => ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a).map(|v| v.to_string()),
            "delete" => ops::delete_object(self, a["id"].as_i64().ok_or("give object id")?)
                .map(|()| "Deleted object.".into()),
            "feedback" => ops::report_feedback(
                self,
                &s(&a["category"]),
                &s(&a["title"]),
                &s(&a["detail"]),
                &s(&a["component"]),
            )
            .map(|v| format!("Logged privacy-scrubbed Hive feedback #{}.", v["id"])),
            other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
        }
    }

    /// The owner worked a control in a task's live view: save the state they changed, then steer the task's agent with the exact action.
    pub fn view_action(self: &Arc<Self>, task_id: i64, action: &Value) -> Result<Value, String> {
        let state = ops::task_state(self, task_id, &action["state"])?;
        self.message_task(task_id, 0, &ops::action_text("this task's live view", action, &state), "owner")?;
        Ok(json!({"ok": true, "state": state}))
    }

    /// A new request from the owner for the orchestrator to plan.
    pub fn owner_request(&self, node: &str, text: &str, context: &Value) -> i64 {
        let rid = self.db.run("insert into requests(at,node,agent,text,context) values(?,?,'',?,?)", args!(now(), node, text, context.clone()));
        self.log(0, 0, rid, &format!("owner via {node}"), text);
        self.bump();
        rid
    }

    /// "Tweak with Agent": open a session whose live view is the interface itself, so the owner can point at any part and say what to change.
    pub fn tweak_app(self: &Arc<Self>, slug: &str) -> Result<Value, String> {
        let app = ops::list_apps(self).into_iter().find(|a| a["slug"] == slug).ok_or("No such app.")?;
        let title = s(&app["title"]);
        let task = self.start_direct_session(&json!({
            "title": format!("Tweak {title}"),
            "prompt": format!("Customize my installed interface \"{title}\" (`{slug}`). It is this task's live view: I'll point at parts of it and say what to change. Read its HTML with ui(action=\"export_addon\", slug=\"{slug}\"), save each change with ui(action=\"publish_app\", slug=\"{slug}\"), then show it again with ui(action=\"use_interface\", slug=\"{slug}\")."),
        }))?;
        ops::use_interface(self, task["id"].as_i64().unwrap_or(0), slug, &Value::Null)?;
        Ok(task)
    }

    fn run_ui_tool(&self, a: &Value, task_id: i64) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "task_view" => ops::set_task_view(self, task_id, &s(&a["html"]), &a["state"]),
            "use_interface" => ops::use_interface(self, task_id, &s(&a["slug"]), &a["state"]),
            "publish_app" => ops::save_app(self, a)
                .map(|v| format!("Published app '{}' at /app/{}. Share via Hive → Apps.", s(&v["title"]), s(&v["slug"]))),
            "list_apps" => Ok(serde_json::to_string(&ops::list_apps(self)).unwrap_or_default()),
            "export_addon" => ops::export_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "search_addons" => Ok(ops::search_addons(&s(&a["query"])).to_string()),
            "install_addon" => ops::install_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            other => Err(format!("Unknown ui action '{other}' (use task_view|use_interface|publish_app|list_apps|export_addon|search_addons|install_addon).")),
        }
    }

    pub fn save_file(&self, name: &str, data: &[u8], node: &str) -> PathBuf {
        let clean: String =
            name.chars().map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' }).collect();
        let id =
            self.db.run("insert into files(name,size,node,at) values(?,?,?,?)", args!(clean, data.len(), node, now()));
        let dir = self.state.join("files");
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join(format!("{id}-{clean}"));
        std::fs::write(&path, data).ok();
        self.bump();
        path
    }
}

pub mod runner {
    use super::*;

    #[derive(Debug, PartialEq)]
    pub enum Ev {
        Session(String),
        Usage(String, Value),
        Text(String),
        Command { text: String, failed: bool },
        Log(&'static str, String),
        Error(String),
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
    ) -> Result<(Option<PathBuf>, Vec<(String, String)>), String> {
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
        let mut next: Vec<(String, String)> = env.iter().filter(|(k, _)| k != "HOME").cloned().collect();
        next.push(("HOME".into(), tmp.to_string_lossy().into()));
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
                "item.completed" => {
                    let it = &m["item"];
                    match it["type"].as_str().unwrap_or("") {
                        "agent_message" | "agentMessage" => {
                            let t = text_of(&it["text"]);
                            if !t.is_empty() {
                                out.push(Ev::Text(t));
                            }
                        }
                        "reasoning" => {
                            let mut t = text_of(&it["text"]);
                            if t.trim().is_empty() {
                                t = text_of(&it["summary"]);
                            }
                            if !t.trim().is_empty() {
                                out.push(Ev::Log("thinking", t));
                            }
                        }
                        "command_execution" | "commandExecution" => {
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
                        "file_change" | "fileChange" => out.push(Ev::Log("files", short(&it.to_string(), 400))),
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
                            _ => {}
                        }
                    }
                }
                "user" if m["parent_tool_use_id"].is_null() => {
                    for b in m["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] == "tool_result" {
                            if let Some(cmd) = self.bash.remove(&text_of(&b["tool_use_id"])) {
                                out.push(Ev::Command {
                                    text: format!("$ {cmd}\n{}", short(&text_of(&b["content"]), 3000)),
                                    failed: b["is_error"] == true,
                                });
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
                                let thought = ["thinking", "thought"]
                                    .into_iter()
                                    .map(|k| text_of(&su[k]))
                                    .find(|v| !v.trim().is_empty())
                                    .unwrap_or_default();
                                if !thought.is_empty() {
                                    out.push(Ev::Log("thinking", thought));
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
                        } else if r["structured_output"].is_object() {
                            out.push(Ev::Text(r["structured_output"].to_string()));
                        } else if !text_of(&r["response"]).trim().is_empty() {
                            out.push(Ev::Text(text_of(&r["response"])));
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

    pub fn plan(
        eng: &Engine,
        cwd: &Path,
        state: &Path,
        prompt: &str,
        schema: &Value,
        input: &str,
        mcp_url: Option<&str>,
        selection: (&str, &str),
    ) -> Result<(Value, Option<Value>), String> {
        plan_with_timeout(eng, cwd, state, prompt, schema, input, mcp_url, selection, 900)
    }

    pub fn plan_with_timeout(
        eng: &Engine,
        cwd: &Path,
        state: &Path,
        prompt: &str,
        schema: &Value,
        input: &str,
        mcp_url: Option<&str>,
        selection: (&str, &str),
        timeout_secs: u64,
    ) -> Result<(Value, Option<Value>), String> {
        let sf = state.join(format!("plan-schema-{}.json", now()));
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
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                    "--no-session-persistence",
                    "--settings",
                    NO_HOOKS,
                ]);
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
                    "--dangerously-bypass-approvals-and-sandbox",
                    "-C",
                    &cwd.to_string_lossy(),
                    "-m",
                    selection.0,
                    "-c",
                    &format!("model_reasoning_effort=\"{}\"", selection.1),
                    "--output-schema",
                    &sf.to_string_lossy(),
                ]);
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
                c.args([
                    "--output-format",
                    "json",
                    "--json-schema",
                    &sf.to_string_lossy(),
                    "--dangerously-skip-permissions",
                    "--disable-slash-commands",
                    "--model",
                    selection.0,
                    "--effort",
                    selection.1,
                    "--print",
                    &short(&format!("{prompt}\n\n{input}"), 110_000),
                ]);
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
}

pub mod planner {
    use super::*;

    pub const PLANNER: &str = include_str!("../prompts/orchestrator.md");
    pub const WORKER: &str = include_str!("../prompts/worker.md");
    pub const PROMPTS: [(&str, &str); 2] = [("orchestrator", PLANNER), ("worker", WORKER)];

    impl Hive {
        pub fn plan(self: &Arc<Self>, id: i64) {
            struct Guard<'a>(&'a Hive);
            impl Drop for Guard<'_> {
                fn drop(&mut self) {
                    self.0.planning.store(false, Ordering::SeqCst);
                    self.0.bump();
                    if self.0.pending_restart.swap(false, Ordering::SeqCst) {
                        crate::vm::restart_server();
                    }
                }
            }
            let _guard = Guard(self);
            let Some(req) = self.db.get("select * from requests where id=?", args!(id)) else {
                return;
            };
            let is_monitor = s(&req["node"]).starts_with("monitor:#");
            self.log(0, 0, id, "orchestrator input", &self.planner_input(&req));
            match self.plan_inner(&req) {
                Ok(reply) => {
                    self.db.run("update requests set status='planned', reply=? where id=?", args!(reply, id));
                    self.settle_burst(id, true);
                    if !reply.trim().is_empty() {
                        self.log(0, 0, id, "hive", &reply);
                    }
                }
                Err(e) => {
                    self.db.run(
                        "update requests set status='failed', reply=? where id=?",
                        args!(format!("Hive couldn't plan this: {e}"), id),
                    );
                    self.settle_burst(id, false);
                    self.log(
                        0,
                        0,
                        id,
                        if is_monitor { "monitor" } else { "hive" },
                        &format!("Couldn't plan this request: {e}"),
                    );
                }
            }
        }

        pub fn history(&self, query: &str, project: &str, before: i64, limit: i64) -> Vec<Value> {
            self.db.all(
                "select r.id,r.at,r.node,r.text,(select json_group_array(json_object('id',t.id,'title',t.title,'project',t.project,'status',t.status,'outcome',t.outcome)) from tasks t where t.request_id=r.id) as tasks \
                from requests r where r.id<? and (instr(lower(r.text),lower(?))>0 or exists (select 1 from log l where l.request_id=r.id and l.who='owner' and instr(lower(l.text),lower(?))>0) or exists (select 1 from tasks t join log l on l.task_id=t.id where t.request_id=r.id and l.who='owner' and instr(lower(l.text),lower(?))>0)) \
                and (?='' or exists (select 1 from tasks t where t.request_id=r.id and t.project=?)) order by r.id desc limit ?",
                args!(before, query, query, query, project, project, limit.clamp(1, 20)),
            ).into_iter().map(|mut r| {
                r["tasks"] = serde_json::from_str(&s(&r["tasks"])).unwrap_or(json!([]));
                r["followups"] = json!(self.db.all("select id,task_id,at,text from log where request_id=? and who='owner' union select l.id,l.task_id,l.at,l.text from tasks t join log l on l.task_id=t.id where t.request_id=? and l.who='owner' order by id desc limit 20", args!(r["id"].clone(), r["id"].clone())));
                r
            }).collect()
        }

        pub(crate) fn planner_input(&self, req: &Value) -> String {
            let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
            let rn = s(&req["node"]);
            let rns = if rn.is_empty() { vec![] } else { vec![rn.clone()] };
            let total = self
                .db
                .get("select count(*) as n from rules where active=1 and (code is null or code='')", &[])
                .and_then(|r| r["n"].as_i64())
                .unwrap_or(0) as usize;
            let site_ctx = if !s(&ctx["site"]).is_empty() {
                crate::db::memory::normalize_host(&s(&ctx["site"]))
            } else {
                crate::db::memory::normalize_host(&s(&ctx["url"]))
            };
            let matching =
                ops::rules_for(self, &rns, &site_ctx, &s(&ctx["app"]), &s(&ctx["folder"]), &s(&ctx["project"]));
            let fmt = ops::format_rules_organized(&matching);
            let hidden = total.saturating_sub(
                matching.iter().filter(|r| r["code"].is_null() || s(&r["code"]).trim().is_empty()).count(),
            );
            let mut t = String::from("The owner's rules:\n");
            if !fmt.is_empty() {
                t += &fmt;
                t.push('\n');
            }
            if hidden > 0 {
                t += &format!("(+{hidden} scoped rules loaded per worker; call inspect(kind=\"rules\") if needed)\n");
            }
            t += if self.repo.is_some() { "\nNodes: vm, hive" } else { "\nNodes: vm" };
            for n in
                self.db.all("select id,kind,coalesce(display_name,name) as name,seen from nodes order by kind", &[])
            {
                t += &format!(
                    ", {} ({}, {})",
                    s(&n["kind"]),
                    s(&n["name"]),
                    if node_online(&n) { "online" } else { "offline" }
                );
            }
            let projects = ops::list_projects(self);
            if !projects.is_empty() {
                t += "\n\nProjects:\n";
                for p in projects.iter().take(12) {
                    let sum = s(&p["summary"]);
                    t += &if sum.is_empty() {
                        format!("- {}\n", s(&p["slug"]))
                    } else {
                        format!("- {}: {}\n", s(&p["slug"]), short(&sum, 220))
                    };
                }
            }
            let ledger = self.db.all("select key, value from memory where tier='profile' and key like 'ledger:%' order by updated desc limit 6", &[]);
            if !ledger.is_empty() {
                t += "\nActive ledger (`ledger:*`):\n";
                for l in ledger {
                    t += &format!("- {}: {}\n", s(&l["key"]), short(&s(&l["value"]), 300));
                }
            }
            let t_now = now();
            let open = self.db.all("select t.id,t.title,t.status,t.nodes,t.project,t.agent_id,t.depends_on,t.need,t.progress,t.provider,t.at,t.updated,a.task_id as on_task from tasks t left join agents a on a.id=t.agent_id where t.status in ('open','queued','working','needs','idle') order by t.id", &[]);
            let cnt = |st: &str| open.iter().filter(|r| s(&r["status"]) == st).count();
            t += &format!(
                "\n\nOpen tasks ({} working, {} needs, {} queued):\n",
                cnt("working"),
                cnt("needs"),
                cnt("queued")
            );
            for task in &open {
                let tid = task["id"].as_i64().unwrap_or(0);
                let last = self.db.get("select at, who, substr(text,1,160) as text from log where task_id=? and who in ('progress','agent','command','tool-item','needs you') order by id desc limit 1", args!(tid));
                let last_at =
                    last.as_ref().and_then(|r| r["at"].as_i64()).or_else(|| task["updated"].as_i64()).unwrap_or(t_now);
                let age_m = (t_now - task["at"].as_i64().unwrap_or(t_now)).max(0) / 60_000;
                let idle_m = (t_now - last_at).max(0) / 60_000;
                let who = match (task["agent_id"].as_i64(), task["on_task"].as_i64()) {
                    (Some(a), Some(on)) if on != tid => format!(", worker {a}, on #{on}"),
                    (Some(a), _) => format!(", worker {a}"),
                    _ => String::new(),
                };
                let dep = task["depends_on"]
                    .as_i64()
                    .filter(|&d| d > 0)
                    .map(|d| format!(", depends_on #{d}"))
                    .unwrap_or_default();
                let prog = {
                    let p = s(&task["progress"]);
                    let p = ops::summary_text(&p);
                    if p.is_empty() {
                        String::new()
                    } else {
                        format!(", progress: {}", short(&p, 140))
                    }
                };
                let ev = last
                    .map(|l| format!(", last [{}]: {}", s(&l["who"]), short(ops::summary_text(&s(&l["text"])), 120)))
                    .unwrap_or_default();
                let need = if s(&task["status"]) == "needs" && !s(&task["need"]).is_empty() {
                    format!(", needs: {}", short(&s(&task["need"]), 140))
                } else {
                    String::new()
                };
                t += &format!(
                    "#{tid} [{} | {age_m}m, idle {idle_m}m] {} (nodes {}, project {}{who}{dep}{prog}{ev}{need})\n",
                    s(&task["status"]),
                    s(&task["title"]),
                    s(&task["nodes"]),
                    s(&task["project"])
                );
            }
            let locks = self.locks();
            if let Some(arr) = locks.as_array().filter(|a| !a.is_empty()) {
                t += &format!(
                    "Active locks: {}\n",
                    arr.iter()
                        .map(|l| format!("{} (agent {})", s(&l["lock"]), l["agent"]))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            let (ss_count, ss_text) = active_session_state(self, &rns, &site_ctx, &s(&ctx["app"]), &s(&ctx["folder"]), &s(&ctx["project"]));
            if ss_count > 0 {
                t += &format!("\nAnchored session constraints (`session_state`):\n{ss_text}");
            }
            let p_mem = crate::memory::search(&self.db, &format!("{} {} {}", s(&req["text"]), s(&ctx["project"]), s(&ctx["folder"])), "", 3);
            if !p_mem.is_empty() {
                t += "\nRelevant memory:\n";
                for m in &p_mem {
                    t += &format_memory_hit(m);
                }
            }
            let recent = self.db.all(
                "select id,node,text,reply from requests where id<? and node not like 'monitor:#%' and coalesce(agent,'')='' order by id desc limit 6",
                args!(req["id"].as_i64().unwrap_or(i64::MAX)),
            );
            if !recent.is_empty() {
                t += "\nRecent conversation (oldest to newest; use inspect/history for older):\n";
                for r in recent.iter().rev() {
                    t += &format!("- #{} [{}] Owner: {}\n", r["id"], s(&r["node"]), short(&s(&r["text"]), 1200));
                    let rep = s(&r["reply"]);
                    if !rep.trim().is_empty() {
                        t += &format!("  Orchestrator: {}\n", short(&rep, 1200));
                    }
                }
            }
            t += &format!("\nRequest #{} from {} ({}):\n{}\n", req["id"], rn, s(&req["agent"]), s(&req["text"]));
            let raw = s(&req["context"]);
            if !raw.is_empty() && raw != "null" && raw != "{}" {
                t += &format!("Context: {raw}\n");
            }
            let also = self.db.all(
                "select id,text from requests where status='planning' and id<>? and coalesce(agent,'')='' order by id",
                args!(req["id"].as_i64().unwrap_or(0)),
            );
            if !also.is_empty() {
                t += "\nThe owner also sent these to the same chat while you were busy. None is answered yet: answer every one in this same reply, and check the recent replies first so you don't redo work already started.\n";
                for r in &also {
                    t += &format!("- #{}: {}\n", r["id"], short(&s(&r["text"]), 1200));
                }
            }
            t
        }

        fn prompt_key(name: &str) -> &str {
            if name == "agent" {
                "worker"
            } else {
                name
            }
        }

        pub fn prompt(&self, name: &str) -> Option<String> {
            let key = Self::prompt_key(name);
            let own = PROMPTS.iter().find(|p| p.0 == key)?.1;
            let custom =
                std::fs::read_to_string(self.state.join(format!("{key}.md"))).ok().filter(|t| !t.trim().is_empty());
            Some(custom.unwrap_or_else(|| own.into()))
        }

        pub fn set_prompt(&self, name: &str, text: &str) -> Result<(), String> {
            let key = Self::prompt_key(name);
            let own = PROMPTS.iter().find(|p| p.0 == key).ok_or("There are no such instructions.")?.1;
            let path = self.state.join(format!("{key}.md"));
            if text.trim().is_empty() || text.trim() == own.trim() {
                std::fs::remove_file(&path).ok();
                return Ok(());
            }
            std::fs::write(&path, text).map_err(|e| format!("Couldn't save them: {e}"))
        }

        fn plan_inner(self: &Arc<Self>, req: &Value) -> Result<String, String> {
            let id = req["id"].as_i64().unwrap_or(0);
            let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
            let eng = self.resolve_engine(&s(&ctx["provider"]))?;
            let selection = chat_selection_with_models(&eng, &ctx, &self.raw_provider_models(Self::engine_id(&eng)))?;
            let (cwd, tok) = (self.repo.as_deref().unwrap_or(&self.state), crate::api::random(24));
            let mcp_url = (!self.local.is_empty()).then(|| {
                self.mcp.lock().unwrap().insert(tok.clone(), 0);
                format!("{}/mcp/{tok}", self.local)
            });
            let (prompt, schema, input) =
                (self.prompt("orchestrator").unwrap_or_default(), plan_schema(&self.kinds()), self.planner_input(req));
            let res = runner::plan(
                &eng,
                cwd,
                &self.state,
                &prompt,
                &schema,
                &input,
                mcp_url.as_deref(),
                (&selection.0, &selection.1),
            );
            self.mcp.lock().unwrap().remove(&tok);
            self.release_all(0);
            let (plan, usage) = res?;
            if let Some(u) = usage {
                self.db.save_usage(&format!("plan-{id}"), 0, &u);
            }
            Ok(self.apply_plan(id, req, &plan))
        }

        pub fn apply_plan(self: &Arc<Self>, id: i64, req: &Value, plan: &Value) -> String {
            if !s(&req["agent"]).is_empty() {
                self.bump();
                return s(&plan["reply"]);
            }
            for p in plan["projects"].as_array().into_iter().flatten() {
                if let Err(e) = ops::upsert_project(
                    self,
                    Actor::orchestrator(),
                    &s(&p["slug"]),
                    &s(&p["title"]),
                    &s(&p["summary"]),
                    None,
                ) {
                    self.log(0, 0, id, "hive", &format!("Couldn't update project: {e}"));
                }
            }
            for r in plan["rules"].as_array().into_iter().flatten() {
                if let Err(e) = ops::add_rule(self, &s(&r["text"]), &s(&r["quote"]), &s(&r["scope"])) {
                    self.log(0, 0, id, "hive", &format!("Couldn't save rule: {e}"));
                }
            }
            let messaged: HashSet<i64> =
                plan["messages"].as_array().into_iter().flatten().filter_map(|m| m["task"].as_i64()).collect();
            let mut granted = Vec::new();
            for g in plan["grant"].as_array().into_iter().flatten() {
                let tid = g["task"].as_i64().unwrap_or(0);
                if ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&g["nodes"])).is_ok() && tid > 0 {
                    granted.push(tid);
                }
            }
            for t in plan["tasks"].as_array().into_iter().flatten() {
                self.add_task(id, t);
            }
            for t in plan["start"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                self.start_now(t).ok();
            }
            for t in plan["drop"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                self.drop_task(t);
            }
            for m in plan["messages"].as_array().into_iter().flatten() {
                let tid = m["task"].as_i64().unwrap_or(0);
                if let Err(e) = self.message_task(tid, id, &s(&m["text"]), "orchestrator") {
                    self.log(0, tid, id, "hive", &format!("Couldn't pass the message to task #{tid}: {e}"));
                }
            }
            for tid in granted {
                if !messaged.contains(&tid)
                    && self
                        .db
                        .get("select agent_id from tasks where id=? and agent_id is not null", args!(tid))
                        .is_some()
                {
                    self.message_task(
                        tid,
                        id,
                        "Additional device nodes were granted to your task; your updated tools are now active.",
                        "hive",
                    )
                    .ok();
                }
            }
            self.bump();
            s(&plan["reply"])
        }
    }

    pub(crate) fn plan_schema(kinds: &[String]) -> Value {
        let (st, int) = (json!({"type":"string"}), json!({"type":"integer"}));
        let obj = |req: &[&str], props: Value| json!({"type":"object","additionalProperties":false,"required":req,"properties":props});
        let arr = |item: Value| json!({"type":"array","items":item});
        let ns = arr(json!({"type":"string","enum":kinds}));
        obj(
            &["reply", "tasks", "messages", "grant", "rules", "projects", "start", "drop"],
            json!({
                "reply": st,
                "tasks": arr(obj(&["title","quote","nodes","level","project","provider","model","effort","depends_on","continue_worker","every"],
                    json!({"title":st,"quote":st,"project":st,"provider":st,"model":st,"effort":st,"nodes":ns,"level":{"type":"string","enum":["easy","normal","hard","hardest"]},"depends_on":int,"continue_worker":int,"every":int}))),
                "messages": arr(obj(&["task","text"], json!({"task":int,"text":st}))),
                "grant": arr(obj(&["task","nodes"], json!({"task":int,"nodes":ns}))),
                "rules": arr(obj(&["text","quote","scope"], json!({"text":st,"quote":st,"scope":st}))),
                "projects": arr(obj(&["slug","title","summary"], json!({"slug":st,"title":st,"summary":st}))),
                "start": arr(int.clone()),
                "drop": arr(int),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(repo: Option<PathBuf>) -> Arc<Hive> {
        Hive::new(
            Db::open(":memory:"),
            std::env::temp_dir(),
            repo,
            Engine::Codex { cmd: String::new(), env: vec![] },
            String::new(),
            String::new(),
        )
    }

    #[test]
    fn chat_model_and_effort_selection_validates_provider_and_defaults() {
        let agy = Engine::Antigravity { cmd: String::new(), env: vec![] };
        let parsed_agy = parse_agy_models(
            "gemini-4-neon-medium\tGemini 4 Neon (Medium)\ngemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\ngemini-pro-orchestrator-neon\tOrchestrator (Neon)\nclaude-opus-5-5-high\tClaude Opus 5.5 (High)\n",
        );
        assert_eq!(
            display_models("antigravity", &parsed_agy),
            vec!["gemini-4-neon", "gemini-4-hydrogen", "gemini-pro-orchestrator-neon", "claude-opus-5-5"]
        );
        assert_eq!(
            chat_selection_with_models(&agy, &json!({"model":"gemini-pro-orchestrator-neon","effort":"high"}), &parsed_agy).unwrap(),
            ("gemini-pro-orchestrator-neon".into(), "high".into())
        );
        assert_eq!(
            chat_selection_with_models(&agy, &json!({"model":"claude-opus-5-5","effort":"xhigh"}), &parsed_agy).unwrap(),
            ("claude-opus-5-5-high".into(), "xhigh".into())
        );

        let hive = mk(None);
        std::fs::create_dir_all(hive.state.join("codex")).unwrap();
        std::fs::write(
            hive.state.join("codex/models_cache.json"),
            r#"{"models":[{"slug":"gpt-6.2-sol","visibility":"list"},{"slug":"gpt-reserve","visibility":"hide"}]}"#,
        )
        .unwrap();
        let codex_models = hive.provider_models("codex");
        assert_eq!(codex_models[0], "gpt-6.2-sol");
        assert!(!codex_models.iter().any(|m| m == "gpt-reserve"));
        assert!(codex_models.iter().any(|m| m == "gpt-6.1-sol"));
    }

    #[test]
    fn orchestrator_messages_keep_their_author_in_logs_inbox_and_resumed_context() {
        let hive = mk(None);
        hive.db.run("insert into requests(id,text) values(1,'Please inspect')", &[]);
        hive.db.run("insert into agents(id,kind,task_id) values(1,'claude',1)", &[]);
        hive.db.run("insert into tasks(id,request_id,agent_id,title) values(1,1,1,'Inspect')", &[]);
        hive.apply_plan(1, &json!({}), &json!({"messages":[{"task":1,"text":"Pause while connectivity is repaired"}]}));
        let row = hive.db.get("select who,text from log where task_id=1", &[]).unwrap();
        assert_eq!(row["who"], "orchestrator");
        let inbox = hive.db.get("select text from messages where to_task=1", &[]).unwrap();
        assert!(s(&inbox["text"]).starts_with("From orchestrator"));
        let task = hive.db.get("select * from tasks where id=1", &[]).unwrap();
        assert!(hive.instructions(&task).contains("Orchestrator follow-up: Pause"));
        assert!(!hive.instructions(&task).contains("Owner follow-up: Pause"));
        hive.message_task(1, 0, "My direct reply", "owner").unwrap();
        assert!(hive.instructions(&task).contains("Owner follow-up: My direct reply"));
    }

    #[test]
    fn messaging_pending_or_unassigned_task_saves_followup_and_reopens_needs() {
        let hive = mk(None);
        hive.db.run("insert into requests(id,text) values(1,'Restore Safari extension')", &[]);
        hive.db.run("insert into tasks(id,request_id,title,status) values(1,1,'Prereq','working')", &[]);
        hive.db.run(
            "insert into tasks(id,request_id,title,status,depends_on) values(2,1,'Pending task','open',1)",
            &[],
        );
        hive.message_task(2, 0, "continue", "owner").unwrap();
        let row = hive.db.get("select who,text from log where task_id=2", &[]).unwrap();
        assert_eq!(row["who"], "owner");
        assert_eq!(row["text"], "continue");
        let t2 = hive.db.get("select * from tasks where id=2", &[]).unwrap();
        assert_eq!(t2["status"], "open");
        assert!(hive.instructions(&t2).contains("Owner follow-up: continue"));

        // If prerequisite was dropped and the unassigned task moved to needs, messaging clears depends_on and reopens it.
        hive.db.run("update tasks set status='dropped' where id=1", &[]);
        hive.db.run(
            "update tasks set status='needs', why='Prerequisite task #1 was dropped.', need='Drop or proceed.' where id=2",
            &[],
        );
        hive.message_task(2, 0, "go ahead anyway", "owner").unwrap();
        let t2 = hive.db.get("select status,depends_on,why,need from tasks where id=2", &[]).unwrap();
        assert_eq!(t2["status"], "open");
        assert_eq!(t2["depends_on"], 0);
        assert!(t2["why"].is_null());
        assert!(t2["need"].is_null());
    }

    #[test]
    fn history_matches_request_and_owner_followups_with_indexed_lookups() {
        let hive = mk(None);
        for (id, text, project) in [
            (1, "needle in request", "alpha"),
            (2, "direct followup", "alpha"),
            (3, "task followup", "alpha"),
            (4, "worker only", "alpha"),
            (5, "needle elsewhere", "beta"),
        ] {
            hive.db.run("insert into requests(id,text) values(?,?)", args!(id, text));
            hive.db.run("insert into tasks(id,request_id,project) values(?,?,?)", args!(id, id, project));
        }
        for (request, task, who) in [(2, 2, "owner"), (99, 3, "owner"), (4, 4, "worker")] {
            hive.db.run(
                "insert into log(request_id,task_id,who,text) values(?,?,?,'Needle followup')",
                args!(request, task, who),
            );
        }
        let rows = hive.history("NEEDLE", "alpha", i64::MAX, 10);
        assert_eq!(rows.iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![3, 2, 1]);
        assert_eq!(rows[0]["followups"][0]["task_id"], 3);
        assert_eq!(rows[1]["followups"].as_array().unwrap().len(), 1);
        assert_eq!(hive.history("needle", "alpha", 3, 1)[0]["id"], 2);
        assert!(hive.history("absent", "", i64::MAX, 10).is_empty());
        for sql in [
            "explain query plan select 1 from log where request_id=2 and who='owner'",
            "explain query plan select 1 from tasks t join log l on l.task_id=t.id where t.request_id=3 and l.who='owner'",
            "explain query plan select id,task_id,at,text from log where request_id=3 and who='owner' union select l.id,l.task_id,l.at,l.text from tasks t join log l on l.task_id=t.id where t.request_id=3 and l.who='owner' order by id desc limit 20",
        ] {
            let plan = hive.db.all(sql, &[]);
            assert!(plan.iter().all(|r| !s(&r["detail"]).starts_with("SCAN")), "{plan:?}");
        }
    }

    #[test]
    fn device_lock_waits_for_release_and_hands_mac_back() {
        let hive = mk(None);
        hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-t','mac','Mac','[]',?)", args!(now()));
        hive.locks.lock().unwrap().insert("mac-t input".into(), (1, now() - 1000));
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| hive.take_lock("mac-t input", 2));
            std::thread::sleep(Duration::from_millis(80));
            assert_eq!(hive.locks()[0]["agent"], 1);
            hive.release_all(1);
            let call = hive
                .wait_until(5000, || {
                    hive.db.get("select id from calls where tool='mac_hand_back' and node='mac-t' and agent_id=1", &[])
                })
                .unwrap();
            hive.db.run("update calls set status='done', result='{}' where id=?", args!(call["id"].clone()));
            hive.bump();
            waiter.join().unwrap().unwrap();
        });
        assert_eq!(hive.locks()[0]["agent"], 2);
    }

    #[test]
    fn browser_selection_never_falls_back_to_another_device() {
        let hive = mk(None);
        let decl = json!([{"name":"browser_tabs","inputSchema":{"type":"object","properties":{}},"timeout":0}]);
        for (id, name) in [("mac-browser", "Safari"), ("phone-browser", "Safari on iPhone")] {
            hive.db.run(
                "insert into nodes(id,kind,name,tools,seen) values(?,'browser',?,?,?)",
                args!(id, name, decl.to_string(), now()),
            );
        }
        assert!(hive.tool_inner("browser_tabs", &json!({}), 1, 0).unwrap_err().contains("Choose"));
        assert!(hive.tool_inner("browser_tabs", &json!({"browser":"missing"}), 1, 0).is_err());
        assert_eq!(hive.db.get("select count(*) as n from calls", &[]).unwrap()["n"], 0);
        hive.tool_inner("browser_tabs", &json!({"browser":"phone-browser"}), 1, 0).unwrap_err();
        assert_eq!(hive.db.get("select node from calls", &[]).unwrap()["node"], "phone-browser");
    }

    #[test]
    fn scoped_rules_projects_and_role_boundaries_are_enforced() {
        let hive = mk(None);
        ops::add_rule(&hive, "Global tone rule", "be concise", "").unwrap();
        ops::add_rule(&hive, "Alpha-only rule", "use bun in alpha", "project:alpha").unwrap();
        ops::add_rule(&hive, "Mac-only rule", "ask before closing tabs", "node:mac").unwrap();
        let p_in = hive.planner_input(&json!({"id": 1, "node": "dashboard", "text": "hello", "context": "{}"}));
        assert!(
            p_in.contains("Global tone rule") && !p_in.contains("Alpha-only rule") && p_in.contains("+2 scoped rules")
        );
        let instr = hive.instructions(&json!({"id": 1, "request_id": 0, "project": "alpha", "title": "Build", "quote": "build", "nodes": "[\"vm\"]"}));
        assert!(
            instr.contains("Global tone rule") && instr.contains("Alpha-only rule") && !instr.contains("Mac-only rule")
        );
        assert!(hive
            .tool_inner("mac_screenshot", &json!({}), 0, 0)
            .unwrap_err()
            .contains("Orchestrator agent cannot invoke"));
        let tid = hive.add_task(0, &json!({"title":"VM only", "project":"alpha", "nodes":["vm"]}));
        assert!(hive
            .tool_inner("inspect", &json!({"kind":"rules"}), 1, tid)
            .unwrap_err()
            .contains("Only the orchestrator"));
        assert!(hive
            .tool_inner("browser_devices", &json!({}), 1, tid)
            .unwrap_err()
            .contains("not granted node 'browser'"));
    }

    #[test]
    fn completion_gate_enforces_verify_commands_outcome_and_circuit_breaker() {
        let empty = json!({ "done": true, "outcome": "  ", "why": "", "need": "" });
        assert_eq!(gate_completion(&empty, &TurnEvidence::default()).unwrap().0, "done:true empty outcome");
        let done = json!({ "done": true, "outcome": "fixed", "why": "", "need": "" });
        assert!(gate_completion(&done, &TurnEvidence::default()).is_none());

        // Non-verify commands/tools (ls, cat, report_progress, memory) never clear edited or last_failed.
        let hive = mk(None);
        hive.record_evidence(1, true, "", None);
        hive.record_evidence(1, false, "ls -la", None);
        hive.record_evidence(1, false, "report_progress", None);
        hive.record_evidence(1, false, "memory", None);
        assert_eq!(
            gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).unwrap().0,
            "done:true unverified edit"
        );
        hive.record_evidence(1, false, "cat foo.rs", Some("exit 1".into()));
        hive.record_evidence(1, false, "ls", None);
        assert_eq!(
            gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).unwrap().0,
            "done:true unrecovered failure"
        );
        hive.record_evidence(1, false, "cargo test -p hive-server", None);
        assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_none());

        // check_cmd execution + Attack-the-Premise on 2nd consecutive same-gate failure + 3-retry circuit breaker.
        let r_fail = ops::add_rule(&hive, "Run failing check", "fail check", "project:gatep").unwrap();
        ops::set_rule_meta(&hive, r_fail, "echo broken_predicate >&2 && exit 1", &Value::Null);
        hive.db.run("insert into agents(id,task_id,status) values(10,10,'working')", &[]);
        hive.db.run("insert into tasks(id,agent_id,project,title,quote,status) values(10,10,'gatep','Gate test','test','working')", &[]);
        let complete_json = json!({"done":true,"outcome":"Claimed fixed","why":"","need":""}).to_string();
        for attempt in 1..=3 {
            hive.last.lock().unwrap().insert(10, complete_json.clone());
            hive.after_turn(10, 10, "completed", None);
            let st = s(&hive.db.get("select status from tasks where id=10", &[]).unwrap()["status"]);
            if attempt < 3 {
                assert_eq!(st, "working");
                let prompt_back = s(&hive.db.get("select text from log where task_id=10 and who='model input' order by id desc limit 1", &[]).unwrap()["text"]);
                assert_eq!(prompt_back.contains("Attack the Premise"), attempt == 2, "attempt {attempt}: {prompt_back}");
            } else {
                assert_eq!(st, "needs");
                let row = hive.db.get("select why from tasks where id=10", &[]).unwrap();
                assert!(s(&row["why"]).contains("broken_predicate"), "expected exact failing output: {row}");
            }
        }
        let r_stats = hive.db.get("select hits, fails from rules where id=?", args!(r_fail)).unwrap();
        assert_eq!((r_stats["hits"].as_i64(), r_stats["fails"].as_i64()), (Some(3), Some(3)));
        assert_eq!(hive.db.all("select id from log where task_id=10 and who='check'", &[]).len(), 3);

        // 600k token circuit breaker trips immediately on first gate failure.
        hive.db.run("insert into agents(id,task_id,status) values(11,11,'working')", &[]);
        hive.db.run("insert into tasks(id,agent_id,project,title,quote,status) values(11,11,'gatep','Token cap','test','working')", &[]);
        hive.db.save_usage("t11", 11, &json!({"totalTokens": 600_001, "inputTokens": 500_000, "outputTokens": 100_001}));
        hive.last.lock().unwrap().insert(11, complete_json);
        hive.after_turn(11, 11, "completed", None);
        assert_eq!(s(&hive.db.get("select status from tasks where id=11", &[]).unwrap()["status"]), "needs");
    }

    #[test]
    fn db_open_creates_parent_dir_and_gates_block_protected_paths_and_verify_tier2() {
        let root = std::env::temp_dir().join(format!("hive-tier2-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let db_path = root.join("nested/fresh/hive.db");
        let db = Db::open(&db_path.to_string_lossy());
        assert!(db_path.exists());
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("cloud/server")).unwrap();
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
        git(&["init", "-q"]);
        std::fs::write(repo.join("SPECS.md"), "north star\n").unwrap();
        std::fs::write(repo.join("cloud/server/db.rs"), "// v1\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        let hive = Hive::new(db, root.join("state"), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.db.run("insert into agents(id,task_id,status) values(1,1,'working')", &[]);
        hive.db.run("insert into tasks(id,agent_id,title,quote,nodes,status) values(1,1,'Edit db','edit','[\"hive\"]','working')", &[]);

        // Protected path SPECS.md must block completion.
        std::fs::write(repo.join("SPECS.md"), "tampered\n").unwrap();
        hive.last.lock().unwrap().insert(1, json!({"done":true,"outcome":"edited","why":"","need":""}).to_string());
        hive.after_turn(1, 1, "completed", None);
        assert_eq!(s(&hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"]), "working");
        assert_eq!(s(&hive.db.get("select text from log where task_id=1 and who='gate' order by id desc limit 1", &[]).unwrap()["text"]), "protected path modified");

        // Revert SPECS.md, modify db.rs (tier-2 sensitive path), verify Tier-2 check + diff_stat + completion.
        git(&["checkout", "--", "SPECS.md"]);
        std::fs::write(repo.join("cloud/server/db.rs"), "// v2\n").unwrap();
        hive.last.lock().unwrap().insert(1, json!({"done":true,"outcome":"Updated db.rs safely","why":"","need":""}).to_string());
        hive.after_turn(1, 1, "completed", None);
        assert_eq!(s(&hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"]), "done");
        assert_eq!(s(&hive.db.get("select text from log where task_id=1 and who='check' order by id desc limit 1", &[]).unwrap()["text"]), "pass: verifier");
        assert!(s(&hive.db.get("select text from log where task_id=1 and who='diff' order by id desc limit 1", &[]).unwrap()["text"]).contains("across 1 file"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn worker_and_planner_prompts_filter_rules_and_inject_memory_and_session_state() {
        let hive = mk(None);
        let r_keep = ops::add_rule(&hive, "Keep codec lossless", "lossless", "").unwrap();
        ops::set_rule_meta(&hive, r_keep, "", &json!({"keywords":["codec"]}));
        let r_pre = ops::add_rule(&hive, "PreToolUse only warning", "pretool", "").unwrap();
        ops::set_rule_meta(&hive, r_pre, "", &json!({"event":"PreToolUse"}));
        let r_cmd = ops::add_rule(&hive, "Check cmd only", "check", "").unwrap();
        ops::set_rule_meta(&hive, r_cmd, "cargo test", &Value::Null);
        assert!(hive.run_orchestrator_tool("rule", &json!({"action":"add","text":"Orch rule","quote":"q","scope":"","check_cmd":"true","when":{"event":"Stop"}})).0);

        hive.tool_inner("memory", &json!({"action":"save_profile","key":"codec_target","value":"Prefer AV1 lossless codec preset"}), 1, 0).unwrap();
        ops::put_object(&hive, &json!({"kind":"session_state","title":"Never drop baseline tests","data":{"branch":"feat/codec"}})).unwrap();
        let tid = hive.add_task(0, &json!({"title":"Tune codec","quote":"improve codec","nodes":["vm"]}));
        let task = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        let instr = hive.instructions(&task);
        assert!(instr.contains("Keep codec lossless") && !instr.contains("PreToolUse only warning") && !instr.contains("Check cmd only"));
        assert!(instr.contains("Prefer AV1 lossless codec preset") && instr.contains("Never drop baseline tests"));
        assert_eq!(hive.db.get("select hits from rules where id=?", args!(r_keep)).unwrap()["hits"], 1);
        assert_eq!(hive.db.get("select hits from rules where id=?", args!(r_pre)).unwrap()["hits"], 0);
        let ctx_log: Value = serde_json::from_str(&s(&hive.db.get("select text from log where task_id=? and who='context'", args!(tid)).unwrap()["text"])).unwrap();
        assert_eq!(ctx_log["trigger"], "task_start");
        assert!(ctx_log["rule_ids"].as_array().unwrap().contains(&json!(r_keep)));

        let p_in = hive.planner_input(&json!({"id": 99, "node": "dashboard", "text": "check codec", "context": "{}"}));
        assert!(p_in.contains("Never drop baseline tests") && p_in.contains("Prefer AV1 lossless codec preset"));
    }

    #[test]
    fn worker_status_does_not_repeat_a_long_task_brief() {
        let hive = mk(None);
        let title = "A detailed worker instruction ".repeat(100);
        let task = hive.add_task(0, &json!({"title": title, "nodes": ["vm"]}));
        assert!(hive.finish(1, task, &json!({"done": false, "why": "Waiting", "need": "Approval"})));
        let summary = hive.db.get("select text from log where task_id=? and who='worker' order by id desc limit 1", args!(task)).unwrap();
        let text = s(&summary["text"]);
        assert!(text.contains("needs owner: Approval"));
        assert!(text.len() < 250, "worker summary must not include the full task brief");
        let need = hive.db.get("select text from log where task_id=? and who='needs you' order by id desc limit 1", args!(task)).unwrap();
        assert!(s(&need["text"]).contains("Waiting Needs: Approval"));
    }

    #[test]
    fn three_tier_memory_and_card_confirmation_gate() {
        let hive = mk(Some(std::env::temp_dir()));
        hive.tool_inner("memory", &json!({"action":"save_profile","key":"school","value":"UW Madison"}), 1, 0).unwrap();
        hive.tool_inner("memory", &json!({"action":"save_playbook","host":"canvas.wisc.edu","title":"Grades","steps":"Open /grades","selectors":"table.grades"}), 1, 0).unwrap();
        assert!(hive
            .tool_inner("memory", &json!({"action":"save_profile","key":"visa","value":"4111 1111 1111 1111"}), 1, 0)
            .is_err());
        assert!(hive
            .tool_inner("memory", &json!({"action":"search","query":"Madison"}), 1, 0)
            .unwrap()
            .as_str()
            .unwrap()
            .contains("UW Madison"));
        assert!(hive
            .tool_inner(
                "type_password",
                &json!({"kind":"card","site":"personal","field":"number","username":"","tool":"","args":""}),
                1,
                0
            )
            .unwrap_err()
            .contains("one-way door"));
        let rid = hive.db.run("insert into requests(at, node, agent, text, context) values(?, 'dashboard', '', 'check canvas.wisc.edu grades', '{\"site\":\"canvas.wisc.edu\"}')", args!(now()));
        let tid = hive.db.run("insert into tasks(request_id, title, quote, nodes, status, at, updated) values(?, 'Check grades', 'check canvas.wisc.edu', '[\"browser\",\"hive\"]', 'open', ?, ?)", args!(rid, now(), now()));
        let prompt = hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap());
        assert!(
            prompt.contains("Verified site playbook(s)")
                && prompt.contains("Open /grades")
                && prompt.contains("gh pr create --draft")
        );
    }

    #[test]
    fn unified_stream_and_planner_parsers_handle_codex_and_claude() {
        let mut p = runner::StreamParser::default();
        let events: Vec<_> = [
            json!({"type":"thread.started","thread_id":"t1"}),
            json!({"type":"item.completed","item":{"type":"reasoning","text":"Checking Outlook preferences"}}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"Done"}}),
            json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5,"cached_input_tokens":2}}),
            json!({"type":"system","subtype":"init","session_id":"s1"}),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"thinking","thinking":"Inspecting the plist next"},{"type":"tool_use","id":"b1","name":"Bash","input":{"command":"ls"}}]}}),
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"b1","content":"ok","is_error":false}]}}),
        ].iter().flat_map(|v| p.parse(v)).collect();
        assert!(
            events.contains(&runner::Ev::Session("t1".into()))
                && events.contains(&runner::Ev::Text("Done".into()))
                && events.contains(&runner::Ev::Log("thinking", "Checking Outlook preferences".into()))
                && events.contains(&runner::Ev::Log("thinking", "Inspecting the plist next".into()))
        );
        assert!(events.contains(&runner::Ev::Command { text: "$ ls\nok".into(), failed: false }));
        let (plan, usage) = runner::parse_claude_plan(r#"[{"type":"result","subtype":"success","is_error":false,"structured_output":{"reply":"hi"},"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}]"#).unwrap();
        assert_eq!((plan, usage.unwrap()["totalTokens"].as_i64()), (json!({"reply":"hi"}), Some(115)));
        let agy_evs: Vec<_> = [
            json!({"event":"init","conversation_id":"c1"}),
            json!({"event":"step_update","step_update":{"state":"DONE","step_type":"thinking","thought":"Verifying menu bar"}}),
            json!({"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","structured_output":{"done":true,"outcome":"ok","why":"","need":""},"usage":{"input_tokens":40,"output_tokens":10,"total_tokens":50}}}),
        ].iter().flat_map(|v| p.parse(v)).collect();
        assert!(
            agy_evs.contains(&runner::Ev::Session("c1".into()))
                && agy_evs.contains(&runner::Ev::Log("thinking", "Verifying menu bar".into()))
        );
        let (ap, au) = runner::parse_agy_plan(r#"{"conversation_id":"c1","status":"SUCCESS","structured_output":{"reply":"ok"},"usage":{"input_tokens":40,"output_tokens":10,"total_tokens":50}}"#).unwrap();
        assert_eq!((ap, au.unwrap()["totalTokens"].as_i64()), (json!({"reply":"ok"}), Some(50)));
    }

    #[test]
    fn active_orchestrator_supervision_telemetry_and_provider_strictness() {
        let hive = mk(Some(std::env::temp_dir()));
        hive.tool_inner(
            "memory",
            &json!({"action":"save_profile","key":"ledger:sprint","value":"Fix orchestrator"}),
            0,
            0,
        )
        .unwrap();
        let rid = hive.db.run("insert into requests(at,node,agent,text,reply,status) values(?,'dashboard','','Long preceding request body','Orchestrator prior answer','planned')", args!(now()));
        let tid = hive.add_task(rid, &json!({"title":"Task A","project":"hive","nodes":["vm"]}));
        assert!(hive
            .tool_inner("report_progress", &json!({"phase":"working","summary":"Running tests","blocker":""}), 1, tid)
            .is_ok());
        let p_in =
            hive.planner_input(&json!({"id": rid + 1, "node": "dashboard", "text": "Continue", "context": "{}"}));
        assert!(
            p_in.contains("ledger:sprint")
                && p_in.contains("Running tests")
                && p_in.contains("Long preceding request body")
                && p_in.contains("Orchestrator prior answer")
        );
        assert!(
            hive.run_orchestrator_tool(
                "rule",
                &json!({"action":"add","text":"Check workers","quote":"check","scope":"project:hive"})
            )
            .0
        );
        assert!(hive.run_orchestrator_tool("lock", &json!({"files":["cloud/server/hive.rs"]})).0);
        assert!(hive.run_orchestrator_tool("manage_worker", &json!({"action":"drop","task":tid})).0);
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]), "dropped");
        assert!(hive.maybe_schedule_monitor(tid, "stall", "check"));
        assert!(!hive.maybe_schedule_monitor(tid, "stall", "dup"));
        assert!(hive.resolve_engine("bogus").is_err());
    }

    #[test]
    fn idle_workers_and_completed_external_sessions_do_not_claim_to_be_working() {
        let hive = mk(None);
        for (id, kind, worker_status, task_status) in [
            (1, "codex", "idle", "working"),
            (2, "claude", "working", "done"),
            (3, "codex", "working", "working"),
            (4, "claude", "working", "needs"),
        ] {
            hive.db
                .run("insert into agents(id,task_id,kind,status) values(?,?,?,?)", args!(id, id, kind, worker_status));
            hive.db.run(
                "insert into tasks(id,agent_id,status,updated) values(?,?,?,?)",
                args!(id, id, task_status, now() - 300_000),
            );
        }
        hive.reconcile_statuses();
        assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "idle");
        assert_eq!(hive.db.get("select status from agents where id=2", &[]).unwrap()["status"], "done");
        assert_eq!(hive.db.get("select status from tasks where id=3", &[]).unwrap()["status"], "working");
        assert_eq!(hive.db.get("select status from agents where id=4", &[]).unwrap()["status"], "idle");
        hive.external_check_in(2);
        assert_eq!(hive.db.get("select status from agents where id=2", &[]).unwrap()["status"], "done");
        hive.db.run("update agents set kind='claude' where id=1", &[]);
        hive.external_check_in(1);
        assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "working");
        hive.db.run("update agents set status='idle' where id=3", &[]);
        hive.db.run("update tasks set updated=? where id=3", args!(now()));
        hive.reconcile_statuses();
        assert_eq!(hive.db.get("select status from tasks where id=3", &[]).unwrap()["status"], "working");
    }

    #[test]
    fn interrupted_turn_cannot_idle_its_replacement_or_consume_its_completion() {
        let hive = mk(None);
        hive.db.run("insert into agents(id,task_id,status) values(1,1,'working')", &[]);
        hive.db.run("insert into tasks(id,agent_id,status) values(1,1,'working')", &[]);
        let completion = json!({"done":true,"outcome":"Replacement completed"}).to_string();
        hive.last.lock().unwrap().insert(1, completion.clone());
        hive.after_turn(1, 1, "interrupted", None);
        assert_eq!(hive.db.get("select status from agents where id=1", &[]).unwrap()["status"], "working");
        assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "working");
        assert_eq!(hive.last.lock().unwrap().get(&1), Some(&completion));
        hive.after_turn(1, 1, "completed", None);
        assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "done");

        // Hard provider errors (like 429 usage limits) surface immediately with actionable why + need.
        hive.db.run("update tasks set status='working', why=null, need=null where id=1", &[]);
        hive.db.run("update agents set status='working' where id=1", &[]);
        hive.after_turn(1, 1, "completed", Some("You've hit your 5-hour limit · resets 6am (UTC)"));
        let err_t = hive.db.get("select status, why, need from tasks where id=1", &[]).unwrap();
        assert_eq!(err_t["status"], "needs");
        assert!(s(&err_t["why"]).contains("5-hour limit"));
        assert!(s(&err_t["need"]).contains("usage limit"));
    }

    #[test]
    fn a_burst_to_one_chat_takes_one_turn_and_nothing_is_dropped() {
        let hive = mk(None);
        let add = |text: &str, ctx: &str| {
            hive.db.run(
                "insert into requests(at,node,text,context,status) values(?,'mac',?,?,'new')",
                args!(now(), text, ctx),
            )
        };
        let status = |id: i64| s(&hive.db.get("select status from requests where id=?", args!(id)).unwrap()["status"]);
        let (one, other, two) =
            (add("first ask", "{}"), add("folder ask", r#"{"folder":"/x"}"#), add("second ask", "{}"));
        let help =
            hive.db.run("insert into requests(at,node,text,status) values(?,'worker:#1','help','new')", args!(now()));
        assert_eq!(hive.start_turn(), Some(two));
        assert_eq!(
            (status(one), status(two), status(other), status(help)),
            ("planning".into(), "planning".into(), "new".into(), "new".into())
        );
        let input = hive.planner_input(&hive.db.get("select * from requests where id=?", args!(two)).unwrap());
        assert!(input.contains(&format!("- #{one}: first ask")) && !input.contains(&format!("- #{other}:")));
        // A failed turn puts the message that rode along back in line; an answered one closes it with a pointer.
        hive.settle_burst(two, false);
        assert_eq!(status(one), "new");
        hive.db.run("update requests set status='failed' where id=?", args!(two));
        assert_eq!(hive.start_turn(), Some(one));
        hive.db.run("update requests set status='planned' where id=?", args!(one));
        assert_eq!(hive.start_turn(), Some(other));
        hive.db.run("update requests set status='planned' where id=?", args!(other));
        // Worker and monitor requests are never bundled.
        assert_eq!(hive.start_turn(), Some(help));
        let (three, four) = (add("third ask", "{}"), add("fourth ask", "{}"));
        hive.db.run("update requests set status='planned' where id=?", args!(help));
        assert_eq!(hive.start_turn(), Some(four));
        hive.settle_burst(four, true);
        let closed = hive.db.get("select status,reply from requests where id=?", args!(three)).unwrap();
        assert_eq!(
            (s(&closed["status"]), s(&closed["reply"])),
            ("planned".into(), format!("Answered together with request #{four}."))
        );
    }

    #[test]
    fn orchestrator_queue_prioritizes_owner_and_agy_mcp_uses_server_url() {
        let hive = mk(None);
        assert!(!hive.is_planning());
        let m =
            hive.db.run("insert into requests(at,node,text,status) values(?,'monitor:#1','check','new')", args!(now()));
        assert!(!hive.is_planning());
        let ext = hive.db.run(
            "insert into requests(at,node,agent,text,status) values(?,'mac','claude:sess-1','bare prompt','new')",
            args!(now()),
        );
        assert!(!hive.is_planning());
        assert_eq!(hive.next_request_to_plan(), Some(m));
        let p_in = hive.planner_input(&json!({"id": ext + 1, "node": "mac", "text": "real", "context": "{}"}));
        assert!(!p_in.contains("bare prompt"));
        let w =
            hive.db.run("insert into requests(at,node,text,status) values(?,'worker:#1','help','new')", args!(now()));
        assert!(!hive.is_planning());
        assert!(hive.planning_folders().is_empty());
        let o = hive.db.run(
            "insert into requests(at,node,text,context,status) values(?,'mac','fix hive',?,'new')",
            args!(now(), r#"{"folder":"/repo/hive"}"#),
        );
        assert!(hive.is_planning());
        assert_eq!(hive.planning_folders(), vec!["/repo/hive".to_string()]);
        assert_eq!(hive.next_request_to_plan(), Some(o));
        hive.db.run("update requests set status='planned' where id=?", args!(o));
        assert!(!hive.is_planning());
        assert_eq!(hive.next_request_to_plan(), Some(w));
        hive.db.run("update requests set status='planned' where id=?", args!(w));
        assert!(!hive.is_planning());
        assert_eq!(hive.next_request_to_plan(), Some(m));

        let tmp = std::env::temp_dir().join(format!("hive-agy-mcp-{}", std::process::id()));
        let fake_home = tmp.join("home");
        std::fs::create_dir_all(fake_home.join(".gemini/config")).unwrap();
        std::fs::write(fake_home.join(".gemini/config/config.json"), r#"{"ok":true}"#).unwrap();
        let (dir, _) = runner::agy_env(
            &tmp,
            &[("HOME".into(), fake_home.to_string_lossy().into())],
            "tok1",
            Some("http://127.0.0.1:8800/mcp/tok1"),
        )
        .unwrap();
        for rel in [".gemini/config/mcp_config.json", ".gemini/antigravity/mcp_config.json"] {
            let cfg: Value =
                serde_json::from_str(&std::fs::read_to_string(dir.as_ref().unwrap().join(rel)).unwrap()).unwrap();
            assert_eq!(cfg["mcpServers"]["hive"]["url"], "http://127.0.0.1:8800/mcp/tok1");
            assert_eq!(cfg["mcpServers"]["hive"]["serverUrl"], "http://127.0.0.1:8800/mcp/tok1");
        }
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_to_string(dir.as_ref().unwrap().join(".gemini/config/config.json")).unwrap(),
            r#"{"ok":true}"#
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn approval_explains_effects_and_keeps_the_full_script_in_details() {
        let hive = mk(None);
        let cmd = format!("STUDIO={}\nrm -rf \"$HOME/old clips\" && git push --force", "x".repeat(240));
        let args = json!({"command":cmd});
        hive.tool_inner("mac_shell", &args, 9, 0).unwrap_err();
        let approval = &ops::list_approvals(&hive, "pending")[0];
        assert_eq!(approval["detail"], cmd);
        let summary = s(&approval["summary"]);
        assert!(summary.contains("$HOME/old clips") && summary.contains("Force-push") && !summary.contains("STUDIO"));
    }

    #[test]
    fn one_way_door_requires_owner_nonce_and_loop_breaker_halts_repeats() {
        let hive = mk(None);
        // Even passing confirmed=true in JSON cannot bypass a one-way door without a server-minted owner approval nonce.
        let card = json!({"kind":"card","site":"personal","field":"number","username":"","tool":"","args":"","confirmed":true});
        let err = hive.tool_inner("type_password", &card, 9, 0).unwrap_err();
        assert!(err.contains("one-way door") && err.contains("approval=apr-"), "got: {err}");
        let aid = err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
        // Owner approves -> single-use consumption succeeds once, then replay is rejected!
        ops::decide_approval(&hive, &aid, &json!({"action":"approve"})).unwrap();
        assert!(!ops::consume_approval(&hive, &aid, 42, &Hive::one_way_hash("type_password", &card)));
        let mut with_apr = card.clone();
        with_apr["approval_id"] = json!(aid.clone());
        let err2 = hive.tool_inner("type_password", &with_apr, 9, 0).unwrap_err();
        assert!(!err2.contains("Blocked one-way door"), "approved nonce should pass gate, got: {err2}");
        let replay = hive.tool_inner("type_password", &with_apr, 9, 0).unwrap_err();
        assert!(replay.contains("Blocked one-way door"), "replayed nonce must be rejected: {replay}");

        // Destructive shell command is also blocked programmatically.
        let bad_sh = hive.tool_inner("mac_shell", &json!({"command":"rm -rf ~/Documents","timeout":5}), 9, 0).unwrap_err();
        assert!(bad_sh.contains("Blocked one-way door"));

        // Touch ID human rescue creates clickable approval with target_app & target_url.
        let rescue = hive.tool_inner("request_help", &json!({"kind":"rescue","text":"Touch ID required","target_app":"Safari","target_url":"https://secure.chase.com"}), 9, 1).unwrap();
        assert!(rescue.as_str().unwrap().contains("Human rescue popup shown"));
        let aprs = ops::list_approvals(&hive, "pending");
        assert!(aprs.iter().any(|r| r["tool"] == "human_rescue" && r["target_url"] == "https://secure.chase.com"));

        // Loop circuit breaker halts after 3 identical failing calls from the same agent.
        let bad = json!({"action":"bogus_action"});
        for _ in 0..3 {
            assert!(hive.tool_inner("memory", &bad, 77, 0).is_err());
        }
        let tripped = hive.tool_inner("memory", &bad, 77, 0).unwrap_err();
        assert!(tripped.contains("LOOP_CIRCUIT_BREAKER"), "expected loop breaker, got: {tripped}");
    }

    #[test]
    fn tasks_infer_provider_honor_model_override_and_supersede_via_replaces() {
        let hive = mk(None);
        let schema = planner::plan_schema(&["vm".into(), "mac".into()]);
        let props = &schema["properties"]["tasks"]["items"]["properties"];
        assert!(props["provider"].is_object() && props["model"].is_object() && props["effort"].is_object());
        let old = hive.add_task(0, &json!({"title":"Train 50% budget","quote":"50%","model":"claude-fable-5-2","effort":"high"}));
        let row = hive.db.get("select provider, model, effort, status from tasks where id=?", args!(old)).unwrap();
        assert_eq!((s(&row["provider"]), s(&row["model"]), s(&row["effort"])), ("claude".into(), "claude-fable-5-2".into(), "high".into()));
        let newer = hive.add_task(0, &json!({"title":"Train 75% budget","quote":"75%","model":"gpt-6.3-astra","replaces":old}));
        let old_after = hive.db.get("select status, outcome from tasks where id=?", args!(old)).unwrap();
        let new_row = hive.db.get("select provider, model from tasks where id=?", args!(newer)).unwrap();
        assert_eq!(s(&old_after["status"]), "done");
        assert!(s(&old_after["outcome"]).contains(&format!("Superseded by task #{newer}")));
        assert_eq!((s(&new_row["provider"]), s(&new_row["model"])), ("codex".into(), "gpt-6.3-astra".into()));
        // External CLI auto-resume builds safe args for claude/codex and rejects non-CLI or flag-injection IDs.
        assert_eq!(Hive::cli_resume_args("claude:abc-123", "ping"), Some(("claude", vec!["--resume".into(), "abc-123".into(), "-p".into(), "ping".into()])));
        assert_eq!(Hive::cli_resume_args("codex:xyz_9", "go"), Some(("codex", vec!["exec".into(), "resume".into(), "xyz_9".into(), "go".into()])));
        assert_eq!(Hive::cli_resume_args("antigravity:uuid", "hi"), None);
        assert_eq!(Hive::cli_resume_args("claude:--evil", "hi"), None);
    }
}
