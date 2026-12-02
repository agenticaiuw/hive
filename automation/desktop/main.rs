#![cfg_attr(windows, windows_subsystem = "windows")]
//! Hive desktop node & native IDE: runs macOS/Windows tools, menu bar + native T3-Code IDE, local Tailnet proxy, and AI harness hooks/MCP.
mod harness;
#[cfg(target_os = "macos")]
mod ide;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;
use harness::{connect, hook, mcp, sessions};
#[cfg(target_os = "macos")]
use os::bar;

fn save(server: &str, token: &str, id: &str) -> Result<(), String> {
    let path = hive_protocol::conf_path("node");
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(
        path,
        serde_json::json!({ "server": server.trim_end_matches('/'), "token": token, "id": id })
            .to_string(),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn open(url: &str) {
    os::shell(&format!(
        "{} '{url}'",
        if cfg!(windows) {
            "Start-Process"
        } else {
            "open"
        }
    ))
    .status()
    .ok();
}

fn connect_tailnet(
    target: &str,
    existing: Option<hive_protocol::Conf>,
) -> Result<hive_protocol::Conf, String> {
    let (door, found) = tailnet::open(target, &format!("{}-{}", os::KIND, os::host()), &open)?;
    if let Some(c) = existing {
        if ureq::get(&format!("{door}/api/me"))
            .timeout(std::time::Duration::from_secs(5))
            .set("authorization", &format!("Bearer {}", c.token))
            .call()
            .is_ok()
        {
            if found != c.server && found != "auto" {
                save(&found, &c.token, &c.id).ok();
            }
            return Ok(hive_protocol::Conf { server: door, ..c });
        }
    }
    let id = hive_protocol::stable_id(os::KIND);
    let token = local::pair_at(&door, os::KIND, &os::host())?;
    save(&found, &token, &id)?;
    Ok(hive_protocol::Conf {
        server: door,
        token,
        id,
    })
}

fn join() -> Result<hive_protocol::Conf, String> {
    let set_up = !local::up();
    if set_up && local::setup(&open)? == local::Setup::Elsewhere {
        return connect_tailnet("auto", None);
    }
    let (id, token) = (
        hive_protocol::stable_id(os::KIND),
        local::pair_at(local::SERVER, os::KIND, &os::host())?,
    );
    save(local::SERVER, &token, &id)?;
    Ok(hive_protocol::Conf {
        server: local::SERVER.into(),
        token,
        id,
    })
}

fn serve(c: hive_protocol::Conf) {
    sessions::start(hive_protocol::Conf {
        server: c.server.clone(),
        token: c.token.clone(),
        id: c.id.clone(),
    });
    #[cfg(target_os = "macos")]
    phone_setup::start(&c);
    hive_protocol::run(c, hive_protocol::Node { kind: os::KIND, name: os::host(), package: "hive", tools: common::tools(),
        notes: format!("The owner's {}: {}_* tools. One agent drives input at a time; shell ({}) and files run alongside.", os::NAME, os::KIND, os::SHELL) }, common::run)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |e: String| -> ! {
        eprintln!("{e}");
        std::process::exit(1)
    };
    match args.first().map(|s| s.as_str()) {
        Some("hook") => hook::run(),
        Some("sessions") => {
            sessions::run(tailnet::load().unwrap_or_else(|| fail("Open Hive first".into())))
        }
        Some("mcp") => mcp::serve(),
        Some("connect") => match connect::run(args.get(1).map(|s| s.as_str()).unwrap_or("all")) {
            Ok(m) => println!("{m}"),
            Err(e) => fail(e),
        },
        Some("--version") => println!("{}", hive_protocol::DEVICES),
        None => {
            #[cfg(target_os = "macos")]
            {
                os::install();
                std::thread::spawn(|| loop {
                    let paired = hive_protocol::load("node").map(|c| {
                        if local::is(&c.server) {
                            if local::up() || local::service_installed() {
                                Ok(c)
                            } else {
                                connect_tailnet("auto", Some(c))
                            }
                        } else {
                            let t = c.server.clone();
                            connect_tailnet(&t, Some(c))
                        }
                    });
                    match paired.unwrap_or_else(join) {
                        Ok(c) => {
                            serve(c);
                            break;
                        }
                        Err(e) => {
                            eprintln!("Hive connect retrying: {e}");
                            std::thread::sleep(std::time::Duration::from_secs(5));
                        }
                    }
                });
                bar::run()
            }
            #[cfg(windows)]
            {
                let paired = hive_protocol::load("node").map(|c| {
                    if local::is(&c.server) {
                        if local::up() || local::service_installed() {
                            Ok(c)
                        } else {
                            connect_tailnet("auto", Some(c))
                        }
                    } else {
                        let t = c.server.clone();
                        connect_tailnet(&t, Some(c))
                    }
                });
                match paired.unwrap_or_else(join) {
                    Ok(c) => serve(c),
                    Err(e) => eprintln!("{e}"),
                }
            }
        }
        _ => fail(
            "usage: hive | hive hook | hive mcp | hive connect [claude|codex|antigravity|all]"
                .into(),
        ),
    }
}

mod common {
    use crate::os;
    use hive_protocol::{b64, n, s, tool};
    use serde_json::{json, Value};
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    pub fn tools() -> Vec<Value> {
        let (k, on) = (os::KIND, os::NAME);
        let mut shot = if cfg!(target_os = "macos") {
            tool(
                "mac_screenshot",
                "See the Mac: whole screen (app=\"\") or one app window in background.",
                json!({ "app": s("App name or \"\" for whole screen") }),
                &["app"],
            )
        } else {
            tool(
                &format!("{k}_screenshot"),
                &format!("See the {on} screen."),
                json!({}),
                &[],
            )
        };
        shot["lock"] = json!("input");
        let acts = if cfg!(target_os = "macos") {
            "read|press|set_value|click|drag|scroll|type|key|authenticate|hand_back"
        } else {
            "read|press|set_value|click|drag|scroll|type|key"
        };
        let mut input = tool(&format!("{k}_input"),
        &format!("Drive UI/input on {on}. Prefer fast UI tree: read(app?,query?), press(index), set_value(index,text). Raw input: {acts} (keys e.g. {}).", os::KEYS),
        json!({ "action": s(acts), "app": s("App name"), "query": s("Filter"), "index": n("Element index"), "x": n("x"), "y": n("y"), "to_x": n("to_x"), "to_y": n("to_y"), "dx": n("dx"), "dy": n("dy"), "button": s("left|right"), "count": n("1..3"), "text": s("text"), "keys": s("keys joined with +") }), &["action"]);
        input["lock"] = json!("input");
        let mut all = vec![shot, input];
        if cfg!(target_os = "macos") {
            let mut t = tool("mac_take_over", "Ask owner to hand over Mac pointer/keyboard for minutes; call hand_back when done.", json!({ "why": s("Reason"), "minutes": n("Minutes") }), &["why", "minutes"]);
            t["lock"] = json!("input");
            t["timeout"] = json!(660);
            all.push(t);
            all.push(tool("mac_apple", "EventKit SSOT for Apple Reminders & Calendar: list/create/complete/delete_reminder, list/create/delete_event.",
            json!({ "action": s("list_reminders|create_reminder|complete_reminder|delete_reminder|list_events|create_event|delete_event"), "external_id": s("EventKit external_id"), "title": s("Title"), "list": s("Reminders list"), "calendar": s("Calendar"), "due": s("ISO-8601"), "start": s("ISO-8601"), "end": s("ISO-8601"), "location": s("Location"), "notes": s("Notes"), "priority": n("0..9"), "completed": {"type":"boolean"}, "include_completed": {"type":"boolean"}, "all_day": {"type":"boolean"}, "limit": n("Max items") }), &["action"]));
        }
        all.extend([
            tool(
                &format!("{k}_shell"),
                &format!("Run a {} command on the {on}.", os::SHELL),
                json!({ "command": s("Command"), "timeout": n("Seconds") }),
                &["command", "timeout"],
            ),
            tool(
                &format!("{k}_get_file"),
                &format!("Copy file from {on} to Hive VM."),
                json!({ "path": s("Local path") }),
                &["path"],
            ),
            tool(
                &format!("{k}_put_file"),
                &format!("Copy file from Hive VM to {on}."),
                json!({ "vm_path": s("VM path"), "path": s("Local path") }),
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
        let op = tool
            .strip_prefix(os::KIND)
            .and_then(|t| t.strip_prefix('_'))
            .unwrap_or("");
        let op = if op == "input" { st("action") } else { op };
        match op {
            "screenshot" => os::screenshot(st("app")),
            "read" => done(&os::read_ui(st("app"), st("query"))?),
            "press" => done(&os::press_ui(
                a["index"]
                    .as_u64()
                    .ok_or("action=press requires integer index")? as usize,
            )?),
            "set_value" => done(&os::set_value_ui(
                a["index"]
                    .as_u64()
                    .ok_or("action=set_value requires integer index")? as usize,
                st("text"),
            )?),
            "click" => {
                os::click(
                    f("x"),
                    f("y"),
                    a["button"] == "right",
                    a["count"].as_i64().unwrap_or(1).clamp(1, 3),
                )?;
                done("Clicked.")
            }
            "drag" => {
                os::drag(f("x"), f("y"), f("to_x"), f("to_y"))?;
                done("Dragged.")
            }
            "scroll" => {
                os::scroll(f("x"), f("y"), f("dx") as i64, f("dy") as i64)?;
                done("Scrolled.")
            }
            "type" => {
                os::type_text(st("text"))?;
                done("Typed.")
            }
            "type_password" => {
                if let Some(e) = a["credential_error"].as_str() {
                    return Err(e.into());
                }
                os::type_text(
                    a["password"]
                        .as_str()
                        .ok_or("No saved password was delivered.")?,
                )?;
                done("Typed the saved password.")
            }
            "key" => {
                os::key(st("keys"))?;
                done("Pressed.")
            }
            #[cfg(target_os = "macos")]
            "take_over" => os::take_over(a),
            #[cfg(target_os = "macos")]
            "apple" => crate::os::apple::run(a),
            #[cfg(target_os = "macos")]
            "hand_back" => {
                os::give_back();
                done("Handed the Mac's pointer and keyboard back to the owner.")
            }
            #[cfg(target_os = "macos")]
            "authenticate" => {
                os::authenticate()?;
                done("Typed the saved Mac password.")
            }
            "shell" => shell(
                os::shell(st("command")),
                a["timeout"].as_u64().unwrap_or(120).clamp(1, 1800),
            ),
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
                if let Some(d) = std::path::Path::new(p).parent() {
                    std::fs::create_dir_all(d).ok();
                }
                std::fs::write(p, &data).map_err(|e| format!("couldn't write {p}: {e}"))?;
                done(&format!("Wrote {} bytes to {p}.", data.len()))
            }
            _ => Err(format!("this {} has no tool {tool}", os::NAME)),
        }
    }

    pub fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn shell(mut cmd: std::process::Command, secs: u64) -> Result<Value, String> {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let o = std::thread::spawn(move || {
            let mut b = Vec::new();
            out.read_to_end(&mut b).ok();
            b
        });
        let e = std::thread::spawn(move || {
            let mut b = Vec::new();
            err.read_to_end(&mut b).ok();
            b
        });
        let end = Instant::now() + Duration::from_secs(secs);
        let st = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(s);
            }
            if Instant::now() > end {
                child.kill().ok();
                child.wait().ok();
                break None;
            }
            pause(100);
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.join().unwrap_or_default()),
            String::from_utf8_lossy(&e.join().unwrap_or_default())
        );
        let tail: String = if text.chars().count() > 20000 {
            text.chars().skip(text.chars().count() - 20000).collect()
        } else {
            text
        };
        Ok(
            json!({ "text": match st { Some(s) => format!("exit {}\n{tail}", s.code().unwrap_or(-1)), None => format!("timed out after {secs}s\n{tail}") } }),
        )
    }
}

mod local {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    pub const SERVER: &str = "http://127.0.0.1:8790";
    pub const ELSEWHERE: i32 = 3;
    #[derive(Debug, PartialEq)]
    pub enum Setup {
        Here,
        Elsewhere,
    }

    pub fn is(server: &str) -> bool {
        server.trim_end_matches('/') == SERVER
    }

    pub fn up() -> bool {
        ureq::get(&format!("{SERVER}/health"))
            .timeout(Duration::from_secs(2))
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
            .and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v["ok"] == true)
    }

    pub fn service_installed() -> bool {
        #[cfg(target_os = "macos")]
        {
            return std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("Library/LaunchAgents/app.hive.server.plist")
                .exists();
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            return Command::new("reg")
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "Hive server",
                ])
                .creation_flags(0x0800_0000)
                .output()
                .is_ok_and(|o| o.status.success());
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            false
        }
    }

    pub fn pair_at(base: &str, kind: &str, name: &str) -> Result<String, String> {
        let r = ureq::post(&format!("{base}/api/pair/tailnet"))
            .timeout(Duration::from_secs(10))
            .set("content-type", "application/json")
            .send_string(&serde_json::json!({ "kind": kind, "name": name }).to_string());
        let body = match r {
            Ok(r) => r.into_string().unwrap_or_default(),
            Err(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default(),
            Err(e) => return Err(e.to_string()),
        };
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        v["token"].as_str().map(String::from).ok_or_else(|| {
            v["error"]
                .as_str()
                .unwrap_or("the Hive Server didn't take this computer in")
                .to_string()
        })
    }

    pub fn setup(open: &dyn Fn(&str)) -> Result<Setup, String> {
        let exe = program()?;
        let mut c = Command::new(&exe);
        c.arg("ui")
            .env("HIVE_JOINABLE", "1")
            .env_remove("HIVE_REPO")
            .env_remove("HIVE_STATE")
            .env_remove("HIVE_ADDR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let mut child = c
            .spawn()
            .map_err(|e| format!("Couldn't start Hive Server's setup: {e}"))?;
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .ok();
        if url.trim().is_empty() {
            return Err("Hive Server's setup stopped before it opened.".into());
        }
        open(url.trim());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3 * 3600) {
            if up() {
                return Ok(Setup::Here);
            }
            if let Ok(Some(st)) = child.try_wait() {
                if st.code() == Some(ELSEWHERE) {
                    return Ok(Setup::Elsewhere);
                }
                for _ in 0..20 {
                    if up() {
                        return Ok(Setup::Here);
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                return Err("Hive Server's setup closed before finishing.".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        child.kill().ok();
        Err("Hive Server's setup didn't finish.".into())
    }

    fn program() -> Result<std::path::PathBuf, String> {
        let name = if cfg!(windows) {
            "hive-server.exe"
        } else {
            "hive-server"
        };
        if let Some(p) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join(name)))
            .filter(|p| p.exists())
        {
            return Ok(p);
        }
        crate::tailnet::fetch(
            if cfg!(windows) {
                "hive-server-windows.exe"
            } else {
                "hive-server-macos"
            },
            "hive-server",
        )
        .map_err(|e| format!("Couldn't download Hive Server: {e}"))
    }
}

mod tailnet {
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    const DOOR: &str = "127.0.0.1:8791";

    pub fn load() -> Option<hive_protocol::Conf> {
        let mut c = hive_protocol::load("node")?;
        if !crate::local::is(&c.server) {
            c.server = format!("http://{DOOR}");
        }
        Some(c)
    }
    pub fn dir() -> PathBuf {
        hive_protocol::conf_path("node").with_file_name("")
    }

    pub fn open(
        server: &str,
        label: &str,
        login: &dyn Fn(&str),
    ) -> Result<(String, String), String> {
        let door = format!("http://{DOOR}");
        if server != "auto"
            && std::net::TcpStream::connect_timeout(
                &DOOR.parse().unwrap(),
                Duration::from_millis(300),
            )
            .is_ok()
        {
            return Ok((door, server.into()));
        }
        let exe = fetch(&hive_protocol::tailnet_asset(), "hive-tailnet")
            .map_err(|e| format!("Couldn't download Tailscale: {e}"))?;
        let name: String = format!("hive-{label}")
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let mut c = Command::new(&exe);
        c.args(["dial", "--name", &name, "--to", server, "--listen", DOOR])
            .arg("--state")
            .arg(dir().join("tailscale"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let mut child = c
            .spawn()
            .map_err(|e| format!("Couldn't start Tailscale: {e}"))?;
        let (tx, rx) = mpsc::channel::<serde_json::Value>();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            let _keep = child.stdin.take();
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&l) {
                    tx.send(v).ok();
                }
            }
            child.wait().ok();
        });
        let mut found = server.to_string();
        loop {
            let v = rx
                .recv_timeout(Duration::from_secs(600))
                .map_err(|_| "Tailscale sign-in didn't finish.".to_string())?;
            if let Some(u) = v["login"].as_str() {
                login(u)
            }
            if let Some(s) = v["server"].as_str() {
                found = s.into()
            }
            if v["address"].is_string() {
                return Ok((door, found));
            }
            if let Some(e) = v["error"].as_str() {
                return Err(format!("Tailscale: {e}"));
            }
        }
    }

    pub fn fetch(asset: &str, name: &str) -> Result<PathBuf, String> {
        let bin = dir().join("bin");
        let exe = bin.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.into()
        });
        let stamp = bin.join(format!("{name}.version"));
        if exe.exists()
            && std::fs::read_to_string(&stamp).unwrap_or_default() == hive_protocol::DEVICES
        {
            return Ok(exe);
        }
        let r = match hive_protocol::release(asset) {
            Ok(r) => r,
            Err(_) if exe.exists() => return Ok(exe),
            Err(e) => return Err(e),
        };
        std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let part = bin.join(format!("{name}.part"));
        std::io::copy(
            &mut r.into_reader(),
            &mut std::fs::File::create(&part).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).ok();
        }
        std::fs::rename(&part, &exe).map_err(|e| e.to_string())?;
        std::fs::write(&stamp, hive_protocol::DEVICES).ok();
        Ok(exe)
    }
}

mod ui {
    pub const MAX_ITEMS: usize = 200;

    #[derive(Clone, Debug, PartialEq)]
    pub struct UiElem {
        pub role: String,
        pub label: String,
        pub value: String,
        pub x: f64,
        pub y: f64,
        pub w: f64,
        pub h: f64,
        pub enabled: bool,
        pub actions: Vec<String>,
    }

    impl UiElem {
        pub fn center(&self) -> (f64, f64) {
            (self.x + self.w / 2.0, self.y + self.h / 2.0)
        }
        pub fn matches_query(&self, q: &str) -> bool {
            q.is_empty()
                || self.role.to_lowercase().contains(q)
                || self.label.to_lowercase().contains(q)
                || self.value.to_lowercase().contains(q)
        }
    }

    pub fn is_sensitive_role(role: &str, subrole: &str) -> bool {
        let (r, s) = (role.to_lowercase(), subrole.to_lowercase());
        r.contains("secure")
            || r.contains("password")
            || s.contains("secure")
            || s.contains("password")
    }

    pub fn clean_text(raw: &str, max_chars: usize) -> String {
        let mut out = String::new();
        let mut prev_ws = true;
        for ch in raw.chars() {
            if ch.is_whitespace() {
                if !prev_ws {
                    out.push(' ');
                    prev_ws = true;
                }
            } else {
                out.push(ch);
                prev_ws = false;
            }
            if out.chars().count() >= max_chars {
                break;
            }
        }
        let t = out.trim_end();
        if raw.trim().chars().count() > max_chars {
            format!("{t}…")
        } else {
            t.to_string()
        }
    }

    pub fn format_tree(header: &str, elems: &[UiElem], query: &str) -> String {
        let q = query.trim().to_lowercase();
        let mut lines = Vec::new();
        for (i, e) in elems.iter().enumerate() {
            if !e.matches_query(&q) {
                continue;
            }
            let (cx, cy) = e.center();
            let mut l = format!("[{i}] {}", e.role);
            if !e.label.is_empty() {
                l.push_str(&format!(" {:?}", e.label));
            }
            if !e.value.is_empty() && e.value != e.label {
                l.push_str(&format!(" value={:?}", e.value));
            }
            l.push_str(&format!(" @({cx:.0},{cy:.0})"));
            if !e.enabled {
                l.push_str(" [disabled]");
            }
            if !e.actions.is_empty() {
                l.push_str(&format!(" [{}]", e.actions.join(",")));
            }
            lines.push(l);
            if lines.len() >= MAX_ITEMS {
                break;
            }
        }
        let sum = if q.is_empty() {
            format!("{header} — {} elements", lines.len())
        } else {
            format!(
                "{header} — {} matching {query:?} (of {} cached)",
                lines.len(),
                elems.len()
            )
        };
        if lines.is_empty() {
            format!("{sum}\n(no matching elements)")
        } else {
            format!("{sum}\n{}", lines.join("\n"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn detects_sensitive_roles() {
            assert!(
                is_sensitive_role("AXSecureTextField", "")
                    && is_sensitive_role("AXTextField", "AXSecureTextField")
                    && is_sensitive_role("PasswordBox", "")
                    && !is_sensitive_role("AXTextField", "AXSearchField")
            );
        }
    }
}

#[cfg(target_os = "macos")]
mod phone_setup {
    use idevice::{
        core_device_proxy::CoreDeviceProxy,
        remote_pairing::{RemotePairingClient, RpPairingFile},
        rsd::RsdHandshake,
        services::{
            afc::{opcode::AfcFopenMode, AfcClient},
            house_arrest::HouseArrestClient,
        },
        usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
        IdeviceService, RemoteXpcClient,
    };
    use std::{
        collections::{HashMap, HashSet},
        io::Read,
        time::Duration,
    };

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
    const DOCS: &str = "/Documents";

    pub fn start(c: &hive_protocol::Conf) {
        let (server, token, host) = (c.server.clone(), c.token.clone(), format!("Hive-{}", c.id));
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let agent = ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(15))
                .build();
            let (mut complete, mut pending, mut said) = (
                HashSet::new(),
                HashMap::<String, Vec<u8>>::new(),
                HashMap::<String, String>::new(),
            );
            let mut say = |dev: &str, why: String| {
                if said.get(dev) != Some(&why) {
                    eprintln!("iPhone setup: {why}");
                    said.insert(dev.into(), why);
                }
            };
            loop {
                match rt.block_on(async {
                    tokio::time::timeout(Duration::from_secs(5), devices()).await
                }) {
                    Ok(Err(e)) => say("", format!("couldn't list USB iPhones: {e}")),
                    Err(_) => say("", "listing USB iPhones timed out".into()),
                    Ok(Ok(found)) => {
                        say("", format!("{} iPhone(s) plugged in", found.len()));
                        complete.retain(|id| found.contains(id));
                        for dev in found {
                            if complete.contains(&dev) {
                                continue;
                            }
                            let url = format!("{server}/api/phone/bootstrap/{dev}");
                            let auth = format!("Bearer {token}");
                            let cloud = match agent.get(&url).set("Authorization", &auth).call() {
                                Ok(r) => {
                                    let mut b = vec![];
                                    if r.into_reader().take(16385).read_to_end(&mut b).is_err()
                                        || b.len() > 16384
                                    {
                                        say(&dev, "saved pairing unreadable".into());
                                        continue;
                                    }
                                    Some(b)
                                }
                                Err(ureq::Error::Status(404, _)) => None,
                                Err(e) => {
                                    say(&dev, format!("couldn't ask Hive Server for pairing: {e}"));
                                    continue;
                                }
                            };
                            let cred = match cloud.or_else(|| pending.get(&dev).cloned()) {
                                Some(b) => b,
                                None => match rt.block_on(async {
                                    tokio::time::timeout(Duration::from_secs(90), async {
                                        match installed_identity(&dev).await? {
                                            Some(b) => Ok(b),
                                            None => create_identity(&dev, &host).await,
                                        }
                                    })
                                    .await
                                }) {
                                    Ok(Ok(b)) => {
                                        pending.insert(dev.clone(), b.clone());
                                        b
                                    }
                                    Ok(Err(e)) => {
                                        say(&dev, format!("couldn't pair with iPhone: {e} (unlock and tap Trust)"));
                                        continue;
                                    }
                                    Err(_) => {
                                        say(
                                            &dev,
                                            "pairing timed out (unlock and tap Trust)".into(),
                                        );
                                        continue;
                                    }
                                },
                            };
                            let relay = match agent
                                .post(&url)
                                .set("Authorization", &auth)
                                .set("Content-Type", "application/x-plist")
                                .send_bytes(&cred)
                                .map(|r| r.into_string())
                            {
                                Ok(Ok(s)) => s,
                                Ok(Err(e)) => {
                                    say(&dev, format!("unreadable server reply: {e}"));
                                    continue;
                                }
                                Err(e) => {
                                    say(&dev, format!("couldn't save pairing on server: {e}"));
                                    continue;
                                }
                            };
                            match rt.block_on(async {
                                tokio::time::timeout(
                                    Duration::from_secs(30),
                                    install(&dev, &cred, relay.as_bytes()),
                                )
                                .await
                            }) {
                                Ok(Ok(())) => {
                                    say(&dev, "done: phone control ready".into());
                                    complete.insert(dev.clone());
                                    pending.remove(&dev);
                                }
                                Ok(Err(e)) => say(
                                    &dev,
                                    format!("couldn't write pairing into Hive on iPhone: {e}"),
                                ),
                                Err(_) => say(&dev, "writing pairing to iPhone timed out".into()),
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    }

    async fn usb_devices() -> Result<Vec<UsbmuxdDevice>> {
        Ok(UsbmuxdConnection::default()
            .await?
            .get_devices()
            .await?
            .into_iter()
            .filter(|d| d.connection_type == Connection::Usb)
            .collect())
    }
    async fn devices() -> Result<Vec<String>> {
        Ok(usb_devices().await?.into_iter().map(|d| d.udid).collect())
    }
    async fn device(udid: &str) -> Result<UsbmuxdDevice> {
        Ok(usb_devices()
            .await?
            .into_iter()
            .find(|d| d.udid == udid)
            .ok_or("iPhone unplugged")?)
    }

    async fn documents(udid: &str) -> Result<AfcClient> {
        let p = device(udid)
            .await?
            .to_provider(UsbmuxdAddr::default(), "Hive");
        Ok(HouseArrestClient::connect(&p)
            .await?
            .vend_container("app.hive.xctrunner")
            .await?)
    }

    async fn installed_identity(udid: &str) -> Result<Option<Vec<u8>>> {
        let mut docs = documents(udid).await?;
        if !docs
            .list_dir(DOCS)
            .await?
            .iter()
            .any(|n| n == "developer-pairing.plist")
        {
            return Ok(None);
        }
        let mut f = docs
            .open(
                format!("{DOCS}/developer-pairing.plist"),
                AfcFopenMode::RdOnly,
            )
            .await?;
        let bytes = f.read_entire().await?;
        f.close().await?;
        RpPairingFile::from_bytes(&bytes)?;
        Ok(Some(bytes))
    }

    async fn create_identity(udid: &str, host: &str) -> Result<Vec<u8>> {
        let p = device(udid)
            .await?
            .to_provider(UsbmuxdAddr::default(), "Hive");
        let proxy = CoreDeviceProxy::connect(&p).await?;
        let port = proxy.tunnel_info().server_rsd_port;
        let mut adapter = proxy.create_software_tunnel()?.to_async_handle();
        let hs = RsdHandshake::new(adapter.connect(port).await?).await?;
        let svc = hs
            .services
            .get("com.apple.internal.dt.coredevice.untrusted.tunnelservice")
            .ok_or("no tunnel service")?;
        let mut conn = RemoteXpcClient::new(adapter.connect(svc.port).await?).await?;
        conn.do_handshake().await?;
        conn.recv_root().await?;
        let (mut pairing, mut id) = (
            RemotePairingClient::new(conn, host),
            RpPairingFile::generate(host),
        );
        pairing
            .connect(&mut id, async || "000000".to_string())
            .await?;
        Ok(id.to_bytes())
    }

    async fn install(udid: &str, identity: &[u8], relay: &[u8]) -> Result<()> {
        let expected = RpPairingFile::from_bytes(identity)?;
        if let Some(existing) = installed_identity(udid).await? {
            if RpPairingFile::from_bytes(&existing)?.public_key_bytes()
                != expected.public_key_bytes()
            {
                return Err("a different identity is installed".into());
            }
        }
        let mut docs = documents(udid).await?;
        for (name, bytes) in [
            ("developer-pairing.plist", identity),
            ("phone-relay.json", relay),
        ] {
            let tmp = format!("{DOCS}/.{name}.hive-setup");
            let mut f = docs.open(&tmp, AfcFopenMode::WrOnly).await?;
            f.write_entire(bytes).await?;
            f.close().await?;
            docs.rename(&tmp, &format!("{DOCS}/{name}")).await?;
        }
        Ok(())
    }
}
