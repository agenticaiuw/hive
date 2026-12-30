//! macOS LaunchAgent daemon registration, /Applications self-installer, and Safari Web Extension self-healing watchdog.
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CANONICAL_HIVE_APP: &str = "/Applications/Hive.app";
pub const CANONICAL_SAFARI_APPEX: &str = "/Applications/Hive.app/Contents/PlugIns/Safari.appex";
const SAFARI_EXTENSION_ID: &str = "app.hive.mac.safari";
const LSREGISTER_PATH: &str =
    "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
const SAFARI_WATCHDOG_INTERVAL: Duration = Duration::from_secs(60);

fn normalize_appex_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_slash = false;
    for ch in trimmed.chars() {
        if ch == '/' {
            if !prev_slash { out.push('/'); }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

fn extract_appex_path(line: &str) -> Option<String> {
    let candidate = if let Some(idx) = line.rfind('\t') {
        line[idx + 1..].trim()
    } else if let Some(idx) = line.find(" /") {
        line[idx + 1..].trim()
    } else {
        return None;
    };
    let norm = normalize_appex_path(candidate);
    (norm.starts_with('/') && norm.ends_with(".appex")).then_some(norm)
}

pub fn parent_app_bundle(appex: &str) -> Option<String> {
    let p = Path::new(appex);
    let candidate = p
        .ancestors()
        .skip(1)
        .find(|a| a.file_name().is_some_and(|n| n == "Contents"))
        .and_then(|c| c.parent())
        .or_else(|| p.ancestors().skip(1).find(|a| a.extension().is_some_and(|e| e == "app")))?;
    let norm = normalize_appex_path(&candidate.to_string_lossy());
    (!norm.is_empty() && norm != CANONICAL_HIVE_APP).then_some(norm)
}

/// Pure parser for `pluginkit -m -v -i app.hive.mac.safari` output.
/// Healthy ONLY when there is exactly 1 entry, enabled (`+`), pointing at `expected_appex`.
/// Returns `(needs_repair, stale_non_canonical_appex_paths)`.
pub fn safari_pluginkit_needs_repair(pluginkit_output: &str, expected_appex: &str) -> (bool, Vec<String>) {
    let want = normalize_appex_path(expected_appex);
    let mut entry_count = 0usize;
    let mut canonical_enabled = 0usize;
    let mut stale = Vec::new();
    let mut seen_stale = HashSet::new();
    for raw_line in pluginkit_output.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() { continue; }
        let path = extract_appex_path(trimmed);
        if path.is_none() && !trimmed.contains(SAFARI_EXTENSION_ID) { continue; }
        entry_count += 1;
        let enabled = trimmed.starts_with('+');
        if let Some(p) = path {
            if p == want {
                if enabled { canonical_enabled += 1; }
            } else if seen_stale.insert(p.clone()) {
                stale.push(p);
            }
        }
    }
    let healthy = entry_count == 1 && canonical_enabled == 1 && stale.is_empty();
    (!healthy, stale)
}

fn run_quiet(exe: &str, args: &[&str]) {
    let _ = Command::new(exe).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Fast read-only `pluginkit -m -v` probe (~5ms); mutates LaunchServices/PlugInKit ONLY when unhealthy.
pub fn ensure_safari_extension_registered_if_needed() -> bool {
    if !Path::new(CANONICAL_SAFARI_APPEX).exists() { return false; }
    let Ok(out) = Command::new("/usr/bin/pluginkit")
        .args(["-m", "-v", "-i", SAFARI_EXTENSION_ID])
        .output()
    else {
        return false;
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (needs_repair, stale_paths) = safari_pluginkit_needs_repair(&stdout, CANONICAL_SAFARI_APPEX);
    if !needs_repair { return false; }
    for stale in &stale_paths {
        run_quiet("/usr/bin/pluginkit", &["-r", stale]);
        if let Some(parent) = parent_app_bundle(stale) {
            run_quiet(LSREGISTER_PATH, &["-u", &parent]);
        }
    }
    run_quiet(LSREGISTER_PATH, &["-f", CANONICAL_HIVE_APP]);
    run_quiet("/usr/bin/pluginkit", &["-a", CANONICAL_SAFARI_APPEX]);
    run_quiet("/usr/bin/pluginkit", &["-e", "use", "-i", SAFARI_EXTENSION_ID]);
    eprintln!("[hive] repaired Safari extension registration (pruned {} stale path(s))", stale_paths.len());
    true
}

pub fn start_safari_extension_watchdog() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) { return; }
    let _ = std::thread::Builder::new().name("hive-safari-watchdog".into()).spawn(|| loop {
        ensure_safari_extension_registered_if_needed();
        std::thread::sleep(SAFARI_WATCHDOG_INTERVAL);
    });
}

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
