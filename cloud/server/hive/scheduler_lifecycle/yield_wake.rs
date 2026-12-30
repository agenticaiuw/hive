use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

impl Hive {
    pub(crate) fn can_lead_yield_to_subagents(&self, agent: i64, task: i64) -> bool {
        if agent <= 0 || self.is_subagent_task(agent, task) { return false; }
        let pools = self.session_subagent_pool_counts(task);
        if self.active_subagents_for_agent(agent) <= 0 && pools.total_running() <= 0 && pools.total_queued() <= 0 { return false; }
        if self.db.get("select 1 from messages where to_agent=? and seen=0 and kind in ('owner_steer','queued_owner') limit 1", args!(agent)).is_some() { return false; }
        let ts = now();
        let has_undelegated = self.db.all(
            "select t.id, t.status, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.mode='checklist' and t.status in ('open','working') and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later')",
            args!(agent, ts),
        ).into_iter().any(|r| {
            let cid = r["id"].as_i64().unwrap_or(0);
            cid > 0 && self.unresolved_deps(&self.task_deps(&r)).is_empty() && !self.has_active_or_pending_subagent_for_target(cid)
        });
        !has_undelegated
    }

    pub(crate) fn yield_lead_for_subagents(self: &Arc<Self>, agent: i64, task: i64, reply: &str, outcome: &str) {
        let ts = now();
        let is_ck_or_backed = self.db.get("select coalesce(mode,'worker') as mode from tasks where id=?", args!(task)).is_some_and(|r| s(&r["mode"]) == "checklist")
            || self.live_subagent_for_target_task(task, 0, false).is_some();
        let log_tid = if is_ck_or_backed { 0 } else { task };
        if !reply.trim().is_empty() {
            let prev = self.db.get("select text from log where agent_id=? and task_id=? and who='agent' order by id desc limit 1", args!(agent, log_tid)).map(|r| s(&r["text"])).unwrap_or_default();
            if prev.trim() != reply.trim() { self.log(agent, log_tid, 0, "agent", reply.trim()); }
        }
        if is_ck_or_backed {
            self.db.run(
                "update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null where id=? and status='working'",
                args!(task),
            );
        } else {
            let prog = if !reply.trim().is_empty() { format!("Waiting on subagents — {}", short(reply.trim(), 180)) } else { "Waiting on running subagents".into() };
            let out_s = outcome.trim();
            self.db.run(
                "update tasks set needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=?, outcome=case when ?!='' then ? else outcome end, updated=? where id=? and status='working'",
                args!(prog, out_s, out_s, ts, task),
            );
        }
        ops::expire_takeover_approvals(self, agent);
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
        self.close_agent_tabs(task, "lead_yield_subagents");
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
    }

    pub(crate) fn pending_unanswered_owner_message(&self, aid: i64, tid: i64) -> String {
        if aid <= 0 { return String::new(); }
        let last_reply = self.db.get("select coalesce(max(id), 0) as id from log where agent_id=? and who in ('agent','done','needs you','handoff')", args!(aid)).and_then(|r| r["id"].as_i64()).unwrap_or(0);
        let Some(row) = self.db.get("select at, text from log where agent_id=? and who='owner' and id>? order by id desc limit 1", args!(aid, last_reply)) else { return String::new(); };
        let (owner_at, owner_text) = (row["at"].as_i64().unwrap_or(0), s(&row["text"]).trim().to_string());
        if owner_text.is_empty() { return String::new(); }
        let req_id = (tid > 0).then(|| self.db.get("select coalesce(request_id,0) as rid from tasks where id=?", args!(tid)).and_then(|r| r["rid"].as_i64())).flatten().unwrap_or(0);
        let registered_task = self.db.get(
            "select 1 from tasks where id!=?1 and status!='dropped' and at>=?2 and (agent_id=?3 or (?4>0 and request_id=?4)) limit 1",
            args!(tid, owner_at, aid, req_id),
        ).is_some();
        if registered_task { return String::new(); }
        let delegated_sub = self.db.get(
            "select 1 from tasks t join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and t.at>=?2 and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?3) limit 1",
            args!(tid, owner_at, aid),
        ).is_some();
        if delegated_sub { return String::new(); }
        owner_text
    }

    pub(in crate::hive) fn wake_idle_lead_checklists(self: &Arc<Self>, wake_ts: i64, bp_defer: bool, woken_agents: &mut HashSet<i64>) {
        let _ = self.drain_ready_subagent_slots(0);
        for q in self.db.all("select distinct a.id, coalesce(a.task_id,0) as task_id from agents a join messages m on m.to_agent=a.id and m.seen=0 and m.kind in ('queued_event','owner_steer','queued_owner') where coalesce(a.kind,'')!='claude' and coalesce(a.role,'')!='external' and a.status in ('idle','done') and not exists (select 1 from tasks rt where rt.id=a.task_id and rt.status='idle' and coalesce(rt.progress,'') in ('Paused by owner.','Parked for later'))", &[]) {
            let (aid, rtid) = (q["id"].as_i64().unwrap_or(0), q["task_id"].as_i64().unwrap_or(0));
            if aid <= 0 || rtid <= 0 || self.is_agent_running(aid) || woken_agents.contains(&aid) { continue; }
            if self.drain_queued_messages(aid, rtid) { woken_agents.insert(aid); }
        }
        for a in self.db.all("select a.id from agents a where coalesce(a.kind,'')!='claude' and coalesce(a.role,'')!='external' and a.status in ('idle','done') and not exists (select 1 from tasks t where t.agent_id=a.id and coalesce(t.assignee,'agent')!='owner' and t.status='needs') and not exists (select 1 from tasks rt where rt.id=a.task_id and rt.status='idle' and coalesce(rt.progress,'') in ('Paused by owner.','Parked for later')) and exists (select 1 from tasks t left join requests r on r.id=t.request_id where t.agent_id=a.id and t.mode='checklist' and t.status='open' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?1 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?1 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later'))", args!(wake_ts)) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || self.is_agent_running(aid) || woken_agents.contains(&aid) { continue; }
            let is_lead = self.is_pure_lead_agent(aid) || self.active_subagents_for_agent(aid) > 0;
            if !is_lead && self.db.get("select 1 from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status='working' limit 1", args!(aid)).is_some() { continue; }
            let last_owner_msg = self.db.get("select coalesce(max(at),0) as at from log where agent_id=? and who='owner'", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let last_done_self = self.db.get("select coalesce(max(completed_at),0) as at from tasks where agent_id=? and status='done'", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let last_done_sub = self.db.get("select coalesce(max(t.completed_at),0) as at from tasks t join requests r on r.id=t.request_id where t.status='done' and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?)", args!(aid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let agent_change_at = last_owner_msg.max(last_done_self).max(last_done_sub);
            let mut to_wake: Vec<(i64, String)> = Vec::new();
            for t in self.db.all("select t.id, t.title, coalesce(t.updated,t.at,0) as updated, coalesce(t.project,'') as project, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.mode='checklist' and t.status='open' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') order by t.id", args!(aid, wake_ts)) {
                let tid = t["id"].as_i64().unwrap_or(0);
                if tid <= 0 || (bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"]))) || self.has_active_or_pending_subagent_for_target(tid) { continue; }
                let deps = self.task_deps(&t);
                if !self.unresolved_deps(&deps).is_empty() { continue; }
                let dep_done_at = deps.iter().filter_map(|&d| self.db.get("select coalesce(completed_at,0) as at from tasks where id=? and status='done'", args!(d)).and_then(|r| r["at"].as_i64())).max().unwrap_or(0);
                let change_at = t["updated"].as_i64().unwrap_or(0).max(dep_done_at).max(agent_change_at);
                let tag = format!("#{tid} (");
                let last_task_wake = self.db.get("select coalesce(max(at),0) as at from log where who in ('hive-dependency','scheduler') and (task_id=?1 or (agent_id=?2 and instr(text,?3)>0))", args!(tid, aid, tag)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
                if last_task_wake > 0 && change_at <= last_task_wake { continue; }
                to_wake.push((tid, short(s(&t["title"]).trim(), 80)));
            }
            if let Some((first_tid, _)) = to_wake.first() {
                let first_tid = *first_tid;
                let list = to_wake.iter().take(5).map(|(id, tl)| format!("#{id} ({tl})")).collect::<Vec<_>>().join(", ");
                let more = if to_wake.len() > 5 { format!(" (+{} more)", to_wake.len() - 5) } else { String::new() };
                let noun = if to_wake.len() == 1 { "task is" } else { "tasks are" };
                let msg = format!("Unblocked checklist {noun} ready: {list}{more} — start or delegate now.");
                if woken_agents.insert(aid) { let _ = self.message_task(first_tid, 0, &msg, "hive-dependency"); }
            }
        }
    }

    pub(crate) fn raw_assigned_target_tasks(&self, task_id: i64) -> Vec<i64> {
        if task_id <= 0 { return Vec::new(); }
        let Some(raw_ctx) = self
            .db
            .get("select coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id))
            .map(|r| s(&r["ctx"]))
        else { return Vec::new(); };
        let ctx: Value = serde_json::from_str(&raw_ctx).unwrap_or(Value::Null);
        let mut out = Self::parse_depends_on(&ctx["target_tasks"]);
        if let Some(bt) = ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && !out.contains(&n)) { out.insert(0, bt); }
        out
    }

    /// Strict 1:1 target binding: returns at most one primary target task ID for a subagent.
    pub fn assigned_target_tasks(&self, task_id: i64) -> Vec<i64> {
        self.raw_assigned_target_tasks(task_id).into_iter().take(1).collect()
    }

    pub(crate) fn is_assigned_target_task(&self, subagent_task_id: i64, target_task_id: i64) -> bool {
        if subagent_task_id <= 0 || target_task_id <= 0 { return false; }
        let assigned = self.assigned_target_tasks(subagent_task_id);
        if !assigned.contains(&target_task_id) { return false; }
        let Some(parent_tid) = self.db.get(
            "select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?",
            args!(subagent_task_id),
        ).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0) else {
            return false;
        };
        let parent_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from tasks where id=?", args!(parent_tid));
        let target_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(mode,'worker') as mode from tasks where id=?", args!(target_task_id));
        match (parent_row, target_row) {
            (Some(pr), Some(tr)) => {
                matches!(s(&tr["mode"]).as_str(), "checklist" | "direct" | "worker")
                    && ((pr["aid"].as_i64().unwrap_or(0) > 0 && pr["aid"] == tr["aid"])
                        || (pr["rid"].as_i64().unwrap_or(0) > 0 && pr["rid"] == tr["rid"]))
            }
            _ => false,
        }
    }
}
