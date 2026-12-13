use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub const STALE_FAILS: i64 = 2;

pub fn normalize_host(raw: &str) -> String {
    let t = raw.trim().to_ascii_lowercase();
    let h = t.split_once("://").map(|(_, r)| r).unwrap_or(&t).split(['/', '?', '#']).next().unwrap_or("");
    h.rsplit('@')
        .next()
        .unwrap_or(h)
        .split(':')
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .trim_matches('.')
        .into()
}

pub fn extract_hosts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let c = tok.trim_matches(|ch: char| {
            matches!(ch, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"' | '\'' | '.')
        });
        let cand = if c.contains("://") {
            normalize_host(c)
        } else if c.contains('.') && !c.contains('@') && !c.starts_with('/') {
            let h = normalize_host(c);
            let ps: Vec<&str> = h.split('.').collect();
            if ps.len() >= 2
                && ps
                    .last()
                    .is_some_and(|t| (2..=8).contains(&t.len()) && t.chars().all(|x| x.is_ascii_alphabetic()))
                && ps.iter().all(|p| !p.is_empty() && p.chars().all(|x| x.is_ascii_alphanumeric() || x == '-'))
            {
                h
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        if !cand.is_empty() && !out.contains(&cand) {
            out.push(cand);
        }
    }
    out
}

pub fn looks_like_secret(key: &str, value: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "password",
        "passwd",
        "passcode",
        "cvv",
        "cvc",
        "pin",
        "secret",
        "api_key",
        "apikey",
        "access_token",
        "refresh_token",
        "auth_token",
        "ssn",
        "card_number",
        "credit_card",
    ];
    const PRES: &[&str] =
        &["sk-", "sk_live_", "sk_test_", "ghp_", "gho_", "ghu_", "ghs_", "xoxb-", "xoxp-", "AIza", "AKIA"];
    if KEYS.iter().any(|sk| k == *sk || k.ends_with(&format!("_{sk}"))) || value.contains("PRIVATE KEY-----") {
        return true;
    }
    if value.split_whitespace().any(|tok| {
        let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
        PRES.iter().any(|p| t.starts_with(p) && t.len() >= p.len() + 12)
    }) {
        return true;
    }
    let luhn = |r: &str| {
        let d: Vec<u32> = r.chars().filter_map(|c| c.to_digit(10)).collect();
        (13..=19).contains(&d.len())
            && d.iter()
                .rev()
                .enumerate()
                .map(|(i, &x)| {
                    if i % 2 == 1 {
                        let y = x * 2;
                        if y > 9 {
                            y - 9
                        } else {
                            y
                        }
                    } else {
                        x
                    }
                })
                .sum::<u32>()
                % 10
                == 0
    };
    let mut run = String::new();
    for c in value.chars() {
        if c.is_ascii_digit() || matches!(c, ' ' | '-') {
            run.push(c);
        } else {
            if luhn(&run) {
                return true;
            }
            run.clear();
        }
    }
    luhn(&run)
}

fn fts_query(raw: &str) -> String {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(12)
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn index_row(db: &Db, tier: &str, ref_id: &str, key_or_host: &str, body: &str) {
    db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, ref_id));
    db.run(
        "insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)",
        args!(tier, ref_id, key_or_host, body),
    );
}

fn meta_obj(r: &Value) -> Value {
    serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}))
}
fn contact_json(r: &Value) -> Value {
    let m = meta_obj(r);
    json!({"id":r["id"],"name":r["key"],"relation":r["title"],"email":m["email"].as_str().unwrap_or(""),"phone":m["phone"].as_str().unwrap_or(""),"org":m["org"].as_str().unwrap_or(""),"notes":r["value"],"updated":r["updated"]})
}
fn playbook_json(r: &Value) -> Value {
    let m = meta_obj(r);
    json!({"id":r["id"],"host":r["key"],"title":r["title"],"steps":r["value"],"selectors":m["selectors"].as_str().unwrap_or(""),"uses":r["uses"],"fails":r["fails"],"verified_at":r["verified_at"],"updated":r["updated"]})
}
fn fts_body(r: &Value) -> String {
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
        .all("select * from memory", &[])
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

pub fn save_profile(db: &Db, key: &str, value: &str) -> Result<String, String> {
    let (k, v) = (key.trim(), value.trim());
    if k.is_empty() || v.is_empty() {
        return Err("Give both key and value.".into());
    }
    if looks_like_secret(k, v) {
        return Err("Refused to store a secret or card in plain memory; use the encrypted credential vault (hive-cred).".into());
    }
    if let Some(id) =
        db.get("select id from memory where tier='profile' and key=?", args!(k)).and_then(|r| r["id"].as_i64())
    {
        db.run("update memory set value=?, updated=? where id=?", args!(v, now(), id));
    } else {
        db.run("insert into memory(tier, key, value, updated) values('profile',?,?,?)", args!(k, v, now()));
    }
    index_row(db, "profile", k, k, v);
    Ok("Saved.".into())
}

pub fn save_contact(db: &Db, a: &Value) -> Result<Value, String> {
    let name = s(&a["name"]).trim().to_string();
    if name.is_empty() {
        return Err("Give the contact's name.".into());
    }
    let (rel, email, phone, org, notes) = (
        s(&a["relation"]).trim().into(),
        s(&a["email"]).trim().into(),
        s(&a["phone"]).trim().into(),
        s(&a["org"]).trim().into(),
        short(s(&a["notes"]).trim(), 400),
    );
    for (k, v) in [
        ("name", &name),
        ("relation", &rel),
        ("email", &email),
        ("phone", &phone),
        ("org", &org),
        ("notes", &notes),
    ] {
        if looks_like_secret(k, v) {
            return Err("Refused to store a secret or card in contacts.".into());
        }
    }
    let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
        db.get("select id from memory where tier='contact' and lower(key)=lower(?)", args!(name))
            .and_then(|r| r["id"].as_i64())
    });
    let id = if let Some(id) = existing {
        let cur = db
            .get("select * from memory where id=? and tier='contact'", args!(id))
            .map(|r| contact_json(&r))
            .unwrap_or(json!({}));
        let pick = |new: &str, old: &Value| if new.is_empty() { s(old) } else { new.to_string() };
        let meta = json!({"email":pick(&email,&cur["email"]),"phone":pick(&phone,&cur["phone"]),"org":pick(&org,&cur["org"])}).to_string();
        db.run(
            "update memory set key=?, title=?, value=?, meta=?, updated=? where id=?",
            args!(name, pick(&rel, &cur["relation"]), pick(&notes, &cur["notes"]), meta, now(), id),
        );
        id
    } else {
        db.run(
            "insert into memory(tier, key, title, value, meta, updated) values('contact',?,?,?,?,?)",
            args!(name, rel, notes, json!({"email":email,"phone":phone,"org":org}).to_string(), now()),
        )
    };
    let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
    index_row(db, "contact", &id.to_string(), &s(&raw["key"]), &fts_body(&raw));
    Ok(contact_json(&raw))
}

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
    let (ts, meta) = (now(), json!({"selectors":selectors}).to_string());
    let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
        db.get(
            "select id from memory where tier='playbook' and key=? and lower(title)=lower(?)",
            args!(host, title),
        )
        .and_then(|r| r["id"].as_i64())
    });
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
        db.run("update memory set uses=uses+1, fails=0, verified_at=?, updated=? where id=?", args!(ts, ts, id));
        Ok(format!("Playbook #{id} verified."))
    } else {
        db.run("update memory set fails=fails+1, updated=? where id=?", args!(ts, id));
        let fails =
            db.get("select fails from memory where id=?", args!(id)).and_then(|r| r["fails"].as_i64()).unwrap_or(1);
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

pub fn search(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
    let (limit, tier, fq) = (limit.clamp(1, 25), tier.trim().to_ascii_lowercase(), fts_query(query));
    if fq.is_empty() {
        return vec![];
    }
    let scan = (limit * 3).min(100);
    let hits = if tier.is_empty() {
        db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? order by score limit ?", args!(fq, scan))
    } else {
        db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? and tier=? order by score limit ?", args!(fq, tier, scan))
    };
    hits.into_iter()
        .filter_map(|h| {
            let rid = s(&h["ref_id"]);
            match s(&h["tier"]).as_str() {
                "profile" => Some(json!({"tier":"profile","key":h["key_or_host"],"value":h["body"]})),
                "contact" => db
                    .get("select * from memory where id=? and tier='contact'", args!(rid.parse::<i64>().unwrap_or(0)))
                    .map(|r| {
                        let mut c = contact_json(&r);
                        c["tier"] = json!("contact");
                        c
                    }),
                "playbook" => db
                    .get(
                        "select * from memory where id=? and tier='playbook' and fails < ?",
                        args!(rid.parse::<i64>().unwrap_or(0), STALE_FAILS),
                    )
                    .map(|r| {
                        let mut p = playbook_json(&r);
                        p["tier"] = json!("playbook");
                        p
                    }),
                _ => Some(h),
            }
        })
        .take(limit as usize)
        .collect()
}

pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
    match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
        "" | "search" if !s(&a["query"]).trim().is_empty() => {
            Ok(json!({"results": search(db, &s(&a["query"]), &s(&a["tier"]), a["limit"].as_i64().unwrap_or(10))}))
        }
        "" | "search" | "get" | "list" => {
            get(db, &s(&a["tier"]), &s(&a["key"]), &s(&a["host"]), a["id"].as_i64().unwrap_or(0))
        }
        "save_profile" => save_profile(db, &s(&a["key"]), &s(&a["value"])).map(|m| json!({"ok":true,"message":m})),
        "save_contact" => save_contact(db, a).map(|row| json!({"ok":true,"contact":row})),
        "save_playbook" => save_playbook(db, a).map(|row| json!({"ok":true,"playbook":row})),
        "report_playbook" => report_playbook(db, a["id"].as_i64().unwrap_or(0), a["ok"].as_bool().unwrap_or(true))
            .map(|m| json!({"ok":true,"message":m})),
        "delete" => {
            let tier = s(&a["tier"]).trim().to_ascii_lowercase();
            match tier.as_str() {
                "profile" => {
                    let k = s(&a["key"]).trim().to_string();
                    if k.is_empty() {
                        return Err("Give key.".into());
                    }
                    db.run("delete from memory where tier='profile' and key=?", args!(k));
                    db.run("delete from memory_fts where tier='profile' and ref_id=?", args!(k));
                    Ok(json!({"ok":true,"deleted":k}))
                }
                "contact" | "playbook" => {
                    let id = a["id"]
                        .as_i64()
                        .filter(|i| *i > 0)
                        .or_else(|| {
                            (tier == "contact")
                                .then(|| {
                                    db.get(
                                        "select id from memory where tier='contact' and lower(key)=lower(?)",
                                        args!(s(&a["name"]).trim()),
                                    )
                                    .and_then(|r| r["id"].as_i64())
                                })
                                .flatten()
                        })
                        .ok_or("Give id or name.")?;
                    db.run("delete from memory where id=? and tier=?", args!(id, tier));
                    db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, id.to_string()));
                    Ok(json!({"ok":true,"deleted":id}))
                }
                other => Err(format!("Unknown memory tier '{other}'.")),
            }
        }
        other => Err(format!("Unknown memory action '{other}'.")),
    }
}

fn get(db: &Db, tier: &str, key: &str, host: &str, id: i64) -> Result<Value, String> {
    let (k, h) = (key.trim(), host.trim());
    match tier.trim().to_ascii_lowercase().as_str() {
        "profile" => Ok(
            json!({"profile": if k.is_empty() { db.all("select key, value, updated from memory where tier='profile' order by key", &[]) } else { db.all("select key, value, updated from memory where tier='profile' and key=?", args!(k)) }}),
        ),
        "contact" => {
            let rows = if id > 0 {
                db.all("select * from memory where id=? and tier='contact'", args!(id))
            } else if !k.is_empty() {
                db.all(
                    "select * from memory where tier='contact' and lower(key) like lower(?) order by key",
                    args!(format!("%{k}%")),
                )
            } else {
                db.all("select * from memory where tier='contact' order by key limit 50", &[])
            };
            Ok(json!({"contacts": rows.iter().map(contact_json).collect::<Vec<_>>()}))
        }
        "playbook" => {
            if !h.is_empty() && id <= 0 {
                return Ok(json!({"playbooks": playbooks_for_host(db, h)}));
            }
            let rows = if id > 0 {
                db.all("select * from memory where id=? and tier='playbook'", args!(id))
            } else {
                db.all("select * from memory where tier='playbook' order by fails asc, uses desc, updated desc limit 50", &[])
            };
            Ok(json!({"playbooks": rows.iter().map(playbook_json).collect::<Vec<_>>()}))
        }
        "" if !k.is_empty() => {
            Ok(json!({"profile": db.all("select key, value from memory where tier='profile' and key=?", args!(k))}))
        }
        "" if !h.is_empty() => Ok(json!({"playbooks": playbooks_for_host(db, h)})),
        "" => Ok(json!({
            "profile": db.all("select key, value from memory where tier='profile' order by key", &[]),
            "contacts": db.all("select * from memory where tier='contact' order by key limit 30", &[]).iter().map(contact_json).collect::<Vec<_>>(),
            "playbooks": db.all("select * from memory where tier='playbook' order by fails asc, uses desc limit 30", &[]).iter().map(playbook_json).collect::<Vec<_>>()
        })),
        other => Err(format!("Unknown memory tier '{other}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks_secrets_and_payment_cards() {
        assert!(
            looks_like_secret("password", "x")
                && looks_like_secret("wifi_passcode", "1234")
                && looks_like_secret("token", "sk-abcdefghijklmnopqrstuvwxyz1234")
                && looks_like_secret("note", "my card is 4111 1111 1111 1111")
        );
        assert!(
            !looks_like_secret("phone", "608-555-0199")
                && !looks_like_secret("home_address", "123 Main St, Madison WI 53703")
        );
    }
    #[test]
    fn fts_search_across_all_tiers_and_stale_playbook_suppression() {
        let db = Db::open(":memory:");
        save_profile(&db, "home_address", "123 State St, Madison WI").unwrap();
        assert!(save_profile(&db, "api_key", "sk-abcdefghijklmnopqrstuvwxyz1234").is_err());
        assert_eq!(
            save_contact(
                &db,
                &json!({"name":"Alex Chen","relation":"advisor","email":"alex@example.edu","org":"UW Madison"})
            )
            .unwrap()["relation"],
            "advisor"
        );
        assert!(save_playbook(
            &db,
            &json!({"host":"canvas.wisc.edu","title":"Submit","steps":"click [data-hive=4]"})
        )
        .is_err());
        let p = save_playbook(&db, &json!({"host":"https://www.canvas.wisc.edu/courses","title":"Check assignments","steps":"Open /courses then Upcoming","selectors":"a[href*='/assignments']"})).unwrap();
        let pid = p["id"].as_i64().unwrap();
        assert_eq!(p["host"], "canvas.wisc.edu");
        let hits = search(&db, "Madison", "", 10);
        assert!(
            hits.iter().any(|h| h["tier"] == "profile" && h["key"] == "home_address")
                && hits.iter().any(|h| h["tier"] == "contact" && h["name"] == "Alex Chen")
        );
        assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 1);
        assert_eq!(playbooks_for_host(&db, "https://sub.canvas.wisc.edu/x").len(), 1);
        report_playbook(&db, pid, false).unwrap();
        assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
        report_playbook(&db, pid, false).unwrap();
        assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 0);
        assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 0);
        report_playbook(&db, pid, true).unwrap();
        assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
        assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 1);
        // Count-preserving drift in memory_fts must be detected and repaired by sync_fts.
        db.run("update memory set value='999 Oak Rd, Madison WI' where tier='profile' and key='home_address'", &[]);
        sync_fts(&db);
        assert!(search(&db, "999 Oak", "profile", 5).iter().any(|h| h["key"] == "home_address"));
    }
}
