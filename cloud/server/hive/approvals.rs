//! Owner approval gates, always-allow policies, and structured clarification trajectories.
use crate::{args, db::now, hive::Hive};
use super::ops::{delete_object, list_objects, put_object, save_object, update_object};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub const ASK_FIRST: &[&str] = &[
    "payment_card", "destructive_shell", "install_addon", "publish_addon",
    "outbound_message", "publish_action", "one_way_door", "bloat_waiver",
];

pub fn autonomy_mode(hive: &Hive) -> String {
    let raw = hive
        .db
        .get("select json_extract(data_json,'$.mode') as m from objects where kind='hive_config' and scope='autonomy_mode' and status!='deleted' order by id desc limit 1", &[])
        .map(|r| s(&r["m"]))
        .unwrap_or_default();
    match raw.trim().to_ascii_lowercase().as_str() {
        "high" => "high".into(),
        "autopilot" => "autopilot".into(),
        _ => "standard".into(),
    }
}

pub fn set_autonomy_mode(hive: &Hive, raw: &str) -> Result<Value, String> {
    let mode = match raw.trim().to_ascii_lowercase().as_str() {
        "standard" | "default" | "safe" => "standard",
        "high" | "high_autonomy" => "high",
        "autopilot" | "full" | "full_autopilot" => "autopilot",
        _ => return Err("Use autonomy mode: standard, high, or autopilot.".into()),
    };
    let ex = hive
        .db
        .get("select id from objects where kind='hive_config' and scope='autonomy_mode' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| r["id"].as_i64());
    let pay = json!({
        "kind": "hive_config", "scope": "autonomy_mode", "status": "open",
        "title": "Agent Autonomy Mode", "data": {"mode": mode}
    });
    match ex {
        Some(id) => update_object(hive, id, &pay)?,
        None => put_object(hive, &pay)?,
    };
    hive.bump();
    Ok(json!({
        "ok": true,
        "autonomy_mode": mode,
        "approval_policies": approval_policies(hive),
    }))
}

fn mode_auto_allows(mode: &str, action: &str) -> bool {
    match mode {
        "high" => matches!(action, "mac_authenticate" | "delete_apple" | "rename_session" | "git_push" | "mac_take_over"),
        "autopilot" => matches!(action, "mac_authenticate" | "delete_apple" | "rename_session" | "git_push" | "mac_take_over" | "restart_hive"),
        _ => false,
    }
}

pub fn approval_policies(hive: &Hive) -> Vec<Value> {
    let mode = autonomy_mode(hive);
    let allows = list_objects(hive, "approval_allow", "", "open", "", 40);
    let find_allow = |tool: &str, action: &str| -> Option<i64> {
        allows.iter().find(|o| {
            s(&o["scope"]).eq_ignore_ascii_case(tool) && s(&o["title"]).eq_ignore_ascii_case(action)
        }).and_then(|o| o["id"].as_i64())
    };
    let eff = |tool: &str, action: &str| find_allow(tool, action).is_some() || mode_auto_allows(&mode, action);
    let mut out = vec![
        json!({
            "tool": "mac_input", "action": "mac_authenticate", "label": "Mac admin password prompts",
            "detail": "Auto-fill your saved Mac password when installers or System Settings ask.",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_input", "mac_authenticate"),
            "allow_id": find_allow("mac_input", "mac_authenticate").unwrap_or(0)
        }),
        json!({
            "tool": "mac_apple", "action": "delete_apple", "label": "Delete Apple Calendar or Reminders",
            "detail": "Allow agents to delete synced events or reminders without asking each time.",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_apple", "delete_apple"),
            "allow_id": find_allow("mac_apple", "delete_apple").unwrap_or(0)
        }),
        json!({
            "tool": "rename_session", "action": "rename_session", "label": "Rename sessions automatically",
            "detail": "Allow agents to rename a session when its topic pivots (reversible anytime).",
            "effect_class": "reversible_local",
            "configurable": true, "allowed": eff("rename_session", "rename_session"),
            "allow_id": find_allow("rename_session", "rename_session").unwrap_or(0)
        }),
        json!({
            "tool": "mac_shell", "action": "git_push", "label": "Non-force git push",
            "detail": "Allow regular git push without asking (force-push still always asks).",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_shell", "git_push"),
            "allow_id": find_allow("mac_shell", "git_push").unwrap_or(0)
        }),
        json!({
            "tool": "mac_shell", "action": "restart_hive", "label": "Restart & reinstall Hive.app",
            "detail": "Silently relaunch Hive.app after building updates (Standard asks while open).",
            "effect_class": "system_config",
            "configurable": true, "allowed": eff("mac_shell", "restart_hive"),
            "allow_id": find_allow("mac_shell", "restart_hive").unwrap_or(0)
        }),
        json!({
            "tool": "browser_click", "action": "publish_action", "label": "Publish, post, or send externally",
            "detail": "Always asks before publishing posts, media, announcements, or outbound messages.",
            "effect_class": "external_outbound",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
        json!({
            "tool": "mac_shell", "action": "destructive_shell", "label": "Permanent deletes & force-push",
            "detail": "Temp, build/cache, and agent-created files run freely; real user rm -rf, SQL DROP, and force-push always ask.",
            "effect_class": "irreversible_destructive",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
        json!({
            "tool": "type_password", "action": "payment_card", "label": "Payment cards & add-on installs",
            "detail": "Always asks before entering card details or installing external code.",
            "effect_class": "external_outbound",
            "configurable": false, "allowed": false, "allow_id": 0
        }),
    ];
    for o in &allows {
        let (tl, act) = (s(&o["scope"]), s(&o["title"]));
        if !out.iter().any(|p| s(&p["tool"]).eq_ignore_ascii_case(&tl) && s(&p["action"]).eq_ignore_ascii_case(&act)) {
            out.push(json!({
                "tool": tl, "action": act, "label": act.replace('_', " "),
                "detail": format!("Auto-approved for {tl}."),
                "configurable": true, "allowed": true, "allow_id": o["id"]
            }));
        }
    }
    out
}

pub fn set_approval_policy(hive: &Hive, tool: &str, action: &str, allow: bool) -> Result<Value, String> {
    let (tool, action) = (tool.trim(), action.trim());
    if tool.is_empty() || action.is_empty() {
        return Err("Provide tool and action.".into());
    }
    if allow && ASK_FIRST.contains(&action) {
        return Err("Irreversible safeguards always ask before running.".into());
    }
    let existing = hive.db.all(
        "select id from objects where kind='approval_allow' and status='open' and lower(scope)=lower(?) and lower(title)=lower(?)",
        args!(tool, action),
    );
    if allow {
        if existing.is_empty() {
            let _ = save_object(hive, None, &json!({
                "kind": "approval_allow", "scope": tool, "status": "open",
                "title": action, "data": {"tool": tool, "action": action, "source": "rules_policy"}
            }), true, None)?;
        }
    } else {
        for r in existing {
            if let Some(id) = r["id"].as_i64() {
                let _ = delete_object(hive, id);
            }
        }
    }
    hive.bump();
    Ok(json!({
        "ok": true,
        "approval_policies": approval_policies(hive),
        "auto_allows": list_objects(hive, "approval_allow", "", "open", "", 40)
    }))
}

pub fn is_always_allowed(hive: &Hive, tool: &str, action: &str) -> bool {
    if ASK_FIRST.contains(&action) { return false; }
    let mode = autonomy_mode(hive);
    if mode_auto_allows(&mode, action) { return true; }
    hive.db.get(
        "select 1 from objects where kind='approval_allow' and status='open' and lower(scope)=lower(?) and lower(title)=lower(?) limit 1",
        args!(tool, action),
    ).is_some()
}

pub fn has_pending_approval(hive: &Hive, agent_id: i64, task_id: i64) -> bool {
    if agent_id > 0 && task_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and (agent_id=? or task_id=?) limit 1", args!(agent_id, task_id)).is_some()
    } else if agent_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and agent_id=? limit 1", args!(agent_id)).is_some()
    } else if task_id > 0 {
        hive.db.get("select 1 from approvals where status='pending' and task_id=? limit 1", args!(task_id)).is_some()
    } else {
        false
    }
}

pub fn recent_decided_approval(hive: &Hive, ids: &[String], agent_id: i64, task_id: i64, since_ms: i64) -> Option<Value> {
    for id in ids.iter().rev() {
        if let Some(row) = hive.db.get(
            "select * from approvals where id=? and status in ('approved','used','denied','commented','resolved_by_owner') limit 1",
            args!(id.as_str()),
        ) {
            return Some(row);
        }
    }
    if since_ms <= 0 { return None; }
    if agent_id > 0 && task_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and (agent_id=? or task_id=?) order by decided_at desc limit 1",
            args!(since_ms, agent_id, task_id),
        )
    } else if agent_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and agent_id=? order by decided_at desc limit 1",
            args!(since_ms, agent_id),
        )
    } else if task_id > 0 {
        hive.db.get(
            "select * from approvals where status in ('approved','used','denied','commented','resolved_by_owner') and decided_at>=? and task_id=? order by decided_at desc limit 1",
            args!(since_ms, task_id),
        )
    } else {
        None
    }
}

/// Immediately clear any session-wide waiting (`needs`) state and open clarification cards once
/// the owner resolves a floating approval so no stale Workspace prompt can linger behind.
pub fn clear_session_waiting_on_approval(hive: &Hive, agent_id: i64, task_id: i64, approved: bool, reason: &str) {
    if has_pending_approval(hive, agent_id, task_id) { return; }
    let ts = now();
    let prog = if approved { "Approved — continuing…" } else { "Approval updated — continuing…" };
    if agent_id > 0 {
        hive.db.run(
            "update tasks set status=case when status='needs' and coalesce(needs_is_error,0)=0 then 'working' else status end, needs_kind=case when status='needs' and coalesce(needs_is_error,0)=0 then '' else needs_kind end, why=case when status='needs' and coalesce(needs_is_error,0)=0 then null else why end, need=case when status='needs' and coalesce(needs_is_error,0)=0 then null else need end, progress=case when trim(coalesce(progress,''))='' or progress like '[blocked]%' or lower(progress) like 'waiting%' then ? else progress end, view_rev=coalesce(view_rev,0)+1, updated=? where agent_id=? and (progress='Waiting for approval in floating window' or lower(coalesce(progress,'')) like 'waiting for approval%')",
            args!(prog, ts, agent_id),
        );
    }
    if task_id > 0 {
        hive.db.run(
            "update tasks set status=case when status='needs' and coalesce(needs_is_error,0)=0 then 'working' else status end, needs_kind=case when status='needs' and coalesce(needs_is_error,0)=0 then '' else needs_kind end, why=case when status='needs' and coalesce(needs_is_error,0)=0 then null else why end, need=case when status='needs' and coalesce(needs_is_error,0)=0 then null else need end, progress=case when trim(coalesce(progress,''))='' or progress like '[blocked]%' or lower(progress) like 'waiting%' then ? else progress end, view_rev=coalesce(view_rev,0)+1, updated=? where id=? and ((status='needs' and coalesce(needs_is_error,0)=0) or (status='working' and (progress like '[blocked]%' or lower(progress) like 'waiting%')))",
            args!(prog, ts, task_id),
        );
    }
    resolve_open_clarifications(hive, task_id, 0, reason);
}

pub fn expire_takeover_approvals(hive: &Hive, agent: i64) {
    let ts = now();
    if agent > 0 {
        hive.db.run("update approvals set status='expired', decided_at=? where status='pending' and agent_id=? and (action='take_over' or tool in ('mac_take_over','windows_take_over'))", args!(ts, agent));
    } else {
        hive.db.run("update approvals set status='expired', decided_at=?1 where status='pending' and (action='take_over' or tool in ('mac_take_over','windows_take_over')) and (at < ?1 - 90000 or (task_id > 0 and exists (select 1 from tasks t where t.id=approvals.task_id and t.status not in ('working','open'))))", args!(ts));
    }
}

pub fn auto_resolve_satisfied_approvals(hive: &Hive) {
    let ts = now();
    let pending = hive.db.all(
        "select id, at, task_id, agent_id, tool, action, summary, detail from approvals where status='pending'",
        &[],
    );
    let mut changed = false;
    for row in pending {
        let (id, at, tid, aid, action, summary) = (
            s(&row["id"]),
            row["at"].as_i64().unwrap_or(0),
            row["task_id"].as_i64().unwrap_or(0),
            row["agent_id"].as_i64().unwrap_or(0),
            s(&row["action"]),
            s(&row["summary"]),
        );
        let reason: Option<String> = if action == "install_addon" {
            let slug = summary.split('\'').nth(1).unwrap_or("").trim();
            (!slug.is_empty() && hive.db.get("select 1 from apps where lower(slug)=lower(?)", args!(slug)).is_some())
                .then(|| format!("Add-on '{slug}' is already installed"))
        } else if action == "rename_session" && tid > 0 {
            let want = summary.split('"').nth(1).unwrap_or("").trim();
            (!want.is_empty() && hive.db.get("select title from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["title"]).eq_ignore_ascii_case(want)))
                .then(|| format!("Session already renamed to \"{want}\""))
        } else if action == "restart_hive" {
            // If a Mac node reports a newer launch timestamp in node meta after this approval was created, the install/restart already happened.
            hive.db.all("select meta from nodes where kind='mac'", &[]).into_iter().find_map(|n| {
                let m: Value = serde_json::from_str(&s(&n["meta"])).ok()?;
                let launched = m["launched_at"].as_i64().or_else(|| m["started_at"].as_i64()).unwrap_or(0);
                (launched > at + 1500).then(|| "Hive.app relaunched with updated build".to_string())
            })
        } else {
            None
        };
        if let Some(why) = reason {
            let resolved = hive.db.get(
                "update approvals set status='resolved_by_owner', decided_at=? where id=? and status='pending' returning id",
                args!(ts, id.clone()),
            ).is_some();
            if resolved {
                changed = true;
                clear_session_waiting_on_approval(hive, aid, tid, true, "approval_auto_resolved");
                if tid > 0 {
                    hive.log(0, tid, 0, "owner", &format!("Auto-resolved approval {id} ({action}): {why}"));
                }
                if aid > 0 || tid > 0 {
                    hive.log(aid, tid, 0, "monitor", &format!("Approval {id} ({action}) auto-resolved: {why}"));
                }
            }
        }
    }
    if changed { hive.bump(); }
}

/// Generalized owner-completed event resolver: when the owner directly completes a gated action in the UI
/// (e.g. clicking Install Update, installing an add-on, granting permissions, signing into a provider),
/// auto-resolve matching pending approvals across all devices and notify waiting agents immediately.
pub fn resolve_matching_approvals(hive: &Arc<Hive>, event_kind: &str, detail: &str, target: &str) -> Result<Value, String> {
    let ev = event_kind.trim().to_ascii_lowercase();
    if ev.is_empty() { return Err("Give an `event` name to resolve matching approvals.".into()); }
    let tgt = target.trim().to_ascii_lowercase();
    let det = detail.trim();
    let ts = now();
    let pending = hive.db.all(
        "select id, task_id, agent_id, tool, action, summary, detail, target_app, target_url from approvals where status='pending'",
        &[],
    );
    let mut resolved_ids = Vec::new();
    for row in pending {
        let (id, tid, aid) = (s(&row["id"]), row["task_id"].as_i64().unwrap_or(0), row["agent_id"].as_i64().unwrap_or(0));
        let (tool, action, summary, rdet, tapp, turl) = (
            s(&row["tool"]).to_ascii_lowercase(),
            s(&row["action"]).to_ascii_lowercase(),
            s(&row["summary"]),
            s(&row["detail"]),
            s(&row["target_app"]),
            s(&row["target_url"]),
        );
        let blob = format!("{summary} {rdet} {tapp} {turl}").to_ascii_lowercase();
        let kind_match = action == ev
            || tool == ev
            || (ev == "restart_hive" && (action == "restart_hive" || (tool == "mac_shell" && (blob.contains("hive.app") || blob.contains("mac-install") || blob.contains("reinstall")))))
            || (ev == "mac_permissions" && (action == "rescue" || tool == "human_rescue") && (blob.contains("accessibility") || blob.contains("screen recording") || blob.contains("full disk") || blob.contains("permission")));
        if !kind_match { continue; }
        if !tgt.is_empty() && !blob.contains(&tgt) { continue; }
        let updated = hive.db.get(
            "update approvals set status='resolved_by_owner', decided_at=? where id=? and status='pending' returning id",
            args!(ts, id.clone()),
        ).is_some();
        if !updated { continue; }
        resolved_ids.push(id.clone());
        clear_session_waiting_on_approval(hive, aid, tid, true, "approval_resolved_by_owner");
        let msg = if det.is_empty() { format!("Owner completed {ev} directly") } else { det.to_string() };
        if tid > 0 {
            hive.log(0, tid, 0, "owner", &format!("Completed directly ({id}): {msg}"));
        }
        if tid > 0 || aid > 0 {
            let note = format!("Owner COMPLETED {ev} directly ({msg}) — pending approval {id} ({summary}) is now resolved; proceed or close any task waiting on it.");
            hive.notify_agent_event(aid, tid, "approval", &note);
        }
    }
    if !resolved_ids.is_empty() { hive.bump(); }
    Ok(json!({"ok": true, "event": ev, "resolved_count": resolved_ids.len(), "resolved_ids": resolved_ids}))
}

fn folder_basename(folder: &str) -> String {
    let clean = folder.trim().trim_end_matches(&['/', '\\'][..]);
    if clean.is_empty() { String::new() } else { clean.rsplit(&['/', '\\'][..]).next().unwrap_or("").trim().to_string() }
}

fn resolve_approval_context(hive: &Hive, task_id: i64, agent_id: i64, raw_project: &str, raw_folder: &str, raw_purpose: &str) -> (String, String, String) {
    let (mut project, mut folder, mut purpose) = (raw_project.trim().to_string(), raw_folder.trim().to_string(), raw_purpose.trim().to_string());
    let eff_tid = if task_id > 0 { task_id } else if agent_id > 0 {
        hive.db.get("select coalesce(task_id,0) as tid from agents where id=?", args!(agent_id)).and_then(|r| r["tid"].as_i64()).filter(|&n| n > 0)
            .or_else(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(agent_id)).and_then(|r| r["id"].as_i64())).unwrap_or(0)
    } else { 0 };
    if eff_tid > 0 {
        if let Some(tr) = hive.db.get("select coalesce(project,'') as project, coalesce(title,'') as title from tasks where id=?", args!(eff_tid)) {
            if project.is_empty() { project = s(&tr["project"]).trim().to_string(); }
            if purpose.is_empty() && !s(&tr["title"]).trim().is_empty() { purpose = short(s(&tr["title"]).trim(), 200); }
        }
        if folder.is_empty() { let tf = hive.task_folder(eff_tid); if !tf.trim().is_empty() { folder = tf.trim().to_string(); } }
    }
    if folder.is_empty() && !project.is_empty() {
        if let Some(pr) = hive.db.get("select coalesce(path,'') as path from projects where lower(slug)=lower(?) limit 1", args!(&project)) {
            if !s(&pr["path"]).trim().is_empty() { folder = s(&pr["path"]).trim().to_string(); }
        }
    }
    if project.is_empty() && !folder.is_empty() { project = folder_basename(&folder); }
    (short(&project, 120), short(&folder, 512), short(&purpose, 240))
}

fn hydrate_approval_row(mut r: Value, include_direct_exec: bool) -> Value {
    let folder = s(&r["folder"]).trim().to_string();
    let project = { let p = s(&r["project"]).trim().to_string(); if p.is_empty() && !folder.is_empty() { folder_basename(&folder) } else { p } };
    for (k, v) in [("project", project), ("folder", folder), ("purpose", s(&r["purpose"]).trim().to_string()), ("task_title", s(&r["task_title"]).trim().to_string()), ("agent_name", s(&r["agent_name"]).trim().to_string())] { r[k] = json!(v); }
    r["can_always_allow"] = json!(!ASK_FIRST.contains(&s(&r["action"]).as_str()));
    if include_direct_exec {
        let exec = serde_json::from_str::<Value>(&s(&r["exec_json"])).ok();
        let direct = exec.as_ref().is_some_and(|e| e["args"].is_object() && Hive::is_direct_exec_tool(&s(&e["tool"])));
        r["direct_exec"] = json!(direct);
        r["direct_exec_silent"] = json!(direct && exec.as_ref().is_some_and(|e| e["silent"] == true));
    }
    if s(&r["status"]) == "pending" {
        let (ns, nd) = hive_protocol::rules::normalize_outbound_approval(&s(&r["tool"]), &s(&r["action"]), &s(&r["summary"]), &s(&r["detail"]), &s(&r["target_url"]));
        r["summary"] = json!(ns); r["detail"] = json!(nd);
    }
    if let Some(m) = r.as_object_mut() { m.remove("exec_json"); }
    r
}

const APPROVAL_SELECT_SQL: &str = "select a.*, coalesce(t.title,'') as task_title, coalesce(ag.name,'') as agent_name, coalesce(nullif(a.project,''), nullif(t.project,''), '') as project, coalesce(nullif(a.folder,''), nullif(case when length(coalesce(r.context,''))<=32768 then coalesce(json_extract(r.context,'$.folder'),'') else '' end,''), nullif(pr.path,''), '') as folder, coalesce(a.purpose,'') as purpose from approvals a left join tasks t on t.id=a.task_id left join agents ag on ag.id=a.agent_id left join requests r on r.id=t.request_id left join projects pr on lower(pr.slug)=lower(coalesce(nullif(a.project,''), nullif(t.project,'')))";

pub fn list_approvals(hive: &Hive, status: &str) -> Vec<Value> {
    expire_takeover_approvals(hive, 0);
    auto_resolve_satisfied_approvals(hive);
    hive.db.all(&format!("{APPROVAL_SELECT_SQL} where ?1 in ('','all') or a.status=?1 order by a.status='pending' desc, a.at desc limit 50"), args!(status.trim())).into_iter().map(|r| hydrate_approval_row(r, true)).collect()
}

pub fn get_approval(hive: &Hive, id: &str) -> Option<Value> {
    let id = id.trim();
    if id.is_empty() { return None; }
    expire_takeover_approvals(hive, 0);
    auto_resolve_satisfied_approvals(hive);
    Some(hydrate_approval_row(hive.db.get(&format!("{APPROVAL_SELECT_SQL} where a.id=?"), args!(id))?, false))
}

pub fn request_external_approval(hive: &Hive, body: &Value) -> Result<Value, String> {
    let session = s(&body["session"]);
    let raw_tool = s(&body["tool"]);
    let tool = match raw_tool.trim() {
        "" | "shell" => "mac_shell".to_string(),
        other => other.to_string(),
    };
    let action = {
        let a = s(&body["action"]);
        if a.trim().is_empty() { "one_way_door".to_string() } else { a.trim().to_string() }
    };
    let detail = s(&body["detail"]);
    let summary = {
        let sm = s(&body["summary"]);
        if !sm.trim().is_empty() { sm.trim().to_string() } else { short(detail.trim(), 160) }
    };
    if summary.is_empty() && detail.trim().is_empty() {
        return Err("Provide summary or detail for approval.".into());
    }
    let payload_hash = {
        let h = s(&body["payload_hash"]);
        if !h.trim().is_empty() {
            h.trim().to_string()
        } else {
            Hive::one_way_hash(&tool, &json!({"command": detail, "action": action}))
        }
    };
    let (target_app, target_url) = (s(&body["target_app"]), s(&body["target_url"]));
    let folder = { let f = s(&body["folder"]); if !f.trim().is_empty() { f } else { s(&body["cwd"]) } };
    let project = { let p = s(&body["project"]); if !p.trim().is_empty() { p } else { folder_basename(&folder) } };
    let purpose = { let pu = s(&body["purpose"]); if !pu.trim().is_empty() { pu } else { s(&body["reason"]) } };

    if is_always_allowed(hive, &tool, &action) {
        return Ok(json!({
            "id": "",
            "status": "approved",
            "policy": "always_allow",
            "always_allowed": true,
            "comment": "",
            "tool": tool,
            "action": action
        }));
    }

    let mut agent_id = body["agent_id"].as_i64().unwrap_or(0);
    let mut task_id = body["task_id"].as_i64().unwrap_or(0);
    if !session.trim().is_empty() {
        if let Some((aid, tid)) = super::ops::resolve_session_agent(hive, session.trim()) {
            if agent_id <= 0 { agent_id = aid; }
            if task_id <= 0 { task_id = tid; }
        }
        if task_id <= 0 && agent_id > 0 {
            task_id = hive.db.get(
                "select id from tasks where agent_id=? order by case when status in ('working','open','needs') then 0 else 1 end, id desc limit 1",
                args!(agent_id),
            ).and_then(|r| r["id"].as_i64()).unwrap_or(0);
        }
        if task_id <= 0 {
            if let Some(tr) = hive.db.get("select id, agent_id from tasks where external_ref=? order by id desc limit 1", args!(session.trim())) {
                task_id = tr["id"].as_i64().unwrap_or(0);
                if agent_id <= 0 { agent_id = tr["agent_id"].as_i64().unwrap_or(0); }
            }
        }
    }
    if agent_id > 0 {
        hive.fence_external_agent(agent_id)?;
    } else if task_id > 0 {
        hive.fence_external_task(task_id)?;
    }

    // Reuse an already-approved unused request for the exact same payload within 10 minutes.
    if let Some(mut ap) = hive.db.get(
        "select * from approvals where status='approved' and task_id=? and tool=? and payload_hash=? and at > ? order by at desc limit 1",
        args!(task_id, &tool, &payload_hash, now() - 600_000),
    ) {
        let aid = s(&ap["id"]);
        hive.db.run("update approvals set status='used', decided_at=? where id=? and status='approved'", args!(now(), &aid));
        ap["status"] = json!("approved");
        ap["reused"] = json!(true);
        ap["can_always_allow"] = json!(!ASK_FIRST.contains(&action.as_str()));
        if let Some(m) = ap.as_object_mut() { m.remove("exec_json"); }
        hive.bump();
        return Ok(ap);
    }

    let row = create_approval_with_context(hive, (task_id, agent_id), (&tool, &action), (&summary, &detail, &payload_hash), (&target_app, &target_url), "", "", (&project, &folder, &purpose));
    let id = s(&row["id"]);
    Ok(get_approval(hive, &id).unwrap_or_else(|| hydrate_approval_row(row, false)))
}

pub fn create_approval(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str)) -> Value { create_approval_full(hive, ids, what, info, target, "", "") }
pub fn create_approval_with_html(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str), preview_html: &str) -> Value { create_approval_full(hive, ids, what, info, target, preview_html, "") }
pub fn create_approval_full(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str), preview_html: &str, exec_json: &str) -> Value { create_approval_with_context(hive, ids, what, info, target, preview_html, exec_json, ("", "", "")) }

#[allow(clippy::too_many_arguments)]
pub fn create_approval_with_context(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str), preview_html: &str, exec_json: &str, ctx: (&str, &str, &str)) -> Value {
    let ((task_id, agent_id), (tool, action), (raw_summary, raw_detail, payload_hash), (target_app, target_url)) = (ids, what, info, target);
    let (norm_summary, norm_detail) = hive_protocol::rules::normalize_outbound_approval(tool, action, raw_summary, raw_detail, target_url);
    let ((summary, detail), (project, folder, purpose), html, exec_s) = ((norm_summary.as_str(), norm_detail.as_str()), resolve_approval_context(hive, task_id, agent_id, ctx.0, ctx.1, ctx.2), short(preview_html.trim(), 48_000), exec_json.trim());
    if let Some(mut ex) = hive.db.get("select * from approvals where status='pending' and task_id=? and tool=? and payload_hash=? order by at desc limit 1", args!(task_id, tool, payload_hash)) {
        let mut dirty = false;
        for (k, v) in [("detail", detail), ("preview_html", html.as_str()), ("exec_json", exec_s), ("project", project.as_str()), ("folder", folder.as_str()), ("purpose", purpose.as_str())] {
            if s(&ex[k]).is_empty() && !v.is_empty() { ex[k] = json!(v); if k == "detail" { ex["summary"] = json!(summary); } dirty = true; }
        }
        if dirty {
            hive.db.run("update approvals set detail=?, summary=?, preview_html=?, exec_json=?, project=?, folder=?, purpose=? where id=?", args!(s(&ex["detail"]), s(&ex["summary"]), s(&ex["preview_html"]), s(&ex["exec_json"]), s(&ex["project"]), s(&ex["folder"]), s(&ex["purpose"]), ex["id"]));
            hive.bump();
        }
        return ex;
    }
    let id = format!("apr-{}", crate::util::random(8));
    hive.db.run("insert into approvals(id,at,task_id,agent_id,tool,action,summary,detail,preview_html,exec_json,payload_hash,target_app,target_url,project,folder,purpose,status) values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'pending')", args!(id.clone(), now(), task_id, agent_id, tool, action, summary, detail, html, exec_s, payload_hash, target_app.trim(), target_url.trim(), project, folder, purpose));
    hive.log(agent_id, task_id, 0, "needs you", &format!("Approval {id}: {}", short(summary, 220)));
    hive.bump();
    hive.db.get("select * from approvals where id=?", args!(id)).unwrap_or(json!({}))
}

pub fn decide_approval(hive: &Arc<Hive>, id: &str, body: &Value) -> Result<Value, String> {
    let id = id.trim();
    let ex = hive.db.get("select * from approvals where id=?", args!(id)).ok_or("No such approval request.")?;
    if s(&ex["status"]) != "pending" {
        return Ok(ex);
    }
    let comment = match body.get("comment") {
        Some(v) => v.as_str().ok_or("Expected a text comment.")?.trim(),
        None => "",
    };
    let act_val = body.get("action").or_else(|| body.get("decision"));
    let ignored = matches!(act_val.and_then(Value::as_str), Some("ignore" | "dismiss"));
    let approved = match act_val {
        Some(v) if v == "approve" => Some(true),
        Some(v) if v == "deny" || v == "ignore" || v == "dismiss" => Some(false),
        Some(v) if v == "comment" && !comment.is_empty() => None,
        None if body["approved"].is_boolean() => body["approved"].as_bool(),
        None if !comment.is_empty() && body.get("approved").is_none() => None,
        _ => return Err("Approve, ignore, or send a non-empty comment.".into()),
    };
    let tid = ex["task_id"].as_i64().unwrap_or(0);
    let aid_ex = ex["agent_id"].as_i64().unwrap_or(0);
    if !comment.is_empty() && approved.is_none() {
        hive.db.run("update approvals set status='commented', comment=?, decided_at=? where id=?", args!(comment, now(), id));
        clear_session_waiting_on_approval(hive, aid_ex, tid, true, "approval_commented");
        if tid > 0 { hive.message_task(tid, 0, comment, "owner")?; }
        else { hive.log(0, 0, 0, "owner", &format!("Regarding approval {id}: {comment}")); }
        hive.bump();
        let updated = hive.db.get("select * from approvals where id=?", args!(id)).unwrap_or(ex);
        return Ok(updated);
    }
    let Some(approved) = approved else { return Ok(ex) };
    let edited_subject = body.get("edited_subject").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let edited_body = body.get("edited_body").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let has_edits = approved && (!edited_subject.is_empty() || !edited_body.is_empty());
    let direct_spec = if approved && !has_edits {
        serde_json::from_str::<Value>(&s(&ex["exec_json"])).ok().and_then(|e| {
            let t = s(&e["tool"]);
            let a = e["args"].clone();
            let valid = a.is_object()
                && Hive::is_direct_exec_tool(&t)
                && Hive::one_way_hash(&t, &a) == s(&ex["payload_hash"]);
            valid.then_some((t, a, e["silent"] == true))
        })
    } else {
        None
    };
    let st = if !approved { "denied" } else if direct_spec.is_some() { "used" } else { "approved" };
    let mut row = hive.db.get("update approvals set status=?, comment=?, decided_at=? where id=? and status='pending' returning *", args!(st, comment, now(), id))
        .ok_or("Approval is no longer pending.")?;
    let action_k = s(&ex["action"]);
    let always = approved && body["always_allow"].as_bool().unwrap_or(false) && !ASK_FIRST.contains(&action_k.as_str());
    if always {
        let _ = save_object(hive, None, &json!({
            "kind": "approval_allow", "scope": s(&ex["tool"]), "status": "open",
            "title": action_k, "data": {"tool": s(&ex["tool"]), "action": action_k, "from_approval": id}
        }), true, None);
    }
    row["always_allow_saved"] = json!(always);
    row["can_always_allow"] = json!(!ASK_FIRST.contains(&action_k.as_str()));
    let aid = ex["agent_id"].as_i64().unwrap_or(0);
    clear_session_waiting_on_approval(hive, aid, tid, approved, if approved { "approval_approved" } else if ignored { "approval_ignored" } else { "approval_denied" });
    if let Some((exec_tool, exec_args, silent_flag)) = direct_spec {
        let task_settled = tid > 0 && hive.db.get("select status from tasks where id=?", args!(tid))
            .is_some_and(|r| matches!(s(&r["status"]).as_str(), "done" | "idle"));
        let effective_silent = silent_flag || task_settled;
        row["direct_exec"] = json!(true);
        row["direct_exec_silent"] = json!(effective_silent);
        if tid > 0 {
            hive.log(0, tid, 0, "owner", &format!("Approved & running {id}: {}", s(&ex["summary"])));
        }
        let run_now = !hive.is_stub() || matches!(exec_tool.as_str(), "ui" | "rename_session") || hive.db.get("select 1 from nodes limit 1", &[]).is_some();
        if run_now {
            let h = Arc::clone(hive);
            let (id_s, sum_s, com_s) = (id.to_string(), s(&ex["summary"]), comment.to_string());
            std::thread::spawn(move || {
                h.exec_direct_approval(&id_s, tid, aid, &exec_tool, &exec_args, &sum_s, effective_silent, &com_s);
            });
        }
        if let Some(m) = row.as_object_mut() { m.remove("exec_json"); }
        hive.bump();
        return Ok(row);
    }
    row["direct_exec"] = json!(false);
    let verb = if approved { if has_edits { "Approved with edits" } else { "Approved" } } else if ignored { "Ignored" } else { "Denied" };
    let target_is_worker = aid > 0 && tid > 0 && hive.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) != "external" && s(&a["kind"]) != "claude");
    if tid > 0 && !target_is_worker {
        hive.log(0, tid, 0, "owner", &format!("{verb} approval {id}: {}", s(&ex["summary"])));
    }
    if tid > 0 || aid > 0 {
        let extra = if comment.is_empty() { String::new() } else { format!(" Note: {comment}") };
        let mut edit_block = String::new();
        if has_edits {
            edit_block.push_str("\n\nOwner inline edits — send THIS EXACT revised content verbatim:");
            if !edited_subject.is_empty() { edit_block.push_str(&format!("\nSubject: {edited_subject}")); }
            if !edited_body.is_empty() { edit_block.push_str(&format!("\n\n{edited_body}")); }
        }
        let cap = if approved { "APPROVED" } else if ignored { "IGNORED" } else { "DENIED" };
        let note = format!("Owner {cap} approval {id} ({}): {}{}{}{}", s(&ex["tool"]), s(&ex["summary"]), extra, if approved { " — proceed now." } else { " — do not run this action." }, edit_block);
        hive.notify_agent_event(aid, tid, "approval", &note);
    }
    if let Some(m) = row.as_object_mut() { m.remove("exec_json"); }
    hive.bump();
    Ok(row)
}

pub fn consume_approval(hive: &Hive, id: &str, task: i64, payload_hash: &str) -> bool {
    if id.trim().is_empty() { return false; }
    let used = hive.db.get(
        "update approvals set status='used', decided_at=? where id=? and task_id=? and status='approved' and payload_hash=? returning id",
        args!(now(), id.trim(), task, payload_hash),
    ).is_some();
    if used { hive.bump(); }
    used
}

pub fn is_needs_error_row(row: &Value) -> bool {
    let st = s(&row["status"]);
    if matches!(st.as_str(), "working" | "open" | "done" | "dropped" | "waiting_on" | "idle") {
        return false;
    }
    row["needs_is_error"].as_i64().unwrap_or(0) != 0
        || row["needs_is_error"] == true
        || (st == "queued" && !s(&row["why"]).trim().is_empty())
}

pub fn infer_needs_kind(raw_kind: &str, needs_is_error: bool, why: &str, need: &str, is_subagent: bool) -> &'static str {
    let rk = raw_kind.trim().to_ascii_lowercase();
    if needs_is_error || rk == "error" { return "error"; }
    let why_l = why.trim().to_ascii_lowercase();
    let need_l = need.trim().to_ascii_lowercase();
    if why_l.starts_with("hive couldn't run worker:") { return "error"; }
    if rk == "harness" { return "harness"; }
    let is_harness = why_l.starts_with("paused because ")
        || why_l.contains("anti-bloat guard")
        || why_l.contains("verification failed")
        || need_l.contains("verification failed")
        || need_l.contains("auto-retry paused")
        || why_l.contains("verifier")
        || need_l.contains("verifier")
        || why_l.contains("usage limit")
        || need_l.contains("usage limit")
        || need_l.contains("prerequisite was dropped without completing")
        || (why_l.starts_with("prerequisite ") && why_l.contains("was dropped"));
    if is_harness { return "harness"; }
    // Child subagents report strictly to their parent lead agent — never directly to the human owner.
    // Live floating approvals/rescues override explicitly via ops::has_pending_approval.
    if is_subagent { return "parent"; }
    if rk == "parent" { return "parent"; }
    if rk == "blocked" || (why_l.is_empty() && need_l.is_empty()) { return "harness"; }
    "owner"
}

pub fn row_needs_kind(row: &Value, is_subagent: bool) -> &'static str {
    let st = s(&row["status"]);
    if st == "idle" { return ""; }
    let is_err = is_needs_error_row(row);
    if st != "needs" && !is_err { return ""; }
    infer_needs_kind(&s(&row["needs_kind"]), is_err, &s(&row["why"]), &s(&row["need"]), is_subagent)
}

fn parse_clarify_options(raw: &Value, _need: &str) -> Vec<Value> {
    raw.as_array().into_iter().flatten().filter_map(|o| {
        if let Some(txt) = o.as_str().map(str::trim).filter(|t| !t.is_empty()) { return Some(json!({"label": short(txt, 180), "detail": "", "recommended": false})); }
        let lbl = s(&o["label"]);
        (!lbl.trim().is_empty()).then(|| json!({"label": short(lbl.trim(), 180), "detail": short(s(&o["detail"]).trim(), 600), "recommended": o["recommended"] == true, "preference_key": s(&o["preference_key"]).trim(), "preference_value": s(&o["preference_value"]).trim()}))
    }).take(5).collect()
}

fn format_field_answer(kind: &str, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "Yes".into() } else { "No".into() },
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(|x| format_field_answer("", x)).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "),
        Value::String(txt) => match (matches!(kind, "toggle" | "confirm"), txt.trim().to_ascii_lowercase().as_str()) {
            (true, "true" | "yes" | "on" | "1") => "Yes".into(),
            (true, "false" | "no" | "off" | "0") => "No".into(),
            _ => txt.trim().into(),
        },
        Value::Object(_) => v.to_string(),
    }
}

pub fn normalize_clarify_fields(raw: &Value) -> Result<Vec<Value>, String> {
    if raw.is_null() { return Ok(vec![]); }
    let arr = raw.as_array().ok_or("`fields` must be an array of structured field objects.")?;
    if arr.len() > 24 { return Err("At most 24 structured `fields` are allowed per clarification.".into()); }
    let (mut out, mut seen) = (Vec::with_capacity(arr.len()), std::collections::HashSet::new());
    for (idx, f) in arr.iter().enumerate() {
        let label = s(&f["label"]).trim().to_string();
        if !f.is_object() || label.is_empty() { return Err("Each entry in `fields` must be an object with a non-empty `label`.".into()); }
        let opts: Vec<Value> = f["options"].as_array().into_iter().flatten().take(20).filter_map(|o| {
            let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if lbl.is_empty() { return None; }
            let (det, tr) = (s(&o["detail"]).trim().to_string(), s(&o["tradeoff"]).trim().to_string());
            let detail = if det.is_empty() { tr } else if tr.is_empty() { det } else { format!("{det} — {tr}") };
            Some(json!({"label": short(lbl, 180), "detail": short(&detail, 600), "recommended": o["recommended"] == true}))
        }).collect();
        let rk = { let k = s(&f["kind"]); if !k.trim().is_empty() { k } else { s(&f["type"]) } }.trim().to_ascii_lowercase();
        let kind = match rk.as_str() {
            "choice" | "select" | "radio" => "choice", "multi" | "multiselect" | "multi_choice" => "multi",
            "text" | "input" | "string" | "url" | "email" => "text", "textarea" | "long_text" | "draft" => "textarea",
            "toggle" | "bool" | "boolean" | "switch" => "toggle", "confirm" | "checkbox" => "confirm",
            "" => if !opts.is_empty() { "choice" } else if f["default"].is_boolean() { "toggle" } else { "text" },
            other => return Err(format!("Unsupported field kind '{other}' for field '{label}' (use choice, text, toggle, confirm, multi, or textarea).")),
        };
        if matches!(kind, "choice" | "multi") && opts.is_empty() { return Err(format!("Field '{label}' (kind='{kind}') requires at least one option in `options`.")); }
        let src_id = { let r = s(&f["id"]); if r.trim().is_empty() { label.clone() } else { r } };
        let (mut slug, mut sep) = (String::new(), false);
        for ch in src_id.trim().chars() { if ch.is_ascii_alphanumeric() { slug.push(ch.to_ascii_lowercase()); sep = false; } else if !slug.is_empty() && !sep { slug.push(if ch == '-' { '-' } else { '_' }); sep = true; } }
        let base_id = { let c = slug.trim_matches(|c| c == '_' || c == '-'); if c.is_empty() { format!("field_{}", idx + 1) } else { short(c, 64) } };
        let (mut fid, mut suf) = (base_id.clone(), 2usize);
        while !seen.insert(fid.clone()) { fid = format!("{base_id}_{suf}"); suf += 1; }
        let mut def_val = match f.get("default").or_else(|| f.get("value")) {
            Some(Value::String(t)) => short(t.trim(), 8_000), Some(Value::Bool(b)) => b.to_string(), Some(Value::Number(n)) => n.to_string(),
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty())).collect::<Vec<_>>().join(", "), _ => String::new(),
        };
        if def_val.is_empty() && kind == "choice" { if let Some(rec) = opts.iter().find(|o| o["recommended"] == true) { def_val = s(&rec["label"]); } }
        else if def_val.is_empty() && kind == "multi" { def_val = opts.iter().filter(|o| o["recommended"] == true).map(|o| s(&o["label"])).collect::<Vec<_>>().join(", "); }
        out.push(json!({"id": fid, "label": short(&label, 240), "kind": kind, "options": opts, "default": def_val, "placeholder": short(s(&f["placeholder"]).trim(), 240), "hint": short(s(&f["hint"]).trim(), 400), "required": f["required"].as_bool().unwrap_or(false)}));
    }
    Ok(out)
}

fn open_clarify_row(hive: &Hive, task_id: i64) -> Option<Value> {
    if task_id <= 0 { return None; }
    hive.db.get("select id, title, data_json from objects where kind='clarification_trajectory' and scope=? and status='open' order by id desc limit 1", args!(format!("task:{task_id}")))
}

pub fn resolve_open_clarifications(hive: &Hive, task_id: i64, agent_id: i64, reason: &str) {
    let ts = now();
    let why = short(reason.trim(), 120);
    let preserve_structured = if why == "owner_reply" {
        " and coalesce(json_extract(data_json,'$.non_blocking'),0)!=1 and coalesce(json_array_length(json_extract(data_json,'$.options')),0)=0 and coalesce(json_array_length(json_extract(data_json,'$.fields')),0)=0"
    } else { "" };
    if task_id > 0 {
        let scope = format!("task:{task_id}");
        hive.db.run(
            &format!("update objects set status='resolved', data_json=case when json_valid(data_json) then json_set(data_json, '$.resolved_reason', ?, '$.resolved_at', ?) else data_json end, updated=? where kind='clarification_trajectory' and scope=? and status='open'{preserve_structured}"),
            args!(why.clone(), ts, ts, scope),
        );
    }
    if agent_id > 0 {
        hive.db.run(
            &format!("update objects set status='resolved', data_json=case when json_valid(data_json) then json_set(data_json, '$.resolved_reason', ?, '$.resolved_at', ?) else data_json end, updated=? where kind='clarification_trajectory' and status='open' and coalesce(json_extract(data_json,'$.non_blocking'),0)!=1 and scope in (select 'task:' || id from tasks where agent_id=? and status!='needs'){preserve_structured}"),
            args!(why, ts, ts, agent_id),
        );
    }
}

pub fn open_clarify_for(hive: &Hive, task_id: i64) -> Value {
    if task_id <= 0 { return Value::Null; }
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
    if has_pending_approval(hive, aid, task_id) { return Value::Null; }
    if let Some(row) = open_clarify_row(hive, task_id) {
        let d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
        let (has_opts, has_fields) = (d["options"].as_array().is_some_and(|a| !a.is_empty()), d["fields"].as_array().is_some_and(|a| !a.is_empty()));
        if has_opts || has_fields {
            let full_q = { let q = s(&d["question"]); if !q.trim().is_empty() { q } else { s(&row["title"]) } };
            let mut out = json!({"id": row["id"], "task_id": d["task_id"].as_i64().unwrap_or(task_id), "question": full_q, "why": s(&d["why"]), "options": if has_opts { d["options"].clone() } else { json!([]) }});
            if has_fields { out["fields"] = d["fields"].clone(); }
            if d["non_blocking"] == true { out["non_blocking"] = json!(true); }
            return out;
        }
    }
    Value::Null
}

pub fn batch_open_non_blocking_followups(hive: &Hive) -> std::collections::HashMap<i64, Value> {
    let mut out = std::collections::HashMap::new();
    for row in hive.db.all("select id, scope, title, data_json from objects where kind='clarification_trajectory' and status='open' and json_extract(data_json,'$.non_blocking')=1 order by id desc limit 200", &[]) {
        let tid = s(&row["scope"]).strip_prefix("task:").and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        if tid <= 0 || out.contains_key(&tid) { continue; }
        let d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
        let (has_opts, has_fields) = (d["options"].as_array().is_some_and(|a| !a.is_empty()), d["fields"].as_array().is_some_and(|a| !a.is_empty()));
        if !has_opts && !has_fields { continue; }
        let full_q = { let q = s(&d["question"]); if !q.trim().is_empty() { q } else { s(&row["title"]) } };
        let mut val = json!({"id": row["id"], "task_id": d["task_id"].as_i64().unwrap_or(tid), "question": full_q, "why": s(&d["why"]), "options": if has_opts { d["options"].clone() } else { json!([]) }, "non_blocking": true});
        if has_fields { val["fields"] = d["fields"].clone(); }
        out.insert(tid, val);
    }
    out
}

pub fn save_clarification(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value) {
    save_clarification_with_fields(hive, task_id, why, need, options, &Value::Null);
}

pub fn save_clarification_with_fields(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value, fields: &Value) {
    save_clarification_opts(hive, task_id, why, need, options, fields, false);
}

pub fn save_followup_clarification(hive: &Hive, task_id: i64, why: &str, question: &str, options: &Value, fields: &Value) {
    save_clarification_opts(hive, task_id, why, question, options, fields, true);
}

fn save_clarification_opts(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value, fields: &Value, non_blocking: bool) {
    let (opts, flds) = (parse_clarify_options(options, need), normalize_clarify_fields(fields).unwrap_or_default());
    if task_id <= 0 || (opts.is_empty() && flds.is_empty()) { return; }
    let (ts, scope) = (now(), format!("task:{task_id}"));
    let mut data = json!({"task_id": task_id, "why": short(why.trim(), 400), "question": short(need.trim(), 600), "options": opts});
    if !flds.is_empty() { data["fields"] = json!(flds); }
    if non_blocking { data["non_blocking"] = json!(true); }
    if let Some(ex) = open_clarify_row(hive, task_id) {
        if let Ok(prev) = serde_json::from_str::<Value>(&s(&ex["data_json"])) {
            if prev["task_id"] == data["task_id"] && prev["why"] == data["why"] && prev["question"] == data["question"] && prev["options"] == data["options"] && prev.get("fields") == data.get("fields") && prev["non_blocking"] == data["non_blocking"] { return; }
        }
    }
    hive.db.run("update objects set status='superseded', updated=? where kind='clarification_trajectory' and scope=? and status='open'", args!(ts, &scope));
    let _ = put_object(hive, &json!({"kind": "clarification_trajectory", "scope": scope, "status": "open", "title": short(need.trim(), 160), "data": data}));
}

pub fn answer_clarification(hive: &Arc<Hive>, task_id: i64, b: &Value) -> Result<Value, String> {
    answer_clarification_with_delivery(hive, task_id, b, false)
}

pub fn answer_clarification_with_delivery(hive: &Arc<Hive>, task_id: i64, b: &Value, desktop_delivered: bool) -> Result<Value, String> {
    if task_id <= 0 { return Err("Give a valid task id.".into()); }
    let task = hive.db.get("select id, agent_id, title, why, need, coalesce(view_html,'') as view_html from tasks where id=?", args!(task_id)).ok_or(format!("No task #{task_id}"))?;
    let (_, scope, prior_view) = (task["agent_id"].as_i64().unwrap_or(0), format!("task:{task_id}"), s(&task["view_html"]));
    let open = open_clarify_row(hive, task_id);
    let open_data = open.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or(json!({}));
    let idx = b["option_index"].as_u64().map(|n| n as usize);
    let opt = idx.and_then(|i| open_data["options"].as_array().and_then(|a| a.get(i))).cloned().unwrap_or(Value::Null);
    let (mut resolved_answers, mut structured_summary) = (None::<serde_json::Map<String, Value>>, String::new());
    if let Some(raw_ans) = b.get("answers").filter(|v| !v.is_null()) {
        let ans_map = raw_ans.as_object().ok_or("Expected `answers` to be a JSON object mapping field_id to value.")?;
        let (mut out_ans, mut lines, mut missing, mut seen) = (serde_json::Map::new(), Vec::new(), Vec::new(), std::collections::HashSet::new());
        for f in open_data["fields"].as_array().into_iter().flatten() {
            let fid = s(&f["id"]);
            if fid.is_empty() { continue; }
            seen.insert(fid.clone());
            let (label, kind, req, def_str) = ({ let l = s(&f["label"]); if l.is_empty() { fid.clone() } else { l } }, s(&f["kind"]), f["required"] == true, s(&f["default"]));
            match ans_map.get(&fid) {
                Some(v) => {
                    let disp = format_field_answer(&kind, v);
                    if disp.is_empty() { if req { missing.push(label); } else { out_ans.insert(fid, json!("")); if !def_str.trim().is_empty() { lines.push(format!("{label}: (blank)")); } } }
                    else { out_ans.insert(fid, v.clone()); lines.push(format!("{label}: {disp}")); }
                }
                None => {
                    let disp = format_field_answer(&kind, &Value::String(def_str.clone()));
                    if !disp.is_empty() { out_ans.insert(fid, json!(def_str)); lines.push(format!("{label}: {disp}")); }
                    else if req { missing.push(label); }
                }
            }
        }
        if !missing.is_empty() { return Err(format!("Missing required field{}: {}.", if missing.len() == 1 { "" } else { "s" }, missing.join(", "))); }
        let mut extra: Vec<&String> = ans_map.keys().filter(|k| !seen.contains(*k)).collect();
        extra.sort();
        for k in extra { let disp = format_field_answer("", &ans_map[k.as_str()]); if !disp.is_empty() { out_ans.insert(k.clone(), ans_map[k.as_str()].clone()); lines.push(format!("{k}: {disp}")); } }
        structured_summary = lines.join("\n");
        resolved_answers = Some(out_ans);
    }
    let raw_answer = s(&b["answer"]).trim().to_string();
    let explicit_choice: String = { let c = s(&b["choice"]); if !c.trim().is_empty() { c.trim().into() } else if !raw_answer.is_empty() { raw_answer.clone() } else { s(&opt["label"]).trim().into() } };
    let choice = if !explicit_choice.is_empty() { explicit_choice.clone() } else { structured_summary.clone() };
    if choice.trim().is_empty() { return Err("Give a clarification choice or reply.".into()); }
    let answer_text = if !raw_answer.is_empty() { raw_answer } else if !structured_summary.is_empty() { structured_summary.clone() } else { choice.clone() };
    let detail = { let d = s(&b["detail"]); if !d.trim().is_empty() { d } else { s(&opt["detail"]) } };
    let question = { let q = s(&open_data["question"]); if !q.is_empty() { q } else { s(&task["need"]) } };
    let pk = { let k = s(&b["preference_key"]); if !k.trim().is_empty() { k } else { s(&opt["preference_key"]) } };
    let pv = { let v = s(&b["preference_value"]); if !v.trim().is_empty() { v } else { s(&opt["preference_value"]) } };
    let mut saved_pref = false;
    if (!pk.trim().is_empty() && !pv.trim().is_empty()) || b["save_preference"] == true {
        let key = if pk.trim().is_empty() { format!("pref_task_{task_id}") } else { pk.trim().to_string() };
        let val = if pv.trim().is_empty() { choice.trim().to_string() } else { pv.trim().to_string() };
        saved_pref = crate::memory::save_profile_with_origin(&hive.db, &key, &val, &json!({"category": "operating_style", "task_id": task_id, "source": "Clarification decision", "context": short(&question, 220)})).is_ok();
    }
    let mut resolved = json!({"task_id": task_id, "question": question, "options": open_data["options"], "chosen": choice.trim(), "answer": answer_text.trim(), "detail": detail.trim(), "option_index": idx, "recommended": opt["recommended"] == true, "saved_preference": saved_pref, "answered_at": now()});
    if open_data["fields"].as_array().is_some_and(|a| !a.is_empty()) { resolved["fields"] = open_data["fields"].clone(); }
    if let Some(ref ans_obj) = resolved_answers { resolved["answers"] = Value::Object(ans_obj.clone()); }
    if let Some(oid) = open.and_then(|r| r["id"].as_i64()) { let _ = update_object(hive, oid, &json!({"status": "resolved", "data": resolved})); }
    else { let _ = put_object(hive, &json!({"kind": "clarification_trajectory", "scope": scope, "status": "resolved", "title": short(&question, 160), "data": resolved})); }
    let note = s(&b["note"]);
    let choice_redundant_with_summary = !structured_summary.is_empty() && !explicit_choice.is_empty() && {
        let norm = |line: &str| {
            line.trim()
                .trim_start_matches(|c: char| matches!(c, '-' | '•' | '*' | '–' | '—'))
                .trim()
                .to_ascii_lowercase()
        };
        let summary_lines: std::collections::HashSet<String> = structured_summary.lines().map(norm).filter(|l| !l.is_empty()).collect();
        let choice_lines: Vec<String> = explicit_choice.lines().map(norm).filter(|l| !l.is_empty()).collect();
        !choice_lines.is_empty() && choice_lines.iter().all(|l| summary_lines.contains(l))
    };
    let mut reply = if !structured_summary.is_empty() {
        if explicit_choice.is_empty() || choice_redundant_with_summary { format!("Clarification selected:\n{structured_summary}") }
        else if detail.trim().is_empty() { format!("Clarification selected: {explicit_choice}\n{structured_summary}") }
        else { format!("Clarification selected: {explicit_choice} — {}\n{structured_summary}", detail.trim()) }
    } else if detail.trim().is_empty() { format!("Clarification selected: {}", choice.trim()) }
    else { format!("Clarification selected: {} — {}", choice.trim(), detail.trim()) };
    if !note.trim().is_empty() && !note.trim().eq_ignore_ascii_case(choice.trim()) { reply.push_str(&format!("\nAdditional owner note: {}", note.trim())); }
    let ts = now();
    hive.db.run("update tasks set status='working', needs_kind='', why=null, need=null, progress=case when lower(coalesce(progress,'')) like '[blocked]%' then '' else progress end, view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status='needs'", args!(ts, task_id));
    resolve_open_clarifications(hive, task_id, 0, "answered");
    if crate::db::view_guard::is_clarify_only_view(&prior_view) {
        let _ = crate::ops::set_task_view_checked(hive, task_id, "", &Value::Null, false);
    } else {
        hive.db.run("update tasks set view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(ts, task_id));
    }
    hive.message_task_with_delivery(task_id, 0, &reply, "owner", 0, desktop_delivered)?;
    hive.bump();
    let mut resp = json!({"ok": true, "task_id": task_id, "choice": choice.trim(), "answer": answer_text.trim(), "saved_preference": saved_pref});
    if let Some(ans_obj) = resolved_answers { resp["answers"] = Value::Object(ans_obj); }
    Ok(resp)
}

#[cfg(test)]
mod takeover_approval_tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    #[test]
    fn takeover_approval_preserves_agent_model_and_effort_without_hardcoded_override() {
        let eng = Engine::Antigravity { cmd: String::new(), env: vec![] };
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, eng.clone(), String::new(), String::new());
        hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-helium-low", "gemini-helium-medium"]);
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','w1','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,provider,model,effort,at,updated) values(0,'hive','GUI step','Click button','[]','normal','working',?,'antigravity','gemini-4-neon','xhigh',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));

        let apr = create_approval(&hive, (tid, aid), ("mac_take_over", "take_over"), ("Need mouse", "5m", "tk-1"), ("", ""));
        decide_approval(&hive, &s(&apr["id"]), &json!({"action": "approve"})).unwrap();
        let row = hive.db.get("select model, effort from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&row["model"]).as_str(), s(&row["effort"]).as_str()), ("gemini-4-neon", "xhigh"));
        assert_eq!(hive.resolve_worker_selection(&eng, &s(&row["model"]), &s(&row["effort"])).unwrap(), ("gemini-4-neon-xhigh".into(), "xhigh".into()));

        let apr2 = create_approval(&hive, (tid, aid), ("mac_take_over", "take_over"), ("Need mouse again", "5m", "tk-2"), ("", ""));
        expire_takeover_approvals(&hive, aid);
        assert_eq!(s(&hive.db.get("select status from approvals where id=?", args!(s(&apr2["id"]))).unwrap()["status"]), "expired");
    }

    #[test]
    fn approvals_persist_and_surface_project_folder_task_agent_and_purpose() {
        let dir = std::env::temp_dir().join(format!("hive-apr-ctx-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let (ts, tok) = (now(), "t".repeat(48));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
        let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,'mac','Alpha Lead','Deploy release',?,'direct','','alpha-app')", args!(ts, json!({"project": "alpha-app", "folder": "/Users/owner/alpha-app"}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Alpha Lead','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha-app','Rotate staging API key','Rotate key','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req_id, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        let call = |m: &str, p: &str, body: Vec<u8>| crate::api::handle(&hive, crate::http::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body, peer: "127.0.0.1".into() });
        let post_res = call("POST", "/api/approvals", serde_json::to_vec(&json!({"tool": "mac_shell", "action": "destructive_shell", "summary": "Run cleanup", "detail": "rm -rf /Users/owner/beta-tool/old", "folder": "/Users/owner/beta-tool", "purpose": "Clear stale release cache"})).unwrap());
        assert_eq!(post_res.status, 200);
        let ext: Value = serde_json::from_slice(&post_res.body).unwrap();
        assert_eq!((s(&ext["project"]).as_str(), s(&ext["folder"]).as_str(), s(&ext["purpose"]).as_str()), ("beta-tool", "/Users/owner/beta-tool", "Clear stale release cache"));
        let int_id = s(&create_approval(&hive, (tid, aid), ("mac_shell", "one_way_door"), ("Launch staging VM", "oci compute instance launch --shape VM", "h-ctx-1"), ("", ""))["id"]);
        let list: Vec<Value> = serde_json::from_slice(&call("GET", "/api/approvals", vec![]).body).unwrap();
        let fi = list.iter().find(|a| s(&a["id"]) == int_id).unwrap();
        assert_eq!((s(&fi["project"]).as_str(), s(&fi["folder"]).as_str(), s(&fi["task_title"]).as_str(), s(&fi["agent_name"]).as_str(), s(&fi["purpose"]).as_str()), ("alpha-app", "/Users/owner/alpha-app", "Rotate staging API key", "Alpha Lead", "Rotate staging API key"));
        let st_aprs = serde_json::from_slice::<Value>(&call("GET", "/api/state", vec![]).body).unwrap()["approvals"].as_array().unwrap().clone();
        assert!(st_aprs.iter().any(|a| s(&a["id"]) == s(&ext["id"]) && s(&a["project"]) == "beta-tool" && s(&a["purpose"]) == "Clear stale release cache"));
        assert!(st_aprs.iter().any(|a| s(&a["id"]) == int_id && s(&a["project"]) == "alpha-app" && s(&a["folder"]) == "/Users/owner/alpha-app" && s(&a["task_title"]) == "Rotate staging API key" && s(&a["agent_name"]) == "Alpha Lead"));

        // 4. Free-text POST /api/tasks/:id/message keeps open structured clarification cards (options / fields / non_blocking) visible until explicitly answered.
        hive.db.run("update approvals set status='denied', decided_at=? where status='pending'", args!(ts));
        let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:clar-keep','idle',?,?)", args!(ts, ts));
        let clar_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Pick deploy target','pick target','[]','normal','needs',?,'external',?,?)", args!(ext_aid, ts, ts));
        save_clarification_with_fields(&hive, clar_tid, "Need target choice", "Which target?", &json!([{"label":"Staging","recommended":true},{"label":"Prod"}]), &json!([{"key":"region","label":"Region","type":"text"}]));
        assert!(!open_clarify_for(&hive, clar_tid).is_null());
        let msg_res = call("POST", &format!("/api/tasks/{clar_tid}/message"), serde_json::to_vec(&json!({"text": "Wait, also check memory limits first", "delivery": "desktop_ui"})).unwrap());
        assert_eq!(msg_res.status, 200);
        assert!(!open_clarify_for(&hive, clar_tid).is_null(), "free-text follow-up must keep structured clarification open");
        let fu_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Audit report','audit','[]','normal','done',?,'checklist',?,?)", args!(ext_aid, ts, ts));
        save_followup_clarification(&hive, fu_tid, "Optional follow-up", "Want me to optimize cache?", &json!([{"label":"Yes, optimize","recommended":true}]), &Value::Null);
        assert_eq!(call("POST", &format!("/api/tasks/{fu_tid}/message"), serde_json::to_vec(&json!({"text": "Thanks, noted", "delivery": "desktop_ui"})).unwrap()).status, 200);
        assert!(!open_clarify_for(&hive, fu_tid).is_null(), "free-text follow-up must keep non-blocking follow-up card open");
        resolve_open_clarifications(&hive, clar_tid, 0, "answered");
        assert!(open_clarify_for(&hive, clar_tid).is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resolve_clarify_deduplicates_structured_answers_when_answer_echoes_fields() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Clarify inputs','clarify','[]','normal','needs',?,'direct',?,?)", args!(aid, ts, ts));
        save_clarification_with_fields(
            &hive,
            tid,
            "Need config",
            "Confirm these fields",
            &json!([]),
            &json!([
                {"id":"profiles","label":"Profile IDs","type":"text"},
                {"id":"scope","label":"Scope","type":"text"}
            ]),
        );
        let summary_echo = "- Profile IDs: 123, 456\n- Scope: Staging";
        let res = answer_clarification_with_delivery(&hive, tid, &json!({
            "answers": {"profiles": "123, 456", "scope": "Staging"},
            "answer": summary_echo,
            "choice": summary_echo
        }), true);
        assert!(res.is_ok(), "resolve_clarify failed: {res:?}");
        let row = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(tid)).unwrap();
        let text = s(&row["text"]);
        assert_eq!(text.matches("Profile IDs: 123, 456").count(), 1, "must not duplicate structured answers: {text}");
        assert_eq!(text.matches("Scope: Staging").count(), 1, "must not duplicate structured answers: {text}");
    }
}
