use super::playbooks::{action_default_summary, STALE_FAILS};
use super::redaction::{contact_json, meta_obj, playbook_json, profile_json};
use crate::db::{now, Db};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub(crate) fn fts_query(raw: &str, allow_dash: bool) -> String {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && !(allow_dash && c == '-'))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(12)
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

pub(super) fn index_row(db: &Db, tier: &str, ref_id: &str, key_or_host: &str, body: &str) {
    db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, ref_id));
    db.run(
        "insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)",
        args!(tier, ref_id, key_or_host, body),
    );
    let mem_row = if tier == "profile" {
        db.get("select * from memory where tier='profile' and key=? order by id desc limit 1", args!(ref_id))
    } else if let Ok(id) = ref_id.parse::<i64>() {
        db.get("select * from memory where id=?", args!(id))
    } else {
        None
    };
    if let Some(row) = mem_row {
        crate::db::embeddings::index_memory_row(db, &row);
    }
}

pub(super) fn fts_body(r: &Value) -> String {
    let m = meta_obj(r);
    match s(&r["tier"]).as_str() {
        "contact" => {
            format!("{} {} {} {} {}", s(&r["title"]), s(&m["email"]), s(&m["phone"]), s(&m["org"]), s(&r["value"]))
                .trim()
                .into()
        }
        "playbook" => format!("{} {} {}", s(&r["title"]), s(&r["value"]), s(&m["selectors"])).trim().into(),
        _ => s(&r["value"]),
    }
}

pub fn sync_fts(db: &Db) {
    let mut want: Vec<(String, String, String, String)> = db
        .all("select * from memory where coalesce(archived_at,0)=0", &[])
        .into_iter()
        .map(|r| {
            let t = s(&r["tier"]);
            let rid = if t == "profile" { s(&r["key"]) } else { r["id"].as_i64().unwrap_or(0).to_string() };
            (t, rid, s(&r["key"]), fts_body(&r))
        })
        .collect();
    let mut have: Vec<(String, String, String, String)> = db
        .all("select tier, ref_id, key_or_host, body from memory_fts", &[])
        .into_iter()
        .map(|r| (s(&r["tier"]), s(&r["ref_id"]), s(&r["key_or_host"]), s(&r["body"])))
        .collect();
    want.sort();
    have.sort();
    if want == have {
        return;
    }
    db.run("delete from memory_fts", &[]);
    for (t, rid, k, b) in want {
        db.run("insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)", args!(t, rid, k, b));
    }
}

fn is_visible_meta(m: &Value, ts: i64) -> bool {
    if m["hidden"] == true || m["_hidden"] == true { return false; }
    let vu = m["valid_until"].as_i64().unwrap_or(0);
    vu <= 0 || vu > ts
}

pub fn search(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
    let (limit, tier, fq, ts) = (limit.clamp(1, 25), tier.trim().to_ascii_lowercase(), fts_query(query, false), now());
    if query.trim().is_empty() {
        return vec![];
    }
    let scan = (limit * 3).min(100);
    let mut candidates: std::collections::HashMap<String, (f64, Value)> = std::collections::HashMap::new();
    let mut lex_scored: Vec<(f64, String)> = Vec::new();
    let format_object_hit = |o: &Value| -> Option<(String, f64, Value)> {
        let kind = s(&o["kind"]);
        if !tier.is_empty() && kind != tier { return None; }
        let oid = o["id"].as_i64().unwrap_or(0);
        if oid <= 0 { return None; }
        let data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
        let (sc, title) = (s(&o["scope"]), s(&o["title"]));
        let tag = if sc.is_empty() { "general" } else { sc.as_str() };
        let (pfx, sum, boost) = match kind.as_str() {
            "life_goal" => ("goal", format!("{} · {}", s(&data["horizon"]), action_default_summary(&data)), 0.30),
            "knowledge_node" => ("knowledge", format!("{}% mastery · prereqs: {}", (data["mastery"].as_f64().unwrap_or(0.0) * 100.0).round(), action_default_summary(&data)), 0.25),
            "opportunity" => ("opportunity", format!("{} · {}", s(&data["action_kind"]), s(&data["rationale"])), 0.25),
            _ => ("default", action_default_summary(&data), (data["evidence_count"].as_i64().unwrap_or(1).clamp(1, 20) as f64) * 0.05 + 0.35),
        };
        let key = format!("obj:{oid}");
        let val = json!({
            "tier": kind, "object_id": o["id"], "scope": sc, "title": title, "value": sum,
            "text": format!("[{pfx}:{tag}] {title}: {sum}"), "data": data, "updated": o["updated"],
            "origin": data.get("_origin").cloned().unwrap_or(Value::Null)
        });
        Some((key, boost, val))
    };

    if !fq.is_empty() && tier != "action_default" {
        let hits = if tier.is_empty() {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? order by score limit ?", args!(fq.clone(), scan))
        } else {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? and tier=? order by score limit ?", args!(fq.clone(), tier.clone(), scan))
        };
        for h in hits {
            let (rid, bm25) = (s(&h["ref_id"]), h["score"].as_f64().unwrap_or(0.0));
            let Some(raw) = (match s(&h["tier"]).as_str() {
                "profile" => db.get("select * from memory where tier='profile' and key=? and coalesce(archived_at,0)=0", args!(rid)),
                "contact" => db.get("select * from memory where id=? and tier='contact' and coalesce(archived_at,0)=0", args!(rid.parse::<i64>().unwrap_or(0))),
                "playbook" => db.get("select * from memory where id=? and tier='playbook' and fails < ? and coalesce(archived_at,0)=0", args!(rid.parse::<i64>().unwrap_or(0), STALE_FAILS)),
                _ => None,
            }) else { continue };
            if !is_visible_meta(&meta_obj(&raw), ts) { continue; }
            let mid = raw["id"].as_i64().unwrap_or(0);
            let mut row = match s(&h["tier"]).as_str() {
                "profile" => profile_json(&raw),
                "contact" => contact_json(&raw),
                _ => playbook_json(&raw),
            };
            row["tier"] = h["tier"].clone();
            let util_boost = row["utility"].as_f64().unwrap_or(0.2) * 0.002 + row["retrievability"].as_f64().unwrap_or(0.5) * 0.001;
            let key = format!("mem:{mid}");
            let rank_score = bm25 - row["utility"].as_f64().unwrap_or(0.2) * 1.2 - row["retrievability"].as_f64().unwrap_or(0.5) * 0.4;
            lex_scored.push((rank_score, key.clone()));
            candidates.entry(key).or_insert((util_boost, row));
        }
    }
    if tier.is_empty() || matches!(tier.as_str(), "action_default" | "life_goal" | "knowledge_node" | "opportunity") {
        let ofq = fts_query(query, true);
        if !ofq.is_empty() {
            for o in db.all("select o.id, o.kind, o.scope, o.title, o.data_json, o.updated, bm25(objects_fts) as score from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and o.kind in ('action_default','life_goal','knowledge_node','opportunity') and o.status not in ('deleted','archived','done','dismissed') order by score, o.updated desc limit ?2", args!(ofq, scan)) {
                if let Some((key, boost, val)) = format_object_hit(&o) {
                    let rank_score = o["score"].as_f64().unwrap_or(0.0) - boost;
                    lex_scored.push((rank_score, key.clone()));
                    candidates.entry(key).or_insert((boost * 0.001, val));
                }
            }
        }
    }
    lex_scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut lex_keys: Vec<String> = Vec::with_capacity(lex_scored.len());
    for (_, k) in lex_scored {
        if !lex_keys.contains(&k) { lex_keys.push(k); }
    }

    // Hybrid semantic vector recall fused with FTS5 via Reciprocal Rank Fusion (RRF).
    let min_sim = crate::db::embeddings::default_min_sim(db);
    let vec_hits = crate::db::embeddings::search_embeddings(db, query, &[hive_protocol::embeddings::ENTITY_MEMORY], "", true, scan as usize, min_sim);
    let mut sem_keys: Vec<String> = Vec::new();
    for vh in vec_hits {
        if let Some(id_s) = vh.entity_id.strip_prefix("mem:") {
            if tier == "action_default" || matches!(tier.as_str(), "life_goal" | "knowledge_node" | "opportunity") { continue; }
            let Ok(mid) = id_s.parse::<i64>() else { continue };
            let key = format!("mem:{mid}");
            if !candidates.contains_key(&key) {
                let Some(raw) = db.get("select * from memory where id=? and coalesce(archived_at,0)=0", args!(mid)) else { continue };
                let rtier = s(&raw["tier"]);
                if !tier.is_empty() && rtier != tier { continue; }
                if rtier == "playbook" && raw["fails"].as_i64().unwrap_or(0) >= STALE_FAILS { continue; }
                if !is_visible_meta(&meta_obj(&raw), ts) { continue; }
                let mut row = match rtier.as_str() {
                    "profile" => profile_json(&raw),
                    "contact" => contact_json(&raw),
                    _ => playbook_json(&raw),
                };
                row["tier"] = json!(rtier);
                let util_boost = row["utility"].as_f64().unwrap_or(0.2) * 0.002 + row["retrievability"].as_f64().unwrap_or(0.5) * 0.001;
                candidates.insert(key.clone(), (util_boost, row));
            }
            if candidates.contains_key(&key) && !sem_keys.contains(&key) { sem_keys.push(key); }
        } else if let Some(id_s) = vh.entity_id.strip_prefix("obj:") {
            if !(tier.is_empty() || matches!(tier.as_str(), "action_default" | "life_goal" | "knowledge_node" | "opportunity")) { continue; }
            let Ok(oid) = id_s.parse::<i64>() else { continue };
            let key = format!("obj:{oid}");
            if !candidates.contains_key(&key) {
                let Some(o) = db.get("select id, kind, scope, title, data_json, updated from objects where id=? and kind in ('action_default','life_goal','knowledge_node','opportunity') and status not in ('deleted','archived','done','dismissed')", args!(oid)) else { continue };
                let Some((_, boost, val)) = format_object_hit(&o) else { continue };
                candidates.insert(key.clone(), (boost * 0.001, val));
            }
            if candidates.contains_key(&key) && !sem_keys.contains(&key) { sem_keys.push(key); }
        }
    }

    let mut fused = hive_protocol::embeddings::rrf_fuse(&[(&lex_keys, 1.0), (&sem_keys, 0.95)], 60.0);
    for (k, sc) in fused.iter_mut() {
        if let Some((boost, _)) = candidates.get(k) { *sc += *boost; }
    }
    fused.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    fused.into_iter().take(limit as usize).filter_map(|(k, _)| candidates.remove(&k).map(|(_, v)| v)).collect()
}
