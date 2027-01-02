//! Hive's brain: task scheduling, unified Codex/Claude subprocess runner, HTTP MCP server, and orchestrator planner.

pub mod approvals;
pub mod brief;
mod browser_tabs;
mod bug_class;
pub mod builtin_apps;
pub mod catchup_view;
pub mod design_pack;
mod gates;
pub mod kb_view;
pub mod manager;
pub mod manager_autopsy;
pub mod ops;
mod outcome_gate;
pub(crate) mod outcome_live;
mod parking;
pub mod model_routing;
pub mod planner;
pub mod project_lead;
pub mod project_rename;
pub(crate) mod quotas;
pub mod rule_proposals;
pub mod rule_triage;
pub(crate) mod session_leases;
pub mod session_naming;
pub mod settings_catalog;
pub mod setup;
pub mod timing_analytics;
pub mod voice_tts;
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
mod core_lifecycle;
mod external_wake;
mod external_wake_sweep;
mod log_routing;
mod node_locks;
mod provider_catalog;
mod runtime_helpers;
mod turn_evidence;

use crate::{args, db::{now, Db}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) use turn_evidence::{RunnerOwner, TurnEvidence};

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
    pub(crate) rule_refs_cache: Mutex<HashMap<RuleRefsKey, RuleRefsPair>>,
    pub(crate) sent_ids: Mutex<HashMap<String, (Instant, Value)>>,
    pub(crate) external_active: Mutex<HashMap<i64, i64>>,
    pub(crate) coordinator_leases: Mutex<HashMap<i64, (String, bool, i64)>>,
    pub(crate) coordinator_meta: Mutex<HashMap<i64, CoordinatorMeta>>,
    pub(crate) external_wake_inflight: Mutex<HashSet<i64>>,
    pub(crate) last_cli_wake_msgs: Mutex<HashMap<i64, (i64, Vec<i64>)>>,
    pub(super) tool_task_affinity: Mutex<HashMap<String, (i64, i64)>>,
    pub(crate) active_device_calls: Mutex<HashMap<String, i64>>,
    pub(crate) cancelled_device_calls: Mutex<HashSet<String>>,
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
    n["seen"].as_i64().unwrap_or(0) > now() - 90_000 && (n["id"] != PHONE_ID || hive_protocol::phone::connected())
}

pub(crate) use crate::domain::{ended, list_values, split_trailing_end_turn};
pub use crate::domain::list;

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

impl Drop for Hive { fn drop(&mut self) { self.shutdown_children(); } }
