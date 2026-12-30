//! Quota failover, /goal mode helpers, and non-working / paused-turn parking helpers for after_turn.
use super::prompt_parsing::gate_untracked_pause;
use super::super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::sync::Arc;

impl Hive {
    pub(crate) fn backoff_retry_secs(attempt: u32) -> u64 { match attempt { 0 | 1 => 300, 2 => 900, _ => 1800 } }
    pub(in crate::hive) fn quota_failover_provider(&self, task: i64) -> Option<&'static str> {
        let cur = self.db.get("select provider from tasks where id=?", args!(task)).map(|r| s(&r["provider"])).unwrap_or_default();
        let cur_id = self.resolve_engine(&cur).map(|e| Self::engine_id(&e)).unwrap_or(self.engine_name());
        let recent = self.db.get("select count(*) as n from log where task_id=? and who='hive' and text like 'Auto-switched provider%' and at>?", args!(task, now() - 900_000)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if recent >= 2 { return None; }
        self.fallback_provider(cur_id)
    }
    pub(super) fn goal_nudge_cap(&self, _task: i64) -> usize { 12 }
    pub(in crate::hive) fn has_goal_command(text: &str) -> bool {
        text.lines().any(|line| { let t = line.trim_start(); if t.starts_with('>') { return false; } let low = t.to_ascii_lowercase(); low == "/goal" || low.starts_with("/goal ") || low.starts_with("/goal\t") })
    }
    pub(in crate::hive) fn is_goal_task(&self, task: i64) -> bool {
        let Some(row) = self.db.get("select request_id, title, quote from tasks where id=?", args!(task)) else { return false };
        if Self::has_goal_command(&s(&row["title"])) || Self::has_goal_command(&s(&row["quote"])) { return true; }
        let rid = row["request_id"].as_i64().unwrap_or(0);
        if rid > 0 && self.db.get("select text, context from requests where id=?", args!(rid)).is_some_and(|req| Self::has_goal_command(&s(&req["text"])) || serde_json::from_str::<Value>(&s(&req["context"])).ok().is_some_and(|c| c["goal"] == true)) { return true; }
        self.db.all("select text from log where task_id=? and who='owner' and lower(text) like '%/goal%'", args!(task)).into_iter().any(|r| Self::has_goal_command(&s(&r["text"])))
    }
    pub(in crate::hive) fn schedule_quota_resume(self: &Arc<Self>, task: i64, wait_secs: u64) {
        if self.is_stub() { return; }
        let me = self.clone();
        std::thread::spawn(move || {
            let mut left = wait_secs;
            while left > 0 { let step = left.min(60); std::thread::sleep(std::time::Duration::from_secs(step)); left -= step; if !me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") { return; } }
            if me.db.get("select status from tasks where id=?", args!(task)).is_some_and(|r| s(&r["status"]) == "queued") { let _ = me.message_task(task, 0, "Quota limit reset window reached — continue your /goal right where you left off.", "hive"); }
        });
    }
    pub(crate) fn is_structured_clarification(e: &Value) -> bool { e["human_required"] == true || e["handled_by_ask_owner"] == true || e["options"].as_array().is_some_and(|a| !a.is_empty()) || e["fields"].as_array().is_some_and(|a| !a.is_empty()) || e["clarify"].is_object() }

    pub(super) fn after_turn_non_working(self: &Arc<Self>, agent: i64, task: i64, task_row: &Value, end: Option<&Value>, err: Option<&str>) {
        let (t, mode) = (s(&task_row["status"]), s(&task_row["mode"]));
        let (is_goal, active_tokens) = (self.is_goal_task(task), self.db.active_thread_tokens(agent));
        if t == "done" && matches!(mode.as_str(), "checklist" | "direct" | "worker") {
            let open_sub = self.unfinished_session_checklist_tasks(agent, task, true);
            let paused_explicitly = end.is_some_and(|e| e["done"] != true) || ops::has_pending_approval(self, agent, task) || self.recently_paused_checklist_in_turn(agent).is_some() || !ops::open_clarify_for(self, task).is_null();
            if !open_sub.is_empty() && !paused_explicitly {
                let (next_tid, ts) = (open_sub[0]["id"].as_i64().unwrap_or(0), now());
                if next_tid > 0 { self.db.run("update tasks set status='working', updated=? where id=? and status in ('open','queued','idle')", args!(ts, next_tid)); self.db.run("update agents set task_id=?, status='working', updated=? where id=?", args!(next_tid, ts, agent)); }
                let n = { let mut m = self.nudges.lock().unwrap(); let c = m.entry(agent).or_insert(0); *c += 1; *c };
                if n <= (if is_goal { 8 } else { 2 }) && (is_goal || active_tokens <= 600_000) {
                    let list = open_sub.iter().map(|r| format!("- #{} {}", r["id"], s(&r["title"]))).collect::<Vec<_>>().join("\n");
                    self.log(agent, next_tid.max(task), 0, "gate", "unfinished session tasks");
                    self.spawn_turn(agent, format!("Unfinished tracked tasks remain in this session:\n{list}\nClose every completed task via `end_tasks(task=ID, done=true, outcome=...)`, finish remaining items, or pause explicitly via `end_turn(done=false, why=..., need=...)`."));
                    self.bump(); return;
                }
                self.mark_needs_gate(agent, if next_tid > 0 { next_tid } else { task }, "Unfinished tracked tasks remain after closing an earlier checklist item.", "Reply to continue the remaining open tasks or drop them.");
                self.bump(); return;
            }
        }
        if t != "dropped" {
            if let Some(e) = end {
                let reply_txt = s(&e["reply"]);
                if !reply_txt.trim().is_empty() { let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default(); if prev.trim() != reply_txt.trim() { self.log(agent, task, 0, "agent", reply_txt.trim()); } }
                if t == "done" && e["done"] == true {
                    let ev = self.current_evidence(agent);
                    if ev.edited || ev.last_failed.is_some() || ev.needs_add_task.is_some() {
                        if let Err((tag, msg)) = self.check_completion_gates(agent, task, e) {
                            let n = self.with_evidence_mut(agent, |e| { e.gate_rejections = e.gate_rejections.saturating_add(1); e.gate_rejections });
                            self.log(agent, task, 0, "gate", tag);
                            if n < 3 && (is_goal || active_tokens <= 600_000) { self.spawn_turn(agent, msg); self.bump(); return; }
                        }
                    }
                    let cur_p = { let p = s(&task_row["provider"]); if p.is_empty() { self.engine_name().into() } else { p } };
                    super::super::router::record_provider_healthy(self, &cur_p);
                    let delivered_in_sibling = !matches!(mode.as_str(), "checklist" | "external") && ev.turn_started_at > 0 && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and status='done' and (coalesce(completed_at,0)>=?3 or coalesce(updated,0)>=?3) limit 1", args!(agent, task, ev.turn_started_at)).is_some();
                    if !delivered_in_sibling {
                        let done_txt = [s(&e["outcome"]), reply_txt, s(&task_row["outcome"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
                        if !done_txt.trim().is_empty() { let prev_done = self.db.get("select text from log where task_id=? and who='done' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default(); if prev_done.trim() != done_txt.trim() { self.log(agent, task, 0, "done", done_txt.trim()); } }
                    }
                }
            } else if t == "done" && matches!(mode.as_str(), "checklist" | "direct" | "worker") && err.is_none_or(|x| x.trim().is_empty()) {
                let (out_txt, turn_start) = (s(&task_row["outcome"]), self.current_evidence(agent).turn_started_at);
                let already_logged = self.db.get("select 1 from log where agent_id=? and who='done' and at>=? limit 1", args!(agent, turn_start)).is_some();
                if !out_txt.trim().is_empty() && !already_logged { self.log(agent, task, 0, "done", out_txt.trim()); }
            }
        }
        self.advance_or_set_agent_status(agent, if t == "done" { "done" } else { "idle" });
        self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
    }

    pub(super) fn try_park_paused_or_approval(self: &Arc<Self>, agent: i64, task: i64, end: Option<&Value>, err: Option<&str>) -> bool {
        if !(end.is_none_or(|e| e["done"] != true) && err.is_none_or(|e| e.trim().is_empty())) { return false; }
        let is_older_target = |pid: i64| pid > 0 && (pid != task || self.db.get("select 1 from log where task_id=? and who in ('agent','done') limit 1", args!(pid)).is_some());
        let paused_tid = end.and_then(|e| {
            if e["handled_by_ask_owner"] == true { e["task"].as_i64().filter(|&n| n > 0).or(Some(task)) }
            else if e["already_paused_checklist"].as_i64().is_some_and(|n| n > 0) { e["already_paused_checklist"].as_i64() }
            else if e["is_error"] != true && e["task"].as_i64().unwrap_or(0) <= 0 { self.recently_paused_checklist_in_turn(agent) }
            else { None }
        }).or_else(|| if end.is_none() { self.recently_paused_checklist_in_turn(agent).or_else(|| (!ops::open_clarify_for(self, task).is_null()).then_some(task)) } else { None });
        let ev_pause = self.current_evidence(agent);
        if let Some(pid) = paused_tid.filter(|&p| !end.is_some_and(|e| gate_untracked_pause(e, &ev_pause, is_older_target(p)).is_some())) {
            if let Some(e) = end {
                let reply_txt = s(&e["reply"]);
                if !reply_txt.trim().is_empty() {
                    let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(pid)).map(|r| s(&r["text"])).unwrap_or_default();
                    if prev.trim() != reply_txt.trim() { self.log(agent, pid, 0, "agent", reply_txt.trim()); }
                }
            }
            let open_cl = ops::open_clarify_for(self, pid);
            if !open_cl.is_null() && open_cl["non_blocking"] != true {
                let (cw, cq) = (s(&open_cl["why"]), s(&open_cl["question"]));
                self.db.run(
                    "update tasks set status='needs', needs_kind=case when trim(coalesce(needs_kind,''))='' then 'owner' else needs_kind end, why=case when trim(coalesce(why,''))='' then ?1 else why end, need=case when trim(coalesce(need,''))='' then ?2 else need end, updated=?3 where id=?4 and status in ('working','open')",
                    args!(cw, cq, now(), pid),
                );
            }
            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
            self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
            self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
            self.bump();
            if self.has_unseen_owner_steer(agent, task) || self.has_unseen_queued_owner(agent, task) { let _ = self.drain_queued_messages(agent, task); }
            return true;
        }
        if let Some(apr) = self.turn_decided_approval(agent, task) {
            self.resume_from_decided_approval(agent, task, &apr);
            return true;
        }
        if ops::has_pending_approval(self, agent, task) {
            self.db.run("update tasks set status='needs', needs_is_error=0, needs_kind='owner', why='', need='', progress='Waiting for approval in floating window', view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status not in ('done','dropped')", args!(now(), task));
            ops::resolve_open_clarifications(self, task, agent, "pending_approval");
            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
            self.notify_parent_subagent_paused(task, "owner", "Waiting for approval in floating window", "Approve or reject the pending action");
            self.nudges.lock().unwrap().remove(&agent); self.rechecked.lock().unwrap().remove(&agent);
            self.evidence.lock().unwrap().remove(&agent); self.bump();
            if self.has_unseen_owner_steer(agent, task) || self.has_unseen_queued_owner(agent, task) { let _ = self.drain_queued_messages(agent, task); }
            return true;
        }
        false
    }
}
