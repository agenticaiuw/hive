//! Pure-Rust CRX3 packer (`ring` RSA_PKCS1_SHA256 + `flate2` CRC32 ZIP store, zero Python).

use super::xml_escape;
use flate2::Crc;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

fn encode_varint(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 { b |= 0x80; }
        out.push(b);
        if n == 0 { break; }
    }
}

fn encode_pb_bytes(field_num: usize, data: &[u8], out: &mut Vec<u8>) {
    encode_varint((field_num << 3) | 2, out);
    encode_varint(data.len(), out);
    out.extend_from_slice(data);
}

fn der_len(len: usize, out: &mut Vec<u8>) {
    if len < 128 {
        out.push(len as u8);
    } else if len < 256 {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
}

/// Wraps an RSA PKCS#1 SubjectPublicKey (`RSAPublicKey`) into X.509 `SubjectPublicKeyInfo` DER.
pub fn rsa_pkcs1_to_spki_der(pkcs1: &[u8]) -> Vec<u8> {
    const RSA_ALG_ID: &[u8] = &[0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut bit_str = Vec::with_capacity(pkcs1.len() + 5);
    bit_str.push(0x03);
    der_len(pkcs1.len() + 1, &mut bit_str);
    bit_str.push(0x00);
    bit_str.extend_from_slice(pkcs1);
    let mut seq = Vec::with_capacity(RSA_ALG_ID.len() + bit_str.len() + 4);
    seq.push(0x30);
    der_len(RSA_ALG_ID.len() + bit_str.len(), &mut seq);
    seq.extend_from_slice(RSA_ALG_ID);
    seq.extend_from_slice(&bit_str);
    seq
}

pub fn extension_id_from_spki(spki_der: &[u8]) -> String {
    let hash = Sha256::digest(spki_der);
    let mut out = String::with_capacity(32);
    for &b in &hash[..16] {
        out.push((b'a' + ((b >> 4) & 0x0f)) as char);
        out.push((b'a' + (b & 0x0f)) as char);
    }
    out
}

fn build_store_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let offset = out.len() as u32;
        let mut crc = Crc::new();
        crc.update(data);
        let (sum, nb, len) = (crc.sum(), name.as_bytes(), data.len() as u32);
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&[0u8; 8]);
        central.extend_from_slice(&sum.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let (cd_offset, cd_len) = (out.len() as u32, central.len() as u32);
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn load_or_generate_crx_pkcs8(key_der_path: &Path) -> Result<Vec<u8>, String> {
    if let Ok(bytes) = std::fs::read(key_der_path) {
        if !bytes.is_empty() { return Ok(bytes); }
    }
    if let Some(p) = key_der_path.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
    let out = Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-outform", "DER"])
        .output()
        .map_err(|e| format!("openssl genpkey failed: {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err("openssl genpkey did not return RSA-2048 PKCS#8 DER".into());
    }
    hive_protocol::write_private_atomic(key_der_path, &out.stdout).map_err(|e| e.to_string())?;
    Ok(out.stdout)
}

fn collect_ext_files(root: &Path, dir: &Path, host: Option<&str>, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for ent in entries {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".test.cjs") || name == "SPECS.md" { continue; }
        if p.is_dir() {
            collect_ext_files(root, &p, host, out)?;
        } else {
            let rel = p.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            let mut bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
            if rel == "manifest.json" {
                if let Some(h) = host.filter(|s| !s.is_empty()) {
                    if let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) {
                        v["update_url"] = json!(format!("https://{h}/ext/updates.xml"));
                        if let Ok(b) = serde_json::to_vec_pretty(&v) { bytes = b; }
                    }
                }
            }
            out.push((rel, bytes));
        }
    }
    Ok(())
}

/// Packs an unpacked Chromium extension directory into a signed CRX3 binary and returns `(crx_bytes, ext_id, version)`.
pub fn pack_crx3(ext_dir: &Path, key_der_path: &Path, host: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
    let pkcs8 = load_or_generate_crx_pkcs8(key_der_path)?;
    let key = RsaKeyPair::from_pkcs8(&pkcs8)
        .or_else(|_| RsaKeyPair::from_der(&pkcs8))
        .map_err(|e| format!("invalid RSA key DER: {e}"))?;
    let spki_der = rsa_pkcs1_to_spki_der(key.public().as_ref());
    let crx_id = &Sha256::digest(&spki_der)[..16];
    let ext_id = extension_id_from_spki(&spki_der);

    let mut files = Vec::new();
    collect_ext_files(ext_dir, ext_dir, host, &mut files)?;
    let version = files
        .iter()
        .find(|(n, _)| n == "manifest.json")
        .and_then(|(_, b)| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v["version"].as_str().map(String::from))
        .unwrap_or_else(|| "1.0.0".into());
    let zip_bytes = build_store_zip(&files);

    let mut signed_data = Vec::new();
    encode_pb_bytes(1, crx_id, &mut signed_data);

    let mut sign_input = Vec::with_capacity(16 + 4 + signed_data.len() + zip_bytes.len());
    sign_input.extend_from_slice(b"CRX3 SignedData\0");
    sign_input.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    sign_input.extend_from_slice(&signed_data);
    sign_input.extend_from_slice(&zip_bytes);

    let rng = SystemRandom::new();
    let mut sig = vec![0u8; key.public().modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &rng, &sign_input, &mut sig)
        .map_err(|e| format!("CRX3 RSA sign failed: {e}"))?;

    let mut proof = Vec::new();
    encode_pb_bytes(1, &spki_der, &mut proof);
    encode_pb_bytes(2, &sig, &mut proof);

    let mut header = Vec::new();
    encode_pb_bytes(2, &proof, &mut header);
    encode_pb_bytes(10000, &signed_data, &mut header);

    let mut crx = Vec::with_capacity(12 + header.len() + zip_bytes.len());
    crx.extend_from_slice(b"Cr24");
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
    crx.extend_from_slice(&header);
    crx.extend_from_slice(&zip_bytes);
    Ok((crx, ext_id, version))
}

pub fn build_crx_updates_xml(host: &str, ext_id: &str, version: &str) -> String {
    let clean = host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    format!(
        "<?xml version='1.0' encoding='UTF-8'?>\n<gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'>\n  <app appid='{}'>\n    <updatecheck codebase='https://{}/ext/hive.crx' version='{}'/>\n  </app>\n</gupdate>\n",
        xml_escape(ext_id), xml_escape(clean), xml_escape(version)
    )
}
