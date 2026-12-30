//! Native mouse/keyboard control handover leases, revocation files, and top-bar indicator notifications.
use super::capture::{find_app_target, screenshot};
use super::{AXIsProcessTrusted, CGDisplayIsAsleep, CGMainDisplayID, CGSessionCopyCurrentDictionary, Target};
#[cfg(not(test))]
use super::{CFNotificationCenterGetDistributedCenter, CFNotificationCenterPostNotification, Ref};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use serde_json::{json, Value};
use std::{
    process::{Command, Stdio},
    sync::{atomic::{AtomicU32, AtomicU64, Ordering}, Mutex},
    time::{Duration, Instant},
};

pub(super) const IDLE_HAND_BACK_SECS: u64 = 45;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Handover {
    pub(super) end: Instant,
    pub(super) granted_at_ms: u64,
    pub(super) last_activity: Instant,
}
impl Handover {
    pub(super) fn expired(&self, now_inst: Instant) -> bool {
        now_inst > self.end || now_inst.saturating_duration_since(self.last_activity) >= Duration::from_secs(IDLE_HAND_BACK_SECS)
    }
}

pub(super) static TARGET: Mutex<Target> = Mutex::new(Target::Mac);
pub(super) static HANDED: Mutex<Option<Handover>> = Mutex::new(None);
pub(super) static CONTROL_LABEL: Mutex<String> = Mutex::new(String::new());
static LAST_BANNER_PULSE_MS: AtomicU64 = AtomicU64::new(0);
static PROMPT_PID: AtomicU32 = AtomicU32::new(0);
extern "C" { fn kill(pid: i32, sig: i32) -> i32; }

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}
fn control_dir() -> std::path::PathBuf {
    #[cfg(test)] { std::env::temp_dir().join(format!("hive-control-test-{}", std::process::id())) }
    #[cfg(not(test))] { std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".hive") }
}
pub(super) fn revoke_file() -> std::path::PathBuf { control_dir().join("control-revoke") }
pub(super) fn control_active_file() -> std::path::PathBuf { control_dir().join("control-active") }

fn revoked_since(granted_at_ms: u64) -> bool {
    std::fs::read_to_string(revoke_file()).ok().and_then(|s| s.trim().parse::<u64>().ok()).is_some_and(|ts| ts >= granted_at_ms)
}

pub(super) fn check_handed() -> Result<(), String> {
    let mut held = HANDED.lock().unwrap();
    let Some(h) = held.as_mut() else {
        return Err("Whole-screen input needs mac_take_over(why, minutes), or target one app window via mac_screenshot(app).".into());
    };
    let now_inst = Instant::now();
    if revoked_since(h.granted_at_ms) {
        *held = None; drop(held); control_indicator(None);
        return Err("The owner took back Mac control. Stop native mouse/keyboard input.".into());
    }
    if h.expired(now_inst) {
        *held = None; drop(held); control_indicator(None);
        return Err("Native mouse/keyboard control auto-closed after inactivity or expiry. Call mac_take_over if needed again.".into());
    }
    h.last_activity = now_inst;
    Ok(())
}

pub(super) fn app_name_for_pid(pid: i32) -> String {
    if pid <= 0 { return String::new(); }
    unsafe {
        let app: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if app.is_null() { return String::new(); }
        let n: *mut NSString = objc2::msg_send![app, localizedName];
        if n.is_null() { String::new() } else { (*n).to_string() }
    }
}

pub(super) fn control_indicator(until: Option<Duration>) {
    let lbl = CONTROL_LABEL.lock().unwrap().clone();
    control_indicator_mode(until, "full", &lbl);
}

fn control_indicator_mode(until: Option<Duration>, mode: &str, label: &str) {
    let name = NSString::from_str("app.hive.mac.control");
    let clean_lbl: String = label.replace(['|', '\n', '\r'], " ").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let deadline = until
        .map(|d| {
            let secs = (std::time::SystemTime::now() + d).duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
            if clean_lbl.is_empty() { format!("{secs:.3}|{mode}") } else { format!("{secs:.3}|{mode}|{clean_lbl}") }
        })
        .unwrap_or_default();
    let path = control_active_file();
    if deadline.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else {
        if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
        let _ = std::fs::write(&path, &deadline);
    }
    #[cfg(not(test))]
    {
        let object = NSString::from_str(&deadline);
        unsafe {
            CFNotificationCenterPostNotification(
                CFNotificationCenterGetDistributedCenter(),
                &*name as *const NSString as Ref,
                &*object as *const NSString as Ref,
                std::ptr::null(),
                true,
            );
        }
    }
    #[cfg(test)]
    let _ = (&name, &deadline);
}

pub(super) fn pulse_native_banner(t: Target) -> Result<(), String> {
    let ts = now_ms();
    if matches!(t, Target::App(_)) {
        if revoked_since(ts.saturating_sub(15_000)) {
            return Err("The owner took back Mac control. Stop native mouse/keyboard input.".into());
        }
        return Ok(());
    }
    let prev = LAST_BANNER_PULSE_MS.load(Ordering::Relaxed);
    if ts.saturating_sub(prev) < 1_000 && control_active_file().exists() { return Ok(()); }
    LAST_BANNER_PULSE_MS.store(ts, Ordering::Relaxed);
    if let Some(h) = *HANDED.lock().unwrap() {
        let rem = h.end.saturating_duration_since(Instant::now());
        if !rem.is_zero() {
            let lbl = CONTROL_LABEL.lock().unwrap().clone();
            control_indicator_mode(Some(rem), "full", &lbl);
        }
    }
    Ok(())
}

pub fn give_back() -> Value {
    let pid = PROMPT_PID.swap(0, Ordering::SeqCst);
    if pid > 1 { unsafe { kill(pid as i32, 15); } }
    if HANDED.lock().unwrap().take().is_some() { control_indicator(None); }
    json!({ "text": "Handed Mac back.", "handed_back": true })
}
pub fn handed() -> bool { check_handed().is_ok() }

pub(super) fn target() -> Result<Target, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive control this Mac yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into());
    }
    let t = *TARGET.lock().unwrap();
    if matches!(t, Target::Mac) { check_handed()?; }
    Ok(t)
}

pub(super) fn target_for(app: &str) -> Result<Target, String> {
    if !app.trim().is_empty() && !handed() {
        if !unsafe { AXIsProcessTrusted() } {
            return Err("macOS isn't letting Hive control this Mac yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into());
        }
        return Ok(Target::App(find_app_target(app)?.0));
    }
    target()
}

pub fn take_over(a: &Value) -> Result<Value, String> {
    let minutes = a["minutes"].as_u64().unwrap_or(10).clamp(1, 120);
    if let Some(ts) = a["_dispatched_at"].as_u64().filter(|&t| t > 0 && now_ms().saturating_sub(t) > 90_000) {
        return Err(format!("Skipped stale mac_take_over request queued {}s ago.", now_ms().saturating_sub(ts) / 1000));
    }
    if away() { return Err("The owner isn't at the Mac (screen asleep or locked).".into()); }
    if handed() { return Err("Mac control is already granted. Use native input now or hand it back.".into()); }
    let reason = a["why"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() || reason.chars().count() > 160 {
        return Err("Give one short reason for native mouse/keyboard control (1–160 characters). Finish shell preparation first.".into());
    }
    let (ok, gave_up) = {
        let prompt = format!("{reason}\n\nAbout {minutes} min (auto-closes after {IDLE_HAND_BACK_SECS}s idle). Take back control anytime via the top bar or ⌃⌥⎋.");
        let child = Command::new("/usr/bin/osascript")
            .args(["-e", "on run a", "-e", "activate", "-e", "display alert \"Hive needs mouse & keyboard\" message (item 1 of a) buttons {\"Not now\", \"Approve\"} default button \"Approve\" giving up after 45", "-e", "end run", &prompt])
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        match child {
            Ok(ch) => {
                PROMPT_PID.store(ch.id(), Ordering::SeqCst);
                let res = ch.wait_with_output();
                PROMPT_PID.store(0, Ordering::SeqCst);
                res.map(|o| { let out = String::from_utf8_lossy(&o.stdout); let gu = out.contains("gave up:true"); (o.status.success() && out.contains("Approve") && !gu, gu) }).unwrap_or((false, false))
            }
            Err(_) => (false, false),
        }
    };
    if !ok {
        return Err(if gave_up {
            "Owner didn't respond within 45s (away from Mac) — native control prompt auto-dismissed. Continue without takeover.".into()
        } else { "The owner didn't hand the Mac over.".into() });
    }
    let t_title = a["task"]["title"].as_str().unwrap_or("").trim();
    *CONTROL_LABEL.lock().unwrap() = if t_title.is_empty() { reason.clone() } else { format!("{} — {reason}", hive_protocol::short(t_title, 48)) };
    let duration = Duration::from_secs(minutes * 60);
    let now_inst = Instant::now();
    let _ = std::fs::remove_file(revoke_file());
    let granted_at_ms = now_ms();
    *HANDED.lock().unwrap() = Some(Handover { end: now_inst + duration, granted_at_ms, last_activity: now_inst });
    control_indicator(Some(duration));
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        let mut held = HANDED.lock().unwrap();
        let Some(cur) = *held else { break };
        if cur.granted_at_ms != granted_at_ms { break; }
        if revoked_since(granted_at_ms) { *held = None; break; }
        if cur.expired(Instant::now()) { *held = None; drop(held); control_indicator(None); break; }
    });
    let shot = match screenshot("") { Ok(shot) => shot, Err(e) => { give_back(); return Err(e); } };
    Ok(takeover_approved_response(shot, minutes))
}

pub(super) fn takeover_approved_response(mut shot: Value, minutes: u64) -> Value {
    shot["text"] = json!(format!(
        "Approved for {minutes}m. Immediately use native mouse/keyboard; no shell commands. Call mac_input(action=\"hand_back\") when done. {}",
        shot["text"].as_str().unwrap_or("")
    ));
    shot["fast_mode_recommended"] = json!(true);
    shot["lease_minutes"] = json!(minutes);
    shot
}

fn away() -> bool {
    unsafe {
        if CGDisplayIsAsleep(CGMainDisplayID()) != 0 { return true; }
        let Some(s) = Retained::from_raw(CGSessionCopyCurrentDictionary() as *mut NSDictionary<NSString, AnyObject>) else { return true; };
        s.objectForKey(&NSString::from_str("CGSSessionScreenIsLocked"))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_some_and(|v| v.boolValue())
    }
}
