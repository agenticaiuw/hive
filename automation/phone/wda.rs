//! Low-level WebDriverAgent HTTP-over-WebSocket helpers and blind passcode unlock flow.
use crate::link;
use crate::ui_tree::visible_labels;
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const TIMEOUT_FAST: u64 = 10;
pub(crate) const TIMEOUT_ACTION: u64 = 15;
pub(crate) const TIMEOUT_SCREENSHOT: u64 = 18;
pub(crate) const DOWN: &str = "The iPhone isn't connected to Hive: open Hive Phone on the iPhone.";
pub(crate) const UNRESPONSIVE: &str = "iPhone automation didn't respond (iOS may have suspended Hive Phone while another app was open). Reopen Hive Phone or tap Resume automation on your iPhone.";
const PROMPT: &str = "type == 'XCUIElementTypeStaticText' AND visible == 1 AND (label CONTAINS[c] 'enter passcode' OR label CONTAINS[c] 'enter iphone passcode')";
const NOT_LOCK: [&str; 13] = [
    "incorrect",
    "try again",
    "failed",
    "attempts remaining",
    "unavailable",
    "disabled",
    "new passcode",
    "change passcode",
    "reset",
    "erase",
    "payment",
    "pay ",
    "purchase",
];
pub const PASSCODE: &str = "phone-passcode";
pub const PAUSED: &str = "phone-unlock-paused";

fn no_entry(why: &str) -> String { format!("{why} No passcode was entered.") }
pub(crate) fn sleep(ms: u64) { std::thread::sleep(Duration::from_millis(ms)) }

pub fn wda(path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
    wda_timeout(path, method, body, Duration::from_secs(secs))
}

pub(crate) fn wda_timeout(path: &str, method: &str, body: Option<Value>, timeout: Duration) -> Result<Value, String> {
    let res = match link::call_timeout(method, path, &body.map(|b| b.to_string()).unwrap_or_default(), timeout) {
        Err(e) => Err(e),
        Ok((st, text)) => {
            let v: Value = serde_json::from_str(&text).unwrap_or(json!({}));
            if !v["value"]["error"].is_null() {
                Err(v["value"]["message"].as_str().or(v["value"]["error"].as_str()).unwrap_or("phone error").into())
            } else if st >= 400 {
                Err(v["error"].as_str().unwrap_or("phone command failed").into())
            } else {
                Ok(v)
            }
        }
    };
    res.map_err(|f| {
        let l = f.to_lowercase();
        if ["offline", "disconnected", "not connected", "unavailable"].iter().any(|w| l.contains(w)) {
            DOWN.into()
        } else if l.contains("unresponsive") {
            UNRESPONSIVE.into()
        } else if l.contains("timed out") {
            format!("iPhone automation didn't respond to {method} {path} within {}s (foreground app may be blocking automation). Reopen Hive Phone or inspect the screen before retrying.", timeout.as_secs().max(1))
        } else {
            f.lines().next().unwrap_or("").chars().take(300).collect()
        }
    })
}

pub(crate) fn read_passcode(state: &Path) -> Result<String, String> {
    let saved: Value = std::fs::read(state.join(PASSCODE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| no_entry("No passcode saved on dashboard (Nodes)."))?;
    if state.join(PAUSED).exists() {
        return Err(no_entry("Unlocking is paused; re-save passcode on dashboard (Nodes)."));
    }
    if wda("/wda/device/info", "GET", None, TIMEOUT_FAST)?["value"]["uuid"] != saved["device"] {
        return Err(no_entry("Hive Phone reinstalled; re-save passcode on dashboard."));
    }
    Ok(saved["passcode"].as_str().unwrap_or("").into())
}

pub(crate) fn unlock_with<F, T, L>(state: &Path, in_session: F, touch: T, locked: L) -> Result<(), String>
where
    F: Fn(&str, &str, Option<Value>, u64) -> Result<Value, String>,
    T: Fn(Vec<Value>) -> Result<(), String>,
    L: Fn() -> Result<bool, String>,
{
    if !locked()? { return Ok(()); }
    let pin = read_passcode(state)?;
    let find = |q: &str| -> Result<Vec<Value>, String> {
        Ok(in_session("/elements", "POST", Some(json!({"using":"predicate string","value":q})), TIMEOUT_ACTION)?["value"].as_array().cloned().unwrap_or_default())
    };
    if find(PROMPT)?.is_empty() {
        in_session("/wda/pressButton", "POST", Some(json!({"name":"home"})), TIMEOUT_FAST)?;
        sleep(400);
        let sz = in_session("/window/size", "GET", None, TIMEOUT_FAST)?;
        let (w, h) = (sz["value"]["width"].as_f64().unwrap_or(0.0), sz["value"]["height"].as_f64().unwrap_or(0.0));
        if !(w > 0.0 && h > 0.0) { return Err(no_entry("No screen size.")); }
        let x = (w / 2.0).round();
        touch(vec![
            json!({"type":"pointerMove","duration":0,"x":x,"y":(h-11.0).round()}),
            json!({"type":"pointerDown","button":0}),
            json!({"type":"pointerMove","duration":300,"x":x,"y":(h*0.2).round()}),
            json!({"type":"pointerUp","button":0}),
        ])?;
        let until = Instant::now() + Duration::from_secs(6);
        while find(PROMPT)?.is_empty() {
            if !locked()? { return Ok(()); }
            if Instant::now() > until { return Err(no_entry("Passcode keypad did not appear.")); }
            sleep(200);
        }
    }
    if wda("/wda/activeAppInfo", "GET", None, TIMEOUT_FAST)?["value"]["bundleId"] != "com.apple.springboard" {
        return Err(no_entry("Not on system passcode screen."));
    }
    let labels = visible_labels(in_session("/source", "GET", None, TIMEOUT_ACTION)?["value"].as_str().unwrap_or(""));
    if NOT_LOCK.iter().any(|w| labels.contains(w))
        || !(labels.contains("enter passcode") || labels.contains("enter iphone passcode"))
    {
        return Err(no_entry("Not plain unlock prompt."));
    }
    let fields = find("type == 'XCUIElementTypeSecureTextField' AND visible == 1")?;
    if fields.len() != 1 { return Err(no_entry("Passcode screen does not show one secure field.")); }
    let field = fields[0]["ELEMENT"]
        .as_str()
        .or(fields[0]["element-6066-11e4-a52e-4f735466cecf"].as_str())
        .filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .ok_or_else(|| no_entry("Invalid passcode field."))?
        .to_string();
    std::fs::write(state.join(PAUSED), "").map_err(|e| no_entry(&format!("Couldn't pause ({e}).")))?;
    in_session(&format!("/element/{field}/value"), "POST", Some(json!({"value":[pin]})), TIMEOUT_ACTION)?;
    for _ in 0..12 {
        sleep(500);
        if !locked()? { std::fs::remove_file(state.join(PAUSED)).ok(); return Ok(()); }
    }
    Err("iPhone didn't confirm unlock. Unlocking paused; re-save passcode on dashboard.".into())
}
