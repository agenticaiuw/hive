//! Answering structured clarifications, saving owner preferences, and waking waiting tasks.

use super::clarify_schema::{format_field_answer, open_clarify_row, resolve_open_clarifications};
use crate::hive::ops::{put_object, update_object};
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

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
                    if disp.is_empty() {
                        if req { missing.push(label); }
                        else { out_ans.insert(fid, json!("")); if !def_str.trim().is_empty() { lines.push(format!("{label}: (blank)")); } }
                    } else {
                        out_ans.insert(fid, v.clone());
                        lines.push(format!("{label}: {disp}"));
                    }
                }
                None => {
                    let disp = format_field_answer(&kind, &Value::String(def_str.clone()));
                    if !disp.is_empty() { out_ans.insert(fid, json!(def_str)); lines.push(format!("{label}: {disp}")); }
                    else if req { missing.push(label); }
                }
            }
        }
        if !missing.is_empty() {
            return Err(format!("Missing required field{}: {}.", if missing.len() == 1 { "" } else { "s" }, missing.join(", ")));
        }
        let mut extra: Vec<&String> = ans_map.keys().filter(|k| !seen.contains(*k)).collect();
        extra.sort();
        for k in extra {
            let disp = format_field_answer("", &ans_map[k.as_str()]);
            if !disp.is_empty() { out_ans.insert(k.clone(), ans_map[k.as_str()].clone()); lines.push(format!("{k}: {disp}")); }
        }
        structured_summary = lines.join("\n");
        resolved_answers = Some(out_ans);
    }
    let raw_answer = s(&b["answer"]).trim().to_string();
    let explicit_choice: String = {
        let c = s(&b["choice"]);
        if !c.trim().is_empty() { c.trim().into() } else if !raw_answer.is_empty() { raw_answer.clone() } else { s(&opt["label"]).trim().into() }
    };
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
    let is_custom = b["custom"] == true || (idx.is_none() && resolved_answers.is_none() && open_data["options"].as_array().is_some_and(|a| !a.is_empty()) && !explicit_choice.is_empty());
    let mut resolved = json!({"task_id": task_id, "question": question, "options": open_data["options"], "chosen": choice.trim(), "answer": answer_text.trim(), "detail": detail.trim(), "option_index": idx, "custom": is_custom, "recommended": !is_custom && opt["recommended"] == true, "saved_preference": saved_pref, "answered_at": now()});
    if open_data["fields"].as_array().is_some_and(|a| !a.is_empty()) { resolved["fields"] = open_data["fields"].clone(); }
    if let Some(ref ans_obj) = resolved_answers { resolved["answers"] = Value::Object(ans_obj.clone()); }
    if let Some(oid) = open.and_then(|r| r["id"].as_i64()) {
        let _ = update_object(hive, oid, &json!({"status": "resolved", "data": resolved}));
    } else {
        let _ = put_object(hive, &json!({"kind": "clarification_trajectory", "scope": scope, "status": "resolved", "title": short(&question, 160), "data": resolved}));
    }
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
    } else if is_custom { format!("Clarification selected (custom instruction — do this instead): {}", choice.trim()) }
    else if detail.trim().is_empty() { format!("Clarification selected: {}", choice.trim()) }
    else { format!("Clarification selected: {} — {}", choice.trim(), detail.trim()) };
    if !note.trim().is_empty() && !note.trim().eq_ignore_ascii_case(choice.trim()) {
        reply.push_str(&format!("\nAdditional owner note: {}", note.trim()));
    }
    let ts = now();
    hive.db.run("update tasks set status='working', needs_kind='', why=null, need=null, progress=case when lower(coalesce(progress,'')) like '[blocked]%' then '' else progress end, view_rev=coalesce(view_rev,0)+1, updated=? where id=? and status='needs'", args!(ts, task_id));
    resolve_open_clarifications(hive, task_id, 0, "answered");
    if crate::db::view_guard::is_clarify_only_view(&prior_view) {
        let _ = crate::ops::set_task_view_checked(hive, task_id, "", &Value::Null, false);
    } else {
        hive.db.run("update tasks set view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(ts, task_id));
    }
    hive.bump();
    hive.message_task_with_delivery(task_id, 0, &reply, "owner", 0, desktop_delivered)?;
    hive.bump();
    let mut resp = json!({"ok": true, "task_id": task_id, "choice": choice.trim(), "answer": answer_text.trim(), "custom": is_custom, "saved_preference": saved_pref});
    if let Some(ans_obj) = resolved_answers { resp["answers"] = Value::Object(ans_obj); }
    Ok(resp)
}
