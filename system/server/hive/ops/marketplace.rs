//! Federated Marketplace search, ranking, add-on suggestions, publishing, and installation.

use super::apps::{addon_meta, export_addon, import_addon, list_apps};
use crate::hive::voice_tts::{save_kokoro, save_parakeet};
use crate::hive::Hive;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

/// Federated marketplace registry URLs: comma-separated `HIVE_MARKETPLACE_URL` entries plus the owner's configured
/// Cloudflare Edge Marketplace (`<worker_url>/api/marketplace/index.json`). Zero hardcoded club GitHub hosting.
pub fn marketplace_urls(hive: &Hive) -> Vec<String> {
    crate::hive::builtin_apps::marketplace_urls_from(hive, std::env::var("HIVE_MARKETPLACE_URL").ok().as_deref())
}

/// Search configured federated Marketplace registries and local core add-ons in `addons/` (see `rank_addons` for order).
pub fn search_addons(hive: &Hive, query: &str) -> Value {
    let (registries, items) = crate::hive::builtin_apps::search_registries(hive, query);
    json!({"registry": registries.first().cloned().unwrap_or_default(), "registries": registries, "addons": rank_addons(items, query)})
}

/// Build a human-readable approval preview for publishing a sanitized local app bundle to Cloudflare Edge Marketplace.
pub fn publish_addon_preview(hive: &Hive, slug_raw: &str) -> Result<(String, String, String), String> {
    let bundle = export_addon(hive, slug_raw)?;
    let app = &bundle["app"];
    let slug = s(&app["slug"]);
    let cfg = crate::db::config::load_edge_config(&hive.db);
    let endpoint = if cfg.worker_url.is_empty() { "(Cloudflare Edge Worker URL not configured)".into() } else { format!("{}/api/marketplace/publish", cfg.worker_url) };
    let target_url = if cfg.worker_url.is_empty() { String::new() } else { format!("{}/api/marketplace/bundles/{slug}", cfg.worker_url) };
    let mut lines = vec![format!("Registry: {endpoint}"), format!("Slug: {slug}"), format!("Title: {}", s(&app["title"])), format!("Kind: {} · Category: {}", s(&app["kind"]), s(&app["category"]))];
    for (lbl, k) in [("Author", "author"), ("Repo URL", "repo_url"), ("Preview URL", "preview_url"), ("Description", "description")] {
        let v = s(&app[k]);
        if !v.trim().is_empty() { lines.push(format!("{lbl}: {}", v.trim())); }
    }
    let tags: Vec<&str> = app["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !tags.is_empty() { lines.push(format!("Tags: {}", tags.join(", "))); }
    lines.push(format!("Bundle: {} bytes HTML · SHA-256 {} · {} PII item(s) scrubbed (private app state & personal project rules excluded)", s(&app["html"]).len(), short(&s(&bundle["sha256"]), 16), bundle["redacted_count"].as_u64().unwrap_or(0)));
    Ok((lines.join("\n"), "Hive Marketplace".into(), target_url))
}

fn marketplace_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Export a sanitized PII-free bundle via `export_addon` (excluding private app state and personal project rules)
/// and publish it to the owner's Cloudflare Edge Marketplace.
pub fn publish_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
    let mut bundle = export_addon(hive, slug)?;
    if let Some(m) = bundle.as_object_mut() {
        m.remove("demo_state");
        m.insert("rules".into(), json!([]));
    }
    let out = crate::hive::builtin_apps::post_marketplace_publish(hive, &bundle)?;
    marketplace_cache().lock().unwrap().clear();
    Ok(out)
}

/// Collective wisdom first: entries whose name, tags, category or engines match the query outrank a mention in the
/// description, and community votes order the rest. Each entry comes back with its full metadata.
pub fn rank_addons(items: Vec<Value>, query: &str) -> Vec<Value> {
    let terms: Vec<String> = query.to_ascii_lowercase().split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_string())
        .filter(|t| !t.is_empty()).collect();
    let text = |it: &Value, keys: &[&str]| keys.iter().map(|k| it[*k].to_string()).collect::<String>().to_ascii_lowercase();
    let mut ranked: Vec<(i64, i64, Value)> = items
        .into_iter()
        .filter_map(|mut it| {
            if s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
            let (name, rest) = (text(&it, &["slug", "title", "tags", "category", "oss_engines"]), text(&it, &["description", "author"]));
            let hits: i64 = terms.iter().map(|t| if name.contains(t) { 3 } else { rest.contains(t) as i64 }).sum();
            let meta = addon_meta(&it, &Value::Null);
            it.as_object_mut()?.extend(meta);
            (terms.is_empty() || hits > 0).then(|| (hits, it["votes"].as_i64().unwrap_or(0), it))
        })
        .collect();
    ranked.sort_by_key(|(hits, votes, _)| std::cmp::Reverse((*hits, *votes)));
    ranked.into_iter().map(|r| r.2).collect()
}

fn cached_marketplace_index(hive: &Hive) -> Vec<Value> {
    use std::time::{Duration, Instant};
    let regs = marketplace_urls(hive);
    let mut out = if regs.is_empty() { Vec::new() } else {
        let (key, cache) = (regs.join("|"), marketplace_cache());
        let cached = cache.lock().unwrap().get(&key).and_then(|(at, ok, v)| (at.elapsed() < Duration::from_secs(if *ok { 60 } else { 15 })).then(|| v.clone()));
        if let Some(v) = cached { v } else {
            let (mut fetched, mut seen, mut any_ok) = (Vec::new(), HashSet::new(), false);
            for reg_url in &regs {
                if let Some(v) = ureq::get(reg_url).timeout(Duration::from_millis(1200)).call().ok().and_then(|r| r.into_string().ok()).and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                    any_ok = true;
                    for mut it in v["addons"].as_array().cloned().or_else(|| v.as_array().cloned()).unwrap_or_default() {
                        let slug = s(&it["slug"]).trim().to_ascii_lowercase();
                        if slug.is_empty() || !seen.insert(slug) { continue; }
                        if let Some(u) = it["url"].as_str().filter(|x| !x.trim().is_empty()) { it["url"] = json!(crate::hive::builtin_apps::resolve_registry_url(reg_url, u)); }
                        if s(&it["registry"]).is_empty() { it["registry"] = json!(reg_url); }
                        fetched.push(it);
                    }
                }
            }
            let mut g = cache.lock().unwrap();
            let final_v = if any_ok || !g.contains_key(&key) { fetched } else { g.get(&key).map(|e| e.2.clone()).unwrap_or_default() };
            g.insert(key, (Instant::now(), any_ok, final_v.clone()));
            final_v
        }
    };
    let mut seen: HashSet<String> = out.iter().map(|it| s(&it["slug"]).trim().to_ascii_lowercase()).collect();
    for b in crate::hive::builtin_apps::discover_catalog(hive.repo.as_deref()) { let slug = s(&b["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { out.push(b); } }
    out
}

/// Fast, principled Marketplace discovery helper for `add_tasks`: extracts salient domain terms,
/// matches installed apps and the cached/live Marketplace index, and returns at most 2 high-precision hints.
pub fn suggest_matching_addons(hive: &Hive, texts: &[String]) -> Vec<String> {
    const STOP: &[&str] = &["the","and","for","with","this","that","from","into","have","your","need","want","make","build","create","fix","bug","error","test","tests","add","update","edit","file","files","code","change","check","run","use","using","help","please","just","like","can","you","our","all","new","get","set","let","put","show","open","work","task","app","tool","rust","python","swift","script","compiler","parser","function","module","server","client","api","json","html","css","repo","git","branch","commit","push","pull","merge","issue","line","lines","log","logs","data","type","value","name","list","item","items","mode","view","page","panel","button","click","bar","tab","window","user","owner","agent","hive","local","remote","about","also","then","when","what","how","why","should","would","could","before","after","more","some","only","very","still","already","prompt"];
    let tok = |raw: &str| -> Vec<String> { raw.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 3).map(String::from).collect() };
    fn sing(w: &str) -> &str { if w.len() >= 5 && !w.ends_with("ss") { w.strip_suffix('s').unwrap_or(w) } else { w } }
    let hit = |q: &str, c: &str| q == c || sing(q) == sing(c) || (q.len() >= 6 && c.len() >= 6 && q.as_bytes()[..6] == c.as_bytes()[..6]);
    let mut q_terms = Vec::new();
    for t in texts { for w in tok(t) { if !STOP.contains(&w.as_str()) && !q_terms.contains(&w) { q_terms.push(w); } } }
    if q_terms.is_empty() { return Vec::new(); }
    let installed = list_apps(hive);
    let inst_slugs: HashSet<String> = installed.iter().map(|a| s(&a["slug"]).trim().to_ascii_lowercase()).collect();
    let (mut cands, mut seen) = (installed, inst_slugs.clone());
    for it in cached_marketplace_index(hive) { let slug = s(&it["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { cands.push(it); } }
    let mut scored: Vec<(i64, usize, i64, bool, String, String)> = cands.into_iter().filter_map(|it| {
        let slug = s(&it["slug"]).trim().to_string();
        if slug.is_empty() || slug == "parakeet-voice" || slug == "kokoro-tts" || s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
        let title = { let t = s(&it["title"]).trim().to_string(); if t.is_empty() { slug.clone() } else { t } };
        let (st_t, tg_t, ds_t) = (tok(&format!("{slug} {title}")), tok(&format!("{} {} {}", it["tags"], s(&it["category"]), it["oss_engines"])), tok(&s(&it["description"])));
        let (mut st_h, mut tg_h, mut ds_h) = (0usize, 0usize, 0usize);
        for q in &q_terms { if st_t.iter().any(|c| hit(q, c)) { st_h += 1; } else if tg_t.iter().any(|c| hit(q, c)) { tg_h += 1; } else if ds_t.iter().any(|c| hit(q, c)) { ds_h += 1; } }
        let (hi_h, score) = (st_h + tg_h, (st_h * 4 + tg_h * 3 + ds_h) as i64);
        (hi_h >= 2 || (st_h >= 1 && score >= 6)).then(|| (score, hi_h, it["votes"].as_i64().unwrap_or(0), inst_slugs.contains(&slug.to_ascii_lowercase()), slug, title))
    }).collect();
    scored.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    scored.into_iter().take(2).map(|(_, _, _, is_inst, slug, title)| if is_inst {
        format!("Matching installed Hive add-on: `{slug}` ({title}) — inspect via ui(action=\"list_apps\") or ui(action=\"export_addon\", slug=\"{slug}\") instead of rebuilding from scratch.")
    } else {
        format!("Matching Marketplace Discover add-on: `{slug}` ({title}) — install via ui(action=\"install_addon\", slug=\"{slug}\") instead of rebuilding from scratch.")
    }).collect()
}

pub fn install_addon(hive: &Hive, slug_or_url: &str) -> Result<Value, String> {
    let target = slug_or_url.trim();
    if target.is_empty() { return Err("Give an add-on slug or https:// .hive-addon.json URL.".into()); }
    if target.eq_ignore_ascii_case("parakeet-voice") { return Ok(json!({"app": save_parakeet(hive)?, "rules_added": 0, "permissions": ["mic"]})); }
    if target.eq_ignore_ascii_case("kokoro-tts") { return Ok(json!({"app": save_kokoro(hive)?, "rules_added": 0, "permissions": []})); }
    let (entry, registry_url) = if target.starts_with("https://") || target.starts_with("http://127.0.0.1") || target.starts_with("http://localhost") {
        (json!({"url": target, "slug": target.rsplit('/').next().unwrap_or("").trim_end_matches(".html")}), String::new())
    } else {
        let found = search_addons(hive, target);
        let it = found["addons"].as_array().into_iter().flatten().find(|it| s(&it["slug"]).eq_ignore_ascii_case(target)).cloned().ok_or_else(|| format!("Add-on '{target}' not found in marketplace."))?;
        let reg = s(&it["registry"]);
        (it, if reg.is_empty() { s(&found["registry"]) } else { reg })
    };
    if s(&entry["url"]).trim().is_empty() {
        if let Some(res) = crate::hive::builtin_apps::install_builtin(hive, target) { return Ok(json!({"app": res?, "rules_added": 0, "permissions": []})); }
        return Err(format!("Add-on '{target}' is listed in the catalog without a hosted bundle URL yet."));
    }
    import_addon(hive, &crate::hive::builtin_apps::download_addon_bundle(&entry, &registry_url)?)
}
