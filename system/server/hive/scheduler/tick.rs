use crate::hive::scheduler_lifecycle::SubagentPoolCounts;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use std::sync::Arc;

impl Hive {
    pub fn tick(self: &Arc<Self>) {
        self.reconcile_statuses_inner(false);
        self.demote_stale_working_tasks();
        let _ = self.reconcile_subagent_task_parity();
        self.sweep_terminal_agent_tabs();
        let _ = self.check_mac_vitals_failover();
        let stale_ext = now() - 600_000;
        let stale_done: Vec<i64> = self.db.all("select id from tasks where status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(stale_ext))
            .into_iter().filter_map(|r| r["id"].as_i64()).filter(|&id| id > 0).collect();
        if !stale_done.is_empty() {
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where status='working' and coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='' and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(stale_ext));
            for tid in stale_done { self.unblock_dependents(tid); }
        }
        self.db.run("update tasks set status='idle', updated=? where status='working' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and agent_id in (select id from agents where kind='claude' and coalesce(updated,at,0)<?)", args!(now(), stale_ext));
        self.db.run("update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?", args!(stale_ext));
        self.db.run("update tasks set status='dropped', updated=? where status='idle' and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and coalesce(updated,at,0)<?", args!(now(), now() - 7 * 86_400_000));

        let bp_defer = self.backpressure_deferred();
        let mut woken_agents = std::collections::HashSet::<i64>::new();
        let mut dropped_wakes: std::collections::HashMap<(i64, i64), Vec<(i64, String, Vec<String>)>> = std::collections::HashMap::new();
        for t in self.db.all("select t.id, t.agent_id, t.title, coalesce(t.project,'') as project, coalesce(t.progress,'') as progress, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, coalesce(t.resume_at,0) as resume_at, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(a.role,'') as agent_role, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.status in ('open','queued','waiting_on') or (t.status='needs' and coalesce(t.needs_is_error,0)=0 and (lower(coalesce(t.need,'')) like '%prerequisite was dropped without completing%' or (lower(trim(coalesce(t.why,''))) like 'prerequisite %' and lower(coalesce(t.why,'')) like '%was dropped%'))) order by t.id", &[]) {
            let id = t["id"].as_i64().unwrap_or(0);
            let is_remediation = s(&t["req_node"]) == "vitals";
            let deps = self.task_deps(&t);
            let st_now = s(&t["status"]);
            let mut dropped_deps: Vec<(i64, String, String, String, String)> = Vec::new();
            for &dep in &deps {
                let Some(dr) = self.db.get("select status, coalesce(title,'') as title, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, coalesce(assignee,'agent') as assignee from tasks where id=?", args!(dep)) else { continue };
                if s(&dr["status"]) == "dropped" {
                    dropped_deps.push((dep, s(&dr["title"]), s(&dr["outcome"]), s(&dr["progress"]), s(&dr["assignee"])));
                }
            }
            if !dropped_deps.is_empty() || (st_now == "needs" && Self::is_dropped_prereq_needs_row(&t)) {
                let (_, _, wake) = self.reconcile_dropped_deps(&t, &deps, &dropped_deps);
                if let Some((laid, ltid, ctid, cttl, dts)) = wake { dropped_wakes.entry((laid, ltid)).or_default().push((ctid, cttl, dts)); }
                continue;
            }
            if st_now == "needs" { continue; }
            let mut wait_dep = false;
            for dep in deps {
                let st = self.db.get("select status from tasks where id=?", args!(dep)).map(|r| s(&r["status"])).unwrap_or_default();
                if st != "done" { wait_dep = true; break; }
            }
            if wait_dep { continue; }
            if s(&t["assignee"]) == "owner" {
                if st_now == "waiting_on" { self.db.run("update tasks set status='open', updated=? where id=? and status not in ('done','dropped')", args!(now(), id)); self.bump(); }
                continue;
            }
            let parent_tid = t["parent_task_id"].as_i64().unwrap_or(0);
            let run_at = t["run_at"].as_i64().unwrap_or(0);
            let resume_at = t["resume_at"].as_i64().unwrap_or(0);
            let aid = t["agent_id"].as_i64().unwrap_or(0);
            let can_start_queued = matches!(st_now.as_str(), "queued" | "waiting_on") && run_at <= now() && resume_at <= now() && (parent_tid > 0 || (st_now == "queued" && run_at > 0)) && !crate::hive::parking::is_parked_or_paused_progress(&s(&t["progress"]));
            if can_start_queued && parent_tid > 0 && aid > 0 {
                if bp_defer && !is_remediation && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if crate::hive::catchup_view::backing_target_has_unmet_deps(self, id) { continue; }
                let ro = self.is_readonly_subagent_task(id);
                if self.session_subagent_pool_counts(parent_tid).running_for(ro) < SubagentPoolCounts::cap_for(ro) {
                    let _ = self.resume_task(id);
                } else if st_now == "waiting_on" {
                    self.db.run("update tasks set status='queued', progress='', updated=? where id=? and status='waiting_on'", args!(now(), id));
                    self.bump();
                }
                continue;
            }
            if st_now == "waiting_on" && aid > 0 && (s(&t["mode"]) == "checklist" || s(&t["mode"]) == "external") {
                if self.is_retired_project_agent(aid, &s(&t["project"]), parent_tid > 0 || s(&t["mode"]) == "subagent") { continue; }
                let ts = now();
                if run_at > ts {
                    self.db.run("update tasks set status='queued', updated=? where id=? and status='waiting_on'", args!(ts, id));
                    self.bump();
                    continue;
                }
                let ag = self.db.get("select status, kind, coalesce(role,'') as role from agents where id=?", args!(aid));
                let a_status = ag.as_ref().map(|r| s(&r["status"])).unwrap_or_default();
                let is_ext = ag.as_ref().is_some_and(|r| s(&r["kind"]) == "claude" || s(&r["role"]) == "external");
                let agent_working = a_status == "working" || self.running.lock().unwrap().contains_key(&aid);
                let working_now = self.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='working'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0).max(0) as usize;
                let next_st = if agent_working && working_now < self.checklist_working_cap(aid) { "working" } else { "open" };
                self.db.run(
                    "update tasks set status=?, progress=case when lower(coalesce(progress,'')) like 'waiting%' then '' else progress end, started_at=case when ?='working' and coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=? and status='waiting_on'",
                    args!(next_st, next_st, ts, ts, id),
                );
                self.log(aid, id, 0, "hive", &format!("All prerequisites completed — task #{id} unblocked ({next_st})."));
                if !agent_working && !is_ext && matches!(a_status.as_str(), "idle" | "done") && resume_at <= ts {
                    let has_active = self.db.get("select 1 from tasks where agent_id=? and status in ('working','needs') and coalesce(assignee,'agent')!='owner' limit 1", args!(aid)).is_some();
                    if !has_active && !self.has_active_or_pending_subagent_for_target(id) && woken_agents.insert(aid) {
                        let _ = self.message_task(id, 0, &format!("Prerequisites completed — task #{id} is now unblocked and ready."), "hive-dependency");
                    }
                }
                self.bump();
                continue;
            }
            if st_now == "waiting_on" && aid > 0 && parent_tid == 0 && !matches!(s(&t["mode"]).as_str(), "checklist" | "external") && self.is_subagent_task(aid, id) && !crate::hive::parking::is_parked_or_paused_progress(&s(&t["progress"])) {
                if self.is_retired_project_agent(aid, &s(&t["project"]), true) { continue; }
                let ts = now();
                if run_at > ts {
                    self.db.run("update tasks set status='queued', updated=? where id=? and status='waiting_on'", args!(ts, id));
                    self.bump();
                    continue;
                }
                if resume_at > ts { continue; }
                if bp_defer && !is_remediation && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if crate::hive::catchup_view::backing_target_has_unmet_deps(self, id) { continue; }
                let eff_pid = self.owning_lead_task_for(id, aid).unwrap_or(0);
                let ro = self.is_readonly_subagent_task(id);
                if eff_pid <= 0 || self.session_subagent_pool_counts(eff_pid).running_for(ro) < SubagentPoolCounts::cap_for(ro) {
                    let _ = self.resume_task(id);
                } else {
                    self.db.run("update tasks set status='queued', progress='', updated=? where id=? and status='waiting_on'", args!(ts, id));
                    self.bump();
                }
                continue;
            }
            if (matches!(st_now.as_str(), "open" | "waiting_on") || can_start_queued) && aid <= 0 && s(&t["mode"]) != "checklist" && !crate::hive::parking::is_parked_or_paused_progress(&s(&t["progress"])) {
                if run_at > now() { self.db.run("update tasks set status='queued', agent_id=null, updated=? where id=? and status not in ('done','dropped')", args!(now(), id)); continue; }
                if bp_defer && !is_remediation && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if parent_tid > 0 {
                    if crate::hive::catchup_view::backing_target_has_unmet_deps(self, id) { continue; }
                    let ro = self.is_readonly_subagent_task(id);
                    let cap = SubagentPoolCounts::cap_for(ro);
                    if self.session_subagent_pool_counts(parent_tid).running_for(ro) >= cap {
                        if st_now != "queued" || resume_at > 0 {
                            let lane = if ro { "reader" } else { "writer" };
                            self.db.run("update tasks set status='queued', agent_id=null, resume_at=0, progress=?, updated=? where id=? and status not in ('done','dropped')", args!(format!("Queued for balanced concurrency ({cap}/{cap} active {lane} subagent slots in use) — starts automatically when a slot opens."), now(), id));
                            self.bump();
                        }
                        continue;
                    }
                }
                self.db.run("update tasks set status='working', agent_id=null, resume_at=0, progress='', updated=? where id=? and status not in ('done','dropped')", args!(now(), id));
                if self.is_stub() { self.start_agent(id); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(id)); }
            }
        }
        if !dropped_wakes.is_empty() { self.dispatch_dropped_prereq_wakes(dropped_wakes, &mut woken_agents); }
        let wake_ts = now();
        for a in self.db.all("select id from agents where coalesce(kind,'')!='claude' and coalesce(role,'')!='external' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks t left join requests r on r.id=t.request_id where t.agent_id=agents.id and t.status in ('queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?1 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?1 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later'))", args!(wake_ts)) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || self.is_agent_running(aid) { continue; }
            for t in self.db.all("select t.id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(r.node,'') as req_node, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.agent_id=?1 and t.status in ('queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=?2 and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?2 and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') order by t.id", args!(aid, wake_ts)) {
                if self.is_retired_project_agent(aid, &s(&t["project"]), t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["mode"]) == "subagent") { continue; }
                if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
                if self.unresolved_deps(&self.task_deps(&t)).is_empty() { self.start_agent(t["id"].as_i64().unwrap_or(0)); break; }
            }
        }
        self.wake_idle_lead_checklists(wake_ts, bp_defer, &mut woken_agents);
        for t in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, coalesce(t.mode,'worker') as mode, coalesce((select r.node from requests r where r.id=t.request_id),'') as req_node, cast(coalesce((select json_extract(r.context,'$.parent_task_id') from requests r where r.id=t.request_id),0) as integer) as parent_task_id from tasks t where t.status='queued' and coalesce(t.resume_at,0)>0 and t.resume_at<=?", args!(now())) {
            let (id, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if self.is_retired_project_agent(aid, &s(&t["project"]), t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["mode"]) == "subagent") { continue; }
            if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
            self.db.run("update tasks set resume_at=0, needs_is_error=0, needs_kind='' where id=?", args!(id));
            let _ = self.message_task(id, 0, "Scheduled retry/quota resume time reached — continue right where you left off.", "hive");
        }
        let rep_now = now();
        for t in self.db.all(
            "select t.id, coalesce(t.project,'') as project, coalesce(t.agent_id,0) as agent_id, t.every, cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer) as repeat_mins, coalesce(r.node,'') as req_node from tasks t left join requests r on r.id=t.request_id where t.status='done' and coalesce(t.mode,'worker')!='checklist' and (t.every>0 or cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0) and t.updated<=?-case when cast(coalesce(json_extract(r.context,'$.repeat_every_mins'),0) as integer)>0 then cast(json_extract(r.context,'$.repeat_every_mins') as integer)*60000 else t.every*3600000 end",
            args!(rep_now),
        ) {
            if bp_defer && s(&t["req_node"]) != "vitals" && self.backpressure_deferred_for_project(&s(&t["project"])) { continue; }
            let (id, aid, every, rm) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["every"].as_i64().unwrap_or(0), t["repeat_mins"].as_i64().unwrap_or(0));
            if self.is_retired_project_agent(aid, &s(&t["project"]), false) { continue; }
            if aid > 0 && (self.is_agent_running(aid) || self.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working")) {
                continue;
            }
            // Always advance `tasks.updated` (preserving `reviewed_at` if already read) BEFORE firing
            // so a repeating task triggers at most once per interval even when `message_task` returns
            // `Ok(())` without changing `status` away from `'done'`.
            let bt = now();
            self.db.run("update tasks set reviewed_at=case when coalesce(reviewed_at,0)>0 and reviewed_at>=coalesce(updated,0) then ? else reviewed_at end, updated=? where id=?", args!(bt, bt, id));
            let cad = if rm > 0 { format!("{rm}m") } else { format!("{every}h") };
            if let Err(e) = self.message_task(
                id,
                0,
                &format!("Time for this task's next run (repeats every {cad}): do it again."),
                "hive",
            ) {
                eprintln!("couldn't repeat task {id}: {e}");
            }
        }
        self.sweep_unseen_native_steers();
        self.sweep_orphans_and_stranded_subagents(bp_defer);
        self.tick_object_triggers();
    }
}
