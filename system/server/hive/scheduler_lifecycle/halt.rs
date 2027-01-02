use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use std::sync::Arc;

impl Hive {
    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self.db.get("select status, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        if s(&t["assignee"]) == "owner" { return Ok(()); }
        if !matches!(s(&t["status"]).as_str(), "queued" | "waiting_on") { return Err(format!("it's {}, not waiting", s(&t["status"]))); }
        self.db.run("update tasks set agent_id=null, status='open', updated=? where id=?", args!(now(), task_id));
        self.bump();
        Ok(())
    }

    pub(in crate::hive) fn halt_task_locked(self: &Arc<Self>, task_id: i64, drop_it: bool, unblock_ids: &mut Vec<i64>, dropped_ids: &mut Vec<i64>) -> Result<(), String> {
        let task = self.db.get("select status, agent_id, request_id from tasks where id=?", args!(task_id)).ok_or("there's no such task")?;
        let st = s(&task["status"]);
        let aid_row = task["agent_id"].as_i64().unwrap_or(0);
        let req_row = task["request_id"].as_i64().unwrap_or(0);
        let mut aids: Vec<i64> = self.db.all("select id from agents where task_id=?", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
        if aid_row > 0 && !aids.contains(&aid_row) { aids.push(aid_row); }
        let has_live_agent = aids.iter().any(|&aid| {
            self.is_agent_running(aid)
                || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")
                || self.db.get("select 1 from tasks where agent_id=? and id!=? and status in ('open','queued','waiting_on','working','needs') limit 1", args!(aid, task_id)).is_some()
        });
        if !drop_it && !matches!(st.as_str(), "open" | "queued" | "waiting_on" | "working" | "needs") && !has_live_agent {
            return Err(format!("task is {st}, cannot pause"));
        }
        let ts = now();
        let preserve_done = drop_it && self.preserve_subagent_outcome_before_drop(task_id, aid_row, ts, unblock_ids);
        let (sql, child_sql) = if drop_it {
            ("update tasks set status='dropped', updated=? where id=?", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs','idle') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        } else {
            ("update tasks set status='idle', needs_kind='', needs_is_error=0, resume_at=0, progress='Paused by owner.', updated=? where id=? and status not in ('done','dropped')", "select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1")
        };
        if !preserve_done {
            self.db.run(sql, args!(ts, task_id));
        }
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task_id));
        if drop_it && !preserve_done {
            if !dropped_ids.contains(&task_id) { dropped_ids.push(task_id); }
            self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{task_id}")));
            let sib_ids: Vec<i64> = if aid_row > 0 { self.db.all("select id from tasks where id!=? and agent_id=? and status!='dropped'", args!(task_id, aid_row)) }
                else if req_row > 0 { self.db.all("select id from tasks where id!=? and request_id=? and status!='dropped'", args!(task_id, req_row)) }
                else { vec![] }.into_iter().filter_map(|r| r["id"].as_i64()).collect();
            for sid in sib_ids {
                self.db.run("update tasks set status='dropped', updated=? where id=?", args!(ts, sid));
                if !dropped_ids.contains(&sid) { dropped_ids.push(sid); }
                self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{sid}")));
                self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, sid));
                ops::resolve_open_clarifications(self, sid, aid_row, "task_dropped");
                self.close_agent_tabs(sid, "drop_sibling");
            }
            ops::resolve_open_clarifications(self, task_id, aid_row, "task_dropped");
        }
        self.close_agent_tabs(task_id, if drop_it { "drop_task" } else { "pause_task" });
        for cid in self.db.all(child_sql, args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) { let _ = self.halt_task_locked(cid, drop_it, unblock_ids, dropped_ids); }
        for &aid in &aids {
            self.kill_running(aid);
            self.bump_runner_epoch(aid);
            self.release_all(aid);
            self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid));
            if !drop_it {
                self.db.run(
                    "update tasks set status='idle', progress='Paused by owner.', updated=? where agent_id=? and id!=? and status='working' and coalesce(assignee,'agent')!='owner'",
                    args!(ts, aid, task_id),
                );
                self.close_agent_tabs_for_agent(aid, "pause_task", false);
            }
        }
        if !drop_it {
            let log_aid = aids.first().copied().unwrap_or(0);
            self.log(log_aid, task_id, 0, "hive", "Paused by owner.");
        }
        self.demote_assigned_target_tasks(task_id, ts);
        self.bump();
        Ok(())
    }

    pub fn pause_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let mut to_unblock = Vec::new();
        let res = { let _lock = self.assignments.lock().unwrap(); self.halt_task_locked(task_id, false, &mut to_unblock, &mut Vec::new()) };
        for uid in to_unblock { self.unblock_dependents(uid); }
        if res.is_ok() { let _ = crate::hive::catchup_view::unblock_dependents_released(self, task_id, Some("paused")); }
        if res.is_ok() && pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
        res
    }

    pub fn drop_task(self: &Arc<Self>, task_id: i64) {
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let mut to_unblock = Vec::new();
        let mut dropped_ids = Vec::new();
        { let _lock = self.assignments.lock().unwrap(); let _ = self.halt_task_locked(task_id, true, &mut to_unblock, &mut dropped_ids); }
        for uid in to_unblock { self.unblock_dependents(uid); }
        if !dropped_ids.is_empty() { self.reconcile_dependents_of_dropped(&dropped_ids); }
        if pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
    }

    /// Archive a single task without dropping sibling tasks that share the same agent session or request.
    pub fn archive_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let (aid_row, should_reconcile) = {
            let _lock = self.assignments.lock().unwrap();
            let Some(task) = self.db.get("select status, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(task_id)) else {
                return Err("there's no such task".into());
            };
            let prev_st = s(&task["status"]);
            let aid_row = task["agent_id"].as_i64().unwrap_or(0);
            let ts = now();
            self.db.run(
                "update tasks set status='dropped', needs_kind='', needs_is_error=0, resume_at=0, reviewed_at=case when coalesce(reviewed_at,0)<?1 then ?1 else reviewed_at end, updated=?1 where id=?2",
                args!(ts, task_id),
            );
            self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task_id));
            self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{task_id}")));
            ops::resolve_open_clarifications(self, task_id, aid_row, "task_archived");
            self.close_agent_tabs(task_id, "archive_task");
            if aid_row > 0 && self.db.get("select 1 from agents where id=? and task_id=?", args!(aid_row, task_id)).is_some() {
                self.kill_running(aid_row);
                self.bump_runner_epoch(aid_row);
                self.release_all(aid_row);
                self.advance_or_set_agent_status(aid_row, "idle");
            }
            self.log(aid_row, task_id, 0, "hive", "Archived by owner.");
            self.bump();
            (aid_row, prev_st != "dropped")
        };
        let _ = aid_row;
        if should_reconcile { self.reconcile_dependents_of_dropped(&[task_id]); }
        if pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
        Ok(())
    }

    pub fn unblock_dependents(self: &Arc<Self>, completed_tid: i64) -> Vec<i64> {
        crate::hive::catchup_view::unblock_dependents(self, completed_tid)
    }

    pub(in crate::hive) fn advance_or_set_agent_status(&self, agent: i64, fallback_status: &str) {
        let is_ext = self.db.get("select kind, coalesce(role,'') as role from agents where id=?", args!(agent)).is_some_and(|a| s(&a["kind"]) == "claude" || s(&a["role"]) == "external");
        let sql = if is_ext { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status in ('working','open') order by case status when 'working' then 0 else 1 end, id desc limit 1" } else { "select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status='working' order by id desc limit 1" };
        if let Some(next_id) = self.db.get(sql, args!(agent)).and_then(|r| r["id"].as_i64()) { self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_id, now(), agent)); }
        else { self.db.run("update agents set status=?, updated=? where id=?", args!(fallback_status, now(), agent)); }
    }

    fn preserve_subagent_outcome_before_drop(self: &Arc<Self>, task_id: i64, aid_row: i64, ts: i64, unblock_ids: &mut Vec<i64>) -> bool {
        let Some(row) = self.db.get("select t.title, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.outcome_html,'') as outcome_html, coalesce(t.outcome_diff,'') as outcome_diff, coalesce(t.controls_json,'') as controls_json, coalesce((select status from agents where id=t.agent_id),'') as ag_status, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_tid from tasks t where t.id=?", args!(task_id)) else { return false; };
        let eff_aid = if aid_row > 0 { aid_row } else { row["agent_id"].as_i64().unwrap_or(0) };
        let pid = row["parent_tid"].as_i64().unwrap_or(0);
        if !(self.is_subagent_task(eff_aid, task_id) || pid > 0) { return false; }
        let (title, st, ag_done) = (s(&row["title"]), s(&row["status"]), s(&row["ag_status"]) == "done");
        let (out, out_html, out_diff, ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let out_trim = out.trim();
        if out_trim.chars().count() < 80 && out_html.trim().is_empty() && out_diff.trim().is_empty() && !(ag_done && !out_trim.is_empty()) { return false; }
        let summary = if !out_trim.is_empty() { out_trim } else if !out_diff.trim().is_empty() { "Diff deliverable attached" } else { "Interactive deliverable attached" };
        for ttid in self.raw_assigned_target_tasks(task_id) {
            let Some(tr) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
            if matches!(s(&tr["status"]).as_str(), "done" | "dropped") { continue; }
            let deps_clear = self.unresolved_deps(&self.task_deps(&tr)).is_empty();
            let (next_st, done_at, prog) = if deps_clear { ("done", ts, format!("[done] {}", short(summary, 240))) } else { ("waiting_on", 0, "Deliverable preserved — waiting on prerequisites".into()) };
            self.db.run("update tasks set status=?, outcome=case when trim(coalesce(outcome,''))='' then ? else outcome end, outcome_html=case when trim(coalesce(outcome_html,''))='' then ? else outcome_html end, outcome_diff=case when trim(coalesce(outcome_diff,''))='' then ? else outcome_diff end, controls_json=case when trim(coalesce(controls_json,''))='' then ? else controls_json end, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, completed_at=case when ?>0 and coalesce(completed_at,0)=0 then ? else completed_at end, progress=?, updated=? where id=?", args!(next_st, out_trim, out_html.trim(), out_diff.trim(), ctrl.trim(), ts, done_at, done_at, prog, ts, ttid));
            if deps_clear && !unblock_ids.contains(&ttid) { unblock_ids.push(ttid); }
        }
        if pid > 0 && pid != task_id && self.db.get("select 1 from log where task_id=? and who='handoff' and instr(text,?)>0 limit 1", args!(pid, format!("subagent #{task_id} ("))).is_none() {
            self.log(0, pid, 0, "handoff", &format!("[handoff:preserved from subagent #{task_id} ({})]: {}", short(&title, 60), short(summary, 500)));
        }
        if ag_done || st == "done" {
            self.db.run("update tasks set status='done', completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, progress=case when trim(coalesce(progress,''))='' then ? else progress end, updated=? where id=?", args!(ts, format!("[done] {}", short(summary, 240)), ts, task_id));
            if !unblock_ids.contains(&task_id) { unblock_ids.push(task_id); }
            return true;
        }
        false
    }
}
