#![cfg_attr(windows, windows_subsystem = "windows")]
//! Hive desktop node & native IDE: runs macOS/Windows tools, menu bar + native IDE, and AI harness hooks/MCP.
mod app_gen;
#[path = "harness/checkpoints.rs"]
pub mod checkpoints;
mod harness;
mod rootd;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;
#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use serde_json::Value;
    use std::process::Command;

    pub const KIND: &str = "linux";
    pub const NAME: &str = "Linux";
    pub const SHELL: &str = "sh";
    pub const KEYS: &str = "ctrl+c, alt+tab, enter, escape, down";

    pub fn host() -> String {
        std::fs::read_to_string("/etc/hostname").ok().or_else(|| std::env::var("HOSTNAME").ok())
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Linux".into())
    }
    pub fn shell(cmd: &str) -> Command { let mut c = Command::new("sh"); c.args(["-c", cmd]); c }
    fn unsupported<T>() -> Result<T, String> { Err("desktop UI automation is only supported on macOS and Windows".into()) }
    pub fn screenshot(_app: &str) -> Result<Value, String> { unsupported() }
    pub fn list_apps() -> String { "Open windows: (unsupported on Linux)".into() }
    pub fn open_app(_app: &str) -> Result<String, String> { unsupported() }
    pub fn close_app(_app: &str) -> Result<String, String> { unsupported() }
    pub fn full_disk_access() -> bool { true }
    pub fn developer_mode() -> bool { false }
    pub fn blocks_automation_popup(_cmd: &str) -> bool { false }
    pub fn read_ui(_app: &str, _query: &str) -> Result<String, String> { unsupported() }
    pub fn press_ui(_index: usize) -> Result<String, String> { unsupported() }
    pub fn set_value_ui(_index: usize, _text: &str) -> Result<String, String> { unsupported() }
    pub fn click(_x: f64, _y: f64, _right: bool, _count: i64) -> Result<(), String> { unsupported() }
    pub fn drag(_x: f64, _y: f64, _to_x: f64, _to_y: f64) -> Result<(), String> { unsupported() }
    pub fn scroll(_x: f64, _y: f64, _dx: i64, _dy: i64) -> Result<(), String> { unsupported() }
    pub fn type_text(_text: &str, _app: &str) -> Result<(), String> { unsupported() }
    pub fn type_password(_secret: &str, _app: &str, _index: Option<usize>, _enter: bool) -> Result<String, String> { unsupported() }
    pub fn tcc_status() -> (bool, bool) { (true, true) }
    pub fn key(_combo: &str, _app: &str) -> Result<(), String> { unsupported() }
}
use harness::{connect, hook, mcp};

fn save(server: &str, token: &str, id: &str) -> Result<(), String> {
    let body = serde_json::json!({ "server": server.trim_end_matches('/'), "token": token, "id": id }).to_string();
    hive_protocol::write_private_atomic(&hive_protocol::conf_path("node"), body.as_bytes()).map_err(|e| e.to_string())
}

pub(crate) fn open(url: &str) {
    let opener = if cfg!(windows) { "Start-Process" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    os::shell(&format!("{opener} '{url}'")).status().ok();
}

fn connect_server(target: &str, existing: Option<hive_protocol::Conf>) -> Result<hive_protocol::Conf, String> {
    let raw = target.trim();
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let (before_hash, hash) = raw.split_once('#').map_or((raw, ""), |(u, c)| (u, c));
        let (base, qs) = before_hash.split_once('?').map_or((before_hash, ""), |(u, q)| (u, q));
        let base = base.trim_end_matches('/');
        let mut code = hash.trim().strip_prefix("code=").unwrap_or(hash.trim()).to_string();
        if code.is_empty() {
            for kv in qs.split('&') {
                if let Some(c) = kv.strip_prefix("code=") { code = c.trim().to_string(); break; }
            }
        }
        if let Some(c) = existing {
            match ureq::get(&format!("{base}/api/me"))
                .timeout(std::time::Duration::from_secs(5))
                .set("authorization", &format!("Bearer {}", c.token))
                .call()
            {
                Ok(_) => return Ok(hive_protocol::Conf { server: base.into(), ..c }),
                Err(ureq::Error::Status(401 | 403, _)) => {}
                Err(_) => return Err("Can’t reach Hive Server right now (network blocked or server offline).".into()),
            }
        }
        let id = hive_protocol::stable_id(os::KIND);
        let token = local::pair_at(base, &code, os::KIND, &os::host())?;
        save(base, &token, &id)?;
        return Ok(hive_protocol::Conf { server: base.into(), token, id });
    }
    Err("Paste an https:// (or http://) pairing link from your Hive Server's Settings page.".into())
}

fn join() -> Result<hive_protocol::Conf, String> {
    let set_up = !local::up();
    if set_up {
        if let local::Setup::Elsewhere(ticket) = local::setup(&open)? {
            return connect_server(&ticket, None);
        }
    }
    let (id, token) = (hive_protocol::stable_id(os::KIND), local::pair_at(local::SERVER, "", os::KIND, &os::host())?);
    save(local::SERVER, &token, &id)?;
    Ok(hive_protocol::Conf { server: local::SERVER.into(), token, id })
}

fn serve(c: hive_protocol::Conf) {
    #[cfg(target_os = "macos")] phone_setup::start(&c);
    #[cfg(target_os = "macos")] let vitals_fn: Option<fn() -> serde_json::Value> = Some(os::collect_mac_vitals);
    #[cfg(not(target_os = "macos"))] let vitals_fn: Option<fn() -> serde_json::Value> = None;
    hive_protocol::run_with_vitals(
        c,
        hive_protocol::Node {
            kind: os::KIND, name: os::host(), package: "hive", tools: common::tools(),
            notes: format!("The owner's {}: {}_* tools. One agent drives input at a time; shell ({}) and files run alongside.", os::NAME, os::KIND, os::SHELL),
        },
        vitals_fn,
        common::run,
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |e: String| -> ! {
        eprintln!("{e}");
        std::process::exit(1)
    };
    match args.first().map(|s| s.as_str()) {
        Some("hook") => hook::run(&args[1..]),
        Some("rootd") => {
            if args.get(1).map(String::as_str) == Some("plist") {
                let bin = args.get(2).map(String::as_str).unwrap_or("/Library/PrivilegedHelperTools/app.hive.rootd");
                println!("{}", rootd::launchdaemon_plist(bin));
            } else {
                let sock = args.get(1).map(std::path::PathBuf::from);
                if let Err(e) = rootd::serve(sock.as_deref()) { fail(e); }
            }
        }
        Some("generate-app") => {
            let mut name = String::new();
            let mut summary = String::new();
            let mut template = "utility".to_string();
            let mut swift_source = String::new();
            let mut launch = true;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--name" if i + 1 < args.len() => { i += 1; name = args[i].clone(); }
                    "--summary" | "--prompt" if i + 1 < args.len() => { i += 1; summary = args[i].clone(); }
                    "--template" if i + 1 < args.len() => { i += 1; template = args[i].clone(); }
                    "--swift-file" if i + 1 < args.len() => {
                        i += 1;
                        swift_source = std::fs::read_to_string(&args[i]).unwrap_or_else(|e| fail(format!("read {}: {e}", args[i])));
                    }
                    "--no-launch" => { launch = false; }
                    other if name.is_empty() && !other.starts_with('-') => { name = other.to_string(); }
                    _ => {}
                }
                i += 1;
            }
            let spec = app_gen::AppSpec::from_json(&serde_json::json!({
                "name": name, "summary": summary, "template": template, "swift_source": swift_source, "launch": launch
            })).unwrap_or_else(|e| fail(e));
            match app_gen::build_and_sign(&spec, None) {
                Ok(v) => println!("{v}"),
                Err(e) => fail(e),
            }
        }
        Some("checkpoint") => match checkpoints::cli(&args[1..]) {
            Ok(out) => if !out.is_empty() { println!("{out}"); },
            Err(e) => fail(e),
        },
        Some("check-bloat") => {
            let folder = std::env::current_dir().unwrap_or_else(|e| fail(e.to_string()));
            if let Some(reason) = hive_protocol::rules::bloat_report_staged(&folder.to_string_lossy()) { fail(reason); }
        }
        Some("mcp") => mcp::serve(),
        Some("handoff-worker") => {
            if let Some(spec) = args.get(1) { mcp::run_handoff_worker(spec); }
        }
        Some("detect") => println!("{}", connect::detect_json()),
        Some("doctor") => println!("{}", status::doctor_json()),
        Some("wait-inbox") => {
            let mut sids: Vec<String> = args.iter().skip(1).filter(|s| !s.starts_with('-') && !s.chars().all(|c| c.is_ascii_digit())).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let ov = std::env::var("HIVE_SESSION_OVERRIDE").ok()
                .map(|v| { let t = v.trim(); t.split_once(':').map(|(_, r)| r).unwrap_or(t).trim().to_string() })
                .filter(|s| !s.is_empty());
            if let Some(ref parent) = ov { if !sids.iter().any(|x| x == parent) { sids.push(parent.clone()); } }
            if sids.is_empty() { fail("usage: hive wait-inbox <session-id> [alias-id...] [--timeout <secs>]".into()); }
            let timeout = args.windows(2).find(|w| w[0] == "--timeout").and_then(|w| w[1].parse::<u64>().ok()).unwrap_or(1200).clamp(1, 3600);
            let (primary, lease_sid, lease_rt) = match &ov {
                Some(parent) => (false, parent.clone(), sids[0].clone()),
                None => (true, sids[0].clone(), sids[0].clone()),
            };
            let hb_url = format!("/api/inbox?session={}&runtime={}&primary={}&peek=1", harness::urlencode(&lease_sid), harness::urlencode(&lease_rt), u8::from(primary));
            let lp_url = format!("{hb_url}&wait=25");
            let dirty = hive_protocol::conf_path("inbox-dirty");
            let _guards = write_wait_inbox_pids(&sids);
            let stop_lp = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (tx, rx) = std::sync::mpsc::channel::<WaitHeartbeat>();
            {
                let (stop, url) = (stop_lp.clone(), lp_url);
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        match mcp::call("GET", &url, None, 32) {
                            Ok(v) => match classify_inbox_poll(&v, primary) {
                                WaitHeartbeat::Continue => {}
                                hb => { let _ = tx.send(hb); break; }
                            },
                            Err(_) => { std::thread::sleep(std::time::Duration::from_secs(2)); }
                        }
                    }
                });
            }
            let outcome = wait_for_inbox_dirty_with_heartbeat(&dirty, &sids, timeout, 1, || {
                match rx.try_recv() {
                    Ok(hb) => hb,
                    Err(_) => WaitHeartbeat::Continue,
                }
            });
            stop_lp.store(true, std::sync::atomic::Ordering::Relaxed);
            match outcome {
                WaitOutcome::Dirty(sid, ts) => println!("HIVE_INBOX_NEW:{sid} {ts}"),
                WaitOutcome::Messages => println!("HIVE_INBOX_NEW:{lease_sid} 0"),
                WaitOutcome::Conflict => println!("HIVE_INBOX_CONFLICT:{lease_sid}"),
                WaitOutcome::Transferred => {
                    harness::hook_state::mark_ownership_transferred(&harness::hook_state::default_path(), &[lease_sid.as_str(), lease_rt.as_str()]);
                    println!("HIVE_INBOX_TRANSFERRED:{lease_sid}");
                }
                WaitOutcome::Timeout => println!("HIVE_INBOX_TIMEOUT:{}", sids[0]),
            }
        }
        Some("local-start") => match local::start_headless() { Ok(c) => println!("{}", serde_json::json!({"ok":true,"server":c.server})), Err(e) => fail(e) },
        Some("reconnect-vm") => match local::reconnect_vm() { Ok(c) => println!("{}", serde_json::json!({"ok":true,"server":c.server})), Err(e) => fail(e) },
        Some("connect") => match connect::run(args.get(1).map(|s| s.as_str()).unwrap_or("all")) {
            Ok(m) => println!("{m}"),
            Err(e) => fail(e),
        },
        Some("open") => {
            let arg = args.get(1).map(String::as_str).unwrap_or("tasks").trim();
            let url = if let Ok(tid) = arg.parse::<i64>() { format!("hive://task/{tid}") }
                else if arg == "workspace" {
                    let cwd = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                    let proj = hive_protocol::infer_project(&cwd);
                    let tid = mcp::call("GET", "/api/sessions", None, 5).ok().and_then(|v| v.as_array().and_then(|a| {
                        a.iter().find(|t| !proj.is_empty() && t["project"].as_str() == Some(proj.as_str())).or_else(|| a.first()).and_then(|t| t["id"].as_i64())
                    })).unwrap_or(0);
                    if tid > 0 { format!("hive://task/{tid}") } else { "hive://tasks".into() }
                } else { format!("hive://{arg}") };
            open(&url);
        }
        Some("view") => {
            let (tid, file) = (args.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0), args.get(2).map(String::as_str).unwrap_or(""));
            if tid <= 0 || file.is_empty() { fail("usage: hive view <task_id> <file.html>".into()); }
            let html = std::fs::read_to_string(file).unwrap_or_else(|e| fail(format!("read {file}: {e}")));
            match mcp::call("POST", &format!("/api/tasks/{tid}/view"), Some(&serde_json::json!({"html": html, "enforce": true})), 30) {
                Ok(v) => println!("{}", v["message"].as_str().unwrap_or("Updated Workspace view.")),
                Err(e) => fail(e),
            }
        }
        Some("audit") => {
            let dir = args.get(1).cloned().unwrap_or_else(|| std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
            if dir.trim().is_empty() || !std::path::Path::new(&dir).is_dir() { fail("Give an existing folder path to audit.".into()); }
            let rules = mcp::call("GET", "/api/rules", None, 5).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
            println!("{}", hive_protocol::rules::audit_plan(&dir, &rules));
        }
        Some("addon") => match args.get(1).map(|s| s.as_str()) {
            Some("install") => match hive_protocol::addon::install(args.get(2).map(|s| s.as_str()).unwrap_or("")) {
                Ok(m) => println!("{m}"),
                Err(e) => fail(e),
            },
            Some("status") => println!("{}", hive_protocol::addon::status_json(args.get(2).map(|s| s.as_str()).unwrap_or("parakeet-voice"))),
            _ => fail("usage: hive addon <install|status> <parakeet-voice|kokoro-tts>".into()),
        },
        Some("join") => match args.get(1) {
            Some(ticket) => match connect_server(ticket, None) {
                Ok(c) => println!("Connected to Hive Server ({}).", c.server),
                Err(e) => fail(e),
            },
            None => fail("usage: hive join <https://...#code>".into()),
        },
        Some("sync") => {
            let mut dir_arg: Option<String> = None;
            let mut slug_arg = String::new();
            let mut i = 1;
            while i < args.len() {
                if (args[i] == "--slug" || args[i] == "-p") && i + 1 < args.len() {
                    slug_arg = args[i + 1].clone(); i += 2;
                } else if dir_arg.is_none() {
                    dir_arg = Some(args[i].clone()); i += 1;
                } else { i += 1; }
            }
            let dir = dir_arg.map(std::path::PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            let slug = if !slug_arg.trim().is_empty() { slug_arg.trim().to_string() } else { hive_protocol::infer_project(&dir.to_string_lossy()) };
            if slug.is_empty() { fail("Give a project folder to sync.".into()); }
            match hive_protocol::sync::pack(&dir).and_then(|snap| mcp::call("POST", &format!("/api/projects/{}/sync", harness::urlencode(&slug)), Some(&snap), 120)) {
                Ok(v) => println!("Synced `{slug}` to Hive Server ({}).", v["path"].as_str().unwrap_or("ok")),
                Err(e) => fail(e),
            }
        }
        Some("transcript") => {
            let agent = args.get(1).map(String::as_str).unwrap_or("");
            let start_id = args.get(2).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let tid = args.get(3).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let off = args.get(4).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
            match hive_protocol::read_local_transcript_delta(std::path::Path::new(&home), agent, tid, start_id, off) {
                Some((offset, rows)) => println!("{}", serde_json::json!({"found": true, "offset": offset, "rows": rows})),
                None => println!("{}", serde_json::json!({"found": false, "offset": 0, "rows": []})),
            }
        }
        Some("pull") => {
            let dir = args.get(2).map(std::path::PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            let slug = args.get(1).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| hive_protocol::infer_project(&dir.to_string_lossy()));
            if slug.is_empty() { fail("usage: hive pull [project] [folder]".into()); }
            match mcp::call("GET", &format!("/api/projects/{}/sync", harness::urlencode(&slug)), None, 120).and_then(|snap| hive_protocol::sync::apply(&dir, &snap)) {
                Ok(v) => println!("Pulled `{slug}` from Hive Server into {} ({} files, {}B patch).", dir.display(), v["files_synced"], v["patch_bytes"]),
                Err(e) => fail(e),
            }
        }
        Some("wait") => {
            let (mut task_id, mut session, mut timeout_secs) = (String::new(), String::new(), 3600u64);
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--task" | "-t" if i + 1 < args.len() => { task_id = args[i + 1].clone(); i += 2; }
                    "--session" | "-s" if i + 1 < args.len() => { session = args[i + 1].clone(); i += 2; }
                    "--timeout" if i + 1 < args.len() => { timeout_secs = args[i + 1].parse().unwrap_or(3600); i += 2; }
                    v if task_id.is_empty() && v.chars().all(|c| c.is_ascii_digit()) => { task_id = v.into(); i += 1; }
                    _ => { i += 1; }
                }
            }
            if task_id.is_empty() && session.is_empty() {
                fail("usage: hive wait --task <ID> | --session <SESSION_ID> [--timeout <secs>]".into());
            }
            let query = if !task_id.is_empty() {
                format!("/api/inbox?task={}&wait=25", harness::urlencode(&task_id))
            } else {
                format!("/api/inbox?session={}&wait=25", harness::urlencode(&session))
            };
            let start = std::time::Instant::now();
            loop {
                match mcp::call("GET", &query, None, 35) {
                    Ok(v) => {
                        if harness::hook_state::inbox_ownership_transferred(&v) {
                            println!("HIVE_INBOX_TRANSFERRED:{}", if !session.is_empty() { &session } else { &task_id });
                            return;
                        }
                        let msgs = v["messages"].as_array().cloned().unwrap_or_default();
                        if !msgs.is_empty() {
                            for m in msgs {
                                if let Some(txt) = m["text"].as_str() { println!("[Hive A2A] {txt}"); }
                            }
                            return;
                        }
                    }
                    Err(e) => {
                        eprintln!("Hive wait retrying: {e}");
                        std::thread::sleep(std::time::Duration::from_secs(2));
                    }
                }
                if timeout_secs > 0 && start.elapsed().as_secs() >= timeout_secs {
                    eprintln!("Timed out waiting for Hive A2A message.");
                    std::process::exit(124);
                }
            }
        }
        Some("verify") => {
            let mut dir = std::env::current_dir().unwrap_or_default();
            let mut base = String::from("HEAD");
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--base" && i + 1 < args.len() { base = args[i + 1].clone(); i += 2; }
                else if !args[i].starts_with('-') { dir = std::path::PathBuf::from(&args[i]); i += 1; }
                else { i += 1; }
            }
            match hive_protocol::rules::verifiers::run_cli_verify(&dir, &base) {
                Ok(msg) => println!("{msg}"),
                Err(e) => fail(e),
            }
        }
        Some("--version") => println!("{}", hive_protocol::VERSION),
        None | Some("daemon") => {
            #[allow(unused_variables)]
            let background = args.iter().any(|a| a == "--background");
            #[cfg(target_os = "macos")]
            {
                os::install();
                if !background && os::ensure_daemon_agent() {
                    return;
                }
            }
            #[cfg(unix)]
            let _daemon_lock = match daemon_guard::acquire(&hive_protocol::conf_path("daemon").with_extension("lock")) {
                Some(lock) => lock,
                None => return,
            };
            #[cfg(unix)]
            if !background {
                daemon_guard::watch_parent();
            }
            hive_protocol::process::start_orphan_browser_reaper();
            harness::mcp::start_http_daemon();
            browser_bridge::start();
            connect::auto();
            loop {
                let raw_server = hive_protocol::load("node").map(|c| c.server).unwrap_or_default();
                let paired = hive_protocol::load("node").map(|c| {
                    if local::is(&c.server) {
                        if local::up() || local::service_installed() {
                            Ok(c)
                        } else {
                            local::start_headless().or_else(|_| join())
                        }
                    } else {
                        let t = c.server.clone();
                        connect_server(&t, Some(c))
                    }
                });
                match paired.unwrap_or_else(|| local::start_headless().or_else(|_| join())) {
                    Ok(c) => {
                        status::write(true, &c.server, "");
                        serve(c);
                        status::write(false, &raw_server, "Disconnected from Hive Server; reconnecting…");
                    }
                    Err(e) => {
                        status::write(false, &raw_server, &e);
                        eprintln!("Hive connect retrying: {e}");
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    }
                }
            }
        }
        _ => fail("usage: hive [daemon [--background]] | hive local-start | hive doctor | hive join <ticket> | hive hook | hive mcp | hive checkpoint <snap|list|diff|restore> | hive detect | hive connect [claude|codex|antigravity|cursor|all]".into()),
    }
}

mod common {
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
                if let Some(d) = std::path::Path::new(p).parent() {
                    std::fs::create_dir_all(d).ok();
                }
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
        Elsewhere(String),
    }

    pub fn is(server: &str) -> bool {
        server.trim_end_matches('/') == SERVER
    }

    pub fn up() -> bool {
        ureq::get(&format!("{SERVER}/health")).timeout(Duration::from_secs(2)).call().ok()
            .and_then(|r| r.into_string().ok()).and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v["ok"] == true && v["remote_bridge"] != true)
    }

    pub fn service_installed() -> bool {
        #[cfg(target_os = "macos")]
        { return std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/LaunchAgents/app.hive.server.plist").exists(); }
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; return Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Hive server"]).creation_flags(0x0800_0000).output().is_ok_and(|o| o.status.success()); }
        #[cfg(not(any(target_os = "macos", windows)))]
        { false }
    }

    pub fn pair_at(base: &str, code: &str, kind: &str, name: &str) -> Result<String, String> {
        let r = ureq::post(&format!("{base}/api/pair"))
            .timeout(Duration::from_secs(15))
            .set("content-type", "application/json")
            .send_string(&serde_json::json!({ "code": code, "kind": kind, "name": name }).to_string());
        let body = match r {
            Ok(r) => r.into_string().unwrap_or_default(),
            Err(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default(),
            Err(e) => return Err(e.to_string()),
        };
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        v["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| v["error"].as_str().unwrap_or("the Hive Server didn't take this computer in").to_string())
    }

    pub fn setup(open: &dyn Fn(&str)) -> Result<Setup, String> {
        let exe = program()?;
        let mut c = Command::new(&exe);
        c.arg("ui").env("HIVE_JOINABLE", "1").env_remove("HIVE_REPO").env_remove("HIVE_STATE").env_remove("HIVE_ADDR").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
        let mut guard = hive_protocol::process::ProcessGroupGuard::spawn(c)
            .map_err(|e| format!("Couldn't start Hive Server's setup: {e}"))?;
        let out = guard.child_mut().and_then(|ch| ch.stdout.take()).unwrap();
        let ((url_tx, url_rx), (tkt_tx, tkt_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
        std::thread::spawn(move || {
            let mut sent_url = false;
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let l = line.trim();
                if l.is_empty() { continue; }
                if !sent_url { let _ = url_tx.send(l.to_string()); sent_url = true; } else if let Some(rest) = l.strip_prefix("TICKET ") { let _ = tkt_tx.send(rest.trim().to_string()); }
            }
        });
        let url = url_rx.recv_timeout(Duration::from_secs(15)).map_err(|_| "Hive Server's setup stopped before it opened.".to_string())?;
        open(&url);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3 * 3600) {
            if up() { guard.disarm_process(); return Ok(Setup::Here); }
            if let Ok(Some(st)) = guard.try_wait() {
                guard.disarm_process();
                if st.code() == Some(ELSEWHERE) { return Ok(Setup::Elsewhere(tkt_rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default())); }
                for _ in 0..20 { if up() { return Ok(Setup::Here); } std::thread::sleep(Duration::from_millis(500)); }
                return Err("Hive Server's setup closed before finishing.".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        guard.terminate_now();
        Err("Hive Server's setup didn't finish.".into())
    }

    fn parse_conf(raw: &[u8]) -> Option<hive_protocol::Conf> {
        let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
        Some(hive_protocol::Conf { server: v["server"].as_str()?.trim().into(), token: v["token"].as_str()?.into(), id: v["id"].as_str().unwrap_or("").into() })
    }
    pub fn backup_remote_conf(node_path: &std::path::Path, backup_path: &std::path::Path) {
        if let Ok(raw) = std::fs::read(node_path) { if parse_conf(&raw).is_some_and(|c| !c.server.is_empty() && !is(&c.server)) { let _ = hive_protocol::write_private_atomic(backup_path, &raw); } }
    }
    pub fn restore_remote_conf(node_path: &std::path::Path, backup_path: &std::path::Path) -> Result<hive_protocol::Conf, String> {
        let raw = std::fs::read(backup_path).map_err(|_| "No saved Cloud VM connection found.".to_string())?;
        let conf = parse_conf(&raw).filter(|c| !c.server.is_empty() && !is(&c.server)).ok_or_else(|| "Saved backup is not a remote Cloud VM.".to_string())?;
        hive_protocol::write_private_atomic(node_path, &raw).map_err(|e| e.to_string())?; let _ = std::fs::remove_file(backup_path);
        Ok(conf)
    }

    pub fn reconnect_vm() -> Result<hive_protocol::Conf, String> {
        let conf = restore_remote_conf(&hive_protocol::conf_path("node"), &hive_protocol::conf_path("node-vm-backup"))?;
        #[cfg(unix)]
        let _ = Command::new("pkill").args(["-x", "hive-server"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; let _ = Command::new("taskkill").args(["/F", "/IM", "hive-server.exe"]).creation_flags(0x0800_0000).status(); }
        Ok(conf)
    }

    pub fn start_headless() -> Result<hive_protocol::Conf, String> {
        if !up() {
            let exe = program()?;
            let mut c = Command::new(&exe);
            c.arg("run").env_remove("HIVE_REPO").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            #[cfg(windows)]
            { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
            c.spawn().map_err(|e| format!("Couldn't start local Hive Server: {e}"))?;
            for _ in 0..40 { if up() { break; } std::thread::sleep(Duration::from_millis(250)); }
            if !up() { return Err("Local Hive Server didn't start on 127.0.0.1:8790.".into()); }
        }
        let id = hive_protocol::stable_id(crate::os::KIND);
        let token = pair_at(SERVER, "", crate::os::KIND, &crate::os::host())?;
        backup_remote_conf(&hive_protocol::conf_path("node"), &hive_protocol::conf_path("node-vm-backup"));
        crate::save(SERVER, &token, &id)?;
        Ok(hive_protocol::Conf { server: SERVER.into(), token, id })
    }

    fn program() -> Result<std::path::PathBuf, String> {
        let name = if cfg!(windows) { "hive-server.exe" } else { "hive-server" };
        if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).filter(|p| p.exists()) { return Ok(p); }
        crate::p2p::fetch(if cfg!(windows) { "hive-server-windows.exe" } else { "hive-server-macos" }, "hive-server").map_err(|e| format!("Couldn't download Hive Server: {e}"))
    }
}

mod status {
    use serde_json::{json, Value};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn now_ms() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }
    fn exe_mtime() -> i64 { std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0) }
    pub fn write(online: bool, server: &str, error: &str) {
        let p = hive_protocol::conf_path("status");
        let (tcc_ax, tcc_screen, tcc_fda, dev_mode) = (crate::os::tcc_status().0, crate::os::tcc_status().1, crate::os::full_disk_access(), crate::os::developer_mode());
        let prev_mtime = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["app_mtime"].as_i64()).unwrap_or(0);
        let cur_mtime = exe_mtime();
        let tcc_stale = cfg!(target_os = "macos") && prev_mtime > 0 && cur_mtime != prev_mtime && (!tcc_ax || !tcc_screen);
        let payload = json!({"online":online,"server":server,"error":error,"tcc_ax":tcc_ax,"tcc_screen":tcc_screen,"tcc_fda":tcc_fda,"dev_mode":dev_mode,"tcc_stale":tcc_stale,"app_mtime":cur_mtime,"updated":now_ms()});
        let _ = hive_protocol::write_private_atomic(&p, payload.to_string().as_bytes());
    }

    pub fn doctor_json() -> String {
        let (tcc_ax, tcc_screen) = crate::os::tcc_status();
        let cfg = hive_protocol::load("node");
        let server = cfg.as_ref().map(|c| c.server.clone()).unwrap_or_default();
        let online = crate::p2p::load().and_then(|c| ureq::get(&format!("{}/api/me", c.server)).timeout(std::time::Duration::from_secs(10)).set("authorization", &format!("Bearer {}", c.token)).call().ok()).is_some();
        let legacy_ts = server.contains(".ts.net");
        let hint = if legacy_ts { "Legacy Tailscale server URL detected in node.json. Switch to your server's https:// URL or run locally." } else if cfg!(target_os = "macos") && (!tcc_ax || !tcc_screen) { "macOS Accessibility or Screen Recording permission is missing (after updates, remove Hive with '-' in Privacy & Security and re-add, or run tccutil reset)." } else { "" };
        json!({"online":online,"server":server,"legacy_tailscale":legacy_ts,"local_server_up":crate::local::up(),"tcc_ax":tcc_ax,"tcc_screen":tcc_screen,"hint":hint}).to_string()
    }
}

mod p2p {
    use std::path::PathBuf;

    pub fn dir() -> PathBuf {
        hive_protocol::conf_path("node").with_file_name("")
    }

    #[cfg(not(test))]
    pub fn is_remote_server() -> bool {
        hive_protocol::load("node").is_some_and(|c| !crate::local::is(&c.server))
    }

    pub fn load() -> Option<hive_protocol::Conf> {
        let c = hive_protocol::load("node")?;
        let srv = c.server.trim();
        (srv.starts_with("https://") || srv.starts_with("http://")).then_some(c)
    }

    pub fn fetch(asset: &str, name: &str) -> Result<PathBuf, String> {
        let bin = dir().join("bin");
        let exe = bin.join(if cfg!(windows) { format!("{name}.exe") } else { name.into() });
        let stamp = bin.join(format!("{name}.version"));
        if exe.exists() && std::fs::read_to_string(&stamp).unwrap_or_default() == hive_protocol::DEVICES {
            return Ok(exe);
        }
        let r = match hive_protocol::release(asset) {
            Ok(r) => r,
            Err(_) if exe.exists() => return Ok(exe),
            Err(e) => return Err(e),
        };
        std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let part = bin.join(format!("{name}.part"));
        std::io::copy(&mut r.into_reader(), &mut std::fs::File::create(&part).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).ok(); }
        std::fs::rename(&part, &exe).map_err(|e| e.to_string())?;
        std::fs::write(&stamp, hive_protocol::DEVICES).ok();
        Ok(exe)
    }
}

#[cfg(any(target_os = "macos", windows))]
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
        r.contains("secure") || r.contains("password") || s.contains("secure") || s.contains("password")
    }

    pub fn clean_text(raw: &str, max_chars: usize) -> String {
        hive_protocol::short(&raw.split_whitespace().collect::<Vec<_>>().join(" "), max_chars)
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
            format!("{header} — {} matching {query:?} (of {} cached)", lines.len(), elems.len())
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
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
            let (mut complete, mut pending, mut said) =
                (HashSet::new(), HashMap::<String, Vec<u8>>::new(), HashMap::<String, String>::new());
            let mut say = |dev: &str, why: String| {
                if said.get(dev) != Some(&why) {
                    eprintln!("iPhone setup: {why}");
                    said.insert(dev.into(), why);
                }
            };
            loop {
                match rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), devices()).await }) {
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
                                    if r.into_reader().take(16385).read_to_end(&mut b).is_err() || b.len() > 16384 {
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
                                        say(&dev, "pairing timed out (unlock and tap Trust)".into());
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
                                tokio::time::timeout(Duration::from_secs(30), install(&dev, &cred, relay.as_bytes()))
                                    .await
                            }) {
                                Ok(Ok(())) => {
                                    say(&dev, "done: phone control ready".into());
                                    complete.insert(dev.clone());
                                    pending.remove(&dev);
                                }
                                Ok(Err(e)) => say(&dev, format!("couldn't write pairing into Hive on iPhone: {e}")),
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
        Ok(usb_devices().await?.into_iter().find(|d| d.udid == udid).ok_or("iPhone unplugged")?)
    }

    async fn documents(udid: &str) -> Result<AfcClient> {
        let p = device(udid).await?.to_provider(UsbmuxdAddr::default(), "Hive");
        Ok(HouseArrestClient::connect(&p).await?.vend_container("app.hive.xctrunner").await?)
    }

    async fn installed_identity(udid: &str) -> Result<Option<Vec<u8>>> {
        let mut docs = documents(udid).await?;
        if !docs.list_dir(DOCS).await?.iter().any(|n| n == "developer-pairing.plist") {
            return Ok(None);
        }
        let mut f = docs.open(format!("{DOCS}/developer-pairing.plist"), AfcFopenMode::RdOnly).await?;
        let bytes = f.read_entire().await?;
        f.close().await?;
        RpPairingFile::from_bytes(&bytes)?;
        Ok(Some(bytes))
    }

    async fn create_identity(udid: &str, host: &str) -> Result<Vec<u8>> {
        let p = device(udid).await?.to_provider(UsbmuxdAddr::default(), "Hive");
        let proxy = CoreDeviceProxy::connect(&p).await?;
        let port = proxy.tunnel_info().server_rsd_port;
        let mut adapter = proxy.create_software_tunnel()?.to_async_handle();
        let hs = RsdHandshake::new(adapter.connect(port).await?).await?;
        let svc =
            hs.services.get("com.apple.internal.dt.coredevice.untrusted.tunnelservice").ok_or("no tunnel service")?;
        let mut conn = RemoteXpcClient::new(adapter.connect(svc.port).await?).await?;
        conn.do_handshake().await?;
        conn.recv_root().await?;
        let (mut pairing, mut id) = (RemotePairingClient::new(conn, host), RpPairingFile::generate(host));
        pairing.connect(&mut id, async || "000000".to_string()).await?;
        Ok(id.to_bytes())
    }

    async fn install(udid: &str, identity: &[u8], relay: &[u8]) -> Result<()> {
        let expected = RpPairingFile::from_bytes(identity)?;
        if let Some(existing) = installed_identity(udid).await? {
            if RpPairingFile::from_bytes(&existing)?.public_key_bytes() != expected.public_key_bytes() {
                return Err("a different identity is installed".into());
            }
        }
        let mut docs = documents(udid).await?;
        for (name, bytes) in [("developer-pairing.plist", identity), ("phone-relay.json", relay)] {
            let tmp = format!("{DOCS}/.{name}.hive-setup");
            let mut f = docs.open(&tmp, AfcFopenMode::WrOnly).await?;
            f.write_entire(bytes).await?;
            f.close().await?;
            docs.rename(&tmp, &format!("{DOCS}/{name}")).await?;
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn should_self_install(app: &std::path::Path, home: &str) -> bool {
    if app.extension().is_none_or(|e| e != "app") || app == std::path::Path::new("/Applications/Hive.app") {
        return false;
    }
    let s = app.to_string_lossy();
    let downloads = format!("{home}/Downloads/");
    let desktop = format!("{home}/Desktop/");
    s.starts_with("/Volumes/")
        || s.contains("/AppTranslocation/")
        || (!home.is_empty() && (s.starts_with(&downloads) || s.starts_with(&desktop)))
}

#[cfg(unix)]
mod daemon_guard {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::io::AsRawFd;
    use std::path::Path;
    use std::time::{Duration, Instant};

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    const SIGTERM: i32 = 15;
    const SIGKILL: i32 = 9;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
        fn kill(pid: i32, sig: i32) -> i32;
        fn getppid() -> i32;
    }

    pub struct Lock(File);
    impl Drop for Lock { fn drop(&mut self) { let _ = &self.0; } }
    fn try_lock(file: &File) -> bool { unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 } }
    fn read_pid(file: &mut File) -> Option<i32> {
        let mut s = String::new(); file.seek(SeekFrom::Start(0)).ok()?; file.read_to_string(&mut s).ok()?;
        s.trim().parse::<i32>().ok().filter(|&p| p > 1)
    }
    fn write_pid(file: &mut File) {
        let _ = file.set_len(0); let _ = file.seek(SeekFrom::Start(0)); let _ = writeln!(file, "{}", std::process::id()); let _ = file.flush();
    }
    fn wait_for_lock(file: &File, max: Duration) -> bool {
        let end = Instant::now() + max;
        while Instant::now() < end { if try_lock(file) { return true; } std::thread::sleep(Duration::from_millis(50)); }
        try_lock(file)
    }

    /// Acquires an exclusive lock on the daemon lockfile, replacing any stale holder so only one daemon runs.
    pub fn acquire(path: &Path) -> Option<Lock> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).ok();
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).ok()?;
        if !try_lock(&file) && !wait_for_lock(&file, Duration::from_millis(400)) {
            let me = std::process::id() as i32;
            let old = read_pid(&mut file).filter(|&p| p != me)?;
            unsafe { kill(old, SIGTERM) };
            if !wait_for_lock(&file, Duration::from_secs(2)) {
                unsafe { kill(old, SIGKILL) };
                if !wait_for_lock(&file, Duration::from_secs(1)) {
                    return None;
                }
            }
        }
        write_pid(&mut file);
        Some(Lock(file))
    }

    /// Exits if launched by HiveIDE (`HIVE_APP_PID`) and the parent app exits or is killed.
    pub fn watch_parent() {
        let Some(want) = std::env::var("HIVE_APP_PID").ok().and_then(|s| s.parse::<i32>().ok()).filter(|&p| p > 1)
        else {
            return;
        };
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            let ppid = unsafe { getppid() };
            if ppid != want || unsafe { kill(want, 0) } != 0 {
                std::process::exit(0);
            }
        });
    }
}

mod browser_bridge {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    pub const ADDR: &str = "127.0.0.1:8790";
    pub fn is_remote(s: &str) -> bool {
        let l = s.trim().trim_end_matches('/').to_ascii_lowercase();
        (l.starts_with("https://") || l.starts_with("http://")) && !matches!(l.as_str(), "http://127.0.0.1:8790" | "http://localhost:8790")
    }
    fn ext_origin(o: &str) -> bool {
        let l = o.trim().to_ascii_lowercase();
        !l.chars().any(char::is_control) && ["safari-web-extension://", "chrome-extension://", "moz-extension://"].iter().any(|p| l.starts_with(p))
    }
    fn loopback_origin(o: &str) -> bool {
        let l = o.trim().to_ascii_lowercase();
        !l.chars().any(char::is_control) && l.strip_prefix("http://").is_some_and(|r| r.split_once(':').map_or(matches!(r, "127.0.0.1" | "localhost"), |(h, p)| matches!(h, "127.0.0.1" | "localhost") && p.parse::<u16>().is_ok()))
    }
    fn remote_node() -> Option<hive_protocol::Conf> { hive_protocol::load("node").filter(|c| is_remote(&c.server) && !c.token.trim().is_empty()) }
    pub fn start() {
        std::thread::spawn(|| loop {
            if remote_node().is_none() { std::thread::sleep(Duration::from_secs(3)); continue; }
            let Ok(listener) = TcpListener::bind(ADDR) else { std::thread::sleep(Duration::from_secs(3)); continue; };
            let _ = listener.set_nonblocking(true);
            let mut last = Instant::now();
            loop {
                match listener.accept() {
                    Ok((s, _)) => { std::thread::spawn(move || handle_conn(s)); }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if last.elapsed() >= Duration::from_secs(2) { if remote_node().is_none() { break; } last = Instant::now(); }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(_) => break,
                }
            }
        });
    }
    pub fn respond(method: &str, path: &str, host: &str, origin: Option<&str>, body: &[u8], node: Option<hive_protocol::Conf>) -> (u16, String, Option<String>) {
        if !matches!(host.trim().to_ascii_lowercase().as_str(), "127.0.0.1:8790" | "localhost:8790") { return (403, r#"{"error":"forbidden host"}"#.into(), None); }
        let check_origin = |allow_loopback: bool| match origin {
            None => (true, None),
            Some(o) if ext_origin(o) => (true, Some(o.trim().to_string())),
            Some(o) if allow_loopback && loopback_origin(o) => (true, Some(o.trim().to_string())),
            Some(_) => (false, None),
        };
        match (method, path) {
            ("GET", "/health") => (200, r#"{"ok":true,"remote_bridge":true}"#.into(), check_origin(true).1),
            ("OPTIONS", "/api/pair") => match check_origin(false) { (true, c) => (204, String::new(), c), _ => (403, r#"{"error":"forbidden origin"}"#.into(), None) },
            ("POST", "/api/pair") => {
                let (ok, cors) = check_origin(false);
                if !ok { return (403, r#"{"error":"forbidden origin"}"#.into(), None); }
                let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
                if v["kind"].as_str() != Some("browser") { return (403, r#"{"error":"only browser pairing is allowed"}"#.into(), cors); }
                let Some(c) = node.filter(|c| is_remote(&c.server) && !c.token.trim().is_empty()) else { return (503, r#"{"error":"no remote node configured"}"#.into(), cors); };
                let (srv, name) = (c.server.trim().trim_end_matches('/'), v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Safari"));
                let r = ureq::post(&format!("{srv}/api/pair")).timeout(Duration::from_secs(10)).set("authorization", &format!("Bearer {}", c.token))
                    .set("content-type", "application/json").send_string(&serde_json::json!({"kind":"browser","name":name,"code":""}).to_string());
                match r {
                    Ok(resp) => match resp.into_string().ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|j| j["token"].as_str().filter(|t| !t.is_empty()).map(String::from)) {
                        Some(tok) => (200, serde_json::json!({"token":tok,"server":srv}).to_string(), cors),
                        None => (502, r#"{"error":"upstream returned no token"}"#.into(), cors),
                    },
                    Err(ureq::Error::Status(code, _)) => (code, serde_json::json!({"error":format!("upstream answered {code}")}).to_string(), cors),
                    Err(_) => (502, r#"{"error":"failed to reach remote server"}"#.into(), cors),
                }
            }
            _ => (404, r#"{"error":"not found"}"#.into(), None),
        }
    }
    fn handle_conn(mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5))); let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let (mut buf, mut tmp) = (Vec::new(), [0u8; 2048]);
        let head_end = loop {
            let Ok(n) = stream.read(&mut tmp) else { return }; if n == 0 { return; }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i; } if buf.len() > 16 * 1024 { return; }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let mut lines = head.lines(); let mut rp = lines.next().unwrap_or("").split_whitespace();
        let (method, path) = (rp.next().unwrap_or(""), rp.next().unwrap_or("").split('?').next().unwrap_or(""));
        let (mut clen, mut host, mut origin) = (0usize, String::new(), None::<String>);
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() { "content-length" => clen = v.trim().parse().unwrap_or(0).min(16 * 1024), "host" => host = v.trim().into(), "origin" => origin = Some(v.trim().into()), _ => {} }
            }
        }
        let body_start = head_end + 4;
        while buf.len() < body_start + clen { let Ok(n) = stream.read(&mut tmp) else { return }; if n == 0 { break; } buf.extend_from_slice(&tmp[..n]); }
        let (status, resp_body, cors) = respond(method, path, &host, origin.as_deref(), &buf[body_start..buf.len().min(body_start + clen)], remote_node());
        let reason = match status { 200 => "OK", 204 => "No Content", 403 => "Forbidden", 404 => "Not Found", 502 => "Bad Gateway", 503 => "Service Unavailable", _ => "Error" };
        let mut out = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
        if let Some(o) = cors { out.push_str(&format!("Access-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, authorization\r\nVary: Origin\r\n")); }
        if status != 204 { out.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", resp_body.len())); }
        out.push_str("\r\n"); let _ = stream.write_all(out.as_bytes());
        if status != 204 { let _ = stream.write_all(resp_body.as_bytes()); }
    }
}

#[cfg(test)]
mod instance_tests {
    use std::path::Path;

    #[test]
    fn self_install_only_runs_for_download_and_dmg_sources() {
        let home = "/Users/you";
        for p in ["/Volumes/Install Hive/Hive.app", "/private/var/folders/xx/AppTranslocation/ABC/d/Hive.app", "/Users/you/Downloads/Hive.app", "/Users/you/Desktop/Hive.app"] { assert!(super::should_self_install(Path::new(p), home)); }
        for p in ["/Applications/Hive.app", "/Users/you/Applications/Hive.app", "/tmp/Hive-backup.app", "/Users/you/hive/target/Hive.app"] { assert!(!super::should_self_install(Path::new(p), home)); }
    }

    #[cfg(unix)]
    #[test]
    fn daemon_guard_replaces_stale_holder() {
        let path = std::env::temp_dir().join(format!("hive-daemon-lock-test-{}.lock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut child = std::process::Command::new("python3").args(["-c", "import fcntl, os, sys, time\nf = open(sys.argv[1], 'w+')\nfcntl.flock(f, fcntl.LOCK_EX)\nf.write(f'{os.getpid()}\\n')\nf.flush()\ntime.sleep(30)\n", &path.to_string_lossy()]).spawn().expect("spawn holder");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < end && std::fs::read_to_string(&path).ok().and_then(|s| s.trim().parse::<u32>().ok()) != Some(child.id()) { std::thread::sleep(std::time::Duration::from_millis(20)); }
        let lock = super::daemon_guard::acquire(&path).expect("acquire lock by terminating stale holder");
        assert!(!child.wait().expect("wait stale holder").success(), "stale holder must be terminated");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), std::process::id().to_string());
        drop(lock);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn local_start_backs_up_and_restores_remote_vm_conf() {
        let dir = std::env::temp_dir().join(format!("hive-vm-backup-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (node, bak) = (dir.join("node.json"), dir.join("node-vm-backup.json"));
        std::fs::write(&node, r#"{"server":"https://hive-edge.example.workers.dev","token":"tok-vm","id":"mac-1"}"#).unwrap();
        super::local::backup_remote_conf(&node, &bak);
        assert!(bak.exists(), "remote VM config must be backed up before switching local");
        std::fs::write(&node, r#"{"server":"http://127.0.0.1:8790","token":"tok-loc","id":"mac-1"}"#).unwrap();
        super::local::backup_remote_conf(&node, &bak);
        let restored = super::local::restore_remote_conf(&node, &bak).expect("restore VM conf");
        assert_eq!((restored.server.as_str(), restored.token.as_str(), bak.exists()), ("https://hive-edge.example.workers.dev", "tok-vm", false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wait_for_inbox_dirty_wakes_immediately_on_timestamp_bump() {
        let path = std::env::temp_dir().join(format!("hive-wait-inbox-test-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"sess-a":1000,"sess-b":1000}"#).unwrap();
        let p2 = path.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            std::fs::write(&p2, r#"{"sess-a":1000,"sess-b":1005}"#).unwrap();
        });
        assert_eq!(super::wait_for_inbox_dirty_any(&path, &["sess-a".into(), "sess-b".into()], 3), Some(("sess-b".into(), 1005)));
        t.join().unwrap();
        let mut hb_calls = 0usize;
        let conflict = super::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || { hb_calls += 1; super::WaitHeartbeat::Conflict });
        assert_eq!((conflict, hb_calls), (super::WaitOutcome::Conflict, 1));
        let msgs = super::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || super::WaitHeartbeat::Messages);
        assert_eq!(msgs, super::WaitOutcome::Messages);
        // Primary Desktop (`primary == true`) MUST exit immediately when ownership_transferred or active_coordinator=="hive:worker".
        assert_eq!(super::classify_inbox_poll(&serde_json::json!({"ownership_transferred":true,"coordinator_conflict":true,"active_coordinator":"hive:worker","messages":[]}), true), super::WaitHeartbeat::Transferred);
        assert_eq!(super::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"hive:worker","messages":[]}), true), super::WaitHeartbeat::Transferred);
        assert_eq!(super::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"desk-1","messages":[]}), true), super::WaitHeartbeat::Continue);
        assert_eq!(super::classify_inbox_poll(&serde_json::json!({"coordinator_conflict":true,"active_coordinator":"desk-1","messages":[]}), false), super::WaitHeartbeat::Conflict);
        let tx = super::wait_for_inbox_dirty_with_heartbeat(&path, &["sess-a".into()], 3, 1, || super::WaitHeartbeat::Transferred);
        assert_eq!(tx, super::WaitOutcome::Transferred);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn browser_bridge_guards_origins_kind_and_proxies_pair() {
        use std::io::{Read, Write};
        assert!(!super::browser_bridge::is_remote("http://127.0.0.1:8790") && !super::browser_bridge::is_remote("http://localhost:8790/"));
        assert!(super::browser_bridge::is_remote("https://cloud.example") && super::browser_bridge::is_remote("http://127.0.0.1:9999"));
        let respond = super::browser_bridge::respond;
        assert_eq!(respond("GET", "/health", "evil.example", None, b"", None).0, 403);
        assert_eq!(respond("GET", "/health", "127.0.0.1:9999", None, b"", None).0, 403);
        let (hs, hb, hc) = respond("GET", "/health", "127.0.0.1:8790", Some("safari-web-extension://abc"), b"", None);
        assert_eq!((hs, serde_json::from_str::<serde_json::Value>(&hb).unwrap(), hc.as_deref()), (200, serde_json::json!({"ok":true,"remote_bridge":true}), Some("safari-web-extension://abc")));
        assert_eq!(respond("GET", "/health", "localhost:8790", Some("https://evil.example"), b"", None).2, None);
        for o in ["safari-web-extension://abc", "chrome-extension://xyz", "moz-extension://123"] {
            assert_eq!((respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some(o), b"", None).0, respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some(o), b"", None).2.as_deref()), (204, Some(o)));
        }
        assert_eq!(respond("OPTIONS", "/api/pair", "127.0.0.1:8790", None, b"", None).0, 204);
        assert_eq!(respond("OPTIONS", "/api/pair", "127.0.0.1:8790", Some("https://evil.example"), b"", None).0, 403);
        assert_eq!(respond("POST", "/api/pair", "127.0.0.1:8790", Some("https://evil.example"), br#"{"kind":"browser"}"#, None).0, 403);
        assert_eq!(respond("POST", "/api/pair", "127.0.0.1:8790", Some("safari-web-extension://abc"), br#"{"kind":"mac","name":"Mac"}"#, None).0, 403);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 2048];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 { break; }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                    let cl = hdr.lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                    if raw.len() >= pos + 4 + cl { break; }
                }
            }
            let req = String::from_utf8_lossy(&raw).into_owned();
            let body = r#"{"token":"minted-browser-tok"}"#;
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            req
        });
        let node = Some(hive_protocol::Conf { server: addr.clone(), token: "vm-node-tok".into(), id: "mac-1".into() });
        let (st, rb, rc) = respond("POST", "/api/pair", "localhost:8790", Some("chrome-extension://xyz"), br#"{"kind":"browser","name":"Chrome"}"#, node);
        assert_eq!((st, rc.as_deref()), (200, Some("chrome-extension://xyz")));
        let rv: serde_json::Value = serde_json::from_str(&rb).unwrap();
        assert_eq!((rv["token"].as_str(), rv["server"].as_str()), (Some("minted-browser-tok"), Some(addr.as_str())));
        let got = srv.join().unwrap();
        assert!(got.to_ascii_lowercase().contains("authorization: bearer vm-node-tok") && got.contains(r#""kind":"browser""#) && got.contains(r#""name":"Chrome""#) && got.contains(r#""code":"""#), "mock saw: {got}");
    }

    #[cfg(target_os = "macos")] #[test] fn serve_vitals_probe_reports_mac_host_metrics() {
        let v = crate::os::collect_mac_vitals(); assert!(v["disk_total_gb"].as_f64().unwrap_or(0.0) > 0.0 && v["cpu_cores"].as_u64().unwrap_or(0) >= 1);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WaitHeartbeat { Continue, Messages, Conflict, Transferred }
#[derive(Debug, PartialEq, Eq)]
enum WaitOutcome { Dirty(String, i64), Messages, Conflict, Transferred, Timeout }
fn classify_inbox_poll(v: &serde_json::Value, primary: bool) -> WaitHeartbeat {
    if harness::hook_state::inbox_ownership_transferred(v) {
        WaitHeartbeat::Transferred
    } else if !primary && v["coordinator_conflict"] == true {
        WaitHeartbeat::Conflict
    } else if v["messages"].as_array().is_some_and(|m| !m.is_empty()) {
        WaitHeartbeat::Messages
    } else {
        WaitHeartbeat::Continue
    }
}
struct PidFileGuard(Vec<std::path::PathBuf>);
impl Drop for PidFileGuard { fn drop(&mut self) { for p in &self.0 { let _ = std::fs::remove_file(p); } } }
fn write_wait_inbox_pids(sids: &[String]) -> PidFileGuard {
    let Some(dir) = hive_protocol::conf_path("inbox-dirty").parent().map(std::path::Path::to_path_buf) else { return PidFileGuard(Vec::new()); };
    let _ = std::fs::create_dir_all(&dir);
    let pid = std::process::id().to_string();
    PidFileGuard(sids.iter().filter_map(|s| {
        let safe: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
        (!safe.is_empty()).then(|| dir.join(format!("wait-inbox-{safe}.pid"))).filter(|p| std::fs::write(p, &pid).is_ok())
    }).collect())
}
fn read_inbox_dirty_ts(path: &std::path::Path, sid: &str) -> i64 {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v.get(sid).and_then(|x| x.as_i64())).unwrap_or(0)
}
#[cfg(test)]
fn wait_for_inbox_dirty_any(path: &std::path::Path, sids: &[String], timeout_secs: u64) -> Option<(String, i64)> {
    match wait_for_inbox_dirty_with_heartbeat(path, sids, timeout_secs, 45, || WaitHeartbeat::Continue) {
        WaitOutcome::Dirty(sid, ts) => Some((sid, ts)),
        _ => None,
    }
}
fn wait_for_inbox_dirty_with_heartbeat(path: &std::path::Path, sids: &[String], timeout_secs: u64, hb_secs: u64, mut on_hb: impl FnMut() -> WaitHeartbeat) -> WaitOutcome {
    let bases: Vec<(String, i64)> = sids.iter().map(|s| (s.clone(), read_inbox_dirty_ts(path, s))).collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    let hb_every = std::time::Duration::from_secs(hb_secs.max(1));
    let mut next_hb = std::time::Instant::now();
    while std::time::Instant::now() < deadline {
        for (sid, base) in &bases { let cur = read_inbox_dirty_ts(path, sid); if cur > *base { return WaitOutcome::Dirty(sid.clone(), cur); } }
        if std::time::Instant::now() >= next_hb {
            match on_hb() {
                WaitHeartbeat::Conflict => return WaitOutcome::Conflict,
                WaitHeartbeat::Transferred => return WaitOutcome::Transferred,
                WaitHeartbeat::Messages => return WaitOutcome::Messages,
                WaitHeartbeat::Continue => {}
            }
            next_hb = std::time::Instant::now() + hb_every;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    WaitOutcome::Timeout
}
