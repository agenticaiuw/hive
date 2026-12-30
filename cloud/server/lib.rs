//! Hive server library: orchestration, SQLite state, HTTP/MCP API, and Cloudflare Edge transport.
pub mod api;
pub mod cred;
pub mod db;
pub mod domain;
pub mod edge;
pub mod hive;
pub mod mdm;
pub mod util;
pub mod vitals;
mod vm;
pub use util::random;
pub use hive::tools_schema as tools;
pub use db::memory;
pub use hive::ops;
pub use hive::planner;
pub use vm::{migrate, setup};

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Config {
    pub state: PathBuf,
    pub addr: String,
    pub repo: Option<PathBuf>,
}

pub fn setup(state: &Path, _say: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let ui = setup::Terminal::new();
    let codex = if state.join("engine-bin").exists() {
        setup::engine_bin(state, "codex")
    } else {
        setup::get_codex(state, &ui)?
    };
    setup::sign_in_codex(state, &ui)?;
    Ok(codex)
}

pub fn start(c: Config, say: &dyn Fn(&str)) -> Result<std::thread::JoinHandle<()>, String> {
    let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let engine = match setup::engine(&c.state).as_str() {
        "claude" => hive::Engine::Claude {
            cmd: setup::engine_bin(&c.state, "claude").to_string_lossy().into(),
            env: setup::engine_env(&c.state, "claude"),
        },
        "antigravity" => hive::Engine::Antigravity {
            cmd: setup::engine_bin(&c.state, "antigravity").to_string_lossy().into(),
            env: vec![],
        },
        _ => hive::Engine::Codex {
            cmd: if interactive {
                setup(&c.state, say)?.to_string_lossy().into()
            } else {
                let p = setup::engine_bin(&c.state, "codex");
                if p.exists() { p.to_string_lossy().into() } else { String::new() }
            },
            env: setup::engine_env(&c.state, "codex"),
        },
    };
    if c.repo.is_none() {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
            if let Some(want) = hive_protocol::latest_release_update() {
                if let Err(e) = hive_protocol::download("hive-server", &want) {
                    eprintln!("update to {want}: {e}");
                }
            }
        });
    }
    say("Starting your Hive…");
    let db = db::Db::open(&c.state.join("hive.db").to_string_lossy());
    let hive = hive::Hive::new(
        db,
        c.state.clone(),
        c.repo,
        engine,
        hive_protocol::VERSION.into(),
        format!("http://{}", c.addr),
    );
    let h = hive.clone();
    let handler: Arc<dyn Fn(http::Req) -> http::Res + Send + Sync> = Arc::new(move |req| api::handle(&h, req));
    edge::start_tunnel(hive.clone(), handler.clone());
    let addr = c.addr;
    std::thread::spawn(move || http::serve(&addr, handler).expect("listen"));
    if c.state.join("phone-token").exists() { hive.start_phone(); }
    Ok(std::thread::spawn(move || hive.run()))
}

pub mod http {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::time::Duration;

    pub struct Req {
        pub method: String,
        pub path: String,
        pub query: HashMap<String, String>,
        pub headers: HashMap<String, String>,
        pub body: Vec<u8>,
        pub peer: String,
    }
    pub struct Res {
        pub status: u16,
        pub ctype: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        pub upgrade: Option<Box<dyn FnOnce(TcpStream) + Send>>,
        pub ws_upgrade: Option<Box<dyn FnOnce(hive_protocol::p2p::EdgeWsBridge) + Send>>,
    }

    impl Req {
        pub fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
        }
        pub fn q(&self, key: &str) -> &str {
            self.query.get(key).map(String::as_str).unwrap_or("")
        }
        pub fn cookie(&self, name: &str) -> Option<String> {
            self.headers
                .get("cookie")?
                .split(';')
                .find_map(|c| c.trim().split_once('=').and_then(|(k, v)| (k == name).then(|| v.into())))
        }
    }

    impl Res {
        pub fn new(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Res {
            Res { status, ctype: ctype.into(), headers: vec![], body: body.into(), upgrade: None, ws_upgrade: None }
        }
        pub fn json(value: &serde_json::Value) -> Res {
            Res::new(200, "application/json", value.to_string())
        }
        pub fn err(status: u16, message: &str) -> Res {
            Res::new(status, "application/json", serde_json::json!({ "error": message }).to_string())
        }
        pub fn header(mut self, k: &str, v: &str) -> Res {
            self.headers.push((k.into(), v.into()));
            self
        }
    }

    pub fn decode(s: &str) -> String {
        let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                        Ok(v) => {
                            out.push(v);
                            i += 2;
                        }
                        Err(_) => out.push(b'%'),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    pub fn parse(stream: &mut impl Read, max_body: usize) -> Option<Req> {
        let (mut r, mut line) = (BufReader::new(stream), String::new());
        if r.read_line(&mut line).ok()? == 0 { return None; }
        parse_from_line(line, &mut r, max_body)
    }

    fn parse_from_line(line: String, r: &mut impl BufRead, max_body: usize) -> Option<Req> {
        let mut parts = line.split_whitespace();
        let (method, target, mut headers) =
            (parts.next()?.to_string(), parts.next()?.to_string(), HashMap::<String, String>::new());
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 || h.trim_end().is_empty() {
                break;
            }
            if let Some((k, v)) = h.trim_end().split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().into());
            }
        }
        let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        if len > max_body {
            return None;
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).ok()?;
        let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
        let query = qs
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (decode(k), decode(v))
            })
            .collect();
        Some(Req { method, path: decode(path), query, headers, body, peer: String::new() })
    }

    fn should_gzip(res: &Res, accept_gzip: bool) -> bool {
        if !accept_gzip || res.status != 200 || res.body.len() < 1024 || res.upgrade.is_some() { return false; }
        if res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-encoding")) { return false; }
        let ct = res.ctype.to_ascii_lowercase();
        ct.starts_with("application/json") || ct.starts_with("text/") || ct.starts_with("application/javascript") || ct.contains("svg")
    }

    fn write(stream: &mut impl Write, res: &Res, keep_alive: bool, accept_gzip: bool, is_head: bool) -> std::io::Result<()> {
        let reason = match res.status {
            200 => "OK",
            202 => "Accepted",
            204 => "No Content",
            206 => "Partial Content",
            302 => "Found",
            304 => "Not Modified",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            410 => "Gone",
            413 => "Too Large",
            416 => "Range Not Satisfiable",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let gz_body = if !is_head && should_gzip(res, accept_gzip) {
            let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(res.body.len() / 4), flate2::Compression::fast());
            (enc.write_all(&res.body).is_ok()).then(|| enc.finish().ok()).flatten().filter(|b| b.len() + 32 < res.body.len())
        } else { None };
        let body: &[u8] = gz_body.as_deref().unwrap_or(&res.body);
        let has_cc = res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cache-control"));
        let has_cl = res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
        let mut head = if res.status == 101 {
            "HTTP/1.1 101 Switching Protocols\r\n".into()
        } else {
            format!(
                "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\n{}Connection: {}\r\n{}{}{}",
                res.status, res.ctype,
                if has_cl { String::new() } else { format!("Content-Length: {}\r\n", body.len()) },
                if keep_alive { "keep-alive" } else { "close" },
                if keep_alive { "Keep-Alive: timeout=30, max=200\r\n" } else { "" },
                if has_cc { "" } else { "Cache-Control: no-store\r\n" },
                if gz_body.is_some() { "Content-Encoding: gzip\r\nVary: Accept-Encoding\r\n" } else { "" }
            )
        };
        for (k, v) in &res.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        if !is_head {
            stream.write_all(body)?;
        }
        stream.flush()
    }

    fn serve_conn(stream: TcpStream, peer: String, handler: Arc<dyn Fn(Req) -> Res + Send + Sync>) {
        let _ = stream.set_nodelay(true);
        let mut reader = BufReader::new(stream);
        for _ in 0..200 {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let Some(mut req) = parse_from_line(line, &mut reader, 512 << 20) else {
                let _ = write(reader.get_mut(), &Res::err(400, "bad request"), false, false, false);
                break;
            };
            let is_head = req.method == "HEAD";
            let wants_close = req.headers.get("connection").is_some_and(|v| v.to_ascii_lowercase().contains("close"));
            let accept_gzip = req.headers.get("accept-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("gzip"));
            req.peer = peer.clone();
            let mut res = handler(req);
            let keep = !wants_close && res.upgrade.is_none() && res.status != 101;
            if write(reader.get_mut(), &res, keep, accept_gzip, is_head).is_err() { break; }
            if let Some(up) = res.upgrade.take() {
                up(reader.into_inner());
                break;
            }
            if !keep { break; }
            let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(30)));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn head_avoids_duplicate_content_length_and_omits_body() {
            let res = Res::new(206, "video/mp4", Vec::new())
                .header("Content-Length", "4096")
                .header("Content-Range", "bytes 0-4095/8192");
            let mut out = Vec::new();
            write(&mut out, &res, true, true, true).unwrap();
            let raw = String::from_utf8(out).unwrap();
            assert!(raw.starts_with("HTTP/1.1 206 Partial Content\r\n"), "raw={raw}");
            assert_eq!(raw.to_ascii_lowercase().matches("content-length:").count(), 1, "raw={raw}");
            assert!(raw.contains("Content-Length: 4096\r\n"), "raw={raw}");
            assert!(raw.ends_with("\r\n\r\n"), "HEAD must emit empty body: {raw}");

            let mut res_non_empty = Res::new(200, "video/mp4", vec![1, 2, 3, 4]);
            let mut out2 = Vec::new();
            write(&mut out2, &res_non_empty, false, false, true).unwrap();
            let raw2 = String::from_utf8(out2).unwrap();
            assert!(raw2.contains("Content-Length: 4\r\n") && raw2.ends_with("\r\n\r\n"), "raw2={raw2}");
            res_non_empty.status = 416;
            let mut out3 = Vec::new();
            write(&mut out3, &res_non_empty, false, false, true).unwrap();
            assert!(String::from_utf8(out3).unwrap().starts_with("HTTP/1.1 416 Range Not Satisfiable\r\n"));
        }
    }

    pub fn serve(addr: &str, handler: Arc<dyn Fn(Req) -> Res + Send + Sync>) -> std::io::Result<()> {
        serve_listener(TcpListener::bind(addr)?, handler);
        Ok(())
    }

    pub fn serve_listener(listener: TcpListener, handler: Arc<dyn Fn(Req) -> Res + Send + Sync>) {
        for stream in listener.incoming().flatten() {
            let handler = handler.clone();
            stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
            std::thread::spawn(move || {
                let peer = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
                serve_conn(stream, peer, handler);
            });
        }
    }
}

pub mod pairing {
    use serde_json::{json, Value};
    use std::path::Path;

    const TICKET_TTL_MS: i64 = 24 * 60 * 60 * 1000;

    /// Returns an active owner-issued HTTPS/HTTP pairing link (`<base_url>#<code>`), creating or rotating if needed.
    pub fn pair_ticket(base_url: &str, state: &Path, rotate: bool) -> Result<Value, String> {
        let base = base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("Hive Server URL isn't configured yet.".into());
        }
        let path = state.join("pair-code.json");
        let now = crate::db::now();
        let existing = if rotate {
            None
        } else {
            std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .filter(|v| v["expires"].as_i64().unwrap_or(0) > now + 60_000 && v["code"].as_str().is_some_and(|c| c.len() >= 12))
        };
        let entry = existing.unwrap_or_else(|| {
            let v = json!({ "code": crate::util::random(10), "at": now, "expires": now + TICKET_TTL_MS });
            let _ = hive_protocol::write_private_atomic(&path, v.to_string().as_bytes());
            v
        });
        let code = entry["code"].as_str().unwrap_or_default();
        Ok(json!({
            "ticket": format!("{base}#{code}"),
            "url": base,
            "code": code,
            "expires": entry["expires"],
        }))
    }

    /// Verifies a remote device's pairing code in constant time against `<state>/pair-code.json`.
    pub fn verify_pair_code(state: &Path, candidate: &str) -> bool {
        let candidate = candidate.trim();
        if candidate.len() < 12 {
            return false;
        }
        let Ok(bytes) = std::fs::read(state.join("pair-code.json")) else { return false };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { return false };
        if v["expires"].as_i64().unwrap_or(0) < crate::db::now() {
            return false;
        }
        let Some(expected) = v["code"].as_str() else { return false };
        if expected.len() != candidate.len() {
            return false;
        }
        let mut diff = 0u8;
        for (a, b) in expected.bytes().zip(candidate.bytes()) {
            diff |= a ^ b;
        }
        diff == 0
    }
}
