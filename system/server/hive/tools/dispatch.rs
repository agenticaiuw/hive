//! Core tool dispatcher routing built-in meta-tools and falling through to node tools.
use super::super::{list, Hive};
use crate::{args, db::now, ops::{self, Actor}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(in crate::hive) fn tool_dispatch(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let actor = if agent == 0 && task == 0 { Actor::orchestrator() } else { Actor::worker(agent, task) };
        let is_meta_tool = matches!(name, "add_tasks" | "start_tasks" | "end_tasks" | "end_turn" | "ask_owner" | "report_progress" | "get_rules" | "add_rule" | "rule" | "memory" | "objects" | "history" | "handoff" | "request_help" | "lock" | "ui" | "rename_session" | "set_project_workspace" | "inspect" | "launch_agent");
        if !is_meta_tool && agent > 0 && task > 0 {
            if let Some(preview) = self.current_evidence(agent).needs_add_task {
                return Err(format!("Hive task tracker: call `add_tasks` FIRST to record the owner's latest request (\"{preview}\") in this session's Tasks ledger before running `{name}`."));
            }
        }
        match name {
            "ask_owner" => {
                let target_tid = self.resolve_clarify_target_task(agent, task, a["task"].as_i64().unwrap_or(0))?;
                if self.db.get("select status from tasks where id=?", args!(target_tid)).is_some_and(|r| s(&r["status"]) == "done") {
                    return Err(Self::done_immutable_err(target_tid));
                }
                if let Some(apr) = self.turn_decided_approval(agent, target_tid) { return Err(Self::approval_decision_directive(&apr)); }
                if ops::has_pending_approval(self, agent, target_tid) { return Err("A floating approval popup is already active for this session — do NOT create a duplicate Workspace choice card. Stop your turn and wait for the owner to respond in the floating window.".into()); }
                let (q, grounded) = (s(&a["question"]).trim().to_string(), s(&a["grounded_in"]).trim().to_string());
                if q.is_empty() || grounded.is_empty() { return Err("Give non-empty `question` and `grounded_in`.".into()); }
                if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&q) { return Err(format!("`ask_owner.question` rejected: {err}")); }
                if self.is_subagent_task(agent, target_tid) {
                    let payload = json!({"done": false, "task": target_tid, "handled_by_ask_owner": true, "needs_kind": "parent", "reply": q, "why": grounded, "need": q, "human_required": false});
                    self.last.lock().unwrap().insert(agent, payload.to_string());
                    self.finish(agent, target_tid, &payload);
                    if target_tid != task && agent > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent)); self.bump(); }
                    return Ok(json!("Routed your question to your parent lead agent (subagents report strictly to their lead agent, never directly to the human owner). Stop now and wait for your lead agent's reply."));
                }
                self.check_browser_autonomy_before_punt(agent, target_tid, &format!("{grounded} {q}"))?;
                self.prepare_pause_outcome(target_tid, "", &grounded, &q, false)?;
                let fields = ops::normalize_clarify_fields(&a["fields"])?;
                Self::validate_field_option_details(&fields)?;
                let opts = if !fields.is_empty() && a["options"].as_array().is_none_or(Vec::is_empty) {
                    vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
                } else { Self::normalize_ask_options(&a["options"])? };
                for o in &opts {
                    if let Some(err) = hive_rules::verifiers::check_unexplained_internal_ids(&s(&o["label"])) { return Err(format!("`ask_owner` option label rejected: {err}")); }
                }
                Self::validate_waiting_for_owner_not_parked(&grounded, &q, &opts, &fields)?;
                self.with_evidence_mut(agent, |ev| {
                    ev.needs_add_task = None;
                    if ev.last_failed.as_deref().is_some_and(Self::is_task_tracker_error) { ev.last_failed = None; }
                });
                let payload = json!({"done": false, "task": target_tid, "handled_by_ask_owner": true, "reply": q, "why": grounded, "need": q, "options": opts, "fields": fields, "human_required": true});
                self.last.lock().unwrap().insert(agent, payload.to_string());
                self.finish(agent, target_tid, &payload);
                if target_tid != task && agent > 0 { self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent)); self.bump(); }
                if !fields.is_empty() && !ops::has_pending_approval(self, agent, target_tid) { ops::save_clarification_with_fields(self, target_tid, &grounded, &q, &payload["options"], &payload["fields"]); self.bump(); }
                return Ok(json!(format!("Paused and presented options to the owner on task #{target_tid}. Stop now and wait for their choice.")));
            }
            "inspect" => {
                let kind = s(&a["kind"]);
                if !actor.is_control_plane() && kind != "vitals" {
                    return Err("Only the orchestrator agent can call inspect (workers may call inspect(kind=\"vitals\"), history, or request_help).".into());
                }
                return ops::inspect(self, &kind, a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                    .map(|v| json!(self.annotate_inspect_coordinator(v).to_string()));
            }
            "browser_devices" => {
                if check_node { self.require_node(task, "browser")?; }
                return Ok(json!(serde_json::to_string(&self.db.all("select id, coalesce(display_name,name) as name, seen from nodes where kind='browser' order by seen desc", &[])).unwrap()));
            }
            "spawn_subagent" => {
                if task <= 0 { return Err("spawn_subagent requires an active parent task.".into()); }
                let target_tasks = { let t = Self::parse_depends_on(&a["target_tasks"]); if !t.is_empty() { t } else { Self::parse_depends_on(&a["target_task_id"]) } };
                if target_tasks.len() > 1 { return Err(format!("Each subagent binds 1:1 to a single target task (got {} IDs: {:?}). Spawn parallel subagents (one per task) with a single `target_tasks: [task_id]` each.", target_tasks.len(), target_tasks)); }
                if let Some(&ttid) = target_tasks.first() {
                    if let Some(live) = self.live_subagent_for_target_task(ttid, 0, false) { return Err(format!("Target task #{ttid} already has a live running subagent (#{} \"{}\"). Wait for it, steer it via `handoff`, or drop it before spawning another.", live["id"], short(&s(&live["title"]), 60))); }
                }
                self.check_spawn_subagent_discipline(task, a)?;
                return self.spawn_subagent_exec(agent, task, a, &target_tasks);
            }
            "launch_agent" => return self.launch_agent_tool(a, task).map(|m| json!(m)),
            "schedule_task" => return self.schedule_task_tool(a, task).map(|m| json!(m)),
            "handoff" => {
                let act = s(&a["action"]).trim().to_string();
                if act == "list" {
                    let mut rows = ops::list_sessions_for(self, task, agent);
                    self.annotate_session_coordinators(&mut rows);
                    self.enrich_handoff_list(&mut rows);
                    return Ok(json!(serde_json::to_string(&rows).unwrap_or_default()));
                }
                let to_tid = a["task"].as_i64().ok_or("give the task id")?;
                if act == "reconfigure" { return super::super::model_routing::reconfigure_subagent(self, to_tid, a).map(|r| json!(r.to_string())); }
                if act == "resume" { return self.handoff_resume_subagent(actor, to_tid, a).map(|r| json!(r.to_string())); }
                if act == "drop" { return self.handoff_drop_subagent(actor, to_tid).map(|r| json!(r.to_string())); }
                let res = ops::handoff(self, actor, to_tid, &s(&a["kind"]), &s(&a["text"])).map(|m| json!(m))?;
                if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { self.db.run("update tasks set estimated_mins=? where id=?", args!(em.clamp(1, 10_080), to_tid)); }
                return Ok(res);
            }
            "ui" => return self.run_ui_tool(a).map(|out| json!(out)),
            "rename_session" => {
                let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(task);
                return ops::rename_task_session(self, target_tid, &s(&a["title"]), &s(&a["reason"])).map(|v| json!(v.to_string()));
            }
            "set_project_workspace" => {
                let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(task);
                return ops::attach_task_workspace(self, target_tid, &s(&a["path"]), &s(&a["title"]), &s(&a["slug"]), &s(&a["node"]), &s(&a["summary"])).map(|v| json!(v.to_string()));
            }
            "request_help" => {
                let k = s(&a["kind"]).trim().to_string();
                let node_or_target = if matches!(k.as_str(), "rescue" | "approval") { format!("{}|{}", s(&a["target_app"]), s(&a["target_url"])) } else { s(&a["node"]) };
                let msg = ops::request_help_with_preview(self, actor, &k, &s(&a["text"]), &node_or_target, &s(&a["preview"]), &s(&a["preview_html"]))?;
                if matches!(k.as_str(), "rescue" | "approval") {
                    if let Some(apr_id) = msg.split("[approval=").nth(1).and_then(|r| r.split(']').next()) { self.record_created_approval(agent, apr_id); }
                }
                return Ok(json!(msg));
            }
            "report_progress" => {
                let st = s(&a["session_title"]);
                if !st.trim().is_empty() && task > 0 { ops::refine_initial_session_title(self, task, &st); }
                let mut msg = crate::hive::outcome_live::handle_worker_report_progress(self, actor, a)?;
                if task > 0 && !self.is_stub() {
                    let ev = self.current_evidence(agent);
                    let (ever_edited, edited, base_ref) = (ev.ever_edited, ev.edited, ev.base_head.unwrap_or_else(|| "HEAD".into()));
                    if ever_edited || edited {
                        if let Some(trow) = self.db.get("select * from tasks where id=?", args!(task)) {
                            let cwd = self.cwd(&trow);
                            if cwd.join(".git").exists() {
                                let scope: Vec<String> = ev.edited_files.iter().map(|p| std::path::Path::new(p).strip_prefix(&cwd).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())).collect();
                                let bloat = if !scope.is_empty() { hive_rules::bloat_report_scoped(&cwd.to_string_lossy(), &base_ref, &[], &scope) }
                                    else if self.is_subagent_task(agent, task) { None }
                                    else { hive_rules::bloat_report_from(&cwd.to_string_lossy(), &base_ref, &[]) };
                                if let Some(bloat) = bloat { msg.push_str(&format!("\n[Milestone diff-growth notice (0 tokens): {}]", short(&bloat, 260))); }
                            }
                        }
                    }
                }
                return Ok(json!(msg));
            }
            "add_tasks" => return self.handle_add_tasks_tool(a, agent, task),
            "start_tasks" => return crate::hive::catchup_view::start_tasks_batch(self, a).map(|mut v| { self.attach_bug_classes_to_start_tasks(agent, task, &mut v); json!(v.to_string()) }),
            "end_tasks" => return self.handle_end_tasks_tool(a, agent, task),
            "get_rules" => return self.handle_get_rules_tool(a, task),
            "history" => return Ok(json!(serde_json::to_string(&self.history(&s(&a["query"]), &s(&a["project"]), a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX), 10)).unwrap())),
            "memory" => { let mut m = a.clone(); if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); } return ops::memory(self, &m).map(|v| json!(v.to_string())); }
            "objects" => { let mut m = a.clone(); if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); } return self.run_objects_tool(&m).map(|v| json!(v)); }
            "type_password" => return self.handle_type_password_tool(a, agent, task, check_node),
            "lock" => return self.lock_files(&list(&a["files"]), agent),
            "reinstall" => { self.require_node(task, "hive")?; return ops::reinstall(self, actor, a["pull"].as_bool().unwrap_or(false)).map(|r| json!(r.message)); }
            "add_rule" => return self.handle_add_rule_tool(a, task),
            "page_code" => {
                if check_node { self.require_node(task, "browser")?; }
                return ops::set_page_code(self, a["rule"].as_i64().unwrap_or(0), &s(&a["css"]), &s(&a["js"])).map(|m| json!(m));
            }
            _ => {}
        }
        self.dispatch_node_tool(name, a, agent, task, check_node, actor)
    }
}
