//! Loopback Streamable HTTP MCP daemon (`127.0.0.1:8793/mcp`), panel routes, and favicon serving.
use super::{call, handle, mcp_tasks_html, Hive, Session, CODEX_PANEL_HTML, HIVE_ICON_PNG, HTTP_MCP_ADDR};
use serde_json::{json, Value};
use std::io::Write;

/// Always-on local Streamable HTTP MCP endpoint (`127.0.0.1:8793/mcp`) + `/favicon.ico` for loopback hosts.
pub fn start_http_daemon() {
    let Ok(listener) = std::net::TcpListener::bind(HTTP_MCP_ADDR) else { return };
    std::thread::spawn(move || {
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
        for stream in listener.incoming().flatten() { std::thread::spawn(move || handle_http_conn(stream, &hive)); }
    });
}

static HTTP_SESSIONS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Session>>> = std::sync::OnceLock::new();
static HTTP_LAST_CLIENT: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();

fn http_sessions() -> &'static std::sync::Mutex<std::collections::HashMap<String, Session>> { HTTP_SESSIONS.get_or_init(Default::default) }
fn http_last_client() -> &'static std::sync::Mutex<String> { HTTP_LAST_CLIENT.get_or_init(Default::default) }

pub(super) fn handle_http_conn(mut stream: std::net::TcpStream, hive: Hive) {
    use std::io::Read;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(15)));
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 4096]);
    let head_end = loop {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 { return; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i; }
        if buf.len() > 64 * 1024 { return; }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut rp = lines.next().unwrap_or("").split_whitespace();
    let (method, path) = (rp.next().unwrap_or(""), rp.next().unwrap_or("").split('?').next().unwrap_or(""));
    let (mut clen, mut host_ok, mut origin_ok, mut req_sid) = (0usize, false, true, String::new());
    let local = |addr: &str| addr.split_once(':').map_or(matches!(addr, "127.0.0.1" | "localhost"),
        |(host, port)| matches!(host, "127.0.0.1" | "localhost") && port.parse::<u16>().is_ok());
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (kl, vl) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            if kl == "content-length" { clen = vl.parse().unwrap_or(0).min(2 * 1024 * 1024); }
            else if kl == "host" { host_ok = local(&vl); }
            else if kl == "origin" && !vl.is_empty() { origin_ok = vl.strip_prefix("http://").is_some_and(local); }
            else if kl == "mcp-session-id" { req_sid = v.trim().to_string(); }
        }
    }
    let write_res = |s: &mut std::net::TcpStream, st: &str, ct: &str, extra: &str, body: &[u8]| {
        let hdr = format!("HTTP/1.1 {st}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{extra}\r\n", body.len());
        let _ = s.write_all(hdr.as_bytes()).and_then(|_| s.write_all(body)).and_then(|_| s.flush());
    };
    if !host_ok { write_res(&mut stream, "403 Forbidden", "text/plain", "", b"loopback only"); return; }
    match (method, path) {
        ("GET", "/favicon.ico" | "/icon.png") => { write_res(&mut stream, "200 OK", "image/png", "Access-Control-Allow-Origin: *\r\n", HIVE_ICON_PNG); return; }
        ("GET", "/favicon.svg") => { write_res(&mut stream, "200 OK", "image/svg+xml", "Access-Control-Allow-Origin: *\r\n", hive_protocol::HIVE_SVG); return; }
        ("HEAD", "/favicon.ico" | "/icon.png" | "/favicon.svg") => {
            let (ct, len) = if path == "/favicon.svg" { ("image/svg+xml", hive_protocol::HIVE_SVG.len()) } else { ("image/png", HIVE_ICON_PNG.len()) };
            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {len}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n");
            let _ = stream.write_all(hdr.as_bytes()).and_then(|_| stream.flush());
            return;
        }
        _ => {}
    }
    if !origin_ok { write_res(&mut stream, "403 Forbidden", "text/plain", "", b"loopback only"); return; }
    match (method, path) {
        ("GET", "/panel") => write_res(&mut stream, "200 OK", "text/html; charset=utf-8",
            "Content-Security-Policy: default-src 'none'; frame-ancestors 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-src 'self'; connect-src 'self'; img-src 'self'\r\nReferrer-Policy: no-referrer\r\n",
            CODEX_PANEL_HTML),
        ("GET", "/panel/app") => write_res(&mut stream, "200 OK", "text/html; charset=utf-8",
            "Content-Security-Policy: sandbox allow-scripts; default-src 'none'; frame-ancestors 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; form-action 'none'\r\n",
            mcp_tasks_html().as_bytes()),
        ("GET", "/health") => write_res(&mut stream, "200 OK", "application/json", "", br#"{"ok":true,"transport":"streamable-http"}"#),
        ("OPTIONS", _) => write_res(&mut stream, "204 No Content", "text/plain", "", b""),
        ("DELETE", "/mcp") => {
            if !req_sid.is_empty() { http_sessions().lock().unwrap().remove(&req_sid); }
            write_res(&mut stream, "200 OK", "application/json", "", br#"{"ok":true}"#);
        }
        ("GET", "/mcp") => write_res(&mut stream, "405 Method Not Allowed", "text/plain", "", b"POST /mcp"),
        ("POST", "/mcp") => {
            let mut body = buf[head_end + 4..].to_vec();
            while body.len() < clen {
                let Ok(n) = stream.read(&mut tmp) else { break };
                if n == 0 { break; }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(clen);
            let mut me = if !req_sid.is_empty() {
                http_sessions().lock().unwrap().get(&req_sid).cloned().or_else(|| {
                    let last = http_last_client().lock().unwrap().clone();
                    let client = if !last.is_empty() { last } else if req_sid.starts_with("hs-") { "antigravity".into() } else { String::new() };
                    (!client.is_empty()).then(|| Session::new(&client, String::new()))
                })
            } else {
                let last = http_last_client().lock().unwrap().clone();
                Some(Session { name: format!("{}:http-nosid", if !last.is_empty() { last.to_ascii_lowercase() } else { "antigravity".into() }), folder: String::new(), pinned: false })
            };
            let mut extra_hdr = String::new();
            let reply = match serde_json::from_slice::<Value>(&body) {
                Ok(m) => {
                    if m["method"] == "initialize" {
                        if let Some(cn) = m["params"]["clientInfo"]["name"].as_str().filter(|s| !s.is_empty()) {
                            *http_last_client().lock().unwrap() = cn.to_string();
                        }
                        me = None;
                    }
                    let out = handle(&m, &mut me, "", hive);
                    if let Some(sess) = me {
                        if m["method"] == "initialize" {
                            let sid = format!("hs-{}-{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
                            let mut map = http_sessions().lock().unwrap();
                            if map.len() >= 64 { map.clear(); }
                            map.insert(sid.clone(), sess);
                            extra_hdr = format!("Mcp-Session-Id: {sid}\r\n");
                        } else if !req_sid.is_empty() {
                            http_sessions().lock().unwrap().insert(req_sid.clone(), sess);
                        }
                    }
                    out
                }
                Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}})),
            };
            match reply {
                Some(r) => write_res(&mut stream, "200 OK", "application/json", &extra_hdr, r.to_string().as_bytes()),
                None => write_res(&mut stream, "202 Accepted", "text/plain", &extra_hdr, b""),
            }
        }
        _ => write_res(&mut stream, "404 Not Found", "text/plain", "", b"not found"),
    }
}
