//! CoreGraphics synthetic mouse, scroll, and keyboard input dispatch for macOS.
use super::control::{check_handed, handed, pulse_native_banner, target, target_for};
use super::{
    AppTarget, CFRelease, CGDisplayBounds, CGEventCreateKeyboardEvent, CGEventCreateMouseEvent,
    CGEventCreateScrollWheelEvent2, CGEventKeyboardSetUnicodeString, CGEventPost, CGEventPostToPid,
    CGEventSetFlags, CGEventSetIntegerValueField, CGEventSetLocation, CGEventSourceCreate,
    CGMainDisplayID, Point, Ref, Target,
};
use crate::common::pause;
use std::sync::OnceLock;

const MOVED: u32 = 5;

pub(super) fn screen_size() -> (f64, f64) {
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
    if matches!(t, Target::Mac) { check_handed()?; }
    pulse_native_banner(t)?;
    static PRIVATE: OnceLock<usize> = OnceLock::new();
    unsafe {
        let e = make(match t {
            Target::App(_) => *PRIVATE.get_or_init(|| CGEventSourceCreate(-1) as usize) as Ref,
            Target::Mac => std::ptr::null(),
        });
        if e.is_null() { return Err("macOS didn't make the event".into()); }
        match t {
            Target::App(a) => {
                for f in [91, 92] { CGEventSetIntegerValueField(e, f, a.window as i64); }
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

pub(super) fn press(t: Target, code: u16, flags: u64) -> Result<(), String> {
    for down in [true, false] {
        post(t, |s| unsafe {
            let e = CGEventCreateKeyboardEvent(s, code, down);
            if !e.is_null() { CGEventSetFlags(e, flags); }
            e
        })?;
        pause(12);
    }
    Ok(())
}

pub fn key(combo: &str, app: &str) -> Result<(), String> {
    let (t, (code, flags)) = (target_for(app)?, chord(combo)?);
    press(t, code, flags)
}

pub fn type_text(text: &str, app: &str) -> Result<(), String> { type_into(target_for(app)?, text) }

pub(super) fn type_into(t: Target, text: &str) -> Result<(), String> {
    for c in text.chars() {
        if c == '\n' { press(t, 36, 0)?; continue; }
        let mut u = [0u16; 2];
        let units = c.encode_utf16(&mut u);
        for down in [true, false] {
            post(t, |s| unsafe { unicode_event(CGEventCreateKeyboardEvent(s, 0, down), units) })?;
        }
        pause(4);
    }
    Ok(())
}

pub(super) unsafe fn unicode_event(e: Ref, units: &[u16]) -> Ref {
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
            if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=12).contains(n)) {
                return Some([122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111][n - 1]);
            }
            let mut cs = name.chars();
            "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`"
                .find(cs.next().filter(|&c| c != '\0' && cs.next().is_none())?)? as u16
        }
    })
}
