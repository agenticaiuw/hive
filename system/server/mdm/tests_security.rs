use super::auth::{check_device_auth, verify_mdm_signature, DeviceEndpoint};
use super::enrollment::{build_enrollment_profile, pkg_metadata, serve_hive_pkg};
use super::profiles::build_macos_autopilot_profile_with_mode;
use super::santa_policy::{build_preflight_response, load_policy, public_policy_json, save_policy, SantaMode};
use super::*;
use crate::db::config::{save_edge_config_db, AutopilotConfig};
use crate::http::Req;
use hive_protocol::b64;
use std::collections::HashMap;
use std::process::Command;

fn mk_req(method: &str, path: &str, headers: Vec<(&str, &str)>, body: &[u8]) -> Req {
    Req {
        method: method.into(),
        path: path.into(),
        query: HashMap::new(),
        headers: headers.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v.into())).collect(),
        body: body.to_vec(),
        peer: "127.0.0.1:0".into(),
    }
}

fn gen_ca_and_leaf(dir: &Path, cn: &str) -> (PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).unwrap();
    let (ca_key, ca_cert) = (dir.join("ca.key"), dir.join("ca.pem"));
    let (leaf_key, leaf_csr, leaf_cert) = (dir.join("leaf.key"), dir.join("leaf.csr"), dir.join("leaf.pem"));
    let ok = |args: &[&str]| {
        let out = Command::new("openssl").args(args).output().expect("openssl");
        assert!(out.status.success(), "openssl {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    ok(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", ca_key.to_str().unwrap(), "-out", ca_cert.to_str().unwrap(), "-days", "1", "-subj", "/CN=HiveTestCA"]);
    ok(&["req", "-newkey", "rsa:2048", "-nodes", "-keyout", leaf_key.to_str().unwrap(), "-out", leaf_csr.to_str().unwrap(), "-subj", &format!("/CN={cn}")]);
    ok(&["x509", "-req", "-in", leaf_csr.to_str().unwrap(), "-CA", ca_cert.to_str().unwrap(), "-CAkey", ca_key.to_str().unwrap(), "-CAcreateserial", "-out", leaf_cert.to_str().unwrap(), "-days", "1"]);
    (ca_cert, leaf_cert, leaf_key)
}

#[test]
fn browser_ext_dir_uses_harness_browser_not_retired_automation() {
    let tmp = std::env::temp_dir().join(format!("hive-mdm-extdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let old = tmp.join("automation/browser");
    let new = tmp.join("harness/browser");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("manifest.json"), "{}").unwrap();
    assert!(browser_ext_dir(&tmp.join("state"), Some(&tmp)).is_none(), "retired automation/browser must be ignored");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(new.join("manifest.json"), "{}").unwrap();
    assert_eq!(browser_ext_dir(&tmp.join("state"), Some(&tmp)), Some(new));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn santa_mode_enforces_preflight_macos_profile_and_policy_redaction() {
    assert_eq!(SantaMode::parse("lockdown"), Some(SantaMode::Lockdown));
    assert_eq!(SantaMode::parse("BLOCKLIST"), Some(SantaMode::Blocklist));
    assert_eq!(SantaMode::parse("MONITOR"), Some(SantaMode::Monitor));
    assert_eq!(SantaMode::parse("INVALID"), None);

    let lock = build_preflight_response(SantaMode::Lockdown);
    assert_eq!(lock["client_mode"], "LOCKDOWN");
    assert_eq!(lock["policy_mode"], "LOCKDOWN");
    assert_eq!(lock["enforce_blocklist"], true);

    let blk = build_preflight_response(SantaMode::Blocklist);
    assert_eq!(blk["client_mode"], "MONITOR");
    assert_eq!(blk["policy_mode"], "BLOCKLIST");
    assert_eq!(blk["enforce_blocklist"], true);

    let cfg = AutopilotConfig { server_host: "mdm.example.com".into(), team_id: "TEAM123456".into(), santa_enabled: true, ..Default::default() };
    assert!(build_macos_autopilot_profile_with_mode(&cfg, None, SantaMode::Lockdown).contains("<key>ClientMode</key><integer>2</integer>"));
    assert!(build_macos_autopilot_profile_with_mode(&cfg, None, SantaMode::Blocklist).contains("<key>ClientMode</key><integer>1</integer>"));

    let db = Db::open(":memory:");
    let saved = save_policy(&db, &json!({ "santa_mode": "LOCKDOWN", "enrollment_scep_challenge": "scep-secret-123" })).unwrap();
    let pub_v = public_policy_json(&saved);
    assert_eq!(pub_v["santa_mode"], "LOCKDOWN");
    assert_eq!(pub_v["has_scep_challenge"], true);
    assert!(pub_v.get("enrollment_scep_challenge").is_none());

    let req = mk_req("POST", "/santa/preflight/mac-1", vec![], br#"{"hostname":"h"}"#);
    let res = handle_public(&db, Path::new("/tmp/none"), None, &req, &["santa", "preflight", "mac-1"]).unwrap();
    assert_eq!(res.status, 200);
    let body: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(body["client_mode"], "LOCKDOWN");
    assert_eq!(load_policy(&db)["santa_mode"], "LOCKDOWN");
}

#[test]
fn mdm_signature_and_mtls_auth_modes_verify_and_fail_closed() {
    let tmp = std::env::temp_dir().join(format!("hive-mdm-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (ca_cert, leaf_cert, leaf_key) = gen_ca_and_leaf(&tmp.join("good"), "device-1");
    let (other_ca, _, _) = gen_ca_and_leaf(&tmp.join("other"), "device-x");
    let body = br#"<plist><dict><key>MessageType</key><string>Authenticate</string><key>UDID</key><string>U1</string></dict></plist>"#;
    let body_path = tmp.join("body.plist");
    let sig_path = tmp.join("sig.der");
    std::fs::write(&body_path, body).unwrap();
    let sign_det = Command::new("openssl")
        .args(["cms", "-sign", "-binary", "-signer", leaf_cert.to_str().unwrap(), "-inkey", leaf_key.to_str().unwrap(), "-in", body_path.to_str().unwrap(), "-outform", "DER", "-out", sig_path.to_str().unwrap()])
        .output().unwrap();
    assert!(sign_det.status.success(), "{}", String::from_utf8_lossy(&sign_det.stderr));
    let sig_b64 = b64::encode(&std::fs::read(&sig_path).unwrap());

    assert!(verify_mdm_signature(body, &sig_b64, &ca_cert).is_ok());
    assert!(verify_mdm_signature(b"tampered", &sig_b64, &ca_cert).is_err());
    assert!(verify_mdm_signature(body, &sig_b64, &other_ca).is_err());
    assert!(verify_mdm_signature(body, "!!!not-base64!!!", &ca_cert).is_err());

    let strict = json!({ "auth_mode": "strict", "device_ca_cert_path": ca_cert.to_str().unwrap() });
    let optional = json!({ "auth_mode": "optional", "device_ca_cert_path": ca_cert.to_str().unwrap() });
    let disabled = json!({ "auth_mode": "disabled" });

    assert_eq!(check_device_auth(&disabled, DeviceEndpoint::Mdm, &mk_req("POST", "/mdm/checkin", vec![], body)).ok(), Some(false));
    assert_eq!(check_device_auth(&optional, DeviceEndpoint::Mdm, &mk_req("POST", "/mdm/checkin", vec![], body)).ok(), Some(false));
    assert_eq!(check_device_auth(&optional, DeviceEndpoint::Mdm, &mk_req("POST", "/mdm/checkin", vec![("Mdm-Signature", "bad")], body)).err().unwrap().status, 401);
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Mdm, &mk_req("POST", "/mdm/checkin", vec![], body)).err().unwrap().status, 401);
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Santa, &mk_req("POST", "/santa/preflight/m1", vec![], b"{}")).err().unwrap().status, 401);
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Ext, &mk_req("GET", "/ext/updates.xml", vec![], b"")).ok(), Some(false));
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Mdm, &mk_req("POST", "/mdm/checkin", vec![("Mdm-Signature", &sig_b64)], body)).ok(), Some(true));

    let leaf_pem = std::fs::read_to_string(&leaf_cert).unwrap();
    let mtls_req = mk_req("POST", "/santa/preflight/m1", vec![("X-SSL-Client-Cert", &leaf_pem)], b"{}");
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Santa, &mtls_req).ok(), Some(true));
    let key_req = mk_req("POST", "/santa/preflight/m1", vec![("X-SSL-Client-Cert", "-----BEGIN PRIVATE KEY-----")], b"{}");
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Santa, &key_req).err().unwrap().status, 401);
    let proxy_only = json!({ "auth_mode": "strict" });
    assert_eq!(check_device_auth(&proxy_only, DeviceEndpoint::Santa, &mk_req("POST", "/santa/preflight/m1", vec![("X-SSL-Client-Verify", "SUCCESS")], b"{}")).ok(), Some(true));
    assert_eq!(check_device_auth(&strict, DeviceEndpoint::Santa, &mk_req("POST", "/santa/preflight/m1", vec![("X-SSL-Client-Verify", "SUCCESS")], b"{}")).err().unwrap().status, 401);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn enrollment_profile_and_hive_pkg_route_reuse_config_and_return_404_when_absent() {
    let tmp = std::env::temp_dir().join(format!("hive-mdm-enroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (ca_cert, _, _) = gen_ca_and_leaf(&tmp.join("ca"), "ca");
    let bad_key = tmp.join("ca/ca.key");
    let cfg = AutopilotConfig::default();

    assert!(build_enrollment_profile(&cfg, &json!({}), None).is_err());
    assert!(build_enrollment_profile(&cfg, &json!({ "enrollment_server_url": "https://mdm.example.com" }), None).is_err());
    assert!(build_enrollment_profile(&cfg, &json!({ "enrollment_server_url": "https://mdm.example.com", "enrollment_topic": "com.apple.mgmt.External.test", "enrollment_ca_cert_path": bad_key.to_str().unwrap() }), None).is_err());

    let policy = json!({
        "enrollment_topic": "com.apple.mgmt.External.test-topic",
        "enrollment_scep_url": "https://mdm.example.com/scep",
        "enrollment_scep_challenge": "chal-1",
        "enrollment_ca_cert_path": ca_cert.to_str().unwrap(),
    });
    let xml = build_enrollment_profile(&cfg, &policy, Some("https://edge.example.workers.dev")).unwrap();
    for must in ["com.apple.mdm", "https://edge.example.workers.dev/mdm/connect", "https://edge.example.workers.dev/mdm/checkin", "com.apple.mgmt.External.test-topic", "com.apple.security.scep", "com.apple.security.root", "<key>SignMessage</key><true/>"] {
        assert!(xml.contains(must), "missing {must}");
    }

    assert_eq!(serve_hive_pkg(&json!({})).status, 404);
    assert_eq!(serve_hive_pkg(&json!({ "pkg_path": tmp.join("missing.pkg").to_str().unwrap() })).status, 404);
    let pkg_path = tmp.join("Hive.pkg");
    std::fs::write(&pkg_path, b"fake-pkg-bytes").unwrap();
    let pkg_policy = json!({ "pkg_path": pkg_path.to_str().unwrap() });
    let (sha, size) = pkg_metadata(&pkg_policy);
    assert_eq!(size, 14);
    assert_eq!(sha.len(), 64);

    let db = Db::open(":memory:");
    let _ = save_edge_config_db(&db, &json!({ "worker_url": "https://edge.example.workers.dev" })).unwrap();
    let _ = save_policy(&db, &json!({ "pkg_path": pkg_path.to_str().unwrap(), "enrollment_topic": "com.apple.mgmt.External.test" })).unwrap();
    let noop = |_: &Value, _: &str, _: &Value, _: i64, _: u64| Ok(json!({}));
    let ctx = MdmCtx { db: &db, state: &tmp, repo: None, local: "http://127.0.0.1:8790", version: "0.1.0", call_node: &noop };
    let pkg_res = handle_admin(&ctx, &mk_req("GET", "/api/autopilot/Hive.pkg", vec![], b""), &["api", "autopilot", "Hive.pkg"], &json!({})).unwrap();
    assert_eq!(pkg_res.status, 200);
    assert_eq!(pkg_res.body, b"fake-pkg-bytes");
    let enroll_res = handle_admin(&ctx, &mk_req("GET", "/api/autopilot/profile/enrollment.mobileconfig", vec![], b""), &["api", "autopilot", "profile", "enrollment.mobileconfig"], &json!({})).unwrap();
    assert_eq!(enroll_res.status, 200);
    assert!(String::from_utf8_lossy(&enroll_res.body).contains("https://edge.example.workers.dev/mdm/connect"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn apns_wake_request_parse_dry_run_and_mock_transport_audit_event() {
    use super::apns::{build_wake_request, parse_http_response, send_mdm_wake, token_to_hex, wake_device, ApnsConfig, ApnsResponse, ApnsTransport, ApnsWakeRequest};
    use hive_protocol::b64;
    use std::path::PathBuf;
    struct MockTransport(std::sync::Mutex<Option<ApnsWakeRequest>>);
    impl ApnsTransport for MockTransport {
        fn send(&self, _cfg: &ApnsConfig, req: &ApnsWakeRequest) -> Result<ApnsResponse, String> {
            *self.0.lock().unwrap() = Some(req.clone());
            Ok(ApnsResponse { status: 200, apns_id: "apns-test-123".into(), reason: String::new(), dry_run: false })
        }
    }
    assert_eq!(token_to_hex(&b64::encode(&[0xde, 0xad, 0xbe, 0xef])).unwrap(), "deadbeef");
    let full_hex = "AB".repeat(32);
    assert_eq!(token_to_hex(&full_hex).unwrap(), full_hex.to_ascii_lowercase());
    let cfg = ApnsConfig { cert_path: PathBuf::from("/nonexistent/cert.pem"), key_path: PathBuf::from("/nonexistent/key.pem"), topic: "com.apple.mgmt.External.test".into(), sandbox: true, dry_run: false };
    let req = build_wake_request(&cfg, &full_hex, "magic-uuid-1").unwrap();
    assert_eq!(req.endpoint, format!("https://api.sandbox.push.apple.com/3/device/{}", full_hex.to_ascii_lowercase()));
    assert_eq!(req.payload_json, r#"{"mdm":"magic-uuid-1"}"#);
    let parsed = parse_http_response("HTTP/2 410\r\napns-id: abc-99\r\n\r\n{\"reason\":\"Unregistered\"}").unwrap();
    assert_eq!((parsed.status, parsed.apns_id.as_str(), parsed.reason.as_str()), (410, "abc-99", "Unregistered"));
    let dry = send_mdm_wake(&ApnsConfig { dry_run: true, ..cfg.clone() }, &full_hex, "magic-uuid-1", &MockTransport(std::sync::Mutex::new(None))).unwrap();
    assert!(dry.dry_run && dry.status == 200);
    let db = Db::open(":memory:");
    db.run("insert into mdm_devices(udid, name, platform, os_version, push_magic, topic, token_b64, enrolled, last_seen) values('u1','Mac','macOS','15','magic-99','com.apple.mgmt.External.test',?,1,?)", args!(full_hex, now()));
    let mock = MockTransport(std::sync::Mutex::new(None));
    let res = wake_device(&db, &json!({"apns_topic": "com.apple.mgmt.External.override"}), "u1", Some(false), &mock).unwrap();
    assert_eq!((res.status, res.apns_id.as_str()), (200, "apns-test-123"));
    assert_eq!(mock.0.lock().unwrap().as_ref().unwrap().topic, "com.apple.mgmt.External.override");
    assert_eq!(db.all("select kind from santa_events where machine_id='u1' and kind='apns_wake'", &[]).len(), 1);
}
