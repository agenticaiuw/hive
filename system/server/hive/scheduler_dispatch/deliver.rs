use super::{DispatchOpts, DispatchOutcome};
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::sync::Arc;

pub(super) struct DeliveryTarget<'a> {
    pub agent: i64,
    pub task_id: i64,
    pub request: i64,
    pub follows_up_task_id: i64,
    pub explicit_fu: i64,
    pub task: &'a Value,
    pub a: &'a Value,
    pub is_ext_agent: bool,
}

impl Hive {
    pub fn message_task(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str) -> Result<(), String> {
        self.message_task_with_followup(task_id, request, text, from, 0)
    }

    pub fn message_task_with_followup(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64) -> Result<(), String> {
        self.message_task_with_delivery(task_id, request, text, from, follows_up_task_id, false)
    }

    pub fn message_task_with_delivery(self: &Arc<Self>, task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, desktop_delivered: bool) -> Result<(), String> {
        self.message_task_internal(
            task_id,
            request,
            text,
            from,
            follows_up_task_id,
            DispatchOpts {
                desktop_delivered,
                skip_dedup: false,
                existing_msg_ids: &[],
                send_now: false,
                skip_owner_log: false,
                urgent_banner: false,
            },
        ).map(|_| ())
    }

    pub(super) fn mark_delivered_msg_ids(&self, ids: &[i64]) {
        for &mid in ids {
            if mid > 0 {
                self.db.run("update messages set seen=1 where id=?", args!(mid));
            }
        }
    }

    pub(super) fn message_task_internal(self: &Arc<Self>, mut task_id: i64, request: i64, text: &str, from: &str, follows_up_task_id: i64, opts: DispatchOpts<'_>) -> Result<DispatchOutcome, String> {
        let mut task = self.db.get("select * from tasks where id=?", args!(task_id)).ok_or(format!("there's no task #{task_id}"))?;
        if s(&task["status"]) == "dropped" && from != "owner" { return Ok(DispatchOutcome::Delivered); }
        let (mut req_id, mut agent_opt, mut redirected_from) = (task["request_id"].as_i64().unwrap_or(request), task["agent_id"].as_i64(), None);
        if from == "owner" && s(&task["status"]) == "dropped" && req_id > 0 {
            let pid = self.db.get("select cast(coalesce(json_extract(context,'$.parent_task_id'),0) as integer) as pid from requests where id=?", args!(req_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
            if pid > 0 && pid != task_id {
                if let Some(pt) = self.db.get("select * from tasks where id=? and status!='dropped'", args!(pid)) {
                    redirected_from = Some(task_id); task_id = pid; task = pt;
                    req_id = task["request_id"].as_i64().unwrap_or(request); agent_opt = task["agent_id"].as_i64();
                }
            }
        }
        // Deduplication applies ONLY to raw duplicate client HTTP posts — NEVER to `send_queued_message_now` or `drain_queued_messages`.
        if !opts.skip_dedup && from == "owner" && self.is_dup_owner_msg(task_id, text, "msg") { return Ok(DispatchOutcome::Deduped); }
        if let Some(old_tid) = redirected_from { self.log(agent_opt.unwrap_or(0), task_id, req_id, "hive", &format!("Routed owner message from dropped subagent #{old_tid} to parent Lead task #{task_id}.")); }
        let proj = s(&task["project"]);
        let follows_up_task_id = self.validate_follows_up_task_id(agent_opt.unwrap_or(0), req_id, &proj, follows_up_task_id);
        let mut explicit_fu = 0i64;
        if from == "owner" {
            self.reset_spin_breaker(task_id);
            explicit_fu = if follows_up_task_id > 0 { follows_up_task_id } else if text.starts_with("Clarification selected:") { 0 } else { self.validate_follows_up_task_id(agent_opt.unwrap_or(0), req_id, &proj, self.resolve_followup_task_id(req_id, agent_opt.unwrap_or(0), text)) };
            if explicit_fu > 0 && explicit_fu != task_id {
                if let Some(ft) = self.db.get("select * from tasks where id=?", args!(explicit_fu)) { let fa = ft["agent_id"].as_i64(); if fa == agent_opt || fa.is_none() || (req_id > 0 && ft["request_id"].as_i64() == Some(req_id)) { task_id = explicit_fu; task = ft; if fa.is_some() { agent_opt = fa; } self.reset_spin_breaker(task_id); } }
            }
        } else if let Some(reason) = self.is_spin_breaker_tripped(task_id) {
            self.trip_spin_breaker(agent_opt.unwrap_or(0), task_id, &reason);
            return Ok(DispatchOutcome::Deferred);
        }
        let dep_dropped = self.task_deps(&task).into_iter().any(|dep| self.db.get("select status from tasks where id=?", args!(dep)).is_some_and(|r| s(&r["status"]) == "dropped"));
        if dep_dropped && from == "owner" && text.starts_with("Clarification selected: Drop this task") {
            self.drop_task(task_id);
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            return Ok(DispatchOutcome::Delivered);
        }
        let Some(agent) = agent_opt.filter(|&a| a > 0) else {
            if !(from == "owner" && opts.skip_owner_log) {
                self.log(0, task_id, request, from, text);
            }
            let ts = now();
            if s(&task["status"]) != "done" && ((from == "owner" && dep_dropped) || matches!(s(&task["status"]).as_str(), "needs" | "dropped" | "queued" | "waiting_on")) {
                self.db.run(if dep_dropped { "update tasks set status='open', depends_on=0, depends_on_json='', why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=? and status!='done'" } else { "update tasks set status='open', why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, updated=? where id=? and status!='done'" }, args!(ts, task_id));
            } else { self.db.run("update tasks set updated=? where id=? and status!='done'", args!(ts, task_id)); }
            if from == "owner" { self.db.run("update tasks set reviewed_at=0 where id=? and status!='done'", args!(task_id)); ops::resolve_open_clarifications(self, task_id, 0, "owner_reply"); }
            self.mark_delivered_msg_ids(opts.existing_msg_ids);
            self.bump();
            return Ok(DispatchOutcome::Delivered);
        };
        if dep_dropped && s(&task["status"]) != "done" && (from == "owner" || matches!(s(&task["status"]).as_str(), "needs" | "dropped")) { self.db.run("update tasks set depends_on=0, depends_on_json='' where id=? and status!='done'", args!(task_id)); }
        let a = self.db.get("select * from agents where id=?", args!(agent)).ok_or("no such agent")?;
        let is_ext_agent = s(&a["role"]) == "external" || s(&a["kind"]) == "claude";
        // Active native worker live-steer path:
        // - Never mark `queued_owner` / `owner_steer` `seen=1` before verified delivery.
        // - Immediate owner sends (`queue: false` / `Send now`) become `kind='owner_steer'` (`seen=0`)
        //   and log immediately to `log` as `who='owner'`, piggybacking onto live MCP tool returns.
        // - For busy native Project Leads (NOT coding subagents), `Send now` interrupts ONLY the Lead's
        //   own turn immediately (child subagents untouched), while normal immediate sends give the
        //   Lead ~4.5s to consume via MCP tool before cleanly interrupting + respawning the Lead turn.
        if !is_ext_agent && !matches!(from, "orchestrator" | "hive") {
            let live_steer_id: Option<i64> = {
                let _lock = self.assignments.lock().unwrap();
                if self.is_agent_running(agent) {
                    let ts = now();
                    if from == "owner" {
                        if !opts.existing_msg_ids.is_empty() && !opts.send_now {
                            // Concurrent race while `drain_queued_messages` was draining existing
                            // unseen rows: leave them `seen=0` intact with zero duplication.
                            self.bump();
                            return Ok(DispatchOutcome::Deferred);
                        }
                        if !opts.skip_owner_log {
                            self.log(agent, task_id, request, from, text);
                        }
                        let sid = if opts.existing_msg_ids.len() == 1 && opts.existing_msg_ids[0] > 0 {
                            let mid = opts.existing_msg_ids[0];
                            self.db.run(
                                "update messages set kind='owner_steer', from_task=?, seen=0, at=? where id=?",
                                args!(explicit_fu, ts, mid),
                            );
                            mid
                        } else {
                            self.db.run(
                                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,?,?,?,'owner_steer',1,?,0)",
                                args!(ts, explicit_fu, agent, task_id, text.trim()),
                            )
                        };
                        ops::resolve_open_clarifications(self, task_id, 0, "owner_reply");
                        self.bump();
                        Some(sid)
                    } else {
                        if opts.existing_msg_ids.is_empty() {
                            self.log(agent, task_id, request, from, text);
                            self.db.run(
                                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_event',1,?,0)",
                                args!(ts, agent, task_id, format!("[{from}] {}", text.trim())),
                            );
                        }
                        self.bump();
                        return Ok(DispatchOutcome::Deferred);
                    }
                } else {
                    None
                }
            };
            if let Some(sid) = live_steer_id {
                if self.is_native_project_lead(agent, task_id) {
                    if opts.send_now {
                        let _ = self.interrupt_lead_for_steer(agent, task_id, sid);
                    } else {
                        self.schedule_lead_steer_watchdog(agent, task_id, sid);
                    }
                }
                return Ok(DispatchOutcome::Steered);
            }
        }
        self.deliver_to_resolved_agent(
            DeliveryTarget { agent, task_id, request, follows_up_task_id, explicit_fu, task: &task, a: &a, is_ext_agent },
            text,
            from,
            opts,
        )
    }
}
