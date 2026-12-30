//! Loopback browser extension pairing bridge (`127.0.0.1:8790`) when connected to a remote Cloud VM.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub const ADDR: &str = "127.0.0.1:8790";

pub fn is_remote(s: &str) -> bool {
    let l = s.trim().trim_end_matches('/').to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://")) && !matches!(l.as_str(), "http://127.0.0.1:8790" | "http://localhost:8790")
}

fn ext_origin(o: &str) -> bool {
    let l = o.trim().to_ascii_lowercase();
    !l.chars().any(char::is_control) && ["safari-web-extension://", "chrome-extension://", "moz-extension://"].iter().any(|p| l.starts_with(p))
}

fn loopback_origin(o: &str) -> bool {
    let l = o.trim().to_ascii_lowercase();
    !l.chars().any(char::is_control) && l.strip_prefix("http://").is_some_and(|r| r.split_once(':').map_or(matches!(r, "127.0.0.1" | "localhost"), |(h, p)| matches!(h, "127.0.0.1" | "localhost") && p.parse::<u16>().is_ok()))
}

fn remote_node() -> Option<hive_protocol::Conf> {
    hive_protocol::load("node").filter(|c| is_remote(&c.server) && !c.token.trim().is_empty())
}

pub fn start() {
    std::thread::spawn(|| loop {
        if remote_node().is_none() { std::thread::sleep(Duration::from_secs(3)); continue; }
        let Ok(listener) = TcpListener::bind(ADDR) else { std::thread::sleep(Duration::from_secs(3)); continue; };
        let _ = listener.set_nonblocking(true);
        let mut last = Instant::now();
        loop {
            match listener.accept() {
                Ok((s, _)) => { std::thread::spawn(move || handle_conn(s)); }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if last.elapsed() >= Duration::from_secs(2) { if remote_node().is_none() { break; } last = Instant::now(); }
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(_) => break,
            }
        }
    });
}

pub fn respond(method: &str, path: &str, host: &str, origin: Option<&str>, body: &[u8], node: Option<hive_protocol::Conf>) -> (u16, String, Option<String>) {
    if !matches!(host.trim().to_ascii_lowercase().as_str(), "127.0.0.1:8790" | "localhost:8790") { return (403, r#"{"error":"forbidden host"}"#.into(), None); }
    let check_origin = |allow_loopback: bool| match origin {
        None => (true, None),
        Some(o) if ext_origin(o) => (true, Some(o.trim().to_string())),
        Some(o) if allow_loopback && loopback_origin(o) => (true, Some(o.trim().to_string())),
        Some(_) => (false, None),
    };
    match (method, path) {
        ("GET", "/health") => (200, r#"{"ok":true,"remote_bridge":true}"#.into(), check_origin(true).1),
        ("OPTIONS", "/api/pair") => match check_origin(false) { (true, c) => (204, String::new(), c), _ => (403, r#"{"error":"forbidden origin"}"#.into(), None) },
        ("POST", "/api/pair") => {
            let (ok, cors) = check_origin(false);
            if !ok { return (403, r#"{"error":"forbidden origin"}"#.into(), None); }
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            if v["kind"].as_str() != Some("browser") { return (403, r#"{"error":"only browser pairing is allowed"}"#.into(), cors); }
            let Some(c) = node.filter(|c| is_remote(&c.server) && !c.token.trim().is_empty()) else { return (503, r#"{"error":"no remote node configured"}"#.into(), cors); };
            let (srv, name) = (c.server.trim().trim_end_matches('/'), v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Safari"));
            let r = ureq::post(&format!("{srv}/api/pair")).timeout(Duration::from_secs(10)).set("authorization", &format!("Bearer {}", c.token))
                .set("content-type", "application/json").send_string(&serde_json::json!({"kind":"browser","name":name,"code":""}).to_string());
            match r {
                Ok(resp) => match resp.into_string().ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|j| j["token"].as_str().filter(|t| !t.is_empty()).map(String::from)) {
                    Some(tok) => (200, serde_json::json!({"token":tok,"server":srv}).to_string(), cors),
                    None => (502, r#"{"error":"upstream returned no token"}"#.into(), cors),
                },
                Err(ureq::Error::Status(code, _)) => (code, serde_json::json!({"error":format!("upstream answered {code}")}).to_string(), cors),
                Err(_) => (502, r#"{"error":"failed to reach remote server"}"#.into(), cors),
            }
        }
        _ => (404, r#"{"error":"not found"}"#.into(), None),
    }
}

fn handle_conn(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5))); let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 2048]);
    let head_end = loop {
        let Ok(n) = stream.read(&mut tmp) else { return }; if n == 0 { return; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i; }
        if buf.len() > 16 * 1024 { return; }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines(); let mut rp = lines.next().unwrap_or("").split_whitespace();
    let (method, path) = (rp.next().unwrap_or(""), rp.next().unwrap_or("").split('?').next().unwrap_or(""));
    let (mut clen, mut host, mut origin) = (0usize, String::new(), None::<String>);
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() { "content-length" => clen = v.trim().parse().unwrap_or(0).min(16 * 1024), "host" => host = v.trim().into(), "origin" => origin = Some(v.trim().into()), _ => {} }
        }
    }
    let body_start = head_end + 4;
    while buf.len() < body_start + clen { let Ok(n) = stream.read(&mut tmp) else { return }; if n == 0 { break; } buf.extend_from_slice(&tmp[..n]); }
    let (status, resp_body, cors) = respond(method, path, &host, origin.as_deref(), &buf[body_start..buf.len().min(body_start + clen)], remote_node());
    let reason = match status { 200 => "OK", 204 => "No Content", 403 => "Forbidden", 404 => "Not Found", 502 => "Bad Gateway", 503 => "Service Unavailable", _ => "Error" };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
    if let Some(o) = cors { out.push_str(&format!("Access-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, authorization\r\nVary: Origin\r\n")); }
    if status != 204 { out.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", resp_body.len())); }
    out.push_str("\r\n"); let _ = stream.write_all(out.as_bytes());
    if status != 204 { let _ = stream.write_all(resp_body.as_bytes()); }
}
