//! Shared Hive node protocol: HTTP client, Cloudflare Edge transport, device loop, auto-update, Base64, and MCP JSON-RPC.
// @synthesis: split cloud/lib.rs monolith into focused sibling modules while preserving 100% of hive_protocol::* exports.

pub mod addon;
pub mod b64;
pub mod diff_budget;
pub mod edit_diff;
pub mod embeddings;
pub mod mcp;
pub mod p2p;
pub mod process;
pub mod rules;
pub mod sync;

mod config;
mod fs_util;
mod naming;
mod node_client;
mod transcript;
mod updater;
mod updater_mac;

pub use config::*;
pub use fs_util::*;
pub use naming::*;
pub use node_client::*;
pub use transcript::*;
pub use updater::*;

#[cfg(test)]
mod lib_tests;
