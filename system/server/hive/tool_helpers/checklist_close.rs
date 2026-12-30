//! Verified checklist task closure (`end_tasks(done=true)`).
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(crate) fn close_checklist_task_done(self: &Arc<Self>, agent: i64, tid: i64, row: &Value, item: &Value, ts: i64, caller_task_id: i64) -> Result<Value, String> {
        let already_done = s(&row["status"]) == "done";
        let (old_out, old_html, old_diff, old_ctrl) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]), s(&row["controls_json"]));
        let (existing_updated, existing_reviewed) = (row["updated"].as_i64().unwrap_or(0), row["reviewed_at"].as_i64().unwrap_or(0));
        let has_existing = !old_out.trim().is_empty() || !old_html.trim().is_empty() || !old_diff.trim().is_empty() || !old_ctrl.trim().is_empty();
        let (keep_req, raw_out, req_html, out_html, out_diff) = (item["keep_outcome"] == true, s(&item["outcome"]), s(&item["outcome_html"]), String::new(), s(&item["outcome_diff"]));
        let controls_json = item.get("setting_controls").and_then(Value::as_array).filter(|a| !a.is_empty()).and_then(|a| serde_json::to_string(a).ok()).unwrap_or_default();
        let would_overwrite_done = !keep_req && (
            (!raw_out.trim().is_empty() && raw_out.trim() != old_out.trim())
            || (!req_html.trim().is_empty() && req_html.trim() != old_html.trim())
            || (!out_diff.trim().is_empty() && out_diff.trim() != old_diff.trim())
            || (!controls_json.is_empty() && controls_json != old_ctrl.trim())
        );
        if already_done && has_existing && would_overwrite_done {
            return Err(Self::done_immutable_err(tid));
        }
        let caller_empty = raw_out.trim().is_empty() && out_html.trim().is_empty() && out_diff.trim().is_empty() && controls_json.is_empty();
        if caller_empty && !has_existing {
            return Err(format!("Give a concrete verified `outcome`, `outcome_html`, `outcome_diff`, or `setting_controls` when closing task #{tid}."));
        }
        let out = if keep_req || raw_out.trim().is_empty() { String::new() } else { self.auto_upload_outcome_images(&raw_out, &self.task_folder(tid)) };
        if item["manual"] != true && !already_done {
            let unresolved: Vec<i64> = self.unresolved_deps(&self.task_deps(row)).into_iter().filter(|&d| d != caller_task_id).collect();
            if !unresolved.is_empty() {
                let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                self.db.run("update tasks set status='waiting_on', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, controls_json=case when ?!='' then ? else controls_json end, progress='Deliverable saved — waiting on prerequisites', completed_at=0, updated=? where id=? and status not in ('done','dropped')", args!(out.trim(), out.trim(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), controls_json.as_str(), controls_json.as_str(), ts, tid));
                ops::resolve_open_clarifications(self, tid, agent, "waiting_on");
                self.close_agent_tabs(tid, "end_tasks_waiting_on");
                return Ok(json!({"id": tid, "status": "waiting_on", "waiting_on": unresolved, "note": format!("Deliverable saved on task #{tid}, but prerequisite(s) {wait_lbl} are not done yet — kept in `waiting_on` instead of marking done prematurely.")}));
            }
        }
        let caller_aid = if caller_task_id > 0 {
            self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(caller_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0)
        } else { 0 };
        let parsed_follow_up: Option<(String, String, Value, Value)> = if item["follow_up"].is_object() {
            let fu = &item["follow_up"];
            let fq = s(&fu["question"]).trim().to_string();
            if fq.is_empty() { return Err("`follow_up.question` must be non-empty.".into()); }
            if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&fq) {
                return Err(format!("Task #{tid} follow_up.question rejected: {err}"));
            }
            let fwhy = s(&fu["why"]).trim().to_string();
            let ffields = ops::normalize_clarify_fields(&fu["fields"])?;
            Self::validate_field_option_details(&ffields)?;
            let fopts = if !ffields.is_empty() && fu["options"].as_array().is_none_or(Vec::is_empty) {
                vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
            } else {
                Self::normalize_ask_options(&fu["options"])?
            };
            for o in &fopts {
                if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&s(&o["label"])) {
                    return Err(format!("Task #{tid} follow_up option rejected: {err}"));
                }
            }
            Some((fq, fwhy, json!(fopts), json!(ffields)))
        } else { None };
        let (preserve_existing, engaged_or_followup) = if already_done && has_existing {
            (true, true)
        } else {
            self.should_preserve_existing_outcome(agent, tid, row, item, &out, &out_html, &out_diff, &controls_json)
        };
        if preserve_existing {
            if let Some(err) = hive_rules::verifiers::check_visible_outcome_surface(&old_out, &old_html, &old_diff, &old_ctrl) {
                return Err(format!("Task #{tid} existing outcome cannot be preserved: {err}"));
            }
        } else {
            if let Some(err) = hive_rules::verifiers::check_visible_outcome_surface(&out, &out_html, &out_diff, &controls_json) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if parsed_follow_up.is_none() {
                if let Some(err) = hive_rules::verifiers::check_buried_decision_prose(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            }
            if let Some(err) = hive_rules::verifiers::check_outcome_hygiene_for_task_db(&s(&row["title"]), &s(&row["quote"]), &out, parsed_follow_up.is_some() || self.has_registered_followup(agent, tid, &out)) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_rules::verifiers::check_unmet_owner_prereq(&out) {
                if self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, tid)).is_none() {
                    return Err(format!("Task #{tid} outcome rejected: {err}"));
                }
            }
            if let Err(err) = self.check_outcome_file_refs(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = self.check_deferred_work_tracked(agent, tid, &out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Some(err) = hive_rules::verifiers::check_task_outcome_alignment_with_policy(&s(&row["title"]), &s(&row["quote"]), &out, &out_html, if !out_diff.trim().is_empty() { &out_diff } else { &controls_json }, self.has_before_after_screenshot_rule(row)) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = self.check_tangible_deliverable_gate(agent, tid, &s(&row["title"]), &s(&row["quote"]), &out, &out_html, &out_diff, &controls_json) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = Self::check_population_coverage_gate(&s(&row["title"]), &s(&row["quote"]), &out, &out_html, &out_diff) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
            if let Err(err) = Self::check_audit_recommendation_waiting_gate(&s(&row["title"]), &s(&row["quote"]), &out, parsed_follow_up.is_some()) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
        }
        self.precheck_bug_class_for_task_done(agent, caller_aid, tid, row, item, &out, preserve_existing)?;
        if !preserve_existing {
            let mut img_urls = Vec::new();
            let mut scan = out.as_str();
            while let Some(i) = scan.find("](/api/files/") {
                let after = &scan[i + 2..];
                let Some(end) = after.find(')') else { break; };
                let url = &after[..end];
                if [".png", ".jpg", ".jpeg", ".webp"].iter().any(|ext| url.to_ascii_lowercase().ends_with(ext)) { img_urls.push(url.to_string()); }
                scan = &after[end + 1..];
            }
            if !img_urls.is_empty() {
                let siblings = self.db.all("select id, title, outcome from tasks where agent_id=? and id!=? and mode='checklist' and status='done' and outcome like '%/api/files/%'", args!(agent, tid));
                for url in &img_urls {
                    if let Some(dup) = siblings.iter().find(|r| s(&r["outcome"]).contains(url.as_str())) {
                        return Err(format!("Duplicate visual proof `{url}` is already attached to task `{}`. Render and attach a dedicated screenshot focused specifically on task #{tid}'s own change.", s(&dup["title"])));
                    }
                }
            }
            let out_norm: String = out.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
            if out_norm.chars().count() >= 100 {
                let out_toks = Self::outcome_content_tokens(&out);
                let out_len = out_norm.chars().count();
                for sib in self.db.all("select id, title, outcome from tasks where agent_id=? and id!=? and mode='checklist' and status='done' and length(trim(coalesce(outcome,'')))>=100", args!(agent, tid)) {
                    let sib_out = s(&sib["outcome"]);
                    let sib_norm: String = sib_out.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                    let sib_len = sib_norm.chars().count();
                    let near_same_len = out_len.min(sib_len) * 100 >= out_len.max(sib_len) * 80;
                    let dup_text = sib_norm == out_norm || (near_same_len && !out_toks.is_empty() && {
                        let sib_toks = Self::outcome_content_tokens(&sib_out);
                        let denom = out_toks.len().max(sib_toks.len());
                        denom > 0 && out_toks.intersection(&sib_toks).count() * 100 >= denom * 85
                    });
                    if dup_text {
                        return Err(format!("Duplicate outcome rejected: task `{}` already holds this same answer. Put each verified answer in ONE task only — never repeat the same answer in two different places.", s(&sib["title"])));
                    }
                }
            }
        }
        if item["manual"] != true {
            let eff_aid = if caller_aid > 0 { caller_aid } else { agent };
            let eff_tid = if caller_task_id > 0 { caller_task_id } else { tid };
            let (v_out, v_html, v_diff) = if preserve_existing { (old_out.as_str(), old_html.as_str(), old_diff.as_str()) } else { (out.as_str(), out_html.as_str(), out_diff.as_str()) };
            self.verify_subagent_acceptance_on_end_tasks((eff_aid, eff_tid, tid), row, (v_out, v_html, v_diff))?;
        }
        if preserve_existing {
            let summary_src = if !old_out.trim().is_empty() { old_out.trim() } else if !old_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let new_updated = if existing_updated > 0 { existing_updated } else { ts };
            let new_reviewed = if engaged_or_followup {
                if s(&row["status"]) == "done" && existing_reviewed > 0 && existing_reviewed >= new_updated { existing_reviewed } else { existing_reviewed.max(new_updated).max(ts) }
            } else { existing_reviewed };
            if !(already_done && has_existing && row["completed_at"].as_i64().unwrap_or(0) > 0) {
                self.db.run("update tasks set status='done', needs_kind='', progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(prog, ts, new_reviewed, new_updated, tid));
            }
        } else {
            let summary_src = if !out.trim().is_empty() { out.trim() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
            let prog = format!("[done] {}", short(summary_src, 240));
            let changed = i64::from(s(&row["status"]) != "done" || old_out.trim() != out.trim() || old_html.trim() != out_html.trim() || old_diff.trim() != out_diff.trim());
            self.db.run("update tasks set status='done', needs_kind='', outcome=?, outcome_html=?, outcome_diff=?, controls_json=?, progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=? and (status!='done' or (trim(coalesce(outcome,''))='' and trim(coalesce(outcome_html,''))='' and trim(coalesce(outcome_diff,''))='' and trim(coalesce(controls_json,''))=''))", args!(out.trim(), out_html.trim(), out_diff.trim(), controls_json, prog, ts, changed, changed, ts, tid));
        }
        ops::resolve_open_clarifications(self, tid, agent, "task_done");
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
        self.close_agent_tabs(tid, "end_tasks");
        if let Some(infs) = item["influences"].as_array().filter(|x| !x.is_empty()) { crate::hive::catchup_view::record_influences(self, agent, tid, "end_tasks", infs); }
        let unblocked = self.unblock_dependents(tid);
        let mut entry = json!({"id": tid, "status": "done"});
        if preserve_existing { entry["kept_outcome"] = json!(true); }
        if !unblocked.is_empty() { entry["unblocked"] = json!(unblocked); }
        if let Some((fq, fwhy, fopts, ffields)) = parsed_follow_up {
            ops::save_followup_clarification(self, tid, &fwhy, &fq, &fopts, &ffields);
            let mut fu_out = json!({"question": fq, "options": fopts, "non_blocking": true});
            if ffields.as_array().is_some_and(|a| !a.is_empty()) { fu_out["fields"] = ffields; }
            entry["follow_up"] = fu_out;
        }
        self.apply_bug_class_on_task_done(agent, caller_aid, tid, row, item, &out, &mut entry)?;
        self.attach_commit_reminder(agent, tid, &mut entry);
        Ok(entry)
    }
}
