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

const DASHBOARD: &str = include_str!("../../../product-design/web/index.html");
const KIT: &str = include_str!("../../../product-design/web/hive-kit.html");
const ICON: &[u8] = include_bytes!("../../../product-design/icon.png");
const MANIFEST: &str = r##"{"name":"Hive","short_name":"Hive","start_url":"./","display":"standalone","background_color":"#14110f","theme_color":"#14110f","icons":[{"src":"icon.png","sizes":"180x180","type":"image/png"}]}"##;

fn s(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_default()
}
pub fn hash(t: &str) -> String {
    Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}
pub fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).ok();
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn token(req: &Req) -> String {
    req.headers
        .get("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .map(String::from)
        .or_else(|| req.cookie("hive"))
        .unwrap_or_else(|| req.q("key").into())
}
fn with_token_cache<R>(hive: &Hive, f: impl FnOnce(&crate::hive::TokenCache) -> R) -> R {
    let rev = hive.db.tokens_rev();
    let mut tc = hive.token_cache.lock().unwrap();
    if tc.rev != rev {
        tc.hashes.clear();
        tc.file_keys.clear();
        for r in hive.db.all("select hash from tokens", &[]) {
            let h = s(&r["hash"]);
            if !h.is_empty() {
                tc.file_keys.insert(file_key(&h));
                tc.hashes.insert(h);
            }
        }
        tc.rev = rev;
    }
    f(&tc)
}
fn valid(hive: &Hive, t: &str) -> bool {
    !t.is_empty() && with_token_cache(hive, |c| c.hashes.contains(&hash(t)))
}
fn authed(hive: &Hive, req: &Req) -> bool {
    valid(hive, &token(req))
}
fn session_cookie(token: &str) -> String {
    format!("hive={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000")
}
/// A read-only pass to Hive's stored files, derived from a sign-in and good for nothing else. A task view's sandboxed
/// frame sends no cookie, so its `/api/files/` links carry this instead of Hive's token.
fn file_key(token_hash: &str) -> String {
    hash(&format!("files:{token_hash}"))
}
/// A task view or mini-app as served: Hive's Design Kit and SDK come first (so the page's own styles win), told which
/// task or app this is and the state its controls were left in.
fn with_kit(html: &str, about: Value) -> String {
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
    let res = Res::new(if span.is_some() { 206 } else { 200 }, mime(name), body).header("Accept-Ranges", "bytes").header("Content-Disposition", &format!("inline; filename=\"{name}\""));
    Ok(if span.is_some() { res.header("Content-Range", &format!("bytes {start}-{}/{total}", end - 1)) } else { res })
}
fn phone_token_matches(hive: &Hive, candidate: &str) -> bool {
    let k = std::fs::read_to_string(hive.state.join("phone-token")).unwrap_or_default();
    !k.is_empty() && !candidate.is_empty() && candidate == k
}
fn phones(hive: &Hive, req: &Req) -> bool {
    phone_token_matches(hive, &token(req))
}
fn new_token(hive: &Hive, node: &str) -> String {
    let t = random(24);
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(hash(&t), node, now()));
    t
}

fn split_host_port(host: &str) -> Option<(&str, &str)> {
    match host.strip_prefix('[') {
        Some(v6) => {
            let (n, rest) = v6.split_once(']')?;
            let p = match rest {
                "" => "",
                r if r.starts_with(':') && r.len() > 1 => &r[1..],
                _ => return None,
            };
            Some((n, p))
        }
        None => match host.split_once(':') {
            Some((_, "")) => None,
            Some((n, p)) => Some((n, p)),
            None => Some((host, "")),
        },
    }
}

fn owners(hive: &Hive, req: &Req) -> bool {
    if !req.peer.starts_with("127.0.0.1") || req.headers.contains_key("x-forwarded-for") {
        return false;
    }
    let Some((name, port)) = split_host_port(req.headers.get("host").map(String::as_str).unwrap_or("")) else {
        return false;
    };
    ["127.0.0.1", "localhost", "::1"].contains(&name.to_ascii_lowercase().as_str())
        && hive.local.rsplit(':').next() == Some(port)
}

fn phone_pairing(hive: &Arc<Hive>) -> Result<(String, String), Res> {
    let id = crate::p2p::endpoint_id(&hive.state)
        .ok_or_else(|| Res::err(409, "Hive Server P2P ID isn't ready yet; try again in a moment."))?;
    let f = hive.state.join("phone-token");
    let key = std::fs::read_to_string(&f).ok().filter(|k| k.len() >= 40).unwrap_or_else(|| {
        let k = random(32);
        let _ = hive_protocol::write_private_atomic(&f, k.as_bytes());
        k
    });
    hive.start_phone();
    Ok((format!("iroh://{id}"), key))
}

fn ok_or(r: Result<Value, String>, code: u16) -> Res {
    match r {
        Ok(v) => Res::json(&v),
        Err(e) => Res::err(code, &e),
    }
}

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

fn all_active_rules(hive: &Hive) -> Vec<Value> {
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

fn rules_payload(hive: &Hive, rows: Vec<Value>, folder: &str, project: &str, include_refs: bool) -> Vec<Value> {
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

fn safe_origin_and_host(req: &Req) -> bool {
    if let Some(host) = req.headers.get("host").map(String::as_str).filter(|h| !h.is_empty()) {
        if host.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';') {
            return false;
        }
        let Some((name, port)) = split_host_port(host) else { return false };
        if !port.is_empty() && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err()) {
            return false;
        }
        let low = name.to_ascii_lowercase();
        let allowed_host = matches!(low.as_str(), "127.0.0.1" | "localhost" | "::1")
            || (req.peer.starts_with("iroh:") && low == "hive");
        if !allowed_host {
            return false;
        }
    }
    if let Some(origin) = req.headers.get("origin").map(String::as_str).filter(|o| !o.is_empty()) {
        let low = origin.to_ascii_lowercase();
        let local_ok = |pre: &str| low.strip_prefix(pre).is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/'));
        let ok = low == "null"
            || local_ok("http://127.0.0.1")
            || local_ok("http://localhost")
            || local_ok("http://[::1]")
            || low.starts_with("chrome-extension://")
            || low.starts_with("safari-web-extension://")
            || low.starts_with("moz-extension://");
        if !ok {
            return false;
        }
    }
    true
}

pub fn handle(hive: &Arc<Hive>, req: Req) -> Res {
    let ext_origin = req.headers.get("origin").filter(|o| {
        let l = o.to_ascii_lowercase();
        l.starts_with("safari-web-extension://") || l.starts_with("chrome-extension://") || l.starts_with("moz-extension://")
    }).cloned();
    let res = handle_inner(hive, req);
    match ext_origin {
        Some(o) if !res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("access-control-allow-origin")) => {
            res.header("Access-Control-Allow-Origin", &o).header("Vary", "Origin")
        }
        _ => res,
    }
}

fn handle_inner(hive: &Arc<Hive>, req: Req) -> Res {
    if !safe_origin_and_host(&req) {
        return Res::err(403, "Forbidden origin or host header (DNS rebinding / CSRF blocked).");
    }
    let parts: Vec<&str> = req.path.trim_matches('/').split('/').collect();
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
        ("GET", ["health"]) => return Res::json(&json!({"ok":true,"version":hive.version,"endpoint_id":crate::p2p::endpoint_id(&hive.state)})),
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
            if !phones(hive, &req) {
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
            res.upgrade = Some(Box::new(move |conn| hive_phone::device(conn, ver, bld)));
            return res;
        }
        ("POST", ["phone", "bootstrap", dev]) => {
            return if !phones(hive, &req) {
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
            let allowed = owners(hive, &req) || browser_authed || crate::p2p::verify_pair_code(&hive.state, &s(&b["code"]));
            if !allowed {
                return Res::err(403, "Invalid or expired pairing code. Get a fresh link from Hive → Devices.");
            }
            if parts.contains(&"phone") {
                return phone_pairing(hive)
                    .map(|(u, t)| Res::json(&json!({"url":u,"token":t,"endpoint_id":crate::p2p::endpoint_id(&hive.state)})))
                    .unwrap_or_else(|e| e);
            }
            return Res::json(&json!({
                "token": new_token(hive, &format!("{}:{}", s(&b["kind"]), s(&b["name"]))),
                "endpoint_id": crate::p2p::endpoint_id(&hive.state)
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
    if m == "GET" && valid(hive, req.q("key")) && matches!(parts.as_slice(), ["app", _] | ["api", "tasks" | "objects", _, "view"]) {
        return Res::new(302, "text/plain", "").header("Location", &req.path).header("Set-Cookie", &session_cookie(req.q("key")));
    }
    if !(file_pass || authed(hive, &req)) {
        return Res::err(401, "Sign in to Hive first.");
    }
    let (b, id) = (req.json(), |i: usize| parts.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0));
    match (m, parts.as_slice()) {
        ("GET", ["api", "me"]) => Res::json(&json!({"ok":true,"version":hive.version})),
        ("GET", ["api", "pair", "ticket"]) => ok_or(crate::p2p::pair_ticket(&hive.state, false), 503),
        ("POST", ["api", "pair", "ticket"]) => ok_or(crate::p2p::pair_ticket(&hive.state, true), 503),
        ("GET", ["api", "server", "info"]) => Res::json(&json!({"address":crate::p2p::address(&hive.state),"endpoint_id":crate::p2p::endpoint_id(&hive.state),"os":std::env::consts::OS,"engine":hive.engine_name(),"version":hive.version})),
        ("POST", ["api", "server", "restore"]) => ok_or(crate::migrate::restore(&hive.state, &req.body).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "requests"]) => {
            let text = s(&b["text"]); if text.trim().is_empty() { return Res::err(400, "Say what you want."); }
            let (node, agent, c) = (s(&b["node"]), s(&b["agent"]), &b["context"]);
            let site = crate::db::memory::normalize_host(&if s(&c["site"]).is_empty() { s(&c["url"]) } else { s(&c["site"]) });
            let req_rules = |n: String| ops::rules_for(hive, &[n], &site, &s(&c["app"]), &s(&c["folder"]), &s(&c["project"]));
            if !agent.trim().is_empty() {
                let reply = "Staying in source session; use hand_off with relevant context only if you need Hive's orchestrator or another device.";
                let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external',?)", args!(now(), node.clone(), agent, text, c.clone(), reply));
                return Res::json(&json!({"id":rid,"status":"external","reply":reply,"tasks":[],"rules":req_rules(node)}));
            }
            let rid = hive.owner_request(&node, &text, c);
            if req.q("wait") != "1" { return Res::json(&json!({"id":rid})); }
            hive.wait_until(430_000, || hive.db.get("select * from requests where id=? and status not in ('new','planning')", args!(rid)));
            let r = hive.db.get("select * from requests where id=?", args!(rid)).unwrap_or(json!({}));
            let tasks = hive.db.all("select id,title,quote,status from tasks where request_id=?1 or id in (select task_id from log where request_id=?1 and task_id>0 and who in ('owner','orchestrator'))", args!(rid));
            Res::json(&json!({"id":rid,"status":r["status"],"reply":r["reply"],"tasks":tasks,"rules":req_rules(node)}))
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
            let mut rows = hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id<?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff') and (l.task_id=0 or l.who in ('hive','worker','handoff')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id desc limit 25", args!(req.q("before").parse::<i64>().unwrap_or(i64::MAX), req.q("folder")));
            rows.reverse(); Res::json(&json!(rows))
        }
        ("GET", ["api", "orchestrator"]) => Res::json(&json!(hive.db.all("select l.*, t.title as task_title from log l left join tasks t on t.id=l.task_id where l.id>?1 and (?2='' or l.request_id in (select id from requests where json_extract(context,'$.folder')=?2)) and l.agent_id=0 and l.who not in ('context','check','diff') and (l.task_id=0 or l.who in ('hive','worker','handoff')) and (l.task_id>0 or l.request_id=0 or coalesce((select agent from requests where id=l.request_id),'')='') order by l.id limit 2000", args!(id_q(&req, "after"), req.q("folder"))))),
        ("GET", ["api", "state"]) => {
            let (dash, refs) = (req.q("view") == "dashboard", req.q("include_refs") == "1");
            let etag = format!("\"s-{}-{}-{}\"", hive.state_ver(), usize::from(dash), usize::from(refs));
            if req.headers.get("if-none-match").is_some_and(|inm| {
                inm.split(',').map(|x| x.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*")
            }) {
                return Res::new(304, "application/json", "").header("ETag", &etag);
            }
            let planning_folders = hive.planning_folders();
            let mut tasks = hive.db.all(r#"select t.id,t.request_id,t.project,t.title,t.quote,t.nodes,t.level,
                coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' order by ft.id asc limit 1), (select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), t.title) as session_title,
                case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,
                t.agent_id,coalesce(a.role,'') as agent_role,coalesce(a.kind,'') as agent_kind,coalesce(a.name,'') as agent_name,
                coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model,coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort,
                t.outcome,t.why,t.need,coalesce(t.needs_is_error,0) as needs_is_error,t.at,t.updated,coalesce(t.reviewed_at,0) as reviewed_at,t.every,t.depends_on,t.continue_agent,t.external_ref,t.progress,t.provider,
                coalesce(t.mode,'worker') as mode,case when length(coalesce(t.view_html,''))>0 or t.status='done' then 1 else 0 end as has_view,coalesce(t.view_rev,0) as view_rev,
                coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id,
                case when t.agent_id>0 then (select count(*) from calls where agent_id=t.agent_id) else 0 end as tool_calls,
                case when t.agent_id>0 then (select count(*) from calls where agent_id=t.agent_id and status='failed') else 0 end as tool_errors,
                (select count(*) from log where task_id=t.id and who='check' and lower(text) like 'pass%') as checks_passed,
                (select count(*) from log where task_id=t.id and who='check' and lower(text) not like 'pass%') as checks_failed,
                coalesce((select text from log where task_id=t.id and who='diff' order by id desc limit 1),'') as diff_stat,
                (select text from log where task_id=t.id and who='context' order by id desc limit 1) as context_inject,
                (select max(id) from log where task_id=t.id and agent_id>0 and who in ('agent','done','needs you')) as latest_message,
                substr(l.text,1,240) as last_log, l.who as last_log_who
                from tasks t left join agents a on a.id=t.agent_id
                left join log l on l.id=(select id from log where task_id=t.id and who in ('agent','progress','needs you','done')
                    and text not like '%{"%' order by id desc limit 1)
                where coalesce(t.quote,'')!='Imported session' and t.status!='dropped' and (t.status!='done'
                    or t.id in (select max(id) from tasks where status='done' and coalesce(quote,'')!='Imported session'
                        group by case when agent_id>0 then 'a'||agent_id else 't'||id end order by max(updated) desc, max(id) desc limit 40))
                order by t.id desc"#, &[]);
            let nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
            for task in &mut tasks {
                let st = if s(&task["agent_role"]) == "external" && !s(&task["project"]).trim().is_empty() { s(&task["project"]).trim().to_string() } else { hive_protocol::derive_session_title(&s(&task["session_title"]), &s(&task["project"])) };
                if !st.is_empty() { task["session_title"] = json!(st); }
                for key in ["progress", "last_log", "need", "outcome"] {
                    if let Some(text) = task[key].as_str() {
                        task[key] = json!(ops::summary_text(text));
                    }
                }
                task["device"] = json!(task_device_label(task, &nodes));
                let st = s(&task["status"]);
                let is_err = ops::is_needs_error_row(task);
                task["needs_is_error"] = json!(is_err);
                task["is_system_service"] = json!(s(&task["title"]).starts_with("Index My Life (Incremental"));
                if st == "needs" {
                    task["clarify"] = ops::open_clarify_for(hive, task["id"].as_i64().unwrap_or(0));
                    if !is_err { task["has_view"] = json!(1); }
                }
                task["context_inject"] = task["context_inject"]
                    .as_str()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or(Value::Null);
            }
            Res::json(&json!({
                "version": hive.version, "planning": !planning_folders.is_empty(), "planning_folders": planning_folders, "projects": ops::list_projects(hive), "locks": hive.locks(), "now": now(),
                "always_on_agents": crate::db::manager::always_on_agents(hive), "life_planner": crate::db::life_os::planner_state(hive),
                "developer_mode": hive.db.get("select json_extract(data_json,'$.enabled') as e from objects where kind='hive_config' and scope='developer_mode' order by id desc limit 1", &[]).is_some_and(|r| r["e"] == 1 || r["e"] == true),
                "tasks": tasks,
                "approvals": ops::list_approvals(hive, "pending"),
                "auto_allows": ops::list_objects(hive, "approval_allow", "", "open", "", 40),
                "rules": rules_payload(hive, all_active_rules(hive), "", "", refs),
                "objects": ops::list_objects(hive, "", "", "", "", 60),
                "notes": ops::list_objects(hive, "note", "", "", "", 120),
                "nudges": ops::list_objects(hive, "nudge", "", "open", "", 6),
                "object_kinds": ops::object_kinds_summary(hive),
                "apps": ops::list_apps(hive),
                "agents": hive.db.all("select a.*, t.title from agents a left join tasks t on t.id=a.task_id where (a.kind!='claude' or exists (select 1 from tasks real where real.agent_id=a.id and coalesce(real.quote,'')!='Imported session')) and (a.status in ('working','idle') or exists (select 1 from tasks q where q.agent_id=a.id and q.status='queued')) order by a.id desc", &[]),
                "nodes": nodes,
                "requests": if dash { vec![] } else { hive.db.all("select * from requests order by id desc limit 30", &[]) },
            })).header("ETag", &etag)
        }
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
        ("GET", ["api", "inspect"]) => ok_or(ops::inspect(hive, req.q("kind"), id_q(&req, "id"), req.q("name")), 400),
        ("GET", ["api", "tasks"]) => {
            let nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
            let mut rows = if !req.q("session").is_empty() {
                ops::session_tasks(hive, req.q("session"), req.q("open") == "1")
            } else {
                hive.db.all("select * from tasks where status=? order by updated desc limit 200", args!(if req.q("status").is_empty() { "done" } else { req.q("status") }))
            };
            for r in &mut rows { r["device"] = json!(task_device_label(r, &nodes)); }
            Res::json(&json!(rows))
        }
        ("GET", ["api", "tasks", _]) => {
            let tid = id(2);
            let mut task = hive.db.get("select t.*, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' order by ft.id asc limit 1), (select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(a.thread,'') as agent_thread, coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model, coalesce(nullif(t.effort,''),nullif(a.effort,''),'') as agent_effort, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid));
            let aid = task.as_ref().and_then(|t| t["agent_id"].as_i64()).unwrap_or(0);
            if let Some(ref mut t) = task { let st = if s(&t["agent_role"]) == "external" && !s(&t["project"]).trim().is_empty() { s(&t["project"]).trim().to_string() } else { hive_protocol::derive_session_title(&s(&t["session_title"]), &s(&t["project"])) }; if !st.is_empty() { t["session_title"] = json!(st); } }
            let usage = (aid > 0).then(|| hive.db.usage_for(aid)).flatten();
            let after = id_q(&req, "after");
            let mut log = if req.q("session") == "1" {
                let aname = task.as_ref().map(|t| s(&t["agent_name"])).unwrap_or_default();
                let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
                local_session_transcript(std::path::Path::new(&home), &aname, tid, after).unwrap_or_else(|| {
                    if aid > 0 {
                        hive.db.all("select * from log where id>?2 and (task_id in (select id from tasks where agent_id=?1) or (task_id=0 and request_id in (select request_id from tasks where agent_id=?1 and request_id>0) and who like 'owner%')) and who not in ('orchestrator input','session configuration','tool result','monitor') order by id limit 10000", args!(aid, after))
                    } else {
                        hive.db.all("select * from log where id>?2 and (task_id=?1 or (task_id=0 and request_id>0 and request_id=(select request_id from tasks where id=?1) and who like 'owner%')) and who not in ('orchestrator input','session configuration','tool result','monitor') order by id limit 10000", args!(tid, after))
                    }
                })
            } else {
                hive.db.all("select * from log where id>?2 and (task_id=?1 or (task_id=0 and request_id>0 and request_id=(select request_id from tasks where id=?1) and who like 'owner%')) and who not in ('orchestrator input','session configuration','tool result','monitor') order by id limit 10000", args!(tid, after))
            };
            let nodes = hive.db.all("select id,kind,coalesce(display_name,name) as name,seen,version,coalesce(meta,'{}') as meta from nodes order by seen desc", &[]);
            let subagents = task_subagents(hive, task.as_ref(), &log, &nodes);
            let tail = req.q("tail").parse::<usize>().ok().unwrap_or(if after == 0 && req.q("all") != "1" { 250 } else { usize::MAX });
            if log.len() > tail { log.drain(..log.len() - tail); }
            for row in &mut log { if s(&row["who"]) == "agent" { let t = s(&row["text"]); let (c, _) = crate::hive::split_trailing_end_turn(&t); if c.len() != t.len() { row["text"] = json!(c); } } hive_protocol::compact_log_row(row); }
            Res::json(&json!({"task":task,"usage":usage,"receipt":ops::task_receipt(hive, tid),"subagents":subagents,"log":log}))
        }
        ("GET", ["api", "tasks", _, "subagent", sub_id]) => subagent_history(hive, id(2), sub_id),
        ("POST", ["api", "tasks", _, "config"]) => match hive.update_task_config(id(2), &b) {
            Ok(v) => Res::json(&v),
            Err(e) => Res::err(if e == "No such task." { 404 } else { 400 }, &e),
        },
        ("POST", ["api", "tasks"]) => {
            let req_id = b["request"].as_i64().unwrap_or(0);
            if let Some(items) = b["tasks"].as_array() {
                let mut ids = Vec::new();
                let mut created = Vec::new();
                for item in items {
                    let title = s(&item["title"]).trim().to_string();
                    if title.is_empty() { continue; }
                    let mut m = item.clone();
                    for k in ["project", "mode", "nodes", "level", "provider", "model", "effort", "agent", "replaces", "depends_on"] {
                        if m[k].is_null() && !b[k].is_null() { m[k] = b[k].clone(); }
                    }
                    if m["quote"].is_null() { m["quote"] = json!(title.clone()); }
                    let tid = match hive.try_add_task(req_id, &m) {
                        Ok(id) => id,
                        Err(e) => return Res::err(400, &e),
                    };
                    ids.push(tid);
                    created.push(json!({"id": tid, "title": title}));
                }
                if ids.is_empty() { return Res::err(400, "Give at least one task with a title."); }
                Res::json(&json!({"id": ids[0], "ids": ids, "tasks": created}))
            } else {
                ok_or(hive.try_add_task(req_id, &b).map(|id| json!({"id": id})), 400)
            }
        }
        ("POST", ["api", "tasks", _, "grant"]) => ok_or(ops::grant_nodes(hive, Actor::owner(), id(2), &crate::hive::list(&b["nodes"])).map(|n| json!({"ok":true,"nodes":n})), 400),
        ("POST", ["api", "tasks", _, "message"]) => {
            let txt = if s(&b["mode"]) == "plan" { format!("[PLAN MODE: outline a plan and wait before editing]\n{}", s(&b["text"])) } else { s(&b["text"]) };
            ok_or(hive.message_task(id(2), 0, &txt, "owner").map(|()| json!({"ok":true})), 409)
        }
        ("POST", ["api", "tasks", _, "clarify"]) => ok_or(ops::answer_clarification(hive, id(2), &b), 400),
        ("POST", ["api", "tasks", _, "progress"]) => {
            let tid = id(2);
            let Some(row) = hive.db.get("select agent_id from tasks where id=?", args!(tid)) else { return Res::err(404, "No such task."); };
            let aid = row["agent_id"].as_i64().unwrap_or(0);
            let (who, txt, prog) = (if s(&b["who"]).is_empty() { "agent".into() } else { s(&b["who"]) }, s(&b["text"]), s(&b["progress"]));
            if !txt.trim().is_empty() { hive.log(aid, tid, 0, &who, &txt); }
            let p = if !prog.trim().is_empty() { ops::summary_text(&prog).to_owned() }
                else if matches!(who.as_str(), "command" | "tool-item" | "tool") { String::new() }
                else { hive_protocol::short(ops::summary_text(&txt), 240) };
            if !p.trim().is_empty() { hive.db.run("update tasks set progress=?, updated=? where id=?", args!(p, now(), tid)); }
            else { hive.db.run("update tasks set updated=? where id=?", args!(now(), tid)); }
            if b["resume"] == true { hive.db.run("update tasks set status='working', why=null, need=null, updated=? where id=? and status='needs'", args!(now(), tid)); }
            if aid > 0 { hive.db.run("update agents set status='working', updated=? where id=?", args!(now(), aid)); }
            hive.bump();
            Res::json(&json!({"ok":true}))
        }
        ("POST", ["api", "tasks", _, "end"]) => ok_or(hive.end_task(id(2), &b).map(|()| json!({"ok":true})), 400),
        ("POST", ["api", "tasks", _, "drop"]) => { hive.drop_task(id(2)); Res::json(&json!({"ok":true})) }
        ("POST", ["api", "tasks", _, "pause"]) => ok_or(hive.pause_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "resume"]) => ok_or(hive.resume_task(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "review"]) => { let (tid, v) = (id(2), if b["reviewed"] == false { 0 } else { now() }); hive.db.run("update tasks set reviewed_at=? where id=?", args!(v, tid)); hive.bump(); Res::json(&json!({"ok":true,"reviewed_at":v})) }
        ("POST", ["api", "tasks", _, "start"]) => ok_or(hive.start_now(id(2)).map(|()| json!({"ok":true})), 409),
        ("POST", ["api", "tasks", _, "action"]) => ok_or(hive.view_action(id(2), &b), 409),
        ("GET" | "POST", ["api", "tasks", _, "state"]) => ok_or(ops::task_state(hive, id(2), if m == "GET" { &Value::Null } else { &b }).map(|st| json!({"state":st})), 404),
        ("POST", ["api", "tasks", _, "use_interface"]) => ok_or(ops::use_interface(hive, id(2), &s(&b["slug"]), &b["state"]).map(|m| json!({"ok":true,"message":m})), 400),
        // The agent's own page (plus automatic Session Summary / Decision Panel), locked down to Hive's files, font, and task state.
        ("GET", ["api", "tasks", _, "view"]) => match hive.db.get("select id, title, status, outcome, progress, why, need, coalesce(needs_is_error,0) as needs_is_error, project, agent_id, request_id, at, updated, view_html, view_state, coalesce(view_rev,0) as view_rev from tasks where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() || s(&r["status"]) == "done" || (s(&r["status"]) == "needs" && !ops::is_needs_error_row(&r)) => {
                let (tid, host) = (id(2), req.headers.get("host").map(String::as_str).unwrap_or(""));
                let st = serde_json::from_str::<Value>(&s(&r["view_state"])).unwrap_or(json!({}));
                let raw_html = task_view_with_summary(hive, &r);
                if req.q("raw") == "1" {
                    return Res::json(&json!({"task": tid, "title": s(&r["title"]), "html": raw_html, "state": st, "rev": r["view_rev"].as_i64().unwrap_or(0)}));
                }
                let html = raw_html.replace("/api/files/", &format!("/api/files/{}/", file_key(&hash(&token(&req)))));
                Res::new(200, "text/html; charset=utf-8", with_kit(&html, json!({"task":tid,"state":st})))
                    .header("Content-Security-Policy", &format!("default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src http://127.0.0.1:* http://localhost:*; img-src data: blob: {host}/api/files/; media-src blob: {host}/api/files/; font-src data: {host}/inter.woff2; connect-src {host}/api/tasks/{tid}/action {host}/api/tasks/{tid}/state; form-action 'none'"))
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
        ("GET", ["api", "sessions"]) => Res::json(&json!(ops::list_sessions(hive))),
        ("POST", ["api", "sessions"]) => ok_or(hive.start_direct_session(&b), 400),
        ("GET", ["api", "addons", "marketplace"]) => Res::json(&ops::search_addons(req.q("q"))),
        ("POST", ["api", "addons", "install"]) => ok_or(ops::install_addon(hive, &s(&b["slug"])), 400),
        ("GET", ["api", "voice", "status"]) => Res::json(&ops::voice_status(hive)),
        ("POST", ["api", "voice", "settings"]) => ok_or(ops::save_voice_settings(hive, &b), 400),
        ("POST", ["api", "voice", "install"]) => ok_or(ops::install_vm_parakeet(hive), 500),
        ("POST", ["api", "voice", "transcribe"]) => {
            let data = if req.headers.get("content-type").is_some_and(|v| v.starts_with("application/json")) {
                match hive_protocol::b64::decode(&s(&b["data"])) { Some(d) => d, None => return Res::err(400, "Invalid audio data") }
            } else { req.body.clone() };
            ok_or(ops::transcribe_voice(hive, &data), 503)
        }
        ("GET", ["api", "apps"]) => Res::json(&json!(ops::list_apps(hive))),
        ("POST", ["api", "apps"]) => ok_or(ops::save_app(hive, &b), 400),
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
            Some(r) => Res::new(200, "text/html; charset=utf-8", with_kit(&s(&r["html"]), json!({"app":slug,"state":serde_json::from_str::<Value>(&s(&r["state_json"])).unwrap_or(json!({}))})))
                .header("Content-Security-Policy", "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'self'"),
            None => Res::err(404, "No such app."),
        },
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
        ("POST", ["api", "approvals", aid, "decide"]) => ok_or(ops::decide_approval(hive, aid, &b), 400),
        ("POST", ["api", "rules"]) => ok_or(ops::add_rule_replacing(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0)).map(|rid| { ops::set_rule_meta(hive, rid, &s(&b["check_cmd"]), &b["when"]); crate::db::manager::emit_event(hive, "rule_added", &s(&b["scope"]), rid, &s(&b["text"])); json!({"id":rid,"open_decisions":crate::db::manager::open_decisions(hive, &s(&b["scope"])).len()}) }), 400),
        ("POST", ["api", "rules", "consolidate"]) => Res::json(&crate::db::consolidate_rules(hive, &b)),
        ("GET", ["api", "knowledge", "health"]) => Res::json(&crate::db::manager::health_report(hive)),
        ("GET", ["api", "knowledge", "view"]) => Res::new(200, "text/html; charset=utf-8", with_kit(&crate::db::kb_view::render_html(&crate::db::kb_view::snapshot(hive), req.q("tab")), json!({"home":"/api/knowledge"})))
            .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'"),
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
                hive.log(aid, tid, 0, "influence", &json!({"items": infs, "rule_ids": ids, "memory_ids": mids}).to_string());
                ops::record_rule_acks(hive, &ids, true); if !mids.is_empty() { crate::memory::record_acks(&hive.db, &mids, true); }
            }
            Res::json(&json!({"ok":true,"task_id":tid,"rules":ids.len(),"memories":mids.len()}))
        }
        ("GET", ["api", "telemetry", "usage"]) => Res::json(&ops::telemetry_usage(hive, req.q("kind"), req.q("id").parse::<i64>().unwrap_or(0))),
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
            let html = if tab == "plan" { crate::db::planner_view::render_html(hive) } else { crate::db::life_os::render_workspace_html(&crate::db::life_os::snapshot(hive)) };
            Res::new(200, "text/html; charset=utf-8", with_kit(&html, json!({"home":"/api/life","state":{"tab":tab}})))
                .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'")
        }
        ("POST", ["api", "life", "action"]) => ok_or(crate::db::life_os::handle_action(hive, &b), 400),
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
                    let title = { let t = s(&data["title"]); if t.is_empty() { s(&row["title"]) } else { t } };
                    let notes = { let w = s(&data["why"]); if w.is_empty() { s(&data["suggestion"]) } else { w } };
                    let mut a_args = json!({"action": apple_act, "title": title, "notes": notes});
                    if has_span {
                        a_args["start"] = json!(s(&data["start"]));
                        a_args["end"] = json!(s(&data["end"]));
                        let cal = s(&data["calendar"]);
                        a_args["calendar"] = json!(if cal.is_empty() { "Hive" } else { &cal });
                    } else if !s(&data["due"]).is_empty() {
                        a_args["due"] = json!(s(&data["due"]));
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
        ("GET", ["api", "accounts"]) => {
            let mut v = crate::setup::accounts_status(&hive.state);
            v["efforts"] = json!(hive.all_provider_efforts());
            Res::json(&v)
        }
        ("POST", ["api", "accounts", "default"]) => ok_or(crate::setup::set_default_account(&hive.state, &s(&b["provider"])), 400),
        ("POST", ["api", "accounts", "login"]) => ok_or(crate::setup::start_account_login(&hive.state, &s(&b["provider"])), 400),
        ("POST", ["api", "accounts", "code"]) => ok_or(crate::setup::submit_account_code(&hive.state, &s(&b["provider"]), &s(&b["code"])), 400),
        ("GET", ["api", "credentials"]) => ok_or(crate::cred::list_safe().map(|c| json!({"credentials": c})), 500),
        ("POST", ["api", "credentials"]) => ok_or(crate::cred::add_login(&s(&b["site"]), &s(&b["username"]), &s(&b["password"])).map(|c| json!({"ok": true, "credential": c})), 400),
        ("DELETE", ["api", "credentials"]) => {
            let site = if !req.q("site").is_empty() { req.q("site").to_string() } else { s(&b["site"]) };
            let user = if !req.q("username").is_empty() { req.q("username").to_string() } else { s(&b["username"]) };
            ok_or(crate::cred::remove_login(&site, &user).map(|removed| json!({"ok": true, "removed": removed})), 400)
        }
        ("GET", ["api", "files"]) => Res::json(&json!(hive.db.all("select * from files order by id desc limit 500", &[]))),
        ("POST", ["api", "files"]) => {
            // JSON/base64 also works over the browser extension's string-only P2P transport.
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
            None => Res::err(404, "no such file"),
        },
        ("GET", ["api", "tools"]) => Res::json(&json!([json!({"node":"orchestrator (agent)","tools":crate::tools::orchestrator()}), json!({"node":"worker (cloud)","tools":crate::tools::worker(&["vm".into(),"browser".into(),"hive".into()])})].into_iter().chain(hive.db.all("select id,kind,coalesce(display_name,name) as name,tools from nodes order by kind", &[]).into_iter().map(|n| json!({"node":format!("{} ({})", s(&n["kind"]), s(&n["name"])),"tools":serde_json::from_str::<Value>(&s(&n["tools"])).unwrap_or(json!([]))}))).collect::<Vec<_>>())),
        ("GET", ["api", "vm", "screen"]) => match crate::vm::screen() { Some(png) => Res::new(200, "image/png", png), None => Res::err(404, "VM screen not running.") },
        ("POST", ["api", "node", "hello"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = s(&b["id"]);
            hive.db.run("delete from nodes where kind=? and name=? and id!=? and display_name is null and seen < ?", args!(s(&b["kind"]), s(&b["name"]), nid.clone(), now() - 3_600_000));
            let nmeta = json!({"engine": s(&b["engine"]), "platform": s(&b["platform"]), "locks": b["locks"]});
            hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values(?,?,?,?,?,?,?,?) on conflict(id) do update set kind=excluded.kind,name=excluded.name,notes=excluded.notes,tools=excluded.tools,seen=excluded.seen,version=excluded.version,meta=excluded.meta",
                args!(nid, s(&b["kind"]), s(&b["name"]), s(&b["notes"]), b["tools"].clone(), now(), s(&b["version"]), nmeta.to_string()));
            let (th, label) = (hash(&token(&req)), format!("{}:{}", s(&b["kind"]), s(&b["name"])));
            if hive.db.get("select 1 from tokens where hash=? and node=?", args!(th.clone(), label)).is_some() {
                hive.db.run("update tokens set node_id='' where node_id=? and hash!=?", args!(nid.clone(), th.clone()));
                hive.db.run("update tokens set node_id=? where hash=?", args!(nid, th));
            }
            let (direct_addrs, direct_tls) = crate::p2p::direct_hints();
            let p2p_info = crate::p2p::endpoint_id(&hive.state).map(|id| json!({"id": id, "direct_addrs": direct_addrs, "direct_tls": direct_tls}));
            hive.bump(); Res::json(&json!({"ok":true,"version":hive_protocol::DEVICES,"p2p":p2p_info}))
        }
        ("GET", ["api", "node", "next"]) => {
            if let Some(d) = hive.moved_to.lock().unwrap().clone() { return Res::new(410, "application/json", json!({"error":"This Hive Server has moved.","moved_to":d}).to_string()); }
            let nid = req.q("id").to_string();
            hive.db.run("update nodes set seen=? where id=?", args!(now(), nid));
            let call = hive.wait_until(25_000, || {
                if hive.moved_to.lock().unwrap().is_some() { return Some(json!({"_moved":true})); }
                let c = hive.db.get("select c.id,c.tool,c.args,t.id as task,t.title from calls c left join agents a on a.id=c.agent_id left join tasks t on t.id=a.task_id where c.node=? and c.status='queued' order by c.id limit 1", args!(nid))?;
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
        ("GET", ["api", "inbox"]) => {
            let tid = id_q(&req, "task");
            let aid = if tid > 0 {
                hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0)
            } else {
                ops::resolve_session_agent(hive, req.q("session")).map(|(aid, _)| aid).unwrap_or(0)
            };
            let wait_secs = req.q("wait").parse::<u64>().unwrap_or(0).min(30);
            if aid > 0 && wait_secs == 0 {
                if req.q("idle") == "1" { hive.external_idle(aid); } else { hive.external_check_in(aid); }
            }
            let fetch_unread = || {
                let r = hive.db.all("select id,to_agent as agent_id,to_task as task_id,text,at,seen from messages where to_agent=? and kind='inbox' and seen=0 order by id", args!(aid));
                if r.is_empty() { None } else { Some(r) }
            };
            let rows = if aid > 0 && wait_secs > 0 {
                hive.wait_until(wait_secs * 1000, fetch_unread).unwrap_or_default()
            } else if aid > 0 {
                fetch_unread().unwrap_or_default()
            } else {
                Vec::new()
            };
            for r in &rows {
                if let Some(mid) = r["id"].as_i64() {
                    hive.db.run("update messages set seen=1 where id=?", args!(mid));
                }
            }
            Res::json(&json!({"messages":rows,"tasks":hive.db.all("select id,title,status from tasks where agent_id=? and status in ('working','needs')", args!(aid))}))
        }
        ("GET", ["api", "device", "tools"]) => Res::json(&hive.device_tools()),
        ("POST", ["api", "device", "call"]) => match hive.call_device_tool(&s(&b["tool"]), &b["args"], &s(&b["session"])) {
            Ok((text, images)) => Res::json(&json!({"ok": true, "text": text, "images": images})),
            Err(e) => Res::err(400, &e),
        },
        ("POST", ["api", "reinstall"]) => match ops::reinstall(hive, Actor::owner(), b["pull"].as_bool().unwrap_or(true)) {
            Ok(v) => Res::json(&json!({"ok": true, "text": v.message, "message": v.message, "commit": v.commit, "previous": v.previous, "changes": v.changes})),
            Err(e) => Res::err(500, &e),
        },
        _ => Res::err(404, "no such route"),
    }
}

fn wrap_live_dashboard_url(raw_url: &str, plan_html: &str) -> Result<String, String> {
    let ok = raw_url.starts_with("http://127.0.0.1:") || raw_url.starts_with("http://localhost:");
    if !ok || raw_url.contains('"') || raw_url.contains('<') || raw_url.contains('\'') || raw_url.contains('\n') {
        return Err("Live Workspace url must be a safe localhost URL (http://127.0.0.1:<port> or http://localhost:<port>).".into());
    }
    let has_plan = !plan_html.trim().is_empty();
    let label = raw_url.trim_start_matches("http://");
    let tabs = if has_plan {
        format!("<button class=\"on\" data-t=\"live\">Live App ({label})</button><button data-t=\"plan\">Agent Plan</button>")
    } else {
        format!("<span class=\"lbl\">Live App · {label}</span>")
    };
    let plan_div = if has_plan { format!("<div id=\"lp-plan\" hidden>{plan_html}</div>") } else { String::new() };
    Ok(format!(
        "<style>.lp-bar{{display:flex;align-items:center;gap:8px;padding:8px 12px;border-bottom:1px solid #2d2924;background:#181512;font:500 12.5px/1.3 Inter,-apple-system,sans-serif}}.lp-bar button,.lp-bar a{{cursor:pointer;border:1px solid #2d2924;background:transparent;color:#b5ada2;border-radius:99px;padding:4px 11px;font:inherit;text-decoration:none}}.lp-bar button.on{{background:#2f2a25;color:#f6f1e6;border-color:#48413a}}.lp-bar .lbl{{color:#f6f1e6;font-weight:600}}.lp-bar .end{{margin-left:auto}}#lp-live{{width:100%;height:calc(100vh - 46px);min-height:620px;border:0;background:#14110f;display:block}}</style><div class=\"lp-bar\">{tabs}<a class=\"end\" href=\"{raw_url}\" target=\"_blank\" rel=\"noopener\">Open ↗</a></div><iframe id=\"lp-live\" src=\"{raw_url}\"></iframe>{plan_div}<script>document.querySelectorAll('.lp-bar button[data-t]').forEach(b=>b.onclick=()=>{{document.querySelectorAll('.lp-bar button[data-t]').forEach(x=>x.classList.toggle('on',x===b));const live=b.dataset.t==='live';document.getElementById('lp-live').style.display=live?'block':'none';const p=document.getElementById('lp-plan');if(p)p.hidden=live;}});</script>"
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

fn id_q(req: &Req, k: &str) -> i64 {
    req.q(k).parse().unwrap_or(0)
}
fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}


fn codex_homes(hive: &Hive) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![hive.state.join("codex")];
    for (k, v) in crate::setup::engine_env(&hive.state, "codex") {
        if k == "CODEX_HOME" && !v.is_empty() { dirs.insert(0, std::path::PathBuf::from(v)); }
    }
    if let Ok(home) = std::env::var("HOME") { dirs.push(std::path::PathBuf::from(home).join(".codex")); }
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter().filter(|d| d.is_dir() && seen.insert(d.clone())).collect()
}

fn is_generic_sub_summary(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "" | "completed" | "inprogress" | "in_progress" | "running" | "working" | "done" | "pending" | "closed")
}

fn subagent_tail_activity(path: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 || f.seek(SeekFrom::Start(len.saturating_sub(131_072))).is_err() { return String::new(); }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() { return String::new(); }
    // Return ONLY direct assistant chat text — never raw tool/shell/wait logs.
    for line in String::from_utf8_lossy(&buf).lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let payload = if v["payload"].is_object() { &v["payload"] } else { &v };
        if let Some(t) = payload["type"].as_str() {
            if t == "agent_message" || (t == "message" && s(&payload["role"]) == "assistant") {
                let msg = payload["message"].as_str().map(str::to_string).unwrap_or_else(|| {
                    payload["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" ")
                });
                let clean = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')).unwrap_or("");
                if !clean.is_empty() { return hive_protocol::short(clean, 140); }
            }
        }
        if v["type"] == "assistant" {
            for b in v["message"]["content"].as_array().into_iter().flatten().rev() {
                if b["type"] == "text" {
                    let clean = s(&b["text"]).lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
                    if !clean.is_empty() { return hive_protocol::short(&clean, 140); }
                }
            }
        }
    }
    String::new()
}

pub(crate) fn codex_subagents_in(codex_dir: &std::path::Path, parent: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut dbs: Vec<_> = std::fs::read_dir(codex_dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("state_") && n.ends_with(".sqlite"))).collect();
    dbs.sort();
    let Some(conn) = dbs.pop().and_then(|p| rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()) else { return vec![] };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(400));
    let Ok(mut stmt) = conn.prepare("WITH RECURSIVE sub(cid,d) AS (SELECT child_thread_id,1 FROM thread_spawn_edges WHERE parent_thread_id=?1 UNION SELECT e.child_thread_id,s.d+1 FROM thread_spawn_edges e JOIN sub s ON e.parent_thread_id=s.cid WHERE s.d<4) SELECT t.id,coalesce(t.agent_nickname,''),coalesce(t.agent_role,''),coalesce(t.title,''),coalesce(t.first_user_message,''),coalesce(t.preview,''),coalesce(t.model,''),coalesce(t.reasoning_effort,''),coalesce(t.updated_at_ms,t.updated_at*1000,0),coalesce(t.rollout_path,''),coalesce((SELECT status FROM thread_spawn_edges WHERE child_thread_id=t.id LIMIT 1),'') FROM threads t WHERE t.id IN (SELECT cid FROM sub) OR (t.id!=?1 AND instr(coalesce(t.source,''),?1)>0) ORDER BY coalesce(t.updated_at_ms,t.updated_at*1000,0) DESC LIMIT 32") else { return vec![] };
    let Ok(rows) = stmt.query_map([parent], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,i64>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?))) else { return vec![] };
    rows.flatten().map(|(id, nick, role, title, first, prev, model, eff, updated, rp, edge)| {
        let role_clean = if matches!(role.trim(), "" | "default") { "" } else { role.trim() };
        let name = if !nick.is_empty() && !role_clean.is_empty() { format!("{nick} · {role_clean}") } else if !nick.is_empty() { nick } else if !title.is_empty() { hive_protocol::short(&title, 72) } else if !first.is_empty() && !first.starts_with("You are a Hive worker") { hive_protocol::short(first.lines().next().unwrap_or(&first), 72) } else { format!("Subagent {}", hive_protocol::short(&id, 10)) };
        let st = if !working || edge == "closed" || now() - updated >= 180_000 { "done" } else { "working" };
        let path = std::path::PathBuf::from(&rp);
        let live = if path.is_file() { subagent_tail_activity(&path) } else { String::new() };
        let sum = if !live.is_empty() { live.clone() } else if !is_generic_sub_summary(&prev) { hive_protocol::short(prev.trim(), 200) } else if !title.is_empty() && !title.starts_with("You are a Hive worker") { hive_protocol::short(title.trim(), 160) } else { String::new() };
        let prompt_clean = if first.trim().starts_with("You are a Hive worker") { String::new() } else { hive_protocol::short(first.trim(), 240) };
        (json!({"id":id,"kind":"inner","task_id":0,"name":name,"status":st,"model":model,"effort":eff,"has_history":!rp.is_empty() && path.is_file(),"prompt":prompt_clean,"summary":sum,"activity":live,"device":device,"updated":updated}), path)
    }).collect()
}

fn claude_subagents_in(home: &std::path::Path, sid: &str, device: &str, working: bool) -> Vec<(Value, std::path::PathBuf)> {
    let mut out = vec![];
    for proj in std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten() {
        for ent in std::fs::read_dir(proj.path().join(sid).join("subagents")).into_iter().flatten().flatten() {
            let p = ent.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()).filter(|_| p.extension().and_then(|e| e.to_str()) == Some("jsonl")) else { continue };
            let updated = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = subagent_tail_activity(&p);
            out.push((json!({"id":stem,"kind":"inner","task_id":0,"name":stem,"status":if working && now()-updated<120_000 {"working"} else {"done"},"model":"","effort":"","has_history":true,"prompt":"","summary":live,"activity":live,"device":device,"updated":updated}), p));
        }
    }
    out
}

fn task_subagents(hive: &Hive, task: Option<&Value>, log: &[Value], nodes: &[Value]) -> Vec<Value> {
    let (tid, device) = (task.and_then(|t| t["id"].as_i64()).unwrap_or(0), task.map(|t| task_device_label(t, nodes)).unwrap_or_default());
    let (mut list, mut idx): (Vec<Value>, std::collections::HashMap<String, usize>) = (vec![], Default::default());
    let mut upsert = |e: Value| {
        let k = s(&e["id"]); if k.is_empty() { return; }
        if let Some(&i) = idx.get(&k) {
            let new_name = s(&e["name"]);
            let cur_name = s(&list[i]["name"]);
            if !new_name.is_empty() && !new_name.starts_with("Subagent ") && (cur_name.is_empty() || cur_name.starts_with("Subagent ")) {
                list[i]["name"] = json!(new_name);
            }
            for f in ["status","model","effort"] { if !s(&e[f]).is_empty() { list[i][f] = e[f].clone(); } }
            let new_act = s(&e["activity"]);
            if !is_generic_sub_summary(&new_act) { list[i]["activity"] = json!(new_act); }
            let new_sum = s(&e["summary"]);
            if !is_generic_sub_summary(&new_sum) { list[i]["summary"] = json!(new_sum); }
            else if is_generic_sub_summary(&s(&list[i]["summary"])) && !is_generic_sub_summary(&s(&list[i]["activity"])) {
                list[i]["summary"] = list[i]["activity"].clone();
            }
            if !s(&e["prompt"]).is_empty() && s(&list[i]["prompt"]).is_empty() { list[i]["prompt"] = e["prompt"].clone(); }
            if e["has_history"] == true { list[i]["has_history"] = json!(true); }
            if e["updated"].as_i64().unwrap_or(0) > list[i]["updated"].as_i64().unwrap_or(0) { list[i]["updated"] = e["updated"].clone(); }
        } else { idx.insert(k, list.len()); list.push(e); }
    };
    for r in log.iter().filter(|r| s(&r["who"]) == "subagent") {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let k = if s(&v["id"]).is_empty() { format!("s-{}", r["id"]) } else { s(&v["id"]) };
        let sum = s(&v["summary"]);
        let clean_sum = if is_generic_sub_summary(&sum) { String::new() } else { sum };
        upsert(json!({"id":k,"kind":"inner","task_id":0,"name":if s(&v["name"]).is_empty() {"Subagent".into()} else {s(&v["name"])},"status":if s(&v["status"]).is_empty() {"working".into()} else {s(&v["status"])},"model":s(&v["model"]),"effort":s(&v["effort"]),"has_history":true,"prompt":s(&v["prompt"]),"summary":clean_sum,"activity":clean_sum,"device":device,"updated":r["at"].as_i64().unwrap_or(0)}));
    }
    if let Some(t) = task {
        let (thread, kind, working) = (s(&t["agent_thread"]), s(&t["agent_kind"]), s(&t["status"]) == "working");
        if !thread.is_empty() {
            if kind == "codex" || s(&t["provider"]) == "codex" { for d in codex_homes(hive) { for (sub, _) in codex_subagents_in(&d, &thread, &device, working) { upsert(sub); } } }
            else if kind == "claude" { if let Ok(h) = std::env::var("HOME") { for (sub, _) in claude_subagents_in(std::path::Path::new(&h), &thread, &device, working) { upsert(sub); } } }
        }
        let aname = s(&t["agent_name"]);
        for ch in hive.db.all("select t.id,t.title,t.quote,t.nodes,t.project,coalesce(t.mode,'worker') as mode,case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,t.progress,t.outcome,t.updated,t.request_id,coalesce(a.role,'') as agent_role,coalesce(a.name,'') as agent_name,coalesce(nullif(a.model,''),nullif(t.model,''),'') as model,coalesce(nullif(a.effort,''),nullif(t.effort,''),'') as effort from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id!=?1 and t.status!='dropped' and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1 or (?2!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=?2)) order by t.updated desc limit 20", args!(tid, aname)) {
            let cid = ch["id"].as_i64().unwrap_or(0);
            let sr = hive.db.get("select text from log where task_id=? and who in ('agent','done','needs you') and text not like '%{\"%' order by id desc limit 1", args!(cid)).map(|r| s(&r["text"])).filter(|x| !x.trim().is_empty()).unwrap_or_else(|| s(&ch["outcome"]));
            upsert(json!({"id":format!("task-{cid}"),"kind":"child_task","task_id":cid,"name":s(&ch["title"]),"status":s(&ch["status"]),"model":s(&ch["model"]),"effort":s(&ch["effort"]),"has_history":true,"prompt":hive_protocol::short(&s(&ch["quote"]),240),"summary":ops::summary_text(&sr),"activity":ops::summary_text(&sr),"device":task_device_label(&ch,nodes),"updated":ch["updated"].as_i64().unwrap_or(0)}));
        }
    }
    list.sort_by(|a, b| b["updated"].as_i64().unwrap_or(0).cmp(&a["updated"].as_i64().unwrap_or(0)));
    list
}

fn subagent_history(hive: &Hive, tid: i64, sub_id: &str) -> Res {
    if sub_id.is_empty() || sub_id.contains(['/', '\\']) || sub_id.contains("..") { return Res::err(400, "Invalid subagent ID."); }
    let Some(task) = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    if let Some(cid) = sub_id.strip_prefix("task-").and_then(|n| n.parse::<i64>().ok()) {
        let mut rows = hive.db.all("select * from log where task_id=? and who not in ('orchestrator input','session configuration','tool result','monitor') order by id limit 4000", args!(cid));
        for r in &mut rows { hive_protocol::compact_log_row(r); }
        return Res::json(&json!({"id":sub_id,"task_id":cid,"log":rows}));
    }
    let (thread, working) = (s(&task["agent_thread"]), s(&task["status"]) == "working");
    if !thread.is_empty() {
        for d in codex_homes(hive) {
            for (sub, rp) in codex_subagents_in(&d, &thread, "", working) {
                if s(&sub["id"]) == sub_id && rp.is_file() {
                    let mut rows = hive_protocol::parse_transcript_file("codex", &rp, tid, 0);
                    for r in &mut rows { hive_protocol::compact_log_row(r); }
                    return Res::json(&json!({"id":sub_id,"subagent":sub,"log":rows}));
                }
            }
        }
        if let Ok(h) = std::env::var("HOME") {
            for (sub, rp) in claude_subagents_in(std::path::Path::new(&h), &thread, "", working) {
                if s(&sub["id"]) == sub_id && rp.is_file() {
                    let mut rows = hive_protocol::parse_transcript_file("claude", &rp, tid, 0);
                    for r in &mut rows { hive_protocol::compact_log_row(r); }
                    return Res::json(&json!({"id":sub_id,"subagent":sub,"log":rows}));
                }
            }
        }
    }
    let mut rows = vec![];
    for r in hive.db.all("select * from log where task_id=? and who='subagent' order by id limit 500", args!(tid)) {
        if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
            if s(&v["id"]) == sub_id || format!("s-{}", r["id"]) == sub_id {
                if !s(&v["prompt"]).is_empty() && rows.is_empty() { rows.push(json!({"id":rows.len()+1,"who":"owner","text":s(&v["prompt"])})); }
                if !s(&v["summary"]).is_empty() { rows.push(json!({"id":rows.len()+1,"who":"agent","text":s(&v["summary"])})); }
            }
        }
    }
    Res::json(&json!({"id":sub_id,"log":rows}))
}

fn esc_html(raw: &str) -> String { raw.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

fn render_decision_view(tid: i64, title: &str, why: &str, need: &str, clarify: &Value, has_custom: bool) -> String {
    let opts = clarify["options"].as_array().cloned().unwrap_or_default();
    let prompt = { let n = need.trim(); if !n.is_empty() { n } else { why.trim() } };
    let init = serde_json::to_string(&json!({"tid":tid,"title":title,"prompt":prompt,"options":opts,"has_custom":has_custom})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<section id="hive-decision" style="margin:0 0 14px;padding:16px 18px;border-radius:14px;background:var(--surface,#191714);border:1px solid rgb(235 184 82 / .38)"><div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Choose an option</span><strong style="font-size:14.5px;flex:1" id="hd-q"></strong>{toggle}</div><div id="hd-viz" style="margin:0 0 12px"></div><div id="hd-opts" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:10px"></div><div style="display:flex;gap:8px;margin-top:12px;align-items:center;flex-wrap:wrap"><input id="hd-note" type="text" placeholder="Optional details or custom answer…" style="flex:1;min-width:200px"><button type="button" class="primary" id="hd-go">Choose &amp; continue</button></div><div id="hd-msg" style="margin-top:8px;font-size:12.5px;color:var(--good);display:none"></div></section>
<script>(()=>{{const D={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),qEl=document.getElementById('hd-q'),vEl=document.getElementById('hd-viz'),oEl=document.getElementById('hd-opts'),nEl=document.getElementById('hd-note'),gEl=document.getElementById('hd-go'),mEl=document.getElementById('hd-msg');
let sel=Math.max(0,D.options.findIndex(o=>o.recommended));
qEl.textContent=D.prompt||D.title||'Choose how to proceed';
if(!D.has_custom&&D.options.length>=2&&window.hive?.viz?.graph){{
  const nodes=[{{id:'ask',label:'Your decision',sub:`${{D.options.length}} paths`,status:'warn'}},...D.options.map((o,i)=>({{id:'o'+i,label:o.label,sub:o.recommended?'Recommended':(o.detail||'Option '+(i+1)),status:o.recommended?'ok':'open'}}))];
  const edges=D.options.map((_,i)=>['ask','o'+i,'']);
  window.hive.viz.graph(vEl,{{nodes,edges,selected:'o'+sel,onSelect:n=>{{const m=/^o(\d+)$/.exec(n.id);if(m){{sel=+m[1];paint();}}}}}});
}}else{{vEl.style.display='none';}}
function paint(){{
  if(!D.options.length){{oEl.style.display='none';gEl.textContent='Send reply';return;}}
  oEl.innerHTML=D.options.map((o,i)=>`<button type="button" class="hive-cell" data-i="${{i}}" aria-selected="${{i===sel?'true':'false'}}" style="display:flex;flex-direction:column;gap:5px;padding:12px 13px;align-items:flex-start;white-space:normal;min-height:auto"><div style="display:flex;align-items:center;gap:6px;width:100%"><strong style="font-size:13.5px;color:var(--fg);text-align:left;flex:1">${{E(o.label)}}</strong>${{o.recommended?'<span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Recommended</span>':''}}</div>${{o.detail?`<span style="font-size:12.5px;color:var(--muted);text-align:left;line-height:1.45">${{E(o.detail)}}</span>`:''}}</button>`).join('');
}}
oEl.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;sel=+b.dataset.i;paint();}};
gEl.onclick=()=>{{
  const o=D.options[sel],note=nEl.value.trim(),choice=o?o.label:note;
  if(!choice){{nEl.focus();return;}}
  gEl.disabled=true;mEl.style.display='block';mEl.textContent='Choice sent — resuming agent…';
  window.hive?.action?.({{kind:'clarify',direct:true,option_index:o?sel:null,choice,detail:o?.detail||'',note}});
}};
const tg=document.getElementById('hd-tg');
if(tg)tg.onclick=()=>{{const body=[vEl,oEl,nEl.parentElement];const hide=tg.dataset.c!=='1';tg.dataset.c=hide?'1':'0';tg.textContent=hide?'Show choices':'Hide';body.forEach(x=>x&&(x.style.display=hide?'none':''));if(!hide&&(D.has_custom||D.options.length<2))vEl.style.display='none';}};
paint();}})();</script>"#,
        toggle = if has_custom { r#"<button type="button" id="hd-tg" style="min-height:26px;padding:0 10px;font-size:12px">Hide</button>"# } else { "" }
    )
}

fn task_view_with_summary(hive: &Hive, r: &Value) -> String {
    let (tid, aid, status) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["status"]));
    let mut custom = s(&r["view_html"]);
    if aid > 0 {
        let cur_upd = r["updated"].as_i64().unwrap_or(0);
        if let Some(fresher) = hive.db.get("select id, view_html, updated from tasks where agent_id=? and length(trim(coalesce(view_html,'')))>0 and status!='dropped' order by updated desc, id desc limit 1", args!(aid)) {
            if custom.trim().is_empty() || fresher["updated"].as_i64().unwrap_or(0) > cur_upd {
                custom = s(&fresher["view_html"]);
            }
        }
    }
    if status == "needs" {
        let (why, need) = (s(&r["why"]), s(&r["need"]));
        if ops::is_needs_error_row(r) { return custom; }
        let vst: Value = serde_json::from_str(&s(&r["view_state"])).unwrap_or(Value::Null);
        if vst["has_clarify"] == true { return custom; }
        let clarify = ops::open_clarify_for(hive, tid);
        let panel = render_decision_view(tid, &s(&r["title"]), &why, &need, &clarify, !custom.trim().is_empty());
        return if custom.trim().is_empty() { panel } else { format!("{panel}\n{custom}") };
    }
    if status != "done" { return custom; }
    let outcome = { let o = s(&r["outcome"]); if !o.trim().is_empty() { o } else { s(&r["progress"]) } };
    let siblings = if aid > 0 {
        hive.db.all("select id,title,status,outcome from tasks where agent_id=? and coalesce(quote,'')!='Imported session' and status!='dropped' order by id desc limit 24", args!(aid))
    } else { vec![r.clone()] };
    let diff = hive.db.get("select text from log where task_id=? and who='diff' order by id desc limit 1", args!(tid)).map(|x| s(&x["text"])).unwrap_or_default();
    let checks = hive.db.get("select count(*) as n from log where task_id=? and who='check' and lower(text) like 'pass%'", args!(tid)).and_then(|x| x["n"].as_i64()).unwrap_or(0);
    let steps = hive.db.get("select count(*) as n from log where task_id=? and who in ('tool','command','files','subagent')", args!(tid)).and_then(|x| x["n"].as_i64()).unwrap_or(0);
    let done_cnt = siblings.iter().filter(|x| s(&x["status"]) == "done").count().max(1);
    if !custom.trim().is_empty() {
        if outcome.trim().is_empty() { return custom; }
        let meta = [if done_cnt > 1 { format!("{done_cnt} deliverables") } else { String::new() }, diff, if checks > 0 { format!("{checks} checks passed") } else { String::new() }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        let banner = format!(
            r#"<details style="margin:0 0 12px;padding:10px 14px;border-radius:12px;background:var(--surface,#1c1815);border:1px solid var(--line,rgba(255,244,224,.12))"><summary style="cursor:pointer;display:flex;align-items:center;gap:8px;list-style:none"><b style="color:var(--good,#4ec985);font-size:12px">Session Complete</b><span style="color:var(--fg);font-size:13px;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">{short_out}</span>{meta_tag}</summary><p style="margin:8px 0 0;font-size:13px;line-height:1.5;color:var(--muted);white-space:pre-wrap">{full_out}</p></details>"#,
            short_out = esc_html(&hive_protocol::short(outcome.trim(), 140)),
            meta_tag = if meta.is_empty() { String::new() } else { format!(r#"<small style="color:var(--muted);white-space:nowrap">{}</small>"#, esc_html(&meta)) },
            full_out = esc_html(outcome.trim())
        );
        return format!("{banner}\n{custom}");
    }
    let files: Vec<String> = hive.db.all("select distinct text from log where task_id=? and who='files' order by id desc limit 24", args!(tid)).into_iter().map(|x| s(&x["text"])).collect();
    let items: Vec<Value> = siblings.iter().map(|x| json!({"id":x["id"],"title":s(&x["title"]),"status":s(&x["status"]),"outcome":s(&x["outcome"])})).collect();
    let init = serde_json::to_string(&json!({"items":items,"files":files,"outcome":outcome})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b style="color:var(--good)">Done</b><small>Session status</small></div><div class="hive-kpi"><b>{done_cnt}</b><small>Deliverables</small></div><div class="hive-kpi"><b>{steps}</b><small>Actions logged</small></div><div class="hive-kpi"><b>{diff_lbl}</b><small>{checks} checks passed</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><strong style="display:block;margin-bottom:8px">Completed in this session</strong><div id="ss-list" class="hive-matrix"></div>{files_html}</div><div class="hive-inspector" id="ss-det"><strong>{title}</strong><p style="font-size:13px;line-height:1.55;color:var(--muted);margin-top:8px;white-space:pre-wrap">{out}</p></div></div>
<script>const S={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),L=document.getElementById('ss-list'),D=document.getElementById('ss-det');
L.innerHTML=S.items.map((x,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(x.title)}}</span><small style="color:var(--good)">${{E(x.status)}}</small></button>`).join('');
L.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const x=S.items[+b.dataset.i];D.innerHTML=`<strong>${{E(x.title)}}</strong><p style="font-size:13px;line-height:1.55;color:var(--muted);margin-top:8px;white-space:pre-wrap">${{E(x.outcome||'Completed.')}}</p>`;}};</script>"#,
        diff_lbl = esc_html(if diff.is_empty() { "Summary" } else { &diff }),
        files_html = if files.is_empty() { String::new() } else { format!(r#"<strong style="display:block;margin:14px 0 6px">Files touched</strong><div style="font-size:12px;color:var(--muted);line-height:1.6">{}</div>"#, files.iter().map(|f| esc_html(f)).collect::<Vec<_>>().join("<br>")) },
        title = esc_html(&s(&r["title"])),
        out = esc_html(if outcome.trim().is_empty() { "Completed." } else { outcome.trim() })
    )
}

pub(crate) use hive_protocol::local_session_transcript;

#[cfg(test)]
mod tests;
