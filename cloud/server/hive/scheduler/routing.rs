use super::{MAX_CONCURRENT_READERS, MAX_CONCURRENT_WRITERS};
use crate::hive::scheduler_lifecycle::SubagentPoolCounts;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

impl Hive {
    pub(crate) fn session_active_subagents(&self, parent_agent_id: i64, parent_task_id: i64) -> Vec<Value> {
        if parent_agent_id <= 0 && parent_task_id <= 0 { return Vec::new(); }
        if parent_agent_id > 0 {
            self.db.all(
                "select t.id, t.title, t.status, substr(coalesce(t.progress,''),1,140) as progress from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?2) order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 else 3 end, t.id asc limit 12",
                args!(parent_task_id, parent_agent_id),
            )
        } else {
            self.db.all(
                "select t.id, t.title, t.status, substr(coalesce(t.progress,''),1,140) as progress from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=? order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 else 3 end, t.id asc limit 12",
                args!(parent_task_id),
            )
        }
    }

    pub(crate) fn backpressure_deferred(&self) -> bool {
        !self.is_stub() && matches!(self.backpressure_decision(false), crate::vitals::BackpressureDecision::Defer { .. })
    }

    pub(crate) fn backpressure_deferred_for_project(&self, project: &str) -> bool {
        !self.is_stub() && matches!(self.backpressure_decision_for_project(false, project), crate::vitals::BackpressureDecision::Defer { .. })
    }

    pub(super) fn sweep_unseen_native_steers(self: &Arc<Self>) {
        for m in self.db.all("select distinct m.to_agent, m.to_task from messages m join agents a on a.id=m.to_agent where m.seen=0 and m.kind in ('owner_steer','queued_owner') and a.kind!='claude' and coalesce(a.role,'')!='external'", &[]) {
            let (aid, tid) = (m["to_agent"].as_i64().unwrap_or(0), m["to_task"].as_i64().unwrap_or(0));
            if aid <= 0 || self.is_agent_running(aid) { continue; }
            let eff = if tid > 0 { tid } else { self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|r| r["tid"].as_i64()).unwrap_or(0) };
            if eff > 0 { let _ = self.drain_queued_messages(aid, eff); }
        }
    }

    pub(crate) fn promote_queued_subagents(self: &Arc<Self>, parent_task_id: i64) -> usize {
        if parent_task_id <= 0 { return 0; }
        let parent_row = self.db.get("select coalesce(agent_id,0) as aid, coalesce(project,'') as proj from tasks where id=?", args!(parent_task_id));
        let (parent_aid, parent_proj) = parent_row.map(|r| (r["aid"].as_i64().unwrap_or(0), s(&r["proj"]))).unwrap_or((0, String::new()));
        if self.backpressure_deferred_for_project(&parent_proj) { return 0; }
        let mut pools = self.session_subagent_pool_counts(parent_task_id);
        if pools.running_writers >= MAX_CONCURRENT_WRITERS && pools.running_readers >= MAX_CONCURRENT_READERS { return 0; }
        let ts = now();
        let queued = self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.resume_at,0) as resume_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at from tasks t join requests r on r.id=t.request_id where t.status='queued' and coalesce(t.mode,'worker')!='checklist' and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1 or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?2) or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer) in (select id from tasks where agent_id=?2)))) order by t.id asc",
            args!(parent_task_id, parent_aid),
        );
        let mut promoted = 0usize;
        for row in queued {
            let cid = row["id"].as_i64().unwrap_or(0);
            if cid <= 0 || row["run_at"].as_i64().unwrap_or(0) > ts || row["resume_at"].as_i64().unwrap_or(0) > ts || !self.unresolved_deps(&self.task_deps(&row)).is_empty() || crate::hive::catchup_view::backing_target_has_unmet_deps(self, cid) {
                continue;
            }
            let ro = self.is_readonly_subagent_task(cid);
            if pools.running_for(ro) >= SubagentPoolCounts::cap_for(ro) { continue; }
            if row["agent_id"].as_i64().unwrap_or(0) > 0 {
                if self.resume_task(cid).is_ok() {
                    if ro { pools.running_readers += 1; } else { pools.running_writers += 1; }
                    promoted += 1;
                }
                continue;
            }
            self.db.run("update tasks set status='open', agent_id=null, resume_at=0, progress='', updated=? where id=? and status='queued'", args!(ts, cid));
            self.log(0, cid, 0, "hive", "Subagent slot opened — starting queued subagent now.");
            if ro { pools.running_readers += 1; } else { pools.running_writers += 1; }
            promoted += 1;
            if self.is_stub() { self.start_agent(cid); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(cid)); }
        }
        if promoted > 0 { self.bump(); }
        promoted
    }

    pub fn external_check_in(&self, agent: i64) {
        if agent <= 0 || !self.is_external_agent(agent) || self.is_worker_running(agent) { return; }
        self.note_external_active(agent);
        let (ts, was_idle) = (now(), self.db.get("select status from agents where id=? and (kind='claude' or role='external')", args!(agent)).is_some_and(|r| s(&r["status"]) != "working"));
        self.db.run("update agents set task_id=coalesce((select id from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('working','open','idle') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by case status when 'working' then 0 when 'open' then 1 else 2 end, id desc limit 1), task_id) where id=? and (kind='claude' or role='external') and not exists (select 1 from tasks where id=agents.task_id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''))", args!(agent));
        self.db.run("update agents set status='working', updated=? where id=? and (kind='claude' or role='external') and exists (select 1 from tasks where agent_id=agents.id and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''))", args!(ts, agent));
        self.db.run("update tasks set status='working', updated=? where agent_id=? and id=(select task_id from agents where id=?) and coalesce(assignee,'agent')!='owner' and status in ('open','idle','working') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(ts, agent, agent));
        if was_idle { self.bump(); }
    }

    pub fn external_idle(self: &Arc<Self>, agent: i64) {
        if agent <= 0 || !self.is_external_agent(agent) || self.is_worker_running(agent) { return; }
        self.clear_external_active(agent);
        let done_tids: Vec<i64> = self.db.all("select id from tasks where agent_id=? and status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''", args!(agent))
            .into_iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        if !done_tids.is_empty() { self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where agent_id=? and status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!=''", args!(agent)); }
        self.db.run("update tasks set status='idle', updated=? where agent_id=? and status='working' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='')", args!(now(), agent));
        self.db.run("update agents set status='idle', updated=? where id=? and (kind='claude' or role='external') and status='working'", args!(now(), agent));
        self.release_all(agent);
        for tid in done_tids { self.unblock_dependents(tid); }
        if let Some(m) = self.db.get("select m.id, m.to_task, m.text, a.name from messages m join agents a on a.id=m.to_agent where m.to_agent=? and m.kind='inbox' and m.seen=0 order by m.id desc limit 1", args!(agent)) {
            #[cfg(not(test))] self.schedule_external_resume(&s(&m["name"]), m["to_task"].as_i64().unwrap_or(0), m["id"].as_i64().unwrap_or(0), &s(&m["text"]), true);
            #[cfg(test)] let _ = m;
        } else { let _ = self.maybe_nudge_abandoned_external_tasks(agent); }
    }

    pub fn notify_agent_event(self: &Arc<Self>, agent: i64, task_id: i64, event: &str, text: &str) {
        let aid = if agent > 0 { agent } else { self.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0) };
        if aid <= 0 { return; }
        let Some(a) = self.db.get("select role, kind, name, status from agents where id=?", args!(aid)) else { return };
        if s(&a["role"]) == "external" || s(&a["kind"]) == "claude" {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let msg_text = format!("[{event}] {text}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(now(), aid, task_id, &msg_text));
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
        } else if task_id > 0 && !self.running.lock().unwrap().contains_key(&aid) {
            let _ = self.message_task(task_id, 0, text, "owner");
        } else {
            if task_id > 0 && event == "approval" {
                if !self.is_dup_owner_msg(task_id, text, "queue") && !self.is_dup_owner_msg(task_id, text, "msg") {
                    self.log(aid, task_id, 0, "owner", text);
                    self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'owner_steer',1,?,0)", args!(now(), aid, task_id, text.trim()));
                }
            } else if task_id > 0 {
                self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)", args!(now(), aid, task_id, format!("[{event}] {text}")));
            }
            self.bump();
        }
    }

    pub(crate) fn has_unanswered_owner_messages(&self, tid: i64, aid: i64) -> bool {
        let (task_aid, mode, completed_at, outcome_at, has_outcome) = self.db.get(
            "select coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode, coalesce(completed_at,0) as completed_at, coalesce(outcome_at,0) as outcome_at, trim(coalesce(outcome,'')) as outcome from tasks where id=?",
            args!(tid),
        ).map(|r| (r["agent_id"].as_i64().unwrap_or(0), s(&r["mode"]), r["completed_at"].as_i64().unwrap_or(0), r["outcome_at"].as_i64().unwrap_or(0), !s(&r["outcome"]).is_empty()))
            .unwrap_or((aid, String::new(), 0, 0, false));
        // Verified completions (completed_at > 0 && non-empty outcome) are settled: explicit reopens clear completed_at=0.
        if completed_at > 0 && has_outcome { return false; }
        let (eff_aid, answered_at, is_ck) = (if aid > 0 { aid } else { task_aid }, completed_at.max(outcome_at), i64::from(mode == "checklist"));
        self.db.get("select 1 from messages m where m.kind in ('inbox','owner_steer') and m.seen=0 and m.at>?3 and (m.to_task=?1 or (m.to_task=0 and ?2>0 and m.to_agent=?2)) limit 1", args!(tid, eff_aid, answered_at)).is_some()
            || self.db.get("select 1 from log l join tasks t on t.id=l.task_id where l.task_id=?1 and l.who='owner' and l.at>?2 and l.id>coalesce((select max(id) from log a where a.task_id=?1 and a.who in ('agent','done')),0) and (exists (select 1 from log a where a.task_id=?1 and a.who in ('agent','done')) or l.at>coalesce(t.at,0)+1000 or trim(coalesce(l.text,''))!=trim(coalesce(t.quote,''))) and not (?3=1 and ?4>0 and exists (select 1 from tasks s where s.agent_id=?4 and s.id!=?1 and s.status!='dropped' and coalesce(s.assignee,'agent')!='owner' and coalesce(s.at,0)>=l.at)) limit 1", args!(tid, answered_at, is_ck, eff_aid)).is_some()
    }

    pub(in crate::hive) fn is_dup_owner_msg(&self, task_id: i64, text: &str, scope: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() { return false; }
        let key = format!("owner_dedup:{scope}:{task_id}:{}", crate::util::hash(trimmed));
        let mut g = self.sent_ids.lock().unwrap();
        g.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        if g.get(&key).is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(5)) { return true; }
        let q = if scope == "queue" { "select 1 from messages where to_task=? and kind='queued_owner' and seen=0 and trim(text)=? and at>=? limit 1" } else { "select 1 from log where task_id=? and who='owner' and trim(text)=? and at>=? limit 1" };
        if self.db.get(q, args!(task_id, trimmed, now() - 5_000)).is_some() { return true; }
        if g.len() >= 512 { g.clear(); }
        g.insert(key, (std::time::Instant::now(), json!(true)));
        false
    }

    pub(crate) fn active_subagents_for_agent(&self, aid: i64) -> i64 {
        if aid <= 0 { return 0; }
        self.db.get("select count(*) as n from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?1)", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0)
    }

    pub(crate) fn agent_checklist_rows(&self, aid: i64, exclude_tid: i64, include_open: bool) -> Vec<Value> {
        let st_sql = if include_open { "t.status in ('working','open')" } else { "t.status='working'" };
        let ord_sql = if include_open { "case t.status when 'working' then 0 else 1 end, t.id asc limit 12" } else { "coalesce(nullif(t.started_at,0), t.at, 0) asc, t.id asc" };
        self.db.all(&format!("select t.id, t.title, t.status, coalesce(t.at,0) as at, coalesce(t.started_at,0) as started_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, coalesce((select max(at) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as last_log_at, coalesce((select count(*) from log where task_id=t.id and who not in ('hive','context','cite','hive-nudge')), 0) as work_logs from tasks t where t.agent_id=? and t.id!=? and {st_sql} and coalesce(t.mode,'worker')='checklist' and coalesce(t.assignee,'agent')!='owner' and not (coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='') order by {ord_sql}"), args!(aid, exclude_tid))
    }
}
