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
mod assets;
mod devices;
mod done_tasks;
mod file_preview;
mod inspector;
mod project_browser;
pub mod search;
pub(crate) mod session_sync;
mod state;
mod timeline;
pub(crate) use devices::task_device_label;
pub(crate) use state::provider_quotas;
#[cfg(test)] use state::{subagent_history, subagent_tail_activity};
use state::{handle_autonomy, handle_complete_task, handle_dismiss_paused_subagents, handle_post_tasks, handle_resume_paused_subagents, handle_start_task, handle_state, handle_state_popup, handle_task_progress, subagent_history_since, task_subagents};

const KIT: &str = include_str!("../../../product-design/web/hive-kit.html");

/// Authoritative external-session check: once an agent has a non-empty role (`worker`, `subagent`, `orchestrator`),
/// its role overrides any legacy `tasks.mode='external'` row left behind before Transfer to Hive.
pub(crate) fn is_external_session_row(agent_id: i64, agent_role: &str, mode: &str) -> bool {
    let role = agent_role.trim();
    if agent_id > 0 && !role.is_empty() {
        role == "external"
    } else {
        mode.trim() == "external"
    }
}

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
/// Safari and the Mac app only play video they can seek this way. Supports `HEAD` without reading file bytes.
fn file_res(req: &Req, path: &std::path::Path, name: &str) -> std::io::Result<Res> {
    let total = std::fs::metadata(path)?.len();
    let cap = (req.method != "HEAD" && file_preview::is_media_name(name) && total > file_preview::MEDIA_RANGE_CHUNK_BYTES).then_some(file_preview::MEDIA_RANGE_CHUNK_BYTES);
    let res = file_preview::serve_local_range(req, path, file_preview::parse_byte_range(req, total, cap), total, |_| mime(name), &format!("inline; filename=\"{name}\""))?;
    Ok(if res.status == 416 { res } else { res.header("Cache-Control", "private, max-age=3600, immutable") })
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
pub(super) fn ok_or(r: Result<Value, String>, code: u16) -> Res { match r { Ok(v) => Res::json(&v), Err(e) => Res::err(if e.starts_with("Fenced ") { 409 } else { code }, &e) } }

fn audit_folder(hive: &Hive, folder: &str, project: &str) -> Option<String> {
    let (f, p) = (folder.trim(), project.trim());
    if !f.is_empty() && std::path::Path::new(f).is_dir() { return Some(f.into()); }
    if !p.is_empty() {
        if let Some(path) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(p)).map(|r| s(&r["path"])).filter(|x| std::path::Path::new(x).is_dir()) { return Some(path); }
        if let Ok(d) = hive.project_dir(p) { if d.is_dir() { return Some(d.to_string_lossy().into_owned()); } }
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

pub(super) fn hydrated_nodes(hive: &Hive) -> Vec<Value> {
    let mut nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
    for n in &mut nodes {
        n["online"] = json!(crate::hive::node_online(n));
    }
    nodes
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

static PHONE_HOOK_HIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn ensure_phone_hook(hive: &Arc<Hive>) {
    let ptr = Arc::as_ptr(hive) as usize;
    if PHONE_HOOK_HIVE.load(std::sync::atomic::Ordering::Acquire) == ptr { return; }
    let weak = Arc::downgrade(hive);
    hive_phone::set_on_change(Arc::new(move || { if let Some(h) = weak.upgrade() { h.bump(); } }));
    PHONE_HOOK_HIVE.store(ptr, std::sync::atomic::Ordering::Release);
}

pub(crate) fn is_long_poll_request(req: &Req) -> bool {
    req.path == "/api/node/next"
        || (req.path == "/api/inbox" && req.q("wait").parse::<u64>().unwrap_or(0) > 0)
        || (req.path.starts_with("/api/apps/") && req.path.ends_with("/state") && req.q("after").parse::<i64>().unwrap_or(0) > 0)
        || (req.path == "/api/requests" && req.q("wait") == "1")
        || req.path == "/api/mcp"
        || req.path.starts_with("/mcp/")
}

pub fn handle(hive: &Arc<Hive>, req: Req) -> Res {
    ensure_phone_hook(hive);
    let t0 = std::time::Instant::now();
    let log_req = format!("{} {}", req.method, req.path);
    let is_long_poll = is_long_poll_request(&req);
    let ext_origin = req.headers.get("origin").filter(|o| {
        let l = o.to_ascii_lowercase();
        l.starts_with("safari-web-extension://") || l.starts_with("chrome-extension://") || l.starts_with("moz-extension://")
    }).cloned();
    let res = handle_inner(hive, req);
    let ms = t0.elapsed().as_millis();
    if !is_long_poll && ms >= 3000 {
        eprintln!("slow http ({ms}ms): {log_req} -> {}", res.status);
        hive.record_slow_http(ms as u64, &log_req);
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
    if let Some(res) = assets::serve(&req, m, &parts) { return res; }
    match (m, parts.as_slice()) {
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
        ("GET", ["health"]) => return Res::json(&json!({"ok":true,"version":hive.version,"embeddings":crate::db::embeddings::embedding_stats(&hive.db)})),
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
                eprintln!("phone ws: /phone/device 401 reject (peer={})", req.peer);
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
                Err(e) => Res::err(if e.starts_with("Fenced ") { 409 } else { 404 }, &e),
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
    let file_pass = matches!((m, parts.as_slice()), ("GET" | "HEAD", ["api", "files", key, _]) if with_token_cache(hive, |c| c.file_keys.contains(*key)));
    // A link that carries the key (the desktop apps open views and apps this way) trades it for the HttpOnly cookie at
    // once, so the page's own scripts never see Hive's token while its SDK can still reach this view's endpoints.
    // Never 302-redirect media/Range/Authorization requests on /api/files/*: WebKit/AVURLAsset byte-range probes expect
    // direct 200/206 responses and AVURLAsset strips Authorization headers across HTTP redirects.
    let should_trade_key = match parts.as_slice() {
        ["app", _] | ["api", "tasks" | "objects", _, "view"] | ["api", "tasks", _, "outcome", "view"] | ["api", "browser", "proxy"] => true,
        ["api", "file-preview", ..] => file_preview::should_trade_preview_key(&req),
        ["api", "files", ..] => !req.headers.contains_key("range") && !req.headers.contains_key("authorization") && parts.last().is_some_and(|n| n.ends_with(".html") || n.ends_with(".htm")),
        _ => false,
    };
    if m == "GET" && valid(hive, req.q("key")) && should_trade_key {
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
                if let Err(e) = hive.fence_external_session(&agent) { return Res::err(409, &e); }
                let reply = "Staying in source session; use handoff with relevant context only if you need another device or session.";
                let req_proj = {
                    let raw = if !s(&c["project"]).trim().is_empty() { s(&c["project"]) } else { s(&c["folder"]) };
                    let cp = crate::hive::project_lead::canonical_project_slug(hive, &raw);
                    if crate::hive::project_lead::is_named_project(&cp) && !cp.contains('/') { cp } else { String::new() }
                };
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,?,?,?,'external',?,?)", args!(now(), node.clone(), agent, text, c.clone(), reply, req_proj));
                return Res::json(&json!({"id":rid,"status":"external","reply":reply,"tasks":[],"rules":req_rules(node)}));
            }
            crate::db::catchup_view::clear_draft(hive, "chat:new");
            let mut folder = s(&c["folder"]);
            if !folder.trim().is_empty() { crate::db::catchup_view::clear_draft(hive, &format!("folder:{}", folder.trim())); }
            let (ext_sender, caller_sess, explicit_proj, explicit_tid) = (s(&c["external_agent"]), s(&c["caller_session"]), s(&c["project"]), c["target_task"].as_i64().unwrap_or(0));
            let is_ext_handoff = !ext_sender.trim().is_empty() || !caller_sess.trim().is_empty() || !c["handoff"].is_null();
            let msg_from = if is_ext_handoff { "agent" } else { "owner" };
            let caller_aid: i64 = [caller_sess.as_str(), ext_sender.as_str()].into_iter().map(str::trim).filter(|v| !v.is_empty()).find_map(|raw| {
                let th = raw.split_once(':').map(|(_, r)| r).unwrap_or(raw);
                hive.db.get("select id from agents where name=? or (thread!='' and thread=?) order by id desc limit 1", args!(raw, th)).and_then(|r| r["id"].as_i64()).filter(|&n| n > 0)
            }).unwrap_or(0);
            let (rid, tid) = if explicit_tid > 0 {
                let Some(trow) = hive.db.get("select id, coalesce(project,'') as project from tasks where id=?", args!(explicit_tid)) else {
                    return Res::err(404, &format!("There is no such task #{explicit_tid}."));
                };
                let tproj = crate::hive::project_lead::canonical_project_slug(hive, &s(&trow["project"]));
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now(), if node.trim().is_empty() { "direct".to_string() } else { node.clone() }, text.trim(), c.clone(), tproj));
                let _ = hive.message_task(explicit_tid, rid, text.trim(), msg_from);
                (rid, explicit_tid)
            } else {
                let proj = ops::resolve_project(hive, &folder, &explicit_proj);
                let canon_proj = crate::hive::project_lead::canonical_project_slug(hive, &proj);
                if !explicit_proj.trim().is_empty() && !folder.trim().is_empty() {
                    let fp = ops::resolve_project(hive, &folder, "");
                    if !fp.is_empty() && !fp.eq_ignore_ascii_case(&canon_proj) {
                        folder = hive.db.get("select coalesce(path,'') as p from projects where lower(slug)=lower(?) limit 1", args!(canon_proj.as_str())).map(|r| s(&r["p"])).unwrap_or_default();
                    }
                }
                let target_lead = crate::hive::project_lead::is_named_project(&canon_proj).then(|| {
                    crate::hive::project_lead::resolve_project_lead(hive, &canon_proj)
                        .filter(|&(la, lt)| lt > 0 && (!is_ext_handoff || caller_aid <= 0 || la != caller_aid))
                        .map(|(_, lt)| lt)
                        .filter(|&lt| !hive.db.get("select mode, status, coalesce(needs_is_error,0) as e from tasks where id=?", args!(lt)).is_some_and(|r| s(&r["mode"]) == "checklist" && s(&r["status"]) == "needs" && r["e"].as_i64().unwrap_or(0) == 0))
                }).flatten();
                if let Some(lead_tid) = target_lead {
                    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,?,'',?,?,'direct','',?)", args!(now(), if node.trim().is_empty() { "direct".to_string() } else { node.clone() }, text.trim(), c.clone(), canon_proj.clone()));
                    if !is_ext_handoff { crate::db::embeddings::index_owner_request(&hive.db, rid, &node, &canon_proj, text.trim()); }
                    let _ = hive.message_task(lead_tid, rid, text.trim(), msg_from);
                    (rid, lead_tid)
                } else {
                    match hive.start_direct_session(&json!({"prompt": text.trim(), "node": if node.trim().is_empty() { "direct" } else { node.as_str() }, "folder": folder, "project": proj, "provider": s(&c["provider"]), "model": s(&c["model"]), "effort": s(&c["effort"])})) {
                        Ok(sess) => (sess["request_id"].as_i64().unwrap_or(0), sess["id"].as_i64().unwrap_or(0)),
                        Err(e) => return Res::err(400, &e),
                    }
                }
            };
            let tasks = hive.db.all("select id,title,quote,status from tasks where id=?1 or request_id=?2", args!(tid, rid));
            let out = json!({"id":rid,"task_id":tid,"status":"direct","reply":"","tasks":tasks,"rules":req_rules(node)});
            if !cmid.is_empty() { hive.dedup_sent_put(&format!("req:{cmid}"), out.clone()); }
            Res::json(&out)
        }
        ("GET", ["api", "requests", _]) => match hive.db.get("select id,status,reply from requests where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"request":r,"tasks":hive.db.all("select id,title,status,outcome,why,need from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who='owner')", args!(id(2)))})),
            None => Res::err(404, "There is no such request."),
        },
        ("GET", ["api", "models"]) => {
            let catalog: serde_json::Map<String, Value> = ["codex", "claude", "antigravity"]
                .into_iter()
                .map(|p| (p.into(), json!(hive.provider_models(p))))
                .collect();
            Res::json(&json!(catalog))
        }
        ("GET", ["api", "state"]) if req.q("view") == "popup" => handle_state_popup(hive, &req),
        ("GET", ["api", "state"]) => handle_state(hive, &req),
        ("GET", ["api", "search"]) => search::handle_search(hive, &req),
        ("GET", ["api", "projects"]) => Res::json(&json!(ops::list_projects(hive))),
        ("POST", ["api", "projects"]) if !s(&b["from_slug"]).trim().is_empty() => ok_or(crate::db::project_rename::rename_project_body(hive, &s(&b["from_slug"]), &b), 400),
        ("POST", ["api", "projects"]) => ok_or(ops::upsert_project_full(hive, Actor::owner(), &s(&b["slug"]), &s(&b["title"]), &s(&b["summary"]), b.get("default_nodes"), (b["path"].as_str(), b["node"].as_str())), 400),
        ("POST", ["api", "projects", slug, "rename"]) => ok_or(crate::db::project_rename::rename_project_body(hive, &crate::http::decode(slug), &b), 400),
        ("POST", ["api", "projects", slug, "archive"]) => {
            let target = { let bs = s(&b["slug"]); if !bs.trim().is_empty() { bs } else { crate::http::decode(slug) } };
            ok_or(ops::archive_project(hive, &target), 400)
        }
        ("DELETE", ["api", "projects", slug]) => {
            let target = { let bs = s(&b["slug"]); if !bs.trim().is_empty() { bs } else { crate::http::decode(slug) } };
            ok_or(ops::archive_project(hive, &target), 400)
        }
        ("GET", ["api", "projects", slug, "timeline"]) => timeline::handle_project_timeline(hive, &crate::http::decode(slug), &req),
        ("GET", ["api", "projects", slug, "done"]) => done_tasks::handle_project_done(hive, &crate::http::decode(slug), &req),
        ("POST", ["api", "projects", slug, "terminal"]) => timeline::handle_project_terminal(hive, &crate::http::decode(slug), &b),
        ("GET", ["api", "projects", slug, "files"]) => project_browser::handle_project_files(hive, slug),
        ("GET", ["api", "projects", slug, "changes"]) => project_browser::handle_project_changes(hive, slug, &req),
        ("GET", ["api", "projects", slug, "links"]) => project_browser::handle_get_project_links(hive, slug),
        ("POST", ["api", "projects", slug, "links"]) => project_browser::handle_post_project_link(hive, slug, &b),
        ("DELETE", ["api", "projects", slug, "links", _]) => project_browser::handle_delete_project_link(hive, slug, id(4)),
        ("POST", ["api", "projects", slug, "sync"]) => ok_or(hive.project_dir(slug).and_then(|dir| {
            let res = hive_protocol::sync::apply(&dir, &b)?;
            ops::touch_project(hive, slug, &json!(["vm"]));
            let vm_p = dir.to_string_lossy().into_owned();
            hive.db.run("update projects set path=?, node=case when trim(coalesce(node,''))='' then 'vm' else node end, updated=? where lower(slug)=lower(?) and (trim(coalesce(path,''))='' or lower(coalesce(node,''))='vm')", args!(vm_p, now(), slug));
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
        ("GET", ["api", "tasks"]) => {
            let nodes = hydrated_nodes(hive);
            let by_session = !req.q("session").is_empty();
            let open_only = req.q("open") == "1";
            let sess_aid = if by_session { ops::resolve_session_agent(hive, req.q("session")).map(|(a, _)| a).unwrap_or(0) } else { 0 };
            if by_session && (open_only || req.q("external") == "1") && (if sess_aid > 0 { hive.fence_external_agent(sess_aid).is_err() } else { hive.fence_external_session(req.q("session")).is_err() }) {
                return Res::json(&json!([]));
            }
            let mut rows = if by_session {
                ops::session_tasks(hive, req.q("session"), open_only)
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
        ("GET", ["api", "tasks", raw]) if req.q("view") == "popup" && raw.parse::<i64>().is_ok() => {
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
        ("GET", ["api", "tasks", raw]) if raw.parse::<i64>().is_ok() => {
            let tid = id(2);
            let mut task = hive.db.get("select t.*, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select r.node from requests r where r.id=t.request_id), '') as source_node, coalesce((select lower(trim(coalesce(json_extract(r.context,'$.execution_target'),''))) from requests r where r.id=t.request_id), '') as execution_target, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title is not null and trim(ft.title)!='' order by case when lower(trim(ft.title)) not like 'acknowledge server-restart%' and lower(trim(ft.title)) not like 'acknowledge restart%' then 0 else 1 end, case when ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' then 0 else 1 end, coalesce(nullif(ft.at,0), ft.id) asc, ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name, coalesce(a.session_title,'') as agent_session_title, case when t.agent_id>0 then (select count(*) from tasks tc where tc.agent_id=t.agent_id and tc.status!='dropped' and coalesce(tc.assignee,'agent')!='owner') else 1 end as agent_task_count, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(a.thread,'') as agent_thread, coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model, coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid));
            let aid = task.as_ref().and_then(|t| t["agent_id"].as_i64()).unwrap_or(0);
            if let Some(ref mut t) = task {
                let has_html = t["view_html"].as_str().is_some_and(|html| !html.trim().is_empty());
                t["has_view"] = json!(i32::from(has_html));
                t["has_custom_view"] = json!(has_html);
                t["origin"] = json!(hive_protocol::task_origin_label(&s(&t["source_node"])));
                t["session_is_external"] = json!(is_external_session_row(aid, &s(&t["agent_role"]), &s(&t["mode"])));
                ops::enrich_task_deps(hive, t);
                let is_sub_row = t["parent_task_id"].as_i64().unwrap_or(0) > 0 || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent";
                let has_apr = ops::has_pending_approval(hive, aid, tid);
                let eff_nk = if has_apr { "owner" } else { ops::row_needs_kind(t, is_sub_row) };
                t["needs_is_error"] = json!(ops::is_needs_error_row(t));
                t["needs_kind"] = json!(eff_nk);
                t["has_pending_approval"] = json!(has_apr);
                t["human_required"] = json!(s(&t["status"]) == "needs" && (has_apr || eff_nk == "owner"));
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
            let lim = req.q("tail").parse::<i64>().ok().map(|n| n.clamp(10, 5000)).unwrap_or(if after == 0 && !all { 300 } else { 2000 });
            let is_ext_task = task.as_ref().is_some_and(|t| is_external_session_row(aid, &s(&t["agent_role"]), &s(&t["mode"])));
            let local_rows = if is_sess && is_ext_task && before == 0 && around == 0 {
                let aname = task.as_ref().map(|t| s(&t["agent_name"])).unwrap_or_default();
                let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
                local_session_transcript(std::path::Path::new(&home), &aname, tid, after)
            } else { None };
            let (mut log, has_older) = if let Some(lr) = local_rows {
                trim_local_log_window(lr, lim, after, all)
            } else {
                fetch_task_log_window(hive, is_sess, aid, tid, (after, before, around, all, lim))
            };
            let mut sub_rows = if is_sess && aid > 0 {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id in (select id from tasks where agent_id=?) order by id desc limit 80", args!(aid))
            } else {
                hive.db.all("select id, at, task_id, who, text from log where who='subagent' and task_id=? order by id desc limit 80", args!(tid))
            };
            sub_rows.reverse();
            for r in log.iter().filter(|r| s(&r["who"]) == "subagent") { sub_rows.push(r.clone()); }
            let nodes = hydrated_nodes(hive);
            let subagents = task_subagents(hive, task.as_ref(), &sub_rows, &nodes);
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
        ("GET", ["api", "tasks", _, "timeline"]) => timeline::handle_task_timeline(hive, id(2), &req),
        ("GET", ["api", "prompts", pid, "trace"]) => timeline::handle_prompt_trace(hive, &crate::http::decode(pid), &req),
        ("GET", ["api", "tasks", _, "outcome"]) => match crate::db::catchup_view::task_outcome_payload(hive, id(2)) {
            Some(mut row) => {
                done_tasks::enrich_outcome_payload(hive, id(2), &mut row);
                let bytes = serde_json::to_vec(&row).unwrap_or_default();
                let digest = Sha256::digest(&bytes);
                let mut hex = String::with_capacity(16);
                for b in &digest[..8] { use std::fmt::Write; let _ = write!(hex, "{b:02x}"); }
                let etag = format!("\"o-{}-{hex}\"", id(2));
                if state::etag_matches(&req, &etag) {
                    Res::new(304, "application/json", "").header("ETag", &etag).header("Cache-Control", "private, no-cache")
                } else {
                    Res::new(200, "application/json", bytes).header("ETag", &etag).header("Cache-Control", "private, no-cache")
                }
            }
            None => Res::err(404, "Task not found."),
        },
        ("GET", ["api", "tasks", _, "outcome", "view"]) => {
            match crate::db::catchup_view::task_outcome_view_row(hive, id(2), req.q("rev").parse::<i64>().unwrap_or(0)) {
                Some(r) if !s(&r["outcome_html"]).trim().is_empty() => {
                    let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                    let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                    let html = s(&r["outcome_html"]).replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(&req)))));
                    Res::new(200, "text/html; charset=utf-8", with_kit(hive, &html, json!({"task":tid,"state":st})))
                        .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src 'self' data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/settings/apply {host}/api/settings/catalog http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
                }
                _ => Res::err(404, "No interactive HTML outcome for this task."),
            }
        }
        ("POST", ["api", "tasks", _, "handoff-node"]) => {
            let tid = id(2);
            let tgt = s(&b["target"]).trim().to_ascii_lowercase();
            let ext_row = if tgt == "vm" {
                hive.db.get("select t.agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid))
                    .filter(|r| is_external_session_row(r["agent_id"].as_i64().unwrap_or(0), &s(&r["agent_role"]), &s(&r["mode"])))
            } else { None };
            if let Some(er) = ext_row {
                let aid = er["agent_id"].as_i64().unwrap_or(0);
                let active_tid = if aid > 0 {
                    hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by case when status in ('working','needs','open','queued') then 0 else 1 end, updated desc, id desc limit 1", args!(aid))
                        .and_then(|r| r["id"].as_i64()).filter(|&x| x > 0).unwrap_or(tid)
                } else { tid };
                ok_or(session_sync::transfer_to_hive(hive, &active_tid.to_string(), &json!({"execution_target": "vm", "edit_on_device": "", "reason": s(&b["reason"])})), 400)
            } else {
                ok_or(hive.handoff_task_node(tid, &s(&b["target"]), &s(&b["reason"])).map(|mut v| {
                    if tgt == "vm" {
                        let trow = hive.db.get("select coalesce(t.agent_id,0) as aid, coalesce(t.project,'') as proj, coalesce(json_extract(r.context,'$.folder'),'') as folder from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(tid)).unwrap_or(json!({}));
                        let (aid, proj, mut folder) = (trow["aid"].as_i64().unwrap_or(0), s(&trow["proj"]), s(&trow["folder"]));
                        if folder.trim().is_empty() && !proj.trim().is_empty() {
                            let cp = crate::hive::project_lead::canonical_project_slug(hive, &proj);
                            folder = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(cp)).map(|r| s(&r["path"])).unwrap_or_default();
                        }
                        let ws = session_sync::sync_workspace_to_cloud_vm(hive, aid, tid, &proj, &folder);
                        let warnings = ws["warnings"].as_array().cloned().unwrap_or_default();
                        if let Some(vp) = ws["vm_path"].as_str().filter(|p| !p.is_empty()) { v["folder"] = json!(vp); }
                        let mut note = s(&v["note"]);
                        if s(&ws["status"]) == "synced" { note.push_str(&format!(" Workspace mirrored to `{}`.", s(&ws["vm_path"]))); }
                        if let Some(w) = warnings.first().and_then(Value::as_str) { note.push(' '); note.push_str(w); }
                        v["note"] = json!(note);
                        v["workspace_sync"] = ws;
                        v["warnings"] = json!(warnings);
                        hive.bump();
                    }
                    v
                }), 400)
            }
        }
        ("POST", ["api", "nodes", "power"]) => Res::json(&hive.handle_node_power(&s(&b["node"]), &s(&b["state"]))),
        ("GET", ["api", "setup", "export"]) => Res::json(&crate::db::setup::export_setup(hive))
            .header("Content-Disposition", "attachment; filename=\"my-hive.hive-setup.json\""),
        ("POST", ["api", "setup", "import"]) => ok_or(crate::db::setup::import_setup(hive, &b), 400),
        ("GET", ["api", "tasks", _, "inputs", _]) => {
            match hive.db.get("select text from log where id=? and task_id=? and who in ('session input','model input')", args!(id(4), id(2))) {
                Some(row) => Res::json(&row).header("Cache-Control", "no-store"),
                None => Res::err(404, "Input not found for this task."),
            }
        }
        ("GET", ["api", "tasks", _, "inspector"]) => inspector::handle_task_inspector(hive, id(2)),
        ("GET", ["api", "tasks", _, "subagent", sub_id]) => subagent_history_since(hive, id(2), sub_id, id_q(&req, "after")),
        ("POST", ["api", "tasks", _, "subagents", "resume-paused"]) => handle_resume_paused_subagents(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "subagents", "dismiss-paused"]) => handle_dismiss_paused_subagents(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "config"]) => match hive.update_task_config(id(2), &b) {
            Ok(v) => Res::json(&v),
            Err(e) => Res::err(if e == "No such task." { 404 } else { 400 }, &e),
        },
        ("GET", ["api", "immune", "bundle"]) => Res::json(&json!({"version": 0, "guards": [], "meta_classes": [], "jit_alerts": [], "project_lineage": [], "retired": true})),
        ("POST", ["api", "immune", "events"]) => Res::json(&json!({"ok": true, "retired": true})),
        ("GET", ["api", "embeddings", "status"]) => Res::json(&crate::db::embeddings::embedding_stats(&hive.db)),
        ("GET", ["api", "embeddings", "search"]) => Res::json(&crate::db::embeddings::search_api(
            &hive.db,
            req.q("q"),
            req.q("kind"),
            req.q("project"),
            req.q("limit").parse().unwrap_or(10),
        )),
        ("POST", ["api", "embeddings", "backfill"]) => {
            let mut repos: Vec<(String, std::path::PathBuf)> = crate::db::project_paths(&hive.db)
                .into_iter()
                .map(|(sl, p)| (sl, std::path::PathBuf::from(p)))
                .filter(|(_, p)| p.is_dir())
                .collect();
            if let Some(r) = hive.repo.clone().filter(|p| p.is_dir()) {
                if !repos.iter().any(|(sl, _)| sl.eq_ignore_ascii_case("hive")) {
                    repos.push(("hive".into(), r));
                }
            }
            let max_n = b["max"].as_u64().unwrap_or(1000) as usize;
            let res = crate::db::embeddings::backfill_selective_corpus(&hive.db, &repos, 48, 0, max_n);
            Res::json(&json!({"backfill": res, "status": crate::db::embeddings::embedding_stats(&hive.db)}))
        }
        ("POST", ["api", "tasks"]) => handle_post_tasks(hive, &b),
        ("POST", ["api", "tasks", _, "message"]) => {
            let tid = id(2);
            let cmid = s(&b["client_msg_id"]);
            if !cmid.is_empty() {
                if let Some(cached) = hive.dedup_sent_get(&format!("msg:{tid}:{cmid}")) { return Res::json(&cached); }
            }
            let txt = if s(&b["mode"]) == "plan" { format!("[PLAN MODE: outline a plan and wait before editing]\n{}", s(&b["text"])) } else { s(&b["text"]) };
            let sender = match s(&b["sender"]).trim().to_ascii_lowercase().as_str() {
                "hive" => "hive",
                "system" => "system",
                "handoff" => "handoff",
                "agent" => "agent",
                _ => "owner",
            };
            let fu_id = b["follows_up_task_id"].as_i64().unwrap_or(0);
            let want_queue = b["queue"] == true || s(&b["delivery"]) == "queue";
            let desktop_delivered = !want_queue && s(&b["delivery"]) == "desktop_ui";
            let send_now = !want_queue && !desktop_delivered && (b["interrupt"] == true || s(&b["delivery"]) == "now");
            let res = if want_queue && sender == "owner" {
                hive.queue_owner_message(tid, &txt, fu_id)
            } else {
                hive.send_task_message(tid, &txt, sender, fu_id, desktop_delivered, send_now)
            };
            ok_or(res.map(|out| {
                if sender == "owner" { crate::db::catchup_view::clear_draft(hive, &format!("chat:{tid}")); }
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
            ok_or(ops::answer_clarification_with_delivery(hive, tid, &b, desktop_delivered).inspect(|out| {
                crate::db::catchup_view::clear_draft(hive, &format!("chat:{tid}"));
                if !cmid.is_empty() { hive.dedup_sent_put(&format!("clarify:{tid}:{cmid}"), out.clone()); }
            }), 400)
        }
        ("POST", ["api", "tasks", _, "progress"]) => handle_task_progress(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "end"]) => {
            let tid = id(2);
            let mut payload = b.clone();
            crate::hive::Hive::stamp_http_end_mcp_schema(&mut payload, &req.headers);
            if payload["manual"] != true {
                if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
            }
            if payload["done"] != true && !s(&payload["status"]).trim().eq_ignore_ascii_case("parked") {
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
                    } else if !(s(&payload["status"]).trim().eq_ignore_ascii_case("blocked") && payload["options"].as_array().is_none_or(Vec::is_empty)) {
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
            let skew_warn = hive.legacy_mcp_schema_skew_warning_for_task(tid, &payload);
            ok_or(hive.end_task(tid, &payload).map(|()| {
                if payload["done"] == true {
                    hive.db.run("update tasks set started_at=case when coalesce(started_at,0)=0 then at else started_at end, completed_at=case when coalesce(completed_at,0)=0 then ? else completed_at end where id=?", args!(now(), tid));
                    hive.bump();
                }
                if let Some(w) = skew_warn { json!({"ok":true,"warning":w,"schema_skew":{"missing_fields":["bug_class"],"min_schema_ver":crate::hive::Hive::CURRENT_END_TASKS_SCHEMA_VER}}) } else { json!({"ok":true}) }
            }), 400)
        }
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "park"]) => ok_or(hive.park_task(id(2)), 409),
        ("POST", ["api", "tasks", _, "pause"]) => ok_or(hive.pause_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "resume"]) => ok_or(hive.resume_task_with_retry(id(2), b["retry"] == true), 409),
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
        ("POST", ["api", "tasks", _, "assign-folder"]) => project_browser::handle_assign_folder(hive, id(2), &b),
        ("POST", ["api", "tasks", "mark-all-read"]) => Res::json(&ops::mark_all_done_read(hive, &s(&b["project"]), b["agent_id"].as_i64().unwrap_or(0))),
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
        ("POST", ["api", "tasks", _, "start"]) => handle_start_task(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "complete"]) => handle_complete_task(hive, id(2), &b),
        ("POST", ["api", "tasks", _, "action"]) => ok_or(hive.view_action(id(2), &b), 409),
        ("GET" | "POST", ["api", "tasks", _, "state"]) => ok_or(ops::task_state(hive, id(2), if m == "GET" { &Value::Null } else { &b }).map(|st| json!({"state":st})), 404),
        ("GET", ["api", "tasks", _, "context"]) => task_context(hive, id(2), req.q("q"), req.q("limit").parse().unwrap_or(8)),
        ("POST", ["api", "tasks", _, "publish-addon"]) => ok_or(ops::publish_sanitized_workspace(hive, id(2), &s(&b["title"]), &s(&b["description"])), 400),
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
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; frame-src 'self' {host}/api/files/ http://127.0.0.1:* http://localhost:* blob:; img-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; media-src 'self' data: blob: {host}/api/files/ http://127.0.0.1:* http://localhost:*; font-src 'self' data: {host}/inter.woff2 http://127.0.0.1:* http://localhost:*; connect-src 'self' {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state {host}/api/tasks/{tid}/context {host}/api/drafts http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'"))
            }
            _ => Res::err(404, "No HTML dashboard for this task yet."),
        },
        ("PUT" | "POST", ["api", "tasks", _, "view"]) => {
            let tid = id(2);
            if m == "POST" {
                if let Err(e) = hive.fence_external_task(tid) { return Res::err(409, &e); }
            }
            if !s(&b["url"]).trim().is_empty() {
                return Res::err(400, "Live App URL wrapper has been removed; pass html directly.");
            }
            if m == "PUT" && b["state"].as_object().is_some_and(|st| !st.is_empty()) {
                hive.db.run("update tasks set owner_view_state='{}' where id=?", args!(tid));
            }
            let (html_out, enforce) = (s(&b["html"]), b["enforce"].as_bool().unwrap_or(false));
            ok_or(ops::set_task_view_checked(hive, tid, &html_out, &b["state"], enforce).map(|m| json!({"ok":true,"message":m})), 400)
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
        // An app opened on its own has no task to steer, so its action starts a direct session.
        ("POST", ["api", "apps", slug, "action"]) => ok_or(ops::update_app_state(hive, slug, &b["state"]).and_then(|st| {
            let sess = hive.start_direct_session(&json!({"node": format!("{slug} app"), "prompt": ops::action_text(&format!("the \"{slug}\" app"), &b, &st["state"]), "title": format!("{slug} app action")}))?;
            Ok(json!({"ok": true, "id": sess["request_id"], "task_id": sess["id"]}))
        }), 404),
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
        ("GET", ["api", "rules"]) => {
            let st_q = req.q("status").trim().to_ascii_lowercase();
            if st_q == "proposed" { return Res::json(&json!(crate::db::rule_proposals::list_proposed_rules(hive, req.q("folder"), req.q("project")))); }
            let base = if [req.q("site"), req.q("folder"), req.q("app"), req.q("node"), req.q("project")].iter().all(|x| x.is_empty()) { all_active_rules(hive) } else { ops::rules_for(hive, &[req.q("node").into()], req.q("site"), req.q("app"), req.q("folder"), req.q("project")) };
            let mut out = rules_payload(hive, base, req.q("folder"), req.q("project"), req.q("include_refs") == "1");
            if st_q == "all" { out.extend(crate::db::rule_proposals::list_proposed_rules(hive, req.q("folder"), req.q("project"))); }
            Res::json(&json!(out))
        }
        ("GET", ["api", "rules", "triage"]) => Res::json(&crate::db::rule_triage::triage_payload(hive)),
        ("POST", ["api", "rules", "triage", "resolve"]) => ok_or(crate::db::rule_triage::resolve_triage_cluster(hive, &b), 400),
        ("POST", ["api", "rules", _, "dry-run"]) => ok_or(crate::db::rule_proposals::dry_run_proposal(hive, id(2), &b), 400),
        ("POST", ["api", "rules", _, "confirm"]) => ok_or(crate::db::rule_proposals::confirm_rule_proposal(hive, id(2), &b), 400),
        ("POST", ["api", "rules", _, "dismiss"]) => ok_or(crate::db::rule_proposals::dismiss_rule_proposal(hive, id(2)), 400),
        ("POST", ["api", "rules", _, "override"]) => ok_or(ops::override_rule(hive, id(2)), 404),
        ("GET", ["api", "approvals"]) => Res::json(&json!(ops::list_approvals(hive, req.q("status")))),
        ("POST", ["api", "approvals"]) => ok_or(ops::request_external_approval(hive, &b), 400),
        ("GET", ["api", "approvals", aid]) => match ops::get_approval(hive, aid) { Some(a) => Res::json(&a), None => Res::err(404, "No such approval request.") },
        ("POST", ["api", "approvals", "policy"]) => ok_or(ops::set_approval_policy(hive, &s(&b["tool"]), &s(&b["action"]), b["allow"].as_bool().unwrap_or(false)), 400),
        ("POST", ["api", "approvals", aid, "decide"]) => ok_or(ops::decide_approval(hive, aid, &b), 400),
        ("POST", ["api", "approvals", "resolve-event"]) => ok_or(ops::resolve_matching_approvals(hive, &s(&b["event"]), &s(&b["detail"]), &s(&b["target"])), 400),
        // @synthesis: preserves 2a59a6fe rule provenance enforcement on active rules while routing status="proposed" to non-blocking rule_proposals::propose_rule
        ("POST", ["api", "rules"]) => ok_or(if s(&b["status"]).trim().eq_ignore_ascii_case("proposed") {
            crate::db::rule_proposals::propose_rule(hive, &b)
        } else {
            let ns = { let v = s(&b["namespace"]); if !v.trim().is_empty() { v } else { s(&b["when"]["namespace"]) } };
            let sk = { let v = s(&b["source_kind"]); if !v.trim().is_empty() { v } else { s(&b["when"]["source_kind"]) } };
            let su = { let v = s(&b["source_url"]); if !v.trim().is_empty() { v } else { s(&b["when"]["source_url"]) } };
            let (cmd, wj) = crate::db::rule_proposals::merge_when_meta(&b, "", "", false);
            ops::add_rule_replacing_with_rationale(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0), crate::db::rules_ops::RuleRationale { rationale: &s(&b["rationale"]), failure_mode: &s(&b["failure_mode"]), tradeoff: &s(&b["tradeoff"]), synthesis_note: &s(&b["synthesis_note"]), origin_task_id: b["origin_task_id"].as_i64().unwrap_or(0), namespace: &ns, source_kind: &sk, source_url: &su, source_quote: &s(&b["source_quote"]), enforce_provenance: sk.trim() != "system", allow_downgrade: b["allow_downgrade"] == true }).map(|rid| { ops::set_rule_meta(hive, rid, &cmd, &json!(wj)); json!({"id":rid,"open_decisions":crate::db::manager::open_decisions(hive, &s(&b["scope"])).len()}) })
        }, 400),
        ("GET", ["api", "knowledge", "health"]) => Res::json(&crate::db::manager::health_report(hive)),
        ("GET", ["api", "knowledge", "view"]) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &crate::db::kb_view::render_html_with_focus(&crate::db::kb_view::snapshot_for_view(hive, req.q("tab")), req.q("tab"), req.q("chrome") == "single", req.q("focus")), json!({"home":"/api/knowledge"})))
            .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'"),
        ("GET", ["api", "knowledge", "slice"]) => Res::json(&crate::db::kb_view::slice(hive, req.q("tab"), req.q("item").parse::<i64>().unwrap_or(0))),
        ("POST", ["api", "knowledge", "action"]) => ok_or(crate::db::kb_view::handle_action(hive, &b), 400),
        ("POST", ["api", "knowledge", "consolidate"]) => Res::json(&if s(&b["mode"]) == "hygiene" { crate::db::manager::run_hygiene(hive) } else { crate::db::manager::run_manager_cycle(hive) }),
        ("POST", ["api", "knowledge", "resolve"]) => ok_or(crate::db::manager::resolve_decision(hive, b["id"].as_i64().unwrap_or(0), &s(&b["choice"])), 400),
        ("POST", ["api", "knowledge", "restore"]) => ok_or(crate::db::manager::restore_item(hive, &s(&b["kind"]), b["id"].as_i64().unwrap_or(0)), 400),
        ("PUT" | "PATCH", ["api", "rules", _]) => ok_or(if hive.db.get("select 1 from rules where id=? and active=0 and status='proposed' and coalesce(archived_at,0)=0", args!(id(2))).is_some() {
            crate::db::rule_proposals::edit_rule_proposal(hive, id(2), &b)
        } else {
            ops::update_rule(hive, Actor::owner(), id(2), b.get("text").and_then(Value::as_str), b.get("scope").and_then(Value::as_str)).inspect(|_| { if b.get("check_cmd").is_some() || b.get("when").is_some() || b.get("path_glob").is_some() || b.get("verifier_snippet").is_some() { let (cmd, wj) = crate::db::rule_proposals::merge_when_meta(&b, "", "", false); ops::set_rule_meta(hive, id(2), &cmd, &json!(wj)); } })
        }, 400),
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
        ("GET", ["api", "quota"]) => Res::json(&provider_quotas(hive, req.q("refresh") == "1")),
        ("GET", ["api", "vitals"]) => Res::json(&if req.q("format") == "brief" { json!({"brief": hive.vitals_brief_line(), "alerts": hive.vitals_alerts()}) } else { hive.vitals_snapshot(req.q("refresh") == "1") }),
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
        ("GET", ["api", "memory"]) => ok_or(ops::memory(hive, &{ let k = { let x = req.q("kind"); if !x.is_empty() { x } else { req.q("tier") } }; if req.q("q").is_empty() { json!({"action":"get","kind":k,"key":req.q("key"),"host":req.q("host")}) } else { json!({"action":"search","query":req.q("q"),"kind":k,"mode":req.q("mode"),"project":req.q("project"),"folder":req.q("folder"),"include_personal":req.q("include_personal") == "1","limit":req.q("limit").parse::<i64>().unwrap_or(10)}) } }), 400),
        ("POST", ["api", "memory"]) => ok_or(ops::memory(hive, &b).inspect(|_| { if matches!(s(&b["action"]).as_str(), "save_profile" | "save_contact" | "save_playbook") { crate::db::manager::emit_event(hive, "memory_saved", "", 0, &format!("{}: {}", s(&b["key"]), s(&b["value"]))); } }), 400),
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
        ("GET", ["api", "objects"]) => Res::json(&json!({"objects": ops::list_objects(hive, req.q("kind"), req.q("scope"), req.q("status"), req.q("q"), req.q("limit").parse::<i64>().unwrap_or(80)), "kinds": ops::object_kinds_summary(hive)})),
        ("POST", ["api", "objects"]) => ok_or(ops::put_object(hive, &b), 400),
        ("GET", ["api", "objects", _]) => match hive.db.get("select * from objects where id=?", args!(id(2))) {
            Some(r) => Res::json(&r),
            None => Res::err(404, "No such object."),
        },
        ("GET", ["api", "objects", _, "view"]) => match hive.db.get("select view_html from objects where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() => Res::new(200, "text/html; charset=utf-8", s(&r["view_html"]))
                .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:"),
            _ => Res::err(404, "No HTML view for this object."),
        },
        ("PATCH" | "PUT", ["api", "objects", _]) => ok_or(ops::update_object(hive, id(2), &b), 400),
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
        ("GET", ["api", "files"]) => Res::json(&json!(project_browser::list_files_with_disk(hive, req.q("project")))),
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
        ("GET" | "HEAD", ["api", "files", .., fid]) => match hive.db.get("select * from files where id=?", args!(fid.parse::<i64>().unwrap_or(0))) {
            Some(f) => file_res(&req, &hive.state.join("files").join(format!("{fid}-{}", s(&f["name"]))), &s(&f["name"])).unwrap_or_else(|_| Res::err(404, "file gone")),
            None if !fid.is_empty() && !fid.starts_with('.') && !fid.contains(['/', '\\']) && !fid.contains("..") => {
                let direct = hive.state.join("files").join(fid);
                if direct.is_file() { file_res(&req, &direct, fid).unwrap_or_else(|_| Res::err(404, "file gone")) } else { Res::err(404, "no such file") }
            }
            None => Res::err(404, "no such file"),
        },
        ("GET" | "HEAD", ["api", "file-preview", ..]) => file_preview::handle(hive, &req),
        ("GET", ["api", "browser", "proxy"]) => project_browser::handle_browser_proxy(hive, &req),
        ("GET", ["api", "vm", "screen"]) => match crate::vm::screen() { Some(png) => Res::new(200, "image/png", png), None => Res::err(404, "VM screen not running.") },
        ("POST", ["api", "node", "hello"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = s(&b["id"]);
            let kind = s(&b["kind"]);
            let mac_reconnected = kind == "mac" && !hive.db.all("select id,kind,name,seen,tools from nodes where kind='mac' order by seen desc limit 4", &[]).iter().any(crate::hive::node_online);
            hive.db.run("delete from nodes where kind=? and name=? and id!=? and display_name is null and seen < ?", args!(kind.clone(), s(&b["name"]), nid.clone(), now() - 3_600_000));
            let mut nmeta = serde_json::Map::new();
            let (eng, plat) = (s(&b["engine"]), s(&b["platform"]));
            if !eng.trim().is_empty() { nmeta.insert("engine".into(), json!(eng)); }
            if !plat.trim().is_empty() { nmeta.insert("platform".into(), json!(plat)); }
            if !b["locks"].is_null() { nmeta.insert("locks".into(), b["locks"].clone()); }
            if b["vitals"].is_object() { nmeta.insert("vitals".into(), b["vitals"].clone()); }
            let phone_live = nid != crate::hive::PHONE_ID || hive_phone::connected();
            let seen_at = if phone_live { now() } else { 0 };
            let mut auto_woke_mac = false;
            let explicit_pw = s(&b["power"]).trim().to_ascii_lowercase();
            if !explicit_pw.is_empty() {
                nmeta.insert("power".into(), json!(explicit_pw.clone()));
                nmeta.insert("power_at".into(), json!(seen_at));
                auto_woke_mac = kind.eq_ignore_ascii_case("mac") && explicit_pw == "awake";
            } else if seen_at > 0 {
                if let Some(ex_meta) = hive.db.get("select meta from nodes where id=?", args!(nid.clone())).and_then(|r| serde_json::from_str::<Value>(&s(&r["meta"])).ok()) {
                    let cur_pw = s(&ex_meta["power"]).trim().to_ascii_lowercase();
                    if matches!(cur_pw.as_str(), "sleeping" | "offline") {
                        let pw_at = ex_meta["power_at"].as_i64().unwrap_or(0);
                        let clamshell = b["vitals"]["clamshell_closed"].as_bool().or_else(|| ex_meta["vitals"]["clamshell_closed"].as_bool()).unwrap_or(false);
                        let vitals_after = b["vitals"]["collected_at"].as_i64().is_some_and(|c| c >= pw_at.saturating_add(15_000));
                        let grace_ok = pw_at <= 0 || seen_at >= pw_at.saturating_add(30_000);
                        if !clamshell && (grace_ok || vitals_after) {
                            nmeta.insert("power".into(), json!("awake"));
                            nmeta.insert("power_at".into(), json!(seen_at));
                            auto_woke_mac = kind.eq_ignore_ascii_case("mac");
                        }
                    }
                }
            }
            hive.db.run(
                "insert into nodes(id,kind,name,notes,tools,seen,version,meta) values(?,?,?,?,?,?,?,?) on conflict(id) do update set kind=excluded.kind,name=excluded.name,notes=excluded.notes,tools=excluded.tools,seen=case when excluded.seen>0 then excluded.seen else nodes.seen end,version=excluded.version,meta=json_patch(case when json_valid(nodes.meta) and json_type(nodes.meta)='object' then nodes.meta else '{}' end, excluded.meta)",
                args!(nid.clone(), kind.clone(), s(&b["name"]), s(&b["notes"]), b["tools"].clone(), seen_at, s(&b["version"]), Value::Object(nmeta).to_string()),
            );
            let (th, label) = (hash(&token(&req)), format!("{}:{}", kind, s(&b["name"])));
            if hive.db.get("select 1 from tokens where hash=? and node=?", args!(th.clone(), label)).is_some() {
                hive.db.run("update tokens set node_id='' where node_id=? and hash!=?", args!(nid.clone(), th.clone()));
                hive.db.run("update tokens set node_id=? where hash=?", args!(nid, th));
            }
            if auto_woke_mac { let _ = hive.restore_mac_tasks_on_wake(); }
            #[cfg(not(test))]
            if mac_reconnected { let h = hive.clone(); std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_secs(2)); let _ = h.retry_pending_external_wakes(); }); }
            #[cfg(test)] let _ = mac_reconnected;
            hive.bump(); Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES}))
        }
        ("GET", ["api", "node", "next"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = req.q("id").to_string();
            const NODE_NEXT_SEEN_SQL: &str = "update nodes set seen=?1, meta=case when json_valid(meta) and json_type(meta)='object' and lower(coalesce(json_extract(meta,'$.power'),'')) in ('sleeping','offline') and coalesce(json_extract(meta,'$.vitals.clamshell_closed'),0)!=1 and cast(coalesce(json_extract(meta,'$.power_at'),0) as integer)>0 and ?1>=cast(coalesce(json_extract(meta,'$.power_at'),0) as integer)+45000 then json_set(meta,'$.power','awake','$.power_at',?1) else meta end where id=?2";
            if nid != crate::hive::PHONE_ID || hive_phone::connected() {
                hive.db.run(NODE_NEXT_SEEN_SQL, args!(now(), nid.clone()));
            }
            let call = hive.wait_until(25_000, || {
                if hive.moved_to.lock().unwrap().is_some() { return Some(json!({"_moved":true})); }
                let c = hive.db.get("select c.id,c.tool,c.args,t.id as task,t.title from calls c left join agents a on a.id=c.agent_id left join tasks t on t.id=coalesce((select at.id from tasks at where at.agent_id=c.agent_id and at.status in ('working','open','needs') order by case at.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, at.id desc limit 1), (select at.id from tasks at where at.id=a.task_id and at.status not in ('done','dropped'))) where c.node=? and c.status='queued' order by c.id limit 1", args!(nid))?;
                hive.db.run("update calls set status='sent' where id=?", args!(c["id"].clone())); Some(c)
            });
            if call.as_ref().is_some_and(|c| c["_moved"] == true) { return Res::new(410, "application/json", json!({"error":"Moved","moved_to":hive.moved_to.lock().unwrap().clone().unwrap_or_else(|| "auto".into())}).to_string()); }
            if nid != crate::hive::PHONE_ID || hive_phone::connected() {
                hive.db.run(NODE_NEXT_SEEN_SQL, args!(now(), nid.clone()));
            }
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
                Err(e) => Res::err(if e.starts_with("Fenced ") { 409 } else { 400 }, &e),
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

const HIDDEN_LOG_WHO_SQL: &str = "who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor','context')";
const CONV_LOG_WHO_SQL: &str = "(who in ('owner','agent','progress','done','needs you','handoff','hive') or who like 'owner%')";

fn is_conv_log_who(who: &str) -> bool {
    matches!(who, "owner" | "agent" | "progress" | "done" | "needs you" | "handoff" | "hive") || who.starts_with("owner")
}

fn merge_log_rows_asc(raw: Vec<Value>, conv: Vec<Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::with_capacity(raw.len() + conv.len());
    let mut merged = Vec::with_capacity(raw.len() + conv.len());
    for row in raw.into_iter().chain(conv) {
        let rid = row["id"].as_i64().unwrap_or(0);
        if rid <= 0 || seen.insert(rid) { merged.push(row); }
    }
    merged.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
    merged
}

fn trim_local_log_window(lr: Vec<Value>, lim: i64, after: i64, all: bool) -> (Vec<Value>, bool) {
    let cap = lim as usize;
    if all || after > 0 || lr.len() <= cap { return (lr, false); }
    let tail_start = lr.len() - cap;
    let conv_cap = (lim.min(60)) as usize;
    let mut keep_idx: Vec<usize> = (0..tail_start).rev().filter(|&i| is_conv_log_who(&s(&lr[i]["who"]))).take(conv_cap).collect();
    keep_idx.reverse();
    let mut out = Vec::with_capacity(keep_idx.len() + cap);
    for i in keep_idx { out.push(lr[i].clone()); }
    out.extend(lr.into_iter().skip(tail_start));
    (out, true)
}

fn fetch_task_log_window(hive: &Hive, is_sess: bool, aid: i64, tid: i64, (after, before, around, all, lim): (i64, i64, i64, bool, i64)) -> (Vec<Value>, bool) {
    let (mut task_ids, mut req_ids) = (Vec::<i64>::new(), Vec::<i64>::new());
    if is_sess && aid > 0 {
        for r in hive.db.all("select id, coalesce(request_id,0) as request_id from tasks where agent_id=?", args!(aid)) {
            if let Some(t) = r["id"].as_i64().filter(|&n| n > 0) { task_ids.push(t); }
            if let Some(rq) = r["request_id"].as_i64().filter(|&n| n > 0 && !req_ids.contains(&n)) { req_ids.push(rq); }
        }
    } else if tid > 0 {
        task_ids.push(tid);
        if let Some(rq) = hive.db.get("select coalesce(request_id,0) as request_id from tasks where id=?", args!(tid)).and_then(|r| r["request_id"].as_i64()).filter(|&n| n > 0) { req_ids.push(rq); }
    }
    let join = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let (task_in, req_in, use_agent) = (join(&task_ids), join(&req_ids), is_sess && aid > 0);
    let b2_extra = if use_agent { format!(" and coalesce(agent_id,0)!={aid}") } else { String::new() };
    let fetch_branches = |id_op: &str, bound: Option<i64>, who_sql: &str, desc: bool, take: i64| -> Vec<Value> {
        let (ord, id_c) = (if desc { "desc" } else { "asc" }, bound.map(|b| format!(" and id{id_op}{b}")).unwrap_or_default());
        let (mut acc, mut seen) = (Vec::new(), std::collections::HashSet::new());
        let mut push = |sql: String, a: &[Value]| for row in hive.db.all(&sql, a) {
            let rid = row["id"].as_i64().unwrap_or(0);
            if rid <= 0 || seen.insert(rid) { acc.push(row); }
        };
        if use_agent { push(format!("select * from log where agent_id=?1{id_c} and {who_sql} order by id {ord} limit ?2"), args!(aid, take)); }
        if !task_in.is_empty() { push(format!("select * from log where task_id in ({task_in}){id_c}{b2_extra} and {who_sql} order by id {ord} limit ?1"), args!(take)); }
        if !req_in.is_empty() { push(format!("select * from log where request_id in ({req_in}) and +task_id=0{id_c} and who like 'owner%' order by id {ord} limit ?1"), args!(take)); }
        if desc { acc.sort_by_key(|r| std::cmp::Reverse(r["id"].as_i64().unwrap_or(0))); } else { acc.sort_by_key(|r| r["id"].as_i64().unwrap_or(0)); }
        acc.truncate(take as usize);
        acc
    };
    let older_exists = |min_id: i64| min_id > 0 && (
        (use_agent && hive.db.get(&format!("select 1 from log where agent_id=?1 and id<?2 and {HIDDEN_LOG_WHO_SQL} limit 1"), args!(aid, min_id)).is_some())
        || (!task_in.is_empty() && hive.db.get(&format!("select 1 from log where task_id in ({task_in}) and id<?1{b2_extra} and {HIDDEN_LOG_WHO_SQL} limit 1"), args!(min_id)).is_some())
        || (!req_in.is_empty() && hive.db.get(&format!("select 1 from log where request_id in ({req_in}) and +task_id=0 and id<?1 and who like 'owner%' limit 1"), args!(min_id)).is_some())
    );
    let conv_lim = lim.min(60);
    if around > 0 {
        let half = (lim / 2).max(30);
        let mut pre = fetch_branches("<=", Some(around), HIDDEN_LOG_WHO_SQL, true, half + 1);
        let has_older = pre.len() > half as usize;
        if has_older { pre.truncate(half as usize); }
        pre.reverse();
        pre.extend(fetch_branches(">", Some(around), HIDDEN_LOG_WHO_SQL, false, half));
        (pre, has_older)
    } else if before > 0 {
        let rows = merge_log_rows_asc(fetch_branches("<", Some(before), HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches("<", Some(before), CONV_LOG_WHO_SQL, true, conv_lim));
        let has_older = rows.first().and_then(|r| r["id"].as_i64()).is_some_and(older_exists);
        (rows, has_older)
    } else if after == 0 && !all {
        let rows = merge_log_rows_asc(fetch_branches("", None, HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches("", None, CONV_LOG_WHO_SQL, true, conv_lim));
        let has_older = rows.first().and_then(|r| r["id"].as_i64()).is_some_and(older_exists);
        (rows, has_older)
    } else {
        let rows = fetch_branches(">", Some(after), HIDDEN_LOG_WHO_SQL, false, lim + 1);
        if !all && rows.len() > lim as usize {
            (merge_log_rows_asc(fetch_branches(">", Some(after), HIDDEN_LOG_WHO_SQL, true, lim), fetch_branches(">", Some(after), CONV_LOG_WHO_SQL, true, conv_lim)), false)
        } else {
            (rows, false)
        }
    }
}

fn id_q(req: &Req, k: &str) -> i64 { req.q(k).parse().unwrap_or(0) }
fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8", "js" => "text/javascript", "css" => "text/css", "json" => "application/json",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "svg" => "image/svg+xml", "webp" => "image/webp",
        "pdf" => "application/pdf", "mp4" | "m4v" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "m4a" => "audio/mp4", "wav" => "audio/wav", "ogg" => "audio/ogg", "flac" => "audio/flac", "aac" => "audio/aac", "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(crate) use hive_protocol::local_session_transcript;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
