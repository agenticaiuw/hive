//! Selective SQLite hybrid vector store, lazy local ONNX MiniLM-L6-v2 embedder (zero new Cargo deps),
//! pure-Rust deterministic semantic-lexical fallback, incremental write hooks, and throttled backfill.

use crate::db::Db;
#[cfg(test)]
use crate::db::now;
#[cfg(unix)]
use hive_protocol::embeddings::l2_normalize;
#[cfg(test)]
use hive_protocol::embeddings::{
    ALL_ENTITY_KINDS, ENTITY_BUG_CLASS, ENTITY_MEMORY, ENTITY_OWNER_PROMPT, ENTITY_RULE,
    ENTITY_TASK_SUMMARY,
};
use hive_protocol::embeddings::{Embedder, LexicalSemanticEmbedder, LEXSEM_DIMS, LEXSEM_MODEL_ID};
use hive_protocol::str_val as s;
#[cfg(test)]
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64};
use std::sync::{Arc, OnceLock, RwLock};
#[cfg(test)]
use std::time::Instant;

mod backfill;
mod backfill_collect;
mod corpus;
mod ops;
mod query;

pub use backfill::backfill_selective_corpus;
pub use corpus::{
    index_memory_row, index_object_row, index_owner_log, index_owner_request, index_rule_row,
    index_task_summary,
};
pub use ops::{
    default_min_sim, delete_embedding, search_embeddings, text_similarity, upsert_embedding,
};
pub use query::{embedding_stats, search_api};

pub const MINILM_MODEL_ID: &str = "all-minilm-l6-v2-q8";
pub const MINILM_DIMS: usize = 384;

#[derive(Debug, Clone)]
pub struct CachedVector {
    pub entity_kind: String,
    pub entity_id: String,
    pub project: String,
    pub content_hash: String,
    pub model_id: String,
    pub scale: f32,
    pub bytes: Vec<u8>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct EmbeddingHit {
    pub entity_kind: String,
    pub entity_id: String,
    pub project: String,
    pub score: f32,
    pub updated_at: i64,
}

pub(crate) struct EmbeddingState {
    pub(super) state_dir: PathBuf,
    embedder: OnceLock<Arc<dyn Embedder>>,
    pub(super) cache: RwLock<Option<Vec<CachedVector>>>,
    pub(super) last_backfill_ms: AtomicI64,
    pub(super) last_backfill_at: AtomicI64,
    pub(super) backfill_running: AtomicBool,
}

impl EmbeddingState {
    pub(crate) fn new(db_path: &str) -> Self {
        let state_dir = if db_path.is_empty() || db_path == ":memory:" {
            PathBuf::new()
        } else {
            Path::new(db_path).parent().map(Path::to_path_buf).unwrap_or_default()
        };
        Self {
            state_dir,
            embedder: OnceLock::new(),
            cache: RwLock::new(None),
            last_backfill_ms: AtomicI64::new(0),
            last_backfill_at: AtomicI64::new(0),
            backfill_running: AtomicBool::new(false),
        }
    }

    pub(crate) fn embedder(&self) -> Arc<dyn Embedder> {
        self.embedder.get_or_init(|| select_embedder(&self.state_dir)).clone()
    }

    pub(crate) fn initialized_embedder(&self) -> Option<Arc<dyn Embedder>> {
        self.embedder.get().cloned()
    }

    #[cfg(test)]
    pub(crate) fn set_custom_embedder(&self, emb: Arc<dyn Embedder>) {
        let _ = self.embedder.set(emb);
        if let Ok(mut g) = self.cache.write() {
            *g = None;
        }
    }
}

fn select_embedder(state_dir: &Path) -> Arc<dyn Embedder> {
    let forced = std::env::var("HIVE_EMBEDDER").unwrap_or_default().trim().to_ascii_lowercase();
    if forced == "lexical" || forced == "fallback" || cfg!(test) {
        return Arc::new(LexicalSemanticEmbedder);
    }
    #[cfg(unix)]
    {
        if let Some(onnx) = onnx_runtime::OnnxMiniLmEmbedder::try_discover(state_dir) {
            return Arc::new(onnx);
        }
    }
    let _ = state_dir;
    Arc::new(LexicalSemanticEmbedder)
}

pub fn active_embedder_info(db: &Db) -> (&'static str, String, usize) {
    if let Some(emb) = db.embeddings.initialized_embedder() {
        let backend =
            if emb.backend_name() == "onnx-minilm" { "onnx-minilm" } else { "lexical-semantic" };
        return (backend, emb.model_id().to_string(), emb.dims());
    }
    // Without forcing lazy model initialization (keeps `/health` <1ms right after startup),
    // report persisted model metadata if present, else probe file presence cheaply.
    if let Some(row) = db
        .get("select model_id, dims from semantic_embeddings order by updated_at desc limit 1", &[])
    {
        let mid = s(&row["model_id"]);
        let dims = row["dims"].as_i64().unwrap_or(LEXSEM_DIMS as i64) as usize;
        if !mid.is_empty() {
            let backend = if mid == MINILM_MODEL_ID { "onnx-minilm" } else { "lexical-semantic" };
            return (backend, mid, dims);
        }
    }
    #[cfg(unix)]
    if !cfg!(test)
        && std::env::var("HIVE_EMBEDDER").unwrap_or_default().trim() != "lexical"
        && onnx_runtime::has_onnx_model_and_lib(&db.embeddings.state_dir)
    {
        return ("onnx-minilm", MINILM_MODEL_ID.to_string(), MINILM_DIMS);
    }
    ("lexical-semantic", LEXSEM_MODEL_ID.to_string(), LEXSEM_DIMS)
}

/// Ensures the in-memory vector cache is hydrated from `semantic_embeddings`.
pub(super) fn ensure_cache_loaded(db: &Db) {
    if db.embeddings.cache.read().ok().is_some_and(|g| g.is_some()) {
        return;
    }
    let rows = db.load_all_embedding_rows();
    if let Ok(mut g) = db.embeddings.cache.write() {
        if g.is_none() {
            *g = Some(rows);
        }
    }
}

pub fn invalidate_cache(db: &Db) {
    if let Ok(mut g) = db.embeddings.cache.write() {
        *g = None;
    }
}

/// Returns pre-computed quantized `(scale, bytes)` vectors for one entity kind & model
/// directly from the in-memory `semantic_embeddings` cache (zero ONNX inference).
pub fn cached_entity_vectors(
    db: &Db,
    entity_kind: &str,
    model_id: &str,
) -> HashMap<String, (f32, Vec<u8>)> {
    if entity_kind.is_empty() || model_id.is_empty() {
        return HashMap::new();
    }
    ensure_cache_loaded(db);
    let Ok(guard) = db.embeddings.cache.read() else { return HashMap::new() };
    guard
        .as_ref()
        .map(|rows| {
            rows.iter()
                .filter(|r| {
                    r.entity_kind == entity_kind && r.model_id == model_id && !r.bytes.is_empty()
                })
                .map(|r| (r.entity_id.clone(), (r.scale, r.bytes.clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// Returns true if `text` is safe to embed (non-trivial and free of secrets/credentials).
pub fn is_safe_embeddable_text(label: &str, text: &str) -> bool {
    let t = text.trim();
    if t.chars().count() < 4 {
        return false;
    }
    !crate::memory::looks_like_secret(label, t)
}

#[cfg(unix)]
#[path = "embeddings_onnx.rs"]
pub(crate) mod onnx_runtime;

#[cfg(test)]
#[path = "embeddings_tests.rs"]
mod tests;
