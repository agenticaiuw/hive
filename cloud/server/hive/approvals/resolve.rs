//! Approval waiting-state clearing, takeover expiry, and owner-event auto-resolution.

use super::clarify_schema::resolve_open_clarifications;
use super::policies::has_pending_approval;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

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
