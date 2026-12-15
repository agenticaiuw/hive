//! Out-of-band Ambient Hive Manager over a typed mutation event bus (Bitter Lesson).
//! One continuous policy over (confidence, reversibility, urgency):
//! high-confidence & reversible -> apply quietly with bi-temporal soft-archive + 1-click undo;
//! uncertain, conflicting, or irreversible -> queue a 1-click Decision Card (+ inbox advisory if urgent).
//! Never modifies, merges, or deletes the owner's raw Ideas/Notes (`kind='note'`).
use crate::{args, db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn research_backing() -> Value {
    json!([
        {"area": "Active Acknowledgments", "summary": "Counts only active agent citations, check_cmd passes, and memory acks instead of passive prompt injections, while exempting negative guardrails from silent-compliance bias.", "sources": ["MemRL (2025)", "ACE Utility (2025)", "ACT-R Activation"]},
        {"area": "Operational KB & Soft-Archive", "summary": "Stores durable facts in 6 operational slots with bi-temporal soft-archiving so superseded entries remain auditable and 1-click restorable.", "sources": ["CoALA", "Graphiti Bi-Temporal Memory (arXiv:2501.13956)", "Letta MemFS"]},
        {"area": "Async Out-of-Band Manager", "summary": "Reconciles rules and cross-session conflicts asynchronously over shared state, avoiding O(n^2) peer churn and synchronous bottlenecks.", "sources": ["Google/MIT Multi-Agent Scaling (arXiv:2512.08296)", "Letta Sleep-Time Compute (arXiv:2504.13171)", "Mintzberg & Brooks's Law"]},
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
        "memories": hive.db.all("select id, tier, key, title, value, coalesce(category,'') as category, archived_at, superseded_by from memory where coalesce(archived_at,0)>0 order by archived_at desc limit 30", &[]),
    })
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
            "archived": cnt("select count(*) as n from memory where coalesce(archived_at,0)>0"),
        },
        "pending_events": cnt("select count(*) as n from objects where kind='hive_event' and status='open'"),
        "open_decisions": open_decisions(hive, ""),
        "archived": archived_items(hive),
        "research_backing": research_backing(),
    })
}

pub fn run_hygiene(hive: &Hive) -> Value {
    let rc = crate::db::consolidate_rules(hive, &json!({}));
    let bf = crate::memory::backfill_origins(&hive.db);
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
    if mem_deduped > 0 { hive.bump(); }
    json!({"ok": true, "rules": rc, "backfill": bf, "memories_deduped": mem_deduped})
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

pub fn run_manager_cycle(hive: &Arc<Hive>) -> Value {
    let hygiene = run_hygiene(hive);
    let open_ev = hive.db.all("select id, scope, title from objects where kind='hive_event' and status='open' order by id desc limit 25", &[]);
    if hive.is_stub() { return json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0}); }
    let eng = match hive.resolve_engine("") { Ok(e) => e, Err(_) => return json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0}) };
    let sel = match crate::hive::chat_selection_with_models(&eng, &json!({"effort":"low"}), &hive.raw_provider_models(Hive::engine_id(&eng))) { Ok(s) => s, Err(_) => return json!({"ok": true, "hygiene": hygiene}) };
    let rules = hive.db.all("select id, scope, text, coalesce(acks,0) as acks, coalesce(exposures,hits,0) as exposures from rules where active=1 and (code is null or code='') order by scope, id desc limit 90", &[]);
    let mems = hive.db.all("select id, coalesce(category,'') as category, key, substr(value,1,160) as value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 order by updated desc limit 60", &[]);
    let active_tasks = hive.db.all("select id, project, title from tasks where status in ('working','open','idle') order by updated desc limit 12", &[]);
    let schema = json!({"type":"object","additionalProperties":false,"required":["archive_memory","retire_dup_rules","decisions","advisories"],"properties":{
        "archive_memory":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "retire_dup_rules":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["id","superseded_by","reason","confidence"],"properties":{"id":{"type":"integer"},"superseded_by":{"type":"integer"},"reason":{"type":"string"},"confidence":{"type":"number"}}}},
        "decisions":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["scope","title","summary","item_a_id","item_b_id","item_type","recommendation","urgent"],"properties":{"scope":{"type":"string"},"title":{"type":"string"},"summary":{"type":"string"},"item_a_id":{"type":"integer"},"item_b_id":{"type":"integer"},"item_type":{"type":"string","enum":["rule","memory"]},"recommendation":{"type":"string"},"urgent":{"type":"boolean"}}}},
        "advisories":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["task_id","text"],"properties":{"task_id":{"type":"integer"},"text":{"type":"string"}}}}
    }});
    let prompt = "You are Hive's out-of-band Ambient Manager. Evaluate active rules, memories, and recent events under ONE general policy: (1) high-confidence (>=0.85) reversible duplicates/subsumptions -> retire_dup_rules or archive_memory; (2) genuine contradictions or ambiguous conflicts where owner intent matters -> decisions (item_a_id=older, item_b_id=newer, urgent=true only if an active task is working in that scope); (3) if urgent, emit a short non-blocking advisory to task_id. Never invent conflicts or delete distinct preferences.";
    let input = json!({"recent_events": open_ev, "active_rules": rules, "memories": mems, "active_tasks": active_tasks}).to_string();
    let cwd = hive.repo.as_deref().unwrap_or(&hive.state);
    let mut out = json!({"ok": true, "hygiene": hygiene, "archived_memories": 0, "retired_rules": 0, "decisions_created": 0, "advisories_sent": 0});
    if let Ok((plan, _)) = runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 120, read_only: true }) {
        let (mut am, mut rr, mut dc, mut ad) = (0usize, 0usize, 0usize, 0usize);
        for m in plan["archive_memory"].as_array().into_iter().flatten().filter(|m| m["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
            let (id, sup) = (m["id"].as_i64().unwrap_or(0), m["superseded_by"].as_i64().unwrap_or(0));
            if id > 0 && id != sup && crate::memory::archive_row(&hive.db, id, sup, &s(&m["reason"])).is_ok() { am += 1; }
        }
        for r in plan["retire_dup_rules"].as_array().into_iter().flatten().filter(|r| r["confidence"].as_f64().unwrap_or(0.0) >= 0.85) {
            let (id, sup) = (r["id"].as_i64().unwrap_or(0), r["superseded_by"].as_i64().unwrap_or(0));
            if id > 0 && id != sup && hive.db.get("select 1 from rules where id=? and active=1", args!(id)).is_some() {
                hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), sup, id));
                rr += 1;
            }
        }
        for d in plan["decisions"].as_array().into_iter().flatten() { if upsert_decision(hive, d) { dc += 1; } }
        for a in plan["advisories"].as_array().into_iter().flatten() {
            let (tid, txt) = (a["task_id"].as_i64().unwrap_or(0), s(&a["text"]));
            if tid > 0 && !txt.trim().is_empty() && hive.message_task(tid, 0, &format!("Ambient Manager advisory: {}", short(txt.trim(), 280)), "hive-manager").is_ok() { ad += 1; }
        }
        out["archived_memories"] = json!(am); out["retired_rules"] = json!(rr); out["decisions_created"] = json!(dc); out["advisories_sent"] = json!(ad);
    }
    hive.db.run("update objects set status='done', updated=? where kind='hive_event' and status='open'", args!(now()));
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
        other => Err(format!("Unknown kind '{other}' (use rule|memory).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn ambient_manager_hygiene_decision_resolution_and_undo_preserve_raw_notes() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let note = ops::put_object(&hive, &json!({"kind":"note","title":"raw thought","data":{"text":"my raw idea"}})).unwrap();
        let r1 = ops::add_rule(&hive, "Use port 8080 for dev panel", "q", "folder:/tmp/p").unwrap();
        let r2 = hive.db.run("insert into rules(text,quote,scope,at) values('Use port 8080 for dev panel','q','folder:/tmp/p',1)", &[]);
        emit_event(&hive, "rule_added", "folder:/tmp/p", r2, "Added duplicate rule");
        assert_eq!(run_hygiene(&hive)["rules"]["deduped"].as_u64(), Some(1));
        assert!(hive.db.get("select id from objects where id=? and kind='note' and status='open'", args!(note["id"].as_i64().unwrap())).is_some());
        let r3 = ops::add_rule(&hive, "Serve dev panel on port 9000", "q", "folder:/tmp/p").unwrap();
        assert!(upsert_decision(&hive, &json!({"scope":"folder:/tmp/p","title":"Conflicting dev panel port","summary":"R2 vs R3","item_a_id":r1,"item_b_id":r3,"item_type":"rule","recommendation":"keep_newer","urgent":false})));
        let rep = health_report(&hive);
        assert_eq!(rep["open_decisions"].as_array().unwrap().len(), 1);
        assert!(!rep["research_backing"].as_array().unwrap().is_empty());
        let did = rep["open_decisions"][0]["id"].as_i64().unwrap();
        assert_eq!(resolve_decision(&hive, did, "keep_newer").unwrap()["archived"]["id"].as_i64(), Some(r1.min(r3)));
        assert_eq!(hive.db.get("select active from rules where id=?", args!(r1.min(r3))).unwrap()["active"], 0);
        restore_item(&hive, "rule", r1.min(r3)).unwrap();
        assert_eq!(hive.db.get("select active from rules where id=?", args!(r1.min(r3))).unwrap()["active"], 1);
    }
}
