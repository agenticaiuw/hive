//! Approval decision handling, consumption, and task `needs_kind` classification.

use super::policies::ASK_FIRST;
use super::resolve::clear_session_waiting_on_approval;
use crate::hive::ops::save_object;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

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
