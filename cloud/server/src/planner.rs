//! Orchestrator control plane: builds the compact scoped-rules + project index, runs the planner engine
//! (Claude or Codex), and applies the resulting plan (projects, rules, capability grants, tasks, messages, drops).
use crate::args;
use crate::db::now;
use crate::hive::{list, node_online, Engine, Hive, CLAUDE_PLANNER, PLANNER_MODEL};
use crate::ops::{self, Actor};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// The orchestrator agent's instructions, Hive's own: the owner edits theirs on the dashboard's Instructions tab (Hive::prompt).
pub const PLANNER: &str = include_str!("../../../research/orchestrator.md");
/// What every worker agent hears first, Hive's own: the owner edits theirs on the dashboard's Instructions tab (Hive::prompt).
pub const WORKER: &str = include_str!("../../../research/worker.md");
/// Hive's own instructions by name, which the owner can replace with theirs: the orchestrator agent and worker agents.
pub const PROMPTS: [(&str, &str); 2] = [("orchestrator", PLANNER), ("worker", WORKER)];

impl Hive {
    pub fn plan(self: &Arc<Self>, id: i64) {
        let Some(req) = self.db.get("select * from requests where id=?", args!(id)) else { return };
        self.log(0, 0, id, "orchestrator input", &self.planner_input(&req));
        let outcome = self.plan_inner(&req);
        match outcome {
            Ok(reply) => {
                self.db.run("update requests set status='planned', reply=? where id=?", args!(reply, id));
                self.log(0, 0, id, "hive", &reply);
            }
            Err(e) => {
                self.db.run("update requests set status='failed', reply=? where id=?", args!(format!("Hive couldn't plan this: {e}"), id));
                self.log(0, 0, id, "hive", &format!("Couldn't plan this request: {e}"));
            }
        }
        self.bump();
    }

    /// Retrieve original evidence, never inferred preferences. Bounds keep old conversations out of the harness.
    pub fn history(&self, query: &str, project: &str, before: i64, limit: i64) -> Vec<Value> {
        self.db.all("select r.id, r.at, r.node, r.text,
            (select json_group_array(json_object('id', t.id, 'title', t.title, 'project', t.project,
            'status', t.status, 'outcome', t.outcome)) from tasks t where t.request_id=r.id) as tasks
            from requests r where r.id<? and (instr(lower(r.text),lower(?))>0 or exists
            (select 1 from log l where (l.request_id=r.id or l.task_id in (select id from tasks where request_id=r.id)) and l.who='owner' and instr(lower(l.text),lower(?))>0))
            and (?='' or exists (select 1 from tasks t where t.request_id=r.id and t.project=?))
            order by r.id desc limit ?", args!(before, query, query, project, project, limit.clamp(1, 20))).into_iter().map(|mut r| {
            r["tasks"] = serde_json::from_str(&s(&r["tasks"])).unwrap_or(json!([]));
            r["followups"] = json!(self.db.all("select id, task_id, at, text from log where
                (request_id=? or task_id in (select id from tasks where request_id=?)) and who='owner' order by id desc limit 20",
                args!(r["id"].clone(), r["id"].clone())));
            r
        }).collect()
    }

    /// Compact control-plane index for the orchestrator agent: organized scoped rules, online nodes,
    /// project summaries, active tasks, and a 1-line recent request index. Deep details come via `inspect` / `history`.
    pub(crate) fn planner_input(&self, req: &Value) -> String {
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let req_node = s(&req["node"]);
        let req_nodes = if req_node.is_empty() { vec![] } else { vec![req_node.clone()] };
        let (site, app, folder, project) = (s(&ctx["site"]), s(&ctx["app"]), s(&ctx["folder"]), s(&ctx["project"]));

        let total_rules = self.db.get("select count(*) as n from rules where active=1 and (code is null or code='')", &[])
            .and_then(|r| r["n"].as_i64()).unwrap_or(0) as usize;
        let matching = ops::rules_for(self, &req_nodes, &site, &app, &folder, &project);
        let formatted_rules = ops::format_rules_organized(&matching);
        let shown = matching.iter().filter(|r| r["code"].is_null() || s(&r["code"]).trim().is_empty()).count();
        let hidden_rules = total_rules.saturating_sub(shown);

        let mut t = String::from("The owner's rules:\n");
        if !formatted_rules.is_empty() {
            t += &formatted_rules;
            t.push('\n');
        }
        if hidden_rules > 0 {
            t += &format!("(+{hidden_rules} scoped rules loaded per worker; call inspect(kind=\"rules\") if needed)\n");
        }

        t += if self.repo.is_some() { "\nNodes: vm, hive" } else { "\nNodes: vm" };
        for n in self.db.all("select id, kind, coalesce(display_name,name) as name, seen from nodes order by kind", &[]) {
            let on = if node_online(&n) { "online" } else { "offline" };
            t += &format!(", {} ({}, {on})", s(&n["kind"]), s(&n["name"]));
        }

        let projects = ops::list_projects(self);
        if !projects.is_empty() {
            t += "\n\nProjects:\n";
            for p in projects.iter().take(12) {
                let sum = s(&p["summary"]);
                if sum.is_empty() {
                    t += &format!("- {}\n", s(&p["slug"]));
                } else {
                    t += &format!("- {}: {}\n", s(&p["slug"]), short(&sum, 220));
                }
            }
        }

        t += "\n\nOpen tasks:\n";
        for task in self.db.all("select t.id, t.title, t.status, t.nodes, t.project, t.agent_id, t.depends_on, t.need, a.task_id as on_task from tasks t
            left join agents a on a.id=t.agent_id where t.status in ('open','queued','working','needs','idle') order by t.id", &[]) {
            let who = match (task["agent_id"].as_i64(), task["on_task"].as_i64()) {
                (Some(a), Some(on)) if on != task["id"].as_i64().unwrap_or(0) => format!(", worker {a}, which is on #{on} now"),
                (Some(a), _) => format!(", worker {a}"),
                _ => String::new(),
            };
            let dep = task["depends_on"].as_i64().filter(|&d| d > 0).map(|d| format!(", depends_on #{d}")).unwrap_or_default();
            let need = if s(&task["status"]) == "needs" && !s(&task["need"]).is_empty() {
                format!(", needs: {}", short(&s(&task["need"]), 120))
            } else { String::new() };
            t += &format!("#{} [{}] {} (nodes {}, project {}{who}{dep}{need})\n",
                task["id"], s(&task["status"]), s(&task["title"]), s(&task["nodes"]), s(&task["project"]));
        }

        let before = req["id"].as_i64().unwrap_or(i64::MAX);
        let recent = self.db.all("select id, node, text from requests where id<? order by id desc limit 5", args!(before));
        if !recent.is_empty() {
            t += "\nRecent requests (use inspect or history for details):\n";
            for r in recent.iter().rev() {
                t += &format!("- #{} [{}]: {}\n", r["id"], s(&r["node"]), short(&s(&r["text"]), 140));
            }
        }

        t += &format!("\nRequest #{} from {} ({}):\n{}\n", req["id"], req_node, s(&req["agent"]), s(&req["text"]));
        let raw_ctx = s(&req["context"]);
        if !raw_ctx.is_empty() && raw_ctx != "null" && raw_ctx != "{}" { t += &format!("Context: {}\n", raw_ctx); }
        t
    }

    /// The orchestrator reads (never writes) Hive's own code, so it works in the checkout when this Hive has one.
    fn planner_cwd(&self) -> &std::path::Path { self.repo.as_deref().unwrap_or(&self.state) }

    fn prompt_key(name: &str) -> &str { if name == "agent" { "worker" } else { name } }

    /// The orchestrator's or worker agents' instructions (PROMPTS): the owner's own, edited on the dashboard's Instructions tab,
    /// else Hive's (server/orchestrator.md, server/worker.md). Accepts "agent" as a legacy alias for "worker".
    pub fn prompt(&self, name: &str) -> Option<String> {
        let key = Self::prompt_key(name);
        let own = PROMPTS.iter().find(|p| p.0 == key)?.1;
        let custom = std::fs::read_to_string(self.state.join(format!("{key}.md"))).ok().filter(|t| !t.trim().is_empty())
            .or_else(|| (key == "worker").then(|| std::fs::read_to_string(self.state.join("agent.md")).ok().filter(|t| !t.trim().is_empty())).flatten());
        Some(custom.unwrap_or_else(|| own.into()))
    }

    /// Save the owner's own instructions; empty, or Hive's own, goes back to Hive's.
    pub fn set_prompt(&self, name: &str, text: &str) -> Result<(), String> {
        let key = Self::prompt_key(name);
        let own = PROMPTS.iter().find(|p| p.0 == key).ok_or("There are no such instructions.")?.1;
        let path = self.state.join(format!("{key}.md"));
        if key == "worker" { std::fs::remove_file(self.state.join("agent.md")).ok(); }
        if text.trim().is_empty() || text.trim() == own.trim() { std::fs::remove_file(&path).ok(); return Ok(()); }
        std::fs::write(&path, text).map_err(|e| format!("Couldn't save them: {e}"))
    }

    fn plan_inner(self: &Arc<Self>, req: &Value) -> Result<String, String> {
        let id = req["id"].as_i64().unwrap_or(0);
        if let Engine::Claude { cmd, env } = &self.engine {
            let token = crate::api::random(24);
            let mcp_cfg = if self.local.is_empty() { None } else {
                self.mcp.lock().unwrap().insert(token.clone(), 0);
                Some(json!({ "mcpServers": { "hive": { "type": "http", "url": format!("{}/mcp/{token}", self.local) } } }).to_string())
            };
            let res = crate::claude::plan(cmd, env, self.planner_cwd(), CLAUDE_PLANNER, &self.prompt("orchestrator").unwrap_or_default(),
                &plan_schema(&self.kinds()), &self.planner_input(req), mcp_cfg.as_deref());
            self.mcp.lock().unwrap().remove(&token);
            let (plan, usage) = res?;
            if let Some(u) = usage { self.db.save_usage(&format!("claude-plan-{id}"), 0, &u); }
            return Ok(self.apply_plan(id, req, &plan));
        }
        let codex = self.codex()?;
        let orch_tools: Vec<Value> = crate::tools::orchestrator().iter().map(crate::tools::for_codex).collect();
        let started = codex.request("thread/start", json!({
            "model": PLANNER_MODEL.0, "ephemeral": true, "approvalPolicy": "never", "sandbox": "read-only",
            "cwd": self.planner_cwd().to_string_lossy(), "developerInstructions": self.prompt("orchestrator").unwrap_or_default(),
            "dynamicTools": orch_tools,
        }), 60)?;
        let thread = s(&started["thread"]["id"]);
        let (tx, rx) = mpsc::channel();
        self.watchers.lock().unwrap().insert(thread.clone(), tx);
        let result = (|| {
            codex.request("turn/start", json!({ "threadId": thread, "effort": PLANNER_MODEL.1,
                "input": [{ "type": "text", "text": self.planner_input(req) }], "outputSchema": plan_schema(&self.kinds()) }), 60)?;
            let mut last = String::new();
            loop {
                let (method, params) = rx.recv_timeout(Duration::from_secs(240)).map_err(|_| "the planner took too long".to_string())?;
                if method == "thread/tokenUsage/updated" { self.db.save_usage(&thread, 0, &params["tokenUsage"]["total"]); }
                if method == "item/completed" && params["item"]["type"] == "agentMessage" { last = s(&params["item"]["text"]); }
                if method == "turn/completed" {
                    if let Some(e) = params["turn"]["error"].as_object() { return Err(format!("planner error: {}", s(&e["message"].clone()))); }
                    break;
                }
            }
            crate::claude::parse_json_text(&last)
        })();
        self.watchers.lock().unwrap().remove(&thread);
        let plan = result?;
        Ok(self.apply_plan(id, req, &plan))
    }

    pub fn apply_plan(self: &Arc<Self>, id: i64, req: &Value, plan: &Value) -> String {
        // A session outside Hive (a request with an `agent`) writes its own tasks with `hive mcp`: it has the context the
        // orchestrator lacks.
        if !s(&req["agent"]).is_empty() { self.bump(); return s(&plan["reply"]); }
        for p in plan["projects"].as_array().into_iter().flatten() {
            if let Err(e) = ops::upsert_project(self, Actor::orchestrator(), &s(&p["slug"]), &s(&p["title"]), &s(&p["summary"]), None) {
                self.log(0, 0, id, "hive", &format!("Couldn't update project: {e}"));
            }
        }
        for r in plan["rules"].as_array().into_iter().flatten() {
            if let Err(e) = ops::add_rule(self, &s(&r["text"]), &s(&r["quote"]), &s(&r["scope"])) {
                self.log(0, 0, id, "hive", &format!("Couldn't save rule: {e}"));
            }
        }
        let messaged: HashSet<i64> = plan["messages"].as_array().into_iter().flatten()
            .filter_map(|m| m["task"].as_i64()).collect();
        let mut granted_tasks = Vec::new();
        for g in plan["grant"].as_array().into_iter().flatten() {
            let tid = g["task"].as_i64().unwrap_or(0);
            match ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&g["nodes"])) {
                Ok(_) => { if tid > 0 { granted_tasks.push(tid); } }
                Err(e) => self.log(0, tid, id, "hive", &format!("Couldn't grant nodes to task #{tid}: {e}")),
            }
        }
        for t in plan["tasks"].as_array().into_iter().flatten() { self.add_task(id, t); }
        for t in plan["start"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
            if let Err(e) = self.start_now(t) { self.log(0, t, id, "hive", &format!("Couldn't start task #{t}: {e}")); }
        }
        for t in plan["drop"].as_array().into_iter().flatten().filter_map(Value::as_i64) { self.drop_task(t); }
        for m in plan["messages"].as_array().into_iter().flatten() {
            let tid = m["task"].as_i64().unwrap_or(0);
            if let Err(e) = self.message_task(tid, id, &s(&m["text"]), "owner") {
                self.log(0, tid, id, "hive", &format!("Couldn't pass the message to task #{tid}: {e}"));
            }
        }
        // If a task received a live capability grant without an explicit message, wake/refresh its worker so its tools update immediately.
        for tid in granted_tasks {
            if !messaged.contains(&tid) {
                let has_agent = self.db.get("select agent_id from tasks where id=? and agent_id is not null", args!(tid)).is_some();
                if has_agent {
                    self.message_task(tid, id, "Additional device nodes were granted to your task; your updated tools are now active.", "hive").ok();
                }
            }
        }
        self.bump();
        let _ = now();
        s(&plan["reply"])
    }
}

pub(crate) fn plan_schema(kinds: &[String]) -> Value {
    let st = json!({ "type": "string" });
    let int = json!({ "type": "integer" });
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["reply", "tasks", "messages", "grant", "rules", "projects", "start", "drop"],
        "properties": {
            "reply": st,
            "tasks": { "type": "array", "items": { "type": "object", "additionalProperties": false,
                "required": ["title", "quote", "nodes", "level", "project", "depends_on", "continue_worker", "every"],
                "properties": { "title": st, "quote": st, "project": st,
                    "nodes": { "type": "array", "items": { "type": "string", "enum": kinds } },
                    "level": { "type": "string", "enum": ["easy", "normal", "hard", "hardest"] },
                    "depends_on": int, "continue_worker": int, "every": int } } },
            "messages": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["task", "text"],
                "properties": { "task": int, "text": st } } },
            "grant": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["task", "nodes"],
                "properties": { "task": int, "nodes": { "type": "array", "items": { "type": "string", "enum": kinds } } } } },
            "rules": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["text", "quote", "scope"],
                "properties": { "text": st, "quote": st, "scope": st } } },
            "projects": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["slug", "title", "summary"],
                "properties": { "slug": st, "title": st, "summary": st } } },
            "start": { "type": "array", "items": int },
            "drop": { "type": "array", "items": int },
        }
    })
}
