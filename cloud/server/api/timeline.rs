//! Prompt-centric Timeline, Per-Prompt Trace/Thinking (`R620`, `R653`, `R349`), and Project Terminal API.
use super::s;
use crate::{args, hive::{project_lead, Hive}, http::{Req, Res}};
use hive_protocol::short;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::PathBuf, process::{Command, Stdio}, time::{Duration, Instant}};

const MAX_TERM: usize = 32 * 1024;
const TASK_COLS: &str = "t.id, coalesce(t.request_id,0) as request_id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.assignee,'agent') as assignee, coalesce(t.mode,'worker') as mode, case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')='checklist' then 'open' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' then 'idle' else t.status end as status, coalesce(t.agent_id,0) as agent_id, coalesce(a.role,'') as agent_role, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread, coalesce(a.model,'') as agent_model, coalesce(a.effort,'') as agent_effort, coalesce(t.outcome,'') as outcome, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select json_extract(r.context,'$.target_tasks') from requests r where r.id=t.request_id), '') as target_tasks";
const REQ_COLS: &str = "id, at, coalesce(node,'') as node, coalesce(agent,'') as agent, coalesce(text,'') as text, coalesce(context,'{}') as context, coalesce(status,'') as status";
struct Scope { project: String, task_id: i64, all_tasks: Vec<Value>, derived: Vec<Value>, child_subs: Vec<Value>, requests: Vec<Value>, logs: Vec<Value>, proj_titles: HashMap<String, String> }
struct Prompt { id: String, num_id: i64, at: i64, text: String, who: &'static str, sender_name: String, sender_project: String, sender_task_id: i64, attachments: Vec<Value>, request_id: i64, anchor_log_id: i64, anchor_task_id: i64, derived: Vec<usize> }
#[derive(Default)]
struct Trace { thinking: Vec<(i64, String, i64)>, steps: Vec<Value>, sub_ord: Vec<String>, sub_map: HashMap<String, Value> }
fn parse_prompt_id(raw: &str) -> (Option<&str>, i64) {
    let t = raw.trim().strip_prefix("syn:").unwrap_or(raw.trim());
    if let Some((k, rest)) = t.rsplit_once(':') { return (match k { "req" | "log" | "task" | "ext" => Some(k), "t" => Some("task"), _ => None }, rest.parse::<i64>().unwrap_or(0)); }
    (None, t.parse::<i64>().unwrap_or(0))
}

pub(super) fn handle_project_timeline(hive: &Hive, raw_slug: &str, req: &Req) -> Res {
    if raw_slug.trim().is_empty() { return Res::err(400, "Project slug is required."); }
    Res::json(&render_timeline(hive, &load_project_scope(hive, raw_slug.trim()), req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}
pub(super) fn handle_task_timeline(hive: &Hive, tid: i64, req: &Req) -> Res {
    let Some(sc) = (tid > 0).then(|| load_task_scope(hive, tid)).flatten() else { return Res::err(404, "There is no such task."); };
    Res::json(&render_timeline(hive, &sc, req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}
pub(super) fn handle_prompt_trace(hive: &Hive, raw_id: &str, req: &Req) -> Res {
    let raw = raw_id.trim();
    let (kind, num_id) = parse_prompt_id(raw);
    if num_id <= 0 { return Res::err(400, "Valid prompt id is required."); }
    let (q_tid, q_at, q_next) = (req.q("task_id").parse::<i64>().unwrap_or(0), req.q("at").parse::<i64>().unwrap_or(0), req.q("next_at").parse::<i64>().unwrap_or(0));
    let Some(sc) = (if q_tid > 0 { load_task_scope(hive, q_tid) } else if !req.q("project").trim().is_empty() { Some(load_project_scope(hive, req.q("project").trim())) } else { resolve_prompt_scope(hive, kind, num_id) }) else { return Res::err(404, "Prompt not found."); };
    if q_at > 0 {
        let (mut tr, end) = (Trace::default(), if q_next > q_at { q_next } else { i64::MAX });
        for r in &sc.logs { let (at, rid) = (r["at"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0)); if (at >= q_at && at < end) || (!matches!(kind, Some("log" | "task")) && rid == num_id && at < end) { push_trace_row(&mut tr, r); } }
        for (_, at, txt, dur) in collect_agy_transcript(hive, &sc).0 { if at >= q_at && at < end { add_thinking(&mut tr, at, txt, dur); } }
        for ch in &sc.child_subs { if (q_at..end).contains(&task_ts(ch)) { push_child_sub(&mut tr, ch); } }
        return Res::json(&trace_json(raw, tr));
    }
    let prompts = build_prompts(hive, &sc);
    let idx = prompts.iter().position(|p| p.id == raw).or_else(|| match kind {
        Some("req") => prompts.iter().position(|p| p.request_id == num_id),
        Some("log") => prompts.iter().position(|p| p.anchor_log_id == num_id),
        Some("task") => prompts.iter().position(|p| p.anchor_task_id == num_id || p.derived.iter().any(|&ti| sc.derived.get(ti).and_then(|t| t["id"].as_i64()) == Some(num_id))),
        _ => prompts.iter().position(|p| p.num_id == num_id || p.request_id == num_id || p.anchor_log_id == num_id || p.anchor_task_id == num_id),
    });
    let Some(idx) = idx else { return Res::err(404, "Prompt not found in timeline."); };
    Res::json(&trace_json(&prompts[idx].id, build_all_traces(hive, &sc, &prompts).swap_remove(idx)))
}
pub(super) fn handle_project_terminal(hive: &Hive, raw_slug: &str, b: &Value) -> Res {
    let (slug, cmd) = (raw_slug.trim(), { let c = s(&b["cmd"]); if !c.trim().is_empty() { c } else { s(&b["command"]) } }.trim().to_string());
    if slug.is_empty() || cmd.is_empty() { return Res::err(400, "Project slug and command are required."); }
    let (canon, _, stored) = project_lead::project_aliases(hive, slug);
    let Some(dir) = (!stored.is_empty()).then(|| PathBuf::from(&stored)).filter(|d| d.is_dir()).or_else(|| hive.project_dir(&canon).ok().filter(|d| d.is_dir())).or_else(|| canon.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten()) else { return Res::err(400, "Project folder does not exist."); };
    let cwd = std::fs::canonicalize(&dir).unwrap_or(dir);
    let Ok(mut child) = Command::new("/bin/sh").args(["-lc", &cmd]).current_dir(&cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else { return Res::err(500, "Failed to start shell."); };
    let (so, se) = (child.stdout.take(), child.stderr.take());
    let t_out = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = so { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let t_err = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = se { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let (dl, mut code, mut tout) = (Instant::now() + Duration::from_secs(15), -1i32, false);
    loop { match child.try_wait() { Ok(Some(st)) => { code = st.code().unwrap_or(-1); break; } Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); tout = true; break; } Ok(None) => std::thread::sleep(Duration::from_millis(25)), Err(_) => break } }
    let fmt = |mut v: Vec<u8>| { let tr = v.len() > MAX_TERM; if tr { v.truncate(MAX_TERM); } let mut t = String::from_utf8_lossy(&v).into_owned(); if tr { t.push_str("\n...[truncated]"); } t };
    let (stdout, mut stderr) = (fmt(t_out.join().unwrap_or_default()), fmt(t_err.join().unwrap_or_default()));
    if tout { if !stderr.is_empty() { stderr.push('\n'); } stderr.push_str("Command timed out after 15s."); }
    Res::json(&json!({"ok": !tout && code == 0, "exit_code": code, "stdout": stdout, "stderr": stderr, "cwd": cwd.to_string_lossy()}))
}
fn task_ts(t: &Value) -> i64 { t["at"].as_i64().filter(|&v| v > 0).unwrap_or_else(|| t["updated"].as_i64().unwrap_or(0)) }
fn is_sub(t: &Value) -> bool { t["parent_task_id"].as_i64().unwrap_or(0) > 0 || !s(&t["handoff_from"]).trim().is_empty() || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent" }
fn norm(raw: &str) -> String { raw.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase() }
fn fold_key(raw: &str) -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }
fn hash_id(txt: &str) -> Option<i64> { txt.trim_start().strip_prefix('#')?.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok().filter(|&n| n > 0) }
fn resolve_prompt_scope(hive: &Hive, kind: Option<&str>, id: i64) -> Option<Scope> {
    let pick = |p: &str, tid: i64, aid: i64| -> Option<Scope> { let c = project_lead::canonical_project_slug(hive, p); if project_lead::is_named_project(&c) { Some(load_project_scope(hive, &c)) } else if tid > 0 { load_task_scope(hive, tid) } else { load_task_scope(hive, (aid > 0).then(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).flatten()?) } };
    let by_req = || -> Option<Scope> {
        if let Some(t) = hive.db.get("select id, coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where request_id=? and status!='dropped' order by id asc limit 1", args!(id)) { return pick(&s(&t["p"]), t["id"].as_i64().unwrap_or(0), t["a"].as_i64().unwrap_or(0)); }
        let r = hive.db.get("select coalesce(agent,'') as ag, coalesce(context,'{}') as ctx from requests where id=?", args!(id))?;
        let aid = (!s(&r["ag"]).trim().is_empty()).then(|| hive.db.get("select id from agents where name=? order by id desc limit 1", args!(s(&r["ag"]))).and_then(|x| x["id"].as_i64())).flatten().unwrap_or(0);
        pick(&s(&serde_json::from_str::<Value>(&s(&r["ctx"])).unwrap_or(json!({}))["project"]), 0, aid)
    };
    let by_log = || -> Option<Scope> {
        let l = hive.db.get("select coalesce(task_id,0) as tid, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from log where id=?", args!(id))?;
        let (tid, aid, rid) = (l["tid"].as_i64().unwrap_or(0), l["aid"].as_i64().unwrap_or(0), l["rid"].as_i64().unwrap_or(0));
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(aid)); } }
        if rid > 0 && rid != id { if let Some(sc) = resolve_prompt_scope(hive, Some("req"), rid) { return Some(sc); } }
        pick("", 0, aid)
    };
    let by_task = || -> Option<Scope> { let t = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(id))?; pick(&s(&t["p"]), id, t["a"].as_i64().unwrap_or(0)) };
    match kind { Some("log") => by_log().or_else(by_req).or_else(by_task), Some("task") => by_task().or_else(by_req).or_else(by_log), _ => by_req().or_else(by_log).or_else(by_task) }
}
fn matches_proj(raw: &str, keys: &HashSet<String>, paths: &[String]) -> bool {
    let t = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    if t.is_empty() { return false; }
    let has = |x: &str| keys.contains(x) || { let fk = fold_key(x); fk.len() >= 3 && keys.contains(&fk) };
    has(&t) || paths.iter().any(|p| t == *p || t.starts_with(&format!("{p}/"))) || t.contains('/').then(|| t.rsplit('/').next().unwrap_or("")).is_some_and(|b| !b.is_empty() && has(b))
}
fn load_project_scope(hive: &Hive, raw_slug: &str) -> Scope {
    let (canon, pt, pp) = project_lead::project_aliases(hive, raw_slug);
    let (mut keys, mut paths) = (HashSet::new(), Vec::new());
    for c in [raw_slug, canon.as_str(), pt.as_str()] { let t = c.trim(); if !t.is_empty() { keys.insert(t.to_ascii_lowercase()); let fk = fold_key(t); if fk.len() >= 3 { keys.insert(fk); } } }
    let mut add_p = |p: &str| { let t = p.trim().trim_end_matches('/').to_ascii_lowercase(); if !t.is_empty() && !paths.contains(&t) { if let Some(b) = t.rsplit('/').next().filter(|x| !x.is_empty()) { keys.insert(b.into()); let fk = fold_key(b); if fk.len() >= 3 { keys.insert(fk); } } paths.push(t); } };
    add_p(&pp);
    if let Ok(d) = hive.project_dir(&canon) { add_p(&d.to_string_lossy()); }
    if canon.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.as_deref() { add_p(&r.to_string_lossy()); } }
    for b in [&canon, &pt] { let t = b.trim(); if !t.is_empty() && !t.contains('/') { add_p(&format!("/opt/{t}")); add_p(&format!("/home/ubuntu/{t}")); } }
    let (laid, ltid) = project_lead::resolve_project_lead(hive, &canon).unwrap_or((0, 0));
    let reqs: Vec<Value> = hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' order by at desc, id desc limit 1000"), &[]).into_iter().filter(|r| { let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({})); matches_proj(&s(&ctx["project"]), &keys, &paths) || matches_proj(&s(&ctx["folder"]), &keys, &paths) }).rev().take(500).collect();
    let req_ids: HashSet<i64> = reqs.iter().filter_map(|r| r["id"].as_i64().filter(|&n| n > 0)).collect();
    let tasks: Vec<Value> = hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.status!='dropped' order by coalesce(nullif(t.at,0), t.id) asc, t.id asc limit 3000"), &[]).into_iter().filter(|t| matches_proj(&s(&t["project"]), &keys, &paths) || (laid > 0 && t["agent_id"].as_i64().unwrap_or(0) == laid) || t["request_id"].as_i64().filter(|&n| n > 0).is_some_and(|rid| req_ids.contains(&rid))).take(1500).collect();
    finish_scope(hive, canon, ltid, laid, tasks, reqs)
}
fn load_task_scope(hive: &Hive, tid: i64) -> Option<Scope> {
    let t = hive.db.get(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.id=?"), args!(tid))?;
    let (aid, proj) = (t["agent_id"].as_i64().unwrap_or(0), project_lead::canonical_project_slug(hive, &s(&t["project"])));
    let tasks = if aid > 0 { hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.status!='dropped' and (t.agent_id=?1 or t.id=?2) order by coalesce(nullif(t.at,0), t.id) asc, t.id asc limit 1500"), args!(aid, tid)) } else { vec![t] };
    Some(finish_scope(hive, proj, tid, aid, tasks, vec![]))
}
fn finish_scope(hive: &Hive, project: String, task_id: i64, agent_id: i64, all_tasks: Vec<Value>, extra_reqs: Vec<Value>) -> Scope {
    let (mut agent_ids, mut names, mut tids, mut rids, mut ck_a, mut wck, mut ck_rids) = (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    if agent_id > 0 { agent_ids.insert(agent_id); }
    for t in all_tasks.iter().filter(|t| !is_sub(t)) {
        let (tid, aid, rq) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0));
        if tid > 0 { tids.insert(tid); }
        if aid > 0 { agent_ids.insert(aid); }
        if !s(&t["agent_name"]).is_empty() { names.insert(s(&t["agent_name"])); }
        if rq > 0 { rids.insert(rq); }
        if aid > 0 && s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" {
            ck_a.insert(aid);
            if rq > 0 { ck_rids.insert(rq); }
            if s(&t["status"]) == "working" { wck.insert(aid); }
        }
    }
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
    let join = |set: &HashSet<i64>| set.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let (tid_in, aid_in) = (join(&tids), join(&agent_ids));
    if !tid_in.is_empty() { for ch in hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in ({tid_in}) order by coalesce(nullif(t.at,0), t.id) asc, t.id asc limit 200"), &[]) { let cid = ch["id"].as_i64().unwrap_or(0); if cid > 0 && !tids.contains(&cid) && seen_ch.insert(cid) { child_subs.push(ch); } } }
    let mut rmap: HashMap<i64, Value> = extra_reqs.into_iter().filter_map(|r| Some((r["id"].as_i64().filter(|&n| n > 0)?, r))).collect();
    if !rids.is_empty() { for r in hive.db.all(&format!("select {REQ_COLS} from requests where id in ({}) and status!='dropped'", join(&rids)), &[]) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } } }
    for an in &names { for r in hive.db.all(&format!("select {REQ_COLS} from requests where agent=? and status!='dropped' order by id desc limit 200"), args!(an.clone())) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } } }
    let mut requests: Vec<Value> = rmap.into_values().collect();
    requests.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
    for r in &requests { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rids.insert(id); } }
    let mut lmap: HashMap<i64, Value> = HashMap::new();
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    if !aid_in.is_empty() { put(hive.db.all(&format!("select * from log where agent_id in ({aid_in}) order by id desc limit 4000"), &[])); }
    if !tid_in.is_empty() { put(hive.db.all(&format!("select * from log where task_id in ({tid_in}) order by id desc limit 4000"), &[])); }
    if !rids.is_empty() { put(hive.db.all(&format!("select * from log where request_id in ({}) and task_id=0 order by id desc limit 1000", join(&rids)), &[])); }
    let mut logs: Vec<Value> = lmap.into_values().collect();
    logs.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
    let proj_titles = hive.db.all("select slug, coalesce(title,'') as title from projects", &[]).into_iter().map(|r| (s(&r["slug"]).to_ascii_lowercase(), s(&r["title"]))).collect();
    Scope { project, task_id, all_tasks, derived, child_subs, requests, logs, proj_titles }
}

fn is_internal_req(r: &Value) -> bool {
    let n = s(&r["node"]).trim().to_ascii_lowercase();
    if n.starts_with("monitor:") || n.starts_with("vitals") || n.starts_with("worker:") || matches!(n.as_str(), "monitor" | "system" | "manager" | "cron") { return true; }
    let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({}));
    ctx["parent_task_id"].as_i64().unwrap_or(0) > 0 || ctx["monitor_task"].as_i64().unwrap_or(0) > 0 || !s(&ctx["handoff_from"]).trim().is_empty()
}
fn parse_handoff(hive: &Hive, sc: &Scope, row: &Value) -> Option<(String, String, i64, String)> {
    let (raw, low) = (s(&row["text"]).trim().to_string(), s(&row["text"]).trim().to_ascii_lowercase());
    if raw.is_empty() || ["subagent ", "subagent#", "routed to lead agent", "from hive ", "from hive-dependency", "from orchestrator", "ambient manager advisory:"].iter().any(|p| low.starts_with(p)) || low.contains("from subagent #") { return None; }
    let lbl = |sp: &str, fb: &str| if !sp.is_empty() { sc.proj_titles.get(&sp.to_ascii_lowercase()).filter(|t| !t.trim().is_empty()).cloned().unwrap_or_else(|| sp.to_string()) } else { fb.to_string() };
    let resolve = |stid: i64, body: String| -> (String, String, i64, String) {
        if stid > 0 {
            if let Some(st) = hive.db.get("select coalesce(project,'') as p, coalesce(title,'') as t from tasks where id=?", args!(stid)) {
                let sp = project_lead::canonical_project_slug(hive, &s(&st["p"]));
                let nm = if !sp.is_empty() { lbl(&sp, &s(&st["t"])) } else { short(s(&st["t"]).trim(), 60) };
                return (if nm.is_empty() { "Agent".into() } else { nm }, sp, stid, body);
            }
        }
        ("Agent".into(), String::new(), stid, body)
    };
    let who = s(&row["who"]).trim().to_ascii_lowercase();
    if who.starts_with("worker #") { return Some(resolve(hash_id(who.trim_start_matches("worker ")).unwrap_or(0), raw)); }
    if who == "handoff" || low.starts_with("[handoff") || low.starts_with("from worker #") {
        let stid = raw.split("worker #").nth(1).and_then(|x| x.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().ok()).unwrap_or(0);
        return Some(resolve(stid, raw));
    }
    None
}
fn build_prompts(hive: &Hive, sc: &Scope) -> Vec<Prompt> {
    let mut ps: Vec<Prompt> = Vec::new();
    for r in &sc.requests {
        if is_internal_req(r) { continue; }
        let (rid, at, txt) = (r["id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0), s(&r["text"]).trim().to_string());
        if rid <= 0 || txt.is_empty() { continue; }
        let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({}));
        let atts = ctx["attachments"].as_array().or_else(|| ctx["files"].as_array()).cloned().unwrap_or_default();
        ps.push(Prompt { id: format!("req:{rid}"), num_id: rid, at, text: txt, who: "owner", sender_name: String::new(), sender_project: String::new(), sender_task_id: 0, attachments: atts, request_id: rid, anchor_log_id: 0, anchor_task_id: 0, derived: Vec::new() });
    }
    for row in &sc.logs {
        let (who, lid, at, tid, rid) = (s(&row["who"]), row["id"].as_i64().unwrap_or(0), row["at"].as_i64().unwrap_or(0), row["task_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
        if who.eq_ignore_ascii_case("orchestrator") { continue; }
        if who == "owner" || who.starts_with("owner ") {
            let txt = s(&row["text"]).trim().to_string();
            if txt.is_empty() { continue; }
            let nt = norm(&txt);
            if let Some(ex) = ps.iter_mut().find(|p| p.who == "owner" && ((rid > 0 && p.request_id == rid) || (!nt.is_empty() && norm(&p.text) == nt && (p.at - at).abs() <= 120_000))) {
                if ex.anchor_log_id == 0 { ex.anchor_log_id = lid; ex.anchor_task_id = tid; }
                continue;
            }
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("log:{lid}"), lid) };
            ps.push(Prompt { id: pid, num_id: nid, at, text: txt, who: "owner", sender_name: String::new(), sender_project: String::new(), sender_task_id: 0, attachments: vec![], request_id: rid, anchor_log_id: lid, anchor_task_id: tid, derived: Vec::new() });
        } else if let Some((sn, sp, stid, body)) = parse_handoff(hive, sc, row) {
            ps.push(Prompt { id: format!("log:{lid}"), num_id: lid, at, text: body, who: "handoff", sender_name: sn, sender_project: sp, sender_task_id: stid, attachments: vec![], request_id: rid, anchor_log_id: lid, anchor_task_id: tid, derived: Vec::new() });
        }
    }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    for (ti, t) in sc.derived.iter().enumerate() {
        let (rid, tid, tat, qt) = (t["request_id"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0), task_ts(t), s(&t["quote"]).trim().to_string());
        let nq = norm(&qt);
        let hit = (rid > 0).then(|| ps.iter().position(|p| p.request_id == rid)).flatten()
            .or_else(|| (!nq.is_empty() && qt != "Imported session").then(|| ps.iter().enumerate().filter(|(_, p)| { let np = norm(&p.text); np == nq || (nq.len() >= 16 && (np.contains(&nq) || nq.contains(&np))) }).min_by_key(|(_, p)| (p.at - tat).abs()).map(|(i, _)| i)).flatten())
            .or_else(|| (nq.len() < 8).then(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= tat + 5_000 && tat - p.at <= 7_200_000).map(|(i, _)| i)).flatten());
        if let Some(pi) = hit { ps[pi].derived.push(ti); } else {
            let txt = if !qt.is_empty() && qt != "Imported session" { qt } else { let tl = s(&t["title"]).trim().to_string(); if tl.is_empty() { "Task".into() } else { tl } };
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("task:{tid}"), tid) };
            ps.push(Prompt { id: pid, num_id: nid, at: tat, text: txt, who: "owner", sender_name: String::new(), sender_project: String::new(), sender_task_id: 0, attachments: vec![], request_id: rid, anchor_log_id: 0, anchor_task_id: tid, derived: vec![ti] });
        }
    }
    if ps.is_empty() { for (i, (_, at, txt)) in collect_agy_transcript(hive, sc).1.into_iter().enumerate() { ps.push(Prompt { id: format!("ext:{}", i + 1), num_id: (i + 1) as i64, at, text: txt, who: "owner", sender_name: String::new(), sender_project: String::new(), sender_task_id: 0, attachments: vec![], request_id: 0, anchor_log_id: 0, anchor_task_id: 0, derived: vec![] }); } }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    ps
}
fn add_thinking(tr: &mut Trace, at: i64, raw: String, dur_ms: i64) {
    let txt = raw.trim().to_string();
    if txt.is_empty() || tr.thinking.len() >= 60 { return; }
    let nt = norm(&txt);
    if !tr.thinking.iter().any(|(t, x, _)| (*t - at).abs() <= 5_000 && norm(x) == nt) { tr.thinking.push((at, short(&txt, 1600), dur_ms.max(0))); }
}
fn push_child_sub(tr: &mut Trace, ch: &Value) {
    let cid = ch["id"].as_i64().unwrap_or(0);
    if cid <= 0 { return; }
    let key = format!("task:{cid}");
    if !tr.sub_map.contains_key(&key) { tr.sub_ord.push(key.clone()); }
    let nm = { let a = s(&ch["agent_name"]); if !a.trim().is_empty() { a } else { s(&ch["title"]) } };
    let sum = short({ let p = s(&ch["progress"]); if !p.trim().is_empty() { p } else { s(&ch["outcome"]) } }.trim(), 240);
    tr.sub_map.insert(key, json!({"id": cid.to_string(), "name": short(nm.trim(), 120), "status": s(&ch["status"]), "task_id": cid, "model": s(&ch["agent_model"]), "effort": s(&ch["agent_effort"]), "summary": sum, "activity": sum, "updated": ch["updated"].as_i64().unwrap_or_else(|| task_ts(ch))}));
}
fn push_trace_row(tr: &mut Trace, row: &Value) {
    let who = s(&row["who"]);
    if who.eq_ignore_ascii_case("orchestrator") || who == "owner" || who.starts_with("owner ") || who == "agent" || who == "handoff" || who.starts_with("worker #") { return; }
    let (at, txt) = (row["at"].as_i64().unwrap_or(0), s(&row["text"]));
    if who == "thinking" { add_thinking(tr, at, txt, 0); return; }
    if who == "subagent" {
        if let Ok(o) = serde_json::from_str::<Value>(&txt) {
            let sid = { let id = s(&o["id"]); if !id.is_empty() { id } else { format!("sub-{}", row["id"].as_i64().unwrap_or(0)) } };
            if !tr.sub_map.contains_key(&sid) { tr.sub_ord.push(sid.clone()); }
            let (nm, sum) = (short({ let n = s(&o["name"]); if !n.trim().is_empty() { n } else { "Subagent".into() } }.trim(), 120), short(s(&o["summary"]).trim(), 240));
            tr.sub_map.insert(sid.clone(), json!({"id": sid, "name": nm, "status": if s(&o["status"]).is_empty() { "working".into() } else { s(&o["status"]) }, "task_id": o["task_id"].as_i64().unwrap_or(0), "model": s(&o["model"]), "effort": s(&o["effort"]), "summary": sum, "activity": sum, "updated": at}));
        }
        return;
    }
    if matches!(who.as_str(), "tool" | "tool-item" | "command" | "files" | "edit" | "read" | "file" | "search" | "error") && tr.steps.len() < 120 {
        let mut obj = json!({"id": row["id"].as_i64().unwrap_or(0), "at": at, "who": who, "text": txt});
        if txt.trim_start().starts_with('{') { if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&txt) { for k in ["tool", "kind", "label", "path", "file", "file_path", "command", "output", "status", "added", "removed", "duration_ms", "changes"] { if let Some(v) = m.get(k) { obj[k] = v.clone(); } } } }
        tr.steps.push(obj);
    }
}
fn parse_iso_ms(raw: &str) -> i64 {
    let b = raw.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' { return 0; }
    let p = |r: std::ops::Range<usize>| std::str::from_utf8(&b[r]).ok()?.parse::<i64>().ok();
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (p(0..4), p(5..7), p(8..10), p(11..13), p(14..16), p(17..19)) else { return 0; };
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (if y >= 0 { y } else { y - 399 } / 400, y - (if y >= 0 { y } else { y - 399 } / 400) * 400);
    ((era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 719469) * 86400 + h * 3600 + mi * 60 + se) * 1000
}
type AgyTranscript = (Vec<(String, i64, String, i64)>, Vec<(String, i64, String)>);
fn collect_agy_transcript(hive: &Hive, sc: &Scope) -> AgyTranscript {
    let mut threads: HashSet<String> = HashSet::new();
    for t in &sc.all_tasks {
        let th = s(&t["agent_thread"]).trim().to_string();
        if !th.is_empty() { threads.insert(th); }
        if let Some(rest) = s(&t["agent_name"]).strip_prefix("antigravity:") { if !rest.trim().is_empty() { threads.insert(rest.trim().to_string()); } }
    }
    if threads.is_empty() { return (vec![], vec![]); }
    let mut roots: Vec<PathBuf> = vec![hive.state.join(".gemini/antigravity-cli/brain"), hive.state.join(".gemini/antigravity/brain")];
    if let Ok(home) = std::env::var("HOME") { let hb = PathBuf::from(home); roots.push(hb.join(".gemini/antigravity-cli/brain")); roots.push(hb.join(".gemini/antigravity/brain")); }
    let (mut thoughts, mut inputs) = (Vec::new(), Vec::new());
    for tid in threads {
        for r in &roots {
            let ld = r.join(&tid).join(".system_generated/logs");
            let Some(p) = [ld.join("transcript_full.jsonl"), ld.join("transcript.jsonl")].into_iter().find(|c| c.is_file()) else { continue };
            let Ok(mut f) = std::fs::File::open(&p) else { continue };
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len > 1_048_576 { let _ = f.seek(SeekFrom::Start(len - 1_048_576)); }
            let mut prev_at = 0i64;
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let at = v["at"].as_i64().filter(|&n| n > 0).unwrap_or_else(|| parse_iso_ms(&s(&v["created_at"])));
                if s(&v["type"]) == "USER_INPUT" { let raw = s(&v["content"]); let body = raw.split("<USER_REQUEST>").nth(1).and_then(|x| x.split("</USER_REQUEST>").next()).unwrap_or(&raw).trim().to_string(); if !body.is_empty() { inputs.push((tid.clone(), at, short(&body, 1600))); } }
                let th = s(&v["thinking"]);
                if !th.trim().is_empty() { let dur = v["duration_ms"].as_i64().or_else(|| v["thinking_duration_ms"].as_i64()).filter(|&d| d > 0).unwrap_or_else(|| if prev_at > 0 && at > prev_at && at - prev_at <= 600_000 { at - prev_at } else { 0 }); thoughts.push((tid.clone(), at, th, dur)); }
                if at > 0 { prev_at = at; }
            }
            break;
        }
    }
    (thoughts, inputs)
}
fn build_all_traces(hive: &Hive, sc: &Scope, ps: &[Prompt]) -> Vec<Trace> {
    let mut trs: Vec<Trace> = (0..ps.len()).map(|_| Trace::default()).collect();
    if ps.is_empty() { return trs; }
    let slot = |at: i64, rid: i64| -> Option<usize> { if rid > 0 { if let Some(i) = ps.iter().position(|p| p.request_id == rid) { return Some(i); } } ps.iter().enumerate().rev().find(|(_, p)| p.at <= at + 2_000).map(|(i, _)| i) };
    for r in &sc.logs { if let Some(i) = slot(r["at"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0)) { push_trace_row(&mut trs[i], r); } }
    for (_, at, txt, dur) in collect_agy_transcript(hive, sc).0 { if let Some(i) = slot(at, 0) { add_thinking(&mut trs[i], at, txt, dur); } }
    for ch in &sc.child_subs { if let Some(i) = slot(task_ts(ch), 0) { push_child_sub(&mut trs[i], ch); } }
    trs
}
fn trace_json(prompt_id: &str, mut tr: Trace) -> Value {
    tr.thinking.sort_by_key(|(at, _, _)| *at);
    let thinking: Vec<Value> = tr.thinking.into_iter().map(|(at, text, duration_ms)| json!({"at": at, "text": text, "duration_ms": duration_ms})).collect();
    let subagents: Vec<Value> = tr.sub_ord.into_iter().filter_map(|k| tr.sub_map.remove(&k)).collect();
    json!({"prompt_id": prompt_id, "thinking": thinking, "steps": tr.steps, "subagents": subagents})
}
fn render_timeline(hive: &Hive, sc: &Scope, limit: usize, before_at: i64) -> Value {
    let (ps, mut sub_by_target) = (build_prompts(hive, sc), HashMap::<i64, (String, String)>::new());
    let trs = build_all_traces(hive, sc, &ps);
    let elig: Vec<usize> = ps.iter().enumerate().filter(|(_, p)| before_at <= 0 || p.at < before_at).map(|(i, _)| i).collect();
    let (has_more, slice) = (elig.len() > limit, &elig[elig.len().saturating_sub(limit)..]);
    let next_before_at = slice.first().map(|&i| ps[i].at).unwrap_or(0);
    for ch in &sc.child_subs {
        if s(&ch["status"]) == "working" {
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let a = s(&ch["agent_name"]); if !a.trim().is_empty() { a } else { s(&ch["title"]) } });
            if let Ok(arr) = serde_json::from_str::<Vec<i64>>(&s(&ch["target_tasks"])) { for tid in arr.into_iter().filter(|&n| n > 0) { sub_by_target.insert(tid, (cid.to_string(), nm.clone())); } }
            if let Some(pid) = ch["parent_task_id"].as_i64().filter(|&n| n > 0) { sub_by_target.entry(pid).or_insert((cid.to_string(), nm)); }
        }
    }
    let prompts: Vec<Value> = slice.iter().map(|&i| {
        let (p, tr) = (&ps[i], &trs[i]);
        let tasks: Vec<Value> = p.derived.iter().filter_map(|&ti| sc.derived.get(ti)).map(|t| {
            let (tid, st) = (t["id"].as_i64().unwrap_or(0), s(&t["status"]));
            let unread = st == "done" && t["reviewed_at"].as_i64().unwrap_or(0) == 0 && !s(&t["outcome"]).trim().is_empty();
            let (sid, snm) = sub_by_target.get(&tid).cloned().unwrap_or_default();
            json!({"id": tid, "title": s(&t["title"]), "status": st, "updated": t["updated"].as_i64().unwrap_or_else(|| task_ts(t)), "unread": unread, "active_subagent_id": sid, "active_subagent_name": snm})
        }).collect();
        let (scnt, ucnt, tcnt, tdur) = (tr.steps.len(), tr.sub_ord.len(), tr.thinking.len(), tr.thinking.iter().map(|(_, _, d)| *d).sum::<i64>());
        json!({"id": p.id, "at": p.at, "text": p.text, "who": p.who, "sender_name": p.sender_name, "sender_project": p.sender_project, "sender_task_id": p.sender_task_id, "attachments": p.attachments, "tasks": tasks, "trace_summary": {"steps": scnt, "subagents": ucnt, "thinking": tcnt, "thinking_duration_ms": tdur, "has_trace": scnt + ucnt + tcnt > 0}})
    }).collect();
    json!({"project": sc.project, "task_id": sc.task_id, "has_more": has_more, "next_before_at": next_before_at, "prompts": prompts})
}
