//! macOS screen, mouse, keyboard, Accessibility UI tree, Apple EventKit, control handover, and /Applications self-install.
#[path = "mac_apple.rs"]
pub mod apple;
#[path = "mac_auth.rs"]
mod auth;
#[path = "mac_ctl/ax.rs"]
mod ax;
#[path = "mac_ctl/ax_auth.rs"]
mod ax_auth;
#[path = "mac_ctl/capture.rs"]
mod capture;
#[path = "mac_ctl/control.rs"]
mod control;
#[path = "mac_ctl/input.rs"]
mod input;
#[path = "mac_ctl/install.rs"]
mod install;
#[path = "mac_ctl/vitals.rs"]
mod vitals;
#[cfg(test)]
#[path = "mac_ctl/tests.rs"]
mod tests;

pub use auth::{authenticate, type_password};
pub use capture::{
    blocks_automation_popup, close_app, developer_mode, find_app_target, full_disk_access,
    list_apps, open_app, screenshot, tcc_status,
};
pub use control::{give_back, handed, take_over};
pub use input::{click, click_screen_fallback, drag, key, scroll, type_text, type_text_fallback};
pub use install::{ensure_daemon_agent, install, start_safari_extension_watchdog};
pub use vitals::collect_mac_vitals;

use control::{app_name_for_pid, target_for};
use input::{press, type_into};
use std::{ffi::c_void, process::Command};

pub const KIND: &str = "mac";
pub const NAME: &str = "Mac";
pub const SHELL: &str = "zsh";
pub const KEYS: &str = "cmd+space, return, cmd+shift+t, escape, down";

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

pub fn read_ui(app: &str, query: &str) -> Result<String, String> { ax::read_ui(app, query) }
pub fn press_ui(index: usize) -> Result<String, String> { ax::press_ui(index) }
pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> { ax::set_value_ui(index, text) }

pub(super) type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    pub(super) x: f64,
    pub(super) y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Rect {
    pub(super) origin: Point,
    pub(super) size: Point,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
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

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(super) fn CGEventCreate(s: Ref) -> Ref;
    pub(super) fn CGEventGetLocation(e: Ref) -> Point;
    pub(super) fn CGMainDisplayID() -> u32;
    pub(super) fn CGDisplayIsAsleep(d: u32) -> u32;
    pub(super) fn CGSessionCopyCurrentDictionary() -> Ref;
    pub(super) fn CGDisplayBounds(d: u32) -> Rect;
    pub(super) fn CGEventSourceCreate(st: i32) -> Ref;
    pub(super) fn CGEventCreateMouseEvent(s: Ref, k: u32, p: Point, b: u32) -> Ref;
    pub(super) fn CGEventCreateKeyboardEvent(s: Ref, k: u16, down: bool) -> Ref;
    pub(super) fn CGEventCreateScrollWheelEvent2(s: Ref, u: u32, c: u32, w1: i32, w2: i32, w3: i32) -> Ref;
    pub(super) fn CGEventSetIntegerValueField(e: Ref, f: u32, v: i64);
    pub(super) fn CGEventSetFlags(e: Ref, f: u64);
    #[cfg(test)]
    pub(super) fn CGEventGetFlags(e: Ref) -> u64;
    pub(super) fn CGEventSetLocation(e: Ref, p: Point);
    pub(super) fn CGEventKeyboardSetUnicodeString(e: Ref, n: usize, t: *const u16);
    pub(super) fn CGEventPostToPid(pid: i32, e: Ref);
    pub(super) fn CGEventPost(tap: u32, e: Ref);
    pub(super) fn CGWindowListCopyWindowInfo(opt: u32, rel: u32) -> Ref;
    pub(super) fn CGPreflightScreenCaptureAccess() -> bool;
    pub(super) fn CGSMainConnectionID() -> i32;
    pub(super) fn CGSCopySpacesForWindows(conn: i32, mask: i32, wins: Ref) -> Ref;
}
#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub fn AXIsProcessTrusted() -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(super) fn CFRelease(cf: Ref);
    #[cfg(not(test))]
    pub(super) fn CFNotificationCenterGetDistributedCenter() -> Ref;
    #[cfg(not(test))]
    pub(super) fn CFNotificationCenterPostNotification(center: Ref, name: Ref, object: Ref, info: Ref, immediately: bool);
}
