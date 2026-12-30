//! hive-server CLI entry: first-run setup (terminal/window), backup/restore, cred, and server daemon.
#![cfg_attr(windows, windows_subsystem = "windows")]
use std::path::{Path, PathBuf};
use std::process::Command;

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.into())
}

fn state() -> PathBuf {
    match std::env::var("HIVE_STATE") {
        Ok(s) => s.into(),
        Err(_) if cfg!(target_os = "linux") => "/var/lib/hive".into(),
        Err(_) => hive_protocol::conf_path("server").with_extension(""),
    }
}

#[cfg(windows)]
extern "system" {
    fn AttachConsole(process: u32) -> i32;
}

fn main() {
    #[cfg(windows)]
    unsafe {
        AttachConsole(u32::MAX);
    }
    let (args, state) = (std::env::args().skip(1).collect::<Vec<_>>(), state());
    let say = |t: &str| eprintln!("{t}");
    let die = |m: String| -> ! {
        eprintln!("{m}");
        std::process::exit(1)
    };
    match args.first().map(String::as_str) {
        Some("--version") => return println!("{}", hive_protocol::VERSION),
        Some("cred") => {
            if let Err(e) = hive_server::cred::main(&args[1..]) {
                die(format!("hive-cred: {e}"));
            }
            return;
        }
        Some("export") => {
            let Some(d) = args.get(1) else {
                die("usage: hive-server export <file.db>".into());
            };
            if let Err(e) = hive_server::migrate::export_file(&state, Path::new(d)) {
                die(format!("export failed: {e}"));
            }
            return println!("Saved Hive backup to {d}");
        }
        Some("import") => {
            let Some(s) = args.get(1) else {
                die("usage: hive-server import <file.db>".into());
            };
            if let Err(e) = hive_server::migrate::import_file(&state, Path::new(s)) {
                die(format!("import failed: {e}"));
            }
            return println!("Restored Hive backup. Restart Hive Server if running.");
        }
        Some("join") => {
            let Some(ticket) = args.get(1) else {
                die("usage: hive-server join <https://...#code> [name]".into());
            };
            let name = args.get(2).cloned().unwrap_or_else(|| "cloud-vm".into());
            if let Err(e) = join_worker(&state, ticket, &name) {
                die(format!("join failed: {e}"));
            }
            return say("Hive VM worker configured and pairing via HTTPS.");
        }
        Some("worker") => {
            if let Err(e) = run_worker(&state) {
                die(format!("worker failed: {e}"));
            }
            return;
        }
        Some("ui") => {
            if let hive_server::setup::Closed::Elsewhere(ticket) = hive_server::setup::window(&state, &INSTALL, &|u| {
                use std::io::Write;
                println!("{u}");
                std::io::stdout().flush().ok();
            }) {
                use std::io::Write;
                println!("TICKET {ticket}");
                std::io::stdout().flush().ok();
                std::process::exit(3);
            }
            return;
        }
        None if std::env::var_os("HIVE_REPO").is_none() => {
            if !std::io::IsTerminal::is_terminal(&std::io::stderr()) && !cfg!(target_os = "linux") {
                hive_server::setup::window(&state, &INSTALL, &open_window);
                return;
            }
            eprint!("\x1b[2J\x1b[3J\x1b[H");
            say("Hive Server is setting up this computer as your server…\n");
            match hive_server::setup::run(&state, &hive_server::setup::Terminal::new(), &INSTALL) {
                Ok(link) => say(&format!("\nHive Server is running.\nDashboard: {link}")),
                Err(e) => die(if cfg!(target_os = "linux") && e.starts_with("Couldn't make") {
                    format!("\n{e}. Run as root: sudo ./hive-server")
                } else {
                    format!("\n{e}")
                }),
            }
            return;
        }
        _ => {}
    }
    let repo = std::env::var("HIVE_REPO").ok().map(PathBuf::from);
    let addr = env("HIVE_ADDR", "127.0.0.1:8790");
    match hive_server::start(
        hive_server::Config { state: state.clone(), addr: addr.clone(), repo },
        &say,
    ) {
        Ok(hive) => {
            eprintln!("Hive Server listening on http://{addr}");
            hive.join().ok();
        }
        Err(e) => eprintln!("{e}"),
    }
    std::process::exit(1);
}

static INSTALL: fn(&Path) -> Result<(), String> = install;

fn open_window(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let e = Command::new("cmd")
            .args(["/c", "start", "", "msedge", &format!("--app={url}"), "--window-size=560,720"])
            .creation_flags(0x0800_0000)
            .status();
        if !e.is_ok_and(|s| s.success()) {
            Command::new("cmd").args(["/c", "start", "", url]).creation_flags(0x0800_0000).status().ok();
        }
    }
    #[cfg(not(windows))]
    {
        Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(url).status().ok();
    }
}

fn install(state: &Path) -> Result<(), String> {
    let exe = state.join("bin").join(if cfg!(windows) { "hive-server.exe" } else { "hive-server" });
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != exe {
        std::fs::remove_file(&exe).ok();
        std::fs::copy(&me, &exe).map_err(|e| format!("Couldn't copy hive-server: {e}"))?;
    }
    let ok = |c: &str, a: &[&str]| Command::new(c).args(a).output().is_ok_and(|o| o.status.success());
    #[cfg(target_os = "linux")]
    {
        let dir = state.to_string_lossy();
        if !ok("id", &["-u", "hive"])
            && !ok("useradd", &["--system", "--home-dir", &dir, "--shell", "/usr/sbin/nologin", "hive"])
        {
            return Err("Run as root: sudo ./hive-server".into());
        }
        if !(ok("chown", &["-R", "hive:hive", &dir]) && ok("chmod", &["700", &dir])) {
            return Err(format!("Couldn't chown {dir}"));
        }
        std::fs::write("/etc/systemd/system/hive-server.service", format!("[Unit]\nDescription=Hive's server\nAfter=network-online.target\n\n[Service]\nUser=hive\nEnvironment=HIVE_STATE={dir} HOME={dir}\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nExecStart={} run\nRestart=always\nRestartSec=3\nNoNewPrivileges=yes\nProtectHome=yes\nPrivateTmp=yes\n\n[Install]\nWantedBy=multi-user.target\n", exe.display())).map_err(|e| format!("Run as root: {e}"))?;
        if !(ok("systemctl", &["daemon-reload"])
            && ok("systemctl", &["enable", "hive-server"])
            && ok("systemctl", &["restart", "hive-server"]))
        {
            return Err("systemd couldn't start Hive".into());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from(env("HOME", "")).join("Library/LaunchAgents/app.hive.server.plist");
        std::fs::create_dir_all(p.parent().unwrap()).ok();
        std::fs::write(&p, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>app.hive.server</string><key>ProgramArguments</key><array><string>/usr/bin/caffeinate</string><string>-i</string><string>{}</string><string>run</string></array><key>EnvironmentVariables</key><dict><key>HIVE_STATE</key><string>{}</string></dict><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n", exe.display(), state.display())).map_err(|e| e.to_string())?;
        let ps = p.to_string_lossy();
        ok("launchctl", &["unload", &ps]);
        if !ok("launchctl", &["load", "-w", &ps]) {
            return Err("launchd couldn't start Hive".into());
        }
    }
    #[cfg(windows)]
    {
        ok(
            "reg",
            &[
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "Hive server",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\" run", exe.display()),
                "/f",
            ],
        );
        Command::new(&exe)
            .arg("run")
            .env("HIVE_STATE", state)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn worker_conf_path(state: &Path) -> PathBuf { state.join("worker.json") }

fn parse_join_url(raw: &str) -> Option<(String, String)> {
    let s = raw.trim();
    if !(s.starts_with("https://") || s.starts_with("http://")) { return None; }
    let (before_hash, hash) = s.split_once('#').map_or((s, ""), |(l, r)| (l, r));
    let (base, qs) = before_hash.split_once('?').map_or((before_hash, ""), |(l, r)| (l, r));
    let base = base.trim_end_matches('/');
    if hive_protocol::p2p::parse_edge_url(base).is_err() { return None; }
    let mut code = hash.trim().strip_prefix("code=").unwrap_or(hash.trim()).to_string();
    if code.is_empty() {
        for kv in qs.split('&') {
            if let Some(c) = kv.strip_prefix("code=") { code = c.trim().to_string(); break; }
        }
    }
    Some((base.to_string(), code))
}

fn save_join_ticket(state: &Path, ticket: &str, name: &str) -> Result<serde_json::Value, String> {
    let (base, code) = parse_join_url(ticket).ok_or("Invalid Hive pairing link (expected https://...#<code>).")?;
    if code.len() < 12 { return Err("Pairing link is missing its pairing code (#<code>).".into()); }
    let name = if name.trim().is_empty() { "cloud-vm" } else { name.trim() };
    let v = serde_json::json!({ "ticket": ticket.trim(), "server": base, "name": name, "id": hive_protocol::stable_id("vm") });
    hive_protocol::write_private_atomic(&worker_conf_path(state), v.to_string().as_bytes()).map_err(|e| e.to_string())?;
    Ok(v)
}

fn exchange_worker_pair(base: &str, state: &Path, ticket: &str, name: &str, id: &str) -> Result<String, String> {
    let (parsed_base, code) = parse_join_url(ticket).ok_or("Invalid pairing link.")?;
    if code.is_empty() { return Err("Pairing link missing code.".into()); }
    let target = if base.is_empty() { parsed_base.as_str() } else { base.trim_end_matches('/') };
    let r = ureq::post(&format!("{target}/api/pair"))
        .timeout(std::time::Duration::from_secs(15))
        .set("content-type", "application/json")
        .send_string(&serde_json::json!({ "code": code, "kind": "vm", "name": name }).to_string());
    let body = match r {
        Ok(res) => res.into_string().unwrap_or_default(),
        Err(ureq::Error::Status(_, res)) => res.into_string().unwrap_or_default(),
        Err(e) => return Err(e.to_string()),
    };
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let tok = v["token"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| v["error"].as_str().unwrap_or("pair failed").to_string())?.to_string();
    let saved = serde_json::json!({ "server": target, "token": tok, "name": name, "id": id });
    hive_protocol::write_private_atomic(&worker_conf_path(state), saved.to_string().as_bytes()).map_err(|e| e.to_string())?;
    Ok(tok)
}

fn join_worker(state: &Path, ticket: &str, name: &str) -> Result<(), String> {
    let v = save_join_ticket(state, ticket, name)?;
    let (base, id) = (v["server"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or("vm-1"));
    let _ = exchange_worker_pair(base, state, ticket, name, id);
    #[cfg(target_os = "linux")]
    {
        let exe = state.join("bin/hive-server");
        if let Some(p) = exe.parent() { std::fs::create_dir_all(p).ok(); }
        if let Ok(me) = std::env::current_exe() { if me != exe { let _ = std::fs::copy(&me, &exe); } }
        let dir = state.to_string_lossy();
        std::fs::write("/etc/systemd/system/hive-vm.service", format!("[Unit]\nDescription=Hive Cloud VM Worker\nAfter=network-online.target\n[Service]\nEnvironment=HIVE_STATE={dir} HOME=/root\nExecStart={} worker\nRestart=always\nRestartSec=5\n[Install]\nWantedBy=multi-user.target\n", exe.display())).map_err(|e| format!("Run as root: {e}"))?;
        let ok = |a: &[&str]| Command::new("systemctl").args(a).status().is_ok_and(|s| s.success());
        if !(ok(&["daemon-reload"]) && ok(&["enable", "hive-vm"]) && ok(&["restart", "hive-vm"])) {
            return Err("systemd couldn't start hive-vm".into());
        }
    }
    Ok(())
}

fn run_worker(state: &Path) -> Result<(), String> {
    let raw = std::fs::read(worker_conf_path(state)).map_err(|_| "Not paired yet. Run: hive-server join <https://...#code>".to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let (base, name, id) = (v["server"].as_str().unwrap_or("").trim_end_matches('/').to_string(), v["name"].as_str().unwrap_or("cloud-vm").to_string(), v["id"].as_str().unwrap_or("vm-1").to_string());
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err("Worker server URL must start with https:// or http://.".into());
    }
    let token = if let Some(t) = v["token"].as_str().filter(|s| !s.is_empty()) {
        t.to_string()
    } else {
        let ticket = v["ticket"].as_str().ok_or("Missing pairing link or token.")?;
        loop {
            match exchange_worker_pair(&base, state, ticket, &name, &id) {
                Ok(t) => break t,
                Err(e) => { eprintln!("Waiting to pair with Hive Server ({e})…"); std::thread::sleep(std::time::Duration::from_secs(10)); }
            }
        }
    };
    let tools = vec![
        hive_protocol::tool("shell", "Run a shell command on this cloud VM.", serde_json::json!({"command":hive_protocol::s("Command"),"timeout":hive_protocol::n("Seconds, default 120")}), &["command"]),
        hive_protocol::tool("get_file", "Read a file from this cloud VM.", serde_json::json!({"path":hive_protocol::s("Path")}), &["path"]),
        hive_protocol::tool("put_file", "Write a base64-encoded file to this cloud VM.", serde_json::json!({"path":hive_protocol::s("Path"),"data":hive_protocol::s("Base64 bytes")}), &["path", "data"]),
        hive_protocol::tool("sync_repo", "Apply a packed git workspace snapshot onto this cloud VM.", serde_json::json!({"path":hive_protocol::s("Target directory"),"snapshot":{"type":"object"}}), &["path", "snapshot"]),
    ];
    let package = if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") { "hive-server-linux-aarch64" } else { "hive-server-linux-x86_64" }
    } else { "" };
    hive_protocol::run(hive_protocol::Conf { server: base, token, id }, hive_protocol::Node { kind: "vm", name, notes: "Cloud VM worker connected via HTTPS.".into(), tools, package }, handle_vm_tool)
}

fn handle_vm_tool(tool: &str, a: &serde_json::Value) -> Result<serde_json::Value, String> {
    let st = |k: &str| a[k].as_str().unwrap_or("");
    match tool {
        "shell" => {
            let c = if cfg!(windows) { let mut p = Command::new("cmd"); p.args(["/C", st("command")]); p } else { let mut p = Command::new("sh"); p.args(["-lc", st("command")]); p };
            let (ok, out, err) = hive_protocol::run_timed_cmd(c, a["timeout"].as_u64().unwrap_or(120).clamp(1, 1800))?;
            let text = format!("{out}{err}");
            let tail: String = text.chars().rev().take(20000).collect::<String>().chars().rev().collect();
            Ok(serde_json::json!({ "text": format!("exit {}\n{tail}", if ok { 0 } else { 1 }) }))
        }
        "get_file" => {
            let data = std::fs::read(st("path")).map_err(|e| format!("read {}: {e}", st("path")))?;
            Ok(serde_json::json!({ "data": hive_protocol::b64::encode(&data), "name": Path::new(st("path")).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into()) }))
        }
        "put_file" => {
            let data = hive_protocol::b64::decode(st("data")).ok_or("invalid base64")?;
            if let Some(p) = Path::new(st("path")).parent() { std::fs::create_dir_all(p).ok(); }
            std::fs::write(st("path"), &data).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "text": format!("Wrote {} bytes.", data.len()) }))
        }
        "sync_repo" => hive_protocol::sync::apply(Path::new(st("path")), &a["snapshot"]),
        _ => Err(format!("unknown vm tool {tool}")),
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    #[test]
    fn join_validates_exchanges_ticket_and_handles_vm_tools() {
        let dir = std::env::temp_dir().join(format!("hive-vm-join-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        assert!(save_join_ticket(&dir, "bad", "vm").is_err());
        let edge_url = "https://hive-edge.example.workers.dev";
        let tkt = format!("{edge_url}#secretcode1234");
        assert!(save_join_ticket(&dir, edge_url, "vm").is_err());
        let saved = save_join_ticket(&dir, &tkt, "oracle-vm").unwrap();
        assert_eq!(saved["server"], edge_url);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || hive_server::http::serve_listener(l, std::sync::Arc::new(|_| hive_server::http::Res::json(&serde_json::json!({"token":"tok-vm-ok"})))));
        let tok = exchange_worker_pair(&format!("http://{addr}"), &dir, &tkt, "oracle-vm", "vm-1").unwrap();
        assert_eq!(tok, "tok-vm-ok");
        let after: serde_json::Value = serde_json::from_slice(&std::fs::read(worker_conf_path(&dir)).unwrap()).unwrap();
        assert_eq!((after["token"].as_str(), after.get("ticket")), (Some("tok-vm-ok"), None));
        let f = dir.join("hello.txt");
        handle_vm_tool("put_file", &serde_json::json!({"path": f, "data": hive_protocol::b64::encode(b"hi vm")})).unwrap();
        assert_eq!(handle_vm_tool("get_file", &serde_json::json!({"path": f})).unwrap()["data"], hive_protocol::b64::encode(b"hi vm"));
        assert!(handle_vm_tool("shell", &serde_json::json!({"command": "echo hive-ok"})).unwrap()["text"].as_str().unwrap().contains("hive-ok"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
