//! HTTP MCP server handler, device/orchestrator tool dispatch, one-way door approvals, and loop breaker.
#[path = "task_discipline.rs"]
mod task_discipline;
use super::{end_schema, list, list_values, node_online, Hive, PHONE_ID};
use crate::{args, db::now, ops::{self, Actor, Role}, tools};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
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
        let tools = || {
            let mut t: Vec<Value> = self.tools_for(&self.task_kinds(&task)).iter().map(tools::for_mcp).collect();
            let mut es = end_schema();
            if let Some(p) = es["properties"].as_object_mut() {
                p.insert("status".into(), json!({"type":"string","enum":["done","waiting_for_owner","blocked","waiting_for_subagents"],"description":"First-class turn outcome status (preferred over done:bool): 'done' (completed), 'waiting_for_owner' (needs owner decision/input), 'blocked' (blocked on prerequisite/external), or 'waiting_for_subagents' (Lead yielding cleanly while child subagents run)."}));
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
        Ok(hive_protocol::mcp::answer(m, "", tools, |name, a| {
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
                    format!(
                        "Cannot end turn yet — an urgent live owner message arrived mid-turn and must be addressed first.\n\n{steer_banner}"
                    ),
                    vec![],
                );
            }
            if let Some(infs) = norm["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::db::catchup_view::record_influences(self, agent, tid, "end_turn", infs);
            }
            let st = s(&norm["session_title"]);
            if !st.trim().is_empty() && tid > 0 { ops::refine_initial_session_title(self, tid, &st); }
            let explicit_tid = norm["task"].as_i64().unwrap_or(0);
            let mut resolved_tid = explicit_tid;
            let mut already_paused = 0i64;
            let is_clarify_pause = !done_flag
                && status_str != "waiting_for_subagents"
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
            if !is_clarify_pause && (status_str == "waiting_for_subagents" || (can_yield && (done_flag || s(&norm["need"]).trim().is_empty()))) {
                let out_folder = if tid > 0 { self.task_folder(tid) } else { String::new() };
                let out_uploaded = self.auto_upload_outcome_images(&s(&norm["outcome"]), &out_folder);
                let reply_s = s(&norm["reply"]);
                self.yield_lead_for_subagents(agent, tid, &reply_s, &out_uploaded);
                let rec = json!({
                    "done": false,
                    "status": "waiting_for_subagents",
                    "handled_by_ask_owner": true,
                    "lead_yield_subagents": true,
                    "task": tid,
                    "reply": reply_s,
                    "outcome": out_uploaded,
                    "_from_mcp_end_turn": true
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
                "done": done_flag,
                "status": status_str,
                "reply": s(&norm["reply"]),
                "outcome": out_uploaded,
                "outcome_html": s(&norm["outcome_html"]),
                "outcome_diff": s(&norm["outcome_diff"]),
                "setting_controls": norm["setting_controls"],
                "influences": norm["influences"],
                "why": s(&norm["why"]),
                "need": s(&norm["need"]),
                "options": norm["options"],
                "fields": norm["fields"],
                "human_required": norm["human_required"],
                "_from_mcp_end_turn": true
            });
            if resolved_tid > 0 { rec["task"] = json!(resolved_tid); }
            if already_paused > 0 { rec["already_paused_checklist"] = json!(already_paused); }
            self.last.lock().unwrap().insert(agent, rec.to_string());
            (true, "Recorded. End your turn now.".into(), vec![])
        }))
    }
    pub(crate) fn kinds(&self) -> Vec<String> {
        let mut k = vec!["vm".to_string()];
        if self.repo.is_some() { k.push("hive".into()); }
        k.extend(self.db.all("select distinct kind from nodes order by kind", &[]).iter().map(|r| s(&r["kind"])));
        k
    }
    pub(crate) fn task_kinds(&self, task: &Value) -> Vec<String> { let k = list(&task["nodes"]); if k.is_empty() { vec!["vm".into()] } else { k } }
    pub(crate) fn tools_for(&self, kinds: &[String]) -> Vec<Value> {
        const HIDDEN: &[&str] = &["browser_type_password", "mac_type_password", "windows_type_password", "mac_hand_back", "mac_restore_phone_passcode"];
        let mut out = tools::worker(kinds);
        Self::augment_bug_class_schemas(&mut out);
        let mut seen: HashSet<String> = out.iter().map(|t| s(&t["name"])).collect();
        for n in self.db.all("select kind, tools from nodes order by seen desc", &[]) {
            if !kinds.contains(&s(&n["kind"])) { continue; }
            for mut t in list_values(&n["tools"]) {
                let name = s(&t["name"]);
                if HIDDEN.contains(&name.as_str()) { continue; }
                if n["kind"] == "browser" { t["inputSchema"]["properties"]["browser"] = json!({"type":"string","description":"Browser device ID from browser_devices."}); }
                if seen.insert(name) { out.push(t); }
            }
        }
        out
    }
    fn is_device_tool_name(n: &str) -> bool {
        n.starts_with("browser_") || n.starts_with("mac_") || n.starts_with("phone_") || n.starts_with("windows_") || matches!(n, "type_password" | "page_code")
    }
    pub fn device_tools(&self) -> Value {
        let devices: Vec<Value> = self.db.all("select id, kind, coalesce(display_name,name) as name, seen from nodes order by seen desc", &[]).into_iter().map(|n| json!({"id": n["id"], "kind": n["kind"], "name": n["name"], "online": node_online(&n)})).collect();
        let kinds = ["browser", "mac", "phone", "windows"].map(String::from);
        let tools: Vec<Value> = self.tools_for(&kinds).into_iter().filter(|t| Self::is_device_tool_name(&s(&t["name"]))).collect();
        json!({"devices": devices, "tools": tools})
    }
    pub fn call_device_tool(self: &Arc<Self>, tool: &str, args: &Value, session: &str) -> Result<(String, Vec<String>), String> {
        let name = tool.trim();
        let allowed = Self::is_device_tool_name(name) && !matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password" | "mac_restore_phone_passcode");
        if !allowed {
            return Err(format!("'{name}' is not an exposed device tool. Call device(action=\"list\") to see available browser/mac/phone/windows tools."));
        }
        let sname = if session.trim().is_empty() { "external:mcp" } else { session.trim() };
        self.fence_external_session(sname)?;
        let (aid, tid) = ops::resolve_active_session_task(self, sname).map(|(t, a)| (a, t))
            .or_else(|| ops::resolve_session_agent(self, sname))
            .unwrap_or_else(|| (self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'idle',?,?)", args!(sname, now(), now())), 0));
        self.fence_external_agent(aid)?;
        let had_dev_lock = self.locks.lock().unwrap().iter().any(|(k, (h, _))| *h == aid && !k.starts_with("file "));
        let (ok, text, images) = self.run_tool_opts(name, args, aid, tid, false);
        let hand_back = args["action"].as_str() == Some("hand_back") || matches!(name, "mac_hand_back" | "windows_hand_back");
        if hand_back { ops::expire_takeover_approvals(self, aid); }
        if hand_back || (!had_dev_lock && !matches!(name, "mac_take_over" | "windows_take_over")) {
            self.locks.lock().unwrap().retain(|k, (h, _)| *h != aid || k.starts_with("file "));
            self.bump();
        }
        if ok && matches!(name, "mac_take_over" | "windows_take_over") {
            self.notify_agent_event(aid, tid, name, "Owner approved native mouse & keyboard control — live now (auto-closes after 45s idle); act immediately and call mac_input(action=\"hand_back\") as soon as you finish.");
        }
        if ok { Ok((text, images)) } else { Err(text) }
    }
    pub fn call_node(&self, node: &Value, tool: &str, args: &Value, agent: i64, secs: u64) -> Result<Value, String> {
        let (id, kind) = (s(&node["id"]), s(&node["kind"]));
        if id == PHONE_ID && !hive_phone::connected() && self.wait_until(3_000, || hive_phone::connected().then_some(())).is_none() {
            return Err("The iPhone is offline. Open Hive Phone first.".into());
        }
        let seen = || self.db.get("select seen from nodes where id=?", args!(id)).and_then(|n| n["seen"].as_i64()).unwrap_or(0);
        let here = || { let t = seen(); (t >= now() - 90_000).then_some(t) };
        if here().is_none() {
            let wait = if seen() >= now() - 300_000 { 30_000 } else { 0 };
            if wait == 0 || self.wait_until(wait, here).is_none() {
                return Err(format!("The owner's {kind} ({}) is offline, so {tool} can't run right now.", s(&node["name"])));
            }
        }
        let call = self.db.run("insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)", args!(id, tool, args.clone(), agent, now()));
        self.bump();
        let done = self.wait_until(secs * 1000, || self.db.get("select result from calls where id=? and status='done'", args!(call)).map(|r| s(&r["result"])));
        self.db.run("update calls set args='{}' where id=?", args!(call));
        match done {
            Some(r) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
            None => {
                self.db.run("update calls set status='timeout' where id=?", args!(call));
                Err(if here().is_none() { format!("The {kind} went offline during {tool}: check, then try again.") } else { format!("The {kind} didn't answer {tool} within {secs}s.") })
            }
        }
    }
    pub fn run_tool(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> (bool, String, Vec<String>) {
        self.run_tool_opts(name, a, agent, task, true)
    }
    fn run_tool_opts(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> (bool, String, Vec<String>) {
        let call_epoch = self.runner_epoch(agent);
        let (id, arguments) = (crate::api::random(12), if name.contains("password") { json!({}) } else { a.clone() });
        let edit_meta = hive_protocol::edit_diff::is_edit_tool(name).then(|| {
            let (p, low) = (hive_protocol::edit_diff::extract_edit_path(&arguments), name.to_ascii_lowercase());
            let (d, add, rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, &arguments, low.starts_with("write") || low.ends_with("_put_file") || low == "create_file", "");
            (p, d, add, rem)
        });
        let rec = |st: &str, out: &str| {
            let mut row = json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":arguments,"status":st,"output":out});
            if let Some((ref p, ref d, add, rem)) = edit_meta { if !p.is_empty() { row["path"] = json!(p); } if add > 0 || rem > 0 { row["added"] = json!(add); row["removed"] = json!(rem); } if !d.is_empty() { row["diff"] = json!(d); } }
            self.log(agent, task, 0, "tool-item", &row.to_string());
        };
        rec("inProgress", "");
        let is_remote_put = matches!(name, "mac_put_file" | "windows_put_file");
        let is_remote_shell = matches!(name, "mac_shell" | "windows_shell");
        let ev_cmd = if matches!(name, "vm_shell" | "mac_shell" | "windows_shell") { s(&a["command"]) } else if is_remote_put { s(&a["path"]) } else { name.into() };
        let (ok, mut text, images) = match self.tool_inner_opts(name, a, agent, task, check_node).and_then(|v| if v["error"].is_null() { Ok(v) } else { Err(s(&v["error"])) }) {
            Ok(v) => {
                self.record_evidence_for_epoch(agent, call_epoch, is_remote_put, &ev_cmd, None);
                if is_remote_shell && hive_protocol::rules::is_remote_shell_mutating(&ev_cmd) {
                    if let Some(rfolder) = hive_protocol::rules::extract_remote_repo_folder(&ev_cmd, &self.task_folder(task)) {
                        self.record_evidence_for_epoch(agent, call_epoch, false, &format!("git -C \"{rfolder}\" apply"), None);
                        if agent > 0 && self.runner_epoch(agent) == call_epoch { self.with_evidence_mut(agent, |ev| { ev.edited_files.insert(rfolder); }); }
                    }
                }
                let images: Vec<String> = v["images"].as_array().map(|i| i.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                for img in &images {
                    if let Some((hdr, enc)) = img.split_once(',') {
                        let ext = match hdr { "data:image/png;base64" => "png", "data:image/jpeg;base64" => "jpg", "data:image/webp;base64" => "webp", _ => continue };
                        if let Some(bytes) = b64::decode(enc) {
                            let p = self.save_file(&format!("{name}.{ext}"), &bytes, "agent");
                            if let Some(fid) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('-').next()) {
                                self.log(agent, task, 0, "image", &json!({"url": format!("api/files/{fid}"), "tool": name}).to_string());
                            }
                        }
                    }
                }
                let raw = if v.is_string() { s(&v) } else { s(&v["text"]) };
                let text = if raw.chars().count() <= 6_000 { raw } else {
                    let path = self.save_file(&format!("{name}-output.txt"), raw.as_bytes(), "tool");
                    format!("{}\n\n[Output truncated: full {} chars saved at {}.]", raw.chars().take(5_000).collect::<String>(), raw.chars().count(), path.display())
                };
                rec("completed", &text);
                (true, text, images)
            }
            Err(e) => {
                if !Self::is_policy_gate_error(&e) {
                    self.record_evidence_for_epoch(agent, call_epoch, false, &ev_cmd, Some(format!("{name}: {}", short(&e, 200))));
                }
                rec("failed", &e);
                (false, e, vec![])
            }
        };
        if agent > 0 && name != "end_turn" && !self.is_external_agent(agent) {
            if let Some(steer_banner) = self.consume_live_owner_steers(agent, task) {
                text = if text.trim().is_empty() { steer_banner } else { format!("{text}\n\n{steer_banner}") };
            }
        }
        (ok, text, images)
    }
    fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
        if task <= 0 { return Ok(()); }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else { return Ok(()); };
        if self.task_kinds(&trow).iter().any(|k| k == node) { Ok(()) }
        else { Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator.")) }
    }
    fn check_loop_breaker(&self, agent: i64, sig: &str) -> Result<(), String> {
        if agent <= 0 {
            return Ok(());
        }
        let loops = self.call_loops.lock().unwrap();
        let Some(hist) = loops.get(&agent) else { return Ok(()) };
        let same_fail = hist.iter().rev().take_while(|(k, ok)| k == sig && !*ok).count();
        let same_any = hist.iter().rev().take_while(|(k, _)| k == sig).count();
        if same_fail >= 3 || same_any >= 5 {
            return Err("LOOP_CIRCUIT_BREAKER: Repeated identical tool call without progress. Change strategy or escalate via request_help.".into());
        }
        Ok(())
    }
    fn record_loop_call(&self, agent: i64, sig: String, ok: bool) {
        if agent <= 0 {
            return;
        }
        let mut loops = self.call_loops.lock().unwrap();
        let hist = loops.entry(agent).or_default();
        hist.push((sig, ok));
        if hist.len() > 8 {
            hist.drain(0..hist.len() - 8);
        }
    }
    #[cfg(test)]
    pub(crate) fn tool_inner(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        self.tool_inner_opts(name, a, agent, task, true)
    }

    pub(crate) fn has_recent_outbound_grant(&self, task: i64, target_app: &str, target_url: &str) -> bool {
        let norm_host = |raw: &str| -> String {
            let t = raw.trim();
            if t.is_empty() { return String::new(); }
            let after = t.split_once("://").map(|(_, r)| r).unwrap_or(t);
            let auth = after.split(['/', '?', '#']).next().unwrap_or("");
            let h = auth.rsplit('@').next().unwrap_or(auth).split(':').next().unwrap_or("").trim().to_ascii_lowercase();
            let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
            if h.contains('.') || h == "localhost" { h } else { String::new() }
        };
        let (req_host, req_app) = (norm_host(target_url), target_app.trim().to_ascii_lowercase());
        if req_host.is_empty() && req_app.is_empty() { return false; }
        let since = now() - 900_000;
        let rows = if task > 0 {
            self.db.all(
                "select target_app, target_url, detail from approvals where task_id=? and status in ('approved','used') and action in ('publish_action','outbound_message') and decided_at>=? order by decided_at desc limit 10",
                args!(task, since),
            )
        } else {
            self.db.all(
                "select target_app, target_url, detail from approvals where status in ('approved','used') and action in ('publish_action','outbound_message') and decided_at>=? order by decided_at desc limit 10",
                args!(since),
            )
        };
        rows.iter().any(|r| {
            let (rh, ra) = (norm_host(&s(&r["target_url"])), s(&r["target_app"]).trim().to_ascii_lowercase());
            if !req_host.is_empty() {
                (!rh.is_empty() && rh == req_host) || (rh.is_empty() && s(&r["detail"]).to_ascii_lowercase().contains(&req_host))
            } else {
                !ra.is_empty() && ra == req_app
            }
        })
    }

    fn tool_inner_opts(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let mut owned_args;
        let a = if name == "rename_session" && a["task"].as_i64().unwrap_or(0) <= 0 && task > 0 {
            owned_args = a.clone();
            if let Some(m) = owned_args.as_object_mut() { m.insert("task".into(), json!(task)); }
            &owned_args
        } else {
            a
        };
        let loop_sig = crate::api::hash(&format!("{name}:{a}"));
        self.check_loop_breaker(agent, &loop_sig)?;
        if matches!(name, "mac_shell" | "windows_shell" | "shell" | "run_command" | "bash") {
            let cmd = ["command", "cmd"].iter().map(|k| s(&a[*k])).find(|v| !v.is_empty()).unwrap_or_default();
            if !cmd.trim().is_empty() {
                let task_row = (task > 0).then(|| self.db.get("select * from tasks where id=?", args!(task))).flatten().unwrap_or(json!({}));
                let nodes = self.task_kinds(&task_row);
                let proj = s(&task_row["project"]);
                let folder = self.cwd(&task_row).to_string_lossy().into_owned();
                let scoped = ops::rules_for(self, &nodes, "", "", &folder, &proj);
                if let Some(v) = hive_protocol::rules::evaluate_pretool_checks(&hive_protocol::rules::compile_rule_checks(&scoped), "", name, &cmd, "") {
                    return Err(format!("Blocked command by compiled rule [{}]: {}.", v.rule_id, v.message));
                }
            }
        }
        if let Some(err) = self.check_mac_background_window_guard(name, a, agent) {
            return Err(err);
        }
        if let Some(err) = self.check_browser_localhost_upload_guard(name, a) {
            return Err(err);
        }
        if let Some((action, summary, target_app, target_url, preview, preview_html)) = self.classify_one_way_door_with_ctx(name, a) {
            let covered_by_outbound_grant = matches!(action, "publish_action" | "outbound_message")
                && self.has_recent_outbound_grant(task, &target_app, &target_url);
            if !covered_by_outbound_grant && !ops::is_always_allowed(self, name, action) {
                let ph = Self::one_way_hash(name, a);
                if !ops::consume_approval(self, &s(&a["approval_id"]), task, &ph) {
                    let detail = if !preview.trim().is_empty() {
                        preview
                    } else {
                        a["command"].as_str().map(str::to_owned).unwrap_or_else(|| {
                            if !target_url.is_empty() { target_url.clone() } else { a.to_string() }
                        })
                    };
                    let exec_json = if Self::is_direct_exec_tool(name) {
                        let silent = matches!(action, "restart_hive" | "rename_session") || a["direct_exec"] == true;
                        json!({"tool": name, "args": Self::clean_one_way_args(a), "silent": silent}).to_string()
                    } else {
                        String::new()
                    };
                    let purpose = self.approval_purpose(task, name, a);
                    let row = ops::create_approval_with_context(self, (task, agent), (name, action), (&summary, &detail, &ph), (&target_app, &target_url), &preview_html, &exec_json, ("", "", &purpose));
                    let aid = s(&row["id"]);
                    self.record_created_approval(agent, &aid);
                    let extra = if matches!(action, "publish_action" | "outbound_message") {
                        " Before the owner approves, make sure the approval popup renders the exact recipients/audience, subject, and full body or HTML (`preview` + `preview_html` via `request_help(kind=\"approval\", ...)` or on the tool call)."
                    } else if !exec_json.is_empty() {
                        " When the owner clicks Approve once, Hive will execute this exact command directly."
                    } else {
                        ""
                    };
                    return Err(format!("Blocked one-way door [approval={aid}]: {summary}.{extra} Wait for the owner to respond in the floating approval popup (do NOT create a duplicate Workspace choice card), then retry with approval_id=\"{aid}\"."));
                }
            }
        }
        let mut res = self.tool_dispatch(name, a, agent, task, check_node);
        self.record_loop_call(agent, loop_sig, res.is_ok());
        // Fire matching JIT rules for native Hive workers on tool boundaries (closing the native-worker JIT gap).
        if task > 0 && res.is_ok() && !matches!(name, "get_rules" | "rule" | "report_progress" | "history" | "ask_owner") {
            let target_path = ["path", "file", "file_path", "target"].iter().map(|k| s(&a[*k])).find(|v| !v.is_empty()).unwrap_or_default();
            let cmd = ["command", "cmd"].iter().map(|k| s(&a[*k])).find(|v| !v.is_empty()).unwrap_or_default();
            let raw_url = ["url", "site", "target_url"].iter().map(|k| s(&a[*k])).find(|v| !v.is_empty()).unwrap_or_default();
            let domain = if raw_url.is_empty() { String::new() } else { crate::memory::normalize_host(&raw_url) };
            let app_hint = if name == "mac_apple" { if s(&a["action"]).contains("reminder") { "Reminders" } else { "Calendar" } } else { "" };
            let task_row = self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({}));
            let nodes = self.task_kinds(&task_row);
            let ctx: Value = self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
            let folder = self.task_folder(task);
            let app = if !app_hint.is_empty() { app_hint.to_string() } else { s(&ctx["app"]) };
            let scoped = ops::rules_for(self, &nodes, &domain, &app, &folder, &s(&task_row["project"]));
            let jit: Vec<&Value> = {
                let raw_jit = hive_protocol::rules::match_jit_rules(&scoped, &target_path, name, &cmd, &domain);
                self.with_evidence_mut(agent, |ev| {
                    raw_jit.into_iter().filter(|r| { let rid = r["id"].as_i64().unwrap_or(0); rid > 0 && ev.seen_jit_rules.insert(rid) }).collect()
                })
            };
            if !jit.is_empty() {
                let ids: Vec<i64> = jit.iter().filter_map(|r| r["id"].as_i64()).collect();
                ops::record_rule_exposures(self, &ids);
                ops::record_telemetry_event(self, task, agent, "jit_tool", "shown", &ids, &[], name);
                let note = jit.iter().map(|r| hive_protocol::rules::format_rule_with_why(r)).collect::<Vec<_>>().join("\n");
                if let Ok(ref mut val) = res {
                    if let Some(txt) = val.as_str() { *val = json!(format!("{txt}\n\n[Matching JIT rules:\n{note}]")); }
                    else if let Some(obj) = val.as_object_mut() {
                        let prev = s(obj.get("text").unwrap_or(&Value::Null));
                        obj.insert("text".into(), json!(if prev.is_empty() { format!("[Matching JIT rules:\n{note}]") } else { format!("{prev}\n\n[Matching JIT rules:\n{note}]") }));
                    }
                }
            }
        }
        res
    }

    fn normalize_footprint(raw: &str, folder_norm: &str) -> String {
        let t = raw.trim();
        if t.is_empty() { return String::new(); }
        if t == "." || t == "./" { return ".".into(); }
        let mut n = hive_protocol::normalize_rel_path(t).to_ascii_lowercase();
        let fn_low = hive_protocol::normalize_rel_path(folder_norm).to_ascii_lowercase();
        if !fn_low.is_empty() {
            if n == fn_low { return ".".into(); }
            if let Some(rest) = n.strip_prefix(&format!("{fn_low}/")) { n = rest.to_string(); }
        }
        n.trim_start_matches("./").trim_end_matches('/').to_string()
    }

    pub(super) fn parse_footprints(v: &Value, folder_norm: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |raw: &str| {
            let n = Self::normalize_footprint(raw, folder_norm);
            if !n.is_empty() && !out.contains(&n) { out.push(n); }
        };
        if let Some(arr) = v.as_array() {
            for x in arr { if let Some(raw) = x.as_str() { push(raw); } }
        } else if let Some(raw) = v.as_str() {
            push(raw);
        }
        out
    }

    pub(crate) fn footprints_overlap(a: &str, b: &str) -> bool {
        hive_protocol::rules::verifiers::footprints_overlap(a, b)
    }

    pub(crate) fn is_global_resource_footprint(tok: &str) -> bool {
        let t = tok.trim().to_ascii_lowercase();
        let Some((prefix, rest)) = t.split_once(':') else { return false };
        let rest = rest.trim();
        if prefix.len() < 2 || rest.is_empty() || matches!(rest, "." | "..") || rest.starts_with('/') || rest.starts_with('\\') {
            return false;
        }
        matches!(
            prefix,
            "gpu" | "compute" | "resource" | "quota" | "provider" | "device" | "account" | "deploy" | "env" | "service" | "lock"
                | "colab" | "phone" | "mac" | "vm" | "browser"
        )
    }

    pub(super) fn footprints_same_scope(&self, project: &str, folder_norm: &str, row_proj: &str, row_folder: &str) -> bool {
        let (pa, pb) = (super::project_lead::canonical_project_slug(self, project), super::project_lead::canonical_project_slug(self, row_proj));
        let (na, nb) = (super::project_lead::is_named_project(&pa), super::project_lead::is_named_project(&pb));
        if na && nb && !pa.eq_ignore_ascii_case(&pb) { return false; }
        let (fa, fb) = (crate::db::canonical_folder(folder_norm), crate::db::canonical_folder(row_folder));
        let (fa_r, fb_r) = (hive_protocol::normalize_rel_path(&fa).to_ascii_lowercase(), hive_protocol::normalize_rel_path(&fb).to_ascii_lowercase());
        if !fa_r.is_empty() && !fb_r.is_empty() {
            if hive_protocol::is_ephemeral_workspace_dir(&fa) || hive_protocol::is_ephemeral_workspace_dir(&fb) {
                return fa_r == fb_r && na == nb;
            }
            return crate::db::folder_matches(&fa, &fb) || crate::db::folder_matches(&fa_r, &fb_r);
        }
        na && nb && pa.eq_ignore_ascii_case(&pb)
    }

    #[cfg(test)]
    pub(super) fn save_task_footprint(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String])) {
        self.save_task_footprint_with_auto((tid, agent, ts), (project, folder_norm), (writes, reads), &[]);
    }

    pub(super) fn save_task_footprint_with_auto(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String]), auto_deps: &[i64]) {
        self.save_task_footprint_with_meta((tid, agent, ts), (project, folder_norm), (writes, reads), auto_deps, "", "", false);
    }

    pub(super) fn save_task_footprint_with_meta(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String]), auto_deps: &[i64], mode: &str, verify_cmd: &str, always_save: bool) {
        if tid <= 0 || (!always_save && writes.is_empty() && reads.is_empty() && auto_deps.is_empty()) { return; }
        let scope = format!("task_footprint:{tid}");
        let mut payload = json!({"task_id": tid, "agent_id": agent, "project": project, "folder": folder_norm, "writes": writes, "reads": reads, "auto_deps": auto_deps});
        if !mode.trim().is_empty() { payload["mode"] = json!(mode.trim()); }
        if !verify_cmd.trim().is_empty() { payload["verify_cmd"] = json!(verify_cmd.trim()); }
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(scope.clone()));
        self.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('hive_config', ?, 'open', ?, ?, ?, ?)", args!(scope, format!("Footprint #{tid}"), payload.to_string(), ts, ts));
    }

    pub(crate) fn task_folder(&self, task: i64) -> String {
        if task <= 0 { return String::new(); }
        let row = self.db.get("select nodes, request_id from tasks where id=?", args!(task)).unwrap_or(json!({}));
        let ctx: Value = self.db.get("select context from requests where id=?", args!(row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let f = s(&ctx["folder"]);
        if !f.is_empty() { f } else if self.task_kinds(&row).iter().any(|n| n == "hive") { self.repo.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() }
    }

    fn normalize_options(raw: &Value, max: usize, err: &str, auto_rec: bool) -> Result<Vec<Value>, String> {
        let arr = raw.as_array().filter(|v| !v.is_empty() && v.len() <= max).ok_or(err)?;
        let mut out = Vec::with_capacity(arr.len());
        for o in arr {
            let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if lbl.is_empty() { return Err(err.into()); }
            let (det, tr) = (s(&o["detail"]).trim().to_string(), s(&o["tradeoff"]).trim().to_string());
            let detail = if det.is_empty() { tr } else if tr.is_empty() { det } else { format!("{det} — {tr}") };
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, &detail) {
                return Err(err);
            }
            out.push(json!({"label": short(lbl, 180), "detail": short(&detail, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true, "preference_key": s(&o["preference_key"]).trim(), "preference_value": s(&o["preference_value"]).trim()}));
        }
        if auto_rec && !out.iter().any(|o| o["recommended"] == true) { out[0]["recommended"] = json!(true); }
        Ok(out)
    }

    pub(crate) fn normalize_ask_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 4, "Give 1-4 concrete `options` with non-empty `label`.", false)
    }

    pub(crate) fn normalize_pause_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 5, "When pausing a task for owner approval or input (done=false without depends_on), provide 1-4 clickable options (one recommended: true) and put the full proposal/plan/details in outcome so the owner sees both complete context and clickable choices.", true)
    }

    pub(super) fn resolve_clarify_target_task(&self, agent: i64, default_tid: i64, explicit_tid: i64) -> Result<i64, String> {
        if explicit_tid > 0 {
            let Some(row) = self.db.get("select id, coalesce(agent_id,0) as agent_id, status from tasks where id=?", args!(explicit_tid)) else {
                return Err(format!("No such task #{explicit_tid}."));
            };
            if s(&row["status"]) == "dropped" {
                return Err(format!("Task #{explicit_tid} was dropped; pass an active task ID or create a new task via `add_tasks`."));
            }
            if agent > 0 && row["agent_id"].as_i64().unwrap_or(0) != agent {
                return Err(format!("Task #{explicit_tid} does not belong to this session; pass one of this session's task IDs."));
            }
            return Ok(explicit_tid);
        }
        if agent > 0 {
            let open_ck = self.db.all(
                "select id, title from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working','queued') order by id desc",
                args!(agent),
            );
            if open_ck.len() >= 2 {
                let list = open_ck.iter().take(6).map(|r| format!("#{} ({})", r["id"], short(&s(&r["title"]), 56))).collect::<Vec<_>>().join(", ");
                return Err(format!(
                    "Ambiguous target task: this session has {} open checklist tasks ({list}). Pass `task=<id>` explicitly on `ask_owner`/`end_turn` (or pause the exact task via `end_tasks(task=<id>, done=false, why=..., need=..., options=...)`) so your question attaches to the right task.",
                    open_ck.len()
                ));
            }
            if open_ck.len() == 1 {
                return Ok(open_ck[0]["id"].as_i64().unwrap_or(default_tid));
            }
        }
        if default_tid > 0 {
            if let Some(row) = self.db.get("select status, coalesce(mode,'worker') as mode from tasks where id=?", args!(default_tid)) {
                if s(&row["mode"]) == "checklist" && s(&row["status"]) == "done" {
                    return Err(format!(
                        "Cannot attach a clarifying question to already-completed checklist task #{default_tid} without an explicit `task=<id>`. Pass `task=<id>` explicitly or create a new task via `add_tasks` first."
                    ));
                }
            }
            return Ok(default_tid);
        }
        Err("ask_owner requires an active task.".into())
    }

    pub(super) fn recently_paused_checklist_in_turn(&self, agent: i64) -> Option<i64> {
        if agent <= 0 { return None; }
        let started = self.current_evidence(agent).turn_started_at;
        let since = if started > 0 { started.saturating_sub(1_000) } else { now().saturating_sub(120_000) };
        self.db.get(
            "select id from tasks where agent_id=? and mode='checklist' and status='needs' and updated>=? order by updated desc, id desc limit 1",
            args!(agent, since),
        ).and_then(|r| r["id"].as_i64()).filter(|&id| id > 0)
    }

    pub(super) fn tool_dispatch(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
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
                if let Some(apr) = self.turn_decided_approval(agent, target_tid) { return Err(Self::approval_decision_directive(&apr)); }
                if ops::has_pending_approval(self, agent, target_tid) { return Err("A floating approval popup is already active for this session — do NOT create a duplicate Workspace choice card. Stop your turn and wait for the owner to respond in the floating window.".into()); }
                let (q, grounded) = (s(&a["question"]).trim().to_string(), s(&a["grounded_in"]).trim().to_string());
                if q.is_empty() || grounded.is_empty() { return Err("Give non-empty `question` and `grounded_in`.".into()); }
                if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&q) {
                    return Err(format!("`ask_owner.question` rejected: {err}"));
                }
                if self.is_subagent_task(agent, target_tid) {
                    let payload = json!({"done": false, "task": target_tid, "handled_by_ask_owner": true, "needs_kind": "parent", "reply": q, "why": grounded, "need": q, "human_required": false});
                    self.last.lock().unwrap().insert(agent, payload.to_string());
                    self.finish(agent, target_tid, &payload);
                    if target_tid != task && agent > 0 {
                        self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                        self.bump();
                    }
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
                    if let Some(err) = hive_protocol::rules::verifiers::check_unexplained_internal_ids(&s(&o["label"])) {
                        return Err(format!("`ask_owner` option label rejected: {err}"));
                    }
                }
                self.with_evidence_mut(agent, |ev| {
                    ev.needs_add_task = None;
                    if ev.last_failed.as_deref().is_some_and(Self::is_task_tracker_error) { ev.last_failed = None; }
                });
                let payload = json!({"done": false, "task": target_tid, "handled_by_ask_owner": true, "reply": q, "why": grounded, "need": q, "options": opts, "fields": fields, "human_required": true});
                self.last.lock().unwrap().insert(agent, payload.to_string());
                self.finish(agent, target_tid, &payload);
                if target_tid != task && agent > 0 {
                    self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), agent));
                    self.bump();
                }
                if !fields.is_empty() && !ops::has_pending_approval(self, agent, target_tid) { ops::save_clarification_with_fields(self, target_tid, &grounded, &q, &payload["options"], &payload["fields"]); self.bump(); }
                return Ok(json!(format!("Paused and presented options to the owner on task #{target_tid}. Stop now and wait for their choice.")));
            }
            "inspect" => {
                let kind = s(&a["kind"]);
                if !actor.is_control_plane() && kind != "vitals" {
                    return Err(
                        "Only the orchestrator agent can call inspect (workers may call inspect(kind=\"vitals\"), history, or request_help).".into()
                    );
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
                if act == "reconfigure" { return super::model_routing::reconfigure_subagent(self, to_tid, a).map(|r| json!(r.to_string())); }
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
                return ops::attach_task_workspace(
                    self, target_tid, &s(&a["path"]), &s(&a["title"]), &s(&a["slug"]), &s(&a["node"]), &s(&a["summary"]),
                ).map(|v| json!(v.to_string()));
            }
            "request_help" => {
                let k = s(&a["kind"]).trim().to_string();
                let node_or_target = if matches!(k.as_str(), "rescue" | "approval") {
                    format!("{}|{}", s(&a["target_app"]), s(&a["target_url"]))
                } else {
                    s(&a["node"])
                };
                let msg = ops::request_help_with_preview(self, actor, &k, &s(&a["text"]), &node_or_target, &s(&a["preview"]), &s(&a["preview_html"]))?;
                if matches!(k.as_str(), "rescue" | "approval") {
                    if let Some(rest) = msg.split("[approval=").nth(1) {
                        if let Some(apr_id) = rest.split(']').next() {
                            self.record_created_approval(agent, apr_id);
                        }
                    }
                }
                return Ok(json!(msg));
            }
            "report_progress" => {
                let st = s(&a["session_title"]);
                if !st.trim().is_empty() && task > 0 {
                    ops::refine_initial_session_title(self, task, &st);
                }
                let mut msg = crate::db::outcome_diff::handle_worker_report_progress(self, actor, a)?;
                // Zero-token deterministic milestone diff-growth check (avoids per-edit token burn while catching bloat before done=true).
                if task > 0 && !self.is_stub() {
                    let ev = self.current_evidence(agent);
                    let (ever_edited, edited, base_ref) = (ev.ever_edited, ev.edited, ev.base_head.unwrap_or_else(|| "HEAD".into()));
                    if ever_edited || edited {
                        if let Some(trow) = self.db.get("select * from tasks where id=?", args!(task)) {
                            let cwd = self.cwd(&trow);
                            if cwd.join(".git").exists() {
                                let scope: Vec<String> = ev.edited_files.iter().map(|p| std::path::Path::new(p).strip_prefix(&cwd).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())).collect();
                                let bloat = if !scope.is_empty() { hive_protocol::rules::bloat_report_scoped(&cwd.to_string_lossy(), &base_ref, &[], &scope) }
                                    else if self.is_subagent_task(agent, task) { None }
                                    else { hive_protocol::rules::bloat_report_from(&cwd.to_string_lossy(), &base_ref, &[]) };
                                if let Some(bloat) = bloat {
                                    msg.push_str(&format!("\n[Milestone diff-growth notice (0 tokens): {}]", short(&bloat, 260)));
                                }
                            }
                        }
                    }
                }
                return Ok(json!(msg));
            }
            "add_tasks" => {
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
                let has_followup_owner_log = self.db.get(
                    "select 1 from log where task_id=? and who='owner' and trim(coalesce(text,''))!='' and trim(coalesce(text,''))!=? limit 1",
                    args!(task, parent_quote.trim()),
                ).is_some();
                let mut adopt_root_available = !already_adopted
                    && !has_followup_owner_log
                    && matches!(parent_mode.as_str(), "direct" | "worker")
                    && matches!(parent_status.as_str(), "open" | "working")
                    && (parent_refined == 0 || (!has_req_checklist && parent_outcome_empty));
                let mut owner_prompts = self.collect_session_owner_prompts(agent, task, parent_req_id);
                if agent > 0 { for r in self.db.all("select text from log where task_id in (select id from tasks where agent_id=?) and who='owner' order by id desc limit 40", args!(agent)) { let t = s(&r["text"]); if !t.trim().is_empty() && !owner_prompts.iter().any(|x| x == t.trim()) { owner_prompts.push(t.trim().into()); } } }
                let extra: Vec<String> = owner_prompts.iter().filter_map(|p| super::gates::extract_owner_prompt_body(p)).filter(|c| !owner_prompts.contains(c)).collect();
                owner_prompts.extend(extra);
                // Pre-validate owner-prompt quote grounding & anti-explosion before mutating DB.
                let mut batch_quote_counts: HashMap<String, usize> = HashMap::new();
                let mut replaced_ids: HashSet<i64> = HashSet::new();
                for spec in &specs {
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
                    let is_dup = self.find_recent_duplicate_task(agent, assignee, (&title, &quote), (&exclude_ids, &[]), 10_000).is_some();
                    if is_dup { continue; }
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
                        if !nq.is_empty() {
                            *batch_quote_counts.entry(nq).or_insert(0) += 1;
                        }
                    }
                }
                if !batch_quote_counts.is_empty() {
                    let existing_quotes = self.db.all(
                        "select id, coalesce(quote,'') as quote from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status!='dropped'",
                        args!(agent),
                    );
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
                let pending_fu = self.current_evidence(agent).pending_follows_up;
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
                    let (writes, reads) = (Self::parse_footprints(&spec["writes"], &folder_norm), Self::parse_footprints(&spec["reads"], &folder_norm));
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
                    if follows_up_id <= 0 && !explicit_none && pending_fu > 0 { follows_up_id = self.validate_follows_up_task_id(agent, req_id_p, &parent_proj, pending_fu); }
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
                    let est_mins = if raw_est > 0 { crate::db::timing_analytics::calibrate_estimate_mins(self, &parent_proj, raw_est) } else { crate::db::timing_analytics::default_estimate_mins(self, &parent_proj) };
                    let due_at = Self::parse_schedule_ms(&spec["due_at"], ts);
                    let init_status = if assignee == "owner" { if unmet_dep { "waiting_on" } else { "open" } }
                        else if !auto_deps.is_empty() || (unmet_dep && (!spec["depends_on"].is_null() || !writes.is_empty() || !reads.is_empty())) { "waiting_on" }
                        else { "open" };
                    let init_started = 0;
                    let auto_dep_lbl = auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                    let global_tags: Vec<&str> = overlap_paths.iter().map(String::as_str).filter(|p| Self::is_global_resource_footprint(p)).collect();
                    let cross_proj_holder = if !auto_deps.is_empty() && !global_tags.is_empty() {
                        auto_deps.iter().find_map(|&did| {
                            self.db.get("select title, coalesce(project,'') as project from tasks where id=?", args!(did)).map(|r| (did, s(&r["project"]), s(&r["title"])))
                        })
                    } else { None };
                    let init_prog = if let Some((_, ref hproj, ref htitle)) = cross_proj_holder {
                        let pfx = if !hproj.trim().is_empty() && !hproj.trim().eq_ignore_ascii_case(parent_proj.trim()) {
                            format!("[{}] ", short(hproj.trim(), 24))
                        } else { String::new() };
                        let more = if auto_deps.len() > 1 { format!(" (+{} more)", auto_deps.len() - 1) } else { String::new() };
                        format!("Waiting on {pfx}{}{more} (shared resource: {})", short(htitle.trim(), 60), short(&global_tags.join(", "), 80))
                    } else if !auto_deps.is_empty() {
                        let wait_human = self.dep_wait_label(&auto_deps, &parent_proj).unwrap_or_else(|| "Waiting on prerequisite task".into());
                        format!("{wait_human} (overlapping writes/reads: {})", short(&overlap_paths.join(", "), 120))
                    } else if unmet_dep {
                        self.dep_wait_label(&self.unresolved_deps(&dep_ids), &parent_proj).unwrap_or_else(|| "Waiting on prerequisite task(s)".into())
                    } else { String::new() };
                    let has_other_working = adopt_root_available && self.db.get("select 1 from tasks where agent_id=? and id!=? and mode='checklist' and status='working' limit 1", args!(agent, task)).is_some();
                    let adopt_here = spec_idx == 0 && adopt_root_available && !has_other_working && assignee == "agent" && replaces_id == 0;
                    let (tid, eff_status) = if adopt_here {
                        adopt_root_available = false;
                        let adopt_working = init_status == "open" && !unmet_dep && writes.is_empty();
                        let eff_adopt = if adopt_working { "working" } else { init_status };
                        let adopted_started = if adopt_working { if parent_started > 0 { parent_started } else { ts } } else { parent_started };
                        self.db.run(
                            "update tasks set title=?, quote=case when ?!='' then ? else quote end, estimated_mins=?, due_at=?, depends_on=?, depends_on_json=?, status=?, started_at=?, progress=?, title_refined=1, updated=? where id=?",
                            args!(title.clone(), quote.as_str(), quote.as_str(), est_mins, due_at, dep_primary, dep_json.clone(), eff_adopt, adopted_started, init_prog, ts, task),
                        );
                        self.with_evidence_mut(agent, |ev| ev.root_adopted = true);
                        (task, eff_adopt)
                    } else {
                        let new_tid = self.db.run(
                            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,follows_up_id,thread_root_id,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at) values(?,?,?,?,?,'normal',?,?,?,0,?,?,?,?,0,?,?,?,?,?,'checklist',1,?,?,?,?)",
                            args!(parent["request_id"].as_i64().unwrap_or(0), parent_proj.clone(), title.clone(), quote, s(&parent["nodes"]), init_status, agent, init_prog, dep_primary, dep_json.clone(), follows_up_id, thread_root_id, ts, ts, s(&parent["provider"]), s(&parent["model"]), s(&parent["effort"]), assignee, due_at, est_mins, init_started),
                        );
                        if follows_up_id > 0 && thread_root_id > 0 {
                            self.db.run("update tasks set thread_root_id=? where id=? and coalesce(thread_root_id,0)=0", args!(thread_root_id, thread_root_id));
                        }
                        (new_tid, init_status)
                    };
                    if !init_why.is_empty() || !init_need.is_empty() {
                        self.db.run("update tasks set why=nullif(?,''), need=nullif(?,'') where id=?", args!(init_why.as_str(), init_need.as_str(), tid));
                    }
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
                        let reason = if let Some((hid, ref hproj, ref htitle)) = cross_proj_holder {
                            let pfx = if !hproj.trim().is_empty() && !hproj.trim().eq_ignore_ascii_case(parent_proj.trim()) {
                                format!("[{}] ", short(hproj.trim(), 24))
                            } else { String::new() };
                            format!("Waiting on {pfx}{} (#{hid}) (shared resource: {})", short(htitle.trim(), 60), global_tags.join(", "))
                        } else {
                            format!("Auto-wired depends_on {auto_dep_lbl} due to overlapping writes/reads ({})", overlap_paths.join(", "))
                        };
                        entry["auto_depends_on"] = json!(auto_deps);
                        entry["auto_wired_reason"] = json!(reason.clone());
                        auto_wired_notes.push(format!("Task #{tid} ({title}) queued as waiting_on: {reason}"));
                    }
                    if !adopt_here && follows_up_id > 0 { entry["follows_up_id"] = json!(follows_up_id); entry["thread_root_id"] = json!(thread_root_id); }
                    created.push(entry);
                }
                if created.is_empty() { return Err("Each task needs a non-empty `title`.".into()); }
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
                if let Some(bw) = self.backlog_warning_for_session(agent, &parent_proj) { resp["backlog_warning"] = json!(bw); }
                let addon_hints = ops::suggest_matching_addons(self, &discover_texts);
                if !addon_hints.is_empty() { resp["marketplace_hint"] = json!(addon_hints.join("\n")); }
                let bc = self.matching_bug_classes_for_project(&parent_proj, &folder, &discover_texts, 5);
                if !bc.is_empty() { resp["bug_classes"] = json!(bc); }
                let rats = self.collect_writes_rationale(agent, task, &parent_proj, &folder, &all_writes);
                if !rats.is_empty() { resp["file_rationale"] = json!(rats); }
                self.attach_generalization_context(&parent_proj, &folder, &task_pairs, &mut resp);
                if let Some(h) = crate::db::timing_analytics::calibration_hint(self, &parent_proj) { resp["calibration_hint"] = json!(h); }
                if open_indep >= 2 {
                    let pools = self.session_subagent_pool_counts(task);
                    let (active_subs, queued_subs, cap) = (pools.total_running(), pools.total_queued(), super::scheduler::MAX_CONCURRENT_WRITERS);
                    let tip = if active_subs == 0 {
                        format!("You now have {open_indep} independent ready tasks and 0 active subagents — delegate a balanced batch of 2–{cap} cohesive non-overlapping workstreams via `spawn_subagent(title, prompt, provider, model, effort)` instead of running everything solo (up to {cap} writers + {} readers run concurrently and extras auto-queue).", super::scheduler::MAX_CONCURRENT_READERS)
                    } else if pools.running_writers < cap {
                        format!("You have {open_indep} independent ready tasks (writers {}/{cap}, readers {}/{}) — delegate remaining disjoint workstreams into cohesive subagents (extras auto-queue cleanly).", pools.running_writers, pools.running_readers, super::scheduler::MAX_CONCURRENT_READERS)
                    } else {
                        format!("You have {open_indep} independent ready tasks (writers {}/{cap}, readers {}/{}, {queued_subs} queued) — avoid spawning excess writers; fold related fixes into active tracks or use `mode='readonly'` for parallel research.", pools.running_writers, pools.running_readers, super::scheduler::MAX_CONCURRENT_READERS)
                    };
                    resp["tip"] = json!(tip);
                }
                return Ok(json!(resp.to_string()));
            }
            "start_tasks" => return crate::db::catchup_view::start_tasks_batch(self, a).map(|mut v| { self.attach_bug_classes_to_start_tasks(agent, task, &mut v); json!(v.to_string()) }),
            "end_tasks" => {
                if agent <= 0 { return Err("end_tasks requires an active session.".into()); }
                let mut raw_items: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
                let is_batch = !raw_items.is_empty();
                if !is_batch { raw_items.push(a.clone()); }
                let top_status = s(&a["status"]);
                let mut items: Vec<Value> = Vec::with_capacity(raw_items.len());
                for mut it in raw_items {
                    if is_batch && !top_status.trim().is_empty() && s(&it["status"]).trim().is_empty() && it.get("done").is_none() {
                        if let Some(m) = it.as_object_mut() { m.insert("status".into(), json!(top_status)); }
                    }
                    items.push(Self::normalize_end_payload(&it, false)?);
                }
                if is_batch {
                    if a["bug_class"].is_object() && !items.iter().any(|it| it["bug_class"].is_object()) { if let Some(it) = items.iter_mut().find(|it| it["done"] == true) { it["bug_class"] = a["bug_class"].clone(); } }
                    if !s(&a["not_a_bug_class_reason"]).trim().is_empty() { for it in &mut items { if it["done"] == true && s(&it["not_a_bug_class_reason"]).trim().is_empty() { it["not_a_bug_class_reason"] = a["not_a_bug_class_reason"].clone(); } } }
                    if a["follow_up"].is_object() && !items.iter().any(|it| it["follow_up"].is_object()) { if let Some(it) = items.iter_mut().find(|it| it["done"] == true) { it["follow_up"] = a["follow_up"].clone(); } }
                    if !a["depends_on"].is_null() { for it in &mut items { if it["done"] != true && it["depends_on"].is_null() { it["depends_on"] = a["depends_on"].clone(); } } }
                }
                let ts = now();
                let mut closed = Vec::new();
                for item in items {
                    let tid = item["task"].as_i64().unwrap_or(0);
                    if tid <= 0 { return Err("Give `task` id for end_tasks.".into()); }
                    let Some(row) = self.db.get("select id, title, coalesce(project,'') as project, coalesce(quote,'') as quote, agent_id, mode, status, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(at,0) as at, coalesce(updated,0) as updated, coalesce(reviewed_at,0) as reviewed_at, depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)) else {
                        return Err(format!("No such task #{tid}."));
                    };
                    let allow_root = tid == task && matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker");
                    let is_assigned_target = matches!(s(&row["mode"]).as_str(), "checklist" | "direct" | "worker") && self.is_assigned_target_task(task, tid);
                    let row_aid = row["agent_id"].as_i64().unwrap_or(0);
                    let is_same_named_project_authorized = s(&row["mode"]) == "checklist" && self.is_same_named_project_checklist_authorized(agent, task, &s(&row["project"]));
                    if !is_assigned_target && !is_same_named_project_authorized && (row_aid != agent || (s(&row["mode"]) != "checklist" && !allow_root)) {
                        return Err(format!("Task #{tid} is not a checklist item of this session; use `end_turn` to close the session itself."));
                    }
                    let owner_agent = if (is_assigned_target || is_same_named_project_authorized) && row_aid > 0 { row_aid } else { agent };
                    let fu_needs_owner = item["done"] == true && item["follow_up"].as_object().is_some_and(|fu| fu.get("options").and_then(Value::as_array).is_some_and(|a| a.len() >= 2) || fu.get("fields").and_then(Value::as_array).is_some_and(|a| !a.is_empty()));
                    if fu_needs_owner {
                        let (mut promoted, fu) = (item.clone(), &item["follow_up"]);
                        promoted["done"] = json!(false); promoted["status"] = json!("waiting_for_owner");
                        let why_s = s(&fu["why"]);
                        promoted["need"] = json!(s(&fu["question"])); promoted["why"] = json!(if why_s.trim().is_empty() { "Owner choice needed before proceeding." } else { why_s.trim() });
                        if fu["options"].is_array() { promoted["options"] = fu["options"].clone(); }
                        if fu["fields"].is_array() { promoted["fields"] = fu["fields"].clone(); }
                        closed.push(self.pause_checklist_task(owner_agent, tid, &row, &promoted, ts)?);
                    } else if item["done"] == true {
                        let mut res = self.close_checklist_task_done(owner_agent, tid, &row, &item, ts, if is_assigned_target { task } else { 0 })?;
                        self.attach_checkpoint_reminder(agent, tid, &mut res);
                        if is_assigned_target { self.log(agent, task, 0, "hive", &format!("Saved verified deliverable directly to assigned target task #{tid}.")); }
                        else if is_same_named_project_authorized && row_aid != agent { self.log(agent, task, 0, "hive", &format!("Reconciled same-project checklist task #{tid}.")); }
                        closed.push(res);
                    } else if crate::db::outcome_diff::is_live_working_end_item(&item) {
                        closed.push(crate::db::outcome_diff::publish_worker_live_outcome(self, agent, task, tid, &item, ts)?);
                    } else {
                        closed.push(self.pause_checklist_task(owner_agent, tid, &row, &item, ts)?);
                    }
                }
                self.bump();
                return Ok(json!(json!({"ok": true, "updated": closed}).to_string()));
            }
            "get_rules" => {
                let task_row = if task > 0 { self.db.get("select * from tasks where id=?", args!(task)).unwrap_or(json!({})) } else { json!({}) };
                let nodes = if task > 0 { self.task_kinds(&task_row) } else { vec![] };
                let req = if task > 0 { self.db.get("select context from requests where id=?", args!(task_row["request_id"].clone())).unwrap_or(json!({})) } else { json!({}) };
                let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
                let (folder, proj, site, app) = ({ let f = s(&a["folder"]); if !f.is_empty() { f } else { s(&ctx["folder"]) } }, { let p = s(&a["project"]); if !p.is_empty() { p } else { s(&task_row["project"]) } }, { let v = s(&a["site"]); if !v.is_empty() { v } else { s(&ctx["site"]) } }, { let v = s(&a["app"]); if !v.is_empty() { v } else { s(&ctx["app"]) } });
                let (query, ns_filter) = (s(&a["query"]).trim().to_ascii_lowercase(), s(&a["namespace"]));
                let mut rows = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
                if !ns_filter.trim().is_empty() { rows.retain(|r| hive_protocol::rules::namespace_matches(&hive_protocol::rules::rule_namespace(r), &ns_filter)); }
                if !query.is_empty() {
                    let lex_ids: Vec<i64> = rows.iter().filter(|r| s(&r["text"]).to_ascii_lowercase().contains(&query) || s(&r["scope"]).to_ascii_lowercase().contains(&query) || hive_protocol::rules::rule_namespace(r).contains(&query) || s(&r["source_url"]).to_ascii_lowercase().contains(&query)).filter_map(|r| r["id"].as_i64()).collect();
                    let min_sim = crate::db::embeddings::default_min_sim(&self.db);
                    let sem_ids: Vec<i64> = crate::db::embeddings::search_embeddings(&self.db, &query, &[hive_protocol::embeddings::ENTITY_RULE], &proj, true, 30, min_sim).into_iter().filter_map(|h| h.entity_id.strip_prefix("rule:")?.parse::<i64>().ok()).collect();
                    let fused = hive_protocol::embeddings::rrf_fuse(&[(&lex_ids, 1.0), (&sem_ids, 0.9)], 60.0);
                    let rank: std::collections::HashMap<i64, usize> = fused.into_iter().enumerate().map(|(i, (id, _))| (id, i)).collect();
                    rows.retain(|r| r["id"].as_i64().is_some_and(|id| rank.contains_key(&id)));
                    rows.sort_by_key(|r| r["id"].as_i64().and_then(|id| rank.get(&id).copied()).unwrap_or(usize::MAX));
                }
                return Ok(json!(ops::format_rules_organized(&rows)));
            }
            "history" => return Ok(json!(serde_json::to_string(&self.history(&s(&a["query"]), &s(&a["project"]), a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX), 10)).unwrap())),
            "memory" => { let mut m = a.clone(); if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); } return ops::memory(self, &m).map(|v| json!(v.to_string())); }
            "objects" => { let mut m = a.clone(); if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); } return self.run_objects_tool(&m).map(|v| json!(v)); }
            "type_password" => {
                let kind_raw = s(&a["kind"]).trim().to_ascii_lowercase();
                let (site, user, tool, field) = (s(&a["site"]), s(&a["username"]), s(&a["tool"]), s(&a["field"]));
                if kind_raw == "list" {
                    let all = crate::cred::list_safe()?;
                    let q = site.trim().to_ascii_lowercase();
                    let filtered: Vec<Value> = if q.is_empty() { all.clone() } else { all.iter().filter(|e| ["site", "url", "username", "label", "brand"].iter().any(|k| s(&e[*k]).to_ascii_lowercase().contains(&q))).cloned().collect() };
                    let (total, shown): (usize, Vec<Value>) = (filtered.len(), filtered.into_iter().take(80).collect());
                    let extra = if total > shown.len() { format!(" Showing {} of {total}; pass site='<keyword>' to filter.", shown.len()) } else { String::new() };
                    return Ok(json!(json!({"total": total, "credentials": shown, "note": format!("Secrets are never shown.{extra} Fill usernames normally, then blind-fill passwords via type_password(kind='login', site=..., username=..., tool='browser_type', args='{{\"tab\":T,\"i\":N,\"enter\":true}}').")}).to_string()));
                }
                let kind = match kind_raw.as_str() { "" | "login" => "login", "card" => "card", o => return Err(format!("kind must be 'list', 'login', or 'card', got '{o}'")) };
                if kind == "card" && field.trim().is_empty() { return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into()); }
                if tool.is_empty() { return (if kind == "card" { crate::vm::type_card_field(&site, &field) } else { crate::vm::type_password(&site, &user) }).map(|m| json!(m)); }
                let target = match tool.as_str() { "browser_type" => "browser_type_password", "mac_input" => "mac_type_password", "windows_input" => "windows_type_password", _ => return Err("tool must be browser_type, mac_input, or windows_input".into()) };
                let mut args = if a["args"].is_object() { a["args"].clone() } else { serde_json::from_str::<Value>(&s(&a["args"])).ok().filter(Value::is_object).unwrap_or(json!({})) };
                if args["browser"].is_null() && !s(&a["browser"]).is_empty() { args["browser"] = a["browser"].clone(); }
                for (k, v) in [("kind", kind), ("site", &site), ("username", &user), ("field", &field)] { args[k] = json!(v); }
                let r = self.tool_inner_opts(target, &args, agent, task, check_node)?;
                if !r["error"].is_null() { return Err(r["error"].as_str().map(String::from).unwrap_or_else(|| r["error"].to_string())); }
                let detail = if r.is_string() { s(&r) } else { s(&r["text"]) };
                let (trimmed, head) = (detail.trim(), detail.trim().lines().next().unwrap_or("").trim());
                if trimmed.is_empty() || head.eq_ignore_ascii_case("null") || head.eq_ignore_ascii_case("undefined") {
                    if tool == "browser_type" && kind == "login" && !site.is_empty() {
                        if let Some(u) = args["tab"].as_i64().filter(|&t| t > 0).and_then(|t| { let g = self.ui_elements.lock().unwrap(); g.get(&format!("browser:{}:{t}", s(&args["browser"]).trim())).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{t}"))).map(|(_, v)| v)).map(|v| v.0.clone()) }).filter(|u| !u.is_empty() && !crate::cred::host_matches(u, &site)) {
                            return Err(format!("Refused to type saved password for {} on tab host {}: host mismatch (the tab is not on the requested login site).", crate::memory::normalize_host(&site), crate::memory::normalize_host(&u)));
                        }
                    }
                    return Err(format!("Failed to type saved {kind} for {} with {tool}: inner tool returned an empty/null result.", if site.is_empty() { "default" } else { &site }));
                }
                let base = format!("Typed saved {kind} for {} with {tool}.", if site.is_empty() { "default" } else { &site });
                return Ok(json!(if trimmed == "Typed password." { base } else { format!("{base} {trimmed}") }));
            }
            "lock" => return self.lock_files(&list(&a["files"]), agent),
            "reinstall" => { self.require_node(task, "hive")?; return ops::reinstall(self, actor, a["pull"].as_bool().unwrap_or(false)).map(|r| json!(r.message)); }
            "add_rule" => {
                let folder = { let f = s(&a["folder"]); if !f.is_empty() { f } else { self.task_folder(task) } };
                if s(&a["status"]).trim().eq_ignore_ascii_case("proposed") {
                    let mut pay = a.clone();
                    if let Some(m) = pay.as_object_mut() { m.insert("origin_task_id".into(), json!(task)); if !folder.is_empty() && m.get("scope").and_then(Value::as_str).unwrap_or("").trim().is_empty() { if let Some(cs) = hive_protocol::rules::canonical_project_scope_from_folder(&folder, &crate::db::project_paths(&self.db)) { m.insert("scope".into(), json!(cs)); } } }
                    let res = crate::db::rule_proposals::propose_rule(self, &pay)?;
                    return Ok(json!(if res["already_active"] == true { format!("Already covered by active rule R{}.", res["id"]) } else { format!("Staged non-blocking rule proposal #{} in Settings -> Rules & Vault ({}).", res["id"], s(&res["dry_run"]["summary"])) }));
                }
                let ns = { let v = s(&a["namespace"]); if !v.trim().is_empty() { v } else { s(&a["when"]["namespace"]) } };
                let sk = { let v = s(&a["source_kind"]); if !v.trim().is_empty() { v } else { s(&a["when"]["source_kind"]) } };
                let su = { let v = s(&a["source_url"]); if !v.trim().is_empty() { v } else { s(&a["when"]["source_url"]) } };
                let meta = crate::db::rules_ops::RuleRationale { rationale: &s(&a["rationale"]), failure_mode: &s(&a["failure_mode"]), tradeoff: &s(&a["tradeoff"]), synthesis_note: &s(&a["synthesis_note"]), origin_task_id: task, namespace: &ns, source_kind: &sk, source_url: &su, source_quote: &s(&a["source_quote"]), enforce_provenance: true, allow_downgrade: a["allow_downgrade"] == true };
                let (rid, _, note) = ops::add_rule_in_folder_with_rationale(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]), &folder, a["owner_confirmed_global"] == true, a["replaces"].as_i64().unwrap_or(0), meta)?;
                let (cmd, wj) = crate::db::rule_proposals::merge_when_meta(a, "", "", false);
                ops::set_rule_meta(self, rid, &cmd, &json!(wj));
                return Ok(json!(match note { Some(n) => format!("Saved as R{rid}. {n}"), None => format!("Saved as R{rid}.") }));
            }
            "page_code" => {
                if check_node { self.require_node(task, "browser")?; }
                return ops::set_page_code(self, a["rule"].as_i64().unwrap_or(0), &s(&a["css"]), &s(&a["js"])).map(|m| json!(m));
            }
            _ => {}
        }
        if actor.role == Role::Orchestrator { return Err(format!("Orchestrator agent cannot invoke execution tool '{name}'; dispatch a worker instead.")); }
        let selected = a["browser"].as_str().filter(|id| !id.is_empty());
        let internal_kind = match name { "browser_type_password" => Some("browser"), "mac_type_password" | "mac_hand_back" => Some("mac"), "windows_type_password" => Some("windows"), _ => None };
        let (node, decl) = if name.starts_with("browser_") {
            let devices = self.db.all("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc", &[]);
            let online: Vec<Value> = devices.iter().filter(|n| n["seen"].as_i64().unwrap_or(0) > now() - 90_000).cloned().collect();
            if selected.is_none() && online.len() > 1 { return Err("Choose a browser device ID with browser_devices and pass browser on every call.".into()); }
            let pool = if selected.is_some() || online.is_empty() { devices } else { online };
            pool.into_iter().filter(|n| selected.is_none_or(|id| n["id"] == id)).find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).or_else(|| internal_kind.map(|_| json!({}))).map(|t| (n, t)))
        } else if let Some(kind) = internal_kind {
            self.db.get("select id, kind, name, seen, tools from nodes where kind=? order by seen desc limit 1", args!(kind))
                .map(|n| { let d = list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).unwrap_or(json!({})); (n, d) })
        } else {
            self.db.all("select id, kind, coalesce(display_name,name) as name, seen, tools, coalesce(meta,'{}') as meta from nodes order by seen desc", &[])
                .into_iter().find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).map(|t| (n.clone(), t)))
        }.ok_or(format!("Hive has no tool called {name}"))?;
        if check_node {
            self.require_node(task, &s(&node["kind"]))?;
        }
        let nmeta: Value = serde_json::from_str(&s(&node["meta"])).unwrap_or(Value::Null);
        if nmeta["locks"].as_array().is_some_and(|a| a.iter().any(|x| x == "phone:touch")) || nmeta["platform"] == "ios" {
            self.take_lock(&format!("{PHONE_ID} touch"), agent)?;
        }
        let is_hand_back = matches!(name, "mac_hand_back" | "windows_hand_back")
            || (matches!(name, "mac_input" | "windows_input") && s(&a["action"]) == "hand_back");
        let read_only_ui = is_hand_back || (matches!(name, "mac_input" | "windows_input") && matches!(s(&a["action"]).as_str(), "read" | "list_apps"));
        let mac_input = !read_only_ui && node["kind"] == "mac" && matches!(name, "mac_screenshot" | "mac_take_over" | "mac_input" | "mac_type_password");
        let input_lock = format!("{} input", s(&node["id"]));
        let had_input_lock = mac_input && self.locks.lock().unwrap().get(&input_lock).is_some_and(|v| v.0 == agent);
        if let Some(lock) = if read_only_ui { None } else if mac_input { Some("input") } else { decl["lock"].as_str() } {
            self.take_lock(&format!("{} {lock}", s(&node["id"])), agent)?;
        }
        let mut args = if matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password") {
            let mut safe = json!({ "kind": s(&a["kind"]), "site": s(&a["site"]), "username": s(&a["username"]), "field": s(&a["field"]) });
            if a["enter"].is_boolean() { safe["enter"] = a["enter"].clone(); }
            if name == "browser_type_password" {
                safe["tab"] = a["tab"].clone();
                safe["i"] = a["i"].clone();
            } else {
                if a["index"].is_u64() { safe["index"] = a["index"].clone(); } else if a["i"].is_u64() { safe["index"] = a["i"].clone(); }
                if !s(&a["app"]).is_empty() { safe["app"] = json!(s(&a["app"])); }
            }
            safe
        } else { a.clone() };
        if let Some(p) = a["vm_path"].as_str() {
            args["data"] = json!(b64::encode(&std::fs::read(p).map_err(|e| format!("couldn't read {p}: {e}"))?));
        }
        if name == "mac_apple" && matches!(s(&args["action"]).trim(), "create_event" | "create_reminder") {
            // Enforces "[Hive]" title prefix and "Created by Hive" attribution via tag_hive_apple_item.
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&args["title"]), &s(&args["notes"]), "");
            if let Some(m) = args.as_object_mut() {
                if !tagged_title.is_empty() { m.insert("title".into(), json!(tagged_title)); }
                m.insert("notes".into(), json!(tagged_notes));
            }
        }
        if matches!(name, "mac_take_over" | "windows_take_over") && args.is_object() { args["_dispatched_at"] = json!(now()); }
        let eff_task = if name.starts_with("browser_") {
            self.db.get("select id from tasks where id=? and status in ('working','open','needs')", args!(task)).and_then(|r| r["id"].as_i64())
                .or_else(|| (agent > 0).then(|| self.db.get("select id from tasks where agent_id=? and status in ('working','open','needs') order by case status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, id desc limit 1", args!(agent)).and_then(|r| r["id"].as_i64())).flatten())
                .unwrap_or(0)
        } else { task };
        if name.starts_with("browser_") && name != "browser_tabs" && args.is_object() {
            if eff_task > 0 { args["_task_id"] = json!(eff_task); }
            if agent > 0 { args["_agent_id"] = json!(agent); }
            if name == "browser_open" && args["tab"].as_i64().unwrap_or(0) == 0 {
                if let Some(reuse_tid) = self.find_reusable_agent_tab_for_url(&s(&node["id"]), &s(&args["url"])) {
                    args["tab"] = json!(reuse_tid);
                    args["_dedup_reuse"] = json!(true);
                }
            }
            if name == "browser_open" && s(&args["_owner_label"]).is_empty() {
                let lbl = (eff_task > 0).then(|| self.db.get("select title from tasks where id=?", args!(eff_task)).map(|r| short(&s(&r["title"]), 28))).flatten().filter(|v| !v.is_empty())
                    .or_else(|| (agent > 0).then(|| self.db.get("select name from agents where id=?", args!(agent)).map(|r| short(&s(&r["name"]), 28))).flatten().filter(|v| !v.is_empty() && !(v.starts_with("external:") || v.starts_with("antigravity:") || v.starts_with("claude:") || v.starts_with("codex:"))));
                if let Some(lbl) = lbl { args["_owner_label"] = json!(lbl); }
            }
        }
        let secs = a["timeout"].as_u64().map(|t| t.clamp(1, 1800) + 15).or(decl["timeout"].as_u64()).unwrap_or(120);
        let res = self.call_node(&node, name, &args, agent, secs);
        if mac_input && !had_input_lock && (!matches!(name, "mac_take_over" | "windows_take_over") || res.as_ref().is_err() || res.as_ref().is_ok_and(|v| !v["error"].is_null())) {
            self.locks.lock().unwrap().retain(|l, v| !(*l == input_lock && v.0 == agent));
            self.bump();
        }
        let mut r = res?;
        if r["error"].is_null() && (name == "browser_read" || name == "browser_type" || (name == "mac_input" && s(&a["action"]).trim() == "read")) {
            let raw_out = if r.is_string() { s(&r) } else { s(&r["text"]) };
            self.cache_ui_elements(name, a, &raw_out);
            if name == "browser_read" { if let Some(h) = self.auth_sso_browser_hint(name, "", &raw_out) { r["text"] = json!(format!("{raw_out}\n\n{h}")); } }
        }
        if name == "browser_close" && r["error"].is_null() {
            if let Some(tid) = a["tab"].as_i64() {
                self.unregister_agent_tab(&s(&node["id"]), tid);
                self.ui_elements.lock().unwrap().retain(|k, _| !k.ends_with(&format!(":{tid}")));
            }
        }
        if name == "browser_open" && r["error"].is_null() {
            let raw_out = if r.is_string() { s(&r) } else { s(&r["text"]) };
            if let Some(tid) = Self::extract_browser_tab_id(&r) {
                let owner_task = if eff_task > 0 { eff_task } else { task };
                let open_url = raw_out.lines().nth(1).map(str::trim).filter(|l| l.starts_with("http")).unwrap_or(&s(&a["url"])).to_string();
                if owner_task > 0 {
                    self.register_agent_tab_with_url(owner_task, &s(&node["id"]), tid, &open_url, a["keep_open"] == true);
                }
                if !open_url.is_empty() {
                    let key = format!("browser:{}:{tid}", s(&a["browser"]).trim());
                    let mut g = self.ui_elements.lock().unwrap();
                    if g.len() > 64 { g.clear(); }
                    g.retain(|k, _| !(k.starts_with("typed:") && k.ends_with(&format!(":{tid}"))));
                    g.entry(key).and_modify(|e| e.0 = open_url.clone()).or_insert_with(|| (open_url, String::new(), HashMap::new()));
                }
            }
            let mut extras = Vec::new();
            let pbs = crate::memory::playbooks_for_host(&self.db, &s(&a["url"]));
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                for p in &pbs {
                    if let Some(pid) = p["id"].as_i64() {
                        self.db.run("update memory set uses=uses+1 where id=? and tier='playbook'", args!(pid));
                    }
                }
                extras.push(hint);
            }
            let saved = crate::cred::matching_logins(&s(&a["url"]));
            if !saved.is_empty() {
                let list = saved
                    .iter()
                    .map(|(h, u)| if u.is_empty() { h.clone() } else { format!("{h} ({u})") })
                    .collect::<Vec<_>>()
                    .join(", ");
                extras.push(format!("Saved vault login(s) for this site: {list}. If sign-in is needed, fill the username with browser_type and blind-fill the password with type_password(kind=\"login\", site=\"...\", username=\"...\", tool=\"browser_type\", args='{{\"tab\":T,\"i\":N,\"enter\":true}}')."));
            } else if let Some(h) = self.auth_sso_browser_hint(name, &s(&a["url"]), "") { extras.push(h); }
            if !extras.is_empty() {
                r["text"] = json!(format!(
                    "{}\n\n{}",
                    r["text"].as_str().map(String::from).unwrap_or_else(|| r.to_string()),
                    extras.join("\n\n")
                ));
            }
        }
        if name == "mac_apple" && r["error"].is_null() {
            let act = s(&a["action"]);
            if matches!(act.as_str(), "delete_reminder" | "delete_event") && !s(&a["external_id"]).is_empty() {
                self.db.run(
                    "update tasks set external_ref='' where external_ref like ?",
                    args!(format!("%:{}", s(&a["external_id"]))),
                );
            } else if task > 0 {
                if let Some(ext) = r["external_id"].as_str().filter(|v| !v.is_empty()) {
                    self.db.run(
                        "update tasks set external_ref=? where id=?",
                        args!(format!("{}:{ext}", r["apple_kind"].as_str().unwrap_or("reminder")), task),
                    );
                }
            }
        }
        if is_hand_back || r["handed_back"] == true {
            let lock = format!("{} input", s(&node["id"]));
            self.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent));
            self.bump();
        }
        if let (Some(data), Some(fname)) = (r["data"].as_str(), r["name"].as_str()) {
            let path =
                self.save_file(fname, &b64::decode(data).ok_or("the device sent a broken file")?, &s(&node["kind"]));
            r = json!({ "text": format!("{}Saved at {}", r["text"].as_str().map(|t| format!("{t}\n")).unwrap_or_default(), path.display()) });
        }
        Ok(r)
    }

    fn run_objects_tool(&self, a: &Value) -> Result<String, String> {
        let (act, id) = (s(&a["action"]).trim().to_string(), a["id"].as_i64().unwrap_or(0));
        if matches!(act.as_str(), "put" | "update" | "delete") && (s(&a["kind"]).trim().eq_ignore_ascii_case("life_goal") || (id > 0 && self.db.get("select 1 from objects where id=? and kind='life_goal'", args!(id)).is_some())) {
            return Err("Refused: Long-Term Goals (life_goal) are strictly human-authored and can only be created or edited directly by the owner.".into());
        }
        if matches!(act.as_str(), "put" | "update") && (s(&a["kind"]).trim().eq_ignore_ascii_case("bug_class") || (id > 0 && self.db.get("select 1 from objects where id=? and kind='bug_class'", args!(id)).is_some())) { return self.handle_bug_class_object_tool(a); }
        if act == "put" && s(&a["kind"]).trim().eq_ignore_ascii_case("project_lineage") { return self.handle_project_lineage_object_tool(a); }
        match act.as_str() {
            "" | "list" | "search" => Ok(serde_json::to_string(&ops::list_objects(self, &s(&a["kind"]), &s(&a["scope"]), &s(&a["status"]), &s(&a["query"]), a["limit"].as_i64().unwrap_or(50))).unwrap_or_default()),
            "put" => ops::put_object(self, a).map(|v| v.to_string()),
            "update" => ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a).map(|v| v.to_string()),
            "delete" => {
                let id = a["id"].as_i64().ok_or("give object id")?;
                if self.db.get("select 1 from objects where id=? and kind='approval_allow'", args!(id)).is_some() { return Err("Refused: approval_allow cannot be deleted via objects tool.".into()); }
                ops::delete_object(self, id).map(|()| "Deleted object.".into())
            }
            "feedback" => ops::report_feedback(self, &s(&a["category"]), &s(&a["title"]), &s(&a["detail"]), &s(&a["component"])).map(|v| format!("Logged privacy-scrubbed Hive feedback #{}.", v["id"])),
            other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
        }
    }

    /// Run a gated `ui` tool action (such as `publish_addon`) for an external connected harness through the same one-way-door approval gate as native Hive workers.
    pub fn run_gated_ui_action(self: &Arc<Self>, args: &Value, session: &str, task_hint: i64) -> Result<Value, String> {
        let sname = session.trim();
        if !sname.is_empty() { self.fence_external_session(sname)?; }
        let (aid, resolved_tid) = if sname.is_empty() {
            (0, 0)
        } else {
            ops::resolve_active_session_task(self, sname)
                .map(|(tid, aid)| (aid, tid))
                .or_else(|| ops::resolve_session_agent(self, sname))
                .unwrap_or((0, 0))
        };
        if aid > 0 { self.fence_external_agent(aid)?; }
        let tid = if task_hint > 0 { task_hint } else { resolved_tid };
        if tid > 0 { self.fence_external_task(tid)?; }
        let res = self.tool_inner_opts("ui", args, aid, tid, false)?;
        if let Some(txt) = res.as_str() {
            Ok(serde_json::from_str::<Value>(txt).unwrap_or_else(|_| json!({"ok": true, "text": txt})))
        } else {
            Ok(res)
        }
    }

    fn run_ui_tool(&self, a: &Value) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "publish_app" => ops::save_app(self, a).map(|v| format!("Published app '{}' at /app/{}. Share via Hive → Apps.", s(&v["title"]), s(&v["slug"]))),
            "update_app_meta" => ops::update_app_meta(self, &s(&a["slug"]), a).map(|v| v.to_string()),
            "publish_addon" => ops::publish_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "list_apps" => Ok(serde_json::to_string(&ops::list_apps(self)).unwrap_or_default()),
            "export_addon" => ops::export_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "search_addons" => Ok(ops::search_addons(self, &s(&a["query"])).to_string()),
            "install_addon" => ops::install_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "settings_catalog" => Ok(crate::db::settings_catalog::catalog(self).to_string()),
            other => Err(format!("Unknown ui action '{other}' (use publish_app|update_app_meta|publish_addon|list_apps|export_addon|search_addons|install_addon|settings_catalog).")),
        }
    }

    pub(crate) fn launch_agent_tool(self: &Arc<Self>, a: &Value, origin_task: i64) -> Result<String, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for launch_agent.".into()); }
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "folder": s(&a["folder"]), "project": s(&a["project"]), "estimated_mins": a["estimated_mins"]});
        for k in ["provider", "model", "effort", "execution_target", "verify_cmd"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
        if a["auto_failover"].is_boolean() { req["auto_failover"] = a["auto_failover"].clone(); }
        if a["nodes"].as_array().is_some_and(|v| !v.is_empty()) { req["nodes"] = a["nodes"].clone(); }
        if !a["depends_on"].is_null() { req["depends_on"] = a["depends_on"].clone(); }
        super::model_routing::apply_origin_runtime(self, &mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "provider": started["provider"], "model": started["model"], "effort": started["effort"], "url": format!("hive://task/{}", started["id"])}).to_string())
    }

    fn schedule_task_tool(self: &Arc<Self>, a: &Value, origin_task: i64) -> Result<String, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for schedule_task.".into()); }
        let now_ms = now();
        let delay = a["delay_minutes"].as_i64().unwrap_or(0).clamp(0, 525_600);
        let run_at_ms = Self::parse_schedule_ms(&a["run_at"], now_ms);
        if run_at_ms <= now_ms && delay <= 0 {
            return Err("Give a future run_at (ISO-8601 with timezone or +30m/+2h/+1d) or delay_minutes > 0.".into());
        }
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "run_at": a["run_at"], "delay_minutes": delay, "repeat_every_mins": a["repeat_every_mins"].as_i64().unwrap_or(0), "approved_draft": a["approved_draft"].as_bool().unwrap_or(false), "folder": s(&a["folder"]), "project": s(&a["project"]), "estimated_mins": a["estimated_mins"]});
        super::model_routing::apply_origin_runtime(self, &mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "run_at": started["run_at"], "delay_minutes": started["delay_minutes"], "repeat_every_mins": started["repeat_every_mins"]}).to_string())
    }
}
