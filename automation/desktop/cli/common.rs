//! Desktop node tool schema registration and cross-platform tool dispatch (`mac_*` / `win_*` / `linux_*`).
use crate::os;
use hive_protocol::{b64, n, s, tool};
use serde_json::{json, Value};

pub fn tools() -> Vec<Value> {
    let (k, on) = (os::KIND, os::NAME);
    let mut shot = if cfg!(target_os = "macos") {
        tool(
            "mac_screenshot",
            "Capture Mac screen (app=\"\") or one app window.",
            json!({"app":s("App name or ''")}),
            &["app"],
        )
    } else {
        tool(&format!("{k}_screenshot"), &format!("Capture {on} screen."), json!({}), &[])
    };
    shot["lock"] = json!("input");
    let acts = if cfg!(target_os = "macos") {
        "list_apps|open|close_app|read|press|set_value|click|drag|scroll|type|key|authenticate|hand_back"
    } else {
        "list_apps|open|close_app|read|press|set_value|click|drag|scroll|type|key"
    };
    let mut input = tool(
        &format!("{k}_input"),
        &format!("Inspect & drive apps/UI on {on}: {acts}. `open` and `read(app=...)` auto-launch apps in the background without stealing focus (keys e.g. {}).", os::KEYS),
        json!({"action":s(acts),"app":s("App name discovered via list_apps"),"query":s("Filter"),"index":n("Index"),"x":n("x"),"y":n("y"),"to_x":n("to_x"),"to_y":n("to_y"),"dx":n("dx"),"dy":n("dy"),"button":s("left|right"),"count":n("1..3"),"text":s("text"),"keys":s("keys"),"enter":{"type":"boolean"}}),
        &["action"],
    );
    input["lock"] = json!("input");
    let mut all = vec![shot, input];
    if cfg!(target_os = "macos") {
        let mut t = tool(
            "mac_take_over",
            "Last resort: ask for native mouse/keyboard only when necessary (auto-dismisses after 45s if owner is away). Finish shell preparation first; after approval use native input immediately, then call mac_input(action=\"hand_back\") as soon as done or if no longer needed.",
            json!({"why":s("One short plain-language reason, max 160 characters"),"minutes":n("Minutes")}),
            &["why", "minutes"],
        );
        t["lock"] = json!("input");
        t["timeout"] = json!(660);
        all.push(t);
        all.push(tool("mac_apple", "EventKit SSOT for Apple Reminders & Calendar.",
            json!({"action":s("list_reminders|create_reminder|complete_reminder|delete_reminder|list_events|create_event|delete_event"),"external_id":s("id"),"title":s("title"),"list":s("list"),"calendar":s("cal"),"due":s("ISO"),"start":s("ISO"),"end":s("ISO"),"location":s("loc"),"notes":s("notes"),"priority":n("0..9"),"completed":{"type":"boolean"},"include_completed":{"type":"boolean"},"all_day":{"type":"boolean"},"limit":n("max")}), &["action"]));
    }
    all.extend([
        tool(
            &format!("{k}_shell"),
            &format!("Run {} on {on}.", os::SHELL),
            json!({"command":s("cmd"),"timeout":n("secs")}),
            &["command", "timeout"],
        ),
        tool(
            &format!("{k}_get_file"),
            &format!("Copy file from {on} to VM."),
            json!({"path":s("path")}),
            &["path"],
        ),
        tool(
            &format!("{k}_put_file"),
            &format!("Copy file from VM to {on}."),
            json!({"vm_path":s("vm_path"),"path":s("path")}),
            &["vm_path", "path"],
        ),
    ]);
    for t in all.iter_mut().rev().take(2) {
        t["timeout"] = json!(600);
    }
    all
}

pub fn run(tool: &str, a: &Value) -> Result<Value, String> {
    let f = |k: &str| a[k].as_f64().unwrap_or(0.0);
    let st = |k: &str| a[k].as_str().unwrap_or("");
    let done = |t: &str| Ok(json!({ "text": t }));
    let op = tool.strip_prefix(os::KIND).and_then(|t| t.strip_prefix('_')).unwrap_or("");
    let op = if op == "input" { st("action") } else { op };
    match op {
        "screenshot" => os::screenshot(st("app")),
        "list_apps" => done(&os::list_apps()),
        "open" => done(&os::open_app(st("app"))?),
        "close_app" => done(&os::close_app(st("app"))?),
        "read" => done(&os::read_ui(st("app"), st("query"))?),
        "press" => done(&os::press_ui(a["index"].as_u64().ok_or("press requires index")? as usize)?),
        "set_value" => {
            done(&os::set_value_ui(a["index"].as_u64().ok_or("set_value requires index")? as usize, st("text"))?)
        }
        "click" => { os::click(f("x"), f("y"), a["button"] == "right", a["count"].as_i64().unwrap_or(1).clamp(1, 3))?; done("Clicked.") }
        "drag" => { os::drag(f("x"), f("y"), f("to_x"), f("to_y"))?; done("Dragged.") }
        "scroll" => { os::scroll(f("x"), f("y"), f("dx") as i64, f("dy") as i64)?; done("Scrolled.") }
        "type" => { os::type_text(st("text"), st("app"))?; done("Typed.") }
        "type_password" => {
            if let Some(e) = a["credential_error"].as_str() { return Err(e.into()); }
            let pw = a["password"].as_str().ok_or("No saved password delivered.")?;
            let idx = a["index"].as_u64().or_else(|| a["i"].as_u64()).map(|v| v as usize);
            done(&os::type_password(pw, st("app"), idx, a["enter"].as_bool().unwrap_or(false))?)
        }
        "key" => { os::key(st("keys"), st("app"))?; done("Pressed.") }
        #[cfg(target_os = "macos")]
        "take_over" => os::take_over(a),
        #[cfg(target_os = "macos")]
        "apple" => crate::os::apple::run(a),
        #[cfg(target_os = "macos")]
        "hand_back" => { os::give_back(); done("Handed Mac back.") }
        #[cfg(target_os = "macos")]
        "authenticate" => { let idx = a["index"].as_u64().map(|v| v as usize); done(&os::authenticate(st("app"), idx, a["enter"].as_bool().unwrap_or(false))?) }
        "generate_app" => {
            let spec = crate::app_gen::AppSpec::from_json(a)?;
            let res = crate::app_gen::build_and_sign(&spec, None)?;
            Ok(json!({ "text": res.to_string() }))
        }
        "rootd_status" => {
            let up = crate::rootd::available();
            Ok(json!({ "text": json!({"available": up, "socket": crate::rootd::SOCKET_PATH}).to_string() }))
        }
        "rootd_call" => {
            #[cfg(unix)]
            {
                let res = crate::rootd::request(None, a)?;
                Ok(json!({ "text": res.to_string() }))
            }
            #[cfg(not(unix))]
            Err("rootd_call is only supported on macOS/Unix.".into())
        }
        "shell" => {
            #[cfg(target_os = "macos")]
            if os::handed() {
                return Err(
                    "Hand back Mac control before running shell commands: mac_input(action=\"hand_back\").".into(),
                );
            }
            #[cfg(target_os = "macos")]
            if let Some(why) = hive_protocol::rules::check_mac_background_window_cmd_local(st("command")) {
                return Err(why);
            }
            if os::blocks_automation_popup(st("command")) {
                return Err("Blocked osascript 'tell application' (triggers per-app macOS Automation popups). Use Hive's zero-popup universal tools instead: mac_input(action=\"open\"|\"read\"|\"press\"|\"set_value\"|\"close_app\", app=...), mac_screenshot(app=...), mac_apple, or direct SQLite/file reads.".into());
            }
            #[cfg(unix)]
            if let Some(routed) = crate::rootd::try_route_shell(st("command")) {
                return routed.map(|text| json!({ "text": text }));
            }
            let secs = a["timeout"].as_u64().unwrap_or(120).clamp(1, 1800);
            let (ok, out, err) = hive_protocol::run_timed_cmd(os::shell(st("command")), secs)?;
            let text = format!("{out}{err}");
            let n = text.chars().count();
            let tail: String = if n > 20000 { text.chars().skip(n - 20000).collect() } else { text };
            Ok(json!({ "text": format!("exit {}\n{tail}", if ok { 0 } else { 1 }) }))
        }
        "get_file" => {
            let p = st("path");
            let data = std::fs::read(p).map_err(|e| format!("couldn't read {p}: {e}"))?;
            let name = std::path::Path::new(p)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or("file".into());
            Ok(json!({ "data": b64::encode(&data), "name": name }))
        }
        "put_file" => {
            let p = st("path");
            let data = b64::decode(st("data")).ok_or("no file data came with the call")?;
            if let Some(d) = std::path::Path::new(p).parent() { std::fs::create_dir_all(d).ok(); }
            std::fs::write(p, &data).map_err(|e| format!("couldn't write {p}: {e}"))?;
            done(&format!("Wrote {} bytes to {p}.", data.len()))
        }
        _ => Err(format!("this {} has no tool {tool}", os::NAME)),
    }
}

#[cfg(any(target_os = "macos", windows))]
pub fn pause(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}
