//! Checklist pause handling, `add_tasks` inline rule saving, dirty-commit guards, and end-turn copy gates.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(in crate::hive) fn unfinished_session_checklist_tasks(&self, agent: i64, exclude_task: i64, order_working_first: bool) -> Vec<Value> {
        let ord = if order_working_first { "case status when 'working' then 0 when 'open' then 1 when 'idle' then 2 else 3 end, id asc" } else { "id" };
        let sql = format!("select id, title, status from tasks where agent_id=? and id!=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued','idle') and coalesce(progress,'') not in ('Paused by owner.','Parked for later') and not (coalesce(completed_at,0)>0 and trim(coalesce(outcome,''))!='') order by {ord}");
        self.db.all(&sql, args!(agent, exclude_task)).into_iter().filter(|r| {
            let tid = r["id"].as_i64().unwrap_or(0);
            !(tid > 0 && self.has_active_or_pending_subagent_for_target(tid))
        }).collect()
    }

    pub(in crate::hive) fn collect_cited_ids_with_influences(outcome_txt: &str, end: &Value) -> (Vec<i64>, Vec<i64>) {
        let (mut rules, mut mems) = (hive_protocol::rules::extract_rule_citations(outcome_txt), hive_protocol::rules::extract_memory_citations(outcome_txt));
        for inf in end["influences"].as_array().into_iter().flatten() {
            let id = inf["id"].as_i64().unwrap_or(0);
            if id <= 0 { continue; }
            if s(&inf["kind"]).trim().eq_ignore_ascii_case("memory") { if !mems.contains(&id) { mems.push(id); } } else if !rules.contains(&id) { rules.push(id); }
        }
        (rules, mems)
    }

    pub(in crate::hive) fn check_end_turn_copy_gates(&self, task: i64, outcome_txt: &str, reply_txt: &str) -> Result<(), (&'static str, String)> {
        if let Err(err) = self.check_raw_utc_rule(outcome_txt) { return Err(("raw utc timestamp", err)); }
        if let Err(err) = self.check_raw_utc_rule(reply_txt) { return Err(("raw utc timestamp", err)); }
        if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(outcome_txt) { return Err(("raw internal id", err)); }
        if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(reply_txt) { return Err(("raw internal id", err)); }
        if ops::open_clarify_for(self, task).is_null() {
            if let Some(err) = hive_protocol::rules::verifiers::check_buried_decision_prose(outcome_txt) { return Err(("buried decision prose", err)); }
        }
        Ok(())
    }

    pub(crate) fn save_add_tasks_rules(&self, a: &Value, folder: &str, fallback_quote: &str, origin_task_id: i64) -> (Vec<String>, Vec<String>) {
        let (mut saved, mut errs) = (Vec::new(), Vec::new());
        if let Some(rules) = a["rules"].as_array() {
            for r in rules {
                let txt = { let v = s(&r["rule"]); if v.trim().is_empty() { s(&r["text"]) } else { v } };
                let sc = s(&r["scope"]);
                let qt = { let v = s(&r["quote"]); if v.trim().is_empty() { fallback_quote.to_string() } else { v } };
                if txt.trim().is_empty() || qt.trim().is_empty() { continue; }
                let ns = { let v = s(&r["namespace"]); if !v.trim().is_empty() { v } else { s(&r["when"]["namespace"]) } };
                let sk = { let v = s(&r["source_kind"]); if !v.trim().is_empty() { v } else { s(&r["when"]["source_kind"]) } };
                let su = { let v = s(&r["source_url"]); if !v.trim().is_empty() { v } else { s(&r["when"]["source_url"]) } };
                let meta = crate::db::rules_ops::RuleRationale {
                    rationale: &s(&r["rationale"]), failure_mode: &s(&r["failure_mode"]), tradeoff: &s(&r["tradeoff"]),
                    synthesis_note: &s(&r["synthesis_note"]), origin_task_id, namespace: &ns, source_kind: &sk, source_url: &su,
                    source_quote: &s(&r["source_quote"]), enforce_provenance: true, allow_downgrade: r["allow_downgrade"] == true,
                };
                match ops::add_rule_in_folder_with_rationale(self, &txt, &qt, &sc, folder, r["owner_confirmed_global"] == true, r["replaces"].as_i64().unwrap_or(0), meta) {
                    Ok((rid, _, note)) => {
                        ops::set_rule_meta(self, rid, &s(&r["check_cmd"]), &r["when"]);
                        saved.push(match note { Some(n) => format!("R{rid} ({n})"), None => format!("R{rid}") });
                    }
                    Err(e) => errs.push(e),
                }
            }
        }
        (saved, errs)
    }

    pub(crate) fn attach_commit_reminder(&self, agent: i64, tid: i64, entry: &mut Value) {
        if self.is_subagent_task(agent, tid) { return; }
        let f = self.task_folder(tid);
        let ws = if !f.trim().is_empty() && std::path::Path::new(f.trim()).is_dir() {
            Some(std::path::PathBuf::from(f.trim()))
        } else {
            self.db.get("select id, project, nodes from tasks where id=?", args!(tid)).map(|r| self.cwd(&r)).filter(|d| d.is_dir())
        };
        if let Some(dir) = ws {
            let dirty = hive_protocol::rules::verifiers::git_dirty_file_count(&dir);
            if let Some(rem) = hive_protocol::rules::verifiers::format_commit_reminder(dirty, 6) {
                entry["commit_reminder"] = json!(rem);
            }
        }
    }

    pub(crate) fn check_dirty_commit_guard(&self, agent: i64, task: i64, cwd: &std::path::Path, edited_in_turn: bool, is_subagent: bool, is_external: bool) -> Option<(&'static str, String)> {
        if is_subagent || is_external { return None; }
        let dirty = hive_protocol::rules::verifiers::git_dirty_file_count(cwd);
        let thresh = if edited_in_turn { 6 } else { 15 };
        let msg = hive_protocol::rules::verifiers::format_commit_reminder(dirty, thresh)?;
        let since = crate::db::now().saturating_sub(600_000);
        if self.db.get("select 1 from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who='hint' and text='dirty workspace commit' and at>=?3 limit 1", args!(agent, task, since)).is_some() {
            return None;
        }
        self.log(agent, task, 0, "hint", "dirty workspace commit");
        Some(("dirty workspace commit", msg))
    }

    pub(crate) fn pause_checklist_task(self: &Arc<Self>, agent: i64, tid: i64, row: &Value, item: &Value, ts: i64) -> Result<Value, String> {
        let mut deps = Self::parse_depends_on(&item["depends_on"]);
        for d in Self::parse_depends_on(&item["depends_on_json"]) { if d > 0 && !deps.contains(&d) { deps.push(d); } }
        let explicit_clear_deps = item.get("depends_on").is_some_and(|v| {
            v.as_array().is_some_and(Vec::is_empty) || v == &json!(0) || v.as_str().is_some_and(|x| matches!(x.trim(), "" | "[]"))
        });
        let asks_owner_input = !s(&item["need"]).trim().is_empty()
            || item["options"].as_array().is_some_and(|a| !a.is_empty())
            || item["fields"].as_array().is_some_and(|a| !a.is_empty());
        let eff_deps = if !deps.is_empty() {
            self.update_task_depends_on(tid, &json!(deps))?
        } else if explicit_clear_deps || asks_owner_input {
            self.update_task_depends_on(tid, &json!([]))?
        } else {
            self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| self.task_deps(&r)).unwrap_or_default()
        };
        let out_folder = self.task_folder(tid);
        let unresolved = self.unresolved_deps(&eff_deps);
        if !unresolved.is_empty() {
            let wait_human = self.dep_wait_label(&unresolved, &s(&row["project"])).unwrap_or_else(|| "Waiting on prerequisite task".into());
            let w = s(&item["why"]);
            let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("{wait_human} — {}", short(w.trim(), 180)) } else { wait_human };
            let (raw_out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            let was_done = s(&row["status"]) == "done" || row["completed_at"].as_i64().unwrap_or(0) > 0 || self.db.get("select coalesce(completed_at,0) as ca from tasks where id=?", args!(tid)).is_some_and(|r| r["ca"].as_i64().unwrap_or(0) > 0);
            let (next_out, clear_stale_rich, reset_rev) = if !raw_out.trim().is_empty() {
                (raw_out.trim().to_string(), 0i64, i64::from(was_done || s(&row["outcome"]).trim() != raw_out.trim()))
            } else if was_done { (String::new(), 1i64, 1i64) } else { (s(&row["outcome"]), 0i64, 0i64) };
            self.db.run(
                "update tasks set status='waiting_on', completed_at=0, needs_is_error=0, needs_kind='', why=null, need=null, outcome=?, outcome_html=case when ?!='' then ? when ?=1 then '' else outcome_html end, outcome_diff=case when ?!='' then ? when ?=1 then '' else outcome_diff end, reviewed_at=case when ?=1 then 0 else reviewed_at end, progress=?, updated=? where id=?",
                args!(next_out, out_html.trim(), out_html.trim(), clear_stale_rich, out_diff.trim(), out_diff.trim(), clear_stale_rich, reset_rev, prog, ts, tid),
            );
            ops::resolve_open_clarifications(self, tid, agent, "waiting_on");
            return Ok(json!({"id": tid, "status": "waiting_on"}));
        }
        if let Some(apr) = self.turn_decided_approval(agent, tid) { return Err(Self::approval_decision_directive(&apr)); }
        if ops::has_pending_approval(self, agent, tid) {
            let (out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
            let out = self.prepare_pause_outcome(tid, &out, "", "", !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
            let repause = s(&row["status"]) == "needs" && self.is_semantic_repause(tid, row, "", "", &out, &out_html, &out_diff, &[], &[]);
            let changed = i64::from(!repause && (s(&row["status"]) != "needs" || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim())));
            self.db.run("update tasks set status='needs', completed_at=0, needs_kind='owner', why='', need='', outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress='Waiting for approval in floating window', reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), changed, changed, ts, tid));
            ops::resolve_open_clarifications(self, tid, agent, "pending_approval");
            return Ok(json!({"id": tid, "status": "needs", "waiting_on_approval": true}));
        }
        let (why, need) = (s(&item["why"]), s(&item["need"]));
        if why.trim().is_empty() || need.trim().is_empty() { return Err(format!("Give both `why` and `need` when pausing task #{tid}.")); }
        self.check_browser_autonomy_before_punt(agent, tid, &format!("{why} {need}"))?;
        let fields = ops::normalize_clarify_fields(&item["fields"])?;
        Self::validate_field_option_details(&fields)?;
        let st_enum = s(&item["status"]);
        let opts = if !fields.is_empty() && item["options"].as_array().is_none_or(Vec::is_empty) {
            vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
        } else if st_enum == "blocked" && item["options"].as_array().is_none_or(Vec::is_empty) {
            Vec::new()
        } else { Self::normalize_pause_options(&item["options"])? };
        let (out, out_html, out_diff) = (self.auto_upload_outcome_images(&s(&item["outcome"]), &out_folder), s(&item["outcome_html"]), s(&item["outcome_diff"]));
        if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
        let out = self.prepare_pause_outcome(tid, &out, &why, &need, !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
        let is_sub = self.is_subagent_task(agent, tid);
        let pause_kind = if is_sub { "parent" } else if st_enum == "waiting_for_owner" { "owner" } else if st_enum == "blocked" && opts.is_empty() && fields.is_empty() { ops::infer_needs_kind("blocked", false, &why, &need, false) } else { "owner" };
        if !is_sub && pause_kind == "owner" { Self::validate_waiting_for_owner_not_parked(&why, &need, &opts, &fields)?; }
        let prog = format!("[blocked] {}", short(need.trim(), 240));
        let repause = self.is_semantic_repause(tid, row, why.trim(), need.trim(), &out, &out_html, &out_diff, &opts, &fields);
        let changed = i64::from(!repause && (s(&row["status"]) != "needs" || s(&row["why"]).trim() != why.trim() || s(&row["need"]).trim() != need.trim() || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim())));
        self.db.run("update tasks set status='needs', completed_at=0, needs_kind=?, why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(pause_kind, why.trim(), need.trim(), out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), prog, changed, changed, ts, tid));
        if is_sub {
            ops::resolve_open_clarifications(self, tid, agent, "routed_to_parent");
            self.notify_parent_subagent_paused(tid, "parent", why.trim(), need.trim());
        } else if pause_kind == "owner" {
            ops::save_clarification_with_fields(self, tid, why.trim(), need.trim(), &json!(opts), &json!(fields));
        } else {
            ops::resolve_open_clarifications(self, tid, agent, "non_owner_pause");
        }
        Ok(json!({"id": tid, "status": "needs", "needs_kind": pause_kind}))
    }
}
