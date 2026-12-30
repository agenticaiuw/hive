use super::archive_row;
use super::fts::{fts_body, index_row};
use super::provenance::build_origin;
use super::redaction::{contact_json, looks_like_secret, meta_obj};
use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub fn norm_phone(raw: &str) -> String {
    let d: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() > 10 { d[d.len() - 10..].to_string() } else { d }
}

pub fn contact_aliases(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<String>, s: &str| { let t = s.trim().to_ascii_lowercase(); if t.chars().count() >= 3 && !out.contains(&t) { out.push(t); } };
    push(&mut out, name);
    if let (Some(a), Some(b)) = (name.find('('), name.rfind(')')) { if a < b { push(&mut out, &name[..a]); push(&mut out, &name[a + 1..b]); } }
    out
}

pub fn canonical_org(raw: &str, known: &[String]) -> String {
    let clean = raw.trim().replace(['–', '—'], "-");
    if clean.is_empty() { return String::new(); }
    if let Some((base, _)) = clean.split_once('(') {
        let b = base.trim();
        if !b.is_empty() { if let Some(k) = known.iter().find(|x| x.eq_ignore_ascii_case(b)) { return k.clone(); } }
    }
    known.iter().find(|x| x.eq_ignore_ascii_case(&clean)).cloned().unwrap_or(clean)
}

fn contacts_match(na: &str, ea: &str, pa: &str, nb: &str, eb: &str, pb: &str) -> bool {
    if !ea.is_empty() && ea.eq_ignore_ascii_case(eb) { return true; }
    let (da, db) = (norm_phone(pa), norm_phone(pb));
    if da.len() >= 9 && da == db { return true; }
    if na.eq_ignore_ascii_case(nb) { return true; }
    let (aa, ab) = (contact_aliases(na), contact_aliases(nb));
    aa.iter().any(|x| x.chars().count() >= 4 && ab.iter().any(|y| y == x))
}

fn known_orgs(db: &Db) -> Vec<String> {
    let mut orgs: Vec<String> = db.all("select meta from memory where tier='contact' and coalesce(archived_at,0)=0", &[])
        .into_iter().map(|r| s(&meta_obj(&r)["org"]).trim().replace(['–', '—'], "-")).filter(|o| !o.is_empty()).collect();
    orgs.sort_by_key(|o| o.len()); orgs.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    orgs
}

pub fn merge_contacts(db: &Db, keep_id: i64, drop_id: i64) -> Result<Value, String> {
    if keep_id <= 0 || drop_id <= 0 || keep_id == drop_id { return Err("Give two distinct contact ids.".into()); }
    let ka = db.get("select * from memory where id=? and tier='contact'", args!(keep_id)).ok_or("Primary contact not found.")?;
    let da = db.get("select * from memory where id=? and tier='contact'", args!(drop_id)).ok_or("Duplicate contact not found.")?;
    let (mut km, dm) = (meta_obj(&ka), meta_obj(&da));
    if !km.is_object() { km = json!({}); }
    let best = |a: String, b: String| if b.trim().len() > a.trim().len() { b.trim().to_string() } else { a.trim().to_string() };
    let (name, rel, na, nb) = (best(s(&ka["key"]), s(&da["key"])), best(s(&ka["title"]), s(&da["title"])), s(&ka["value"]), s(&da["value"]));
    let notes = if na.is_empty() { nb } else if nb.is_empty() || na.to_ascii_lowercase().contains(&nb.to_ascii_lowercase()) { na } else if nb.to_ascii_lowercase().contains(&na.to_ascii_lowercase()) { nb } else { short(&format!("{na} · {nb}"), 400) };
    for k in ["email", "phone"] { if s(&km[k]).is_empty() && !s(&dm[k]).is_empty() { km[k] = dm[k].clone(); } }
    let org = canonical_org(&best(s(&km["org"]), s(&dm["org"])), &known_orgs(db));
    if !org.is_empty() { km["org"] = json!(org); }
    if dm["pinned"] == true { km["pinned"] = json!(true); }
    let acks = ka["acks"].as_i64().unwrap_or(0) + da["acks"].as_i64().unwrap_or(0);
    db.run("update memory set key=?, title=?, value=?, meta=?, acks=?, updated=? where id=?", args!(name, rel, notes, km.to_string(), acks, now(), keep_id));
    archive_row(db, drop_id, keep_id, "merged duplicate contact")?;
    let raw = db.get("select * from memory where id=?", args!(keep_id)).unwrap_or(json!({"id":keep_id}));
    index_row(db, "contact", &keep_id.to_string(), &s(&raw["key"]), &fts_body(&raw));
    Ok(contact_json(&raw))
}

pub fn dedup_contacts_and_orgs(db: &Db) -> (usize, usize) {
    let (mut merged, mut orgs_fixed) = (0usize, 0usize);
    let rows = db.all("select * from memory where tier='contact' and coalesce(archived_at,0)=0 order by coalesce(acks,0) desc, length(value) desc, id asc", &[]);
    let mut kept: Vec<(i64, String, String, String)> = Vec::new();
    for r in rows {
        let (id, name, m) = (r["id"].as_i64().unwrap_or(0), s(&r["key"]), meta_obj(&r));
        let (em, ph) = (s(&m["email"]), s(&m["phone"]));
        if let Some(&(kid, _, _, _)) = kept.iter().find(|(_, kn, ke, kp)| contacts_match(kn, ke, kp, &name, &em, &ph)) {
            if merge_contacts(db, kid, id).is_ok() { merged += 1; }
        } else { kept.push((id, name, em, ph)); }
    }
    let orgs = known_orgs(db);
    for r in db.all("select id, meta from memory where tier='contact' and coalesce(archived_at,0)=0", &[]) {
        let mut m = meta_obj(&r);
        let cur = s(&m["org"]);
        if cur.is_empty() { continue; }
        let canon = canonical_org(&cur, &orgs);
        if canon != cur && !canon.is_empty() {
            if !m.is_object() { m = json!({}); }
            m["org"] = json!(canon);
            db.run("update memory set meta=?, updated=? where id=?", args!(m.to_string(), now(), r["id"].as_i64().unwrap_or(0)));
            orgs_fixed += 1;
        }
    }
    (merged, orgs_fixed)
}

pub fn update_entry(db: &Db, id: i64, patch: &Value) -> Result<Value, String> {
    let row = db.get("select * from memory where id=?", args!(id)).ok_or_else(|| format!("No memory #{id}."))?;
    let tier = s(&row["tier"]);
    let mut m = meta_obj(&row);
    if !m.is_object() { m = json!({}); }
    let (mut key, mut title, mut val) = (s(&row["key"]), s(&row["title"]), s(&row["value"]));
    if let Some(v) = patch["key"].as_str().or_else(|| patch["name"].as_str()).map(str::trim).filter(|x| !x.is_empty()) { key = v.into(); }
    if let Some(v) = patch["title"].as_str().or_else(|| patch["relation"].as_str()).map(str::trim) { title = v.into(); }
    if let Some(v) = patch["value"].as_str().or_else(|| patch["notes"].as_str()).or_else(|| patch["steps"].as_str()).map(str::trim) { val = short(v, 1200); }
    for (k, v) in [("key", &key), ("title", &title), ("value", &val)] { if looks_like_secret(k, v) { return Err("Refused to store a secret in Knowledge Base.".into()); } }
    for mk in ["category", "email", "phone", "org", "selectors"] {
        if let Some(v) = patch[mk].as_str() {
            if looks_like_secret(mk, v) { return Err("Refused to store a secret in Knowledge Base.".into()); }
            m[mk] = json!(if mk == "org" { canonical_org(v, &known_orgs(db)) } else { v.trim().to_string() });
        }
    }
    if let Some(p) = patch["pinned"].as_bool() { m["pinned"] = json!(p); if p { m["hidden"] = json!(false); } }
    if let Some(h) = patch["hidden"].as_bool() { m["hidden"] = json!(h); if h { m["pinned"] = json!(false); } }
    db.run("update memory set key=?, title=?, value=?, meta=?, updated=? where id=?", args!(key, title, val, m.to_string(), now(), id));
    let fresh = db.get("select * from memory where id=?", args!(id)).unwrap_or(row);
    let rid = if tier == "profile" { s(&fresh["key"]) } else { id.to_string() };
    index_row(db, &tier, &rid, &s(&fresh["key"]), &fts_body(&fresh));
    Ok(match tier.as_str() { "contact" => contact_json(&fresh), _ => json!({"ok": true, "id": id}) })
}

pub fn save_contact(db: &Db, a: &Value) -> Result<Value, String> {
    let name = s(&a["name"]).trim().to_string();
    if name.is_empty() { return Err("Give the contact's name.".into()); }
    let orgs = known_orgs(db);
    let (rel, email, phone, org, notes) = (s(&a["relation"]).trim().to_string(), s(&a["email"]).trim().to_string(), s(&a["phone"]).trim().to_string(), canonical_org(&s(&a["org"]), &orgs), short(s(&a["notes"]).trim(), 400));
    for (k, v) in [("name", &name), ("relation", &rel), ("email", &email), ("phone", &phone), ("org", &org), ("notes", &notes)] {
        if looks_like_secret(k, v) { return Err("Refused to store a secret or card in contacts.".into()); }
    }
    let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
        db.all("select id, key, meta from memory where tier='contact' and coalesce(archived_at,0)=0", &[])
            .into_iter().find(|r| { let m = meta_obj(r); contacts_match(&s(&r["key"]), &s(&m["email"]), &s(&m["phone"]), &name, &email, &phone) })
            .and_then(|r| r["id"].as_i64())
    });
    let id = if let Some(id) = existing {
        let cur_row = db.get("select * from memory where id=? and tier='contact'", args!(id)).unwrap_or(json!({}));
        let cur = contact_json(&cur_row);
        let mut m = meta_obj(&cur_row);
        if !m.is_object() { m = json!({}); }
        let pick = |new: &str, old: &Value| if new.is_empty() { s(old) } else { new.to_string() };
        let keep_name = if name.len() >= s(&cur["name"]).len() { name } else { s(&cur["name"]) };
        let keep_notes = if notes.is_empty() { s(&cur["notes"]) } else if s(&cur["notes"]).len() > notes.len() * 2 { s(&cur["notes"]) } else { notes.clone() };
        m["email"] = json!(pick(&email, &cur["email"])); m["phone"] = json!(pick(&phone, &cur["phone"]));
        m["org"] = json!(canonical_org(&pick(&org, &cur["org"]), &orgs));
        m["_origin"] = build_origin(db, a, &m["_origin"], &keep_notes);
        db.run("update memory set key=?, title=?, value=?, meta=?, updated=? where id=?", args!(keep_name, pick(&rel, &cur["relation"]), keep_notes, m.to_string(), now(), id));
        id
    } else {
        let origin = build_origin(db, a, &Value::Null, &notes);
        db.run("insert into memory(tier, key, title, value, meta, updated) values('contact',?,?,?,?,?)", args!(name, rel, notes, json!({"email":email,"phone":phone,"org":org,"_origin":origin}).to_string(), now()))
    };
    let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
    index_row(db, "contact", &id.to_string(), &s(&raw["key"]), &fts_body(&raw));
    Ok(contact_json(&raw))
}
