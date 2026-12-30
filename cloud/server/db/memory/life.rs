use super::contacts::save_contact;
use super::redaction::{looks_like_secret, normalize_category};
use super::save_profile_with_origin;
use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

fn norm_fact_text(raw: &str) -> String {
    raw.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn slug_fact_key(prefix: &str, raw: &str) -> String {
    let slug: String = raw.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>().split('_').filter(|w| !w.is_empty()).take(6).collect::<Vec<_>>().join("_");
    if slug.is_empty() { String::new() } else if prefix.is_empty() { slug } else { format!("{prefix}_{slug}") }
}

/// Persists durable contacts, commitments, and preferences discovered by Index My Life straight into `memory`
/// with deduplication, provenance, secret blocking, and strict refusal of auto-inserted Long-Term Goals.
pub fn persist_durable_life_changes(db: &Db, payload: &Value, origin: &Value) -> Value {
    let (mut contacts_saved, mut profiles_saved, mut skipped_dups, mut skipped_secrets, mut skipped_goals) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let attach_origin = |base: &mut Value| {
        if let Some(o) = base.as_object_mut() {
            for k in ["source", "context", "_origin_task_id", "_origin_session"] {
                if !o.contains_key(k) && !origin[k].is_null() { o.insert(k.into(), origin[k].clone()); }
            }
            if o.get("source").and_then(Value::as_str).unwrap_or("").trim().is_empty() && !s(&origin["source"]).is_empty() {
                o.insert("source".into(), origin["source"].clone());
            }
        }
    };
    for c in payload["contacts"].as_array().into_iter().flatten() {
        let mut entry = if c.is_object() { c.clone() } else { continue };
        let name = s(&entry["name"]).trim().to_string();
        if name.is_empty() { continue; }
        attach_origin(&mut entry);
        match save_contact(db, &entry) {
            Ok(_) => contacts_saved += 1,
            Err(e) if e.to_ascii_lowercase().contains("secret") => skipped_secrets += 1,
            Err(_) => {}
        }
    }
    let existing_vals: Vec<(String, String)> = db.all("select key, value from memory where tier='profile' and coalesce(archived_at,0)=0", &[])
        .into_iter().map(|r| (s(&r["key"]), norm_fact_text(&s(&r["value"])))).collect();
    let mut seen_vals = existing_vals;
    for (field, default_cat, key_pfx) in [
        ("commitments", "commitments", "commitment"),
        ("preferences", "preferences", "preference"),
        ("profile_facts", "general", "fact"),
        ("durable_memories", "general", "fact"),
    ] {
        for item in payload[field].as_array().into_iter().flatten() {
            let (raw_key, raw_val, raw_cat, raw_kind, valid_until) = if let Some(txt) = item.as_str() {
                (slug_fact_key(key_pfx, txt), txt.trim().to_string(), default_cat.to_string(), String::new(), 0i64)
            } else if item.is_object() {
                let val = [s(&item["value"]), s(&item["text"]), s(&item["summary"]), s(&item["title"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default().trim().to_string();
                let key = { let k = s(&item["key"]).trim().to_string(); if k.is_empty() { slug_fact_key(key_pfx, &val) } else { k } };
                let cat = { let c = s(&item["category"]).trim().to_string(); if c.is_empty() { default_cat.to_string() } else { c } };
                (key, val, cat, s(&item["kind"]).trim().to_ascii_lowercase(), item["valid_until"].as_i64().unwrap_or(0))
            } else { continue };
            if raw_key.is_empty() || raw_val.is_empty() { continue; }
            let (kl, cl) = (raw_key.to_ascii_lowercase(), raw_cat.to_ascii_lowercase());
            if raw_kind == "life_goal" || kl.starts_with("life_goal") || kl.starts_with("long_term_goal") || matches!(cl.as_str(), "life_goal" | "long_term_goal" | "long_term_goals") {
                skipped_goals += 1;
                continue;
            }
            if looks_like_secret(&raw_key, &raw_val) {
                skipped_secrets += 1;
                continue;
            }
            let nv = norm_fact_text(&raw_val);
            if nv.is_empty() || seen_vals.iter().any(|(_, ev)| *ev == nv) {
                skipped_dups += 1;
                continue;
            }
            let mut arg = json!({"category": normalize_category(&raw_cat)});
            if valid_until > 0 { arg["valid_until"] = json!(valid_until); }
            if item.is_object() {
                for k in ["source", "context"] { if !s(&item[k]).trim().is_empty() { arg[k] = item[k].clone(); } }
            }
            attach_origin(&mut arg);
            if save_profile_with_origin(db, &raw_key, &short(&raw_val, 800), &arg).is_ok() {
                seen_vals.retain(|(ek, _)| ek != &raw_key);
                seen_vals.push((raw_key, nv));
                profiles_saved += 1;
            }
        }
    }
    json!({"contacts_saved": contacts_saved, "profiles_saved": profiles_saved, "skipped_dups": skipped_dups, "skipped_secrets": skipped_secrets, "skipped_goals": skipped_goals})
}

pub fn maybe_sync_life_signal_memory(db: &Db, kind: &str, data_val: &Value, b: &Value) {
    if kind != "life_signal" || !["contacts", "commitments", "preferences", "profile_facts", "durable_memories"].iter().any(|k| data_val[*k].as_array().is_some_and(|a| !a.is_empty())) { return; }
    let orig = json!({"source": if !s(&b["source"]).is_empty() { s(&b["source"]) } else { s(&data_val["_origin"]["source"]) }, "context": if !s(&b["context"]).is_empty() { s(&b["context"]) } else { s(&data_val["_origin"]["context"]) }, "_origin_task_id": b["_origin_task_id"].as_i64().or_else(|| data_val["_origin"]["task_id"].as_i64()).unwrap_or(0), "_origin_session": s(&b["_origin_session"])});
    let _ = persist_durable_life_changes(db, data_val, &orig);
}

pub fn gap_slug(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>().split('_').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("_")
}

/// Checks if a `life_signal` write carries a deduplicated `dedup_key` (or `connector` + `gap_kind`)
/// and, if an existing matching notice is present, refreshes `last_checked_at` silently and returns its ID.
pub fn find_or_touch_dedup_life_signal(db: &Db, data_val: &mut Value) -> Option<i64> {
    let dkey = {
        let explicit = s(&data_val["dedup_key"]).trim().to_ascii_lowercase();
        if !explicit.is_empty() { explicit } else {
            let (conn, gk) = (gap_slug(&s(&data_val["connector"])), gap_slug(&s(&data_val["gap_kind"])));
            if !conn.is_empty() && !gk.is_empty() { format!("connector_gap:{conn}:{gk}") } else { String::new() }
        }
    };
    if dkey.is_empty() { return None; }
    if let Some(m) = data_val.as_object_mut() { m.insert("dedup_key".into(), json!(dkey)); }
    let want_once = data_val["one_time_notice"].as_bool().unwrap_or(false) || dkey.starts_with("connector_gap:");
    let sql = if want_once {
        "select id, data_json from objects where kind='life_signal' and status in ('open','dismissed','resolved') and lower(coalesce(json_extract(data_json,'$.dedup_key'),''))=? order by id desc limit 1"
    } else {
        "select id, data_json from objects where kind='life_signal' and status='open' and lower(coalesce(json_extract(data_json,'$.dedup_key'),''))=? order by id desc limit 1"
    };
    let existing = db.get(sql, args!(&dkey))?;
    let eid = existing["id"].as_i64().unwrap_or(0);
    if eid <= 0 { return None; }
    let mut prev: Value = serde_json::from_str(&s(&existing["data_json"])).unwrap_or_else(|_| json!({}));
    if let Some(pm) = prev.as_object_mut() { pm.insert("last_checked_at".into(), json!(now())); }
    db.run("update objects set data_json=? where id=?", args!(prev.to_string(), eid));
    Some(eid)
}

/// Emits a single deduplicated, calm, actionable connector/export gap notice (never silent failure,
/// never repeated spam across Index My Life runs).
pub fn upsert_connector_gap_notice_db(db: &Db, connector: &str, gap_kind: &str, title: &str, summary: &str, action_hint: &str) -> Result<Value, String> {
    let (c_slug, g_slug) = (gap_slug(connector), gap_slug(gap_kind));
    if c_slug.is_empty() || g_slug.is_empty() { return Err("Give non-empty connector and gap_kind.".into()); }
    let dkey = format!("connector_gap:{c_slug}:{g_slug}");
    let mut probe = json!({"dedup_key": dkey, "one_time_notice": true});
    if let Some(eid) = find_or_touch_dedup_life_signal(db, &mut probe) {
        let obj = crate::db::objects::list_objects_db(db, "life_signal", "", "all", "", 200).into_iter().find(|o| o["id"].as_i64() == Some(eid)).unwrap_or_else(|| json!({"id": eid}));
        return Ok(json!({"created": false, "deduplicated": true, "dedup_key": dkey, "object": obj}));
    }
    let obj = crate::db::objects::put_object_db(db, &json!({
        "kind": "life_signal", "scope": "obligations", "status": "open", "title": short(title.trim(), 160),
        "source": format!("Index My Life ({connector})"), "context": format!("One-time deduplicated connector gap notice ({dkey})"),
        "data": {"dedup_key": dkey, "connector": c_slug, "gap_kind": g_slug, "one_time_notice": true, "signal": short(summary.trim(), 500), "action_needed": short(action_hint.trim(), 320), "last_checked_at": now()}
    }))?;
    Ok(json!({"created": true, "deduplicated": false, "dedup_key": dkey, "object": obj}))
}
