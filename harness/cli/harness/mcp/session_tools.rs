//! MCP tool dispatch, shared session/panel context helpers, and device/sessions/task creation tools.
use super::normalize::resolve_rule_scope;
use super::super::{canonical_folder, harness_kind, hook_state, infer_project, lookup_session_at, preferences, sessions_file, urlencode};
use super::{end_tools, local_agent, panel_tools, ui_rev, Hive, Session};
use serde_json::{json, Value};

pub(super) type ToolResult = Result<(String, Vec<String>, Option<Value>), String>;

pub(super) struct ToolCtx<'a> {
    pub(super) name: &'a str,
    pub(super) a: &'a Value,
    pub(super) me: &'a Session,
    pub(super) hive: Hive<'a>,
}

impl<'a> ToolCtx<'a> {
    pub(super) fn ok(&self, s: String) -> ToolResult { Ok((s, vec![], None)) }
    pub(super) fn ok_panel(&self, s: String, panel: Value) -> ToolResult { Ok((s, vec![], Some(panel))) }
    pub(super) fn id(&self, k: &str) -> Result<i64, String> { self.a[k].as_i64().ok_or(format!("give {k} as a number")) }
    pub(super) fn text(&self, k: &str) -> String { self.a[k].as_str().unwrap_or("").to_string() }

    pub(super) fn resolve_ctx(&self) -> (String, String, String, String) {
        let explicit_f = canonical_folder(&self.text("folder"));
        let me_f = canonical_folder(&self.me.folder);
        let mut f = if !explicit_f.is_empty() { explicit_f } else { me_f };
        let raw = self.text("session");
        let h_kind = harness_kind(&self.me.name);
        let env_sid = match h_kind {
            "antigravity" => std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok(),
            "claude" => std::env::var("CLAUDE_SESSION_ID").ok(),
            "codex" => std::env::var("CODEX_THREAD_ID").ok(),
            _ => None,
        }
        .or_else(|| (!cfg!(test)).then(|| std::env::var("HIVE_SESSION_ID").ok()).flatten())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
        let (bare, agent) = if !raw.trim().is_empty() {
            let s = raw.trim().to_string();
            let h = harness_kind(&self.me.name);
            let ag = if s.contains(':') || h.is_empty() { s.clone() } else { format!("{h}:{s}") };
            let b = s.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(s);
            (b, ag)
        } else if !self.me.pinned {
            if let Some(es) = env_sid {
                let h = harness_kind(&self.me.name);
                let ag = if es.contains(':') || h.is_empty() { es.clone() } else { format!("{h}:{es}") };
                let b = es.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(es);
                (b, ag)
            } else if let Some((b, ag, lf)) = sessions_file().and_then(|p| lookup_session_at(&p, &self.me.name, &f)) {
                if !lf.is_empty() && canonical_folder(&self.text("folder")).is_empty() { f = lf; }
                (b, ag)
            } else {
                let b = self.me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| self.me.name.clone());
                (b, self.me.name.clone())
            }
        } else {
            let b = self.me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| self.me.name.clone());
            (b, self.me.name.clone())
        };
        let p = { let p = self.text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
        (f, p, bare, agent)
    }

    pub(super) fn mark_recorded(&self, sess_id: &str, allow_prepay: bool) {
        if !sess_id.is_empty() {
            hook_state::mark_task_recorded(&hook_state::default_path(), sess_id, allow_prepay);
        }
    }

    pub(super) fn save_rule(&self, r: &Value, session: &str, folder: &str) -> Result<(i64, Option<String>), String> {
        let is_prop = r["status"].as_str().is_some_and(|st| st.trim().eq_ignore_ascii_case("proposed"));
        let scope = r["scope"].as_str().ok_or("Give the rule scope (empty string for global).")?;
        let (eff_scope, note) = if is_prop { (scope.trim().into(), None) } else { resolve_rule_scope(scope, folder, r["quote"].as_str().unwrap_or(""), r["owner_confirmed_global"] == true) };
        let mut body = json!({"scope":eff_scope,"text":r["rule"],"quote":r["quote"],"when":r["when"]});
        for k in ["rationale", "failure_mode", "tradeoff", "synthesis_note", "path_glob", "verifier_snippet"] { if !r[k].is_null() { body[k] = r[k].clone(); } }
        if is_prop { body["status"] = json!("proposed"); }
        if self.name == "add_rule" { body["replaces"] = r["replaces"].clone(); body["check_cmd"] = r["check_cmd"].clone(); }
        let res = (self.hive)("POST", "/api/rules", Some(&body))?;
        let id = res["id"].as_i64().filter(|id| *id > 0).ok_or("Hive did not confirm the rule.")?;
        if is_prop {
            let sum = res["dry_run"]["summary"].as_str().unwrap_or("staged for review");
            return Ok((id, Some(format!("Staged non-blocking rule proposal #{id} in Settings -> Rules & Vault ({sum})."))));
        }
        preferences::confirmed(&hook_state::default_path(), session, id);
        hook_state::clear_pending_rule_cue(&hook_state::default_path(), session);
        Ok((id, note))
    }

    pub(super) fn load_panel(&self, folder: &str, project: &str, sess_id: &str) -> Result<Value, String> {
        let eff_sess = sess_id.trim();
        let rows = if !eff_sess.is_empty() {
            let mut rows = (self.hive)("GET", &format!("/api/tasks?session={}", urlencode(eff_sess)), None)?;
            rows.as_array_mut().ok_or("Hive did not return a task list.")?.retain(|t| t["status"] != "dropped");
            rows
        } else { json!([]) };
        Ok(json!({"session": eff_sess, "project": project, "folder": folder, "ui_rev": ui_rev(), "sessions": [], "tasks": rows}))
    }

    // A failed follow-up read must not turn a successful write into a retry.
    pub(super) fn panel_state(&self, folder: &str, project: &str, sess_id: &str) -> Value {
        self.load_panel(folder, project, sess_id).unwrap_or_else(|err| json!({"session": sess_id, "refreshError": err, "ui_rev": ui_rev()}))
    }
}

pub(crate) fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> ToolResult {
    let ctx = ToolCtx { name, a, me, hive };
    match name {
        "device" => match ctx.text("action").trim() {
            "" | "list" => ctx.ok(serde_json::to_string(&hive("GET", "/api/device/tools", None)?).unwrap_or_default()),
            "call" => {
                let tname = ctx.text("tool");
                if tname.trim().is_empty() { return Err("Give tool name (call device(action=\"list\") to see available tools).".into()); }
                let (_, _, _, agent_name) = ctx.resolve_ctx();
                let args = if a["args"].is_object() { a["args"].clone() } else { json!({}) };
                let call_key = format!(
                    "dev-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
                );
                let mut body = json!({"tool": tname.trim(), "args": args, "session": agent_name, "_call_key": call_key});
                if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) { body["task"] = json!(tid); }
                let r = match hive("POST", "/api/device/call", Some(&body)) {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = hive("POST", "/api/device/cancel", Some(&json!({"call_key": call_key, "session": agent_name})));
                        return Err(e);
                    }
                };
                let imgs: Vec<String> = r["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                Ok((r["text"].as_str().unwrap_or("OK").into(), imgs, None))
            }
            other => Err(format!("Unknown device action '{other}' (use list|call).")),
        },
        "sessions" => match ctx.text("action").trim() {
            "" | "list" => {
                let (_, _, sess_id, _) = ctx.resolve_ctx();
                let path = if sess_id.is_empty() { "/api/sessions".into() } else { format!("/api/sessions?session={}", urlencode(&sess_id)) };
                ctx.ok(serde_json::to_string(&hive("GET", &path, None)?).unwrap_or_default())
            }
            "message" => {
                let tid = ctx.id("task")?;
                hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text":format!("[from {}]: {}", me.name, ctx.text("text")),"sender":"agent"})))?;
                ctx.ok(format!("Delivered message to session #{tid}."))
            }
            other => Err(format!("Unknown sessions action '{other}' (use list|message).")),
        },
        "add_tasks" => run_add_tasks(&ctx),
        "start_tasks" => run_start_tasks(&ctx),
        "handoff" => local_agent::run_handoff(&ctx),
        "end_tasks" => end_tools::run_end_tasks(&ctx),
        "ask_owner" => end_tools::run_ask_owner(&ctx),
        "add_rule" => end_tools::run_add_rule(&ctx),
        "get_rules" => end_tools::run_get_rules(&ctx),
        "memory" => end_tools::run_memory(&ctx),
        "objects" => end_tools::run_objects(&ctx),
        "task_status" => panel_tools::run_task_status(&ctx),
        "tasks_panel_action" => panel_tools::run_tasks_panel_action(&ctx),
        "ui" => panel_tools::run_ui(&ctx),
        "set_project_workspace" => panel_tools::run_set_project_workspace(&ctx),
        "vitals" => panel_tools::run_vitals(&ctx),
        "reinstall" => panel_tools::run_reinstall(&ctx),
        _ => Err(format!("Hive has no tool {name}")),
    }
}

fn run_add_tasks(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    let (folder, project, sess_id, agent_name) = ctx.resolve_ctx();
    hook_state::session_base_head(&hook_state::default_path(), &folder, &sess_id);
    let items = a["tasks"].as_array().filter(|v| !v.is_empty());
    let is_owner_assignee = |v: &Value| v["assignee"].as_str().is_some_and(|x| matches!(x.trim().to_ascii_lowercase().as_str(), "owner" | "human" | "user" | "me"));
    if is_owner_assignee(a) || items.is_some_and(|arr| arr.iter().any(is_owner_assignee)) {
        return Err("Cannot create `assignee=\"owner\"` tasks via `add_tasks`. Use `ask_owner` or `end_tasks(status=\"waiting_for_owner\", ...)` when owner input or approval is needed.".into());
    }
    let title = ctx.text("title");
    let quote = if let Some(items) = items {
        items.iter().filter_map(|x| x["quote"].as_str().or(x["title"].as_str())).take(4).collect::<Vec<_>>().join("; ")
    } else {
        if title.trim().is_empty() { return Err("Give title (or tasks: [{title, quote}, ...]).".into()); }
        let q = ctx.text("quote");
        if q.trim().is_empty() { title.clone() } else { q }
    };
    let req_text = [sess_id.as_str(), agent_name.as_str()]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .find_map(|sid| hook_state::pending_prompt_full(&hook_state::default_path(), sid).map(|(_, full)| full))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| quote.clone());
    let req = match a["request"].as_i64() {
        Some(r) => r,
        None => hive("POST", "/api/requests", Some(&json!({"text":req_text,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
    };
    let mut body = json!({"request":req,"agent":agent_name,"project":project,"mode":"external","nodes":[crate::os::KIND]});
    let (exp_m, exp_e) = (ctx.text("model").trim().to_string(), ctx.text("effort").trim().to_string());
    if !exp_m.is_empty() { body["model"] = json!(exp_m); }
    if !exp_e.is_empty() { body["effort"] = json!(exp_e); }
    if let Some(sid) = agent_name.strip_prefix("antigravity:") {
        if exp_m.is_empty() || exp_e.is_empty() {
            if let Some((m, e)) = super::super::detect_agy_model_effort(sid) {
                body["provider"] = json!("antigravity");
                if exp_m.is_empty() && !m.is_empty() { body["model"] = json!(m); }
                if exp_e.is_empty() && !e.is_empty() { body["effort"] = json!(e); }
            }
        }
    }
    for k in ["due_at", "estimated_mins", "writes", "reads"] { if !a[k].is_null() { body[k] = a[k].clone(); } }
    if let Some(items) = items { body["tasks"] = json!(items); } else {
        body["title"] = json!(title);
        body["quote"] = json!(quote);
        if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
        if !a["depends_on"].is_null() { body["depends_on"] = a["depends_on"].clone(); }
    }
    let res = hive("POST", "/api/tasks", Some(&body))?;
    ctx.mark_recorded(&sess_id, true);
    let list: Vec<String> = res["tasks"].as_array().into_iter().flatten().map(|t| format!("#{} {}", t["id"], t["title"].as_str().unwrap_or(""))).collect();
    let label = if list.is_empty() { format!("#{}", res["id"]) } else { list.join(", ") };
    let mut msg = format!("Saved {label} in Hive. Call end_tasks as soon as each deliverable is verified.");
    if let Some(aw) = res["auto_wired"].as_array().filter(|v| !v.is_empty()) {
        let notes: Vec<&str> = aw.iter().filter_map(Value::as_str).collect();
        if !notes.is_empty() { msg.push_str(&format!("\nAuto-wired dependencies: {}", notes.join("; "))); }
    }
    for rule in a["rules"].as_array().into_iter().flatten() {
        match ctx.save_rule(rule, &sess_id, &folder) {
            Ok((id, Some(note))) => msg.push_str(&format!(" Saved R{id} ({note}).")),
            Ok((id, None)) => msg.push_str(&format!(" Saved R{id}.")),
            Err(err) => msg.push_str(&format!(" Rule not saved ({err}). Retry only add_rule.")),
        }
    }
    if !folder.is_empty() {
        let rules = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None);
        if let Some(rows) = rules.as_ref().ok().and_then(Value::as_array) {
            let (qctx, seen_p, mut out_ids) = (format!("{title} {quote}"), if cfg!(test) { hook_state::default_path().with_extension("seen") } else { hive_protocol::conf_path("hook-seen") }, Vec::new());
            let mut seen = super::super::hook::SeenCache::load(Some(&seen_p));
            let mut push_r = |r: &Value| { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && !out_ids.contains(&id) && (sess_id.is_empty() || !seen.mark_once(&format!("toolrule:{sess_id}:{id}"))) { out_ids.push(id); msg.push_str(&format!("\n- R{id} {}", r["text"].as_str().unwrap_or(""))); } };
            for r in hive_rules::workspace_pins(rows, &folder, "task_start", &qctx) { push_r(r); }
            for id in hive_rules::select_context_rules(rows, "on_prompt", &folder, &qctx, false, 700).1 { if let Some(r) = rows.iter().find(|x| x["id"].as_i64() == Some(id)) { push_r(r); } }
            if !out_ids.is_empty() { super::super::hook::send_telemetry(hive, &out_ids, "task_start", &sess_id, &folder, true); }
        } else { msg.push_str(" Rules unavailable. Call get_rules before editing."); }
    }
    if let Some(hint) = res["marketplace_hint"].as_str().map(str::trim).filter(|h| !h.is_empty()) { msg.push('\n'); msg.push_str(hint); }
    if project.is_empty() && !folder.is_empty() && hive_protocol::is_ephemeral_workspace_dir(&folder) { msg.push_str("\n[Project note: this session is in a temporary scratch folder, so it stays in General (never a 'scratch' project). If you are building a standalone project, create a dedicated folder (e.g. ~/<project-slug>) and call set_project_workspace(path, title, slug) so it gets its own Project.]"); }
    ctx.ok(msg)
}

fn run_start_tasks(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    let top_est = a["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
    let mut targets: Vec<(i64, i64)> = Vec::new();
    if let Some(arr) = a["tasks"].as_array() {
        for item in arr {
            let (tid, est) = if let Some(n) = item.as_i64() { (n, top_est) } else { (item["task"].as_i64().or_else(|| item["id"].as_i64()).unwrap_or(0), item["estimated_mins"].as_i64().unwrap_or(top_est).clamp(0, 10_080)) };
            if tid > 0 { targets.push((tid, est)); }
        }
    } else if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) {
        targets.push((tid, top_est));
    }
    if targets.is_empty() { return Err("Give `task` id or non-empty `tasks` array for start_tasks.".into()); }
    let mut out = Vec::with_capacity(targets.len());
    for (tid, est) in targets {
        let body = if est > 0 { json!({"estimated_mins": est}) } else { json!({}) };
        let r = hive("POST", &format!("/api/tasks/{tid}/start"), Some(&body))?;
        let (sa, el, em) = (r["started_at"].as_i64().unwrap_or(0), r["elapsed_mins"].as_i64().unwrap_or(0), r["estimated_mins"].as_i64().unwrap_or(est));
        out.push(if em > 0 { format!("#{tid} (started_at={sa}, elapsed={el}m, est={em}m)") } else { format!("#{tid} (started_at={sa}, elapsed={el}m)") });
    }
    ctx.ok(format!("Started {}.", out.join(", ")))
}
