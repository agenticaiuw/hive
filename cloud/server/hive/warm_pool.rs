//! Warm worker pool: reusable `agy-home` templates, cached JSON schemas, and cached host build env.
use serde_json::{json, Value};
use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, UNIX_EPOCH};

const DEFAULT_MAX_WARM_SLOTS: usize = 4;
const BUILD_ENV_TTL: Duration = Duration::from_secs(60);
const POOL_DIR: &str = "agy-home-pool";
const SCHEMA_DIR: &str = "warm-schemas";
const BUILD_KEYS: &[&str] = &["PATH", "HOME", "USERPROFILE", "RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_CACHE_SIZE", "CARGO_INCREMENTAL", "CARGO_BUILD_JOBS"];

type AgyLeaseResult = Result<(Option<AgyHomeLease>, Vec<(String, String)>), String>;
type EphemeralHomeResult = Result<(Option<PathBuf>, Vec<(String, String)>), String>;
type BuildEnvCache = HashMap<u64, (Instant, Vec<(String, String)>)>;
struct PoolSlot { id: usize, path: PathBuf, home_fp: u64, in_use: bool }
#[derive(Default)]
struct Counters { warm_hits: u64, warm_misses: u64, overflows: u64, prewarmed: u64, schema_hits: u64, schema_misses: u64, build_env_hits: u64, build_env_misses: u64 }
struct PoolInner {
    state: PathBuf, max_slots: usize, slots: Mutex<Vec<PoolSlot>>,
    schemas: Mutex<HashMap<String, PathBuf>>, build_env: Mutex<BuildEnvCache>, counters: Mutex<Counters>,
}
#[derive(Clone)]
pub struct WarmWorkerPool { inner: Arc<PoolInner> }
pub struct AgyHomeLease { path: PathBuf, pool: Option<(Arc<PoolInner>, usize)> }
impl AgyHomeLease { pub fn path(&self) -> &Path { &self.path } }
impl Drop for AgyHomeLease {
    fn drop(&mut self) {
        if let Some((ref inner, sid)) = self.pool {
            if self.path.join(".gemini").join("antigravity").is_dir() {
                let _ = write_mcp_configs(&self.path, r#"{"mcpServers":{}}"#);
            }
            if let Ok(mut s) = inner.slots.lock() { if let Some(slot) = s.iter_mut().find(|x| x.id == sid) { slot.in_use = false; } }
        } else { let _ = std::fs::remove_dir_all(&self.path); }
    }
}

fn registry() -> &'static Mutex<HashMap<PathBuf, Weak<PoolInner>>> {
    static REG: OnceLock<Mutex<HashMap<PathBuf, Weak<PoolInner>>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(crate) fn shared_for_state(state: &Path) -> WarmWorkerPool {
    let mut reg = registry().lock().unwrap();
    reg.retain(|_, w| w.strong_count() > 0);
    if let Some(inner) = reg.get(state).and_then(Weak::upgrade) { return WarmWorkerPool { inner }; }
    let pool = WarmWorkerPool::build(state.to_path_buf(), DEFAULT_MAX_WARM_SLOTS);
    reg.insert(state.to_path_buf(), Arc::downgrade(&pool.inner));
    pool
}
fn resolve_real_home(state: &Path, env: &[(String, String)]) -> PathBuf {
    env.iter().rev().find(|(k, _)| k == "HOME").map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)).unwrap_or_else(|| state.to_path_buf())
}
fn fingerprint_home(real: &Path) -> u64 {
    let (mut h, gemini) = (DefaultHasher::new(), real.join(".gemini"));
    real.to_string_lossy().hash(&mut h);
    for dir in [real.to_path_buf(), gemini.clone(), gemini.join("config"), gemini.join("antigravity")] {
        let mut names: Vec<(String, bool, u128)> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| {
            let nm = e.file_name().to_string_lossy().into_owned();
            if nm == "mcp_config.json" { return None; }
            let meta = std::fs::metadata(e.path()).ok();
            let (is_dir, mt) = (meta.as_ref().is_some_and(|m| m.is_dir()), meta.filter(|m| !m.is_dir()).and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0));
            Some((nm, is_dir, mt))
        }).collect();
        names.sort(); names.hash(&mut h);
    }
    h.finish()
}
fn link_except(src: &Path, dst: &Path, skip: &[&str]) {
    let _ = std::fs::create_dir_all(dst);
    #[cfg(unix)]
    if let Ok(rd) = std::fs::read_dir(src) {
        for ent in rd.flatten() {
            let name = ent.file_name();
            if !skip.iter().any(|s| name.to_string_lossy() == *s) && dst.join(&name).symlink_metadata().is_err() {
                let _ = std::os::unix::fs::symlink(ent.path(), dst.join(&name));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (src, skip);
}
fn slot_links_intact(real: &Path, slot: &Path) -> bool {
    if !slot.join(".gemini").join("antigravity").is_dir() { return false; }
    #[cfg(unix)]
    {
        if real.join(".config").exists() && !slot.join(".config").symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            return false;
        }
        if let Ok(rd) = std::fs::read_dir(real.join(".gemini")) {
            for ent in rd.flatten() {
                let name = ent.file_name();
                if matches!(name.to_string_lossy().as_ref(), "antigravity" | "config") { continue; }
                if !slot.join(".gemini").join(&name).symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                    return false;
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = real;
    true
}
fn seed_skeleton(real: &Path, dst: &Path) {
    let _ = std::fs::remove_dir_all(dst);
    link_except(real, dst, &[".gemini"]);
    link_except(&real.join(".gemini"), &dst.join(".gemini"), &["antigravity", "config"]);
    for sub in ["config", "antigravity"] { link_except(&real.join(".gemini").join(sub), &dst.join(".gemini").join(sub), &["mcp_config.json"]); }
}
fn write_mcp_configs(dst: &Path, cfg_json: &str) -> Result<(), String> {
    for sub in ["config", "antigravity"] {
        let dir = dst.join(".gemini").join(sub);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create agy {sub} dir: {e}"))?;
        std::fs::write(dir.join("mcp_config.json"), cfg_json).map_err(|e| format!("couldn't write agy {sub}/mcp_config.json: {e}"))?;
    }
    Ok(())
}
fn env_with_home(env: &[(String, String)], home: &Path) -> Vec<(String, String)> {
    let mut next: Vec<(String, String)> = env.iter().filter(|(k, _)| k != "HOME" && k != "BROWSER").cloned().collect();
    next.push(("HOME".into(), home.to_string_lossy().into()));
    next.push(("BROWSER".into(), "/usr/bin/false".into()));
    next
}
pub(crate) fn prepare_ephemeral_agy_home(state: &Path, env: &[(String, String)], token: &str, mcp_url: Option<&str>) -> EphemeralHomeResult {
    let Some(url) = mcp_url else { return Ok((None, env.to_vec())) };
    let (real, tmp) = (resolve_real_home(state, env), state.join(format!("agy-home-{token}")));
    seed_skeleton(&real, &tmp);
    write_mcp_configs(&tmp, &json!({"mcpServers":{"hive":{"disabled":false,"url":url,"serverUrl":url}}}).to_string())?;
    Ok((Some(tmp.clone()), env_with_home(env, &tmp)))
}

impl WarmWorkerPool {
    fn build(state: PathBuf, max_slots: usize) -> Self {
        Self { inner: Arc::new(PoolInner { state, max_slots, slots: Mutex::new(Vec::new()), schemas: Mutex::new(HashMap::new()), build_env: Mutex::new(HashMap::new()), counters: Mutex::new(Counters::default()) }) }
    }
    pub fn new(state: PathBuf) -> Self {
        let pool = Self::build(state.clone(), DEFAULT_MAX_WARM_SLOTS);
        if let Ok(mut reg) = registry().lock() { reg.insert(state, Arc::downgrade(&pool.inner)); }
        pool
    }
    pub fn with_max_slots(state: PathBuf, max_slots: usize) -> Self { Self::build(state, max_slots) }
    pub fn prewarm_agy_homes(&self, env: &[(String, String)], count: usize) -> usize {
        let target = count.min(self.inner.max_slots);
        if target == 0 { return 0; }
        let (real, pool_dir) = (resolve_real_home(&self.inner.state, env), self.inner.state.join(POOL_DIR));
        let (fp, mut created, mut slots) = (fingerprint_home(&real), 0usize, self.inner.slots.lock().unwrap());
        while slots.len() < target {
            let (id, path) = (slots.len(), pool_dir.join(format!("slot-{}", slots.len())));
            seed_skeleton(&real, &path);
            if write_mcp_configs(&path, r#"{"mcpServers":{}}"#).is_err() { break; }
            slots.push(PoolSlot { id, path, home_fp: fp, in_use: false });
            created += 1;
        }
        if created > 0 { self.inner.counters.lock().unwrap().prewarmed += created as u64; }
        created
    }
    pub fn acquire_agy_home(&self, env: &[(String, String)], token: &str, mcp_url: Option<&str>) -> AgyLeaseResult {
        let Some(url) = mcp_url else { return Ok((None, env.to_vec())) };
        let (real, cfg) = (resolve_real_home(&self.inner.state, env), json!({"mcpServers":{"hive":{"disabled":false,"url":url,"serverUrl":url}}}).to_string());
        let fp = fingerprint_home(&real);
        let leased = {
            let mut slots = self.inner.slots.lock().unwrap();
            if let Some(s) = slots.iter_mut().find(|x| !x.in_use) {
                s.in_use = true;
                let stale = s.home_fp != fp || !slot_links_intact(&real, &s.path);
                s.home_fp = fp;
                Some((s.id, s.path.clone(), stale, true))
            } else if slots.len() < self.inner.max_slots {
                let (id, path) = (slots.len(), self.inner.state.join(POOL_DIR).join(format!("slot-{}", slots.len())));
                slots.push(PoolSlot { id, path: path.clone(), home_fp: fp, in_use: true });
                Some((id, path, true, false))
            } else { None }
        };
        if let Some((sid, path, needs_seed, was_warm)) = leased {
            if needs_seed { seed_skeleton(&real, &path); }
            let lease = AgyHomeLease { path: path.clone(), pool: Some((self.inner.clone(), sid)) };
            write_mcp_configs(&path, &cfg)?;
            let mut c = self.inner.counters.lock().unwrap();
            if was_warm && !needs_seed { c.warm_hits += 1; } else { c.warm_misses += 1; }
            return Ok((Some(lease), env_with_home(env, &path)));
        }
        self.inner.counters.lock().unwrap().overflows += 1;
        let (p, e) = prepare_ephemeral_agy_home(&self.inner.state, env, token, Some(url))?;
        Ok((p.map(|path| AgyHomeLease { path, pool: None }), e))
    }
    pub fn cached_schema(&self, kind: &str, schema_json: &str) -> Result<PathBuf, String> {
        let mut h = DefaultHasher::new();
        (kind, schema_json).hash(&mut h);
        let key = format!("{kind}-{:016x}", h.finish());
        if let Some(p) = self.inner.schemas.lock().unwrap().get(&key).cloned().filter(|p| p.is_file()) {
            self.inner.counters.lock().unwrap().schema_hits += 1;
            return Ok(p);
        }
        let dir = self.inner.state.join(SCHEMA_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create warm schema dir: {e}"))?;
        let dest = dir.join(format!("{key}.json"));
        if !dest.is_file() {
            let tmp = dir.join(format!("{key}-{}.tmp", super::runner::unique_tag()));
            std::fs::write(&tmp, schema_json).map_err(|e| format!("couldn't write schema: {e}"))?;
            if std::fs::rename(&tmp, &dest).is_err() { let _ = std::fs::write(&dest, schema_json); let _ = std::fs::remove_file(&tmp); }
        }
        self.inner.schemas.lock().unwrap().insert(key, dest.clone());
        self.inner.counters.lock().unwrap().schema_misses += 1;
        Ok(dest)
    }
    pub fn cached_build_env(&self, caller_env: &[(String, String)]) -> Vec<(String, String)> {
        let mut h = DefaultHasher::new();
        for k in BUILD_KEYS {
            let v = caller_env.iter().rev().find(|(ek, _)| ek == k).map(|(_, v)| v.clone()).or_else(|| std::env::var(k).ok()).unwrap_or_default();
            (k, v).hash(&mut h);
        }
        let (key, now_t) = (h.finish(), Instant::now());
        if let Some((at, env)) = self.inner.build_env.lock().unwrap().get(&key) {
            if now_t.duration_since(*at) < BUILD_ENV_TTL { self.inner.counters.lock().unwrap().build_env_hits += 1; return env.clone(); }
        }
        let computed = super::runner::build_env_for_host(&self.inner.state, caller_env);
        let mut map = self.inner.build_env.lock().unwrap();
        if map.len() > 16 { map.clear(); }
        map.insert(key, (now_t, computed.clone()));
        self.inner.counters.lock().unwrap().build_env_misses += 1;
        computed
    }
    pub fn cleanup_orphaned_slots(&self) -> usize {
        let tracked: HashSet<PathBuf> = self.inner.slots.lock().unwrap().iter().map(|s| s.path.clone()).collect();
        std::fs::read_dir(self.inner.state.join(POOL_DIR)).into_iter().flatten().flatten()
            .filter(|e| !tracked.contains(&e.path()) && std::fs::remove_dir_all(e.path()).is_ok()).count()
    }
    pub fn stats(&self) -> Value {
        let slots = self.inner.slots.lock().unwrap();
        let (in_use, c) = (slots.iter().filter(|s| s.in_use).count(), self.inner.counters.lock().unwrap());
        json!({ "max_slots": self.inner.max_slots, "pooled_slots": slots.len(), "in_use_slots": in_use, "warm_hits": c.warm_hits, "warm_misses": c.warm_misses, "overflows": c.overflows, "prewarmed": c.prewarmed, "schema_hits": c.schema_hits, "schema_misses": c.schema_misses, "build_env_hits": c.build_env_hits, "build_env_misses": c.build_env_misses })
    }
}
