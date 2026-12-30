//! Optional external `*.hive-addon.json` loader and federated Cloudflare Edge Marketplace client helpers.
use crate::{args, db::now, hive::Hive};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

const RETIRED_CORE_ADDON_SLUGS: &[&str] = &["life-coach", "index-my-life", "hive-call", "media-studio"];

fn addon_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(extra) = std::env::var("HIVE_ADDONS_DIR") {
        let trimmed = extra.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() { dirs.push(p); }
        }
    }
    dirs
}

pub fn core_bundles(_repo: Option<&Path>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut idx: HashMap<String, usize> = HashMap::new();
    for dir in addon_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".hive-addon.json"))).collect();
        paths.sort();
        for path in paths {
            let Some(b) = std::fs::read_to_string(&path).ok().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()) else { continue };
            let slug = b["app"]["slug"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            if slug.is_empty() || !b["app"].is_object() { continue; }
            if let Some(&pos) = idx.get(&slug) { out[pos] = b; } else { idx.insert(slug, out.len()); out.push(b); }
        }
    }
    out
}

fn bundle_meta(app: &Value) -> Value {
    let engines = if app["oss_engines"].is_array() { app["oss_engines"].clone() } else { json!([]) };
    let tags = if app["tags"].is_array() { app["tags"].clone() } else { engines.clone() };
    json!({"kind": app["kind"].as_str().filter(|x| !x.is_empty()).unwrap_or("interface"), "category": app["category"].as_str().unwrap_or(""), "author": app["author"].as_str().filter(|x| !x.is_empty()).unwrap_or("Hive"), "tweakable": app["tweakable"].as_bool().unwrap_or(true), "builtin": true, "oss_engines": engines, "tags": tags, "schema_version": crate::hive::setup::SETUP_SCHEMA_VERSION})
}

pub fn discover_catalog(repo: Option<&Path>) -> Vec<Value> {
    core_bundles(repo).into_iter().filter_map(|b| {
        let app = b.get("app")?.as_object()?;
        let slug = app.get("slug")?.as_str()?.trim();
        if slug.is_empty() { return None; }
        let meta = bundle_meta(&b["app"]);
        Some(json!({"slug": slug, "title": app.get("title").and_then(Value::as_str).unwrap_or(slug), "description": app.get("description").and_then(Value::as_str).unwrap_or(""), "kind": meta["kind"], "category": meta["category"], "author": meta["author"], "tweakable": meta["tweakable"], "builtin": true, "oss_engines": meta["oss_engines"], "tags": meta["tags"], "sha256": b["sha256"].as_str().unwrap_or(""), "votes": 0}))
    }).collect()
}

pub fn install_builtin(hive: &Hive, slug: &str) -> Option<Result<Value, String>> {
    let want = slug.trim();
    let bundle = core_bundles(hive.repo.as_deref()).into_iter().find(|b| b["app"]["slug"].as_str().is_some_and(|sl| sl.eq_ignore_ascii_case(want)))?;
    let (app, sha) = (&bundle["app"], bundle["sha256"].as_str().unwrap_or("").trim());
    let html = app["html"].as_str().unwrap_or("");
    if !sha.is_empty() && crate::util::hash(html) != sha.to_ascii_lowercase() { return Some(Err(format!("Core add-on '{want}' SHA-256 integrity check failed."))); }
    let (clean_slug, title, desc, meta) = (app["slug"].as_str().unwrap_or(want), app["title"].as_str().unwrap_or(want), app["description"].as_str().unwrap_or(""), bundle_meta(app));
    hive.db.run("insert into apps(slug,title,description,html,state_json,version,updated,meta) values(?,?,?,?,'{}',1,?,?) on conflict(slug) do update set title=excluded.title, description=excluded.description, html=excluded.html, updated=excluded.updated, meta=excluded.meta", args!(clean_slug, title, desc, html, now(), meta.to_string()));
    hive.bump();
    Some(Ok(json!({"slug": clean_slug, "title": title, "description": desc, "kind": meta["kind"], "builtin": true})))
}

pub fn seed_builtin_apps(hive: &Hive) {
    for slug in RETIRED_CORE_ADDON_SLUGS {
        hive.db.run(
            "delete from apps where lower(slug)=? and coalesce(case when json_valid(meta) then json_extract(meta,'$.builtin') else 0 end, 0) in (1, 'true')",
            args!(*slug),
        );
    }
    if hive.db.get("select slug from apps where lower(slug)='kokoro-tts'", &[]).is_some() {
        let meta = json!({"kind":"system","category":"voice","author":"Hive","tweakable":false,"builtin":true}).to_string();
        hive.db.run("update apps set meta=? where lower(slug)='kokoro-tts'", args!(meta));
    }
    let ts = now();
    for bundle in core_bundles(hive.repo.as_deref()) {
        let app = &bundle["app"];
        let (slug, html) = (app["slug"].as_str().unwrap_or("").trim(), app["html"].as_str().unwrap_or(""));
        if slug.is_empty() || html.is_empty() || hive.db.get("select slug from apps where slug=?", args!(slug)).is_some() { continue; }
        hive.db.run("insert or ignore into apps(slug,title,description,html,state_json,version,updated,meta) values(?,?,?,?,'{}',1,?,?)", args!(slug, app["title"].as_str().unwrap_or(slug), app["description"].as_str().unwrap_or(""), html, ts, bundle_meta(app).to_string()));
    }
}

fn is_allowed_url(raw: &str) -> bool { raw.starts_with("https://") || raw.starts_with("http://127.0.0.1") || raw.starts_with("http://localhost") }

pub fn resolve_registry_url(registry_url: &str, raw_url: &str) -> String {
    let raw = raw_url.trim();
    if is_allowed_url(raw) { return raw.to_string(); }
    if raw.starts_with('/') {
        let origin = registry_url.find("://").map(|i| { let rest = &registry_url[i + 3..]; rest.find('/').map(|j| &registry_url[..i + 3 + j]).unwrap_or(registry_url) }).unwrap_or("");
        return format!("{origin}{raw}");
    }
    format!("{}/{raw}", registry_url.rsplit_once('/').map_or(registry_url, |p| p.0))
}

pub fn marketplace_urls_from(hive: &Hive, env_urls: Option<&str>) -> Vec<String> {
    let (mut urls, mut seen) = (Vec::new(), HashSet::new());
    let mut push = |raw: &str| { let u = raw.trim().trim_end_matches('/'); if !u.is_empty() && !u.chars().any(|c| c.is_whitespace() || c.is_control()) && is_allowed_url(u) && seen.insert(u.to_ascii_lowercase()) { urls.push(u.to_string()); } };
    if let Some(raw_env) = env_urls { for part in raw_env.split(',') { push(part); } }
    let cfg = crate::db::config::load_edge_config(&hive.db);
    if !cfg.worker_url.is_empty() { push(&format!("{}/api/marketplace/index.json", cfg.worker_url)); }
    urls
}

pub fn search_registries(hive: &Hive, query: &str) -> (Vec<String>, Vec<Value>) {
    let registries = marketplace_urls_from(hive, std::env::var("HIVE_MARKETPLACE_URL").ok().as_deref());
    let (mut items, mut seen, q) = (Vec::new(), HashSet::new(), query.trim());
    let enc: String = q.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else if b == b' ' { "+".into() } else { format!("%{b:02X}") }).collect();
    for reg_url in &registries {
        let fetch_url = if !q.is_empty() && (reg_url.ends_with("/api/marketplace/index.json") || reg_url.ends_with("/api/marketplace/search")) { format!("{reg_url}?q={enc}") } else { reg_url.clone() };
        for mut it in ureq::get(&fetch_url).timeout(std::time::Duration::from_secs(5)).call().ok().and_then(|r| r.into_string().ok()).and_then(|b| serde_json::from_str::<Value>(&b).ok()).and_then(|v| v["addons"].as_array().cloned().or_else(|| v.as_array().cloned())).unwrap_or_default() {
            let slug = it["slug"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            if slug.is_empty() || !seen.insert(slug) { continue; }
            if let Some(raw_u) = it["url"].as_str().filter(|x| !x.trim().is_empty()) { it["url"] = json!(resolve_registry_url(reg_url, raw_u)); }
            if it["registry"].as_str().unwrap_or("").is_empty() { it["registry"] = json!(reg_url); }
            items.push(it);
        }
    }
    for b in discover_catalog(hive.repo.as_deref()) { let slug = b["slug"].as_str().unwrap_or("").trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { items.push(b); } }
    (registries, items)
}

pub fn download_addon_bundle(entry: &Value, registry_url: &str) -> Result<Value, String> {
    let body = ureq::get(&resolve_registry_url(registry_url, entry["url"].as_str().unwrap_or(""))).timeout(std::time::Duration::from_secs(15)).call().map_err(|e| format!("Failed downloading add-on: {e}"))?.into_string().map_err(|e| format!("Invalid add-on response: {e}"))?;
    let mut bundle = serde_json::from_str::<Value>(&body).ok().filter(|b| b["app"].is_object()).unwrap_or_else(|| { let mut app = entry.clone(); app["html"] = json!(body); json!({"app": app}) });
    let want_sha = entry["sha256"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    if !want_sha.is_empty() {
        let (body_ok, html_ok) = (crate::util::hash(&body) == want_sha, crate::util::hash(bundle["app"]["html"].as_str().unwrap_or("")) == want_sha);
        if !body_ok && !html_ok { return Err("Add-on SHA-256 integrity check failed; refused to install.".into()); }
        if html_ok && bundle["sha256"].as_str().unwrap_or("").is_empty() { bundle["sha256"] = json!(want_sha); }
    }
    Ok(bundle)
}

pub fn post_marketplace_publish(hive: &Hive, bundle: &Value) -> Result<Value, String> {
    let cfg = crate::db::config::load_edge_config(&hive.db);
    if cfg.worker_url.is_empty() { return Err("Connect your Cloudflare Edge Worker URL first via POST /api/edge/config.".into()); }
    let endpoint = format!("{}/api/marketplace/publish", cfg.worker_url);
    let mut req = ureq::post(&endpoint).timeout(std::time::Duration::from_secs(10)).set("Content-Type", "application/json");
    if !cfg.edge_token.is_empty() { req = req.set("Authorization", &format!("Bearer {}", cfg.edge_token)); }
    let remote: Value = match req.send_string(&bundle.to_string()) {
        Ok(resp) => { let txt = resp.into_string().unwrap_or_default(); serde_json::from_str(&txt).unwrap_or_else(|_| json!({"ok": true, "raw": txt})) }
        Err(ureq::Error::Status(code, resp)) => return Err(format!("Cloudflare Edge Marketplace returned HTTP {code}: {}", resp.into_string().unwrap_or_default())),
        Err(ureq::Error::Transport(e)) => return Err(format!("Could not reach Cloudflare Edge Marketplace at {}: {e}", cfg.worker_url)),
    };
    let out_slug = remote["slug"].as_str().filter(|x| !x.is_empty()).unwrap_or_else(|| bundle["app"]["slug"].as_str().unwrap_or(""));
    let sha256 = remote["sha256"].as_str().filter(|x| !x.is_empty()).unwrap_or_else(|| bundle["sha256"].as_str().unwrap_or(""));
    let raw_url = remote["url"].as_str().filter(|x| !x.is_empty()).map(str::to_string).unwrap_or_else(|| format!("/api/marketplace/bundles/{out_slug}"));
    let stripped_count = bundle["redacted_count"].as_u64().unwrap_or(0) + remote["stripped_count"].as_u64().unwrap_or(0);
    Ok(json!({"ok": true, "slug": out_slug, "sha256": sha256, "url": resolve_registry_url(&endpoint, &raw_url), "stripped_count": stripped_count}))
}
