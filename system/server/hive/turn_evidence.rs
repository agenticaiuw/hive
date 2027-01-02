//! Per-turn execution evidence state and approval-decision resumption helpers.
use super::Hive;
use crate::{args, db::now};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunnerOwner {
    #[default]
    Native,
    External,
}

#[derive(Default, Clone, Debug)]
pub(crate) struct TurnEvidence {
    pub(crate) runner_epoch: u64,
    pub(crate) runner_owner: RunnerOwner,
    pub(crate) last_failed: Option<String>,
    pub(crate) last_success_seq: u64,
    pub(crate) edited: bool,
    pub(crate) ever_edited: bool,
    pub(crate) edited_files: HashSet<String>,
    pub(crate) had_baseline_diff: bool,
    pub(crate) gate_rejections: u8,
    pub(crate) last_gate_tag: String,
    pub(crate) verifier_done: bool,
    pub(crate) acceptance_verified: bool,
    pub(crate) root_adopted: bool,
    pub(crate) base_head: Option<String>,
    pub(crate) protected_baseline: Option<HashMap<String, Option<String>>>,
    pub(crate) needs_add_task: Option<String>,
    pub(crate) seen_jit_rules: HashSet<i64>,
    pub(crate) seen_rationale_paths: HashSet<String>,
    pub(crate) pending_follows_up: i64,
    pub(crate) turn_started_at: i64,
    pub(crate) created_approvals: Vec<String>,
}

impl Hive {
    pub(crate) fn record_created_approval(&self, agent: i64, id: &str) {
        let id = id.trim();
        if agent <= 0 || id.is_empty() { return; }
        self.with_evidence_mut(agent, |ev| {
            if ev.turn_started_at <= 0 { ev.turn_started_at = now(); }
            if !ev.created_approvals.iter().any(|x| x == id) { ev.created_approvals.push(id.to_string()); }
        });
    }

    pub(crate) fn turn_decided_approval(&self, agent: i64, task: i64) -> Option<Value> {
        let ev = self.current_evidence(agent);
        let (ids, since) = (ev.created_approvals, ev.turn_started_at);
        if ids.is_empty() && since <= 0 { return None; }
        crate::ops::recent_decided_approval(self, &ids, agent, task, since)
    }

    pub(crate) fn approval_decision_directive(apr: &Value) -> String {
        let (id, st, sum, com) = (s(&apr["id"]), s(&apr["status"]), s(&apr["summary"]), s(&apr["comment"]));
        let note = if com.trim().is_empty() { String::new() } else { format!(" Note: {}", com.trim()) };
        if matches!(st.as_str(), "approved" | "used" | "resolved_by_owner") {
            format!("Owner ALREADY APPROVED approval {id} ({sum}){note} — do NOT pause or ask again in Workspace. Proceed immediately.")
        } else if st == "commented" {
            format!("Owner ALREADY commented on approval {id} ({sum}){note} — follow their feedback instead of pausing with a duplicate prompt.")
        } else {
            format!("Owner ALREADY DECLINED/IGNORED approval {id} ({sum}){note} — do NOT pause or ask again; skip the declined action.")
        }
    }

    pub(crate) fn resume_from_decided_approval(self: &Arc<Self>, agent: i64, task: i64, apr: &Value) {
        let msg = Self::approval_decision_directive(apr);
        if self.db.get("select 1 from messages where kind='queued_owner' and seen=0 and (to_task=? or (? > 0 and to_agent=?)) limit 1", args!(task, agent, agent)).is_none() {
            self.db.run(
                "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_owner',1,?,0)",
                args!(now(), agent, task, msg),
            );
        }
        self.monitors.lock().unwrap().remove(&task);
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        let _ = self.drain_queued_messages(agent, task);
    }
}
