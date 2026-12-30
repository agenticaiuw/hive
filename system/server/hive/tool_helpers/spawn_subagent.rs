//! Subagent spawning execution, protected-file baseline hashing, and before/after screenshot rule checks.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(in crate::hive) fn spawn_subagent_exec(self: &Arc<Self>, agent: i64, task: i64, a: &Value, target_tasks: &[i64]) -> Result<Value, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for spawn_subagent.".into()); }
        let acceptance = Self::parse_acceptance_criteria(&a["acceptance"])?;
        super::super::model_routing::validate_subagent_runtime(self, task, a)?;
        let grand_parent = self.db.get("select cast(coalesce(json_extract(pr.context,'$.parent_task_id'),0) as integer) as gp from tasks t join requests r on r.id=t.request_id left join tasks pt on pt.id=cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) left join requests pr on pr.id=pt.request_id where t.id=?", args!(task)).and_then(|r| r["gp"].as_i64()).unwrap_or(0);
        if grand_parent > 0 { return Err("Subagent nesting limit reached (max depth 2).".into()); }
        let (active_kids, queued_kids) = self.session_subagent_counts(task);
        if active_kids + queued_kids >= super::super::scheduler::MAX_SESSION_SUBAGENTS {
            return Err(format!("Subagent queue limit reached ({active_kids} active, {queued_kids} queued; max {} total per session). Group related work into existing subagents or wait for one to finish.", super::super::scheduler::MAX_SESSION_SUBAGENTS));
        }
        let (eff_targets, allow_shared_target) = self.resolve_spawn_subagent_targets(agent, task, target_tasks, &Self::parse_depends_on(&a["depends_on"]))?;
        let target_tasks = eff_targets.as_slice();
        if let Some(&ttid) = target_tasks.first() {
            let caller_req = self.db.get("select coalesce(request_id,0) as rid from tasks where id=?", args!(task)).and_then(|r| r["rid"].as_i64()).unwrap_or(0);
            let Some(tr) = self.db.get("select id, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid, coalesce(mode,'worker') as mode, status from tasks where id=?", args!(ttid)) else { return Err(format!("target_tasks contains unknown task #{ttid}.")); };
            let same_session = (agent > 0 && tr["aid"].as_i64().unwrap_or(0) == agent) || (caller_req > 0 && tr["rid"].as_i64().unwrap_or(0) == caller_req);
            if !same_session || !matches!(s(&tr["mode"]).as_str(), "checklist" | "direct" | "worker") || s(&tr["status"]) == "dropped" { return Err(format!("target_tasks #{ttid} must be an active checklist task belonging to this session.")); }
        }
        let folder_norm = crate::db::canonical_folder(&self.task_folder(task));
        let parent_proj = self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(task)).map(|r| s(&r["p"])).unwrap_or_default();
        let (mut writes, reads) = (Self::parse_footprints(&a["writes"], &folder_norm), Self::parse_footprints(&a["reads"], &folder_norm));
        let raw_mode = s(&a["mode"]).trim().to_ascii_lowercase();
        let sub_mode = match raw_mode.as_str() {
            "" => if writes.is_empty() && (a["readonly"] == true || a["read_only"] == true || super::super::model_routing::classify_routing_tier(a, true) == super::super::model_routing::RoutingTier::FastReadOnlyScan) { "readonly" } else { "write" },
            "write" => "write",
            "readonly" | "read_only" | "read-only" => {
                if !writes.is_empty() { return Err("spawn_subagent with mode='readonly' cannot declare non-empty `writes[]`. Use mode='write' or clear `writes[]`.".into()); }
                "readonly"
            }
            other => return Err(format!("Invalid spawn_subagent `mode` ({other}): expected 'write' or 'readonly'.")),
        };
        Self::merge_inferred_shared_compute_writes(&mut writes, &reads, &title, &prompt, sub_mode == "readonly");
        let mut dep_ids = Self::parse_depends_on(&a["depends_on"]);
        let mut exclude_fp = vec![task];
        exclude_fp.extend_from_slice(target_tasks);
        let active_fps = self.active_footprints_detailed(agent, &parent_proj, &folder_norm);
        let fp_plan = self.resolve_footprint_auto_deps(0, &exclude_fp, &dep_ids, &writes, &reads, &active_fps);
        let (auto_deps, overlap_paths, defer_after_new) = (fp_plan.auto_deps, fp_plan.overlap_paths, fp_plan.defer_after_new);
        for &ad in &auto_deps { if !dep_ids.contains(&ad) { dep_ids.push(ad); } }
        let bp_decision = self.backpressure_decision_for_project(false, &parent_proj);
        let (pools, is_ro) = (self.session_subagent_pool_counts(task), sub_mode == "readonly");
        let pool_cap = super::super::scheduler_lifecycle::SubagentPoolCounts::cap_for(is_ro);
        let slot_full = pools.running_for(is_ro) >= pool_cap;
        let queue_for_balance = slot_full && dep_ids.is_empty();
        let bp_defer = match &bp_decision { crate::vitals::BackpressureDecision::Defer { reason, retry_ms } if !slot_full && dep_ids.is_empty() => Some((reason.as_str(), *retry_ms)), _ => None };
        let dep_warning = (!Self::parse_depends_on(&a["depends_on"]).is_empty() && writes.is_empty() && reads.is_empty()).then_some("Warning: `depends_on` was passed without `writes` — only serialize subagents that modify overlapping files/resources; launch disjoint subagents in parallel.");
        let sub_rats = self.spawn_subagent_rationale(agent, task, target_tasks, prompt.trim());
        let mut sub_paths: Vec<String> = writes.iter().chain(reads.iter()).cloned().collect();
        if let Some(dir) = (!folder_norm.is_empty() && std::path::Path::new(&folder_norm).is_dir()).then(|| std::path::PathBuf::from(&folder_norm))
            .or_else(|| self.db.get("select id, project, nodes from tasks where id=?", args!(task)).map(|r| self.cwd(&r)))
        {
            for p in hive_rules::rationale::extract_repo_paths_from_text(&dir, prompt.trim()) {
                if !sub_paths.iter().any(|x| x == &p) { sub_paths.push(p); }
            }
        }
        let sub_bcs = self.strict_domain_bug_classes(&parent_proj, &folder_norm, &sub_paths, &[title.trim().to_string(), prompt.trim().to_string()], 2, 1200);
        let mut eff_prompt = prompt.trim().to_string();
        if !sub_bcs.is_empty() {
            let lines: Vec<String> = sub_bcs.iter().map(|b| {
                let g = s(&b["prevention_guard"]);
                let gs = if g.trim().is_empty() { String::new() } else { format!(" (guard: {})", short(g.trim(), 100)) };
                format!("- {}: {}{gs}", short(&s(&b["title"]), 72), short(&s(&b["invariant"]), 160))
            }).collect();
            eff_prompt.push_str(&format!("\n\n[Inherited bug-class invariants for these files/scope:\n{}\n]", lines.join("\n")));
        }
        if sub_mode == "write" && Self::is_bug_fix_task_text(title.trim(), prompt.trim(), "") && !prompt.to_ascii_lowercase().contains("bug_class") {
            eff_prompt.push_str("\n\n[Bug-class gate: closing bug-fix target tasks with code edits requires `bug_class` (`title`, `invariant`, `category`, `detection_pattern` or `population_audit_cmd`, `prevention_guard`) or concrete `not_a_bug_class_reason` on `end_tasks(done=true)`.]");
        }
        if !sub_rats.is_empty() {
            eff_prompt.push_str(&format!("\n\n[Pre-edit file rationale:\n{}\n]", sub_rats.join("\n")));
        }
        let verify_cmd = s(&a["verify_cmd"]).trim().to_string();
        let mut req = json!({"title": hive_protocol::short(title.trim(), 72), "prompt": eff_prompt, "parent_task": task, "estimated_mins": a["estimated_mins"], "concurrency_queued": queue_for_balance, "subagent_mode": sub_mode});
        if let Some((reason, retry_ms)) = bp_defer { req["backpressure_reason"] = json!(reason); req["backpressure_retry_ms"] = json!(retry_ms); }
        for k in ["provider", "model", "effort"] { req[k] = json!(s(&a[k]).trim()); }
        for k in ["execution_target", "verify_cmd"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
        if !writes.is_empty() { req["writes"] = json!(writes); }
        if !reads.is_empty() { req["reads"] = json!(reads); }
        if !acceptance.is_empty() { req["acceptance"] = json!(acceptance); }
        if a["auto_failover"].is_boolean() { req["auto_failover"] = a["auto_failover"].clone(); }
        if !a["edit_on_device"].is_null() { req["edit_on_device"] = a["edit_on_device"].clone(); }
        if !dep_ids.is_empty() { req["depends_on"] = json!(dep_ids); }
        if let Some(&ttid) = target_tasks.first() { req["target_tasks"] = json!(target_tasks); req["backing_task_id"] = json!(ttid); if allow_shared_target { req["allow_shared_backing_task"] = json!(true); } }
        let mut started = self.start_direct_session(&req)?;
        let sub_id = started["id"].as_i64().unwrap_or(0);
        if sub_id > 0 {
            if (queue_for_balance || bp_defer.is_some()) && dep_ids.is_empty() {
                let db_st = self.db.get("select status from tasks where id=?", args!(sub_id)).map(|r| s(&r["status"])).unwrap_or_default();
                if db_st == "waiting_on" || s(&started["status"]) == "waiting_on" {
                    self.db.run("update tasks set status='queued', agent_id=null, depends_on=null, depends_on_json='', updated=? where id=? and status='waiting_on'", args!(crate::db::now(), sub_id));
                    started["status"] = json!("queued");
                }
            }
            let sub_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(sub_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
            self.save_task_footprint_with_meta((sub_id, sub_aid, crate::db::now()), (&parent_proj, &folder_norm), (&writes, &reads), &auto_deps, sub_mode, &verify_cmd, true);
            self.serialize_deferred_waiting_after(sub_id, &defer_after_new);
        }
        let st_str = s(&started["status"]);
        if !target_tasks.is_empty() && !matches!(st_str.as_str(), "queued" | "waiting_on")
            && self.db.get("select status from tasks where id=?", args!(sub_id)).is_some_and(|r| matches!(s(&r["status"]).as_str(), "open" | "working"))
        {
            self.activate_assigned_target_tasks(sub_id, crate::db::now());
            self.bump();
        }
        let pools_after = self.session_subagent_pool_counts(task);
        let (new_active, new_queued) = (pools_after.total_running(), pools_after.total_queued());
        let (lane_lbl, lane_active) = (if is_ro { "reader" } else { "writer" }, pools_after.running_for(is_ro));
        let note = if !auto_deps.is_empty() && st_str == "waiting_on" {
            format!("Subagent auto-chained into waiting_on after {} due to overlapping footprint ({}).", auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", "), short(&overlap_paths.join(", "), 120))
        } else if let Some((reason, retry_ms)) = bp_defer.filter(|_| st_str == "queued") {
            format!("Subagent deferred by system backpressure ({}; auto-retrying in {}s) — {lane_active}/{pool_cap} active {lane_lbl} slots in use, {new_queued} queued.", short(reason, 120), (retry_ms / 1000).max(1))
        } else if queue_for_balance && st_str == "queued" {
            format!("Subagent queued in {lane_lbl} swimlane ({lane_active}/{pool_cap} active {lane_lbl} slots in use, {new_queued} queued) — starts automatically when a {lane_lbl} slot opens.")
        } else {
            format!("Subagent launched in {lane_lbl} swimlane ({lane_active}/{pool_cap} active {lane_lbl}s; total {new_active} active) and visible live in the Subagents rail.")
        };
        let mut resp = json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "mode": sub_mode, "writes": writes, "reads": reads, "provider": started["provider"], "model": started["model"], "effort": started["effort"], "target_tasks": target_tasks, "backing_task_id": target_tasks.first().copied().unwrap_or(0), "active_subagents": new_active, "queued_subagents": new_queued, "active_writers": pools_after.running_writers, "active_readers": pools_after.running_readers, "max_writers": super::super::scheduler::MAX_CONCURRENT_WRITERS, "max_readers": super::super::scheduler::MAX_CONCURRENT_READERS, "max_concurrent": pool_cap, "file_rationale": sub_rats, "note": note});
        if !sub_bcs.is_empty() { resp["bug_classes"] = json!(sub_bcs); }
        if !verify_cmd.is_empty() { resp["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { resp["acceptance"] = json!(acceptance); }
        if !auto_deps.is_empty() { resp["auto_depends_on"] = json!(auto_deps); resp["auto_wired_reason"] = json!(format!("Overlapping footprint with {}", auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", "))); }
        if !s(&started["execution_target"]).is_empty() { resp["execution_target"] = started["execution_target"].clone(); }
        if started["auto_failover"].is_boolean() { resp["auto_failover"] = started["auto_failover"].clone(); }
        if let Some(w) = dep_warning { resp["warning"] = json!(w); }
        Ok(json!(resp.to_string()))
    }

    pub(in crate::hive) fn protected_file_hash(cwd: &std::path::Path, rel: &str) -> Option<String> {
        std::fs::read(cwd.join(rel)).ok().map(|b| crate::util::hash(&String::from_utf8_lossy(&b)))
    }

    pub(in crate::hive) fn snapshot_protected_files(cwd: &std::path::Path, base_ref: &str) -> std::collections::HashMap<String, Option<String>> {
        let mut snap = std::collections::HashMap::new();
        for f in hive_rules::diff_files_from(&cwd.to_string_lossy(), base_ref) {
            if hive_rules::is_protected_path(&f) {
                snap.insert(f.clone(), Self::protected_file_hash(cwd, &f));
            }
        }
        snap
    }

    pub(crate) fn promote_waiting_target_on_caller(&self, ttid: i64, caller_task: i64, r: &Value) -> bool {
        if self.has_sibling_pipeline_subagent(ttid, caller_task) { return true; }
        if s(&r["status"]) != "waiting_on" || caller_task <= 0 || !["outcome", "outcome_html", "outcome_diff", "controls_json"].iter().any(|k| !s(&r[*k]).trim().is_empty()) { return false; }
        let unresolved = self.unresolved_deps(&self.task_deps(r));
        if unresolved.is_empty() || unresolved.iter().any(|&d| d != caller_task) { return false; }
        let ts = crate::db::now();
        self.db.run("update tasks set status='done', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress=case when lower(coalesce(progress,'')) like 'deliverable saved%' or lower(coalesce(progress,'')) like 'waiting%' then '[done]' else progress end, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, updated=? where id=?", args!(ts, ts, ttid));
        true
    }

    pub(crate) fn personal_gates_enabled() -> bool {
        std::env::var("HIVE_PERSONAL_GATES").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }

    pub(crate) fn has_before_after_screenshot_rule_with_policy(&self, row: &Value, personal: bool) -> bool {
        let ctx: Value = self.db.get("select context from requests where id=?", args!(row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        ops::rules_for(self, &self.task_kinds(row), &s(&ctx["site"]), &s(&ctx["app"]), &s(&ctx["folder"]), &s(&row["project"])).iter().any(|r| {
            let vk = s(&r["verifier_kind"]).to_ascii_lowercase();
            if vk == "require_before_after_screenshots" { return true; }
            if !personal { return false; }
            let low = s(&r["text"]).to_ascii_lowercase();
            low.contains("before") && low.contains("after") && (low.contains("screenshot") || low.contains("visual"))
        })
    }

    pub(crate) fn has_before_after_screenshot_rule(&self, row: &Value) -> bool {
        self.has_before_after_screenshot_rule_with_policy(row, Self::personal_gates_enabled())
    }
}
