//! Paginated completed-task history (`/api/projects/:slug/done`), owner-task outcome enrichment
//! (`blocked_tasks` + `latest_context`), and Activity & logs step coalescing (#4810, #4813, #4820).
use super::s;
use crate::{args, db::now, hive::{project_lead, Hive}, http::{Req, Res}, ops};
use hive_protocol::short;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn sql_quote(val: &str) -> String { format!("'{}'", val.replace('\'', "''")) }

/// `GET /api/projects/:slug/done?before_updated=<ms>&before_id=<id>&limit=30`
pub(super) fn handle_project_done(hive: &Hive, raw_slug: &str, req: &Req) -> Res {
    let raw_slug = raw_slug.trim();
    if raw_slug.is_empty() { return Res::err(400, "Project slug is required."); }
    let before_updated = req.q("before_updated").parse::<i64>().ok().filter(|&v| v > 0);
    let before_id = req.q("before_id").parse::<i64>().ok().filter(|&v| v > 0);
    let limit = req.q("limit").parse::<usize>().unwrap_or(30).clamp(1, 100);
    let mut projects = ops::list_projects(hive);
    let _ = project_lead::annotate_projects_with_leads(hive, &mut projects);
    let (alias_slug, pt, pp) = project_lead::project_aliases(hive, raw_slug);
    let list_slug = project_lead::canonical_project_slug_from_list(raw_slug, &projects);
    let canon = if !list_slug.is_empty() && list_slug != raw_slug { list_slug } else if !alias_slug.is_empty() { alias_slug } else { raw_slug.to_string() };
    let mut keys: HashSet<String> = [raw_slug, &canon, &pt].into_iter().map(|x| x.trim().to_ascii_lowercase()).filter(|x| !x.is_empty()).collect();
    let mut paths: Vec<String> = [&pp].into_iter().map(|x| x.trim().trim_end_matches('/').to_ascii_lowercase()).filter(|x| !x.is_empty()).collect();
    for p in &projects {
        if s(&p["slug"]).eq_ignore_ascii_case(&canon) {
            if !s(&p["title"]).trim().is_empty() { keys.insert(s(&p["title"]).trim().to_ascii_lowercase()); }
            for k in ["path", "vm_path"] { let v = s(&p[k]).trim().trim_end_matches('/').to_ascii_lowercase(); if !v.is_empty() && !paths.contains(&v) { paths.push(v); } }
        }
    }
    let matches_p = |raw: &str| {
        let t = raw.trim().trim_end_matches('/').to_ascii_lowercase();
        !t.is_empty() && (keys.contains(&t) || paths.iter().any(|p| t == *p || t.starts_with(&format!("{p}/"))) || t.rsplit('/').next().is_some_and(|b| keys.contains(b)) || project_lead::canonical_project_slug_from_list(raw, &projects).eq_ignore_ascii_case(&canon))
    };
    let laid = project_lead::resolve_project_lead(hive, &canon).map(|(a, _)| a).unwrap_or(0);
    let projs: Vec<String> = hive.db.all("select distinct project from tasks where status='done' and trim(coalesce(project,''))!=''", &[]).into_iter().map(|r| s(&r["project"])).filter(|p| matches_p(p)).collect();
    let mut conds = Vec::new();
    if !projs.is_empty() { conds.push(format!("t.project in ({})", projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(","))); }
    if laid > 0 { conds.push(format!("(t.agent_id={laid} and trim(coalesce(t.project,''))='')")); }
    if conds.is_empty() { return Res::json(&json!({"project": canon, "tasks": [], "has_more": false, "next_before_updated": 0, "next_before_id": 0, "total_done": 0})); }
    let base_where = format!("t.status='done' and coalesce(t.quote,'')!='Imported session' and coalesce(a.role,'')!='subagent' and coalesce(t.mode,'worker')!='subagent' and coalesce(t.title,'') not like 'Index My Life (Incremental%' and coalesce(a.name,'') not like 'Index My Life (Incremental%' and coalesce(a.session_title,'') not like 'Index My Life (Incremental%' and (t.request_id=0 or ((instr(coalesce(r.context,''), 'parent_task_id')=0 or coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0) and (instr(coalesce(r.context,''), 'monitor_task')=0 or coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0) and (instr(coalesce(r.context,''), 'handoff_from')=0 or trim(coalesce(json_extract(r.context,'$.handoff_from'),''))=''))) and ({})", conds.join(" or "));
    let total_done = hive.db.get(&format!("select count(*) as n from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where {base_where}"), &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let cursor = match (before_updated, before_id) {
        (Some(bu), Some(bi)) => format!(" and (coalesce(t.updated,0)<{bu} or (coalesce(t.updated,0)={bu} and t.id<{bi}))"),
        (Some(bu), None) => format!(" and coalesce(t.updated,0)<{bu}"),
        (None, Some(bi)) => format!(" and t.id<{bi}"),
        (None, None) => String::new(),
    };
    let cols = concat!(
        "t.id,coalesce(t.request_id,0) as request_id,coalesce(t.project,'') as project,substr(coalesce(t.title,''),1,256) as title,substr(coalesce(t.quote,''),1,240) as quote,t.status,coalesce(t.assignee,'agent') as assignee,coalesce(t.agent_id,0) as agent_id,coalesce(a.role,'') as agent_role,coalesce(a.kind,'') as agent_kind,coalesce(a.name,'') as agent_name,coalesce(a.session_title,'') as agent_session_title,substr(coalesce(t.outcome,''),1,4096) as outcome,length(coalesce(t.outcome,'')) as outcome_len,case when length(trim(coalesce(t.outcome_html,'')))>0 then 1 else 0 end as has_outcome_html,case when length(trim(coalesce(t.outcome_diff,'')))>0 then 1 else 0 end as has_outcome_diff,(select count(*) from task_outcome_revisions orv where orv.task_id=t.id) as outcome_rev_count,case when length(trim(coalesce(t.controls_json,'')))>0 then 1 else 0 end as has_controls,coalesce(t.at,0) as at,coalesce(t.updated,0) as updated,coalesce(t.outcome_at,0) as outcome_at,coalesce(t.reviewed_at,0) as reviewed_at,coalesce(t.follows_up_id,0) as follows_up_id,",
        "coalesce(t.thread_root_id,0) as thread_root_id,", // @rule-exempt:immune-67
        "coalesce(t.estimated_mins,0) as estimated_mins,coalesce(t.started_at,0) as started_at,coalesce(t.completed_at,0) as completed_at,coalesce(t.active_ms,0) as active_ms,coalesce(t.human_wait_ms,0) as human_wait_ms,coalesce(t.phase_changed_at,0) as phase_changed_at,coalesce(t.mode,'worker') as mode"
    );
    let mut rows = hive.db.all(&format!("select {cols} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where {base_where}{cursor} order by coalesce(t.updated,0) desc, t.id desc limit {}", limit + 1), &[]);
    let has_more = rows.len() > limit;
    if has_more { rows.truncate(limit); }
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut rows, now());
    for task in &mut rows {
        if let Some(title) = task["title"].as_str().filter(|t| t.chars().count() > 240) { task["title"] = json!(short(title, 240)); }
        let (is_ck, out_len, raw_out, rev_count) = (s(&task["mode"]) == "checklist", task["outcome_len"].as_i64().unwrap_or(0), s(&task["outcome"]), task["outcome_rev_count"].as_i64().unwrap_or(0));
        let has_rich = task["has_outcome_html"].as_i64().unwrap_or(0) != 0 || task["has_outcome_diff"].as_i64().unwrap_or(0) != 0 || task["has_controls"].as_i64().unwrap_or(0) != 0;
        if out_len <= 4096 { task["outcome"] = json!(raw_out); task["outcome_complete"] = json!(!has_rich && rev_count == 0); }
        else { task["outcome"] = json!(short(if is_ck { &raw_out } else { ops::summary_text(&raw_out) }, 4096)); task["outcome_complete"] = json!(false); }
        if let Some(m) = task.as_object_mut() { m.remove("has_controls"); m.remove("outcome_rev_count"); m.remove("phase_changed_at"); }
    }
    let (next_before_updated, next_before_id) = rows.last().map(|r| (r["updated"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0))).unwrap_or((0, 0));
    Res::json(&json!({"project": canon, "tasks": rows, "has_more": has_more, "next_before_updated": next_before_updated, "next_before_id": next_before_id, "total_done": total_done}))
}

fn clean_substantive_context(raw: &str, title: &str, quote: &str) -> Option<String> {
    let (visible, _) = crate::hive::split_trailing_end_turn(raw);
    let t = visible.trim().strip_prefix("[blocked]").or_else(|| visible.trim().strip_prefix("[BLOCKED]")).unwrap_or(visible.trim()).trim();
    if t.chars().count() < 12 || t.starts_with('{') { return None; }
    let low = t.to_ascii_lowercase();
    if low == title.trim().to_ascii_lowercase() || low == quote.trim().to_ascii_lowercase() { return None; }
    const SKIP: &[&str] = &["[ready]", "[unblocked]", "[done]", "prerequisite #", "new task #", "starting…", "paused by owner", "closed from board", "completed by owner", "<system-reminder>", "<cross-session-message", "you are a hive", "hive task tracker:", "ambient manager", "from hive-dependency", "from hive "];
    (!SKIP.iter().any(|p| low.starts_with(p))).then(|| short(t, 1200))
}

fn find_owner_blocked_tasks(hive: &Hive, tid: i64) -> Vec<Value> {
    hive.db.all("select id, title, status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id!=?1 and status not in ('done','dropped') and (depends_on=?1 or instr(coalesce(depends_on_json,''), ?2)>0) order by id asc", args!(tid, tid.to_string()))
        .into_iter().filter(|r| hive.task_deps(r).contains(&tid))
        .map(|r| json!({"id": r["id"].as_i64().unwrap_or(0), "title": s(&r["title"]).trim(), "status": s(&r["status"])})).collect()
}

fn find_owner_latest_context(hive: &Hive, tid: i64, row: &Value) -> String {
    let (title, quote) = (s(&row["title"]), s(&row["quote"]));
    for lr in hive.db.all("select text from log where task_id=? and who in ('agent','handoff','owner','done','needs you','progress') order by id desc limit 20", args!(tid)) {
        if let Some(ctx) = clean_substantive_context(&s(&lr["text"]), &title, &quote) { return ctx; }
    }
    for did in hive.task_deps(row).into_iter().rev().filter(|&d| d > 0 && d != tid) {
        if let Some(dr) = hive.db.get("select coalesce(outcome,'') as outcome from tasks where id=? and status='done'", args!(did)) {
            if let Some(ctx) = clean_substantive_context(&s(&dr["outcome"]), &title, &quote) { return ctx; }
        }
    }
    let (aid, rid, created_at) = (row["agent_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0), row["at"].as_i64().unwrap_or(0));
    let mut scope_rows = if aid > 0 { hive.db.all("select at, text from log where agent_id=? and who in ('agent','handoff','owner','needs you','done') order by id desc limit 25", args!(aid)) } else { Vec::new() };
    if scope_rows.is_empty() && rid > 0 { scope_rows = hive.db.all("select at, text from log where request_id=? and who in ('agent','handoff','owner','needs you','done') order by id desc limit 25", args!(rid)); }
    if scope_rows.is_empty() {
        let proj = hive.db.get("select coalesce(project,'') as project from tasks where id=?", args!(tid)).map(|r| s(&r["project"])).unwrap_or_default();
        if let Some((lead_aid, lead_tid)) = (!proj.trim().is_empty()).then(|| project_lead::resolve_project_lead(hive, &proj)).flatten() {
            scope_rows = hive.db.all("select at, text from log where (agent_id=?1 or task_id=?2) and who in ('agent','handoff','owner','needs you','done') order by id desc limit 25", args!(lead_aid, lead_tid));
        }
    }
    if created_at > 0 {
        for lr in &scope_rows {
            let lat = lr["at"].as_i64().unwrap_or(0);
            if lat > 0 && lat <= created_at.saturating_add(120_000) { if let Some(ctx) = clean_substantive_context(&s(&lr["text"]), &title, &quote) { return ctx; } }
        }
    }
    scope_rows.iter().find_map(|lr| clean_substantive_context(&s(&lr["text"]), &title, &quote)).unwrap_or_default()
}

fn canonical_json_sig(v: &Value) -> String {
    match v {
        Value::Object(map) => { let mut ks: Vec<&String> = map.keys().filter(|k| !k.starts_with('_')).collect(); ks.sort(); format!("{{{}}}", ks.into_iter().map(|k| format!("{k}={}", canonical_json_sig(&map[k]))).collect::<Vec<_>>().join(",")) }
        Value::Array(arr) => format!("[{}]", arr.iter().map(canonical_json_sig).collect::<Vec<_>>().join(",")),
        Value::String(st) => st.split_whitespace().collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

struct StepMeta { sub_scope: String, call_id: Option<String>, sig: String, is_running: bool, richness: usize }

fn inspect_step_meta(step: &Value) -> StepMeta {
    let who = s(&step["who"]).trim().to_ascii_lowercase();
    let who_norm = if who == "tool-item" { "tool" } else { who.as_str() };
    let sub_tid = step["subagent_task_id"].as_i64().unwrap_or(0);
    let sub_scope = if sub_tid > 0 { format!("t:{sub_tid}") } else { s(&step["subagent_name"]).trim().to_ascii_lowercase() };
    let text = s(&step["text"]); let trimmed = text.trim();
    let mut richness = trimmed.len() + s(&step["diff"]).len() + s(&step["file_path"]).len() * 4 + (step["added"].as_u64().unwrap_or(0) + step["removed"].as_u64().unwrap_or(0)) as usize * 8;
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let call_id = ["id", "call_id", "tool_call_id"].iter().map(|k| s(&v[*k]).trim().to_string()).find(|x| !x.is_empty());
            let is_running = matches!(s(&v["status"]).trim().to_ascii_lowercase().as_str(), "inprogress" | "in_progress" | "running" | "pending" | "started" | "working");
            richness += ["output", "result", "summary", "text"].iter().map(|k| s(&v[*k]).trim().len()).sum::<usize>() * 2 + if is_running { 0 } else { 10_000 };
            let tool = ["tool", "name", "type"].iter().map(|k| s(&v[*k]).trim().to_ascii_lowercase()).find(|x| !x.is_empty()).unwrap_or_else(|| who_norm.to_string());
            let target = v.get("arguments").or_else(|| v.get("args")).or_else(|| v.get("parameters")).filter(|x| !x.is_null()).map(canonical_json_sig)
                .unwrap_or_else(|| ["command", "path", "file_path", "label"].iter().map(|k| s(&v[*k]).trim().to_string()).find(|x| !x.is_empty()).unwrap_or_default());
            return StepMeta { sub_scope, call_id, sig: format!("{who_norm}|{tool}|{target}"), is_running, richness };
        }
    }
    StepMeta { sub_scope, call_id: None, sig: format!("{who_norm}|{}", trimmed.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()), is_running: false, richness }
}

fn merge_step_rows(existing: &Value, incoming: &Value, em: &StepMeta, im: &StepMeta) -> (Value, bool) {
    let pick_new = (em.is_running && !im.is_running) || (em.is_running == im.is_running && im.richness >= em.richness);
    let (mut win, lose) = if pick_new { (incoming.clone(), existing) } else { (existing.clone(), incoming) };
    for k in ["subagent_name", "source", "file_path", "diff"] { if s(&win[k]).trim().is_empty() && !s(&lose[k]).trim().is_empty() { win[k] = lose[k].clone(); } }
    for k in ["subagent_task_id", "added", "removed"] { if win[k].as_i64().unwrap_or(0) == 0 && lose[k].as_i64().unwrap_or(0) > 0 { win[k] = lose[k].clone(); } }
    let max_at = win["at"].as_i64().unwrap_or(0).max(lose["at"].as_i64().unwrap_or(0));
    if max_at > 0 { win["at"] = json!(max_at); }
    (win, pick_new)
}

pub(super) fn coalesce_outcome_steps(steps: Vec<Value>) -> Vec<Value> {
    let (mut out, mut metas, mut by_id): (Vec<Value>, Vec<StepMeta>, HashMap<(String, String), usize>) = (Vec::with_capacity(steps.len()), Vec::with_capacity(steps.len()), HashMap::new());
    for step in steps {
        let who = s(&step["who"]).trim().to_ascii_lowercase();
        let meta = inspect_step_meta(&step);
        if who == "subagent" { out.push(step); metas.push(meta); continue; }
        if let Some(ref cid) = meta.call_id {
            if let Some(&idx) = by_id.get(&(meta.sub_scope.clone(), cid.clone())) {
                let (merged, picked_new) = merge_step_rows(&out[idx], &step, &metas[idx], &meta);
                out[idx] = merged; if picked_new { metas[idx] = meta; }
                continue;
            }
        }
        let dup_idx = (out.len().saturating_sub(4)..out.len()).rev().find(|&i| s(&out[i]["who"]).trim().to_ascii_lowercase() != "subagent" && metas[i].sub_scope == meta.sub_scope && metas[i].sig == meta.sig && (metas[i].is_running || i + 1 == out.len()));
        if let Some(idx) = dup_idx {
            let (merged, picked_new) = merge_step_rows(&out[idx], &step, &metas[idx], &meta);
            out[idx] = merged; if let Some(ref cid) = meta.call_id { by_id.insert((meta.sub_scope.clone(), cid.clone()), idx); }
            if picked_new { metas[idx] = meta; }
            continue;
        }
        let idx = out.len();
        if let Some(ref cid) = meta.call_id { by_id.insert((meta.sub_scope.clone(), cid.clone()), idx); }
        out.push(step); metas.push(meta);
    }
    out
}

pub(super) fn enrich_outcome_payload(hive: &Hive, tid: i64, row: &mut Value) {
    if let Some(steps_arr) = row.get("steps").and_then(Value::as_array).cloned() { row["steps"] = json!(coalesce_outcome_steps(steps_arr)); }
    if s(&row["assignee"]).eq_ignore_ascii_case("owner") {
        row["blocked_tasks"] = json!(find_owner_blocked_tasks(hive, tid));
        if s(&row["need"]).trim().is_empty() && s(&row["why"]).trim().is_empty() && s(&row["outcome"]).trim().is_empty() {
            let ctx = find_owner_latest_context(hive, tid, row);
            if !ctx.is_empty() { row["latest_context"] = json!(ctx); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{handle, new_token, tests::{req, test_hive}};
    use std::sync::Arc;

    fn get_json(hive: &Arc<Hive>, auth: &str, path: &str, q: &[(&str, &str)]) -> Value {
        let res = handle(hive, req("GET", path, q, &[("authorization", auth)], &[], "127.0.0.1"));
        assert_eq!(res.status, 200, "GET {path} failed: {}", String::from_utf8_lossy(&res.body));
        serde_json::from_slice(&res.body).unwrap()
    }

    #[test]
    fn project_done_endpoint_paginates_filters_and_resolves_aliases() {
        let (hive, dir) = test_hive("done-page", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        hive.db.run("insert into projects(slug,title,path,updated) values('sinosphere-sans','Sinosphere Sans','/Users/you/sinosphere-sans',1)", &[]);
        hive.db.run("insert into agents(id,name,role,kind,at,updated) values(1,'lead','worker','codex',1,1),(2,'sub','subagent','codex',1,1)", &[]);
        hive.db.run("insert into requests(id,text,context,at) values(10,'sub req','{\"parent_task_id\":99}',1)", &[]);
        let ins = |id: i64, req_id: i64, proj: &str, title: &str, quote: &str, st: &str, aid: i64, mode: &str, upd: i64| {
            hive.db.run("insert into tasks(id,request_id,project,title,quote,status,assignee,agent_id,mode,outcome,at,updated) values(?,?,?,?,?,?,'agent',?,?,?,1,?)", args!(id, req_id, proj, title, quote, st, aid, mode, format!("Outcome {id}"), upd));
        };
        ins(101, 0, "sinosphere-sans", "Done oldest", "q1", "done", 1, "checklist", 1000);
        ins(102, 0, "/Users/you/sinosphere-sans", "Done tie A", "q2", "done", 1, "checklist", 2000);
        ins(103, 0, "Sinosphere Sans", "Done tie B", "q3", "done", 1, "checklist", 2000);
        ins(104, 0, "sinosphere-sans", "Done fourth", "q4", "done", 1, "checklist", 3000);
        ins(105, 0, "sinosphere-sans", "Done newest", "q5", "done", 1, "checklist", 4000);
        ins(201, 0, "sinosphere-sans", "Imported", "Imported session", "done", 1, "external", 5000);
        ins(202, 0, "sinosphere-sans", "Subagent mode", "q", "done", 1, "subagent", 5000);
        ins(203, 0, "sinosphere-sans", "Subagent role", "q", "done", 2, "checklist", 5000);
        ins(204, 10, "sinosphere-sans", "Child req", "q", "done", 1, "checklist", 5000);
        ins(205, 0, "sinosphere-sans", "Index My Life (Incremental)", "q", "done", 1, "checklist", 5000);
        ins(206, 0, "sinosphere-sans", "Still open", "q", "open", 1, "checklist", 5000);
        ins(207, 0, "other-proj", "Other project", "q", "done", 1, "checklist", 5000);

        let p1 = get_json(&hive, &auth, "/api/projects/sinosphere-sans/done", &[("limit", "2")]);
        assert_eq!((p1["project"].as_str(), p1["total_done"].as_i64(), p1["has_more"].as_bool()), (Some("sinosphere-sans"), Some(5), Some(true)));
        let ids1: Vec<i64> = p1["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_i64().unwrap()).collect();
        assert_eq!(ids1, vec![105, 104]);
        assert_eq!(p1["tasks"][0]["outcome_complete"], true);

        let (bu1, bi1) = (p1["next_before_updated"].to_string(), p1["next_before_id"].to_string());
        let p2 = get_json(&hive, &auth, "/api/projects/sinosphere-sans/done", &[("before_updated", &bu1), ("before_id", &bi1), ("limit", "2")]);
        assert_eq!(p2["has_more"], true);
        let ids2: Vec<i64> = p2["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_i64().unwrap()).collect();
        assert_eq!(ids2, vec![103, 102]);

        let (bu2, bi2) = (p2["next_before_updated"].to_string(), p2["next_before_id"].to_string());
        let p3 = get_json(&hive, &auth, "/api/projects/sinosphere-sans/done", &[("before_updated", &bu2), ("before_id", &bi2), ("limit", "2")]);
        assert_eq!(p3["has_more"], false);
        let ids3: Vec<i64> = p3["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_i64().unwrap()).collect();
        assert_eq!(ids3, vec![101]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn owner_outcome_includes_blocked_tasks_latest_context_and_coalesces_steps() {
        let (hive, dir) = test_hive("owner-out", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        hive.db.run("insert into agents(id,name,role,kind,at,updated) values(1,'lead','worker','codex',1,1)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,at,updated) values(10,'sinosphere-sans','Review staging fixes','', 'open','owner',1,'checklist',100,100)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,depends_on,at,updated) values(20,'sinosphere-sans','Fix font-pack OOM','q','waiting_on','agent',1,'checklist',10,101,101)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,depends_on_json,at,updated) values(21,'sinosphere-sans','Investigate Worker exception','q','waiting_on','agent',1,'checklist','[10]',102,102)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,depends_on,at,updated) values(22,'sinosphere-sans','Already done','q','done','agent',1,'checklist',10,103,103)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,depends_on_json,at,updated) values(23,'sinosphere-sans','Substring non-match','q','waiting_on','agent',1,'checklist','[100]',104,104)", &[]);
        hive.log(1, 10, 0, "agent", "Staging build is live at staging.sinosphere.app — please confirm glyph metrics look right before prod deploy.");
        hive.log(1, 10, 0, "progress", "[ready] Prerequisite #9 completed.");
        for txt in [
            json!({"id":"c1","type":"mcpToolCall","tool":"inspect","arguments":{"topic":"vitals"},"status":"inProgress","output":""}).to_string(),
            json!({"id":"c1","type":"mcpToolCall","tool":"inspect","arguments":{"topic":"vitals"},"status":"completed","output":"cpu ok"}).to_string(),
            json!({"id":"c2","type":"mcpToolCall","tool":"spawn_subagent","arguments":{"title":"Diagnose"},"status":"inProgress","output":""}).to_string(),
            json!({"id":"c2","type":"mcpToolCall","tool":"spawn_subagent","arguments":{"title":"Diagnose"},"status":"completed","output":"started"}).to_string(),
            json!({"id":"c3","type":"mcpToolCall","tool":"add_tasks","arguments":{"title":"Fix OOM"},"status":"inProgress","output":""}).to_string(),
            json!({"id":"c3","type":"mcpToolCall","tool":"add_tasks","arguments":{"title":"Fix OOM"},"status":"completed","output":"created"}).to_string(),
            json!({"id":"c4","type":"mcpToolCall","tool":"read_file","arguments":{"path":"a.ts"},"status":"completed","output":"a"}).to_string(),
            json!({"id":"c5","type":"mcpToolCall","tool":"read_file","arguments":{"path":"b.ts"},"status":"completed","output":"b"}).to_string(),
        ] { hive.log(1, 10, 0, "tool-item", &txt); }

        let out = get_json(&hive, &auth, "/api/tasks/10/outcome", &[]);
        let blocked: Vec<i64> = out["blocked_tasks"].as_array().unwrap().iter().map(|b| b["id"].as_i64().unwrap()).collect();
        assert_eq!(blocked, vec![20, 21]);
        assert!(s(&out["latest_context"]).contains("staging.sinosphere.app"));
        let steps = out["steps"].as_array().unwrap();
        let tool_steps: Vec<&Value> = steps.iter().filter(|st| s(&st["who"]) == "tool-item").collect();
        assert_eq!(tool_steps.len(), 5, "3 running+done pairs coalesce + 2 distinct reads = 5 tool steps, got {}", tool_steps.len());
        assert!(tool_steps.iter().all(|st| !s(&st["text"]).contains("\"inProgress\"")));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn add_tasks_rejects_blank_owner_tasks_and_persists_context() {
        let (hive, dir) = test_hive("owner-guard", true);
        hive.db.run("insert into agents(id,name,role,kind,at,updated) values(1,'lead','worker','codex',1,1)", &[]);
        hive.db.run("insert into tasks(id,project,title,quote,status,assignee,agent_id,mode,at,updated) values(1,'demo','Root','Provide OAuth secret and review staging deploy','working','agent',1,'direct',1,1)", &[]);
        hive.log(1, 1, 0, "owner", "Provide OAuth secret and review staging deploy");

        let err_short_need = hive.tool_inner("add_tasks", &json!({"title":"Review staging","quote":"review staging deploy","assignee":"owner","need":"go"}), 1, 1).unwrap_err();
        assert!(err_short_need.contains("non-empty `why` or `need`"), "unexpected error: {err_short_need}");

        let err_short_quote = hive.tool_inner("add_tasks", &json!({"title":"Review","quote":"Review","assignee":"owner"}), 1, 1).unwrap_err();
        assert!(err_short_quote.contains("non-empty `why` or `need`"), "unexpected error: {err_short_quote}");

        let ok_raw = hive.tool_inner("add_tasks", &json!({"title":"Approve staging deploy","quote":"review staging deploy","assignee":"owner","need":"Confirm the 30 staging glyphs render cleanly before pushing to prod.","why":"Prod Worker deploy is gated on visual sign-off."}), 1, 1).unwrap();
        let ok: Value = serde_json::from_str(ok_raw.as_str().unwrap()).unwrap();
        let tid = ok["tasks"][0]["id"].as_i64().unwrap();
        let row = hive.db.get("select coalesce(need,'') as need, coalesce(why,'') as why from tasks where id=?", args!(tid)).unwrap();
        assert!(s(&row["need"]).contains("30 staging glyphs"));
        assert!(s(&row["why"]).contains("visual sign-off"));
        std::fs::remove_dir_all(dir).ok();
    }
}
