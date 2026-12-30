use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SubagentPoolCounts {
    pub running_writers: i64,
    pub running_readers: i64,
    pub queued_writers: i64,
    pub queued_readers: i64,
}

impl SubagentPoolCounts {
    pub(crate) fn running_for(self, readonly: bool) -> i64 { if readonly { self.running_readers } else { self.running_writers } }
    pub(crate) fn cap_for(readonly: bool) -> i64 { if readonly { crate::hive::scheduler::MAX_CONCURRENT_READERS } else { crate::hive::scheduler::MAX_CONCURRENT_WRITERS } }
    pub(crate) fn total_running(self) -> i64 { self.running_writers + self.running_readers }
    pub(crate) fn total_queued(self) -> i64 { self.queued_writers + self.queued_readers }
}

impl Hive {
    pub(crate) fn is_readonly_subagent_ctx(ctx: &Value, writes_empty: bool) -> bool {
        if !writes_empty { return false; }
        let mode = s(&ctx["subagent_mode"]).trim().to_ascii_lowercase();
        if matches!(mode.as_str(), "readonly" | "read_only" | "read-only") { return true; }
        if mode == "write" { return false; }
        ctx["readonly"] == true || ctx["read_only"] == true
    }

    pub(crate) fn is_readonly_subagent_task(&self, tid: i64) -> bool {
        if tid <= 0 { return false; }
        let fp_data: Value = self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))
            .and_then(|r| serde_json::from_str(&s(&r["data_json"])).ok()).unwrap_or(Value::Null);
        let fp_writes_empty = fp_data["writes"].as_array().is_none_or(|a| a.is_empty());
        if !fp_writes_empty { return false; }
        if matches!(s(&fp_data["mode"]).trim().to_ascii_lowercase().as_str(), "readonly" | "read_only" | "read-only") { return true; }
        let ctx: Value = self.db.get("select r.context from tasks t join requests r on r.id=t.request_id where t.id=?", args!(tid))
            .and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(Value::Null);
        Self::is_readonly_subagent_ctx(&ctx, fp_writes_empty)
    }

    pub(crate) fn session_subagent_pool_counts(&self, parent_task_id: i64) -> SubagentPoolCounts {
        if parent_task_id <= 0 { return SubagentPoolCounts::default(); }
        let parent_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        let rows = if parent_aid > 0 {
            self.db.all("select t.id, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(a.status,'') as agent_status, coalesce(t.progress,'') as progress, coalesce(t.updated,t.at,0) as updated, r.context from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?1 or agent_id=?2)", args!(parent_task_id, parent_aid))
        } else {
            self.db.all("select t.id, t.status, coalesce(t.agent_id,0) as agent_id, coalesce(a.status,'') as agent_status, coalesce(t.progress,'') as progress, coalesce(t.updated,t.at,0) as updated, r.context from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?", args!(parent_task_id))
        };
        let ts_now = now();
        let mut counts = SubagentPoolCounts::default();
        for r in rows {
            let (tid, st, aid, a_st) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), r["agent_id"].as_i64().unwrap_or(0), s(&r["agent_status"]));
            let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(Value::Null);
            let fp_data: Value = self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))
                .and_then(|fp| serde_json::from_str(&s(&fp["data_json"])).ok()).unwrap_or(Value::Null);
            let fp_writes_empty = fp_data["writes"].as_array().is_none_or(|a| a.is_empty());
            let ro = fp_writes_empty && (matches!(s(&fp_data["mode"]).trim().to_ascii_lowercase().as_str(), "readonly" | "read_only" | "read-only") || Self::is_readonly_subagent_ctx(&ctx, true));
            let fresh_launch = !self.is_stub() && st == "open" && aid == 0 && s(&r["progress"]).trim().is_empty() && ts_now.saturating_sub(r["updated"].as_i64().unwrap_or(0)) < 10_000;
            let is_running = (st == "working" && (aid <= 0 || a_st == "working" || self.is_agent_running(aid)))
                || (st == "open" && aid > 0 && (a_st == "working" || self.is_agent_running(aid)))
                || fresh_launch;
            match (is_running, ro) {
                (true, false) => counts.running_writers += 1,
                (true, true) => counts.running_readers += 1,
                (false, false) => counts.queued_writers += 1,
                (false, true) => counts.queued_readers += 1,
            }
        }
        counts
    }

    pub(crate) fn drain_ready_subagent_slots(self: &Arc<Self>, parent_task_id: i64) -> usize {
        crate::hive::catchup_view::drain_ready_subagent_slots(self, parent_task_id)
    }

    pub(crate) fn session_subagent_counts(&self, parent_task_id: i64) -> (i64, i64) {
        let p = self.session_subagent_pool_counts(parent_task_id);
        (p.total_running(), p.total_queued())
    }
}
