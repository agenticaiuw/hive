//! `add_tasks` owner-prompt quote pre-validation and response assembly helpers.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

impl Hive {
    pub(super) fn prevalidate_add_tasks_quotes(
        &self,
        agent: i64,
        task: i64,
        parent_req_id: i64,
        adopt_root_available: bool,
        specs: &[Value],
    ) -> Result<(), String> {
        let mut owner_prompts = self.collect_session_owner_prompts(agent, task, parent_req_id);
        if agent > 0 {
            for r in self.db.all("select text from log where task_id in (select id from tasks where agent_id=?) and who='owner' order by id desc limit 40", args!(agent)) {
                let t = s(&r["text"]);
                if !t.trim().is_empty() && !owner_prompts.iter().any(|x| x == t.trim()) { owner_prompts.push(t.trim().into()); }
            }
        }
        let extra: Vec<String> = owner_prompts.iter().filter_map(|p| super::super::gates::extract_owner_prompt_body(p)).filter(|c| !owner_prompts.contains(c)).collect();
        owner_prompts.extend(extra);
        let mut batch_quote_counts: HashMap<String, usize> = HashMap::new();
        let mut replaced_ids: HashSet<i64> = HashSet::new();
        for spec in specs {
            let title = short(s(&spec["title"]).trim(), 160);
            if title.is_empty() { continue; }
            if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&title) {
                return Err(format!("`add_tasks.title` rejected: {err}"));
            }
            let quote = s(&spec["quote"]).trim().to_string();
            let assignee = Self::normalize_assignee(&spec["assignee"]);
            if assignee == "owner" {
                return Err("Cannot create `assignee=\"owner\"` tasks via `add_tasks`. Use `ask_owner` or `end_tasks(status=\"waiting_for_owner\", ...)` when owner input or approval is needed.".into());
            }
            if quote.is_empty() {
                return Err("Each task in `add_tasks` requires a non-empty verbatim `quote` from the owner's prompt. Record 1 task per distinct owner ask and use `spawn_subagent` for internal parallel workstreams.".into());
            }
            let replaces_id = spec["replaces"].as_i64().unwrap_or(0);
            if replaces_id > 0 { replaced_ids.insert(replaces_id); }
            let mut exclude_ids = if adopt_root_available { vec![task] } else { vec![] };
            if replaces_id > 0 { exclude_ids.push(replaces_id); }
            if self.find_recent_duplicate_task(agent, assignee, (&title, &quote), (&exclude_ids, &[]), 10_000).is_some() { continue; }
            if assignee != "owner" && !owner_prompts.is_empty() {
                let mut corpus = owner_prompts.clone();
                if replaces_id > 0 {
                    if let Some(old_q) = self.replace_authorized_checklist_quote(agent, task, replaces_id) { corpus.push(old_q); }
                }
                if !Self::is_quote_grounded_in_prompts(&quote, &corpus) {
                    return Err(format!(
                        "Task quote \"{}\" is not grounded in any owner prompt in this session. Tasks must map 1:1 to discrete asks in the owner's actual prompt with a verbatim owner `quote` — never invent subtasks for internal implementation or testing phases in `add_tasks` (use `spawn_subagent` for parallel workstreams instead).",
                        short(&quote, 90)
                    ));
                }
            }
            if assignee != "owner" {
                let nq = Self::normalize_quote_key(&quote);
                if !nq.is_empty() { *batch_quote_counts.entry(nq).or_insert(0) += 1; }
            }
        }
        if !batch_quote_counts.is_empty() {
            let existing_quotes = self.db.all("select id, coalesce(quote,'') as quote from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status!='dropped'", args!(agent));
            let mut existing_counts: HashMap<String, usize> = HashMap::new();
            for row in existing_quotes {
                let rid = row["id"].as_i64().unwrap_or(0);
                if rid > 0 && replaced_ids.contains(&rid) { continue; }
                let nq = Self::normalize_quote_key(&s(&row["quote"]));
                if !nq.is_empty() { *existing_counts.entry(nq).or_insert(0) += 1; }
            }
            for (nq, add_cnt) in &batch_quote_counts {
                let total_cnt = existing_counts.get(nq).copied().unwrap_or(0) + *add_cnt;
                if total_cnt >= 3 {
                    return Err(format!(
                        "Cannot explode one owner prompt into {total_cnt} checklist tasks cloning the exact same quote (\"{}\"). Record 1 task per distinct owner ask, and use `spawn_subagent` for parallel implementation workstreams instead of creating multiple checklist tasks from the same owner quote.",
                        short(nq, 80)
                    ));
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finalize_add_tasks_response(
        &self,
        agent: i64,
        task: i64,
        parent_proj: &str,
        folder: &str,
        created: Vec<Value>,
        saved_rules: Vec<String>,
        rule_errors: Vec<String>,
        auto_wired_notes: Vec<String>,
        warnings: Vec<String>,
        discover_texts: &[String],
        all_writes: &[String],
        task_pairs: &[(String, String)],
    ) -> Value {
        self.with_evidence_mut(agent, |ev| {
            ev.needs_add_task = None;
            ev.pending_follows_up = 0;
            if ev.last_failed.as_deref().is_some_and(Self::is_task_tracker_error) { ev.last_failed = None; }
        });
        let open_indep = self.db.get(
            "select count(*) as n from tasks where agent_id=? and (mode='checklist' or (id=? and coalesce(title_refined,0)=1)) and coalesce(assignee,'agent')!='owner' and status in ('open','working') and coalesce(depends_on,0)=0 and length(trim(coalesce(depends_on_json,'')))<=2",
            args!(agent, task),
        ).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        self.bump();
        let mut resp = json!({"ok": true, "tasks": created, "rules": saved_rules});
        if !rule_errors.is_empty() { resp["rule_errors"] = json!(rule_errors); }
        if !auto_wired_notes.is_empty() { resp["auto_wired"] = json!(auto_wired_notes); }
        if !warnings.is_empty() { resp["warnings"] = json!(warnings); }
        if let Some(bw) = self.backlog_warning_for_session(agent, parent_proj) { resp["backlog_warning"] = json!(bw); }
        let addon_hints = ops::suggest_matching_addons(self, discover_texts);
        if !addon_hints.is_empty() { resp["marketplace_hint"] = json!(addon_hints.join("\n")); }
        let bc = self.matching_bug_classes_for_project(parent_proj, folder, discover_texts, 5);
        if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
        let rats = self.collect_writes_rationale(agent, task, parent_proj, folder, all_writes);
        if !rats.is_empty() { resp["file_rationale"] = json!(rats); }
        self.attach_generalization_context(parent_proj, folder, task_pairs, &mut resp);
        if let Some(h) = crate::hive::timing_analytics::calibration_hint(self, parent_proj) { resp["calibration_hint"] = json!(h); }
        if open_indep >= 2 {
            let pools = self.session_subagent_pool_counts(task);
            let (active_subs, queued_subs, cap) = (pools.total_running(), pools.total_queued(), super::super::scheduler::MAX_CONCURRENT_WRITERS);
            let tip = if active_subs == 0 {
                format!("You now have {open_indep} independent ready tasks and 0 active subagents — delegate a balanced batch of 2–{cap} cohesive non-overlapping workstreams via `spawn_subagent(title, prompt, provider, model, effort)` instead of running everything solo (up to {cap} writers + {} readers run concurrently and extras auto-queue).", super::super::scheduler::MAX_CONCURRENT_READERS)
            } else if pools.running_writers < cap {
                format!("You have {open_indep} independent ready tasks (writers {}/{cap}, readers {}/{}) — delegate remaining disjoint workstreams into cohesive subagents (extras auto-queue cleanly).", pools.running_writers, pools.running_readers, super::super::scheduler::MAX_CONCURRENT_READERS)
            } else {
                format!("You have {open_indep} independent ready tasks (writers {}/{cap}, readers {}/{}, {queued_subs} queued) — avoid spawning excess writers; fold related fixes into active tracks or use `mode='readonly'` for parallel research.", pools.running_writers, pools.running_readers, super::super::scheduler::MAX_CONCURRENT_READERS)
            };
            resp["tip"] = json!(tip);
        }
        json!(resp.to_string())
    }
}
