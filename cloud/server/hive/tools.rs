//! HTTP MCP server handler, device/orchestrator tool dispatch, one-way door approvals, and loop breaker.
use super::{end_schema, list, list_values, node_online, Hive, PHONE_ID};
use crate::{args, db::now, ops::{self, Actor, Role}, tools};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
impl Hive {
    pub fn mcp(self: &Arc<Self>, token: &str, m: &Value) -> Result<Option<Value>, String> {
        let agent = self.mcp.lock().unwrap().get(token).copied().ok_or("no such agent")?;
        if agent == 0 {
            return Ok(hive_protocol::mcp::answer(m, "", || tools::orchestrator().iter().map(tools::for_mcp).collect(), |n, a| self.run_orchestrator_tool(n, a)));
        }
        let task = self.db.get("select t.* from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent)).unwrap_or(json!({}));
        let tid = task["id"].as_i64().unwrap_or(0);
        let tools = || {
            let mut t: Vec<Value> = self.tools_for(&self.task_kinds(&task)).iter().map(tools::for_mcp).collect();
            let mut es = end_schema();
            if let Some(p) = es["properties"].as_object_mut() {
                p.insert("outcome".into(), json!({"type":"string","description":"Direct verified result in 1-3 truly short, scannable lines (first <=12 words state the concrete deliverable/status; zero prose walls or chronological setup). Put screenshots (`![caption](/abs/path/to/shot.png)` auto-uploaded to `/api/files/<id>`, or verified `/api/files/<id>`) and preview links directly visible above any <details>—NEVER hide images inside <details> or invent un-uploaded `/api/files/...` paths. Use <details> only for genuinely long secondary technical reference (tables, paths, hashes, raw logs); omit <details> when brief."}));
                p.insert("session_title".into(), json!({"type":"string","description":"Optional concise 2-4 word noun-phrase name for this Agent Session's role/workspace when unnamed — NEVER an imperative task sentence starting with Fix/Add/Explain/Switch."}));
                p.insert("options".into(), json!({"type":"array","description":"Required 1-4 clickable options when pausing for owner approval/input (done=false): [{label, detail?, recommended?, preference_key?, preference_value?}] (also put full proposal/plan in outcome)","items":{"type":"object"}}));
                p.insert("fields".into(), json!({"type":"array","description":"Optional structured multi-field review inputs (preferred for 2+ decisions/parameters): [{id, label, kind:'choice'|'text'|'toggle'|'confirm', options?, default?, placeholder?, hint?, required?}]","items":{"type":"object"}}));
                p.insert("influences".into(), json!({"type":"array","description":"Optional behavioral-delta disclosures ONLY when an injected rule or memory actually changed what you would have done [{kind:'rule'|'memory', id, title?, default_action, changed_to}]","items":{"type":"object"}}));
            }
            es["additionalProperties"] = json!(true);
            t.push(json!({"name":"end_turn","description":"Say how your turn ended; call as your last action ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified (or done=false with concise 1-sentence why/need and structured options[]/fields[] after wiring interactive visual option diagrams/buttons via ui(action='task_view') calling hive.action({kind:'clarify',option_index,choice,detail})).","inputSchema":es}));
            t
        };
        Ok(hive_protocol::mcp::answer(m, "", tools, |name, a| {
            if name != "end_turn" { return self.run_tool(name, a, agent, tid); }
            if !a["done"].is_boolean() { return (false, "Give done (true/false), with outcome or why+need.".into(), vec![]); }
            if let Some(infs) = a["influences"].as_array().filter(|x| !x.is_empty()) {
                crate::db::catchup_view::record_influences(self, agent, tid, "end_turn", infs);
            }
            let st = s(&a["session_title"]);
            if !st.trim().is_empty() && tid > 0 { ops::refine_initial_session_title(self, tid, &st); }
            self.last.lock().unwrap().insert(agent, json!({"done":a["done"],"reply":s(&a["reply"]),"outcome":s(&a["outcome"]),"why":s(&a["why"]),"need":s(&a["need"]),"options":a["options"],"fields":a["fields"],"human_required":a["human_required"]}).to_string());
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
        let (aid, tid) = ops::resolve_active_session_task(self, sname).map(|(t, a)| (a, t))
            .or_else(|| ops::resolve_session_agent(self, sname))
            .unwrap_or_else(|| (self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'idle',?,?)", args!(sname, now(), now())), 0));
        let had_dev_lock = self.locks.lock().unwrap().iter().any(|(k, (h, _))| *h == aid && !k.starts_with("file "));
        let (ok, text, images) = self.run_tool_opts(name, args, aid, tid, false);
        let hand_back = args["action"].as_str() == Some("hand_back") || name == "mac_hand_back";
        if hand_back { ops::expire_takeover_approvals(self, aid); }
        if hand_back || (!had_dev_lock && name != "mac_take_over") {
            self.locks.lock().unwrap().retain(|k, (h, _)| *h != aid || k.starts_with("file "));
            self.bump();
        }
        if ok && name == "mac_take_over" {
            self.notify_agent_event(aid, tid, "mac_take_over", "Owner approved native mouse & keyboard control — live now (auto-closes after 45s idle); act immediately and call mac_input(action=\"hand_back\") as soon as you finish.");
        }
        if ok { Ok((text, images)) } else { Err(text) }
    }
    pub fn call_node(&self, node: &Value, tool: &str, args: &Value, agent: i64, secs: u64) -> Result<Value, String> {
        let (id, kind) = (s(&node["id"]), s(&node["kind"]));
        if id == PHONE_ID && !hive_phone::connected() { return Err("The iPhone is offline. Open Hive Phone first.".into()); }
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
    pub(crate) fn run_orchestrator_tool(self: &Arc<Self>, name: &str, a: &Value) -> (bool, String, Vec<String>) {
        let id = crate::api::random(12);
        let rec = |st: &str, out: &str| self.log(0, 0, 0, "tool-item", &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":a,"status":st,"output":short(out, 2000)}).to_string());
        rec("inProgress", "");
        let res = match name {
            "inspect" => ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"])).map(|v| self.annotate_inspect_coordinator(v).to_string()),
            "history" => Ok(serde_json::to_string(&self.history(&s(&a["query"]), &s(&a["project"]), a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX), 10)).unwrap_or_default()),
            "memory" => ops::memory(self, a).map(|v| v.to_string()),
            "objects" => self.run_objects_tool(a),
            "manage_worker" => {
                let (act, tid) = (s(&a["action"]), a["task"].as_i64().unwrap_or(0));
                match act.trim() {
                    "check_in" => {
                        let t = s(&a["text"]);
                        let msg = if t.trim().is_empty() { "Orchestrator check-in: call report_progress with your current phase, progress, and any blockers." } else { &t };
                        self.message_task(tid, 0, msg, "orchestrator").map(|_| format!("Check-in sent to task #{tid}."))
                    }
                    "message" => self.message_task(tid, 0, &s(&a["text"]), "orchestrator").map(|_| format!("Sent message to task #{tid}.")),
                    "grant" => ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&a["nodes"])).map(|ns| {
                        let _ = self.message_task(tid, 0, "Orchestrator granted additional device nodes; updated tools are active.", "hive");
                        format!("Task #{tid} nodes: {}", ns.join(", "))
                    }),
                    "start" => self.start_now(tid).map(|_| format!("Started queued task #{tid}.")),
                    "drop" => { self.drop_task(tid); Ok(format!("Dropped task #{tid}.")) }
                    other => Err(format!("Unknown manage_worker action '{other}' (use check_in|message|grant|start|drop).")),
                }
            }
            "rule" => match s(&a["action"]).trim() {
                "" | "add" => ops::add_rule_in_folder(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]), &s(&a["folder"]), a["owner_confirmed_global"] == true, a["replaces"].as_i64().unwrap_or(0)).map(|(r, _, note)| { ops::set_rule_meta(self, r, &s(&a["check_cmd"]), &a["when"]); match note { Some(n) => format!("Saved as R{r}. {n}"), None => format!("Saved as R{r}.") } }),
                "update" => ops::update_rule(self, Actor::orchestrator(), a["id"].as_i64().unwrap_or(0), a["text"].as_str(), a["scope"].as_str()).map(|v| { let rid = v["id"].as_i64().unwrap_or(0); ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]); format!("Updated R{rid}.") }),
                "delete" => ops::delete_rule(self, Actor::orchestrator(), a["id"].as_i64().unwrap_or(0)).map(|_| "Deleted rule.".into()),
                other => Err(format!("Unknown rule action '{other}' (use add|update|delete).")),
            },
            "lock" => self.lock_files(&list(&a["files"]), 0).map(|v| s(&v)),
            "reinstall" => ops::reinstall(self, Actor::orchestrator(), a["pull"].as_bool().unwrap_or(false)).map(|r| r.message),
            "launch_agent" => self.launch_agent_tool(a, 0),
            "schedule_task" => self.schedule_task_tool(a, 0),
            "life_coach" => crate::db::life_coach_ext::run_life_coach_tool(self, a),
            "ui" => {
                let tid = a["task"].as_i64().unwrap_or(0);
                if matches!(s(&a["action"]).trim(), "install_addon" | "publish_addon") {
                    self.tool_inner_opts("ui", a, 0, tid, false).map(|v| if v.is_string() { s(&v) } else { v.to_string() })
                } else {
                    self.run_ui_tool(a, tid)
                }
            }
            _ => Err(format!("Orchestrator agent cannot invoke tool '{name}'; delegate device execution to a worker.")),
        };
        match res {
            Ok(t) => { rec("completed", &t); (true, t, vec![]) }
            Err(e) => { rec("failed", &e); (false, e, vec![]) }
        }
    }
    pub(crate) fn run_tool(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64) -> (bool, String, Vec<String>) {
        self.run_tool_opts(name, a, agent, task, true)
    }
    fn run_tool_opts(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> (bool, String, Vec<String>) {
        let (id, arguments) = (crate::api::random(12), if name.contains("password") { json!({}) } else { a.clone() });
        let rec = |st: &str, out: &str| self.log(agent, task, 0, "tool-item", &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":arguments,"status":st,"output":out}).to_string());
        rec("inProgress", "");
        let ev_cmd = if matches!(name, "vm_shell" | "mac_shell" | "windows_shell") { s(&a["command"]) } else { name.into() };
        match self.tool_inner_opts(name, a, agent, task, check_node).and_then(|v| if v["error"].is_null() { Ok(v) } else { Err(s(&v["error"])) }) {
            Ok(v) => {
                self.record_evidence(agent, false, &ev_cmd, None);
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
                let mut text = if raw.chars().count() <= 6_000 { raw } else {
                    let path = self.save_file(&format!("{name}-output.txt"), raw.as_bytes(), "tool");
                    format!("{}\n\n[Output truncated: full {} chars saved at {}.]", raw.chars().take(5_000).collect::<String>(), raw.chars().count(), path.display())
                };
                if agent > 0 && task > 0 && name != "ui" {
                    let n = { let mut g = self.evidence.lock().unwrap(); let e = g.entry(agent).or_default(); e.calls_since_view += 1; e.calls_since_view };
                    if n % 25 == 0 && self.db.get("select coalesce(view_html,'') as v from tasks where id=?", args!(task)).is_some_and(|r| !s(&r["v"]).trim().is_empty()) {
                        text.push_str("\n[Hive: 25 tool calls since your last Workspace refresh — call ui(action=\"task_view\") if domain-native interactive data/controls changed, or ui(action=\"clear_view\") if the Workspace is no longer useful.]");
                    }
                }
                rec("completed", &text);
                (true, text, images)
            }
            Err(e) => {
                self.record_evidence(agent, false, &ev_cmd, Some(format!("{name}: {}", short(&e, 200))));
                rec("failed", &e);
                (false, e, vec![])
            }
        }
    }
    fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
        if task <= 0 { return Ok(()); }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else { return Ok(()); };
        if self.task_kinds(&trow).iter().any(|k| k == node) { Ok(()) }
        else { Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator.")) }
    }
    pub(super) fn classify_one_way_door(name: &str, a: &Value) -> Option<(&'static str, String)> {
        if name == "type_password" && s(&a["kind"]).trim().eq_ignore_ascii_case("card") {
            let site = s(&a["site"]);
            return Some(("payment_card", format!("Enter saved payment card for {}. This shares payment information.", if site.is_empty() { "the current site" } else { &site })));
        }
        if name == "mac_input" && s(&a["action"]).trim() == "authenticate" {
            let app = s(&a["app"]);
            let dest = if app.is_empty() { "this macOS auth prompt".into() } else { app };
            return Some((
                "mac_authenticate",
                format!("Enter your saved Mac admin password into {dest} (clicks 'Use Password...' if Touch ID is shown)."),
            ));
        }
        if name == "mac_apple" && matches!(s(&a["action"]).trim(), "delete_reminder" | "delete_event") {
            let act = s(&a["action"]);
            let kind = act.trim().trim_start_matches("delete_");
            let what = { let t = s(&a["title"]); if !t.is_empty() { format!(" '{t}'") } else { String::new() } };
            return Some(("delete_apple", format!("Delete Apple {kind}{what} from your synced devices.")));
        }
        if matches!(name, "mac_shell" | "windows_shell" | "vm_shell") {
            let cmd = s(&a["command"]);
            let where_lbl = match name { "mac_shell" => "Run on Mac", "windows_shell" => "Run on Windows", _ => "Run on VM" };
            let rm_targets = hive_protocol::rules::destructive_rm_targets(&cmd);
            let push = hive_protocol::rules::git_push_target(&cmd);
            let (drop_table, drop_db) = hive_protocol::rules::has_sql_drop(&cmd);
            let mut effects = Vec::new();
            if !rm_targets.is_empty() {
                effects.push(format!("Delete {} permanently (bypasses Trash).", short(&rm_targets.join(", "), 90)));
            }
            if push.as_ref().is_some_and(|(force, _)| *force) {
                effects.push("Force-push Git changes. This can overwrite remote history.".into());
            }
            if drop_table {
                effects.push("Drop a database table. This deletes its records.".into());
            }
            if drop_db {
                effects.push("Drop a database. This deletes all its tables and records.".into());
            }
            if let Some(why) = hive_protocol::rules::is_hive_restart_shell(&cmd) {
                if effects.is_empty() {
                    return Some(("restart_hive", format!("{where_lbl}: {why}.")));
                }
                effects.push(format!("{why}."));
            } else if let Some(why) = hive_protocol::rules::is_one_way_shell(&cmd) {
                if why.starts_with("outbound email/message") && effects.is_empty() {
                    return Some(("outbound_message", format!("{where_lbl}: {why}.")));
                }
                effects.push(format!("{why}."));
            }
            if !effects.is_empty() {
                return Some(("destructive_shell", format!("{where_lbl}: {}", effects.join(" "))));
            }
            if let Some((false, target)) = push {
                let dest = if target.is_empty() { String::new() } else { format!(" ({target})") };
                return Some(("git_push", format!("{where_lbl}: Push Git commits to remote{dest}. Remote branches, CI, and collaborators will see them.")));
            }
        }
        if name == "browser_js" {
            if let Some(summary) = hive_protocol::rules::classify_browser_js_publish(&s(&a["code"]), &s(&a["target_url"])) {
                return Some(("publish_action", summary));
            }
        }
        if matches!(name, "send_email" | "reply_or_forward_email" | "schedule_email" | "phone_send_sms") || name.ends_with("_send_message") {
            return Some(("outbound_message", hive_protocol::rules::format_outbound_tool_summary(name, a)));
        }
        if name == "ui" && s(&a["action"]).trim() == "install_addon" {
            return Some(("install_addon", format!("Install the Hive add-on '{}'. This adds external code to Hive.", s(&a["slug"]))));
        }
        if name == "ui" && s(&a["action"]).trim() == "publish_addon" {
            return Some(("publish_addon", format!("Publish Hive add-on '{}' to Marketplace (PII-scrubbed bundle).", s(&a["slug"]))));
        }
        if name == "rename_session" {
            let next = hive_protocol::short(s(&a["title"]).trim(), 90);
            if !next.is_empty() {
                return Some(("rename_session", format!("Rename session to \"{next}\"")));
            }
        }
        if a["one_way_door"] == true {
            let note = s(&a["approval_summary"]).trim().to_string();
            return Some(("one_way_door", if note.is_empty() { format!("Run {name}. The agent flagged this action as irreversible.") } else { note }));
        }
        None
    }
    pub(super) fn cache_ui_elements(&self, name: &str, a: &Value, output: &str) {
        if name == "browser_read" {
            let tab = a["tab"].as_i64().unwrap_or(0);
            if tab <= 0 { return; }
            let url = output.lines().nth(1).map(str::trim).filter(|l| l.starts_with("http")).unwrap_or("").to_string();
            let mut map = HashMap::new();
            let mut body_lines: Vec<&str> = Vec::new();
            let mut in_els = false;
            for (idx, line) in output.lines().enumerate() {
                if line.trim() == "Elements:" { in_els = true; continue; }
                if !in_els {
                    if idx >= 2 {
                        let t = line.trim();
                        if !t.is_empty() && body_lines.len() < 40 { body_lines.push(t); }
                    }
                    continue;
                }
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&body_lines.join("\n"), 1200);
            let key = format!("browser:{}:{tab}", s(&a["browser"]).trim());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 { g.clear(); }
            g.insert(key, (url, excerpt, map));
        } else if name == "browser_type" {
            let (tab, el_i, text) = (a["tab"].as_i64().unwrap_or(0), a["i"].as_i64().unwrap_or(0), s(&a["text"]));
            if tab <= 0 || el_i <= 0 || text.trim().is_empty() { return; }
            let br = s(&a["browser"]).trim().to_string();
            let mut g = self.ui_elements.lock().unwrap();
            let bkey = format!("browser:{br}:{tab}");
            let lbl = g.get(&bkey).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
                .and_then(|(_, _, els)| els.get(&el_i)).map(|(_, l)| l.clone()).unwrap_or_default();
            let low = lbl.to_ascii_lowercase();
            if ["password", "passcode", "secret", "cvv", "card number", "ssn"].iter().any(|k| low.contains(k)) { return; }
            let tkey = format!("typed:{br}:{tab}");
            g.entry(tkey).or_insert_with(|| (String::new(), String::new(), HashMap::new())).2.insert(el_i, (lbl, short(text.trim(), 4000)));
        } else if name == "mac_input" && s(&a["action"]).trim() == "read" {
            let app = s(&a["app"]).trim().to_string();
            if app.is_empty() { return; }
            let ctx = output.lines().next().map(str::trim).unwrap_or(&app).to_string();
            let mut map = HashMap::new();
            let mut text_lines: Vec<String> = Vec::new();
            for line in output.lines().skip(1) {
                if let Some((i, role, label)) = Self::parse_indexed_ui_line(line) {
                    if matches!(role.as_str(), "textArea" | "textField" | "staticText") && label.len() >= 12 && text_lines.len() < 12 {
                        text_lines.push(label.clone());
                    }
                    map.insert(i, (role, label));
                }
            }
            let excerpt = short(&text_lines.join("\n"), 1200);
            let key = format!("mac:{}", app.to_ascii_lowercase());
            let mut g = self.ui_elements.lock().unwrap();
            if g.len() > 64 { g.clear(); }
            g.insert(key, (ctx, excerpt, map));
        }
    }
    fn parse_indexed_ui_line(line: &str) -> Option<(i64, String, String)> {
        let rest = line.trim().strip_prefix('[')?;
        let close = rest.find(']')?;
        let idx: i64 = rest[..close].trim().parse().ok()?;
        let after = rest[close + 1..].trim();
        let sp = after.find(' ')?;
        let role = after[..sp].trim().to_string();
        let rem = after[sp + 1..].trim();
        let q_start = rem.find('"')?;
        let q_rest = &rem[q_start + 1..];
        let mut label = String::new();
        let mut esc = false;
        for ch in q_rest.chars() {
            if esc { label.push(ch); esc = false; continue; }
            if ch == '\\' { esc = true; continue; }
            if ch == '"' { break; }
            label.push(ch);
        }
        if label.is_empty() { return None; }
        Some((idx, role, label))
    }
    fn browser_target_app(&self, a: &Value) -> String {
        let bid = s(&a["browser"]).trim().to_string();
        let row = if !bid.is_empty() {
            self.db.get("select coalesce(nullif(display_name,''), name) as n from nodes where id=?", args!(bid))
        } else {
            self.db.get("select coalesce(nullif(display_name,''), name) as n from nodes where kind='browser' order by seen desc limit 1", &[])
        };
        let name = row.map(|r| s(&r["n"]).trim().to_string()).unwrap_or_default();
        if name.is_empty() { "Browser".into() } else { name }
    }
    fn typed_fields_for_tab(&self, browser: &str, tab: i64) -> Vec<(String, String)> {
        if tab <= 0 { return vec![]; }
        let g = self.ui_elements.lock().unwrap();
        let tkey = format!("typed:{}:{tab}", browser.trim());
        g.get(&tkey).or_else(|| g.iter().find(|(k, _)| k.starts_with("typed:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
            .map(|(_, _, m)| { let mut kv: Vec<(i64, &(String, String))> = m.iter().map(|(&i, v)| (i, v)).collect(); kv.sort_by_key(|(i, _)| *i); kv.into_iter().map(|(_, v)| v.clone()).collect() })
            .unwrap_or_default()
    }
    fn classify_one_way_door_with_ctx(&self, name: &str, a: &Value) -> Option<(&'static str, String, String, String, String, String)> {
        if name == "browser_js" {
            let (tab, br) = (a["tab"].as_i64().unwrap_or(0), s(&a["browser"]));
            let (url, excerpt) = if tab > 0 {
                let g = self.ui_elements.lock().unwrap();
                let key = format!("browser:{}:{tab}", br.trim());
                g.get(&key).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
                    .map(|(u, ex, _)| (u.clone(), ex.clone())).unwrap_or_else(|| (s(&a["target_url"]), String::new()))
            } else { (s(&a["target_url"]), String::new()) };
            let typed = self.typed_fields_for_tab(&br, tab);
            if let Some((summary, preview)) = hive_protocol::rules::format_browser_approval(Some(&s(&a["code"])), "", "", &url, &excerpt, &typed, &s(&a["preview"])) {
                return Some(("publish_action", summary, self.browser_target_app(a), url, preview, s(&a["preview_html"])));
            }
        }
        if let Some((act, summary)) = Self::classify_one_way_door(name, a) {
            let mut summary = summary;
            let mut preview = s(&a["preview"]).trim().to_string();
            let preview_html = s(&a["preview_html"]);
            let mut target_app = s(&a["target_app"]);
            let mut target_url = s(&a["target_url"]);
            if name == "rename_session" {
                let target_tid = a["task"].as_i64().unwrap_or(0);
                let old = if target_tid > 0 {
                    self.db.get("select title from tasks where id=?", args!(target_tid)).map(|r| s(&r["title"])).unwrap_or_default()
                } else { String::new() };
                let next = hive_protocol::short(s(&a["title"]).trim(), 90);
                let reason = s(&a["reason"]).trim().to_string();
                if !old.is_empty() {
                    summary = format!("Rename session: \"{old}\" → \"{next}\"");
                }
                if preview.is_empty() {
                    let mut lines = Vec::new();
                    if !old.is_empty() { lines.push(format!("Previous name: {old}")); }
                    lines.push(format!("New name: {next}"));
                    if !reason.is_empty() { lines.push(format!("Reason: {reason}")); }
                    preview = lines.join("\n");
                }
            }
            if preview.is_empty() && act == "install_addon" {
                preview = format!("Install Marketplace add-on: {} (SHA-256 verified).", s(&a["slug"]));
            }
            if act == "publish_addon" {
                match ops::publish_addon_preview(self, &s(&a["slug"])) {
                    Ok((p, app, url)) => {
                        if preview.is_empty() { preview = p; }
                        if target_app.trim().is_empty() { target_app = app; }
                        if target_url.trim().is_empty() { target_url = url; }
                    }
                    Err(e) => {
                        if preview.is_empty() { preview = format!("Publish Marketplace add-on '{}': {e}", s(&a["slug"])); }
                    }
                }
            }
            if preview.is_empty() && matches!(act, "outbound_message" | "publish_action") {
                let parts: Vec<String> = [
                    ("To", s(&a["to"])),
                    ("Cc", s(&a["cc"])),
                    ("Subject", s(&a["subject"])),
                    ("Body", { let b = s(&a["body"]); if b.is_empty() { s(&a["text"]) } else { b } }),
                ].into_iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("{k}: {}", v.trim())).collect();
                if !parts.is_empty() { preview = short(&parts.join("\n"), 6000); }
            }
            return Some((act, summary, target_app, target_url, preview, preview_html));
        }
        if name == "browser_click" {
            let (tab, el_i, br) = (a["tab"].as_i64().unwrap_or(0), a["i"].as_i64().unwrap_or(0), s(&a["browser"]));
            if tab > 0 && el_i > 0 {
                let found = {
                    let g = self.ui_elements.lock().unwrap();
                    let key = format!("browser:{}:{tab}", br.trim());
                    g.get(&key).or_else(|| g.iter().find(|(k, _)| k.starts_with("browser:") && k.ends_with(&format!(":{tab}"))).map(|(_, v)| v))
                        .and_then(|(url, excerpt, els)| els.get(&el_i).map(|(role, label)| (url.clone(), excerpt.clone(), role.clone(), label.clone())))
                };
                if let Some((url, excerpt, role, label)) = found {
                    let typed = self.typed_fields_for_tab(&br, tab);
                    if let Some((summary, detail)) = hive_protocol::rules::format_browser_approval(None, &label, &role, &url, &excerpt, &typed, &s(&a["preview"])) {
                        return Some(("publish_action", summary, self.browser_target_app(a), url, detail, s(&a["preview_html"])));
                    }
                }
            }
        }
        if name == "mac_input" && s(&a["action"]).trim() == "press" {
            let (app, el_i) = (s(&a["app"]).trim().to_string(), a["index"].as_i64().or_else(|| a["i"].as_i64()).unwrap_or(-1));
            if !app.is_empty() && el_i >= 0 {
                let g = self.ui_elements.lock().unwrap();
                if let Some((ctx, excerpt, els)) = g.get(&format!("mac:{}", app.to_ascii_lowercase())) {
                    if let Some((role, label)) = els.get(&el_i) {
                        if let Some((summary, detail)) = hive_protocol::rules::format_browser_approval(None, label, role, ctx, excerpt, &[], &s(&a["preview"])) {
                            return Some(("publish_action", summary, app, String::new(), detail, s(&a["preview_html"])));
                        }
                    }
                }
            }
        }
        None
    }
    pub(crate) fn is_direct_exec_tool(tool: &str) -> bool {
        matches!(
            tool,
            "mac_shell"
                | "windows_shell"
                | "mac_apple"
                | "mac_input"
                | "browser_click"
                | "browser_js"
                | "ui"
                | "rename_session"
                | "send_email"
                | "reply_or_forward_email"
                | "schedule_email"
                | "phone_send_sms"
        ) || tool.ends_with("_send_message")
    }
    pub(crate) fn clean_one_way_args(a: &Value) -> Value {
        let mut clean = a.clone();
        if let Some(m) = clean.as_object_mut() {
            m.remove("approval_id");
            m.remove("confirmed");
        }
        clean
    }
    pub(crate) fn one_way_hash(name: &str, a: &Value) -> String {
        let clean = Self::clean_one_way_args(a);
        crate::api::hash(&format!("{name}:{clean}"))
    }
    pub(crate) fn exec_direct_approval(self: &Arc<Self>, id: &str, task: i64, agent: i64, tool: &str, args: &Value, summary: &str, silent: bool, comment: &str) {
        let (ok, output) = match self.tool_dispatch(tool, args, agent, task, false) {
            Ok(v) if !v["error"].is_null() => (false, s(&v["error"])),
            Ok(v) => (true, if v.is_string() { s(&v) } else if !s(&v["text"]).is_empty() { s(&v["text"]) } else { v.to_string() }),
            Err(e) => (false, e),
        };
        let snippet = short(output.trim(), 1200);
        let line = if ok {
            if snippet.is_empty() { format!("Direct approval completed [{id}]: {summary}") } else { format!("Direct approval completed [{id}]: {summary}\n{snippet}") }
        } else { format!("Direct approval failed [{id}]: {summary}\n{snippet}") };
        self.log(agent, task, 0, "hive", &line);
        self.bump();
        if ok && silent && comment.is_empty() { return; }
        if task > 0 || agent > 0 {
            let extra = if comment.is_empty() { String::new() } else { format!(" Owner note: {comment}") };
            let note = if ok { format!("Owner APPROVED approval {id} ({tool}) and Hive already executed it directly: {}.{} Do not re-run this action; verify and continue.", short(&snippet, 600), extra) }
            else { format!("Owner APPROVED approval {id} ({tool}) and Hive ran it directly, but it failed: {}.{}", short(&snippet, 600), extra) };
            self.notify_agent_event(agent, task, "approval", &note);
        }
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
            if let Some(why) = hive_protocol::rules::verifiers::is_worktree_cmd(&cmd) {
                return Err(format!("Blocked command: {why}."));
            }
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
                    let row = ops::create_approval_full(self, (task, agent), (name, action), (&summary, &detail, &ph), (&target_app, &target_url), &preview_html, &exec_json);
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
                let mut g = self.evidence.lock().unwrap();
                let seen = &mut g.entry(agent).or_default().seen_jit_rules;
                raw_jit.into_iter().filter(|r| { let rid = r["id"].as_i64().unwrap_or(0); rid > 0 && seen.insert(rid) }).collect()
            };
            if !jit.is_empty() {
                let ids: Vec<i64> = jit.iter().filter_map(|r| r["id"].as_i64()).collect();
                ops::record_rule_exposures(self, &ids);
                ops::record_telemetry_event(self, task, agent, "jit_tool", "shown", &ids, &[], name);
                let note = jit.iter().map(|r| format!("- R{} {}", r["id"], s(&r["text"]))).collect::<Vec<_>>().join("\n");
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
        if !folder_norm.is_empty() {
            if n == folder_norm { return ".".into(); }
            if let Some(rest) = n.strip_prefix(&format!("{folder_norm}/")) { n = rest.to_string(); }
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

    pub(super) fn active_write_footprints(&self, agent: i64, project: &str, folder_norm: &str) -> Vec<(i64, Vec<String>)> {
        self.active_footprints(agent, project, folder_norm).into_iter().filter(|(_, w, _)| !w.is_empty()).map(|(id, w, _)| (id, w)).collect()
    }

    pub(super) fn active_footprints(&self, agent: i64, project: &str, folder_norm: &str) -> Vec<(i64, Vec<String>, Vec<String>)> {
        let rows = self.db.all(
            "select t.id, t.agent_id, t.project, o.data_json from objects o join tasks t on t.id=cast(json_extract(o.data_json,'$.task_id') as integer) where o.kind='hive_config' and o.scope like 'task_footprint:%' and t.status in ('open','working','waiting_on','queued','needs') order by t.id asc",
            &[],
        );
        let mut out = Vec::new();
        for r in rows {
            let (tid, row_aid, row_proj) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["project"]));
            let data: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or(Value::Null);
            let row_folder = s(&data["folder"]);
            let same_scope = row_aid == agent
                || (!folder_norm.is_empty() && !row_folder.is_empty() && crate::db::folder_matches(folder_norm, &row_folder))
                || (!project.is_empty() && !row_proj.is_empty() && row_proj.eq_ignore_ascii_case(project) && (folder_norm.is_empty() || row_folder.is_empty()));
            if !same_scope || tid <= 0 { continue; }
            let list_of = |k: &str| data[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| !x.is_empty()).collect::<Vec<_>>();
            let (writes, reads) = (list_of("writes"), list_of("reads"));
            if !writes.is_empty() || !reads.is_empty() { out.push((tid, writes, reads)); }
        }
        out
    }

    pub(super) fn save_task_footprint(&self, (tid, agent, ts): (i64, i64, i64), (project, folder_norm): (&str, &str), (writes, reads): (&[String], &[String])) {
        if tid <= 0 || (writes.is_empty() && reads.is_empty()) { return; }
        let scope = format!("task_footprint:{tid}");
        let payload = json!({"task_id": tid, "agent_id": agent, "project": project, "folder": folder_norm, "writes": writes, "reads": reads}).to_string();
        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(scope.clone()));
        self.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('hive_config', ?, 'open', ?, ?, ?, ?)", args!(scope, format!("Footprint #{tid}"), payload, ts, ts));
    }

    fn task_folder(&self, task: i64) -> String {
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
            out.push(json!({"label": short(lbl, 180), "detail": short(&detail, 600), "recommended": o["recommended"] == true, "preference_key": s(&o["preference_key"]).trim(), "preference_value": s(&o["preference_value"]).trim()}));
        }
        if auto_rec && !out.iter().any(|o| o["recommended"] == true) { out[0]["recommended"] = json!(true); }
        Ok(out)
    }

    fn normalize_ask_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 4, "Give 1-4 concrete `options` with non-empty `label`.", false)
    }

    pub(crate) fn normalize_pause_options(raw: &Value) -> Result<Vec<Value>, String> {
        Self::normalize_options(raw, 5, "When pausing a task for owner approval or input (done=false without depends_on), provide 1-4 clickable options (one recommended: true) and put the full proposal/plan/details in outcome so the owner sees both complete context and clickable choices.", true)
    }

    fn tool_dispatch(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let actor = if agent == 0 && task == 0 { Actor::orchestrator() } else { Actor::worker(agent, task) };
        let is_meta_tool = matches!(name, "add_tasks" | "start_tasks" | "end_tasks" | "end_turn" | "ask_owner" | "report_progress" | "get_rules" | "add_rule" | "rule" | "memory" | "objects" | "history" | "handoff" | "request_help" | "lock" | "ui" | "rename_session" | "set_project_workspace" | "inspect" | "life_coach" | "launch_agent");
        if !is_meta_tool && agent > 0 && task > 0 {
            if let Some(preview) = self.evidence.lock().unwrap().get(&agent).and_then(|e| e.needs_add_task.clone()) {
                return Err(format!("Hive task tracker: call `add_tasks` FIRST to record the owner's latest request (\"{preview}\") in this session's Tasks ledger before running `{name}`."));
            }
        }
        match name {
            "ask_owner" => {
                if task <= 0 { return Err("ask_owner requires an active task.".into()); }
                if let Some(apr) = self.turn_decided_approval(agent, task) { return Err(Self::approval_decision_directive(&apr)); }
                if ops::has_pending_approval(self, agent, task) { return Err("A floating approval popup is already active for this session — do NOT create a duplicate Workspace choice card. Stop your turn and wait for the owner to respond in the floating window.".into()); }
                let (q, grounded) = (s(&a["question"]).trim().to_string(), s(&a["grounded_in"]).trim().to_string());
                if q.is_empty() || grounded.is_empty() { return Err("Give non-empty `question` and `grounded_in`.".into()); }
                self.check_browser_autonomy_before_punt(agent, task, &format!("{grounded} {q}"))?;
                self.prepare_pause_outcome(task, "", &grounded, &q, false)?;
                let fields = ops::normalize_clarify_fields(&a["fields"])?;
                let opts = if !fields.is_empty() && a["options"].as_array().is_none_or(Vec::is_empty) {
                    vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
                } else { Self::normalize_ask_options(&a["options"])? };
                if let Some(ev) = self.evidence.lock().unwrap().get_mut(&agent) { ev.needs_add_task = None; }
                let payload = json!({"done": false, "reply": q, "why": grounded, "need": q, "options": opts, "fields": fields, "human_required": true});
                self.last.lock().unwrap().insert(agent, payload.to_string());
                self.finish(agent, task, &payload);
                if !fields.is_empty() && !ops::has_pending_approval(self, agent, task) { ops::save_clarification_with_fields(self, task, &grounded, &q, &payload["options"], &payload["fields"]); self.bump(); }
                return Ok(json!("Paused and presented options to the owner. Stop now and wait for their choice."));
            }
            "inspect" => {
                if !actor.is_control_plane() {
                    return Err(
                        "Only the orchestrator agent can call inspect; workers use history or request_help.".into()
                    );
                }
                return ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                    .map(|v| json!(self.annotate_inspect_coordinator(v).to_string()));
            }
            "browser_devices" => {
                if check_node { self.require_node(task, "browser")?; }
                return Ok(json!(serde_json::to_string(&self.db.all("select id, coalesce(display_name,name) as name, seen from nodes where kind='browser' order by seen desc", &[])).unwrap()));
            }
            "spawn_subagent" => {
                if task <= 0 { return Err("spawn_subagent requires an active parent task.".into()); }
                let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
                if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for spawn_subagent.".into()); }
                let grand_parent = self.db.get("select cast(coalesce(json_extract(pr.context,'$.parent_task_id'),0) as integer) as gp from tasks t join requests r on r.id=t.request_id left join tasks pt on pt.id=cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) left join requests pr on pr.id=pt.request_id where t.id=?", args!(task)).and_then(|r| r["gp"].as_i64()).unwrap_or(0);
                if grand_parent > 0 { return Err("Subagent nesting limit reached (max depth 2).".into()); }
                let active_kids = self.db.get("select count(*) as n from tasks t join requests r on r.id=t.request_id where t.status in ('open','working','queued') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?", args!(task)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
                if active_kids >= 6 { return Err("Max 6 concurrent active subagents per session; wait for one to finish first.".into()); }
                let mut req = json!({"title": hive_protocol::short(title.trim(), 72), "prompt": prompt.trim(), "parent_task": task, "estimated_mins": a["estimated_mins"]});
                for k in ["provider", "model", "effort"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
                if !a["depends_on"].is_null() { req["depends_on"] = a["depends_on"].clone(); }
                let started = self.start_direct_session(&req)?;
                return Ok(json!(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "provider": started["provider"], "model": started["model"], "effort": started["effort"], "note": "Subagent launched under this session and visible live in the Subagents rail. Its outcome will be delivered back here automatically when finished."}).to_string()));
            }
            "launch_agent" => return self.launch_agent_tool(a, task).map(|m| json!(m)),
            "schedule_task" => return self.schedule_task_tool(a, task).map(|m| json!(m)),
            "life_coach" => return crate::db::life_coach_ext::run_life_coach_tool(self, a).map(|m| json!(m)),
            "handoff" => {
                let act = s(&a["action"]).trim().to_string();
                if act == "list" {
                    let mut rows = ops::list_sessions_for(self, task, agent);
                    self.annotate_session_coordinators(&mut rows);
                    return Ok(json!(serde_json::to_string(&rows).unwrap_or_default()));
                }
                let to_tid = a["task"].as_i64().ok_or("give the task id")?;
                if act == "reconfigure" { return super::model_routing::reconfigure_subagent(self, to_tid, a).map(|r| json!(r.to_string())); }
                let res = ops::handoff(self, actor, to_tid, &s(&a["kind"]), &s(&a["text"])).map(|m| json!(m))?;
                if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { self.db.run("update tasks set estimated_mins=? where id=?", args!(em.clamp(1, 10_080), to_tid)); }
                return Ok(res);
            }
            "ui" => {
                let target_tid = a["task"].as_i64().filter(|&n| n > 0).unwrap_or(task);
                let out = self.run_ui_tool(a, target_tid)?;
                if matches!(s(&a["action"]).trim(), "task_view" | "use_interface") {
                    let mut g = self.evidence.lock().unwrap();
                    let ev = g.entry(agent).or_default();
                    ev.workspace_updated = true;
                    ev.calls_since_view = 0;
                }
                return Ok(json!(out));
            }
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
                let mut msg = ops::report_progress(self, actor, &s(&a["phase"]), &s(&a["summary"]), &s(&a["blocker"]))?;
                // Zero-token deterministic milestone diff-growth check (avoids per-edit token burn while catching bloat before done=true).
                if task > 0 && !self.is_stub() {
                    let (ever_edited, edited, base_ref) = self.evidence.lock().unwrap().get(&agent)
                        .map(|e| (e.ever_edited, e.edited, e.base_head.clone().unwrap_or_else(|| "HEAD".into())))
                        .unwrap_or((false, false, "HEAD".into()));
                    if ever_edited || edited {
                        if let Some(trow) = self.db.get("select * from tasks where id=?", args!(task)) {
                            let cwd = self.cwd(&trow);
                            if cwd.join(".git").exists() {
                                if let Some(bloat) = hive_protocol::rules::bloat_report_from(&cwd.to_string_lossy(), &base_ref, &[]) {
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
                let parent = self.db.get("select request_id, project, nodes, provider, model, effort from tasks where id=?", args!(task)).unwrap_or(json!({}));
                let (folder, mut saved_rules) = (self.task_folder(task), Vec::new());
                if let Some(rules) = a["rules"].as_array() {
                    for r in rules {
                        let (txt, sc, qt) = (s(&r["rule"]), s(&r["scope"]), s(&r["quote"]));
                        if !txt.trim().is_empty() && !qt.trim().is_empty() {
                            if let Ok((rid, _, note)) = ops::add_rule_in_folder(self, &txt, &qt, &sc, &folder, r["owner_confirmed_global"] == true, 0) {
                                ops::set_rule_meta(self, rid, &s(&r["check_cmd"]), &r["when"]);
                                saved_rules.push(match note { Some(n) => format!("R{rid} ({n})"), None => format!("R{rid}") });
                            }
                        }
                    }
                }
                let mut specs: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
                if specs.is_empty() && !s(&a["title"]).trim().is_empty() {
                    specs.push(json!({"title": s(&a["title"]), "quote": s(&a["quote"]), "replaces": a["replaces"], "depends_on": a["depends_on"], "after": a["after"], "follows_up_id": a["follows_up_id"], "assignee": a["assignee"], "due_at": a["due_at"], "estimated_mins": a["estimated_mins"], "writes": a["writes"], "reads": a["reads"]}));
                }
                if specs.is_empty() { return Err("Give `title` or non-empty `tasks` array for add_tasks.".into()); }
                let pending_fu = self.evidence.lock().unwrap().get(&agent).map(|e| e.pending_follows_up).unwrap_or(0);
                let (parent_proj, folder_norm) = (s(&parent["project"]), hive_protocol::normalize_rel_path(&folder).to_ascii_lowercase());
                let mut active_fps = self.active_footprints(agent, &parent_proj, &folder_norm);
                let ts = now();
                let (mut created, mut batch_ids, mut discover_texts, mut auto_wired_notes): (Vec<Value>, Vec<i64>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for spec in specs {
                    let title = short(s(&spec["title"]).trim(), 160);
                    if title.is_empty() { batch_ids.push(0); continue; }
                    let quote = s(&spec["quote"]);
                    discover_texts.push(title.clone());
                    if !quote.trim().is_empty() { discover_texts.push(quote.clone()); }
                    let mut dep_ids: Vec<i64> = Vec::new();
                    let push_dep = |list: &mut Vec<i64>, id: i64| { if id > 0 && !list.contains(&id) { list.push(id); } };
                    if let Some(n) = spec["depends_on"].as_i64() { push_dep(&mut dep_ids, n); }
                    else if let Some(arr) = spec["depends_on"].as_array() { for v in arr { if let Some(n) = v.as_i64() { push_dep(&mut dep_ids, n); } } }
                    if let Some(idx) = spec["after"].as_u64() { if let Some(&bid) = batch_ids.get(idx as usize) { push_dep(&mut dep_ids, bid); } }
                    else if let Some(arr) = spec["after"].as_array() { for v in arr { if let Some(idx) = v.as_u64() { if let Some(&bid) = batch_ids.get(idx as usize) { push_dep(&mut dep_ids, bid); } } } }
                    let (writes, reads) = (Self::parse_footprints(&spec["writes"], &folder_norm), Self::parse_footprints(&spec["reads"], &folder_norm));
                    let (mut auto_deps, mut overlap_paths, replaces_id): (Vec<i64>, Vec<String>, i64) = (Vec::new(), Vec::new(), spec["replaces"].as_i64().unwrap_or(0));
                    if !writes.is_empty() || !reads.is_empty() {
                        for (other_tid, other_writes, other_reads) in &active_fps {
                            if *other_tid <= 0 || *other_tid == replaces_id { continue; }
                            let hit = writes.iter().find(|w| other_writes.iter().chain(other_reads.iter()).any(|o| Self::footprints_overlap(w, o)))
                                .or_else(|| reads.iter().find(|r| other_writes.iter().any(|ow| Self::footprints_overlap(r, ow))));
                            if let Some(hit) = hit {
                                if !dep_ids.contains(other_tid) {
                                    dep_ids.push(*other_tid);
                                    auto_deps.push(*other_tid);
                                    if !overlap_paths.contains(hit) { overlap_paths.push(hit.clone()); }
                                }
                            }
                        }
                    }
                    let dep_primary = dep_ids.first().copied().unwrap_or(0);
                    let dep_json = if dep_ids.is_empty() { String::new() } else { serde_json::to_string(&dep_ids).unwrap_or_default() };
                    let unmet_dep = dep_ids.iter().any(|&did| self.db.get("select status from tasks where id=?", args!(did)).is_none_or(|r| s(&r["status"]) != "done"));
                    let mut follows_up_id = spec["follows_up_id"].as_i64().unwrap_or(0);
                    if follows_up_id <= 0 && pending_fu > 0 { follows_up_id = pending_fu; }
                    if follows_up_id <= 0 && dep_primary > 0 && !unmet_dep { follows_up_id = dep_primary; }
                    if follows_up_id <= 0 { follows_up_id = self.resolve_followup_task_id(parent["request_id"].as_i64().unwrap_or(0), agent, &quote); }
                    let thread_root_id = if follows_up_id > 0 {
                        self.db.get("select id, coalesce(thread_root_id,0) as root from tasks where id=?", args!(follows_up_id))
                            .map(|r| { let root = r["root"].as_i64().unwrap_or(0); if root > 0 { root } else { r["id"].as_i64().unwrap_or(follows_up_id) } })
                            .unwrap_or(follows_up_id)
                    } else { 0 };
                    let assignee = Self::normalize_assignee(&spec["assignee"]);
                    if assignee == "owner" { self.check_browser_autonomy_before_punt(agent, task, &format!("{title} {quote}"))?; }
                    let raw_est = spec["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
                    let est_mins = if raw_est > 0 { crate::db::timing_analytics::calibrate_estimate_mins(self, &parent_proj, raw_est) } else { crate::db::timing_analytics::default_estimate_mins(self, &parent_proj) };
                    let due_at = Self::parse_schedule_ms(&spec["due_at"], ts);
                    let init_status = if assignee == "owner" { if unmet_dep { "waiting_on" } else { "open" } }
                        else if !auto_deps.is_empty() || (unmet_dep && (!spec["depends_on"].is_null() || !writes.is_empty() || !reads.is_empty())) { "waiting_on" }
                        else if !writes.is_empty() || unmet_dep { "open" }
                        else { "working" };
                    let init_started = if init_status == "working" { ts } else { 0 };
                    let auto_dep_lbl = auto_deps.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                    let init_prog = if !auto_deps.is_empty() { format!("Waiting on {auto_dep_lbl} (overlapping writes/reads: {})", short(&overlap_paths.join(", "), 120)) }
                        else if unmet_dep { "Waiting on prerequisite task(s)".into() } else { String::new() };
                    let tid = self.db.run(
                        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,follows_up_id,thread_root_id,continue_agent,at,updated,provider,model,effort,mode,title_refined,assignee,due_at,estimated_mins,started_at) values(?,?,?,?,?,'normal',?,?,?,0,?,?,?,?,0,?,?,?,?,?,'checklist',1,?,?,?,?)",
                        args!(parent["request_id"].as_i64().unwrap_or(0), parent_proj.clone(), title.clone(), quote, s(&parent["nodes"]), init_status, agent, init_prog, dep_primary, dep_json.clone(), follows_up_id, thread_root_id, ts, ts, s(&parent["provider"]), s(&parent["model"]), s(&parent["effort"]), assignee, due_at, est_mins, init_started),
                    );
                    if follows_up_id > 0 && thread_root_id == follows_up_id {
                        self.db.run("update tasks set thread_root_id=? where id=? and coalesce(thread_root_id,0)=0", args!(thread_root_id, follows_up_id));
                    }
                    self.save_task_footprint((tid, agent, ts), (&parent_proj, &folder_norm), (&writes, &reads));
                    if !writes.is_empty() || !reads.is_empty() { active_fps.push((tid, writes.clone(), reads.clone())); }
                    batch_ids.push(tid);
                    if let Some(old_id) = spec["replaces"].as_i64().filter(|&n| n > 0 && n != tid) {
                        let note = format!("Superseded by [task #{tid}](hive://task/{tid}): {title}");
                        self.db.run("update tasks set status='dropped', outcome=?, progress=?, updated=? where id=? and agent_id=? and mode='checklist' and status!='done'", args!(note.clone(), note, ts, old_id, agent));
                        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{old_id}")));
                        active_fps.retain(|(id, _, _)| *id != old_id);
                    }
                    let mut entry = json!({"id": tid, "title": title, "status": init_status, "assignee": assignee});
                    if est_mins > 0 { entry["estimated_mins"] = json!(est_mins); if raw_est > 0 && est_mins != raw_est { entry["raw_estimated_mins"] = json!(raw_est); } }
                    if due_at > 0 { entry["due_at"] = json!(due_at); }
                    if !dep_ids.is_empty() { entry["depends_on"] = json!(dep_ids); }
                    if !writes.is_empty() { entry["writes"] = json!(writes); }
                    if !reads.is_empty() { entry["reads"] = json!(reads); }
                    if !auto_deps.is_empty() {
                        let reason = format!("Auto-wired depends_on {auto_dep_lbl} due to overlapping writes/reads ({})", overlap_paths.join(", "));
                        entry["auto_depends_on"] = json!(auto_deps);
                        entry["auto_wired_reason"] = json!(reason);
                        auto_wired_notes.push(format!("Task #{tid} ({title}) queued as waiting_on after {auto_dep_lbl}: overlapping writes/reads ({})", overlap_paths.join(", ")));
                    }
                    if follows_up_id > 0 { entry["follows_up_id"] = json!(follows_up_id); entry["thread_root_id"] = json!(thread_root_id); }
                    created.push(entry);
                }
                if created.is_empty() { return Err("Each task needs a non-empty `title`.".into()); }
                { let mut g = self.evidence.lock().unwrap(); let ev = g.entry(agent).or_default(); ev.needs_add_task = None; ev.pending_follows_up = 0; }
                let open_indep = self.db.get(
                    "select count(*) as n from tasks where agent_id=? and mode='checklist' and coalesce(assignee,'agent')!='owner' and status in ('open','working') and coalesce(depends_on,0)=0 and length(trim(coalesce(depends_on_json,'')))<=2",
                    args!(agent),
                ).and_then(|r| r["n"].as_i64()).unwrap_or(0);
                self.bump();
                let mut resp = json!({"ok": true, "tasks": created, "rules": saved_rules});
                if !auto_wired_notes.is_empty() { resp["auto_wired"] = json!(auto_wired_notes); }
                let addon_hints = ops::suggest_matching_addons(self, &discover_texts);
                if !addon_hints.is_empty() { resp["marketplace_hint"] = json!(addon_hints.join("\n")); }
                if let Some(h) = crate::db::timing_analytics::calibration_hint(self, &parent_proj) { resp["calibration_hint"] = json!(h); }
                if open_indep >= 2 {
                    resp["tip"] = json!(format!("You now have {open_indep} independent ready tasks — start ALL non-dependent tasks immediately in parallel via `spawn_subagent(title, prompt)` (disjoint edits, independent investigations, user questions, or parallel tracks; only serialize tasks sharing files, UI components, schemas, build/deploy outputs, or prerequisites via `depends_on`/`writes`/`reads`)."));
                }
                return Ok(json!(resp.to_string()));
            }
            "start_tasks" => return crate::db::catchup_view::start_tasks_batch(self, a).map(|v| json!(v.to_string())),
            "end_tasks" => {
                if agent <= 0 { return Err("end_tasks requires an active session.".into()); }
                let mut items: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
                if items.is_empty() {
                    items.push(a.clone());
                }
                let ts = now();
                let mut closed = Vec::new();
                for item in items {
                    let tid = item["task"].as_i64().unwrap_or(0);
                    if tid <= 0 { return Err("Give `task` id for end_tasks.".into()); }
                    let Some(row) = self.db.get("select id, title, agent_id, mode, status, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(why,'') as why, coalesce(need,'') as need from tasks where id=?", args!(tid)) else {
                        return Err(format!("No such task #{tid}."));
                    };
                    if row["agent_id"].as_i64().unwrap_or(0) != agent || s(&row["mode"]) != "checklist" {
                        return Err(format!("Task #{tid} is not a checklist item of this session; use `end_turn` to close the session itself."));
                    }
                    if item["done"] == true {
                        let out = s(&item["outcome"]);
                        let out_html = s(&item["outcome_html"]);
                        let out_diff = s(&item["outcome_diff"]);
                        let controls_json = item.get("setting_controls").and_then(Value::as_array)
                            .filter(|a| !a.is_empty())
                            .and_then(|a| serde_json::to_string(a).ok())
                            .unwrap_or_default();
                        if out.trim().is_empty() && out_html.trim().is_empty() && out_diff.trim().is_empty() && controls_json.is_empty() {
                            return Err(format!("Give a concrete verified `outcome`, `outcome_html`, `outcome_diff`, or `setting_controls` when closing task #{tid}."));
                        }
                        if !out_html.trim().is_empty() {
                            crate::db::view_guard::validate_outcome_html(&out_html)?;
                        }
                        if let Some(err) = hive_protocol::rules::verifiers::check_n_layer_framing(&out) {
                            return Err(format!("Task #{tid} outcome rejected: {err}"));
                        }
                        if let Some(err) = hive_protocol::rules::verifiers::check_outcome_hygiene(&out) {
                            return Err(format!("Task #{tid} outcome rejected: {err}"));
                        }
                        if let Some(err) = hive_protocol::rules::verifiers::check_unmet_owner_prereq(&out) {
                            let has_open_owner = self.db.get("select 1 from tasks where agent_id=? and id!=? and ((coalesce(assignee,'agent')='owner' and status in ('open','working','needs')) or status='needs') limit 1", args!(agent, tid)).is_some();
                            if !has_open_owner { return Err(format!("Task #{tid} outcome rejected: {err}")); }
                        }
                        if let Err(err) = self.check_outcome_file_refs(&out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
                        if let Err(err) = self.check_deferred_work_tracked(agent, tid, &out) { return Err(format!("Task #{tid} outcome rejected: {err}")); }
                        // Prevent reusing the exact same screenshot image across different checklist tasks in one session.
                        let mut img_urls = Vec::new();
                        let mut scan = out.as_str();
                        while let Some(i) = scan.find("](/api/files/") {
                            let after = &scan[i + 2..];
                            if let Some(end) = after.find(')') {
                                let url = &after[..end];
                                let low = url.to_ascii_lowercase();
                                if [".png", ".jpg", ".jpeg", ".webp"].iter().any(|ext| low.ends_with(ext)) {
                                    img_urls.push(url.to_string());
                                }
                                scan = &after[end + 1..];
                            } else { break; }
                        }
                        if !img_urls.is_empty() {
                            let siblings = self.db.all("select id, title, outcome from tasks where agent_id=? and id!=? and mode='checklist' and status='done' and outcome like '%/api/files/%'", args!(agent, tid));
                            for url in &img_urls {
                                if let Some(dup) = siblings.iter().find(|r| s(&r["outcome"]).contains(url.as_str())) {
                                    return Err(format!("Duplicate visual proof `{url}` is already attached to task `{}`. Render and attach a dedicated screenshot focused specifically on task #{tid}'s own change.", s(&dup["title"])));
                                }
                            }
                        }
                        let summary_src = if !out.trim().is_empty() { out.trim() } else if !out_diff.trim().is_empty() { "Diff attached" } else { "Interactive outcome attached" };
                        let prog = format!("[done] {}", short(summary_src, 240));
                        let changed = i64::from(s(&row["status"]) != "done" || s(&row["outcome"]).trim() != out.trim() || s(&row["outcome_html"]).trim() != out_html.trim() || s(&row["outcome_diff"]).trim() != out_diff.trim());
                        self.db.run("update tasks set status='done', outcome=?, outcome_html=?, outcome_diff=?, controls_json=?, progress=?, why='', need='', started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.trim(), out_html.trim(), out_diff.trim(), controls_json, prog, ts, changed, changed, ts, tid));
                        self.db.run("delete from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{tid}")));
                        if self.db.get("select 1 from tasks where agent_id=? and id!=? and status in ('working','open','needs') limit 1", args!(agent, tid)).is_none() { self.close_agent_tabs(tid); }
                        if let Some(infs) = item["influences"].as_array().filter(|x| !x.is_empty()) {
                            crate::db::catchup_view::record_influences(self, agent, tid, "end_tasks", infs);
                        }
                        let unblocked = self.unblock_dependents(tid);
                        closed.push(if unblocked.is_empty() { json!({"id": tid, "status": "done"}) } else { json!({"id": tid, "status": "done", "unblocked": unblocked}) });
                    } else {
                        let mut deps = Self::parse_depends_on(&item["depends_on"]);
                        for d in Self::parse_depends_on(&item["depends_on_json"]) { if d > 0 && !deps.contains(&d) { deps.push(d); } }
                        let eff_deps = if !deps.is_empty() { self.update_task_depends_on(tid, &json!(deps))? } else {
                            self.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| self.task_deps(&r)).unwrap_or_default()
                        };
                        let unresolved = self.unresolved_deps(&eff_deps);
                        if !unresolved.is_empty() {
                            let wait_lbl = unresolved.iter().map(|d| format!("#{d}")).collect::<Vec<_>>().join(", ");
                            let w = s(&item["why"]);
                            let prog = if !w.trim().is_empty() && !w.trim().to_ascii_lowercase().starts_with("[blocked]") { format!("Waiting on {wait_lbl} — {}", short(w.trim(), 180)) } else { format!("Waiting on {wait_lbl}") };
                            self.db.run("update tasks set status='waiting_on', why=null, need=null, progress=?, updated=? where id=?", args!(prog, ts, tid));
                            ops::resolve_open_clarifications(self, tid, agent, "waiting_on");
                            closed.push(json!({"id": tid, "status": "waiting_on"}));
                            continue;
                        }
                        if let Some(apr) = self.turn_decided_approval(agent, tid) { return Err(Self::approval_decision_directive(&apr)); }
                        if ops::has_pending_approval(self, agent, tid) {
                            let (out, out_html, out_diff) = (s(&item["outcome"]), s(&item["outcome_html"]), s(&item["outcome_diff"]));
                            if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
                            let out = self.prepare_pause_outcome(tid, &out, "", "", !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
                            let changed = i64::from(s(&row["status"]) != "needs" || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim()));
                            self.db.run("update tasks set status='needs', why='', need='', outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress='Waiting for approval in floating window', reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), changed, changed, ts, tid));
                            ops::resolve_open_clarifications(self, tid, agent, "pending_approval");
                            closed.push(json!({"id": tid, "status": "needs", "waiting_on_approval": true}));
                            continue;
                        }
                        let (why, need) = (s(&item["why"]), s(&item["need"]));
                        if why.trim().is_empty() || need.trim().is_empty() { return Err(format!("Give both `why` and `need` when pausing task #{tid}.")); }
                        self.check_browser_autonomy_before_punt(agent, tid, &format!("{why} {need}"))?;
                        let fields = ops::normalize_clarify_fields(&item["fields"])?;
                        let opts = if !fields.is_empty() && item["options"].as_array().is_none_or(Vec::is_empty) {
                            vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
                        } else { Self::normalize_pause_options(&item["options"])? };
                        let (out, out_html, out_diff) = (s(&item["outcome"]), s(&item["outcome_html"]), s(&item["outcome_diff"]));
                        if !out_html.trim().is_empty() { crate::db::view_guard::validate_outcome_html(&out_html)?; }
                        let out = self.prepare_pause_outcome(tid, &out, &why, &need, !out_html.trim().is_empty() || !out_diff.trim().is_empty())?;
                        let prog = format!("[blocked] {}", short(need.trim(), 240));
                        let changed = i64::from(s(&row["status"]) != "needs" || s(&row["why"]).trim() != why.trim() || s(&row["need"]).trim() != need.trim() || (!out.is_empty() && s(&row["outcome"]).trim() != out.as_str()) || (!out_html.trim().is_empty() && s(&row["outcome_html"]).trim() != out_html.trim()) || (!out_diff.trim().is_empty() && s(&row["outcome_diff"]).trim() != out_diff.trim()));
                        self.db.run("update tasks set status='needs', why=?, need=?, outcome=case when ?!='' then ? else outcome end, outcome_html=case when ?!='' then ? else outcome_html end, outcome_diff=case when ?!='' then ? else outcome_diff end, progress=?, reviewed_at=case when ?=1 then 0 else reviewed_at end, updated=case when ?=1 then ? else updated end where id=?", args!(why.trim(), need.trim(), out.as_str(), out.as_str(), out_html.trim(), out_html.trim(), out_diff.trim(), out_diff.trim(), prog, changed, changed, ts, tid));
                        ops::save_clarification_with_fields(self, tid, why.trim(), need.trim(), &json!(opts), &json!(fields));
                        closed.push(json!({"id": tid, "status": "needs"}));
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
                let folder = { let f = s(&a["folder"]); if !f.is_empty() { f } else { s(&ctx["folder"]) } };
                let proj = { let p = s(&a["project"]); if !p.is_empty() { p } else { s(&task_row["project"]) } };
                let site = { let v = s(&a["site"]); if !v.is_empty() { v } else { s(&ctx["site"]) } };
                let app = { let v = s(&a["app"]); if !v.is_empty() { v } else { s(&ctx["app"]) } };
                let query = s(&a["query"]).trim().to_ascii_lowercase();
                let mut rows = ops::rules_for(self, &nodes, &site, &app, &folder, &proj);
                if !query.is_empty() {
                    rows.retain(|r| s(&r["text"]).to_ascii_lowercase().contains(&query) || s(&r["scope"]).to_ascii_lowercase().contains(&query));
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
                let (rid, _, note) = ops::add_rule_in_folder(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]), &folder, a["owner_confirmed_global"] == true, a["replaces"].as_i64().unwrap_or(0))?;
                ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]);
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
        let is_hand_back = name == "mac_hand_back" || (name == "mac_input" && s(&a["action"]) == "hand_back");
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
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&args["title"]), &s(&args["notes"]), "");
            if let Some(m) = args.as_object_mut() {
                if !tagged_title.is_empty() { m.insert("title".into(), json!(tagged_title)); }
                m.insert("notes".into(), json!(tagged_notes));
            }
        }
        if name == "mac_take_over" && args.is_object() { args["_dispatched_at"] = json!(now()); }
        let eff_task = if name.starts_with("browser_") {
            self.db.get("select id from tasks where id=? and status in ('working','open','needs')", args!(task)).and_then(|r| r["id"].as_i64())
                .or_else(|| (agent > 0).then(|| self.db.get("select id from tasks where agent_id=? and status in ('working','open','needs') order by case status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, id desc limit 1", args!(agent)).and_then(|r| r["id"].as_i64())).flatten())
                .unwrap_or(0)
        } else { task };
        if name.starts_with("browser_") && name != "browser_tabs" && args.is_object() {
            if eff_task > 0 { args["_task_id"] = json!(eff_task); }
            if agent > 0 { args["_agent_id"] = json!(agent); }
            if name == "browser_open" && s(&args["_owner_label"]).is_empty() {
                let lbl = (eff_task > 0).then(|| self.db.get("select title from tasks where id=?", args!(eff_task)).map(|r| short(&s(&r["title"]), 28))).flatten().filter(|v| !v.is_empty())
                    .or_else(|| (agent > 0).then(|| self.db.get("select name from agents where id=?", args!(agent)).map(|r| short(&s(&r["name"]), 28))).flatten().filter(|v| !v.is_empty() && !(v.starts_with("external:") || v.starts_with("antigravity:") || v.starts_with("claude:") || v.starts_with("codex:"))));
                if let Some(lbl) = lbl { args["_owner_label"] = json!(lbl); }
            }
        }
        let secs = a["timeout"].as_u64().map(|t| t.clamp(1, 1800) + 15).or(decl["timeout"].as_u64()).unwrap_or(120);
        let res = self.call_node(&node, name, &args, agent, secs);
        if mac_input && !had_input_lock && (name != "mac_take_over" || res.as_ref().is_err() || res.as_ref().is_ok_and(|v| !v["error"].is_null())) {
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
                let nid = s(&node["id"]);
                for tabs in self.agent_tabs.lock().unwrap().values_mut() { tabs.retain(|(n, t)| !(n == &nid && *t == tid)); }
                self.ui_elements.lock().unwrap().retain(|k, _| !k.ends_with(&format!(":{tid}")));
            }
        }
        if name == "browser_open" && r["error"].is_null() {
            let raw_out = if r.is_string() { s(&r) } else { s(&r["text"]) };
            if let Some(tid) = raw_out.strip_prefix("Tab ").and_then(|rest| rest.split(':').next()).and_then(|n| n.trim().parse::<i64>().ok()) {
                if eff_task > 0 && a["keep_open"] != true {
                    let entry = (s(&node["id"]), tid);
                    let mut tabs = self.agent_tabs.lock().unwrap();
                    let list = tabs.entry(eff_task).or_default();
                    if !list.contains(&entry) { list.push(entry); }
                }
                let open_url = raw_out.lines().nth(1).map(str::trim).filter(|l| l.starts_with("http")).unwrap_or(&s(&a["url"])).to_string();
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
        if name == "mac_hand_back" || (name == "mac_input" && a["action"] == "hand_back") {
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
        let (aid, resolved_tid) = if sname.is_empty() {
            (0, 0)
        } else {
            ops::resolve_active_session_task(self, sname)
                .map(|(tid, aid)| (aid, tid))
                .or_else(|| ops::resolve_session_agent(self, sname))
                .unwrap_or((0, 0))
        };
        let tid = if task_hint > 0 { task_hint } else { resolved_tid };
        let res = self.tool_inner_opts("ui", args, aid, tid, false)?;
        if let Some(txt) = res.as_str() {
            Ok(serde_json::from_str::<Value>(txt).unwrap_or_else(|_| json!({"ok": true, "text": txt})))
        } else {
            Ok(res)
        }
    }

    fn run_ui_tool(&self, a: &Value, task_id: i64) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "task_view" => {
                let u = s(&a["url"]);
                let (h, enf) = if u.trim().is_empty() { (s(&a["html"]), true) } else { (crate::api::wrap_live_dashboard_url(u.trim(), &s(&a["html"]))?, false) };
                ops::set_task_view_checked(self, task_id, &h, &a["state"], enf)
            }
            "clear_view" => ops::set_task_view_checked(self, task_id, "", &Value::Null, false),
            "kit_guide" => Ok(ops::KIT_GUIDE.into()),
            "use_interface" => ops::use_interface(self, task_id, &s(&a["slug"]), &a["state"]),
            "publish_app" => ops::save_app(self, a).map(|v| format!("Published app '{}' at /app/{}. Share via Hive → Apps.", s(&v["title"]), s(&v["slug"]))),
            "update_app_meta" => ops::update_app_meta(self, &s(&a["slug"]), a).map(|v| v.to_string()),
            "publish_workspace_addon" => ops::publish_sanitized_workspace(self, task_id, &s(&a["title"]), &s(&a["description"])).map(|v| v.to_string()),
            "publish_addon" => ops::publish_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "list_apps" => Ok(serde_json::to_string(&ops::list_apps(self)).unwrap_or_default()),
            "export_addon" => ops::export_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "search_addons" => Ok(ops::search_addons(self, &s(&a["query"])).to_string()),
            "install_addon" => ops::install_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "settings_catalog" => Ok(crate::db::settings_catalog::catalog(self).to_string()),
            other => Err(format!("Unknown ui action '{other}' (use task_view|clear_view|kit_guide|use_interface|publish_app|update_app_meta|publish_workspace_addon|publish_addon|list_apps|export_addon|search_addons|install_addon|settings_catalog).")),
        }
    }

    fn inherit_origin_model(&self, req: &mut Value, origin_task: i64) {
        if origin_task <= 0 { return; }
        let Some(t) = self.db.get("select provider, model, effort from tasks where id=?", args!(origin_task)) else { return; };
        let same_prov = s(&req["provider"]).trim().is_empty() || s(&req["provider"]).trim().eq_ignore_ascii_case(s(&t["provider"]).trim());
        for k in ["provider", "model", "effort"] { if (k != "model" || same_prov) && s(&req[k]).trim().is_empty() && !s(&t[k]).is_empty() { req[k] = json!(s(&t[k])); } }
    }

    pub(crate) fn launch_agent_tool(self: &Arc<Self>, a: &Value, origin_task: i64) -> Result<String, String> {
        let (title, prompt) = (s(&a["title"]), s(&a["prompt"]));
        if title.trim().is_empty() || prompt.trim().is_empty() { return Err("Give both title and prompt for launch_agent.".into()); }
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "folder": s(&a["folder"]), "project": s(&a["project"]), "estimated_mins": a["estimated_mins"]});
        for k in ["provider", "model", "effort"] { if !s(&a[k]).trim().is_empty() { req[k] = json!(s(&a[k]).trim()); } }
        if a["nodes"].as_array().is_some_and(|v| !v.is_empty()) { req["nodes"] = a["nodes"].clone(); }
        if !a["depends_on"].is_null() { req["depends_on"] = a["depends_on"].clone(); }
        self.inherit_origin_model(&mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "url": format!("hive://task/{}", started["id"])}).to_string())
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
        self.inherit_origin_model(&mut req, origin_task);
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "run_at": started["run_at"], "delay_minutes": started["delay_minutes"], "repeat_every_mins": started["repeat_every_mins"]}).to_string())
    }
}
