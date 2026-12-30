use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn try_add_task(self: &Arc<Self>, request: i64, t: &Value) -> Result<i64, String> {
        self.try_add_task_with_batch(request, t, &[])
    }

    pub(crate) fn try_add_task_with_batch(self: &Arc<Self>, request: i64, t: &Value, skip_quote_ids: &[i64]) -> Result<i64, String> {
        let level = "normal".to_string();
        let nodes = if t["nodes"].is_array() { t["nodes"].clone() } else { json!(["vm"]) };
        let req_row = self.db.get("select agent, context from requests where id=?", args!(request));
        let req_ctx = req_row
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok())
            .unwrap_or(Value::Null);
        let mode = match s(&t["mode"]).trim() { "direct" => "direct", "external" => "external", _ => "worker" };
        let ext_agent = req_row.map(|r| s(&r["agent"])).filter(|x| !x.is_empty()).or_else(|| {
            let a = s(&t["agent"]); let sess = s(&t["session"]);
            let pick = if !a.trim().is_empty() { a.trim() } else { sess.trim() };
            (!pick.is_empty()).then(|| pick.to_string())
        });
        if let Some(ref ext) = ext_agent {
            self.fence_external_session(ext)?;
        }
        let model = { let m = s(&t["model"]); if !m.trim().is_empty() { m.trim().to_string() } else { s(&req_ctx["model"]).trim().to_string() } };
        let explicit_effort = {
            let e = s(&t["effort"]);
            let raw = if !e.trim().is_empty() { e } else { s(&req_ctx["effort"]) };
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default") { trimmed.to_string() } else { String::new() }
        };
        let effort = if !explicit_effort.is_empty() || mode == "external" {
            explicit_effort.clone()
        } else {
            let text = format!("{} {}", s(&t["title"]), s(&t["quote"]));
            let (words, low) = (text.split_whitespace().count(), text.to_ascii_lowercase());
            let complex = words >= 45 || ["refactor", "architect", "audit", "redesign", "migrate", "security", "protocol", "benchmark", "investigate"].iter().any(|k| low.contains(k));
            let quick = words <= 14 && !complex && !low.contains("fix") && !low.contains("build");
            if complex { "high".to_string() } else if quick { "low".to_string() } else { String::new() }
        };
        let prov = {
            let p = s(&t["provider"]);
            let raw = if !p.trim().is_empty() { p.trim().to_string() } else { s(&req_ctx["provider"]).trim().to_string() };
            if !raw.is_empty() { raw }
            else if mode == "external" { ext_agent.as_deref().map(Self::infer_external_provider).unwrap_or_default() }
            else if !model.is_empty() {
                let (low, base) = (model.to_ascii_lowercase(), crate::hive::strip_effort_suffix(&model.to_ascii_lowercase()).to_string());
                ["claude", "codex", "antigravity"].into_iter().find(|&p| self.raw_provider_models(p).iter().any(|m| { let ml = m.to_ascii_lowercase(); ml == low || crate::hive::strip_effort_suffix(&ml) == base })).map(String::from).unwrap_or_default()
            } else { String::new() }
        };
        let mut dep_ids = Self::parse_depends_on(&t["depends_on"]);
        for d in Self::parse_depends_on(&t["depends_on_json"]) { if d > 0 && !dep_ids.contains(&d) { dep_ids.push(d); } }
        let next_tid = self.db.get("select coalesce(max(id), 0) + 1 as n from tasks", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(1);
        if !dep_ids.is_empty() && (dep_ids.contains(&next_tid) || self.has_dep_cycle(next_tid, &dep_ids)) {
            return Err("Dependency cycle rejected in depends_on.".into());
        }
        let (every, cont, proj) = (
            t["every"].as_i64().unwrap_or(0).max(0),
            t["continue_worker"].as_i64().or_else(|| t["continue_agent"].as_i64()).unwrap_or(0).max(0),
            s(&t["project"]).trim().to_string(),
        );
        ops::touch_project(self, &proj, &nodes);
        let (assignee, raw_est, ts) = (Self::normalize_assignee(&t["assignee"]), t["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080), now());
        let est_mins = if raw_est > 0 { crate::hive::timing_analytics::calibrate_estimate_mins(self, &proj, raw_est) } else if s(&t["quote"]) != "Imported session" { crate::hive::timing_analytics::default_estimate_mins(self, &proj) } else { 0 };
        let (folder_norm, mut writes, reads) = (crate::db::canonical_folder(&s(&req_ctx["folder"])), Self::parse_footprints(&t["writes"], &crate::db::canonical_folder(&s(&req_ctx["folder"]))), Self::parse_footprints(&t["reads"], &crate::db::canonical_folder(&s(&req_ctx["folder"]))));
        let is_ro_sub = s(&t["subagent_mode"]).trim().eq_ignore_ascii_case("readonly") || Self::is_readonly_subagent_ctx(&req_ctx, writes.is_empty());
        if assignee != "owner" && s(&t["quote"]) != "Imported session" { Self::merge_inferred_shared_compute_writes(&mut writes, &reads, &s(&t["title"]), &s(&t["quote"]), is_ro_sub); }
        let parent_tid_ctx = req_ctx["parent_task_id"].as_i64().unwrap_or(0).max(req_ctx["monitor_task"].as_i64().unwrap_or(0));
        let mut exclude_fp = Self::parse_depends_on(&req_ctx["target_tasks"]);
        if let Some(bt) = req_ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && !exclude_fp.contains(&n)) { exclude_fp.push(bt); }
        if !exclude_fp.is_empty() { dep_ids.retain(|d| !exclude_fp.contains(d)); }
        let mut parent_ck_ids = std::collections::HashSet::new();
        if parent_tid_ctx > 0 {
            if !exclude_fp.contains(&parent_tid_ctx) { exclude_fp.push(parent_tid_ctx); }
            if let Some(paid) = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_tid_ctx)).and_then(|r| r["aid"].as_i64()).filter(|&a| a > 0) {
                for r in self.db.all("select id, status from tasks where agent_id=? and coalesce(mode,'worker')='checklist' and status not in ('done','dropped')", args!(paid)) {
                    if let Some(cid) = r["id"].as_i64().filter(|&n| n > 0) {
                        parent_ck_ids.insert(cid);
                        if matches!(s(&r["status"]).as_str(), "open" | "working") && !exclude_fp.contains(&cid) { exclude_fp.push(cid); }
                    }
                }
            }
        }
        let (mut auto_deps, mut overlap_paths, mut defer_after_new) = (Vec::new(), Vec::new(), Vec::new());
        if !writes.is_empty() || !reads.is_empty() {
            let aid_hint = ext_agent.as_deref().map(|a| self.agent_for_session(a, 0)).unwrap_or(0);
            let active_fps = self.active_footprints_detailed(aid_hint, &proj, &folder_norm);
            let fp_plan = self.resolve_footprint_auto_deps(next_tid, &exclude_fp, &dep_ids, &writes, &reads, &active_fps);
            auto_deps = fp_plan.auto_deps.into_iter().filter(|&ad| ad != next_tid && !parent_ck_ids.contains(&ad) && !self.has_dep_cycle(next_tid, &[ad])).collect();
            overlap_paths = fp_plan.overlap_paths;
            defer_after_new = fp_plan.defer_after_new.into_iter().filter(|&dt| dt != next_tid && !dep_ids.contains(&dt) && !auto_deps.contains(&dt)).collect();
            for &ad in &auto_deps { if !dep_ids.contains(&ad) { dep_ids.push(ad); } }
        }
        let (dep, dep_json) = (dep_ids.first().copied().unwrap_or(0), if dep_ids.is_empty() { String::new() } else { json!(dep_ids).to_string() });
        let due_at = Self::parse_schedule_ms(&t["due_at"], ts);
        let blocked_by = self.unresolved_deps(&dep_ids);
        let wait_prog = self.shared_resource_wait_progress(&auto_deps, &overlap_paths, &proj).or_else(|| self.dep_wait_label(&blocked_by, &proj));
        let bound_aid = ext_agent.as_deref().map(|req| self.agent_for_session(req, 0));
        let replaces_id = t["replaces"].as_i64().unwrap_or(0);
        if let Some(aid) = bound_aid {
            self.fence_external_agent(aid)?;
            if mode == "external" {
                let exclude: Vec<i64> = (replaces_id > 0).then_some(replaces_id).into_iter().collect();
                if let Some(existing_id) = self.find_recent_duplicate_task(aid, assignee, (&s(&t["title"]), &s(&t["quote"])), (&exclude, skip_quote_ids), 10_000).and_then(|d| d["id"].as_i64()).filter(|&id| id > 0) { return Ok(existing_id); }
            }
        }
        if replaces_id <= 0 && parent_tid_ctx <= 0 && s(&t["quote"]) != "Imported session" && !matches!(s(&t["status"]).as_str(), "done" | "dropped") {
            if let Some(existing_id) = self.coalesce_near_duplicate_active_task(&proj, bound_aid.unwrap_or(0), assignee, &s(&t["title"]), &s(&t["quote"])) { return Ok(existing_id); }
        }
        let (init_status, init_agent, init_prog) = if assignee == "owner" {
            if let Some(wp) = wait_prog { let p = s(&t["progress"]); ("waiting_on".to_string(), bound_aid, if p.trim().is_empty() { wp } else { p }) }
            else { ("open".to_string(), bound_aid, s(&t["progress"])) }
        } else if let Some(aid) = bound_aid {
            if let Some(wp) = wait_prog { ("waiting_on".to_string(), Some(aid), wp) } else { ("working".to_string(), Some(aid), String::new()) }
        } else if let Some(wp) = wait_prog {
            let p = s(&t["progress"]);
            ("waiting_on".to_string(), None, if p.trim().is_empty() { wp } else { p })
        } else {
            let st = match s(&t["status"]).trim() { "queued" => "queued", "waiting_on" => "waiting_on", _ => "open" };
            (st.to_string(), None, s(&t["progress"]))
        };
        let acceptance = if !t["acceptance"].is_null() { Self::parse_acceptance_criteria(&t["acceptance"])? } else if !req_ctx["acceptance"].is_null() { Self::parse_acceptance_criteria(&req_ctx["acceptance"])? } else { Vec::new() };
        let acceptance_json = if acceptance.is_empty() { String::new() } else { json!(acceptance).to_string() };
        let (title_refined, init_started) = (t["title_refined"].as_i64().unwrap_or(0), if assignee != "owner" && init_status == "working" { ts } else { 0 });
        let tid = self.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at,acceptance_json) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            args!(request, proj.clone(), s(&t["title"]), s(&t["quote"]), nodes, level, init_status, init_agent, init_prog, every, dep, dep_json, cont, ts, ts, prov, model, effort, mode, title_refined, assignee, due_at, est_mins, init_started, acceptance_json),
        );
        let (sub_mode, verify_cmd) = (s(&t["subagent_mode"]).trim().to_ascii_lowercase(), s(&t["verify_cmd"]).trim().to_string());
        let is_sub = parent_tid_ctx > 0;
        self.save_task_footprint_with_meta((tid, init_agent.unwrap_or(0), ts), (&proj, &folder_norm), (&writes, &reads), &auto_deps, &sub_mode, &verify_cmd, is_sub);
        let safe_defer: Vec<i64> = defer_after_new.into_iter().filter(|&dt| dt > 0 && dt != tid && !dep_ids.contains(&dt) && !self.has_dep_cycle(dt, &[tid]) && self.db.get("select status from tasks where id=?", args!(dt)).is_some_and(|r| s(&r["status"]) == "waiting_on")).collect();
        self.serialize_deferred_waiting_after(tid, &safe_defer);
        if let Some(aid) = init_agent {
            let replace_head = init_status == "working" && assignee != "owner";
            self.db.run("update agents set task_id=?1 where id=?2 and (?3=1 or not exists (select 1 from tasks where id=agents.task_id and status='working' and coalesce(assignee,'agent')!='owner'))", args!(tid, aid, i64::from(replace_head)));
            if !model.is_empty() || !explicit_effort.is_empty() {
                self.db.run("update agents set model=case when ?!='' then ? else model end, effort=case when ?!='' then ? else effort end where id=?", args!(model.clone(), model.clone(), explicit_effort.clone(), explicit_effort.clone(), aid));
            }
            if let Some(prev) = self.db.get("select view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where agent_id=? and id!=? and length(coalesce(view_html,''))>0 order by updated desc, id desc limit 1", args!(aid, tid)) {
                self.db.run("update tasks set view_html=?, view_state=?, view_rev=? where id=?", args!(s(&prev["view_html"]), s(&prev["view_state"]), prev["view_rev"].as_i64().unwrap_or(1).max(1), tid));
            }
            let quote = s(&t["quote"]);
            let qt = quote.trim();
            if !qt.is_empty() && self.db.get("select 1 from log where agent_id=? and who='owner' and at>=? and (trim(text)=? or instr(text, ?)>0) limit 1", args!(aid, ts - 600_000, qt, qt)).is_none() {
                self.log(aid, tid, request, "owner", &quote);
            }
        }
        if let Some(old_id) = t["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
            let note = format!("Superseded by task #{tid}: {}", short(&s(&t["title"]), 120));
            let rts = now();
            self.db.run("update tasks set status='dropped', outcome=?, progress=?, updated=? where id=? and status not in ('done','dropped')", args!(note.clone(), note, rts, old_id));
            self.rewire_replaced_dependents(old_id, tid, rts);
        }
        self.log(0, tid, request, "hive", &format!("New task #{tid}: {}", s(&t["title"])));
        self.bump();
        Ok(tid)
    }

    pub fn add_task(self: &Arc<Self>, request: i64, t: &Value) -> i64 {
        match self.try_add_task(request, t) {
            Ok(tid) => tid,
            Err(_) => {
                let mut clean = t.clone();
                if let Some(m) = clean.as_object_mut() {
                    m.remove("depends_on");
                }
                self.try_add_task(request, &clean).unwrap_or(0)
            }
        }
    }
}
