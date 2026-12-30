use super::cache::OBJ_CAP;
use crate::api::s;
use crate::{hive::Hive, ops};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(super) fn enrich_tasks_deps_batch(hive: &Hive, tasks: &mut [Value]) {
    let (mut parsed, mut all_ids): (Vec<Vec<i64>>, Vec<i64>) = (Vec::with_capacity(tasks.len()), Vec::new());
    for task in tasks.iter() {
        let dep_json = s(&task["depends_on_json"]);
        let deps = if task["depends_on"].as_i64().unwrap_or(0) > 0 || (!dep_json.trim().is_empty() && dep_json.trim() != "[]") { hive.task_deps(task) } else { Vec::new() };
        all_ids.extend(deps.iter().copied());
        parsed.push(deps);
    }
    all_ids.sort_unstable();
    all_ids.dedup();
    let mut info: HashMap<i64, (String, String)> = HashMap::with_capacity(all_ids.len());
    for chunk in all_ids.chunks(400) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        for r in hive.db.all(&format!("select id, title, status from tasks where id in ({in_list})"), &[]) {
            if let Some(id) = r["id"].as_i64() { info.insert(id, (s(&r["title"]).trim().to_string(), s(&r["status"]))); }
        }
    }
    for (task, deps) in tasks.iter_mut().zip(parsed) {
        if deps.is_empty() {
            task["blocked_by"] = json!([]); task["depends_on_ids"] = json!([]); task["depends_on_titles"] = json!([]); task["dropped_prereq_titles"] = json!([]);
            continue;
        }
        let (mut titles, mut dropped_titles, mut blocked_by) = (Vec::with_capacity(deps.len()), Vec::new(), Vec::new());
        for &d in &deps {
            if let Some((title, status)) = info.get(&d) {
                let lbl = if title.is_empty() { "Prerequisite".to_string() } else { title.clone() };
                if status == "dropped" { dropped_titles.push(lbl.clone()); }
                if status != "done" { blocked_by.push(d); }
                titles.push(lbl);
            } else {
                titles.push("Prerequisite".to_string());
                blocked_by.push(d);
            }
        }
        task["blocked_by"] = json!(blocked_by); task["depends_on_ids"] = json!(deps); task["depends_on_titles"] = json!(titles); task["dropped_prereq_titles"] = json!(dropped_titles);
    }
}

fn norm_named_project(raw: &str) -> String {
    let p = raw.trim();
    if ops::is_named_project(p) && !hive_protocol::is_ephemeral_workspace_dir(p) { p.to_string() } else { String::new() }
}

pub(super) fn resolve_task_session_title(task: &Value, raw_st: &str, task_count: i64, agent_proj: &HashMap<i64, String>, proj_map: &HashMap<String, String>) -> String {
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let eff = if aid > 0 { agent_proj.get(&aid).cloned().unwrap_or_default() } else { norm_named_project(&s(&task["project"])) };
    let p_lbl = if eff.is_empty() { "" } else { proj_map.get(&eff.to_ascii_lowercase()).map(String::as_str).unwrap_or("") };
    let st = crate::hive::session_naming::resolve_agent_session_title(&s(&task["agent_session_title"]), raw_st, &eff, p_lbl, task_count);
    if !st.is_empty() { st } else { raw_st.to_string() }
}

fn aid_filter(aids: &[i64], col: &str) -> String {
    if aids.is_empty() { return "1=0".into(); }
    let mut ids = aids.to_vec(); ids.sort_unstable(); ids.dedup();
    format!("{col} IN ({})", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","))
}

pub(super) fn batch_agent_task_counts(hive: &Hive, aids: &[i64]) -> (HashMap<i64, i64>, HashSet<i64>) {
    let (mut counts, mut has_ck) = (HashMap::new(), HashSet::new());
    if aids.is_empty() { return (counts, has_ck); }
    for r in hive.db.all(&format!("SELECT agent_id, sum(CASE WHEN coalesce(assignee,'agent')!='owner' THEN 1 ELSE 0 END) as n, max(CASE WHEN coalesce(mode,'worker')='checklist' THEN 1 ELSE 0 END) as ck FROM tasks WHERE {} AND status!='dropped' GROUP BY agent_id", aid_filter(aids, "agent_id")), &[]) {
        if let Some(aid) = r["agent_id"].as_i64().filter(|&id| id > 0) {
            let n = r["n"].as_i64().unwrap_or(0);
            if n > 0 { counts.insert(aid, n); }
            if r["ck"].as_i64().unwrap_or(0) > 0 { has_ck.insert(aid); }
        }
    }
    (counts, has_ck)
}

pub(super) fn canonical_agent_projects(tasks: &[Value]) -> HashMap<i64, String> {
    let mut out: HashMap<i64, String> = HashMap::new();
    for task in tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid <= 0 { continue; }
        let np = norm_named_project(&s(&task["project"]));
        if !np.is_empty() { out.entry(aid).or_insert(np); }
    }
    out
}

pub(super) fn batch_agent_session_titles(hive: &Hive, aids: &[i64]) -> HashMap<i64, String> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(&format!("SELECT agent_id, title FROM (SELECT agent_id, title, row_number() OVER (PARTITION BY agent_id ORDER BY CASE WHEN lower(trim(title)) NOT LIKE 'acknowledge server-restart%' AND lower(trim(title)) NOT LIKE 'acknowledge restart%' THEN 0 ELSE 1 END, CASE WHEN title NOT LIKE '%??%' AND substr(trim(title),-1)!='?' THEN 0 ELSE 1 END, coalesce(nullif(at,0), id) ASC, id ASC) AS rn FROM tasks WHERE {} AND coalesce(assignee,'agent')!='owner' AND coalesce(quote,'')!='Imported session' AND status!='dropped' AND title IS NOT NULL AND trim(title)!='') WHERE rn=1", aid_filter(aids, "agent_id")), &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, s(&r["title"])))).collect()
}

pub(super) fn batch_agent_call_stats(hive: &Hive, aids: &[i64]) -> HashMap<i64, (i64, i64)> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(&format!("SELECT agent_id, count(*) as total, coalesce(sum(CASE WHEN status='failed' THEN 1 ELSE 0 END), 0) as failed FROM calls WHERE {} GROUP BY agent_id", aid_filter(aids, "agent_id")), &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, (r["total"].as_i64().unwrap_or(0), r["failed"].as_i64().unwrap_or(0))))).collect()
}

pub(super) fn batch_agent_runtime(hive: &Hive, aids: &[i64]) -> HashMap<i64, (bool, String, String)> {
    if aids.is_empty() { return HashMap::new(); }
    hive.db.all(
        &format!("SELECT agent_id, is_ext, exec_tgt, edit_dev FROM (
            SELECT t.agent_id,
                   CASE WHEN coalesce(a.role,'')='external' OR (coalesce(a.role,'')='' AND coalesce(t.mode,'')='external') THEN 1 ELSE 0 END AS is_ext,
                   CASE WHEN length(r.context)<=32768 AND instr(r.context,'execution_target')>0 THEN lower(trim(coalesce(json_extract(r.context,'$.execution_target'),''))) ELSE '' END AS exec_tgt,
                   CASE WHEN length(r.context)<=32768 AND instr(r.context,'edit_on_device')>0 THEN lower(trim(coalesce(json_extract(r.context,'$.edit_on_device'),''))) ELSE '' END AS edit_dev,
                   row_number() OVER (
                       PARTITION BY t.agent_id
                       ORDER BY CASE WHEN length(r.context)<=32768 AND instr(r.context,'execution_target')>0 AND trim(coalesce(json_extract(r.context,'$.execution_target'),''))!='' THEN 0 ELSE 1 END,
                                CASE WHEN coalesce(t.mode,'worker')!='checklist' THEN 0 ELSE 1 END,
                                CASE WHEN t.status IN ('working','needs','open','queued') THEN 0 ELSE 1 END,
                                coalesce(t.updated, t.at, 0) DESC, t.id DESC
                   ) AS rn
            FROM tasks t LEFT JOIN agents a ON a.id=t.agent_id LEFT JOIN requests r ON r.id=t.request_id
            WHERE {} AND t.status!='dropped' AND coalesce(t.assignee,'agent')!='owner' AND coalesce(t.quote,'')!='Imported session'
        ) WHERE rn=1", aid_filter(aids, "t.agent_id")),
        &[],
    ).into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, (r["is_ext"].as_i64().unwrap_or(0) != 0, s(&r["exec_tgt"]), s(&r["edit_dev"]))))).collect()
}

pub(super) fn compact_state_object(mut o: Value, full: bool) -> Value {
    if full { return o; }
    let (kind, summary) = (s(&o["kind"]), hive_protocol::short(&s(&o["summary"]), 240));
    o["summary"] = json!(summary);
    if let Some(m) = o.as_object_mut() { m.remove("data_json"); m.remove("when_json"); }
    if let Some(orig) = o["origin"].as_object_mut() { for k in ["source", "context", "session_title"] { if let Some(v) = orig.get(k).and_then(Value::as_str).filter(|v| v.chars().count() > 200) { orig.insert(k.into(), json!(hive_protocol::short(v, 200))); } } }
    o["data"] = match kind.as_str() {
        "nudge" | "approval_allow" => {
            let mut out = serde_json::Map::new();
            for (k, v) in o["data"].as_object().into_iter().flatten().filter(|(k, _)| matches!(k.as_str(), "why" | "action" | "site" | "sites" | "text" | "suggestion" | "tool" | "pattern" | "task_id" | "request_id" | "_origin")) { out.insert(k.clone(), v.as_str().map_or_else(|| v.clone(), |t| json!(hive_protocol::short(t, OBJ_CAP)))); }
            Value::Object(out)
        }
        "note" => {
            let mut out = serde_json::Map::new();
            let txt = s(&o["data"]["text"]);
            out.insert("text".into(), json!(hive_protocol::short(if txt.is_empty() { &summary } else { &txt }, OBJ_CAP)));
            for k in ["task_id", "request_id", "_origin"] { if !o["data"][k].is_null() { out.insert(k.into(), o["data"][k].clone()); } }
            Value::Object(out)
        }
        "transcript" => { let txt = s(&o["data"]["text"]); json!({"text": hive_protocol::short(if txt.is_empty() { &summary } else { &txt }, OBJ_CAP)}) }
        _ => json!({"text": hive_protocol::short(&summary, OBJ_CAP)}),
    };
    o
}

pub(super) fn compact_state_rule(mut r: Value, dash: bool, include_refs: bool) -> Value {
    if s(&r["code"]).chars().count() > 160 { r["code"] = json!("1"); }
    if let Some(m) = r.as_object_mut() { for k in ["quote", "verifier_kind", "verifier_config", "last_hit", "last_ack", "at", "archived_at", "superseded_by", "active", "utility", "dry_run_json", "dry_run"] { m.remove(k); } if dash && !include_refs { m.remove("code_refs"); } }
    r
}

pub(super) fn compact_context_inject(raw: Option<&str>) -> Value {
    let Some(obj) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()).and_then(|v| v.as_object().cloned()) else { return Value::Null; };
    let mut out = serde_json::Map::new();
    if let Some(v) = obj.get("trigger").filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.trim().is_empty())) { out.insert("trigger".into(), v.clone()); }
    if let Some(v) = obj.get("note").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) { out.insert("note".into(), json!(hive_protocol::short(v, 160))); }
    if let Some(v) = obj.get("rule_ids").filter(|v| !v.is_null()) { out.insert("rule_ids".into(), v.clone()); } else if let Some(v) = obj.get("rules").filter(|v| !v.is_null()) { out.insert("rules".into(), v.clone()); }
    if let Some(v) = obj.get("count").filter(|v| !v.is_null()) { out.insert("count".into(), v.clone()); }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}

pub(super) fn sum_agent_tokens(raw: &str) -> i64 {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw.trim()) else { return 0; };
    map.values().filter_map(|v| v.get("total").and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)))).fold(0i64, |a, t| a.saturating_add(t.max(0)))
}

pub(super) fn flatten_node_meta(n: &mut Value) {
    let raw = s(&n["meta"]);
    let Some(m) = n.as_object_mut() else { return };
    m.remove("meta");
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
        for k in ["engine", "platform", "power"] {
            if let Some(v) = map.get(k).filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.is_empty())) { m.insert(k.into(), v.clone()); }
        }
    }
}

pub(super) fn strip_empty_task_fields(task: &mut Value) {
    let is_needs = s(&task["status"]) == "needs";
    let Some(m) = task.as_object_mut() else { return };
    for k in ["blocked_by", "depends_on_ids", "depends_on_titles", "dropped_prereq_titles", "waiting_subagent_ids"] { if m.get(k).and_then(Value::as_array).is_some_and(Vec::is_empty) { m.remove(k); } }
    m.remove("depends_on_json");
    for k in ["external_ref", "handoff_from", "diff_stat", "source_node", "origin", "last_log", "last_log_who", "quote"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } }
    if !is_needs { for k in ["why", "need"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } } }
    for k in ["context_inject", "clarify"] { if m.get(k).is_some_and(Value::is_null) { m.remove(k); } }
}

pub(super) fn is_system_service_task(task: &Value, raw_session_title: &str) -> bool {
    raw_session_title.starts_with("Index My Life (Incremental") || ["title", "agent_name", "session_title"].iter().any(|k| s(&task[k]).starts_with("Index My Life (Incremental"))
}
