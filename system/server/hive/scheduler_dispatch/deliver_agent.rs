use super::{deliver::DeliveryTarget, DispatchOpts, DispatchOutcome};
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use std::sync::Arc;

impl Hive {
    pub(super) fn deliver_to_resolved_agent(self: &Arc<Self>, tgt: DeliveryTarget<'_>, text: &str, from: &str, opts: DispatchOpts<'_>) -> Result<DispatchOutcome, String> {
        let (agent, task_id, request, follows_up_task_id, explicit_fu, task, a, is_ext_agent) = (
            tgt.agent, tgt.task_id, tgt.request, tgt.follows_up_task_id, tgt.explicit_fu, tgt.task, tgt.a, tgt.is_ext_agent,
        );
        if !(from == "owner" && opts.skip_owner_log) {
            self.log(agent, task_id, request, from, text);
        }
        let (was_needs, ts) = (s(&task["status"]) == "needs", now());
        let mode = s(&task["mode"]);
        let is_done_task = s(&task["status"]) == "done";
        let has_completed_deliverable = is_done_task
            || (task["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&task["outcome"]).trim().is_empty());
        let has_other_task = a["task_id"].as_i64().filter(|&n| n > 0).is_some_and(|n| n != task_id)
            || self.db.get("select 1 from tasks where agent_id=? and id!=? and status!='dropped' and coalesce(assignee,'agent')!='owner' and (status in ('working','open','needs','waiting_on') or id>?) limit 1", args!(agent, task_id, task_id)).is_some();
        let explicit_target_reopen = (follows_up_task_id > 0 && follows_up_task_id == task_id) || text.starts_with("Clarification selected:");
        let is_repeat_trigger = from == "hive" && text.starts_with("Time for this task's next run");
        // Once a task is done, never resurrect it to open/working or clear completed_at; still wake the agent below.
        let is_done_item = is_done_task
            || (has_completed_deliverable
                && (mode == "checklist" || (!is_repeat_trigger && from != "owner") || (has_other_task && !explicit_target_reopen)));
        if is_ext_agent {
            let was_idle = matches!(s(&a["status"]).as_str(), "idle" | "done");
            let has_unmet = s(&task["status"]) == "waiting_on" || !self.unresolved_deps(&self.task_deps(task)).is_empty();
            self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
            if !has_unmet && !is_done_item {
                let sql = if was_needs { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status in ('needs','dropped','idle')" } else { "update tasks set status='working', needs_kind='', why=null, need=null, progress='', updated=? where id=? and status in ('needs','dropped','idle')" };
                self.db.run(sql, args!(ts, task_id));
            }
            if from == "owner" {
                self.with_evidence_mut(agent, |ev| ev.pending_follows_up = explicit_fu);
                if !is_done_item {
                    self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where (id=?1 and status!='done') or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
                }
                ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
            }
            if opts.desktop_delivered {
                self.mark_delivered_msg_ids(opts.existing_msg_ids);
                self.bump();
                return Ok(DispatchOutcome::Delivered);
            }
            let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
            let tz_note = if from == "owner" { self.owner_device_clock_line().map(|c| format!("\n[{c}]")).unwrap_or_default() } else { String::new() };
            let msg_text = format!("From {from} about task #{task_id}: {text}{reminder}{tz_note}");
            let msg_id = self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(ts, agent, task_id, &msg_text));
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            #[cfg(not(test))]
            self.schedule_external_resume(&s(&a["name"]), task_id, msg_id, &msg_text, was_idle);
            #[cfg(test)]
            let _ = (msg_id, was_idle);
            return Ok(DispatchOutcome::Delivered);
        }
        if matches!(from, "handoff" | "scheduler") && was_needs {
            self.db.run("update tasks set updated=? where id=?", args!(ts, task_id));
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            return Ok(DispatchOutcome::Delivered);
        }
        let (root_tid, is_ck) = (a["task_id"].as_i64().unwrap_or(0), s(&task["mode"]) == "checklist");
        if from == "owner" { ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
        if is_ck && root_tid > 0 && root_tid != task_id {
            // Never hijack an unrelated or stale session root task back to 'working';
            // only wake the agent row below while keeping the target checklist item active.
        } else if a["task_id"] != task["id"] {
            let busy = self.running.lock().unwrap().contains_key(&agent) || s(&a["status"]) == "working";
            if busy && !is_done_item {
                if !is_ck { self.db.run("update tasks set status='queued', updated=? where id=?", args!(ts, task_id)); }
                if opts.existing_msg_ids.is_empty() {
                    let (kind, fu, body) = if from == "owner" { ("owner_steer", explicit_fu, text.trim().to_string()) } else { ("queued_event", 0, format!("[{from}] {}", text.trim())) };
                    self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,?,1,?,0)", args!(ts, fu, agent, task_id, kind, body));
                }
                self.bump();
                return Ok(DispatchOutcome::Deferred);
            }
            if !is_done_item {
                self.db.run("update agents set task_id=?, updated=? where id=?", args!(task_id, ts, agent));
            }
        }
        let _lock = self.assignments.lock().unwrap();
        if !matches!(from, "orchestrator" | "hive") && self.is_agent_running(agent) {
            // Closed TOCTOU window: agent started running before we spawned a new turn.
            if from == "owner" {
                if was_needs && is_ck && !is_done_item {
                    self.db.run("update tasks set status='open', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status!='done'", args!(ts, task_id));
                }
                let sid = if opts.existing_msg_ids.len() == 1 && opts.existing_msg_ids[0] > 0 {
                    let mid = opts.existing_msg_ids[0];
                    self.db.run("update messages set kind='owner_steer', from_task=?, seen=0, at=? where id=?", args!(explicit_fu, ts, mid));
                    mid
                } else if opts.existing_msg_ids.is_empty() {
                    self.db.run(
                        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'owner_steer',1,?,0)",
                        args!(ts, explicit_fu, agent, task_id, text.trim()),
                    )
                } else {
                    0
                };
                self.bump();
                drop(_lock);
                if sid > 0 && self.is_native_project_lead(agent, task_id) {
                    if opts.send_now {
                        let _ = self.interrupt_lead_for_steer(agent, task_id, sid);
                    } else {
                        self.schedule_lead_steer_watchdog(agent, task_id, sid);
                    }
                }
                return Ok(if sid > 0 { DispatchOutcome::Steered } else { DispatchOutcome::Deferred });
            } else if opts.existing_msg_ids.is_empty() {
                self.db.run(
                    "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)",
                    args!(ts, agent, task_id, format!("[{from}] {}", text.trim())),
                );
            }
            self.bump();
            return Ok(DispatchOutcome::Deferred);
        }
        if !is_done_item && (matches!(s(&task["status"]).as_str(), "idle" | "needs" | "dropped" | "queued" | "waiting_on" | "error" | "failed") || (is_ck && from == "hive-dependency" && s(&task["status"]) == "open" && !self.is_pure_lead_agent(agent))) {
            let next_st = if is_ck && self.is_pure_lead_agent(agent) && !self.has_active_checklist_subagent(task_id, ts) { "open" } else { "working" };
            if !(from == "hive-dependency" && next_st == s(&task["status"]) && !was_needs) {
                let sql = if was_needs { "update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status!='done'" } else { "update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='', updated=? where id=? and status!='done'" };
                self.db.run(sql, args!(next_st, ts, task_id));
            }
        }
        if from == "owner" && !is_done_item {
            self.db.run("update tasks set reviewed_at=case when id=?1 then 0 else reviewed_at end, progress=case when status='working' then '' else progress end, updated=?2 where (id=?1 and status!='done') or (agent_id=?3 and coalesce(mode,'worker') not in ('checklist','external') and status='working')", args!(task_id, ts, agent));
        }
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        if !is_ck && self.is_subagent_task(agent, task_id) { self.activate_assigned_target_tasks(task_id, ts); }
        self.bump();
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.with_evidence_mut(agent, |ev| { ev.gate_rejections = 0; ev.last_gate_tag.clear(); ev.pending_follows_up = explicit_fu; });
        let reminder = if from == "owner" { self.prepare_owner_redirect_reminder(agent, task_id, ts) } else { String::new() };
        let hdr = if opts.urgent_banner && from == "owner" { "[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\n" } else { "" };
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id { format!("{hdr}Message from {from} about task #{task_id}: {text}{reminder}") } else { format!("{hdr}Message from {from}: {text}{reminder}") };
        self.spawn_turn(agent, prompt);
        // Verified delivery occurred (turn spawned) — only now mark these exact message IDs `seen=1`.
        self.mark_delivered_msg_ids(opts.existing_msg_ids);
        self.bump();
        Ok(DispatchOutcome::Delivered)
    }

    pub(super) fn prepare_owner_redirect_reminder(&self, agent: i64, task_id: i64, _ts: i64) -> String {
        let rows = self.agent_checklist_rows(agent, task_id, true);
        if rows.is_empty() { return String::new(); }
        let mut items = Vec::with_capacity(rows.len());
        for r in rows {
            let (sid, sst) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]));
            if sid <= 0 { continue; }
            // Never demote or stop active `working` tasks when a new owner prompt arrives.
            items.push(format!("#{sid} \"{}\" ({sst})", short(s(&r["title"]).trim(), 60)));
        }
        if items.is_empty() { String::new() } else { format!("\n\n[Active/interrupted session tasks — do NOT stop or silently abandon: {}; keep active tasks running, delegate via spawn_subagent, or explicitly complete/pause them]", items.join(", ")) }
    }
}
