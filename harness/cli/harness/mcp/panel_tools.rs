//! Task status, MCP Apps side-panel actions, standalone UI/Marketplace apps, workspace attachment, vitals, and reinstall tools.
use super::session_tools::{ToolCtx, ToolResult};
use super::super::{hook_state, preferences, urlencode};
use super::{mcp_tasks_html, ui_rev};
use serde_json::{json, Value};

pub(super) fn run_task_status(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, me, hive) = (ctx.a, ctx.me, ctx.hive);
    let (folder, project, sess_id, _) = ctx.resolve_ctx();
    let line = |t: &Value| format!("#{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
    let Some(task) = a["task"].as_i64() else {
        let panel = ctx.load_panel(&folder, &project, &sess_id)?;
        if let Some(req) = a["request"].as_i64() { return ctx.ok_panel(hive("GET", &format!("/api/requests/{req}"), None)?.to_string(), panel); }
        let rows = panel["tasks"].as_array().unwrap();
        let done = rows.iter().filter(|t| t["status"] == "done").count();
        let mut summary = format!("{} total · {} open · {done} completed", rows.len(), rows.len() - done);
        for row in rows { summary.push('\n'); summary.push_str(&line(row)); }
        return ctx.ok_panel(summary, panel);
    };
    let r = hive("GET", &format!("/api/tasks/{task}"), None)?;
    let t = &r["task"];
    if t.is_null() { return Err(format!("There's no task #{task}.")); }
    let task_bare = t["agent_name"].as_str().filter(|s| !s.is_empty()).map(|an| an.split_once(':').map(|(_, b)| b).unwrap_or(an)).unwrap_or("");
    let known_sess = !ctx.text("session").trim().is_empty() || me.pinned;
    let eff_sess = if known_sess { sess_id.clone() } else if !task_bare.is_empty() { task_bare.to_string() } else { sess_id.clone() };
    let eff_proj = if !ctx.text("project").trim().is_empty() { project.clone() } else {
        t["project"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| project.clone())
    };
    let is_worker = !t["agent_role"].is_null() && t["agent_role"] != "" && t["agent_role"] != "external";
    let same_sess = !is_worker && (!known_sess || task_bare.is_empty() || task_bare == sess_id);
    if same_sess { ctx.mark_recorded(&eff_sess, false); }
    let mut out = line(t);
    for (k, lbl) in [("outcome", "Outcome"), ("why", "Why it stopped"), ("need", "Needs from the owner")] {
        if let Some(v) = t[k].as_str().filter(|v| !v.is_empty()) { out += &format!("\n{lbl}: {v}"); }
    }
    let log = r["log"].as_array().cloned().unwrap_or_default();
    for l in &log[log.len().saturating_sub(10)..] { out += &format!("\n{}: {}", l["who"].as_str().unwrap_or(""), l["text"].as_str().unwrap_or("").chars().take(500).collect::<String>()); }
    if same_sess { ctx.ok_panel(out, ctx.panel_state(&folder, &eff_proj, &eff_sess)) } else { ctx.ok(out) }
}

pub(super) fn run_tasks_panel_action(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    let (folder, project, sess_id, agent_name) = ctx.resolve_ctx();
    match ctx.text("action").trim() {
        "list" | "" => ctx.ok_panel("Refreshed session tasks.".into(), ctx.load_panel(&folder, &project, &sess_id)?),
        "done" => {
            preferences::check(&hook_state::default_path(), &sess_id)?;
            let growth_warn = hook_state::check_growth(&folder, &sess_id).err();
            hive("POST", &format!("/api/tasks/{}/end", ctx.id("task")?), Some(&json!({"done":true,"outcome":"Completed from side panel"})))?;
            ctx.mark_recorded(&sess_id, false);
            let mut msg = "Marked done.".to_string();
            if let Some(warn) = growth_warn {
                msg.push_str(&format!("\nCheckpoint commit needed: {warn} Stage and commit in logical slices."));
            }
            ctx.ok_panel(msg, ctx.panel_state(&folder, &project, &sess_id))
        }
        "add" => {
            let title = ctx.text("title");
            if title.trim().is_empty() { return Err("Give a task title.".into()); }
            let req = hive("POST", "/api/requests", Some(&json!({"text":title,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
            let _ = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":title,"quote":title,"nodes":[crate::os::KIND]})))?;
            ctx.mark_recorded(&sess_id, true);
            ctx.ok_panel("Added task.".into(), ctx.panel_state(&folder, &project, &sess_id))
        }
        "view" => {
            let tid = ctx.id("task")?;
            let mut p = ctx.panel_state(&folder, &project, &sess_id);
            p["view"] = hive("GET", &format!("/api/tasks/{tid}/view?raw=1"), None)?;
            ctx.ok_panel("Loaded workspace view.".into(), p)
        }
        "view_action" | "view_state" => {
            let (tid, ep) = (ctx.id("task")?, if ctx.text("action").trim() == "view_action" { "action" } else { "state" });
            let payload = if a["payload"].is_object() { a["payload"].clone() } else { json!({}) };
            let r = hive("POST", &format!("/api/tasks/{tid}/{ep}"), Some(&payload))?;
            let mut p = ctx.panel_state(&folder, &project, &sess_id);
            p[if ep == "action" { "action_result" } else { "state_result" }] = r;
            ctx.ok_panel(format!("Saved workspace {ep}."), p)
        }
        "resume" => {
            let tid = ctx.id("task")?;
            let msg = a["payload"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty())
                .unwrap_or("Owner wants to clarify and continue this blocked task.");
            hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text": msg})))?;
            ctx.ok_panel("Unblocked task.".into(), ctx.panel_state(&folder, &project, &sess_id))
        }
        "clarify" => {
            let tid = ctx.id("task")?;
            let payload = if a["payload"].is_object() { a["payload"].clone() } else { json!({}) };
            hive("POST", &format!("/api/tasks/{tid}/clarify"), Some(&payload))?;
            ctx.ok_panel("Clarification recorded and task resumed.".into(), ctx.panel_state(&folder, &project, &sess_id))
        }
        "open_app" => {
            let tid = a["task"].as_i64().unwrap_or(0);
            let target = if tid > 0 { format!("hive://task/{tid}") } else { "hive://tasks".into() };
            #[cfg(not(test))]
            crate::open(&target);
            ctx.ok_panel(format!("Opened {target} in Hive."), ctx.panel_state(&folder, &project, &sess_id))
        }
        "ui_html" => ctx.ok_panel("Loaded latest Hive Tasks UI.".into(), json!({"ui_rev": ui_rev(), "html": mcp_tasks_html()})),
        other => Err(format!("Unknown panel action '{other}' (use list|done|add|resume|clarify|view|view_action|view_state|open_app|ui_html).")),
    }
}

pub(super) fn run_ui(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    let (_, _, _, agent_name) = ctx.resolve_ctx();
    match ctx.text("action").trim() {
        "list_apps" => ctx.ok(serde_json::to_string(&hive("GET", "/api/apps", None)?).unwrap_or_default()),
        "export_addon" => ctx.ok(serde_json::to_string(&hive("GET", &format!("/api/apps/{}/export", urlencode(ctx.text("slug").trim())), None)?).unwrap_or_default()),
        "search_addons" => ctx.ok(serde_json::to_string(&hive("GET", &format!("/api/addons/marketplace?q={}", urlencode(&ctx.text("query"))), None)?).unwrap_or_default()),
        "install_addon" => ctx.ok(serde_json::to_string(&hive("POST", "/api/addons/install", Some(&json!({"slug": ctx.text("slug")})))?).unwrap_or_default()),
        "publish_app" => ctx.ok(serde_json::to_string(&hive("POST", "/api/apps", Some(a))?).unwrap_or_default()),
        "update_app_meta" => {
            let sl = ctx.text("slug").trim().to_string();
            if sl.is_empty() { return Err("Give an app `slug` to update metadata.".into()); }
            ctx.ok(serde_json::to_string(&hive("PATCH", &format!("/api/apps/{}", urlencode(&sl)), Some(a))?).unwrap_or_default())
        }
        "publish_addon" => {
            let sl = ctx.text("slug").trim().to_string();
            if sl.is_empty() { return Err("Give an app `slug` to publish to Marketplace.".into()); }
            let mut body = json!({"slug": sl, "gated": true, "session": agent_name});
            if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) { body["task"] = json!(tid); }
            let apr = ctx.text("approval_id");
            if !apr.trim().is_empty() { body["approval_id"] = json!(apr.trim()); }
            ctx.ok(serde_json::to_string(&hive("POST", "/api/addons/publish", Some(&body))?).unwrap_or_default())
        }
        other => Err(format!("Unknown ui action '{other}' (use list_apps|export_addon|search_addons|install_addon|publish_app|update_app_meta|publish_addon).")),
    }
}

pub(super) fn run_set_project_workspace(ctx: &ToolCtx<'_>) -> ToolResult {
    let ((folder, project, sess_id, _), path) = (ctx.resolve_ctx(), ctx.text("path"));
    if path.trim().is_empty() { return Err("Give a non-empty workspace folder `path`.".into()); }
    let tid = ctx.a["task"].as_i64().filter(|&n| n > 0)
        .or_else(|| ctx.load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"][0]["id"].as_i64()))
        .ok_or("No active Hive task found for this session; call add_tasks first or pass `task`.")?;
    let node = { let n = ctx.text("node"); if n.trim().is_empty() { crate::os::KIND.to_string() } else { n } };
    let r = (ctx.hive)("POST", &format!("/api/tasks/{tid}/workspace"), Some(&json!({"path": path, "title": ctx.text("title"), "slug": ctx.text("slug"), "node": node, "summary": ctx.text("summary")})))?;
    ctx.ok(serde_json::to_string(&r).unwrap_or_else(|_| "Attached project workspace.".into()))
}

pub(super) fn run_vitals(ctx: &ToolCtx<'_>) -> ToolResult {
    let path = if ctx.a["refresh"] == true { "/api/vitals?refresh=1" } else { "/api/vitals" };
    ctx.ok(serde_json::to_string(&(ctx.hive)("GET", path, None)?).unwrap_or_default())
}

pub(super) fn run_reinstall(ctx: &ToolCtx<'_>) -> ToolResult {
    let r = (ctx.hive)("POST", "/api/reinstall", Some(&json!({"pull": ctx.a["pull"].as_bool().unwrap_or(true)})))?;
    ctx.ok(r["text"].as_str().or(r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
}
