//! Loop circuit breaker, compiled pre-tool guards, one-way-door approval gate, and JIT rule injection.
use super::super::Hive;
use crate::{args, db::now, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

impl Hive {
    pub(super) fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
        if task <= 0 { return Ok(()); }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else { return Ok(()); };
        if self.task_kinds(&trow).iter().any(|k| k == node) { Ok(()) }
        else { Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator.")) }
    }

    fn check_loop_breaker(&self, agent: i64, sig: &str) -> Result<(), String> {
        if agent <= 0 { return Ok(()); }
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
        if agent <= 0 { return; }
        let mut loops = self.call_loops.lock().unwrap();
        let hist = loops.entry(agent).or_default();
        hist.push((sig, ok));
        if hist.len() > 8 { hist.drain(0..hist.len() - 8); }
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
            self.db.all("select target_app, target_url, detail from approvals where task_id=? and status in ('approved','used') and action in ('publish_action','outbound_message') and decided_at>=? order by decided_at desc limit 10", args!(task, since))
        } else {
            self.db.all("select target_app, target_url, detail from approvals where status in ('approved','used') and action in ('publish_action','outbound_message') and decided_at>=? order by decided_at desc limit 10", args!(since))
        };
        rows.iter().any(|r| {
            let (rh, ra) = (norm_host(&s(&r["target_url"])), s(&r["target_app"]).trim().to_ascii_lowercase());
            if !req_host.is_empty() {
                (!rh.is_empty() && rh == req_host) || (rh.is_empty() && s(&r["detail"]).to_ascii_lowercase().contains(&req_host))
            } else { !ra.is_empty() && ra == req_app }
        })
    }

    pub(super) fn tool_inner_opts(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let mut owned_args;
        let a = if name == "rename_session" && a["task"].as_i64().unwrap_or(0) <= 0 && task > 0 {
            owned_args = a.clone();
            if let Some(m) = owned_args.as_object_mut() { m.insert("task".into(), json!(task)); }
            &owned_args
        } else { a };
        let loop_sig = crate::util::hash(&format!("{name}:{a}"));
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
        if let Some(err) = self.check_mac_background_window_guard(name, a, agent) { return Err(err); }
        if let Some(err) = self.check_browser_localhost_upload_guard(name, a) { return Err(err); }
        if let Some((action, summary, target_app, target_url, preview, preview_html)) = self.classify_one_way_door_with_ctx(name, a) {
            let covered_by_outbound_grant = matches!(action, "publish_action" | "outbound_message")
                && self.has_recent_outbound_grant(task, &target_app, &target_url);
            if !covered_by_outbound_grant && !ops::is_always_allowed(self, name, action) {
                let ph = Self::one_way_hash(name, a);
                if !ops::consume_approval(self, &s(&a["approval_id"]), task, &ph) {
                    let detail = if !preview.trim().is_empty() {
                        preview
                    } else {
                        a["command"].as_str().map(str::to_owned).unwrap_or_else(|| if !target_url.is_empty() { target_url.clone() } else { a.to_string() })
                    };
                    let exec_json = if Self::is_direct_exec_tool(name) {
                        let silent = matches!(action, "restart_hive" | "rename_session") || a["direct_exec"] == true;
                        json!({"tool": name, "args": Self::clean_one_way_args(a), "silent": silent}).to_string()
                    } else { String::new() };
                    let purpose = self.approval_purpose(task, name, a);
                    let row = ops::create_approval_with_context(self, (task, agent), (name, action), (&summary, &detail, &ph), (&target_app, &target_url), &preview_html, &exec_json, ("", "", &purpose));
                    let aid = s(&row["id"]);
                    self.record_created_approval(agent, &aid);
                    let extra = if matches!(action, "publish_action" | "outbound_message") {
                        " Before the owner approves, make sure the approval popup renders the exact recipients/audience, subject, and full body or HTML (`preview` + `preview_html` via `request_help(kind=\"approval\", ...)` or on the tool call)."
                    } else if !exec_json.is_empty() {
                        " When the owner clicks Approve once, Hive will execute this exact command directly."
                    } else { "" };
                    return Err(format!("Blocked one-way door [approval={aid}]: {summary}.{extra} Wait for the owner to respond in the floating approval popup (do NOT create a duplicate Workspace choice card), then retry with approval_id=\"{aid}\"."));
                }
            }
        }
        let mut res = self.tool_dispatch(name, a, agent, task, check_node);
        self.record_loop_call(agent, loop_sig, res.is_ok());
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
}
