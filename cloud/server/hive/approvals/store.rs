//! Approval persistence, context hydration, listing, and external approval creation.

use super::policies::{is_always_allowed, ASK_FIRST};
use super::resolve::{auto_resolve_satisfied_approvals, expire_takeover_approvals};
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

const APPROVAL_SELECT_SQL: &str = "select a.*, coalesce(t.title,'') as task_title, coalesce(ag.name,'') as agent_name, coalesce(nullif(a.project,''), nullif(t.project,''), '') as project, coalesce(nullif(a.folder,''), nullif(case when length(coalesce(r.context,''))<=32768 then coalesce(json_extract(r.context,'$.folder'),'') else '' end,''), nullif(pr.path,''), '') as folder, coalesce(a.purpose,'') as purpose from approvals a left join tasks t on t.id=a.task_id left join agents ag on ag.id=a.agent_id left join requests r on r.id=t.request_id left join projects pr on lower(pr.slug)=lower(coalesce(nullif(a.project,''), nullif(t.project,'')))";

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
    for (k, v) in [("project", project), ("folder", folder), ("purpose", s(&r["purpose"]).trim().to_string()), ("task_title", s(&r["task_title"]).trim().to_string()), ("agent_name", s(&r["agent_name"]).trim().to_string())] {
        r[k] = json!(v);
    }
    r["can_always_allow"] = json!(!ASK_FIRST.contains(&s(&r["action"]).as_str()));
    if include_direct_exec {
        let exec = serde_json::from_str::<Value>(&s(&r["exec_json"])).ok();
        let direct = exec.as_ref().is_some_and(|e| e["args"].is_object() && Hive::is_direct_exec_tool(&s(&e["tool"])));
        r["direct_exec"] = json!(direct);
        r["direct_exec_silent"] = json!(direct && exec.as_ref().is_some_and(|e| e["silent"] == true));
    }
    if s(&r["status"]) == "pending" {
        let (ns, nd) = hive_protocol::rules::normalize_outbound_approval(&s(&r["tool"]), &s(&r["action"]), &s(&r["summary"]), &s(&r["detail"]), &s(&r["target_url"]));
        r["summary"] = json!(ns);
        r["detail"] = json!(nd);
    }
    if let Some(m) = r.as_object_mut() { m.remove("exec_json"); }
    r
}

pub fn list_approvals(hive: &Hive, status: &str) -> Vec<Value> {
    expire_takeover_approvals(hive, 0);
    auto_resolve_satisfied_approvals(hive);
    hive.db.all(&format!("{APPROVAL_SELECT_SQL} where ?1 in ('','all') or a.status=?1 order by a.status='pending' desc, a.at desc limit 50"), args!(status.trim()))
        .into_iter().map(|r| hydrate_approval_row(r, true)).collect()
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
    let tool = match raw_tool.trim() { "" | "shell" => "mac_shell".to_string(), other => other.to_string() };
    let action = { let a = s(&body["action"]); if a.trim().is_empty() { "one_way_door".to_string() } else { a.trim().to_string() } };
    let detail = s(&body["detail"]);
    let summary = { let sm = s(&body["summary"]); if !sm.trim().is_empty() { sm.trim().to_string() } else { short(detail.trim(), 160) } };
    if summary.is_empty() && detail.trim().is_empty() {
        return Err("Provide summary or detail for approval.".into());
    }
    let payload_hash = {
        let h = s(&body["payload_hash"]);
        if !h.trim().is_empty() { h.trim().to_string() } else { Hive::one_way_hash(&tool, &json!({"command": detail, "action": action})) }
    };
    let (target_app, target_url) = (s(&body["target_app"]), s(&body["target_url"]));
    let folder = { let f = s(&body["folder"]); if !f.trim().is_empty() { f } else { s(&body["cwd"]) } };
    let project = { let p = s(&body["project"]); if !p.trim().is_empty() { p } else { folder_basename(&folder) } };
    let purpose = { let pu = s(&body["purpose"]); if !pu.trim().is_empty() { pu } else { s(&body["reason"]) } };

    if is_always_allowed(hive, &tool, &action) {
        return Ok(json!({
            "id": "", "status": "approved", "policy": "always_allow", "always_allowed": true,
            "comment": "", "tool": tool, "action": action
        }));
    }

    let mut agent_id = body["agent_id"].as_i64().unwrap_or(0);
    let mut task_id = body["task_id"].as_i64().unwrap_or(0);
    if !session.trim().is_empty() {
        if let Some((aid, tid)) = crate::hive::ops::resolve_session_agent(hive, session.trim()) {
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
    if agent_id > 0 { hive.fence_external_agent(agent_id)?; } else if task_id > 0 { hive.fence_external_task(task_id)?; }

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

pub fn create_approval(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str)) -> Value {
    create_approval_full(hive, ids, what, info, target, "", "")
}

pub fn create_approval_with_html(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str), preview_html: &str) -> Value {
    create_approval_full(hive, ids, what, info, target, preview_html, "")
}

pub fn create_approval_full(hive: &Hive, ids: (i64, i64), what: (&str, &str), info: (&str, &str, &str), target: (&str, &str), preview_html: &str, exec_json: &str) -> Value {
    create_approval_with_context(hive, ids, what, info, target, preview_html, exec_json, ("", "", ""))
}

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
