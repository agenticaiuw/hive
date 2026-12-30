use super::parse::{fold_key, is_sub, join_i64, norm_ts, sql_quote, task_ts};
use super::{load_owner_messages, Scope};
use crate::api::s;
use crate::{args, hive::{project_lead, Hive}};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::PathBuf};

const TASK_COLS: &str = "t.id, coalesce(t.request_id,0) as request_id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.assignee,'agent') as assignee, coalesce(t.mode,'worker') as mode, case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')!='checklist' then 'idle' else t.status end as status, coalesce(t.agent_id,0) as agent_id, coalesce(a.role,'') as agent_role, coalesce(a.name,'') as agent_name, coalesce(a.status,'') as agent_status, coalesce(a.thread,'') as agent_thread, coalesce(a.model,'') as agent_model, coalesce(a.effort,'') as agent_effort, substr(coalesce(t.outcome,''),1,1024) as outcome, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, case when length(r.context)<=32768 and (instr(r.context,'parent_task_id')>0 or instr(r.context,'monitor_task')>0) then coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) else 0 end as parent_task_id, case when length(r.context)<=32768 and instr(r.context,'handoff_from')>0 then coalesce(json_extract(r.context,'$.handoff_from'), '') else '' end as handoff_from, case when length(r.context)<=32768 and instr(r.context,'target_tasks')>0 then coalesce(json_extract(r.context,'$.target_tasks'), '') else '' end as target_tasks, case when length(r.context)<=32768 and instr(r.context,'backing_task_id')>0 then coalesce(cast(json_extract(r.context,'$.backing_task_id') as integer), 0) else 0 end as backing_task_id";
const REQ_COLS: &str = "id, at, coalesce(node,'') as node, coalesce(agent,'') as agent, substr(coalesce(text,''),1,4000) as text, coalesce(status,'') as status, coalesce(project,'') as project, case when length(context)<=32768 and instr(context,'parent_task_id')>0 then coalesce(cast(json_extract(context,'$.parent_task_id') as integer),0) else 0 end as parent_task_id, case when length(context)<=32768 and instr(context,'monitor_task')>0 then coalesce(cast(json_extract(context,'$.monitor_task') as integer),0) else 0 end as monitor_task, case when length(context)<=32768 and instr(context,'backing_task_id')>0 then coalesce(cast(json_extract(context,'$.backing_task_id') as integer),0) else 0 end as backing_task_id, case when length(context)<=32768 and instr(context,'handoff_from')>0 then coalesce(json_extract(context,'$.handoff_from'),'') else '' end as handoff_from, case when length(context)<=32768 and instr(context,'\"internal\"')>0 then coalesce(cast(json_extract(context,'$.internal') as integer),0) else 0 end as is_internal, case when length(context)<=32768 and instr(context,'\"kind\"')>0 then coalesce(json_extract(context,'$.kind'),'') else '' end as ctx_kind, case when length(context)<=32768 and instr(context,'follows_up_task_id')>0 then coalesce(cast(json_extract(context,'$.follows_up_task_id') as integer),0) else 0 end as follows_up_task_id, case when length(context)<=32768 and instr(context,'\"attachments\"')>0 then coalesce(json_extract(context,'$.attachments'),'[]') when length(context)<=32768 and instr(context,'\"files\"')>0 then coalesce(json_extract(context,'$.files'),'[]') else '[]' end as ctx_attachments";

pub(super) fn resolve_prompt_scope(hive: &Hive, kind: Option<&str>, id: i64) -> Option<Scope> {
    let pick = |p: &str, tid: i64, aid: i64| -> Option<Scope> {
        let c = project_lead::canonical_project_slug(hive, p);
        if project_lead::is_named_project(&c) { Some(load_project_scope(hive, &c)) }
        else if tid > 0 { load_task_scope(hive, tid) }
        else { load_task_scope(hive, (aid > 0).then(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).flatten()?) }
    };
    let by_req = || -> Option<Scope> {
        if let Some(t) = hive.db.get("select id, coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where request_id=? and status!='dropped' order by id asc limit 1", args!(id)) {
            return pick(&s(&t["p"]), t["id"].as_i64().unwrap_or(0), t["a"].as_i64().unwrap_or(0));
        }
        let r = hive.db.get("select coalesce(agent,'') as ag, coalesce(context,'{}') as ctx, coalesce(project,'') as proj from requests where id=?", args!(id))?;
        let aid = (!s(&r["ag"]).trim().is_empty()).then(|| hive.db.get("select id from agents where name=? order by id desc limit 1", args!(s(&r["ag"]))).and_then(|x| x["id"].as_i64())).flatten().unwrap_or(0);
        let p = if !s(&r["proj"]).trim().is_empty() { s(&r["proj"]) } else { s(&serde_json::from_str::<Value>(&s(&r["ctx"])).unwrap_or(json!({}))["project"]) };
        pick(&p, 0, aid)
    };
    let by_log = || -> Option<Scope> {
        let l = hive.db.get("select coalesce(task_id,0) as tid, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from log where id=?", args!(id))?;
        let (tid, aid, rid) = (l["tid"].as_i64().unwrap_or(0), l["aid"].as_i64().unwrap_or(0), l["rid"].as_i64().unwrap_or(0));
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(aid)); } }
        if rid > 0 && rid != id { if let Some(sc) = resolve_prompt_scope(hive, Some("req"), rid) { return Some(sc); } }
        pick("", 0, aid)
    };
    let by_msg = || -> Option<Scope> {
        let m = hive.db.get("select coalesce(to_task,0) as tt, coalesce(from_task,0) as ft, coalesce(to_agent,0) as ta from messages where id=?", args!(id))?;
        let tid = m["tt"].as_i64().filter(|&n| n > 0).or_else(|| m["ft"].as_i64().filter(|&n| n > 0)).unwrap_or(0);
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(0)); } }
        pick("", 0, m["ta"].as_i64().unwrap_or(0))
    };
    let by_task = || -> Option<Scope> { let t = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(id))?; pick(&s(&t["p"]), id, t["a"].as_i64().unwrap_or(0)) };
    match kind {
        Some("log") => by_log().or_else(by_req).or_else(by_task),
        Some("msg") => by_msg().or_else(by_log).or_else(by_task),
        Some("task") => by_task().or_else(by_req).or_else(by_log),
        _ => by_req().or_else(by_log).or_else(by_msg).or_else(by_task),
    }
}

fn matches_proj(raw: &str, keys: &HashSet<String>, paths: &[String]) -> bool {
    let t = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    if t.is_empty() { return false; }
    let has = |x: &str| keys.contains(x) || { let fk = fold_key(x); fk.len() >= 3 && keys.contains(&fk) };
    has(&t) || paths.iter().any(|p| t == *p || t.starts_with(&format!("{p}/"))) || t.contains('/').then(|| t.rsplit('/').next().unwrap_or("")).is_some_and(|b| !b.is_empty() && has(b))
}

pub(super) fn load_project_scope(hive: &Hive, raw_slug: &str) -> Scope {
    let (canon, pt, pp) = project_lead::project_aliases(hive, raw_slug);
    let (mut keys, mut paths) = (HashSet::new(), Vec::new());
    for c in [raw_slug, canon.as_str(), pt.as_str()] {
        let t = c.trim();
        if !t.is_empty() {
            keys.insert(t.to_ascii_lowercase());
            let fk = fold_key(t);
            if fk.len() >= 3 { keys.insert(fk); }
        }
    }
    let mut add_p = |p: &str| {
        let t = p.trim().trim_end_matches('/').to_ascii_lowercase();
        if !t.is_empty() && !paths.contains(&t) {
            if let Some(b) = t.rsplit('/').next().filter(|x| !x.is_empty()) {
                keys.insert(b.into());
                let fk = fold_key(b);
                if fk.len() >= 3 { keys.insert(fk); }
            }
            paths.push(t);
        }
    };
    add_p(&pp);
    if let Ok(d) = hive.project_dir(&canon) { add_p(&d.to_string_lossy()); }
    if canon.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.as_deref() { add_p(&r.to_string_lossy()); } }
    for b in [&canon, &pt] {
        let t = b.trim();
        if !t.is_empty() && !t.contains('/') { add_p(&format!("/opt/{t}")); add_p(&format!("/home/ubuntu/{t}")); }
    }
    let (laid, ltid) = project_lead::resolve_project_lead(hive, &canon).unwrap_or((0, 0));

    let mut rmap: HashMap<i64, Value> = HashMap::new();
    let req_projs: Vec<String> = hive.db.all("select distinct project from requests where trim(coalesce(project,''))!=''", &[]).into_iter().map(|r| s(&r["project"])).filter(|p| matches_proj(p, &keys, &paths)).collect();
    if !req_projs.is_empty() {
        let in_p = req_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' and project in ({in_p})"), &[]) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }
    for r in hive.db.all(&format!("select {REQ_COLS}, case when length(context)<=32768 then coalesce(json_extract(context,'$.project'),'') else '' end as ctx_proj, case when length(context)<=32768 then coalesce(json_extract(context,'$.folder'),'') else '' end as ctx_folder from requests where (project is null or project='') and status!='dropped' and length(context)<=32768 and (instr(coalesce(context,''),'project')>0 or instr(coalesce(context,''),'folder')>0)"), &[]) {
        if matches_proj(&s(&r["ctx_proj"]), &keys, &paths) || matches_proj(&s(&r["ctx_folder"]), &keys, &paths) {
            if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
        }
    }

    let task_projs: Vec<String> = hive.db.all("select distinct project from tasks where trim(coalesce(project,''))!=''", &[]).into_iter().map(|r| s(&r["project"])).filter(|p| matches_proj(p, &keys, &paths)).collect();
    let mut conds: Vec<String> = Vec::new();
    if !task_projs.is_empty() { conds.push(format!("t.project in ({})", task_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(","))); }
    if laid > 0 { conds.push(format!("(t.agent_id={laid} and trim(coalesce(t.project,''))='')")); }
    let init_rids: HashSet<i64> = rmap.keys().copied().collect();
    if !init_rids.is_empty() { conds.push(format!("t.request_id in ({})", join_i64(&init_rids))); }
    let mut tasks = if conds.is_empty() { Vec::new() } else { hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and ({}) order by t.id asc", conds.join(" or ")), &[]) };
    if !task_projs.is_empty() {
        let in_tp = task_projs.iter().map(|p| sql_quote(p)).collect::<Vec<_>>().join(",");
        let drop_rids: HashSet<i64> = hive.db.all(&format!("select distinct request_id from tasks where status='dropped' and request_id>0 and project in ({in_tp})"), &[]).into_iter().filter_map(|r| r["request_id"].as_i64().filter(|&n| n > 0 && !rmap.contains_key(&n))).collect();
        if !drop_rids.is_empty() {
            for r in hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' and id in ({})", join_i64(&drop_rids)), &[]) {
                if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); }
            }
        }
    }
    tasks.sort_by_key(|t| t["id"].as_i64().unwrap_or(0));
    finish_scope(hive, canon, ltid, laid, true, tasks, rmap.into_values().collect())
}

pub(super) fn load_task_scope(hive: &Hive, tid: i64) -> Option<Scope> {
    let t = hive.db.get(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?"), args!(tid))?;
    let (aid, proj) = (t["agent_id"].as_i64().unwrap_or(0), project_lead::canonical_project_slug(hive, &s(&t["project"])));
    let tasks = if aid > 0 { hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and (t.agent_id=?1 or t.id=?2) order by t.id asc"), args!(aid, tid)) } else { vec![t] };
    Some(finish_scope(hive, proj, tid, aid, false, tasks, vec![]))
}

fn finish_scope(hive: &Hive, project: String, task_id: i64, lead_agent_id: i64, is_project_scope: bool, all_tasks: Vec<Value>, extra_reqs: Vec<Value>) -> Scope {
    let (mut cand_aids, mut agent_in_proj, mut agent_names_by_id, mut non_sub_tids, mut sub_tids, mut all_rids, mut ck_a, mut wck, mut ck_rids) = (HashSet::new(), HashMap::<i64, usize>::new(), HashMap::<i64, String>::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    if lead_agent_id > 0 { cand_aids.insert(lead_agent_id); }
    for t in &all_tasks {
        let (tid, aid, rq) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0));
        if is_sub(t) { if tid > 0 { sub_tids.insert(tid); } continue; }
        if tid > 0 { non_sub_tids.insert(tid); }
        if aid > 0 { cand_aids.insert(aid); *agent_in_proj.entry(aid).or_insert(0) += 1; if !s(&t["agent_name"]).trim().is_empty() { agent_names_by_id.entry(aid).or_insert_with(|| s(&t["agent_name"])); } }
        if rq > 0 { all_rids.insert(rq); }
        if aid > 0 && s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" {
            ck_a.insert(aid);
            if rq > 0 { ck_rids.insert(rq); }
            if s(&t["status"]) == "working" { wck.insert(aid); }
        }
    }
    let non_sub_aids: HashSet<i64> = if is_project_scope && !cand_aids.is_empty() {
        let other_leads: HashSet<i64> = hive.db.all("select slug, coalesce(lead_agent_id,0) as laid from projects where coalesce(lead_agent_id,0)>0", &[]).into_iter().filter(|r| !s(&r["slug"]).eq_ignore_ascii_case(&project)).filter_map(|r| r["laid"].as_i64().filter(|&n| n > 0)).collect();
        let mut tot_by_aid: HashMap<i64, usize> = HashMap::new();
        for r in hive.db.all(&format!("select agent_id, count(*) as n from tasks where status!='dropped' and trim(coalesce(project,''))!='' and agent_id in ({}) group by agent_id", join_i64(&cand_aids)), &[]) {
            tot_by_aid.insert(r["agent_id"].as_i64().unwrap_or(0), r["n"].as_u64().unwrap_or(0) as usize);
        }
        cand_aids.into_iter().filter(|&aid| !other_leads.contains(&aid) && { let in_p = agent_in_proj.get(&aid).copied().unwrap_or(0); let tot = tot_by_aid.get(&aid).copied().unwrap_or(in_p); tot == 0 || in_p * 2 >= tot }).collect()
    } else { cand_aids };
    let names: HashSet<String> = non_sub_aids.iter().filter_map(|aid| agent_names_by_id.get(aid).cloned()).collect();
    let (mut derived, mut child_subs, mut seen_ch) = (Vec::new(), Vec::new(), HashSet::new());
    let skip_life = |t: &Value| s(&t["title"]).starts_with("Index My Life (Incremental") || s(&t["agent_name"]).starts_with("Index My Life (Incremental");
    for t in &all_tasks {
        if skip_life(t) { continue; }
        let (tid, aid, rq, mode) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0), s(&t["mode"]));
        if is_sub(t) { if tid > 0 && seen_ch.insert(tid) { child_subs.push(t.clone()); } continue; }
        if s(&t["assignee"]) == "owner" || s(&t["quote"]) == "Imported session" { continue; }
        let is_root = aid > 0 && ((mode != "checklist" && rq > 0 && ck_rids.contains(&rq)) || (mode == "external" && s(&t["status"]) == "working" && wck.contains(&aid)) || (!matches!(mode.as_str(), "checklist" | "external") && ck_a.contains(&aid) && s(&t["outcome"]).trim().is_empty()));
        if !is_root { derived.push(t.clone()); }
    }
    if derived.is_empty() { for t in &all_tasks { if !is_sub(t) && !skip_life(t) && s(&t["assignee"]) != "owner" { derived.push(t.clone()); } } }
    let (tid_in, aid_in) = (join_i64(&non_sub_tids), join_i64(&non_sub_aids));
    if !tid_in.is_empty() {
        for ch in hive.db.all(&format!("select {TASK_COLS} from requests r join tasks t on t.request_id=r.id left join agents a on a.id=t.agent_id where length(r.context)<=32768 and (instr(r.context,'parent_task_id')>0 or instr(r.context,'monitor_task')>0) and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in ({tid_in}) and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' order by t.id desc limit 400"), &[]) {
            let cid = ch["id"].as_i64().unwrap_or(0);
            if cid > 0 && !non_sub_tids.contains(&cid) && seen_ch.insert(cid) { sub_tids.insert(cid); child_subs.push(ch); }
        }
    }
    child_subs.sort_by_key(|c| (task_ts(c), c["id"].as_i64().unwrap_or(0)));

    let mut rmap: HashMap<i64, Value> = extra_reqs.into_iter().filter_map(|r| Some((r["id"].as_i64().filter(|&n| n > 0)?, r))).collect();
    let miss_rids: HashSet<i64> = all_rids.iter().copied().filter(|id| !rmap.contains_key(id)).collect();
    if !miss_rids.is_empty() {
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where id in ({}) and status!='dropped'", join_i64(&miss_rids)), &[]) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } }
    }
    if !names.is_empty() {
        let in_an = names.iter().map(|n| sql_quote(n)).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("select {REQ_COLS} from requests where agent in ({in_an}) and status!='dropped'"), &[]) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } }
    }
    let mut requests: Vec<Value> = rmap.into_values().collect();
    requests.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));
    for r in &requests { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { all_rids.insert(id); } }

    let mut prompt_whos: Vec<String> = vec!["owner".into(), "handoff".into()];
    for w in hive.db.all("select distinct who from log where who>='owner ' and who<'owner!'", &[]) { let sw = s(&w["who"]); if !sw.is_empty() && !prompt_whos.contains(&sw) { prompt_whos.push(sw); } }
    let who_in = prompt_whos.iter().map(|w| sql_quote(w)).collect::<Vec<_>>().join(",");
    let mut lmap: HashMap<i64, Value> = HashMap::new();
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    if !aid_in.is_empty() { put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where agent_id in ({aid_in}) and who in ({who_in}) order by id desc limit 1200"), &[])); }
    if !tid_in.is_empty() { put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where task_id in ({tid_in}) and who in ({who_in}) order by id desc limit 1200"), &[])); }
    if !all_rids.is_empty() { put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where request_id in ({}) and task_id=0 and who in ({who_in}) order by id desc limit 600", join_i64(&all_rids)), &[])); }
    if !aid_in.is_empty() || !tid_in.is_empty() {
        let mut wc = Vec::new();
        if !aid_in.is_empty() { wc.push(format!("agent_id in ({aid_in})")); }
        if !tid_in.is_empty() { wc.push(format!("task_id in ({tid_in})")); }
        put(hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, substr(text,1,4000) as text from log where who>='worker #' and who<'worker $' and ({}) order by id desc limit 400", wc.join(" or ")), &[]));
    }
    let mut prompt_logs: Vec<Value> = lmap.into_values().collect();
    prompt_logs.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));
    let owner_messages = load_owner_messages(hive, &tid_in, lead_agent_id, &non_sub_aids);
    let proj_titles = hive.db.all("select slug, coalesce(title,'') as title from projects", &[]).into_iter().map(|r| (s(&r["slug"]).to_ascii_lowercase(), s(&r["title"]))).collect();
    let (_, _, stored_dir) = project_lead::project_aliases(hive, &project);
    let project_dir = (!stored_dir.is_empty()).then(|| PathBuf::from(&stored_dir)).filter(|d| d.is_dir())
        .or_else(|| hive.project_dir(&project).ok().filter(|d| d.is_dir()))
        .or_else(|| project.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten());
    Scope { project, project_dir, task_id, lead_agent_id, all_tasks, derived, child_subs, requests, prompt_logs, owner_messages, non_sub_aids, non_sub_tids, sub_tids, proj_titles }
}
