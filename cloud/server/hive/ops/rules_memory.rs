//! Rules CRUD/telemetry wrappers, Meta-extension page code, and workspace-scoped memory search.

use super::sessions::resolve_active_session_task;
use crate::db::ops::Actor;
use crate::db::rules_ops::RuleRationale;
use crate::{args, db::now, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub fn override_rule(hive: &Hive, id: i64) -> Result<Value, String> { crate::db::rules_ops::override_rule(&hive.db, id) }
pub fn rules_for(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> Vec<Value> { crate::db::rules_ops::rules_for(&hive.db, nodes, site, app, folder, project) }
pub(crate) fn validate_scope(hive: &Hive, scope: &str) -> Result<String, String> { crate::db::rules_ops::validate_scope(&hive.db, hive.repo.as_deref(), scope) }
pub fn add_rule(hive: &Hive, text: &str, quote: &str, scope: &str) -> Result<i64, String> { crate::db::rules_ops::add_rule(&hive.db, hive.repo.as_deref(), text, quote, scope) }
pub fn add_rule_in_folder(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64) -> Result<(i64, String, Option<String>), String> { crate::db::rules_ops::add_rule_in_folder(&hive.db, hive.repo.as_deref(), text, quote, scope, folder, owner_confirmed_global, replaces) }

#[allow(clippy::too_many_arguments)]
pub fn add_rule_in_folder_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64, meta: RuleRationale<'_>) -> Result<(i64, String, Option<String>), String> {
    crate::db::rules_ops::add_rule_in_folder_with_rationale(&hive.db, hive.repo.as_deref(), text, quote, scope, folder, owner_confirmed_global, replaces, meta)
}

pub fn add_rule_replacing(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64) -> Result<i64, String> { crate::db::rules_ops::add_rule_replacing(&hive.db, hive.repo.as_deref(), text, quote, scope, replaces) }
pub fn add_rule_replacing_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64, meta: RuleRationale<'_>) -> Result<i64, String> { crate::db::rules_ops::add_rule_replacing_with_rationale(&hive.db, hive.repo.as_deref(), text, quote, scope, replaces, meta) }
pub fn update_rule(hive: &Hive, actor: Actor, id: i64, text: Option<&str>, scope: Option<&str>) -> Result<Value, String> { crate::db::rules_ops::update_rule(&hive.db, hive.repo.as_deref(), actor, id, text, scope) }
pub fn set_rule_meta(hive: &Hive, id: i64, check_cmd: &str, when: &Value) { crate::db::rules_ops::set_rule_meta(&hive.db, id, check_cmd, when) }
pub fn record_rule_exposures(hive: &Hive, ids: &[i64]) { crate::db::rules_ops::record_rule_exposures(&hive.db, ids) }
pub fn record_rule_acks(hive: &Hive, ids: &[i64], passed: bool) { crate::db::rules_ops::record_rule_acks(&hive.db, ids, passed) }
pub fn record_rule_telemetry(hive: &Hive, ids: &[i64], passed: bool) { crate::db::rules_ops::record_rule_telemetry(&hive.db, ids, passed) }

#[allow(clippy::too_many_arguments)]
pub fn record_telemetry_event(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, kind: &str, rule_ids: &[i64], memory_ids: &[i64], note: &str) {
    crate::db::rules_ops::record_telemetry_event(&hive.db, task_id, agent_id, trigger, kind, rule_ids, memory_ids, note)
}

pub fn record_context_inject(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, rule_ids: &[i64], note: &str) { crate::db::rules_ops::record_context_inject(&hive.db, task_id, agent_id, trigger, rule_ids, note) }
pub fn telemetry_usage(hive: &Hive, kind: &str, id: i64) -> Value { crate::db::rules_ops::telemetry_usage(&hive.db, kind, id) }

pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can delete rules.".into()); }
    hive.db.run("update rules set active=0, archived_at=case when coalesce(archived_at,0)=0 then ? else archived_at end where id=?", args!(now(), id));
    crate::hive::manager::prune_stale_decisions(hive);
    hive.bump();
    Ok(())
}

pub fn set_page_code(hive: &Hive, rule: i64, css: &str, js: &str) -> Result<String, String> {
    hive.db.get("select id from rules where id=? and active=1 and scope like 'site:%'", args!(rule)).ok_or("give the id of an active site rule (R12 is 12)")?;
    hive.db.run("update rules set code=? where id=?", args!(json!({"css":css,"js":js}).to_string(), rule));
    hive.bump();
    Ok("Saved Meta-extension: browsers apply it on that site's next page load.".into())
}

fn is_coding_workspace_memory_query(hive: &Hive, a: &Value) -> bool {
    if a["include_personal"] == true { return false; }
    let kind = { let k = s(&a["kind"]); if !k.trim().is_empty() { k } else { s(&a["tier"]) } }.trim().to_ascii_lowercase();
    if matches!(kind.as_str(), "contact" | "action_default" | "life_goal" | "opportunity") { return false; }
    if matches!(s(&a["mode"]).trim().to_ascii_lowercase().as_str(), "workspace" | "coding") { return true; }
    let named = |v: &str| { let t = v.trim(); !t.is_empty() && !matches!(t.to_ascii_lowercase().as_str(), "personal" | "life" | "general" | "_general" | "scratch") };
    if named(&s(&a["project"])) || (!s(&a["folder"]).trim().is_empty() && !hive_protocol::is_ephemeral_workspace_dir(&s(&a["folder"]))) { return true; }
    let tid = a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0).max(resolve_active_session_task(hive, &s(&a["_origin_session"])).map(|(t, _)| t).unwrap_or(0));
    tid > 0 && hive.db.get("select coalesce(t.project,'') as p, coalesce(json_extract(r.context,'$.folder'),'') as f from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(tid)).is_some_and(|r| named(&s(&r["p"])) || (!s(&r["f"]).trim().is_empty() && !hive_protocol::is_ephemeral_workspace_dir(&s(&r["f"]))))
}

fn is_personal_memory_hit(item: &Value) -> bool {
    let tier = s(&item["tier"]).trim().to_ascii_lowercase();
    if matches!(tier.as_str(), "contact" | "life_goal" | "opportunity" | "action_default") { return true; }
    if tier == "playbook" { return false; }
    let (cat, key) = (s(&item["category"]).trim().to_ascii_lowercase(), s(&item["key"]).trim().to_ascii_lowercase());
    ["personal", "health", "medical", "family", "relationship", "dining", "food", "travel", "finance", "banking", "lifestyle", "shopping", "media", "hobb", "social", "people", "home", "fitness", "calendar", "life", "obligation", "commitment", "habit"].iter().any(|p| cat.contains(p))
        || ["personal_", "family_", "dining_", "travel_", "health_", "finance_", "home_address", "birthday", "favorite_restaurant", "allergy"].iter().any(|p| key.starts_with(p))
}

pub fn memory(hive: &Hive, a: &Value) -> Result<Value, String> {
    let act = s(&a["action"]);
    let mut res = crate::memory::exec(&hive.db, a)?;
    if matches!(act.trim().to_ascii_lowercase().as_str(), "" | "search") && !s(&a["query"]).trim().is_empty() && is_coding_workspace_memory_query(hive, a) {
        if let Some(arr) = res["results"].as_array_mut() { arr.retain(|item| !is_personal_memory_hit(item)); }
    }
    if act.trim() == "ack" && res["acknowledged"].as_u64().unwrap_or(0) > 0 {
        let mut mids: Vec<i64> = a["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if let Some(id) = a["id"].as_i64().filter(|&i| i > 0 && !mids.contains(&i)) { mids.push(id); }
        let (mut tid, mut aid) = (a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0), 0i64);
        if tid > 0 { aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0); }
        else if let Some((rt, ra)) = resolve_active_session_task(hive, &s(&a["_origin_session"])) { tid = rt; aid = ra; }
        let kind = if a["helpful"].as_bool().unwrap_or(true) { "ack" } else { "fail" };
        record_telemetry_event(hive, tid, aid, "memory_ack", kind, &[], &mids, &s(&a["note"]));
    }
    if matches!(act.trim(), "save_profile" | "save_contact" | "save_playbook" | "report_playbook" | "delete" | "ack") { hive.bump(); }
    Ok(res)
}
