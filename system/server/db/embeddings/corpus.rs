//! Selective corpus incremental upsert hooks.

use super::{delete_embedding, upsert_embedding};
use crate::db::Db;
use hive_protocol::embeddings::{
    strip_details_and_distill, ENTITY_BUG_CLASS, ENTITY_MEMORY, ENTITY_OWNER_PROMPT, ENTITY_RULE,
    ENTITY_TASK_SUMMARY,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub(super) fn project_from_scope(scope: &str) -> String {
    let sc = scope.trim();
    if let Some(p) = sc.strip_prefix("project:") {
        return p.trim().to_ascii_lowercase();
    }
    if let Some(f) = sc.strip_prefix("folder:") {
        return hive_protocol::infer_project(f).to_ascii_lowercase();
    }
    String::new()
}

pub fn index_memory_row(db: &Db, row: &Value) {
    let id = row["id"].as_i64().unwrap_or(0);
    if id <= 0 {
        return;
    }
    let eid = format!("mem:{id}");
    let archived = row["archived_at"].as_i64().unwrap_or(0) > 0;
    let tier = s(&row["tier"]);
    let key = s(&row["key"]);
    let fails = row["fails"].as_i64().unwrap_or(0);
    let meta: Value = serde_json::from_str(&s(&row["meta"])).unwrap_or_else(|_| json!({}));
    if archived
        || (tier == "profile" && key == "chat.selection")
        || (tier == "playbook" && fails >= crate::memory::STALE_FAILS)
        || meta["hidden"] == true
        || meta["_hidden"] == true
    {
        delete_embedding(db, ENTITY_MEMORY, &eid);
        return;
    }
    let text = match tier.as_str() {
        "contact" => format!(
            "contact {} {} {} {} {}",
            key,
            s(&row["title"]),
            s(&meta["org"]),
            s(&meta["email"]),
            s(&row["value"])
        ),
        "playbook" => format!(
            "playbook {} {} {} {}",
            key,
            s(&row["title"]),
            s(&row["value"]),
            s(&meta["selectors"])
        ),
        _ => format!(
            "{} {} {} {}",
            s(&meta["category"]),
            key,
            s(&row["title"]),
            s(&row["value"])
        ),
    };
    let _ = upsert_embedding(db, ENTITY_MEMORY, &eid, "", &text);
}

pub fn index_object_row(db: &Db, row: &Value) {
    let id = row["id"].as_i64().unwrap_or(0);
    if id <= 0 {
        return;
    }
    let kind = s(&row["kind"]);
    let status = s(&row["status"]).to_ascii_lowercase();
    let scope = s(&row["scope"]);
    let title = s(&row["title"]);
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let eid = format!("obj:{id}");

    if kind == "bug_class" {
        if matches!(status.as_str(), "deleted" | "archived") {
            delete_embedding(db, ENTITY_BUG_CLASS, &eid);
            return;
        }
        let proj = {
            let p = project_from_scope(&scope);
            if !p.is_empty() { p } else { s(&data["origin_project"]).trim().to_ascii_lowercase() }
        };
        let layers = data["stack_layers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!(
            "{title}. {} {} {} {} {layers}",
            s(&data["invariant"]),
            s(&data["category"]),
            s(&data["upstream_source"]),
            s(&data["prevention_guard"])
        );
        let _ = upsert_embedding(db, ENTITY_BUG_CLASS, &eid, &proj, &text);
        return;
    }

    const MEMORY_OBJECT_KINDS: &[&str] = &[
        "action_default",
        "life_goal",
        "knowledge_node",
        "opportunity",
        "note",
        "project_lineage",
        "life_signal",
    ];
    if !MEMORY_OBJECT_KINDS.contains(&kind.as_str()) {
        return;
    }
    if matches!(status.as_str(), "deleted" | "archived" | "done" | "dismissed") {
        delete_embedding(db, ENTITY_MEMORY, &eid);
        return;
    }
    let proj = project_from_scope(&scope);
    let summary = crate::memory::action_default_summary(&data);
    let extra = [
        s(&data["rationale"]),
        s(&data["signal"]),
        s(&data["text"]),
        s(&data["body"]),
        s(&data["surface"]),
        s(&data["upstream_generator"]),
    ]
    .into_iter()
    .filter(|x| !x.trim().is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    let text = format!("{kind} {scope} {title}. {summary} {extra}");
    let _ = upsert_embedding(db, ENTITY_MEMORY, &eid, &proj, &text);
}

pub fn index_rule_row(db: &Db, row: &Value) {
    let id = row["id"].as_i64().unwrap_or(0);
    if id <= 0 {
        return;
    }
    let eid = format!("rule:{id}");
    let active = row["active"].as_i64().unwrap_or(0) == 1;
    let archived = row["archived_at"].as_i64().unwrap_or(0) > 0;
    if !active && !archived {
        delete_embedding(db, ENTITY_RULE, &eid);
        return;
    }
    let proj = project_from_scope(&s(&row["scope"]));
    let text = format!(
        "{}. {} {} {}",
        s(&row["text"]),
        s(&row["rationale"]),
        s(&row["failure_mode"]),
        short(&s(&row["quote"]), 200)
    );
    let _ = upsert_embedding(db, ENTITY_RULE, &eid, &proj, &text);
}

pub fn index_owner_request(db: &Db, id: i64, node: &str, project: &str, text: &str) {
    if id <= 0 {
        return;
    }
    let n = node.trim();
    if n.starts_with("worker:") || n.starts_with("monitor:") {
        return;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("imported session") {
        return;
    }
    let _ = upsert_embedding(db, ENTITY_OWNER_PROMPT, &format!("req:{id}"), project, trimmed);
}

pub fn index_owner_log(db: &Db, id: i64, project: &str, text: &str) {
    if id <= 0 {
        return;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("imported session") {
        return;
    }
    let _ = upsert_embedding(db, ENTITY_OWNER_PROMPT, &format!("owner_log:{id}"), project, trimmed);
}

pub fn index_task_summary(
    db: &Db,
    id: i64,
    project: &str,
    status: &str,
    title: &str,
    quote: &str,
    outcome: &str,
) {
    if id <= 0 {
        return;
    }
    let eid = format!("task:{id}");
    if status.eq_ignore_ascii_case("dropped")
        || quote.trim().eq_ignore_ascii_case("imported session")
        || title.trim().is_empty()
    {
        delete_embedding(db, ENTITY_TASK_SUMMARY, &eid);
        return;
    }
    let distilled_outcome = strip_details_and_distill(outcome, 320);
    let text = if distilled_outcome.is_empty() {
        short(title.trim(), 240)
    } else {
        format!("{}. {distilled_outcome}", short(title.trim(), 200))
    };
    let _ = upsert_embedding(db, ENTITY_TASK_SUMMARY, &eid, project, &text);
}
