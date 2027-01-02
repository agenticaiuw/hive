//! `add_tasks` owner-prompt quote pre-validation and response assembly helpers.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const DEFAULT_MAX_TASKS_PER_QUOTE: usize = 3;

/// Optional env override (`HIVE_MAX_TASKS_PER_QUOTE`; `0` disables the duplicate-quote cap).
fn max_tasks_per_quote() -> usize {
    std::env::var("HIVE_MAX_TASKS_PER_QUOTE").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_MAX_TASKS_PER_QUOTE)
}

fn is_synthetic_approval_owner_log(trimmed: &str) -> bool {
    [
        "Approved & running ",
        "Approved approval ",
        "Denied approval ",
        "Ignored approval ",
        "Regarding approval ",
        "Auto-resolved approval ",
        "Completed directly (",
    ]
    .iter()
    .any(|p| trimmed.starts_with(p))
}

fn contains_token_phrase(haystack: &str, needle: &str) -> bool {
    if haystack.is_empty() || needle.is_empty() { return false; }
    if haystack == needle { return true; }
    format!(" {haystack} ").contains(&format!(" {needle} "))
}

impl Hive {
    fn recent_owner_prompt_logs(&self, agent: i64, task: i64) -> Vec<(i64, Vec<String>)> {
        if agent <= 0 { return Vec::new(); }
        self.db
            .all(
                "select at, text from log where (agent_id=?1 or (?2>0 and task_id=?2) or task_id in (select id from tasks where agent_id=?1)) and who='owner' and trim(coalesce(text,''))!='' order by id desc limit 40",
                args!(agent, task),
            )
            .into_iter()
            .filter_map(|r| {
                let raw = s(&r["text"]);
                let trimmed = raw.trim();
                if trimmed.is_empty() || is_synthetic_approval_owner_log(trimmed) { return None; }
                let mut forms = vec![Self::normalize_quote_key(trimmed)];
                if let Some(body) = super::super::gates::extract_owner_prompt_body(trimmed) {
                    let nb = Self::normalize_quote_key(&body);
                    if !nb.is_empty() && !forms.iter().any(|x| x == &nb) { forms.push(nb); }
                }
                forms.retain(|x| !x.is_empty());
                (!forms.is_empty()).then_some((r["at"].as_i64().unwrap_or(0), forms))
            })
            .collect()
    }

    fn latest_owner_prompt_at_for_quote(owner_logs: &[(i64, Vec<String>)], nq: &str) -> i64 {
        for (at, forms) in owner_logs {
            let matched = forms.iter().any(|p_norm| {
                contains_token_phrase(p_norm, nq)
                    || (p_norm.split_whitespace().count() >= 2 && contains_token_phrase(nq, p_norm))
            });
            if matched { return *at; }
        }
        0
    }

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
            if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&title) {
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
            // @synthesis: scope duplicate-quote explosion detection to active/current-turn tasks since the latest matching owner prompt so recurring short prompts in long-lived sessions are not blocked by historical closed tasks while same-turn 3+ task explosion remains rejected.
            let owner_logs = self.recent_owner_prompt_logs(agent, task);
            let turn_started_at = self.current_evidence(agent).turn_started_at;
            let prompt_at_by_quote: HashMap<&str, i64> = batch_quote_counts
                .keys()
                .map(|nq| (nq.as_str(), Self::latest_owner_prompt_at_for_quote(&owner_logs, nq)))
                .collect();
            let existing_quotes = self.db.all(
                "select id, coalesce(quote,'') as quote, lower(coalesce(status,'')) as status, coalesce(at,0) as at from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and lower(coalesce(status,'')) not in ('dropped','cancelled','idle')",
                args!(agent),
            );
            let mut existing_counts: HashMap<String, usize> = HashMap::new();
            for row in existing_quotes {
                let rid = row["id"].as_i64().unwrap_or(0);
                if rid > 0 && replaced_ids.contains(&rid) { continue; }
                let nq = Self::normalize_quote_key(&s(&row["quote"]));
                if nq.is_empty() || !batch_quote_counts.contains_key(&nq) { continue; }
                let st = s(&row["status"]);
                let row_at = row["at"].as_i64().unwrap_or(0);
                let prompt_at = prompt_at_by_quote.get(nq.as_str()).copied().unwrap_or(0);
                if prompt_at > 0 && row_at < prompt_at { continue; }
                if st == "done" && (turn_started_at <= 0 || row_at < turn_started_at) { continue; }
                *existing_counts.entry(nq).or_insert(0) += 1;
            }
            let max_per_quote = max_tasks_per_quote();
            for (nq, add_cnt) in &batch_quote_counts {
                let total_cnt = existing_counts.get(nq).copied().unwrap_or(0) + *add_cnt;
                if max_per_quote > 0 && total_cnt >= max_per_quote {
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

#[cfg(test)]
mod tests {
    use super::super::super::tests_extra::make_test_hive;
    use crate::{args, db::now};
    use hive_protocol::str_val as s;
    use serde_json::{json, Value};

    #[test]
    fn duplicate_quote_explosion_guard_ignores_prior_turn_closed_tasks_and_blocks_same_turn_explosion() {
        let (hive, ts) = (make_test_hive(), now());
        let day = 86_400_000i64;
        let rid = hive.db.run(
            "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Initial build setup','{}','direct','')",
            args!(ts - 5 * day),
        );
        let aid = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Lead','working',?,?)",
            args!(ts - 5 * day, ts),
        );
        let root_tid = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,at,updated) values(?,'demo','Lead','Initial build setup','[\"vm\"]','normal','working',?,'direct',1,?,?)",
            args!(rid, aid, ts - 5 * day, ts),
        );
        hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid));

        // Seed prior historical closed tasks (done, idle, cancelled) from earlier days with the same short quote.
        for (idx, (st, offset)) in [("done", 4 * day), ("done", 2 * day), ("idle", day), ("cancelled", 3600_000)].into_iter().enumerate() {
            let t_at = ts - offset;
            hive.db.run(
                "insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','how can i test this out?')",
                args!(t_at - 1_000, aid, root_tid, rid),
            );
            hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,at,updated,completed_at) values(?,'demo',?,'how can i test this out?','[\"vm\"]','normal',?,?,'checklist',1,?,?,?)",
                args!(rid, format!("Explain local test flow {idx}"), st, aid, t_at, t_at + 5_000, if st == "done" { t_at + 5_000 } else { 0 }),
            );
        }

        // 1. New turn repeating the exact same short quote succeeds (both with active turn_started_at and without).
        hive.log(aid, root_tid, rid, "owner", "how can i test this out?");
        hive.with_evidence_mut(aid, |ev| ev.turn_started_at = now());
        let ok_res: Value = serde_json::from_str(&s(&hive.tool_inner(
            "add_tasks",
            &json!({"title": "Share step-by-step test commands", "quote": "how can i test this out?", "estimated_mins": 2}),
            aid,
            root_tid,
        ).expect("repeating recurring short quote on a new turn must succeed"))).unwrap();
        let new_tid = ok_res["tasks"][0]["id"].as_i64().unwrap();
        assert!(new_tid > 0 && new_tid != root_tid);
        hive.db.run("update tasks set status='done', completed_at=? where id=?", args!(now(), new_tid));
        hive.with_evidence_mut(aid, |ev| ev.turn_started_at = 0);

        // Even with turn_started_at=0 (no live worker evidence), historical done tasks never block a fresh turn.
        hive.log(aid, root_tid, rid, "owner", "how can i test this out?");
        let ok_res2: Value = serde_json::from_str(&s(&hive.tool_inner(
            "add_tasks",
            &json!({"title": "Walk through updated smoke test", "quote": "how can i test this out?", "estimated_mins": 2}),
            aid,
            root_tid,
        ).expect("historical done tasks must not block repeat quote when turn_started_at is unset"))).unwrap();
        let new_tid2 = ok_res2["tasks"][0]["id"].as_i64().unwrap();
        assert!(new_tid2 > 0 && new_tid2 != new_tid);
        hive.db.run("update tasks set status='done', completed_at=? where id=?", args!(now(), new_tid2));

        // 2. Single-batch explosion of one owner prompt into 3 tasks cloning the same quote is still rejected.
        hive.log(aid, root_tid, rid, "owner", "Refactor billing webhook retries");
        let err_batch = hive.tool_inner("add_tasks", &json!({"tasks": [
            {"title": "Wave 1: inspect webhook", "quote": "Refactor billing webhook retries", "estimated_mins": 5},
            {"title": "Wave 2: rewrite retry loop", "quote": "Refactor billing webhook retries", "estimated_mins": 10},
            {"title": "Wave 3: verify webhook tests", "quote": "Refactor billing webhook retries", "estimated_mins": 5}
        ]}), aid, root_tid).unwrap_err();
        assert!(err_batch.contains("cloning the exact same quote") && err_batch.contains("spawn_subagent"), "got: {err_batch}");

        // 3. Sequential explosion across active tasks in the same prompt (even after an unrelated owner note) is rejected.
        let prompt_ts = now() - 60_000;
        hive.db.run(
            "insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','Fix billing webhook retries')",
            args!(prompt_ts, aid, root_tid, rid),
        );
        for i in 1..=2 {
            hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,at,updated) values(?,'demo',?,'Fix billing webhook retries','[\"vm\"]','normal','open',?,'checklist',1,?,?)",
                args!(rid, format!("Webhook step {i}"), aid, prompt_ts + 20_000 * i, prompt_ts + 20_000 * i),
            );
        }
        hive.log(aid, root_tid, rid, "owner", "also check the sidebar layout");
        let err_seq = hive.tool_inner(
            "add_tasks",
            &json!({"title": "Webhook step 3", "quote": "Fix billing webhook retries", "estimated_mins": 5}),
            aid,
            root_tid,
        ).unwrap_err();
        assert!(err_seq.contains("cloning the exact same quote") && err_seq.contains("spawn_subagent"), "got: {err_seq}");

        // 4. Sequential create-and-close explosion within the SAME live turn (turn_started_at > 0) is also rejected.
        let turn_ts = now() - 30_000;
        hive.db.run(
            "insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','Audit export pipeline latency')",
            args!(turn_ts - 500, aid, root_tid, rid),
        );
        hive.with_evidence_mut(aid, |ev| ev.turn_started_at = turn_ts);
        for i in 1..=2 {
            let t = turn_ts + 5_000 * i;
            hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,at,updated,completed_at) values(?,'demo',?,'Audit export pipeline latency','[\"vm\"]','normal','done',?,'checklist',1,?,?,?)",
                args!(rid, format!("Latency wave {i}"), aid, t, t + 1_000, t + 1_000),
            );
        }
        let err_same_turn_done = hive.tool_inner(
            "add_tasks",
            &json!({"title": "Latency wave 3", "quote": "Audit export pipeline latency", "estimated_mins": 5}),
            aid,
            root_tid,
        ).unwrap_err();
        assert!(err_same_turn_done.contains("cloning the exact same quote") && err_same_turn_done.contains("spawn_subagent"), "got: {err_same_turn_done}");
    }
}
