use super::{
    active_embedder_info, ensure_cache_loaded, is_safe_embeddable_text, CachedVector,
    EmbeddingHit, MINILM_MODEL_ID,
};
use crate::db::{now, Db};
use hive_protocol::embeddings::{cosine_i8_unit, QuantizedVec, ALL_ENTITY_KINDS};
use hive_protocol::short;

/// Upserts an Int8-quantized embedding for one selective-corpus entity with `content_hash` dedup.
/// Returns `Ok(true)` if embedded & written, `Ok(false)` if unchanged or skipped (secret/empty).
pub fn upsert_embedding(
    db: &Db,
    entity_kind: &str,
    entity_id: &str,
    project: &str,
    text: &str,
) -> Result<bool, String> {
    if !ALL_ENTITY_KINDS.contains(&entity_kind) {
        return Err(format!("Refused unsupported embedding entity_kind `{entity_kind}`."));
    }
    let eid = entity_id.trim();
    if eid.is_empty() {
        return Ok(false);
    }
    let clean = short(text.trim(), 1200);
    if !is_safe_embeddable_text(eid, &clean) {
        delete_embedding(db, entity_kind, eid);
        return Ok(false);
    }
    let proj = project.trim().to_ascii_lowercase();
    let hash = hive_protocol::embeddings::content_hash_hex(&clean);
    let emb = db.embeddings.embedder();
    let model_id = emb.model_id();

    // Fast path: check in-memory cache (if hydrated) or SQLite hash to skip unchanged text.
    if let Ok(g) = db.embeddings.cache.read() {
        if let Some(vec) = g.as_ref() {
            if vec.iter().any(|r| {
                r.entity_kind == entity_kind
                    && r.entity_id == eid
                    && r.content_hash == hash
                    && r.model_id == model_id
                    && r.project == proj
            }) {
                return Ok(false);
            }
        }
    }
    if let Some((ex_hash, ex_model, ex_proj)) = db.embedding_row_meta(entity_kind, eid) {
        if ex_hash == hash && ex_model == model_id && ex_proj == proj {
            return Ok(false);
        }
    }

    let q: QuantizedVec = emb.embed_quantized(&clean);
    if q.bytes.is_empty() {
        return Ok(false);
    }
    let ts = now();
    db.upsert_embedding_row(
        entity_kind,
        eid,
        &proj,
        &hash,
        model_id,
        q.dims as i64,
        q.scale as f64,
        &q.bytes,
        ts,
    );
    if let Ok(mut g) = db.embeddings.cache.write() {
        if let Some(vec) = g.as_mut() {
            let item = CachedVector {
                entity_kind: entity_kind.to_string(),
                entity_id: eid.to_string(),
                project: proj,
                content_hash: hash,
                model_id: model_id.to_string(),
                scale: q.scale,
                bytes: q.bytes,
                updated_at: ts,
            };
            if let Some(slot) =
                vec.iter_mut().find(|r| r.entity_kind == entity_kind && r.entity_id == eid)
            {
                *slot = item;
            } else {
                vec.push(item);
            }
        }
    }
    Ok(true)
}

pub fn delete_embedding(db: &Db, entity_kind: &str, entity_id: &str) {
    let eid = entity_id.trim();
    if eid.is_empty() {
        return;
    }
    db.delete_embedding_row(entity_kind, eid);
    if let Ok(mut g) = db.embeddings.cache.write() {
        if let Some(vec) = g.as_mut() {
            vec.retain(|r| !(r.entity_kind == entity_kind && r.entity_id == eid));
        }
    }
}

/// Fast Int8 cosine vector search with hard structural filters (`kinds`, `project`).
/// When `include_global` is true and `project` is non-empty, both project-scoped and global (`project == ""`)
/// vectors are eligible; when false, only exact project matches are returned.
pub fn search_embeddings(
    db: &Db,
    query: &str,
    kinds: &[&str],
    project: &str,
    include_global: bool,
    limit: usize,
    min_sim: f32,
) -> Vec<EmbeddingHit> {
    let q_clean = query.trim();
    if q_clean.is_empty() || limit == 0 {
        return vec![];
    }
    let emb = db.embeddings.embedder();
    let model_id = emb.model_id();
    let qv = emb.embed_quantized(q_clean);
    if qv.bytes.is_empty() {
        return vec![];
    }
    ensure_cache_loaded(db);
    let proj_low = project.trim().to_ascii_lowercase();
    let Ok(guard) = db.embeddings.cache.read() else { return vec![] };
    let Some(rows) = guard.as_ref() else { return vec![] };
    let mut hits: Vec<EmbeddingHit> = Vec::new();
    for r in rows.iter() {
        if r.model_id != model_id || r.bytes.len() != qv.bytes.len() {
            continue;
        }
        if !kinds.is_empty() && !kinds.iter().any(|&k| k == r.entity_kind) {
            continue;
        }
        if !proj_low.is_empty() {
            let matches_proj = r.project.eq_ignore_ascii_case(&proj_low);
            let matches_glob = include_global && r.project.is_empty();
            if !matches_proj && !matches_glob {
                continue;
            }
        }
        let sim = cosine_i8_unit(&qv.bytes, qv.scale, &r.bytes, r.scale);
        if sim >= min_sim {
            hits.push(EmbeddingHit {
                entity_kind: r.entity_kind.clone(),
                entity_id: r.entity_id.clone(),
                project: r.project.clone(),
                score: sim,
                updated_at: r.updated_at,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    hits.truncate(limit);
    hits
}

/// Pairwise semantic cosine similarity between two texts using the DB's active embedder.
pub fn text_similarity(db: &Db, a: &str, b: &str) -> f32 {
    if a.trim().is_empty() || b.trim().is_empty() {
        return 0.0;
    }
    let emb = db.embeddings.embedder();
    let qa = emb.embed_quantized(a);
    let qb = emb.embed_quantized(b);
    cosine_i8_unit(&qa.bytes, qa.scale, &qb.bytes, qb.scale)
}

/// Suggested default cosine threshold calibrated to the active embedder backend.
pub fn default_min_sim(db: &Db) -> f32 {
    let (_, mid, _) = active_embedder_info(db);
    if mid == MINILM_MODEL_ID {
        0.22
    } else {
        0.24
    }
}
