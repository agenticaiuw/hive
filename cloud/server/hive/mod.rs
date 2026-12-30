//! Hive's brain: task scheduling, unified Codex/Claude subprocess runner, HTTP MCP server, and orchestrator planner.

mod browser_tabs;
mod bug_class;
mod gates;
mod outcome_gate;
mod parking;
pub mod model_routing;
pub mod planner;
pub mod project_lead;
pub mod session_naming;
pub mod router;
pub mod runner;
pub(crate) mod scheduler;
mod scheduler_dispatch;
mod scheduler_lifecycle;
mod subagent_parity;
pub(crate) use scheduler_lifecycle::SubagentPoolCounts;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
#[cfg(test)]
mod tests_failover;
#[cfg(test)]
mod tests_parking;
pub mod tool_schema;
pub use tool_schema as tools_schema;
mod model_catalog;
pub use model_catalog::*;
mod runner_fence;
mod tool_helpers;
mod tools;
mod tool_one_way;
mod verifier;
pub mod warm_pool;

use crate::{args, db::{now, Db}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunnerOwner {
    #[default]
    Native,
    External,
}

#[derive(Default, Clone, Debug)]
pub(super) struct TurnEvidence {
    pub(super) runner_epoch: u64,
    pub(super) runner_owner: RunnerOwner,
    pub(super) last_failed: Option<String>,
    pub(super) edited: bool,
    pub(super) ever_edited: bool,
    pub(super) edited_files: HashSet<String>,
    pub(super) had_baseline_diff: bool,
    pub(super) gate_rejections: u8,
    pub(super) last_gate_tag: String,
    pub(super) verifier_done: bool,
    pub(super) acceptance_verified: bool,
    pub(super) root_adopted: bool,
    pub(super) base_head: Option<String>,
    pub(super) protected_baseline: Option<HashMap<String, Option<String>>>,
    pub(super) needs_add_task: Option<String>,
    pub(super) seen_jit_rules: HashSet<i64>,
    pub(super) seen_rationale_paths: HashSet<String>,
    pub(super) pending_follows_up: i64,
    pub(super) turn_started_at: i64,
    pub(super) created_approvals: Vec<String>,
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
type UiElementsCache = HashMap<String, (String, String, HashMap<i64, (String, String)>)>;
type DiskModelCatalog = (i64, Vec<String>, HashMap<String, Vec<String>>);

#[derive(Default, Clone, Debug)]
pub(crate) struct CoordinatorMeta { pub(crate) kind: String, pub(crate) watcher_only: bool, pub(crate) aliases: HashSet<String> }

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
    state_ver: AtomicU64,
    pub(crate) mcp: Mutex<HashMap<String, (i64, u64)>>,
    pub(crate) runner_epoch: Mutex<HashMap<i64, u64>>,
    pub moved_to: Mutex<Option<String>>,
    model_cache: Arc<Mutex<HashMap<String, ModelCatalog>>>,
    catalog_refreshing: Arc<Mutex<HashSet<String>>>,
    catalog_disk_lock: Arc<Mutex<()>>,
    pub(super) call_loops: Mutex<HashMap<i64, Vec<(String, bool)>>>,
    pub(super) ui_elements: Mutex<UiElementsCache>,
    pub(super) agent_tabs: Mutex<HashMap<i64, Vec<browser_tabs::TrackedAgentTab>>>,
    pub(crate) token_cache: Mutex<TokenCache>,
    pub(crate) hive_rules_cache: Mutex<HashMap<PathBuf, (u128, Vec<Value>)>>,
    pub(crate) rule_refs_cache: Mutex<HashMap<RuleRefsKey, RuleRefsPair>>,
    pub(crate) sent_ids: Mutex<HashMap<String, (Instant, Value)>>,
    pub(crate) external_active: Mutex<HashMap<i64, i64>>,
    pub(crate) coordinator_leases: Mutex<HashMap<i64, (String, bool, i64)>>,
    pub(crate) coordinator_meta: Mutex<HashMap<i64, CoordinatorMeta>>,
    pub(crate) external_wake_inflight: Mutex<HashSet<i64>>,
    pub(crate) last_cli_wake_msgs: Mutex<HashMap<i64, (i64, Vec<i64>)>>,
    pub(super) tool_task_affinity: Mutex<HashMap<String, (i64, i64)>>,
    pub(crate) vitals: Mutex<crate::vitals::VitalsCache>,
    pub(crate) warm_pool: warm_pool::WarmWorkerPool,
}

pub(crate) const PLANNER_MODEL: (&str, &str) = ("gpt-6.1-sol", "medium");
pub(crate) const CLAUDE_PLANNER: (&str, &str) = ("claude-sonnet-5-5", "medium");
pub(crate) const AGY_PLANNER: (&str, &str) = ("gemini-4-neon-medium", "medium");
pub(super) const CLAUDE_AGENT: &str = "claude-agent";
pub(super) const AGY_AGENT: &str = "agy";
pub(super) const STALL_MS: i64 = 25 * 60_000;
pub(super) const MAX_STALL_CHECKS: u8 = 2;
pub(crate) const PHONE_ID: &str = "phone-iphone";
#[cfg(test)]
pub(crate) static PHONE_TEST_GUARD: Mutex<()> = Mutex::new(());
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
        "type": "object", "additionalProperties": false, "required": ["done", "reply", "outcome", "why", "need"],
        "properties": {
            "done": { "type": "boolean", "description": "True ONLY after every requested observable deliverable has already happened, been delivered/rendered, and been verified." },
            "reply": st("Concise 1-line pointer or empty string — NEVER repeat answers already saved in end_tasks or end_turn.outcome."),
            "outcome": st("Concrete verified deliverable for a single-task session, OR a <=12-word wrap-up when answers were already saved in checklist tasks via end_tasks (never copy checklist answers here)."), "why": st("Concise reason you stopped."), "need": st("Concise 1-sentence question/action needed from owner.")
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
        let warm_pool = warm_pool::WarmWorkerPool::new(state.clone());
        let hive = Arc::new(Hive {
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
            state_ver: AtomicU64::new(0),
            mcp: Mutex::new(HashMap::new()),
            runner_epoch: Mutex::new(HashMap::new()),
            moved_to: Mutex::new(None),
            model_cache: Arc::new(Mutex::new(HashMap::new())),
            catalog_refreshing: Arc::new(Mutex::new(HashSet::new())),
            catalog_disk_lock: Arc::new(Mutex::new(())),
            call_loops: Mutex::new(HashMap::new()),
            ui_elements: Mutex::new(HashMap::new()),
            agent_tabs: Mutex::new(HashMap::new()),
            token_cache: Mutex::new(TokenCache { rev: u64::MAX, ..Default::default() }),
            hive_rules_cache: Mutex::new(HashMap::new()),
            rule_refs_cache: Mutex::new(HashMap::new()),
            sent_ids: Mutex::new(HashMap::new()),
            external_active: Mutex::new(HashMap::new()),
            coordinator_leases: Mutex::new(HashMap::new()),
            coordinator_meta: Mutex::new(HashMap::new()),
            external_wake_inflight: Mutex::new(HashSet::new()),
            last_cli_wake_msgs: Mutex::new(HashMap::new()),
            tool_task_affinity: Mutex::new(HashMap::new()),
            vitals: Mutex::new(crate::vitals::VitalsCache::default()),
            warm_pool,
        });
        crate::db::builtin_apps::seed_builtin_apps(&hive);
        hive.hydrate_agent_tabs();
        project_lead::dedupe_projects(&hive);
        project_lead::merge_duplicate_session_agents(&hive);
        let weak = Arc::downgrade(&hive);
        hive_phone::on_change(move |live| {
            let Some(h) = weak.upgrade() else { return false };
            if live {
                h.db.run("update nodes set seen=? where id=?", args!(now(), PHONE_ID));
            }
            h.bump();
            true
        });
        hive
    }

    pub fn cleanup_ephemeral_state_dir(&self) -> usize {
        let cutoff = Duration::from_secs(3600);
        let active: HashSet<String> = self.mcp.lock().unwrap().keys().cloned().collect();
        let mut n = 0usize;
        for e in std::fs::read_dir(&self.state).into_iter().flatten().flatten() {
            let nm = e.file_name().to_string_lossy().into_owned();
            if nm == "agy-home-pool" || nm == "warm-schemas" { continue; }
            if !e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d >= cutoff) { continue; }
            if nm.strip_prefix("agy-home-").is_some_and(|t| !active.contains(t)) { if std::fs::remove_dir_all(e.path()).is_ok() { n += 1; } }
            else if (nm.starts_with("end-schema-") || nm.starts_with("plan-schema-")) && nm.ends_with(".json") && std::fs::remove_file(e.path()).is_ok() { n += 1; }
        }
        n + self.warm_pool.cleanup_orphaned_slots()
    }

    pub fn dedup_sent_get(&self, key: &str) -> Option<Value> {
        let k = key.trim();
        if k.is_empty() { return None; }
        let mut g = self.sent_ids.lock().unwrap();
        let ttl = Duration::from_secs(600);
        g.retain(|_, (at, _)| at.elapsed() < ttl);
        g.get(k).map(|(_, v)| v.clone())
    }

    pub fn dedup_sent_put(&self, key: &str, val: Value) {
        let k = key.trim();
        if k.is_empty() || k.len() > 160 { return; }
        let mut g = self.sent_ids.lock().unwrap();
        let ttl = Duration::from_secs(600);
        g.retain(|_, (at, _)| at.elapsed() < ttl);
        if g.len() >= 512 { g.clear(); }
        g.insert(k.to_string(), (Instant::now(), val));
    }

    pub fn state_ver(&self) -> u64 {
        self.state_ver.load(Ordering::Acquire)
    }

    pub(super) fn is_stub(&self) -> bool {
        matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty())
            && self.local.is_empty()
    }

    pub(crate) fn test_engine_isolated() -> bool {
        ["HIVE_TEST_SELF_VERIFIER", "HIVE_TEST_ISOLATE_ENGINE"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false")))
    }

    fn probe_cli_help_efforts_in(state: &Path, is_stub: bool, provider: &str) -> Vec<String> {
        if is_stub { return vec![]; }
        let Some(bin) = crate::setup::find_bin(state, provider) else { return vec![] };
        if (cfg!(test) || Self::test_engine_isolated()) && !bin.starts_with(state) { return vec![]; }
        let Ok(out) = Command::new(bin).arg("--help").env("BROWSER", "/usr/bin/false").envs(crate::setup::engine_env(state, provider)).output() else { return vec![] };
        parse_help_efforts(&format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    // Read the same profile the subprocess uses, including on Windows.
    fn provider_dir_in(state: &Path, is_stub: bool, provider: &str, variable: &str) -> PathBuf {
        if is_stub || cfg!(test) || Self::test_engine_isolated() {
            return state.join(provider);
        }
        crate::setup::engine_env(state, provider).into_iter()
            .find(|(key, _)| key == variable).map(|(_, value)| PathBuf::from(value))
            .or_else(|| std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| crate::setup::home().join(format!(".{provider}")))
    }

    fn read_disk_catalog(state: &Path, provider: &str) -> Option<DiskModelCatalog> {
        let root: Value = serde_json::from_str(&std::fs::read_to_string(state.join("provider-catalog-cache.json")).ok()?).ok()?;
        let e = root.get(provider)?;
        let models: Vec<String> = e["models"].as_array()?.iter().filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(String::from)).collect();
        if models.is_empty() { return None; }
        let effs = e["efforts"].as_object().into_iter().flatten().filter_map(|(k, v)| {
            let vals: Vec<String> = v.as_array()?.iter().filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(String::from)).collect();
            (!vals.is_empty()).then(|| (k.clone(), vals))
        }).collect();
        Some((e["updated_ms"].as_i64().unwrap_or(0), models, effs))
    }

    fn update_disk_catalog(state: &Path, lock: &Mutex<()>, provider: &str, entry: Option<(&[String], &HashMap<String, Vec<String>>)>) {
        let _g = lock.lock().unwrap();
        let path = state.join("provider-catalog-cache.json");
        let mut root: Value = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        match entry {
            Some((m, e)) if !m.is_empty() => root[provider] = json!({"updated_ms": now(), "models": m, "efforts": e}),
            None if root.as_object_mut().is_some_and(|m| m.remove(provider).is_some()) => {}
            _ => return,
        }
        let tmp = state.join(format!("provider-catalog-cache.{}.tmp", crate::api::random(8)));
        if std::fs::write(&tmp, root.to_string()).is_ok() && std::fs::rename(&tmp, &path).is_err() { let _ = std::fs::remove_file(&tmp); }
    }

    fn probe_provider_catalog_live(state: &Path, is_stub: bool, provider: &str) -> (Vec<String>, HashMap<String, Vec<String>>) {
        let (mut out, mut effs): (Vec<String>, HashMap<String, Vec<String>>) = (Vec::new(), HashMap::new());
        match provider {
            "antigravity" => {
                if !is_stub {
                    if let Some(bin) = crate::setup::find_bin(state, "antigravity") {
                        let isolated = cfg!(test) || Self::test_engine_isolated();
                        if !isolated || bin.starts_with(state) {
                            let env = crate::setup::engine_env(state, "antigravity");
                            let signed_in = isolated || Command::new(&bin).args(["login", "--status"]).envs(env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
                            if signed_in { out = discover_agy_models(Command::new(&bin).envs(env)); }
                        }
                    }
                }
                let cli_eff = Self::probe_cli_help_efforts_in(state, is_stub, "antigravity");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            "codex" => {
                if let Ok(text) = std::fs::read_to_string(Self::provider_dir_in(state, is_stub, provider, "CODEX_HOME").join("models_cache.json")) {
                    out = parse_codex_models(&text); effs = parse_codex_model_efforts(&text);
                }
                let mut union: Vec<String> = effs.values().flatten().cloned().collect(); sort_efforts(&mut union);
                if union.is_empty() { union = Self::probe_cli_help_efforts_in(state, is_stub, "codex"); }
                if !union.is_empty() { effs.insert("*".into(), union); }
            }
            "claude" => {
                if let Some(v) = std::fs::read_to_string(Self::provider_dir_in(state, is_stub, provider, "CLAUDE_CONFIG_DIR").join("settings.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                    if let Some(m) = v["model"].as_str() { push_unique(&mut out, m.trim()); }
                    for m in v["availableModels"].as_array().into_iter().flatten().filter_map(Value::as_str) { push_unique(&mut out, m.trim()); }
                }
                let cli_eff = Self::probe_cli_help_efforts_in(state, is_stub, "claude");
                if !cli_eff.is_empty() { effs.insert("*".into(), cli_eff); }
            }
            _ => {}
        }
        if is_stub { for m in static_raw_models(provider) { push_unique(&mut out, m); } }
        else if out.is_empty() { match provider { "codex" => out.push(PLANNER_MODEL.0.into()), "claude" => out.push("sonnet".into()), _ => {} } }
        (out, effs)
    }

    fn normalize_and_cache_catalog(cache: &Mutex<HashMap<String, ModelCatalog>>, provider: &str, out: Vec<String>, mut effs: HashMap<String, Vec<String>>) -> (Vec<String>, HashMap<String, Vec<String>>) {
        if provider == "antigravity" {
            for m in &out { let base = strip_effort_suffix(m); if base != m { push_unique(effs.entry(base.to_string()).or_default(), m[base.len() + 1..].to_ascii_lowercase()); } }
            for v in effs.values_mut() { sort_efforts(v); }
            if !effs.contains_key("*") { let mut all: Vec<String> = effs.values().flatten().cloned().collect(); sort_efforts(&mut all); if !all.is_empty() { effs.insert("*".into(), all); } }
        }
        cache.lock().unwrap().insert(provider.to_string(), (Instant::now(), out.clone(), effs.clone()));
        (out, effs)
    }

    pub(crate) fn invalidate_model_catalog(&self, provider: &str) {
        self.model_cache.lock().unwrap().remove(provider);
        Self::update_disk_catalog(&self.state, &self.catalog_disk_lock, provider, None);
    }

    fn load_provider_catalog(&self, provider: &str) -> (Vec<String>, HashMap<String, Vec<String>>) {
        let had_ram = {
            let g = self.model_cache.lock().unwrap();
            match g.get(provider) {
                Some((at, list, effs)) if at.elapsed() < MODEL_CACHE_TTL => return (list.clone(), effs.clone()),
                Some(_) => true,
                None => false,
            }
        };
        let is_stub = self.is_stub();
        if !is_stub && !had_ram {
            if let Some((updated_ms, models, effs)) = Self::read_disk_catalog(&self.state, provider) {
                let cached = Self::normalize_and_cache_catalog(&self.model_cache, provider, models, effs);
                if now().saturating_sub(updated_ms) >= MODEL_CACHE_TTL.as_millis() as i64 && self.catalog_refreshing.lock().unwrap().insert(provider.to_string()) {
                    let (st, p, cache, refr, lk) = (self.state.clone(), provider.to_string(), self.model_cache.clone(), self.catalog_refreshing.clone(), self.catalog_disk_lock.clone());
                    std::thread::spawn(move || {
                        let (o, e) = Self::probe_provider_catalog_live(&st, false, &p);
                        if !o.is_empty() { let (no, ne) = Self::normalize_and_cache_catalog(&cache, &p, o, e); Self::update_disk_catalog(&st, &lk, &p, Some((&no, &ne))); }
                        refr.lock().unwrap().remove(&p);
                    });
                }
                return cached;
            }
        }
        let (out, effs) = Self::probe_provider_catalog_live(&self.state, is_stub, provider);
        let res = Self::normalize_and_cache_catalog(&self.model_cache, provider, out, effs);
        if !is_stub && !res.0.is_empty() { Self::update_disk_catalog(&self.state, &self.catalog_disk_lock, provider, Some((&res.0, &res.1))); }
        res
    }

    pub fn raw_provider_models(&self, provider: &str) -> Vec<String> { self.load_provider_catalog(provider).0 }
    pub(crate) fn catalog_default(&self, provider: &str) -> Result<(String, String), String> {
        let (_, effort) = provider_default(provider).ok_or("Unknown model provider.")?;
        automatic_model(provider, &self.raw_provider_models(provider), effort)
    }
    #[cfg(test)]
    fn cache_provider_catalog(&self, provider: &str, out: Vec<String>, effs: HashMap<String, Vec<String>>) -> (Vec<String>, HashMap<String, Vec<String>>) {
        Self::normalize_and_cache_catalog(&self.model_cache, provider, out, effs)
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
    pub(crate) fn engine_id(e: &Engine) -> &'static str {
        match e {
            Engine::Claude { .. } => "claude",
            Engine::Antigravity { .. } => "antigravity",
            Engine::Codex { .. } => "codex",
        }
    }
    pub(crate) fn worker_kind_for(e: &Engine) -> &'static str {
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
        let (prov, raw) = (Self::engine_id(eng), raw_model.trim());
        let inline_eff = if matches!(raw_effort.trim(), "" | "default") { model_routing::extract_inline_effort(raw) } else { None };
        let mut effort = normalize_effort(eng, inline_eff.unwrap_or(raw_effort), def_e);
        let catalog = self.raw_provider_models(prov);
        let model = if raw.is_empty() {
            let selection = automatic_model(prov, &catalog, &effort)?;
            if prov == "antigravity" { return Ok(selection); }
            selection.0
        } else {
            model_routing::match_catalog_model(prov, &catalog, raw, &effort).unwrap_or_else(|| raw.to_owned())
        };
        if prov == "antigravity" && matches!(raw_effort.trim(), "" | "default") && !agy_needs_effort_flag(&model) {
            let actual = agy_effort(&model, &effort);
            return Ok((model, actual));
        }
        let allowed = self.efforts_for(prov, &model);
        if !allowed.is_empty() && !allowed.iter().any(|x| x == &effort) {
            let want = EFFORT_ORDER.iter().position(|&k| k == effort.as_str()).unwrap_or(3);
            effort = allowed.iter().min_by_key(|a| EFFORT_ORDER.iter().position(|&k| k == a.as_str()).unwrap_or(3).abs_diff(want)).cloned().unwrap_or(effort);
        }
        if matches!(eng, Engine::Antigravity { .. }) {
            let resolved = model_routing::match_catalog_model(prov, &catalog, &model, &effort)
                .or_else(|| resolve_agy_model(&catalog, strip_effort_suffix(&model), &effort))
                .unwrap_or(model);
            let actual = agy_effort(&resolved, &effort);
            return Ok((resolved, actual));
        }
        Ok((model, effort))
    }
    pub(crate) fn fallback_provider(&self, exclude: &str) -> Option<&'static str> { self.fallback_provider_with(exclude, Self::test_engine_isolated()) }
    fn fallback_provider_with(&self, exclude: &str, isolated: bool) -> Option<&'static str> {
        if self.is_stub() || isolated { return None; }
        let skip = crate::setup::normalize_engine(exclude).unwrap_or(exclude);
        let def = crate::setup::engine(&self.state);
        let mut order = Vec::with_capacity(4);
        if let Some(d) = crate::setup::normalize_engine(&def) { order.push(d); }
        for p in ["antigravity", "claude", "codex"] { if !order.contains(&p) { order.push(p); } }
        order.into_iter().find(|&p| p != skip && crate::setup::find_bin(&self.state, p).is_some() && crate::setup::probe_account(&self.state, p).1)
    }
    pub fn resolve_engine(&self, requested: &str) -> Result<Engine, String> { self.resolve_engine_with(requested, Self::test_engine_isolated()) }
    fn resolve_engine_with(&self, requested: &str, isolated: bool) -> Result<Engine, String> {
        let req = requested.trim();
        let target = if req.is_empty() || req.eq_ignore_ascii_case("auto") {
            if !isolated && self.state.join("engine").is_file() {
                let def = crate::setup::engine(&self.state);
                if def != self.engine_name() {
                    if let Some(bin) = crate::setup::find_bin(&self.state, &def) {
                        if crate::setup::probe_account_swr(&self.state, &def).1 {
                            return Ok(Self::mk_engine(&self.state, &def, &bin));
                        }
                    }
                }
            }
            return Ok(self.engine.clone());
        } else {
            crate::setup::normalize_engine(req)
                .ok_or_else(|| format!("Unknown AI provider '{req}' (use codex|claude|antigravity)."))?
        };
        if isolated {
            if target == self.engine_name() { return Ok(self.engine.clone()); }
            let strict = std::env::var_os("HIVE_TEST_ISOLATE_ENGINE").is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
            let local_bin = crate::setup::exe(&self.state.join("bin"), if target == "antigravity" { "agy" } else { target });
            if !strict && local_bin.is_file() { return Ok(Self::mk_engine(&self.state, target, &local_bin)); }
            return Err("real system CLI disabled in test mode".into());
        }
        let use_self = matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty());
        if target == self.engine_name() && use_self { return Ok(self.engine.clone()); }
        let bin = crate::setup::find_bin(&self.state, target)
            .ok_or_else(|| format!("{} is not installed on this Hive Server.", crate::setup::label(target)))?;
        if !crate::setup::probe_account_swr(&self.state, target).1 {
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
        self.state_ver.fetch_add(1, Ordering::Release);
        *self.changed.0.lock().unwrap() += 1;
        self.changed.1.notify_all();
    }

    pub fn bump_quiet(&self) {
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

    fn device_tool_domain(tool: &str) -> Option<&'static str> { ["mac_", "browser_", "phone_", "windows_"].into_iter().find(|p| tool.starts_with(p)).map(|p| p.trim_end_matches('_')) }
    pub(crate) fn note_device_task_hint(&self, session: &str, tool: &str, tid: i64) { if tid > 0 && !tool.trim().is_empty() { if let Some((aid, _)) = crate::ops::resolve_session_agent(self, if session.trim().is_empty() { "external:mcp" } else { session.trim() }) { let (mut g, ts) = (self.tool_task_affinity.lock().unwrap(), now()); if g.len() > 256 { g.retain(|_, (_, at)| ts.saturating_sub(*at) <= 300_000); } g.insert(format!("hint:{aid}:{}", tool.trim()), (tid, ts)); } } }
    fn match_tokens(text: &str) -> HashSet<String> {
        let (stop, tld, mut out) = (|w: &str| matches!(w, "the"|"and"|"for"|"with"|"from"|"that"|"this"|"into"|"your"|"have"|"will"|"are"|"was"|"were"|"been"|"not"|"all"|"but"|"can"|"our"|"his"|"her"|"its"|"out"|"now"|"new"|"one"|"two"|"use"|"using"|"via"|"per"|"after"|"before"|"when"|"where"|"what"|"why"|"how"|"make"|"run"|"get"|"set"|"add"|"check"|"fix"|"open"|"read"|"list"|"true"|"false"|"null"|"none"|"action"|"args"|"tool"|"task"|"tasks"|"session"|"agent"|"subagent"|"working"|"done"|"status"|"error"|"output"|"input"|"text"|"json"|"data"|"file"|"files"|"path"|"code"|"work"|"engineer"|"helper"|"worker"|"please"|"should"|"must"|"only"|"also"|"just"|"then"|"than"|"over"|"onto"|"about"), |x: &str| matches!(x, "com"|"org"|"net"|"io"|"dev"|"app"|"ai"|"co"|"edu"|"gov"|"me"|"gg"|"xyz"|"site"|"cloud"), HashSet::new());
        let push = |out: &mut HashSet<String>, raw: &str| { let low = raw.to_ascii_lowercase(); if low.chars().count() < 2 || stop(&low) { return; } out.insert(low.clone()); if low.len() >= 4 && low.ends_with('s') && !low.ends_with("ss") && !low.ends_with("us") && !low.ends_with("is") { let st = &low[..low.len() - 1]; if st.len() >= 2 && !stop(st) { out.insert(st.into()); } } };
        let push_id = |out: &mut HashSet<String>, piece: &str| { push(out, piece); let (ch, mut st): (Vec<char>, _) = (piece.chars().collect(), 0); for i in 1..ch.len() { if (ch[i-1].is_ascii_lowercase() && ch[i].is_ascii_uppercase()) || (ch[i-1].is_ascii_uppercase() && ch[i].is_ascii_uppercase() && ch.get(i+1).is_some_and(|c| c.is_ascii_lowercase())) { push(out, &ch[st..i].iter().collect::<String>()); st = i; } } if st > 0 { push(out, &ch[st..].iter().collect::<String>()); } };
        for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<'|'>'|'('|')'|'['|']'|'{'|'}'|'"'|'\''|','|';')) {
            let span = raw.trim_matches(|c: char| matches!(c, '.'|':'|'!'|'?'|'`')); if span.is_empty() { continue; }
            let rest = span.strip_prefix("https://").or_else(|| span.strip_prefix("http://")).unwrap_or(span); let (is_url, (hp, pp)) = (rest.len() != span.len(), if rest.len() != span.len() { rest.split_once('/').unwrap_or((rest, "")) } else { (span, "") }); let host = hp.split(['?','#',':']).next().unwrap_or(hp).to_ascii_lowercase(); let ls: Vec<&str> = host.split('.').collect();
            if (is_url || (!span.contains('/') && ls.len() >= 3)) && ls.len() >= 2 && ls.last().is_some_and(|x| tld(x)) && ls.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) { out.insert(host.clone()); for p in ls[0].split('-').chain(pp.split(|c: char| !c.is_alphanumeric())) { if !p.is_empty() { push_id(&mut out, p); } } } else { for p in span.split(|c: char| !c.is_alphanumeric()) { push_id(&mut out, p); } }
        }
        out
    }
    fn best_matching_active_task(tasks: &[Value], primary: &str, secondary: &str) -> Option<i64> {
        let valid: Vec<i64> = tasks.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
        let find_ref = |txt: &str| { let (bs, mut f, mut i) = (txt.as_bytes(), Vec::new(), 0); while i < bs.len() { if bs[i] == b'#' && (i == 0 || !bs[i-1].is_ascii_alphanumeric()) { let mut e = i + 1; while e < bs.len() && bs[e].is_ascii_digit() { e += 1; } if let Ok(id) = txt[i+1..e].parse::<i64>() { if valid.contains(&id) && !f.contains(&id) { f.push(id); } } i = e; } else { i += 1; } } (f.len() == 1).then(|| f[0]) };
        if valid.len() < 2 { return None; } else if let Some(id) = find_ref(primary).or_else(|| find_ref(secondary)) { return Some(id); }
        let (p_toks, mut df) = (Self::match_tokens(primary), HashMap::<String, usize>::new()); let s_toks: HashSet<String> = Self::match_tokens(secondary).into_iter().filter(|t| !p_toks.contains(t)).collect();
        let docs: Vec<_> = tasks.iter().filter_map(|t| { let id = t["id"].as_i64().filter(|&n| n > 0)?; let rk = match s(&t["status"]).as_str() { "working" => 2u8, "needs" => 1, _ => 0 }; let tt = Self::match_tokens(&s(&t["title"])); let qt: HashSet<String> = Self::match_tokens(&s(&t["quote"])).into_iter().filter(|w| !tt.contains(w)).collect(); for w in tt.iter().chain(qt.iter()) { *df.entry(w.clone()).or_insert(0) += 1; } Some((id, rk, tt, qt)) }).collect();
        let n = docs.len(); if (p_toks.is_empty() && s_toks.is_empty()) || n < 2 { return None; }
        docs.iter().filter_map(|(id, rk, tt, qt)| { let mut sc = 0usize; for (toks, qw) in [(&p_toks, 2usize), (&s_toks, 1usize)] { for w in toks { let tw = if tt.contains(w) { 2 } else if qt.contains(w) { 1 } else { 0 }; let d = df.get(w).copied().unwrap_or(n); if tw > 0 && d < n { sc += qw * tw * ((n * 100) / d + w.len().min(12) * 5); } } } (sc > 0).then_some((sc, *rk, *id)) }).max_by_key(|(sc, rk, _)| (*sc, *rk)).map(|(_, _, id)| id)
    }
    fn resolve_log_task(&self, agent: i64, default_task: i64, who: &str, text: &str) -> i64 {
        let Ok(Some(v)) = (agent > 0 && matches!(who, "tool-item" | "image")).then(|| serde_json::from_str::<Value>(text)).transpose() else { return default_task };
        let active = self.db.all("select id, title, coalesce(quote,'') as quote, status from tasks where agent_id=? and status in ('working','open','needs') order by case status when 'working' then 0 when 'needs' then 1 else 2 end, id desc", args!(agent)); if active.len() < 2 { return default_task; }
        let (is_act, tool, dom, ts) = (|tid: i64| tid > 0 && active.iter().any(|r| r["id"].as_i64() == Some(tid)), s(&v["tool"]), Self::device_tool_domain(&s(&v["tool"])), now());
        let dom_hit = || dom.and_then(|d| self.tool_task_affinity.lock().unwrap().get(&format!("dom:{agent}:{d}")).copied().filter(|&(tid, at)| ts.saturating_sub(at) <= 300_000 && is_act(tid)).map(|(tid, _)| tid)); if who == "image" { return dom_hit().unwrap_or(default_task); }
        let (call_id, finished, args, is_browser) = (s(&v["id"]), matches!(s(&v["status"]).as_str(), "completed" | "failed" | "done"), &v["arguments"], tool.starts_with("browser_"));
        let tab_id = is_browser.then(|| args["tab"].as_i64().filter(|&n| n > 0).or_else(|| s(&v["output"]).strip_prefix("Tab ").and_then(|r| r.split(':').next()).and_then(|n| n.trim().parse::<i64>().ok()).filter(|&n| n > 0))).flatten();
        let out_head = if finished && matches!(tool.as_str(), "browser_open" | "browser_read" | "browser_screenshot" | "browser_verify") { s(&v["output"]).lines().map(str::trim).filter(|l| !l.is_empty()).take(2).map(|l| short(l, 240)).collect::<Vec<_>>().join(" ") } else { String::new() };
        let save = |tid: i64, pin: bool| {
            let mut g = self.tool_task_affinity.lock().unwrap(); if g.len() > 256 { g.retain(|_, (_, at)| ts.saturating_sub(*at) <= 300_000); }
            if !call_id.is_empty() { let (ck, pk) = (format!("call:{agent}:{call_id}"), format!("pin:{agent}:{call_id}")); if finished { g.remove(&ck); g.remove(&pk); } else { g.insert(ck, (tid, ts)); if pin { g.insert(pk, (tid, ts)); } } }
            if let Some(d) = dom { g.insert(format!("dom:{agent}:{d}"), (tid, ts)); }
            drop(g);
            if let Some(tab) = tab_id.filter(|_| tool != "browser_close") { self.reassign_agent_tab_task(tid, tab); }
        };
        if let Some(tid) = args["task"].as_i64().or_else(|| args["task_id"].as_i64()).filter(|&t| is_act(t)) { save(tid, true); return tid; }
        if !tool.is_empty() { let hit = self.tool_task_affinity.lock().unwrap().remove(&format!("hint:{agent}:{tool}")); if let Some((tid, at)) = hit { if ts.saturating_sub(at) <= 30_000 && is_act(tid) { save(tid, true); return tid; } } }
        let (prev, pinned) = if !call_id.is_empty() { let mut g = self.tool_task_affinity.lock().unwrap(); let (ck, pk) = (format!("call:{agent}:{call_id}"), format!("pin:{agent}:{call_id}")); if finished { (g.remove(&ck), g.remove(&pk).is_some()) } else { (g.get(&ck).copied(), g.contains_key(&pk)) } } else { (None, false) };
        if pinned { if let Some((tid, _)) = prev.filter(|&(t, _)| is_act(t)) { save(tid, true); return tid; } }
        let tool_sec = tool.replace('_', " ");
        if !out_head.is_empty() { if let Some(tid) = Self::best_matching_active_task(&active, &out_head, &tool_sec) { save(tid, false); return tid; } }
        if let Some((tid, _)) = prev.filter(|&(t, _)| is_act(t)) { save(tid, false); return tid; }
        if is_browser { if let Some(tab) = tab_id { let hit = self.agent_tabs.lock().unwrap().iter().find_map(|(&t, tabs)| (is_act(t) && tabs.iter().any(|e| e.tab_id == tab)).then_some(t)); if let Some(tid) = hit { save(tid, false); return tid; } } }
        let primary = args.as_object().map(|m| m.iter().filter(|(k, _)| !matches!(k.as_str(), "action"|"kind"|"browser"|"enter"|"timeout"|"button"|"modifiers"|"format"|"encoding"|"approval_id"|"one_way_door"|"confirmed")).filter_map(|(_, val)| val.as_str().map(str::trim).filter(|sv| !sv.is_empty()).map(|sv| short(sv, 400))).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if let Some(tid) = (!primary.is_empty()).then(|| Self::best_matching_active_task(&active, &primary, &tool_sec)).flatten().or_else(dom_hit).or_else(|| primary.is_empty().then(|| Self::best_matching_active_task(&active, "", &tool_sec)).flatten()) { save(tid, false); return tid; }
        default_task
    }

    pub fn log(&self, agent: i64, task: i64, request: i64, who: &str, text: &str) {
        let task = self.resolve_log_task(agent, task, who, text);
        let t_now = now();
        let body = if matches!(who, "owner" | "agent" | "orchestrator input" | "session input" | "model input") {
            text.to_string()
        } else if who == "tool-item" {
            short(text, 12000)
        } else {
            short(text, 20000)
        };
        let log_id = self.db.run(
            "insert into log(at, agent_id, task_id, request_id, who, text) values(?,?,?,?,?,?)",
            args!(t_now, agent, task, request, who, body),
        );
        if who == "owner" && log_id > 0 {
            let dup_req = request > 0
                && self
                    .db
                    .get("select text from requests where id=?", args!(request))
                    .is_some_and(|r| s(&r["text"]).trim() == body.trim());
            if !dup_req {
                let proj = if task > 0 {
                    self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task)).map(|r| s(&r["p"])).unwrap_or_default()
                } else if request > 0 {
                    self.db.get("select coalesce(project,'') as p from requests where id=?", args!(request)).map(|r| s(&r["p"])).unwrap_or_default()
                } else {
                    String::new()
                };
                crate::db::embeddings::index_owner_log(&self.db, log_id, &proj, &body);
            }
        }
        let noisy = matches!(who, "tool-item" | "thinking" | "command" | "tool result" | "session input" | "model input" | "orchestrator input");
        if agent > 0 && task > 0 && matches!(who, "agent" | "thinking" | "command" | "tool-item" | "files" | "progress") {
            if noisy {
                self.db.run("update tasks set updated=? where id=? and status='working' and coalesce(updated,0)<=?", args!(t_now, task, t_now - 15_000));
            } else {
                self.db.run("update tasks set updated=? where id=? and status='working'", args!(t_now, task));
            }
        }
        if noisy { self.bump_quiet(); } else { self.bump(); }
    }

    pub(crate) fn norm_hash(text: &str) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in text.bytes().filter(|b| b.is_ascii_alphanumeric()).map(|b| b.to_ascii_lowercase()) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        format!("{h:016x}")
    }

    pub fn bg_budget_ok(&self, kind: &str, max_runs_24h: i64) -> bool {
        if max_runs_24h <= 0 { return false; }
        let since = now().saturating_sub(86_400_000);
        let n = match kind {
            "continuous" => self.db.get("select count(*) as n from requests where node='continuous' and at>=?", args!(since)),
            other => self.db.get("select count(*) as n from log where who=? and at>=?", args!(other, since)),
        }.and_then(|r| r["n"].as_i64()).unwrap_or(0);
        n < max_runs_24h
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
            if proj.eq_ignore_ascii_case("hive") {
                if let Some(r) = &self.repo {
                    if r.is_dir() { return r.clone(); }
                }
            }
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
                // Cross-device fallback: Mac path `/Users/.../<repo>` -> VM checkout `/opt/<repo>` or `/home/ubuntu/<repo>`.
                if let Some(base) = p.rsplit('/').next().filter(|b| !b.is_empty()) {
                    for cand in [PathBuf::from("/opt").join(base), PathBuf::from("/home/ubuntu").join(base)] {
                        if cand.is_dir() { return cand; }
                    }
                }
            }
        }
        self.state.join("work").join(task_id)
    }

    pub(crate) fn kill_running(&self, agent: i64) {
        if let Some(slot) = self.running.lock().unwrap().remove(&agent) {
            if let Some(mut child) = slot.lock().unwrap().take() {
                hive_protocol::process::kill_process_tree(&mut child, Duration::from_millis(300));
            }
        }
    }

    pub fn shutdown_children(&self) {
        let slots: Vec<Arc<Mutex<Option<Child>>>> = self.running.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, s)| s).collect();
        for slot in slots {
            if let Some(mut child) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                hive_protocol::process::kill_process_tree(&mut child, Duration::from_millis(300));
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
        self.close_agent_tabs_for_agent(agent, "turn_release", false);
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

    pub(crate) fn find_recent_duplicate_task(
        &self,
        agent: i64,
        assignee: &str,
        (title, quote): (&str, &str),
        (exclude_ids, skip_quote_ids): (&[i64], &[i64]),
        window_ms: i64,
    ) -> Option<Value> {
        if agent <= 0 { return None; }
        let norm = |raw: &str| -> String {
            raw.to_ascii_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ':' | ';' | '"' | '\'' | '`' | '(' | ')' | '[' | ']'))
                .trim()
                .to_string()
        };
        let near_dup = |a: &str, b: &str| -> bool {
            if a.is_empty() || b.is_empty() { return false; }
            if a == b { return true; }
            let (sh, lg) = if a.len() <= b.len() { (a, b) } else { (b, a) };
            if sh.len() >= 16 && (lg.starts_with(sh) || lg.contains(sh)) && sh.len() * 100 >= lg.len() * 85 {
                return true;
            }
            fn toks(x: &str) -> HashSet<&str> {
                x.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2).collect()
            }
            let (ta, tb) = (toks(a), toks(b));
            if ta.len() >= 3 && tb.len() >= 3 {
                let inter = ta.intersection(&tb).count();
                let union = ta.len() + tb.len() - inter;
                if union > 0 && inter * 100 >= union * 85 {
                    return true;
                }
            }
            false
        };
        let (nt, nq) = (norm(title), norm(quote));
        if nt.is_empty() && nq.len() < 12 { return None; }
        let since = now().saturating_sub(window_ms.max(1_000));
        let rows = self.db.all(
            "select id, title, quote, status, coalesce(assignee,'agent') as assignee, coalesce(estimated_mins,0) as estimated_mins, coalesce(due_at,0) as due_at, depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id from tasks where agent_id=? and status not in ('done','dropped') and coalesce(mode,'worker') in ('checklist','external') and coalesce(assignee,'agent')=? and at>=? order by id desc limit 16",
            args!(agent, assignee, since),
        );
        for r in rows {
            let rid = r["id"].as_i64().unwrap_or(0);
            if rid <= 0 || exclude_ids.contains(&rid) { continue; }
            let (et, eq) = (norm(&s(&r["title"])), norm(&s(&r["quote"])));
            if !nt.is_empty() && near_dup(&et, &nt) {
                return Some(r);
            }
            if nq.len() >= 12 && !skip_quote_ids.contains(&rid) && near_dup(&eq, &nq) {
                return Some(r);
            }
        }
        None
    }

    pub(crate) fn note_external_active(&self, aid: i64) { if aid <= 0 || self.is_hive_managed_worker(aid) || self.is_worker_running(aid) { return; } let mut g = self.external_active.lock().unwrap(); let ts = now(); if g.len() > 256 { g.retain(|_, v| ts.saturating_sub(*v) <= 300_000); } g.insert(aid, ts); }
    pub(crate) fn trigger_worker_turn(self: &Arc<Self>, agent: i64, text: String) { self.spawn_turn(agent, text); }
    pub(crate) fn clear_external_active(&self, aid: i64) { crate::api::session_sync::clear_external_active(self, aid); }
    pub(crate) fn is_external_recently_active(&self, aid: i64, window_ms: i64) -> bool { aid > 0 && self.external_active.lock().unwrap().get(&aid).is_some_and(|&ts| now().saturating_sub(ts) <= window_ms) }
    pub(crate) fn active_coordinator(&self, aid: i64) -> Option<(String, bool)> { crate::api::session_sync::active_coordinator(self, aid) }
    pub(crate) fn attach_coordinator_lease(&self, row: &mut Value, aid: i64) { crate::api::session_sync::attach_coordinator_lease(self, row, aid); }
    pub(crate) fn annotate_session_coordinators(&self, rows: &mut [Value]) { crate::api::session_sync::annotate_session_coordinators(self, rows); }
    pub(crate) fn annotate_inspect_coordinator(&self, v: Value) -> Value { crate::api::session_sync::annotate_inspect_coordinator(self, v) }

    pub fn sync_external_agent_meta(&self, aid: i64, provider: &str, model: &str, effort: &str) -> bool {
        let (prov, mdl, eff) = (short(provider.trim(), 48), short(model.trim(), 96), short(effort.trim(), 32));
        if aid <= 0 || (prov.is_empty() && mdl.is_empty() && eff.is_empty()) { return false; }
        self.note_external_active(aid);
        let Some(a) = self.db.get("select coalesce(model,'') as model, coalesce(effort,'') as effort from agents where id=?", args!(aid)) else { return false; };
        let (cur_m, cur_e) = (s(&a["model"]), s(&a["effort"]));
        let (next_m, next_e) = (if mdl.is_empty() { cur_m.clone() } else { mdl.clone() }, if eff.is_empty() { cur_e.clone() } else { eff.clone() });
        let mut changed = false;
        if next_m != cur_m || next_e != cur_e {
            self.db.run("update agents set model=?, effort=? where id=?", args!(next_m, next_e, aid));
            changed = true;
        }
        for t in self.db.all("select id, coalesce(provider,'') as provider, coalesce(model,'') as model, coalesce(effort,'') as effort from tasks where agent_id=? and status in ('working','open','idle','needs','queued','waiting_on')", args!(aid)) {
            let (tid, tp, tm, te) = (t["id"].as_i64().unwrap_or(0), s(&t["provider"]), s(&t["model"]), s(&t["effort"]));
            let (np, nm, ne) = (if prov.is_empty() { tp.clone() } else { prov.clone() }, if mdl.is_empty() { tm.clone() } else { mdl.clone() }, if eff.is_empty() { te.clone() } else { eff.clone() });
            if np != tp || nm != tm || ne != te {
                self.db.run("update tasks set provider=?, model=?, effort=? where id=?", args!(np, nm, ne, tid));
                changed = true;
            }
        }
        if changed { self.bump(); }
        changed
    }

    pub(crate) fn shell_quote(raw: &str) -> String { format!("'{}'", raw.replace('\'', "'\\''")) }

    pub(crate) fn remote_cli_resume_cmd(cli: &str, args_vec: &[String], cwd: &str) -> String {
        let cmd = std::iter::once(cli).chain(args_vec.iter().map(String::as_str)).map(Self::shell_quote).collect::<Vec<_>>().join(" ");
        let bg = format!("(PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\" nohup {cmd} </dev/null >/dev/null 2>&1 &)");
        if cwd.trim().is_empty() { bg } else { format!("cd {} && {bg}", Self::shell_quote(cwd.trim())) }
    }

    pub(crate) fn parse_cli_thread_marker(out: &str) -> Option<String> {
        out.lines().find_map(|l| {
            let v = l.trim().strip_prefix("HIVE_CLI_THREAD:")?.trim();
            (!v.is_empty() && v.len() <= 96 && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))).then(|| v.to_string())
        })
    }

    pub(crate) fn build_agy_continuity_prompt(&self, agent_id: i64, sid: &str, folder: &str, msgs: &[String]) -> String { crate::api::session_sync::continuity_prompt(self, agent_id, sid, folder, msgs) }

    pub(crate) fn parse_agy_wake_result(exit_ok: bool, out: &str) -> Result<Option<String>, &'static str> {
        if out.contains("HIVE_WAKE_BUSY") || out.contains("HIVE_BUSY") { Err("busy") }
        else if out.contains("HIVE_ERR:AGY_NOT_SIGNED_IN") || out.trim_start().starts_with("exit 126") { Err("agy_not_signed_in") }
        else if out.contains("HIVE_ERR:CLI_MISSING") || out.trim_start().starts_with("exit 127") { Err("cli_missing") }
        else if !exit_ok { Err("failed") }
        else if let Some(cid) = Self::parse_cli_thread_marker(out) { Ok(Some(cid)) }
        else if out.contains("HIVE_CLI_DELIVERED") { Ok(None) } else { Err("failed") }
    }
    pub fn cli_resume_args(agent_name: &str, msg: &str) -> Option<(&'static str, Vec<String>)> {
        let (prefix, sid) = agent_name.split_once(':')?; let sid = sid.trim();
        if sid.is_empty() || sid.chars().any(char::is_whitespace) || sid.starts_with('-') { return None; }
        match prefix {
            "claude" => Some(("claude", vec!["--resume".into(), sid.into(), "-p".into(), msg.into()])),
            "codex" => Some(("codex", vec!["exec".into(), "resume".into(), sid.into(), msg.into()])),
            "antigravity" => Some(("agy", vec!["--conversation".into(), sid.into(), "--print".into(), msg.into()])),
            _ => None,
        }
    }
    pub(crate) fn agy_cli_signed_in(bin: &Path) -> bool { Command::new(bin).args(["login", "--status"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) }
    pub(crate) fn run_local_cli_resume(bin: &Path, args_vec: &[String], cwd: &Path) -> bool {
        if bin.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "agy" || n.eq_ignore_ascii_case("agy.exe")) && !Self::agy_cli_signed_in(bin) { return false; }
        let Ok(mut child) = Command::new(bin).args(args_vec).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false; };
        for _ in 0..5 { std::thread::sleep(Duration::from_millis(50)); match child.try_wait() { Ok(Some(st)) => return st.success(), Ok(None) => {}, Err(_) => return false } }
        true
    }
    #[cfg(test)]
    pub(crate) fn try_resume_external_cli(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) -> bool { self.try_resume_external_cli_detail(agent_name, task_id, msg_id, msg).is_ok() }

    pub(crate) fn remote_agy_wake_cmd(sid: &str, saved_thread: &str, model: &str, cwd: &str, direct_msg: &str, seed_prompt: &str) -> String {
        let cd = if cwd.trim().is_empty() { String::new() } else { format!("if [ -d {c} ]; then cd {c}; fi; ", c = Self::shell_quote(cwd.trim())) };
        let py_tail = "import json,os,sys; p=sys.argv[1]; f=open(p,'rb'); sz=os.path.getsize(p); (f.seek(sz-40960),f.readline()) if sz>40960 else None; rows=[( 'Owner' if v.get('type')=='USER_INPUT' else 'Agent', (v.get('content') or v.get('text') or '').strip()[:420]) for raw in f for v in [json.loads(raw)] if v.get('type') in ('USER_INPUT','PLANNER_RESPONSE') and (v.get('content') or v.get('text') or '').strip()]; print('\\nRecent Antigravity Desktop context (tail):\\n'+'\\n'.join(f'- {w}: {c}' for w,c in rows[-6:])) if rows else None";
        let py_dirty = "import json,os,sys,time; p=os.path.expanduser(sys.argv[1]); d={}\ntry: d=json.load(open(p))\nexcept Exception: pass\nnow=int(time.time()*1000)\nfor s in sys.argv[2:]:\n if s: d[s]=max(now,int(d.get(s,0))+1)\ntmp=p+'.tmp'; open(tmp,'w').write(json.dumps(d)); os.replace(tmp,p)";
        let py_live = "import os,sys,time; now=time.time(); sys.exit(0 if any(p and os.path.isfile(p) and (now-os.path.getmtime(p))<=60 for p in sys.argv[1:]) else 1)";
        format!(
            concat!(
                "PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; command -v agy >/dev/null 2>&1 || {{ echo HIVE_ERR:CLI_MISSING; exit 1; }}; agy login --status >/dev/null 2>&1 || {{ echo HIVE_ERR:AGY_NOT_SIGNED_IN; exit 1; }}; {cd}",
                "SID={sid}; SAVED={saved}; MDL={mdl}; DIRTY=\"$HOME/.config/hive/inbox-dirty.json\"; PIDF=\"$HOME/.config/hive/agy-wake-$SID.pid\"; DB=\"$HOME/.gemini/antigravity/conversation_summaries.db\"; mkdir -p \"$HOME/.config/hive\" 2>/dev/null || true; ",
                "mark_dirty() {{ command -v python3 >/dev/null 2>&1 && python3 -c {pdirty} \"$DIRTY\" \"$SID\" \"$SAVED\" 2>/dev/null || true; }}; ",
                "if [ -f \"$PIDF\" ]; then opid=$(cat \"$PIDF\" 2>/dev/null); if [ -n \"$opid\" ] && kill -0 \"$opid\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; rm -f \"$PIDF\"; fi; ",
                "WPIDF=\"$HOME/.config/hive/wait-inbox-$SID.pid\"; SWPIDF=\"\"; [ -n \"$SAVED\" ] && SWPIDF=\"$HOME/.config/hive/wait-inbox-$SAVED.pid\"; ",
                "for wf in \"$WPIDF\" \"$SWPIDF\"; do if [ -n \"$wf\" ] && [ -f \"$wf\" ]; then wpid=$(cat \"$wf\" 2>/dev/null); if [ -n \"$wpid\" ] && kill -0 \"$wpid\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; rm -f \"$wf\"; fi; done; ",
                "TF=\"$HOME/.gemini/antigravity/brain/$SID/.system_generated/logs/transcript.jsonl\"; CTF=\"\"; [ -n \"$SAVED\" ] && CTF=\"$HOME/.gemini/antigravity-cli/brain/$SAVED/.system_generated/logs/transcript.jsonl\"; ",
                "if {{ [ -f \"$TF\" ] || {{ [ -n \"$CTF\" ] && [ -f \"$CTF\" ]; }}; }} && command -v python3 >/dev/null 2>&1 && python3 -c {plive} \"$TF\" \"$CTF\" 2>/dev/null; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi; ",
                "if [ -f \"$DB\" ] && command -v sqlite3 >/dev/null 2>&1 && pgrep -x Antigravity >/dev/null 2>&1; then case \"$SID\" in *[!A-Za-z0-9_-]*) ;; *) st=$(sqlite3 -init /dev/null -batch -noheader -readonly \"$DB\" \"select status from conversation_summaries where conversation_id='$SID' and killed=0 limit 1;\" 2>/dev/null || true); if [ \"$st\" = \"CASCADE_RUN_STATUS_RUNNING\" ]; then mark_dirty; echo HIVE_WAKE_BUSY; exit 2; fi ;; esac; fi; ",
                "PF=$(mktemp /tmp/hive-agy-p.XXXXXX); LOG=$(mktemp /tmp/hive-agy-l.XXXXXX); ",
                "if [ -d \"$HOME/.gemini/antigravity-cli/brain/$SID\" ]; then TGT=\"$SID\"; printf '%s' {dmsg} >\"$PF\"; elif [ -n \"$SAVED\" ] && [ -d \"$HOME/.gemini/antigravity-cli/brain/$SAVED\" ]; then TGT=\"$SAVED\"; printf '%s' {dmsg} >\"$PF\"; else CL=$(agy conversations list --limit 0 2>/dev/null || true); if printf '%s' \"$CL\" | grep -Fq \"$SID\"; then TGT=\"$SID\"; printf '%s' {dmsg} >\"$PF\"; elif [ -n \"$SAVED\" ] && printf '%s' \"$CL\" | grep -Fq \"$SAVED\"; then TGT=\"$SAVED\"; printf '%s' {dmsg} >\"$PF\"; else TGT=\"\"; printf '%s' {seed} >\"$PF\"; [ -f \"$TF\" ] && command -v python3 >/dev/null 2>&1 && python3 -c {py} \"$TF\" >>\"$PF\" 2>/dev/null || true; fi; fi; ",
                "launch() {{ M=\"$1\"; P=\"$(cat \"$PF\")\"; set -- --output-format stream-json --dangerously-skip-permissions --disable-slash-commands; [ -n \"$M\" ] && set -- \"$@\" --model \"$M\"; [ -n \"$TGT\" ] && set -- \"$@\" --conversation \"$TGT\"; HIVE_SESSION_OVERRIDE=\"$SID\" nohup /bin/sh -c 'PF_PID=\"$1\"; PR=\"$2\"; shift 2; agy \"$@\" --print \"$PR\"; rc=$?; rm -f \"$PF_PID\"; exit \"$rc\"' _ \"$PIDF\" \"$P\" \"$@\" </dev/null >\"$LOG\" 2>&1 & pid=$!; printf '%s' \"$pid\" >\"$PIDF\"; }}; ",
                "wait_init() {{ i=0; while [ $i -lt 50 ]; do cid=$(grep -oE '\"conversation_id\":\"[A-Za-z0-9_-]+\"' \"$LOG\" 2>/dev/null | head -1 | cut -d'\"' -f4); if [ -n \"$cid\" ]; then echo \"HIVE_CLI_THREAD:$cid\"; rm -f \"$PF\" \"$LOG\"; exit 0; fi; case \"$(ps -o stat= -p \"$pid\" 2>/dev/null)\" in \"\"|Z*) wait \"$pid\"; wrc=$?; cid=$(grep -oE '\"conversation_id\":\"[A-Za-z0-9_-]+\"' \"$LOG\" 2>/dev/null | head -1 | cut -d'\"' -f4); if [ -n \"$cid\" ]; then echo \"HIVE_CLI_THREAD:$cid\"; rm -f \"$PF\" \"$LOG\"; exit 0; fi; if [ \"$wrc\" -eq 0 ]; then echo HIVE_CLI_DELIVERED; rm -f \"$PF\" \"$LOG\"; exit 0; fi; return $wrc ;; esac; sleep 0.2; i=$((i+1)); done; if kill -0 \"$pid\" 2>/dev/null; then echo HIVE_CLI_DELIVERED; rm -f \"$PF\" \"$LOG\"; exit 0; fi; return 1; }}; ",
                "launch \"$MDL\"; wait_init; rc=$?; if [ $rc -ne 0 ] && [ -n \"$MDL\" ] && grep -qi 'model' \"$LOG\" 2>/dev/null; then : >\"$LOG\"; launch \"\"; wait_init; rc=$?; fi; tail -c 600 \"$LOG\" 2>/dev/null || true; rm -f \"$PF\" \"$LOG\"; exit \"${{rc:-1}}\""
            ),
            cd = cd, sid = Self::shell_quote(sid), saved = Self::shell_quote(saved_thread), mdl = Self::shell_quote(model), dmsg = Self::shell_quote(direct_msg), seed = Self::shell_quote(seed_prompt), py = Self::shell_quote(py_tail), pdirty = Self::shell_quote(py_dirty), plive = Self::shell_quote(py_live),
        )
    }

    fn external_agy_model(&self, agent_row: &Option<Value>) -> String {
        let Some(a) = agent_row else { return String::new(); };
        let (m, e) = (s(&a["model"]), s(&a["effort"]));
        let (m, e) = (m.trim(), e.trim());
        if m.is_empty() || m.chars().any(char::is_whitespace) { return String::new(); }
        let fam = strip_effort_suffix(m);
        resolve_agy_model(&self.raw_provider_models("antigravity"), fam, e).unwrap_or_else(|| {
            if !e.is_empty() && !m.to_ascii_lowercase().ends_with(&format!("-{}", e.to_ascii_lowercase())) { format!("{fam}-{}", e.to_ascii_lowercase()) } else { m.to_string() }
        })
    }

    pub(crate) fn try_resume_external_cli_detail(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str) -> Result<(), &'static str> {
        struct WakeInflightGuard<'a>(&'a Mutex<HashSet<i64>>, i64);
        impl Drop for WakeInflightGuard<'_> { fn drop(&mut self) { if self.1 > 0 { self.0.lock().unwrap().remove(&self.1); } } }
        if self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return Err("already_seen"); }
        let Some((cli, args_vec)) = Self::cli_resume_args(agent_name, msg) else { return Err("unsupported"); };
        if !matches!(cli, "claude" | "codex" | "agy") { return Err("unsupported"); }
        let sid = agent_name.split_once(':').map(|(_, id)| id.trim()).unwrap_or("");
        let mut folder = self.db.get("select r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).and_then(|c| c["folder"].as_str().map(String::from)).unwrap_or_default();
        if folder.trim().is_empty() { folder = self.db.get("select p.path from tasks t join projects p on lower(p.slug)=lower(t.project) where t.id=?", args!(task_id)).map(|r| s(&r["path"])).unwrap_or_default(); }
        let agent_row = self.db.get("select a.id, coalesce(a.role,'') as role, coalesce(a.kind,'') as kind, coalesce(a.thread,'') as thread, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from tasks t join agents a on a.id=t.agent_id where t.id=?", args!(task_id))
            .or_else(|| { let (raw, bare) = crate::db::ops::session_args(agent_name); self.db.get(&format!("select a.id, coalesce(a.role,'') as role, coalesce(a.kind,'') as kind, coalesce(a.thread,'') as thread, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from agents a where coalesce(a.role,'')!='subagent' and {} order by case when a.role='external' or a.kind='claude' then 0 else 1 end, a.id desc limit 1", crate::db::ops::SESSION_NAME_SQL), args!(raw, bare)) });
        let (aid, saved_thread) = (agent_row.as_ref().and_then(|r| r["id"].as_i64()).unwrap_or(0), agent_row.as_ref().map(|r| s(&r["thread"])).unwrap_or_default());
        if aid > 0 && (agent_row.as_ref().is_some_and(|r| s(&r["role"]) != "external" && s(&r["kind"]) != "claude") || self.is_worker_running(aid)) {
            return Err("transferred");
        }
        let _inflight = if aid > 0 {
            if !self.external_wake_inflight.lock().unwrap().insert(aid) { return Err("busy"); }
            Some(WakeInflightGuard(&self.external_wake_inflight, aid))
        } else { None };
        let primary_active = || aid > 0 && self.active_coordinator(aid).is_some_and(|(_, primary)| primary);
        if cli == "agy" && aid > 0 && (self.is_external_recently_active(aid, 30_000) || primary_active()) { self.mark_mac_inbox_dirty(&[sid, &saved_thread]); return Err("busy"); }
        if self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return Err("already_seen"); }
        let unseen = if aid > 0 { self.db.all("select id, text from messages where to_agent=? and kind='inbox' and seen=0 order by id asc limit 12", args!(aid)) } else { Vec::new() };
        let delivered_ids: Vec<i64> = if unseen.is_empty() { vec![msg_id] } else { unseen.iter().filter_map(|r| r["id"].as_i64()).collect() };
        let combined_msgs: Vec<String> = if unseen.is_empty() { vec![msg.to_string()] } else { unseen.iter().map(|r| s(&r["text"])).filter(|t| !t.trim().is_empty()).collect() };
        let (direct_msg, agy_model) = (combined_msgs.join("\n\n"), if cli == "agy" { self.external_agy_model(&agent_row) } else { String::new() });
        let seed_prompt = if cli == "agy" { self.build_agy_continuity_prompt(aid, sid, &folder, &combined_msgs) } else { String::new() };
        let local_cwd = (!folder.is_empty() && Path::new(&folder).is_dir()).then(|| folder.clone());
        let local_bin = (!Self::test_engine_isolated()).then(|| local_cwd.as_ref().and_then(|_| crate::setup::find_bin(&self.state, if cli == "agy" { "antigravity" } else { cli }))).flatten();
        let mut new_thread: Option<String> = None;
        let res = if let (Some(bin), Some(cwd)) = (local_bin, local_cwd) {
            if cli == "agy" {
                let sh_cmd = Self::remote_agy_wake_cmd(sid, &saved_thread, &agy_model, &cwd, &direct_msg, &seed_prompt);
                match Command::new("/bin/sh").args(["-c", &sh_cmd]).output() {
                    Ok(o) => {
                        let out = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                        Self::parse_agy_wake_result(o.status.success(), &out).map(|thr| { new_thread = thr; })
                    }
                    Err(_) => Err("failed"),
                }
            } else if Self::run_local_cli_resume(&bin, &args_vec, Path::new(&cwd)) { Ok(()) } else { Err("failed") }
        } else if let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) {
            let sh_cmd = if cli == "agy" { Self::remote_agy_wake_cmd(sid, &saved_thread, &agy_model, &folder, &direct_msg, &seed_prompt) } else {
                let base = Self::remote_cli_resume_cmd(cli, &args_vec, &folder);
                let checked = base.strip_suffix("2>&1 &)").map_or(base.clone(), |p| format!("{p}2>&1 & pid=$!; i=0; while [ $i -lt 25 ]; do sleep 0.1; case \"$(ps -o stat= -p \"$pid\" 2>/dev/null)\" in \"\"|Z*) wait \"$pid\"; exit $? ;; esac; i=$((i+1)); done; exit 0)"));
                format!("PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; command -v {} >/dev/null 2>&1 || {{ echo HIVE_ERR:CLI_MISSING; exit 1; }}; {checked}", Self::shell_quote(cli))
            };
            match self.call_node(&node, "mac_shell", &json!({"command": sh_cmd, "timeout": 22}), 0, 28) {
                Ok(v) if v["error"].is_null() => {
                    let out = s(&v["text"]);
                    let ok0 = out.trim_start().starts_with("exit 0");
                    if cli == "agy" { Self::parse_agy_wake_result(ok0, &out).map(|thr| { new_thread = thr; }) }
                    else if ok0 { Ok(()) }
                    else if out.contains("HIVE_ERR:CLI_MISSING") || out.trim_start().starts_with("exit 127") { Err("cli_missing") }
                    else { Err("failed") }
                }
                _ => Err("failed"),
            }
        } else { Err("offline") };
        if res.is_ok() {
            if aid > 0 && (self.is_hive_managed_worker(aid) || self.is_worker_running(aid)) { return Err("transferred"); }
            if cli == "agy" && primary_active() { self.mark_mac_inbox_dirty(&[sid, &saved_thread]); return Err("busy"); }
            let ts = now();
            if aid > 0 { if let Some(thr) = new_thread.filter(|t| !t.is_empty() && t != sid) { self.db.run("update agents set thread=?, status='working', updated=? where id=?", args!(thr, ts, aid)); } }
            for mid in &delivered_ids { self.db.run("update messages set seen=1 where id=? and seen=0", args!(*mid)); }
            if cli == "agy" && aid > 0 && !delivered_ids.is_empty() {
                let mut g = self.last_cli_wake_msgs.lock().unwrap();
                if g.len() > 256 { g.retain(|_, (at, _)| ts.saturating_sub(*at) <= 120_000); }
                g.insert(aid, (ts, delivered_ids));
            }
            self.bump();
        }
        res
    }

    pub(crate) fn report_external_resume_failure(&self, agent_name: &str, task_id: i64, msg_id: i64, reason: &str) -> bool {
        if matches!(reason, "busy" | "transferred") || self.db.get("select seen from messages where id=?", args!(msg_id)).is_none_or(|r| r["seen"].as_i64() != Some(0)) { return false; }
        let Some(row) = self.db.get("select agent_id, status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(task_id)) else { return false; };
        let (aid, st, ts) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), now());
        if aid > 0 && (self.is_hive_managed_worker(aid) || self.is_worker_running(aid)) { return false; }
        let has_unmet_deps = !self.unresolved_deps(&self.task_deps(&row)).is_empty();
        if st == "waiting_on" || has_unmet_deps || !matches!(st.as_str(), "working" | "open") {
            if aid > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid)); }
            self.bump();
            return false;
        }
        let harness = agent_name.split_once(':').map(|(p, _)| match p { "antigravity" => "Antigravity", "claude" => "Claude Code", "codex" => "Codex", _ => p }).unwrap_or("External agent");
        let (why, need) = match reason {
            "agy_not_signed_in" => (
                "Saved your reply in Hive, but Antigravity on your Mac isn’t signed in yet so Hive couldn’t deliver it automatically.",
                "Click Sign in to Antigravity below once (one-time browser sign-in) and Hive will deliver your saved reply automatically.",
            ),
            "cli_missing" => (
                "Saved your reply in Hive, but the external CLI wasn’t found on your Mac so Hive couldn’t deliver it automatically.",
                "Install the CLI on your Mac or continue directly in the external app to deliver your saved reply.",
            ),
            _ => (
                "Saved your reply in Hive, but Hive couldn’t deliver it while your Mac was offline or busy.",
                "Click Deliver now below once your Mac is connected, or open the app to continue.",
            ),
        };
        let prog = format!("[blocked] {need}");
        self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', why=?, need=?, progress=?, updated=? where id=? and status in ('working','open')", args!(why, need, prog, ts, task_id));
        if aid > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid)); }
        self.log(aid, task_id, 0, "hive", &format!("Couldn’t deliver to {harness}: {why} {need}"));
        self.bump();
        true
    }

    fn mac_inbox_dirty_cmd(sids: &[&str]) -> Option<String> {
        let keys: Vec<&str> = sids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if keys.is_empty() { return None; }
        let py = "import json,os,sys,time; p=os.path.expanduser(sys.argv[1]); os.makedirs(os.path.dirname(p),exist_ok=True); d={}\ntry: d=json.load(open(p))\nexcept Exception: pass\nnow=int(time.time()*1000)\nfor s in sys.argv[2:]:\n if s: d[s]=max(now,int(d.get(s,0))+1)\ntmp=p+'.tmp'; open(tmp,'w').write(json.dumps(d)); os.replace(tmp,p)";
        Some(format!("command -v python3 >/dev/null 2>&1 && python3 -c {} '~/.config/hive/inbox-dirty.json' {}", Self::shell_quote(py), keys.iter().map(|k| Self::shell_quote(k)).collect::<Vec<_>>().join(" ")))
    }

    pub(crate) fn queue_mac_inbox_dirty_for_agent(&self, aid: i64) {
        if aid <= 0 || cfg!(test) || Self::test_engine_isolated() { return; }
        let Some(a) = self.db.get("select coalesce(name,'') as name, coalesce(thread,'') as thread from agents where id=?", args!(aid)) else { return };
        let (name, thr) = (s(&a["name"]), s(&a["thread"]));
        let sid = name.split_once(':').map(|(_, r)| r).unwrap_or(&name);
        let Some(cmd) = Self::mac_inbox_dirty_cmd(&[sid, &thr]) else { return };
        let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) else { return };
        self.db.run("insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)", args!(s(&node["id"]), "mac_shell", json!({"command": cmd, "timeout": 8}).to_string(), 0, now()));
        self.bump();
    }

    pub(crate) fn mark_mac_inbox_dirty(self: &Arc<Self>, sids: &[&str]) {
        if cfg!(test) || Self::test_engine_isolated() { return; }
        let Some(cmd) = Self::mac_inbox_dirty_cmd(sids) else { return };
        let Some(node) = self.db.all("select id, kind, name, seen, tools from nodes where kind='mac' order by seen desc limit 4", &[]).into_iter().find(node_online) else { return };
        let _ = self.call_node(&node, "mac_shell", &json!({"command": cmd, "timeout": 8}), 0, 10);
    }

    #[cfg(not(test))]
    pub(crate) fn schedule_external_resume(self: &Arc<Self>, agent_name: &str, task_id: i64, msg_id: i64, msg: &str, was_idle: bool) {
        if Self::test_engine_isolated() || Self::cli_resume_args(agent_name, msg).is_none() { return; }
        let (me, name, text) = (self.clone(), agent_name.to_string(), msg.to_string());
        std::thread::spawn(move || {
            let mut primary_active = false;
            if let Some(("antigravity", sid)) = name.split_once(':') {
                let row = me.db.get("select a.id, coalesce(a.thread,'') as thread from tasks t join agents a on a.id=t.agent_id where t.id=?", args!(task_id));
                let (aid, thr) = (row.as_ref().and_then(|r| r["id"].as_i64()).unwrap_or(0), row.as_ref().map(|r| s(&r["thread"])).unwrap_or_default());
                if aid > 0 && (me.is_hive_managed_worker(aid) || me.is_worker_running(aid)) { return; }
                primary_active = aid > 0 && me.active_coordinator(aid).is_some_and(|(_, p)| p);
                me.mark_mac_inbox_dirty(&[sid.trim(), thr.trim()]);
            }
            std::thread::sleep(Duration::from_millis(if !was_idle || primary_active { 1_200 } else { 350 }));
            if let Err(reason) = me.try_resume_external_cli_detail(&name, task_id, msg_id, &text) {
                if !matches!(reason, "already_seen" | "busy" | "transferred") && (was_idle || matches!(reason, "agy_not_signed_in" | "cli_missing")) { me.report_external_resume_failure(&name, task_id, msg_id, reason); }
            }
        });
    }

    pub(crate) fn unseen_external_inbox_candidates(&self, min_age_ms: i64, include_errored: bool) -> Vec<Value> {
        let ts = now();
        let sql = if include_errored {
            "select m.id as mid, m.to_agent as aid, m.to_task as tid, m.text, m.at as mat, a.name as aname from messages m join agents a on a.id=m.to_agent left join tasks t on t.id=m.to_task where m.seen=0 and m.kind='inbox' and (a.role='external' or a.kind='claude') and ((m.at>=? and m.at<=?) or (a.status!='working' and t.status='needs' and coalesce(t.needs_is_error,0)=1 and coalesce(t.why,'') like 'Saved your reply in Hive%')) order by m.id desc limit 24"
        } else {
            "select m.id as mid, m.to_agent as aid, m.to_task as tid, m.text, m.at as mat, a.name as aname from messages m join agents a on a.id=m.to_agent left join tasks t on t.id=m.to_task where m.seen=0 and m.kind='inbox' and (a.role='external' or a.kind='claude') and m.at>=? and m.at<=? and not (coalesce(t.status,'')='needs' and coalesce(t.needs_is_error,0)=1) order by m.id desc limit 24"
        };
        self.db.all(sql, args!(ts - 86_400_000, ts - min_age_ms.max(0)))
    }

    fn wake_external_candidates(self: &Arc<Self>, min_age_ms: i64, cooldown_secs: u64, include_errored: bool) -> (usize, usize) {
        let (mut woken, mut failed, mut seen_agents, ts) = (0usize, 0usize, std::collections::HashSet::new(), now());
        for r in self.unseen_external_inbox_candidates(min_age_ms, include_errored) {
            let (mid, aid, tid, txt, mat, aname) = (r["mid"].as_i64().unwrap_or(0), r["aid"].as_i64().unwrap_or(0), r["tid"].as_i64().unwrap_or(0), s(&r["text"]), r["mat"].as_i64().unwrap_or(0), s(&r["aname"]));
            if mid <= 0 || aid <= 0 || !seen_agents.insert(aid) || self.is_hive_managed_worker(aid) || self.is_worker_running(aid) || Self::cli_resume_args(&aname, &txt).is_none() { continue; }
            if cooldown_secs > 0 {
                if self.is_external_recently_active(aid, 30_000) { continue; }
                if self.db.get("select 1 from log where agent_id=? and who in ('agent','tool','done','progress') and at>=? limit 1", args!(aid, ts - 15_000)).is_some() && ts - mat < 45_000 { continue; }
                let (key, mut g) = (format!("ext_sweep:{aid}"), self.sent_ids.lock().unwrap());
                if g.get(&key).is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(cooldown_secs)) { continue; }
                if g.len() >= 512 { g.clear(); }
                g.insert(key, (std::time::Instant::now(), json!(mid)));
            }
            match self.try_resume_external_cli_detail(&aname, tid, mid, &txt) {
                Ok(()) => {
                    woken += 1;
                    let nts = now();
                    self.db.run("update agents set status='working', updated=? where id=?", args!(nts, aid));
                    self.db.run("update tasks set status='working', needs_is_error=0, why=null, need=null, progress='', updated=? where agent_id=? and status='needs' and needs_is_error=1 and coalesce(why,'') like 'Saved your reply in Hive%'", args!(nts, aid));
                }
                Err("already_seen" | "busy" | "transferred") => {}
                Err(_) => { failed += 1; }
            }
        }
        if woken > 0 { self.bump(); }
        (woken, failed)
    }

    pub(crate) fn actionable_external_tasks(&self, agent: i64) -> Vec<Value> {
        if agent <= 0 { return Vec::new(); }
        self.db.all("select id, title, status, coalesce(updated,at,0) as updated, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status in ('open','working','idle') and coalesce(progress,'')!='Paused by owner.' order by id asc", args!(agent))
            .into_iter().filter(|row| self.unresolved_deps(&self.task_deps(row)).is_empty()).collect()
    }
    pub(crate) fn maybe_nudge_abandoned_external_tasks(self: &Arc<Self>, agent: i64) -> bool {
        let Some(a) = (agent > 0).then(|| self.db.get("select name, role, kind from agents where id=?", args!(agent))).flatten() else { return false };
        let (aname, open, ts) = (s(&a["name"]), self.actionable_external_tasks(agent), now());
        if (s(&a["role"]) != "external" && s(&a["kind"]) != "claude") || self.is_worker_running(agent) || Self::cli_resume_args(&aname, "x").is_none() || open.is_empty() || !open.iter().any(|t| ts.saturating_sub(t["updated"].as_i64().unwrap_or(0)) <= 1_800_000) || self.db.get("select 1 from messages where to_agent=? and kind='inbox' and seen=0 limit 1", args!(agent)).is_some() { return false; }
        let mut ids: Vec<i64> = open.iter().filter_map(|t| t["id"].as_i64()).filter(|&n| n > 0).collect(); ids.sort_unstable();
        let marker = format!("[abandoned-tasks:{}]", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        if self.db.get("select 1 from log where agent_id=? and who='hive-nudge' and at>=? and (at>=? or instr(text,?)>0) limit 1", args!(agent, ts - 1_800_000, ts - 120_000, &marker)).is_some() || self.db.get("select count(*) as n from log where agent_id=? and who='hive-nudge' and at>=?", args!(agent, ts - 1_800_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= 2 { return false; }
        let (first_tid, list) = (open[0]["id"].as_i64().unwrap_or(0), open.iter().take(6).map(|t| format!("- #{} [{}] {}", t["id"], s(&t["status"]), short(&s(&t["title"]), 100))).collect::<Vec<_>>().join("\n"));
        let par = if open.len() >= 2 { format!("\nPARALLEL SUBAGENT COMMAND: {} independent actionable tasks remain — delegate a balanced batch of 2–4 cohesive parallel subagents via `spawn_subagent` (group related items instead of working everything solo or launching 10+ at once; max 3 writers + 3 readers run concurrently and extras auto-queue).", open.len()) } else { String::new() };
        let msg = format!("From hive about task #{first_tid}: Session went idle with unfinished actionable tasks still open:\n{list}{par}\nResume now, finish remaining work, and close each verified task via `end_tasks` (or pause explicitly with `done=false, why, need`).");
        let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, first_tid, &msg));
        self.log(agent, first_tid, 0, "hive-nudge", &format!("{marker} Enqueued bounded resume nudge for {} open task(s).", open.len()));
        #[cfg(not(test))] self.schedule_external_resume(&aname, first_tid, msg_id, &msg, true);
        #[cfg(test)] let _ = msg_id;
        true
    }
    pub fn sweep_unseen_external_inboxes(self: &Arc<Self>) -> usize {
        let ts = now();
        for a in self.db.all("select id from agents where (role='external' or kind='claude') and status='idle' and coalesce(updated,at,0)>=? and coalesce(updated,at,0)<=? order by id desc limit 12", args!(ts - 1_800_000, ts - 60_000)) {
            if let Some(aid) = a["id"].as_i64().filter(|&id| id > 0 && !self.is_worker_running(id) && !self.is_external_recently_active(id, 60_000)) { let _ = self.maybe_nudge_abandoned_external_tasks(aid); }
        }
        self.wake_external_candidates(5_000, 15, false).0
    }
    pub fn retry_pending_external_wakes(self: &Arc<Self>) -> Value { let (w, f) = self.wake_external_candidates(0, 0, true); json!({"ok": true, "woken": w, "pending": f}) }

    pub(super) fn record_created_approval(&self, agent: i64, id: &str) {
        let id = id.trim();
        if agent <= 0 || id.is_empty() { return; }
        self.with_evidence_mut(agent, |ev| {
            if ev.turn_started_at <= 0 { ev.turn_started_at = now(); }
            if !ev.created_approvals.iter().any(|x| x == id) { ev.created_approvals.push(id.to_string()); }
        });
    }

    pub(super) fn turn_decided_approval(&self, agent: i64, task: i64) -> Option<Value> {
        let ev = self.current_evidence(agent);
        let (ids, since) = (ev.created_approvals, ev.turn_started_at);
        if ids.is_empty() && since <= 0 { return None; }
        crate::ops::recent_decided_approval(self, &ids, agent, task, since)
    }

    pub(super) fn approval_decision_directive(apr: &Value) -> String {
        let (id, st, sum, com) = (s(&apr["id"]), s(&apr["status"]), s(&apr["summary"]), s(&apr["comment"]));
        let note = if com.trim().is_empty() { String::new() } else { format!(" Note: {}", com.trim()) };
        if matches!(st.as_str(), "approved" | "used" | "resolved_by_owner") {
            format!("Owner ALREADY APPROVED approval {id} ({sum}){note} — do NOT pause or ask again in Workspace. Proceed immediately.")
        } else if st == "commented" {
            format!("Owner ALREADY commented on approval {id} ({sum}){note} — follow their feedback instead of pausing with a duplicate prompt.")
        } else {
            format!("Owner ALREADY DECLINED/IGNORED approval {id} ({sum}){note} — do NOT pause or ask again; skip the declined action.")
        }
    }

    pub(super) fn resume_from_decided_approval(self: &Arc<Self>, agent: i64, task: i64, apr: &Value) {
        let msg = Self::approval_decision_directive(apr);
        if self.db.get("select 1 from messages where kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?)) limit 1", args!(task, agent, agent)).is_none() {
            self.db.run(
                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_owner',1,?,0)",
                args!(now(), agent, task, msg),
            );
        }
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
    }
}

impl Drop for Hive { fn drop(&mut self) { self.shutdown_children(); } }

#[cfg(test)]
mod task_routing_tests {
    use super::*;
    #[test]
    fn device_tool_and_image_logs_route_to_best_matching_active_task() {
        let dir = std::env::temp_dir().join(format!("hive-dev-route-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let (hive, ts) = (Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new()), now());
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:s-par','working',?,?)", args!(ts, ts));
        let mk = |title: &str, quote: &str, dt: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo',?,?,'[]','normal','working',?,'external',?,?)", args!(title, quote, aid, ts - dt, ts - dt));
        let (t_dl, t_pages, t_svelte) = (mk("Design & implement instant pre-generated AlphaSans-Regular.ttf download", "Make font download instant", 2000), mk("Install downloaded Alpha Sans (.ttf) font on MacBook and select it in active app/document", "Install font on MacBook and select it in Pages", 1000), mk("Complete Stage 2 Svelte 5 + SvelteKit 2 SSR migration on demo-svelte.pages.dev", "Finish SvelteKit migration", 0));
        for (dt, who, body) in [(t_dl, "tool-item", json!({"id":"c1","tool":"mac_screenshot","arguments":{"app":"Pages"},"status":"inProgress"})), (t_dl, "image", json!({"url":"api/files/10","tool":"mac_screenshot"})), (t_dl, "tool-item", json!({"id":"c1","tool":"mac_screenshot","arguments":{"app":"Pages"},"status":"completed"})), (t_dl, "tool-item", json!({"id":"c2","tool":"mac_input","arguments":{"action":"click","x":120,"y":80},"status":"completed"})), (t_dl, "tool-item", json!({"id":"c3","tool":"browser_open","arguments":{"url":"https://demo-svelte.pages.dev/results"},"status":"completed","output":"Tab 55: Demo Svelte\nhttps://demo-svelte.pages.dev/results"})), (t_svelte, "tool-item", json!({"id":"c4","tool":"mac_shell","arguments":{"command":"node scripts/build-instant-download.mjs"},"status":"completed"}))] { hive.log(aid, dt, 0, who, &body.to_string()); }
        hive.register_agent_tab(t_pages, "browser-safari", 77, false);
        for (dt, body) in [(t_pages, json!({"id":"c5","tool":"browser_read","arguments":{"tab":77},"status":"inProgress"})), (t_pages, json!({"id":"c5","tool":"browser_read","arguments":{"tab":77},"status":"completed","output":"AlphaSans Instant Download\nhttps://alphasans.example.com/instant\n\nElements:"})), (t_pages, json!({"id":"c6","tool":"browser_click","arguments":{"tab":77,"i":3},"status":"completed","output":"Clicked."}))] { hive.log(aid, dt, 0, "tool-item", &body.to_string()); }
        let tids = |pat: &str| hive.db.all("select task_id from log where instr(text,?)>0 order by id", args!(pat)).into_iter().filter_map(|r| r["task_id"].as_i64()).collect::<Vec<_>>();
        assert_eq!((tids("\"c1\""), tids("api/files/10"), tids("\"c2\""), tids("\"c3\""), tids("\"c4\""), tids("\"c5\""), tids("\"c6\"")), (vec![t_pages, t_pages], vec![t_pages], vec![t_pages], vec![t_svelte], vec![t_dl], vec![t_pages, t_dl], vec![t_dl]));
        let tabs = hive.agent_tabs.lock().unwrap();
        assert!(tabs.get(&t_svelte).is_some_and(|v| v.iter().any(|e| e.tab_id == 55)) && tabs.get(&t_dl).is_some_and(|v| v.iter().any(|e| e.node_id == "browser-safari" && e.tab_id == 77)) && !tabs.get(&t_pages).is_some_and(|v| v.iter().any(|e| e.tab_id == 77)));
        drop(tabs);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resolve_engine_stays_on_self_without_engine_file_and_blocks_system_clis_when_isolated() {
        let dir = std::env::temp_dir().join(format!("hive-eng-iso-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude.sh").to_string_lossy().into_owned();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Claude { cmd: fake_cli.clone(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
        let cmd_of = |r: Result<Engine, String>| r.map(|e| match e { Engine::Claude { cmd, .. } => ("claude", cmd), Engine::Codex { cmd, .. } => ("codex", cmd), Engine::Antigravity { cmd, .. } => ("antigravity", cmd) });
        assert_eq!(cmd_of(hive.resolve_engine_with("", false)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("auto", false)).unwrap(), ("claude", fake_cli.clone()));
        std::fs::write(dir.join("engine"), "codex").unwrap();
        assert_eq!(cmd_of(hive.resolve_engine_with("", true)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("auto", true)).unwrap(), ("claude", fake_cli.clone()));
        assert_eq!(cmd_of(hive.resolve_engine_with("claude", true)).unwrap(), ("claude", fake_cli));
        assert!(cmd_of(hive.resolve_engine_with("codex", true)).unwrap_err().contains("real system CLI disabled in test mode"));
        assert!(cmd_of(hive.resolve_engine_with("antigravity", true)).unwrap_err().contains("real system CLI disabled in test mode"));
        assert_eq!(hive.fallback_provider_with("claude", true), None);
        #[cfg(unix)] {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", "sleep 30"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            hive_protocol::process::configure_process_group(&mut c);
            let child = c.spawn().unwrap(); let pid = child.id();
            hive.running.lock().unwrap().insert(999, Arc::new(Mutex::new(Some(child))));
            hive.shutdown_children();
            assert!(hive.running.lock().unwrap().is_empty() && !Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success()));
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
