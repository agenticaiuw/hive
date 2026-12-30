//! Throttled non-blocking selective backfill across the 5 distilled corpora.

use super::backfill_collect::collect_pending_items;
use super::CachedVector;
use crate::db::{now, Db};
use hive_protocol::embeddings::{content_hash_hex, QuantizedVec};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
    let queue = collect_pending_items(db, repo_dirs, &model_id);

    let total_pending = queue.len();
    let cap = if max_new_per_run == 0 { total_pending } else { total_pending.min(max_new_per_run) };
    let chunk_sz = batch_size.clamp(1, 128);
    let mut indexed = 0usize;
    for chunk in queue[..cap].chunks(chunk_sz) {
        let mut prepared: Vec<(String, String, String, String, QuantizedVec)> =
            Vec::with_capacity(chunk.len());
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
