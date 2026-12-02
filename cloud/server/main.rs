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
                die("usage: hive-server export <file.tar>".into());
            };
            if let Err(e) = hive_server::migrate::export_file(&state, Path::new(d)) {
                die(format!("export failed: {e}"));
            }
            return println!("Saved Hive backup to {d}");
        }
        Some("import") => {
            let Some(s) = args.get(1) else {
                die("usage: hive-server import <file.tar>".into());
            };
            match hive_server::migrate::import_file(&state, Path::new(s)) {
                Ok(v) => {
                    return println!(
                        "Restored Hive backup ({} items). Restart Hive Server if running.",
                        v["entries"]
                    )
                }
                Err(e) => die(format!("import failed: {e}")),
            }
        }
        Some("retire") => {
            if let Err(e) =
                hive_server::migrate::retire(&state, args.get(1).map(String::as_str), false)
            {
                die(format!("retire failed: {e}"));
            }
            return println!("Turned off Hive Server on this computer.");
        }
        Some("ui") => {
            if hive_server::setup::window(&state, &INSTALL, &|u| {
                use std::io::Write;
                println!("{u}");
                std::io::stdout().flush().ok();
            }) == hive_server::setup::Closed::Elsewhere
            {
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
                Ok(link) => say(&format!(
                    "\nHive Server is running.\nDashboard: {link}\nTailnet: {}",
                    hive_server::tailnet::address(&state).unwrap_or_default()
                )),
                Err(e) => die(
                    if cfg!(target_os = "linux") && e.starts_with("Couldn't make") {
                        format!("\n{e}. Run as root: sudo ./hive-server")
                    } else {
                        format!("\n{e}")
                    },
                ),
            }
            return;
        }
        _ => {}
    }
    let repo = std::env::var("HIVE_REPO").ok().map(PathBuf::from);
    match hive_server::start(
        hive_server::Config {
            state: state.clone(),
            addr: env("HIVE_ADDR", "127.0.0.1:8790"),
            repo,
        },
        &say,
    ) {
        Ok(hive) => {
            std::thread::sleep(std::time::Duration::from_secs(5));
            eprintln!(
                "Hive is at {}",
                hive_server::tailnet::address(&state).unwrap_or_default()
            );
            #[cfg(target_os = "macos")]
            if std::env::var_os("HIVE_REPO").is_none() {
                std::thread::spawn(move || {
                    hive.join().ok();
                    std::process::exit(1)
                });
                hive_server::menubar::run();
            }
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
            .args([
                "/c",
                "start",
                "",
                "msedge",
                &format!("--app={url}"),
                "--window-size=560,720",
            ])
            .creation_flags(0x0800_0000)
            .status();
        if !e.is_ok_and(|s| s.success()) {
            Command::new("cmd")
                .args(["/c", "start", "", url])
                .creation_flags(0x0800_0000)
                .status()
                .ok();
        }
    }
    #[cfg(not(windows))]
    {
        Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
        .arg(url)
        .status()
        .ok();
    }
}

fn install(state: &Path) -> Result<(), String> {
    let exe = state.join("bin").join(if cfg!(windows) {
        "hive-server.exe"
    } else {
        "hive-server"
    });
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != exe {
        std::fs::remove_file(&exe).ok();
        std::fs::copy(&me, &exe)
            .map_err(|e| format!("Couldn't copy hive-server into {}: {e}", state.display()))?;
    }
    let ok = |c: &str, a: &[&str]| {
        Command::new(c)
            .args(a)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    #[cfg(target_os = "linux")]
    {
        let dir = state.to_string_lossy();
        if !ok("id", &["-u", "hive"])
            && !ok(
                "useradd",
                &[
                    "--system",
                    "--home-dir",
                    &dir,
                    "--shell",
                    "/usr/sbin/nologin",
                    "hive",
                ],
            )
        {
            return Err("Run as root: sudo ./hive-server".into());
        }
        if !(ok("chown", &["-R", "hive:hive", &dir]) && ok("chmod", &["700", &dir])) {
            return Err(format!("Couldn't chown {dir}"));
        }
        std::fs::write("/etc/systemd/system/hive-server.service", format!("[Unit]\nDescription=Hive's server\nAfter=network-online.target\n\n[Service]\nUser=hive\nEnvironment=HIVE_STATE={dir} HOME={dir}\nExecStart={} run\nRestart=always\nRestartSec=3\nNoNewPrivileges=yes\nProtectHome=yes\nPrivateTmp=yes\n\n[Install]\nWantedBy=multi-user.target\n", exe.display())).map_err(|e| format!("Run as root: {e}"))?;
        if !(ok("systemctl", &["daemon-reload"])
            && ok("systemctl", &["enable", "hive-server"])
            && ok("systemctl", &["restart", "hive-server"]))
        {
            return Err("systemd couldn't start Hive".into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let (exe, state) = (exe.display(), state.display());
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from(env("HOME", "")).join("Library/LaunchAgents/app.hive.server.plist");
        std::fs::create_dir_all(p.parent().unwrap()).ok();
        std::fs::write(&p, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>app.hive.server</string><key>ProgramArguments</key><array><string>/usr/bin/caffeinate</string><string>-i</string><string>{exe}</string><string>run</string></array><key>EnvironmentVariables</key><dict><key>HIVE_STATE</key><string>{state}</string></dict><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n")).map_err(|e| e.to_string())?;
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
                &format!("\"{exe}\" run"),
                "/f",
            ],
        );
        Command::new(exe.to_string())
            .arg("run")
            .env("HIVE_STATE", state.to_string())
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
