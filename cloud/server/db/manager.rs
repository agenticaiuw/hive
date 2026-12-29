//! Out-of-band Ambient Hive Manager: deterministic hygiene + gated compact LLM consolidation.
//! Never modifies, merges, or deletes the owner's raw Ideas/Notes (`kind='note'`) or transcripts.
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const PROTECTED_OBJECT_KINDS: &[&str] = &["note", "transcript", "calendar_sync", "life_pulse", "nudge", "code_audit", "manager_decision", "hive_event", "approval_allow", "clarification_trajectory", "action_default", "playbook", "bug_class", "index_life_config", "life_goal", "life_signal", "knowledge_node", "opportunity", "life_plan", "life_planner_config", "life_planner_prefs", "life_planner_history", "life_coach_model", "manager_status", "compiled_brief", "hive_config", "specialist_agent", "quota_snapshot"];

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
pub fn research_backing() -> Value { json!([{"area":"Active Acknowledgments","summary":"Counts only active agent citations, check_cmd passes, and memory acks instead of passive prompt injections, while exempting negative guardrails from silent-compliance bias.","sources":["MemRL (2025)","ACE Utility (2025)","ACT-R Activation"]},{"area":"Knowledge Base & Soft-Archive","summary":"Stores durable facts with free-form categories and bi-temporal soft-archiving so synthesized or superseded entries remain auditable and 1-click restorable.","sources":["Graphiti Bi-Temporal Memory (arXiv:2501.13956)","Letta MemFS"]},{"area":"Async Out-of-Band Manager","summary":"Reconciles rules, synthesizes fragmented memory rows, consolidates ad-hoc object kinds, and runs offline sleep-time retrospective log reflection asynchronously over shared state without blocking active agents.","sources":["Google/MIT Multi-Agent Scaling (arXiv:2512.08296)","Letta Sleep-Time Compute (arXiv:2504.13171)","Mintzberg & Brooks's Law"]},{"area":"Sleep-Time Procedural Learning","summary":"Reviews past task friction, repeated tool errors, stalls, and owner corrections during offline consolidation passes to synthesize inspectable, reversible playbooks and project-scoped rule proposals with zero runtime latency.","sources":["Letta Sleep-Time Compute (arXiv:2504.13171)","Reflexion (arXiv:2303.11366)","ExpeL / Voyager"]},{"area":"Proactive Clarification","summary":"Decouples pre-flight ambiguity detection from execution before committing work, compounding answers into preference memory and logging trajectories.","sources":["Su & Cardie Action-Judgment Dissociation (arXiv:2605.25284)","UserBench (arXiv:2507.22034)","InteractComp (arXiv:2510.24668)","PRELUDE / CIPHER"]}]) }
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
    if status == "running" { data["started_at"] = json!(ts); } else {
        data["last_run_at"] = json!(ts); if llm_ran { data["last_llm_run_at"] = json!(ts); }
        if let Some(sum) = summary { if let Some(rc) = sum["retrospective_cursor_ms"].as_i64().filter(|&x| x > 0) { data["retrospective_cursor_ms"] = json!(rc); } data["last_summary"] = sum.clone(); let mut hist = data["history"].as_array().cloned().unwrap_or_default(); hist.insert(0, json!({"at": ts, "summary": sum})); hist.truncate(12); data["history"] = Value::Array(hist); }
    }
    save_manager_status_data(hive, id, data);
}
fn format_pass_summary(sum: &Value) -> String {
    if !sum.is_object() { return String::new(); }
    let (h, sr) = (&sum["hygiene"], sum["scoped_rules_proposed"].as_i64().unwrap_or(0));
    let other_dc = sum["decisions_created"].as_i64().map(|n| n.saturating_sub(sr));
    let mut p: Vec<String> = [(h["contacts_merged"].as_i64(),"contact merged","contacts merged"),(h["orgs_unified"].as_i64(),"org unified","orgs unified"),(h["memories_deduped"].as_i64(),"duplicate merged","duplicates merged"),(h["rules"]["deduped"].as_i64(),"rule deduped","rules deduped"),(h["rule_scope_flagged"].as_i64(),"rule scope review","rule scope reviews"),(h["workflow_preferences_queued"].as_i64(),"workflow preference queued","workflow preferences queued"),(sum["retired_rules"].as_i64(),"rule retired","rules retired"),(sum["synthesized_memories"].as_i64(),"memory synthesized","memories synthesized"),(sum["archived_memories"].as_i64(),"stale archived","stale archived"),(sum["friction_reviewed"].as_i64(),"friction episode reviewed","friction episodes reviewed"),(sum["playbooks_updated"].as_i64(),"playbook updated","playbooks updated"),(sum["scoped_rules_proposed"].as_i64(),"scoped rule proposed","scoped rules proposed"),(sum["bug_classes_upserted"].as_i64(),"bug class distilled","bug classes distilled"),(sum["sibling_projects_flagged"].as_i64(),"sibling project flagged","sibling projects flagged"),(sum["promoted_rules"].as_i64(),"guard rule promoted","guard rules promoted"),(sum["upserted_defaults"].as_i64(),"default updated","defaults updated"),(other_dc,"decision queued","decisions queued"),(sum["index_gaps"].as_i64(),"index gap","index gaps")].into_iter().filter_map(|(n, sg, pl)| n.filter(|&x| x > 0).map(|x| format!("{x} {}", if x == 1 { sg } else { pl }))).collect();
    if sum["brief_compiled"] == true { p.push("context summary refreshed".into()); }
    if p.is_empty() { let tot = h["backfill"]["total_memory"].as_i64().unwrap_or(0); if tot > 0 { format!("All clean ({tot} entries checked)") } else { "All clean".into() } } else { p.join(", ") }
}
fn backfill_pass_changes(hive: &Hive, pass_at: i64) -> Vec<Value> {
    if pass_at <= 0 { return Vec::new(); }
    let (lo, hi, mut out) = (pass_at.saturating_sub(120_000), pass_at.saturating_add(15_000), Vec::new());
    for r in hive.db.all("select id, kind, scope, title, coalesce(json_extract(data_json,'$.rationale'),'') as rat, coalesce(nullif(json_extract(data_json,'$.summary'),''), nullif(json_extract(data_json,'$.invariant'),''), json_extract(data_json,'$.trigger'), '') as sum, coalesce(json_extract(data_json,'$.event_kind'),'') as ek from objects where updated between ? and ? and status!='deleted' and kind in ('action_default','playbook','bug_class','opportunity','manager_decision','hive_event','compiled_brief') order by updated desc limit 24", args!(lo, hi)) {
        let (id, kind, scope, title) = (r["id"].as_i64().unwrap_or(0), s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        let item = match kind.as_str() {
            "action_default" => Some(json!({"kind":"action_default","label":"Default","id":id,"title":title,"detail":scope,"tab":"defaults","open_key":format!("o:{id}")})),
            "playbook" => Some(json!({"kind":"playbook","label":"Playbook","id":id,"title":title,"detail":s(&r["sum"]),"tab":"data","obj_kind":"playbook","open_key":format!("x:{id}")})),
            "bug_class" => Some(json!({"kind":"bug_class","label":"Bug class","id":id,"title":title,"detail":s(&r["sum"]),"tab":"data","obj_kind":"bug_class","open_key":format!("x:{id}")})),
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
fn always_on_agents_inner(hive: &Hive, summary_only: bool) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let (ms, il, pending) = (manager_status_row(hive).1, index_life_config(hive), cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"));
    let gap_rows = hive.db.all("select id, scope, updated, coalesce(json_extract(data_json,'$.summary'),title) as summary from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')='index_gap' order by id desc limit 10", &[]);
    let recent_runs: Vec<Value> = hive.db.all("select t.id, t.title, t.status, t.updated, substr(coalesce(t.outcome, t.progress, ''), 1, 200) as summary from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='' or (coalesce(a.role,'')!='external' and (lower(t.title) like 'index my life%' or lower(t.title) like 'learn about me%')) order by t.updated desc, t.id desc limit 8", &[]);
    let (cm_run, active_idx) = (s(&ms["status"]) == "running", recent_runs.iter().find(|r| matches!(s(&r["status"]).as_str(), "open" | "working")));
    let (idx_st, idx_lbl, idx_tid, idx_sum) = if let Some(r) = active_idx { ("indexing", "Indexing live", r["id"].as_i64().unwrap_or(0), short(&s(&r["summary"]), 90)) } else if il["enabled"] == true { ("watching", "Watching", 0, String::new()) } else { ("paused", "Paused", 0, String::new()) };
    let history: Vec<Value> = ms["history"].as_array().into_iter().flatten().map(|h| {
        let at = h["at"].as_i64().unwrap_or(0);
        let mut e = json!({"at": at, "summary_text": format_pass_summary(&h["summary"]), "llm_error": s(&h["summary"]["llm_error"])});
        if !summary_only { let stored = h["summary"]["changes"].as_array().cloned().unwrap_or_default(); e["changes"] = json!(if !stored.is_empty() { stored } else { backfill_pass_changes(hive, at) }); }
        e
    }).collect();
    let cm_sum = { let t = format_pass_summary(&ms["last_summary"]); if t.is_empty() { "Consolidates knowledge, reconciles rules, and runs offline sleep-time log reflection".into() } else { t } };
    let orch_last = hive.db.get("select at, who, text from log where agent_id=0 and who in ('hive','handoff') order by id desc limit 1", &[]);
    let orch_at = orch_last.as_ref().and_then(|r| r["at"].as_i64()).unwrap_or(0);
    let (orch_active, orch_sum) = (orch_at > 0 && now().saturating_sub(orch_at) < 20_000, orch_last.as_ref().map(|r| short(&s(&r["text"]), 100)).unwrap_or_else(|| "Routes direct requests to Project Leads and answers cross-project Q&A".into()));
    let open_dec = if summary_only { cnt("select count(*) as n from objects where kind='manager_decision' and status='open'") as usize } else { open_decisions(hive, "").len() };
    let mut last_sum = ms["last_summary"].clone();
    if summary_only { if let Some(m) = last_sum.as_object_mut() { m.remove("changes"); } }
    let mut cm = json!({"id":"consolidation_manager","name":"Consolidation Manager","status":if cm_run{"consolidating"}else{"watching"},"status_label":if cm_run{"Consolidating…"}else{"Watching"},"last_run_at":ms["last_run_at"].as_i64().unwrap_or(0),"pending_events":pending,"open_decisions":open_dec,"summary":cm_sum,"last_summary":last_sum,"history":history});
    if !summary_only {
        let (spare_quota, (live_overruns, friction_themes, mut scorecard), workflow_preferences) = (spare_quota_suggestions(hive, &latest_quota_snapshot(hive)), crate::db::manager_autopsy::autopsy_bundle(hive), crate::db::habit_miner::mine_recurring_workflow_preferences(hive, now()));
        scorecard["workflow_preferences_count"] = json!(workflow_preferences.len());
        for (k, v) in [("retrospective_cursor_ms", json!(ms["retrospective_cursor_ms"].as_i64().unwrap_or(0))), ("spare_quota_suggestions", json!(spare_quota)), ("adaptation_scorecard", scorecard), ("live_overruns", json!(live_overruns)), ("friction_themes", json!(friction_themes)), ("workflow_preferences", json!(workflow_preferences))] { cm[k] = v; }
    }
    json!([cm, {"id":"continuous_indexer","name":"Index My Life (Continuous)","enabled":il["enabled"],"status":idx_st,"status_label":idx_lbl,"active_task_id":idx_tid,"summary":idx_sum,"last_run_at":il["last_run_at"].as_i64().unwrap_or(0),"open_gaps":gap_rows.len(),"gaps":gap_rows,"recent_runs":recent_runs}, {"id":"orchestrator","name":"Orchestrator","status":if orch_active{"working"}else{"watching"},"status_label":if orch_active{"Routing…"}else{"Watching"},"last_run_at":orch_at,"summary":orch_sum}])
}
pub fn always_on_agents(hive: &Hive) -> Value { always_on_agents_inner(hive, false) }
pub fn always_on_agents_summary(hive: &Hive) -> Value { always_on_agents_inner(hive, true) }
const SPARE_QUOTA_MIN_PCT: f64 = 35.0;
const SPARE_QUOTA_MAX_HOURS: f64 = 48.0;
fn parse_iso_utc_ms(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if t.len() < 19 || !matches!(t.as_bytes().get(10), Some(b'T' | b't' | b' ')) { return None; }
    let (y, mo, d, hh, mm, ss) = (t.get(0..4)?.parse::<i64>().ok()?, t.get(5..7)?.parse::<i64>().ok()?, t.get(8..10)?.parse::<i64>().ok()?, t.get(11..13)?.parse::<i64>().ok()?, t.get(14..16)?.parse::<i64>().ok()?, t.get(17..19)?.parse::<i64>().ok()?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=59).contains(&ss) { return None; }
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe, doy) = (y.div_euclid(400), y.rem_euclid(400), (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1);
    let days = era * 146_097 + (yoe * 365 + yoe / 4 - yoe / 100 + doy) - 719_468;
    let off = t.get(19..).and_then(|s| s.find(['+', '-']).and_then(|p| {
        let (sg, r) = (if s.as_bytes()[p] == b'-' { -1 } else { 1 }, s[p + 1..].trim());
        let (oh, om) = r.split_once(':').unwrap_or((r.get(0..2).unwrap_or("0"), r.get(2..4).unwrap_or("0")));
        Some(sg * (oh.parse::<i64>().ok()? * 3_600 + om.parse::<i64>().ok()? * 60))
    })).unwrap_or(0);
    Some((days * 86_400 + hh * 3_600 + mm * 60 + ss - off) * 1000)
}
fn bucket_spare_window(v: &Value, now_ms: i64, fallback: &str) -> Option<(i64, f64, String)> {
    let rem = v.get("remaining_pct").and_then(Value::as_f64).or_else(|| v.get("remaining_fraction").and_then(Value::as_f64).map(|f| f * 100.0))?;
    if !rem.is_finite() || rem < SPARE_QUOTA_MIN_PCT { return None; }
    let hrs = v.get("hours_to_reset").and_then(Value::as_f64)
        .or_else(|| v.get("resets_at").and_then(Value::as_i64).filter(|&x| x > 0).map(|t| (if t > 10_000_000_000 { t } else { t * 1000 } - now_ms) as f64 / 3_600_000.0))
        .or_else(|| v.get("reset_time").and_then(Value::as_str).and_then(parse_iso_utc_ms).map(|ms| (ms - now_ms) as f64 / 3_600_000.0))?;
    if !hrs.is_finite() || hrs <= 0.0 || hrs > SPARE_QUOTA_MAX_HOURS { return None; }
    let lbl = [s(&v["label"]), s(&v["provider"]), fallback.to_string()].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
    Some((rem.clamp(0.0, 100.0).round() as i64, (hrs * 10.0).round() / 10.0, lbl))
}
fn best_spare_quota(quota: &Value, now_ms: i64) -> Option<(i64, f64, String)> {
    let mut best: Option<(i64, f64, String)> = None;
    let mut pick = |c: Option<(i64, f64, String)>| { if let Some(x) = c { if best.as_ref().is_none_or(|b| x.0 > b.0 || (x.0 == b.0 && x.1 < b.1)) { best = Some(x); } } };
    pick(bucket_spare_window(quota, now_ms, ""));
    if quota["quota"].is_object() { pick(bucket_spare_window(&quota["quota"], now_ms, "")); }
    for b in quota["buckets"].as_array().into_iter().flatten() { pick(bucket_spare_window(b, now_ms, "")); }
    for (k, p) in quota["providers"].as_object().into_iter().flatten() { pick(bucket_spare_window(p, now_ms, k)); for b in p["buckets"].as_array().into_iter().flatten() { pick(bucket_spare_window(b, now_ms, k)); } }
    best
}
fn latest_quota_snapshot(hive: &Hive) -> Value {
    hive.db.get("select data_json from objects where kind='quota_snapshot' and status!='deleted' order by updated desc, id desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).filter(Value::is_object).unwrap_or_else(|| manager_status_row(hive).1["quota"].clone())
}
fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> {
        hive_protocol::strip_hive_apple_prefix(t)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() >= 3)
            .map(|w| w.to_ascii_lowercase())
            .collect()
    };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
}
/// Suggests calm, everyday maintenance refreshes when significant unused quota will reset soon.
pub fn spare_quota_suggestions(hive: &Hive, quota: &Value) -> Vec<Value> {
    let Some((rem_pct, hrs, label)) = best_spare_quota(quota, now()) else { return Vec::new() };
    let cnt = |sql: &str, a: &[Value]| hive.db.get(sql, a).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let saved = cnt("select count(*) as n from memory where tier in ('profile','contact') and coalesce(archived_at,0)=0", &[]);
    let recent = cnt("select count(*) as n from tasks where status!='dropped' and coalesce(mode,'worker') not in ('background','system','service') and updated>?", args!(now().saturating_sub(7 * 86_400_000)));
    let tidy = if saved > 0 { format!("Review {saved} saved notes and contacts to merge duplicates and archive outdated items.") } else { "Merge stale or duplicate notes and contacts so your saved details stay easy to find.".into() };
    let reflect = if recent > 0 { format!("Run a quiet reflection pass over {recent} recent tasks that needed extra steering so future help fits your style.") } else { "Run a quiet reflection pass on recent tasks that needed extra steering so future help fits your preferences.".into() };
    let mk = |id, title, summary: String, agent, action, optional| json!({"id":id,"title":title,"summary":summary,"agent":agent,"action":action,"category":"everyday_refresh","optional":optional,"remaining_pct":rem_pct,"hours_to_reset":hrs,"quota_label":label});
    vec![
        mk("tidy_knowledge_base", "Tidy Knowledge Base & duplicates", tidy, "Consolidation Manager", "consolidate", false),
        mk("reflect_recent_tasks", "Reflect on recent tasks that needed extra steering", reflect, "Consolidation Manager", "offline_reflection", false),
        mk("personal_digital_cleanup", "Clean up saved bookmarks, playlists, or inbox clutter", "Optional personal refresh: sort saved bookmarks, trim playlists, or clear everyday inbox clutter.".into(), "Personal Assistant", "personal_cleanup", true),
    ]
}
pub fn health_report(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let (spare_quota, agents) = (spare_quota_suggestions(hive, &latest_quota_snapshot(hive)), always_on_agents(hive));
    json!({"rules":{"active":cnt("select count(*) as n from rules where active=1 and (code is null or code='')"),"archived":cnt("select count(*) as n from rules where active=0 and coalesce(archived_at,0)>0"),"unused_exposed":cnt("select count(*) as n from rules where active=1 and (code is null or code='') and coalesce(acks,0)=0 and coalesce(exposures,hits,0)>=5 and coalesce(enforcement_mode,'')!='negative_guardrail'"),"guardrails":cnt("select count(*) as n from rules where active=1 and coalesce(enforcement_mode,'')='negative_guardrail'")},"memories":{"active":cnt("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0"),"contacts":cnt("select count(*) as n from memory where tier='contact' and coalesce(archived_at,0)=0"),"archived":cnt("select count(*) as n from memory where coalesce(archived_at,0)>0")},"immune":crate::db::immune::immune_health_summary(hive),"embeddings":crate::db::embeddings::embedding_stats(&hive.db),"pending_events":cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"),"open_decisions":open_decisions(hive,""),"archived":archived_items(hive),"index_life":index_life_config(hive),"adaptation_scorecard":agents[0]["adaptation_scorecard"],"live_overruns":agents[0]["live_overruns"],"friction_themes":agents[0]["friction_themes"],"workflow_preferences":agents[0]["workflow_preferences"],"always_on_agents":agents,"spare_quota_suggestions":spare_quota,"research_backing":research_backing()})
}
fn item_active(hive: &Hive, itype: &str, id: i64) -> bool { id <= 0 || if itype == "memory" { hive.db.get("select 1 from memory where id=? and coalesce(archived_at,0)=0", args!(id)).is_some() } else { hive.db.get("select 1 from rules where id=? and active=1", args!(id)).is_some() } }
fn norm_decision_title(t: &str) -> String { t.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !(w.is_empty() || matches!(*w, "rule" | "rules") || w.chars().all(|c| c.is_ascii_digit()) || (w.starts_with('r') && w.len() > 1 && w[1..].chars().all(|c| c.is_ascii_digit())))).collect::<Vec<_>>().join(" ") }
pub fn prune_stale_decisions(hive: &Hive) -> usize {
    let (ts, mut pruned, mut seen_keys, mut seen_titles, mut seen_prop) = (now(), 0usize, BTreeSet::<String>::new(), BTreeSet::<String>::new(), Vec::<(String, String)>::new());
    for r in hive.db.all("select id, title, created, updated, data_json from objects where kind='manager_decision' and status='open' order by id desc", &[]) {
        let (id, title, created, updated) = (r["id"].as_i64().unwrap_or(0), s(&r["title"]), r["created"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0));
        let mut d = serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let (itype, a, b, dk, dkey) = (s(&d["item_type"]), d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["decision_kind"]), s(&d["dedup_key"]).trim().to_ascii_lowercase());
        let scoped = dk == "rule_scope" && a > 0 && hive.db.get("select scope from rules where id=? and active=1", args!(a)).is_some_and(|x| !s(&x["scope"]).trim().is_empty());
        let (age_at, nt, pscope, ptext) = (if updated > 0 { updated } else { created }, norm_decision_title(&title), s(&d["proposed_scope"]), s(&d["proposed_text"]));
        let is_dup = (!dkey.is_empty() && !seen_keys.insert(dkey.clone())) || (!nt.is_empty() && !seen_titles.insert(nt)) || (dk == "proposed_rule" && !ptext.trim().is_empty() && seen_prop.iter().any(|(sc, tx)| sc.eq_ignore_ascii_case(&pscope) && ops::is_duplicate_rule(tx, &ptext)));
        let choice = if (a > 0 && a == b) || !item_active(hive, &itype, a) || !item_active(hive, &itype, b) || scoped { Some("auto_pruned") }
            else if title.trim().starts_with("Overrun check:") || title.trim().starts_with("Recurring overruns") || dkey.starts_with("overrun_pattern:") { Some("auto_pruned_overrun") }
            else if age_at > 0 && ts.saturating_sub(age_at) > 14 * 86_400_000 { Some("auto_expired_14d") }
            else if is_dup { Some("auto_pruned_dup") } else { None };
        if let Some(ch) = choice { d["choice"] = json!(ch); hive.db.run("update objects set status='dismissed', data_json=?, updated=? where id=?", args!(d.to_string(), ts, id)); pruned += 1; }
        else if dk == "proposed_rule" && !ptext.trim().is_empty() { seen_prop.push((pscope, ptext)); }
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
    const HIVE_SURFACES: &[&str] = &["hive.app", "quickbar", "planner.html", "knowledge.html", "mcp-tasks.html", "catchup.html", "life-os.html", "hive-kit.html", "hive desktop", "hive ide", "hive board", "approvals hud", "next-task hud"];
    const HIVE_CODE_ARTIFACTS: &[&str] = &["hive.app", "quickbar", ".swift", ".rs", ".html", ".tsx", ".css", "automation/", "cloud/", "product-design/"];
    let is_global_hive_workflow = ["owner task", "assignee=", "end_tasks", "add_tasks", "task updates", "life coach", "external harness", "all agents", "every agent"].iter().any(|k| low.contains(k));
    if HIVE_SURFACES.iter().any(|k| low.contains(k)) && (!is_global_hive_workflow || HIVE_CODE_ARTIFACTS.iter().any(|k| low.contains(k))) { if let Some((sl, p)) = projs.iter().find(|(sl, p)| sl.eq_ignore_ascii_case("hive") || p.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("hive"))) { return Some((sl.clone(), p.clone(), "references a Hive-specific UI/app surface".into())); } }
    let has_keybind = ["cmd+", "ctrl+", "opt+", "alt+", "shift+", "⌘", "⌥", "⌃", "hotkey", "keybind", "keyboard shortcut"].iter().any(|k| low.contains(k));
    if !(has_keybind || ["panel", "sidebar", "button", "drawer", "modal", "popover", "topbar", "toolbar", "hud", ".html", ".swift", ".tsx", ".css", ".app"].iter().any(|k| low.contains(k))) { return None; }
    for (sl, p) in &projs { let base = p.rsplit('/').next().unwrap_or(""); if (sl.eq_ignore_ascii_case("hive") || base.eq_ignore_ascii_case("hive")) && is_global_hive_workflow && !HIVE_CODE_ARTIFACTS.iter().any(|k| low.contains(k)) { continue; } if (sl.len() >= 4 && contains_token(&low, sl)) || (base.len() >= 4 && contains_token(&low, base)) { return Some((sl.clone(), p.clone(), format!("references `{}`-specific UI/shortcut behavior", if !sl.is_empty() { sl.as_str() } else { base }))); } }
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
        if kept_opps.iter().any(|k| title_overlap(k, &title) >= 0.50) { hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), oid)); opp_deduped += 1; } else { kept_opps.push(title); }
    }
    let (pruned, scope_flagged, spec_proposed, (ov_q, fr_q), wp_q, immune_c, b) = (prune_stale_decisions(hive), audit_global_rule_scopes(hive), crate::db::specialists::propose_specializations(hive), crate::db::manager_autopsy::queue_autopsy_decisions(hive), crate::db::habit_miner::queue_workflow_preference_decisions(hive), crate::db::immune::consolidate_immune_memory(hive), crate::db::brief::compile_context_brief(hive, "", "", None));
    if mem_deduped + contacts_merged + orgs_unified + opp_deduped + pruned + scope_flagged + spec_proposed + ov_q + fr_q + wp_q + immune_c["guards_promoted"].as_u64().unwrap_or(0) as usize + immune_c["prose_rules_sunset"].as_u64().unwrap_or(0) as usize > 0 { hive.bump(); }
    json!({"ok": true, "rules": rc, "backfill": bf, "immune": immune_c, "memories_deduped": mem_deduped, "opportunities_deduped": opp_deduped, "decisions_pruned": pruned, "rule_scope_flagged": scope_flagged, "specialists_proposed": spec_proposed, "autopsy_decisions_queued": ov_q, "friction_decisions_queued": fr_q, "workflow_preferences_queued": wp_q, "contacts_merged": contacts_merged, "orgs_unified": orgs_unified, "brief_tokens": b["token_estimate"], "raw_kb_tokens": b["raw_kb_tokens"], "compression_pct": b["compression_pct"]})
}
pub(crate) fn upsert_decision(hive: &Hive, d: &Value) -> bool {
    let (itype, a, b, sc, raw_title, dk, dkey) = (if s(&d["item_type"]) == "memory" { "memory" } else { "rule" }, d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["scope"]), s(&d["title"]), s(&d["decision_kind"]), s(&d["dedup_key"]).trim().to_ascii_lowercase());
    let title = raw_title.trim();
    if title.is_empty() || (a > 0 && a == b) || !item_active(hive, itype, a) || !item_active(hive, itype, b) { return false; }
    prune_stale_decisions(hive);
    let (nt, cut) = (norm_decision_title(title), now().saturating_sub(30 * 86_400_000));
    let dup = hive.db.all("select status, title, data_json, updated from objects where kind='manager_decision' and (status='open' or (status in ('resolved','dismissed') and updated>=?)) order by updated desc, id desc limit 400", args!(cut)).into_iter().any(|o| {
        let st = s(&o["status"]);
        let od: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
        let (oa, ob, ot, oitype, odk, odkey) = (od["item_a_id"].as_i64().unwrap_or(0), od["item_b_id"].as_i64().unwrap_or(0), s(&o["title"]), if s(&od["item_type"]) == "memory" { "memory" } else { "rule" }, s(&od["decision_kind"]), s(&od["dedup_key"]).trim().to_ascii_lowercase());
        if !dkey.is_empty() && !odkey.is_empty() && dkey == odkey { return true; }
        if dk == "rule_scope" || odk == "rule_scope" { return dk == odk && oitype == itype && a > 0 && oa == a; }
        if dk == "proposed_rule" || odk == "proposed_rule" {
            return dk == odk && ((s(&od["proposed_scope"]).eq_ignore_ascii_case(&s(&d["proposed_scope"])) && ops::is_duplicate_rule(&s(&od["proposed_text"]), &s(&d["proposed_text"]))) || (st == "open" && !nt.is_empty() && norm_decision_title(&ot) == nt));
        }
        (oitype == itype && a > 0 && b > 0 && ((oa == a && ob == b) || (oa == b && ob == a)))
            || (st == "open" && oitype == itype && ((a > 0 && (oa == a || ob == a)) || (b > 0 && (oa == b || ob == b))))
            || (!nt.is_empty() && norm_decision_title(&ot) == nt) || ot.eq_ignore_ascii_case(title) || (st == "open" && title_overlap(&ot, title) >= 0.55)
    });
    if dup { return false; }
    let mut payload = json!({"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": short(&s(&d["summary"]), 360), "recommendation": short(&s(&d["recommendation"]), 160), "urgent": d["urgent"] == true});
    for k in ["decision_kind", "dedup_key", "proposed_scope", "fallback_project_scope", "proposed_project", "proposed_text", "rationale", "source_task_ids", "sample_titles", "friction_theme", "preference_theme", "habit_kind", "allow_global", "options"] { if !d[k].is_null() { payload[k] = d[k].clone(); } }
    ops::put_object(hive, &json!({"kind": "manager_decision", "scope": sc, "status": "open", "title": short(title, 120), "data": payload})).is_ok()
}
pub(crate) fn has_active_rule(hive: &Hive, scope: &str, text: &str) -> bool { hive.db.all("select text from rules where active=1 and (trim(coalesce(scope,''))='' or lower(scope)=lower(?))", args!(scope)).iter().any(|r| ops::is_duplicate_rule(&s(&r["text"]), text)) }
pub(crate) fn scope_label(sc: &str) -> String { sc.strip_prefix("folder:").and_then(|p| p.rsplit('/').next()).or_else(|| sc.split_once(':').map(|(_, v)| v)).filter(|v| !v.is_empty()).unwrap_or(sc).to_string() }
pub(crate) fn workflow_pref_options(single_proj: Option<&str>, fallback_label: &str) -> Value {
    if let Some(p) = single_proj { return json!([{"choice":"approve","label":format!("Save for {p} (Recommended)"),"recommended":true},{"choice":"approve_global","label":"Save for all projects","recommended":false},{"choice":"dismiss","label":"Not now","recommended":false}]); }
    let mut o = vec![json!({"choice":"approve","label":"Save for all projects (Recommended)","recommended":true})];
    if !fallback_label.is_empty() { o.push(json!({"choice":"approve_scoped","label":format!("Save for {fallback_label} only"),"recommended":false})); }
    o.push(json!({"choice":"dismiss","label":"Not now","recommended":false}));
    Value::Array(o)
}
pub(crate) fn resolve_project_scope(raw: &str, projects: &[(String, String)]) -> String {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("global") { return String::new(); }
    if let Some(rest) = t.strip_prefix("folder:") { let c = hive_protocol::canonical_folder(rest); return if c.is_empty() { String::new() } else { format!("folder:{c}") }; }
    if ["app:", "site:", "node:"].iter().any(|p| t.starts_with(p)) { return t.to_string(); }
    let sl = t.strip_prefix("project:").unwrap_or(t).trim();
    if sl.is_empty() { return String::new(); }
    projects.iter().find(|(k, _)| k.eq_ignore_ascii_case(sl)).map(|(_, p)| hive_protocol::canonical_folder(p)).filter(|c| !c.is_empty()).map(|c| format!("folder:{c}")).unwrap_or_else(|| format!("project:{sl}"))
}
fn norm_text_key(raw: &str, max_words: usize) -> String { raw.split_whitespace().filter(|w| !w.starts_with('/') && !w.contains(":\\")).flat_map(|w| w.split(|c: char| !c.is_ascii_alphanumeric())).map(str::to_ascii_lowercase).filter(|w| w.len() >= 2 && !w.chars().all(|c| c.is_ascii_hexdigit())).take(max_words).collect::<Vec<_>>().join(" ") }
pub(crate) fn collect_execution_friction(hive: &Hive, since_ms: i64) -> Value {
    let (ts, projects) = (now(), crate::db::project_paths(&hive.db));
    let cutoff = if since_ms > 0 { since_ms } else { ts.saturating_sub(86_400_000) };
    let (mut episodes, mut errs, mut apprs, mut seen_corr) = (Vec::<Value>::new(), BTreeMap::<(String, String, String), (String, String, usize, BTreeSet<i64>, String)>::new(), BTreeMap::<(String, String, String), (String, String, String, String, usize, BTreeSet<String>, BTreeSet<i64>, String)>::new(), BTreeSet::<(i64, String)>::new());
    let tasks = hive.db.all("select id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(status,'') as status, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(needs_is_error,0) as needs_is_error, coalesce(follows_up_id,0) as follows_up_id, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at, coalesce(updated,0) as updated, coalesce(at,0) as at from tasks where status!='dropped' and coalesce(mode,'worker') not in ('background','system','service') and max(coalesce(updated,0), coalesce(completed_at,0), coalesce(at,0))>? order by max(coalesce(updated,0), coalesce(completed_at,0), coalesce(at,0)) desc, id desc limit 30", args!(cutoff));
    let durs = crate::db::timing_analytics::task_durations_batch(hive, &tasks, ts);
    for r in &tasks {
        let (tid, proj, title, st) = (r["id"].as_i64().unwrap_or(0), s(&r["project"]), s(&r["title"]), s(&r["status"]));
        let sc = resolve_project_scope(&proj, &projects);
        if r["needs_is_error"].as_i64().unwrap_or(0) == 1 || matches!(st.as_str(), "failed" | "error") { let det = { let w = s(&r["why"]); if !w.trim().is_empty() { w } else { s(&r["need"]) } }; episodes.push(json!({"kind":"error_stall","task_id":tid,"project":proj,"scope":sc,"title":short(&title,90),"detail":short(det.trim(),160)})); }
        let est = r["estimated_mins"].as_i64().unwrap_or(0);
        let (act_ms, wait_ms, paused) = crate::db::manager_autopsy::resolve_timing(r, durs.get(&tid).copied().unwrap_or_default(), ts);
        let act = act_ms as f64 / 60_000.0;
        if (st == "done" || (st == "working" && !paused)) && crate::db::timing_analytics::is_overrun(est, act, 5.0) { episodes.push(json!({"kind":"duration_overrun","task_id":tid,"project":proj,"scope":sc,"title":short(&title,90),"estimated_mins":est,"actual_mins":(act * 10.0).round() / 10.0,"human_wait_mins":((wait_ms as f64 / 60_000.0) * 10.0).round() / 10.0,"ratio":((act / est as f64) * 100.0).round() / 100.0})); }
        let fu = r["follows_up_id"].as_i64().unwrap_or(0); if fu > 0 { episodes.push(json!({"kind":"followup_steering","task_id":tid,"follows_up_id":fu,"project":proj,"scope":sc,"title":short(&title,90)})); }
    }
    let logs = hive.db.all("select l.at, l.task_id, l.who, substr(coalesce(l.text,''),1,400) as text, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.status,'') as tstatus, coalesce(t.completed_at,0) as completed_at from log l left join tasks t on t.id=l.task_id where l.at>? and l.who in ('tool-item','check','gate','hive','monitor','error','hook','owner') order by l.id desc limit 200", args!(cutoff));
    let has_err = |low: &str| ["failed", "error", "denied", "blocked", "retrying", "auto-recovering", "reject", "refused", "forbidden"].iter().any(|k| low.contains(k));
    for r in &logs {
        let (tid, who, text, proj, title) = (r["task_id"].as_i64().unwrap_or(0), s(&r["who"]), s(&r["text"]), s(&r["project"]), s(&r["title"]));
        let (trimmed, low) = (text.trim(), text.trim().to_ascii_lowercase()); if trimmed.is_empty() { continue; }
        if who == "owner" {
            if tid <= 0 || ["approved", "auto-resolved approval", "completed directly"].iter().any(|p| low.starts_with(p)) { continue; }
            let post_done = s(&r["tstatus"]) == "done" || (r["completed_at"].as_i64().unwrap_or(0) > 0 && r["at"].as_i64().unwrap_or(0) >= r["completed_at"].as_i64().unwrap_or(0));
            if (post_done || ["instead", "don't", "do not", "actually", "wrong", "never ", "stop ", "revert", "redo", "retry", "shouldn't", "not what", "fix "].iter().any(|k| low.contains(k))) && seen_corr.insert((tid, Hive::norm_hash(trimmed))) { episodes.push(json!({"kind":"owner_correction","task_id":tid,"project":proj,"scope":resolve_project_scope(&proj,&projects),"title":short(&title,90),"detail":short(trimmed,160)})); }
            continue;
        }
        let (tool, sample) = if who == "tool-item" {
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                let (tl, st, out) = (s(&v["tool"]), s(&v["status"]).to_ascii_lowercase(), { let o = s(&v["output"]); if o.is_empty() { s(&v["error"]) } else { o } });
                if matches!(st.as_str(), "failed" | "error" | "denied" | "blocked") || has_err(&out.to_ascii_lowercase()) { let sm = if out.is_empty() { format!("{tl} {st}") } else { out }; (if tl.is_empty() { "tool".into() } else { tl }, sm) } else { continue; }
            } else if has_err(&low) { ("tool".into(), trimmed.to_string()) } else { continue; }
        } else if who == "error" || (who == "check" && (low.starts_with("fail:") || low.contains("failed"))) || (who == "gate" && (has_err(&low) || low.contains("missing") || low.contains("recheck"))) || (matches!(who.as_str(), "hook" | "hive" | "monitor") && (has_err(&low) || low.contains("hook"))) {
            (who.clone(), trimmed.to_string())
        } else { continue; };
        let pat = norm_text_key(&sample, 8); if pat.is_empty() { continue; }
        let e = errs.entry((proj.to_ascii_lowercase(), tool.to_ascii_lowercase(), pat)).or_insert_with(|| (proj.clone(), tool.clone(), 0, BTreeSet::new(), short(&sample, 160)));
        e.2 += 1; if tid > 0 { e.3.insert(tid); }
    }
    for r in hive.db.all("select a.task_id, coalesce(a.tool,'') as tool, coalesce(a.action,'') as action, coalesce(a.status,'') as status, coalesce(a.summary,'') as summary, coalesce(a.comment,'') as comment, coalesce(t.project,'') as project from approvals a left join tasks t on t.id=a.task_id where a.status in ('commented','ignored','denied') and coalesce(nullif(a.decided_at,0), a.at, 0)>? order by coalesce(nullif(a.decided_at,0), a.at, 0) desc, a.id desc limit 40", args!(cutoff)) {
        let (tid, tool, act, st, sum, com, proj) = (r["task_id"].as_i64().unwrap_or(0), s(&r["tool"]), s(&r["action"]), s(&r["status"]), s(&r["summary"]), s(&r["comment"]), s(&r["project"]));
        let det = if !com.trim().is_empty() { com.trim() } else { sum.trim() };
        let e = apprs.entry((proj.to_ascii_lowercase(), tool.to_ascii_lowercase(), act.to_ascii_lowercase())).or_insert_with(|| (proj.clone(), resolve_project_scope(&proj, &projects), tool.clone(), act.clone(), 0, BTreeSet::new(), BTreeSet::new(), String::new()));
        e.4 += 1; e.5.insert(st);
        if tid > 0 { e.6.insert(tid); }
        if !det.is_empty() && (e.7.is_empty() || !com.trim().is_empty()) { e.7 = short(det, 160); }
    }
    let mut grouped: Vec<(usize, Value)> = errs.into_iter().filter(|(_, v)| v.2 >= 2).map(|((_, _, pat), (proj, tool, n, tids, sample))| (n, json!({"kind":"repeated_error","project":proj,"scope":resolve_project_scope(&proj,&projects),"tool":tool,"count":n,"pattern":pat,"task_ids":tids.into_iter().take(6).collect::<Vec<_>>(),"detail":sample}))).collect();
    grouped.extend(apprs.into_values().filter(|v| v.4 >= 2 || v.5.contains("commented")).map(|(proj, sc, tool, act, n, sts, tids, det)| (n, json!({"kind":"approval_friction","project":proj,"scope":sc,"tool":tool,"action":act,"count":n,"statuses":sts.into_iter().collect::<Vec<_>>(),"task_ids":tids.into_iter().take(6).collect::<Vec<_>>(),"detail":det}))));
    grouped.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<Value> = grouped.into_iter().map(|(_, v)| v).collect(); out.extend(episodes); out.truncate(16);
    json!({"since_ms": cutoff, "cursor_ms": ts, "tasks_scanned": tasks.len(), "logs_scanned": logs.len(), "episode_count": out.len(), "episodes": out})
}
pub(crate) fn apply_retrospective_adaptations(hive: &Hive, plan: &Value) -> Value {
    let (projects, mut pb_n, mut sr_n, mut changes) = (crate::db::project_paths(&hive.db), 0usize, 0usize, Vec::<Value>::new());
    let task_scope = |tids: &[i64]| tids.iter().filter(|&&id| id > 0).find_map(|&id| hive.db.get("select coalesce(project,'') as p from tasks where id=?", args!(id)).map(|r| resolve_project_scope(&s(&r["p"]), &projects)).filter(|sc| !sc.is_empty())).unwrap_or_default();
    for pb in plan["playbooks"].as_array().into_iter().flatten().filter(|p| p["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (title, trig, pat) = (s(&pb["title"]).trim().to_string(), s(&pb["trigger"]).trim().to_string(), s(&pb["friction_pattern"]).trim().to_string());
        let steps: Vec<String> = pb["prevention_steps"].as_array().map(|a| a.iter().map(|x| short(s(x).trim(), 180)).filter(|x| !x.is_empty()).take(8).collect()).unwrap_or_else(|| { let o = s(&pb["prevention_steps"]); if o.trim().is_empty() { vec![] } else { vec![short(o.trim(), 180)] } });
        if title.is_empty() || (trig.is_empty() && pat.is_empty() && steps.is_empty()) { continue; }
        let mut tids: BTreeSet<i64> = pb["source_task_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        let scope = { let sc = resolve_project_scope(&s(&pb["scope"]), &projects); if sc.is_empty() { task_scope(&tids.iter().copied().collect::<Vec<_>>()) } else { sc } };
        let nk = norm_text_key(&title, 12);
        let existing = hive.db.all("select id, title, data_json from objects where kind='playbook' and status!='deleted' and lower(scope)=lower(?) order by updated desc limit 60", args!(&scope)).into_iter().find(|r| { let rt = s(&r["title"]); (!nk.is_empty() && norm_text_key(&rt, 12) == nk) || rt.eq_ignore_ascii_case(&title) || title_overlap(&rt, &title) >= 0.75 });
        let (eid, prev) = existing.map(|r| (r["id"].as_i64(), serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({})))).unwrap_or((None, json!({})));
        for id in prev["source_task_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0) { tids.insert(id); }
        let (eff_trig, eff_pat, eff_steps) = (if trig.is_empty() { s(&prev["trigger"]) } else { trig }, if pat.is_empty() { s(&prev["friction_pattern"]) } else { pat }, if steps.is_empty() { prev["prevention_steps"].clone() } else { json!(steps) });
        let pay = json!({"kind":"playbook","scope":scope,"status":"open","title":short(&title,120),"source":"Retrospective Log Reflection","context":short(if !eff_pat.is_empty() { &eff_pat } else { &eff_trig },200),"data":{"trigger":short(&eff_trig,200),"friction_pattern":short(&eff_pat,240),"prevention_steps":eff_steps,"source_task_ids":tids.into_iter().take(20).collect::<Vec<_>>(),"reversible":true}});
        let res = match eid { Some(id) => ops::update_object(hive, id, &pay), None => ops::put_object(hive, &pay) };
        if let Ok(saved) = res { let oid = saved["id"].as_i64().unwrap_or(0); changes.push(json!({"kind":"playbook","label":"Playbook","id":oid,"title":short(&title,100),"detail":short(if !eff_trig.is_empty() { &eff_trig } else { &eff_pat },140),"tab":"data","obj_kind":"playbook","open_key":format!("x:{oid}")})); pb_n += 1; }
    }
    for sr in plan["scoped_rules"].as_array().into_iter().flatten().filter(|r| r["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (txt, rat) = (s(&sr["text"]).trim().to_string(), s(&sr["rationale"]).trim().to_string());
        let tids: Vec<i64> = sr["source_task_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).take(12).collect();
        let proj_scopes: BTreeSet<String> = tids.iter().filter(|&&id| id > 0).filter_map(|&id| hive.db.get("select coalesce(project,'') as p from tasks where id=?", args!(id)).map(|r| resolve_project_scope(&s(&r["p"]), &projects)).filter(|sc| !sc.is_empty())).collect();
        let explicit_sc = resolve_project_scope(&s(&sr["scope"]), &projects);
        let is_global_proposal = explicit_sc.is_empty() && (sr["cross_project"].as_bool().unwrap_or(false) || proj_scopes.len() >= 2);
        let scope = if is_global_proposal { String::new() } else if !explicit_sc.is_empty() { explicit_sc } else { task_scope(&tids) };
        if txt.is_empty() || (!is_global_proposal && (scope.is_empty() || !["folder:", "project:", "app:", "site:"].iter().any(|p| scope.starts_with(p)))) || has_active_rule(hive, &scope, &txt) { continue; }
        let (title, sum, fallback_sc, opts, habit_kind, allow_g) = if is_global_proposal {
            let fb = proj_scopes.iter().next().cloned().unwrap_or_default();
            let fl = if fb.is_empty() { String::new() } else { scope_label(&fb) };
            let s_txt = format!("\"{}\" — {} (Cross-project workflow preference; approve to save for all projects or pick one project.)", short(&txt, 140), if rat.is_empty() { "distilled from recurring cross-session owner preferences".into() } else { short(&rat, 140) });
            (format!("Workflow habit: {}", short(&txt, 72)), s_txt, fb, workflow_pref_options(None, &fl), json!("workflow_preference"), true)
        } else {
            let lbl = scope_label(&scope);
            let s_txt = format!("\"{}\" — {} (Scoped to `{scope}`; approve to activate or dismiss.)", short(&txt, 140), if rat.is_empty() { "distilled from recurring task friction".into() } else { short(&rat, 140) });
            (format!("Propose rule ({lbl}): {}", short(&txt, 72)), s_txt, String::new(), json!([{"choice":"approve","label":format!("Add rule to {lbl} (Recommended)"),"recommended":true},{"choice":"dismiss","label":"Dismiss","recommended":false}]), Value::Null, false)
        };
        if upsert_decision(hive, &json!({"decision_kind":"proposed_rule","habit_kind":habit_kind,"scope":scope,"title":title,"summary":sum,"item_type":"rule","item_a_id":0,"item_b_id":0,"proposed_scope":scope,"fallback_project_scope":fallback_sc,"allow_global":allow_g,"proposed_text":short(&txt,240),"rationale":short(&rat,240),"source_task_ids":tids,"recommendation":"approve","options":opts,"urgent":false})) { changes.push(json!({"kind":"decision","label":"Proposed rule","id":0,"title":short(&txt,100),"detail":if scope.is_empty(){"global".into()}else{scope},"tab":"agents"})); sr_n += 1; }
    }
    json!({"playbooks_updated": pb_n, "scoped_rules_proposed": sr_n, "changes": changes})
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
        let dup = hive.db.all("select text from messages where to_task=? and kind in ('inbox','advisory') and text like 'Ambient Manager advisory:%' order by id desc limit 20", args!(tid)).iter().any(|r| Hive::norm_hash(s(&r["text"]).trim_start_matches("Ambient Manager advisory:")) == h);
        if dup { continue; }
        let aid = trow["agent_id"].as_i64().unwrap_or(0);
        let is_ext = aid > 0 && hive.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude");
        let msg_kind = if is_ext { "inbox" } else { "advisory" };
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,?,1,?,0)", args!(now(), aid, tid, msg_kind, body));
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
    let retro = apply_retrospective_adaptations(hive, plan);
    let (pb, sr) = (retro["playbooks_updated"].as_u64().unwrap_or(0) as usize, retro["scoped_rules_proposed"].as_u64().unwrap_or(0) as usize);
    dc += sr;
    if let Some(rc) = retro["changes"].as_array() { changes.extend(rc.iter().cloned()); }
    let (mut bc_n, mut sib_n, mut pr_n, projects) = (0usize, 0usize, 0usize, crate::db::project_paths(&hive.db));
    for bc in plan["upsert_bug_classes"].as_array().into_iter().flatten().filter(|b| b["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let first_tid = bc["source_task_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).find(|&i| i > 0).unwrap_or(0);
        let proj = s(&bc["scope"]).trim().strip_prefix("project:").map(|p| p.trim().to_string()).unwrap_or_else(|| if first_tid > 0 { hive.db.get("select coalesce(project,'') as p from tasks where id=?", args!(first_tid)).map(|r| s(&r["p"])).unwrap_or_default() } else { String::new() });
        let folder = projects.iter().find(|(sl, _)| !proj.is_empty() && sl.eq_ignore_ascii_case(&proj)).map(|(_, p)| p.clone()).unwrap_or_default();
        let Ok(saved) = hive.upsert_bug_class(bc, &proj, &folder, first_tid, "Sleep-Time Bug-Class Distillation", true) else { continue };
        let oid = saved["id"].as_i64().unwrap_or(0); bc_n += 1;
        changes.push(json!({"kind":"bug_class","label":"Bug class","id":oid,"title":short(&s(&saved["title"]),100),"detail":short(&s(&bc["invariant"]),140),"tab":"data","obj_kind":"bug_class","open_key":format!("x:{oid}")}));
        for ap in saved["sweep"]["affected_projects"].as_array().into_iter().flatten() { sib_n += 1; changes.push(json!({"kind":"bug_class_sweep","label":"Sibling match","id":oid,"title":format!("{} in {}", short(&s(&saved["title"]), 64), s(&ap["project"])),"detail":ap["matches"].as_array().into_iter().flatten().filter_map(Value::as_str).take(3).collect::<Vec<_>>().join(", "),"tab":"data","obj_kind":"bug_class","open_key":format!("x:{oid}")})); }
        let (conf, guard, inv) = (bc["confidence"].as_f64().unwrap_or(0.0), s(&bc["prevention_guard"]).trim().to_string(), s(&bc["invariant"]).trim().to_string());
        if bc["promote_rule"].as_bool().unwrap_or(conf >= 0.90 && !guard.is_empty()) && !inv.is_empty() && !guard.is_empty() {
            let (rsc, rtxt) = (if saved["scope"] == "global" || bc["applies_globally"] == true { String::new() } else { resolve_project_scope(&s(&saved["scope"]), &projects) }, short(&format!("{} Guard: {}", inv.trim_end_matches('.'), guard), 260));
            if !has_active_rule(hive, &rsc, &rtxt) {
                if let Ok(rid) = ops::add_rule(hive, &rtxt, &format!("Distilled bug-class guard: {}", short(&s(&saved["title"]), 120)), &rsc) { if !s(&bc["check_cmd"]).trim().is_empty() { ops::set_rule_meta(hive, rid, &s(&bc["check_cmd"]), &Value::Null); } pr_n += 1; changes.push(json!({"kind":"rule","label":"Guard rule","id":rid,"title":short(&rtxt,100),"detail":if rsc.is_empty(){"global".into()}else{rsc},"tab":"rules"})); }
            }
        }
    }
    let (mut brief_updated, syn_brief) = (false, s(&plan["compiled_personal_brief"]));
    if syn_brief.trim().len() >= 80 {
        let cur = crate::db::brief::compile_context_brief(hive, "", "", None);
        if cur["manual_override"] != true {
            let cap = cur["budget_tokens"].as_u64().unwrap_or(1500) as usize * 4;
            let bounded = if syn_brief.trim().chars().count() > cap { short(syn_brief.trim(), cap) } else { syn_brief.trim().to_string() };
            let mids: Vec<i64> = cur["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            brief_updated = crate::db::brief::save_compiled_brief(hive, "personal", &bounded, &s(&cur["rev"]), &mids, false).is_ok();
            if brief_updated { changes.push(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":format!("{} tokens", (bounded.chars().count() + 3) / 4),"tab":"brief"})); }
        }
    }
    if am + rr > 0 { prune_stale_decisions(hive); }
    if sm + am + co + rr + dc + ad + ud + ig + pb + bc_n + sib_n + pr_n > 0 || brief_updated { hive.bump(); }
    json!({"synthesized_memories": sm, "archived_memories": am, "consolidated_objects": co, "retired_rules": rr, "decisions_created": dc, "advisories_sent": ad, "upserted_defaults": ud, "playbooks_updated": pb, "scoped_rules_proposed": sr, "bug_classes_upserted": bc_n, "sibling_projects_flagged": sib_n, "promoted_rules": pr_n, "index_gaps": ig, "brief_compiled": brief_updated, "changes": changes})
}
pub(crate) fn apply_manager_llm_output(hive: &Arc<Hive>, plan: &Value, usage: Option<&Value>) -> Value { if let Some(u) = usage { hive.db.save_usage(&format!("mgr-{}", now()), 0, u); } apply_manager_plan(hive, plan) }
/// Computes rolling 72h outcome-measured policy-fitness metrics from existing hive.db telemetry
/// (prompt-wait p50/p95 latency, dropped/interrupted rate, subagent cold-start & completion rate,
/// and gate-failure / follow-up steering rate) so policy updates optimize measured invariants.
pub fn compute_policy_fitness_scorecard(hive: &Hive, now_ms: i64) -> Value {
    let cutoff = now_ms.saturating_sub(72 * 3_600_000);
    let rows = hive.db.all(
        "select t.status, t.at, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.follows_up_id,0) as follows_up_id, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.at>=? and coalesce(t.mode,'worker') not in ('background','system','service','checklist')",
        args!(cutoff),
    );
    let mut wait_ms: Vec<i64> = Vec::new();
    let mut sub_cold_ms: Vec<i64> = Vec::new();
    let (mut total, mut dropped, mut sub_total, mut sub_done, mut sub_needs, mut followups) = (0i64, 0i64, 0i64, 0i64, 0i64, 0i64);
    for r in &rows {
        total += 1;
        let (st, at, st_at, parent_tid) = (s(&r["status"]), r["at"].as_i64().unwrap_or(0), r["started_at"].as_i64().unwrap_or(0), r["parent_task_id"].as_i64().unwrap_or(0));
        if st == "dropped" { dropped += 1; }
        if r["follows_up_id"].as_i64().unwrap_or(0) > 0 { followups += 1; }
        if at > 0 && st_at >= at {
            let w = st_at - at;
            wait_ms.push(w);
            if parent_tid > 0 { sub_cold_ms.push(w); }
        }
        if parent_tid > 0 {
            sub_total += 1;
            if st == "done" { sub_done += 1; } else if st == "needs" { sub_needs += 1; }
        }
    }
    wait_ms.sort_unstable();
    sub_cold_ms.sort_unstable();
    let pct = |vals: &[i64], p: usize| -> i64 {
        if vals.is_empty() { 0 } else { vals[((vals.len() - 1) * p) / 100] }
    };
    let gate_fails = hive.db.get("select count(*) as n from log where at>=? and ((who='check' and lower(text) like 'fail:%') or who='gate')", args!(cutoff))
        .and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let steers = hive.db.get("select count(*) as n from messages where at>=? and kind='owner_steer'", args!(cutoff))
        .and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let round_pct = |num: i64, den: i64| if den > 0 { ((num as f64 * 1000.0) / den as f64).round() / 10.0 } else { 0.0 };
    json!({
        "window_hours": 72,
        "total_tasks": total,
        "prompt_wait_p50_ms": pct(&wait_ms, 50),
        "prompt_wait_p95_ms": pct(&wait_ms, 95),
        "dropped_rate_pct": round_pct(dropped, total),
        "subagent_total": sub_total,
        "subagent_done": sub_done,
        "subagent_needs": sub_needs,
        "subagent_completion_rate_pct": round_pct(sub_done, sub_total),
        "subagent_cold_start_p50_ms": pct(&sub_cold_ms, 50),
        "gate_failures_72h": gate_fails,
        "followup_steering_72h": followups + steers,
        "steering_rate_pct": round_pct(followups + steers, total),
    })
}

pub(crate) fn build_manager_input(hive: &Hive, since: i64) -> Value {
    let retro_since = manager_status_row(hive).1["retrospective_cursor_ms"].as_i64().unwrap_or(0).max(since);
    let friction = collect_execution_friction(hive, retro_since);
    let memories = hive.db.all("select id, coalesce(json_extract(meta,'$.category'),'general') as category, key, substr(value,1,140) as value, coalesce(acks,0) as acks from memory where tier='profile' and key!='chat.selection' and coalesce(archived_at,0)=0 order by updated desc, id desc limit 120", &[]);
    let life_objects = hive.db.all("select id, kind, scope, substr(title,1,160) as title from objects where status not in ('deleted','archived') and kind in ('life_goal','life_signal','knowledge_node','action_default','playbook') order by updated desc, id desc limit 40", &[]);
    let top_contacts = hive.db.all("select id, key as name, substr(title,1,80) as relation, substr(value,1,100) as notes, coalesce(acks,0) as acks from memory where tier='contact' and coalesce(archived_at,0)=0 order by acks desc, updated desc limit 25", &[]);
    let (cur_brief, saved_brief) = (crate::db::brief::compile_context_brief(hive, "", "", None), hive.db.get("select data_json from objects where kind='compiled_brief' and scope='personal' and status='open' order by id desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()));
    let has_saved = saved_brief.as_ref().is_some_and(|b| !s(&b["brief_text"]).trim().is_empty());
    let needs_refresh = cur_brief["manual_override"] != true && (!has_saved || saved_brief.as_ref().is_some_and(|b| s(&b["source_rev"]) != s(&cur_brief["rev"]))) && (!memories.is_empty() || !life_objects.is_empty() || !top_contacts.is_empty());
    let mut brief_status = json!({"has_saved_brief": has_saved, "needs_refresh": needs_refresh, "manual_override": cur_brief["manual_override"] == true, "budget_tokens": cur_brief["budget_tokens"], "rev": cur_brief["rev"]});
    if needs_refresh && !s(&cur_brief["brief_text"]).trim().is_empty() { brief_status["deterministic_brief_draft"] = json!(short(s(&cur_brief["brief_text"]).trim(), 4200)); }
    let mut out = json!({"since_ms": since, "recent_events": hive.db.all("select id, scope, substr(title,1,160) as title from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap' order by id desc limit 20", &[]), "active_rules": hive.db.all("select id, scope, substr(text,1,160) as text, coalesce(at,0) as at, coalesce(acks,0) as acks from rules where active=1 and (code is null or code='') and (?=0 or coalesce(at,0)>?) order by id desc limit 80", args!(since, since)), "memories": memories, "top_contacts": top_contacts, "personal_brief_status": brief_status, "objects": hive.db.all("select id, kind, scope, substr(title,1,160) as title from objects where status not in ('deleted','archived') and (?=0 or updated>?) and kind not in ('note','transcript','calendar_sync','life_pulse','nudge','code_audit','manager_decision','hive_event','approval_allow','clarification_trajectory','action_default','playbook','bug_class','index_life_config','life_goal','life_signal','knowledge_node','opportunity','manager_status','compiled_brief','hive_config') order by updated desc limit 30", args!(since, since)), "life_objects": life_objects, "hive_notes": hive.db.all("select id, scope, substr(title,1,160) as title from objects where kind='note' and status='open' and updated>? order by updated desc limit 12", args!(since)), "recent_clarifications": hive.db.all("select id, substr(title,1,160) as title from objects where kind='clarification_trajectory' and updated>? order by id desc limit 6", args!(since)), "recent_done_tasks": hive.db.all("select id, project, substr(title,1,120) as title, substr(coalesce(outcome,''),1,120) as outcome from tasks where status='done' and updated>? order by updated desc limit 6", args!(since)), "active_tasks": hive.db.all("select id, project, substr(title,1,120) as title from tasks where status in ('working','open','idle') order by updated desc limit 10", &[])});
    let bcs = hive.db.all("select id, scope, substr(title,1,120) as title, substr(coalesce(json_extract(data_json,'$.invariant'),''),1,160) as invariant, substr(coalesce(json_extract(data_json,'$.detection_pattern'),''),1,120) as detection_pattern from objects where kind='bug_class' and status not in ('deleted','archived') order by updated desc limit 60", &[]);
    if !bcs.is_empty() { out["bug_classes"] = json!(bcs); }
    let imcs = hive.db.all("select id, slug, title, category, substr(root_invariant,1,160) as root_invariant, member_count, recurrence_count from immune_meta_classes order by member_count desc, updated desc limit 20", &[]);
    if !imcs.is_empty() { out["immune_meta_classes"] = json!(imcs); }
    out["immune_health"] = crate::db::immune::immune_health_summary(hive);
    let fixes: Vec<Value> = hive.db.all("select id, project, substr(title,1,120) as title, substr(coalesce(outcome,''),1,160) as outcome from tasks where status='done' and updated>? order by updated desc limit 30", args!(since)).into_iter().filter(|r| Hive::is_bug_fix_task_text(&s(&r["title"]), "", &s(&r["outcome"]))).take(12).collect();
    if !fixes.is_empty() { out["recent_bug_fixes"] = json!(fixes); }
    if friction["episode_count"].as_u64().unwrap_or(0) > 0 { out["execution_friction"] = friction; }
    let owner_prompts: Vec<Value> = crate::db::habit_miner::collect_owner_workflow_prompts(hive, retro_since, 30).into_iter().map(|mut p| { p["text"] = json!(short(&s(&p["text"]), 160)); p }).collect();
    if !owner_prompts.is_empty() { out["recent_owner_prompts"] = Value::Array(owner_prompts); }
    let prefs = crate::db::habit_miner::mine_recurring_workflow_preferences(hive, now());
    if !prefs.is_empty() { out["recurring_workflow_preferences"] = Value::Array(prefs); }
    let quota_summary = crate::hive::model_routing::build_quota_and_scorecard_summary(hive);
    if !quota_summary.is_empty() { out["quota_and_scorecard"] = json!(quota_summary); }
    out["policy_fitness_72h"] = compute_policy_fitness_scorecard(hive, now());
    out
}
pub(crate) fn manager_llm_due(hive: &Hive) -> bool {
    if !hive.bg_budget_ok("manager_llm", 4) { return false; }
    let ms = manager_status_row(hive).1;
    let last_llm = ms["last_llm_run_at"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| ms["last_run_at"].as_i64().unwrap_or(0));
    let retro_since = ms["retrospective_cursor_ms"].as_i64().filter(|&x| x > 0).unwrap_or(last_llm);
    let cnt = |sql: &str, a: &[Value]| hive.db.get(sql, a).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let muts = cnt("select count(*) as n from memory where updated>?", args!(last_llm)) + cnt("select count(*) as n from rules where at>? and (code is null or code='')", args!(last_llm));
    let pending = cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", &[]);
    let fric = cnt("select count(*) as n from tasks where status!='dropped' and updated>?", args!(retro_since)) + cnt("select count(*) as n from approvals where status in ('commented','ignored','denied') and coalesce(nullif(decided_at,0), at, 0)>?", args!(retro_since));
    muts >= 25 || (now().saturating_sub(last_llm) >= 86_400_000 && (muts > 0 || pending > 0 || fric > 0))
}
pub fn maybe_run_manager_llm(hive: &Arc<Hive>) -> Option<Value> { (!hive.is_stub() && manager_llm_due(hive)).then(|| run_manager_cycle(hive)) }
pub fn run_manager_cycle(hive: &Arc<Hive>) -> Value {
    let since = { let m = manager_status_row(hive).1; m["last_llm_run_at"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| m["last_run_at"].as_i64().unwrap_or(0)) };
    record_manager_status(hive, "running", None, false);
    let hygiene = run_hygiene(hive);
    let mut eng = if hive.is_stub() { None } else { hive.resolve_engine("").ok() };
    let mut cfg_sel = json!({"effort":"low"});
    if let Some(ref e) = eng {
        let cur_p = Hive::engine_id(e);
        if !crate::hive::router::is_provider_available(hive, cur_p) {
            if let Some((np, nm, _)) = crate::hive::router::pick_best_failover_target(hive, cur_p, "", "low") {
                if let Ok(ne) = hive.resolve_engine(&np) {
                    eng = Some(ne);
                    cfg_sel["model"] = json!(nm);
                }
            }
        }
    }
    let sel = eng.as_ref().and_then(|e| crate::hive::chat_selection_with_models(e, &cfg_sel, &hive.raw_provider_models(Hive::engine_id(e))).ok());
    let (Some(eng), Some(sel)) = (eng, sel) else { let r = json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0, "friction_reviewed": 0, "playbooks_updated": 0, "scoped_rules_proposed": 0}); record_manager_status(hive, "idle", Some(&r), false); return r; };
    let inp_val = build_manager_input(hive, since);
    let (fric_n, retro_cursor) = (inp_val["execution_friction"]["episode_count"].as_u64().unwrap_or(0), inp_val["execution_friction"]["cursor_ms"].as_i64().unwrap_or_else(now));
    let schema = json!({"type":"object","additionalProperties":false,"required":["synthesize_memories","archive_memory","consolidate_objects","retire_dup_rules","decisions","advisories","upsert_action_defaults","playbooks","scoped_rules","upsert_bug_classes","index_gaps","compiled_personal_brief"],"properties":{"synthesize_memories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["key","category","value","source_ids","reason","confidence"],"properties":{"key":{"type":"string"},"category":{"type":"string"},"value":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"archive_memory":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"consolidate_objects":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["target_kind","title","summary","source_ids","reason","confidence"],"properties":{"target_kind":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"retire_dup_rules":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"decisions":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","summary","item_a_id","item_b_id","item_type","recommendation","urgent"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"item_a_id":{"type":"integer"},"item_b_id":{"type":"integer"},"item_type":{"type":"string","enum":["rule","memory"]},"recommendation":{"type":"string"},"urgent":{"type":"boolean"}}}},"advisories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["task_id","text"],"properties":{"task_id":{"type":"integer"},"text":{"type":"string"}}}},"upsert_action_defaults":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","title","data","reason","confidence"],"properties":{"domain":{"type":"string"},"title":{"type":"string"},"data":{"type":"string","description":"JSON object string"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},"playbooks":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","trigger","friction_pattern","prevention_steps","source_task_ids","confidence"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"trigger":{"type":"string"},"friction_pattern":{"type":"string"},"prevention_steps":{"type":"array","items":{"type":"string"}},"source_task_ids":{"type":"array","items":{"type":"integer"}},"confidence":{"type":"number"}}}},"scoped_rules":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","text","rationale","source_task_ids","cross_project","confidence"],"properties":{"scope":{"type":"string"},"text":{"type":"string"},"rationale":{"type":"string"},"source_task_ids":{"type":"array","items":{"type":"integer"}},"cross_project":{"type":"boolean"},"confidence":{"type":"number"}}}},"upsert_bug_classes":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","invariant","detection_pattern","stack_layers","prevention_guard","applies_globally","promote_rule","source_task_ids","confidence"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"invariant":{"type":"string"},"detection_pattern":{"type":"string"},"stack_layers":{"type":"array","items":{"type":"string"}},"prevention_guard":{"type":"string"},"applies_globally":{"type":"boolean"},"promote_rule":{"type":"boolean"},"source_task_ids":{"type":"array","items":{"type":"integer"}},"confidence":{"type":"number"}}}},"index_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","focus"],"properties":{"domain":{"type":"string"},"focus":{"type":"string"}}}},"compiled_personal_brief":{"type":"string"}}});
    let prompt = "You are Hive's out-of-band Ambient Manager. Keep the Knowledge Base crisp, actionable, and conflict-free under ONE policy (confidence >= 0.85 for reversible actions): (1) synthesize_memories: scan all provided `memories` for fragmented or overlapping profile rows on the same topic and merge >=2 source_ids into ONE durable snake_case key with a concise topic category; (2) archive_memory: soft-archive duplicates or one-off trivia (NEVER archive durable preferences, raw notes, or life_os/action_default/playbook/bug_class objects); (3) consolidate_objects: collapse ad-hoc subagent kinds into canonical dossiers; (4) retire_dup_rules: retire duplicate, redundant, OR older conflicting rules whenever a newer rule (higher id/at) updates or supersedes an older rule (id=older, superseded_by=newer); (5) decisions: ONLY queue non-rule memory conflicts or urgent same-timestamp irreconcilable ambiguities where no newer rule supersedes an older one (NEVER queue newer-vs-older rule conflicts; use plain language without raw #id numbers); (6) advisories: short urgent advisory (respect `quota_and_scorecard` — advise active tasks to avoid `EXHAUSTED` or `LOW QUOTA (<15%)` models/providers and route to healthy high-done% alternatives); (7) upsert_action_defaults: passively extract reusable recurring choices; (8) playbooks: when execution_friction shows repeat tool errors, stalls, overruns, approval friction, or owner corrections, upsert concise reusable troubleshooting/workflow playbooks scoped to folder:<path> or project:<slug> (refine existing playbooks instead of duplicating); (9) scoped_rules: propose concrete project/folder-scoped rules (scope='folder:...' or 'project:...', cross_project=false) for recurring project friction, OR mine recurring POSITIVE cross-session workflow habits from recent_owner_prompts and recurring_workflow_preferences (setting scope='' and cross_project=true ONLY when the habit genuinely recurs across >= 2 projects or universal user workflow — always queued for 1-click owner confirmation); (10) upsert_bug_classes: scan recent_bug_fixes across ALL projects to distill reusable defect patterns into generalized bug_class objects (with invariant, concrete detection_pattern for cross-project sweep, stack_layers, prevention_guard, applies_globally, and promote_rule=true only for high-confidence verification guards); (11) index_gaps: flag concrete unindexed domains; (12) compiled_personal_brief: whenever `personal_brief_status.needs_refresh` is true and `manual_override` is false, synthesize a crisp, passively-framed, deduplicated personal Session Brief (~400-1300 tokens, strictly <= `personal_brief_status.budget_tokens`, citing `[M<id>]`, prioritizing high-ack facts, active goals, key people, and actionable usuals from `memories`, `top_contacts`, `life_objects`, and `deterministic_brief_draft`); return \"\" only when `needs_refresh` is false or `manual_override` is true.";
    let (input, cwd) = (inp_val.to_string(), hive.repo.as_deref().unwrap_or(&hive.state));
    let mut out = json!({"ok": true, "hygiene": hygiene, "synthesized_memories": 0, "archived_memories": 0, "consolidated_objects": 0, "retired_rules": 0, "decisions_created": 0, "advisories_sent": 0, "upserted_defaults": 0, "friction_reviewed": 0, "playbooks_updated": 0, "scoped_rules_proposed": 0, "bug_classes_upserted": 0, "sibling_projects_flagged": 0, "promoted_rules": 0, "index_gaps": 0, "brief_compiled": false});
    hive.log(0, 0, 0, "manager_llm", "Consolidation Manager LLM pass");
    match runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 120, read_only: true }) {
        Ok((plan, u)) => { let applied = apply_manager_llm_output(hive, &plan, u.as_ref()); for k in ["synthesized_memories", "archived_memories", "consolidated_objects", "retired_rules", "decisions_created", "advisories_sent", "upserted_defaults", "playbooks_updated", "scoped_rules_proposed", "bug_classes_upserted", "sibling_projects_flagged", "promoted_rules", "index_gaps", "brief_compiled", "changes"] { out[k] = applied[k].clone(); } out["friction_reviewed"] = json!(fric_n); out["retrospective_cursor_ms"] = json!(retro_cursor); }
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
    if s(&data["decision_kind"]) == "proposed_rule" {
        let (rtxt, rscope, fallback_sc, rat, allow_g) = (s(&data["proposed_text"]), s(&data["proposed_scope"]), s(&data["fallback_project_scope"]), s(&data["rationale"]), data["allow_global"] == true);
        let qt = if rat.trim().is_empty() { "Approved from retrospective log reflection".into() } else { format!("Retrospective reflection: {}", short(rat.trim(), 200)) };
        let (st, rid, applied_sc) = match ch.as_str() {
            "approve" | "apply" | "add_rule" | "create" | "keep_newer" => { if rtxt.trim().is_empty() || (!allow_g && rscope.trim().is_empty()) { return Err("Missing proposed rule text or non-global scope.".into()); } let sc = rscope.trim().to_string(); let id = ops::add_rule(hive, rtxt.trim(), &qt, &sc)?; let saved_sc = hive.db.get("select scope from rules where id=?", args!(id)).map(|r| s(&r["scope"])).unwrap_or(sc); ("resolved", Some(id), Some(saved_sc)) }
            "approve_global" => { if rtxt.trim().is_empty() || !allow_g { return Err("Global activation is not enabled for this proposed rule.".into()); } ("resolved", Some(ops::add_rule(hive, rtxt.trim(), &qt, "")?), Some(String::new())) }
            "approve_scoped" => { let sc = if !fallback_sc.trim().is_empty() { fallback_sc.trim() } else { rscope.trim() }; if rtxt.trim().is_empty() || sc.is_empty() { return Err("Missing proposed rule text or project scope.".into()); } let id = ops::add_rule(hive, rtxt.trim(), &qt, sc)?; let saved_sc = hive.db.get("select scope from rules where id=?", args!(id)).map(|r| s(&r["scope"])).unwrap_or_else(|| sc.to_string()); ("resolved", Some(id), Some(saved_sc)) }
            "dismiss" | "ignore" | "keep_older" => ("dismissed", None, None),
            other => return Err(format!("Unknown choice '{other}' (use approve|approve_global|approve_scoped|dismiss|ignore).")),
        };
        data["choice"] = json!(ch); if let Some(id) = rid { data["created_rule_id"] = json!(id); } if let Some(sc) = &applied_sc { data["applied_scope"] = json!(sc); }
        ops::update_object(hive, decision_id, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "rule_id": rid, "scope": applied_sc, "archived": Value::Null}));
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
        hive.db.run("update memory set updated=updated+10 where key like 'm_%'", &[]);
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
        let _r_wf1 = ops::add_rule(&hive, "When creating human action items or schedule blocks, create Hive owner tasks (assignee=\"owner\") and consult Life Coach", "global owner task rule", "").unwrap();
        let _r_wf2 = ops::add_rule(&hive, "Keep automated task updates compact in chat. Put full task lists in the sidebar.", "hive chat sidebar", "").unwrap();
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), run_hygiene(&hive)["rule_scope_flagged"].as_u64()), (Some(2), Some(0)));
        let decs = open_decisions(&hive, ""); assert_eq!(decs.len(), 2);
        let (d_hive, d_demo) = (decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_hive)).unwrap(), decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_demo)).unwrap());
        assert_eq!((&d_hive["data"]["decision_kind"], &d_hive["data"]["proposed_scope"], &d_hive["data"]["options"][0]["label"]), (&json!("rule_scope"), &json!("folder:/Users/you/hive"), &json!("Narrow to hive (Recommended)")));
        assert_eq!(resolve_decision(&hive, d_hive["id"].as_i64().unwrap(), "narrow").unwrap()["scope"], json!("folder:/Users/you/hive"));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_hive)).unwrap()["scope"]), s(&resolve_decision(&hive, d_demo["id"].as_i64().unwrap(), "dismiss").unwrap()["choice"])), ("folder:/Users/you/hive".into(), "dismiss".into()));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_demo)).unwrap()["scope"]), s(&hive.db.get("select scope from rules where id=?", args!(r_univ)).unwrap()["scope"])), (String::new(), String::new()));
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), open_decisions(&hive, "").len()), (Some(0), 0));
    }
    #[test]
    fn retrospective_collects_friction_signals_within_cursor_bounds() {
        let (hive, ts) = (test_hive(), now()); let cursor = ts - 60_000;
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('demo-app','Demo App','','[]','active','/Users/you/demo-app',1)", &[]);
        let old_t = hive.db.run("insert into tasks(project,title,status,needs_is_error,why,updated,at) values('demo-app','Old stall','needs',1,'stale error',?,?)", args!(cursor - 5000, cursor - 5000));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'tool-item',?)", args!(cursor - 4000, old_t, json!({"tool":"mac_shell","status":"failed","output":"old error"}).to_string()));
        let (stall_t, slow_t) = (hive.db.run("insert into tasks(project,title,status,needs_is_error,why,updated,at) values('demo-app','Build release','needs',1,'Missing signing cert',?,?)", args!(ts - 20_000, ts - 30_000)), hive.db.run("insert into tasks(project,title,status,estimated_mins,started_at,completed_at,updated,at) values('demo-app','Migrate schema','done',5,?,?,?,?)", args!(ts - 1_500_000, ts - 10_000, ts - 10_000, ts - 1_500_000)));
        let fu_t = hive.db.run("insert into tasks(project,title,status,follows_up_id,updated,at) values('demo-app','Fix schema rollout','done',?,?,?)", args!(slow_t, ts - 5_000, ts - 5_000));
        for (i, path) in [(1, "/tmp/a/x.rs"), (2, "/tmp/b/y.rs")] { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'tool-item',?)", args!(ts - 15_000 + i * 1000, stall_t, json!({"tool":"mac_shell","status":"failed","output":format!("Hook denied command on {path} (code {i})")}).to_string())); }
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,0,?,0,'owner','Actually run cargo check first instead of deploying directly')", args!(ts - 4_000, slow_t));
        hive.db.run("insert into approvals(id,at,task_id,tool,action,summary,payload_hash,status,decided_at,comment) values('a1',?,?,'mac_shell','deploy','Deploy staging','h1','commented',?,'Always run tests before staging deploy'),('a2',?,?,'mac_shell','deploy','Deploy staging','h2','ignored',?,''),('a0',?,?,'mac_shell','deploy','Old deploy','h0','commented',?,'old')", args!(ts - 8_000, fu_t, ts - 7_000, ts - 6_000, fu_t, ts - 5_000, cursor - 2_000, old_t, cursor - 2_000));
        let dig = collect_execution_friction(&hive, cursor); let eps = dig["episodes"].as_array().unwrap();
        let kinds: Vec<String> = eps.iter().map(|e| s(&e["kind"])).collect();
        for want in ["repeated_error", "approval_friction", "error_stall", "duration_overrun", "followup_steering", "owner_correction"] { assert!(kinds.iter().any(|k| k == want), "missing {want} in {kinds:?}"); }
        assert!(!eps.iter().any(|e| e["task_id"].as_i64() == Some(old_t)) && eps.iter().all(|e| s(&e["scope"]) == "folder:/Users/you/demo-app"));
        assert!(build_manager_input(&hive, cursor)["execution_friction"]["episode_count"].as_u64().unwrap_or(0) >= 6);
        assert_eq!((collect_execution_friction(&hive, ts + 10_000)["episode_count"].as_u64(), build_manager_input(&hive, ts + 10_000).get("execution_friction").is_none()), (Some(0), true));
    }
    #[test]
    fn retrospective_adaptations_dedup_playbooks_guard_global_rules_and_summarize() {
        let hive = test_hive();
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('demo-app','Demo App','','[]','active','/Users/you/demo-app',1)", &[]);
        let (t1, t2) = (hive.db.run("insert into tasks(project,title,status,updated,at) values('demo-app','Run build','done',100,100)", &[]), hive.db.run("insert into tasks(project,title,status,updated,at) values('demo-app','Retry build','done',200,200)", &[]));
        let (note_id, tr_id) = (ops::put_object(&hive, &json!({"kind":"note","title":"Owner note","data":{"text":"keep raw"}})).unwrap()["id"].as_i64().unwrap(), ops::put_object(&hive, &json!({"kind":"transcript","title":"Voice","data":{"text":"keep raw"}})).unwrap()["id"].as_i64().unwrap());
        let p1 = apply_retrospective_adaptations(&hive, &json!({"playbooks":[{"scope":"demo-app","title":"Verify before staging deploy","trigger":"Before deploying demo-app to staging","friction_pattern":"Repeated hook denials","prevention_steps":["Run cargo check","Verify tests pass"],"source_task_ids":[t1],"confidence":0.92}],"scoped_rules":[{"scope":"","text":"Never push directly to main anywhere","rationale":"unscoped global attempt","source_task_ids":[],"confidence":0.95},{"scope":"","text":"Run cargo check before deploying demo-app","rationale":"repeated failed deploys","source_task_ids":[t1],"confidence":0.93},{"scope":"demo-app","text":"Never skip staging smoke test","rationale":"flaky rollout","source_task_ids":[t2],"confidence":0.91}]}));
        assert_eq!((p1["playbooks_updated"].as_u64(), p1["scoped_rules_proposed"].as_u64(), hive.db.get("select count(*) as n from rules where active=1", &[]).unwrap()["n"].as_i64()), (Some(1), Some(2), Some(0)));
        let pb_id = ops::list_objects(&hive, "playbook", "", "open", "", 10)[0]["id"].as_i64().unwrap();
        let p2 = apply_manager_plan(&hive, &json!({"playbooks":[{"scope":"folder:/Users/you/demo-app","title":"Verify before staging deploy!","trigger":"Before deploying demo-app","friction_pattern":"Repeated deploy denials","prevention_steps":["Run cargo check","Run unit tests","Confirm staging config"],"source_task_ids":[t2],"confidence":0.94}],"scoped_rules":[{"scope":"folder:/Users/you/demo-app","text":"Run cargo check before deploying demo-app","rationale":"duplicate proposal","source_task_ids":[t2],"confidence":0.94}],"consolidate_objects":[{"target_kind":"dossier","title":"Protected merge","summary":"s","source_ids":[note_id, tr_id, pb_id],"reason":"r","confidence":0.99}]}));
        assert_eq!((p2["playbooks_updated"].as_u64(), p2["scoped_rules_proposed"].as_u64(), p2["consolidated_objects"].as_u64()), (Some(1), Some(0), Some(0)));
        let pbs = ops::list_objects(&hive, "playbook", "", "open", "", 10);
        assert_eq!((pbs.len(), s(&pbs[0]["scope"]), pbs[0]["data"]["reversible"].as_bool(), pbs[0]["data"]["source_task_ids"].clone()), (1, "folder:/Users/you/demo-app".into(), Some(true), json!([t1, t2])));
        assert!(hive.db.get("select 1 from objects where id=? and kind='note' and status='open'", args!(note_id)).is_some() && hive.db.get("select 1 from objects where id=? and kind='transcript' and status='open'", args!(tr_id)).is_some());
        let decs = open_decisions(&hive, ""); assert_eq!(decs.len(), 2);
        let (d_app, d_dis) = (decs.iter().find(|d| s(&d["data"]["proposed_text"]).contains("cargo check")).unwrap(), decs.iter().find(|d| s(&d["data"]["proposed_text"]).contains("smoke test")).unwrap());
        let (res_app, res_dis) = (resolve_decision(&hive, d_app["id"].as_i64().unwrap(), "approve").unwrap(), resolve_decision(&hive, d_dis["id"].as_i64().unwrap(), "dismiss").unwrap());
        assert_eq!((s(&res_app["scope"]), s(&hive.db.get("select scope from rules where id=? and active=1", args!(res_app["rule_id"].as_i64().unwrap())).unwrap()["scope"]), res_dis["rule_id"].is_null(), hive.db.get("select count(*) as n from rules where active=1", &[]).unwrap()["n"].as_i64()), ("project:demo-app".into(), "project:demo-app".into(), true, Some(1)));
        let sum = json!({"hygiene":{},"friction_reviewed":3,"playbooks_updated":1,"scoped_rules_proposed":1,"decisions_created":1,"retrospective_cursor_ms":123_456});
        assert_eq!(format_pass_summary(&sum), "3 friction episodes reviewed, 1 playbook updated, 1 scoped rule proposed");
        record_manager_status(&hive, "idle", Some(&sum), true);
        let agents = always_on_agents(&hive);
        assert_eq!((agents.as_array().unwrap().len(), agents[0]["retrospective_cursor_ms"].as_i64(), s(&agents[0]["summary"])), (3, Some(123_456), "3 friction episodes reviewed, 1 playbook updated, 1 scoped rule proposed".into()));
        assert!(backfill_pass_changes(&hive, now()).iter().any(|c| c["kind"] == "playbook") && research_backing().as_array().unwrap().iter().any(|r| s(&r["area"]).contains("Sleep-Time")));
    }
    #[test]
    fn spare_quota_suggestions_gate_thresholds_and_stay_consumer_friendly() {
        let hive = test_hive();
        for blocked in [json!({"remaining_pct":34,"hours_to_reset":12}), json!({"remaining_pct":80,"hours_to_reset":49}), json!({"remaining_pct":80,"hours_to_reset":0}), json!({"remaining_pct":80,"hours_to_reset":-3}), json!({})] {
            assert!(spare_quota_suggestions(&hive, &blocked).is_empty(), "expected empty for {blocked}");
        }
        let boundary = spare_quota_suggestions(&hive, &json!({"remaining_pct": 35, "hours_to_reset": 48}));
        assert_eq!(boundary.iter().map(|x| s(&x["id"])).collect::<Vec<_>>(), vec!["tidy_knowledge_base", "reflect_recent_tasks", "personal_digital_cleanup"]);
        let copy = boundary.iter().map(|x| format!("{} {}", s(&x["title"]), s(&x["summary"]))).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        for jargon in ["slop audit", "unit test", "pr triage", "eval harness", "pull request", "linter", " ci "] { assert!(!copy.contains(jargon), "jargon `{jargon}` in: {copy}"); }
        let nested = json!({"providers":{"codex":{"buckets":[{"label":"Codex Primary","remaining_pct":72,"resets_at":(now()/1000)+12*3600}]}}});
        let live = spare_quota_suggestions(&hive, &nested);
        assert_eq!((live.len(), live[0]["remaining_pct"].as_i64(), s(&live[0]["quota_label"]), parse_iso_utc_ms("1970-01-01T00:00:00Z")), (3, Some(72), "Codex Primary".into(), Some(0)));
        let _ = ops::put_object(&hive, &json!({"kind": "quota_snapshot", "title": "Quota", "data": nested}));
        let rep = health_report(&hive);
        assert_eq!((rep["spare_quota_suggestions"].as_array().unwrap().len(), rep["always_on_agents"][0]["spare_quota_suggestions"].as_array().unwrap().len()), (3, 3));
    }
    #[test]
    fn sleep_time_bug_class_distillation_sweeps_siblings_promotes_rules_without_dups_and_protects_kind() {
        let base = std::env::temp_dir().join(format!("hive-mgr-bug-class-{}", std::process::id()));
        let (dir_orig, dir_sib) = (base.join("origin-svc"), base.join("sibling-svc"));
        std::fs::remove_dir_all(&base).ok();
        for d in [dir_orig.join("src"), dir_sib.join("src"), dir_sib.join("node_modules/dep")] { std::fs::create_dir_all(d).unwrap(); }
        for (p, c) in [(dir_orig.join("src/auth.rs"), "fn old() { unsafeTokenEcho(req); }\n"), (dir_sib.join("src/login.rs"), "pub fn run() {\n    unsafeTokenEcho(ctx);\n}\n"), (dir_sib.join("node_modules/dep/x.js"), "unsafeTokenEcho(ignored);\n")] { std::fs::write(p, c).unwrap(); }
        let hive = test_hive();
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('origin-svc','Origin','','[]','active',?,10),('sibling-svc','Sibling','','[]','active',?,10)", args!(dir_orig.to_string_lossy().as_ref(), dir_sib.to_string_lossy().as_ref()));
        let t_fix = hive.db.run("insert into tasks(project,title,status,outcome,updated,at) values('origin-svc','Fix token echo leak in auth middleware','done','Removed unsafeTokenEcho across handlers.',200,100)", &[]);
        assert!(build_manager_input(&hive, 50)["recent_bug_fixes"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(t_fix)));
        let plan = json!({"upsert_bug_classes":[{"scope":"global","title":"Auth token echoed in error logs","invariant":"Never echo raw auth tokens in error responses or logs across services.","detection_pattern":"unsafeTokenEcho(*","stack_layers":["server","middleware"],"prevention_guard":"Add static grep check rejecting unsafeTokenEcho.","applies_globally":true,"promote_rule":true,"source_task_ids":[t_fix],"confidence":0.94},{"scope":"global","title":"Low confidence","invariant":"Skip below 0.85.","detection_pattern":"speculativeToken(*","stack_layers":["server"],"prevention_guard":"Skip.","applies_globally":true,"promote_rule":true,"source_task_ids":[],"confidence":0.60}]});
        let r1 = apply_manager_plan(&hive, &plan);
        let bcs = ops::list_objects(&hive, "bug_class", "", "open", "", 10);
        let (bc_id, aff) = (bcs[0]["id"].as_i64().unwrap(), bcs[0]["data"]["affected_projects"].as_array().unwrap());
        assert_eq!((r1["bug_classes_upserted"].as_u64(), r1["sibling_projects_flagged"].as_u64(), r1["promoted_rules"].as_u64(), bcs.len(), aff.len(), s(&aff[0]["project"]).as_str(), &aff[0]["matches"], hive.db.get("select count(*) as n from rules where active=1 and trim(coalesce(scope,''))=''", &[]).unwrap()["n"].as_i64()), (Some(1), Some(1), Some(1), 1, 1, "sibling-svc", &json!(["src/login.rs:2"]), Some(1)));
        let r2 = apply_manager_plan(&hive, &json!({"upsert_bug_classes":plan["upsert_bug_classes"],"consolidate_objects":[{"target_kind":"dossier","title":"Attempt archive","summary":"s","source_ids":[bc_id],"reason":"r","confidence":0.99}]}));
        assert_eq!((r2["bug_classes_upserted"].as_u64(), r2["promoted_rules"].as_u64(), r2["consolidated_objects"].as_u64(), ops::list_objects(&hive, "bug_class", "", "open", "", 10).len(), hive.db.get("select count(*) as n from rules where active=1", &[]).unwrap()["n"].as_i64()), (Some(1), Some(0), Some(0), 1, Some(1)));
        assert!(format_pass_summary(&r1).contains("1 bug class distilled") && format_pass_summary(&r1).contains("1 sibling project flagged") && format_pass_summary(&r1).contains("1 guard rule promoted"));
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn policy_fitness_72h_scorecard_computes_wait_completion_and_steering_rates() {
        let hive = test_hive();
        let ts = now();
        let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Root','{}','direct','')", args!(ts - 20_000));
        let p_tid = hive.db.run("insert into tasks(request_id,project,title,status,at,started_at,updated) values(?,'demo','Lead','done',?,?,?)", args!(p_req, ts - 20_000, ts - 18_000, ts));
        let s_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','', 'Sub',?,'direct','')", args!(ts - 15_000, json!({"parent_task_id": p_tid}).to_string()));
        hive.db.run("insert into tasks(request_id,project,title,status,at,started_at,updated) values(?,'demo','Sub Done','done',?,?,?)", args!(s_req, ts - 15_000, ts - 10_000, ts));
        hive.db.run("insert into tasks(request_id,project,title,status,follows_up_id,at,started_at,updated) values(?,'demo','Sub Dropped','dropped',?,?,?,?)", args!(s_req, p_tid, ts - 12_000, ts - 9_000, ts));
        hive.db.run("insert into log(at,task_id,agent_id,who,text) values(?,?,0,'gate','check_cmd failed')", args!(ts - 5_000, p_tid));
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,0,?,'owner_steer',1,'Steer',0)", args!(ts - 4_000, p_tid));
        let sc = compute_policy_fitness_scorecard(&hive, ts);
        assert_eq!((sc["total_tasks"].as_i64(), sc["subagent_total"].as_i64(), sc["subagent_done"].as_i64(), sc["subagent_completion_rate_pct"].as_f64(), sc["gate_failures_72h"].as_i64(), sc["followup_steering_72h"].as_i64()), (Some(3), Some(2), Some(1), Some(50.0), Some(1), Some(2)));
        assert!(sc["prompt_wait_p50_ms"].as_i64().unwrap_or(0) >= 2000 && sc["subagent_cold_start_p50_ms"].as_i64().unwrap_or(0) >= 3000);
        assert!(build_manager_input(&hive, ts - 60_000)["policy_fitness_72h"]["total_tasks"].as_i64() == Some(3));
    }

    #[test]
    fn decision_expiry_14d_legacy_overrun_pruning_and_post_mutation_brief_synthesis() {
        let (hive, ts, d) = (test_hive(), now(), 86_400_000i64);
        let ins = |sc: &str, title: &str, data: Value, age: i64| hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('manager_decision',?,'open',?,?,?,?)", args!(sc, title, data.to_string(), age, age));
        let id_old = ins("", "Stale 16d decision", json!({"decision_kind":"proposed_rule","dedup_key":"stale:1","proposed_text":"Old rule"}), ts - 16 * d);
        let id_ov1 = ins("project:demo", "Overrun check: Task A", json!({"decision_kind":"proposed_rule","proposed_text":"Check early"}), ts - d);
        let id_ov2 = ins("project:demo", "Overrun check: Task A", json!({"decision_kind":"proposed_rule","proposed_text":"Pause on errors"}), ts - d);
        let id_dup_old = ins("", "Habit A", json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","proposed_text":"Keep answers concise"}), ts - 2 * d);
        let id_dup_new = ins("", "Habit A (newer)", json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","proposed_text":"Keep answers concise"}), ts - d);
        let st = |id: i64| s(&hive.db.get("select status from objects where id=?", args!(id)).unwrap()["status"]);
        assert_eq!((prune_stale_decisions(&hive), st(id_old).as_str(), st(id_ov1).as_str(), st(id_ov2).as_str(), st(id_dup_old).as_str(), st(id_dup_new).as_str()), (4, "dismissed", "dismissed", "dismissed", "dismissed", "open"));
        assert!(!upsert_decision(&hive, &json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","title":"Different title","proposed_text":"Other wording"})));
        for (k, v) in [("coffee_morning", "Drinks iced oat latte in the morning"), ("coffee_shop", "Prefers local neighborhood roasters for iced oat lattes")] { crate::memory::exec(&hive.db, &json!({"action":"save_profile","key":k,"value":v,"category":"preferences"})).unwrap(); }
        hive.db.run("update memory set updated=? where key in ('coffee_morning','coffee_shop')", args!(ts - 5 * d));
        let m_ids: Vec<i64> = hive.db.all("select id from memory where key in ('coffee_morning','coffee_shop') order by id", &[]).into_iter().filter_map(|r| r["id"].as_i64()).collect();
        let inp = build_manager_input(&hive, ts - 60_000);
        assert!(inp["memories"].as_array().unwrap().len() >= 2 && inp["personal_brief_status"]["needs_refresh"] == json!(true) && !s(&inp["personal_brief_status"]["deterministic_brief_draft"]).is_empty());
        let res = apply_manager_plan(&hive, &json!({"synthesize_memories":[{"key":"coffee_preference","category":"preferences","value":"Prefers iced oat lattes from local neighborhood roasters.","source_ids":m_ids,"reason":"merge","confidence":0.95}],"playbooks":[{"scope":"","title":"Verify UI before closing","trigger":"before done","friction_pattern":"missed check","prevention_steps":["Run tests"],"source_task_ids":[],"confidence":0.92}],"compiled_personal_brief":"Background owner dossier (synthesized): Prefers iced oat lattes from local neighborhood roasters [M1]. Focuses on shipping clean personal agent tools with concise updates."}));
        assert_eq!((res["synthesized_memories"].as_u64(), res["playbooks_updated"].as_u64(), res["brief_compiled"].as_bool()), (Some(1), Some(1), Some(true)));
        let served = crate::db::brief::compile_context_brief(&hive, "", "", None);
        assert!(served["source"] == json!("synthesized") && s(&served["brief_text"]).contains("local neighborhood roasters"));
    }
}
