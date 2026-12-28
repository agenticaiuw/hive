//! macOS screen, mouse, keyboard, Accessibility UI tree, Apple EventKit, menu bar / fn HUD, and /Applications self-install.
use crate::common::pause;
use hive_protocol::b64;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    time::Instant,
};

pub const KIND: &str = "mac";
pub const NAME: &str = "Mac";
pub const SHELL: &str = "zsh";
pub const KEYS: &str = "cmd+space, return, cmd+shift+t, escape, down";
const MOVED: u32 = 5;

pub fn host() -> String {
    Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Mac".into())
}
pub fn shell(cmd: &str) -> Command {
    let mut c = Command::new("zsh");
    c.args(["-lc", cmd]);
    c
}

type Ref = *const c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    origin: Point,
    size: Point,
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreate(s: Ref) -> Ref;
    fn CGEventGetLocation(e: Ref) -> Point;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsAsleep(d: u32) -> u32;
    fn CGSessionCopyCurrentDictionary() -> Ref;
    fn CGDisplayBounds(d: u32) -> Rect;
    fn CGEventSourceCreate(st: i32) -> Ref;
    fn CGEventCreateMouseEvent(s: Ref, k: u32, p: Point, b: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(s: Ref, k: u16, down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent2(s: Ref, u: u32, c: u32, w1: i32, w2: i32, w3: i32) -> Ref;
    fn CGEventSetIntegerValueField(e: Ref, f: u32, v: i64);
    fn CGEventSetFlags(e: Ref, f: u64);
    #[cfg(test)]
    fn CGEventGetFlags(e: Ref) -> u64;
    fn CGEventSetLocation(e: Ref, p: Point);
    fn CGEventKeyboardSetUnicodeString(e: Ref, n: usize, t: *const u16);
    fn CGEventPostToPid(pid: i32, e: Ref);
    fn CGEventPost(tap: u32, e: Ref);
    fn CGWindowListCopyWindowInfo(opt: u32, rel: u32) -> Ref;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGSMainConnectionID() -> i32;
    fn CGSCopySpacesForWindows(conn: i32, mask: i32, wins: Ref) -> Ref;
}
#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub fn AXIsProcessTrusted() -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: Ref);
    #[cfg(not(test))]
    fn CFNotificationCenterGetDistributedCenter() -> Ref;
    #[cfg(not(test))]
    fn CFNotificationCenterPostNotification(center: Ref, name: Ref, object: Ref, info: Ref, immediately: bool);
}

#[derive(Clone, Copy)]
enum Target {
    App(AppTarget),
    Mac,
}
#[derive(Clone, Copy)]
pub struct AppTarget {
    pub pid: i32,
    pub window: u32,
    pub at: Point,
    pub size: Point,
}
const IDLE_HAND_BACK_SECS: u64 = 45;
#[derive(Clone, Copy, PartialEq, Eq)]
struct Handover {
    end: Instant,
    granted_at_ms: u64,
    last_activity: Instant,
}
impl Handover {
    fn expired(&self, now_inst: Instant) -> bool {
        now_inst > self.end || now_inst.saturating_duration_since(self.last_activity) >= std::time::Duration::from_secs(IDLE_HAND_BACK_SECS)
    }
}
static TARGET: Mutex<Target> = Mutex::new(Target::Mac);
static HANDED: Mutex<Option<Handover>> = Mutex::new(None);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn control_dir() -> std::path::PathBuf {
    #[cfg(test)]
    { std::env::temp_dir().join(format!("hive-control-test-{}", std::process::id())) }
    #[cfg(not(test))]
    { std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".hive") }
}
fn revoke_file() -> std::path::PathBuf { control_dir().join("control-revoke") }
fn control_active_file() -> std::path::PathBuf { control_dir().join("control-active") }
fn revoked_since(granted_at_ms: u64) -> bool {
    std::fs::read_to_string(revoke_file())
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|ts| ts >= granted_at_ms)
}
fn check_handed() -> Result<(), String> {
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

pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
    ax::read_ui(app, query)
}
pub fn press_ui(index: usize) -> Result<String, String> {
    ax::press_ui(index)
}
pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
    ax::set_value_ui(index, text)
}
static CONTROL_LABEL: Mutex<String> = Mutex::new(String::new());
fn app_name_for_pid(pid: i32) -> String {
    if pid <= 0 { return String::new(); }
    unsafe {
        let app: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if app.is_null() { return String::new(); }
        let n: *mut NSString = objc2::msg_send![app, localizedName];
        if n.is_null() { String::new() } else { (*n).to_string() }
    }
}
fn control_indicator(until: Option<std::time::Duration>) {
    let lbl = CONTROL_LABEL.lock().unwrap().clone();
    control_indicator_mode(until, "full", &lbl);
}
fn control_indicator_mode(until: Option<std::time::Duration>, mode: &str, label: &str) {
    let name = NSString::from_str("app.hive.mac.control");
    let clean_lbl: String = label.replace(['|', '\n', '\r'], " ").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let deadline = until
        .map(|d| {
            let secs = (std::time::SystemTime::now() + d)
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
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
static LAST_BANNER_PULSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn pulse_native_banner(t: Target) -> Result<(), String> {
    let ts = now_ms();
    if matches!(t, Target::App(_)) {
        if revoked_since(ts.saturating_sub(15_000)) {
            return Err("The owner took back Mac control. Stop native mouse/keyboard input.".into());
        }
        return Ok(());
    }
    let prev = LAST_BANNER_PULSE_MS.load(std::sync::atomic::Ordering::Relaxed);
    if ts.saturating_sub(prev) < 1_000 && control_active_file().exists() { return Ok(()); }
    LAST_BANNER_PULSE_MS.store(ts, std::sync::atomic::Ordering::Relaxed);
    if let Some(h) = *HANDED.lock().unwrap() {
        let rem = h.end.saturating_duration_since(Instant::now());
        if !rem.is_zero() { let lbl = CONTROL_LABEL.lock().unwrap().clone(); control_indicator_mode(Some(rem), "full", &lbl); }
    }
    Ok(())
}
static PROMPT_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
pub fn give_back() -> Value {
    let pid = PROMPT_PID.swap(0, std::sync::atomic::Ordering::SeqCst);
    if pid > 1 { unsafe { kill(pid as i32, 15); } }
    if HANDED.lock().unwrap().take().is_some() {
        control_indicator(None);
    }
    json!({ "text": "Handed Mac back.", "handed_back": true })
}
pub fn handed() -> bool {
    check_handed().is_ok()
}
pub fn list_apps() -> String {
    let mut running = Vec::new();
    if let Ok(wins) = windows("") {
        for (_, d) in wins {
            let owner = d.split("'s window").next().unwrap_or(&d).trim().to_string();
            if !owner.is_empty() && !running.iter().any(|x: &String| x.eq_ignore_ascii_case(&owner)) {
                running.push(owner);
            }
        }
    }
    let mut installed = Vec::new();
    let home = std::env::var("HOME").unwrap_or_default();
    for dir in ["/Applications", "/System/Applications", &format!("{home}/Applications")] {
        for ent in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) == Some("app") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    if !installed.iter().any(|x: &String| x.eq_ignore_ascii_case(stem)) {
                        installed.push(stem.to_string());
                    }
                }
            }
        }
    }
    installed.sort_by_key(|s| s.to_ascii_lowercase());
    format!(
        "Open windows ({}): {}\nInstalled apps ({}): {}",
        running.len(),
        if running.is_empty() { "(none)".into() } else { running.join(", ") },
        installed.len(),
        installed.join(", ")
    )
}

fn frontmost_pid() -> i32 {
    unsafe {
        let ws: *mut AnyObject = objc2::msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
        let app: *mut AnyObject = if ws.is_null() { std::ptr::null_mut() } else { objc2::msg_send![ws, frontmostApplication] };
        if app.is_null() { 0 } else { objc2::msg_send![app, processIdentifier] }
    }
}
fn restore_focus(pid: i32) {
    if pid <= 0 || frontmost_pid() == pid { return; }
    unsafe { let app: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid]; if !app.is_null() { let _: bool = objc2::msg_send![app, activateWithOptions: 2usize]; } }
}
/// Detects whether Hive's macOS Autopilot MDM profile (`app.hive.autopilot.macos`) is installed,
/// granting pre-approved AppleEvents PPPC for curated target apps without triggering Automation popups.
pub fn has_mdm_autopilot_profile() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        Command::new("/usr/bin/profiles")
            .args(["list", "-output", "stdout-xml"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("app.hive.autopilot.macos"))
    })
}

pub fn blocks_automation_popup(cmd: &str) -> bool {
    let l = cmd.to_ascii_lowercase();
    if !(l.contains("osascript") && (l.contains("tell application") || l.contains("tell app "))) {
        return false;
    }
    if has_mdm_autopilot_profile() {
        let curated = [
            "safari", "google chrome", "brave browser", "microsoft edge", "mail", "messages",
            "notes", "finder", "system events", "terminal", "calendar", "reminders", "spotify",
            "music", "textedit", "preview", "keynote", "pages", "numbers", "visual studio code",
            "slack", "discord", "zoom.us", "notion", "obsidian",
        ];
        if curated.iter().any(|app| l.contains(&format!("\"{app}\"")) || l.contains(&format!("'{app}'"))) {
            return false;
        }
    }
    true
}
pub fn developer_mode() -> bool { std::fs::read_to_string(hive_protocol::conf_path("developer")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_some_and(|v| v["enabled"] == true) }
pub fn full_disk_access() -> bool { let b = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library"); [b.join("Safari/History.db"), b.join("Messages/chat.db")].iter().any(|p| std::fs::File::open(p).is_ok()) || std::fs::read_dir(b.join("Mail")).is_ok() }
fn ensure_app_windows(app: &str) -> Result<Vec<(Target, String)>, String> {
    if let Ok(found) = windows(app) { return Ok(found); }
    let name = app.trim();
    if name.is_empty() { return Err("Give an app name to open (call mac_input(action=\"list_apps\") to see installed apps).".into()); }
    let prev_pid = frontmost_pid();
    if let Ok(o) = Command::new("open").args(["-g", "-a", name]).stdout(Stdio::null()).stderr(Stdio::piped()).output() {
        if !o.status.success() { let err = String::from_utf8_lossy(&o.stderr).trim().to_string(); return Err(if err.is_empty() { format!("Could not open app '{name}'.") } else { err }); }
    }
    for _ in 0..12 { restore_focus(prev_pid); pause(250); restore_focus(prev_pid); if let Ok(found) = windows(name) { return Ok(found); } }
    Err(format!("{name} opened in the background but has no visible window yet."))
}
pub fn close_app(app: &str) -> Result<String, String> {
    let name = app.trim();
    if name.is_empty() { return Err("Give an app name to close.".into()); }
    let pids: std::collections::HashSet<i32> = windows(name)?.into_iter().filter_map(|(t, _)| match t { Target::App(a) => Some(a.pid), _ => None }).collect();
    for pid in &pids { unsafe { let o: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: *pid]; if !o.is_null() { let _: bool = objc2::msg_send![o, terminate]; } } }
    Ok(format!("Closed {name} ({} process{}).", pids.len(), if pids.len() == 1 { "" } else { "es" }))
}

pub fn open_app(app: &str) -> Result<String, String> {
    let wins = ensure_app_windows(app)?;
    let first = wins.first().map(|(_, d)| d.as_str()).unwrap_or(app);
    Ok(format!("Opened in background: {first}. Call mac_input(action=\"read\", app=\"{}\") or mac_screenshot(app=\"{}\") to inspect.", app.trim(), app.trim()))
}

pub fn find_app_target(app: &str) -> Result<(AppTarget, String), String> {
    ensure_app_windows(app)?
        .into_iter()
        .find_map(|(t, d)| match t {
            Target::App(a) => Some((a, d)),
            Target::Mac => None,
        })
        .ok_or_else(|| format!("{app} has no window"))
}

pub fn click_screen_fallback(app: Option<AppTarget>, sx: f64, sy: f64) -> Result<(), String> {
    let t = match app {
        Some(a) if sx >= a.at.x && sy >= a.at.y && sx < a.at.x + a.size.x && sy < a.at.y + a.size.y => Target::App(a),
        _ if handed() => Target::Mac,
        _ => return Err("whole-screen click requires mac_take_over".into()),
    };
    let at = Point { x: sx, y: sy };
    mouse(t, MOVED, at, 0, 0)?;
    pause(30);
    mouse(t, 1, at, 0, 1)?;
    pause(30);
    mouse(t, 2, at, 0, 1)
}
pub fn type_text_fallback(app: Option<AppTarget>, text: &str) -> Result<(), String> {
    type_into(
        match app {
            Some(a) => Target::App(a),
            None if handed() => Target::Mac,
            None => return Err("whole-screen typing requires mac_take_over".into()),
        },
        text,
    )
}
fn target() -> Result<Target, String> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err("macOS isn't letting Hive control this Mac yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into());
    }
    let t = *TARGET.lock().unwrap();
    if matches!(t, Target::Mac) {
        check_handed()?;
    }
    Ok(t)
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
    // Whole-screen physical mouse & keyboard takeover ALWAYS asks the owner first (even in Developer Mode).
    let (ok, gave_up) = {
        let prompt = format!("{reason}\n\nAbout {minutes} min (auto-closes after {IDLE_HAND_BACK_SECS}s idle). Take back control anytime via the top bar or ⌃⌥⎋.");
        let child = Command::new("/usr/bin/osascript")
            .args(["-e", "on run a", "-e", "activate", "-e", "display alert \"Hive needs mouse & keyboard\" message (item 1 of a) buttons {\"Not now\", \"Approve\"} default button \"Approve\" giving up after 45", "-e", "end run", &prompt])
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        match child {
            Ok(ch) => {
                PROMPT_PID.store(ch.id(), std::sync::atomic::Ordering::SeqCst);
                let res = ch.wait_with_output();
                PROMPT_PID.store(0, std::sync::atomic::Ordering::SeqCst);
                res.map(|o| { let out = String::from_utf8_lossy(&o.stdout); let gu = out.contains("gave up:true"); (o.status.success() && out.contains("Approve") && !gu, gu) }).unwrap_or((false, false))
            }
            Err(_) => (false, false),
        }
    };
    if !ok {
        return Err(if gave_up {
            "Owner didn't respond within 45s (away from Mac) — native control prompt auto-dismissed. Continue without takeover.".into()
        } else {
            "The owner didn't hand the Mac over.".into()
        });
    }
    let t_title = a["task"]["title"].as_str().unwrap_or("").trim();
    *CONTROL_LABEL.lock().unwrap() = if t_title.is_empty() { reason.clone() } else { format!("{} — {reason}", hive_protocol::short(t_title, 48)) };
    let duration = std::time::Duration::from_secs(minutes * 60);
    let now_inst = Instant::now();
    let _ = std::fs::remove_file(revoke_file());
    let granted_at_ms = now_ms();
    *HANDED.lock().unwrap() = Some(Handover { end: now_inst + duration, granted_at_ms, last_activity: now_inst });
    control_indicator(Some(duration));
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let mut held = HANDED.lock().unwrap();
        let Some(cur) = *held else { break };
        if cur.granted_at_ms != granted_at_ms { break; }
        if revoked_since(granted_at_ms) {
            *held = None; break;
        }
        if cur.expired(Instant::now()) {
            *held = None; drop(held); control_indicator(None); break;
        }
    });
    let shot = match screenshot("") {
        Ok(shot) => shot,
        Err(e) => {
            give_back();
            return Err(e);
        }
    };
    Ok(takeover_approved_response(shot, minutes))
}
fn takeover_approved_response(mut shot: Value, minutes: u64) -> Value {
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
        if CGDisplayIsAsleep(CGMainDisplayID()) != 0 {
            return true;
        }
        let Some(s) = Retained::from_raw(CGSessionCopyCurrentDictionary() as *mut NSDictionary<NSString, AnyObject>)
        else {
            return true;
        };
        s.objectForKey(&NSString::from_str("CGSSessionScreenIsLocked"))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_some_and(|v| v.boolValue())
    }
}
fn screen_size() -> (f64, f64) {
    let r = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    (r.size.x, r.size.y)
}
fn point(t: Target, x: f64, y: f64) -> Result<Point, String> {
    let (at, size) = match t {
        Target::App(a) => (a.at, a.size),
        Target::Mac => {
            let (w, h) = screen_size();
            (Point { x: 0.0, y: 0.0 }, Point { x: w, y: h })
        }
    };
    if x < 0.0 || y < 0.0 || x >= size.x || y >= size.y {
        return Err(format!("({x:.0}, {y:.0}) is outside screenshot ({:.0}x{:.0})", size.x, size.y));
    }
    Ok(Point { x: at.x + x, y: at.y + y })
}
fn post(t: Target, make: impl FnOnce(Ref) -> Ref) -> Result<(), String> {
    if matches!(t, Target::Mac) {
        check_handed()?;
    }
    pulse_native_banner(t)?;
    static PRIVATE: OnceLock<usize> = OnceLock::new();
    unsafe {
        let e = make(match t {
            Target::App(_) => *PRIVATE.get_or_init(|| CGEventSourceCreate(-1) as usize) as Ref,
            Target::Mac => std::ptr::null(),
        });
        if e.is_null() {
            return Err("macOS didn't make the event".into());
        }
        match t {
            Target::App(a) => {
                for f in [91, 92] {
                    CGEventSetIntegerValueField(e, f, a.window as i64);
                }
                CGEventPostToPid(a.pid, e)
            }
            Target::Mac => CGEventPost(0, e),
        }
        CFRelease(e);
    }
    Ok(())
}
fn mouse(t: Target, kind: u32, at: Point, btn: u32, clicks: i64) -> Result<(), String> {
    post(t, |s| unsafe {
        let e = CGEventCreateMouseEvent(s, kind, at, btn);
        if !e.is_null() {
            CGEventSetFlags(e, 0);
            CGEventSetIntegerValueField(e, 1, clicks);
        }
        e
    })
}
pub fn click(x: f64, y: f64, right: bool, count: i64) -> Result<(), String> {
    let (t, (down, up, btn)) = (target()?, if right { (3, 4, 1) } else { (1, 2, 0) });
    let at = point(t, x, y)?;
    mouse(t, MOVED, at, 0, 0)?;
    pause(30);
    for n in 1..=count {
        mouse(t, down, at, btn, n)?;
        pause(30);
        mouse(t, up, at, btn, n)?;
        pause(40);
    }
    Ok(())
}
pub fn drag(x: f64, y: f64, to_x: f64, to_y: f64) -> Result<(), String> {
    let t = target()?;
    let (from, to) = (point(t, x, y)?, point(t, to_x, to_y)?);
    mouse(t, MOVED, from, 0, 0)?;
    pause(30);
    mouse(t, 1, from, 0, 1)?;
    pause(80);
    for i in 1..=12 {
        let f = i as f64 / 12.0;
        mouse(t, 6, Point { x: from.x + (to.x - from.x) * f, y: from.y + (to.y - from.y) * f }, 0, 1)?;
        pause(16);
    }
    mouse(t, 2, to, 0, 1)
}
pub fn scroll(x: f64, y: f64, dx: i64, dy: i64) -> Result<(), String> {
    let t = target()?;
    let at = point(t, x, y)?;
    mouse(t, MOVED, at, 0, 0)?;
    for i in 0..dy.abs().max(dx.abs()) {
        let (wy, wx) = (if i < dy.abs() { -dy.signum() } else { 0 }, if i < dx.abs() { -dx.signum() } else { 0 });
        post(t, |s| unsafe {
            let e = CGEventCreateScrollWheelEvent2(s, 1, 2, wy as i32, wx as i32, 0);
            if !e.is_null() {
                CGEventSetFlags(e, 0);
                CGEventSetLocation(e, at);
            }
            e
        })?;
        pause(20);
    }
    Ok(())
}
fn press(t: Target, code: u16, flags: u64) -> Result<(), String> {
    for down in [true, false] {
        post(t, |s| unsafe {
            let e = CGEventCreateKeyboardEvent(s, code, down);
            if !e.is_null() {
                CGEventSetFlags(e, flags);
            }
            e
        })?;
        pause(12);
    }
    Ok(())
}
#[path = "mac_auth.rs"]
mod auth;
#[path = "mac_apple.rs"]
pub mod apple;
pub use auth::{authenticate, type_password};

fn target_for(app: &str) -> Result<Target, String> {
    if !app.trim().is_empty() && !handed() {
        if !unsafe { AXIsProcessTrusted() } {
            return Err("macOS isn't letting Hive control this Mac yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into());
        }
        return Ok(Target::App(find_app_target(app)?.0));
    }
    target()
}
pub fn key(combo: &str, app: &str) -> Result<(), String> {
    let (t, (code, flags)) = (target_for(app)?, chord(combo)?);
    press(t, code, flags)
}
pub fn type_text(text: &str, app: &str) -> Result<(), String> {
    type_into(target_for(app)?, text)
}
fn type_into(t: Target, text: &str) -> Result<(), String> {
    for c in text.chars() {
        if c == '\n' {
            press(t, 36, 0)?;
            continue;
        }
        let mut u = [0u16; 2];
        let units = c.encode_utf16(&mut u);
        for down in [true, false] {
            post(t, |s| unsafe { unicode_event(CGEventCreateKeyboardEvent(s, 0, down), units) })?;
        }
        pause(4);
    }
    Ok(())
}
unsafe fn unicode_event(e: Ref, units: &[u16]) -> Ref {
    if !e.is_null() {
        CGEventSetFlags(e, 0);
        CGEventKeyboardSetUnicodeString(e, units.len(), units.as_ptr());
    }
    e
}
fn chord(combo: &str) -> Result<(u16, u64), String> {
    let low = combo.to_lowercase().replace(' ', "");
    let parts: Vec<&str> = low.split('+').collect();
    let (last, mods) = parts.split_last().filter(|(l, _)| !l.is_empty()).ok_or_else(|| format!("no key in {combo}"))?;
    let mut flags = 0;
    for m in mods {
        flags |= match *m {
            "cmd" | "command" | "meta" | "super" => 0x100000,
            "shift" => 0x20000,
            "alt" | "opt" | "option" => 0x80000,
            "ctrl" | "control" => 0x40000,
            "fn" => 0x800000,
            _ => return Err(format!("unknown modifier {m} in {combo}")),
        };
    }
    Ok((keycode(last).ok_or_else(|| format!("unknown key {last} in {combo}"))?, flags))
}
fn keycode(name: &str) -> Option<u16> {
    Some(match name {
        "return" | "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "delete" | "backspace" => 51,
        "escape" | "esc" => 53,
        "forwarddelete" | "forward_delete" => 117,
        "home" => 115,
        "end" => 119,
        "pageup" | "page_up" => 116,
        "pagedown" | "page_down" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => {
            if let Some(n) =
                name.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=12).contains(n))
            {
                return Some([122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][n - 1]);
            }
            let mut cs = name.chars();
            "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`"
                .find(cs.next().filter(|&c| c != '\0' && cs.next().is_none())?)? as u16
        }
    })
}
fn cursor() -> (f64, f64) {
    unsafe {
        let e = CGEventCreate(std::ptr::null());
        if e.is_null() { return (0.0, 0.0); }
        let p = CGEventGetLocation(e); CFRelease(e); (p.x, p.y)
    }
}
fn windows(app: &str) -> Result<Vec<(Target, String)>, String> {
    let list = unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(16, 0) as *mut NSArray<NSDictionary<NSString, AnyObject>>) }.ok_or("macOS didn't list windows")?;
    let get = |d: &NSDictionary<NSString, AnyObject>, k: &str| d.objectForKey(&NSString::from_str(k));
    let num = |v: Option<Retained<AnyObject>>| v.and_then(|v| v.downcast::<NSNumber>().ok()).map(|n| n.doubleValue()).unwrap_or(0.0);
    let txt = |v: Option<Retained<AnyObject>>| v.and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string()).unwrap_or_default();
    let want = app.trim().to_lowercase();
    let mut wins: Vec<_> = list.iter().filter_map(|d| {
        let b = get(&d, "kCGWindowBounds")?.downcast::<NSDictionary>().ok()?;
        let f = |k: &str| num(b.objectForKey(&NSString::from_str(k)));
        let (size, id) = (Point { x: f("Width"), y: f("Height") }, num(get(&d, "kCGWindowNumber")) as u32);
        let shown = || unsafe {
            let ids = NSArray::from_retained_slice(&[NSNumber::numberWithUnsignedInt(id)]);
            Retained::from_raw(CGSCopySpacesForWindows(CGSMainConnectionID(), 7, Retained::as_ptr(&ids).cast()) as *mut NSArray).is_some_and(|s| s.count() > 0)
        };
        (num(get(&d, "kCGWindowLayer")) == 0.0 && num(get(&d, "kCGWindowAlpha")) > 0.0 && size.x >= 50.0 && size.y >= 50.0 && shown()).then(|| {
            (txt(get(&d, "kCGWindowOwnerName")), txt(get(&d, "kCGWindowName")), Target::App(AppTarget { pid: num(get(&d, "kCGWindowOwnerPID")) as i32, window: id, at: Point { x: f("X"), y: f("Y") }, size }), get(&d, "kCGWindowIsOnscreen").is_none())
        })
    }).collect();
    wins.sort_by_key(|w| (w.1.is_empty(), w.3));
    let exact = !want.is_empty() && wins.iter().any(|w| w.0.to_lowercase() == want);
    let found: Vec<_> = wins.iter()
        .filter(|w| want.is_empty() || if exact { w.0.to_lowercase() == want } else { w.0.to_lowercase().contains(&want) })
        .map(|(o, title, t, _)| (*t, if title.is_empty() { o.clone() } else { format!("{o}'s window \"{title}\"") }))
        .collect();
    if found.is_empty() { Err(format!("{app} has no window (not open or minimized)")) } else { Ok(found) }
}
pub fn screenshot(app: &str) -> Result<Value, String> {
    let dir = std::env::temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't prepare screenshot dir: {e}"))?;
    let file = dir.join(format!("hive-shot-{}.jpg", std::process::id()));
    let p = file.to_string_lossy().into_owned();
    let tries = if app.trim().is_empty() { vec![(Target::Mac, String::new())] } else { ensure_app_windows(app)? };
    let mut failed = Vec::new();
    let (t, what, width) = tries.into_iter().find_map(|(t, what)| {
        let (args, width) = match t {
            Target::App(a) => (vec!["-x".into(), "-o".into(), "-l".into(), a.window.to_string()], a.size.x),
            Target::Mac => (vec!["-x".into(), "-m".into()], screen_size().0),
        };
        std::fs::remove_file(&file).ok();
        let out = Command::new("screencapture").args(&args).args(["-t", "jpg", &p]).output().ok()?;
        if out.status.success() && file.exists() { return Some((t, what, width)); }
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        failed.push(format!("{} ({})", if what.is_empty() { "screen" } else { &what }, if why.is_empty() { "no reason" } else { &why }));
        None
    }).ok_or_else(|| if !unsafe { CGPreflightScreenCaptureAccess() } { "Hive doesn't have Screen Recording permission on this Mac".into() } else { format!("screencapture failed: {}", failed.join(", ")) })?;
    Command::new("sips").args(["--resampleWidth", &(width as i64).to_string(), &p]).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
    let data = std::fs::read(&file).map_err(|e| e.to_string())?;
    std::fs::remove_file(&file).ok();
    *TARGET.lock().unwrap() = t;
    let text = match t {
        Target::App(_) => format!("{what}. Background app input active; owner keeps pointer/keyboard."),
        Target::Mac => { let (x, y) = cursor(); format!("Mac screen; pointer at ({x:.0}, {y:.0}). Whole-Mac input active.") }
    };
    Ok(json!({ "text": text, "images": [format!("data:image/jpeg;base64,{}", b64::encode(&data))] }))
}
pub fn tcc_status() -> (bool, bool) {
    unsafe { (AXIsProcessTrusted(), CGPreflightScreenCaptureAccess()) }
}

#[repr(C)]
struct StatVfs { f_bsize: std::ffi::c_ulong, f_frsize: std::ffi::c_ulong, f_blocks: u32, f_bfree: u32, f_bavail: u32, f_files: u32, f_ffree: u32, f_favail: u32, f_fsid: std::ffi::c_ulong, f_flag: std::ffi::c_ulong, f_namemax: std::ffi::c_ulong }
extern "C" { fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32; }
fn r1(v: f64) -> f64 { (v * 10.0).round() / 10.0 }
fn vitals_cmd(prog: &str, args: &[&str]) -> String { let mut c = Command::new(prog); c.args(args); hive_protocol::run_timed_cmd(c, 2).ok().filter(|(ok, _, _)| *ok).map(|(_, out, _)| out).unwrap_or_default() }
fn disk_vitals_at(path: &str) -> Option<(f64, f64, f64, f64)> {
    let cpath = std::ffi::CString::new(path).ok()?;
    let mut st = std::mem::MaybeUninit::<StatVfs>::zeroed();
    if unsafe { statvfs(cpath.as_ptr(), st.as_mut_ptr()) } != 0 { return None; }
    let st = unsafe { st.assume_init() };
    let unit = (if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize }) as f64;
    let (tot, free) = ((st.f_blocks as f64 * unit) / 1_073_741_824.0, (st.f_bavail as f64 * unit) / 1_073_741_824.0);
    let used = if tot > 0.0 { ((tot - free) / tot * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    let ino = if st.f_files > 0 { (st.f_files.saturating_sub(st.f_ffree) as f64 / st.f_files as f64 * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    Some((r1(free), r1(tot), r1(used), r1(ino)))
}
fn parse_sysctl_vitals(out: &str) -> (u32, f64, f64) {
    let mut ls = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let cores = ls.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let mem = ls.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let l1 = ls.next().and_then(|l| l.trim_matches(|c| matches!(c, '{' | '}' | ' ')).split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
    (cores, r1(mem as f64 / 1_073_741_824.0), (l1 * 100.0).round() / 100.0)
}
fn parse_vm_stat_avail_gb(out: &str, ram_total_gb: f64) -> f64 {
    let pg = out.lines().next().and_then(|l| l.split("page size of ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(16_384);
    let pages: u64 = out.lines().map(str::trim).filter(|t| ["Pages free:", "Pages inactive:", "Pages speculative:"].iter().any(|p| t.starts_with(p)))
        .filter_map(|t| t.split_once(':')?.1.trim().trim_end_matches('.').parse::<u64>().ok()).sum();
    let gb = (pages as f64 * pg as f64) / 1_073_741_824.0;
    r1(if ram_total_gb > 0.0 { gb.min(ram_total_gb) } else { gb })
}
fn parse_pmset_batt(out: &str) -> (Option<u8>, String) {
    (out.split_whitespace().find_map(|t| t.trim_end_matches(';').strip_suffix('%')?.parse::<u8>().ok().filter(|&p| p <= 100)), out.lines().next().and_then(|l| l.split('\'').nth(1)).map(str::trim).unwrap_or("").into())
}
fn parse_clamshell_closed(out: &str) -> Option<bool> {
    out.lines().find(|l| l.contains("\"AppleClamshellState\"")).and_then(|l| l.split_once('=')).and_then(|(_, v)| match v.trim().to_ascii_lowercase().as_str() { "yes" | "true" => Some(true), "no" | "false" => Some(false), _ => None })
}
fn parse_heavy_jobs(out: &str) -> (Value, u32) {
    let mut c = [0u32; 7];
    for line in out.lines() {
        let n = line.trim().rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        let idx = if n == "cargo" { Some(0) } else if n == "rustc" { Some(1) } else if n == "swiftc" { Some(2) } else if n == "swift-frontend" { Some(3) } else if n == "chromium" || n.starts_with("chromium ") { Some(4) } else if n == "chrome" || n == "google chrome" || n.starts_with("google chrome ") { Some(5) } else if n == "python" || n.starts_with("python3") { Some(6) } else { None };
        if let Some(i) = idx { c[i] += 1; }
    }
    (json!({"cargo":c[0],"rustc":c[1],"swiftc":c[2],"swift_frontend":c[3],"chromium":c[4],"chrome":c[5],"python":c[6]}), c.iter().sum())
}
pub fn collect_mac_vitals() -> Value {
    let (disk_free_gb, disk_total_gb, disk_used_pct, inode_pct) = disk_vitals_at("/").unwrap_or((0.0, 0.0, 0.0, 0.0));
    let (cpu_cores, ram_total_gb, load1) = parse_sysctl_vitals(&vitals_cmd("/usr/sbin/sysctl", &["-n", "hw.ncpu", "hw.memsize", "vm.loadavg"]));
    let ram_avail_gb = parse_vm_stat_avail_gb(&vitals_cmd("/usr/bin/vm_stat", &[]), ram_total_gb);
    let (battery_pct, power_source) = parse_pmset_batt(&vitals_cmd("/usr/bin/pmset", &["-g", "batt"]));
    let clamshell_closed = parse_clamshell_closed(&vitals_cmd("/usr/sbin/ioreg", &["-r", "-k", "AppleClamshellState", "-d", "4"]));
    let (heavy_jobs, heavy_jobs_total) = parse_heavy_jobs(&vitals_cmd("/bin/ps", &["-eo", "comm="]));
    json!({"collected_at":now_ms(),"disk_free_gb":disk_free_gb,"disk_total_gb":disk_total_gb,"disk_used_pct":disk_used_pct,"inode_pct":inode_pct,"ram_avail_gb":ram_avail_gb,"ram_total_gb":ram_total_gb,"cpu_cores":cpu_cores,"load1":load1,"battery_pct":battery_pct,"power_source":power_source,"clamshell_closed":clamshell_closed,"heavy_jobs":heavy_jobs,"heavy_jobs_total":heavy_jobs_total})
}

pub fn ensure_daemon_agent() -> bool {
    let exe = std::path::Path::new("/Applications/Hive.app/Contents/MacOS/hive");
    if !exe.exists() {
        return false;
    }
    let cur = std::env::current_exe().ok().and_then(|p| std::fs::canonicalize(p).ok());
    let target = std::fs::canonicalize(exe).ok();
    if cur != target {
        return false;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return false;
    }
    let plist = std::path::PathBuf::from(&home).join("Library/LaunchAgents/app.hive.daemon.plist");
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>app.hive.daemon</string><key>ProgramArguments</key><array><string>{}</string><string>daemon</string><string>--background</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n",
        exe.display()
    );
    let unchanged = std::fs::read_to_string(&plist).ok().as_deref() == Some(body.as_str());
    let cur_mtime = std::fs::metadata(exe)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let prev_mtime = std::fs::read_to_string(hive_protocol::conf_path("status"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["app_mtime"].as_i64())
        .unwrap_or(0);
    if unchanged
        && (prev_mtime == 0 || prev_mtime == cur_mtime)
        && Command::new("launchctl")
            .args(["list", "app.hive.daemon"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return true;
    }
    if let Some(d) = plist.parent() {
        std::fs::create_dir_all(d).ok();
    }
    if !unchanged && std::fs::write(&plist, body).is_err() {
        return false;
    }
    let p = plist.to_string_lossy().into_owned();
    Command::new("launchctl").args(["unload", &p]).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
    Command::new("launchctl")
        .args(["load", "-w", &p])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn install() {
    let dest = std::path::Path::new("/Applications/Hive.app");
    let home = std::env::var("HOME").unwrap_or_default();
    let app = std::env::current_exe().ok().and_then(|e| e.ancestors().nth(3).map(|a| a.to_path_buf()));
    if let Some(app) = app.filter(|a| crate::should_self_install(a, &home)) {
        if copy_app(&app, dest)
            && Command::new("open")
                .args(["-n"])
                .arg(dest)
                .args(["--args", "--replace"])
                .status()
                .is_ok_and(|s| s.success())
        {
            if let Some(img) = app.parent().filter(|v| v.starts_with("/Volumes")) {
                Command::new("/bin/sh")
                    .args(["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet"])
                    .arg(img)
                    .spawn()
                    .ok();
            }
            std::process::exit(0)
        }
    }
}
fn copy_app(app: &std::path::Path, dest: &std::path::Path) -> bool {
    let new = dest.with_extension("app.new");
    let old = dest.with_extension("old");
    std::fs::remove_dir_all(&new).ok();
    if !Command::new("ditto").arg("--noqtn").arg(app).arg(&new).status().is_ok_and(|s| s.success()) {
        std::fs::remove_dir_all(&new).ok();
        return false;
    }
    std::fs::remove_dir_all(&old).ok();
    let moved_old = dest.exists() && std::fs::rename(dest, &old).is_ok();
    if dest.exists() && !moved_old {
        std::fs::remove_dir_all(&new).ok();
        return false;
    }
    if std::fs::rename(&new, dest).is_ok() {
        if moved_old {
            std::fs::remove_dir_all(&old).ok();
        }
        true
    } else {
        if moved_old {
            std::fs::rename(&old, dest).ok();
        }
        std::fs::remove_dir_all(&new).ok();
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_clears_inherited_shortcut_modifiers() {
        unsafe {
            for down in [true, false] {
                let e = super::CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                assert!(!e.is_null());
                super::CGEventSetFlags(e, 0x1e0000);
                let e = super::unicode_event(e, &[0x61]);
                assert_eq!(super::CGEventGetFlags(e), 0);
                super::CFRelease(e);
            }
        }
        assert!(super::blocks_automation_popup("osascript -e 'tell application \"Microsoft Outlook\" to get name'"));
        assert!(!super::blocks_automation_popup("sqlite3 ~/Library/Safari/History.db 'select 1'"));
    }
}

mod ax {
    use crate::os::{self, AXIsProcessTrusted};
    use crate::ui::{self, UiElem, MAX_ITEMS};
    use std::{ffi::c_void, sync::Mutex};
    type CFTypeRef = *const c_void;
    const K_UTF8: u32 = 0x0800_0100;
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFStringCreateWithBytes(alloc: CFTypeRef, b: *const u8, n: isize, enc: u32, ext: bool) -> CFTypeRef;
        fn CFStringGetLength(s: CFTypeRef) -> isize;
        fn CFStringGetMaximumSizeForEncoding(n: isize, enc: u32) -> isize;
        fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, max: isize, enc: u32) -> bool;
        fn CFArrayGetTypeID() -> usize;
        fn CFArrayGetCount(arr: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(arr: CFTypeRef, i: isize) -> CFTypeRef;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(b: CFTypeRef) -> bool;
        static kCFBooleanTrue: CFTypeRef;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(num: CFTypeRef, kind: isize, ptr: *mut c_void) -> bool;
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> CFTypeRef;
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
        fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> i32;
        fn AXUIElementSetMessagingTimeout(el: CFTypeRef, secs: f32) -> i32;
        fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFTypeRef, val: *mut CFTypeRef) -> i32;
        fn AXUIElementIsAttributeSettable(el: CFTypeRef, attr: CFTypeRef, ok: *mut bool) -> i32;
        fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFTypeRef, val: CFTypeRef) -> i32;
        fn AXUIElementCopyActionNames(el: CFTypeRef, names: *mut CFTypeRef) -> i32;
        fn AXUIElementPerformAction(el: CFTypeRef, action: CFTypeRef) -> i32;
        fn AXValueGetTypeID() -> usize;
        fn AXValueGetValue(val: CFTypeRef, kind: u32, ptr: *mut c_void) -> bool;
    }
    struct CfRef(CFTypeRef);
    unsafe impl Send for CfRef {}
    impl CfRef {
        fn own(p: CFTypeRef) -> Option<Self> {
            (!p.is_null()).then_some(Self(p))
        }
        fn retain(p: CFTypeRef) -> Option<Self> {
            (!p.is_null()).then(|| {
                unsafe { CFRetain(p) };
                Self(p)
            })
        }
        fn ptr(&self) -> CFTypeRef {
            self.0
        }
    }
    impl Drop for CfRef {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }
    fn cf_str(s: &str) -> Option<CfRef> {
        CfRef::own(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, K_UTF8, false) })
    }
    fn cf_to_string(v: CFTypeRef) -> Option<String> {
        if v.is_null() {
            return None;
        }
        unsafe {
            let tid = CFGetTypeID(v);
            if tid == CFStringGetTypeID() {
                let max = CFStringGetMaximumSizeForEncoding(CFStringGetLength(v), K_UTF8) + 1;
                if max <= 1 {
                    return Some(String::new());
                }
                let mut buf = vec![0u8; max as usize];
                if CFStringGetCString(v, buf.as_mut_ptr(), max, K_UTF8) {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    return Some(String::from_utf8_lossy(&buf[..end]).into_owned());
                }
            } else if tid == CFBooleanGetTypeID() {
                return Some(if CFBooleanGetValue(v) { "true" } else { "false" }.into());
            } else if tid == CFNumberGetTypeID() {
                let (mut iv, mut fv) = (0i64, 0f64);
                if CFNumberGetValue(v, 4, (&mut iv as *mut i64).cast()) {
                    return Some(iv.to_string());
                }
                if CFNumberGetValue(v, 6, (&mut fv as *mut f64).cast()) {
                    return Some(format!("{fv:.2}"));
                }
            }
        }
        None
    }
    fn copy_attr(el: CFTypeRef, attr: &str) -> Option<CfRef> {
        let k = cf_str(attr)?;
        let mut o: CFTypeRef = std::ptr::null();
        (unsafe { AXUIElementCopyAttributeValue(el, k.ptr(), &mut o) } == 0).then(|| CfRef::own(o)).flatten()
    }
    fn attr_str(el: CFTypeRef, attr: &str) -> String {
        copy_attr(el, attr).and_then(|v| cf_to_string(v.ptr())).unwrap_or_default()
    }
    fn attr_bool(el: CFTypeRef, attr: &str, d: bool) -> bool {
        copy_attr(el, attr)
            .and_then(|v| unsafe { (CFGetTypeID(v.ptr()) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(v.ptr())) })
            .unwrap_or(d)
    }
    fn ax_val<T: Default>(el: CFTypeRef, attr: &str, kind: u32) -> Option<T> {
        let v = copy_attr(el, attr)?;
        let mut out = T::default();
        unsafe {
            (CFGetTypeID(v.ptr()) == AXValueGetTypeID() && AXValueGetValue(v.ptr(), kind, (&mut out as *mut T).cast()))
                .then_some(out)
        }
    }
    fn cf_array(arr: &CfRef) -> Vec<CFTypeRef> {
        unsafe {
            if CFGetTypeID(arr.ptr()) != CFArrayGetTypeID() {
                return vec![];
            }
            (0..CFArrayGetCount(arr.ptr()).max(0)).map(|i| CFArrayGetValueAtIndex(arr.ptr(), i)).collect()
        }
    }
    fn attr_children(el: CFTypeRef, attr: &str) -> Vec<CfRef> {
        copy_attr(el, attr).map(|a| cf_array(&a).into_iter().filter_map(CfRef::retain).collect()).unwrap_or_default()
    }
    fn action_names(el: CFTypeRef) -> Vec<String> {
        let mut o: CFTypeRef = std::ptr::null();
        if unsafe { AXUIElementCopyActionNames(el, &mut o) } != 0 {
            return vec![];
        }
        CfRef::own(o).map(|a| cf_array(&a).into_iter().filter_map(cf_to_string).collect()).unwrap_or_default()
    }
    fn is_settable(el: CFTypeRef, attr: &str) -> bool {
        let Some(k) = cf_str(attr) else { return false };
        let mut ok = false;
        unsafe { AXUIElementIsAttributeSettable(el, k.ptr(), &mut ok) == 0 && ok }
    }
    fn normalize_role(ax: &str) -> String {
        match ax.strip_prefix("AX").unwrap_or(ax).to_lowercase().as_str() {
            "statictext" => "text".into(),
            "popupbutton" => "popup".into(),
            "radiobutton" => "radio".into(),
            "disclosuretriangle" => "disclosure".into(),
            r => r.into(),
        }
    }
    fn is_container_role(ax: &str) -> bool {
        [
            "Application",
            "Window",
            "Group",
            "ScrollArea",
            "SplitGroup",
            "LayoutArea",
            "WebArea",
            "List",
            "Table",
            "Outline",
            "Unknown",
            "GenericElement",
            "Section",
            "Toolbar",
            "Sheet",
            "Drawer",
            "Popover",
        ]
        .contains(&ax.strip_prefix("AX").unwrap_or(ax))
    }
    fn is_text_role(ax: &str) -> bool {
        ["TextField", "TextArea", "SearchField", "ComboBox", "SecureTextField"]
            .contains(&ax.strip_prefix("AX").unwrap_or(ax))
    }

    struct CachedElem {
        el: CfRef,
        elem: UiElem,
        ax_actions: Vec<String>,
    }
    struct UiCache {
        target: Option<os::AppTarget>,
        elems: Vec<CachedElem>,
    }
    static CACHE: Mutex<UiCache> = Mutex::new(UiCache { target: None, elems: Vec::new() });

    fn walk(el: &CfRef, depth: usize, visited: &mut usize, out: &mut Vec<CachedElem>) {
        if depth > 28 || *visited >= 3000 || out.len() >= MAX_ITEMS {
            return;
        }
        *visited += 1;
        let (raw_role, subrole) = (attr_str(el.ptr(), "AXRole"), attr_str(el.ptr(), "AXSubrole"));
        if let (Some(pt), Some(sz)) =
            (ax_val::<CGPoint>(el.ptr(), "AXPosition", 1), ax_val::<CGSize>(el.ptr(), "AXSize", 2))
        {
            if sz.width >= 1.0 && sz.height >= 1.0 {
                let label = ui::clean_text(
                    &["AXTitle", "AXDescription", "AXPlaceholderValue"]
                        .iter()
                        .map(|a| attr_str(el.ptr(), a))
                        .find(|s| !s.is_empty())
                        .unwrap_or_default(),
                    80,
                );
                let value = if ui::is_sensitive_role(&raw_role, &subrole) {
                    String::new()
                } else {
                    ui::clean_text(&attr_str(el.ptr(), "AXValue"), 80)
                };
                let ax_actions = action_names(el.ptr());
                let (pressable, settable) = (
                    ax_actions.iter().any(|a| matches!(a.as_str(), "AXPress" | "AXConfirm" | "AXOpen" | "AXShowMenu")),
                    is_text_role(&raw_role) && is_settable(el.ptr(), "AXValue"),
                );
                if if is_container_role(&raw_role) {
                    pressable && (!label.is_empty() || !value.is_empty())
                } else {
                    pressable || settable || !label.is_empty() || !value.is_empty()
                } {
                    let mut actions = Vec::new();
                    if pressable {
                        actions.push("press".into());
                    }
                    if settable {
                        actions.push("set_value".into());
                    }
                    if let Some(kept) = CfRef::retain(el.ptr()) {
                        out.push(CachedElem {
                            el: kept,
                            elem: UiElem {
                                role: normalize_role(&raw_role),
                                label,
                                value,
                                x: pt.x,
                                y: pt.y,
                                w: sz.width,
                                h: sz.height,
                                enabled: attr_bool(el.ptr(), "AXEnabled", true),
                                actions,
                            },
                            ax_actions,
                        });
                    }
                }
            }
        }
        let mut ch = attr_children(el.ptr(), "AXVisibleChildren");
        if ch.is_empty() {
            ch = attr_children(el.ptr(), "AXChildren");
        }
        for c in &ch {
            if *visited >= 3000 || out.len() >= MAX_ITEMS {
                break;
            }
            walk(c, depth + 1, visited, out);
        }
    }
    fn collect_from_app(app_el: &CfRef) -> Vec<CachedElem> {
        let root = copy_attr(app_el.ptr(), "AXFocusedWindow")
            .or_else(|| attr_children(app_el.ptr(), "AXWindows").into_iter().next())
            .or_else(|| CfRef::retain(app_el.ptr()));
        let (mut visited, mut out) = (0, Vec::new());
        if let Some(r) = root {
            walk(&r, 0, &mut visited, &mut out);
        }
        out
    }
    fn require_trusted() -> Result<(), String> {
        if unsafe { AXIsProcessTrusted() } {
            Ok(())
        } else {
            Err("Enable Hive in System Settings > Accessibility.".into())
        }
    }
    fn cached(index: usize) -> Result<(CfRef, UiElem, Vec<String>, Option<os::AppTarget>), String> {
        let c = CACHE.lock().unwrap();
        let e = c.elems.get(index).ok_or_else(|| format!("No cached UI element [{index}]. Call read first."))?;
        Ok((CfRef::retain(e.el.ptr()).ok_or("invalid UI handle")?, e.elem.clone(), e.ax_actions.clone(), c.target))
    }
    pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
        require_trusted()?;
        let (app_el, header, target) = if app.trim().is_empty() {
            let sys = CfRef::own(unsafe { AXUIElementCreateSystemWide() })
                .ok_or("couldn't create macOS Accessibility handle")?;
            let focused = copy_attr(sys.ptr(), "AXFocusedApplication").ok_or("macOS reported no focused app")?;
            let mut pid = 0i32;
            unsafe { AXUIElementGetPid(focused.ptr(), &mut pid) };
            let title = attr_str(focused.ptr(), "AXTitle");
            (
                focused,
                if title.is_empty() {
                    format!("Frontmost app (pid {pid})")
                } else {
                    format!("App: {title} (pid {pid})")
                },
                None,
            )
        } else {
            let (t, desc) = os::find_app_target(app)?;
            (
                CfRef::own(unsafe { AXUIElementCreateApplication(t.pid) })
                    .ok_or_else(|| format!("couldn't open Accessibility handle for {app}"))?,
                format!("App: {desc} (pid {})", t.pid),
                Some(t),
            )
        };
        unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 1.0) };
        let mut found = collect_from_app(&app_el);
        if found.len() < 5 {
            if let Some(k) = cf_str("AXEnhancedUserInterface") {
                if unsafe { AXUIElementSetAttributeValue(app_el.ptr(), k.ptr(), kCFBooleanTrue) } == 0 {
                    let r = collect_from_app(&app_el);
                    if r.len() > found.len() {
                        found = r;
                    }
                }
            }
        }
        let summary: Vec<UiElem> = found.iter().map(|c| c.elem.clone()).collect();
        let text = ui::format_tree(&header, &summary, query);
        *CACHE.lock().unwrap() = UiCache { target, elems: found };
        Ok(text)
    }
    pub fn press_ui(index: usize) -> Result<String, String> {
        require_trusted()?;
        let (el, elem, ax_actions, target) = cached(index)?;
        unsafe { AXUIElementSetMessagingTimeout(el.ptr(), 1.5) };
        let mut tries: Vec<&str> = ["AXPress", "AXConfirm", "AXOpen", "AXShowMenu"]
            .into_iter()
            .filter(|a| ax_actions.iter().any(|h| h == a))
            .collect();
        if tries.is_empty() {
            tries.push("AXPress");
        }
        for act in tries {
            if let Some(k) = cf_str(act) {
                if unsafe { AXUIElementPerformAction(el.ptr(), k.ptr()) } == 0 {
                    return Ok(format!("Pressed [{index}] {} {:?} via {act}.", elem.role, elem.label));
                }
            }
        }
        let (cx, cy) = elem.center();
        if os::click_screen_fallback(target, cx, cy).is_ok() {
            return Ok(format!("Clicked [{index}] {} {:?} at ({cx:.0}, {cy:.0}).", elem.role, elem.label));
        }
        Err(format!("Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) did not accept AXPress.", elem.role, elem.label))
    }
    pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
        require_trusted()?;
        let (el, elem, _, target) = cached(index)?;
        unsafe { AXUIElementSetMessagingTimeout(el.ptr(), 1.5) };
        if let Some(k) = cf_str("AXFocused") {
            unsafe { AXUIElementSetAttributeValue(el.ptr(), k.ptr(), kCFBooleanTrue) };
        }
        if let (Some(k), Some(v)) = (cf_str("AXValue"), cf_str(text)) {
            if unsafe { AXUIElementSetAttributeValue(el.ptr(), k.ptr(), v.ptr()) } == 0 {
                return Ok(format!("Set value on [{index}] {} {:?}.", elem.role, elem.label));
            }
        }
        let (cx, cy) = elem.center();
        if os::click_screen_fallback(target, cx, cy).is_ok() {
            crate::common::pause(60);
            if os::type_text_fallback(target, text).is_ok() {
                return Ok(format!("Focused and typed into [{index}] {} {:?}.", elem.role, elem.label));
            }
        }
        Err(format!(
            "Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) does not allow setting AXValue directly.",
            elem.role, elem.label
        ))
    }
    pub struct PasswordField { el: CfRef, pub pid: i32, pub label: String, pub settable: bool, pub before_len: Option<usize> }
    fn value_len(el: CFTypeRef) -> Option<usize> {
        if let Some(v) = copy_attr(el, "AXNumberOfCharacters") {
            let mut iv = 0i64;
            if unsafe { CFGetTypeID(v.ptr()) == CFNumberGetTypeID() && CFNumberGetValue(v.ptr(), 4, (&mut iv as *mut i64).cast()) } {
                return Some(iv.max(0) as usize);
            }
        }
        let (r, sr) = (attr_str(el, "AXRole"), attr_str(el, "AXSubrole"));
        if ui::is_sensitive_role(&r, &sr) { return None; }
        copy_attr(el, "AXValue").and_then(|v| unsafe { (CFGetTypeID(v.ptr()) == CFStringGetTypeID()).then(|| CFStringGetLength(v.ptr()).max(0) as usize) })
    }
    fn field_from_el(el: CfRef) -> PasswordField {
        let mut pid = 0i32;
        unsafe { AXUIElementGetPid(el.ptr(), &mut pid) };
        let role = attr_str(el.ptr(), "AXRole");
        let label = ["AXTitle", "AXDescription", "AXPlaceholderValue"].iter().map(|a| attr_str(el.ptr(), a)).find(|s| !s.is_empty()).unwrap_or_else(|| normalize_role(&role));
        let settable = is_text_role(&role) && is_settable(el.ptr(), "AXValue");
        PasswordField { before_len: value_len(el.ptr()), el, pid, label, settable }
    }
    fn find_in_pid(pid: i32) -> Option<PasswordField> {
        let app_el = CfRef::own(unsafe { AXUIElementCreateApplication(pid) })?;
        unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 0.8) };
        if let Some(f) = copy_attr(app_el.ptr(), "AXFocusedUIElement").map(field_from_el) {
            if f.settable || f.label.to_ascii_lowercase().contains("password") { return Some(f); }
        }
        collect_from_app(&app_el).into_iter().find(|c| {
            let (r, sr) = (attr_str(c.el.ptr(), "AXRole"), attr_str(c.el.ptr(), "AXSubrole"));
            ui::is_sensitive_role(&r, &sr) || (is_text_role(&r) && c.elem.label.to_ascii_lowercase().contains("password"))
        }).map(|c| field_from_el(c.el))
    }
    pub fn find_password_field(app: &str, index: Option<usize>) -> Option<PasswordField> {
        if !unsafe { AXIsProcessTrusted() } { return None; }
        if let Some(i) = index { return cached(i).ok().map(|(el, _, _, _)| field_from_el(el)); }
        if !app.trim().is_empty() {
            if let Ok((t, _)) = os::find_app_target(app) { if let Some(f) = find_in_pid(t.pid) { return Some(f); } }
        }
        if let Some(f) = CfRef::own(unsafe { AXUIElementCreateSystemWide() }).and_then(|s| copy_attr(s.ptr(), "AXFocusedUIElement")).map(field_from_el) {
            return Some(f);
        }
        super::auth::auth_agent_pids().into_iter().find_map(find_in_pid)
    }
    pub fn set_password_value(pf: &PasswordField, secret: &str) -> Result<Option<usize>, String> {
        unsafe { AXUIElementSetMessagingTimeout(pf.el.ptr(), 1.5) };
        if let Some(k) = cf_str("AXFocused") { unsafe { AXUIElementSetAttributeValue(pf.el.ptr(), k.ptr(), kCFBooleanTrue) }; }
        let (Some(k), Some(v)) = (cf_str("AXValue"), cf_str(secret)) else { return Err("AXValue unavailable.".into()); };
        if unsafe { AXUIElementSetAttributeValue(pf.el.ptr(), k.ptr(), v.ptr()) } != 0 { return Err("AXValue rejected password.".into()); }
        crate::common::pause(50);
        Ok(value_len(pf.el.ptr()))
    }
    pub fn confirm_field(pf: &PasswordField) -> bool { cf_str("AXConfirm").is_some_and(|k| unsafe { AXUIElementPerformAction(pf.el.ptr(), k.ptr()) == 0 }) }
    pub fn measure_field(pf: &PasswordField) -> Option<usize> { value_len(pf.el.ptr()) }
    pub fn is_use_password_label(label: &str) -> bool {
        let l = label.trim().trim_end_matches(['.', '…']).trim().to_ascii_lowercase();
        l == "use password" || l == "enter password"
    }
    pub fn click_use_password_button() -> bool {
        if !unsafe { AXIsProcessTrusted() } { return false; }
        let mut apps: Vec<CfRef> = CfRef::own(unsafe { AXUIElementCreateSystemWide() }).and_then(|s| copy_attr(s.ptr(), "AXFocusedApplication")).into_iter().collect();
        for pid in super::auth::auth_agent_pids() {
            if let Some(a) = CfRef::own(unsafe { AXUIElementCreateApplication(pid) }) { apps.push(a); }
        }
        for app_el in apps {
            unsafe { AXUIElementSetMessagingTimeout(app_el.ptr(), 0.8) };
            for c in collect_from_app(&app_el) {
                if c.elem.role == "button" && c.elem.enabled && is_use_password_label(&c.elem.label) {
                    if cf_str("AXPress").is_some_and(|k| unsafe { AXUIElementPerformAction(c.el.ptr(), k.ptr()) == 0 }) { return true; }
                    let (cx, cy) = c.elem.center();
                    if os::click_screen_fallback(None, cx, cy).is_ok() { return true; }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod control_tests {
    use super::*;
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn shell_is_rejected_until_native_control_is_released() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(revoke_file());
        *HANDED.lock().unwrap() =
            Some(Handover { end: Instant::now() + std::time::Duration::from_secs(60), granted_at_ms: now_ms(), last_activity: Instant::now() });
        let result = crate::common::run("mac_shell", &json!({"command":"exit 99", "timeout":1}));
        *HANDED.lock().unwrap() = None;
        assert!(result.unwrap_err().contains("Hand back Mac control before running shell commands"));
    }

    #[test]
    fn owner_revoke_file_immediately_releases_native_control() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = revoke_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::remove_file(&path);
        let granted = now_ms();
        let now_inst = Instant::now();
        *HANDED.lock().unwrap() =
            Some(Handover { end: now_inst + std::time::Duration::from_secs(60), granted_at_ms: granted, last_activity: now_inst });
        *CONTROL_LABEL.lock().unwrap() = "Test Task — Click Install".into();
        control_indicator(Some(std::time::Duration::from_secs(60)));
        let raw_sig = std::fs::read_to_string(control_active_file()).unwrap_or_default();
        assert!(control_active_file().exists() && raw_sig.contains("|full|Test Task — Click Install"));
        assert!(handed());
        // Idle > IDLE_HAND_BACK_SECS must auto-expire even when end is still minutes away.
        assert!(Handover { end: now_inst + std::time::Duration::from_secs(600), granted_at_ms: granted, last_activity: now_inst }.expired(now_inst + std::time::Duration::from_secs(IDLE_HAND_BACK_SECS + 1)));
        std::fs::write(&path, (granted + 1).to_string()).unwrap();
        let err = check_handed().unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(err.contains("The owner took back Mac control"));
        assert!(!handed() && !control_active_file().exists());
        // Background per-app control must NEVER show the floating mouse/keyboard takeover banner.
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
        assert_eq!((parse_pmset_batt("Now drawing from 'Battery Power'\n -InternalBattery-0\t42%; discharging\n"), parse_pmset_batt("Now drawing from 'AC Power'\n")), ((Some(42), "Battery Power".into()), (None, "AC Power".into())));
        assert_eq!((parse_clamshell_closed("  \"AppleClamshellState\" = Yes\n"), parse_clamshell_closed("  \"AppleClamshellState\" = No\n"), parse_clamshell_closed("")), (Some(true), Some(false), None));
        let (hj, tot) = parse_heavy_jobs("/usr/bin/cargo\n/opt/rustc\n/usr/bin/swiftc\n/usr/bin/swift-frontend\n/opt/chromium\n/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n/venv/bin/python3\n/sbin/launchd\n");
        assert_eq!((tot, hj["cargo"].as_u64(), hj["rustc"].as_u64(), hj["swiftc"].as_u64(), hj["swift_frontend"].as_u64(), hj["chromium"].as_u64(), hj["chrome"].as_u64(), hj["python"].as_u64()), (7, Some(1), Some(1), Some(1), Some(1), Some(1), Some(1), Some(1)));
        let live = collect_mac_vitals();
        assert!(live["disk_total_gb"].as_f64().unwrap_or(0.0) > 1.0 && live["disk_free_gb"].as_f64().unwrap_or(-1.0) >= 0.0 && live["disk_free_gb"].as_f64().unwrap() <= live["disk_total_gb"].as_f64().unwrap() && (0.0..=100.0).contains(&live["inode_pct"].as_f64().unwrap_or(-1.0)));
        assert!(live["cpu_cores"].as_u64().unwrap_or(0) >= 1 && live["ram_total_gb"].as_f64().unwrap_or(0.0) > 0.0 && live["ram_avail_gb"].as_f64().unwrap_or(-1.0) <= live["ram_total_gb"].as_f64().unwrap() && live["heavy_jobs"].is_object());
    }
}
