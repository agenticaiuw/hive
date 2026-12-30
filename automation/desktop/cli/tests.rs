use super::{browser_bridge, daemon, local, wait_inbox};
use std::path::Path;

#[test]
fn self_install_only_runs_for_download_and_dmg_sources() {
    let home = "/Users/you";
    for p in ["/Volumes/Install Hive/Hive.app", "/private/var/folders/xx/AppTranslocation/ABC/d/Hive.app", "/Users/you/Downloads/Hive.app", "/Users/you/Desktop/Hive.app"] {
        assert!(daemon::should_self_install(Path::new(p), home));
    }
    for p in ["/Applications/Hive.app", "/Users/you/Applications/Hive.app", "/tmp/Hive-backup.app", "/Users/you/hive/target/Hive.app"] {
        assert!(!daemon::should_self_install(Path::new(p), home));
    }
}

#[cfg(unix)]
#[test]
fn daemon_guard_replaces_stale_holder() {
    let path = std::env::temp_dir().join(format!("hive-daemon-lock-test-{}.lock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut child = std::process::Command::new("python3")
        .args(["-c", "import fcntl, os, sys, time\nf = open(sys.argv[1], 'w+')\nfcntl.flock(f, fcntl.LOCK_EX)\nf.write(f'{os.getpid()}\\n')\nf.flush()\ntime.sleep(30)\n", &path.to_string_lossy()])
        .spawn()
        .expect("spawn holder");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < end && std::fs::read_to_string(&path).ok().and_then(|s| s.trim().parse::<u32>().ok()) != Some(child.id()) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let lock = daemon::daemon_guard::acquire(&path).expect("acquire lock by terminating stale holder");
    assert!(!child.wait().expect("wait stale holder").success(), "stale holder must be terminated");
    assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), std::process::id().to_string());
    drop(lock);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn local_start_backs_up_and_restores_remote_vm_conf() {
    let dir = std::env::temp_dir().join(format!("hive-vm-backup-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let (node, bak) = (dir.join("node.json"), dir.join("node-vm-backup.json"));
    std::fs::write(&node, r#"{"server":"https://hive-edge.example.workers.dev","token":"tok-vm","id":"mac-1"}"#).unwrap();
    local::backup_remote_conf(&node, &bak);
    assert!(bak.exists(), "remote VM config must be backed up before switching local");
    std::fs::write(&node, r#"{"server":"http://127.0.0.1:8790","token":"tok-loc","id":"mac-1"}"#).unwrap();
    local::backup_remote_conf(&node, &bak);
    let restored = local::restore_remote_conf(&node, &bak).expect("restore VM conf");
    assert_eq!((restored.server.as_str(), restored.token.as_str(), bak.exists()), ("https://hive-edge.example.workers.dev", "tok-vm", false));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wait_for_inbox_dirty_wakes_immediately_on_timestamp_bump() {
    let path = std::env::temp_dir().join(format!("hive-wait-inbox-test-{}.json", std::process::id()));
    std::fs::write(&path, r#"{"sess-a":1000,"sess-b":1000}"#).unwrap();
    let p2 = path.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        std::fs::write(&p2, r#"{"sess-a":1000,"sess-b":1005}"#).unwrap();
    });
    assert_eq!(wait_inbox::wait_for_inbox_dirty_any(&path, &["sess-a".into(), "sess-b".into()], 3), Some(("sess-b".into(), 1005)));
    t.join().unwrap();
    let mut hb_calls = 0usize;
    let conflict = wait_inbox::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || { hb_calls += 1; wait_inbox::WaitHeartbeat::Conflict });
    assert_eq!((conflict, hb_calls), (wait_inbox::WaitOutcome::Conflict, 1));
    let msgs = wait_inbox::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || wait_inbox::WaitHeartbeat::Messages);
    assert_eq!(msgs, wait_inbox::WaitOutcome::Messages);
    assert_eq!(wait_inbox::classify_inbox_poll(&serde_json::json!({"ownership_transferred":true,"coordinator_conflict":true,"active_coordinator":"hive:worker","messages":[]}), true), wait_inbox::WaitHeartbeat::Transferred);
    assert_eq!(wait_inbox::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"hive:worker","messages":[]}), true), wait_inbox::WaitHeartbeat::Transferred);
    assert_eq!(wait_inbox::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"desk-1","messages":[]}), true), wait_inbox::WaitHeartbeat::Continue);
    assert_eq!(wait_inbox::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"desk-1","messages":[]}), false), wait_inbox::WaitHeartbeat::Conflict);
    let tx = wait_inbox::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || wait_inbox::WaitHeartbeat::Transferred);
    assert_eq!(tx, wait_inbox::WaitOutcome::Transferred);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn browser_bridge_guards_origins_kind_and_proxies_pair() {
    use std::io::{Read, Write};
    assert!(!browser_bridge::is_remote("http://127.0.0.1:8790") && !browser_bridge::is_remote("http://localhost:8790/"));
    assert!(browser_bridge::is_remote("https://cloud.example") && browser_bridge::is_remote("http://127.0.0.1:9999"));
    let respond = browser_bridge::respond;
    assert_eq!(respond("GET", "/health", "evil.example", None, b"", None).0, 403);
    assert_eq!(respond("GET", "/health", "127.0.0.1:9999", None, b"", None).0, 403);
    let (hs, hb, hc) = respond("GET", "/health", "127.0.0.1:8790", Some("safari-web-extension://abc"), b"", None);
    assert_eq!((hs, serde_json::from_str::<serde_json::Value>(&hb).unwrap(), hc.as_deref()), (200, serde_json::json!({"ok":true,"remote_bridge":true}), Some("safari-web-extension://abc")));
    assert_eq!(respond("GET", "/health", "localhost:8790", Some("https://evil.example"), b"", None).2, None);
    for o in ["safari-web-extension://abc", "chrome-extension://xyz", "moz-extension://123"] {
        assert_eq!((respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some(o), b"", None).0, respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some(o), b"", None).2.as_deref()), (204, Some(o)));
    }
    assert_eq!(respond("OPTIONS", "/api/pair", "127.0.0.1:8790", None, b"", None).0, 204);
    assert_eq!(respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some("https://evil.example"), b"", None).0, 403);
    assert_eq!(respond("POST", "/api/pair", "127.0.0.1:8790", Some("https://evil.example"), br#"{"kind":"browser"}"#, None).0, 403);
    assert_eq!(respond("POST", "/api/pair", "127.0.0.1:8790", Some("safari-web-extension://abc"), br#"{"kind":"mac","name":"Mac"}"#, None).0, 403);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let srv = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut buf = [0u8; 2048];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 { break; }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let hdr = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                let cl = hdr.lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                if raw.len() >= pos + 4 + cl { break; }
            }
        }
        let req = String::from_utf8_lossy(&raw).into_owned();
        let body = r#"{"token":"minted-browser-tok"}"#;
        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        req
    });
    let node = Some(hive_protocol::Conf { server: addr.clone(), token: "vm-node-tok".into(), id: "mac-1".into() });
    let (st, rb, rc) = respond("POST", "/api/pair", "localhost:8790", Some("chrome-extension://xyz"), br#"{"kind":"browser","name":"Chrome"}"#, node);
    assert_eq!((st, rc.as_deref()), (200, Some("chrome-extension://xyz")));
    let rv: serde_json::Value = serde_json::from_str(&rb).unwrap();
    assert_eq!((rv["token"].as_str(), rv["server"].as_str()), (Some("minted-browser-tok"), Some(addr.as_str())));
    let got = srv.join().unwrap();
    assert!(got.to_ascii_lowercase().contains("authorization: bearer vm-node-tok") && got.contains(r#""kind":"browser""#) && got.contains(r#""name":"Chrome""#) && got.contains(r#""code":"""#), "mock saw: {got}");
}

#[cfg(target_os = "macos")]
#[test]
fn serve_vitals_probe_reports_mac_host_metrics() {
    let v = crate::os::collect_mac_vitals();
    assert!(v["disk_total_gb"].as_f64().unwrap_or(0.0) > 0.0 && v["cpu_cores"].as_u64().unwrap_or(0) >= 1);
}
