//! macOS window enumeration, background app lifecycle, screenshot capture, and TCC / MDM capability probes.
use super::control::TARGET;
use super::input::screen_size;
use super::{
    AXIsProcessTrusted, AppTarget, CFRelease, CGEventCreate, CGEventGetLocation,
    CGPreflightScreenCaptureAccess, CGSCopySpacesForWindows, CGSMainConnectionID,
    CGWindowListCopyWindowInfo, Point, Target,
};
use crate::common::pause;
use hive_protocol::b64;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use serde_json::{json, Value};
use std::process::{Command, Stdio};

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
    unsafe {
        let app: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if !app.is_null() { let _: bool = objc2::msg_send![app, activateWithOptions: 2usize]; }
    }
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

pub fn developer_mode() -> bool {
    std::fs::read_to_string(hive_protocol::conf_path("developer"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v["enabled"] == true)
}

pub fn full_disk_access() -> bool {
    let b = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library");
    [b.join("Safari/History.db"), b.join("Messages/chat.db")].iter().any(|p| std::fs::File::open(p).is_ok())
        || std::fs::read_dir(b.join("Mail")).is_ok()
}

fn ensure_app_windows(app: &str) -> Result<Vec<(Target, String)>, String> {
    if let Ok(found) = windows(app) { return Ok(found); }
    let name = app.trim();
    if name.is_empty() { return Err("Give an app name to open (call mac_input(action=\"list_apps\") to see installed apps).".into()); }
    let prev_pid = frontmost_pid();
    if let Ok(o) = Command::new("open").args(["-g", "-a", name]).stdout(Stdio::null()).stderr(Stdio::piped()).output() {
        if !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return Err(if err.is_empty() { format!("Could not open app '{name}'.") } else { err });
        }
    }
    for _ in 0..12 {
        restore_focus(prev_pid);
        pause(250);
        restore_focus(prev_pid);
        if let Ok(found) = windows(name) { return Ok(found); }
    }
    Err(format!("{name} opened in the background but has no visible window yet."))
}

pub fn close_app(app: &str) -> Result<String, String> {
    let name = app.trim();
    if name.is_empty() { return Err("Give an app name to close.".into()); }
    let pids: std::collections::HashSet<i32> = windows(name)?.into_iter().filter_map(|(t, _)| match t { Target::App(a) => Some(a.pid), _ => None }).collect();
    for pid in &pids {
        unsafe {
            let o: *mut AnyObject = objc2::msg_send![objc2::class!(NSRunningApplication), runningApplicationWithProcessIdentifier: *pid];
            if !o.is_null() { let _: bool = objc2::msg_send![o, terminate]; }
        }
    }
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

fn cursor() -> (f64, f64) {
    unsafe {
        let e = CGEventCreate(std::ptr::null());
        if e.is_null() { return (0.0, 0.0); }
        let p = CGEventGetLocation(e);
        CFRelease(e);
        (p.x, p.y)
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
