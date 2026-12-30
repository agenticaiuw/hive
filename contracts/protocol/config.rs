use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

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

pub fn run_timed_cmd(cmd: std::process::Command, timeout_secs: u64) -> Result<(bool, String, String), String> {
    crate::process::run_timed_cmd(cmd, timeout_secs)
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
        {"src": format!("data:image/svg+xml;base64,{}", crate::b64::encode(HIVE_SVG)), "mimeType": "image/svg+xml", "sizes": ["any"]}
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
