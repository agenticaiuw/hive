//! Cached task outcome payload assembly, subagent step merging, and outcome revision history.

use super::diffs::enrich_step_edit_fields_opt;
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_OUTCOME_CACHE: usize = 256;
const MAX_DIFF_CHECKED_CACHE: usize = 2048;
const LIVE_OUTCOME_BUCKET_MS: i64 = 5_000;
type OutcomeCacheKey = (usize, PathBuf, i64, String, i64, i64, i64, usize, i64, i64, usize, i64);
type DiffCheckedKey = (usize, PathBuf, i64);
type DiffCheckedStamp = (i64, i64, usize);
static OUTCOME_CACHE: OnceLock<Mutex<HashMap<i64, (OutcomeCacheKey, Value)>>> = OnceLock::new();
static DIFF_CHECKED_CACHE: OnceLock<Mutex<HashMap<DiffCheckedKey, DiffCheckedStamp>>> = OnceLock::new();

#[cfg(test)]
pub(super) fn diff_checked_stamp_for_test(hive: &Hive, tid: i64) -> Option<DiffCheckedStamp> {
    let key: DiffCheckedKey = (hive as *const Hive as usize, hive.state.clone(), tid);
    DIFF_CHECKED_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().ok().and_then(|g| g.get(&key).copied())
}
#[cfg(test)]
pub(super) const LIVE_OUTCOME_BUCKET_MS_FOR_TEST: i64 = LIVE_OUTCOME_BUCKET_MS;

pub fn task_outcome_view_row(hive: &Hive, tid: i64, rev: i64) -> Option<Value> {
    if rev > 0 {
        hive.db.get("select t.id, t.title, coalesce(r.outcome_html,'') as outcome_html, coalesce(t.view_state,'{}') as view_state from task_outcome_revisions r join tasks t on t.id=r.task_id where r.id=? and r.task_id=?", args!(rev, tid))
    } else {
        hive.db.get("select id, agent_id, request_id, coalesce(mode,'worker') as mode, title, coalesce(outcome_html,'') as outcome_html, coalesce(view_state,'{}') as view_state from tasks where id=?", args!(tid))
    }
}

fn active_backing_subagent(hive: &Hive, tid: i64, deps: &[i64]) -> Option<Value> {
    let pick_live = |sub_tid: i64| -> Option<Value> {
        let r = hive.db.get("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.status, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce(t.updated,t.at,0) as updated, coalesce(a.status,'') as agent_status, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort from tasks t left join agents a on a.id=t.agent_id where t.id=? and coalesce(t.mode,'worker')!='checklist'", args!(sub_tid))?;
        let said = r["agent_id"].as_i64().unwrap_or(0);
        (matches!(s(&r["status"]).as_str(), "working" | "open") && (said <= 0 || s(&r["agent_status"]) == "working")).then_some(r)
    };
    if let Some(b) = hive.live_subagent_for_target_task(tid, 0, true).and_then(|b| pick_live(b["id"].as_i64().unwrap_or(0))) { return Some(b); }
    deps.iter().copied().filter(|&d| d > 0 && d != tid).find_map(|d| pick_live(d).filter(|r| hive.is_subagent_task(r["agent_id"].as_i64().unwrap_or(0), d)))
}

fn completed_delegated_subagents(hive: &Hive, tid: i64, deps: &[i64], exclude_tid: i64) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    if exclude_tid > 0 { seen.insert(exclude_tid); }
    for &d in deps {
        if d <= 0 || d == tid || !seen.insert(d) { continue; }
        if let Some(r) = hive.db.get("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.status from tasks t where t.id=? and coalesce(t.mode,'worker')!='checklist' and t.status='done'", args!(d)) {
            if hive.is_subagent_task(r["agent_id"].as_i64().unwrap_or(0), d) { out.push(r); }
        }
    }
    out
}

pub fn task_outcome_payload(hive: &Hive, tid: i64) -> Option<Value> {
    let ts_now = now();
    let meta = hive.db.get(
        "select t.status, t.updated, coalesce(t.reviewed_at,0) as reviewed_at, coalesce(t.depends_on,0) as depends_on, coalesce(t.depends_on_json,'') as depends_on_json, length(cast(coalesce(t.outcome,'') as blob)) as out_len, length(cast(coalesce(t.outcome_diff,'') as blob)) as diff_len, coalesce((select count(*) from task_outcome_revisions orv where orv.task_id=t.id), 0) as rev_count, coalesce((select max(id) from log where task_id=t.id), 0) as max_log_id, coalesce((select max(id) from objects where kind='clarification_trajectory' and scope=?2 and status='open'), 0) as clarify_id from tasks t where t.id=?1",
        args!(tid, format!("task:{tid}")),
    )?;
    let st_meta = s(&meta["status"]);
    let (active_sub_tid, active_sub_updated) = if matches!(st_meta.as_str(), "waiting_on" | "working") {
        let deps_meta = hive.task_deps(&meta);
        if let Some(sub) = active_backing_subagent(hive, tid, &deps_meta) {
            let stid = sub["id"].as_i64().unwrap_or(0);
            let sub_log_max = hive.db.get("select coalesce(max(id),0) as ml from log where task_id=?", args!(stid)).and_then(|r| r["ml"].as_i64()).unwrap_or(0);
            (stid, sub["updated"].as_i64().unwrap_or(0).saturating_add(sub_log_max))
        } else { (0, 0) }
    } else { (0, 0) };
    let live_bucket = if st_meta == "working" || active_sub_tid > 0 { ts_now / LIVE_OUTCOME_BUCKET_MS } else { 0 };
    let (meta_updated, meta_max_log_id, meta_out_len) = (
        meta["updated"].as_i64().unwrap_or(0),
        meta["max_log_id"].as_i64().unwrap_or(0),
        meta["out_len"].as_i64().unwrap_or(0).max(0) as usize,
    );
    let mut cache_key: OutcomeCacheKey = (
        hive as *const Hive as usize, hive.state.clone(), tid, st_meta,
        meta_updated, meta["rev_count"].as_i64().unwrap_or(0),
        active_sub_updated, meta["diff_len"].as_i64().unwrap_or(0).max(0) as usize,
        meta_max_log_id, meta["clarify_id"].as_i64().unwrap_or(0),
        meta_out_len, live_bucket,
    );
    if let Ok(g) = OUTCOME_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((k, cached)) = g.get(&tid) { if *k == cache_key { return Some(cached.clone()); } }
    }
    let mut row = hive.db.get("select id, request_id, agent_id, at, title, status, mode, quote, outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, why, need, progress, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at, coalesce(assignee,'agent') as assignee, coalesce(due_at,0) as due_at from tasks where id=?", args!(tid))?;
    let aid = row["agent_id"].as_i64().unwrap_or(0);
    let (created_at, updated_at, mode) = (row["at"].as_i64().unwrap_or(0), row["updated"].as_i64().unwrap_or(0), s(&row["mode"]));
    let mut recalled: Vec<Value> = Vec::new();
    let mut seen_rec: HashSet<(String, i64)> = Default::default();
    // Scope behavioral disclosures strictly to this exact task (never bleed 24 passive session-wide context rules into every task).
    let inf_rows = hive.db.all("select text from log where who='influence' and task_id=? order by id desc limit 20", args!(tid));
    for r in inf_rows {
        if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
            for it in v["items"].as_array().or_else(|| v["influences"].as_array()).into_iter().flatten() {
                let kind = if s(&it["kind"]).eq_ignore_ascii_case("memory") { "memory" } else { "rule" };
                let rid = it["id"].as_i64().unwrap_or(0);
                if rid > 0 && seen_rec.insert((kind.into(), rid)) {
                    let (full_title, quote, created, scope, namespace, active, tier) = if kind == "rule" {
                        hive.db.get("select text, quote, coalesce(scope,'') as scope, coalesce(active,1) as active, coalesce(namespace,'') as namespace, coalesce(when_json,'') as when_json, at from rules where id=?", args!(rid))
                            .map(|rr| {
                                let ns = { let c = s(&rr["namespace"]); if !c.is_empty() { c } else { serde_json::from_str::<Value>(&s(&rr["when_json"])).ok().and_then(|w| w["namespace"].as_str().map(String::from)).unwrap_or_default() } };
                                (s(&rr["text"]), s(&rr["quote"]), rr["at"].as_i64().unwrap_or(0), s(&rr["scope"]), ns, rr["active"].as_i64().unwrap_or(1) != 0, String::new())
                            }).unwrap_or_else(|| (String::new(), String::new(), 0, String::new(), String::new(), false, String::new()))
                    } else {
                        hive.db.get("select key, title, value, coalesce(tier,'') as tier, coalesce(meta,'{}') as meta, coalesce(archived_at,0) as archived_at, updated from memory where id=?", args!(rid))
                            .map(|mr| {
                                let t = if !s(&mr["title"]).is_empty() { s(&mr["title"]) } else { s(&mr["key"]) };
                                let m: Value = serde_json::from_str(&s(&mr["meta"])).unwrap_or(Value::Null);
                                let (tier, msc) = (s(&mr["tier"]), s(&m["scope"]));
                                (t, s(&mr["value"]), mr["updated"].as_i64().unwrap_or(0), if !msc.is_empty() { msc } else { tier.clone() }, s(&m["category"]), mr["archived_at"].as_i64().unwrap_or(0) == 0, tier)
                            }).unwrap_or_else(|| (String::new(), String::new(), 0, String::new(), String::new(), false, String::new()))
                    };
                    let title_out = if !s(&it["title"]).trim().is_empty() { s(&it["title"]) } else { full_title };
                    let mut entry = json!({"kind":kind,"id":rid,"title":title_out,"scope":scope,"namespace":namespace,"active":active,"default_action":s(&it["default_action"]),"changed_to":s(&it["changed_to"]),"quote":quote,"created_at":created,"source":"influence"});
                    if !tier.is_empty() { entry["tier"] = json!(tier); }
                    recalled.push(entry);
                }
            }
        }
    }
    recalled.truncate(12);
    let (st, deps) = (s(&row["status"]), hive.task_deps(&row));
    let backing_sub = matches!(st.as_str(), "waiting_on" | "working").then(|| active_backing_subagent(hive, tid, &deps)).flatten();
    let mut steps = hive.db.all("select id, at, who, text from log where task_id=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','context','influence') order by id desc limit 120", args!(tid));
    steps.reverse();
    for st_row in &mut steps { hive_protocol::compact_log_row(st_row); }
    let mut backing_sub_act_ms: i64 = 0;
    let active_sub_tid = backing_sub.as_ref().and_then(|sub| sub["id"].as_i64()).unwrap_or(0);
    let done_subs = completed_delegated_subagents(hive, tid, &deps, active_sub_tid);
    let mut seen_step_ids: HashSet<i64> = steps.iter().filter_map(|r| r["id"].as_i64()).collect();
    let mut merged_sub_steps = false;
    for dsub in &done_subs {
        let (d_tid, d_aid, d_name) = (dsub["id"].as_i64().unwrap_or(0), dsub["agent_id"].as_i64().unwrap_or(0), s(&dsub["title"]));
        let mut d_steps = if d_aid > 0 && d_aid != aid { hive.db.all("select id, at, who, text from log where (task_id=?1 or agent_id=?2) and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 40", args!(d_tid, d_aid)) } else { hive.db.all("select id, at, who, text from log where task_id=?1 and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 40", args!(d_tid)) };
        d_steps.reverse();
        for mut sr in d_steps {
            hive_protocol::compact_log_row(&mut sr);
            sr["subagent_task_id"] = json!(d_tid); sr["subagent_name"] = json!(d_name.clone()); sr["source"] = json!("subagent");
            if sr["id"].as_i64().is_none_or(|id| id == 0 || seen_step_ids.insert(id)) { steps.push(sr); merged_sub_steps = true; }
        }
    }
    if let Some(ref sub) = backing_sub {
        let (sub_tid, sub_aid, sub_name) = (sub["id"].as_i64().unwrap_or(0), sub["agent_id"].as_i64().unwrap_or(0), s(&sub["title"]));
        let (s_act, _, _) = crate::hive::manager_autopsy::resolve_timing(sub, crate::hive::timing_analytics::task_duration(hive, sub, ts_now), ts_now);
        backing_sub_act_ms = s_act.max(0);
        let mut sub_steps = if sub_aid > 0 && sub_aid != aid { hive.db.all("select id, at, who, text from log where (task_id=?1 or agent_id=?2) and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 120", args!(sub_tid, sub_aid)) } else { hive.db.all("select id, at, who, text from log where task_id=?1 and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','agent') and who!='orchestrator' order by id desc limit 120", args!(sub_tid)) };
        sub_steps.reverse();
        let (mut sub_upd, mut sub_prog) = (sub["updated"].as_i64().unwrap_or(0), s(&sub["progress"]).trim().to_string());
        for mut sr in sub_steps {
            hive_protocol::compact_log_row(&mut sr);
            sub_upd = sub_upd.max(sr["at"].as_i64().unwrap_or(0));
            if sub_prog.is_empty() && matches!(s(&sr["who"]).as_str(), "progress" | "agent") { let t = ops::summary_text(&s(&sr["text"])).trim().to_string(); if !t.is_empty() { sub_prog = short(&t, 240); } }
            sr["subagent_task_id"] = json!(sub_tid); sr["subagent_name"] = json!(sub_name.clone()); sr["source"] = json!("subagent");
            if sr["id"].as_i64().is_none_or(|id| id == 0 || seen_step_ids.insert(id)) { steps.push(sr); merged_sub_steps = true; }
        }
        row["active_subagent"] = json!({"id": format!("task-{sub_tid}"), "task_id": sub_tid, "name": sub_name, "status": s(&sub["status"]), "progress": sub_prog, "model": s(&sub["model"]), "effort": s(&sub["effort"]), "started_at": sub["started_at"].as_i64().unwrap_or(0), "at": sub["at"].as_i64().unwrap_or(0), "active_ms": backing_sub_act_ms, "updated": sub_upd});
    } else if steps.is_empty() && mode == "checklist" && aid > 0 && created_at > 0 {
        let end_ts = if updated_at > created_at { updated_at + 15_000 } else { ts_now };
        steps = hive.db.all("select id, at, who, text from log where agent_id=? and at>=? and at<=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite') order by id desc limit 120", args!(aid, created_at.saturating_sub(10_000), end_ts));
        steps.reverse();
        for st_row in &mut steps { hive_protocol::compact_log_row(st_row); }
    }
    if merged_sub_steps {
        steps.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
        if steps.len() > 120 { steps.drain(0..steps.len() - 120); }
    }
    // Tasks stay flat on the first layer (no nested cross-task dropdown chains inside a Task detail view).
    let follows_up_id = row["follows_up_id"].as_i64().unwrap_or(0);
    let thread_chain: Vec<Value> = Vec::new();
    let follow_ups: Vec<Value> = Vec::new();
    let follows_up = if follows_up_id > 0 {
        hive.db.get("select id, title, status, updated, coalesce(outcome,'') as outcome from tasks where id=?", args!(follows_up_id))
    } else { None };
    if s(&row["outcome"]).trim().is_empty() && matches!(st.as_str(), "needs" | "done") {
        for lr in hive.db.all("select text from log where task_id=? and who in ('agent','done') order by id desc limit 10", args!(tid)) {
            let raw = s(&lr["text"]);
            let (clean, _) = crate::hive::split_trailing_end_turn(&raw);
            if !clean.trim().is_empty() { row["outcome"] = json!(clean.trim()); break; }
        }
    }
    if st == "needs" {
        let cl = ops::open_clarify_for(hive, tid);
        if cl["non_blocking"] == true { row["follow_up"] = cl; } else { row["clarify"] = cl; }
    } else if matches!(st.as_str(), "working" | "open" | "queued" | "waiting_on") {
        let cl = ops::open_clarify_for(hive, tid);
        if !cl.is_null() {
            if cl["non_blocking"] == true { row["follow_up"] = cl; } else { row["clarify"] = cl; }
        }
    } else if st == "done" {
        let fu = ops::open_clarify_for(hive, tid);
        if fu["non_blocking"] == true { row["follow_up"] = fu; }
    }
    ops::enrich_task_deps(hive, &mut row);
    crate::hive::manager_autopsy::enrich_task_timing(hive, &mut row, ts_now);
    if let Some(ref sub) = backing_sub {
        row["timing_paused"] = json!(false);
        let sub_start = sub["started_at"].as_i64().filter(|&v| v > 0).or_else(|| sub["at"].as_i64().filter(|&v| v > 0)).unwrap_or(0);
        let row_start = row["started_at"].as_i64().unwrap_or(0);
        if sub_start > 0 && (row_start <= 0 || sub_start < row_start) { row["started_at"] = json!(sub_start); }
        if st == "waiting_on" && backing_sub_act_ms > 0 {
            let total_act = row["active_ms"].as_i64().unwrap_or(0).max(0) + backing_sub_act_ms;
            row["active_ms"] = json!(total_act);
            row["active_mins"] = json!(((total_act as f64 / 60_000.0) * 100.0).round() / 100.0);
        }
    }
    let controls = crate::hive::settings_catalog::hydrate_controls(hive, &s(&row["controls_json"]));
    row["controls"] = json!(controls);
    let diff_key: DiffCheckedKey = (hive as *const Hive as usize, hive.state.clone(), tid);
    let diff_stamp: DiffCheckedStamp = (meta_updated, meta_max_log_id, meta_out_len);
    let mut cur_diff = s(&row["outcome_diff"]);
    let diff_already_checked = DIFF_CHECKED_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|g| g.get(&diff_key).copied())
        == Some(diff_stamp);
    let allow_step_git = cur_diff.trim().is_empty() && !diff_already_checked;
    let allow_synth_diff = allow_step_git && st != "working";
    let folder_pb = allow_step_git.then(|| hive.task_folder(tid)).filter(|f| !f.trim().is_empty()).map(PathBuf::from);
    let mut git_cache: HashMap<String, Option<(String, usize, usize)>> = HashMap::new();
    for st_row in &mut steps { enrich_step_edit_fields_opt(folder_pb.as_deref(), st_row, &mut git_cache, allow_step_git); }
    if allow_synth_diff {
        let repo_dir = folder_pb.as_deref().filter(|p| p.join(".git").exists()).or_else(|| hive.repo.as_deref().filter(|p| p.join(".git").exists()));
        let synth = crate::db::outcome_diff::synthesize_task_outcome_diff(repo_dir, &s(&row["outcome"]), &steps, &[], None);
        if !synth.is_empty() {
            hive.db.run("update tasks set outcome_diff=?1 where id=?2 and coalesce(outcome_diff,'')=''", args!(synth.clone(), tid));
            row["outcome_diff"] = json!(synth.clone());
            cur_diff = synth;
            cache_key.7 = cur_diff.len();
        }
    }
    if allow_step_git {
        if let Ok(mut g) = DIFF_CHECKED_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            if g.len() >= MAX_DIFF_CHECKED_CACHE && !g.contains_key(&diff_key) {
                if let Some(k) = g.keys().next().cloned() { g.remove(&k); }
            }
            g.insert(diff_key, diff_stamp);
        }
    }
    let mut outcome_history: Vec<Value> = hive.db
        .all("select id, at, status, why, need, outcome, outcome_html, outcome_diff from task_outcome_revisions where task_id=? order by id asc", args!(tid))
        .into_iter()
        .enumerate()
        .map(|(i, r)| json!({"id": r["id"], "rev": (i + 1) as i64, "at": r["at"], "status": s(&r["status"]), "why": s(&r["why"]), "need": s(&r["need"]), "outcome": s(&r["outcome"]), "outcome_html": s(&r["outcome_html"]), "outcome_diff": s(&r["outcome_diff"]), "is_current": false}))
        .collect();
    let (cur_out, cur_html) = (s(&row["outcome"]), s(&row["outcome_html"]));
    if !cur_out.trim().is_empty() || !cur_html.trim().is_empty() || !cur_diff.trim().is_empty() {
        let rev = (outcome_history.len() + 1) as i64;
        outcome_history.push(json!({"id": 0, "rev": rev, "at": if updated_at > 0 { updated_at } else { created_at }, "status": st, "why": s(&row["why"]), "need": s(&row["need"]), "outcome": cur_out, "outcome_html": cur_html, "outcome_diff": cur_diff, "is_current": true}));
    }
    let outcome_history = crate::db::outcome_diff::deduplicate_outcome_history(outcome_history);
    row["recalled"] = json!(recalled);
    row["influences"] = json!(recalled);
    row["steps"] = json!(steps);
    row["outcome_rev_count"] = json!(outcome_history.len() as i64);
    row["outcome_history"] = json!(outcome_history);
    row["thread_chain"] = json!(if thread_chain.len() > 1 { thread_chain } else { Vec::new() });
    row["follow_ups"] = json!(follow_ups);
    if let Some(fu) = follows_up { row["follows_up"] = fu; }
    if let Ok(mut g) = OUTCOME_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if g.len() >= MAX_OUTCOME_CACHE && !g.contains_key(&tid) {
            if let Some(&evict_id) = g.keys().next() { g.remove(&evict_id); }
        }
        g.insert(tid, (cache_key, row.clone()));
    }
    Some(row)
}
