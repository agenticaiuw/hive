use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    fn heal_task_done(&self, row: &Value, healed: &mut Vec<i64>) {
        let (tid, aid, mode) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0), s(&row["mode"]));
        if tid <= 0 { return; }
        let superseded_root = aid > 0 && !matches!(mode.as_str(), "checklist" | "external") && row["completed_at"].as_i64().unwrap_or(0) > 0
            && self.db.get("select 1 from tasks where agent_id=? and id>? and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(aid, tid)).is_some();
        if superseded_root {
            let rev = row["reviewed_at"].as_i64().unwrap_or(0).max(row["updated"].as_i64().unwrap_or(0)).max(1);
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null, reviewed_at=? where id=?", args!(rev, tid));
        } else {
            self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(tid));
        }
        healed.push(tid);
    }

    fn prune_deadlocked_deps(&self, prune_dropped: bool) -> bool {
        let mut changed = false;
        for row in self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.task_id,0) as root_tid, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join agents a on a.id=t.agent_id where t.status in ('open','queued','waiting_on','working','idle') and (coalesce(t.depends_on,0)>0 or trim(coalesce(t.depends_on_json,''))!='') order by t.id desc",
            &[],
        ) {
            let (tid, aid, mode, root_tid, deps) = (
                row["id"].as_i64().unwrap_or(0),
                row["agent_id"].as_i64().unwrap_or(0),
                s(&row["mode"]),
                row["root_tid"].as_i64().unwrap_or(0),
                self.task_deps(&row),
            );
            if tid <= 0 || deps.is_empty() { continue; }
            let self_targets = self.raw_assigned_target_tasks(tid);
            let kept: Vec<i64> = deps.iter().copied().filter(|&d| {
                if d <= 0 || d == tid || self_targets.contains(&d) { return false; }
                let Some(dr) = self.db.get("select coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee, coalesce(status,'') as status, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress from tasks where id=?", args!(d)) else { return false };
                if prune_dropped && s(&dr["status"]) == "dropped" {
                    let is_cascade_or_sub = s(&dr["assignee"]).eq_ignore_ascii_case("owner")
                        || Self::superseded_by_task_id(&s(&dr["outcome"]), &s(&dr["progress"])).is_some()
                        || { let low = format!("{} {}", s(&dr["outcome"]), s(&dr["progress"])).to_ascii_lowercase(); low.contains("archive") || low.contains("canceled by owner") || low.contains("cancelled by owner") };
                    if !is_cascade_or_sub { return false; }
                }
                let same_agent = aid > 0 && dr["agent_id"].as_i64().unwrap_or(0) == aid;
                let dr_mode = s(&dr["mode"]);
                if same_agent && s(&dr["assignee"]) != "owner" {
                    if (root_tid > 0 && d == root_tid && dr_mode != "checklist")
                        || (mode == "checklist" && !matches!(dr_mode.as_str(), "checklist" | "external"))
                    {
                        return false;
                    }
                }
                !self.has_dep_cycle(tid, &[d])
            }).collect();
            if kept.len() != deps.len() {
                let (dep, dep_json) = (kept.first().copied().unwrap_or(0), if kept.is_empty() { String::new() } else { json!(kept).to_string() });
                if self.unresolved_deps(&kept).is_empty() && !matches!(mode.as_str(), "checklist" | "external") {
                    let is_sub = self.is_subagent_task(aid, tid);
                    let next_st = if is_sub { if crate::hive::catchup_view::backing_target_has_unmet_deps(self, tid) { "waiting_on" } else { "queued" } } else { "open" };
                    let dead_working_sub = is_sub && next_st == "queued" && (aid <= 0 || !self.running.lock().unwrap().contains_key(&aid));
                    self.db.run("update tasks set depends_on=?, depends_on_json=?, agent_id=case when coalesce(agent_id,0)<=0 or ? then null else agent_id end, status=case when status='waiting_on' or (status='working' and ?) then ? else status end, progress=case when (status='waiting_on' or (status='working' and ?)) and ?!='waiting_on' and lower(coalesce(progress,'')) like 'waiting%' then '' else progress end where id=?", args!(dep, dep_json, dead_working_sub as i64, dead_working_sub as i64, next_st, dead_working_sub as i64, next_st, tid));
                } else {
                    self.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dep_json, tid));
                }
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn reconcile_statuses(self: &Arc<Self>) {
        self.reconcile_statuses_inner(true);
    }

    pub(crate) fn reconcile_statuses_inner(self: &Arc<Self>, prune_dropped: bool) {
        if self.db.get("select 1 from messages m join agents a on a.id=m.to_agent where m.kind='inbox' and m.seen=0 and coalesce(a.role,'')!='external' and coalesce(a.kind,'')!='claude' limit 1", &[]).is_some() {
            self.db.run("update messages set seen=1 where kind='inbox' and seen=0 and to_agent in (select id from agents where coalesce(role,'')!='external' and coalesce(kind,'')!='claude')", &[]);
        }
        // A stopped worker cannot leave its task claiming to be running. Keep the
        // activity timestamp so the watchdog can still supervise unfinished work.
        for row in self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.needs_kind,'') as needs_kind, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(a.role,'') as agent_role, coalesce(t.mode,'worker') as mode, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id from tasks t left join agents a on a.id=t.agent_id where t.status='needs' and (trim(coalesce(t.needs_kind,''))='' or lower(trim(t.needs_kind))='owner')",
            &[],
        ) {
            let (tid, aid) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 { continue; }
            let is_sub = row["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&row["agent_role"]) == "subagent" || s(&row["mode"]) == "subagent";
            let has_apr = ops::has_pending_approval(self, aid, tid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&row, is_sub) };
            let cur_nk = s(&row["needs_kind"]).trim().to_ascii_lowercase();
            if cur_nk == "owner" && (!is_sub || has_apr) && nk == "owner" { continue; }
            if !nk.is_empty() && nk != cur_nk {
                let set_err = i64::from(nk == "error");
                self.db.run("update tasks set needs_kind=?, needs_is_error=case when ?=1 then 1 else needs_is_error end where id=?", args!(nk, set_err, tid));
                if nk != "owner" {
                    ops::resolve_open_clarifications(self, tid, aid, if is_sub { "routed_to_parent" } else { "non_owner_needs_reconciled" });
                }
            }
        }
        let (mut healed_ids, ts) = (Vec::<i64>::new(), now());
        let deps_pruned = self.prune_deadlocked_deps(prune_dropped);
        let live: std::collections::HashSet<i64> = self.running.lock().unwrap().keys().copied().collect();
        crate::hive::catchup_view::heal_demoted_waiting_subagents(self, &live, ts, &mut healed_ids);
        // Self-heal already-completed tasks stuck in 'working' before any idle demotion pass.
        for row in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(t.completed_at,0) as completed_at, coalesce(a.status,'') as a_status, coalesce(a.task_id,0) as a_task_id, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!=''", &[]) {
            let (tid, aid, mode, a_status, a_task_id) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0), s(&row["mode"]), s(&row["a_status"]), row["a_task_id"].as_i64().unwrap_or(0));
            let is_live = live.contains(&aid) && a_task_id == tid;
            let should_heal = tid > 0 && self.unresolved_deps(&self.task_deps(&row)).is_empty() && !self.has_unanswered_owner_messages(tid, aid) && match mode.as_str() {
                "checklist" => true,
                "external" => a_status != "working" || (a_task_id > 0 && a_task_id != tid) || self.db.get("select 1 from tasks n where n.agent_id=? and n.id!=? and n.status!='dropped' and coalesce(n.assignee,'agent')!='owner' and (n.status in ('working','open','needs','waiting_on') or n.id>?) limit 1", args!(aid, tid, tid)).is_some(),
                _ => !is_live && (a_status != "working" || (a_task_id > 0 && a_task_id != tid) || (aid > 0 && self.db.get("select 1 from tasks c where c.agent_id=? and c.id!=? and coalesce(c.mode,'worker')='checklist' and c.status!='dropped' limit 1", args!(aid, tid)).is_some())),
            };
            if should_heal { self.heal_task_done(&row, &mut healed_ids); }
        }
        self.db.run("update tasks set status='idle' where status='working' and coalesce(mode,'worker')!='checklist' and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') and coalesce(updated,at,0)<? and agent_id in (select id from agents where status='idle')", args!(ts - 120_000));
        self.db.run(
            "update agents set task_id=coalesce((select t.id from tasks t where t.agent_id=agents.id and t.status='working' and coalesce(t.assignee,'agent')!='owner' order by t.id desc limit 1), task_id) where status='working' and exists (select 1 from tasks where id=agents.task_id and status in ('done','dropped','needs','waiting_on'))",
            &[],
        );
        for a in self.db.all("select a.id, (select status from tasks where id=a.task_id) as t_status from agents a where a.status='working' and exists (select 1 from tasks where id=a.task_id and status in ('done','dropped','needs','waiting_on')) and not exists (select 1 from tasks where agent_id=a.id and status='working' and coalesce(assignee,'agent')!='owner')", &[]) {
            let aid = a["id"].as_i64().unwrap_or(0);
            if aid <= 0 || live.contains(&aid) { continue; }
            self.db.run("update agents set status=? where id=?", args!(if s(&a["t_status"]) == "done" { "done" } else { "idle" }, aid));
        }
        for row in self.db.all("select t.id, t.agent_id, coalesce(t.completed_at,0) as completed_at, trim(coalesce(t.outcome,'')) as outcome, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t join agents a on a.id=t.agent_id left join tasks pt on pt.id=a.task_id where t.status='working' and coalesce(t.mode,'worker')='checklist' and coalesce(t.assignee,'agent')!='owner' and (a.status='done' or pt.status in ('done','needs','dropped','idle'))", &[]) {
            let (tid, aid) = (row["id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || live.contains(&aid) || self.has_active_checklist_subagent(tid, ts) { continue; }
            if row["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&row["outcome"]).is_empty() && self.unresolved_deps(&self.task_deps(&row)).is_empty() { self.heal_task_done(&row, &mut healed_ids); }
            else { self.db.run("update tasks set status='idle' where id=?", args!(tid)); }
        }
        for t in self.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(t.completed_at,0) as completed_at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json from tasks t left join requests r on r.id=t.request_id where ((t.status in ('idle','queued') and (coalesce(t.completed_at,0)>0 or (coalesce(t.mode,'worker')!='checklist' and not exists (select 1 from tasks c where c.agent_id=t.agent_id and c.id!=t.id and c.mode='checklist' and c.status!='dropped'))) and coalesce(t.progress,'') not in ('Paused by owner.','Parked for later') and trim(coalesce(t.outcome,''))!='') or (t.status='waiting_on' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='')) and coalesce(t.assignee,'agent')!='owner' and coalesce(t.resume_at,0)<=? and cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer)<=?", args!(ts, ts)) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || !self.unresolved_deps(&self.task_deps(&t)).is_empty() { continue; }
            let has_open_children = if s(&t["mode"]) == "checklist" { self.has_active_checklist_subagent(tid, ts) } else { !self.is_subagent_task(aid, tid) && (!self.non_done_child_subagents(tid, aid, false).is_empty() || self.session_subagent_counts(tid).0 > 0) };
            if !has_open_children && !self.has_unanswered_owner_messages(tid, aid) { self.heal_task_done(&t, &mut healed_ids); }
        }
        for t in self.db.all("select t.id, t.agent_id, coalesce(t.outcome,'') as outcome, coalesce(t.completed_at,0) as completed_at from tasks t join agents a on a.id=t.agent_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and a.status='done'", &[]) {
            let (tid, aid) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0));
            if tid <= 0 || live.contains(&aid) || self.has_unanswered_owner_messages(tid, aid) { continue; }
            let open_ck = self.db.get("select count(*) as n from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status not in ('done','dropped')", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            let last_done = self.db.get("select coalesce(nullif(trim(progress),''), nullif(trim(outcome),''), title) as p from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status='done' order by id desc limit 1", args!(aid)).map(|r| s(&r["p"])).unwrap_or_default();
            let already_completed = t["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&t["outcome"]).trim().is_empty();
            if already_completed || (open_ck == 0 && (!last_done.is_empty() || !s(&t["outcome"]).trim().is_empty())) {
                let p = if !last_done.is_empty() { short(&last_done, 240) } else { format!("[done] {}", short(s(&t["outcome"]).trim(), 230)) };
                self.db.run("update tasks set status='done', needs_kind='', why=null, need=null, progress=?, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(p, ts, tid));
                healed_ids.push(tid);
            } else { self.db.run("update tasks set status='idle', progress=case when progress like '[blocked]%' or lower(progress) like 'waiting%' then '' else progress end where id=?", args!(tid)); }
        }
        for q in self.db.all("select t.id, t.agent_id, coalesce(t.resume_at,0) as resume_at, coalesce(t.completed_at,0) as completed_at, trim(coalesce(t.outcome,'')) as outcome, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce((select json_extract(r.context,'$.run_at') from requests r where r.id=t.request_id),0) as integer) as run_at from tasks t join agents a on a.id=t.agent_id where t.status='queued' and a.status in ('idle','done') and coalesce(t.updated,t.at,0)<?", args!(ts - 300_000)) {
            let (tid, aid) = (q["id"].as_i64().unwrap_or(0), q["agent_id"].as_i64().unwrap_or(0));
            if live.contains(&aid) || q["resume_at"].as_i64().unwrap_or(0) > ts || q["run_at"].as_i64().unwrap_or(0) > ts || !self.unresolved_deps(&self.task_deps(&q)).is_empty() { continue; }
            if q["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&q["outcome"]).is_empty() {
                self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(tid));
                healed_ids.push(tid);
            } else {
                self.db.run("update tasks set status='idle' where id=?", args!(tid));
            }
        }
        healed_ids.sort_unstable();
        healed_ids.dedup();
        if !healed_ids.is_empty() {
            for tid in healed_ids { self.unblock_dependents(tid); }
            self.bump();
        } else if deps_pruned {
            self.bump();
        }
        if self.reconcile_subagent_task_parity() { self.bump(); }
        self.db.run(
            "update approvals set status='expired', decided_at=? where status='pending' and task_id>0 and exists (select 1 from tasks where id=approvals.task_id and status in ('done','dropped'))",
            args!(ts),
        );
        for a in self.db.all("select id, tool, detail, summary from approvals where status='pending' and action in ('destructive_shell','outbound_message','restart_hive')", &[]) {
            let (id, tool, det, sum) = (s(&a["id"]), s(&a["tool"]), s(&a["detail"]), s(&a["summary"]));
            match Self::classify_one_way_door(&tool, &json!({"command": det})) {
                None => { self.db.run("update approvals set status='dismissed', decided_at=? where id=? and status='pending'", args!(ts, id)); }
                Some((_, next)) if next != sum => { self.db.run("update approvals set summary=? where id=? and status='pending'", args!(next, id)); }
                _ => {}
            }
        }
    }
}
