#![cfg_attr(windows, windows_subsystem = "windows")]
//! Hive desktop node & native IDE: runs macOS/Windows tools, menu bar + native IDE, and AI harness hooks/MCP.
mod app_gen;
#[path = "harness/checkpoints.rs"]
pub mod checkpoints;
mod cli;
mod harness;
mod rootd;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;
#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use serde_json::Value;
    use std::process::Command;

    pub const KIND: &str = "linux";
    pub const NAME: &str = "Linux";
    pub const SHELL: &str = "sh";
    pub const KEYS: &str = "ctrl+c, alt+tab, enter, escape, down";

    pub fn host() -> String {
        std::fs::read_to_string("/etc/hostname").ok().or_else(|| std::env::var("HOSTNAME").ok())
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Linux".into())
    }
    pub fn shell(cmd: &str) -> Command { let mut c = Command::new("sh"); c.args(["-c", cmd]); c }
    fn unsupported<T>() -> Result<T, String> { Err("desktop UI automation is only supported on macOS and Windows".into()) }
    pub fn screenshot(_app: &str) -> Result<Value, String> { unsupported() }
    pub fn list_apps() -> String { "Open windows: (unsupported on Linux)".into() }
    pub fn open_app(_app: &str) -> Result<String, String> { unsupported() }
    pub fn close_app(_app: &str) -> Result<String, String> { unsupported() }
    pub fn full_disk_access() -> bool { true }
    pub fn developer_mode() -> bool { false }
    pub fn blocks_automation_popup(_cmd: &str) -> bool { false }
    pub fn read_ui(_app: &str, _query: &str) -> Result<String, String> { unsupported() }
    pub fn press_ui(_index: usize) -> Result<String, String> { unsupported() }
    pub fn set_value_ui(_index: usize, _text: &str) -> Result<String, String> { unsupported() }
    pub fn click(_x: f64, _y: f64, _right: bool, _count: i64) -> Result<(), String> { unsupported() }
    pub fn drag(_x: f64, _y: f64, _to_x: f64, _to_y: f64) -> Result<(), String> { unsupported() }
    pub fn scroll(_x: f64, _y: f64, _dx: i64, _dy: i64) -> Result<(), String> { unsupported() }
    pub fn type_text(_text: &str, _app: &str) -> Result<(), String> { unsupported() }
    pub fn type_password(_secret: &str, _app: &str, _index: Option<usize>, _enter: bool) -> Result<String, String> { unsupported() }
    pub fn tcc_status() -> (bool, bool) { (true, true) }
    pub fn key(_combo: &str, _app: &str) -> Result<(), String> { unsupported() }
}

pub(crate) use cli::common;
#[cfg(any(target_os = "macos", test))]
pub(crate) use cli::daemon::should_self_install;
#[cfg(not(test))]
pub(crate) use cli::setup::open;
pub(crate) use cli::setup::{p2p, save};
#[cfg(any(target_os = "macos", windows))]
pub(crate) use cli::ui;
#[cfg(test)]
pub(crate) use harness::mcp;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    cli::commands::dispatch(&args);
}
