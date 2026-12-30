//! Generalization protocol, project lineage lookup, pre-edit file rationale, and start_tasks context attachment.

use crate::{args, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl Hive {
    pub(crate) fn build_generalization_protocol(cat: &str) -> Value {
        json!({
            "category": cat,
            "steps": [
                "1. Trace upstream to the generator, template, algorithm, or pipeline that produced this instance — never hardcode a single-item patch.",
                "2. Run a read-only population + sibling audit first to measure blast radius across all matching items and sibling surfaces.",
                "3. Auto-generalize cheap deterministic structural fixes across the population; when generalizing is visual, subjective, destructive, or expensive, pause via `ask_owner` with a 1-click Scope Confirmation Card."
            ],
            "scope_card_template": {
                "include": ["affected_count", "2-3 before/after samples"],
                "options": [
                    {"label": "Fix generator + apply to full population (Recommended)", "recommended": true, "preference_key": format!("generalize_scope:{cat}"), "preference_value": "full_population"},
                    {"label": "Also sweep sibling surfaces/entities", "preference_key": format!("generalize_scope:{cat}"), "preference_value": "population_and_siblings"},
                    {"label": "Patch just this one item", "preference_key": format!("generalize_scope:{cat}"), "preference_value": "single_item"}
                ]
            }
        })
    }

    pub(crate) fn matching_project_lineage(&self, proj: &str, folder: &str, ctx: &[String], limit: usize) -> Vec<Value> {
        let (pl, fc, ctoks) = (proj.trim().to_ascii_lowercase(), crate::db::canonical_folder(folder), Self::outcome_content_tokens(&ctx.join(" ")));
        let mut scored: Vec<(i64, i64, Value)> = self.db.all("select id, scope, title, data_json, updated from objects where kind='project_lineage' and status not in ('deleted','archived') order by updated desc, id desc limit 60", &[]).into_iter().filter_map(|r| {
            let (id, sc, title, upd, d) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]), s(&r["title"]), r["updated"].as_i64().unwrap_or(0), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or(Value::Null));
            let sm = (!pl.is_empty() && sc.eq_ignore_ascii_case(&format!("project:{pl}"))) || (!fc.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| crate::db::folder_matches(&fc, v)));
            if !sm { return None; }
            let sibs = Self::merge_str_lists(&[&d["sibling_surfaces"]], 16, 120, false);
            let mut score = 80i64;
            if !ctoks.is_empty() {
                score += (ctoks.intersection(&Self::outcome_content_tokens(&format!("{title} {} {} {}", s(&d["surface"]), s(&d["upstream_generator"]), sibs.join(" ")))).count().min(4) as i64) * 10;
            }
            let mut it = json!({"id":id,"title":short(&title,100),"scope":sc});
            for (k, cap) in [("surface", 160), ("upstream_generator", 200), ("audit_cmd", 180)] {
                if !s(&d[k]).trim().is_empty() { it[k] = json!(short(s(&d[k]).trim(), cap)); }
            }
            if !sibs.is_empty() { it["sibling_surfaces"] = json!(sibs); }
            Some((score, upd, it))
        }).collect();
        scored.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));
        scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect()
    }

    pub(crate) fn attach_generalization_context(&self, proj: &str, folder: &str, pairs: &[(String, String)], resp: &mut Value) {
        let ctx: Vec<String> = pairs.iter().flat_map(|(t, q)| [t.clone(), q.clone()]).filter(|x| !x.trim().is_empty()).collect();
        if let Some(cat) = pairs.iter().find_map(|(t, q)| hive_protocol::rules::verifiers::detect_single_instance_defect(t, q)) {
            resp["generalization_protocol"] = Self::build_generalization_protocol(cat);
        }
        let lin = self.matching_project_lineage(proj, folder, &ctx, 5);
        if !lin.is_empty() { resp["project_lineage"] = json!(lin); }
    }

    pub(crate) fn handle_project_lineage_object_tool(&self, a: &Value) -> Result<String, String> {
        let mut pay = a.clone();
        if s(&pay["scope"]).trim().is_empty() {
            let (proj, folder) = self.task_project_and_folder(pay["_origin_task_id"].as_i64().unwrap_or(0));
            let sc = if !proj.trim().is_empty() { format!("project:{}", proj.trim().to_ascii_lowercase()) } else if !folder.trim().is_empty() { format!("folder:{}", crate::db::canonical_folder(&folder)) } else { String::new() };
            if !sc.is_empty() && pay.is_object() { pay["scope"] = json!(sc); }
        }
        ops::put_object(self, &pay).map(|v| v.to_string())
    }

    pub(super) fn resolve_task_diff_for_hardcode_check(&self, agent: i64, caller_agent: i64, tid: i64, item: &Value) -> String {
        let direct = s(&item["outcome_diff"]);
        if !direct.trim().is_empty() { return direct; }
        let folder = self.task_folder(tid);
        let Some(cwd) = (!folder.trim().is_empty() && std::path::Path::new(folder.trim()).join(".git").exists()).then(|| std::path::PathBuf::from(folder.trim())) else { return String::new() };
        let base_ref = self.current_evidence(agent).base_head.or_else(|| (caller_agent > 0 && caller_agent != agent).then(|| self.current_evidence(caller_agent).base_head).flatten()).unwrap_or_else(|| "HEAD".into());
        std::process::Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", "--unified=0", &base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }

    pub(crate) fn maybe_log_hardcode_hint(&self, agent: i64, task: i64, task_row: &Value, cwd: &std::path::Path, base_ref: &str) {
        if hive_protocol::rules::verifiers::detect_single_instance_defect(&s(&task_row["title"]), &s(&task_row["quote"])).is_none() { return; }
        let ev = self.current_evidence(agent);
        if self.db.all("select updated, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc limit 20", &[]).into_iter().any(|r| (ev.turn_started_at > 0 && r["updated"].as_i64().unwrap_or(0) >= ev.turn_started_at) || serde_json::from_str::<Value>(&s(&r["data_json"])).ok().and_then(|d| d["_origin"]["task_id"].as_i64()) == Some(task)) {
            return;
        }
        let diff = std::process::Command::new("git").args(["-C", &cwd.to_string_lossy(), "diff", "--unified=0", base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if let Some(hint) = hive_protocol::rules::verifiers::check_single_item_hardcode_diff(&diff) {
            self.log(agent, task, 0, if Self::diff_has_regression_guard(&diff) { "hint" } else { "warning" }, &hint);
        }
    }

    pub(crate) fn collect_writes_rationale(&self, agent: i64, root_task: i64, proj: &str, folder: &str, paths: &[String]) -> Vec<String> {
        let dir = if !folder.trim().is_empty() && std::path::Path::new(folder.trim()).is_dir() {
            std::path::PathBuf::from(folder.trim())
        } else if let Some(trow) = self.db.get("select id, project, nodes from tasks where id=?", args!(root_task)) {
            self.cwd(&trow)
        } else if let Some(r) = &self.repo {
            r.clone()
        } else {
            return vec![];
        };
        if !dir.is_dir() || paths.is_empty() { return vec![]; }
        let (bcs, mut out) = (self.matching_bug_classes_for_project(proj, folder, paths, 20), Vec::new());
        for raw in paths {
            let rel = hive_protocol::rules::rationale::normalize_repo_rel(&dir, raw);
            if !rel.is_empty() && (agent <= 0 || self.with_evidence_mut(agent, |ev| ev.seen_rationale_paths.insert(rel.clone()))) {
                if let Some(rat) = hive_protocol::rules::rationale::build_file_rationale(&dir, &rel, &bcs) {
                    out.push(rat);
                    if out.len() >= 3 { break; }
                }
            }
        }
        out
    }

    pub(crate) fn spawn_subagent_rationale(&self, agent: i64, root_task: i64, target_tasks: &[i64], prompt: &str) -> Vec<String> {
        let (proj, folder) = self.task_project_and_folder(root_task);
        let dir = if !folder.trim().is_empty() && std::path::Path::new(folder.trim()).is_dir() {
            std::path::PathBuf::from(folder.trim())
        } else if let Some(trow) = self.db.get("select id, project, nodes from tasks where id=?", args!(root_task)) {
            self.cwd(&trow)
        } else {
            return vec![];
        };
        let mut paths = hive_protocol::rules::rationale::extract_repo_paths_from_text(&dir, prompt);
        for &ttid in target_tasks {
            if let Some(v) = self.db.get("select data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{ttid}"))).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
                for w in v["writes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !paths.iter().any(|p| p == w) { paths.push(w.into()); }
                }
            }
        }
        self.collect_writes_rationale(agent, root_task, &proj, &folder, &paths)
    }

    pub(crate) fn attach_bug_classes_to_start_tasks(&self, agent: i64, root_task: i64, resp: &mut Value) {
        let Some(arr) = resp["started"].as_array() else { return };
        let ids: Vec<i64> = arr.iter().filter_map(|x| x["id"].as_i64()).filter(|&i| i > 0).collect();
        let (proj, folder) = self.task_project_and_folder(ids.first().copied().unwrap_or(root_task));
        let pairs: Vec<(String, String)> = arr.iter().filter_map(|x| {
            let t = s(&x["title"]);
            let q = x["id"].as_i64().filter(|&i| i > 0).and_then(|id| self.db.get("select coalesce(quote,'') as q from tasks where id=?", args!(id))).map(|r| s(&r["q"])).unwrap_or_default();
            (!t.trim().is_empty() || !q.trim().is_empty()).then_some((t, q))
        }).collect();
        let ctx: Vec<String> = pairs.iter().map(|(t, _)| t.clone()).filter(|t| !t.trim().is_empty()).collect();
        let (mut writes, mut all_paths) = (Vec::new(), Vec::new());
        for tid in ids {
            if let Some(v) = self.db.get("select data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}"))).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
                for w in v["writes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !writes.iter().any(|p| p == w) { writes.push(w.into()); }
                    if !all_paths.iter().any(|p| p == w) { all_paths.push(w.into()); }
                }
                for r in v["reads"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !all_paths.iter().any(|p| p == r) { all_paths.push(r.into()); }
                }
            }
        }
        let bc = self.strict_domain_bug_classes(&proj, &folder, &all_paths, &ctx, 2, 1200);
        if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
        let rats = self.collect_writes_rationale(agent, root_task, &proj, &folder, &writes);
        if !rats.is_empty() { resp["file_rationale"] = json!(rats); }
        self.attach_generalization_context(&proj, &folder, &pairs, resp);
    }
}
