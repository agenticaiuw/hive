//! Hive server library: orchestration, SQLite state, HTTP/MCP API, and Tailscale transport.
mod api;
mod db;
mod hive;
mod vm;
pub use api::{random, sessions, tools};
pub use db::{memory, ops};
pub use hive::{claude, codex, planner};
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
    let engine = match std::fs::read_to_string(c.state.join("engine"))
        .unwrap_or_default()
        .trim()
    {
        "claude" => {
            let exe = setup::engine_bin(&c.state, "claude");
            if !exe.exists() {
                return Err(format!(
                    "Claude Code missing at {}; run hive-server to set up.",
                    exe.display()
                ));
            }
            hive::Engine::Claude {
                cmd: exe.to_string_lossy().into(),
                env: setup::engine_env(&c.state, "claude"),
            }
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
    let handler: Arc<dyn Fn(http::Req) -> http::Res + Send + Sync> =
        Arc::new(move |req| api::handle(&h, req));
    tailnet::start(c.state.clone(), c.addr.clone());
    let addr = c.addr;
    std::thread::spawn(move || http::serve(&addr, handler).expect("listen"));
    if c.state.join("phone-token").exists() {
        hive.start_phone();
    }
    Ok(std::thread::spawn(move || hive.run()))
}

#[cfg(target_os = "macos")]
pub mod menubar {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar,
        NSVariableStatusItemLength, NSWorkspace,
    };
    use objc2_foundation::{NSData, NSSize, NSString, NSURL};

    unsafe extern "C" {
        fn getuid() -> u32;
    }

    define_class!(
        #[unsafe(super(NSObject))] #[thread_kind = MainThreadOnly] #[name = "HiveServerMenu"]
        struct Menu;
        impl Menu {
            #[unsafe(method(dashboard:))]
            fn dashboard(&self, _: Option<&AnyObject>) { if let Some(u) = NSURL::URLWithString(&NSString::from_str(&crate::setup::dashboard())) { NSWorkspace::sharedWorkspace().openURL(&u); } }
            #[unsafe(method(quit:))]
            fn quit(&self, _: Option<&AnyObject>) { std::process::Command::new("launchctl").args(["bootout", &format!("gui/{}/app.hive.server", unsafe { getuid() })]).status().ok(); std::process::exit(0); }
        }
    );

    pub fn run() -> ! {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let target: Retained<Menu> = unsafe { msg_send![Menu::alloc(mtm), init] };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let (Some(btn), Some(img)) = (
            item.button(mtm),
            NSImage::initWithData(
                NSImage::alloc(),
                &NSData::with_bytes(include_bytes!("../../product/icon.png")),
            ),
        ) {
            img.setSize(NSSize::new(18.0, 18.0));
            btn.setImage(Some(&img));
        }
        let menu = NSMenu::new(mtm);
        for (t, act, k) in [
            ("Hive Server is running", None, ""),
            ("Open Dashboard", Some(sel!(dashboard:)), "d"),
            ("Quit Hive Server", Some(sel!(quit:)), "q"),
        ] {
            let i = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(t),
                    act,
                    &NSString::from_str(k),
                )
            };
            if act.is_some() {
                unsafe { i.setTarget(Some(&target)) };
            }
            menu.addItem(&i);
        }
        item.setMenu(Some(&menu));
        std::mem::forget((item, target));
        app.run();
        std::process::exit(0)
    }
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
            self.headers.get("cookie")?.split(';').find_map(|c| {
                c.trim()
                    .split_once('=')
                    .and_then(|(k, v)| (k == name).then(|| v.into()))
            })
        }
    }

    impl Res {
        pub fn new(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Res {
            Res {
                status,
                ctype: ctype.into(),
                headers: vec![],
                body: body.into(),
                upgrade: None,
            }
        }
        pub fn json(value: &serde_json::Value) -> Res {
            Res::new(200, "application/json", value.to_string())
        }
        pub fn err(status: u16, message: &str) -> Res {
            Res::new(
                status,
                "application/json",
                serde_json::json!({ "error": message }).to_string(),
            )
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
                b'%' if i + 2 < b.len() => match u8::from_str_radix(
                    std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"),
                    16,
                ) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                },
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
        let (method, target, mut headers) = (
            parts.next()?.to_string(),
            parts.next()?.to_string(),
            HashMap::<String, String>::new(),
        );
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 || h.trim_end().is_empty() {
                break;
            }
            if let Some((k, v)) = h.trim_end().split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().into());
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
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
        Some(Req {
            method,
            path: decode(path),
            query,
            headers,
            body,
            peer: String::new(),
        })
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

    pub fn serve(
        addr: &str,
        handler: Arc<dyn Fn(Req) -> Res + Send + Sync>,
    ) -> std::io::Result<()> {
        for stream in TcpListener::bind(addr)?.incoming().flatten() {
            let handler = handler.clone();
            stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut res = match parse(&mut stream, 512 << 20) {
                    Some(mut req) => {
                        req.peer = stream
                            .peer_addr()
                            .map(|a| a.ip().to_string())
                            .unwrap_or_default();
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
    use std::io::{BufRead, BufReader, Read};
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
        status(state)["error"]
            .as_str()
            .map(|e| format!("Tailscale couldn't start: {e}"))
    }
    pub fn get(state: &Path, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        crate::setup::fetch(
            &state.join("bin"),
            "hive-tailnet",
            &format!(
                "{}/{}",
                hive_protocol::RELEASES,
                hive_protocol::tailnet_asset()
            ),
            None,
            progress,
        )
    }
    fn note(state: &Path, v: &Value) {
        crate::private(&state.join("tailnet.json"), v.to_string());
    }
    fn ctl(state: &Path) -> Option<(String, String)> {
        let v = status(state);
        Some((v["ctl"].as_str()?.into(), v["ctl_token"].as_str()?.into()))
    }

    pub fn start(state: PathBuf, addr: String) {
        std::thread::spawn(move || loop {
            let (exe, stamp) = (
                crate::setup::exe(&state.join("bin"), "hive-tailnet"),
                state.join("bin/hive-tailnet.version"),
            );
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
                    for l in BufReader::new(child.stdout.take().unwrap())
                        .lines()
                        .map_while(Result::ok)
                    {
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

    pub fn peers(state: &Path) -> Vec<String> {
        let Some((base, tok)) = ctl(state) else {
            return vec![];
        };
        ureq::get(&format!("{base}/peers"))
            .set("authorization", &format!("Bearer {tok}"))
            .timeout(Duration::from_secs(12))
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
            .and_then(|b| serde_json::from_str(&b).ok())
            .unwrap_or_default()
    }

    pub fn pull_backup(state: &Path, from: &str) -> Result<Vec<u8>, String> {
        let (base, tok) = ctl(state).ok_or("Tailscale isn't ready yet; try again in a moment.")?;
        let r = ureq::get(&format!("{base}/backup"))
            .query("from", from)
            .set("authorization", &format!("Bearer {tok}"))
            .timeout(Duration::from_secs(300))
            .call()
            .map_err(|e| format!("Couldn't copy Hive from {from}: {e}"))?;
        let mut bytes = Vec::new();
        r.into_reader()
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Backup transfer interrupted: {e}"))?;
        Ok(bytes)
    }

    pub fn retire_peer(state: &Path, target: &str, moved_to: Option<&str>) -> Result<(), String> {
        let (base, tok) = ctl(state).ok_or("Tailscale isn't ready yet.")?;
        ureq::post(&format!("{base}/retire"))
            .query("target", target)
            .set("authorization", &format!("Bearer {tok}"))
            .set("content-type", "application/json")
            .timeout(Duration::from_secs(20))
            .send_string(&json!({ "moved_to": moved_to.unwrap_or("") }).to_string())
            .map_err(|e| format!("Couldn't stop the old server at {target}: {e}"))?;
        Ok(())
    }
}

mod workspace {
    use crate::{args, hive::Hive};
    use hive_protocol::str_val as s;
    use serde_json::{json, Value};
    use std::path::{Component, Path};
    use std::process::Command;
    use std::sync::Arc;

    fn sh_q(x: &str) -> String {
        format!("'{}'", x.replace('\'', "'\\''"))
    }

    fn safe_rel(p: &str) -> Result<&str, String> {
        let p = p.trim();
        if p.is_empty()
            || p.starts_with('/')
            || p.contains('\0')
            || Path::new(p)
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            Err("Invalid relative file path.".into())
        } else {
            Ok(p)
        }
    }

    fn run_cmd(
        hive: &Arc<Hive>,
        node_id: &str,
        cwd: &str,
        cmd: &str,
        secs: u64,
    ) -> Result<String, String> {
        let full = format!("cd {} && {}", sh_q(cwd), cmd);
        if node_id.is_empty() || node_id == "server" || node_id == "vm" {
            let o = Command::new("/bin/sh")
                .args(["-lc", &full])
                .output()
                .map_err(|e| e.to_string())?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            return if o.status.success() {
                Ok(text)
            } else {
                Err(if text.trim().is_empty() {
                    format!("exit {}", o.status)
                } else {
                    text
                })
            };
        }
        let node = hive
            .db
            .get("select * from nodes where id=?", args!(node_id))
            .or_else(|| {
                hive.db.get(
                    "select * from nodes where kind=? order by seen desc limit 1",
                    args!(node_id),
                )
            })
            .ok_or_else(|| format!("Device {node_id} not found."))?;
        let tool = match s(&node["kind"]).as_str() {
            "mac" => "mac_shell",
            "windows" => "windows_shell",
            k => return Err(format!("{k} has no shell.")),
        };
        let v = hive.call_node(&node, tool, &json!({ "command": full }), 0, secs)?;
        Ok(v.as_str()
            .map(String::from)
            .unwrap_or_else(|| v.to_string()))
    }

    pub fn parse_status(raw: &str) -> Value {
        let (mut branch, mut changes) = (String::new(), Vec::new());
        for l in raw.lines() {
            if let Some(b) = l.strip_prefix("## ") {
                branch = b.split("...").next().unwrap_or(b).trim().into();
            } else if l.len() >= 4 {
                changes.push(json!({ "code": l[..2].trim(), "path": l[3..].trim() }));
            }
        }
        json!({ "branch": branch, "changes": changes })
    }

    pub fn handle(hive: &Arc<Hive>, b: &Value) -> Result<Value, String> {
        let proj = (!s(&b["project"]).is_empty())
            .then(|| {
                hive.db.get(
                    "select * from projects where slug=?",
                    args!(s(&b["project"])),
                )
            })
            .flatten();
        let cwd = [
            s(&b["path"]),
            proj.as_ref().map(|r| s(&r["path"])).unwrap_or_default(),
            hive.repo
                .as_ref()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".into()),
        ]
        .into_iter()
        .find(|p| !p.trim().is_empty())
        .unwrap_or_else(|| ".".into());
        let node = if !s(&b["node"]).trim().is_empty() {
            s(&b["node"])
        } else {
            proj.as_ref().map(|r| s(&r["node"])).unwrap_or_default()
        };
        match s(&b["action"]).as_str() {
            "status" => {
                let mut v = parse_status(&run_cmd(
                    hive,
                    &node,
                    &cwd,
                    "git status --porcelain=v1 -b 2>&1 || true",
                    20,
                )?);
                let br = run_cmd(
                    hive,
                    &node,
                    &cwd,
                    "git branch --format='%(refname:short)' 2>/dev/null || true",
                    15,
                )
                .unwrap_or_default();
                v["branches"] = json!(br
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>());
                v["cwd"] = json!(cwd);
                v["node"] = json!(node);
                Ok(v)
            }
            "diff" => {
                let file = s(&b["file"]);
                let cmd = if file.trim().is_empty() {
                    "git diff --no-color --stat && echo '---DIFF---' && git diff --no-color | head -c 120000".into()
                } else {
                    let q = sh_q(safe_rel(&file)?);
                    format!("d=$(git diff --no-color HEAD -- {q} 2>/dev/null); if [ -n \"$d\" ]; then printf '%s' \"$d\"; else sed -n '1,300p' {q} 2>/dev/null | sed 's/^/+ /'; fi | head -c 120000")
                };
                Ok(
                    json!({ "diff": run_cmd(hive, &node, &cwd, &cmd, 25)?, "file": file, "cwd": cwd }),
                )
            }
            "files" => {
                let raw = run_cmd(hive, &node, &cwd, "(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' -not -path './node_modules/*' | sed 's|^./||') | head -n 600", 20)?;
                Ok(
                    json!({ "files": raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>(), "cwd": cwd }),
                )
            }
            "read" => {
                let f = s(&b["file"]);
                let rel = safe_rel(&f)?;
                Ok(
                    json!({ "file": rel, "content": run_cmd(hive, &node, &cwd, &format!("head -c 100000 {}", sh_q(rel)), 15)? }),
                )
            }
            "git" => {
                let op = s(&b["op"]);
                let cmd = match op.as_str() {
                    "commit" => {
                        let m = s(&b["message"]);
                        if m.trim().is_empty() {
                            return Err("Enter a commit message.".into());
                        }
                        format!("git add -A && git commit -m {}", sh_q(m.trim()))
                    }
                    "push" => "git push".into(),
                    "pull" => "git pull --rebase".into(),
                    "checkout" => {
                        let br = s(&b["branch"]);
                        if br.trim().is_empty() {
                            return Err("Give a branch name.".into());
                        }
                        format!(
                            "git checkout {}{}",
                            if b["create"] == true { "-b " } else { "" },
                            sh_q(br.trim())
                        )
                    }
                    "revert" => {
                        let q = sh_q(safe_rel(&s(&b["file"]))?);
                        format!("git checkout -- {q} 2>/dev/null || rm -f {q}")
                    }
                    "pr" => {
                        let t = s(&b["title"]);
                        if t.trim().is_empty() {
                            "gh pr create --draft --fill".into()
                        } else {
                            format!("gh pr create --draft --title {} --body ''", sh_q(t.trim()))
                        }
                    }
                    _ => return Err(format!("Unknown git op '{op}'.")),
                };
                Ok(json!({ "ok": true, "op": op, "output": run_cmd(hive, &node, &cwd, &cmd, 60)? }))
            }
            "exec" => {
                let cmd = s(&b["command"]);
                if cmd.trim().is_empty() {
                    return Err("Enter a command.".into());
                }
                match run_cmd(hive, &node, &cwd, cmd.trim(), 90) {
                    Ok(o) => Ok(json!({"ok":true,"output":o,"cwd":cwd})),
                    Err(o) => Ok(json!({"ok":false,"output":o,"cwd":cwd})),
                }
            }
            a => Err(format!("Unknown workspace action '{a}'.")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parses_porcelain_status_and_blocks_traversal() {
            let st = parse_status(
                "## main...origin/main [ahead 1]\n M cloud/server/src/api.rs\n?? new.txt\n",
            );
            assert_eq!(st["branch"], "main");
            assert_eq!(st["changes"].as_array().unwrap().len(), 2);
            assert_eq!(st["changes"][0]["path"], "cloud/server/src/api.rs");
            assert!(safe_rel("../etc/passwd").is_err());
            assert!(safe_rel("/etc/passwd").is_err());
            assert_eq!(
                safe_rel("cloud/server/src/api.rs").unwrap(),
                "cloud/server/src/api.rs"
            );
        }
    }
}
