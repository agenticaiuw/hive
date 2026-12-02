//! VM helpers: screen capture, typing saved secrets, self-reinstall with test-baseline gate, VNC WebSocket bridge, cred, sim, setup, and migrate.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn x_env() -> [(&'static str, &'static str); 2] {
    [
        ("DISPLAY", ":99"),
        ("XAUTHORITY", "/home/ubuntu/.Xauthority-99"),
    ]
}
pub fn screen() -> Option<Vec<u8>> {
    Command::new("vm-shot")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| o.stdout)
}

fn xdotool_type(secret: &str) -> Result<(), String> {
    let mut c = Command::new("xdotool")
        .args(["type", "--delay", "40", "--file", "-"])
        .envs(x_env())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run xdotool: {e}"))?;
    c.stdin.take().unwrap().write_all(secret.as_bytes()).ok();
    c.wait()
        .is_ok_and(|s| s.success())
        .then_some(())
        .ok_or_else(|| "xdotool couldn't type on the VM's screen".into())
}

pub fn type_password(site: &str, username: &str) -> Result<String, String> {
    let login = crate::cred::pick(site, username)?;
    xdotool_type(
        login["password"]
            .as_str()
            .ok_or(format!("No saved password for {site}"))?,
    )?;
    Ok(format!(
        "Typed the password for {} ({}) into the focused field.",
        login["url"].as_str().unwrap_or(site),
        login["username"].as_str().unwrap_or("")
    ))
}

pub fn type_card_field(label: &str, field: &str) -> Result<String, String> {
    xdotool_type(&crate::cred::pick_card(label, field)?)?;
    Ok(format!(
        "Typed saved card '{}' field '{field}' into the focused field.",
        if label.is_empty() { "default" } else { label }
    ))
}

fn run_cmd(prog: &str, args: &[&str], dir: &Path, envs: &[(&str, &str)]) -> (bool, String) {
    match Command::new(prog)
        .args(args)
        .envs(envs.iter().copied())
        .current_dir(dir)
        .output()
    {
        Ok(o) => (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        ),
        Err(e) => (false, e.to_string()),
    }
}
fn tail(out: &str, n: usize) -> String {
    out.chars()
        .rev()
        .take(n)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}
pub fn head_sha(repo: &Path) -> String {
    let (ok, o) = run_cmd("git", &["rev-parse", "--short=12", "HEAD"], repo, &[]);
    if ok {
        o.trim().into()
    } else {
        String::new()
    }
}

pub struct Reinstall {
    pub commit: String,
    pub message: String,
}

pub fn reinstall(repo: &Path) -> Result<Reinstall, String> {
    let _ = run_cmd(
        "bash",
        &[
            "-c",
            "git pull -q --rebase --autostash origin main || git rebase --abort",
        ],
        repo,
        &[],
    );
    let (commit, env) = (head_sha(repo), [("CARGO_TARGET_DIR", "target")]);
    let (ok, test_out) = run_cmd(
        "cargo",
        &["test", "-p", "hive-server", "-p", "hive-protocol"],
        repo,
        &env,
    );
    if !ok {
        return Err(format!("Tests failed:\n{}", tail(&test_out, 4000)));
    }
    let (ok, build_out) = run_cmd(
        "cargo",
        &["build", "--release", "-p", "hive-server"],
        repo,
        &env,
    );
    if !ok {
        return Err(format!("The build failed:\n{}", tail(&build_out, 4000)));
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(2));
        Command::new("systemctl")
            .args(["--no-block", "restart", "hive-server"])
            .status()
            .ok();
    });
    Ok(Reinstall {
        commit: commit.clone(),
        message: format!("Verified tests and built at {commit}. Restarting Hive server."),
    })
}

pub fn control(req: &crate::http::Req, owner: bool) -> crate::http::Res {
    use crate::http::Res;
    let (origin, host) = (
        req.headers.get("origin").map(String::as_str).unwrap_or(""),
        req.headers.get("host").map(String::as_str).unwrap_or(""),
    );
    let same = !host.is_empty()
        && [format!("http://{host}"), format!("https://{host}")].contains(&origin.to_string());
    if !same && !(owner && origin == "http://127.0.0.1:8791") {
        return Res::err(403, "Open screen control from your Hive dashboard.");
    }
    let Some(key) = req.headers.get("sec-websocket-key").filter(|_| {
        req.headers
            .get("upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
    }) else {
        return Res::err(400, "A WebSocket upgrade is required.");
    };
    let Ok(vnc) = TcpStream::connect("127.0.0.1:5901") else {
        return Res::err(503, "The VM's VNC service isn't running.");
    };
    let mut res = Res::new(101, "", "")
        .header("Upgrade", "websocket")
        .header("Connection", "Upgrade")
        .header(
            "Sec-WebSocket-Accept",
            &tungstenite::handshake::derive_accept_key(key.as_bytes()),
        );
    res.upgrade = Some(Box::new(move |conn| bridge(conn, vnc)));
    res
}

fn bridge(conn: TcpStream, mut vnc: TcpStream) {
    use tungstenite::{
        protocol::{Role, WebSocketConfig},
        Error, Message,
    };
    for s in [&conn, &vnc] {
        s.set_read_timeout(Some(Duration::from_millis(8))).ok();
        s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    }
    let mut ws = tungstenite::WebSocket::from_raw_socket(
        conn,
        Role::Server,
        Some(
            WebSocketConfig::default()
                .max_message_size(Some(4 << 20))
                .max_frame_size(Some(4 << 20)),
        ),
    );
    let (mut buf, again) = ([0; 65536], |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        )
    });
    loop {
        match ws.read() {
            Ok(Message::Binary(b)) if vnc.write_all(&b).is_err() => break,
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(Error::Io(e)) if again(&e) => {}
            Err(_) => break,
        }
        match vnc.read(&mut buf) {
            Ok(0) => break,
            Ok(n) if ws.send(Message::Binary(buf[..n].to_vec().into())).is_err() => break,
            Ok(_) => {}
            Err(e) if again(&e) => {}
            Err(_) => break,
        }
    }
    let _ = ws.close(None);
}

#[cfg(test)]
mod control_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    #[test]
    fn vnc_bridge_transports_binary_and_releases_connection() {
        let (bl, vl) = (
            TcpListener::bind("127.0.0.1:0").unwrap(),
            TcpListener::bind("127.0.0.1:0").unwrap(),
        );
        let (browser, vnc) = (
            TcpStream::connect(bl.local_addr().unwrap()).unwrap(),
            TcpStream::connect(vl.local_addr().unwrap()).unwrap(),
        );
        browser
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let ((server, _), (mut desktop, _)) = (bl.accept().unwrap(), vl.accept().unwrap());
        desktop
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let worker = std::thread::spawn(move || bridge(server, vnc));
        let mut client = tungstenite::WebSocket::from_raw_socket(
            browser,
            tungstenite::protocol::Role::Client,
            None,
        );
        desktop.write_all(b"RFB 003.008\n").unwrap();
        assert_eq!(client.read().unwrap().into_data(), b"RFB 003.008\n"[..]);
        client
            .send(tungstenite::Message::Binary(vec![0, 255, 1, 2].into()))
            .unwrap();
        let mut bytes = [0; 4];
        desktop.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0, 255, 1, 2]);
        client.close(None).unwrap();
        worker.join().unwrap();
        assert_eq!(desktop.read(&mut bytes).unwrap(), 0);
    }
}

pub mod cred {
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    const DIR: &str = "/var/lib/hive-credentials";
    const NAME: &str = "hive-logins";
    fn store() -> String {
        format!("{DIR}/store.cred")
    }
    fn s(v: &Value) -> &str {
        v.as_str().unwrap_or("").trim()
    }
    fn is_card(v: &Value) -> bool {
        s(&v["kind"]) == "card"
    }
    fn host(url: &str) -> String {
        let t = url.trim().to_lowercase();
        let h = t
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(&t)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("");
        h.rsplit('@')
            .next()
            .unwrap_or(h)
            .split(':')
            .next()
            .unwrap_or("")
            .into()
    }

    fn load() -> Result<Vec<Value>, String> {
        if !std::path::Path::new(&store()).exists() {
            return Ok(vec![]);
        }
        let o = Command::new("systemd-creds")
            .args(["decrypt", &format!("--name={NAME}"), &store(), "-"])
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!(
                "couldn't open credentials (root only): {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())
    }

    fn save(entries: &[Value]) -> Result<(), String> {
        std::fs::create_dir_all(DIR)
            .and_then(|_| private(DIR, 0o700))
            .map_err(|e| e.to_string())?;
        let part = format!("{}.part", store());
        let mut c = Command::new("systemd-creds")
            .args(["encrypt", &format!("--name={NAME}"), "-", &part])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        c.stdin
            .take()
            .unwrap()
            .write_all(serde_json::to_string(entries).unwrap().as_bytes())
            .map_err(|e| e.to_string())?;
        if !c.wait().is_ok_and(|st| st.success()) {
            return Err("systemd-creds couldn't encrypt".into());
        }
        std::fs::rename(&part, store())
            .and_then(|_| private(&store(), 0o600))
            .map_err(|e| e.to_string())
    }

    pub fn pick(site: &str, username: &str) -> Result<Value, String> {
        select(&load()?, site, username)
    }
    pub fn pick_card(label: &str, field: &str) -> Result<String, String> {
        select_card(&load()?, label, field)
    }

    fn select(entries: &[Value], site: &str, username: &str) -> Result<Value, String> {
        let h = host(site);
        if h.is_empty() {
            return Err("Give the login's site.".into());
        }
        let found: Vec<&Value> = entries
            .iter()
            .filter(|l| {
                !is_card(l)
                    && host(s(&l["url"])) == h
                    && (username.is_empty() || s(&l["username"]) == username)
            })
            .collect();
        match found.len() {
            1 => Ok(found[0].clone()),
            0 => Err(format!("No saved login for {site}")),
            _ => Err(format!(
                "{site} has several logins; give username: {}",
                found
                    .iter()
                    .map(|l| s(&l["username"]))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    fn select_card(entries: &[Value], label: &str, field: &str) -> Result<String, String> {
        let (field, label) = (field.trim().to_ascii_lowercase(), label.trim());
        if !matches!(
            field.as_str(),
            "number" | "exp" | "cvv" | "zip" | "cardholder"
        ) {
            return Err("Card field must be: number, exp, cvv, zip, cardholder.".into());
        }
        let cards: Vec<&Value> = entries
            .iter()
            .filter(|e| {
                is_card(e) && (label.is_empty() || s(&e["label"]).eq_ignore_ascii_case(label))
            })
            .collect();
        let card = match cards.len() {
            1 => cards[0],
            0 => {
                return Err(format!(
                    "No saved payment card '{}'",
                    if label.is_empty() { "(any)" } else { label }
                ))
            }
            _ => {
                return Err(format!(
                    "Several saved cards; give label: {}",
                    cards
                        .iter()
                        .map(|c| format!("{} (****{})", s(&c["label"]), s(&c["last4"])))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        };
        let val = s(&card[&field]);
        if val.is_empty() {
            Err(format!(
                "Saved card '{}' has no {field}.",
                s(&card["label"])
            ))
        } else {
            Ok(val.into())
        }
    }

    fn prompt_secret(prompt: &str) -> String {
        eprint!("{prompt}");
        let echo = |on: &str| {
            Command::new("stty")
                .arg(on)
                .stdin(Stdio::inherit())
                .stderr(Stdio::null())
                .status()
                .ok();
        };
        echo("-echo");
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).ok();
        echo("echo");
        eprintln!();
        line.trim_end_matches(['\r', '\n']).trim().into()
    }

    pub fn main(args: &[String]) -> Result<(), String> {
        let arg = |i: usize| args.get(i).map(|a| a.trim()).unwrap_or("");
        match arg(0) {
        "list" => {
            let entries = load()?;
            let mut logins: Vec<_> = entries.iter().filter(|e| !is_card(e)).map(|l| (host(s(&l["url"])), s(&l["username"]).to_string())).collect();
            let mut cards: Vec<_> = entries.iter().filter(|e| is_card(e)).map(|c| (s(&c["label"]).to_string(), s(&c["brand"]).to_string(), s(&c["last4"]).to_string())).collect();
            logins.sort(); cards.sort();
            for (h, u) in &logins { println!("{h}\t{u}"); }
            for (l, b, last4) in &cards { println!("card:{l}\t{b} ****{last4}"); }
            eprintln!("{} logins, {} cards", logins.len(), cards.len());
        }
        "add" if !arg(1).is_empty() => {
            let pw = prompt_secret(&format!("Password for {} at {}: ", if arg(2).is_empty() { "(no username)" } else { arg(2) }, host(arg(1))));
            if pw.is_empty() { return Err("no password given".into()); }
            let mut e: Vec<Value> = load()?.into_iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == host(arg(1)) && s(&l["username"]) == arg(2))).collect();
            e.push(json!({"kind":"login","title":host(arg(1)),"url":arg(1),"username":arg(2),"password":pw}));
            save(&e)?; println!("Saved the login for {}.", host(arg(1)));
        }
        "add-card" if !arg(1).is_empty() => {
            let (label, brand) = (arg(1), if arg(2).is_empty() { "card" } else { arg(2) });
            let num: String = prompt_secret(&format!("Card number for {label}: ")).chars().filter(|c| c.is_ascii_digit()).collect();
            if num.len() < 12 { return Err("card number looks too short".into()); }
            let last4 = num[num.len() - 4..].to_string();
            let (exp, cvv, zip, holder) = (prompt_secret("Expiry (MM/YY): "), prompt_secret("CVV: "), prompt_secret("Billing ZIP: "), prompt_secret("Cardholder name: "));
            let mut e: Vec<Value> = load()?.into_iter().filter(|e| !(is_card(e) && s(&e["label"]).eq_ignore_ascii_case(label))).collect();
            e.push(json!({"kind":"card","label":label,"brand":brand,"last4":last4,"number":num,"exp":exp,"cvv":cvv,"zip":zip,"cardholder":holder}));
            save(&e)?; println!("Saved payment card '{label}' ({brand} ****{last4}).");
        }
        "remove" if !arg(1).is_empty() => { let e = load()?; let k: Vec<Value> = e.iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == host(arg(1)) && (arg(2).is_empty() || s(&l["username"]) == arg(2)))).cloned().collect(); save(&k)?; println!("Removed {} login(s).", e.len() - k.len()); }
        "remove-card" if !arg(1).is_empty() => { let e = load()?; let k: Vec<Value> = e.iter().filter(|x| !(is_card(x) && s(&x["label"]).eq_ignore_ascii_case(arg(1)))).cloned().collect(); save(&k)?; println!("Removed {} card(s).", e.len() - k.len()); }
        _ => return Err("usage: hive-cred list | add <site> [username] | remove <site> [username] | add-card <label> [brand] | remove-card <label>".into()),
    }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn selects_only_the_requested_host_and_login() {
            let logins = vec![
                serde_json::json!({"url":"login.example.com","username":"a","password":"test"}),
                serde_json::json!({"url":"login.example.com","username":"b","password":"test2"}),
                serde_json::json!({"kind":"card","label":"personal","brand":"visa","last4":"4242","number":"4242424242424242","exp":"12/29","cvv":"123","zip":"53703","cardholder":"Owner"}),
            ];
            assert!(
                super::select(&logins, "example.com", "a").is_err()
                    && super::select(&logins, "evil.login.example.com", "a").is_err()
                    && super::select(&logins, "login.example.com", "").is_err()
            );
            assert_eq!(
                super::select(&logins, "https://login.example.com/", "b").unwrap()["password"],
                "test2"
            );
            assert_eq!(
                (
                    super::select_card(&logins, "personal", "exp").unwrap(),
                    super::select_card(&logins, "", "zip").unwrap()
                ),
                ("12/29".into(), "53703".into())
            );
            assert!(
                super::select_card(&logins, "personal", "unknown").is_err()
                    && super::select_card(&logins, "missing", "cvv").is_err()
            );
        }
        #[test]
        fn hosts() {
            assert_eq!(
                (
                    super::host("https://www.Login.wisc.edu:443/idp/x?y"),
                    super::host("wisc.edu"),
                    super::host(" user@x.com/a ")
                ),
                (
                    "www.login.wisc.edu".into(),
                    "wisc.edu".into(),
                    "x.com".into()
                )
            );
        }
    }

    #[cfg(unix)]
    fn private(path: &str, mode: u32) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    fn private(_: &str, _: u32) -> std::io::Result<()> {
        Ok(())
    }
}

pub mod setup {
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{mpsc, Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub trait Ui: Sync {
        fn show(&self, step: Value);
        fn engine(&self, found: &Value) -> String;
        fn pasted(&self) -> Option<String>;
    }
    pub fn exe(bin: &Path, name: &str) -> PathBuf {
        bin.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.into()
        })
    }
    pub fn engine(state: &Path) -> String {
        if std::fs::read_to_string(state.join("engine"))
            .unwrap_or_default()
            .trim()
            == "claude"
        {
            "claude".into()
        } else {
            "codex".into()
        }
    }
    pub fn engine_bin(state: &Path, name: &str) -> PathBuf {
        std::fs::read_to_string(state.join("engine-bin"))
            .ok()
            .map(|p| PathBuf::from(p.trim()))
            .filter(|p| p.exists())
            .unwrap_or_else(|| exe(&state.join("bin"), name))
    }
    pub fn engine_env(state: &Path, name: &str) -> Vec<(String, String)> {
        let var = if name == "claude" {
            "CLAUDE_CONFIG_DIR"
        } else {
            "CODEX_HOME"
        };
        match std::fs::read_to_string(state.join("engine-home")) {
            Ok(h) if h.trim().is_empty() => vec![],
            Ok(h) => vec![(var.into(), h.trim().into())],
            Err(_) => vec![(var.into(), state.join(name).to_string_lossy().into_owned())],
        }
    }
    fn home() -> PathBuf {
        PathBuf::from(
            std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .unwrap_or_default(),
        )
    }

    fn installed(name: &str) -> Option<PathBuf> {
        let h = home();
        let mut places: Vec<PathBuf> = if cfg!(windows) {
            vec![
                h.join(format!(".local/bin/{name}.exe")),
                h.join(format!("AppData/Roaming/npm/{name}.cmd")),
            ]
        } else {
            vec![
                h.join(format!(".local/bin/{name}")),
                PathBuf::from(format!("/opt/homebrew/bin/{name}")),
                PathBuf::from(format!("/usr/local/bin/{name}")),
                h.join(format!(".npm-global/bin/{name}")),
                h.join(format!(".claude/local/{name}")),
            ]
        };
        let shell = if cfg!(windows) {
            Command::new("where").arg(name).output()
        } else {
            Command::new(std::env::var("SHELL").unwrap_or("/bin/zsh".into()))
                .args(["-lc", &format!("command -v {name}")])
                .output()
        };
        if let Some(p) = shell.ok().and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .map(|l| PathBuf::from(l.trim()))
        }) {
            places.insert(0, p);
        }
        places.into_iter().find(|p| p.is_file())
    }

    fn found(name: &str) -> Option<(Option<PathBuf>, String)> {
        if name == "codex" {
            let h = std::env::var("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| home().join(".codex"));
            if !h.join("auth.json").exists() {
                return None;
            }
            let host = if cfg!(windows) {
                "codex-code-mode-host.exe"
            } else {
                "codex-code-mode-host"
            };
            return Some((
                installed("codex").filter(|b| {
                    b.canonicalize()
                        .is_ok_and(|c| c.with_file_name(host).exists())
                }),
                h.to_string_lossy().into_owned(),
            ));
        }
        let bin = installed("claude")?;
        let out = no_window(
            Command::new(&bin)
                .args(["auth", "status", "--json"])
                .env_remove("CLAUDE_CONFIG_DIR"),
        )
        .stdin(Stdio::null())
        .output()
        .ok()?;
        serde_json::from_slice::<Value>(&out.stdout)
            .is_ok_and(|v| v["loggedIn"] == true)
            .then(|| (Some(bin), String::new()))
    }

    pub fn run(
        state: &Path,
        ui: &dyn Ui,
        install: &dyn Fn(&Path) -> Result<(), String>,
    ) -> Result<String, String> {
        std::fs::create_dir_all(state.join("bin"))
            .map_err(|e| format!("Couldn't make {}: {e}", state.display()))?;
        let eng = if state.join("engine").exists() {
            engine(state)
        } else {
            let have: Vec<_> = ["claude", "codex"].iter().map(|n| (*n, found(n))).collect();
            let chosen = ui.engine(&json!(have
                .iter()
                .map(|(n, f)| (n.to_string(), json!(f.is_some())))
                .collect::<serde_json::Map<_, _>>()));
            if let Some((_, Some((bin, h)))) = have.into_iter().find(|(n, _)| *n == chosen) {
                if let Some(b) = bin {
                    std::fs::write(state.join("engine-bin"), b.to_string_lossy().as_bytes()).ok();
                }
                std::fs::write(state.join("engine-home"), h).ok();
            }
            chosen
        };
        std::fs::write(state.join("engine"), &eng).map_err(|e| e.to_string())?;
        let own = state.join("engine-bin").exists();
        if eng == "claude" {
            if !own {
                get_claude(state, ui)?;
            }
            sign_in_claude(state, ui)?;
        } else {
            if !own {
                get_codex(state, ui)?;
            }
            sign_in_codex(state, ui)?;
        }
        crate::tailnet::get(state, &download_step(ui, "Tailscale"))?;
        ui.show(json!({ "step": "starting" }));
        install(state)?;
        let mut failing = 0;
        for _ in 0..3600 {
            let v = crate::tailnet::status(state);
            if v["address"].is_string() {
                return Ok(shortcut());
            }
            match crate::tailnet::why(state) {
                Some(e) if failing > 60 => return Err(e),
                Some(_) => failing += 1,
                None => failing = 0,
            }
            if let Some(u) = v["login"].as_str() {
                ui.show(json!({ "step": "tailscale", "url": u }));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err("Tailscale sign-in didn't finish. Open Hive Server again to carry on.".into())
    }

    fn download_step<'a>(ui: &'a dyn Ui, label: &str) -> impl Fn(u64, Option<u64>) + 'a {
        let label = label.to_string();
        move |done, total| {
            ui.show(json!({ "step": "download", "label": label, "done": done, "total": total }))
        }
    }

    pub(crate) fn get_codex(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
        let (bin, arch) = (
            state.join("bin"),
            if cfg!(target_arch = "aarch64") {
                "aarch64"
            } else {
                "x86_64"
            },
        );
        let target = match std::env::consts::OS {
            "macos" => format!("{arch}-apple-darwin.tar.gz"),
            "windows" => format!("{arch}-pc-windows-msvc.exe"),
            _ => format!("{arch}-unknown-linux-musl.tar.gz"),
        };
        if !exe(&bin, "codex-code-mode-host").exists() {
            std::fs::remove_file(exe(&bin, "codex")).ok();
        }
        let show = download_step(ui, "Codex");
        let latest = |n: &str| {
            fetch(
                &bin,
                n,
                &format!("https://github.com/openai/codex/releases/latest/download/{n}-{target}"),
                None,
                &show,
            )
        };
        let codex = latest("codex")?;
        latest("codex-code-mode-host")?;
        Ok(codex)
    }

    fn get_claude(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
        let bin = state.join("bin");
        if exe(&bin, "claude").exists() {
            return Ok(exe(&bin, "claude"));
        }
        let (base, fail) = (
            "https://downloads.claude.ai/claude-code-releases",
            |e: String| {
                format!(
                    "Couldn't get Claude Code ({e}). Check the internet connection and try again."
                )
            },
        );
        let get = |u: &str| {
            ureq::get(u)
                .timeout(Duration::from_secs(60))
                .call()
                .map_err(|e| fail(e.to_string()))?
                .into_string()
                .map_err(|e| fail(e.to_string()))
        };
        let ver = get(&format!("{base}/latest"))?.trim().to_string();
        if !ver
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
        {
            return Err(fail("odd version".into()));
        }
        let man: Value = serde_json::from_str(&get(&format!("{base}/{ver}/manifest.json"))?)
            .map_err(|e| fail(e.to_string()))?;
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let plat = match std::env::consts::OS {
            "macos" => format!("darwin-{arch}"),
            "windows" => format!("win32-{arch}"),
            _ if Path::new("/lib/libc.musl-x86_64.so.1").exists()
                || Path::new("/lib/libc.musl-aarch64.so.1").exists() =>
            {
                format!("linux-{arch}-musl")
            }
            _ => format!("linux-{arch}"),
        };
        let (sum, name) = (
            man["platforms"][&plat]["checksum"].as_str().unwrap_or(""),
            man["platforms"][&plat]["binary"]
                .as_str()
                .unwrap_or("claude"),
        );
        if sum.len() != 64 {
            return Err(fail(format!("no build for {plat}")));
        }
        fetch(
            &bin,
            "claude",
            &format!("{base}/{ver}/{plat}/{name}"),
            Some(sum),
            &download_step(ui, "Claude Code"),
        )
    }

    pub fn fetch(
        bin: &Path,
        name: &str,
        url: &str,
        sha256: Option<&str>,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<PathBuf, String> {
        use sha2::Digest;
        let exe = exe(bin, name);
        if exe.exists() {
            return Ok(exe);
        }
        let (fail, part, agent, mut last) = (
            |e: String| {
                format!(
                    "Couldn't download {name} ({e}). Check the internet connection and try again."
                )
            },
            bin.join(format!("{name}.part")),
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(30))
                .timeout_read(Duration::from_secs(60))
                .build(),
            String::new(),
        );
        for _ in 0..3 {
            let got = agent
                .get(url)
                .call()
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    let size = r
                        .header("content-length")
                        .and_then(|n| n.parse::<u64>().ok());
                    let (mut file, mut from, mut buf, mut done, mut hash, mut shown) = (
                        std::fs::File::create(&part).map_err(|e| e.to_string())?,
                        r.into_reader(),
                        vec![0u8; 1 << 16],
                        0u64,
                        sha2::Sha256::new(),
                        u64::MAX,
                    );
                    loop {
                        let n = from.read(&mut buf).map_err(|e| e.to_string())?;
                        if n == 0 {
                            break;
                        }
                        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                        hash.update(&buf[..n]);
                        done += n as u64;
                        if done >> 20 != shown {
                            shown = done >> 20;
                            progress(done, size);
                        }
                    }
                    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                    if sha256.is_some_and(|w| w != got) {
                        Err("the download didn't match its checksum".into())
                    } else {
                        Ok(())
                    }
                });
            match got {
                Ok(()) => {
                    last.clear();
                    break;
                }
                Err(e) => last = e,
            }
        }
        if !last.is_empty() {
            std::fs::remove_file(&part).ok();
            return Err(fail(last));
        }
        if url.ends_with("gz") {
            let unpack = bin.join(format!("{name}.unpack"));
            std::fs::create_dir_all(&unpack).ok();
            Command::new("tar")
                .arg("-xzf")
                .arg(&part)
                .arg("-C")
                .arg(&unpack)
                .status()
                .map_err(|e| fail(e.to_string()))?;
            let inner = std::fs::read_dir(&unpack)
                .ok()
                .and_then(|mut d| d.next())
                .and_then(|e| e.ok())
                .ok_or_else(|| fail("empty archive".into()))?;
            std::fs::rename(inner.path(), &exe).map_err(|e| fail(e.to_string()))?;
            std::fs::remove_dir_all(&unpack).ok();
            std::fs::remove_file(&part).ok();
        } else {
            std::fs::rename(&part, &exe).map_err(|e| fail(e.to_string()))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).ok();
        }
        Ok(exe)
    }

    fn lines(child: &mut std::process::Child) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel();
        for out in [
            child
                .stdout
                .take()
                .map(|o| Box::new(o) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|e| Box::new(e) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(out).lines().map_while(Result::ok) {
                    tx.send(plain(&l)).ok();
                }
            });
        }
        rx
    }

    fn plain(line: &str) -> String {
        let (mut out, mut chars) = (String::new(), line.chars());
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out.trim().to_string()
    }

    fn no_window(c: &mut Command) -> &mut Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c
    }
    pub fn codex_signed_in(state: &Path) -> bool {
        engine_env(state, "codex")
            .first()
            .map(|(_, h)| PathBuf::from(h))
            .unwrap_or_else(|| home().join(".codex"))
            .join("auth.json")
            .exists()
    }
    fn is_code(l: &str) -> bool {
        l.len() <= 12
            && l.contains('-')
            && l.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
    }

    pub(crate) fn sign_in_codex(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        if codex_signed_in(state) {
            return Ok(());
        }
        for (_, h) in engine_env(state, "codex") {
            std::fs::create_dir_all(h).ok();
        }
        let mut child = no_window(
            Command::new(engine_bin(state, "codex"))
                .args(["login", "--device-auth"])
                .envs(engine_env(state, "codex")),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start Codex: {e}"))?;
        let (rx, mut url, mut code) = (lines(&mut child), String::new(), String::new());
        while child.try_wait().ok().flatten().is_none() {
            while let Ok(l) = rx.try_recv() {
                if l.starts_with("https://") && url.is_empty() {
                    url = l.clone();
                }
                if is_code(&l) {
                    code = l.clone();
                }
                if !url.is_empty() && !code.is_empty() {
                    ui.show(
                        json!({ "step": "signin", "engine": "codex", "url": url, "code": code }),
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if codex_signed_in(state) {
            Ok(())
        } else {
            Err("ChatGPT sign-in didn't finish. Try again.".into())
        }
    }

    pub fn claude_signed_in(state: &Path) -> bool {
        no_window(
            Command::new(engine_bin(state, "claude"))
                .args(["auth", "status", "--json"])
                .envs(engine_env(state, "claude")),
        )
        .stdin(Stdio::null())
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .is_some_and(|v| v["loggedIn"] == true)
    }

    fn sign_in_claude(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        if claude_signed_in(state) {
            return Ok(());
        }
        for (_, h) in engine_env(state, "claude") {
            std::fs::create_dir_all(h).ok();
        }
        let mut child = no_window(
            Command::new(engine_bin(state, "claude"))
                .args(["auth", "login"])
                .envs(engine_env(state, "claude")),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
        let (mut stdin, rx, mut url) = (child.stdin.take(), lines(&mut child), String::new());
        ui.show(json!({ "step": "signin", "engine": "claude" }));
        while child.try_wait().ok().flatten().is_none() {
            while let Ok(l) = rx.try_recv() {
                if l.starts_with("https://") && url.is_empty() {
                    url = l;
                    ui.show(json!({ "step": "signin", "engine": "claude", "url": url }));
                }
            }
            if let (Some(c), Some(i)) = (ui.pasted(), stdin.as_mut()) {
                writeln!(i, "{}", c.trim()).ok();
                i.flush().ok();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if claude_signed_in(state) {
            Ok(())
        } else {
            Err("Claude sign-in didn't finish. Try again.".into())
        }
    }

    pub struct Terminal {
        pasted: Mutex<Option<mpsc::Receiver<String>>>,
        last: Mutex<String>,
    }
    impl Terminal {
        pub fn new() -> Terminal {
            Terminal {
                pasted: Mutex::new(None),
                last: Mutex::new(String::new()),
            }
        }
    }
    impl Ui for Terminal {
        fn show(&self, v: Value) {
            let (step, mut last) = (v["step"].as_str().unwrap_or(""), self.last.lock().unwrap());
            if step == "download" {
                let tag = format!("download {}", v["label"]);
                if *last != tag {
                    eprintln!("Downloading {}…", v["label"].as_str().unwrap_or(""));
                }
                match v["total"].as_u64() {
                    Some(t) => eprint!(
                        "\r  {} of {} MB",
                        v["done"].as_u64().unwrap_or(0) >> 20,
                        t >> 20
                    ),
                    None => eprint!("\r  {} MB", v["done"].as_u64().unwrap_or(0) >> 20),
                }
                *last = tag;
                return;
            } else if last.starts_with("download") {
                eprintln!();
            }
            let line = match (step, v["engine"].as_str()) {
                ("signin", Some("codex")) if v["code"].is_string() => format!(
                    "Sign in to ChatGPT: open {} and enter {}",
                    v["url"].as_str().unwrap_or(""),
                    v["code"].as_str().unwrap_or("")
                ),
                ("signin", Some("claude")) if v["url"].is_string() => format!(
                    "Sign in to Claude: open {}\nPaste code here if prompted:",
                    v["url"].as_str().unwrap_or("")
                ),
                ("starting", _) => "Signed in. Starting Hive Server…".into(),
                ("tailscale", _) => {
                    format!("Sign in to Tailscale:\n{}", v["url"].as_str().unwrap_or(""))
                }
                _ => return,
            };
            if *last != line {
                eprintln!("{line}");
                *last = line;
            }
        }
        fn engine(&self, found: &Value) -> String {
            if let Ok(e) = std::env::var("HIVE_ENGINE") {
                return if e == "claude" { e } else { "codex".into() };
            }
            let h = |n: &str| if found[n] == true { " (signed in)" } else { "" };
            eprintln!(
                "Which AI?\n  1. ChatGPT (Codex){}\n  2. Claude (Claude Code){}",
                h("codex"),
                h("claude")
            );
            loop {
                eprint!("Type 1 or 2: ");
                let mut l = String::new();
                if std::io::stdin().read_line(&mut l).unwrap_or(0) == 0 {
                    return "codex".into();
                }
                match l.trim() {
                    "1" => return "codex".into(),
                    "2" => return "claude".into(),
                    _ => {}
                }
            }
        }
        fn pasted(&self) -> Option<String> {
            self.pasted
                .lock()
                .unwrap()
                .get_or_insert_with(|| {
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
                            if !l.trim().is_empty() {
                                tx.send(l).ok();
                            }
                        }
                    });
                    rx
                })
                .try_recv()
                .ok()
        }
    }

    const PAGE: &str = include_str!("../../product/setup.html");
    pub struct Window {
        step: Mutex<Value>,
        engine: (Mutex<Option<String>>, Condvar),
        pasted: Mutex<Option<String>>,
        token: String,
        polled: Mutex<Instant>,
    }
    impl Ui for Window {
        fn show(&self, v: Value) {
            *self.step.lock().unwrap() = v;
        }
        fn engine(&self, found: &Value) -> String {
            self.show(json!({ "step": "choose", "found": found, "joinable": joinable() }));
            let mut g = self.engine.0.lock().unwrap();
            while g.is_none() {
                g = self.engine.1.wait(g).unwrap();
            }
            g.take().unwrap()
        }
        fn pasted(&self) -> Option<String> {
            self.pasted.lock().unwrap().take()
        }
    }

    fn joinable() -> bool {
        std::env::var_os("HIVE_JOINABLE").is_some()
    }
    #[derive(Debug, PartialEq)]
    pub enum Closed {
        Done,
        Elsewhere,
    }

    pub fn window(
        state: &Path,
        install: &'static (dyn Fn(&Path) -> Result<(), String> + Sync),
        opened: &dyn Fn(&str),
    ) -> Closed {
        let ui = Arc::new(Window {
            step: Mutex::new(json!({ "step": "checking" })),
            engine: (Mutex::new(None), Condvar::new()),
            pasted: Mutex::new(None),
            token: crate::api::random(16),
            polled: Mutex::new(Instant::now()),
        });
        let (quit_tx, quit_rx) = mpsc::channel::<Closed>();
        let flow = Arc::new({
            let (ui, state) = (ui.clone(), state.to_path_buf());
            move || {
                let done = if ready(&state) {
                    #[cfg(target_os = "macos")]
                    {
                        let p = std::env::var("HOME").unwrap_or_default()
                            + "/Library/LaunchAgents/app.hive.server.plist";
                        Command::new("launchctl")
                            .args(["load", "-w", &p])
                            .output()
                            .ok();
                    }
                    Ok(dashboard())
                } else {
                    run(&state, &*ui, install)
                };
                ui.show(match done { Ok(link) => json!({ "step": "done", "dashboard": link, "os": std::env::consts::OS, "devices": crate::tailnet::address(&state), "app": joinable(), "peers": crate::tailnet::peers(&state) }), Err(e) => json!({ "step": "error", "message": e }) });
            }
        });
        {
            let f = flow.clone();
            std::thread::spawn(move || f());
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("local port")
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(0);
        let handler: Arc<dyn Fn(crate::http::Req) -> crate::http::Res + Send + Sync> = {
            let (ui, flow) = (ui.clone(), flow.clone());
            Arc::new(move |req| {
                use crate::http::Res;
                let ok = req
                    .headers
                    .get("x-hive-setup")
                    .is_some_and(|t| *t == ui.token)
                    || req.query.contains_key(&ui.token);
                match (req.method.as_str(), req.path.as_str()) {
                    ("GET", "/") => Res::new(200, "text/html; charset=utf-8", PAGE),
                    ("GET", "/icon.png") => Res::new(
                        200,
                        "image/png",
                        include_bytes!("../../product/icon.png").as_slice(),
                    ),
                    (_, _) if !ok => Res::err(403, "Forbidden"),
                    ("GET", "/step") => {
                        *ui.polled.lock().unwrap() = Instant::now();
                        Res::json(&ui.step.lock().unwrap())
                    }
                    ("POST", "/engine") => {
                        let e = req.json()["engine"].as_str().unwrap_or("codex").to_string();
                        *ui.engine.0.lock().unwrap() =
                            Some(if e == "claude" { e } else { "codex".into() });
                        ui.engine.1.notify_all();
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/paste") => {
                        *ui.pasted.lock().unwrap() = req.json()["code"].as_str().map(String::from);
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/retry") => {
                        if ui.step.lock().unwrap()["step"] == "error" {
                            ui.show(json!({ "step": "checking" }));
                            let f = flow.clone();
                            std::thread::spawn(move || f());
                        }
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/closed") => {
                        quit_tx.send(Closed::Done).ok();
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/elsewhere")
                        if joinable() && ui.step.lock().unwrap()["step"] == "choose" =>
                    {
                        quit_tx.send(Closed::Elsewhere).ok();
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/pull") if ui.step.lock().unwrap()["step"] == "done" => {
                        let j = req.json();
                        match local_server_post("/api/server/pull", "application/json", json!({ "from": j["from"].as_str().unwrap_or("").trim(), "retire": j["retire"].as_bool().unwrap_or(true) }).to_string().as_bytes()) { Ok(v) => Res::json(&v), Err(e) => Res::err(502, &e) }
                    }
                    ("POST", "/restore") if ui.step.lock().unwrap()["step"] == "done" => {
                        match local_server_post(
                            "/api/server/restore",
                            "application/x-tar",
                            &req.body,
                        ) {
                            Ok(v) => Res::json(&v),
                            Err(e) => Res::err(400, &e),
                        }
                    }
                    _ => Res::err(404, "not here"),
                }
            })
        };
        std::thread::spawn(move || crate::http::serve(&format!("127.0.0.1:{port}"), handler).ok());
        opened(&format!("http://127.0.0.1:{port}/#{}", ui.token));
        while let Ok(why) = quit_rx.recv() {
            if why == Closed::Elsewhere {
                return why;
            }
            let closed = Instant::now();
            std::thread::sleep(Duration::from_secs(4));
            if *ui.polled.lock().unwrap() < closed {
                return why;
            }
        }
        Closed::Done
    }

    fn ready(state: &Path) -> bool {
        let e = engine(state);
        engine_bin(state, &e).exists()
            && (if e == "claude" {
                claude_signed_in(state)
            } else {
                codex_signed_in(state)
            })
            && state.join("engine").exists()
            && crate::tailnet::address(state).is_some()
    }

    fn local_server_post(path: &str, ctype: &str, body: &[u8]) -> Result<Value, String> {
        let base = dashboard();
        let base = base.trim_end_matches('/');
        let login = ureq::post(&format!("{base}/api/login"))
            .timeout(Duration::from_secs(10))
            .call()
            .map_err(|e| format!("Hive Server isn't answering yet: {e}"))?;
        let cookie = login
            .header("set-cookie")
            .and_then(|c| c.split(';').next())
            .unwrap_or("")
            .to_string();
        let text = match ureq::post(&format!("{base}{path}"))
            .timeout(Duration::from_secs(300))
            .set("content-type", ctype)
            .set("cookie", &cookie)
            .send_bytes(body)
        {
            Ok(r) => r.into_string().unwrap_or_default(),
            Err(ureq::Error::Status(_, r)) => {
                let err = r.into_string().unwrap_or_default();
                return Err(serde_json::from_str::<Value>(&err)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(String::from))
                    .unwrap_or(err));
            }
            Err(e) => return Err(e.to_string()),
        };
        serde_json::from_str(&text).map_err(|_| "Unexpected response from Hive Server.".into())
    }

    pub fn dashboard() -> String {
        format!(
            "http://{}/",
            std::env::var("HIVE_ADDR").unwrap_or_else(|_| "127.0.0.1:8790".into())
        )
    }
    fn shortcut() -> String {
        let link = dashboard();
        #[cfg(windows)]
        if let Ok(ad) = std::env::var("APPDATA") {
            std::fs::write(
                Path::new(&ad).join(r"Microsoft\Windows\Start Menu\Programs\Hive.url"),
                format!("[InternetShortcut]\r\nURL={link}\r\n"),
            )
            .ok();
        }
        link
    }
}

pub mod migrate {
    use crate::db::{now, Db};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::path::{Component, Path};
    use std::process::Command;

    const MANIFEST: &str = "hive-backup.json";
    const LOCAL_SERVER: &str = "http://127.0.0.1:8790";
    const PORTABLE_FILES: &[&str] = &[
        "phone-token",
        "iphones",
        "phone-passcode",
        "orchestrator.md",
        "worker.md",
    ];
    const PORTABLE_DIRS: &[&str] = &["files", "sites", "developer-pairing"];

    fn is_portable(rel: &str) -> bool {
        !rel.is_empty()
            && !rel.contains('\0')
            && !rel.contains('\\')
            && !rel.starts_with('/')
            && !Path::new(rel)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            && (rel == MANIFEST
                || rel == "hive.db"
                || PORTABLE_FILES.contains(&rel)
                || PORTABLE_DIRS
                    .iter()
                    .any(|d| rel.starts_with(&format!("{d}/")) && rel.len() > d.len() + 1))
    }
    fn is_secret_path(rel: &str) -> bool {
        rel == "phone-token" || rel == "phone-passcode" || rel.starts_with("developer-pairing/")
    }

    pub fn export(db: &Db, state: &Path) -> Result<Vec<u8>, String> {
        let snap =
            std::env::temp_dir().join(format!("hive-snap-{}-{}.db", std::process::id(), now()));
        std::fs::remove_file(&snap).ok();
        db.vacuum_into(&snap)?;
        let db_bytes = std::fs::read(&snap).map_err(|e| format!("Couldn't read DB snapshot: {e}"));
        std::fs::remove_file(&snap).ok();
        let db_bytes = db_bytes?;
        let manifest = json!({ "format": 1, "version": hive_protocol::VERSION, "created_at": now(), "source_os": std::env::consts::OS, "source_address": crate::tailnet::address(state) });
        let mut out = Vec::with_capacity(db_bytes.len() + 65536);
        tar_append(&mut out, MANIFEST, manifest.to_string().as_bytes())?;
        tar_append(&mut out, "hive.db", &db_bytes)?;
        for name in PORTABLE_FILES {
            if let Ok(b) = std::fs::read(state.join(name)) {
                tar_append(&mut out, name, &b)?;
            }
        }
        for dir in PORTABLE_DIRS {
            let root = state.join(dir);
            if root.is_dir() {
                collect_dir(&root, dir, &mut out)?;
            }
        }
        out.resize(out.len() + 1024, 0);
        Ok(out)
    }

    fn collect_dir(dir: &Path, prefix: &str, out: &mut Vec<u8>) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let (rel, path) = (format!("{prefix}/{name}"), e.path());
            let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                collect_dir(&path, &rel, out)?;
            } else if meta.is_file() && is_portable(&rel) {
                tar_append(
                    out,
                    &rel,
                    &std::fs::read(&path).map_err(|e| format!("Couldn't read {rel}: {e}"))?,
                )?;
            }
        }
        Ok(())
    }

    pub fn restore(state: &Path, archive: &[u8]) -> Result<Value, String> {
        let entries = tar_read(archive)?;
        let manifest: Value =
            serde_json::from_slice(entries.get(MANIFEST).ok_or("Missing manifest.")?)
                .map_err(|_| "Unreadable manifest.")?;
        if manifest["format"].as_u64() != Some(1) {
            return Err("Unsupported backup format.".into());
        }
        if !entries
            .get("hive.db")
            .is_some_and(|b| b.starts_with(b"SQLite format 3\0"))
        {
            return Err("Invalid hive.db in backup.".into());
        }
        std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
        let stage = state.join(format!(".restore-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        for (rel, bytes) in &entries {
            if rel == MANIFEST {
                continue;
            }
            let dst = stage.join(rel);
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            if let Err(e) = std::fs::write(&dst, bytes) {
                std::fs::remove_dir_all(&stage).ok();
                return Err(format!("Couldn't stage {rel}: {e}"));
            }
            #[cfg(unix)]
            if is_secret_path(rel) {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600)).ok();
            }
        }
        let (db_path, db_bak) = (state.join("hive.db"), state.join("hive.db.bak"));
        std::fs::remove_file(&db_bak).ok();
        if db_path.exists() {
            std::fs::rename(&db_path, &db_bak).map_err(|e| e.to_string())?;
        }
        for suf in ["hive.db-wal", "hive.db-shm"] {
            std::fs::remove_file(state.join(suf)).ok();
        }
        if let Err(e) = std::fs::rename(stage.join("hive.db"), &db_path) {
            if db_bak.exists() {
                std::fs::rename(&db_bak, &db_path).ok();
            }
            std::fs::remove_dir_all(&stage).ok();
            return Err(format!("Couldn't install DB: {e}"));
        }
        std::fs::remove_file(&db_bak).ok();
        for name in PORTABLE_FILES {
            let (st, dst) = (stage.join(name), state.join(name));
            if st.is_file() {
                std::fs::remove_file(&dst).ok();
                std::fs::rename(&st, &dst).map_err(|e| e.to_string())?;
            }
        }
        for dir in PORTABLE_DIRS {
            let (st, dst, bak) = (
                stage.join(dir),
                state.join(dir),
                state.join(format!(".{dir}.bak")),
            );
            std::fs::remove_dir_all(&bak).ok();
            if dst.exists() {
                std::fs::rename(&dst, &bak).ok();
            }
            if st.is_dir() {
                if let Err(e) = std::fs::rename(&st, &dst) {
                    if bak.exists() {
                        std::fs::rename(&bak, &dst).ok();
                    }
                    std::fs::remove_dir_all(&stage).ok();
                    return Err(e.to_string());
                }
            }
            std::fs::remove_dir_all(&bak).ok();
        }
        std::fs::remove_dir_all(&stage).ok();
        Ok(
            json!({ "ok": true, "entries": entries.len().saturating_sub(1), "source_os": manifest["source_os"], "source_address": manifest["source_address"] }),
        )
    }

    pub fn export_file(state: &Path, dest: &Path) -> Result<(), String> {
        let db_path = state.join("hive.db");
        if !db_path.exists() {
            return Err(format!("No Hive database in {}.", state.display()));
        }
        let bytes = export(&Db::open(&db_path.to_string_lossy()), state)?;
        if let Some(p) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        crate::private(dest, &bytes);
        Ok(())
    }
    pub fn import_file(state: &Path, src: &Path) -> Result<Value, String> {
        restore(
            state,
            &std::fs::read(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))?,
        )
    }

    pub fn handoff_local_node(conf_path: &Path, moved_to: Option<&str>) -> bool {
        let Ok(mut v) = std::fs::read_to_string(conf_path)
            .ok()
            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
            .ok_or(())
        else {
            return false;
        };
        if v["server"].as_str().map(|s| s.trim_end_matches('/')) != Some(LOCAL_SERVER) {
            return false;
        }
        v["server"] = json!(moved_to
            .map(|s| s.trim().trim_end_matches('/'))
            .filter(|s| !s.is_empty())
            .unwrap_or("auto"));
        std::fs::write(conf_path, v.to_string()).is_ok()
    }

    pub fn retire(state: &Path, moved_to: Option<&str>, exit_after: bool) -> Result<(), String> {
        handoff_local_node(&hive_protocol::conf_path("node"), moved_to);
        if let Some(dest) = moved_to.map(str::trim).filter(|s| !s.is_empty()) {
            std::fs::write(state.join("moved-to"), dest).ok();
        }
        #[cfg(target_os = "macos")]
        {
            std::fs::remove_file(
                std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default())
                    .join("Library/LaunchAgents/app.hive.server.plist"),
            )
            .ok();
            let uid = Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if !uid.is_empty() {
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        &format!(
                            "{}launchctl bootout gui/{uid}/app.hive.server >/dev/null 2>&1 || true",
                            if exit_after { "sleep 1; " } else { "" }
                        ),
                    ])
                    .spawn();
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            Command::new("reg")
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "Hive server",
                    "/f",
                ])
                .creation_flags(0x0800_0000)
                .output()
                .ok();
        }
        #[cfg(target_os = "linux")]
        {
            let _ = Command::new("sh")
                .args([
                    "-c",
                    if exit_after {
                        "sleep 1; systemctl disable --now hive-server >/dev/null 2>&1 || true"
                    } else {
                        "systemctl disable --now hive-server >/dev/null 2>&1 || true"
                    },
                ])
                .spawn();
        }
        if exit_after {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1200));
                std::process::exit(0);
            });
        }
        Ok(())
    }

    pub fn schedule_restart() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(700));
            #[cfg(windows)]
            if let Ok(exe) = std::env::current_exe() {
                use std::os::windows::process::CommandExt;
                Command::new("cmd")
                    .args([
                        "/C",
                        &format!(
                            "timeout /t 1 /nobreak >nul & start \"\" \"{}\" run",
                            exe.display()
                        ),
                    ])
                    .creation_flags(0x0800_0000)
                    .spawn()
                    .ok();
            }
            std::process::exit(0);
        });
    }

    fn tar_append(out: &mut Vec<u8>, name: &str, data: &[u8]) -> Result<(), String> {
        let mut h = [0u8; 512];
        let (prefix, short) = if name.len() <= 100 {
            ("", name)
        } else {
            name.char_indices()
                .find(|&(i, c)| c == '/' && i <= 155 && name.len() - i - 1 <= 100)
                .map(|(i, _)| (&name[..i], &name[i + 1..]))
                .ok_or_else(|| format!("Path too long: {name}"))?
        };
        h[..short.len()].copy_from_slice(short.as_bytes());
        h[100..124].copy_from_slice(b"0000644\00000000\00000000\0");
        let sz = format!("{:011o}\0", data.len());
        if sz.len() != 12 {
            return Err(format!("{name} too large"));
        }
        h[124..136].copy_from_slice(sz.as_bytes());
        h[136..157].copy_from_slice(b"00000000000\0        0");
        h[257..265].copy_from_slice(b"ustar\000");
        if !prefix.is_empty() {
            h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        }
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        out.resize(out.len() + (512 - (data.len() % 512)) % 512, 0);
        Ok(())
    }

    fn tar_read(buf: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
        if buf.len() < 1024 || buf.len() % 512 != 0 {
            return Err("Not a valid tar archive.".into());
        }
        let cstr = |b: &[u8]| {
            std::str::from_utf8(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
                .map(String::from)
                .map_err(|_| "Invalid UTF-8 path.".to_string())
        };
        let oct = |b: &[u8]| -> Result<u64, String> {
            let s = std::str::from_utf8(b)
                .map_err(|_| "Bad octal.")?
                .trim_matches(|c| c == '\0' || c == ' ');
            if s.is_empty() {
                Ok(0)
            } else {
                u64::from_str_radix(s, 8).map_err(|_| "Bad octal.".into())
            }
        };
        let (mut entries, mut pos) = (HashMap::new(), 0);
        while pos + 512 <= buf.len() {
            let hdr = &buf[pos..pos + 512];
            pos += 512;
            if hdr.iter().all(|&b| b == 0) {
                break;
            }
            let (want, got) = (
                oct(&hdr[148..156])?,
                hdr.iter()
                    .enumerate()
                    .map(|(i, &b)| {
                        if (148..156).contains(&i) {
                            b' ' as u32
                        } else {
                            b as u32
                        }
                    })
                    .sum::<u32>(),
            );
            if got as u64 != want {
                return Err("Corrupt backup (bad checksum).".into());
            }
            let (name, pre, size) = (
                cstr(&hdr[0..100])?,
                cstr(&hdr[345..500])?,
                oct(&hdr[124..136])? as usize,
            );
            let (full, blocks) = (
                if pre.is_empty() {
                    name
                } else {
                    format!("{pre}/{name}")
                },
                size.div_ceil(512) * 512,
            );
            if pos + blocks > buf.len() {
                return Err("Truncated backup.".into());
            }
            let data = buf[pos..pos + size].to_vec();
            pos += blocks;
            if hdr[156] == b'5' {
                continue;
            }
            if hdr[156] != b'0' && hdr[156] != 0 {
                return Err(format!("Unsupported entry ({full})."));
            }
            if !is_portable(&full) {
                return Err(format!("Disallowed path: {full}"));
            }
            entries.insert(full, data);
        }
        Ok(entries)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::path::PathBuf;
        fn tmp(label: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!(
                "hive-migrate-{label}-{}-{}",
                std::process::id(),
                now()
            ));
            std::fs::remove_dir_all(&d).ok();
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        #[test]
        fn export_and_restore_roundtrip_preserves_state_and_skips_machine_files() {
            let (src, dst) = (tmp("src"), tmp("dst"));
            let db = Db::open(&src.join("hive.db").to_string_lossy());
            db.run(
                "insert into rules(text, quote, scope, at) values('Stay lean', 'Stay lean', '', 1)",
                &[],
            );
            db.run(
                "insert into tokens(hash, node, at) values('abc123', 'mac:Laptop', 1)",
                &[],
            );
            for d in [
                "files",
                "sites/demo/sub",
                "developer-pairing",
                "bin",
                "tailscale",
            ] {
                std::fs::create_dir_all(src.join(d)).unwrap();
            }
            for (p, b) in [
                ("files/1-note.txt", b"hello world" as &[u8]),
                ("sites/demo/sub/index.html", b"<h1>hi</h1>"),
                ("developer-pairing/dev1.plist", b"plist"),
                ("phone-token", b"phone-secret-token"),
                ("iphones", b"00008110-AAA\n"),
                ("orchestrator.md", b"custom prompt"),
                ("bin/hive-server", b"binary"),
                ("engine", b"claude"),
                ("tailscale/tailscaled.state", b"secret-wg-key"),
            ] {
                std::fs::write(src.join(p), b).unwrap();
            }
            std::fs::create_dir_all(dst.join("tailscale")).unwrap();
            std::fs::write(dst.join("engine"), b"codex").unwrap();
            std::fs::write(dst.join("tailscale/tailscaled.state"), b"dst-wg-key").unwrap();
            let archive = export(&db, &src).unwrap();
            assert_eq!(restore(&dst, &archive).unwrap()["ok"], true);
            let restored = Db::open(&dst.join("hive.db").to_string_lossy());
            assert_eq!(
                (
                    restored.get("select text from rules", &[]).unwrap()["text"].clone(),
                    restored
                        .get("select node from tokens where hash='abc123'", &[])
                        .unwrap()["node"]
                        .clone()
                ),
                (json!("Stay lean"), json!("mac:Laptop"))
            );
            for (p, b) in [
                ("files/1-note.txt", b"hello world" as &[u8]),
                ("sites/demo/sub/index.html", b"<h1>hi</h1>"),
                ("developer-pairing/dev1.plist", b"plist"),
                ("phone-token", b"phone-secret-token"),
                ("iphones", b"00008110-AAA\n"),
                ("orchestrator.md", b"custom prompt"),
            ] {
                assert_eq!(std::fs::read(dst.join(p)).unwrap(), b);
            }
            assert!(
                !dst.join("bin/hive-server").exists()
                    && std::fs::read(dst.join("engine")).unwrap() == b"codex"
                    && std::fs::read(dst.join("tailscale/tailscaled.state")).unwrap()
                        == b"dst-wg-key"
            );
            std::fs::remove_dir_all(&src).ok();
            std::fs::remove_dir_all(&dst).ok();
        }
        #[test]
        fn rejects_traversal_and_invalid_archives() {
            let dst = tmp("reject");
            let mut bad = Vec::new();
            tar_append(&mut bad, "../escape.txt", b"nope").unwrap();
            bad.resize(bad.len() + 1024, 0);
            assert!(restore(&dst, &bad).is_err() && !dst.join("hive.db").exists());
            let mut bad_db = Vec::new();
            tar_append(&mut bad_db, MANIFEST, br#"{"format":1}"#).unwrap();
            tar_append(&mut bad_db, "hive.db", b"not sqlite").unwrap();
            bad_db.resize(bad_db.len() + 1024, 0);
            assert!(restore(&dst, &bad_db).is_err());
            std::fs::remove_dir_all(&dst).ok();
        }
    }
}
