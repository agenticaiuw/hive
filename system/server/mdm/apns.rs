//! Apple MDM APNs HTTP/2 wake-push client (PEM paths only; dry-run & mock testable via `ApnsTransport`).

use crate::{args, db::{now, Db}};
use hive_protocol::b64;
use serde_json::{json, Value};
use std::{io::Write, path::PathBuf, process::{Command, Stdio}};

#[derive(Clone, Debug)]
pub struct ApnsConfig { pub cert_path: PathBuf, pub key_path: PathBuf, pub topic: String, pub sandbox: bool, pub dry_run: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApnsWakeRequest { pub endpoint: String, pub topic: String, pub payload_json: String }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApnsResponse { pub status: u16, pub apns_id: String, pub reason: String, pub dry_run: bool }
pub trait ApnsTransport { fn send(&self, cfg: &ApnsConfig, req: &ApnsWakeRequest) -> Result<ApnsResponse, String>; }

pub fn token_to_hex(raw: &str) -> Result<String, String> {
    let c: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    if c.is_empty() { return Err("Missing APNs device token.".into()); }
    let hex = c.len() >= 2 && c.len() % 2 == 0 && c.bytes().all(|b| b.is_ascii_hexdigit());
    if hex && c.len() >= 64 { return Ok(c.to_ascii_lowercase()); }
    b64::decode(&c).filter(|b| !b.is_empty()).map(|b| b.iter().map(|x| format!("{x:02x}")).collect())
        .or_else(|| hex.then(|| c.to_ascii_lowercase())).ok_or_else(|| "Invalid APNs device token.".into())
}

pub fn build_wake_request(cfg: &ApnsConfig, token_raw: &str, push_magic: &str) -> Result<ApnsWakeRequest, String> {
    let (topic, magic) = (cfg.topic.trim(), push_magic.trim());
    if topic.is_empty() || topic.chars().any(|c| c.is_whitespace() || c.is_control()) { return Err("APNs topic missing or invalid.".into()); }
    if magic.is_empty() || magic.chars().any(char::is_control) { return Err("Device PushMagic missing or invalid.".into()); }
    let host = if cfg.sandbox { "api.sandbox.push.apple.com" } else { "api.push.apple.com" };
    Ok(ApnsWakeRequest { endpoint: format!("https://{host}/3/device/{}", token_to_hex(token_raw)?), topic: topic.into(), payload_json: json!({ "mdm": magic }).to_string() })
}

pub fn parse_http_response(raw: &str) -> Result<ApnsResponse, String> {
    let norm = raw.replace("\r\n", "\n");
    let (mut hdr, mut body, mut in_body) = ("", Vec::new(), false);
    for part in norm.split("\n\n") { if !in_body && part.starts_with("HTTP/") { hdr = part; } else { in_body = true; body.push(part); } }
    let status = hdr.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).ok_or("Invalid APNs HTTP response.")?;
    let apns_id = hdr.lines().skip(1).find_map(|l| l.split_once(':').and_then(|(k, v)| k.trim().eq_ignore_ascii_case("apns-id").then(|| v.trim().into()))).unwrap_or_default();
    let reason = serde_json::from_str::<Value>(&body.join("\n\n")).ok().and_then(|v| v["reason"].as_str().map(String::from)).unwrap_or_default();
    Ok(ApnsResponse { status, apns_id, reason, dry_run: false })
}

/// Sends APNs HTTP/2 wake pushes via `curl --http2`, piping payload on stdin so `PushMagic` stays off argv.
pub struct CurlHttp2Transport;
impl ApnsTransport for CurlHttp2Transport {
    fn send(&self, cfg: &ApnsConfig, req: &ApnsWakeRequest) -> Result<ApnsResponse, String> {
        if !cfg.cert_path.is_file() || !cfg.key_path.is_file() { return Err("APNs cert/key PEM path missing.".into()); }
        let mut child = Command::new("curl")
            .args(["--silent", "--show-error", "--http2", "--cert-type", "PEM", "--key-type", "PEM", "--cert"])
            .arg(&cfg.cert_path).arg("--key").arg(&cfg.key_path)
            .args(["--max-time", "15", "-D", "-", "-X", "POST", "-H", "apns-push-type: mdm", "-H", &format!("apns-topic: {}", req.topic)])
            .args(["-H", "apns-priority: 10", "-H", "apns-expiration: 0", "-H", "content-type: application/json", "--data-binary", "@-"])
            .arg(&req.endpoint).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().map_err(|e| format!("Failed to invoke curl for APNs: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() { stdin.write_all(req.payload_json.as_bytes()).map_err(|e| e.to_string())?; }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(format!("APNs HTTP/2 error: {}", String::from_utf8_lossy(&out.stderr).trim())); }
        parse_http_response(&String::from_utf8_lossy(&out.stdout))
    }
}

pub fn send_mdm_wake(cfg: &ApnsConfig, token_raw: &str, push_magic: &str, transport: &dyn ApnsTransport) -> Result<ApnsResponse, String> {
    let req = build_wake_request(cfg, token_raw, push_magic)?;
    if cfg.dry_run { return Ok(ApnsResponse { status: 200, apns_id: "dry-run".into(), reason: String::new(), dry_run: true }); }
    transport.send(cfg, &req)
}

pub fn wake_device(db: &Db, policy: &Value, udid: &str, dry_run: Option<bool>, transport: &dyn ApnsTransport) -> Result<ApnsResponse, String> {
    let row = db.get("select push_magic, topic, token_b64, enrolled from mdm_devices where udid=?", args!(udid)).ok_or_else(|| format!("Unknown MDM device: {udid}"))?;
    if row["enrolled"].as_i64().unwrap_or(0) != 1 { return Err(format!("MDM device is not enrolled: {udid}")); }
    let p_topic = policy["apns_topic"].as_str().unwrap_or("").trim();
    let cfg = ApnsConfig {
        cert_path: PathBuf::from(policy["apns_cert_path"].as_str().unwrap_or("").trim()),
        key_path: PathBuf::from(policy["apns_key_path"].as_str().unwrap_or("").trim()),
        topic: if !p_topic.is_empty() { p_topic } else { row["topic"].as_str().unwrap_or("").trim() }.into(),
        sandbox: policy["apns_sandbox"].as_bool().unwrap_or(false),
        dry_run: dry_run.unwrap_or_else(|| policy["apns_dry_run"].as_bool().unwrap_or(false)),
    };
    let res = send_mdm_wake(&cfg, row["token_b64"].as_str().unwrap_or(""), row["push_magic"].as_str().unwrap_or(""), transport)?;
    db.run("insert into santa_events(machine_id, kind, detail, at) values(?, 'apns_wake', ?, ?)", args!(udid, format!("status={} dry_run={} reason={}", res.status, res.dry_run, res.reason), now()));
    Ok(res)
}
