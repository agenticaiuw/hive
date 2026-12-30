//! Shared Hive node protocol: HTTP client, Cloudflare Edge transport, device loop, auto-update, Base64, and MCP JSON-RPC.
pub mod diff_budget;
pub mod embeddings;
pub mod p2p;
pub mod process;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("HIVE_GIT");
pub const DEVICES: &str = env!("HIVE_DEVICES");
pub const BUILD_TS: &str = env!("HIVE_BUILD_TS");
pub const RELEASES: &str = "https://hive-releases.pages.dev/latest";
pub const RELEASES_FALLBACK: &str = "https://github.com/agenticaiuw/hive/releases/download/latest";

pub fn release(name: &str) -> Result<ureq::Response, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(60))
        .build();
    let base = std::env::var("HIVE_RELEASES_URL").ok().map(|v| v.trim_end_matches('/').to_string()).filter(|v| !v.is_empty());
    let primary = base.as_deref().unwrap_or(RELEASES);
    match agent.get(&format!("{primary}/{name}")).call() {
        Ok(r) => Ok(r),
        Err(first_err) => agent
            .get(&format!("{RELEASES_FALLBACK}/{name}"))
            .call()
            .map_err(|_| first_err.to_string()),
    }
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
    let mut cur = raw.trim().to_string();
    loop {
        while let Some(rest) = cur.strip_prefix("file ") {
            cur = rest.trim().to_string();
        }
        let stripped = cur.replace('\\', "/");
        let abs = stripped.starts_with('/');
        let mut parts: Vec<&str> = Vec::new();
        for seg in stripped.split('/') {
            match seg {
                "" | "." => {}
                ".." => { parts.pop(); }
                other => parts.push(other),
            }
        }
        let next_raw = if abs { format!("/{}", parts.join("/")) } else { parts.join("/") };
        let next = next_raw.trim().to_string();
        if next == cur {
            return next;
        }
        cur = next;
    }
}

pub fn run_timed_cmd(cmd: std::process::Command, timeout_secs: u64) -> Result<(bool, String, String), String> {
    process::run_timed_cmd(cmd, timeout_secs)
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

pub const HIVE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#fad973"/><stop offset="100%" stop-color="#d4931d"/></linearGradient></defs><rect width="64" height="64" rx="14" fill="#1b1713"/><polygon points="21,14 43,14 53,32 43,50 21,50 11,32" fill="url(#g)" stroke="url(#g)" stroke-width="4" stroke-linejoin="round"/><path d="M27 16h13" stroke="#fff7dc" stroke-width="2.2" stroke-linecap="round" opacity=".8"/></svg>"##;

pub fn hive_icons() -> Value {
    json!([
        {"src": "https://raw.githubusercontent.com/agenticaiuw/hive/main/product-design/icon.png", "mimeType": "image/png", "sizes": ["180x180"]},
        {"src": format!("data:image/svg+xml;base64,{}", b64::encode(HIVE_SVG)), "mimeType": "image/svg+xml", "sizes": ["any"]}
    ])
}

pub fn hive_tool_icons() -> Value {
    hive_icons()
}

pub fn tool_with_meta(name: &str, description: &str, props: Value, required: &[&str], meta: Option<Value>) -> Value {
    let mut t = json!({"name":name,"description":description,"icons":hive_tool_icons(),"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}});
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

pub fn is_ephemeral_workspace_dir(folder: &str) -> bool {
    let raw_low = folder.trim().trim_matches(&['/', '\\'][..]).to_ascii_lowercase();
    if raw_low.is_empty() || matches!(raw_low.as_str(), "scratch" | "general" | "_general") {
        return true;
    }
    let low = canonical_folder(folder).replace('\\', "/").trim().trim_end_matches('/').to_ascii_lowercase();
    let segs: Vec<&str> = low.split('/').filter(|s| !s.is_empty()).collect();
    let last = *segs.last().unwrap_or(&"");
    low.is_empty() || low == "/" || matches!(low.as_str(), "/tmp" | "/private/tmp" | "/var/tmp" | "/private/var/tmp")
        || segs.iter().any(|s| s.starts_with("hive-e2e-")) || low.contains("/state/work/")
        || ((low.starts_with("/var/folders/") || low.starts_with("/private/var/folders/")) && (low.ends_with("/t") || last.chars().all(|c| c.is_ascii_digit()) || segs.iter().any(|s| matches!(*s, "work" | "state" | "scratch" | "temp" | "tmp"))))
        || (segs.len() == 2 && matches!(segs[0], "users" | "home"))
        || (segs.len() == 3 && matches!(segs[0], "users" | "home") && matches!(last, "desktop" | "downloads"))
        || low.contains("/.gemini/antigravity/brain/") || low.contains("/.gemini/antigravity-cli/brain/")
        || low.contains("/.t3/scratch/") || low.contains("/scratch-workspaces/") || low.contains("/scratchpad/") || low.contains("/documents/codex/")
        || (last == "scratch" && (segs.iter().any(|s| matches!(*s, ".gemini" | ".claude" | ".codex" | ".cursor" | ".t3" | "brain" | "tmp" | "temp")) || low.starts_with("/tmp/") || low.starts_with("/private/tmp/") || low.starts_with("/var/tmp/")))
}

pub fn infer_project(folder: &str) -> String {
    let canon = canonical_folder(folder);
    if is_ephemeral_workspace_dir(&canon) { return String::new(); }
    Path::new(&canon).file_name().and_then(|n| n.to_str())
        .map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty() && s != "/" && s != ".").unwrap_or_default()
}

pub fn folder_matches(folder: &str, scope_folder: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(&['/', '\\'][..]).to_string();
    let (fr, vr, fc, vc) = (norm(folder), norm(scope_folder), canonical_folder(folder), canonical_folder(scope_folder));
    let within = |a: &str, b: &str| !a.is_empty() && !b.is_empty() && (a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('/') || r.starts_with('\\')));
    // Bidirectional ancestor/descendant match so opening a repo root also loads child-folder rules while keeping sibling folders isolated.
    within(&fr, &vr) || within(&vr, &fr) || within(&fc, &vc) || within(&vc, &fc) || within(&fc, &vr) || within(&vr, &fc) || within(&fr, &vc) || within(&vc, &fr)
}
pub fn short(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        t.into()
    } else {
        t.chars().take(n).collect::<String>() + "…"
    }
}

pub fn is_noisy_question_title(raw: &str) -> bool {
    let l = raw.trim();
    l.is_empty() || l.contains("??") || (l.ends_with('?') && l.chars().count() < 24)
}

fn is_image_ext(low: &str) -> bool {
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".tiff"].iter().any(|e| low.ends_with(e))
}

fn strip_attachment_prefix(mut s: &str) -> (&str, Option<&'static str>) {
    let mut fallback: Option<&'static str> = None;
    loop {
        let t = s.trim_start();
        let Some(rest) = t.strip_prefix('[') else { break };
        let closed = rest.find(']');
        let inner = closed.map_or(rest, |e| &rest[..e]).trim();
        let low = inner.to_ascii_lowercase();
        let kind = ["image", "file", "attachment"].into_iter().find_map(|tag| {
            let after = low.strip_prefix(tag)?;
            if closed.is_none() && !after.contains(':') { return None; }
            let ok = if tag == "attachment" {
                after.is_empty() || after.starts_with([':', ' ', '#']) || after.starts_with(|c: char| c.is_ascii_digit())
            } else {
                let a = after.trim_start();
                let digits = a.trim_start_matches(|c: char| c.is_ascii_digit());
                a.is_empty() || a.starts_with(':') || (digits.len() < a.len() && (digits.is_empty() || digits.starts_with(':')))
            };
            ok.then_some(if tag == "image" || is_image_ext(&low) { "Image attachment" } else { "File attachment" })
        });
        let Some(k) = kind else { break };
        if fallback.is_none() || k == "Image attachment" { fallback = Some(k); }
        s = closed.map_or("", |e| rest[e + 1..].trim_start_matches([' ', '\t', '-', '—', '·', ':']));
    }
    (s.trim(), fallback)
}

pub fn derive_session_title(raw: &str, project: &str) -> String {
    let mut line = "";
    let mut att_fallback: Option<&'static str> = None;
    for raw_line in raw.lines() {
        let t = raw_line.trim();
        if t.is_empty() { continue; }
        if t.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("attachment:")) {
            let k = if is_image_ext(&t.to_ascii_lowercase()) { "Image attachment" } else { "File attachment" };
            if att_fallback.is_none() || k == "Image attachment" { att_fallback = Some(k); }
            continue;
        }
        let (cleaned, fb) = strip_attachment_prefix(t);
        if let Some(k) = fb { if att_fallback.is_none() || k == "Image attachment" { att_fallback = Some(k); } }
        if !cleaned.is_empty() { line = cleaned; break; }
    }
    let mut s = line.split_whitespace().collect::<Vec<_>>().join(" ");
    while let Some((cmd, tail)) = s.strip_prefix('/').and_then(|r| r.split_once(' ')) {
        if cmd.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) { s = tail.trim().into(); } else { break }
    }
    // Strip leading conversational/dictation fillers so titles start with the actual subject.
    const FILLERS: &[&str] = &[
        "oh so i was just thinking", "just for these things like in", "just for these things like", "just for these things",
        "we also need to make sure", "also at the same time", "and also at the same time",
        "i need to be able to", "i need a way to", "i need to", "i want to", "keep trying to",
        "help me", "and also", "also", "hey hive", "hey", "ok so", "okay so", "well", "actually",
        "just", "so", "um", "uh", "like", "please", "can you", "could you",
    ];
    for _ in 0..5 {
        let low = s.to_ascii_lowercase();
        let mut stripped = false;
        for f in FILLERS {
            if let Some(rest) = low.strip_prefix(f) {
                let tail = &s[f.len()..];
                let next_ok = rest.is_empty() || rest.starts_with([' ', ',', ':', ';', '-', '—']);
                if next_ok {
                    let clean = tail.trim_start_matches([' ', ',', ':', ';', '-', '—']);
                    if clean.chars().count() >= 10 {
                        s = clean.to_string();
                        stripped = true;
                        break;
                    }
                }
            }
        }
        if !stripped { break; }
    }
    // Collapse spoken hesitation fillers ("um", "uh") inside dictated prompts.
    let collapsed: Vec<&str> = s.split_whitespace().filter(|w| !matches!(w.trim_matches([',', '.', ';']).to_ascii_lowercase().as_str(), "um" | "uh")).collect();
    if !collapsed.is_empty() { s = collapsed.join(" "); }
    if let Some(p) = s.find('(') { if p >= 6 && (!s[p..].contains(')') || s.chars().count() > 44) { s = s[..p].trim().into(); } }
    s = s.trim_end_matches(['?', '!', '.', ',', ':', ';', '…', ' ']).trim().into();
    if s.chars().count() > 52 {
        let mut cut: String = s.chars().take(52).collect();
        if let Some(sp) = cut.rfind(' ') { if sp >= 18 { cut.truncate(sp); } }
        s = cut.trim().into();
    }
    // Trim dangling trailing connector words after truncation.
    const TRAIL: &[&str] = &["like", "and", "or", "the", "a", "an", "to", "for", "with", "of", "in", "on", "that", "this", "is", "are", "was", "be", "my", "our", "same"];
    loop {
        let t = s.trim_end_matches(['?', '!', '.', ',', ':', ';', '…', ' ']).trim();
        let Some((head, last)) = t.rsplit_once(' ') else { s = t.into(); break; };
        if head.chars().count() >= 14 && TRAIL.contains(&last.to_ascii_lowercase().as_str()) {
            s = head.trim().into();
        } else {
            s = t.into();
            break;
        }
    }
    if s.is_empty() {
        if let Some(fb) = att_fallback { return fb.into(); }
    }
    let named_project = !project.trim().is_empty() && !matches!(project.trim().to_ascii_lowercase().as_str(), "scratch" | "general" | "_general");
    if named_project && (s.is_empty() || is_noisy_question_title(line)) {
        let p = project.split(['_', '-']).filter(|w| !w.is_empty()).map(|w| { let mut c = w.chars(); c.next().map(|h| format!("{}{}", h.to_ascii_uppercase(), c.as_str())).unwrap_or_default() }).collect::<Vec<_>>().join(" ");
        if !p.is_empty() { return p; }
    }
    let mut c = s.chars();
    match c.next() { Some(h) if h.is_ascii_lowercase() => format!("{}{}", h.to_ascii_uppercase(), c.as_str()), _ => s }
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

fn build_hello_payload(c: &Conf, node: &Node, vitals: Option<fn() -> Value>) -> Value {
    let mut hello = json!({"id":c.id,"kind":node.kind,"name":node.name,"version":DEVICES,"notes":node.notes,"tools":node.tools});
    if let Some(v) = vitals.map(|f| f()).filter(|v| !v.is_null()) { hello["vitals"] = v; }
    hello
}
pub fn run(c: Conf, node: Node, handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static) -> ! { run_with_vitals(c, node, None, handle) }
pub fn run_with_vitals(c: Conf, node: Node, vitals: Option<fn() -> Value>, handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static) -> ! {
    let (c, handle) = (Arc::new(c), Arc::new(handle));
    let (mut last_hello, mut tried, mut last_rel, mut err_streak) = (
        Instant::now() - Duration::from_secs(3600),
        (String::new(), Instant::now()),
        Instant::now(),
        0u32,
    );
    loop {
        if last_hello.elapsed() > Duration::from_secs(60) {
            let hello = build_hello_payload(&c, &node, vitals);
            match call(&c, "POST", "/api/node/hello", Some(&hello), 20) {
                Ok((200, v)) => {
                    last_hello = Instant::now();
                    err_streak = 0;
                    let can_upd = can_self_update(node.package);
                    let srv_diff = can_upd && should_update(DEVICES, v["version"].as_str().unwrap_or(""));
                    let want = if can_upd && ((srv_diff && last_rel.elapsed() > Duration::from_secs(300)) || last_rel.elapsed() > Duration::from_secs(1800)) {
                        last_rel = Instant::now();
                        latest_release_update().unwrap_or_default()
                    } else { String::new() };
                    let again = tried.0 != want || tried.1.elapsed() > Duration::from_secs(600);
                    if can_upd && should_update(VERSION, &want) && again && !UPDATING.swap(true, SeqCst) {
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
                    err_streak = err_streak.saturating_add(1);
                    std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
                    continue;
                }
                Err(e) => {
                    eprintln!("hello: {e}");
                    check_moved_conf(&c);
                    err_streak = err_streak.saturating_add(1);
                    std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
                    continue;
                }
            }
        }
        match call(&c, "GET", &format!("/api/node/next?id={}", c.id), None, 40) {
            Ok((200, job)) => {
                err_streak = 0;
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
            Ok((204, _)) => { err_streak = 0; }
            Ok((410, v)) => follow_move(&c, v["moved_to"].as_str()),
            Ok((st, v)) => {
                eprintln!("next: {st} {v}");
                check_moved_conf(&c);
                err_streak = err_streak.saturating_add(1);
                last_hello = Instant::now() - Duration::from_secs(61);
                std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
            }
            Err(e) => {
                eprintln!("next: {e}");
                check_moved_conf(&c);
                err_streak = err_streak.saturating_add(1);
                last_hello = Instant::now() - Duration::from_secs(61);
                std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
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
    !want.is_empty() && have != "dev" && want != "dev" && !want.starts_with(have) && !have.starts_with(want)
}
fn parse_http_date(raw: &str) -> Option<u64> {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    if toks.len() < 5 { return None; }
    let d: i64 = toks[1].parse().ok()?;
    let m: i64 = match toks[2] { "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4, "May" => 5, "Jun" => 6, "Jul" => 7, "Aug" => 8, "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12, _ => return None };
    let mut y: i64 = toks[3].parse().ok()?;
    let mut t = toks[4].split(':');
    let (hh, mm, ss): (i64, i64, i64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    if !(1..=31).contains(&d) || !(0..24).contains(&hh) || !(0..60).contains(&mm) || !(0..=60).contains(&ss) || y < 1970 { return None; }
    if m <= 2 { y -= 1; }
    let (era, yoe, mp) = (y.div_euclid(400), y.rem_euclid(400), m + if m > 2 { -3 } else { 9 });
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + d - 1 - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}
fn should_update_from_release(have: &str, have_ts: u64, want: &str, rel_ts: u64) -> bool {
    should_update(have, want) && (have_ts == 0 || rel_ts > have_ts.saturating_add(120))
}
fn can_self_update_with(package: &str, have: &str, has_repo: bool) -> bool { !package.is_empty() && have != "dev" && !has_repo }
fn can_self_update(package: &str) -> bool { can_self_update_with(package, VERSION, std::env::var_os("HIVE_REPO").is_some()) }
fn check_update_cooldown(stamp: &Path, want: &str, now_s: u64) -> Result<(), String> {
    if let Ok(raw) = std::fs::read_to_string(stamp) {
        let mut it = raw.split_whitespace();
        let (ts, prev) = (it.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0), it.next().unwrap_or(""));
        if now_s < ts.saturating_add(600) || (prev == want && now_s < ts.saturating_add(86_400)) {
            return Err(format!("self-update cooldown active for {want} (last {prev} at {ts})"));
        }
    }
    let _ = std::fs::write(stamp, format!("{now_s} {want}"));
    Ok(())
}
pub fn latest_release_update() -> Option<String> {
    if VERSION == "dev" { return None; }
    let resp = release("version").ok()?;
    let rel_ts = resp.header("last-modified").and_then(parse_http_date)?;
    let want = resp.into_string().ok()?.trim().to_string();
    should_update_from_release(VERSION, BUILD_TS.parse::<u64>().unwrap_or(0), &want, rel_ts).then_some(want)
}
fn is_installed_app_path(app: &Path) -> bool {
    app.file_name().is_some_and(|n| n == "Hive.app") && app.parent().is_some_and(|p| p == Path::new("/Applications") || p.ends_with("Applications"))
}
fn restart_self() { if let Ok(exe) = std::env::current_exe() { let _ = restart(exe); } }
fn app() -> Option<PathBuf> {
    cfg!(target_os = "macos").then(|| std::env::current_exe().ok()?.ancestors().find(|d| d.extension().is_some_and(|x| x == "app")).map(PathBuf::from)).flatten()
}
pub fn download(package: &str, want: &str) -> Result<(), String> {
    if !can_self_update(package) || !should_update(VERSION, want) { return Err(format!("skipping self-update for {package:?} ({VERSION} -> {want})")); }
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    check_update_cooldown(&std::env::temp_dir().join(format!("hive-self-update-{package}.stamp")), want, now_s)?;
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

fn atomic_swap_bundle(new: &Path, app: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        extern "C" { fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32; }
        if let (Ok(a), Ok(b)) = (CString::new(new.as_os_str().as_encoded_bytes()), CString::new(app.as_os_str().as_encoded_bytes())) {
            if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), 0x0000_0002) } == 0 { return Ok(()); }
        }
    }
    let old = app.with_extension("old");
    std::fs::remove_dir_all(&old).ok();
    std::fs::rename(app, &old).and_then(|_| std::fs::rename(new, app)).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&old).ok();
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum AppUpdateAction {
    StagePending,
    SwapAndRestart,
}

#[cfg(any(target_os = "macos", test))]
fn choose_app_update_action(hive_ide_running: bool) -> AppUpdateAction {
    if hive_ide_running { AppUpdateAction::StagePending } else { AppUpdateAction::SwapAndRestart }
}

#[cfg(any(target_os = "macos", test))]
fn is_notarized_and_stapled_result(spctl_ok: bool, stapler_ok: bool) -> bool {
    spctl_ok && stapler_ok
}

#[cfg(any(target_os = "macos", test))]
fn stale_safari_plugin_paths(pluginkit_output: &str, expected_appex: &Path) -> Vec<String> {
    let want = expected_appex.to_string_lossy();
    let mut out = Vec::new();
    for raw in pluginkit_output.lines() {
        let line = raw.trim();
        let path = line
            .rsplit_once('\t')
            .map(|(_, p)| p.trim())
            .or_else(|| line.rfind(" /").map(|i| line[i + 1..].trim()))
            .unwrap_or("");
        if path.starts_with('/') && path.ends_with(".appex") && path != want.as_ref() && !out.iter().any(|x| x == path) {
            out.push(path.to_string());
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn stage_pending_app_bundle(new_app: &Path, pending_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(pending_dir).map_err(|e| e.to_string())?;
    let tmp = pending_dir.join(format!(".Hive.app.tmp.{}", std::process::id()));
    let dest = pending_dir.join("Hive.app");
    std::fs::remove_dir_all(&tmp).ok();
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("/usr/bin/ditto")
            .args(["--noqtn"])
            .arg(new_app)
            .arg(&tmp)
            .status()
            .map_err(|e| e.to_string())?
            .success();
        if !ok {
            std::fs::remove_dir_all(&tmp).ok();
            return Err("failed to stage Hive.app into pending-update".into());
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::rename(new_app, &tmp).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&dest).ok();
    std::fs::rename(&tmp, &dest).map_err(|e| {
        std::fs::remove_dir_all(&tmp).ok();
        e.to_string()
    })?;
    Ok(dest)
}

#[cfg(target_os = "macos")]
fn is_hive_ide_running() -> bool {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "HiveIDE"])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(target_os = "macos")]
fn pending_update_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/hive/pending-update")
}

fn download_app(app: &Path, package: &str, want: &str) -> Result<(), String> {
    let mut bytes = Vec::new();
    release("Hive-Mac.zip")?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let dir = app.with_extension("update");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Hive-Mac.zip"), bytes).map_err(|e| e.to_string())?;
    let new = dir.join("Hive.app");
    let ok = std::process::Command::new("ditto").args(["-x", "-k"]).arg(dir.join("Hive-Mac.zip")).arg(&dir).status().map_err(|e| e.to_string())?.success();
    let got = std::process::Command::new(new.join("Contents/MacOS").join(package)).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !ok || got.is_empty() || !(got.starts_with(want) || want.starts_with(got.as_str())) {
        std::fs::remove_dir_all(&dir).ok();
        return Err(format!("build is {got:?}, not {want} yet"));
    }
    #[cfg(target_os = "macos")]
    {
        let spctl_ok = std::process::Command::new("/usr/sbin/spctl").args(["-a", "-t", "exec", "-vv"]).arg(&new).status().is_ok_and(|s| s.success());
        let stapler_ok = spctl_ok && std::process::Command::new("/usr/bin/xcrun").args(["stapler", "validate"]).arg(&new).status().is_ok_and(|s| s.success());
        if !is_notarized_and_stapled_result(spctl_ok, stapler_ok) {
            std::fs::remove_dir_all(&dir).ok();
            return Err("refusing unnotarized or unstapled Hive.app update".into());
        }
        // Never overwrite /Applications/Hive.app while HiveIDE is actively running; stage pending instead.
        if choose_app_update_action(is_hive_ide_running()) == AppUpdateAction::StagePending {
            let res = stage_pending_app_bundle(&new, &pending_update_dir());
            std::fs::remove_dir_all(&dir).ok();
            return res.map(|_| ());
        }
    }
    atomic_swap_bundle(&new, app)?;
    #[cfg(target_os = "macos")]
    {
        let lsreg = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        let stale_new = app.with_extension("app.new");
        let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-r").arg(new.join("Contents/PlugIns/Safari.appex")).status();
        let _ = std::process::Command::new(lsreg).arg("-u").arg(&new).status();
        if stale_new.exists() {
            let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-r").arg(stale_new.join("Contents/PlugIns/Safari.appex")).status();
            let _ = std::process::Command::new(lsreg).arg("-u").arg(&stale_new).status();
            std::fs::remove_dir_all(&stale_new).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
        let _ = std::process::Command::new(lsreg).arg("-f").arg(app).status();
        let appex = app.join("Contents/PlugIns/Safari.appex");
        if let Ok(out) = std::process::Command::new("/usr/bin/pluginkit").args(["-m", "-v", "-i", "app.hive.mac.safari"]).output() {
            for stale in stale_safari_plugin_paths(&String::from_utf8_lossy(&out.stdout), &appex) {
                let _ = std::process::Command::new("/usr/bin/pluginkit").args(["-r", &stale]).status();
            }
        }
        if appex.is_dir() {
            let _ = std::process::Command::new("/usr/bin/pluginkit").arg("-a").arg(&appex).status();
            let _ = std::process::Command::new("/usr/bin/pluginkit").args(["-e", "use", "-i", "app.hive.mac.safari"]).status();
        }
        if let Ok(uid_out) = std::process::Command::new("id").arg("-u").output() {
            let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_string();
            if !uid.is_empty() { let _ = std::process::Command::new("launchctl").args(["kickstart", "-k", &format!("gui/{uid}/app.hive.server")]).status(); }
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::remove_dir_all(&dir).ok();
    restart(app.join("Contents/MacOS").join(package))
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn skips_dev_and_matching_versions() {
        assert!(!should_update("dev", "980e1d512846") && !should_update("980e1d512846", "dev") && !should_update("980e1d512846", ""));
        assert!(!should_update("980e1d512846", "980e1d5") && !should_update("980e1d5", "980e1d512846") && should_update("111111111111", "980e1d512846"));
        assert_eq!((parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), parse_http_date("Sun, 13 Dec 2026 03:43:22 GMT"), parse_http_date("bad date")), (Some(0), Some(1_797_133_402), None));
        assert!(!should_update_from_release("aaaaaaaaaaaa", 1_797_200_000, "bbbbbbbbbbbb", 1_797_133_402) && !should_update_from_release("aaaaaaaaaaaa", 1_797_200_000, "bbbbbbbbbbbb", 1_797_200_060));
        assert!(!should_update_from_release("13a860efff99", 1_797_133_402, "13a860efff99", 1_797_134_000) && should_update_from_release("aaaaaaaaaaaa", 1_797_133_402, "bbbbbbbbbbbb", 1_797_134_000));
        assert!(!can_self_update_with("", "13a860efff99", false) && !can_self_update_with("hive-server", "13a860efff99", true) && !can_self_update_with("hive", "dev", false) && can_self_update_with("hive", "13a860efff99", false));
        let st = std::env::temp_dir().join(format!("hive-upd-cd-{}.stamp", std::process::id()));
        let _ = std::fs::remove_file(&st);
        assert!(check_update_cooldown(&st, "13a860efff99", 10_000).is_ok() && check_update_cooldown(&st, "13a860efff99", 10_005).is_err());
        assert!(check_update_cooldown(&st, "bbbbbbbbbbbb", 10_200).is_err() && check_update_cooldown(&st, "13a860efff99", 11_000).is_err() && check_update_cooldown(&st, "bbbbbbbbbbbb", 10_700).is_ok());
        let _ = std::fs::remove_file(&st);
    }

    #[test]
    fn only_updates_installed_applications_bundle() {
        assert!(is_installed_app_path(Path::new("/Applications/Hive.app")));
        assert!(is_installed_app_path(Path::new("/Users/you/Applications/Hive.app")));
        assert!(!is_installed_app_path(Path::new("/Applications/Hive.old")));
        assert!(!is_installed_app_path(Path::new("/tmp/Hive-backup.app")));
        assert!(!is_installed_app_path(Path::new("/Volumes/Install Hive/Hive.app")));
        assert!(!is_installed_app_path(Path::new("/Users/you/hive/target/Hive.app")));
        let tmp = std::env::temp_dir().join(format!("hive-swap-{}", std::process::id()));
        let (a, b) = (tmp.join("old.app"), tmp.join("new.app"));
        std::fs::remove_dir_all(&tmp).ok();
        std::fs::create_dir_all(&a).unwrap(); std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("v"), "old").unwrap(); std::fs::write(b.join("v"), "new").unwrap();
        atomic_swap_bundle(&b, &a).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("v")).unwrap(), "new");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn gates_notarization_stages_when_running_and_prunes_stale_safari_plugins() {
        assert!(is_notarized_and_stapled_result(true, true));
        assert!(!is_notarized_and_stapled_result(true, false));
        assert!(!is_notarized_and_stapled_result(false, true));
        assert_eq!(choose_app_update_action(true), AppUpdateAction::StagePending);
        assert_eq!(choose_app_update_action(false), AppUpdateAction::SwapAndRestart);
        let plug_out = concat!(
            "+    app.hive.mac.safari(2.0.5)\t1111\t2026-12-27 20:16:11 +0000\t/Applications/Hive.app/Contents/PlugIns/Safari.appex\n",
            "     app.hive.mac.safari(2.0.4)\t2222\t2026-12-21 10:00:00 +0000\t/Applications/Hive.app.new/Contents/PlugIns/Safari.appex\n",
            "     app.hive.mac.safari(2.0.3)\t3333\t2026-12-20 09:00:00 +0000\t/Applications/Hive.app.new/Contents/PlugIns/Safari.appex\n",
            "     app.hive.mac.safari(2.0.2)\t4444\t2026-12-19 08:00:00 +0000\t/tmp/Hive Copy.app/Contents/PlugIns/Safari.appex\n",
        );
        assert_eq!(
            stale_safari_plugin_paths(plug_out, Path::new("/Applications/Hive.app/Contents/PlugIns/Safari.appex")),
            vec![
                "/Applications/Hive.app.new/Contents/PlugIns/Safari.appex".to_string(),
                "/tmp/Hive Copy.app/Contents/PlugIns/Safari.appex".to_string(),
            ]
        );
        let tmp = std::env::temp_dir().join(format!("hive-stage-{}", std::process::id()));
        let (src, pending) = (tmp.join("src.app"), tmp.join("pending"));
        std::fs::remove_dir_all(&tmp).ok();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("marker"), "notarized-v2").unwrap();
        let staged = stage_pending_app_bundle(&src, &pending).unwrap();
        assert_eq!(staged, pending.join("Hive.app"));
        assert_eq!(std::fs::read_to_string(staged.join("marker")).unwrap(), "notarized-v2");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn hello_payload_rebuilds_live_vitals_when_configured() {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fn probe() -> Value { json!({"seq": SEQ.fetch_add(1, SeqCst) + 1, "disk_free_gb": 42.5}) }
        fn null_probe() -> Value { Value::Null }
        let (c, n) = (Conf { server: "http://127.0.0.1:8790".into(), token: "tok".into(), id: "mac-1".into() }, Node { kind: "mac", name: "Mac".into(), notes: "notes".into(), tools: vec![], package: "hive" });
        assert!(build_hello_payload(&c, &n, None).get("vitals").is_none() && build_hello_payload(&c, &n, Some(null_probe)).get("vitals").is_none());
        let (h1, h2) = (build_hello_payload(&c, &n, Some(probe)), build_hello_payload(&c, &n, Some(probe)));
        assert_eq!((h1["vitals"]["seq"].as_u64(), h2["vitals"]["seq"].as_u64(), h2["vitals"]["disk_free_gb"].as_f64()), (Some(1), Some(2), Some(42.5)));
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
            // The 2026-07-28 protocol requires cache hints even for uncached discovery.
            if matches!(m["method"].as_str(), Some("server/discover" | "tools/list" | "resources/list" | "resources/templates/list" | "resources/read")) {
                r["ttlMs"] = json!(0);
                r["cacheScope"] = json!("private");
            }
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
            "resources/templates/list" if !resources.is_empty() => ok(json!({"resourceTemplates":[]})),
            "resources/list" if !resources.is_empty() => {
                let list: Vec<Value> = resources.iter().map(|r| json!({"uri":r.uri,"name":r.name,"mimeType":r.mime,"icons":crate::hive_icons(),"_meta":r.meta})).collect();
                ok(json!({"resources":list}))
            }
            "resources/read" if !resources.is_empty() => {
                let uri = m["params"]["uri"].as_str().unwrap_or("");
                match resources.iter().find(|r| r.uri == uri).or_else(|| uri.starts_with("ui://hive/tasks").then(|| resources.iter().find(|r| r.uri == "ui://hive/tasks.html")).flatten()) {
                    Some(r) => ok(json!({"contents":[{"uri":uri,"mimeType":r.mime,"text":r.text,"_meta":r.meta}]})),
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
            assert_eq!(init["result"]["serverInfo"]["icons"][0]["mimeType"], "image/png");
            assert_eq!(crate::tool("add_task", "d", json!({}), &[])["icons"][0]["mimeType"], "image/png");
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
            assert_eq!(f["result"]["ttlMs"].as_u64(), Some(0));
            assert_eq!(f["result"]["cacheScope"], "private");
            let old = a(json!({"id":9,"method":"tools/list","params":mod_p("1900-01-01")})).unwrap();
            assert_eq!(
                (&old["error"]["code"], &old["error"]["data"]["requested"]),
                (&json!(-32022), &json!("1900-01-01"))
            );
            assert_eq!(
                a(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":mod_p("2026-07-28")})).unwrap(),
                json!({"jsonrpc":"2.0","id":2,"result":{"tools":tools(),"resultType":"complete","ttlMs":0,"cacheScope":"private"}})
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

pub mod addon {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    pub const PARAKEET_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
    const PARAKEET_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
    pub const KOKORO_DIR: &str = "kokoro-en-v0_19";
    const KOKORO_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-en-v0_19.tar.bz2";
    const KOKORO_LEXICON_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/lexicon-en-us.txt";
    const KOKORO_PY: &str = r#"import array, os, re, sys, wave, sherpa_onnx
d, text_file, out_wav = sys.argv[1], sys.argv[2], sys.argv[3]
sid, speed = (int(sys.argv[4]) if len(sys.argv) > 4 and sys.argv[4] else 0), (float(sys.argv[5]) if len(sys.argv) > 5 and sys.argv[5] else 1.05)
ONES = 'zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen'.split()
TENS = '  twenty thirty forty fifty sixty seventy eighty ninety'.split(' ')
UNITS = {'mo': 'month', 'yr': 'year', 'hr': 'hour', 'wk': 'week', 'day': 'day'}
def int_words(n):
    if n < 0: return 'minus ' + int_words(-n)
    if n < 20: return ONES[n]
    if n < 100: return TENS[n // 10] + ('' if n % 10 == 0 else ' ' + ONES[n % 10])
    if n < 1000: return ONES[n // 100] + ' hundred' + ('' if n % 100 == 0 else ' ' + int_words(n % 100))
    for sc, nm in ((10**9, 'billion'), (10**6, 'million'), (10**3, 'thousand')):
        if n >= sc: return int_words(n // sc) + ' ' + nm + ('' if n % sc == 0 else ' ' + int_words(n % sc))
    return ' '.join(ONES[int(c)] for c in str(n))
def num_sub(m):
    raw_n, s = m.group(0), m.group(0).replace(',', '')
    if '.' in s: a, b = s.split('.', 1); return int_words(int(a)) + ' point ' + ' '.join(ONES[int(c)] for c in b)
    v = int(s)
    if ',' not in raw_n and len(s) == 4 and 1900 <= v <= 2099 and not (2000 <= v <= 2009):
        hi, lo = v // 100, v % 100; return int_words(hi) + (' hundred' if lo == 0 else (' oh ' if lo < 10 else ' ') + int_words(lo))
    return int_words(v) if v < 10**12 else ' '.join(ONES[int(c)] for c in s)
def clean_text(t):
    for a, b in (('\u2019', "'"), ('\u2018', "'"), ('\u201c', '"'), ('\u201d', '"')): t = t.replace(a, b)
    t = re.sub(r'https?://(?:www\.)?([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+)(?:/[^\s)`"\']*[^\s)`"\'.,;:!?])?', lambda m: m.group(1).replace('.', ' dot '), re.sub(r'!?\[([^\]]*)\]\([^)]+\)', r'\1', re.sub(r'```[\s\S]*?```', ' code block ', t)))
    t = re.sub(r"(?<!\w)'|'(?!\w)", ' ', re.sub(r'[`*_~#>\[\]|"]+|-{3,}', ' ', re.sub(r'(?m)^\s*[-*•·]+\s+', '', t)))
    num = r'([0-9]+(?:,[0-9]{3})*(?:\.[0-9]+)?)'
    t = re.sub(num + r'%', lambda m: f'{m.group(1)} percent', re.sub(r'\$' + num, lambda m: f"{m.group(1)} {'dollar' if m.group(1) == '1' else 'dollars'}", re.sub(r'\$' + num + r'\s*/\s*(mo|yr|hr|wk|day)\b', lambda m: f"{m.group(1)} dollars a {UNITS[m.group(2).lower()]}", t, flags=re.I)))
    t = re.sub(r'\b[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]+)?\b|\b[0-9]+(?:\.[0-9]+)?\b', num_sub, re.sub(r'\b([0-9]{1,2}):([0-9]{2})(?:\s*(am|pm))?\b', lambda m: ' '.join(x for x in (int_words(int(m.group(1))), ('oh ' + int_words(int(m.group(2))) if 0 < int(m.group(2)) < 10 else ('' if int(m.group(2)) == 0 else int_words(int(m.group(2))))), m.group(3) or '') if x), t, flags=re.I))
    for k, v in (('&', ' and '), ('+', ' plus '), ('=', ' equals '), ('\u2014', ', '), ('\u2013', ', '), ('(', ', '), (')', ', '), ('/', ' ')): t = t.replace(k, v)
    return re.sub(r'\s+', ' ', re.sub(r'\s+([,.;:!?])', r'\1', re.sub(r',\s*([.;:!?])', r'\1', re.sub(r'(?:,\s*){2,}', ', ', t)))).strip(' ,')
text = clean_text(open(text_file, 'r', encoding='utf-8').read().strip())
if not text: sys.stderr.write('nothing to speak\n'); sys.exit(1)
lex = f'{d}/lexicon-en-us.txt'; kw = dict(model=f'{d}/model.onnx', voices=f'{d}/voices.bin', tokens=f'{d}/tokens.txt', data_dir=f'{d}/espeak-ng-data')
if os.path.exists(lex): kw['lexicon'] = lex
audio = sherpa_onnx.OfflineTts(sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(kokoro=sherpa_onnx.OfflineTtsKokoroModelConfig(**kw), num_threads=4, provider='cpu'), max_num_sentences=1)).generate(text, sid=sid, speed=speed)
if not audio.samples or audio.sample_rate <= 0: sys.stderr.write('kokoro generated empty audio\n'); sys.exit(2)
pcm = array.array('h', (max(-32767, min(32767, int(s * 32767.0))) for s in audio.samples))
with wave.open(out_wav, 'wb') as w: w.setnchannels(1); w.setsampwidth(2); w.setframerate(audio.sample_rate); w.writeframes(pcm.tobytes())"#;
    fn conf_root() -> Result<PathBuf, String> { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".config/hive")).ok_or_else(|| "No home directory.".into()) }
    fn has_kokoro_lexicon(model_dir: &Path) -> bool { std::fs::metadata(model_dir.join("lexicon-en-us.txt")).is_ok_and(|m| m.len() >= 100_000) }
    fn write_exec_script(root: &Path, name: &str, script: &str) -> Result<PathBuf, String> {
        let cmd = root.join(name);
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        std::fs::write(&cmd, script).map_err(|e| format!("write {}: {e}", cmd.display()))?;
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?; }
        Ok(cmd)
    }
    fn ensure_sherpa_venv(base: &Path, label: &str, slug: &str) -> Result<PathBuf, String> {
        let venv = base.join(".venv");
        let py = if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python3") };
        std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
        if !py.exists() && !Command::new("uv").args(["venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success()) && !Command::new("python3").args(["-m", "venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success()) { return Err(format!("Need python3 or uv installed to set up {label}.")); }
        if !Command::new("uv").args(["pip", "install", "--python", &py.to_string_lossy(), "sherpa-onnx"]).status().is_ok_and(|s| s.success()) && !Command::new(&py).args(["-m", "pip", "install", "-q", "sherpa-onnx"]).status().is_ok_and(|s| s.success()) { return Err(format!("Failed to install sherpa-onnx into ~/.config/hive/addons/{slug}/.venv.")); }
        Ok(py)
    }
    fn download_tarball(base: &Path, tar_name: &str, url: &str, check: &Path, label: &str) -> Result<(), String> {
        if check.exists() { return Ok(()); }
        let tar = base.join(tar_name);
        if !Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tar.to_string_lossy(), url]).status().map_err(|e| format!("curl: {e}"))?.success() { return Err(format!("Failed downloading {label}.")); }
        let ex = Command::new("tar").args(["-xjf", &tar.to_string_lossy(), "-C", &base.to_string_lossy()]).status().map_err(|e| format!("tar: {e}"))?;
        let _ = std::fs::remove_file(&tar);
        if ex.success() && check.exists() { Ok(()) } else { Err(format!("Failed extracting {label} archive.")) }
    }
    pub fn write_tts_runner(root: &Path, py: &Path) -> Result<PathBuf, String> { write_exec_script(root, "tts-cmd", &format!("#!/bin/sh\nexec \"{}\" -u - \"{}\" \"$1\" \"$2\" \"$3\" \"$4\" <<'PY'\n{KOKORO_PY}\nPY\n", py.display(), root.join("addons/kokoro-tts").join(KOKORO_DIR).display())) }
    pub fn write_parakeet_runner(root: &Path, py: &Path) -> Result<PathBuf, String> {
        write_exec_script(root, "stt-cmd", &format!("#!/bin/sh\nexec \"{}\" -u - \"{}\" \"$1\" <<'PY'\nimport array, gc, json, sys, wave, sherpa_onnx\nd, arg = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else \"\")\nr = sherpa_onnx.OfflineRecognizer.from_transducer(encoder=f\"{{d}}/encoder.int8.onnx\", decoder=f\"{{d}}/decoder.int8.onnx\", joiner=f\"{{d}}/joiner.int8.onnx\", tokens=f\"{{d}}/tokens.txt\", num_threads=4, provider=\"cpu\", decoding_method=\"greedy_search\", model_type=\"nemo_transducer\")\ndef join_chunks(parts):\n    out = []\n    punc = \".,!?;:'\" + chr(34)\n    for p in parts:\n        w = p.split()\n        if not w: continue\n        if out:\n            best = 0\n            for k in range(min(8, len(out), len(w)), 0, -1):\n                if [x.strip(punc).lower() for x in out[-k:]] == [x.strip(punc).lower() for x in w[:k]]:\n                    best = k; break\n            w = w[best:]\n        out.extend(w)\n    return \" \".join(out)\ndef find_split(samples, sr, start, target, lo, hi):\n    win = max(1, int(sr * 0.25))\n    best_i, best_e, step = target, None, max(1, int(sr * 0.1))\n    for i in range(max(start + lo, start), min(start + hi, len(samples) - win), step):\n        seg = samples[i:i + win]\n        e = sum(x * x for x in seg)\n        if best_e is None or e < best_e:\n            best_e, best_i = e, i + win // 2\n    return best_i\ndef normalize_quiet(samples):\n    peak = max((abs(x) for x in samples), default=0.0)\n    if 0.0005 < peak < 0.18:\n        g = min(18.0, 0.55 / peak)\n        return [max(-1.0, min(1.0, x * g)) for x in samples]\n    return samples\ndef decode(wav):\n    try:\n        with wave.open(wav, \"rb\") as w:\n            sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())\n        pcm = array.array(\"h\", raw)\n        samples = [pcm[i] / 32768.0 for i in range(0, len(pcm), max(1, ch))]\n    except Exception:\n        data = open(wav, \"rb\").read()\n        if len(data) <= 44: return \"\"\n        body = data[44:len(data) - ((len(data) - 44) % 2)]\n        sr, samples = 16000, [x / 32768.0 for x in array.array(\"h\", body)]\n    if not samples: return \"\"\n    samples = normalize_quiet(samples)\n    pad_lead, pad_trail = [0.0] * int(sr * 0.2), [0.0] * int(sr * 0.8)\n    if len(samples) <= int(sr * 180.0):\n        s = r.create_stream(); s.accept_waveform(sr, pad_lead + samples + pad_trail); r.decode_stream(s)\n        out = s.result.text.strip(); del s\n        if len(samples) > int(sr * 45.0): gc.collect()\n        return out\n    parts, i, overlap = [], 0, int(sr * 3.0)\n    while i < len(samples):\n        if len(samples) - i <= int(sr * 165.0):\n            seg, nxt = samples[i:], len(samples)\n        else:\n            cut = find_split(samples, sr, i, i + int(sr * 140.0), int(sr * 115.0), int(sr * 155.0))\n            seg, nxt = samples[i:cut], max(i + int(sr * 60.0), cut - overlap)\n        s = r.create_stream(); s.accept_waveform(sr, pad_lead + seg + pad_trail); r.decode_stream(s)\n        t = s.result.text.strip(); del s\n        if t: parts.append(t)\n        if nxt >= len(samples): break\n        i = nxt\n    gc.collect()\n    return join_chunks(parts)\nif arg == \"--serve\":\n    print(\"READY\", flush=True)\n    for line in sys.stdin:\n        wav = line.strip()\n        if not wav: continue\n        try: print(json.dumps({{\"text\": decode(wav)}}), flush=True)\n        except Exception as e: print(json.dumps({{\"error\": str(e)}}), flush=True)\nelse:\n    print(decode(arg))\nPY\n", py.display(), root.join("addons/parakeet-voice").join(PARAKEET_DIR).display()))
    }
    pub fn status_json(slug: &str) -> String {
        let slug = if slug.is_empty() { "parakeet-voice" } else { slug };
        let is_kokoro = slug.eq_ignore_ascii_case("kokoro-tts");
        let (out_slug, cmd_name, rel, model_file, model_name, size_mb) = if is_kokoro {
            ("kokoro-tts", "tts-cmd", format!("addons/kokoro-tts/{KOKORO_DIR}"), "model.onnx", KOKORO_DIR, 310)
        } else { (slug, "stt-cmd", format!("addons/parakeet-voice/{PARAKEET_DIR}"), "encoder.int8.onnx", PARAKEET_DIR, 640) };
        let (installed, cmd_s) = conf_root().map(|root| {
            let (cmd, dir) = (root.join(cmd_name), root.join(&rel));
            (cmd.exists() && dir.join(model_file).exists() && (!is_kokoro || has_kokoro_lexicon(&dir)), cmd.to_string_lossy().into_owned())
        }).unwrap_or((false, String::new()));
        serde_json::json!({"slug": out_slug, "installed": installed, "model": model_name, "size_mb": size_mb, "cmd": cmd_s}).to_string()
    }
    pub fn install(slug: &str) -> Result<String, String> {
        let (slug_norm, root) = (slug.trim().to_ascii_lowercase(), conf_root()?);
        if slug_norm == "kokoro-tts" {
            let base = root.join("addons/kokoro-tts");
            let py = ensure_sherpa_venv(&base, "Kokoro local TTS", "kokoro-tts")?;
            let model_dir = base.join(KOKORO_DIR);
            download_tarball(&base, "kokoro.tar.bz2", KOKORO_URL, &model_dir.join("model.onnx"), "Kokoro-82M ONNX TTS (~310 MB)")?;
            if !has_kokoro_lexicon(&model_dir) {
                let (lex, tmp) = (model_dir.join("lexicon-en-us.txt"), model_dir.join("lexicon-en-us.txt.tmp"));
                let ok = Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tmp.to_string_lossy(), KOKORO_LEXICON_URL]).status().map_err(|e| format!("curl: {e}"))?.success();
                if !ok || std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0) < 100_000 { let _ = std::fs::remove_file(&tmp); return Err("Failed downloading Kokoro English lexicon (lexicon-en-us.txt).".into()); }
                std::fs::rename(&tmp, &lex).map_err(|e| format!("save lexicon: {e}"))?;
            }
            return Ok(format!("Installed Kokoro-82M ONNX local TTS (~310 MB) at {}. Click Read Unread in any session to listen.", write_tts_runner(&root, &py)?.display()));
        }
        if slug_norm != "parakeet-voice" { return Err(format!("Unknown local add-on '{slug}'. Supported: parakeet-voice, kokoro-tts")); }
        let base = root.join("addons/parakeet-voice");
        let py = ensure_sherpa_venv(&base, "Parakeet local voice", "parakeet-voice")?;
        download_tarball(&base, "parakeet.tar.bz2", PARAKEET_URL, &base.join(PARAKEET_DIR).join("encoder.int8.onnx"), "NVIDIA Parakeet TDT 0.6B v3 INT8 (~465 MB)")?;
        Ok(format!("Installed NVIDIA Parakeet TDT 0.6B v3 INT8 (~640 MB) at {}. Press fn and click mic to dictate locally.", write_parakeet_runner(&root, &py)?.display()))
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn writes_executable_runners_and_normalizes_kokoro_speech() {
            let dir = std::env::temp_dir().join(format!("hive-proto-addon-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            let stt = std::fs::read_to_string(write_parakeet_runner(&dir, Path::new("/tmp/venv/bin/python3")).unwrap()).unwrap();
            assert!(stt.contains("sherpa_onnx.OfflineRecognizer.from_transducer") && stt.contains("nemo_transducer") && stt.contains("encoder.int8.onnx") && stt.contains("--serve") && stt.contains("READY"));
            let tts = std::fs::read_to_string(write_tts_runner(&dir, Path::new("/tmp/venv/bin/python3")).unwrap()).unwrap();
            assert!(tts.contains("lexicon-en-us.txt") && tts.contains("max_num_sentences=1") && tts.contains("kokoro generated empty audio") && tts.contains("def clean_text"));
            let model_dir = dir.join("addons/kokoro-tts").join(KOKORO_DIR);
            std::fs::create_dir_all(&model_dir).unwrap(); assert!(!has_kokoro_lexicon(&model_dir));
            std::fs::write(model_dir.join("lexicon-en-us.txt"), vec![b'a'; 100_000]).unwrap(); assert!(has_kokoro_lexicon(&model_dir));
            if let Ok(out) = Command::new("python3").args(["-c", &format!("import re\n{}\nprint(clean_text('**Plan** (2026): $64/mo for 25,050 users — 100% at 1:13pm (CST)! [docs](https://example.com) https://a.example.org/x'))", KOKORO_PY.split("text = clean_text").next().unwrap().lines().skip(3).collect::<Vec<_>>().join("\n"))]).output() {
                if out.status.success() { let s = String::from_utf8_lossy(&out.stdout); assert!(s.contains("sixty four dollars a month") && s.contains("twenty five thousand fifty") && s.contains("one hundred percent") && s.contains("one thirteen pm, CST") && s.contains("twenty twenty six") && s.contains("a dot example dot org"), "got: {s}"); }
            }
            assert!(install("unknown").is_err()); std::fs::remove_dir_all(&dir).ok();
        }
    }
}

pub mod edit_diff;

pub mod rules;

pub mod sync;

/// Compacts oversized `tool-item` JSON blobs in task log rows so full session histories transfer fast over HTTP/Edge.
pub fn compact_log_row(row: &mut Value) {
    if row["who"].as_str() != Some("tool-item") { return; }
    let Some(raw) = row["text"].as_str() else { return };
    if raw.len() <= 2_400 { return; }
    let Ok(mut v) = serde_json::from_str::<Value>(raw) else { return };
    let tool = v["tool"].as_str().unwrap_or("").to_ascii_lowercase();
    if edit_diff::is_edit_tool(&tool) && v["added"].as_u64().unwrap_or(0) == 0 && v["removed"].as_u64().unwrap_or(0) == 0 {
        let p = edit_diff::extract_edit_path(&v);
        let is_create = tool.starts_with("write") || tool.ends_with("_put_file") || tool == "create_file";
        let (diff, add, rem) = edit_diff::extract_edit_diff_and_counts(&p, &v, is_create, v["output"].as_str().unwrap_or(""));
        if add > 0 || rem > 0 { v["added"] = json!(add); v["removed"] = json!(rem); }
        if !diff.is_empty() && v["diff"].as_str().unwrap_or("").trim().is_empty() { v["diff"] = json!(diff); }
        if !p.is_empty() && v["path"].as_str().unwrap_or("").trim().is_empty() { v["path"] = json!(p); }
    }
    let preserve_full = edit_diff::is_edit_tool(&tool) || matches!(tool.as_str(), "read_file" | "view_file" | "run_command" | "mac_shell" | "windows_shell" | "bash" | "grep_search" | "find_by_name" | "list_dir");
    let (arg_cap, out_cap) = if preserve_full { (4_000usize, 12_000usize) } else { (600usize, 1_200usize) };
    if let Some(args) = v.get_mut("arguments").and_then(Value::as_object_mut) {
        for (k, val) in args.iter_mut() {
            let cap = if k == "html" || k == "outcome_html" { 600 } else { arg_cap };
            if let Some(s) = val.as_str() {
                if s.len() > cap { *val = json!(short(s, cap)); }
            } else {
                let txt = val.to_string();
                if txt.len() > cap { *val = json!(short(&txt, cap)); }
            }
        }
    }
    if let Some(out) = v.get("output").and_then(Value::as_str).map(String::from) {
        if out.len() > out_cap { v["output"] = json!(short(&out, out_cap)); }
    }
    row["text"] = json!(v.to_string());
}

fn unquote_str(v: &Value) -> String { let r = str_val(v); serde_json::from_str::<String>(&r).unwrap_or(r) }
fn compact_tool_json(name: &str, args: &Value) -> String {
    if edit_diff::is_edit_tool(name) {
        return edit_diff::compact_edit_tool_json(name, args);
    }
    let small: serde_json::Map<String, Value> = args.as_object().into_iter().flatten().take(6)
        .map(|(k, v)| (k.clone(), json!(short(unquote_str(v).trim(), if matches!(k.as_str(), "Message"|"message"|"Prompt"|"prompt") { 400 } else { 160 })))).collect();
    json!({"tool": name, "arguments": small}).to_string()
}

pub fn find_local_transcript(home: &std::path::Path, agent_name: &str) -> Option<(&'static str, std::path::PathBuf)> {
    let (kind, sid) = agent_name.split_once(':')?;
    let sid = sid.trim();
    if sid.is_empty() || sid.contains('/') || sid.contains('\\') || sid.contains("..") { return None; }
    match kind {
        "antigravity" | "agy" => [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"].into_iter()
            .flat_map(|root| ["transcript_full.jsonl", "transcript.jsonl"].into_iter().map(move |f| home.join(root).join(sid).join(".system_generated/logs").join(f)))
            .find(|p| p.is_file()).map(|p| ("antigravity", p)),
        "claude" => {
            let projs: Vec<_> = std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten().map(|d| d.path()).collect();
            projs.iter().map(|d| d.join(format!("{sid}.jsonl"))).find(|p| p.is_file())
                .or_else(|| projs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).map(|s| s.path().join("subagents").join(format!("{sid}.jsonl"))).find(|p| p.is_file()))
                .map(|p| ("claude", p))
        }
        "codex" => {
            let (suf, mut st) = (format!("-{sid}.jsonl"), vec![home.join(".codex/sessions")]);
            while let Some(d) = st.pop() {
                for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
                    if p.is_dir() { st.push(p); } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suf)) { return Some(("codex", p)); }
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_transcript_line(kind: &str, line: &str, seen_user: &mut bool, out: &mut Vec<(String, String)>) {
    let push = |out: &mut Vec<(String, String)>, who: &str, t: &str, cap: usize| { let s = t.trim(); if !s.is_empty() { out.push((who.into(), short(s, cap))); } };
    match kind {
        "antigravity" if line.contains("\"USER_INPUT\"") || line.contains("\"PLANNER_RESPONSE\"") || line.contains("\"SYSTEM_MESSAGE\"") || line.contains("\"ERROR_MESSAGE\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            match v["type"].as_str().unwrap_or("") {
                "USER_INPUT" => { *seen_user = true; let raw = v["content"].as_str().unwrap_or(""); push(out, "owner", raw.split("<USER_REQUEST>").nth(1).map(|s| s.split("</USER_REQUEST>").next().unwrap_or(s)).unwrap_or_else(|| if raw.trim_start().starts_with("<CONTEXT_SUMMARY>") { "" } else { raw }), 16_000); }
                "SYSTEM_MESSAGE" if !*seen_user => {
                    let raw = v["content"].as_str().unwrap_or("");
                    if raw.contains("[Message]") && raw.contains("sender=") && raw.contains(" content=") && !raw.split("sender=").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("/").contains('/') {
                        push(out, "owner", raw.split(" content=").nth(1).map(|r| r.split("</SYSTEM_MESSAGE>").next().unwrap_or(r)).unwrap_or(""), 16_000);
                    }
                }
                "PLANNER_RESPONSE" => {
                    push(out, "worker", v["content"].as_str().unwrap_or(""), 16_000);
                    for tc in v["tool_calls"].as_array().into_iter().flatten() {
                        if let Some(n) = tc["name"].as_str().filter(|s| !s.is_empty()) {
                            out.push(("tool".into(), compact_tool_json(n, &tc["args"])));
                            if !*seen_user && n == "send_message" { push(out, "worker", &["Message","message"].iter().map(|k| unquote_str(&tc["args"][*k])).find(|s| !s.trim().is_empty()).unwrap_or_default(), 16_000); }
                        }
                    }
                }
                "ERROR_MESSAGE" => push(out, "worker", v["content"].as_str().unwrap_or(""), 4_000),
                _ => {}
            }
        }
        "claude" if line.contains("\"user\"") || line.contains("\"assistant\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            if v["isMeta"].as_bool() == Some(true) { return; }
            let c = &v["message"]["content"];
            if v["type"] == "user" {
                let t = c.as_str().map(String::from).unwrap_or_else(|| c.as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"));
                push(out, "owner", &t, 12_000);
            } else if v["type"] == "assistant" {
                for b in c.as_array().into_iter().flatten() {
                    if b["type"] == "text" { push(out, "worker", b["text"].as_str().unwrap_or(""), 16_000); }
                    else if b["type"] == "tool_use" { if let Some(n) = b["name"].as_str() { out.push(("tool".into(), compact_tool_json(n, &b["input"]))); } }
                }
            }
        }
        "codex" if line.contains("\"message\"") || line.contains("\"function_call\"") || line.contains("\"custom_tool_call\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            let p = &v["payload"];
            if v["type"] == "response_item" && p["type"] == "message" {
                let t = p["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
                let role = p["role"].as_str().unwrap_or("");
                if role == "user" && !t.trim_start().starts_with("# AGENTS.md") && !t.trim_start().starts_with("<environment_context>") { push(out, "owner", &t, 12_000); }
                else if role == "assistant" { push(out, "worker", &t, 16_000); }
            } else if v["type"] == "response_item" && matches!(p["type"].as_str(), Some("function_call" | "custom_tool_call")) {
                if let Some(n) = p["name"].as_str() {
                    let raw = p["arguments"].as_str().or_else(|| p["input"].as_str()).unwrap_or("");
                    let a: Value = serde_json::from_str(raw).unwrap_or_else(|_| if raw.is_empty() { json!({}) } else if edit_diff::is_edit_tool(n) { json!({"input": raw}) } else { json!({"input": short(raw.trim(), 200)}) });
                    out.push(("tool".into(), compact_tool_json(n, &a)));
                }
            }
        }
        _ => {}
    }
}

/// Reads an entire local transcript JSONL file (`codex`, `claude`, or `antigravity`) into Hive log rows.
pub fn parse_transcript_file(kind: &str, path: &std::path::Path, task_id: i64, after: i64) -> Vec<Value> {
    use std::io::{BufRead, BufReader};
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    let (mut r, mut line, mut parsed, mut rows, mut next_id, mut seen_user) = (BufReader::new(f), String::new(), Vec::new(), Vec::new(), 0i64, false);
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        parsed.clear();
        parse_transcript_line(kind, &line, &mut seen_user, &mut parsed);
        for (who, text) in parsed.drain(..) { next_id += 1; if next_id > after { rows.push(json!({"id": next_id, "task_id": task_id, "who": who, "text": text})); } }
        line.clear();
    }
    rows
}

/// Incrementally reads new transcript rows from `byte_offset` with IDs starting at `start_id + 1`.
pub fn read_local_transcript_delta(home: &std::path::Path, agent_name: &str, task_id: i64, start_id: i64, byte_offset: u64) -> Option<(u64, Vec<Value>)> {
    use std::io::{BufRead, BufReader, Seek, SeekFrom};
    let (kind, path) = find_local_transcript(home, agent_name)?;
    let len = std::fs::metadata(&path).ok()?.len();
    let (mut off, mut next_id) = if len < byte_offset { (0, 0) } else { (byte_offset, start_id) };
    let tail_cap = off == 0 && len > 524_288;
    if tail_cap { off = len - 524_288; }
    let mut rows = Vec::new();
    if len > off {
        let mut f = std::fs::File::open(&path).ok()?;
        let mut seen_user = false;
        if off > 0 && kind == "antigravity" { let mut head = Vec::new(); let _ = (&f).take(16_384).read_to_end(&mut head); seen_user = String::from_utf8_lossy(&head).contains("\"USER_INPUT\""); }
        let _ = f.seek(SeekFrom::Start(off));
        let (mut r, mut line, mut parsed) = (BufReader::new(f), String::new(), Vec::new());
        if tail_cap { off += r.read_line(&mut line).unwrap_or(0) as u64; line.clear(); }
        while r.read_line(&mut line).unwrap_or(0) > 0 && line.ends_with('\n') {
            off += line.len() as u64;
            parsed.clear();
            parse_transcript_line(kind, &line, &mut seen_user, &mut parsed);
            for (who, text) in parsed.drain(..) { next_id += 1; rows.push(json!({"id": next_id, "task_id": task_id, "who": who, "text": text})); }
            line.clear();
        }
    }
    if tail_cap && rows.len() > 120 { rows.drain(..rows.len() - 120); }
    Some((off, rows))
}

pub fn local_session_transcript(home: &std::path::Path, agent_name: &str, task_id: i64, after: i64) -> Option<Vec<Value>> {
    use std::{collections::HashMap, sync::{Mutex, OnceLock}};
    static CACHE: OnceLock<Mutex<HashMap<std::path::PathBuf, (u64, Vec<Value>)>>> = OnceLock::new();
    let (_, path) = find_local_transcript(home, agent_name)?;
    let len = std::fs::metadata(&path).ok()?.len();
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    let (prev, rows) = g.entry(path.clone()).or_insert_with(|| (0, Vec::new()));
    if len < *prev { *prev = 0; rows.clear(); }
    if len > *prev {
        let (new_off, mut delta) = read_local_transcript_delta(home, agent_name, task_id, rows.len() as i64, *prev)?;
        *prev = new_off;
        rows.append(&mut delta);
    }
    let (has_rows, slice) = (!rows.is_empty(), rows.iter().filter(|r| r["id"].as_i64().unwrap_or(0) > after).cloned().collect::<Vec<_>>());
    if g.len() > 16 { if let Some(k) = g.keys().find(|k| *k != &path).cloned() { g.remove(&k); } }
    has_rows.then_some(slice)
}

pub fn strip_hive_apple_prefix(title: &str) -> &str {
    let t = title.trim();
    if t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("[hive]")) {
        return t[6..].trim_start_matches([' ', ':', '-', '—', '·']);
    }
    if t.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("hive:")) {
        return t[5..].trim();
    }
    t
}

pub fn tag_hive_apple_item(title: &str, notes: &str, source_quote: &str) -> (String, String) {
    let raw_t = title.trim();
    let tagged_title = if raw_t.is_empty() {
        String::new()
    } else if raw_t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("[hive]"))
        || raw_t.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("hive:"))
    {
        raw_t.to_string()
    } else {
        format!("[Hive] {raw_t}")
    };
    let raw_n = notes.trim();
    let low_n = raw_n.to_ascii_lowercase();
    let has_marker = low_n.contains("created by hive")
        || low_n.contains("hive assignment id:")
        || low_n.contains("hive exam id:");
    let quote = source_quote.trim();
    let stamp = if quote.is_empty() {
        "Created by Hive".to_string()
    } else {
        format!("Created by Hive · From: \"{}\"", short(quote, 140))
    };
    let tagged_notes = if has_marker {
        raw_n.to_string()
    } else if raw_n.is_empty() {
        stamp
    } else {
        format!("{raw_n}\n{stamp}")
    };
    (tagged_title, tagged_notes)
}

pub fn task_origin_label(source_node: &str) -> &'static str {
    let low = source_node.trim().to_ascii_lowercase();
    if low.is_empty() {
        return "";
    }
    if low.starts_with("phone")
        || low.contains("iphone")
        || low.contains("android")
        || low.contains("mobile")
        || low == "ios"
        || low.starts_with("ios:")
    {
        return "Mobile";
    }
    if low.contains("browser") {
        return "Browser";
    }
    ""
}

#[cfg(test)]
mod ephemeral_project_tests {
    use super::{infer_project, is_ephemeral_workspace_dir};
    #[test]
    fn ephemeral_scratch_dirs_never_infer_project() {
        for p in ["scratch", "SCRATCH", "general", "General", "_general", "/Users/you/.gemini/antigravity/brain/abc-123/scratch", "/Users/you/.gemini/antigravity-cli/brain/def-456/scratch", "/Users/you/.gemini/antigravity/brain/abc-123", "/Users/you/.t3/scratch/2026-11-24-fetch-abc", "/Users/you/Library/Application Support/Claude/scratch-workspaces/a/b/scratch-2026-11-11", "/private/tmp/claude-501/x/scratchpad/cxprobe", "/Users/you/Documents/Codex/2026-11-24/task-1", "/tmp", "/private/tmp", "/var/tmp/scratch", "/Users/you", "/Users/you/Downloads", "/Users/you/Desktop", "/private/var/folders/6j/abc123/T/hive-e2e-acceptance-e2e-123/state/work/1", "/var/folders/6j/abc123/T/other-temp/work/1", "/tmp/hive-e2e-run-99/state/work/1", "C:\\Users\\you\\AppData\\Local\\Temp\\hive-e2e-win\\state\\work\\1"] {
            assert!(is_ephemeral_workspace_dir(p) && infer_project(p).is_empty(), "expected ephemeral: {p}");
        }
        assert_eq!((infer_project("/Users/you/my-app"), infer_project("/tmp/demo-app")), ("my-app".into(), "demo-app".into()));
    }
}
