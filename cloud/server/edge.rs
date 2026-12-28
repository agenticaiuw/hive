//! Single-path Cloudflare Edge connector, 1-click app publisher, and portable open-source exporter.
//! Local same-machine traffic stays on 127.0.0.1; cross-device tunnels and published apps route
//! through the owner's free Cloudflare Edge Worker (`cloud/cf-edge/`) with zero platform lock-in.
use crate::{args, db::{now, Db}, hive::Hive, http::{decode, Req, Res}, ops};
use hive_protocol::p2p::{EdgeHostHandle, EdgeHttpReq, EdgeHttpRes};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn s(v: &Value) -> String { v.as_str().unwrap_or("").to_string() }

#[derive(Clone, Debug, Default)]
pub struct EdgeConfig {
    pub enabled: bool, pub worker_url: String, pub edge_token: String, pub cf_account_id: String,
    pub cf_api_token: String, pub tunnel_id: String, pub connected_at: i64, pub last_publish_at: i64,
}

struct TunnelMgr { gen: u64, device_id: String, handler: Arc<dyn Fn(EdgeHttpReq) -> EdgeHttpRes + Send + Sync>, active: Option<(String, String, EdgeHostHandle)> }
static TUNNEL_MGR: OnceLock<Mutex<HashMap<usize, TunnelMgr>>> = OnceLock::new();
fn tunnel_mgr() -> &'static Mutex<HashMap<usize, TunnelMgr>> { TUNNEL_MGR.get_or_init(|| Mutex::new(HashMap::new())) }
fn db_key(db: &Db) -> usize { db as *const Db as usize }

pub fn tunnel_online(db: &Db) -> bool {
    tunnel_mgr().lock().ok().and_then(|g| g.get(&db_key(db)).and_then(|m| m.active.as_ref().map(|t| t.2.is_online()))).unwrap_or(false)
}

fn apply_tunnel_config(db: &Db, cfg: &EdgeConfig) {
    let Ok(mut g) = tunnel_mgr().lock() else { return };
    let Some(m) = g.get_mut(&db_key(db)) else { return };
    if !cfg.enabled || cfg.worker_url.is_empty() { m.active = None; return; }
    if m.active.as_ref().is_some_and(|(u, t, _)| u == &cfg.worker_url && t == &cfg.edge_token) { return; }
    m.active = None;
    let h = hive_protocol::p2p::spawn_edge_host(cfg.worker_url.clone(), cfg.edge_token.clone(), m.device_id.clone(), m.handler.clone());
    m.active = Some((cfg.worker_url.clone(), cfg.edge_token.clone(), h));
}

fn maybe_gzip_edge_res(status: u16, headers: &mut HashMap<String, String>, body: &mut Vec<u8>) {
    if status != 200 || body.len() < 2048 || headers.contains_key("content-encoding") { return; }
    let ct = headers.get("content-type").map(|v| v.to_ascii_lowercase()).unwrap_or_default();
    if !(ct.starts_with("application/json") || ct.contains("+json") || ct.starts_with("text/") || ct.starts_with("application/javascript") || ct.contains("svg")) { return; }
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 4), flate2::Compression::fast());
    if std::io::Write::write_all(&mut enc, body).is_ok() {
        if let Ok(gz) = enc.finish() {
            if gz.len() + 64 < body.len() { *body = gz; headers.insert("x-hive-edge-gzip".into(), "1".into()); }
        }
    }
}

pub fn start_tunnel(hive: Arc<Hive>, handler: Arc<dyn Fn(Req) -> Res + Send + Sync>) {
    let id_path = hive.state.join("edge-host-id");
    let device_id = std::fs::read_to_string(&id_path).ok().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).unwrap_or_else(|| {
        let id = format!("host-{}", crate::api::random(8));
        let _ = hive_protocol::write_private_atomic(&id_path, id.as_bytes());
        id
    });
    let adapted: Arc<dyn Fn(EdgeHttpReq) -> EdgeHttpRes + Send + Sync> = Arc::new(move |r| {
        let (raw_path, qs) = r.path.split_once('?').unwrap_or((&r.path, ""));
        let query = qs.split('&').filter(|p| !p.is_empty()).map(|p| { let (k, v) = p.split_once('=').unwrap_or((p, "")); (decode(k), decode(v)) }).collect();
        let res = handler(Req { method: r.method, path: decode(raw_path), query, headers: r.headers, body: r.body, peer: "cf-edge".into() });
        let mut headers = HashMap::with_capacity(res.headers.len() + 3);
        headers.insert("content-type".into(), res.ctype);
        for (k, v) in res.headers { headers.insert(k.to_ascii_lowercase(), v); }
        headers.entry("cache-control".into()).or_insert_with(|| "no-store".into());
        let mut body = res.body;
        maybe_gzip_edge_res(res.status, &mut headers, &mut body);
        EdgeHttpRes { status: res.status, headers, body, ws_upgrade: res.ws_upgrade }
    });
    let key = db_key(&hive.db);
    let gen = {
        let mut g = tunnel_mgr().lock().unwrap();
        let next_gen = g.get(&key).map(|m| m.gen + 1).unwrap_or(1);
        g.insert(key, TunnelMgr { gen: next_gen, device_id, handler: adapted, active: None });
        next_gen
    };
    apply_tunnel_config(&hive.db, &load_config(&hive.db));
    let _ = std::thread::Builder::new().name("hive-edge-watch".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        if !tunnel_mgr().lock().ok().is_some_and(|g| g.get(&key).is_some_and(|m| m.gen == gen)) { break; }
        apply_tunnel_config(&hive.db, &load_config(&hive.db));
    });
}

fn clean_slug(raw: &str) -> Result<String, String> {
    let (mut out, mut prev_dash) = (String::new(), false);
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() { out.push(ch); prev_dash = false; }
        else if !out.is_empty() && !prev_dash { out.push('-'); prev_dash = true; }
        if out.len() >= 63 { break; }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() { Err("Provide a valid app slug (lowercase letters, digits, hyphens).".into()) } else { Ok(trimmed) }
}

fn validate_worker_url(raw: &str) -> Result<String, String> {
    let u = raw.trim().trim_end_matches('/');
    if u.is_empty() { return Ok(String::new()); }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) { return Err("Cloudflare Edge Worker URL contains invalid whitespace or control characters.".into()); }
    if !(u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost")) {
        return Err("Worker URL must start with https:// (or http://127.0.0.1 for local dev).".into());
    }
    Ok(u.to_string())
}

pub fn load_config(db: &Db) -> EdgeConfig {
    let row = db.get("select data_json from objects where kind='edge_config' order by id desc limit 1", &[]);
    let Some(d) = row.and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) else { return EdgeConfig::default(); };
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

pub fn save_config(db: &Db, patch: &Value) -> Result<EdgeConfig, String> {
    let mut cfg = load_config(db);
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
    apply_tunnel_config(db, &cfg);
    Ok(cfg)
}

fn redacted_config(cfg: &EdgeConfig) -> Value {
    json!({"enabled": cfg.enabled, "worker_url": cfg.worker_url, "has_edge_token": !cfg.edge_token.is_empty(), "cf_account_id": cfg.cf_account_id, "has_cf_api_token": !cfg.cf_api_token.is_empty(), "tunnel_id": cfg.tunnel_id, "connected_at": cfg.connected_at, "last_publish_at": cfg.last_publish_at})
}

fn record_edge_usage(hive: &Hive, tool: &str, target: &str, ok: bool) {
    hive.log(0, 0, 0, "tool-item", &json!({"tool": tool, "status": if ok { "done" } else { "failed" }, "arguments": {"target": target}}).to_string());
}

fn probe_worker_health(worker_url: &str) -> Value {
    match ureq::get(&format!("{worker_url}/health")).timeout(Duration::from_secs(3)).call() {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.into_string().unwrap_or_default();
            json!({"reachable": true, "status": status, "health": serde_json::from_str::<Value>(&body).unwrap_or_else(|_| json!({"raw": body}))})
        }
        Err(e) => json!({"reachable": false, "error": e.to_string()}),
    }
}

pub fn status_payload(hive: &Hive, probe: bool) -> Value {
    let cfg = load_config(&hive.db);
    let published: Vec<Value> = hive.db.all("select scope, title, data_json, updated from objects where kind='edge_publish' and status!='deleted' order by updated desc limit 50", &[]).into_iter().map(|r| {
        let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        d["slug"] = json!(s(&r["scope"])); d["title"] = json!(s(&r["title"])); d["updated"] = r["updated"].clone(); d
    }).collect();
    let ready = cfg.enabled && !cfg.worker_url.is_empty();
    let mut out = json!({
        "ok": true, "transport": if ready { "cloudflare_edge" } else { "localhost" }, "local_url": hive.local, "ready": ready,
        "tunnel_online": tunnel_online(&hive.db), "worker_configured": !cfg.worker_url.is_empty(), "config": redacted_config(&cfg),
        "published_apps": published, "worker_template": "cloud/cf-edge/", "cloudflare_tokens_url": "https://dash.cloudflare.com/profile/api-tokens",
    });
    if probe && !cfg.worker_url.is_empty() { out["remote_health"] = probe_worker_health(&cfg.worker_url); }
    out
}

fn resolve_app_payload(hive: &Hive, b: &Value) -> Result<(String, String, String, String, Value, i64), String> {
    let html_in = s(&b["html"]);
    if !html_in.trim().is_empty() {
        let slug = clean_slug(&if !s(&b["slug"]).is_empty() { s(&b["slug"]) } else { s(&b["title"]) })?;
        let title = { let t = s(&b["title"]); if t.trim().is_empty() { slug.clone() } else { t.trim().into() } };
        let state = if b["state"].is_object() { b["state"].clone() } else { json!({}) };
        return Ok((slug, title, s(&b["description"]).trim().into(), html_in, state, 1));
    }
    if let Some(tid) = b["task_id"].as_i64().filter(|&n| n > 0) {
        let row = hive.db.get("select title, view_html, view_state from tasks where id=?", args!(tid))
            .ok_or_else(|| format!("Task #{tid} not found."))?;
        let html = s(&row["view_html"]);
        if html.trim().is_empty() {
            return Err(format!("Task #{tid} has no HTML workspace to publish."));
        }
        let title = { let t = s(&b["title"]); if !t.trim().is_empty() { t.trim().into() } else { s(&row["title"]) } };
        let slug = clean_slug(&if !s(&b["slug"]).is_empty() { s(&b["slug"]) } else if !title.is_empty() { title.clone() } else { format!("task-{tid}") })?;
        let state = serde_json::from_str::<Value>(&s(&row["view_state"])).unwrap_or_else(|_| json!({}));
        return Ok((slug, title, s(&b["description"]).trim().into(), html, state, 1));
    }
    let slug = clean_slug(&s(&b["slug"]))?;
    let row = hive.db.get("select slug, title, description, html, state_json, version from apps where slug=?", args!(slug.clone()))
        .ok_or_else(|| format!("App '{slug}' not found. Pass `html`, `task_id`, or an existing app `slug`."))?;
    let state = serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or_else(|_| json!({}));
    Ok((slug, s(&row["title"]), s(&row["description"]), s(&row["html"]), state, row["version"].as_i64().unwrap_or(1)))
}

fn build_portable_bundle(slug: &str, title: &str, description: &str, html: &str, state: &Value, version: i64) -> Value {
    let boot = json!({
        "slug": slug, "title": title, "version": version, "state": state,
        "statePath": "/api/state", "exportPath": format!("/api/edge/export/{slug}")
    }).to_string().replace('<', "\\u003c");
    let bridge = format!(
        "<script>window.hiveEdge={{slug:{slug_j},version:{version},state:{boot}.state,async patchState(p){{const r=await fetch('/api/state',{{method:'POST',headers:{{'content-type':'application/json'}},body:JSON.stringify(p)}});if(r.ok){{const j=await r.json();this.state=j.state||this.state;this.version=j.version||this.version;}}return this.state;}}}};</script>",
        slug_j = json!(slug)
    );
    let standalone = if let Some(idx) = html.to_ascii_lowercase().find("</head>") {
        format!("{}{bridge}\n{}", &html[..idx], &html[idx..])
    } else if let Some(idx) = html.to_ascii_lowercase().find("</body>") {
        format!("{}{bridge}\n{}", &html[..idx], &html[idx..])
    } else {
        format!("<!doctype html><meta charset=\"utf-8\"><title>{}</title>{bridge}\n{html}", title.replace('<', "&lt;"))
    };
    let state_json = serde_json::to_string_pretty(state).unwrap_or_else(|_| "{}".into());
    let server_mjs = format!(
        "import http from 'node:http';\nimport fs from 'node:fs';\nimport path from 'node:path';\nimport {{ fileURLToPath }} from 'node:url';\nconst dir = path.dirname(fileURLToPath(import.meta.url));\nconst port = Number(process.env.PORT || 8080);\nlet state = JSON.parse(fs.readFileSync(path.join(dir, 'state.json'), 'utf8'));\nlet version = {version};\nhttp.createServer(async (req, res) => {{\n  const p = new URL(req.url || '/', 'http://127.0.0.1').pathname;\n  if (req.method === 'GET' && (p === '/' || p === '/app/{slug}')) {{ res.writeHead(200, {{ 'content-type': 'text/html; charset=utf-8' }}); return res.end(fs.readFileSync(path.join(dir, 'index.html'), 'utf8')); }}\n  if (req.method === 'GET' && p === '/api/state') {{ res.writeHead(200, {{ 'content-type': 'application/json' }}); return res.end(JSON.stringify({{ slug: {slug_j}, version, state }})); }}\n  if (req.method === 'POST' && p === '/api/state') {{ let raw = ''; for await (const c of req) raw += c; Object.assign(state, JSON.parse(raw || '{{}}')); version += 1; fs.writeFileSync(path.join(dir, 'state.json'), JSON.stringify(state, null, 2)); res.writeHead(200, {{ 'content-type': 'application/json' }}); return res.end(JSON.stringify({{ ok: true, version, state }})); }}\n  res.writeHead(404); res.end('Not found');\n}}).listen(port, '0.0.0.0');\n",
        slug_j = json!(slug)
    );
    let pkg_json = serde_json::to_string_pretty(&json!({
        "name": format!("hive-app-{slug}"), "version": format!("1.0.{version}"),
        "private": true, "type": "module", "scripts": {"start": "node server.mjs"}
    })).unwrap_or_default();
    let dockerfile = "FROM node:22-alpine\nWORKDIR /app\nCOPY package.json server.mjs index.html state.json ./\nEXPOSE 8080\nCMD [\"node\", \"server.mjs\"]\n";
    let readme = format!(
        "# {title}\n\n{}\n\nRun locally with `node server.mjs` (Node 22+) or in Docker:\n\n```bash\ndocker build -t {slug} .\ndocker run -p 8080:8080 {slug}\n```\n\nOr open `index.html` directly in any browser.\n",
        if description.is_empty() { "Portable open-source Hive app exported with zero platform lock-in." } else { description }
    );
    json!({
        "format": "hive-portable-app-v1",
        "slug": slug,
        "title": title,
        "description": description,
        "version": version,
        "sha256": crate::api::hash(&standalone),
        "exported_at": now(),
        "zero_lock_in": true,
        "files": {
            "index.html": standalone,
            "state.json": state_json,
            "server.mjs": server_mjs,
            "package.json": pkg_json,
            "Dockerfile": dockerfile,
            "README.md": readme,
        }
    })
}

fn publish_to_edge(hive: &Hive, b: &Value) -> Result<Value, (u16, String)> {
    let (slug, title, description, html, state, _) = resolve_app_payload(hive, b).map_err(|e| (400, e))?;
    if html.len() > 2 * 1024 * 1024 {
        return Err((413, "App HTML must be 2 MB or smaller.".into()));
    }
    if b["save_local"].as_bool().unwrap_or(true) && !s(&b["html"]).trim().is_empty() {
        let _ = ops::save_app(hive, &json!({"slug": slug, "title": title, "description": description, "html": html}));
        if state.is_object() {
            hive.db.run("update apps set state_json=? where slug=?", args!(state.to_string(), slug.clone()));
        }
    }
    let cfg = load_config(&hive.db);
    if cfg.worker_url.is_empty() {
        record_edge_usage(hive, "edge_publish", &slug, false);
        return Err((400, "Connect your free Cloudflare Edge Worker URL first via POST /api/edge/config.".into()));
    }
    let is_public = b["public"].as_bool().unwrap_or(true);
    let endpoint = format!("{}/api/publish", cfg.worker_url);
    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(10))
        .set("Content-Type", "application/json");
    if !cfg.edge_token.is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", cfg.edge_token));
    }
    let payload = json!({"slug": slug, "title": title, "description": description, "html": html, "state": state, "public": is_public});
    let remote: Value = match req.send_string(&payload.to_string()) {
        Ok(resp) => {
            let txt = resp.into_string().unwrap_or_default();
            serde_json::from_str(&txt).unwrap_or_else(|_| json!({"ok": true, "raw": txt}))
        }
        Err(ureq::Error::Status(code, resp)) => {
            record_edge_usage(hive, "edge_publish", &slug, false);
            return Err((502, format!("Cloudflare Edge Worker returned HTTP {code}: {}", resp.into_string().unwrap_or_default())));
        }
        Err(ureq::Error::Transport(e)) => {
            record_edge_usage(hive, "edge_publish", &slug, false);
            return Err((502, format!("Could not reach Cloudflare Edge Worker at {}: {e}", cfg.worker_url)));
        }
    };
    let ws_base = cfg.worker_url.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
    let app_url = format!("{}/app/{slug}", cfg.worker_url);
    let ws_url = format!("{ws_base}/app/{slug}/ws");
    let export_url = format!("{}/api/export/{slug}", cfg.worker_url);
    let sha = crate::api::hash(&html);
    let ts = now();
    let rec = json!({
        "slug": slug, "title": title, "url": app_url, "ws_url": ws_url, "export_url": export_url,
        "local_export_url": format!("/api/edge/export/{slug}"), "public": is_public,
        "version": remote["version"].as_i64().unwrap_or(1), "sha256": sha, "published_at": ts,
    });
    if let Some(row) = hive.db.get("select id from objects where kind='edge_publish' and scope=? order by id desc limit 1", args!(slug.clone())) {
        hive.db.run("update objects set title=?, data_json=?, updated=? where id=?", args!(title.clone(), rec.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    } else {
        hive.db.run(
            "insert into objects(kind, scope, status, title, data_json, created, updated) values('edge_publish', ?, 'open', ?, ?, ?, ?)",
            args!(slug.clone(), title.clone(), rec.to_string(), ts, ts),
        );
    }
    if let Some(row) = hive.db.get("select id, data_json from objects where kind='edge_config' order by id desc limit 1", &[]) {
        let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        d["last_publish_at"] = json!(ts);
        hive.db.run("update objects set data_json=?, updated=? where id=?", args!(d.to_string(), ts, row["id"].as_i64().unwrap_or(0)));
    }
    record_edge_usage(hive, "edge_publish", &slug, true);
    hive.bump();
    Ok(json!({"ok": true, "slug": slug, "title": title, "url": app_url, "ws_url": ws_url, "export_url": export_url, "local_export_url": format!("/api/edge/export/{slug}"), "sha256": sha, "remote": remote}))
}

fn export_portable(hive: &Hive, raw_slug: &str, want_html: bool) -> Result<Res, (u16, String)> {
    let slug = clean_slug(raw_slug).map_err(|e| (400, e))?;
    let local_app = hive.db.get("select slug, title, description, html, state_json, version from apps where slug=?", args!(slug.clone()));
    let bundle = if let Some(row) = local_app {
        let state = serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or_else(|_| json!({}));
        build_portable_bundle(&slug, &s(&row["title"]), &s(&row["description"]), &s(&row["html"]), &state, row["version"].as_i64().unwrap_or(1))
    } else if let Some(tid) = slug.strip_prefix("task-").and_then(|n| n.parse::<i64>().ok()) {
        let row = hive.db.get("select title, view_html, view_state from tasks where id=?", args!(tid)).ok_or((404, format!("Task #{tid} not found.")))?;
        let html = s(&row["view_html"]);
        if html.trim().is_empty() { return Err((404, format!("Task #{tid} has no HTML workspace."))); }
        let state = serde_json::from_str::<Value>(&s(&row["view_state"])).unwrap_or_else(|_| json!({}));
        build_portable_bundle(&slug, &s(&row["title"]), "Exported Hive workspace.", &html, &state, 1)
    } else {
        let cfg = load_config(&hive.db);
        if cfg.worker_url.is_empty() {
            return Err((404, format!("App '{slug}' not found locally and no Cloudflare Edge Worker is configured.")));
        }
        let mut req = ureq::get(&format!("{}/api/export/{slug}", cfg.worker_url)).timeout(Duration::from_secs(10));
        if !cfg.edge_token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", cfg.edge_token));
        }
        let txt = req.call().map_err(|e| (502, format!("Edge export failed: {e}")))?.into_string().unwrap_or_default();
        serde_json::from_str(&txt).map_err(|_| (502, "Edge Worker returned invalid export JSON.".into()))?
    };
    record_edge_usage(hive, "edge_export", &slug, true);
    if want_html {
        let html = s(&bundle["files"]["index.html"]);
        Ok(Res::new(200, "text/html; charset=utf-8", html).header("Content-Disposition", &format!("attachment; filename=\"{slug}.html\"")))
    } else {
        Ok(Res::json(&bundle).header("Content-Disposition", &format!("attachment; filename=\"{slug}-portable.json\"")))
    }
}

pub fn handle_api(hive: &Arc<Hive>, req: &Req, parts: &[&str], b: &Value) -> Option<Res> {
    match (req.method.as_str(), parts) {
        ("GET", ["api", "edge", "status"]) => Some(Res::json(&status_payload(hive, req.q("probe") == "1"))),
        ("POST", ["api", "edge", "config"]) => match save_config(&hive.db, b) {
            Ok(cfg) => {
                record_edge_usage(hive, "edge_config", &cfg.worker_url, true);
                hive.bump();
                Some(Res::json(&json!({"ok": true, "config": redacted_config(&cfg), "status": status_payload(hive, false)})))
            }
            Err(e) => Some(Res::err(400, &e)),
        },
        ("POST", ["api", "edge", "publish"]) => Some(match publish_to_edge(hive, b) {
            Ok(v) => Res::json(&v),
            Err((code, e)) => Res::err(code, &e),
        }),
        ("GET", ["api", "edge", "export", slug]) => Some(match export_portable(hive, slug, req.q("format") == "html") {
            Ok(res) => res,
            Err((code, e)) => Res::err(code, &e),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn test_hive() -> (Arc<Hive>, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("hive-edge-test-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into());
        let tok = "test-edge-bearer-token";
        hive.db.run("insert into tokens(hash, node, at) values(?, 'test', ?)", args!(crate::api::hash(tok), now()));
        (hive, tok.into(), dir)
    }

    fn req(method: &str, path: &str, tok: &str, body: Value) -> Req {
        let mut headers = HashMap::new();
        headers.insert("host".into(), "127.0.0.1:8790".into());
        headers.insert("authorization".into(), format!("Bearer {tok}"));
        let raw = if body.is_null() { Vec::new() } else { body.to_string().into_bytes() };
        Req { method: method.into(), path: path.into(), query: Default::default(), headers, body: raw, peer: "127.0.0.1".into() }
    }

    #[test]
    fn edge_config_status_redacts_secrets_and_persists_in_objects() {
        let (hive, tok, dir) = test_hive();
        let r0 = crate::api::handle(&hive, req("GET", "/api/edge/status", &tok, Value::Null));
        assert_eq!(r0.status, 200);
        let st0: Value = serde_json::from_slice(&r0.body).unwrap();
        assert_eq!((st0["transport"].as_str(), st0["ready"].as_bool(), st0["tunnel_online"].as_bool()), (Some("localhost"), Some(false), Some(false)));
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"worker_url": "ftp://bad.invalid"}))).status, 400);
        let r1 = crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": "https://hive-edge.example.workers.dev/", "edge_token": "super-secret-edge-token", "cf_account_id": "acc-123", "cf_api_token": "super-secret-cf-token"})));
        assert_eq!(r1.status, 200);
        let raw_txt = String::from_utf8_lossy(&r1.body);
        assert!(!raw_txt.contains("super-secret-edge-token") && !raw_txt.contains("super-secret-cf-token"), "secrets must never leak");
        let st1: Value = serde_json::from_slice(&r1.body).unwrap();
        assert_eq!((st1["config"]["worker_url"].as_str(), st1["config"]["has_edge_token"].as_bool(), st1["config"]["has_cf_api_token"].as_bool(), st1["status"]["transport"].as_str(), st1["status"]["ready"].as_bool()), (Some("https://hive-edge.example.workers.dev"), Some(true), Some(true), Some("cloudflare_edge"), Some(true)));
        assert!(hive.db.get("select kind from objects where kind='edge_config' limit 1", &[]).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_publish_and_portable_export_roundtrip_against_mock_worker() {
        let (hive, tok, dir) = test_hive();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
            while let Ok(n) = stream.read(&mut ch) { if n == 0 { break; } buf.extend_from_slice(&ch[..n]); if buf.ends_with(b"}") { break; } }
            let req_txt = String::from_utf8_lossy(&buf); assert!(req_txt.contains("POST /api/publish HTTP/1.1") && req_txt.contains("Authorization: Bearer mock-edge-tok"));
            let body = r#"{"ok":true,"slug":"quiz-live","version":3,"url":"/app/quiz-live","ws_url":"/app/quiz-live/ws","export_url":"/api/export/quiz-live"}"#;
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        });
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{}", addr.port()), "edge_token": "mock-edge-tok"}))).status, 200);
        let pub_res = crate::api::handle(&hive, req("POST", "/api/edge/publish", &tok, json!({"slug": "quiz-live", "title": "Quiz Live", "description": "Classroom quiz", "html": "<!doctype html><html><head><title>Quiz</title></head><body><h1>Live Quiz</h1></body></html>", "state": {"question": 1}})));
        srv.join().unwrap();
        assert_eq!(pub_res.status, 200);
        let pub_v: Value = serde_json::from_slice(&pub_res.body).unwrap();
        assert_eq!((pub_v["ok"].as_bool(), pub_v["url"].as_str(), pub_v["ws_url"].as_str()), (Some(true), Some(format!("http://127.0.0.1:{}/app/quiz-live", addr.port()).as_str()), Some(format!("ws://127.0.0.1:{}/app/quiz-live/ws", addr.port()).as_str())));
        let exp_res = crate::api::handle(&hive, req("GET", "/api/edge/export/quiz-live", &tok, Value::Null));
        assert_eq!(exp_res.status, 200);
        let exp_v: Value = serde_json::from_slice(&exp_res.body).unwrap();
        assert_eq!((exp_v["format"].as_str(), exp_v["zero_lock_in"].as_bool()), (Some("hive-portable-app-v1"), Some(true)));
        for f in ["index.html", "state.json", "server.mjs", "package.json", "Dockerfile", "README.md"] { assert!(exp_v["files"][f].as_str().is_some_and(|x| !x.is_empty()), "missing {f}"); }
        assert!(exp_v["files"]["state.json"].as_str().unwrap().contains("\"question\": 1"));
        let cat = crate::db::settings_catalog::catalog(&hive);
        assert_eq!(cat["settings"].as_array().unwrap().iter().find(|x| x["key"] == "cloudflare_edge_enabled").unwrap()["current"], json!(true));
        assert_eq!(crate::db::settings_catalog::apply_setting(&hive, &json!({"key": "cloudflare_edge_enabled", "value": false})).unwrap()["value"], json!(false));
        let files_dir = dir.join("files");
        std::fs::create_dir_all(&files_dir).unwrap(); std::fs::write(files_dir.join("verify-proof.png"), b"PNGDATA").unwrap();
        let direct_res = crate::api::handle(&hive, req("GET", "/api/files/verify-proof.png", &tok, Value::Null));
        assert_eq!((direct_res.status, direct_res.body.as_slice()), (200, &b"PNGDATA"[..]));
        assert_eq!(crate::api::handle(&hive, req("GET", "/api/files/..%2Fsecret.txt", &tok, Value::Null)).status, 404);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_tunnel_connects_and_forwards_api_on_config_save() {
        let (hive, tok, dir) = test_hive();
        let h = hive.clone();
        start_tunnel(hive.clone(), Arc::new(move |r| crate::api::handle(&h, r)));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let api_tok = tok.clone();
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut rd = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut ws_key, mut auth) = (String::new(), String::new(), String::new());
            rd.read_line(&mut first).unwrap();
            loop {
                let mut l = String::new(); rd.read_line(&mut l).unwrap();
                if l.trim().is_empty() { break; }
                if let Some((k, v)) = l.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); }
                    if k.trim().eq_ignore_ascii_case("authorization") { auth = v.trim().into(); }
                }
            }
            assert_eq!(auth, "Bearer live-tunnel-tok");
            let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", hive_protocol::p2p::ws_accept_key(&ws_key));
            stream.write_all(resp.as_bytes()).unwrap(); stream.flush().unwrap();
            let frame = json!({"type":"http_req","id":"q1","method":"GET","path":"/api/edge/status","headers":{"authorization":format!("Bearer {api_tok}")},"body_b64":""}).to_string();
            let b = frame.as_bytes();
            let mut out = vec![0x81u8];
            if b.len() < 126 { out.push(b.len() as u8); } else { out.push(126); out.extend_from_slice(&(b.len() as u16).to_be_bytes()); }
            out.extend_from_slice(b); stream.write_all(&out).unwrap(); stream.flush().unwrap();
            let mut hdr = [0u8; 2]; rd.read_exact(&mut hdr).unwrap();
            let len: usize = match hdr[1] & 0x7f { 126 => { let mut x = [0u8; 2]; rd.read_exact(&mut x).unwrap(); u16::from_be_bytes(x) as usize } n => n as usize };
            let mut mask = [0u8; 4]; rd.read_exact(&mut mask).unwrap();
            let mut data = vec![0u8; len]; rd.read_exact(&mut data).unwrap();
            for (i, byte) in data.iter_mut().enumerate() { *byte ^= mask[i & 3]; }
            let res: Value = serde_json::from_slice(&data).unwrap();
            assert_eq!((res["type"].as_str(), res["id"].as_str(), res["status"].as_u64()), (Some("http_res"), Some("q1"), Some(200)));
            let body: Value = serde_json::from_slice(&hive_protocol::b64::decode(res["body_b64"].as_str().unwrap()).unwrap()).unwrap();
            assert_eq!((body["ok"].as_bool(), body["tunnel_online"].as_bool()), (Some(true), Some(true)));
        });
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "live-tunnel-tok"}))).status, 200);
        srv.join().unwrap();
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": false}))).status, 200);
        assert!(!tunnel_online(&hive.db));
        tunnel_mgr().lock().unwrap().remove(&db_key(&hive.db));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_tunnel_gzips_large_compressible_responses() {
        let raw = json!({"ok": true, "items": (0..120).map(|i| json!({"id": i, "title": format!("Item #{i}")})).collect::<Vec<_>>()}).to_string();
        let (mut h, mut b) = (HashMap::from([("content-type".into(), "application/json".into())]), raw.as_bytes().to_vec());
        maybe_gzip_edge_res(200, &mut h, &mut b);
        assert!(h.get("x-hive-edge-gzip").map(String::as_str) == Some("1") && b.len() + 64 < raw.len());
        let mut out = String::new();
        flate2::read::GzDecoder::new(b.as_slice()).read_to_string(&mut out).unwrap();
        assert_eq!(out, raw);
        let (mut sh, mut sb) = (HashMap::from([("content-type".into(), "image/png".into())]), vec![b'A'; 4096]);
        maybe_gzip_edge_res(200, &mut sh, &mut sb);
        assert!(!sh.contains_key("x-hive-edge-gzip") && sb.len() == 4096);
    }

    #[test]
    fn edge_tunnel_relays_phone_device_ws_auth_and_disconnect() {
        let _guard = crate::hive::PHONE_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let (hive, tok, dir) = test_hive();
        let phone_tok = "valid-phone-token-0123456789abcdef0123456789abcdef";
        std::fs::write(dir.join("phone-token"), phone_tok).unwrap();
        let h = hive.clone();
        start_tunnel(hive.clone(), Arc::new(move |r| crate::api::handle(&h, r)));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let p_tok = phone_tok.to_string();
        let srv = std::thread::spawn(move || {
            fn send_txt(s: &mut std::net::TcpStream, txt: &str) {
                let (b, mut out) = (txt.as_bytes(), vec![0x81u8]);
                if b.len() < 126 { out.push(b.len() as u8); } else { out.push(126); out.extend_from_slice(&(b.len() as u16).to_be_bytes()); }
                out.extend_from_slice(b); s.write_all(&out).unwrap(); s.flush().unwrap();
            }
            fn recv_json(rd: &mut impl Read) -> Value {
                let mut hdr = [0u8; 2]; rd.read_exact(&mut hdr).unwrap();
                let len: usize = match hdr[1] & 0x7f { 126 => { let mut x = [0u8; 2]; rd.read_exact(&mut x).unwrap(); u16::from_be_bytes(x) as usize } 127 => { let mut x = [0u8; 8]; rd.read_exact(&mut x).unwrap(); u64::from_be_bytes(x) as usize } n => n as usize };
                let mut mask = [0u8; 4]; rd.read_exact(&mut mask).unwrap();
                let mut data = vec![0u8; len]; rd.read_exact(&mut data).unwrap();
                for (i, byte) in data.iter_mut().enumerate() { *byte ^= mask[i & 3]; }
                serde_json::from_slice(&data).unwrap()
            }
            let (mut stream, _) = listener.accept().unwrap();
            let mut rd = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut ws_key) = (String::new(), String::new());
            rd.read_line(&mut first).unwrap();
            loop {
                let mut l = String::new(); rd.read_line(&mut l).unwrap();
                if l.trim().is_empty() { break; }
                if let Some((k, v)) = l.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("sec-websocket-key") { ws_key = v.trim().into(); }
                }
            }
            let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", hive_protocol::p2p::ws_accept_key(&ws_key));
            stream.write_all(resp.as_bytes()).unwrap(); stream.flush().unwrap();

            // 1. Unauthorized /phone/device -> 401 "Invalid iPhone key."
            send_txt(&mut stream, &json!({"type":"ws_open","id":"bad-1","path":"/phone/device","headers":{}}).to_string());
            let bad = recv_json(&mut rd);
            assert_eq!((bad["type"].as_str(), bad["id"].as_str(), bad["status"].as_u64()), (Some("ws_open_res"), Some("bad-1"), Some(401)));
            let bad_body = String::from_utf8(hive_protocol::b64::decode(bad["body_b64"].as_str().unwrap()).unwrap()).unwrap();
            assert!(bad_body.contains("Invalid iPhone key."), "unexpected 401 body: {bad_body}");
            assert!(!hive_phone::connected());

            // 2. Valid /phone/device -> 101 + hive_phone::connected() == true + initial update frame
            send_txt(&mut stream, &json!({"type":"ws_open","id":"ok-1","path":"/phone/device","headers":{"authorization":format!("Bearer {p_tok}"),"x-hive-version":"dev","x-hive-build":"7"}}).to_string());
            let ok = recv_json(&mut rd);
            assert_eq!((ok["type"].as_str(), ok["id"].as_str(), ok["status"].as_u64()), (Some("ws_open_res"), Some("ok-1"), Some(101)));
            assert!(hive_phone::connected(), "phone must be connected immediately once 101 is returned");
            let upd = recv_json(&mut rd);
            assert_eq!((upd["type"].as_str(), upd["id"].as_str()), (Some("ws_msg"), Some("ok-1")));
            assert_eq!(serde_json::from_str::<Value>(upd["data"].as_str().unwrap()).unwrap(), json!({"update": null}));

            // 3. Clean disconnect -> hive_phone::connected() returns false immediately
            send_txt(&mut stream, &json!({"type":"ws_close","id":"ok-1"}).to_string());
            let t0 = std::time::Instant::now();
            while hive_phone::connected() && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!hive_phone::connected(), "phone must disconnect cleanly on ws_close");
        });
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": true, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "phone-relay-tok"}))).status, 200);
        srv.join().unwrap();
        assert_eq!(crate::api::handle(&hive, req("POST", "/api/edge/config", &tok, json!({"enabled": false}))).status, 200);
        tunnel_mgr().lock().unwrap().remove(&db_key(&hive.db));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn call_node_waits_briefly_for_phone_rebind_and_errors_when_offline() {
        let _guard = crate::hive::PHONE_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!hive_phone::connected());
        let (hive, _, dir) = test_hive();
        let node = json!({"id": crate::hive::PHONE_ID, "kind": "phone", "name": "iPhone"});
        hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values(?,'phone','iPhone','','[]',0,'1')", args!(crate::hive::PHONE_ID));

        let ((in_tx, in_rx), (out_tx, _out_rx)) = (std::sync::mpsc::channel::<String>(), std::sync::mpsc::channel::<String>());
        let h_bg = hive.clone();
        let rebind = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            hive_phone::device_bridge(hive_protocol::p2p::EdgeWsBridge { rx: in_rx, tx: out_tx }, "1.2.4".into(), 99);
            let c = h_bg.wait_until(2_000, || h_bg.db.get("select id from calls where node=? and status='queued' order by id desc limit 1", args!(crate::hive::PHONE_ID))).unwrap();
            h_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"text": "ok-rebound"}).to_string(), c["id"].clone()));
            h_bg.bump();
        });
        let t_ok = std::time::Instant::now();
        let ok = hive.call_node(&node, "phone_screenshot", &json!({}), 1, 5).unwrap();
        rebind.join().unwrap();
        assert_eq!(ok["text"], "ok-rebound");
        assert!(t_ok.elapsed() < Duration::from_millis(2_500));

        drop(in_tx);
        let t0 = std::time::Instant::now();
        while hive_phone::connected() && t0.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hive_phone::connected());
        let t_err = std::time::Instant::now();
        let err = hive.call_node(&node, "phone_screenshot", &json!({}), 1, 5).unwrap_err();
        assert_eq!(err, "The iPhone is offline. Open Hive Phone first.");
        assert!(t_err.elapsed() >= Duration::from_millis(2_800));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
