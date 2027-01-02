//! Built-in optional Hive Server Autopilot engine: Apple MDM, Declarative Device Management (DDM),
//! North Pole Security Santa Sync (FAA + CEL + netd telemetry), and pure-Rust CRX3 hosting.
//! Runs directly inside `hive-server` when a device is not already managed by an external MDM add-on.

pub mod apns;
pub mod auth;
pub mod enrollment;
pub mod profiles;
pub mod santa_policy;

mod admin_routes;
mod public_routes;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_security;

pub use admin_routes::handle_admin;
pub use crate::db::config::{
    autopilot_config_json as config_json, load_autopilot_config as load_config,
    save_autopilot_config as save_config,
};
pub use enrollment::{handle_public_pkg, PUBLIC_HIVE_PKG_PATH};
pub use public_routes::handle_public;
pub use santa_policy::{load_policy, save_policy};

use crate::args;
use crate::db::{now, Db};
use profiles::{hex_short, pack_crx3};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(super) fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

pub struct MdmCtx<'a> {
    pub db: &'a Db,
    pub state: &'a Path,
    pub repo: Option<&'a Path>,
    pub local: &'a str,
    pub version: &'a str,
    pub call_node: &'a dyn Fn(&Value, &str, &Value, i64, u64) -> Result<Value, String>,
}

pub(super) fn browser_ext_dir(state: &Path, repo: Option<&Path>) -> Option<PathBuf> {
    browser_ext_dir_with_fallback(state, repo, repo.is_none().then(|| Path::new("/opt/hive/harness/browser")))
}

pub(super) fn browser_ext_dir_with_fallback(state: &Path, repo: Option<&Path>, system_fallback: Option<&Path>) -> Option<PathBuf> {
    if let Some(repo) = repo {
        let p = repo.join("harness/browser");
        if p.join("manifest.json").exists() { return Some(p); }
    } else if let Some(fallback) = system_fallback {
        if fallback.join("manifest.json").exists() { return Some(fallback.to_path_buf()); }
    }
    let state_ext = state.join("mdm/browser-ext");
    if state_ext.join("manifest.json").exists() { return Some(state_ext); }
    None
}

pub fn ensure_crx3(db: &Db, state: &Path, repo: Option<&Path>, host_override: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
    let dir = browser_ext_dir(state, repo).ok_or_else(|| "Browser extension source directory not found.".to_string())?;
    let key_path = state.join("mdm/crx-key.pkcs8");
    let cfg = load_config(db);
    let host = host_override
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .or_else(|| (!cfg.server_host.is_empty()).then_some(cfg.server_host.as_str()));
    pack_crx3(&dir, &key_path, host)
}

pub fn enqueue_command(db: &Db, udid: &str, command_type: &str, params: &Value) -> String {
    let uuid = format!("hive-cmd-{}-{}", now(), hex_short(&format!("{udid}:{command_type}:{}", params)));
    db.run(
        "insert into mdm_commands(uuid, udid, command_type, payload_json, status, created, updated) values(?, ?, ?, ?, 'queued', ?, ?)",
        args!(uuid, udid, command_type, params.to_string(), now(), now()),
    );
    uuid
}

pub fn allow_santa_rule(
    db: &Db,
    identifier: &str,
    rule_type: &str,
    policy: &str,
    cel_expr: &str,
    custom_msg: &str,
    ttl_secs: i64,
) -> Value {
    let ts = now();
    let expires_at = if ttl_secs > 0 { ts + ttl_secs * 1000 } else { 0 };
    db.run(
        "insert into santa_rules(identifier, rule_type, policy, cel_expr, custom_msg, expires_at, created) values(?, ?, ?, ?, ?, ?, ?) \
         on conflict(identifier, rule_type) do update set policy=excluded.policy, cel_expr=excluded.cel_expr, custom_msg=excluded.custom_msg, expires_at=excluded.expires_at",
        args!(identifier, rule_type, policy, cel_expr, custom_msg, expires_at, ts),
    );
    json!({
        "ok": true,
        "identifier": identifier,
        "rule_type": rule_type,
        "policy": policy,
        "cel_expr": cel_expr,
        "expires_at": expires_at
    })
}

pub(super) fn db_upsert_device(db: &Db, udid: &str, name: &str, platform: &str, os_ver: &str, ts: i64) {
    db.run(
        "insert into mdm_devices(udid, name, platform, os_version, push_magic, topic, token_b64, enrolled, last_seen) values(?, ?, ?, ?, '', '', '', 1, ?) \
         on conflict(udid) do update set name=excluded.name, platform=excluded.platform, os_version=excluded.os_version, enrolled=1, last_seen=excluded.last_seen",
        args!(udid, name, platform, os_ver, ts),
    );
}

pub fn supervision_benefits_summary() -> Value {
    json!({
        "tier1_default": {
            "title": "Standard Hive (Zero Setup)",
            "wipe_required": false,
            "summary": "Drag Hive.app to Applications and open. Zero MDM profiles, zero device wipe, works out of the box."
        },
        "mac_autopilot": {
            "title": "Mac Autopilot (1 Double-Click)",
            "wipe_required": false,
            "benefits": [
                "Permanent Full Disk Access, Accessibility, Calendar, Reminders & curated AppleEvents that survive every app update",
                "Eliminates macOS 15+ monthly Screen Recording re-authorization popups forever",
                "Auto-installs Hive's browser extension in Chrome, Brave, Edge & Safari (DDM AlwaysOn) with zero unzipping",
                "Optional root helper (app.hive.rootd) & North Pole Santa kernel file/execution guardrails"
            ],
            "limits": [
                "One-time Screen Recording & Mic consent still required by Apple; SecurityAgent dialogs keep kernel Secure Event Input.",
                "Apple allows one MDM server per device. If your iPhone/Mac is already managed by an external MDM add-on, manage it there instead of enrolling here."
            ]
        },
        "ios_supervised": {
            "title": "Supervised iPhone / iPad (Optional Power Tier)",
            "wipe_required": true,
            "wipe_note": "Apple requires a one-time Apple Configurator backup → erase → restore on personal phones. Completely optional.",
            "benefits": [
                "Zero-paste HTTPS auto-pairing (via Managed App Config) on launch #1",
                "Pre-authorized loopback VPN tunnel with zero Face ID / Passcode VPN prompt",
                "Safari Web Extension auto-enabled (AlwaysOn, all sites) via Apple DDM",
                "Live app discovery & remote wake when evicted; silent MDM app updates require Ad Hoc/Enterprise or App Store/TestFlight signing; Apple Development builds update via in-app 1-tap OTA."
            ],
            "limits": [
                "Apple allows one MDM server per device. If your iPhone/Mac is already managed by an external MDM add-on, manage it there instead of enrolling here.",
                "Free Apple IDs still require SideStore (Apple validates code signing even under MDM). Closed-app wake word uses iOS Vocal Shortcuts."
            ]
        }
    })
}
