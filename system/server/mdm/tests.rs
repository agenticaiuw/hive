use super::profiles::{
    build_ddm_safari_declaration, build_macos_autopilot_profile, build_mdm_command_plist,
    pack_crx3, rsa_pkcs1_to_spki_der,
};
use super::*;
use crate::db::config::AutopilotConfig;
use std::process::Command;

#[test]
fn macos_autopilot_profile_covers_pppc_screen_nag_browsers_and_santa() {
    let cfg = AutopilotConfig {
        server_host: "hive.example.internal".into(),
        team_id: "TEAM123456".into(),
        santa_enabled: true,
        ..Default::default()
    };
    let ext_id = "abcdefghijklmnopabcdefghijklmnop";
    let xml = build_macos_autopilot_profile(&cfg, Some(ext_id));
    for must in [
        "com.apple.TCC.configuration-profile-policy",
        "SystemPolicyAllFiles",
        "SystemPolicySysAdminFiles",
        "Accessibility",
        "PostEvent",
        "AppleEvents",
        "AEReceiverIdentifier",
        "AllowStandardUserToSetSystemService",
        "forceBypassScreenCaptureAlert",
        "com.apple.servicemanagement",
        "com.apple.BTMNotificationAgent",
        "com.google.Chrome",
        "com.brave.Browser",
        "com.microsoft.edgemac",
        "ExtensionInstallForcelist",
        "com.northpolesec.santa.netd",
        "TEAM123456",
        "https://hive.example.internal/ext/updates.xml",
        "https://hive.example.internal/santa/",
    ] {
        assert!(xml.contains(must), "missing {must} in macOS Autopilot profile");
    }
}

#[test]
fn ddm_safari_declaration_enables_mac_and_ios_extensions_always_on() {
    let decl = build_ddm_safari_declaration("TEAM123456");
    assert_eq!(decl["Type"], "com.apple.configuration.safari.extensions.settings");
    let managed = &decl["Payload"]["ManagedExtensions"];
    assert_eq!(managed["app.hive.mac.safari (TEAM123456)"]["State"], "AlwaysOn");
    assert_eq!(managed["app.hive.xctrunner.safari (TEAM123456)"]["State"], "AlwaysOn");
    assert_eq!(managed["app.hive.xctrunner.safari (TEAM123456)"]["AllowedDomains"][0], "*");
}

#[test]
fn pure_rust_crx3_packer_matches_openssl_spki_and_produces_valid_crx3() {
    let tmp = std::env::temp_dir().join(format!("hive-crx3-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ext_dir = tmp.join("ext");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::write(ext_dir.join("manifest.json"), r#"{"manifest_version":3,"name":"Hive Test","version":"1.2.3"}"#).unwrap();
    std::fs::write(ext_dir.join("worker.js"), "console.log('hive');").unwrap();
    let key_path = tmp.join("crx.pkcs8");
    let (crx, ext_id, version) = pack_crx3(&ext_dir, &key_path, Some("hive.local")).expect("pack_crx3");
    assert_eq!(&crx[..4], b"Cr24");
    assert_eq!(u32::from_le_bytes(crx[4..8].try_into().unwrap()), 3);
    assert_eq!(ext_id.len(), 32);
    assert!(ext_id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
    assert_eq!(version, "1.2.3");

    let pkcs8 = std::fs::read(&key_path).unwrap();
    let key = ring::signature::RsaKeyPair::from_pkcs8(&pkcs8)
        .or_else(|_| ring::signature::RsaKeyPair::from_der(&pkcs8))
        .unwrap();
    let rust_spki = rsa_pkcs1_to_spki_der(key.public().as_ref());
    let ossl_spki = Command::new("openssl")
        .args(["pkey", "-inform", "DER", "-in"])
        .arg(&key_path)
        .args(["-pubout", "-outform", "DER"])
        .output()
        .expect("openssl pkey")
        .stdout;
    assert_eq!(rust_spki, ossl_spki, "Rust SPKI DER must match OpenSSL SPKI DER byte-for-byte");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn mdm_checkin_command_queue_and_santa_sync_round_trip() {
    let db = Db::open(":memory:");
    let ts = now();
    db_upsert_device(&db, "UDID-1", "Test iPhone", "iOS", "18.2", ts);
    let cmd1 = enqueue_command(&db, "UDID-1", "ManagedAppConfig", &json!({"url": "https://hive-edge.example.workers.dev", "token": "tok"}));
    let plist = build_mdm_command_plist(&cmd1, "ManagedAppConfig", &json!({"url": "https://hive-edge.example.workers.dev", "token": "tok"}));
    assert!(plist.contains("ApplicationConfiguration") && plist.contains("app.hive.xctrunner"));
    let res = allow_santa_rule(&db, "deadbeef", "CDHASH", "CEL", "policy_for_range(1, 2, 'ALLOWLIST')", "temp ok", 300);
    assert_eq!(res["ok"], true);
    let count: i64 = db.get("select count(*) as c from santa_rules", &[]).unwrap()["c"].as_i64().unwrap();
    assert_eq!(count, 1);
}

#[test]
fn supervision_guide_states_https_pairing_single_mdm_and_ios_signing_rules() {
    let guide = supervision_benefits_summary().to_string();
    assert!(guide.contains("Zero-paste HTTPS auto-pairing (via Managed App Config)"));
    assert!(guide.contains("Apple allows one MDM server per device."));
    assert!(guide.contains("Ad Hoc/Enterprise or App Store/TestFlight signing"));
    assert!(guide.contains("in-app 1-tap OTA"));
    assert!(!guide.contains("Zero-paste P2P"));
    assert!(!guide.contains("Zero Cloudflare"));
}
