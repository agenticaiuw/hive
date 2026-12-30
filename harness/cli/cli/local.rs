//! Local Hive Server (127.0.0.1:8790) health checks, pairing, headless launch, and Cloud VM backup/restore.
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
    { std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/LaunchAgents/app.hive.server.plist").exists() }
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Hive server"]).creation_flags(0x0800_0000).output().is_ok_and(|o| o.status.success()) }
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
    if let Ok(raw) = std::fs::read(node_path) {
        if parse_conf(&raw).is_some_and(|c| !c.server.is_empty() && !is(&c.server)) {
            let _ = hive_protocol::write_private_atomic(backup_path, &raw);
        }
    }
}

pub fn restore_remote_conf(node_path: &std::path::Path, backup_path: &std::path::Path) -> Result<hive_protocol::Conf, String> {
    let raw = std::fs::read(backup_path).map_err(|_| "No saved Cloud VM connection found.".to_string())?;
    let conf = parse_conf(&raw).filter(|c| !c.server.is_empty() && !is(&c.server)).ok_or_else(|| "Saved backup is not a remote Cloud VM.".to_string())?;
    hive_protocol::write_private_atomic(node_path, &raw).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(backup_path);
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
    crate::p2p::fetch(if cfg!(windows) { "hive-server-windows.exe" } else { "hive-server-macos" }, "hive-server")
        .map_err(|e| format!("Couldn't download Hive Server: {e}"))
}
