use super::capture::{blocks_automation_popup, list_apps};
use super::control::{
    check_handed, control_active_file, control_indicator, give_back, handed, now_ms,
    pulse_native_banner, revoke_file, takeover_approved_response, Handover, CONTROL_LABEL,
    HANDED, IDLE_HAND_BACK_SECS,
};
use super::input::unicode_event;
use super::install::{parent_app_bundle, safari_pluginkit_needs_repair, CANONICAL_SAFARI_APPEX};
use super::vitals::{
    collect_mac_vitals, parse_clamshell_closed, parse_heavy_jobs, parse_pmset_batt,
    parse_sysctl_vitals, parse_vm_stat_avail_gb,
};
use super::{
    AppTarget, CFRelease, CGEventCreateKeyboardEvent, CGEventGetFlags, CGEventSetFlags, Point,
    Target,
};
use serde_json::json;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

static TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn text_clears_inherited_shortcut_modifiers() {
    unsafe {
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
            assert!(!e.is_null());
            CGEventSetFlags(e, 0x1e0000);
            let e = unicode_event(e, &[0x61]);
            assert_eq!(CGEventGetFlags(e), 0);
            CFRelease(e);
        }
    }
    assert!(blocks_automation_popup("osascript -e 'tell application \"Microsoft Outlook\" to get name'"));
    assert!(!blocks_automation_popup("sqlite3 ~/Library/Safari/History.db 'select 1'"));
}

#[test]
fn shell_is_rejected_until_native_control_is_released() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(revoke_file());
    *HANDED.lock().unwrap() = Some(Handover {
        end: Instant::now() + Duration::from_secs(60),
        granted_at_ms: now_ms(),
        last_activity: Instant::now(),
    });
    let result = crate::common::run("mac_shell", &json!({"command":"exit 99", "timeout":1}));
    *HANDED.lock().unwrap() = None;
    assert!(result.unwrap_err().contains("Hand back Mac control before running shell commands"));
}

#[test]
fn owner_revoke_file_immediately_releases_native_control() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = revoke_file();
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = std::fs::remove_file(&path);
    let granted = now_ms();
    let now_inst = Instant::now();
    *HANDED.lock().unwrap() = Some(Handover {
        end: now_inst + Duration::from_secs(60),
        granted_at_ms: granted,
        last_activity: now_inst,
    });
    *CONTROL_LABEL.lock().unwrap() = "Test Task — Click Install".into();
    control_indicator(Some(Duration::from_secs(60)));
    let raw_sig = std::fs::read_to_string(control_active_file()).unwrap_or_default();
    assert!(control_active_file().exists() && raw_sig.contains("|full|Test Task — Click Install"));
    assert!(handed());
    assert!(Handover { end: now_inst + Duration::from_secs(600), granted_at_ms: granted, last_activity: now_inst }
        .expired(now_inst + Duration::from_secs(IDLE_HAND_BACK_SECS + 1)));
    std::fs::write(&path, (granted + 1).to_string()).unwrap();
    let err = check_handed().unwrap_err();
    let _ = std::fs::remove_file(&path);
    assert!(err.contains("The owner took back Mac control"));
    assert!(!handed() && !control_active_file().exists());
    let bg = Target::App(AppTarget { pid: std::process::id() as i32, window: 1, at: Point { x: 0.0, y: 0.0 }, size: Point { x: 100.0, y: 100.0 } });
    assert!(pulse_native_banner(bg).is_ok());
    assert!(!control_active_file().exists(), "background app control must never write control-active");
}

#[test]
fn lists_installed_mac_apps() {
    let out = list_apps();
    assert!(out.contains("Installed apps (") && out.contains("Safari"));
}

#[test]
fn takeover_and_hand_back_metadata_include_fast_mode_fields() {
    let approved = takeover_approved_response(json!({"text": "Mac screen.", "images": []}), 7);
    assert_eq!(approved["fast_mode_recommended"], json!(true));
    assert_eq!(approved["lease_minutes"], json!(7));
    assert!(approved["text"].as_str().unwrap_or("").contains("Approved for 7m."));
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let handed_back = give_back();
    assert_eq!(handed_back["handed_back"], json!(true));
}

#[test]
fn mac_vitals_parsers_and_live_probe_return_valid_telemetry() {
    assert_eq!(parse_sysctl_vitals("8\n25769803776\n{ 3.09 3.84 4.09 }\n"), (8, 24.0, 3.09));
    assert_eq!(parse_vm_stat_avail_gb("Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 65536.\nPages inactive: 131072.\nPages speculative: 65536.\nPages wired down: 50000.\n", 24.0), 4.0);
    assert_eq!(
        (parse_pmset_batt("Now drawing from 'Battery Power'\n -InternalBattery-0\t42%; discharging\n"), parse_pmset_batt("Now drawing from 'AC Power'\n")),
        ((Some(42), "Battery Power".into()), (None, "AC Power".into()))
    );
    assert_eq!(
        (parse_clamshell_closed("  \"AppleClamshellState\" = Yes\n"), parse_clamshell_closed("  \"AppleClamshellState\" = No\n"), parse_clamshell_closed("")),
        (Some(true), Some(false), None)
    );
    let (hj, tot) = parse_heavy_jobs("/usr/bin/cargo\n/opt/rustc\n/usr/bin/swiftc\n/usr/bin/swift-frontend\n/opt/chromium\n/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n/venv/bin/python3\n/sbin/launchd\n");
    assert_eq!((tot, hj["cargo"].as_u64(), hj["rustc"].as_u64(), hj["swiftc"].as_u64(), hj["swift_frontend"].as_u64(), hj["chromium"].as_u64(), hj["chrome"].as_u64(), hj["python"].as_u64()), (7, Some(1), Some(1), Some(1), Some(1), Some(1), Some(1), Some(1)));
    let live = collect_mac_vitals();
    assert!(live["disk_total_gb"].as_f64().unwrap_or(0.0) > 1.0 && live["disk_free_gb"].as_f64().unwrap_or(-1.0) >= 0.0 && live["disk_free_gb"].as_f64().unwrap() <= live["disk_total_gb"].as_f64().unwrap() && (0.0..=100.0).contains(&live["inode_pct"].as_f64().unwrap_or(-1.0)));
    assert!(live["cpu_cores"].as_u64().unwrap_or(0) >= 1 && live["ram_total_gb"].as_f64().unwrap_or(0.0) > 0.0 && live["ram_avail_gb"].as_f64().unwrap_or(-1.0) <= live["ram_total_gb"].as_f64().unwrap() && live["heavy_jobs"].is_object());
}

#[test]
fn safari_pluginkit_parser_detects_healthy_missing_disabled_shadowed_and_duplicated_states() {
    let healthy = "+    app.hive.mac.safari(1.0.1481)\t059D30B8-33BB-4D04-893F-C1230FD7AE04\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n (1 plug-in)\n";
    assert_eq!(safari_pluginkit_needs_repair(healthy, CANONICAL_SAFARI_APPEX), (false, vec![]));

    assert_eq!(safari_pluginkit_needs_repair("  (no matches)\n", CANONICAL_SAFARI_APPEX), (true, vec![]));
    assert_eq!(safari_pluginkit_needs_repair("", CANONICAL_SAFARI_APPEX), (true, vec![]));

    let disabled = "-    app.hive.mac.safari(1.0.1481)\t059D30B8-33BB-4D04-893F-C1230FD7AE04\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n (1 plug-in)\n";
    assert_eq!(safari_pluginkit_needs_repair(disabled, CANONICAL_SAFARI_APPEX), (true, vec![]));

    let unknown = "?    app.hive.mac.safari(1.0.1481)\t059D30B8-33BB-4D04-893F-C1230FD7AE04\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n";
    assert_eq!(safari_pluginkit_needs_repair(unknown, CANONICAL_SAFARI_APPEX), (true, vec![]));

    let unelected = "     app.hive.mac.safari(1.0.1481)\t059D30B8-33BB-4D04-893F-C1230FD7AE04\t2026-12-30 16:49:52 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n";
    assert_eq!(safari_pluginkit_needs_repair(unelected, CANONICAL_SAFARI_APPEX), (true, vec![]));

    let shadowed_path = "/Users/you/hive/target/Hive.app/Contents/PlugIns/Safari.appex";
    let shadowed = format!("+    app.hive.mac.safari(1.0.1482)\t1111-2222\t2026-12-30 17:00:00 +0000\t{shadowed_path}\n (1 plug-in)\n");
    assert_eq!(safari_pluginkit_needs_repair(&shadowed, CANONICAL_SAFARI_APPEX), (true, vec![shadowed_path.to_string()]));

    let pending_path = "/Users/you/.config/hive/pending-update/Hive.app/Contents/PlugIns/Safari.appex";
    let duplicated = format!("{healthy}+    app.hive.mac.safari(1.0.1482)\t3333-4444\t2026-12-30 17:01:00 +0000\t{pending_path}\n (2 plug-ins)\n");
    assert_eq!(safari_pluginkit_needs_repair(&duplicated, CANONICAL_SAFARI_APPEX), (true, vec![pending_path.to_string()]));

    let dup_canonical = format!("{healthy}{healthy}");
    assert_eq!(safari_pluginkit_needs_repair(&dup_canonical, CANONICAL_SAFARI_APPEX), (true, vec![]));

    assert_eq!(parent_app_bundle(shadowed_path).as_deref(), Some("/Users/you/hive/target/Hive.app"));
    assert_eq!(parent_app_bundle("/Applications/Hive.app.new/Contents/PlugIns/Safari.appex").as_deref(), Some("/Applications/Hive.app.new"));
    assert_eq!(parent_app_bundle(CANONICAL_SAFARI_APPEX), None);
    assert_eq!(parent_app_bundle("/tmp/Safari.appex"), None);
}
