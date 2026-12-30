use super::followup::uniform_followup_id;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use std::sync::Arc;

impl Hive {
    pub(crate) fn is_native_project_lead(&self, agent: i64, task_id: i64) -> bool {
        if agent <= 0 {
            return false;
        }
        let Some(a) = self.db.get("select role, kind, coalesce(task_id,0) as root_tid from agents where id=?", args!(agent)) else {
            return false;
        };
        let role = s(&a["role"]);
        if role == "external" || role == "subagent" || s(&a["kind"]) == "claude" {
            return false;
        }
        if self.is_subagent_task(agent, task_id) {
            return false;
        }
        let root_tid = a["root_tid"].as_i64().unwrap_or(0);
        if root_tid > 0 && root_tid != task_id && self.is_subagent_task(agent, root_tid) {
            return false;
        }
        true
    }

    fn has_unseen_msg_kind(&self, kind: &str, agent: i64, task_id: i64) -> bool {
        if agent > 0 && task_id > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and (to_agent=? or to_task=?) limit 1", args!(kind, agent, task_id)).is_some() }
        else if agent > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and to_agent=? limit 1", args!(kind, agent)).is_some() }
        else if task_id > 0 { self.db.get("select 1 from messages where kind=? and seen=0 and to_task=? limit 1", args!(kind, task_id)).is_some() }
        else { false }
    }

    pub(crate) fn has_unseen_owner_steer(&self, agent: i64, task_id: i64) -> bool { self.has_unseen_msg_kind("owner_steer", agent, task_id) }
    pub(crate) fn has_unseen_queued_owner(&self, agent: i64, task_id: i64) -> bool { self.has_unseen_msg_kind("queued_owner", agent, task_id) }

    /// Collects all unseen `owner_steer` messages for `(agent, task_id)` and marks ONLY those exact
    /// delivered IDs `seen=1` atomically on injection into a live Hive MCP tool response.
    pub(crate) fn consume_live_owner_steers(&self, agent: i64, task_id: i64) -> Option<String> {
        if agent <= 0 && task_id <= 0 {
            return None;
        }
        let _lock = self.assignments.lock().unwrap();
        let rows = if agent > 0 && task_id > 0 {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and (to_agent=? or to_task=?) order by id asc",
                args!(agent, task_id),
            )
        } else if agent > 0 {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and to_agent=? order by id asc",
                args!(agent),
            )
        } else {
            self.db.all(
                "select id, from_task, text from messages where kind='owner_steer' and seen=0 and to_task=? order by id asc",
                args!(task_id),
            )
        };
        if rows.is_empty() {
            return None;
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut msgs = Vec::with_capacity(rows.len());
        let mut fus = Vec::with_capacity(rows.len());
        for r in &rows {
            let id = r["id"].as_i64().unwrap_or(0);
            if id > 0 { ids.push(id); }
            let txt = s(&r["text"]);
            if !txt.trim().is_empty() {
                msgs.push(txt.trim().to_string());
                fus.push(r["from_task"].as_i64().unwrap_or(0));
            }
        }
        for id in &ids {
            self.db.run("update messages set seen=1 where id=?", args!(*id));
        }
        if msgs.is_empty() {
            return None;
        }
        if agent > 0 {
            let batch_fu = uniform_followup_id(&fus);
            let valid_fu = if batch_fu > 0 { self.validate_fu_for_task(agent, task_id, batch_fu) } else { 0 };
            self.with_evidence_mut(agent, |ev| ev.pending_follows_up = valid_fu);
        }
        self.bump();
        Some(format!(
            "[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\n{}\n[Acknowledge and address this live owner message right now before continuing or finishing your turn.]",
            msgs.join("\n\n")
        ))
    }

    /// Cleanly interrupts ONLY a busy native Project Lead's own turn (NEVER touching child subagents,
    /// which have distinct `agent_id`s, and NEVER marking tasks as red Error cards) and immediately
    /// respawns the Lead turn with all unseen `owner_steer` messages at the top. Marks ONLY those
    /// exact delivered `owner_steer` IDs `seen=1` AFTER `spawn_turn` executes.
    pub(crate) fn interrupt_lead_for_steer(self: &Arc<Self>, agent: i64, task_id: i64, trigger_steer_id: i64) -> bool {
        if !self.is_native_project_lead(agent, task_id) {
            return false;
        }
        let _lock = self.assignments.lock().unwrap();
        if trigger_steer_id > 0
            && self.db.get("select 1 from messages where id=? and kind='owner_steer' and seen=0", args!(trigger_steer_id)).is_none()
        {
            return false;
        }
        let rows = self.db.all(
            "select id, from_task, text from messages where kind='owner_steer' and seen=0 and (to_task=? or (? > 0 and to_agent=?)) order by id asc",
            args!(task_id, agent, agent),
        );
        if rows.is_empty() {
            return false;
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut texts = Vec::with_capacity(rows.len());
        let mut fus = Vec::with_capacity(rows.len());
        for r in &rows {
            let id = r["id"].as_i64().unwrap_or(0);
            if id > 0 { ids.push(id); }
            let txt = s(&r["text"]);
            if !txt.trim().is_empty() {
                texts.push(txt.trim().to_string());
                fus.push(r["from_task"].as_i64().unwrap_or(0));
            }
        }
        if texts.is_empty() {
            for id in &ids {
                self.db.run("update messages set seen=1 where id=?", args!(*id));
            }
            return false;
        }
        let ts = now();
        let root_tid = self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent))
            .and_then(|r| r["tid"].as_i64())
            .unwrap_or(0);
        let is_ck = self.db.get("select coalesce(mode,'') as m from tasks where id=?", args!(task_id))
            .is_some_and(|r| s(&r["m"]) == "checklist");
        // Fence the interrupted Lead turn so its trailing stdout/exit classifies as `superseded` ->
        // `interrupted` (zero red Error cards, zero child subagent impact).
        self.bump_runner_epoch(agent);
        if self.is_stub() {
            self.kill_running(agent);
        }
        self.last.lock().unwrap().remove(&agent);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        let batch_fu = uniform_followup_id(&fus);
        let valid_fu = if batch_fu > 0 { self.validate_fu_for_task(agent, if task_id > 0 { task_id } else { root_tid }, batch_fu) } else { 0 };
        self.with_evidence_mut(agent, |ev| {
            ev.gate_rejections = 0;
            ev.last_gate_tag.clear();
            ev.pending_follows_up = valid_fu;
        });
        self.db.run("update agents set status='working', updated=? where id=?", args!(ts, agent));
        self.log(agent, task_id, 0, "hive", "Interrupted Lead turn to deliver urgent owner message immediately (child subagents untouched).");
        let reminder = self.prepare_owner_redirect_reminder(agent, task_id, ts);
        let merged = texts.join("\n\n");
        let prompt = if is_ck && root_tid > 0 && root_tid != task_id {
            format!("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\nMessage from owner about task #{task_id}: {merged}{reminder}")
        } else {
            format!("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\nMessage from owner: {merged}{reminder}")
        };
        // On non-stub workers, `spawn_turn` atomically swaps `running[agent]` and terminates ONLY
        // the old Lead child process before launching the new turn.
        self.spawn_turn(agent, prompt);
        for id in &ids {
            self.db.run("update messages set seen=1 where id=?", args!(*id));
        }
        self.bump();
        true
    }

    pub(super) fn schedule_lead_steer_watchdog(self: &Arc<Self>, agent: i64, task_id: i64, steer_id: i64) {
        if self.is_stub() || steer_id <= 0 || !self.is_native_project_lead(agent, task_id) {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            // Give the Lead ~4.5s to consume `owner_steer` naturally on a Hive MCP tool call.
            for _ in 0..15 {
                std::thread::sleep(std::time::Duration::from_millis(300));
                if !me.is_agent_running(agent) {
                    return;
                }
                let still_unseen = me.db
                    .get("select 1 from messages where id=? and kind='owner_steer' and seen=0", args!(steer_id))
                    .is_some();
                if !still_unseen {
                    return;
                }
            }
            let _ = me.interrupt_lead_for_steer(agent, task_id, steer_id);
        });
    }
}
