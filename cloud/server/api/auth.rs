//! Authentication, token cache, origin/host validation, file responses, and shared API helpers.
use super::file_preview;
use crate::{
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    util::{hash, random},
};
use serde_json::{json, Value};
use std::sync::Arc;

const KIT: &str = include_str!("../../../product-design/web/hive-kit.html");

pub(in crate::api) fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}

pub(in crate::api) fn token(req: &Req) -> String {
    req.headers
        .get("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .map(String::from)
        .or_else(|| req.cookie("hive"))
        .unwrap_or_else(|| req.q("key").into())
}

pub(in crate::api) fn with_token_cache<R>(hive: &Hive, f: impl FnOnce(&crate::hive::TokenCache) -> R) -> R {
    let rev = hive.db.tokens_rev();
    {
        let tc = hive.token_cache.lock().unwrap();
        if tc.rev == rev {
            return f(&tc);
        }
    }
    let rows = hive.db.all("select hash from tokens", &[]);
    let mut hashes = std::collections::HashSet::with_capacity(rows.len());
    let mut file_keys = std::collections::HashSet::with_capacity(rows.len());
    for r in rows {
        let h = s(&r["hash"]);
        if !h.is_empty() {
            file_keys.insert(file_key(&h));
            hashes.insert(h);
        }
    }
    let mut tc = hive.token_cache.lock().unwrap();
    if tc.rev != rev {
        tc.hashes = hashes;
        tc.file_keys = file_keys;
        tc.rev = rev;
    }
    f(&tc)
}

pub(in crate::api) fn valid(hive: &Hive, t: &str) -> bool {
    !t.is_empty() && with_token_cache(hive, |c| c.hashes.contains(&hash(t)))
}

pub(in crate::api) fn authed(hive: &Hive, req: &Req) -> bool {
    valid(hive, &token(req))
}

pub(in crate::api) fn session_cookie(token: &str) -> String {
    format!("hive={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000")
}

/// A read-only pass to Hive's stored files, derived from a sign-in and good for nothing else. A task view's sandboxed
/// frame sends no cookie, so its `/api/files/` links carry this instead of Hive's token.
pub(in crate::api) fn file_key(token_hash: &str) -> String {
    hash(&format!("files:{token_hash}"))
}

/// A task view or mini-app as served: Hive's Design Kit and SDK come first (so the page's own styles win), told which
/// task or app this is and the state its controls were left in.
pub(in crate::api) fn with_kit(hive: &Hive, html: &str, mut about: Value) -> String {
    if let Some(o) = about.as_object_mut() {
        o.entry("drafts").or_insert_with(|| crate::hive::catchup_view::get_drafts(&hive.db));
    }
    format!("<!doctype html>{}{html}", KIT.replace("/*hive*/{}", &about.to_string().replace('<', "\\u003c")))
}

/// A stored file, or only the slice a `Range: bytes=a-b` request asks for, read from disk without loading the rest:
/// Safari and the Mac app only play video they can seek this way. Supports `HEAD` without reading file bytes.
pub(in crate::api) fn file_res(req: &Req, path: &std::path::Path, name: &str) -> std::io::Result<Res> {
    let total = std::fs::metadata(path)?.len();
    let cap = (req.method != "HEAD" && file_preview::is_media_name(name) && total > file_preview::MEDIA_RANGE_CHUNK_BYTES)
        .then_some(file_preview::MEDIA_RANGE_CHUNK_BYTES);
    let res = file_preview::serve_local_range(req, path, file_preview::parse_byte_range(req, total, cap), total, |_| mime(name), &format!("inline; filename=\"{name}\""))?;
    Ok(if res.status == 416 { res } else { res.header("Cache-Control", "private, max-age=3600, immutable") })
}

pub(in crate::api) fn phone_token_matches(hive: &Hive, candidate: &str) -> bool {
    let k = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default();
    !k.is_empty() && !candidate.is_empty() && candidate == k
}

pub(in crate::api) fn phones(hive: &Hive, req: &Req) -> bool {
    phone_token_matches(hive, &token(req))
}

pub(in crate::api) fn new_token(hive: &Hive, node: &str) -> String {
    let t = random(24);
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(hash(&t), node, now()));
    t
}

fn split_host_port(host: &str) -> Option<(&str, &str)> {
    match host.strip_prefix('[') {
        Some(v6) => {
            let (n, rest) = v6.split_once(']')?;
            Some((n, match rest { "" => "", r if r.starts_with(':') && r.len() > 1 => &r[1..], _ => return None }))
        }
        None => match host.split_once(':') { Some((_, "")) => None, Some((n, p)) => Some((n, p)), None => Some((host, "")) },
    }
}

pub(in crate::api) fn owners(hive: &Hive, req: &Req) -> bool {
    if !req.peer.starts_with("127.0.0.1") || req.headers.contains_key("x-forwarded-for") { return false; }
    let Some((name, port)) = split_host_port(req.headers.get("host").map(String::as_str).unwrap_or("")) else { return false };
    ["127.0.0.1", "localhost", "::1"].contains(&name.to_ascii_lowercase().as_str()) && hive.local.rsplit(':').next() == Some(port)
}

pub(in crate::api) fn server_public_url(hive: &Hive) -> String {
    let cfg = crate::edge::load_config(&hive.db);
    if cfg.enabled && !cfg.worker_url.is_empty() { cfg.worker_url } else { hive.local.clone() }
}

pub(in crate::api) fn phone_pairing(hive: &Arc<Hive>) -> Result<(String, String), Res> {
    let url = server_public_url(hive);
    let f = hive.state.join("phone-token");
    let key = std::fs::read_to_string(&f).ok().filter(|k| k.len() >= 40).unwrap_or_else(|| {
        let k = random(32);
        let _ = hive_protocol::write_private_atomic(&f, k.as_bytes());
        k
    });
    hive.start_phone();
    Ok((url, key))
}

pub(in crate::api) fn ok_or(r: Result<Value, String>, code: u16) -> Res {
    match r {
        Ok(v) => Res::json(&v),
        Err(e) => Res::err(if e.starts_with("Fenced ") { 409 } else { code }, &e),
    }
}

pub(in crate::api) fn hydrated_nodes(hive: &Hive) -> Vec<Value> {
    let mut nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
    for n in &mut nodes {
        n["online"] = json!(crate::hive::node_online(n));
    }
    nodes
}

pub(in crate::api) fn safe_origin_and_host(hive: &Hive, req: &Req) -> bool {
    let edge_url = (req.peer == "cf-edge").then(|| crate::edge::load_config(&hive.db).worker_url).filter(|u| !u.is_empty());
    let edge_host = edge_url.as_deref().and_then(|u| hive_protocol::p2p::parse_edge_url(u).ok()).map(|(_, h, _, _)| h.to_ascii_lowercase());
    if let Some(host) = req.headers.get("host").map(String::as_str).filter(|h| !h.is_empty()) {
        if host.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';') { return false; }
        let Some((name, port)) = split_host_port(host) else { return false };
        if !port.is_empty() && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err()) { return false; }
        let low = name.to_ascii_lowercase();
        let host_ok = matches!(low.as_str(), "127.0.0.1" | "localhost" | "::1")
            || edge_host.as_deref().is_some_and(|eh| low == eh);
        if !host_ok { return false; }
    }
    if let Some(origin) = req.headers.get("origin").map(String::as_str).filter(|o| !o.is_empty()) {
        let low = origin.to_ascii_lowercase();
        let local_ok = |pre: &str| low.strip_prefix(pre).is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/'));
        let edge_origin_ok = edge_url.as_deref().is_some_and(|u| low == u.trim_end_matches('/').to_ascii_lowercase());
        if !(low == "null" || edge_origin_ok || local_ok("http://127.0.0.1") || local_ok("http://localhost") || local_ok("http://[::1]") || low.starts_with("chrome-extension://") || low.starts_with("safari-web-extension://") || low.starts_with("moz-extension://")) { return false; }
    }
    true
}

pub(in crate::api) fn id_q(req: &Req, k: &str) -> i64 {
    req.q(k).parse().unwrap_or(0)
}

pub(in crate::api) fn part_id(parts: &[&str], idx: usize) -> i64 {
    parts.get(idx).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0)
}

pub(in crate::api) fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8", "js" => "text/javascript", "css" => "text/css", "json" => "application/json",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "svg" => "image/svg+xml", "webp" => "image/webp",
        "pdf" => "application/pdf", "mp4" | "m4v" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "m4a" => "audio/mp4", "wav" => "audio/wav", "ogg" => "audio/ogg", "flac" => "audio/flac", "aac" => "audio/aac",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
