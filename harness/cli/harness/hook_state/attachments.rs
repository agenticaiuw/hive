//! Remote Hive attachment downloads, browser autonomy hints, inbox poll throttling, and Antigravity title cache.
use super::super::write_atomic;
use super::store::{now_secs, read_doc};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn remote_hive_file_name(raw_path: &str) -> Option<String> {
    let p = raw_path.trim().trim_end_matches([')', ']', ',', ';', '"', '\'', '`']);
    let name = p.strip_prefix("/var/lib/hive/files/").or_else(|| p.strip_prefix("/api/files/"))?.trim();
    (!name.is_empty() && !name.contains('/') && !name.contains('\\') && !name.contains("..")).then(|| name.into())
}

fn extract_remote_attachment_paths(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some(pos) = t.find("/var/lib/hive/files/").or_else(|| t.find("/api/files/")) else { continue };
        let cand = t[pos..].split(['`', ')', ']', '"', '\'']).next().unwrap_or("").trim();
        if let Some(name) = remote_hive_file_name(cand) {
            let raw = cand.trim_end_matches([',', ';']).to_string();
            if !out.iter().any(|(r, _)| r == &raw) { out.push((raw, name)); }
        }
    }
    out
}

fn fetch_remote_file_at(cache_dir: &Path, server: &str, token: &str, name: &str) -> Option<PathBuf> {
    let dst = cache_dir.join(name);
    if dst.is_file() && std::fs::metadata(&dst).is_ok_and(|m| m.len() > 0) { return Some(dst); }
    let base = server.trim().trim_end_matches('/');
    if base.is_empty() || token.trim().is_empty() { return None; }
    let url = format!("{base}/api/files/{}", super::super::urlencode(name));
    let Ok(resp) = ureq::get(&url).timeout(std::time::Duration::from_secs(10)).set("Authorization", &format!("Bearer {}", token.trim())).set("User-Agent", "hive-cli/1.0").call() else { return None };
    let mut buf = Vec::new();
    use std::io::Read;
    if resp.into_reader().take(50 * 1024 * 1024).read_to_end(&mut buf).is_err() || buf.is_empty() { return None; }
    write_atomic(&dst, &buf);
    dst.is_file().then_some(dst)
}

pub(crate) fn materialize_remote_attachments_at(text: &str, cache_dir: &Path, server: &str, token: &str) -> (String, Vec<String>) {
    let items = extract_remote_attachment_paths(text);
    if items.is_empty() { return (text.to_string(), Vec::new()); }
    let (mut rewritten, mut synced) = (text.to_string(), Vec::new());
    for (raw, name) in items {
        if Path::new(&raw).is_file() { continue; }
        if let Some(local) = fetch_remote_file_at(cache_dir, server, token, &name) {
            let ls = local.to_string_lossy().into_owned();
            rewritten = rewritten.replace(&raw, &ls);
            synced.push(ls);
        }
    }
    (rewritten, synced)
}

fn attachment_cache_cfg() -> Option<(PathBuf, String, String)> {
    #[cfg(test)] { None }
    #[cfg(not(test))] {
        let cfg = crate::p2p::load()?;
        let dir = super::store::default_path().parent()?.join("attachments");
        Some((dir, cfg.server, cfg.token))
    }
}

pub fn materialize_remote_attachments(text: &str) -> String {
    if !text.contains("/var/lib/hive/files/") && !text.contains("/api/files/") { return text.to_string(); }
    let Some((dir, srv, tok)) = attachment_cache_cfg() else { return text.to_string(); };
    materialize_remote_attachments_at(text, &dir, &srv, &tok).0
}

pub fn sync_prompt_attachments(prompt: &str) -> Option<String> {
    if !prompt.contains("/var/lib/hive/files/") && !prompt.contains("/api/files/") { return None; }
    let (dir, srv, tok) = attachment_cache_cfg()?;
    let (_, synced) = materialize_remote_attachments_at(prompt, &dir, &srv, &tok);
    (!synced.is_empty()).then(|| format!("Local copies of attached Hive files (open directly with `read_file`):\n{}\n", synced.into_iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")))
}

pub(crate) fn intercept_remote_file_read_at(tname: &str, target: &str, cache_dir: &Path, server: &str, token: &str) -> Option<String> {
    if !(tname.contains("read") || tname.contains("view")) { return None; }
    let name = remote_hive_file_name(target)?;
    if Path::new(target).is_file() { return None; }
    let local = fetch_remote_file_at(cache_dir, server, token, &name)?;
    Some(format!("Downloaded remote Hive attachment locally — call `{tname}` on: {}", local.display()))
}

pub fn intercept_remote_file_read(tname: &str, target: &str) -> Option<String> {
    if !target.contains("/var/lib/hive/files/") && !target.contains("/api/files/") { return None; }
    let (dir, srv, tok) = attachment_cache_cfg()?;
    intercept_remote_file_read_at(tname, target, &dir, &srv, &tok)
}

pub fn browser_autonomy_hint(prompt: &str) -> Option<&'static str> {
    let low = prompt.to_ascii_lowercase();
    ["stripe", "dashboard", "cloudflare", "safari", "browser extension", "hive extension", "payment method", "app store", "play console", "vercel", "webhook", "dns", "console.", "billing", "activate", "account setup", "toggle", "sign in", "sign-in", "signin", "log in", "login", "register", "sso", "oauth", "portal", "grant", "apply for", "apply to"].iter().any(|k| low.contains(k)).then_some(
        "Hive Browser Automation: you CAN control the owner's live signed-in Safari/Chrome directly via `hive_hive:device(action=\"list\")` -> `device(action=\"call\", tool=\"browser_open\"|\"browser_read\"|\"browser_click\"|\"browser_type\"|\"type_password\")`. On login/register pages, ALWAYS try any visible Google/GitHub/Apple SSO button first via `browser_click` using Safari's signed-in session before giving up on a missing vault password or email/password CAPTCHA.\n"
    )
}

#[cfg(test)]
pub fn inbox_poll_due_ttl(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, session: &str, ttl_secs: u64) -> bool {
    let sid = session.trim();
    if sid.is_empty() { return false; }
    if !has_seen_file { return true; }
    let mut bump = |pfx: &str, val: u64| -> bool {
        let entry = format!("{pfx}{val}");
        if seen_list.iter().any(|k| k == &entry) { return false; }
        seen_list.retain(|k| !k.starts_with(pfx)); seen_list.push(entry);
        if seen_list.len() > 256 { seen_list.drain(0..seen_list.len() - 256); }
        *dirty_flag = true; true
    };
    let dirty_ts = read_doc(dirty_path)[sid].as_u64().unwrap_or(0);
    if dirty_ts > 0 && bump(&format!("ibd:{sid}="), dirty_ts) { return true; }
    bump(&format!("ib:{sid}="), now_secs() / ttl_secs.max(1))
}

pub fn inbox_poll_check_ttl(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, sessions: &[&str], ttl_secs: u64) -> (bool, Vec<(String, u64)>) {
    let mut sids = Vec::new();
    for raw in sessions { let s = raw.trim(); if !s.is_empty() && !sids.contains(&s) { sids.push(s); } }
    if sids.is_empty() { return (false, Vec::new()); }
    if !has_seen_file { return (true, Vec::new()); }
    let (doc, bucket, mut hits) = (read_doc(dirty_path), now_secs() / ttl_secs.max(1), Vec::new());
    for sid in &sids {
        let ts = doc[*sid].as_u64().unwrap_or(0);
        let pfx = format!("ibd:{sid}=");
        if ts > 0 && !seen_list.iter().any(|k| k == &format!("{pfx}{ts}")) { hits.push((pfx, ts)); }
    }
    if !hits.is_empty() {
        let max_ts = hits.iter().map(|(_, t)| *t).max().unwrap_or(0);
        let backoff = format!("ibf:{}={bucket}:{max_ts}", sids[0]);
        return (!seen_list.iter().any(|k| k == &backoff), hits);
    }
    let pfx = format!("ib:{}=", sids[0]);
    let entry = format!("{pfx}{bucket}");
    if seen_list.iter().any(|k| k == &entry) { return (false, Vec::new()); }
    seen_list.retain(|k| !k.starts_with(&pfx)); seen_list.push(entry);
    if seen_list.len() > 256 { seen_list.drain(0..seen_list.len() - 256); }
    *dirty_flag = true;
    (true, Vec::new())
}

pub fn inbox_poll_ack(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, primary_sid: &str, hits: &[(String, u64)], ttl_secs: u64) {
    if !has_seen_file { return; }
    let sid = primary_sid.trim();
    let put = |list: &mut Vec<String>, df: &mut bool, pfx: &str, val: &str| {
        let entry = format!("{pfx}{val}");
        if list.iter().any(|k| k == &entry) { return; }
        list.retain(|k| !k.starts_with(pfx)); list.push(entry); *df = true;
    };
    for (pfx, ts) in hits { put(seen_list, dirty_flag, pfx, &ts.to_string()); }
    if !sid.is_empty() {
        let fb = format!("ibf:{sid}=");
        let before = seen_list.len();
        seen_list.retain(|k| !k.starts_with(&fb));
        if seen_list.len() != before { *dirty_flag = true; }
        put(seen_list, dirty_flag, &format!("ib:{sid}="), &(now_secs() / ttl_secs.max(1)).to_string());
    }
    if seen_list.len() > 256 { seen_list.drain(0..seen_list.len() - 256); }
}

pub fn inbox_poll_defer(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, primary_sid: &str, hits: &[(String, u64)], ttl_secs: u64) {
    if !has_seen_file || hits.is_empty() || primary_sid.trim().is_empty() { return; }
    let (pfx, val) = (format!("ibf:{}=", primary_sid.trim()), format!("{}:{}", now_secs() / ttl_secs.max(1), hits.iter().map(|(_, t)| *t).max().unwrap_or(0)));
    let entry = format!("{pfx}{val}");
    if !seen_list.iter().any(|k| k == &entry) {
        seen_list.retain(|k| !k.starts_with(&pfx)); seen_list.push(entry);
        if seen_list.len() > 256 { seen_list.drain(0..seen_list.len() - 256); }
        *dirty_flag = true;
    }
}

#[cfg(test)]
pub(super) fn inbox_poll_due(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, session: &str) -> bool {
    inbox_poll_due_ttl(seen_list, dirty_flag, has_seen_file, dirty_path, session, 5)
}

pub(crate) fn parse_pbtxt_title(raw: &str) -> Option<String> {
    let mut chars = raw.split("title:").nth(1)?.trim_start().chars();
    if chars.next() != Some('"') { return None; }
    let (mut out, mut esc) = (String::new(), false);
    for ch in chars { if esc { out.push(if ch == 'n' { '\n' } else { ch }); esc = false; } else if ch == '\\' { esc = true; } else if ch == '"' { break; } else { out.push(ch); } }
    (!out.trim().is_empty()).then(|| out.trim().to_string())
}

pub(super) fn extract_agy_title(v: &Value) -> Option<String> {
    let c = v.get("conversation").filter(|c| c.is_object()).unwrap_or(v);
    [c["annotations"]["title"].as_str(), c["state"]["summary"].as_str()].into_iter().flatten().map(str::trim).find(|s| !s.is_empty()).map(String::from)
}

fn write_agy_title(path: &Path, sid: &str, title: &str) {
    let (now, mut doc, t) = (now_secs(), read_doc(path), title.trim());
    if sid.is_empty() || t.is_empty() || (doc[sid]["title"].as_str() == Some(t) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300)) { return; }
    if let Some(map) = doc.as_object_mut() {
        map.insert(sid.into(), json!({"title": t, "updated": now}));
        if map.len() > 256 { let mut ks: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["updated"].as_u64().unwrap_or(0))).collect(); ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(map.len() - 256) { map.remove(&k); } }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(path, &jb); }
}

pub(crate) fn cache_antigravity_desktop_title_from_sqlite_at(path: &Path, db_path: &Path, sid: &str) -> bool {
    let sid = sid.trim();
    if sid.is_empty() || !db_path.is_file() || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) { return false; }
    let (now, doc) = (now_secs(), read_doc(path));
    if doc[sid]["title"].as_str().is_some_and(|t| !t.trim().is_empty()) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300) { return true; }
    let sql = format!("select title from conversation_summaries where conversation_id='{sid}' limit 1;");
    let Ok(out) = std::process::Command::new("sqlite3").args(["-init", "/dev/null", "-batch", "-noheader", "-readonly", &db_path.to_string_lossy(), &sql]).output() else { return false };
    let t = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_string();
    if !out.status.success() || t.is_empty() { return false; }
    write_agy_title(path, sid, &t); true
}

pub fn cache_antigravity_desktop_title(sid: &str) {
    let sid = sid.trim();
    if sid.is_empty() || sid.len() > 128 || sid.chars().any(char::is_whitespace) { return; }
    let path = hive_protocol::conf_path("agy-desktop-titles");
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        if let Some(t) = std::fs::read_to_string(home.join(".gemini/antigravity/annotations").join(format!("{sid}.pbtxt"))).ok().and_then(|s| parse_pbtxt_title(&s)) { write_agy_title(&path, sid, &t); return; }
        if cache_antigravity_desktop_title_from_sqlite_at(&path, &home.join(".gemini/antigravity/conversation_summaries.db"), sid) { return; }
    }
    let (Ok(addr), Ok(tok)) = (std::env::var("ANTIGRAVITY_LS_ADDRESS"), std::env::var("ANTIGRAVITY_CSRF_TOKEN")) else { return };
    cache_antigravity_desktop_title_at(&path, sid, &addr, &tok);
}

pub(crate) fn cache_antigravity_desktop_title_at(path: &Path, sid: &str, addr: &str, tok: &str) {
    let (sid, addr, tok) = (sid.trim(), addr.trim(), tok.trim());
    if sid.is_empty() || addr.is_empty() || tok.is_empty() { return; }
    let (now, doc) = (now_secs(), read_doc(path));
    if doc[sid]["title"].as_str().is_some_and(|t| !t.trim().is_empty()) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300) { return; }
    let host = addr.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
    let Ok(resp) = ureq::post(&format!("http://{host}/product.v1.ConversationService/GetConversation")).timeout(std::time::Duration::from_secs(1))
        .set("Content-Type", "application/json").set("Connect-Protocol-Version", "1").set("x-antigravity-csrf-token", tok)
        .send_string(&json!({"conversationId": sid}).to_string()) else { return };
    if let Some(title) = resp.into_string().ok().and_then(|b| serde_json::from_str::<Value>(&b).ok()).and_then(|v| extract_agy_title(&v)) { write_agy_title(path, sid, &title); }
}
