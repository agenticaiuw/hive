//! `hive`: the Hive app for Mac and Windows, and every agent's way into Hive. The app has no window (the dashboard is the web
//! page): it makes this computer one of a Hive's devices, and on a Mac it carries Hive for Safari and the fn key's type bar.
//!   hive                        open the app: this computer is one of a Hive's devices while it runs; the first time, with no
//!                               Hive Server anywhere yet, it sets this computer up as one (local.rs)
//!   hive hook                   Lifecycle hook (SessionStart, UserPromptSubmit, PostToolUse, PreCompact) for external harnesses
//!   hive mcp                    MCP server on stdio: any agent (Claude Code, Codex, Antigravity, T3 Code, …) shares rules, memory & tasks
//!   hive connect [target]       Wire `hive mcp` + lifecycle hooks into claude | codex | antigravity | all
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(target_os = "macos")]
#[path = "../mac/apple.rs"]
mod apple;
#[cfg(target_os = "macos")]
#[path = "../mac/ax.rs"]
mod ax;
#[cfg(target_os = "macos")]
#[path = "../mac/bar.rs"]
mod bar;
#[cfg(target_os = "macos")]
#[path = "../mac/ide.rs"]
mod ide;
mod common;
mod connect;
#[cfg(target_os = "macos")]
mod phone_setup;
mod hook;
mod local;
mod sessions;
mod mcp;
mod tailnet;
mod ui;
#[cfg(target_os = "macos")]
#[path = "../mac/mac.rs"]
mod os;
#[cfg(windows)]
#[path = "../windows/windows.rs"]
mod os;

/// The first time: joins the Hive Server on this computer directly (local.rs), setting this computer up as one if there's
/// none here yet, unless the owner says their Hive Server is elsewhere: then through Tailscale.
fn join() -> Result<hive_protocol::Conf, String> {
    let set_up = !local::up();
    if set_up && local::setup(&open)? == local::Setup::Elsewhere { return join_tailnet() }
    let id = hive_protocol::stable_id(os::KIND);
    let token = local::pair(os::KIND, &os::host())?;
    save(local::SERVER, &token, &id)?;
    // Setup's own page has the dashboard's link; a Hive Server that was already here opens it now.
    if !set_up { open(&format!("{}/", local::SERVER)); }
    Ok(hive_protocol::Conf { server: local::SERVER.into(), token, id })
}

/// Joins through Tailscale: once this computer is signed in to the same Tailscale account as the Hive Server, it finds the
/// server and the server takes it in. Saves the server's tailnet address; this run uses the door to it (tailnet.rs).
fn join_tailnet() -> Result<hive_protocol::Conf, String> {
    let (door, server) = tailnet::open("auto", &format!("{}-{}", os::KIND, os::host()), &open)?;
    let id = hive_protocol::stable_id(os::KIND);
    let r = ureq::post(&format!("{door}/api/pair/tailnet")).set("content-type", "application/json")
        .send_string(&serde_json::json!({ "kind": os::KIND, "name": os::host() }).to_string());
    let body = match r { Ok(r) => r.into_string().unwrap_or_default(), Err(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default(), Err(e) => return Err(e.to_string()) };
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let token = v["token"].as_str().ok_or_else(|| v["error"].as_str().unwrap_or("the Hive Server didn't take this computer in").to_string())?;
    save(&server, token, &id)?;
    // The dashboard, through the door: the server signs the owner's own devices in by themselves.
    open(&door);
    Ok(hive_protocol::Conf { server: door, token: token.into(), id })
}

/// Connects to a Hive Server over Tailscale; if the saved server moved (or `"auto"`), persists the new address and
/// re-pairs cleanly if the new server doesn't recognize the old token.
fn connect_tailnet(target: &str, existing: Option<hive_protocol::Conf>) -> Result<hive_protocol::Conf, String> {
    let (door, found) = tailnet::open(target, &format!("{}-{}", os::KIND, os::host()), &open)?;
    if let Some(c) = existing {
        let auth_ok = ureq::get(&format!("{door}/api/me")).timeout(std::time::Duration::from_secs(5))
            .set("authorization", &format!("Bearer {}", c.token)).call().is_ok();
        if auth_ok {
            if found != c.server && found != "auto" { save(&found, &c.token, &c.id).ok(); }
            return Ok(hive_protocol::Conf { server: door, ..c });
        }
    }
    let id = hive_protocol::stable_id(os::KIND);
    let r = ureq::post(&format!("{door}/api/pair/tailnet")).set("content-type", "application/json")
        .send_string(&serde_json::json!({ "kind": os::KIND, "name": os::host() }).to_string());
    let body = match r { Ok(r) => r.into_string().unwrap_or_default(), Err(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default(), Err(e) => return Err(e.to_string()) };
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let token = v["token"].as_str().ok_or_else(|| v["error"].as_str().unwrap_or("the Hive Server didn't take this computer in").to_string())?;
    save(&found, token, &id)?;
    Ok(hive_protocol::Conf { server: door, token: token.into(), id })
}

/// Why the app couldn't join a Hive: it has no window, so on a Mac it says so in an alert.
fn tell(why: &str) {
    eprintln!("{why}");
    #[cfg(target_os = "macos")]
    std::process::Command::new("osascript").args(["-e", "on run a", "-e", "display alert \"Hive couldn't start\" message (item 1 of a)", "-e", "end run", why])
        .status().ok();
}

fn save(server: &str, token: &str, id: &str) -> Result<(), String> {
    let path = hive_protocol::conf_path("node");
    if let Some(d) = path.parent() { std::fs::create_dir_all(d).ok(); }
    std::fs::write(path, serde_json::json!({ "server": server.trim_end_matches('/'), "token": token, "id": id }).to_string()).map_err(|e| e.to_string())
}

/// A link in the browser: Tailscale's sign-in page, or the dashboard.
fn open(url: &str) {
    os::shell(&format!("{} '{url}'", if cfg!(windows) { "Start-Process" } else { "open" })).status().ok();
}

fn serve(c: hive_protocol::Conf) {
    sessions::start(hive_protocol::Conf { server: c.server.clone(), token: c.token.clone(), id: c.id.clone() });
    #[cfg(target_os = "macos")]
    phone_setup::start(&c);
    hive_protocol::run(c, hive_protocol::Node { kind: os::KIND, name: os::host(), package: "hive", tools: common::tools(),
        notes: format!("The owner's {}: {}_* tools. One agent at a time drives its input; the shell ({}) and files work alongside.",
            os::NAME, os::KIND, os::SHELL) },
        common::run)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |e: String| -> ! { eprintln!("{e}"); std::process::exit(1) };
    match args.first().map(|s| s.as_str()) {
        Some("hook") => hook::run(),
        Some("sessions") => sessions::run(tailnet::load().unwrap_or_else(|| fail("Open Hive first".into()))),
        Some("mcp") => mcp::serve(),
        Some("connect") => match connect::run(args.get(1).map(|s| s.as_str()).unwrap_or("all")) {
            Ok(msg) => println!("{msg}"),
            Err(e) => fail(e),
        },
        Some("--version") => println!("{}", hive_protocol::DEVICES),
        None => {
            #[cfg(target_os = "macos")]
            os::install();
            // The Hive Server on this computer is reached directly; one elsewhere through this computer's door to it, open
            // while the app runs. If this computer's server was moved elsewhere, follow it over Tailscale automatically.
            let paired = hive_protocol::load("node").map(|c| {
                if local::is(&c.server) {
                    if local::up() || local::service_installed() { return Ok(c); }
                    return connect_tailnet("auto", Some(c));
                }
                let target = c.server.clone();
                connect_tailnet(&target, Some(c))
            });
            match paired.unwrap_or_else(join) {
                #[cfg(target_os = "macos")]
                Ok(c) => { std::thread::spawn(move || serve(c)); bar::run() }
                #[cfg(windows)]
                Ok(c) => serve(c),
                Err(e) => tell(&e),
            }
        }
        _ => fail("usage: hive | hive hook | hive mcp | hive connect [claude|codex|antigravity|all]".into()),
    }
}
