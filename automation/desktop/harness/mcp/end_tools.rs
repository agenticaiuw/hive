//! Task completion (`end_tasks`), owner clarification (`ask_owner`), rules, memory, and objects MCP tools.
use super::normalize::{is_mcp_live_working, normalize_mcp_end_item, normalize_mcp_fields};
use super::session_tools::{ToolCtx, ToolResult};
use super::super::{dirty_file_count, hook_state, outcome_media, preferences, task_diff, urlencode};
use super::{rules, MCP_END_TASKS_FIELDS, MCP_SCHEMA_VER, SCHEMA_LISTED};
use serde_json::{json, Value};

pub(super) fn run_end_tasks(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, me, hive) = (ctx.a, ctx.me, ctx.hive);
    let (folder, project, sess_id, _) = ctx.resolve_ctx();
    let batch = a["tasks"].as_array().filter(|v| !v.is_empty());
    let top_status = a["status"].as_str().unwrap_or("").trim();
    let norm_owned: Vec<Value> = match batch {
        Some(arr) => arr.iter().map(|it| normalize_mcp_end_item(it, top_status)).collect::<Result<Vec<_>, _>>()?,
        None => vec![normalize_mcp_end_item(a, "")?],
    };
    let items: Vec<&Value> = norm_owned.iter().collect();
    let any_done = items.iter().any(|t| t["done"] == true);
    let growth_warn = if any_done {
        preferences::check(&hook_state::default_path(), &sess_id)?;
        hook_state::check_growth(&folder, &sess_id).err()
    } else { None };
    let ledger_path = outcome_media::default_ledger_path();
    let prepared = outcome_media::prepare_and_check_batch_with(
        &items, &folder, &project, &sess_id, &outcome_media::default_brain_roots(), &ledger_path, hive,
    )?;
    let (mut closed, mut live_working_n) = (Vec::with_capacity(items.len()), 0usize);
    let mut end_warnings: Vec<String> = Vec::new();
    for (item, prep) in items.into_iter().zip(prepared.into_iter()) {
        let (tid, done) = (prep.tid, prep.done);
        let raw_outcome = item["outcome"].as_str().unwrap_or("");
        let outcome_html = item["outcome_html"].as_str().unwrap_or("");
        let raw_diff = item["outcome_diff"].as_str().unwrap_or("");
        if is_mcp_live_working(item) {
            let mut p_body = json!({"who": "agent", "outcome": prep.outcome});
            if !outcome_html.trim().is_empty() { p_body["outcome_html"] = json!(outcome_html); }
            if !raw_diff.trim().is_empty() { p_body["outcome_diff"] = json!(raw_diff); }
            hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&p_body))?;
            live_working_n += 1; closed.push(tid); continue;
        }
        let auto_diff;
        let outcome_diff = if done && raw_diff.trim().is_empty() && !folder.trim().is_empty() {
            let (touched, from_sub) = hook_state::touched_files_for_task(&hook_state::default_path(), &sess_id, tid);
            auto_diff = task_diff::capture_task_diff_scoped(&folder, tid, raw_outcome, &touched, from_sub);
            auto_diff.as_str()
        } else { raw_diff };
        let mut body = json!({"done":done,"outcome":prep.outcome,"outcome_html":outcome_html,"outcome_diff":outcome_diff,"why":item["why"].as_str().unwrap_or(""),"need":item["need"].as_str().unwrap_or("")});
        if let Some(st) = item["status"].as_str().filter(|x| !x.trim().is_empty()) { body["status"] = json!(st); }
        if !folder.trim().is_empty() { body["folder"] = json!(folder); }
        if !item["depends_on"].is_null() { body["depends_on"] = item["depends_on"].clone(); }
        if item["options"].is_array() { body["options"] = item["options"].clone(); }
        if item["fields"].is_array() {
            let flds = normalize_mcp_fields(&item["fields"])?;
            if !flds.is_empty() { body["fields"] = json!(flds); if body["options"].as_array().is_none_or(Vec::is_empty) { body["options"] = json!([{"label":"Approve & continue","detail":"","recommended":true}]); } }
        }
        if item["influences"].is_array() { body["influences"] = item["influences"].clone(); }
        else if a["influences"].is_array() { body["influences"] = a["influences"].clone(); }
        if item["bug_class"].is_object() { body["bug_class"] = item["bug_class"].clone(); }
        else if a["bug_class"].is_object() { body["bug_class"] = a["bug_class"].clone(); }
        if item["not_a_bug_class_reason"].as_str().is_some_and(|s| !s.trim().is_empty()) { body["not_a_bug_class_reason"] = item["not_a_bug_class_reason"].clone(); }
        else if a["not_a_bug_class_reason"].as_str().is_some_and(|s| !s.trim().is_empty()) { body["not_a_bug_class_reason"] = a["not_a_bug_class_reason"].clone(); }
        let has_v2 = item["bug_class"].is_object() || a["bug_class"].is_object() || [item, a].into_iter().any(|v| ["not_a_bug_class_reason", "status"].into_iter().any(|k| v[k].as_str().is_some_and(|x| !x.trim().is_empty())));
        if has_v2 || SCHEMA_LISTED.get_or_init(Default::default).lock().unwrap().contains(&me.name) {
            body["_mcp_schema_ver"] = json!(MCP_SCHEMA_VER);
            body["_mcp_end_fields"] = json!(MCP_END_TASKS_FIELDS);
        } else {
            body["_mcp_schema_stale"] = json!(true);
        }
        let end_res = hive("POST", &format!("/api/tasks/{tid}/end"), Some(&body))?;
        if let Some(w) = end_res["warning"].as_str().map(str::trim).filter(|s| !s.is_empty()) { end_warnings.push(w.to_string()); }
        if done { outcome_media::record_ledger_keys(&ledger_path, tid, &prep.record_keys); }
        closed.push(tid);
    }
    ctx.mark_recorded(&sess_id, false);
    let mut msg = if live_working_n == closed.len() { "Published live working outcome in Hive (task remains in progress).".into() }
        else if closed.len() > 1 { format!("Recorded {} tasks in Hive.", closed.len()) }
        else { "Recorded in Hive.".into() };
    for w in end_warnings { msg.push_str(&format!("\nWarning: {w}")); }
    if let Some(warn) = growth_warn { msg.push_str(&format!("\nCheckpoint commit needed: {warn} Stage and commit in logical slices.")); }
    if any_done && !folder.is_empty() {
        if let Some(rem) = hook_state::atomic_commit_reminder(&folder, dirty_file_count(&folder), false) { msg.push_str(&format!("\n{rem}")); }
    }
    ctx.ok(msg)
}

pub(super) fn run_ask_owner(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    let (q, grounded) = (ctx.text("question").trim().to_string(), ctx.text("grounded_in").trim().to_string());
    if q.is_empty() || grounded.is_empty() { return Err("Give non-empty `question` and `grounded_in`.".into()); }
    let fields = normalize_mcp_fields(&a["fields"])?;
    let opts = if !fields.is_empty() && a["options"].as_array().is_none_or(Vec::is_empty) {
        vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
    } else {
        let raw_opts = a["options"].as_array().filter(|v| !v.is_empty() && v.len() <= 4).ok_or("Give 1-4 concrete `options` with non-empty `label` (or structured `fields`).")?;
        let mut out = Vec::with_capacity(raw_opts.len());
        for o in raw_opts {
            let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if lbl.is_empty() { return Err("Each option needs a non-empty `label`.".into()); }
            let (det, tr) = (o["detail"].as_str().unwrap_or("").trim(), o["tradeoff"].as_str().unwrap_or("").trim());
            let detail = if det.is_empty() { tr.to_string() } else if tr.is_empty() { det.to_string() } else { format!("{det} — {tr}") };
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, &detail) { return Err(err); }
            out.push(json!({"label": hive_protocol::short(lbl, 180), "detail": hive_protocol::short(&detail, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true, "preference_key": o["preference_key"].as_str().unwrap_or("").trim(), "preference_value": o["preference_value"].as_str().unwrap_or("").trim()}));
        }
        out
    };
    let (folder, project, sess_id, agent_name) = ctx.resolve_ctx();
    let tid = if let Some(t) = a["task"].as_i64().filter(|&n| n > 0) { t }
        else if let Some(t) = ctx.load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"].as_array().and_then(|ts| ts.iter().find(|x| !matches!(x["status"].as_str(), Some("done" | "dropped"))).and_then(|x| x["id"].as_i64()))) { t }
        else {
            let req = hive("POST", "/api/requests", Some(&json!({"text":q,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the clarification request")?;
            hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":hive_protocol::short(&q, 72),"quote":q,"nodes":[crate::os::KIND]})))?["id"].as_i64().ok_or("Hive didn't save the clarification task")?
        };
    let mut end_body = json!({"done":false,"status":"waiting_for_owner","why":grounded,"need":q,"options":opts});
    if !fields.is_empty() { end_body["fields"] = json!(fields); }
    hive("POST", &format!("/api/tasks/{tid}/end"), Some(&end_body))?;
    ctx.mark_recorded(&sess_id, false);
    hook_state::set_flag(&hook_state::default_path(), &sess_id, "paused_needs");
    ctx.ok("Paused and presented options to the owner. Stop now and wait for their choice.".into())
}

pub(super) fn run_add_rule(ctx: &ToolCtx<'_>) -> ToolResult {
    let (folder, _, session, _) = ctx.resolve_ctx();
    let is_prop = ctx.a["status"].as_str().is_some_and(|st| st.trim().eq_ignore_ascii_case("proposed"));
    let (rid, note) = ctx.save_rule(ctx.a, &session, &folder)?;
    ctx.ok(if is_prop {
        note.unwrap_or_else(|| format!("Staged non-blocking rule proposal #{rid} in Settings -> Rules & Vault."))
    } else {
        match note { Some(n) => format!("Saved R{rid}. {n}"), None => format!("Saved R{rid}.") }
    })
}

pub(super) fn run_get_rules(ctx: &ToolCtx<'_>) -> ToolResult {
    let (folder, project, session, _) = ctx.resolve_ctx();
    let rows = (ctx.hive)("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None)?;
    preferences::review(&hook_state::default_path(), &session, &ctx.text("memory_review"), &rows)?;
    let r = rules(&rows);
    ctx.ok(if r.is_empty() { "The owner has no rules for here.".into() } else { format!("The owner's rules here (follow every one):\n{r}") })
}

pub(super) fn run_memory(ctx: &ToolCtx<'_>) -> ToolResult {
    let mut body = ctx.a.clone();
    if body.is_object() { body["_origin_session"] = json!(ctx.resolve_ctx().3); }
    ctx.ok(serde_json::to_string(&(ctx.hive)("POST", "/api/memory", Some(&body))?).unwrap_or_default())
}

pub(super) fn run_objects(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, hive) = (ctx.a, ctx.hive);
    match ctx.text("action").trim() {
        "" | "list" | "search" => ctx.ok(serde_json::to_string(&hive("GET", &format!("/api/objects?kind={}&scope={}&status={}&q={}", urlencode(&ctx.text("kind")), urlencode(&ctx.text("scope")), urlencode(&ctx.text("status")), urlencode(&ctx.text("query"))), None)?).unwrap_or_default()),
        "put" => {
            let mut body = a.clone();
            if body.is_object() { body["_origin_session"] = json!(ctx.resolve_ctx().3); }
            ctx.ok(serde_json::to_string(&hive("POST", "/api/objects", Some(&body))?).unwrap_or_default())
        }
        "update" => {
            let mut body = a.clone();
            if body.is_object() { body["_origin_session"] = json!(ctx.resolve_ctx().3); }
            ctx.ok(serde_json::to_string(&hive("PATCH", &format!("/api/objects/{}", ctx.id("id")?), Some(&body))?).unwrap_or_default())
        }
        "delete" => { hive("DELETE", &format!("/api/objects/{}", ctx.id("id")?), None)?; ctx.ok("Deleted object.".into()) }
        "feedback" => ctx.ok(format!("Logged feedback #{}.", hive("POST", "/api/feedback", Some(&json!({"category":ctx.text("category"),"summary":ctx.text("title"),"detail":ctx.text("detail"),"component":ctx.text("component")})))?["id"])),
        other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
    }
}
