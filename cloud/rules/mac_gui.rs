//! Deterministic background macOS GUI window & focus-steal guard.
//! Shared by Hive server (`mac_shell`/`mac_apple`), external harness `PreToolUse`, and the Mac node.

mod check;
mod detectors;
mod parse;

pub use check::{
    check_mac_apple_foreground, check_mac_background_window_cmd,
    check_mac_background_window_cmd_local,
};
pub use detectors::check_osascript_body;

#[cfg(test)]
mod tests;
