//! Remote device/node tool routing, input locking, browser tab tracking, and post-call enrichment.
use super::super::{list_values, Hive, PHONE_ID};
use crate::{args, db::now, ops::{Actor, Role}};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

impl Hive {
    pub(super) fn dispatch_node_tool(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool, actor: Actor) -> Result<Value, String> {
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
        if check_node { self.require_node(task, &s(&node["kind"]))?; }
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
                safe["tab"] = a["tab"].clone(); safe["i"] = a["i"].clone();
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
                if owner_task > 0 { self.register_agent_tab_with_url(owner_task, &s(&node["id"]), tid, &open_url, a["keep_open"] == true); }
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
                for p in &pbs { if let Some(pid) = p["id"].as_i64() { self.db.run("update memory set uses=uses+1 where id=? and tier='playbook'", args!(pid)); } }
                extras.push(hint);
            }
            let saved = crate::cred::matching_logins(&s(&a["url"]));
            if !saved.is_empty() {
                let list = saved.iter().map(|(h, u)| if u.is_empty() { h.clone() } else { format!("{h} ({u})") }).collect::<Vec<_>>().join(", ");
                extras.push(format!("Saved vault login(s) for this site: {list}. If sign-in is needed, fill the username with browser_type and blind-fill the password with type_password(kind=\"login\", site=\"...\", username=\"...\", tool=\"browser_type\", args='{{\"tab\":T,\"i\":N,\"enter\":true}}')."));
            } else if let Some(h) = self.auth_sso_browser_hint(name, &s(&a["url"]), "") { extras.push(h); }
            if !extras.is_empty() {
                r["text"] = json!(format!("{}\n\n{}", r["text"].as_str().map(String::from).unwrap_or_else(|| r.to_string()), extras.join("\n\n")));
            }
        }
        if name == "mac_apple" && r["error"].is_null() {
            let act = s(&a["action"]);
            if matches!(act.as_str(), "delete_reminder" | "delete_event") && !s(&a["external_id"]).is_empty() {
                self.db.run("update tasks set external_ref='' where external_ref like ?", args!(format!("%:{}", s(&a["external_id"]))));
            } else if task > 0 {
                if let Some(ext) = r["external_id"].as_str().filter(|v| !v.is_empty()) {
                    self.db.run("update tasks set external_ref=? where id=?", args!(format!("{}:{ext}", r["apple_kind"].as_str().unwrap_or("reminder")), task));
                }
            }
        }
        if is_hand_back || r["handed_back"] == true {
            let lock = format!("{} input", s(&node["id"]));
            self.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent));
            self.bump();
        }
        if let (Some(data), Some(fname)) = (r["data"].as_str(), r["name"].as_str()) {
            let path = self.save_file(fname, &b64::decode(data).ok_or("the device sent a broken file")?, &s(&node["kind"]));
            r = json!({ "text": format!("{}Saved at {}", r["text"].as_str().map(|t| format!("{t}\n")).unwrap_or_default(), path.display()) });
        }
        Ok(r)
    }
}
