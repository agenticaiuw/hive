//! Out-of-band Ambient Hive Manager over a typed mutation event bus (Bitter Lesson).
//! One continuous policy over (confidence, reversibility, urgency):
//! high-confidence & reversible -> apply quietly (dedup, synthesize fragments, prune trivia,
//! consolidate ad-hoc object kinds) with bi-temporal soft-archive + 1-click undo;
//! uncertain, conflicting, or irreversible -> queue a 1-click Decision Card (+ inbox advisory if urgent).
//! Never modifies, merges, or deletes the owner's raw Ideas/Notes (`kind='note'`) or transcripts.
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

const PROTECTED_OBJECT_KINDS: &[&str] = &[
    "note", "transcript", "calendar_sync", "life_pulse", "nudge", "code_audit", "manager_decision", "hive_event",
    "approval_allow", "clarification_trajectory", "action_default", "index_life_config", "life_goal", "life_signal", "knowledge_node", "opportunity", "life_plan", "life_planner_config", "life_planner_prefs", "life_planner_history", "life_coach_model", "manager_status", "compiled_brief", "hive_config",
];

pub fn index_life_config(hive: &Hive) -> Value {
    let cur = hive.db.get("select data_json from objects where kind='index_life_config' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    json!({
        "enabled": cur["enabled"].as_bool().unwrap_or(true),
        "exclude": cur["exclude"].as_array().cloned().unwrap_or_default(),
        "provider": s(&cur["provider"]), "model": s(&cur["model"]), "effort": s(&cur["effort"]),
        "interval_hours": cur["interval_hours"].as_i64().unwrap_or(24).clamp(1, 168),
        "cooldown_mins": cur["cooldown_mins"].as_i64().unwrap_or(120).clamp(10, 1440),
        "last_run_at": cur["last_run_at"].as_i64().unwrap_or(0),
    })
}

pub fn save_index_life_config(hive: &Hive, patch: &Value) -> Result<Value, String> {
    let mut cfg = index_life_config(hive);
    if let Some(v) = patch["enabled"].as_bool() { cfg["enabled"] = json!(v); }
    if patch["exclude"].is_array() { cfg["exclude"] = patch["exclude"].clone(); }
    for k in ["provider", "model", "effort"] { if patch[k].is_string() { cfg[k] = patch[k].clone(); } }
    if let Some(h) = patch["interval_hours"].as_i64() { cfg["interval_hours"] = json!(h.clamp(4, 168)); }
    if let Some(c) = patch["cooldown_mins"].as_i64() { cfg["cooldown_mins"] = json!(c.clamp(10, 1440)); }
    if let Some(t) = patch["last_run_at"].as_i64() { cfg["last_run_at"] = json!(t.max(0)); }
    let payload = json!({"kind": "index_life_config", "scope": "", "status": "open", "title": "Index My Life Continuous Sync", "data": cfg});
    if let Some(eid) = hive.db.get("select id from objects where kind='index_life_config' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        ops::update_object(hive, eid, &payload)?;
    } else {
        ops::put_object(hive, &payload)?;
    }
    Ok(cfg)
}

pub fn research_backing() -> Value {
    json!([
        {"area": "Active Acknowledgments", "summary": "Counts only active agent citations, check_cmd passes, and memory acks instead of passive prompt injections, while exempting negative guardrails from silent-compliance bias.", "sources": ["MemRL (2025)", "ACE Utility (2025)", "ACT-R Activation"]},
        {"area": "Knowledge Base & Soft-Archive", "summary": "Stores durable facts with free-form categories and bi-temporal soft-archiving so synthesized or superseded entries remain auditable and 1-click restorable.", "sources": ["Graphiti Bi-Temporal Memory (arXiv:2501.13956)", "Letta MemFS"]},
        {"area": "Async Out-of-Band Manager", "summary": "Reconciles rules, synthesizes fragmented memory rows, and consolidates ad-hoc object kinds asynchronously over shared state without blocking active agents.", "sources": ["Google/MIT Multi-Agent Scaling (arXiv:2512.08296)", "Letta Sleep-Time Compute (arXiv:2504.13171)", "Mintzberg & Brooks's Law"]},
        {"area": "Proactive Clarification", "summary": "Decouples pre-flight ambiguity detection from execution before committing work, compounding answers into preference memory and logging trajectories.", "sources": ["Su & Cardie Action-Judgment Dissociation (arXiv:2605.25284)", "UserBench (arXiv:2507.22034)", "InteractComp (arXiv:2510.24668)", "PRELUDE / CIPHER"]}
    ])
}

pub fn emit_event(hive: &Hive, kind: &str, scope: &str, ref_id: i64, summary: &str) {
    let ts = now();
    let data = json!({"event_kind": kind, "ref_id": ref_id, "summary": short(summary, 240), "at": ts});
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'open',?,?,?,?)", args!(scope.trim(), short(&format!("{kind}: {summary}"), 120), data.to_string(), ts, ts));
    hive.db.run("delete from objects where kind='hive_event' and id not in (select id from objects where kind='hive_event' order by id desc limit 200)", &[]);
}

pub fn open_decisions(hive: &Hive, scope_filter: &str) -> Vec<Value> {
    let sf = scope_filter.trim().to_ascii_lowercase();
    ops::list_objects(hive, "manager_decision", "", "open", "", 40).into_iter().filter(|o| {
        if sf.is_empty() { return true; }
        let sc = s(&o["scope"]).to_ascii_lowercase();
        sc.is_empty() || sc == sf || sf.contains(&sc) || sc.contains(&sf)
    }).collect()
}

pub fn archived_items(hive: &Hive) -> Value {
    json!({
        "rules": hive.db.all("select id, text, scope, archived_at, superseded_by from rules where active=0 and coalesce(archived_at,0)>0 order by archived_at desc limit 30", &[]),
        "memories": hive.db.all("select id, tier, key, title, value, coalesce(json_extract(meta,'$.category'),'') as category, archived_at, superseded_by from memory where coalesce(archived_at,0)>0 order by archived_at desc limit 40", &[]),
        "objects": hive.db.all("select id, kind, title, updated from objects where status='archived' order by updated desc limit 30", &[]),
    })
}

fn record_manager_status(hive: &Hive, status: &str, summary: Option<&Value>) {
    let cur = hive.db.get("select id, data_json from objects where kind='manager_status' and status!='deleted' order by id desc limit 1", &[]);
    let mut data = cur.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    let ts = now();
    data["status"] = json!(status);
    if status == "running" { data["started_at"] = json!(ts); }
    else {
        data["last_run_at"] = json!(ts);
        if let Some(sum) = summary {
            data["last_summary"] = sum.clone();
            let mut hist = data["history"].as_array().cloned().unwrap_or_default();
            hist.insert(0, json!({"at": ts, "summary": sum}));
            hist.truncate(12);
            data["history"] = Value::Array(hist);
        }
    }
    let pay = json!({"kind":"manager_status","scope":"","status":"open","title":"Consolidation Manager","data":data});
    let _ = match cur.and_then(|r| r["id"].as_i64()) {
        Some(id) => ops::update_object(hive, id, &pay),
        None => ops::put_object(hive, &pay),
    };
}
fn format_pass_summary(sum: &Value) -> String {
    if !sum.is_object() { return String::new(); }
    let h = &sum["hygiene"];
    let mut p: Vec<String> = [
        (h["contacts_merged"].as_i64(), "contact merged", "contacts merged"), (h["orgs_unified"].as_i64(), "org unified", "orgs unified"),
        (h["memories_deduped"].as_i64(), "duplicate merged", "duplicates merged"), (h["rules"]["deduped"].as_i64(), "rule deduped", "rules deduped"),
        (sum["synthesized_memories"].as_i64(), "memory synthesized", "memories synthesized"), (sum["archived_memories"].as_i64(), "stale archived", "stale archived"),
        (sum["upserted_defaults"].as_i64(), "default updated", "defaults updated"), (sum["opportunities_proposed"].as_i64(), "opportunity", "opportunities"),
        (sum["decisions_created"].as_i64(), "decision queued", "decisions queued"), (sum["index_gaps"].as_i64(), "index gap", "index gaps"),
    ].into_iter().filter_map(|(n, sg, pl)| n.filter(|&x| x > 0).map(|x| format!("{x} {}", if x == 1 { sg } else { pl }))).collect();
    if sum["brief_compiled"] == true { p.push("brief refreshed".into()); }
    if let (Some(bt), Some(rt)) = (h["brief_tokens"].as_i64(), h["raw_kb_tokens"].as_i64()) { if bt > 0 && rt > 0 { p.push(format!("brief {bt}/{rt} tok")); } }
    if p.is_empty() { let tot = h["backfill"]["total_memory"].as_i64().unwrap_or(0); if tot > 0 { format!("All clean · {tot} memories checked") } else { "All clean".into() } } else { p.join(" · ") }
}

fn backfill_pass_changes(hive: &Hive, pass_at: i64) -> Vec<Value> {
    if pass_at <= 0 { return Vec::new(); }
    let (lo, hi) = (pass_at.saturating_sub(120_000), pass_at.saturating_add(15_000));
    let mut out = Vec::new();
    for r in hive.db.all("select id, kind, scope, title, coalesce(json_extract(data_json,'$.rationale'),'') as rat, coalesce(json_extract(data_json,'$.summary'),'') as sum, coalesce(json_extract(data_json,'$.event_kind'),'') as ek from objects where updated between ? and ? and status!='deleted' and kind in ('action_default','opportunity','manager_decision','hive_event','compiled_brief') order by updated desc limit 24", args!(lo, hi)) {
        let (id, kind, scope, title) = (r["id"].as_i64().unwrap_or(0), s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        match kind.as_str() {
            "action_default" => out.push(json!({"kind":"action_default","label":"Default","id":id,"title":title,"detail":scope,"tab":"defaults","open_key":format!("o:{id}")})),
            "opportunity" => out.push(json!({"kind":"opportunity","label":"Opportunity","id":id,"title":title,"detail":s(&r["rat"]),"tab":"data","obj_kind":"opportunity","open_key":format!("x:{id}")})),
            "manager_decision" => out.push(json!({"kind":"decision","label":"Decision","id":id,"title":title,"detail":s(&r["sum"]),"tab":"agents","open_key":format!("d:{id}")})),
            "hive_event" if s(&r["ek"]) == "index_gap" => out.push(json!({"kind":"index_gap","label":"Index gap","id":id,"title":if scope.is_empty() { title } else { scope },"detail":s(&r["sum"]),"tab":"agents"})),
            "compiled_brief" => out.push(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":scope,"tab":"brief"})),
            _ => {}
        }
    }
    out
}

pub fn always_on_agents(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let ms = hive.db.get("select data_json from objects where kind='manager_status' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    let il = index_life_config(hive);
    let pending = cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'");
    let gap_rows = hive.db.all("select id, scope, updated, coalesce(json_extract(data_json,'$.summary'),title) as summary from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')='index_gap' order by id desc limit 10", &[]);
    let recent_runs: Vec<Value> = hive.db.all("select t.id, t.title, t.status, t.updated, substr(coalesce(t.outcome, t.progress, ''), 1, 200) as summary from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where coalesce(json_extract(r.context,'$.personal_audit_mode'),'')!='' or coalesce(json_extract(r.context,'$.personal_audit_depth'),'')!='' or (coalesce(a.role,'')!='external' and (lower(t.title) like 'index my life%' or lower(t.title) like 'learn about me%')) order by t.updated desc, t.id desc limit 8", &[]);
    let active_idx = recent_runs.iter().find(|r| matches!(s(&r["status"]).as_str(), "open" | "working"));
    let cm_run = s(&ms["status"]) == "running";
    let (idx_st, idx_lbl, idx_tid, idx_sum) = if let Some(r) = active_idx { ("indexing", "Indexing live", r["id"].as_i64().unwrap_or(0), short(&s(&r["summary"]), 90)) }
        else if il["enabled"] == true { ("watching", "Live · Watching", 0, String::new()) }
        else { ("paused", "Paused", 0, String::new()) };
    let history: Vec<Value> = ms["history"].as_array().into_iter().flatten().map(|h| {
        let at = h["at"].as_i64().unwrap_or(0);
        let stored = h["summary"]["changes"].as_array().cloned().unwrap_or_default();
        let changes = if !stored.is_empty() { stored } else { backfill_pass_changes(hive, at) };
        json!({"at": at, "summary_text": format_pass_summary(&h["summary"]), "llm_error": s(&h["summary"]["llm_error"]), "changes": changes})
    }).collect();
    json!([
        {"id":"consolidation_manager","name":"Consolidation Manager","status":if cm_run { "consolidating" } else { "watching" },"status_label":if cm_run { "Consolidating…" } else { "Live · Watching" },"last_run_at":ms["last_run_at"].as_i64().unwrap_or(0),"pending_events":pending,"open_decisions":open_decisions(hive,"").len(),"summary":format_pass_summary(&ms["last_summary"]),"last_summary":ms["last_summary"],"history":history},
        {"id":"continuous_indexer","name":"Index My Life (Continuous)","enabled":il["enabled"],"status":idx_st,"status_label":idx_lbl,"active_task_id":idx_tid,"summary":idx_sum,"last_run_at":il["last_run_at"].as_i64().unwrap_or(0),"open_gaps":gap_rows.len(),"gaps":gap_rows,"recent_runs":recent_runs}
    ])
}

pub fn health_report(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    json!({
        "rules": {
            "active": cnt("select count(*) as n from rules where active=1 and (code is null or code='')"),
            "archived": cnt("select count(*) as n from rules where active=0 and coalesce(archived_at,0)>0"),
            "unused_exposed": cnt("select count(*) as n from rules where active=1 and (code is null or code='') and coalesce(acks,0)=0 and coalesce(exposures,hits,0)>=5 and coalesce(enforcement_mode,'')!='negative_guardrail'"),
            "guardrails": cnt("select count(*) as n from rules where active=1 and coalesce(enforcement_mode,'')='negative_guardrail'"),
        },
        "memories": {
            "active": cnt("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0"),
            "contacts": cnt("select count(*) as n from memory where tier='contact' and coalesce(archived_at,0)=0"),
            "archived": cnt("select count(*) as n from memory where coalesce(archived_at,0)>0"),
        },
        "pending_events": cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"),
        "open_decisions": open_decisions(hive, ""),
        "archived": archived_items(hive),
        "index_life": index_life_config(hive),
        "always_on_agents": always_on_agents(hive),
        "research_backing": research_backing(),
    })
}

pub fn run_hygiene(hive: &Hive) -> Value {
    let rc = crate::db::consolidate_rules(hive, &json!({}));
    let bf = crate::memory::backfill_origins(&hive.db);
    let (contacts_merged, orgs_unified) = crate::memory::dedup_contacts_and_orgs(&hive.db);
    let mut mem_deduped = 0usize;
    let rows = hive.db.all("select id, value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 order by id asc", &[]);
    let mut seen: std::collections::HashMap<String, (i64, i64)> = std::collections::HashMap::new();
    for r in rows {
        let (id, val, acks) = (r["id"].as_i64().unwrap_or(0), s(&r["value"]).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase(), r["acks"].as_i64().unwrap_or(0));
        if val.len() < 12 { continue; }
        if let Some(&(pid, packs)) = seen.get(&val) {
            let (win, lose) = if acks > packs { (id, pid) } else { (pid, id) };
            let _ = crate::memory::archive_row(&hive.db, lose, win, "exact duplicate");
            seen.insert(val, (win, acks.max(packs)));
            mem_deduped += 1;
        } else { seen.insert(val, (id, acks)); }
    }
    let mut opp_deduped = 0usize;
    let opps = hive.db.all("select id, title from objects where kind='opportunity' and status='open' order by updated desc, id desc limit 120", &[]);
    let mut kept_opps: Vec<String> = Vec::new();
    for o in opps {
        let (oid, title) = (o["id"].as_i64().unwrap_or(0), s(&o["title"]));
        if kept_opps.iter().any(|k| crate::db::life_os::title_overlap(k, &title) >= 0.50) {
            hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), oid));
            opp_deduped += 1;
        } else { kept_opps.push(title); }
    }
    let b = crate::db::brief::compile_context_brief(hive, "", "", None);
    if mem_deduped + contacts_merged + orgs_unified + opp_deduped > 0 { hive.bump(); }
    json!({"ok": true, "rules": rc, "backfill": bf, "memories_deduped": mem_deduped, "opportunities_deduped": opp_deduped, "contacts_merged": contacts_merged, "orgs_unified": orgs_unified, "brief_tokens": b["token_estimate"], "raw_kb_tokens": b["raw_kb_tokens"], "compression_pct": b["compression_pct"]})
}

fn upsert_decision(hive: &Hive, d: &Value) -> bool {
    let (a, b, sc, title) = (d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["scope"]), s(&d["title"]));
    if title.trim().is_empty() { return false; }
    let dup = open_decisions(hive, "").into_iter().any(|o| {
        let (oa, ob) = (o["data"]["item_a_id"].as_i64().unwrap_or(0), o["data"]["item_b_id"].as_i64().unwrap_or(0));
        (a > 0 && b > 0 && ((oa == a && ob == b) || (oa == b && ob == a))) || s(&o["title"]).eq_ignore_ascii_case(title.trim())
    });
    if dup { return false; }
    ops::put_object(hive, &json!({
        "kind": "manager_decision", "scope": sc, "status": "open", "title": short(title.trim(), 120),
        "data": {"item_type": if s(&d["item_type"]) == "memory" { "memory" } else { "rule" }, "item_a_id": a, "item_b_id": b, "summary": short(&s(&d["summary"]), 360), "recommendation": short(&s(&d["recommendation"]), 160), "urgent": d["urgent"] == true}
    })).is_ok()
}

/// Deterministically apply a structured Ambient Manager synthesis/hygiene plan (bi-temporal soft-archive + undo).
pub fn apply_manager_plan(hive: &Arc<Hive>, plan: &Value) -> Value {
    let (mut sm, mut am, mut co, mut rr, mut dc, mut ad, mut ud, mut ig) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let mut changes: Vec<Value> = Vec::new();
    for m in plan["synthesize_memories"].as_array().into_iter().flatten().filter(|m| m["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (key, cat, val, reason) = (s(&m["key"]), s(&m["category"]), s(&m["value"]), s(&m["reason"]));
        let ids: Vec<i64> = m["source_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if key.trim().is_empty() || val.trim().is_empty() || ids.len() < 2 { continue; }
        let mut sources = Vec::new();
        let mut first_tid = 0i64;
        for &id in &ids {
            if let Some(row) = hive.db.get("select meta from memory where id=? and tier='profile'", args!(id)) {
                let meta: Value = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
                if first_tid == 0 { first_tid = meta["_origin"]["task_id"].as_i64().unwrap_or(0); }
                let src = s(&meta["_origin"]["source"]);
                if !src.is_empty() && !sources.contains(&src) { sources.push(src); }
            }
        }
        let origin_src = if sources.is_empty() { "Synthesized by Ambient Manager".into() } else { short(&sources.join("; "), 160) };
        let ctx = format!("Synthesized from {} entries ({})", ids.len(), if reason.is_empty() { "consolidated fragments" } else { reason.trim() });
        let save_arg = json!({"category": cat, "source": origin_src, "context": ctx, "_origin_task_id": first_tid});
        if crate::memory::save_profile_with_origin(&hive.db, &key, &val, &save_arg).is_ok() {
            let win_id = hive.db.get("select id from memory where tier='profile' and key=?", args!(key.trim())).and_then(|r| r["id"].as_i64()).unwrap_or(0);
            for &id in &ids {
                if id != win_id && crate::memory::archive_row(&hive.db, id, win_id, &format!("synthesized into {key}")).is_ok() { am += 1; }
            }
            changes.push(json!({"kind":"memory","label":"Synthesized","id":win_id,"title":key.trim(),"detail":short(&ctx,140),"tab":"prefs","open_key":format!("m:{win_id}")}));
            sm += 1;
        }
    }
    for m in plan["archive_memory"].as_array().into_iter().flatten().filter(|m| m["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (id, sup) = (m["id"].as_i64().unwrap_or(0), m["superseded_by"].as_i64().unwrap_or(0).max(0));
        let mkey = hive.db.get("select key from memory where id=?", args!(id)).map(|r| s(&r["key"])).unwrap_or_default();
        if id > 0 && id != sup && crate::memory::archive_row(&hive.db, id, sup, &s(&m["reason"])).is_ok() {
            changes.push(json!({"kind":"archived","label":"Archived","id":id,"title":if mkey.is_empty(){format!("Memory #{id}")}else{mkey},"detail":short(&s(&m["reason"]),140),"tab":"agents"}));
            am += 1;
        }
    }
    for obj in plan["consolidate_objects"].as_array().into_iter().flatten().filter(|o| o["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (kind, title, summary) = (s(&obj["target_kind"]), s(&obj["title"]), s(&obj["summary"]));
        let ids: Vec<i64> = obj["source_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if kind.trim().is_empty() || title.trim().is_empty() || ids.is_empty() || PROTECTED_OBJECT_KINDS.contains(&kind.trim()) { continue; }
        let mut eligible = Vec::new();
        for &id in &ids {
            if let Some(row) = hive.db.get("select id, kind, title from objects where id=? and status!='archived'", args!(id)) {
                let k = s(&row["kind"]);
                if !PROTECTED_OBJECT_KINDS.contains(&k.as_str()) { eligible.push((id, k, s(&row["title"]))); }
            }
        }
        if eligible.is_empty() { continue; }
        let src_desc = eligible.iter().map(|(id, k, t)| format!("#{id} ({k}: {t})")).collect::<Vec<_>>().join("; ");
        if let Ok(created) = ops::put_object(hive, &json!({
            "kind": kind.trim(), "title": short(title.trim(), 120), "status": "open",
            "source": "Consolidated by Ambient Manager", "context": short(&src_desc, 240),
            "data": {"summary": summary.trim(), "merged_from": eligible.iter().map(|(id, _, _)| *id).collect::<Vec<_>>()}
        })) {
            let new_id = created["id"].as_i64().unwrap_or(0);
            for (id, _, _) in eligible {
                if id != new_id {
                    hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), id));
                    co += 1;
                }
            }
            changes.push(json!({"kind":"object","label":"Consolidated","id":new_id,"title":short(title.trim(),100),"detail":short(&summary,140),"tab":"data","obj_kind":kind.trim(),"open_key":format!("x:{new_id}")}));
        }
    }
    for r in plan["retire_dup_rules"].as_array().into_iter().flatten().filter(|r| r["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (id, sup) = (r["id"].as_i64().unwrap_or(0), r["superseded_by"].as_i64().unwrap_or(0));
        if id > 0 && id != sup {
            if let Some(row) = hive.db.get("select text from rules where id=? and active=1", args!(id)) {
                hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), sup, id));
                changes.push(json!({"kind":"rule","label":"Rule retired","id":id,"title":short(&s(&row["text"]),100),"detail":short(&s(&r["reason"]),120),"tab":"agents"}));
                rr += 1;
            }
        }
    }
    for d in plan["decisions"].as_array().into_iter().flatten() {
        if upsert_decision(hive, d) {
            changes.push(json!({"kind":"decision","label":"Decision","id":0,"title":short(&s(&d["title"]),100),"detail":short(&s(&d["summary"]),140),"tab":"agents"}));
            dc += 1;
        }
    }
    for a in plan["advisories"].as_array().into_iter().flatten() {
        let (tid, txt) = (a["task_id"].as_i64().unwrap_or(0), s(&a["text"]));
        if tid > 0 && !txt.trim().is_empty() && hive.message_task(tid, 0, &format!("Ambient Manager advisory: {}", short(txt.trim(), 280)), "hive-manager").is_ok() {
            changes.push(json!({"kind":"advisory","label":"Advisory","id":tid,"title":short(txt.trim(),120),"detail":"","tab":"agents","task_id":tid}));
            ad += 1;
        }
    }
    for u in plan["upsert_action_defaults"].as_array().into_iter().flatten().filter(|u| u["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
        let (title, scope) = (s(&u["title"]), s(&u["domain"]).trim().to_ascii_lowercase());
        if title.trim().is_empty() || !u["data"].is_object() { continue; }
        let payload = json!({"kind": "action_default", "scope": scope, "status": "open", "title": short(title.trim(), 120), "source": "Extracted by Ambient Manager", "context": short(&s(&u["reason"]), 200), "data": u["data"]});
        let res = match hive.db.get("select id from objects where kind='action_default' and status!='deleted' and lower(title)=lower(?) limit 1", args!(title.trim())).and_then(|r| r["id"].as_i64()) {
            Some(eid) => ops::update_object(hive, eid, &payload),
            None => ops::put_object(hive, &payload),
        };
        if let Ok(saved) = res {
            let oid = saved["id"].as_i64().unwrap_or(0);
            changes.push(json!({"kind":"action_default","label":"Default","id":oid,"title":short(title.trim(),100),"detail":short(&s(&u["reason"]),140),"tab":"defaults","open_key":format!("o:{oid}")}));
            ud += 1;
        }
    }
    for g in plan["index_gaps"].as_array().into_iter().flatten() {
        let (dom, focus) = (s(&g["domain"]).trim().to_string(), s(&g["focus"]).trim().to_string());
        if focus.is_empty() { continue; }
        let dup = hive.db.get("select 1 from objects where kind='hive_event' and status='open' and json_extract(data_json,'$.event_kind')='index_gap' and lower(scope)=lower(?) limit 1", args!(dom.clone())).is_some();
        if !dup {
            emit_event(hive, "index_gap", &dom, 0, &focus);
            changes.push(json!({"kind":"index_gap","label":"Index gap","id":0,"title":if dom.is_empty(){"General".into()}else{dom},"detail":short(&focus,160),"tab":"agents"}));
            ig += 1;
        }
    }
    let mut op = 0usize;
    let mut known_opps: Vec<String> = hive.db.all("select title from objects where kind='opportunity' and status!='deleted' order by updated desc limit 200", &[]).into_iter().map(|r| s(&r["title"])).filter(|t| !t.is_empty()).collect();
    for p in plan["propose_opportunities"].as_array().into_iter().flatten().filter(|p| p["confidence"].as_f64().unwrap_or(0.0) >= 0.80) {
        let (title, scope) = (s(&p["title"]), s(&p["domain"]).trim().to_ascii_lowercase());
        let t = title.trim();
        if t.is_empty() || known_opps.iter().any(|k| k.eq_ignore_ascii_case(t) || crate::db::life_os::title_overlap(k, t) >= 0.48) { continue; }
        let payload = json!({"kind":"opportunity","scope":scope,"status":"open","title":short(t,120),"source":"Proposed by Ambient Manager","context":short(&s(&p["rationale"]),200),"data":{"action_kind":s(&p["action_kind"]),"priority":p["priority"].as_i64().unwrap_or(60),"rationale":s(&p["rationale"]),"why_now":s(&p["why_now"]),"draft":p["draft"]}});
        if let Ok(saved) = ops::put_object(hive, &payload) {
            known_opps.push(t.to_string());
            let oid = saved["id"].as_i64().unwrap_or(0);
            changes.push(json!({"kind":"opportunity","label":"Opportunity","id":oid,"title":short(t,100),"detail":short(&s(&p["rationale"]),140),"tab":"data","obj_kind":"opportunity","open_key":format!("x:{oid}")}));
            op += 1;
        }
    }
    let mut brief_updated = false;
    let syn_brief = s(&plan["compiled_personal_brief"]);
    if syn_brief.trim().len() >= 120 {
        let cur = crate::db::brief::compile_context_brief(hive, "", "", None);
        if cur["manual_override"] != true {
            let mids: Vec<i64> = cur["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            brief_updated = crate::db::brief::save_compiled_brief(hive, "personal", &syn_brief, &s(&cur["rev"]), &mids, false).is_ok();
            if brief_updated { changes.push(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":format!("{} tokens", cur["token_estimate"]),"tab":"brief"})); }
        }
    }
    if sm + am + co + rr + dc + ad + ud + ig + op > 0 || brief_updated { hive.bump(); }
    json!({"synthesized_memories": sm, "archived_memories": am, "consolidated_objects": co, "retired_rules": rr, "decisions_created": dc, "advisories_sent": ad, "upserted_defaults": ud, "index_gaps": ig, "opportunities_proposed": op, "brief_compiled": brief_updated, "changes": changes})
}

pub fn run_manager_cycle(hive: &Arc<Hive>) -> Value {
    record_manager_status(hive, "running", None);
    let hygiene = run_hygiene(hive);
    let open_ev = hive.db.all("select id, scope, title from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap' order by id desc limit 25", &[]);
    if hive.is_stub() { let r = json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0}); record_manager_status(hive, "idle", Some(&r)); return r; }
    let eng = match hive.resolve_engine("") { Ok(e) => e, Err(_) => { let r = json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0}); record_manager_status(hive, "idle", Some(&r)); return r; } };
    let sel = match crate::hive::chat_selection_with_models(&eng, &json!({"effort":"low"}), &hive.raw_provider_models(Hive::engine_id(&eng))) { Ok(s) => s, Err(_) => { let r = json!({"ok": true, "hygiene": hygiene}); record_manager_status(hive, "idle", Some(&r)); return r; } };
    let rules = hive.db.all("select id, scope, text, coalesce(acks,0) as acks, coalesce(exposures,hits,0) as exposures from rules where active=1 and (code is null or code='') order by scope, id desc limit 90", &[]);
    let mems = hive.db.all("select id, coalesce(json_extract(meta,'$.category'),'general') as category, key, substr(value,1,150) as value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 order by updated desc limit 240", &[]);
    let objs = hive.db.all("select id, kind, title, substr(data_json,1,160) as preview from objects where status not in ('deleted','archived') and kind not in ('note','transcript','calendar_sync','life_pulse','nudge','code_audit','manager_decision','hive_event','approval_allow','clarification_trajectory','action_default','index_life_config','life_goal','life_signal','knowledge_node','opportunity','manager_status','compiled_brief','hive_config') order by updated desc limit 60", &[]);
    let life_ctx = crate::db::life_os::snapshot(hive);
    let hive_notes = hive.db.all("select id, scope, title, substr(data_json,1,240) as preview, updated from objects where kind='note' and status='open' order by updated desc limit 20", &[]);
    let cal_sync = hive.db.get("select substr(data_json,1,2400) as preview, updated from objects where kind='calendar_sync' order by updated desc limit 1", &[]).unwrap_or_else(|| json!({}));
    let clarifs = hive.db.all("select id, title, substr(data_json,1,220) as preview from objects where kind='clarification_trajectory' order by id desc limit 8", &[]);
    let done_tasks = hive.db.all("select id, project, title, substr(coalesce(outcome,''),1,160) as outcome from tasks where status='done' order by updated desc limit 8", &[]);
    let active_tasks = hive.db.all("select id, project, title from tasks where status in ('working','open','idle') order by updated desc limit 12", &[]);
    let schema = json!({"type":"object","additionalProperties":false,"required":["synthesize_memories","archive_memory","consolidate_objects","retire_dup_rules","decisions","advisories","upsert_action_defaults","index_gaps","propose_opportunities","compiled_personal_brief"],"properties":{
        "synthesize_memories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["key","category","value","source_ids","reason","confidence"],"properties":{"key":{"type":"string"},"category":{"type":"string"},"value":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "archive_memory":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "consolidate_objects":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["target_kind","title","summary","source_ids","reason","confidence"],"properties":{"target_kind":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"source_ids":{"type":"array","items":{"type":"integer"}},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "retire_dup_rules":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "decisions":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","summary","item_a_id","item_b_id","item_type","recommendation","urgent"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"item_a_id":{"type":"integer"},"item_b_id":{"type":"integer"},"item_type":{"type":"string","enum":["rule","memory"]},"recommendation":{"type":"string"},"urgent":{"type":"boolean"}}}},
        "advisories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["task_id","text"],"properties":{"task_id":{"type":"integer"},"text":{"type":"string"}}}},
        "upsert_action_defaults":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","title","data","reason","confidence"],"properties":{"domain":{"type":"string"},"title":{"type":"string"},"data":{"type":"object"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "index_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","focus"],"properties":{"domain":{"type":"string"},"focus":{"type":"string"}}}},
        "propose_opportunities":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","title","action_kind","priority","rationale","why_now","draft","confidence"],"properties":{"domain":{"type":"string"},"title":{"type":"string"},"action_kind":{"type":"string"},"priority":{"type":"integer"},"rationale":{"type":"string"},"why_now":{"type":"string"},"draft":{"type":"object"},"confidence":{"type":"number"}}}},
        "compiled_personal_brief":{"type":"string"}
    }});
    let existing_opps: Vec<Value> = hive.db.all("select title, status, scope from objects where kind='opportunity' and status!='deleted' order by updated desc limit 80", &[]);
    let prompt = "You are Hive's out-of-band Ambient Manager. Keep the Knowledge Base crisp, actionable, and conflict-free under ONE policy (confidence >= 0.85 for reversible actions): (1) synthesize_memories: merge fragmented micro-rows into ONE durable snake_case key with a concise topic category; (2) archive_memory: soft-archive duplicates or one-off trivia (NEVER archive durable preferences, raw notes, or life_os/action_default objects); (3) consolidate_objects: collapse ad-hoc subagent kinds into canonical dossiers; (4) retire_dup_rules; (5) decisions: queue genuine contradictions; (6) advisories: short urgent advisory; (7) upsert_action_defaults: passively extract reusable recurring choices; (8) index_gaps: flag concrete unindexed domains; (9) propose_opportunities: ONLY propose genuinely NEW opportunities from new notes/events/signals — NEVER re-propose or reword anything already present in `existing_opportunities` (return [] if nothing new); (10) compiled_personal_brief: optionally synthesize a crisp, passively-framed, deduplicated personal Session Brief (~1500-3000 tokens, citing `[M<id>]`, prioritizing high-ack facts, active goals, key people, and actionable usuals) or return \"\" to keep the deterministic compiler.";
    let input = json!({"recent_events": open_ev, "active_rules": rules, "memories": mems, "objects": objs, "existing_opportunities": existing_opps, "hive_notes": hive_notes, "calendar_sync": cal_sync, "life_os": life_ctx["summary"], "goals": life_ctx["goals"], "signals": life_ctx["signals"], "recent_clarifications": clarifs, "recent_done_tasks": done_tasks, "active_tasks": active_tasks}).to_string();
    let cwd = hive.repo.as_deref().unwrap_or(&hive.state);
    let mut out = json!({"ok": true, "hygiene": hygiene, "synthesized_memories": 0, "archived_memories": 0, "consolidated_objects": 0, "retired_rules": 0, "decisions_created": 0, "advisories_sent": 0, "upserted_defaults": 0, "index_gaps": 0, "opportunities_proposed": 0, "brief_compiled": false});
    match runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 120, read_only: true }) {
        Ok((plan, _)) => {
            let applied = apply_manager_plan(hive, &plan);
            for k in ["synthesized_memories", "archived_memories", "consolidated_objects", "retired_rules", "decisions_created", "advisories_sent", "upserted_defaults", "index_gaps", "opportunities_proposed", "brief_compiled", "changes"] { out[k] = applied[k].clone(); }
        }
        Err(e) => { out["llm_error"] = json!(short(&e, 180)); }
    }
    hive.db.run("update objects set status='done', updated=? where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", args!(now()));
    record_manager_status(hive, "idle", Some(&out));
    hive.bump();
    out
}

pub fn resolve_decision(hive: &Hive, decision_id: i64, choice: &str) -> Result<Value, String> {
    let row = hive.db.get("select * from objects where id=? and kind='manager_decision'", args!(decision_id)).ok_or("No such decision.")?;
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
    let (itype, a, b) = (s(&data["item_type"]), data["item_a_id"].as_i64().unwrap_or(0), data["item_b_id"].as_i64().unwrap_or(0));
    let (older, newer) = if a > 0 && b > 0 { (a.min(b), a.max(b)) } else { (a, b) };
    let archive_one = |lose: i64, win: i64| {
        if lose <= 0 { return None; }
        if itype == "memory" { let _ = crate::memory::archive_row(&hive.db, lose, win, "owner decision"); }
        else { hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), win, lose)); }
        Some(json!({"kind": if itype == "memory" { "memory" } else { "rule" }, "id": lose}))
    };
    let archived = match choice.trim() {
        "keep_newer" => archive_one(older, newer),
        "keep_older" => archive_one(newer, older),
        "keep_both" | "dismiss" => None,
        other => return Err(format!("Unknown choice '{other}' (use keep_newer|keep_older|keep_both|dismiss).")),
    };
    ops::update_object(hive, decision_id, &json!({"status": "resolved", "data": {"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": data["summary"], "choice": choice.trim(), "archived": archived}}))?;
    hive.bump();
    Ok(json!({"ok": true, "decision_id": decision_id, "choice": choice.trim(), "archived": archived}))
}

pub fn restore_item(hive: &Hive, kind: &str, id: i64) -> Result<Value, String> {
    if id <= 0 { return Err("Give a valid id.".into()); }
    match kind.trim() {
        "rule" => { hive.db.run("update rules set active=1, archived_at=0, superseded_by=0 where id=?", args!(id)); hive.bump(); Ok(json!({"ok": true, "kind": "rule", "id": id})) }
        "memory" => { let r = crate::memory::restore_row(&hive.db, id)?; hive.bump(); Ok(r) }
        "object" => { hive.db.run("update objects set status='open', updated=? where id=?", args!(now(), id)); hive.bump(); Ok(json!({"ok": true, "kind": "object", "id": id})) }
        other => Err(format!("Unknown kind '{other}' (use rule|memory|object).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn ambient_manager_hygiene_synthesis_object_consolidation_and_undo_preserve_raw_notes() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let note = ops::put_object(&hive, &json!({"kind":"note","title":"raw thought","data":{"text":"my raw idea"}})).unwrap();
        let note_id = note["id"].as_i64().unwrap();
        let r1 = ops::add_rule(&hive, "Use port 8080 for dev panel", "q", "folder:/tmp/p").unwrap();
        let r2 = hive.db.run("insert into rules(text,quote,scope,at) values('Use port 8080 for dev panel','q','folder:/tmp/p',1)", &[]);
        emit_event(&hive, "rule_added", "folder:/tmp/p", r2, "Added duplicate rule");
        assert_eq!(run_hygiene(&hive)["rules"]["deduped"].as_u64(), Some(1));
        // Synthesis merges fragmented wave rows into one canonical key & archives fragments, and consolidates ad-hoc atlas_* objects while protecting notes.
        crate::memory::save_profile_with_origin(&hive.db, "uw_sent_wave1_0", "Uses Discord for org A", &json!({"category":"people_orgs","source":"Mail 1"})).unwrap();
        crate::memory::save_profile_with_origin(&hive.db, "uw_sent_wave2_1", "Uses Discord for org B", &json!({"category":"people_orgs","source":"Mail 2"})).unwrap();
        crate::memory::save_profile_with_origin(&hive.db, "one_off_trivia", "Asked about break in loop", &json!({"category":"habits_prefs","source":"Chat"})).unwrap();
        let m1 = hive.db.get("select id from memory where key='uw_sent_wave1_0'", &[]).unwrap()["id"].as_i64().unwrap();
        let m2 = hive.db.get("select id from memory where key='uw_sent_wave2_1'", &[]).unwrap()["id"].as_i64().unwrap();
        let m3 = hive.db.get("select id from memory where key='one_off_trivia'", &[]).unwrap()["id"].as_i64().unwrap();
        let a1 = ops::put_object(&hive, &json!({"kind":"atlas_uw","title":"UW scratch","data":{"text":"x"}})).unwrap()["id"].as_i64().unwrap();
        let a2 = ops::put_object(&hive, &json!({"kind":"atlas_roots","title":"Roots scratch","data":{"text":"y"}})).unwrap()["id"].as_i64().unwrap();
        let adef = ops::put_object(&hive, &json!({"kind":"action_default","scope":"dining","title":"Noodle Shop usual","data":{"entity":"Noodle Shop","platform":"DeliveryApp","items_or_params":"Spicy beef ramen, extra broth","evidence_count":9}})).unwrap()["id"].as_i64().unwrap();
        let applied = apply_manager_plan(&hive, &json!({
            "synthesize_memories": [{"key":"org_communication_channels","category":"people_orgs","value":"Uses Discord as primary channel across student orgs.","source_ids":[m1, m2],"reason":"merge wave fragments","confidence":0.95}],
            "archive_memory": [{"id":m3,"superseded_by":0,"reason":"ephemeral trivia","confidence":0.92}],
            "consolidate_objects": [{"target_kind":"person_profile","title":"Consolidated Profile","summary":"Combined atlas scratch reports","source_ids":[a1, a2, note_id, adef],"reason":"collapse atlas_* kinds","confidence":0.95}],
            "upsert_action_defaults": [{"domain":"travel","title":"Standard airline seat","data":{"entity":"Domestic flights","items_or_params":"Window seat near front","evidence_count":6},"reason":"clarified during trip booking","confidence":0.94}],
            "index_gaps": [{"domain":"commerce","focus":"Missing recurring order customizations on grocery apps"}],
            "retire_dup_rules": [], "decisions": [], "advisories": []
        }));
        assert_eq!((&applied["synthesized_memories"], &applied["archived_memories"], &applied["consolidated_objects"], &applied["upserted_defaults"], &applied["index_gaps"]), (&json!(1), &json!(3), &json!(2), &json!(1), &json!(1)));
        assert!(hive.db.get("select id from objects where id=? and kind='note' and status='open'", args!(note_id)).is_some(), "raw notes must never be archived");
        assert!(hive.db.get("select id from objects where id=? and kind='action_default' and status='open'", args!(adef)).is_some(), "action_default objects must never be archived as trivia");
        // JIT retrieval returns matching structured action_default for 1-sentence commands without colliding with memory.id.
        let jit = crate::memory::search(&hive.db, "order my usual at Noodle Shop right now", "", 4);
        assert!(jit.iter().any(|h| h["tier"] == "action_default" && h["object_id"].as_i64() == Some(adef) && h["id"].is_null() && s(&h["text"]).contains("Spicy beef ramen")), "expected JIT action_default hit: {jit:?}");
        let kinds: Vec<String> = ops::object_kinds_summary(&hive).into_iter().map(|k| s(&k["kind"])).collect();
        assert!(kinds.contains(&"person_profile".into()) && kinds.contains(&"action_default".into()) && !kinds.contains(&"atlas_uw".into()) && !kinds.contains(&"atlas_roots".into()), "archived ad-hoc atlas kinds must vanish while action_default stays visible: {kinds:?}");
        restore_item(&hive, "object", a1).unwrap();
        assert_eq!(hive.db.get("select status from objects where id=?", args!(a1)).unwrap()["status"], "open");
        // Conflict decision resolution & 1-click undo.
        let r3 = ops::add_rule(&hive, "Serve dev panel on port 9000", "q", "folder:/tmp/p").unwrap();
        assert!(upsert_decision(&hive, &json!({"scope":"folder:/tmp/p","title":"Conflicting dev panel port","summary":"R2 vs R3","item_a_id":r1,"item_b_id":r3,"item_type":"rule","recommendation":"keep_newer","urgent":false})));
        let rep = health_report(&hive);
        assert_eq!(rep["open_decisions"].as_array().unwrap().len(), 1);
        let did = rep["open_decisions"][0]["id"].as_i64().unwrap();
        assert_eq!(resolve_decision(&hive, did, "keep_newer").unwrap()["archived"]["id"].as_i64(), Some(r1.min(r3)));
        restore_item(&hive, "rule", r1.min(r3)).unwrap();
        assert_eq!(hive.db.get("select active from rules where id=?", args!(r1.min(r3))).unwrap()["active"], 1);
        // Fuzzy opportunity dedup prevents repeated reworded proposals across passes, and external coding tasks never pose as Index My Life runs.
        ops::put_object(&hive, &json!({"kind":"opportunity","scope":"health","title":"Renew or empty Bakke Rec Well locker before Dec 24","status":"open","data":{}})).unwrap();
        let dup_res = apply_manager_plan(&hive, &json!({
            "propose_opportunities": [{"domain":"health","title":"Renew or empty Rec Well Bakke locker before Thu Dec 24 ($15 penalty)","action_kind":"reminder","priority":90,"rationale":"dup","why_now":"now","draft":{},"confidence":0.95}]
        }));
        assert_eq!(dup_res["opportunities_proposed"], json!(0));
        let ext_aid = hive.db.run("insert into agents(role,name,status) values('external','ext','done')", &[]);
        assert!(ext_aid > 0);
        assert!(hive.db.run("insert into tasks(title,status,agent_id,updated) values('Index My Life prompt fix','done',?,100)", args!(ext_aid)) > 0);
        let ao = always_on_agents(&hive);
        assert!(ao[1]["recent_runs"].as_array().unwrap().is_empty(), "external coding tasks must not appear under Index My Life runs");
        assert!(hive.db.run("insert into tasks(title,status,updated) values('Index My Life — Incremental sync','done',101)", &[]) > 0);
        let ao2 = always_on_agents(&hive);
        assert_eq!(ao2[1]["recent_runs"].as_array().unwrap().len(), 1, "real Index My Life runs must appear");
    }
}
