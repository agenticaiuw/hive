//! Saved and discovered project links (`/api/projects/:slug/links`).

use super::s;
use crate::{args, db::now, hive::Hive, http::Res};
use serde_json::{json, Value};
use std::collections::HashSet;

fn extract_urls(text: &str, out: &mut Vec<String>) {
    let mut i = 0;
    while i < text.len() {
        let rem = &text[i..];
        let Some(off) = rem.find("https://").into_iter().chain(rem.find("http://")).min() else { break; };
        let start = i + off;
        let mut end = start;
        for (idx, ch) in text[start..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | '`' | '[' | ']' | '{' | '}') { break; }
            end = start + idx + ch.len_utf8();
        }
        let mut url = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')']).to_string();
        while url.ends_with(')') && url.matches('(').count() < url.matches(')').count() { url.pop(); }
        if url.len() > 10 && (url.starts_with("http://") || url.starts_with("https://")) { out.push(url); }
        i = end.max(start + 7);
    }
}

fn extract_hive_routes(text: &str, out: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let matched = rest.find("/app/").map(|p| (p, true)).into_iter()
            .chain(rest.find("hive://app/").map(|p| (p, false)))
            .min_by_key(|(p, _)| *p);
        let Some((off, is_slash)) = matched else { break };
        let start = i + off;
        if is_slash && start > 0 && matches!(bytes[start - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'/' | b':') {
            i = start + 5;
            continue;
        }
        let slug_start = start + if is_slash { 5 } else { 11 };
        let mut end = slug_start;
        for (idx, ch) in text[slug_start..].char_indices() {
            if !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')) { break; }
            end = slug_start + idx + ch.len_utf8();
        }
        let slug = text[slug_start..end].trim_end_matches('.');
        if !slug.is_empty() && slug.len() <= 96 { out.push(format!("/app/{slug}")); }
        i = end.max(slug_start + 1);
    }
}

fn url_title_hint(url: &str) -> String {
    if let Some(slug) = url.strip_prefix("/app/") { return format!("App: {}", hive_protocol::short(slug, 64)); }
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    hive_protocol::short(rest.trim_end_matches('/'), 72)
}

fn is_internal_hive_route(url: &str) -> bool {
    let u = url.trim();
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) { return false; }
    if let Some(slug) = u.strip_prefix("/app/") {
        return !slug.is_empty() && !slug.contains("..") && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
    }
    if let Some(rest) = u.strip_prefix("/api/tasks/") {
        if let Some(id_s) = rest.strip_suffix("/view") { return id_s.parse::<i64>().is_ok_and(|n| n > 0); }
    }
    false
}

/// `GET /api/projects/:slug/links`
pub(crate) fn handle_get_project_links(hive: &Hive, slug: &str) -> Res {
    let saved_rows = hive.db.all("select id, url, title, pinned, created_at, updated_at from project_links where lower(project_slug)=lower(?) order by pinned desc, updated_at desc, id desc", args!(slug));
    let mut saved_urls = HashSet::new();
    let mut saved = Vec::with_capacity(saved_rows.len());
    for r in saved_rows {
        let u = s(&r["url"]);
        saved_urls.insert(u.trim_end_matches('/').to_ascii_lowercase());
        saved.push(json!({ "id": r["id"], "url": u, "title": s(&r["title"]), "pinned": r["pinned"].as_i64().unwrap_or(1) != 0, "created_at": r["created_at"], "updated": r["updated_at"] }));
    }
    let (mut seen_disc, mut discovered) = (HashSet::new(), Vec::new());
    let mut push_disc = |u: String, title: String| {
        if discovered.len() >= 40 { return; }
        let norm = u.trim_end_matches('/').to_ascii_lowercase();
        if saved_urls.contains(&norm) || !seen_disc.insert(norm) { return; }
        discovered.push(json!({ "url": u, "title": if title.is_empty() { url_title_hint(&u) } else { hive_protocol::short(&title, 72) } }));
    };
    let mut raw_urls = Vec::new();
    let mut hive_routes = Vec::new();
    let mut task_views: Vec<(String, String)> = Vec::new();
    for t in hive.db.all("select id, title, coalesce(outcome,'') as outcome, coalesce(progress,'') as progress, length(trim(coalesce(view_html,''))) as vlen from tasks where lower(project)=lower(?) and status!='dropped' order by updated desc, id desc limit 80", args!(slug)) {
        let (title, out, prog) = (s(&t["title"]), s(&t["outcome"]), s(&t["progress"]));
        extract_hive_routes(&out, &mut hive_routes);
        extract_hive_routes(&prog, &mut hive_routes);
        if t["vlen"].as_i64().unwrap_or(0) > 0 {
            let tid = t["id"].as_i64().unwrap_or(0);
            if tid > 0 { task_views.push((format!("/api/tasks/{tid}/view"), title.clone())); }
        }
        extract_urls(&title, &mut raw_urls);
        extract_urls(&out, &mut raw_urls);
        extract_urls(&prog, &mut raw_urls);
    }
    for l in hive.db.all("select text from log where task_id in (select id from tasks where lower(project)=lower(?) order by updated desc limit 40) and who in ('agent','done','progress','owner','needs you','hive') order by id desc limit 200", args!(slug)) {
        let txt = s(&l["text"]);
        extract_hive_routes(&txt, &mut hive_routes);
        extract_urls(&txt, &mut raw_urls);
    }
    for u in raw_urls { push_disc(u, String::new()); }
    for r in hive_routes {
        let slug_part = r.strip_prefix("/app/").unwrap_or("");
        let app_title = hive.db.get("select title from apps where slug=?", args!(slug_part)).map(|row| s(&row["title"])).unwrap_or_default();
        push_disc(r, app_title);
    }
    for (u, title) in task_views { push_disc(u, title); }
    Res::json(&json!({ "ok": true, "slug": slug, "saved": saved, "discovered": discovered }))
}

/// `POST /api/projects/:slug/links`
pub(crate) fn handle_post_project_link(hive: &Hive, slug: &str, b: &Value) -> Res {
    let url = s(&b["url"]).trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://") || is_internal_hive_route(&url)) || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Res::err(400, "Link URL must start with http://, https://, /app/, or /api/tasks/:id/view.");
    }
    let slug_clean = slug.trim().to_ascii_lowercase();
    if slug_clean.is_empty() { return Res::err(400, "Missing project slug."); }
    let title = { let t = s(&b["title"]).trim().to_string(); if t.is_empty() { url_title_hint(&url) } else { hive_protocol::short(&t, 160) } };
    let pinned = if b["pinned"].as_bool().unwrap_or(true) { 1i64 } else { 0i64 };
    let ts = now();
    hive.db.run(
        "insert into project_links(project_slug, url, title, pinned, created_at, updated_at) values(?,?,?,?,?,?) on conflict(project_slug, url) do update set title=excluded.title, pinned=excluded.pinned, updated_at=excluded.updated_at",
        args!(slug_clean.clone(), url.clone(), title, pinned, ts, ts),
    );
    let row = hive.db.get("select id, url, title, pinned, updated_at from project_links where project_slug=? and url=?", args!(slug_clean, url)).unwrap_or(json!({}));
    hive.bump();
    Res::json(&json!({ "ok": true, "link": { "id": row["id"], "url": row["url"], "title": row["title"], "pinned": row["pinned"].as_i64().unwrap_or(1) != 0, "updated": row["updated_at"] } }))
}

/// `DELETE /api/projects/:slug/links/:id`
pub(crate) fn handle_delete_project_link(hive: &Hive, slug: &str, link_id: i64) -> Res {
    hive.db.run("delete from project_links where id=? and lower(project_slug)=lower(?)", args!(link_id, slug));
    hive.bump();
    Res::json(&json!({ "ok": true }))
}
