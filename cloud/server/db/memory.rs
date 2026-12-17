use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub const STALE_FAILS: i64 = 2;

pub fn normalize_host(raw: &str) -> String {
    let t = raw.trim();
    let after_scheme = t.split_once("://").map(|(_, r)| r).unwrap_or(t);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    hive_protocol::normalize_host(host_port).trim_matches('.').into()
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

pub const SECRET_PREFIXES: &[&str] =
    &["sk-", "sk_live_", "sk_test_", "ghp_", "gho_", "ghu_", "ghs_", "xoxb-", "xoxp-", "aiza", "akia"];

pub fn secret_token_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if i == 0 || b[i - 1].is_ascii_whitespace() || b"=:\"',;()[]{}<>/".contains(&b[i - 1]) {
            if let Some(p) = SECRET_PREFIXES.iter().find(|p| s.get(i..i + p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p))) {
                let mut e = i + p.len();
                while e < b.len() && (b[e].is_ascii_alphanumeric() || b"_-.".contains(&b[e])) { e += 1; }
                while e > i + p.len() && matches!(b[e - 1], b'.' | b'-') { e -= 1; }
                if e - i >= p.len() + 8 { out.push((i, e)); i = e; continue; }
            }
        }
        i += 1;
    }
    out
}

pub fn url_cred_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut pos) = (s.as_bytes(), Vec::new(), 0);
    while let Some(rel) = s[pos..].find("://") {
        let (as_, mut ae) = (pos + rel + 3, pos + rel + 3);
        while ae < b.len() && !b[ae].is_ascii_whitespace() && !b"/?#\"'<>)]}".contains(&b[ae]) { ae += 1; }
        if pos + rel > 0 && b[pos + rel - 1].is_ascii_alphanumeric() {
            if let Some(at) = s[as_..ae].find('@') {
                let (ui, host) = (&s[as_..as_ + at], &s[as_ + at + 1..ae]);
                if !host.is_empty() && ui.split_once(':').is_some_and(|(u, p)| !u.is_empty() && !p.is_empty()) {
                    out.push((as_, as_ + at));
                }
            }
        }
        pos = ae.max(as_);
    }
    out
}

fn is_card_iin(d: &[u8]) -> bool {
    let n = d.len();
    if !(13..=19).contains(&n) { return false; }
    let p2 = (d[0] - b'0') as u16 * 10 + (d[1] - b'0') as u16;
    let p3 = p2 * 10 + (d[2] - b'0') as u16;
    let p4 = p3 * 10 + (d[3] - b'0') as u16;
    match d[0] {
        b'4' => matches!(n, 13 | 16 | 19),
        b'5' => ((51..=55).contains(&p2) && n == 16) || p2 == 50 || (56..=58).contains(&p2),
        b'2' => (2221..=2720).contains(&p4) && n == 16,
        b'3' => ((p2 == 34 || p2 == 37) && n == 15)
            || ((3528..=3589).contains(&p4) && (16..=19).contains(&n))
            || (((300..=305).contains(&p3) || p4 == 3095 || matches!(p2, 36 | 38 | 39)) && (14..=19).contains(&n)),
        b'6' => ((p4 == 6011 || (644..=649).contains(&p3) || p2 == 65) && (16..=19).contains(&n))
            || (p2 == 62 && (16..=19).contains(&n))
            || p2 == 67,
        _ => false,
    }
}

pub fn luhn_pan_spans(s: &str) -> Vec<(usize, usize)> {
    let is_luhn = |d: &[u8]| is_card_iin(d) && d.iter().rev().enumerate().map(|(i, &x)| { let v = (x - b'0') as u32; if i % 2 == 1 { let y = v * 2; if y > 9 { y - 9 } else { y } } else { v } }).sum::<u32>() % 10 == 0;
    let (b, mut g, mut out, mut i) = (s.as_bytes(), Vec::new(), Vec::new(), 0);
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() { i += 1; }
            if !((st > 0 && b[st - 1].is_ascii_alphabetic()) || (i < b.len() && b[i].is_ascii_alphabetic())) { g.push((st, i)); }
        } else { i += 1; }
    }
    let mut k = 0;
    while k < g.len() {
        let (gs, ge) = g[k];
        if (13..=19).contains(&(ge - gs)) && is_luhn(&b[gs..ge]) { out.push((gs, ge)); k += 1; continue; }
        let mut hit = None;
        if k + 2 < g.len() && (3..=6).contains(&(ge - gs)) && g[k + 1].0 == ge + 1 && matches!(b[ge], b' ' | b'-' | b'.') {
            let (sep, mut d, mut j) = (b[ge], b[gs..ge].to_vec(), k + 1);
            while j < g.len() && j - k < 5 && g[j].0 == g[j - 1].1 + 1 && b[g[j - 1].1] == sep && (1..=6).contains(&(g[j].1 - g[j].0)) {
                d.extend_from_slice(&b[g[j].0..g[j].1]);
                if j - k >= 2 && (13..=19).contains(&d.len()) && is_luhn(&d) { hit = Some((j, g[j].1)); break; }
                if g[j].1 - g[j].0 < 3 { break; }
                j += 1;
            }
        }
        if let Some((ej, eb)) = hit { out.push((gs, eb)); k = ej + 1; } else { k += 1; }
    }
    out
}

pub fn looks_like_secret(key: &str, value: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    const KEYS: &[&str] = &["password", "passwd", "passcode", "cvv", "cvc", "pin", "secret", "api_key", "apikey", "access_token", "refresh_token", "auth_token", "ssn", "card_number", "credit_card"];
    KEYS.iter().any(|sk| k == *sk || k.ends_with(&format!("_{sk}")))
        || value.contains("PRIVATE KEY-----")
        || !secret_token_spans(value).is_empty()
        || !url_cred_spans(value).is_empty()
        || !luhn_pan_spans(value).is_empty()
}

pub(crate) fn fts_query(raw: &str, allow_dash: bool) -> String {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && !(allow_dash && c == '-'))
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

pub const KB_CATEGORIES: &[&str] = &["operating_style", "commitments", "environment", "people_orgs", "biography", "habits_prefs"];

/// Validate an operational memory category (never guess via hardcoded keyword tables).
pub fn classify_category(_key: &str, _value: &str, explicit: &str) -> &'static str {
    let ex = explicit.trim().to_ascii_lowercase();
    KB_CATEGORIES.iter().copied().find(|&c| c == ex).unwrap_or("habits_prefs")
}

fn default_stability(cat: &str) -> f64 { match cat { "operating_style" | "biography" | "people_orgs" => 120.0, "commitments" => 14.0, "environment" => 60.0, _ => 45.0 } }

/// ACT-R base-level activation + Ebbinghaus retrievability + Beta-smoothed utility (active acks only).
pub fn utility_metrics(acks: i64, exposures: i64, helpful: i64, fails: i64, last_ack: i64, updated: i64, ack_ts: &[i64], stability: f64, now_ms: i64) -> (f64, f64, f64, f64) {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let u = (acks.max(0) as f64 + 1.0) / (exposures.max(0) as f64 + 5.0);
    let e = (helpful.max(0) as f64 - fails.max(0) as f64) / (helpful.max(0) as f64 + fails.max(0) as f64 + 2.0);
    let s_act: f64 = ack_ts.iter().filter(|&&t| t > 0).map(|&t| (((now_ms - t).max(0) as f64 / 3_600_000.0).max(0.1)).powf(-0.5)).sum();
    let ref_ts = if last_ack > 0 { last_ack } else { updated };
    let dt_days = if ref_ts > 0 { ((now_ms - ref_ts).max(0) as f64) / 86_400_000.0 } else { 30.0 };
    (r2(u), r2(e), r2(if s_act > 0.0 { s_act.ln() } else { -2.5 }), r2((-dt_days / stability.max(3.0)).exp()))
}

fn meta_obj(r: &Value) -> Value { serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({})) }
fn origin_from_meta(m: &Value, updated: i64) -> Value {
    let o = &m["_origin"];
    if o.is_object() {
        let mut out = o.clone();
        if out["recorded_at"].as_i64().unwrap_or(0) <= 0 && updated > 0 { out["recorded_at"] = json!(updated); }
        out
    } else {
        json!({"task_id":0,"session_title":"","source":"","context":"","recorded_at":updated})
    }
}
fn add_telemetry(mut v: Value, r: &Value, m: &Value, cat: &str) -> Value {
    let (exp, acks, uses, fails) = (r["exposures"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["uses"].as_i64().unwrap_or(0), r["fails"].as_i64().unwrap_or(0));
    let (last_ack, upd, arch) = (r["last_ack"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0), r["archived_at"].as_i64().unwrap_or(0));
    let ts: Vec<i64> = m["_ack_ts"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
    let (u, _, _, reb) = utility_metrics(acks, exp, uses.max(acks), fails, last_ack, upd, &ts, m["_stability_s"].as_f64().unwrap_or_else(|| default_stability(cat)), now());
    if let Some(o) = v.as_object_mut() {
        for (k, val) in [("category", json!(cat)), ("exposures", json!(exp)), ("acks", json!(acks)), ("uses", json!(uses)), ("fails", json!(fails)), ("utility", json!(u)), ("retrievability", json!(reb)), ("last_exposed", json!(r["last_exposed"].as_i64().unwrap_or(0))), ("last_ack", json!(last_ack)), ("archived_at", json!(arch)), ("superseded_by", json!(r["superseded_by"].as_i64().unwrap_or(0))), ("status", json!(if arch > 0 { "archived" } else { "active" }))] { o.insert(k.into(), val); }
    }
    v
}
fn profile_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    let cat = classify_category(&s(&r["key"]), &s(&r["value"]), m["category"].as_str().unwrap_or(""));
    add_telemetry(json!({"id":r["id"],"key":r["key"],"value":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, cat)
}
fn contact_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"name":r["key"],"relation":r["title"],"email":m["email"].as_str().unwrap_or(""),"phone":m["phone"].as_str().unwrap_or(""),"org":m["org"].as_str().unwrap_or(""),"notes":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "contacts")
}
fn playbook_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"host":r["key"],"title":r["title"],"steps":r["value"],"selectors":m["selectors"].as_str().unwrap_or(""),"verified_at":r["verified_at"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "playbooks")
}

pub fn extract_source_hint(text: &str) -> String {
    let t = text.trim();
    if let Some(i) = t.to_ascii_lowercase().find("source:") {
        let rest = t[i + 7..].trim();
        let hit = rest[..rest.find(['.', '\n']).unwrap_or(rest.len())].trim();
        if !hit.is_empty() { return short(hit, 120); }
    }
    for tok in t.split_whitespace() {
        let c = tok.trim_matches(|ch: char| matches!(ch, '(' | ')' | '[' | ']' | ',' | ';' | '.' | '"' | '\''));
        if c.starts_with("~/") || c.starts_with("https://") || c.starts_with("http://") { return short(c, 120); }
    }
    String::new()
}

pub fn task_origin_info(db: &Db, task_id: i64) -> Option<(String, String, String)> {
    if task_id <= 0 { return None; }
    let r = db.get("select t.title, t.quote, t.project, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(task_id))?;
    let st = hive_protocol::derive_session_title(&{ let x = s(&r["session_title"]); if x.trim().is_empty() { s(&r["title"]) } else { x } }, &s(&r["project"]));
    let base = { let q = s(&r["quote"]); if !q.trim().is_empty() && q.trim() != "Imported session" { q } else { s(&r["title"]) } };
    let ctx = short(base.lines().next().unwrap_or(&base).trim(), 200);
    let src = { let p = s(&r["project"]); if !p.is_empty() { format!("Project: {p}") } else { s(&r["agent_name"]) } };
    Some((short(st.trim(), 140), src, ctx))
}

pub fn build_origin(db: &Db, a: &Value, prev: &Value, fallback_text: &str) -> Value {
    let prev_o = if prev.is_object() { prev } else { &Value::Null };
    let mut tid = a["_origin_task_id"].as_i64().unwrap_or(0);
    if tid <= 0 && !s(&a["_origin_session"]).trim().is_empty() {
        tid = db.get("select t.id from tasks t join agents a on a.id=t.agent_id where a.name=? order by t.updated desc, t.id desc limit 1", args!(s(&a["_origin_session"]).trim()))
            .and_then(|r| r["id"].as_i64()).unwrap_or(0);
    }
    if tid <= 0 { tid = prev_o["task_id"].as_i64().unwrap_or(0); }
    let tinfo = task_origin_info(db, tid);
    let session_title = tinfo.as_ref().map(|x| x.0.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| s(&prev_o["session_title"]));
    let source = [short(s(&a["source"]).trim(), 160), extract_source_hint(fallback_text), s(&prev_o["source"]), tinfo.as_ref().map(|x| x.1.clone()).unwrap_or_default()]
        .into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let context = [short(s(&a["context"]).trim(), 240), tinfo.as_ref().map(|x| x.2.clone()).unwrap_or_default(), s(&prev_o["context"])]
        .into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    json!({"task_id": tid, "session_title": session_title, "source": source, "context": context, "recorded_at": now()})
}

fn match_task_for_timestamp(db: &Db, ts: i64, terms: &[String]) -> Option<(i64, String, String, String)> {
    let kws: Vec<String> = terms.iter().flat_map(|t| t.split(|c: char| !c.is_ascii_alphanumeric()))
        .map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).take(12).collect();
    if ts > 0 {
        let logs = db.all("select task_id, text, at from log where task_id>0 and at between ?1 and ?2 order by abs(at - ?3) limit 40", args!(ts - 600_000, ts + 120_000, ts));
        let mut best: Option<(usize, i64, String)> = None;
        for l in &logs {
            let (tid, lt) = (l["task_id"].as_i64().unwrap_or(0), s(&l["text"]).to_ascii_lowercase());
            let sc = kws.iter().filter(|k| lt.contains(k.as_str())).count();
            if best.as_ref().is_none_or(|b| sc > b.0) { best = Some((sc, tid, short(s(&l["text"]).lines().next().unwrap_or("").trim(), 180))); }
        }
        if let Some((sc, tid, snip)) = best {
            if sc > 0 || logs.first().is_some_and(|l| (l["at"].as_i64().unwrap_or(0) - ts).abs() <= 180_000) {
                if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, if !ctx.is_empty() { ctx } else { snip })); }
            }
        }
        let tasks = db.all("select id, title, quote, outcome from tasks where coalesce(quote,'')!='Imported session' and status!='dropped' and at <= ?1 + 60000 and coalesce(nullif(updated,0), at) >= ?1 - 900000 order by abs(coalesce(nullif(updated,0), at) - ?1) limit 12", args!(ts));
        if let Some((_, tid)) = tasks.iter().map(|t| {
            let blob = format!("{} {} {}", s(&t["title"]), s(&t["quote"]), s(&t["outcome"])).to_ascii_lowercase();
            (kws.iter().filter(|k| blob.contains(k.as_str())).count(), t["id"].as_i64().unwrap_or(0))
        }).max_by_key(|x| x.0) {
            if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, ctx)); }
        }
    }
    for kw in kws.iter().take(4) {
        if let Some(tid) = db.get("select id from tasks where coalesce(quote,'')!='Imported session' and status!='dropped' and (lower(title) like ?1 or lower(quote) like ?1 or lower(coalesce(outcome,'')) like ?1) order by updated desc limit 1", args!(format!("%{kw}%"))).and_then(|r| r["id"].as_i64()) {
            if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, ctx)); }
        }
    }
    None
}

pub fn backfill_origins(db: &Db) -> Value {
    let (mut mem_upd, mut obj_upd) = (0usize, 0usize);
    let mems = db.all("select * from memory where not (tier='profile' and key='chat.selection')", &[]);
    for r in &mems {
        let mut m = meta_obj(r);
        let (cur, key, title, val, upd) = (&m["_origin"].clone(), s(&r["key"]), s(&r["title"]), s(&r["value"]), r["updated"].as_i64().unwrap_or(0));
        let mut dirty = false;
        if s(&r["tier"]) == "profile" && !KB_CATEGORIES.contains(&m["category"].as_str().unwrap_or("")) {
            if !m.is_object() { m = json!({}); }
            m["category"] = json!(classify_category(&key, &val, m["category"].as_str().unwrap_or("")));
            dirty = true;
        }
        if !(cur["task_id"].as_i64().unwrap_or(0) > 0 && (!s(&cur["source"]).is_empty() || !s(&cur["session_title"]).is_empty())) {
            let hint = extract_source_hint(&format!("{key} {title} {val} {} {}", s(&m["org"]), s(&m["email"])));
            let matched = if cur["task_id"].as_i64().unwrap_or(0) > 0 { task_origin_info(db, cur["task_id"].as_i64().unwrap_or(0)).map(|(st, sr, cx)| (cur["task_id"].as_i64().unwrap_or(0), st, sr, cx)) } else { match_task_for_timestamp(db, upd, &[key, title, val]) };
            let (tid, st, m_src, m_ctx) = matched.unwrap_or((0, String::new(), String::new(), String::new()));
            let src = [s(&cur["source"]), hint, m_src, st.clone(), "Saved owner memory".into()].into_iter().find(|x| !x.is_empty()).unwrap();
            let ctx = [s(&cur["context"]), m_ctx, format!("Recorded in Hive {} memory", s(&r["tier"]))].into_iter().find(|x| !x.is_empty()).unwrap();
            let origin = json!({"task_id": tid, "session_title": if !s(&cur["session_title"]).is_empty() { s(&cur["session_title"]) } else { st }, "source": src, "context": ctx, "recorded_at": if upd > 0 { upd } else { now() }});
            if cur != &origin { if !m.is_object() { m = json!({}); } m["_origin"] = origin; dirty = true; }
        }
        if dirty { db.run("update memory set meta=? where id=?", args!(m.to_string(), r["id"].clone())); mem_upd += 1; }
    }
    let objs = db.all("select id, kind, title, data_json, created, updated from objects where kind!='approval_allow'", &[]);
    for r in &objs {
        let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let Some(dm) = d.as_object() else { continue };
        let cur = dm.get("_origin").cloned().unwrap_or(Value::Null);
        let (kind, title, ts) = (s(&r["kind"]), s(&r["title"]), r["created"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| r["updated"].as_i64().unwrap_or(0)));
        if !s(&cur["source"]).is_empty() && (cur["task_id"].as_i64().unwrap_or(0) > 0 || matches!(kind.as_str(), "calendar_sync" | "life_pulse" | "transcript" | "note" | "intent_audit" | "calendar_pending")) { continue; }
        let (mut tid, mut st, mut src, mut ctx) = (cur["task_id"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| d["task_id"].as_i64().unwrap_or(0)), s(&cur["session_title"]), s(&cur["source"]), s(&cur["context"]));
        let native = match kind.as_str() {
            "calendar_sync" => Some(("Apple Calendar & Reminders", "Automatic macOS EventKit overlay sync")),
            "life_pulse" => Some(("Hive Desktop", "Passive wake, sleep, and app session signals")),
            "transcript" => Some(("Hive Voice Dictation", "Recorded via quick voice dictation")),
            "intent_audit" => Some(("Codebase Audit", "Deterministic repository intent scan")),
            "calendar_pending" => Some(("Hive Reflect", "Queued calendar/reminder action awaiting Mac sync")),
            "note" => Some((if !s(&d["url"]).is_empty() { "Browser Clip" } else { "Hive Ideas / Notes" }, if !s(&d["url"]).is_empty() { "Clipped from browser extension into Ideas" } else { "Written directly in Ideas / Notes" })),
            _ => None,
        };
        if let Some((ns, nc)) = native {
            if src.is_empty() { src = if kind == "note" && !s(&d["url"]).is_empty() { s(&d["url"]) } else if kind == "intent_audit" && !s(&d["folder"]).is_empty() { s(&d["folder"]) } else { ns.into() }; }
            if ctx.is_empty() { ctx = nc.into(); }
            if tid > 0 && st.is_empty() { if let Some((t_st, _, _)) = task_origin_info(db, tid) { st = t_st; } }
        } else {
            let matched = if tid > 0 { task_origin_info(db, tid).map(|(a, b, c)| (tid, a, b, c)) } else { match_task_for_timestamp(db, ts, &[title.clone(), kind.clone(), s(&d["why"]), s(&d["text"])]) };
            if let Some((mtid, mst, msrc, mctx)) = matched {
                tid = mtid;
                if st.is_empty() { st = mst; }
                if src.is_empty() { src = if !msrc.is_empty() { msrc } else { st.clone() }; }
                if ctx.is_empty() { ctx = mctx; }
            }
            if src.is_empty() { src = if kind == "nudge" { "Hive Reflect".into() } else { format!("Hive {kind}") }; }
            if ctx.is_empty() { ctx = if kind == "nudge" { "Suggested by Reflect over notes & rhythm".into() } else { short(&title, 180) }; }
        }
        let origin = json!({"task_id": tid, "session_title": st, "source": src, "context": ctx, "recorded_at": if ts > 0 { ts } else { now() }});
        if cur != origin {
            d["_origin"] = origin;
            db.run("update objects set data_json=? where id=?", args!(d.to_string(), r["id"].clone()));
            obj_upd += 1;
        }
    }
    json!({"memory_updated": mem_upd, "objects_updated": obj_upd, "total_memory": mems.len(), "total_objects": objs.len()})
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

pub fn import_peer_row(db: &Db, m: &Value) -> Result<bool, String> {
    let (tier, raw_k, title, val, meta, ts) = (s(&m["tier"]).trim().to_ascii_lowercase(), s(&m["key"]).trim().to_string(), s(&m["title"]).trim().to_string(), s(&m["value"]), s(&m["meta"]), m["updated"].as_i64().unwrap_or(0).max(0));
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

pub fn save_profile(db: &Db, key: &str, value: &str) -> Result<String, String> { save_profile_with_origin(db, key, value, &Value::Null) }
pub fn save_profile_with_origin(db: &Db, key: &str, value: &str, a: &Value) -> Result<String, String> {
    let (k, v) = (key.trim(), value.trim());
    if k.is_empty() || v.is_empty() { return Err("Give both key and value.".into()); }
    if looks_like_secret(k, v) { return Err("Refused to store a secret or card in plain memory; use the encrypted credential vault (hive-cred).".into()); }
    let ex_cat = s(&a["category"]);
    if let Some(row) = db.get("select id, meta from memory where tier='profile' and key=?", args!(k)) {
        let mut m = meta_obj(&row);
        if !m.is_object() { m = json!({}); }
        m["category"] = json!(classify_category(k, v, if ex_cat.is_empty() { m["category"].as_str().unwrap_or("") } else { &ex_cat }));
        if let Some(vu) = a["valid_until"].as_i64().filter(|&x| x > 0) { m["valid_until"] = json!(vu); }
        m["_origin"] = build_origin(db, a, &m["_origin"], v);
        db.run("update memory set value=?, meta=?, archived_at=0, superseded_by=0, updated=? where id=?", args!(v, m.to_string(), now(), row["id"].clone()));
    } else {
        let mut m = json!({"category": classify_category(k, v, &ex_cat), "_origin": build_origin(db, a, &Value::Null, v)});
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
        let cat = classify_category(&s(&row["key"]), &s(&row["value"]), m["category"].as_str().unwrap_or(""));
        if helpful {
            let mut list: Vec<i64> = m["_ack_ts"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            list.push(ts);
            if list.len() > 32 { list = list.split_off(list.len() - 32); }
            m["_ack_ts"] = json!(list);
            m["_stability_s"] = json!((m["_stability_s"].as_f64().unwrap_or_else(|| default_stability(cat)) * 1.35).min(365.0));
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
    Ok(json!({"ok": true, "id": id, "archived_at": ts, "superseded_by": superseded_by.max(0)}))
}

pub fn restore_row(db: &Db, id: i64) -> Result<Value, String> {
    let row = db.get("select * from memory where id=?", args!(id)).ok_or_else(|| format!("No memory #{id}."))?;
    db.run("update memory set archived_at=0, superseded_by=0, updated=? where id=?", args!(now(), id));
    let (tier, rid) = (s(&row["tier"]), if s(&row["tier"]) == "profile" { s(&row["key"]) } else { id.to_string() });
    index_row(db, &tier, &rid, &s(&row["key"]), &fts_body(&row));
    Ok(json!({"ok": true, "id": id, "restored": true}))
}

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

fn tok_set(raw: &str, min_len: usize, cap: usize) -> Vec<String> {
    let mut out = Vec::new();
    for t in raw.split(|c: char| !c.is_alphanumeric()).map(|s| s.trim().to_ascii_lowercase()) {
        if t.chars().count() >= min_len && !out.contains(&t) {
            out.push(t);
            if out.len() >= cap { break; }
        }
    }
    out
}

fn is_visible_meta(m: &Value, ts: i64) -> bool {
    if m["hidden"] == true || m["_hidden"] == true { return false; }
    let vu = m["valid_until"].as_i64().unwrap_or(0);
    vu <= 0 || vu > ts
}

/// Empirical SOTA 2-Phase JIT retrieval (Self-RAG/CRAG abstention + MemRL/ACT-R post-gate rerank).
/// Returns [] (clean abstention) whenever no candidate clears calibrated BM25F relevance thresholds.
pub fn search_jit(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
    let (limit, tier, ts) = (limit.clamp(1, 6), tier.trim().to_ascii_lowercase(), now());
    let qtoks = tok_set(query, 3, 24);
    if qtoks.is_empty() || tier == "playbook" { return vec![]; }
    let fq = qtoks.iter().map(|t| format!("\"{}\"", t.replace('"', ""))).collect::<Vec<_>>().join(" OR ");
    let n_mem = db.get("select count(*) as n from memory where coalesce(archived_at,0)=0", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let n_obj = db.get("select count(*) as n from objects where kind in ('action_default','life_goal','knowledge_node','opportunity') and status not in ('deleted','archived','done','dismissed')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let real_docs = (n_mem + n_obj) as f64;
    let n_docs = real_docs.max(20.0);
    let idf_df1 = (1.0 + (n_docs - 0.5).max(0.5) / 1.5).ln();
    let idf_rare = (1.0 + (n_docs - 1.5).max(0.5) / 2.5).ln();
    let mut idf_map = std::collections::HashMap::with_capacity(qtoks.len());
    let mut df_map = std::collections::HashMap::with_capacity(qtoks.len());
    for t in &qtoks {
        let m_q = format!("\"{}\"", t.replace('"', ""));
        let df_m = db.get("select count(*) as n from memory_fts where memory_fts match ?", args!(m_q.clone())).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        let df_o = db.get("select count(*) as n from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ? and o.kind in ('action_default','life_goal','knowledge_node','opportunity') and o.status not in ('deleted','archived','done','dismissed')", args!(m_q)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        let df = ((df_m + df_o) as f64).min(n_docs);
        df_map.insert(t.as_str(), df);
        idf_map.insert(t.as_str(), (1.0 + (n_docs - df + 0.5).max(0.5) / (df + 0.5)).ln());
    }
    // Corpus-level Zipf filter: drop high-DF glue tokens automatically (zero hardcoded stopword list).
    let active_toks: Vec<&String> = qtoks.iter().filter(|t| real_docs < 25.0 || df_map[t.as_str()] / real_docs <= 0.12).collect();
    if active_toks.is_empty() { return vec![]; }
    let cm: f64 = active_toks.iter().map(|t| idf_map[t.as_str()].min(idf_df1)).sum::<f64>().max(1.0);
    let q_low = query.to_ascii_lowercase();
    struct Cand { tier: String, key_txt: String, body_txt: String, email: String, phone: String, pinned: bool, util: f64, reb: f64, row: Value }
    let mut cands: Vec<Cand> = Vec::new();
    if tier != "action_default" {
        let hits = if tier.is_empty() {
            db.all("select tier, ref_id, key_or_host, body from memory_fts where memory_fts match ? and tier!='playbook' order by bm25(memory_fts) limit 32", args!(fq.clone()))
        } else {
            db.all("select tier, ref_id, key_or_host, body from memory_fts where memory_fts match ? and tier=? order by bm25(memory_fts) limit 32", args!(fq.clone(), tier.clone()))
        };
        for h in hits {
            let (ht, rid) = (s(&h["tier"]), s(&h["ref_id"]));
            let raw = match ht.as_str() {
                "profile" => db.get("select * from memory where tier='profile' and key=? and coalesce(archived_at,0)=0", args!(rid)),
                "contact" => db.get("select * from memory where id=? and tier='contact' and coalesce(archived_at,0)=0", args!(rid.parse::<i64>().unwrap_or(0))),
                _ => None,
            };
            let Some(r) = raw else { continue };
            let m = meta_obj(&r);
            if !is_visible_meta(&m, ts) { continue; }
            let mut row = if ht == "contact" { contact_json(&r) } else { profile_json(&r) };
            row["tier"] = json!(ht);
            cands.push(Cand {
                tier: ht, key_txt: s(&h["key_or_host"]), body_txt: s(&h["body"]),
                email: s(&m["email"]).to_ascii_lowercase(), phone: s(&m["phone"]),
                pinned: m["pinned"] == true, util: row["utility"].as_f64().unwrap_or(0.2), reb: row["retrievability"].as_f64().unwrap_or(0.5), row,
            });
        }
    }
    if tier.is_empty() || matches!(tier.as_str(), "action_default" | "life_goal" | "knowledge_node" | "opportunity") {
        for o in db.all("select o.id, o.kind, o.scope, o.title, o.data_json, o.updated from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and o.kind in ('action_default','life_goal','knowledge_node','opportunity') and o.status not in ('deleted','archived','done','dismissed') order by bm25(objects_fts), o.updated desc limit 16", args!(fq)) {
            let kind = s(&o["kind"]);
            if !tier.is_empty() && kind != tier { continue; }
            let data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
            if !is_visible_meta(&data, ts) { continue; }
            let (sc, title) = (s(&o["scope"]), s(&o["title"]));
            let tag = if sc.is_empty() { "general" } else { sc.as_str() };
            let (pfx, sum) = match kind.as_str() {
                "life_goal" => ("goal", format!("{} · {}", s(&data["horizon"]), action_default_summary(&data))),
                "knowledge_node" => ("knowledge", format!("{}% mastery · prereqs: {}", (data["mastery"].as_f64().unwrap_or(0.0) * 100.0).round(), action_default_summary(&data))),
                "opportunity" => ("opportunity", format!("{} · {}", s(&data["action_kind"]), s(&data["rationale"]))),
                _ => ("default", action_default_summary(&data)),
            };
            let row = json!({"tier": kind, "object_id": o["id"], "scope": sc, "title": title, "value": sum, "text": format!("[{pfx}:{tag}] {title}: {sum}"), "data": data, "updated": o["updated"], "origin": data.get("_origin").cloned().unwrap_or(Value::Null)});
            cands.push(Cand { tier: kind, key_txt: format!("{sc} {title}"), body_txt: sum, email: String::new(), phone: String::new(), pinned: data["_pinned"] == true, util: 0.35, reb: 0.7, row });
        }
    }
    if cands.is_empty() { return vec![]; }
    let avgdl: f64 = (cands.iter().map(|c| c.key_txt.split_whitespace().count() + c.body_txt.split_whitespace().count()).sum::<usize>() as f64 / cands.len() as f64).max(12.0);
    let mut survivors: Vec<(f64, f64, Value)> = Vec::new();
    for mut c in cands {
        let ktoks = tok_set(&c.key_txt, 2, 32);
        let btoks = tok_set(&c.body_txt, 2, 160);
        let dl = (ktoks.len() + btoks.len()).max(1) as f64;
        let norm_dl = 1.0 - 0.75 + 0.75 * (dl / avgdl);
        let (mut bm25f, mut m_cnt, mut k_hits, mut max_k_idf, mut max_b_idf, mut has_rare) = (0.0f64, 0usize, 0usize, 0.0f64, 0.0f64, false);
        for qt in &active_toks {
            let fk = if ktoks.iter().any(|k| k == *qt) { 1.0 } else { 0.0 };
            let fb = if btoks.iter().any(|b| b == *qt) { 1.0 } else { 0.0 };
            if fk == 0.0 && fb == 0.0 { continue; }
            let tf = 3.0 * fk + 1.0 * fb;
            let t_idf = idf_map[qt.as_str()];
            bm25f += t_idf * (tf * 2.2) / (tf + 1.2 * norm_dl);
            m_cnt += 1;
            if real_docs < 25.0 || df_map[qt.as_str()] <= 4.0 || df_map[qt.as_str()] / real_docs <= 0.05 { has_rare = true; }
            if fk > 0.0 { k_hits += 1; if t_idf > max_k_idf { max_k_idf = t_idf; } }
            if fb > 0.0 && t_idf > max_b_idf { max_b_idf = t_idf; }
        }
        let k_sat = if c.tier == "contact" { 8.0 } else { 4.0 };
        let rel = ((bm25f / cm).min(1.0) * (bm25f / (bm25f + k_sat))).sqrt();
        let cov_k = (k_hits as f64) / (ktoks.len().max(1) as f64);
        let passed = if c.tier == "contact" {
            let exact_handle = (!c.email.is_empty() && q_low.contains(&c.email)) || (c.phone.len() >= 7 && q_low.contains(&c.phone));
            let entity_ok = exact_handle || (ktoks.len() >= 2 && k_hits == ktoks.len()) || (k_hits >= 1 && m_cnt >= 2);
            (rel >= 0.50 && entity_ok && has_rare) || exact_handle
        } else {
            let support_ok = has_rare && (m_cnt >= 2 || (k_hits >= 1 && cov_k >= 0.35 && max_k_idf >= idf_rare) || (m_cnt == 1 && (1.0 / dl) >= 0.25 && max_b_idf >= idf_rare));
            rel >= 0.45 && support_ok
        };
        if !passed { continue; }
        let final_s = rel * (1.0 + 0.30 * (c.util - 0.20) + 0.15 * (c.reb - 0.50) + if c.pinned { 0.10 } else { 0.0 });
        c.row["relevance"] = json!((rel * 1000.0).round() / 1000.0);
        survivors.push((final_s, rel, c.row));
    }
    survivors.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let best_rel = survivors.first().map(|x| x.1).unwrap_or(0.0);
    survivors.into_iter().filter(|(_, r, _)| *r >= 0.70 * best_rel).take(limit as usize).map(|(_, _, v)| v).collect()
}

pub fn search(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
    let (limit, tier, fq, ts) = (limit.clamp(1, 25), tier.trim().to_ascii_lowercase(), fts_query(query, false), now());
    if fq.is_empty() {
        return vec![];
    }
    let scan = (limit * 3).min(100);
    let mut scored: Vec<(f64, Value)> = if tier == "action_default" {
        Vec::new()
    } else {
        let hits = if tier.is_empty() {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? order by score limit ?", args!(fq.clone(), scan))
        } else {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? and tier=? order by score limit ?", args!(fq.clone(), tier.clone(), scan))
        };
        hits.into_iter().filter_map(|h| {
            let (rid, bm25) = (s(&h["ref_id"]), h["score"].as_f64().unwrap_or(0.0));
            let raw = match s(&h["tier"]).as_str() {
                "profile" => db.get("select * from memory where tier='profile' and key=? and coalesce(archived_at,0)=0", args!(rid)),
                "contact" => db.get("select * from memory where id=? and tier='contact' and coalesce(archived_at,0)=0", args!(rid.parse::<i64>().unwrap_or(0))),
                "playbook" => db.get("select * from memory where id=? and tier='playbook' and fails < ? and coalesce(archived_at,0)=0", args!(rid.parse::<i64>().unwrap_or(0), STALE_FAILS)),
                _ => None,
            }?;
            if !is_visible_meta(&meta_obj(&raw), ts) { return None; }
            let mut row = match s(&h["tier"]).as_str() {
                "profile" => profile_json(&raw),
                "contact" => contact_json(&raw),
                _ => playbook_json(&raw),
            };
            row["tier"] = h["tier"].clone();
            Some((bm25 - row["utility"].as_f64().unwrap_or(0.2) * 1.2 - row["retrievability"].as_f64().unwrap_or(0.5) * 0.4, row))
        }).collect()
    };
    if tier.is_empty() || matches!(tier.as_str(), "action_default" | "life_goal" | "knowledge_node" | "opportunity") {
        let ofq = fts_query(query, true);
        if !ofq.is_empty() {
            for o in db.all("select o.id, o.kind, o.scope, o.title, o.data_json, o.updated, bm25(objects_fts) as score from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and o.kind in ('action_default','life_goal','knowledge_node','opportunity') and o.status not in ('deleted','archived','done','dismissed') order by score, o.updated desc limit ?2", args!(ofq, scan)) {
                let kind = s(&o["kind"]);
                if !tier.is_empty() && kind != tier { continue; }
                let data: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
                let (sc, title) = (s(&o["scope"]), s(&o["title"]));
                let tag = if sc.is_empty() { "general" } else { sc.as_str() };
                let (pfx, sum, boost) = match kind.as_str() {
                    "life_goal" => ("goal", format!("{} · {}", s(&data["horizon"]), action_default_summary(&data)), 0.30),
                    "knowledge_node" => ("knowledge", format!("{}% mastery · prereqs: {}", (data["mastery"].as_f64().unwrap_or(0.0) * 100.0).round(), action_default_summary(&data)), 0.25),
                    "opportunity" => ("opportunity", format!("{} · {}", s(&data["action_kind"]), s(&data["rationale"])), 0.25),
                    _ => ("default", action_default_summary(&data), (data["evidence_count"].as_i64().unwrap_or(1).clamp(1, 20) as f64) * 0.05 + 0.35),
                };
                scored.push((o["score"].as_f64().unwrap_or(0.0) - boost, json!({
                    "tier": kind, "object_id": o["id"], "scope": sc, "title": title, "value": sum,
                    "text": format!("[{pfx}:{tag}] {title}: {sum}"), "data": data, "updated": o["updated"],
                    "origin": data.get("_origin").cloned().unwrap_or(Value::Null)
                })));
            }
        }
    }
    scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.into_iter().take(limit as usize).map(|(_, v)| v).collect()
}

pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
    match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
        "" | "search" if !s(&a["query"]).trim().is_empty() => {
            let res = if s(&a["mode"]).eq_ignore_ascii_case("jit") {
                search_jit(db, &s(&a["query"]), &s(&a["tier"]), a["limit"].as_i64().unwrap_or(3))
            } else {
                search(db, &s(&a["query"]), &s(&a["tier"]), a["limit"].as_i64().unwrap_or(10))
            };
            Ok(json!({"results": res}))
        }
        "" | "search" | "get" | "list" => {
            get(db, &s(&a["tier"]), &s(&a["key"]), &s(&a["host"]), a["id"].as_i64().unwrap_or(0))
        }
        "save_profile" => save_profile_with_origin(db, &s(&a["key"]), &s(&a["value"]), a).map(|m| json!({"ok":true,"message":m})),
        "save_contact" => save_contact(db, a).map(|row| json!({"ok":true,"contact":row})),
        "save_playbook" => save_playbook(db, a).map(|row| json!({"ok":true,"playbook":row})),
        "report_playbook" => report_playbook(db, a["id"].as_i64().unwrap_or(0), a["ok"].as_bool().unwrap_or(true)).map(|m| json!({"ok":true,"message":m})),
        "ack" => {
            let mut ids: Vec<i64> = a["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            if let Some(one) = a["id"].as_i64().filter(|&x| x > 0) { if !ids.contains(&one) { ids.push(one); } }
            if ids.is_empty() { return Err("Give id or ids to acknowledge.".into()); }
            let helpful = a["helpful"].as_bool().or_else(|| a["ok"].as_bool()).unwrap_or(true);
            Ok(json!({"ok": true, "acknowledged": record_acks(db, &ids, helpful), "helpful": helpful}))
        }
        "archive" => archive_row(db, a["id"].as_i64().unwrap_or(0), a["superseded_by"].as_i64().unwrap_or(0), &s(&a["reason"])),
        "restore" => restore_row(db, a["id"].as_i64().unwrap_or(0)),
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
mod tests {
    use super::*;
    #[test]
    fn blocks_secrets_and_payment_cards() {
        assert!(
            looks_like_secret("password", "x")
                && looks_like_secret("wifi_passcode", "1234")
                && looks_like_secret("token", "sk-abcdefghijklmnopqrstuvwxyz1234")
                && looks_like_secret("note", "my card is 4111 1111 1111 1111")
                && looks_like_secret("note", "amex 3782-822463-10005")
                && looks_like_secret("note", "mc 5555-5555-5555-4444")
        );
        assert!(
            !looks_like_secret("phone", "608-555-0199")
                && !looks_like_secret("home_address", "123 Main St, Madison WI 53703")
                && !looks_like_secret("meta", r#"{"recorded_at":1797346375009}"#)
                && !looks_like_secret("note", "https://www.linkedin.com/feed/update/urn:li:activity:7402540729006551040/")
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

    #[test]
    fn captures_and_backfills_data_provenance_origins() {
        let db = Db::open(":memory:");
        let ts = now();
        let tid = db.run("insert into tasks(request_id,project,title,quote,nodes,status,at,updated) values(0,'omni','Learn About Me — Personal Audit','Inspect ~/omni_codec and contacts','[\"vm\"]','working',?,?)", args!(ts, ts));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'agent','Checked ~/omni_codec README and saved profile')", args!(ts, tid));
        exec(&db, &json!({"action":"save_profile","key":"codec_goal","value":"High quality compression","source":"Mac ~/omni_codec README","context":"Verified from README","_origin_task_id":tid})).unwrap();
        let got = exec(&db, &json!({"action":"get","tier":"profile","key":"codec_goal"})).unwrap();
        assert_eq!((got["profile"][0]["origin"]["task_id"].as_i64(), got["profile"][0]["origin"]["source"].as_str(), got["profile"][0]["origin"]["session_title"].as_str()), (Some(tid), Some("Mac ~/omni_codec README"), Some("Learn About Me — Personal Audit")));
        db.run("insert into memory(tier,key,value,meta,updated) values('profile','legacy_note','Works on codec. Source: Mac ~/omni_codec README.','{}',?)", args!(ts));
        db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('calendar_sync','apple','open','Apple Calendar','{}',?,?)", args!(ts, ts));
        let res = backfill_origins(&db);
        assert!(res["memory_updated"].as_i64().unwrap_or(0) >= 1 && res["objects_updated"].as_i64().unwrap_or(0) >= 1);
        let leg = exec(&db, &json!({"action":"get","tier":"profile","key":"legacy_note"})).unwrap();
        assert_eq!((leg["profile"][0]["origin"]["task_id"].as_i64(), leg["profile"][0]["origin"]["source"].as_str()), (Some(tid), Some("Mac ~/omni_codec README")));
        let obj_d: Value = serde_json::from_str(&s(&db.get("select data_json from objects where kind='calendar_sync'", &[]).unwrap()["data_json"])).unwrap();
        assert_eq!(obj_d["_origin"]["source"].as_str(), Some("Apple Calendar & Reminders"));
    }

    #[test]
    fn classifies_operational_categories_separates_exposures_from_acks_and_restores_archives() {
        assert_eq!(classify_category("any_key", "any value", "environment"), "environment");
        assert_eq!(classify_category("any_key", "any value", "operating_style"), "operating_style");
        assert_eq!(classify_category("any_key", "any value", "unknown_slot"), "habits_prefs");
        let db = Db::open(":memory:");
        exec(&db, &json!({"action":"save_profile","key":"approval_style","value":"Show exact recipient before outbound approval","category":"operating_style"})).unwrap();
        let row = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        let mid = row["id"].as_i64().unwrap();
        assert_eq!((row["category"].as_str(), row["exposures"].as_i64(), row["acks"].as_i64()), (Some("operating_style"), Some(0), Some(0)));
        record_exposures(&db, &[mid, mid, mid]);
        let after_exp = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        assert_eq!((after_exp["exposures"].as_i64(), after_exp["acks"].as_i64()), (Some(3), Some(0)));
        exec(&db, &json!({"action":"ack","ids":[mid],"helpful":true})).unwrap();
        let after_ack = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        assert_eq!((after_ack["exposures"].as_i64(), after_ack["acks"].as_i64()), (Some(3), Some(1)));
        assert!(after_ack["utility"].as_f64().unwrap() > after_exp["utility"].as_f64().unwrap());
        exec(&db, &json!({"action":"archive","id":mid,"reason":"duplicate"})).unwrap();
        assert!(search(&db, "recipient approval", "profile", 5).is_empty());
        exec(&db, &json!({"action":"restore","id":mid})).unwrap();
        assert_eq!(search(&db, "recipient approval", "profile", 5).len(), 1);
    }

    #[test]
    fn jit_memory_abstains_on_distractors_and_recalls_precise_entities() {
        let db = Db::open(":memory:");
        exec(&db, &json!({"action":"save_contact","name":"Alex Chen","relation":"Teammate","email":"alex@example.com","notes":"Works on Rust memory pool debugging"})).unwrap();
        exec(&db, &json!({"action":"save_contact","name":"Mark Jones","relation":"Advisor","notes":"Faculty advisor"})).unwrap();
        exec(&db, &json!({"action":"save_contact","name":"Sarah Chen","relation":"Grant Lead","email":"sarah@grants.org","org":"Campus Grants","notes":"Handles grant budget approvals"})).unwrap();
        exec(&db, &json!({"action":"save_profile","key":"mac_safari_notarization","value":"Package Hive Mac app and Safari extension notarization with Developer ID","category":"environment"})).unwrap();
        exec(&db, &json!({"action":"save_playbook","host":"example.com","title":"Profile settings","steps":"Click profile tab"})).unwrap();
        // Coding distractors must cleanly abstain (0 contacts, 0 playbooks, 0 unrelated profiles) even if utility/pinned is inflated.
        db.run("update memory set acks=50, exposures=50, meta=json_set(meta,'$.pinned',json('true')) where key='Mark Jones'", &[]);
        assert!(search_jit(&db, "Fix memory leak in rusqlite connection pool", "", 3).is_empty(), "coding prompt leaked contact");
        assert!(search_jit(&db, "open a PR for profile page layout", "", 3).is_empty(), "PR/profile metadata leaked rows");
        assert!(search_jit(&db, "mark task as done and cap max_chars at 400", "", 3).is_empty(), "single-token first name collided");
        // High-precision entity & domain hits pass cleanly.
        let sarah = search_jit(&db, "Draft email to Sarah Chen about the grant budget", "", 3);
        assert!(sarah.iter().any(|x| x["name"] == "Sarah Chen" && x["relevance"].as_f64().unwrap_or(0.0) >= 0.50), "expected Sarah Chen: {sarah:?}");
        let mac = search_jit(&db, "Package Hive Mac app and fix Safari extension notarization", "", 3);
        assert!(mac.iter().any(|x| x["key"] == "mac_safari_notarization"), "expected mac_safari_notarization: {mac:?}");
        // Hidden rows never appear in interactive or JIT search.
        let sid = sarah[0]["id"].as_i64().unwrap();
        update_entry(&db, sid, &json!({"hidden": true})).unwrap();
        assert!(search_jit(&db, "Draft email to Sarah Chen about the grant budget", "", 3).is_empty());
        assert!(!search(&db, "Sarah Chen", "contact", 5).iter().any(|x| x["name"] == "Sarah Chen"));
        // Long prompts sharing common corpus glue words must never leak unrelated biographies.
        for i in 0..30 { exec(&db, &json!({"action":"save_profile","key":format!("note_{i}"),"value":format!("This project also built tool {i} with custom rules into page layout")})).unwrap(); }
        exec(&db, &json!({"action":"save_profile","key":"music_bio","value":"Played drums and guitar in concert and also built a custom piano pitch tool with this page","category":"biography"})).unwrap();
        assert!(search_jit(&db, "Why is this global rule built into this page and also cluttered with so many elements", "", 3).is_empty(), "long prompt glue words leaked biography");
        assert!(search_jit(&db, "What drums and guitar concert experience do I have", "", 3).iter().any(|x| x["key"] == "music_bio"));
    }

    proptest::proptest! {
        #[test]
        fn prop_jit_utility_never_bypasses_relevance_abstention(acks in 0i64..500, exps in 0i64..500, pinned in proptest::bool::ANY) {
            let db = Db::open(":memory:");
            exec(&db, &json!({"action":"save_contact","name":"Mark Jones","relation":"Advisor","notes":"Faculty advisor on robotics"})).unwrap();
            db.run("update memory set acks=?, exposures=?, meta=json_set(meta,'$.pinned',json(?)) where key='Mark Jones'", args!(acks, exps, if pinned { "true" } else { "false" }));
            proptest::prop_assert!(search_jit(&db, "mark task done and cap max_chars at 400", "", 3).is_empty());
        }
    }
}
