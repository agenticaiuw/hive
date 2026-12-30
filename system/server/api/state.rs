//! `/api/state`, `/api/autonomy`, subagent discovery across Codex/Claude/Antigravity/child Hive tasks, and live CLI provider quotas.
use super::{all_active_rules, hydrated_nodes, rules_payload, s, task_device_label};
use crate::{args, db::now, hive::Hive, http::{Req, Res}, ops};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}};

mod cache;
mod enrich;
mod mutations;
mod project_counts;
mod state_subagents;
mod subagent_history;
mod subagents;

pub(super) use cache::{etag_matches, handle_autonomy};
pub use cache::owner_timezone_info;
#[cfg(test)]
use cache::lookup_state_cache;
#[cfg(test)]
pub(super) use cache::shift_state_cache_timestamp_for_test;
pub(super) use mutations::{
    handle_complete_task, handle_dismiss_paused_subagents, handle_post_tasks,
    handle_resume_paused_subagents, handle_start_task, handle_task_progress,
};
#[cfg(test)]
pub(super) use subagent_history::subagent_history;
pub(super) use subagent_history::{direct_subagent_history, subagent_history_since, task_subagents};
#[cfg(test)]
pub(super) use subagents::{agy_subagents_in_dirs, subagent_tail_activity};

use cache::{
    cached_always_on_agents, client_wants_gzip, compress_state_gzip, enrich_tasks_timing_cached,
    serve_cached_state, state_res, store_state_cache, sync_owner_timezone_from_req, StateCacheKey,
    DASH_DONE_OUTCOME_CAP, NEED_CAP, OUTCOME_CAP, POPUP_OUTCOME_CAP, STATE_BUILD_LOCK,
    STATE_BUILD_SEQ, TITLE_CAP, WHY_CAP,
};
use enrich::{
    batch_agent_call_stats, batch_agent_runtime, batch_agent_session_titles,
    batch_agent_task_counts, canonical_agent_projects, compact_context_inject,
    compact_state_object, compact_state_rule, enrich_tasks_deps_batch, flatten_node_meta,
    is_system_service_task, resolve_task_session_title, strip_empty_task_fields, sum_agent_tokens,
};
use project_counts::{
    aggregate_project_counts, batch_project_done_counts, batch_project_timestamps,
    enforce_state_subagent_parity, roll_up_live_subagent_timing,
};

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
    crate::hive::manager_autopsy::enrich_tasks_timing(hive, &mut tasks, ts);
    Res::json(&json!({"now": ts, "tasks": tasks, "approvals": ops::list_approvals(hive, "pending")})).header("ETag", &etag)
}

pub(super) fn handle_state(hive: &Hive, req: &Req) -> Res {
    sync_owner_timezone_from_req(hive, req);
    let (dash, refs, full_objs) = (req.q("view") == "dashboard", req.q("include_refs") == "1", req.q("full_objects") == "1");
    let (ver, phone_on) = (hive.state_ver(), hive_protocol::phone::connected());
    let etag = format!("\"s-{ver}-{}-{}-{}-{}\"", usize::from(dash), usize::from(refs), usize::from(full_objs), usize::from(phone_on));
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    let (wants_gzip, cacheable) = (client_wants_gzip(req), hive.state.join("hive.db").is_file());
    let cache_key: StateCacheKey = (hive as *const Hive as usize, hive.state.clone(), dash, refs, full_objs, phone_on);
    if cacheable { if let Some(res) = serve_cached_state(req, &cache_key, ver, None, wants_gzip) { return res; } }
    let (req_at, seq_before) = (now(), STATE_BUILD_SEQ.load(std::sync::atomic::Ordering::Acquire));
    let _build_guard = cacheable.then(|| STATE_BUILD_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner()));
    let (ver, phone_on) = (hive.state_ver(), hive_protocol::phone::connected());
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
    let open_clarifies = ops::batch_open_clarifications(hive);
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
        let is_read_done = s(&task["status"]) == "done" && { let (rev, ref_ts) = (task["reviewed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0).max(task["completed_at"].as_i64().unwrap_or(0)).max(task["outcome_at"].as_i64().unwrap_or(0))); rev > 0 && rev >= ref_ts };
        let cap = if dash && is_read_done { DASH_DONE_OUTCOME_CAP } else { OUTCOME_CAP };
        if out_len <= cap as i64 { task["outcome"] = json!(raw_out); task["outcome_complete"] = json!(!has_rich && rev_count == 0); }
        else { let clean_out = if is_ck { raw_out } else { ops::summary_text(&raw_out).to_owned() }; task["outcome"] = json!(hive_protocol::short(&clean_out, cap)); task["outcome_complete"] = json!(false); }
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
        task["needs_is_error"] = json!(is_err); task["needs_kind"] = json!(eff_nk);
        task["human_required"] = json!(st_str == "needs" && (has_apr || eff_nk == "owner"));
        task["is_system_service"] = json!(is_system_service_task(task, &raw_st)); task["has_custom_view"] = json!(task["has_view"] == 1); task["has_pending_approval"] = json!(has_apr);
        if st_str == "needs" {
            if has_apr { task["clarify"] = Value::Null; task["workspace_decision"] = json!(false); } else {
                task["clarify"] = ops::open_clarify_for(hive, tid);
                if !is_err {
                    task["has_view"] = json!(1);
                    if let Some(row) = hive.db.get("select agent_id,updated,view_html,view_state from tasks where id=?", args!(tid)) {
                        let custom = crate::hive::catchup_view::custom_task_view(hive, &row);
                        task["has_custom_view"] = json!(!custom.trim().is_empty());
                        task["workspace_decision"] = json!(crate::hive::catchup_view::needs_decision(&custom, &s(&row["view_state"]), &task["clarify"]));
                    }
                }
            }
        } else if matches!(st_str.as_str(), "working" | "open" | "queued" | "waiting_on") && !has_apr {
            if let Some(cl) = open_clarifies.get(&tid) {
                if cl["non_blocking"] == true { task["follow_up"] = cl.clone(); } else { task["clarify"] = cl.clone(); }
            }
        } else if st_str == "done" && !has_apr {
            if let Some(fu) = open_clarifies.get(&tid).filter(|c| c["non_blocking"] == true) { task["follow_up"] = fu.clone(); }
        }
        if s(&task["status"]) == "waiting_on" && s(&task["progress"]).to_ascii_lowercase().starts_with("waiting on #") {
            let deps = hive.task_deps(task);
            if let Some(lbl) = hive.dep_wait_label(&hive.unresolved_deps(&deps), &s(&task["project"])) { task["progress"] = json!(lbl); }
        }
        task["context_inject"] = compact_context_inject(task["context_inject"].as_str());
    }
    crate::hive::project_lead::annotate_tasks_with_project_leads(&mut tasks, &projects_list, &lead_map);
    enforce_state_subagent_parity(hive, &mut tasks, &agents_with_checklists);
    let (waiting_counts_map, home_waiting_count) = aggregate_project_counts(&tasks, &mut projects_list, &lead_map, &proj_done_counts, &db_proj_last_outcome, &db_proj_created);
    crate::hive::session_naming::disambiguate_session_titles(&mut tasks);
    let ts = now();
    enrich_tasks_timing_cached(hive, &mut tasks, ts, cacheable);
    roll_up_live_subagent_timing(&mut tasks);
    let subagents = state_subagents::build_state_subagents(hive, &tasks, &projects_list, &archived_projects, ts);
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
        "anti_slop_ui_verification": crate::hive::settings_catalog::anti_slop_ui_verification_enabled(hive),
        "tasks": tasks, "subagents": subagents, "approvals": pending_approvals, "auto_allows": objs("approval_allow", "open", 40, false), "approval_policies": ops::approval_policies(hive), "autonomy_mode": ops::autonomy_mode(hive),
        "rules": rules_payload(hive, all_active_rules(hive), "", "", refs).into_iter().map(|r| compact_state_rule(r, dash, refs)).collect::<Vec<_>>(),
        "rules_review_counts": {"proposed": crate::hive::rule_proposals::count_proposed_rules(hive), "triage": crate::hive::rule_triage::count_triage_clusters(hive)},
        "objects": objs("", "", 60, full_objs), "nudges": objs("nudge", "open", 6, false), "object_kinds": ops::object_kinds_summary(hive), "apps": ops::list_apps(hive),
        "agents": agents, "nodes": nodes, "requests": if dash { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
    })).unwrap_or_default();
    let raw: Arc<[u8]> = Arc::from(body);
    let gz = if wants_gzip { compress_state_gzip(&raw) } else { None };
    if cacheable { store_state_cache(cache_key, ver, now(), etag.clone(), Arc::clone(&raw), gz.clone()); STATE_BUILD_SEQ.fetch_add(1, std::sync::atomic::Ordering::Release); }
    state_res(&etag, &raw, gz.as_deref())
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
#[cfg(test)]
mod tests_parity;
