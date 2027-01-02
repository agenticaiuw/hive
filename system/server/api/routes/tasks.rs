//! Authenticated routes for `/api/requests*`, task list, and task lifecycle mutations.
use super::task_logs::task_context;
use crate::{
    api::{
        auth::{hydrated_nodes, ok_or, part_id, s},
        project_browser,
        state::{handle_complete_task, handle_dismiss_paused_subagents, handle_post_tasks, handle_resume_paused_subagents, handle_start_task, handle_task_progress},
        task_device_label,
    },
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let id = |i: usize| part_id(parts, i);
    let res = match (m, parts) {
        ("POST", ["api", "requests"]) => {
            let text = s(&b["text"]); if text.trim().is_empty() { return Some(Res::err(400, "Say what you want.")); }
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() { if let Some(cached) = hive.dedup_sent_get(&format!("req:{cmid}")) { return Some(Res::json(&cached)); } }
            let (node, agent, c) = (s(&b["node"]), s(&b["agent"]), &b["context"]);
            let site = crate::db::memory::normalize_host(&if s(&c["site"]).is_empty() { s(&c["url"]) } else { s(&c["site"]) });
            let req_rules = |n: String| ops::rules_for(hive, &[n], &site, &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
            if !agent.trim().is_empty() {
                if let Err(e) = hive.fence_external_session(&agent) { return Some(Res::err(409, &e)); }
                let reply = "Staying in source session; use handoff with relevant context only if you need another device or session.";
                let raw = if !s(&c["project"]).trim().is_empty() { s(&c["project"]) } else { s(&c["folder"]) };
                let cp = crate::hive::project_lead::canonical_project_slug(hive, &raw);
                let req_proj = if crate::hive::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() };
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,?,?,?,'external',?,?)", args!(now(), node.clone(), agent, text, c.clone(), reply, req_proj));
                return Some(Res::json(&json!({"id":rid,"status":"external","reply":reply,"tasks":[],"rules":req_rules(node)})));
            }
            crate::hive::catchup_view::clear_draft(hive, "chat:new");
            let mut folder = s(&c["folder"]);
            if !folder.trim().is_empty() { crate::hive::catchup_view::clear_draft(hive, &format!("folder:{}", folder.trim())); }
            let (ext_sender, caller_sess, explicit_proj, explicit_tid) = (s(&c["external_agent"]), s(&c["caller_session"]), s(&c["project"]), c["target_task"].as_i64().unwrap_or(0));
            let is_ext_handoff = !ext_sender.trim().is_empty() || !caller_sess.trim().is_empty() || !c["handoff"].is_null();
            let msg_from = if is_ext_handoff { "agent" } else { "owner" };
            let caller_aid: i64 = [caller_sess.as_str(), ext_sender.as_str()].into_iter().map(str::trim).filter(|v| !v.is_empty()).find_map(|raw| {
                let th = raw.split_once(':').map(|(_, r)| r).unwrap_or(raw);
                hive.db.get("select id from agents where name=? or (thread!='' and thread=?) order by id desc limit 1", args!(raw, th)).and_then(|r| r["id"].as_i64()).filter(|&n| n > 0)
            }).unwrap_or(0);
            let (rid, tid) = if explicit_tid > 0 {
                let Some(trow) = hive.db.get("select id, coalesce(project,'') as project from tasks where id=?", args!(explicit_tid)) else { return Some(Res::err(404, &format!("There is no such task #{explicit_tid}."))); };
                let tproj = crate::hive::project_lead::canonical_project_slug(hive, &s(&trow["project"]));
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now(), if node.trim().is_empty() { "direct".to_string() } else { node.clone() }, text.trim(), c.clone(), tproj));
                let _ = hive.message_task(explicit_tid, rid, text.trim(), msg_from);
                (rid, explicit_tid)
            } else {
                let proj = ops::resolve_project(hive, &folder, &explicit_proj);
                let canon_proj = crate::hive::project_lead::canonical_project_slug(hive, &proj);
                if !explicit_proj.trim().is_empty() && !folder.trim().is_empty() {
                    let fp = ops::resolve_project(hive, &folder, "");
                    if !fp.is_empty() && !fp.eq_ignore_ascii_case(&canon_proj) {
                        folder = hive.db.get("select coalesce(path,'') as p from projects where lower(slug)=lower(?) limit 1", args!(canon_proj.as_str())).map(|r| s(&r["p"])).unwrap_or_default();
                    }
                }
                let target_lead = crate::hive::project_lead::is_named_project(&canon_proj).then(|| {
                    crate::hive::project_lead::resolve_project_lead(hive, &canon_proj)
                        .filter(|&(la, lt)| lt > 0 && (!is_ext_handoff || caller_aid <= 0 || la != caller_aid))
                        .map(|(_, lt)| lt)
                        .filter(|&lt| !hive.db.get("select mode, status, coalesce(needs_is_error,0) as e from tasks where id=?", args!(lt)).is_some_and(|r| s(&r["mode"]) == "checklist" && s(&r["status"]) == "needs" && r["e"].as_i64().unwrap_or(0) == 0))
                }).flatten();
                if let Some(lead_tid) = target_lead {
                    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now(), if node.trim().is_empty() { "direct".to_string() } else { node.clone() }, text.trim(), c.clone(), canon_proj.clone()));
                    if !is_ext_handoff { crate::db::embeddings::index_owner_request(&hive.db, rid, &node, &canon_proj, text.trim()); }
                    let _ = hive.message_task(lead_tid, rid, text.trim(), msg_from);
                    (rid, lead_tid)
                } else {
                    match hive.start_direct_session(&json!({"prompt": text.trim(), "node": if node.trim().is_empty() { "direct" } else { node.as_str() }, "folder": folder, "project": proj, "provider": s(&c["provider"]), "model": s(&c["model"]), "effort": s(&c["effort"])})) {
                        Ok(sess) => (sess["request_id"].as_i64().unwrap_or(0), sess["id"].as_i64().unwrap_or(0)),
                        Err(e) => return Some(Res::err(400, &e)),
                    }
                }
            };
            let tasks = hive.db.all("select id,title,quote,status from tasks where id=?1 or request_id=?2", args!(tid, rid));
            let out = json!({"id":rid,"task_id":tid,"status":"direct","reply":"","tasks":tasks,"rules":req_rules(node)});
            if !cmid.is_empty() { hive.dedup_sent_put(&format!("req:{cmid}"), out.clone()); }
            Res::json(&out)
        }
        ("GET", ["api", "requests", _]) => match hive.db.get("select id,status,reply from requests where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"request":r,"tasks":hive.db.all("select id,title,status,outcome,why,need from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who='owner')", args!(id(2)))})),
            None => Res::err(404, "There is no such request."),
        },
        ("GET", ["api", "tasks"]) => {
            let nodes = hydrated_nodes(hive);
            let (by_session, open_only) = (!req.q("session").is_empty(), req.q("open") == "1");
            let sess_aid = if by_session { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) } else { 0 };
            if by_session && (open_only || req.q("external") == "1") && (if sess_aid > 0 { hive.fence_external_agent(sess_aid).is_err() } else { hive.fence_external_session(req.q("session")).is_err() }) {
                return Some(Res::json(&json!([])));
            }
            let mut rows = if by_session {
                ops::session_tasks(hive, req.q("session"), open_only)
            } else if req.q("status").is_empty() && open_only {
                hive.db.all("select * from tasks where status in ('open','working','queued','waiting_on','needs','idle') order by updated desc limit 200", &[])
            } else {
                hive.db.all("select * from tasks where status=? order by updated desc limit 200", args!(if req.q("status").is_empty() { "done" } else { req.q("status") }))
            };
            for r in &mut rows {
                r["device"] = json!(task_device_label(r, &nodes));
                if by_session && r["assignee"].is_null() { r["assignee"] = hive.db.get("select coalesce(assignee,'agent') as a from tasks where id=?", args!(r["id"].as_i64().unwrap_or(0))).map_or(json!("agent"), |v| v["a"].clone()); }
                hive.attach_coordinator_lease(r, if sess_aid > 0 { sess_aid } else { r["agent_id"].as_i64().unwrap_or(0) });
                if !by_session { ops::enrich_task_deps(hive, r); r["needs_is_error"] = json!(ops::is_needs_error_row(r)); }
            }
            Res::json(&json!(rows))
        }
        ("POST", ["api", "tasks", _, "subagents", "resume-paused"]) => handle_resume_paused_subagents(hive, id(2), b),
        ("POST", ["api", "tasks", _, "subagents", "dismiss-paused"]) => handle_dismiss_paused_subagents(hive, id(2), b),
        ("POST", ["api", "tasks", _, "config"]) => match hive.update_task_config(id(2), b) {
            Ok(v) => Res::json(&v),
            Err(e) => Res::err(if e == "No such task." { 404 } else { 400 }, &e),
        },
        ("POST", ["api", "tasks"]) => handle_post_tasks(hive, b),
        ("POST", ["api", "tasks", _, "message"]) => {
            let (tid, cmid) = (id(2), s(&b["client_msg_id"]));
            if !cmid.is_empty() { if let Some(cached) = hive.dedup_sent_get(&format!("msg:{tid}:{cmid}")) { return Some(Res::json(&cached)); } }
            let txt = if s(&b["mode"]) == "plan" { format!("[PLAN MODE: outline a plan and wait before editing]\n{}", s(&b["text"])) } else { s(&b["text"]) };
            let sender = match s(&b["sender"]).trim().to_ascii_lowercase().as_str() { "hive" => "hive", "system" => "system", "handoff" => "handoff", "agent" => "agent", _ => "owner" };
            let (fu_id, want_queue) = (b["follows_up_task_id"].as_i64().unwrap_or(0), b["queue"] == true || s(&b["delivery"]) == "queue");
            let desktop_delivered = !want_queue && s(&b["delivery"]) == "desktop_ui";
            let send_now = !want_queue && !desktop_delivered && (b["interrupt"] == true || s(&b["delivery"]) == "now");
            let res = if want_queue && sender == "owner" { hive.queue_owner_message(tid, &txt, fu_id) } else { hive.send_task_message(tid, &txt, sender, fu_id, desktop_delivered, send_now) };
            ok_or(res.map(|out| {
                if sender == "owner" { crate::hive::catchup_view::clear_draft(hive, &format!("chat:{tid}")); }
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("msg:{tid}:{cmid}"), out.clone()); }
                out
            }), 409)
        }
        ("DELETE", ["api", "tasks", _, "queue", _]) => ok_or(hive.cancel_queued_message(id(2), id(4)), 404),
        ("POST", ["api", "tasks", _, "queue", _, "send"]) => ok_or(hive.send_queued_message_now(id(2), id(4)), 409),
        ("POST", ["api", "tasks", _, "clarify"]) => {
            let (tid, cmid) = (id(2), s(&b["client_msg_id"]));
            if !cmid.is_empty() { if let Some(cached) = hive.dedup_sent_get(&format!("clarify:{tid}:{cmid}")) { return Some(Res::json(&cached)); } }
            ok_or(ops::answer_clarification_with_delivery(hive, tid, b, s(&b["delivery"]) == "desktop_ui").inspect(|out| {
                crate::hive::catchup_view::clear_draft(hive, &format!("chat:{tid}"));
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("clarify:{tid}:{cmid}"), out.clone()); }
            }), 400)
        }
        ("POST", ["api", "tasks", _, "progress"]) => handle_task_progress(hive, id(2), b),
        ("POST", ["api", "tasks", _, "end"]) => {
            let tid = id(2);
            let mut payload = b.clone();
            if let Some(m) = payload.as_object_mut() { m.remove("outcome_html"); }
            crate::hive::Hive::stamp_http_end_mcp_schema(&mut payload, &req.headers);
            if payload["manual"] != true { if let Err(e) = hive.fence_external_task(tid) { return Some(Res::err(409, &e)); } }
            if payload["done"] != true && !s(&payload["status"]).trim().eq_ignore_ascii_case("parked") {
                let task_aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
                let has_pending_apr = ops::has_pending_approval(hive, task_aid, tid);
                let mut deps = crate::hive::Hive::parse_depends_on(&payload["depends_on"]);
                for d in crate::hive::Hive::parse_depends_on(&payload["depends_on_json"]) { if d > 0 && !deps.contains(&d) { deps.push(d); } }
                let eff_deps = if !deps.is_empty() { deps } else { hive.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| hive.task_deps(&r)).unwrap_or_default() };
                let pausing_needs = hive.unresolved_deps(&eff_deps).is_empty() && payload["is_error"] != true;
                if has_pending_apr {
                    if let Some(m) = payload.as_object_mut() { m.remove("options"); m.remove("fields"); }
                } else if pausing_needs && !s(&payload["why"]).trim().is_empty() && !s(&payload["need"]).trim().is_empty() {
                    let fields = match ops::normalize_clarify_fields(&payload["fields"]) { Ok(f) => f, Err(e) => return Some(Res::err(400, &e)) };
                    if !fields.is_empty() { payload["fields"] = json!(fields); }
                    if !fields.is_empty() && payload["options"].as_array().is_none_or(Vec::is_empty) {
                        payload["options"] = json!([{"label":"Approve & continue","detail":"","recommended":true}]);
                    } else if !(s(&payload["status"]).trim().eq_ignore_ascii_case("blocked") && payload["options"].as_array().is_none_or(Vec::is_empty)) {
                        match crate::hive::Hive::normalize_pause_options(&payload["options"]) { Ok(opts) => { payload["options"] = json!(opts); } Err(e) => return Some(Res::err(400, &e)) }
                    }
                }
                let out_diff = s(&payload["outcome_diff"]);
                if pausing_needs {
                    let (w, n) = if has_pending_apr { (String::new(), String::new()) } else { (s(&payload["why"]), s(&payload["need"])) };
                    match hive.prepare_pause_outcome(tid, &s(&payload["outcome"]), &w, &n, !out_diff.trim().is_empty()) {
                        Ok(prepared) => { payload["outcome"] = json!(prepared); }
                        Err(e) => return Some(Res::err(400, &e)),
                    }
                }
            }
            let skew_warn = hive.legacy_mcp_schema_skew_warning_for_task(tid, &payload);
            ok_or(hive.end_task(tid, &payload).map(|()| {
                if payload["done"] == true {
                    hive.db.run("update tasks set started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(now(), tid));
                    hive.bump();
                }
                if let Some(w) = skew_warn { json!({"ok":true,"warning":w,"schema_skew":{"missing_fields":["bug_class"],"min_schema_ver":crate::hive::Hive::CURRENT_END_TASKS_SCHEMA_VER}}) } else { json!({"ok":true}) }
            }), 400)
        }
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "archive"]) => ok_or(hive.archive_task(id(2)).map(|()| json!({"ok":true,"archived":true,"task_id":id(2)})), 404),
        ("POST", ["api", "tasks", _, "park"]) => ok_or(hive.park_task(id(2)), 409),
        ("POST", ["api", "tasks", _, "pause"]) => ok_or(hive.pause_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "resume"]) => ok_or(hive.resume_task_with_retry(id(2), b["retry"] == true), 409),
        ("POST", ["api", "tasks", _, "pin"]) => {
            let Some(pinned) = b["pinned"].as_bool() else { return Some(Res::err(400, "Choose whether to pin this agent.")); };
            let tid = id(2);
            let Some(row) = hive.db.get("select agent_id from tasks where id=?", args!(tid)) else { return Some(Res::err(404, "Unknown task.")); };
            let (aid, v) = (row["agent_id"].as_i64().unwrap_or(0), if pinned { 1i64 } else { 0i64 });
            if aid > 0 { hive.db.run("update tasks set pinned=? where id=? or agent_id=?", args!(v, tid, aid)); } else { hive.db.run("update tasks set pinned=? where id=?", args!(v, tid)); }
            hive.bump(); Res::json(&json!({"ok":true,"pinned":pinned}))
        }
        ("POST", ["api", "tasks", _, "rename"]) => ok_or(ops::rename_task_session(hive, id(2), &s(&b["title"]), &s(&b["reason"])), 400),
        ("POST", ["api", "tasks", _, "workspace"]) => ok_or(ops::attach_task_workspace(hive, id(2), &s(&b["path"]), &s(&b["title"]), &s(&b["slug"]), &s(&b["node"]), &s(&b["summary"])), 400),
        ("POST", ["api", "tasks", _, "assign-folder"]) => project_browser::handle_assign_folder(hive, id(2), b),
        ("POST", ["api", "tasks", "mark-all-read"]) => Res::json(&ops::mark_all_done_read(hive, &s(&b["project"]), b["agent_id"].as_i64().unwrap_or(0))),
        ("POST", ["api", "tasks", _, "review"]) => {
            let Some(reviewed) = b["reviewed"].as_bool() else { return Some(Res::err(400, "Choose whether to mark reviewed.")); };
            let tid = id(2);
            let Some(row) = hive.db.get("select status, updated, coalesce(completed_at,0) as completed_at, coalesce(outcome_at,0) as outcome_at, mode, agent_id from tasks where id=?", args!(tid)) else { return Some(Res::err(404, "Unknown task.")); };
            let (is_checklist, st, aid) = (row["mode"] == "checklist", s(&row["status"]), row["agent_id"].as_i64().unwrap_or(0));
            let allow_status = matches!(st.as_str(), "done" | "needs" | "idle" | "open" | "waiting_on" | "queued");
            if reviewed && (!allow_status || (!matches!(st.as_str(), "done" | "needs") && hive.has_unanswered_owner_messages(tid, aid)) || (!is_checklist && b["review_updated"].is_number() && b["review_updated"] != row["updated"])) {
                return Some(Res::err(409, "This result changed. Review it again."));
            }
            if reviewed { let v0 = row["updated"].as_i64().unwrap_or(1).max(row["completed_at"].as_i64().unwrap_or(0)).max(row["outcome_at"].as_i64().unwrap_or(0)).max(1); hive.db.run("update tasks set reviewed_at=max(coalesce(updated,1),coalesce(completed_at,0),coalesce(outcome_at,0),?), checked_at=max(coalesce(checked_at,0),?), checked_log_id=max(coalesce(checked_log_id,0),coalesce((select max(id) from log where task_id=?),0)) where id=?", args!(v0, now(), tid, tid)); } else { hive.db.run("update tasks set reviewed_at=0 where id=?", args!(tid)); }
            let v = hive.db.get("select coalesce(reviewed_at,0) as v from tasks where id=?", args!(tid)).and_then(|r| r["v"].as_i64()).unwrap_or(0);
            if reviewed && (is_checklist || row["mode"] == "external") && aid > 0 {
                let rem = hive.db.get("select 1 from tasks where agent_id=? and mode in ('checklist','external') and status in ('done','needs') and (coalesce(reviewed_at,0)=0 or reviewed_at<max(coalesce(updated,0),coalesce(completed_at,0),coalesce(outcome_at,0))) limit 1", args!(aid)).is_some();
                if !rem { hive.db.run("update tasks set reviewed_at=max(coalesce(updated,1),coalesce(completed_at,0),coalesce(outcome_at,0),1) where agent_id=? and mode not in ('checklist','external') and status='done'", args!(aid)); }
            }
            hive.bump(); Res::json(&json!({"ok":true,"reviewed_at":v}))
        }
        ("POST", ["api", "tasks", _, "start"]) => handle_start_task(hive, id(2), b),
        ("POST", ["api", "tasks", _, "complete"]) => handle_complete_task(hive, id(2), b),
        ("POST", ["api", "tasks", _, "action"]) => ok_or(hive.view_action(id(2), b), 409),
        ("GET" | "POST", ["api", "tasks", _, "state"]) => ok_or(ops::task_state(hive, id(2), if m == "GET" { &Value::Null } else { b }).map(|st| json!({"state":st})), 404),
        ("GET", ["api", "tasks", _, "context"]) => task_context(hive, id(2), req.q("q"), req.q("limit").parse().unwrap_or(8)),
        ("POST", ["api", "tasks", _, "publish-addon"]) => ok_or(ops::publish_sanitized_workspace(hive, id(2), &s(&b["title"]), &s(&b["description"])), 400),
        _ => return None,
    };
    Some(res)
}
