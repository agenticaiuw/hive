//! `/api/state`, `/api/autonomy`, subagent discovery across Codex/Claude/Antigravity/child Hive tasks, and live CLI provider quotas.
use super::{all_active_rules, hydrated_nodes, ok_or, rules_payload, s, task_device_label};
use crate::{args, db::now, hive::Hive, http::{Req, Res}, ops};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex, OnceLock}};

const TITLE_CAP: usize = 240; const OUTCOME_CAP: usize = 4096; const DASH_DONE_OUTCOME_CAP: usize = 320; const POPUP_OUTCOME_CAP: usize = 240; const WHY_CAP: usize = 320; const NEED_CAP: usize = 500; const OBJ_CAP: usize = 300;
const ALWAYS_ON_CACHE_TTL_MS: i64 = 15_000;
const STATE_CACHE_TTL_MS: i64 = 30_000;
type StateCacheKey = (usize, PathBuf, bool, bool, bool, bool);
struct StateCacheEntry { key: StateCacheKey, ver: u64, at: i64, etag: String, raw: Arc<[u8]>, gz: Option<Arc<[u8]>> }
type AlwaysOnCacheMap = HashMap<(usize, PathBuf, bool), (i64, Value)>;
type DoneTimingStamp = (i64, i64, i64, i64, i64);
type DoneTimingCacheMap = HashMap<(usize, PathBuf, i64), (DoneTimingStamp, i64, i64, bool)>;
static STATE_CACHE: OnceLock<Mutex<Vec<StateCacheEntry>>> = OnceLock::new();
static STATE_BUILD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static STATE_BUILD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ALWAYS_ON_CACHE: OnceLock<Mutex<AlwaysOnCacheMap>> = OnceLock::new();
static DONE_TIMING_CACHE: OnceLock<Mutex<DoneTimingCacheMap>> = OnceLock::new();
pub(super) fn etag_matches(req: &Req, etag: &str) -> bool { req.headers.get("if-none-match").is_some_and(|inm| inm.split(',').map(|x| x.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*")) }
fn client_wants_gzip(req: &Req) -> bool { req.peer != "cf-edge" && req.method != "HEAD" && req.headers.get("accept-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("gzip")) }
fn compress_state_gzip(raw: &[u8]) -> Option<Arc<[u8]>> {
    use std::io::Write;
    if raw.len() < 1024 { return None; }
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 4), flate2::Compression::fast());
    enc.write_all(raw).ok()?;
    enc.finish().ok().filter(|gz| gz.len() + 32 < raw.len()).map(Arc::from)
}
fn state_res(etag: &str, raw: &[u8], gz: Option<&[u8]>) -> Res {
    if let Some(b) = gz { Res::new(200, "application/json", b).header("ETag", etag).header("Content-Encoding", "gzip").header("Vary", "Accept-Encoding") } else { Res::new(200, "application/json", raw).header("ETag", etag) }
}
#[cfg(test)]
pub(super) fn shift_state_cache_timestamp_for_test(hive: &Hive, delta_ms: i64) {
    if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() { for e in g.iter_mut().filter(|e| e.key.0 == hive as *const Hive as usize && e.key.1 == hive.state) { e.at = e.at.saturating_sub(delta_ms); } }
}
pub(super) fn handle_autonomy(hive: &Hive) -> Res { Res::json(&json!({"autonomy_mode": ops::autonomy_mode(hive), "approval_policies": ops::approval_policies(hive)})) }

/// Returns the owner's last synced live device timezone `(iana, offset_mins, label)`.
pub fn owner_timezone_info(hive: &Hive) -> Option<(String, i32, String)> { hive.owner_timezone_info() }

fn header_ci<'a>(req: &'a Req, name: &str) -> Option<&'a str> {
    req.headers.get(name).or_else(|| req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)).map(String::as_str)
}

fn sync_owner_timezone_from_req(hive: &Hive, req: &Req) {
    hive.sync_owner_timezone(header_ci(req, "x-hive-tz"), header_ci(req, "x-hive-tz-offset"));
}

fn lookup_state_cache(cache_key: &StateCacheKey, ver: u64, waiter_req_at: Option<i64>) -> Option<(String, Arc<[u8]>, Option<Arc<[u8]>>)> {
    let cur = now();
    let g = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().ok()?;
    g.iter()
        .find(|e| {
            e.key == *cache_key
                && cur.saturating_sub(e.at) < STATE_CACHE_TTL_MS
                && (e.ver == ver || waiter_req_at.is_some_and(|r| e.at >= r))
        })
        .map(|e| (e.etag.clone(), Arc::clone(&e.raw), e.gz.clone()))
}

fn serve_cached_state(req: &Req, cache_key: &StateCacheKey, ver: u64, waiter_req_at: Option<i64>, wants_gzip: bool) -> Option<Res> {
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

fn store_state_cache(cache_key: StateCacheKey, ver: u64, finished_at: i64, etag: String, raw: Arc<[u8]>, gz: Option<Arc<[u8]>>) {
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

fn enrich_tasks_timing_cached(hive: &Hive, tasks: &mut [Value], ts: i64, cacheable: bool) {
    if !cacheable {
        crate::db::manager_autopsy::enrich_tasks_timing(hive, tasks, ts);
        return;
    }
    let hive_ptr = hive as *const Hive as usize;
    let mut miss_indices: Vec<usize> = Vec::new();
    let mut miss_stamps: Vec<(i64, DoneTimingStamp)> = Vec::new();
    if let Ok(g) = DONE_TIMING_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        for (idx, task) in tasks.iter_mut().enumerate() {
            let tid = task["id"].as_i64().unwrap_or(0);
            if tid > 0 && s(&task["status"]) == "done" {
                let stamp = done_timing_stamp(task);
                if let Some(&(cached_stamp, active_ms, human_wait_ms, paused)) = g.get(&(hive_ptr, hive.state.clone(), tid)) {
                    if cached_stamp == stamp {
                        task["active_ms"] = json!(active_ms);
                        task["human_wait_ms"] = json!(human_wait_ms);
                        task["active_mins"] = json!(((active_ms as f64 / 60_000.0) * 100.0).round() / 100.0);
                        task["human_wait_mins"] = json!(((human_wait_ms as f64 / 60_000.0) * 100.0).round() / 100.0);
                        task["timing_paused"] = json!(paused);
                        continue;
                    }
                }
                miss_indices.push(idx);
                miss_stamps.push((tid, stamp));
            } else {
                miss_indices.push(idx);
                miss_stamps.push((0, (0, 0, 0, 0, 0)));
            }
        }
    } else {
        crate::db::manager_autopsy::enrich_tasks_timing(hive, tasks, ts);
        return;
    }
    if miss_indices.is_empty() { return; }
    let mut miss_rows: Vec<Value> = miss_indices.iter().map(|&idx| tasks[idx].clone()).collect();
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut miss_rows, ts);
    if let Ok(mut g) = DONE_TIMING_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= 4096 { g.clear(); }
        for ((idx, (tid, stamp)), enriched) in miss_indices.into_iter().zip(miss_stamps).zip(miss_rows) {
            if tid > 0 {
                g.insert(
                    (hive_ptr, hive.state.clone(), tid),
                    (
                        stamp,
                        enriched["active_ms"].as_i64().unwrap_or(0),
                        enriched["human_wait_ms"].as_i64().unwrap_or(0),
                        enriched["timing_paused"].as_bool().unwrap_or(false),
                    ),
                );
            }
            tasks[idx] = enriched;
        }
    } else {
        for (idx, enriched) in miss_indices.into_iter().zip(miss_rows) {
            tasks[idx] = enriched;
        }
    }
}

fn cached_always_on_agents(hive: &Hive, dash: bool, cacheable: bool) -> Value {
    let build = || if dash { crate::db::manager::always_on_agents_summary(hive) } else { crate::db::manager::always_on_agents(hive) };
    if !cacheable { return build(); }
    let key = (hive as *const Hive as usize, hive.state.clone(), dash);
    let cur = now();
    if let Ok(g) = ALWAYS_ON_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((at, val)) = g.get(&key) {
            if cur.saturating_sub(*at) < ALWAYS_ON_CACHE_TTL_MS { return val.clone(); }
        }
    }
    let val = build();
    if let Ok(mut g) = ALWAYS_ON_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= 8 { g.retain(|_, (at, _)| cur.saturating_sub(*at) < ALWAYS_ON_CACHE_TTL_MS); }
        g.insert(key, (now(), val.clone()));
    }
    val
}

fn enrich_tasks_deps_batch(hive: &Hive, tasks: &mut [Value]) {
    let mut parsed: Vec<Vec<i64>> = Vec::with_capacity(tasks.len());
    let mut all_ids: Vec<i64> = Vec::new();
    for task in tasks.iter() {
        let dep_json = s(&task["depends_on_json"]);
        let dep_json = dep_json.trim();
        let deps = if task["depends_on"].as_i64().unwrap_or(0) > 0 || (!dep_json.is_empty() && dep_json != "[]") {
            hive.task_deps(task)
        } else {
            Vec::new()
        };
        all_ids.extend(deps.iter().copied());
        parsed.push(deps);
    }
    all_ids.sort_unstable();
    all_ids.dedup();
    let mut info: HashMap<i64, (String, String)> = HashMap::with_capacity(all_ids.len());
    for chunk in all_ids.chunks(400) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = format!("select id, title, status from tasks where id in ({in_list})");
        for r in hive.db.all(&sql, &[]) {
            if let Some(id) = r["id"].as_i64() {
                info.insert(id, (s(&r["title"]).trim().to_string(), s(&r["status"])));
            }
        }
    }
    for (task, deps) in tasks.iter_mut().zip(parsed) {
        if deps.is_empty() {
            task["blocked_by"] = json!([]);
            task["depends_on_ids"] = json!([]);
            task["depends_on_titles"] = json!([]);
            task["dropped_prereq_titles"] = json!([]);
            continue;
        }
        let (mut titles, mut dropped_titles, mut blocked_by) = (Vec::with_capacity(deps.len()), Vec::new(), Vec::new());
        for &d in &deps {
            if let Some((title, status)) = info.get(&d) {
                let lbl = if title.is_empty() { "Prerequisite".to_string() } else { title.clone() };
                if status == "dropped" { dropped_titles.push(lbl.clone()); }
                if status != "done" { blocked_by.push(d); }
                titles.push(lbl);
            } else {
                titles.push("Prerequisite".to_string());
                blocked_by.push(d);
            }
        }
        task["blocked_by"] = json!(blocked_by);
        task["depends_on_ids"] = json!(deps);
        task["depends_on_titles"] = json!(titles);
        task["dropped_prereq_titles"] = json!(dropped_titles);
    }
}

fn norm_named_project(raw: &str) -> String {
    let p = raw.trim();
    if ops::is_named_project(p) && !hive_protocol::is_ephemeral_workspace_dir(p) { p.to_string() } else { String::new() }
}

fn resolve_task_session_title(task: &Value, raw_st: &str, task_count: i64, agent_proj: &HashMap<i64, String>, proj_map: &HashMap<String, String>) -> String {
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let eff = if aid > 0 { agent_proj.get(&aid).cloned().unwrap_or_default() } else { norm_named_project(&s(&task["project"])) };
    let p_lbl = if eff.is_empty() { "" } else { proj_map.get(&eff.to_ascii_lowercase()).map(String::as_str).unwrap_or("") };
    let st = crate::hive::session_naming::resolve_agent_session_title(&s(&task["agent_session_title"]), raw_st, &eff, p_lbl, task_count);
    if !st.is_empty() { st } else { raw_st.to_string() }
}

fn aid_filter(aids: &[i64], col: &str) -> String {
    if aids.is_empty() { return "1=0".into(); }
    let mut ids = aids.to_vec(); ids.sort_unstable(); ids.dedup();
    format!("{col} IN ({})", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","))
}

fn batch_agent_task_counts(hive: &Hive, aids: &[i64]) -> (HashMap<i64, i64>, std::collections::HashSet<i64>) {
    let (mut counts, mut has_ck) = (HashMap::new(), std::collections::HashSet::new());
    if aids.is_empty() { return (counts, has_ck); }
    for r in hive.db.all(
        &format!("SELECT agent_id, sum(CASE WHEN coalesce(assignee,'agent')!='owner' THEN 1 ELSE 0 END) as n, max(CASE WHEN coalesce(mode,'worker')='checklist' THEN 1 ELSE 0 END) as ck FROM tasks WHERE {} AND status!='dropped' GROUP BY agent_id", aid_filter(aids, "agent_id")),
        &[],
    ) {
        if let Some(aid) = r["agent_id"].as_i64().filter(|&id| id > 0) {
            let n = r["n"].as_i64().unwrap_or(0);
            if n > 0 { counts.insert(aid, n); }
            if r["ck"].as_i64().unwrap_or(0) > 0 { has_ck.insert(aid); }
        }
    }
    (counts, has_ck)
}

fn canonical_agent_projects(tasks: &[Value]) -> HashMap<i64, String> {
    let mut out: HashMap<i64, String> = HashMap::new();
    for task in tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid <= 0 { continue; }
        let np = norm_named_project(&s(&task["project"]));
        if !np.is_empty() { out.entry(aid).or_insert(np); }
    }
    out
}

fn batch_agent_session_titles(hive: &Hive, aids: &[i64]) -> HashMap<i64, String> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(&format!("SELECT agent_id, title FROM (SELECT agent_id, title, row_number() OVER (PARTITION BY agent_id ORDER BY CASE WHEN lower(trim(title)) NOT LIKE 'acknowledge server-restart%' AND lower(trim(title)) NOT LIKE 'acknowledge restart%' THEN 0 ELSE 1 END, CASE WHEN title NOT LIKE '%??%' AND substr(trim(title),-1)!='?' THEN 0 ELSE 1 END, coalesce(nullif(at,0), id) ASC, id ASC) AS rn FROM tasks WHERE {} AND coalesce(assignee,'agent')!='owner' AND coalesce(quote,'')!='Imported session' AND status!='dropped' AND title IS NOT NULL AND trim(title)!='') WHERE rn=1", aid_filter(aids, "agent_id")), &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, s(&r["title"])))).collect()
}

fn batch_agent_call_stats(hive: &Hive, aids: &[i64]) -> HashMap<i64, (i64, i64)> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(&format!("SELECT agent_id, count(*) as total, coalesce(sum(CASE WHEN status='failed' THEN 1 ELSE 0 END), 0) as failed FROM calls WHERE {} GROUP BY agent_id", aid_filter(aids, "agent_id")), &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, (r["total"].as_i64().unwrap_or(0), r["failed"].as_i64().unwrap_or(0))))).collect()
}

fn batch_project_done_counts(hive: &Hive, projects: &[Value], lead_map: &HashMap<String, (i64, i64)>) -> HashMap<String, i64> {
    let rows = hive.db.all(
        "SELECT t.id, t.agent_id, trim(coalesce(t.project,'')) as project, coalesce(t.mode,'worker') as mode
         FROM tasks t
         LEFT JOIN agents a ON a.id=t.agent_id
         LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status='done'
           AND coalesce(t.quote,'')!='Imported session'
           AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!=''
           AND coalesce(a.role,'')!='subagent'
           AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
           AND (t.request_id=0 OR (
               (instr(coalesce(r.context,''), 'parent_task_id')=0 OR coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'monitor_task')=0 OR coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'handoff_from')=0 OR trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
           ))",
        &[],
    );
    let mut counts: HashMap<String, i64> = HashMap::new();
    for r in rows {
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&r["project"]), projects);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        if crate::hive::project_lead::is_named_project(&canon) {
            if let Some(&(lead_aid, lead_tid)) = lead_map.get(&key) {
                let aid = r["agent_id"].as_i64().unwrap_or(0);
                let tid = r["id"].as_i64().unwrap_or(0);
                let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
                if lead_aid > 0 && !is_lead { continue; }
            }
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

fn batch_project_timestamps(hive: &Hive, projects: &[Value]) -> (HashMap<String, i64>, HashMap<String, i64>) {
    let rows = hive.db.all(
        "SELECT trim(coalesce(t.project,'')) as project,
                max(coalesce(t.outcome_at,0)) as max_outcome_at,
                min(case when coalesce(t.at,0)>0 then t.at end) as min_at
         FROM tasks t
         LEFT JOIN agents a ON a.id=t.agent_id
         LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status!='dropped'
           AND coalesce(t.quote,'')!='Imported session'
           AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!=''
           AND coalesce(a.role,'')!='subagent'
           AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
           AND (t.request_id=0 OR (
               (instr(coalesce(r.context,''), 'parent_task_id')=0 OR coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'monitor_task')=0 OR coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'handoff_from')=0 OR trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
           ))
         GROUP BY trim(coalesce(t.project,''))",
        &[],
    );
    let (mut last_out, mut created): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    for r in rows {
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&r["project"]), projects);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        let mo = r["max_outcome_at"].as_i64().unwrap_or(0);
        if mo > 0 {
            let e = last_out.entry(key.clone()).or_insert(0);
            if mo > *e { *e = mo; }
        }
        if let Some(ma) = r["min_at"].as_i64().filter(|&v| v > 0) {
            created.entry(key).and_modify(|e| *e = (*e).min(ma)).or_insert(ma);
        }
    }
    (last_out, created)
}

fn batch_agent_runtime(hive: &Hive, aids: &[i64]) -> HashMap<i64, (bool, String, String)> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(
        &format!("SELECT agent_id, is_ext, exec_tgt, edit_dev FROM (
            SELECT t.agent_id,
                   CASE WHEN coalesce(a.role,'')='external' OR (coalesce(a.role,'')='' AND coalesce(t.mode,'')='external') THEN 1 ELSE 0 END AS is_ext,
                   CASE WHEN length(r.context)<=32768 AND instr(r.context,'execution_target')>0 THEN lower(trim(coalesce(json_extract(r.context,'$.execution_target'),''))) ELSE '' END AS exec_tgt,
                   CASE WHEN length(r.context)<=32768 AND instr(r.context,'edit_on_device')>0 THEN lower(trim(coalesce(json_extract(r.context,'$.edit_on_device'),''))) ELSE '' END AS edit_dev,
                   row_number() OVER (
                       PARTITION BY t.agent_id
                       ORDER BY CASE WHEN length(r.context)<=32768 AND instr(r.context,'execution_target')>0 AND trim(coalesce(json_extract(r.context,'$.execution_target'),''))!='' THEN 0 ELSE 1 END,
                                CASE WHEN coalesce(t.mode,'worker')!='checklist' THEN 0 ELSE 1 END,
                                CASE WHEN t.status IN ('working','needs','open','queued') THEN 0 ELSE 1 END,
                                coalesce(t.updated, t.at, 0) DESC, t.id DESC
                   ) AS rn
            FROM tasks t
            LEFT JOIN agents a ON a.id=t.agent_id
            LEFT JOIN requests r ON r.id=t.request_id
            WHERE {} AND t.status!='dropped' AND coalesce(t.assignee,'agent')!='owner' AND coalesce(t.quote,'')!='Imported session'
        ) WHERE rn=1", aid_filter(aids, "t.agent_id")),
        &[],
    ).into_iter().filter_map(|r| {
        let aid = r["agent_id"].as_i64()?;
        let exec_tgt = s(&r["exec_tgt"]);
        let edit_dev = s(&r["edit_dev"]);
        let is_ext = r["is_ext"].as_i64().unwrap_or(0) != 0;
        Some((aid, (is_ext, exec_tgt, edit_dev)))
    }).collect()
}

fn compact_state_object(mut o: Value, full: bool) -> Value {
    if full { return o; }
    let (kind, summary) = (s(&o["kind"]), hive_protocol::short(&s(&o["summary"]), 240));
    o["summary"] = json!(summary);
    if let Some(m) = o.as_object_mut() { m.remove("data_json"); m.remove("when_json"); }
    if let Some(orig) = o["origin"].as_object_mut() { for k in ["source", "context", "session_title"] { if let Some(v) = orig.get(k).and_then(Value::as_str).filter(|v| v.chars().count() > 200) { orig.insert(k.into(), json!(hive_protocol::short(v, 200))); } } }
    o["data"] = match kind.as_str() {
        "nudge" | "approval_allow" => {
            let mut out = serde_json::Map::new();
            for (k, v) in o["data"].as_object().into_iter().flatten().filter(|(k, _)| matches!(k.as_str(), "why" | "action" | "site" | "sites" | "text" | "suggestion" | "tool" | "pattern" | "task_id" | "request_id" | "_origin")) { out.insert(k.clone(), v.as_str().map_or_else(|| v.clone(), |t| json!(hive_protocol::short(t, OBJ_CAP)))); }
            Value::Object(out)
        }
        "note" => {
            let mut out = serde_json::Map::new();
            let txt = s(&o["data"]["text"]);
            out.insert("text".into(), json!(hive_protocol::short(if txt.is_empty() { &summary } else { &txt }, OBJ_CAP)));
            for k in ["task_id", "request_id", "_origin"] { if !o["data"][k].is_null() { out.insert(k.into(), o["data"][k].clone()); } }
            Value::Object(out)
        }
        "transcript" => { let txt = s(&o["data"]["text"]); json!({"text": hive_protocol::short(if txt.is_empty() { &summary } else { &txt }, OBJ_CAP)}) }
        _ => json!({"text": hive_protocol::short(&summary, OBJ_CAP)}),
    };
    o
}

fn compact_state_rule(mut r: Value, dash: bool, include_refs: bool) -> Value {
    if s(&r["code"]).chars().count() > 160 { r["code"] = json!("1"); }
    if let Some(m) = r.as_object_mut() { for k in ["quote", "verifier_kind", "verifier_config", "last_hit", "last_ack", "at", "archived_at", "superseded_by", "active", "utility", "dry_run_json", "dry_run"] { m.remove(k); } if dash && !include_refs { m.remove("code_refs"); } }
    r
}
fn compact_context_inject(raw: Option<&str>) -> Value {
    let Some(obj) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()).and_then(|v| v.as_object().cloned()) else { return Value::Null; };
    let mut out = serde_json::Map::new();
    if let Some(v) = obj.get("trigger").filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.trim().is_empty())) { out.insert("trigger".into(), v.clone()); }
    if let Some(v) = obj.get("note").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) { out.insert("note".into(), json!(hive_protocol::short(v, 160))); }
    if let Some(v) = obj.get("rule_ids").filter(|v| !v.is_null()) { out.insert("rule_ids".into(), v.clone()); } else if let Some(v) = obj.get("rules").filter(|v| !v.is_null()) { out.insert("rules".into(), v.clone()); }
    if let Some(v) = obj.get("count").filter(|v| !v.is_null()) { out.insert("count".into(), v.clone()); }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}
fn sum_agent_tokens(raw: &str) -> i64 {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw.trim()) else { return 0; };
    map.values().filter_map(|v| v.get("total").and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)))).fold(0i64, |a, t| a.saturating_add(t.max(0)))
}
fn flatten_node_meta(n: &mut Value) {
    let raw = s(&n["meta"]);
    let Some(m) = n.as_object_mut() else { return };
    m.remove("meta");
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
        for k in ["engine", "platform", "power"] {
            if let Some(v) = map.get(k).filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.is_empty())) { m.insert(k.into(), v.clone()); }
        }
    }
}
fn strip_empty_task_fields(task: &mut Value) {
    let is_needs = s(&task["status"]) == "needs";
    let Some(m) = task.as_object_mut() else { return };
    for k in ["blocked_by", "depends_on_ids", "depends_on_titles", "dropped_prereq_titles", "waiting_subagent_ids"] { if m.get(k).and_then(Value::as_array).is_some_and(Vec::is_empty) { m.remove(k); } }
    m.remove("depends_on_json");
    for k in ["external_ref", "handoff_from", "diff_stat", "source_node", "origin", "last_log", "last_log_who", "quote"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } }
    if !is_needs { for k in ["why", "need"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } } }
    for k in ["context_inject", "clarify"] { if m.get(k).is_some_and(Value::is_null) { m.remove(k); } }
}

fn is_system_service_task(task: &Value, raw_session_title: &str) -> bool {
    raw_session_title.starts_with("Index My Life (Incremental") || ["title", "agent_name", "session_title"].iter().any(|k| s(&task[k]).starts_with("Index My Life (Incremental"))
}

pub(super) fn handle_state_popup(hive: &Hive, req: &Req) -> Res {
    sync_owner_timezone_from_req(hive, req);
    let etag = format!("\"sp-{}\"", hive.state_ver());
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    let extra_ids: Vec<i64> = req.q("ids").split(',').filter_map(|x| x.trim().parse::<i64>().ok()).filter(|&n| n > 0).take(12).collect();
    let cols = r#"t.id,t.agent_id,coalesce(a.name,'') as agent_name,coalesce(a.role,'') as agent_role,coalesce(a.session_title,'') as agent_session_title,coalesce(t.mode,'worker') as mode,coalesce(t.assignee,'agent') as assignee,coalesce(t.due_at,0) as due_at,t.project,t.title,case when t.status='working' and a.status='idle' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and a.status='idle' then 'idle' else t.status end as status,substr(coalesce(t.progress,''),1,240) as progress,substr(coalesce(t.need,''),1,500) as need,substr(coalesce(t.why,''),1,320) as why,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,substr(coalesce(t.outcome,''),1,240) as outcome,coalesce(t.estimated_mins,0) as estimated_mins,coalesce(t.started_at,0) as started_at,coalesce(t.completed_at,0) as completed_at,coalesce(t.active_ms,0) as active_ms,coalesce(t.human_wait_ms,0) as human_wait_ms,coalesce(t.phase_changed_at,0) as phase_changed_at,t.updated,coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0) as parent_task_id,coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from,coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node,substr(l.text,1,240) as last_log,l.who as last_log_who from tasks t left join agents a on a.id=t.agent_id left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done') and text not like '%{"%' order by id desc limit 1)"#;
    let mut tasks = hive.db.all(&format!("select {cols} where coalesce(t.quote,'')!='Imported session' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0)=0 and t.status in ('working','open','needs','waiting_on') order by case when t.status='needs' then 0 else 1 end, t.updated desc, t.id desc limit 24"), &[]);
    let mut seen_agents = std::collections::HashSet::new();
    tasks.retain(|t| { let aid = t["agent_id"].as_i64().unwrap_or(0); aid == 0 || seen_agents.insert(aid) });
    for eid in &extra_ids { if !tasks.iter().any(|t| t["id"].as_i64() == Some(*eid)) { if let Some(row) = hive.db.get(&format!("select {cols} where t.id=? and t.status!='dropped'"), args!(*eid)) { tasks.push(row); } } }
    let pop_aids: Vec<i64> = tasks.iter().filter_map(|t| t["agent_id"].as_i64().filter(|&id| id > 0)).collect();
    let (agent_counts, session_titles) = if pop_aids.is_empty() { (HashMap::new(), HashMap::new()) } else { (batch_agent_task_counts(hive, &pop_aids).0, batch_agent_session_titles(hive, &pop_aids)) };
    let mut projects_list = ops::list_projects(hive);
    let lead_map = crate::hive::project_lead::annotate_projects_with_leads(hive, &mut projects_list);
    let proj_map: HashMap<String, String> = projects_list.iter().map(|p| (s(&p["slug"]).to_ascii_lowercase(), s(&p["title"]))).collect();
    let agent_canon_proj = canonical_agent_projects(&tasks);
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let raw_st = if aid > 0 { session_titles.get(&aid).cloned().unwrap_or_else(|| s(&task["title"])) } else { s(&task["title"]) };
        let task_count = if aid > 0 { agent_counts.get(&aid).copied().unwrap_or(0) } else if s(&task["assignee"]) == "owner" { 0 } else { 1 };
        task["session_title"] = json!(resolve_task_session_title(task, &raw_st, task_count, &agent_canon_proj, &proj_map));
        if let Some(m) = task.as_object_mut() { m.remove("agent_session_title"); }
        for (key, cap) in [("progress", 240usize), ("last_log", 240), ("need", NEED_CAP), ("outcome", POPUP_OUTCOME_CAP)] { if let Some(text) = task[key].as_str() { task[key] = json!(hive_protocol::short(ops::summary_text(text), cap)); } }
        task["origin"] = json!(hive_protocol::task_origin_label(&s(&task["source_node"])));
        let is_sub_row = task["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&task["agent_role"]) == "subagent" || s(&task["mode"]) == "subagent";
        let tid = task["id"].as_i64().unwrap_or(0);
        let has_apr = ops::has_pending_approval(hive, aid, tid);
        let eff_nk = if has_apr { "owner" } else { ops::row_needs_kind(task, is_sub_row) };
        task["needs_is_error"] = json!(ops::is_needs_error_row(task));
        task["needs_kind"] = json!(eff_nk);
        task["has_pending_approval"] = json!(has_apr);
        task["human_required"] = json!(s(&task["status"]) == "needs" && (has_apr || eff_nk == "owner"));
        task["is_system_service"] = json!(is_system_service_task(task, &raw_st));
    }
    crate::hive::project_lead::annotate_tasks_with_project_leads(&mut tasks, &projects_list, &lead_map);
    tasks.retain(|t| t["is_subagent"] != true || extra_ids.contains(&t["id"].as_i64().unwrap_or(0)));
    crate::hive::session_naming::disambiguate_session_titles(&mut tasks);
    let ts = now();
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut tasks, ts);
    Res::json(&json!({"now": ts, "tasks": tasks, "approvals": ops::list_approvals(hive, "pending")})).header("ETag", &etag)
}

pub(super) fn handle_state(hive: &Hive, req: &Req) -> Res {
    sync_owner_timezone_from_req(hive, req);
    let (dash, refs, full_objs) = (req.q("view") == "dashboard", req.q("include_refs") == "1", req.q("full_objects") == "1");
    let (ver, phone_on) = (hive.state_ver(), hive_phone::connected());
    let etag = format!("\"s-{ver}-{}-{}-{}-{}\"", usize::from(dash), usize::from(refs), usize::from(full_objs), usize::from(phone_on));
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    let (wants_gzip, cacheable) = (client_wants_gzip(req), hive.state.join("hive.db").is_file());
    let cache_key: StateCacheKey = (hive as *const Hive as usize, hive.state.clone(), dash, refs, full_objs, phone_on);
    if cacheable {
        if let Some(res) = serve_cached_state(req, &cache_key, ver, None, wants_gzip) { return res; }
    }
    // Singleflight guard: only coalesce on a mid-build ver bump if another thread actually built while we waited.
    let (req_at, seq_before) = (now(), STATE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire));
    let _build_guard = cacheable.then(|| STATE_BUILD_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner()));
    let (ver, phone_on) = (hive.state_ver(), hive_phone::connected());
    let etag = format!("\"s-{ver}-{}-{}-{}-{}\"", usize::from(dash), usize::from(refs), usize::from(full_objs), usize::from(phone_on));
    let cache_key: StateCacheKey = (hive as *const Hive as usize, hive.state.clone(), dash, refs, full_objs, phone_on);
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    if cacheable {
        let waiter_at = (STATE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire) != seq_before).then_some(req_at);
        if let Some(res) = serve_cached_state(req, &cache_key, ver, waiter_at, wants_gzip) { return res; }
    }
    let planning_folders = hive.planning_folders();
    let mut projects_list = ops::list_projects(hive);
    let archived_projects = ops::archived_project_keys(hive);
    let lead_map = crate::hive::project_lead::annotate_projects_with_leads(hive, &mut projects_list);
    let mut tasks = hive.db.all(r#"select t.id,t.request_id,t.project,substr(coalesce(t.title,''),1,256) as title,substr(coalesce(t.quote,''),1,240) as quote,t.nodes,t.level,case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')!='checklist' then 'idle' else t.status end as status,t.agent_id,coalesce(a.role,'') as agent_role,coalesce(a.kind,'') as agent_kind,coalesce(a.name,'') as agent_name,coalesce(a.session_title,'') as agent_session_title,coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model,coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort,substr(coalesce(t.outcome,''),1,4096) as outcome,length(coalesce(t.outcome,'')) as outcome_len,case when length(trim(coalesce(t.outcome_html,'')))>0 then 1 else 0 end as has_outcome_html,case when length(trim(coalesce(t.outcome_diff,'')))>0 then 1 else 0 end as has_outcome_diff,(select count(*) from task_outcome_revisions orv where orv.task_id=t.id) as outcome_rev_count,case when length(trim(coalesce(t.controls_json,'')))>0 then 1 else 0 end as has_controls,substr(coalesce(t.why,''),1,320) as why,substr(coalesce(t.need,''),1,500) as need,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,t.at,t.updated,coalesce(t.outcome_at,0) as outcome_at,coalesce(t.reviewed_at,0) as reviewed_at,coalesce(t.checked_at,0) as checked_at,coalesce(t.checked_log_id,0) as checked_log_id,coalesce(t.pinned,0) as pinned,(select count(*) from log ml where ml.task_id=t.id and ml.id>max(coalesce(t.checked_log_id,0), coalesce((select max(ol.id) from log ol where ol.task_id=t.id and ol.who='owner'),0)) and ml.who in ('agent','done','needs you','handoff') and ml.text not like '%{"%') as unread_updates,case when t.agent_id>0 and coalesce(a.role,'')='external' and coalesce(a.status,'')!='working' then (select count(*) from messages pm where pm.to_agent=t.agent_id and pm.kind='inbox' and pm.seen=0 and pm.at >= (strftime('%s','now')*1000 - 86400000)) else 0 end as pending_inbox_count,t.every,t.depends_on,coalesce(t.depends_on_json,'') as depends_on_json,coalesce(t.follows_up_id,0) as follows_up_id,coalesce(t.thread_root_id,0) as thread_root_id,coalesce(t.estimated_mins,0) as estimated_mins,coalesce(t.started_at,0) as started_at,coalesce(t.completed_at,0) as completed_at,coalesce(t.active_ms,0) as active_ms,coalesce(t.human_wait_ms,0) as human_wait_ms,coalesce(t.phase_changed_at,0) as phase_changed_at,coalesce(t.assignee,'agent') as assignee,coalesce(t.due_at,0) as due_at,t.continue_agent,t.external_ref,substr(coalesce(t.progress,''),1,240) as progress,t.provider,coalesce(t.mode,'worker') as mode,case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view,coalesce(t.view_rev,0) as view_rev,coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) as parent_task_id,coalesce(json_extract(r.context,'$.handoff_from'), '') as handoff_from,coalesce(r.node, '') as source_node,(select count(*) from log where task_id=t.id and who='check' and lower(text) like 'pass%') as checks_passed,(select count(*) from log where task_id=t.id and who='check' and lower(text) not like 'pass%') as checks_failed,substr(coalesce((select text from log where task_id=t.id and who='diff' order by id desc limit 1),''),1,240) as diff_stat,(select text from log where task_id=t.id and who='context' order by id desc limit 1) as context_inject,(select max(id) from log where task_id=t.id and agent_id>0 and who in ('agent','done','needs you')) as latest_message,substr(l.text,1,240) as last_log,l.who as last_log_who from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done') and text not like '%{"%' order by id desc limit 1) where coalesce(t.quote,'')!='Imported session' and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and (t.status!='done' or coalesce(t.pinned,0)=1 or t.id in (with active_agents as (select distinct agent_id from tasks where agent_id>0 and status!='dropped' and (status!='done' or updated > (strftime('%s','now')*1000 - 7*86400000)) union select lead_agent_id from projects where coalesce(lead_agent_id,0)>0), capped_done as (select id from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='subagent' and agent_id in (select agent_id from active_agents) and (coalesce(reviewed_at,0) <= 0 or coalesce(reviewed_at,0) < coalesce(updated,0)) union select id from (select id, row_number() over (partition by agent_id order by updated desc, id desc) as rn from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='subagent' and agent_id in (select agent_id from active_agents) and coalesce(reviewed_at,0) > 0 and coalesce(reviewed_at,0) >= coalesce(updated,0)) where rn <= 15) select id from capped_done) or t.id in (select max(id) from tasks where status='done' and coalesce(mode,'worker')!='checklist' and coalesce(quote,'')!='Imported session' group by case when agent_id>0 then 'a'||agent_id else 't'||id end order by max(updated) desc, max(id) desc limit 40)) order by t.id desc"#, &[]);
    if !archived_projects.is_empty() {
        tasks.retain(|t| {
            let raw = s(&t["project"]).trim().to_ascii_lowercase();
            let norm = crate::db::canonical_folder(&s(&t["project"])).trim_end_matches('/').to_ascii_lowercase();
            !archived_projects.contains(&raw) && (norm.is_empty() || !archived_projects.contains(&norm))
        });
    }
    let task_aids: Vec<i64> = tasks.iter().filter_map(|t| t["agent_id"].as_i64().filter(|&id| id > 0)).collect();
    let ((agent_counts, agents_with_checklists), session_titles, call_stats, proj_done_counts, agent_runtime) = (batch_agent_task_counts(hive, &task_aids), batch_agent_session_titles(hive, &task_aids), batch_agent_call_stats(hive, &task_aids), batch_project_done_counts(hive, &projects_list, &lead_map), batch_agent_runtime(hive, &task_aids));
    let (db_proj_last_outcome, db_proj_created) = batch_project_timestamps(hive, &projects_list);
    let mut nodes = hydrated_nodes(hive);
    for n in &mut nodes { flatten_node_meta(n); }
    let pending_approvals = ops::list_approvals(hive, "pending");
    let pending_apr_tasks: std::collections::HashSet<i64> = pending_approvals.iter().filter_map(|a| a["task_id"].as_i64()).filter(|&id| id > 0).collect();
    let pending_apr_agents: std::collections::HashSet<i64> = pending_approvals.iter().filter(|a| a["task_id"].as_i64().unwrap_or(0) <= 0).filter_map(|a| a["agent_id"].as_i64()).filter(|&id| id > 0).collect();
    let open_followups = ops::batch_open_non_blocking_followups(hive);
    let proj_map: HashMap<String, String> = projects_list.iter().map(|p| (s(&p["slug"]).to_ascii_lowercase(), s(&p["title"]))).collect();
    let agent_canon_proj = canonical_agent_projects(&tasks);
    enrich_tasks_deps_batch(hive, &mut tasks);
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let raw_st = if aid > 0 { session_titles.get(&aid).cloned().unwrap_or_else(|| s(&task["title"])) } else { s(&task["title"]) };
        let task_count = if aid > 0 { agent_counts.get(&aid).copied().unwrap_or(0) } else if s(&task["assignee"]) == "owner" { 0 } else { 1 };
        let (tool_calls, tool_errors) = if aid > 0 { call_stats.get(&aid).copied().unwrap_or((0, 0)) } else { (0, 0) };
        task["tool_calls"] = json!(tool_calls);
        task["tool_errors"] = json!(tool_errors);
        task["session_title"] = json!(resolve_task_session_title(task, &raw_st, task_count, &agent_canon_proj, &proj_map));
        if let Some(m) = task.as_object_mut() { m.remove("agent_session_title"); }
        if let Some(title) = task["title"].as_str().filter(|t| t.chars().count() > TITLE_CAP) { task["title"] = json!(hive_protocol::short(title, TITLE_CAP)); }
        let (is_ck, out_len, raw_out, rev_count) = (s(&task["mode"]) == "checklist", task["outcome_len"].as_i64().unwrap_or(0), s(&task["outcome"]), task["outcome_rev_count"].as_i64().unwrap_or(0));
        let has_rich = task["has_outcome_html"].as_i64().unwrap_or(0) != 0 || task["has_outcome_diff"].as_i64().unwrap_or(0) != 0 || task["has_controls"].as_i64().unwrap_or(0) != 0;
        let is_read_done = s(&task["status"]) == "done" && { let (rev, upd) = (task["reviewed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0)); rev > 0 && rev >= upd };
        let cap = if dash && is_read_done { DASH_DONE_OUTCOME_CAP } else { OUTCOME_CAP };
        if out_len <= cap as i64 {
            task["outcome"] = json!(raw_out);
            task["outcome_complete"] = json!(!has_rich && rev_count == 0);
        } else {
            let clean_out = if is_ck { raw_out } else { ops::summary_text(&raw_out).to_owned() };
            task["outcome"] = json!(hive_protocol::short(&clean_out, cap));
            task["outcome_complete"] = json!(false);
        }
        if let Some(m) = task.as_object_mut() { m.remove("outcome_len"); m.remove("has_controls"); }
        for (key, cap) in [("progress", 240usize), ("last_log", 240), ("need", NEED_CAP)] { if let Some(text) = task[key].as_str() { task[key] = json!(hive_protocol::short(ops::summary_text(text), cap)); } }
        if let Some(w) = task["why"].as_str() { task["why"] = json!(hive_protocol::short(w.trim(), WHY_CAP)); }
        let (sess_ext, exec_tgt, edit_dev) = if aid > 0 { agent_runtime.get(&aid).cloned().unwrap_or((false, String::new(), String::new())) } else { (false, String::new(), String::new()) };
        let eff_ext = if aid > 0 && !s(&task["agent_role"]).trim().is_empty() { s(&task["agent_role"]).trim() == "external" } else { s(&task["mode"]).trim() == "external" || sess_ext };
        task["session_is_external"] = json!(eff_ext);
        if !exec_tgt.is_empty() { task["execution_target"] = json!(exec_tgt); }
        if !edit_dev.is_empty() { task["edit_on_device"] = json!(edit_dev); }
        task["device"] = json!(task_device_label(task, &nodes)); task["origin"] = json!(hive_protocol::task_origin_label(&s(&task["source_node"])));
        let (is_err, tid) = (ops::is_needs_error_row(task), task["id"].as_i64().unwrap_or(0));
        let is_sub_row = task["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&task["agent_role"]) == "subagent" || s(&task["mode"]) == "subagent";
        let has_apr = (tid > 0 && pending_apr_tasks.contains(&tid)) || (aid > 0 && pending_apr_agents.contains(&aid));
        let st_str = s(&task["status"]);
        let eff_nk = if st_str == "idle" { "" } else if has_apr { "owner" } else { ops::row_needs_kind(task, is_sub_row) };
        task["needs_is_error"] = json!(is_err);
        task["needs_kind"] = json!(eff_nk);
        task["human_required"] = json!(st_str == "needs" && (has_apr || eff_nk == "owner"));
        task["is_system_service"] = json!(is_system_service_task(task, &raw_st)); task["has_custom_view"] = json!(task["has_view"] == 1); task["has_pending_approval"] = json!(has_apr);
        if s(&task["status"]) == "needs" {
            if has_apr { task["clarify"] = Value::Null; task["workspace_decision"] = json!(false); } else {
                task["clarify"] = ops::open_clarify_for(hive, tid);
                if !is_err {
                    task["has_view"] = json!(1);
                    if let Some(row) = hive.db.get("select agent_id,updated,view_html,view_state from tasks where id=?", args!(tid)) {
                        let custom = crate::db::catchup_view::custom_task_view(hive, &row);
                        task["has_custom_view"] = json!(!custom.trim().is_empty());
                        task["workspace_decision"] = json!(crate::db::catchup_view::needs_decision(&custom, &s(&row["view_state"]), &task["clarify"]));
                    }
                }
            }
        } else if s(&task["status"]) == "done" && !has_apr {
            if let Some(fu) = open_followups.get(&tid) {
                task["follow_up"] = fu.clone();
            }
        }
        if s(&task["status"]) == "waiting_on" {
            let prog_cur = s(&task["progress"]);
            if prog_cur.to_ascii_lowercase().starts_with("waiting on #") {
                let deps = hive.task_deps(task);
                if let Some(lbl) = hive.dep_wait_label(&hive.unresolved_deps(&deps), &s(&task["project"])) {
                    task["progress"] = json!(lbl);
                }
            }
        }
        task["context_inject"] = compact_context_inject(task["context_inject"].as_str());
    }
    crate::hive::project_lead::annotate_tasks_with_project_leads(&mut tasks, &projects_list, &lead_map);
    let mut working_ck_agents: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for task in &tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 && s(&task["mode"]) == "checklist" && s(&task["status"]) == "working" && s(&task["assignee"]) != "owner" && task["is_subagent"] != true {
            working_ck_agents.insert(aid);
        }
    }
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let mode = s(&task["mode"]);
        let is_root = aid > 0
            && s(&task["assignee"]) != "owner"
            && task["is_subagent"] != true
            && ((!matches!(mode.as_str(), "checklist" | "external") && agents_with_checklists.contains(&aid))
                || (mode == "external" && s(&task["status"]) == "working" && working_ck_agents.contains(&aid)));
        task["is_session_root"] = json!(is_root);
    }
    // Enforce strict 1:1 subagent-to-In-progress parity on visible checklist/external tasks.
    let ts_cap = now();
    hive.project_state_subagent_parity(&mut tasks);
    let mut working_by_agent: HashMap<i64, Vec<(usize, Option<String>, i64, i64)>> = HashMap::new();
    for (idx, task) in tasks.iter().enumerate() {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let mode = s(&task["mode"]);
        if s(&task["status"]) == "working" && s(&task["assignee"]) != "owner" && task["is_subagent"] != true && task["is_session_root"] != true && matches!(mode.as_str(), "checklist" | "external") {
            let tid = task["id"].as_i64().unwrap_or(0);
            let owner_key = (aid > 0).then(|| hive.active_subagent_owner_key(tid, ts_cap)).flatten();
            working_by_agent.entry(aid).or_default().push((idx, owner_key, task["updated"].as_i64().unwrap_or(0).max(task["started_at"].as_i64().unwrap_or(0)), tid));
        }
    }
    for (aid, mut rows) in working_by_agent {
        if aid <= 0 {
            for (idx, _, _, _) in rows {
                if s(&tasks[idx]["mode"]) == "checklist" { tasks[idx]["status"] = json!(if tasks[idx]["blocked_by"].as_array().is_some_and(|a| !a.is_empty()) { "waiting_on" } else { "open" }); }
            }
            continue;
        }
        let extra_ids = live_transcript_subagent_ids(hive, aid);
        let ag_row = hive.db.get("select status, role, kind from agents where id=?", args!(aid));
        let agent_working = hive.is_agent_running(aid) || ag_row.as_ref().is_some_and(|r| s(&r["status"]) == "working");
        let is_ext = ag_row.as_ref().is_some_and(|r| s(&r["role"]) == "external" || s(&r["kind"]) == "claude") || rows.iter().any(|&(i, _, _, _)| s(&tasks[i]["mode"]) == "external");
        let (cap, allow_non_sub, _) = hive.session_parity_cap(aid, is_ext, agent_working, &extra_ids);
        rows.sort_by_key(|&(_, ref ok, act, tid)| std::cmp::Reverse((ok.is_some(), act, tid)));
        let (mut kept, mut non_sub_kept, mut seen_subs) = (0usize, 0usize, std::collections::HashSet::<String>::new());
        for (idx, ok, _, _) in rows {
            if ok.as_ref().is_some_and(|k| !seen_subs.insert(k.clone())) || (ok.is_none() && allow_non_sub && non_sub_kept >= 1) || kept >= cap {
                tasks[idx]["status"] = json!(if tasks[idx]["blocked_by"].as_array().is_some_and(|a| !a.is_empty()) { "waiting_on" } else { "open" });
            } else { kept += 1; if ok.is_none() { non_sub_kept += 1; } }
        }
    }
    // Sidebar unread_done_count must strictly match the visible non-subagent, non-owner, non-system, non-session-root done tasks returned in `tasks`.
    let (mut visible_done_counts, mut visible_unread_counts): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    let (mut visible_last_outcome, mut visible_created): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    for task in &tasks {
        if s(&task["assignee"]) == "owner" || task["is_subagent"] == true || task["is_system_service"] == true { continue; }
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&task["project"]), &projects_list);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        let oa = task["outcome_at"].as_i64().unwrap_or(0);
        if oa > 0 { visible_last_outcome.entry(key.clone()).and_modify(|e| *e = (*e).max(oa)).or_insert(oa); }
        if let Some(at_v) = task["at"].as_i64().filter(|&v| v > 0) {
            visible_created.entry(key.clone()).and_modify(|e| *e = (*e).min(at_v)).or_insert(at_v);
        }
        if s(&task["status"]) != "done" || task["is_session_root"] == true { continue; }
        if crate::hive::project_lead::is_named_project(&canon) {
            if let Some(&(lead_aid, lead_tid)) = lead_map.get(&key) {
                let aid = task["agent_id"].as_i64().unwrap_or(0);
                let tid = task["id"].as_i64().unwrap_or(0);
                let is_primary = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
                if lead_aid > 0 && !is_primary { continue; }
            }
        }
        *visible_done_counts.entry(key.clone()).or_insert(0) += 1;
        let (reviewed, updated) = (task["reviewed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0));
        if !(reviewed > 0 && reviewed >= updated) { *visible_unread_counts.entry(key).or_insert(0) += 1; }
    }
    let listed_project_keys: std::collections::HashSet<String> = projects_list.iter().map(|p| s(&p["slug"]).trim().to_ascii_lowercase()).filter(|k| !k.is_empty()).collect();
    let agents_with_waiting_child: std::collections::HashSet<i64> = tasks.iter().filter_map(|t| {
        let aid = t["agent_id"].as_i64().unwrap_or(0);
        (aid > 0 && t["is_session_root"] != true && t["is_subagent"] != true && s(&t["status"]) == "needs" && t["human_required"] == true).then_some(aid)
    }).collect();
    let (mut project_waiting_counts, mut project_subagent_waiting_counts): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    let mut counted_waiting_tids: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for task in &tasks {
        let tid = task["id"].as_i64().unwrap_or(0);
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if tid <= 0 || task["is_system_service"] == true || s(&task["assignee"]) == "owner" { continue; }
        if task["is_session_root"] == true && agents_with_waiting_child.contains(&aid) { continue; }
        if s(&task["status"]) != "needs" || task["human_required"] != true { continue; }
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&task["project"]), &projects_list);
        let key = canon.trim().to_ascii_lowercase();
        if key.is_empty() || !listed_project_keys.contains(&key) || !counted_waiting_tids.insert(tid) { continue; }
        *project_waiting_counts.entry(key.clone()).or_insert(0) += 1;
        if task["is_subagent"] == true {
            *project_subagent_waiting_counts.entry(key).or_insert(0) += 1;
        }
    }
    let mut waiting_counts_map = serde_json::Map::new();
    let mut home_waiting_count: i64 = 0;
    for p in &mut projects_list {
        let slug = s(&p["slug"]);
        let key = slug.trim().to_ascii_lowercase();
        let vis_done = visible_done_counts.get(&key).copied().unwrap_or(0);
        let wc = project_waiting_counts.get(&key).copied().unwrap_or(0);
        let sub_wc = project_subagent_waiting_counts.get(&key).copied().unwrap_or(0);
        p["primary_agent_id"] = json!(lead_map.get(&key).map(|&(aid, _)| aid).unwrap_or(0));
        p["done_count"] = json!(proj_done_counts.get(&key).copied().unwrap_or(0).max(vis_done));
        p["unread_done_count"] = json!(visible_unread_counts.get(&key).copied().unwrap_or(0));
        p["waiting_count"] = json!(wc);
        p["subagent_owner_waiting_count"] = json!(sub_wc);
        if !slug.is_empty() { waiting_counts_map.insert(slug, json!(wc)); }
        home_waiting_count += wc;
        let last_out = visible_last_outcome.get(&key).copied().unwrap_or(0).max(db_proj_last_outcome.get(&key).copied().unwrap_or(0));
        p["last_outcome_at"] = json!(last_out);
        let created_at = match (
            visible_created.get(&key).copied().filter(|&v| v > 0),
            db_proj_created.get(&key).copied().filter(|&v| v > 0),
        ) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => p["updated"].as_i64().unwrap_or(0),
        };
        p["created_at"] = json!(created_at);
    }
    crate::hive::session_naming::disambiguate_session_titles(&mut tasks);
    let ts = now();
    enrich_tasks_timing_cached(hive, &mut tasks, ts, cacheable);
    {
        let (mut live_sub_act, mut live_sub_by_target, mut live_sub_start, mut live_sub_start_by_target): (HashMap<i64, i64>, HashMap<i64, i64>, HashMap<i64, i64>, HashMap<i64, i64>) = Default::default();
        for task in &tasks {
            let is_sub = task["is_subagent"] == true || task["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&task["agent_role"]) == "subagent" || s(&task["mode"]) == "subagent";
            if !is_sub || s(&task["status"]) != "working" { continue; }
            let (sid, act) = (task["id"].as_i64().unwrap_or(0), task["active_ms"].as_i64().unwrap_or(0).max(0));
            let s_start = task["started_at"].as_i64().filter(|&v| v > 0).or_else(|| task["at"].as_i64().filter(|&v| v > 0)).unwrap_or(0);
            if sid > 0 { live_sub_act.insert(sid, act); if s_start > 0 { live_sub_start.insert(sid, s_start); } }
            for t in task["target_task_ids"].as_array().into_iter().flatten() {
                if let Some(ttid) = t.as_i64().filter(|&n| n > 0) {
                    live_sub_by_target.entry(ttid).and_modify(|e| *e = (*e).max(act)).or_insert(act);
                    if s_start > 0 { live_sub_start_by_target.entry(ttid).and_modify(|e| *e = (*e).min(s_start)).or_insert(s_start); }
                }
            }
        }
        if !live_sub_act.is_empty() {
            for task in &mut tasks {
                let st_cur = s(&task["status"]);
                if !matches!(st_cur.as_str(), "waiting_on" | "working") { continue; }
                let tid = task["id"].as_i64().unwrap_or(0);
                let (mut sub_act, mut sub_s) = (live_sub_by_target.get(&tid).copied(), live_sub_start_by_target.get(&tid).copied());
                if sub_act.is_none() || sub_s.is_none() {
                    for d in task["depends_on_ids"].as_array().into_iter().flatten() {
                        if let Some(did) = d.as_i64() {
                            if let Some(&a) = live_sub_act.get(&did) { sub_act = Some(sub_act.map_or(a, |p| p.max(a))); }
                            if let Some(&ss) = live_sub_start.get(&did) { sub_s = Some(sub_s.map_or(ss, |p| p.min(ss))); }
                        }
                    }
                }
                if let Some(ss) = sub_s.filter(|&v| v > 0) { let cur_s = task["started_at"].as_i64().unwrap_or(0); if cur_s <= 0 || ss < cur_s { task["started_at"] = json!(ss); } }
                if st_cur == "waiting_on" {
                    if let Some(sa) = sub_act {
                        task["timing_paused"] = json!(false);
                        if sa > 0 { let total_act = task["active_ms"].as_i64().unwrap_or(0).max(0) + sa; task["active_ms"] = json!(total_act); task["active_mins"] = json!(((total_act as f64 / 60_000.0) * 100.0).round() / 100.0); }
                    }
                }
            }
        }
    }
    for task in &mut tasks { strip_empty_task_fields(task); }
    let mut agents = hive.db.all("select a.id,a.task_id,a.kind,a.role,a.name,a.status,a.at,a.updated,a.model,a.effort,a.usage,case when t.title is null then null else substr(t.title,1,256) end as title from agents a left join tasks t on t.id=a.task_id where (a.kind!='claude' or exists (select 1 from tasks real where real.agent_id=a.id and coalesce(real.quote,'')!='Imported session' and coalesce(real.assignee,'agent')!='owner')) and (a.status in ('working','idle') or exists (select 1 from tasks q where q.agent_id=a.id and coalesce(q.assignee,'agent')!='owner' and q.status in ('queued','waiting_on'))) order by a.id desc", &[]);
    for a in &mut agents {
        let tokens = sum_agent_tokens(&s(&a["usage"]));
        if let Some(m) = a.as_object_mut() { m.remove("usage"); m.insert("tokens".into(), json!(tokens)); }
        if let Some(title) = a["title"].as_str().filter(|t| t.chars().count() > TITLE_CAP) { a["title"] = json!(hive_protocol::short(title, TITLE_CAP)); }
    }
    let always_on = cached_always_on_agents(hive, dash, cacheable);
    let owner_tz = owner_timezone_info(hive).map(|(iana, offset_mins, label)| json!({"iana": iana, "offset_mins": offset_mins, "label": label})).unwrap_or(Value::Null);
    let objs = |kind: &str, st: &str, lim: i64, full: bool| -> Vec<Value> { ops::list_objects(hive, kind, "", st, "", lim).into_iter().map(|o| compact_state_object(o, full)).collect() };
    let body = serde_json::to_vec(&json!({
        "version": hive.version, "planning": !planning_folders.is_empty(), "planning_folders": planning_folders, "projects": projects_list, "locks": hive.locks(), "now": ts, "owner_tz": owner_tz,
        "always_on_agents": always_on, "waiting_counts": Value::Object(waiting_counts_map), "home_waiting_count": home_waiting_count,
        "developer_mode": hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[]).is_some_and(|r| r["e"] == 1 || r["e"] == true),
        "anti_slop_ui_verification": crate::db::settings_catalog::anti_slop_ui_verification_enabled(hive),
        "tasks": tasks, "approvals": pending_approvals, "auto_allows": objs("approval_allow", "open", 40, false), "approval_policies": ops::approval_policies(hive), "autonomy_mode": ops::autonomy_mode(hive),
        "rules": rules_payload(hive, all_active_rules(hive), "", "", refs).into_iter().map(|r| compact_state_rule(r, dash, refs)).collect::<Vec<_>>(),
        "rules_review_counts": {"proposed": crate::db::rule_proposals::count_proposed_rules(hive), "triage": crate::db::rule_triage::count_triage_clusters(hive)},
        "objects": objs("", "", 60, full_objs), "nudges": objs("nudge", "open", 6, false), "object_kinds": ops::object_kinds_summary(hive), "apps": ops::list_apps(hive),
        "agents": agents, "nodes": nodes, "requests": if dash { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
    })).unwrap_or_default();
    let raw: Arc<[u8]> = Arc::from(body);
    let gz = if wants_gzip { compress_state_gzip(&raw) } else { None };
    if cacheable { store_state_cache(cache_key, ver, now(), etag.clone(), Arc::clone(&raw), gz.clone()); STATE_BUILD_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release); }
    state_res(&etag, &raw, gz.as_deref())
}

fn codex_homes(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![hive.state.join("codex")];
    for (k, v) in crate::setup::engine_env(&hive.state, "codex") { if k == "CODEX_HOME" && !v.is_empty() { dirs.insert(0, std::path::PathBuf::from(v)); } }
    if let Ok(home) = std::env::var("HOME") { dirs.push(std::path::PathBuf::from(home).join(".codex")); }
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter().filter(|d| d.is_dir() && seen.insert(d.clone())).collect()
}
fn is_generic_sub_summary(v: &str) -> bool { matches!(v.trim().to_ascii_lowercase().as_str(), "" | "completed" | "inprogress" | "in_progress" | "running" | "working" | "done" | "pending" | "closed") }

pub(super) fn subagent_tail_activity(path: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let (len, mut buf) = (f.metadata().map(|m| m.len()).unwrap_or(0), Vec::new());
    if len == 0 || f.seek(SeekFrom::Start(len.saturating_sub(131_072))).is_err() || f.read_to_end(&mut buf).is_err() { return String::new(); }
    for line in String::from_utf8_lossy(&buf).lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let payload = if v["payload"].is_object() { &v["payload"] } else { &v };
        if payload["type"].as_str().is_some_and(|t| t == "agent_message" || (t == "message" && s(&payload["role"]) == "assistant")) {
            let msg = payload["message"].as_str().map(str::to_string).unwrap_or_else(|| payload["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" "));
            if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
        }
        if v["type"] == "assistant" { for b in v["message"]["content"].as_array().into_iter().flatten().rev().filter(|b| b["type"] == "text") { if let Some(clean) = s(&b["text"]).lines().map(str::trim).find(|l| !l.is_empty()) { return hive_protocol::short(clean, 140); } } }
        if v["type"] == "PLANNER_RESPONSE" {
            if let Some(clean) = s(&v["content"]).lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            for tc in v["tool_calls"].as_array().into_iter().flatten().rev().filter(|tc| tc["name"] == "send_message") {
                let msg = ["Message", "message"].iter().map(|k| unquote_arg(&tc["args"][*k])).find(|x| !x.is_empty()).unwrap_or_default();
                if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            }
        }
    }
    String::new()
}

pub(crate) fn codex_subagents_in(codex_dir: &std::path::Path, parent: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut dbs: Vec<_> = std::fs::read_dir(codex_dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("state_") && n.ends_with(".sqlite"))).collect();
    dbs.sort();
    let Some(conn) = dbs.pop().and_then(|p| rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()) else { return vec![] };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(400));
    let Ok(mut stmt) = conn.prepare("WITH RECURSIVE sub(cid,d) AS (SELECT child_thread_id,1 FROM thread_spawn_edges WHERE parent_thread_id=?1 UNION SELECT e.child_thread_id,s.d+1 FROM thread_spawn_edges e JOIN sub s ON e.parent_thread_id=s.cid WHERE s.d<4) SELECT t.id,coalesce(t.agent_nickname,''),coalesce(t.agent_role,''),coalesce(t.title,''),coalesce(t.first_user_message,''),coalesce(t.preview,''),coalesce(t.model,''),coalesce(t.reasoning_effort,''),coalesce(t.updated_at_ms,t.updated_at*1000,0),coalesce(t.rollout_path,''),coalesce((SELECT status FROM thread_spawn_edges WHERE child_thread_id=t.id LIMIT 1),'') FROM threads t WHERE t.id IN (SELECT cid FROM sub) OR (t.id!=?1 AND instr(coalesce(t.source,''),?1)>0) ORDER BY coalesce(t.updated_at_ms,t.updated_at*1000,0) DESC LIMIT 32") else { return vec![] };
    let Ok(rows) = stmt.query_map([parent], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,i64>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?))) else { return vec![] };
    rows.flatten().map(|(id, nick, role, title, first, prev, model, eff, updated, rp, edge)| {
        let rc = if matches!(role.trim(), "" | "default") { "" } else { role.trim() };
        let name = if !nick.is_empty() && !rc.is_empty() { format!("{nick} ({rc})") } else if !nick.is_empty() { nick } else if !title.is_empty() { hive_protocol::short(&title, 72) } else if !first.is_empty() && !first.starts_with("You are a Hive worker") { hive_protocol::short(first.lines().next().unwrap_or(&first), 72) } else { format!("Subagent {}", hive_protocol::short(&id, 10)) };
        let (st, path) = (if !working || edge == "closed" || now() - updated >= 120_000 { "done" } else { "working" }, std::path::PathBuf::from(&rp));
        let live = if path.is_file() { subagent_tail_activity(&path) } else { String::new() };
        let sum = if !live.is_empty() { live.clone() } else if !is_generic_sub_summary(&prev) { hive_protocol::short(prev.trim(), 200) } else if !title.is_empty() && !title.starts_with("You are a Hive worker") { hive_protocol::short(title.trim(), 160) } else { String::new() };
        let prompt_clean = if first.trim().starts_with("You are a Hive worker") { String::new() } else { hive_protocol::short(first.trim(), 240) };
        (json!({"id":id,"kind":"inner","task_id":0,"name":name,"status":st,"model":model,"effort":eff,"has_history":!rp.is_empty() && path.is_file(),"prompt":prompt_clean,"summary":sum,"activity":live,"device":device,"updated":updated}), path)
    }).collect()
}

fn claude_subagents_in(home: &std::path::Path, sid: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut out = vec![];
    for proj in std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten() {
        for ent in std::fs::read_dir(proj.path().join(sid).join("subagents")).into_iter().flatten().flatten() {
            let p = ent.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()).filter(|_| p.extension().and_then(|e| e.to_str()) == Some("jsonl")) else { continue };
            let updated = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = subagent_tail_activity(&p);
            out.push((json!({"id":stem,"kind":"inner","task_id":0,"name":stem,"status":if working && now()-updated<120_000 {"working"} else {"done"},"model":"","effort":"","has_history":true,"prompt":"","summary":live,"activity":live,"device":device,"updated":updated}), p));
        }
    }
    out
}

fn unquote_arg(v: &Value) -> String { let raw = s(v); serde_json::from_str::<String>(&raw).unwrap_or(raw).trim().to_string() }
fn agy_arg_triple(a: &Value) -> (String, String, String) {
    let pick = |ks: &[&str]| ks.iter().map(|k| unquote_arg(&a[*k])).find(|x| !x.is_empty()).unwrap_or_default();
    let m = pick(&["Model", "model"]);
    (pick(&["Role", "role", "TypeName"]), pick(&["Prompt", "prompt"]), if m.eq_ignore_ascii_case("inherit") { String::new() } else { m })
}
fn agy_transcript_file(root: &std::path::Path, cid: &str) -> std::path::PathBuf {
    let logs = root.join(cid).join(".system_generated/logs");
    let full = logs.join("transcript_full.jsonl");
    if full.is_file() { full } else { logs.join("transcript.jsonl") }
}
fn canonical_unique_dirs(dirs: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new());
    for d in dirs { if let Ok(c) = std::fs::canonicalize(d) { if c.is_dir() && seen.insert(c.clone()) { out.push(c); } } }
    out
}
type AgySubCacheEntry = (u128, u64, i64, Vec<(Value, PathBuf)>);
static AGY_SUB_CACHE: OnceLock<Mutex<HashMap<PathBuf, AgySubCacheEntry>>> = OnceLock::new();
pub(super) fn agy_subagents_in_dirs(dirs: &[std::path::PathBuf], conv_id: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    use std::io::{BufRead, BufReader};
    if conv_id.is_empty() { return vec![]; }
    let (unique_dirs, ts) = (canonical_unique_dirs(dirs), now());
    for root in &unique_dirs {
        let tx_path = agy_transcript_file(root, conv_id);
        let Ok(meta) = std::fs::metadata(&tx_path) else { continue };
        let (canon_tx, mtime_ns, file_len) = (std::fs::canonicalize(&tx_path).unwrap_or(tx_path), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), meta.len());
        let cache = AGY_SUB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some((_, _, cached_at, mut entries)) = cache.lock().ok().and_then(|g| g.get(&canon_tx).filter(|(mt, fl, _, _)| *mt == mtime_ns && *fl == file_len).cloned()) {
            let stale = ts.saturating_sub(cached_at) >= 3_000;
            for (entry, child_tx) in &mut entries {
                if stale {
                    let upd = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                    let live = if child_tx.is_file() { subagent_tail_activity(child_tx) } else { String::new() };
                    entry["updated"] = json!(upd); entry["has_history"] = json!(child_tx.is_file()); entry["summary"] = json!(live.clone()); entry["activity"] = json!(live);
                }
                let upd = entry["updated"].as_i64().unwrap_or(0);
                entry["status"] = json!(if working && upd > 0 && ts - upd < 120_000 { "working" } else { "done" });
                entry["device"] = json!(device);
            }
            if stale { if let Ok(mut g) = cache.lock() { g.insert(canon_tx, (mtime_ns, file_len, ts, entries.clone())); } }
            return entries;
        }
        let Ok(f) = std::fs::File::open(&canon_tx) else { continue };
        let (mut out, mut seen) = (vec![], std::collections::HashSet::new());
        let mut push_sub = |cid: String, (role, prompt, model): (String, String, String)| {
            if cid.is_empty() || cid == conv_id || !seen.insert(cid.clone()) { return; }
            let (name, child_tx) = (if role.is_empty() { format!("Subagent {}", hive_protocol::short(&cid, 10)) } else { hive_protocol::short(&role, 72) }, agy_transcript_file(root, &cid));
            let updated = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = if child_tx.is_file() { subagent_tail_activity(&child_tx) } else { String::new() };
            out.push((json!({"id":cid,"kind":"inner","task_id":0,"name":name,"status":if working && updated > 0 && ts - updated < 120_000 {"working"} else {"done"},"model":model,"effort":"","has_history":child_tx.is_file(),"prompt":hive_protocol::short(&prompt, 16_000),"summary":live,"activity":live,"device":device,"updated":updated}), child_tx));
        };
        let (mut r, mut line, mut pending) = (BufReader::new(f), String::new(), std::collections::VecDeque::<(String, String, String)>::new());
        while r.read_line(&mut line).unwrap_or(0) > 0 {
            if line.contains("invoke_subagent") {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if v["type"] == "PLANNER_RESPONSE" { pending.clear(); for tc in v["tool_calls"].as_array().into_iter().flatten().filter(|tc| tc["name"] == "invoke_subagent") { pending.push_back(agy_arg_triple(&tc["args"])); } }
                    else { let cid = ["conversation_id", "conversationId", "subagent_conversation_id"].iter().map(|k| s(&v[k])).chain(["conversation_id", "conversationId"].iter().map(|k| s(&v["result"][k]))).find(|x| !x.is_empty() && x != conv_id).unwrap_or_default(); push_sub(cid, agy_arg_triple(if v["arguments"].is_object() { &v["arguments"] } else if v["args"].is_object() { &v["args"] } else { &v })); }
                }
            } else if line.contains("Created the following subagent:") {
                if let Some(cid) = serde_json::from_str::<Value>(&line).ok().and_then(|v| s(&v["content"]).split("Created the following subagent:").nth(1).and_then(|a| a.find('{').and_then(|si| a[si..].find('}').and_then(|ei| serde_json::from_str::<Value>(&a[si..=si + ei]).ok()))).and_then(|o| ["conversationId", "conversation_id"].iter().map(|k| s(&o[*k])).find(|x| !x.is_empty()))) { push_sub(cid, pending.pop_front().unwrap_or_default()); }
            }
            line.clear();
        }
        if let Ok(mut g) = cache.lock() { if g.len() >= 64 { g.clear(); } g.insert(canon_tx, (mtime_ns, file_len, ts, out.clone())); }
        return out;
    }
    vec![]
}
fn agy_brain_dirs(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    let add = |dirs: &mut Vec<std::path::PathBuf>, base: &std::path::Path| for sub in [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"] { dirs.push(base.join(sub)); };
    if let Ok(h) = std::env::var("HOME") { add(&mut dirs, std::path::Path::new(&h)); }
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { add(&mut dirs, &ent.path()); } }
    canonical_unique_dirs(&dirs)
}
fn agy_subagents_in(hive: &Hive, conv_id: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> { agy_subagents_in_dirs(&agy_brain_dirs(hive), conv_id, device, working) }

pub(crate) fn live_transcript_subagent_ids(hive: &Hive, aid: i64) -> Vec<String> {
    let Some(ag) = hive.db.get("select kind, name, thread, status from agents where id=?", args!(aid)) else { return Vec::new(); };
    if !hive.is_agent_running(aid) && s(&ag["status"]) != "working" { return Vec::new(); }
    let (kind, thread) = task_session_kind_thread(&json!({"agent_kind": ag["kind"], "agent_thread": ag["thread"], "agent_name": ag["name"]}));
    if thread.is_empty() { return Vec::new(); }
    let subs = match kind.as_str() {
        "codex" => codex_homes(hive).into_iter().flat_map(|d| codex_subagents_in(&d, &thread, "", true)).collect::<Vec<_>>(),
        "claude" => std::env::var("HOME").ok().map(|h| claude_subagents_in(std::path::Path::new(&h), &thread, "", true)).unwrap_or_default(),
        "antigravity" | "agy" => agy_subagents_in(hive, &thread, "", true),
        _ => Vec::new(),
    };
    subs.into_iter().filter_map(|(sub, _)| (s(&sub["status"]) == "working").then(|| s(&sub["id"])).filter(|id| !id.is_empty() && id != &thread)).collect()
}

pub(crate) fn provider_quotas(hive: &Hive, refresh: bool) -> Value {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<(i64, Value)>> = OnceLock::new();
    let (cache, ts) = (CACHE.get_or_init(|| Mutex::new((0, Value::Null))), now());
    if !hive.is_stub() && !refresh { if let Ok(g) = cache.lock() { if g.0 > 0 && ts - g.0 < 60_000 && g.1.is_object() { return g.1.clone(); } } }
    let mut providers = serde_json::Map::new();
    if let Some(snap) = hive.db.get("select data_json from objects where kind='quota_snapshot' and status!='deleted' order by updated desc, id desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
        if let Some(pm) = snap["providers"].as_object() {
            for (k, v) in pm { providers.insert(k.clone(), v.clone()); }
        }
    }
    if !hive.is_stub() {
        let agy_bin = std::env::var("HIVE_AGY_BIN").ok().filter(|v| !v.is_empty()).or_else(|| crate::setup::find_bin(&hive.state, "agy").map(|p| p.to_string_lossy().into_owned())).unwrap_or_else(|| "agy".into());
        let agy_ready = std::process::Command::new(&agy_bin).args(["login", "--status"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let mut cmd = std::process::Command::new(&agy_bin); cmd.args(["usage", "--json"]);
        if agy_ready { if let Ok((true, out, _)) = hive_protocol::run_timed_cmd(cmd, 8) {
            if let Ok(parsed) = serde_json::from_str::<Value>(out.trim()) {
                let mut buckets = Vec::new();
                for g in parsed["command"]["data"]["groups"].as_array().into_iter().flatten() {
                    let gname = s(&g["name"]);
                    for b in g["buckets"].as_array().into_iter().flatten().filter(|b| b["disabled"] != true) { buckets.push(json!({"group": gname, "id": s(&b["id"]), "label": format!("{gname} {}", s(&b["name"]).replace(" Limit Remaining", "")), "window": s(&b["window"]), "remaining_pct": (b["remaining_fraction"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 100.0).round() as i64, "reset_time": s(&b["reset_time"]), "description": s(&b["description"])})); }
                }
                providers.insert("antigravity".into(), json!({"available": true, "source": "agy usage --json", "buckets": buckets}));
            }
        } }
        let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for home in codex_homes(hive) { for y in std::fs::read_dir(home.join("sessions")).into_iter().flatten().flatten() { for m in std::fs::read_dir(y.path()).into_iter().flatten().flatten() { for d in std::fs::read_dir(m.path()).into_iter().flatten().flatten() { for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() { let p = f.path(); if p.extension().and_then(|e| e.to_str()) == Some("jsonl") { if let Ok(mt) = p.metadata().and_then(|md| md.modified()) { if newest.as_ref().is_none_or(|(prev, _)| mt > *prev) { newest = Some((mt, p)); } } } } } } } }
        if let Some((_, p)) = newest {
            use std::io::{Read, Seek, SeekFrom};
            if let Ok(mut f) = std::fs::File::open(&p) {
                let _ = f.seek(SeekFrom::Start(f.metadata().map(|m| m.len()).unwrap_or(0).saturating_sub(262_144)));
                let mut buf = Vec::new();
                if f.read_to_end(&mut buf).is_ok() {
                    for line in String::from_utf8_lossy(&buf).lines().rev().filter(|l| l.contains("rate_limits")) {
                        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                        let rl = if v["payload"]["rate_limits"].is_object() { &v["payload"]["rate_limits"] } else if v["rate_limits"].is_object() { &v["rate_limits"] } else { continue };
                        let buckets: Vec<Value> = [("primary", "Primary"), ("secondary", "Secondary")].into_iter().filter_map(|(k, label)| {
                            let obj = rl[k].as_object()?;
                            let (rem, mins) = ((100.0 - obj.get("used_percent").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 100.0)).round() as i64, obj.get("window_minutes").and_then(Value::as_i64).unwrap_or(0));
                            let win = if mins >= 10080 { format!("{}d", mins / 1440) } else if mins >= 60 { format!("{}h", mins / 60) } else { format!("{mins}m") };
                            Some(json!({"group": "Codex", "id": format!("codex-{k}"), "label": format!("Codex {label} ({win})"), "window": win, "remaining_pct": rem, "resets_at": obj.get("resets_at").and_then(Value::as_i64).unwrap_or(0)}))
                        }).collect();
                        if !buckets.is_empty() { providers.insert("codex".into(), json!({"available": true, "source": "codex rollout rate_limits", "plan": s(&rl["plan_type"]), "credits": rl["credits"], "sampled_at": s(&v["timestamp"]), "buckets": buckets})); break; }
                    }
                }
            }
        }
    }
    let out = json!({"updated_at": ts, "providers": providers});
    if !hive.is_stub() { if let Ok(mut g) = cache.lock() { *g = (ts, out.clone()); } }
    out
}

fn task_session_kind_thread(t: &Value) -> (String, String) {
    let (kind, thread, aname) = (s(&t["agent_kind"]), s(&t["agent_thread"]), s(&t["agent_name"]));
    if !thread.is_empty() { return (kind, thread); }
    aname.split_once(':').filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()).map_or((kind, thread), |(nk, nt)| (nk.trim().into(), nt.trim().into()))
}
fn is_temp_sub_id(id: &str) -> bool { id.starts_with("toolu_") || id.starts_with("call_") || id.starts_with("sub-") }
fn norm_sub_prompt(txt: &str) -> String { txt.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect() }
fn subagent_status_rank(v: &Value) -> u8 {
    let st = s(&v["status"]).trim().to_ascii_lowercase();
    let nk = s(&v["needs_kind"]).trim().to_ascii_lowercase();
    if st == "needs" && (nk == "owner" || v["human_required"] == true) { return 0; }
    match st.as_str() {
        "working" | "running" | "active" | "in_progress" | "inprogress" => 1,
        "needs" | "waiting_on" | "open" | "queued" => 2,
        _ => 3,
    }
}
fn sort_subagents(list: &mut [Value]) { list.sort_by(|a, b| subagent_status_rank(a).cmp(&subagent_status_rank(b)).then_with(|| b["updated"].as_i64().unwrap_or(0).cmp(&a["updated"].as_i64().unwrap_or(0))).then_with(|| s(&a["id"]).cmp(&s(&b["id"])))); }
fn should_replace_prompt(cur: &str, next: &str) -> bool { let (c, n) = (cur.trim(), next.trim()); !n.is_empty() && (c.is_empty() || n.chars().count() > c.chars().count() || (c.ends_with('…') && !n.ends_with('…'))) }

pub(super) fn task_subagents(hive: &Hive, task: Option<&Value>, log: &[Value], nodes: &[Value]) -> Vec<Value> {
    let (tid, device) = (task.and_then(|t| t["id"].as_i64()).unwrap_or(0), task.map(|t| task_device_label(t, nodes)).unwrap_or_default());
    let (mut list, mut idx): (Vec<Value>, std::collections::HashMap<String, usize>) = (vec![], Default::default());
    let mut upsert = |e: Value, call_id: &str| {
        let k = s(&e["id"]); if k.is_empty() { return; }
        let (ep, e_tid, e_aid) = (norm_sub_prompt(&s(&e["prompt"])), e["task_id"].as_i64().unwrap_or(0), e["agent_id"].as_i64().unwrap_or(0));
        let hit = idx.get(&k).copied().or_else(|| (!call_id.is_empty()).then(|| idx.get(call_id).copied()).flatten())
            .or_else(|| (e_tid > 0).then(|| list.iter().position(|x| x["task_id"].as_i64() == Some(e_tid))).flatten())
            .or_else(|| (e_aid > 0).then(|| list.iter().position(|x| x["agent_id"].as_i64() == Some(e_aid))).flatten())
            .or_else(|| (ep.len() >= 16).then(|| list.iter().position(|x| (is_temp_sub_id(&s(&x["id"])) || is_temp_sub_id(&k)) && norm_sub_prompt(&s(&x["prompt"])) == ep)).flatten());
        if let Some(i) = hit {
            if !is_temp_sub_id(&k) && is_temp_sub_id(&s(&list[i]["id"])) { list[i]["id"] = json!(k.clone()); }
            idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); }
            let (nn, cn, generic_n) = (s(&e["name"]), s(&list[i]["name"]), |n: &str| n.is_empty() || n == "Subagent" || n.starts_with("Subagent "));
            if !generic_n(&nn) && generic_n(&cn) { list[i]["name"] = json!(nn); }
            let (ns_st, cur_st, new_up, cur_up) = (s(&e["status"]), s(&list[i]["status"]), e["updated"].as_i64().unwrap_or(0), list[i]["updated"].as_i64().unwrap_or(0));
            if !ns_st.is_empty() && (ns_st != "working" || !matches!(cur_st.as_str(), "done" | "error") || new_up > cur_up + 2_000) { list[i]["status"] = json!(ns_st); }
            for f in ["model", "effort", "needs_kind", "why", "need"] { if !s(&e[f]).is_empty() { list[i][f] = e[f].clone(); } }
            if e["needs_is_error"] == true { list[i]["needs_is_error"] = json!(true); }
            if e["human_required"] == true { list[i]["human_required"] = json!(true); }
            let (na, ns) = (s(&e["activity"]), s(&e["summary"]));
            if !is_generic_sub_summary(&na) { list[i]["activity"] = json!(na); }
            if !is_generic_sub_summary(&ns) { list[i]["summary"] = json!(ns); } else if is_generic_sub_summary(&s(&list[i]["summary"])) && !is_generic_sub_summary(&s(&list[i]["activity"])) { list[i]["summary"] = list[i]["activity"].clone(); }
            if should_replace_prompt(&s(&list[i]["prompt"]), &s(&e["prompt"])) { list[i]["prompt"] = e["prompt"].clone(); }
            if e["has_history"] == true { list[i]["has_history"] = json!(true); }
            if let Some(tids) = e["target_task_ids"].as_array().filter(|a| !a.is_empty()) { if list[i]["target_task_ids"].as_array().is_none_or(Vec::is_empty) { if let Some(first) = tids.iter().find(|v| v.as_i64().is_some_and(|n| n > 0)) { list[i]["target_task_ids"] = json!([first]); } } }
            for tk in ["started_at", "at"] { let (nv, cv) = (e[tk].as_i64().unwrap_or(0), list[i][tk].as_i64().unwrap_or(0)); if nv > 0 && (cv <= 0 || nv < cv) { list[i][tk] = json!(nv); } }
            if new_up > cur_up { list[i]["updated"] = e["updated"].clone(); }
        } else { let i = list.len(); idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); } list.push(e); }
    };
    let (parent_thread, parent_active) = (task.map(|t| task_session_kind_thread(t).1).unwrap_or_default(), task.is_some_and(|t| !matches!(s(&t["status"]).as_str(), "done" | "dropped")));
    for r in log.iter().filter(|r| s(&r["who"]) == "subagent") {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let k = if s(&v["id"]).is_empty() { format!("s-{}", r["id"]) } else { s(&v["id"]) };
        if !parent_thread.is_empty() && k == parent_thread { continue; }
        let (at, raw_st, src_tid) = (r["at"].as_i64().unwrap_or(0), if s(&v["status"]).is_empty() { "working".into() } else { s(&v["status"]) }, r["task_id"].as_i64().unwrap_or(0));
        let st = if raw_st == "working" && (!parent_active || (at > 0 && now() - at >= 120_000)) { "done".into() } else { raw_st };
        let clean_sum = if is_generic_sub_summary(&s(&v["summary"])) { String::new() } else { s(&v["summary"]) };
        let mut t_ids = Hive::parse_depends_on(&v["target_task_ids"]);
        for n in Hive::parse_depends_on(&v["target_tasks"]).into_iter().chain(v["backing_task_id"].as_i64().filter(|&n| n > 0)) { if !t_ids.contains(&n) { t_ids.push(n); } }
        if t_ids.is_empty() && src_tid > 0 && src_tid != tid { t_ids.push(src_tid); }
        t_ids.truncate(1);
        upsert(json!({"id":k,"kind":"inner","task_id":0,"source_task_id":src_tid,"target_task_ids":t_ids,"name":if s(&v["name"]).is_empty() {"Subagent".into()} else {s(&v["name"])},"status":st,"model":s(&v["model"]),"effort":s(&v["effort"]),"has_history":true,"prompt":s(&v["prompt"]),"summary":clean_sum,"activity":clean_sum,"device":device,"started_at":at,"at":at,"updated":at}), &s(&v["call_id"]));
    }
    if let Some(t) = task {
        let ((kind, thread), working) = (task_session_kind_thread(t), s(&t["status"]) == "working");
        if !thread.is_empty() {
            if kind == "codex" || s(&t["provider"]) == "codex" { for d in codex_homes(hive) { for (sub, _) in codex_subagents_in(&d, &thread, &device, working) { upsert(sub, ""); } } }
            else if kind == "claude" { if let Ok(h) = std::env::var("HOME") { for (sub, _) in claude_subagents_in(std::path::Path::new(&h), &thread, &device, working) { upsert(sub, ""); } } }
            else if kind == "antigravity" || kind == "agy" || s(&t["provider"]) == "antigravity" { for (sub, _) in agy_subagents_in(hive, &thread, &device, working) { upsert(sub, ""); } }
        }
        let (aname, t_aid) = (s(&t["agent_name"]), t["agent_id"].as_i64().unwrap_or(0));
        for ch in hive.db.all("select t.id,t.agent_id,t.title,t.quote,t.nodes,t.project,coalesce(t.mode,'worker') as mode,case when t.status='working' and coalesce(t.agent_id,0)>0 and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and coalesce(t.agent_id,0)>0 and coalesce(a.status,'')!='working' then 'idle' else t.status end as status,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,coalesce(t.why,'') as why,coalesce(t.need,'') as need,t.progress,t.outcome,coalesce(t.at,0) as at,coalesce(t.started_at,0) as started_at,t.updated,t.request_id,coalesce(r.context,'') as req_ctx,coalesce(a.role,'') as agent_role,coalesce(a.name,'') as agent_name,coalesce(nullif(a.model,''),nullif(t.model,''),'') as model,coalesce(nullif(a.effort,''),nullif(t.effort,''),'') as effort from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' and (coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0)=?1 or (?3>0 and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (select pt.id from tasks pt where pt.agent_id=?3)) or (?2!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=?2)) order by t.updated desc limit 40", args!(tid, aname, t_aid)) {
            let cid = ch["id"].as_i64().unwrap_or(0);
            let caid = ch["agent_id"].as_i64().unwrap_or(0);
            let is_err = ops::is_needs_error_row(&ch);
            let has_apr = ops::has_pending_approval(hive, caid, cid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ch, true) };
            let human_req = s(&ch["status"]) == "needs" && (has_apr || nk == "owner");
            let why_txt = hive_protocol::short(s(&ch["why"]).trim(), WHY_CAP);
            let need_txt = hive_protocol::short(ops::summary_text(&s(&ch["need"])), NEED_CAP);
            let ctx_v: Value = serde_json::from_str(&s(&ch["req_ctx"])).unwrap_or(Value::Null);
            let mut target_task_ids = if let Some(bt) = ctx_v["backing_task_id"].as_i64().filter(|&n| n > 0) {
                vec![bt]
            } else {
                Hive::parse_depends_on(&ctx_v["target_tasks"]).into_iter().take(1).collect()
            };
            target_task_ids.truncate(1);
            let sr = hive.db.get("select text from log where task_id=? and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1", args!(cid)).map(|r| s(&r["text"])).filter(|x| !x.trim().is_empty())
                .unwrap_or_else(|| { for k in ["outcome", "why", "progress", "need"] { let v = s(&ch[k]); if !v.trim().is_empty() { return v; } } String::new() });
            upsert(json!({"id":format!("task-{cid}"),"kind":"child_task","task_id":cid,"agent_id":caid,"target_task_ids":target_task_ids,"name":s(&ch["title"]),"status":if is_err { "error".into() } else { s(&ch["status"]) },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":human_req,"why":why_txt,"need":need_txt,"model":s(&ch["model"]),"effort":s(&ch["effort"]),"has_history":true,"prompt":s(&ch["quote"]),"summary":ops::summary_text(&sr),"activity":ops::summary_text(&sr),"device":task_device_label(&ch,nodes),"started_at":ch["started_at"].as_i64().unwrap_or(0),"at":ch["at"].as_i64().unwrap_or(0),"updated":ch["updated"].as_i64().unwrap_or(0)}), "");
        }
        for sec in crate::hive::project_lead::project_secondary_subagents(hive, t, nodes) { upsert(sec, ""); }
    }
    for item in &mut list { if !item["target_task_ids"].is_array() { let cid = item["task_id"].as_i64().unwrap_or(0); item["target_task_ids"] = json!(if cid > 0 { hive.assigned_target_tasks(cid) } else { Vec::new() }); } }
    sort_subagents(&mut list);
    let mut claimed_targets: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for item in &mut list {
        let tid = item["target_task_ids"].as_array().and_then(|a| a.first()).and_then(Value::as_i64).filter(|&n| n > 0);
        if let Some(t) = tid {
            if !claimed_targets.insert(t) { item["target_task_ids"] = json!([]); }
        }
    }
    list
}

fn slice_cursor(rows: &mut Vec<Value>, after: i64) -> (i64, bool) {
    if after > 0 { rows.retain(|r| r["id"].as_i64().unwrap_or(0) > after); }
    let more = rows.len() > 4000; if more { rows.truncate(4000); }
    (rows.iter().filter_map(|r| r["id"].as_i64()).max().unwrap_or(after).max(after), more)
}
#[cfg(test)] pub(super) fn subagent_history(hive: &Hive, tid: i64, sub_id: &str) -> Res { subagent_history_since(hive, tid, sub_id, 0) }
pub(super) fn subagent_history_since(hive: &Hive, tid: i64, sub_id: &str, raw_after: i64) -> Res {
    let after = raw_after.max(0);
    if sub_id.is_empty() || sub_id.contains(['/', '\\']) || sub_id.contains("..") { return Res::err(400, "Invalid subagent ID."); }
    let Some(task) = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    if let Some(said) = sub_id.strip_prefix("agent-").and_then(|n| n.parse::<i64>().ok()) {
        let name = hive.db.get("select coalesce(nullif(trim(session_title),''), coalesce((select title from tasks where agent_id=?1 and status!='dropped' order by id asc limit 1),'')) as name from agents where id=?1", args!(said)).map(|r| s(&r["name"])).unwrap_or_default();
        let mut rows = crate::hive::project_lead::agent_subagent_logs(hive, said);
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        return Res::json(&json!({"id":sub_id,"agent_id":said,"subagent":{"id":sub_id,"kind":"project_subagent","agent_id":said,"name":name},"log":rows,"cursor":cursor,"has_more":has_more}));
    }
    if let Some(cid) = sub_id.strip_prefix("task-").or_else(|| sub_id.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()) {
        let parent_aid = task["agent_id"].as_i64().unwrap_or(0);
        let ct = hive.db.get("select t.id, t.agent_id, t.title, t.quote, t.at, t.updated, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.needs_kind,'') as needs_kind, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(t.outcome,'') as outcome, coalesce(a.status,'') as agent_status, coalesce(r.text,'') as req_text from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(cid));
        let caid = ct.as_ref().and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let mut rows = if caid > 0 && caid != parent_aid {
            hive.db.all("select * from log where (task_id=?1 or agent_id=?2 or task_id in (select id from tasks where agent_id=?2 and coalesce(assignee,'agent')!='owner')) and id>?3 and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4001", args!(cid, caid, after))
        } else {
            hive.db.all("select * from log where task_id=?1 and id>?2 and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4001", args!(cid, after))
        };
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        let mut sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid});
        if let Some(ct) = ct {
            let p = if s(&ct["req_text"]).len() > s(&ct["quote"]).len() { s(&ct["req_text"]) } else { s(&ct["quote"]) };
            if after == 0 && !rows.iter().any(|r| s(&r["who"]) == "owner") && !p.trim().is_empty() { rows.insert(0, json!({"id": 0, "at": ct["at"], "task_id": cid, "who": "owner", "text": p})); }
            if after == 0 && !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "hive")) {
                let (w, n, o) = (s(&ct["why"]), s(&ct["need"]), s(&ct["outcome"]));
                let msg = if !w.trim().is_empty() && !n.trim().is_empty() { format!("{} Needs: {}", w.trim(), n.trim()) } else if !o.trim().is_empty() { o } else if !w.trim().is_empty() { w } else { n };
                if !msg.trim().is_empty() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "at": ct["updated"].as_i64().or_else(|| ct["at"].as_i64()).unwrap_or_else(now), "task_id": cid, "who": if !s(&ct["why"]).trim().is_empty() { "needs you" } else { "agent" }, "text": msg.trim()})); }
            }
            let is_err = ops::is_needs_error_row(&ct);
            let has_apr = ops::has_pending_approval(hive, caid, cid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ct, true) };
            let raw_st = if s(&ct["status"]) == "working" && caid > 0 && s(&ct["agent_status"]) != "working" { "idle".to_string() } else { s(&ct["status"]) };
            let human_req = raw_st == "needs" && (has_apr || nk == "owner");
            sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid,"name":s(&ct["title"]),"status":if is_err { "error".into() } else { raw_st },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":human_req,"why":s(&ct["why"]),"need":s(&ct["need"]),"prompt":p,"summary":ops::summary_text(&s(&ct["outcome"]))});
        }
        return Res::json(&json!({"id":sub_id,"task_id":cid,"agent_id":caid,"subagent":sub_meta,"log":rows,"cursor":cursor,"has_more":has_more}));
    }
    let ((kind, thread), working, aid) = (task_session_kind_thread(&task), s(&task["status"]) == "working", task["agent_id"].as_i64().unwrap_or(0));
    let sub_logs = hive.db.all("select * from log where who='subagent' and (task_id=?1 or (?2>0 and task_id in (select id from tasks where agent_id=?2))) order by id limit 500", args!(tid, aid));
    let (mut aliases, mut hint_prompt, mut hint_name, mut db_summaries, mut db_status) = (std::collections::HashSet::from([sub_id.to_string()]), String::new(), String::new(), Vec::<String>::new(), String::new());
    let parsed_logs: Vec<(String, Value)> = sub_logs.iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().map(|v| (format!("s-{}", r["id"]), v))).collect();
    for _ in 0..2 {
        for (sid, v) in &parsed_logs {
            let (vid, cid, vp) = (s(&v["id"]), s(&v["call_id"]), norm_sub_prompt(&s(&v["prompt"])));
            if aliases.contains(&vid) || (!cid.is_empty() && aliases.contains(&cid)) || aliases.contains(sid) || (vp.len() >= 16 && !hint_prompt.is_empty() && norm_sub_prompt(&hint_prompt) == vp && (is_temp_sub_id(&vid) || is_temp_sub_id(sub_id))) {
                if !vid.is_empty() { aliases.insert(vid); }
                if !cid.is_empty() { aliases.insert(cid); }
                if should_replace_prompt(&hint_prompt, &s(&v["prompt"])) { hint_prompt = s(&v["prompt"]); }
                if hint_name.is_empty() && !s(&v["name"]).is_empty() && s(&v["name"]) != "Subagent" { hint_name = s(&v["name"]); }
            }
        }
    }
    for (sid, v) in &parsed_logs {
        if aliases.contains(&s(&v["id"])) || (!s(&v["call_id"]).is_empty() && aliases.contains(&s(&v["call_id"]))) || aliases.contains(sid) {
            if !s(&v["status"]).is_empty() { db_status = s(&v["status"]); }
            let sum = s(&v["summary"]).trim().to_string();
            if !is_generic_sub_summary(&sum) && db_summaries.last().map(String::as_str) != Some(sum.as_str()) { db_summaries.push(sum); }
        }
    }
    let hint_np = norm_sub_prompt(&hint_prompt);
    let parse_rows = |k: &str, rp: &std::path::Path, prompt: &str| -> (Vec<Value>, i64, bool) {
        let mut rows = hive_protocol::parse_transcript_file(k, rp, tid, after);
        let (cursor, has_more) = slice_cursor(&mut rows, after);
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        if after == 0 && !rows.iter().any(|r| s(&r["who"]) == "owner") && !prompt.trim().is_empty() { rows.insert(0, json!({"id": 0, "task_id": tid, "who": "owner", "text": prompt})); }
        if after == 0 && !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "worker" | "agent")) { if let Some(last) = db_summaries.last() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "task_id": tid, "who": "agent", "text": last})); } }
        (rows, cursor, has_more)
    };
    let parse_match = |k: &str, items: Vec<(Value, std::path::PathBuf)>| -> Option<Res> {
        let found = items.iter().find(|(sub, rp)| aliases.contains(&s(&sub["id"])) && rp.is_file())
            .or_else(|| (hint_np.len() >= 16).then(|| items.iter().find(|(sub, rp)| rp.is_file() && norm_sub_prompt(&s(&sub["prompt"])) == hint_np)).flatten())
            .or_else(|| (!hint_name.is_empty()).then(|| { let m: Vec<_> = items.iter().filter(|(sub, rp)| rp.is_file() && s(&sub["name"]) == hint_name).collect(); (m.len() == 1).then(|| m[0]) }).flatten());
        found.map(|(sub, rp)| { let bp = if should_replace_prompt(&hint_prompt, &s(&sub["prompt"])) { s(&sub["prompt"]) } else { hint_prompt.clone() }; let (rows, cursor, has_more) = parse_rows(k, rp, &bp); Res::json(&json!({"id":sub_id,"resolved_id":s(&sub["id"]),"subagent":sub,"log":rows,"cursor":cursor,"has_more":has_more})) })
    };
    if !thread.is_empty() {
        for d in codex_homes(hive) { if let Some(res) = parse_match("codex", codex_subagents_in(&d, &thread, "", working)) { return res; } }
        if let Ok(h) = std::env::var("HOME") { if let Some(res) = parse_match("claude", claude_subagents_in(std::path::Path::new(&h), &thread, "", working)) { return res; } }
        if let Some(res) = parse_match("antigravity", agy_subagents_in(hive, &thread, "", working)) { return res; }
    }
    let agy_dirs = agy_brain_dirs(hive);
    let mut homes: Vec<_> = std::env::var("HOME").ok().map(std::path::PathBuf::from).into_iter().collect();
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { homes.push(ent.path()); } }
    let dedup_homes = |sub: &str| -> Vec<std::path::PathBuf> { let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new()); for h in &homes { if let Ok(c) = std::fs::canonicalize(h.join(sub)) { if c.is_dir() && seen.insert(c) { out.push(h.clone()); } } } out };
    let (claude_homes, codex_homes_fb) = (dedup_homes(".claude/projects"), dedup_homes(".codex/sessions"));
    let pref = if kind == "claude" { ["claude", "antigravity", "codex"] } else if kind == "codex" { ["codex", "antigravity", "claude"] } else { ["antigravity", "claude", "codex"] };
    for cid in aliases.iter().filter(|id| !is_temp_sub_id(id) && !id.starts_with("s-")) {
        for k in pref {
            if k == "antigravity" { if let Some(rp) = agy_dirs.iter().map(|d| agy_transcript_file(d, cid)).find(|p| p.is_file()) { let (rows, cursor, has_more) = parse_rows("antigravity", &rp, &hint_prompt); return Res::json(&json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more})); } }
            else { for h in if k == "claude" { &claude_homes } else { &codex_homes_fb } { if let Some((tk, rp)) = hive_protocol::find_local_transcript(h, &format!("{k}:{cid}")) { let (rows, cursor, has_more) = parse_rows(tk, &rp, &hint_prompt); return Res::json(&json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more})); } } }
        }
    }
    let mut rows = vec![];
    if !hint_prompt.trim().is_empty() { rows.push(json!({"id": 1, "who": "owner", "text": hint_prompt})); }
    for sum in db_summaries { rows.push(json!({"id": rows.len() + 1, "who": "agent", "text": sum})); }
    let (cursor, has_more) = slice_cursor(&mut rows, after);
    Res::json(&json!({"id":sub_id,"subagent":{"id":sub_id,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows,"cursor":cursor,"has_more":has_more}))
}

fn paused_child_subagents(hive: &Hive, parent_tid: i64, b: &Value) -> Result<Vec<(i64, i64)>, Res> {
    let Some(parent) = hive.db.get("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as project from tasks where id=?", args!(parent_tid)) else {
        return Err(Res::err(404, "No such task."));
    };
    let parent_aid = parent["agent_id"].as_i64().unwrap_or(0);
    let filter_ids: Option<std::collections::HashSet<i64>> = b["ids"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(Value::as_i64).collect());
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for ch in hive.non_done_child_subagents(parent_tid, parent_aid, true) {
        let (cid, caid) = (ch["id"].as_i64().unwrap_or(0), ch["agent_id"].as_i64().unwrap_or(0));
        if cid <= 0 || !seen.insert(cid) { continue; }
        if filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
        if s(&ch["status"]) == "needs" { out.push((cid, caid)); }
    }
    // Also include any secondary non-lead agents in the same named project currently in `needs` (matching project_secondary_subagents).
    let canon_proj = crate::hive::project_lead::canonical_project_slug(hive, &s(&parent["project"]));
    if crate::hive::project_lead::is_named_project(&canon_proj) {
        let (lead_aid, lead_tid) = crate::hive::project_lead::resolve_project_lead(hive, &canon_proj).unwrap_or((parent_aid, parent_tid));
        let (c_slug, c_title, c_path) = crate::hive::project_lead::project_aliases(hive, &canon_proj);
        for r in hive.db.all(
            "select id, coalesce(agent_id,0) as agent_id from tasks where status='needs' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='checklist' and (lower(trim(project))=lower(?1) or (?2!='' and lower(trim(project))=lower(?2)) or (?3!='' and lower(rtrim(trim(project),'/'))=lower(?3))) order by id asc",
            args!(c_slug, c_title, c_path),
        ) {
            let (cid, caid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
            if cid <= 0 || cid == parent_tid || cid == lead_tid || (parent_aid > 0 && caid == parent_aid) || (lead_aid > 0 && caid == lead_aid) || !seen.insert(cid) { continue; }
            if filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
            out.push((cid, caid));
        }
    }
    Ok(out)
}

pub(super) fn handle_resume_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let mut pools = hive.session_subagent_pool_counts(parent_tid);
    let ts = now();
    let (mut resumed, mut started, mut queued) = (Vec::new(), 0usize, 0usize);
    for (sub_tid, sub_aid) in candidates {
        let ro = hive.is_readonly_subagent_task(sub_tid);
        if pools.running_for(ro) < crate::hive::SubagentPoolCounts::cap_for(ro) {
            if hive.resume_task(sub_tid).is_ok() {
                if ro { pools.running_readers += 1; } else { pools.running_writers += 1; }
                started += 1;
                resumed.push(sub_tid);
            }
        } else {
            hive.db.run(
                "update tasks set status='queued', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='Queued to resume when a subagent slot opens…', updated=? where id=? and status='needs'",
                args!(ts, sub_tid),
            );
            if sub_aid > 0 { hive.db.run("update agents set status='idle', updated=? where id=?", args!(ts, sub_aid)); }
            hive.log(sub_aid, sub_tid, 0, "hive", "Queued for batch resume — will start automatically when a subagent slot opens.");
            queued += 1;
            resumed.push(sub_tid);
        }
    }
    if !resumed.is_empty() { hive.bump(); }
    let count = resumed.len();
    Res::json(&json!({"ok": true, "resumed": resumed, "count": count, "started": started, "queued": queued}))
}

pub(super) fn handle_dismiss_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let mut dismissed = Vec::new();
    for (sub_tid, _) in candidates {
        hive.drop_task(sub_tid);
        dismissed.push(sub_tid);
    }
    let count = dismissed.len();
    Res::json(&json!({"ok": true, "dismissed": dismissed, "count": count}))
}

pub(super) fn handle_post_tasks(hive: &Arc<Hive>, b: &Value) -> Res {
    let (req_id, mut texts) = (b["request"].as_i64().unwrap_or(0), Vec::<String>::new());
    let mut push_txt = |title: &str, quote: &str| {
        if !title.trim().is_empty() { texts.push(title.trim().into()); }
        if !quote.trim().is_empty() && quote.trim() != title.trim() { texts.push(quote.trim().into()); }
    };
    let reject_owner_assignee = |m: &Value| -> Result<(), String> {
        if crate::hive::Hive::normalize_assignee(&m["assignee"]) == "owner" {
            return Err("Personal assignee='owner' tasks have been removed; use needs/approval or agent tasks instead.".into());
        }
        Ok(())
    };
    if let Some(items) = b["tasks"].as_array() {
        let (mut ids, mut created) = (Vec::new(), Vec::new());
        for item in items {
            let title = s(&item["title"]).trim().to_string(); if title.is_empty() { continue; }
            let mut m = item.clone();
            for k in ["project", "mode", "nodes", "level", "provider", "model", "effort", "agent", "session", "replaces", "depends_on", "assignee", "due_at", "estimated_mins", "writes", "reads"] { if m[k].is_null() && !b[k].is_null() { m[k] = b[k].clone(); } }
            if m["quote"].is_null() { m["quote"] = json!(title.clone()); }
            if let Err(e) = reject_owner_assignee(&m) { return Res::err(400, &e); }
            push_txt(&title, &s(&m["quote"]));
            let tid = match hive.try_add_task_with_batch(req_id, &m, &ids) { Ok(id) => id, Err(e) => return Res::err(if e.starts_with("Fenced ") { 409 } else { 400 }, &e) };
            ops::sync_external_folder(hive, tid, req_id); ids.push(tid); created.push(json!({"id": tid, "title": title}));
        }
        if ids.is_empty() { return Res::err(400, "Give at least one task with a title."); }
        let (mut resp, hints) = (json!({"id": ids[0], "ids": ids, "tasks": created}), ops::suggest_matching_addons(hive, &texts));
        if !hints.is_empty() { resp["marketplace_hint"] = json!(hints.join("\n")); }
        let (proj, folder) = hive.task_project_and_folder(ids[0]);
        let bc = hive.matching_bug_classes_for_project(&proj, &folder, &texts, 5);
        if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
        let pairs: Vec<(String, String)> = items.iter().filter_map(|it| { let t = s(&it["title"]); (!t.trim().is_empty()).then(|| (t, s(&it["quote"]))) }).collect();
        hive.attach_generalization_context(&proj, &folder, &pairs, &mut resp);
        Res::json(&resp)
    } else {
        if let Err(e) = reject_owner_assignee(b) { return Res::err(400, &e); }
        push_txt(&s(&b["title"]), &s(&b["quote"]));
        ok_or(hive.try_add_task(req_id, b).map(|id| {
            ops::sync_external_folder(hive, id, req_id);
            let (mut resp, hints) = (json!({"id": id}), ops::suggest_matching_addons(hive, &texts));
            if !hints.is_empty() { resp["marketplace_hint"] = json!(hints.join("\n")); }
            let (proj, folder) = hive.task_project_and_folder(id);
            let bc = hive.matching_bug_classes_for_project(&proj, &folder, &texts, 5);
            if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
            hive.attach_generalization_context(&proj, &folder, &[(s(&b["title"]), s(&b["quote"]))], &mut resp);
            resp
        }), 400)
    }
}

pub(super) fn handle_task_progress(hive: &Hive, tid: i64, b: &Value) -> Res {
    if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    let Some(row) = hive.db.get("select agent_id, status, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, coalesce(started_at,0) as started_at, coalesce(active_ms,0) as active_ms from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (aid, cur_st, is_settled, has_out, cur_prog, prev_started, prev_active_ms, ts) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), matches!(s(&row["status"]).as_str(), "done" | "needs" | "dropped"), !s(&row["outcome"]).trim().is_empty(), s(&row["progress"]), row["started_at"].as_i64().unwrap_or(0), row["active_ms"].as_i64().unwrap_or(0), now());
    let (who, txt, prog, mut new_prog, mut reopen_sub) = (if s(&b["who"]).is_empty() { "agent".into() } else { s(&b["who"]) }, s(&b["text"]), s(&b["progress"]), None::<String>, false);
    if who == "subagent" {
        let sv = serde_json::from_str::<Value>(&txt).unwrap_or_else(|_| json!({})); let (sid, sst, mut snm, ssum, mut updated) = (s(&sv["id"]), s(&sv["status"]), s(&sv["name"]), s(&sv["summary"]), false);
        reopen_sub = !matches!(sst.as_str(), "done" | "error") && matches!(cur_st.as_str(), "open" | "idle");
        if sv["heartbeat"] == true && !sid.is_empty() { if let Some(prev) = hive.db.all("select id, text from log where task_id=? and who='subagent' order by id desc limit 24", args!(tid)).into_iter().find(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().is_some_and(|v| s(&v["id"]) == sid || (!s(&v["call_id"]).is_empty() && s(&v["call_id"]) == sid))) { let mut m = serde_json::from_str::<Value>(&s(&prev["text"])).unwrap_or_else(|_| json!({})); if snm.is_empty() { snm = s(&m["name"]); } else { m["name"] = json!(snm.clone()); }; if !ssum.is_empty() { m["summary"] = json!(ssum.clone()); }; m["status"] = json!(if sst.is_empty() { "working" } else { sst.as_str() }); hive.db.run("update log set at=?, text=? where id=?", args!(ts, m.to_string(), prev["id"].as_i64().unwrap_or(0))); updated = true; } }
        if !updated && !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
        if !is_settled {
            let cs = if is_generic_sub_summary(&ssum) || ssum.eq_ignore_ascii_case("stopped") { String::new() } else { ssum.trim().to_string() };
            new_prog = if matches!(sst.as_str(), "done" | "error") { if !cs.is_empty() { Some(format!("Subagent {}: {}", if sst == "error" { "error" } else { "finished" }, hive_protocol::short(&cs, 180))) } else if cur_prog.starts_with("Subagent") { Some(String::new()) } else { None } } else if !snm.is_empty() && !cs.is_empty() { Some(format!("Subagent ({snm}): {}", hive_protocol::short(&cs, 180))) } else if !snm.is_empty() { Some(format!("Subagent: {snm}")) } else if !cs.is_empty() { Some(format!("Subagent: {}", hive_protocol::short(&cs, 200))) } else { None };
        }
    } else {
        if !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
        if b["log_only"] != true && !is_settled && !matches!(who.as_str(), "command" | "tool-item" | "tool" | "context" | "cite" | "influence" | "diff" | "check" | "thinking") {
            let multi = || aid > 0 && hive.db.get("select count(*) as n from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status in ('open','working','idle','needs')", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= 2;
            let raw_p = if !prog.trim().is_empty() { prog.as_str() } else { txt.as_str() };
            let allow_prog = if who == "agent" { !has_out && !multi() } else if !prog.trim().is_empty() { true } else { !has_out && ((who == "owner" && b["resume"] != true) || (who != "owner" && !multi())) };
            if allow_prog && !raw_p.trim().is_empty() { new_prog = Some(hive_protocol::short(ops::summary_text(raw_p), 240)); }
        }
    }
    // Never bump `updated` (or overwrite progress) on already-settled (`done`/`needs`/`dropped`) tasks from background heartbeats or log-only posts; only explicit `resume: true` transitions `needs` -> `working`.
    if !is_settled && (b["log_only"] != true || reopen_sub || new_prog.is_some()) {
        let refresh_start = prev_started <= 0 || (reopen_sub && crate::db::catchup_view::should_refresh_started_at(hive, tid, &cur_st, prev_started, prev_active_ms, ts));
        if let Some(p) = new_prog { hive.db.run("update tasks set status=case when ?1=1 then 'working' else status end, progress=?2, started_at=case when ?3=1 then ?4 else started_at end, active_ms=case when ?1=1 and ?3=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 and ?3=1 then 0 else human_wait_ms end, phase_changed_at=case when ?1=1 then ?4 else phase_changed_at end, updated=?4 where id=?5", args!(i64::from(reopen_sub), p, i64::from(refresh_start), ts, tid)); }
        else { hive.db.run("update tasks set status=case when ?1=1 then 'working' else status end, started_at=case when ?2=1 then ?3 else started_at end, active_ms=case when ?1=1 and ?2=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 and ?2=1 then 0 else human_wait_ms end, phase_changed_at=case when ?1=1 then ?3 else phase_changed_at end, updated=?3 where id=?4", args!(i64::from(reopen_sub), i64::from(refresh_start), ts, tid)); }
    }
    let live_saved = match crate::db::outcome_diff::apply_live_working_outcome(hive, tid, aid, &cur_st, prev_started, b, ts) { Ok(v) => v, Err(e) => return Res::err(400, &e) };
    if b["resume"] == true { hive.db.run("update tasks set status='working', why=null, need=null, progress=case when lower(coalesce(progress,'')) like '[blocked]%' then '' else progress end, updated=? where id=? and status='needs'", args!(now(), tid)); }
    if b["resume"] == true || who == "owner" { ops::resolve_open_clarifications(hive, tid, aid, if who == "owner" { "owner_progress" } else { "resumed" }); }
    if aid > 0 { hive.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); }
    hive.bump(); Res::json(&json!({"ok":true,"outcome_updated":live_saved}))
}

pub(super) fn handle_start_task(hive: &Hive, tid: i64, b: &Value) -> Res {
    if hive.db.get("select coalesce(assignee,'agent') as a from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["a"]) != "owner") {
        if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    }
    match crate::db::catchup_view::start_tasks_batch(hive, &json!({"task": tid, "estimated_mins": b["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080)})) {
        Ok(mut v) => {
            hive.attach_bug_classes_to_start_tasks(0, tid, &mut v);
            let item = &v["started"][0];
            hive.log(0, tid, 0, "tool-item", &json!({"tool": "start_tasks", "status": "completed", "arguments": {"task": tid, "estimated_mins": item["estimated_mins"]}}).to_string());
            let mut resp = json!({"ok": true, "task": tid, "started_at": item["started_at"], "estimated_mins": item["estimated_mins"], "elapsed_mins": item["elapsed_mins"]});
            for k in ["bug_classes", "project_lineage", "generalization_protocol", "file_rationale"] {
                if !v[k].is_null() { resp[k] = v[k].clone(); }
            }
            Res::json(&resp)
        }
        Err(e) => Res::err(if e.starts_with("No such task") { 404 } else { 400 }, &e),
    }
}

pub(super) fn handle_complete_task(hive: &Arc<Hive>, tid: i64, b: &Value) -> Res {
    let Some(row) = hive.db.get("select id, agent_id, title, status, coalesce(assignee,'agent') as assignee, coalesce(outcome,'') as outcome from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (ts, out_arg) = (now(), s(&b["outcome"]).trim().to_string());
    let outcome = if !out_arg.is_empty() { out_arg } else if !s(&row["outcome"]).trim().is_empty() { s(&row["outcome"]) } else { "Completed by owner".into() };
    let (prog, aid) = (format!("[done] {}", hive_protocol::short(&outcome, 240)), row["agent_id"].as_i64().unwrap_or(0));
    hive.db.run("update tasks set status='done', needs_is_error=0, resume_at=0, why=null, need=null, outcome=?, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(outcome.clone(), prog, ts, ts, ts, tid));
    hive.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, tid));
    ops::resolve_open_clarifications(hive, tid, aid, "owner_complete"); hive.log(aid, tid, 0, "done", &outcome);
    let unblocked = hive.unblock_dependents(tid);
    hive.log(aid, tid, 0, "tool-item", &json!({"tool": "complete_task", "status": "completed", "arguments": {"task": tid, "assignee": s(&row["assignee"]), "unblocked": unblocked.len()}}).to_string());
    hive.bump(); Res::json(&json!({"ok": true, "id": tid, "unblocked": unblocked}))
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
#[cfg(test)]
mod fix_tests {
    use super::*;
    #[test]
    fn state_caps_external_working_1_to_1_and_marks_unblocked_owner_human_required() {
        let dir = std::env::temp_dir().join(format!("hive-st-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (tok, ts) = ("t".repeat(48), now());
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-state','working',?,?)", args!(ts, ts));
        let head = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Ext Head','q','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(head, aid));
        for i in 0..11 { hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,started_at,updated) values(0,'hive',?,'q','[\"mac\"]','normal','working',?,'checklist',?,?,?)", args!(format!("CK {i}"), aid, ts, ts, ts + i)); }
        for i in 0..4 { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts, aid, head, json!({"id": format!("sub-{i}"), "status": "working", "name": format!("S{i}")}).to_string())); }
        let ow_open = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'hive','Sign DNS','q','[]','normal','open',0,'worker','owner',?,?)", args!(ts, ts));
        let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        let tasks = v["tasks"].as_array().unwrap();
        assert_eq!(tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && t["is_session_root"] != true && t["status"] == "working").count(), 4);
        assert!(!tasks.iter().any(|t| t["id"].as_i64() == Some(ow_open)), "personal assignee='owner' tasks must be excluded from /api/state");
        assert_eq!(handle_post_tasks(&hive, &json!({"title":"Owner chore","assignee":"owner"})).status, 400);
        let mk_tz = |tz: &str, off: &str, inm: Option<&str>| { let mut h: HashMap<String, String> = [("authorization".into(), format!("Bearer {tok}")), ("x-hive-tz".into(), tz.into()), ("x-hive-tz-offset".into(), off.into())].into(); if let Some(e) = inm { h.insert("if-none-match".into(), e.into()); } Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: h, body: vec![], peer: "127.0.0.1".into() } };
        let r1 = handle_state(&hive, &mk_tz("America/Chicago", "-360", None));
        let et1 = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).unwrap().1.clone();
        assert_eq!(serde_json::from_slice::<Value>(&r1.body).unwrap()["owner_tz"], json!({"iana": "America/Chicago", "offset_mins": -360, "label": "America/Chicago (UTC-6)"}));
        assert_eq!(handle_state(&hive, &mk_tz("America/Chicago", "-360", Some(&et1))).status, 304);
        let r3 = handle_state(&hive, &mk_tz("Asia/Taipei", "480", Some(&et1)));
        assert_eq!((r3.status, &serde_json::from_slice::<Value>(&r3.body).unwrap()["owner_tz"]), (200, &json!({"iana": "Asia/Taipei", "offset_mins": 480, "label": "Asia/Taipei (UTC+8)"})));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn canonical_waiting_counts_equal_sum_of_listed_projects_and_exclude_owner_tasks() {
        let dir = std::env::temp_dir().join(format!("hive-st-wait-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (tok, ts) = ("w".repeat(48), now());
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        for (sl, tl) in [("proj-a", "Proj A"), ("proj-b", "Proj B"), ("proj-c", "Proj C")] {
            hive.db.run("insert into projects(slug,title,status,updated) values(?,?,'active',?)", args!(sl, tl, ts));
        }
        let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead A','idle',?,?)", args!(ts, ts));
        let a_sub = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub A','idle',?,?)", args!(ts, ts));
        // Proj A: 1 lead needs(owner) + 1 subagent needs with pending approval + 1 subagent needs(parent, excluded) + 1 assignee='owner' (excluded) => 2 waiting.
        let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-a','Lead ask','q','[]','normal','needs',?,'checklist','owner','Pick option','Choose A or B',?,?)", args!(a_lead, ts, ts));
        let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub ask',?,'direct')", args!(ts, json!({"parent_task_id": t_lead}).to_string()));
        let sub_apr_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub owner ask','q','[]','normal','needs',?,'subagent','owner','Confirm deploy','Approve deploy',?,?)", args!(sub_req, a_sub, ts, ts));
        ops::create_approval(&hive, (a_sub, sub_apr_tid), ("mac_shell", "destructive_shell"), ("Approve deploy", "", "h-sub"), ("", ""));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub internal','q','[]','normal','needs',?,'subagent','parent','Internal block','Lead handle',?,?)", args!(sub_req, a_sub, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'proj-a','Legacy owner task','q','[]','normal','open',0,'worker','owner',?,?)", args!(ts, ts));
        // Proj B: 1 needs(error, excluded) + 1 needs with pending approval => 1 waiting.
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(0,'proj-b','Error stall','q','[]','normal','needs',0,'direct',1,'error','Crashed','Retry',?,?)", args!(ts, ts));
        let b_apr = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-b','Pending approval','q','[]','normal','needs',0,'direct','owner','Approve send','Send?',?,?)", args!(ts, ts));
        ops::create_approval(&hive, (0, b_apr), ("browser_click", "outbound_message"), ("Send message", "", "h-b"), ("", ""));
        let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        let v: Value = serde_json::from_slice(&res.body).unwrap();
        let projects = v["projects"].as_array().unwrap();
        let sum_proj: i64 = projects.iter().map(|p| p["waiting_count"].as_i64().unwrap_or(0)).sum();
        assert_eq!(v["home_waiting_count"].as_i64(), Some(3));
        assert_eq!(v["home_waiting_count"].as_i64(), Some(sum_proj));
        assert_eq!(v["waiting_counts"], json!({"proj-a": 2, "proj-b": 1, "proj-c": 0}));
        let pa = projects.iter().find(|p| s(&p["slug"]) == "proj-a").unwrap();
        assert_eq!((pa["waiting_count"].as_i64(), pa["subagent_owner_waiting_count"].as_i64()), (Some(2), Some(1)));
        std::fs::remove_dir_all(dir).ok();
    }
}
