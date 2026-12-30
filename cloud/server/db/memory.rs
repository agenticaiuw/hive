use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

mod contacts;
mod fts;
mod life;
mod playbooks;
mod provenance;
mod redaction;

pub use contacts::{
    canonical_org, contact_aliases, dedup_contacts_and_orgs, merge_contacts, norm_phone,
    save_contact, update_entry,
};
pub(crate) use fts::fts_query;
pub use fts::{search, sync_fts};
pub use life::{
    find_or_touch_dedup_life_signal, gap_slug, maybe_sync_life_signal_memory,
    persist_durable_life_changes, upsert_connector_gap_notice_db,
};
pub use playbooks::{
    action_default_summary, format_playbooks_hint, playbooks_for_host, report_playbook,
    save_playbook, STALE_FAILS,
};
pub use provenance::{backfill_origins, build_origin, task_origin_info};
pub use redaction::{
    extract_hosts, looks_like_secret, luhn_pan_spans, normalize_category, normalize_host,
    secret_token_spans, url_cred_spans, utility_metrics, SECRET_PREFIXES,
};

use fts::{fts_body, index_row};
use redaction::{contact_json, meta_obj, playbook_json, profile_json, DEFAULT_STABILITY_DAYS};

pub fn import_peer_row(db: &Db, m: &Value) -> Result<bool, String> {
    let (tier, raw_k, title, val, meta, ts) = (
        s(&m["tier"]).trim().to_ascii_lowercase(),
        s(&m["key"]).trim().to_string(),
        s(&m["title"]).trim().to_string(),
        s(&m["value"]),
        s(&m["meta"]),
        m["updated"].as_i64().unwrap_or(0).max(0),
    );
    let key = if tier == "playbook" { normalize_host(&raw_k) } else { raw_k };
    if key.is_empty() || looks_like_secret(&key, &val) || looks_like_secret(&title, &val) || looks_like_secret("meta", &meta) {
        return Err("Refused invalid or secret peer memory row.".into());
    }
    let ex = match tier.as_str() {
        "profile" if val.trim().is_empty() => return Err("Empty profile value.".into()),
        "profile" => db.get("select id, updated from memory where tier='profile' and key=?", args!(key.clone())),
        "contact" => db.get("select id, updated from memory where tier='contact' and lower(key)=lower(?)", args!(key.clone())),
        "playbook" => {
            if val.to_ascii_lowercase().contains("data-hive") || meta.to_ascii_lowercase().contains("data-hive") { return Err("Invalid playbook.".into()); }
            db.get("select id, updated from memory where tier='playbook' and key=? and lower(title)=lower(?)", args!(key.clone(), title.clone()))
        }
        other => return Err(format!("Unknown memory tier '{other}'.")),
    };
    if ex.as_ref().is_some_and(|r| r["updated"].as_i64().unwrap_or(0) >= ts) { return Ok(false); }
    let (meta, uses, fails, ver) = (if meta.trim().is_empty() { "{}".into() } else { meta }, m["uses"].as_i64().unwrap_or(0), m["fails"].as_i64().unwrap_or(0), m["verified_at"].as_i64().unwrap_or(ts));
    let id = match ex.and_then(|r| r["id"].as_i64()) {
        Some(id) => { db.run("update memory set key=?,title=?,value=?,meta=?,uses=?,fails=?,verified_at=?,updated=? where id=?", args!(key, title, val, meta, uses, fails, ver, ts, id)); id }
        None => db.run("insert into memory(tier,key,title,value,meta,uses,fails,verified_at,updated) values(?,?,?,?,?,?,?,?,?)", args!(tier, key, title, val, meta, uses, fails, ver, ts)),
    };
    let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
    let rid = if tier == "profile" { s(&raw["key"]) } else { id.to_string() };
    index_row(db, &tier, &rid, &s(&raw["key"]), &fts_body(&raw));
    Ok(true)
}

pub fn save_profile(db: &Db, key: &str, value: &str) -> Result<String, String> {
    save_profile_with_origin(db, key, value, &Value::Null)
}

pub fn save_profile_with_origin(db: &Db, key: &str, value: &str, a: &Value) -> Result<String, String> {
    let (k, v) = (key.trim(), value.trim());
    if k.is_empty() || v.is_empty() { return Err("Give both key and value.".into()); }
    if looks_like_secret(k, v) { return Err("Refused to store a secret or card in plain memory; use the encrypted credential vault (hive-cred).".into()); }
    let ex_cat = s(&a["category"]);
    if let Some(row) = db.get("select id, meta from memory where tier='profile' and key=?", args!(k)) {
        let mut m = meta_obj(&row);
        if !m.is_object() { m = json!({}); }
        m["category"] = json!(normalize_category(if ex_cat.is_empty() { m["category"].as_str().unwrap_or("") } else { &ex_cat }));
        if let Some(vu) = a["valid_until"].as_i64().filter(|&x| x > 0) { m["valid_until"] = json!(vu); }
        m["_origin"] = build_origin(db, a, &m["_origin"], v);
        db.run("update memory set value=?, meta=?, archived_at=0, superseded_by=0, updated=? where id=?", args!(v, m.to_string(), now(), row["id"].clone()));
    } else {
        let mut m = json!({"category": normalize_category(&ex_cat), "_origin": build_origin(db, a, &Value::Null, v)});
        if let Some(vu) = a["valid_until"].as_i64().filter(|&x| x > 0) { m["valid_until"] = json!(vu); }
        db.run("insert into memory(tier, key, value, meta, updated) values('profile',?,?,?,?)", args!(k, v, m.to_string(), now()));
    }
    index_row(db, "profile", k, k, v);
    Ok("Saved.".into())
}

pub fn record_exposures(db: &Db, ids: &[i64]) {
    let ts = now();
    for &id in ids { if id > 0 { db.run("update memory set exposures=coalesce(exposures,0)+1, last_exposed=? where id=? and coalesce(archived_at,0)=0", args!(ts, id)); } }
}

pub fn record_acks(db: &Db, ids: &[i64], helpful: bool) -> usize {
    let (ts, mut n) = (now(), 0usize);
    for &id in ids {
        let Some(row) = (id > 0).then(|| db.get("select id, key, value, meta from memory where id=?", args!(id))).flatten() else { continue };
        let mut m = meta_obj(&row);
        if !m.is_object() { m = json!({}); }
        if helpful {
            let mut list: Vec<i64> = m["_ack_ts"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            list.push(ts);
            if list.len() > 32 { list = list.split_off(list.len() - 32); }
            m["_ack_ts"] = json!(list);
            m["_stability_s"] = json!((m["_stability_s"].as_f64().unwrap_or(DEFAULT_STABILITY_DAYS) * 1.35).min(365.0));
            db.run("update memory set acks=coalesce(acks,0)+1, uses=coalesce(uses,0)+1, last_ack=?, meta=? where id=?", args!(ts, m.to_string(), id));
        } else {
            db.run("update memory set fails=coalesce(fails,0)+1, last_ack=?, meta=? where id=?", args!(ts, m.to_string(), id));
        }
        n += 1;
    }
    n
}

pub fn archive_row(db: &Db, id: i64, superseded_by: i64, reason: &str) -> Result<Value, String> {
    let row = db.get("select * from memory where id=?", args!(id)).ok_or_else(|| format!("No memory #{id}."))?;
    let mut m = meta_obj(&row);
    if !m.is_object() { m = json!({}); }
    if !reason.trim().is_empty() { m["_archive_reason"] = json!(short(reason.trim(), 200)); }
    let ts = now();
    db.run("update memory set archived_at=?, superseded_by=?, meta=? where id=?", args!(ts, superseded_by.max(0), m.to_string(), id));
    let (tier, rid) = (s(&row["tier"]), if s(&row["tier"]) == "profile" { s(&row["key"]) } else { id.to_string() });
    db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, rid));
    crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_MEMORY, &format!("mem:{id}"));
    Ok(json!({"ok": true, "id": id, "archived_at": ts, "superseded_by": superseded_by.max(0)}))
}

pub fn restore_row(db: &Db, id: i64) -> Result<Value, String> {
    let row = db.get("select * from memory where id=?", args!(id)).ok_or_else(|| format!("No memory #{id}."))?;
    db.run("update memory set archived_at=0, superseded_by=0, updated=? where id=?", args!(now(), id));
    let (tier, rid) = (s(&row["tier"]), if s(&row["tier"]) == "profile" { s(&row["key"]) } else { id.to_string() });
    index_row(db, &tier, &rid, &s(&row["key"]), &fts_body(&row));
    Ok(json!({"ok": true, "id": id, "restored": true}))
}

pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
    let kind_arg = { let k = s(&a["kind"]); if !k.trim().is_empty() { k } else { s(&a["tier"]) } };
    match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
        "" | "search" if !s(&a["query"]).trim().is_empty() => Ok(json!({"results": search(db, &s(&a["query"]), &kind_arg, a["limit"].as_i64().unwrap_or(10))})),
        "" | "search" | "get" | "list" => get(db, &kind_arg, &s(&a["key"]), &s(&a["host"]), a["id"].as_i64().unwrap_or(0)),
        "save_profile" => save_profile_with_origin(db, &s(&a["key"]), &s(&a["value"]), a).map(|m| json!({"ok":true,"message":m})),
        "save_contact" => save_contact(db, a).map(|row| json!({"ok":true,"contact":row})),
        "save_playbook" => save_playbook(db, a).map(|row| json!({"ok":true,"playbook":row})),
        "report_playbook" => report_playbook(db, a["id"].as_i64().unwrap_or(0), a["ok"].as_bool().unwrap_or(true)).map(|m| json!({"ok":true,"message":m})),
        "ack" => {
            let mut ids: Vec<i64> = a["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            if let Some(one) = a["id"].as_i64().filter(|&x| x > 0) { if !ids.contains(&one) { ids.push(one); } }
            if ids.is_empty() { return Err("Give id or ids to acknowledge.".into()); }
            let helpful = a["helpful"].as_bool().or_else(|| a["ok"].as_bool()).unwrap_or(true);
            if is_indexing_task(db, a) {
                for &id in &ids {
                    if let Some(row) = (id > 0).then(|| db.get("select meta from memory where id=?", args!(id))).flatten() {
                        let mut m = meta_obj(&row); if !m.is_object() { m = json!({}); }
                        m["_self_acks"] = json!(m["_self_acks"].as_i64().unwrap_or(0) + 1);
                        db.run("update memory set meta=? where id=?", args!(m.to_string(), id));
                    }
                }
                return Ok(json!({"ok": true, "acknowledged": 0, "self_ack_ignored": true, "helpful": helpful}));
            }
            Ok(json!({"ok": true, "acknowledged": record_acks(db, &ids, helpful), "helpful": helpful}))
        }
        "archive" => archive_row(db, a["id"].as_i64().unwrap_or(0), a["superseded_by"].as_i64().unwrap_or(0), &s(&a["reason"])),
        "restore" => restore_row(db, a["id"].as_i64().unwrap_or(0)),
        "delete" => {
            let tier = kind_arg.trim().to_ascii_lowercase();
            match tier.as_str() {
                "profile" => {
                    let k = s(&a["key"]).trim().to_string();
                    if k.is_empty() { return Err("Give key.".into()); }
                    for r in db.all("select id from memory where tier='profile' and key=?", args!(k.clone())) {
                        if let Some(mid) = r["id"].as_i64() {
                            crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_MEMORY, &format!("mem:{mid}"));
                        }
                    }
                    db.run("delete from memory where tier='profile' and key=?", args!(k));
                    db.run("delete from memory_fts where tier='profile' and ref_id=?", args!(k));
                    Ok(json!({"ok":true,"deleted":k}))
                }
                "contact" | "playbook" => {
                    let id = a["id"].as_i64().filter(|i| *i > 0).or_else(|| (tier == "contact").then(|| db.get("select id from memory where tier='contact' and lower(key)=lower(?)", args!(s(&a["name"]).trim())).and_then(|r| r["id"].as_i64())).flatten()).ok_or("Give id or name.")?;
                    db.run("delete from memory where id=? and tier=?", args!(id, tier));
                    db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, id.to_string()));
                    crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_MEMORY, &format!("mem:{id}"));
                    Ok(json!({"ok":true,"deleted":id}))
                }
                other => Err(format!("Unknown memory tier '{other}'.")),
            }
        }
        other => Err(format!("Unknown memory action '{other}'.")),
    }
}

fn is_indexing_task(db: &Db, a: &Value) -> bool {
    let mut tid = a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0);
    if tid <= 0 {
        let sess = s(&a["_origin_session"]);
        if !sess.trim().is_empty() { tid = db.get("select t.id from tasks t join agents a on a.id=t.agent_id where a.name=? order by t.updated desc, t.id desc limit 1", args!(sess.trim())).and_then(|r| r["id"].as_i64()).unwrap_or(0); }
    }
    tid > 0 && db.get("select t.title, coalesce(a.role,'') as role, coalesce(json_extract(r.context,'$.personal_audit_mode'),'') as pam, coalesce(json_extract(r.context,'$.personal_audit_depth'),'') as pad from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.id=?", args!(tid)).is_some_and(|r| {
        let tl = s(&r["title"]).trim().to_ascii_lowercase();
        !s(&r["pam"]).trim().is_empty() || !s(&r["pad"]).trim().is_empty() || (s(&r["role"]) != "external" && (tl.starts_with("index my life") || tl.starts_with("learn about me")))
    })
}

fn get(db: &Db, tier: &str, key: &str, host: &str, id: i64) -> Result<Value, String> {
    let (k, h) = (key.trim(), host.trim());
    match tier.trim().to_ascii_lowercase().as_str() {
        "profile" => Ok(json!({"profile": if k.is_empty() { db.all("select * from memory where tier='profile' and coalesce(archived_at,0)=0 order by key", &[]) } else { db.all("select * from memory where tier='profile' and key=? and coalesce(archived_at,0)=0", args!(k)) }.iter().map(profile_json).collect::<Vec<_>>()})),
        "contact" => {
            let rows = if id > 0 { db.all("select * from memory where id=? and tier='contact'", args!(id)) }
                else if !k.is_empty() { db.all("select * from memory where tier='contact' and coalesce(archived_at,0)=0 and lower(key) like lower(?) order by key", args!(format!("%{k}%"))) }
                else { db.all("select * from memory where tier='contact' and coalesce(archived_at,0)=0 order by key limit 200", &[]) };
            Ok(json!({"contacts": rows.iter().map(contact_json).collect::<Vec<_>>()}))
        }
        "playbook" => {
            if !h.is_empty() && id <= 0 { return Ok(json!({"playbooks": playbooks_for_host(db, h)})); }
            let rows = if id > 0 { db.all("select * from memory where id=? and tier='playbook'", args!(id)) }
                else { db.all("select * from memory where tier='playbook' and coalesce(archived_at,0)=0 order by fails asc, uses desc, updated desc limit 200", &[]) };
            Ok(json!({"playbooks": rows.iter().map(playbook_json).collect::<Vec<_>>()}))
        }
        "" if !k.is_empty() => Ok(json!({"profile": db.all("select * from memory where tier='profile' and key=? and coalesce(archived_at,0)=0", args!(k)).iter().map(profile_json).collect::<Vec<_>>()})),
        "" if !h.is_empty() => Ok(json!({"playbooks": playbooks_for_host(db, h)})),
        "" => Ok(json!({
            "profile": db.all("select * from memory where tier='profile' and coalesce(archived_at,0)=0 order by key", &[]).iter().map(profile_json).collect::<Vec<_>>(),
            "contacts": db.all("select * from memory where tier='contact' and coalesce(archived_at,0)=0 order by key limit 200", &[]).iter().map(contact_json).collect::<Vec<_>>(),
            "playbooks": db.all("select * from memory where tier='playbook' and coalesce(archived_at,0)=0 order by fails asc, uses desc limit 200", &[]).iter().map(playbook_json).collect::<Vec<_>>()
        })),
        other => Err(format!("Unknown memory tier '{other}'.")),
    }
}

#[cfg(test)]
mod tests;
