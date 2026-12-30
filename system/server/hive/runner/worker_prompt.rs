use crate::{args, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

pub(crate) const WORKER_TASK_GROUNDING_NOTE: &str = "Task grounding rule: every `add_tasks` entry MUST map 1:1 to a discrete ask in the owner's prompt (including owner questions, status checks, and explanations) with a verbatim owner `quote` — NEVER invent subtasks for internal engineering phases, experiments, waves, or verification steps (use `spawn_subagent` for parallel execution workstreams instead). Subagent sessions are already tracked in the Subagents tab and should not call `add_tasks` for internal steps.";

impl Hive {
    pub(crate) fn is_subagent_session(&self, agent: i64, task: &Value, ctx: &Value) -> bool {
        ctx["parent_task_id"].as_i64().unwrap_or(0) > 0
            || ctx["monitor_task"].as_i64().unwrap_or(0) > 0
            || !s(&ctx["handoff_from"]).trim().is_empty()
            || s(&task["mode"]) == "subagent"
            || (agent > 0
                && self
                    .db
                    .get("select coalesce(role,'') as role from agents where id=?", args!(agent))
                    .is_some_and(|r| s(&r["role"]) == "subagent"))
    }

    pub(crate) fn resolve_needs_add_task_prompt(
        &self,
        agent: i64,
        task: &Value,
        req: &Value,
        ctx: &Value,
        fresh_initial: bool,
        text: &str,
    ) -> Option<String> {
        if self.is_subagent_session(agent, task, ctx) {
            return None;
        }
        if let Some(followup) = crate::hive::gates::extract_substantive_owner_prompt(text, true) {
            return Some(followup);
        }
        if crate::hive::gates::is_owner_followup_turn(text) {
            return None;
        }
        if !fresh_initial || s(&task["status"]) == "done" {
            return None;
        }
        if ctx["transferred_at"].as_i64().unwrap_or(0) > 0 {
            return None;
        }
        let tid = task["id"].as_i64().unwrap_or(0);
        let rid = task["request_id"].as_i64().unwrap_or(0);
        let has_checklist = self
            .db
            .get(
                "select 1 from tasks where ((?1>0 and request_id=?1) or (?2>0 and agent_id=?2)) and mode='checklist' and status!='dropped' limit 1",
                args!(rid, agent),
            )
            .is_some();
        if has_checklist {
            return None;
        }
        let has_other_session_task = agent > 0
            && self
                .db
                .get(
                    "select 1 from tasks where agent_id=? and id!=? and status!='dropped' limit 1",
                    args!(agent, tid),
                )
                .is_some();
        if has_other_session_task {
            return None;
        }
        let has_prior_work = self
            .db
            .get(
                "select 1 from log where (task_id=?1 or (?2>0 and agent_id=?2)) and who in ('agent','done','handoff') limit 1",
                args!(tid, agent),
            )
            .is_some();
        if has_prior_work {
            return None;
        }
        crate::hive::gates::extract_substantive_owner_prompt(&s(&task["quote"]), false)
            .or_else(|| crate::hive::gates::extract_substantive_owner_prompt(&s(&req["text"]), false))
    }

    /// Collects all undelivered (`seen=0`) handoff payloads addressed to `tid` OR any task belonging to `agent`
    /// (and recent handoffs on thread rollover) so pending `handoff(kind="fact"|"artifact"|"question"|"lock_release")`
    /// payloads are never lost when a parent agent rolls over or starts a fresh conversation thread.
    pub(crate) fn collect_pending_handoffs_for_fresh_turn(&self, agent: i64, tid: i64, rollover: bool) -> String {
        let mut rows = self.db.all(
            "select id, from_task, kind, text from messages where seen=0 and kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by id asc limit 20",
            args!(tid, agent),
        );
        let mark_ids: Vec<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        for id in mark_ids {
            self.db.run("update messages set seen=1 where id=?", args!(id));
        }
        if rows.is_empty() && rollover {
            rows = self.db.all(
                "select id, from_task, kind, text from messages where kind in ('fact','artifact','question','lock_release') and (to_task=?1 or (?2>0 and (to_agent=?2 or to_task in (select id from tasks where agent_id=?2)))) order by id desc limit 8",
                args!(tid, agent),
            );
            rows.reverse();
        }
        if rows.is_empty() {
            return String::new();
        }
        let max_each = if rollover { 2400 } else { 4000 };
        let items: Vec<String> = rows
            .into_iter()
            .map(|r| format!("- [handoff:{} from #{}]: {}", s(&r["kind"]), r["from_task"], short(&s(&r["text"]), max_each)))
            .collect();
        let hdr = if rollover {
            "Pending & recent handoffs preserved across thread rollover"
        } else {
            "Pending handoffs preserved on fresh thread"
        };
        format!("[{hdr}:\n{}\n]", items.join("\n"))
    }
}
