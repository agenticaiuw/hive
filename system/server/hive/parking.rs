//! First-class task Parking / Resuming and cross-project shared-resource (`gpu:<name>` / `device:<name>`) deferral.
use super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) const PARKED_PROGRESS: &str = "Parked for later";
pub(crate) fn is_parked_or_paused_progress(progress: &str) -> bool { matches!(progress.trim(), "Paused by owner." | PARKED_PROGRESS) }

impl Hive {
    pub(crate) fn validate_waiting_for_owner_not_parked(why: &str, need: &str, opts: &[Value], fields: &[Value]) -> Result<(), String> { hive_rules::verifiers::check_passive_waiting_placeholder(why, need, opts, fields).map_or(Ok(()), Err) }

    pub(crate) fn shared_resource_wait_progress(&self, auto_deps: &[i64], overlap_paths: &[String], task_project: &str) -> Option<String> {
        let tags: Vec<&str> = overlap_paths.iter().map(String::as_str).filter(|p| Self::is_global_resource_footprint(p)).collect();
        if auto_deps.is_empty() || tags.is_empty() { return None; }
        let (_, hproj, htitle) = auto_deps.iter().find_map(|&did| self.db.get("select title, coalesce(project,'') as project from tasks where id=?", args!(did)).map(|r| (did, s(&r["project"]), s(&r["title"]))))?;
        let pfx = if !hproj.trim().is_empty() && !hproj.trim().eq_ignore_ascii_case(task_project.trim()) { format!("[{}] ", short(hproj.trim(), 24)) } else { String::new() };
        let more = if auto_deps.len() > 1 { format!(" (+{} more)", auto_deps.len() - 1) } else { String::new() };
        Some(format!("Waiting on {pfx}{}{more} (shared resource: {})", short(htitle.trim(), 60), short(&tags.join(", "), 80)))
    }

    fn apply_parked_row(self: &Arc<Self>, agent: i64, tid: i64, item: &Value, ts: i64, upload_imgs: bool) -> Result<(), String> {
        let (raw_out, out_diff, why, need) = (s(&item["outcome"]), s(&item["outcome_diff"]), s(&item["why"]), s(&item["need"]));
        let out = if upload_imgs && !raw_out.trim().is_empty() { self.auto_upload_outcome_images(&raw_out, &self.task_folder(tid)) } else { raw_out };
        self.db.run("update tasks set status='idle', completed_at=0, needs_kind='', needs_is_error=0, resume_at=0, why=case when ?!='' then ? else why end, need=case when ?!='' then ? else need end, outcome=case when ?!='' then ? else outcome end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, updated=? where id=? and status not in ('done','dropped')", args!(why.trim(), why.trim(), need.trim(), need.trim(), out.trim(), out.trim(), out_diff.trim(), out_diff.trim(), PARKED_PROGRESS, ts, tid));
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, tid));
        ops::resolve_open_clarifications(self, tid, agent, "parked");
        self.close_agent_tabs(tid, "park_task"); self.log(agent, tid, 0, "hive", "Parked for later.");
        Ok(())
    }

    pub fn park_task(self: &Arc<Self>, task_id: i64) -> Result<Value, String> {
        let task = self.db.get("select status, coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode from tasks where id=?", args!(task_id)).ok_or("No such task.")?;
        let (st, aid, mode, ts) = (s(&task["status"]), task["agent_id"].as_i64().unwrap_or(0), s(&task["mode"]), now());
        if matches!(st.as_str(), "done" | "dropped") { return Err(format!("task is {st}, cannot park")); }
        let head_tid = (aid > 0).then(|| self.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(aid)).and_then(|r| r["tid"].as_i64())).flatten().unwrap_or(0);
        let pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(task_id)).and_then(|r| r["pid"].as_i64()).unwrap_or(0);
        let mut to_unblock = Vec::new();
        {
            let _lock = self.assignments.lock().unwrap();
            if mode != "checklist" || aid <= 0 || head_tid == task_id { if st != "idle" { let _ = self.halt_task_locked(task_id, false, &mut to_unblock, &mut Vec::new()); } }
            else { for cid in self.db.all("select t.id from tasks t left join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','queued','waiting_on','working','needs') and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or cast(coalesce(json_extract(r.context,'$.backing_task_id'),0) as integer)=?1)", args!(task_id)).into_iter().filter_map(|r| r["id"].as_i64()) { let _ = self.halt_task_locked(cid, false, &mut to_unblock, &mut Vec::new()); } }
            let _ = self.apply_parked_row(aid, task_id, &json!({}), ts, false); self.bump();
        }
        for uid in to_unblock { self.unblock_dependents(uid); }
        let unblocked = crate::hive::catchup_view::unblock_dependents_released(self, task_id, Some("parked"));
        if pid > 0 && pid != task_id { self.drain_ready_subagent_slots(pid); }
        Ok(json!({"ok": true, "id": task_id, "status": "idle", "progress": PARKED_PROGRESS, "unblocked": unblocked}))
    }

    pub(crate) fn park_checklist_task_from_tool(self: &Arc<Self>, agent: i64, tid: i64, item: &Value, ts: i64) -> Result<Value, String> {
        if self.db.get("select status from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["status"]) == "done") {
            return Err(Self::done_immutable_err(tid));
        }
        self.apply_parked_row(agent, tid, item, ts, true)?;
        let unblocked = crate::hive::catchup_view::unblock_dependents_released(self, tid, Some("parked"));
        let mut entry = json!({"id": tid, "status": "idle", "parked": true, "progress": PARKED_PROGRESS});
        if !unblocked.is_empty() { entry["unblocked"] = json!(unblocked); }
        Ok(entry)
    }

    pub(crate) fn finish_parked(self: &Arc<Self>, agent: i64, task: i64, e: &Value) -> bool {
        let ts = now();
        if self.apply_parked_row(agent, task, e, ts, false).is_err() { return false; }
        ops::expire_takeover_approvals(self, agent); self.advance_or_set_agent_status(agent, "idle");
        self.release_all(agent); self.demote_assigned_target_tasks(task, ts);
        let _ = crate::hive::catchup_view::unblock_dependents_released(self, task, Some("parked"));
        self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
        self.bump(); true
    }

    pub(crate) fn check_resume_deps_and_locks(&self, task_id: i64, aid: i64, task: &Value, ts: i64, (cur_p, cur_m, cur_e, switched): (&str, &str, &str, bool)) -> Option<Value> {
        let (proj, folder_norm) = (s(&task["project"]), crate::db::canonical_folder(&self.task_folder(task_id)));
        let (writes, reads) = self.task_footprint_for(task_id).unwrap_or_default();
        let req_id = task["request_id"].as_i64().unwrap_or(0);
        let req_ctx: Value = (req_id > 0)
            .then(|| self.db.get("select coalesce(context,'') as ctx from requests where id=?", args!(req_id)))
            .flatten()
            .and_then(|r| serde_json::from_str(&s(&r["ctx"])).ok())
            .unwrap_or(Value::Null);
        let mut exclude_ids = vec![task_id];
        for ttid in Self::parse_depends_on(&req_ctx["target_tasks"]) { if ttid > 0 && !exclude_ids.contains(&ttid) { exclude_ids.push(ttid); } }
        if let Some(bt) = req_ctx["backing_task_id"].as_i64().filter(|&id| id > 0 && !exclude_ids.contains(&id)) { exclude_ids.push(bt); }
        let mut dep_ids = self.task_deps(task);
        if exclude_ids.len() > 1 { dep_ids.retain(|d| *d == task_id || !exclude_ids.contains(d)); }
        let parent_tid = req_ctx["parent_task_id"].as_i64().unwrap_or(0).max(req_ctx["monitor_task"].as_i64().unwrap_or(0));
        if parent_tid > 0 {
            if !exclude_ids.contains(&parent_tid) { exclude_ids.push(parent_tid); }
            if let Some(paid) = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_tid)).and_then(|r| r["aid"].as_i64()).filter(|&a| a > 0) {
                for r in self.db.all("select id from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and status not in ('done','dropped')", args!(paid)) {
                    if let Some(cid) = r["id"].as_i64().filter(|&id| id > 0 && !exclude_ids.contains(&id)) { exclude_ids.push(cid); }
                }
            }
        }
        let existing_unmet = self.unresolved_deps(&dep_ids);
        let (mut auto_deps, mut overlap_paths) = (Vec::new(), Vec::new());
        if !writes.is_empty() || !reads.is_empty() {
            let mut active_fps = self.active_footprints_detailed(aid, &proj, &folder_norm);
            if s(&task["status"]) == "waiting_on" && self.is_subagent_task(aid, task_id) && existing_unmet.is_empty() {
                active_fps.retain(|fp| {
                    if fp.status != "waiting_on" { return true; }
                    self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(fp.tid))
                        .and_then(|r| r["aid"].as_i64())
                        .is_some_and(|fa| fa > 0 && self.is_agent_running(fa))
                });
            }
            let fp = self.resolve_footprint_auto_deps(task_id, &exclude_ids, &dep_ids, &writes, &reads, &active_fps);
            (auto_deps, overlap_paths) = (fp.auto_deps, fp.overlap_paths);
            for &ad in &auto_deps { if ad > 0 && ad != task_id && !dep_ids.contains(&ad) && !self.has_dep_cycle(task_id, &[ad]) { dep_ids.push(ad); } }
        }
        let unmet = self.unresolved_deps(&dep_ids);
        if unmet.is_empty() {
            if !writes.is_empty() || !reads.is_empty() { self.save_task_footprint_with_auto((task_id, aid, ts), (&proj, &folder_norm), (&writes, &reads), &[]); }
            return None;
        }
        let (dp, dj) = (dep_ids.first().copied().unwrap_or(0), if dep_ids.is_empty() { String::new() } else { json!(dep_ids).to_string() });
        let wait_prog = self.shared_resource_wait_progress(&auto_deps, &overlap_paths, &proj).or_else(|| self.dep_wait_label(&unmet, &proj)).unwrap_or_else(|| "Waiting on prerequisite task(s)".into());
        self.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=?, updated=? where id=? and status not in ('done','dropped')", args!(dp, dj, wait_prog.clone(), ts, task_id));
        if !writes.is_empty() || !reads.is_empty() || !auto_deps.is_empty() { self.save_task_footprint_with_auto((task_id, aid, ts), (&proj, &folder_norm), (&writes, &reads), &auto_deps); }
        ops::resolve_open_clarifications(self, task_id, aid, "resumed_waiting_on");
        self.log(aid, task_id, 0, "hive", &format!("Resumed — queued in waiting_on: {wait_prog}")); self.bump();
        Some(json!({"ok": true, "status": "waiting_on", "waiting_on": unmet, "progress": wait_prog, "provider": cur_p, "model": cur_m, "effort": cur_e, "switched": switched}))
    }

    pub(crate) fn wake_project_lead_for_resumed_checklist(self: &Arc<Self>, task_id: i64, project: &str) {
        let canon = super::project_lead::canonical_project_slug(self, project);
        if !super::project_lead::is_named_project(&canon) { return; }
        if let Some((lead_aid, _)) = super::project_lead::resolve_project_lead(self, &canon).filter(|&(a, t)| a > 0 && t > 0) {
            self.db.run("update tasks set agent_id=? where id=? and coalesce(agent_id,0)<=0", args!(lead_aid, task_id));
            let _ = self.message_task(task_id, 0, "Owner resumed this task — pick it up now.", "owner");
        }
    }
}
