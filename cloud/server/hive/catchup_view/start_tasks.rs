//! Batch task activation (`start_tasks_batch`) and stale start-timestamp refresh logic.

use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const IDLE_RESTART_GAP_MS: i64 = 15 * 60_000;

/// Refreshes `started_at` when activating an idle/backlog task (`open`/`queued`/`idle`/`waiting_on`) that has zero substantive logs (<60s active) or >=15m idle gap.
pub(crate) fn should_refresh_started_at(hive: &Hive, tid: i64, status: &str, prev_started: i64, prev_active_ms: i64, ts: i64) -> bool {
    if prev_started <= 0 { return true; }
    if !matches!(status, "open" | "queued" | "idle" | "waiting_on") { return false; }
    let last_work = hive.db.get("select max(at) as last_at from log where task_id=? and who in ('tool-item','tool','command','files','agent') and text not like '%\"tool\":\"start_tasks\"%' and text not like '%\"tool\":\"add_tasks\"%'", args!(tid)).and_then(|r| r["last_at"].as_i64()).unwrap_or(0);
    (last_work <= 0 && prev_active_ms < 60_000) || ts.saturating_sub(last_work.max(prev_started)) >= IDLE_RESTART_GAP_MS
}

pub fn start_tasks_batch(hive: &Hive, a: &Value) -> Result<Value, String> {
    let top_est = a["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
    let mut targets: Vec<(i64, i64)> = Vec::new();
    if let Some(arr) = a["tasks"].as_array() {
        for item in arr {
            let (tid, est) = if let Some(n) = item.as_i64() { (n, top_est) } else { (item["task"].as_i64().or_else(|| item["id"].as_i64()).unwrap_or(0), item["estimated_mins"].as_i64().unwrap_or(top_est).clamp(0, 10_080)) };
            if tid > 0 { targets.push((tid, est)); }
        }
    } else if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) {
        targets.push((tid, top_est));
    }
    if targets.is_empty() { return Err("Give `task` id or non-empty `tasks` array for start_tasks.".into()); }
    let (ts, mut started, mut blocked_by_deps, mut deferred_to_open) = (now(), Vec::with_capacity(targets.len()), Vec::new(), Vec::new());
    let mut kept_ids: HashSet<i64> = HashSet::new();
    let mut started_per_agent: HashMap<i64, usize> = HashMap::new();
    let mut touched_checklist_agents: Vec<i64> = Vec::new();
    let mut max_cap_hint: Option<(usize, i64, bool)> = None;
    for (tid, est) in targets {
        let Some(row) = hive.db.get("select id, title, status, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee, coalesce(agent_id,0) as agent_id, coalesce(started_at,0) as started_at, coalesce(active_ms,0) as active_ms, coalesce(estimated_mins,0) as estimated_mins, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else {
            return Err(format!("No such task #{tid}."));
        };
        let (aid, title, cur_st, mode, assignee) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["title"]), s(&row["status"]), s(&row["mode"]), s(&row["assignee"]));
        let (prev_started, prev_active_ms) = (row["started_at"].as_i64().unwrap_or(0), row["active_ms"].as_i64().unwrap_or(0));
        if assignee != "owner" {
            let unmet = hive.unresolved_deps(&hive.task_deps(&row));
            if !unmet.is_empty() {
                hive.db.run("update tasks set status=case when status in ('open','idle','working') then 'waiting_on' else status end, updated=? where id=? and status not in ('done','dropped')", args!(ts, tid));
                blocked_by_deps.push(json!({"id": tid, "title": title, "status": "waiting_on", "waiting_on": unmet}));
                continue;
            }
        }
        if mode == "checklist" && aid > 0 && assignee != "owner" {
            let active_subs = hive.active_subagents_for_agent(aid);
            let cap = hive.checklist_working_cap(aid);
            let used = started_per_agent.get(&aid).copied().unwrap_or(0);
            let tid_has_sub = hive.has_active_checklist_subagent(tid, ts);
            let backed_other = if active_subs > 0 && !tid_has_sub {
                hive.agent_checklist_rows(aid, tid, false).into_iter().filter(|r| {
                    let oid = r["id"].as_i64().unwrap_or(0);
                    oid > 0 && !kept_ids.contains(&oid) && hive.has_active_checklist_subagent(oid, ts)
                }).count()
            } else { 0 };
            let occupied_by_subs = active_subs > 0 && !tid_has_sub && (backed_other + used >= cap || hive.is_pure_lead_agent(aid));
            if used >= cap || occupied_by_subs {
                hive.db.run("update tasks set status='open', updated=? where id=? and status='working'", args!(ts, tid));
                deferred_to_open.push(json!({"id": tid, "title": title, "status": "open"}));
                max_cap_hint = Some((cap, active_subs, occupied_by_subs));
                continue;
            }
            *started_per_agent.entry(aid).or_insert(0) += 1;
            kept_ids.insert(tid);
            if !touched_checklist_agents.contains(&aid) { touched_checklist_agents.push(aid); }
        } else {
            kept_ids.insert(tid);
        }
        let is_owner_or_bound = assignee == "owner" || aid > 0;
        let refresh_start = !matches!(cur_st.as_str(), "done" | "dropped") && (is_owner_or_bound || cur_st != "queued") && should_refresh_started_at(hive, tid, &cur_st, prev_started, prev_active_ms, ts);
        let ref_i = i64::from(refresh_start);
        let sql = if is_owner_or_bound {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs','queued') then 'working' else status end, started_at=case when ?1=1 then ?2 else started_at end, active_ms=case when ?1=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 then 0 else human_wait_ms end, phase_changed_at=case when status in ('open','idle','waiting_on','needs','queued') then ?2 else phase_changed_at end, estimated_mins=case when ?3>0 then ?3 else estimated_mins end, updated=case when status in ('done','dropped') then updated else ?2 end where id=?4"
        } else {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs') then 'working' else status end, started_at=case when ?1=1 then ?2 else started_at end, active_ms=case when ?1=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 then 0 else human_wait_ms end, phase_changed_at=case when status in ('open','idle','waiting_on','needs') then ?2 else phase_changed_at end, estimated_mins=case when ?3>0 then ?3 else estimated_mins end, updated=case when status in ('done','dropped') then updated else ?2 end where id=?4"
        };
        hive.db.run(sql, args!(ref_i, ts, est, tid));
        if mode == "checklist" && aid > 0 && !title.trim().is_empty() {
            hive.db.run("update tasks set progress=?, updated=? where agent_id=? and coalesce(mode,'worker')!='checklist' and status='working'", args!(format!("Working on {}", short(title.trim(), 180)), ts, aid));
            hive.db.run("update agents set task_id=?1, updated=?2 where id=?3 and exists (select 1 from tasks t where t.id=agents.task_id and coalesce(t.mode,'worker')='checklist' and t.status='done')", args!(tid, ts, aid));
        }
        if !is_owner_or_bound { let _ = hive.start_now(tid); }
        let eff_started = if refresh_start { ts } else { prev_started.max(0) };
        let eff_est = if est > 0 { est } else { row["estimated_mins"].as_i64().unwrap_or(0) };
        let elapsed_mins = (ts - eff_started).max(0) / 60_000;
        let eff_st = if matches!(cur_st.as_str(), "done" | "dropped") { cur_st } else { "working".into() };
        started.push(json!({"id": tid, "title": title, "status": eff_st, "started_at": eff_started, "estimated_mins": eff_est, "elapsed_mins": elapsed_mins}));
    }
    let mut demoted_to_open: Vec<i64> = touched_checklist_agents.into_iter().flat_map(|aid| hive.demote_excess_working_checklists(aid, &kept_ids, ts)).collect();
    if !demoted_to_open.is_empty() && !started.is_empty() {
        let demoted_set: HashSet<i64> = demoted_to_open.iter().copied().collect();
        let mut kept_started = Vec::with_capacity(started.len());
        let mut moved_ids: HashSet<i64> = HashSet::new();
        for item in started {
            let sid = item["id"].as_i64().unwrap_or(0);
            if sid > 0 && demoted_set.contains(&sid) {
                moved_ids.insert(sid);
                deferred_to_open.push(json!({"id": sid, "title": s(&item["title"]), "status": "open"}));
                if max_cap_hint.is_none() {
                    if let Some(aid) = hive.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(sid)).and_then(|r| r["aid"].as_i64()).filter(|&a| a > 0) {
                        let subs = hive.active_subagents_for_agent(aid);
                        max_cap_hint = Some((hive.checklist_working_cap(aid), subs, subs > 0));
                    }
                }
            } else {
                kept_started.push(item);
            }
        }
        started = kept_started;
        if !moved_ids.is_empty() { demoted_to_open.retain(|id| !moved_ids.contains(id)); }
    }
    hive.bump();
    if started.is_empty() && !deferred_to_open.is_empty() {
        let first_id = deferred_to_open.first().and_then(|x| x["id"].as_i64()).unwrap_or(0);
        let ids = deferred_to_open.iter().filter_map(|x| x["id"].as_i64()).map(|id| format!("#{id}")).collect::<Vec<_>>().join(", ");
        let err = match max_cap_hint {
            Some((0, _, _)) => format!("Cannot start {ids}: active concurrency cap is 0 (0 running subagents on this lead). Delegate via `spawn_subagent(..., target_tasks=[{first_id}])` so the task moves atomically to `working`, or chain prerequisites via `depends_on=[<task_id>]`."),
            Some((cap, subs, true)) if subs > 0 => format!("Cannot start {ids} directly on the Lead thread while active subagent(s) occupy all {cap} working slot(s) (strict 1:1 parity). Immediately call spawn_subagent(..., target_tasks=[{first_id}]) to run {ids} in parallel so it moves atomically to In progress."),
            Some((cap, subs, _)) if subs > 0 => format!("Cannot start {ids}: active concurrency cap reached ({cap} active slot(s) for {subs} running subagent(s) — strict 1:1 parity). Spawn another subagent with `target_tasks=[{first_id}]` or chain sequential follow-ups via `depends_on=[<current_task_id>]`."),
            _ => format!("Cannot start {ids}: active concurrency cap reached (1 solo worker slot, 0 running subagents). Finish or pause the current task first, delegate via `spawn_subagent(..., target_tasks=[{first_id}])`, or chain via `depends_on=[<current_task_id>]`."),
        };
        return Err(err);
    }
    let mut out = json!({"ok": true, "started": started, "demoted_to_open": demoted_to_open});
    if !blocked_by_deps.is_empty() { out["skipped_blocked"] = json!(blocked_by_deps); }
    if !deferred_to_open.is_empty() {
        out["deferred_to_open"] = json!(deferred_to_open);
        out["queued_overflow"] = json!(deferred_to_open);
        if let Some((cap, subs, occupied)) = max_cap_hint {
            out["warning"] = json!(if cap == 0 { "Active concurrency cap is 0 (0 running subagents on this lead). Delegate via spawn_subagent(..., target_tasks=[task_id]), or link prerequisites via depends_on=[<task_id>] so follow-ups stay in waiting_on.".to_string() } else if subs > 0 && occupied { format!("Active subagent(s) occupy all {cap} working slot(s) (strict 1:1 parity). Call spawn_subagent(..., target_tasks=[<id>]) to run additional tasks in parallel.") } else if subs > 0 { format!("Active concurrency cap reached ({cap} active slot(s) for {subs} running subagent(s) — strict 1:1 parity). Spawn another subagent or link sequential follow-ups via depends_on=[<current_task_id>] so they stay in waiting_on.") } else { "Active concurrency cap reached (1 solo worker slot, 0 running subagents). Only mark tasks In progress when actively worked on right now; link sequential follow-up tasks via depends_on=[<current_task_id>] so they stay in waiting_on.".to_string() });
        }
    }
    Ok(out)
}
