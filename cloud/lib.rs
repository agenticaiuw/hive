//! Shared Hive node protocol: HTTP client, Cloudflare Edge transport, device loop, auto-update, Base64, and MCP JSON-RPC.
// @synthesis: split cloud/lib.rs monolith into focused sibling modules while preserving 100% of hive_protocol::* exports.

pub mod addon;
pub mod b64;
pub mod diff_budget;
pub mod edit_diff;
pub mod embeddings;
pub mod mcp;
pub mod p2p;
#[cfg(feature = "phone")]
pub mod phone;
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

pub use {config::*, fs_util::*, naming::*, node_client::*, transcript::*, updater::*};

#[cfg(test)]
mod lib_tests;
