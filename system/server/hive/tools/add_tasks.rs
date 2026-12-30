//! `add_tasks` tool handler creating/adopting session checklist tasks with footprint auto-wiring.
use super::super::Hive;
use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

impl Hive {
    pub(super) fn handle_add_tasks_tool(self: &Arc<Self>, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        if task <= 0 || agent <= 0 { return Err("add_tasks requires an active session.".into()); }
        let parent = self.db.get("select request_id, project, nodes, provider, model, effort, coalesce(mode,'worker') as mode, status, coalesce(title_refined,0) as title_refined, coalesce(quote,'') as quote, coalesce(outcome,'') as outcome, coalesce(started_at,0) as started_at from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let folder = self.task_folder(task);
        let mut specs: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
        if specs.is_empty() && !s(&a["title"]).trim().is_empty() {
            let mut one = json!({"title": s(&a["title"]), "quote": s(&a["quote"]), "replaces": a["replaces"], "depends_on": a["depends_on"], "after": a["after"], "follows_up_id": a["follows_up_id"], "assignee": a["assignee"], "due_at": a["due_at"], "estimated_mins": a["estimated_mins"], "writes": a["writes"], "reads": a["reads"]});
            if let Some(w) = a.get("why") { one["why"] = w.clone(); }
            if let Some(n) = a.get("need") { one["need"] = n.clone(); }
            specs.push(one);
        }
        if specs.is_empty() { return Err("Give `title` or non-empty `tasks` array for add_tasks.".into()); }
        let fallback_quote = specs.first().map(|sp| s(&sp["quote"])).filter(|q| !q.trim().is_empty()).unwrap_or_else(|| s(&parent["quote"]));
        let (saved_rules, rule_errors) = self.save_add_tasks_rules(a, &folder, &fallback_quote, task);
        let mut all_writes: Vec<String> = Vec::new();
        let parent_req_id = parent["request_id"].as_i64().unwrap_or(0);
        let (parent_mode, parent_status, parent_quote) = (s(&parent["mode"]), s(&parent["status"]), s(&parent["quote"]));
        let (parent_refined, parent_started) = (parent["title_refined"].as_i64().unwrap_or(0), parent["started_at"].as_i64().unwrap_or(0));
        let parent_outcome_empty = s(&parent["outcome"]).trim().is_empty();
        let already_adopted = self.current_evidence(agent).root_adopted;
        let has_req_checklist = if parent_req_id > 0 {
            self.db.get("select 1 from tasks where agent_id=? and id!=? and request_id=? and mode='checklist' and status!='dropped' limit 1", args!(agent, task, parent_req_id)).is_some()
        } else {
            self.db.get("select 1 from tasks where agent_id=? and id!=? and mode='checklist' and status!='dropped' limit 1", args!(agent, task)).is_some()
        };
        let has_followup_owner_log = self.db.get("select 1 from log where task_id=? and who='owner' and trim(coalesce(text,''))!='' and trim(coalesce(text,''))!=? limit 1", args!(task, parent_quote.trim())).is_some();
        let mut adopt_root_available = !already_adopted
            && !has_followup_owner_log
            && matches!(parent_mode.as_str(), "direct" | "worker")
            && matches!(parent_status.as_str(), "open" | "working")
            && (parent_refined == 0 || (!has_req_checklist && parent_outcome_empty));
        self.prevalidate_add_tasks_quotes(agent, task, parent_req_id, adopt_root_available, &specs)?;
        let (pending_fu, multi_ask_batch) = (self.current_evidence(agent).pending_follows_up, specs.len() > 1);
        let (parent_proj, folder_norm) = (s(&parent["project"]), hive_protocol::normalize_rel_path(&folder).to_ascii_lowercase());
        self.check_add_tasks_discipline(agent, &parent_proj, &folder_norm, a, &specs)?;
        let (mut active_fps_det, mut batch_fps, mut warnings, ts) = (self.active_footprints_detailed(agent, &parent_proj, &folder_norm), HashMap::new(), Vec::new(), now());
        let mut active_fps: Vec<(i64, Vec<String>, Vec<String>)> = active_fps_det.iter().map(|f| (f.tid, f.writes.clone(), f.reads.clone())).collect();
        let (mut created, mut batch_ids, mut discover_texts, mut auto_wired_notes, mut task_pairs): (Vec<Value>, Vec<i64>, Vec<String>, Vec<String>, Vec<(String, String)>) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (spec_idx, spec) in specs.into_iter().enumerate() {
            let title = short(s(&spec["title"]).trim(), 160);
            if title.is_empty() { batch_ids.push(0); continue; }
            let quote = s(&spec["quote"]).trim().to_string();
            discover_texts.push(title.clone());
            if !quote.trim().is_empty() { discover_texts.push(quote.clone()); }
            task_pairs.push((title.clone(), quote.clone()));
            let mut dep_ids: Vec<i64> = Vec::new();
            let push_dep = |list: &mut Vec<i64>, id: i64| { if id > 0 && !list.contains(&id) { list.push(id); } };
            if let Some(n) = spec["depends_on"].as_i64() { push_dep(&mut dep_ids, n); }
            else if let Some(arr) = spec["depends_on"].as_array() { for v in arr { if let Some(n) = v.as_i64() { push_dep(&mut dep_ids, n); } } }
            if let Some(idx) = spec["after"].as_u64() { if let Some(&bid) = batch_ids.get(idx as usize) { push_dep(&mut dep_ids, bid); } }
            else if let Some(arr) = spec["after"].as_array() { for v in arr { if let Some(idx) = v.as_u64() { if let Some(&bid) = batch_ids.get(idx as usize) { push_dep(&mut dep_ids, bid); } } } }
            let explicit_deps = dep_ids.clone();
            let (mut writes, reads) = (Self::parse_footprints(&spec["writes"], &folder_norm), Self::parse_footprints(&spec["reads"], &folder_norm));
            Self::merge_inferred_shared_compute_writes(&mut writes, &reads, &title, &quote, false);
            self.collect_disjoint_dep_warnings(&title, &explicit_deps, (&writes, &reads), &batch_fps, &active_fps, &mut warnings);
            for w in &writes { if !all_writes.contains(w) { all_writes.push(w.clone()); } }
            let replaces_id = spec["replaces"].as_i64().unwrap_or(0);
            let fp_plan = self.resolve_footprint_auto_deps(0, &[replaces_id, task], &dep_ids, &writes, &reads, &active_fps_det);
            let (auto_deps, overlap_paths, defer_after_new) = (fp_plan.auto_deps, fp_plan.overlap_paths, fp_plan.defer_after_new);
            for &ad in &auto_deps { if !dep_ids.contains(&ad) { dep_ids.push(ad); } }
            let dep_primary = dep_ids.first().copied().unwrap_or(0);
            let dep_json = if dep_ids.is_empty() { String::new() } else { serde_json::to_string(&dep_ids).unwrap_or_default() };
            let unmet_dep = dep_ids.iter().any(|&did| self.db.get("select status from tasks where id=?", args!(did)).is_none_or(|r| s(&r["status"]) != "done"));
            let req_id_p = parent["request_id"].as_i64().unwrap_or(0);
            let explicit_none = spec.get("follows_up_id").and_then(Value::as_i64) == Some(0);
            let mut follows_up_id = self.validate_follows_up_task_id(agent, req_id_p, &parent_proj, spec["follows_up_id"].as_i64().unwrap_or(0));
            if follows_up_id <= 0 && !explicit_none { follows_up_id = self.validate_follows_up_task_id(agent, req_id_p, &parent_proj, self.resolve_followup_task_id(req_id_p, agent, &quote)); }
            if follows_up_id <= 0 && !explicit_none && self.should_inherit_pending_followup(pending_fu, multi_ask_batch, &title, &quote) { follows_up_id = self.validate_follows_up_task_id(agent, req_id_p, &parent_proj, pending_fu); }
            let thread_root_id = self.resolve_thread_root_id(follows_up_id);
            let assignee = Self::normalize_assignee(&spec["assignee"]);
            let init_why = s(&spec["why"]).trim().to_string();
            let raw_need = s(&spec["need"]).trim().to_string();
            let init_need = if !raw_need.is_empty() { raw_need } else if assignee == "owner" && init_why.is_empty() && !quote.is_empty() { quote.clone() } else { String::new() };
            if assignee == "owner" { self.check_browser_autonomy_before_punt(agent, task, &format!("{title} {quote} {init_why} {init_need}"))?; }
            let mut exclude_ids = if adopt_root_available { vec![task] } else { vec![] };
            if replaces_id > 0 { exclude_ids.push(replaces_id); }
            if let Some(dup) = self.find_recent_duplicate_task(agent, assignee, (&title, &quote), (&exclude_ids, &batch_ids), 10_000) {
                let dup_id = dup["id"].as_i64().unwrap_or(0);
                if dup_id > 0 {
                    batch_ids.push(dup_id);
                    let mut entry = json!({"id": dup_id, "title": s(&dup["title"]), "status": s(&dup["status"]), "assignee": s(&dup["assignee"]), "deduplicated": true});
                    if dup["estimated_mins"].as_i64().unwrap_or(0) > 0 { entry["estimated_mins"] = dup["estimated_mins"].clone(); }
                    if dup["due_at"].as_i64().unwrap_or(0) > 0 { entry["due_at"] = dup["due_at"].clone(); }
                    let dup_deps = self.task_deps(&dup);
                    if !dup_deps.is_empty() { entry["depends_on"] = json!(dup_deps); }
                    if dup["follows_up_id"].as_i64().unwrap_or(0) > 0 { entry["follows_up_id"] = dup["follows_up_id"].clone(); entry["thread_root_id"] = dup["thread_root_id"].clone(); }
                    created.push(entry);
                    continue;
                }
            }
            if replaces_id == 0 && assignee == "agent" {
                if let Some(dup_id) = self.coalesce_near_duplicate_active_task(&parent_proj, agent, assignee, &title, &quote) {
                    if dup_id > 0 && dup_id != task && !batch_ids.contains(&dup_id) {
                        if let Some(dup) = self.db.get("select * from tasks where id=?", args!(dup_id)) {
                            batch_ids.push(dup_id);
                            created.push(json!({"id": dup_id, "title": s(&dup["title"]), "status": s(&dup["status"]), "assignee": s(&dup["assignee"]), "deduplicated": true}));
                            continue;
                        }
                    }
                }
            }
            let raw_est = spec["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
            let est_mins = if raw_est > 0 { crate::hive::timing_analytics::calibrate_estimate_mins(self, &parent_proj, raw_est) } else { crate::hive::timing_analytics::default_estimate_mins(self, &parent_proj) };
            let due_at = Self::parse_schedule_ms(&spec["due_at"], ts);
            let init_status = if assignee == "owner" { if unmet_dep { "waiting_on" } else { "open" } }
                else if !auto_deps.is_empty() || (unmet_dep && (!spec["depends_on"].is_null() || !writes.is_empty() || !reads.is_empty())) { "waiting_on" }
                else { "open" };
            let init_started = 0;
            let auto_dep_lbl = auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
            let shared_prog = self.shared_resource_wait_progress(&auto_deps, &overlap_paths, &parent_proj);
            let init_prog = if let Some(ref sp) = shared_prog { sp.clone() }
                else if !auto_deps.is_empty() {
                    let wait_human = self.dep_wait_label(&auto_deps, &parent_proj).unwrap_or_else(|| "Waiting on prerequisite task".into());
                    format!("{wait_human} (overlapping writes/reads: {})", short(&overlap_paths.join(", "), 120))
                } else if unmet_dep { self.dep_wait_label(&self.unresolved_deps(&dep_ids), &parent_proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into()) }
                else { String::new() };
            let has_other_working = adopt_root_available && self.db.get("select 1 from tasks where agent_id=? and id!=? and mode='checklist' and status='working' limit 1", args!(agent, task)).is_some();
            let adopt_here = spec_idx == 0 && adopt_root_available && !has_other_working && assignee == "agent" && replaces_id == 0;
            let (tid, eff_status) = if adopt_here {
                adopt_root_available = false;
                let adopt_working = init_status == "open" && !unmet_dep && writes.is_empty();
                let eff_adopt = if adopt_working { "working" } else { init_status };
                let adopted_started = if adopt_working { if parent_started > 0 { parent_started } else { ts } } else { parent_started };
                self.db.run("update tasks set title=?, quote=case when ?!='' then ? else quote end, estimated_mins=?, due_at=?, depends_on=?, depends_on_json=?, status=?, started_at=?, progress=?, title_refined=1, updated=? where id=?", args!(title.clone(), quote.as_str(), quote.as_str(), est_mins, due_at, dep_primary, dep_json.clone(), eff_adopt, adopted_started, init_prog, ts, task));
                self.with_evidence_mut(agent, |ev| ev.root_adopted = true);
                (task, eff_adopt)
            } else {
                let new_tid = self.db.run(
                    "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,follows_up_id,thread_root_id,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at) values(?,?,?,?,?,'normal',?,?,?,0,?,?,?,?,0,?,?,?,?,?,'checklist',1,?,?,?,?)",
                    args!(parent["request_id"].as_i64().unwrap_or(0), parent_proj.clone(), title.clone(), quote, s(&parent["nodes"]), init_status, agent, init_prog, dep_primary, dep_json.clone(), follows_up_id, thread_root_id, ts, ts, s(&parent["provider"]), s(&parent["model"]), s(&parent["effort"]), assignee, due_at, est_mins, init_started),
                );
                if follows_up_id > 0 && thread_root_id > 0 { self.db.run("update tasks set thread_root_id=? where id=? and coalesce(thread_root_id,0)=0", args!(thread_root_id, thread_root_id)); }
                (new_tid, init_status)
            };
            if !init_why.is_empty() || !init_need.is_empty() { self.db.run("update tasks set why=nullif(?,''), need=nullif(?,'') where id=?", args!(init_why.as_str(), init_need.as_str(), tid)); }
            self.save_task_footprint_with_auto((tid, agent, ts), (&parent_proj, &folder_norm), (&writes, &reads), &auto_deps);
            self.serialize_deferred_waiting_after(tid, &defer_after_new);
            if !writes.is_empty() || !reads.is_empty() { batch_fps.insert(tid, (writes.clone(), reads.clone())); }
            batch_ids.push(tid);
            if !adopt_here {
                if let Some(old_id) = spec["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
                    self.supersede_replaced_checklist((agent, task, old_id, tid, ts), &title, &mut active_fps);
                    active_fps_det.retain(|f| f.tid != old_id);
                }
            }
            let mut entry = json!({"id": tid, "title": title, "status": eff_status, "assignee": assignee});
            if !init_why.is_empty() { entry["why"] = json!(init_why); }
            if !init_need.is_empty() { entry["need"] = json!(init_need); }
            if adopt_here { entry["adopted_root"] = json!(true); }
            if est_mins > 0 { entry["estimated_mins"] = json!(est_mins); if raw_est > 0 && est_mins != raw_est { entry["raw_estimated_mins"] = json!(raw_est); } }
            if due_at > 0 { entry["due_at"] = json!(due_at); }
            if !dep_ids.is_empty() { entry["depends_on"] = json!(dep_ids); }
            if !writes.is_empty() { entry["writes"] = json!(writes); }
            if !reads.is_empty() { entry["reads"] = json!(reads); }
            if !auto_deps.is_empty() {
                let reason = shared_prog.clone().unwrap_or_else(|| format!("Auto-wired depends_on {auto_dep_lbl} due to overlapping writes/reads ({})", overlap_paths.join(", ")));
                entry["auto_depends_on"] = json!(auto_deps);
                entry["auto_wired_reason"] = json!(reason.clone());
                auto_wired_notes.push(format!("Task #{tid} ({title}) queued as waiting_on: {reason}"));
            }
            if !adopt_here && follows_up_id > 0 { entry["follows_up_id"] = json!(follows_up_id); entry["thread_root_id"] = json!(thread_root_id); }
            created.push(entry);
        }
        if created.is_empty() { return Err("Each task needs a non-empty `title`.".into()); }
        Ok(self.finalize_add_tasks_response(agent, task, &parent_proj, &folder, created, saved_rules, rule_errors, auto_wired_notes, warnings, &discover_texts, &all_writes, &task_pairs))
    }
}
