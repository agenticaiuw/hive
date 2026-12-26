//! Hive's HTTP API: dashboard, nodes, extension, Claude Code MCP, workspace IDE, and user sites.
use crate::{
    args,
    db::now,
    hive::Hive,
    http::{Req, Res},
    ops::{self, Actor},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub use crate::tools;
mod file_preview;
pub(crate) mod session_sync;
mod state;
#[cfg(test)] use state::subagent_tail_activity;
use state::{handle_autonomy, handle_complete_task, handle_owner_tasks, handle_post_tasks, handle_start_task, handle_state, handle_state_popup, handle_task_progress, provider_quotas, subagent_history, task_subagents};

const DASHBOARD: &str = include_str!("../../../product-design/web/index.html");
const KIT: &str = include_str!("../../../product-design/web/hive-kit.html");
const ICON: &[u8] = include_bytes!("../../../product-design/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#14110f","theme_color":"#14110f","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

fn s(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_default() }
pub fn hash(t: &str) -> String { Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() }
pub fn random(n: usize) -> String { let mut b = vec![0u8; n]; ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).ok(); b.iter().map(|x| format!("{x:02x}")).collect() }
fn token(req: &Req) -> String { req.headers.get("authorization").and_then(|a| a.strip_prefix("Bearer ")).map(String::from).or_else(|| req.cookie("hive")).unwrap_or_else(|| req.q("key").into()) }
fn with_token_cache<R>(hive: &Hive, f: impl FnOnce(&crate::hive::TokenCache) -> R) -> R {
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
fn valid(hive: &Hive, t: &str) -> bool { !t.is_empty() && with_token_cache(hive, |c| c.hashes.contains(&hash(t))) }
fn authed(hive: &Hive, req: &Req) -> bool { valid(hive, &token(req)) }
fn session_cookie(token: &str) -> String { format!("hive={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000") }
/// A read-only pass to Hive's stored files, derived from a sign-in and good for nothing else. A task view's sandboxed
/// frame sends no cookie, so its `/api/files/` links carry this instead of Hive's token.
fn file_key(token_hash: &str) -> String { hash(&format!("files:{token_hash}")) }
/// A task view or mini-app as served: Hive's Design Kit and SDK come first (so the page's own styles win), told which
/// task or app this is and the state its controls were left in.
fn with_kit(hive: &Hive, html: &str, mut about: Value) -> String {
    if let Some(o) = about.as_object_mut() { o.entry("drafts").or_insert_with(|| crate::db::catchup_view::get_drafts(&hive.db)); }
    format!("<!doctype html>{}{html}", KIT.replace("/*hive*/{}", &about.to_string().replace('<', "\\u003c")))
}
/// A stored file, or only the slice a `Range: bytes=a-b` request asks for, read from disk without loading the rest:
/// Safari and the Mac app only play video they can seek this way.
fn file_res(req: &Req, path: &std::path::Path, name: &str) -> std::io::Result<Res> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    let span = req.headers.get("range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')).and_then(|(a, b)| match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => Some((a, b.saturating_add(1).min(total))),
        (Ok(a), Err(_)) if b.trim().is_empty() => Some((a, total)),
        (Err(_), Ok(n)) if a.trim().is_empty() => Some((total.saturating_sub(n), total)),
        _ => None,
    });
    let span = span.filter(|(a, b)| a < b);
    let (start, end) = span.unwrap_or((0, total));
    let mut body = vec![0; (end - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut body)?;
    let res = Res::new(if span.is_some() { 206 } else { 200 }, mime(name), body).header("Accept-Ranges", "bytes").header("Cache-Control", "private, max-age=3600, immutable").header("Content-Disposition", &format!("inline; filename=\"{name}\""));
    Ok(if span.is_some() { res.header("Content-Range", &format!("bytes {start}-{}/{total}", end - 1)) } else { res })
}
fn phone_token_matches(hive: &Hive, candidate: &str) -> bool { let k = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default(); !k.is_empty() && !candidate.is_empty() && candidate == k }
fn phones(hive: &Hive, req: &Req) -> bool { phone_token_matches(hive, &token(req)) }
fn new_token(hive: &Hive, node: &str) -> String { let t = random(24); hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(hash(&t), node, now())); t }
fn split_host_port(host: &str) -> Option<(&str, &str)> {
    match host.strip_prefix('[') {
        Some(v6) => { let (n, rest) = v6.split_once(']')?; Some((n, match rest { "" => "", r if r.starts_with(':') && r.len() > 1 => &r[1..], _ => return None })) }
        None => match host.split_once(':') { Some((_, "")) => None, Some((n, p)) => Some((n, p)), None => Some((host, "")) },
    }
}
fn owners(hive: &Hive, req: &Req) -> bool {
    if !req.peer.starts_with("127.0.0.1") || req.headers.contains_key("x-forwarded-for") { return false; }
    let Some((name, port)) = split_host_port(req.headers.get("host").map(String::as_str).unwrap_or("")) else { return false };
    ["127.0.0.1", "localhost", "::1"].contains(&name.to_ascii_lowercase().as_str()) && hive.local.rsplit(':').next() == Some(port)
}
fn server_public_url(hive: &Hive) -> String {
    let cfg = crate::edge::load_config(&hive.db);
    if cfg.enabled && !cfg.worker_url.is_empty() { cfg.worker_url } else { hive.local.clone() }
}
fn phone_pairing(hive: &Arc<Hive>) -> Result<(String, String), Res> {
    let url = server_public_url(hive);
    let f = hive.state.join("phone-token");
    let key = std::fs::read_to_string(&f).ok().filter(|k| k.len() >= 40).unwrap_or_else(|| { let k = random(32); let _ = hive_protocol::write_private_atomic(&f, k.as_bytes()); k });
    hive.start_phone();
    Ok((url, key))
}
pub(super) fn ok_or(r: Result<Value, String>, code: u16) -> Res { match r { Ok(v) => Res::json(&v), Err(e) => Res::err(code, &e) } }

fn audit_folder(hive: &Hive, folder: &str, project: &str) -> Option<String> {
    let f = folder.trim();
    if !f.is_empty() && std::path::Path::new(f).is_dir() {
        return Some(f.into());
    }
    let p = project.trim();
    if !p.is_empty() {
        if let Some(path) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(p))
            .map(|r| s(&r["path"])).filter(|x| std::path::Path::new(x).is_dir())
        {
            return Some(path);
        }
        if let Ok(d) = hive.project_dir(p) {
            if d.is_dir() { return Some(d.to_string_lossy().into_owned()); }
        }
    }
    if let Some(r) = hive.repo.as_deref().filter(|r| r.is_dir()) {
        return Some(r.to_string_lossy().into_owned());
    }
    hive.db.all("select path from projects where trim(path)!='' order by updated desc limit 5", &[])
        .into_iter().map(|r| s(&r["path"])).find(|x| std::path::Path::new(x).is_dir())
}

pub(super) fn all_active_rules(hive: &Hive) -> Vec<Value> {
    hive.db.all("select * from rules where active=1 order by id", &[])
}

fn git_cache_key(dir: &str) -> (String, u128) {
    let mut cur = Some(std::path::Path::new(dir));
    for _ in 0..8 {
        let Some(d) = cur else { break };
        let dot_git = d.join(".git");
        if dot_git.exists() {
            let gd = if dot_git.is_dir() {
                dot_git
            } else if let Some(rel) = std::fs::read_to_string(&dot_git).ok().and_then(|t| t.trim().strip_prefix("gitdir:").map(|s| s.trim().to_string())) {
                let p = std::path::PathBuf::from(rel);
                if p.is_absolute() { p } else { d.join(p) }
            } else {
                break;
            };
            let head = std::fs::read_to_string(gd.join("HEAD")).unwrap_or_default();
            let oid = if let Some(r) = head.trim().strip_prefix("ref: ") {
                std::fs::read_to_string(gd.join(r.trim())).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| {
                    std::fs::read_to_string(gd.join("packed-refs")).ok().and_then(|pr| {
                        pr.lines().find_map(|l| l.strip_suffix(&format!(" {}", r.trim())).map(|sha| sha.trim().to_string()))
                    }).unwrap_or_default()
                })
            } else {
                head.trim().to_string()
            };
            let idx_mt = std::fs::metadata(gd.join("index")).and_then(|m| m.modified()).ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            return (oid, idx_mt);
        }
        cur = d.parent();
    }
    (String::new(), 0)
}

fn rules_rev(rules: &[Value]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for r in rules {
        r["id"].as_i64().unwrap_or(0).hash(&mut h);
        r["active"].as_i64().unwrap_or(1).hash(&mut h);
        s(&r["when_json"]).hash(&mut h);
        if r["when"].is_object() { r["when"].to_string().hash(&mut h); }
    }
    h.finish()
}

fn cached_scan_rule_refs(hive: &Hive, dir: &str, rules: &[Value]) -> crate::hive::RuleRefsPair {
    let (head_oid, idx_mt) = git_cache_key(dir);
    let key = (hive_protocol::canonical_folder(dir), head_oid, idx_mt, rules_rev(rules));
    if let Some(hit) = hive.rule_refs_cache.lock().unwrap().get(&key).cloned() {
        return hit;
    }
    let val = hive_protocol::rules::scan_rule_refs(dir, rules);
    let mut g = hive.rule_refs_cache.lock().unwrap();
    if g.len() >= 32 { g.clear(); }
    g.insert(key, val.clone());
    val
}

pub(super) fn rules_payload(hive: &Hive, rows: Vec<Value>, folder: &str, project: &str, include_refs: bool) -> Vec<Value> {
    let mut out: Vec<Value> = rows.into_iter().map(ops::hydrate_rule).collect();
    let mut refs_map = if include_refs {
        audit_folder(hive, folder, project).map(|dir| cached_scan_rule_refs(hive, &dir, &out).0).unwrap_or_default()
    } else {
        Default::default()
    };
    for r in &mut out {
        let rid = r["id"].as_i64().unwrap_or(0);
        r["code_refs"] = json!(refs_map.remove(&rid).unwrap_or_default());
    }
    out
}

fn safe_origin_and_host(hive: &Hive, req: &Req) -> bool {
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

fn with_account_defaults(hive: &Hive, mut status: Value) -> Value {
    for account in status["accounts"].as_array_mut().into_iter().flatten() {
        let id = s(&account["id"]);
        let (model, effort) = hive.catalog_default(&id).unwrap_or_default();
        let family = if id == "antigravity" { crate::hive::strip_effort_suffix(&model) } else { &model };
        account["default_model"] = json!(family);
        account["default_effort"] = json!(effort);
    }
    status["efforts"] = json!(hive.all_provider_efforts());
    status["health"] = crate::hive::router::health_map(hive);
    status
}

pub fn handle(hive: &Arc<Hive>, req: Req) -> Res {
    let t0 = std::time::Instant::now();
    let log_req = format!("{} {}", req.method, req.path);
    let is_long_poll = req.path == "/api/node/next"
        || (req.path == "/api/inbox" && req.q("wait").parse::<u64>().unwrap_or(0) > 0)
        || (req.path.starts_with("/api/apps/") && req.path.ends_with("/state") && req.q("after").parse::<i64>().unwrap_or(0) > 0)
        || (req.path == "/api/requests" && req.q("wait") == "1")
        || req.path == "/api/mcp";
    let ext_origin = req.headers.get("origin").filter(|o| {
        let l = o.to_ascii_lowercase();
        l.starts_with("safari-web-extension://") || l.starts_with("chrome-extension://") || l.starts_with("moz-extension://")
    }).cloned();
    let res = handle_inner(hive, req);
    let ms = t0.elapsed().as_millis();
    if !is_long_poll && ms >= 3000 {
        eprintln!("slow http ({ms}ms): {log_req} -> {}", res.status);
    }
    match ext_origin {
        Some(o) if !res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("access-control-allow-origin")) => {
            res.header("Access-Control-Allow-Origin", &o).header("Vary", "Origin")
        }
        _ => res,
    }
}

fn handle_inner(hive: &Arc<Hive>, req: Req) -> Res {
    let parts: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    // Device-facing Apple MDM/DDM, North Pole Santa Sync, and CRX3 extension endpoints accept
    // requests addressed to the owner's self-hosted hostname while blocking malformed Host headers.
    if matches!(parts.first().copied(), Some("mdm" | "santa" | "ext")) {
        if req.headers.get("host").is_some_and(|h| h.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';')) {
            return Res::err(400, "Malformed host header.");
        }
        if let Some(res) = crate::mdm::handle_public(hive, &req, &parts) {
            return res;
        }
    }
    if !safe_origin_and_host(hive, &req) {
        return Res::err(403, "Forbidden origin or host header (DNS rebinding / CSRF blocked).");
    }
    let m = req.method.as_str();
    let cached_asset = |ctype: &str, bytes: &[u8], cc: &str| -> Res {
        let h = bytes.iter().fold(0xcbf29ce484222325u64, |a, &b| (a ^ b as u64).wrapping_mul(0x100000001b3));
        let etag = format!("\"s-{h:016x}\"");
        if req.headers.get("if-none-match").is_some_and(|v| v.trim() == etag) {
            return Res::new(304, ctype, "").header("ETag", &etag).header("Cache-Control", cc);
        }
        Res::new(200, ctype, bytes).header("ETag", &etag).header("Cache-Control", cc)
    };
    match (m, parts.as_slice()) {
        ("GET", [""]) => return cached_asset("text/html; charset=utf-8", DASHBOARD.as_bytes(), "no-cache"),
        ("GET", ["inter.woff2"]) => {
            return cached_asset("font/woff2", include_bytes!("../../../product-design/inter.woff2").as_slice(), "public, max-age=604800")
                .header("Access-Control-Allow-Origin", "*")
        }
        ("GET", ["chat.js"]) => {
            return cached_asset("text/javascript", include_str!("../../../product-design/web/chat.js").as_bytes(), "no-cache")
        }
        ("GET", ["panels.js"]) => {
            return cached_asset("text/javascript", include_str!("../../../product-design/web/panels.js").as_bytes(), "no-cache")
        }
        ("GET", ["app.css"]) => {
            return cached_asset("text/css; charset=utf-8", include_str!("../../../product-design/web/app.css").as_bytes(), "no-cache")
        }
        ("GET", ["calm-rail-v5.js"]) => {
            return cached_asset("text/javascript", include_str!("../../../product-design/web/calm-rail-v5.js").as_bytes(), "no-cache")
        }
        ("GET", ["calm-rail-v5.css"]) => {
            return cached_asset("text/css; charset=utf-8", include_str!("../../../product-design/web/calm-rail-v5.css").as_bytes(), "no-cache")
        }
        ("GET", ["icon.png"] | ["favicon.ico"]) => return cached_asset("image/png", ICON, "public, max-age=86400"),
        ("GET", ["manifest.json"]) => return cached_asset("application/manifest+json", MANIFEST.as_bytes(), "public, max-age=3600"),
        ("OPTIONS", _) => {
            let mut r = Res::new(204, "text/plain", "");
            if let Some(o) = req.headers.get("origin").filter(|o| {
                let l = o.to_ascii_lowercase();
                l.starts_with("safari-web-extension://") || l.starts_with("chrome-extension://") || l.starts_with("moz-extension://")
            }) {
                r = r.header("Access-Control-Allow-Origin", o)
                    .header("Access-Control-Allow-Methods", "GET, POST, PATCH, PUT, DELETE, OPTIONS")
                    .header("Access-Control-Allow-Headers", "Authorization, Content-Type");
            }
            return r;
        }
        ("GET", ["health"]) => return Res::json(&json!({"ok":true,"version":hive.version})),
        ("POST", ["api", "login"]) => {
            let b = req.json();
            let supplied = s(&b["token"]);
            let ok = owners(hive, &req)
                || authed(hive, &req)
                || valid(hive, &supplied)
                || phones(hive, &req)
                || phone_token_matches(hive, &supplied);
            if !ok {
                return Res::err(403, "Open your dashboard on your Hive Server or pair with a Hive pairing link.");
            }
            return Res::json(&json!({"ok":true})).header("Set-Cookie", &session_cookie(&new_token(hive, "dashboard")));
        }
        ("GET", ["phone", "device"]) => {
            if !(phones(hive, &req) || authed(hive, &req)) {
                return Res::err(401, "Invalid iPhone key.");
            }
            let accept = hive_phone::accept(req.headers.get("sec-websocket-key").map(String::as_str).unwrap_or(""));
            let mut res = Res::new(101, "", "")
                .header("Upgrade", "websocket")
                .header("Connection", "Upgrade")
                .header("Sec-WebSocket-Accept", &accept);
            let (ver, bld) = (
                req.headers.get("x-hive-version").cloned().unwrap_or_default(),
                req.headers.get("x-hive-build").and_then(|v| v.parse().ok()).unwrap_or(0),
            );
            let (ver_edge, bld_edge) = (ver.clone(), bld);
            res.upgrade = Some(Box::new(move |conn| hive_phone::device(conn, ver, bld)));
            res.ws_upgrade = Some(Box::new(move |bridge| hive_phone::device_bridge(bridge, ver_edge, bld_edge)));
            return res;
        }
        ("POST", ["phone", "bootstrap", dev]) => {
            return if !(phones(hive, &req) || authed(hive, &req)) {
                Res::err(401, "Invalid iPhone key.")
            } else {
                match hive_phone::bootstrap::save(&hive.state, dev, &req.body) {
                    Ok(()) => Res::json(&json!({"ok":true})),
                    Err(e) => Res::err(409, e),
                }
            }
        }
        ("POST", ["mcp", t]) => {
            return match hive.mcp(t, &req.json()) {
                Err(e) => Res::err(404, &e),
                Ok(Some(v)) => Res::json(&v),
                Ok(None) => Res::new(202, "application/json", ""),
            }
        }
        ("GET" | "DELETE", ["mcp", _]) => return Res::new(405, "application/json", "").header("Allow", "POST"),
        ("POST", ["api", "pair"] | ["api", "pair", "phone"]) => {
            let b = req.json();
            let browser_authed = !parts.contains(&"phone") && s(&b["kind"]) == "browser" && authed(hive, &req);
            let allowed = owners(hive, &req) || browser_authed || crate::pairing::verify_pair_code(&hive.state, &s(&b["code"]));
            if !allowed {
                return Res::err(403, "Invalid or expired pairing code. Get a fresh link from Hive → Settings.");
            }
            if parts.contains(&"phone") {
                return phone_pairing(hive)
                    .map(|(u, t)| Res::json(&json!({"url":u,"token":t})))
                    .unwrap_or_else(|e| e);
            }
            return Res::json(&json!({
                "token": new_token(hive, &format!("{}:{}", s(&b["kind"]), s(&b["name"])))
            }));
        }
        ("GET", ["api", "server", "backup"]) => {
            if !(owners(hive, &req) || authed(hive, &req)) {
                return Res::err(403, "Owner only.");
            }
            return match crate::migrate::export(&hive.db) {
                Ok(b) => Res::new(200, "application/vnd.sqlite3", b)
                    .header("Content-Disposition", "attachment; filename=\"hive-backup.db\""),
                Err(e) => Res::err(500, &e),
            };
        }
        _ => {}
    }
    let file_pass = matches!((m, parts.as_slice()), ("GET", ["api", "files", key, _]) if with_token_cache(hive, |c| c.file_keys.contains(*key)));
    // A link that carries the key (the desktop apps open views and apps this way) trades it for the HttpOnly cookie at
    // once, so the page's own scripts never see Hive's token while its SDK can still reach this view's endpoints.
    if m == "GET" && valid(hive, req.q("key")) && matches!(parts.as_slice(), ["app", _] | ["api", "tasks" | "objects", _, "view"] | ["api", "tasks", _, "outcome", "view"] | ["api", "files", ..] | ["api", "file-preview"]) {
        let loc = file_preview::location_without_key(&req);
        return Res::new(302, "text/plain", "").header("Location", &loc).header("Set-Cookie", &session_cookie(req.q("key")));
    }
    if !(file_pass || authed(hive, &req)) {
        return Res::err(401, "Sign in to Hive first.");
    }
    let (b, id) = (req.json(), |i: usize| parts.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0));
    match (m, parts.as_slice()) {
        ("GET", ["api", "me"]) => Res::json(&json!({"ok":true,"version":hive.version})),
        ("GET", ["api", "pair", "ticket"]) => ok_or(crate::pairing::pair_ticket(&server_public_url(hive), &hive.state, false), 503),
        ("POST", ["api", "pair", "ticket"]) => ok_or(crate::pairing::pair_ticket(&server_public_url(hive), &hive.state, true), 503),
        ("GET", ["api", "server", "info"]) => Res::json(&json!({"address":server_public_url(hive),"os":std::env::consts::OS,"engine":hive.engine_name(),"version":hive.version})),
        ("POST", ["api", "server", "restore"]) => ok_or(crate::migrate::restore(&hive.state, &req.body).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "requests"]) => {
            let text = s(&b["text"]); if text.trim().is_empty() { return Res::err(400, "Say what you want."); }
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("req:{cmid}")) { return Res::json(&cached); }
            }
            let (node, agent, c) = (s(&b["node"]), s(&b["agent"]), &b["context"]);
            let site = crate::db::memory::normalize_host(&if s(&c["site"]).is_empty() { s(&c["url"]) } else { s(&c["site"]) });
            let req_rules = |n: String| ops::rules_for(hive, &[n], &site, &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
            if !agent.trim().is_empty() {
                let reply = "Staying in source session; use handoff with relevant context only if you need Hive's orchestrator or another device.";
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external',?)", args!(now(), node.clone(), agent, text, c.clone(), reply));
                return Res::json(&json!({"id":rid,"status":"external","reply":reply,"tasks":[],"rules":req_rules(node)}));
            }
            let rid = hive.owner_request(&node, &text, c);
            crate::db::catchup_view::clear_draft(hive, "chat:new");
            let folder = s(&c["folder"]);
            if !folder.trim().is_empty() { crate::db::catchup_view::clear_draft(hive, &format!("folder:{}", folder.trim())); }
            if req.q("wait") != "1" {
                let out = json!({"id":rid});
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("req:{cmid}"), out.clone()); }
                return Res::json(&out);
            }
            hive.wait_until(430_000, || hive.db.get("select * from requests where id=? and status not in ('new','planning')", args!(rid)));
            let r = hive.db.get("select * from requests where id=?", args!(rid)).unwrap_or(json!({}));
            let tasks = hive.db.all("select id,title,quote,status from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who in ('owner','orchestrator'))", args!(rid));
            let out = json!({"id":rid,"status":r["status"],"reply":r["reply"],"tasks":tasks,"rules":req_rules(node)});
            if !cmid.is_empty() { hive.dedup_sent_put(&format!("req:{cmid}"), out.clone()); }
            Res::json(&out)
        }
        ("GET", ["api", "requests", _]) => match hive.db.get("select id,status,reply from requests where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"request":r,"tasks":hive.db.all("select id,title,status,outcome,why,need from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who in ('owner','orchestrator'))", args!(id(2)))})),
            None => Res::err(404, "There is no such request."),
        },
        ("GET", ["api", "instructions", name]) => match hive.prompt(name) { Some(t) => Res::json(&json!({"text":t})), None => Res::err(404, "No such instructions.") },
        ("PUT", ["api", "instructions", name]) => ok_or(hive.set_prompt(name, &s(&b["text"])).map(|()| json!({"ok":true})), 400),
        ("GET", ["api", "models"]) => {
            let catalog: serde_json::Map<String, Value> = ["codex", "claude", "antigravity"]
                .into_iter()
                .map(|p| (p.into(), json!(hive.provider_models(p))))
                .collect();
            Res::json(&json!(catalog))
        }
        ("GET", ["api", "orchestrator"]) if req.q("page") == "recent" => {
            let lim = req.q("tail").parse::<i64>().unwrap_or(25).clamp(1, 200);
            let mut rows = hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id<?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff','orchestrator input') and (l.task_id=0 or l.who in ('hive','worker','handoff','monitor','orchestrator')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id desc limit ?3", args!(req.q("before").parse::<i64>().unwrap_or(i64::MAX), req.q("folder"), lim));
            rows.reverse(); Res::json(&json!(rows))
        }
        ("GET", ["api", "orchestrator"]) => Res::json(&json!(hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id>?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff','orchestrator input') and (l.task_id=0 or l.who in ('hive','worker','handoff','monitor','orchestrator')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id limit 2000", args!(id_q(&req, "after"), req.q("folder"))))),
        ("GET", ["api", "state"]) if req.q("view") == "popup" => handle_state_popup(hive, &req),
        ("GET", ["api", "state"]) => handle_state(hive, &req),
        ("GET", ["api", "projects"]) => Res::json(&json!(ops::list_projects(hive))),
        ("POST", ["api", "projects"]) => ok_or(ops::upsert_project_full(hive, Actor::owner(), &s(&b["slug"]), &s(&b["title"]), &s(&b["summary"]), b.get("default_nodes"), (b["path"].as_str(), b["node"].as_str())), 400),
        ("DELETE", ["api", "projects", slug]) => { hive.db.run("delete from projects where slug=?", args!(slug)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let res = hive_protocol::sync::apply(&dir, &b)?;
            ops::touch_project(hive, slug, &json!(["vm"]));
            hive.bump();
            Ok(res)
        }), 400),
        ("GET", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let target = if dir.is_dir() {
                dir
            } else {
                hive.db.get("select path from projects where lower(slug)=lower(?)", args!(slug))
                    .map(|r| std::path::PathBuf::from(s(&r["path"])))
                    .filter(|p| p.is_dir())
                    .ok_or_else(|| format!("No synced workspace for project `{slug}` on Hive Server yet."))?
            };
            hive_protocol::sync::pack(&target)
        }), 400),
        ("GET", ["api", "inspect"]) => ok_or(ops::inspect(hive, req.q("kind"), id_q(&req, "id"), req.q("name")).map(|v| hive.annotate_inspect_coordinator(v)), 400),
        ("GET", ["api", "tasks"]) => {
            let nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
            let by_session = !req.q("session").is_empty();
            let sess_aid = if by_session { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) } else { 0 };
            let mut rows = if by_session {
                ops::session_tasks(hive, req.q("session"), req.q("open") == "1")
            } else if req.q("status").is_empty() && req.q("open") == "1" {
                hive.db.all("select * from tasks where status in ('open','working','queued','waiting_on','needs','idle') order by updated desc limit 200", &[])
            } else {
                hive.db.all("select * from tasks where status=? order by updated desc limit 200", args!(if req.q("status").is_empty() { "done" } else { req.q("status") }))
            };
            for r in &mut rows {
                r["device"] = json!(task_device_label(r, &nodes)); if by_session && r["assignee"].is_null() { r["assignee"] = hive.db.get("select coalesce(assignee,'agent') as a from tasks where id=?", args!(r["id"].as_i64().unwrap_or(0))).map_or(json!("agent"), |v| v["a"].clone()); }
                hive.attach_coordinator_lease(r, if sess_aid > 0 { sess_aid } else { r["agent_id"].as_i64().unwrap_or(0) });
                if !by_session {
                    ops::enrich_task_deps(hive, r);
                    r["needs_is_error"] = json!(ops::is_needs_error_row(r));
                }
            }
            Res::json(&json!(rows))
        }
        ("GET", ["api", "tasks", "analytics"]) => Res::json(&crate::db::timing_analytics::build_analytics(hive, req.q("days").parse().unwrap_or(30), req.q("project"))),
        ("GET", ["api", "tasks", "analytics", "view"]) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &crate::db::timing_analytics::render_analytics_html(&crate::db::timing_analytics::build_analytics(hive, req.q("days").parse().unwrap_or(30), req.q("project"))), json!({"home":"/api/tasks/analytics"})))
            .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'"),
        ("GET", ["api", "tasks", _]) if req.q("view") == "popup" => {
            let Some(card) = hive.db.get(
                "select t.id, t.title, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,
                        l.who, l.text
                 from tasks t left join agents a on a.id=t.agent_id
                 left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','needs you','done')
                                          order by id desc limit 1)
                 where t.id=?",
                args!(id(2)),
            ) else {
                return Res::err(404, "There is no such task.");
            };
            let latest = card["text"].as_str().map(|text| {
                let visible = if card["who"] == "agent" { crate::hive::split_trailing_end_turn(text).0 } else { text };
                visible.chars().take(240).collect::<String>()
            });
            Res::json(&json!({
                "task": {"id": card["id"], "title": card["title"], "status": card["status"]},
                "latest": latest,
            }))
        }
        ("GET", ["api", "tasks", _]) => {
            let tid = id(2);
            let mut task = hive.db.get("select t.*, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' order by ft.id asc limit 1), (select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name, coalesce(a.session_title,'') as agent_session_title, case when t.agent_id>0 then (select count(*) from tasks tc where tc.agent_id=t.agent_id and tc.status!='dropped' and coalesce(tc.assignee,'agent')!='owner') else 1 end as agent_task_count, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(a.thread,'') as agent_thread, coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model, coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid));
            let aid = task.as_ref().and_then(|t| t["agent_id"].as_i64()).unwrap_or(0);
            if let Some(ref mut t) = task {
                let has_html = t["view_html"].as_str().is_some_and(|html| !html.trim().is_empty());
                t["has_view"] = json!(i32::from(has_html));
                t["has_custom_view"] = json!(has_html);
                t["origin"] = json!(hive_protocol::task_origin_label(&s(&t["source_node"])));
                ops::enrich_task_deps(hive, t);
                t["needs_is_error"] = json!(ops::is_needs_error_row(t));
                if let Some(m) = t.as_object_mut() { m.remove("view_html"); }
                let proj = s(&t["project"]);
                let p_lbl = hive.db.get("select title from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["title"])).unwrap_or_default();
                let st = crate::hive::session_naming::resolve_agent_session_title(&s(&t["agent_session_title"]), &s(&t["session_title"]), &proj, &p_lbl, t["agent_task_count"].as_i64().unwrap_or(1));
                if !st.is_empty() { t["session_title"] = json!(st); }
                if let Some(m) = t.as_object_mut() { m.remove("agent_session_title"); m.remove("agent_task_count"); }
                hive.attach_coordinator_lease(t, aid);
                session_sync::annotate_task(t);
            }
            let usage = (aid > 0).then(|| hive.db.usage_for(aid)).flatten();
            let (after, before, around, all, is_sess) = (id_q(&req, "after"), id_q(&req, "before"), id_q(&req, "around"), req.q("all") == "1", req.q("session") == "1");
            let lim = req.q("tail").parse::<i64>().ok().map(|n| n.clamp(10, 5000)).unwrap_or(if after == 0 && !all { 120 } else { 2000 });
            let mut has_older = false;
            let local_rows = if is_sess && before == 0 && around == 0 {
                let aname = task.as_ref().map(|t| s(&t["agent_name"])).unwrap_or_default();
                let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
                local_session_transcript(std::path::Path::new(&home), &aname, tid, after)
            } else { None };
            let mut log = if let Some(mut lr) = local_rows {
                if !all && after == 0 && lr.len() > lim as usize { has_older = true; lr.drain(..lr.len() - lim as usize); }
                lr
            } else {
                let scope_sql = if is_sess && aid > 0 { "(task_id in (select id from tasks where agent_id=?1) or (task_id=0 and request_id in (select request_id from tasks where agent_id=?1 and request_id>0) and who like 'owner%'))" } else { "(task_id=?1 or (task_id=0 and request_id>0 and request_id=(select request_id from tasks where id=?1) and who like 'owner%'))" };
                let scope_id = if is_sess && aid > 0 { aid } else { tid };
                if around > 0 {
                    let half = (lim / 2).max(30);
                    let mut pre = hive.db.all(&format!("select * from log where id<=?2 and {scope_sql} and who not in ('orchestrator input','session configuration','tool result','monitor') order by id desc limit ?3"), args!(scope_id, around, half + 1));
                    if pre.len() > half as usize { has_older = true; pre.truncate(half as usize); }
                    pre.reverse();
                    let post = hive.db.all(&format!("select * from log where id>?2 and {scope_sql} and who not in ('orchestrator input','session configuration','tool result','monitor') order by id asc limit ?3"), args!(scope_id, around, half));
                    pre.extend(post); pre
                } else if before > 0 {
                    let mut rows = hive.db.all(&format!("select * from log where id<?2 and {scope_sql} and who not in ('orchestrator input','session configuration','tool result','monitor') order by id desc limit ?3"), args!(scope_id, before, lim + 1));
                    if rows.len() > lim as usize { has_older = true; rows.truncate(lim as usize); }
                    rows.reverse(); rows
                } else if after == 0 && !all {
                    let mut rows = hive.db.all(&format!("select * from log where {scope_sql} and who not in ('orchestrator input','session configuration','tool result','monitor') order by id desc limit ?2"), args!(scope_id, lim + 1));
                    if rows.len() > lim as usize { has_older = true; rows.truncate(lim as usize); }
                    rows.reverse(); rows
                } else {
                    hive.db.all(&format!("select * from log where id>?2 and {scope_sql} and who not in ('orchestrator input','session configuration','tool result','monitor') order by id asc limit ?3"), args!(scope_id, after, lim))
                }
            };
            let mut sub_rows = if is_sess && aid > 0 {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id in (select id from tasks where agent_id=?) order by id desc limit 80", args!(aid))
            } else {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id=? order by id desc limit 80", args!(tid))
            };
            sub_rows.reverse();
            for r in log.iter().filter(|r| s(&r["who"]) == "subagent") { sub_rows.push(r.clone()); }
            let nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
            let subagents = task_subagents(hive, task.as_ref(), &sub_rows, &nodes);
            let is_ext_task = task.as_ref().is_some_and(|t| s(&t["agent_role"]) == "external" || s(&t["mode"]) == "external");
            let mut delivered_through_id: i64 = 0;
            let queued_from_at: i64 = if aid > 0 {
                if is_ext_task {
                    hive.db.get(
                        "select min(at) as ma from messages where to_agent=? and kind='inbox' and seen=0 and text not like 'Ambient Manager advisory:%' and text not like 'From hive %' and text not like 'From hive-dependency%' and text not like 'From orchestrator%'",
                        args!(aid),
                    ).and_then(|r| r["ma"].as_i64()).unwrap_or(0)
                } else {
                    delivered_through_id = hive.db.get(
                        "select max(id) as mid from log where agent_id=? and who in ('model input','session input','thinking','tool-item','command','agent','done','needs you')",
                        args!(aid),
                    ).and_then(|r| r["mid"].as_i64()).unwrap_or(0);
                    let worker_active = hive.db.get("select status from agents where id=?", args!(aid)).is_some_and(|r| s(&r["status"]) == "working");
                    if worker_active {
                        hive.db.get(
                            "select min(at) as ma from log where (agent_id=?1 or task_id in (select id from tasks where agent_id=?1)) and who='owner' and id>?2 and at>=?3",
                            args!(aid, delivered_through_id, now().saturating_sub(30_000)),
                        ).and_then(|r| r["ma"].as_i64()).unwrap_or(0)
                    } else { 0 }
                }
            } else { 0 };
            let settled_delivery = if is_ext_task { "read" } else { "" };
            for row in &mut log {
                let w = s(&row["who"]);
                if w == "owner" && aid > 0 {
                    let row_at = row["at"].as_i64().unwrap_or(0);
                    let row_id = row["id"].as_i64().unwrap_or(0);
                    let still_queued = queued_from_at > 0
                        && row_at >= queued_from_at.saturating_sub(500)
                        && (is_ext_task || row_id > delivered_through_id);
                    if still_queued { row["delivery"] = json!("queued"); }
                    else if !settled_delivery.is_empty() { row["delivery"] = json!(settled_delivery); }
                } else if w == "agent" { let t = s(&row["text"]); let (c, _) = crate::hive::split_trailing_end_turn(&t); if c.len() != t.len() { row["text"] = json!(c); } }
                else if !all && matches!(w.as_str(), "session input" | "model input") {
                    let t = s(&row["text"]);
                    if t.chars().nth(2000).is_some() {
                        row["text"] = json!(format!("{}…", hive_protocol::short(&t, 2000)));
                        row["truncated"] = json!(true);
                    }
                }
                hive_protocol::compact_log_row(row);
            }
            Res::json(&json!({"task":task,"usage":usage,"receipt":ops::task_receipt(hive, tid),"subagents":subagents,"queued_messages":hive.list_queued_messages(tid),"delivery_state":{"queued_from_at":queued_from_at,"delivered_through_id":delivered_through_id,"settled_delivery":settled_delivery},"log":log,"has_older":has_older}))
        }
        ("GET", ["api", "tasks", _, "outcome"]) => match crate::db::catchup_view::task_outcome_payload(hive, id(2)) {
            Some(row) => Res::json(&row).header("Cache-Control", "no-store"),
            None => Res::err(404, "Task not found."),
        },
        ("GET", ["api", "tasks", _, "outcome", "view"]) => {
            match crate::db::catchup_view::task_outcome_view_row(hive, id(2), req.q("rev").parse::<i64>().unwrap_or(0)) {
                Some(r) if !s(&r["outcome_html"]).trim().is_empty() => {
                    let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                    let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                    let html = s(&r["outcome_html"]).replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(&req)))));
                    Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"task":tid,"state":st})))
                        .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/settings/apply {host}/api/settings/catalog http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
                }
                _ => Res::err(404, "No interactive HTML outcome for this task."),
            }
        }
        ("POST", ["api", "tasks", _, "handoff-node"]) => ok_or(hive.handoff_task_node(id(2), &s(&b["target"]), &s(&b["reason"])), 400),
        ("POST", ["api", "nodes", "power"]) => Res::json(&hive.handle_node_power(&s(&b["node"]), &s(&b["state"]))),
        ("POST", ["api", "call", room, "signal"]) => ok_or(crate::db::builtin_apps::call_signal(room, &b), 400),
        ("GET", ["api", "call", room, "events"]) => ok_or(crate::db::builtin_apps::call_events(room, req.q("after").parse().unwrap_or(0), req.q("peer_id")), 400),
        ("GET", ["api", "setup", "export"]) => Res::json(&crate::db::setup::export_setup(hive))
            .header("Content-Disposition", "attachment; filename=\"my-hive.hive-setup.json\""),
        ("POST", ["api", "setup", "import"]) => ok_or(crate::db::setup::import_setup(hive, &b), 400),
        ("GET", ["api", "tasks", _, "inputs", _]) => {
            match hive.db.get("select text from log where id=? and task_id=? and who in ('session input','model input')", args!(id(4), id(2))) {
                Some(row) => Res::json(&row).header("Cache-Control", "no-store"),
                None => Res::err(404, "Input not found for this task."),
            }
        }
        ("GET", ["api", "tasks", _, "subagent", sub_id]) => subagent_history(hive, id(2), sub_id),
        ("POST", ["api", "tasks", _, "config"]) => match hive.update_task_config(id(2), &b) {
            Ok(v) => Res::json(&v),
            Err(e) => Res::err(if e == "No such task." { 404 } else { 400 }, &e),
        },
        ("GET", ["api", "owner-tasks"]) => handle_owner_tasks(hive),
        ("GET", ["api", "specialists"]) => Res::json(&json!({"specialists": crate::db::specialists::list_specialists(hive), "candidates": crate::db::specialists::detect_specialization_candidates(hive)})),
        ("POST", ["api", "specialists"]) => ok_or(crate::db::specialists::register_specialist(hive, &b), 400),
        ("POST", ["api", "specialists", _, "state"]) => ok_or(crate::db::specialists::set_specialist_state(hive, id(2), &s(&b["status"]), b["task_id"].as_i64(), b["agent_id"].as_i64()), 400),
        ("POST", ["api", "tasks"]) => handle_post_tasks(hive, &b),
        ("POST", ["api", "tasks", _, "grant"]) => ok_or(ops::grant_nodes(hive, Actor::owner(), id(2), &crate::hive::list(&b["nodes"])).map(|n| json!({"ok":true,"nodes":n})), 400),
        ("POST", ["api", "tasks", _, "message"]) => {
            let tid = id(2);
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("msg:{tid}:{cmid}")) { return Res::json(&cached); }
            }
            let txt = if s(&b["mode"]) == "plan" { format!("[PLAN MODE: outline a plan and wait before editing]\n{}", s(&b["text"])) } else { s(&b["text"]) };
            let fu_id = b["follows_up_task_id"].as_i64().unwrap_or(0);
            let want_queue = b["queue"] == true || s(&b["delivery"]) == "queue";
            let desktop_delivered = !want_queue && s(&b["delivery"]) == "desktop_ui";
            let res = if want_queue { hive.queue_owner_message(tid, &txt, fu_id) } else { hive.message_task_with_delivery(tid, 0, &txt, "owner", fu_id, desktop_delivered).map(|()| json!({"ok":true,"queued":false,"delivery":if desktop_delivered { "desktop_ui" } else { "server" }})) };
            ok_or(res.map(|out| {
                crate::db::catchup_view::clear_draft(hive, &format!("chat:{tid}"));
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("msg:{tid}:{cmid}"), out.clone()); }
                out
            }), 409)
        }
        ("DELETE", ["api", "tasks", _, "queue", _]) => ok_or(hive.cancel_queued_message(id(2), id(4)), 404),
        ("POST", ["api", "tasks", _, "queue", _, "send"]) => ok_or(hive.send_queued_message_now(id(2), id(4)), 409),
        ("POST", ["api", "tasks", _, "clarify"]) => {
            let tid = id(2);
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("clarify:{tid}:{cmid}")) { return Res::json(&cached); }
            }
            let desktop_delivered = s(&b["delivery"]) == "desktop_ui";
            ok_or(ops::answer_clarification(hive, tid, &b).inspect(|out| {
                if desktop_delivered { hive.db.run("update messages set seen=1 where id=(select max(id) from messages where to_task=? and kind='inbox' and seen=0)", args!(tid)); }
                crate::db::catchup_view::clear_draft(hive, &format!("chat:{tid}"));
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("clarify:{tid}:{cmid}"), out.clone()); }
            }), 400)
        }
        ("POST", ["api", "tasks", _, "progress"]) => handle_task_progress(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "end"]) => {
            let tid = id(2);
            let mut payload = b.clone();
            if payload["done"] != true {
                let task_aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
                let has_pending_apr = ops::has_pending_approval(hive, task_aid, tid);
                let mut deps = crate::hive::Hive::parse_depends_on(&payload["depends_on"]);
                for d in crate::hive::Hive::parse_depends_on(&payload["depends_on_json"]) { if d > 0 && !deps.contains(&d) { deps.push(d); } }
                let eff_deps = if !deps.is_empty() { deps } else { hive.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(tid)).map(|r| hive.task_deps(&r)).unwrap_or_default() };
                let pausing_needs = hive.unresolved_deps(&eff_deps).is_empty() && payload["is_error"] != true;
                if has_pending_apr {
                    if let Some(m) = payload.as_object_mut() { m.remove("options"); m.remove("fields"); }
                } else if pausing_needs && !s(&payload["why"]).trim().is_empty() && !s(&payload["need"]).trim().is_empty() {
                    let fields = match ops::normalize_clarify_fields(&payload["fields"]) { Ok(f) => f, Err(e) => return Res::err(400, &e) };
                    if !fields.is_empty() { payload["fields"] = json!(fields); }
                    if !fields.is_empty() && payload["options"].as_array().is_none_or(Vec::is_empty) {
                        payload["options"] = json!([{"label":"Approve & continue","detail":"","recommended":true}]);
                    } else {
                        match crate::hive::Hive::normalize_pause_options(&payload["options"]) {
                            Ok(opts) => { payload["options"] = json!(opts); }
                            Err(e) => return Res::err(400, &e),
                        }
                    }
                }
                let (out_html, out_diff) = (s(&payload["outcome_html"]), s(&payload["outcome_diff"]));
                if !out_html.trim().is_empty() { if let Err(e) = crate::db::view_guard::validate_outcome_html(&out_html) { return Res::err(400, &e); } }
                if pausing_needs {
                    let (w, n) = if has_pending_apr { (String::new(), String::new()) } else { (s(&payload["why"]), s(&payload["need"])) };
                    match hive.prepare_pause_outcome(tid, &s(&payload["outcome"]), &w, &n, !out_html.trim().is_empty() || !out_diff.trim().is_empty()) {
                        Ok(prepared) => { payload["outcome"] = json!(prepared); }
                        Err(e) => return Res::err(400, &e),
                    }
                }
            }
            ok_or(hive.end_task(tid, &payload).map(|()| {
                if payload["done"] == true {
                    hive.db.run("update tasks set started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(now(), tid));
                    hive.bump();
                }
                json!({"ok":true})
            }), 400)
        }
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "pause"]) => ok_or(hive.pause_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "resume"]) => ok_or(hive.resume_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "pin"]) => {
            let Some(pinned) = b["pinned"].as_bool() else { return Res::err(400, "Choose whether to pin this agent."); };
            let tid = id(2);
            let Some(row) = hive.db.get("select agent_id from tasks where id=?", args!(tid)) else { return Res::err(404, "Unknown task."); };
            let (aid, v) = (row["agent_id"].as_i64().unwrap_or(0), if pinned { 1i64 } else { 0i64 });
            if aid > 0 { hive.db.run("update tasks set pinned=? where id=? or agent_id=?", args!(v, tid, aid)); } else { hive.db.run("update tasks set pinned=? where id=?", args!(v, tid)); }
            hive.bump(); Res::json(&json!({"ok":true,"pinned":pinned}))
        }
        ("POST", ["api", "tasks", _, "rename"]) => ok_or(ops::rename_task_session(hive, id(2), &s(&b["title"]), &s(&b["reason"])), 400),
        ("POST", ["api", "tasks", _, "workspace"]) => ok_or(ops::attach_task_workspace(hive, id(2), &s(&b["path"]), &s(&b["title"]), &s(&b["slug"]), &s(&b["node"]), &s(&b["summary"])), 400),
        ("POST", ["api", "tasks", _, "review"]) => {
            let Some(reviewed) = b["reviewed"].as_bool() else { return Res::err(400, "Choose whether to mark reviewed."); };
            let tid = id(2);
            let Some(row) = hive.db.get("select status, updated, mode, agent_id from tasks where id=?", args!(tid)) else { return Res::err(404, "Unknown task."); };
            let (is_checklist, st, aid) = (row["mode"] == "checklist", s(&row["status"]), row["agent_id"].as_i64().unwrap_or(0));
            let allow_status = matches!(st.as_str(), "done" | "needs" | "idle" | "open" | "waiting_on" | "queued");
            if reviewed && (!allow_status || (!matches!(st.as_str(), "done" | "needs") && hive.has_unanswered_owner_messages(tid, aid)) || (!is_checklist && b["review_updated"].is_number() && b["review_updated"] != row["updated"])) {
                return Res::err(409, "This result changed. Review it again.");
            }
            if reviewed { let v0 = row["updated"].as_i64().unwrap_or(1).max(1); hive.db.run("update tasks set reviewed_at=max(coalesce(updated,1),?), checked_at=max(coalesce(checked_at,0),?), checked_log_id=max(coalesce(checked_log_id,0),coalesce((select max(id) from log where task_id=?),0)) where id=?", args!(v0, now(), tid, tid)); } else { hive.db.run("update tasks set reviewed_at=0 where id=?", args!(tid)); }
            let v = hive.db.get("select coalesce(reviewed_at,0) as v from tasks where id=?", args!(tid)).and_then(|r| r["v"].as_i64()).unwrap_or(0);
            // When all visible checklist/external tasks in a session are now read, also mark the hidden parent container task read so Home never shows a phantom "1 unread".
            if reviewed && (is_checklist || row["mode"] == "external") && aid > 0 {
                let rem = hive.db.get("select 1 from tasks where agent_id=? and mode in ('checklist','external') and status in ('done','needs') and (coalesce(reviewed_at,0)=0 or reviewed_at<updated) limit 1", args!(aid)).is_some();
                if !rem { hive.db.run("update tasks set reviewed_at=max(coalesce(updated,1),1) where agent_id=? and mode not in ('checklist','external') and status='done'", args!(aid)); }
            }
            hive.bump();
            Res::json(&json!({"ok":true,"reviewed_at":v}))
        }
        ("POST", ["api", "external", "retry-wakes"]) => Res::json(&hive.retry_pending_external_wakes()),
        ("GET", ["api", "tasks", _, "catchup", "view"]) => match crate::db::catchup_view::catchup_snapshot(hive, id(2)) {
            Ok(mut snap) => {
                let tid = id(2);
                if req.q("embed") == "1" { snap["embed"] = json!(true); }
                Res::new(200, "text/html; charset=utf-8", with_kit(hive, &crate::db::catchup_view::render_catchup_html(&snap), json!({"home": format!("/api/tasks/{tid}/catchup")})))
                    .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'self' http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: 'self' http://127.0.0.1:* http://localhost:*; media-src data: blob: 'self' http://127.0.0.1:* http://localhost:*; font-src data: 'self'; connect-src 'self' http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:*; form-action 'none'")
            }
            Err(e) => Res::err(404, &e),
        },
        ("POST", ["api", "tasks", _, "catchup", "action"]) => ok_or(crate::db::catchup_view::handle_catchup_action(hive, id(2), &b), 400),
        ("POST", ["api", "tasks", _, "start"]) => handle_start_task(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "complete"]) => handle_complete_task(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "action"]) => ok_or(hive.view_action(id(2), &b), 409),
        ("GET" | "POST", ["api", "tasks", _, "state"]) => ok_or(ops::task_state(hive, id(2), if m == "GET" { &Value::Null } else { &b }).map(|st| json!({"state":st})), 404),
        ("GET", ["api", "tasks", _, "context"]) => task_context(hive, id(2), req.q("q"), req.q("limit").parse().unwrap_or(8)),
        ("POST", ["api", "tasks", _, "publish-addon"]) => ok_or(ops::publish_sanitized_workspace(hive, id(2), &s(&b["title"]), &s(&b["description"])), 400),
        ("POST", ["api", "tasks", _, "use_interface"]) => ok_or(ops::use_interface(hive, id(2), &s(&b["slug"]), &b["state"]).map(|m| json!({"ok":true,"message":m})), 400),
        // The agent's own page (plus automatic Session Summary / Decision Panel), locked down to Hive's files, font, and task state.
        ("GET", ["api", "tasks", _, "view"]) => match hive.db.get("select id, title, status, outcome, progress, why, need, coalesce(needs_is_error,0) as needs_is_error, project, agent_id, request_id, at, updated, view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() || (s(&r["status"]) == "needs" && !ops::is_needs_error_row(&r)) => {
                let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                let raw_html = if req.q("composer") == "1" {
                    crate::db::catchup_view::custom_task_view(hive, &r)
                } else {
                    crate::db::catchup_view::task_view_with_summary(hive, &r)
                };
                if req.q("raw") == "1" {
                    return Res::json(&json!({"task": tid, "title": s(&r["title"]), "html": raw_html, "state": st, "rev": r["view_rev"].as_i64().unwrap_or(0)}));
                }
                let html = raw_html.replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(&req)))));
                Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"task":tid,"state":st})))
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/drafts http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
            }
            _ => Res::err(404, "No HTML dashboard for this task yet."),
        },
        ("PUT" | "POST", ["api", "tasks", _, "view"]) => {
            let live_url = s(&b["url"]);
            let raw_html = s(&b["html"]);
            let (html_out, enforce) = if !live_url.trim().is_empty() {
                match wrap_live_dashboard_url(live_url.trim(), &raw_html) {
                    Ok(h) => (h, false),
                    Err(e) => return Res::err(400, &e),
                }
            } else {
                (raw_html, b["enforce"].as_bool().unwrap_or(false))
            };
            ok_or(ops::set_task_view_checked(hive, id(2), &html_out, &b["state"], enforce).map(|m| json!({"ok":true,"message":m})), 400)
        }
        ("GET", ["api", "ui", "kit-guide"]) => Res::json(&json!({"guide": ops::KIT_GUIDE})),
        ("GET", ["api", "sessions"]) => {
            let tid = req.q("task").parse::<i64>().unwrap_or(0);
            let aid = if tid > 0 { hive.db.get("select coalesce(agent_id,0) as a from tasks where id=?", args!(tid)).and_then(|r| r["a"].as_i64()).unwrap_or(0) } else if !req.q("session").trim().is_empty() { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) } else { 0 };
            let mut rows = ops::list_sessions_for(hive, tid, aid);
            hive.annotate_session_coordinators(&mut rows);
            session_sync::annotate_sessions(&mut rows);
            Res::json(&json!(rows))
        }
        ("POST", ["api", "sessions", sid, "transfer"]) => session_sync::handle_transfer(hive, sid, &b),
        ("POST", ["api", "sessions"]) => {
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("sess:{cmid}")) { return Res::json(&cached); }
            }
            ok_or(hive.start_direct_session(&b).inspect(|out| {
                crate::db::catchup_view::clear_draft(hive, "chat:new");
                let folder = s(&b["folder"]);
                if !folder.trim().is_empty() { crate::db::catchup_view::clear_draft(hive, &format!("folder:{}", folder.trim())); }
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("sess:{cmid}"), out.clone()); }
            }), 400)
        }
        ("GET", ["api", "addons", "marketplace"]) => Res::json(&ops::search_addons(hive, req.q("q"))),
        ("POST", ["api", "addons", "publish"]) => {
            let slug = s(&b["slug"]);
            if b["gated"] == true {
                let mut ui_args = json!({"action": "publish_addon", "slug": slug});
                let aid = s(&b["approval_id"]);
                if !aid.trim().is_empty() { ui_args["approval_id"] = json!(aid.trim()); }
                ok_or(hive.run_gated_ui_action(&ui_args, &s(&b["session"]), b["task"].as_i64().unwrap_or(0)), 400)
            } else {
                ok_or(ops::publish_addon(hive, &slug).inspect(|_| {
                    let _ = ops::resolve_matching_approvals(hive, "publish_addon", &format!("Owner published add-on {slug} to Marketplace"), &slug);
                }), 400)
            }
        }
        ("POST", ["api", "addons", "install"]) => {
            let slug = s(&b["slug"]);
            ok_or(ops::install_addon(hive, &slug).inspect(|_| {
                let _ = ops::resolve_matching_approvals(hive, "install_addon", &format!("Owner installed add-on {slug}"), &slug);
            }), 400)
        }
        ("GET", ["api", "voice", "status"]) => Res::json(&ops::voice_status(hive)),
        ("POST", ["api", "voice", "settings"]) => ok_or(ops::save_voice_settings(hive, &b), 400),
        ("POST", ["api", "voice", "install"]) => ok_or(ops::install_vm_parakeet(hive), 500),
        ("POST", ["api", "voice", "transcribe"]) => {
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Res::err(400, "Invalid audio data") }
            } else { req.body.clone() };
            ok_or(ops::transcribe_voice(hive, &data), 503)
        }
        ("GET", ["api", "tts", "status"]) => Res::json(&ops::tts_status(hive)),
        ("POST", ["api", "tts", "settings"]) => ok_or(ops::save_tts_settings(hive, &b), 400),
        ("POST", ["api", "tts", "install"]) => ok_or(ops::install_vm_tts(hive), 500),
        ("GET", ["api", "tts", "unread"]) => Res::json(&ops::unread_tts_queue(hive, id_q(&req, "task"))),
        ("POST", ["api", "tts", "speak"]) => match ops::synthesize_tts(hive, &s(&b["text"]), b["speed"].as_f64(), b["voice_id"].as_i64()) {
            Ok(wav) => Res::new(200, "audio/wav", wav).header("Cache-Control", "no-store"),
            Err(e) => Res::err(503, &e),
        },
        ("GET", ["api", "apps"]) => Res::json(&json!(ops::list_apps(hive))),
        ("POST", ["api", "apps"]) => ok_or(ops::save_app(hive, &b), 400),
        ("PATCH", ["api", "apps", slug]) => ok_or(ops::update_app_meta(hive, slug, &b), 400),
        ("POST", ["api", "apps", "import"]) => ok_or(ops::import_addon(hive, &b), 400),
        ("DELETE", ["api", "apps", slug]) => { hive.db.run("delete from apps where slug=?", args!(slug)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "apps", slug, "export"]) => ok_or(ops::export_addon(hive, slug), 404),
        ("GET", ["api", "apps", slug, "state"]) => {
            let after = id_q(&req, "after");
            let read_state = || {
                let row = hive.db.get("select state_json, version from apps where slug=?", args!(slug))?;
                let ver = row["version"].as_i64().unwrap_or(1);
                (after <= 0 || ver > after).then(|| {
                    let st = serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}));
                    json!({"version": ver, "state": st})
                })
            };
            match if after > 0 { hive.wait_until(25_000, read_state) } else { read_state() } {
                Some(v) => Res::json(&v),
                None => match hive.db.get("select state_json, version from apps where slug=?", args!(slug)) {
                    Some(row) => Res::json(&json!({"version": row["version"], "state": serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}))})),
                    None => Res::err(404, "No such app."),
                },
            }
        }
        ("POST", ["api", "apps", slug, "state"]) => ok_or(ops::update_app_state(hive, slug, &b), 400),
        // An app opened on its own has no task to steer, so what its controls ask for becomes a new request for the orchestrator.
        ("POST", ["api", "apps", slug, "action"]) => ok_or(ops::update_app_state(hive, slug, &b["state"]).map(|st| json!({"ok":true,"id":hive.owner_request(&format!("{slug} app"), &ops::action_text(&format!("the \"{slug}\" app"), &b, &st["state"]), &json!({"interface":slug}))})), 404),
        ("POST", ["api", "apps", slug, "tweak"]) => ok_or(hive.tweak_app(slug), 404),
        ("GET", ["app", slug]) => match hive.db.get("select html, state_json from apps where slug=?", args!(slug)) {
            Some(r) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &s(&r["html"]), json!({"app":slug,"state":serde_json::from_str::<Value>(&s(&r["state_json"])).unwrap_or(json!({}))})))
                .header("Content-Security-Policy", "default-src 'self' 'unsafe-inline' data: blob:; frame-src 'self' http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: https: http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: https: http://127.0.0.1:* http://localhost:*; connect-src 'self' https: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* wss: blob: data:; form-action 'none'"),
            None => Res::err(404, "No such app."),
        },
        ("GET", ["api", "drafts"]) => Res::json(&if req.q("with_ts") == "1" {
            crate::db::catchup_view::get_drafts_with_ts(&hive.db)
        } else {
            crate::db::catchup_view::get_drafts(&hive.db)
        }),
        ("POST", ["api", "drafts"]) => ok_or(crate::db::catchup_view::set_draft_at(hive, &s(&b["key"]), &s(&b["text"]), b["client_ts"].as_i64()), 400),
        ("GET", ["api", "changelog"]) => {
            let changes = hive.repo.as_deref().map(|r| crate::vm::recent_changes(r, "", 10)).unwrap_or_default();
            Res::json(&json!({"commit": hive.version, "changes": changes}))
        }
        ("GET", ["api", "log"]) => Res::json(&json!(hive.db.all("select * from log where id > ? and (?=0 or request_id=?) order by id desc limit ?", args!(id_q(&req, "after"), id_q(&req, "request"), id_q(&req, "request"), req.q("limit").parse::<i64>().unwrap_or(300))))),
        ("GET", ["api", "rules"]) => {
            let base = if [req.q("site"), req.q("folder"), req.q("app"), req.q("node"), req.q("project")].iter().all(|x| x.is_empty()) {
                all_active_rules(hive)
            } else {
                ops::rules_for(hive, &[req.q("node").into()], req.q("site"), req.q("app"), req.q("folder"), req.q("project"))
            };
            Res::json(&json!(rules_payload(hive, base, req.q("folder"), req.q("project"), req.q("include_refs") == "1")))
        }
        ("POST", ["api", "rules", _, "override"]) => ok_or(ops::override_rule(hive, id(2)), 404),
        ("POST", ["api", "audit", "intent"]) => {
            let req_folder = s(&b["folder"]);
            if !req_folder.trim().is_empty() && !std::path::Path::new(req_folder.trim()).is_dir() {
                return Res::err(400, "Folder does not exist.");
            }
            let folder = audit_folder(hive, &req_folder, &s(&b["project"])).unwrap_or_default();
            let all_rules = hive.db.all("select id, active from rules order by id", &[]);
            let findings = if folder.is_empty() { vec![] } else { hive_protocol::rules::intent_audit(&folder, &all_rules) };
            let scope = if folder.is_empty() { String::new() } else { format!("folder:{}", hive_protocol::canonical_folder(&folder)) };
            let mut counts = serde_json::Map::new();
            for f in &findings {
                let k = s(&f["kind"]);
                let n = counts.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
                counts.insert(k, json!(n));
            }
            let mut obj = json!({
                "kind": "intent_audit",
                "scope": scope,
                "status": if findings.is_empty() { "clean" } else { "open" },
                "title": format!("Intent audit: {} finding{}", findings.len(), if findings.len() == 1 { "" } else { "s" }),
                "data": {
                    "folder": folder,
                    "total": findings.len(),
                    "counts": counts,
                    "findings": findings.iter().take(200).cloned().collect::<Vec<_>>(),
                }
            });
            if let Some(eid) = hive.db.get("select id from objects where kind='intent_audit' and lower(scope)=lower(?) order by updated desc limit 1", args!(scope)).and_then(|r| r["id"].as_i64()) {
                obj["id"] = json!(eid);
            }
            let _ = ops::put_object(hive, &obj);
            Res::json(&json!({"ok": true, "folder": folder, "findings": findings}))
        }
        ("POST", ["api", "audit", "plan"]) => {
            let req_folder = s(&b["folder"]);
            let proj = s(&b["project"]);
            let folder = audit_folder(hive, &req_folder, &proj)
                .or_else(|| (!proj.is_empty()).then(|| hive.project_dir(&proj).ok()).flatten().filter(|d| d.is_dir()).map(|d| d.to_string_lossy().into_owned()))
                .unwrap_or_default();
            if folder.is_empty() || !std::path::Path::new(&folder).is_dir() {
                return Res::err(400, "Folder is not accessible on Hive Server.");
            }
            let all_rules = hive.db.all("select id, active from rules order by id", &[]);
            Res::json(&hive_protocol::rules::audit_plan(&folder, &all_rules))
        }
        ("GET", ["api", "sync", "peer"]) => Res::json(&ops::sync_peer_export(hive, req.q("since").parse::<i64>().unwrap_or(0))),
        ("POST", ["api", "sync", "peer"]) => Res::json(&ops::sync_peer_import(hive, &b)),
        ("GET", ["api", "approvals"]) => Res::json(&json!(ops::list_approvals(hive, req.q("status")))),
        ("POST", ["api", "approvals"]) => ok_or(ops::request_external_approval(hive, &b), 400),
        ("GET", ["api", "approvals", aid]) => match ops::get_approval(hive, aid) { Some(a) => Res::json(&a), None => Res::err(404, "No such approval request.") },
        ("POST", ["api", "approvals", "policy"]) => ok_or(ops::set_approval_policy(hive, &s(&b["tool"]), &s(&b["action"]), b["allow"].as_bool().unwrap_or(false)), 400),
        ("POST", ["api", "approvals", aid, "decide"]) => ok_or(ops::decide_approval(hive, aid, &b), 400),
        ("POST", ["api", "approvals", "resolve-event"]) => ok_or(ops::resolve_matching_approvals(hive, &s(&b["event"]), &s(&b["detail"]), &s(&b["target"])), 400),
        ("POST", ["api", "rules"]) => ok_or(ops::add_rule_replacing(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0)).map(|rid| { ops::set_rule_meta(hive, rid, &s(&b["check_cmd"]), &b["when"]); json!({"id":rid,"open_decisions":crate::db::manager::open_decisions(hive, &s(&b["scope"])).len()}) }), 400),
        ("POST", ["api", "rules", "consolidate"]) => Res::json(&crate::db::consolidate_rules(hive, &b)),
        ("GET", ["api", "knowledge", "health"]) => Res::json(&crate::db::manager::health_report(hive)),
        ("GET", ["api", "knowledge", "view"]) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &crate::db::kb_view::render_html_with_focus(&crate::db::kb_view::snapshot_for_view(hive, req.q("tab")), req.q("tab"), req.q("chrome") == "single", req.q("focus")), json!({"home":"/api/knowledge"})))
            .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'"),
        ("GET", ["api", "knowledge", "slice"]) => Res::json(&crate::db::kb_view::slice(hive, req.q("tab"), req.q("item").parse::<i64>().unwrap_or(0))),
        ("POST", ["api", "knowledge", "action"]) => ok_or(crate::db::kb_view::handle_action(hive, &b), 400),
        ("POST", ["api", "knowledge", "state"]) => Res::json(&json!({"ok": true})),
        ("POST", ["api", "knowledge", "consolidate"]) => Res::json(&if s(&b["mode"]) == "hygiene" { crate::db::manager::run_hygiene(hive) } else { crate::db::manager::run_manager_cycle(hive) }),
        ("POST", ["api", "knowledge", "resolve"]) => ok_or(crate::db::manager::resolve_decision(hive, b["id"].as_i64().unwrap_or(0), &s(&b["choice"])), 400),
        ("POST", ["api", "knowledge", "restore"]) => ok_or(crate::db::manager::restore_item(hive, &s(&b["kind"]), b["id"].as_i64().unwrap_or(0)), 400),
        ("PUT" | "PATCH", ["api", "rules", _]) => ok_or(ops::update_rule(hive, Actor::owner(), id(2), b.get("text").and_then(Value::as_str), b.get("scope").and_then(Value::as_str)).inspect(|_| { if b.get("check_cmd").is_some() || b.get("when").is_some() { ops::set_rule_meta(hive, id(2), &s(&b["check_cmd"]), &b["when"]); } }), 400),
        ("DELETE", ["api", "rules", _]) => ok_or(ops::delete_rule(hive, Actor::owner(), id(2)).map(|()| json!({"ok":true})), 403),
        ("POST", ["api", "rules", "telemetry"]) => {
            let ids: Vec<i64> = b["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let mids: Vec<i64> = b["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let (passed, kind) = (b["passed"].as_bool().unwrap_or(true), s(&b["kind"]));
            let trigger = { let t = s(&b["trigger"]); if t.trim().is_empty() { "on_prompt".into() } else { t } };
            let (mut tid, mut aid) = (b["task_id"].as_i64().unwrap_or(0), 0i64);
            if tid > 0 { aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0); }
            else if let Some((rtid, raid)) = ops::resolve_active_session_task(hive, &s(&b["session"])) { tid = rtid; aid = raid; }
            match kind.as_str() {
                "ack" | "check" => { ops::record_rule_acks(hive, &ids, passed); if !mids.is_empty() { crate::memory::record_acks(&hive.db, &mids, passed); } }
                "exposure" => { ops::record_rule_exposures(hive, &ids); if !mids.is_empty() { crate::memory::record_exposures(&hive.db, &mids); } }
                _ => { ops::record_rule_telemetry(hive, &ids, passed); if !mids.is_empty() { crate::memory::record_exposures(&hive.db, &mids); } }
            }
            ops::record_telemetry_event(hive, tid, aid, &trigger, if kind.is_empty() { "shown" } else { &kind }, &ids, &mids, &s(&b["note"]));
            if let Some(infs) = b["influences"].as_array().filter(|a| !a.is_empty()) {
                crate::db::catchup_view::record_influences(hive, aid, tid, &trigger, infs);
            }
            Res::json(&json!({"ok":true,"task_id":tid,"rules":ids.len(),"memories":mids.len()}))
        }
        ("GET", ["api", "telemetry", "usage"]) => Res::json(&ops::telemetry_usage(hive, req.q("kind"), req.q("id").parse::<i64>().unwrap_or(0))),
        ("GET", ["api", "telemetry", "tools"]) => Res::json(&crate::db::kb_view::tool_telemetry(hive, req.q("tool"))),
        ("GET", ["api", "quota"]) => Res::json(&provider_quotas(hive, req.q("refresh") == "1")),
        ("GET", ["api", "phone", "bootstrap", dev]) => { hive_phone::seen(&hive.state, dev); match hive_phone::bootstrap::load(&hive.state, dev) { Ok(Some(bytes)) => Res::new(200, "application/x-plist", bytes).header("Cache-Control", "no-store"), Ok(None) => Res::err(404, "No saved pairing identity."), Err(e) => Res::err(400, e) } }
        ("POST", ["api", "phone", "bootstrap", dev]) => match hive_phone::bootstrap::save(&hive.state, dev, &req.body) { Ok(()) => phone_pairing(hive).map(|(u, t)| Res::json(&json!({"url":u,"token":t,"developerDevice":dev})).header("Cache-Control", "no-store")).unwrap_or_else(|e| e), Err(e) => Res::err(409, e) },
        ("GET", ["api", "phone"]) => Res::json(&hive_phone::status(&hive.state)),
        ("POST", ["api", "phone", "passcode"]) => match hive_phone::save_passcode(&hive.state, &s(&b["passcode"])) { Ok(()) => Res::json(&hive_phone::status(&hive.state)), Err(e) => Res::err(409, &e) },
        ("PUT", ["api", "nodes", node, "name"]) => {
            let name = b["name"].as_str().unwrap_or("").trim();
            if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) { return Res::err(400, "Use 1-64 characters."); }
            match hive.db.get("update nodes set display_name=? where id=? returning id, display_name as name", args!(name, node)) { Some(r) => { hive.bump(); Res::json(&r) } None => Res::err(404, "Device not found") }
        }
        ("DELETE", ["api", "nodes", node]) => { hive.db.run("delete from tokens where node=? or node_id=?", args!(node, node)); hive.db.run("delete from nodes where id=?", args!(node)); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "memory"]) => ok_or(ops::memory(hive, &{ let k = { let x = req.q("kind"); if !x.is_empty() { x } else { req.q("tier") } }; if req.q("q").is_empty() { json!({"action":"get","kind":k,"key":req.q("key"),"host":req.q("host")}) } else { json!({"action":"search","query":req.q("q"),"kind":k,"mode":req.q("mode"),"limit":req.q("limit").parse::<i64>().unwrap_or(10)}) } }), 400),
        ("POST", ["api", "memory"]) => ok_or(ops::memory(hive, &b).inspect(|_| { if matches!(s(&b["action"]).as_str(), "save_profile" | "save_contact" | "save_playbook") { crate::db::manager::emit_event(hive, "memory_saved", "", 0, &format!("{}: {}", s(&b["key"]), s(&b["value"]))); } }), 400),
        ("POST", ["api", "memory", "backfill"]) => { let r = crate::memory::backfill_origins(&hive.db); hive.bump(); Res::json(&r) }
        ("GET", ["api", "context", "brief"]) => Res::json(&crate::db::brief::compile_context_brief(hive, req.q("folder"), req.q("project"), req.q("max_tokens").parse().ok())),
        ("POST", ["api", "context", "brief"]) => ok_or(crate::db::brief::save_config_or_override(hive, &b), 400),
        ("GET", ["api", "autonomy"]) => handle_autonomy(hive),
        ("POST", ["api", "autonomy"]) => ok_or(ops::set_autonomy_mode(hive, &s(&b["mode"])), 400),
        ("GET", ["api", "settings", "catalog"]) => Res::json(&crate::db::settings_catalog::catalog(hive)),
        ("POST", ["api", "settings", "apply"]) => ok_or(crate::db::settings_catalog::apply_setting(hive, &b), 400),
        ("GET", ["api", "dev-mode"]) => {
            let on = hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[]).is_some_and(|r| r["e"] == 1 || r["e"] == true);
            Res::json(&json!({"enabled": on}))
        }
        ("POST", ["api", "dev-mode"]) => {
            let on = b["enabled"].as_bool().unwrap_or(false);
            let ex = hive.db.get("select id from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64());
            let pay = json!({"kind":"hive_config","scope":"developer_mode","status":"open","title":"Developer / Full-Autonomy Mode","data":{"enabled":on}});
            ok_or(match ex { Some(id) => ops::update_object(hive, id, &pay), None => ops::put_object(hive, &pay) }.map(|_| { hive.bump(); json!({"enabled": on}) }), 400)
        }
        ("GET", ["api", "index-life", "config"]) => Res::json(&crate::db::manager::index_life_config(hive)),
        ("POST", ["api", "index-life", "config"]) => ok_or(crate::db::manager::save_index_life_config(hive, &b), 400),
        ("GET", ["api", "life", "os"]) => Res::json(&crate::db::life_os::snapshot(hive)),
        ("GET", ["api", "life", "view"]) => {
            let tab = match req.q("tab") { "tree" => "tree", "act" => "act", "plan" => "plan", _ => "goals" };
            if tab == "plan" && req.q("raw") == "1" { return Res::json(&crate::db::planner_view::snapshot(hive)); }
            let html = if tab == "plan" { crate::db::planner_view::render_html(hive, req.q("section")) } else { crate::db::life_os::render_workspace_html(&crate::db::life_os::snapshot(hive)) };
            let embed_composer = req.q("composer") == "host" || req.q("embed_composer") == "1";
            Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"home":"/api/life","state":{"tab":tab,"embed_composer":embed_composer}})))
                .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'")
        }
        ("POST", ["api", "life", "action"]) => ok_or(crate::db::life_os::handle_action(hive, &b), 400),
        ("GET", ["api", "life", "state"]) => Res::json(&crate::db::life_os::planner_state(hive)),
        ("POST", ["api", "life", "state"]) => Res::json(&json!({"ok": true})),
        ("POST", ["api", "life", "quiz"]) => ok_or(crate::db::life_os::record_quiz_attempt(hive, &b), 400),
        ("POST", ["api", "life", "opportunity"]) => ok_or(crate::db::life_os::execute_opportunity(hive, &b), 400),
        ("POST", ["api", "life", "sync"]) => {
            let kind = match s(&b["kind"]).as_str() { "life_pulse" => "life_pulse", _ => "calendar_sync" };
            if kind == "calendar_sync" {
                let existing = hive.db.get("select id from objects where kind='calendar_sync' order by updated desc limit 1", &[]).and_then(|r| r["id"].as_i64());
                let payload = json!({"kind": "calendar_sync", "scope": "apple", "status": "open", "title": "Apple Calendar & Reminders", "data": b["data"]});
                ok_or(match existing { Some(eid) => ops::update_object(hive, eid, &payload), None => ops::put_object(hive, &payload) }, 400)
            } else {
                let ev = s(&b["event"]);
                if ev.is_empty() { return Res::err(400, "Missing life_pulse event."); }
                let existing = hive.db.get("select id, data_json from objects where kind='life_pulse' order by updated desc limit 1", &[]);
                let mut events = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| v["events"].as_array().cloned()).unwrap_or_default();
                events.push(json!({"event": ev, "at": b["at"].as_i64().unwrap_or_else(now)}));
                if events.len() > 200 { let cut = events.len() - 200; events.drain(0..cut); }
                let payload = json!({"kind": "life_pulse", "scope": "local", "status": "open", "title": "Passive Sleep & Wake Pulse", "data": {"events": events}});
                ok_or(match existing.and_then(|r| r["id"].as_i64()) { Some(eid) => ops::update_object(hive, eid, &payload), None => ops::put_object(hive, &payload) }, 400)
            }
        }
        ("POST", ["api", "life", "act"]) => {
            let nid = b["id"].as_i64().unwrap_or(0);
            let mode = s(&b["mode"]);
            let Some(row) = hive.db.get("select * from objects where id=? and kind='nudge'", args!(nid)) else { return Res::err(404, "No such nudge."); };
            if mode == "dismiss" || mode == "done" {
                return ok_or(ops::update_object(hive, nid, &json!({"status": if mode == "dismiss" { "dismissed" } else { "done" }})), 400);
            }
            let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
            let act = s(&data["action"]);
            let mut result = json!({"ok": true, "action": act});
            match act.as_str() {
                "focus_rule" => {
                    let mut sites: Vec<String> = data["sites"].as_array().into_iter().flatten()
                        .filter_map(Value::as_str).map(|x| x.trim().trim_start_matches("site:").to_string()).filter(|x| !x.is_empty()).collect();
                    if sites.is_empty() {
                        sites = s(&data["site"]).split(',').map(|x| x.trim().trim_start_matches("site:").to_string()).filter(|x| !x.is_empty()).collect();
                    }
                    if sites.is_empty() {
                        sites = crate::memory::extract_hosts(&format!("{} {}", s(&row["title"]), s(&data["why"])));
                    }
                    let secs = data["pause_seconds"].as_i64().or_else(|| data["delay_seconds"].as_i64()).unwrap_or(10).clamp(3, 30);
                    let custom_css = s(&data["css"]);
                    let mut rids = Vec::new();
                    if sites.is_empty() {
                        let rtext = format!("Focus pause ({secs}s): {}", s(&row["title"]));
                        let rid = match ops::add_rule(hive, &rtext, &s(&row["title"]), "") { Ok(id) => id, Err(e) => return Res::err(400, &e) };
                        rids.push(rid);
                    } else {
                        for site in &sites {
                            let (css, js) = focus_page_code(site, secs, &custom_css);
                            let rtext = format!("Focus mode on {site}: {secs}s intentional pause");
                            let rid = match ops::add_rule(hive, &rtext, &s(&row["title"]), &format!("site:{site}")) { Ok(id) => id, Err(e) => return Res::err(400, &e) };
                            let _ = ops::set_page_code(hive, rid, &css, &js);
                            rids.push(rid);
                        }
                    }
                    result["rule_id"] = json!(rids[0]);
                    result["rule_ids"] = json!(rids);
                    result["undo"] = json!({"nudge_id": nid, "action": "focus_rule", "rule_ids": rids});
                    result["summary"] = json!(format!("Added browser focus rule{} for {} (manage in Rules → Meta-extension)", if sites.len() == 1 { "" } else { "s" }, sites.join(", ")));
                }
                "task" => {
                    let items: Vec<String> = data["items"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|x| format!("- {x}")).collect();
                    let txt = { let t = s(&data["prompt"]); if !t.is_empty() { t } else if !items.is_empty() { format!("{}:\n{}", s(&row["title"]), items.join("\n")) } else { s(&row["title"]) } };
                    let req_id = hive.owner_request(&s(&b["node"]), &txt, &json!({}));
                    result["request_id"] = json!(req_id);
                    result["undo"] = json!({"nudge_id": nid, "action": "task", "request_id": req_id});
                    result["summary"] = json!("Started a Hive agent (view in Agents)");
                }
                "collapse_notes" => {
                    let merged = s(&data["merged_text"]);
                    let ids: Vec<i64> = data["note_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                    if merged.trim().is_empty() || ids.is_empty() { return Res::err(400, "collapse_notes needs merged_text and note_ids."); }
                    let title = merged.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Merged note").chars().take(240).collect::<String>();
                    if let Ok(created) = ops::put_object(hive, &json!({"kind": "note", "scope": "", "status": "open", "title": title, "data": {"text": merged, "merged_from": ids}})) {
                        result["note_id"] = created["id"].clone();
                        for old_id in &ids {
                            hive.db.run("update objects set status='done', updated=? where id=? and kind='note'", args!(now(), old_id));
                        }
                        hive.bump();
                        result["undo"] = json!({"nudge_id": nid, "action": "collapse_notes", "note_id": created["id"], "merged_from": ids});
                        result["summary"] = json!("Merged notes into one");
                    }
                }
                "calendar_block" | "reminder" => {
                    let has_span = act == "calendar_block" && !s(&data["start"]).is_empty() && !s(&data["end"]).is_empty();
                    let apple_act = if has_span { "create_event" } else { "create_reminder" };
                    let raw_title = { let t = s(&data["title"]); if t.is_empty() { s(&row["title"]) } else { t } };
                    let raw_notes = { let w = s(&data["why"]); if w.is_empty() { s(&data["suggestion"]) } else { w } };
                    let (title, notes) = hive_protocol::tag_hive_apple_item(&raw_title, &raw_notes, "");
                    let mut a_args = json!({"action": apple_act, "title": title, "notes": notes});
                    if has_span {
                        a_args["start"] = json!(s(&data["start"]));
                        a_args["end"] = json!(s(&data["end"]));
                        let cal = s(&data["calendar"]);
                        a_args["calendar"] = json!(if cal.is_empty() { "Hive" } else { &cal });
                    } else {
                        let lst = s(&data["list"]);
                        a_args["list"] = json!(if lst.is_empty() { "Hive" } else { &lst });
                        if !s(&data["due"]).is_empty() {
                            a_args["due"] = json!(s(&data["due"]));
                        }
                    }
                    match hive.call_device_tool("mac_apple", &a_args, "life-nudge") {
                        Ok((txt, _)) => { result["apple"] = json!(txt); result["summary"] = json!(if has_span { "Added to Hive calendar" } else { "Added to Apple Reminders" }); }
                        Err(e) => {
                            let _ = ops::put_object(hive, &json!({"kind": "calendar_pending", "scope": "", "status": "open", "title": title, "data": a_args}));
                            result["queued_for_mac"] = json!(true);
                            result["note"] = json!(e);
                            result["summary"] = json!("Queued for Apple Calendar/Reminders when Mac connects");
                        }
                    }
                }
                _ => {}
            }
            let _ = ops::update_object(hive, nid, &json!({"status": "done"}));
            Res::json(&result)
        }
        ("POST", ["api", "life", "undo"]) => {
            let act = s(&b["action"]);
            let nid = b["nudge_id"].as_i64().unwrap_or(0);
            match act.as_str() {
                "collapse_notes" => {
                    for old_id in b["merged_from"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                        hive.db.run("update objects set status='open', updated=? where id=? and kind='note'", args!(now(), old_id));
                    }
                    if let Some(created) = b["note_id"].as_i64().filter(|&x| x > 0) { let _ = ops::delete_object(hive, created); }
                }
                "focus_rule" => {
                    for rid in b["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                        let _ = ops::delete_rule(hive, Actor::owner(), rid);
                    }
                }
                "task" => {
                    if let Some(req_id) = b["request_id"].as_i64().filter(|&x| x > 0) {
                        hive.db.run("update requests set status='dropped', reply='Undone by owner' where id=?", args!(req_id));
                        for r in hive.db.all("select id from tasks where request_id=?", args!(req_id)) {
                            if let Some(tid) = r["id"].as_i64() { hive.drop_task(tid); }
                        }
                    }
                }
                _ => {}
            }
            if nid > 0 { let _ = ops::update_object(hive, nid, &json!({"status": "open"})); }
            hive.bump();
            Res::json(&json!({"ok": true, "summary": "Undid last action."}))
        }
        ("GET", ["api", "objects"]) => Res::json(&json!({"objects": ops::list_objects(hive, req.q("kind"), req.q("scope"), req.q("status"), req.q("q"), req.q("limit").parse::<i64>().unwrap_or(80)), "kinds": ops::object_kinds_summary(hive)})),
        ("POST", ["api", "objects"]) => ok_or(ops::put_object(hive, &b).inspect(|v| {
            if s(&b["kind"]) == "note" && !matches!(s(&b["status"]).as_str(), "done" | "dismissed" | "archived" | "deleted") && b["data"]["merged_from"].is_null() {
                let text = { let t = s(&b["data"]["text"]); if t.trim().is_empty() { s(&b["title"]) } else { t } };
                let _ = crate::db::life_os::stage_note_object(hive, v["id"].as_i64().unwrap_or(0), &s(&b["title"]), &text);
            }
        }), 400),
        ("GET", ["api", "objects", _]) => match hive.db.get("select * from objects where id=?", args!(id(2))) {
            Some(r) => Res::json(&r),
            None => Res::err(404, "No such object."),
        },
        ("GET", ["api", "objects", _, "view"]) => match hive.db.get("select view_html from objects where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() => Res::new(200, "text/html; charset=utf-8", s(&r["view_html"]))
                .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:"),
            _ => Res::err(404, "No HTML view for this object."),
        },
        ("PATCH" | "PUT", ["api", "objects", _]) => ok_or(ops::update_object(hive, id(2), &b).inspect(|v| {
            if s(&v["kind"]) == "note" && !matches!(s(&v["status"]).as_str(), "done" | "dismissed" | "archived" | "deleted") && (b.get("title").is_some() || b.get("data").is_some()) {
                let text = { let t = s(&b["data"]["text"]); if t.trim().is_empty() { s(&v["title"]) } else { t } };
                let _ = crate::db::life_os::stage_note_object(hive, id(2), &s(&v["title"]), &text);
            }
        }), 400),
        ("DELETE", ["api", "objects", _]) => ok_or(ops::delete_object(hive, id(2)).map(|()| json!({"ok":true})), 404),
        ("GET", ["api", "feedback"]) => Res::json(&json!(ops::list_objects(hive, "feedback", "", req.q("status"), req.q("q"), 100))),
        ("POST", ["api", "feedback"]) => ok_or(ops::report_feedback(hive, &s(&b["category"]), &s(&b["summary"]), &s(&b["detail"]), &s(&b["component"])), 400),
        ("GET", ["api", "accounts"]) => Res::json(&with_account_defaults(hive, crate::setup::accounts_status(&hive.state))),
        ("POST", ["api", "accounts", action @ ("default" | "login" | "code")]) => {
            let provider = s(&b["provider"]);
            let updated = match *action {
                "default" => crate::setup::set_default_account(&hive.state, &provider),
                "login" => crate::setup::start_account_login(&hive.state, &provider),
                _ => crate::setup::submit_account_code(&hive.state, &provider, &s(&b["code"])),
            };
            ok_or(updated.map(|v| {
                if let Some(id) = crate::setup::normalize_engine(&provider) {
                    hive.invalidate_model_catalog(id);
                }
                with_account_defaults(hive, v)
            }), 400)
        }
        ("GET", ["api", "credentials"]) => ok_or(crate::cred::list_safe().map(|c| json!({"credentials": c})), 500),
        ("POST", ["api", "credentials"]) => ok_or(crate::cred::add_login(&s(&b["site"]), &s(&b["username"]), &s(&b["password"])).map(|c| json!({"ok": true, "credential": c})), 400),
        ("DELETE", ["api", "credentials"]) => {
            let site = if !req.q("site").is_empty() { req.q("site").to_string() } else { s(&b["site"]) };
            let user = if !req.q("username").is_empty() { req.q("username").to_string() } else { s(&b["username"]) };
            ok_or(crate::cred::remove_login(&site, &user).map(|removed| json!({"ok": true, "removed": removed})), 400)
        }
        ("GET", ["api", "files"]) => Res::json(&json!(hive.db.all("select * from files order by id desc limit 500", &[]))),
        ("POST", ["api", "files"]) => {
            // JSON/base64 also works for extension uploads without multipart encoding.
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Res::err(400, "Invalid attachment data") }
            } else { req.body.clone() };
            if data.len() > 25 * 1024 * 1024 { return Res::err(413, "Attachments must be 25 MB or smaller"); }
            let path = hive.save_file(if req.q("name").is_empty() { "upload" } else { req.q("name") }, &data, if req.q("node").is_empty() { "dashboard" } else { req.q("node") });
            if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(data.len() as u64) { return Res::err(500, "Couldn't save attachment"); }
            Res::json(&json!({"path":path.to_string_lossy()}))
        },
        ("GET", ["api", "files", .., fid]) => match hive.db.get("select * from files where id=?", args!(fid.parse::<i64>().unwrap_or(0))) {
            Some(f) => file_res(&req, &hive.state.join("files").join(format!("{fid}-{}", s(&f["name"]))), &s(&f["name"])).unwrap_or_else(|_| Res::err(404, "file gone")),
            None if !fid.is_empty() && !fid.starts_with('.') && !fid.contains(['/', '\\']) && !fid.contains("..") => {
                let direct = hive.state.join("files").join(fid);
                if direct.is_file() { file_res(&req, &direct, fid).unwrap_or_else(|_| Res::err(404, "file gone")) } else { Res::err(404, "no such file") }
            }
            None => Res::err(404, "no such file"),
        },
        ("GET", ["api", "file-preview"]) => file_preview::handle(hive, &req),
        ("GET", ["api", "tools"]) => Res::json(&json!([json!({"node":"orchestrator (agent)","tools":crate::tools::orchestrator()}), json!({"node":"worker (cloud)","tools":crate::tools::worker(&["vm".into(),"browser".into(),"hive".into()])})].into_iter().chain(hive.db.all("select id,kind,coalesce(display_name,name) as name,tools from nodes order by kind", &[]).into_iter().map(|n| json!({"node":format!("{} ({})", s(&n["kind"]), s(&n["name"])),"tools":serde_json::from_str::<Value>(&s(&n["tools"])).unwrap_or(json!([]))}))).collect::<Vec<_>>())),
        ("GET", ["api", "vm", "screen"]) => match crate::vm::screen() { Some(png) => Res::new(200, "image/png", png), None => Res::err(404, "VM screen not running.") },
        ("POST", ["api", "node", "hello"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = s(&b["id"]);
            let mac_reconnected = s(&b["kind"]) == "mac" && !hive.db.all("select id,kind,name,seen,tools from nodes where kind='mac' order by seen desc limit 4", &[]).iter().any(crate::hive::node_online);
            hive.db.run("delete from nodes where kind=? and name=? and id!=? and display_name is null and seen < ?", args!(s(&b["kind"]), s(&b["name"]), nid.clone(), now() - 3_600_000));
            let nmeta = json!({"engine": s(&b["engine"]), "platform": s(&b["platform"]), "locks": b["locks"]});
            hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values(?,?,?,?,?,?,?,?) on conflict(id) do update set kind=excluded.kind,name=excluded.name,notes=excluded.notes,tools=excluded.tools,seen=excluded.seen,version=excluded.version,meta=excluded.meta",
                args!(nid, s(&b["kind"]), s(&b["name"]), s(&b["notes"]), b["tools"].clone(), now(), s(&b["version"]), nmeta.to_string()));
            let (th, label) = (hash(&token(&req)), format!("{}:{}", s(&b["kind"]), s(&b["name"])));
            if hive.db.get("select 1 from tokens where hash=? and node=?", args!(th.clone(), label)).is_some() {
                hive.db.run("update tokens set node_id='' where node_id=? and hash!=?", args!(nid.clone(), th.clone()));
                hive.db.run("update tokens set node_id=? where hash=?", args!(nid, th));
            }
            #[cfg(not(test))]
            if mac_reconnected { let h = hive.clone(); std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_secs(2)); let _ = h.retry_pending_external_wakes(); }); }
            #[cfg(test)] let _ = mac_reconnected;
            hive.bump(); Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES}))
        }
        ("GET", ["api", "node", "next"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = req.q("id").to_string();
            hive.db.run("update nodes set seen=? where id=?", args!(now(), nid));
            let call = hive.wait_until(25_000, || {
                if hive.moved_to.lock().unwrap().is_some() { return Some(json!({"_moved":true})); }
                let c = hive.db.get("select c.id,c.tool,c.args,t.id as task,t.title from calls c left join agents a on a.id=c.agent_id left join tasks t on t.id=coalesce((select at.id from tasks at where at.agent_id=c.agent_id and at.status in ('working','open','needs') order by case at.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, at.id desc limit 1), (select at.id from tasks at where at.id=a.task_id and at.status not in ('done','dropped'))) where c.node=? and c.status='queued' order by c.id limit 1", args!(nid))?;
                hive.db.run("update calls set status='sent' where id=?", args!(c["id"].clone())); Some(c)
            });
            if call.as_ref().is_some_and(|c| c["_moved"] == true) { return Res::new(410, "application/json", json!({"error":"Moved","moved_to":hive.moved_to.lock().unwrap().clone().unwrap_or_else(|| "auto".into())}).to_string()); }
            hive.db.run("update nodes set seen=? where id=?", args!(now(), nid));
            match call {
                Some(c) => {
                    let (mut a, tool) = (serde_json::from_str::<Value>(&s(&c["args"])).unwrap_or(json!({})), s(&c["tool"]));
                    if tool.ends_with("_take_over") { a["task"] = json!({"id":c["task"],"title":c["title"]}); }
                    if matches!(tool.as_str(), "browser_type_password" | "mac_type_password" | "windows_type_password") {
                        let auth = hive.db.get("select 1 from tokens where node_id=? and hash=?", args!(nid, hash(&token(&req)))).is_some();
                        let sec = if !auth { Err("Device token not bound to node.".into()) } else if s(&a["kind"]) == "card" { crate::cred::pick_card(&s(&a["site"]), &s(&a["field"])) }
                            else { crate::cred::pick(&s(&a["site"]), &s(&a["username"])).and_then(|l| l["password"].as_str().map(String::from).ok_or_else(|| "No saved password".into())) };
                        match sec { Ok(v) => a["password"] = json!(v), Err(e) => a["credential_error"] = json!(e) }
                    }
                    Res::json(&json!({"id":c["id"],"tool":c["tool"],"args":a}))
                }
                None => Res::new(204, "application/json", ""),
            }
        }
        ("POST", ["api", "node", "result"]) => { hive.db.run("update calls set status='done', result=? where id=?", args!(b["result"].to_string(), b["id"].as_i64().unwrap_or(0))); hive.bump(); Res::json(&json!({"ok":true})) }
        ("GET", ["api", "inbox"]) => session_sync::handle_inbox(hive, &req),
        ("GET", ["api", "device", "tools"]) => Res::json(&hive.device_tools()),
        ("POST", ["api", "device", "call"]) => {
            let hint = b["task"].as_i64().or_else(|| b["task_id"].as_i64()).unwrap_or(0);
            if hint > 0 { hive.note_device_task_hint(&s(&b["session"]), &s(&b["tool"]), hint); }
            match hive.call_device_tool(&s(&b["tool"]), &b["args"], &s(&b["session"])) {
                Ok((text, images)) => Res::json(&json!({"ok": true, "text": text, "images": images})),
                Err(e) => Res::err(400, &e),
            }
        }
        ("POST", ["api", "reinstall"]) => match ops::reinstall(hive, Actor::owner(), b["pull"].as_bool().unwrap_or(true)) {
            Ok(v) => Res::json(&json!({"ok": true, "text": v.message, "message": v.message, "commit": v.commit, "previous": v.previous, "changes": v.changes})),
            Err(e) => Res::err(500, &e),
        },
        _ => {
            if let Some(res) = crate::edge::handle_api(hive, &req, &parts, &b) {
                return res;
            }
            if let Some(res) = crate::mdm::handle_admin(hive, &req, &parts, &b) {
                return res;
            }
            Res::err(404, "no such route")
        }
    }
}

pub(crate) fn wrap_live_dashboard_url(raw_url: &str, plan_html: &str) -> Result<String, String> {
    let ok = raw_url.starts_with("http://127.0.0.1:") || raw_url.starts_with("http://localhost:");
    if !ok || raw_url.contains('"') || raw_url.contains('<') || raw_url.contains('\'') || raw_url.contains('\n') {
        return Err("Live Workspace url must be a safe localhost URL (http://127.0.0.1:<port> or http://localhost:<port>).".into());
    }
    let has_plan = !plan_html.trim().is_empty();
    let label = raw_url.trim_start_matches("http://");
    let tabs = if has_plan { format!("<button class=\"on\" data-t=\"live\">Live App ({label})</button><button data-t=\"plan\">Agent Plan</button>") } else { format!("<span class=\"lbl\">Live App · {label}</span>") };
    let plan_div = if has_plan { format!("<div id=\"lp-plan\" hidden>{plan_html}</div>") } else { String::new() };
    Ok(format!(
        "<style>body{{margin:0!important;padding:0!important;overflow:hidden}}.lp-bar{{display:flex;align-items:center;gap:8px;padding:7px 12px;border-bottom:1px solid #2d2924;background:#181512;font:500 12.5px/1.3 Inter,-apple-system,sans-serif}}.lp-bar button,.lp-bar a{{cursor:pointer;border:1px solid #2d2924;background:transparent;color:#b5ada2;border-radius:99px;padding:4px 11px;font:inherit;text-decoration:none}}.lp-bar button.on{{background:#2f2a25;color:#f6f1e6;border-color:#48413a}}.lp-bar .lbl{{color:#f6f1e6;font-weight:600}}.lp-bar .end{{margin-left:auto}}#lp-live{{width:100%;height:calc(100vh - 42px);min-height:540px;border:0;background:#14110f;display:block}}</style><div class=\"lp-bar\">{tabs}<button type=\"button\" class=\"end\" id=\"lp-rel\">Reload</button><a href=\"{raw_url}\" target=\"_blank\" rel=\"noopener\">Open ↗</a></div><iframe id=\"lp-live\" src=\"{raw_url}\" allow=\"microphone; camera; clipboard-read; clipboard-write; fullscreen; display-capture\" allowfullscreen></iframe>{plan_div}<script>document.getElementById('lp-rel').onclick=()=>{{const f=document.getElementById('lp-live');if(f)f.src=f.src;}};document.querySelectorAll('.lp-bar button[data-t]').forEach(b=>b.onclick=()=>{{document.querySelectorAll('.lp-bar button[data-t]').forEach(x=>x.classList.toggle('on',x===b));const live=b.dataset.t==='live';document.getElementById('lp-live').style.display=live?'block':'none';const p=document.getElementById('lp-plan');if(p)p.hidden=live;}});</script>"
    ))
}

fn focus_page_code(site: &str, secs: i64, custom_css: &str) -> (String, String) {
    let site_js = serde_json::to_string(&site).unwrap_or_else(|_| "\"\"".into()).replace('<', "\\u003c");
    let js = format!(
        "(() => {{ if (sessionStorage.getItem('hive_focus_ok')) return; const site={site_js}; const d=document.createElement('div'); d.style='position:fixed;inset:0;z-index:2147483647;background:#14110f;color:#f6f1e6;display:grid;place-items:center;font:500 18px/1.5 -apple-system,sans-serif;text-align:center;padding:24px'; let n={secs}; const b=document.createElement('button'); b.disabled=true; b.style='margin-top:16px;padding:10px 18px;border-radius:99px;border:1px solid #48413a;background:#1c1916;color:#f6f1e6;font:600 14px -apple-system,sans-serif;cursor:pointer'; const t=document.createElement('div'); const wrap=document.createElement('div'); wrap.append(t,b); d.append(wrap); document.documentElement.append(d); const tick=()=>{{ t.textContent=n>0?`Take a breath (${{n}}s) — still want to open ${{site}}?`:`Still want to open ${{site}}?`; b.textContent=n>0?`Wait ${{n}}s`:'Continue intentionally'; b.disabled=n>0; if(n-->0) setTimeout(tick,1000); }}; b.onclick=()=>{{ sessionStorage.setItem('hive_focus_ok','1'); d.remove(); }}; tick(); }})();"
    );
    (custom_css.trim().into(), js)
}

fn server_host_label() -> String {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let raw = std::process::Command::new("hostname").output().ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().split('.').next().unwrap_or("").to_string())
            .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("localhost"))
            .unwrap_or_default();
        if cfg!(target_os = "linux") {
            if raw.is_empty() { "Cloud VM".into() } else { format!("Cloud VM · {raw}") }
        } else if cfg!(target_os = "macos") {
            if raw.is_empty() { "This Mac".into() } else { raw }
        } else if cfg!(windows) {
            if raw.is_empty() { "This PC".into() } else { raw }
        } else if raw.is_empty() { "Hive Server".into() } else { raw }
    }).clone()
}

pub(crate) fn task_device_label(task: &Value, nodes: &[Value]) -> String {
    let kinds = crate::hive::list(&task["nodes"]);
    let dev_name = |kind: &str| -> String {
        nodes.iter().find(|n| s(&n["kind"]).eq_ignore_ascii_case(kind))
            .map(|n| s(&n["name"])).filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| match kind { "mac" => "Mac", "windows" => "Windows", "phone" | "android" => "Phone", "browser" => "Browser", _ => kind }.into())
    };
    let is_ext = s(&task["mode"]) == "external" || s(&task["agent_role"]) == "external";
    if is_ext {
        for k in ["mac", "windows", "phone", "android"] {
            if kinds.iter().any(|n| n == k) { return dev_name(k); }
        }
        return nodes.iter().find(|n| matches!(s(&n["kind"]).as_str(), "mac" | "windows"))
            .map(|n| s(&n["name"])).filter(|n| !n.is_empty()).unwrap_or_else(|| "Local device".into());
    }
    let srv = server_host_label();
    if cfg!(target_os = "linux") {
        for k in ["mac", "windows"] {
            if kinds.iter().any(|n| n == k) { return format!("{srv} → {}", dev_name(k)); }
        }
    }
    srv
}

fn safe_ctx_row(v: &Value) -> bool {
    let bad = |x: &str| matches!(x.trim().to_ascii_lowercase().as_str(), "vault" | "credential" | "credentials" | "secret" | "secrets" | "token" | "tokens" | "password");
    if bad(&s(&v["tier"])) || bad(&s(&v["kind"])) { return false; }
    let (k, t, raw) = (s(&v["key"]), s(&v["title"]), v.to_string());
    let low_k = k.to_ascii_lowercase();
    !low_k.contains("vault") && !low_k.contains("credential") && !crate::memory::looks_like_secret(&k, &raw) && !crate::memory::looks_like_secret(&t, &raw)
}
fn task_context(hive: &Hive, tid: i64, q: &str, limit: i64) -> Res {
    let Some(task) = hive.db.get("select id, project, request_id from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (q, lim) = (q.trim(), limit.clamp(1, 20));
    let folder = hive.db.get("select json_extract(context,'$.folder') as f from requests where id=?", args!(task["request_id"].as_i64().unwrap_or(0))).map(|r| s(&r["f"])).unwrap_or_default();
    let contacts: Vec<Value> = if !q.is_empty() {
        crate::memory::search(&hive.db, q, "contact", lim).into_iter().filter(safe_ctx_row).collect()
    } else {
        hive.db.all("select id, key as name, title as relationship, value as notes, meta from memory where tier='contact' and coalesce(archived_at,0)=0 order by updated desc limit ?", args!(lim))
            .into_iter().map(|r| { let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or(json!({})); json!({"id":r["id"],"name":r["name"],"relationship":r["relationship"],"notes":r["notes"],"email":m["email"],"phone":m["phone"],"org":m["org"]}) })
            .filter(safe_ctx_row).collect()
    };
    let memory: Vec<Value> = if !q.is_empty() {
        crate::memory::search(&hive.db, q, "", lim * 2).into_iter().filter(|r| s(&r["tier"]) != "contact" && safe_ctx_row(r)).take(lim as usize).collect()
    } else {
        hive.db.all("select id, tier, key, title, value from memory where tier in ('profile','playbook') and key!='chat.selection' and coalesce(archived_at,0)=0 order by updated desc limit ?", args!(lim))
            .into_iter().filter(safe_ctx_row).collect()
    };
    let terms: Vec<String> = q.split_whitespace().map(|w| w.to_ascii_lowercase()).filter(|w| !w.is_empty()).collect();
    let rules: Vec<Value> = ops::rules_for(hive, &[], "", "", &folder, &s(&task["project"])).into_iter()
        .filter(|r| { let hay = format!("{} {}", s(&r["text"]), s(&r["scope"])).to_ascii_lowercase(); terms.is_empty() || terms.iter().any(|w| hay.contains(w)) })
        .filter(safe_ctx_row).take(lim as usize).map(|r| json!({"id":r["id"],"text":r["text"],"scope":r["scope"]})).collect();
    Res::json(&json!({"task_id":tid,"query":q,"contacts":contacts,"memory":memory,"rules":rules}))
}

fn id_q(req: &Req, k: &str) -> i64 { req.q(k).parse().unwrap_or(0) }
fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8", "js" => "text/javascript", "css" => "text/css", "json" => "application/json",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "svg" => "image/svg+xml", "webp" => "image/webp",
        "pdf" => "application/pdf", "mp4" | "m4v" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm",
        "mp3" => "audio/mpeg", "m4a" => "audio/mp4", "wav" => "audio/wav", "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(crate) use hive_protocol::local_session_transcript;

#[cfg(test)]
mod tests;
