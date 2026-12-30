use super::*;
use crate::ws_frame::parse;
use std::io::{Read, Write};

#[test]
fn accepts_the_rfc_example() {
    assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn passes_calls_to_the_phone_and_back() {
    let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || device(l.accept().unwrap().0, "dev".into(), 0));
    let mut phone = TcpStream::connect(addr).unwrap();
    phone.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    while !connected() {
        std::thread::sleep(Duration::from_millis(10));
    }
    let read = |p: &mut TcpStream| {
        let mut b = Vec::new();
        let mut c = [0u8; 4096];
        loop {
            let n = p.read(&mut c).unwrap();
            b.extend_from_slice(&c[..n]);
            if let Some(f) = parse(&b).unwrap() {
                return f;
            }
        }
    };
    let send = |p: &mut TcpStream, op: u8, data: &[u8]| {
        let m = [9u8, 8, 7, 6];
        let mut f = vec![0x80 | op, 0x80 | 126];
        f.extend((data.len() as u16).to_be_bytes());
        f.extend(m);
        f.extend(data.iter().enumerate().map(|(k, x)| x ^ m[k % 4]));
        p.write_all(&f).unwrap()
    };
    let (_, op, update, _) = read(&mut phone);
    assert_eq!((op, serde_json::from_slice::<Value>(&update).unwrap()), (1, json!({"update": null})));
    let caller = std::thread::spawn(|| call("GET", "/status", "", 5));
    let (_, op, asked, _) = read(&mut phone);
    let asked: Value = serde_json::from_slice(&asked).unwrap();
    assert_eq!((op, asked["path"].as_str()), (1, Some("/status")));
    send(
        &mut phone,
        1,
        json!({ "id": asked["id"], "status": 200, "body": "{\"value\":{\"ready\":true}}" })
            .to_string()
            .as_bytes(),
    );
    assert_eq!(caller.join().unwrap().unwrap(), (200, "{\"value\":{\"ready\":true}}".to_string()));
    send(&mut phone, 9, b"hi");
    assert_eq!(read(&mut phone).1, 10);
    drop(phone);
    let t0 = Instant::now();
    while connected() && t0.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!connected());
}

#[test]
fn device_bridge_connects_roundtrips_and_disconnects_cleanly() {
    let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let ((in_tx, in_rx), (out_tx, out_rx)) = (channel::<String>(), channel::<String>());
    device_bridge(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0);
    assert!(connected(), "connected() must be true immediately after device_bridge registers");
    let first: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(first, json!({"update": null}));
    let caller = std::thread::spawn(|| call("GET", "/status", "", 5));
    let asked: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!((asked["method"].as_str(), asked["path"].as_str()), (Some("GET"), Some("/status")));
    in_tx
        .send(json!({ "id": asked["id"], "status": 200, "body": "{\"value\":{\"ready\":true}}" }).to_string())
        .unwrap();
    assert_eq!(caller.join().unwrap().unwrap(), (200, "{\"value\":{\"ready\":true}}".to_string()));
    // Chunked multi-frame response reassembly (keeps large screenshots/trees below Edge 1 MiB frame limits).
    let caller2 = std::thread::spawn(|| call("GET", "/screenshot", "", 5));
    let asked2: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    in_tx.send(json!({ "id": asked2["id"], "status": 200, "chunk_idx": 1, "chunk_total": 2, "chunk": "WORLD\"}" }).to_string()).unwrap();
    in_tx.send(json!({ "id": asked2["id"], "status": 200, "chunk_idx": 0, "chunk_total": 2, "chunk": "{\"value\":\"HELLO_" }).to_string()).unwrap();
    assert_eq!(caller2.join().unwrap().unwrap(), (200, "{\"value\":\"HELLO_WORLD\"}".to_string()));
    drop(in_tx);
    let t0 = Instant::now();
    while connected() && t0.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!connected(), "connected() must return to false immediately on bridge close");
}

#[test]
fn stale_tcp_and_bridge_links_ping_and_evict_when_silent() {
    let _guard = TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    // 1. Direct TCP WebSocket: sends RFC 6455 Ping (op=9), stays alive on Pong (op=10), evicts on silence.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || device_with_timeouts(l.accept().unwrap().0, "dev".into(), 0, Duration::from_millis(80), Duration::from_millis(450)));
    let mut phone = TcpStream::connect(addr).unwrap();
    phone.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    while !connected() { std::thread::sleep(Duration::from_millis(5)); }
    let (mut buf, mut c) = (Vec::new(), [0u8; 4096]);
    let mut next_frame = |p: &mut TcpStream| loop {
        if let Some((_, op, data, used)) = parse(&buf).unwrap() { buf.drain(..used); return (op, data); }
        let n = p.read(&mut c).unwrap(); assert!(n > 0); buf.extend_from_slice(&c[..n]);
    };
    assert_eq!(next_frame(&mut phone).0, 1); // initial {"update":null}
    let (ping_op, payload) = next_frame(&mut phone);
    assert_eq!(ping_op, 9, "server must send periodic WebSocket Ping frames");
    let m = [1u8, 2, 3, 4];
    let mut pong = vec![0x80 | 10, 0x80 | (payload.len() as u8)];
    pong.extend(m); pong.extend(payload.iter().enumerate().map(|(k, x)| x ^ m[k % 4]));
    phone.write_all(&pong).unwrap();
    std::thread::sleep(Duration::from_millis(120));
    assert!(connected(), "fresh pong must keep TCP link connected");
    let t0 = Instant::now();
    while connected() && t0.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(15)); }
    assert!(!connected(), "stale TCP link with no pong past timeout must be evicted");
    drop(phone);
    // 2. Cloudflare Edge bridge: sends JSON ping, stays alive on pong, evicts + closes outbound on silence.
    let ((in_tx, in_rx), (out_tx, out_rx)) = (channel::<String>(), channel::<String>());
    device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_millis(80), Duration::from_millis(450));
    assert_eq!(serde_json::from_str::<Value>(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap(), json!({"update": null}));
    let ping: Value = serde_json::from_str(&out_rx.recv_timeout(Duration::from_secs(2)).unwrap()).unwrap();
    assert!(ping["ping"].is_u64(), "bridge must send periodic ping keepalive: {ping}");
    in_tx.send(json!({"pong": ping["ping"]}).to_string()).unwrap();
    std::thread::sleep(Duration::from_millis(120));
    assert!(connected(), "pong reply must keep Edge bridge link alive");
    let t1 = Instant::now();
    while connected() && t1.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(15)); }
    assert!(!connected(), "stale Edge bridge link with no pong must be evicted");
    let closed = (0..10).any(|_| matches!(out_rx.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Disconnected)));
    assert!(closed, "evicted bridge must drop outbound channel to close Edge tunnel");
    drop(in_tx);
}

#[test]
fn reads_masked_frames_whole_or_waits() {
    let (mask, text) = ([1u8, 2, 3, 4], b"hello");
    let mut f = vec![0x81, 0x80 | 5];
    f.extend(mask);
    f.extend(text.iter().enumerate().map(|(k, x)| x ^ mask[k % 4]));
    assert_eq!(parse(&f[..6]).unwrap(), None);
    assert_eq!(parse(&f).unwrap(), Some((true, 1, text.to_vec(), f.len())));
}
