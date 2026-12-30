//! GUI payload, AppleScript/JXA foregrounding, headed browser, and `open` command detectors.

use super::parse::has_word;

pub(super) fn has_swift_objc_gui_window_payload(src: &str) -> Option<&'static str> {
    let creates = ["NSWindow", "NSPanel", "NSAlert", "NSWindowController"].iter().any(|k| src.contains(k));
    if !creates { return None; }
    let shows = [
        "orderFront", "orderBack", "makeKeyAndOrderFront",
        "NSApp.activate", "NSApplication.shared.activate", "activate(ignoringOtherApps",
        "NSApplication.shared.run(", "NSApp.run(", "[NSApp run]",
        "app.run(", "application.run(", "runModal",
        "setActivationPolicy(.regular)", "NSApplicationActivationPolicyRegular",
    ].iter().any(|k| src.contains(k))
        || (src.contains("NSApplication.shared") && src.contains(".run("));
    shows.then_some("ad-hoc AppKit GUI window script (NSWindow/NSPanel/NSAlert + window show/run)")
}

pub(super) fn has_python_gui_window_payload(src: &str) -> Option<&'static str> {
    let imports_appkit = ["AppKit", "Cocoa", "PyObjC"].iter().any(|k| src.contains(k));
    if imports_appkit {
        if let Some(why) = has_swift_objc_gui_window_payload(src) { return Some(why); }
        if (src.contains("NSWindow") || src.contains("NSPanel") || src.contains("NSAlert"))
            && (src.contains("orderFront") || src.contains("orderBack") || src.contains("makeKeyAndOrderFront") || src.contains("activateIgnoringOtherApps") || src.contains(".run("))
        {
            return Some("Python AppKit GUI window script");
        }
    }
    if (src.contains("tkinter") || src.contains("Tkinter")) && (src.contains("Tk(") || src.contains("mainloop(")) {
        return Some("Python tkinter GUI window script");
    }
    if (src.contains("QApplication") || src.contains("QMainWindow")) && (src.contains(".show(") || src.contains(".exec")) {
        return Some("Python Qt GUI window script");
    }
    if src.contains("webview.create_window") && src.contains("webview.start") {
        return Some("Python pywebview GUI window script");
    }
    None
}

pub(super) fn has_headless_false(src: &str) -> bool {
    let low = src.to_ascii_lowercase();
    let bytes = low.as_bytes();
    let mut off = 0;
    while let Some(i) = low[off..].find("headless") {
        let s = off + i;
        let left_ok = s == 0 || !(bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_');
        let mut p = s + "headless".len();
        if left_ok {
            while p < bytes.len() && bytes[p].is_ascii_whitespace() { p += 1; }
            if p < bytes.len() && matches!(bytes[p], b':' | b'=') {
                p += 1;
                while p < bytes.len() && bytes[p].is_ascii_whitespace() { p += 1; }
                if low[p..].starts_with("false") {
                    let end = p + 5;
                    if end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                        return true;
                    }
                }
            }
        }
        off = s + 1;
    }
    false
}

/// Inspects an AppleScript / JXA body for foreground activation, window creation, or System Events UI input.
pub fn check_osascript_body(body: &str) -> Option<&'static str> {
    let low = body.to_ascii_lowercase();
    if low.trim().is_empty() { return None; }
    let norm = low.split_whitespace().collect::<Vec<_>>().join(" ");
    if has_word(&norm, "to activate") || norm.contains(".activate()") {
        return Some("osascript foreground activation (`activate`)");
    }
    for line in low.lines() {
        let code = line.split("--").next().unwrap_or("");
        for clause in code.split(';') {
            if clause.trim() == "activate" {
                return Some("osascript foreground activation (`activate`)");
            }
        }
    }
    if (norm.contains("set frontmost") && norm.contains("to true")) || norm.contains("frontmost = true") {
        return Some("osascript foreground focus (`set frontmost to true`)");
    }
    if norm.contains("set visible") && norm.contains("to true") {
        return Some("osascript showing app/window (`set visible to true`)");
    }
    if ["make new window", "make new document", "make new browser window", "display dialog", "display alert", "choose file", "choose folder", "choose from list"]
        .iter()
        .any(|p| norm.contains(p))
    {
        return Some("osascript creating visible window or modal dialog");
    }
    let creates_apple_item = (norm.contains("calendar") && (norm.contains("make new event") || norm.contains(".event(")))
        || (norm.contains("reminders") && (norm.contains("make new reminder") || norm.contains(".reminder(")));
    if creates_apple_item && !norm.contains("[hive]") {
        return Some("raw osascript Calendar/Reminders creation missing `[Hive]` prefix — use `mac_apple` (`create_event`/`create_reminder`) instead");
    }
    if norm.contains("system events")
        && (has_word(&norm, "keystroke")
            || norm.contains("key code")
            || has_word(&norm, "click")
            || norm.contains("axpress")
            || norm.contains("axraise")
            || (norm.contains("set focused") && norm.contains("to true")))
    {
        return Some("osascript System Events foreground keystroke/click");
    }
    None
}

pub(super) fn check_open_segment(rest: &[String]) -> Option<&'static str> {
    let (mut has_bg, mut has_hide, mut has_help, mut has_target, mut skip_val) = (false, false, false, false, false);
    for tok in rest {
        if skip_val { skip_val = false; continue; }
        if tok == "--args" { break; }
        if tok == "--" { has_target = true; break; }
        if tok == "--help" { has_help = true; continue; }
        if tok == "--background" { has_bg = true; continue; }
        if tok == "--hide" { has_hide = true; continue; }
        if tok == "--reveal" { has_target = true; continue; }
        if matches!(tok.as_str(), "--env" | "--stdin" | "--stdout" | "--stderr") { skip_val = true; continue; }
        if tok.starts_with('-') && !tok.starts_with("--") && tok.len() > 1 {
            let flags = &tok[1..];
            if flags.contains('g') { has_bg = true; }
            if flags.contains('j') { has_hide = true; }
            if flags.chars().any(|c| matches!(c, 'a' | 'b' | 'e' | 't' | 'f' | 'R')) { has_target = true; }
            if flags.ends_with('a') || flags.ends_with('b') || flags.ends_with('h') || flags.ends_with('o') { skip_val = true; }
            continue;
        }
        if !tok.starts_with('-') && !tok.trim().is_empty() { has_target = true; }
    }
    if has_help || !has_target || (has_bg && has_hide) { None }
    else { Some("foreground macOS `open` command without `-g -j`") }
}
