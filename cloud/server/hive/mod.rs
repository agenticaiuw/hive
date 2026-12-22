//! Hive's brain: task scheduling, unified Codex/Claude subprocess runner, HTTP MCP server, and orchestrator planner.

mod gates;
pub mod planner;
pub mod runner;
mod scheduler;
#[cfg(test)]
mod tests;
pub use tools::schema as tools_schema;
mod tools;

use crate::{args, db::{now, Db}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug)]
pub(super) struct TurnEvidence {
    pub(super) last_failed: Option<String>,
    pub(super) edited: bool,
    pub(super) gate_rejections: u8,
    pub(super) last_gate_tag: String,
    pub(super) verifier_done: bool,
    pub(super) workspace_nudged: bool,
    pub(super) workspace_updated: bool,
    pub(super) calls_since_view: u32,
    pub(super) base_head: Option<String>,
}

#[derive(Clone)]
pub enum Engine {
    Codex { cmd: String, env: Vec<(String, String)> },
    Claude { cmd: String, env: Vec<(String, String)> },
    Antigravity { cmd: String, env: Vec<(String, String)> },
}

#[derive(Default)]
pub(crate) struct TokenCache {
    pub rev: u64,
    pub hashes: HashSet<String>,
    pub file_keys: HashSet<String>,
}

pub(crate) type RuleRefsPair = (HashMap<i64, Vec<Value>>, Vec<Value>);
type RuleRefsKey = (String, String, u128, u64);

pub struct Hive {
    pub db: Db,
    pub state: PathBuf,
    pub repo: Option<PathBuf>,
    pub engine: Engine,
    pub version: String,
    pub local: String,
    pub(super) running: Mutex<HashMap<i64, Arc<Mutex<Option<Child>>>>>,
    pub(super) nudges: Mutex<HashMap<i64, u32>>,
    pub(super) rechecked: Mutex<HashSet<i64>>,
    pub(super) evidence: Mutex<HashMap<i64, TurnEvidence>>,
    pub(super) last: Mutex<HashMap<i64, String>>,
    pub(super) monitors: Mutex<HashMap<i64, (i64, u8)>>,
    pub(crate) locks: Mutex<HashMap<String, (i64, i64)>>,
    pub(crate) assignments: Mutex<()>,
    pub(super) planning: AtomicBool,
    pub(crate) pending_restart: AtomicBool,
    pub(crate) reinstall_lock: Mutex<()>,
    pub(super) changed: (Mutex<u64>, Condvar),
    pub(crate) mcp: Mutex<HashMap<String, i64>>,
    pub moved_to: Mutex<Option<String>>,
    model_cache: Mutex<HashMap<String, ModelCatalog>>,
    pub(super) call_loops: Mutex<HashMap<i64, Vec<(String, bool)>>>,
    pub(crate) token_cache: Mutex<TokenCache>,
    pub(crate) hive_rules_cache: Mutex<HashMap<PathBuf, (u128, Vec<Value>)>>,
    pub(crate) rule_refs_cache: Mutex<HashMap<RuleRefsKey, RuleRefsPair>>,
}

pub(crate) const PLANNER_MODEL: (&str, &str) = ("gpt-6.1-sol", "medium");
pub fn strip_effort_suffix(model: &str) -> &str {
    ["-xhigh", "-high", "-medium", "-low", "-max", "-minimal", "-none"]
        .into_iter()
        .find_map(|s| model.strip_suffix(s))
        .unwrap_or(model)
}
pub(crate) fn agy_needs_effort_flag(model: &str) -> bool { strip_effort_suffix(model) == model }

fn discover_agy_models(cmd: &mut Command) -> Vec<String> {
    cmd.arg("models").env("BROWSER", "/usr/bin/false")
        .output().ok().filter(|res| res.status.success())
        .map(|res| parse_agy_models(&String::from_utf8_lossy(&res.stdout)))
        .unwrap_or_default()
}

type ModelCatalog = (Instant, Vec<String>, HashMap<String, Vec<String>>);

fn push_unique(out: &mut Vec<String>, item: impl Into<String>) {
    let s = item.into();
    if !s.is_empty() && !out.iter().any(|x| x == &s) {
        out.push(s);
    }
}

pub fn parse_agy_models(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        // agy can include headings and status messages before its model list.
        let (id, label) = line.split_at(line.find(char::is_whitespace).unwrap_or(line.len()));
        if label.starts_with(' ') && !label.starts_with("  ") && !id.contains(['-', '_', '.']) {
            continue;
        }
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
            push_unique(&mut out, slug.trim());
        }
    }
    out
}

const EFFORT_ORDER: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];
const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

fn sort_efforts(list: &mut Vec<String>) {
    list.sort_by_key(|e| EFFORT_ORDER.iter().position(|&k| k == e.as_str()).unwrap_or(99));
    list.dedup();
}

pub fn parse_help_efforts(help: &str) -> Vec<String> {
    let lines: Vec<&str> = help.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.contains("--effort") { continue; }
        let chunk = format!("{} {}", line, lines.get(i + 1).copied().unwrap_or(""));
        if let Some(open) = chunk.find('(') {
            if let Some(close) = chunk[open + 1..].find(')') {
                for tok in chunk[open + 1..open + 1 + close].split(|c: char| matches!(c, '|' | ',' | '/' | ' ')) {
                    let t = tok.trim().to_ascii_lowercase();
                    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase()) && t != "default" { push_unique(&mut out, t); }
                }
            }
        }
        if !out.is_empty() { break; }
    }
    sort_efforts(&mut out);
    out
}

pub fn parse_codex_model_efforts(json_text: &str) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    let Ok(v) = serde_json::from_str::<Value>(json_text) else { return map };
    for m in v["models"].as_array().into_iter().flatten() {
        if m["visibility"].as_str() == Some("hide") { continue; }
        let Some(slug) = m["slug"].as_str().or_else(|| m["id"].as_str()) else { continue };
        let mut lvls: Vec<String> = m["supported_reasoning_levels"].as_array().into_iter().flatten()
            .filter_map(|x| x.as_str().or_else(|| x["effort"].as_str())).map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty()).collect();
        sort_efforts(&mut lvls);
        if !lvls.is_empty() { map.insert(slug.to_string(), lvls); }
    }
    map
}

fn static_raw_models(provider: &str) -> Vec<String> {
    match provider {
        "codex" => vec![PLANNER_MODEL.0.into()],
        "claude" => vec![CLAUDE_PLANNER.0.into()],
        "antigravity" => vec![AGY_PLANNER.0.into()],
        _ => vec![],
    }
}

pub(super) fn display_models(provider: &str, raw: &[String]) -> Vec<String> {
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

pub(crate) fn resolve_agy_model(raw_models: &[String], base: &str, effort: &str) -> Option<String> {
    if !raw_models.iter().any(|m| strip_effort_suffix(m) == base) {
        return None;
    }
    let exact = format!("{base}-{effort}");
    if raw_models.iter().any(|m| m == &exact) {
        return Some(exact);
    }
    if matches!(effort, "xhigh" | "ultra" | "max") {
        let xh = format!("{base}-xhigh");
        if raw_models.iter().any(|m| m == &xh) {
            return Some(xh);
        }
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

// Keep a supported preference, then follow catalog order. Version numbers and
// product names are not reliable indicators of availability or capability.
fn automatic_model(provider: &str, models: &[String], effort: &str) -> Result<(String, String), String> {
    let (preferred, _) = provider_default(provider).ok_or("Unknown model provider.")?;
    if provider == "antigravity" {
        let model = resolve_agy_model(models, preferred, effort)
            .or_else(|| resolve_agy_model(models, strip_effort_suffix(models.first()?), effort))
            .ok_or("No Antigravity models are available. Check Accounts or choose another provider.")?;
        let actual = agy_effort(&model, effort);
        return Ok((model, actual));
    }
    // Claude settings put the configured model first. Codex's cache can also
    // contain other visible families ahead of Hive's preferred model.
    let model = if provider == "codex" && models.iter().any(|m| m == preferred) {
        preferred
    } else {
        models.first().map(String::as_str).unwrap_or(preferred)
    };
    Ok((model.into(), effort.into()))
}

fn agy_effort(model: &str, fallback: &str) -> String {
    let suffix = &model[strip_effort_suffix(model).len()..];
    suffix.strip_prefix('-').unwrap_or(fallback).to_owned()
}

// The picker and persisted agent metadata use a family and effort separately.
fn model_family<'a>(eng: &Engine, model: &'a str) -> &'a str {
    if matches!(eng, Engine::Antigravity { .. }) { strip_effort_suffix(model) } else { model }
}

pub(crate) fn normalize_effort(eng: &Engine, raw: &str, fallback: &str) -> String {
    let eff = match raw.trim().to_ascii_lowercase().as_str() {
        "" | "default" => fallback,
        "fast" => "low",
        "deep" => "high",
        "none" => "none",
        "minimal" => "minimal",
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "xhigh" => "xhigh",
        "max" => "max",
        "ultra" => "ultra",
        _ => fallback,
    };
    match eng {
        Engine::Codex { .. } => match eff { "none" | "minimal" => "low", _ => eff }.into(),
        Engine::Claude { .. } => match eff { "ultra" => "max", "none" | "minimal" => "low", _ => eff }.into(),
        Engine::Antigravity { .. } => match eff { "ultra" => "max", "minimal" => "low", _ => eff }.into(),
    }
}

pub fn chat_selection_with_models(eng: &Engine, context: &Value, raw_models: &[String]) -> Result<(String, String), String> {
    let default = Hive::default_for_engine(eng);
    let raw_eff = context["effort"].as_str().unwrap_or("default");
    let effort = normalize_effort(eng, raw_eff, default.1);
    let Some(requested) = context["model"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return automatic_model(Hive::engine_id(eng), raw_models, &effort);
    };
    if matches!(eng, Engine::Antigravity { .. }) {
        if matches!(raw_eff, "" | "default") && !agy_needs_effort_flag(requested) {
            return Ok((requested.into(), agy_effort(requested, &effort)));
        }
        let resolved = resolve_agy_model(raw_models, strip_effort_suffix(requested), &effort)
            .unwrap_or_else(|| requested.to_string());
        return Ok((resolved, effort));
    }
    Ok((requested.into(), effort))
}

pub(crate) const CLAUDE_PLANNER: (&str, &str) = ("claude-sonnet-5-5", "medium");
pub(crate) const AGY_PLANNER: (&str, &str) = ("gemini-4-neon-medium", "medium");
pub(super) const CLAUDE_AGENT: &str = "claude-agent";
pub(super) const AGY_AGENT: &str = "agy";
pub(super) const STALL_MS: i64 = 240_000;
pub(super) const MAX_STALL_CHECKS: u8 = 2;
pub(crate) const PHONE_ID: &str = "phone-iphone";
pub(super) const NO_HOOKS: &str = r#"{"disableAllHooks": true}"#;
pub(super) const RECHECK: &str = "Before stopping for the owner: is this truly only theirs (a decision, one-way door, or biometric)? If you need another device node, call request_help(kind=\"capability\", ...). Otherwise keep going; if truly theirs, end the same way again.";
pub(super) const MCP_NOTES: &str = "Hive tools are exposed via the `hive` MCP server. End every turn by calling `end_turn` (or outputting the end JSON) with done=true+outcome ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified (pass `influences:[{kind:'rule'|'memory',id,default_action,changed_to}]` whenever a rule or memory changed what you would have done); otherwise use done=false+why+need.";
pub(super) const VM_NOTES: &str = "- VM shell (Ubuntu, root). Screen Xvfb :99 (`DISPLAY=:99 XAUTHORITY=/home/ubuntu/.Xauthority-99`; `vm-chrome`, `vm-shot`, xdotool). Credential vault: `hive-cred list`, `type_password`. Shared files: /var/lib/hive/files.";

pub(crate) fn node_online(n: &Value) -> bool {
    n["seen"].as_i64().unwrap_or(0) > now() - 90_000 && (n["id"] != PHONE_ID || hive_phone::connected())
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

pub(super) fn names(tools: &[Value]) -> String {
    let mut n: Vec<String> = tools.iter().map(|t| s(&t["name"])).collect();
    n.sort();
    n.join(",")
}

pub(super) fn end_schema() -> Value {
    let st = |d: &str| json!({ "type": "string", "description": d });
    json!({
        "type": "object", "additionalProperties": false, "required": ["done", "outcome", "why", "need"],
        "properties": {
            "done": { "type": "boolean", "description": "True ONLY after every requested observable deliverable has already happened, been delivered/rendered, and been verified." },
            "reply": st("Direct plain-English answer or explanation shown to the owner in chat (ALWAYS put your full spoken answer to owner questions here)."),
            "outcome": st("Concrete verified deliverable that already happened (never pending or unrendered work)."), "why": st("Concise reason you stopped."), "need": st("Concise 1-sentence question/action needed from owner.")
        }
    })
}

pub(super) fn ended(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text.trim()).ok().filter(|v| v["done"].is_boolean())
}

pub(crate) fn split_trailing_end_turn(text: &str) -> (&str, Option<String>) {
    let trimmed = text.trim();
    if ended(trimmed).is_some() { return ("", Some(trimmed.into())); }
    if !trimmed.ends_with('}') { return (trimmed, None); }
    for (idx, _) in trimmed.rmatch_indices('{') {
        let tail = &trimmed[idx..];
        if !tail.contains("\"done\"") { continue; }
        if ended(tail).is_some() {
            return (trimmed[..idx].trim_end(), Some(tail.into()));
        }
    }
    (trimmed, None)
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
            token_cache: Mutex::new(TokenCache { rev: u64::MAX, ..Default::default() }),
            hive_rules_cache: Mutex::new(HashMap::new()),
            rule_refs_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn state_ver(&self) -> u64 {
        *self.changed.0.lock().unwrap()
    }

    pub(super) fn is_stub(&self) -> bool {
        matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty())
            && self.local.is_empty()
    }

    fn probe_cli_help_efforts(&self, provider: &str) -> Vec<String> {
        if self.is_stub() { return vec![]; }
        let Some(bin) = crate::setup::find_bin(&self.state, provider) else { return vec![] };
        if cfg!(test) && !bin.starts_with(&self.state) { return vec![]; }
        let Ok(out) = Command::new(bin).arg("--help").env("BROWSER", "/usr/bin/false").envs(crate::setup::engine_env(&self.state, provider)).output() else { return vec![] };
        parse_help_efforts(&format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    // Read the same profile the subprocess uses, including on Windows.
    fn provider_dir(&self, provider: &str, variable: &str) -> PathBuf {
        if self.is_stub() || cfg!(test) {
            return self.state.join(provider);
        }
        crate::setup::engine_env(&self.state, provider).into_iter()
            .find(|(key, _)| key == variable).map(|(_, value)| PathBuf::from(value))
            .or_else(|| std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| crate::setup::home().join(format!(".{provider}")))
    }

    pub(crate) fn invalidate_model_catalog(&self, provider: &str) {
        self.model_cache.lock().unwrap().remove(provider);
    }

    fn load_provider_catalog(&self, provider: &str) -> (Vec<String>, HashMap<String, Vec<String>>) {
        if let Some((at, list, effs)) = self.model_cache.lock().unwrap().get(provider) {
            if at.elapsed() < MODEL_CACHE_TTL { return (list.clone(), effs.clone()); }
        }
        let (mut out, mut effs): (Vec<String>, HashMap<String, Vec<String>>) = (Vec::new(), HashMap::new());
        match provider {
            "antigravity" => {
                if !self.is_stub() {
                    if let Some(bin) = crate::setup::find_bin(&self.state, "antigravity") {
                        if !cfg!(test) || bin.starts_with(&self.state) {
                            out = discover_agy_models(Command::new(bin).envs(crate::setup::engine_env(&self.state, "antigravity")));
                        }
                    }
                }
                let cli_eff = self.probe_cli_help_efforts("antigravity");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            "codex" => {
                let cache = self.provider_dir(provider, "CODEX_HOME").join("models_cache.json");
                if let Ok(text) = std::fs::read_to_string(cache) {
                    out = parse_codex_models(&text);
                    effs = parse_codex_model_efforts(&text);
                }
                let mut union: Vec<String> = effs.values().flatten().cloned().collect();
                sort_efforts(&mut union);
                if union.is_empty() { union = self.probe_cli_help_efforts("codex"); }
                if !union.is_empty() { effs.insert("*".into(), union); }
            }
            "claude" => {
                let settings = self.provider_dir(provider, "CLAUDE_CONFIG_DIR").join("settings.json");
                if let Some(v) = std::fs::read_to_string(settings).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                    if let Some(model) = v["model"].as_str() { push_unique(&mut out, model.trim()); }
                    for model in v["availableModels"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        push_unique(&mut out, model.trim());
                    }
                }
                let cli_eff = self.probe_cli_help_efforts("claude");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            _ => {}
        }
        // A live catalog takes precedence over offline fixtures. Claude's
        // portable alias follows the installed CLI's recommended Sonnet release.
        if self.is_stub() {
            for m in static_raw_models(provider) { push_unique(&mut out, m); }
        } else if out.is_empty() {
            match provider {
                "codex" => out.push(PLANNER_MODEL.0.into()),
                "claude" => out.push("sonnet".into()),
                _ => {}
            }
        }
        self.cache_provider_catalog(provider, out, effs)
    }

    fn cache_provider_catalog(&self, provider: &str, out: Vec<String>, mut effs: HashMap<String, Vec<String>>) -> (Vec<String>, HashMap<String, Vec<String>>) {
        if provider == "antigravity" {
            for m in &out {
                let base = strip_effort_suffix(m);
                if base != m { push_unique(effs.entry(base.to_string()).or_default(), m[base.len() + 1..].to_ascii_lowercase()); }
            }
            for v in effs.values_mut() { sort_efforts(v); }
            if !effs.contains_key("*") {
                let mut all: Vec<String> = effs.values().flatten().cloned().collect();
                sort_efforts(&mut all);
                if !all.is_empty() { effs.insert("*".into(), all); }
            }
        }
        self.model_cache.lock().unwrap().insert(provider.to_string(), (Instant::now(), out.clone(), effs.clone()));
        (out, effs)
    }

    pub fn raw_provider_models(&self, provider: &str) -> Vec<String> { self.load_provider_catalog(provider).0 }
    pub(crate) fn catalog_default(&self, provider: &str) -> Result<(String, String), String> {
        let (_, effort) = provider_default(provider).ok_or("Unknown model provider.")?;
        automatic_model(provider, &self.raw_provider_models(provider), effort)
    }
    #[cfg(test)]
    pub(crate) fn seed_agy_models(&self, slugs: &[&str]) {
        let models = slugs.iter().map(|s| (*s).to_owned()).collect();
        self.cache_provider_catalog("antigravity", models, HashMap::new());
    }
    pub fn provider_models(&self, provider: &str) -> Vec<String> { display_models(provider, &self.raw_provider_models(provider)) }
    pub fn provider_efforts(&self, provider: &str) -> HashMap<String, Vec<String>> { self.load_provider_catalog(provider).1 }
    pub fn all_provider_efforts(&self) -> HashMap<String, HashMap<String, Vec<String>>> {
        ["codex", "claude", "antigravity"].into_iter().map(|p| (p.to_string(), self.provider_efforts(p))).collect()
    }
    pub fn efforts_for(&self, provider: &str, model: &str) -> Vec<String> {
        let map = self.provider_efforts(provider);
        let key = if provider == "antigravity" { strip_effort_suffix(model) } else { model };
        map.get(key).or_else(|| map.get("*")).cloned().unwrap_or_default()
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
    pub(super) fn engine_id(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => "claude",
            Engine::Antigravity { .. } => "antigravity",
            Engine::Codex { .. } => "codex",
        }
    }
    pub(super) fn worker_kind_for(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => CLAUDE_AGENT,
            Engine::Antigravity { .. } => AGY_AGENT,
            Engine::Codex { .. } => "codex",
        }
    }
    pub fn default_for_engine(e: &Engine) -> (&'static str, &'static str) {
        match e {
            Engine::Claude { .. } => CLAUDE_PLANNER,
            Engine::Antigravity { .. } => AGY_PLANNER,
            Engine::Codex { .. } => PLANNER_MODEL,
        }
    }
    pub(super) fn mk_engine(state: &Path, id: &str, bin: &Path) -> Engine {
        let (cmd, env) = (bin.to_string_lossy().into(), crate::setup::engine_env(state, id));
        match id {
            "claude" => Engine::Claude { cmd, env },
            "antigravity" => Engine::Antigravity { cmd, env },
            _ => Engine::Codex { cmd, env },
        }
    }
    pub(crate) fn resolve_worker_selection(&self, eng: &Engine, raw_model: &str, raw_effort: &str) -> Result<(String, String), String> {
        let (_, def_e) = Self::default_for_engine(eng);
        let mut effort = normalize_effort(eng, raw_effort, def_e);
        let (prov, raw) = (Self::engine_id(eng), raw_model.trim());
        let model = if raw.is_empty() {
            let selection = automatic_model(prov, &self.raw_provider_models(prov), &effort)?;
            if prov == "antigravity" { return Ok(selection); }
            selection.0
        } else {
            raw.to_owned()
        };
        if prov == "antigravity" && matches!(raw_effort, "" | "default") && !agy_needs_effort_flag(&model) {
            let actual = agy_effort(&model, &effort);
            return Ok((model, actual));
        }
        let allowed = self.efforts_for(prov, &model);
        if !allowed.is_empty() && !allowed.iter().any(|x| x == &effort) {
            let want = EFFORT_ORDER.iter().position(|&k| k == effort.as_str()).unwrap_or(3);
            effort = allowed.iter().min_by_key(|a| EFFORT_ORDER.iter().position(|&k| k == a.as_str()).unwrap_or(3).abs_diff(want)).cloned().unwrap_or(effort);
        }
        if matches!(eng, Engine::Antigravity { .. }) {
            let resolved = resolve_agy_model(&self.raw_provider_models("antigravity"), strip_effort_suffix(&model), &effort)
                .unwrap_or(model);
            let actual = agy_effort(&resolved, &effort);
            return Ok((resolved, actual));
        }
        Ok((model, effort))
    }
    pub(crate) fn fallback_provider(&self, exclude: &str) -> Option<&'static str> {
        if self.is_stub() { return None; }
        let skip = crate::setup::normalize_engine(exclude).unwrap_or(exclude);
        let def = crate::setup::engine(&self.state);
        let mut order = Vec::with_capacity(4);
        if let Some(d) = crate::setup::normalize_engine(&def) { order.push(d); }
        for p in ["antigravity", "claude", "codex"] { if !order.contains(&p) { order.push(p); } }
        order.into_iter().find(|&p| p != skip && crate::setup::find_bin(&self.state, p).is_some() && crate::setup::probe_account(&self.state, p).1)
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

    pub fn project_dir(&self, slug: &str) -> Result<PathBuf, String> {
        let clean = slug.trim();
        if clean.is_empty() || clean.contains("..") || clean.contains('/') || clean.contains('\\') {
            return Err("Give a valid project slug.".into());
        }
        Ok(self.state.join("work").join(clean))
    }

    pub(super) fn cwd(&self, task: &Value) -> PathBuf {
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

    pub(super) fn kill_running(&self, agent: i64) {
        if let Some(slot) = self.running.lock().unwrap().remove(&agent) {
            if let Some(mut child) = slot.lock().unwrap().take() {
                child.kill().ok();
                child.wait().ok();
            }
        }
    }

    // --- Locks & Tool Dispatch ---

    pub fn take_lock(&self, name: &str, agent: i64) -> Result<(), String> {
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

    pub fn lock_files(&self, files: &[String], agent: i64) -> Result<Value, String> {
        let root_norm = self.repo.as_ref().map(|r| hive_protocol::normalize_rel_path(&r.to_string_lossy())).unwrap_or_default();
        let root_pre = (!root_norm.is_empty()).then(|| format!("{root_norm}/"));
        let mut files: Vec<String> = files
            .iter()
            .map(|f| {
                let n = hive_protocol::normalize_rel_path(f);
                root_pre.as_deref().and_then(|p| n.strip_prefix(p)).unwrap_or(&n).to_string()
            })
            .filter(|f| !f.is_empty())
            .collect();
        files.sort();
        files.dedup();
        if files.is_empty() {
            return Err("Name the files to lock.".into());
        }
        let mut locks = self.locks.lock().unwrap();
        if let Some((f, h)) = files
            .iter()
            .find_map(|f| locks.get(&format!("file {f}")).filter(|h| h.0 != agent).map(|h| (f.clone(), h.0)))
        {
            return Err(format!("{f} is locked by agent {h}; wait or handoff."));
        }
        let t = now();
        for f in &files {
            locks.insert(format!("file {f}"), (agent, t));
        }
        drop(locks);
        self.bump();
        Ok(json!(format!("Locked {}. No other worker can lock them until your turn ends.", files.join(", "))))
    }

    pub fn release_all(self: &Arc<Self>, agent: i64) {
        crate::ops::expire_takeover_approvals(self, agent);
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
