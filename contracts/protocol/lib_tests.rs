use crate::config::{Conf, Node};
use crate::fs_util::{infer_project, is_ephemeral_workspace_dir};
use crate::node_client::build_hello_payload;
use crate::updater::{
    atomic_swap_bundle, can_self_update_with, check_update_cooldown, choose_app_update_action,
    is_installed_app_path, is_notarized_and_stapled_result, parse_http_date, should_update,
    should_update_from_release, stage_pending_app_bundle, stale_safari_plugin_paths, AppUpdateAction,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn skips_dev_and_matching_versions() {
    assert!(!should_update("dev", "980e1d512846") && !should_update("980e1d512846", "dev") && !should_update("980e1d512846", ""));
    assert!(!should_update("980e1d512846", "980e1d5") && !should_update("980e1d5", "980e1d512846") && should_update("111111111111", "980e1d512846"));
    assert_eq!((parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), parse_http_date("Sun, 13 Dec 2026 03:43:22 GMT"), parse_http_date("bad date")), (Some(0), Some(1_797_133_402), None));
    assert!(!should_update_from_release("aaaaaaaaaaaa", 1_797_200_000, "bbbbbbbbbbbb", 1_797_133_402) && !should_update_from_release("aaaaaaaaaaaa", 1_797_200_000, "bbbbbbbbbbbb", 1_797_200_060));
    assert!(!should_update_from_release("13a860efff99", 1_797_133_402, "13a860efff99", 1_797_134_000) && should_update_from_release("aaaaaaaaaaaa", 1_797_133_402, "bbbbbbbbbbbb", 1_797_134_000));
    assert!(!can_self_update_with("", "13a860efff99", false) && !can_self_update_with("hive-server", "13a860efff99", true) && !can_self_update_with("hive", "dev", false) && can_self_update_with("hive", "13a860efff99", false));
    let st = std::env::temp_dir().join(format!("hive-upd-cd-{}.stamp", std::process::id()));
    let _ = std::fs::remove_file(&st);
    assert!(check_update_cooldown(&st, "13a860efff99", 10_000).is_ok() && check_update_cooldown(&st, "13a860efff99", 10_005).is_err());
    assert!(check_update_cooldown(&st, "bbbbbbbbbbbb", 10_200).is_err() && check_update_cooldown(&st, "13a860efff99", 11_000).is_err() && check_update_cooldown(&st, "bbbbbbbbbbbb", 10_700).is_ok());
    let _ = std::fs::remove_file(&st);
}

#[test]
fn only_updates_installed_applications_bundle() {
    assert!(is_installed_app_path(Path::new("/Applications/Hive.app")));
    assert!(is_installed_app_path(Path::new("/Users/you/Applications/Hive.app")));
    assert!(!is_installed_app_path(Path::new("/Applications/Hive.old")));
    assert!(!is_installed_app_path(Path::new("/tmp/Hive-backup.app")));
    assert!(!is_installed_app_path(Path::new("/Volumes/Install Hive/Hive.app")));
    assert!(!is_installed_app_path(Path::new("/Users/you/hive/target/Hive.app")));
    let tmp = std::env::temp_dir().join(format!("hive-swap-{}", std::process::id()));
    let (a, b) = (tmp.join("old.app"), tmp.join("new.app"));
    std::fs::remove_dir_all(&tmp).ok();
    std::fs::create_dir_all(&a).unwrap(); std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("v"), "old").unwrap(); std::fs::write(b.join("v"), "new").unwrap();
    atomic_swap_bundle(&b, &a).unwrap();
    assert_eq!(std::fs::read_to_string(a.join("v")).unwrap(), "new");
    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn gates_notarization_stages_when_running_and_prunes_stale_safari_plugins() {
    assert!(is_notarized_and_stapled_result(true, true));
    assert!(!is_notarized_and_stapled_result(true, false));
    assert!(!is_notarized_and_stapled_result(false, true));
    assert_eq!(choose_app_update_action(true), AppUpdateAction::StagePending);
    assert_eq!(choose_app_update_action(false), AppUpdateAction::SwapAndRestart);
    let plug_out = concat!(
        "+    app.hive.mac.safari(2.0.5)\t1111\t2026-12-27 20:16:11 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n",
        "     app.hive.mac.safari(2.0.4)\t2222\t2026-12-21 10:00:00 +0000\t/Applications/Hive.app.new/Contents/PlugIns/Safari.appex\n",
        "     app.hive.mac.safari(2.0.3)\t3333\t2026-12-20 09:00:00 +0000\t/Applications/Hive.app.new/Contents/PlugIns/Safari.appex\n",
        "     app.hive.mac.safari(2.0.2)\t4444\t2026-12-19 08:00:00 +0000\t/tmp/Hive Copy.app/Contents/PlugIns/Safari.appex\n",
    );
    assert_eq!(
        stale_safari_plugin_paths(plug_out, Path::new("/Applications/Hive.app/Contents/PlugIns/Safari.appex")),
        vec![
            "/Applications/Hive.app.new/Contents/PlugIns/Safari.appex".to_string(),
            "/tmp/Hive Copy.app/Contents/PlugIns/Safari.appex".to_string(),
        ]
    );
    let tmp = std::env::temp_dir().join(format!("hive-stage-{}", std::process::id()));
    let (src, pending) = (tmp.join("src.app"), tmp.join("pending"));
    std::fs::remove_dir_all(&tmp).ok();
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("marker"), "notarized-v2").unwrap();
    let staged = stage_pending_app_bundle(&src, &pending).unwrap();
    assert_eq!(staged, pending.join("Hive.app"));
    assert_eq!(std::fs::read_to_string(staged.join("marker")).unwrap(), "notarized-v2");
    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn hello_payload_rebuilds_live_vitals_when_configured() {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    fn probe() -> Value { json!({"seq": SEQ.fetch_add(1, SeqCst) + 1, "disk_free_gb": 42.5}) }
    fn null_probe() -> Value { Value::Null }
    let (c, n) = (Conf { server: "http://127.0.0.1:8790".into(), token: "tok".into(), id: "mac-1".into() }, Node { kind: "mac", name: "Mac".into(), notes: "notes".into(), tools: vec![], package: "hive" });
    assert!(build_hello_payload(&c, &n, None).get("vitals").is_none() && build_hello_payload(&c, &n, Some(null_probe)).get("vitals").is_none());
    let (h1, h2) = (build_hello_payload(&c, &n, Some(probe)), build_hello_payload(&c, &n, Some(probe)));
    assert_eq!((h1["vitals"]["seq"].as_u64(), h2["vitals"]["seq"].as_u64(), h2["vitals"]["disk_free_gb"].as_f64()), (Some(1), Some(2), Some(42.5)));
}

#[test]
fn ephemeral_scratch_dirs_never_infer_project() {
    for p in ["scratch", "SCRATCH", "general", "General", "_general", "/Users/you/.gemini/antigravity/brain/abc-123/scratch", "/Users/you/.gemini/antigravity-cli/brain/def-456/scratch", "/Users/you/.gemini/antigravity/brain/abc-123", "/Users/you/.t3/scratch/2026-11-24-fetch-abc", "/Users/you/Library/Application Support/Claude/scratch-workspaces/a/b/scratch-2026-11-11", "/private/tmp/claude-501/x/scratchpad/cxprobe", "/Users/you/Documents/Codex/2026-11-24/task-1", "/tmp", "/private/tmp", "/var/tmp/scratch", "/Users/you", "/Users/you/Downloads", "/Users/you/Desktop", "/private/var/folders/6j/abc123/T/hive-e2e-acceptance-e2e-123/state/work/1", "/var/folders/6j/abc123/T/other-temp/work/1", "/tmp/hive-e2e-run-99/state/work/1", "C:\\Users\\you\\AppData\\Local\\Temp\\hive-e2e-win\\state\\work\\1"] {
        assert!(is_ephemeral_workspace_dir(p) && infer_project(p).is_empty(), "expected ephemeral: {p}");
    }
    assert_eq!((infer_project("/Users/you/my-app"), infer_project("/tmp/demo-app")), ("my-app".into(), "demo-app".into()));
}
