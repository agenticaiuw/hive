//! `/api/state`, `/api/autonomy`, subagent discovery across Codex/Claude/Antigravity/child Hive tasks, and live CLI provider quotas.
use super::{all_active_rules, ok_or, rules_payload, s, task_device_label};
use crate::{args, db::now, hive::Hive, http::{Req, Res}, ops};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex, OnceLock}};

const TITLE_CAP: usize = 240; const OUTCOME_CAP: usize = 240; const WHY_CAP: usize = 320; const NEED_CAP: usize = 500; const OBJ_CAP: usize = 300; const STATE_CACHE_TTL_MS: i64 = 30_000;
type StateCacheKey = (usize, PathBuf, u64, bool, bool, bool);
struct StateCacheEntry { key: StateCacheKey, at: i64, etag: String, raw: Arc<[u8]>, gz: Option<Arc<[u8]>> }
static STATE_CACHE: OnceLock<Mutex<Vec<StateCacheEntry>>> = OnceLock::new();
fn etag_matches(req: &Req, etag: &str) -> bool { req.headers.get("if-none-match").is_some_and(|inm| inm.split(',').map(|x| x.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*")) }
fn client_wants_gzip(req: &Req) -> bool { req.peer != "cf-edge" && req.method != "HEAD" && req.headers.get("accept-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("gzip")) }
fn compress_state_gzip(raw: &[u8]) -> Option<Arc<[u8]>> {
    use std::io::Write;
    if raw.len() < 1024 { return None; }
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 4), flate2::Compression::fast());
    enc.write_all(raw).ok()?;
    enc.finish().ok().filter(|gz| gz.len() + 32 < raw.len()).map(Arc::from)
}
fn state_res(etag: &str, raw: &[u8], gz: Option<&[u8]>) -> Res {
    if let Some(b) = gz { Res::new(200, "application/json", b).header("ETag", etag).header("Content-Encoding", "gzip").header("Vary", "Accept-Encoding") } else { Res::new(200, "application/json", raw).header("ETag", etag) }
}
#[cfg(test)]
pub(super) fn shift_state_cache_timestamp_for_test(hive: &Hive, delta_ms: i64) {
    if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() { for e in g.iter_mut().filter(|e| e.key.0 == hive as *const Hive as usize && e.key.1 == hive.state) { e.at = e.at.saturating_sub(delta_ms); } }
}
pub(super) fn handle_autonomy(hive: &Hive) -> Res { Res::json(&json!({"autonomy_mode": ops::autonomy_mode(hive), "approval_policies": ops::approval_policies(hive)})) }

fn norm_named_project(raw: &str) -> String {
    let p = raw.trim();
    if ops::is_named_project(p) && !hive_protocol::is_ephemeral_workspace_dir(p) { p.to_string() } else { String::new() }
}

fn resolve_task_session_title(task: &Value, raw_st: &str, task_count: i64, agent_proj: &HashMap<i64, String>, proj_map: &HashMap<String, String>) -> String {
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let eff = if aid > 0 { agent_proj.get(&aid).cloned().unwrap_or_default() } else { norm_named_project(&s(&task["project"])) };
    let p_lbl = if eff.is_empty() { "" } else { proj_map.get(&eff.to_ascii_lowercase()).map(String::as_str).unwrap_or("") };
    let st = crate::hive::session_naming::resolve_agent_session_title(&s(&task["agent_session_title"]), raw_st, &eff, p_lbl, task_count);
    if !st.is_empty() { st } else { raw_st.to_string() }
}

fn batch_agent_task_counts(hive: &Hive) -> (HashMap<i64, i64>, std::collections::HashSet<i64>) {
    let (mut counts, mut has_ck) = (HashMap::new(), std::collections::HashSet::new());
    for r in hive.db.all(
        "SELECT agent_id, sum(CASE WHEN coalesce(assignee,'agent')!='owner' THEN 1 ELSE 0 END) as n, max(CASE WHEN coalesce(mode,'worker')='checklist' THEN 1 ELSE 0 END) as ck FROM tasks WHERE agent_id>0 AND status!='dropped' GROUP BY agent_id",
        &[],
    ) {
        if let Some(aid) = r["agent_id"].as_i64().filter(|&id| id > 0) {
            let n = r["n"].as_i64().unwrap_or(0);
            if n > 0 { counts.insert(aid, n); }
            if r["ck"].as_i64().unwrap_or(0) > 0 { has_ck.insert(aid); }
        }
    }
    (counts, has_ck)
}

fn canonical_agent_projects(tasks: &[Value]) -> HashMap<i64, String> {
    let mut out: HashMap<i64, String> = HashMap::new();
    for task in tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid <= 0 { continue; }
        let np = norm_named_project(&s(&task["project"]));
        if !np.is_empty() { out.entry(aid).or_insert(np); }
    }
    out
}

fn batch_agent_session_titles(hive: &Hive) -> HashMap<i64, String> {
    hive.db.all("SELECT agent_id, title FROM (SELECT agent_id, title, row_number() OVER (PARTITION BY agent_id ORDER BY CASE WHEN lower(trim(title)) NOT LIKE 'acknowledge server-restart%' AND lower(trim(title)) NOT LIKE 'acknowledge restart%' THEN 0 ELSE 1 END, CASE WHEN title NOT LIKE '%??%' AND substr(trim(title),-1)!='?' THEN 0 ELSE 1 END, coalesce(nullif(at,0), id) ASC, id ASC) AS rn FROM tasks WHERE agent_id>0 AND coalesce(assignee,'agent')!='owner' AND coalesce(quote,'')!='Imported session' AND status!='dropped' AND title IS NOT NULL AND trim(title)!='') WHERE rn=1", &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, s(&r["title"])))).collect()
}

fn batch_agent_call_stats(hive: &Hive) -> HashMap<i64, (i64, i64)> {
    hive.db.all("SELECT agent_id, count(*) as total, coalesce(sum(CASE WHEN status='failed' THEN 1 ELSE 0 END), 0) as failed FROM calls WHERE agent_id>0 GROUP BY agent_id", &[])
        .into_iter().filter_map(|r| Some((r["agent_id"].as_i64()?, (r["total"].as_i64().unwrap_or(0), r["failed"].as_i64().unwrap_or(0))))).collect()
}

fn batch_project_done_counts(hive: &Hive, projects: &[Value], lead_map: &HashMap<String, (i64, i64)>) -> HashMap<String, i64> {
    let rows = hive.db.all(
        "SELECT t.id, t.agent_id, trim(coalesce(t.project,'')) as project, coalesce(t.mode,'worker') as mode
         FROM tasks t
         LEFT JOIN agents a ON a.id=t.agent_id
         LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status='done'
           AND coalesce(t.quote,'')!='Imported session'
           AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!=''
           AND coalesce(a.role,'')!='subagent'
           AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
           AND (t.request_id=0 OR (
               (instr(coalesce(r.context,''), 'parent_task_id')=0 OR coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'monitor_task')=0 OR coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'handoff_from')=0 OR trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
           ))",
        &[],
    );
    let mut counts: HashMap<String, i64> = HashMap::new();
    for r in rows {
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&r["project"]), projects);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        if crate::hive::project_lead::is_named_project(&canon) && s(&r["mode"]) != "external" {
            if let Some(&(lead_aid, lead_tid)) = lead_map.get(&key) {
                let aid = r["agent_id"].as_i64().unwrap_or(0);
                let tid = r["id"].as_i64().unwrap_or(0);
                let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
                if lead_aid > 0 && lead_tid > 0 && !is_lead && tid != lead_tid { continue; }
            }
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

fn batch_project_timestamps(hive: &Hive, projects: &[Value]) -> (HashMap<String, i64>, HashMap<String, i64>) {
    let rows = hive.db.all(
        "SELECT trim(coalesce(t.project,'')) as project,
                max(coalesce(t.outcome_at,0)) as max_outcome_at,
                min(case when coalesce(t.at,0)>0 then t.at end) as min_at
         FROM tasks t
         LEFT JOIN agents a ON a.id=t.agent_id
         LEFT JOIN requests r ON r.id=t.request_id
         WHERE t.status!='dropped'
           AND coalesce(t.quote,'')!='Imported session'
           AND coalesce(t.assignee,'agent')!='owner'
           AND trim(coalesce(t.project,''))!=''
           AND coalesce(a.role,'')!='subagent'
           AND coalesce(t.mode,'worker')!='subagent'
           AND coalesce(t.title,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.name,'') NOT LIKE 'Index My Life (Incremental%'
           AND coalesce(a.session_title,'') NOT LIKE 'Index My Life (Incremental%'
           AND (t.request_id=0 OR (
               (instr(coalesce(r.context,''), 'parent_task_id')=0 OR coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'monitor_task')=0 OR coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
               AND (instr(coalesce(r.context,''), 'handoff_from')=0 OR trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
           ))
         GROUP BY trim(coalesce(t.project,''))",
        &[],
    );
    let (mut last_out, mut created): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    for r in rows {
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&r["project"]), projects);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        let mo = r["max_outcome_at"].as_i64().unwrap_or(0);
        if mo > 0 {
            let e = last_out.entry(key.clone()).or_insert(0);
            if mo > *e { *e = mo; }
        }
        if let Some(ma) = r["min_at"].as_i64().filter(|&v| v > 0) {
            created.entry(key).and_modify(|e| *e = (*e).min(ma)).or_insert(ma);
        }
    }
    (last_out, created)
}

fn batch_agent_runtime(hive: &Hive) -> HashMap<i64, (bool, String, String)> {
    hive.db.all(
        "SELECT agent_id, is_ext, exec_tgt, edit_dev FROM (
            SELECT t.agent_id,
                   CASE WHEN coalesce(a.role,'')='external' OR (coalesce(a.role,'')='' AND coalesce(t.mode,'')='external') THEN 1 ELSE 0 END AS is_ext,
                   lower(trim(coalesce(json_extract(r.context,'$.execution_target'),''))) AS exec_tgt,
                   lower(trim(coalesce(json_extract(r.context,'$.edit_on_device'),''))) AS edit_dev,
                   row_number() OVER (
                       PARTITION BY t.agent_id
                       ORDER BY CASE WHEN trim(coalesce(json_extract(r.context,'$.execution_target'),''))!='' THEN 0 ELSE 1 END,
                                CASE WHEN coalesce(t.mode,'worker')!='checklist' THEN 0 ELSE 1 END,
                                CASE WHEN t.status IN ('working','needs','open','queued') THEN 0 ELSE 1 END,
                                coalesce(t.updated, t.at, 0) DESC, t.id DESC
                   ) AS rn
            FROM tasks t
            LEFT JOIN agents a ON a.id=t.agent_id
            LEFT JOIN requests r ON r.id=t.request_id
            WHERE t.agent_id>0 AND t.status!='dropped' AND coalesce(t.assignee,'agent')!='owner' AND coalesce(t.quote,'')!='Imported session'
        ) WHERE rn=1",
        &[],
    ).into_iter().filter_map(|r| {
        let aid = r["agent_id"].as_i64()?;
        let exec_tgt = s(&r["exec_tgt"]);
        let edit_dev = s(&r["edit_dev"]);
        let is_ext = r["is_ext"].as_i64().unwrap_or(0) != 0;
        Some((aid, (is_ext, exec_tgt, edit_dev)))
    }).collect()
}

fn compact_state_object(mut o: Value, full: bool) -> Value {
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

fn compact_state_rule(mut r: Value, dash: bool, include_refs: bool) -> Value {
    if s(&r["code"]).chars().count() > 160 { r["code"] = json!("1"); }
    if let Some(m) = r.as_object_mut() { for k in ["quote", "verifier_kind", "verifier_config", "last_hit", "last_ack", "at", "archived_at", "superseded_by", "active", "utility"] { m.remove(k); } if dash && !include_refs { m.remove("code_refs"); } }
    r
}
fn compact_context_inject(raw: Option<&str>) -> Value {
    let Some(obj) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()).and_then(|v| v.as_object().cloned()) else { return Value::Null; };
    let mut out = serde_json::Map::new();
    if let Some(v) = obj.get("trigger").filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.trim().is_empty())) { out.insert("trigger".into(), v.clone()); }
    if let Some(v) = obj.get("note").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) { out.insert("note".into(), json!(hive_protocol::short(v, 160))); }
    if let Some(v) = obj.get("rule_ids").filter(|v| !v.is_null()) { out.insert("rule_ids".into(), v.clone()); } else if let Some(v) = obj.get("rules").filter(|v| !v.is_null()) { out.insert("rules".into(), v.clone()); }
    if let Some(v) = obj.get("count").filter(|v| !v.is_null()) { out.insert("count".into(), v.clone()); }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}
fn sum_agent_tokens(raw: &str) -> i64 {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw.trim()) else { return 0; };
    map.values().filter_map(|v| v.get("total").and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)))).fold(0i64, |a, t| a.saturating_add(t.max(0)))
}
fn flatten_node_meta(n: &mut Value) {
    let raw = s(&n["meta"]);
    let Some(m) = n.as_object_mut() else { return };
    m.remove("meta");
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
        for k in ["engine", "platform", "power"] {
            if let Some(v) = map.get(k).filter(|v| !v.is_null() && v.as_str().is_none_or(|t| !t.is_empty())) { m.insert(k.into(), v.clone()); }
        }
    }
}
fn strip_empty_task_fields(task: &mut Value) {
    let is_needs = s(&task["status"]) == "needs";
    let Some(m) = task.as_object_mut() else { return };
    for k in ["blocked_by", "depends_on_ids", "depends_on_titles", "dropped_prereq_titles", "waiting_subagent_ids"] { if m.get(k).and_then(Value::as_array).is_some_and(Vec::is_empty) { m.remove(k); } }
    m.remove("depends_on_json");
    for k in ["external_ref", "handoff_from", "diff_stat", "source_node", "origin", "last_log", "last_log_who", "quote"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } }
    if !is_needs { for k in ["why", "need"] { if m.get(k).is_some_and(|v| v.is_null() || v.as_str().is_some_and(str::is_empty)) { m.remove(k); } } }
    for k in ["context_inject", "clarify"] { if m.get(k).is_some_and(Value::is_null) { m.remove(k); } }
}

fn is_system_service_task(task: &Value, raw_session_title: &str) -> bool {
    raw_session_title.starts_with("Index My Life (Incremental") || ["title", "agent_name", "session_title"].iter().any(|k| s(&task[k]).starts_with("Index My Life (Incremental"))
}

pub(super) fn handle_state_popup(hive: &Hive, req: &Req) -> Res {
    let etag = format!("\"sp-{}\"", hive.state_ver());
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    let extra_ids: Vec<i64> = req.q("ids").split(',').filter_map(|x| x.trim().parse::<i64>().ok()).filter(|&n| n > 0).take(12).collect();
    let cols = r#"t.id,t.agent_id,coalesce(a.name,'') as agent_name,coalesce(a.role,'') as agent_role,coalesce(a.session_title,'') as agent_session_title,coalesce(t.mode,'worker') as mode,coalesce(t.assignee,'agent') as assignee,coalesce(t.due_at,0) as due_at,t.project,t.title,case when t.status='working' and a.status='idle' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and a.status='idle' then 'idle' else t.status end as status,substr(coalesce(t.progress,''),1,240) as progress,substr(coalesce(t.need,''),1,500) as need,substr(coalesce(t.why,''),1,320) as why,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,substr(coalesce(t.outcome,''),1,240) as outcome,coalesce(t.estimated_mins,0) as estimated_mins,coalesce(t.started_at,0) as started_at,coalesce(t.completed_at,0) as completed_at,coalesce(t.active_ms,0) as active_ms,coalesce(t.human_wait_ms,0) as human_wait_ms,coalesce(t.phase_changed_at,0) as phase_changed_at,t.updated,coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0) as parent_task_id,coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from,coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node,substr(l.text,1,240) as last_log,l.who as last_log_who from tasks t left join agents a on a.id=t.agent_id left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done') and text not like '%{"%' order by id desc limit 1)"#;
    let mut tasks = hive.db.all(&format!("select {cols} where coalesce(t.quote,'')!='Imported session' and coalesce(t.mode,'worker')!='checklist' and coalesce(t.assignee,'agent')!='owner' and coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0)=0 and t.status in ('working','open','needs','waiting_on') order by case when t.status='needs' then 0 else 1 end, t.updated desc, t.id desc limit 24"), &[]);
    let mut seen_agents = std::collections::HashSet::new();
    tasks.retain(|t| { let aid = t["agent_id"].as_i64().unwrap_or(0); aid == 0 || seen_agents.insert(aid) });
    for eid in &extra_ids { if !tasks.iter().any(|t| t["id"].as_i64() == Some(*eid)) { if let Some(row) = hive.db.get(&format!("select {cols} where t.id=? and t.status!='dropped'"), args!(*eid)) { tasks.push(row); } } }
    let (agent_counts, session_titles) = if tasks.is_empty() { (HashMap::new(), HashMap::new()) } else { (batch_agent_task_counts(hive).0, batch_agent_session_titles(hive)) };
    let mut projects_list = ops::list_projects(hive);
    let lead_map = crate::hive::project_lead::annotate_projects_with_leads(hive, &mut projects_list);
    let proj_map: HashMap<String, String> = projects_list.iter().map(|p| (s(&p["slug"]).to_ascii_lowercase(), s(&p["title"]))).collect();
    let agent_canon_proj = canonical_agent_projects(&tasks);
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let raw_st = if aid > 0 { session_titles.get(&aid).cloned().unwrap_or_else(|| s(&task["title"])) } else { s(&task["title"]) };
        let task_count = if aid > 0 { agent_counts.get(&aid).copied().unwrap_or(0) } else if s(&task["assignee"]) == "owner" { 0 } else { 1 };
        task["session_title"] = json!(resolve_task_session_title(task, &raw_st, task_count, &agent_canon_proj, &proj_map));
        if let Some(m) = task.as_object_mut() { m.remove("agent_session_title"); }
        for (key, cap) in [("progress", 240usize), ("last_log", 240), ("need", NEED_CAP), ("outcome", OUTCOME_CAP)] { if let Some(text) = task[key].as_str() { task[key] = json!(hive_protocol::short(ops::summary_text(text), cap)); } }
        task["origin"] = json!(hive_protocol::task_origin_label(&s(&task["source_node"])));
        let is_sub_row = task["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&task["agent_role"]) == "subagent" || s(&task["mode"]) == "subagent";
        let tid = task["id"].as_i64().unwrap_or(0);
        let has_apr = ops::has_pending_approval(hive, aid, tid);
        let eff_nk = if has_apr { "owner" } else { ops::row_needs_kind(task, is_sub_row) };
        task["needs_is_error"] = json!(ops::is_needs_error_row(task));
        task["needs_kind"] = json!(eff_nk);
        task["has_pending_approval"] = json!(has_apr);
        task["human_required"] = json!(s(&task["status"]) == "needs" && (has_apr || eff_nk == "owner"));
        task["is_system_service"] = json!(is_system_service_task(task, &raw_st));
    }
    crate::hive::project_lead::annotate_tasks_with_project_leads(&mut tasks, &projects_list, &lead_map);
    tasks.retain(|t| t["is_subagent"] != true || extra_ids.contains(&t["id"].as_i64().unwrap_or(0)));
    crate::hive::session_naming::disambiguate_session_titles(&mut tasks);
    let ts = now();
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut tasks, ts);
    Res::json(&json!({"now": ts, "tasks": tasks, "approvals": ops::list_approvals(hive, "pending")})).header("ETag", &etag)
}

pub(super) fn handle_state(hive: &Hive, req: &Req) -> Res {
    let (dash, refs, full_objs) = (req.q("view") == "dashboard", req.q("include_refs") == "1", req.q("full_objects") == "1");
    let ver = hive.state_ver();
    let etag = format!("\"s-{ver}-{}-{}-{}\"", usize::from(dash), usize::from(refs), usize::from(full_objs));
    if etag_matches(req, &etag) { return Res::new(304, "application/json", "").header("ETag", &etag); }
    let (wants_gzip, cacheable) = (client_wants_gzip(req), hive.state.join("hive.db").is_file());
    let cache_key: StateCacheKey = (hive as *const Hive as usize, hive.state.clone(), ver, dash, refs, full_objs);
    if cacheable {
        let cur = now();
        let hit = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().ok().and_then(|g| {
            g.iter().find(|e| e.key == cache_key && cur.saturating_sub(e.at) < STATE_CACHE_TTL_MS).map(|e| (e.etag.clone(), Arc::clone(&e.raw), e.gz.clone()))
        });
        if let Some((cached_etag, raw, cached_gz)) = hit {
            let gz = if wants_gzip {
                cached_gz.or_else(|| {
                    let built = compress_state_gzip(&raw)?;
                    if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() { if let Some(e) = g.iter_mut().find(|e| e.key == cache_key) { e.gz = Some(Arc::clone(&built)); } }
                    Some(built)
                })
            } else { None };
            return state_res(&cached_etag, &raw, gz.as_deref());
        }
    }
    let planning_folders = hive.planning_folders();
    let mut projects_list = ops::list_projects(hive);
    let archived_projects = ops::archived_project_keys(hive);
    let lead_map = crate::hive::project_lead::annotate_projects_with_leads(hive, &mut projects_list);
    let mut tasks = hive.db.all(r#"select t.id,t.request_id,t.project,substr(coalesce(t.title,''),1,256) as title,substr(coalesce(t.quote,''),1,240) as quote,t.nodes,t.level,case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')!='checklist' then 'idle' else t.status end as status,t.agent_id,coalesce(a.role,'') as agent_role,coalesce(a.kind,'') as agent_kind,coalesce(a.name,'') as agent_name,coalesce(a.session_title,'') as agent_session_title,coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model,coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort,substr(coalesce(t.outcome,''),1,240) as outcome,length(coalesce(t.outcome,'')) as outcome_len,case when length(trim(coalesce(t.outcome_html,'')))>0 then 1 else 0 end as has_outcome_html,case when length(trim(coalesce(t.outcome_diff,'')))>0 then 1 else 0 end as has_outcome_diff,(select count(*) from task_outcome_revisions orv where orv.task_id=t.id) as outcome_rev_count,case when length(trim(coalesce(t.controls_json,'')))>0 then 1 else 0 end as has_controls,substr(coalesce(t.why,''),1,320) as why,substr(coalesce(t.need,''),1,500) as need,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,t.at,t.updated,coalesce(t.outcome_at,0) as outcome_at,coalesce(t.reviewed_at,0) as reviewed_at,coalesce(t.checked_at,0) as checked_at,coalesce(t.checked_log_id,0) as checked_log_id,coalesce(t.pinned,0) as pinned,(select count(*) from log ml where ml.task_id=t.id and ml.id>max(coalesce(t.checked_log_id,0), coalesce((select max(ol.id) from log ol where ol.task_id=t.id and ol.who='owner'),0)) and ml.who in ('agent','done','needs you','handoff') and ml.text not like '%{"%') as unread_updates,case when t.agent_id>0 and coalesce(a.role,'')='external' and coalesce(a.status,'')!='working' then (select count(*) from messages pm where pm.to_agent=t.agent_id and pm.kind='inbox' and pm.seen=0 and pm.at >= (strftime('%s','now')*1000 - 86400000)) else 0 end as pending_inbox_count,t.every,t.depends_on,coalesce(t.depends_on_json,'') as depends_on_json,coalesce(t.follows_up_id,0) as follows_up_id,coalesce(t.thread_root_id,0) as thread_root_id,coalesce(t.estimated_mins,0) as estimated_mins,coalesce(t.started_at,0) as started_at,coalesce(t.completed_at,0) as completed_at,coalesce(t.active_ms,0) as active_ms,coalesce(t.human_wait_ms,0) as human_wait_ms,coalesce(t.phase_changed_at,0) as phase_changed_at,coalesce(t.assignee,'agent') as assignee,coalesce(t.due_at,0) as due_at,t.continue_agent,t.external_ref,substr(coalesce(t.progress,''),1,240) as progress,t.provider,coalesce(t.mode,'worker') as mode,case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view,coalesce(t.view_rev,0) as view_rev,coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0) as parent_task_id,coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from,coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node,(select count(*) from log where task_id=t.id and who='check' and lower(text) like 'pass%') as checks_passed,(select count(*) from log where task_id=t.id and who='check' and lower(text) not like 'pass%') as checks_failed,substr(coalesce((select text from log where task_id=t.id and who='diff' order by id desc limit 1),''),1,240) as diff_stat,(select text from log where task_id=t.id and who='context' order by id desc limit 1) as context_inject,(select max(id) from log where task_id=t.id and agent_id>0 and who in ('agent','done','needs you')) as latest_message,substr(l.text,1,240) as last_log,l.who as last_log_who from tasks t left join agents a on a.id=t.agent_id left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done') and text not like '%{"%' order by id desc limit 1) where coalesce(t.quote,'')!='Imported session' and t.status!='dropped' and (t.status!='done' or coalesce(t.pinned,0)=1 or t.id in (with active_agents as (select distinct agent_id from tasks where agent_id>0 and status!='dropped' and (status!='done' or updated > (strftime('%s','now')*1000 - 7*86400000)) union select lead_agent_id from projects where coalesce(lead_agent_id,0)>0), capped_done as (select id from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='subagent' and agent_id in (select agent_id from active_agents) and (coalesce(reviewed_at,0) <= 0 or coalesce(reviewed_at,0) < coalesce(updated,0)) union select id from (select id, row_number() over (partition by agent_id order by updated desc, id desc) as rn from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='subagent' and agent_id in (select agent_id from active_agents) and coalesce(reviewed_at,0) > 0 and coalesce(reviewed_at,0) >= coalesce(updated,0)) where rn <= 15) select id from capped_done) or t.id in (select max(id) from tasks where status='done' and coalesce(mode,'worker')!='checklist' and coalesce(quote,'')!='Imported session' group by case when agent_id>0 then 'a'||agent_id else 't'||id end order by max(updated) desc, max(id) desc limit 40)) order by t.id desc"#, &[]);
    if !archived_projects.is_empty() {
        tasks.retain(|t| {
            let raw = s(&t["project"]).trim().to_ascii_lowercase();
            let norm = crate::db::canonical_folder(&s(&t["project"])).trim_end_matches('/').to_ascii_lowercase();
            !archived_projects.contains(&raw) && (norm.is_empty() || !archived_projects.contains(&norm))
        });
    }
    let ((agent_counts, agents_with_checklists), session_titles, call_stats, proj_done_counts, agent_runtime) = (batch_agent_task_counts(hive), batch_agent_session_titles(hive), batch_agent_call_stats(hive), batch_project_done_counts(hive, &projects_list, &lead_map), batch_agent_runtime(hive));
    let (db_proj_last_outcome, db_proj_created) = batch_project_timestamps(hive, &projects_list);
    let mut nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
    for n in &mut nodes {
        n["online"] = json!(crate::hive::node_online(n));
        flatten_node_meta(n);
    }
    let pending_approvals = ops::list_approvals(hive, "pending");
    let pending_apr_tasks: std::collections::HashSet<i64> = pending_approvals.iter().filter_map(|a| a["task_id"].as_i64()).filter(|&id| id > 0).collect();
    let pending_apr_agents: std::collections::HashSet<i64> = pending_approvals.iter().filter_map(|a| a["agent_id"].as_i64()).filter(|&id| id > 0).collect();
    let proj_map: HashMap<String, String> = projects_list.iter().map(|p| (s(&p["slug"]).to_ascii_lowercase(), s(&p["title"]))).collect();
    let agent_canon_proj = canonical_agent_projects(&tasks);
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let raw_st = if aid > 0 { session_titles.get(&aid).cloned().unwrap_or_else(|| s(&task["title"])) } else { s(&task["title"]) };
        let task_count = if aid > 0 { agent_counts.get(&aid).copied().unwrap_or(0) } else if s(&task["assignee"]) == "owner" { 0 } else { 1 };
        let (tool_calls, tool_errors) = if aid > 0 { call_stats.get(&aid).copied().unwrap_or((0, 0)) } else { (0, 0) };
        task["tool_calls"] = json!(tool_calls);
        task["tool_errors"] = json!(tool_errors);
        task["session_title"] = json!(resolve_task_session_title(task, &raw_st, task_count, &agent_canon_proj, &proj_map));
        if let Some(m) = task.as_object_mut() { m.remove("agent_session_title"); }
        if let Some(title) = task["title"].as_str().filter(|t| t.chars().count() > TITLE_CAP) { task["title"] = json!(hive_protocol::short(title, TITLE_CAP)); }
        let (is_ck, out_len, raw_out, rev_count) = (s(&task["mode"]) == "checklist", task["outcome_len"].as_i64().unwrap_or(0), s(&task["outcome"]), task["outcome_rev_count"].as_i64().unwrap_or(0));
        let has_rich = task["has_outcome_html"].as_i64().unwrap_or(0) != 0 || task["has_outcome_diff"].as_i64().unwrap_or(0) != 0 || task["has_controls"].as_i64().unwrap_or(0) != 0;
        let clean_out = if is_ck { raw_out.clone() } else { ops::summary_text(&raw_out).to_owned() };
        task["outcome"] = json!(hive_protocol::short(&clean_out, OUTCOME_CAP));
        task["outcome_complete"] = json!(out_len <= OUTCOME_CAP as i64 && !has_rich && rev_count == 0 && (is_ck || clean_out.len() == raw_out.trim().len()));
        if let Some(m) = task.as_object_mut() { m.remove("outcome_len"); m.remove("has_controls"); }
        for (key, cap) in [("progress", 240usize), ("last_log", 240), ("need", NEED_CAP)] { if let Some(text) = task[key].as_str() { task[key] = json!(hive_protocol::short(ops::summary_text(text), cap)); } }
        if let Some(w) = task["why"].as_str() { task["why"] = json!(hive_protocol::short(w.trim(), WHY_CAP)); }
        let (sess_ext, exec_tgt, edit_dev) = if aid > 0 { agent_runtime.get(&aid).cloned().unwrap_or((false, String::new(), String::new())) } else { (false, String::new(), String::new()) };
        let eff_ext = if aid > 0 && !s(&task["agent_role"]).trim().is_empty() { s(&task["agent_role"]).trim() == "external" } else { s(&task["mode"]).trim() == "external" || sess_ext };
        task["session_is_external"] = json!(eff_ext);
        if !exec_tgt.is_empty() { task["execution_target"] = json!(exec_tgt); }
        if !edit_dev.is_empty() { task["edit_on_device"] = json!(edit_dev); }
        task["device"] = json!(task_device_label(task, &nodes)); task["origin"] = json!(hive_protocol::task_origin_label(&s(&task["source_node"])));
        let dep_json = s(&task["depends_on_json"]);
        let dep_json = dep_json.trim();
        if task["depends_on"].as_i64().unwrap_or(0) > 0 || (!dep_json.is_empty() && dep_json != "[]") { ops::enrich_task_deps(hive, task); }
        let (is_err, tid) = (ops::is_needs_error_row(task), task["id"].as_i64().unwrap_or(0));
        let is_sub_row = task["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&task["agent_role"]) == "subagent" || s(&task["mode"]) == "subagent";
        let has_apr = (tid > 0 && pending_apr_tasks.contains(&tid)) || (aid > 0 && pending_apr_agents.contains(&aid));
        let eff_nk = if has_apr { "owner" } else { ops::row_needs_kind(task, is_sub_row) };
        task["needs_is_error"] = json!(is_err);
        task["needs_kind"] = json!(eff_nk);
        task["human_required"] = json!(s(&task["status"]) == "needs" && eff_nk == "owner");
        task["is_system_service"] = json!(is_system_service_task(task, &raw_st)); task["has_custom_view"] = json!(task["has_view"] == 1); task["has_pending_approval"] = json!(has_apr);
        if s(&task["status"]) == "needs" {
            if has_apr { task["clarify"] = Value::Null; task["workspace_decision"] = json!(false); } else {
                task["clarify"] = ops::open_clarify_for(hive, tid);
                if !is_err {
                    task["has_view"] = json!(1);
                    if let Some(row) = hive.db.get("select agent_id,updated,view_html,view_state from tasks where id=?", args!(tid)) {
                        let custom = crate::db::catchup_view::custom_task_view(hive, &row);
                        task["has_custom_view"] = json!(!custom.trim().is_empty());
                        task["workspace_decision"] = json!(crate::db::catchup_view::needs_decision(&custom, &s(&row["view_state"]), &task["clarify"]));
                    }
                }
            }
        }
        task["context_inject"] = compact_context_inject(task["context_inject"].as_str());
    }
    crate::hive::project_lead::annotate_tasks_with_project_leads(&mut tasks, &projects_list, &lead_map);
    let mut working_ck_agents: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for task in &tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 && s(&task["mode"]) == "checklist" && s(&task["status"]) == "working" && s(&task["assignee"]) != "owner" && task["is_subagent"] != true {
            working_ck_agents.insert(aid);
        }
    }
    for task in &mut tasks {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        let mode = s(&task["mode"]);
        let is_root = aid > 0
            && s(&task["assignee"]) != "owner"
            && task["is_subagent"] != true
            && ((!matches!(mode.as_str(), "checklist" | "external") && agents_with_checklists.contains(&aid))
                || (mode == "external" && s(&task["status"]) == "working" && working_ck_agents.contains(&aid)));
        task["is_session_root"] = json!(is_root);
    }
    // Enforce strict 1:1 subagent-to-In-progress parity on visible checklist tasks.
    let ts_cap = now();
    let mut working_by_agent: HashMap<i64, Vec<(usize, bool, i64, i64)>> = HashMap::new();
    for (idx, task) in tasks.iter().enumerate() {
        let aid = task["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 && s(&task["mode"]) == "checklist" && s(&task["status"]) == "working" && s(&task["assignee"]) != "owner" && task["is_subagent"] != true && task["is_session_root"] != true {
            let tid = task["id"].as_i64().unwrap_or(0);
            if !hive.has_active_task_subagent(tid, ts_cap) {
                let backed = hive.live_subagent_for_target_task(tid, 0, true).is_some();
                working_by_agent.entry(aid).or_default().push((idx, backed, task["updated"].as_i64().unwrap_or(0).max(task["started_at"].as_i64().unwrap_or(0)), tid));
            }
        }
    }
    for (aid, mut rows) in working_by_agent {
        let cap = hive.checklist_working_cap(aid);
        if rows.len() <= cap { continue; }
        rows.sort_by_key(|&(_, backed, act, tid)| std::cmp::Reverse((backed, act, tid)));
        for &(idx, _, _, _) in rows.iter().skip(cap) { tasks[idx]["status"] = json!("open"); }
    }
    // Sidebar unread_done_count must strictly match the visible non-subagent, non-owner, non-system, non-session-root done tasks returned in `tasks`.
    let (mut visible_done_counts, mut visible_unread_counts): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    let (mut visible_last_outcome, mut visible_created): (HashMap<String, i64>, HashMap<String, i64>) = (HashMap::new(), HashMap::new());
    for task in &tasks {
        if s(&task["assignee"]) == "owner" || task["is_subagent"] == true || task["is_system_service"] == true { continue; }
        let canon = crate::hive::project_lead::canonical_project_slug_from_list(&s(&task["project"]), &projects_list);
        if canon.is_empty() { continue; }
        let key = canon.to_ascii_lowercase();
        let oa = task["outcome_at"].as_i64().unwrap_or(0);
        if oa > 0 { visible_last_outcome.entry(key.clone()).and_modify(|e| *e = (*e).max(oa)).or_insert(oa); }
        if let Some(at_v) = task["at"].as_i64().filter(|&v| v > 0) {
            visible_created.entry(key.clone()).and_modify(|e| *e = (*e).min(at_v)).or_insert(at_v);
        }
        if s(&task["status"]) != "done" || task["is_session_root"] == true { continue; }
        *visible_done_counts.entry(key.clone()).or_insert(0) += 1;
        let (reviewed, updated) = (task["reviewed_at"].as_i64().unwrap_or(0), task["updated"].as_i64().unwrap_or(0));
        if !(reviewed > 0 && reviewed >= updated) { *visible_unread_counts.entry(key).or_insert(0) += 1; }
    }
    for p in &mut projects_list {
        let key = s(&p["slug"]).trim().to_ascii_lowercase();
        let vis_done = visible_done_counts.get(&key).copied().unwrap_or(0);
        p["done_count"] = json!(proj_done_counts.get(&key).copied().unwrap_or(0).max(vis_done));
        p["unread_done_count"] = json!(visible_unread_counts.get(&key).copied().unwrap_or(0));
        let last_out = visible_last_outcome.get(&key).copied().unwrap_or(0).max(db_proj_last_outcome.get(&key).copied().unwrap_or(0));
        p["last_outcome_at"] = json!(last_out);
        let created_at = match (
            visible_created.get(&key).copied().filter(|&v| v > 0),
            db_proj_created.get(&key).copied().filter(|&v| v > 0),
        ) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => p["updated"].as_i64().unwrap_or(0),
        };
        p["created_at"] = json!(created_at);
    }
    crate::hive::session_naming::disambiguate_session_titles(&mut tasks);
    let ts = now();
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut tasks, ts);
    for task in &mut tasks { strip_empty_task_fields(task); }
    let mut agents = hive.db.all("select a.id,a.task_id,a.kind,a.role,a.name,a.status,a.at,a.updated,a.model,a.effort,a.usage,case when t.title is null then null else substr(t.title,1,256) end as title from agents a left join tasks t on t.id=a.task_id where (a.kind!='claude' or exists (select 1 from tasks real where real.agent_id=a.id and coalesce(real.quote,'')!='Imported session' and coalesce(real.assignee,'agent')!='owner')) and (a.status in ('working','idle') or exists (select 1 from tasks q where q.agent_id=a.id and coalesce(q.assignee,'agent')!='owner' and q.status in ('queued','waiting_on'))) order by a.id desc", &[]);
    for a in &mut agents {
        let tokens = sum_agent_tokens(&s(&a["usage"]));
        if let Some(m) = a.as_object_mut() { m.remove("usage"); m.insert("tokens".into(), json!(tokens)); }
        if let Some(title) = a["title"].as_str().filter(|t| t.chars().count() > TITLE_CAP) { a["title"] = json!(hive_protocol::short(title, TITLE_CAP)); }
    }
    let always_on = if dash { crate::db::manager::always_on_agents_summary(hive) } else { crate::db::manager::always_on_agents(hive) };
    let objs = |kind: &str, st: &str, lim: i64, full: bool| -> Vec<Value> { ops::list_objects(hive, kind, "", st, "", lim).into_iter().map(|o| compact_state_object(o, full)).collect() };
    let body = serde_json::to_vec(&json!({
        "version": hive.version, "planning": !planning_folders.is_empty(), "planning_folders": planning_folders, "projects": projects_list, "locks": hive.locks(), "now": ts,
        "always_on_agents": always_on, "specialists": crate::db::specialists::list_specialists(hive),
        "developer_mode": hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[]).is_some_and(|r| r["e"] == 1 || r["e"] == true),
        "tasks": tasks, "approvals": pending_approvals, "auto_allows": objs("approval_allow", "open", 40, false), "approval_policies": ops::approval_policies(hive), "autonomy_mode": ops::autonomy_mode(hive),
        "rules": rules_payload(hive, all_active_rules(hive), "", "", refs).into_iter().map(|r| compact_state_rule(r, dash, refs)).collect::<Vec<_>>(),
        "objects": objs("", "", 60, full_objs), "nudges": objs("nudge", "open", 6, false), "object_kinds": ops::object_kinds_summary(hive), "apps": ops::list_apps(hive),
        "agents": agents, "nodes": nodes, "requests": if dash { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
    })).unwrap_or_default();
    let raw: Arc<[u8]> = Arc::from(body);
    let gz = if wants_gzip { compress_state_gzip(&raw) } else { None };
    if cacheable && hive.state_ver() == ver {
        if let Ok(mut g) = STATE_CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() {
            g.retain(|e| !(e.key.0 == cache_key.0 && e.key.1 == cache_key.1 && e.key.3 == dash && e.key.4 == refs && e.key.5 == full_objs) && ts.saturating_sub(e.at) < STATE_CACHE_TTL_MS);
            if g.len() >= 8 { g.remove(0); }
            g.push(StateCacheEntry { key: cache_key, at: ts, etag: etag.clone(), raw: Arc::clone(&raw), gz: gz.clone() });
        }
    }
    state_res(&etag, &raw, gz.as_deref())
}

fn codex_homes(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![hive.state.join("codex")];
    for (k, v) in crate::setup::engine_env(&hive.state, "codex") { if k == "CODEX_HOME" && !v.is_empty() { dirs.insert(0, std::path::PathBuf::from(v)); } }
    if let Ok(home) = std::env::var("HOME") { dirs.push(std::path::PathBuf::from(home).join(".codex")); }
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter().filter(|d| d.is_dir() && seen.insert(d.clone())).collect()
}
fn is_generic_sub_summary(v: &str) -> bool { matches!(v.trim().to_ascii_lowercase().as_str(), "" | "completed" | "inprogress" | "in_progress" | "running" | "working" | "done" | "pending" | "closed") }

pub(super) fn subagent_tail_activity(path: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let (len, mut buf) = (f.metadata().map(|m| m.len()).unwrap_or(0), Vec::new());
    if len == 0 || f.seek(SeekFrom::Start(len.saturating_sub(131_072))).is_err() || f.read_to_end(&mut buf).is_err() { return String::new(); }
    for line in String::from_utf8_lossy(&buf).lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let payload = if v["payload"].is_object() { &v["payload"] } else { &v };
        if payload["type"].as_str().is_some_and(|t| t == "agent_message" || (t == "message" && s(&payload["role"]) == "assistant")) {
            let msg = payload["message"].as_str().map(str::to_string).unwrap_or_else(|| payload["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" "));
            if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
        }
        if v["type"] == "assistant" { for b in v["message"]["content"].as_array().into_iter().flatten().rev().filter(|b| b["type"] == "text") { if let Some(clean) = s(&b["text"]).lines().map(str::trim).find(|l| !l.is_empty()) { return hive_protocol::short(clean, 140); } } }
        if v["type"] == "PLANNER_RESPONSE" {
            if let Some(clean) = s(&v["content"]).lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            for tc in v["tool_calls"].as_array().into_iter().flatten().rev().filter(|tc| tc["name"] == "send_message") {
                let msg = ["Message", "message"].iter().map(|k| unquote_arg(&tc["args"][*k])).find(|x| !x.is_empty()).unwrap_or_default();
                if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            }
        }
    }
    String::new()
}

pub(crate) fn codex_subagents_in(codex_dir: &std::path::Path, parent: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut dbs: Vec<_> = std::fs::read_dir(codex_dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("state_") && n.ends_with(".sqlite"))).collect();
    dbs.sort();
    let Some(conn) = dbs.pop().and_then(|p| rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()) else { return vec![] };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(400));
    let Ok(mut stmt) = conn.prepare("WITH RECURSIVE sub(cid,d) AS (SELECT child_thread_id,1 FROM thread_spawn_edges WHERE parent_thread_id=?1 UNION SELECT e.child_thread_id,s.d+1 FROM thread_spawn_edges e JOIN sub s ON e.parent_thread_id=s.cid WHERE s.d<4) SELECT t.id,coalesce(t.agent_nickname,''),coalesce(t.agent_role,''),coalesce(t.title,''),coalesce(t.first_user_message,''),coalesce(t.preview,''),coalesce(t.model,''),coalesce(t.reasoning_effort,''),coalesce(t.updated_at_ms,t.updated_at*1000,0),coalesce(t.rollout_path,''),coalesce((SELECT status FROM thread_spawn_edges WHERE child_thread_id=t.id LIMIT 1),'') FROM threads t WHERE t.id IN (SELECT cid FROM sub) OR (t.id!=?1 AND instr(coalesce(t.source,''),?1)>0) ORDER BY coalesce(t.updated_at_ms,t.updated_at*1000,0) DESC LIMIT 32") else { return vec![] };
    let Ok(rows) = stmt.query_map([parent], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,i64>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?))) else { return vec![] };
    rows.flatten().map(|(id, nick, role, title, first, prev, model, eff, updated, rp, edge)| {
        let rc = if matches!(role.trim(), "" | "default") { "" } else { role.trim() };
        let name = if !nick.is_empty() && !rc.is_empty() { format!("{nick} ({rc})") } else if !nick.is_empty() { nick } else if !title.is_empty() { hive_protocol::short(&title, 72) } else if !first.is_empty() && !first.starts_with("You are a Hive worker") { hive_protocol::short(first.lines().next().unwrap_or(&first), 72) } else { format!("Subagent {}", hive_protocol::short(&id, 10)) };
        let (st, path) = (if !working || edge == "closed" || now() - updated >= 120_000 { "done" } else { "working" }, std::path::PathBuf::from(&rp));
        let live = if path.is_file() { subagent_tail_activity(&path) } else { String::new() };
        let sum = if !live.is_empty() { live.clone() } else if !is_generic_sub_summary(&prev) { hive_protocol::short(prev.trim(), 200) } else if !title.is_empty() && !title.starts_with("You are a Hive worker") { hive_protocol::short(title.trim(), 160) } else { String::new() };
        let prompt_clean = if first.trim().starts_with("You are a Hive worker") { String::new() } else { hive_protocol::short(first.trim(), 240) };
        (json!({"id":id,"kind":"inner","task_id":0,"name":name,"status":st,"model":model,"effort":eff,"has_history":!rp.is_empty() && path.is_file(),"prompt":prompt_clean,"summary":sum,"activity":live,"device":device,"updated":updated}), path)
    }).collect()
}

fn claude_subagents_in(home: &std::path::Path, sid: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut out = vec![];
    for proj in std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten() {
        for ent in std::fs::read_dir(proj.path().join(sid).join("subagents")).into_iter().flatten().flatten() {
            let p = ent.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()).filter(|_| p.extension().and_then(|e| e.to_str()) == Some("jsonl")) else { continue };
            let updated = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = subagent_tail_activity(&p);
            out.push((json!({"id":stem,"kind":"inner","task_id":0,"name":stem,"status":if working && now()-updated<120_000 {"working"} else {"done"},"model":"","effort":"","has_history":true,"prompt":"","summary":live,"activity":live,"device":device,"updated":updated}), p));
        }
    }
    out
}

fn unquote_arg(v: &Value) -> String { let raw = s(v); serde_json::from_str::<String>(&raw).unwrap_or(raw).trim().to_string() }
fn agy_arg_triple(a: &Value) -> (String, String, String) {
    let pick = |ks: &[&str]| ks.iter().map(|k| unquote_arg(&a[*k])).find(|x| !x.is_empty()).unwrap_or_default();
    let m = pick(&["Model", "model"]);
    (pick(&["Role", "role", "TypeName"]), pick(&["Prompt", "prompt"]), if m.eq_ignore_ascii_case("inherit") { String::new() } else { m })
}
fn agy_transcript_file(root: &std::path::Path, cid: &str) -> std::path::PathBuf {
    let logs = root.join(cid).join(".system_generated/logs");
    let full = logs.join("transcript_full.jsonl");
    if full.is_file() { full } else { logs.join("transcript.jsonl") }
}
fn canonical_unique_dirs(dirs: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new());
    for d in dirs { if let Ok(c) = std::fs::canonicalize(d) { if c.is_dir() && seen.insert(c.clone()) { out.push(c); } } }
    out
}
type AgySubCacheEntry = (u128, u64, i64, Vec<(Value, PathBuf)>);
static AGY_SUB_CACHE: OnceLock<Mutex<HashMap<PathBuf, AgySubCacheEntry>>> = OnceLock::new();
pub(super) fn agy_subagents_in_dirs(dirs: &[std::path::PathBuf], conv_id: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    use std::io::{BufRead, BufReader};
    if conv_id.is_empty() { return vec![]; }
    let (unique_dirs, ts) = (canonical_unique_dirs(dirs), now());
    for root in &unique_dirs {
        let tx_path = agy_transcript_file(root, conv_id);
        let Ok(meta) = std::fs::metadata(&tx_path) else { continue };
        let (canon_tx, mtime_ns, file_len) = (std::fs::canonicalize(&tx_path).unwrap_or(tx_path), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), meta.len());
        let cache = AGY_SUB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some((_, _, cached_at, mut entries)) = cache.lock().ok().and_then(|g| g.get(&canon_tx).filter(|(mt, fl, _, _)| *mt == mtime_ns && *fl == file_len).cloned()) {
            let stale = ts.saturating_sub(cached_at) >= 3_000;
            for (entry, child_tx) in &mut entries {
                if stale {
                    let upd = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                    let live = if child_tx.is_file() { subagent_tail_activity(child_tx) } else { String::new() };
                    entry["updated"] = json!(upd); entry["has_history"] = json!(child_tx.is_file()); entry["summary"] = json!(live.clone()); entry["activity"] = json!(live);
                }
                let upd = entry["updated"].as_i64().unwrap_or(0);
                entry["status"] = json!(if working && upd > 0 && ts - upd < 120_000 { "working" } else { "done" });
                entry["device"] = json!(device);
            }
            if stale { if let Ok(mut g) = cache.lock() { g.insert(canon_tx, (mtime_ns, file_len, ts, entries.clone())); } }
            return entries;
        }
        let Ok(f) = std::fs::File::open(&canon_tx) else { continue };
        let (mut out, mut seen) = (vec![], std::collections::HashSet::new());
        let mut push_sub = |cid: String, (role, prompt, model): (String, String, String)| {
            if cid.is_empty() || cid == conv_id || !seen.insert(cid.clone()) { return; }
            let (name, child_tx) = (if role.is_empty() { format!("Subagent {}", hive_protocol::short(&cid, 10)) } else { hive_protocol::short(&role, 72) }, agy_transcript_file(root, &cid));
            let updated = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = if child_tx.is_file() { subagent_tail_activity(&child_tx) } else { String::new() };
            out.push((json!({"id":cid,"kind":"inner","task_id":0,"name":name,"status":if working && updated > 0 && ts - updated < 120_000 {"working"} else {"done"},"model":model,"effort":"","has_history":child_tx.is_file(),"prompt":hive_protocol::short(&prompt, 16_000),"summary":live,"activity":live,"device":device,"updated":updated}), child_tx));
        };
        let (mut r, mut line, mut pending) = (BufReader::new(f), String::new(), std::collections::VecDeque::<(String, String, String)>::new());
        while r.read_line(&mut line).unwrap_or(0) > 0 {
            if line.contains("invoke_subagent") {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if v["type"] == "PLANNER_RESPONSE" { pending.clear(); for tc in v["tool_calls"].as_array().into_iter().flatten().filter(|tc| tc["name"] == "invoke_subagent") { pending.push_back(agy_arg_triple(&tc["args"])); } }
                    else { let cid = ["conversation_id", "conversationId", "subagent_conversation_id"].iter().map(|k| s(&v[k])).chain(["conversation_id", "conversationId"].iter().map(|k| s(&v["result"][k]))).find(|x| !x.is_empty() && x != conv_id).unwrap_or_default(); push_sub(cid, agy_arg_triple(if v["arguments"].is_object() { &v["arguments"] } else if v["args"].is_object() { &v["args"] } else { &v })); }
                }
            } else if line.contains("Created the following subagent:") {
                if let Some(cid) = serde_json::from_str::<Value>(&line).ok().and_then(|v| s(&v["content"]).split("Created the following subagent:").nth(1).and_then(|a| a.find('{').and_then(|si| a[si..].find('}').and_then(|ei| serde_json::from_str::<Value>(&a[si..=si + ei]).ok()))).and_then(|o| ["conversationId", "conversation_id"].iter().map(|k| s(&o[*k])).find(|x| !x.is_empty()))) { push_sub(cid, pending.pop_front().unwrap_or_default()); }
            }
            line.clear();
        }
        if let Ok(mut g) = cache.lock() { if g.len() >= 64 { g.clear(); } g.insert(canon_tx, (mtime_ns, file_len, ts, out.clone())); }
        return out;
    }
    vec![]
}
fn agy_brain_dirs(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    let add = |dirs: &mut Vec<std::path::PathBuf>, base: &std::path::Path| for sub in [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"] { dirs.push(base.join(sub)); };
    if let Ok(h) = std::env::var("HOME") { add(&mut dirs, std::path::Path::new(&h)); }
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { add(&mut dirs, &ent.path()); } }
    canonical_unique_dirs(&dirs)
}
fn agy_subagents_in(hive: &Hive, conv_id: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> { agy_subagents_in_dirs(&agy_brain_dirs(hive), conv_id, device, working) }

pub(crate) fn provider_quotas(hive: &Hive, refresh: bool) -> Value {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<(i64, Value)>> = OnceLock::new();
    let (cache, ts) = (CACHE.get_or_init(|| Mutex::new((0, Value::Null))), now());
    if !hive.is_stub() && !refresh { if let Ok(g) = cache.lock() { if g.0 > 0 && ts - g.0 < 60_000 && g.1.is_object() { return g.1.clone(); } } }
    let mut providers = serde_json::Map::new();
    if let Some(snap) = hive.db.get("select data_json from objects where kind='quota_snapshot' and status!='deleted' order by updated desc, id desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
        if let Some(pm) = snap["providers"].as_object() {
            for (k, v) in pm { providers.insert(k.clone(), v.clone()); }
        }
    }
    if !hive.is_stub() {
        let agy_bin = std::env::var("HIVE_AGY_BIN").ok().filter(|v| !v.is_empty()).or_else(|| crate::setup::find_bin(&hive.state, "agy").map(|p| p.to_string_lossy().into_owned())).unwrap_or_else(|| "agy".into());
        let agy_ready = std::process::Command::new(&agy_bin).args(["login", "--status"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let mut cmd = std::process::Command::new(&agy_bin); cmd.args(["usage", "--json"]);
        if agy_ready { if let Ok((true, out, _)) = hive_protocol::run_timed_cmd(cmd, 8) {
            if let Ok(parsed) = serde_json::from_str::<Value>(out.trim()) {
                let mut buckets = Vec::new();
                for g in parsed["command"]["data"]["groups"].as_array().into_iter().flatten() {
                    let gname = s(&g["name"]);
                    for b in g["buckets"].as_array().into_iter().flatten().filter(|b| b["disabled"] != true) { buckets.push(json!({"group": gname, "id": s(&b["id"]), "label": format!("{gname} {}", s(&b["name"]).replace(" Limit Remaining", "")), "window": s(&b["window"]), "remaining_pct": (b["remaining_fraction"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 100.0).round() as i64, "reset_time": s(&b["reset_time"]), "description": s(&b["description"])})); }
                }
                providers.insert("antigravity".into(), json!({"available": true, "source": "agy usage --json", "buckets": buckets}));
            }
        } }
        let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for home in codex_homes(hive) { for y in std::fs::read_dir(home.join("sessions")).into_iter().flatten().flatten() { for m in std::fs::read_dir(y.path()).into_iter().flatten().flatten() { for d in std::fs::read_dir(m.path()).into_iter().flatten().flatten() { for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() { let p = f.path(); if p.extension().and_then(|e| e.to_str()) == Some("jsonl") { if let Ok(mt) = p.metadata().and_then(|md| md.modified()) { if newest.as_ref().is_none_or(|(prev, _)| mt > *prev) { newest = Some((mt, p)); } } } } } } } }
        if let Some((_, p)) = newest {
            use std::io::{Read, Seek, SeekFrom};
            if let Ok(mut f) = std::fs::File::open(&p) {
                let _ = f.seek(SeekFrom::Start(f.metadata().map(|m| m.len()).unwrap_or(0).saturating_sub(262_144)));
                let mut buf = Vec::new();
                if f.read_to_end(&mut buf).is_ok() {
                    for line in String::from_utf8_lossy(&buf).lines().rev().filter(|l| l.contains("rate_limits")) {
                        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                        let rl = if v["payload"]["rate_limits"].is_object() { &v["payload"]["rate_limits"] } else if v["rate_limits"].is_object() { &v["rate_limits"] } else { continue };
                        let buckets: Vec<Value> = [("primary", "Primary"), ("secondary", "Secondary")].into_iter().filter_map(|(k, label)| {
                            let obj = rl[k].as_object()?;
                            let (rem, mins) = ((100.0 - obj.get("used_percent").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 100.0)).round() as i64, obj.get("window_minutes").and_then(Value::as_i64).unwrap_or(0));
                            let win = if mins >= 10080 { format!("{}d", mins / 1440) } else if mins >= 60 { format!("{}h", mins / 60) } else { format!("{mins}m") };
                            Some(json!({"group": "Codex", "id": format!("codex-{k}"), "label": format!("Codex {label} ({win})"), "window": win, "remaining_pct": rem, "resets_at": obj.get("resets_at").and_then(Value::as_i64).unwrap_or(0)}))
                        }).collect();
                        if !buckets.is_empty() { providers.insert("codex".into(), json!({"available": true, "source": "codex rollout rate_limits", "plan": s(&rl["plan_type"]), "credits": rl["credits"], "sampled_at": s(&v["timestamp"]), "buckets": buckets})); break; }
                    }
                }
            }
        }
    }
    let out = json!({"updated_at": ts, "providers": providers});
    if !hive.is_stub() { if let Ok(mut g) = cache.lock() { *g = (ts, out.clone()); } }
    out
}

fn task_session_kind_thread(t: &Value) -> (String, String) {
    let (kind, thread, aname) = (s(&t["agent_kind"]), s(&t["agent_thread"]), s(&t["agent_name"]));
    if !thread.is_empty() { return (kind, thread); }
    aname.split_once(':').filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()).map_or((kind, thread), |(nk, nt)| (nk.trim().into(), nt.trim().into()))
}
fn is_temp_sub_id(id: &str) -> bool { id.starts_with("toolu_") || id.starts_with("call_") || id.starts_with("sub-") }
fn norm_sub_prompt(txt: &str) -> String { txt.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect() }
fn subagent_status_rank(v: &Value) -> u8 {
    let st = s(&v["status"]).trim().to_ascii_lowercase();
    let nk = s(&v["needs_kind"]).trim().to_ascii_lowercase();
    if st == "needs" && (nk == "owner" || v["human_required"] == true) { return 0; }
    match st.as_str() {
        "working" | "running" | "active" | "in_progress" | "inprogress" => 1,
        "needs" | "waiting_on" | "open" | "queued" => 2,
        _ => 3,
    }
}
fn sort_subagents(list: &mut [Value]) { list.sort_by(|a, b| subagent_status_rank(a).cmp(&subagent_status_rank(b)).then_with(|| b["updated"].as_i64().unwrap_or(0).cmp(&a["updated"].as_i64().unwrap_or(0))).then_with(|| s(&a["id"]).cmp(&s(&b["id"])))); }
fn should_replace_prompt(cur: &str, next: &str) -> bool { let (c, n) = (cur.trim(), next.trim()); !n.is_empty() && (c.is_empty() || n.chars().count() > c.chars().count() || (c.ends_with('…') && !n.ends_with('…'))) }

pub(super) fn task_subagents(hive: &Hive, task: Option<&Value>, log: &[Value], nodes: &[Value]) -> Vec<Value> {
    let (tid, device) = (task.and_then(|t| t["id"].as_i64()).unwrap_or(0), task.map(|t| task_device_label(t, nodes)).unwrap_or_default());
    let (mut list, mut idx): (Vec<Value>, std::collections::HashMap<String, usize>) = (vec![], Default::default());
    let mut upsert = |e: Value, call_id: &str| {
        let k = s(&e["id"]); if k.is_empty() { return; }
        let (ep, e_tid, e_aid) = (norm_sub_prompt(&s(&e["prompt"])), e["task_id"].as_i64().unwrap_or(0), e["agent_id"].as_i64().unwrap_or(0));
        let hit = idx.get(&k).copied().or_else(|| (!call_id.is_empty()).then(|| idx.get(call_id).copied()).flatten())
            .or_else(|| (e_tid > 0).then(|| list.iter().position(|x| x["task_id"].as_i64() == Some(e_tid))).flatten())
            .or_else(|| (e_aid > 0).then(|| list.iter().position(|x| x["agent_id"].as_i64() == Some(e_aid))).flatten())
            .or_else(|| (ep.len() >= 16).then(|| list.iter().position(|x| (is_temp_sub_id(&s(&x["id"])) || is_temp_sub_id(&k)) && norm_sub_prompt(&s(&x["prompt"])) == ep)).flatten());
        if let Some(i) = hit {
            if !is_temp_sub_id(&k) && is_temp_sub_id(&s(&list[i]["id"])) { list[i]["id"] = json!(k.clone()); }
            idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); }
            let (nn, cn, generic_n) = (s(&e["name"]), s(&list[i]["name"]), |n: &str| n.is_empty() || n == "Subagent" || n.starts_with("Subagent "));
            if !generic_n(&nn) && generic_n(&cn) { list[i]["name"] = json!(nn); }
            let (ns_st, cur_st, new_up, cur_up) = (s(&e["status"]), s(&list[i]["status"]), e["updated"].as_i64().unwrap_or(0), list[i]["updated"].as_i64().unwrap_or(0));
            if !ns_st.is_empty() && (ns_st != "working" || !matches!(cur_st.as_str(), "done" | "error") || new_up > cur_up + 2_000) { list[i]["status"] = json!(ns_st); }
            for f in ["model", "effort", "needs_kind", "why", "need"] { if !s(&e[f]).is_empty() { list[i][f] = e[f].clone(); } }
            if e["needs_is_error"] == true { list[i]["needs_is_error"] = json!(true); }
            if e["human_required"] == true { list[i]["human_required"] = json!(true); }
            let (na, ns) = (s(&e["activity"]), s(&e["summary"]));
            if !is_generic_sub_summary(&na) { list[i]["activity"] = json!(na); }
            if !is_generic_sub_summary(&ns) { list[i]["summary"] = json!(ns); } else if is_generic_sub_summary(&s(&list[i]["summary"])) && !is_generic_sub_summary(&s(&list[i]["activity"])) { list[i]["summary"] = list[i]["activity"].clone(); }
            if should_replace_prompt(&s(&list[i]["prompt"]), &s(&e["prompt"])) { list[i]["prompt"] = e["prompt"].clone(); }
            if e["has_history"] == true { list[i]["has_history"] = json!(true); }
            if let Some(tids) = e["target_task_ids"].as_array().filter(|a| !a.is_empty()) { let mut m = list[i]["target_task_ids"].as_array().cloned().unwrap_or_default(); for t in tids { if !m.contains(t) { m.push(t.clone()); } } list[i]["target_task_ids"] = Value::Array(m); }
            if new_up > cur_up { list[i]["updated"] = e["updated"].clone(); }
        } else { let i = list.len(); idx.insert(k, i); if !call_id.is_empty() { idx.insert(call_id.into(), i); } list.push(e); }
    };
    let (parent_thread, parent_active) = (task.map(|t| task_session_kind_thread(t).1).unwrap_or_default(), task.is_some_and(|t| !matches!(s(&t["status"]).as_str(), "done" | "dropped")));
    for r in log.iter().filter(|r| s(&r["who"]) == "subagent") {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let k = if s(&v["id"]).is_empty() { format!("s-{}", r["id"]) } else { s(&v["id"]) };
        if !parent_thread.is_empty() && k == parent_thread { continue; }
        let (at, raw_st, src_tid) = (r["at"].as_i64().unwrap_or(0), if s(&v["status"]).is_empty() { "working".into() } else { s(&v["status"]) }, r["task_id"].as_i64().unwrap_or(0));
        let st = if raw_st == "working" && (!parent_active || (at > 0 && now() - at >= 120_000)) { "done".into() } else { raw_st };
        let clean_sum = if is_generic_sub_summary(&s(&v["summary"])) { String::new() } else { s(&v["summary"]) };
        let mut t_ids = Hive::parse_depends_on(&v["target_task_ids"]);
        for n in Hive::parse_depends_on(&v["target_tasks"]).into_iter().chain(v["backing_task_id"].as_i64().filter(|&n| n > 0)) { if !t_ids.contains(&n) { t_ids.push(n); } }
        if t_ids.is_empty() && src_tid > 0 && src_tid != tid { t_ids.push(src_tid); }
        upsert(json!({"id":k,"kind":"inner","task_id":0,"source_task_id":src_tid,"target_task_ids":t_ids,"name":if s(&v["name"]).is_empty() {"Subagent".into()} else {s(&v["name"])},"status":st,"model":s(&v["model"]),"effort":s(&v["effort"]),"has_history":true,"prompt":s(&v["prompt"]),"summary":clean_sum,"activity":clean_sum,"device":device,"updated":at}), &s(&v["call_id"]));
    }
    if let Some(t) = task {
        let ((kind, thread), working) = (task_session_kind_thread(t), s(&t["status"]) == "working");
        if !thread.is_empty() {
            if kind == "codex" || s(&t["provider"]) == "codex" { for d in codex_homes(hive) { for (sub, _) in codex_subagents_in(&d, &thread, &device, working) { upsert(sub, ""); } } }
            else if kind == "claude" { if let Ok(h) = std::env::var("HOME") { for (sub, _) in claude_subagents_in(std::path::Path::new(&h), &thread, &device, working) { upsert(sub, ""); } } }
            else if kind == "antigravity" || kind == "agy" || s(&t["provider"]) == "antigravity" { for (sub, _) in agy_subagents_in(hive, &thread, &device, working) { upsert(sub, ""); } }
        }
        let (aname, t_aid) = (s(&t["agent_name"]), t["agent_id"].as_i64().unwrap_or(0));
        for ch in hive.db.all("select t.id,t.agent_id,t.title,t.quote,t.nodes,t.project,coalesce(t.mode,'worker') as mode,case when t.status='working' and a.status='idle' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and a.status='idle' then 'idle' else t.status end as status,coalesce(t.needs_is_error,0) as needs_is_error,coalesce(t.needs_kind,'') as needs_kind,coalesce(t.why,'') as why,coalesce(t.need,'') as need,t.progress,t.outcome,t.updated,t.request_id,coalesce(r.context,'') as req_ctx,coalesce(a.role,'') as agent_role,coalesce(a.name,'') as agent_name,coalesce(nullif(a.model,''),nullif(t.model,''),'') as model,coalesce(nullif(a.effort,''),nullif(t.effort,''),'') as effort from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' and (coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0)=?1 or (?3>0 and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (select pt.id from tasks pt where pt.agent_id=?3)) or (?2!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=?2)) order by t.updated desc limit 40", args!(tid, aname, t_aid)) {
            let cid = ch["id"].as_i64().unwrap_or(0);
            let caid = ch["agent_id"].as_i64().unwrap_or(0);
            let is_err = ops::is_needs_error_row(&ch);
            let has_apr = ops::has_pending_approval(hive, caid, cid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ch, true) };
            let human_req = s(&ch["status"]) == "needs" && (has_apr || nk == "owner");
            let why_txt = hive_protocol::short(s(&ch["why"]).trim(), WHY_CAP);
            let need_txt = hive_protocol::short(ops::summary_text(&s(&ch["need"])), NEED_CAP);
            let ctx_v: Value = serde_json::from_str(&s(&ch["req_ctx"])).unwrap_or(Value::Null);
            let mut target_task_ids = Hive::parse_depends_on(&ctx_v["target_tasks"]);
            if let Some(bt) = ctx_v["backing_task_id"].as_i64().filter(|&n| n > 0 && !target_task_ids.contains(&n)) { target_task_ids.push(bt); }
            let sr = hive.db.get("select text from log where task_id=? and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1", args!(cid)).map(|r| s(&r["text"])).filter(|x| !x.trim().is_empty())
                .unwrap_or_else(|| { for k in ["outcome", "why", "progress", "need"] { let v = s(&ch[k]); if !v.trim().is_empty() { return v; } } String::new() });
            upsert(json!({"id":format!("task-{cid}"),"kind":"child_task","task_id":cid,"agent_id":caid,"target_task_ids":target_task_ids,"name":s(&ch["title"]),"status":if is_err { "error".into() } else { s(&ch["status"]) },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":human_req,"why":why_txt,"need":need_txt,"model":s(&ch["model"]),"effort":s(&ch["effort"]),"has_history":true,"prompt":s(&ch["quote"]),"summary":ops::summary_text(&sr),"activity":ops::summary_text(&sr),"device":task_device_label(&ch,nodes),"updated":ch["updated"].as_i64().unwrap_or(0)}), "");
        }
        for sec in crate::hive::project_lead::project_secondary_subagents(hive, t, nodes) { upsert(sec, ""); }
    }
    for item in &mut list { if !item["target_task_ids"].is_array() { let cid = item["task_id"].as_i64().unwrap_or(0); item["target_task_ids"] = json!(if cid > 0 { hive.assigned_target_tasks(cid) } else { Vec::new() }); } }
    sort_subagents(&mut list);
    list
}

pub(super) fn subagent_history(hive: &Hive, tid: i64, sub_id: &str) -> Res {
    if sub_id.is_empty() || sub_id.contains(['/', '\\']) || sub_id.contains("..") { return Res::err(400, "Invalid subagent ID."); }
    let Some(task) = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    if let Some(said) = sub_id.strip_prefix("agent-").and_then(|n| n.parse::<i64>().ok()) {
        let name = hive.db.get("select coalesce(nullif(trim(session_title),''), coalesce((select title from tasks where agent_id=?1 and status!='dropped' order by id asc limit 1),'')) as name from agents where id=?1", args!(said)).map(|r| s(&r["name"])).unwrap_or_default();
        return Res::json(&json!({"id":sub_id,"agent_id":said,"subagent":{"id":sub_id,"kind":"project_subagent","agent_id":said,"name":name},"log":crate::hive::project_lead::agent_subagent_logs(hive, said)}));
    }
    if let Some(cid) = sub_id.strip_prefix("task-").or_else(|| sub_id.strip_prefix("task:")).and_then(|n| n.parse::<i64>().ok()) {
        let parent_aid = task["agent_id"].as_i64().unwrap_or(0);
        let ct = hive.db.get("select t.id, t.agent_id, t.title, t.quote, t.at, t.updated, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.needs_kind,'') as needs_kind, coalesce(t.why,'') as why, coalesce(t.need,'') as need, coalesce(t.outcome,'') as outcome, coalesce(a.status,'') as agent_status, coalesce(r.text,'') as req_text from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(cid));
        let caid = ct.as_ref().and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let mut rows = if caid > 0 && caid != parent_aid {
            hive.db.all("select * from log where (task_id=?1 or agent_id=?2 or task_id in (select id from tasks where agent_id=?2 and coalesce(assignee,'agent')!='owner')) and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4000", args!(cid, caid))
        } else {
            hive.db.all("select * from log where task_id=? and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4000", args!(cid))
        };
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        let mut sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid});
        if let Some(ct) = ct {
            let p = if s(&ct["req_text"]).len() > s(&ct["quote"]).len() { s(&ct["req_text"]) } else { s(&ct["quote"]) };
            if !rows.iter().any(|r| s(&r["who"]) == "owner") && !p.trim().is_empty() { rows.insert(0, json!({"id": 0, "at": ct["at"], "task_id": cid, "who": "owner", "text": p})); }
            if !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "hive")) {
                let (w, n, o) = (s(&ct["why"]), s(&ct["need"]), s(&ct["outcome"]));
                let msg = if !w.trim().is_empty() && !n.trim().is_empty() { format!("{} Needs: {}", w.trim(), n.trim()) } else if !o.trim().is_empty() { o } else if !w.trim().is_empty() { w } else { n };
                if !msg.trim().is_empty() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "at": ct["updated"].as_i64().or_else(|| ct["at"].as_i64()).unwrap_or_else(now), "task_id": cid, "who": if !s(&ct["why"]).trim().is_empty() { "needs you" } else { "agent" }, "text": msg.trim()})); }
            }
            let is_err = ops::is_needs_error_row(&ct);
            let has_apr = ops::has_pending_approval(hive, caid, cid);
            let nk = if has_apr { "owner" } else { ops::row_needs_kind(&ct, true) };
            let raw_st = if s(&ct["status"]) == "working" && s(&ct["agent_status"]) == "idle" { "idle".to_string() } else { s(&ct["status"]) };
            let human_req = raw_st == "needs" && (has_apr || nk == "owner");
            sub_meta = json!({"id":sub_id,"kind":"child_task","task_id":cid,"agent_id":caid,"name":s(&ct["title"]),"status":if is_err { "error".into() } else { raw_st },"needs_is_error":is_err,"needs_kind":nk,"has_pending_approval":has_apr,"human_required":human_req,"why":s(&ct["why"]),"need":s(&ct["need"]),"prompt":p,"summary":ops::summary_text(&s(&ct["outcome"]))});
        }
        return Res::json(&json!({"id":sub_id,"task_id":cid,"agent_id":caid,"subagent":sub_meta,"log":rows}));
    }
    let ((kind, thread), working, aid) = (task_session_kind_thread(&task), s(&task["status"]) == "working", task["agent_id"].as_i64().unwrap_or(0));
    let sub_logs = hive.db.all("select * from log where who='subagent' and (task_id=?1 or (?2>0 and task_id in (select id from tasks where agent_id=?2))) order by id limit 500", args!(tid, aid));
    let (mut aliases, mut hint_prompt, mut hint_name, mut db_summaries, mut db_status) = (std::collections::HashSet::from([sub_id.to_string()]), String::new(), String::new(), Vec::<String>::new(), String::new());
    let parsed_logs: Vec<(String, Value)> = sub_logs.iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().map(|v| (format!("s-{}", r["id"]), v))).collect();
    for _ in 0..2 {
        for (sid, v) in &parsed_logs {
            let (vid, cid, vp) = (s(&v["id"]), s(&v["call_id"]), norm_sub_prompt(&s(&v["prompt"])));
            if aliases.contains(&vid) || (!cid.is_empty() && aliases.contains(&cid)) || aliases.contains(sid) || (vp.len() >= 16 && !hint_prompt.is_empty() && norm_sub_prompt(&hint_prompt) == vp && (is_temp_sub_id(&vid) || is_temp_sub_id(sub_id))) {
                if !vid.is_empty() { aliases.insert(vid); }
                if !cid.is_empty() { aliases.insert(cid); }
                if should_replace_prompt(&hint_prompt, &s(&v["prompt"])) { hint_prompt = s(&v["prompt"]); }
                if hint_name.is_empty() && !s(&v["name"]).is_empty() && s(&v["name"]) != "Subagent" { hint_name = s(&v["name"]); }
            }
        }
    }
    for (sid, v) in &parsed_logs {
        if aliases.contains(&s(&v["id"])) || (!s(&v["call_id"]).is_empty() && aliases.contains(&s(&v["call_id"]))) || aliases.contains(sid) {
            if !s(&v["status"]).is_empty() { db_status = s(&v["status"]); }
            let sum = s(&v["summary"]).trim().to_string();
            if !is_generic_sub_summary(&sum) && db_summaries.last().map(String::as_str) != Some(sum.as_str()) { db_summaries.push(sum); }
        }
    }
    let hint_np = norm_sub_prompt(&hint_prompt);
    let parse_rows = |k: &str, rp: &std::path::Path, prompt: &str| -> Vec<Value> {
        let mut rows = hive_protocol::parse_transcript_file(k, rp, tid, 0);
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        if !rows.iter().any(|r| s(&r["who"]) == "owner") && !prompt.trim().is_empty() { rows.insert(0, json!({"id": 0, "task_id": tid, "who": "owner", "text": prompt})); }
        if !rows.iter().any(|r| matches!(s(&r["who"]).as_str(), "worker" | "agent")) { if let Some(last) = db_summaries.last() { let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1; rows.push(json!({"id": nid, "task_id": tid, "who": "agent", "text": last})); } }
        rows
    };
    let parse_match = |k: &str, items: Vec<(Value, std::path::PathBuf)>| -> Option<Res> {
        let found = items.iter().find(|(sub, rp)| aliases.contains(&s(&sub["id"])) && rp.is_file())
            .or_else(|| (hint_np.len() >= 16).then(|| items.iter().find(|(sub, rp)| rp.is_file() && norm_sub_prompt(&s(&sub["prompt"])) == hint_np)).flatten())
            .or_else(|| (!hint_name.is_empty()).then(|| { let m: Vec<_> = items.iter().filter(|(sub, rp)| rp.is_file() && s(&sub["name"]) == hint_name).collect(); (m.len() == 1).then(|| m[0]) }).flatten());
        found.map(|(sub, rp)| { let bp = if should_replace_prompt(&hint_prompt, &s(&sub["prompt"])) { s(&sub["prompt"]) } else { hint_prompt.clone() }; Res::json(&json!({"id":sub_id,"resolved_id":s(&sub["id"]),"subagent":sub,"log":parse_rows(k, rp, &bp)})) })
    };
    if !thread.is_empty() {
        for d in codex_homes(hive) { if let Some(res) = parse_match("codex", codex_subagents_in(&d, &thread, "", working)) { return res; } }
        if let Ok(h) = std::env::var("HOME") { if let Some(res) = parse_match("claude", claude_subagents_in(std::path::Path::new(&h), &thread, "", working)) { return res; } }
        if let Some(res) = parse_match("antigravity", agy_subagents_in(hive, &thread, "", working)) { return res; }
    }
    let agy_dirs = agy_brain_dirs(hive);
    let mut homes: Vec<_> = std::env::var("HOME").ok().map(std::path::PathBuf::from).into_iter().collect();
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { homes.push(ent.path()); } }
    let dedup_homes = |sub: &str| -> Vec<std::path::PathBuf> { let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new()); for h in &homes { if let Ok(c) = std::fs::canonicalize(h.join(sub)) { if c.is_dir() && seen.insert(c) { out.push(h.clone()); } } } out };
    let (claude_homes, codex_homes_fb) = (dedup_homes(".claude/projects"), dedup_homes(".codex/sessions"));
    let pref = if kind == "claude" { ["claude", "antigravity", "codex"] } else if kind == "codex" { ["codex", "antigravity", "claude"] } else { ["antigravity", "claude", "codex"] };
    for cid in aliases.iter().filter(|id| !is_temp_sub_id(id) && !id.starts_with("s-")) {
        for k in pref {
            if k == "antigravity" { if let Some(rp) = agy_dirs.iter().map(|d| agy_transcript_file(d, cid)).find(|p| p.is_file()) { return Res::json(&json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":parse_rows("antigravity", &rp, &hint_prompt)})); } }
            else { for h in if k == "claude" { &claude_homes } else { &codex_homes_fb } { if let Some((tk, rp)) = hive_protocol::find_local_transcript(h, &format!("{k}:{cid}")) { return Res::json(&json!({"id":sub_id,"resolved_id":cid,"subagent":{"id":cid,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":parse_rows(tk, &rp, &hint_prompt)})); } } }
        }
    }
    let mut rows = vec![];
    if !hint_prompt.trim().is_empty() { rows.push(json!({"id": 1, "who": "owner", "text": hint_prompt})); }
    for sum in db_summaries { rows.push(json!({"id": rows.len() + 1, "who": "agent", "text": sum})); }
    Res::json(&json!({"id":sub_id,"subagent":{"id":sub_id,"name":hint_name,"status":db_status,"prompt":hint_prompt},"log":rows}))
}

fn paused_child_subagents(hive: &Hive, parent_tid: i64, b: &Value) -> Result<Vec<(i64, i64)>, Res> {
    let Some(parent) = hive.db.get("select id, coalesce(agent_id,0) as agent_id, coalesce(project,'') as project from tasks where id=?", args!(parent_tid)) else {
        return Err(Res::err(404, "No such task."));
    };
    let parent_aid = parent["agent_id"].as_i64().unwrap_or(0);
    let filter_ids: Option<std::collections::HashSet<i64>> = b["ids"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(Value::as_i64).collect());
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for ch in hive.non_done_child_subagents(parent_tid, parent_aid, true) {
        let (cid, caid) = (ch["id"].as_i64().unwrap_or(0), ch["agent_id"].as_i64().unwrap_or(0));
        if cid <= 0 || !seen.insert(cid) { continue; }
        if filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
        if s(&ch["status"]) == "needs" { out.push((cid, caid)); }
    }
    // Also include any secondary non-lead agents in the same named project currently in `needs` (matching project_secondary_subagents).
    let canon_proj = crate::hive::project_lead::canonical_project_slug(hive, &s(&parent["project"]));
    if crate::hive::project_lead::is_named_project(&canon_proj) {
        let (lead_aid, lead_tid) = crate::hive::project_lead::resolve_project_lead(hive, &canon_proj).unwrap_or((parent_aid, parent_tid));
        let (c_slug, c_title, c_path) = crate::hive::project_lead::project_aliases(hive, &canon_proj);
        for r in hive.db.all(
            "select id, coalesce(agent_id,0) as agent_id from tasks where status='needs' and coalesce(assignee,'agent')!='owner' and coalesce(mode,'worker')!='checklist' and (lower(trim(project))=lower(?1) or (?2!='' and lower(trim(project))=lower(?2)) or (?3!='' and lower(rtrim(trim(project),'/'))=lower(?3))) order by id asc",
            args!(c_slug, c_title, c_path),
        ) {
            let (cid, caid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
            if cid <= 0 || cid == parent_tid || cid == lead_tid || (parent_aid > 0 && caid == parent_aid) || (lead_aid > 0 && caid == lead_aid) || !seen.insert(cid) { continue; }
            if filter_ids.as_ref().is_some_and(|set| !set.contains(&cid)) { continue; }
            out.push((cid, caid));
        }
    }
    Ok(out)
}

pub(super) fn handle_resume_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let (mut running, _) = hive.session_subagent_counts(parent_tid);
    let ts = now();
    let (mut resumed, mut started, mut queued) = (Vec::new(), 0usize, 0usize);
    for (sub_tid, sub_aid) in candidates {
        if running < crate::hive::scheduler::MAX_CONCURRENT_SUBAGENTS {
            if hive.resume_task(sub_tid).is_ok() {
                running += 1;
                started += 1;
                resumed.push(sub_tid);
            }
        } else {
            hive.db.run(
                "update tasks set status='queued', needs_is_error=0, needs_kind='', resume_at=0, why=null, need=null, progress='Queued to resume when a subagent slot opens…', updated=? where id=? and status='needs'",
                args!(ts, sub_tid),
            );
            if sub_aid > 0 { hive.db.run("update agents set status='idle', updated=? where id=?", args!(ts, sub_aid)); }
            hive.log(sub_aid, sub_tid, 0, "hive", "Queued for batch resume — will start automatically when a subagent slot opens.");
            queued += 1;
            resumed.push(sub_tid);
        }
    }
    if !resumed.is_empty() { hive.bump(); }
    let count = resumed.len();
    Res::json(&json!({"ok": true, "resumed": resumed, "count": count, "started": started, "queued": queued}))
}

pub(super) fn handle_dismiss_paused_subagents(hive: &Arc<Hive>, parent_tid: i64, b: &Value) -> Res {
    let candidates = match paused_child_subagents(hive, parent_tid, b) { Ok(v) => v, Err(r) => return r };
    let mut dismissed = Vec::new();
    for (sub_tid, _) in candidates {
        hive.drop_task(sub_tid);
        dismissed.push(sub_tid);
    }
    let count = dismissed.len();
    Res::json(&json!({"ok": true, "dismissed": dismissed, "count": count}))
}

pub(super) fn handle_post_tasks(hive: &Arc<Hive>, b: &Value) -> Res {
    let (req_id, mut texts) = (b["request"].as_i64().unwrap_or(0), Vec::<String>::new());
    let mut push_txt = |title: &str, quote: &str| {
        if !title.trim().is_empty() { texts.push(title.trim().into()); }
        if !quote.trim().is_empty() && quote.trim() != title.trim() { texts.push(quote.trim().into()); }
    };
    let check_owner_punt = |m: &Value, title: &str, quote: &str| -> Result<(), String> {
        if crate::hive::Hive::normalize_assignee(&m["assignee"]) != "owner" { return Ok(()); }
        let aname = s(&m["agent"]);
        let aid = if !aname.is_empty() { hive.db.get("select id from agents where name=? order by id desc limit 1", args!(aname)).and_then(|r| r["id"].as_i64()).unwrap_or(0) } else { 0 };
        hive.check_browser_autonomy_before_punt(aid, 0, &format!("{title} {quote}"))
    };
    if let Some(items) = b["tasks"].as_array() {
        let (mut ids, mut created) = (Vec::new(), Vec::new());
        for item in items {
            let title = s(&item["title"]).trim().to_string(); if title.is_empty() { continue; }
            let mut m = item.clone();
            for k in ["project", "mode", "nodes", "level", "provider", "model", "effort", "agent", "session", "replaces", "depends_on", "assignee", "due_at", "estimated_mins", "writes", "reads"] { if m[k].is_null() && !b[k].is_null() { m[k] = b[k].clone(); } }
            if m["quote"].is_null() { m["quote"] = json!(title.clone()); }
            if let Err(e) = check_owner_punt(&m, &title, &s(&m["quote"])) { return Res::err(400, &e); }
            push_txt(&title, &s(&m["quote"]));
            let tid = match hive.try_add_task_with_batch(req_id, &m, &ids) { Ok(id) => id, Err(e) => return Res::err(if e.starts_with("Fenced ") { 409 } else { 400 }, &e) };
            ops::sync_external_folder(hive, tid, req_id); ids.push(tid); created.push(json!({"id": tid, "title": title}));
        }
        if ids.is_empty() { return Res::err(400, "Give at least one task with a title."); }
        let (mut resp, hints) = (json!({"id": ids[0], "ids": ids, "tasks": created}), ops::suggest_matching_addons(hive, &texts));
        if !hints.is_empty() { resp["marketplace_hint"] = json!(hints.join("\n")); }
        Res::json(&resp)
    } else {
        if let Err(e) = check_owner_punt(b, &s(&b["title"]), &s(&b["quote"])) { return Res::err(400, &e); }
        push_txt(&s(&b["title"]), &s(&b["quote"]));
        ok_or(hive.try_add_task(req_id, b).map(|id| {
            ops::sync_external_folder(hive, id, req_id);
            let (mut resp, hints) = (json!({"id": id}), ops::suggest_matching_addons(hive, &texts));
            if !hints.is_empty() { resp["marketplace_hint"] = json!(hints.join("\n")); }
            resp
        }), 400)
    }
}

pub(super) fn handle_task_progress(hive: &Hive, tid: i64, b: &Value) -> Res {
    if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    let Some(row) = hive.db.get("select agent_id, status, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (aid, cur_st, is_settled, has_out, cur_prog, ts) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["status"]), matches!(s(&row["status"]).as_str(), "done" | "needs" | "dropped"), !s(&row["outcome"]).trim().is_empty(), s(&row["progress"]), now());
    let (who, txt, prog, mut new_prog, mut reopen_sub) = (if s(&b["who"]).is_empty() { "agent".into() } else { s(&b["who"]) }, s(&b["text"]), s(&b["progress"]), None::<String>, false);
    if who == "subagent" {
        let sv = serde_json::from_str::<Value>(&txt).unwrap_or_else(|_| json!({})); let (sid, sst, mut snm, ssum, mut updated) = (s(&sv["id"]), s(&sv["status"]), s(&sv["name"]), s(&sv["summary"]), false);
        reopen_sub = !matches!(sst.as_str(), "done" | "error") && matches!(cur_st.as_str(), "open" | "idle");
        if sv["heartbeat"] == true && !sid.is_empty() { if let Some(prev) = hive.db.all("select id, text from log where task_id=? and who='subagent' order by id desc limit 24", args!(tid)).into_iter().find(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok().is_some_and(|v| s(&v["id"]) == sid || (!s(&v["call_id"]).is_empty() && s(&v["call_id"]) == sid))) { let mut m = serde_json::from_str::<Value>(&s(&prev["text"])).unwrap_or_else(|_| json!({})); if snm.is_empty() { snm = s(&m["name"]); } else { m["name"] = json!(snm.clone()); }; if !ssum.is_empty() { m["summary"] = json!(ssum.clone()); }; m["status"] = json!(if sst.is_empty() { "working" } else { sst.as_str() }); hive.db.run("update log set at=?, text=? where id=?", args!(ts, m.to_string(), prev["id"].as_i64().unwrap_or(0))); updated = true; } }
        if !updated && !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
        if !is_settled {
            let cs = if is_generic_sub_summary(&ssum) || ssum.eq_ignore_ascii_case("stopped") { String::new() } else { ssum.trim().to_string() };
            new_prog = if matches!(sst.as_str(), "done" | "error") { if !cs.is_empty() { Some(format!("Subagent {}: {}", if sst == "error" { "error" } else { "finished" }, hive_protocol::short(&cs, 180))) } else if cur_prog.starts_with("Subagent") { Some(String::new()) } else { None } } else if !snm.is_empty() && !cs.is_empty() { Some(format!("Subagent ({snm}): {}", hive_protocol::short(&cs, 180))) } else if !snm.is_empty() { Some(format!("Subagent: {snm}")) } else if !cs.is_empty() { Some(format!("Subagent: {}", hive_protocol::short(&cs, 200))) } else { None };
        }
    } else {
        if !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
        if b["log_only"] != true && !is_settled && !matches!(who.as_str(), "command" | "tool-item" | "tool" | "context" | "cite" | "influence" | "diff" | "check" | "thinking") {
            let multi = || aid > 0 && hive.db.get("select count(*) as n from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status in ('open','working','idle','needs')", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= 2;
            let raw_p = if !prog.trim().is_empty() { prog.as_str() } else { txt.as_str() };
            let allow_prog = if who == "agent" { !has_out && !multi() } else if !prog.trim().is_empty() { true } else { !has_out && ((who == "owner" && b["resume"] != true) || (who != "owner" && !multi())) };
            if allow_prog && !raw_p.trim().is_empty() { new_prog = Some(hive_protocol::short(ops::summary_text(raw_p), 240)); }
        }
    }
    // Never bump `updated` (or overwrite progress) on already-settled (`done`/`needs`/`dropped`) tasks from background heartbeats or log-only posts; only explicit `resume: true` transitions `needs` -> `working`.
    if !is_settled && (b["log_only"] != true || reopen_sub || new_prog.is_some()) {
        if let Some(p) = new_prog { hive.db.run("update tasks set status=case when ?=1 then 'working' else status end, progress=?, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?", args!(i64::from(reopen_sub), p, ts, ts, tid)); } else { hive.db.run("update tasks set status=case when ?=1 then 'working' else status end, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?", args!(i64::from(reopen_sub), ts, ts, tid)); }
    }
    if b["resume"] == true { hive.db.run("update tasks set status='working', why=null, need=null, progress=case when lower(coalesce(progress,'')) like '[blocked]%' then '' else progress end, updated=? where id=? and status='needs'", args!(now(), tid)); }
    if b["resume"] == true || who == "owner" { ops::resolve_open_clarifications(hive, tid, aid, if who == "owner" { "owner_progress" } else { "resumed" }); }
    if aid > 0 { hive.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); }
    hive.bump(); Res::json(&json!({"ok":true}))
}

pub(super) fn handle_start_task(hive: &Hive, tid: i64, b: &Value) -> Res {
    if hive.db.get("select coalesce(assignee,'agent') as a from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["a"]) != "owner") {
        if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
    }
    match crate::db::catchup_view::start_tasks_batch(hive, &json!({"task": tid, "estimated_mins": b["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080)})) {
        Ok(v) => {
            let item = &v["started"][0];
            hive.log(0, tid, 0, "tool-item", &json!({"tool": "start_tasks", "status": "completed", "arguments": {"task": tid, "estimated_mins": item["estimated_mins"]}}).to_string());
            Res::json(&json!({"ok": true, "task": tid, "started_at": item["started_at"], "estimated_mins": item["estimated_mins"], "elapsed_mins": item["elapsed_mins"]}))
        }
        Err(e) => Res::err(if e.starts_with("No such task") { 404 } else { 400 }, &e),
    }
}

pub(super) fn handle_owner_tasks(hive: &Hive) -> Res {
    let mut rows = hive.db.all("select t.id, t.request_id, t.project, t.title, coalesce(t.quote,'') as quote, t.status, coalesce(t.assignee,'agent') as assignee, coalesce(t.progress,'') as progress, coalesce(t.outcome,'') as outcome, t.at, t.updated, coalesce(t.due_at,0) as due_at, coalesce(t.estimated_mins,0) as estimated_mins, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.mode,'worker')!='checklist' and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), (select pt.title from tasks pt where pt.request_id=t.request_id and t.request_id>0 and pt.id!=t.id and coalesce(pt.assignee,'agent')!='owner' and pt.status!='dropped' order by pt.id asc limit 1), t.title) as session_title from tasks t where coalesce(t.assignee,'agent')='owner' and t.status!='dropped' order by case t.status when 'open' then 0 when 'working' then 1 when 'waiting_on' then 2 when 'needs' then 3 when 'done' then 4 else 5 end, case when coalesce(t.due_at,0)>0 then 0 else 1 end, coalesce(t.due_at,0) asc, t.id desc limit 200", &[]);
    for r in &mut rows {
        let deps = hive.task_deps(r); let unblocked = hive.unresolved_deps(&deps).is_empty();
        ops::enrich_task_deps(hive, r);
        r["depends_on"] = json!(deps); r["unblocked"] = json!(unblocked); r["has_view"] = json!(r["has_view"].as_i64().unwrap_or(0) != 0);
        let st = hive_protocol::derive_session_title(&s(&r["session_title"]), &s(&r["project"])); if !st.is_empty() { r["session_title"] = json!(st); }
    }
    let ts = now();
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut rows, ts);
    Res::json(&json!({"tasks": rows, "now": ts}))
}

pub(super) fn handle_complete_task(hive: &Arc<Hive>, tid: i64, b: &Value) -> Res {
    let Some(row) = hive.db.get("select id, agent_id, title, status, coalesce(assignee,'agent') as assignee, coalesce(outcome,'') as outcome from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (ts, out_arg) = (now(), s(&b["outcome"]).trim().to_string());
    let outcome = if !out_arg.is_empty() { out_arg } else if !s(&row["outcome"]).trim().is_empty() { s(&row["outcome"]) } else { "Completed by owner".into() };
    let (prog, aid) = (format!("[done] {}", hive_protocol::short(&outcome, 240)), row["agent_id"].as_i64().unwrap_or(0));
    hive.db.run("update tasks set status='done', needs_is_error=0, resume_at=0, why=null, need=null, outcome=?, progress=?, started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end, reviewed_at=?, updated=? where id=?", args!(outcome.clone(), prog, ts, ts, ts, tid));
    hive.db.run("update approvals set status='expired', decided_at=? where task_id=? and status='pending'", args!(ts, tid));
    ops::resolve_open_clarifications(hive, tid, aid, "owner_complete"); hive.log(aid, tid, 0, "done", &outcome);
    let unblocked = hive.unblock_dependents(tid);
    hive.log(aid, tid, 0, "tool-item", &json!({"tool": "complete_task", "status": "completed", "arguments": {"task": tid, "assignee": s(&row["assignee"]), "unblocked": unblocked.len()}}).to_string());
    hive.bump(); Res::json(&json!({"ok": true, "id": tid, "unblocked": unblocked}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agy_desktop_brain_and_logged_subagents_merge_cleanly() {
        let dir = std::env::temp_dir().join(format!("hive-state-sub-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
        let brain = dir.join(".gemini/antigravity/brain");
        let (ptx, ctx) = (brain.join("parent-1/.system_generated/logs/transcript.jsonl"), brain.join("child-uuid-9/.system_generated/logs/transcript.jsonl"));
        std::fs::create_dir_all(ptx.parent().unwrap()).unwrap(); std::fs::create_dir_all(ctx.parent().unwrap()).unwrap();
        std::fs::write(&ptx, "{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{\"name\":\"invoke_subagent\",\"args\":{\"Role\":\"\\\"UX Auditor\\\"\",\"Prompt\":\"\\\"Inspect live sidebar layout\\\"\",\"Model\":\"\\\"flash\\\"\"}}]}\n{\"type\":\"GENERIC\",\"content\":\"Created At: now\\nCreated the following subagent:\\n{\\n  \\\"conversationId\\\": \\\"child-uuid-9\\\"\\n}\"}\n").unwrap();
        std::fs::write(&ctx, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"Fixed sidebar truncation.\"}\n").unwrap();
        let found = agy_subagents_in_dirs(&[brain], "parent-1", "Mac", false);
        assert_eq!((found.len(), found[0].0["id"].as_str(), found[0].0["name"].as_str(), found[0].0["model"].as_str(), found[0].0["summary"].as_str(), found[0].0["has_history"].as_bool()), (1, Some("child-uuid-9"), Some("UX Auditor"), Some("flash"), Some("Fixed sidebar truncation."), Some(true)));
        let (hive, ts) = (Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()), now());
        let task = json!({"id":1,"status":"idle","agent_kind":"claude","agent_name":"antigravity:parent-1","agent_thread":""});
        let logs = vec![
            json!({"id":1,"at":ts,"who":"subagent","text":json!({"id":"toolu_1","call_id":"toolu_1","name":"UX Auditor","status":"working","prompt":"Inspect live sidebar layout and spacing"}).to_string()}),
            json!({"id":2,"at":ts+500,"who":"subagent","text":json!({"id":"child-uuid-9","name":"","status":"done","model":"gemini-4-neon","prompt":"Inspect live sidebar layout and spacing","summary":"Fixed sidebar truncation."}).to_string()}),
            json!({"id":3,"at":ts+600,"who":"subagent","text":json!({"id":"toolu_2","call_id":"toolu_2","name":"Mobile Fixer","status":"working","prompt":"Audit iPhone composer alignment"}).to_string()}),
        ];
        let subs = task_subagents(&hive, Some(&task), &logs, &[]);
        let (done, live) = (subs.iter().find(|x| x["id"] == "child-uuid-9").unwrap(), subs.iter().find(|x| x["id"] == "toolu_2").unwrap());
        assert_eq!((subs.len(), done["name"].as_str(), done["status"].as_str(), done["summary"].as_str(), live["status"].as_str()), (2, Some("UX Auditor"), Some("done"), Some("Fixed sidebar truncation."), Some("working")));
        assert_eq!(subs[0]["id"].as_str(), Some("toolu_2"), "working subagent must always sort above done subagent");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn subagents_sort_and_history_parse_full_agy_transcript_and_db_fallback() {
        let dir = std::env::temp_dir().join(format!("hive-state-sub-hist-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
        let (agy_home, ts) = (dir.join("agy-home-1"), now());
        let brain = agy_home.join(".gemini/antigravity-cli/brain");
        let (ptx, ctx) = (brain.join("parent-99/.system_generated/logs/transcript_full.jsonl"), brain.join("child-uuid-42/.system_generated/logs/transcript_full.jsonl"));
        std::fs::create_dir_all(ptx.parent().unwrap()).unwrap(); std::fs::create_dir_all(ctx.parent().unwrap()).unwrap();
        let full_prompt = format!("Verify the deployed donations UX and mobile grid across all breakpoints: {}", "detail ".repeat(90));
        std::fs::write(&ptx, format!("{}\n{}\n{}\n",
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nFix donations UX\n</USER_REQUEST>"}),
            json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"invoke_subagent","args":{"Role":"Live Donations QA Verifier","Prompt":full_prompt,"Model":"flash"}}]}),
            json!({"type":"GENERIC","content":"Created At: now\nCreated the following subagent:\n{\n  \"conversationId\": \"child-uuid-42\"\n}"}),
        )).unwrap();
        std::fs::write(&ctx, format!("{}\n{}\n{}\n{}\n{}\n{}\n",
            json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM_SDK","content":"SessionStart hook rules"}),
            json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:00:00Z sender=parent-99 priority=HIGH content={full_prompt}\n</SYSTEM_MESSAGE>")}),
            json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"read_file","args":{"Path":"\"src/App.svelte\""}},{"name":"run_command","args":{"CommandLine":"npm test"}}]}),
            json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":"<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:01:00Z sender=child-uuid-42/task-9 priority=NORMAL content=Command exited 0\n</SYSTEM_MESSAGE>"}),
            json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"send_message","args":{"Recipient":"parent-99","Message":"Verified 0px horizontal overflow and all 99 tests passing."}}]}),
            json!({"type":"PLANNER_RESPONSE","content":"Done — reported verification to parent."}),
        )).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
        let (st_task, mk) = (json!({"id":9,"status":"working","agent_kind":"antigravity","agent_name":"antigravity:p-sort","agent_thread":""}), |id: &str, at: i64, st: &str, p: &str| json!({"id":1,"at":at,"who":"subagent","text":json!({"id":id,"name":id,"status":st,"prompt":p}).to_string()}));
        assert_eq!(task_subagents(&hive, Some(&st_task), &[mk("w-old", ts-50_000, "working", "A"), mk("w-new", ts-10_000, "running", "B"), mk("d-newest", ts-1_000, "done", "C"), mk("e-fail", ts-2_000, "error", "D"), mk("q-wait", ts-20_000, "queued", "E")], &[]).iter().filter_map(|x| x["id"].as_str()).collect::<Vec<_>>(), vec!["w-new", "w-old", "q-wait", "d-newest", "e-fail"]);
        let (aid, tid) = (hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:parent-99','external','working','parent-99',0,1,1)", &[]), hive.add_task(0, &json!({"title":"Parent session","provider":"antigravity"})));
        hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));
        hive.log(aid, tid, 0, "subagent", &json!({"id":"sub-deadbeef1234","name":"Live Donations QA Verifier","status":"working","model":"flash","prompt":hive_protocol::short(&full_prompt, 400),"summary":""}).to_string());
        let task = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)).unwrap();
        let subs = task_subagents(&hive, Some(&task), &hive.db.all("select id, at, who, text from log where who='subagent' and task_id=?", args!(tid)), &[]);
        assert_eq!((subs.len(), subs[0]["id"].as_str(), subs[0]["prompt"].as_str().unwrap().len() > 600), (1, Some("child-uuid-42"), true));
        for qid in ["sub-deadbeef1234", "child-uuid-42"] {
            let rows = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, qid).body).unwrap()["log"].as_array().unwrap().clone();
            let owners: Vec<&str> = rows.iter().filter(|r| r["who"] == "owner").filter_map(|r| r["text"].as_str()).collect();
            assert_eq!((owners.len(), owners[0].len() > 600 && !owners[0].ends_with('…')), (1, true));
            assert!(rows.iter().any(|r| r["who"] == "tool" && r["text"].as_str().unwrap_or("").contains("src/App.svelte") && !r["text"].as_str().unwrap_or("").contains("\\\"src/App.svelte\\\"")) && rows.iter().any(|r| r["who"] == "worker" && r["text"].as_str().unwrap_or("").contains("0px horizontal overflow")));
        }
        use std::io::Write;
        writeln!(std::fs::OpenOptions::new().append(true).open(&ptx).unwrap(), "{}", json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":"<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:02:00Z sender=child-uuid-42 priority=HIGH content=Child report\n</SYSTEM_MESSAGE>"})).unwrap();
        assert!(!hive_protocol::read_local_transcript_delta(&agy_home, "antigravity:parent-99", tid, 0, 0).unwrap().1.iter().any(|r| r["who"] == "owner" && r["text"].as_str().unwrap_or("").contains("Child report")));
        hive.log(aid, tid, 0, "subagent", &json!({"id":"db-sub-1","name":"Remote Worker","status":"working","prompt":"Short"}).to_string());
        hive.log(aid, tid, 0, "subagent", &json!({"id":"db-sub-1","name":"Remote Worker","status":"done","prompt":"Much longer untruncated prompt for remote worker","summary":"Finished DB audit"}).to_string());
        let db_log = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, "db-sub-1").body).unwrap()["log"].as_array().unwrap().clone();
        assert_eq!((db_log.len(), db_log[0]["text"].as_str(), db_log[1]["text"].as_str()), (2, Some("Much longer untruncated prompt for remote worker"), Some("Finished DB audit")));
        let child_tid = hive.add_task(0, &json!({"title":"Child Hive task","quote":"Full child Hive brief"}));
        hive.log(0, child_tid, 0, "agent", "Child completed work");
        let ch_log = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, &format!("task:{child_tid}")).body).unwrap()["log"].as_array().unwrap().clone();
        assert!(ch_log.iter().any(|r| r["who"] == "owner" && r["text"] == "Full child Hive brief") && ch_log.iter().any(|r| r["who"] == "agent" && r["text"] == "Child completed work"));
        let (t_out, t_sib) = (hive.add_task(0, &json!({"title":"Diagnose plateau","provider":"antigravity"})), hive.add_task(0, &json!({"title":"Complete Svelte 5 cutover","provider":"antigravity"})));
        hive.db.run("update tasks set agent_id=?, status='working', outcome='Real diagnosis outcome', progress='Original progress' where id=?", args!(aid, t_out)); hive.db.run("update tasks set agent_id=?, status='working', progress='' where id=?", args!(aid, t_sib));
        assert_eq!((handle_task_progress(&hive, t_out, &json!({"who":"agent","text":"Unrelated session wrap-up"})).status, handle_task_progress(&hive, t_sib, &json!({"who":"agent","text":"Unrelated session wrap-up"})).status), (200, 200));
        let r_out = hive.db.get("select outcome, progress from tasks where id=?", args!(t_out)).unwrap();
        assert_eq!((s(&r_out["outcome"]).as_str(), s(&r_out["progress"]).as_str(), s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str()), ("Real diagnosis outcome", "Original progress", ""));
        assert_eq!((handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","name":"SvelteKit Engineer","status":"working","prompt":"Finish SSR"}).to_string()})).status, handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","status":"working","heartbeat":true,"summary":"Editing src/App.svelte"}).to_string()})).status), (200, 200));
        assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str(), hive.db.all("select id from log where task_id=? and who='subagent'", args!(t_sib)).len()), ("Subagent (SvelteKit Engineer): Editing src/App.svelte", 1));
        assert_eq!(handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","status":"done","summary":"Stopped"}).to_string()})).status, 200);
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str(), "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_done_and_needs_tasks_stay_read_across_heartbeats_logs_and_metadata_touches() {
        let dir = std::env::temp_dir().join(format!("hive-state-read-sticky-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
        let hive = Arc::new(Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()));
        let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
        let api = |m: &str, p: &str, body: Value| -> (u16, Value) {
            let bytes = if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() };
            let r = crate::api::handle(&hive, crate::api::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: bytes, peer: "127.0.0.1".into() });
            (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        };
        let aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:sess-read','external','working','sess-read',0,1,1)", &[]);
        let old = now() - 120_000;
        let t_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,progress,at,updated,mode) values(1,'demo','Build parser','Build parser','done',?,'Verified parser output.','[done] Verified parser output.',?,?,'checklist')", args!(aid, old, old));
        let t_needs = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,why,need,progress,at,updated,mode) values(1,'demo','Confirm release scope','Confirm scope','needs',?,'Initial scope proposal.','Need direction','Pick option A or B','[blocked] Pick option A or B',?,?,'checklist')", args!(aid, old, old));
        let t_work = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Active worker','Run suite','working',?,'Running suite',?,?,'checklist')", args!(aid, old, old));
        hive.log(aid, t_done, 0, "done", "Verified parser output.");
        hive.log(aid, t_needs, 0, "needs you", "Pick option A or B");

        // 1. Marking done & needs read persists reviewed_at >= updated, advances checked_log_id, and clears unread_updates.
        for tid in [t_done, t_needs] {
            let (st, v) = api("POST", &format!("/api/tasks/{tid}/review"), json!({"reviewed": true}));
            assert_eq!((st, v["ok"].as_bool(), v["reviewed_at"].as_i64()), (200, Some(true), Some(old)));
        }
        let (_, st0) = api("GET", "/api/state", Value::Null);
        let find_t = |st: &Value, id: i64| st["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap().clone();
        for tid in [t_done, t_needs] {
            let t = find_t(&st0, tid);
            assert!(t["reviewed_at"].as_i64().unwrap() >= t["updated"].as_i64().unwrap() && t["checked_at"].as_i64().unwrap() > 0 && t["checked_log_id"].as_i64().unwrap() > 0 && t["unread_updates"].as_i64() == Some(0), "task {tid} must be read with 0 unread_updates: {t}");
        }

        // 2. Background subagent heartbeats, log_only posts, tool logs, sibling view sync, start_tasks, metadata edits, and identical end_tasks retries must NOT bump updated or flip read tasks back to unread.
        for tid in [t_done, t_needs] {
            assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"subagent","text":json!({"id":"sub-bg-1","name":"Background Worker","status":"working","heartbeat":true,"summary":"Running checks"}).to_string()})).status, 200);
            assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"subagent","text":json!({"id":"sub-bg-1","name":"Background Worker","status":"done","summary":"Finished"}).to_string()})).status, 200);
            assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"agent","text":"Trailing log line","log_only":true})).status, 200);
            assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"tool-item","text":"{\"tool\":\"shell\",\"status\":\"completed\"}"})).status, 200);
            assert!(ops::report_progress(&hive, crate::db::ops::Actor { agent_id: aid, task_id: tid, role: crate::db::ops::Role::Worker }, "working", "Stray progress", "").is_ok());
            assert!(ops::grant_nodes(&hive, crate::db::ops::Actor { agent_id: 0, task_id: 0, role: crate::db::ops::Role::Owner }, tid, &["mac".into()]).is_ok());
            assert!(hive.update_task_depends_on(tid, &json!([])).is_ok());
            assert!(hive.handoff_task_node(tid, "vm", "test").is_ok());
        }
        // Sibling canvas broadcast updates view_rev on sibling `needs` task WITHOUT bumping updated or flipping it unread.
        assert!(ops::set_task_view(&hive, t_work, "<main><h2>Live Board</h2></main>", &json!({})).is_ok());
        // No-op clear_view on done task and start_tasks on already-done task must also leave updated untouched.
        assert!(ops::set_task_view(&hive, t_done, "", &Value::Null).is_ok());
        assert!(crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": t_done, "estimated_mins": 5})).is_ok());
        // Idempotent duplicate end_tasks with identical outcome/need must preserve read state.
        let opts2 = json!([{"label":"Option A"},{"label":"Option B"}]);
        hive.tool_inner("end_tasks", &json!({"tasks":[{"task":t_done,"done":true,"outcome":"Verified parser output."},{"task":t_needs,"done":false,"outcome":"Initial scope proposal.","why":"Need direction","need":"Pick option A or B","options":opts2}]}), aid, t_work).unwrap();

        for tid in [t_done, t_needs] {
            let row = hive.db.get("select status, updated, reviewed_at, progress, view_rev from tasks where id=?", args!(tid)).unwrap();
            assert_eq!((row["updated"].as_i64(), row["reviewed_at"].as_i64()), (Some(old), Some(old)), "non-substantive touches must never bump updated or un-read task {tid}: {row}");
        }
        assert!(hive.db.get("select view_rev from tasks where id=?", args!(t_needs)).unwrap()["view_rev"].as_i64().unwrap_or(0) >= 1, "sibling needs task still receives view_rev");
        assert!(s(&hive.db.get("select progress from tasks where id=?", args!(t_needs)).unwrap()["progress"]).contains("Pick option A or B"));

        // Subagent heartbeat on active `working` task STILL updates progress and updated.
        assert_eq!(handle_task_progress(&hive, t_work, &json!({"who":"subagent","text":json!({"id":"sub-act-1","name":"Active Worker","status":"working","heartbeat":true,"summary":"Compiling"}).to_string()})).status, 200);
        let w_row = hive.db.get("select updated, progress from tasks where id=?", args!(t_work)).unwrap();
        assert!(w_row["updated"].as_i64().unwrap() > old && s(&w_row["progress"]).contains("Compiling"));

        // Owner manual "Mark done" marks task done AND already read.
        let aid_m = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:manual','worker','working','manual',0,1,1)", &[]);
        let t_man = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(1,'demo','Manual close','q','working',?,?,?,'direct')", args!(aid_m, old, old));
        hive.end_task(t_man, &json!({"done":true,"manual":true,"outcome":"Closed from Board"})).unwrap();
        let m_row = hive.db.get("select status, updated, reviewed_at from tasks where id=?", args!(t_man)).unwrap();
        assert!(s(&m_row["status"]) == "done" && m_row["reviewed_at"].as_i64().unwrap() >= m_row["updated"].as_i64().unwrap() && m_row["reviewed_at"].as_i64().unwrap() > 0);

        // 3. Genuinely NEW substantive outcome/need updates DO reset reviewed_at=0 and bump updated (marking unread!).
        let opts3 = json!([{"label":"Option A"},{"label":"Option B"},{"label":"Option C"}]);
        hive.tool_inner("end_tasks", &json!({"tasks":[{"task":t_done,"done":true,"outcome":"Verified parser output + added edge-case benchmarks."},{"task":t_needs,"done":false,"outcome":"Expanded scope proposal.","why":"Updated options","need":"Pick option A, B, or C","options":opts3}]}), aid, t_work).unwrap();
        for tid in [t_done, t_needs] {
            let row = hive.db.get("select updated, reviewed_at from tasks where id=?", args!(tid)).unwrap();
            assert!(row["updated"].as_i64().unwrap() > old && row["reviewed_at"].as_i64() == Some(0), "new substantive update must mark task {tid} unread: {row}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_reports_outcome_revisions_and_guards_agent_progress_attribution() {
        let dir = std::env::temp_dir().join(format!("hive-state-rev-prog-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
        let hive = Arc::new(Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()));
        let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
        let get_task = |tid: i64| -> Value {
            let r = crate::api::handle(&hive, crate::api::Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: vec![], peer: "127.0.0.1".into() });
            serde_json::from_slice::<Value>(&r.body).unwrap()["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap().clone()
        };
        let (aid_s, aid_m, ts) = (
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:solo','external','working','solo',0,1,1)", &[]),
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:multi','external','working','multi',0,1,1)", &[]),
            now(),
        );
        // 1. Short outcome with 0 archived revisions -> outcome_rev_count=0, outcome_complete=true; after update archives rev 1 -> outcome_rev_count=1, outcome_complete=false.
        let t_rev = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,at,updated,mode) values(1,'demo','Rev track','Rev track','done',?,'v1 short outcome',?,?,'external')", args!(aid_s, ts, ts));
        let st0 = get_task(t_rev);
        assert_eq!((st0["outcome_rev_count"].as_i64(), st0["outcome_complete"].as_bool()), (Some(0), Some(true)));
        hive.db.run("update tasks set outcome='v2 short outcome', updated=? where id=?", args!(ts + 1000, t_rev));
        let st1 = get_task(t_rev);
        assert_eq!((st1["outcome_rev_count"].as_i64(), st1["outcome_complete"].as_bool()), (Some(1), Some(false)));

        // 2. handle_task_progress: who=='agent' updates single active task without outcome, NEVER overwrites on log_only, settled, has_out, or multi() (even with explicit progress field).
        let t_solo = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Solo active','q','working',?,'',?,?,'external')", args!(aid_s, ts, ts));
        assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Log only note","progress":"Ignored","log_only":true})).status, 200);
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "");
        assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Compiling release binary"})).status, 200);
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "Compiling release binary");
        hive.db.run("update tasks set outcome='Saved draft' where id=?", args!(t_solo));
        assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Wrap-up","progress":"Overwritten progress"})).status, 200);
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "Compiling release binary");
        assert_eq!(handle_task_progress(&hive, t_rev, &json!({"who":"agent","text":"Late reply","progress":"Should not stamp done"})).status, 200);
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_rev)).unwrap()["progress"]), "");
        let t_m1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Multi A','q','working',?,'Keep A',?,?,'external')", args!(aid_m, ts, ts));
        let t_m2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Multi B','q','working',?,'Keep B',?,?,'external')", args!(aid_m, ts, ts));
        assert_eq!(handle_task_progress(&hive, t_m1, &json!({"who":"agent","text":"Multi wrap-up","progress":"Clobber A"})).status, 200);
        assert_eq!(handle_task_progress(&hive, t_m2, &json!({"who":"agent","text":"Multi wrap-up","progress":"Clobber B"})).status, 200);
        assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(t_m1)).unwrap()["progress"]).as_str(), s(&hive.db.get("select progress from tasks where id=?", args!(t_m2)).unwrap()["progress"]).as_str()), ("Keep A", "Keep B"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn child_task_subagent_history_includes_dedicated_agent_checklist_logs() {
        let dir = std::env::temp_dir().join(format!("hive-sub-hist-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let hive = crate::hive::Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
        let parent = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'demo','Lead','Lead','working',10,1,1,'direct')", &[]);
        let sub_aid = hive.db.run("insert into agents(kind,name,role,status,task_id,at,updated) values('agy','CSS worker','subagent','working',0,1,1)", &[]);
        let child = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'demo','Check CSS','Check CSS','working',?,2,2,'direct')", args!(sub_aid));
        let sub_ck = hive.db.run("insert into tasks(request_id,project,title,status,agent_id,mode,at,updated) values(0,'demo','Inspect CSS step','done',?,'checklist',3,3)", args!(sub_aid));
        hive.log(sub_aid, child, 0, "agent", "Scanning stylesheet rules.");
        hive.log(sub_aid, sub_ck, 0, "done", "Finished CSS audit step.");
        hive.log(10, parent, 0, "agent", "Parent-only log must not leak.");
        let res = subagent_history(&hive, parent, &format!("task-{child}"));
        assert_eq!(res.status, 200);
        let body: Value = serde_json::from_slice(&res.body).unwrap();
        assert_eq!((body["subagent"]["kind"].as_str(), body["subagent"]["task_id"].as_i64(), body["subagent"]["name"].as_str()), (Some("child_task"), Some(child), Some("Check CSS")));
        let rows = body["log"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["text"] == "Scanning stylesheet rules.") && rows.iter().any(|r| r["text"] == "Finished CSS audit step.") && !rows.iter().any(|r| r["text"] == "Parent-only log must not leak."));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_batches_joins_caps_done_checklists_keeps_project_counts_and_caches() {
        let dir = std::env::temp_dir().join(format!("hive-state-perf-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("hive.db").to_string_lossy());
        let hive = Hive::new(db, dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
        let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
        let call_state = |q: &[(&str, &str)]| -> crate::http::Res {
            crate::api::handle(&hive, crate::api::Req {
                method: "GET".into(), path: "/api/state".into(),
                query: q.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
                headers: [("authorization".into(), auth.clone())].into(), body: vec![], peer: "127.0.0.1".into(),
            })
        };
        ops::upsert_project_full(&hive, ops::Actor::owner(), "PerfDemo", "Perf Demo", "", None, (None, None)).unwrap();
        let ts = now();
        let aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:perf','external','working','perf',0,?,?)", args!(ts, ts));
        let aid2 = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:title','external','working','title',0,?,?)", args!(ts, ts));
        let t_q = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Run perf audit','q','working',?,'direct',?,?)", args!(aid, ts - 5000, ts - 5000));
        let t_q2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','Should we optimize?','q','working',?,'direct',?,?)", args!(aid2, ts - 5000, ts - 5000));
        let t_clean2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','State Perf Engine','q','working',?,'direct',?,?)", args!(aid2, ts - 4000, ts - 4000));
        let t_work_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Active checklist step','q','working',?,'checklist',?,?)", args!(aid, ts - 3000, ts - 3000));
        let t_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'perfdemo','Blocked step','q','waiting_on',?,'checklist',?,?,?)", args!(aid, t_work_ck, ts - 2000, ts - 2000));
        // 70 done checklist items: 9 oldest read (pruned), 1 very old pinned read (kept), 5 older unread (kept first), 55 newest read (kept).
        let pinned_id = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,pinned,reviewed_at,at,updated) values(0,'perfdemo','Old pinned done','q','done',?,'checklist',1,?,?,?)", args!(aid, ts - 200_000, ts - 200_000, ts - 200_000));
        let mut pruned_ids = Vec::new();
        for i in 0..9 {
            let u = ts - 150_000 + i * 100;
            pruned_ids.push(hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',?,?,?)", args!(format!("Old read {i}"), aid, u, u, u)));
        }
        let mut unread_ids = Vec::new();
        for i in 0..5 {
            let u = ts - 90_000 + i * 100;
            unread_ids.push(hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',0,?,?)", args!(format!("Older unread {i}"), aid, u, u)));
        }
        for i in 0..55 {
            let u = ts - 10_000 + i * 100;
            hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',?,?,?)", args!(format!("Recent read {i}"), aid, u, u, u));
        }
        // Excluded from project done_count: owner task and Imported session.
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,assignee,mode,at,updated) values(0,'perfdemo','Owner done','q','done',0,'owner','direct',?,?)", args!(ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Imported done','Imported session','done',?,'external',?,?)", args!(aid, ts, ts));
        for st in ["done", "done", "failed", "done"] {
            hive.db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('vm','shell','{}',?,'ok',?,?)", args!(st, aid, ts));
        }
        hive.bump();

        let res1 = call_state(&[]);
        assert_eq!(res1.status, 200);
        let st1: Value = serde_json::from_slice(&res1.body).unwrap();
        let proj = st1["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "PerfDemo").unwrap();
        assert_eq!((proj["done_count"].as_i64(), proj["unread_done_count"].as_i64()), (Some(70), Some(5)));

        let tasks = st1["tasks"].as_array().unwrap();
        let done_ck: Vec<&Value> = tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && s(&t["mode"]) == "checklist" && s(&t["status"]) == "done").collect();
        let unpinned_done_ck = done_ck.iter().filter(|t| t["pinned"].as_i64().unwrap_or(0) == 0).count();
        assert_eq!(unpinned_done_ck, 20, "unpinned done checklist rows must keep 5 unread + 15 newest read per agent");
        assert!(done_ck.iter().any(|t| t["id"].as_i64() == Some(pinned_id)), "old pinned done checklist row must stay");
        for uid in &unread_ids { assert!(done_ck.iter().any(|t| t["id"].as_i64() == Some(*uid)), "unread done row {uid} must be prioritized"); }
        for pid in &pruned_ids { assert!(!done_ck.iter().any(|t| t["id"].as_i64() == Some(*pid)), "old read row {pid} must be capped"); }
        assert!(tasks.iter().any(|t| t["id"].as_i64() == Some(t_work_ck)), "non-done checklist task must stay");

        let q_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_q)).unwrap();
        let q2_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_q2)).unwrap();
        let dep_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_dep)).unwrap();
        assert_eq!((s(&q_row["session_title"]).as_str(), q_row["tool_calls"].as_i64(), q_row["tool_errors"].as_i64()), ("Perf Demo", Some(4), Some(1)));
        assert_eq!((s(&q2_row["session_title"]).as_str(), q2_row["tool_calls"].as_i64(), q2_row["tool_errors"].as_i64()), ("State Perf Engine", Some(0), Some(0)));
        assert!(["depends_on_ids", "blocked_by", "depends_on_titles", "depends_on_json"].iter().all(|k| q_row.get(*k).is_none()));
        assert_eq!((&dep_row["depends_on_ids"], &dep_row["blocked_by"], &dep_row["depends_on_titles"], dep_row.get("depends_on_json").is_none()), (&json!([t_work_ck]), &json!([t_work_ck]), &json!(["Active checklist step"]), true));

        // Popup endpoint also uses batch session_title & agent_task_count lookups cleanly.
        let pop: Value = serde_json::from_slice(&call_state(&[("view", "popup")]).body).unwrap();
        let pop_row = pop["tasks"].as_array().unwrap().iter().find(|t| t["agent_id"].as_i64() == Some(aid2)).unwrap();
        assert_eq!((s(&pop_row["session_title"]).as_str(), pop_row["id"].as_i64().is_some_and(|id| id == t_clean2 || id == t_q2)), ("State Perf Engine", true));

        // In-memory STATE_CACHE returns identical cached bytes on unchanged state_ver and invalidates on hive.bump().
        let res2 = call_state(&[]);
        assert_eq!((res2.status, res2.body == res1.body, res2.headers == res1.headers), (200, true, true));
        hive.db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('vm','shell','{}','failed','err',?,?)", args!(aid, ts));
        let res_cached = call_state(&[]);
        assert_eq!(res_cached.body, res1.body, "unchanged state_ver must serve cached bytes with 0 SQL queries");
        hive.bump();
        let st_fresh: Value = serde_json::from_slice(&call_state(&[]).body).unwrap();
        let q_fresh = st_fresh["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_q)).unwrap();
        assert_eq!((q_fresh["tool_calls"].as_i64(), q_fresh["tool_errors"].as_i64()), (Some(5), Some(2)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_caps_external_done_per_agent_and_matches_visible_unread_excluding_subagents() {
        let dir = std::env::temp_dir().join(format!("hive-state-ext-unread-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("hive.db").to_string_lossy());
        let hive = Hive::new(db, dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
        let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
        let api = |m: &str, p: &str, body: Value| -> Value {
            let bytes = if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() };
            let r = crate::api::handle(&hive, crate::api::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: bytes, peer: "127.0.0.1".into() });
            assert_eq!(r.status, 200);
            serde_json::from_slice(&r.body).unwrap()
        };
        ops::upsert_project_full(&hive, ops::Actor::owner(), "alpha-ext", "Alpha Ext", "", None, (Some("/tmp/alpha-ext"), None)).unwrap();
        ops::upsert_project_full(&hive, ops::Actor::owner(), "beta-ext", "Beta Ext", "", None, (Some("/tmp/beta-ext"), None)).unwrap();
        let ts = now();
        let aid_a = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:alpha','external','working','alpha',0,?,?)", args!(ts, ts));
        let aid_b = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:beta','external','working','beta',0,?,?)", args!(ts, ts));
        let aid_sec = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:secondary','worker','done','sec',0,?,?)", args!(ts, ts));
        let aid_sys = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','Index My Life (Incremental Sync)','worker','done','sys',0,?,?)", args!(ts, ts));
        let root_a = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'alpha-ext','Active Alpha','q','working',?,'external',?,?)", args!(aid_a, ts, ts));
        // Alpha has 20 older unread + 50 read external done tasks (incl. alias path project value); Beta has 70 newer read external done tasks.
        for i in 0..20 {
            let u = ts - 120_000 + i * 100;
            let p = if i == 0 { "/tmp/alpha-ext" } else { "alpha-ext" };
            hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,?,?,'q','done',?,'external',0,?,?)", args!(p, format!("Alpha unread {i}"), aid_a, u, u));
        }
        for i in 0..50 {
            let u = ts - 40_000 + i * 100;
            hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext',?,'q','done',?,'external',?,?,?)", args!(format!("Alpha read {i}"), aid_a, u, u, u));
        }
        for i in 0..70 {
            let u = ts - 10_000 + i * 100;
            hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'beta-ext',?,'q','done',?,'external',?,?,?)", args!(format!("Beta read {i}"), aid_b, u, u, u));
        }
        // Hidden unread done tasks in alpha-ext: explicit subagent, secondary non-lead worker, and system service must NOT inflate done_count or unread_done_count.
        let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','sub',?,'direct','')", args!(ts, json!({"parent_task_id": root_a}).to_string()));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(?,'alpha-ext','Subagent done','q','done',?,'direct',0,?,?)", args!(sub_req, aid_sec, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext','Secondary worker done','q','done',?,'checklist',0,?,?)", args!(aid_sec, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext','Index My Life (Incremental Sync)','q','done',?,'direct',0,?,?)", args!(aid_sys, ts, ts));
        hive.bump();

        let st = api("GET", "/api/state", Value::Null);
        let alpha = st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-ext").unwrap();
        let beta = st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "beta-ext").unwrap();
        let visible_alpha_unread = st["tasks"].as_array().unwrap().iter().filter(|t| {
            let p = s(&t["project"]);
            (p == "alpha-ext" || p == "/tmp/alpha-ext") && s(&t["status"]) == "done" && t["is_subagent"] != true && t["is_system_service"] != true && !(t["reviewed_at"].as_i64().unwrap_or(0) > 0 && t["reviewed_at"].as_i64().unwrap_or(0) >= t["updated"].as_i64().unwrap_or(0))
        }).count();
        assert_eq!(visible_alpha_unread, 20, "all 20 unread external tasks must survive per-agent capping despite 70 newer external tasks in another project");
        assert_eq!((alpha["done_count"].as_i64(), alpha["unread_done_count"].as_i64()), (Some(70), Some(20)));
        assert_eq!((beta["done_count"].as_i64(), beta["unread_done_count"].as_i64()), (Some(70), Some(0)));

        // Mark-all-read on project lead clears canonical slug + path alias tasks cleanly.
        let mar = api("POST", "/api/tasks/mark-all-read", json!({"project": "alpha-ext", "agent_id": aid_a}));
        assert!(mar["ok"] == true && mar["updated"].as_i64().unwrap_or(0) >= 20);
        let st2 = api("GET", "/api/state", Value::Null);
        let alpha2 = st2["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-ext").unwrap();
        assert_eq!(alpha2["unread_done_count"].as_i64(), Some(0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_filters_ephemeral_projects_keeps_agent_titles_consistent_and_marks_session_roots() {
        let dir = std::env::temp_dir().join(format!("hive-state-root-scratch-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
        let (auth, ts) = (format!("Bearer {}", crate::api::new_token(&hive, "test")), now());
        hive.db.run("insert into projects(slug,title,summary,default_nodes,path,status,updated) values('scratch','scratch','','[]','','active',?),('general','general','','[]','','active',?),('_general','_general','','[]','','active',?),('real-proj','Real Proj','','[]','','active',?)", args!(ts, ts, ts, ts));
        let (a_g, a_m, a_r, a_s) = (
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:595','external','idle','595',0,?,?)", args!(ts, ts)),
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:601','external','idle','601',0,?,?)", args!(ts, ts)),
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:root','worker','working','root',0,?,?)", args!(ts, ts)),
            hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:solo','worker','working','solo',0,?,?)", args!(ts, ts)),
        );
        let t_g1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'scratch','Build camera-tracked board game recorder and replay UI','q','done',?,'external',?,?)", args!(a_g, ts - 5000, ts - 5000));
        let t_g2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','Refine occlusion tracking','q','done',?,'external',?,?)", args!(a_g, ts - 2000, ts - 2000));
        let t_m = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'scratch','Local Model 30B','q','done',?,'external',?,?)", args!(a_m, ts - 3000, ts - 3000));
        let t_r = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'real-proj','Session Root Anchor','q','done',?,'direct',0,?,?)", args!(a_r, ts - 4000, ts - 4000));
        let t_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'real-proj','Actual deliverable','q','done',?,'checklist',?,?,?)", args!(a_r, ts - 1000, ts - 1000, ts - 1000));
        let t_s = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'real-proj','Solo direct','q','working',?,'direct',?,?)", args!(a_s, ts - 1000, ts - 1000));
        let t_o = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,assignee,mode,at,updated) values(0,'real-proj','Owner action','q','open',?,'owner','direct',?,?)", args!(a_r, ts - 1000, ts - 1000));
        assert!(ops::list_projects(&hive).iter().all(|p| !matches!(s(&p["slug"]).to_ascii_lowercase().as_str(), "scratch" | "general" | "_general")));
        let st: Value = serde_json::from_slice(&crate::api::handle(&hive, crate::api::Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), auth)].into(), body: vec![], peer: "127.0.0.1".into() }).body).unwrap();
        let find_t = |id: i64| st["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap();
        assert_eq!((s(&find_t(t_g1)["session_title"]).as_str(), s(&find_t(t_g2)["session_title"]).as_str(), s(&find_t(t_m)["session_title"]).as_str()), ("Camera-tracked board game recorder", "Camera-tracked board game recorder", "Local Model 30B"));
        assert_eq!((&find_t(t_r)["is_session_root"], &find_t(t_ck)["is_session_root"], &find_t(t_s)["is_session_root"], &find_t(t_o)["is_session_root"], &find_t(t_m)["is_session_root"]), (&json!(true), &json!(false), &json!(false), &json!(false), &json!(false)));
        assert_eq!(st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "real-proj").unwrap()["unread_done_count"].as_i64(), Some(0));
        std::fs::remove_dir_all(&dir).ok();
    }
}
