use super::SubagentPoolCounts;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn resume_task(self: &Arc<Self>, task_id: i64) -> Result<(), String> {
        self.resume_task_with_retry(task_id, false).map(|_| ())
    }

    /// Resumes or retries a paused, errored, usage-limited, idle, queued, waiting, open,
    /// or orphaned-working task/subagent cleanly. Automatically clears stale error flags,
    /// fails over off exhausted provider/model buckets, and repairs missing agent rows.
    pub fn resume_task_with_retry(self: &Arc<Self>, task_id: i64, is_retry: bool) -> Result<Value, String> {
        let task = self.db.get("select status, agent_id, coalesce(mode,'worker') as mode, coalesce(request_id,0) as request_id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(quote,'') as quote, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(provider,'') as provider, coalesce(model,'') as model, coalesce(effort,'') as effort, coalesce(needs_is_error,0) as needs_is_error, coalesce(why,'') as why from tasks where id=?", args!(task_id)).ok_or("No such task.")?;
        let st = s(&task["status"]);
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let is_err = task["needs_is_error"].as_i64().unwrap_or(0) == 1;
        let prev_why = s(&task["why"]);
        let agent_exists = aid > 0 && self.db.get("select 1 from agents where id=?", args!(aid)).is_some();

        if st == "working" && agent_exists && self.is_agent_running(aid) && !is_err {
            return Ok(json!({"ok": true, "status": "working", "already_running": true, "switched": false}));
        }
        if st == "dropped" && !is_retry {
            return Err("This task was dismissed.".into());
        }
        if st == "done" && !is_retry && !is_err {
            return Err("Task is already done.".into());
        }
        self.reset_spin_breaker(task_id);
        if aid > 0 {
            if let Some(head_tid) = self.db.get("select task_id from agents where id=?", args!(aid)).and_then(|r| r["task_id"].as_i64()).filter(|&n| n > 0 && n != task_id) {
                self.reset_spin_breaker(head_tid);
            }
        }

        let (mut cur_p, mut cur_m, mut cur_e, mut switched, req_id_ctx) = (s(&task["provider"]), s(&task["model"]), s(&task["effort"]), false, task["request_id"].as_i64().unwrap_or(0));
        if cur_p.is_empty() { cur_p = self.engine_name().to_string(); }
        if cur_m.is_empty() && aid > 0 { cur_m = self.db.get("select coalesce(model,'') as m from agents where id=?", args!(aid)).map(|r| s(&r["m"])).unwrap_or_default(); }
        if cur_m.is_empty() && req_id_ctx > 0 { cur_m = self.db.get("select coalesce(json_extract(context,'$.model'),'') as m from requests where id=?", args!(req_id_ctx)).map(|r| s(&r["m"])).unwrap_or_default(); }
        let prev_quota_or_exp = matches!(
            crate::hive::router::classify_provider_error(&prev_why),
            crate::hive::router::ProviderErrorKind::Cooldown(_) | crate::hive::router::ProviderErrorKind::Expired
        );
        if prev_quota_or_exp || !crate::hive::router::is_model_available(self, &cur_p, &cur_m) {
            if let Some((next_p, next_m, next_e)) = crate::hive::router::pick_best_failover_target_for_task(self, task_id, &cur_p, &cur_m, &cur_e) {
                let mut cfg = json!({"provider": next_p.as_str(), "effort": next_e.as_str(), "resume": false});
                if !next_m.is_empty() { cfg["model"] = json!(next_m.as_str()); }
                if let Ok(sw) = self.update_task_config(task_id, &cfg) {
                    cur_p = s(&sw["provider"]); cur_m = s(&sw["model"]); cur_e = s(&sw["effort"]); switched = true;
                    if agent_exists { self.db.run("update agents set thread=NULL, updated=? where id=?", args!(now(), aid)); }
                    self.log(aid, task_id, 0, "hive", &format!("Auto-switched to {} ({cur_m} · {cur_e}) on resume after quota/provider error.", crate::setup::label(&cur_p)));
                }
            }
        }
        if !agent_exists && req_id_ctx > 0 {
            if let Some(rc) = self.db.get("select context from requests where id=?", args!(req_id_ctx)) {
                let ctx: Value = serde_json::from_str(&s(&rc["context"])).unwrap_or(Value::Null);
                if s(&ctx["failover_from"]).eq_ignore_ascii_case("mac") && s(&ctx["execution_target"]).eq_ignore_ascii_case("vm") && self.mac_compute_eligible().is_ok() {
                    let _ = self.handoff_task_node(task_id, "mac", "Mac is awake — restored unstarted task to Mac");
                }
            }
        }

        let (ts, mode) = (now(), s(&task["mode"]));
        if let Some(wait_res) = self.check_resume_deps_and_locks(task_id, aid, &task, ts, (&cur_p, &cur_m, &cur_e, switched)) { return Ok(wait_res); }
        if agent_exists {
            self.db.run("update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='Resuming…', completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?", args!(if mode == "checklist" { "open" } else { "idle" }, ts, task_id));
            if !self.is_agent_running(aid) {
                let sql = if mode == "checklist" { "update agents set status='idle', task_id=case when coalesce(task_id,0)<=0 then ? else task_id end, updated=? where id=?" } else { "update agents set status='idle', task_id=?, updated=? where id=?" };
                self.db.run(sql, args!(task_id, ts, aid));
            }
            let prompt = if switched { format!("Resumed on {} ({cur_m} · {cur_e}) — continue right where you left off.", crate::setup::label(&cur_p)) } else { "Resume where you left off.".to_string() };
            self.message_task(task_id, 0, &prompt, "owner")?;
            self.activate_assigned_target_tasks(task_id, ts);
            let final_st = self.db.get("select status from tasks where id=?", args!(task_id)).map(|r| s(&r["status"])).unwrap_or_else(|| "working".into());
            return Ok(json!({"ok": true, "status": final_st, "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}));
        }

        let req_id = task["request_id"].as_i64().unwrap_or(0);
        let parent_tid = (req_id > 0).then(|| self.db.get("select cast(coalesce(json_extract(context,'$.parent_task_id'),0) as integer) as pid from requests where id=?", args!(req_id)).and_then(|r| r["pid"].as_i64())).flatten().unwrap_or(0);
        if mode != "checklist" && parent_tid > 0 {
            let ro = self.is_readonly_subagent_task(task_id);
            if self.session_subagent_pool_counts(parent_tid).running_for(ro) >= SubagentPoolCounts::cap_for(ro) {
                self.db.run(
                    "update tasks set agent_id=null, status='queued', needs_is_error=0, needs_kind='', resume_at=0, progress='Queued for available subagent slot…', why=null, need=null, completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?",
                    args!(ts, task_id),
                );
                self.log(0, task_id, 0, "hive", "Resumed — queued until a subagent slot opens.");
                self.bump();
                return Ok(json!({"ok": true, "status": "queued", "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}));
            }
        }
        let launch_st = if mode == "checklist" { "open" } else { "queued" };
        self.db.run(
            "update tasks set agent_id=null, status=?, needs_is_error=0, needs_kind='', resume_at=0, progress='Starting…', why=null, need=null, completed_at=case when status='done' then 0 else completed_at end, updated=? where id=?",
            args!(launch_st, ts, task_id),
        );
        self.log(0, task_id, 0, "hive", "Resumed — launching agent.");
        self.bump();
        if mode == "checklist" { self.wake_project_lead_for_resumed_checklist(task_id, &s(&task["project"])); }
        else if self.is_stub() { self.start_agent(task_id); }
        else { let me = self.clone(); std::thread::spawn(move || me.start_agent(task_id)); }
        let final_st = self.db.get("select status from tasks where id=?", args!(task_id)).map(|r| s(&r["status"])).unwrap_or_else(|| "working".into());
        Ok(json!({"ok": true, "status": final_st, "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}))
    }
}
