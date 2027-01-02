//! mTLS client-certificate and Apple `Mdm-Signature` detached CMS verification (`disabled`/`optional`/`strict`).

use crate::http::{decode as url_decode, Req, Res};
use hive_protocol::b64;
use serde_json::Value;
use std::{path::{Path, PathBuf}, process::Command, sync::atomic::{AtomicU64, Ordering}};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceEndpoint { Mdm, Santa, Ext }

fn header_ci<'a>(req: &'a Req, name: &str) -> Option<&'a str> {
    req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()).filter(|v| !v.is_empty())
}

struct TmpDir(PathBuf);
impl TmpDir {
    fn new(prefix: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{}", std::process::id(), TMP_SEQ.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)); }
        Ok(Self(dir))
    }
}
impl Drop for TmpDir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

/// Verifies an Apple `Mdm-Signature` detached DER CMS/PKCS#7 signature against the raw request body.
pub fn verify_mdm_signature(raw_body: &[u8], sig_b64: &str, ca_cert_path: &Path) -> Result<(), String> {
    if !ca_cert_path.is_file() { return Err("device_ca_cert_path missing for Mdm-Signature verification.".into()); }
    let sig_der = b64::decode(sig_b64.trim()).filter(|b| !b.is_empty()).ok_or("Invalid Base64 in Mdm-Signature.")?;
    let tmp = TmpDir::new("hive-cms")?;
    let (sig_p, body_p) = (tmp.0.join("sig.der"), tmp.0.join("body.bin"));
    std::fs::write(&sig_p, &sig_der).map_err(|e| e.to_string())?;
    std::fs::write(&body_p, raw_body).map_err(|e| e.to_string())?;
    let out = Command::new("openssl").args(["cms", "-verify", "-binary", "-inform", "DER", "-in"]).arg(&sig_p)
        .arg("-content").arg(&body_p).arg("-CAfile").arg(ca_cert_path).args(["-no-CApath", "-purpose", "any", "-out", "/dev/null"])
        .output().map_err(|e| format!("openssl cms failed: {e}"))?;
    if !out.status.success() { return Err(format!("Mdm-Signature failed: {}", String::from_utf8_lossy(&out.stderr).trim())); }
    Ok(())
}

/// Verifies reverse-proxy mTLS headers (edge proxy must strip untrusted client-supplied `x-ssl-client-*` headers).
pub fn verify_mtls_client_cert(req: &Req, policy: &Value) -> Result<(), String> {
    let ca_str = policy["device_ca_cert_path"].as_str().unwrap_or("").trim();
    if let Some(raw) = header_ci(req, "x-ssl-client-cert") {
        let ca = Path::new(ca_str);
        if !ca.is_file() { return Err("device_ca_cert_path required to verify forwarded mTLS cert.".into()); }
        let dec = if raw.contains("BEGIN CERTIFICATE") { raw.as_bytes().to_vec() }
            else { let u = url_decode(raw); if u.contains("BEGIN CERTIFICATE") { u.into_bytes() } else { b64::decode(raw).filter(|b| !b.is_empty()).ok_or("Invalid mTLS cert encoding.")? } };
        let txt = String::from_utf8_lossy(&dec);
        if txt.contains("PRIVATE KEY") || !txt.contains("BEGIN CERTIFICATE") { return Err("Invalid forwarded mTLS PEM certificate.".into()); }
        let tmp = TmpDir::new("hive-mtls")?;
        let cert_p = tmp.0.join("client.pem");
        std::fs::write(&cert_p, &dec).map_err(|e| e.to_string())?;
        let out = Command::new("openssl").args(["verify", "-CAfile"]).arg(ca).args(["-no-CApath", "-purpose", "any"]).arg(&cert_p)
            .output().map_err(|e| format!("openssl verify failed: {e}"))?;
        if !out.status.success() { return Err(format!("mTLS cert rejected: {}", String::from_utf8_lossy(&out.stderr).trim())); }
        return Ok(());
    }
    if let Some(st) = header_ci(req, "x-ssl-client-verify") {
        if !st.eq_ignore_ascii_case("SUCCESS") { return Err(format!("mTLS header rejected: {st}")); }
        if !ca_str.is_empty() { return Err("Forwarded mTLS cert missing for configured CA.".into()); }
        return Ok(());
    }
    Err("Missing mTLS headers.".into())
}

/// Returns `Ok(true)` when verified, `Ok(false)` when disabled/optional unsigned, or `Err(401)` on failure/missing strict auth.
pub fn check_device_auth(policy: &Value, endpoint: DeviceEndpoint, req: &Req) -> Result<bool, Res> {
    let mode = policy["auth_mode"].as_str().unwrap_or("disabled").trim().to_ascii_lowercase();
    if mode == "disabled" || mode == "off" { return Ok(false); }
    if let Some(sig) = header_ci(req, "mdm-signature") {
        let ca = Path::new(policy["device_ca_cert_path"].as_str().unwrap_or("").trim());
        return verify_mdm_signature(&req.body, sig, ca).map(|()| true).map_err(|e| Res::err(401, &e));
    }
    if header_ci(req, "x-ssl-client-cert").is_some() || header_ci(req, "x-ssl-client-verify").is_some() {
        return verify_mtls_client_cert(req, policy).map(|()| true).map_err(|e| Res::err(401, &e));
    }
    let strict = mode == "strict" || mode == "required";
    let reqd = strict && match endpoint {
        DeviceEndpoint::Mdm => true,
        DeviceEndpoint::Santa => policy["require_mtls_on_santa"].as_bool().unwrap_or(true),
        DeviceEndpoint::Ext => policy["require_mtls_on_ext"].as_bool().unwrap_or(false),
    };
    if reqd { Err(Res::err(401, "Device authentication required (Mdm-Signature or mTLS cert).")) } else { Ok(false) }
}
