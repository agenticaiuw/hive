//! Core `Hive` constructor, ephemeral state cleanup, phone bridge startup, and child-process shutdown.
use super::{project_lead, warm_pool, Engine, Hive, TokenCache, PHONE_ID};
use crate::{args, db::{now, Db}};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
            rule_refs_cache: Mutex::new(HashMap::new()),
            sent_ids: Mutex::new(HashMap::new()),
            external_active: Mutex::new(HashMap::new()),
            coordinator_leases: Mutex::new(HashMap::new()),
            coordinator_meta: Mutex::new(HashMap::new()),
            external_wake_inflight: Mutex::new(HashSet::new()),
            last_cli_wake_msgs: Mutex::new(HashMap::new()),
            tool_task_affinity: Mutex::new(HashMap::new()),
            active_device_calls: Mutex::new(HashMap::new()),
            cancelled_device_calls: Mutex::new(HashSet::new()),
            vitals: Mutex::new(crate::vitals::VitalsCache::default()),
            warm_pool,
        });
        crate::hive::builtin_apps::seed_builtin_apps(&hive);
        hive.hydrate_agent_tabs();
        project_lead::dedupe_projects(&hive);
        project_lead::merge_duplicate_session_agents(&hive);
        let weak = Arc::downgrade(&hive);
        hive_protocol::phone::on_change(move |live| {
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
        self.db.state_ver()
    }

    pub(crate) fn is_stub(&self) -> bool {
        matches!(&self.engine, Engine::Codex { cmd, .. } | Engine::Claude { cmd, .. } | Engine::Antigravity { cmd, .. } if cmd.is_empty())
            && self.local.is_empty()
    }

    pub(crate) fn test_engine_isolated() -> bool {
        ["HIVE_TEST_SELF_VERIFIER", "HIVE_TEST_ISOLATE_ENGINE"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false")))
    }

    pub fn start_phone(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let token = crate::util::random(24);
            self.db.run("delete from tokens where node='phone:iPhone'", &[]);
            self.db.run(
                "insert into tokens(hash, node, at) values(?,?,?)",
                args!(crate::util::hash(&token), "phone:iPhone", now()),
            );
            hive_protocol::phone::start(
                self.state.clone(),
                hive_protocol::Conf { server: self.local.clone(), token, id: PHONE_ID.into() },
            );
        });
    }

    pub fn bump(&self) {
        self.db.bump();
    }

    pub fn bump_quiet(&self) {
        self.db.bump_quiet();
    }

    pub fn wait_until<T>(&self, ms: u64, f: impl FnMut() -> Option<T>) -> Option<T> {
        self.db.wait_until(ms, f)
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
}
