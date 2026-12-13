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
    let mut t = json!({"name":name,"description":description,"icons":hive_icons(),"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}});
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
            assert_eq!(crate::tool("add_task", "d", json!({}), &[])["icons"][1]["mimeType"], "image/png");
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
    use serde_json::Value;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    pub fn glob_matches(glob: &str, path: &str) -> bool {
        let (g, p) = (glob.trim().replace('\\', "/"), path.trim().replace('\\', "/"));
        if g.is_empty() || g == "*" { return true; }
        if p.is_empty() { return false; }
        let (gb, pb) = (g.as_bytes(), p.as_bytes());
        let (mut gi, mut pi, mut star_g, mut star_p) = (0usize, 0usize, None, 0usize);
        while pi < pb.len() {
            if gi < gb.len() && (gb[gi] == b'?' || gb[gi].eq_ignore_ascii_case(&pb[pi])) {
                gi += 1; pi += 1;
            } else if gi < gb.len() && gb[gi] == b'*' {
                while gi < gb.len() && gb[gi] == b'*' { gi += 1; }
                star_g = Some(gi); star_p = pi;
            } else if let Some(sg) = star_g {
                star_p += 1; pi = star_p; gi = sg;
            } else { return false; }
        }
        while gi < gb.len() && gb[gi] == b'*' { gi += 1; }
        gi == gb.len()
    }

    pub fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
        let raw = r["when_json"].as_str().unwrap_or("").trim();
        let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
        let Some(obj) = w.as_object() else { return true };
        if let Some(ev) = obj.get("event").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !ev.split('|').any(|e| e.trim().eq_ignore_ascii_case(event)) { return false; }
        }
        if let Some(glob) = obj.get("path_glob").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
            if !glob_matches(glob, target_path) { return false; }
        }
        if let Some(kws) = obj.get("keywords").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            if !prompt_low.is_empty() && !kws.iter().filter_map(Value::as_str).any(|k| !k.is_empty() && prompt_low.contains(&k.to_lowercase())) {
                return false;
            }
        }
        true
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

    pub fn is_verify_command(cmd: &str) -> bool {
        let low = cmd.to_ascii_lowercase();
        ["cargo test", "cargo check", "cargo clippy", "cargo build", "swiftc", "chat.test.sh", "node --test", "npm test", "pytest", "go test", "dotnet build", "dotnet test", "jest", "vitest", "privacy.test.mjs", "browser.test.cjs", "browser_read", "browser_screenshot", "mac_screenshot"]
            .iter().any(|k| low.contains(k))
    }

    pub fn run_check_cmd(cmd: &str, cwd: &Path, timeout_secs: u64) -> Result<(), String> {
        let mut c = if cfg!(windows) {
            let mut p = Command::new("cmd"); p.args(["/C", cmd]); p
        } else {
            let mut p = Command::new("sh"); p.args(["-c", cmd]); p
        };
        let mut child = c.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().map_err(|e| format!("spawn failed: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    let out = child.wait_with_output().ok();
                    if st.success() { return Ok(()); }
                    let err = out.map(|o| {
                        let se = String::from_utf8_lossy(&o.stderr);
                        if !se.trim().is_empty() { se.into_owned() } else { String::from_utf8_lossy(&o.stdout).into_owned() }
                    }).unwrap_or_default();
                    return Err(err.trim().chars().take(400).collect());
                }
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill(); let _ = child.wait();
                    return Err(format!("check_cmd timed out after {timeout_secs}s"));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    pub fn bloat_report(folder: &str) -> Option<String> {
        let (mut added, mut deleted, mut biggest) = (0usize, 0usize, None::<(String, usize)>);
        if let Ok(o) = Command::new("git").args(["-C", folder, "diff", "HEAD", "--shortstat"]).output() {
            let s = String::from_utf8_lossy(&o.stdout);
            let num = |kw: &str| s.split(',').find(|p| p.contains(kw)).and_then(|p| p.split_whitespace().next()).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            added += num("insertion"); deleted += num("deletion");
        }
        if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
            for rel in String::from_utf8_lossy(&o.stdout).lines().take(200) {
                let low = rel.to_ascii_lowercase();
                if low.ends_with(".lock") || low.ends_with("-lock.json") || low.contains(".min.") || low.starts_with(".hive/") { continue; }
                let path = Path::new(folder).join(rel);
                if std::fs::metadata(&path).is_ok_and(|m| !m.is_file() || m.len() > 512 * 1024) { continue; }
                if let Ok(bytes) = std::fs::read(&path) {
                    if bytes.iter().take(1024).any(|&b| b == 0) { continue; }
                    let lines = bytes.iter().filter(|&&b| b == b'\n').count() + usize::from(!bytes.is_empty() && *bytes.last().unwrap() != b'\n');
                    added += lines;
                    if biggest.as_ref().is_none_or(|(_, n)| lines > *n) { biggest = Some((rel.into(), lines)); }
                }
            }
        }
        let max_new = biggest.as_ref().map(|(_, n)| *n).unwrap_or(0);
        if (added > 250 && added > deleted.saturating_mul(4)) || max_new > 300 {
            let extra = biggest.filter(|(_, n)| *n > 200).map(|(f, n)| format!(" (largest new file `{f}`: {n} lines)")).unwrap_or_default();
            return Some(format!("Anti-bloat guard: +{added} / -{deleted} uncommitted lines{extra}. Consolidate repeated logic, reuse existing helpers, delete dead/legacy code, and re-verify tests."));
        }
        None
    }

    pub fn diff_risk_tier(folder: &str) -> (u8, String, Vec<String>) {
        let Ok(o) = Command::new("git").args(["-C", folder, "diff", "HEAD", "--numstat"]).output() else { return (0, String::new(), vec![]); };
        let (mut added, mut deleted, mut files, mut sensitive) = (0usize, 0usize, Vec::new(), false);
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let mut cols = line.split('\t');
            let a = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let d = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let Some(f) = cols.next().filter(|s| !s.is_empty()) else { continue };
            added += a; deleted += d;
            let low = f.to_ascii_lowercase();
            if is_protected_path(f) || ["db.rs", "p2p", "auth", "cred", "vm.rs", "migration", ".github/workflows"].iter().any(|k| low.contains(k)) {
                sensitive = true;
            }
            files.push(f.to_string());
        }
        if files.is_empty() { return (0, String::new(), files); }
        let stat = format!("+{} -{} across {} file{}", added, deleted, files.len(), if files.len() == 1 { "" } else { "s" });
        let tier = if sensitive || (added + deleted > 250 && files.len() >= 5) { 2 } else if added + deleted <= 80 && files.len() <= 3 && files.iter().all(|f| f.ends_with(".md") || f.ends_with(".txt")) { 0 } else { 1 };
        (tier, stat, files)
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
        if r.is_empty() || r.starts_with('/') || r.starts_with('\\') || r.contains('\\') || r.contains(':') {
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

    pub fn apply(dir: &Path, snap: &Value) -> Result<Value, String> {
        let remote = snap["remote"].as_str().unwrap_or("").trim();
        let branch = snap["branch"].as_str().unwrap_or("").trim();
        let commit = snap["commit"].as_str().unwrap_or("").trim();
        if !dir.exists() {
            if !remote.is_empty() {
                if let Some(parent) = dir.parent() { std::fs::create_dir_all(parent).ok(); }
                let st = Command::new("git").args(["clone", remote]).arg(dir).status().map_err(|e| format!("git clone failed: {e}"))?;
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
                let ok = Command::new("git").arg("-C").arg(dir).args(["checkout", target]).status().is_ok_and(|s| s.success());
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
    }
}
