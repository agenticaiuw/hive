//! HTTP MCP server handler, device/orchestrator tool dispatch, one-way door approvals, and loop breaker.

use super::{end_schema, list, list_values, node_online, Hive, PHONE_ID};
use crate::{args, db::now, ops::{self, Actor, Role}, tools};
use hive_protocol::{b64, short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

impl Hive {
    pub fn mcp(self: &Arc<Self>, token: &str, m: &Value) -> Result<Option<Value>, String> {
        let agent = self.mcp.lock().unwrap().get(token).copied().ok_or("no such agent")?;
        if agent == 0 {
            return Ok(hive_protocol::mcp::answer(
                m,
                "",
                || tools::orchestrator().iter().map(tools::for_mcp).collect(),
                |n, a| self.run_orchestrator_tool(n, a),
            ));
        }
        let task = self
            .db
            .get("select t.* from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent))
            .unwrap_or(json!({}));
        let tid = task["id"].as_i64().unwrap_or(0);
        let tools = || {
            let mut t: Vec<Value> = self.tools_for(&self.task_kinds(&task)).iter().map(tools::for_mcp).collect();
            let mut es = end_schema();
            if let Some(p) = es["properties"].as_object_mut() {
                p.insert("options".into(), json!({"type":"array","description":"Optional 1-3 structured clarification options when done=false [{label, detail?, recommended?, preference_key?, preference_value?}]","items":{"type":"object"}}));
                p.insert("influences".into(), json!({"type":"array","description":"Optional behavioral-delta disclosures ONLY when an injected rule or memory actually changed what you would have done [{kind:'rule'|'memory', id, title?, default_action, changed_to}]","items":{"type":"object"}}));
            }
            es["additionalProperties"] = json!(true);
            t.push(json!({"name":"end_turn","description":"Say how your turn ended; call as your last action ONLY AFTER the actual observable deliverable has already happened, been delivered/rendered, and been verified (or done=false with concise 1-sentence why/need and structured options[] after wiring interactive visual option diagrams/buttons via ui(action='task_view') calling hive.action({kind:'clarify',direct:true,option_index,choice,detail})).","inputSchema":es}));
            t
        };
        Ok(hive_protocol::mcp::answer(m, "", tools, |name, a| {
            if name != "end_turn" {
                return self.run_tool(name, a, agent, tid);
            }
            if !a["done"].is_boolean() {
                return (false, "Give done (true/false), with outcome or why+need.".into(), vec![]);
            }
            if let Some(infs) = a["influences"].as_array().filter(|x| !x.is_empty()) {
                let rids: Vec<i64> = infs.iter().filter(|x| x["kind"].as_str().unwrap_or("rule") == "rule").filter_map(|x| x["id"].as_i64()).collect();
                let mids: Vec<i64> = infs.iter().filter(|x| x["kind"].as_str() == Some("memory")).filter_map(|x| x["id"].as_i64()).collect();
                if !rids.is_empty() { ops::record_rule_acks(self, &rids, true); }
                if !mids.is_empty() { crate::memory::record_acks(&self.db, &mids, true); }
                self.log(agent, tid, 0, "influence", &json!({"kind":"influenced","trigger":"end_turn","rule_ids":rids,"memory_ids":mids,"influences":infs}).to_string());
            }
            self.last.lock().unwrap().insert(
                agent,
                json!({"done":a["done"],"reply":s(&a["reply"]),"outcome":s(&a["outcome"]),"why":s(&a["why"]),"need":s(&a["need"]),"options":a["options"]})
                    .to_string(),
            );
            (true, "Recorded. End your turn now.".into(), vec![])
        }))
    }

    pub(crate) fn kinds(&self) -> Vec<String> {
        let mut k = vec!["vm".to_string()];
        if self.repo.is_some() {
            k.push("hive".into());
        }
        k.extend(self.db.all("select distinct kind from nodes order by kind", &[]).iter().map(|r| s(&r["kind"])));
        k
    }

    pub(crate) fn task_kinds(&self, task: &Value) -> Vec<String> {
        let k = list(&task["nodes"]);
        if k.is_empty() {
            vec!["vm".into()]
        } else {
            k
        }
    }

    pub(crate) fn tools_for(&self, kinds: &[String]) -> Vec<Value> {
        const HIDDEN: &[&str] = &[
            "browser_type_password",
            "mac_type_password",
            "windows_type_password",
            "mac_hand_back",
            "mac_restore_phone_passcode",
        ];
        let mut out = tools::worker(kinds);
        let mut seen: HashSet<String> = out.iter().map(|t| s(&t["name"])).collect();
        for n in self.db.all("select kind, tools from nodes order by seen desc", &[]) {
            if !kinds.contains(&s(&n["kind"])) {
                continue;
            }
            for mut t in list_values(&n["tools"]) {
                let name = s(&t["name"]);
                if HIDDEN.contains(&name.as_str()) {
                    continue;
                }
                if n["kind"] == "browser" {
                    t["inputSchema"]["properties"]["browser"] =
                        json!({"type":"string","description":"Browser device ID from browser_devices."});
                }
                if seen.insert(name) {
                    out.push(t);
                }
            }
        }
        out
    }

    pub fn device_tools(&self) -> Value {
        let devices: Vec<Value> = self
            .db
            .all("select id, kind, coalesce(display_name,name) as name, seen from nodes order by seen desc", &[])
            .into_iter()
            .map(|n| json!({"id": n["id"], "kind": n["kind"], "name": n["name"], "online": node_online(&n)}))
            .collect();
        let kinds = ["browser", "mac", "phone", "windows"].map(String::from);
        let tools: Vec<Value> = self
            .tools_for(&kinds)
            .into_iter()
            .filter(|t| {
                let n = s(&t["name"]);
                n.starts_with("browser_") || n.starts_with("mac_") || n.starts_with("phone_") || n.starts_with("windows_") || matches!(n.as_str(), "type_password" | "page_code")
            })
            .collect();
        json!({"devices": devices, "tools": tools})
    }

    pub fn call_device_tool(self: &Arc<Self>, tool: &str, args: &Value, session: &str) -> Result<(String, Vec<String>), String> {
        let name = tool.trim();
        let allowed = (name.starts_with("browser_") || name.starts_with("mac_") || name.starts_with("phone_") || name.starts_with("windows_") || matches!(name, "type_password" | "page_code"))
            && !matches!(name, "browser_type_password" | "mac_type_password" | "windows_type_password" | "mac_restore_phone_passcode");
        if !allowed {
            return Err(format!("'{name}' is not an exposed device tool. Call device(action=\"list\") to see available browser/mac/phone/windows tools."));
        }
        let sname = if session.trim().is_empty() { "external:mcp" } else { session.trim() };
        let (aid, tid) = ops::resolve_session_agent(self, sname)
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
        if id == PHONE_ID && !hive_phone::connected() {
            return Err("The iPhone is offline. Open Hive Phone first.".into());
        }
        let seen = || {
            self.db.get("select seen from nodes where id=?", args!(id)).and_then(|n| n["seen"].as_i64()).unwrap_or(0)
        };
        let here = || {
            let t = seen();
            (t >= now() - 90_000).then_some(t)
        };
        if here().is_none() {
            let wait = if seen() >= now() - 300_000 { 30_000 } else { 0 };
            if wait == 0 || self.wait_until(wait, here).is_none() {
                return Err(format!(
                    "The owner's {kind} ({}) is offline, so {tool} can't run right now.",
                    s(&node["name"])
                ));
            }
        }
        let call = self.db.run(
            "insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)",
            args!(id, tool, args.clone(), agent, now()),
        );
        self.bump();
        let done = self.wait_until(secs * 1000, || {
            self.db.get("select result from calls where id=? and status='done'", args!(call)).map(|r| s(&r["result"]))
        });
        self.db.run("update calls set args='{}' where id=?", args!(call));
        match done {
            Some(r) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
            None => {
                self.db.run("update calls set status='timeout' where id=?", args!(call));
                Err(if here().is_none() {
                    format!("The {kind} went offline during {tool}: check, then try again.")
                } else {
                    format!("The {kind} didn't answer {tool} within {secs}s.")
                })
            }
        }
    }

    pub(crate) fn run_orchestrator_tool(self: &Arc<Self>, name: &str, a: &Value) -> (bool, String, Vec<String>) {
        let id = crate::api::random(12);
        let rec = |st: &str, out: &str| {
            self.log(
                0,
                0,
                0,
                "tool-item",
                &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":a,"status":st,"output":short(out, 2000)})
                    .to_string(),
            )
        };
        rec("inProgress", "");
        let res = match name {
            "inspect" => {
                ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"])).map(|v| v.to_string())
            }
            "history" => Ok(serde_json::to_string(&self.history(
                &s(&a["query"]),
                &s(&a["project"]),
                a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX),
                10,
            ))
            .unwrap_or_default()),
            "memory" => ops::memory(self, a).map(|v| v.to_string()),
            "objects" => self.run_objects_tool(a),
            "manage_worker" => {
                let (act, tid) = (s(&a["action"]), a["task"].as_i64().unwrap_or(0));
                match act.trim() {
                    "check_in" => {
                        let msg = {
                            let t = s(&a["text"]);
                            if t.trim().is_empty() {
                                "Orchestrator check-in: call report_progress with your current phase, progress, and any blockers.".into()
                            } else {
                                t
                            }
                        };
                        self.message_task(tid, 0, &msg, "orchestrator")
                            .map(|_| format!("Check-in sent to task #{tid}."))
                    }
                    "message" => self
                        .message_task(tid, 0, &s(&a["text"]), "orchestrator")
                        .map(|_| format!("Sent message to task #{tid}.")),
                    "grant" => ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&a["nodes"])).map(|ns| {
                        let _ = self.message_task(
                            tid,
                            0,
                            "Orchestrator granted additional device nodes; updated tools are active.",
                            "hive",
                        );
                        format!("Task #{tid} nodes: {}", ns.join(", "))
                    }),
                    "start" => self.start_now(tid).map(|_| format!("Started queued task #{tid}.")),
                    "drop" => {
                        self.drop_task(tid);
                        Ok(format!("Dropped task #{tid}."))
                    }
                    other => {
                        Err(format!("Unknown manage_worker action '{other}' (use check_in|message|grant|start|drop)."))
                    }
                }
            }
            "rule" => match s(&a["action"]).trim() {
                "" | "add" => ops::add_rule_replacing(
                    self,
                    &s(&a["text"]),
                    &s(&a["quote"]),
                    &s(&a["scope"]),
                    a["replaces"].as_i64().unwrap_or(0),
                )
                .map(|r| {
                    ops::set_rule_meta(self, r, &s(&a["check_cmd"]), &a["when"]);
                    format!("Saved as R{r}.")
                }),
                "update" => ops::update_rule(
                    self,
                    Actor::orchestrator(),
                    a["id"].as_i64().unwrap_or(0),
                    a["text"].as_str(),
                    a["scope"].as_str(),
                )
                .map(|v| {
                    let rid = v["id"].as_i64().unwrap_or(0);
                    ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]);
                    format!("Updated R{rid}.")
                }),
                "delete" => ops::delete_rule(self, Actor::orchestrator(), a["id"].as_i64().unwrap_or(0))
                    .map(|_| "Deleted rule.".into()),
                other => Err(format!("Unknown rule action '{other}' (use add|update|delete).")),
            },
            "lock" => self.lock_files(&list(&a["files"]), 0).map(|v| s(&v)),
            "reinstall" => {
                ops::reinstall(self, Actor::orchestrator(), a["pull"].as_bool().unwrap_or(false)).map(|r| r.message)
            }
            "schedule_task" => self.schedule_task_tool(a, 0),
            "ui" => self.run_ui_tool(a, a["task"].as_i64().unwrap_or(0)),
            _ => Err(format!("Orchestrator agent cannot invoke tool '{name}'; delegate device execution to a worker.")),
        };
        match res {
            Ok(t) => {
                rec("completed", &t);
                (true, t, vec![])
            }
            Err(e) => {
                rec("failed", &e);
                (false, e, vec![])
            }
        }
    }

    pub(crate) fn run_tool(
        self: &Arc<Self>,
        name: &str,
        a: &Value,
        agent: i64,
        task: i64,
    ) -> (bool, String, Vec<String>) {
        self.run_tool_opts(name, a, agent, task, true)
    }

    fn run_tool_opts(
        self: &Arc<Self>,
        name: &str,
        a: &Value,
        agent: i64,
        task: i64,
        check_node: bool,
    ) -> (bool, String, Vec<String>) {
        let (id, arguments) = (crate::api::random(12), if name.contains("password") { json!({}) } else { a.clone() });
        let rec = |st: &str, out: &str| {
            self.log(
                agent,
                task,
                0,
                "tool-item",
                &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":arguments,"status":st,"output":out})
                    .to_string(),
            )
        };
        rec("inProgress", "");
        let ev_cmd = if matches!(name, "vm_shell" | "mac_shell" | "windows_shell") { s(&a["command"]) } else { name.into() };
        match self.tool_inner_opts(name, a, agent, task, check_node).and_then(|v| {
            if v["error"].is_null() {
                Ok(v)
            } else {
                Err(s(&v["error"]))
            }
        }) {
            Ok(v) => {
                self.record_evidence(agent, false, &ev_cmd, None);
                let images: Vec<String> = v["images"]
                    .as_array()
                    .map(|i| i.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                for img in &images {
                    if let Some((hdr, enc)) = img.split_once(',') {
                        let ext = match hdr {
                            "data:image/png;base64" => "png",
                            "data:image/jpeg;base64" => "jpg",
                            "data:image/webp;base64" => "webp",
                            _ => continue,
                        };
                        if let Some(bytes) = b64::decode(enc) {
                            let p = self.save_file(&format!("{name}.{ext}"), &bytes, "agent");
                            if let Some(fid) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('-').next())
                            {
                                self.log(
                                    agent,
                                    task,
                                    0,
                                    "image",
                                    &json!({"url": format!("api/files/{fid}"), "tool": name}).to_string(),
                                );
                            }
                        }
                    }
                }
                let raw = if v.is_string() { s(&v) } else { s(&v["text"]) };
                let mut text = if raw.chars().count() <= 6_000 {
                    raw
                } else {
                    let path = self.save_file(&format!("{name}-output.txt"), raw.as_bytes(), "tool");
                    format!(
                        "{}\n\n[Output truncated: full {} chars saved at {}.]",
                        raw.chars().take(5_000).collect::<String>(),
                        raw.chars().count(),
                        path.display()
                    )
                };
                if agent > 0 && task > 0 && name != "ui" {
                    let n = { let mut g = self.evidence.lock().unwrap(); let e = g.entry(agent).or_default(); e.calls_since_view += 1; e.calls_since_view };
                    if n % 25 == 0 {
                        text.push_str("\n[Hive: 25 tool calls since your last Workspace refresh — call ui(action=\"task_view\") if domain-native interactive data/controls changed (never put task completion checklists in Workspace).]");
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
        if task <= 0 {
            return Ok(());
        }
        let Some(trow) = self.db.get("select nodes from tasks where id=?", args!(task)) else {
            return Ok(());
        };
        if self.task_kinds(&trow).iter().any(|k| k == node) {
            Ok(())
        } else {
            Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator."))
        }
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
            let low = cmd.to_ascii_lowercase();
            let rm = low.find("rm -rf").or_else(|| low.find("rm -fr")).filter(|_| {
                [" /", " ~", "$home", "..", "\"/", "'/"].iter().any(|p| low.contains(p))
            });
            let push = hive_protocol::rules::git_push_target(&cmd);
            let mut effects = Vec::new();
            if let Some(start) = rm {
                let target = cmd[start + 6..].split([';', '&', '|', '\n', '>', '<']).next().unwrap_or("").trim();
                effects.push(format!("Delete files with {} ({}). This bypasses Trash.", &cmd[start..start + 6], short(target.trim_start_matches("-- "), 90)));
            }
            if push.as_ref().is_some_and(|(force, _)| *force) {
                effects.push("Force-push Git changes. This can overwrite remote history.".into());
            }
            if low.contains("drop table") {
                effects.push("Drop a database table. This deletes its records.".into());
            }
            if low.contains("drop database") {
                effects.push("Drop a database. This deletes all its tables and records.".into());
            }
            if let Some(why) = hive_protocol::rules::is_one_way_shell(&cmd) {
                if why.starts_with("outbound email/message") && effects.is_empty() {
                    let where_lbl = match name { "mac_shell" => "Run on Mac", "windows_shell" => "Run on Windows", _ => "Run on VM" };
                    return Some(("outbound_message", format!("{where_lbl}: {why}.")));
                }
                effects.push(format!("{why}."));
            }
            let where_lbl = match name { "mac_shell" => "Run on Mac", "windows_shell" => "Run on Windows", _ => "Run on VM" };
            if !effects.is_empty() {
                return Some(("destructive_shell", format!("{where_lbl}: {}", effects.join(" "))));
            }
            if let Some((false, target)) = push {
                let dest = if target.is_empty() { String::new() } else { format!(" ({target})") };
                return Some(("git_push", format!("{where_lbl}: Push Git commits to remote{dest}. Remote branches, CI, and collaborators will see them.")));
            }
        }
        if matches!(name, "send_email" | "reply_or_forward_email" | "schedule_email" | "phone_send_sms") || name.ends_with("_send_message") {
            return Some(("outbound_message", format!("Send outbound email/message via {name}. Never send messages as the owner without explicit approval.")));
        }
        if name == "ui" && s(&a["action"]).trim() == "install_addon" {
            return Some(("install_addon", format!("Install the Hive add-on '{}'. This adds external code to Hive.", s(&a["slug"]))));
        }
        if a["one_way_door"] == true {
            return Some(("one_way_door", format!("Run {name}. The agent flagged this action as irreversible.")));
        }
        None
    }

    pub(super) fn one_way_hash(name: &str, a: &Value) -> String {
        let mut clean = a.clone();
        if let Some(m) = clean.as_object_mut() {
            m.remove("approval_id");
            m.remove("confirmed");
        }
        crate::api::hash(&format!("{name}:{clean}"))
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

    fn tool_inner_opts(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let loop_sig = crate::api::hash(&format!("{name}:{a}"));
        self.check_loop_breaker(agent, &loop_sig)?;
        if let Some((action, summary)) = Self::classify_one_way_door(name, a) {
            if !ops::is_always_allowed(self, name, action) {
                let ph = Self::one_way_hash(name, a);
                if !ops::consume_approval(self, &s(&a["approval_id"]), task, &ph) {
                    let detail = a["command"].as_str().map(str::to_owned).unwrap_or_else(|| a.to_string());
                    let row = ops::create_approval(self, (task, agent), (name, action), (&summary, &detail, &ph), (&s(&a["target_app"]), &s(&a["target_url"])));
                    let aid = s(&row["id"]);
                    return Err(format!("Blocked one-way door [approval={aid}]: {summary}. Wait for the owner to approve in Hive, then retry with approval_id=\"{aid}\"."));
                }
            }
        }
        let res = self.tool_dispatch(name, a, agent, task, check_node);
        self.record_loop_call(agent, loop_sig, res.is_ok());
        res
    }

    fn tool_dispatch(self: &Arc<Self>, name: &str, a: &Value, agent: i64, task: i64, check_node: bool) -> Result<Value, String> {
        let actor = if agent == 0 && task == 0 { Actor::orchestrator() } else { Actor::worker(agent, task) };
        match name {
            "inspect" => {
                if !actor.is_control_plane() {
                    return Err(
                        "Only the orchestrator agent can call inspect; workers use history or request_help.".into()
                    );
                }
                return ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"]))
                    .map(|v| json!(v.to_string()));
            }
            "browser_devices" => {
                if check_node {
                    self.require_node(task, "browser")?;
                }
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
                let mut req = json!({"title": hive_protocol::short(title.trim(), 72), "prompt": prompt.trim(), "parent_task": task});
                if !a["depends_on"].is_null() { req["depends_on"] = a["depends_on"].clone(); }
                let started = self.start_direct_session(&req)?;
                return Ok(json!(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "note": "Subagent launched under this session and visible live in the Subagents rail. Its outcome will be delivered back here automatically when finished."}).to_string()));
            }
            "schedule_task" => return self.schedule_task_tool(a, task).map(|m| json!(m)),
            "handoff" => {
                if s(&a["action"]).trim() == "list" {
                    return Ok(json!(serde_json::to_string(&ops::list_sessions(self)).unwrap_or_default()));
                }
                return ops::handoff(
                    self,
                    actor,
                    a["task"].as_i64().ok_or("give the task id")?,
                    &s(&a["kind"]),
                    &s(&a["text"]),
                )
                .map(|m| json!(m))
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
            "request_help" => {
                let node_or_target = if s(&a["kind"]).trim() == "rescue" {
                    format!("{}|{}", s(&a["target_app"]), s(&a["target_url"]))
                } else {
                    s(&a["node"])
                };
                return ops::request_help(self, actor, &s(&a["kind"]), &s(&a["text"]), &node_or_target).map(|m| json!(m));
            }
            "report_progress" => {
                return ops::report_progress(self, actor, &s(&a["phase"]), &s(&a["summary"]), &s(&a["blocker"]))
                    .map(|m| json!(m))
            }
            "history" => {
                return Ok(json!(serde_json::to_string(&self.history(
                    &s(&a["query"]),
                    &s(&a["project"]),
                    a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX),
                    10
                ))
                .unwrap()))
            }
            "memory" => {
                let mut m = a.clone();
                if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); }
                return ops::memory(self, &m).map(|v| json!(v.to_string()));
            }
            "objects" => {
                let mut m = a.clone();
                if task > 0 && m.is_object() { m["_origin_task_id"] = json!(task); }
                return self.run_objects_tool(&m).map(|v| json!(v));
            }
            "type_password" => {
                let kind_raw = s(&a["kind"]).trim().to_ascii_lowercase();
                let (site, user, tool, field) = (s(&a["site"]), s(&a["username"]), s(&a["tool"]), s(&a["field"]));
                if kind_raw == "list" || (kind_raw.is_empty() && site.eq_ignore_ascii_case("list") && tool.is_empty()) {
                    let all = crate::cred::list_safe()?;
                    let q = if site.eq_ignore_ascii_case("list") { String::new() } else { site.trim().to_ascii_lowercase() };
                    let filtered: Vec<Value> = if q.is_empty() {
                        all.clone()
                    } else {
                        all.iter().filter(|e| {
                            ["site", "url", "username", "label", "brand"].iter().any(|k| s(&e[*k]).to_ascii_lowercase().contains(&q))
                        }).cloned().collect()
                    };
                    let total = filtered.len();
                    let shown: Vec<Value> = filtered.into_iter().take(80).collect();
                    let extra = if total > shown.len() { format!(" Showing {} of {total}; pass site='<keyword>' to filter.", shown.len()) } else { String::new() };
                    return Ok(json!(json!({
                        "total": total,
                        "credentials": shown,
                        "note": format!("Secrets are never shown.{extra} Fill usernames normally, then blind-fill passwords via type_password(kind='login', site=..., username=..., tool='browser_type', args='{{\"tab\":T,\"i\":N,\"enter\":true}}').")
                    }).to_string()));
                }
                let kind = match kind_raw.as_str() {
                    "" | "login" => "login",
                    "card" => "card",
                    o => return Err(format!("kind must be 'list', 'login', or 'card', got '{o}'")),
                };
                if kind == "card" && field.trim().is_empty() {
                    return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into());
                }
                if tool.is_empty() {
                    return (if kind == "card" {
                        crate::vm::type_card_field(&site, &field)
                    } else {
                        crate::vm::type_password(&site, &user)
                    })
                    .map(|m| json!(m));
                }
                let target = match tool.as_str() {
                    "browser_type" => "browser_type_password",
                    "mac_type" | "mac_input" => "mac_type_password",
                    "windows_type" | "windows_input" => "windows_type_password",
                    _ => {
                        return Err(
                            "tool must be browser_type, mac_type/mac_input, or windows_type/windows_input".into()
                        )
                    }
                };
                let mut args = if a["args"].is_object() {
                    a["args"].clone()
                } else {
                    serde_json::from_str::<Value>(&s(&a["args"])).ok().filter(Value::is_object).unwrap_or(json!({}))
                };
                for (k, v) in [("kind", kind), ("site", &site), ("username", &user), ("field", &field)] {
                    args[k] = json!(v);
                }
                let r = self.tool_inner_opts(target, &args, agent, task, check_node)?;
                return Ok(if r["error"].is_null() {
                    let base = format!(
                        "Typed saved {kind} for {} with {tool}.",
                        if site.is_empty() { "default" } else { &site }
                    );
                    let detail = s(&r["text"]);
                    json!(if detail.is_empty() || detail == "Typed password." { base } else { format!("{base} {detail}") })
                } else {
                    r
                });
            }
            "lock" => return self.lock_files(&list(&a["files"]), agent),
            "reinstall" => {
                self.require_node(task, "hive")?;
                return ops::reinstall(self, actor, a["pull"].as_bool().unwrap_or(false)).map(|r| json!(r.message));
            }
            "rule" => {
                let rid = ops::add_rule(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]))?;
                ops::set_rule_meta(self, rid, &s(&a["check_cmd"]), &a["when"]);
                return Ok(json!(format!("Saved as R{rid}.")));
            }
            "page_code" => {
                if check_node {
                    self.require_node(task, "browser")?;
                }
                return ops::set_page_code(self, a["rule"].as_i64().unwrap_or(0), &s(&a["css"]), &s(&a["js"]))
                    .map(|m| json!(m));
            }
            _ => {}
        }
        if actor.role == Role::Orchestrator {
            return Err(format!(
                "Orchestrator agent cannot invoke execution tool '{name}'; dispatch a worker instead."
            ));
        }
        let selected = a["browser"].as_str().filter(|id| !id.is_empty());
        let internal_kind = match name {
            "browser_type_password" => Some("browser"),
            "mac_type_password" | "mac_hand_back" => Some("mac"),
            "windows_type_password" => Some("windows"),
            _ => None,
        };
        let (node, decl) = if name.starts_with("browser_") {
            let devices = self
                .db
                .all("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc", &[]);
            let online: Vec<Value> =
                devices.iter().filter(|n| n["seen"].as_i64().unwrap_or(0) > now() - 90_000).cloned().collect();
            if selected.is_none() && online.len() > 1 {
                return Err("Choose a browser device ID with browser_devices and pass browser on every call.".into());
            }
            let pool = if selected.is_some() || online.is_empty() { devices } else { online };
            pool.into_iter().filter(|n| selected.is_none_or(|id| n["id"] == id)).find_map(|n| {
                list_values(&n["tools"])
                    .into_iter()
                    .find(|t| t["name"] == name)
                    .or_else(|| internal_kind.map(|_| json!({})))
                    .map(|t| (n, t))
            })
        } else if let Some(kind) = internal_kind {
            self.db
                .get(
                    "select id, kind, name, seen, tools from nodes where kind=? order by seen desc limit 1",
                    args!(kind),
                )
                .map(|n| {
                    let d = list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).unwrap_or(json!({}));
                    (n, d)
                })
        } else {
            self.db
                .all(
                    "select id, kind, coalesce(display_name,name) as name, seen, tools, coalesce(meta,'{}') as meta from nodes order by seen desc",
                    &[],
                )
                .into_iter()
                .find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).map(|t| (n.clone(), t)))
        }
        .ok_or(format!("Hive has no tool called {name}"))?;
        if check_node {
            self.require_node(task, &s(&node["kind"]))?;
        }
        let nmeta: Value = serde_json::from_str(&s(&node["meta"])).unwrap_or(Value::Null);
        if nmeta["locks"].as_array().is_some_and(|a| a.iter().any(|x| x == "phone:touch")) || nmeta["platform"] == "ios" {
            self.take_lock(&format!("{PHONE_ID} touch"), agent)?;
        }
        let is_hand_back = name == "mac_hand_back" || (name == "mac_input" && s(&a["action"]) == "hand_back");
        let read_only_ui = is_hand_back || (matches!(name, "mac_input" | "windows_input") && matches!(s(&a["action"]).as_str(), "read" | "list_apps"));
        let mac_input = !read_only_ui && node["kind"] == "mac" && matches!(name, "mac_screenshot" | "mac_take_over" | "mac_input" | "mac_click" | "mac_drag" | "mac_scroll" | "mac_key" | "mac_type" | "mac_type_password" | "mac_authenticate");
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
        if name == "mac_take_over" && args.is_object() { args["_dispatched_at"] = json!(now()); }
        let secs = a["timeout"].as_u64().map(|t| t.clamp(1, 1800) + 15).or(decl["timeout"].as_u64()).unwrap_or(120);
        let res = self.call_node(&node, name, &args, agent, secs);
        if mac_input && !had_input_lock && (name != "mac_take_over" || res.as_ref().is_err() || res.as_ref().is_ok_and(|v| !v["error"].is_null())) {
            self.locks.lock().unwrap().retain(|l, v| !(*l == input_lock && v.0 == agent));
            self.bump();
        }
        let mut r = res?;
        if name == "browser_open" && r["error"].is_null() {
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
            }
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
        match s(&a["action"]).trim() {
            "" | "list" | "search" => Ok(serde_json::to_string(&ops::list_objects(
                self,
                &s(&a["kind"]),
                &s(&a["scope"]),
                &s(&a["status"]),
                &s(&a["query"]),
                a["limit"].as_i64().unwrap_or(50),
            ))
            .unwrap_or_default()),
            "put" => ops::put_object(self, a).map(|v| v.to_string()),
            "update" => ops::update_object(self, a["id"].as_i64().ok_or("give object id")?, a).map(|v| v.to_string()),
            "delete" => {
                let id = a["id"].as_i64().ok_or("give object id")?;
                if self.db.get("select 1 from objects where id=? and kind='approval_allow'", args!(id)).is_some() {
                    return Err("Refused: approval_allow cannot be deleted via objects tool.".into());
                }
                ops::delete_object(self, id).map(|()| "Deleted object.".into())
            }
            "feedback" => ops::report_feedback(
                self,
                &s(&a["category"]),
                &s(&a["title"]),
                &s(&a["detail"]),
                &s(&a["component"]),
            )
            .map(|v| format!("Logged privacy-scrubbed Hive feedback #{}.", v["id"])),
            other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
        }
    }

    fn run_ui_tool(&self, a: &Value, task_id: i64) -> Result<String, String> {
        match s(&a["action"]).trim() {
            "task_view" => ops::set_task_view_checked(self, task_id, &s(&a["html"]), &a["state"], true),
            "kit_guide" => Ok(ops::KIT_GUIDE.into()),
            "use_interface" => ops::use_interface(self, task_id, &s(&a["slug"]), &a["state"]),
            "publish_app" => ops::save_app(self, a)
                .map(|v| format!("Published app '{}' at /app/{}. Share via Hive → Apps.", s(&v["title"]), s(&v["slug"]))),
            "list_apps" => Ok(serde_json::to_string(&ops::list_apps(self)).unwrap_or_default()),
            "export_addon" => ops::export_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            "search_addons" => Ok(ops::search_addons(&s(&a["query"])).to_string()),
            "install_addon" => ops::install_addon(self, &s(&a["slug"])).map(|v| v.to_string()),
            other => Err(format!("Unknown ui action '{other}' (use task_view|kit_guide|use_interface|publish_app|list_apps|export_addon|search_addons|install_addon).")),
        }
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
        let mut req = json!({"title": short(title.trim(), 72), "prompt": prompt.trim(), "run_at": a["run_at"], "delay_minutes": delay, "repeat_every_mins": a["repeat_every_mins"].as_i64().unwrap_or(0), "approved_draft": a["approved_draft"].as_bool().unwrap_or(false), "folder": s(&a["folder"]), "project": s(&a["project"])});
        if origin_task > 0 {
            if let Some(t) = self.db.get("select provider, model, effort from tasks where id=?", args!(origin_task)) {
                for k in ["provider", "model", "effort"] { if !s(&t[k]).is_empty() { req[k] = json!(s(&t[k])); } }
            }
        }
        let started = self.start_direct_session(&req)?;
        Ok(json!({"ok": true, "task_id": started["id"], "title": started["title"], "status": started["status"], "run_at": started["run_at"], "delay_minutes": started["delay_minutes"], "repeat_every_mins": started["repeat_every_mins"]}).to_string())
    }
}

pub mod schema {
    use hive_protocol::{n, s, tool};
    use serde_json::{json, Value};

    fn memory_tool() -> Value {
        tool("memory", "Structured facts, contacts, and verified site playbooks with FTS5 search & active acks; never store secrets. Call `ack` with `ids` ONLY when a memory genuinely shaped your decision.", json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|ack|archive|restore|delete"),"kind":s("profile|contact|playbook|''"),"category":s("free-form topic tag"),"query":s("query"),"key":s("key"),"value":s("value"),"id":n("id"),"ids":{"type":"array","items":{"type":"integer"}},"helpful":{"type":"boolean"},"superseded_by":n("id"),"reason":s("archive reason"),"name":s("name"),"relation":s("relation"),"email":s("email"),"phone":s("phone"),"org":s("org"),"notes":s("notes"),"host":s("host"),"title":s("title"),"steps":s("steps"),"selectors":s("CSS/ARIA"),"source":s("Where this info came from (e.g. file, URL, repo, calendar)"),"context":s("Brief context of when/how observed"),"ok":{"type":"boolean"}}), &["action"])
    }
    fn objects_tool() -> Value {
        tool("objects", "Generalized structured JSON object engine (FTS5 search, scoping, triggers, provenance, optional HTML views) for any built-in or agent-defined kind (e.g. fact, job_application, flight_watch) plus privacy-scrubbed core bug/gap feedback (action='feedback'). Never store secrets.", json!({"action":s("list|search|put|update|delete|feedback"),"id":n("object id"),"kind":s("object kind slug"),"scope":s("project:|folder:|site:|app:|''"),"status":s("open|done|archived"),"title":s("short title"),"query":s("FTS5 search query"),"source":s("Where this data came from"),"context":s("Brief context"),"data":{"type":"object","description":"Structured JSON payload"},"when":{"type":"object","description":"Optional deterministic JSON condition"},"check_cmd":s("optional verification command"),"view_html":s("optional self-contained HTML view"),"category":s("bug|ux|gap|perf|harness (for feedback)"),"component":s("component name (for feedback)"),"detail":s("details (for feedback)")}), &["action"])
    }
    fn ui_tool() -> Value {
        let list = |d: &str| json!({"type":"array","items":{"type":"string"},"description":d});
        tool("ui", "Build a project-native interactive Workspace for this task so the owner can visually see structure, inspect details on demand, and directly manipulate/steer the work (drag clips, explore dependency graphs, scrub timelines, compare metrics, inspect matrices) instead of reading chat or static text tables. NEVER put task completion checklists, verification status lists, or test-count summary cards in Workspace—task completion belongs strictly in the Tasks tab (`end_turn`/`end_task`). Search Marketplace first (`search_addons`) and attach a match with `use_interface`; otherwise design a bespoke visual view with `task_view` (commit to `idiom` and `controls` before `html`; call `kit_guide` for zero-dependency offline primitives). Hive injects Design Kit tokens + layouts (`.hive-split`, `.hive-stage`, `.hive-inspector`, `.hive-kpis`, `.hive-matrix`, `.hive-clip`, `.hive-trim`), inline-SVG helpers (`hive.viz.graph`, `hive.viz.timeline`, `hive.viz.chart`), and `window.hive` `{taskId, state, action(payload), setState(patch), openNative(target)}`. Wire controls to `hive.action({kind, ...values})` so clicks/drags drive your underlying commands/code, and save UI state with `hive.setState`. Stored media plays from `/api/files/<id>`.", json!({"action":s("task_view|kit_guide|use_interface|publish_app|list_apps|export_addon|search_addons|install_addon"),"task":n("task id (defaults to your task)"),"idiom":s("Primary visual structure for task_view: graph|timeline|canvas|metrics|diff|matrix|studio"),"controls":list("Interactive controls/manipulations wired in this Workspace (task_view)"),"html":s("Self-contained offline HTML (no external CDNs; include visual encoding + interactive controls)"),"state":{"type":"object","description":"Initial structured view state (task_view, use_interface)"},"slug":s("app/interface slug or https:// url"),"query":s("marketplace search query"),"title":s("app title"),"description":s("summary"),"kind":s("interface|addon (publish_app)"),"category":s("e.g. video, research, analytics, files"),"tags":list("search tags"),"oss_engines":list("CLI/OSS engines the interface drives, e.g. ffmpeg"),"author":s("who made it"),"repo_url":s("source repo")}), &["action"])
    }
    fn history_tool() -> Value {
        tool("history", "Search past requests and outcomes.", json!({"query":s("text"),"project":s("slug"),"before":n("cursor")}), &["query", "project", "before"])
    }
    fn schedule_task_tool() -> Value {
        tool("schedule_task", "Schedule a standalone task to run later (or recur) on the always-on Hive server — call ONLY when the owner explicitly asks in their prompt to run, check, post, or remind about something at a future time.", json!({"title":s("Concise task title"),"prompt":s("Exact instructions for the agent to run when the scheduled time arrives"),"run_at":s("Future time: ISO-8601 with timezone (e.g. 2026-12-18T09:00-06:00) or relative (+30m, +2h, +1d)"),"delay_minutes":n("Optional delay in minutes instead of run_at"),"repeat_every_mins":n("Optional recurring interval in minutes"),"folder":s("Optional workspace folder"),"project":s("Optional project slug"),"approved_draft":{"type":"boolean","description":"True only if the owner already reviewed and approved the exact outbound text/action upfront"}}), &["title", "prompt"])
    }
    pub fn orchestrator() -> Vec<Value> {
        vec![
            tool("inspect", "Inspect live project, task, request, rules, or workers (with elapsed/idle/last_event).", json!({"kind":s("project|task|request|rules|worker"),"id":n("id"),"name":s("slug/scope")}), &["kind", "id", "name"]),
            history_tool(), memory_tool(), objects_tool(), schedule_task_tool(),
            tool("manage_worker", "Supervise workers live: check_in, message, grant nodes, start queued, or drop.", json!({"action":s("check_in|message|grant|start|drop"),"task":n("task id"),"text":s("message"),"nodes":{"type":"array","items":{"type":"string"}}}), &["action", "task"]),
            tool("rule", "Add, update, replace, or delete scoped owner rules (optional `when` JSON trigger and executable `check_cmd`).", json!({"action":s("add|update|delete"),"id":n("rule id"),"text":s("rule"),"quote":s("owner words"),"scope":s("project:|folder:|site:|app:|node: or ''"),"replaces":n("old rule id"),"check_cmd":s("optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON: {event, path_glob, keywords}"}}), &["action"]),
            tool("lock", "Lock Hive repo files before direct self-editing until turn ends.", json!({"files":{"type":"array","items":{"type":"string"}}}), &["files"]),
            tool("reinstall", "Test workspace, build hive-server, and restart after your reply is saved.", json!({"pull":{"type":"boolean","description":"Pull origin/main first when clean on main (default false)."}}), &[]),
            ui_tool(),
        ]
    }
    pub fn worker(nodes: &[String]) -> Vec<Value> {
        let has = |k: &str| nodes.iter().any(|n| n == k);
        let mut t = vec![
            tool("report_progress", "Report milestone or blocker to owner & orchestrator.", json!({"phase":s("plan|working|verifying|blocked"),"summary":s("progress & next step"),"blocker":s("optional blocker")}), &["phase", "summary"]),
            tool("spawn_subagent", "Spawn a parallel or dependent specialist Hive subagent under this session (inherits provider, model, effort, devices, folder & project; optional depends_on=[task_id,...] queues it until prerequisites finish; visible live in Hive's Subagents sidebar; auto-reports outcome back when done).", json!({"title":s("Concise 2-5 word subagent role/mission"),"prompt":s("Focused task brief and what to save/return"),"depends_on":{"type":"array","items":{"type":"integer"},"description":"Optional prerequisite task IDs that must finish before this subagent runs"}}), &["title", "prompt"]),
            schedule_task_tool(),
            tool("handoff", "Agent-to-agent bus: list live sessions (action='list') or send typed message/handoff to another active session/task (max 2 hops).", json!({"action":s("send|list"),"task":n("target task/session id"),"kind":s("artifact|fact|lock_release|question"),"text":s("payload")}), &[]),
            tool("request_help", "Escalate to orchestrator or pop up a clickable Touch ID / CAPTCHA rescue HUD on Mac (kind='rescue', target_app, target_url).", json!({"kind":s("orchestrator|capability|propose_task|rescue"),"text":s("details"),"node":s("node kind"),"target_app":s("app to jump to on rescue"),"target_url":s("tab URL to focus on rescue")}), &["kind", "text"]),
            history_tool(), memory_tool(), objects_tool(),
            tool("rule", "Save a deterministic scoped owner rule (optional `when` JSON condition: event/path_glob/keywords, and optional executable `check_cmd` verified by Stop hooks).", json!({"text":s("rule"),"quote":s("owner words"),"scope":s("project:|folder:|site:|app:|node: or ''"),"check_cmd":s("optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Optional deterministic trigger JSON: {event, path_glob, keywords}"}}), &["text", "quote", "scope"]),
            ui_tool(),
        ];
        if nodes.is_empty() || has("vm") || has("browser") || has("mac") || has("windows") {
            t.push(tool("type_password", "List saved login sites/usernames (kind='list', never reveals secrets), blind-type a vault login (kind='login'), or blind-type a confirmed card (kind='card', confirmed=true).", json!({"kind":s("list|login|card"),"site":s("site/card"),"username":s("user"),"tool":s("''|browser_type|mac_input|windows_input"),"args":s("JSON e.g. {\"tab\":1,\"i\":4,\"enter\":true} or desktop {\"app\":\"App Store\",\"index\":7,\"enter\":true}"),"field":s("number|exp|cvv|zip|cardholder"),"confirmed":{"type":"boolean"}}), &[]));
        }
        if has("browser") {
            t.push(tool("browser_devices", "List browser devices.", json!({}), &[]));
            t.push(tool("page_code", "Attach Meta-extension CSS/JS to a site rule.", json!({"rule":n("rule id"),"css":s("CSS"),"js":s("JS")}), &["rule", "css", "js"]));
        }
        if has("hive") {
            t.push(tool("lock", "Lock repo files until turn ends.", json!({"files":{"type":"array","items":{"type":"string"}}}), &["files"]));
            t.push(tool("reinstall", "Test workspace, build hive-server, and restart Hive server.", json!({"pull":{"type":"boolean","description":"Pull origin/main first when clean on main (default false)."}}), &[]));
        }
        t
    }
    pub fn for_mcp(t: &Value) -> Value {
        let mut out = json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]});
        if matches!(t["name"].as_str(), Some("inspect" | "history" | "browser_devices")) {
            out["annotations"] = json!({"readOnlyHint": true});
        }
        out
    }
}
