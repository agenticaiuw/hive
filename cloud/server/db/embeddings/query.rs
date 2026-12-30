use super::{active_embedder_info, default_min_sim, search_embeddings};
use crate::db::Db;
use hive_protocol::embeddings::{strip_details_and_distill, ALL_ENTITY_KINDS};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

/// Returns selective embedding index observability stats without blocking `/health`.
pub fn embedding_stats(db: &Db) -> Value {
    let (backend, model_id, dims) = active_embedder_info(db);
    let mut counts_by_kind = serde_json::Map::new();
    for &k in ALL_ENTITY_KINDS {
        counts_by_kind.insert(k.to_string(), json!(0));
    }
    let mut total = 0i64;
    let mut bytes = 0i64;
    for r in db.all(
        "select entity_kind, count(*) as n, coalesce(sum(length(vec_blob)),0) as b from semantic_embeddings group by entity_kind",
        &[],
    ) {
        let k = s(&r["entity_kind"]);
        let n = r["n"].as_i64().unwrap_or(0);
        let b = r["b"].as_i64().unwrap_or(0);
        if !k.is_empty() {
            counts_by_kind.insert(k, json!(n));
        }
        total += n;
        bytes += b;
    }
    json!({
        "backend": backend,
        "model_id": model_id,
        "dims": dims,
        "total": total,
        "bytes": bytes,
        "counts_by_kind": Value::Object(counts_by_kind),
        "last_backfill_ms": db.embeddings.last_backfill_ms.load(Ordering::Relaxed),
        "last_backfill_at": db.embeddings.last_backfill_at.load(Ordering::Relaxed),
        "backfill_running": db.embeddings.backfill_running.load(Ordering::Relaxed),
    })
}

/// Read-only hybrid search summary for `/api/embeddings/search`.
pub fn search_api(db: &Db, query: &str, kind: &str, project: &str, limit: usize) -> Value {
    let kinds: Vec<&str> = if kind.trim().is_empty() {
        vec![]
    } else {
        ALL_ENTITY_KINDS
            .iter()
            .copied()
            .filter(|&k| k.eq_ignore_ascii_case(kind.trim()))
            .collect()
    };
    let min_sim = default_min_sim(db);
    let hits = search_embeddings(db, query, &kinds, project, true, limit.clamp(1, 50), min_sim);
    let items: Vec<Value> = hits
        .into_iter()
        .map(|h| {
            let preview = resolve_entity_preview(db, &h.entity_kind, &h.entity_id);
            json!({
                "entity_kind": h.entity_kind,
                "entity_id": h.entity_id,
                "project": h.project,
                "score": ((h.score as f64) * 10000.0).round() / 10000.0,
                "updated_at": h.updated_at,
                "preview": preview,
            })
        })
        .collect();
    let (backend, model_id, dims) = active_embedder_info(db);
    json!({
        "query": query,
        "backend": backend,
        "model_id": model_id,
        "dims": dims,
        "count": items.len(),
        "results": items,
    })
}

fn resolve_entity_preview(db: &Db, kind: &str, entity_id: &str) -> String {
    if let Some(id_s) = entity_id.strip_prefix("req:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select text from requests where id=?", args!(id))
                .map(|r| short(&s(&r["text"]), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("owner_log:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select text from log where id=?", args!(id))
                .map(|r| short(&s(&r["text"]), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) =
        entity_id.strip_prefix("task_quote:").or_else(|| entity_id.strip_prefix("task:"))
    {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select title, coalesce(outcome,'') as outcome from tasks where id=?", args!(id))
                .map(|r| {
                    short(
                        &format!(
                            "{} — {}",
                            s(&r["title"]),
                            strip_details_and_distill(&s(&r["outcome"]), 120)
                        ),
                        200,
                    )
                })
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("obj:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select title, kind from objects where id=?", args!(id))
                .map(|r| short(&format!("[{}] {}", s(&r["kind"]), s(&r["title"])), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("mem:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select tier, key, title, value from memory where id=?", args!(id))
                .map(|r| {
                    short(&format!("[{}] {} {}", s(&r["tier"]), s(&r["key"]), s(&r["value"])), 180)
                })
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("rule:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db
                .get("select text, scope from rules where id=?", args!(id))
                .map(|r| short(&format!("[{}] {}", s(&r["scope"]), s(&r["text"])), 180))
                .unwrap_or_default();
        }
    }
    format!("{kind}:{entity_id}")
}
