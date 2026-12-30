//! Desktop daemon entrypoint, single-instance lockfile guard, status/doctor probes, and self-install checks.
use crate::cli::{browser_bridge, local, setup};
use crate::harness::{self, connect};
#[cfg(target_os = "macos")]
use crate::os;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "macos", test))]
pub fn should_self_install(app: &std::path::Path, home: &str) -> bool {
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

pub fn run_daemon(args: &[String]) {
    #[allow(unused_variables)]
    let background = args.iter().any(|a| a == "--background");
    #[cfg(target_os = "macos")]
    {
        os::install();
        if !background && os::ensure_daemon_agent() { return; }
    }
    #[cfg(unix)]
    let _daemon_lock = match daemon_guard::acquire(&hive_protocol::conf_path("daemon").with_extension("lock")) {
        Some(lock) => lock,
        None => return,
    };
    #[cfg(unix)]
    if !background { daemon_guard::watch_parent(); }
    hive_protocol::process::start_orphan_browser_reaper();
    #[cfg(target_os = "macos")]
    os::start_safari_extension_watchdog();
    harness::mcp::start_http_daemon();
    browser_bridge::start();
    connect::auto();
    loop {
        let raw_server = hive_protocol::load("node").map(|c| c.server).unwrap_or_default();
        let paired = hive_protocol::load("node").map(|c| {
            if local::is(&c.server) {
                if local::up() || local::service_installed() { Ok(c) } else { local::start_headless().or_else(|_| setup::join()) }
            } else {
                let t = c.server.clone();
                setup::connect_server(&t, Some(c))
            }
        });
        match paired.unwrap_or_else(|| local::start_headless().or_else(|_| setup::join())) {
            Ok(c) => {
                status::write(true, &c.server, "");
                setup::serve(c);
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

pub mod status {
    use super::*;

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
        json!({"online":online,"server":server,"legacy_tailscale":legacy_ts,"local_server_up":crate::cli::local::up(),"tcc_ax":tcc_ax,"tcc_screen":tcc_screen,"hint":hint}).to_string()
    }
}

#[cfg(unix)]
pub mod daemon_guard {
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
        if let Some(d) = path.parent() { std::fs::create_dir_all(d).ok(); }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).ok()?;
        if !try_lock(&file) && !wait_for_lock(&file, Duration::from_millis(400)) {
            let me = std::process::id() as i32;
            let old = read_pid(&mut file).filter(|&p| p != me)?;
            unsafe { kill(old, SIGTERM) };
            if !wait_for_lock(&file, Duration::from_secs(2)) {
                unsafe { kill(old, SIGKILL) };
                if !wait_for_lock(&file, Duration::from_secs(1)) { return None; }
            }
        }
        write_pid(&mut file);
        Some(Lock(file))
    }

    /// Exits if launched by HiveIDE (`HIVE_APP_PID`) and the parent app exits or is killed.
    pub fn watch_parent() {
        let Some(want) = std::env::var("HIVE_APP_PID").ok().and_then(|s| s.parse::<i32>().ok()).filter(|&p| p > 1) else { return; };
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            let ppid = unsafe { getppid() };
            if ppid != want || unsafe { kill(want, 0) } != 0 { std::process::exit(0); }
        });
    }
}
