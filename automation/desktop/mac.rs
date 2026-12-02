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
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub fn AXIsProcessTrusted() -> bool;
    pub fn AXIsProcessTrustedWithOptions(o: Ref) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: Ref);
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
static TARGET: Mutex<Target> = Mutex::new(Target::Mac);
static HANDED: Mutex<Option<Instant>> = Mutex::new(None);

pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
    ax::read_ui(app, query)
}
pub fn press_ui(index: usize) -> Result<String, String> {
    ax::press_ui(index)
}
pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
    ax::set_value_ui(index, text)
}
pub fn give_back() {
    *HANDED.lock().unwrap() = None;
}
pub fn handed() -> bool {
    HANDED
        .lock()
        .unwrap()
        .is_some_and(|end| Instant::now() <= end)
}
pub fn find_app_target(app: &str) -> Result<(AppTarget, String), String> {
    windows(app)?
        .into_iter()
        .find_map(|(t, d)| match t {
            Target::App(a) => Some((a, d)),
            Target::Mac => None,
        })
        .ok_or_else(|| format!("{app} has no window"))
}

pub fn click_screen_fallback(app: Option<AppTarget>, sx: f64, sy: f64) -> Result<(), String> {
    let t = match app {
        Some(a)
            if sx >= a.at.x && sy >= a.at.y && sx < a.at.x + a.size.x && sy < a.at.y + a.size.y =>
        {
            Target::App(a)
        }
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
    if matches!(t, Target::Mac) && !handed() {
        return Err("Whole-screen input needs mac_take_over(why, minutes), or target one app window via mac_screenshot(app).".into());
    }
    Ok(t)
}
pub fn take_over(a: &Value) -> Result<Value, String> {
    let (minutes, task, title) = (
        a["minutes"].as_u64().unwrap_or(10).clamp(1, 120),
        a["task"]["id"].as_i64().unwrap_or(0),
        a["task"]["title"].as_str().unwrap_or("A task").to_string(),
    );
    if away() {
        return Err("The owner isn't at the Mac (screen asleep or locked).".into());
    }
    bar::hand_over(
        &format!("#{task} {title}"),
        a["why"].as_str().unwrap_or(""),
        minutes,
    )?;
    *HANDED.lock().unwrap() = Some(Instant::now() + std::time::Duration::from_secs(minutes * 60));
    bar::follow(task, &title);
    let mut shot = screenshot("")?;
    shot["text"] = json!(format!("Handed over for {minutes}m. Use Mac input now and call mac_input(action=\"hand_back\") when done. {}", shot["text"].as_str().unwrap_or("")));
    Ok(shot)
}
fn away() -> bool {
    unsafe {
        if CGDisplayIsAsleep(CGMainDisplayID()) != 0 {
            return true;
        }
        let Some(s) = Retained::from_raw(
            CGSessionCopyCurrentDictionary() as *mut NSDictionary<NSString, AnyObject>
        ) else {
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
        return Err(format!(
            "({x:.0}, {y:.0}) is outside screenshot ({:.0}x{:.0})",
            size.x, size.y
        ));
    }
    Ok(Point {
        x: at.x + x,
        y: at.y + y,
    })
}
fn post(t: Target, make: impl FnOnce(Ref) -> Ref) -> Result<(), String> {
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
        mouse(
            t,
            6,
            Point {
                x: from.x + (to.x - from.x) * f,
                y: from.y + (to.y - from.y) * f,
            },
            0,
            1,
        )?;
        pause(16);
    }
    mouse(t, 2, to, 0, 1)
}
pub fn scroll(x: f64, y: f64, dx: i64, dy: i64) -> Result<(), String> {
    let t = target()?;
    let at = point(t, x, y)?;
    mouse(t, MOVED, at, 0, 0)?;
    for i in 0..dy.abs().max(dx.abs()) {
        let (wy, wx) = (
            if i < dy.abs() { -dy.signum() } else { 0 },
            if i < dx.abs() { -dx.signum() } else { 0 },
        );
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
pub fn key(combo: &str) -> Result<(), String> {
    let (t, (code, flags)) = (target()?, chord(combo)?);
    press(t, code, flags)
}
pub fn type_text(text: &str) -> Result<(), String> {
    type_into(target()?, text)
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
            post(t, |s| unsafe {
                unicode_event(CGEventCreateKeyboardEvent(s, 0, down), units)
            })?;
        }
        pause(4);
    }
    Ok(())
}
pub fn authenticate() -> Result<(), String> {
    if !matches!(target()?, Target::Mac) {
        return Err("Mac authentication needs a whole-Mac handover.".into());
    }
    let mut secret = read_device_credential("mac")?;
    let res = std::str::from_utf8(&secret)
        .map_err(|_| "Saved Mac credential isn't UTF-8.".to_string())
        .and_then(|s| {
            if s.is_empty() {
                Err("Saved Mac credential is empty.".into())
            } else {
                type_text(s)
            }
        });
    for b in &mut secret {
        unsafe {
            std::ptr::write_volatile(b, 0);
        }
    }
    res
}
fn read_device_credential(acc_name: &str) -> Result<Vec<u8>, String> {
    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecClass: Ref;
        static kSecClassGenericPassword: Ref;
        static kSecAttrService: Ref;
        static kSecAttrAccount: Ref;
        static kSecReturnData: Ref;
        fn SecKeychainSetUserInteractionAllowed(a: bool) -> i32;
        fn SecItemCopyMatching(q: Ref, r: *mut Ref) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: Ref;
        fn CFDictionaryCreate(
            a: Ref,
            k: *const Ref,
            v: *const Ref,
            n: isize,
            kc: Ref,
            vc: Ref,
        ) -> Ref;
        fn CFDataGetLength(d: Ref) -> isize;
        fn CFDataGetBytePtr(d: Ref) -> *const u8;
    }
    let (svc, acc) = (
        NSString::from_str("local.personal-agent.authentication"),
        NSString::from_str(acc_name),
    );
    unsafe {
        let (ks, vs) = (
            [kSecClass, kSecAttrService, kSecAttrAccount, kSecReturnData],
            [
                kSecClassGenericPassword,
                Retained::as_ptr(&svc).cast(),
                Retained::as_ptr(&acc).cast(),
                kCFBooleanTrue,
            ],
        );
        let q = CFDictionaryCreate(
            std::ptr::null(),
            ks.as_ptr(),
            vs.as_ptr(),
            4,
            std::ptr::null(),
            std::ptr::null(),
        );
        if q.is_null() {
            return Err("Couldn't prepare Mac authentication.".into());
        }
        SecKeychainSetUserInteractionAllowed(false);
        let mut data = std::ptr::null();
        let st = SecItemCopyMatching(q, &mut data);
        SecKeychainSetUserInteractionAllowed(true);
        CFRelease(q);
        if st != 0 || data.is_null() {
            let saved = Command::new("/usr/bin/security")
                .args([
                    "find-generic-password",
                    "-s",
                    "local.personal-agent.authentication",
                    "-a",
                    acc_name,
                    "-w",
                ])
                .output()
                .map_err(|_| format!("Saved credential unavailable (Keychain status {st})."))?;
            if !saved.status.success() {
                return Err(format!(
                    "Saved credential unavailable (Keychain status {st})."
                ));
            }
            let mut b = saved.stdout;
            if b.last() == Some(&b'\n') {
                b.pop();
            }
            return Ok(b);
        }
        let b = std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize)
            .to_vec();
        CFRelease(data);
        Ok(b)
    }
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
    let (last, mods) = parts
        .split_last()
        .filter(|(l, _)| !l.is_empty())
        .ok_or_else(|| format!("no key in {combo}"))?;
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
    Ok((
        keycode(last).ok_or_else(|| format!("unknown key {last} in {combo}"))?,
        flags,
    ))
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
            if let Some(n) = name
                .strip_prefix('f')
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| (1..=12).contains(n))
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
        if e.is_null() {
            return (0.0, 0.0);
        }
        let p = CGEventGetLocation(e);
        CFRelease(e);
        (p.x, p.y)
    }
}
fn windows(app: &str) -> Result<Vec<(Target, String)>, String> {
    let list = unsafe {
        Retained::from_raw(
            CGWindowListCopyWindowInfo(16, 0) as *mut NSArray<NSDictionary<NSString, AnyObject>>
        )
    }
    .ok_or("macOS didn't list windows")?;
    let get =
        |d: &NSDictionary<NSString, AnyObject>, k: &str| d.objectForKey(&NSString::from_str(k));
    let num = |v: Option<Retained<AnyObject>>| {
        v.and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.doubleValue())
            .unwrap_or(0.0)
    };
    let txt = |v: Option<Retained<AnyObject>>| {
        v.and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    let want = app.trim().to_lowercase();
    let mut wins: Vec<_> = list
        .iter()
        .filter_map(|d| {
            let b = get(&d, "kCGWindowBounds")?
                .downcast::<NSDictionary>()
                .ok()?;
            let f = |k: &str| num(b.objectForKey(&NSString::from_str(k)));
            let (size, id) = (
                Point {
                    x: f("Width"),
                    y: f("Height"),
                },
                num(get(&d, "kCGWindowNumber")) as u32,
            );
            let shown = || unsafe {
                let ids = NSArray::from_retained_slice(&[NSNumber::numberWithUnsignedInt(id)]);
                Retained::from_raw(CGSCopySpacesForWindows(
                    CGSMainConnectionID(),
                    7,
                    Retained::as_ptr(&ids).cast(),
                ) as *mut NSArray)
                .is_some_and(|s| s.count() > 0)
            };
            (num(get(&d, "kCGWindowLayer")) == 0.0
                && num(get(&d, "kCGWindowAlpha")) > 0.0
                && size.x >= 50.0
                && size.y >= 50.0
                && shown())
            .then(|| {
                (
                    txt(get(&d, "kCGWindowOwnerName")),
                    txt(get(&d, "kCGWindowName")),
                    Target::App(AppTarget {
                        pid: num(get(&d, "kCGWindowOwnerPID")) as i32,
                        window: id,
                        at: Point {
                            x: f("X"),
                            y: f("Y"),
                        },
                        size,
                    }),
                    get(&d, "kCGWindowIsOnscreen").is_none(),
                )
            })
        })
        .collect();
    wins.sort_by_key(|w| (w.1.is_empty(), w.3));
    let exact = wins.iter().any(|w| w.0.to_lowercase() == want);
    let found: Vec<_> = wins
        .iter()
        .filter(|w| {
            if exact {
                w.0.to_lowercase() == want
            } else {
                w.0.to_lowercase().contains(&want)
            }
        })
        .map(|(o, title, t, _)| {
            (
                *t,
                if title.is_empty() {
                    o.clone()
                } else {
                    format!("{o}'s window \"{title}\"")
                },
            )
        })
        .collect();
    if found.is_empty() {
        Err(format!("{app} has no window (not open or minimized)"))
    } else {
        Ok(found)
    }
}
pub fn screenshot(app: &str) -> Result<Value, String> {
    let dir = std::env::temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't prepare screenshot dir: {e}"))?;
    let file = dir.join(format!("hive-shot-{}.jpg", std::process::id()));
    let p = file.to_string_lossy().into_owned();
    let tries = if app.trim().is_empty() {
        vec![(Target::Mac, String::new())]
    } else {
        windows(app)?
    };
    let mut failed = Vec::new();
    let (t, what, width) = tries
        .into_iter()
        .find_map(|(t, what)| {
            let (args, width) = match t {
                Target::App(a) => (
                    vec!["-x".into(), "-o".into(), "-l".into(), a.window.to_string()],
                    a.size.x,
                ),
                Target::Mac => (vec!["-x".into(), "-m".into()], screen_size().0),
            };
            std::fs::remove_file(&file).ok();
            let out = Command::new("screencapture")
                .args(&args)
                .args(["-t", "jpg", &p])
                .output()
                .ok()?;
            if out.status.success() && file.exists() {
                return Some((t, what, width));
            }
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            failed.push(format!(
                "{} ({})",
                if what.is_empty() { "screen" } else { &what },
                if why.is_empty() { "no reason" } else { &why }
            ));
            None
        })
        .ok_or_else(|| {
            if !unsafe { CGPreflightScreenCaptureAccess() } {
                "Hive doesn't have Screen Recording permission on this Mac".into()
            } else {
                format!("screencapture failed: {}", failed.join(", "))
            }
        })?;
    Command::new("sips")
        .args(["--resampleWidth", &(width as i64).to_string(), &p])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok();
    let data = std::fs::read(&file).map_err(|e| e.to_string())?;
    std::fs::remove_file(&file).ok();
    *TARGET.lock().unwrap() = t;
    let text = match t {
        Target::App(_) => {
            format!("{what}. Background app input active; owner keeps pointer/keyboard.")
        }
        Target::Mac => {
            let (x, y) = cursor();
            format!("Mac screen; pointer at ({x:.0}, {y:.0}). Whole-Mac input active.")
        }
    };
    Ok(
        json!({ "text": text, "images": [format!("data:image/jpeg;base64,{}", b64::encode(&data))] }),
    )
}
pub fn install() {
    let dest = std::path::Path::new("/Applications/Hive.app");
    let app = std::env::current_exe()
        .ok()
        .and_then(|e| e.ancestors().nth(3).map(|a| a.to_path_buf()));
    if let Some(app) =
        app.filter(|a| a.extension().is_some_and(|e| e == "app") && a.as_path() != dest)
    {
        if copy_app(&app, dest)
            && Command::new("open")
                .arg(dest)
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
    std::fs::remove_dir_all(&new).ok();
    let ok = Command::new("ditto")
        .arg("--noqtn")
        .arg(app)
        .arg(&new)
        .status()
        .is_ok_and(|s| s.success())
        && (!dest.exists() || std::fs::remove_dir_all(dest).is_ok())
        && std::fs::rename(&new, dest).is_ok();
    if !ok {
        std::fs::remove_dir_all(&new).ok();
    }
    ok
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
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            b: *const u8,
            n: isize,
            enc: u32,
            ext: bool,
        ) -> CFTypeRef;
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
        fn AXUIElementCopyAttributeValue(
            el: CFTypeRef,
            attr: CFTypeRef,
            val: *mut CFTypeRef,
        ) -> i32;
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
        CfRef::own(unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                s.as_ptr(),
                s.len() as isize,
                K_UTF8,
                false,
            )
        })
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
                return Some(
                    if CFBooleanGetValue(v) {
                        "true"
                    } else {
                        "false"
                    }
                    .into(),
                );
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
        (unsafe { AXUIElementCopyAttributeValue(el, k.ptr(), &mut o) } == 0)
            .then(|| CfRef::own(o))
            .flatten()
    }
    fn attr_str(el: CFTypeRef, attr: &str) -> String {
        copy_attr(el, attr)
            .and_then(|v| cf_to_string(v.ptr()))
            .unwrap_or_default()
    }
    fn attr_bool(el: CFTypeRef, attr: &str, d: bool) -> bool {
        copy_attr(el, attr)
            .and_then(|v| unsafe {
                (CFGetTypeID(v.ptr()) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(v.ptr()))
            })
            .unwrap_or(d)
    }
    fn ax_val<T: Default>(el: CFTypeRef, attr: &str, kind: u32) -> Option<T> {
        let v = copy_attr(el, attr)?;
        let mut out = T::default();
        unsafe {
            (CFGetTypeID(v.ptr()) == AXValueGetTypeID()
                && AXValueGetValue(v.ptr(), kind, (&mut out as *mut T).cast()))
            .then_some(out)
        }
    }
    fn cf_array(arr: &CfRef) -> Vec<CFTypeRef> {
        unsafe {
            if CFGetTypeID(arr.ptr()) != CFArrayGetTypeID() {
                return vec![];
            }
            (0..CFArrayGetCount(arr.ptr()).max(0))
                .map(|i| CFArrayGetValueAtIndex(arr.ptr(), i))
                .collect()
        }
    }
    fn attr_children(el: CFTypeRef, attr: &str) -> Vec<CfRef> {
        copy_attr(el, attr)
            .map(|a| cf_array(&a).into_iter().filter_map(CfRef::retain).collect())
            .unwrap_or_default()
    }
    fn action_names(el: CFTypeRef) -> Vec<String> {
        let mut o: CFTypeRef = std::ptr::null();
        if unsafe { AXUIElementCopyActionNames(el, &mut o) } != 0 {
            return vec![];
        }
        CfRef::own(o)
            .map(|a| cf_array(&a).into_iter().filter_map(cf_to_string).collect())
            .unwrap_or_default()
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
        matches!(
            ax,
            "AXApplication"
                | "AXWindow"
                | "AXGroup"
                | "AXScrollArea"
                | "AXSplitGroup"
                | "AXLayoutArea"
                | "AXWebArea"
                | "AXList"
                | "AXTable"
                | "AXOutline"
                | "AXUnknown"
                | "AXGenericElement"
                | "AXSection"
                | "AXToolbar"
                | "AXSheet"
                | "AXDrawer"
                | "AXPopover"
        )
    }
    fn is_text_role(ax: &str) -> bool {
        matches!(
            ax,
            "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox" | "AXSecureTextField"
        )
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
    static CACHE: Mutex<UiCache> = Mutex::new(UiCache {
        target: None,
        elems: Vec::new(),
    });

    fn walk(el: &CfRef, depth: usize, visited: &mut usize, out: &mut Vec<CachedElem>) {
        if depth > 16 || *visited >= 1500 || out.len() >= MAX_ITEMS {
            return;
        }
        *visited += 1;
        let (raw_role, subrole) = (
            attr_str(el.ptr(), "AXRole"),
            attr_str(el.ptr(), "AXSubrole"),
        );
        if let (Some(pt), Some(sz)) = (
            ax_val::<CGPoint>(el.ptr(), "AXPosition", 1),
            ax_val::<CGSize>(el.ptr(), "AXSize", 2),
        ) {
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
                    ax_actions.iter().any(|a| {
                        matches!(
                            a.as_str(),
                            "AXPress" | "AXConfirm" | "AXOpen" | "AXShowMenu"
                        )
                    }),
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
            if *visited >= 1500 || out.len() >= MAX_ITEMS {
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
            Err("macOS isn't letting Hive access app UI yet: enable Hive in System Settings > Privacy & Security > Accessibility.".into())
        }
    }
    fn cached(index: usize) -> Result<(CfRef, UiElem, Vec<String>, Option<os::AppTarget>), String> {
        let c = CACHE.lock().unwrap();
        let e = c.elems.get(index).ok_or_else(|| format!("No cached UI element [{index}] ({} cached). Call mac_input(action=\"read\") first.", c.elems.len()))?;
        Ok((
            CfRef::retain(e.el.ptr()).ok_or("cached UI element handle is invalid")?,
            e.elem.clone(),
            e.ax_actions.clone(),
            c.target,
        ))
    }
    pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
        require_trusted()?;
        let (app_el, header, target) = if app.trim().is_empty() {
            let sys = CfRef::own(unsafe { AXUIElementCreateSystemWide() })
                .ok_or("couldn't create macOS Accessibility handle")?;
            let focused = copy_attr(sys.ptr(), "AXFocusedApplication")
                .ok_or("macOS reported no focused app")?;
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
                if unsafe { AXUIElementSetAttributeValue(app_el.ptr(), k.ptr(), kCFBooleanTrue) }
                    == 0
                {
                    let r = collect_from_app(&app_el);
                    if r.len() > found.len() {
                        found = r;
                    }
                }
            }
        }
        let summary: Vec<UiElem> = found.iter().map(|c| c.elem.clone()).collect();
        let text = ui::format_tree(&header, &summary, query);
        *CACHE.lock().unwrap() = UiCache {
            target,
            elems: found,
        };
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
                    return Ok(format!(
                        "Pressed [{index}] {} {:?} via {act}.",
                        elem.role, elem.label
                    ));
                }
            }
        }
        let (cx, cy) = elem.center();
        if os::click_screen_fallback(target, cx, cy).is_ok() {
            return Ok(format!(
                "Clicked [{index}] {} {:?} at ({cx:.0}, {cy:.0}).",
                elem.role, elem.label
            ));
        }
        Err(format!(
            "Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) did not accept AXPress.",
            elem.role, elem.label
        ))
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
                return Ok(format!(
                    "Set value on [{index}] {} {:?}.",
                    elem.role, elem.label
                ));
            }
        }
        let (cx, cy) = elem.center();
        if os::click_screen_fallback(target, cx, cy).is_ok() {
            crate::common::pause(60);
            if os::type_text_fallback(target, text).is_ok() {
                return Ok(format!(
                    "Focused and typed into [{index}] {} {:?}.",
                    elem.role, elem.label
                ));
            }
        }
        Err(format!("Element [{index}] {} {:?} at ({cx:.0}, {cy:.0}) does not allow setting AXValue directly.", elem.role, elem.label))
    }
}

pub mod apple {
    use serde_json::{json, Value};
    use std::{
        collections::HashMap,
        process::Command,
        sync::Mutex,
        time::{Duration, Instant},
    };
    const ACTIONS: &[&str] = &[
        "list_reminders",
        "create_reminder",
        "complete_reminder",
        "delete_reminder",
        "list_events",
        "create_event",
        "delete_event",
    ];
    static CACHE: Mutex<Option<HashMap<String, (Instant, Value)>>> = Mutex::new(None);
    fn s(v: &Value) -> &str {
        v.as_str().unwrap_or("").trim()
    }
    fn validate(a: &Value) -> Result<String, String> {
        let act = s(&a["action"]).to_ascii_lowercase();
        if !ACTIONS.contains(&act.as_str()) {
            return Err(format!(
                "Unknown mac_apple action '{act}'. Use: {}",
                ACTIONS.join(", ")
            ));
        }
        match act.as_str() {
            "create_reminder" if s(&a["title"]).is_empty() => {
                Err("create_reminder requires title.".into())
            }
            "complete_reminder" if s(&a["external_id"]).is_empty() && s(&a["title"]).is_empty() => {
                Err("complete_reminder requires external_id (or exact title).".into())
            }
            "delete_reminder" | "delete_event" if s(&a["external_id"]).is_empty() => {
                Err(format!("{act} requires external_id."))
            }
            "create_event"
                if s(&a["title"]).is_empty()
                    || s(&a["start"]).is_empty()
                    || s(&a["end"]).is_empty() =>
            {
                Err("create_event requires title and ISO-8601 start/end.".into())
            }
            _ => Ok(act),
        }
    }
    fn cache_key(action: &str, a: &Value) -> Option<String> {
        matches!(action, "list_reminders" | "list_events").then(|| format!("{action}:{a}"))
    }
    pub fn run(a: &Value) -> Result<Value, String> {
        let action = validate(a)?;
        if let Some(k) = cache_key(&action, a) {
            if let Some(hit) = CACHE
                .lock()
                .unwrap()
                .as_mut()
                .and_then(|m| match m.get(&k) {
                    Some((t, v)) if t.elapsed() <= Duration::from_secs(15) => Some(v.clone()),
                    _ => {
                        m.remove(&k);
                        None
                    }
                })
            {
                return Ok(hit);
            }
        }
        let out = Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", JXA_EVENTKIT])
            .env("HIVE_APPLE_REQ", a.to_string())
            .output()
            .map_err(|e| format!("Failed to invoke EventKit: {e}"))?;
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        );
        if !out.status.success() {
            return Err(if stderr.is_empty() {
                "EventKit call failed.".into()
            } else {
                stderr
            });
        }
        let parsed: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("Unexpected EventKit response ({e}): {stdout}"))?;
        if let Some(err) = parsed["error"].as_str().filter(|e| !e.is_empty()) {
            return Err(err.into());
        }
        let mut res = json!({ "text": serde_json::to_string(&parsed).unwrap_or(stdout) });
        if let Some(ext) = parsed["external_id"].as_str().filter(|s| !s.is_empty()) {
            res["external_id"] = json!(ext);
            res["apple_kind"] = json!(if action.contains("event") {
                "event"
            } else {
                "reminder"
            });
        }
        let mut g = CACHE.lock().unwrap();
        if let Some(k) = cache_key(&action, a) {
            g.get_or_insert_with(HashMap::new)
                .insert(k, (Instant::now(), res.clone()));
        } else if let Some(m) = g.as_mut() {
            m.clear();
        }
        Ok(res)
    }
    const JXA_EVENTKIT: &str = r#"ObjC.import("Foundation");ObjC.import("EventKit");
function run(){const req=JSON.parse(ObjC.unwrap($.NSProcessInfo.processInfo.environment.objectForKey("HIVE_APPLE_REQ")||"")||"{}"),act=String(req.action||"").trim().toLowerCase(),st=$.EKEventStore.alloc.init,iso=$.NSISO8601DateFormatter.alloc.init,isoF=$.NSISO8601DateFormatter.alloc.init;isoF.formatOptions=$.NSISO8601DateFormatWithInternetDateTime|$.NSISO8601DateFormatWithFractionalSeconds;
const s=x=>x&&!x.isNil()?ObjC.unwrap(x):"",pd=v=>{if(!v)return null;const t=String(v).trim();let d=isoF.dateFromString(t)||iso.dateFromString(t);if((!d||d.isNil())&&/^\d{4}-\d{2}-\d{2}$/.test(t))d=iso.dateFromString(t+"T09:00:00Z");return d&&!d.isNil()?d:null;},fd=d=>d&&!d.isNil()?s(iso.stringFromDate(d)):"",wait=(fn,sec)=>{const e=Date.now()+sec*1e3;while(!fn()&&Date.now()<e)$.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));};
const fc=(ent,n)=>{if(!n)return null;const w=String(n).trim().toLowerCase(),a=st.calendarsForEntityType(ent);for(let i=0;i<Number(a.count);i++){const c=a.objectAtIndex(i);if(s(c.title).toLowerCase()===w)return c;}return null;};
const fr=cs=>{let d=false,o=[];st.fetchRemindersMatchingPredicateCompletion(st.predicateForRemindersInCalendars(cs),r=>{if(r&&!r.isNil())for(let i=0;i<Number(r.count);i++)o.push(r.objectAtIndex(i));d=true;});wait(()=>d,15);return o;};
const due=c=>c&&!c.isNil()?fd($.NSCalendar.currentCalendar.dateFromComponents(c)):"",auth=ev=>{const ent=ev?$.EKEntityTypeEvent:$.EKEntityTypeReminder,a=Number($.EKEventStore.authorizationStatusForEntityType(ent)),l=ev?"Calendars":"Reminders";if(a===3)return null;if(a===1||a===2)return `macOS denied ${l} access: enable Hive in System Settings > Privacy & Security > ${l}.`;let d=false,ok=false,err="",cb=(g,e)=>{ok=Boolean(g);if(e&&!e.isNil())err=s(e.localizedDescription);d=true;};if(ev&&st.respondsToSelector("requestFullAccessToEventsWithCompletion:"))st.requestFullAccessToEventsWithCompletion(cb);else if(!ev&&st.respondsToSelector("requestFullAccessToRemindersWithCompletion:"))st.requestFullAccessToRemindersWithCompletion(cb);else st.requestAccessToEntityTypeCompletion(ent,cb);wait(()=>d,25);return ok?null:(err||`${l} permission not granted yet.`);};
try{const ae=auth(act.includes("event"));if(ae)return JSON.stringify({error:ae});const lim=Math.max(1,Math.min(Number(req.limit)||50,100));
if(act==="list_reminders"){const c=fc($.EKEntityTypeReminder,req.list),it=[];for(const r of fr(c?$.NSArray.arrayWithObject(c):null)){const dn=Boolean(r.completed);if(!req.include_completed&&dn)continue;it.push({external_id:s(r.calendarItemExternalIdentifier)||s(r.calendarItemIdentifier),title:s(r.title),list:s(r.calendar.title),due:due(r.dueDateComponents),completed:dn,priority:Number(r.priority||0),notes:s(r.notes).slice(0,300)});if(it.length>=lim)break;}return JSON.stringify({ok:true,count:it.length,reminders:it});}
if(act==="create_reminder"){const r=$.EKReminder.reminderWithEventStore(st),c=fc($.EKEntityTypeReminder,req.list)||st.defaultCalendarForNewReminders;if(!c||c.isNil())return JSON.stringify({error:"No default Reminders list."});r.title=String(req.title).trim();r.calendar=c;if(req.notes)r.notes=String(req.notes);if(req.priority)r.priority=Number(req.priority);if(req.due){const d=pd(req.due);if(!d)return JSON.stringify({error:"Invalid due date."});r.dueDateComponents=$.NSCalendar.currentCalendar.componentsFromDate($.NSCalendarUnitYear|$.NSCalendarUnitMonth|$.NSCalendarUnitDay|$.NSCalendarUnitHour|$.NSCalendarUnitMinute,d);}const e=Ref();if(!st.saveReminderCommitError(r,true,e))return JSON.stringify({error:e[0]?s(e[0].localizedDescription):"Save failed."});return JSON.stringify({ok:true,external_id:s(r.calendarItemExternalIdentifier)||s(r.calendarItemIdentifier),title:s(r.title),list:s(r.calendar.title),due:due(r.dueDateComponents)});}
if(act==="complete_reminder"||act==="delete_reminder"){const wid=String(req.external_id||"").trim(),wt=String(req.title||"").trim().toLowerCase(),ms=fr(null).filter(r=>wid?(s(r.calendarItemExternalIdentifier)===wid||s(r.calendarItemIdentifier)===wid):s(r.title).trim().toLowerCase()===wt);if(!ms.length)return JSON.stringify({error:"Reminder not found."});if(ms.length>1&&!wid)return JSON.stringify({error:"Multiple reminders match; pass external_id."});const r=ms[0],ext=s(r.calendarItemExternalIdentifier)||s(r.calendarItemIdentifier),e=Ref();if(act==="delete_reminder"){if(!st.removeReminderCommitError(r,true,e))return JSON.stringify({error:e[0]?s(e[0].localizedDescription):"Delete failed."});return JSON.stringify({ok:true,deleted:ext,title:s(r.title)});}r.completed=req.completed===undefined?true:Boolean(req.completed);if(!st.saveReminderCommitError(r,true,e))return JSON.stringify({error:e[0]?s(e[0].localizedDescription):"Update failed."});return JSON.stringify({ok:true,external_id:ext,title:s(r.title),completed:Boolean(r.completed)});}
if(act==="list_events"){const b=pd(req.start)||$.NSDate.date,en=pd(req.end)||$.NSDate.dateWithTimeIntervalSinceDate(7*86400,b),c=fc($.EKEntityTypeEvent,req.calendar),arr=st.eventsMatchingPredicate(st.predicateForEventsWithStartDateEndDateCalendars(b,en,c?$.NSArray.arrayWithObject(c):null)),evs=[];if(arr&&!arr.isNil())for(let i=0;i<Math.min(Number(arr.count),lim);i++){const ev=arr.objectAtIndex(i);evs.push({external_id:s(ev.calendarItemExternalIdentifier)||s(ev.eventIdentifier),title:s(ev.title),calendar:s(ev.calendar.title),start:fd(ev.startDate),end:fd(ev.endDate),all_day:Boolean(ev.allDay),location:s(ev.location),notes:s(ev.notes).slice(0,300)});}return JSON.stringify({ok:true,count:evs.length,events:evs});}
if(act==="create_event"){const b=pd(req.start),en=pd(req.end),c=fc($.EKEntityTypeEvent,req.calendar)||st.defaultCalendarForNewEvents;if(!b||!en)return JSON.stringify({error:"Invalid start/end timestamp."});if(!c||c.isNil())return JSON.stringify({error:"No default Calendar found."});const ev=$.EKEvent.eventWithEventStore(st);ev.title=String(req.title).trim();ev.startDate=b;ev.endDate=en;ev.allDay=Boolean(req.all_day);ev.calendar=c;if(req.location)ev.location=String(req.location);if(req.notes)ev.notes=String(req.notes);const e=Ref();if(!st.saveEventSpanCommitError(ev,$.EKSpanThisEvent,true,e))return JSON.stringify({error:e[0]?s(e[0].localizedDescription):"Save failed."});return JSON.stringify({ok:true,external_id:s(ev.calendarItemExternalIdentifier)||s(ev.eventIdentifier),title:s(ev.title),calendar:s(ev.calendar.title),start:fd(ev.startDate),end:fd(ev.endDate)});}
if(act==="delete_event"){const wid=String(req.external_id||"").trim();let ev=st.eventWithIdentifier(wid);if(!ev||ev.isNil()){const it=st.calendarItemsWithExternalIdentifier(wid);if(it&&!it.isNil()&&Number(it.count)>0)ev=it.objectAtIndex(0);}if(!ev||ev.isNil())return JSON.stringify({error:"Event not found."});const e=Ref();if(!st.removeEventSpanCommitError(ev,$.EKSpanThisEvent,true,e))return JSON.stringify({error:e[0]?s(e[0].localizedDescription):"Delete failed."});return JSON.stringify({ok:true,deleted:wid,title:s(ev.title)});}
return JSON.stringify({error:"Unsupported action: "+act});}catch(e){return JSON.stringify({error:String(e)});}}"#;
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn validates_apple_actions_and_cache_keys() {
            assert!(
                validate(&json!({"action":"bogus"})).is_err()
                    && validate(&json!({"action":"create_reminder"})).is_err()
                    && validate(&json!({"action":"create_reminder","title":"Buy milk"})).is_ok()
            );
            assert!(
                validate(&json!({"action":"complete_reminder"})).is_err()
                    && validate(&json!({"action":"complete_reminder","external_id":"abc"})).is_ok()
                    && validate(&json!({"action":"create_event","title":"Sync"})).is_err()
            );
            assert!(validate(&json!({"action":"create_event","title":"Sync","start":"2026-11-27T10:00:00Z","end":"2026-11-27T11:00:00Z"})).is_ok() && cache_key("list_reminders", &json!({})).is_some() && cache_key("create_reminder", &json!({})).is_none());
        }
    }
}

pub mod bar {
    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use objc2::{rc::Retained, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
        NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSEventMask, NSEventModifierFlags,
        NSEventType, NSFloatingWindowLevel, NSFont, NSMenu, NSMenuItem, NSPanel, NSScreen,
        NSStandardKeyBindingResponding, NSStatusBar, NSTextField, NSTextView,
        NSVariableStatusItemLength, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString};
    use serde_json::json;
    use std::{
        cell::{Cell, RefCell},
        ptr::NonNull,
        time::{Duration, Instant},
    };

    objc2::define_class!(
        #[unsafe(super(objc2_foundation::NSObject))] #[thread_kind = MainThreadOnly]
        struct HarnessSetup;
        impl HarnessSetup {
            #[unsafe(method(openDashboard:))] fn open_dashboard(&self, _: Option<&objc2_foundation::NSObject>) { crate::ide::open(); }
            #[unsafe(method(connectHarnesses:))] fn connect_harnesses(&self, _: Option<&objc2_foundation::NSObject>) {
                let mtm = MainThreadMarker::new().unwrap(); let a = NSAlert::new(mtm);
                a.setMessageText(&NSString::from_str("Connect agents to Hive")); a.setInformativeText(&NSString::from_str("Connect Claude Code, Codex, Gemini CLI, Antigravity and T3 Code providers to this Hive?"));
                a.addButtonWithTitle(&NSString::from_str("Connect")); a.addButtonWithTitle(&NSString::from_str("Cancel"));
                if a.runModal() != NSAlertFirstButtonReturn { return; }
                let res = crate::connect::run("all").unwrap_or_else(|e| format!("Setup failed: {e}"));
                let done = NSAlert::new(mtm); done.setMessageText(&NSString::from_str("Hive agent connections")); done.setInformativeText(&NSString::from_str(&res)); done.runModal();
            }
        }
    );
    struct Bar {
        panel: Retained<NSPanel>,
        field: Retained<NSTextField>,
        answer: Retained<NSTextField>,
    }
    thread_local! {
        static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
        static FOLLOW: RefCell<Option<(Retained<NSPanel>, Retained<NSTextView>, String)>> = const { RefCell::new(None) };
        static FN_DOWN: Cell<Option<Instant>> = const { Cell::new(None) };
        static APP: RefCell<String> = const { RefCell::new(String::new()) };
    }
    static ASKING: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }
    fn install_main_menu(mtm: MainThreadMarker, app: &NSApplication) {
        let bar = NSMenu::new(mtm);
        for (name, items) in [
            (
                "Hive",
                vec![
                    ("Open Hive", Some(objc2::sel!(openDashboard:)), "o"),
                    ("Quit Hive", Some(objc2::sel!(terminate:)), "q"),
                ],
            ),
            (
                "Edit",
                vec![
                    ("Undo", Some(objc2::sel!(undo:)), "z"),
                    ("Redo", Some(objc2::sel!(redo:)), "Z"),
                    ("Cut", Some(objc2::sel!(cut:)), "x"),
                    ("Copy", Some(objc2::sel!(copy:)), "c"),
                    ("Paste", Some(objc2::sel!(paste:)), "v"),
                    ("Select All", Some(objc2::sel!(selectAll:)), "a"),
                ],
            ),
            (
                "Window",
                vec![
                    ("Close Window", Some(objc2::sel!(performClose:)), "w"),
                    ("Minimize", Some(objc2::sel!(performMiniaturize:)), "m"),
                ],
            ),
        ] {
            let (top, sub) = (
                NSMenuItem::new(mtm),
                NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(name)),
            );
            for (t, s, k) in items {
                unsafe {
                    sub.addItem(&NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(t),
                        s,
                        &NSString::from_str(k),
                    ));
                }
            }
            top.setSubmenu(Some(&sub));
            bar.addItem(&top);
        }
        app.setMainMenu(Some(&bar));
    }
    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        install_main_menu(mtm, &app);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect(0.0, 0.0, 560.0, 150.0),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str("Hive"));
        panel.setLevel(NSFloatingWindowLevel);
        panel.setHidesOnDeactivate(false);
        unsafe { panel.setReleasedWhenClosed(false) };
        let field = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
        field.setPlaceholderString(Some(&NSString::from_str("Ask Hive…")));
        field.setFont(Some(&NSFont::systemFontOfSize(17.0)));
        field.setFrame(rect(16.0, 104.0, 528.0, 30.0));
        let answer = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
        answer.setSelectable(true);
        answer.setFrame(rect(16.0, 10.0, 528.0, 86.0));
        let view = panel.contentView().expect("panel view");
        view.addSubview(&field);
        view.addSubview(&answer);
        BAR.with(|b| {
            *b.borrow_mut() = Some(Bar {
                panel,
                field,
                answer,
            })
        });
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let (Some(btn), Some(logo)) = (item.button(mtm), app.applicationIconImage()) {
            logo.setSize(NSSize::new(20.0, 20.0));
            btn.setImage(Some(&logo));
        }
        let (menu, setup): (_, Retained<HarnessSetup>) = (NSMenu::new(mtm), unsafe {
            objc2::msg_send![HarnessSetup::alloc(mtm), init]
        });
        for (title, sel, key, target) in [
            ("Open Hive", objc2::sel!(openDashboard:), "o", true),
            ("Connect agents…", objc2::sel!(connectHarnesses:), "", true),
            ("Quit Hive", objc2::sel!(terminate:), "q", false),
        ] {
            let mi = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    Some(sel),
                    &NSString::from_str(key),
                )
            };
            if target {
                unsafe { mi.setTarget(Some(&setup)) };
            }
            menu.addItem(&mi);
        }
        std::mem::forget(setup);
        item.setMenu(Some(&menu));
        std::mem::forget(item);
        listen();
        crate::ide::open();
        app.run();
    }
    fn listen() {
        let prompt = NSDictionary::<NSString, NSNumber>::from_slices(
            &[&*NSString::from_str("AXTrustedCheckOptionPrompt")],
            &[&*NSNumber::numberWithBool(true)],
        );
        if unsafe { crate::os::AXIsProcessTrustedWithOptions(Retained::as_ptr(&prompt).cast()) } {
            return watch();
        }
        std::thread::spawn(|| {
            while !unsafe { crate::os::AXIsProcessTrusted() } {
                std::thread::sleep(Duration::from_secs(2));
            }
            DispatchQueue::main().exec_async(watch);
        });
    }
    fn watch() {
        let mask = NSEventMask::FlagsChanged | NSEventMask::KeyDown;
        let others = RcBlock::new(|e: NonNull<NSEvent>| seen(unsafe { e.as_ref() }));
        let own = RcBlock::new(|e: NonNull<NSEvent>| -> *mut NSEvent {
            if typed(unsafe { e.as_ref() }) {
                std::ptr::null_mut()
            } else {
                e.as_ptr()
            }
        });
        std::mem::forget(NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            mask, &others,
        ));
        std::mem::forget(unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &own)
        });
    }
    fn seen(e: &NSEvent) {
        if e.r#type() == NSEventType::FlagsChanged && e.keyCode() == 63 {
            if e.modifierFlags().contains(NSEventModifierFlags::Function) {
                FN_DOWN.set(Some(Instant::now()));
            } else if FN_DOWN
                .take()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(600))
            {
                toggle();
            }
        } else {
            FN_DOWN.set(None);
        }
    }
    fn typed(e: &NSEvent) -> bool {
        seen(e);
        if e.r#type() != NSEventType::KeyDown {
            return false;
        }
        if crate::ide::handle_key(e) {
            return true;
        }
        if !BAR.with(|b| {
            b.borrow()
                .as_ref()
                .is_some_and(|b| b.panel.isVisible() && b.panel.isKeyWindow())
        }) {
            return false;
        }
        match e.keyCode() {
            36 | 76 => {
                send();
                true
            }
            53 => {
                with(|b| b.panel.orderOut(None));
                true
            }
            _ => false,
        }
    }
    fn with(f: impl FnOnce(&Bar)) {
        BAR.with(|b| {
            if let Some(b) = b.borrow().as_ref() {
                f(b)
            }
        })
    }
    fn toggle() {
        with(|b| {
            if b.panel.isVisible() {
                return b.panel.orderOut(None);
            }
            APP.with(|a| {
                *a.borrow_mut() = NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .and_then(|a| a.localizedName())
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            });
            b.panel.center();
            b.panel.makeKeyAndOrderFront(None);
            b.panel.makeFirstResponder(Some(&b.field));
        });
    }
    fn send() {
        with(|b| {
            let text = b.field.stringValue().to_string();
            if text.trim().is_empty() {
                return;
            }
            b.field.setStringValue(&NSString::from_str(""));
            b.answer.setStringValue(&NSString::from_str(&format!(
                "“{text}”: sent, waiting for Hive…"
            )));
            let app = APP.with(|a| a.borrow().clone());
            std::thread::spawn(move || {
                let said = match crate::tailnet::load() {
                    None => "This Mac hasn't joined a Hive yet.".into(),
                    Some(c) => match hive_protocol::call(
                        &c,
                        "POST",
                        "/api/requests?wait=1",
                        Some(&json!({"text":text,"node":crate::os::KIND,"context":{"app":app}})),
                        180,
                    ) {
                        Ok((200, r)) => {
                            let ts: Vec<String> = r["tasks"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|t| {
                                    format!(
                                        "#{} {} ({})",
                                        t["id"],
                                        t["title"].as_str().unwrap_or(""),
                                        t["status"].as_str().unwrap_or("")
                                    )
                                })
                                .collect();
                            format!("{}\n{}", r["reply"].as_str().unwrap_or(""), ts.join("\n"))
                                .trim()
                                .into()
                        }
                        Ok((code, r)) => format!("Hive answered {code}: {r}"),
                        Err(e) => format!("Couldn't reach Hive: {e}"),
                    },
                };
                DispatchQueue::main().exec_async(move || {
                    with(|b| b.answer.setStringValue(&NSString::from_str(&said)))
                });
            });
        });
    }
    pub fn hand_over(who: &str, why: &str, minutes: u64) -> Result<(), String> {
        {
            let mut a = ASKING.lock().unwrap();
            if !a.is_empty() {
                return Err(format!("Already asking for the Mac for {a}."));
            }
            *a = who.into();
        }
        let ((tx, rx), who, text) = (std::sync::mpsc::channel(), who.to_string(), format!("{why}\n\nNeeds pointer & keyboard for ~{minutes}m. Close the log window to take your Mac back."));
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            let a = NSAlert::new(mtm);
            a.setMessageText(&NSString::from_str(&format!(
                "{who} is asking for your Mac"
            )));
            a.setInformativeText(&NSString::from_str(&text));
            a.addButtonWithTitle(&NSString::from_str("Hand over"));
            a.addButtonWithTitle(&NSString::from_str("Not now"));
            a.window().setLevel(NSFloatingWindowLevel);
            NSApplication::sharedApplication(mtm).activate();
            tx.send(a.runModal() == NSAlertFirstButtonReturn).ok();
        });
        let ok = rx
            .recv_timeout(Duration::from_secs(600))
            .unwrap_or_else(|_| {
                DispatchQueue::main().exec_async(|| {
                    NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
                        .abortModal()
                });
                false
            });
        ASKING.lock().unwrap().clear();
        if ok {
            Ok(())
        } else {
            Err("The owner didn't hand the Mac over.".into())
        }
    }
    pub fn follow(task: i64, title: &str) {
        let title = format!("#{task} {title} has your Mac: close to take it back");
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm),
                rect(0.0, 0.0, 480.0, 340.0),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Resizable
                    | NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered,
                false,
            );
            panel.setTitle(&NSString::from_str(&title));
            panel.setLevel(NSFloatingWindowLevel);
            panel.setHidesOnDeactivate(false);
            unsafe { panel.setReleasedWhenClosed(false) };
            let (scroll, view) = (
                NSTextView::scrollableTextView(mtm),
                panel.contentView().expect("panel view"),
            );
            scroll.setFrame(view.bounds());
            scroll.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            let text = scroll
                .documentView()
                .and_then(|v| v.downcast::<NSTextView>().ok())
                .expect("text view");
            text.setEditable(false);
            text.setFont(Some(&NSFont::systemFontOfSize(12.0)));
            view.addSubview(&scroll);
            if let Some(s) = NSScreen::mainScreen(mtm) {
                let f = s.visibleFrame();
                panel.setFrameOrigin(NSPoint::new(
                    f.origin.x + f.size.width - 496.0,
                    f.origin.y + f.size.height - 356.0,
                ));
            }
            panel.orderFrontRegardless();
            FOLLOW.with(|f| *f.borrow_mut() = Some((panel, text, String::new())));
        });
        std::thread::spawn(move || {
            let (c, mut after) = (crate::tailnet::load(), 0);
            loop {
                let mut lines = String::new();
                if let Some(Ok((200, r))) = c.as_ref().map(|c| {
                    hive_protocol::call(
                        c,
                        "GET",
                        &format!("/api/tasks/{task}?after={after}"),
                        None,
                        20,
                    )
                }) {
                    let log = r["log"].as_array().cloned().unwrap_or_default();
                    for e in log.iter().skip(if after == 0 {
                        log.len().saturating_sub(40)
                    } else {
                        0
                    }) {
                        lines += &format!(
                            "{}: {}\n",
                            e["who"].as_str().unwrap_or(""),
                            e["text"]
                                .as_str()
                                .unwrap_or("")
                                .chars()
                                .take(400)
                                .collect::<String>()
                                .trim()
                        );
                    }
                    after = log.last().and_then(|e| e["id"].as_i64()).unwrap_or(after);
                }
                let (tx, rx) = std::sync::mpsc::channel();
                DispatchQueue::main().exec_async(move || {
                    FOLLOW.with(|f| {
                        let mut f = f.borrow_mut();
                        let on = f.as_mut().is_some_and(|(p, t, all)| {
                            if !p.isVisible() || !crate::os::handed() {
                                p.close();
                                return false;
                            }
                            if !lines.is_empty() {
                                all.push_str(&lines);
                                t.setString(&NSString::from_str(all));
                                unsafe { t.scrollToEndOfDocument(None) };
                            }
                            true
                        });
                        if !on {
                            *f = None;
                        }
                        tx.send(on).ok();
                    })
                });
                if rx.recv().ok() != Some(true) {
                    crate::os::give_back();
                    return;
                }
                std::thread::sleep(Duration::from_millis(800));
            }
        });
    }
}
