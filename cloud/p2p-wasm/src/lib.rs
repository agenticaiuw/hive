//! Browser extension Iroh P2P client compiled to WebAssembly (`ALPN = b"hive/http/1"`).
use iroh::{
    endpoint::{presets, Connection},
    Endpoint, EndpointId, SecretKey,
};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

const ALPN: &[u8] = b"hive/http/1";

struct State {
    endpoint: Endpoint,
    conns: HashMap<String, Connection>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if !s.is_ascii() || s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[wasm_bindgen]
pub async fn init(secret_hex: String) -> Result<String, JsValue> {
    if STATE.with(|s| s.borrow().is_some()) {
        return Ok(secret_hex);
    }
    let key = hex_decode_32(&secret_hex)
        .map(|b| SecretKey::from_bytes(&b))
        .unwrap_or_else(SecretKey::generate);
    let saved_hex = hex_encode(&key.to_bytes());
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(key)
        .bind()
        .await
        .map_err(|e| JsValue::from_str(&format!("P2P start failed: {e}")))?;
    STATE.with(|s| {
        *s.borrow_mut() = Some(State { endpoint, conns: HashMap::new() });
    });
    Ok(saved_hex)
}

async fn get_connection(id_str: &str) -> Result<Connection, String> {
    let existing = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .and_then(|st| st.conns.get(id_str).filter(|c| c.close_reason().is_none()).cloned())
    });
    if let Some(conn) = existing {
        return Ok(conn);
    }
    let endpoint = STATE
        .with(|s| s.borrow().as_ref().map(|st| st.endpoint.clone()))
        .ok_or_else(|| "P2P endpoint not initialized".to_string())?;
    let remote: EndpointId = id_str.parse().map_err(|e| format!("Invalid Hive server ID: {e}"))?;
    let conn = endpoint
        .connect(remote, ALPN)
        .await
        .map_err(|e| format!("Couldn't connect to Hive Server: {e}"))?;
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.conns.insert(id_str.to_string(), conn.clone());
        }
    });
    Ok(conn)
}

fn drop_connection(id_str: &str) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.conns.remove(id_str);
        }
    });
}

fn build_http_request(method: &str, path: &str, headers_json: &str, body: &str) -> Vec<u8> {
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: hive\r\nConnection: close\r\n");
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(headers_json) {
        for (k, v) in map {
            let kl = k.to_ascii_lowercase();
            if matches!(kl.as_str(), "host" | "connection" | "content-length") {
                continue;
            }
            if let Some(vs) = v.as_str() {
                head.push_str(&format!("{k}: {vs}\r\n"));
            }
        }
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

fn parse_http_response(raw: &[u8]) -> Result<Value, String> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response from Hive Server".to_string())?;
    let head = std::str::from_utf8(&raw[..sep]).map_err(|e| e.to_string())?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("Empty HTTP response")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("Invalid HTTP status line")?;
    let mut headers = serde_json::Map::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), json!(v.trim()));
        }
    }
    let body = String::from_utf8_lossy(&raw[sep + 4..]).into_owned();
    Ok(json!({ "status": status, "headers": headers, "body": body }))
}

#[wasm_bindgen]
pub async fn fetch_p2p(
    endpoint_id: String,
    method: String,
    path: String,
    headers_json: String,
    body: String,
) -> Result<String, JsValue> {
    let id = endpoint_id.trim().to_ascii_lowercase();
    let req_bytes = build_http_request(&method, &path, &headers_json, &body);
    let mut last_err = String::new();
    for attempt in 0..2 {
        let conn = match get_connection(&id).await {
            Ok(c) => c,
            Err(e) => {
                last_err = e;
                drop_connection(&id);
                if attempt == 1 {
                    return Err(JsValue::from_str(&last_err));
                }
                continue;
            }
        };
        let (mut send, mut recv) = match conn.open_bi().await {
            Ok(pair) => pair,
            Err(e) => {
                last_err = format!("P2P stream failed: {e}");
                drop_connection(&id);
                if attempt == 1 {
                    return Err(JsValue::from_str(&last_err));
                }
                continue;
            }
        };
        if let Err(e) = send.write_all(&req_bytes).await {
            last_err = format!("P2P write failed: {e}");
            drop_connection(&id);
            if attempt == 1 {
                return Err(JsValue::from_str(&last_err));
            }
            continue;
        }
        let _ = send.finish();
        let raw = match recv.read_to_end(32 << 20).await {
            Ok(b) => b,
            Err(e) => {
                last_err = format!("P2P read failed: {e}");
                drop_connection(&id);
                if attempt == 1 {
                    return Err(JsValue::from_str(&last_err));
                }
                continue;
            }
        };
        let parsed = parse_http_response(&raw).map_err(|e| JsValue::from_str(&e))?;
        return Ok(parsed.to_string());
    }
    Err(JsValue::from_str(&last_err))
}
