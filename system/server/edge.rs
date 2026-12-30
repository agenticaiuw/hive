//! Single-path Cloudflare Edge connector, 1-click app publisher, and portable open-source exporter.
//! Local same-machine traffic stays on 127.0.0.1; cross-device tunnels and published apps route
//! through the owner's free Cloudflare Edge Worker (`system/edge/cf-edge/`) with zero platform lock-in.
use crate::{args, db::{now, Db}, hive::Hive, http::{decode, Req, Res}, ops};
use hive_protocol::p2p::{EdgeHostHandle, EdgeHttpReq, EdgeHttpRes};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn s(v: &Value) -> String { v.as_str().unwrap_or("").to_string() }

pub use crate::db::config::{load_edge_config as load_config, EdgeConfig};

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
        let id = format!("host-{}", crate::util::random(8));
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

pub fn save_config(db: &Db, patch: &Value) -> Result<EdgeConfig, String> {
    let cfg = crate::db::config::save_edge_config_db(db, patch)?;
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
        "published_apps": published, "worker_template": "system/edge/cf-edge/", "cloudflare_tokens_url": "https://dash.cloudflare.com/profile/api-tokens",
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
        "sha256": crate::util::hash(&standalone),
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
    let sha = crate::util::hash(&html);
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
#[path = "edge_tests.rs"]
mod tests;
