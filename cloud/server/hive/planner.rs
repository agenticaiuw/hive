//! Orchestrator planner loop, context builder, prompt management, and plan application.

use super::{chat_selection_with_models, gates, list, node_online, runner, Hive};
use crate::{args, db::now, ops::{self, Actor}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub const PLANNER: &str = include_str!("../../prompts/orchestrator.md");
pub const WORKER: &str = include_str!("../../prompts/worker.md");
pub const PROMPTS: [(&str, &str); 2] = [("orchestrator", PLANNER), ("worker", WORKER)];

pub fn render_prompt(template: &str, active_tags: &[String]) -> String {
    let has = |tag: &str| active_tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
    let mut out = template.to_string();
    for tag in ["mac", "windows", "phone", "browser", "desktop", "life_coach"] {
        let (open, close) = (format!("{{{{#{tag}}}}}"), format!("{{{{/{tag}}}}}"));
        while let Some(s) = out.find(&open) {
            let body_start = s + open.len();
            let Some(rel_e) = out[body_start..].find(&close) else { break };
            let end = body_start + rel_e + close.len();
            let inner = if has(tag) { out[body_start..body_start + rel_e].to_string() } else { String::new() };
            out.replace_range(s..end, &inner);
        }
    }
    while out.contains("  ") { out = out.replace("  ", " "); }
    out.trim().to_string()
}

impl Hive {
    pub fn plan(self: &Arc<Self>, id: i64) {
        struct Guard<'a>(&'a Hive);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.planning.store(false, Ordering::SeqCst);
                self.0.bump();
                if self.0.pending_restart.swap(false, Ordering::SeqCst) {
                    crate::vm::restart_server();
                }
            }
        }
        let _guard = Guard(self);
        let Some(req) = self.db.get("select * from requests where id=?", args!(id)) else { return };
        let is_monitor = s(&req["node"]).starts_with("monitor:#");
        let input = self.planner_input(&req);
        self.log(0, 0, id, "orchestrator input", &input);
        match self.plan_inner(&req, &input) {
            Ok(reply) => {
                self.db.run("update requests set status='planned', reply=? where id=?", args!(reply, id));
                self.settle_burst(id, true);
                if !reply.trim().is_empty() { self.log(0, 0, id, "hive", &reply); }
            }
            Err(e) => {
                self.db.run("update requests set status='failed', reply=? where id=?", args!(format!("Hive couldn't plan this: {e}"), id));
                self.settle_burst(id, false);
                self.log(0, 0, id, if is_monitor { "monitor" } else { "hive" }, &format!("Couldn't plan this request: {e}"));
            }
        }
    }

    pub fn history(&self, query: &str, project: &str, before: i64, limit: i64) -> Vec<Value> {
        let cap = limit.clamp(1, 20) as usize;
        let ids_col = |sql: &str, a: &[Value], col: &str| -> Vec<i64> { self.db.all(sql, a).into_iter().filter_map(|r| r[col].as_i64()).collect() };
        let proj_ids: Option<HashSet<i64>> = (!project.is_empty()).then(|| ids_col("select distinct request_id from tasks where project=? and request_id>0 and request_id<?", args!(project, before), "request_id").into_iter().collect());
        if proj_ids.as_ref().is_some_and(HashSet::is_empty) { return vec![]; }
        let mut ids: Vec<i64> = if query.is_empty() {
            proj_ids.as_ref().map(|s| s.iter().copied().collect()).unwrap_or_else(|| ids_col("select id from requests where id<? order by id desc limit ?", args!(before, cap as i64), "id"))
        } else {
            let mut cands: HashSet<i64> = ids_col("select id from requests where id<? and instr(lower(text),lower(?))>0 order by id desc limit 200", args!(before, query), "id").into_iter().collect();
            cands.extend(ids_col("select distinct request_id from log where who='owner' and request_id>0 and request_id<? and instr(lower(text),lower(?))>0", args!(before, query), "request_id"));
            let tids = ids_col("select distinct task_id from log where who='owner' and task_id>0 and instr(lower(text),lower(?))>0", args!(query), "task_id");
            for chunk in tids.chunks(200) {
                let sql = format!("select distinct request_id from tasks where id in ({}) and request_id>0 and request_id<?", vec!["?"; chunk.len()].join(","));
                let mut p: Vec<Value> = chunk.iter().map(|&id| json!(id)).collect();
                p.push(json!(before));
                cands.extend(ids_col(&sql, &p, "request_id"));
            }
            if let Some(set) = &proj_ids { cands.retain(|id| set.contains(id)); }
            cands.into_iter().collect()
        };
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids.dedup();
        let mut out = Vec::with_capacity(cap);
        for chunk in ids.chunks(200) {
            let need = cap - out.len();
            if need == 0 { break; }
            let sql = format!("select r.id,r.at,r.node,r.text,(select json_group_array(json_object('id',t.id,'title',t.title,'project',t.project,'status',t.status,'outcome',t.outcome)) from tasks t where t.request_id=r.id) as tasks from requests r where r.id in ({}) order by r.id desc limit ?", vec!["?"; chunk.len()].join(","));
            let mut p: Vec<Value> = chunk.iter().map(|&id| json!(id)).collect();
            p.push(json!(need as i64));
            for mut r in self.db.all(&sql, &p) {
                r["tasks"] = serde_json::from_str(&s(&r["tasks"])).unwrap_or(json!([]));
                r["followups"] = json!(self.db.all("select id,task_id,at,text from log where request_id=? and who='owner' union select l.id,l.task_id,l.at,l.text from tasks t join log l on l.task_id=t.id where t.request_id=? and l.who='owner' order by id desc limit 20", args!(r["id"].clone(), r["id"].clone())));
                out.push(r);
            }
        }
        out
    }

    pub(crate) fn planner_input(&self, req: &Value) -> String {
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let rn = s(&req["node"]);
        if let Some(mon_tid) = rn.strip_prefix("monitor:#").and_then(|x| x.parse::<i64>().ok()).or_else(|| rn.starts_with("monitor:#").then(|| ctx["monitor_task"].as_i64()).flatten()) {
            let t_now = now();
            let row = self.db.get("select t.id,t.title,t.status,t.nodes,t.project,t.agent_id,t.progress,t.why,t.need,t.at,t.updated,coalesce(r.context,'{}') as rctx from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(mon_tid));
            let (proj, folder, tnodes) = row.as_ref().map(|r| {
                let rc: Value = serde_json::from_str(&s(&r["rctx"])).unwrap_or(json!({}));
                (s(&r["project"]), s(&rc["folder"]), list(&r["nodes"]))
            }).unwrap_or_default();
            let matching = ops::rules_for(self, &tnodes, "", "", &folder, &proj);
            let (fmt, _) = hive_protocol::rules::select_context_rules(&matching, "session_start", &folder, &s(&req["text"]), true, 2400);
            let mut t = if fmt.is_empty() { String::new() } else { format!("Active rules for #{mon_tid}:\n{fmt}\n\n") };
            if let Some(r) = &row {
                let (age_m, idle_m) = ((t_now - r["at"].as_i64().unwrap_or(t_now)).max(0) / 60_000, (t_now - r["updated"].as_i64().unwrap_or(t_now)).max(0) / 60_000);
                t += &format!("Target task #{mon_tid} [{} | {age_m}m, idle {idle_m}m] {} (nodes {}, project {}, worker {})\n", s(&r["status"]), s(&r["title"]), s(&r["nodes"]), proj, r["agent_id"].as_i64().unwrap_or(0));
                for (lbl, val) in [("Progress", s(&r["progress"])), ("Why", s(&r["why"])), ("Needs", s(&r["need"]))] { if !val.trim().is_empty() { t += &format!("{lbl}: {}\n", short(val.trim(), 200)); } }
            }
            if let Some(arr) = self.locks().as_array().filter(|a| !a.is_empty()) {
                t += &format!("Active locks: {}\n", arr.iter().map(|l| format!("{} (agent {})", s(&l["lock"]), l["agent"])).collect::<Vec<_>>().join(", "));
            }
            let logs = self.db.all("select who, substr(text,1,240) as text from log where task_id=? and who not in ('orchestrator input','session input','model input') order by id desc limit 20", args!(mon_tid));
            if !logs.is_empty() {
                t += "\nLast task logs (oldest to newest):\n";
                for l in logs.iter().rev() { t += &format!("- [{}] {}\n", s(&l["who"]), short(ops::summary_text(&s(&l["text"])), 220)); }
            }
            t += &format!("\nMonitor request #{} ({rn}):\n{}\n", req["id"], s(&req["text"]));
            let raw = s(&req["context"]);
            if !raw.is_empty() && raw != "null" && raw != "{}" { t += &format!("Context: {raw}\n"); }
            return t;
        }
        let rns = if rn.is_empty() { vec![] } else { vec![rn.clone()] };
        let total = self.db.get("select count(*) as n from rules where active=1 and (code is null or code='')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0) as usize;
        let site_ctx = crate::db::memory::normalize_host(&if !s(&ctx["site"]).is_empty() { s(&ctx["site"]) } else { s(&ctx["url"]) });
        let matching = ops::rules_for(self, &rns, &site_ctx, &s(&ctx["app"]), &s(&ctx["folder"]), &s(&ctx["project"]));
        let (fmt, _) = hive_protocol::rules::select_context_rules(&matching, "session_start", &s(&ctx["folder"]), &s(&req["text"]), true, 4800);
        let hidden = total.saturating_sub(matching.iter().filter(|r| r["code"].is_null() || s(&r["code"]).trim().is_empty()).count());
        let mut t = String::from("The owner's rules:\n");
        if !fmt.is_empty() { t += &fmt; t.push('\n'); }
        if hidden > 0 { t += &format!("(+{hidden} scoped rules loaded per worker; call inspect(kind=\"rules\") if needed)\n"); }
        t += if self.repo.is_some() { "\nNodes: vm, hive" } else { "\nNodes: vm" };
        for n in self.db.all("select id,kind,coalesce(display_name,name) as name,seen from nodes order by kind", &[]) {
            t += &format!(", {} ({}, {})", s(&n["kind"]), s(&n["name"]), if node_online(&n) { "online" } else { "offline" });
        }
        let projects = ops::list_projects(self);
        if !projects.is_empty() {
            t += "\n\nProjects:\n";
            for p in projects.iter().take(12) {
                let sum = s(&p["summary"]);
                t += &if sum.is_empty() { format!("- {}\n", s(&p["slug"])) } else { format!("- {}: {}\n", s(&p["slug"]), short(&sum, 220)) };
            }
        }
        let t_now = now();
        let open = self.db.all(
            "select t.id,t.title,t.status,t.nodes,t.project,t.agent_id,t.depends_on,t.need,t.progress,t.provider,t.at,t.updated,a.task_id as on_task,l.at as last_at,l.who as last_who,substr(l.text,1,160) as last_text \
             from tasks t left join agents a on a.id=t.agent_id \
             left join log l on l.id=(select id from log where task_id=t.id and who in ('progress','agent','command','tool-item','needs you') order by id desc limit 1) \
             where t.status in ('open','queued','working','needs','idle') order by t.id",
            &[],
        );
        let cnt = |st: &str| open.iter().filter(|r| s(&r["status"]) == st).count();
        t += &format!("\n\nOpen tasks ({} working, {} needs, {} queued):\n", cnt("working"), cnt("needs"), cnt("queued"));
        for task in &open {
            let tid = task["id"].as_i64().unwrap_or(0);
            let last_at = task["last_at"].as_i64().or_else(|| task["updated"].as_i64()).unwrap_or(t_now);
            let (age_m, idle_m) = ((t_now - task["at"].as_i64().unwrap_or(t_now)).max(0) / 60_000, (t_now - last_at).max(0) / 60_000);
            let who = match (task["agent_id"].as_i64(), task["on_task"].as_i64()) { (Some(a), Some(on)) if on != tid => format!(", worker {a}, on #{on}"), (Some(a), _) => format!(", worker {a}"), _ => String::new() };
            let dep = task["depends_on"].as_i64().filter(|&d| d > 0).map(|d| format!(", depends_on #{d}")).unwrap_or_default();
            let prog = { let p = s(&task["progress"]); let p = ops::summary_text(&p); if p.is_empty() { String::new() } else { format!(", progress: {}", short(p, 140)) } };
            let lwho = s(&task["last_who"]);
            let ev = if lwho.is_empty() { String::new() } else { format!(", last [{lwho}]: {}", short(ops::summary_text(&s(&task["last_text"])), 120)) };
            let need = if s(&task["status"]) == "needs" && !s(&task["need"]).is_empty() { format!(", needs: {}", short(&s(&task["need"]), 140)) } else { String::new() };
            t += &format!("#{tid} [{} | {age_m}m, idle {idle_m}m] {} (nodes {}, project {}{who}{dep}{prog}{ev}{need})\n", s(&task["status"]), s(&task["title"]), s(&task["nodes"]), s(&task["project"]));
        }
        let locks = self.locks();
        if let Some(arr) = locks.as_array().filter(|a| !a.is_empty()) {
            t += &format!("Active locks: {}\n", arr.iter().map(|l| format!("{} (agent {})", s(&l["lock"]), l["agent"])).collect::<Vec<_>>().join(", "));
        }
        let (ss_count, ss_text) = gates::active_session_state(self, &rns, &site_ctx, &s(&ctx["app"]), &s(&ctx["folder"]), &s(&ctx["project"]));
        if ss_count > 0 { t += &format!("\nAnchored session constraints (`session_state`):\n{ss_text}"); }
        let p_brief = crate::db::brief::compile_context_brief(self, &s(&ctx["folder"]), &s(&ctx["project"]), Some(1200));
        let pb_txt = s(&p_brief["brief_text"]);
        if !pb_txt.is_empty() { t += &format!("\n{pb_txt}\n"); }
        let recent = self.db.all("select id,node,text,reply from requests where id<? and node not like 'monitor:#%' and coalesce(agent,'')='' order by id desc limit 6", args!(req["id"].as_i64().unwrap_or(i64::MAX)));
        if !recent.is_empty() {
            t += "\nRecent conversation (oldest to newest; use inspect/history for older):\n";
            for r in recent.iter().rev() {
                t += &format!("- #{} [{}] Owner: {}\n", r["id"], s(&r["node"]), short(&s(&r["text"]), 1200));
                let rep = s(&r["reply"]);
                if !rep.trim().is_empty() { t += &format!("  Orchestrator: {}\n", short(&rep, 1200)); }
            }
        }
        t += &format!("\nRequest #{} from {} ({}):\n{}\n", req["id"], rn, s(&req["agent"]), s(&req["text"]));
        let raw = s(&req["context"]);
        if !raw.is_empty() && raw != "null" && raw != "{}" { t += &format!("Context: {raw}\n"); }
        let also = self.db.all("select id,text from requests where status='planning' and id<>? and coalesce(agent,'')='' order by id", args!(req["id"].as_i64().unwrap_or(0)));
        if !also.is_empty() {
            t += "\nThe owner also sent these to the same chat while you were busy. None is answered yet: answer every one in this same reply, and check the recent replies first so you don't redo work already started.\n";
            for r in &also { t += &format!("- #{}: {}\n", r["id"], short(&s(&r["text"]), 1200)); }
        }
        t
    }

    fn prompt_key(name: &str) -> &str {
        if name == "agent" {
            "worker"
        } else {
            name
        }
    }

    pub fn prompt(&self, name: &str) -> Option<String> {
        let key = Self::prompt_key(name);
        let own = PROMPTS.iter().find(|p| p.0 == key)?.1;
        let custom =
            std::fs::read_to_string(self.state.join(format!("{key}.md"))).ok().filter(|t| !t.trim().is_empty());
        Some(custom.unwrap_or_else(|| own.into()))
    }

    pub fn set_prompt(&self, name: &str, text: &str) -> Result<(), String> {
        let key = Self::prompt_key(name);
        let own = PROMPTS.iter().find(|p| p.0 == key).ok_or("There are no such instructions.")?.1;
        let path = self.state.join(format!("{key}.md"));
        if text.trim().is_empty() || text.trim() == own.trim() {
            std::fs::remove_file(&path).ok();
            return Ok(());
        }
        std::fs::write(&path, text).map_err(|e| format!("Couldn't save them: {e}"))
    }

    pub fn prompt_for(&self, name: &str, active_nodes: &[String]) -> String {
        let raw = self.prompt(name).unwrap_or_default();
        let mut tags: Vec<String> = active_nodes.iter().map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect();
        if tags.iter().any(|t| t == "mac" || t == "windows") { tags.push("desktop".into()); }
        if self.db.get("select slug from apps where slug='life-coach'", &[]).is_some() { tags.push("life_coach".into()); }
        render_prompt(&raw, &tags)
    }

    fn plan_inner(self: &Arc<Self>, req: &Value, input: &str) -> Result<String, String> {
        let id = req["id"].as_i64().unwrap_or(0);
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let eng = self.resolve_engine(&s(&ctx["provider"]))?;
        let selection = chat_selection_with_models(&eng, &ctx, &self.raw_provider_models(Self::engine_id(&eng)))?;
        let (cwd, tok) = (self.repo.as_deref().unwrap_or(&self.state), crate::api::random(24));
        let mcp_url = (!self.local.is_empty()).then(|| {
            self.mcp.lock().unwrap().insert(tok.clone(), (0, 0));
            format!("{}/mcp/{tok}", self.local)
        });
        let kinds = self.kinds();
        let (prompt, schema) = (self.prompt_for("orchestrator", &kinds), plan_schema(&kinds));
        let res = runner::plan(
            &eng,
            cwd,
            &self.state,
            runner::PlanOpts {
                prompt: &prompt,
                schema: &schema,
                input,
                mcp_url: mcp_url.as_deref(),
                selection: (&selection.0, &selection.1),
                timeout_secs: 900,
                read_only: false,
            },
        );
        self.mcp.lock().unwrap().remove(&tok);
        self.release_all(0);
        let (plan, usage) = res?;
        if let Some(u) = usage {
            self.db.save_usage(&format!("plan-{id}"), 0, &u);
        }
        Ok(self.apply_plan(id, req, &plan))
    }

    pub fn apply_plan(self: &Arc<Self>, id: i64, req: &Value, plan: &Value) -> String {
        if !s(&req["agent"]).is_empty() {
            self.bump();
            return s(&plan["reply"]);
        }
        for p in plan["projects"].as_array().into_iter().flatten() {
            if let Err(e) = ops::upsert_project_full(
                self,
                Actor::orchestrator(),
                &s(&p["slug"]),
                &s(&p["title"]),
                &s(&p["summary"]),
                None,
                (None, None),
            ) {
                self.log(0, 0, id, "hive", &format!("Couldn't update project: {e}"));
            }
        }
        for r in plan["rules"].as_array().into_iter().flatten() {
            if let Err(e) = ops::add_rule(self, &s(&r["text"]), &s(&r["quote"]), &s(&r["scope"])) {
                self.log(0, 0, id, "hive", &format!("Couldn't save rule: {e}"));
            }
        }
        let messaged: HashSet<i64> =
            plan["messages"].as_array().into_iter().flatten().filter_map(|m| m["task"].as_i64()).collect();
        let mut granted = Vec::new();
        for g in plan["grant"].as_array().into_iter().flatten() {
            let tid = g["task"].as_i64().unwrap_or(0);
            if ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&g["nodes"])).is_ok() && tid > 0 {
                granted.push(tid);
            }
        }
        for t in plan["tasks"].as_array().into_iter().flatten() {
            self.add_task(id, t);
        }
        for t in plan["start"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
            self.start_now(t).ok();
        }
        for t in plan["drop"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
            self.drop_task(t);
        }
        for m in plan["messages"].as_array().into_iter().flatten() {
            let tid = m["task"].as_i64().unwrap_or(0);
            if let Err(e) = self.message_task(tid, id, &s(&m["text"]), "orchestrator") {
                self.log(0, tid, id, "hive", &format!("Couldn't pass the message to task #{tid}: {e}"));
            }
        }
        for tid in granted {
            if !messaged.contains(&tid)
                && self
                    .db
                    .get("select agent_id from tasks where id=? and agent_id is not null", args!(tid))
                    .is_some()
            {
                self.message_task(
                    tid,
                    id,
                    "Additional device nodes were granted to your task; your updated tools are now active.",
                    "hive",
                )
                .ok();
            }
        }
        self.bump();
        s(&plan["reply"])
    }
}

pub(crate) fn plan_schema(kinds: &[String]) -> Value {
    let (st, int) = (json!({"type":"string"}), json!({"type":"integer"}));
    let obj = |req: &[&str], props: Value| json!({"type":"object","additionalProperties":false,"required":req,"properties":props});
    let arr = |item: Value| json!({"type":"array","items":item});
    let ns = arr(json!({"type":"string","enum":kinds}));
    obj(
        &["reply", "tasks", "messages", "grant", "rules", "projects", "start", "drop"],
        json!({
            "reply": st,
            "tasks": arr(obj(&["title","quote","nodes","project","provider","model","effort","depends_on","continue_worker","every"],
                json!({"title":st,"quote":st,"project":st,"provider":st,"model":st,"effort":st,"nodes":ns,"depends_on":int,"continue_worker":int,"every":int}))),
            "messages": arr(obj(&["task","text"], json!({"task":int,"text":st}))),
            "grant": arr(obj(&["task","nodes"], json!({"task":int,"nodes":ns}))),
            "rules": arr(obj(&["text","quote","scope"], json!({"text":st,"quote":st,"scope":st}))),
            "projects": arr(obj(&["slug","title","summary"], json!({"slug":st,"title":st,"summary":st}))),
            "start": arr(int.clone()),
            "drop": arr(int),
        }),
    )
}
