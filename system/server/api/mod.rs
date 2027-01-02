//! Hive's HTTP API: dashboard, nodes, extension, Claude Code MCP, workspace IDE, and user sites.
use crate::{
    hive::Hive,
    http::{Req, Res},
};
use serde_json::json;
use std::sync::Arc;

pub use crate::tools;
mod assets;
mod auth;
mod devices;
mod done_tasks;
mod file_preview;
mod inspector;
mod project_browser;
mod routes;
pub mod search;
pub(crate) mod session_sync;
mod state;
mod timeline;

pub(crate) use crate::domain::is_external_session_row;
pub(crate) use crate::hive::quotas::provider_quotas;
pub use crate::util::{hash, random};
pub(crate) use devices::task_device_label;
pub(crate) use hive_protocol::local_session_transcript;

use auth::{
    authed, hydrated_nodes, new_token, ok_or, owners, phone_pairing, phone_token_matches, phones,
    s, safe_origin_and_host, session_cookie, valid, with_token_cache,
};
use routes::rules::{all_active_rules, rules_payload};
#[cfg(test)]
use auth::file_key;
#[cfg(test)]
use crate::{args, db::now, ops::{self, Actor}};
#[cfg(test)]
use routes::settings::with_account_defaults;
#[cfg(test)]
use routes::task_logs::fetch_task_log_window;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use state::{subagent_history, subagent_tail_activity};

static PHONE_HOOK_HIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn ensure_phone_hook(hive: &Arc<Hive>) {
    let ptr = Arc::as_ptr(hive) as usize;
    if PHONE_HOOK_HIVE.load(std::sync::atomic::Ordering::Acquire) == ptr { return; }
    let weak = Arc::downgrade(hive);
    hive_protocol::phone::set_on_change(Arc::new(move || { if let Some(h) = weak.upgrade() { h.bump(); } }));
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
    // Strictly scoped public download for the signed Hive.pkg installer (Apple MDM InstallEnterpriseApplication).
    // Never exempts sibling /api/autopilot/* or /api/* routes, trailing slashes, or traversal variants.
    if req.path == crate::mdm::PUBLIC_HIVE_PKG_PATH && matches!(req.method.as_str(), "GET" | "HEAD") {
        if req.headers.get("host").is_some_and(|h| h.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';')) {
            return Res::err(400, "Malformed host header.");
        }
        return crate::mdm::handle_public_pkg(&hive.db, &req);
    }
    // Device-facing Apple MDM/DDM, North Pole Santa Sync, and CRX3 extension endpoints accept
    // requests addressed to the owner's self-hosted hostname while blocking malformed Host headers.
    if matches!(parts.first().copied(), Some("mdm" | "santa" | "ext")) {
        if req.headers.get("host").is_some_and(|h| h.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';')) {
            return Res::err(400, "Malformed host header.");
        }
        if let Some(res) = crate::mdm::handle_public(&hive.db, &hive.state, hive.repo.as_deref(), &req, &parts) {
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
            let accept = hive_protocol::phone::accept(req.headers.get("sec-websocket-key").map(String::as_str).unwrap_or(""));
            let mut res = Res::new(101, "", "")
                .header("Upgrade", "websocket")
                .header("Connection", "Upgrade")
                .header("Sec-WebSocket-Accept", &accept);
            let (ver, bld) = (
                req.headers.get("x-hive-version").cloned().unwrap_or_default(),
                req.headers.get("x-hive-build").and_then(|v| v.parse().ok()).unwrap_or(0),
            );
            let (ver_edge, bld_edge) = (ver.clone(), bld);
            res.upgrade = Some(Box::new(move |conn| hive_protocol::phone::device(conn, ver, bld)));
            res.ws_upgrade = Some(Box::new(move |bridge| hive_protocol::phone::device_bridge(bridge, ver_edge, bld_edge)));
            return res;
        }
        ("POST", ["phone", "bootstrap", dev]) => {
            return if !(phones(hive, &req) || authed(hive, &req)) {
                Res::err(401, "Invalid iPhone key.")
            } else {
                match hive_protocol::phone::bootstrap::save(&hive.state, dev, &req.body) {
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
    let b = req.json();
    if let Some(res) = routes::dispatch(hive, &req, &parts, &b) {
        return res;
    }
    if let Some(res) = crate::edge::handle_api(hive, &req, &parts, &b) {
        return res;
    }
    let mdm_ctx = crate::mdm::MdmCtx {
        db: &hive.db,
        state: &hive.state,
        repo: hive.repo.as_deref(),
        local: &hive.local,
        version: &hive.version,
        call_node: &|n, t, a, aid, secs| hive.call_node(n, t, a, aid, secs),
    };
    if let Some(res) = crate::mdm::handle_admin(&mdm_ctx, &req, &parts, &b) {
        return res;
    }
    Res::err(404, "no such route")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
