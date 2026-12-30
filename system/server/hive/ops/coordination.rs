//! Progress reporting, state inspection, node grants, worker handoffs, help escalations, and reinstall.

use super::projects::list_projects;
use crate::db::ops::{summary_text, Actor, Role, MAX_HANDOFF_HOPS, MAX_HELP_PER_TASK};
use crate::hive::approvals::{create_approval, create_approval_with_html};
use crate::{args, db::now, hive::{list, Hive}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn report_progress(hive: &Hive, actor: Actor, phase: &str, summary: &str, blocker: &str) -> Result<String, String> {
    let (phase, summary, blocker) = (phase.trim(), summary_text(summary), summary_text(blocker));
    if summary.is_empty() && blocker.is_empty() { return Err("Give a progress summary or blocker.".into()); }
    let line = format!("{}{}{}", if phase.is_empty() { String::new() } else { format!("[{phase}] ") }, short(summary, 300), if blocker.is_empty() { String::new() } else { format!(" | blocker: {}", short(blocker, 200)) });
    if actor.task_id > 0 {
        hive.db.run("update tasks set progress=?, updated=? where id=? and status not in ('done','needs','dropped')", args!(line.clone(), now(), actor.task_id));
        hive.log(actor.agent_id, actor.task_id, 0, "progress", &line);
    }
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
            let mut task = hive.db.get("select * from tasks where id=?", args!(id)).ok_or(format!("no task #{id}"))?;
            crate::hive::manager_autopsy::enrich_task_timing(hive, &mut task, t_now);
            let worker = task["agent_id"].as_i64().and_then(|aid| hive.db.get("select id,role,kind,name,status,model,effort,task_id,updated from agents where id=?", args!(aid)));
            let log = hive.db.all("select id,at,who,substr(text,1,1200) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 20", args!(id));
            let messages = hive.db.all("select id,at,from_task,to_task,kind,hops,text from messages where from_task=? or to_task=? order by id desc limit 10", args!(id, id));
            let last_at = log.first().and_then(|r| r["at"].as_i64()).or_else(|| task["updated"].as_i64()).unwrap_or(0);
            let started_at = task["at"].as_i64().unwrap_or(last_at);
            Ok(json!({"task":task,"worker":worker,"elapsed_sec":(t_now-started_at).max(0)/1000,"idle_sec":(t_now-last_at).max(0)/1000,"recent_log":log,"messages":messages,"locks":hive.locks()}))
        }
        "request" => Ok(json!({
            "request": hive.db.get("select * from requests where id=?", args!(id)).ok_or(format!("no request #{id}"))?,
            "tasks": hive.db.all("select id,title,project,status,nodes,progress,outcome,why,need from tasks where request_id=? order by id", args!(id)),
        })),
        "rules" => Ok(json!({"rules": if name.trim().is_empty() { hive.db.all("select id,text,scope,quote from rules where active=1 order by id", &[]) } else { hive.db.all("select id,text,scope,quote from rules where active=1 and lower(scope) like lower(?) order by id", args!(format!("{}%", name.trim()))) }})),
        "worker" if id <= 0 => {
            let mut workers = hive.db.all("select a.id,a.role,a.kind,a.name,a.status,a.task_id,a.model,a.effort,t.title,t.project,t.status as task_status,t.progress,t.why,t.need,t.updated as task_updated,l.at as last_at,l.who as last_who,substr(l.text,1,200) as last_text from agents a left join tasks t on t.id=a.task_id left join log l on l.id=(select id from log where task_id=a.task_id and who in ('progress','agent','command','tool-item','needs you','done') order by id desc limit 1) where a.status in ('working','idle') order by a.id desc limit 20", &[]);
            for w in &mut workers {
                let last_at = w["last_at"].as_i64().or_else(|| w["task_updated"].as_i64()).unwrap_or(0);
                w["idle_sec"] = json!((t_now - last_at).max(0) / 1000);
                if !s(&w["last_who"]).is_empty() { w["last_event"] = json!(format!("[{}] {}", s(&w["last_who"]), short(summary_text(&s(&w["last_text"])), 160))); }
                if let Some(m) = w.as_object_mut() { m.remove("last_at"); m.remove("last_who"); m.remove("last_text"); }
            }
            Ok(json!({"workers": workers, "locks": hive.locks()}))
        }
        "worker" => {
            let w = hive.db.get("select id,role,kind,name,status,task_id,model,effort,updated from agents where id=?", args!(id)).ok_or(format!("no worker #{id}"))?;
            let recent = hive.db.all("select id,at,who,substr(text,1,400) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 10", args!(w["task_id"].as_i64().unwrap_or(0)));
            Ok(json!({"worker": w, "recent_log": recent, "locks": hive.locks()}))
        }
        "vitals" => Ok(hive.vitals_snapshot(false)),
        other => Err(format!("unknown inspect kind '{other}'")),
    }
}

pub fn grant_nodes(hive: &Hive, actor: Actor, task_id: i64, extra: &[String]) -> Result<Vec<String>, String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can grant nodes.".into()); }
    let task = hive.db.get("select nodes from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let (mut nodes, allowed) = (list(&task["nodes"]), hive.kinds());
    for n in extra.iter().map(|x| x.trim()) { if !n.is_empty() && allowed.iter().any(|k| k == n) && !nodes.iter().any(|k| k == n) { nodes.push(n.into()); } }
    hive.db.run("update tasks set nodes=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(json!(nodes).to_string(), now(), task_id));
    hive.bump();
    Ok(nodes)
}

fn reset_at(hive: &Hive, a: i64, b: i64) -> i64 {
    hive.db.get("select coalesce(max(at),0) as at from log where task_id in (?,?) and (who='owner' or (who='hive' and text not like 'New task #%'))", args!(a, b))
        .and_then(|r| r["at"].as_i64()).unwrap_or(0)
}

pub fn handoff(hive: &Arc<Hive>, actor: Actor, to_task: i64, kind: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if to_task <= 0 || text.is_empty() { return Err("Give a valid target task id and handoff text.".into()); }
    if to_task == actor.task_id { return Err("Cannot send a handoff to your own task or agent session.".into()); }
    let kind = match kind.trim() { "" | "fact" => "fact", "artifact" => "artifact", "lock_release" => "lock_release", "question" => "question", o => return Err(format!("invalid handoff kind '{o}'")) };
    let mut to_task = to_task;
    let mut target = hive.db.get("select id, project, request_id, status, agent_id from tasks where id=?", args!(to_task)).ok_or(format!("no task #{to_task}"))?;
    let target_aid = target["agent_id"].as_i64().unwrap_or(0);
    if actor.agent_id > 0 && target_aid == actor.agent_id {
        return Err("Cannot send a handoff to your own agent session.".into());
    }
    if !matches!(s(&target["status"]).as_str(), "open" | "queued" | "waiting_on" | "working" | "needs" | "idle") {
        if let Some(alt) = (target_aid > 0).then(|| hive.db.get(
            "select id, project, request_id, status, agent_id from tasks where agent_id=? and id!=? and status in ('working','open','queued','waiting_on','needs','idle') order by case status when 'working' then 0 when 'open' then 1 when 'needs' then 2 when 'queued' then 3 when 'idle' then 4 else 5 end, id desc limit 1",
            args!(target_aid, to_task),
        )).flatten() {
            to_task = alt["id"].as_i64().unwrap_or(to_task);
            target = alt;
        } else {
            return Err(format!("task #{to_task} is not active"));
        }
    }
    if actor.role == Role::Worker && actor.task_id > 0 {
        let hops = hive.db.get("select count(*) as n from messages where at>? and ((from_task=? and to_task=?) or (from_task=? and to_task=?))",
            args!(reset_at(hive, actor.task_id, to_task), actor.task_id, to_task, to_task, actor.task_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if hops >= MAX_HANDOFF_HOPS { return Err(format!("Handoff hop limit ({MAX_HANDOFF_HOPS}) reached; use request_help.")); }
        let hop = hops + 1;
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,?,?,?,?,?,?,?,0)", args!(now(), actor.agent_id, actor.task_id, target_aid, to_task, kind, hop, text));
        hive.log(0, to_task, 0, "handoff", &format!("#{} -> #{to_task} [{kind} hop {hop}/{MAX_HANDOFF_HOPS}]: {}", actor.task_id, short(text, 400)));
        if target["agent_id"].is_null() { hive.bump(); return Ok(format!("Queued {kind} handoff for task #{to_task}.")); }
        let is_sub = hive.is_subagent_task(actor.agent_id, actor.task_id);
        let sender_title = is_sub
            .then(|| hive.db.get("select title from tasks where id=?", args!(actor.task_id)).map(|r| short(s(&r["title"]).trim(), 80)))
            .flatten()
            .filter(|t| !t.is_empty());
        let header = if let Some(st) = sender_title {
            format!("[handoff:{kind} from subagent #{} ({st})]: {text}", actor.task_id)
        } else if is_sub {
            format!("[handoff:{kind} from subagent #{}]: {text}", actor.task_id)
        } else {
            format!("[handoff:{kind} from worker #{}]: {text}", actor.task_id)
        };
        hive.message_task(to_task, 0, &header, &format!("worker #{}", actor.task_id))?;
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
        let ph = crate::util::hash(&format!("rescue:{}:{}:{text}", app.trim(), url.trim()));
        let row = create_approval(hive, (actor.task_id, actor.agent_id), ("human_rescue", "rescue"), (text, node, &ph), (app, url));
        return Ok(format!("Human rescue popup shown [approval={}]: click it on Mac to jump straight to {} {}. Stop and wait for owner confirmation — do NOT create a duplicate Workspace choice card via ask_owner or end_tasks(done=false, options=...).", s(&row["id"]), app.trim(), url.trim()));
    }
    if kind == "approval" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let detail = if !preview.is_empty() { short(preview, 6000) } else { [url.trim(), app.trim()].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string() };
        let ph = crate::util::hash(&format!("approval:{}:{}:{text}:{}:{}", app.trim(), url.trim(), short(&detail, 240), short(preview_html, 240)));
        if let Some(prev) = hive.db.get("select id from approvals where status in ('approved','used') and task_id=? and tool='publish_approval' and payload_hash=? and decided_at>? order by decided_at desc limit 1", args!(actor.task_id, &ph, now() - 900_000)) {
            return Ok(format!("Owner ALREADY APPROVED this action [approval={}] — proceed immediately without asking again.", s(&prev["id"])));
        }
        let row = create_approval_with_html(hive, (actor.task_id, actor.agent_id), ("publish_approval", "publish_action"), (text, &detail, &ph), (app, url), preview_html);
        return Ok(format!("Floating approval popup shown [approval={}]: waiting for owner to respond in the floating window. Stop now — do NOT call ask_owner or end_tasks(done=false, options=...) to create a duplicate Workspace prompt; Hive will wake you automatically once they decide.", s(&row["id"])));
    }
    if kind == "capability" {
        if node.is_empty() { return Err("Name the needed node kind.".into()); }
        return hive.try_grant_capability_deterministically(actor.agent_id, actor.task_id, node);
    }
    if actor.task_id > 0 && hive.db.get("select count(*) as n from messages where from_task=? and to_task=0 and at>?", args!(actor.task_id, reset_at(hive, actor.task_id, actor.task_id))).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= MAX_HELP_PER_TASK {
        return Err(format!("Help escalation limit ({MAX_HELP_PER_TASK}) reached."));
    }
    if let Some(lead_tid) = hive.owning_lead_task_for(actor.task_id, actor.agent_id) {
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,?,?,0,?,?,1,?,0)", args!(now(), actor.agent_id, actor.task_id, lead_tid, format!("help:{kind}"), text));
        hive.log(actor.agent_id, actor.task_id, 0, "handoff", &format!("Routed ({kind}) directly to lead task #{lead_tid}: {}", short(text, 300)));
        hive.bump();
        return Ok(format!("Routed directly to owning Project Lead (task #{lead_tid})."));
    }
    hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,0,?,1,?)", args!(now(), actor.agent_id, actor.task_id, format!("help:{kind}"), text));
    hive.log(actor.agent_id, actor.task_id, 0, "worker", &format!("Recorded ({kind}) note without background planner turn: {}", short(text, 300)));
    hive.bump();
    Ok("Legacy background Orchestrator planner is retired — Project Leads own execution directly (use spawn_subagent, add_tasks, ask_owner, or request_help(kind='approval'|'rescue')).".into())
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
