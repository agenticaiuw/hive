//! Santa enforcement modes (`MONITOR` / `BLOCKLIST` / `LOCKDOWN`) and MDM policy storage.
//! Stored in `objects(kind='autopilot_mdm_policy')`; never reads private key contents or leaks secrets.

use crate::{args, db::{config::{validate_worker_url, AutopilotConfig}, now, Db}};
use serde_json::{json, Value};
use std::path::Path;

const POLICY_KIND: &str = "autopilot_mdm_policy";
const STR_KEYS: &[&str] = &["apns_cert_path", "apns_key_path", "apns_topic", "device_ca_cert_path", "pkg_path", "enrollment_topic", "enrollment_scep_challenge", "enrollment_ca_cert_path"];

/// Santa wire protocol defines `MONITOR` (1) and `LOCKDOWN` (2); `Blocklist` maps to `MONITOR` / `1`
/// on the wire while reporting `policy_mode = "BLOCKLIST"` and `enforce_blocklist = true`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SantaMode { #[default] Monitor, Blocklist, Lockdown }

impl SantaMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "MONITOR" | "1" => Some(Self::Monitor),
            "BLOCKLIST" => Some(Self::Blocklist),
            "LOCKDOWN" | "2" => Some(Self::Lockdown),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str { match self { Self::Monitor => "MONITOR", Self::Blocklist => "BLOCKLIST", Self::Lockdown => "LOCKDOWN" } }
    pub fn wire_mode(self) -> &'static str { match self { Self::Monitor | Self::Blocklist => "MONITOR", Self::Lockdown => "LOCKDOWN" } }
    pub fn client_mode_int(self) -> u8 { match self { Self::Monitor | Self::Blocklist => 1, Self::Lockdown => 2 } }
}

pub fn policy_santa_mode(policy: &Value) -> SantaMode { SantaMode::parse(policy["santa_mode"].as_str().unwrap_or("")).unwrap_or_default() }

pub fn build_preflight_response(mode: SantaMode) -> Value {
    json!({
        "client_mode": mode.wire_mode(), "policy_mode": mode.as_str(),
        "enforce_blocklist": matches!(mode, SantaMode::Blocklist | SantaMode::Lockdown),
        "batch_size": 100, "full_sync_interval": 60, "clean_sync": true,
        "enable_bundles": true, "enable_transitive_rules": true, "sync_type": "CLEAN"
    })
}

pub fn build_watch_items(cfg: &AutopilotConfig) -> Vec<Value> {
    let ids = if cfg.team_id.is_empty() { vec!["app.hive.mac".into()] } else { vec![format!("{}:app.hive.mac", cfg.team_id), format!("{}:app.hive.rootd", cfg.team_id)] };
    cfg.protected_paths.iter().enumerate().map(|(i, p)| json!({
        "name": format!("hive_guard_{i}"), "path": p, "rule_type": "PathsWithAllowedProcesses",
        "allow_read_access": false, "audit_only": false, "allowed_signing_ids": ids
    })).collect()
}

pub fn public_policy_json(policy: &Value) -> Value {
    let mut out = policy.clone();
    let has_ch = !policy["enrollment_scep_challenge"].as_str().unwrap_or("").is_empty();
    if let Some(m) = out.as_object_mut() {
        m.remove("enrollment_scep_challenge");
        m.insert("has_scep_challenge".into(), json!(has_ch));
        m.insert("santa_wire_mode".into(), json!(policy_santa_mode(policy).wire_mode()));
        for (pk, ek) in [("apns_cert_path", "apns_cert_exists"), ("apns_key_path", "apns_key_exists"), ("device_ca_cert_path", "device_ca_cert_exists"), ("pkg_path", "pkg_exists")] {
            let p = policy[pk].as_str().unwrap_or("").trim();
            m.insert(ek.into(), json!(!p.is_empty() && Path::new(p).is_file()));
        }
    }
    out
}

pub fn load_policy(db: &Db) -> Value {
    db.get("select data_json from objects where kind=? order by id desc limit 1", args!(POLICY_KIND))
        .and_then(|r| serde_json::from_str::<Value>(r["data_json"].as_str().unwrap_or("")).ok())
        .unwrap_or_else(|| json!({ "santa_mode": "MONITOR", "auth_mode": "disabled", "apns_sandbox": false }))
}

pub fn save_policy(db: &Db, patch: &Value) -> Result<Value, String> {
    let (mut p, ts) = (load_policy(db), now());
    if let Some(r) = patch["santa_mode"].as_str() { p["santa_mode"] = json!(SantaMode::parse(r).ok_or_else(|| format!("Invalid santa_mode '{r}'"))?.as_str()); }
    if let Some(r) = patch["auth_mode"].as_str() {
        let m = r.trim().to_ascii_lowercase();
        if !matches!(m.as_str(), "disabled" | "optional" | "strict") { return Err(format!("Invalid auth_mode '{r}'. Use disabled, optional, or strict.")); }
        p["auth_mode"] = json!(m);
    }
    if let Some(s) = patch["pkg_path"].as_str() {
        let t = s.trim();
        if !t.is_empty() { super::enrollment::validate_pkg_path(t)?; }
    }
    for &k in STR_KEYS { if let Some(s) = patch[k].as_str() { p[k] = json!(s.trim()); } }
    for k in ["enrollment_server_url", "enrollment_scep_url"] { if let Some(s) = patch[k].as_str() { p[k] = json!(validate_worker_url(s)?); } }
    for k in ["apns_sandbox", "apns_dry_run", "require_mtls_on_santa", "require_mtls_on_ext"] { if let Some(b) = patch[k].as_bool() { p[k] = json!(b); } }
    if let Some(row) = db.get("select id from objects where kind=? order by id desc limit 1", args!(POLICY_KIND)) {
        db.run("update objects set data_json=?, updated=? where id=?", args!(p.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    } else {
        db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values(?, 'owner', 'open', 'Hive MDM Policy', ?, ?, ?)", args!(POLICY_KIND, p.to_string(), ts, ts));
    }
    Ok(p)
}
