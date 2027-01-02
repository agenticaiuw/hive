//! `com.apple.mdm` enrollment `.mobileconfig` builder and `Hive.pkg` handler (zero hardcoded secrets/URLs).

use super::profiles::{det_uuid, plist_wrap, xml_escape};
use crate::{db::{config::{validate_worker_url, AutopilotConfig}, Db}, http::{Req, Res}};
use hive_protocol::b64;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const ENROLLMENT_PROFILE_ID: &str = "app.hive.autopilot.enrollment";
pub const PUBLIC_HIVE_PKG_PATH: &str = "/api/autopilot/Hive.pkg";
const PKG_CACHE_CONTROL: &str = "public, max-age=300";
const MAX_PKG_BYTES: u64 = 512 * 1024 * 1024;
const PKG_NOT_AVAILABLE: &str = "Hive.pkg is not available.";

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

pub(super) fn validate_pkg_path(raw: &str) -> Result<PathBuf, String> {
    let p = raw.trim();
    if p.is_empty() || p.contains('\0') {
        return Err("Invalid pkg_path.".into());
    }
    let path = Path::new(p);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("pkg_path must not contain parent-directory traversal.".into());
    }
    let is_pkg = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pkg"));
    if !is_pkg || path.file_name().is_none() {
        return Err("pkg_path must point to a .pkg file.".into());
    }
    Ok(path.to_path_buf())
}

fn resolve_regular_pkg(policy: &Value) -> Result<(PathBuf, std::fs::Metadata), Res> {
    let p = pstr(policy, "pkg_path");
    if p.is_empty() { return Err(Res::err(404, PKG_NOT_AVAILABLE)); }
    let path = validate_pkg_path(p).map_err(|_| Res::err(404, PKG_NOT_AVAILABLE))?;
    let sym_meta = std::fs::symlink_metadata(&path).map_err(|_| Res::err(404, PKG_NOT_AVAILABLE))?;
    if sym_meta.file_type().is_symlink() || !sym_meta.file_type().is_file() {
        return Err(Res::err(404, PKG_NOT_AVAILABLE));
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Res::err(404, PKG_NOT_AVAILABLE));
    };
    let canon_parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let (Ok(canon_dir), Ok(canon_file)) = (std::fs::canonicalize(canon_parent), std::fs::canonicalize(&path)) else {
        return Err(Res::err(404, PKG_NOT_AVAILABLE));
    };
    if canon_dir.join(name) != canon_file {
        return Err(Res::err(404, PKG_NOT_AVAILABLE));
    }
    if sym_meta.len() > MAX_PKG_BYTES {
        return Err(Res::err(413, "Hive.pkg exceeds the 512 MB limit."));
    }
    Ok((path, sym_meta))
}

pub fn read_pkg(policy: &Value) -> Result<Vec<u8>, Res> {
    let (path, sym_meta) = resolve_regular_pkg(policy)?;
    let file = std::fs::File::open(&path).map_err(|_| Res::err(404, PKG_NOT_AVAILABLE))?;
    let fmeta = file.metadata().map_err(|_| Res::err(404, PKG_NOT_AVAILABLE))?;
    if !fmeta.is_file() { return Err(Res::err(404, PKG_NOT_AVAILABLE)); }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fmeta.dev() != sym_meta.dev() || fmeta.ino() != sym_meta.ino() {
            return Err(Res::err(404, PKG_NOT_AVAILABLE));
        }
    }
    if fmeta.len() > MAX_PKG_BYTES { return Err(Res::err(413, "Hive.pkg exceeds the 512 MB limit.")); }
    let mut buf = Vec::with_capacity(fmeta.len() as usize);
    file.take(MAX_PKG_BYTES + 1).read_to_end(&mut buf).map_err(|_| Res::err(500, "Failed reading Hive.pkg."))?;
    if buf.len() as u64 > MAX_PKG_BYTES { return Err(Res::err(413, "Hive.pkg exceeds the 512 MB limit.")); }
    Ok(buf)
}

pub fn pkg_metadata(policy: &Value) -> (String, u64) {
    read_pkg(policy).ok().map(|b| (Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect(), b.len() as u64)).unwrap_or_default()
}

fn pkg_response(len: u64, body: Vec<u8>) -> Res {
    Res::new(200, "application/octet-stream", body)
        .header("Content-Disposition", "attachment; filename=\"Hive.pkg\"")
        .header("Content-Length", &len.to_string())
        .header("Cache-Control", PKG_CACHE_CONTROL)
        .header("X-Content-Type-Options", "nosniff")
}

pub fn serve_hive_pkg_req(policy: &Value, is_head: bool) -> Res {
    if is_head {
        return match resolve_regular_pkg(policy) {
            Ok((_, meta)) => pkg_response(meta.len(), Vec::new()),
            Err(res) => res,
        };
    }
    match read_pkg(policy) {
        Ok(b) => pkg_response(b.len() as u64, b),
        Err(res) => res,
    }
}

pub fn serve_hive_pkg(policy: &Value) -> Res {
    serve_hive_pkg_req(policy, false)
}

/// Public download handler for the signed `Hive.pkg` installer (strictly scoped to `GET`/`HEAD` exact path).
pub fn handle_public_pkg(db: &Db, req: &Req) -> Res {
    if req.path != PUBLIC_HIVE_PKG_PATH || !matches!(req.method.as_str(), "GET" | "HEAD") {
        return Res::err(404, "not found");
    }
    serve_hive_pkg_req(&super::santa_policy::load_policy(db), req.method == "HEAD")
}
