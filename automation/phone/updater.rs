//! iPhone OTA update checks, device registration status, and passcode persistence.
use crate::{bootstrap, link, tools};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

pub const SITE: &str = "https://hive-releases.pages.dev";
pub const SITE_FALLBACK: &str = "https://agenticaiuw.github.io/hive";
pub const REGISTER: &str = "https://hive-releases.pages.dev/";

pub fn listing(udid: &str) -> String {
    let u = udid.trim().replace('-', "").to_ascii_uppercase();
    ring::digest::digest(&ring::digest::SHA256, u.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn release() -> Value {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((_, v)) = last.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(600)) {
        return v.clone();
    }
    let v = [SITE, SITE_FALLBACK]
        .iter()
        .find_map(|base| {
            ureq::get(&format!("{base}/phone.json"))
                .timeout(Duration::from_secs(20))
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .filter(|v| v["install"].as_str().is_some())
        })
        .unwrap_or(Value::Null);
    *last = Some((Instant::now(), v.clone()));
    v
}

pub fn update(version: &str, build: u64) -> Option<String> {
    if version.len() < 7 {
        return None;
    }
    published_update(&release(), version, build)
}

fn published_update(r: &Value, version: &str, build: u64) -> Option<String> {
    if version.len() < 7 || (build > 0 && r["build"].as_u64().unwrap_or(0) <= build) {
        return None;
    }
    let (want, link) = (r["version"].as_str()?, r["install"].as_str()?);
    (want.len() >= 7 && !want.starts_with(version) && !version.starts_with(want)).then(|| link.into())
}

pub fn seen(state: &Path, udid: &str) {
    let f = state.join("iphones");
    let known = std::fs::read_to_string(&f).unwrap_or_default();
    if bootstrap::valid(udid) && !known.lines().any(|l| l == udid) {
        std::fs::write(&f, format!("{known}{udid}\n")).ok();
    }
}

pub fn status(state: &Path) -> Value {
    let r = release();
    let listed = r["devices"].as_array().cloned().unwrap_or_default();
    let known = std::fs::read_to_string(state.join("iphones")).unwrap_or_default();
    let unreg: Vec<&str> = known.lines().filter(|u| !listed.contains(&json!(listing(u)))).collect();
    json!({"connected":link::connected(),"passcode":state.join(tools::PASSCODE).exists(),"paused":state.join(tools::PAUSED).exists(),"unregistered":unreg,"register":REGISTER,"install":r["install"]})
}

pub fn save_passcode(state: &Path, passcode: &str) -> Result<(), String> {
    std::fs::remove_file(state.join(tools::PAUSED)).ok();
    if passcode.is_empty() {
        std::fs::remove_file(state.join(tools::PASSCODE)).ok();
        return Ok(());
    }
    if !(4..=32).contains(&passcode.len()) || !passcode.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return Err("That isn't a passcode.".into());
    }
    let dev = tools::wda("/wda/device/info", "GET", None, tools::TIMEOUT_ACTION)
        .map_err(|_| "Open Hive Phone on the iPhone first.")?;
    hive_protocol::write_private_atomic(
        &state.join(tools::PASSCODE),
        json!({"device":dev["value"]["uuid"],"passcode":passcode}).to_string().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
