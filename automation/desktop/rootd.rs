//! Privileged macOS/Unix root LaunchDaemon (`app.hive.rootd`) and local authenticated Unix socket client.
//! Runs optionally under Tier 2 Autopilot to execute allowlisted privileged ops without SecurityAgent dead-ends.
use serde_json::{json, Value};
use std::path::Path;

pub const SOCKET_PATH: &str = "/var/run/hive-rootd.sock";
pub const LAUNCH_DAEMON_LABEL: &str = "app.hive.rootd";

pub fn is_allowed_write_path(path: &str) -> bool {
    let p = path.trim();
    if p.is_empty() || p.contains('\0') || p.contains("..") || p.starts_with("/System") {
        return false;
    }
    [
        "/Library/LaunchDaemons/app.hive.",
        "/Library/Preferences/app.hive.",
        "/etc/hive/",
        "/opt/hive/",
        "/usr/local/etc/hive/",
    ]
    .iter()
    .any(|prefix| p.starts_with(prefix))
}

pub fn is_allowed_read_path(path: &str) -> bool {
    let p = path.trim();
    if p.is_empty() || p.contains('\0') || p.contains("..") || p.starts_with("/System") {
        return false;
    }
    ["/etc/", "/Library/", "/var/log/", "/opt/", "/usr/local/"].iter().any(|prefix| p.starts_with(prefix))
}

pub fn is_allowed_pkg_path(path: &str) -> bool {
    let p = path.trim();
    !p.is_empty() && !p.contains('\0') && !p.contains("..") && p.ends_with(".pkg") && Path::new(p).is_file()
}

pub fn launchdaemon_plist(bin_path: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         <key>Label</key><string>{LAUNCH_DAEMON_LABEL}</string>\n\
         <key>ProgramArguments</key><array><string>{bin_path}</string><string>rootd</string></array>\n\
         <key>RunAtLoad</key><true/>\n\
         <key>KeepAlive</key><true/>\n\
         <key>StandardOutPath</key><string>/var/log/hive-rootd.log</string>\n\
         <key>StandardErrorPath</key><string>/var/log/hive-rootd.log</string>\n\
         </dict></plist>\n"
    )
}

pub fn available() -> bool {
    Path::new(SOCKET_PATH).exists()
}

pub fn handle_request(req: &Value) -> Value {
    let op = req["op"].as_str().unwrap_or("");
    match op {
        "health" => json!({
            "ok": true,
            "label": LAUNCH_DAEMON_LABEL,
            "pid": std::process::id(),
            "socket": SOCKET_PATH,
        }),
        "read_system_file" => {
            let path = req["path"].as_str().unwrap_or("");
            if !is_allowed_read_path(path) {
                return json!({"ok": false, "error": "Path outside rootd read allowlist."});
            }
            match std::fs::read_to_string(path) {
                Ok(text) => json!({"ok": true, "text": text}),
                Err(e) => json!({"ok": false, "error": format!("read failed: {e}")}),
            }
        }
        "write_system_file" => {
            let path = req["path"].as_str().unwrap_or("");
            let content = req["content"].as_str().unwrap_or("");
            if !is_allowed_write_path(path) {
                return json!({"ok": false, "error": "Path outside rootd write allowlist."});
            }
            if let Some(parent) = Path::new(path).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(path, content) {
                Ok(()) => json!({"ok": true, "bytes": content.len()}),
                Err(e) => json!({"ok": false, "error": format!("write failed: {e}")}),
            }
        }
        "install_pkg" => {
            let path = req["path"].as_str().unwrap_or("");
            if !is_allowed_pkg_path(path) {
                return json!({"ok": false, "error": "Invalid or missing .pkg path."});
            }
            #[cfg(target_os = "macos")]
            {
                let sig = std::process::Command::new("pkgutil").args(["--check-signature", path]).output();
                if !sig.as_ref().is_ok_and(|o| o.status.success()) {
                    return json!({"ok": false, "error": "Refusing unsigned .pkg package."});
                }
                match std::process::Command::new("/usr/sbin/installer").args(["-pkg", path, "-target", "/"]).output() {
                    Ok(o) if o.status.success() => json!({"ok": true, "output": String::from_utf8_lossy(&o.stdout)}),
                    Ok(o) => json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr).trim()}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                }
            }
            #[cfg(not(target_os = "macos"))]
            json!({"ok": false, "error": "install_pkg is only supported on macOS."})
        }
        "kickstart_hive" => {
            let label = req["label"].as_str().unwrap_or("");
            if !label.starts_with("app.hive.") || label.contains([' ', '/', ';', '&']) {
                return json!({"ok": false, "error": "Only app.hive.* launchd labels are allowed."});
            }
            #[cfg(target_os = "macos")]
            {
                match std::process::Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("system/{label}")]).output() {
                    Ok(o) if o.status.success() => json!({"ok": true}),
                    Ok(o) => json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr).trim()}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                }
            }
            #[cfg(not(target_os = "macos"))]
            json!({"ok": false, "error": "kickstart_hive is only supported on macOS."})
        }
        _ => json!({"ok": false, "error": format!("Unsupported rootd op: {op}")}),
    }
}

#[cfg(unix)]
pub fn serve(socket_override: Option<&Path>) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let path = socket_override.unwrap_or_else(|| Path::new(SOCKET_PATH));
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660));
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let Ok(mut writer) = stream.try_clone() else { return };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).ok().filter(|&n| n > 0).is_none() {
                return;
            }
            let req: Value = serde_json::from_str(&line).unwrap_or(json!({}));
            let res = handle_request(&req);
            let _ = writeln!(writer, "{res}");
            let _ = writer.flush();
        });
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn serve(_socket_override: Option<&Path>) -> Result<(), String> {
    Err("app.hive.rootd is only supported on macOS/Unix.".into())
}

#[cfg(unix)]
pub fn request(socket_override: Option<&Path>, payload: &Value) -> Result<Value, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    let path = socket_override.unwrap_or_else(|| Path::new(SOCKET_PATH));
    let mut stream = UnixStream::connect(path).map_err(|e| format!("connect {}: {e}", path.display()))?;
    writeln!(stream, "{payload}").map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

#[cfg(unix)]
pub fn try_route_shell(cmd: &str) -> Option<Result<String, String>> {
    if !available() { return None; }
    let trimmed = cmd.trim();
    let rest = trimmed.strip_prefix("sudo ").unwrap_or(trimmed).trim();
    let rest = rest.strip_prefix("/usr/sbin/installer ").or_else(|| rest.strip_prefix("installer "))?;
    let parts: Vec<&str> = rest.split_whitespace().collect();
    let pkg_idx = parts.iter().position(|&p| p == "-pkg")?;
    let pkg_path = parts.get(pkg_idx + 1)?.trim_matches(&['"', '\''][..]);
    if !is_allowed_pkg_path(pkg_path) { return None; }
    let res = request(None, &json!({"op": "install_pkg", "path": pkg_path}));
    Some(match res {
        Ok(v) if v["ok"] == true => Ok(format!("exit 0\n[app.hive.rootd] Installed signed package {pkg_path}\n{}", v["output"].as_str().unwrap_or(""))),
        Ok(v) => Err(format!("rootd install_pkg failed: {}", v["error"].as_str().unwrap_or("unknown error"))),
        Err(e) => Err(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strict_non_sip_system_path_allowlists() {
        assert!(is_allowed_write_path("/Library/LaunchDaemons/app.hive.rootd.plist"));
        assert!(is_allowed_write_path("/etc/hive/autopilot.json"));
        assert!(!is_allowed_write_path("/System/Library/LaunchDaemons/com.apple.plist"));
        assert!(!is_allowed_write_path("/etc/hive/../../etc/passwd"));
        assert!(!is_allowed_write_path("/Users/someone/.ssh/authorized_keys"));
        assert!(is_allowed_read_path("/var/log/hive-rootd.log"));
        assert!(!is_allowed_read_path("/System/Library/CoreServices/SystemVersion.plist"));
        assert!(launchdaemon_plist("/Library/PrivilegedHelperTools/app.hive.rootd").contains("app.hive.rootd"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_server_handles_health_and_rejects_disallowed_writes() {
        let sock = std::env::temp_dir().join(format!("hive-rootd-test-{}.sock", std::process::id()));
        let sock_clone = sock.clone();
        std::thread::spawn(move || {
            let _ = serve(Some(&sock_clone));
        });
        for _ in 0..40 {
            if sock.exists() { break; }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let h = request(Some(&sock), &json!({"op": "health"})).expect("health");
        assert_eq!(h["ok"], true);
        assert_eq!(h["label"], LAUNCH_DAEMON_LABEL);
        let denied = request(Some(&sock), &json!({"op": "write_system_file", "path": "/System/evil", "content": "x"})).expect("denied");
        assert_eq!(denied["ok"], false);
        let _ = std::fs::remove_file(&sock);
    }
}
