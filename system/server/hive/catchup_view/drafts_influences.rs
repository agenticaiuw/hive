//! Cloud-synced UI input drafts and normalized contrastive rule/memory influence capture.

use crate::{args, db::{now, Db}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_DRAFTS: usize = 64;
const MAX_DRAFT_CHARS: usize = 12_000;

/// Load all persisted unsent UI input drafts for the owner (`{ key: text }`).
pub fn get_drafts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else { return json!({}); };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data } else { json!({}) }
}

/// Load persisted unsent UI drafts together with per-key save and clear timestamps so clients never resurrect cleared drafts.
pub fn get_drafts_with_ts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else {
        return json!({"drafts": {}, "ts": {}, "cleared": {}});
    };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let drafts = if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data.clone() } else { json!({}) };
    let ts = if data["ts"].is_object() { data["ts"].clone() } else { json!({}) };
    let cleared = if data["cleared"].is_object() { data["cleared"].clone() } else { json!({}) };
    json!({"drafts": drafts, "ts": ts, "cleared": cleared})
}

/// Upsert or clear a single unsent UI input draft silently in SQLite (no `hive.bump()` so typing never flickers clients).
pub fn set_draft(hive: &Hive, raw_key: &str, raw_text: &str) -> Result<Value, String> {
    set_draft_at(hive, raw_key, raw_text, None)
}

/// Timestamp-aware draft upsert/clear so stale debounced writes arriving after a send can never resurrect cleared text.
pub fn set_draft_at(hive: &Hive, raw_key: &str, raw_text: &str, client_ts: Option<i64>) -> Result<Value, String> {
    let key = raw_key.trim();
    if key.is_empty() || key.chars().count() > 96 || key.chars().any(char::is_control) { return Err("Invalid draft key.".into()); }
    let text: String = raw_text.chars().take(MAX_DRAFT_CHARS).collect();
    let existing = hive.db.get("select id, data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]);
    let mut data = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({"drafts": {}, "ts": {}, "cleared": {}}));
    if !data["drafts"].is_object() { data["drafts"] = json!({}); }
    if !data["ts"].is_object() { data["ts"] = json!({}); }
    if !data["cleared"].is_object() { data["cleared"] = json!({}); }
    let mut drafts = data["drafts"].as_object().cloned().unwrap_or_default();
    let mut ts = data["ts"].as_object().cloned().unwrap_or_default();
    let mut cleared = data["cleared"].as_object().cloned().unwrap_or_default();
    let ts_now = now();
    let eff_ts = client_ts.filter(|&v| v > 0).unwrap_or(ts_now);
    if text.trim().is_empty() {
        let prev_saved = ts.get(key).and_then(Value::as_i64).unwrap_or(0);
        if let Some(ct) = client_ts.filter(|&v| v > 0) {
            if prev_saved > ct {
                return Ok(json!({"ok": true, "key": key, "saved": drafts.contains_key(key), "ignored_stale": true}));
            }
        }
        let mark = ts_now.max(eff_ts);
        drafts.remove(key);
        ts.remove(key);
        cleared.insert(key.into(), json!(mark));
        while cleared.len() > MAX_DRAFTS * 2 {
            let Some(oldest) = cleared.keys().filter(|k| k.as_str() != key).min_by_key(|k| cleared.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            cleared.remove(&oldest);
        }
    } else {
        let cleared_at = cleared.get(key).and_then(Value::as_i64).unwrap_or(0);
        let stale = if let Some(ct) = client_ts.filter(|&v| v > 0) {
            cleared_at > 0 && ct <= cleared_at
        } else {
            cleared_at > 0 && ts_now.saturating_sub(cleared_at) < 2_000
        };
        if stale {
            return Ok(json!({"ok": true, "key": key, "saved": false, "ignored_stale": true}));
        }
        drafts.insert(key.into(), json!(text));
        ts.insert(key.into(), json!(ts_now.max(eff_ts)));
        while drafts.len() > MAX_DRAFTS {
            let Some(oldest) = drafts.keys().filter(|k| k.as_str() != key).min_by_key(|k| ts.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            drafts.remove(&oldest);
            ts.remove(&oldest);
        }
    }
    data["drafts"] = Value::Object(drafts);
    data["ts"] = Value::Object(ts);
    data["cleared"] = Value::Object(cleared);
    let json_s = data.to_string();
    if let Some(eid) = existing.and_then(|r| r["id"].as_i64()) {
        hive.db.run("update objects set data_json=?, updated=? where id=?", args!(json_s, ts_now, eid));
    } else {
        hive.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('ui_drafts','owner','open','Unsent Input Drafts',?,?,?)", args!(json_s, ts_now, ts_now));
    }
    Ok(json!({"ok": true, "key": key, "saved": !text.trim().is_empty()}))
}

/// Immediately clear a server draft (used when a message/session/request is accepted so sent text can never come back).
pub fn clear_draft(hive: &Hive, key: &str) {
    let _ = set_draft_at(hive, key, "", None);
}

/// Normalize and persist contrastive behavioral-delta influences (`Would have -> Changed to`)
/// under a unified schema (`items` + `influences`) readable by Chat, Rules Usage Inspector, KB, and Catch-Up.
pub fn record_influences(hive: &Hive, agent: i64, tid: i64, trigger: &str, raw_infs: &[Value]) -> Value {
    let (mut normalized, mut rule_ids, mut memory_ids) = (Vec::new(), Vec::new(), Vec::new());
    for item in raw_infs {
        let Some(id) = item["id"].as_i64().filter(|&n| n > 0) else { continue };
        let is_mem = item["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory"));
        let (def, chg) = (item["default_action"].as_str().unwrap_or("").trim(), item["changed_to"].as_str().unwrap_or("").trim());
        if def.is_empty() && chg.is_empty() { continue; }
        let mut title = item["title"].as_str().unwrap_or("").trim().to_string();
        if title.is_empty() {
            title = if is_mem {
                hive.db.get("select key, title from memory where id=?", args!(id)).map(|r| { let k = s(&r["key"]); if k.is_empty() { s(&r["title"]) } else { k } }).unwrap_or_default()
            } else {
                hive.db.get("select text from rules where id=?", args!(id)).map(|r| short(&s(&r["text"]), 96)).unwrap_or_default()
            };
        }
        if is_mem { if !memory_ids.contains(&id) { memory_ids.push(id); } } else if !rule_ids.contains(&id) { rule_ids.push(id); }
        normalized.push(json!({"kind": if is_mem { "memory" } else { "rule" }, "id": id, "title": title, "default_action": short(def, 240), "changed_to": short(chg, 240)}));
    }
    if normalized.is_empty() { return json!({"recorded": 0, "rule_ids": [], "memory_ids": []}); }
    if !rule_ids.is_empty() { ops::record_rule_acks(hive, &rule_ids, true); }
    if !memory_ids.is_empty() { crate::memory::record_acks(&hive.db, &memory_ids, true); }
    let payload = json!({"kind":"ack","trigger":if trigger.trim().is_empty() { "end_task" } else { trigger.trim() },"rule_ids":rule_ids,"memory_ids":memory_ids,"items":normalized,"influences":normalized});
    hive.log(agent, tid, 0, "influence", &payload.to_string());
    json!({"recorded": normalized.len(), "rule_ids": rule_ids, "memory_ids": memory_ids})
}

/// Recent saved contrastive acknowledgments keyed by memory ID (deduplicated) for Knowledge Base detail views.
pub fn memory_influences_map(hive: &Hive) -> HashMap<i64, Vec<Value>> {
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut seen: HashMap<(i64, String, String), usize> = HashMap::new();
    for r in hive.db.all("select l.at, l.task_id, l.text, coalesce(t.title,'') as title from log l left join tasks t on t.id=l.task_id where l.who='influence' order by l.id desc limit 240", &[]) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let Some(items) = v["influences"].as_array().or_else(|| v["items"].as_array()) else { continue };
        let (at, tid, stitle) = (r["at"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), s(&r["title"]));
        for it in items {
            if !it["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory")) { continue; }
            let mid = it["id"].as_i64().unwrap_or(0);
            let (def, chg) = (s(&it["default_action"]), s(&it["changed_to"]));
            if mid <= 0 || (def.is_empty() && chg.is_empty()) { continue; }
            let k = (mid, def.to_ascii_lowercase(), chg.to_ascii_lowercase());
            let bucket = out.entry(mid).or_default();
            if let Some(&idx) = seen.get(&k) {
                let c = bucket[idx]["count"].as_i64().unwrap_or(1) + 1;
                bucket[idx]["count"] = json!(c);
            } else if bucket.len() < 5 {
                seen.insert(k, bucket.len());
                bucket.push(json!({"at": at, "task_id": tid, "session_title": stitle, "default_action": def, "changed_to": chg, "count": 1}));
            }
        }
    }
    out
}
