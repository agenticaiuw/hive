//! Session lookup, task dependency enrichment, session renaming, and live HTML task view state.

use super::projects::upsert_project_full;
use crate::db::ops::{sanitize_quoted_numeric_keys, session_args, validate_task_view, Actor, SESSION_NAME_SQL};
use crate::hive::approvals::{has_pending_approval, is_needs_error_row, open_clarify_for};
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub fn resolve_session_agent(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status in ('working','open','needs') order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1), 0) as task_id from agents a where coalesce(a.role,'')!='subagent' and {SESSION_NAME_SQL} order by case when a.role='external' or a.kind='claude' then 0 else 1 end, (select count(*) from tasks tc where tc.agent_id=a.id and tc.status!='dropped') desc, a.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).and_then(|r| Some((r["id"].as_i64()?, r["task_id"].as_i64().unwrap_or(0))))
}

pub fn resolve_active_session_task(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id where {SESSION_NAME_SQL} and t.status in ('working','open','needs') order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).map(|r| (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0)))
}

pub fn enrich_task_deps(hive: &Hive, row: &mut Value) {
    let deps = hive.task_deps(row);
    if deps.is_empty() {
        row["blocked_by"] = json!([]);
        row["depends_on_ids"] = json!([]);
        row["depends_on_titles"] = json!([]);
        row["dropped_prereq_titles"] = json!([]);
        return;
    }
    let (mut titles, mut dropped_titles) = (Vec::with_capacity(deps.len()), Vec::new());
    for &d in &deps {
        if let Some(r) = hive.db.get("select title, status from tasks where id=?", args!(d)) {
            let t = s(&r["title"]).trim().to_string();
            let lbl = if t.is_empty() { "Prerequisite".to_string() } else { t };
            if s(&r["status"]) == "dropped" { dropped_titles.push(lbl.clone()); }
            titles.push(lbl);
        } else {
            titles.push("Prerequisite".to_string());
        }
    }
    row["blocked_by"] = json!(hive.unresolved_deps(&deps));
    row["depends_on_ids"] = json!(deps);
    row["depends_on_titles"] = json!(titles);
    row["dropped_prereq_titles"] = json!(dropped_titles);
}

pub fn session_tasks(hive: &Hive, session: &str, open_only: bool) -> Vec<Value> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return vec![]; }
    let filter = if open_only { " and t.status in ('open','working','queued','waiting_on','needs','idle')" } else { "" };
    let sql = format!("select t.id, t.request_id, t.project, t.title, t.quote, coalesce(t.assignee,'agent') as assignee, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.outcome, coalesce(t.outcome_html,'') as outcome_html, coalesce(t.outcome_diff,'') as outcome_diff, t.why, t.need, coalesce(t.needs_is_error,0) as needs_is_error, t.updated, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(a.name,'') as agent_name, case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view, coalesce(t.view_rev,0) as view_rev, t.nodes, coalesce(t.mode,'worker') as mode, coalesce(t.estimated_mins,0) as estimated_mins, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at from tasks t join agents a on a.id=t.agent_id where coalesce(t.quote,'')!='Imported session' and {SESSION_NAME_SQL}{filter} order by case when t.status in ('done','dropped') then 1 else 0 end asc, t.id desc");
    let mut rows = hive.db.all(&sql, args!(raw, bare));
    crate::hive::manager_autopsy::enrich_tasks_timing(hive, &mut rows, now());
    for row in &mut rows {
        enrich_task_deps(hive, row);
        let is_err = is_needs_error_row(row);
        let tid = row["id"].as_i64().unwrap_or(0);
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let has_apr = has_pending_approval(hive, aid, tid);
        row["needs_is_error"] = json!(is_err);
        row["has_pending_approval"] = json!(has_apr);
        if s(&row["status"]) == "needs" {
            row["clarify"] = if has_apr { Value::Null } else { open_clarify_for(hive, tid) };
            if !is_err && !has_apr { row["has_view"] = json!(1); }
        }
    }
    rows
}

pub fn active_children_resume_note(hive: &Hive, task_id: i64, agent_id: i64) -> String {
    if task_id <= 0 && agent_id <= 0 { return String::new(); }
    let rows = hive.db.all(
        "select t.id, case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end as status, t.title from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.id!=?1 and (?2<=0 or coalesce(t.agent_id,0)!=?2) and coalesce(t.mode,'worker')!='checklist' and coalesce(t.quote,'')!='Imported session' and case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end in ('working','open','queued','waiting_on','needs') and json_valid(r.context) and ((?1>0 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1) or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select pt.id from tasks pt where pt.agent_id=?2) or (coalesce(json_extract(r.context,'$.handoff_from'),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select coalesce(pa.name,'') from agents pa where pa.id=?2))))) order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 when 'waiting_on' then 3 else 4 end, t.id asc limit 12",
        args!(task_id, agent_id),
    );
    if rows.is_empty() { return String::new(); }
    let items: Vec<String> = rows.iter().map(|r| format!("#{} [{}] {}", r["id"].as_i64().unwrap_or(0), s(&r["status"]), short(&s(&r["title"]), 72))).collect();
    format!("\nActive child subagents: {}. Active child subagents auto-resume on restart — check their status via handoff(action=\"list\") / task_status instead of spawning duplicates.", items.join("; "))
}

pub fn list_sessions(hive: &Hive) -> Vec<Value> { list_sessions_for(hive, 0, 0) }

pub fn list_sessions_for(hive: &Hive, caller_task_id: i64, caller_agent_id: i64) -> Vec<Value> {
    let mut rows = hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.project, coalesce(t.mode,'worker') as mode, case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end as status, substr(coalesce(t.progress,''),1,140) as progress, t.provider, t.updated, a.name as agent_name, a.role as agent_role, case when json_valid(r.context) then cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) else 0 end as parent_task_id, case when coalesce(t.mode,'worker')!='checklist' and t.id!=?1 and (?2<=0 or coalesce(t.agent_id,0)!=?2) and json_valid(r.context) and ((?1>0 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1) or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select pt.id from tasks pt where pt.agent_id=?2) or (coalesce(json_extract(r.context,'$.handoff_from'),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select coalesce(pa.name,'') from agents pa where pa.id=?2))))) then case when (case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end)='idle' then 1 else 2 end else 0 end as own_rank from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status in ('working','open','queued','waiting_on','needs','idle') and coalesce(t.quote,'')!='Imported session' order by own_rank desc, case when coalesce(t.mode,'worker')='checklist' then 1 else 0 end asc, t.updated desc, t.id desc limit 50", args!(caller_task_id, caller_agent_id));
    for r in &mut rows {
        let own = r["own_rank"].as_i64().unwrap_or(0) > 0;
        if let Some(m) = r.as_object_mut() { m.remove("own_rank"); if own { m.insert("is_child".into(), json!(true)); } }
    }
    rows
}

pub const KIT_GUIDE: &str = r#"Hive Design Kit (offline CSP — zero external scripts/CSS, dark theme only using var(--bg)/var(--surface)/var(--fg)):
Workspace Purpose (SPECS.md): Visual direct-manipulation artifact or live app embed (side-by-side images/media, before/after audio/video players, interactive diagrams/graphs/timelines/trimmers, visual option comparisons). NEVER build text status reports, architecture prose cards, or task checklists — those live in the Tasks tab. Skip task_view completely if the task has no visual artifact.
Budget: <= 140 uncollapsed words total, <= 24 words per paragraph/bullet (NEVER repeat top status/action explanations); put specs, logs, paths, and rationales inside collapsed <details>. Every editable <textarea>/<input> MUST auto-save via hive.setState(...) with a crisp `Saves to draft` / `Saved ✓` badge (or mark `readonly` if copy-only).
Tokens: --bg --surface --surface-2 --line --line-strong --fg --muted --faint --honey --good --alert
Layout: .hive-bar, .hive-kpis > .hive-kpi[data-status="ok|warn|fail"], .hive-split (.hive-stage + .hive-inspector), .hive-matrix > .hive-cell, .hive-prog > i, .hive-clip (draggable), .hive-trim (range handles)
Visualizers (zero-dependency inline SVG/HTML):
- hive.viz.graph(el, { nodes: [{id, label, sub, status}], edges: [[from, to, label]], selected, onSelect })
- hive.viz.timeline(el, { items: [{id, label, track, start, end, status, detail}], onSelect })
- hive.viz.chart(el, { type: 'bar'|'line', data: [{label, value, display, status, detail}], onSelect })
Media & Controls: <img>/<video>/<audio> from /api/files/<id>, inline <svg>/<canvas>. Keep view/tab/preview toggles local JS + hive.setState(patch); call hive.action({ kind, label, ...values }) ONLY on clearly labeled buttons that send an instruction to the agent (Hive always confirms first)."#;

/// RFC 7396 merge-patch in memory so owner edits (`owner_view_state`) always win over stale agent defaults.
fn merge_json_patch(base: &mut Value, overlay: &Value) {
    let Some(ov) = overlay.as_object().filter(|m| !m.is_empty()) else { return; };
    if !base.is_object() { *base = json!({}); }
    let bm = base.as_object_mut().unwrap();
    for (k, v) in ov {
        if v.is_null() { bm.remove(k); }
        else if v.is_object() { let e = bm.entry(k.clone()).or_insert_with(|| json!({})); if !e.is_object() { *e = json!({}); } merge_json_patch(e, v); }
        else { bm.insert(k.clone(), v.clone()); }
    }
}

pub fn rename_task_session(hive: &Hive, task_id: i64, new_title: &str, reason: &str) -> Result<Value, String> {
    let title = short(new_title.trim(), 90);
    if task_id <= 0 || title.is_empty() { return Err("Give a non-empty new session title.".into()); }
    let row = hive.db.get("select t.id, t.title, coalesce(t.project,'') as project, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.session_title,'') as session_title from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let (aid, prev_st) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["session_title"]));
    let old = if !prev_st.trim().is_empty() { prev_st } else { s(&row["title"]) };
    if aid > 0 { hive.db.run("update agents set session_title=? where id=?", args!(title.clone(), aid)); }
    let single_standalone = aid == 0 || (
        s(&row["mode"]) != "checklist"
        && s(&row["project"]).trim().is_empty()
        && hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) <= 1
    );
    if single_standalone { hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(title.clone(), task_id)); }
    let why = reason.trim();
    let msg = if why.is_empty() { format!("Renamed session: \"{old}\" → \"{title}\"") } else { format!("Renamed session: \"{old}\" → \"{title}\" ({})", short(why, 180)) };
    hive.log(aid, task_id, 0, "hive", &msg);
    hive.bump();
    Ok(json!({"ok": true, "task_id": task_id, "agent_id": aid, "previous_title": old, "title": title}))
}

pub fn refine_initial_session_title(hive: &Hive, task_id: i64, candidate: &str) -> bool {
    let Some(clean) = crate::hive::session_naming::validate_session_title(candidate, true) else { return false };
    let Some(row) = hive.db.get("select title, coalesce(project,'') as project, status, coalesce(title_refined,0) as title_refined, coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode from tasks where id=?", args!(task_id)) else { return false };
    let (aid, mut changed) = (row["agent_id"].as_i64().unwrap_or(0), false);
    if aid > 0 && hive.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid)).is_some_and(|r| s(&r["st"]).trim().is_empty()) {
        hive.db.run("update agents set session_title=? where id=?", args!(clean.clone(), aid));
        changed = true;
    }
    // Never overwrite a discrete task's `tasks.title` with a session/project noun phrase for named projects,
    // completed tasks, or multi-task sessions — session names live in `agents.session_title`.
    let single_standalone = aid == 0 || (
        s(&row["project"]).trim().is_empty()
        && s(&row["status"]) != "done"
        && hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) <= 1
    );
    if single_standalone && s(&row["mode"]) != "checklist" && row["title_refined"].as_i64().unwrap_or(0) == 0 {
        if s(&row["title"]).eq_ignore_ascii_case(&clean) { hive.db.run("update tasks set title_refined=1 where id=?", args!(task_id)); }
        else { hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(clean, task_id)); changed = true; }
    }
    if changed { hive.bump(); }
    changed
}

pub fn attach_task_workspace(
    hive: &Hive, task_id: i64, path: &str, title: &str, slug: &str, node: &str, summary: &str,
) -> Result<Value, String> {
    crate::hive::project_rename::attach_task_workspace(hive, task_id, path, title, slug, node, summary)
}

pub fn sync_external_folder(hive: &Hive, task_id: i64, req_id: i64) {
    let Some(row) = hive.db.get("select agent_id, project, mode from tasks where id=?", args!(task_id)) else { return };
    let (aid, proj) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["project"]).trim().to_string());
    if s(&row["mode"]) != "external" || proj.is_empty() { return; }
    let folder = hive.db.get("select context from requests where id=?", args!(req_id)).and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).map(|c| s(&c["folder"]).trim().trim_end_matches('/').to_string()).unwrap_or_default();
    if folder.is_empty() || hive_protocol::is_ephemeral_workspace_dir(&folder) || proj.eq_ignore_ascii_case("scratch") { return; }
    let cur_p = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    if cur_p.is_empty() || (folder.starts_with("/Users/") && cur_p.starts_with("/opt/")) { let _ = upsert_project_full(hive, Actor::orchestrator(), &proj, "", "", None, (Some(&folder), None)); }
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? and project!=?", args!(proj, aid, proj)); }
}

pub fn set_task_view(hive: &Hive, task_id: i64, html: &str, state: &Value) -> Result<String, String> { set_task_view_checked(hive, task_id, html, state, false) }

pub fn set_task_view_checked(hive: &Hive, task_id: i64, html: &str, state: &Value, enforce: bool) -> Result<String, String> {
    let Some(existing) = hive.db.get("select id, view_state, coalesce(owner_view_state,'{}') as owner_view_state from tasks where id=?", args!(task_id)) else {
        return Err(format!("no task #{task_id}"));
    };
    if html.len() > 512 * 1024 { return Err("Task dashboard HTML must be under 512 KB.".into()); }
    if enforce { validate_task_view(html)?; }
    if state.as_object().is_some_and(|m| !m.is_empty()) {
        let mut merged = sanitize_quoted_numeric_keys(state);
        let owner_st = serde_json::from_str::<Value>(&s(&existing["owner_view_state"])).unwrap_or(json!({}));
        let owner_clean = sanitize_quoted_numeric_keys(&owner_st);
        merge_json_patch(&mut merged, &owner_clean);
        hive.db.run("update tasks set view_state=? where id=?", args!(merged.to_string(), task_id));
    }
    let ts = now();
    hive.db.run("update tasks set view_html=?, view_rev=coalesce(view_rev,0)+1, updated=case when status in ('done','needs','dropped') and (trim(?)= '' or coalesce(view_html,'')=?) then updated else ? end where id=?", args!(html, html, html, ts, task_id));
    if let Some(row) = hive.db.get("select agent_id, view_state, coalesce(owner_view_state,'{}') as owner_view_state, coalesce(view_rev,1) as view_rev from tasks where id=?", args!(task_id)) {
        let aid = row["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 { hive.db.run("update tasks set view_html=?, view_state=?, owner_view_state=?, view_rev=? where agent_id=? and id!=? and status in ('open','working','queued','waiting_on','needs','idle')", args!(html, s(&row["view_state"]), s(&row["owner_view_state"]), row["view_rev"].as_i64().unwrap_or(1), aid, task_id)); }
    }
    hive.bump();
    Ok(if html.trim().is_empty() { format!("Cleared HTML Workspace for task #{task_id}.") } else { format!("Updated live HTML dashboard for task #{task_id} (/api/tasks/{task_id}/view).") })
}

/// What the person has set in a task view's controls, after laying `patch` (if any) over it.
pub fn task_state(hive: &Hive, task_id: i64, patch: &Value) -> Result<Value, String> {
    let row = if patch.is_null() {
        hive.db.get("select view_state from tasks where id=?", args!(task_id))
    } else {
        let clean = sanitize_quoted_numeric_keys(patch);
        let ps = clean.to_string();
        hive.db.get(
            "update tasks set view_state=json_patch(view_state, ?1), owner_view_state=json_patch(coalesce(nullif(owner_view_state,''),'{}'), ?1) where id=?2 and length(json_patch(view_state, ?1)) <= 262144 returning view_state",
            args!(ps, task_id),
        )
    };
    let row = row.ok_or(format!("no task #{task_id}, or its view state would pass 256 KB"))?;
    Ok(serde_json::from_str(&s(&row["view_state"])).unwrap_or(json!({})))
}
