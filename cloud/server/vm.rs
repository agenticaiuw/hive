//! VM helpers: screen capture, encrypted credentials vault, self-reinstall, first-run onboarding, and SQLite backup.

mod accounts;
mod cli_download;
mod cli_fetch;
mod git;
mod login;
pub mod migrate;
mod reinstall;
pub mod setup;
mod window;
mod x11;

pub use git::{
    head_sha, recent_changes, repo_needs_update, server_bin_mtime, server_bin_updated,
};
pub use reinstall::{reinstall_build, restart_server, Reinstall};
pub use x11::{screen, type_card_field, type_password};

#[cfg(test)]
mod tests;
