//! Tool dispatch, device-node preflight & locking, spill-to-disk output capping, and file persistence.
use crate::args;
use crate::codex::tool_result;
use crate::db::now;
use crate::hive::{list, list_values, Hive, PHONE_ID};
use crate::ops::{self, Actor, Role};
use crate::tools;
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

impl Hive {
    // ---- locks: tools that share a lock are used by one agent at a time ----

    pub(crate) fn take_lock(&self, name: &str, agent: i64) -> Result<(), String> {
        let got = self.wait_until(120_000, || {
            let mut l = self.locks.lock().unwrap();
            match l.get(name) {
                Some((holder, _)) if *holder != agent => None,
                _ => { l.insert(name.to_string(), (agent, now())); Some(()) }
            }
        });
        got.ok_or_else(|| {
            let holder = self.locks.lock().unwrap().get(name).map(|x| x.0).unwrap_or(0);
            format!("The {name} is in use by task {}; it frees up when that worker's turn ends. Try again, or handoff to that task.", self.holder(holder))
        })
    }

    /// "#12 Its title": the task an agent is on, for lock messages.
    fn holder(&self, agent: i64) -> String {
        self.db.get("select t.id, t.title from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent))
            .map(|r| format!("#{} {}", r["id"], s(&r["title"]))).unwrap_or_default()
    }

    /// Lock files in Hive's checkout for a worker, all or none: workers share the checkout, and none edits a file another holds.
    fn lock_files(&self, files: &[String], agent: i64) -> Result<Value, String> {
        let root = self.repo.as_ref().map(|r| format!("{}/", r.display())).unwrap_or_default();
        let files: Vec<String> = files.iter().map(|f| f.trim().strip_prefix(root.as_str()).unwrap_or(f.trim()).trim_start_matches("./").to_string())
            .filter(|f| !f.is_empty()).collect();
        if files.is_empty() { return Err("Name the files to lock.".into()); }
        let mut locks = self.locks.lock().unwrap();
        if let Some((file, holder)) = files.iter().find_map(|f| locks.get(&format!("file {f}")).filter(|h| h.0 != agent).map(|h| (f.clone(), h.0))) {
            drop(locks);
            return Err(format!("{file} is locked by task {}; it frees up when that worker's turn ends. Wait and lock it again, or handoff to that task.", self.holder(holder)));
        }
        for f in &files { locks.insert(format!("file {f}"), (agent, now())); }
        drop(locks);
        self.bump();
        Ok(json!(format!("Locked {}. No other worker can lock them until your turn ends.", files.join(", "))))
    }

    /// An agent's turn ended: its locks go. A Mac whose own pointer and keyboard it may have had goes back to the owner first, and
    /// its lock with it (unless the agent's next turn has used the Mac since).
    pub(crate) fn release_all(self: &Arc<Self>, agent: i64) {
        let (t0, mut macs) = (now(), vec![]);
        self.locks.lock().unwrap().retain(|lock, v| {
            if v.0 != agent { return true; }
            let mac = lock.strip_suffix(" input").and_then(|id| self.db.get("select * from nodes where id=? and kind='mac'", args!(id)));
            mac.map(|node| macs.push((lock.clone(), node))).is_some()
        });
        for (lock, node) in macs {
            let me = self.clone();
            std::thread::spawn(move || {
                me.call_node(&node, "mac_hand_back", &json!({}), agent, 30).ok();
                me.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent && v.1 <= t0));
                me.bump();
            });
        }
        self.bump();
    }

    pub fn locks(&self) -> Value {
        json!(self.locks.lock().unwrap().iter().map(|(k, v)| json!({ "lock": k, "agent": v.0, "since": v.1 })).collect::<Vec<_>>())
    }

    // ---- devices: each declares its tools; calls wait in the calls table until the device takes and answers them ----

    /// The device kinds Hive knows, for the orchestrator.
    pub(crate) fn kinds(&self) -> Vec<String> {
        let mut k = vec!["vm".to_string()];
        if self.repo.is_some() { k.push("hive".into()); }
        k.extend(self.db.all("select distinct kind from nodes order by kind", &[]).iter().map(|r| s(&r["kind"])));
        k
    }

    /// Strictly the node kinds granted to this task (defaulting to ["vm"] when unspecified).
    /// Keeps every worker's tool catalog lean (<15 tools) and enforces least privilege.
    pub(crate) fn task_kinds(&self, task: &Value) -> Vec<String> {
        let kinds = list(&task["nodes"]);
        if kinds.is_empty() { vec!["vm".into()] } else { kinds }
    }

    /// Tools a worker on these granted node kinds gets: core worker tools + strictly those devices' tools.
    pub(crate) fn tools_for(&self, kinds: &[String]) -> Vec<Value> {
        const HIDDEN: &[&str] = &["browser_type_password", "mac_type_password", "windows_type_password", "mac_hand_back", "mac_restore_phone_passcode"];
        let mut out: Vec<Value> = tools::worker(kinds);
        let mut names: HashSet<String> = out.iter().map(|t| s(&t["name"])).collect();
        for n in self.db.all("select kind, tools from nodes order by seen desc", &[]) {
            if !kinds.contains(&s(&n["kind"])) { continue; }
            for mut t in list_values(&n["tools"]) {
                let name = s(&t["name"]);
                if HIDDEN.contains(&name.as_str()) { continue; }
                if n["kind"] == "browser" {
                    t["inputSchema"]["properties"]["browser"] = json!({"type":"string", "description":"Browser device ID from browser_devices. Required when several browsers are online; use the same ID for every call involving its tabs."});
                }
                if names.insert(name) { out.push(t); }
            }
        }
        out
    }

    /// The device that declared this tool (the most recently seen one), and its declaration.
    fn device_for(&self, tool: &str) -> Option<(Value, Value)> {
        self.db.all("select id, kind, coalesce(display_name,name) as name, seen, tools from nodes order by seen desc", &[]).into_iter()
            .find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == tool).map(|t| (n.clone(), t)))
    }

    pub fn call_node(&self, node: &Value, tool: &str, args: &Value, agent: i64, secs: u64) -> Result<Value, String> {
        let (id, kind) = (s(&node["id"]), s(&node["kind"]));
        if id == PHONE_ID && !hive_phone::connected() {
            return Err("The iPhone is offline. Hive Phone needs to be open and connected before phone tools can run.".into());
        }
        let seen = || self.db.get("select seen from nodes where id=?", args!(id)).and_then(|n| n["seen"].as_i64()).unwrap_or(0);
        let here = || { let t = seen(); (t >= now() - 90_000).then_some(t) };
        if here().is_none() {
            // Fast preflight: if the device has been away >5 minutes, fail immediately instead of stalling 3 minutes.
            // If it was seen within 5 minutes (likely restarting into an update or switching networks), wait up to 30s.
            let wait_ms = if seen() >= now() - 300_000 { 30_000 } else { 0 };
            if wait_ms == 0 || self.wait_until(wait_ms, here).is_none() {
                return Err(format!("The owner's {kind} ({}) is offline, so {tool} can't run right now. Do the task another way, or end saying it needs to be online.", s(&node["name"])));
            }
        }
        let call = self.db.run("insert into calls(node, tool, args, agent_id, at) values(?,?,?,?,?)", args!(id, tool, args.clone(), agent, now()));
        self.bump();
        let done = self.wait_until(secs * 1000, || {
            self.db.get("select result from calls where id=? and status='done'", args!(call)).map(|r| s(&r["result"]))
        });
        self.db.run("update calls set args='{}' where id=?", args!(call)); // a typed password doesn't stay in the database
        match done {
            Some(r) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
            None => {
                self.db.run("update calls set status='timeout' where id=?", args!(call));
                Err(if here().is_none() { format!("The {kind} went offline during {tool} (it may be restarting into an update), so it may not have run: check, then try again.") }
                    else { format!("The {kind} didn't answer {tool} within {secs}s.") })
            }
        }
    }

    // ---- tool calls from agents (orchestrator read-only tools + worker scoped tools) ----

    pub(crate) fn run_orchestrator_tool(&self, name: &str, a: &Value) -> (bool, String, Vec<String>) {
        let res: Result<String, String> = match name {
            "inspect" => ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                .map(|v| serde_json::to_string(&v).unwrap_or_default()),
            "history" => {
                let before = a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX);
                Ok(serde_json::to_string(&self.history(&s(&a["query"]), &s(&a["project"]), before, 10)).unwrap_or_default())
            }
            "info" => ops::info(self, &s(&a["key"]), &s(&a["value"])),
            "memory" => ops::memory(self, a).map(|v| serde_json::to_string(&v).unwrap_or_default()),
            _ => Err(format!("Orchestrator agent is read-only for tool '{name}'; delegate execution to a worker.")),
        };
        match res {
            Ok(text) => (true, text, vec![]),
            Err(err) => (false, err, vec![]),
        }
    }

    pub(crate) fn tool(self: &Arc<Self>, params: &Value) -> Value {
        let name = s(&params["tool"]);
        let a = &params["arguments"];
        let tid = s(&params["threadId"]);
        if self.watchers.lock().unwrap().contains_key(&tid) {
            let (ok, text, images) = self.run_orchestrator_tool(&name, a);
            return tool_result(ok, &text, &images);
        }
        let agent_row = self.db.get("select * from agents where thread=?", args!(tid)).unwrap_or(json!({}));
        let (agent, task) = (agent_row["id"].as_i64().unwrap_or(0), agent_row["task_id"].as_i64().unwrap_or(0));
        let (ok, text, images) = self.run_tool(&name, a, agent, task);
        tool_result(ok, &text, &images)
    }

    /// Cap large inline tool outputs (Context Rot prevention): spill >6,000 chars to files/ and return preview + path.
    pub(crate) fn cap_tool_output(&self, name: &str, text: String) -> String {
        let chars = text.chars().count();
        if chars <= 6_000 { return text; }
        let path = self.save_file(&format!("{name}-output.txt"), text.as_bytes(), "tool");
        let preview: String = text.chars().take(5_000).collect();
        format!("{preview}\n\n[Output truncated: full {chars} chars saved at {}. Inspect with shell/grep/head/tail if needed.]", path.display())
    }

    /// A tool call, logged, as either engine answers it: whether it worked, its text, and its images (data URLs).
    pub(crate) fn run_tool(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> (bool, String, Vec<String>) {
        let id = crate::api::random(12);
        let arguments = if name.contains("password") { json!({}) } else { a.clone() };
        let record = |status: &str, output: &str| self.log(agent, task, 0, "tool-item",
            &json!({"id": id, "type": "mcpToolCall", "tool": name, "arguments": arguments,
                "status": status, "output": output}).to_string());
        record("inProgress", "");
        match self.tool_inner(name, a, agent, task).and_then(|v| {
            if v["error"].is_null() { Ok(v) } else { Err(s(&v["error"])) }
        }) {
            Ok(v) => {
                if name != "sim" { self.record_evidence(agent, false, None); }
                let images: Vec<String> = v["images"].as_array().map(|i| i.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                for image in &images {
                    if let Some((header, encoded)) = image.split_once(",") {
                        let ext = match header {
                            "data:image/png;base64" => "png",
                            "data:image/jpeg;base64" => "jpg",
                            "data:image/webp;base64" => "webp",
                            _ => continue,
                        };
                        if let Some(bytes) = b64::decode(encoded) {
                            let path = self.save_file(&format!("{name}.{ext}"), &bytes, "agent");
                            if let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('-').next()) {
                                self.log(agent, task, 0, "image", &json!({"url": format!("api/files/{id}"), "tool": name}).to_string());
                            }
                        }
                    }
                }
                let raw = if v.is_string() { s(&v) } else { s(&v["text"]) };
                let text = self.cap_tool_output(name, raw);
                record("completed", &text);
                (true, text, images)
            }
            Err(e) => {
                if name != "sim" { self.record_evidence(agent, false, Some(format!("{name}: {}", short(&e, 200)))); }
                record("failed", &e);
                (false, e, vec![])
            }
        }
    }

    fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
        if task <= 0 { return Ok(()); }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else { return Ok(()); };
        if self.task_kinds(&trow).iter().any(|k| k == node) { return Ok(()); }
        Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator."))
    }

    pub(crate) fn tool_inner(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> Result<Value, String> {
        let actor = if agent == 0 && task == 0 { Actor::orchestrator() } else { Actor::worker(agent, task) };
        match name {
            "inspect" => {
                if !actor.is_control_plane() { return Err("Only the orchestrator agent can call inspect; workers use history or request_help.".into()); }
                return ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                    .map(|v| json!(serde_json::to_string(&v).unwrap_or_default()));
            }
            "browser_devices" => {
                self.require_node(task, "browser")?;
                return Ok(json!(serde_json::to_string(&self.db.all("select id, coalesce(display_name,name) as name, seen from nodes where kind='browser' order by seen desc", &[])).unwrap()));
            }
            "handoff" => {
                let to = a["task"].as_i64().ok_or("give the task id")?;
                return ops::handoff(self, actor, to, &s(&a["kind"]), &s(&a["text"])).map(|m| json!(m));
            }
            "request_help" => {
                return ops::request_help(self, actor, &s(&a["kind"]), &s(&a["text"]), &s(&a["node"])).map(|m| json!(m));
            }
            "history" => {
                let before = a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX);
                let rows = self.history(&s(&a["query"]), &s(&a["project"]), before, 10);
                return Ok(json!(serde_json::to_string(&rows).unwrap()));
            }
            "info" => return ops::info(self, &s(&a["key"]), &s(&a["value"])).map(|m| json!(m)),
            "memory" => return ops::memory(self, a).map(|v| json!(serde_json::to_string(&v).unwrap_or_default())),
            "type_password" => {
                let kind = match s(&a["kind"]).trim().to_ascii_lowercase().as_str() {
                    "" | "login" => "login",
                    "card" => "card",
                    other => return Err(format!("kind must be 'login' or 'card', got '{other}'")),
                };
                let (site, user, tool, field) = (s(&a["site"]), s(&a["username"]), s(&a["tool"]), s(&a["field"]));
                if kind == "card" {
                    if a["confirmed"] != true {
                        return Err("Payment card entry is a one-way door: confirm the item, total amount, and card with the owner first, then retry with confirmed=true.".into());
                    }
                    if field.trim().is_empty() {
                        return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into());
                    }
                }
                if tool.is_empty() {
                    return if kind == "card" { crate::vm::type_card_field(&site, &field).map(|m| json!(m)) }
                        else { crate::vm::type_password(&site, &user).map(|m| json!(m)) };
                }
                let target = match tool.as_str() {
                    "browser_type" => "browser_type_password",
                    "mac_type" | "mac_input" => "mac_type_password",
                    "windows_type" | "windows_input" => "windows_type_password",
                    _ => return Err("tool must be browser_type, mac_type/mac_input, or windows_type/windows_input".into()),
                };
                let mut args = serde_json::from_str::<Value>(&s(&a["args"])).ok().filter(Value::is_object).unwrap_or(json!({}));
                args["kind"] = json!(kind); args["site"] = json!(site); args["username"] = json!(user); args["field"] = json!(field);
                let r = self.tool_inner(target, &args, agent, task)?;
                return Ok(if r["error"].is_null() {
                    if kind == "card" { json!(format!("Typed saved card '{}' field '{field}' with {tool}.", if site.is_empty() { "default" } else { &site })) }
                    else { json!(format!("Typed the saved password for {site} with {tool}.")) }
                } else { r });
            }
            "lock" => return self.lock_files(&list(&a["files"]), agent),
            "sim" => {
                self.require_node(task, "hive")?;
                return ops::sim_op(self, actor, a);
            }
            "reinstall" => {
                self.require_node(task, "hive")?;
                return ops::reinstall(self, actor, a["sim_id"].as_i64().unwrap_or(0))
                    .map(|r| json!(r.message))
                    .map_err(|(_, _, _, e)| e);
            }
            "rule" => return ops::add_rule(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"])).map(|r| json!(format!("Saved as R{r}."))),
            "page_code" => {
                self.require_node(task, "browser")?;
                return ops::set_page_code(self, a["rule"].as_i64().unwrap_or(0), &s(&a["css"]), &s(&a["js"])).map(|m| json!(m));
            }
            _ => {}
        }
        if actor.role == Role::Orchestrator {
            return Err(format!("Orchestrator agent cannot invoke execution tool '{name}'; dispatch a worker instead."));
        }
        let selected = a["browser"].as_str().filter(|id| !id.is_empty());
        let internal_kind = match name {
            "browser_type_password" => Some("browser"),
            "mac_type_password" | "mac_hand_back" => Some("mac"),
            "windows_type_password" => Some("windows"),
            _ => None,
        };
        let (node, decl) = if name.starts_with("browser_") {
            let devices = self.db.all("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc", &[]);
            let cutoff = now() - 90_000;
            let online: Vec<Value> = devices.iter().filter(|n| n["seen"].as_i64().unwrap_or(0) > cutoff).cloned().collect();
            if selected.is_none() && online.len() > 1 {
                return Err("Choose a browser device ID with browser_devices and pass browser on every call; tab IDs belong to that browser.".into());
            }
            let pool = if selected.is_some() || online.is_empty() { devices } else { online };
            pool.into_iter().filter(|n| selected.is_none_or(|id| n["id"] == id))
                .find_map(|n| {
                    list_values(&n["tools"]).into_iter().find(|t| t["name"] == name)
                        .or_else(|| internal_kind.map(|_| json!({})))
                        .map(|t| (n, t))
                })
        } else if let Some(kind) = internal_kind {
            self.db.get("select id, kind, name, seen, tools from nodes where kind=? order by seen desc limit 1", args!(kind))
                .map(|n| {
                    let decl = list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).unwrap_or(json!({}));
                    (n, decl)
                })
        } else { self.device_for(name) }.ok_or(format!("Hive has no tool called {name}"))?;
        // Enforce capability boundary at runtime: a worker can only call devices granted to its task.
        self.require_node(task, &s(&node["kind"]))?;
        // Mobile Safari and native touch share the same phone, even with two workers: Safari takes the phone node's touch lock.
        if node["name"] == "Safari on iPhone" { self.take_lock(&format!("{PHONE_ID} touch"), agent)?; }
        // Screenshots change the Mac driver's shared target; takeover changes its
        // permission state. They must own the same lock as keyboard and mouse,
        // including when a connected device advertises an older tool list.
        let mac_input = node["kind"] == "mac" && matches!(name,
            "mac_screenshot" | "mac_take_over" | "mac_input" | "mac_click" | "mac_drag" |
            "mac_scroll" | "mac_key" | "mac_type" | "mac_type_password" | "mac_authenticate");
        if let Some(lock) = if mac_input { Some("input") } else { decl["lock"].as_str() } {
            self.take_lock(&format!("{} {lock}", s(&node["id"])), agent)?;
        }
        // Files cross with the call: vm_path's bytes go to the device, and a file the device sends back lands in Hive's files.
        let mut args = if matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password") {
            let mut safe = json!({ "kind": s(&a["kind"]), "site": s(&a["site"]), "username": s(&a["username"]), "field": s(&a["field"]) });
            if name == "browser_type_password" { safe["tab"] = a["tab"].clone(); safe["i"] = a["i"].clone(); }
            safe
        } else { a.clone() };
        if let Some(p) = a["vm_path"].as_str() {
            args["data"] = json!(b64::encode(&std::fs::read(p).map_err(|e| format!("couldn't read {p}: {e}"))?));
        }
        let secs = a["timeout"].as_u64().map(|t| t.clamp(1, 1800) + 15).or(decl["timeout"].as_u64()).unwrap_or(120);
        let mut r = self.call_node(&node, name, &args, agent, secs)?;
        if name == "browser_open" && r["error"].is_null() {
            let pbs = crate::memory::playbooks_for_host(&self.db, &s(&a["url"]));
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                for p in &pbs {
                    if let Some(pid) = p["id"].as_i64() { self.db.run("update memory set uses=uses+1 where id=? and tier='playbook'", args!(pid)); }
                }
                let base = r["text"].as_str().map(String::from).unwrap_or_else(|| r.to_string());
                r["text"] = json!(format!("{base}\n\n{hint}"));
            }
        }
        if name == "mac_apple" && r["error"].is_null() {
            let act = s(&a["action"]);
            if matches!(act.as_str(), "delete_reminder" | "delete_event") {
                let ext = s(&a["external_id"]);
                if !ext.is_empty() {
                    self.db.run("update tasks set external_ref='' where external_ref like ?", args!(format!("%:{ext}")));
                }
            } else if task > 0 {
                if let Some(ext) = r["external_id"].as_str().filter(|v| !v.is_empty()) {
                    let kind = r["apple_kind"].as_str().unwrap_or("reminder");
                    self.db.run("update tasks set external_ref=? where id=?", args!(format!("{kind}:{ext}"), task));
                }
            }
        }
        if name == "mac_hand_back" || (name == "mac_input" && a["action"] == "hand_back") {
            let lock = format!("{} input", s(&node["id"]));
            self.locks.lock().unwrap().retain(|l, v| !(*l == lock && v.0 == agent));
            self.bump();
        }
        if let (Some(data), Some(fname)) = (r["data"].as_str(), r["name"].as_str()) {
            let bytes = b64::decode(data).ok_or("the device sent a broken file")?;
            let path = self.save_file(fname, &bytes, &s(&node["kind"]));
            r = json!({ "text": format!("{}Saved at {}", r["text"].as_str().map(|t| format!("{t}\n")).unwrap_or_default(), path.display()) });
        }
        Ok(r)
    }

    pub fn save_file(&self, name: &str, data: &[u8], node: &str) -> PathBuf {
        let clean: String = name.chars().map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' }).collect();
        let id = self.db.run("insert into files(name, size, node, at) values(?,?,?,?)", args!(clean, data.len(), node, now()));
        let dir = self.state.join("files");
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join(format!("{id}-{clean}"));
        std::fs::write(&path, data).ok();
        self.bump();
        path
    }
}
