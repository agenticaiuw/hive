//! Scheduler agent dispatch, follow-up resolution and owner message queue delivery.
use super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(super) fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        let (raw, bare) = crate::db::ops::session_args(name);
        let sql = format!(
            "select a.id from agents a where coalesce(a.role,'')!='subagent' and {} order by case when exists (select 1 from projects p where p.lead_agent_id=a.id) then 0 else 1 end, (select count(*) from tasks t where t.agent_id=a.id and t.status!='dropped') desc, a.id desc limit 1",
            crate::db::ops::SESSION_NAME_SQL
        );
        if let Some(a) = self.db.get(&sql, args!(raw, bare)) {
            let id = a["id"].as_i64().unwrap_or(0);
            if self.is_worker_running(id) || self.is_hive_managed_worker(id) {
                self.db.run("update agents set updated=?1 where id=?2", args!(now(), id));
            } else {
                self.db.run("update agents set task_id=case when ?1>0 then ?1 else task_id end, role='external', kind='claude', status='working', updated=?2 where id=?3", args!(task, now(), id));
            }
            return id;
        }
        self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'working',?,?)", args!(task, name, now(), now()))
    }

    fn ready_for_task(&self, agent: i64) -> bool {
        self.db.get("select 1 from agents a join tasks t on t.id=a.task_id where a.id=? and a.status in ('idle','done') and t.status='done'", args!(agent)).is_some()
            && !self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn start_agent(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let Some(task) = self.db.get("select * from tasks where id=?", args!(task_id)) else {
            return;
        };
        if s(&task["assignee"]) == "owner" || !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued" | "waiting_on")
            || (task["agent_id"].as_i64().is_some() && s(&task["status"]) == "working") { return; }
        let selection = self.resolve_engine(&s(&task["provider"])).and_then(|eng| {
            let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
            Ok((eng, model, effort))
        });
        let (eng, resolved_m, effort) = match selection {
            Ok(selection) => selection,
            Err(e) => {
                self.db.run(
                    "update tasks set status='needs', needs_is_error=1, needs_kind='error', why=?, need='Sign in on Accounts or choose another AI provider.', updated=? where id=?",
                    args!(e.clone(), now(), task_id),
                );
                self.log(0, task_id, 0, "hive", &e);
                self.bump();
                return;
            }
        };
        let kind = Self::worker_kind_for(&eng);
        let model = super::model_family(&eng, &resolved_m);
        let owner = task["agent_id"].as_i64().or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self.db.get("select 1 from agents where id=? and kind=? and coalesce(role,'')!='external'", args!(cont, kind)).is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        if owner.is_some_and(|aid| self.is_external_agent(aid)) {
            return;
        }
        let agent = if let Some(aid) = owner {
            let own = self.db.get("select task_id, status from agents where id=?", args!(aid)).is_some_and(|r| r["task_id"].as_i64() == Some(task_id) && matches!(s(&r["status"]).as_str(), "idle" | "done"));
            if !own || self.running.lock().unwrap().contains_key(&aid) {
                self.db.run("update tasks set agent_id=?, status='queued' where id=?", args!(aid, task_id));
                if !self.ready_for_task(aid) { self.bump(); return; }
            }
            self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            aid
        } else {
            let role = super::project_lead::worker_role_for_task(self, &task);
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,?,?,'working',?,?,?,?)",
                args!(task_id, kind, role, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        let ts = now();
        let upd = if owner.is_some() { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?" } else { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and agent_id is null" };
        self.db.run(upd, args!(agent, ts, ts, task_id));
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }

    pub(crate) fn resolve_followup_task_id(&self, request_id: i64, agent_id: i64, text: &str) -> i64 {
        let rows = if agent_id > 0 {
            self.db.all(
                "select id, title, status, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where (agent_id=? or (request_id=? and request_id>0)) and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(agent_id, request_id),
            )
        } else if request_id > 0 {
            self.db.all(
                "select id, title, status, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where request_id=? and mode in ('checklist','external') and status!='dropped' order by id desc limit 60",
                args!(request_id),
            )
        } else {
            return 0;
        };
        if rows.is_empty() { return 0; }
        // 1. Explicit `Follow up on “Title”` or `Follow up on "Title"` quote line.
        for line in text.lines() {
            let trimmed = line.trim().trim_start_matches('>').trim();
            let tlow = trimmed.to_ascii_lowercase();
            if let Some(idx) = tlow.find("follow up on ") {
                let raw_t = trimmed[idx + "follow up on ".len()..]
                    .trim()
                    .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '`'))
                    .trim()
                    .to_ascii_lowercase();
                if raw_t.len() >= 6 {
                    if let Some(hit) = rows.iter().find(|r| {
                        let rt = s(&r["title"]).trim().to_ascii_lowercase();
                        !rt.is_empty() && (rt == raw_t || rt.contains(&raw_t) || raw_t.contains(&rt))
                    }) {
                        return hit["id"].as_i64().unwrap_or(0);
                    }
                }
            }
        }
        // 2. Quoted text (`> ...`) matching a waiting (`needs`) or completed checklist task's title/why/need/outcome.
        let quoted_lines: Vec<String> = text.lines()
            .filter_map(|l| l.trim().strip_prefix('>').map(|r| r.trim().to_ascii_lowercase()))
            .filter(|q| q.len() >= 18)
            .collect();
        if !quoted_lines.is_empty() {
            for prefer_needs in [true, false] {
                for r in &rows {
                    if prefer_needs && s(&r["status"]) != "needs" { continue; }
                    let hay = format!("{}\n{}\n{}\n{}", s(&r["title"]), s(&r["why"]), s(&r["need"]), s(&r["outcome"])).to_ascii_lowercase();
                    if quoted_lines.iter().any(|q| {
                        let needle = match q.char_indices().nth(80) { Some((i, _)) => &q[..i], None => q.as_str() };
                        hay.contains(needle)
                    }) {
                        return r["id"].as_i64().unwrap_or(0);
                    }
                }
            }
        }
        0
    }

    pub(crate) fn is_agent_running(&self, agent: i64) -> bool {
        agent > 0 && self.running.lock().unwrap().contains_key(&agent)
    }

    pub(crate) fn is_task_agent_running(&self, task_id: i64) -> bool {
        if task_id <= 0 { return false; }
        let Some(aid) = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()) else {
            return false;
        };
        self.is_agent_running(aid)
    }

    pub fn list_queued_messages(&self, task_id: i64) -> Vec<Value> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if aid > 0 { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and (to_task=? or to_agent=?) order by id asc", args!(task_id, aid)) }
        else { self.db.all("select id, at, from_task as follows_up_task_id, text from messages where kind='queued_owner' and seen=0 and to_task=? order by id asc", args!(task_id)) }
    }

    pub fn queue_owner_message(self: &Arc<Self>, task_id: i64, text: &str, follows_up_task_id: i64) -> Result<Value, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() { return Err("Give a message to queue.".into()); }
        let task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let a = (aid > 0).then(|| self.db.get("select * from agents where id=?", args!(aid))).flatten();
        let active_worker = a.as_ref().is_some_and(|ag| {
            let role = s(&ag["role"]);
            let is_busy_status = s(&task["status"]) == "working" || s(&ag["status"]) == "working";
            let is_running = self.running.lock().unwrap().contains_key(&aid);
            is_busy_status && (is_running || role == "external" || s(&ag["kind"]) == "claude" || self.is_stub())
        });
        if !active_worker {
            self.message_task_with_followup(task_id, 0, trimmed, "owner", follows_up_task_id)?;
            return Ok(json!({"ok": true, "queued": false, "queued_messages": self.list_queued_messages(task_id)}));
        }
        if self.is_dup_owner_msg(task_id, trimmed, "queue") {
            return Ok(json!({"ok": true, "queued": true, "queued_messages": self.list_queued_messages(task_id)}));
        }
        let mid = self.db.run(
            "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'queued_owner',1,?,0)",
            args!(now(), follows_up_task_id, aid, task_id, trimmed),
        );
        self.bump();
        Ok(json!({"ok": true, "queued": true, "id": mid, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub fn cancel_queued_message(&self, task_id: i64, msg_id: i64) -> Result<Value, String> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        if self.db.get("select id from messages where id=? and kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?))", args!(msg_id, task_id, aid, aid)).is_none() { return Err("Queued message not found.".into()); }
        self.db.run("update messages set seen=1 where id=?", args!(msg_id));
        self.bump();
        Ok(json!({"ok": true, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub fn send_queued_message_now(self: &Arc<Self>, task_id: i64, msg_id: i64) -> Result<Value, String> {
        let aid = self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let row = self.db.get("select id, from_task, text from messages where id=? and kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?))", args!(msg_id, task_id, aid, aid)).ok_or("Queued message not found.")?;
        self.db.run("update messages set seen=1 where id=?", args!(msg_id));
        self.message_task_with_followup(task_id, 0, &s(&row["text"]), "owner", row["from_task"].as_i64().unwrap_or(0))?;
        Ok(json!({"ok": true, "queued_messages": self.list_queued_messages(task_id)}))
    }

    pub(super) fn drain_queued_messages(self: &Arc<Self>, agent: i64, task_id: i64) -> bool {
        if self.is_agent_running(agent) { return false; }
        let rows = self.db.all(
            "select id, kind, from_task, text from messages where kind in ('queued_owner','queued_event') and seen=0 and (to_task=? or (? > 0 and to_agent=?)) order by id asc",
            args!(task_id, agent, agent),
        );
        if rows.is_empty() { return false; }
        let (mut owner_msgs, mut event_msgs, mut last_fu) = (Vec::new(), Vec::new(), 0i64);
        for r in &rows {
            let mid = r["id"].as_i64().unwrap_or(0);
            self.db.run("update messages set seen=1 where id=?", args!(mid));
            let txt = s(&r["text"]);
            if txt.trim().is_empty() { continue; }
            if s(&r["kind"]) == "queued_owner" {
                owner_msgs.push(txt);
                let fu = r["from_task"].as_i64().unwrap_or(0);
                if fu > 0 { last_fu = fu; }
            } else {
                event_msgs.push(txt);
            }
        }
        if owner_msgs.is_empty() && event_msgs.is_empty() { self.bump(); return false; }
        if !owner_msgs.is_empty() {
            if !event_msgs.is_empty() {
                owner_msgs.push(format!("[Queued internal updates]\n{}", event_msgs.join("\n")));
            }
            let _ = self.message_task_with_followup(task_id, 0, &owner_msgs.join("\n\n"), "owner", last_fu);
        } else {
            let _ = self.message_task(task_id, 0, &event_msgs.join("\n\n"), "handoff");
        }
        true
    }

    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        self.message_task_with_followup(task_id, request, text, from, 0)
    }

    pub fn message_task_with_followup(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64) -> Result<(), String> {
        self.message_task_with_delivery(task_id, request, text, from, follows_up_task_id, false)
    }

    pub fn message_task_with_delivery(self: &Arc<Self>, mut task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, desktop_delivered: bool) -> Result<(), String> {
        let mut task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        if s(&task["status"]) == "dropped" && from != "owner" { return Ok(()); }
        if from == "owner" && self.is_dup_owner_msg(task_id, text, "msg") { return Ok(()); }
        let (req_id, mut agent_opt) = (task["request_id"].as_i64().unwrap_or(request), task["agent_id"].as_i64());
        if from == "owner" {
            let explicit = if follows_up_task_id > 0 { follows_up_task_id } else if text.starts_with("Clarification selected:") { 0 } else { self.resolve_followup_task_id(req_id, agent_opt.unwrap_or(0), text) };
            if explicit > 0 {
                if let Some(aid) = agent_opt { self.with_evidence_mut(aid, |ev| ev.pending_follows_up = explicit); }
                if explicit != task_id { if let Some(ft) = self.db.get("select * from tasks where id=?", args!(explicit)) { let fa = ft["agent_id"].as_i64(); if fa == agent_opt || fa.is_none() || (req_id > 0 && ft["request_id"].as_i64() == Some(req_id)) { task_id = explicit; task = ft; if fa.is_some() { agent_opt = fa; } } } }
            }
        }
        let dep_dropped = self.task_deps(&task).into_iter().any(|dep| self.db.get("select status from tasks where id=?", args!(dep)).is_some_and(|r| s(&r["status"]) == "dropped"));
        if dep_dropped && from == "owner" && text.starts_with("Clarification selected: Drop this task") { self.drop_task(task_id); return Ok(()); }
        let Some(agent) = agent_opt else {
            self.log(0, task_id, request, from, text);
            let ts = now();
            if (dep_dropped && from == "owner") || matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done" | "queued" | "waiting_on") {
                self.db.run(if dep_dropped { "update tasks set status='open', depends_on=0, depends_on_json='', why=null, need=null, updated=? where id=?" } else { "update tasks set status='open', why=null, need=null, updated=? where id=?" }, args!(ts, task_id));
            } else { self.db.run("update tasks set updated=? where id=?", args!(ts, task_id)); }
            if from == "owner" { self.db.run("update tasks set reviewed_at=0 where id=?", args!(task_id)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
            self.bump();
            return Ok(());
        };
        if dep_dropped && (from == "owner" || matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "done")) { self.db.run("update tasks set depends_on=0, depends_on_json='' where id=?", args!(task_id)); }
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let is_ext_agent = s(&a["role"]) == "external" || s(&a["kind"]) == "claude";
        // Non-blocking orchestrator invariant (#4191): NEVER abort/kill an active native worker turn
        // or its running child subagents when a new owner prompt or handoff arrives; acquire
        // `assignments` so the running check is atomic and queue cleanly until the active turn ends.
        if !is_ext_agent && !matches!(from, "orchestrator" | "hive") {
            let _lock = self.assignments.lock().unwrap();
            if self.is_agent_running(agent) {
                let ts = now();
                if from == "owner" {
                    if !self.is_dup_owner_msg(task_id, text, "queue") {
                        self.db.run(
                            "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'queued_owner',1,?,0)",
                            args!(ts, follows_up_task_id, agent, task_id, text.trim()),
                        );
                    }
                } else {
                    self.log(agent, task_id, request, from, text);
                    self.db.run(
                        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)",
                        args!(ts, agent, task_id, format!("[{from}] {}", text.trim())),
                    );
                }
                self.bump();
                return Ok(());
            }
        }
        self.log(agent, task_id, request, from, text);
        let (was_needs, ts) = (s(&task["status"]) == "needs", now());
        let mode = s(&task["mode"]);
        let has_completed_deliverable = s(&task["status"]) == "done"
            || (task["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&task["outcome"]).trim().is_empty());
        let has_other_task = a["task_id"].as_i64().filter(|&n| n > 0).is_some_and(|n| n != task_id)
            || self.db.get("select 1 from tasks where agent_id=? and id!=? and status!='dropped' and coalesce(assignee,'agent')!='owner' and (status in ('working','open','needs','waiting_on') or id>?) limit 1", args!(agent, task_id, task_id)).is_some();
        let explicit_target_reopen = (follows_up_task_id > 0 && follows_up_task_id == task_id) || text.starts_with("Clarification selected:");
        let is_done_item = has_completed_deliverable
            && (mode == "checklist" || (has_other_task && !explicit_target_reopen));
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let has_unmet = s(&task["status"]) == "waiting_on" || !self.unresolved_deps(&self.task_deps(&task)).is_empty();
            self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
            if !has_unmet && !is_done_item {
                let sql = if was_needs { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status in ('needs','done','dropped','idle')" } else { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=? and status in ('needs','done','dropped','idle')" };
                self.db.run(sql, args!(ts, task_id));
            }
            if from == "owner" {
                if !is_done_item {
                    self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
                }
                ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
            }
            if desktop_delivered { self.bump(); return Ok(()); }
            let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
            let msg_text = format!("From {from} about task #{task_id}: {text}{reminder}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, task_id, &msg_text));
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
            return Ok(());
        }
        if from == "handoff" && was_needs {
            self.db.run("update tasks set updated=? where id=?", args!(ts, task_id));
            self.bump();
            return Ok(());
        }
        if !is_done_item && matches!(s(&task["status"]).as_str(), "idle" | "needs" | "done" | "dropped" | "queued" | "waiting_on" | "error" | "failed") {
            let sql = if was_needs { "update tasks set status='working', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, view_rev=coalesce(view_rev,0)+1, updated=? where id=?" } else { "update tasks set status='working', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?" };
            self.db.run(sql, args!(ts, task_id));
        }
        if from == "owner" {
            if !is_done_item {
                self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where id=?1 or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
            }
            ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
        }
        let (root_tid, is_ck) = (a["task_id"].as_i64().unwrap_or(0), s(&task["mode"]) == "checklist");
        if is_ck && root_tid > 0 && root_tid != task_id {
            // Never hijack an unrelated or stale session root task back to 'working';
            // only wake the agent row below while keeping the target checklist item active.
        } else if a["task_id"] != task["id"] {
            let busy = self.running.lock().unwrap().contains_key(&agent) || s(&a["status"]) == "working";
            if busy && !is_done_item {
                self.db.run("update tasks set status='queued', updated=? where id=?", args!(ts, task_id));
                self.bump();
                return Ok(());
            }
            if !is_done_item {
                self.db.run("update agents set task_id=?, updated=? where id=?", args!(task_id, ts, agent));
            }
        }
        let _lock = self.assignments.lock().unwrap();
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        self.bump();
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.with_evidence_mut(agent, |ev| { ev.gate_rejections = 0; ev.last_gate_tag.clear(); });
        let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id { format!("Message from {from} about task #{task_id}: {text}{reminder}") } else { format!("Message from {from}: {text}{reminder}") };
        self.spawn_turn(agent, prompt);
        Ok(())
    }

    fn prepare_owner_redirect_reminder(&self, agent: i64, task_id: i64, _ts: i64) -> String {
        let rows = self.agent_checklist_rows(agent, task_id, true);
        if rows.is_empty() { return String::new(); }
        let mut items = Vec::with_capacity(rows.len());
        for r in rows {
            let (sid, sst) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]));
            if sid <= 0 { continue; }
            // Never demote or stop active `working` tasks when a new owner prompt arrives (#4191).
            items.push(format!("#{sid} \"{}\" ({sst})", short(s(&r["title"]).trim(), 60)));
        }
        if items.is_empty() { String::new() } else { format!("\n\n[Active/interrupted session tasks — do NOT stop or silently abandon: {}; keep active tasks running, delegate via spawn_subagent, or explicitly complete/pause them]", items.join(", ")) }
    }

    pub fn update_task_config(self: &Arc<Self>, tid: i64, b: &Value) -> Result<Value, String> {
        if b["provider"].is_null() && b["model"].is_null() && b["effort"].is_null() && !s(&b["title"]).trim().is_empty() {
            if self.db.get("select 1 from tasks where id=?", args!(tid)).is_none() { return Err("No such task.".into()); }
            let title = short(s(&b["title"]).trim(), 96);
            self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(title.clone(), now(), tid));
            self.bump(); return Ok(json!({"ok":true,"title":title,"resumed":false}));
        }
        let (aid, canon_prov, stored_m, effort, resume_mode) = {
            let _lock = self.assignments.lock().unwrap();
            let Some(t) = self.db.get("select id,agent_id,status,provider,model,effort from tasks where id=?", args!(tid)) else { return Err("No such task.".into()); };
            let old_prov = s(&t["provider"]);
            let req_prov = { let p = s(&b["provider"]); if !p.trim().is_empty() { p.trim().into() } else { old_prov.clone() } };
            let eng = self.resolve_engine(&req_prov)?;
            let canon_prov = Self::engine_id(&eng);
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            let old_agent = (aid > 0).then(|| self.db.get("select kind, role from agents where id=?", args!(aid))).flatten();
            let is_external = old_agent.as_ref().is_some_and(|a| s(&a["role"]) == "external");
            let new_kind = Self::worker_kind_for(&eng);
            let prov_changed = !old_prov.eq_ignore_ascii_case(canon_prov) || old_agent.as_ref().is_some_and(|a| !is_external && s(&a["kind"]) != new_kind);
            let raw_m = if !b["model"].is_null() { s(&b["model"]) } else if prov_changed { String::new() } else { s(&t["model"]) };
            let raw_e = if !b["effort"].is_null() { s(&b["effort"]) } else { s(&t["effort"]) };
            let (resolved_m, effort) = self.resolve_worker_selection(&eng, &raw_m, &raw_e)?;
            let stored_m = super::model_family(&eng, &resolved_m).to_owned();
            // Keep automatic requests unpinned across account changes and preserve explicit IDs.
            let requested = raw_m.trim();
            let new_title = s(&b["title"]);
            if !new_title.trim().is_empty() {
                self.db.run("update tasks set title=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(short(new_title.trim(), 96), now(), tid));
            }
            self.db.run("update tasks set provider=?, model=?, effort=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(canon_prov, requested, effort, now(), tid));
            if aid > 0 && !is_external {
                if prov_changed { self.db.run("update agents set kind=?, model=?, effort=?, thread=NULL, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
                else { self.db.run("update agents set kind=?, model=?, effort=?, updated=? where id=? or task_id=?", args!(new_kind, stored_m, effort, now(), aid, tid)); }
            }
            let st = s(&t["status"]);
            let cfg_changed = prov_changed || requested != s(&t["model"]) || effort != s(&t["effort"]);
            let want_resume = b["resume"].as_bool().unwrap_or(cfg_changed);
            let mode = if want_resume && !is_external && (matches!(st.as_str(), "needs" | "queued" | "idle" | "error" | "failed") || (st == "working" && cfg_changed)) {
                self.db.run("update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=NULL, need=NULL, progress='', status=?, updated=? where id=?", args!(if aid > 0 { "working" } else { "open" }, now(), tid));
                if aid > 0 { self.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); 1u8 } else { 2u8 }
            } else { 0u8 };
            (aid, canon_prov, stored_m, effort, mode)
        };
        let lbl = crate::setup::label(canon_prov);
        if resume_mode == 1 {
            self.kill_running(aid);
            self.bump_runner_epoch(aid);
            self.log(aid, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — resuming."));
            self.spawn_turn(aid, format!("Model/provider switched to {lbl} ({stored_m} · {effort}) — continue your task right where you left off."));
        } else if resume_mode == 2 {
            self.log(0, tid, 0, "hive", &format!("Switched to {lbl} ({stored_m} · {effort}) — starting now."));
            let me = self.clone();
            std::thread::spawn(move || me.start_agent(tid));
        }
        self.bump();
        Ok(json!({"ok":true,"provider":canon_prov,"model":stored_m,"effort":effort,"resumed":resume_mode > 0}))
    }
}
