//! `com.apple.mdm` enrollment `.mobileconfig` builder and `Hive.pkg` handler (zero hardcoded secrets/URLs).

use super::profiles::{det_uuid, plist_wrap, xml_escape};
use crate::{db::config::{validate_worker_url, AutopilotConfig}, http::Res};
use hive_protocol::b64;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

pub const ENROLLMENT_PROFILE_ID: &str = "app.hive.autopilot.enrollment";
const MAX_PKG_BYTES: u64 = 512 * 1024 * 1024;

fn pstr<'a>(policy: &'a Value, k: &str) -> &'a str { policy[k].as_str().unwrap_or("").trim() }

fn load_public_ca_b64(p: &str) -> Result<Option<String>, String> {
    if p.is_empty() { return Ok(None); }
    if !Path::new(p).is_file() { return Err(format!("enrollment_ca_cert_path not found: {p}")); }
    let raw = std::fs::read(p).map_err(|e| format!("Failed reading CA cert: {e}"))?;
    if let Ok(text) = std::str::from_utf8(&raw) {
        if text.contains("PRIVATE KEY") { return Err("Refusing to embed private key in enrollment profile.".into()); }
        if let (Some(s), Some(e)) = (text.find("-----BEGIN CERTIFICATE-----"), text.find("-----END CERTIFICATE-----")) {
            return Ok(Some(b64::encode(&b64::decode(&text[s + 27..e]).filter(|b| !b.is_empty()).ok_or("Invalid CA PEM.")?)));
        }
    }
    Ok(Some(b64::encode(&raw)))
}

pub fn build_enrollment_profile(cfg: &AutopilotConfig, policy: &Value, fallback_worker_url: Option<&str>) -> Result<String, String> {
    let raw_url = if !pstr(policy, "enrollment_server_url").is_empty() { pstr(policy, "enrollment_server_url").to_string() }
        else if let Some(w) = fallback_worker_url.map(str::trim).filter(|s| !s.is_empty()) { w.to_string() }
        else if !cfg.server_host.trim().is_empty() {
            let h = cfg.server_host.trim();
            if h.starts_with("http://") || h.starts_with("https://") { h.to_string() } else { format!("https://{h}") }
        } else { return Err("Configure enrollment_server_url, worker_url, or server_host first.".into()); };
    let base = validate_worker_url(&raw_url)?;
    let topic = Some(pstr(policy, "enrollment_topic")).filter(|s| !s.is_empty()).unwrap_or_else(|| pstr(policy, "apns_topic"));
    if topic.is_empty() || topic.chars().any(|c| c.is_whitespace() || c.is_control()) { return Err("Configure a valid enrollment_topic or apns_topic.".into()); }
    let scep_url = validate_worker_url(pstr(policy, "enrollment_scep_url"))?;
    let mut payloads = Vec::new();
    if let Some(ca_b64) = load_public_ca_b64(pstr(policy, "enrollment_ca_cert_path"))? {
        payloads.push(format!("<dict><key>PayloadType</key><string>com.apple.security.root</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{ENROLLMENT_PROFILE_ID}.ca</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Root CA</string><key>PayloadContent</key><data>{ca_b64}</data></dict>", det_uuid("hive.mdm.enroll.ca")));
    }
    let id_uuid = if !scep_url.is_empty() {
        let uuid = det_uuid(&format!("hive.mdm.enroll.scep:{scep_url}"));
        let ch = pstr(policy, "enrollment_scep_challenge");
        let ch_xml = if ch.is_empty() { String::new() } else { format!("<key>Challenge</key><string>{}</string>", xml_escape(ch)) };
        payloads.push(format!("<dict><key>PayloadType</key><string>com.apple.security.scep</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{ENROLLMENT_PROFILE_ID}.scep</string><key>PayloadUUID</key><string>{uuid}</string><key>PayloadDisplayName</key><string>Hive MDM Device Identity</string><key>PayloadContent</key><dict><key>URL</key><string>{}</string><key>Name</key><string>Hive MDM Device Identity</string>{ch_xml}<key>Keysize</key><integer>2048</integer><key>Key Type</key><string>RSA</string><key>Key Usage</key><integer>5</integer></dict></dict>", xml_escape(&scep_url)));
        uuid
    } else { det_uuid(&format!("hive.mdm.enroll.identity:{base}:{topic}")) };
    let dev = if policy["apns_sandbox"].as_bool().unwrap_or(false) { "<true/>" } else { "<false/>" };
    payloads.push(format!("<dict><key>PayloadType</key><string>com.apple.mdm</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{ENROLLMENT_PROFILE_ID}.mdm</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive Device Management</string><key>IdentityCertificateUUID</key><string>{}</string><key>Topic</key><string>{}</string><key>ServerURL</key><string>{}/mdm/connect</string><key>CheckInURL</key><string>{}/mdm/checkin</string><key>AccessRights</key><integer>8191</integer><key>SignMessage</key><true/><key>CheckOutWhenRemoved</key><true/><key>UseDevelopmentAPNS</key>{dev}<key>ServerCapabilities</key><array><string>com.apple.mdm.per-user-connections</string><string>com.apple.mdm.bootstraptoken</string></array></dict>", det_uuid(&format!("hive.mdm.enroll.mdm:{base}:{topic}")), xml_escape(&id_uuid), xml_escape(topic), xml_escape(&base), xml_escape(&base)));
    Ok(plist_wrap(&format!("<dict><key>PayloadType</key><string>Configuration</string><key>PayloadVersion</key><integer>1</integer><key>PayloadIdentifier</key><string>{ENROLLMENT_PROFILE_ID}</string><key>PayloadUUID</key><string>{}</string><key>PayloadDisplayName</key><string>Hive MDM Enrollment</string><key>PayloadOrganization</key><string>Hive Self-Hosted</string><key>PayloadRemovalDisallowed</key><false/><key>PayloadContent</key><array>{}</array></dict>", det_uuid(&format!("hive.mdm.enroll.root:{base}")), payloads.join("\n"))))
}

pub fn read_pkg(policy: &Value) -> Result<Vec<u8>, Res> {
    let p = pstr(policy, "pkg_path");
    if p.is_empty() { return Err(Res::err(404, "Hive.pkg is not configured. Set pkg_path via POST /api/autopilot/policy.")); }
    let m = std::fs::metadata(p).map_err(|_| Res::err(404, &format!("Configured Hive.pkg not found at {p}.")))?;
    if !m.is_file() { return Err(Res::err(404, &format!("Configured pkg_path is not a regular file: {p}."))); }
    if m.len() > MAX_PKG_BYTES { return Err(Res::err(413, "Configured Hive.pkg exceeds the 512 MB limit.")); }
    std::fs::read(p).map_err(|e| Res::err(500, &format!("Failed reading Hive.pkg: {e}")))
}

pub fn pkg_metadata(policy: &Value) -> (String, u64) {
    read_pkg(policy).ok().map(|b| (Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect(), b.len() as u64)).unwrap_or_default()
}

pub fn serve_hive_pkg(policy: &Value) -> Res {
    match read_pkg(policy) {
        Ok(b) => Res::new(200, "application/octet-stream", b).header("Content-Disposition", "attachment; filename=\"Hive.pkg\"").header("X-Content-Type-Options", "nosniff"),
        Err(res) => res,
    }
}
