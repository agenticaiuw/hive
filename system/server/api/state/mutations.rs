use super::subagents::is_generic_sub_summary;
use crate::api::{ok_or, s};
use crate::{args, db::now, hive::Hive, http::Res, ops};
use serde_json::{json, Value};
use std::sync::Arc;

fn paused_child_subagents(hive: &Hive, parent_tid: i64, b: &Value) -> Result<Vec<(i64, i64)>, Res> {
    let Some(parent) = hive.db.get("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as project from tasks where id=?", args!(parent_tid)) else {
        return Err(Res::err(404, "No such task."));
    };
    let parent_aid = parent["agent_id"].as_i64().unwrap_or(0);
    let filter_ids: Option<std::collections::HashSet<i64>> = b["ids"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(Value::as_i64).collect());
    let (mut seen, mut out) = (std::collections::HashSet::new(), Vec::new());
    for ch in hive.non_done_child_subagents(parent_tid, parent_aid, true) {
        let (cid, caid) = (ch["id"].as_i64().unwrap_or(0), ch["agent_id"].as_i64().unwrap_or(0));
        if cid <= 0 || !seen.insert(cid) || filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
        if s(&ch["status"]) == "needs" { out.push((cid, caid)); }
    }
    let canon_proj = crate::hive::project_lead::canonical_project_slug(hive, &s(&parent["project"]));
    if crate::hive::project_lead::is_named_project(&canon_proj) {
        let (lead_aid, lead_tid) = crate::hive::project_lead::resolve_project_lead(hive, &canon_proj).unwrap_or((parent_aid, parent_tid));
        let (c_slug, c_title, c_path) = crate::hive::project_lead::project_aliases(hive, &canon_proj);
        for r in hive.db.all("select id, coalesce(agent_id,0) as agent_id from tasks where status='needs' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='checklist' and (lower(trim(project))=lower(?1) or (?2!='' and lower(trim(project))=lower(?2)) or (?3!='' and lower(rtrim(trim(project),'/'))=lower(?3))) order by id asc", args!(c_slug, c_title, c_path)) {
            let (cid, caid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
            if cid <= 0 || cid == parent_tid || cid == lead_tid || (parent_aid > 0 && caid == parent_aid) || (lead_aid > 0 && caid == lead_aid) || !seen.insert(cid) { continue; }
            if filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
            out.push((cid, caid));
        }
    }
    Ok(out)
}

pub(in crate::api) fn handle_resume_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let (mut pools, ts) = (hive.session_subagent_pool_counts(parent_tid), now());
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
            hive.db.run("update tasks set status='queued', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='Queued to resume when a subagent slot opens…', updated=? where id=? and status='needs'", args!(ts, sub_tid));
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

pub(in crate::api) fn handle_dismiss_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let mut dismissed = Vec::new();
    for (sub_tid, _) in candidates { hive.drop_task(sub_tid); dismissed.push(sub_tid); }
    let count = dismissed.len();
    Res::json(&json!({"ok": true, "dismissed": dismissed, "count": count}))
}

pub(in crate::api) fn handle_post_tasks(hive: &Arc<Hive>, b: &Value) -> Res {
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

pub(in crate::api) fn handle_task_progress(hive: &Hive, tid: i64, b: &Value) -> Res {
    if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    let Some(row) = hive.db.get("select agent_id, status, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, coalesce(started_at,0) as started_at, coalesce(active_ms,0) as active_ms from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (aid, cur_st, is_settled, has_out, cur_prog, prev_started, prev_active_ms, ts) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), matches!(s(&row["status"]).as_str(), "done" | "needs" | "dropped"), !s(&row["outcome"]).trim().is_empty(), s(&row["progress"]), row["started_at"].as_i64().unwrap_or(0), row["active_ms"].as_i64().unwrap_or(0), now());
    let (who, txt, prog, mut new_prog, mut reopen_sub) = (if s(&b["who"]).is_empty() { "agent".into() } else { s(&b["who"]) }, s(&b["text"]), s(&b["progress"]), None::<String>, false);
    if who == "subagent" {
        let sv = serde_json::from_str::<Value>(&txt).unwrap_or_else(|_| json!({})); let (sid, sst, mut snm, ssum, mut updated) = (s(&sv["id"]), s(&sv["status"]), s(&sv["name"]), s(&sv["summary"]), false);
        reopen_sub = !matches!(sst.as_str(), "done" | "error") && matches!(cur_st.as_str(), "open" | "idle");
        if sv["heartbeat"] == true && !sid.is_empty() { if let Some(prev) = hive.db.all("select id, at, text from log where task_id=? and who='subagent' order by id desc limit 24", args!(tid)).into_iter().find(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().is_some_and(|v| s(&v["id"]) == sid || (!s(&v["call_id"]).is_empty() && s(&v["call_id"]) == sid))) { let mut m = serde_json::from_str::<Value>(&s(&prev["text"])).unwrap_or_else(|_| json!({})); if m["started_at"].as_i64().unwrap_or(0) <= 0 { let pa = prev["at"].as_i64().unwrap_or(0); if pa > 0 { m["started_at"] = json!(pa); } } if snm.is_empty() { snm = s(&m["name"]); } else { m["name"] = json!(snm.clone()); }; if !ssum.is_empty() { m["summary"] = json!(ssum.clone()); }; if m["target_task_ids"].as_array().is_none_or(Vec::is_empty) && sv["target_task_ids"].as_array().is_some_and(|a| !a.is_empty()) { m["target_task_ids"] = sv["target_task_ids"].clone(); } m["status"] = json!(if sst.is_empty() { "working" } else { sst.as_str() }); hive.db.run("update log set at=?, text=? where id=?", args!(ts, m.to_string(), prev["id"].as_i64().unwrap_or(0))); updated = true; } }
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
    if !is_settled && (b["log_only"] != true || reopen_sub || new_prog.is_some()) {
        let refresh_start = prev_started <= 0 || (reopen_sub && crate::hive::catchup_view::should_refresh_started_at(hive, tid, &cur_st, prev_started, prev_active_ms, ts));
        if let Some(p) = new_prog { hive.db.run("update tasks set status=case when ?1=1 then 'working' else status end, progress=?2, started_at=case when ?3=1 then ?4 else started_at end, active_ms=case when ?1=1 and ?3=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 and ?3=1 then 0 else human_wait_ms end, phase_changed_at=case when ?1=1 then ?4 else phase_changed_at end, updated=?4 where id=?5", args!(i64::from(reopen_sub), p, i64::from(refresh_start), ts, tid)); }
        else { hive.db.run("update tasks set status=case when ?1=1 then 'working' else status end, started_at=case when ?2=1 then ?3 else started_at end, active_ms=case when ?1=1 and ?2=1 then 0 else active_ms end, human_wait_ms=case when ?1=1 and ?2=1 then 0 else human_wait_ms end, phase_changed_at=case when ?1=1 then ?3 else phase_changed_at end, updated=?3 where id=?4", args!(i64::from(reopen_sub), i64::from(refresh_start), ts, tid)); }
    }
    let live_saved = match crate::hive::outcome_live::apply_live_working_outcome(hive, tid, aid, &cur_st, prev_started, b, ts) { Ok(v) => v, Err(e) => return Res::err(400, &e) };
    if b["resume"] == true { hive.db.run("update tasks set status='working', why=null, need=null, progress=case when lower(coalesce(progress,'')) like '[blocked]%' then '' else progress end, updated=? where id=? and status='needs'", args!(now(), tid)); }
    if b["resume"] == true || who == "owner" { ops::resolve_open_clarifications(hive, tid, aid, if who == "owner" { "owner_progress" } else { "resumed" }); }
    if aid > 0 { hive.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); }
    hive.bump(); Res::json(&json!({"ok":true,"outcome_updated":live_saved}))
}

pub(in crate::api) fn handle_start_task(hive: &Hive, tid: i64, b: &Value) -> Res {
    if hive.db.get("select coalesce(assignee,'agent') as a from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["a"]) != "owner") {
        if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    }
    match crate::hive::catchup_view::start_tasks_batch(hive, &json!({"task": tid, "estimated_mins": b["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080)})) {
        Ok(mut v) => {
            hive.attach_bug_classes_to_start_tasks(0, tid, &mut v);
            let item = &v["started"][0];
            hive.log(0, tid, 0, "tool-item", &json!({"tool": "start_tasks", "status": "completed", "arguments": {"task": tid, "estimated_mins": item["estimated_mins"]}}).to_string());
            let mut resp = json!({"ok": true, "task": tid, "started_at": item["started_at"], "estimated_mins": item["estimated_mins"], "elapsed_mins": item["elapsed_mins"]});
            for k in ["bug_classes", "project_lineage", "generalization_protocol", "file_rationale"] { if !v[k].is_null() { resp[k] = v[k].clone(); } }
            Res::json(&resp)
        }
        Err(e) => Res::err(if e.starts_with("No such task") { 404 } else { 400 }, &e),
    }
}

pub(in crate::api) fn handle_complete_task(hive: &Arc<Hive>, tid: i64, b: &Value) -> Res {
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
