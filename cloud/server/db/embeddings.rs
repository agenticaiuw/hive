//! Selective SQLite hybrid vector store, lazy local ONNX MiniLM-L6-v2 embedder (zero new Cargo deps),
//! pure-Rust deterministic semantic-lexical fallback, incremental write hooks, and throttled backfill.

use crate::db::{now, Db};
use hive_protocol::embeddings::{
    content_hash_hex, cosine_i8_unit, l2_normalize, strip_details_and_distill, Embedder,
    LexicalSemanticEmbedder, QuantizedVec, ALL_ENTITY_KINDS, ENTITY_BUG_CLASS, ENTITY_MEMORY,
    ENTITY_OWNER_PROMPT, ENTITY_RULE, ENTITY_TASK_SUMMARY, LEXSEM_DIMS, LEXSEM_MODEL_ID,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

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
    state_dir: PathBuf,
    embedder: OnceLock<Arc<dyn Embedder>>,
    cache: RwLock<Option<Vec<CachedVector>>>,
    last_backfill_ms: AtomicI64,
    last_backfill_at: AtomicI64,
    backfill_running: AtomicBool,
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
        self.embedder
            .get_or_init(|| select_embedder(&self.state_dir))
            .clone()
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
        let backend = if emb.backend_name() == "onnx-minilm" { "onnx-minilm" } else { "lexical-semantic" };
        return (backend, emb.model_id().to_string(), emb.dims());
    }
    // Without forcing lazy model initialization (keeps `/health` <1ms right after startup),
    // report persisted model metadata if present, else probe file presence cheaply.
    if let Some(row) = db.get("select model_id, dims from semantic_embeddings order by updated_at desc limit 1", &[]) {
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
fn ensure_cache_loaded(db: &Db) {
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

/// Returns true if `text` is safe to embed (non-trivial and free of secrets/credentials).
pub fn is_safe_embeddable_text(label: &str, text: &str) -> bool {
    let t = text.trim();
    if t.chars().count() < 4 {
        return false;
    }
    !crate::memory::looks_like_secret(label, t)
}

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
    let hash = content_hash_hex(&clean);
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
            if let Some(slot) = vec.iter_mut().find(|r| r.entity_kind == entity_kind && r.entity_id == eid) {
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

// ---------------------------------------------------------------------------
// Selective Corpus Helpers (Incremental Upsert Hooks)
// ---------------------------------------------------------------------------

fn project_from_scope(scope: &str) -> String {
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

pub fn index_immune_meta_class(db: &Db, id: i64, title: &str, category: &str, root_invariant: &str, playbook: &str) {
    if id <= 0 {
        return;
    }
    let eid = format!("meta:{id}");
    let text = format!("{title}. {root_invariant} {category} {playbook}");
    let _ = upsert_embedding(db, ENTITY_BUG_CLASS, &eid, "", &text);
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

pub fn index_task_summary(db: &Db, id: i64, project: &str, status: &str, title: &str, quote: &str, outcome: &str) {
    if id <= 0 {
        return;
    }
    let eid = format!("task:{id}");
    if status.eq_ignore_ascii_case("dropped") || quote.trim().eq_ignore_ascii_case("imported session") || title.trim().is_empty() {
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

// ---------------------------------------------------------------------------
// Throttled Non-Blocking Selective Backfill
// ---------------------------------------------------------------------------

struct PendingEmbedItem {
    kind: &'static str,
    id: String,
    project: String,
    text: String,
}

/// Collects and indexes all 5 selective distilled entity kinds in throttled batches.
/// NEVER touches raw command/tool/agent `log` rows or source code files.
pub fn backfill_selective_corpus(
    db: &Db,
    repo_dirs: &[(String, PathBuf)],
    batch_size: usize,
    yield_ms: u64,
    max_new_per_run: usize,
) -> Value {
    if db.embeddings.backfill_running.swap(true, Ordering::AcqRel) {
        return json!({"ok": true, "skipped": "already_running"});
    }
    struct Reset<'a>(&'a AtomicBool);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _guard = Reset(&db.embeddings.backfill_running);

    let t0 = Instant::now();
    let emb = db.embeddings.embedder();
    let model_id = emb.model_id().to_string();

    // Load existing (kind, id) -> (content_hash, model_id, project) to skip already-fresh rows with zero embedding compute.
    let mut existing: HashMap<(String, String), (String, String, String)> = HashMap::new();
    for r in db.all("select entity_kind, entity_id, project, content_hash, model_id from semantic_embeddings", &[]) {
        existing.insert(
            (s(&r["entity_kind"]), s(&r["entity_id"])),
            (s(&r["content_hash"]), s(&r["model_id"]), s(&r["project"])),
        );
    }

    let mut q_bug: Vec<PendingEmbedItem> = Vec::new();
    let mut q_rule: Vec<PendingEmbedItem> = Vec::new();
    let mut q_mem: Vec<PendingEmbedItem> = Vec::new();
    let mut q_task: Vec<PendingEmbedItem> = Vec::new();
    let mut q_prompt: Vec<PendingEmbedItem> = Vec::new();
    let mut push_if_dirty = |kind: &'static str, id: String, project: String, raw_text: String| {
        let clean = short(raw_text.trim(), 1200);
        if !is_safe_embeddable_text(&id, &clean) {
            return;
        }
        let proj = project.trim().to_ascii_lowercase();
        let h = content_hash_hex(&clean);
        if existing.get(&(kind.to_string(), id.clone())).is_some_and(|(eh, em, ep)| *eh == h && *em == model_id && *ep == proj) {
            return;
        }
        let item = PendingEmbedItem { kind, id, project: proj, text: clean };
        match kind {
            ENTITY_BUG_CLASS => q_bug.push(item),
            ENTITY_RULE => q_rule.push(item),
            ENTITY_MEMORY => q_mem.push(item),
            ENTITY_TASK_SUMMARY => q_task.push(item),
            _ => q_prompt.push(item),
        }
    };

    // 1. owner_prompt: verbatim owner requests + deduplicated owner follow-up logs + orphan task quotes.
    let mut req_texts: HashSet<String> = HashSet::new();
    for r in db.all(
        "select id, coalesce(node,'') as node, coalesce(project,'') as project, coalesce(text,'') as text from requests where coalesce(node,'') not like 'worker:%' and coalesce(node,'') not like 'monitor:%' order by id desc limit 8000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let txt = s(&r["text"]);
        if id > 0 && !txt.trim().is_empty() && !txt.trim().eq_ignore_ascii_case("imported session") {
            req_texts.insert(txt.trim().to_string());
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("req:{id}"), s(&r["project"]), txt);
        }
    }
    for l in db.all(
        "select l.id, coalesce(nullif(t.project,''), coalesce(r.project,'')) as project, l.text from log l left join tasks t on t.id=l.task_id left join requests r on r.id=l.request_id where l.who='owner' and length(trim(coalesce(l.text,'')))>=6 order by l.id desc limit 6000",
        &[],
    ) {
        let id = l["id"].as_i64().unwrap_or(0);
        let txt = s(&l["text"]);
        if id > 0 && !req_texts.contains(txt.trim()) {
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("owner_log:{id}"), s(&l["project"]), txt);
        }
    }
    for t in db.all(
        "select id, coalesce(project,'') as project, coalesce(quote,'') as quote from tasks where status!='dropped' and coalesce(quote,'')!='' and lower(trim(quote))!='imported session' order by id desc limit 6000",
        &[],
    ) {
        let id = t["id"].as_i64().unwrap_or(0);
        let qt = s(&t["quote"]);
        if id > 0 && !req_texts.contains(qt.trim()) {
            req_texts.insert(qt.trim().to_string());
            push_if_dirty(ENTITY_OWNER_PROMPT, format!("task_quote:{id}"), s(&t["project"]), qt);
        }
    }

    // 2. bug_class: objects(kind='bug_class') + immune_meta_classes.
    for r in db.all(
        "select id, scope, title, data_json from objects where kind='bug_class' and status not in ('deleted','archived') order by id desc limit 2000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let proj = {
            let p = project_from_scope(&s(&r["scope"]));
            if !p.is_empty() { p } else { s(&d["origin_project"]) }
        };
        let layers = d["stack_layers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
        let text = format!("{}. {} {} {} {} {layers}", s(&r["title"]), s(&d["invariant"]), s(&d["category"]), s(&d["upstream_source"]), s(&d["prevention_guard"]));
        push_if_dirty(ENTITY_BUG_CLASS, format!("obj:{id}"), proj, text);
    }
    for m in db.all(
        "select id, title, coalesce(category,'') as category, coalesce(root_invariant,'') as root_invariant, coalesce(prevention_playbook,'') as prevention_playbook from immune_meta_classes order by id desc limit 500",
        &[],
    ) {
        let id = m["id"].as_i64().unwrap_or(0);
        if id > 0 {
            let text = format!("{}. {} {} {}", s(&m["title"]), s(&m["root_invariant"]), s(&m["category"]), s(&m["prevention_playbook"]));
            push_if_dirty(ENTITY_BUG_CLASS, format!("meta:{id}"), String::new(), text);
        }
    }

    // 3. memory: active memory rows + eligible structured knowledge objects.
    for r in db.all(
        "select id, tier, key, title, value, meta, fails from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by id desc limit 6000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let tier = s(&r["tier"]);
        if id <= 0 || (tier == "playbook" && r["fails"].as_i64().unwrap_or(0) >= crate::memory::STALE_FAILS) {
            continue;
        }
        let meta: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        if meta["hidden"] == true || meta["_hidden"] == true {
            continue;
        }
        let text = match tier.as_str() {
            "contact" => format!("contact {} {} {} {} {}", s(&r["key"]), s(&r["title"]), s(&meta["org"]), s(&meta["email"]), s(&r["value"])),
            "playbook" => format!("playbook {} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&meta["selectors"])),
            _ => format!("{} {} {} {}", s(&meta["category"]), s(&r["key"]), s(&r["title"]), s(&r["value"])),
        };
        push_if_dirty(ENTITY_MEMORY, format!("mem:{id}"), String::new(), text);
    }
    for r in db.all(
        "select id, kind, scope, title, data_json from objects where kind in ('action_default','life_goal','knowledge_node','opportunity','note','project_lineage','life_signal') and status not in ('deleted','archived','done','dismissed') order by id desc limit 6000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let summary = crate::memory::action_default_summary(&d);
        let extra = [s(&d["rationale"]), s(&d["signal"]), s(&d["text"]), s(&d["body"]), s(&d["surface"]), s(&d["upstream_generator"])]
            .into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" ");
        let text = format!("{} {} {}. {summary} {extra}", s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        push_if_dirty(ENTITY_MEMORY, format!("obj:{id}"), project_from_scope(&s(&r["scope"])), text);
    }

    // 4. rule: active + lineage archived rules + `.hive/decisions.jsonl`.
    for r in db.all(
        "select id, text, coalesce(quote,'') as quote, coalesce(scope,'') as scope, coalesce(rationale,'') as rationale, coalesce(failure_mode,'') as failure_mode from rules where active=1 or coalesce(archived_at,0)>0 order by id desc limit 3000",
        &[],
    ) {
        let id = r["id"].as_i64().unwrap_or(0);
        if id > 0 {
            let text = format!("{}. {} {} {}", s(&r["text"]), s(&r["rationale"]), s(&r["failure_mode"]), short(&s(&r["quote"]), 200));
            push_if_dirty(ENTITY_RULE, format!("rule:{id}"), project_from_scope(&s(&r["scope"])), text);
        }
    }
    for (slug, dir) in repo_dirs {
        for d in hive_protocol::rules::rationale::load_decisions_jsonl(dir) {
            let did = s(&d["id"]);
            if did.trim().is_empty() { continue; }
            let files = d["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
            let text = format!("{}. {} {} {files}", s(&d["decision"]), s(&d["prevents"]), s(&d["tradeoff"]));
            push_if_dirty(ENTITY_RULE, format!("decision:{slug}:{did}"), slug.clone(), text);
        }
    }

    // 5. task_summary: distilled task title + short stripped outcome (NEVER raw log rows).
    for t in db.all(
        "select id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(outcome,'') as outcome from tasks where status!='dropped' and trim(coalesce(title,''))!='' and lower(trim(coalesce(quote,'')))!='imported session' order by id desc limit 8000",
        &[],
    ) {
        let id = t["id"].as_i64().unwrap_or(0);
        if id > 0 {
            let title = s(&t["title"]);
            let out_dist = strip_details_and_distill(&s(&t["outcome"]), 320);
            let text = if out_dist.is_empty() { short(title.trim(), 240) } else { format!("{}. {out_dist}", short(title.trim(), 200)) };
            push_if_dirty(ENTITY_TASK_SUMMARY, format!("task:{id}"), s(&t["project"]), text);
        }
    }

    // @synthesis: prioritize smallest high-leverage immune/rule corpora then round-robin interleave
    // memory, task_summary, and owner_prompt (newest first) so all 5 entity kinds become live-searchable
    // within seconds of startup without starving behind thousands of historical prompts.
    let mut queue: Vec<PendingEmbedItem> =
        Vec::with_capacity(q_bug.len() + q_rule.len() + q_mem.len() + q_task.len() + q_prompt.len());
    queue.extend(q_bug);
    let mut it_rule = q_rule.into_iter();
    let mut it_mem = q_mem.into_iter();
    let mut it_task = q_task.into_iter();
    let mut it_prompt = q_prompt.into_iter();
    loop {
        let mut pushed = false;
        for _ in 0..4 {
            if let Some(x) = it_rule.next() { queue.push(x); pushed = true; }
        }
        for _ in 0..2 {
            if let Some(x) = it_mem.next() { queue.push(x); pushed = true; }
        }
        for _ in 0..2 {
            if let Some(x) = it_task.next() { queue.push(x); pushed = true; }
        }
        for _ in 0..2 {
            if let Some(x) = it_prompt.next() { queue.push(x); pushed = true; }
        }
        if !pushed { break; }
    }

    let total_pending = queue.len();
    let cap = if max_new_per_run == 0 { total_pending } else { total_pending.min(max_new_per_run) };
    let chunk_sz = batch_size.clamp(1, 128);
    let mut indexed = 0usize;
    for chunk in queue[..cap].chunks(chunk_sz) {
        let mut prepared: Vec<(String, String, String, String, QuantizedVec)> = Vec::with_capacity(chunk.len());
        for item in chunk {
            let qv = emb.embed_quantized(&item.text);
            if !qv.bytes.is_empty() {
                prepared.push((
                    item.kind.to_string(),
                    item.id.clone(),
                    item.project.clone(),
                    content_hash_hex(&item.text),
                    qv,
                ));
            }
        }
        let ts = now();
        let written = db.upsert_embedding_batch(&prepared, &model_id, ts);
        indexed += written;
        if let Ok(mut g) = db.embeddings.cache.write() {
            if let Some(vec) = g.as_mut() {
                let mut idx_map: HashMap<(String, String), usize> = vec
                    .iter()
                    .enumerate()
                    .map(|(i, r)| ((r.entity_kind.clone(), r.entity_id.clone()), i))
                    .collect();
                for (ek, eid, proj, hash, qv) in prepared {
                    let cv = CachedVector {
                        entity_kind: ek.clone(),
                        entity_id: eid.clone(),
                        project: proj,
                        content_hash: hash,
                        model_id: model_id.clone(),
                        scale: qv.scale,
                        bytes: qv.bytes,
                        updated_at: ts,
                    };
                    if let Some(&pos) = idx_map.get(&(ek.clone(), eid.clone())) {
                        vec[pos] = cv;
                    } else {
                        let pos = vec.len();
                        vec.push(cv);
                        idx_map.insert((ek, eid), pos);
                    }
                }
            }
        }
        if yield_ms > 0 {
            std::thread::sleep(Duration::from_millis(yield_ms));
        }
    }

    let elapsed_ms = t0.elapsed().as_millis() as i64;
    db.embeddings.last_backfill_ms.store(elapsed_ms, Ordering::Relaxed);
    db.embeddings.last_backfill_at.store(now(), Ordering::Relaxed);
    json!({
        "ok": true,
        "indexed": indexed,
        "pending_before": total_pending,
        "remaining": total_pending.saturating_sub(cap),
        "elapsed_ms": elapsed_ms,
        "model_id": model_id,
    })
}

/// Spawns a throttled, non-blocking background backfill worker that defers past server startup
/// so `/health` stays <500ms and yields between small batches so HTTP & SQLite WAL never stall.
pub fn spawn_background_backfill(hive: &Arc<crate::hive::Hive>) {
    let me = hive.clone();
    std::thread::spawn(move || {
        if me.is_stub() {
            return;
        }
        std::thread::sleep(Duration::from_secs(5));
        loop {
            let mut repos: Vec<(String, PathBuf)> = crate::db::project_paths(&me.db)
                .into_iter()
                .map(|(sl, p)| (sl, PathBuf::from(p)))
                .filter(|(_, p)| p.is_dir())
                .collect();
            if let Some(r) = me.repo.clone().filter(|p| p.is_dir()) {
                if !repos.iter().any(|(sl, _)| sl.eq_ignore_ascii_case("hive")) {
                    repos.push(("hive".into(), r));
                }
            }
            let res = backfill_selective_corpus(&me.db, &repos, 48, 30, 800);
            let remaining = res["remaining"].as_u64().unwrap_or(0);
            if remaining > 0 {
                std::thread::sleep(Duration::from_secs(2));
            } else {
                std::thread::sleep(Duration::from_secs(600));
            }
        }
    });
}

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
        ALL_ENTITY_KINDS.iter().copied().filter(|&k| k.eq_ignore_ascii_case(kind.trim())).collect()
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
            return db.get("select text from requests where id=?", args!(id)).map(|r| short(&s(&r["text"]), 180)).unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("owner_log:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select text from log where id=?", args!(id)).map(|r| short(&s(&r["text"]), 180)).unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("task_quote:").or_else(|| entity_id.strip_prefix("task:")) {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select title, coalesce(outcome,'') as outcome from tasks where id=?", args!(id))
                .map(|r| short(&format!("{} — {}", s(&r["title"]), strip_details_and_distill(&s(&r["outcome"]), 120)), 200))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("obj:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select title, kind from objects where id=?", args!(id))
                .map(|r| short(&format!("[{}] {}", s(&r["kind"]), s(&r["title"])), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("meta:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select title, root_invariant from immune_meta_classes where id=?", args!(id))
                .map(|r| short(&format!("{}: {}", s(&r["title"]), s(&r["root_invariant"])), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("mem:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select tier, key, title, value from memory where id=?", args!(id))
                .map(|r| short(&format!("[{}] {} {}", s(&r["tier"]), s(&r["key"]), s(&r["value"])), 180))
                .unwrap_or_default();
        }
    }
    if let Some(id_s) = entity_id.strip_prefix("rule:") {
        if let Ok(id) = id_s.parse::<i64>() {
            return db.get("select text, scope from rules where id=?", args!(id))
                .map(|r| short(&format!("[{}] {}", s(&r["scope"]), s(&r["text"])), 180))
                .unwrap_or_default();
        }
    }
    format!("{kind}:{entity_id}")
}

// ---------------------------------------------------------------------------

#[cfg(unix)]
#[path = "embeddings_onnx.rs"]
pub(crate) mod onnx_runtime;

#[cfg(test)]
#[path = "embeddings_tests.rs"]
mod tests;
