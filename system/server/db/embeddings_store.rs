use super::{embeddings, Db};
use std::sync::atomic::Ordering;

impl Db {
    pub(crate) fn embedding_row_meta(&self, entity_kind: &str, entity_id: &str) -> Option<(String, String, String)> {
        let guard = if !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            self.readers[start].lock().unwrap()
        } else {
            self.write.lock().unwrap()
        };
        guard
            .query_row(
                "select content_hash, model_id, project from semantic_embeddings where entity_kind=?1 and entity_id=?2",
                rusqlite::params![entity_kind, entity_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .ok()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_embedding_row(
        &self,
        entity_kind: &str,
        entity_id: &str,
        project: &str,
        content_hash: &str,
        model_id: &str,
        dims: i64,
        scale: f64,
        vec_blob: &[u8],
        updated_at: i64,
    ) {
        let c = self.write.lock().unwrap();
        let _ = c.execute(
            "insert into semantic_embeddings(entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at) \
             values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             on conflict(entity_kind, entity_id) do update set \
               project=excluded.project, content_hash=excluded.content_hash, model_id=excluded.model_id, \
               dims=excluded.dims, scale=excluded.scale, vec_blob=excluded.vec_blob, updated_at=excluded.updated_at",
            rusqlite::params![entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at],
        );
    }

    pub(crate) fn upsert_embedding_batch(
        &self,
        items: &[(String, String, String, String, hive_protocol::embeddings::QuantizedVec)],
        model_id: &str,
        updated_at: i64,
    ) -> usize {
        if items.is_empty() { return 0; }
        let c = self.write.lock().unwrap();
        let _ = c.execute_batch("begin immediate");
        let mut written = 0usize;
        if let Ok(mut stmt) = c.prepare_cached(
            "insert into semantic_embeddings(entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at) \
             values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             on conflict(entity_kind, entity_id) do update set \
               project=excluded.project, content_hash=excluded.content_hash, model_id=excluded.model_id, \
               dims=excluded.dims, scale=excluded.scale, vec_blob=excluded.vec_blob, updated_at=excluded.updated_at",
        ) {
            for (ek, eid, proj, hash, qv) in items {
                if stmt.execute(rusqlite::params![ek, eid, proj, hash, model_id, qv.dims as i64, qv.scale as f64, qv.bytes.as_slice(), updated_at]).is_ok() {
                    written += 1;
                }
            }
        }
        let _ = c.execute_batch("commit");
        written
    }

    pub(crate) fn delete_embedding_row(&self, entity_kind: &str, entity_id: &str) {
        let c = self.write.lock().unwrap();
        let _ = c.execute("delete from semantic_embeddings where entity_kind=?1 and entity_id=?2", rusqlite::params![entity_kind, entity_id]);
    }

    pub(crate) fn load_all_embedding_rows(&self) -> Vec<embeddings::CachedVector> {
        let guard = if !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            self.readers[start].lock().unwrap()
        } else {
            self.write.lock().unwrap()
        };
        let Ok(mut stmt) = guard.prepare("select entity_kind, entity_id, project, content_hash, model_id, scale, vec_blob, updated_at from semantic_embeddings") else { return vec![]; };
        stmt.query_map([], |r| {
            Ok(embeddings::CachedVector {
                entity_kind: r.get(0)?, entity_id: r.get(1)?, project: r.get(2)?,
                content_hash: r.get(3)?, model_id: r.get(4)?, scale: r.get::<_, f64>(5)? as f32,
                bytes: r.get(6)?, updated_at: r.get(7)?,
            })
        }).ok().into_iter().flatten().flatten().collect()
    }
}
