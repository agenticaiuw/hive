//! Cloudflare Edge WebSocket host tunnel for Hive servers (`wss://<worker>/ws/host`).
//! Forwards HTTP requests over a single outbound TLS WebSocket with chunked large-body support.

use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct EdgeHttpReq { pub method: String, pub path: String, pub headers: HashMap<String, String>, pub body: Vec<u8> }

/// Bidirectional text-message bridge for a WebSocket upgraded over the Cloudflare Edge host tunnel.
pub struct EdgeWsBridge {
    pub rx: std::sync::mpsc::Receiver<String>,
    pub tx: std::sync::mpsc::Sender<String>,
}

pub struct EdgeHttpRes {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub ws_upgrade: Option<Box<dyn FnOnce(EdgeWsBridge) + Send>>,
}

/// Parses `https://` / `wss://` / `http://` / `ws://` worker URL into `(use_tls, host, port, base_path)`.
pub fn parse_edge_url(raw: &str) -> Result<(bool, String, u16, String), String> {
    let s = raw.trim().trim_end_matches('/');
    let (tls, rest) = if let Some(r) = s.strip_prefix("https://").or_else(|| s.strip_prefix("wss://")) { (true, r) }
        else if let Some(r) = s.strip_prefix("http://").or_else(|| s.strip_prefix("ws://")) { (false, r) }
        else { return Err("Edge URL must start with https://, wss://, http://, or ws://".into()); };
    let (auth, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], rest[i..].split(['?', '#']).next().unwrap_or("").trim_end_matches('/')),
        None => (rest, ""),
    };
    let (host, port) = if let Some(v6) = auth.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').ok_or_else(|| "Invalid IPv6 host".to_string())?;
        let p = match tail { "" => if tls { 443 } else { 80 }, t if t.starts_with(':') => t[1..].parse().map_err(|_| "Invalid port".to_string())?, _ => return Err("Invalid port".into()) };
        (h.to_string(), p)
    } else if let Some((h, p)) = auth.rsplit_once(':') {
        (h.to_string(), p.parse().map_err(|_| "Invalid port".to_string())?)
    } else {
        (auth.to_string(), if tls { 443 } else { 80 })
    };
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) { return Err("Invalid Edge host".into()); }
    Ok((tls, host, port, path.to_string()))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 { m.push(0); }
    m.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    let mut h = [0x67452301u32, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for ch in m.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 { w[i] = u32::from_be_bytes([ch[4*i], ch[4*i+1], ch[4*i+2], ch[4*i+3]]); }
        for i in 16..80 { w[i] = (w[i-3] ^ w[i-8] ^ w[i-14] ^ w[i-16]).rotate_left(1); }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i { 0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32), 20..=39 => (b ^ c ^ d, 0x6ED9EBA1), 40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC), _ => (b ^ c ^ d, 0xCA62C1D6) };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d; d = c; c = b.rotate_left(30); b = a; a = t;
        }
        for (hv, v) in h.iter_mut().zip([a, b, c, d, e]) { *hv = hv.wrapping_add(v); }
    }
    let mut out = [0u8; 20];
    for (i, hv) in h.iter().enumerate() { out[4*i..4*i+4].copy_from_slice(&hv.to_be_bytes()); }
    out
}

pub fn ws_accept_key(key: &str) -> String { crate::b64::encode(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes())) }

#[cfg(feature = "p2p")]
mod runtime {
    use rustls::ClientConfig;
    use rustls_pki_types::ServerName;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;
    use tokio::sync::{mpsc as async_mpsc, oneshot};
    use tokio_rustls::TlsConnector;

    const EDGE_CHUNK_BYTES: usize = 450 * 1024;
    const EDGE_WS_TEXT_INLINE: usize = 350 * 1024;
    const EDGE_MAX_FRAME: usize = 4 * 1024 * 1024;
    type WsSessions = Arc<std::sync::Mutex<HashMap<String, std::sync::mpsc::Sender<String>>>>;

    pub struct EdgeHostHandle { online: Arc<AtomicBool>, stop: Option<oneshot::Sender<()>> }
    impl EdgeHostHandle {
        pub fn is_online(&self) -> bool { self.online.load(Ordering::Relaxed) }
        pub fn online_flag(&self) -> Arc<AtomicBool> { self.online.clone() }
    }
    impl Drop for EdgeHostHandle { fn drop(&mut self) { self.online.store(false, Ordering::Relaxed); if let Some(tx) = self.stop.take() { let _ = tx.send(()); } } }
    enum WsMsg { Text(String), Bin(Vec<u8>), Ping(Vec<u8>), Pong, Close }

    fn edge_tls_config() -> Result<Arc<ClientConfig>, String> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut cfg = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions().map_err(|e| e.to_string())?.with_root_certificates(roots).with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    }

    async fn write_ws_frame<W: AsyncWrite + Unpin>(wr: &mut W, op: u8, payload: &[u8], rng: &mut u64) -> std::io::Result<()> {
        *rng ^= *rng << 13; *rng ^= *rng >> 7; *rng ^= *rng << 17;
        let mask = ((*rng >> 16) as u32).to_be_bytes();
        let (mut out, len) = (Vec::with_capacity(payload.len() + 14), payload.len());
        out.push(0x80 | (op & 0x0f));
        if len < 126 { out.push(0x80 | len as u8); } else if len <= 65535 { out.push(0x80 | 126); out.extend_from_slice(&(len as u16).to_be_bytes()); } else { out.push(0x80 | 127); out.extend_from_slice(&(len as u64).to_be_bytes()); }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, &b)| b ^ mask[i & 3]));
        wr.write_all(&out).await?; wr.flush().await
    }

    async fn read_ws_msg<R: AsyncRead + Unpin>(rd: &mut R, frag: &mut Option<(u8, Vec<u8>)>) -> Result<WsMsg, String> {
        loop {
            let mut h = [0u8; 2]; rd.read_exact(&mut h).await.map_err(|e| e.to_string())?;
            let (fin, op, masked, len7) = ((h[0] & 0x80) != 0, h[0] & 0x0f, (h[1] & 0x80) != 0, h[1] & 0x7f);
            let len: usize = match len7 {
                126 => { let mut b = [0u8; 2]; rd.read_exact(&mut b).await.map_err(|e| e.to_string())?; u16::from_be_bytes(b) as usize }
                127 => { let mut b = [0u8; 8]; rd.read_exact(&mut b).await.map_err(|e| e.to_string())?; u64::from_be_bytes(b) as usize }
                n => n as usize,
            };
            if len > EDGE_MAX_FRAME { return Err("WS frame too large".into()); }
            let mut mask = [0u8; 4]; if masked { rd.read_exact(&mut mask).await.map_err(|e| e.to_string())?; }
            let mut data = vec![0u8; len]; rd.read_exact(&mut data).await.map_err(|e| e.to_string())?;
            if masked { for (i, b) in data.iter_mut().enumerate() { *b ^= mask[i & 3]; } }
            match op {
                0x8 => return Ok(WsMsg::Close), 0x9 => return Ok(WsMsg::Ping(data)), 0xA => return Ok(WsMsg::Pong),
                0x1 | 0x2 if fin && frag.is_none() => return Ok(if op == 0x1 { WsMsg::Text(String::from_utf8_lossy(&data).into_owned()) } else { WsMsg::Bin(data) }),
                0x1 | 0x2 => *frag = Some((op, data)),
                0x0 => if let Some((fop, mut buf)) = frag.take() {
                    if buf.len() + data.len() > EDGE_MAX_FRAME { return Err("WS message too large".into()); }
                    buf.extend_from_slice(&data);
                    if fin { return Ok(if fop == 0x1 { WsMsg::Text(String::from_utf8_lossy(&buf).into_owned()) } else { WsMsg::Bin(buf) }); }
                    *frag = Some((fop, buf));
                },
                _ => return Err(format!("Unsupported WS opcode {op}")),
            }
        }
    }

    fn json_headers(v: &serde_json::Value) -> HashMap<String, String> {
        v.as_object().map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.to_ascii_lowercase(), s.to_string()))).collect()).unwrap_or_default()
    }

    fn dispatch_edge_http(id: String, req: super::EdgeHttpReq, handler: Arc<dyn Fn(super::EdgeHttpReq) -> super::EdgeHttpRes + Send + Sync>, tx: async_mpsc::Sender<(u8, Vec<u8>)>) {
        tokio::spawn(async move {
            let res = tokio::task::spawn_blocking(move || handler(req)).await.unwrap_or_else(|_| super::EdgeHttpRes { status: 500, headers: HashMap::new(), body: br#"{"error":"host handler failed"}"#.to_vec(), ws_upgrade: None });
            let hdrs: serde_json::Map<String, serde_json::Value> = res.headers.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
            if res.body.len() <= EDGE_CHUNK_BYTES {
                let _ = tx.send((0x1, serde_json::json!({ "type": "http_res", "id": id, "status": res.status, "headers": hdrs, "body_b64": crate::b64::encode(&res.body) }).to_string().into_bytes())).await;
            } else {
                if tx.send((0x1, serde_json::json!({ "type": "http_res_start", "id": id, "status": res.status, "headers": hdrs }).to_string().into_bytes())).await.is_err() { return; }
                for ch in res.body.chunks(EDGE_CHUNK_BYTES) {
                    if tx.send((0x1, serde_json::json!({ "type": "http_res_chunk", "id": id, "data_b64": crate::b64::encode(ch) }).to_string().into_bytes())).await.is_err() { return; }
                }
                let _ = tx.send((0x1, serde_json::json!({ "type": "http_res_end", "id": id }).to_string().into_bytes())).await;
            }
        });
    }

    fn send_edge_ws_text_blocking(tx: &async_mpsc::Sender<(u8, Vec<u8>)>, id: &str, text: String) -> bool {
        if text.len() <= EDGE_WS_TEXT_INLINE {
            return tx.blocking_send((0x1, serde_json::json!({ "type": "ws_msg", "id": id, "data": text }).to_string().into_bytes())).is_ok();
        }
        if tx.blocking_send((0x1, serde_json::json!({ "type": "ws_msg_start", "id": id }).to_string().into_bytes())).is_err() { return false; }
        for ch in text.as_bytes().chunks(EDGE_CHUNK_BYTES) {
            if tx.blocking_send((0x1, serde_json::json!({ "type": "ws_msg_chunk", "id": id, "data_b64": crate::b64::encode(ch) }).to_string().into_bytes())).is_err() { return false; }
        }
        tx.blocking_send((0x1, serde_json::json!({ "type": "ws_msg_end", "id": id }).to_string().into_bytes())).is_ok()
    }

    fn dispatch_edge_ws_open(
        id: String, path: String, headers: HashMap<String, String>,
        handler: Arc<dyn Fn(super::EdgeHttpReq) -> super::EdgeHttpRes + Send + Sync>,
        tx: async_mpsc::Sender<(u8, Vec<u8>)>, sessions: WsSessions,
    ) {
        tokio::spawn(async move {
            let res = tokio::task::spawn_blocking(move || handler(super::EdgeHttpReq { method: "GET".into(), path, headers, body: Vec::new() }))
                .await
                .unwrap_or_else(|_| super::EdgeHttpRes { status: 500, headers: HashMap::new(), body: br#"{"error":"host handler failed"}"#.to_vec(), ws_upgrade: None });
            if res.status == 101 {
                if let Some(on_open) = res.ws_upgrade {
                    let ((in_tx, in_rx), (out_tx, out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
                    let inserted = {
                        let mut g = sessions.lock().unwrap();
                        if g.len() < 32 { g.insert(id.clone(), in_tx); true } else { false }
                    };
                    if !inserted {
                        let _ = tx.send((0x1, serde_json::json!({ "type": "ws_open_res", "id": id, "status": 503, "headers": { "content-type": "application/json" }, "body_b64": crate::b64::encode(br#"{"error":"too many tunneled sockets"}"#) }).to_string().into_bytes())).await;
                        return;
                    }
                    let _ = tokio::task::spawn_blocking(move || on_open(super::EdgeWsBridge { rx: in_rx, tx: out_tx })).await;
                    if tx.send((0x1, serde_json::json!({ "type": "ws_open_res", "id": id, "status": 101 }).to_string().into_bytes())).await.is_err() {
                        sessions.lock().unwrap().remove(&id);
                        return;
                    }
                    let (tx_out, sessions_out, id_out) = (tx.clone(), sessions.clone(), id.clone());
                    let _ = std::thread::Builder::new().name("hive-edge-ws-out".into()).spawn(move || {
                        while let Ok(msg) = out_rx.recv() {
                            if !send_edge_ws_text_blocking(&tx_out, &id_out, msg) { break; }
                        }
                        sessions_out.lock().unwrap().remove(&id_out);
                        let _ = tx_out.try_send((0x1, serde_json::json!({ "type": "ws_close", "id": id_out }).to_string().into_bytes()));
                    });
                    return;
                }
            }
            let hdrs: serde_json::Map<String, serde_json::Value> = res.headers.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
            let _ = tx.send((0x1, serde_json::json!({ "type": "ws_open_res", "id": id, "status": res.status, "headers": hdrs, "body_b64": crate::b64::encode(&res.body) }).to_string().into_bytes())).await;
        });
    }

    fn deliver_edge_ws_msg(id: &str, text: String, sessions: &WsSessions, tx: &async_mpsc::Sender<(u8, Vec<u8>)>) {
        let dead = {
            let g = sessions.lock().unwrap();
            match g.get(id) {
                Some(in_tx) => in_tx.send(text).is_err(),
                None => true,
            }
        };
        if dead {
            sessions.lock().unwrap().remove(id);
            let _ = tx.try_send((0x1, serde_json::json!({ "type": "ws_close", "id": id }).to_string().into_bytes()));
        }
    }

    fn handle_edge_text(
        txt: &str,
        pending: &mut HashMap<String, super::EdgeHttpReq>,
        ws_chunks: &mut HashMap<String, Vec<u8>>,
        ws_sessions: &WsSessions,
        handler: &Arc<dyn Fn(super::EdgeHttpReq) -> super::EdgeHttpRes + Send + Sync>,
        tx: &async_mpsc::Sender<(u8, Vec<u8>)>,
    ) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(txt) else { return };
        match v["type"].as_str().unwrap_or("") {
            "ping" => { let _ = tx.try_send((0x1, serde_json::json!({ "type": "pong", "ts": v["ts"] }).to_string().into_bytes())); }
            "http_req" => if let Some(id) = v["id"].as_str() {
                dispatch_edge_http(id.into(), super::EdgeHttpReq { method: v["method"].as_str().unwrap_or("GET").into(), path: v["path"].as_str().unwrap_or("/").into(), headers: json_headers(&v["headers"]), body: v["body_b64"].as_str().and_then(crate::b64::decode).unwrap_or_default() }, handler.clone(), tx.clone());
            },
            "http_req_start" => if let Some(id) = v["id"].as_str() {
                if pending.len() < 64 { pending.insert(id.into(), super::EdgeHttpReq { method: v["method"].as_str().unwrap_or("GET").into(), path: v["path"].as_str().unwrap_or("/").into(), headers: json_headers(&v["headers"]), body: Vec::new() }); }
            },
            "http_req_chunk" => if let (Some(id), Some(b64)) = (v["id"].as_str(), v["data_b64"].as_str()) {
                if let (Some(req), Some(chunk)) = (pending.get_mut(id), crate::b64::decode(b64)) { if req.body.len() + chunk.len() <= 64 * 1024 * 1024 { req.body.extend_from_slice(&chunk); } }
            },
            "http_req_end" => if let Some(id) = v["id"].as_str() { if let Some(req) = pending.remove(id) { dispatch_edge_http(id.into(), req, handler.clone(), tx.clone()); } },
            "ws_open" => if let Some(id) = v["id"].as_str() {
                dispatch_edge_ws_open(id.into(), v["path"].as_str().unwrap_or("/").into(), json_headers(&v["headers"]), handler.clone(), tx.clone(), ws_sessions.clone());
            },
            "ws_msg" => if let (Some(id), Some(data)) = (v["id"].as_str(), v["data"].as_str()) {
                deliver_edge_ws_msg(id, data.into(), ws_sessions, tx);
            },
            "ws_msg_start" => if let Some(id) = v["id"].as_str() {
                if ws_chunks.len() < 32 { ws_chunks.insert(id.into(), Vec::new()); }
            },
            "ws_msg_chunk" => if let (Some(id), Some(b64)) = (v["id"].as_str(), v["data_b64"].as_str()) {
                if let (Some(buf), Some(chunk)) = (ws_chunks.get_mut(id), crate::b64::decode(b64)) { if buf.len() + chunk.len() <= 32 * 1024 * 1024 { buf.extend_from_slice(&chunk); } }
            },
            "ws_msg_end" => if let Some(id) = v["id"].as_str() {
                if let Some(buf) = ws_chunks.remove(id) {
                    if let Ok(text) = String::from_utf8(buf) { deliver_edge_ws_msg(id, text, ws_sessions, tx); }
                }
            },
            "ws_close" => if let Some(id) = v["id"].as_str() {
                ws_chunks.remove(id);
                ws_sessions.lock().unwrap().remove(id);
            },
            _ => {}
        }
    }

    async fn run_edge_ws<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
        stream: S, host: &str, port: u16, tls: bool, base_path: &str, edge_token: &str, device_id: &str,
        handler: Arc<dyn Fn(super::EdgeHttpReq) -> super::EdgeHttpRes + Send + Sync>, online: Arc<AtomicBool>, stop_rx: &mut oneshot::Receiver<()>,
    ) -> Result<bool, String> {
        let (rd, mut wr) = tokio::io::split(stream);
        let mut rd = BufReader::new(rd);
        let mut nonce = [0u8; 24];
        rustls::crypto::ring::default_provider().secure_random.fill(&mut nonce).map_err(|_| "OS randomness unavailable".to_string())?;
        let ws_key = crate::b64::encode(&nonce[..16]);
        let dev: String = device_id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(64).collect();
        let dev = if dev.is_empty() { "hive-host" } else { dev.as_str() };
        let host_hdr = if (tls && port == 443) || (!tls && port == 80) { host.to_string() } else { format!("{host}:{port}") };
        let tok: String = edge_token.trim().chars().filter(|&c| c != '\r' && c != '\n').collect();
        let auth_hdr = if tok.is_empty() { String::new() } else { format!("Authorization: Bearer {tok}\r\n") };
        let req = format!("GET {base_path}/ws/host?device={dev}&deviceId={dev}&name={dev}&platform={} HTTP/1.1\r\nHost: {host_hdr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n{auth_hdr}\r\n", std::env::consts::OS);
        wr.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?; wr.flush().await.map_err(|e| e.to_string())?;
        let (mut status_line, mut accept_hdr, mut total) = (String::new(), String::new(), 0usize);
        tokio::time::timeout(Duration::from_secs(15), async {
            rd.read_line(&mut status_line).await.map_err(|e| e.to_string())?;
            if !status_line.contains(" 101 ") { return Err(format!("WS upgrade failed: {}", status_line.trim())); }
            loop {
                let mut line = String::new(); let n = rd.read_line(&mut line).await.map_err(|e| e.to_string())?; total += n;
                if n == 0 || line.trim().is_empty() || total > 16384 { break; }
                if let Some((k, v)) = line.split_once(':') { if k.trim().eq_ignore_ascii_case("sec-websocket-accept") { accept_hdr = v.trim().to_string(); } }
            }
            Ok::<_, String>(())
        }).await.map_err(|_| "WS handshake timed out".to_string())??;
        if accept_hdr != super::ws_accept_key(&ws_key) { return Err("Invalid Sec-WebSocket-Accept".into()); }
        online.store(true, Ordering::Relaxed);
        let (tx, mut rx) = async_mpsc::channel::<(u8, Vec<u8>)>(256);
        let mut seed = u64::from_le_bytes(nonce[16..24].try_into().unwrap()) | 1;
        let writer = tokio::spawn(async move { while let Some((op, data)) = rx.recv().await { if write_ws_frame(&mut wr, op, &data, &mut seed).await.is_err() { break; } } });
        let (mut frag, mut pending, mut ws_chunks, ws_sessions, mut last_rx, mut ping_tick, mut stopped) = (None, HashMap::new(), HashMap::new(), Arc::new(std::sync::Mutex::new(HashMap::new())), Instant::now(), tokio::time::interval(Duration::from_secs(10)), false);
        ping_tick.tick().await;
        loop {
            tokio::select! {
                _ = &mut *stop_rx => { stopped = true; let _ = tx.try_send((0x8, Vec::new())); break; }
                _ = ping_tick.tick() => { if last_rx.elapsed() > Duration::from_secs(25) { break; } let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0); let _ = tx.try_send((0x1, serde_json::json!({ "type": "ping", "ts": ts }).to_string().into_bytes())); }
                msg = read_ws_msg(&mut rd, &mut frag) => match msg {
                    Ok(WsMsg::Ping(p)) => { last_rx = Instant::now(); let _ = tx.try_send((0xA, p)); }
                    Ok(WsMsg::Pong) => last_rx = Instant::now(),
                    Ok(WsMsg::Text(t)) => { last_rx = Instant::now(); handle_edge_text(&t, &mut pending, &mut ws_chunks, &ws_sessions, &handler, &tx); }
                    Ok(WsMsg::Bin(b)) => { last_rx = Instant::now(); if let Ok(t) = String::from_utf8(b) { handle_edge_text(&t, &mut pending, &mut ws_chunks, &ws_sessions, &handler, &tx); } }
                    Ok(WsMsg::Close) | Err(_) => break,
                }
            }
        }
        ws_sessions.lock().unwrap().clear();
        online.store(false, Ordering::Relaxed); drop(tx);
        let _ = tokio::time::timeout(Duration::from_millis(300), writer).await;
        Ok(stopped)
    }

    pub fn spawn_edge_host(worker_url: String, edge_token: String, device_id: String, handler: Arc<dyn Fn(super::EdgeHttpReq) -> super::EdgeHttpRes + Send + Sync>) -> EdgeHostHandle {
        let (online, (stop_tx, mut stop_rx)) = (Arc::new(AtomicBool::new(false)), oneshot::channel::<()>());
        let online_bg = online.clone();
        let _ = std::thread::Builder::new().name("hive-edge-tunnel".into()).spawn(move || {
            let Ok((tls, host, port, base_path)) = super::parse_edge_url(&worker_url) else { return };
            let tls_cfg = if tls { edge_tls_config().ok() } else { None };
            if tls && tls_cfg.is_none() { return; }
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else { return };
            rt.block_on(async move {
                let mut backoff = Duration::from_secs(1);
                loop {
                    let connected_at = Instant::now();
                    let res = async {
                        let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect((host.as_str(), port))).await.map_err(|_| "connect timeout".to_string())?.map_err(|e| e.to_string())?;
                        let _ = tcp.set_nodelay(true);
                        if let Some(cfg) = tls_cfg.as_ref() {
                            let sni = ServerName::try_from(host.clone()).map_err(|e| e.to_string())?;
                            let stream = tokio::time::timeout(Duration::from_secs(15), TlsConnector::from(cfg.clone()).connect(sni, tcp)).await.map_err(|_| "TLS timeout".to_string())?.map_err(|e| e.to_string())?;
                            run_edge_ws(stream, &host, port, true, &base_path, &edge_token, &device_id, handler.clone(), online_bg.clone(), &mut stop_rx).await
                        } else {
                            run_edge_ws(tcp, &host, port, false, &base_path, &edge_token, &device_id, handler.clone(), online_bg.clone(), &mut stop_rx).await
                        }
                    }.await;
                    online_bg.store(false, Ordering::Relaxed);
                    if matches!(res, Ok(true)) { break; }
                    if connected_at.elapsed() >= Duration::from_secs(5) { backoff = Duration::from_secs(1); }
                    tokio::select! { _ = &mut stop_rx => break, _ = tokio::time::sleep(backoff) => {} }
                    backoff = (backoff * 2).min(Duration::from_secs(15));
                }
            });
        });
        EdgeHostHandle { online, stop: Some(stop_tx) }
    }
}

#[cfg(feature = "p2p")]
pub use runtime::{spawn_edge_host, EdgeHostHandle};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edge_url_and_rfc6455_accept_key() {
        assert_eq!(parse_edge_url("https://hive-edge.example.workers.dev/").unwrap(), (true, "hive-edge.example.workers.dev".into(), 443, "".into()));
        assert_eq!(parse_edge_url("http://127.0.0.1:8787/sub/").unwrap(), (false, "127.0.0.1".into(), 8787, "/sub".into()));
        assert!(parse_edge_url("ftp://bad.invalid").is_err());
        assert_eq!(ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }
    #[cfg(feature = "p2p")]
    #[test]
    fn edge_host_ws_roundtrip_and_chunked_bodies() {
        use serde_json::{json, Value};
        use std::io::{BufRead, BufReader, Read, Write};
        fn srv_send(s: &mut std::net::TcpStream, txt: &str) {
            let (b, mut f) = (txt.as_bytes(), vec![0x81u8]);
            if b.len() < 126 { f.push(b.len() as u8); } else if b.len() <= 65535 { f.push(126); f.extend_from_slice(&(b.len() as u16).to_be_bytes()); } else { f.push(127); f.extend_from_slice(&(b.len() as u64).to_be_bytes()); }
            f.extend_from_slice(b); s.write_all(&f).unwrap(); s.flush().unwrap();
        }
        fn srv_recv(r: &mut impl Read) -> Value {
            let mut h = [0u8; 2]; r.read_exact(&mut h).unwrap();
            assert_eq!(h[0] & 0x0f, 0x1); assert_ne!(h[1] & 0x80, 0);
            let len: usize = match h[1] & 0x7f { 126 => { let mut b = [0u8; 2]; r.read_exact(&mut b).unwrap(); u16::from_be_bytes(b) as usize } 127 => { let mut b = [0u8; 8]; r.read_exact(&mut b).unwrap(); u64::from_be_bytes(b) as usize } n => n as usize };
            let mut mask = [0u8; 4]; r.read_exact(&mut mask).unwrap(); let mut data = vec![0u8; len]; r.read_exact(&mut data).unwrap();
            for (i, b) in data.iter_mut().enumerate() { *b ^= mask[i & 3]; }
            serde_json::from_slice(&data).unwrap()
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = listener.local_addr().unwrap().port();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap(); let mut rd = BufReader::new(stream.try_clone().unwrap());
            let (mut req_line, mut ws_key, mut auth) = (String::new(), String::new(), String::new());
            rd.read_line(&mut req_line).unwrap();
            assert!(req_line.starts_with("GET /ws/host?") && req_line.contains("device=vm-test") && req_line.contains("deviceId=vm-test"));
            loop { let mut l = String::new(); rd.read_line(&mut l).unwrap(); if l.trim().is_empty() { break; } if let Some((k, v)) = l.split_once(':') { if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); } if k.trim().eq_ignore_ascii_case("authorization") { auth = v.trim().into(); } } }
            assert_eq!(auth, "Bearer test-edge-secret");
            stream.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", ws_accept_key(&ws_key)).as_bytes()).unwrap(); stream.flush().unwrap();
            srv_send(&mut stream, &json!({ "type": "http_req", "id": "r1", "method": "GET", "path": "/api/ping", "headers": { "x-test": "42" }, "body_b64": "" }).to_string());
            let r1 = srv_recv(&mut rd); assert_eq!((r1["type"].as_str(), r1["id"].as_str(), r1["status"].as_u64()), (Some("http_res"), Some("r1"), Some(200)));
            assert_eq!(crate::b64::decode(r1["body_b64"].as_str().unwrap()).unwrap(), b"pong:42");
            srv_send(&mut stream, &json!({ "type": "http_req_start", "id": "r2", "method": "POST", "path": "/api/big", "headers": {} }).to_string());
            srv_send(&mut stream, &json!({ "type": "http_req_chunk", "id": "r2", "data_b64": crate::b64::encode(b"big-") }).to_string());
            srv_send(&mut stream, &json!({ "type": "http_req_chunk", "id": "r2", "data_b64": crate::b64::encode(b"upload") }).to_string());
            srv_send(&mut stream, &json!({ "type": "http_req_end", "id": "r2" }).to_string());
            let start = srv_recv(&mut rd); assert_eq!((start["type"].as_str(), start["id"].as_str(), start["status"].as_u64()), (Some("http_res_start"), Some("r2"), Some(201)));
            let mut got = Vec::new();
            loop { let f = srv_recv(&mut rd); match f["type"].as_str().unwrap_or("") { "http_res_chunk" => got.extend_from_slice(&crate::b64::decode(f["data_b64"].as_str().unwrap()).unwrap()), "http_res_end" => break, other => panic!("unexpected frame {other}") } }
            assert_eq!(got.len(), 500_000); assert!(got.starts_with(b"big-upload"));
            let _ = done_rx.recv_timeout(std::time::Duration::from_secs(5));
        });
        let handler = std::sync::Arc::new(|req: EdgeHttpReq| if req.path == "/api/ping" { EdgeHttpRes { status: 200, headers: HashMap::from([("content-type".into(), "text/plain".into())]), body: format!("pong:{}", req.headers.get("x-test").cloned().unwrap_or_default()).into_bytes(), ws_upgrade: None } } else { let mut body = req.body; body.resize(500_000, b'Z'); EdgeHttpRes { status: 201, headers: HashMap::from([("content-type".into(), "application/octet-stream".into())]), body, ws_upgrade: None } });
        let handle = spawn_edge_host(format!("http://127.0.0.1:{port}"), "test-edge-secret".into(), "vm-test".into(), handler);
        let t0 = std::time::Instant::now(); while !handle.is_online() && t0.elapsed() < std::time::Duration::from_secs(5) { std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert!(handle.is_online()); let _ = done_tx.send(()); srv.join().unwrap(); drop(handle);
    }

    #[cfg(feature = "p2p")]
    #[test]
    fn edge_host_ws_tunnel_roundtrip_and_chunking() {
        use serde_json::{json, Value};
        use std::io::{BufRead, BufReader, Read, Write};
        fn srv_send(s: &mut std::net::TcpStream, txt: &str) {
            let (b, mut f) = (txt.as_bytes(), vec![0x81u8]);
            if b.len() < 126 { f.push(b.len() as u8); } else if b.len() <= 65535 { f.push(126); f.extend_from_slice(&(b.len() as u16).to_be_bytes()); } else { f.push(127); f.extend_from_slice(&(b.len() as u64).to_be_bytes()); }
            f.extend_from_slice(b); s.write_all(&f).unwrap(); s.flush().unwrap();
        }
        fn srv_recv(r: &mut impl Read) -> Value {
            let mut h = [0u8; 2]; r.read_exact(&mut h).unwrap();
            let len: usize = match h[1] & 0x7f { 126 => { let mut b = [0u8; 2]; r.read_exact(&mut b).unwrap(); u16::from_be_bytes(b) as usize } 127 => { let mut b = [0u8; 8]; r.read_exact(&mut b).unwrap(); u64::from_be_bytes(b) as usize } n => n as usize };
            let mut mask = [0u8; 4]; r.read_exact(&mut mask).unwrap(); let mut data = vec![0u8; len]; r.read_exact(&mut data).unwrap();
            for (i, b) in data.iter_mut().enumerate() { *b ^= mask[i & 3]; }
            serde_json::from_slice(&data).unwrap()
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap(); let mut rd = BufReader::new(stream.try_clone().unwrap());
            let (mut req_line, mut ws_key) = (String::new(), String::new());
            rd.read_line(&mut req_line).unwrap();
            loop { let mut l = String::new(); rd.read_line(&mut l).unwrap(); if l.trim().is_empty() { break; } if let Some((k, v)) = l.split_once(':') { if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); } } }
            stream.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", ws_accept_key(&ws_key)).as_bytes()).unwrap(); stream.flush().unwrap();
            // 1. Rejected upgrade -> 401
            srv_send(&mut stream, &json!({ "type": "ws_open", "id": "t-bad", "path": "/phone/device", "headers": {} }).to_string());
            let r_bad = srv_recv(&mut rd); assert_eq!((r_bad["type"].as_str(), r_bad["id"].as_str(), r_bad["status"].as_u64()), (Some("ws_open_res"), Some("t-bad"), Some(401)));
            // 2. Accepted upgrade -> 101 + inline & chunked roundtrip
            srv_send(&mut stream, &json!({ "type": "ws_open", "id": "t-ok", "path": "/phone/device", "headers": { "authorization": "Bearer ok" } }).to_string());
            let r_ok = srv_recv(&mut rd); assert_eq!((r_ok["type"].as_str(), r_ok["id"].as_str(), r_ok["status"].as_u64()), (Some("ws_open_res"), Some("t-ok"), Some(101)));
            srv_send(&mut stream, &json!({ "type": "ws_msg", "id": "t-ok", "data": "ping-phone" }).to_string());
            let m1 = srv_recv(&mut rd); assert_eq!((m1["type"].as_str(), m1["id"].as_str(), m1["data"].as_str()), (Some("ws_msg"), Some("t-ok"), Some("echo:ping-phone")));
            // Large chunked inbound -> large chunked outbound
            let big = "X".repeat(400_000);
            srv_send(&mut stream, &json!({ "type": "ws_msg_start", "id": "t-ok" }).to_string());
            srv_send(&mut stream, &json!({ "type": "ws_msg_chunk", "id": "t-ok", "data_b64": crate::b64::encode(&big.as_bytes()[..200_000]) }).to_string());
            srv_send(&mut stream, &json!({ "type": "ws_msg_chunk", "id": "t-ok", "data_b64": crate::b64::encode(&big.as_bytes()[200_000..]) }).to_string());
            srv_send(&mut stream, &json!({ "type": "ws_msg_end", "id": "t-ok" }).to_string());
            let st = srv_recv(&mut rd); assert_eq!((st["type"].as_str(), st["id"].as_str()), (Some("ws_msg_start"), Some("t-ok")));
            let mut out = Vec::new();
            loop { let f = srv_recv(&mut rd); match f["type"].as_str().unwrap_or("") { "ws_msg_chunk" => out.extend_from_slice(&crate::b64::decode(f["data_b64"].as_str().unwrap()).unwrap()), "ws_msg_end" => break, o => panic!("unexpected {o}") } }
            assert_eq!(out.len(), 400_005); assert!(out.starts_with(b"echo:"));
            srv_send(&mut stream, &json!({ "type": "ws_close", "id": "t-ok" }).to_string());
        });
        let handler = std::sync::Arc::new(|req: EdgeHttpReq| {
            if req.headers.get("authorization").map(String::as_str) != Some("Bearer ok") {
                return EdgeHttpRes { status: 401, headers: HashMap::from([("content-type".into(), "application/json".into())]), body: br#"{"error":"Invalid iPhone key."}"#.to_vec(), ws_upgrade: None };
            }
            EdgeHttpRes { status: 101, headers: HashMap::new(), body: Vec::new(), ws_upgrade: Some(Box::new(|b: EdgeWsBridge| { std::thread::spawn(move || { while let Ok(m) = b.rx.recv() { if b.tx.send(format!("echo:{m}")).is_err() { break; } } }); })) }
        });
        let handle = spawn_edge_host(format!("http://127.0.0.1:{port}"), "tok".into(), "vm-ws".into(), handler);
        srv.join().unwrap(); drop(handle);
    }
}
