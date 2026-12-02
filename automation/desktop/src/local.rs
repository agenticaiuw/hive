//! The Hive Server on this computer itself, when this computer is the owner's Hive. The app reaches it directly at its local
//! address, with no Tailscale: the server takes in requests made on its own computer at its own address (server/src/api.rs,
//! `owners`). The first time, with no Hive Server here, the app sets this computer up as one: Hive Server's own setup
//! (hive-server ui), shown in the browser, which can send the owner on to join a Hive Server they already have elsewhere.
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Where a Hive Server listens on its own computer (server/src/main.rs, HIVE_ADDR's default).
pub const SERVER: &str = "http://127.0.0.1:8790";

/// Whether a saved server address is the Hive Server on this computer.
pub fn is(server: &str) -> bool { server.trim_end_matches('/') == SERVER }

/// Whether a Hive Server answers here.
pub fn up() -> bool {
    ureq::get(&format!("{SERVER}/health")).timeout(Duration::from_secs(2)).call().ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok()).is_some_and(|v| v["ok"] == true)
}

/// Whether this computer still has a background Hive Server service installed (false once retired/moved elsewhere).
pub fn service_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        return std::path::PathBuf::from(home).join("Library/LaunchAgents/app.hive.server.plist").exists();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        return Command::new("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Hive server"])
            .creation_flags(0x0800_0000)
            .output().is_ok_and(|o| o.status.success());
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    { false }
}

/// Joins the Hive Server here as one of its devices, and returns this device's token.
pub fn pair(kind: &str, name: &str) -> Result<String, String> {
    let r = ureq::post(&format!("{SERVER}/api/pair/tailnet")).timeout(Duration::from_secs(10)).set("content-type", "application/json")
        .send_string(&serde_json::json!({ "kind": kind, "name": name }).to_string());
    let body = match r { Ok(r) => r.into_string().unwrap_or_default(), Err(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default(), Err(e) => return Err(e.to_string()) };
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    v["token"].as_str().map(String::from).ok_or_else(|| v["error"].as_str().unwrap_or("the Hive Server here didn't take this computer in").to_string())
}

/// What setup ended with.
#[derive(Debug, PartialEq)]
pub enum Setup { Here, Elsewhere }

/// The exit code hive-server's setup window ends with when the owner chose a Hive Server they already have elsewhere.
pub const ELSEWHERE: i32 = 3;

/// Sets this computer up as the owner's Hive Server: hive-server's setup page, opened with `open`. Returns once the server
/// here answers (setup carries on in its page, which the owner closes when it's done), or when the owner chose to join a Hive
/// Server they already have.
pub fn setup(open: &dyn Fn(&str)) -> Result<Setup, String> {
    let exe = program()?;
    let mut c = Command::new(&exe);
    // Only the app's setup offers "I already have a Hive Server": opened by itself, Hive Server is always the server.
    c.arg("ui").env("HIVE_JOINABLE", "1").env_remove("HIVE_REPO").env_remove("HIVE_STATE").env_remove("HIVE_ADDR")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    let mut child = c.spawn().map_err(|e| format!("Couldn't start Hive Server's setup: {e}"))?;
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut url).ok();
    if url.trim().is_empty() { return Err("Hive Server's setup stopped before it opened.".into()) }
    open(url.trim());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3 * 3600) {
        if up() { return Ok(Setup::Here) }
        if let Ok(Some(st)) = child.try_wait() {
            if st.code() == Some(ELSEWHERE) { return Ok(Setup::Elsewhere) }
            // Closed after setup: the server may take a moment to start.
            for _ in 0..20 { if up() { return Ok(Setup::Here) } std::thread::sleep(Duration::from_millis(500)); }
            return Err("Hive Server's setup was closed before it finished. Open Hive again to carry on.".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    child.kill().ok();
    Err("Hive Server's setup didn't finish. Open Hive again to carry on.".into())
}

/// hive-server: beside this program inside Hive.app, else Hive's release build for this computer.
fn program() -> Result<std::path::PathBuf, String> {
    let name = if cfg!(windows) { "hive-server.exe" } else { "hive-server" };
    if let Some(beside) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).filter(|p| p.exists()) {
        return Ok(beside)
    }
    let asset = if cfg!(windows) { "hive-server-windows.exe" } else { "hive-server-macos" };
    crate::tailnet::fetch(asset, "hive-server").map_err(|e| format!("Couldn't download Hive Server: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn knows_the_server_on_this_computer() {
        assert!(is("http://127.0.0.1:8790"));
        assert!(is("http://127.0.0.1:8790/"));
        assert!(!is("http://127.0.0.1:8791"));
        assert!(!is("http://hive.tail1234.ts.net"));
    }
}
