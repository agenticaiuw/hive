//! HTTP MCP JSON-RPC handler (`mcp`) and `end_turn` recording.
use super::super::{end_schema, Hive};
use crate::{args, ops, tools};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub fn mcp(self: &Arc<Self>, token: &str, m: &Value) -> Result<Option<Value>, String> {
        let (agent, tok_epoch) = self.mcp.lock().unwrap().get(token).copied().ok_or("no such agent")?;
        if agent == 0 {
            return Err("Legacy orchestrator MCP endpoint has been removed.".into());
        }
        let cur_epoch = self.runner_epoch(agent);
        if tok_epoch != cur_epoch {
            return Err(format!("Fenced stale Hive worker for session agent #{agent}: runner epoch {tok_epoch} was superseded by {cur_epoch}. Stop immediately."));
        }
        if self.is_external_agent(agent) {
            return Err(format!("Fenced stale Hive worker for session agent #{agent}: session ownership moved to an external harness. Stop immediately."));
        }
        let task = self.db.get("select t.* from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent)).unwrap_or(json!({}));
        let tid = task["id"].as_i64().unwrap_or(0);
        let tools_fn = || {
            let mut t: Vec<Value> = self.tools_for(&self.task_kinds(&task)).iter().map(tools::for_mcp).collect();
            let mut es = end_schema();
            if let Some(p) = es["properties"].as_object_mut() {
                p.insert("status".into(), json!({"type":"string","enum":["done","waiting_for_owner","blocked","parked","waiting_for_subagents"],"description":"First-class turn outcome status (preferred over done:bool): 'done' (completed), 'waiting_for_owner' (active owner decision/input right now — never a passive parking lot), 'blocked' (blocked on prerequisite/external), 'parked' (deferred for later in idle with zero Waiting on you badge), or 'waiting_for_subagents' (Lead yielding cleanly while child subagents run)."}));
                p.insert("outcome".into(), json!({"type":"string","description":"If deliverables were already recorded in checklist task(s) via end_tasks, pass ONLY a <=12-word turn wrap-up here (NEVER repeat or copy a checklist task's answer into end_turn.outcome or end_turn.reply). Only put a full verified result here when closing a single-task session directly without separate checklist tasks (1-3 short scannable lines + visible screenshots/links above any <details>)."}));
                p.insert("reply".into(), json!({"type":"string","description":"Concise 1-line pointer or empty string — NEVER repeat answers already written in end_tasks.outcome or end_turn.outcome."}));
                p.insert("session_title".into(), json!({"type":"string","description":"Optional concise 2-4 word noun-phrase name for this Agent Session's role/workspace when unnamed — NEVER an imperative task sentence starting with Fix/Add/Explain/Switch."}));
                p.insert("task".into(), json!({"type":"integer","description":"Target task ID when pausing with status='waiting_for_owner'/'blocked' (or done=false) and options/fields/need in a multi-task session so the question attaches to the right task (never an unrelated checklist item)."}));
                p.insert("options".into(), json!({"type":"array","description":"Required 1-4 clickable options when pausing for owner approval/input: [{label, detail? (<=180 chars, 1-2 lines), recommended?, preference_key?, preference_value?}] (also put full proposal/plan in outcome)","items":{"type":"object"}}));
                p.insert("fields".into(), json!({"type":"array","description":"Optional structured multi-field review inputs (preferred for 2+ decisions/parameters): [{id, label, kind:'choice'|'text'|'toggle'|'confirm', options?, default?, placeholder?, hint?, required?}]","items":{"type":"object"}}));
                p.insert("influences".into(), json!({"type":"array","description":"Optional behavioral-delta disclosures ONLY when an injected rule or memory actually changed what you would have done [{kind:'rule'|'memory', id, title?, default_action, changed_to}]","items":{"type":"object"}}));
            }
            es["required"] = json!([]);
            es["additionalProperties"] = json!(true);
            t.push(json!({"name":"end_turn","description":"Say how your turn ended; call as your last action ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified (status='done' or done=true), when yielding cleanly while delegated subagents run (status='waiting_for_subagents'), or when pausing (status='waiting_for_owner'|'blocked' or done=false with concise 1-sentence why/need and structured options[]/fields[]).","inputSchema":es}));
            t
        };
        Ok(hive_protocol::mcp::answer(m, "", tools_fn, |name, a| {
            if name != "end_turn" { return self.run_tool(name, a, agent, tid); }
            let norm = match Self::normalize_end_payload_opts(a, true, true) {
                Ok(v) => v,
                Err(e) => return (false, e, vec![]),
            };
            let done_flag = norm["done"] == true;
            let status_str = s(&norm["status"]);
            if let Some(steer_banner) = self.consume_live_owner_steers(agent, tid) {
                return (
                    false,
                    format!("Cannot end turn yet — an urgent live owner message arrived mid-turn and must be addressed first.\n\n{steer_banner}"),
                    vec![],
                );
            }
            if let Some(infs) = norm["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::hive::catchup_view::record_influences(self, agent, tid, "end_turn", infs);
            }
            let st = s(&norm["session_title"]);
            if !st.trim().is_empty() && tid > 0 { ops::refine_initial_session_title(self, tid, &st); }
            let explicit_tid = norm["task"].as_i64().unwrap_or(0);
            let mut resolved_tid = explicit_tid;
            let mut already_paused = 0i64;
            let is_clarify_pause = !done_flag
                && status_str != "waiting_for_subagents"
                && status_str != "parked"
                && norm["is_error"] != true
                && (status_str == "waiting_for_owner"
                    || !s(&norm["need"]).trim().is_empty()
                    || norm["human_required"] == true
                    || norm["options"].as_array().is_some_and(|x| !x.is_empty())
                    || norm["fields"].as_array().is_some_and(|x| !x.is_empty()));
            let can_yield = self.can_lead_yield_to_subagents(agent, tid);
            if status_str == "waiting_for_subagents" && !can_yield {
                return (false, "Cannot yield with `status=\"waiting_for_subagents\"`: either no child subagent is actively running or un-delegated ready tasks/owner messages remain.".into(), vec![]);
            }
            if !is_clarify_pause && status_str != "parked" && (status_str == "waiting_for_subagents" || (can_yield && (done_flag || s(&norm["need"]).trim().is_empty()))) {
                let out_folder = if tid > 0 { self.task_folder(tid) } else { String::new() };
                let out_uploaded = self.auto_upload_outcome_images(&s(&norm["outcome"]), &out_folder);
                let reply_s = s(&norm["reply"]);
                self.yield_lead_for_subagents(agent, tid, &reply_s, &out_uploaded);
                let rec = json!({
                    "done": false, "status": "waiting_for_subagents", "handled_by_ask_owner": true,
                    "lead_yield_subagents": true, "task": tid, "reply": reply_s, "outcome": out_uploaded, "_from_mcp_end_turn": true
                });
                self.last.lock().unwrap().insert(agent, rec.to_string());
                return (true, "Yielded cleanly while child subagents are running. End your turn now.".into(), vec![]);
            }
            if is_clarify_pause {
                if let Some(arr) = norm["options"].as_array() {
                    for o in arr {
                        let lbl = o.as_str().unwrap_or_else(|| o["label"].as_str().unwrap_or(""));
                        if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, &s(&o["detail"])) {
                            return (false, err, vec![]);
                        }
                    }
                }
                if let Some(arr) = norm["fields"].as_array() {
                    if let Err(err) = Self::validate_field_option_details(arr) { return (false, err, vec![]); }
                }
                let tgt = if explicit_tid > 0 { explicit_tid } else { tid };
                if !self.is_subagent_task(agent, tgt) && (status_str != "blocked" || norm["options"].as_array().is_some_and(|x| !x.is_empty()) || norm["fields"].as_array().is_some_and(|x| !x.is_empty())) {
                    if let Err(err) = Self::validate_waiting_for_owner_not_parked(&s(&norm["why"]), &s(&norm["need"]), norm["options"].as_array().map(Vec::as_slice).unwrap_or(&[]), norm["fields"].as_array().map(Vec::as_slice).unwrap_or(&[])) { return (false, err, vec![]); }
                }
                if explicit_tid <= 0 {
                    if let Some(pid) = self.recently_paused_checklist_in_turn(agent) {
                        already_paused = pid;
                    } else {
                        match self.resolve_clarify_target_task(agent, tid, 0) {
                            Ok(t) => resolved_tid = t,
                            Err(e) => return (false, e, vec![]),
                        }
                    }
                } else {
                    match self.resolve_clarify_target_task(agent, tid, explicit_tid) {
                        Ok(t) => resolved_tid = t,
                        Err(e) => return (false, e, vec![]),
                    }
                }
            }
            let out_tid = if resolved_tid > 0 { resolved_tid } else { tid };
            let out_folder = if out_tid > 0 { self.task_folder(out_tid) } else { String::new() };
            let out_uploaded = self.auto_upload_outcome_images(&s(&norm["outcome"]), &out_folder);
            let mut rec = json!({
                "done": done_flag, "status": status_str, "reply": s(&norm["reply"]), "outcome": out_uploaded,
                "outcome_html": s(&norm["outcome_html"]), "outcome_diff": s(&norm["outcome_diff"]),
                "setting_controls": norm["setting_controls"], "influences": norm["influences"],
                "why": s(&norm["why"]), "need": s(&norm["need"]), "options": norm["options"],
                "fields": norm["fields"], "human_required": norm["human_required"], "_from_mcp_end_turn": true
            });
            if resolved_tid > 0 { rec["task"] = json!(resolved_tid); }
            if already_paused > 0 { rec["already_paused_checklist"] = json!(already_paused); }
            self.last.lock().unwrap().insert(agent, rec.to_string());
            (true, "Recorded. End your turn now.".into(), vec![])
        }))
    }
}
