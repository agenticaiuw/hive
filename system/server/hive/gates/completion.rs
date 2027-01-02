//! End-of-turn completion verification gates (diff/rules/acceptance verifiers, hygiene, checkpoints, citations).
use super::prompt_parsing::{gate_completion, is_bg_service_task};
use super::super::{verifier::AcceptanceVerifyReq, Hive};
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

impl Hive {
    pub(crate) fn check_completion_gates(&self, agent: i64, task: i64, end: &Value) -> Result<String, (&'static str, String)> {
        let (edited, ever_edited, edited_files, base_head, protected_baseline) = {
            let ev = self.current_evidence(agent);
            if let Some(hit) = gate_completion(end, &ev) { return Err(hit); }
            (ev.edited, ev.ever_edited, ev.edited_files, ev.base_head, ev.protected_baseline)
        };
        if agent > 0 {
            let open_sub = self.unfinished_session_checklist_tasks(agent, task, false);
            if !open_sub.is_empty() {
                let list = open_sub.iter().map(|r| format!("- #{} {}", r["id"], s(&r["title"]))).collect::<Vec<_>>().join("\n");
                return Err((
                    "unfinished session tasks",
                    format!("Unfinished tracked tasks remain in this session:\n{list}\nClose every completed task via `end_tasks(task=ID, done=true, outcome=...)`, finish remaining items, or pause explicitly via `end_turn(done=false, why=..., need=...)`."),
                ));
            }
        }
        let base_ref = base_head.as_deref().unwrap_or("HEAD");
        let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let req = self.db.get("select context, node from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let end_folder = s(&end["folder"]);
        let ctx_folder = if !end_folder.trim().is_empty() { end_folder } else { s(&ctx["folder"]) };
        let is_external = s(&task_row["mode"]) == "external";
        let req_node = s(&req["node"]).to_ascii_lowercase();
        let remote_os = (matches!(req_node.as_str(), "mac" | "macos" | "darwin") && !cfg!(target_os = "macos")) || (req_node == "windows" && !cfg!(target_os = "windows"));
        let remote_external_folder = is_external && ((!ctx_folder.trim().is_empty() && !Path::new(ctx_folder.trim()).is_dir()) || (ctx_folder.trim().is_empty() && remote_os));
        let cwd = if remote_external_folder || (!ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir()) { Path::new(ctx_folder.trim()).to_path_buf() } else { self.cwd(&task_row) };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = !remote_external_folder && cwd.is_dir() && Command::new("git").args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"]).output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let diff_files = if is_git { hive_rules::diff_files_from(&cwd_str, base_ref) } else { vec![] };
        if !is_external {
            let violated = diff_files.iter().find(|f| {
                if !hive_rules::is_protected_path(f) { return false; }
                match &protected_baseline {
                    Some(base) => base.get(*f) != Some(&Self::protected_file_hash(&cwd, f)),
                    None => true,
                }
            });
            if let Some(prot) = violated {
                return Err(("protected path modified", format!("Blocked: protected file `{prot}` was modified (`SPECS.md` and `AGENTS.md` are human-owned). Revert changes to `{prot}` and verify again.")));
            }
        }
        let scoped_rules = if !remote_external_folder {
            let (nodes, site, app, folder, proj) = (self.task_kinds(&task_row), s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&task_row["project"]));
            let prompt_low = format!("{} {} {}", s(&task_row["title"]), s(&task_row["quote"]), proj).to_lowercase();
            let rules_list = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
            for r in &rules_list {
                let cmd = s(&r["check_cmd"]);
                if cmd.trim().is_empty() { continue; }
                if !hive_rules::when_matches(r, "Stop", &cwd_str, &prompt_low) && !diff_files.iter().chain(edited_files.iter()).any(|f| hive_rules::when_matches(r, "Stop", f, &prompt_low)) { continue; }
                let rid = r["id"].as_i64().unwrap_or(0);
                match hive_rules::run_check_cmd(&cmd, &cwd, 30) {
                    Ok(()) => { self.log(agent, task, 0, "check", &format!("pass: R{rid} `{}`", short(cmd.trim(), 80))); ops::record_rule_acks(self, &[rid], true); ops::record_telemetry_event(self, task, agent, "check_cmd", "check", &[rid], &[], cmd.trim()); }
                    Err(err) => {
                        self.log(agent, task, 0, "check", &format!("fail: R{rid} `{}`: {}", short(cmd.trim(), 80), short(&err, 240)));
                        ops::record_rule_acks(self, &[rid], false);
                        ops::record_telemetry_event(self, task, agent, "check_cmd", "fail", &[rid], &[], cmd.trim());
                        return Err(("check_cmd failed", format!("Rule R{rid} check_cmd (`{}`) failed:\n{err}\nFix the failure, verify, and end again.", short(cmd.trim(), 80))));
                    }
                }
            }
            rules_list
        } else { vec![] };
        self.run_subagent_verify_cmd(agent, task, &ctx, &cwd, remote_external_folder, &ctx_folder)?;
        let (mut diff_stat, mut needs_review, mut need_diff_review) = (String::new(), false, false);
        let mut verify_scope_owned: Vec<String> = Vec::new();
        let is_subagent = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0;
        let bloat_scope: Vec<String> = edited_files.iter().map(|p| Path::new(p).strip_prefix(&cwd).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())).collect();
        let alignment_touched: Vec<String> = if !bloat_scope.is_empty() { bloat_scope.clone() } else if !is_subagent { diff_files.clone() } else { Vec::new() };
        if !remote_external_folder && (ever_edited || edited || is_external) && (!bloat_scope.is_empty() || (!is_subagent && is_git)) {
            let comp_viols = hive_rules::evaluate_diff_checks(&hive_rules::compile_rule_checks(&scoped_rules), &cwd, base_ref, &bloat_scope);
            if !comp_viols.is_empty() { return Err(("compiled rule verifier failed", format!("Compiled Hive rule checks failed:\n{}\nFix these issues, verify, and end again.", comp_viols.iter().take(6).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n")))); }
        }
        let run_diff_gates = !remote_external_folder && is_git && (ever_edited || edited || is_external);
        if run_diff_gates {
            let repo_viols = if !bloat_scope.is_empty() {
                hive_rules::verifiers::check_repo_rules_json_scoped(&cwd, base_ref, &bloat_scope)
            } else if is_subagent {
                Vec::new()
            } else {
                hive_rules::verifiers::check_repo_rules_json(&cwd, base_ref)
            };
            if !repo_viols.is_empty() {
                let msg = repo_viols.iter().take(6).map(|v| format!("- [{}] {}:{} — {}", v.rule_id, v.file, v.line, v.message)).collect::<Vec<_>>().join("\n");
                return Err(("rules.json verifier failed", format!("Repo `rules.json` checks failed:\n{msg}\nFix these issues, verify, and end again.")));
            }
            let bloat_err = if !is_external && !bloat_scope.is_empty() {
                hive_rules::bloat_report_scoped(&cwd_str, base_ref, &[], &bloat_scope)
            } else if !is_external && is_subagent {
                None
            } else {
                hive_rules::bloat_report_from(&cwd_str, base_ref, &[])
            };
            if let Some(report) = bloat_err { return Err(("anti-bloat guard", report)); }
            let (review, stat, review_files) = if !is_external && is_subagent && bloat_scope.is_empty() {
                (false, String::new(), Vec::new())
            } else if !is_external && !bloat_scope.is_empty() {
                hive_rules::diff_needs_review_scoped(&cwd_str, base_ref, &bloat_scope)
            } else {
                hive_rules::diff_needs_review_from(&cwd_str, base_ref)
            };
            diff_stat = stat; needs_review = review;
            let only_human_specs = is_external && review_files.iter().all(|f| hive_rules::is_protected_path(f));
            need_diff_review = needs_review && !only_human_specs && !self.current_evidence(agent).verifier_done;
            if !is_external && !bloat_scope.is_empty() { verify_scope_owned = bloat_scope; }
            self.maybe_log_hardcode_hint(agent, task, &task_row, &cwd, base_ref);
        }
        let acceptance_criteria = self.task_acceptance_criteria(task, 0);
        let need_acceptance = !acceptance_criteria.is_empty() && !self.current_evidence(agent).acceptance_verified;
        if need_acceptance {
            let vreq = AcceptanceVerifyReq {
                agent, task, target_tid: 0, cwd: &cwd, base_ref,
                title: &s(&task_row["title"]), quote: &s(&task_row["quote"]),
                criteria: &acceptance_criteria,
                outcome: &s(&end["outcome"]), outcome_diff: &s(&end["outcome_diff"]), outcome_html: &s(&end["outcome_html"]),
                scoped_files: &verify_scope_owned, is_git: !remote_external_folder && is_git,
                also_review_diff: need_diff_review,
            };
            match self.verify_acceptance_independently(&vreq) {
                Ok((true, _)) => {
                    self.with_evidence_mut(agent, |ev| {
                        ev.acceptance_verified = true;
                        if need_diff_review { ev.verifier_done = true; }
                    });
                    self.log(agent, task, 0, "check", if need_diff_review { "pass: acceptance+verifier" } else { "pass: acceptance verifier" });
                }
                Ok((false, issues)) => {
                    self.log(agent, task, 0, "check", &format!("fail: acceptance verifier: {}", short(&issues, 240)));
                    return Err(("acceptance verifier failed", format!("Independent acceptance verifier rejected completion:\n{issues}\nFix the failing criteria, verify with concrete proof, and end again.")));
                }
                Err(err) => {
                    if agent > 0 {
                        self.with_evidence_mut(agent, |ev| {
                            ev.acceptance_verified = true;
                            if need_diff_review { ev.verifier_done = true; }
                        });
                    }
                    self.log(agent, task, 0, "check", &format!("warn: acceptance verifier unavailable (provider/quota outage): {}", short(&err, 240)));
                }
            }
        } else if need_diff_review {
            match self.verify_diff_independently((agent, task), &cwd, base_ref, &s(&task_row["title"]), &s(&task_row["quote"]), &verify_scope_owned) {
                Ok((true, _)) => { self.with_evidence_mut(agent, |ev| ev.verifier_done = true); self.log(agent, task, 0, "check", "pass: verifier"); }
                Ok((false, issues)) => { self.log(agent, task, 0, "check", &format!("fail: verifier: {}", short(&issues, 240))); return Err(("independent verifier rejected", format!("Independent verifier rejected diff:\n{issues}\nFix these issues, verify, and end again."))); }
                Err(err) => {
                    if agent > 0 { self.with_evidence_mut(agent, |ev| ev.verifier_done = true); }
                    self.log(agent, task, 0, "check", &format!("warn: independent verifier unavailable (provider/quota outage): {}", short(&err, 240)));
                }
            }
        }
        let outcome_txt = s(&end["outcome"]);
        let mut all_assigned_done = false;
        if self.is_subagent_session(agent, &task_row, &ctx) {
            let assigned = self.assigned_target_tasks(task);
            let open_assigned: Vec<String> = assigned.iter().filter_map(|&ttid| {
                let r = self.db.get("select title, status, depends_on, depends_on_json, outcome, outcome_html, outcome_diff, controls_json from tasks where id=?", args!(ttid))?;
                let st = s(&r["status"]);
                (!matches!(st.as_str(), "done" | "dropped") && !self.promote_waiting_target_on_caller(ttid, task, &r)).then(|| format!("#{ttid} “{}” ({st})", short(&s(&r["title"]), 64)))
            }).collect();
            if !open_assigned.is_empty() {
                return Err((
                    "assigned target tasks open",
                    format!("Assigned target checklist task(s) are still open: {}. Save each verified deliverable directly via `end_tasks(task=<id>, done=true, outcome=...)` before calling `end_turn(done=true)`.", open_assigned.join(", ")),
                ));
            }
            all_assigned_done = !assigned.is_empty();
        }
        self.check_end_turn_copy_gates(task, &outcome_txt, &s(&end["reply"]))?;
        self.check_compiled_prose_rules(task, &outcome_txt).and_then(|()| self.check_compiled_prose_rules(task, &s(&end["reply"])))?;
        let ctrl_json = end.get("setting_controls").and_then(Value::as_array).filter(|a| !a.is_empty()).and_then(|a| serde_json::to_string(a).ok()).unwrap_or_else(|| s(&end["controls_json"]));
        if let Some(err) = hive_rules::verifiers::check_visible_outcome_surface(&outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), &ctrl_json) { return Err(("tangible deliverable required", err)); }
        if let Err(err) = self.check_outcome_file_refs(&outcome_txt) { return Err(("broken outcome file reference", err)); }
        if let Err(err) = self.check_recycled_outcome_images(task, &s(&task_row["title"]), &outcome_txt) { return Err(("recycled outcome image", err)); }
        let is_ck_wrapup = agent > 0 && s(&task_row["mode"]) != "checklist" && outcome_txt.split_whitespace().count() <= 12 && (all_assigned_done || self.db.get("select 1 from tasks where agent_id=? and id!=? and mode='checklist' and status='done' limit 1", args!(agent, task)).is_some());
        let hyg_err = if is_ck_wrapup { hive_rules::verifiers::check_outcome_hygiene(&outcome_txt) } else { hive_rules::verifiers::check_outcome_hygiene_for_task_db(&s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, self.has_registered_followup(agent, task, &outcome_txt) || self.has_answered_clarify(task)) };
        if let Some(err) = hyg_err { return Err(("outcome hygiene", err)); }
        if let Some(err) = hive_rules::verifiers::check_unmet_owner_prereq(&outcome_txt) {
            let has_open_owner = self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, task)).is_some();
            if !has_open_owner { return Err(("unmet owner prerequisite", err)); }
        }
        if let Err(err) = self.check_deferred_work_tracked(agent, task, &outcome_txt) { return Err(("untracked deferred work", err)); }
        if !is_ck_wrapup {
            if let Some(mut err) = hive_rules::verifiers::check_task_outcome_alignment_with_policy_and_paths(&s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), &alignment_touched, self.has_before_after_screenshot_rule(&task_row)) {
                if err.contains("visual proof") { err.push_str(" Capture a fresh screenshot specifically for this task — NEVER recycle a screenshot from another task, and only attach screenshots when the task genuinely requests visual/UI proof."); }
                return Err(("task outcome alignment", err));
            }
            if let Err(err) = self.check_tangible_deliverable_gate(agent, task, &s(&task_row["title"]), &s(&task_row["quote"]), &outcome_txt, &s(&end["outcome_html"]), &s(&end["outcome_diff"]), &ctrl_json) { return Err(("tangible deliverable required", err)); }
        }
        let is_sub = self.is_subagent_session(agent, &task_row, &ctx);
        if !remote_external_folder && is_git { if let Some(hit) = self.check_local_workspace_checkpoint(agent, task, &cwd, ever_edited || edited, is_sub, is_external) { return Err(hit); } }
        if !is_external { if let Some(hit) = self.check_remote_mac_commit_checkpoint(agent, task, &ctx) { return Err(hit); } }
        let (cited_rules, cited_mems) = Self::collect_cited_ids_with_influences(&outcome_txt, end);
        if !cited_rules.is_empty() || !cited_mems.is_empty() {
            ops::record_telemetry_event(self, task, agent, "end_turn", "ack", &cited_rules, &cited_mems, &short(&outcome_txt, 240));
        }
        let is_bg_service = is_bg_service_task(&task_row, &ctx);
        if !cited_rules.is_empty() {
            if !is_bg_service { ops::record_rule_acks(self, &cited_rules, true); }
            self.log(agent, task, 0, "cite", &format!("Acknowledged rules: {}", cited_rules.iter().map(|id| format!("[R{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if !cited_mems.is_empty() {
            if !is_bg_service { crate::memory::record_acks(&self.db, &cited_mems, true); }
            self.log(agent, task, 0, "cite", &format!("Acknowledged memory: {}", cited_mems.iter().map(|id| format!("[M{id}]")).collect::<Vec<_>>().join(", ")));
        }
        if (!diff_files.is_empty() || edited) && cited_rules.is_empty() && needs_review {
            let ctx_rows = self.db.all("select text from log where task_id=? and who='context' order by id desc limit 10", args!(task));
            let active_ids: std::collections::HashSet<i64> = if ctx_rows.is_empty() { Default::default() } else { self.db.all("select id from rules where active=1", &[]).into_iter().filter_map(|r| r["id"].as_i64()).collect() };
            let mut injected: Vec<i64> = ctx_rows.into_iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
                .flat_map(|v| v["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect::<Vec<_>>())
                .filter(|id| *id > 0 && active_ids.contains(id)).collect();
            injected.sort_unstable(); injected.dedup();
            if !injected.is_empty() {
                self.log(agent, task, 0, "cite", &format!("warn: sensitive diff cited no [R<id>] provenance for active injected rules ({})", injected.iter().map(|id| format!("R{id}")).collect::<Vec<_>>().join(", ")));
            }
        }
        Ok(diff_stat)
    }
}
