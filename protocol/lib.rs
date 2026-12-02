//! Shared Hive node protocol: HTTP client, device loop, auto-update, Base64, MCP JSON-RPC, and multi-harness transcript parser.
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
    PathBuf::from(
        std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default(),
    )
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

pub fn call(
    c: &Conf,
    method: &str,
    path: &str,
    body: Option<&Value>,
    secs: u64,
) -> Result<(u16, Value), String> {
    let req = ureq::request(method, &format!("{}{path}", c.server))
        .timeout(Duration::from_secs(secs))
        .set("authorization", &format!("Bearer {}", c.token));
    let res = match body {
        Some(b) => req
            .set("content-type", "application/json")
            .send_string(&b.to_string()),
        None => req.call(),
    };
    let parse = |r: ureq::Response| {
        (
            r.status(),
            serde_json::from_str(&r.into_string().unwrap_or_default()).unwrap_or(Value::Null),
        )
    };
    match res {
        Ok(r) => Ok(parse(r)),
        Err(ureq::Error::Status(_, r)) => Ok(parse(r)),
        Err(e) => Err(e.to_string()),
    }
}

pub fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}})
}
pub fn s(d: &str) -> Value {
    json!({ "type": "string", "description": d })
}
pub fn n(d: &str) -> Value {
    json!({ "type": "number", "description": d })
}
pub fn str_val(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_else(|| {
        if v.is_null() {
            String::new()
        } else {
            v.to_string()
        }
    })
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
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
        std::process::id()
    );
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(&p, &id).ok();
    id
}

pub fn tailnet_asset() -> String {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "hive-tailnet-macos-arm64".into(),
        ("macos", _) => "hive-tailnet-macos-x86_64".into(),
        ("windows", _) => "hive-tailnet-windows.exe".into(),
        (_, arch) => format!("hive-tailnet-linux-{arch}"),
    }
}

static UPDATING: AtomicBool = AtomicBool::new(false);

pub fn run(
    c: Conf,
    node: Node,
    handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static,
) -> ! {
    let (c, handle) = (Arc::new(c), Arc::new(handle));
    let hello = json!({"id":c.id,"kind":node.kind,"name":node.name,"version":DEVICES,"notes":node.notes,"tools":node.tools});
    let (mut last_hello, mut tried) = (
        Instant::now() - Duration::from_secs(3600),
        (String::new(), Instant::now()),
    );
    loop {
        if last_hello.elapsed() > Duration::from_secs(60) {
            match call(&c, "POST", "/api/node/hello", Some(&hello), 20) {
                Ok((200, v)) => {
                    last_hello = Instant::now();
                    let want = v["version"].as_str().unwrap_or("").to_string();
                    let again = tried.0 != want || tried.1.elapsed() > Duration::from_secs(600);
                    if !want.is_empty()
                        && !want.starts_with(DEVICES)
                        && !DEVICES.starts_with(want.as_str())
                        && again
                        && !UPDATING.swap(true, SeqCst)
                    {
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
                        if call(
                            &c,
                            "POST",
                            "/api/node/result",
                            Some(&json!({"id":job["id"],"result":result})),
                            120,
                        )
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
    let next = moved_to
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");
    let p = conf_path("node");
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(
        &p,
        json!({"server":next,"token":c.token,"id":c.id}).to_string(),
    )
    .ok();
    restart_self();
}

fn check_moved_conf(c: &Conf) {
    if c.server.trim_end_matches('/') == "http://127.0.0.1:8790"
        && load("node").is_some_and(|s| s.server.trim_end_matches('/') != "http://127.0.0.1:8790")
    {
        restart_self();
    }
}

fn restart_self() {
    if let Some(a) = app() {
        std::process::Command::new("open")
            .args(["-n", "-g", "-j"])
            .arg(a)
            .status()
            .ok();
        std::process::exit(0);
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = restart(exe);
    }
}

fn app() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    std::env::current_exe()
        .ok()?
        .ancestors()
        .find(|d| d.extension().is_some_and(|x| x == "app"))
        .map(PathBuf::from)
}

pub fn download(package: &str, want: &str) -> Result<(), String> {
    if let Some(a) = app() {
        return download_app(&a, package, want);
    }
    let name = match std::env::consts::OS {
        "macos" => format!("{package}-macos"),
        "windows" => format!("{package}-windows.exe"),
        "linux" => format!("{package}-linux-{}", std::env::consts::ARCH),
        os => return Err(format!("no downloads for {os}")),
    };
    let mut bytes = Vec::new();
    release(&name)?
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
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
    #[cfg(windows)]
    {
        let old = exe.with_extension("old.exe");
        std::fs::remove_file(&old).ok();
        std::fs::rename(&exe, &old).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&new, &exe).map_err(|e| e.to_string())?;
    restart(exe)
}

fn download_app(app: &Path, package: &str, want: &str) -> Result<(), String> {
    let mut bytes = Vec::new();
    release("Hive-Mac.zip")?
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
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
    std::fs::rename(app, &old)
        .and_then(|_| std::fs::rename(&new, app))
        .map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&old).ok();
    std::fs::remove_dir_all(&dir).ok();
    std::process::Command::new("open")
        .args(["-n", "-g", "-j"])
        .arg(app)
        .status()
        .map_err(|e| e.to_string())?;
    std::process::exit(0)
}

fn restart(exe: PathBuf) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        return Err(std::process::Command::new(exe)
            .args(std::env::args().skip(1))
            .exec()
            .to_string());
    }
    #[allow(unreachable_code)]
    {
        std::process::Command::new(exe)
            .args(std::env::args().skip(1))
            .spawn()
            .map_err(|e| e.to_string())?;
        std::process::exit(0)
    }
}

pub mod b64 {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                out.push(if i <= c.len() {
                    T[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                });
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
    const VERSIONS: [&str; 5] = [
        "2026-07-28",
        "2025-11-25",
        "2025-06-18",
        "2025-03-26",
        "2024-11-05",
    ];
    pub fn answer(
        m: &Value,
        instructions: &str,
        tools: impl FnOnce() -> Vec<Value>,
        call: impl FnOnce(&str, &Value) -> (bool, String, Vec<String>),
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
                return err(
                    -32022,
                    "Unsupported protocol version".into(),
                    json!({"supported":VERSIONS,"requested":v}),
                );
            }
        }
        let info = json!({"name":"hive","version":crate::VERSION});
        let mut caps = json!({"capabilities":{"tools":{}}});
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
                caps["protocolVersion"] = json!(if VERSIONS[1..].contains(&w) {
                    w
                } else {
                    VERSIONS[1]
                });
                caps["serverInfo"] = info;
                ok(caps)
            }
            "ping" => ok(json!({})),
            "tools/list" => ok(json!({"tools":tools()})),
            "tools/call" => {
                let (success, text, images) = call(
                    m["params"]["name"].as_str().unwrap_or(""),
                    &m["params"]["arguments"],
                );
                let mut content = vec![json!({"type":"text","text":text})];
                for u in &images {
                    if let Some((mime, data)) = u
                        .strip_prefix("data:")
                        .and_then(|u| u.split_once(";base64,"))
                    {
                        content.push(json!({"type":"image","data":data,"mimeType":mime}));
                    }
                }
                ok(json!({"content":content,"isError":!success}))
            }
            meth => err(-32601, format!("Hive has no {meth}"), Value::Null),
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn answers_both_eras() {
            let tools =
                || vec![json!({"name":"info","description":"d","inputSchema":{"type":"object"}})];
            let a = |m: Value| answer(&m, "use it well", tools, |_, _| unreachable!());
            let init = a(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
            assert_eq!(
                (
                    &init["result"]["protocolVersion"],
                    &init["result"]["instructions"]
                ),
                (&json!("2025-06-18"), &json!("use it well"))
            );
            assert_eq!(
                a(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}))
                    .unwrap()["result"]["protocolVersion"],
                "2025-11-25"
            );
            assert!(a(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
            let mod_p = |v: &str| json!({"_meta":{"io.modelcontextprotocol/protocolVersion":v}});
            let f = a(json!({"id":"d","method":"server/discover","params":mod_p("2026-07-28")}))
                .unwrap();
            assert_eq!(
                (
                    f["result"]["supportedVersions"][0].clone(),
                    f["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"].clone()
                ),
                (json!("2026-07-28"), json!("hive"))
            );
            let old =
                a(json!({"id":9,"method":"tools/list","params":mod_p("1900-01-01")})).unwrap();
            assert_eq!(
                (&old["error"]["code"], &old["error"]["data"]["requested"]),
                (&json!(-32022), &json!("1900-01-01"))
            );
            assert_eq!(a(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":mod_p("2026-07-28")})).unwrap(), json!({"jsonrpc":"2.0","id":2,"result":{"tools":tools(),"resultType":"complete"}}));
            let call = answer(&json!({"jsonrpc":"2.0","id":"3","method":"tools/call","params":{"name":"shot","arguments":{"a":1}}}), "", tools, |n, a| { assert_eq!((n, a), ("shot", &json!({"a":1}))); (true, "here".into(), vec!["data:image/jpeg;base64,AAAA".into()]) }).unwrap();
            assert_eq!(
                (call["id"].clone(), call["result"].clone()),
                (
                    json!("3"),
                    json!({"isError":false,"resultType":"complete","content":[{"type":"text","text":"here"},{"type":"image","data":"AAAA","mimeType":"image/jpeg"}]})
                )
            );
            assert_eq!(
                answer(
                    &json!({"id":4,"method":"tools/call","params":{"name":"x"}}),
                    "",
                    tools,
                    |_, _| (false, "no".into(), vec![])
                )
                .unwrap()["result"]["isError"],
                true
            );
            assert_eq!(
                a(json!({"id":5,"method":"resources/list"})).unwrap()["error"]["code"],
                -32601
            );
        }
    }
}

pub mod transcript {
    use serde_json::{json, Value};
    pub const CONTEXT_CHARS: usize = 200_000;
    pub const MESSAGE_CHARS: usize = 20_000;
    pub fn extract_user_request(raw: &str) -> String {
        if let Some(i) = raw.find("<USER_REQUEST>") {
            let r = &raw[i + 14..];
            return r.split("</USER_REQUEST>").next().unwrap_or(r).trim().into();
        }
        raw.split("<ADDITIONAL_METADATA>")
            .next()
            .unwrap_or(raw)
            .trim()
            .into()
    }
    pub fn text_content(v: &Value) -> String {
        if let Some(s) = v.as_str() {
            return s.into();
        }
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                b["text"]
                    .as_str()
                    .or(b["input_text"].as_str())
                    .or(b["output_text"].as_str())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn parse_conversation(raw: &str) -> Value {
        let mut msgs = Vec::new();
        for line in raw.lines() {
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match row["type"].as_str().unwrap_or("") {
                "system" if row["subtype"] == "compact_boundary" => msgs.clear(),
                "CHECKPOINT" => {
                    msgs.clear();
                    let t = row["content"].as_str().unwrap_or("").trim();
                    if !t.is_empty() {
                        msgs.push(json!({"role":"user","content":t}));
                    }
                }
                "user" | "assistant" if row["message"].is_object() => {
                    msgs.push(row["message"].clone())
                }
                "USER_INPUT" => {
                    let t = extract_user_request(row["content"].as_str().unwrap_or(""));
                    if !t.is_empty() {
                        msgs.push(json!({"role":"user","content":t}));
                    }
                }
                "PLANNER_RESPONSE" => {
                    let t = row["content"].as_str().unwrap_or("").trim();
                    if !t.is_empty() {
                        msgs.push(json!({"role":"assistant","content":t}));
                    }
                }
                "response_item" if row["payload"]["type"] == "message" => {
                    if let Some(role @ ("user" | "assistant")) = row["payload"]["role"].as_str() {
                        let t = text_content(&row["payload"]["content"]);
                        if !t.trim().is_empty() {
                            msgs.push(json!({"role":role,"content":t.trim()}));
                        }
                    }
                }
                _ => {}
            }
        }
        let (mut kept, mut used) = (Vec::new(), 0);
        for m in msgs.iter().rev() {
            let t = m.to_string();
            let m = if t.len() <= MESSAGE_CHARS {
                m.clone()
            } else {
                let mut e = MESSAGE_CHARS;
                while !t.is_char_boundary(e) {
                    e -= 1;
                }
                json!({"role":m["role"],"content":format!("{}… (cut)", &t[..e])})
            };
            used += t.len().min(MESSAGE_CHARS);
            if used > CONTEXT_CHARS {
                break;
            }
            kept.push(m);
        }
        if kept.len() < msgs.len() {
            kept.push(json!({"role":"user","content":format!("({} earlier messages left out)", msgs.len() - kept.len())}));
        }
        kept.reverse();
        json!(kept)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parses_all_three_harness_formats() {
            let raw = [json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nhello agy\n</USER_REQUEST>"}), json!({"type":"SYSTEM_MESSAGE","content":"echo"}), json!({"type":"PLANNER_RESPONSE","content":"hi from agy"}), json!({"type":"response_item","payload":{"type":"reasoning","text":"hidden"}}), json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello codex"}]}})].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
            let arr = parse_conversation(&raw);
            let a = arr.as_array().unwrap();
            assert_eq!(
                (
                    a.len(),
                    a[0]["content"].clone(),
                    a[1]["content"].clone(),
                    a[2]["content"].clone()
                ),
                (
                    3,
                    json!("hello agy"),
                    json!("hi from agy"),
                    json!("hello codex")
                )
            );
        }
    }
}
