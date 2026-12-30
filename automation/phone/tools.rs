//! WebDriverAgent session client and iPhone tool dispatch (`phone_*`).
use crate::ui_tree::{detect_image, format_ui_tree, parse_ui_tree, UiElem};
pub(crate) use crate::wda::{wda, PASSCODE, PAUSED, TIMEOUT_ACTION};
use crate::wda::{sleep, unlock_with, TIMEOUT_FAST, TIMEOUT_SCREENSHOT};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex};

pub struct Phone {
    state: PathBuf,
    sid: Mutex<Option<String>>,
    scale: Mutex<Option<f64>>,
    ui: Mutex<Vec<UiElem>>,
    kbd_taps: Mutex<u8>,
}

impl Phone {
    pub fn new(state: PathBuf) -> Phone {
        Phone { state, sid: Mutex::new(None), scale: Mutex::new(None), ui: Mutex::new(Vec::new()), kbd_taps: Mutex::new(0) }
    }
    fn wda(&self, path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
        wda(path, method, body, secs)
    }

    fn session(&self) -> Result<String, String> {
        if let Some(s) = self.sid.lock().unwrap().clone() { return Ok(s); }
        let st = self.wda("/status", "GET", None, TIMEOUT_FAST)?;
        let sid = match st["sessionId"].as_str() {
            Some(s) => s.into(),
            None => {
                let m = self.wda("/session", "POST", Some(json!({"capabilities":{"alwaysMatch":{"shouldWaitForQuiescence":false}}})), TIMEOUT_ACTION)?;
                m["sessionId"].as_str().or(m["value"]["sessionId"].as_str()).ok_or("no phone session")?.to_string()
            }
        };
        *self.sid.lock().unwrap() = Some(sid.clone());
        Ok(sid)
    }

    fn in_session(&self, path: &str, method: &str, body: Option<Value>, secs: u64) -> Result<Value, String> {
        let sid = self.session()?;
        match self.wda(&format!("/session/{sid}{path}"), method, body.clone(), secs) {
            Err(e) if e.to_lowercase().contains("session") => {
                *self.sid.lock().unwrap() = None;
                let sid = self.session()?;
                self.wda(&format!("/session/{sid}{path}"), method, body, secs)
            }
            r => r,
        }
    }

    fn screenshot(&self) -> Result<String, String> {
        let b64 = self.wda("/screenshot", "GET", None, TIMEOUT_SCREENSHOT)?["value"]
            .as_str().filter(|s| !s.is_empty()).ok_or("no screenshot")?.to_string();
        let need_scale = self.scale.lock().unwrap().is_none();
        let decoded = hive_protocol::b64::decode(if need_scale { &b64 } else { &b64[..b64.len().min(16)] }).unwrap_or_default();
        let (mime, w_px) = detect_image(&decoded);
        if need_scale {
            if let Some(w_px) = w_px {
                if let Some(pw) = self.in_session("/window/size", "GET", None, TIMEOUT_FAST).ok().and_then(|v| v["value"]["width"].as_f64()).filter(|x| *x > 0.0) {
                    *self.scale.lock().unwrap() = Some(w_px as f64 / pw);
                }
            }
        }
        Ok(format!("data:{mime};base64,{b64}"))
    }

    fn points(&self, x: f64, y: f64) -> Result<(i64, i64), String> {
        if self.scale.lock().unwrap().is_none() { self.screenshot()?; }
        let s = self.scale.lock().unwrap().unwrap_or(1.0);
        Ok(((x / s).round() as i64, (y / s).round() as i64))
    }

    fn locked(&self) -> Result<bool, String> {
        self.wda("/wda/locked", "GET", None, TIMEOUT_FAST)?["value"].as_bool().ok_or("lock state unknown".into())
    }

    fn touch(&self, moves: Vec<Value>) -> Result<(), String> {
        self.in_session("/actions", "POST", Some(json!({"actions":[{"type":"pointer","id":"finger","parameters":{"pointerType":"touch"},"actions":moves}]})), TIMEOUT_ACTION).map(|_| ())
    }

    fn tap_point(&self, x: i64, y: i64) -> Result<(), String> {
        self.touch(vec![
            json!({"type":"pointerMove","duration":0,"x":x,"y":y}),
            json!({"type":"pointerDown","button":0}),
            json!({"type":"pause","duration":60}),
            json!({"type":"pointerUp","button":0}),
        ])
    }

    fn read_ui(&self, query: &str, bundle_id: &str) -> Result<String, String> {
        let src = if bundle_id.trim().is_empty() { "/source".to_string() } else { format!("/source?bundleId={}", bundle_id.trim()) };
        let elems = parse_ui_tree(self.in_session(&src, "GET", None, TIMEOUT_ACTION)?["value"].as_str().unwrap_or(""));
        let app = if !bundle_id.trim().is_empty() { bundle_id.trim().to_string() } else { self.wda("/wda/activeAppInfo", "GET", None, TIMEOUT_FAST).ok().and_then(|v| v["value"]["bundleId"].as_str().map(String::from)).unwrap_or_default() };
        let text = format_ui_tree(&app, &elems, query);
        *self.ui.lock().unwrap() = elems;
        Ok(text)
    }

    fn cached_elem(&self, idx: usize) -> Result<UiElem, String> {
        let ui = self.ui.lock().unwrap();
        ui.get(idx).cloned().ok_or_else(|| {
            format!(
                "No cached iPhone UI element [{idx}] ({} cached). Call phone_input(action=\"read\") first.",
                ui.len()
            )
        })
    }

    fn finish(&self, msg: &str, shot: bool) -> Result<Value, String> {
        if shot {
            sleep(600);
            Ok(json!({"text":msg,"images":[self.screenshot()?]}))
        } else {
            sleep(250);
            let t = self.read_ui("", "").unwrap_or_default();
            Ok(json!({"text": if t.is_empty() { msg.into() } else { format!("{msg}\n{t}") }}))
        }
    }

    pub fn call(&self, tool: &str, a: &Value) -> Result<Value, String> {
        let f = |k: &str| a[k].as_f64().unwrap_or(0.0);
        let op = if tool == "phone_input" { a["action"].as_str().unwrap_or("") } else { tool.strip_prefix("phone_").unwrap_or(tool) };
        if op != "tap" || a["index"].is_u64() || a["taps"].is_array() { *self.kbd_taps.lock().unwrap() = 0; }
        match op {
            "unlock" => {
                let r = unlock_with(&self.state, |p, m, b, s| self.in_session(p, m, b, s), |mv| self.touch(mv), || self.locked());
                *self.sid.lock().unwrap() = None;
                r.map(|_| json!({"text":"The iPhone is unlocked."}))
                    .map_err(|e| format!("The phone didn't unlock ({e}). Don't retry; stop and say why."))
            }
            "screenshot" => Ok(json!({"text":"The iPhone's screen.","images":[self.screenshot()?]})),
            "read" => Ok(json!({"text": self.read_ui(a["query"].as_str().unwrap_or(""), a["bundle_id"].as_str().unwrap_or(""))?})),
            "tap" => {
                if let Some(arr) = a["taps"].as_array().filter(|v| !v.is_empty()) {
                    for (idx, pt) in arr.iter().take(48).enumerate() {
                        let (x, y) = self.points(pt["x"].as_f64().unwrap_or(0.0), pt["y"].as_f64().unwrap_or(0.0))?;
                        self.tap_point(x, y)?;
                        if idx + 1 < arr.len() { sleep(60); }
                    }
                    self.finish(&format!("Tapped {} points.", arr.len().min(48)), a["screenshot"].as_bool().unwrap_or(true))
                } else if let Some(i) = a["index"].as_u64() {
                    let e = self.cached_elem(i as usize)?;
                    self.tap_point(e.cx, e.cy)?;
                    self.finish(&format!("Tapped [{i}] {} {:?}.", e.role, e.label), a["screenshot"].as_bool().unwrap_or(false))
                } else {
                    let (x, y) = self.points(f("x"), f("y"))?;
                    self.tap_point(x, y)?;
                    let streak = { let mut k = self.kbd_taps.lock().unwrap(); if y >= 520 { *k = k.saturating_add(1); } else { *k = 0; } *k };
                    let (msg, def_shot) = if streak >= 2 { ("Tapped.\nEFFICIENCY WARNING: Do not tap on-screen keyboard keys one letter at a time. Call phone_input(action=\"type\", text=\"...\", bundle_id=\"<app.bundle.id>\") to type the full string in one call, or pass taps:[{x,y},...] to batch taps with one final screenshot.", false) } else { ("Tapped.", true) };
                    self.finish(msg, a["screenshot"].as_bool().unwrap_or(def_shot))
                }
            }
            "swipe" => {
                let ((ax, ay), (bx, by)) = (self.points(f("x"), f("y"))?, self.points(f("to_x"), f("to_y"))?);
                self.touch(vec![
                    json!({"type":"pointerMove","duration":0,"x":ax,"y":ay}),
                    json!({"type":"pointerDown","button":0}),
                    json!({"type":"pointerMove","duration":300,"x":bx,"y":by}),
                    json!({"type":"pointerUp","button":0}),
                ])?;
                self.finish("Swiped.", a["screenshot"].as_bool().unwrap_or(true))
            }
            "type" => {
                let (mut msg, mut shot) = ("Typed.".to_string(), true);
                if let Some(i) = a["index"].as_u64() {
                    let e = self.cached_elem(i as usize)?;
                    self.tap_point(e.cx, e.cy)?;
                    sleep(150);
                    msg = format!("Typed into [{i}] {} {:?}.", e.role, e.label);
                    shot = false;
                }
                let chars: Vec<String> = a["text"].as_str().unwrap_or("").chars().map(String::from).collect();
                let mut pay = json!({"value": chars});
                if let Some(bid) = a["bundle_id"].as_str().map(str::trim).filter(|s| !s.is_empty()) { pay["bundleId"] = json!(bid); }
                self.in_session("/wda/keys", "POST", Some(pay), TIMEOUT_ACTION)?;
                self.finish(&msg, a["screenshot"].as_bool().unwrap_or(shot))
            }
            "home" => {
                if self.locked()? { return Err("iPhone locked; call phone_unlock first.".into()); }
                self.wda("/wda/homescreen", "POST", Some(json!({})), TIMEOUT_ACTION)?;
                self.finish("Home screen.", a["screenshot"].as_bool().unwrap_or(true))
            }
            "open_app" => {
                if self.locked()? { return Err("iPhone locked; call phone_unlock first.".into()); }
                self.in_session("/wda/apps/activate", "POST", Some(json!({"bundleId":a["bundle_id"]})), TIMEOUT_ACTION)?;
                self.finish("Opened.", a["screenshot"].as_bool().unwrap_or(true))
            }
            _ => Err(format!("no phone tool {tool}")),
        }
    }
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
