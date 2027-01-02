//! Device tool enumeration, remote node RPC calls, and logged tool execution wrappers.
use super::super::{list, list_values, node_online, Hive, PHONE_ID};
use crate::{args, db::now, ops, tools};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

const MAX_LOG_ARG_STR_BYTES: usize = 4096;

fn redact_large_log_args(v: &Value) -> Value {
    match v {
        Value::String(st) if st.len() > MAX_LOG_ARG_STR_BYTES => {
            json!(format!("[omitted {} bytes]", st.len()))
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_large_log_args).collect()),
        Value::Object(map) => Value::Object(
            map.iter().map(|(k, val)| (k.clone(), redact_large_log_args(val))).collect(),
        ),
        _ => v.clone(),
    }
}

impl Hive {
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
        self.call_device_tool_with_key(tool, args, session, "")
    }

    pub fn call_device_tool_with_key(self: &Arc<Self>, tool: &str, args: &Value, session: &str, call_key: &str) -> Result<(String, Vec<String>), String> {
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
        let call_args = if !call_key.trim().is_empty() && args.is_object() {
            let mut m = args.clone();
            m["_call_key"] = json!(call_key.trim());
            m
        } else {
            args.clone()
        };
        let (ok, text, images) = self.run_tool_opts(name, &call_args, aid, tid, false);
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

    pub fn cancel_device_call(&self, call_key: &str) -> bool {
        let key = call_key.trim();
        if key.is_empty() {
            return false;
        }
        self.cancelled_device_calls.lock().unwrap().insert(key.to_string());
        let call_id = self.active_device_calls.lock().unwrap().get(key).copied();
        if let Some(id) = call_id {
            self.db.run("update calls set status='cancelled', args='{}' where id=? and status in ('queued','sent','running')", args!(id));
            self.bump();
            return true;
        }
        false
    }

    pub fn call_node(&self, node: &Value, tool: &str, args: &Value, agent: i64, secs: u64) -> Result<Value, String> {
        let (id, kind) = (s(&node["id"]), s(&node["kind"]));
        let call_key = args.get("_call_key").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let mut clean_args = args.clone();
        if let Some(obj) = clean_args.as_object_mut() {
            obj.remove("_call_key");
        }
        if !call_key.is_empty() && self.cancelled_device_calls.lock().unwrap().remove(&call_key) {
            return Err(format!("{tool} was cancelled after client timeout."));
        }
        if id == PHONE_ID && !hive_protocol::phone::connected() && self.wait_until(3_000, || hive_protocol::phone::connected().then_some(())).is_none() {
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
        if !call_key.is_empty() && self.cancelled_device_calls.lock().unwrap().remove(&call_key) {
            return Err(format!("{tool} was cancelled after client timeout."));
        }
        let call = self.db.run("insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)", args!(id, tool, clean_args, agent, now()));
        if !call_key.is_empty() {
            self.active_device_calls.lock().unwrap().insert(call_key.clone(), call);
        }
        self.bump();
        let done = self.wait_until(secs * 1000, || {
            self.db
                .get("select status, result from calls where id=? and status in ('done','cancelled')", args!(call))
                .map(|r| (s(&r["status"]), s(&r["result"])))
        });
        if !call_key.is_empty() {
            self.active_device_calls.lock().unwrap().remove(&call_key);
            self.cancelled_device_calls.lock().unwrap().remove(&call_key);
        }
        self.db.run("update calls set args='{}' where id=?", args!(call));
        match done {
            Some((st, _)) if st == "cancelled" => Err(format!("{tool} was cancelled after client timeout.")),
            Some((_, r)) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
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
        let call_start_seq = self.last_success_seq(agent);
        let (id, arguments) = (crate::util::random(12), if name.contains("password") { json!({}) } else { a.clone() });
        let edit_meta = hive_protocol::edit_diff::is_edit_tool(name).then(|| {
            let (p, low) = (hive_protocol::edit_diff::extract_edit_path(&arguments), name.to_ascii_lowercase());
            let (d, add, rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, &arguments, low.starts_with("write") || low.ends_with("_put_file") || low == "create_file", "");
            (p, d, add, rem)
        });
        let log_arguments = redact_large_log_args(&arguments);
        let rec = |st: &str, out: &str| {
            let mut row = json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":log_arguments,"status":st,"output":out});
            if let Some((ref p, ref d, add, rem)) = edit_meta {
                if !p.is_empty() { row["path"] = json!(p); }
                if add > 0 || rem > 0 { row["added"] = json!(add); row["removed"] = json!(rem); }
                if !d.is_empty() {
                    row["diff"] = if d.len() > 4096 { json!(format!("[omitted {} bytes]", d.len())) } else { json!(d) };
                }
            }
            self.log(agent, task, 0, "tool-item", &row.to_string());
        };
        rec("inProgress", "");
        let is_remote_put = matches!(name, "mac_put_file" | "windows_put_file");
        let is_remote_shell = matches!(name, "mac_shell" | "windows_shell");
        let ev_cmd = if matches!(name, "vm_shell" | "mac_shell" | "windows_shell") { s(&a["command"]) } else if is_remote_put { s(&a["path"]) } else { name.into() };
        let (ok, mut text, images) = match self.tool_inner_opts(name, a, agent, task, check_node).and_then(|v| if v["error"].is_null() { Ok(v) } else { Err(s(&v["error"])) }) {
            Ok(v) => {
                self.record_evidence_for_epoch(agent, call_epoch, is_remote_put, &ev_cmd, None);
                if is_remote_shell && hive_rules::is_remote_shell_mutating(&ev_cmd) {
                    if let Some(rfolder) = hive_rules::extract_remote_repo_folder(&ev_cmd, &self.task_folder(task)) {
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
                    self.record_evidence_for_call(agent, call_epoch, call_start_seq, false, &ev_cmd, Some(format!("{name}: {}", short(&e, 200))));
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::hive::Engine;

    #[test]
    fn large_mac_put_file_args_are_redacted_in_tool_item_logs_and_cleared_in_calls() {
        let dir = std::env::temp_dir().join(format!("hive-devcall-redact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Arc::new(Hive::new(
            Db::open(":memory:"), dir.clone(), None,
            Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new(),
        ));
        let ts = now();
        hive.db.run(
            "insert into nodes(id,kind,name,tools,seen) values('mac-redact','mac','Mac',?,?)",
            args!(json!([{"name":"mac_put_file"}]).to_string(), ts),
        );
        let h_bg = Arc::clone(&hive);
        let worker = std::thread::spawn(move || {
            let row = h_bg.wait_until(3000, || {
                h_bg.db.get("select id, length(args) as alen from calls where node='mac-redact' and status='queued' order by id desc limit 1", &[])
            }).unwrap();
            assert!(row["alen"].as_i64().unwrap_or(0) > 300_000);
            h_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"wrote file"}).to_string(), row["id"].clone()));
            h_bg.bump();
            row["id"].as_i64().unwrap()
        });
        let big_b64 = "A".repeat(300_000);
        let aid = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','ext:redact','idle',?,?)",
            args!(ts, ts),
        );
        let (ok, text, _) = hive.run_tool_opts(
            "mac_put_file",
            &json!({"path": "/tmp/blob.bin", "content": big_b64, "nested": [{"data": "B".repeat(5_000)}]}),
            aid, 0, false,
        );
        let call_id = worker.join().unwrap();
        assert!(ok && text == "wrote file", "ok={ok} text={text}");
        let args_after = s(&hive.db.get("select args from calls where id=?", args!(call_id)).unwrap()["args"]);
        assert_eq!(args_after, "{}");
        let rows = hive.db.all("select text from log where who='tool-item' order by id asc", &[]);
        assert_eq!(rows.len(), 2);
        for r in rows {
            let raw = s(&r["text"]);
            assert!(raw.len() < 32_000, "tool-item log must not embed raw multi-MB payload: len={}", raw.len());
            let v: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(s(&v["arguments"]["path"]), "/tmp/blob.bin");
            assert_eq!(s(&v["arguments"]["content"]), "[omitted 300000 bytes]");
            assert_eq!(s(&v["arguments"]["nested"][0]["data"]), "[omitted 5000 bytes]");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
