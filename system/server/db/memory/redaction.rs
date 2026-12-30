use crate::db::now;
use hive_protocol::str_val as s;
use serde_json::{json, Value};

pub(super) const DEFAULT_STABILITY_DAYS: f64 = 45.0;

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

pub(super) fn meta_obj(r: &Value) -> Value { serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({})) }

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

pub(super) fn profile_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    let cat = normalize_category(m["category"].as_str().unwrap_or(""));
    add_telemetry(json!({"id":r["id"],"key":r["key"],"value":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, &cat)
}

pub(super) fn contact_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"name":r["key"],"relation":r["title"],"email":m["email"].as_str().unwrap_or(""),"phone":m["phone"].as_str().unwrap_or(""),"org":m["org"].as_str().unwrap_or(""),"notes":r["value"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "contacts")
}

pub(super) fn playbook_json(r: &Value) -> Value {
    let (m, upd) = (meta_obj(r), r["updated"].as_i64().unwrap_or(0));
    add_telemetry(json!({"id":r["id"],"host":r["key"],"title":r["title"],"steps":r["value"],"selectors":m["selectors"].as_str().unwrap_or(""),"verified_at":r["verified_at"],"updated":upd,"origin":origin_from_meta(&m, upd)}), r, &m, "playbooks")
}
