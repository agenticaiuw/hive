//! Structured objects wrappers, owner feedback reporting, and peer state export/import sync.

use super::rules_memory::{add_rule, set_rule_meta};
use crate::db::rules_ops::is_duplicate_rule;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub fn put_object(hive: &Hive, b: &Value) -> Result<Value, String> { crate::db::objects::put_object_db(&hive.db, b) }
pub fn update_object(hive: &Hive, id: i64, b: &Value) -> Result<Value, String> { crate::db::objects::update_object_db(&hive.db, id, b) }

pub fn upsert_connector_gap_notice(hive: &Hive, connector: &str, gap_kind: &str, title: &str, summary: &str, action_hint: &str) -> Result<Value, String> {
    crate::memory::upsert_connector_gap_notice_db(&hive.db, connector, gap_kind, title, summary, action_hint)
}

pub(in crate::hive) fn save_object(hive: &Hive, existing_id: Option<i64>, b: &Value, trusted: bool, fixed_updated: Option<i64>) -> Result<Value, String> {
    crate::db::objects::save_object_db(&hive.db, existing_id, b, trusted, fixed_updated)
}

pub fn delete_object(hive: &Hive, id: i64) -> Result<(), String> { crate::db::objects::delete_object_db(&hive.db, id) }
pub fn list_objects(hive: &Hive, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> { crate::db::objects::list_objects_db(&hive.db, kind, scope, status, query, limit) }
pub fn object_kinds_summary(hive: &Hive) -> Vec<Value> { crate::db::objects::object_kinds_summary_db(&hive.db) }

pub fn report_feedback(hive: &Hive, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
    crate::db::ops::report_feedback_db(&hive.db, &hive.version, category, summary, detail, component)
}

pub fn sync_peer_export(hive: &Hive, since: i64) -> Value {
    let rules = hive.db.all("select text, quote, scope, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, at from rules where active=1 and at>=? order by id", args!(since));
    let memory = hive.db.all("select tier, key, title, value, meta, updated from memory where updated>=? order by id", args!(since));
    let objects = hive.db.all("select kind, scope, status, title, when_json, check_cmd, data_json, updated from objects where updated>=? and kind in ('note','feature_map','nudge','life_pulse','calendar_sync','approval_allow') order by id", args!(since));
    json!({"ok": true, "at": now(), "rules": rules, "memory": memory, "objects": objects})
}

pub fn sync_peer_import(hive: &Hive, body: &Value) -> Value {
    let (mut added_rules, mut added_mem, mut added_obj) = (0usize, 0usize, 0usize);
    for r in body["rules"].as_array().into_iter().flatten() {
        let (txt, sc) = (s(&r["text"]), s(&r["scope"]));
        let qt = { let q = s(&r["quote"]); if q.is_empty() { txt.clone() } else { q } };
        let dup = hive.db.all("select text from rules where active=1 and lower(scope)=lower(?)", args!(sc.clone())).iter().any(|ex| is_duplicate_rule(&s(&ex["text"]), &txt));
        if !dup && !txt.trim().is_empty() {
            if let Ok(rid) = add_rule(hive, &txt, &qt, &sc) {
                set_rule_meta(hive, rid, &s(&r["check_cmd"]), &serde_json::from_str::<Value>(&s(&r["when_json"])).unwrap_or(Value::Null));
                if let Some(at) = r["at"].as_i64().filter(|&x| x > 0) { hive.db.run("update rules set at=? where id=?", args!(at, rid)); }
                added_rules += 1;
            }
        }
    }
    for m in body["memory"].as_array().into_iter().flatten() {
        if crate::memory::import_peer_row(&hive.db, m).is_ok_and(|changed| changed) { added_mem += 1; }
    }
    for o in body["objects"].as_array().into_iter().flatten() {
        let (k, t) = (s(&o["kind"]), s(&o["title"]));
        if k.is_empty() || t.is_empty() { continue; }
        let (scope, remote_ts) = (crate::db::objects::clean_object_scope(&s(&o["scope"])), o["updated"].as_i64().unwrap_or(0).max(0));
        let existing = hive.db.get("select id, updated from objects where kind=? and lower(scope)=lower(?) and title=? limit 1", args!(k.clone(), scope.clone(), t.clone()));
        if existing.as_ref().is_some_and(|ex| ex["updated"].as_i64().unwrap_or(0) >= remote_ts) { continue; }
        let payload = json!({"kind": k, "scope": scope, "status": s(&o["status"]), "title": t, "check_cmd": s(&o["check_cmd"]), "when": serde_json::from_str::<Value>(&s(&o["when_json"])).unwrap_or(Value::Null), "data": serde_json::from_str::<Value>(&s(&o["data_json"])).unwrap_or(json!({}))});
        if save_object(hive, existing.and_then(|ex| ex["id"].as_i64()), &payload, true, Some(remote_ts)).is_ok() { added_obj += 1; }
    }
    if added_rules + added_mem + added_obj > 0 { hive.bump(); }
    json!({"ok": true, "added_rules": added_rules, "added_memory": added_mem, "added_objects": added_obj})
}
