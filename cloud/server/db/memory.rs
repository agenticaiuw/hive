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

const DEFAULT_STABILITY_DAYS: f64 = 45.0;

/// Normalize a free-form memory category tag without forcing closed allowlists.
pub fn normalize_category(explicit: &str) -> String {
    let clean: String = explicit
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let trimmed = clean.trim_matches('_');
    if trimmed.is_empty() { "general".into() } else { trimmed.chars().take(40).collect() }
}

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
    let (u, _, _, reb) = utility_metrics(acks, exp, uses.max(acks), fails, last_ack, upd, &ts, m["_stability_s"].as_f64().unwrap_or(DEFAULT_STABILITY_DAYS), now());
    if let Some(o) = v.as_object_mut() {
        for (k, val) in [("category", json!(cat)), ("exposures", json!(exp)), ("acks", json!(acks)), ("uses", json!(uses)), ("fails", json!(fails)), ("utility", json!(u)), ("retrievability", json!(reb)), ("last_exposed", json!(r["last_exposed"].as_i64().unwrap_or(0))), ("last_ack", json!(last_ack)), ("archived_at", json!(arch)), ("superseded_by", json!(r["superseded_by"].as_i64().unwrap_or(0))), ("status", json!(if arch > 0 { "archived" } else { "active" }))] { o.insert(k.into(), val); }
    }
    v
}
fn profile_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    let cat = normalize_category(m["category"].as_str().unwrap_or(""));
    add_telemetry(json!({"id":r["id"],"key":r["key"],"value":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, &cat)
}
fn contact_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"name":r["key"],"relation":r["title"],"email":m["email"].as_str().unwrap_or(""),"phone":m["phone"].as_str().unwrap_or(""),"org":m["org"].as_str().unwrap_or(""),"notes":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "contacts")
}
fn playbook_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"host":r["key"],"title":r["title"],"steps":r["value"],"selectors":m["selectors"].as_str().unwrap_or(""),"verified_at":r["verified_at"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "playbooks")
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

pub fn build_origin(db: &Db, a: &Value, prev: &Value, _fallback_text: &str) -> Value {
    let prev_o = if prev.is_object() { prev } else { &Value::Null };
    let mut tid = a["_origin_task_id"].as_i64().unwrap_or(0);
    if tid <= 0 && !s(&a["_origin_session"]).trim().is_empty() {
        tid = db.get("select t.id from tasks t join agents a on a.id=t.agent_id where a.name=? order by t.updated desc, t.id desc limit 1", args!(s(&a["_origin_session"]).trim()))
            .and_then(|r| r["id"].as_i64()).unwrap_or(0);
    }
    if tid <= 0 { tid = prev_o["task_id"].as_i64().unwrap_or(0); }
    let tinfo = task_origin_info(db, tid);
    let session_title = tinfo.as_ref().map(|x| x.0.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| s(&prev_o["session_title"]));
    let source = [short(s(&a["source"]).trim(), 160), s(&prev_o["source"]), tinfo.as_ref().map(|x| x.1.clone()).unwrap_or_default()]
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
        if s(&r["tier"]) == "profile" && m["category"].as_str().unwrap_or("").trim().is_empty() {
            if !m.is_object() { m = json!({}); }
            m["category"] = json!("general");
            dirty = true;
        }
        if !(cur["task_id"].as_i64().unwrap_or(0) > 0 && (!s(&cur["source"]).is_empty() || !s(&cur["session_title"]).is_empty())) {
            let hint = s(&m["email"]);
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
pub fn upsert_connector_gap_notice(hive: &crate::hive::Hive, connector: &str, gap_kind: &str, title: &str, summary: &str, action_hint: &str) -> Result<Value, String> {
    let (c_slug, g_slug) = (gap_slug(connector), gap_slug(gap_kind));
    if c_slug.is_empty() || g_slug.is_empty() { return Err("Give non-empty connector and gap_kind.".into()); }
    let dkey = format!("connector_gap:{c_slug}:{g_slug}");
    let mut probe = json!({"dedup_key": dkey, "one_time_notice": true});
    if let Some(eid) = find_or_touch_dedup_life_signal(&hive.db, &mut probe) {
        let obj = crate::ops::list_objects(hive, "life_signal", "", "all", "", 200).into_iter().find(|o| o["id"].as_i64() == Some(eid)).unwrap_or_else(|| json!({"id": eid}));
        return Ok(json!({"created": false, "deduplicated": true, "dedup_key": dkey, "object": obj}));
    }
    let obj = crate::ops::put_object(hive, &json!({
        "kind": "life_signal", "scope": "obligations", "status": "open", "title": short(title.trim(), 160),
        "source": format!("Index My Life ({connector})"), "context": format!("One-time deduplicated connector gap notice ({dkey})"),
        "data": {"dedup_key": dkey, "connector": c_slug, "gap_kind": g_slug, "one_time_notice": true, "signal": short(summary.trim(), 500), "action_needed": short(action_hint.trim(), 320), "last_checked_at": now()}
    }))?;
    Ok(json!({"created": true, "deduplicated": false, "dedup_key": dkey, "object": obj}))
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
        if !tier.is_empty() && kind != tier {
            return None;
        }
        let oid = o["id"].as_i64().unwrap_or(0);
        if oid <= 0 {
            return None;
        }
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
        if !lex_keys.contains(&k) {
            lex_keys.push(k);
        }
    }

    // Hybrid semantic vector recall fused with FTS5 via Reciprocal Rank Fusion (RRF).
    let min_sim = crate::db::embeddings::default_min_sim(db);
    let vec_hits = crate::db::embeddings::search_embeddings(
        db,
        query,
        &[hive_protocol::embeddings::ENTITY_MEMORY],
        "",
        true,
        scan as usize,
        min_sim,
    );
    let mut sem_keys: Vec<String> = Vec::new();
    for vh in vec_hits {
        if let Some(id_s) = vh.entity_id.strip_prefix("mem:") {
            if tier == "action_default" || matches!(tier.as_str(), "life_goal" | "knowledge_node" | "opportunity") {
                continue;
            }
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
            if candidates.contains_key(&key) && !sem_keys.contains(&key) {
                sem_keys.push(key);
            }
        } else if let Some(id_s) = vh.entity_id.strip_prefix("obj:") {
            if !(tier.is_empty() || matches!(tier.as_str(), "action_default" | "life_goal" | "knowledge_node" | "opportunity")) {
                continue;
            }
            let Ok(oid) = id_s.parse::<i64>() else { continue };
            let key = format!("obj:{oid}");
            if !candidates.contains_key(&key) {
                let Some(o) = db.get("select id, kind, scope, title, data_json, updated from objects where id=? and kind in ('action_default','life_goal','knowledge_node','opportunity') and status not in ('deleted','archived','done','dismissed')", args!(oid)) else { continue };
                let Some((_, boost, val)) = format_object_hit(&o) else { continue };
                candidates.insert(key.clone(), (boost * 0.001, val));
            }
            if candidates.contains_key(&key) && !sem_keys.contains(&key) {
                sem_keys.push(key);
            }
        }
    }

    let mut fused = hive_protocol::embeddings::rrf_fuse(&[(&lex_keys, 1.0), (&sem_keys, 0.95)], 60.0);
    for (k, sc) in fused.iter_mut() {
        if let Some((boost, _)) = candidates.get(k) {
            *sc += *boost;
        }
    }
    fused.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    fused
        .into_iter()
        .take(limit as usize)
        .filter_map(|(k, _)| candidates.remove(&k).map(|(_, v)| v))
        .collect()
}

pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
    let kind_arg = { let k = s(&a["kind"]); if !k.trim().is_empty() { k } else { s(&a["tier"]) } };
    match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
        "" | "search" if !s(&a["query"]).trim().is_empty() => {
            Ok(json!({"results": search(db, &s(&a["query"]), &kind_arg, a["limit"].as_i64().unwrap_or(10))}))
        }
        "" | "search" | "get" | "list" => {
            get(db, &kind_arg, &s(&a["key"]), &s(&a["host"]), a["id"].as_i64().unwrap_or(0))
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
mod tests {
    use super::*;
    #[test]
    fn blocks_secrets_and_payment_cards() {
        assert!(looks_like_secret("password", "x") && looks_like_secret("wifi_passcode", "1234") && looks_like_secret("token", "sk-abcdefghijklmnopqrstuvwxyz1234") && looks_like_secret("note", "my card is 4111 1111 1111 1111") && looks_like_secret("note", "amex 3782-822463-10005") && looks_like_secret("note", "mc 5555-5555-5555-4444"));
        assert!(!looks_like_secret("phone", "555-0199") && !looks_like_secret("home_address", "123 Main St, Example City ST 10001") && !looks_like_secret("meta", r#"{"recorded_at":1797346375009}"#) && !looks_like_secret("note", "https://www.linkedin.com/feed/update/urn:li:activity:1000000000000000001/"));
    }
    #[test]
    fn fts_search_across_all_kinds_and_stale_playbook_suppression() {
        let db = Db::open(":memory:");
        save_profile(&db, "home_address", "123 Oak St, Example City").unwrap();
        assert!(save_profile(&db, "api_key", "sk-abcdefghijklmnopqrstuvwxyz1234").is_err());
        assert_eq!(
            save_contact(
                &db,
                &json!({"name":"Alex Chen","relation":"advisor","email":"alex@example.edu","org":"Example University"})
            )
            .unwrap()["relation"],
            "advisor"
        );
        assert!(save_playbook(
            &db,
            &json!({"host":"lms.example.edu","title":"Submit","steps":"click [data-hive=4]"})
        )
        .is_err());
        let p = save_playbook(&db, &json!({"host":"https://www.lms.example.edu/courses","title":"Check assignments","steps":"Open /courses then Upcoming","selectors":"a[href*='/assignments']"})).unwrap();
        let pid = p["id"].as_i64().unwrap();
        assert_eq!(p["host"], "lms.example.edu");
        let hits = search(&db, "Example", "", 10);
        assert!(
            hits.iter().any(|h| h["tier"] == "profile" && h["key"] == "home_address")
                && hits.iter().any(|h| h["tier"] == "contact" && h["name"] == "Alex Chen")
        );
        assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 1);
        assert_eq!(playbooks_for_host(&db, "https://sub.lms.example.edu/x").len(), 1);
        report_playbook(&db, pid, false).unwrap();
        assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 1);
        report_playbook(&db, pid, false).unwrap();
        assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 0);
        assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 0);
        report_playbook(&db, pid, true).unwrap();
        assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 1);
        assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 1);
        // Count-preserving drift in memory_fts must be detected and repaired by sync_fts.
        db.run("update memory set value='999 Oak Rd, Example City' where tier='profile' and key='home_address'", &[]);
        sync_fts(&db);
        assert!(search(&db, "999 Oak", "profile", 5).iter().any(|h| h["key"] == "home_address"));
    }

    #[test]
    fn captures_and_backfills_data_provenance_origins() {
        let db = Db::open(":memory:");
        let ts = now();
        let tid = db.run("insert into tasks(request_id,project,title,quote,nodes,status,at,updated) values(0,'demo','Learn About Me — Personal Audit','Inspect ~/demo_app and contacts','[\"vm\"]','working',?,?)", args!(ts, ts));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'agent','Checked ~/demo_app README and saved profile')", args!(ts, tid));
        exec(&db, &json!({"action":"save_profile","key":"app_goal","value":"High quality compression","source":"Mac ~/demo_app README","context":"Verified from README","_origin_task_id":tid})).unwrap();
        let got = exec(&db, &json!({"action":"get","tier":"profile","key":"app_goal"})).unwrap();
        assert_eq!((got["profile"][0]["origin"]["task_id"].as_i64(), got["profile"][0]["origin"]["source"].as_str(), got["profile"][0]["origin"]["session_title"].as_str()), (Some(tid), Some("Mac ~/demo_app README"), Some("Learn About Me — Personal Audit")));
        db.run("insert into memory(tier,key,value,meta,updated) values('profile','legacy_note','Works on app. Source: Mac ~/demo_app README.','{}',?)", args!(ts));
        db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('calendar_sync','apple','open','Apple Calendar','{}',?,?)", args!(ts, ts));
        let res = backfill_origins(&db);
        assert!(res["memory_updated"].as_i64().unwrap_or(0) >= 1 && res["objects_updated"].as_i64().unwrap_or(0) >= 1);
        let leg = exec(&db, &json!({"action":"get","tier":"profile","key":"legacy_note"})).unwrap();
        assert_eq!((leg["profile"][0]["origin"]["task_id"].as_i64(), leg["profile"][0]["origin"]["source"].as_str()), (Some(tid), Some("Project: demo")));
        let obj_d: Value = serde_json::from_str(&s(&db.get("select data_json from objects where kind='calendar_sync'", &[]).unwrap()["data_json"])).unwrap();
        assert_eq!(obj_d["_origin"]["source"].as_str(), Some("Apple Calendar & Reminders"));
    }

    #[test]
    fn normalizes_freeform_categories_separates_exposures_from_acks_and_restores_archives() {
        assert_eq!(normalize_category("environment"), "environment");
        assert_eq!(normalize_category("Custom Tag"), "custom_tag");
        assert_eq!(normalize_category(""), "general");
        let db = Db::open(":memory:");
        exec(&db, &json!({"action":"save_profile","key":"approval_style","value":"Show exact recipient before outbound approval","category":"operating_style"})).unwrap();
        let row = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        let mid = row["id"].as_i64().unwrap();
        assert_eq!((row["category"].as_str(), row["exposures"].as_i64(), row["acks"].as_i64()), (Some("operating_style"), Some(0), Some(0)));
        record_exposures(&db, &[mid, mid, mid]);
        let after_exp = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        assert_eq!((after_exp["exposures"].as_i64(), after_exp["acks"].as_i64()), (Some(3), Some(0)));
        let idx_req = db.run("insert into requests(at,node,agent,text,context,status) values(1,'continuous','','sync','{\"personal_audit_mode\":\"sync\"}','direct')", &[]);
        let idx_tid = db.run("insert into tasks(request_id,title,status,at,updated) values(?,'Index My Life (Incremental Sync)','working',1,1)", args!(idx_req));
        let wrk_tid = db.run("insert into tasks(request_id,title,status,at,updated) values(0,'Book flight','working',1,1)", &[]);
        let sa = exec(&db, &json!({"action":"ack","ids":[mid],"helpful":true,"_origin_task_id":idx_tid})).unwrap();
        assert_eq!((&sa["ok"], &sa["acknowledged"], &sa["self_ack_ignored"], exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0]["acks"].as_i64()), (&json!(true), &json!(0), &json!(true), Some(0)));
        assert_eq!(exec(&db, &json!({"action":"ack","ids":[mid],"helpful":true,"_origin_task_id":wrk_tid})).unwrap()["acknowledged"], json!(1));
        let after_ack = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
        assert_eq!((after_ack["exposures"].as_i64(), after_ack["acks"].as_i64()), (Some(3), Some(1)));
        assert!(after_ack["utility"].as_f64().unwrap() > after_exp["utility"].as_f64().unwrap());
        exec(&db, &json!({"action":"archive","id":mid,"reason":"duplicate"})).unwrap();
        assert!(search(&db, "recipient approval", "profile", 5).is_empty());
        exec(&db, &json!({"action":"restore","id":mid})).unwrap();
        assert_eq!(search(&db, "recipient approval", "profile", 5).len(), 1);
        update_entry(&db, mid, &json!({"hidden": true})).unwrap();
        assert!(search(&db, "recipient approval", "profile", 5).is_empty());
    }
}
