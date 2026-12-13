//! Shared Hive node protocol: HTTP client, Iroh P2P transport, device loop, auto-update, Base64, and MCP JSON-RPC.
pub mod p2p;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("HIVE_GIT");
pub const DEVICES: &str = env!("HIVE_DEVICES");
pub const RELEASES: &str = "https://github.com/agenticaiuw/hive/releases/download/latest";

pub fn release(name: &str) -> Result<ureq::Response, String> {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(60))
        .build()
        .get(&format!("{RELEASES}/{name}"))
        .call()
        .map_err(|e| e.to_string())
}

pub struct Conf {
    pub server: String,
    pub token: String,
    pub id: String,
}
pub struct Node {
    pub kind: &'static str,
    pub name: String,
    pub notes: String,
    pub tools: Vec<Value>,
    pub package: &'static str,
}

pub fn conf_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
        .join(".config/hive")
        .join(format!("{name}.json"))
}

pub fn load(name: &str) -> Option<Conf> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(conf_path(name)).ok()?).ok()?;
    Some(Conf {
        server: v["server"].as_str()?.trim_end_matches('/').into(),
        token: v["token"].as_str()?.into(),
        id: v["id"].as_str()?.into(),
    })
}

pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

pub fn normalize_host(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or(host).trim_start_matches('[') } else { host.split(':').next().unwrap_or(host) };
    host.trim_start_matches("www.").trim().into()
}

pub fn normalize_rel_path(raw: &str) -> String {
    let stripped = raw.trim().strip_prefix("file ").unwrap_or(raw.trim()).replace('\\', "/");
    let abs = stripped.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in stripped.split('/') {
        match seg {
            "" | "." => {}
            ".." => { if parts.last().is_some_and(|p| *p != "..") { parts.pop(); } else if !abs { parts.push(".."); } }
            other => parts.push(other),
        }
    }
    if abs { format!("/{}", parts.join("/")) } else { parts.join("/") }
}

pub fn run_timed_cmd(mut cmd: std::process::Command, timeout_secs: u64) -> Result<(bool, String, String), String> {
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_t = std::thread::spawn(move || { let mut b = Vec::new(); if let Some(mut r) = out_pipe.take() { let _ = r.read_to_end(&mut b); } b });
    let err_t = std::thread::spawn(move || { let mut b = Vec::new(); if let Some(mut r) = err_pipe.take() { let _ = r.read_to_end(&mut b); } b });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill(); let _ = child.wait();
                return Err(format!("timed out after {timeout_secs}s"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).into_owned();
    Ok((status.success(), out, err))
}

pub fn call(c: &Conf, method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<(u16, Value), String> {
    let req = ureq::request(method, &format!("{}{path}", c.server))
        .timeout(Duration::from_secs(secs))
        .set("authorization", &format!("Bearer {}", c.token));
    let res = match body {
        Some(b) => req.set("content-type", "application/json").send_string(&b.to_string()),
        None => req.call(),
    };
    let parse = |r: ureq::Response| {
        (r.status(), serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or(Value::Null))
    };
    match res {
        Ok(r) => Ok(parse(r)),
        Err(ureq::Error::Status(_, r)) => Ok(parse(r)),
        Err(e) => Err(e.to_string()),
    }
}

const HIVE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#fad973"/><stop offset="100%" stop-color="#d4931d"/></linearGradient></defs><rect width="64" height="64" rx="14" fill="#1b1713"/><polygon points="21,14 43,14 53,32 43,50 21,50 11,32" fill="url(#g)" stroke="url(#g)" stroke-width="4" stroke-linejoin="round"/><path d="M27 16h13" stroke="#fff7dc" stroke-width="2.2" stroke-linecap="round" opacity=".8"/></svg>"##;

pub fn hive_icons() -> Value {
    json!([
        {"src": format!("data:image/svg+xml;base64,{}", b64::encode(HIVE_SVG)), "mimeType": "image/svg+xml", "sizes": ["any"]},
        {"src": "https://raw.githubusercontent.com/agenticaiuw/hive/main/product-design/icon.png", "mimeType": "image/png", "sizes": ["180x180"]}
    ])
}

pub fn tool_with_meta(name: &str, description: &str, props: Value, required: &[&str], meta: Option<Value>) -> Value {
    let mut t = json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}});
    if let Some(m) = meta {
        t["_meta"] = m;
    }
    t
}
pub fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    tool_with_meta(name, description, props, required, None)
}
pub fn s(d: &str) -> Value {
    json!({ "type": "string", "description": d })
}
pub fn n(d: &str) -> Value {
    json!({ "type": "number", "description": d })
}
pub fn str_val(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })
}

pub fn canonical_folder(raw: &str) -> String {
    let t = raw.trim().trim_end_matches(&['/', '\\'][..]);
    if t.is_empty() || t == "/" { return String::new(); }
    std::fs::canonicalize(t).map(|p| p.to_string_lossy().trim_end_matches(&['/', '\\'][..]).into()).unwrap_or_else(|_| t.into())
}

pub fn infer_project(folder: &str) -> String {
    Path::new(&canonical_folder(folder)).file_name().and_then(|n| n.to_str())
        .map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty() && s != "/" && s != ".").unwrap_or_default()
}

pub fn folder_matches(folder: &str, scope_folder: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(&['/', '\\'][..]).to_string();
    let (fr, vr, fc, vc) = (norm(folder), norm(scope_folder), canonical_folder(folder), canonical_folder(scope_folder));
    let within = |f: &str, v: &str| !f.is_empty() && !v.is_empty() && (f == v || f.strip_prefix(v).is_some_and(|r| r.starts_with('/') || r.starts_with('\\')));
    within(&fr, &vr) || within(&fc, &vc) || within(&fc, &vr) || within(&fr, &vc)
}
pub fn short(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        t.into()
    } else {
        t.chars().take(n).collect::<String>() + "…"
    }
}

pub fn stable_id(kind: &str) -> String {
    let p = conf_path(&format!("node-id-{kind}")).with_extension("txt");
    if let Ok(ex) = std::fs::read_to_string(&p) {
        if !ex.trim().is_empty() {
            return ex.trim().into();
        }
    }
    let id = format!(
        "{kind}-{:x}{:x}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0),
        std::process::id()
    );
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(&p, &id).ok();
    id
}

static UPDATING: AtomicBool = AtomicBool::new(false);

pub fn run(c: Conf, node: Node, handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static) -> ! {
    let (c, handle) = (Arc::new(c), Arc::new(handle));
    let hello =
        json!({"id":c.id,"kind":node.kind,"name":node.name,"version":DEVICES,"notes":node.notes,"tools":node.tools});
    let (mut last_hello, mut tried) = (Instant::now() - Duration::from_secs(3600), (String::new(), Instant::now()));
    loop {
        if last_hello.elapsed() > Duration::from_secs(60) {
            match call(&c, "POST", "/api/node/hello", Some(&hello), 20) {
                Ok((200, v)) => {
                    last_hello = Instant::now();
                    if let Some(pid) = v["p2p"]["id"].as_str().filter(|s| !s.is_empty()) {
                        let list = |k: &str| {
                            v["p2p"][k]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect::<Vec<_>>()
                        };
                        p2p::save_hints(&conf_path("p2p-hints"), pid, &list("direct_addrs"), &list("direct_tls"));
                    }
                    let want = v["version"].as_str().unwrap_or("").to_string();
                    let again = tried.0 != want || tried.1.elapsed() > Duration::from_secs(600);
                    if should_update(DEVICES, &want) && again && !UPDATING.swap(true, SeqCst) {
                        tried = (want.clone(), Instant::now());
                        let pkg = node.package;
                        std::thread::spawn(move || {
                            if let Err(e) = download(pkg, &want) {
                                eprintln!("update to {want}: {e}");
                            }
                            UPDATING.store(false, SeqCst);
                        });
                    }
                }
                Ok((410, v)) => follow_move(&c, v["moved_to"].as_str()),
                Ok((st, v)) => {
                    eprintln!("hello: {st} {v}");
                    check_moved_conf(&c);
                    std::thread::sleep(Duration::from_secs(10));
                    continue;
                }
                Err(e) => {
                    eprintln!("hello: {e}");
                    check_moved_conf(&c);
                    std::thread::sleep(Duration::from_secs(10));
                    continue;
                }
            }
        }
        match call(&c, "GET", &format!("/api/node/next?id={}", c.id), None, 40) {
            Ok((200, job)) => {
                let (c, handle) = (c.clone(), handle.clone());
                std::thread::spawn(move || {
                    let result = match handle(job["tool"].as_str().unwrap_or(""), &job["args"]) {
                        Ok(v) => v,
                        Err(e) => json!({"error":e}),
                    };
                    for _ in 0..3 {
                        if call(&c, "POST", "/api/node/result", Some(&json!({"id":job["id"],"result":result})), 120)
                            .is_ok()
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(2));
                    }
                });
            }
            Ok((204, _)) => {}
            Ok((410, v)) => follow_move(&c, v["moved_to"].as_str()),
            Ok((st, v)) => {
                eprintln!("next: {st} {v}");
                check_moved_conf(&c);
                std::thread::sleep(Duration::from_secs(5));
            }
            Err(e) => {
                eprintln!("next: {e}");
                check_moved_conf(&c);
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

fn follow_move(c: &Conf, moved_to: Option<&str>) {
    let next = moved_to.map(|s| s.trim().trim_end_matches('/')).filter(|s| !s.is_empty()).unwrap_or("auto");
    let p = conf_path("node");
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(&p, json!({"server":next,"token":c.token,"id":c.id}).to_string()).ok();
    restart_self();
}

fn check_moved_conf(c: &Conf) {
    if c.server.trim_end_matches('/') == "http://127.0.0.1:8790"
        && load("node").is_some_and(|s| s.server.trim_end_matches('/') != "http://127.0.0.1:8790")
    {
        restart_self();
    }
}

fn should_update(have: &str, want: &str) -> bool {
    !want.is_empty()
        && have != "dev"
        && want != "dev"
        && !want.starts_with(have)
        && !have.starts_with(want)
}

fn is_installed_app_path(app: &Path) -> bool {
    app.file_name().is_some_and(|n| n == "Hive.app")
        && app.parent().is_some_and(|p| p == Path::new("/Applications") || p.ends_with("Applications"))
}

fn restart_self() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = restart(exe);
    }
}

fn app() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    std::env::current_exe().ok()?.ancestors().find(|d| d.extension().is_some_and(|x| x == "app")).map(PathBuf::from)
}

pub fn download(package: &str, want: &str) -> Result<(), String> {
    if package == "hive" {
        if let Some(a) = app() {
            if !is_installed_app_path(&a) || !a.exists() {
                return Err(format!("skipping app update outside Applications: {}", a.display()));
            }
            return download_app(&a, package, want);
        }
    }
    let name = match std::env::consts::OS {
        "macos" => format!("{package}-macos"),
        "windows" => format!("{package}-windows.exe"),
        "linux" => format!("{package}-linux-{}", std::env::consts::ARCH),
        os => return Err(format!("no downloads for {os}")),
    };
    let mut bytes = Vec::new();
    release(&name)?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_extension(if cfg!(windows) { "new.exe" } else { "new" });
    std::fs::write(&new, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).ok();
    }
    let got = std::process::Command::new(&new)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if got.is_empty() || !(got.starts_with(want) || want.starts_with(got.as_str())) {
        std::fs::remove_file(&new).ok();
        return Err(format!("build is {got:?}, not {want} yet"));
    }
    // The Windows window is its own file beside this one and never updates itself. It goes first, so a failed
    // download leaves this program on the old version to try again; the window shows the new build when next opened.
    #[cfg(windows)]
    for name in ["HiveIDE.exe", "HiveIDE-Windows.exe"] {
        let window = exe.with_file_name(name);
        if window.exists() {
            let fresh = window.with_extension("new.exe");
            let mut to = std::fs::File::create(&fresh).map_err(|e| e.to_string())?;
            std::io::copy(&mut release("HiveIDE-Windows.exe")?.into_reader(), &mut to).map_err(|e| e.to_string())?;
            drop(to);
            replace(&fresh, &window)?;
        }
    }
    replace(&new, &exe)?;
    restart(exe)
}

fn replace(new: &Path, exe: &Path) -> Result<(), String> {
    match std::fs::rename(new, exe) {
        // Windows can't overwrite a program that is running, but it can move it aside.
        Err(_) if cfg!(windows) => {
            let old = exe.with_extension("old.exe");
            std::fs::remove_file(&old).ok();
            std::fs::rename(exe, &old).and_then(|_| std::fs::rename(new, exe)).map_err(|e| e.to_string())
        }
        r => r.map_err(|e| e.to_string()),
    }
}

fn download_app(app: &Path, package: &str, want: &str) -> Result<(), String> {
    let mut bytes = Vec::new();
    release("Hive-Mac.zip")?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let dir = app.with_extension("update");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Hive-Mac.zip"), bytes).map_err(|e| e.to_string())?;
    let new = dir.join("Hive.app");
    let ok = std::process::Command::new("ditto")
        .args(["-x", "-k"])
        .arg(dir.join("Hive-Mac.zip"))
        .arg(&dir)
        .status()
        .map_err(|e| e.to_string())?
        .success();
    let got = std::process::Command::new(new.join("Contents/MacOS").join(package))
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !ok || got.is_empty() || !(got.starts_with(want) || want.starts_with(got.as_str())) {
        std::fs::remove_dir_all(&dir).ok();
        return Err(format!("build is {got:?}, not {want} yet"));
    }
    let old = app.with_extension("old");
    std::fs::remove_dir_all(&old).ok();
    std::fs::rename(app, &old).and_then(|_| std::fs::rename(&new, app)).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&old).ok();
    std::fs::remove_dir_all(&dir).ok();
    // Restart only the bundled daemon in place; never close or replace an open Hive desktop window
    // without the owner's explicit action (matching Windows, the new UI loads on next launch).
    restart(app.join("Contents/MacOS").join(package))
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn skips_dev_and_matching_versions() {
        assert!(!should_update("dev", "980e1d512846"));
        assert!(!should_update("980e1d512846", "dev"));
        assert!(!should_update("980e1d512846", ""));
        assert!(!should_update("980e1d512846", "980e1d5"));
        assert!(!should_update("980e1d5", "980e1d512846"));
        assert!(should_update("111111111111", "980e1d512846"));
    }

    #[test]
    fn only_updates_installed_applications_bundle() {
        assert!(is_installed_app_path(Path::new("/Applications/Hive.app")));
        assert!(is_installed_app_path(Path::new("/Users/you/Applications/Hive.app")));
        assert!(!is_installed_app_path(Path::new("/Applications/Hive.old")));
        assert!(!is_installed_app_path(Path::new("/tmp/Hive-backup.app")));
        assert!(!is_installed_app_path(Path::new("/Volumes/Install Hive/Hive.app")));
        assert!(!is_installed_app_path(Path::new("/Users/you/hive/target/Hive.app")));
    }
}

fn restart(exe: PathBuf) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        return Err(std::process::Command::new(exe).args(std::env::args().skip(1)).exec().to_string());
    }
    #[allow(unreachable_code)]
    {
        std::process::Command::new(exe).args(std::env::args().skip(1)).spawn().map_err(|e| e.to_string())?;
        std::process::exit(0)
    }
}

pub mod b64 {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }
    pub fn decode(s: &str) -> Option<Vec<u8>> {
        let (mut out, mut acc, mut bits) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
        for b in s.bytes() {
            let v = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                b'=' | b'\n' | b'\r' | b' ' => continue,
                _ => return None,
            };
            acc = acc << 6 | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        Some(out)
    }
    #[cfg(test)]
    mod tests {
        #[test]
        fn round_trip() {
            for s in [&b""[..], b"a", b"ab", b"abc", b"hello world!"] {
                assert_eq!(super::decode(&super::encode(s)).unwrap(), s);
            }
            assert_eq!(super::encode(b"hi"), "aGk=");
        }
    }
}

pub mod mcp {
    use serde_json::{json, Value};
    const VERSIONS: [&str; 5] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
    pub struct Resource {
        pub uri: &'static str,
        pub name: &'static str,
        pub mime: &'static str,
        pub text: &'static str,
        pub meta: Value,
    }
    pub struct CallResult {
        pub ok: bool,
        pub text: String,
        pub images: Vec<String>,
        pub structured: Option<Value>,
    }
    pub fn answer(
        m: &Value,
        instructions: &str,
        tools: impl FnOnce() -> Vec<Value>,
        call: impl FnOnce(&str, &Value) -> (bool, String, Vec<String>),
    ) -> Option<Value> {
        answer_with_apps(m, instructions, tools, &[], |n, a| {
            let (ok, text, images) = call(n, a);
            CallResult { ok, text, images, structured: None }
        })
    }
    pub fn answer_with_apps(
        m: &Value,
        instructions: &str,
        tools: impl FnOnce() -> Vec<Value>,
        resources: &[Resource],
        call: impl FnOnce(&str, &Value) -> CallResult,
    ) -> Option<Value> {
        let id = m.get("id").cloned()?;
        let ok = |mut r: Value| {
            r["resultType"] = json!("complete");
            Some(json!({"jsonrpc":"2.0","id":id,"result":r}))
        };
        let err = |code: i64, msg: String, data: Value| {
            Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg,"data":data}}))
        };
        if let Some(v) = m["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str() {
            if !VERSIONS.contains(&v) {
                return err(-32022, "Unsupported protocol version".into(), json!({"supported":VERSIONS,"requested":v}));
            }
        }
        let info = json!({"name":"hive","version":crate::VERSION,"websiteUrl":"https://github.com/agenticaiuw/hive","icons":crate::hive_icons()});
        let mut caps = if resources.is_empty() {
            json!({"capabilities":{"tools":{}}})
        } else {
            json!({"capabilities":{"tools":{},"resources":{}}})
        };
        if !instructions.is_empty() {
            caps["instructions"] = json!(instructions);
        }
        match m["method"].as_str().unwrap_or("") {
            "server/discover" => {
                caps["supportedVersions"] = json!(VERSIONS);
                caps["_meta"] = json!({"io.modelcontextprotocol/serverInfo":info});
                ok(caps)
            }
            "initialize" => {
                let w = m["params"]["protocolVersion"].as_str().unwrap_or("");
                caps["protocolVersion"] = json!(if VERSIONS[1..].contains(&w) { w } else { VERSIONS[1] });
                caps["serverInfo"] = info;
                ok(caps)
            }
            "ping" => ok(json!({})),
            "tools/list" => ok(json!({"tools":tools()})),
            "resources/list" if !resources.is_empty() => {
                let list: Vec<Value> = resources.iter().map(|r| json!({"uri":r.uri,"name":r.name,"mimeType":r.mime,"_meta":r.meta})).collect();
                ok(json!({"resources":list}))
            }
            "resources/read" if !resources.is_empty() => {
                let uri = m["params"]["uri"].as_str().unwrap_or("");
                match resources.iter().find(|r| r.uri == uri) {
                    Some(r) => ok(json!({"contents":[{"uri":r.uri,"mimeType":r.mime,"text":r.text,"_meta":r.meta}]})),
                    None => err(-32602, format!("Unknown resource: {uri}"), Value::Null),
                }
            }
            "tools/call" => {
                let res = call(m["params"]["name"].as_str().unwrap_or(""), &m["params"]["arguments"]);
                let mut content = vec![json!({"type":"text","text":res.text})];
                for u in &res.images {
                    if let Some((mime, data)) = u.strip_prefix("data:").and_then(|u| u.split_once(";base64,")) {
                        content.push(json!({"type":"image","data":data,"mimeType":mime}));
                    }
                }
                let mut out = json!({"content":content,"isError":!res.ok});
                if let Some(sc) = res.structured {
                    out["structuredContent"] = sc;
                }
                ok(out)
            }
            meth => err(-32601, format!("Hive has no {meth}"), Value::Null),
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn answers_both_eras() {
            let tools = || vec![json!({"name":"info","description":"d","inputSchema":{"type":"object"}})];
            let a = |m: Value| answer(&m, "use it well", tools, |_, _| unreachable!());
            let init =
                a(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))
                    .unwrap();
            assert_eq!(
                (&init["result"]["protocolVersion"], &init["result"]["instructions"]),
                (&json!("2025-06-18"), &json!("use it well"))
            );
            assert_eq!(init["result"]["serverInfo"]["icons"][0]["mimeType"], "image/svg+xml");
            assert!(crate::tool("add_task", "d", json!({}), &[])["icons"].is_null());
            assert_eq!(
                a(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}})).unwrap()["result"]
                    ["protocolVersion"],
                "2025-11-25"
            );
            assert!(a(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
            let mod_p = |v: &str| json!({"_meta":{"io.modelcontextprotocol/protocolVersion":v}});
            let f = a(json!({"id":"d","method":"server/discover","params":mod_p("2026-07-28")})).unwrap();
            assert_eq!(
                (
                    f["result"]["supportedVersions"][0].clone(),
                    f["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"].clone()
                ),
                (json!("2026-07-28"), json!("hive"))
            );
            let old = a(json!({"id":9,"method":"tools/list","params":mod_p("1900-01-01")})).unwrap();
            assert_eq!(
                (&old["error"]["code"], &old["error"]["data"]["requested"]),
                (&json!(-32022), &json!("1900-01-01"))
            );
            assert_eq!(
                a(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":mod_p("2026-07-28")})).unwrap(),
                json!({"jsonrpc":"2.0","id":2,"result":{"tools":tools(),"resultType":"complete"}})
            );
            let call = answer(
                &json!({"jsonrpc":"2.0","id":"3","method":"tools/call","params":{"name":"shot","arguments":{"a":1}}}),
                "",
                tools,
                |n, a| {
                    assert_eq!((n, a), ("shot", &json!({"a":1})));
                    (true, "here".into(), vec!["data:image/jpeg;base64,AAAA".into()])
                },
            )
            .unwrap();
            assert_eq!(
                (call["id"].clone(), call["result"].clone()),
                (
                    json!("3"),
                    json!({"isError":false,"resultType":"complete","content":[{"type":"text","text":"here"},{"type":"image","data":"AAAA","mimeType":"image/jpeg"}]})
                )
            );
            assert_eq!(
                answer(&json!({"id":4,"method":"tools/call","params":{"name":"x"}}), "", tools, |_, _| (
                    false,
                    "no".into(),
                    vec![]
                ))
                .unwrap()["result"]["isError"],
                true
            );
            assert_eq!(a(json!({"id":5,"method":"resources/list"})).unwrap()["error"]["code"], -32601);
        }
    }
}

pub mod rules {
    use serde_json::{json, Value};
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const RULE_TAG: &str = concat!("@hive-rule", ":R");

    fn rule_when_obj(r: &Value) -> Option<serde_json::Map<String, Value>> {
        let raw = r["when_json"].as_str().unwrap_or("").trim();
        let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
        w.as_object().cloned()
    }

    pub fn format_rules_organized(rows: &[Value]) -> String {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for r in rows {
            if !r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty() {
                continue;
            }
            let sc = crate::str_val(&r["scope"]);
            let label = match sc.trim() {
                "" => "global".into(),
                v => v.into(),
            };
            let line = format!("- R{} {}", r["id"], crate::str_val(&r["text"]));
            if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) {
                list.push(line);
            } else {
                groups.push((label, vec![line]));
            }
        }
        groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
    }

    fn glob_atom(glob: &str, path: &str) -> bool {
        let g: Vec<char> = glob.trim().replace('\\', "/").chars().collect();
        let p: Vec<char> = path.trim().replace('\\', "/").chars().collect();
        if g.is_empty() || (g.len() == 1 && g[0] == '*') { return true; }
        if p.is_empty() { return false; }
        let (mut gi, mut pi, mut star_g, mut star_p) = (0usize, 0usize, None, 0usize);
        while pi < p.len() {
            if gi < g.len() && (g[gi] == '?' || g[gi].eq_ignore_ascii_case(&p[pi])) {
                gi += 1; pi += 1;
            } else if gi < g.len() && g[gi] == '*' {
                while gi < g.len() && g[gi] == '*' { gi += 1; }
                star_g = Some(gi); star_p = pi;
            } else if let Some(sg) = star_g {
                star_p += 1; pi = star_p; gi = sg;
            } else { return false; }
        }
        while gi < g.len() && g[gi] == '*' { gi += 1; }
        gi == g.len()
    }

    fn split_top_level(s: &str, sep: char) -> Vec<&str> {
        let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0usize);
        for (i, ch) in s.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                c if c == sep && depth == 0 => { out.push(&s[start..i]); start = i + c.len_utf8(); }
                _ => {}
            }
        }
        out.push(&s[start..]);
        out
    }

    fn find_balanced_brace(s: &str) -> Option<(usize, usize)> {
        let (mut open, mut depth) = (None, 0usize);
        for (i, ch) in s.char_indices() {
            if ch == '{' {
                if depth == 0 { open = Some(i); }
                depth += 1;
            } else if ch == '}' && depth > 0 {
                depth -= 1;
                if depth == 0 { return open.map(|l| (l, i)); }
            }
        }
        None
    }

    fn glob_matches_bounded(glob: &str, path: &str, budget: &mut usize) -> bool {
        if *budget == 0 { return false; }
        let g = glob.trim();
        if g.is_empty() || g == "*" { return true; }
        if path.trim().is_empty() { return false; }
        for part in split_top_level(g, '|') {
            if *budget == 0 { return false; }
            let part = part.trim();
            if let Some((l, r)) = find_balanced_brace(part) {
                let (pre, inner, suf) = (&part[..l], &part[l + 1..r], &part[r + 1..]);
                for opt in split_top_level(inner, ',') {
                    for alt in split_top_level(opt, '|') {
                        if *budget == 0 { return false; }
                        *budget -= 1;
                        if glob_matches_bounded(&format!("{pre}{}{suf}", alt.trim()), path, budget) { return true; }
                    }
                }
            } else if glob_atom(part, path) {
                return true;
            }
        }
        false
    }

    pub fn glob_matches(glob: &str, path: &str) -> bool {
        let mut budget = 64usize;
        glob_matches_bounded(glob, path, &mut budget)
    }

    fn rule_glob_matches(glob: &str, folder: &str, rel: &str) -> bool {
        if glob_matches(glob, rel) { return true; }
        if let Some(stripped) = glob.strip_prefix("**/") {
            if glob_matches(stripped, rel) { return true; }
        }
        let abs = format!("{}/{}", folder.trim_end_matches(&['/', '\\'][..]), rel);
        glob_matches(glob, &abs)
    }

    fn norm_event_eq(rule_ev: &str, cur_ev: &str) -> bool {
        let (a, b) = (rule_ev.trim().to_ascii_lowercase(), cur_ev.trim().to_ascii_lowercase());
        if a == b || a == "*" { return true; }
        fn canon(x: &str) -> &str {
            match x {
                "task_start" | "session_start" => "session_start",
                "pre_tool" | "pretooluse" | "before_edit" | "before_tool" => "before_edit",
                "user_prompt" | "on_prompt" => "on_prompt",
                _ => x,
            }
        }
        canon(&a) == canon(&b)
    }

    fn words_of(s: &str) -> Vec<String> {
        s.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| !w.is_empty()).map(String::from).collect()
    }

    fn keyword_matches(prompt_low: &str, kw: &str) -> bool {
        let k = kw.trim().to_ascii_lowercase();
        if k.is_empty() || prompt_low.is_empty() { return false; }
        if k.contains(' ') { return prompt_low.contains(&k); }
        prompt_low.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').any(|w| w == k || (k.len() >= 5 && w.starts_with(&k)))
    }

    pub fn is_jit_rule(r: &Value) -> bool {
        let Some(obj) = rule_when_obj(r) else { return false };
        let non_star = |k: &str| obj.get(k).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty() && v.trim() != "*");
        if non_star("path_glob") || non_star("tool_glob") || non_star("cmd_prefix") || non_star("domain") {
            return true;
        }
        obj.get("event").and_then(Value::as_str).is_some_and(|ev| {
            let parts: Vec<&str> = ev.split('|').map(str::trim).filter(|s| !s.is_empty()).collect();
            !parts.is_empty() && parts.iter().all(|e| matches!(e.to_ascii_lowercase().as_str(), "pre_tool" | "pretooluse" | "before_edit" | "before_tool" | "stop"))
        })
    }

    pub fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
        let Some(obj) = rule_when_obj(r) else { return true };
        if let Some(ev) = obj.get("event").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !ev.split('|').any(|e| norm_event_eq(e, event)) { return false; }
        }
        if let Some(glob) = obj.get("path_glob").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !glob_matches(glob, target_path) { return false; }
        }
        if let Some(kws) = obj.get("keywords").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            if prompt_low.is_empty() || !kws.iter().filter_map(Value::as_str).any(|k| keyword_matches(prompt_low, k)) {
                return false;
            }
        }
        true
    }

    pub fn match_jit_rules<'a>(rows: &'a [Value], target_path: &str, tool_name: &str, cmd: &str, domain: &str) -> Vec<&'a Value> {
        let (cmd_low, dom_low) = (cmd.trim().to_ascii_lowercase(), domain.trim().trim_start_matches("www.").to_ascii_lowercase());
        rows.iter().filter(|r| {
            if !r["code"].is_null() && !crate::str_val(&r["code"]).trim().is_empty() { return false; }
            if !crate::str_val(&r["check_cmd"]).trim().is_empty() { return false; }
            let Some(obj) = rule_when_obj(r) else { return false };
            let get = |k: &str| obj.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "*");
            let (pg, tg, cp, dm) = (get("path_glob"), get("tool_glob"), get("cmd_prefix"), get("domain"));
            let has_ev = obj.get("event").and_then(Value::as_str).is_some_and(|ev| ev.split('|').any(|e| norm_event_eq(e, "before_edit")));
            if pg.is_none() && tg.is_none() && cp.is_none() && dm.is_none() && !has_ev { return false; }
            if let Some(g) = pg { if target_path.is_empty() || !glob_matches(g, target_path) { return false; } }
            if let Some(g) = tg { if tool_name.is_empty() || !glob_matches(g, tool_name) { return false; } }
            if let Some(p) = cp { if cmd_low.is_empty() || !p.split('|').any(|pre| !pre.trim().is_empty() && cmd_low.contains(&pre.trim().to_ascii_lowercase())) { return false; } }
            if let Some(d) = dm { if dom_low.is_empty() || !d.split('|').any(|h| { let h = h.trim().trim_start_matches("www.").to_ascii_lowercase(); !h.is_empty() && (dom_low == h || dom_low.ends_with(&format!(".{h}"))) }) { return false; } }
            true
        }).take(4).collect()
    }

    pub fn select_context_rules(rows: &[Value], event: &str, target_path: &str, prompt: &str, full: bool, max_chars: usize) -> (String, Vec<i64>) {
        const STOP: &[&str] = &[
            "about", "after", "again", "agent", "agents", "also", "always", "another", "back", "because", "been", "before",
            "being", "better", "build", "built", "change", "check", "code", "codebase", "could", "create", "current", "data",
            "delete", "doing", "done", "dont", "edit", "even", "every", "everything", "file", "files", "first", "from",
            "good", "have", "help", "here", "hive", "into", "issue", "just", "keep", "know", "like", "lines", "list",
            "local", "look", "make", "many", "maybe", "more", "most", "much", "must", "need", "needs", "never", "next",
            "only", "open", "other", "over", "owner", "page", "part", "please", "point", "problem", "project", "prompt",
            "prompts", "really", "remember", "remove", "right", "rule", "rules", "running", "same", "save", "saved",
            "send", "session", "should", "show", "since", "some", "something", "start", "still", "stop", "sure", "system",
            "take", "task", "tasks", "tell", "than", "that", "their", "them", "then", "there", "these", "they", "thing",
            "things", "think", "this", "those", "time", "today", "tool", "tools", "turn", "update", "used", "user", "using",
            "very", "want", "well", "were", "what", "when", "where", "which", "while", "will", "with", "work", "working",
            "would", "write", "your",
        ];
        let prompt_low = prompt.to_ascii_lowercase();
        let prose: Vec<&Value> = rows.iter().filter(|x| {
            (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
                && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
                && x["noisy"].as_bool() != Some(true)
                && !is_jit_rule(x)
        }).collect();
        let jit_hidden = rows.iter().filter(|x| {
            (x["code"].is_null() || x["code"].as_str().is_some_and(str::is_empty))
                && x["check_cmd"].as_str().unwrap_or("").trim().is_empty()
                && is_jit_rule(x)
        }).count();
        let fmt = |r: &Value| {
            let sc = r["scope"].as_str().unwrap_or("").trim();
            if sc.is_empty() { format!("- R{} {}", r["id"], r["text"].as_str().unwrap_or("")) } else { format!("- R{} [{sc}] {}", r["id"], r["text"].as_str().unwrap_or("")) }
        };
        let rid = |r: &Value| r["id"].as_i64().unwrap_or(0);
        if !full {
            let pwords: Vec<String> = words_of(&prompt_low).into_iter().filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str())).collect();
            let rule_words: Vec<(&Value, Vec<String>)> = prose.iter().copied()
                .filter(|r| when_matches(r, event, target_path, &prompt_low))
                .map(|r| {
                    let hay = format!("{} {}", r["scope"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or(""));
                    let ws: Vec<String> = words_of(&hay).into_iter().filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str())).collect();
                    (r, ws)
                }).collect();
            let mut hits: Vec<(usize, i64, &Value)> = Vec::new();
            for (r, rws) in &rule_words {
                let explicit_kw = rule_when_obj(r).and_then(|o| o.get("keywords").and_then(Value::as_array).cloned()).is_some_and(|a| !a.is_empty());
                if explicit_kw {
                    hits.push((100, rid(r), *r));
                    continue;
                }
                let mut matched: Vec<&str> = Vec::new();
                for pw in &pwords {
                    if !matched.contains(&pw.as_str()) && rws.iter().any(|rw| rw == pw || (pw.len() >= 6 && rw.len() >= 6 && (rw.starts_with(pw.as_str()) || pw.starts_with(rw.as_str())))) {
                        matched.push(pw.as_str());
                    }
                }
                let rare_single = matched.len() == 1 && matched[0].len() >= 6 && rule_words.iter().filter(|(_, ws)| ws.iter().any(|w| w == matched[0])).count() <= 2;
                if matched.len() >= 2 || rare_single {
                    hits.push((matched.len() * 10 + usize::from(rare_single), rid(r), *r));
                }
            }
            hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let cap = max_chars.min(450);
            let (mut lines, mut ids, mut used) = (Vec::new(), Vec::new(), 0usize);
            for (_, id, r) in hits.into_iter().take(2) {
                let line = fmt(r);
                if used + line.len() + 1 > cap && !lines.is_empty() { break; }
                used += line.len() + 1;
                if id > 0 { ids.push(id); }
                lines.push(line);
            }
            return (lines.join("\n"), ids);
        }
        let standing: Vec<&Value> = prose.into_iter().filter(|r| when_matches(r, event, target_path, &prompt_low)).collect();
        let (mut scoped, mut global): (Vec<&Value>, Vec<&Value>) = standing.into_iter().partition(|r| !r["scope"].as_str().unwrap_or("").trim().is_empty());
        scoped.sort_by_key(|r| rid(r));
        global.sort_by_key(|r| rid(r));
        let (mut lines, mut ids, mut omitted) = (Vec::new(), Vec::new(), jit_hidden);
        let (sc_cap, gl_cap) = (max_chars * 3 / 5, max_chars - max_chars * 3 / 5);
        let mut pack = |items: Vec<&Value>, max_n: usize, cap: usize| {
            let (mut used, mut n) = (0usize, 0usize);
            for r in items {
                let line = fmt(r);
                if n >= max_n || (used + line.len() + 1 > cap && used > 0) { omitted += 1; continue; }
                used += line.len() + 1; n += 1;
                if rid(r) > 0 { ids.push(rid(r)); }
                lines.push(line);
            }
        };
        pack(scoped, 6, sc_cap);
        pack(global, 4, gl_cap);
        if omitted > 0 { lines.push(format!("(+{omitted} JIT/extra rules fire on matching files/tools or via get_rules)")); }
        (lines.join("\n"), ids)
    }

    pub fn is_protected_path(path: &str) -> bool {
        let base = Path::new(path.trim()).file_name().and_then(|s| s.to_str()).unwrap_or("");
        matches!(base, "SPECS.md" | "AGENTS.md")
    }

    pub fn is_destructive_shell(cmd: &str) -> Option<&'static str> {
        let low = cmd.to_ascii_lowercase();
        if low.contains("rm -rf /") || low.contains("rm -rf ~") || low.contains("rm -rf ..") { return Some("destructive rm -rf"); }
        if low.contains("git push") && (low.contains(" --force") || low.contains(" -f ")) { return Some("force git push"); }
        if low.contains("drop table") || low.contains("drop database") { return Some("destructive SQL drop"); }
        None
    }

    // @hive-rule:R4
    pub fn is_one_way_shell(cmd: &str) -> Option<&'static str> {
        let low = cmd.to_ascii_lowercase();
        for key in ["anthropic_api_key=", "openai_api_key=", "gemini_api_key=", "xai_api_key="] {
            if let Some(i) = low.find(key) {
                let rest = low[i + key.len()..].trim_start_matches(['"', '\'']);
                if !rest.is_empty() && !rest.starts_with([' ', '\t', ';', '"', '\'']) {
                    return Some("paid LLM API key invocation (use CLI subscription login instead, or ask owner explicitly)");
                }
            }
        }
        let is_http_call = low.contains("curl ") || low.contains("wget ") || low.contains("http ") || low.contains("fetch(") || low.contains("urllib") || low.contains("requests.");
        if is_http_call && ["api.anthropic.com/v1", "api.openai.com/v1", "generativelanguage.googleapis.com", "api.x.ai/v1"].iter().any(|h| low.contains(h)) {
            return Some("direct paid LLM HTTP API call (use CLI subscription login instead, or ask owner explicitly)");
        }
        if ["oci compute instance launch", "aws ec2 run-instances", "gcloud compute instances create"].iter().any(|k| low.contains(k)) {
            return Some("paid cloud VM creation (requires explicit owner approval)");
        }
        let kills_hive = (low.contains("killall ") || low.contains("pkill ")) && (low.contains("hiveide") || low.contains(" hive"))
            || (low.contains("osascript") && low.contains("quit") && low.contains("hive"));
        let relaunches_hive = low.contains("/applications/hive.app") && low.contains("open ");
        if kills_hive && !relaunches_hive {
            return Some("killing Hive.app without an approved swap/relaunch (ask owner first, or swap + reopen /Applications/Hive.app in one flow)");
        }
        if (low.contains("osascript") && (low.contains("messages") || low.contains("mail")) && low.contains("send"))
            || low.contains("sendmail ") || low.contains("msmtp ") || low.contains("mailx ") {
            return Some("outbound email/message send (requires owner confirmation and must clearly attribute the agent, never impersonate the owner)");
        }
        None
    }

    pub fn is_verify_command(cmd: &str) -> bool {
        const VERIFY_CMDS: &[&str] = &[
            "cargo test", "cargo clippy", "swiftc", "chat.test.sh", "node --test", "npm test", "pytest",
            "go test", "dotnet test", "jest", "vitest", "privacy.test.mjs", "browser.test.cjs",
            "chat.test.cjs", "browser_verify", "browser_read", "browser_screenshot", "mac_screenshot",
        ];
        cmd.split(&[';', '\n', '&', '|'][..]).any(|seg| {
            let s = seg.trim().to_ascii_lowercase();
            if s.is_empty() || s.starts_with("echo ") || s.starts_with("printf ") || s.starts_with('#') {
                return false;
            }
            VERIFY_CMDS.iter().any(|k| s == *k || s.starts_with(&format!("{k} ")) || s.contains(&format!("/{k}")) || s.starts_with(&format!("bash {k}")) || s.starts_with(&format!("sh {k}")))
        })
    }

    pub fn run_check_cmd(cmd: &str, cwd: &Path, timeout_secs: u64) -> Result<(), String> {
        let mut c = if cfg!(windows) {
            let mut p = Command::new("cmd"); p.args(["/C", cmd]); p
        } else {
            let mut p = Command::new("sh"); p.args(["-c", cmd]); p
        };
        c.current_dir(cwd);
        let (ok, out, err) = crate::run_timed_cmd(c, timeout_secs).map_err(|e| format!("check_cmd {e}"))?;
        if ok { return Ok(()); }
        let msg = if !err.trim().is_empty() { err } else { out };
        Err(msg.trim().chars().take(400).collect())
    }

    fn is_skipped_rel(rel: &str) -> bool {
        let low = rel.to_ascii_lowercase();
        low.is_empty() || low.ends_with(".lock") || low.ends_with("-lock.json") || low.contains(".min.") || low.starts_with(".hive/")
    }

    fn read_text_file(path: &Path) -> Option<String> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > 512 * 1024 { return None; }
        let bytes = std::fs::read(path).ok()?;
        if bytes.iter().take(1024).any(|&b| b == 0) { return None; }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn tracked_text_files(folder: &str) -> Vec<(String, String)> {
        if folder.trim().is_empty() || !Path::new(folder).is_dir() { return vec![]; }
        let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "-z"]).output() else { return vec![] };
        if !o.status.success() { return vec![]; }
        let mut out = Vec::new();
        for raw in o.stdout.split(|&b| b == 0) {
            let rel = String::from_utf8_lossy(raw).into_owned();
            if is_skipped_rel(&rel) { continue; }
            if let Some(txt) = read_text_file(&Path::new(folder).join(&rel)) {
                out.push((rel, txt));
            }
        }
        out
    }

    fn has_dead_code_allow(line: &str) -> bool {
        let code = line.trim_start().split("//").next().unwrap_or("");
        code.contains("#[") && code.contains("allow(") && code.contains(concat!("dead_", "code"))
    }

    fn diff_dead_code_file(folder: &str, diff_args: &[&str]) -> Option<String> {
        let o = Command::new("git").args(["-C", folder, "diff", "-U0"]).args(diff_args).args(["--", "*.rs"]).output().ok()?;
        if !o.status.success() { return None; }
        let mut cur = String::new();
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some(p) = line.strip_prefix("+++ b/") {
                cur = p.to_string();
            } else if let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++ ")) {
                if has_dead_code_allow(added) {
                    return Some(if cur.is_empty() { "Rust diff".into() } else { cur });
                }
            }
        }
        None
    }

    fn git_numstat_source(folder: &str, args: &[&str]) -> Option<(usize, usize)> {
        let o = Command::new("git").arg("-C").arg(folder).args(args).output().ok()?;
        if !o.status.success() { return None; }
        let (mut add, mut del) = (0usize, 0usize);
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let mut cols = line.split('\t');
            let (Some(a), Some(d), Some(path)) = (cols.next(), cols.next(), cols.next()) else { continue };
            if is_skipped_rel(path) { continue; }
            add += a.parse::<usize>().unwrap_or(0);
            del += d.parse::<usize>().unwrap_or(0);
        }
        Some((add, del))
    }

    fn is_established_repo(folder: &str) -> bool {
        let Ok(o) = Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output() else { return false };
        o.status.success() && String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().unwrap_or(0) >= 3
    }

    fn is_over_budget(added: usize, deleted: usize, established: bool) -> bool {
        if established { added > 250 && added > deleted.saturating_mul(3) } else { added > 350 && added > deleted.saturating_mul(4) }
    }

    pub fn bloat_report_staged(folder: &str) -> Option<String> {
        if folder.trim().is_empty() { return None; }
        if let Some(file) = diff_dead_code_file(folder, &["--cached"]) {
            return Some(format!("Anti-bloat guard: staged Rust diff in `{file}` introduces a dead-code suppression attribute. Delete unused items instead of suppressing warnings."));
        }
        let (added, deleted) = git_numstat_source(folder, &["diff", "--cached", "--numstat"]).unwrap_or((0, 0));
        if is_over_budget(added, deleted, is_established_repo(folder)) {
            return Some(format!("Anti-bloat guard: +{added} / -{deleted} staged source lines. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests before committing."));
        }
        None
    }

    pub fn bloat_report_from(folder: &str, base_ref: &str, incoming_net: usize, target_file: &str) -> Option<String> {
        if folder.trim().is_empty() { return None; }
        // Hard monolith ceiling: refuse adding net lines to any source file that would exceed 1,500 LOC.
        if incoming_net > 0 && !target_file.trim().is_empty() && !is_skipped_rel(target_file) && !target_file.to_ascii_lowercase().ends_with(".md") {
            let p = if Path::new(target_file).is_absolute() { PathBuf::from(target_file) } else { Path::new(folder).join(target_file) };
            if let Some(txt) = read_text_file(&p) {
                let cur = txt.lines().count();
                if cur + incoming_net > 1500 {
                    return Some(format!("Anti-bloat guard: `{target_file}` would grow to {} lines (limit 1,500). Split along a natural module seam or delete code first.", cur + incoming_net));
                }
            }
        }
        let has_head = git_numstat_source(folder, &["diff", "HEAD", "--numstat"]);
        let (mut added, deleted) = has_head
            .or_else(|| git_numstat_source(folder, &["diff", "--cached", "--numstat"]))
            .unwrap_or((0, 0));
        let mut dead_file = diff_dead_code_file(folder, if has_head.is_some() { &["HEAD"] } else { &["--cached"] });
        let mut untracked_lines = 0usize;
        let mut biggest: Option<(String, usize)> = None;
        if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
            for rel in String::from_utf8_lossy(&o.stdout).lines().take(200) {
                if is_skipped_rel(rel) { continue; }
                let Some(txt) = read_text_file(&Path::new(folder).join(rel)) else { continue };
                let lines = txt.lines().count();
                untracked_lines += lines;
                if biggest.as_ref().is_none_or(|(_, n)| lines > *n) { biggest = Some((rel.into(), lines)); }
                if dead_file.is_none() && rel.to_ascii_lowercase().ends_with(".rs") && txt.lines().any(has_dead_code_allow) {
                    dead_file = Some(rel.into());
                }
            }
        }
        added += untracked_lines + incoming_net;
        if let Some(file) = dead_file {
            return Some(format!("Anti-bloat guard: `{file}` introduces a dead-code suppression attribute. Delete unused items instead of suppressing warnings."));
        }
        let established = is_established_repo(folder);
        if is_over_budget(added, deleted, established) {
            let extra = biggest.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
            return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted source lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
        }
        let br = base_ref.trim();
        if !br.is_empty() && !br.starts_with('-') {
            if let Some((b_add, b_del)) = git_numstat_source(folder, &["diff", br, "--numstat"]) {
                let tot_add = b_add + untracked_lines + incoming_net;
                if is_over_budget(tot_add, b_del, established) {
                    return Some(format!("Anti-bloat guard: cumulative session delta since {br} is +{tot_add} / -{b_del} source lines (splitting commits does not reset the budget). Delete/consolidate code before adding more."));
                }
            }
        }
        None
    }

    pub fn bloat_report(folder: &str) -> Option<String> {
        bloat_report_from(folder, "", 0, "")
    }

    fn extract_rule_tags(line: &str) -> Vec<i64> {
        let mut out = Vec::new();
        let mut rest = line;
        while let Some(i) = rest.find(RULE_TAG) {
            rest = &rest[i + RULE_TAG.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let boundary_ok = !rest.as_bytes().get(digits.len()).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
            if !digits.is_empty() && boundary_ok {
                if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                    out.push(id);
                }
                rest = &rest[digits.len()..];
            }
        }
        out
    }

    pub fn extract_rule_citations(text: &str) -> Vec<i64> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find("[R").or_else(|| rest.find("[r")) {
            rest = &rest[i + 2..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && rest[digits.len()..].starts_with(']') {
                if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                    if !out.contains(&id) { out.push(id); }
                }
                rest = &rest[digits.len() + 1..];
            }
        }
        out
    }

    fn scan_tracked(files: &[(String, String)], folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
        let mut refs_map: HashMap<i64, Vec<Value>> = HashMap::new();
        let mut orphans = Vec::new();
        let active_ids: HashSet<i64> = rules.iter()
            .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
            .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
            .collect();
        let inactive_ids: HashSet<i64> = rules.iter()
            .filter(|r| r["active"].as_i64() == Some(0))
            .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
            .collect();
        let glob_rules: Vec<(i64, String)> = rules.iter()
            .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
            .filter_map(|r| {
                let id = r["id"].as_i64().filter(|&n| n > 0)?;
                let g = rule_when_obj(r)?.get("path_glob").and_then(Value::as_str).map(str::trim).filter(|g| !g.is_empty() && *g != "*")?.to_string();
                Some((id, g))
            })
            .collect();
        let mut glob_counts: HashMap<i64, usize> = HashMap::new();
        for (rel, txt) in files {
            if txt.contains(RULE_TAG) {
                for (idx, line) in txt.lines().enumerate() {
                    for rid in extract_rule_tags(line) {
                        if active_ids.contains(&rid) {
                            refs_map.entry(rid).or_default().push(json!({"path": rel, "line": idx + 1, "kind": "tag"}));
                        } else {
                            let reason = if inactive_ids.contains(&rid) { "inactive rule" } else { "missing rule" };
                            orphans.push(json!({"rule_id": rid, "path": rel, "line": idx + 1, "reason": reason}));
                        }
                    }
                }
            }
            for (rid, glob) in &glob_rules {
                let cnt = glob_counts.entry(*rid).or_insert(0);
                if *cnt < 8 && rule_glob_matches(glob, folder, rel) {
                    refs_map.entry(*rid).or_default().push(json!({"path": rel, "line": 0, "kind": "glob"}));
                    *cnt += 1;
                }
            }
        }
        (refs_map, orphans)
    }

    pub fn scan_rule_refs(folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
        let files = tracked_text_files(folder);
        scan_tracked(&files, folder, rules)
    }

    fn has_stale_marker(line: &str) -> bool {
        line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| matches!(w, "TODO" | "FIXME"))
    }

    pub fn intent_audit(folder: &str, active_rule_ids: &[i64]) -> Vec<Value> {
        let files = tracked_text_files(folder);
        let active_rules: Vec<Value> = active_rule_ids.iter().map(|&id| json!({"id": id, "active": 1})).collect();
        let (_, orphans) = scan_tracked(&files, folder, &active_rules);
        let mut findings: Vec<Value> = orphans.into_iter().map(|o| {
            let rid = o["rule_id"].as_i64().unwrap_or(0);
            json!({
                "kind": "orphan_rule_tag",
                "severity": "warn",
                "path": o["path"],
                "line": o["line"],
                "rule_id": rid,
                "detail": format!("Dangling {RULE_TAG}{rid} tag ({})", crate::str_val(&o["reason"])),
            })
        }).collect();
        for (rel, txt) in &files {
            let loc = txt.lines().count();
            if loc > 2000 {
                findings.push(json!({
                    "kind": "monolith",
                    "severity": "info",
                    "path": rel,
                    "line": 0,
                    "loc": loc,
                    "detail": format!("Large file ({loc} LOC > 2000) — review for modular split"),
                }));
            }
            let low = rel.to_ascii_lowercase();
            let is_rs = low.ends_with(".rs");
            let is_js = [".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".html", ".vue", ".svelte"].iter().any(|ext| low.ends_with(ext));
            let is_spec = Path::new(rel).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("SPECS.md") || n.eq_ignore_ascii_case("README.md"));
            if !(is_rs || is_js || is_spec) { continue; }
            for (idx, line) in txt.lines().enumerate() {
                if is_rs && has_dead_code_allow(line) {
                    findings.push(json!({
                        "kind": "suppression_hack",
                        "severity": "warn",
                        "path": rel,
                        "line": idx + 1,
                        "detail": "Dead-code suppression attribute; delete unused code instead of suppressing",
                    }));
                }
                if is_js && line.contains(concat!("eslint", "-disable")) {
                    findings.push(json!({
                        "kind": "suppression_hack",
                        "severity": "warn",
                        "path": rel,
                        "line": idx + 1,
                        "detail": "Linter suppression comment; fix underlying issue instead of silencing",
                    }));
                }
                if is_spec && has_stale_marker(line) {
                    findings.push(json!({
                        "kind": "stale_todo",
                        "severity": "info",
                        "path": rel,
                        "line": idx + 1,
                        "detail": format!("Stale marker in {rel}: {}", crate::short(line.trim(), 140)),
                    }));
                }
            }
        }
        findings
    }

    pub fn diff_files_from(folder: &str, base_ref: &str) -> Vec<String> {
        let mut files = Vec::new();
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
        let out = Command::new("git").args(["-C", folder, "diff", "--name-only", ref_arg]).output()
            .ok().filter(|o| o.status.success())
            .or_else(|| Command::new("git").args(["-C", folder, "diff", "--name-only"]).output().ok());
        if let Some(o) = out {
            for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
            }
        }
        if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
            for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
            }
        }
        files
    }

    pub fn diff_risk_tier(folder: &str) -> (u8, String, Vec<String>) {
        diff_risk_tier_from(folder, "HEAD")
    }

    pub fn diff_risk_tier_from(folder: &str, base_ref: &str) -> (u8, String, Vec<String>) {
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
        let Ok(o) = Command::new("git").args(["-C", folder, "diff", ref_arg, "--numstat"]).output() else { return (0, String::new(), vec![]); };
        let (mut added, mut deleted, mut files, mut sensitive) = (0usize, 0usize, Vec::new(), false);
        let is_sens = |f: &str| {
            let low = f.to_ascii_lowercase();
            is_protected_path(f) || ["db.rs", "ops.rs", "p2p", "auth", "cred", "vm.rs", "migration", ".github/workflows"].iter().any(|k| low.contains(k))
        };
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let mut cols = line.split('\t');
            let a = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let d = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let Some(f) = cols.next().filter(|s| !s.is_empty()) else { continue };
            added += a; deleted += d;
            if is_sens(f) { sensitive = true; }
            files.push(f.to_string());
        }
        if let Ok(u) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
            for f in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                if files.iter().any(|x| x == f) { continue; }
                let lines = std::fs::read_to_string(Path::new(folder).join(f)).map(|s| s.lines().count()).unwrap_or(0);
                added += lines;
                if is_sens(f) { sensitive = true; }
                files.push(f.to_string());
            }
        }
        if files.is_empty() { return (0, String::new(), files); }
        let stat = format!("+{} -{} across {} file{}", added, deleted, files.len(), if files.len() == 1 { "" } else { "s" });
        let tier = if sensitive || (added + deleted > 250 && files.len() >= 5) { 2 } else if added + deleted <= 80 && files.len() <= 3 && files.iter().all(|f| f.ends_with(".md") || f.ends_with(".txt")) { 0 } else { 1 };
        (tier, stat, files)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn bloat_guard_allows_clean_modular_files_and_blocks_staged_or_suppressed_bloat() {
            let root = std::env::temp_dir().join(format!("hive-rules-bloat-{}", std::process::id()));
            std::fs::remove_dir_all(&root).ok();
            std::fs::create_dir_all(root.join("src")).unwrap();
            let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&root).args(a).status().unwrap().success());
            git(&["init", "-q"]);
            std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
            git(&["add", "."]);
            git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

            // A 310-line modular new file is <= 350 and no longer tripped by max_new > 300.
            std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(310)).unwrap();
            assert!(bloat_report(&root.to_string_lossy()).is_none());

            // Staging >350 lines triggers bloat_report_staged; dead-code suppression triggers both guards.
            std::fs::write(root.join("src/module.rs"), "pub fn x() {}\n".repeat(360)).unwrap();
            git(&["add", "src/module.rs"]);
            assert!(bloat_report_staged(&root.to_string_lossy()).is_some());
            assert!(bloat_report(&root.to_string_lossy()).is_some());

            std::fs::write(root.join("src/module.rs"), format!("{}\npub fn dead() {{}}\n", concat!("#[allow(", "dead_code)]"))).unwrap();
            git(&["add", "src/module.rs"]);
            assert!(bloat_report_staged(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));
            assert!(bloat_report(&root.to_string_lossy()).unwrap().contains("dead-code suppression"));
            std::fs::remove_dir_all(&root).ok();
        }

        #[test]
        fn scans_rule_refs_orphans_globs_citations_and_intent_audit() {
            let root = std::env::temp_dir().join(format!("hive-rules-scan-{}", std::process::id()));
            std::fs::remove_dir_all(&root).ok();
            std::fs::create_dir_all(root.join("src")).unwrap();
            let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&root).args(a).status().unwrap().success());
            git(&["init", "-q"]);
            for i in 0..10 {
                let tag = if i == 0 { format!("// {}R1 keep fast\n// {}R99 old\n", concat!("@hive-rule", ":"), concat!("@hive-rule", ":")) } else { String::new() };
                std::fs::write(root.join(format!("src/f{i}.rs")), format!("{tag}pub fn f{i}() {{}}\n")).unwrap();
            }
            std::fs::write(root.join("src/hack.rs"), format!("{}\nfn unused() {{}}\n", concat!("#[allow(", "dead_code)]"))).unwrap();
            std::fs::write(root.join("src/app.js"), format!("// {}\nconsole.log(1);\n", concat!("eslint", "-disable-next-line"))).unwrap();
            std::fs::write(root.join("src/huge.txt"), "line\n".repeat(2005)).unwrap();
            std::fs::write(root.join("README.md"), "# Demo\nTODO: remove stale note\n").unwrap();
            git(&["add", "."]);
            git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

            let rules = vec![
                json!({"id": 1, "active": 1, "scope": "", "text": "Keep fast", "when_json": "{\"path_glob\":\"src/*.rs\"}"}),
                json!({"id": 99, "active": 0, "scope": "", "text": "Old rule"}),
            ];
            let (refs_map, orphans) = scan_rule_refs(&root.to_string_lossy(), &rules);
            let r1_refs = refs_map.get(&1).unwrap();
            assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "tag").count(), 1);
            assert_eq!(r1_refs.iter().filter(|x| x["kind"] == "glob").count(), 8, "glob hits capped at 8");
            assert_eq!(orphans.len(), 1);
            assert_eq!((orphans[0]["rule_id"].as_i64(), orphans[0]["reason"].as_str()), (Some(99), Some("inactive rule")));

            let findings = intent_audit(&root.to_string_lossy(), &[1]);
            let kinds: Vec<&str> = findings.iter().filter_map(|f| f["kind"].as_str()).collect();
            assert!(kinds.contains(&"orphan_rule_tag") && kinds.contains(&"suppression_hack") && kinds.contains(&"monolith") && kinds.contains(&"stale_todo"), "got: {findings:?}");
            assert_eq!(findings.iter().filter(|f| f["kind"] == "suppression_hack").count(), 2);
            assert_eq!(extract_rule_citations("Applied [R1] and verified [R42] ([R1] again)"), vec![1, 42]);
            std::fs::remove_dir_all(&root).ok();
        }

        #[test]
        fn precision_globs_jit_triggers_stopword_filtering_and_one_way_guards() {
            // Brace & pipe globs match real multi-extension and multi-filename rules (R165, R5).
            assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "product-design/web/index.html"));
            assert!(glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "automation/desktop/mac/Pages.swift"));
            assert!(!glob_matches("**/*.{html,css,tsx,jsx,swift,cs}", "cloud/server/db.rs"));
            assert!(glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/Pages.swift"));
            assert!(!glob_matches("*Pages.swift|*index.html|*HiveIDE.cs", "automation/desktop/mac/VoiceEngine.swift"));

            let rules = vec![
                json!({"id":1,"scope":"","text":"Always use CLI subscription logins"}),
                json!({"id":2,"scope":"","text":"Pointing hand cursor","when_json":r#"{"path_glob":"**/*.{html,css,swift}"}"#}),
                json!({"id":3,"scope":"","text":"Use Opus 5.5 for UI design","when_json":r#"{"event":"on_prompt|session_start","keywords":["ui","design"]}"#}),
                json!({"id":4,"scope":"","text":"Attribute agent on outreach emails","when_json":r#"{"tool_glob":"*send_email*|*reply*"}"#}),
                json!({"id":5,"scope":"","text":"Block reels on instagram","when_json":r#"{"domain":"instagram.com|tiktok.com"}"#}),
                json!({"id":6,"scope":"","text":"Build exactly what owner said (hey hive wake word)"}),
            ];
            // SessionStart (empty prompt): excludes JIT rules (R2,R4,R5) AND keyword-only rules (R3)!
            let (s_out, s_ids) = select_context_rules(&rules, "session_start", "/repo", "", true, 900);
            assert!(s_ids.contains(&1) && !s_ids.contains(&2) && !s_ids.contains(&3) && !s_ids.contains(&4) && !s_ids.contains(&5));
            assert!(s_out.contains("JIT/extra rules"));

            // Follow-up prompt with generic words ("what is this hive task rule") must NOT fire R6 ("hey hive")!
            let (_, junk_ids) = select_context_rules(&rules, "on_prompt", "/repo", "what is this hive task rule?", false, 400);
            assert!(junk_ids.is_empty(), "generic prompt falsely matched rules: {junk_ids:?}");

            // Follow-up prompt with explicit keyword "design" fires R3 cleanly.
            let (_, ui_ids) = select_context_rules(&rules, "on_prompt", "/repo", "redesign the UI layout", false, 400);
            assert_eq!(ui_ids, vec![3]);

            // Action-chokepoint JIT triggers catch exact file, tool, and domain with 100% precision.
            assert_eq!(match_jit_rules(&rules, "web/index.html", "edit_file", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![2]);
            assert_eq!(match_jit_rules(&rules, "", "send_email", "", "").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![4]);
            assert_eq!(match_jit_rules(&rules, "", "browser_open", "", "www.instagram.com").iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![5]);

            // One-way shell guards block unexpected Hive kills and outbound email sends, allow atomic swap+reopen.
            assert!(is_one_way_shell("killall HiveIDE").is_some());
            assert!(is_one_way_shell("killall HiveIDE && open -g -a /Applications/Hive.app --args --background").is_none());
            assert!(is_one_way_shell("osascript -e 'tell application \"Mail\" to send msg'").is_some());
        }
    }
}

pub mod sync {
    use serde_json::{json, Value};
    use std::path::Path;
    use std::process::{Command, Stdio};

    const MAX_PATCH: usize = 2 * 1024 * 1024;
    const MAX_FILE: usize = 256 * 1024;
    const MAX_FILES_TOTAL: usize = 2 * 1024 * 1024;

    pub fn is_safe_rel(rel: &str) -> bool {
        let r = rel.trim();
        if r.is_empty() || r.starts_with('/') || r.starts_with('\\') || r.contains('\\') || r.contains(':') || r.contains('\0') {
            return false;
        }
        let low = r.to_ascii_lowercase();
        for seg in low.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." || seg == ".git" || seg == ".hive" {
                return false;
            }
            if seg == ".env" || seg.starts_with(".env.") || seg.ends_with(".pem") || seg.ends_with(".key") || seg.ends_with(".p12") || seg.starts_with("id_rsa") || seg.starts_with("id_ed25519") || seg.contains("secret") || seg.contains("credential") {
                return false;
            }
        }
        true
    }

    fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
        let o = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    pub fn pack(dir: &Path) -> Result<Value, String> {
        if !dir.is_dir() {
            return Err(format!("Folder does not exist: {}", dir.display()));
        }
        let is_git = git_out(dir, &["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true");
        let remote = if is_git { git_out(dir, &["remote", "get-url", "origin"]).unwrap_or_default() } else { String::new() };
        let branch = if is_git { git_out(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default() } else { String::new() };
        let commit = if is_git { git_out(dir, &["rev-parse", "HEAD"]).unwrap_or_default() } else { String::new() };
        let patch = if is_git {
            let out = Command::new("git").arg("-C").arg(dir).args(["diff", "HEAD", "--binary"]).output().ok().filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default();
            if out.len() > MAX_PATCH {
                return Err("Uncommitted diff exceeds 2 MB limit; commit large changes first.".into());
            }
            String::from_utf8_lossy(&out).into_owned()
        } else {
            String::new()
        };
        let mut files = Vec::new();
        let mut total = 0usize;
        if is_git {
            if let Some(list) = git_out(dir, &["ls-files", "--others", "--exclude-standard"]) {
                for rel in list.lines().take(200) {
                    if !is_safe_rel(rel) { continue; }
                    let p = dir.join(rel);
                    let Ok(meta) = std::fs::metadata(&p) else { continue };
                    if !meta.is_file() || meta.len() as usize > MAX_FILE { continue; }
                    let Ok(bytes) = std::fs::read(&p) else { continue };
                    if total + bytes.len() > MAX_FILES_TOTAL { break; }
                    total += bytes.len();
                    files.push(json!({"path": rel, "b64": crate::b64::encode(&bytes)}));
                }
            }
        }
        Ok(json!({"is_git": is_git, "remote": remote, "branch": branch, "commit": commit, "patch": patch, "files": files}))
    }

    fn is_safe_git_ref(r: &str) -> bool {
        let s = r.trim();
        !s.is_empty() && !s.starts_with('-') && !s.contains("..") && !s.contains("@{")
            && s.bytes().all(|b| b > 0x20 && b < 0x7f && !b"~^:?*[\\".contains(&b))
    }

    pub fn apply(dir: &Path, snap: &Value) -> Result<Value, String> {
        let remote = snap["remote"].as_str().unwrap_or("").trim();
        let branch = snap["branch"].as_str().unwrap_or("").trim();
        let commit = snap["commit"].as_str().unwrap_or("").trim();
        if !remote.is_empty() && (remote.starts_with('-') || remote.bytes().any(|b| b < 0x20)) {
            return Err("Invalid git remote URL.".into());
        }
        if !branch.is_empty() && branch != "HEAD" && !is_safe_git_ref(branch) {
            return Err("Invalid git branch ref.".into());
        }
        if !commit.is_empty() && !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid git commit SHA.".into());
        }
        if !dir.exists() {
            if !remote.is_empty() {
                if let Some(parent) = dir.parent() { std::fs::create_dir_all(parent).ok(); }
                let st = Command::new("git").args(["clone", "--", remote]).arg(dir).status().map_err(|e| format!("git clone failed: {e}"))?;
                if !st.success() { return Err(format!("git clone {remote} failed")); }
            } else {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        if dir.join(".git").exists() {
            if !remote.is_empty() {
                let _ = Command::new("git").arg("-C").arg(dir).args(["fetch", "--all", "--prune"]).status();
            }
            let target = if !branch.is_empty() && branch != "HEAD" { branch } else { commit };
            if !target.is_empty() {
                let ok = Command::new("git").arg("-C").arg(dir).args(["checkout", target, "--"]).status().is_ok_and(|s| s.success())
                    || Command::new("git").arg("-C").arg(dir).args(["checkout", target]).status().is_ok_and(|s| s.success());
                if !ok && !branch.is_empty() && branch != "HEAD" {
                    let _ = Command::new("git").arg("-C").arg(dir).args(["checkout", "-B", branch, &format!("origin/{branch}")]).status();
                }
            }
            if !commit.is_empty() && git_out(dir, &["cat-file", "-t", commit]).as_deref() == Some("commit") {
                let _ = Command::new("git").arg("-C").arg(dir).args(["reset", "--hard", commit]).status();
            }
        }
        let patch = snap["patch"].as_str().unwrap_or("");
        if !patch.trim().is_empty() && dir.join(".git").exists() {
            let apply_args = |extra: &[&str]| -> bool {
                let Ok(mut child) = Command::new("git").arg("-C").arg(dir).arg("apply").args(extra).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() else { return false };
                if let Some(mut stdin) = child.stdin.take() {
                    use std::io::Write;
                    let _ = stdin.write_all(patch.as_bytes());
                }
                child.wait().is_ok_and(|s| s.success())
            };
            if !apply_args(&["--allow-empty", "--whitespace=nowarn"]) && !apply_args(&["--3way", "--whitespace=nowarn"]) {
                return Err("Could not apply uncommitted patch cleanly onto server checkout.".into());
            }
        }
        let mut files_synced = 0usize;
        for f in snap["files"].as_array().into_iter().flatten() {
            let rel = f["path"].as_str().unwrap_or("");
            if !is_safe_rel(rel) { continue; }
            let Some(bytes) = f["b64"].as_str().and_then(crate::b64::decode) else { continue };
            let dst = dir.join(rel);
            if let Some(parent) = dst.parent() { std::fs::create_dir_all(parent).ok(); }
            if std::fs::write(&dst, bytes).is_ok() { files_synced += 1; }
        }
        Ok(json!({"ok": true, "path": dir.to_string_lossy(), "branch": branch, "commit": commit, "files_synced": files_synced, "patch_bytes": patch.len()}))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn packs_and_applies_git_diff_and_untracked_while_skipping_secrets() {
            let root = std::env::temp_dir().join(format!("hive-sync-{}", std::process::id()));
            std::fs::remove_dir_all(&root).ok();
            let (src, dst) = (root.join("src"), root.join("dst"));
            std::fs::create_dir_all(&src).unwrap();
            let run = |d: &Path, a: &[&str]| assert!(Command::new("git").arg("-C").arg(d).args(a).status().unwrap().success());
            run(&src, &["init", "-q"]);
            std::fs::write(src.join("app.txt"), "v1\n").unwrap();
            run(&src, &["add", "app.txt"]);
            run(&src, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
            assert!(Command::new("git").args(["clone", "-q"]).arg(&src).arg(&dst).status().unwrap().success());
            std::fs::write(src.join("app.txt"), "v2-uncommitted\n").unwrap();
            std::fs::write(src.join("new_note.txt"), "hello world").unwrap();
            std::fs::write(src.join(".env"), "SECRET=123").unwrap();
            let mut snap = pack(&src).unwrap();
            assert_eq!(snap["files"].as_array().unwrap().len(), 1);
            snap["files"].as_array_mut().unwrap().push(json!({"path":"../escape.txt","b64":"aGk="}));
            let res = apply(&dst, &snap).unwrap();
            assert_eq!(res["files_synced"], 1);
            assert_eq!(std::fs::read_to_string(dst.join("app.txt")).unwrap().replace("\r\n", "\n"), "v2-uncommitted\n");
            assert_eq!(std::fs::read_to_string(dst.join("new_note.txt")).unwrap(), "hello world");
            assert!(!dst.join(".env").exists() && !root.join("escape.txt").exists());
            std::fs::remove_dir_all(&root).ok();
        }

        proptest::proptest! {
            #[test]
            fn prop_b64_roundtrip_and_safe_rel_and_glob_never_panic(
                raw in proptest::collection::vec(proptest::num::u8::ANY, 0..256),
                rel in ".*",
                glob in "[a-zA-Z0-9_./*{},|?-]{0,40}",
                path in "[a-zA-Z0-9_./-]{0,40}",
            ) {
                let enc = crate::b64::encode(&raw);
                proptest::prop_assert_eq!(crate::b64::decode(&enc), Some(raw));
                if is_safe_rel(&rel) {
                    let r = rel.trim();
                    proptest::prop_assert!(!r.is_empty() && !r.starts_with('/') && !r.starts_with('\\') && !r.split('/').any(|s| s == "..") && !r.contains('\0'));
                }
                let _ = crate::rules::glob_matches(&glob, &path);
                if !path.is_empty() {
                    proptest::prop_assert!(crate::rules::glob_matches(&path, &path));
                }
            }
        }

        #[test]
        fn glob_handles_nested_braces_pipes_utf8_and_exponential_cap() {
            assert!(crate::rules::glob_matches("{a,{b,c}}", "a"));
            assert!(crate::rules::glob_matches("{a,{b,c}}", "c"));
            assert!(crate::rules::glob_matches("{a|b,c}", "a"));
            assert!(crate::rules::glob_matches("{a|b,c}", "b"));
            assert!(crate::rules::glob_matches("?", "é"));
            assert!(!crate::rules::glob_matches("{a,b}".repeat(20).as_str(), "z"));
            assert_eq!(crate::normalize_rel_path("file cloud//../cloud/./lib.rs"), "cloud/lib.rs");
            assert_eq!(crate::normalize_host("https://WWW.Example.com:8443/a?b=1"), "example.com");
            assert!(apply(Path::new("/tmp"), &json!({"branch": "--upload-pack=evil"})).is_err());
            assert!(apply(Path::new("/tmp"), &json!({"commit": "--hard"})).is_err());
        }
    }
}
