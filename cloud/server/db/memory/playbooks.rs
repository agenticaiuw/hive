use super::fts::{fts_body, index_row};
use super::provenance::build_origin;
use super::redaction::{looks_like_secret, meta_obj, normalize_host, playbook_json};
use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub const STALE_FAILS: i64 = 2;

pub fn save_playbook(db: &Db, a: &Value) -> Result<Value, String> {
    let host = normalize_host(&s(&a["host"]));
    if host.is_empty() {
        return Err("Give the playbook's site host.".into());
    }
    let (title, steps, selectors) = (
        short(s(&a["title"]).trim(), 120),
        short(s(&a["steps"]).trim(), 1200),
        short(s(&a["selectors"]).trim(), 600),
    );
    if steps.is_empty() && selectors.is_empty() {
        return Err("Give verified steps or stable selectors.".into());
    }
    if selectors.to_ascii_lowercase().contains("data-hive") || steps.to_ascii_lowercase().contains("data-hive") {
        return Err("Store stable CSS/ARIA/URL patterns, never transient data-hive indices.".into());
    }
    if looks_like_secret("steps", &steps) || looks_like_secret("selectors", &selectors) {
        return Err("Refused to store a secret in a playbook.".into());
    }
    let ts = now();
    let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
        db.get("select id from memory where tier='playbook' and key=? and lower(title)=lower(?)", args!(host, title)).and_then(|r| r["id"].as_i64())
    });
    let prev_o = existing.and_then(|id| db.get("select meta from memory where id=?", args!(id))).map(|r| meta_obj(&r)["_origin"].clone()).unwrap_or(Value::Null);
    let meta = json!({"selectors":selectors,"_origin":build_origin(db, a, &prev_o, &steps)}).to_string();
    let id = if let Some(id) = existing {
        db.run(
            "update memory set key=?, title=?, value=?, meta=?, fails=0, verified_at=?, updated=? where id=?",
            args!(host, title, steps, meta, ts, ts, id),
        );
        id
    } else {
        db.run("insert into memory(tier, key, title, value, meta, uses, fails, verified_at, updated) values('playbook',?,?,?,?,0,0,?,?)", args!(host, title, steps, meta, ts, ts))
    };
    let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
    index_row(db, "playbook", &id.to_string(), &s(&raw["key"]), &fts_body(&raw));
    Ok(playbook_json(&raw))
}

pub fn report_playbook(db: &Db, id: i64, ok: bool) -> Result<String, String> {
    if id <= 0 || db.get("select 1 from memory where id=? and tier='playbook'", args!(id)).is_none() {
        return Err(format!("No playbook #{id}."));
    }
    let ts = now();
    if ok {
        db.run("update memory set uses=uses+1, acks=coalesce(acks,0)+1, fails=0, last_ack=?, verified_at=?, updated=? where id=?", args!(ts, ts, ts, id));
        if let Some(row) = db.get("select * from memory where id=?", args!(id)) {
            crate::db::embeddings::index_memory_row(db, &row);
        }
        Ok(format!("Playbook #{id} verified."))
    } else {
        db.run("update memory set fails=fails+1, updated=? where id=?", args!(ts, id));
        let fails =
            db.get("select fails from memory where id=?", args!(id)).and_then(|r| r["fails"].as_i64()).unwrap_or(1);
        if fails >= STALE_FAILS {
            crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_MEMORY, &format!("mem:{id}"));
        }
        Ok(if fails >= STALE_FAILS {
            format!("Playbook #{id} marked stale ({fails} failures).")
        } else {
            format!("Recorded failure on playbook #{id} ({fails}/{STALE_FAILS}).")
        })
    }
}

pub fn playbooks_for_host(db: &Db, host_or_url: &str) -> Vec<Value> {
    let h = normalize_host(host_or_url);
    if h.is_empty() {
        return vec![];
    }
    db.all(
        "select * from memory where tier='playbook' and fails < ? order by uses desc, verified_at desc",
        args!(STALE_FAILS),
    )
    .into_iter()
    .filter(|p| {
        let ph = s(&p["key"]);
        !ph.is_empty() && (h == ph || h.ends_with(&format!(".{ph}")))
    })
    .take(3)
    .map(|r| playbook_json(&r))
    .collect()
}

pub fn format_playbooks_hint(rows: &[Value]) -> String {
    let mut out = String::new();
    for p in rows {
        let t = s(&p["title"]);
        out.push_str(&if t.is_empty() {
            format!("[Playbook #{} for {}]", p["id"], s(&p["host"]))
        } else {
            format!("[Playbook #{} for {}: {t}]", p["id"], s(&p["host"]))
        });
        if !s(&p["steps"]).is_empty() {
            out.push_str(&format!("\n  Steps: {}", short(&s(&p["steps"]), 320)));
        }
        if !s(&p["selectors"]).is_empty() {
            out.push_str(&format!("\n  Selectors: {}", short(&s(&p["selectors"]), 200)));
        }
        out.push('\n');
    }
    short(out.trim_end(), 1000)
}

pub fn action_default_summary(d: &Value) -> String {
    let val = |k: &str| match &d[k] {
        Value::String(t) => t.trim().to_string(),
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::trim)).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "),
        Value::Object(m) if !m.is_empty() => short(&d[k].to_string(), 140),
        _ => String::new(),
    };
    let mut parts: Vec<String> = ["entity", "platform", "items_or_params", "items", "modifiers", "summary"]
        .into_iter().map(val).filter(|x| !x.is_empty()).collect();
    if let Some(n) = d["evidence_count"].as_i64().filter(|&n| n > 0) { parts.push(format!("{n}×")); }
    if parts.is_empty() { short(&d.to_string(), 200) } else { short(&parts.join(" · "), 220) }
}
