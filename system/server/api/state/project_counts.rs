use super::subagents::live_transcript_subagent_ids;
use crate::api::s;
use crate::{args, db::now, hive::Hive};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const PROJECT_SUMMARY_CACHE_TTL_MS: i64 = 15_000;
type ProjectSummaryKey = (usize, PathBuf);
type ProjectFingerprint = Vec<(String, String, String, i64, i64)>;
type ProjectSummaryVal = (HashMap<String, i64>, HashMap<String, i64>, HashMap<String, i64>);
struct ProjectSummaryCacheEntry { at: i64, fingerprint: ProjectFingerprint, val: ProjectSummaryVal }
static PROJECT_SUMMARY_CACHE: OnceLock<Mutex<HashMap<ProjectSummaryKey, ProjectSummaryCacheEntry>>> = OnceLock::new();
#[cfg(test)]
pub(super) static PROJECT_SUMMARY_BUILD_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn project_fingerprint(projects: &[Value], lead_map: &HashMap<String, (i64, i64)>) -> ProjectFingerprint {
    let mut fp: ProjectFingerprint = projects.iter().map(|p| {
        let slug = s(&p["slug"]).trim().to_ascii_lowercase();
        let (la, lt) = lead_map.get(&slug).copied().unwrap_or((0, 0));
        (slug, s(&p["title"]), s(&p["path"]), la, lt)
    }).collect();
    fp.sort();
    fp
}

pub(super) fn batch_project_summary_cached(hive: &Hive, projects: &[Value], lead_map: &HashMap<String, (i64, i64)>, cacheable: bool) -> ProjectSummaryVal {
    if !cacheable {
        #[cfg(test)] PROJECT_SUMMARY_BUILD_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (last_out, created) = batch_project_timestamps(hive, projects);
        return (batch_project_done_counts(hive, projects, lead_map), last_out, created);
    }
    let key: ProjectSummaryKey = (hive as *const Hive as usize, hive.state.clone());
    let fp = project_fingerprint(projects, lead_map);
    let cur = now();
    if let Ok(g) = PROJECT_SUMMARY_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some(e) = g.get(&key) {
            if cur.saturating_sub(e.at) < PROJECT_SUMMARY_CACHE_TTL_MS && e.fingerprint == fp {
                return e.val.clone();
            }
        }
    }
    #[cfg(test)] PROJECT_SUMMARY_BUILD_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (last_out, created) = batch_project_timestamps(hive, projects);
    let val = (batch_project_done_counts(hive, projects, lead_map), last_out, created);
    if let Ok(mut g) = PROJECT_SUMMARY_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= 16 && !g.contains_key(&key) {
            g.retain(|_, e| cur.saturating_sub(e.at) < PROJECT_SUMMARY_CACHE_TTL_MS);
            if g.len() >= 16 { g.clear(); }
        }
        g.insert(key, ProjectSummaryCacheEntry { at: now(), fingerprint: fp, val: val.clone() });
    }
    val
}

fn batch_project_done_counts(hive: &Hive, projects: &[Value], lead_map: &HashMap<String, (i64, i64)>) -> HashMap<String, i64> {
    let rows = hive.db.all(
        "SELECT t.id, t.agent_id, trim(coalesce(t.project,'')) as project, coalesce(t.mode,'worker') as mode
         FROM tasks t LEFT JOIN agents a ON a.id=t.agent_id LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status='done' AND coalesce(t.quote,'')!='Imported session' AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!='' AND coalesce(a.role,'')!='subagent' AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%' AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%' AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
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
                let (aid, tid) = (r["agent_id"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0));
                if lead_aid > 0 && !((aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid)) { continue; }
            }
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

fn batch_project_timestamps(hive: &Hive, projects: &[Value]) -> (HashMap<String, i64>, HashMap<String, i64>) {
    let rows = hive.db.all(
        "SELECT trim(coalesce(t.project,'')) as project, max(coalesce(t.outcome_at,0)) as max_outcome_at, min(case when coalesce(t.at,0)>0 then t.at end) as min_at
         FROM tasks t LEFT JOIN agents a ON a.id=t.agent_id LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status!='dropped' AND coalesce(t.quote,'')!='Imported session' AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!='' AND coalesce(a.role,'')!='subagent' AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%' AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%' AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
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
        if mo > 0 { let e = last_out.entry(key.clone()).or_insert(0); if mo > *e { *e = mo; } }
        if let Some(ma) = r["min_at"].as_i64().filter(|&v| v > 0) { created.entry(key).and_modify(|e| *e = (*e).min(ma)).or_insert(ma); }
    }
    (last_out, created)
}

pub(super) fn enforce_state_subagent_parity(hive: &Hive, tasks: &mut [Value], agents_with_checklists: &HashSet<i64>) {
    let mut working_ck_agents: HashSet<i64> = HashSet::new();
    for task in tasks.iter() {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 && s(&task["mode"]) == "checklist" && s(&task["status"]) == "working" && s(&task["assignee"]) != "owner" && task["is_subagent"] != true {
            working_ck_agents.insert(aid);
        }
    }
    for task in tasks.iter_mut() {
        let (aid, mode) = (task["agent_id"].as_i64().unwrap_or(0), s(&task["mode"]));
        let is_root = aid > 0 && s(&task["assignee"]) != "owner" && task["is_subagent"] != true
            && ((!matches!(mode.as_str(), "checklist" | "external") && agents_with_checklists.contains(&aid))
                || (mode == "external" && s(&task["status"]) == "working" && working_ck_agents.contains(&aid)));
        task["is_session_root"] = json!(is_root);
    }
    let ts_cap = now();
    hive.project_state_subagent_parity(tasks);
    let mut working_by_agent: HashMap<i64, Vec<(usize, Option<String>, i64, i64)>> = HashMap::new();
    for (idx, task) in tasks.iter().enumerate() {
        let (aid, mode) = (task["agent_id"].as_i64().unwrap_or(0), s(&task["mode"]));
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
        let (mut kept, mut non_sub_kept, mut seen_subs) = (0usize, 0usize, HashSet::<String>::new());
        for (idx, ok, _, _) in rows {
            if ok.as_ref().is_some_and(|k| !seen_subs.insert(k.clone())) || (ok.is_none() && allow_non_sub && non_sub_kept >= 1) || kept >= cap {
                tasks[idx]["status"] = json!(if tasks[idx]["blocked_by"].as_array().is_some_and(|a| !a.is_empty()) { "waiting_on" } else { "open" });
            } else { kept += 1; if ok.is_none() { non_sub_kept += 1; } }
        }
    }
}

pub(super) fn aggregate_project_counts(
    tasks: &[Value],
    projects_list: &mut [Value],
    lead_map: &HashMap<String, (i64, i64)>,
    proj_done_counts: &HashMap<String, i64>,
    db_proj_last_outcome: &HashMap<String, i64>,
    db_proj_created: &HashMap<String, i64>,
) -> (serde_json::Map<String, Value>, i64) {
    let (mut visible_done_counts, mut visible_unread_counts): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    let (mut visible_last_outcome, mut visible_created): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    for task in tasks {
        if s(&task["assignee"]) == "owner" || task["is_subagent"] == true || task["is_system_service"] == true { continue; }
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&task["project"]), projects_list);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        let oa = task["outcome_at"].as_i64().unwrap_or(0);
        if oa > 0 { visible_last_outcome.entry(key.clone()).and_modify(|e| *e = (*e).max(oa)).or_insert(oa); }
        if let Some(at_v) = task["at"].as_i64().filter(|&v| v > 0) { visible_created.entry(key.clone()).and_modify(|e| *e = (*e).min(at_v)).or_insert(at_v); }
        if s(&task["status"]) != "done" || task["is_session_root"] == true { continue; }
        if crate::hive::project_lead::is_named_project(&canon) {
            if let Some(&(lead_aid, lead_tid)) = lead_map.get(&key) {
                let (aid, tid) = (task["agent_id"].as_i64().unwrap_or(0), task["id"].as_i64().unwrap_or(0));
                if lead_aid > 0 && !((aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid)) { continue; }
            }
        }
        *visible_done_counts.entry(key.clone()).or_insert(0) += 1;
        let (reviewed, updated) = (task["reviewed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0));
        if !(reviewed > 0 && reviewed >= updated) { *visible_unread_counts.entry(key).or_insert(0) += 1; }
    }
    let listed_project_keys: HashSet<String> = projects_list.iter().map(|p| s(&p["slug"]).trim().to_ascii_lowercase()).filter(|k| !k.is_empty()).collect();
    let agents_with_waiting_child: HashSet<i64> = tasks.iter().filter_map(|t| {
        let aid = t["agent_id"].as_i64().unwrap_or(0);
        (aid > 0 && t["is_session_root"] != true && t["is_subagent"] != true && s(&t["status"]) == "needs" && t["human_required"] == true).then_some(aid)
    }).collect();
    let (mut project_waiting_counts, mut project_subagent_waiting_counts): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    let mut counted_waiting_tids: HashSet<i64> = HashSet::new();
    for task in tasks {
        let (tid, aid) = (task["id"].as_i64().unwrap_or(0), task["agent_id"].as_i64().unwrap_or(0));
        if tid <= 0 || task["is_system_service"] == true || s(&task["assignee"]) == "owner" { continue; }
        if task["is_session_root"] == true && agents_with_waiting_child.contains(&aid) { continue; }
        if s(&task["status"]) != "needs" || task["human_required"] != true { continue; }
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&task["project"]), projects_list);
        let key = canon.trim().to_ascii_lowercase();
        if key.is_empty() || !listed_project_keys.contains(&key) || !counted_waiting_tids.insert(tid) { continue; }
        *project_waiting_counts.entry(key.clone()).or_insert(0) += 1;
        if task["is_subagent"] == true { *project_subagent_waiting_counts.entry(key).or_insert(0) += 1; }
    }
    let (mut waiting_counts_map, mut home_waiting_count) = (serde_json::Map::new(), 0i64);
    for p in projects_list.iter_mut() {
        let slug = s(&p["slug"]);
        let key = slug.trim().to_ascii_lowercase();
        let (vis_done, wc, sub_wc) = (visible_done_counts.get(&key).copied().unwrap_or(0), project_waiting_counts.get(&key).copied().unwrap_or(0), project_subagent_waiting_counts.get(&key).copied().unwrap_or(0));
        p["primary_agent_id"] = json!(lead_map.get(&key).map(|&(aid, _)| aid).unwrap_or(0));
        p["done_count"] = json!(proj_done_counts.get(&key).copied().unwrap_or(0).max(vis_done));
        p["unread_done_count"] = json!(visible_unread_counts.get(&key).copied().unwrap_or(0));
        p["waiting_count"] = json!(wc);
        p["subagent_owner_waiting_count"] = json!(sub_wc);
        if !slug.is_empty() { waiting_counts_map.insert(slug, json!(wc)); }
        home_waiting_count += wc;
        p["last_outcome_at"] = json!(visible_last_outcome.get(&key).copied().unwrap_or(0).max(db_proj_last_outcome.get(&key).copied().unwrap_or(0)));
        let created_at = match (visible_created.get(&key).copied().filter(|&v| v > 0), db_proj_created.get(&key).copied().filter(|&v| v > 0)) {
            (Some(a), Some(b)) => a.min(b), (Some(a), None) | (None, Some(a)) => a, (None, None) => p["updated"].as_i64().unwrap_or(0),
        };
        p["created_at"] = json!(created_at);
    }
    (waiting_counts_map, home_waiting_count)
}

pub(super) fn roll_up_live_subagent_timing(tasks: &mut [Value]) {
    let (mut live_sub_act, mut live_sub_by_target, mut live_sub_start, mut live_sub_start_by_target): (HashMap<i64, i64>, HashMap<i64, i64>, HashMap<i64, i64>, HashMap<i64, i64>) = Default::default();
    for task in tasks.iter() {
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
    if live_sub_act.is_empty() { return; }
    for task in tasks.iter_mut() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn project_summary_cache_survives_state_ver_bump_and_invalidates_on_project_list_change() {
        let dir = std::env::temp_dir().join(format!("hive-proj-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        hive.db.run("insert into tasks(request_id,project,title,quote,status,mode,at,updated,outcome_at) values(0,'alpha','T1','q','done','direct',?,?,?)", args!(ts - 10_000, ts, ts));
        let leads = HashMap::new();
        let projs1 = vec![json!({"slug":"alpha","title":"Alpha","path":""})];
        let b0 = PROJECT_SUMMARY_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        let (d1, o1, c1) = batch_project_summary_cached(&hive, &projs1, &leads, true);
        let b1 = PROJECT_SUMMARY_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!((b1, d1.get("alpha").copied(), o1.get("alpha").copied(), c1.get("alpha").copied()), (b0 + 1, Some(1), Some(ts), Some(ts - 10_000)));
        hive.bump();
        let (d2, _, _) = batch_project_summary_cached(&hive, &projs1, &leads, true);
        assert_eq!((PROJECT_SUMMARY_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst), d2.get("alpha").copied()), (b1, Some(1)));
        let projs2 = vec![json!({"slug":"alpha","title":"Alpha","path":""}), json!({"slug":"beta","title":"Beta","path":""})];
        let _ = batch_project_summary_cached(&hive, &projs2, &leads, true);
        assert_eq!(PROJECT_SUMMARY_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst), b1 + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
