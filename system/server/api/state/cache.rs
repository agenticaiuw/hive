use crate::api::s;
use crate::{db::now, hive::Hive, http::{Req, Res}, ops};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex, OnceLock}};

pub(super) const TITLE_CAP: usize = 240;
pub(super) const OUTCOME_CAP: usize = 4096;
pub(super) const DASH_DONE_OUTCOME_CAP: usize = 320;
pub(super) const POPUP_OUTCOME_CAP: usize = 240;
pub(super) const WHY_CAP: usize = 320;
pub(super) const NEED_CAP: usize = 500;
pub(super) const OBJ_CAP: usize = 300;
const ALWAYS_ON_CACHE_TTL_MS: i64 = 15_000;
const STATE_CACHE_TTL_MS: i64 = 30_000;

pub(super) type StateCacheKey = (usize, PathBuf, bool, bool, bool, bool);
struct StateCacheEntry { key: StateCacheKey, ver: u64, at: i64, etag: String, raw: Arc<[u8]>, gz: Option<Arc<[u8]>> }
type AlwaysOnCacheMap = HashMap<(usize, PathBuf, bool), (i64, Value)>;
type DoneTimingStamp = (i64, i64, i64, i64, i64);
type DoneTimingCacheMap = HashMap<(usize, PathBuf, i64), (DoneTimingStamp, i64, i64, bool)>;

static STATE_CACHE: OnceLock<Mutex<Vec<StateCacheEntry>>> = OnceLock::new();
pub(super) static STATE_BUILD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
pub(super) static STATE_BUILD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ALWAYS_ON_CACHE: OnceLock<Mutex<AlwaysOnCacheMap>> = OnceLock::new();
static DONE_TIMING_CACHE: OnceLock<Mutex<DoneTimingCacheMap>> = OnceLock::new();

pub(in crate::api) fn etag_matches(req: &Req, etag: &str) -> bool {
    req.headers.get("if-none-match").is_some_and(|inm| inm.split(',').map(|x| x.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*"))
}

pub(super) fn client_wants_gzip(req: &Req) -> bool {
    req.peer != "cf-edge" && req.method != "HEAD" && req.headers.get("accept-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("gzip"))
}

pub(super) fn compress_state_gzip(raw: &[u8]) -> Option<Arc<[u8]>> {
    use std::io::Write;
    if raw.len() < 1024 { return None; }
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 4), flate2::Compression::fast());
    enc.write_all(raw).ok()?;
    enc.finish().ok().filter(|gz| gz.len() + 32 < raw.len()).map(Arc::from)
}

pub(super) fn state_res(etag: &str, raw: &[u8], gz: Option<&[u8]>) -> Res {
    if let Some(b) = gz { Res::new(200, "application/json", b).header("ETag", etag).header("Content-Encoding", "gzip").header("Vary", "Accept-Encoding") }
    else { Res::new(200, "application/json", raw).header("ETag", etag) }
}

#[cfg(test)]
pub(in crate::api) fn shift_state_cache_timestamp_for_test(hive: &Hive, delta_ms: i64) {
    if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() {
        for e in g.iter_mut().filter(|e| e.key.0 == hive as *const Hive as usize && e.key.1 == hive.state) {
            e.at = e.at.saturating_sub(delta_ms);
        }
    }
}

pub(in crate::api) fn handle_autonomy(hive: &Hive) -> Res {
    Res::json(&json!({"autonomy_mode": ops::autonomy_mode(hive), "approval_policies": ops::approval_policies(hive)}))
}

/// Returns the owner's last synced live device timezone `(iana, offset_mins, label)`.
pub fn owner_timezone_info(hive: &Hive) -> Option<(String, i32, String)> { hive.owner_timezone_info() }

fn header_ci<'a>(req: &'a Req, name: &str) -> Option<&'a str> {
    req.headers.get(name).or_else(|| req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)).map(String::as_str)
}

pub(super) fn sync_owner_timezone_from_req(hive: &Hive, req: &Req) {
    hive.sync_owner_timezone(header_ci(req, "x-hive-tz"), header_ci(req, "x-hive-tz-offset"));
}

pub(super) fn lookup_state_cache(cache_key: &StateCacheKey, ver: u64, waiter_req_at: Option<i64>) -> Option<(String, Arc<[u8]>, Option<Arc<[u8]>>)> {
    let cur = now();
    let g = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().ok()?;
    g.iter().find(|e| e.key == *cache_key && cur.saturating_sub(e.at) < STATE_CACHE_TTL_MS && (e.ver == ver || waiter_req_at.is_some_and(|r| e.at >= r))).map(|e| (e.etag.clone(), Arc::clone(&e.raw), e.gz.clone()))
}

pub(super) fn serve_cached_state(req: &Req, cache_key: &StateCacheKey, ver: u64, waiter_req_at: Option<i64>, wants_gzip: bool) -> Option<Res> {
    let (cached_etag, raw, cached_gz) = lookup_state_cache(cache_key, ver, waiter_req_at)?;
    if etag_matches(req, &cached_etag) { return Some(Res::new(304, "application/json", "").header("ETag", &cached_etag)); }
    let gz = if wants_gzip {
        cached_gz.or_else(|| {
            let built = compress_state_gzip(&raw)?;
            if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() {
                if let Some(e) = g.iter_mut().find(|e| e.key == *cache_key && e.etag == cached_etag) { e.gz = Some(Arc::clone(&built)); }
            }
            Some(built)
        })
    } else { None };
    Some(state_res(&cached_etag, &raw, gz.as_deref()))
}

pub(super) fn store_state_cache(cache_key: StateCacheKey, ver: u64, finished_at: i64, etag: String, raw: Arc<[u8]>, gz: Option<Arc<[u8]>>) {
    if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() {
        g.retain(|e| e.key != cache_key && finished_at.saturating_sub(e.at) < STATE_CACHE_TTL_MS);
        if g.len() >= 8 { g.remove(0); }
        g.push(StateCacheEntry { key: cache_key, ver, at: finished_at, etag, raw, gz });
    }
}

fn done_timing_stamp(task: &Value) -> DoneTimingStamp {
    (
        task["updated"].as_i64().unwrap_or(0),
        task["completed_at"].as_i64().unwrap_or(0),
        task["started_at"].as_i64().unwrap_or(0),
        task["active_ms"].as_i64().unwrap_or(0),
        task["human_wait_ms"].as_i64().unwrap_or(0),
    )
}

pub(super) fn enrich_tasks_timing_cached(hive: &Hive, tasks: &mut [Value], ts: i64, cacheable: bool) {
    if !cacheable { crate::hive::manager_autopsy::enrich_tasks_timing(hive, tasks, ts); return; }
    let hive_ptr = hive as *const Hive as usize;
    let (mut miss_indices, mut miss_stamps): (Vec<usize>, Vec<(i64, DoneTimingStamp)>) = (Vec::new(), Vec::new());
    if let Ok(g) = DONE_TIMING_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        for (idx, task) in tasks.iter_mut().enumerate() {
            let tid = task["id"].as_i64().unwrap_or(0);
            if tid > 0 && s(&task["status"]) == "done" {
                let stamp = done_timing_stamp(task);
                if let Some(&(cached_stamp, active_ms, human_wait_ms, paused)) = g.get(&(hive_ptr, hive.state.clone(), tid)) {
                    if cached_stamp == stamp {
                        task["active_ms"] = json!(active_ms); task["human_wait_ms"] = json!(human_wait_ms);
                        task["active_mins"] = json!(((active_ms as f64 / 60_000.0) * 100.0).round() / 100.0);
                        task["human_wait_mins"] = json!(((human_wait_ms as f64 / 60_000.0) * 100.0).round() / 100.0);
                        task["timing_paused"] = json!(paused);
                        continue;
                    }
                }
                miss_indices.push(idx); miss_stamps.push((tid, stamp));
            } else {
                miss_indices.push(idx); miss_stamps.push((0, (0, 0, 0, 0, 0)));
            }
        }
    } else { crate::hive::manager_autopsy::enrich_tasks_timing(hive, tasks, ts); return; }
    if miss_indices.is_empty() { return; }
    let mut miss_rows: Vec<Value> = miss_indices.iter().map(|&idx| tasks[idx].clone()).collect();
    crate::hive::manager_autopsy::enrich_tasks_timing(hive, &mut miss_rows, ts);
    if let Ok(mut g) = DONE_TIMING_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= 4096 { g.clear(); }
        for ((idx, (tid, stamp)), enriched) in miss_indices.into_iter().zip(miss_stamps).zip(miss_rows) {
            if tid > 0 { g.insert((hive_ptr, hive.state.clone(), tid), (stamp, enriched["active_ms"].as_i64().unwrap_or(0), enriched["human_wait_ms"].as_i64().unwrap_or(0), enriched["timing_paused"].as_bool().unwrap_or(false))); }
            tasks[idx] = enriched;
        }
    } else {
        for (idx, enriched) in miss_indices.into_iter().zip(miss_rows) { tasks[idx] = enriched; }
    }
}

pub(super) fn cached_always_on_agents(hive: &Hive, dash: bool, cacheable: bool) -> Value {
    let build = || if dash { crate::hive::manager::always_on_agents_summary(hive) } else { crate::hive::manager::always_on_agents(hive) };
    if !cacheable { return build(); }
    let (key, cur) = ((hive as *const Hive as usize, hive.state.clone(), dash), now());
    if let Ok(g) = ALWAYS_ON_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((at, val)) = g.get(&key) { if cur.saturating_sub(*at) < ALWAYS_ON_CACHE_TTL_MS { return val.clone(); } }
    }
    let val = build();
    if let Ok(mut g) = ALWAYS_ON_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= 8 { g.retain(|_, (at, _)| cur.saturating_sub(*at) < ALWAYS_ON_CACHE_TTL_MS); }
        g.insert(key, (now(), val.clone()));
    }
    val
}
