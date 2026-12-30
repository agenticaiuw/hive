//! Cloudflare Worker HTTP JSON API client and single/multipart R2 artifact uploads.

use crate::config::Config;
use crate::exec::append_log;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MULTIPART_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;
const MULTIPART_CHUNK_BYTES: usize = 32 * 1024 * 1024;

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(300))
        .timeout_write(Duration::from_secs(300))
        .build()
}

pub(crate) fn api_post_json(url: &str, token: &str, body: &Value) -> Result<Value, String> {
    let resp = http_agent()
        .post(url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| format!("POST {url} failed: {e}"))?;
    let txt = resp.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&txt).map_err(|e| format!("Invalid JSON from {url}: {e}"))
}

pub(crate) fn upload_file(worker_url: &str, token: &str, r2_key: &str, path: &Path) -> Result<(u64, String), String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let size = bytes.len() as u64;
    let sha_hex = hex::encode(Sha256::digest(&bytes));
    let base = worker_url.trim_end_matches('/');

    if size <= MULTIPART_THRESHOLD_BYTES {
        let url = format!("{base}/api/upload/{r2_key}");
        http_agent()
            .put(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("X-Hive-Sha256", &sha_hex)
            .send_bytes(&bytes)
            .map_err(|e| format!("PUT {url} failed: {e}"))?;
        return Ok((size, sha_hex));
    }

    let start = api_post_json(
        &format!("{base}/api/upload/multipart/start"),
        token,
        &json!({ "key": r2_key }),
    )?;
    let upload_id = start["uploadId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing uploadId from multipart/start".to_string())?
        .to_string();

    let mut parts = Vec::new();
    for (idx, chunk) in bytes.chunks(MULTIPART_CHUNK_BYTES).enumerate() {
        let part_num = idx + 1;
        let part_url = format!(
            "{base}/api/upload/multipart/part?key={}&uploadId={}&partNumber={part_num}",
            urlencoding_minimal(r2_key),
            urlencoding_minimal(&upload_id)
        );
        let res = http_agent()
            .put(&part_url)
            .set("Authorization", &format!("Bearer {token}"))
            .send_bytes(chunk)
            .map_err(|e| format!("Multipart part {part_num} failed: {e}"))?;
        let pj: Value = serde_json::from_str(&res.into_string().unwrap_or_default()).unwrap_or(Value::Null);
        parts.push(json!({
            "partNumber": part_num,
            "etag": pj["etag"].as_str().unwrap_or("")
        }));
    }

    api_post_json(
        &format!("{base}/api/upload/multipart/complete"),
        token,
        &json!({ "key": r2_key, "uploadId": upload_id, "parts": parts }),
    )?;
    Ok((size, sha_hex))
}

pub(crate) fn urlencoding_minimal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

pub(crate) fn upload_out_dir(
    cfg: &Config,
    sha: &str,
    out_dir: &Path,
    ios_updated: bool,
    promote_latest: bool,
    write_version: bool,
    log_buf: &Arc<Mutex<String>>,
) -> Result<Vec<String>, String> {
    let mut uploaded = Vec::new();
    let short_sha = &sha[..sha.len().min(12)];
    let mut entries: Vec<PathBuf> = fs::read_dir(out_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();

    for file in entries {
        let Some(name) = file.file_name().and_then(|s| s.to_str()) else { continue };
        let key = format!("v/{short_sha}/{name}");
        let (sz, _) = upload_file(&cfg.worker_url, &cfg.builder_token, &key, &file)?;
        append_log(log_buf, &format!("Uploaded {key} ({sz} bytes)\n"));
        uploaded.push(name.to_string());
    }
    if promote_latest && !uploaded.is_empty() {
        let promo = api_post_json(
            &format!("{}/api/releases/promote", cfg.worker_url.trim_end_matches('/')),
            &cfg.builder_token,
            &json!({
                "sha": short_sha,
                "tag": "latest",
                "assets": uploaded,
                "write_version": write_version,
                "ios_updated": ios_updated
            }),
        )?;
        append_log(log_buf, &format!("Promoted latest for {short_sha}: {promo}\n"));
    }
    Ok(uploaded)
}
