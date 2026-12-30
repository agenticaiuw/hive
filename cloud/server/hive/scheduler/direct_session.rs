use super::{MAX_CONCURRENT_READERS, MAX_CONCURRENT_WRITERS};
use crate::{args, db::now, hive::{list, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn start_direct_session(self: &Arc<Self>, b: &Value) -> Result<Value, String> {
        let raw_prompt = { let p = s(&b["prompt"]); if p.trim().is_empty() { s(&b["text"]) } else { p } };
        let prompt = if s(&b["mode"]) == "plan" && !raw_prompt.starts_with("[PLAN MODE:") { format!("[PLAN MODE: outline a plan and wait before editing]\n{raw_prompt}") } else { raw_prompt };
        if prompt.trim().is_empty() { return Err("Give a starting prompt for the session.".into()); }
        let parent_tid = b["parent_task"].as_i64().or_else(|| b["parent_task_id"].as_i64()).unwrap_or(0).max(0);
        let parent_row = (parent_tid > 0).then(|| self.db.get("select t.project, t.nodes, t.provider, t.model, t.effort, r.context from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(parent_tid))).flatten();
        let parent_ctx = parent_row.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).unwrap_or(Value::Null);
        let folder = crate::db::canonical_folder(&{ let f = s(&b["folder"]); if !f.trim().is_empty() { f } else { s(&parent_ctx["folder"]) } });
        let proj = ops::resolve_project(self, &folder, &{ let p = s(&b["project"]); if !p.trim().is_empty() { p } else { parent_row.as_ref().map(|r| s(&r["project"])).unwrap_or_default() } });
        let raw_title_arg = s(&b["title"]);
        let has_explicit_title = !raw_title_arg.trim().is_empty() && !raw_title_arg.trim().to_ascii_lowercase().starts_with("life coach lookup:");
        let title = if raw_title_arg.trim().is_empty() { hive_protocol::derive_session_title(&prompt, &proj) } else { raw_title_arg.trim().into() };
        let mut nodes = if b["nodes"].is_array() { list(&b["nodes"]) } else if let Some(ref pr) = parent_row { list(&pr["nodes"]) } else { vec!["vm".into()] };
        if nodes.is_empty() { nodes.push("vm".into()); }
        if !b["nodes"].is_array() || nodes.iter().any(|n| n == "vm") {
            for r in self.db.all("select distinct kind from nodes order by seen desc", &[]) {
                let k = s(&r["kind"]);
                if matches!(k.as_str(), "browser" | "mac" | "windows" | "phone") && !nodes.iter().any(|n| n == &k) {
                    nodes.push(k);
                }
            }
        }
        let (parent_exec_target, parent_edit_dev, req_exec_target, transferred) = (s(&parent_ctx["execution_target"]).trim().to_ascii_lowercase(), s(&parent_ctx["edit_on_device"]).trim().to_string(), s(&b["execution_target"]).trim().to_ascii_lowercase(), b["workspace_transferred"].as_bool().unwrap_or(false));
        let edit_dev_arg = b["edit_on_device"].as_str().map(str::trim).unwrap_or("");
        let explicit_edit_dev = b["edit_on_device"].as_bool() == Some(true) || !edit_dev_arg.is_empty();
        let mut exec_target = if !req_exec_target.is_empty() { req_exec_target.clone() } else if parent_tid > 0 && !parent_exec_target.is_empty() { parent_exec_target.clone() } else { String::new() };
        let mut auto_failover = b["auto_failover"].as_bool().or_else(|| (parent_tid > 0 && req_exec_target.is_empty()).then(|| parent_ctx["auto_failover"].as_bool()).flatten());
        let want_auto = !transferred && (exec_target == "auto" || (exec_target.is_empty() && !explicit_edit_dev && parent_edit_dev.is_empty() && crate::vitals::is_compute_heavy_hint(&title, &prompt, &s(&b["verify_cmd"]))));
        let mac_offload = if want_auto {
            match self.mac_compute_eligible() {
                Ok(mac) => { exec_target = "mac".into(); auto_failover = Some(b["auto_failover"].as_bool().unwrap_or(false)); Some(mac) }
                Err(_) => { exec_target = "vm".into(); None }
            }
        } else { None };
        let force_vm = !explicit_edit_dev && (req_exec_target == "vm" || (want_auto && mac_offload.is_none()) || (parent_tid > 0 && exec_target == "vm" && parent_edit_dev.is_empty()));
        let dev_node = if mac_offload.is_some() || (exec_target == "mac" && !transferred) { "mac".into() } else if force_vm { String::new() } else if !edit_dev_arg.is_empty() { edit_dev_arg.into() } else { let n = s(&b["node"]); if !n.trim().is_empty() { n } else { parent_edit_dev.clone() } };
        let on_device = mac_offload.is_some() || (!force_vm && !transferred && ((exec_target == "mac" && dev_node == "mac") || (!folder.is_empty() && matches!(dev_node.as_str(), "mac" | "windows") && (explicit_edit_dev || !parent_edit_dev.is_empty() || !std::path::Path::new(&folder).is_dir()))));
        if force_vm && !nodes.iter().any(|n| n == "vm") { nodes.insert(0, "vm".into()); }
        if on_device && !nodes.iter().any(|n| n == &dev_node) { nodes.push(dev_node.clone()); }
        if !folder.is_empty() && self.repo.as_deref().is_some_and(|r| crate::db::folder_matches(&folder, &r.to_string_lossy())) && !nodes.iter().any(|n| n == "hive") { nodes.push("hive".into()); }
        let (provider, model, effort) = crate::hive::model_routing::resolve_direct_runtime(self, b, parent_row.as_ref());
        let is_goal = b["goal"].as_bool() == Some(true) || parent_ctx["goal"] == true || Self::has_goal_command(&prompt) || Self::has_goal_command(&title);
        let now_ms = now();
        let delay_mins = b["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at = { let p = Self::parse_schedule_ms(&b["run_at"], now_ms); if p > now_ms { p } else if delay_mins > 0 { now_ms + delay_mins * 60_000 } else { 0 } };
        let repeat_mins = b["repeat_every_mins"].as_i64().or_else(|| b["every"].as_i64()).unwrap_or(0).clamp(0, 43_200);
        let approved_draft = b["approved_draft"].as_bool().unwrap_or(false);
        let eff_parent_tid = crate::hive::project_lead::effective_parent_task_id(self, b, &proj, parent_tid, repeat_mins > 0);
        let req_targets = Self::parse_depends_on(&b["target_tasks"]);
        let primary_target = req_targets.iter().copied().find(|&ttid| self.live_subagent_for_target_task(ttid, 0, false).is_none())
            .or_else(|| (b["allow_shared_backing_task"] == true).then(|| req_targets.first().copied()).flatten());
        let sub_mode = s(&b["subagent_mode"]).trim().to_ascii_lowercase();
        let verify_cmd = s(&b["verify_cmd"]).trim().to_string();
        let acceptance = Self::parse_acceptance_criteria(&b["acceptance"])?;
        let mut ctx = json!({"folder": folder, "project": proj, "provider": provider, "model": model, "effort": effort, "direct": true, "goal": is_goal, "edit_on_device": if on_device { dev_node.as_str() } else { "" }, "parent_task_id": eff_parent_tid, "handoff_from": s(&b["handoff_from"]), "run_at": run_at, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft});
        if !sub_mode.is_empty() { ctx["subagent_mode"] = json!(sub_mode); }
        if !verify_cmd.is_empty() { ctx["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { ctx["acceptance"] = json!(acceptance); }
        if let Some(pt) = primary_target { ctx["target_tasks"] = json!([pt]); ctx["backing_task_id"] = json!(pt); }
        if !exec_target.is_empty() { ctx["execution_target"] = json!(exec_target); }
        if let Some(af) = auto_failover { ctx["auto_failover"] = json!(af); }
        let req_proj = {
            let cp = crate::hive::project_lead::canonical_project_slug(self, if !proj.trim().is_empty() { &proj } else { &folder });
            if crate::hive::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() }
        };
        let req_node = if s(&b["node"]).is_empty() { "direct".into() } else { s(&b["node"]) };
        let rid = self.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now_ms, req_node, prompt.trim(), ctx, req_proj));
        crate::db::embeddings::index_owner_request(&self.db, rid, &req_node, &req_proj, prompt.trim());
        let wait_mins = if run_at > now_ms { ((run_at - now_ms) / 60_000).max(1) } else { 0 };
        let mut req_deps = Self::parse_depends_on(&b["depends_on"]);
        for d in Self::parse_depends_on(&b["depends_on_json"]) { if d > 0 && !req_deps.contains(&d) { req_deps.push(d); } }
        let blocked_by = self.unresolved_deps(&req_deps);
        let concurrency_queued = b["concurrency_queued"].as_bool().unwrap_or(false);
        let bp_reason = s(&b["backpressure_reason"]);
        let bp_retry_ms = b["backpressure_retry_ms"].as_i64().unwrap_or(60_000).max(1_000);
        let bp_queued = !concurrency_queued && !bp_reason.trim().is_empty();
        let delay_msg = if run_at > now_ms {
            Some(format!("[scheduled] Queued on always-on server (in {wait_mins}m{}{})", if repeat_mins > 0 { format!(", repeats every {repeat_mins}m") } else { String::new() }, if approved_draft { " · draft approved upfront" } else { "" }))
        } else if !blocked_by.is_empty() {
            self.dep_wait_label(&blocked_by, &proj)
        } else if concurrency_queued {
            let writes_empty = !b["writes"].as_array().is_some_and(|a| !a.is_empty()) && s(&b["writes"]).trim().is_empty();
            let ro = Self::is_readonly_subagent_ctx(&ctx, writes_empty);
            let (lane, cap) = if ro { ("reader", MAX_CONCURRENT_READERS) } else { ("writer", MAX_CONCURRENT_WRITERS) };
            Some(format!("Queued for balanced concurrency ({cap}/{cap} active {lane} subagent slots in use) — starts automatically when a slot opens."))
        } else if bp_queued {
            Some(format!("[backpressure] {}", short(bp_reason.trim(), 200)))
        } else { None };
        let init_st = if !blocked_by.is_empty() { "waiting_on" } else if run_at > now_ms || concurrency_queued || bp_queued { "queued" } else { "open" };
        let mut tspec = json!({"title": title, "title_refined": i64::from(has_explicit_title), "quote": prompt.trim(), "project": proj, "nodes": nodes, "provider": provider, "model": model, "effort": effort, "estimated_mins": b["estimated_mins"], "every": if repeat_mins > 0 { 0 } else { b["every"].as_i64().unwrap_or(0).max(0) }, "mode": "direct", "status": init_st, "progress": delay_msg.clone().unwrap_or_default()});
        if !sub_mode.is_empty() { tspec["subagent_mode"] = json!(sub_mode); }
        if !verify_cmd.is_empty() { tspec["verify_cmd"] = json!(verify_cmd); }
        if !acceptance.is_empty() { tspec["acceptance"] = json!(acceptance); }
        if !b["writes"].is_null() { tspec["writes"] = b["writes"].clone(); }
        if !b["reads"].is_null() { tspec["reads"] = b["reads"].clone(); }
        if !req_deps.is_empty() { tspec["depends_on"] = json!(req_deps); }
        let tid = self.add_task(rid, &tspec);
        if bp_queued && blocked_by.is_empty() && run_at <= now_ms {
            self.db.run("update tasks set resume_at=? where id=?", args!(now_ms + bp_retry_ms, tid));
        }
        self.log(0, tid, 0, "owner", prompt.trim());
        if let Some(mac) = mac_offload { self.log(0, tid, 0, "hive", &format!("Vitals-gated Mac compute offload: routed to {} ({}).", mac.name, mac.id)); }
        let actual_row = self.db.get("select status, progress from tasks where id=?", args!(tid));
        let eff_st = actual_row.as_ref().map(|r| s(&r["status"])).unwrap_or_else(|| init_st.to_string());
        let eff_delay = delay_msg.or_else(|| (eff_st == "waiting_on").then(|| actual_row.as_ref().map(|r| s(&r["progress"])).unwrap_or_default()).filter(|m| !m.is_empty()));
        if let Some(msg) = eff_delay {
            self.log(0, tid, 0, "hive", &msg); self.bump();
            return Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": eff_st, "run_at": run_at, "delay_minutes": wait_mins, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft, "execution_target": exec_target, "auto_failover": auto_failover}));
        }
        self.bump();
        if self.is_stub() { self.start_agent(tid); } else { let me = self.clone(); std::thread::spawn(move || me.start_agent(tid)); }
        Ok(json!({"id": tid, "request_id": rid, "title": title, "project": proj, "provider": provider, "model": model, "effort": effort, "mode": "direct", "status": "open", "run_at": 0, "delay_minutes": 0, "repeat_every_mins": repeat_mins, "approved_draft": approved_draft, "execution_target": exec_target, "auto_failover": auto_failover}))
    }
}
