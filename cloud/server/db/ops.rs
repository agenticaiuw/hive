use crate::{db::now, hive::{list, Hive}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

pub use super::approvals::*;
pub use super::rules_ops::*;
pub use hive_protocol::rules::format_rules_organized;

pub const MAX_HANDOFF_HOPS: i64 = 2;
pub const MAX_HELP_PER_TASK: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Owner, Orchestrator, Worker }

#[derive(Clone, Copy, Debug)]
pub struct Actor { pub role: Role, pub agent_id: i64, pub task_id: i64 }

impl Actor {
    pub fn owner() -> Self { Self { role: Role::Owner, agent_id: 0, task_id: 0 } }
    pub fn orchestrator() -> Self { Self { role: Role::Orchestrator, agent_id: 0, task_id: 0 } }
    pub fn worker(agent_id: i64, task_id: i64) -> Self { Self { role: Role::Worker, agent_id, task_id } }
    pub fn is_control_plane(self) -> bool { matches!(self.role, Role::Owner | Role::Orchestrator) }
}

pub fn list_projects(hive: &Hive) -> Vec<Value> {
    let mut rows = hive.db.all("select * from projects order by updated desc, slug asc limit 50", &[]);
    let known: HashSet<String> = rows.iter().map(|r| s(&r["slug"]).to_ascii_lowercase()).collect();
    for r in hive.db.all("select project, max(updated) as updated from tasks where trim(project)!='' group by project order by updated desc limit 30", &[]) {
        let slug = s(&r["project"]).trim().to_string();
        if !slug.is_empty() && !known.contains(&slug.to_ascii_lowercase()) {
            rows.push(json!({"slug":slug,"title":slug,"summary":"","default_nodes":"[]","status":"active","updated":r["updated"]}));
        }
    }
    rows
}

pub fn upsert_project_full(
    hive: &Hive, actor: Actor, slug: &str, title: &str, summary: &str,
    default_nodes: Option<&Value>, loc: (Option<&str>, Option<&str>),
) -> Result<Value, String> {
    let (path, node) = loc;
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can manage projects.".into()); }
    let slug = slug.trim();
    if slug.is_empty() { return Err("Give a project slug.".into()); }
    let ex = hive.db.get("select * from projects where slug=?", args!(slug));
    let get = |k: &str| ex.as_ref().map(|r| s(&r[k])).unwrap_or_default();
    let title = if !title.trim().is_empty() { title.trim().to_string() } else {
        let t = get("title");
        if t.is_empty() { slug.into() } else { t }
    };
    let summary = if !summary.trim().is_empty() { short(summary.trim(), 500) } else { get("summary") };
    let nodes = default_nodes.filter(|v| v.is_array()).cloned()
        .unwrap_or_else(|| serde_json::from_str(&get("default_nodes")).unwrap_or(json!([])));
    let (path, node) = (
        path.map(|p| p.trim().to_string()).unwrap_or_else(|| get("path")),
        node.map(|n| n.trim().to_string()).unwrap_or_else(|| get("node")),
    );
    hive.db.run("insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,?,?,?,?,'active',?) on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,updated=excluded.updated",
        args!(slug, title, summary, nodes.to_string(), path, node, now()));
    hive.bump();
    Ok(hive.db.get("select * from projects where slug=?", args!(slug)).unwrap_or(json!({"slug":slug})))
}

pub fn touch_project(hive: &Hive, slug: &str, nodes: &Value) {
    let slug = slug.trim();
    if slug.is_empty() { return; }
    let ns = if nodes.is_array() { nodes.to_string() } else { "[]".into() };
    hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,'',?,'active',?) on conflict(slug) do update set updated=excluded.updated", args!(slug, slug, ns, now()));
}

pub fn record_project_outcome(hive: &Hive, project: &str, task_id: i64, title: &str, outcome: &str) {
    let slug = project.trim();
    if slug.is_empty() { return; }
    let existing = hive.db.get("select summary from projects where slug=?", args!(slug)).map(|r| s(&r["summary"])).unwrap_or_default();
    let mut parts: Vec<String> = existing.split(" | ").map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect();
    parts.push(format!("#{task_id} {}: {}", short(title.trim(), 60), short(outcome.trim(), 160)));
    if parts.len() > 3 { parts = parts.split_off(parts.len() - 3); }
    hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,?,'[]','active',?) on conflict(slug) do update set summary=excluded.summary,updated=excluded.updated",
        args!(slug, slug, short(&parts.join(" | "), 480), now()));
}

pub fn resolve_project(hive: &Hive, folder: &str, project: &str) -> String {
    let p = project.trim();
    if !p.is_empty() { return p.to_string(); }
    if folder.trim().is_empty() { return String::new(); }
    for row in hive.db.all("select slug, path from projects where path!=''", &[]) {
        if crate::db::folder_matches(folder, &s(&row["path"])) { return s(&row["slug"]); }
    }
    crate::db::infer_project_from_folder(folder)
}

pub fn task_receipt(hive: &Hive, task_id: i64) -> Value {
    let aid = hive.db.get("select agent_id, at, updated, status from tasks where id=?", args!(task_id)).unwrap_or(json!({}));
    let agent_id = aid["agent_id"].as_i64().unwrap_or(0);
    let calls = hive.db.get("select count(*) as total, sum(case when status='failed' then 1 else 0 end) as errors from calls where agent_id=? and ?>0", args!(agent_id, agent_id)).unwrap_or(json!({}));
    let tool_logs = hive.db.get("select count(*) as total from log where task_id=? and who in ('tool-item','command')", args!(task_id)).unwrap_or(json!({}));
    let aprs = hive.db.get("select sum(case when status='used' then 1 else 0 end) as used, sum(case when status='pending' then 1 else 0 end) as pending from approvals where task_id=?", args!(task_id)).unwrap_or(json!({}));
    let checks = hive.db.get("select sum(case when lower(text) like 'pass%' then 1 else 0 end) as passed, sum(case when lower(text) like 'pass%' then 0 else 1 end) as failed from log where task_id=? and who='check'", args!(task_id)).unwrap_or(json!({}));
    let diff_stat = hive.db.get("select text from log where task_id=? and who='diff' order by id desc limit 1", args!(task_id)).map(|r| s(&r["text"])).unwrap_or_default();
    let context_inject = hive.db.get("select text from log where task_id=? and who='context' order by id desc limit 1", args!(task_id))
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
        .unwrap_or(Value::Null);
    let elapsed_s = ((aid["updated"].as_i64().unwrap_or(0) - aid["at"].as_i64().unwrap_or(0)).max(0)) / 1000;
    json!({
        "task_id": task_id,
        "status": s(&aid["status"]),
        "tool_calls": calls["total"].as_i64().unwrap_or(0) + tool_logs["total"].as_i64().unwrap_or(0),
        "tool_errors": calls["errors"].as_i64().unwrap_or(0),
        "approvals_used": aprs["used"].as_i64().unwrap_or(0),
        "approvals_pending": aprs["pending"].as_i64().unwrap_or(0),
        "checks_passed": checks["passed"].as_i64().unwrap_or(0),
        "checks_failed": checks["failed"].as_i64().unwrap_or(0),
        "diff_stat": diff_stat,
        "context_inject": context_inject,
        "elapsed_sec": elapsed_s,
    })
}

pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can delete rules.".into()); }
    hive.db.run("update rules set active=0 where id=?", args!(id));
    crate::db::manager::prune_stale_decisions(hive); hive.bump(); Ok(())
}
pub fn set_page_code(hive: &Hive, rule: i64, css: &str, js: &str) -> Result<String, String> {
    hive.db.get("select id from rules where id=? and active=1 and scope like 'site:%'", args!(rule)).ok_or("give the id of an active site rule (R12 is 12)")?;
    hive.db.run("update rules set code=? where id=?", args!(json!({"css":css,"js":js}).to_string(), rule));
    hive.bump(); Ok("Saved Meta-extension: browsers apply it on that site's next page load.".into())
}

pub fn memory(hive: &Hive, a: &Value) -> Result<Value, String> {
    let act = s(&a["action"]);
    let res = crate::memory::exec(&hive.db, a)?;
    if act.trim() == "ack" && res["acknowledged"].as_u64().unwrap_or(0) > 0 {
        let mut mids: Vec<i64> = a["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if let Some(id) = a["id"].as_i64().filter(|&i| i > 0 && !mids.contains(&i)) { mids.push(id); }
        let (mut tid, mut aid) = (a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0), 0i64);
        if tid > 0 { aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0); }
        else if let Some((rt, ra)) = resolve_active_session_task(hive, &s(&a["_origin_session"])) { tid = rt; aid = ra; }
        let kind = if a["helpful"].as_bool().unwrap_or(true) { "ack" } else { "fail" };
        record_telemetry_event(hive, tid, aid, "memory_ack", kind, &[], &mids, &s(&a["note"]));
    }
    if matches!(act.trim(), "save_profile" | "save_contact" | "save_playbook" | "report_playbook" | "delete" | "ack") { hive.bump(); }
    Ok(res)
}

// Tool payloads (including truncated ones) belong in Activity, never in a task preview.
pub fn summary_text(text: &str) -> &str {
    let text = text.trim();
    if text.split('{').skip(1).any(|rest| rest.trim_start().starts_with('"')) { return ""; }
    text.strip_prefix("[working] ").unwrap_or(text)
}
pub fn report_progress(hive: &Hive, actor: Actor, phase: &str, summary: &str, blocker: &str) -> Result<String, String> {
    let (phase, summary, blocker) = (phase.trim(), summary_text(summary), summary_text(blocker));
    if summary.is_empty() && blocker.is_empty() { return Err("Give a progress summary or blocker.".into()); }
    let line = format!("{}{}{}", if phase.is_empty() { String::new() } else { format!("[{phase}] ") }, short(summary, 300), if blocker.is_empty() { String::new() } else { format!(" | blocker: {}", short(blocker, 200)) });
    if actor.task_id > 0 { hive.db.run("update tasks set progress=?, updated=? where id=?", args!(line.clone(), now(), actor.task_id)); hive.log(actor.agent_id, actor.task_id, 0, "progress", &line); }
    Ok(format!("Progress recorded: {line}"))
}

pub fn inspect(hive: &Hive, kind: &str, id: i64, name: &str) -> Result<Value, String> {
    let t_now = now();
    match kind.trim() {
        "project" => {
            let slug = name.trim();
            if slug.is_empty() {
                return Ok(json!({"projects": list_projects(hive)}));
            }
            Ok(json!({
                "project": hive.db.get("select * from projects where lower(slug)=lower(?)", args!(slug)).unwrap_or(json!({"slug":slug})),
                "tasks": hive.db.all("select id,request_id,title,status,nodes,level,agent_id,depends_on,progress,outcome,why,need,at,updated from tasks where lower(project)=lower(?) order by id desc limit 15", args!(slug)),
                "rules": hive.db.all("select id,text,scope from rules where active=1 and lower(scope)=lower(?) order by id", args!(format!("project:{slug}"))),
            }))
        }
        "task" => {
            let task = hive.db.get("select * from tasks where id=?", args!(id)).ok_or(format!("no task #{id}"))?;
            let worker = task["agent_id"].as_i64().and_then(|aid| hive.db.get("select id,role,kind,name,status,model,effort,task_id,updated from agents where id=?", args!(aid)));
            let log = hive.db.all("select id,at,who,substr(text,1,1200) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 20", args!(id));
            let messages = hive.db.all("select id,at,from_task,to_task,kind,hops,text from messages where from_task=? or to_task=? order by id desc limit 10", args!(id, id));
            let last_at =
                log.first().and_then(|r| r["at"].as_i64()).or_else(|| task["updated"].as_i64()).unwrap_or(0);
            let started_at = task["at"].as_i64().unwrap_or(last_at);
            Ok(
                json!({"task":task,"worker":worker,"elapsed_sec":(t_now-started_at).max(0)/1000,"idle_sec":(t_now-last_at).max(0)/1000,"recent_log":log,"messages":messages,"locks":hive.locks()}),
            )
        }
        "request" => Ok(json!({
            "request": hive.db.get("select * from requests where id=?", args!(id)).ok_or(format!("no request #{id}"))?,
            "tasks": hive.db.all("select id,title,project,status,nodes,progress,outcome,why,need from tasks where request_id=? order by id", args!(id)),
        })),
        "rules" => Ok(
            json!({"rules": if name.trim().is_empty() { hive.db.all("select id,text,scope,quote from rules where active=1 order by id", &[]) }
            else { hive.db.all("select id,text,scope,quote from rules where active=1 and lower(scope) like lower(?) order by id", args!(format!("{}%", name.trim()))) }}),
        ),
        "worker" if id <= 0 => {
            let mut workers = hive.db.all("select a.id,a.role,a.kind,a.name,a.status,a.task_id,a.model,a.effort,t.title,t.project,t.status as task_status,t.progress,t.why,t.need,t.updated as task_updated,l.at as last_at,l.who as last_who,substr(l.text,1,200) as last_text from agents a left join tasks t on t.id=a.task_id left join log l on l.id=(select id from log where task_id=a.task_id and who in ('progress','agent','command','tool-item','needs you','done') order by id desc limit 1) where a.status in ('working','idle') order by a.id desc limit 20", &[]);
            for w in &mut workers {
                let last_at = w["last_at"].as_i64().or_else(|| w["task_updated"].as_i64()).unwrap_or(0);
                w["idle_sec"] = json!((t_now - last_at).max(0) / 1000);
                if !s(&w["last_who"]).is_empty() {
                    w["last_event"] = json!(format!("[{}] {}", s(&w["last_who"]), short(summary_text(&s(&w["last_text"])), 160)));
                }
                if let Some(m) = w.as_object_mut() {
                    m.remove("last_at");
                    m.remove("last_who");
                    m.remove("last_text");
                }
            }
            Ok(json!({"workers": workers, "locks": hive.locks()}))
        }
        "worker" => {
            let w = hive.db.get("select id,role,kind,name,status,task_id,model,effort,updated from agents where id=?", args!(id)).ok_or(format!("no worker #{id}"))?;
            let recent = hive.db.all("select id,at,who,substr(text,1,400) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 10", args!(w["task_id"].as_i64().unwrap_or(0)));
            Ok(json!({"worker": w, "recent_log": recent, "locks": hive.locks()}))
        }
        other => Err(format!("unknown inspect kind '{other}'")),
    }
}

pub fn grant_nodes(hive: &Hive, actor: Actor, task_id: i64, extra: &[String]) -> Result<Vec<String>, String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can grant nodes.".into()); }
    let task = hive.db.get("select nodes from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let (mut nodes, allowed) = (list(&task["nodes"]), hive.kinds());
    for n in extra.iter().map(|x| x.trim()) { if !n.is_empty() && allowed.iter().any(|k| k == n) && !nodes.iter().any(|k| k == n) { nodes.push(n.into()); } }
    hive.db.run("update tasks set nodes=?, updated=? where id=?", args!(json!(nodes).to_string(), now(), task_id));
    hive.bump(); Ok(nodes)
}

fn reset_at(hive: &Hive, a: i64, b: i64) -> i64 {
    hive.db.get("select coalesce(max(at),0) as at from log where task_id in (?,?) and (who='owner' or (who='hive' and text not like 'New task #%'))", args!(a, b))
        .and_then(|r| r["at"].as_i64()).unwrap_or(0)
}

pub fn handoff(hive: &Arc<Hive>, actor: Actor, to_task: i64, kind: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if to_task <= 0 || text.is_empty() || to_task == actor.task_id { return Err("Give a different target task id and handoff text.".into()); }
    let kind = match kind.trim() { "" | "fact" => "fact", "artifact" => "artifact", "lock_release" => "lock_release", "question" => "question", o => return Err(format!("invalid handoff kind '{o}'")) };
    let target = hive.db.get("select id, project, request_id, status, agent_id from tasks where id=?", args!(to_task)).ok_or(format!("no task #{to_task}"))?;
    if !matches!(s(&target["status"]).as_str(), "open" | "queued" | "waiting_on" | "working" | "needs" | "idle") { return Err(format!("task #{to_task} is not active")); }
    if actor.role == Role::Worker && actor.task_id > 0 {
        let hops = hive.db.get("select count(*) as n from messages where at>? and ((from_task=? and to_task=?) or (from_task=? and to_task=?))",
            args!(reset_at(hive, actor.task_id, to_task), actor.task_id, to_task, to_task, actor.task_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if hops >= MAX_HANDOFF_HOPS { return Err(format!("Handoff hop limit ({MAX_HANDOFF_HOPS}) reached; use request_help.")); }
        let hop = hops + 1;
        hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,?,?,?,?)", args!(now(), actor.agent_id, actor.task_id, to_task, kind, hop, text));
        hive.log(0, to_task, 0, "handoff", &format!("#{} -> #{to_task} [{kind} hop {hop}/{MAX_HANDOFF_HOPS}]: {}", actor.task_id, short(text, 400)));
        if target["agent_id"].is_null() { hive.bump(); return Ok(format!("Queued {kind} handoff for task #{to_task}.")); }
        hive.message_task(to_task, 0, &format!("[handoff:{kind} from worker #{}]: {text}", actor.task_id), &format!("worker #{}", actor.task_id))?;
        return Ok(format!("Delivered {kind} handoff to task #{to_task}."));
    }
    hive.message_task(to_task, 0, text, "orchestrator")?;
    Ok(format!("Delivered to task #{to_task}."))
}

pub fn request_help(hive: &Hive, actor: Actor, kind: &str, text: &str, node: &str) -> Result<String, String> {
    request_help_with_preview(hive, actor, kind, text, node, "", "")
}

pub fn request_help_with_preview(hive: &Hive, actor: Actor, kind: &str, text: &str, node: &str, preview: &str, preview_html: &str) -> Result<String, String> {
    let (text, node, preview, preview_html) = (text.trim(), node.trim(), preview.trim(), preview_html.trim());
    if text.is_empty() { return Err("Explain what you need from the orchestrator.".into()); }
    let kind = match kind.trim() {
        "" | "orchestrator" => "orchestrator", "capability" => "capability", "propose_task" => "propose_task", "rescue" => "rescue", "approval" => "approval",
        o => return Err(format!("invalid help kind '{o}'")),
    };
    if kind == "rescue" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let ph = crate::api::hash(&format!("rescue:{}:{}:{text}", app.trim(), url.trim()));
        let row = create_approval(hive, (actor.task_id, actor.agent_id), ("human_rescue", "rescue"), (text, node, &ph), (app, url));
        return Ok(format!("Human rescue popup shown [approval={}]: click it on Mac to jump straight to {} {}. Wait for owner confirmation before retrying.", s(&row["id"]), app.trim(), url.trim()));
    }
    if kind == "approval" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let detail = if !preview.is_empty() {
            short(preview, 6000)
        } else {
            [url.trim(), app.trim()].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string()
        };
        let ph = crate::api::hash(&format!("approval:{}:{}:{text}:{}:{}", app.trim(), url.trim(), short(&detail, 240), short(preview_html, 240)));
        let row = create_approval_with_html(hive, (actor.task_id, actor.agent_id), ("publish_approval", "publish_action"), (text, &detail, &ph), (app, url), preview_html);
        return Ok(format!("Floating approval popup shown [approval={}]: waiting for owner to review the exact rendered preview and approve or ignore before proceeding.", s(&row["id"])));
    }
    if kind == "capability" && node.is_empty() { return Err("Name the needed node kind.".into()); }
    if actor.task_id > 0 && hive.db.get("select count(*) as n from messages where from_task=? and to_task=0 and at>?", args!(actor.task_id, reset_at(hive, actor.task_id, actor.task_id))).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= MAX_HELP_PER_TASK {
        return Err(format!("Orchestrator help limit ({MAX_HELP_PER_TASK}) reached."));
    }
    hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,0,?,1,?)", args!(now(), actor.agent_id, actor.task_id, format!("help:{kind}"), text));
    let prompt = format!("Worker on task #{} ({kind}{}): {text}", actor.task_id, if node.is_empty() { String::new() } else { format!(" '{node}'") });
    let rid = hive.db.run("insert into requests(at,node,agent,text,context) values(?,?,?,?,?)", args!(now(), format!("worker:#{}", actor.task_id), "", prompt, json!({"from_task":actor.task_id,"help_kind":kind,"requested_node":node})));
    hive.log(0, actor.task_id, rid, "worker", &format!("Escalated ({kind}): {}", short(text, 400)));
    hive.bump();
    Ok(format!("Escalated to orchestrator (request #{rid})."))
}

pub fn reinstall(hive: &Hive, actor: Actor, pull: bool) -> Result<crate::vm::Reinstall, String> {
    let repo = hive.repo.as_ref().ok_or("Hive isn't running from a source repo here (set HIVE_REPO).")?;
    if actor.role == Role::Worker && actor.agent_id > 0 { hive.take_lock("repo:hive", actor.agent_id)?; }
    let _guard = hive.reinstall_lock.try_lock().map_err(|_| "A reinstall is already in progress.".to_string())?;
    let mut res = crate::vm::reinstall_build(repo, pull)?;
    if actor.role == Role::Orchestrator {
        hive.pending_restart.store(true, std::sync::atomic::Ordering::SeqCst);
        res.message = res.message.replace("Restarting Hive server.", "Server will restart right after your reply is saved.");
    } else if hive.restart_after_turn() {
        res.message = res.message.replace("Restarting Hive server.", "Server will restart right after the orchestrator's current reply is saved.");
    }
    Ok(res)
}

pub const SESSION_NAME_SQL: &str = "(a.name=?1 or a.name=?2 or (instr(a.name,':')>0 and substr(a.name,instr(a.name,':')+1)=?2))";
pub fn session_args(session: &str) -> (&str, &str) { let raw = session.trim(); (raw, raw.split_once(':').map(|(_, r)| r).unwrap_or(raw)) }
pub fn resolve_session_agent(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select a.id, a.task_id from agents a where a.kind='claude' and {SESSION_NAME_SQL} order by a.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).and_then(|r| Some((r["id"].as_i64()?, r["task_id"].as_i64().unwrap_or(0))))
}
pub fn resolve_active_session_task(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id where {SESSION_NAME_SQL} and t.status in ('working','open','idle') order by t.updated desc, t.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).map(|r| (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0)))
}
pub fn enrich_task_deps(hive: &Hive, row: &mut Value) {
    let deps = hive.task_deps(row);
    if deps.is_empty() {
        row["blocked_by"] = json!([]);
        row["depends_on_ids"] = json!([]);
        row["depends_on_titles"] = json!([]);
        return;
    }
    let titles: Vec<String> = deps.iter().map(|&d| {
        hive.db.get("select title from tasks where id=?", args!(d))
            .map(|r| s(&r["title"]).trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("#{d}"))
    }).collect();
    row["blocked_by"] = json!(hive.unresolved_deps(&deps));
    row["depends_on_ids"] = json!(deps);
    row["depends_on_titles"] = json!(titles);
}
pub fn session_tasks(hive: &Hive, session: &str, open_only: bool) -> Vec<Value> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return vec![]; }
    let filter = if open_only { " and t.status in ('open','working','queued','waiting_on','needs','idle')" } else { "" };
    let sql = format!("select t.id, t.request_id, t.project, t.title, t.quote, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.outcome, coalesce(t.outcome_html,'') as outcome_html, coalesce(t.outcome_diff,'') as outcome_diff, t.why, t.need, coalesce(t.needs_is_error,0) as needs_is_error, t.updated, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(a.name,'') as agent_name, case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view, coalesce(t.view_rev,0) as view_rev, t.nodes, coalesce(t.mode,'worker') as mode from tasks t join agents a on a.id=t.agent_id where coalesce(t.quote,'')!='Imported session' and {SESSION_NAME_SQL}{filter} order by case when t.status in ('done','dropped') then 1 else 0 end asc, t.id desc");
    let mut rows = hive.db.all(&sql, args!(raw, bare));
    for row in &mut rows {
        enrich_task_deps(hive, row);
        let is_err = is_needs_error_row(row);
        row["needs_is_error"] = json!(is_err);
        if s(&row["status"]) == "needs" {
            row["clarify"] = open_clarify_for(hive, row["id"].as_i64().unwrap_or(0));
            if !is_err { row["has_view"] = json!(1); }
        }
    }
    rows
}
pub fn list_sessions(hive: &Hive) -> Vec<Value> {
    hive.db.all("select t.id, t.title, t.project, coalesce(t.mode,'worker') as mode, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.provider, t.updated, a.name as agent_name, a.role as agent_role from tasks t left join agents a on a.id=t.agent_id where t.status in ('working','open','queued','waiting_on','needs','idle') and coalesce(t.quote,'')!='Imported session' order by t.updated desc limit 50", &[])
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

/// Recursively unwraps erroneously double-quoted pure-numeric JSON keys (e.g. `"\"3982\""` -> `"3982"`)
/// emitted by some MCP tool serializers so live Workspace state maps never lose key lookup.
pub fn sanitize_quoted_numeric_keys(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                let unwrapped = k
                    .strip_prefix('"')
                    .and_then(|r| r.strip_suffix('"'))
                    .filter(|inner| !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()));
                if let Some(clean_k) = unwrapped {
                    if map.contains_key(clean_k) {
                        continue;
                    }
                    out.insert(clean_k.to_string(), sanitize_quoted_numeric_keys(val));
                } else {
                    out.insert(k.clone(), sanitize_quoted_numeric_keys(val));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_quoted_numeric_keys).collect()),
        _ => v.clone(),
    }
}

/// RFC 7396 merge-patch in memory so owner edits (`owner_view_state`) always win over stale agent defaults.
fn merge_json_patch(base: &mut Value, overlay: &Value) {
    let Some(ov) = overlay.as_object() else { return; };
    if ov.is_empty() { return; }
    if !base.is_object() { *base = json!({}); }
    let bm = base.as_object_mut().unwrap();
    for (k, v) in ov {
        if v.is_null() {
            bm.remove(k);
        } else if v.is_object() {
            let entry = bm.entry(k.clone()).or_insert_with(|| json!({}));
            if !entry.is_object() { *entry = json!({}); }
            merge_json_patch(entry, v);
        } else {
            bm.insert(k.clone(), v.clone());
        }
    }
}

pub fn rename_task_session(hive: &Hive, task_id: i64, new_title: &str, reason: &str) -> Result<Value, String> {
    let title = short(new_title.trim(), 90);
    if task_id <= 0 || title.is_empty() { return Err("Give a non-empty new session title.".into()); }
    let row = hive.db.get("select id, title, agent_id from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let old = s(&row["title"]);
    hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(title.clone(), task_id));
    let why = reason.trim();
    let msg = if why.is_empty() {
        format!("Renamed session: \"{old}\" → \"{title}\"")
    } else {
        format!("Renamed session: \"{old}\" → \"{title}\" ({})", short(why, 180))
    };
    hive.log(row["agent_id"].as_i64().unwrap_or(0), task_id, 0, "hive", &msg);
    hive.bump();
    Ok(json!({"ok": true, "task_id": task_id, "previous_title": old, "title": title}))
}

pub fn refine_initial_session_title(hive: &Hive, task_id: i64, candidate: &str) -> bool {
    let raw = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = short(raw.trim().trim_matches(['"', '\'', '.', '!', '?']), 72);
    if task_id <= 0 || clean.chars().count() < 3 { return false; }
    let low = clean.to_ascii_lowercase();
    if ["i need to", "just for ", "can you ", "could you ", "also ", "life coach lookup:"]
        .iter().any(|p| low.starts_with(p)) { return false; }
    let Some(row) = hive.db.get("select title, coalesce(title_refined,0) as title_refined from tasks where id=?", args!(task_id)) else { return false };
    if row["title_refined"].as_i64().unwrap_or(0) != 0 { return false; }
    let old = s(&row["title"]);
    if old.eq_ignore_ascii_case(&clean) {
        hive.db.run("update tasks set title_refined=1 where id=?", args!(task_id));
        return false;
    }
    hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(clean, task_id));
    hive.bump();
    true
}

pub fn attach_task_workspace(
    hive: &Hive, task_id: i64, path: &str, title: &str, slug: &str, node: &str, summary: &str,
) -> Result<Value, String> {
    let path = path.trim().trim_end_matches('/');
    if task_id <= 0 || path.is_empty() { return Err("Give a valid task and non-empty workspace folder path.".into()); }
    let row = hive.db.get("select id, request_id, agent_id, project from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_slug = if !slug.trim().is_empty() { slug.trim().to_string() } else {
        let resolved = resolve_project(hive, path, "");
        if !resolved.is_empty() { resolved } else {
            path.rsplit('/').next().unwrap_or("project").to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
        }
    };
    let clean_slug = if raw_slug.is_empty() { format!("project-{task_id}") } else { short(&raw_slug, 64) };
    let clean_title = if !title.trim().is_empty() { short(title.trim(), 80) } else { path.rsplit('/').next().filter(|p| !p.is_empty()).unwrap_or(&clean_slug).to_string() };
    let clean_node = node.trim();
    let existing_path = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(clean_slug.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    let effective_path = if path.starts_with("/opt/") && existing_path.starts_with("/Users/") { existing_path.as_str() } else { path };
    let default_nodes = (!clean_node.is_empty()).then(|| json!([clean_node]));
    let proj = upsert_project_full(hive, Actor::orchestrator(), &clean_slug, &clean_title, summary, default_nodes.as_ref(), (Some(effective_path), (!clean_node.is_empty()).then_some(clean_node)))?;
    let aid = row["agent_id"].as_i64().unwrap_or(0);
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? or id=?", args!(clean_slug.clone(), aid, task_id)); }
    else { hive.db.run("update tasks set project=? where id=?", args!(clean_slug.clone(), task_id)); }
    let req_ids: Vec<i64> = if aid > 0 {
        hive.db.all("select distinct request_id from tasks where (agent_id=? or id=?) and request_id>0", args!(aid, task_id)).into_iter().filter_map(|r| r["request_id"].as_i64()).collect()
    } else { row["request_id"].as_i64().filter(|&n| n > 0).into_iter().collect() };
    for rid in req_ids {
        if let Some(req_row) = hive.db.get("select context from requests where id=?", args!(rid)) {
            let mut ctx: Value = serde_json::from_str(&s(&req_row["context"])).unwrap_or_else(|_| json!({}));
            if !ctx.is_object() { ctx = json!({}); }
            if let Some(m) = ctx.as_object_mut() { m.insert("folder".into(), json!(effective_path)); m.insert("project".into(), json!(clean_slug)); }
            hive.db.run("update requests set context=? where id=?", args!(ctx.to_string(), rid));
        }
    }
    hive.log(aid, task_id, 0, "hive", &format!("Attached project workspace: {clean_title} ({effective_path})"));
    hive.bump();
    Ok(json!({"ok": true, "task_id": task_id, "project": clean_slug, "title": s(&proj["title"]), "path": effective_path, "node": s(&proj["node"])}))
}
pub fn sync_external_folder(hive: &Hive, task_id: i64, req_id: i64) {
    let Some(row) = hive.db.get("select agent_id, project, mode from tasks where id=?", args!(task_id)) else { return };
    let (aid, proj) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["project"]).trim().to_string());
    if s(&row["mode"]) != "external" || proj.is_empty() { return; }
    let folder = hive.db.get("select context from requests where id=?", args!(req_id)).and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).map(|c| s(&c["folder"]).trim().trim_end_matches('/').to_string()).unwrap_or_default();
    if folder.is_empty() { return; }
    let cur_p = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    if cur_p.is_empty() || (folder.starts_with("/Users/") && cur_p.starts_with("/opt/")) { let _ = upsert_project_full(hive, Actor::orchestrator(), &proj, "", "", None, (Some(&folder), None)); }
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? and project!=?", args!(proj, aid, proj)); }
}

pub fn validate_task_view(html: &str) -> Result<(), String> { crate::db::view_guard::validate_task_view(html) }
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
    hive.db.run("update tasks set view_html=?, view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(html, ts, task_id));
    if let Some(row) = hive.db.get("select agent_id, view_state, coalesce(owner_view_state,'{}') as owner_view_state, coalesce(view_rev,1) as view_rev from tasks where id=?", args!(task_id)) {
        let aid = row["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 { hive.db.run("update tasks set view_html=?, view_state=?, owner_view_state=?, view_rev=?, updated=? where agent_id=? and id!=? and status in ('open','working','queued','waiting_on','needs','idle')", args!(html, s(&row["view_state"]), s(&row["owner_view_state"]), row["view_rev"].as_i64().unwrap_or(1), ts, aid, task_id)); }
    }
    hive.bump();
    Ok(if html.trim().is_empty() { format!("Cleared HTML Workspace for task #{task_id}.") } else { format!("Updated live HTML dashboard for task #{task_id} (/api/tasks/{task_id}/view).") })
}

/// What the person has set in a task view's controls, after laying `patch` (if any) over it. The merge is one
/// atomic step in SQLite (RFC 7396: null removes a key, nested objects merge), so quick successive saves never
/// lose each other. Owner edits are mirrored into `owner_view_state` so future agent HTML refreshes can never
/// overwrite or wipe what the owner wrote. Saving never wakes the agent.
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

/// The steer an agent gets when the owner works a live view's controls: the exact action, then the view's current state.
pub fn action_text(view: &str, action: &Value, state: &Value) -> String {
    let mut action = action.clone();
    if let Some(a) = action.as_object_mut() { a.remove("state"); }
    let ask = s(&action["prompt"]);
    let lead = if ask.trim().is_empty() {
        format!("The owner used a control in {view}. Do exactly this with the underlying command or code, using these values, then refresh the view if anything changed.")
    } else {
        format!("The owner pointed at `{}` in {view} and said: \"{}\". Make that change (or answer it), then refresh the view.", s(&action["selector"]), ask.trim())
    };
    format!("{lead}\nAction: {action}\nView state: {}", short(&state.to_string(), 6000))
}

/// Put an installed interface on a task as its live view with this task's own state, instead of writing the HTML again.
pub fn use_interface(hive: &Hive, task_id: i64, slug: &str, state: &Value) -> Result<String, String> {
    let slug = clean_slug(slug)?;
    let app = hive.db.get("select html from apps where slug=?", args!(slug.clone()))
        .ok_or(format!("Interface '{slug}' isn't installed. Find it with search_addons, then install it with install_addon."))?;
    if state.as_object().is_some_and(|m| !m.is_empty()) {
        hive.db.run("update tasks set owner_view_state='{}' where id=?", args!(task_id));
    }
    set_task_view(hive, task_id, &s(&app["html"]), state)?;
    Ok(format!("Task #{task_id} now shows the '{slug}' interface (/api/tasks/{task_id}/view); its controls report back through window.hive.action."))
}

fn clean_ident(raw: &str, extra: &str, err: &str) -> Result<String, String> {
    let v: String = raw.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || extra.contains(c) { c } else { '-' })
        .collect();
    let v = v.trim_matches('-').to_string();
    if v.is_empty() || v.len() > 64 { Err(err.into()) } else { Ok(v) }
}

fn clean_slug(raw: &str) -> Result<String, String> {
    clean_ident(raw, "", "Give a short app slug (1-64 letters, digits, or dashes).")
}

const META: [&str; 10] = ["kind", "category", "tags", "oss_engines", "votes", "author", "repo_url", "tweakable", "preview_url", "how_to_use"];

/// Marketplace metadata of an interface or add-on: what `item` states wins over what is already `known`;
/// anything unstated is an add-on the owner's agent may tweak.
fn addon_meta(item: &Value, known: &Value) -> serde_json::Map<String, Value> {
    META.iter()
        .filter_map(|&k| {
            let default = match k { "kind" => Some(json!("addon")), "tweakable" => Some(json!(true)), _ => None };
            Some((k.to_string(), [&item[k], &known[k]].into_iter().find(|v| !v.is_null()).cloned().or(default)?))
        })
        .collect()
}

/// A stored app as clients and bundles see it: its metadata sits beside its title, like a marketplace entry's.
fn app_row(mut row: Value) -> Value {
    let known = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
    if let Some(r) = row.as_object_mut() {
        r.remove("meta");
        r.extend(addon_meta(&Value::Null, &known));
    }
    row
}

/// Save a mini-app or interface from `{slug, title, description, html}` plus any marketplace metadata;
/// updating an existing app preserves omitted HTML, title, description, and unstated metadata.
pub fn save_app(hive: &Hive, app: &Value) -> Result<Value, String> {
    let slug = clean_slug(&s(&app["slug"]))?;
    let existing = hive.db.get("select title,description,html,meta from apps where slug=?", args!(slug.clone()));
    let html = match app.get("html") {
        None | Some(Value::Null) => existing.as_ref().map(|r| s(&r["html"])).unwrap_or_default(),
        Some(_) => s(&app["html"]),
    };
    if html.trim().is_empty() || html.len() > 1024 * 1024 {
        return Err("Give non-empty app HTML under 1 MB.".into());
    }
    let title = Some(s(&app["title"])).filter(|t| !t.trim().is_empty())
        .or_else(|| existing.as_ref().map(|r| s(&r["title"])).filter(|t| !t.trim().is_empty()))
        .unwrap_or_else(|| slug.clone());
    let desc = match app.get("description") {
        Some(Value::String(d)) => d.trim().to_string(),
        _ => existing.as_ref().map(|r| s(&r["description"])).unwrap_or_default(),
    };
    let known = existing.as_ref().and_then(|r| serde_json::from_str(&s(&r["meta"])).ok()).unwrap_or(Value::Null);
    hive.db.run(
        "insert into apps(slug,title,description,html,meta,updated) values(?,?,?,?,?,?) on conflict(slug) do update set title=excluded.title,description=excluded.description,html=excluded.html,meta=excluded.meta,updated=excluded.updated",
        args!(slug.clone(), title.trim(), desc, html, Value::Object(addon_meta(app, &known)).to_string(), now()),
    );
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

/// Update only title, description, and marketplace metadata of an existing local app without touching its HTML or state.
pub fn update_app_meta(hive: &Hive, slug_raw: &str, patch: &Value) -> Result<Value, String> {
    let slug = clean_slug(slug_raw)?;
    let existing = hive.db.get("select title,description,meta from apps where slug=?", args!(slug.clone()))
        .ok_or_else(|| format!("no app '{slug}'"))?;
    let title = Some(s(&patch["title"])).filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| s(&existing["title"]));
    let desc = match patch.get("description") {
        Some(Value::String(d)) => d.trim().to_string(),
        _ => s(&existing["description"]),
    };
    let known = serde_json::from_str(&s(&existing["meta"])).unwrap_or(Value::Null);
    let meta = Value::Object(addon_meta(patch, &known)).to_string();
    hive.db.run(
        "update apps set title=?, description=?, meta=?, updated=? where slug=?",
        args!(title.trim(), desc, meta, now(), slug.clone()),
    );
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

pub fn list_apps(hive: &Hive) -> Vec<Value> {
    hive.db.all("select slug,title,description,version,updated,meta from apps where coalesce(case when json_valid(meta) then json_extract(meta,'$.kind') else '' end,'')!='system' and slug!='parakeet-voice' order by updated desc limit 100", &[]).into_iter().map(app_row).collect()
}

pub fn update_app_state(hive: &Hive, slug: &str, patch: &Value) -> Result<Value, String> {
    let slug = clean_slug(slug)?;
    let row = if patch.is_null() {
        hive.db.get("select state_json, version from apps where slug=?", args!(slug.clone()))
    } else {
        hive.db.get("update apps set state_json=json_patch(state_json, ?), version=version+1, updated=? where slug=? returning state_json, version", args!(patch.to_string(), now(), slug.clone()))
    };
    let row = row.ok_or(format!("no app '{slug}'"))?;
    hive.bump();
    Ok(json!({"version": row["version"], "state": serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}))}))
}

pub fn export_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
    let slug = clean_slug(slug)?;
    let mut app = hive.db.get("select slug,title,description,html,state_json,meta from apps where slug=?", args!(slug.clone())).map(app_row).ok_or(format!("no app '{slug}'"))?;
    let (html, mut redacted) = scrub_pii_counted(&s(&app["html"]));
    let (title, nt) = scrub_pii_counted(&s(&app["title"]));
    let (desc, nd) = scrub_pii_counted(&s(&app["description"]));
    redacted += nt + nd;
    let raw_st = serde_json::from_str::<Value>(&s(&app["state_json"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_st, &mut redacted);
    if let Some(m) = app.as_object_mut() {
        m.remove("state_json");
        m.insert("html".into(), json!(html.clone()));
        m.insert("title".into(), json!(title));
        m.insert("description".into(), json!(desc));
    }
    let rules = hive.db.all("select text,scope,code,coalesce(check_cmd,'') as check_cmd from rules where active=1 and lower(scope)=lower(?)", args!(format!("project:{slug}")));
    Ok(json!({"format": "hive-addon-v1", "permissions": [], "sha256": crate::api::hash(&html), "redacted_count": redacted, "demo_state": demo_state, "app": app, "rules": rules}))
}

pub fn publish_sanitized_workspace(hive: &Hive, task_id: i64, title: &str, description: &str) -> Result<Value, String> {
    let row = hive.db.get("select title, view_html, view_state from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_html = s(&row["view_html"]);
    if raw_html.trim().is_empty() { return Err(format!("Task #{task_id} has no HTML workspace to publish.")); }
    let (sanitized_html, mut redacted) = scrub_pii_counted(&raw_html);
    let raw_title = if !title.trim().is_empty() { title.trim().to_string() } else { let t = s(&row["title"]); if t.trim().is_empty() { format!("Workspace {task_id}") } else { t } };
    let raw_desc = if !description.trim().is_empty() { description.trim().to_string() } else { "Reusable interactive Hive interface (PII-stripped).".into() };
    let (clean_title, nt) = scrub_pii_counted(&raw_title);
    let (clean_desc, nd) = scrub_pii_counted(&raw_desc);
    redacted += nt + nd;
    let raw_state = serde_json::from_str::<Value>(&s(&row["view_state"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_state, &mut redacted);
    let slug_src: String = clean_title.split_whitespace().filter(|w| !w.starts_with("[redacted-")).collect::<Vec<_>>().join(" ");
    let slug = clean_slug(&slug_src).unwrap_or_else(|_| format!("workspace-{task_id}"));
    save_app(hive, &json!({"slug": slug, "title": clean_title, "description": clean_desc, "kind": "interface", "tweakable": true, "html": sanitized_html}))?;
    hive.db.run("update apps set state_json=? where slug=?", args!(demo_state.to_string(), slug.clone()));
    let mut bundle = export_addon(hive, &slug)?;
    bundle["redacted_count"] = json!(redacted);
    bundle["demo_state"] = demo_state.clone();
    let dir = if cfg!(test) { hive.state.join("addons").join(&slug) } else { std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/hive/addons").join(&slug)).unwrap_or_else(|| hive.state.join("addons").join(&slug)) };
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join("index.html"), &sanitized_html);
        let _ = std::fs::write(dir.join("addon.json"), serde_json::to_string_pretty(&bundle).unwrap_or_else(|_| bundle.to_string()));
    }
    Ok(json!({"ok": true, "slug": slug, "title": clean_title, "description": clean_desc, "sanitized_html": sanitized_html, "demo_state": demo_state, "redacted_count": redacted, "bundle": bundle, "path": dir.to_string_lossy()}))
}

pub fn import_addon(hive: &Hive, bundle: &Value) -> Result<Value, String> {
    let app = &bundle["app"];
    let html = s(&app["html"]);
    let want_hash = s(&bundle["sha256"]);
    if !want_hash.is_empty() && crate::api::hash(&html) != want_hash.trim().to_ascii_lowercase() {
        return Err("Add-on SHA-256 integrity check failed; refused to install.".into());
    }
    let saved = save_app(hive, app)?;
    let mut added_rules = 0;
    for r in bundle["rules"].as_array().into_iter().flatten() {
        let text = s(&r["text"]);
        if !text.trim().is_empty() {
            if let Ok(rid) = add_rule(hive, &text, "Imported Hive add-on", &s(&r["scope"])) {
                set_rule_meta(hive, rid, &s(&r["check_cmd"]), &r["when"]);
                added_rules += 1;
            }
        }
    }
    Ok(json!({"app": saved, "rules_added": added_rules, "permissions": bundle["permissions"]}))
}

/// Federated marketplace registry URLs: comma-separated `HIVE_MARKETPLACE_URL` entries plus the owner's configured
/// Cloudflare Edge Marketplace (`<worker_url>/api/marketplace/index.json`). Zero hardcoded club GitHub hosting.
pub fn marketplace_urls(hive: &Hive) -> Vec<String> {
    crate::db::builtin_apps::marketplace_urls_from(hive, std::env::var("HIVE_MARKETPLACE_URL").ok().as_deref())
}
/// Search configured federated Marketplace registries and local core add-ons in `addons/` (see `rank_addons` for order).
pub fn search_addons(hive: &Hive, query: &str) -> Value {
    let (registries, items) = crate::db::builtin_apps::search_registries(hive, query);
    json!({"registry": registries.first().cloned().unwrap_or_default(), "registries": registries, "addons": rank_addons(items, query)})
}
/// Build a human-readable approval preview for publishing a sanitized local app bundle to Cloudflare Edge Marketplace.
pub fn publish_addon_preview(hive: &Hive, slug_raw: &str) -> Result<(String, String, String), String> {
    let bundle = export_addon(hive, slug_raw)?;
    let app = &bundle["app"];
    let slug = s(&app["slug"]);
    let cfg = crate::edge::load_config(&hive.db);
    let endpoint = if cfg.worker_url.is_empty() { "(Cloudflare Edge Worker URL not configured)".into() } else { format!("{}/api/marketplace/publish", cfg.worker_url) };
    let target_url = if cfg.worker_url.is_empty() { String::new() } else { format!("{}/api/marketplace/bundles/{slug}", cfg.worker_url) };
    let mut lines = vec![
        format!("Registry: {endpoint}"),
        format!("Slug: {slug}"),
        format!("Title: {}", s(&app["title"])),
        format!("Kind: {} · Category: {}", s(&app["kind"]), s(&app["category"])),
    ];
    for (lbl, k) in [("Author", "author"), ("Repo URL", "repo_url"), ("Preview URL", "preview_url"), ("Description", "description")] {
        let v = s(&app[k]);
        if !v.trim().is_empty() { lines.push(format!("{lbl}: {}", v.trim())); }
    }
    let tags: Vec<&str> = app["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !tags.is_empty() { lines.push(format!("Tags: {}", tags.join(", "))); }
    let html_len = s(&app["html"]).len();
    let sha = s(&bundle["sha256"]);
    let redacted = bundle["redacted_count"].as_u64().unwrap_or(0);
    lines.push(format!("Bundle: {html_len} bytes HTML · SHA-256 {} · {redacted} PII item(s) scrubbed (private app state & personal project rules excluded)", short(&sha, 16)));
    Ok((lines.join("\n"), "Hive Marketplace".into(), target_url))
}

fn marketplace_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Export a sanitized PII-free bundle via `export_addon` (excluding private app state and personal project rules)
/// and publish it to the owner's Cloudflare Edge Marketplace.
pub fn publish_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
    let mut bundle = export_addon(hive, slug)?;
    if let Some(m) = bundle.as_object_mut() {
        m.remove("demo_state");
        m.insert("rules".into(), json!([]));
    }
    let out = crate::db::builtin_apps::post_marketplace_publish(hive, &bundle)?;
    marketplace_cache().lock().unwrap().clear();
    Ok(out)
}

/// Collective wisdom first: entries whose name, tags, category or engines match the query outrank a mention in the
/// description, and community votes order the rest. Each entry comes back with its full metadata.
pub fn rank_addons(items: Vec<Value>, query: &str) -> Vec<Value> {
    let terms: Vec<String> = query.to_ascii_lowercase().split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_string())
        .filter(|t| !t.is_empty()).collect();
    let text = |it: &Value, keys: &[&str]| keys.iter().map(|k| it[*k].to_string()).collect::<String>().to_ascii_lowercase();
    let mut ranked: Vec<(i64, i64, Value)> = items
        .into_iter()
        .filter_map(|mut it| {
            if s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
            let (name, rest) = (text(&it, &["slug", "title", "tags", "category", "oss_engines"]), text(&it, &["description", "author"]));
            let hits: i64 = terms.iter().map(|t| if name.contains(t) { 3 } else { rest.contains(t) as i64 }).sum();
            let meta = addon_meta(&it, &Value::Null);
            it.as_object_mut()?.extend(meta);
            (terms.is_empty() || hits > 0).then(|| (hits, it["votes"].as_i64().unwrap_or(0), it))
        })
        .collect();
    ranked.sort_by_key(|(hits, votes, _)| std::cmp::Reverse((*hits, *votes)));
    ranked.into_iter().map(|r| r.2).collect()
}

fn cached_marketplace_index(hive: &Hive) -> Vec<Value> {
    use std::time::{Duration, Instant};
    let regs = marketplace_urls(hive);
    let mut out = if regs.is_empty() { Vec::new() } else {
        let (key, cache) = (regs.join("|"), marketplace_cache());
        let cached = cache.lock().unwrap().get(&key).and_then(|(at, ok, v)| (at.elapsed() < Duration::from_secs(if *ok { 60 } else { 15 })).then(|| v.clone()));
        if let Some(v) = cached { v } else {
            let (mut fetched, mut seen, mut any_ok) = (Vec::new(), HashSet::new(), false);
            for reg_url in &regs {
                if let Some(v) = ureq::get(reg_url).timeout(Duration::from_millis(1200)).call().ok().and_then(|r| r.into_string().ok()).and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                    any_ok = true;
                    for mut it in v["addons"].as_array().cloned().or_else(|| v.as_array().cloned()).unwrap_or_default() {
                        let slug = s(&it["slug"]).trim().to_ascii_lowercase();
                        if slug.is_empty() || !seen.insert(slug) { continue; }
                        if let Some(u) = it["url"].as_str().filter(|x| !x.trim().is_empty()) { it["url"] = json!(crate::db::builtin_apps::resolve_registry_url(reg_url, u)); }
                        if s(&it["registry"]).is_empty() { it["registry"] = json!(reg_url); }
                        fetched.push(it);
                    }
                }
            }
            let mut g = cache.lock().unwrap();
            let final_v = if any_ok || !g.contains_key(&key) { fetched } else { g.get(&key).map(|e| e.2.clone()).unwrap_or_default() };
            g.insert(key, (Instant::now(), any_ok, final_v.clone()));
            final_v
        }
    };
    let mut seen: HashSet<String> = out.iter().map(|it| s(&it["slug"]).trim().to_ascii_lowercase()).collect();
    for b in crate::db::builtin_apps::discover_catalog(hive.repo.as_deref()) { let slug = s(&b["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { out.push(b); } }
    out
}

/// Fast, principled Marketplace discovery helper for `add_tasks`: extracts salient domain terms,
/// matches installed apps and the cached/live Marketplace index, and returns at most 2 high-precision hints.
pub fn suggest_matching_addons(hive: &Hive, texts: &[String]) -> Vec<String> {
    const STOP: &[&str] = &["the","and","for","with","this","that","from","into","have","your","need","want","make","build","create","fix","bug","error","test","tests","add","update","edit","file","files","code","change","check","run","use","using","help","please","just","like","can","you","our","all","new","get","set","let","put","show","open","work","task","app","tool","rust","python","swift","script","compiler","parser","function","module","server","client","api","json","html","css","repo","git","branch","commit","push","pull","merge","issue","line","lines","log","logs","data","type","value","name","list","item","items","mode","view","page","panel","button","click","bar","tab","window","user","owner","agent","hive","local","remote","about","also","then","when","what","how","why","should","would","could","before","after","more","some","only","very","still","already","prompt"];
    let tok = |raw: &str| -> Vec<String> { raw.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 3).map(String::from).collect() };
    fn sing(w: &str) -> &str { if w.len() >= 5 && !w.ends_with("ss") { w.strip_suffix('s').unwrap_or(w) } else { w } }
    let hit = |q: &str, c: &str| q == c || sing(q) == sing(c) || (q.len() >= 6 && c.len() >= 6 && q.as_bytes()[..6] == c.as_bytes()[..6]);
    let mut q_terms = Vec::new();
    for t in texts { for w in tok(t) { if !STOP.contains(&w.as_str()) && !q_terms.contains(&w) { q_terms.push(w); } } }
    if q_terms.is_empty() { return Vec::new(); }
    let installed = list_apps(hive);
    let inst_slugs: HashSet<String> = installed.iter().map(|a| s(&a["slug"]).trim().to_ascii_lowercase()).collect();
    let (mut cands, mut seen) = (installed, inst_slugs.clone());
    for it in cached_marketplace_index(hive) { let slug = s(&it["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { cands.push(it); } }
    let mut scored: Vec<(i64, usize, i64, bool, String, String)> = cands.into_iter().filter_map(|it| {
        let slug = s(&it["slug"]).trim().to_string();
        if slug.is_empty() || slug == "parakeet-voice" || s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
        let title = { let t = s(&it["title"]).trim().to_string(); if t.is_empty() { slug.clone() } else { t } };
        let (st_t, tg_t, ds_t) = (tok(&format!("{slug} {title}")), tok(&format!("{} {} {}", it["tags"], s(&it["category"]), it["oss_engines"])), tok(&s(&it["description"])));
        let (mut st_h, mut tg_h, mut ds_h) = (0usize, 0usize, 0usize);
        for q in &q_terms { if st_t.iter().any(|c| hit(q, c)) { st_h += 1; } else if tg_t.iter().any(|c| hit(q, c)) { tg_h += 1; } else if ds_t.iter().any(|c| hit(q, c)) { ds_h += 1; } }
        let (hi_h, score) = (st_h + tg_h, (st_h * 4 + tg_h * 3 + ds_h) as i64);
        (hi_h >= 2 || (st_h >= 1 && score >= 6)).then(|| (score, hi_h, it["votes"].as_i64().unwrap_or(0), inst_slugs.contains(&slug.to_ascii_lowercase()), slug, title))
    }).collect();
    scored.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    scored.into_iter().take(2).map(|(_, _, _, is_inst, slug, title)| if is_inst {
        format!("Matching installed Hive interface: `{slug}` ({title}) — reuse via ui(action=\"use_interface\", slug=\"{slug}\", state=...) instead of hand-coding a custom UI.")
    } else {
        format!("Matching Marketplace Discover add-on: `{slug}` ({title}) — install via ui(action=\"install_addon\", slug=\"{slug}\") then mount with ui(action=\"use_interface\", slug=\"{slug}\", state=...) instead of hand-coding a custom UI.")
    }).collect()
}

fn parakeet_html() -> &'static str {
    concat!(
        r#"<!doctype html><meta charset=utf-8><style>body{margin:0;padding:24px;background:#0e0f12;color:#f3f4f6;font:14px/1.55 Inter,system-ui,sans-serif;max-width:640px}.card{background:#17191e;border:1px solid #252830;border-radius:14px;padding:16px;margin-bottom:12px}label.opt{display:flex;gap:10px;padding:8px;border-radius:8px;cursor:pointer}input{accent-color:#5b9bf8}button{background:#5b9bf8;color:#07101e;border:0;border-radius:999px;padding:8px 16px;font:600 13px Inter,sans-serif;cursor:pointer}.badge{padding:3px 10px;border-radius:999px;font-size:12px;background:#1f2229;color:#9ca3af}.ok{background:#17251b;color:#8fc79a}</style>"#,
        r#"<h2>Voice Dictation — NVIDIA Parakeet</h2><div class=card><b>Where should voice run?</b><label class=opt><input type=radio name=run_on value=auto><b>Automatic</b></label><label class=opt><input type=radio name=run_on value=vm><b>Hive Server</b></label><label class=opt><input type=radio name=run_on value=local><b>This Computer</b></label><label class=opt><input type=radio name=run_on value=mobile><b>Phone First</b></label></div><div class=card><label class=opt><input type=checkbox id=auto_paste><b>Paste automatically</b></label><label class=opt><input type=checkbox id=copy_clipboard><b>Keep copy on clipboard</b></label></div><div class=card><span id=vm-badge class=badge>Checking…</span> <button id=install-vm>Turn on Server Voice</button><div id=msg style=margin-top:8px;color:#5b9bf8></div></div>"#,
        r#"<script>const $=s=>document.querySelector(s),msg=t=>$('#msg').textContent=t;async function load(){const r=await fetch('/api/voice/status').then(x=>x.json()),st=r.settings||{},rad=$(`input[name=run_on][value="${st.run_on||'auto'}"]`);if(rad)rad.checked=true;$('#auto_paste').checked=st.auto_paste!==false;$('#copy_clipboard').checked=st.copy_clipboard!==false;$('#vm-badge').textContent=r.vm_installed?'Ready':'Not set up yet';$('#vm-badge').className='badge'+(r.vm_installed?' ok':'');$('#install-vm').textContent=r.vm_installed?'Reinstall Server Voice':'Turn on Server Voice';}async function save(){await fetch('/api/voice/settings',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({run_on:$('input[name=run_on]:checked')?.value||'auto',auto_paste:$('#auto_paste').checked,copy_clipboard:$('#copy_clipboard').checked,model:'parakeet-tdt-0.6b-v3-int8'})});msg('Saved.');}document.querySelectorAll('input').forEach(el=>el.onchange=save);$('#install-vm').onclick=async e=>{e.target.disabled=true;msg('Installing…');try{const r=await fetch('/api/voice/install',{method:'POST',headers:{'content-type':'application/json'},body:'{}'}).then(async x=>({ok:x.ok,j:await x.json().catch(()=>({}))}));msg(r.ok?'Ready!':(r.j.error||'Failed.'));await load();}finally{e.target.disabled=false;}};load();</script>"#
    )
}
fn save_parakeet(hive: &Hive) -> Result<Value, String> {
    save_app(hive, &json!({"slug": "parakeet-voice", "kind": "system", "title": "NVIDIA Parakeet TDT 0.6B v3 (Local Voice)", "description": "On-device INT8 ONNX speech-to-text (~640 MB) for composer, fn+Shift bar, mobile & fn-key dictation.", "html": parakeet_html()}))
}
pub fn voice_settings(hive: &Hive) -> Value {
    let mut st = hive.db.get("select state_json from apps where slug='parakeet-voice'", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["state_json"])).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let o = st.as_object_mut().unwrap();
    for (k, v) in [("run_on", json!("auto")), ("model", json!(hive_protocol::addon::PARAKEET_DIR)), ("auto_paste", json!(true)), ("copy_clipboard", json!(true))] { o.entry(k).or_insert(v); }
    st
}
pub fn save_voice_settings(hive: &Hive, patch: &Value) -> Result<Value, String> {
    if hive.db.get("select slug from apps where slug='parakeet-voice'", &[]).is_none() { save_parakeet(hive)?; }
    let mut cur = voice_settings(hive);
    if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
        if let Some(v) = src.get("run_on").and_then(Value::as_str).filter(|x| matches!(*x, "auto" | "local" | "vm" | "mobile")) { dst.insert("run_on".into(), json!(v)); }
        if let Some(v) = src.get("model").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) { dst.insert("model".into(), json!(v.trim())); }
        for k in ["auto_paste", "copy_clipboard"] { if let Some(b) = src.get(k).and_then(Value::as_bool) { dst.insert(k.into(), json!(b)); } }
    }
    let _ = update_app_state(hive, "parakeet-voice", &cur)?;
    Ok(voice_status(hive))
}
fn parakeet_addon_status() -> Value { serde_json::from_str(&hive_protocol::addon::status_json("parakeet-voice")).unwrap_or_else(|_| json!({})) }
fn vm_stt_cmd(hive: &Hive) -> Option<std::path::PathBuf> {
    let st = parakeet_addon_status();
    if st["installed"].as_bool().unwrap_or(false) { return Some(std::path::PathBuf::from(s(&st["cmd"]))); }
    let legacy = hive.state.join("addons/parakeet-voice/stt-cmd");
    legacy.exists().then_some(legacy)
}
pub fn voice_status(hive: &Hive) -> Value {
    let st = parakeet_addon_status();
    json!({"slug": "parakeet-voice", "model": st["model"], "size_mb": st["size_mb"], "vm_installed": st["installed"].as_bool().unwrap_or(false) || hive.state.join("addons/parakeet-voice/stt-cmd").exists(), "settings": voice_settings(hive)})
}
pub fn install_vm_parakeet(hive: &Hive) -> Result<Value, String> { let message = hive_protocol::addon::install("parakeet-voice")?; let _ = save_parakeet(hive); Ok(json!({"ok": true, "message": message, "status": voice_status(hive)})) }
pub fn transcribe_voice(hive: &Hive, wav: &[u8]) -> Result<Value, String> {
    if wav.len() < 44 || wav.len() > 25 * 1024 * 1024 { return Err("Send a 16 kHz WAV recording under 25 MB.".into()); }
    let cmd = vm_stt_cmd(hive).ok_or("Voice isn't set up on your Hive server yet — tap Turn on Voice to set it up automatically.")?;
    let tmp = std::env::temp_dir().join(format!("hive-voice-{}-{}.wav", std::process::id(), now()));
    std::fs::write(&tmp, wav).map_err(|e| format!("write temp wav: {e}"))?;
    let out = std::process::Command::new(&cmd).arg(&tmp).output();
    let _ = std::fs::remove_file(&tmp);
    let out = out.map_err(|e| format!("run stt-cmd: {e}"))?;
    if !out.status.success() { return Err(format!("Parakeet transcription failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    Ok(json!({"text": String::from_utf8_lossy(&out.stdout).trim(), "engine": hive_protocol::addon::PARAKEET_DIR}))
}

fn tts_addon_status() -> Value { serde_json::from_str(&hive_protocol::addon::status_json("kokoro-tts")).unwrap_or_else(|_| json!({})) }
fn vm_tts_cmd(hive: &Hive) -> Option<std::path::PathBuf> {
    let st = tts_addon_status();
    if st["installed"].as_bool().unwrap_or(false) { return Some(std::path::PathBuf::from(s(&st["cmd"]))); }
    let legacy = hive.state.join("addons/kokoro-tts/tts-cmd");
    legacy.exists().then_some(legacy)
}
pub fn tts_settings(hive: &Hive) -> Value {
    let mut st = hive.db.get("select state_json from apps where slug='kokoro-tts'", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["state_json"])).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let o = st.as_object_mut().unwrap();
    for (k, v) in [("run_on", json!("auto")), ("voice_id", json!(0)), ("speed", json!(1.05)), ("read_subject", json!(true))] { o.entry(k).or_insert(v); }
    st
}
pub fn save_tts_settings(hive: &Hive, patch: &Value) -> Result<Value, String> {
    if hive.db.get("select slug from apps where slug='kokoro-tts'", &[]).is_none() {
        let _ = crate::db::builtin_apps::install_builtin(hive, "kokoro-tts");
    }
    let mut cur = tts_settings(hive);
    if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
        if let Some(v) = src.get("run_on").and_then(Value::as_str).filter(|x| matches!(*x, "auto" | "local" | "vm" | "browser")) { dst.insert("run_on".into(), json!(v)); }
        if let Some(n) = src.get("voice_id").and_then(Value::as_i64) { dst.insert("voice_id".into(), json!(n.clamp(0, 50))); }
        if let Some(sp) = src.get("speed").and_then(Value::as_f64) { dst.insert("speed".into(), json!(sp.clamp(0.6, 2.0))); }
        if let Some(b) = src.get("read_subject").and_then(Value::as_bool) { dst.insert("read_subject".into(), json!(b)); }
    }
    let _ = update_app_state(hive, "kokoro-tts", &cur)?;
    Ok(tts_status(hive))
}
pub fn tts_status(hive: &Hive) -> Value {
    let st = tts_addon_status();
    json!({"slug": "kokoro-tts", "model": st["model"], "size_mb": st["size_mb"], "vm_installed": st["installed"].as_bool().unwrap_or(false) || hive.state.join("addons/kokoro-tts/tts-cmd").exists(), "settings": tts_settings(hive)})
}
pub fn install_vm_tts(hive: &Hive) -> Result<Value, String> {
    let message = hive_protocol::addon::install("kokoro-tts")?;
    let _ = crate::db::builtin_apps::install_builtin(hive, "kokoro-tts");
    Ok(json!({"ok": true, "message": message, "status": tts_status(hive)}))
}
pub fn synthesize_tts(hive: &Hive, text: &str, speed: Option<f64>, sid: Option<i64>) -> Result<Vec<u8>, String> {
    let clean = strip_speech_markdown(text);
    if clean.is_empty() { return Err("Nothing to speak.".into()); }
    let cmd = vm_tts_cmd(hive).ok_or("Kokoro TTS isn't installed on your Hive server yet — install the Read Aloud add-on or use browser speech fallback.")?;
    let ts = now();
    let in_txt = std::env::temp_dir().join(format!("hive-tts-{}-{ts}.txt", std::process::id()));
    let out_wav = std::env::temp_dir().join(format!("hive-tts-{}-{ts}.wav", std::process::id()));
    std::fs::write(&in_txt, short(&clean, 4000)).map_err(|e| format!("write temp text: {e}"))?;
    let st = tts_settings(hive);
    let eff_sid = sid.unwrap_or_else(|| st["voice_id"].as_i64().unwrap_or(0));
    let eff_spd = speed.unwrap_or_else(|| st["speed"].as_f64().unwrap_or(1.05));
    let out = std::process::Command::new(&cmd)
        .args([in_txt.to_string_lossy().as_ref(), out_wav.to_string_lossy().as_ref(), &eff_sid.to_string(), &format!("{eff_spd:.2}")])
        .output();
    let _ = std::fs::remove_file(&in_txt);
    let wav = std::fs::read(&out_wav);
    let _ = std::fs::remove_file(&out_wav);
    let out = out.map_err(|e| format!("run tts-cmd: {e}"))?;
    if !out.status.success() { return Err(format!("Kokoro TTS failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    wav.map_err(|e| format!("read wav: {e}"))
}
pub fn strip_speech_markdown(raw: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") { in_code = !in_code; continue; }
        if in_code || t.is_empty() || t.starts_with("![") || t.starts_with("|---") || t.starts_with("---") { continue; }
        let cleaned = t
            .trim_start_matches(|c: char| matches!(c, '#' | '-' | '*' | '>' | '•' | ' '))
            .replace("**", "")
            .replace('`', "")
            .replace('|', ", ");
        if !cleaned.is_empty() { out.push(cleaned); }
        if out.len() >= 18 { break; }
    }
    short(&out.join(". "), 1600)
}
pub fn unread_tts_queue(hive: &Hive, session_task_id: i64) -> Value {
    let aid = if session_task_id > 0 {
        hive.db.get("select agent_id from tasks where id=?", args!(session_task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0)
    } else { 0 };
    let rows = if aid > 0 {
        hive.db.all(
            "select id, title, status, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(thread_root_id,0) as thread_root_id, coalesce(follows_up_id,0) as follows_up_id, coalesce(outcome,'') as outcome, coalesce(need,'') as need, coalesce(why,'') as why from tasks where agent_id=? and mode='checklist' and status in ('done','needs') and coalesce(reviewed_at,0) < updated order by updated desc, id desc limit 40",
            args!(aid),
        )
    } else {
        hive.db.all(
            "select id, title, status, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(thread_root_id,0) as thread_root_id, coalesce(follows_up_id,0) as follows_up_id, coalesce(outcome,'') as outcome, coalesce(need,'') as need, coalesce(why,'') as why from tasks where mode='checklist' and status in ('done','needs') and coalesce(reviewed_at,0) < updated order by updated desc, id desc limit 40",
            &[],
        )
    };
    let read_subject = tts_settings(hive)["read_subject"].as_bool().unwrap_or(true);
    // Email-thread dedup: keep ONLY the latest unread message per thread_root_id so earlier messages in a thread are never re-read.
    let mut seen_threads = std::collections::HashSet::new();
    let mut items = Vec::new();
    for r in rows {
        let tid = r["id"].as_i64().unwrap_or(0);
        let root = r["thread_root_id"].as_i64().unwrap_or(0);
        let key = if root > 0 { root } else { tid };
        if !seen_threads.insert(key) { continue; }
        let subject = s(&r["title"]).trim().to_string();
        let body_raw = if s(&r["status"]) == "needs" {
            let n = s(&r["need"]); let w = s(&r["why"]);
            if !n.is_empty() { format!("Waiting on you: {n}. {w}") } else { w }
        } else {
            s(&r["outcome"])
        };
        let spoken_body = strip_speech_markdown(&body_raw);
        let speech_text = if read_subject && !subject.is_empty() {
            format!("Subject: {subject}. {spoken_body}")
        } else {
            spoken_body.clone()
        };
        items.push(json!({
            "id": tid, "thread_root_id": key, "subject": subject, "status": s(&r["status"]),
            "updated": r["updated"], "preview": short(&spoken_body, 140), "speech_text": speech_text
        }));
    }
    json!({"count": items.len(), "items": items})
}

pub fn install_addon(hive: &Hive, slug_or_url: &str) -> Result<Value, String> {
    let target = slug_or_url.trim();
    if target.is_empty() { return Err("Give an add-on slug or https:// .hive-addon.json URL.".into()); }
    let (entry, registry_url) = if target.starts_with("https://") || target.starts_with("http://127.0.0.1") || target.starts_with("http://localhost") {
        (json!({"url": target, "slug": target.rsplit('/').next().unwrap_or("").trim_end_matches(".html")}), String::new())
    } else {
        let found = search_addons(hive, target);
        let it = found["addons"].as_array().into_iter().flatten().find(|it| s(&it["slug"]).eq_ignore_ascii_case(target)).cloned().ok_or_else(|| format!("Add-on '{target}' not found in marketplace."))?;
        let reg = s(&it["registry"]);
        (it, if reg.is_empty() { s(&found["registry"]) } else { reg })
    };
    if s(&entry["url"]).trim().is_empty() {
        if target.eq_ignore_ascii_case("parakeet-voice") { return Ok(json!({"app": save_parakeet(hive)?, "rules_added": 0, "permissions": ["mic"]})); }
        if let Some(res) = crate::db::builtin_apps::install_builtin(hive, target) { return Ok(json!({"app": res?, "rules_added": 0, "permissions": []})); }
        return Err(format!("Add-on '{target}' is listed in the catalog without a hosted bundle URL yet."));
    }
    import_addon(hive, &crate::db::builtin_apps::download_addon_bundle(&entry, &registry_url)?)
}
fn clean_kind(raw: &str) -> Result<String, String> { clean_ident(raw, ":", "Give an object kind (1-64 chars, e.g. fact, job_application, meta-extension).") }
fn clean_object_scope(raw: &str) -> String { let sc = raw.trim(); sc.strip_prefix("folder:").map(|f| format!("folder:{}", crate::db::canonical_folder(f))).unwrap_or_else(|| sc.into()) }
fn index_object_fts(db: &crate::db::Db, id: i64, kind: &str, scope: &str, title: &str, data_json: &str) {
    db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    db.run("insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)", args!(kind, id.to_string(), scope, title, data_json));
}

fn object_summary(kind: &str, d: &Value) -> String {
    let hu = |k: &str| k.replace('_', " ");
    if kind == "transcript" { return String::new(); }
    if kind == "calendar_sync" {
        let (ev, rm) = (d["events"].as_array().map(Vec::len).unwrap_or(0), d["reminders"].as_array().map(Vec::len).unwrap_or(0));
        let nxt = d["events"].get(0).or_else(|| d["reminders"].get(0)).and_then(|x| x["title"].as_str()).unwrap_or("").trim();
        let mut s = format!("{ev} upcoming event{} · {rm} open reminder{}", if ev == 1 { "" } else { "s" }, if rm == 1 { "" } else { "s" });
        if !nxt.is_empty() { s.push_str(&format!(" · Next: {}", short(nxt, 60))); }
        return s;
    }
    if kind == "life_pulse" {
        let n = d["events"].as_array().map(Vec::len).unwrap_or(0);
        let last = d["events"].as_array().and_then(|a| a.last()).and_then(|x| x["event"].as_str()).map(hu).unwrap_or_default();
        return if last.is_empty() { format!("{n} activity events") } else { format!("{n} activity events · Latest: {last}") };
    }
    if kind == "action_default" { return crate::memory::action_default_summary(d); }
    if kind == "intent_audit" {
        if let Some(m) = d["counts"].as_object().filter(|m| !m.is_empty()) {
            return m.iter().filter_map(|(k, v)| v.as_i64().map(|n| format!("{n} {}", hu(k)))).collect::<Vec<_>>().join(" · ");
        }
        let n = d["findings"].as_array().map(Vec::len).or_else(|| d["total"].as_u64().map(|x| x as usize)).unwrap_or(0);
        return format!("{n} finding{}", if n == 1 { "" } else { "s" });
    }
    let Some(m) = d.as_object() else { return String::new() };
    m.iter().filter(|(k, _)| !matches!(k.as_str(), "at" | "ts" | "updated" | "synced_at" | "target" | "mac_synced" | "cloud_snapshots" | "_origin"))
        .filter_map(|(k, v)| match v {
            Value::String(t) if !t.trim().is_empty() => Some(format!("{}: {}", hu(k), short(t.trim(), 100))),
            Value::Number(n) => Some(format!("{}: {n}", hu(k))),
            Value::Bool(true) => Some(hu(k)),
            Value::Array(a) => Some(format!("{} {}", a.len(), hu(k))),
            Value::Object(o) => Some(format!("{} {}", o.len(), hu(k))),
            _ => None,
        }).take(3).collect::<Vec<_>>().join(" · ")
}

fn nudge_action_meta(d: &Value) -> (&'static str, String) {
    match s(&d["action"]).as_str() {
        "focus_rule" => {
            let secs = d["pause_seconds"].as_i64().or_else(|| d["delay_seconds"].as_i64()).unwrap_or(10).clamp(3, 30);
            let sites = d["sites"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .filter(|x| !x.is_empty()).unwrap_or_else(|| { let st = s(&d["site"]); if st.is_empty() { "distracting sites".into() } else { st } });
            ("Add Focus Rule", format!("Adds {secs}s pause + strips feeds on {sites} (editable in Rules)"))
        }
        "calendar_block" => ("Add to Calendar", "Creates a time block in your Hive calendar".into()),
        "reminder" => ("Add Reminder", "Adds a single-line reminder at that time".into()),
        "task" => ("Start Agent", "Starts a Hive agent to handle this".into()),
        "collapse_notes" => ("Merge Notes", "Combines duplicate notes into one".into()),
        _ => ("Apply", String::new()),
    }
}

fn hydrate_object(mut row: Value) -> Value {
    let raw_when = s(&row["when_json"]);
    row["data"] = serde_json::from_str::<Value>(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    row["when"] = if raw_when.trim().is_empty() { Value::Null } else { serde_json::from_str::<Value>(&raw_when).unwrap_or(Value::Null) };
    row["has_view"] = json!(!s(&row["view_html"]).trim().is_empty());
    let kind = s(&row["kind"]);
    row["origin"] = row["data"]["_origin"].clone();
    row["summary"] = json!(object_summary(&kind, &row["data"]));
    if kind == "nudge" {
        let (lbl, sum) = nudge_action_meta(&row["data"]);
        row["action_label"] = json!(lbl);
        row["action_summary"] = json!(sum);
    }
    if let Some(m) = row.as_object_mut() { m.remove("view_html"); }
    row
}

pub fn put_object(hive: &Hive, b: &Value) -> Result<Value, String> { save_object(hive, b["id"].as_i64().filter(|&n| n > 0), b, false, None) }
pub fn update_object(hive: &Hive, id: i64, b: &Value) -> Result<Value, String> { save_object(hive, Some(id), b, false, None) }

pub(super) fn save_object(hive: &Hive, existing_id: Option<i64>, b: &Value, trusted: bool, fixed_updated: Option<i64>) -> Result<Value, String> {
    let cur = match existing_id { Some(id) => Some(hive.db.get("select * from objects where id=?", args!(id)).ok_or(format!("No object #{id}."))?), None => None };
    let pick = |k: &str, def: &str| if b.get(k).is_some() { s(&b[k]) } else { cur.as_ref().map(|c| s(&c[k])).unwrap_or_else(|| def.into()) };
    let kind = clean_kind(&pick("kind", ""))?;
    if matches!(kind.as_str(), "instruction_ledger" | "instruction_ledgers" | "instructions" | "task_ledger") { return Err("Refused: track tasks with add_tasks/end_tasks, not Data objects.".into()); }
    if !trusted && (kind == "approval_allow" || cur.as_ref().is_some_and(|c| s(&c["kind"]) == "approval_allow")) { return Err("Refused: approval_allow can only be created by owner approval decisions.".into()); }
    let scope = clean_object_scope(&pick("scope", ""));
    let status = { let st = pick("status", "open"); if st.trim().is_empty() { "open".into() } else { st.trim().to_ascii_lowercase() } };
    let title = short(pick("title", "").trim(), 240);
    let when_json = if b["when"].is_object() { b["when"].to_string() } else { pick("when_json", "").trim().to_string() };
    let check_cmd = pick("check_cmd", "").trim().to_string();
    let mut data_val = if b["data"].is_object() || b["data"].is_array() { b["data"].clone() } else { serde_json::from_str::<Value>(&pick("data_json", "{}")).unwrap_or_else(|_| json!({})) };
    if crate::memory::looks_like_secret(&title, &data_val.to_string()) { return Err("Refused: looks like a secret/token/card; keep credentials in the vault, not objects.".into()); }
    if let Some(dm) = data_val.as_object_mut() {
        let prev_o = cur.as_ref().and_then(|c| serde_json::from_str::<Value>(&s(&c["data_json"])).ok()).map(|v| v["_origin"].clone()).unwrap_or(Value::Null);
        if b["_origin_task_id"].as_i64().unwrap_or(0) > 0 || !s(&b["_origin_session"]).is_empty() || !s(&b["source"]).is_empty() || !s(&b["context"]).is_empty() {
            dm.insert("_origin".into(), crate::memory::build_origin(&hive.db, b, &prev_o, &title));
        } else if !dm.contains_key("_origin") && prev_o.is_object() { dm.insert("_origin".into(), prev_o); }
    }
    let data_json = data_val.to_string();
    if data_json.len() > 256 * 1024 { return Err("Object JSON data must be under 256 KB.".into()); }
    let view_html = pick("view_html", "");
    if view_html.len() > 512 * 1024 { return Err("Object view_html must be under 512 KB.".into()); }
    let t = fixed_updated.unwrap_or_else(now);
    let id = match existing_id {
        Some(eid) => { hive.db.run("update objects set kind=?, scope=?, status=?, title=?, when_json=?, check_cmd=?, data_json=?, view_html=?, updated=? where id=?", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, eid)); eid }
        None => hive.db.run("insert into objects(kind,scope,status,title,when_json,check_cmd,data_json,view_html,created,updated) values(?,?,?,?,?,?,?,?,?,?)", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, t)),
    };
    index_object_fts(&hive.db, id, &kind, &scope, &title, &data_json);
    hive.bump();
    Ok(hydrate_object(hive.db.get("select * from objects where id=?", args!(id)).unwrap_or(json!({"id": id}))))
}
pub fn delete_object(hive: &Hive, id: i64) -> Result<(), String> {
    if hive.db.get("select id from objects where id=?", args!(id)).is_none() { return Err(format!("No object #{id}.")); }
    hive.db.run("delete from objects where id=?", args!(id));
    hive.db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    hive.bump(); Ok(())
}
pub fn list_objects(hive: &Hive, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> {
    let (lim, k, sc, st, q) = (limit.clamp(1, 200), kind.trim(), clean_object_scope(scope), status.trim(), query.trim());
    let rows = if !q.is_empty() {
        let fts = crate::memory::fts_query(q, true);
        if fts.is_empty() { vec![] } else { hive.db.all("select o.* from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and (?2='' or lower(o.kind)=lower(?2)) and (?3='' or lower(o.scope)=lower(?3)) and ((?4='' and o.status not in ('deleted','archived')) or ?4='all' or lower(o.status)=lower(?4)) order by bm25(objects_fts), o.updated desc limit ?5", args!(fts, k, sc, st, lim)) }
    } else {
        hive.db.all("select * from objects where (?1='' or lower(kind)=lower(?1)) and (?2='' or lower(scope)=lower(?2)) and ((?3='' and status not in ('deleted','archived')) or ?3='all' or lower(status)=lower(?3)) order by updated desc, id desc limit ?4", args!(k, sc, st, lim))
    };
    rows.into_iter().map(hydrate_object).collect()
}

pub fn object_kinds_summary(hive: &Hive) -> Vec<Value> {
    hive.db.all(
        "select kind, count(*) as count, max(updated) as updated from objects where status not in ('deleted','archived') and kind not in ('hive_event','manager_decision','approval_allow','clarification_trajectory','index_life_config') group by kind order by updated desc limit 50",
        &[],
    )
}



fn replace_spans(src: &str, spans: Vec<(usize, usize)>, rep: &str) -> (String, usize) {
    if spans.is_empty() { return (src.into(), 0); }
    let (mut out, mut cur, mut n) = (String::with_capacity(src.len()), 0, 0);
    for (s, e) in spans { if s >= cur && e <= src.len() { out.push_str(&src[cur..s]); out.push_str(rep); cur = e; n += 1; } }
    out.push_str(&src[cur..]); (out, n)
}

fn bearer_hex_secret_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if ok && s.get(i..i + 7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")) {
            let mut ts = i + 7;
            while ts < b.len() && matches!(b[ts], b' ' | b'\t') { ts += 1; }
            let mut te = ts;
            while te < b.len() && (b[te].is_ascii_alphanumeric() || b"._~+/=-".contains(&b[te])) { te += 1; }
            if te - ts >= 12 { out.push((ts, te)); i = te; continue; }
        }
        if ok && b[i].is_ascii_hexdigit() {
            let mut e = i;
            let (mut dig, mut alp) = (false, false);
            while e < b.len() && b[e].is_ascii_hexdigit() { dig |= b[e].is_ascii_digit(); alp |= b[e].is_ascii_alphabetic(); e += 1; }
            if e - i >= 32 && dig && alp && (e == b.len() || !b[e].is_ascii_alphanumeric()) { out.push((i, e)); i = e; continue; }
        }
        if ok && b[i..].starts_with(b"eyJ") {
            let mut e = i;
            let mut dots = 0;
            while e < b.len() && (b[e].is_ascii_alphanumeric() || b"._-".contains(&b[e])) { if b[e] == b'.' { dots += 1; } e += 1; }
            if dots == 2 && e - i >= 24 { out.push((i, e)); i = e; continue; }
        }
        i += 1;
    }
    out
}

fn phone_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    let dig = |p: usize, n: usize| p + n <= b.len() && b[p..p + n].iter().all(u8::is_ascii_digit);
    let sep = |c: u8| matches!(c, b'-' | b'.' | b' ');
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'.' | b'_'));
        if ok && (b[i].is_ascii_digit() || matches!(b[i], b'+' | b'(')) {
            let (mut p, has_plus) = (i, b[i] == b'+');
            if has_plus {
                p += 1;
                let cc = p;
                while p < b.len() && p - cc < 3 && b[p].is_ascii_digit() { p += 1; }
                if p > cc && p < b.len() && sep(b[p]) { p += 1; }
            } else if b[p] == b'1' && p + 1 < b.len() && sep(b[p + 1]) { p += 2; }
            let mut end = 0;
            if p + 12 <= b.len() && b[p] == b'(' && dig(p + 1, 3) && b[p + 4] == b')' {
                let q = if p + 5 < b.len() && sep(b[p + 5]) { p + 6 } else { p + 5 };
                if dig(q, 3) && q + 7 < b.len() && sep(b[q + 3]) && dig(q + 4, 4) { end = q + 8; }
            } else if dig(p, 3) && p + 11 < b.len() && sep(b[p + 3]) && dig(p + 4, 3) && sep(b[p + 7]) && dig(p + 8, 4) {
                end = p + 12;
            } else if has_plus {
                let (mut q, mut dc, mut sc) = (i + 1, 0usize, 0usize);
                while q < b.len() && (b[q].is_ascii_digit() || matches!(b[q], b'-' | b' ' | b'.' | b'(' | b')')) {
                    if b[q].is_ascii_digit() { dc += 1; } else { sc += 1; }
                    q += 1;
                }
                while q > i + 1 && !b[q - 1].is_ascii_digit() { q -= 1; }
                if (10..=15).contains(&dc) && (sc >= 1 || dc >= 11) { end = q; }
            }
            if end > i && (end == b.len() || !(b[end].is_ascii_alphanumeric() || matches!(b[end], b'.' | b'_'))) {
                out.push((i, end)); i = end; continue;
            }
        }
        i += 1;
    }
    out
}

fn street_address_spans(s: &str) -> Vec<(usize, usize)> {
    const FULL: &[&str] = &["street", "avenue", "boulevard", "parkway", "terrace", "highway", "blvd", "pkwy", "ave"];
    const CAP_ONLY: &[&str] = &["st", "rd", "road", "dr", "drive", "ln", "lane", "ct", "court", "pl", "place", "way", "cir", "circle", "trl", "trail", "hwy", "sq", "square"];
    const DIR: &[&str] = &["N", "S", "E", "W", "NE", "NW", "SE", "SW"];
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'#' | b'.' | b'-' | b'_' | b'/' | b':'));
        if ok && b[i].is_ascii_digit() && b[i] != b'0' {
            let mut p = i;
            while p < b.len() && b[p].is_ascii_digit() { p += 1; }
            if p - i <= 6 && p < b.len() && b[p].is_ascii_alphabetic() && p + 1 < b.len() && b[p + 1] == b' ' { p += 1; }
            if (1..=7).contains(&(p - i)) && p < b.len() && b[p] == b' ' {
                let (mut cur, mut words, mut matched_end) = (p, Vec::<(&str, usize)>::new(), 0usize);
                while words.len() < 5 && cur < b.len() && b[cur] == b' ' {
                    while cur < b.len() && b[cur] == b' ' { cur += 1; }
                    let ws = cur;
                    while cur < b.len() && (b[cur].is_ascii_alphanumeric() || matches!(b[cur], b'.' | b'\'' | b'-')) { cur += 1; }
                    if cur == ws { break; }
                    let raw_tok = &s[ws..cur];
                    let tok = raw_tok.trim_end_matches('.');
                    let low = tok.to_ascii_lowercase();
                    if !words.is_empty() && (FULL.contains(&low.as_str()) || CAP_ONLY.contains(&low.as_str())) {
                        let is_cap_word = |w: &str| {
                            let w = w.trim_end_matches('.');
                            w.bytes().next().is_some_and(|c| c.is_ascii_uppercase())
                                || (w.bytes().next().is_some_and(|c| c.is_ascii_digit()) && (w.ends_with("st") || w.ends_with("nd") || w.ends_with("rd") || w.ends_with("th")))
                        };
                        let stop = |w: &str| matches!(w.to_ascii_lowercase().as_str(), "in" | "on" | "to" | "of" | "for" | "with" | "and" | "or" | "is" | "at" | "by" | "the" | "a" | "an");
                        let valid = if FULL.contains(&low.as_str()) { !words.iter().any(|(w, _)| stop(w)) } else { words.iter().all(|(w, _)| is_cap_word(w)) && tok.bytes().next().is_some_and(|c| c.is_ascii_uppercase()) };
                        if valid { matched_end = cur; break; }
                    }
                    words.push((raw_tok, cur));
                }
                if matched_end > i {
                    let mut e = matched_end;
                    if e < b.len() && b[e] == b' ' {
                        let ds = e + 1;
                        let mut de = ds;
                        while de < b.len() && b[de].is_ascii_alphabetic() { de += 1; }
                        if DIR.contains(&&s[ds..de]) && (de == b.len() || !b[de].is_ascii_alphanumeric()) { e = de; }
                    }
                    // Optional Apt/Suite/Unit/# and ", City, ST 12345" tail.
                    for _ in 0..2 {
                        let rest = &s[e..];
                        let t = rest.trim_start_matches([',', ' ']);
                        let off = e + (rest.len() - t.len());
                        if let Some(u) = ["apt", "suite", "ste", "unit", "#"].iter().find(|p| t.len() > p.len() && t[..p.len()].eq_ignore_ascii_case(p)) {
                            let mut q = off + u.len();
                            while q < b.len() && matches!(b[q], b'.' | b' ' | b'#') { q += 1; }
                            let vs = q;
                            while q < b.len() && (b[q].is_ascii_alphanumeric() || b[q] == b'-') { q += 1; }
                            if q > vs { e = q; continue; }
                        }
                        if rest.starts_with(", ") {
                            let after = &s[e + 2..];
                            if let Some(c2) = after.find(", ").filter(|&k| k > 1 && k <= 28 && after[..k].bytes().all(|x| x.is_ascii_alphabetic() || matches!(x, b' ' | b'.' | b'-'))) {
                                let st_pos = e + 2 + c2 + 2;
                                if st_pos + 8 <= b.len() && b[st_pos].is_ascii_uppercase() && b[st_pos + 1].is_ascii_uppercase() && b[st_pos + 2] == b' ' && b[st_pos + 3..st_pos + 8].iter().all(u8::is_ascii_digit) {
                                    let mut ze = st_pos + 8;
                                    if ze + 5 <= b.len() && b[ze] == b'-' && b[ze + 1..ze + 5].iter().all(u8::is_ascii_digit) { ze += 5; }
                                    e = ze;
                                }
                            }
                        }
                        break;
                    }
                    out.push((i, e)); i = e; continue;
                }
            }
        }
        i += 1;
    }
    out
}

pub fn scrub_pii_counted(raw: &str) -> (String, usize) {
    let (s, mut n) = replace_spans(raw, crate::memory::url_cred_spans(raw), "[redacted-credentials]");
    let (s, c) = replace_spans(&s, crate::memory::secret_token_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, bearer_hex_secret_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, crate::memory::luhn_pan_spans(&s), "[redacted-card]"); n += c;
    let (b, mut out, mut i) = (s.as_bytes(), String::with_capacity(s.len()), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let plen = if ok && s[i..].starts_with("/Users/") { 7 }
            else if ok && s[i..].starts_with("/home/") { 6 }
            else if ok && i + 9 < b.len() && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && s.get(i + 2..i + 9).is_some_and(|p| p.eq_ignore_ascii_case("\\users\\") || p.eq_ignore_ascii_case("/users/")) { 9 }
            else { 0 };
        if plen > 0 {
            let mut end = i + plen;
            while end < b.len() && !b[end].is_ascii_whitespace() && !b"/\\\"',;)]}>?#".contains(&b[end]) { end += 1; }
            if end > i + plen { out.push('~'); n += 1; i = end; continue; }
        }
        let ch = s[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    let (b, mut espans, mut i) = (out.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'@' {
            let (mut ls, mut re) = (i, i + 1);
            while ls > 0 && (b[ls - 1].is_ascii_alphanumeric() || b"._%+-".contains(&b[ls - 1])) { ls -= 1; }
            while re < b.len() && (b[re].is_ascii_alphanumeric() || b".-".contains(&b[re])) { re += 1; }
            while re > i + 1 && matches!(b[re - 1], b'.' | b'-') { re -= 1; }
            let dom = &out[i + 1..re];
            if ls < i && dom.contains('.') && dom.rsplit('.').next().is_some_and(|t| t.len() >= 2 && t.bytes().all(|x| x.is_ascii_alphabetic())) && !out[..ls].ends_with("://") {
                espans.push((ls, re)); i = re; continue;
            }
        }
        i += 1;
    }
    let (out, c) = replace_spans(&out, espans, "[redacted-email]"); n += c;
    let (out, c) = replace_spans(&out, phone_spans(&out), "[redacted-phone]"); n += c;
    let (out, c) = replace_spans(&out, street_address_spans(&out), "[redacted-address]"); n += c;
    (out, n)
}

pub fn scrub_privacy(raw: &str) -> String { scrub_pii_counted(raw).0 }

fn sanitize_demo_value(key: &str, v: &Value, redacted: &mut usize) -> Value {
    let k = key.trim().to_ascii_lowercase();
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(ck, cv)| (ck.clone(), sanitize_demo_value(ck, cv, redacted))).collect()),
        Value::Array(a) => Value::Array(a.iter().take(3).map(|x| sanitize_demo_value(key, x, redacted)).collect()),
        Value::String(txt) => {
            if txt.trim().is_empty() { return json!(""); }
            if crate::memory::looks_like_secret(&k, txt) { *redacted += 1; return json!("[demo-placeholder]"); }
            let (clean, hits) = scrub_pii_counted(txt);
            if hits > 0 { *redacted += hits; }
            let low = txt.to_ascii_lowercase();
            let demo = if k.contains("email") { Some("demo@example.com") }
                else if k.contains("phone") || k.contains("tel") { Some("555-0100") }
                else if k.contains("address") || k.contains("street") { Some("123 Demo St") }
                else if k.contains("path") || k.contains("home") || k.contains("dir") { Some("~/demo") }
                else if k.contains("worker") || k.contains("endpoint") || k.contains("webhook") || k.contains("base_url") || k.contains("api_url") || low.contains(".workers.dev") || low.contains(".pages.dev") { Some("https://demo.example.com") }
                else if matches!(k.as_str(), "owner" | "user" | "username" | "author" | "contact" | "person" | "recipient" | "from" | "to") { Some("Demo User") }
                else if k.contains("location") || k.contains("city") { Some("Demo City") }
                else { None };
            if let Some(d) = demo { if hits == 0 && txt != d { *redacted += 1; } json!(d) } else { json!(clean) }
        }
        _ => v.clone(),
    }
}

pub fn report_feedback(hive: &Hive, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
    let summary = scrub_privacy(summary.trim());
    if summary.is_empty() { return Err("Give a short summary of the bug or gap.".into()); }
    let cat = match category.trim().to_ascii_lowercase().as_str() { "ux" | "gap" | "perf" | "harness" => category.trim(), _ => "bug" };
    let (detail, comp) = (scrub_privacy(detail.trim()), scrub_privacy(component.trim()));
    let mut obj = put_object(hive, &json!({"kind": "feedback", "scope": if comp.is_empty() { String::new() } else { format!("component:{comp}") }, "status": "open", "title": short(&summary, 180), "data": {"category": cat, "component": comp, "detail": short(&detail, 2000), "version": hive.version}}))?;
    if std::env::var("HIVE_UPSTREAM_FEEDBACK").is_ok_and(|v| v == "1" || v == "true") {
        let body = format!("Category: `{cat}`\nComponent: `{comp}`\nHive version: `{}`\n\n{}", hive.version, short(&detail, 1800));
        if let Ok(out) = std::process::Command::new("gh").args(["issue", "create", "--repo", "agenticaiuw/hive", "--title", &format!("[{cat}] {}", short(&summary, 120)), "--body", &body]).output() {
            if out.status.success() { obj["upstream_url"] = json!(String::from_utf8_lossy(&out.stdout).trim().to_string()); }
        }
    }
    Ok(obj)
}

pub fn sync_peer_export(hive: &Hive, since: i64) -> Value {
    let rules = hive.db.all("select text, quote, scope, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, at from rules where active=1 and at>=? order by id", args!(since));
    let memory = hive.db.all("select tier, key, title, value, meta, updated from memory where updated>=? order by id", args!(since));
    let objects = hive.db.all("select kind, scope, status, title, when_json, check_cmd, data_json, updated from objects where updated>=? and kind in ('note','feature_map','nudge','life_pulse','calendar_sync','approval_allow') order by id", args!(since));
    json!({"ok": true, "at": now(), "rules": rules, "memory": memory, "objects": objects})
}

pub fn sync_peer_import(hive: &Hive, body: &Value) -> Value {
    let (mut added_rules, mut added_mem, mut added_obj) = (0usize, 0usize, 0usize);
    for r in body["rules"].as_array().into_iter().flatten() {
        let (txt, sc) = (s(&r["text"]), s(&r["scope"]));
        let qt = { let q = s(&r["quote"]); if q.is_empty() { txt.clone() } else { q } };
        let dup = hive.db.all("select text from rules where active=1 and lower(scope)=lower(?)", args!(sc.clone())).iter().any(|ex| is_duplicate_rule(&s(&ex["text"]), &txt));
        if !dup && !txt.trim().is_empty() {
            if let Ok(rid) = add_rule(hive, &txt, &qt, &sc) {
                set_rule_meta(hive, rid, &s(&r["check_cmd"]), &serde_json::from_str::<Value>(&s(&r["when_json"])).unwrap_or(Value::Null));
                if let Some(at) = r["at"].as_i64().filter(|&x| x > 0) { hive.db.run("update rules set at=? where id=?", args!(at, rid)); }
                added_rules += 1;
            }
        }
    }
    for m in body["memory"].as_array().into_iter().flatten() {
        if super::memory::import_peer_row(&hive.db, m).is_ok_and(|changed| changed) { added_mem += 1; }
    }
    for o in body["objects"].as_array().into_iter().flatten() {
        let (k, t) = (s(&o["kind"]), s(&o["title"]));
        if k.is_empty() || t.is_empty() { continue; }
        let (scope, remote_ts) = (clean_object_scope(&s(&o["scope"])), o["updated"].as_i64().unwrap_or(0).max(0));
        let existing = hive.db.get("select id, updated from objects where kind=? and lower(scope)=lower(?) and title=? limit 1", args!(k.clone(), scope.clone(), t.clone()));
        if existing.as_ref().is_some_and(|ex| ex["updated"].as_i64().unwrap_or(0) >= remote_ts) { continue; }
        let payload = json!({"kind": k, "scope": scope, "status": s(&o["status"]), "title": t, "check_cmd": s(&o["check_cmd"]), "when": serde_json::from_str::<Value>(&s(&o["when_json"])).unwrap_or(Value::Null), "data": serde_json::from_str::<Value>(&s(&o["data_json"])).unwrap_or(json!({}))});
        if save_object(hive, existing.and_then(|ex| ex["id"].as_i64()), &payload, true, Some(remote_ts)).is_ok() { added_obj += 1; }
    }
    if added_rules + added_mem + added_obj > 0 { hive.bump(); }
    json!({"ok": true, "added_rules": added_rules, "added_memory": added_mem, "added_objects": added_obj})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn dedups_replaces_rescopes_and_organizes_rules() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
        let r1 = add_rule(&hive, "Keep Hive harness lean and clean", "keep it lean", "folder:/repo/hive/").unwrap();
        assert_eq!(r1, add_rule(&hive, "Keep Hive harness lean and clean!", "keep it lean", "folder:/repo/hive").unwrap());
        let r2 = add_rule(&hive, "Always answer questions right away", "answer right away", "").unwrap();
        hive.db.run("update rules set hits=12, exposures=12, acks=5 where id=?", args!(r2));
        let r3 = add_rule_replacing(&hive, "Always answer the owner's questions first", "answer first", "", r2).unwrap();
        assert_eq!((r2, hive.db.get("select acks, exposures from rules where id=?", args!(r3)).unwrap()), (r3, json!({"acks":5,"exposures":12})));
        assert_eq!(update_rule(&hive, Actor::owner(), r1, None, Some("project:hive")).unwrap()["scope"], "project:hive");
        let text = format_rules_organized(&rules_for(&hive, &[], "", "", "", "hive"));
        assert!(text.find("[project:hive]").unwrap() < text.find("[global]").unwrap());
        // Noise budget: overrides >= 2 and >= 15% of (hits.max(1) + overrides) marks noisy.
        let o1 = override_rule(&hive, r1).unwrap();
        assert_eq!((&o1["overrides"], &o1["noisy"]), (&json!(1), &json!(false)));
        let o2 = override_rule(&hive, r1).unwrap();
        assert_eq!((&o2["overrides"], &o2["noisy"]), (&json!(2), &json!(true)));
        assert!(!rule_is_noisy(20, 2) && rule_is_noisy(10, 2));
        assert!(override_rule(&hive, 99999).is_err());

        // ASK_FIRST precedence + Always allow + Peer sync.
        let card = create_approval(&hive, (0, 0), ("type_password", "payment_card"), ("Card", "", "h1"), ("", ""));
        let dec_card = decide_approval(&hive, &s(&card["id"]), &json!({"decision":"approve","always_allow":true})).unwrap();
        assert_eq!(dec_card["always_allow_saved"], false);
        assert!(!is_always_allowed(&hive, "type_password", "payment_card"));
        let del = create_approval(&hive, (0, 0), ("mac_apple", "delete_apple"), ("Del", "", "h2"), ("", ""));
        let dec_del = decide_approval(&hive, &s(&del["id"]), &json!({"decision":"approve","always_allow":true})).unwrap();
        assert_eq!(dec_del["always_allow_saved"], true);
        assert!(is_always_allowed(&hive, "mac_apple", "delete_apple"));
        let exp = sync_peer_export(&hive, 0);
        let hive2 = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
        let imp = sync_peer_import(&hive2, &exp);
        assert!(imp["added_rules"].as_u64().unwrap_or(0) >= 2 && imp["added_objects"].as_u64().unwrap_or(0) >= 1);

        // Rule consolidation: rewrites project:<slug> & symlink aliases into canonical folder:<path>, dedups, merges metadata, cleans scratch projects.
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('hive','hive','','[]','active','/Users/you/hive',1),('/Users/you/Library/scratch-workspaces/x','x','','[]','active','',1)", &[]);
        let d1 = hive.db.run("insert into rules(text,quote,scope,hits,when_json,at) values('Write Hive in Rust','rust','folder:/Users/you/hive',3,'',1)", &[]);
        let d2 = hive.db.run("insert into rules(text,quote,scope,hits,when_json,at) values('Write Hive in Rust','rust','project:hive',2,'{\"event\":\"before_edit\"}',2)", &[]);
        let _d3 = hive.db.run("insert into rules(text,quote,scope,at) values('Media rule','c','folder:/Users/you/media_tools',1)", &[]);
        let cr = crate::db::consolidate_rules(&hive, &json!({"project_paths":{"media_lab":"/Users/you/media_lab"},"aliases":{"/Users/you/media_tools":"/Users/you/media_lab"}}));
        assert!(cr["rescoped"].as_u64().unwrap_or(0) >= 2 && cr["deduped"].as_u64().unwrap_or(0) >= 1 && cr["projects_cleaned"].as_u64().unwrap_or(0) >= 1);
        let kept_rust = hive.db.get("select id,scope,hits,when_json from rules where active=1 and text='Write Hive in Rust'", &[]).unwrap();
        assert_eq!((kept_rust["id"].as_i64(), kept_rust["scope"].as_str(), kept_rust["hits"].as_i64()), (Some(d2), Some("folder:/Users/you/hive"), Some(5)));
        assert_eq!(hive.db.get("select active from rules where id=?", args!(d1)).unwrap()["active"], 0);
        // Folder-scoped rule still applies remotely on VM when project matches registered project path.
        assert!(rules_for(&hive, &[], "", "", "/var/lib/hive/repo", "hive").iter().any(|r| r["id"] == d2));
    }

    #[test]
    fn pii_scrubber_and_workspace_publish_strip_personal_data() {
        let (clean, count) = scrub_pii_counted("Contact alice.smith@example.com or (608) 555-0199 / +1-415-555-2671 at 742 Evergreen Terrace, Springfield, IL 62704 and 123 Main St, Apt 4B. Path: /Users/you/notes/secret.txt and /home/dev/cfg. Auth: Bearer eyJhbGciOiJIUzI1NiJ9.payload123456.sig123456 key=sk-live9876543210abcd hex=0123456789abcdef0123456789abcdef");
        for leaked in ["alice.smith@example.com", "555-0199", "555-2671", "742 Evergreen", "123 Main St", "/Users/you", "/home/dev", "payload123456", "sk-live9876543210abcd", "0123456789abcdef0123456789abcdef"] { assert!(!clean.contains(leaked)); }
        assert!(count >= 9 && clean.contains("[redacted-email]") && clean.contains("[redacted-phone]") && clean.contains("[redacted-address]") && clean.contains("[redacted-token]") && clean.contains("~/notes/secret.txt"));
        let state = std::env::temp_dir().join(format!("hive-pub-{}", now()));
        let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
        let tid = hive.add_task(0, &json!({"title":"Food Finder for alice@example.edu"}));
        set_task_view(&hive, tid, "<main><h2>Near 100 Main St</h2><p>Call 212-555-0142</p></main>", &json!({"owner":"Alice","email":"alice@example.edu","address":"100 Main St, Example City, ST 10001","items":["Tacos","Ramen","Pho","Pizza"]})).unwrap();
        let pubbed = publish_sanitized_workspace(&hive, tid, "", "").unwrap();
        assert!(!s(&pubbed["sanitized_html"]).contains("100 Main St") && !s(&pubbed["sanitized_html"]).contains("555-0142") && pubbed["redacted_count"].as_u64().unwrap_or(0) >= 4 && pubbed["bundle"]["format"] == "hive-addon-v1" && list_apps(&hive).iter().any(|a| a["slug"] == pubbed["slug"]));
        assert_eq!((&pubbed["demo_state"]["owner"], &pubbed["demo_state"]["email"], &pubbed["demo_state"]["address"], pubbed["demo_state"]["items"].as_array().map(Vec::len)), (&json!("Demo User"), &json!("demo@example.com"), &json!("123 Demo St"), Some(3)));
        let via_tool = Arc::new(hive).tool_inner("ui", &json!({"action":"publish_workspace_addon","title":"Quick Food Picker"}), 1, tid).unwrap();
        assert!(s(&via_tool).contains("\"slug\":\"quick-food-picker\"") && s(&via_tool).contains("\"redacted_count\""));
        let h2 = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "t".into(), String::new());
        let r1 = h2.db.run("insert into requests(at,node,agent,text,context) values(1,'mac','antigravity:s-hw','a','{\"folder\":\"/Users/you/hive/hardware\",\"project\":\"hardware\"}')", &[]);
        let t1 = h2.add_task(r1, &json!({"title":"Old","project":"hardware","mode":"external","agent":"antigravity:s-hw"}));
        let r2 = h2.db.run("insert into requests(at,node,agent,text,context) values(2,'mac','antigravity:s-hw','b','{\"folder\":\"/Users/you/sensor-app\",\"project\":\"sensor-app\"}')", &[]);
        let t2 = h2.add_task(r2, &json!({"title":"New","project":"sensor-app","mode":"external","agent":"antigravity:s-hw"}));
        sync_external_folder(&h2, t2, r2);
        h2.db.run("insert into apps(slug,title,description,html,meta,updated) values('bad-meta','Bad','d','<p>x</p>','{malformed',9999999999999)", &[]);
        assert_eq!((h2.db.get("select project from tasks where id=?", args!(t1)).unwrap()["project"].as_str(), h2.db.get("select path from projects where slug='sensor-app'", &[]).unwrap()["path"].as_str(), list_apps(&h2).iter().any(|a| a["slug"] == "bad-meta"), list_apps(&h2).iter().any(|a| a["slug"] == "life-coach")), (Some("sensor-app"), Some("/Users/you/sensor-app"), true, true)); let _ = std::fs::remove_dir_all(&state);
    }
}
