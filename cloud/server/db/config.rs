//! Pure SQLite persistence for Edge and Autopilot (MDM) configuration objects.
use crate::{args, db::{now, Db}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[derive(Clone, Debug, Default)]
pub struct EdgeConfig {
    pub enabled: bool,
    pub worker_url: String,
    pub edge_token: String,
    pub cf_account_id: String,
    pub cf_api_token: String,
    pub tunnel_id: String,
    pub connected_at: i64,
    pub last_publish_at: i64,
}

pub fn validate_worker_url(raw: &str) -> Result<String, String> {
    let u = raw.trim().trim_end_matches('/');
    if u.is_empty() { return Ok(String::new()); }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Cloudflare Edge Worker URL contains invalid whitespace or control characters.".into());
    }
    if !(u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost")) {
        return Err("Worker URL must start with https:// (or http://127.0.0.1 for local dev).".into());
    }
    Ok(u.to_string())
}

pub fn load_edge_config(db: &Db) -> EdgeConfig {
    let row = db.get("select data_json from objects where kind='edge_config' order by id desc limit 1", &[]);
    let Some(d) = row.and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) else {
        return EdgeConfig::default();
    };
    EdgeConfig {
        enabled: d["enabled"].as_bool().unwrap_or(false),
        worker_url: s(&d["worker_url"]).trim().trim_end_matches('/').to_string(),
        edge_token: s(&d["edge_token"]).trim().to_string(),
        cf_account_id: s(&d["cf_account_id"]).trim().to_string(),
        cf_api_token: s(&d["cf_api_token"]).trim().to_string(),
        tunnel_id: s(&d["tunnel_id"]).trim().to_string(),
        connected_at: d["connected_at"].as_i64().unwrap_or(0),
        last_publish_at: d["last_publish_at"].as_i64().unwrap_or(0),
    }
}

pub fn save_edge_config_db(db: &Db, patch: &Value) -> Result<EdgeConfig, String> {
    let mut cfg = load_edge_config(db);
    if let Some(v) = patch["enabled"].as_bool() { cfg.enabled = v; }
    if let Some(v) = patch["worker_url"].as_str() { cfg.worker_url = validate_worker_url(v)?; }
    if let Some(v) = patch["edge_token"].as_str() { cfg.edge_token = v.trim().to_string(); }
    if let Some(v) = patch["cf_account_id"].as_str() { cfg.cf_account_id = v.trim().to_string(); }
    if let Some(v) = patch["cf_api_token"].as_str() { cfg.cf_api_token = v.trim().to_string(); }
    if let Some(v) = patch["tunnel_id"].as_str() { cfg.tunnel_id = v.trim().to_string(); }
    let ts = now();
    if cfg.connected_at == 0 && (!cfg.worker_url.is_empty() || !cfg.cf_api_token.is_empty()) { cfg.connected_at = ts; }
    let stored = json!({"enabled": cfg.enabled, "worker_url": cfg.worker_url, "edge_token": cfg.edge_token, "cf_account_id": cfg.cf_account_id, "cf_api_token": cfg.cf_api_token, "tunnel_id": cfg.tunnel_id, "connected_at": cfg.connected_at, "last_publish_at": cfg.last_publish_at});
    if let Some(row) = db.get("select id from objects where kind='edge_config' order by id desc limit 1", &[]) {
        db.run("update objects set data_json=?, updated=? where id=?", args!(stored.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    } else {
        db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('edge_config', 'owner', 'open', 'Cloudflare Edge Config', ?, ?, ?)", args!(stored.to_string(), ts, ts));
    }
    Ok(cfg)
}

#[derive(Clone, Debug)]
pub struct AutopilotConfig {
    pub enabled: bool,
    pub server_host: String,
    pub team_id: String,
    pub santa_enabled: bool,
    pub santa_auto_allow_generated: bool,
    pub ios_supervision_enabled: bool,
    pub browser_forcelist: bool,
    pub apple_events_apps: Vec<(String, String)>,
    pub protected_paths: Vec<String>,
}

impl Default for AutopilotConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_host: String::new(),
            team_id: String::new(),
            santa_enabled: false,
            santa_auto_allow_generated: true,
            ios_supervision_enabled: false,
            browser_forcelist: true,
            apple_events_apps: default_apple_events_apps(),
            protected_paths: default_protected_paths(),
        }
    }
}

pub fn default_protected_paths() -> Vec<String> {
    ["~/.ssh", "~/Library/Keychains", "**/.env", "**/SPECS.md", "**/AGENTS.md"].into_iter().map(String::from).collect()
}

pub fn default_apple_events_apps() -> Vec<(String, String)> {
    let apple = |id: &str| (id.to_string(), format!(r#"identifier "{id}" and anchor apple"#));
    let dev = |id: &str, team: &str| {
        (id.to_string(), format!(r#"identifier "{id}" and anchor apple generic and certificate leaf[subject.OU] = "{team}""#))
    };
    vec![
        apple("com.apple.Safari"), apple("com.apple.mail"), apple("com.apple.MobileSMS"),
        apple("com.apple.Notes"), apple("com.apple.finder"), apple("com.apple.systemevents"),
        apple("com.apple.Terminal"), apple("com.apple.iCal"), apple("com.apple.reminders"),
        apple("com.apple.Music"), apple("com.apple.TextEdit"), apple("com.apple.Preview"),
        apple("com.apple.Keynote"), apple("com.apple.Pages"), apple("com.apple.Numbers"),
        dev("com.google.Chrome", "EQHXZ8M8AV"), dev("com.brave.Browser", "KL8N8XSYF4"),
        dev("com.microsoft.edgemac", "UBF8T346G9"), dev("com.microsoft.VSCode", "UBF8T346G9"),
        dev("com.spotify.client", "2FNC3A47ZF"), dev("com.tinyspeck.slackmacgap", "BQR82RBBHL"),
        dev("com.hnc.Discord", "53Q6R32WPB"), dev("us.zoom.xos", "BJ4HAAB9B3"),
        dev("notion.id", "LBQJ96FQ8D"), dev("md.obsidian", "6JSW4SJWN9"),
    ]
}

pub fn load_autopilot_config(db: &Db) -> AutopilotConfig {
    let row = db.get("select data_json from objects where kind='autopilot_config' order by id desc limit 1", &[]);
    let Some(data) = row.and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) else {
        return AutopilotConfig::default();
    };
    let mut cfg = AutopilotConfig::default();
    if let Some(v) = data["enabled"].as_bool() { cfg.enabled = v; }
    if let Some(v) = data["server_host"].as_str() { cfg.server_host = v.trim().to_string(); }
    if let Some(v) = data["team_id"].as_str() { cfg.team_id = v.trim().to_string(); }
    if let Some(v) = data["santa_enabled"].as_bool() { cfg.santa_enabled = v; }
    if let Some(v) = data["santa_auto_allow_generated"].as_bool() { cfg.santa_auto_allow_generated = v; }
    if let Some(v) = data["ios_supervision_enabled"].as_bool() { cfg.ios_supervision_enabled = v; }
    if let Some(v) = data["browser_forcelist"].as_bool() { cfg.browser_forcelist = v; }
    if let Some(arr) = data["protected_paths"].as_array() {
        let paths: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from)).collect();
        if !paths.is_empty() { cfg.protected_paths = paths; }
    }
    cfg
}

pub fn save_autopilot_config(db: &Db, patch: &Value) -> AutopilotConfig {
    let mut cfg = load_autopilot_config(db);
    if let Some(v) = patch["enabled"].as_bool() { cfg.enabled = v; }
    if let Some(v) = patch["server_host"].as_str() { cfg.server_host = v.trim().to_string(); }
    if let Some(v) = patch["team_id"].as_str() { cfg.team_id = v.trim().to_string(); }
    if let Some(v) = patch["santa_enabled"].as_bool() { cfg.santa_enabled = v; }
    if let Some(v) = patch["santa_auto_allow_generated"].as_bool() { cfg.santa_auto_allow_generated = v; }
    if let Some(v) = patch["ios_supervision_enabled"].as_bool() { cfg.ios_supervision_enabled = v; }
    if let Some(v) = patch["browser_forcelist"].as_bool() { cfg.browser_forcelist = v; }
    if let Some(arr) = patch["protected_paths"].as_array() {
        let paths: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from)).collect();
        if !paths.is_empty() { cfg.protected_paths = paths; }
    }
    let data = autopilot_config_json(&cfg);
    let ts = now();
    if let Some(row) = db.get("select id from objects where kind='autopilot_config' order by id desc limit 1", &[]) {
        db.run("update objects set data_json=?, updated=? where id=?", args!(data.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    } else {
        db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('autopilot_config', 'owner', 'open', 'Hive Autopilot Config', ?, ?, ?)", args!(data.to_string(), ts, ts));
    }
    cfg
}

pub fn autopilot_config_json(cfg: &AutopilotConfig) -> Value {
    json!({
        "enabled": cfg.enabled,
        "server_host": cfg.server_host,
        "team_id": cfg.team_id,
        "santa_enabled": cfg.santa_enabled,
        "santa_auto_allow_generated": cfg.santa_auto_allow_generated,
        "ios_supervision_enabled": cfg.ios_supervision_enabled,
        "browser_forcelist": cfg.browser_forcelist,
        "apple_events_count": cfg.apple_events_apps.len(),
        "protected_paths": cfg.protected_paths,
    })
}
