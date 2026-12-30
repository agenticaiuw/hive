use crate::{args, db::now, hive::{list, Hive, MAX_STALL_CHECKS, STALL_MS}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::json;
use std::sync::Arc;

impl Hive {
    pub(crate) fn is_subagent_task(&self, agent: i64, task: i64) -> bool {
        if task > 0 {
            if let Some(row) = self.db.get(
                "select coalesce(t.mode,'') as mode, coalesce(a.role,'') as role, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer), 0) as pid, coalesce(cast(json_extract(r.context,'$.monitor_task') as integer), 0) as mid, coalesce(json_extract(r.context,'$.handoff_from'), '') as hf from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?",
                args!(task),
            ) {
                let pid = row["pid"].as_i64().unwrap_or(0);
                let mid = row["mid"].as_i64().unwrap_or(0);
                if (pid > 0 && pid != task) || (mid > 0 && mid != task) || !s(&row["hf"]).trim().is_empty() || s(&row["mode"]) == "subagent" || s(&row["role"]) == "subagent" {
                    return true;
                }
            }
        }
        agent > 0 && self.db.get("select coalesce(role,'') as role from agents where id=?", args!(agent)).is_some_and(|r| s(&r["role"]) == "subagent")
    }

    pub(crate) fn owning_lead_task_for(&self, task: i64, agent: i64) -> Option<i64> {
        let r = self.db.get("select coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as role, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0) as pid from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(task))?;
        let pid = r["pid"].as_i64().unwrap_or(0);
        if pid > 0 && pid != task { return Some(pid); }
        let proj = s(&r["project"]);
        ((s(&r["role"]) == "subagent" || s(&r["mode"]) == "subagent" || self.is_subagent_task(agent, task)) && !proj.trim().is_empty())
            .then(|| crate::hive::project_lead::resolve_project_lead(self, &proj).map(|(_, lt)| lt).filter(|&lt| lt > 0 && lt != task)).flatten()
    }

    pub(crate) fn notify_parent_subagent_stall(self: &Arc<Self>, task: i64, agent: i64, mins: i64, title: &str) -> bool {
        let Some(lead_tid) = self.owning_lead_task_for(task, agent) else { return false; };
        let t_now = now();
        { let mut m = self.monitors.lock().unwrap(); let e = m.entry(task).or_insert((0, 0)); if e.1 >= MAX_STALL_CHECKS || (e.0 > 0 && t_now - e.0 < STALL_MS) { return true; } *e = (t_now, e.1 + 1); }
        self.log(agent, task, 0, "handoff", &format!("Stall (~{mins}m) routed directly to lead task #{lead_tid}."));
        let _ = self.message_task(lead_tid, 0, &format!("Subagent #{task} ({}) has been silent for ~{mins}m. Check progress via inspect/handoff, steer/switch model, or drop & take over.", short(title, 80)), "handoff");
        true
    }

    pub(in crate::hive) fn note_stalled_worker_without_planner(&self, task: i64, agent: i64, mins: i64, title: &str, t_now: i64) {
        let emit = { let mut m = self.monitors.lock().unwrap(); let e = m.entry(task).or_insert((0, 0)); if e.1 < MAX_STALL_CHECKS && (e.0 == 0 || t_now - e.0 >= STALL_MS) { *e = (t_now, e.1 + 1); true } else { false } };
        if emit {
            self.log(agent, task, 0, "scheduler_notice", &json!({"kind":"scheduler_notice","internal":true,"event":"worker_silent","task_id":task,"title":short(title, 80),"silent_mins":mins}).to_string());
        }
    }

    pub(crate) fn try_grant_capability_deterministically(&self, agent_id: i64, task_id: i64, node: &str) -> Result<String, String> {
        let req = node.trim().to_ascii_lowercase();
        let Some(tr) = (task_id > 0 && !req.is_empty()).then(|| self.db.get("select t.nodes, coalesce(t.project,'') as project, coalesce(t.status,'') as status, coalesce((select json_extract(r.context,'$.folder') from requests r where r.id=t.request_id),'') as folder from tasks t where t.id=?", args!(task_id))).flatten() else {
            return Err("Give a valid active task and node kind.".into());
        };
        if matches!(s(&tr["status"]).as_str(), "done" | "dropped") {
            return Err(format!("Cannot grant '{req}': task #{task_id} is already {}.", s(&tr["status"])));
        }
        let ok_hive = req == "hive" && (s(&tr["project"]).eq_ignore_ascii_case("hive") || self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&s(&tr["folder"]), &r.to_string_lossy())));
        if !self.kinds().iter().any(|k| k.eq_ignore_ascii_case(&req)) || (!matches!(req.as_str(), "vm" | "browser" | "mac" | "windows" | "phone") && !ok_hive) {
            return Err(format!("Deterministic capability policy denied '{req}' for task #{task_id}."));
        }
        let online = matches!(req.as_str(), "vm" | "hive") || self.db.all("select id, seen from nodes where lower(kind)=?", args!(&req)).iter().any(crate::hive::node_online);
        if list(&tr["nodes"]).iter().any(|k| k.eq_ignore_ascii_case(&req)) {
            return Ok(format!("Capability '{req}' is already granted to task #{task_id} ({}).", if online { "and is online" } else { "but no matching device is currently online" }));
        }
        ops::grant_nodes(self, ops::Actor::orchestrator(), task_id, std::slice::from_ref(&req))?;
        self.log(agent_id, task_id, 0, "hive", &format!("Deterministically granted '{req}' capability to task #{task_id}."));
        Ok(format!("Granted '{req}' capability to task #{task_id}. {}", if online { "Your updated tools are now active." } else { "Granted, though no matching device is currently online." }))
    }

    pub(crate) fn notify_parent_subagent_paused(self: &Arc<Self>, task: i64, kind: &str, why: &str, need: &str) {
        self.demote_assigned_target_tasks(task, now());
        let Some(row) = self.db.get(
            "select t.title, coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer), 0) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?",
            args!(task),
        ) else { return; };
        let pid = row["pid"].as_i64().unwrap_or(0);
        if pid <= 0 || pid == task { return; }
        self.drain_ready_subagent_slots(pid);
        let title = short(&s(&row["title"]), 80);
        let w = short(why.trim(), 220);
        let n = short(need.trim(), 220);
        let msg = if kind == "owner" {
            format!("Subagent #{task} ({title}) is waiting for owner input: {w} | Need: {n}")
        } else {
            format!("Subagent #{task} ({title}) paused ({kind}) — {w} | Next: {n}. Handle recovery, switch provider/model, finish its scoped work, or drop it so it doesn't stay stalled.")
        };
        let _ = self.message_task(pid, 0, &msg, "handoff");
    }

    pub(in crate::hive) fn escalate_stranded_idle_subagent(self: &Arc<Self>, aid: i64, tid: i64) {
        let (ts, why, need) = (now(), "Subagent remained idle after repeated recovery nudges without finishing.", "Inspect work, resume/reconfigure, complete target task(s), or drop.");
        self.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, progress=?, updated=? where id=? and status='idle' and coalesce(completed_at,0)=0", args!(why, need, format!("[needs] {}", short(why, 220)), ts, tid));
        self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid));
        self.nudges.lock().unwrap().remove(&aid);
        self.log(aid, tid, 0, "needs you", &format!("{why} Needs: {need}"));
        self.notify_parent_subagent_paused(tid, "error", why, need);
        self.bump();
    }
}
