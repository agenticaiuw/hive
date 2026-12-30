//! Desktop CLI subcommands, daemon runtime, local server setup, browser bridge, and shared tool dispatch.
pub mod browser_bridge;
pub mod commands;
pub mod common;
pub mod daemon;
pub mod local;
#[cfg(target_os = "macos")]
pub mod phone_setup;
pub mod setup;
#[cfg(any(target_os = "macos", windows))]
pub mod ui;
pub mod wait_inbox;
#[cfg(test)]
mod tests;
