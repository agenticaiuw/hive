use super::*;
use crate::{db::Db, hive::Engine};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn test_hive() -> (Arc<Hive>, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("hive-edge-test-{}-{}", std::process::id(), now()));
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into());
    let tok = "test-edge-bearer-token";
    hive.db.run("insert into tokens(hash, node, at) values(?, 'test', ?)", args!(crate::api::hash(tok), now()));
    (hive, tok.into(), dir)
}

fn req(method: &str, path: &str, tok: &str, body: Value) -> Req {
    let mut headers = HashMap::new();
    headers.insert("host".into(), "127.0.0.1:8790".into());
    headers.insert("authorization".into(), format!("Bearer {tok}"));
    let raw = if body.is_null() { Vec::new() } else { body.to_string().into_bytes() };
    Req { method: method.into(), path: path.into(), query: Default::default(), headers, body: raw, peer: "127.0.0.1".into() }
}

#[test]
fn edge_config_status_redacts_secrets_and_persists_in_objects() {
    let (hive, tok, dir) = test_hive();
    let r0 = crate::api::handle(&hive, req("GET", "/api/edge/status", &tok, Value::Null));
    assert_eq!(r0.status, 200);
    let st0: Value = serde_json::from_slice(&r0.body).unwrap();
    assert_eq!((st0["transport"].as_str(), st0["ready"].as_bool(), st0["tunnel_online"].as_bool()), (Some("localhost"), Some(false), Some(false)));
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"worker_url": "ftp://bad.invalid"}))).status, 400);
    let r1 = crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": "https://hive-edge.example.workers.dev/", "edge_token": "super-secret-edge-token", "cf_account_id": "acc-123", "cf_api_token": "super-secret-cf-token"})));
    assert_eq!(r1.status, 200);
    let raw_txt = String::from_utf8_lossy(&r1.body);
    assert!(!raw_txt.contains("super-secret-edge-token") && !raw_txt.contains("super-secret-cf-token"), "secrets must never leak");
    let st1: Value = serde_json::from_slice(&r1.body).unwrap();
    assert_eq!((st1["config"]["worker_url"].as_str(), st1["config"]["has_edge_token"].as_bool(), st1["config"]["has_cf_api_token"].as_bool(), st1["status"]["transport"].as_str(), st1["status"]["ready"].as_bool()), (Some("https://hive-edge.example.workers.dev"), Some(true), Some(true), Some("cloudflare_edge"), Some(true)));
    assert!(hive.db.get("select kind from objects where kind='edge_config' limit 1", &[]).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edge_publish_and_portable_export_roundtrip_against_mock_worker() {
    let (hive, tok, dir) = test_hive();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
        while let Ok(n) = stream.read(&mut ch) { if n == 0 { break; } buf.extend_from_slice(&ch[..n]); if buf.ends_with(b"}") { break; } }
        let req_txt = String::from_utf8_lossy(&buf); assert!(req_txt.contains("POST /api/publish HTTP/1.1") && req_txt.contains("Authorization: Bearer mock-edge-tok"));
        let body = r#"{"ok":true,"slug":"quiz-live","version":3,"url":"/app/quiz-live","ws_url":"/app/quiz-live/ws","export_url":"/api/export/quiz-live"}"#;
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
    });
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{}", addr.port()), "edge_token": "mock-edge-tok"}))).status, 200);
    let pub_res = crate::api::handle(&hive, req("POST", "/api/edge/publish", &tok, json!({"slug": "quiz-live", "title": "Quiz Live", "description": "Classroom quiz", "html": "<!doctype html><html><head><title>Quiz</title></head><body><h1>Live Quiz</h1></body></html>", "state": {"question": 1}})));
    srv.join().unwrap();
    assert_eq!(pub_res.status, 200);
    let pub_v: Value = serde_json::from_slice(&pub_res.body).unwrap();
    assert_eq!((pub_v["ok"].as_bool(), pub_v["url"].as_str(), pub_v["ws_url"].as_str()), (Some(true), Some(format!("http://127.0.0.1:{}/app/quiz-live", addr.port()).as_str()), Some(format!("ws://127.0.0.1:{}/app/quiz-live/ws", addr.port()).as_str())));
    let exp_res = crate::api::handle(&hive, req("GET", "/api/edge/export/quiz-live", &tok, Value::Null));
    assert_eq!(exp_res.status, 200);
    let exp_v: Value = serde_json::from_slice(&exp_res.body).unwrap();
    assert_eq!((exp_v["format"].as_str(), exp_v["zero_lock_in"].as_bool()), (Some("hive-portable-app-v1"), Some(true)));
    for f in ["index.html", "state.json", "server.mjs", "package.json", "Dockerfile", "README.md"] { assert!(exp_v["files"][f].as_str().is_some_and(|x| !x.is_empty()), "missing {f}"); }
    assert!(exp_v["files"]["state.json"].as_str().unwrap().contains("\"question\": 1"));
    let cat = crate::hive::settings_catalog::catalog(&hive);
    assert_eq!(cat["settings"].as_array().unwrap().iter().find(|x| x["key"] == "cloudflare_edge_enabled").unwrap()["current"], json!(true));
    assert_eq!(crate::hive::settings_catalog::apply_setting(&hive, &json!({"key": "cloudflare_edge_enabled", "value": false})).unwrap()["value"], json!(false));
    let files_dir = dir.join("files");
    std::fs::create_dir_all(&files_dir).unwrap(); std::fs::write(files_dir.join("verify-proof.png"), b"PNGDATA").unwrap();
    let direct_res = crate::api::handle(&hive, req("GET", "/api/files/verify-proof.png", &tok, Value::Null));
    assert_eq!((direct_res.status, direct_res.body.as_slice()), (200, &b"PNGDATA"[..]));
    assert_eq!(crate::api::handle(&hive, req("GET", "/api/files/..%2Fsecret.txt", &tok, Value::Null)).status, 404);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edge_tunnel_connects_and_forwards_api_on_config_save() {
    let (hive, tok, dir) = test_hive();
    let h = hive.clone();
    start_tunnel(hive.clone(), Arc::new(move |r| crate::api::handle(&h, r)));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let api_tok = tok.clone();
    let srv = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut rd = BufReader::new(stream.try_clone().unwrap());
        let (mut first, mut ws_key, mut auth) = (String::new(), String::new(), String::new());
        rd.read_line(&mut first).unwrap();
        loop {
            let mut l = String::new(); rd.read_line(&mut l).unwrap();
            if l.trim().is_empty() { break; }
            if let Some((k, v)) = l.split_once(':') {
                if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); }
                if k.trim().eq_ignore_ascii_case("authorization") { auth = v.trim().into(); }
            }
        }
        assert_eq!(auth, "Bearer live-tunnel-tok");
        let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", hive_protocol::p2p::ws_accept_key(&ws_key));
        stream.write_all(resp.as_bytes()).unwrap(); stream.flush().unwrap();
        let frame = json!({"type":"http_req","id":"q1","method":"GET","path":"/api/edge/status","headers":{"authorization":format!("Bearer {api_tok}")},"body_b64":""}).to_string();
        let b = frame.as_bytes();
        let mut out = vec![0x81u8];
        if b.len() < 126 { out.push(b.len() as u8); } else { out.push(126); out.extend_from_slice(&(b.len() as u16).to_be_bytes()); }
        out.extend_from_slice(b); stream.write_all(&out).unwrap(); stream.flush().unwrap();
        let mut hdr = [0u8; 2]; rd.read_exact(&mut hdr).unwrap();
        let len: usize = match hdr[1] & 0x7f { 126 => { let mut x = [0u8; 2]; rd.read_exact(&mut x).unwrap(); u16::from_be_bytes(x) as usize } n => n as usize };
        let mut mask = [0u8; 4]; rd.read_exact(&mut mask).unwrap();
        let mut data = vec![0u8; len]; rd.read_exact(&mut data).unwrap();
        for (i, byte) in data.iter_mut().enumerate() { *byte ^= mask[i & 3]; }
        let res: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!((res["type"].as_str(), res["id"].as_str(), res["status"].as_u64()), (Some("http_res"), Some("q1"), Some(200)));
        let body: Value = serde_json::from_slice(&hive_protocol::b64::decode(res["body_b64"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!((body["ok"].as_bool(), body["tunnel_online"].as_bool()), (Some(true), Some(true)));
    });
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "live-tunnel-tok"}))).status, 200);
    srv.join().unwrap();
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": false}))).status, 200);
    assert!(!tunnel_online(&hive.db));
    tunnel_mgr().lock().unwrap().remove(&db_key(&hive.db));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edge_tunnel_gzips_large_compressible_responses() {
    let raw = json!({"ok": true, "items": (0..120).map(|i| json!({"id": i, "title": format!("Item #{i}")})).collect::<Vec<_>>()}).to_string();
    let (mut h, mut b) = (HashMap::from([("content-type".into(), "application/json".into())]), raw.as_bytes().to_vec());
    maybe_gzip_edge_res(200, &mut h, &mut b);
    assert!(h.get("x-hive-edge-gzip").map(String::as_str) == Some("1") && b.len() + 64 < raw.len());
    let mut out = String::new();
    flate2::read::GzDecoder::new(b.as_slice()).read_to_string(&mut out).unwrap();
    assert_eq!(out, raw);
    let (mut sh, mut sb) = (HashMap::from([("content-type".into(), "image/png".into())]), vec![b'A'; 4096]);
    maybe_gzip_edge_res(200, &mut sh, &mut sb);
    assert!(!sh.contains_key("x-hive-edge-gzip") && sb.len() == 4096);
}

#[test]
fn edge_tunnel_relays_phone_device_ws_auth_and_disconnect() {
    let _guard = crate::hive::PHONE_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let (hive, tok, dir) = test_hive();
    let phone_tok = "valid-phone-token-0123456789abcdef0123456789abcdef";
    std::fs::write(dir.join("phone-token"), phone_tok).unwrap();
    let h = hive.clone();
    start_tunnel(hive.clone(), Arc::new(move |r| crate::api::handle(&h, r)));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let p_tok = phone_tok.to_string();
    let srv = std::thread::spawn(move || {
        fn send_txt(s: &mut std::net::TcpStream, txt: &str) {
            let (b, mut out) = (txt.as_bytes(), vec![0x81u8]);
            if b.len() < 126 { out.push(b.len() as u8); } else { out.push(126); out.extend_from_slice(&(b.len() as u16).to_be_bytes()); }
            out.extend_from_slice(b); s.write_all(&out).unwrap(); s.flush().unwrap();
        }
        fn recv_json(rd: &mut impl Read) -> Value {
            let mut hdr = [0u8; 2]; rd.read_exact(&mut hdr).unwrap();
            let len: usize = match hdr[1] & 0x7f { 126 => { let mut x = [0u8; 2]; rd.read_exact(&mut x).unwrap(); u16::from_be_bytes(x) as usize } 127 => { let mut x = [0u8; 8]; rd.read_exact(&mut x).unwrap(); u64::from_be_bytes(x) as usize } n => n as usize };
            let mut mask = [0u8; 4]; rd.read_exact(&mut mask).unwrap();
            let mut data = vec![0u8; len]; rd.read_exact(&mut data).unwrap();
            for (i, byte) in data.iter_mut().enumerate() { *byte ^= mask[i & 3]; }
            serde_json::from_slice(&data).unwrap()
        }
        let (mut stream, _) = listener.accept().unwrap();
        let mut rd = BufReader::new(stream.try_clone().unwrap());
        let (mut first, mut ws_key) = (String::new(), String::new());
        rd.read_line(&mut first).unwrap();
        loop {
            let mut l = String::new(); rd.read_line(&mut l).unwrap();
            if l.trim().is_empty() { break; }
            if let Some((k, v)) = l.split_once(':') {
                if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); }
            }
        }
        let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", hive_protocol::p2p::ws_accept_key(&ws_key));
        stream.write_all(resp.as_bytes()).unwrap(); stream.flush().unwrap();

        // 1. Unauthorized /phone/device -> 401 "Invalid iPhone key."
        send_txt(&mut stream, &json!({"type":"ws_open","id":"bad-1","path":"/phone/device","headers":{}}).to_string());
        let bad = recv_json(&mut rd);
        assert_eq!((bad["type"].as_str(), bad["id"].as_str(), bad["status"].as_u64()), (Some("ws_open_res"), Some("bad-1"), Some(401)));
        let bad_body = String::from_utf8(hive_protocol::b64::decode(bad["body_b64"].as_str().unwrap()).unwrap()).unwrap();
        assert!(bad_body.contains("Invalid iPhone key."), "unexpected 401 body: {bad_body}");
        assert!(!hive_protocol::phone::connected());

        // 2. Valid /phone/device -> 101 + hive_protocol::phone::connected() == true + initial update frame
        send_txt(&mut stream, &json!({"type":"ws_open","id":"ok-1","path":"/phone/device","headers":{"authorization":format!("Bearer {p_tok}"),"x-hive-version":"dev","x-hive-build":"7"}}).to_string());
        let ok = recv_json(&mut rd);
        assert_eq!((ok["type"].as_str(), ok["id"].as_str(), ok["status"].as_u64()), (Some("ws_open_res"), Some("ok-1"), Some(101)));
        assert!(hive_protocol::phone::connected(), "phone must be connected immediately once 101 is returned");
        let upd = recv_json(&mut rd);
        assert_eq!((upd["type"].as_str(), upd["id"].as_str()), (Some("ws_msg"), Some("ok-1")));
        assert_eq!(serde_json::from_str::<Value>(upd["data"].as_str().unwrap()).unwrap(), json!({"update": null}));

        // 3. Clean disconnect -> hive_protocol::phone::connected() returns false immediately
        send_txt(&mut stream, &json!({"type":"ws_close","id":"ok-1"}).to_string());
        let t0 = std::time::Instant::now();
        while hive_protocol::phone::connected() && t0.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hive_protocol::phone::connected(), "phone must disconnect cleanly on ws_close");
    });
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "phone-relay-tok"}))).status, 200);
    srv.join().unwrap();
    assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": false}))).status, 200);
    tunnel_mgr().lock().unwrap().remove(&db_key(&hive.db));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn call_node_waits_briefly_for_phone_rebind_and_errors_when_offline() {
    let _guard = crate::hive::PHONE_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    assert!(!hive_protocol::phone::connected());
    let (hive, _, dir) = test_hive();
    let node = json!({"id": crate::hive::PHONE_ID, "kind": "phone", "name": "iPhone"});
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values(?,'phone','iPhone','','[]',0,'1')", args!(crate::hive::PHONE_ID));

    let ((in_tx, in_rx), (out_tx, _out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
    let h_bg = hive.clone();
    let rebind = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        hive_protocol::phone::device_bridge(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "1.2.4".into(), 99);
        let c = h_bg.wait_until(2_000, || h_bg.db.get("select id from calls where node=? and status='queued' order by id desc limit 1", args!(crate::hive::PHONE_ID))).unwrap();
        h_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"text": "ok-rebound"}).to_string(), c["id"].clone()));
        h_bg.bump();
    });
    let t_ok = std::time::Instant::now();
    let ok = hive.call_node(&node, "phone_screenshot", &json!({}), 1, 5).unwrap();
    rebind.join().unwrap();
    assert_eq!(ok["text"], "ok-rebound");
    assert!(t_ok.elapsed() < Duration::from_millis(2_500));

    drop(in_tx);
    let t0 = std::time::Instant::now();
    while hive_protocol::phone::connected() && t0.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!hive_protocol::phone::connected());
    let t_err = std::time::Instant::now();
    let err = hive.call_node(&node, "phone_screenshot", &json!({}), 1, 5).unwrap_err();
    assert_eq!(err, "The iPhone is offline. Open Hive Phone first.");
    assert!(t_err.elapsed() >= Duration::from_millis(2_800));
    let _ = std::fs::remove_dir_all(&dir);
}
