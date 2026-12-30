//! Top-level `/api/state` `subagents` projection: child tasks, recent `who='subagent'` logs, and live transcripts.
use super::subagent_history::{sort_subagents, upsert_subagent};
use super::subagents::{is_generic_sub_summary, task_session_kind_thread, transcript_subagents_for};
use crate::api::s;
use crate::{args, hive::{project_lead::canonical_project_slug_from_list, Hive}, ops};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const SUBAGENT_LOG_WINDOW_MS: i64 = 86_400_000;
const INNER_STALE_MS: i64 = 120_000;
const MAX_STATE_SUBAGENTS: usize = 200;

fn is_sub_row(t: &Value) -> bool {
    t["is_subagent"] == true || t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent"
}

fn is_archived(raw: &str, archived: &HashSet<String>) -> bool {
    if archived.is_empty() { return false; }
    let (low, norm) = (raw.trim().to_ascii_lowercase(), crate::db::canonical_folder(raw).trim_end_matches('/').to_ascii_lowercase());
    archived.contains(&low) || (!norm.is_empty() && archived.contains(&norm))
}

fn batch_child_targets(hive: &Hive, cids: &[i64]) -> HashMap<i64, Vec<i64>> {
    let mut out = HashMap::new();
    for chunk in cids.chunks(400) {
        let in_sql = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("SELECT t.id, coalesce(r.context,'') as ctx FROM tasks t JOIN requests r ON r.id=t.request_id WHERE t.id IN ({in_sql}) AND length(coalesce(r.context,''))>2"), &[]) {
            let cid = r["id"].as_i64().unwrap_or(0);
            let ctx: Value = serde_json::from_str(&s(&r["ctx"])).unwrap_or(Value::Null);
            let tids: Vec<i64> = ctx["backing_task_id"].as_i64().filter(|&n| n > 0 && n != cid).map(|b| vec![b]).unwrap_or_else(|| Hive::parse_depends_on(&ctx["target_tasks"]).into_iter().filter(|&n| n > 0 && n != cid).take(1).collect());
            if cid > 0 && !tids.is_empty() { out.insert(cid, tids); }
        }
    }
    out
}

pub(super) fn build_state_subagents(hive: &Hive, tasks: &[Value], projects_list: &[Value], archived: &HashSet<String>, ts: i64) -> Vec<Value> {
    let (mut task_meta, mut agent_host, mut proj_host, mut cids) = (HashMap::<i64, (String, bool, String, String)>::new(), HashMap::<i64, (i64, String, bool, bool, String)>::new(), HashMap::<String, i64>::new(), Vec::new());
    for t in tasks {
        let (tid, aid, st, mode) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), s(&t["status"]), s(&t["mode"]));
        if tid <= 0 { continue; }
        let (canon, active, dev, is_root) = (canonical_project_slug_from_list(&s(&t["project"]), projects_list), !matches!(st.as_str(), "done" | "dropped"), s(&t["device"]), t["is_session_root"] == true || mode != "checklist");
        task_meta.insert(tid, (canon.clone(), active, dev.clone(), mode));
        if is_sub_row(t) { cids.push(tid); continue; }
        if !canon.is_empty() { proj_host.entry(canon.to_ascii_lowercase()).or_insert(tid); }
        if aid > 0 && agent_host.get(&aid).is_none_or(|&(_, _, pr, pa, _)| (is_root, active) > (pr, pa)) { agent_host.insert(aid, (tid, canon, is_root, active, dev)); }
    }
    let (target_map, child_set) = (batch_child_targets(hive, &cids), cids.into_iter().collect::<HashSet<i64>>());
    let (mut list, mut idx) = (Vec::new(), HashMap::new());
    for t in tasks.iter().filter(|t| is_sub_row(t)) {
        let cid = t["id"].as_i64().unwrap_or(0); if cid <= 0 { continue; }
        let (parent_tid, aid, is_err) = (t["parent_task_id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["needs_is_error"] == true);
        let mut proj = canonical_project_slug_from_list(&s(&t["project"]), projects_list);
        if proj.is_empty() && parent_tid > 0 { proj = task_meta.get(&parent_tid).map(|m| m.0.clone()).unwrap_or_default(); }
        let (title, sum) = (s(&t["title"]), ["last_log", "outcome", "why", "progress", "need"].iter().find_map(|k| { let v = s(&t[*k]); (!v.trim().is_empty()).then(|| hive_protocol::short(ops::summary_text(&v), 240)) }).unwrap_or_default());
        let name = if !title.trim().is_empty() { title.clone() } else if !s(&t["agent_name"]).trim().is_empty() { s(&t["agent_name"]) } else { "Subagent".into() };
        let target_ids = t["target_task_ids"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(Value::as_i64).filter(|&n| n > 0).take(1).collect::<Vec<_>>()).unwrap_or_else(|| target_map.get(&cid).cloned().unwrap_or_default());
        upsert_subagent(&mut list, &mut idx, json!({"id": format!("task-{cid}"), "kind": "child_task", "task_id": cid, "parent_task_id": parent_tid, "agent_id": aid, "project": proj, "name": name, "title": title, "status": if is_err { "error".into() } else { s(&t["status"]) }, "model": s(&t["agent_model"]), "effort": s(&t["agent_effort"]), "started_at": t["started_at"].as_i64().unwrap_or(0), "at": t["at"].as_i64().unwrap_or(0), "updated": t["updated"].as_i64().unwrap_or(0), "needs_kind": s(&t["needs_kind"]), "needs_is_error": is_err, "human_required": t["human_required"] == true, "has_pending_approval": t["has_pending_approval"] == true, "why": s(&t["why"]), "need": s(&t["need"]), "prompt": hive_protocol::short(&s(&t["quote"]), 400), "summary": sum, "activity": sum, "device": s(&t["device"]), "has_history": true, "target_task_ids": target_ids}), "", true);
    }
    let cutoff = ts.saturating_sub(SUBAGENT_LOG_WINDOW_MS);
    for r in hive.db.all("SELECT l.id, l.at, coalesce(l.agent_id,0) as agent_id, coalesce(l.task_id,0) as task_id, l.text, coalesce(t.project,'') as task_project, coalesce(t.status,'') as task_status, coalesce(a.status,'') as agent_status, coalesce(a.thread,'') as agent_thread, coalesce(a.name,'') as agent_name FROM log l LEFT JOIN tasks t ON t.id=l.task_id LEFT JOIN agents a ON a.id=coalesce(nullif(l.agent_id,0), t.agent_id, 0) WHERE l.who='subagent' AND l.at >= ?1 ORDER BY l.id ASC LIMIT 500", args!(cutoff)) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let k = if s(&v["id"]).is_empty() { format!("s-{}", r["id"]) } else { s(&v["id"]) };
        let parent_th = { let th = s(&r["agent_thread"]); if !th.is_empty() { th } else { s(&r["agent_name"]).split_once(':').map(|(_, x)| x.trim().to_string()).unwrap_or_default() } };
        let ref_cid = v["task_id"].as_i64().filter(|&n| n > 0).or_else(|| k.strip_prefix("task-").or_else(|| k.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()).filter(|&n| n > 0)).unwrap_or(0);
        if (!parent_th.is_empty() && k == parent_th) || (ref_cid > 0 && (child_set.contains(&ref_cid) || hive.db.get("select status from tasks where id=?", args!(ref_cid)).is_some_and(|tr| s(&tr["status"]) == "dropped"))) { continue; }
        let (log_tid, log_aid, at) = (r["task_id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0));
        let proj = task_meta.get(&log_tid).map(|m| m.0.clone()).filter(|p| !p.is_empty()).or_else(|| { let p = canonical_project_slug_from_list(&s(&r["task_project"]), projects_list); (!p.is_empty()).then_some(p) }).or_else(|| agent_host.get(&log_aid).map(|x| x.1.clone()).filter(|p| !p.is_empty())).unwrap_or_default();
        if is_archived(&proj, archived) || s(&r["task_status"]) == "dropped" { continue; }
        let parent_tid = if log_tid > 0 && task_meta.contains_key(&log_tid) { log_tid } else if let Some(&(htid, ..)) = agent_host.get(&log_aid) { htid } else if log_tid > 0 { log_tid } else { proj_host.get(&proj.to_ascii_lowercase()).copied().unwrap_or(0) };
        if parent_tid <= 0 { continue; }
        let parent_active = task_meta.get(&log_tid).map(|m| m.1).unwrap_or_else(|| !matches!(s(&r["task_status"]).as_str(), "done" | "dropped")) || s(&r["agent_status"]) == "working";
        let raw_st = { let st = s(&v["status"]); if st.is_empty() { "working".into() } else { st } };
        let st = if raw_st == "working" && (!parent_active || (at > 0 && ts.saturating_sub(at) >= INNER_STALE_MS)) { "done".into() } else { raw_st };
        let sum = if is_generic_sub_summary(&s(&v["summary"])) { String::new() } else { hive_protocol::short(&s(&v["summary"]), 240) };
        let mut t_ids = Hive::parse_depends_on(&v["target_task_ids"]);
        for n in Hive::parse_depends_on(&v["target_tasks"]).into_iter().chain(v["backing_task_id"].as_i64().filter(|&n| n > 0)) { if !t_ids.contains(&n) { t_ids.push(n); } }
        if t_ids.is_empty() && log_tid > 0 && task_meta.get(&log_tid).is_some_and(|m| m.3 == "checklist") { t_ids.push(log_tid); }
        t_ids.truncate(1);
        let (nm, started_at) = (if s(&v["name"]).trim().is_empty() { "Subagent".into() } else { s(&v["name"]) }, v["started_at"].as_i64().filter(|&n| n > 0).unwrap_or(at));
        let dev = task_meta.get(&parent_tid).map(|m| m.2.clone()).or_else(|| agent_host.get(&log_aid).map(|x| x.4.clone())).unwrap_or_default();
        upsert_subagent(&mut list, &mut idx, json!({"id": k, "kind": "inner", "task_id": 0, "parent_task_id": parent_tid, "agent_id": log_aid, "project": proj, "name": nm, "title": nm, "status": st, "model": s(&v["model"]), "effort": s(&v["effort"]), "started_at": started_at, "at": started_at, "updated": at, "needs_kind": "", "needs_is_error": st == "error", "human_required": false, "has_pending_approval": false, "prompt": hive_protocol::short(&s(&v["prompt"]), 400), "summary": sum, "activity": sum, "device": dev, "has_history": true, "target_task_ids": t_ids}), &s(&v["call_id"]), true);
    }
    let mut seen_threads = HashSet::new();
    for t in tasks.iter().filter(|t| !is_sub_row(t) && matches!(s(&t["status"]).as_str(), "working" | "open" | "needs" | "idle" | "waiting_on")) {
        if seen_threads.len() >= 24 { break; }
        let (kind, thread) = task_session_kind_thread(t);
        if thread.is_empty() || !seen_threads.insert((kind.clone(), thread.clone())) { continue; }
        let (aid, dev, working) = (t["agent_id"].as_i64().unwrap_or(0), s(&t["device"]), s(&t["status"]) == "working");
        let (pt_id, proj) = (agent_host.get(&aid).map(|x| x.0).unwrap_or_else(|| t["id"].as_i64().unwrap_or(0)), canonical_project_slug_from_list(&s(&t["project"]), projects_list));
        for (mut sub, _) in transcript_subagents_for(hive, &kind, &thread, &s(&t["provider"]), &dev, working) {
            let (sid, upd) = (s(&sub["id"]), sub["updated"].as_i64().unwrap_or(0));
            if sid.is_empty() || sid == thread || (s(&sub["status"]) != "working" && upd > 0 && ts.saturating_sub(upd) > SUBAGENT_LOG_WINDOW_MS) { continue; }
            for (k, v) in [("parent_task_id", json!(pt_id)), ("agent_id", json!(aid)), ("project", json!(proj)), ("title", sub["name"].clone()), ("needs_kind", json!("")), ("needs_is_error", json!(s(&sub["status"]) == "error")), ("human_required", json!(false)), ("has_pending_approval", json!(false)), ("target_task_ids", json!([]))] { sub[k] = v; }
            if sub["started_at"].as_i64().unwrap_or(0) <= 0 { sub["started_at"] = json!(upd); }
            if sub["at"].as_i64().unwrap_or(0) <= 0 { sub["at"] = json!(upd); }
            upsert_subagent(&mut list, &mut idx, sub, "", true);
        }
    }
    sort_subagents(&mut list);
    if list.len() > MAX_STATE_SUBAGENTS { list.truncate(MAX_STATE_SUBAGENTS); }
    list
}
