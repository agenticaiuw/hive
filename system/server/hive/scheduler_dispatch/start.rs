use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use std::sync::Arc;

impl Hive {
    pub(in crate::hive) fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        let (raw, bare) = crate::ops::session_args(name);
        let sql = format!(
            "select a.id from agents a where coalesce(a.role,'')!='subagent' and {} order by case when exists (select 1 from projects p where p.lead_agent_id=a.id) then 0 else 1 end, (select count(*) from tasks t where t.agent_id=a.id and t.status!='dropped') desc, a.id desc limit 1",
            crate::ops::SESSION_NAME_SQL
        );
        if let Some(a) = self.db.get(&sql, args!(raw, bare)) {
            let id = a["id"].as_i64().unwrap_or(0);
            if self.is_worker_running(id) || self.is_hive_managed_worker(id) {
                self.db.run("update agents set updated=?1 where id=?2", args!(now(), id));
            } else {
                self.db.run("update agents set task_id=case when ?1>0 then ?1 else task_id end, role='external', kind='claude', status='working', updated=?2 where id=?3", args!(task, now(), id));
            }
            return id;
        }
        self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'working',?,?)", args!(task, name, now(), now()))
    }

    fn ready_for_task(&self, agent: i64) -> bool {
        self.db.get("select 1 from agents a join tasks t on t.id=a.task_id where a.id=? and a.status in ('idle','done') and t.status='done'", args!(agent)).is_some()
            && !self.running.lock().unwrap().contains_key(&agent)
    }

    pub fn start_agent(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let Some(task) = self.db.get("select * from tasks where id=?", args!(task_id)) else {
            return;
        };
        if s(&task["assignee"]) == "owner" || !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued" | "waiting_on")
            || (task["agent_id"].as_i64().filter(|&a| a > 0).is_some() && s(&task["status"]) == "working") { return; }
        if !self.is_stub() {
            let req_id = task["request_id"].as_i64().unwrap_or(0);
            let is_vitals = req_id > 0 && self.db.get("select coalesce(node,'') as node from requests where id=?", args!(req_id)).is_some_and(|r| s(&r["node"]) == "vitals");
            if !is_vitals {
                if let crate::vitals::BackpressureDecision::Defer { reason, retry_ms } = self.backpressure_decision_for_project(false, &s(&task["project"])) {
                    let (ts, prog) = (now(), format!("[backpressure] {}", short(&reason, 200)));
                    let changed = s(&task["status"]) != "queued" || s(&task["progress"]) != prog;
                    self.db.run("update tasks set status='queued', resume_at=?, progress=?, updated=? where id=?", args!(ts + retry_ms, prog.clone(), ts, task_id));
                    if changed { self.log(task["agent_id"].as_i64().unwrap_or(0), task_id, 0, "hive", &prog); }
                    self.bump();
                    return;
                }
            }
        }
        let selection = self.resolve_engine(&s(&task["provider"])).and_then(|eng| {
            let (model, effort) = self.resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))?;
            Ok((eng, model, effort))
        });
        let (eng, resolved_m, effort) = match selection {
            Ok(selection) => selection,
            Err(e) => {
                let (ts, need) = (now(), "Sign in on Accounts or choose another AI provider.");
                self.db.run(
                    "update tasks set status='needs', needs_is_error=1, needs_kind='error', resume_at=0, why=?, need=?, updated=? where id=? and status not in ('done','dropped')",
                    args!(e.clone(), need, ts, task_id),
                );
                self.log(0, task_id, 0, "hive", &e);
                self.demote_assigned_target_tasks(task_id, ts);
                drop(_lock);
                if self.is_subagent_task(0, task_id) { self.notify_parent_subagent_paused(task_id, "error", &e, need); }
                self.bump();
                return;
            }
        };
        let kind = Self::worker_kind_for(&eng);
        let model = crate::hive::model_family(&eng, &resolved_m);
        let owner = task["agent_id"].as_i64().filter(|&a| a > 0).or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self.db.get("select 1 from agents where id=? and kind=? and coalesce(role,'')!='external'", args!(cont, kind)).is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        if owner.is_some_and(|aid| self.is_external_agent(aid)) {
            return;
        }
        let agent = if let Some(aid) = owner {
            let own = self.db.get("select task_id, status from agents where id=?", args!(aid)).is_some_and(|r| r["task_id"].as_i64() == Some(task_id) && matches!(s(&r["status"]).as_str(), "idle" | "done"));
            if !own || self.running.lock().unwrap().contains_key(&aid) {
                self.db.run("update tasks set agent_id=?, status='queued' where id=?", args!(aid, task_id));
                if !self.ready_for_task(aid) { self.bump(); return; }
            }
            if s(&task["mode"]) == "checklist" {
                self.db.run("update agents set task_id=?, status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            } else {
                self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            }
            aid
        } else {
            let role = crate::hive::project_lead::worker_role_for_task(self, &task);
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,?,?,'working',?,?,?,?)",
                args!(task_id, kind, role, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        let ts = now();
        let upd = if owner.is_some() { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?" } else { "update tasks set agent_id=?, status='working', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and agent_id is null" };
        self.db.run(upd, args!(agent, ts, ts, task_id));
        self.activate_assigned_target_tasks(task_id, ts);
        self.spawn_turn(agent, "Start on your task now.".into());
        self.bump();
    }
}
