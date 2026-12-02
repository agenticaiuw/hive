//! hive-server: Hive's own download. Run it once on a computer that stays on, a VM or an old laptop: setup (setup.rs) asks
//! which AI the agents use and signs in to it, makes Hive start with the computer (`hive-server run`), signs it in to the
//! owner's Tailscale account, and gives the dashboard's address. On a PC it has no console window; run from a terminal, it
//! uses that terminal. `hive-server cred` manages this computer's saved logins (`hive-cred`).
#![cfg_attr(windows, windows_subsystem = "windows")]
use std::path::{Path, PathBuf};
use std::process::Command;

fn env(k: &str, d: &str) -> String { std::env::var(k).unwrap_or_else(|_| d.to_string()) }

/// Linux keeps Hive in /var/lib/hive (run by its own user, `hive`); a Mac or PC in the user's ~/.config/hive/server.
fn state() -> PathBuf {
    match std::env::var("HIVE_STATE") {
        Ok(s) => s.into(),
        Err(_) if cfg!(target_os = "linux") => "/var/lib/hive".into(),
        Err(_) => hive_protocol::conf_path("server").with_extension(""),
    }
}

#[cfg(windows)]
extern "system" { fn AttachConsole(process: u32) -> i32; }

fn main() {
    // Without a console of its own, it writes to the terminal it was run from, if any.
    #[cfg(windows)]
    unsafe { AttachConsole(u32::MAX); }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let state = state();
    let say = |t: &str| eprintln!("{t}");
    match args.first().map(|s| s.as_str()) {
        Some("--version") => return println!("{}", hive_protocol::VERSION),
        Some("cred") => if let Err(e) = hive_server::cred::main(&args[1..]) { eprintln!("hive-cred: {e}"); std::process::exit(1) } else { return },
        Some("export") => {
            let Some(dest) = args.get(1) else { eprintln!("usage: hive-server export <file.tar>"); std::process::exit(1); };
            if let Err(e) = hive_server::migrate::export_file(&state, Path::new(dest)) { eprintln!("export failed: {e}"); std::process::exit(1); }
            println!("Saved Hive backup to {dest}");
            return;
        }
        Some("import") => {
            let Some(src) = args.get(1) else { eprintln!("usage: hive-server import <file.tar>"); std::process::exit(1); };
            match hive_server::migrate::import_file(&state, Path::new(src)) {
                Ok(v) => println!("Restored Hive backup ({} items). Restart Hive Server if it is running.", v["entries"]),
                Err(e) => { eprintln!("import failed: {e}"); std::process::exit(1); }
            }
            return;
        }
        Some("retire") => {
            if let Err(e) = hive_server::migrate::retire(&state, args.get(1).map(String::as_str), false) {
                eprintln!("retire failed: {e}");
                std::process::exit(1);
            }
            println!("Turned off Hive Server on this computer.");
            return;
        }
        // Hive Server.app's window (server/mac/) and the Hive app (desktop/src/local.rs) ask for the setup page: its address goes
        // out on stdout, then it's served.
        Some("ui") => {
            let closed = hive_server::setup::window(&state, &INSTALL, &|url| { use std::io::Write; println!("{url}"); std::io::stdout().flush().ok(); });
            // The Hive app (desktop/src/local.rs) joins the owner's Hive Server elsewhere instead.
            if closed == hive_server::setup::Closed::Elsewhere { std::process::exit(3) }
            return;
        }
        // Started by a person (a checkout's server, like the owner's VM, is always started by its service).
        None if std::env::var_os("HIVE_REPO").is_none() => {
            // Double-clicked on a PC (or a bare copy opened on a Mac): there's no terminal, so setup opens its own window.
            if !std::io::IsTerminal::is_terminal(&std::io::stderr()) && !cfg!(target_os = "linux") {
                hive_server::setup::window(&state, &INSTALL, &open_window);
                return;
            }
            // Clears the terminal's line about the command it ran, so the screen starts with what Hive is doing.
            eprint!("\x1b[2J\x1b[3J\x1b[H");
            say("Hive Server is setting up this computer, which stays on, as the server your devices connect to. It takes a few minutes, and asks you to sign in once.\n");
            match hive_server::setup::run(&state, &hive_server::setup::Terminal::new(), &INSTALL) {
                Ok(link) => {
                    say(&format!("\nYour Hive Server is running, and starts again whenever this computer does.\n\
                        Its dashboard on this computer: {link}\nYour phone and other computers reach it at {}, through Hive's apps, \
                        signed in to the same Tailscale account.", hive_server::tailnet::address(&state).unwrap_or_default()));
                }
                Err(e) => {
                    let e = if cfg!(target_os = "linux") && e.starts_with("Couldn't make") { format!("{e}. Run it as root: sudo ./hive-server") } else { e };
                    eprintln!("\n{e}");
                    std::process::exit(1)
                }
            }
            return;
        }
        _ => {}
    }
    let repo = std::env::var("HIVE_REPO").ok().map(PathBuf::from);
    match hive_server::start(hive_server::Config { state: state.clone(), addr: env("HIVE_ADDR", "127.0.0.1:8790"), repo }, &say) {
        Ok(hive) => {
            std::thread::sleep(std::time::Duration::from_secs(5));
            eprintln!("Hive is at {}", hive_server::tailnet::address(&state).unwrap_or_default());
            // A Mac shows it in the menu bar while it runs (launchd runs it in the owner's session).
            #[cfg(target_os = "macos")]
            if std::env::var_os("HIVE_REPO").is_none() {
                std::thread::spawn(move || { hive.join().ok(); std::process::exit(1) });
                hive_server::menubar::run();
            }
            hive.join().ok();
        }
        Err(e) => eprintln!("{e}"),
    }
    std::process::exit(1);
}

static INSTALL: fn(&Path) -> Result<(), String> = install;

/// Shows the setup page as an app window: Edge's app mode on a PC, which every Windows 10 and 11 has; the browser elsewhere.
fn open_window(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let edge = Command::new("cmd").args(["/c", "start", "", "msedge", &format!("--app={url}"), "--window-size=560,720"]).creation_flags(0x0800_0000).status();
        if !edge.is_ok_and(|s| s.success()) { Command::new("cmd").args(["/c", "start", "", url]).creation_flags(0x0800_0000).status().ok(); }
    }
    #[cfg(not(windows))]
    { Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(url).status().ok(); }
}

/// Copies this program into Hive's folder (where it updates itself) and has the computer run it from there, now and at
/// every start: systemd on Linux, launchd on a Mac (kept awake while it runs), the sign-in Run key on Windows.
fn install(state: &Path) -> Result<(), String> {
    let exe = state.join("bin").join(if cfg!(windows) { "hive-server.exe" } else { "hive-server" });
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != exe {
        std::fs::remove_file(&exe).ok();
        std::fs::copy(&me, &exe).map_err(|e| format!("Couldn't copy hive-server into {}: {e}", state.display()))?;
    }
    let ok = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).output().is_ok_and(|o| o.status.success());
    #[cfg(target_os = "linux")]
    {
        // Hive runs as its own user, never root: its agents can't change the rest of the computer or read anyone's home
        // folder, and only that user can open Hive's folder.
        let dir = state.to_string_lossy();
        if !ok("id", &["-u", "hive"]) && !ok("useradd", &["--system", "--home-dir", &dir, "--shell", "/usr/sbin/nologin", "hive"]) {
            return Err("Couldn't make the hive user. Run it as root: sudo ./hive-server".into());
        }
        if !(ok("chown", &["-R", "hive:hive", &dir]) && ok("chmod", &["700", &dir])) { return Err(format!("Couldn't give {dir} to the hive user")); }
        std::fs::write("/etc/systemd/system/hive-server.service", format!("[Unit]\nDescription=Hive's server\nAfter=network-online.target\n\n\
            [Service]\nUser=hive\nEnvironment=HIVE_STATE={dir} HOME={dir}\nExecStart={} run\nRestart=always\nRestartSec=3\n\
            NoNewPrivileges=yes\nProtectHome=yes\nPrivateTmp=yes\n\n[Install]\nWantedBy=multi-user.target\n", exe.display()))
            .map_err(|e| format!("Run it as root (sudo ./hive-server): {e}"))?;
        if !(ok("systemctl", &["daemon-reload"]) && ok("systemctl", &["enable", "hive-server"]) && ok("systemctl", &["restart", "hive-server"])) {
            return Err("systemd couldn't start Hive".into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let (exe, state) = (exe.display(), state.display());
    #[cfg(target_os = "macos")]
    {
        let plist = PathBuf::from(env("HOME", "")).join("Library/LaunchAgents/app.hive.server.plist");
        std::fs::create_dir_all(plist.parent().unwrap()).ok();
        std::fs::write(&plist, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>app.hive.server</string>\
            <key>ProgramArguments</key><array><string>/usr/bin/caffeinate</string><string>-i</string><string>{exe}</string><string>run</string></array>\
            <key>EnvironmentVariables</key><dict><key>HIVE_STATE</key><string>{state}</string></dict>\
            <key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n")).map_err(|e| e.to_string())?;
        let plist = plist.to_string_lossy();
        ok("launchctl", &["unload", &plist]);
        if !ok("launchctl", &["load", "-w", &plist]) { return Err("launchd couldn't start Hive".into()); }
    }
    #[cfg(windows)]
    {
        let run = format!("\"{exe}\" run");
        ok("reg", &["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Hive server", "/t", "REG_SZ", "/d", &run, "/f"]);
        Command::new(exe.to_string()).arg("run").env("HIVE_STATE", state.to_string()).stdin(std::process::Stdio::null()).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}
