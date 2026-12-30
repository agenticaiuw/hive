//! Authenticated routes for task detail, timeline, trace, outcomes, views, handoff-node, inputs, inspector, and subagent history.
use super::task_logs::{fetch_task_log_window, trim_local_log_window};
use crate::{
    api::{
        auth::{file_key, hydrated_nodes, id_q, ok_or, part_id, s, token, with_kit},
        done_tasks, inspector, is_external_session_row, local_session_transcript, session_sync,
        state::{self, direct_subagent_history, subagent_history_since, task_subagents},
        timeline,
    },
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops,
    util::hash,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let id = |i: usize| part_id(parts, i);
    let res = match (m, parts) {
        ("GET", ["api", "tasks", raw]) if req.q("view") == "popup" && raw.parse::<i64>().is_ok() => {
            let Some(card) = hive.db.get(
                "select t.id, t.title, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,
                        l.who, l.text
                 from tasks t left join agents a on a.id=t.agent_id
                 left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','needs you','done')
                                          order by id desc limit 1)
                 where t.id=?",
                args!(id(2)),
            ) else {
                return Some(Res::err(404, "There is no such task."));
            };
            let latest = card["text"].as_str().map(|text| {
                let visible = if card["who"] == "agent" { crate::hive::split_trailing_end_turn(text).0 } else { text };
                visible.chars().take(240).collect::<String>()
            });
            Res::json(&json!({"task": {"id": card["id"], "title": card["title"], "status": card["status"]}, "latest": latest}))
        }
        ("GET", ["api", "tasks", raw]) if raw.parse::<i64>().is_ok() => {
            let tid = id(2);
            let mut task = hive.db.get("select t.*, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node, coalesce((select lower(trim(coalesce(json_extract(r.context,'$.execution_target'),''))) from requests r where r.id=t.request_id), '') as execution_target, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title is not null and trim(ft.title)!='' order by case when lower(trim(ft.title)) not like 'acknowledge server-restart%' and lower(trim(ft.title)) not like 'acknowledge restart%' then 0 else 1 end, case when ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' then 0 else 1 end, coalesce(nullif(ft.at,0), ft.id) asc, ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name, coalesce(a.session_title,'') as agent_session_title, case when t.agent_id>0 then (select count(*) from tasks tc where tc.agent_id=t.agent_id and tc.status!='dropped' and coalesce(tc.assignee,'agent')!='owner') else 1 end as agent_task_count, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(a.thread,'') as agent_thread, coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model, coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid));
            let aid = task.as_ref().and_then(|t| t["agent_id"].as_i64()).unwrap_or(0);
            if let Some(ref mut t) = task {
                let has_html = t["view_html"].as_str().is_some_and(|html| !html.trim().is_empty());
                t["has_view"] = json!(i32::from(has_html));
                t["has_custom_view"] = json!(has_html);
                t["origin"] = json!(hive_protocol::task_origin_label(&s(&t["source_node"])));
                t["session_is_external"] = json!(is_external_session_row(aid, &s(&t["agent_role"]), &s(&t["mode"])));
                ops::enrich_task_deps(hive, t);
                let is_sub_row = t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent";
                let has_apr = ops::has_pending_approval(hive, aid, tid);
                let eff_nk = if has_apr { "owner" } else { ops::row_needs_kind(t, is_sub_row) };
                t["needs_is_error"] = json!(ops::is_needs_error_row(t));
                t["needs_kind"] = json!(eff_nk);
                t["has_pending_approval"] = json!(has_apr);
                t["human_required"] = json!(s(&t["status"]) == "needs" && (has_apr || eff_nk == "owner"));
                if let Some(m) = t.as_object_mut() { m.remove("view_html"); }
                let proj = s(&t["project"]);
                let p_lbl = hive.db.get("select title from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["title"])).unwrap_or_default();
                let st = crate::hive::session_naming::resolve_agent_session_title(&s(&t["agent_session_title"]), &s(&t["session_title"]), &proj, &p_lbl, t["agent_task_count"].as_i64().unwrap_or(1));
                if !st.is_empty() { t["session_title"] = json!(st); }
                if let Some(m) = t.as_object_mut() { m.remove("agent_session_title"); m.remove("agent_task_count"); }
                hive.attach_coordinator_lease(t, aid);
                session_sync::annotate_task(t);
            }
            let usage = (aid > 0).then(|| hive.db.usage_for(aid)).flatten();
            let (after, before, around, all, is_sess) = (id_q(req, "after"), id_q(req, "before"), id_q(req, "around"), req.q("all") == "1", req.q("session") == "1");
            let lim = req.q("tail").parse::<i64>().ok().map(|n| n.clamp(10, 5000)).unwrap_or(if after == 0 && !all { 300 } else { 2000 });
            let is_ext_task = task.as_ref().is_some_and(|t| is_external_session_row(aid, &s(&t["agent_role"]), &s(&t["mode"])));
            let local_rows = if is_sess && is_ext_task && before == 0 && around == 0 {
                let aname = task.as_ref().map(|t| s(&t["agent_name"])).unwrap_or_default();
                let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
                local_session_transcript(std::path::Path::new(&home), &aname, tid, after)
            } else { None };
            let (mut log, has_older) = if let Some(lr) = local_rows {
                trim_local_log_window(lr, lim, after, all)
            } else {
                fetch_task_log_window(hive, is_sess, aid, tid, (after, before, around, all, lim))
            };
            let mut sub_rows = if is_sess && aid > 0 {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id in (select id from tasks where agent_id=?) order by id desc limit 80", args!(aid))
            } else {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id=? order by id desc limit 80", args!(tid))
            };
            sub_rows.reverse();
            for r in log.iter().filter(|r| s(&r["who"]) == "subagent") { sub_rows.push(r.clone()); }
            let nodes = hydrated_nodes(hive);
            let subagents = task_subagents(hive, task.as_ref(), &sub_rows, &nodes);
            let mut delivered_through_id: i64 = 0;
            let queued_from_at: i64 = if aid > 0 {
                if is_ext_task {
                    hive.db.get("select min(at) as ma from messages where to_agent=? and kind='inbox' and seen=0 and text not like 'Ambient Manager advisory:%' and text not like 'From hive %' and text not like 'From hive-dependency%' and text not like 'From orchestrator%'", args!(aid)).and_then(|r| r["ma"].as_i64()).unwrap_or(0)
                } else {
                    delivered_through_id = hive.db.get("select max(id) as mid from log where agent_id=? and who in ('model input','session input','thinking','tool-item','command','agent','done','needs you')", args!(aid)).and_then(|r| r["mid"].as_i64()).unwrap_or(0);
                    let worker_active = hive.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working");
                    if worker_active {
                        hive.db.get("select min(at) as ma from log where (agent_id=?1 or task_id in (select id from tasks where agent_id=?1)) and who='owner' and id>?2 and at>=?3", args!(aid, delivered_through_id, now().saturating_sub(30_000))).and_then(|r| r["ma"].as_i64()).unwrap_or(0)
                    } else { 0 }
                }
            } else { 0 };
            let settled_delivery = if is_ext_task { "read" } else { "" };
            for row in &mut log {
                let w = s(&row["who"]);
                if w == "owner" && aid > 0 {
                    let row_at = row["at"].as_i64().unwrap_or(0);
                    let row_id = row["id"].as_i64().unwrap_or(0);
                    let still_queued = queued_from_at > 0 && row_at >= queued_from_at.saturating_sub(500) && (is_ext_task || row_id > delivered_through_id);
                    if still_queued { row["delivery"] = json!("queued"); } else if !settled_delivery.is_empty() { row["delivery"] = json!(settled_delivery); }
                } else if w == "agent" { let t = s(&row["text"]); let (c, _) = crate::hive::split_trailing_end_turn(&t); if c.len() != t.len() { row["text"] = json!(c); } }
                else if !all && matches!(w.as_str(), "session input" | "model input") {
                    let t = s(&row["text"]);
                    if t.chars().nth(2000).is_some() { row["text"] = json!(format!("{}…", hive_protocol::short(&t, 2000))); row["truncated"] = json!(true); }
                }
                hive_protocol::compact_log_row(row);
            }
            Res::json(&json!({"task":task,"usage":usage,"receipt":ops::task_receipt(hive, tid),"subagents":subagents,"queued_messages":hive.list_queued_messages(tid),"delivery_state":{"queued_from_at":queued_from_at,"delivered_through_id":delivered_through_id,"settled_delivery":settled_delivery},"log":log,"has_older":has_older}))
        }
        ("GET", ["api", "tasks", _, "timeline"]) => timeline::handle_task_timeline(hive, id(2), req),
        ("GET", ["api", "prompts", pid, "trace"]) => timeline::handle_prompt_trace(hive, &crate::http::decode(pid), req),
        ("GET", ["api", "tasks", _, "outcome"]) => match crate::hive::catchup_view::task_outcome_payload(hive, id(2)) {
            Some(mut row) => {
                done_tasks::enrich_outcome_payload(hive, id(2), &mut row);
                let bytes = serde_json::to_vec(&row).unwrap_or_default();
                let digest = Sha256::digest(&bytes);
                let mut hex = String::with_capacity(16);
                for b in &digest[..8] { use std::fmt::Write; let _ = write!(hex, "{b:02x}"); }
                let etag = format!("\"o-{}-{hex}\"", id(2));
                if state::etag_matches(req, &etag) {
                    Res::new(304, "application/json", "").header("ETag", &etag).header("Cache-Control", "private, no-cache")
                } else {
                    Res::new(200, "application/json", bytes).header("ETag", &etag).header("Cache-Control", "private, no-cache")
                }
            }
            None => Res::err(404, "Task not found."),
        },
        ("GET", ["api", "tasks", _, "outcome", "view"]) => match crate::hive::catchup_view::task_outcome_view_row(hive, id(2), req.q("rev").parse::<i64>().unwrap_or(0)) {
            Some(r) if !s(&r["outcome_html"]).trim().is_empty() => {
                let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                let html = s(&r["outcome_html"]).replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(req)))));
                Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"task":tid,"state":st})))
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src 'self' data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/settings/apply {host}/api/settings/catalog http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
            }
            _ => Res::err(404, "No interactive HTML outcome for this task."),
        },
        ("POST", ["api", "tasks", _, "handoff-node"]) => {
            let tid = id(2);
            let tgt = s(&b["target"]).trim().to_ascii_lowercase();
            let ext_row = if tgt == "vm" {
                hive.db.get("select t.agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid))
                    .filter(|r| is_external_session_row(r["agent_id"].as_i64().unwrap_or(0), &s(&r["agent_role"]), &s(&r["mode"])))
            } else { None };
            if let Some(er) = ext_row {
                let aid = er["agent_id"].as_i64().unwrap_or(0);
                let active_tid = if aid > 0 {
                    hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by case when status in ('working','needs','open','queued') then 0 else 1 end, updated desc, id desc limit 1", args!(aid))
                        .and_then(|r| r["id"].as_i64()).filter(|&x| x > 0).unwrap_or(tid)
                } else { tid };
                ok_or(session_sync::transfer_to_hive(hive, &active_tid.to_string(), &json!({"execution_target": "vm", "edit_on_device": "", "reason": s(&b["reason"])})), 400)
            } else {
                ok_or(hive.handoff_task_node(tid, &s(&b["target"]), &s(&b["reason"])).map(|mut v| {
                    if tgt == "vm" {
                        let trow = hive.db.get("select coalesce(t.agent_id,0) as aid, coalesce(t.project,'') as proj, coalesce(json_extract(r.context,'$.folder'),'') as folder from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(tid)).unwrap_or(json!({}));
                        let (aid, proj, mut folder) = (trow["aid"].as_i64().unwrap_or(0), s(&trow["proj"]), s(&trow["folder"]));
                        if folder.trim().is_empty() && !proj.trim().is_empty() {
                            let cp = crate::hive::project_lead::canonical_project_slug(hive, &proj);
                            folder = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(cp)).map(|r| s(&r["path"])).unwrap_or_default();
                        }
                        let ws = session_sync::sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder);
                        let warnings = ws["warnings"].as_array().cloned().unwrap_or_default();
                        if let Some(vp) = ws["vm_path"].as_str().filter(|p| !p.is_empty()) { v["folder"] = json!(vp); }
                        let mut note = s(&v["note"]);
                        if s(&ws["status"]) == "synced" { note.push_str(&format!(" Workspace mirrored to `{}`.", s(&ws["vm_path"]))); }
                        if let Some(w) = warnings.first().and_then(Value::as_str) { note.push(' '); note.push_str(w); }
                        v["note"] = json!(note); v["workspace_sync"] = ws; v["warnings"] = json!(warnings);
                        hive.bump();
                    }
                    v
                }), 400)
            }
        }
        ("GET", ["api", "tasks", _, "inputs", _]) => match hive.db.get("select text from log where id=? and task_id=? and who in ('session input','model input')", args!(id(4), id(2))) {
            Some(row) => Res::json(&row).header("Cache-Control", "no-store"),
            None => Res::err(404, "Input not found for this task."),
        },
        ("GET", ["api", "tasks", _, "inspector"]) => inspector::handle_task_inspector(hive, id(2)),
        ("GET", ["api", "tasks", _, "subagent", sub_id]) => subagent_history_since(hive, id(2), sub_id, id_q(req, "after")),
        ("GET", ["api", "subagents", sub_id]) => direct_subagent_history(hive, sub_id, id_q(req, "after")),
        // The agent's own page (plus automatic Session Summary / Decision Panel), locked down to Hive's files, font, and task state.
        ("GET", ["api", "tasks", _, "view"]) => match hive.db.get("select id, title, status, outcome, progress, why, need, coalesce(needs_is_error,0) as needs_is_error, project, agent_id, request_id, at, updated, view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() || (s(&r["status"]) == "needs" && !ops::is_needs_error_row(&r)) => {
                let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                let raw_html = if req.q("composer") == "1" { crate::hive::catchup_view::custom_task_view(hive, &r) } else { crate::hive::catchup_view::task_view_with_summary(hive, &r) };
                if req.q("raw") == "1" {
                    return Some(Res::json(&json!({"task": tid, "title": s(&r["title"]), "html": raw_html, "state": st, "rev": r["view_rev"].as_i64().unwrap_or(0)})));
                }
                let html = raw_html.replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(req)))));
                Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"task":tid,"state":st})))
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src 'self' data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/drafts http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
            }
            _ => Res::err(404, "No HTML dashboard for this task yet."),
        },
        ("PUT" | "POST", ["api", "tasks", _, "view"]) => {
            let tid = id(2);
            if m == "POST" { if let Err(e) = hive.fence_external_task(tid) { return Some(Res::err(409, &e)); } }
            if !s(&b["url"]).trim().is_empty() { return Some(Res::err(400, "Live App URL wrapper has been removed; pass html directly.")); }
            if m == "PUT" && b["state"].as_object().is_some_and(|st| !st.is_empty()) { hive.db.run("update tasks set owner_view_state='{}' where id=?", args!(tid)); }
            let (html_out, enforce) = (s(&b["html"]), b["enforce"].as_bool().unwrap_or(false));
            ok_or(ops::set_task_view_checked(hive, tid, &html_out, &b["state"], enforce).map(|m| json!({"ok":true,"message":m})), 400)
        }
        _ => return None,
    };
    Some(res)
}
