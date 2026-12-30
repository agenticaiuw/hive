use super::*;
use crate::link;
use crate::wda::{wda_timeout, DOWN, UNRESPONSIVE};
use std::time::{Duration, Instant};

#[test]
fn parses_phone_ui_tree_redacts_secure_and_filters() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?><AppiumAUT>
        <XCUIElementTypeApplication name="Settings" label="Settings" value="" enabled="true" visible="true" x="0" y="0" width="390" height="844">
            <XCUIElementTypeSearchField name="Search" label="Search" value="Wi&amp;Fi" enabled="true" visible="true" x="16" y="100" width="358" height="36"/>
            <XCUIElementTypeSecureTextField name="Password" label="Password" value="topsecret" enabled="true" visible="true" x="16" y="150" width="358" height="40"/>
            <XCUIElementTypeButton name="Continue" label="Continue" value="" enabled="true" visible="true" x="100" y="220" width="190" height="44"/>
            <XCUIElementTypeButton name="Hidden" label="Hidden" value="" enabled="true" visible="false" x="0" y="0" width="50" height="50"/>
        </XCUIElementTypeApplication></AppiumAUT>"#;
    let elems = parse_ui_tree(xml);
    assert_eq!(elems.len(), 3);
    assert_eq!(
        (elems[0].role.as_str(), elems[0].value.as_str(), elems[0].cx, elems[0].cy),
        ("searchfield", "Wi&Fi", 195, 118)
    );
    assert_eq!((elems[1].role.as_str(), elems[1].value.as_str()), ("securetextfield", ""));
    assert_eq!((elems[2].label.as_str(), elems[2].cx, elems[2].cy), ("Continue", 195, 242));
    let filtered = format_ui_tree("com.apple.Preferences", &elems, "continue");
    assert!(
        filtered.contains("1 matching \"continue\" (of 3 cached)")
            && filtered.contains("[2] button \"Continue\" @(195,242)")
            && !filtered.contains("topsecret")
    );
}

#[test]
fn screenshot_detects_jpeg_png_survives_size_failure_and_alive_ping_not_evicted() {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    png.extend_from_slice(&786u32.to_be_bytes());
    png.extend_from_slice(&1704u32.to_be_bytes());
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F', 0xFF, 0xE2, 0x00, 0x06, 0, 0, 0, 0, 0xFF, 0xC0, 0x00, 0x0B, 8];
    jpg.extend_from_slice(&852u16.to_be_bytes());
    jpg.extend_from_slice(&393u16.to_be_bytes());
    jpg.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
    assert_eq!((detect_image(&png), detect_image(&jpg)), (("image/png", Some(786)), ("image/jpeg", Some(393))));
    let _guard = link::TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let changes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c2 = changes.clone();
    link::set_on_change(std::sync::Arc::new(move || { c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }));
    let ((in_tx, in_rx), (out_tx, out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
    link::device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_millis(40), Duration::from_secs(5));
    assert!(changes.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    let _ = out_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (jpg_b64, png_b64) = (hive_protocol::b64::encode(&jpg), hive_protocol::b64::encode(&png));
    let (j2, p2, stop) = (jpg_b64.clone(), png_b64.clone(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let stop2 = stop.clone();
    let h = std::thread::spawn(move || {
        let mut shot_n = 0;
        while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok(raw) = out_rx.recv_timeout(Duration::from_millis(50)) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
            if !v["ping"].is_null() { let _ = in_tx.send(json!({"pong": v["ping"]}).to_string()); continue; }
            let Some(id) = v["id"].as_str() else { continue };
            match v["path"].as_str().unwrap_or("") {
                "/screenshot" if shot_n == 0 => { shot_n = 1; let _ = in_tx.send(json!({"id": id, "status": 200, "body": json!({"value": &j2}).to_string()}).to_string()); }
                "/screenshot" if shot_n == 1 => { shot_n = 2; let _ = in_tx.send(json!({"id": id, "status": 200, "body": json!({"value": &p2}).to_string()}).to_string()); }
                "/status" if shot_n == 1 => { let _ = in_tx.send(json!({"id": id, "status": 500, "body": "{\"error\":\"busy\"}"}).to_string()); }
                "/status" => { let _ = in_tx.send(json!({"id": id, "status": 200, "body": "{\"sessionId\":\"s1\",\"value\":{\"ready\":true}}"}).to_string()); }
                "/session/s1/window/size" => { let _ = in_tx.send(json!({"id": id, "status": 200, "body": "{\"value\":{\"width\":393,\"height\":852}}"}).to_string()); }
                _ => {}
            }
        }
        drop(in_tx);
    });
    let p = Phone::new(std::env::temp_dir());
    assert_eq!(p.screenshot().unwrap(), format!("data:image/jpeg;base64,{jpg_b64}"));
    assert!(p.scale.lock().unwrap().is_none());
    assert_eq!(p.screenshot().unwrap(), format!("data:image/png;base64,{png_b64}"));
    assert_eq!(*p.scale.lock().unwrap(), Some(2.0));
    // Slow call while pong advances rx_seq must time out WITHOUT evicting link.
    assert_eq!(link::call_timeout("GET", "/screenshot", "", Duration::from_millis(160)).unwrap_err(), "phone request timed out");
    assert!(link::connected());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    h.join().unwrap();
    let t0 = Instant::now();
    while link::connected() && t0.elapsed() < Duration::from_secs(2) { std::thread::sleep(Duration::from_millis(10)); }
    assert!(!link::connected());
}

#[test]
fn hung_wda_request_times_out_within_budget_and_evicts_unresponsive_link() {
    const _: () = assert!(TIMEOUT_FAST <= 15 && TIMEOUT_ACTION <= 15 && TIMEOUT_SCREENSHOT <= 20);
    let _guard = link::TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let ((_in_tx, in_rx), (out_tx, out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
    link::device_bridge_with_timeouts(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "dev".into(), 0, Duration::from_secs(5), Duration::from_secs(30));
    assert!(link::connected());
    let _ = out_rx.recv_timeout(Duration::from_secs(2)).unwrap(); // initial {"update":null}
    let t0 = Instant::now();
    let err = wda_timeout("/screenshot", "GET", None, Duration::from_millis(120)).unwrap_err();
    assert!(t0.elapsed() < Duration::from_secs(1) && err == UNRESPONSIVE, "unexpected timeout result: {:?} ({err})", t0.elapsed());
    assert!(!link::connected(), "unresponsive link with zero traffic must be evicted on timeout");
    // Subsequent phone tool call fails immediately as offline instead of hanging again.
    let p = Phone::new(std::env::temp_dir());
    let t1 = Instant::now();
    let err2 = p.call("phone_input", &json!({"action": "read"})).unwrap_err();
    assert!(t1.elapsed() < Duration::from_millis(50) && err2 == DOWN, "expected immediate offline error, got: {err2}");
}
