//! Out-of-band Ambient Hive Manager: deterministic hygiene + gated compact LLM consolidation.
//! Never modifies, merges, or deletes the owner's raw Ideas/Notes (`kind='note'`) or transcripts.
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

const PROTECTED_OBJECT_KINDS: &[&str] = &["note", "transcript", "calendar_sync", "life_pulse", "nudge", "code_audit", "manager_decision", "hive_event", "approval_allow", "clarification_trajectory", "action_default", "index_life_config", "life_goal", "life_signal", "knowledge_node", "opportunity", "life_plan", "life_planner_config", "life_planner_prefs", "life_planner_history", "life_coach_model", "manager_status", "compiled_brief", "hive_config", "specialist_agent"];

pub fn index_life_config(hive: &Hive) -> Value {
    let cur = hive.db.get("select data_json from objects where kind='index_life_config' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    json!({"enabled": cur["enabled"].as_bool().unwrap_or(true), "exclude": cur["exclude"].as_array().cloned().unwrap_or_default(), "provider": s(&cur["provider"]), "model": s(&cur["model"]), "effort": if s(&cur["effort"]).is_empty() { "medium".into() } else { s(&cur["effort"]) }, "sync_model": s(&cur["sync_model"]), "sync_effort": s(&cur["sync_effort"]), "interval_hours": cur["interval_hours"].as_i64().unwrap_or(24).clamp(12, 168), "cooldown_mins": cur["cooldown_mins"].as_i64().unwrap_or(720).clamp(360, 1440), "last_run_at": cur["last_run_at"].as_i64().unwrap_or(0)})
}
pub fn save_index_life_config(hive: &Hive, patch: &Value) -> Result<Value, String> {
    let mut cfg = index_life_config(hive);
    if let Some(v) = patch["enabled"].as_bool() { cfg["enabled"] = json!(v); }
    if patch["exclude"].is_array() { cfg["exclude"] = patch["exclude"].clone(); }
    for k in ["provider", "model", "effort", "sync_model", "sync_effort"] { if patch[k].is_string() { cfg[k] = patch[k].clone(); } }
    if let Some(h) = patch["interval_hours"].as_i64() { cfg["interval_hours"] = json!(h.clamp(12, 168)); }
    if let Some(c) = patch["cooldown_mins"].as_i64() { cfg["cooldown_mins"] = json!(c.clamp(360, 1440)); }
    if let Some(t) = patch["last_run_at"].as_i64() { cfg["last_run_at"] = json!(t.max(0)); }
    let pay = json!({"kind": "index_life_config", "scope": "", "status": "open", "title": "Index My Life Continuous Sync", "data": cfg});
    match hive.db.get("select id from objects where kind='index_life_config' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) { Some(eid) => ops::update_object(hive, eid, &pay)?, None => ops::put_object(hive, &pay)? };
    Ok(cfg)
}
pub fn research_backing() -> Value { json!([{"area":"Active Acknowledgments","summary":"Counts only active agent citations, check_cmd passes, and memory acks instead of passive prompt injections, while exempting negative guardrails from silent-compliance bias.","sources":["MemRL (2025)","ACE Utility (2025)","ACT-R Activation"]},{"area":"Knowledge Base & Soft-Archive","summary":"Stores durable facts with free-form categories and bi-temporal soft-archiving so synthesized or superseded entries remain auditable and 1-click restorable.","sources":["Graphiti Bi-Temporal Memory (arXiv:2501.13956)","Letta MemFS"]},{"area":"Async Out-of-Band Manager","summary":"Reconciles rules, synthesizes fragmented memory rows, and consolidates ad-hoc object kinds asynchronously over shared state without blocking active agents.","sources":["Google/MIT Multi-Agent Scaling (arXiv:2512.08296)","Letta Sleep-Time Compute (arXiv:2504.13171)","Mintzberg & Brooks's Law"]},{"area":"Proactive Clarification","summary":"Decouples pre-flight ambiguity detection from execution before committing work, compounding answers into preference memory and logging trajectories.","sources":["Su & Cardie Action-Judgment Dissociation (arXiv:2605.25284)","UserBench (arXiv:2507.22034)","InteractComp (arXiv:2510.24668)","PRELUDE / CIPHER"]}]) }
pub fn emit_event(hive: &Hive, kind: &str, scope: &str, ref_id: i64, summary: &str) {
    let ts = now(); let data = json!({"event_kind": kind, "ref_id": ref_id, "summary": short(summary, 240), "at": ts});
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'open',?,?,?,?)", args!(scope.trim(), short(&format!("{kind}: {summary}"), 120), data.to_string(), ts, ts));
    hive.db.run("delete from objects where kind='hive_event' and id not in (select id from objects where kind='hive_event' order by id desc limit 200)", &[]);
}
pub fn open_decisions(hive: &Hive, scope_filter: &str) -> Vec<Value> {
    prune_stale_decisions(hive); let sf = scope_filter.trim().to_ascii_lowercase();
    ops::list_objects(hive, "manager_decision", "", "open", "", 40).into_iter().filter(|o| sf.is_empty() || { let sc = s(&o["scope"]).to_ascii_lowercase(); sc.is_empty() || sc == sf || sf.contains(&sc) || sc.contains(&sf) }).collect()
}
pub fn archived_items(hive: &Hive) -> Value { json!({"rules":hive.db.all("select id, text, scope, archived_at, superseded_by from rules where active=0 and coalesce(archived_at,0)>0 order by archived_at desc limit 30",&[]),"memories":hive.db.all("select id, tier, key, title, value, coalesce(json_extract(meta,'$.category'),'') as category, archived_at, superseded_by from memory where coalesce(archived_at,0)>0 order by archived_at desc limit 40",&[]),"objects":hive.db.all("select id, kind, title, updated from objects where status='archived' order by updated desc limit 30",&[])}) }
fn manager_status_row(hive: &Hive) -> (Option<i64>, Value) { let cur = hive.db.get("select id, data_json from objects where kind='manager_status' and status!='deleted' order by id desc limit 1", &[]); (cur.as_ref().and_then(|r| r["id"].as_i64()), cur.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}))) }
fn save_manager_status_data(hive: &Hive, id: Option<i64>, data: Value) { let pay = json!({"kind":"manager_status","scope":"","status":"open","title":"Consolidation Manager","data":data}); let _ = match id { Some(eid) => ops::update_object(hive, eid, &pay), None => ops::put_object(hive, &pay) }; }
fn record_manager_status(hive: &Hive, status: &str, summary: Option<&Value>, llm_ran: bool) {
    let ((id, mut data), ts) = (manager_status_row(hive), now()); data["status"] = json!(status);
    if status == "running" { data["started_at"] = json!(ts); } else { data["last_run_at"] = json!(ts); if llm_ran { data["last_llm_run_at"] = json!(ts); } if let Some(sum) = summary { data["last_summary"] = sum.clone(); let mut hist = data["history"].as_array().cloned().unwrap_or_default(); hist.insert(0, json!({"at": ts, "summary": sum})); hist.truncate(12); data["history"] = Value::Array(hist); } }
    save_manager_status_data(hive, id, data);
}
fn format_pass_summary(sum: &Value) -> String {
    if !sum.is_object() { return String::new(); }
    let h = &sum["hygiene"];
    let mut p: Vec<String> = [(h["contacts_merged"].as_i64(),"contact merged","contacts merged"),(h["orgs_unified"].as_i64(),"org unified","orgs unified"),(h["memories_deduped"].as_i64(),"duplicate merged","duplicates merged"),(h["rules"]["deduped"].as_i64(),"rule deduped","rules deduped"),(h["rule_scope_flagged"].as_i64(),"rule scope review","rule scope reviews"),(sum["retired_rules"].as_i64(),"rule retired","rules retired"),(sum["synthesized_memories"].as_i64(),"memory synthesized","memories synthesized"),(sum["archived_memories"].as_i64(),"stale archived","stale archived"),(sum["upserted_defaults"].as_i64(),"default updated","defaults updated"),(sum["decisions_created"].as_i64(),"decision queued","decisions queued"),(sum["index_gaps"].as_i64(),"index gap","index gaps")].into_iter().filter_map(|(n, sg, pl)| n.filter(|&x| x > 0).map(|x| format!("{x} {}", if x == 1 { sg } else { pl }))).collect();
    if sum["brief_compiled"] == true { p.push("context summary refreshed".into()); }
    if p.is_empty() { let tot = h["backfill"]["total_memory"].as_i64().unwrap_or(0); if tot > 0 { format!("All clean ({tot} entries checked)") } else { "All clean".into() } } else { p.join(", ") }
}
fn backfill_pass_changes(hive: &Hive, pass_at: i64) -> Vec<Value> {
    if pass_at <= 0 { return Vec::new(); }
    let (lo, hi, mut out) = (pass_at.saturating_sub(120_000), pass_at.saturating_add(15_000), Vec::new());
    for r in hive.db.all("select id, kind, scope, title, coalesce(json_extract(data_json,'$.rationale'),'') as rat, coalesce(json_extract(data_json,'$.summary'),'') as sum, coalesce(json_extract(data_json,'$.event_kind'),'') as ek from objects where updated between ? and ? and status!='deleted' and kind in ('action_default','opportunity','manager_decision','hive_event','compiled_brief') order by updated desc limit 24", args!(lo, hi)) {
        let (id, kind, scope, title) = (r["id"].as_i64().unwrap_or(0), s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        let item = match kind.as_str() {
            "action_default" => Some(json!({"kind":"action_default","label":"Default","id":id,"title":title,"detail":scope,"tab":"defaults","open_key":format!("o:{id}")})),
            "opportunity" => Some(json!({"kind":"opportunity","label":"Opportunity","id":id,"title":title,"detail":s(&r["rat"]),"tab":"data","obj_kind":"opportunity","open_key":format!("x:{id}")})),
            "manager_decision" => Some(json!({"kind":"decision","label":"Decision","id":id,"title":title,"detail":s(&r["sum"]),"tab":"agents","open_key":format!("d:{id}")})),
            "hive_event" if s(&r["ek"]) == "index_gap" => Some(json!({"kind":"index_gap","label":"Index gap","id":id,"title":if scope.is_empty() { title } else { scope },"detail":s(&r["sum"]),"tab":"agents"})),
            "compiled_brief" => Some(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":scope,"tab":"brief"})),
            _ => None,
        };
        if let Some(v) = item { out.push(v); }
    }
    out
}
pub fn always_on_agents(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let (ms, il, pending) = (manager_status_row(hive).1, index_life_config(hive), cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"));
    let gap_rows = hive.db.all("select id, scope, updated, coalesce(json_extract(data_json,'$.summary'),title) as summary from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')='index_gap' order by id desc limit 10", &[]);
    let recent_runs: Vec<Value> = hive.db.all("select t.id, t.title, t.status, t.updated, substr(coalesce(t.outcome, t.progress, ''), 1, 200) as summary from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='' or (coalesce(a.role,'')!='external' and (lower(t.title) like 'index my life%' or lower(t.title) like 'learn about me%')) order by t.updated desc, t.id desc limit 8", &[]);
    let (cm_run, active_idx) = (s(&ms["status"]) == "running", recent_runs.iter().find(|r| matches!(s(&r["status"]).as_str(), "open" | "working")));
    let (idx_st, idx_lbl, idx_tid, idx_sum) = if let Some(r) = active_idx { ("indexing", "Indexing live", r["id"].as_i64().unwrap_or(0), short(&s(&r["summary"]), 90)) } else if il["enabled"] == true { ("watching", "Watching", 0, String::new()) } else { ("paused", "Paused", 0, String::new()) };
    let history: Vec<Value> = ms["history"].as_array().into_iter().flatten().map(|h| { let at = h["at"].as_i64().unwrap_or(0); let stored = h["summary"]["changes"].as_array().cloned().unwrap_or_default(); let changes = if !stored.is_empty() { stored } else { backfill_pass_changes(hive, at) }; json!({"at": at, "summary_text": format_pass_summary(&h["summary"]), "llm_error": s(&h["summary"]["llm_error"]), "changes": changes}) }).collect();
    let orch_last = hive.db.get("select at, who, text from log where agent_id=0 and who in ('monitor','worker','orchestrator','hive','handoff') order by id desc limit 1", &[]);
    let orch_at = orch_last.as_ref().and_then(|r| r["at"].as_i64()).unwrap_or(0);
    let (orch_active, orch_sum) = (orch_at > 0 && now().saturating_sub(orch_at) < 20_000, orch_last.as_ref().map(|r| short(&s(&r["text"]), 100)).unwrap_or_else(|| "Routes ambient requests and monitors running workers".into()));
    json!([{"id":"consolidation_manager","name":"Consolidation Manager","status":if cm_run{"consolidating"}else{"watching"},"status_label":if cm_run{"Consolidating…"}else{"Watching"},"last_run_at":ms["last_run_at"].as_i64().unwrap_or(0),"pending_events":pending,"open_decisions":open_decisions(hive,"").len(),"summary":format_pass_summary(&ms["last_summary"]),"last_summary":ms["last_summary"],"history":history},{"id":"continuous_indexer","name":"Index My Life (Continuous)","enabled":il["enabled"],"status":idx_st,"status_label":idx_lbl,"active_task_id":idx_tid,"summary":idx_sum,"last_run_at":il["last_run_at"].as_i64().unwrap_or(0),"open_gaps":gap_rows.len(),"gaps":gap_rows,"recent_runs":recent_runs},{"id":"orchestrator","name":"Orchestrator","status":if orch_active{"working"}else{"watching"},"status_label":if orch_active{"Routing…"}else{"Watching"},"last_run_at":orch_at,"summary":orch_sum}])
}
pub fn health_report(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    json!({"rules":{"active":cnt("select count(*) as n from rules where active=1 and (code is null or code='')"),"archived":cnt("select count(*) as n from rules where active=0 and coalesce(archived_at,0)>0"),"unused_exposed":cnt("select count(*) as n from rules where active=1 and (code is null or code='') and coalesce(acks,0)=0 and coalesce(exposures,hits,0)>=5 and coalesce(enforcement_mode,'')!='negative_guardrail'"),"guardrails":cnt("select count(*) as n from rules where active=1 and coalesce(enforcement_mode,'')='negative_guardrail'")},"memories":{"active":cnt("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0"),"contacts":cnt("select count(*) as n from memory where tier='contact' and coalesce(archived_at,0)=0"),"archived":cnt("select count(*) as n from memory where coalesce(archived_at,0)>0")},"pending_events":cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"),"open_decisions":open_decisions(hive,""),"archived":archived_items(hive),"index_life":index_life_config(hive),"always_on_agents":always_on_agents(hive),"research_backing":research_backing()})
}
fn item_active(hive: &Hive, itype: &str, id: i64) -> bool { id <= 0 || if itype == "memory" { hive.db.get("select 1 from memory where id=? and coalesce(archived_at,0)=0", args!(id)).is_some() } else { hive.db.get("select 1 from rules where id=? and active=1", args!(id)).is_some() } }
fn norm_decision_title(t: &str) -> String { t.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !(w.is_empty() || matches!(*w, "rule" | "rules") || w.chars().all(|c| c.is_ascii_digit()) || (w.starts_with('r') && w.len() > 1 && w[1..].chars().all(|c| c.is_ascii_digit())))).collect::<Vec<_>>().join(" ") }
pub fn prune_stale_decisions(hive: &Hive) -> usize {
    let mut pruned = 0usize;
    for r in hive.db.all("select id, data_json from objects where kind='manager_decision' and status='open' order by id desc limit 80", &[]) {
        let (id, mut d) = (r["id"].as_i64().unwrap_or(0), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({})));
        let (itype, a, b) = (s(&d["item_type"]), d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0));
        let scoped = s(&d["decision_kind"]) == "rule_scope" && a > 0 && hive.db.get("select scope from rules where id=? and active=1", args!(a)).is_some_and(|x| !s(&x["scope"]).trim().is_empty());
        if (a > 0 && a == b) || !item_active(hive, &itype, a) || !item_active(hive, &itype, b) || scoped { d["choice"] = json!("auto_pruned"); hive.db.run("update objects set status='dismissed', data_json=?, updated=? where id=?", args!(d.to_string(), now(), id)); pruned += 1; }
    }
    pruned
}
fn contains_token(hay: &str, tok: &str) -> bool {
    let t = tok.trim().to_ascii_lowercase(); if t.len() < 3 { return false; }
    let (b, mut off) = (hay.as_bytes(), 0);
    while let Some(i) = hay[off..].find(&t) { let (st, en) = (off + i, off + i + t.len()); if (st == 0 || !b[st - 1].is_ascii_alphanumeric()) && (en == b.len() || !b[en].is_ascii_alphanumeric()) { return true; } off = st + 1; }
    false
}
fn detect_rule_scope_target(text: &str, quote: &str, projects: &[(String, String)]) -> Option<(String, String, String)> {
    let qlow = quote.to_ascii_lowercase();
    if projects.is_empty() || ["all projects", "every project", "across all", "every repo", "all repos", "across projects", "apply globally", "global rule"].iter().any(|p| qlow.contains(p)) { return None; }
    let low = format!("{text} {quote}").to_ascii_lowercase();
    let projs: Vec<(String, String)> = projects.iter().map(|(sl, p)| (sl.trim().to_string(), hive_protocol::canonical_folder(p))).filter(|(_, p)| p.len() >= 4).collect();
    if let Some((sl, p)) = projs.iter().find(|(_, p)| low.contains(&p.to_ascii_lowercase())) { return Some((sl.clone(), p.clone(), format!("mentions repo path `{p}`"))); }
    const HIVE_SURFACES: &[&str] = &["hive.app", "quickbar", "life coach", "planner.html", "knowledge.html", "mcp-tasks.html", "catchup.html", "life-os.html", "hive-kit.html", "hive desktop", "hive sidebar", "hive ide", "hive board", "approvals hud", "next-task hud"];
    if HIVE_SURFACES.iter().any(|k| low.contains(k)) { if let Some((sl, p)) = projs.iter().find(|(sl, p)| sl.eq_ignore_ascii_case("hive") || p.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("hive"))) { return Some((sl.clone(), p.clone(), "references a Hive-specific UI/app surface".into())); } }
    let has_keybind = ["cmd+", "ctrl+", "opt+", "alt+", "shift+", "⌘", "⌥", "⌃", "hotkey", "keybind", "keyboard shortcut"].iter().any(|k| low.contains(k));
    if !(has_keybind || ["panel", "sidebar", "button", "drawer", "modal", "popover", "topbar", "toolbar", "hud", ".html", ".swift", ".tsx", ".css", ".app"].iter().any(|k| low.contains(k))) { return None; }
    for (sl, p) in &projs { let base = p.rsplit('/').next().unwrap_or(""); if (sl.len() >= 4 && contains_token(&low, sl)) || (base.len() >= 4 && contains_token(&low, base)) { return Some((sl.clone(), p.clone(), format!("references `{}`-specific UI/shortcut behavior", if !sl.is_empty() { sl.as_str() } else { base }))); } }
    (has_keybind && projs.len() == 1).then(|| (projs[0].0.clone(), projs[0].1.clone(), "binds a project-specific keyboard shortcut".into()))
}
fn audit_global_rule_scopes(hive: &Hive) -> usize {
    let projects = crate::db::project_paths(&hive.db);
    if projects.is_empty() { return 0; }
    let mut flagged = 0usize;
    for r in hive.db.all("select id, text, coalesce(quote,'') as quote from rules where active=1 and trim(coalesce(scope,''))='' and (code is null or code='') order by id desc limit 300", &[]) {
        let (rid, txt, qt) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]), s(&r["quote"]));
        let Some((slug, path, reason)) = (rid > 0).then(|| detect_rule_scope_target(&txt, &qt, &projects)).flatten() else { continue };
        let (scope, lbl) = (format!("folder:{path}"), if slug.is_empty() { path.rsplit('/').next().unwrap_or(&path).to_string() } else { slug });
        if upsert_decision(hive, &json!({"decision_kind":"rule_scope","scope":scope,"title":format!("Narrow to {lbl}: {}", short(&txt, 72)),"summary":format!("\"{}\" is currently global, but {reason}. Narrow to `{scope}`?", short(&txt, 140)),"item_type":"rule","item_a_id":rid,"item_b_id":0,"proposed_scope":scope,"proposed_project":lbl,"recommendation":"narrow","options":[{"choice":"narrow","label":format!("Narrow to {lbl} (Recommended)"),"recommended":true},{"choice":"keep_global","label":"Keep global","recommended":false}],"urgent":false})) { flagged += 1; }
    }
    flagged
}
fn retire_rule_superseded(hive: &Hive, older: i64, newer: i64, reason: &str) -> Option<String> {
    if older <= 0 || older == newer || (newer > 0 && !item_active(hive, "rule", newer)) { return None; }
    let row = hive.db.get("select text, scope from rules where id=? and active=1", args!(older))?;
    let (txt, sc, ts) = (s(&row["text"]), s(&row["scope"]), now());
    hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(ts, newer.max(0), older));
    let note = if reason.trim().is_empty() { format!("Superseded by newer rule R{newer}") } else { short(reason.trim(), 200) };
    hive.log(0, 0, 0, "hive", &format!("Rule R{older} auto-superseded by R{newer}: {note}"));
    let ev = json!({"event_kind":"rule_superseded","ref_id":older,"superseded_by":newer.max(0),"summary":note,"at":ts});
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'done',?,?,?,?)", args!(sc.trim(), short(&format!("rule_superseded: R{older} -> R{newer}"), 120), ev.to_string(), ts, ts));
    prune_stale_decisions(hive); Some(txt)
}
pub fn run_hygiene(hive: &Hive) -> Value {
    let (rc, bf) = (crate::db::consolidate_rules(hive, &json!({})), crate::memory::backfill_origins(&hive.db));
    let (contacts_merged, orgs_unified) = crate::memory::dedup_contacts_and_orgs(&hive.db);
    let (mut mem_deduped, mut opp_deduped, mut seen) = (0usize, 0usize, std::collections::HashMap::<String, (i64, i64)>::new());
    for r in hive.db.all("select id, value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 order by id asc", &[]) {
        let (id, val, acks) = (r["id"].as_i64().unwrap_or(0), s(&r["value"]).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase(), r["acks"].as_i64().unwrap_or(0));
        if val.len() < 12 { continue; }
        if let Some(&(pid, packs)) = seen.get(&val) { let (win, lose) = if acks > packs { (id, pid) } else { (pid, id) }; let _ = crate::memory::archive_row(&hive.db, lose, win, "exact duplicate"); seen.insert(val, (win, acks.max(packs))); mem_deduped += 1; } else { seen.insert(val, (id, acks)); }
    }
    let mut kept_opps: Vec<String> = Vec::new();
    for o in hive.db.all("select id, title from objects where kind='opportunity' and status='open' order by updated desc, id desc limit 120", &[]) {
        let (oid, title) = (o["id"].as_i64().unwrap_or(0), s(&o["title"]));
        if kept_opps.iter().any(|k| crate::db::life_os::title_overlap(k, &title) >= 0.50) { hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), oid)); opp_deduped += 1; } else { kept_opps.push(title); }
    }
    let (pruned, scope_flagged, spec_proposed, b) = (prune_stale_decisions(hive), audit_global_rule_scopes(hive), crate::db::specialists::propose_specializations(hive), crate::db::brief::compile_context_brief(hive, "", "", None));
    if mem_deduped + contacts_merged + orgs_unified + opp_deduped + pruned + scope_flagged + spec_proposed > 0 { hive.bump(); }
    json!({"ok": true, "rules": rc, "backfill": bf, "memories_deduped": mem_deduped, "opportunities_deduped": opp_deduped, "decisions_pruned": pruned, "rule_scope_flagged": scope_flagged, "specialists_proposed": spec_proposed, "contacts_merged": contacts_merged, "orgs_unified": orgs_unified, "brief_tokens": b["token_estimate"], "raw_kb_tokens": b["raw_kb_tokens"], "compression_pct": b["compression_pct"]})
}
fn upsert_decision(hive: &Hive, d: &Value) -> bool {
    let (itype, a, b, sc, raw_title, dk) = (if s(&d["item_type"]) == "memory" { "memory" } else { "rule" }, d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["scope"]), s(&d["title"]), s(&d["decision_kind"]));
    let title = raw_title.trim();
    if title.is_empty() || (a > 0 && a == b) || !item_active(hive, itype, a) || !item_active(hive, itype, b) { return false; }
    prune_stale_decisions(hive);
    let (nt, cut) = (norm_decision_title(title), now().saturating_sub(30 * 86_400_000));
    let dup = hive.db.all("select status, title, data_json, updated from objects where kind='manager_decision' and status in ('open','resolved','dismissed') order by updated desc, id desc limit 80", &[]).into_iter().any(|o| {
        let st = s(&o["status"]); if st != "open" && o["updated"].as_i64().unwrap_or(0) < cut { return false; }
        let od: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
        let (oa, ob, ot, oitype, odk) = (od["item_a_id"].as_i64().unwrap_or(0), od["item_b_id"].as_i64().unwrap_or(0), s(&o["title"]), if s(&od["item_type"]) == "memory" { "memory" } else { "rule" }, s(&od["decision_kind"]));
        if dk == "rule_scope" || odk == "rule_scope" { return dk == odk && oitype == itype && a > 0 && oa == a; }
        (oitype == itype && a > 0 && b > 0 && ((oa == a && ob == b) || (oa == b && ob == a)))
            || (st == "open" && oitype == itype && ((a > 0 && (oa == a || ob == a)) || (b > 0 && (oa == b || ob == b))))
            || (!nt.is_empty() && norm_decision_title(&ot) == nt) || ot.eq_ignore_ascii_case(title) || (st == "open" && crate::db::life_os::title_overlap(&ot, title) >= 0.55)
    });
    if dup { return false; }
    let mut payload = json!({"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": short(&s(&d["summary"]), 360), "recommendation": short(&s(&d["recommendation"]), 160), "urgent": d["urgent"] == true});
    for k in ["decision_kind", "proposed_scope", "proposed_project", "options"] { if !d[k].is_null() { payload[k] = d[k].clone(); } }
    ops::put_object(hive, &json!({"kind": "manager_decision", "scope": sc, "status": "open", "title": short(title, 120), "data": payload})).is_ok()
}
pub fn apply_manager_plan(hive: &Arc<Hive>, plan: &Value) -> Value {
    let (mut sm, mut am, mut co, mut rr, mut dc, mut ad, mut ud, mut ig) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let mut changes: Vec<Value> = Vec::new();
    for m in plan["synthesize_memories"].as_array().into_iter().flatten().filter(|m| m["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (key, cat, val, reason) = (s(&m["key"]), s(&m["category"]), s(&m["value"]), s(&m["reason"]));
        let ids: Vec<i64> = m["source_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if key.trim().is_empty() || val.trim().is_empty() || ids.len() < 2 { continue; }
        let (mut sources, mut first_tid) = (Vec::new(), 0i64);
        for &id in &ids {
            if let Some(row) = hive.db.get("select meta from memory where id=? and tier='profile'", args!(id)) {
                let meta: Value = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
                if first_tid == 0 { first_tid = meta["_origin"]["task_id"].as_i64().unwrap_or(0); }
                let src = s(&meta["_origin"]["source"]); if !src.is_empty() && !sources.contains(&src) { sources.push(src); }
            }
        }
        let origin_src = if sources.is_empty() { "Synthesized by Ambient Manager".into() } else { short(&sources.join("; "), 160) };
        let ctx = format!("Synthesized from {} entries ({})", ids.len(), if reason.is_empty() { "consolidated fragments" } else { reason.trim() });
        if crate::memory::save_profile_with_origin(&hive.db, &key, &val, &json!({"category": cat, "source": origin_src, "context": ctx, "_origin_task_id": first_tid})).is_ok() {
            let win_id = hive.db.get("select id from memory where tier='profile' and key=?", args!(key.trim())).and_then(|r| r["id"].as_i64()).unwrap_or(0);
            for &id in &ids { if id != win_id && crate::memory::archive_row(&hive.db, id, win_id, &format!("synthesized into {key}")).is_ok() { am += 1; } }
            changes.push(json!({"kind":"memory","label":"Synthesized","id":win_id,"title":key.trim(),"detail":short(&ctx,140),"tab":"prefs","open_key":format!("m:{win_id}")})); sm += 1;
        }
    }
    for m in plan["archive_memory"].as_array().into_iter().flatten().filter(|m| m["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (id, sup) = (m["id"].as_i64().unwrap_or(0), m["superseded_by"].as_i64().unwrap_or(0).max(0));
        let mkey = hive.db.get("select key from memory where id=?", args!(id)).map(|r| s(&r["key"])).unwrap_or_default();
        if id > 0 && id != sup && crate::memory::archive_row(&hive.db, id, sup, &s(&m["reason"])).is_ok() { changes.push(json!({"kind":"archived","label":"Archived","id":id,"title":if mkey.is_empty(){format!("Memory #{id}")}else{mkey},"detail":short(&s(&m["reason"]),140),"tab":"agents"})); am += 1; }
    }
    for obj in plan["consolidate_objects"].as_array().into_iter().flatten().filter(|o| o["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (kind, title, summary) = (s(&obj["target_kind"]), s(&obj["title"]), s(&obj["summary"]));
        let ids: Vec<i64> = obj["source_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if kind.trim().is_empty() || title.trim().is_empty() || ids.is_empty() || PROTECTED_OBJECT_KINDS.contains(&kind.trim()) { continue; }
        let eligible: Vec<_> = ids.into_iter().filter_map(|id| hive.db.get("select id, kind, title from objects where id=? and status!='archived'", args!(id)).and_then(|r| { let k = s(&r["kind"]); (!PROTECTED_OBJECT_KINDS.contains(&k.as_str())).then(|| (id, k, s(&r["title"]))) })).collect();
        if eligible.is_empty() { continue; }
        let src_desc = eligible.iter().map(|(id, k, t)| format!("#{id} ({k}: {t})")).collect::<Vec<_>>().join("; ");
        if let Ok(created) = ops::put_object(hive, &json!({"kind": kind.trim(), "title": short(title.trim(), 120), "status": "open", "source": "Consolidated by Ambient Manager", "context": short(&src_desc, 240), "data": {"summary": summary.trim(), "merged_from": eligible.iter().map(|(id, _, _)| *id).collect::<Vec<_>>()}})) {
            let new_id = created["id"].as_i64().unwrap_or(0);
            for (id, _, _) in eligible { if id != new_id { hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), id)); co += 1; } }
            changes.push(json!({"kind":"object","label":"Consolidated","id":new_id,"title":short(title.trim(),100),"detail":short(&summary,140),"tab":"data","obj_kind":kind.trim(),"open_key":format!("x:{new_id}")}));
        }
    }
    for r in plan["retire_dup_rules"].as_array().into_iter().flatten().filter(|r| r["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (id, sup, why) = (r["id"].as_i64().unwrap_or(0), r["superseded_by"].as_i64().unwrap_or(0), s(&r["reason"]));
        if let Some(txt) = retire_rule_superseded(hive, id, sup, &why) { changes.push(json!({"kind":"rule","label":"Rule retired","id":id,"title":short(&txt,100),"detail":short(&why,120),"tab":"agents"})); rr += 1; }
    }
    for d in plan["decisions"].as_array().into_iter().flatten() {
        let (itype, a, b) = (if s(&d["item_type"]) == "memory" { "memory" } else { "rule" }, d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0));
        if itype == "rule" && a > 0 && b > 0 && a != b {
            let (Some(ra), Some(rb)) = (hive.db.get("select active, coalesce(at,0) as at from rules where id=?", args!(a)), hive.db.get("select active, coalesce(at,0) as at from rules where id=?", args!(b))) else { continue };
            if ra["active"].as_i64() != Some(1) || rb["active"].as_i64() != Some(1) { continue; }
            let (ata, atb) = (ra["at"].as_i64().unwrap_or(0), rb["at"].as_i64().unwrap_or(0));
            if ata != atb || ata == 0 || d["urgent"] != true {
                let (older, newer) = if (ata, a) <= (atb, b) { (a, b) } else { (b, a) };
                let why = { let t = s(&d["summary"]); if t.trim().is_empty() { s(&d["title"]) } else { t } };
                if let Some(txt) = retire_rule_superseded(hive, older, newer, &why) { changes.push(json!({"kind":"rule","label":"Rule superseded","id":older,"title":short(&txt,100),"detail":short(&why,120),"tab":"agents"})); rr += 1; }
                continue;
            }
        }
        if upsert_decision(hive, d) { changes.push(json!({"kind":"decision","label":"Decision","id":0,"title":short(&s(&d["title"]),100),"detail":short(&s(&d["summary"]),140),"tab":"agents"})); dc += 1; }
    }
    for a in plan["advisories"].as_array().into_iter().flatten() {
        let (tid, txt) = (a["task_id"].as_i64().unwrap_or(0), s(&a["text"]));
        let trimmed = txt.trim();
        let Some(trow) = (tid > 0 && !trimmed.is_empty()).then(|| hive.db.get("select agent_id, status from tasks where id=?", args!(tid))).flatten() else { continue };
        if matches!(s(&trow["status"]).as_str(), "done" | "dropped") { continue; }
        let (h, body) = (Hive::norm_hash(trimmed), format!("Ambient Manager advisory: {}", short(trimmed, 280)));
        let dup = hive.db.all("select text from messages where to_task=? and kind='inbox' and text like 'Ambient Manager advisory:%' order by id desc limit 20", args!(tid)).iter().any(|r| Hive::norm_hash(s(&r["text"]).trim_start_matches("Ambient Manager advisory:")) == h);
        if dup { continue; }
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(now(), trow["agent_id"].as_i64().unwrap_or(0), tid, body));
        changes.push(json!({"kind":"advisory","label":"Advisory","id":tid,"title":short(trimmed,120),"detail":"","tab":"agents","task_id":tid})); ad += 1;
    }
    for u in plan["upsert_action_defaults"].as_array().into_iter().flatten().filter(|u| u["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (title, scope) = (s(&u["title"]), s(&u["domain"]).trim().to_ascii_lowercase());
        let data_val = if u["data"].is_object() { u["data"].clone() } else { u["data"].as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok()).filter(Value::is_object).unwrap_or(Value::Null) };
        if title.trim().is_empty() || !data_val.is_object() { continue; }
        let payload = json!({"kind": "action_default", "scope": scope, "status": "open", "title": short(title.trim(), 120), "source": "Extracted by Ambient Manager", "context": short(&s(&u["reason"]), 200), "data": data_val});
        let res = match hive.db.get("select id from objects where kind='action_default' and status!='deleted' and lower(title)=lower(?) limit 1", args!(title.trim())).and_then(|r| r["id"].as_i64()) { Some(eid) => ops::update_object(hive, eid, &payload), None => ops::put_object(hive, &payload) };
        if let Ok(saved) = res { let oid = saved["id"].as_i64().unwrap_or(0); changes.push(json!({"kind":"action_default","label":"Default","id":oid,"title":short(title.trim(),100),"detail":short(&s(&u["reason"]),140),"tab":"defaults","open_key":format!("o:{oid}")})); ud += 1; }
    }
    let (ts7, cut7, (ms_id, mut ms_data), mut cd_dirty) = (now(), now().saturating_sub(7 * 86_400_000), manager_status_row(hive), false);
    let mut cd_map = ms_data["gap_cooldowns"].as_object().cloned().unwrap_or_default(); cd_map.retain(|_, v| v.as_i64().unwrap_or(0) >= cut7);
    for g in plan["index_gaps"].as_array().into_iter().flatten() {
        let (dom, focus) = (s(&g["domain"]).trim().to_string(), s(&g["focus"]).trim().to_string());
        if focus.is_empty() { continue; }
        let (sk, fh) = (format!("s:{}", dom.to_ascii_lowercase()), Hive::norm_hash(&focus)); let fk = format!("f:{fh}");
        let recent_db = hive.db.all("select scope, coalesce(json_extract(data_json,'$.summary'),'') as summary from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap' and updated>=? order by id desc limit 80", args!(cut7)).into_iter().any(|r| (!dom.is_empty() && s(&r["scope"]).trim().eq_ignore_ascii_case(&dom)) || Hive::norm_hash(&s(&r["summary"])) == fh);
        if recent_db || (!dom.is_empty() && cd_map.contains_key(&sk)) || cd_map.contains_key(&fk) { continue; }
        emit_event(hive, "index_gap", &dom, 0, &focus);
        if !dom.is_empty() { cd_map.insert(sk, json!(ts7)); } cd_map.insert(fk, json!(ts7)); cd_dirty = true;
        changes.push(json!({"kind":"index_gap","label":"Index gap","id":0,"title":if dom.is_empty(){"General".into()}else{dom},"detail":short(&focus,160),"tab":"agents"})); ig += 1;
    }
    if cd_dirty { ms_data["gap_cooldowns"] = Value::Object(cd_map); save_manager_status_data(hive, ms_id, ms_data); }
    let (mut brief_updated, syn_brief) = (false, s(&plan["compiled_personal_brief"]));
    if syn_brief.trim().len() >= 120 {
        let cur = crate::db::brief::compile_context_brief(hive, "", "", None);
        if cur["manual_override"] != true {
            let mids: Vec<i64> = cur["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            brief_updated = crate::db::brief::save_compiled_brief(hive, "personal", &syn_brief, &s(&cur["rev"]), &mids, false).is_ok();
            if brief_updated { changes.push(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":format!("{} tokens", cur["token_estimate"]),"tab":"brief"})); }
        }
    }
    if am + rr > 0 { prune_stale_decisions(hive); }
    if sm + am + co + rr + dc + ad + ud + ig > 0 || brief_updated { hive.bump(); }
    json!({"synthesized_memories": sm, "archived_memories": am, "consolidated_objects": co, "retired_rules": rr, "decisions_created": dc, "advisories_sent": ad, "upserted_defaults": ud, "index_gaps": ig, "brief_compiled": brief_updated, "changes": changes})
}
pub(crate) fn apply_manager_llm_output(hive: &Arc<Hive>, plan: &Value, usage: Option<&Value>) -> Value { if let Some(u) = usage { hive.db.save_usage(&format!("mgr-{}", now()), 0, u); } apply_manager_plan(hive, plan) }
pub(crate) fn build_manager_input(hive: &Hive, since: i64) -> Value {
    json!({"since_ms": since, "recent_events": hive.db.all("select id, scope, substr(title,1,160) as title from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap' order by id desc limit 20", &[]), "active_rules": hive.db.all("select id, scope, substr(text,1,160) as text, coalesce(at,0) as at, coalesce(acks,0) as acks from rules where active=1 and (code is null or code='') and (?=0 or coalesce(at,0)>?) order by id desc limit 80", args!(since, since)), "memories": hive.db.all("select id, coalesce(json_extract(meta,'$.category'),'general') as category, key, substr(value,1,140) as value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 and (?=0 or updated>?) order by updated desc limit 80", args!(since, since)), "objects": hive.db.all("select id, kind, scope, substr(title,1,160) as title from objects where status not in ('deleted','archived') and (?=0 or updated>?) and kind not in ('note','transcript','calendar_sync','life_pulse','nudge','code_audit','manager_decision','hive_event','approval_allow','clarification_trajectory','action_default','index_life_config','life_goal','life_signal','knowledge_node','opportunity','manager_status','compiled_brief','hive_config') order by updated desc limit 30", args!(since, since)), "life_objects": hive.db.all("select id, kind, scope, substr(title,1,160) as title from objects where status not in ('deleted','archived') and (?=0 or updated>?) and kind in ('life_goal','life_signal','knowledge_node','action_default') order by updated desc limit 25", args!(since, since)), "hive_notes": hive.db.all("select id, scope, substr(title,1,160) as title from objects where kind='note' and status='open' and updated>? order by updated desc limit 12", args!(since)), "recent_clarifications": hive.db.all("select id, substr(title,1,160) as title from objects where kind='clarification_trajectory' and updated>? order by id desc limit 6", args!(since)), "recent_done_tasks": hive.db.all("select id, project, substr(title,1,120) as title, substr(coalesce(outcome,''),1,120) as outcome from tasks where status='done' and updated>? order by updated desc limit 6", args!(since)), "active_tasks": hive.db.all("select id, project, substr(title,1,120) as title from tasks where status in ('working','open','idle') order by updated desc limit 10", &[])})
}
pub(crate) fn manager_llm_due(hive: &Hive) -> bool {
    if !hive.bg_budget_ok("manager_llm", 4) { return false; }
    let last_llm = { let (_, ms) = manager_status_row(hive); ms["last_llm_run_at"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| ms["last_run_at"].as_i64().unwrap_or(0)) };
    let cnt = |sql: &str, a: &[Value]| hive.db.get(sql, a).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let muts = cnt("select count(*) as n from memory where updated>?", args!(last_llm)) + cnt("select count(*) as n from rules where at>? and (code is null or code='')", args!(last_llm));
    let pending = cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[]);
    muts >= 25 || (now().saturating_sub(last_llm) >= 86_400_000 && (muts > 0 || pending > 0))
}
pub fn maybe_run_manager_llm(hive: &Arc<Hive>) -> Option<Value> { (!hive.is_stub() && manager_llm_due(hive)).then(|| run_manager_cycle(hive)) }
pub fn run_manager_cycle(hive: &Arc<Hive>) -> Value {
    let since = { let (_, m) = manager_status_row(hive); m["last_llm_run_at"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| m["last_run_at"].as_i64().unwrap_or(0)) };
    record_manager_status(hive, "running", None, false);
    let hygiene = run_hygiene(hive);
    let eng = if hive.is_stub() { None } else { hive.resolve_engine("").ok() };
    let sel = eng.as_ref().and_then(|e| crate::hive::chat_selection_with_models(e, &json!({"effort":"low"}), &hive.raw_provider_models(Hive::engine_id(e))).ok());
    let (Some(eng), Some(sel)) = (eng, sel) else { let r = json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0}); record_manager_status(hive, "idle", Some(&r), false); return r; };
    let schema = json!({"type":"object","additionalProperties":false,"required":["synthesize_memories","archive_memory","consolidate_objects","retire_dup_rules","decisions","advisories","upsert_action_defaults","index_gaps","compiled_personal_brief"],"properties":{"synthesize_memories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["key","category","value","source_ids","reason","confidence"],"properties":{"key":{"type":"string"},"category":{"type":"string"},"value":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"archive_memory":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"consolidate_objects":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["target_kind","title","summary","source_ids","reason","confidence"],"properties":{"target_kind":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"retire_dup_rules":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"decisions":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","summary","item_a_id","item_b_id","item_type","recommendation","urgent"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"item_a_id":{"type":"integer"},"item_b_id":{"type":"integer"},"item_type":{"type":"string","enum":["rule","memory"]},"recommendation":{"type":"string"},"urgent":{"type":"boolean"}}}},"advisories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["task_id","text"],"properties":{"task_id":{"type":"integer"},"text":{"type":"string"}}}},"upsert_action_defaults":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","title","data","reason","confidence"],"properties":{"domain":{"type":"string"},"title":{"type":"string"},"data":{"type":"string","description":"JSON object string"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"index_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","focus"],"properties":{"domain":{"type":"string"},"focus":{"type":"string"}}}},"compiled_personal_brief":{"type":"string"}}});
    let prompt = "You are Hive's out-of-band Ambient Manager. Keep the Knowledge Base crisp, actionable, and conflict-free under ONE policy (confidence >= 0.85 for reversible actions): (1) synthesize_memories: merge fragmented micro-rows into ONE durable snake_case key with a concise topic category; (2) archive_memory: soft-archive duplicates or one-off trivia (NEVER archive durable preferences, raw notes, or life_os/action_default objects); (3) consolidate_objects: collapse ad-hoc subagent kinds into canonical dossiers; (4) retire_dup_rules: retire duplicate, redundant, OR older conflicting rules whenever a newer rule (higher id/at) updates or supersedes an older rule (id=older, superseded_by=newer); (5) decisions: ONLY queue non-rule memory conflicts or urgent same-timestamp irreconcilable ambiguities where no newer rule supersedes an older one (NEVER queue newer-vs-older rule conflicts; use plain language without raw #id numbers); (6) advisories: short urgent advisory; (7) upsert_action_defaults: passively extract reusable recurring choices; (8) index_gaps: flag concrete unindexed domains; (9) compiled_personal_brief: optionally synthesize a crisp, passively-framed, deduplicated personal Session Brief (~1500-3000 tokens, citing `[M<id>]`, prioritizing high-ack facts, active goals, key people, and actionable usuals) or return \"\" to keep the deterministic compiler.";
    let (input, cwd) = (build_manager_input(hive, since).to_string(), hive.repo.as_deref().unwrap_or(&hive.state));
    let mut out = json!({"ok": true, "hygiene": hygiene, "synthesized_memories": 0, "archived_memories": 0, "consolidated_objects": 0, "retired_rules": 0, "decisions_created": 0, "advisories_sent": 0, "upserted_defaults": 0, "index_gaps": 0, "brief_compiled": false});
    hive.log(0, 0, 0, "manager_llm", "Consolidation Manager LLM pass");
    match runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 120, read_only: true }) {
        Ok((plan, u)) => { let applied = apply_manager_llm_output(hive, &plan, u.as_ref()); for k in ["synthesized_memories", "archived_memories", "consolidated_objects", "retired_rules", "decisions_created", "advisories_sent", "upserted_defaults", "index_gaps", "brief_compiled", "changes"] { out[k] = applied[k].clone(); } }
        Err(e) => { out["llm_error"] = json!(short(&e, 180)); }
    }
    hive.db.run("update objects set status='done', updated=? where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", args!(now()));
    record_manager_status(hive, "idle", Some(&out), true); hive.bump(); out
}
pub fn resolve_decision(hive: &Hive, decision_id: i64, choice: &str) -> Result<Value, String> {
    let row = hive.db.get("select * from objects where id=? and kind='manager_decision'", args!(decision_id)).ok_or("No such decision.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
    let (itype, a, b, ch) = (s(&data["item_type"]), data["item_a_id"].as_i64().unwrap_or(0), data["item_b_id"].as_i64().unwrap_or(0), choice.trim().to_ascii_lowercase());
    if s(&data["decision_kind"]) == "specialist_proposal" {
        let spec_title = [s(&data["specialist_title"]), s(&data["proposed_title"]), s(&row["title"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
        let spec_desc = [s(&data["description"]), s(&data["summary"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
        let (st, created) = match ch.as_str() {
            "create_specialist" | "approve" | "create" | "apply" | "keep_newer" => {
                let reg = crate::db::specialists::register_specialist(hive, &json!({"domain": data["domain"], "title": spec_title, "description": spec_desc, "projects": data["projects"], "prompt": data["suggested_prompt"], "status": "dormant"}))?;
                ("resolved", Some(reg))
            }
            "dismiss" | "ignore" | "keep_older" => ("dismissed", None),
            other => return Err(format!("Unknown choice '{other}' (use create_specialist|approve|dismiss|ignore).")),
        };
        data["choice"] = json!(ch);
        ops::update_object(hive, decision_id, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "specialist": created, "archived": Value::Null}));
    }
    if s(&data["decision_kind"]) == "rule_scope" {
        let target_scope = s(&data["proposed_scope"]);
        let (st, applied) = match ch.as_str() { "narrow" | "approve" | "apply" | "keep_newer" => { if a <= 0 || target_scope.trim().is_empty() { return Err("Missing rule id or proposed scope.".into()); } hive.db.run("update rules set scope=?, at=? where id=? and active=1", args!(target_scope.trim(), now(), a)); ("resolved", Some(target_scope.trim().to_string())) } "keep_global" | "keep_both" | "keep_older" => ("resolved", None), "dismiss" | "ignore" => ("dismissed", None), other => return Err(format!("Unknown choice '{other}' (use narrow|keep_global|dismiss|ignore).")) };
        data["choice"] = json!(ch); if let Some(sc) = &applied { data["applied_scope"] = json!(sc); }
        ops::update_object(hive, decision_id, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "rule_id": a, "scope": applied, "archived": Value::Null}));
    }
    let (older, newer) = if a > 0 && b > 0 { if itype != "memory" { let at = |id: i64| hive.db.get("select coalesce(at,0) as at from rules where id=?", args!(id)).and_then(|r| r["at"].as_i64()).unwrap_or(0); if (at(a), a) <= (at(b), b) { (a, b) } else { (b, a) } } else { (a.min(b), a.max(b)) } } else { (a, b) };
    let archive_one = |lose: i64, win: i64| -> Option<Value> { (lose > 0).then(|| { if itype == "memory" { let _ = crate::memory::archive_row(&hive.db, lose, win, "owner decision"); } else { hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), win, lose)); } json!({"kind": if itype == "memory" { "memory" } else { "rule" }, "id": lose}) }) };
    let (st, archived) = match ch.as_str() { "keep_newer" => ("resolved", archive_one(older, newer)), "keep_older" => ("resolved", archive_one(newer, older)), "keep_both" => ("resolved", None), "dismiss" | "ignore" => ("dismissed", None), other => return Err(format!("Unknown choice '{other}' (use keep_newer|keep_older|keep_both|dismiss|ignore).")) };
    ops::update_object(hive, decision_id, &json!({"status": st, "data": {"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": data["summary"], "choice": ch, "archived": archived}}))?;
    if archived.is_some() { prune_stale_decisions(hive); } hive.bump(); Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "archived": archived}))
}
pub fn restore_item(hive: &Hive, kind: &str, id: i64) -> Result<Value, String> {
    if id <= 0 { return Err("Give a valid id.".into()); }
    let r = match kind.trim() { "rule" => { hive.db.run("update rules set active=1, archived_at=0, superseded_by=0 where id=?", args!(id)); json!({"ok": true, "kind": "rule", "id": id}) } "memory" => crate::memory::restore_row(&hive.db, id)?, "object" => { hive.db.run("update objects set status='open', updated=? where id=?", args!(now(), id)); json!({"ok": true, "kind": "object", "id": id}) } other => return Err(format!("Unknown kind '{other}' (use rule|memory|object).")) };
    hive.bump(); Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
    #[test]
    fn ambient_manager_hygiene_synthesis_object_consolidation_and_undo_preserve_raw_notes() {
        let hive = test_hive();
        let note_id = ops::put_object(&hive, &json!({"kind":"note","title":"raw thought","data":{"text":"my raw idea"}})).unwrap()["id"].as_i64().unwrap();
        let r1 = ops::add_rule(&hive, "Use port 8080 for dev panel", "q", "folder:/tmp/p").unwrap();
        let r2 = hive.db.run("insert into rules(text,quote,scope,at) values('Use port 8080 for dev panel','q','folder:/tmp/p',1)", &[]);
        emit_event(&hive, "rule_added", "folder:/tmp/p", r2, "Added duplicate rule");
        assert_eq!(run_hygiene(&hive)["rules"]["deduped"].as_u64(), Some(1));
        for (k, v, cat, src) in [("org_sent_wave1_0", "Uses Discord for org A", "people_orgs", "Mail 1"), ("org_sent_wave2_1", "Uses Discord for org B", "people_orgs", "Mail 2"), ("one_off_trivia", "Asked about break in loop", "habits_prefs", "Chat")] { crate::memory::save_profile_with_origin(&hive.db, k, v, &json!({"category":cat,"source":src})).unwrap(); }
        let mid = |k: &str| hive.db.get("select id from memory where key=?", args!(k)).unwrap()["id"].as_i64().unwrap();
        let (m1, m2, m3) = (mid("org_sent_wave1_0"), mid("org_sent_wave2_1"), mid("one_off_trivia"));
        let (a1, a2) = (ops::put_object(&hive, &json!({"kind":"atlas_scratch","title":"Org scratch","data":{"text":"x"}})).unwrap()["id"].as_i64().unwrap(), ops::put_object(&hive, &json!({"kind":"atlas_roots","title":"Roots scratch","data":{"text":"y"}})).unwrap()["id"].as_i64().unwrap());
        let adef = ops::put_object(&hive, &json!({"kind":"action_default","scope":"dining","title":"Noodle Shop usual","data":{"entity":"Noodle Shop","platform":"DeliveryApp","items_or_params":"Spicy beef ramen, extra broth","evidence_count":9}})).unwrap()["id"].as_i64().unwrap();
        let applied = apply_manager_plan(&hive, &json!({"synthesize_memories": [{"key":"org_communication_channels","category":"people_orgs","value":"Uses Discord as primary channel across student orgs.","source_ids":[m1, m2],"reason":"merge wave fragments","confidence":0.95}], "archive_memory": [{"id":m3,"superseded_by":0,"reason":"ephemeral trivia","confidence":0.92}], "consolidate_objects": [{"target_kind":"person_profile","title":"Consolidated Profile","summary":"Combined atlas scratch reports","source_ids":[a1, a2, note_id, adef],"reason":"collapse atlas_* kinds","confidence":0.95}], "upsert_action_defaults": [{"domain":"travel","title":"Standard airline seat","data":{"entity":"Domestic flights","items_or_params":"Window seat near front","evidence_count":6},"reason":"clarified during trip booking","confidence":0.94}], "index_gaps": [{"domain":"commerce","focus":"Missing recurring order customizations on grocery apps"}], "retire_dup_rules": [], "decisions": [], "advisories": []}));
        assert_eq!((&applied["synthesized_memories"], &applied["archived_memories"], &applied["consolidated_objects"], &applied["upserted_defaults"], &applied["index_gaps"]), (&json!(1), &json!(3), &json!(2), &json!(1), &json!(1)));
        assert!(hive.db.get("select id from objects where id=? and kind='note' and status='open'", args!(note_id)).is_some() && hive.db.get("select id from objects where id=? and kind='action_default' and status='open'", args!(adef)).is_some());
        assert!(crate::memory::search(&hive.db, "order my usual at Noodle Shop right now", "", 4).iter().any(|h| h["tier"] == "action_default" && h["object_id"].as_i64() == Some(adef) && h["id"].is_null() && s(&h["text"]).contains("Spicy beef ramen")));
        let kinds: Vec<String> = ops::object_kinds_summary(&hive).into_iter().map(|k| s(&k["kind"])).collect();
        assert!(kinds.contains(&"person_profile".into()) && kinds.contains(&"action_default".into()) && !kinds.contains(&"atlas_scratch".into()) && !kinds.contains(&"atlas_roots".into()));
        restore_item(&hive, "object", a1).unwrap();
        assert_eq!(hive.db.get("select status from objects where id=?", args!(a1)).unwrap()["status"], "open");
        let r3 = ops::add_rule(&hive, "Serve dev panel on port 9000", "q", "folder:/tmp/p").unwrap();
        assert!(upsert_decision(&hive, &json!({"scope":"folder:/tmp/p","title":"Conflicting dev panel port","summary":"R2 vs R3","item_a_id":r1,"item_b_id":r3,"item_type":"rule","recommendation":"keep_newer","urgent":false})));
        let did = health_report(&hive)["open_decisions"][0]["id"].as_i64().unwrap();
        assert_eq!(resolve_decision(&hive, did, "keep_newer").unwrap()["archived"]["id"].as_i64(), Some(r1.min(r3)));
        restore_item(&hive, "rule", r1.min(r3)).unwrap();
        assert_eq!(hive.db.get("select active from rules where id=?", args!(r1.min(r3))).unwrap()["active"], 1);
        let usage = json!({"totalTokens": 1200, "inputTokens": 900, "outputTokens": 300, "cachedInputTokens": 200});
        let wk_tid = hive.db.run("insert into tasks(title,status,agent_id,updated) values('Active build','working',9,100)", &[]);
        let llm_res = apply_manager_llm_output(&hive, &json!({"propose_opportunities": [{"domain":"health","title":"Spam opp","action_kind":"reminder","priority":90,"rationale":"r","why_now":"now","draft":{},"confidence":0.95}], "advisories": [{"task_id":wk_tid,"text":"Check schema drift"},{"task_id":wk_tid,"text":"Check schema drift!"}], "index_gaps": [{"domain":"commerce","focus":"Missing grocery defaults"}]}), Some(&usage));
        assert_eq!((llm_res["advisories_sent"].as_u64(), llm_res["index_gaps"].as_u64(), hive.db.get("select count(*) as n from objects where kind='opportunity'", &[]).unwrap()["n"].as_i64(), hive.db.usage_for(0).unwrap()["total"].as_i64()), (Some(1), Some(0), Some(0), Some(1200)));
        assert_eq!(hive.db.all("select kind from messages where to_task=?", args!(wk_tid)).len(), 1);
        hive.db.run("update objects set status='done' where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap'", &[]);
        assert_eq!(apply_manager_plan(&hive, &json!({"index_gaps": [{"domain":"commerce","focus":"Different wording same domain"}] }))["index_gaps"].as_u64(), Some(0));
        let _ = ops::put_object(&hive, &json!({"kind":"life_signal","scope":"app","title":"Telemetry","data":{"blob":"x".repeat(40_000)}}));
        assert!(build_manager_input(&hive, 0).to_string().len() < 4000, "manager payload must omit raw data_json blobs");
        record_manager_status(&hive, "idle", None, true); assert!(!manager_llm_due(&hive), "must not re-run LLM right after run");
        for i in 0..25 { crate::memory::save_profile(&hive.db, &format!("m_{i}"), "val").unwrap(); }
        assert!(manager_llm_due(&hive), ">=25 mutations must unlock LLM pass");
        for _ in 0..4 { hive.log(0, 0, 0, "manager_llm", "pass"); }
        assert!(!manager_llm_due(&hive), "daily manager_llm budget cap (4/day) must halt");
        let ext_aid = hive.db.run("insert into agents(role,name,status) values('external','ext','done')", &[]);
        assert!(hive.db.run("insert into tasks(title,status,agent_id,updated) values('Index My Life prompt fix','done',?,100)", args!(ext_aid)) > 0 && always_on_agents(&hive)[1]["recent_runs"].as_array().unwrap().is_empty());
        assert!(hive.db.run("insert into tasks(title,status,updated) values('Index My Life — Incremental sync','done',101)", &[]) > 0 && always_on_agents(&hive)[1]["recent_runs"].as_array().unwrap().len() == 1);
    }
    #[test]
    fn newer_rule_auto_supersedes_stale_prunes_dedups_and_dismiss_leaves_rules_intact() {
        let hive = test_hive();
        let (old_r, new_r) = (hive.db.run("insert into rules(text,quote,scope,at) values('Use 4-bar cadence','q','',1000)", &[]), hive.db.run("insert into rules(text,quote,scope,at) values('Use tempo-adaptive 1+1/2+2 cadence','q','folder:/tmp/demo_project',2000)", &[]));
        let res = apply_manager_plan(&hive, &json!({"decisions": [{"scope":"folder:/tmp/demo_project","title":"Demo cadence conflict","summary":"4-bar vs adaptive","item_a_id":old_r,"item_b_id":new_r,"item_type":"rule","recommendation":"keep_newer","urgent":false}]}));
        assert_eq!((res["retired_rules"].as_u64(), res["decisions_created"].as_u64()), (Some(1), Some(0)));
        let old_row = hive.db.get("select active, superseded_by from rules where id=?", args!(old_r)).unwrap();
        assert_eq!((old_row["active"].as_i64(), old_row["superseded_by"].as_i64()), (Some(0), Some(new_r)));
        assert!(open_decisions(&hive, "").is_empty() && hive.db.get("select 1 from objects where kind='hive_event' and status='done' and json_extract(data_json,'$.event_kind')='rule_superseded' and json_extract(data_json,'$.ref_id')=?", args!(old_r)).is_some());
        let (ra, rb, rc) = (hive.db.run("insert into rules(text,quote,scope,at) values('Rule A','q','',3000)", &[]), hive.db.run("insert into rules(text,quote,scope,at) values('Rule B','q','',3000)", &[]), hive.db.run("insert into rules(text,quote,scope,at) values('Rule C','q','',3000)", &[]));
        assert!(upsert_decision(&hive, &json!({"scope":"","title":"Cadence clash (Rule #1 vs #2)","summary":"A vs B","item_a_id":ra,"item_b_id":rb,"item_type":"rule","urgent":true})) && !upsert_decision(&hive, &json!({"scope":"","title":"Cadence clash (Rule #1 vs #3)","summary":"A vs C","item_a_id":ra,"item_b_id":rc,"item_type":"rule","urgent":true})));
        ops::delete_rule(&hive, ops::Actor::owner(), rb).unwrap(); assert!(open_decisions(&hive, "").is_empty());
        assert!(upsert_decision(&hive, &json!({"scope":"","title":"Keep separate styles","summary":"A vs C","item_a_id":ra,"item_b_id":rc,"item_type":"rule","urgent":true})));
        assert_eq!(resolve_decision(&hive, open_decisions(&hive, "")[0]["id"].as_i64().unwrap(), "dismiss").unwrap()["archived"], Value::Null);
        assert_eq!((hive.db.get("select active from rules where id=?", args!(ra)).unwrap()["active"].as_i64(), hive.db.get("select active from rules where id=?", args!(rc)).unwrap()["active"].as_i64()), (Some(1), Some(1)));
        assert!(!upsert_decision(&hive, &json!({"scope":"","title":"Re-opened clash","summary":"A vs C","item_a_id":ra,"item_b_id":rc,"item_type":"rule","urgent":true})));
        for (k, v) in [("pref_a", "Likes coffee"), ("pref_b", "Avoids caffeine")] { crate::memory::save_profile_with_origin(&hive.db, k, v, &json!({})).unwrap(); }
        let (ma, mb) = (hive.db.get("select id from memory where key='pref_a'", &[]).unwrap()["id"].as_i64().unwrap(), hive.db.get("select id from memory where key='pref_b'", &[]).unwrap()["id"].as_i64().unwrap());
        assert_eq!(apply_manager_plan(&hive, &json!({"decisions": [{"scope":"","title":"Caffeine preference","summary":"Coffee vs no caffeine","item_a_id":ma,"item_b_id":mb,"item_type":"memory","recommendation":"ask","urgent":false}]}))["decisions_created"].as_u64(), Some(1));
        assert_eq!(resolve_decision(&hive, open_decisions(&hive, "")[0]["id"].as_i64().unwrap(), "ignore").unwrap()["choice"], json!("ignore"));
        assert!(open_decisions(&hive, "").is_empty() && item_active(&hive, "memory", ma) && item_active(&hive, "memory", mb));
    }
    #[test]
    fn consolidation_manager_audits_overly_global_rules_narrows_and_dedups() {
        let hive = test_hive();
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('hive','Hive','','[]','active','/Users/you/hive',1),('demo-app','Demo App','','[]','active','/Users/you/demo-app',1)", &[]);
        let (r_hive, r_demo, r_univ) = (ops::add_rule(&hive, "Keep Cmd+K QuickBar search pinned in Hive.app", "pin quickbar button", "").unwrap(), ops::add_rule(&hive, "Bind Cmd+Shift+P to open demo-app sidebar panel", "sidebar hotkey", "").unwrap(), ops::add_rule(&hive, "Always answer questions directly first", "answer first", "").unwrap());
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), run_hygiene(&hive)["rule_scope_flagged"].as_u64()), (Some(2), Some(0)));
        let decs = open_decisions(&hive, ""); assert_eq!(decs.len(), 2);
        let (d_hive, d_demo) = (decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_hive)).unwrap(), decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_demo)).unwrap());
        assert_eq!((&d_hive["data"]["decision_kind"], &d_hive["data"]["proposed_scope"], &d_hive["data"]["options"][0]["label"]), (&json!("rule_scope"), &json!("folder:/Users/you/hive"), &json!("Narrow to hive (Recommended)")));
        assert_eq!(resolve_decision(&hive, d_hive["id"].as_i64().unwrap(), "narrow").unwrap()["scope"], json!("folder:/Users/you/hive"));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_hive)).unwrap()["scope"]), s(&resolve_decision(&hive, d_demo["id"].as_i64().unwrap(), "dismiss").unwrap()["choice"])), ("folder:/Users/you/hive".into(), "dismiss".into()));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_demo)).unwrap()["scope"]), s(&hive.db.get("select scope from rules where id=?", args!(r_univ)).unwrap()["scope"])), (String::new(), String::new()));
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), open_decisions(&hive, "").len()), (Some(0), 0));
    }
}
