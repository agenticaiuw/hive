use super::dedup::is_same_substantive_done;
use super::finish::FinishMeta;
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(super) fn finish_done(self: &Arc<Self>, agent: i64, task: i64, e: &Value, info: &Value, meta: &FinishMeta) -> bool {
        let (out, mut out_diff, out_ctrl) = (s(&e["outcome"]), s(&e["outcome_diff"]), s(&info["controls_json"]));
        let ts = now();
        if !meta.reply_txt.trim().is_empty() {
            let dup_ck_reply = meta.delivered_in_checklist && meta.reply_txt.trim().chars().count() >= 80 && self.db.get(
                "select 1 from tasks where agent_id=?1 and id!=?2 and mode='checklist' and status='done' and trim(coalesce(outcome,''))=?3 limit 1",
                args!(agent, task, meta.reply_txt.trim()),
            ).is_some();
            if !dup_ck_reply {
                let prev = self.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(task)).map(|r| s(&r["text"])).unwrap_or_default();
                if prev.trim() != meta.reply_txt.trim() { self.log(agent, task, 0, "agent", meta.reply_txt.trim()); }
            }
        }
        let is_sub = self.is_subagent_task(agent, task);
        let raw_deps = self.task_deps(info);
        let unresolved = if e["manual"] != true && !is_sub { self.unresolved_deps(&raw_deps) } else { Vec::new() };
        if is_sub && !raw_deps.is_empty() {
            let done_deps: Vec<i64> = raw_deps.iter().copied().filter(|&d| self.db.get("select status from tasks where id=?", args!(d)).is_some_and(|r| s(&r["status"]) == "done")).collect();
            if done_deps.len() != raw_deps.len() {
                let (dep, dep_json) = (done_deps.first().copied().unwrap_or(0), if done_deps.is_empty() { String::new() } else { json!(done_deps).to_string() });
                self.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(dep, dep_json, task));
            }
        }
        let is_already_done = s(&info["status"]) == "done";
        let has_existing_outcome = !s(&info["outcome"]).trim().is_empty() || !s(&info["outcome_html"]).trim().is_empty() || !s(&info["outcome_diff"]).trim().is_empty() || !s(&info["controls_json"]).trim().is_empty();
        let already_completed = is_already_done || info["completed_at"].as_i64().unwrap_or(0) > 0;
        let has_any_sib_ck = (meta.is_session_anchor || (meta.is_root && meta.delivered_in_checklist))
            && self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and coalesce(mode,'worker')='checklist' and status!='dropped' limit 1", args!(agent, task)).is_some();
        let keep_open_anchor = (meta.is_session_anchor || (meta.is_root && meta.delivered_in_checklist)) && !already_completed && !is_sub;
        let has_active_subs = keep_open_anchor && (self.session_subagent_counts(task).0 > 0 || !self.non_done_child_subagents(task, agent, false).is_empty());
        let defer_anchor = keep_open_anchor && (has_active_subs
            || self.db.get("select 1 from tasks where agent_id=?1 and id!=?2 and coalesce(mode,'worker')='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle','waiting_on','needs') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') limit 1", args!(agent, task)).is_some()
            || (meta.is_session_anchor && has_any_sib_ck && (meta.mode == "checklist" || info["title_refined"].as_i64().unwrap_or(0) == 1 || !s(&info["outcome"]).trim().is_empty()) && (meta.closed_ck_this_turn || e["_from_mcp_end_turn"] == true)));
        if !unresolved.is_empty() || defer_anchor {
            if !unresolved.is_empty() {
                let keep_out = meta.is_session_anchor && !self.is_subagent_task(agent, task) && has_any_sib_ck && (meta.closed_ck_this_turn || e["_from_mcp_end_turn"] == true);
                let (so, sd) = if keep_out { ("", "") } else { (out.trim(), out_diff.trim()) };
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                self.db.run("update tasks set status='waiting_on', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? else outcome end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress='Deliverable saved — waiting on prerequisites', completed_at=0, updated=? where id=? and status not in ('done','dropped')", args!(so, so, sd, sd, ts, task));
                ops::resolve_open_clarifications(self, task, agent, "waiting_on");
                ops::expire_takeover_approvals(self, agent);
                self.advance_or_set_agent_status(agent, "idle");
                self.log(agent, task, 0, "progress", &format!("Deliverable saved — waiting on prerequisites ({wait_lbl})"));
            } else {
                if meta.mode != "checklist" { self.db.run("update tasks set status=?, needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, completed_at=0, updated=? where id=? and status not in ('done','dropped')", args!(if has_active_subs { "working" } else { "idle" }, ts, task)); }
                self.db.run("update agents set status='idle', updated=? where id=?", args!(ts, agent));
            }
            self.release_all(agent);
            self.close_agent_tabs(task, if !unresolved.is_empty() { "waiting_on" } else { "finish_keep_open" });
            self.monitors.lock().unwrap().remove(&task); self.nudges.lock().unwrap().remove(&agent);
            self.rechecked.lock().unwrap().remove(&agent); self.evidence.lock().unwrap().remove(&agent);
            self.bump(); let _ = self.drain_queued_messages(agent, task);
            return true;
        }
        let (mut preserve_existing, mut engaged_or_followup) = if (is_already_done && has_existing_outcome) || meta.delivered_in_checklist {
            (true, true)
        } else if e["manual"] != true {
            self.should_preserve_existing_outcome(agent, task, info, e, &out, "", &out_diff, "")
        } else {
            (false, false)
        };
        if !preserve_existing && e["manual"] != true && is_same_substantive_done(info, &out, "", &out_diff) {
            preserve_existing = true;
            engaged_or_followup = true;
        }
        let eff_out = if preserve_existing { s(&info["outcome"]) } else { out.clone() };
        let (existing_updated, existing_reviewed) = (info["updated"].as_i64().unwrap_or(0), info["reviewed_at"].as_i64().unwrap_or(0));
        let already_reviewed = existing_reviewed > 0 && existing_reviewed >= existing_updated;
        if preserve_existing {
            let (old_out, old_diff) = (s(&info["outcome"]), s(&info["outcome_diff"]));
            let summary_src = if !old_out.trim().is_empty() { old_out.trim() } else if !old_diff.trim().is_empty() { "Diff attached" } else if meta.delivered_in_checklist { "Completed in checklist task" } else { "Rich outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let new_updated = if meta.is_repeating || existing_updated <= 0 { ts } else { existing_updated };
            let new_reviewed = if meta.is_repeating && already_reviewed { ts } else if engaged_or_followup {
                if s(&info["status"]) == "done" && existing_reviewed > 0 && existing_reviewed >= new_updated { existing_reviewed } else { existing_reviewed.max(new_updated).max(ts) }
            } else { existing_reviewed };
            self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=case when status='done' then progress else ? end, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(prog, new_updated, new_reviewed, new_updated, task));
        } else {
            if out_diff.trim().is_empty() {
                let folder_pb = { let f = self.task_folder(task); (!f.trim().is_empty()).then(|| std::path::PathBuf::from(f)) };
                let repo_dir = folder_pb.as_deref().filter(|p| p.join(".git").exists()).or_else(|| self.repo.as_deref().filter(|p| p.join(".git").exists()));
                let mut steps = self.db.all("select id, at, who, text from log where task_id=? and who in ('tool-item','tool','command','files','edit') order by id desc limit 80", args!(task));
                steps.reverse();
                let mut gc = std::collections::HashMap::new();
                for sr in &mut steps { hive_protocol::compact_log_row(sr); crate::hive::catchup_view::enrich_step_edit_fields(repo_dir, sr, &mut gc); }
                let ev = (agent > 0).then(|| self.current_evidence(agent));
                let edited: Vec<String> = ev.as_ref().map(|v| v.edited_files.iter().cloned().collect()).unwrap_or_default();
                let base = ev.as_ref().and_then(|v| v.base_head.clone());
                out_diff = crate::db::outcome_diff::synthesize_task_outcome_diff(repo_dir, &out, &steps, &edited, base.as_deref());
            }
            let summary_src = if !out.trim().is_empty() { out.as_str() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Rich outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let chg = i64::from(s(&info["status"]) != "done" || s(&info["outcome"]).trim() != out.trim() || (!out_diff.is_empty() && s(&info["outcome_diff"]).trim() != out_diff.trim()));
            if e["manual"] == true {
                let rep_i = i64::from(meta.is_repeating);
                self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=?, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 and coalesce(reviewed_at,0)>0 and reviewed_at>=coalesce(updated,0) then ? else max(coalesce(reviewed_at,0), case when ?=1 then ? else coalesce(nullif(updated,0), at, ?) end) end, updated=case when ?=1 then ? else coalesce(nullif(updated,0), at, ?) end where id=? and (status!='done' or (trim(coalesce(outcome,''))='' and trim(coalesce(outcome_html,''))='' and trim(coalesce(outcome_diff,''))='' and trim(coalesce(controls_json,''))=''))", args!(out, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, rep_i, ts, rep_i, ts, ts, rep_i, ts, ts, task));
            } else {
                let (bump_upd, next_reviewed) = (i64::from(chg == 1 || meta.is_repeating), if chg == 1 { 0 } else if meta.is_repeating && already_reviewed { ts } else { existing_reviewed });
                self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=?, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=case when ?=1 then ? else updated end where id=? and (status!='done' or (trim(coalesce(outcome,''))='' and trim(coalesce(outcome_html,''))='' and trim(coalesce(outcome_diff,''))='' and trim(coalesce(controls_json,''))=''))", args!(out, out_diff, out_diff, out_ctrl, out_ctrl, prog, ts, next_reviewed, bump_upd, ts, task));
            }
        }
        self.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, task));
        ops::resolve_open_clarifications(self, task, agent, "task_done");
        self.advance_or_set_agent_status(agent, "done");
        self.release_all(agent);
        self.close_agent_tabs(task, "finish_done");
        if !meta.delivered_in_checklist {
            self.log(agent, task, 0, "done", &eff_out);
            ops::record_project_outcome(self, &meta.proj, task, &meta.title, &eff_out);
            self.log(0, task, 0, "worker", &format!("Task #{task} ({}) done: {}", short(&meta.title, 100), short(&eff_out, 240)));
        }
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{task}")));
        let unblocked = self.unblock_dependents(task); self.inherit_target_on_unblocked_subagents(task, &unblocked);
        for ttid in self.assigned_target_tasks(task) {
            let Some(tr) = self.db.get("select status, coalesce(completed_at,0) as completed_at, trim(coalesce(outcome,'')) as outcome, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(ttid)) else { continue };
            let tst = s(&tr["status"]);
            if tst == "done" { self.unblock_dependents(ttid); }
            else if tst != "dropped" && tr["completed_at"].as_i64().unwrap_or(0) > 0 && !s(&tr["outcome"]).is_empty() && self.unresolved_deps(&self.task_deps(&tr)).is_empty() {
                self.db.run("update tasks set status='done', needs_kind='', why=null, need=null where id=?", args!(ttid));
                self.unblock_dependents(ttid);
            }
        }
        let open_targets: Vec<String> = self.demote_assigned_target_tasks(task, ts).into_iter().map(|id| format!("#{id}")).collect();
        let parent_pid = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from requests r where r.id=?", args!(meta.req_id)).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0 && p != task).or_else(|| is_sub.then(|| self.owning_lead_task_for(task, agent)).flatten().filter(|&p| p > 0 && p != task));
        if let Some(pid) = parent_pid {
            let handoff_out = if meta.delivered_in_checklist && !out.trim().is_empty() { out.as_str() } else { eff_out.as_str() };
            self.drain_ready_subagent_slots(pid);
            self.notify_parent_subagent_finished(pid, task, &meta.title, handoff_out, &open_targets);
        }
        false
    }
}
