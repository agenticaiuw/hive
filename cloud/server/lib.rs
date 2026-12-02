//! Hive server library: orchestration, SQLite state, HTTP/MCP API, and Tailscale transport.
mod api;
mod db;
mod hive;
mod vm;
pub use api::{random, tools};
pub use db::{memory, ops};
pub use hive::planner;
pub use vm::{cred, migrate, setup};

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Config {
    pub state: PathBuf,
    pub addr: String,
    pub repo: Option<PathBuf>,
}

pub(crate) fn private(file: &Path, text: impl AsRef<[u8]>) {
    std::fs::write(file, text).ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).ok();
    }
}

pub fn setup(state: &Path, _say: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let ui = setup::Terminal::new();
    let codex = if state.join("engine-bin").exists() {
        setup::engine_bin(state, "codex")
    } else {
        setup::get_codex(state, &ui)?
    };
    setup::sign_in_codex(state, &ui)?;
    Ok(codex)
}

pub fn start(c: Config, say: &dyn Fn(&str)) -> Result<std::thread::JoinHandle<()>, String> {
    let engine = match std::fs::read_to_string(c.state.join("engine")).unwrap_or_default().trim() {
        "claude" => {
            let exe = setup::engine_bin(&c.state, "claude");
            if !exe.exists() {
                return Err(format!("Claude Code missing at {}; run hive-server to set up.", exe.display()));
            }
            hive::Engine::Claude { cmd: exe.to_string_lossy().into(), env: setup::engine_env(&c.state, "claude") }
        }
        _ => hive::Engine::Codex {
            cmd: setup(&c.state, say)?.to_string_lossy().into(),
            env: setup::engine_env(&c.state, "codex"),
        },
    };
    if c.repo.is_none() {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
            let want = ureq::get(&format!("{}/version", hive_protocol::RELEASES))
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .unwrap_or_default();
            let (want, have) = (want.trim(), hive_protocol::VERSION);
            if want.len() >= 7 && !want.starts_with(have) && !have.starts_with(want) {
                if let Err(e) = hive_protocol::download("hive-server", want) {
                    eprintln!("update to {want}: {e}");
                }
            }
        });
    }
    say("Starting your Hive…");
    let db = db::Db::open(&c.state.join("hive.db").to_string_lossy());
    let hive = hive::Hive::new(
        db,
        c.state.clone(),
        c.repo,
        engine,
        hive_protocol::VERSION.into(),
        format!("http://{}", c.addr),
    );
    let h = hive.clone();
    let handler: Arc<dyn Fn(http::Req) -> http::Res + Send + Sync> = Arc::new(move |req| api::handle(&h, req));
    tailnet::start(c.state.clone(), c.addr.clone());
    let addr = c.addr;
    std::thread::spawn(move || http::serve(&addr, handler).expect("listen"));
    if c.state.join("phone-token").exists() {
        hive.start_phone();
    }
    Ok(std::thread::spawn(move || hive.run()))
}

mod http {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::time::Duration;

    pub struct Req {
        pub method: String,
        pub path: String,
        pub query: HashMap<String, String>,
        pub headers: HashMap<String, String>,
        pub body: Vec<u8>,
        pub peer: String,
    }
    pub struct Res {
        pub status: u16,
        pub ctype: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        pub upgrade: Option<Box<dyn FnOnce(TcpStream) + Send>>,
    }

    impl Req {
        pub fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
        }
        pub fn q(&self, key: &str) -> &str {
            self.query.get(key).map(String::as_str).unwrap_or("")
        }
        pub fn cookie(&self, name: &str) -> Option<String> {
            self.headers
                .get("cookie")?
                .split(';')
                .find_map(|c| c.trim().split_once('=').and_then(|(k, v)| (k == name).then(|| v.into())))
        }
    }

    impl Res {
        pub fn new(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Res {
            Res { status, ctype: ctype.into(), headers: vec![], body: body.into(), upgrade: None }
        }
        pub fn json(value: &serde_json::Value) -> Res {
            Res::new(200, "application/json", value.to_string())
        }
        pub fn err(status: u16, message: &str) -> Res {
            Res::new(status, "application/json", serde_json::json!({ "error": message }).to_string())
        }
        pub fn header(mut self, k: &str, v: &str) -> Res {
            self.headers.push((k.into(), v.into()));
            self
        }
    }

    pub fn decode(s: &str) -> String {
        let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                        Ok(v) => {
                            out.push(v);
                            i += 2;
                        }
                        Err(_) => out.push(b'%'),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn parse(stream: &mut impl Read, max_body: usize) -> Option<Req> {
        let (mut r, mut line) = (BufReader::new(stream), String::new());
        r.read_line(&mut line).ok()?;
        let mut parts = line.split_whitespace();
        let (method, target, mut headers) =
            (parts.next()?.to_string(), parts.next()?.to_string(), HashMap::<String, String>::new());
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 || h.trim_end().is_empty() {
                break;
            }
            if let Some((k, v)) = h.trim_end().split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().into());
            }
        }
        let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        if len > max_body {
            return None;
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).ok()?;
        let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
        let query = qs
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (decode(k), decode(v))
            })
            .collect();
        Some(Req { method, path: decode(path), query, headers, body, peer: String::new() })
    }

    fn write(stream: &mut impl Write, res: &Res) -> std::io::Result<()> {
        let reason = match res.status {
            200 => "OK",
            202 => "Accepted",
            204 => "No Content",
            302 => "Found",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            410 => "Gone",
            413 => "Too Large",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let mut head = if res.status == 101 {
            "HTTP/1.1 101 Switching Protocols\r\n".into()
        } else {
            format!("HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", res.status, res.ctype, res.body.len())
        };
        for (k, v) in &res.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&res.body)?;
        stream.flush()
    }

    pub fn serve(addr: &str, handler: Arc<dyn Fn(Req) -> Res + Send + Sync>) -> std::io::Result<()> {
        for stream in TcpListener::bind(addr)?.incoming().flatten() {
            let handler = handler.clone();
            stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut res = match parse(&mut stream, 512 << 20) {
                    Some(mut req) => {
                        req.peer = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
                        handler(req)
                    }
                    None => Res::err(400, "bad request"),
                };
                if write(&mut stream, &res).is_ok() {
                    if let Some(up) = res.upgrade.take() {
                        up(stream);
                    }
                }
            });
        }
        Ok(())
    }
}

pub mod tailnet {
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    pub fn status(state: &Path) -> Value {
        std::fs::read(state.join("tailnet.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(json!({}))
    }
    pub fn address(state: &Path) -> Option<String> {
        status(state)["address"].as_str().map(String::from)
    }
    pub fn why(state: &Path) -> Option<String> {
        status(state)["error"].as_str().map(|e| format!("Tailscale couldn't start: {e}"))
    }
    pub fn get(state: &Path, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        crate::setup::fetch(
            &state.join("bin"),
            "hive-tailnet",
            &format!("{}/{}", hive_protocol::RELEASES, hive_protocol::tailnet_asset()),
            None,
            progress,
        )
    }
    fn note(state: &Path, v: &Value) {
        crate::private(&state.join("tailnet.json"), v.to_string());
    }

    pub fn start(state: PathBuf, addr: String) {
        std::thread::spawn(move || loop {
            let (exe, stamp) =
                (crate::setup::exe(&state.join("bin"), "hive-tailnet"), state.join("bin/hive-tailnet.version"));
            if std::fs::read_to_string(&stamp).unwrap_or_default() != hive_protocol::VERSION {
                std::fs::remove_file(&exe).ok();
                if get(&state, &|_, _| {}).is_ok() {
                    std::fs::write(&stamp, hive_protocol::VERSION).ok();
                }
            }
            if !exe.exists() {
                if let Err(e) = get(&state, &|_, _| {}) {
                    note(&state, &json!({ "error": e }));
                }
            }
            let mut c = Command::new(&exe);
            c.args(["serve", "--name", "hive", "--to", &addr])
                .arg("--state")
                .arg(state.join("tailscale"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(0x0800_0000);
            }
            match c.spawn() {
                Ok(mut child) => {
                    let _keep = child.stdin.take();
                    for l in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
                        if let Ok(v) = serde_json::from_str::<Value>(&l) {
                            if let Some(u) = v["login"].as_str() {
                                eprintln!("Sign in to Tailscale to reach this Hive Server: {u}");
                            }
                            note(&state, &v);
                        }
                    }
                    child.wait().ok();
                }
                Err(e) => note(&state, &json!({ "error": e.to_string() })),
            }
            std::thread::sleep(Duration::from_secs(5));
        });
    }
}
