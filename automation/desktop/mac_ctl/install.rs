//! macOS LaunchAgent daemon registration and /Applications self-installer.
use std::process::{Command, Stdio};

pub fn ensure_daemon_agent() -> bool {
    let exe = std::path::Path::new("/Applications/Hive.app/Contents/MacOS/hive");
    if !exe.exists() { return false; }
    let cur = std::env::current_exe().ok().and_then(|p| std::fs::canonicalize(p).ok());
    let target = std::fs::canonicalize(exe).ok();
    if cur != target { return false; }
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() { return false; }
    let plist = std::path::PathBuf::from(&home).join("Library/LaunchAgents/app.hive.daemon.plist");
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>app.hive.daemon</string><key>ProgramArguments</key><array><string>{}</string><string>daemon</string><string>--background</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n",
        exe.display()
    );
    let unchanged = std::fs::read_to_string(&plist).ok().as_deref() == Some(body.as_str());
    let cur_mtime = std::fs::metadata(exe)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let prev_mtime = std::fs::read_to_string(hive_protocol::conf_path("status"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["app_mtime"].as_i64())
        .unwrap_or(0);
    if unchanged
        && (prev_mtime == 0 || prev_mtime == cur_mtime)
        && Command::new("launchctl")
            .args(["list", "app.hive.daemon"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return true;
    }
    if let Some(d) = plist.parent() { std::fs::create_dir_all(d).ok(); }
    if !unchanged && std::fs::write(&plist, body).is_err() { return false; }
    let p = plist.to_string_lossy().into_owned();
    Command::new("launchctl").args(["unload", &p]).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
    Command::new("launchctl")
        .args(["load", "-w", &p])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn install() {
    let dest = std::path::Path::new("/Applications/Hive.app");
    let home = std::env::var("HOME").unwrap_or_default();
    let app = std::env::current_exe().ok().and_then(|e| e.ancestors().nth(3).map(|a| a.to_path_buf()));
    if let Some(app) = app.filter(|a| crate::should_self_install(a, &home)) {
        if copy_app(&app, dest)
            && Command::new("open")
                .args(["-n"])
                .arg(dest)
                .args(["--args", "--replace"])
                .status()
                .is_ok_and(|s| s.success())
        {
            if let Some(img) = app.parent().filter(|v| v.starts_with("/Volumes")) {
                Command::new("/bin/sh")
                    .args(["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet"])
                    .arg(img)
                    .spawn()
                    .ok();
            }
            std::process::exit(0)
        }
    }
}

fn copy_app(app: &std::path::Path, dest: &std::path::Path) -> bool {
    let new = dest.with_extension("app.new");
    let old = dest.with_extension("old");
    std::fs::remove_dir_all(&new).ok();
    if !Command::new("ditto").arg("--noqtn").arg(app).arg(&new).status().is_ok_and(|s| s.success()) {
        std::fs::remove_dir_all(&new).ok();
        return false;
    }
    std::fs::remove_dir_all(&old).ok();
    let moved_old = dest.exists() && std::fs::rename(dest, &old).is_ok();
    if dest.exists() && !moved_old {
        std::fs::remove_dir_all(&new).ok();
        return false;
    }
    if std::fs::rename(&new, dest).is_ok() {
        if moved_old { std::fs::remove_dir_all(&old).ok(); }
        true
    } else {
        if moved_old { std::fs::rename(&old, dest).ok(); }
        std::fs::remove_dir_all(&new).ok();
        false
    }
}
