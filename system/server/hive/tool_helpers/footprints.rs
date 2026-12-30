//! Task file/resource footprint overlap resolution, checklist replacement authorization, and subagent verify commands.
use super::super::Hive;
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(in crate::hive) struct ActiveFootprint { pub tid: i64, pub status: String, pub same_scope: bool, pub writes: Vec<String>, pub reads: Vec<String> }

#[derive(Default)]
pub(in crate::hive) struct FootprintMatchPlan { pub auto_deps: Vec<i64>, pub overlap_paths: Vec<String>, pub defer_after_new: Vec<i64> }

impl Hive {
    pub(in crate::hive) fn active_footprints_detailed(&self, agent: i64, project: &str, folder_norm: &str) -> Vec<ActiveFootprint> {
        let stale_cutoff = crate::db::now().saturating_sub(2 * 3_600_000);
        let own_root = if agent > 0 {
            self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent)).and_then(|r| r["tid"].as_i64()).unwrap_or(0)
        } else { 0 };
        let rows = self.db.all(
            "select t.id, coalesce(t.agent_id,0) as agent_id, t.project, t.status, coalesce(t.updated, t.at, 0) as updated, coalesce(a.status,'') as agent_status, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id, o.data_json from objects o join tasks t on t.id=cast(json_extract(o.data_json,'$.task_id') as integer) left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where o.kind='hive_config' and o.scope like 'task_footprint:%' and t.status in ('open','working','waiting_on','queued','needs') order by t.id asc",
            &[],
        );
        let mut out = Vec::new();
        for r in rows {
            let (tid, row_aid, row_proj, st, upd, ag_st, parent_tid) = (
                r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["project"]), s(&r["status"]),
                r["updated"].as_i64().unwrap_or(0), s(&r["agent_status"]), r["parent_task_id"].as_i64().unwrap_or(0),
            );
            if tid <= 0 || (agent > 0 && row_aid == agent) || (own_root > 0 && tid == own_root) { continue; }
            let data: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
            let list_of = |k: &str| data[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.is_empty()).collect::<Vec<_>>();
            let (writes, reads) = (list_of("writes"), list_of("reads"));
            let has_global = writes.iter().chain(reads.iter()).any(|tok| Self::is_global_resource_footprint(tok));
            if matches!(st.as_str(), "waiting_on" | "needs") && upd < stale_cutoff { continue; }
            if st == "needs" && ag_st != "working" { continue; }
            if st == "waiting_on" && !has_global && parent_tid <= 0 && ag_st != "working" { continue; }
            let row_folder = s(&data["folder"]);
            let eff_row_proj = if !row_proj.trim().is_empty() { row_proj } else { s(&data["project"]) };
            let same_scope = self.footprints_same_scope(project, folder_norm, &eff_row_proj, &row_folder);
            let (eff_writes, eff_reads) = if same_scope {
                (writes, reads)
            } else if has_global {
                (writes.into_iter().filter(|tok| Self::is_global_resource_footprint(tok)).collect(), reads.into_iter().filter(|tok| Self::is_global_resource_footprint(tok)).collect())
            } else { continue };
            if !eff_writes.is_empty() || !eff_reads.is_empty() { out.push(ActiveFootprint { tid, status: st, same_scope, writes: eff_writes, reads: eff_reads }); }
        }
        out
    }

    fn footprints_conflict_token(writes: &[String], reads: &[String], other_writes: &[String], other_reads: &[String], global_only: bool) -> Option<String> {
        let ok = |tok: &str| !global_only || Self::is_global_resource_footprint(tok);
        writes.iter().filter(|w| ok(w)).find(|w| other_writes.iter().chain(other_reads.iter()).filter(|o| ok(o)).any(|o| Self::footprints_overlap(w, o)))
            .or_else(|| reads.iter().filter(|r| ok(r)).find(|r| other_writes.iter().filter(|ow| ok(ow)).any(|ow| Self::footprints_overlap(r, ow)))).cloned()
    }

    fn is_same_footprint_fifo_waiter(&self, tid: i64, writes: &[String], reads: &[String], active_fps: &[ActiveFootprint], global_only: bool) -> bool {
        let Some(row) = self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else { return false };
        let initial = self.unresolved_deps(&self.task_deps(&row));
        if initial.is_empty() { return false; }
        let (mut seen, mut stack, mut found_active_root) = (HashSet::from([tid]), initial, false);
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur) { continue; }
            if seen.len() > 16 { return false; }
            let Some(r) = self.db.get("select status, coalesce(assignee,'agent') as assignee, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(cur)) else { return false };
            let st = s(&r["status"]);
            if st == "done" { continue; }
            if s(&r["assignee"]) == "owner" || !matches!(st.as_str(), "open" | "working" | "queued" | "waiting_on") { return false; }
            let overlaps = if let Some(fp) = active_fps.iter().find(|f| f.tid == cur) {
                Self::footprints_conflict_token(writes, reads, &fp.writes, &fp.reads, global_only || !fp.same_scope).is_some()
            } else {
                self.task_footprint_for(cur).is_some_and(|(w, rd)| Self::footprints_conflict_token(writes, reads, &w, &rd, global_only).is_some())
            };
            if !overlaps { return false; }
            if matches!(st.as_str(), "open" | "working" | "queued") { found_active_root = true; }
            else {
                let sub = self.unresolved_deps(&self.task_deps(&r));
                if sub.is_empty() { return false; }
                stack.extend(sub);
            }
        }
        found_active_root
    }

    pub(in crate::hive) fn resolve_footprint_auto_deps(&self, new_tid_hint: i64, exclude_ids: &[i64], existing_deps: &[i64], writes: &[String], reads: &[String], active_fps: &[ActiveFootprint]) -> FootprintMatchPlan {
        let mut plan = FootprintMatchPlan::default();
        if writes.is_empty() && reads.is_empty() { return plan; }
        for fp in active_fps {
            if fp.tid <= 0 || exclude_ids.contains(&fp.tid) || existing_deps.contains(&fp.tid) || (new_tid_hint > 0 && fp.tid == new_tid_hint) { continue; }
            let global_only = !fp.same_scope;
            let Some(hit) = Self::footprints_conflict_token(writes, reads, &fp.writes, &fp.reads, global_only) else { continue };
            let global_overlap = global_only || Self::is_global_resource_footprint(&hit)
                || writes.iter().any(|w| Self::is_global_resource_footprint(w) && fp.writes.iter().chain(fp.reads.iter()).any(|o| Self::footprints_overlap(w, o)))
                || reads.iter().any(|r| Self::is_global_resource_footprint(r) && fp.writes.iter().any(|ow| Self::footprints_overlap(r, ow)));
            let should_wait_on = global_overlap || matches!(fp.status.as_str(), "working" | "open" | "queued")
                || (fp.status == "waiting_on" && self.is_same_footprint_fifo_waiter(fp.tid, writes, reads, active_fps, global_only));
            if should_wait_on {
                if new_tid_hint > 0 && self.has_dep_cycle(new_tid_hint, &[fp.tid]) { continue; }
                if !plan.auto_deps.contains(&fp.tid) { plan.auto_deps.push(fp.tid); }
                if !plan.overlap_paths.contains(&hit) { plan.overlap_paths.push(hit); }
            } else if fp.status == "waiting_on" && !plan.defer_after_new.contains(&fp.tid) {
                plan.defer_after_new.push(fp.tid);
            }
        }
        plan
    }

    pub(in crate::hive) fn serialize_deferred_waiting_after(&self, new_tid: i64, deferred_tids: &[i64]) {
        if new_tid <= 0 || deferred_tids.is_empty() { return; }
        for &dtid in deferred_tids {
            if dtid <= 0 || dtid == new_tid { continue; }
            let Some(row) = self.db.get("select status, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(dtid)) else { continue };
            if s(&row["status"]) != "waiting_on" { continue; }
            let mut cur_deps = self.task_deps(&row);
            if cur_deps.contains(&new_tid) || self.has_dep_cycle(dtid, &[new_tid]) { continue; }
            cur_deps.push(new_tid);
            let _ = self.update_task_depends_on(dtid, &json!(cur_deps));
        }
    }

    pub(crate) fn task_footprint_for(&self, tid: i64) -> Option<(Vec<String>, Vec<String>)> {
        let data: Value = serde_json::from_str(&s(&self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{tid}")))?["data_json"])).ok()?;
        let list_of = |k: &str| data[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.is_empty()).collect::<Vec<_>>();
        let (w, r) = (list_of("writes"), list_of("reads"));
        (!w.is_empty() || !r.is_empty()).then_some((w, r))
    }

    pub(crate) fn collect_disjoint_dep_warnings(&self, title: &str, explicit_deps: &[i64], (writes, reads): (&[String], &[String]), batch_fps: &HashMap<i64, (Vec<String>, Vec<String>)>, active_fps: &[(i64, Vec<String>, Vec<String>)], warnings: &mut Vec<String>) {
        if explicit_deps.is_empty() || (writes.is_empty() && reads.is_empty()) { return; }
        for &dep_id in explicit_deps {
            let Some((tw, tr)) = batch_fps.get(&dep_id).cloned().or_else(|| active_fps.iter().find(|(id, _, _)| *id == dep_id).map(|(_, w, r)| (w.clone(), r.clone()))).or_else(|| self.task_footprint_for(dep_id)) else { continue };
            if !(writes.iter().any(|w| tw.iter().chain(tr.iter()).any(|o| Self::footprints_overlap(w, o))) || reads.iter().any(|r| tw.iter().any(|ow| Self::footprints_overlap(r, ow)))) {
                warnings.push(format!("Task “{}” has explicit dependency on #{dep_id}, but their declared footprints (`writes`/`reads`) do not overlap — consider running disjoint work in parallel instead of serializing.", short(title, 64)));
            }
        }
    }

    pub(crate) fn backlog_warning_for_session(&self, agent: i64, parent_proj: &str) -> Option<String> {
        let (canon, title, path) = super::super::project_lead::project_aliases(self, parent_proj);
        let cnt = if super::super::project_lead::is_named_project(&canon) {
            self.db.get("select count(*) as n from tasks where status in ('waiting_on','queued') and coalesce(assignee,'agent')!='owner' and (agent_id=?1 or lower(trim(coalesce(project,'')))=lower(?2) or (?3!='' and lower(trim(coalesce(project,'')))=lower(?3)) or (?4!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?4)))", args!(agent, canon.as_str(), title.as_str(), path.as_str()))
        } else {
            self.db.get("select count(*) as n from tasks where agent_id=? and status in ('waiting_on','queued') and coalesce(assignee,'agent')!='owner'", args!(agent))
        }.and_then(|r| r["n"].as_i64()).unwrap_or(0);
        (cnt >= 6).then(|| format!("Backlog alert: {cnt} non-owner tasks are currently `waiting_on`/`queued` in this project/session. Parallelize disjoint tasks instead of chaining unnecessary `depends_on`, and close or supersede already-shipped items via `end_tasks` or `add_tasks(replaces=...)`."))
    }

    pub(crate) fn is_same_named_project_checklist_authorized(&self, caller_agent: i64, caller_task: i64, target_project: &str) -> bool {
        let target_canon = super::super::project_lead::canonical_project_slug(self, target_project);
        if caller_agent <= 0 || !super::super::project_lead::is_named_project(&target_canon) { return false; }
        let caller_row = (caller_task > 0).then(|| self.db.get("select coalesce(project,'') as project, coalesce(mode,'worker') as mode, coalesce(needs_is_error,0) as needs_is_error from tasks where id=?", args!(caller_task))).flatten();
        let caller_proj = caller_row.as_ref().map(|r| s(&r["project"])).filter(|p| !p.trim().is_empty()).or_else(|| self.db.get("select coalesce(project,'') as project from tasks where agent_id=? and status!='dropped' and trim(coalesce(project,''))!='' order by id desc limit 1", args!(caller_agent)).map(|r| s(&r["project"]))).unwrap_or_default();
        let caller_canon = super::super::project_lead::canonical_project_slug(self, &caller_proj);
        if !super::super::project_lead::is_named_project(&caller_canon) || !caller_canon.eq_ignore_ascii_case(&target_canon) { return false; }
        let Some(ag) = self.db.get("select coalesce(kind,'') as kind, coalesce(role,'') as role from agents where id=?", args!(caller_agent)) else { return false };
        if (s(&ag["role"]) == "external" || s(&ag["kind"]) == "claude") && (caller_row.as_ref().is_some_and(|r| super::super::project_lead::is_healthy_external_project_task(r) || (s(&r["mode"]) == "checklist" && r["needs_is_error"].as_i64().unwrap_or(0) == 0)) || self.db.get("select 1 from tasks where agent_id=? and mode='external' and status!='dropped' and coalesce(needs_is_error,0)=0 limit 1", args!(caller_agent)).is_some()) { return true; }
        s(&ag["role"]) != "subagent" && !self.is_subagent_task(caller_agent, caller_task) && super::super::project_lead::resolve_project_lead(self, &caller_canon).is_some_and(|(lead_aid, _)| lead_aid == caller_agent)
    }

    pub(crate) fn replace_authorized_checklist_quote(&self, agent: i64, task: i64, replaces_id: i64) -> Option<String> {
        let row = self.db.get("select quote, coalesce(agent_id,0) as aid, coalesce(project,'') as project, coalesce(mode,'worker') as mode from tasks where id=?", args!(replaces_id))?;
        (row["aid"].as_i64().unwrap_or(0) == agent || (s(&row["mode"]) == "checklist" && self.is_same_named_project_checklist_authorized(agent, task, &s(&row["project"])))).then(|| s(&row["quote"])).filter(|q| !q.trim().is_empty())
    }

    pub(crate) fn supersede_replaced_checklist(&self, (agent, task, old_id, new_tid, ts): (i64, i64, i64, i64, i64), title: &str, active_fps: &mut Vec<(i64, Vec<String>, Vec<String>)>) {
        let Some(r) = self.db.get("select coalesce(agent_id,0) as aid, coalesce(project,'') as project, coalesce(mode,'worker') as mode, status, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(outcome_at,0) as outcome_at, coalesce(completed_at,0) as completed_at, coalesce(updated,0) as updated from tasks where id=?", args!(old_id)) else { return };
        if s(&r["mode"]) != "checklist" || s(&r["status"]) == "done" || (r["aid"].as_i64().unwrap_or(0) != agent && !self.is_same_named_project_checklist_authorized(agent, task, &s(&r["project"]))) { return; }
        let note = format!("Superseded by [{title}](hive://task/{new_tid})");
        let raw_out = s(&r["outcome"]);
        let has_revs = self.db.get("select 1 from task_outcome_revisions where task_id=? and length(trim(coalesce(outcome,'')))>0 limit 1", args!(old_id)).is_some();
        let has_deliverable = (!raw_out.trim().is_empty() && !raw_out.trim_start().starts_with("Superseded by "))
            || !s(&r["outcome_html"]).trim().is_empty()
            || !s(&r["outcome_diff"]).trim().is_empty()
            || has_revs;
        if has_deliverable {
            let orig_at = self.db.get("select max(at) as ma from task_outcome_revisions where task_id=? and length(trim(coalesce(outcome,'')))>0", args!(old_id))
                .and_then(|x| x["ma"].as_i64()).filter(|&v| v > 0)
                .unwrap_or_else(|| r["outcome_at"].as_i64().filter(|&v| v > 0).or_else(|| r["completed_at"].as_i64().filter(|&v| v > 0)).or_else(|| r["updated"].as_i64().filter(|&v| v > 0)).unwrap_or(ts));
            self.db.run("update tasks set status='done', progress=?, why='', need='', updated=coalesce(nullif(outcome_at,0), nullif(completed_at,0), ?), completed_at=coalesce(nullif(completed_at,0), ?), outcome_at=coalesce(nullif(outcome_at,0), ?) where id=? and mode='checklist' and status!='done'", args!(note, orig_at, orig_at, orig_at, old_id));
            self.db.run("update tasks set follows_up_id=case when coalesce(follows_up_id,0)=0 then ? else follows_up_id end, thread_root_id=case when coalesce(thread_root_id,0)=0 then coalesce(nullif((select thread_root_id from tasks where id=?),0), ?) else thread_root_id end where id=?", args!(old_id, old_id, old_id, new_tid));
            self.db.run("update tasks set thread_root_id=? where id=? and coalesce(thread_root_id,0)=0", args!(old_id, old_id));
        } else {
            self.db.run("update tasks set status='dropped', outcome=?, progress=?, updated=? where id=? and mode='checklist' and status!='done'", args!(note.clone(), note, ts, old_id));
        }
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{old_id}")));
        active_fps.retain(|(id, _, _)| *id != old_id);
        self.rewire_replaced_dependents(old_id, new_tid, ts);
    }

    pub(crate) fn run_subagent_verify_cmd(&self, agent: i64, task: i64, ctx: &Value, cwd: &std::path::Path, remote_external_folder: bool, ctx_folder: &str) -> Result<(), (&'static str, String)> {
        let verify_cmd = {
            let v = s(&ctx["verify_cmd"]).trim().to_string();
            if !v.is_empty() { v } else {
                self.db.get("select data_json from objects where kind='hive_config' and scope=? limit 1", args!(format!("task_footprint:{task}")))
                    .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).map(|d| s(&d["verify_cmd"]).trim().to_string()).unwrap_or_default()
            }
        };
        let remote_dev_missing_dir = !s(&ctx["edit_on_device"]).trim().is_empty() && !ctx_folder.trim().is_empty() && !std::path::Path::new(ctx_folder.trim()).is_dir() && self.repo.is_none();
        if verify_cmd.is_empty() || remote_external_folder || remote_dev_missing_dir { return Ok(()); }
        match hive_rules::run_check_cmd(&verify_cmd, cwd, 60) {
            Ok(()) => { self.log(agent, task, 0, "check", &format!("pass: verify_cmd `{}`", short(&verify_cmd, 80))); Ok(()) }
            Err(err) => {
                self.log(agent, task, 0, "check", &format!("fail: verify_cmd `{}`: {}", short(&verify_cmd, 80), short(&err, 240)));
                Err(("verify_cmd failed", format!("Subagent `verify_cmd` (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(&verify_cmd, 80))))
            }
        }
    }
}
