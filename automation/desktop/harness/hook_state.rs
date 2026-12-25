use super::write_atomic;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[cfg(not(test))] pub fn default_path() -> PathBuf { hive_protocol::conf_path("hook-state") }
#[cfg(test)] pub fn default_path() -> PathBuf { std::env::temp_dir().join(format!("hive-test-hook-{}-{}.json", std::process::id(), format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_alphanumeric).collect::<String>())) }
fn sid_key(session: &str) -> &str { let s = session.trim(); if s.is_empty() { "local" } else { s } }
pub(super) fn read_doc(p: &Path) -> Value { std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({})) }
fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn cap_chars(s: &str, max: usize) -> String { if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" } }
fn norm_words(s: &str) -> String { s.replace("@[Quote]", " ").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }
fn quote_matches(q: &str, p: &str) -> bool {
    let (qn, pn) = (norm_words(q), norm_words(p));
    if qn.is_empty() || pn.is_empty() { return false; }
    if qn == pn || (qn.len() >= 10 && pn.contains(&qn)) || (pn.len() >= 10 && qn.contains(&pn)) { return true; }
    let (qw, pw): (Vec<&str>, Vec<&str>) = (qn.split_whitespace().filter(|w| w.len() >= 3).collect(), pn.split_whitespace().filter(|w| w.len() >= 3).collect());
    let ml = qw.len().min(pw.len());
    ml >= 2 && { let h = qw.iter().filter(|w| pw.contains(*w)).count(); h >= 2 && h * 2 >= ml }
}
pub fn prompt_tracked_in_tasks(prompt: &str, tasks: &[Value]) -> bool { tasks.iter().any(|t| t["quote"].as_str().is_some_and(|q| quote_matches(q, prompt))) }
fn push_capped(arr: &mut Vec<String>, item: String, max_items: usize, max_item: usize, max_total: Option<usize>) {
    let clean = cap_chars(&item.split_whitespace().collect::<Vec<_>>().join(" "), max_item);
    if clean.is_empty() { return; }
    arr.retain(|x| !x.eq_ignore_ascii_case(&clean)); arr.push(clean);
    if arr.len() > max_items { arr.drain(0..arr.len() - max_items); }
    if let Some(cap) = max_total {
        while arr.len() > 1 && arr.iter().map(|s| s.chars().count() + 3).sum::<usize>() > cap { arr.remove(0); }
        if let Some(only) = arr.first_mut().filter(|s| s.chars().count() + 3 > cap) { *only = cap_chars(only, cap.saturating_sub(3)); }
    }
}
fn str_list(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
pub(super) fn mutate(p: &Path, session: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>, u64)) {
    let mut doc = read_doc(p); if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
    let (sid, now) = (sid_key(session).to_string(), now_secs());
    let map = doc["sessions"].as_object_mut().unwrap();
    let entry = map.entry(sid).or_insert_with(|| json!({})); if !entry.is_object() { *entry = json!({}); }
    let s = entry.as_object_mut().unwrap(); s.insert("at".into(), json!(now)); f(s, now);
    if map.len() > 48 {
        let mut keys: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
        keys.sort_by_key(|(_, ts)| *ts); for (k, _) in keys.into_iter().take(map.len() - 48) { map.remove(&k); }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
}
pub fn record_prompt(p: &Path, session: &str, prompt: &str) {
    let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" "); if clean.is_empty() { return; }
    mutate(p, session, |s, _| { s.remove("rule_receipt"); s.remove("waiting_bg_at"); let mut ps = str_list(s.get("prompts").unwrap_or(&Value::Null)); push_capped(&mut ps, clean, 6, 200, None); s.insert("prompts".into(), json!(ps)); });
}
pub fn prune_prompts(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert("prompts".into(), json!([])); }); } }
pub fn set_pending_prompt(p: &Path, session: &str, prompt: &str) {
    let clean = cap_chars(&prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" "), 140);
    if clean.is_empty() || session.trim().is_empty() { return; }
    mutate(p, session, |s, now| {
        s.remove("waiting_bg_at");
        let prepaid = s.get("prepaid_at").and_then(Value::as_u64).unwrap_or(0);
        let pqs = str_list(s.get("prepaid_quotes").unwrap_or(&Value::Null));
        let hit = (!pqs.is_empty() && prepaid > 0 && now.saturating_sub(prepaid) <= 600 && pqs.iter().any(|q| quote_matches(q, prompt)))
            || (pqs.is_empty() && prepaid > 0 && now.saturating_sub(prepaid) <= 20);
        if hit { s.remove("prepaid_at"); s.remove("prepaid_quotes"); s.remove("pending_prompt"); }
        else { s.insert("pending_prompt".into(), json!({"preview": clean, "at": now})); }
    });
}
pub fn pending_prompt(p: &Path, session: &str) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let doc = read_doc(p); let pp = &doc["sessions"][sid_key(session)]["pending_prompt"];
    let preview = pp["preview"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let at = pp["at"].as_u64().unwrap_or(0);
    (at == 0 || now_secs().saturating_sub(at) <= 1800).then(|| preview.into())
}
pub fn mark_task_recorded(p: &Path, session: &str, allow_prepay: bool) { mark_task_recorded_with(p, session, allow_prepay, &[]); }
pub fn mark_task_recorded_with(p: &Path, session: &str, allow_prepay: bool, quotes: &[String]) {
    if session.trim().is_empty() { return; }
    mutate(p, session, |s, now| {
        if s.remove("pending_prompt").is_some() { s.insert("last_cleared_at".into(), json!(now)); s.remove("prepaid_at"); s.remove("prepaid_quotes"); return; }
        if !allow_prepay { return; }
        let vq: Vec<String> = quotes.iter().map(|q| norm_words(q)).filter(|n| n.len() >= 10 || n.split_whitespace().filter(|w| w.len() >= 3).count() >= 2).collect();
        if !vq.is_empty() {
            let mut cur = str_list(s.get("prepaid_quotes").unwrap_or(&Value::Null));
            for q in vq { push_capped(&mut cur, q, 8, 200, None); }
            s.insert("prepaid_quotes".into(), json!(cur)); s.insert("prepaid_at".into(), json!(now));
        } else if s.get("last_cleared_at").and_then(Value::as_u64).is_none_or(|c| c == 0 || now.saturating_sub(c) > 30) {
            s.remove("prepaid_quotes"); s.insert("prepaid_at".into(), json!(now));
        }
    });
}
pub fn set_session_folder(p: &Path, session: &str, folder: &str) { let f = super::canonical_folder(folder); if !session.trim().is_empty() && !f.is_empty() { mutate(p, session, |s, _| { s.insert("folder".into(), json!(f)); }); } }
pub fn session_folder(p: &Path, session: &str) -> Option<String> {
    #[cfg(not(test))]
    if !session.trim().is_empty() { cache_antigravity_desktop_title(session); }
    (!session.trim().is_empty()).then(|| read_doc(p)["sessions"][sid_key(session)]["folder"].as_str().map(super::canonical_folder)).flatten().filter(|s| !s.is_empty())
}
pub fn mark_waiting_bg(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, now| { s.insert("waiting_bg_at".into(), json!(now)); }); } }
pub fn is_waiting_bg(p: &Path, session: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)]["waiting_bg_at"].as_u64().is_some_and(|t| t > 0 && now_secs().saturating_sub(t) <= 600) }
pub fn record_touched(p: &Path, session: &str, files: &[(String, isize)]) {
    if session.trim().is_empty() { return; }
    let ps: Vec<String> = files.iter().map(|(f, _)| super::canonical_folder(f)).filter(|s| !s.is_empty()).collect();
    if !ps.is_empty() { mutate(p, session, |s, _| { let mut cur = str_list(s.get("touched").unwrap_or(&Value::Null)); for f in ps { if !cur.contains(&f) { cur.push(f); } } if cur.len() > 128 { cur.drain(0..cur.len() - 128); } s.insert("touched".into(), json!(cur)); }); }
}
pub fn touched_files(p: &Path, session: &str) -> Vec<String> { if session.trim().is_empty() { vec![] } else { str_list(&read_doc(p)["sessions"][sid_key(session)]["touched"]) } }
pub fn cached_get(p: &Path, key: &str, ttl: u64, fetch: impl FnOnce() -> Result<Value, String>) -> Value {
    if ttl == 0 { return fetch().unwrap_or(Value::Null); }
    let (now, mut doc) = (now_secs(), read_doc(p));
    if doc["cache"][key]["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= ttl) && !doc["cache"][key]["v"].is_null() { return doc["cache"][key]["v"].clone(); }
    let Ok(v) = fetch() else { return Value::Null };
    if !doc["cache"].is_object() { doc["cache"] = json!({}); }
    doc["cache"][key] = json!({"at": now, "v": v});
    if let Some(m) = doc["cache"].as_object_mut() { if m.len() > 32 { m.retain(|_, e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= ttl); } }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
    v
}
pub fn session_state(p: &Path, session: &str) -> (Vec<String>, Vec<String>) { let d = read_doc(p); let s = &d["sessions"][sid_key(session)]; (str_list(&s["prompts"]), str_list(&s["constraints"])) }
pub fn session_base_head(p: &Path, folder: &str, session: &str) -> String {
    if folder.is_empty() || !Path::new(folder).is_dir() { return String::new(); }
    let (doc, key) = (read_doc(p), format!("bh:{}", super::canonical_folder(folder)));
    if let Some(h) = doc["sessions"][sid_key(session)][&key].as_str().map(str::trim).filter(|s| !s.is_empty()) { return h.into(); }
    if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) { return String::new(); }
    let Ok(o) = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output() else { return String::new() };
    if !o.status.success() { return String::new(); }
    let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if !head.is_empty() { let h = head.clone(); mutate(p, session, |s, _| { s.insert(key, json!(h)); }); }
    head
}
pub fn advance_base_head_if_clean(p: &Path, folder: &str, session: &str) {
    if folder.is_empty() || session.trim().is_empty() || !Path::new(folder).is_dir() { return; }
    if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) || hive_protocol::rules::git_merge_in_progress(folder) { return; }
    let Ok(st) = std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output() else { return };
    if !st.status.success() || !String::from_utf8_lossy(&st.stdout).trim().is_empty() { return; }
    let Ok(o) = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output() else { return };
    if !o.status.success() { return; }
    let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if head.is_empty() { return; }
    let key = format!("bh:{}", super::canonical_folder(folder));
    let cur = read_doc(p)["sessions"][sid_key(session)][&key].as_str().map(str::trim).unwrap_or("").to_string();
    if cur != head {
        mutate(p, session, |s, _| {
            s.insert(key, json!(head));
            s.remove("touched");
        });
    }
}
pub fn check_growth(folder: &str, session: &str) -> Result<(), String> {
    let path = default_path(); let touched = touched_files(&path, session);
    if touched.is_empty() { return Ok(()); }
    if let Some(reason) = hive_protocol::rules::bloat_report_scoped(folder, &session_base_head(&path, folder, session), &[], &touched) { return Err(reason); }
    for (key, base) in read_doc(&path)["sessions"][sid_key(session)].as_object().into_iter().flatten() {
        if let (Some(dir), Some(head)) = (key.strip_prefix("bh:"), base.as_str()) { if dir != folder { if let Some(reason) = hive_protocol::rules::bloat_report_scoped(dir, head, &[], &touched) { return Err(reason); } } }
    }
    Ok(())
}
pub fn record_offline(p: &Path, session: &str, prompt: &str) { record_prompt(p, session, prompt); mutate(p, session, |s, _| { let mut it = str_list(s.get("offline_open").unwrap_or(&Value::Null)); push_capped(&mut it, prompt.trim().replace('\n', " "), 10, 220, None); s.insert("offline_open".into(), json!(it)); }); }
pub fn offline_open(p: &Path, session: &str) -> String { str_list(&read_doc(p)["sessions"][sid_key(session)]["offline_open"]).into_iter().take(10).map(|s| format!("- [ ] {s}")).collect::<Vec<_>>().join("\n") }
pub fn set_flag(p: &Path, session: &str, key: &str) { set_flag_val(p, session, key, true); }
pub fn set_flag_val(p: &Path, session: &str, key: &str, val: bool) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert(key.into(), json!(val)); }); } }
pub fn has_flag(p: &Path, session: &str, key: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)][key] == true }

fn approval_key(h: &str) -> String { format!("approval:{}", h.trim()) }
pub fn pending_approval(p: &Path, session: &str, hash: &str) -> Option<String> {
    if hash.trim().is_empty() { return None; }
    let e = &read_doc(p)["sessions"][sid_key(session)][&approval_key(hash)];
    let (id, at) = (e["id"].as_str().map(str::trim).filter(|s| !s.is_empty())?, e["at"].as_u64().unwrap_or(0));
    (at == 0 || now_secs().saturating_sub(at) <= 900).then(|| id.into())
}
pub fn set_pending_approval(p: &Path, session: &str, hash: &str, id: &str) {
    if hash.trim().is_empty() || id.trim().is_empty() { return; }
    mutate(p, session, |s, now| {
        s.insert(approval_key(hash), json!({"id": id.trim(), "at": now}));
        let mut ks: Vec<(String, u64)> = s.iter().filter(|(k, _)| k.starts_with("approval:")).map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
        if ks.len() > 16 { let n = ks.len() - 16; ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(n) { s.remove(&k); } }
    });
}
pub fn clear_pending_approval(p: &Path, session: &str, hash: &str) { if !hash.trim().is_empty() { mutate(p, session, |s, _| { s.remove(&approval_key(hash)); }); } }
pub fn mark_approval_consumed(p: &Path, session: &str, hash: &str, id: &str) {
    let id = id.trim();
    mutate(p, session, |s, _| {
        if !hash.trim().is_empty() { s.remove(&approval_key(hash)); }
        if !id.is_empty() {
            let mut c = str_list(s.get("consumed_approvals").unwrap_or(&Value::Null));
            if !c.iter().any(|x| x == id) { c.push(id.into()); }
            if c.len() > 32 { c.drain(0..c.len() - 32); }
            s.insert("consumed_approvals".into(), json!(c));
        }
    });
}
pub fn is_approval_consumed(p: &Path, session: &str, id: &str) -> bool { !id.trim().is_empty() && str_list(&read_doc(p)["sessions"][sid_key(session)]["consumed_approvals"]).iter().any(|x| x == id.trim()) }

fn extract_agy_title(v: &Value) -> Option<String> {
    let c = v.get("conversation").filter(|c| c.is_object()).unwrap_or(v);
    [c["annotations"]["title"].as_str(), c["state"]["summary"].as_str()].into_iter().flatten().map(str::trim).find(|s| !s.is_empty()).map(String::from)
}
pub fn cache_antigravity_desktop_title(sid: &str) {
    let sid = sid.trim();
    if sid.is_empty() || sid.len() > 128 || sid.chars().any(char::is_whitespace) { return; }
    let (Ok(addr), Ok(tok)) = (std::env::var("ANTIGRAVITY_LS_ADDRESS"), std::env::var("ANTIGRAVITY_CSRF_TOKEN")) else { return };
    cache_antigravity_desktop_title_at(&hive_protocol::conf_path("agy-desktop-titles"), sid, &addr, &tok);
}
pub(crate) fn cache_antigravity_desktop_title_at(path: &Path, sid: &str, addr: &str, tok: &str) {
    let (sid, addr, tok) = (sid.trim(), addr.trim(), tok.trim());
    if sid.is_empty() || addr.is_empty() || tok.is_empty() { return; }
    let (now, mut doc) = (now_secs(), read_doc(path));
    if doc[sid]["title"].as_str().is_some_and(|t| !t.trim().is_empty()) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300) { return; }
    let host = addr.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
    let Ok(resp) = ureq::post(&format!("http://{host}/product.v1.ConversationService/GetConversation")).timeout(std::time::Duration::from_secs(1))
        .set("Content-Type", "application/json").set("Connect-Protocol-Version", "1").set("x-antigravity-csrf-token", tok)
        .send_string(&json!({"conversationId": sid}).to_string()) else { return };
    let Some(title) = resp.into_string().ok().and_then(|b| serde_json::from_str::<Value>(&b).ok()).and_then(|v| extract_agy_title(&v)) else { return };
    if let Some(map) = doc.as_object_mut() {
        map.insert(sid.into(), json!({"title": title, "updated": now}));
        if map.len() > 256 {
            let mut ks: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["updated"].as_u64().unwrap_or(0))).collect();
            ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(map.len() - 256) { map.remove(&k); }
        }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(path, &jb); }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
    #[test]
    fn agy_desktop_title_cache_fetches_and_respects_ttl() {
        assert_eq!(extract_agy_title(&json!({"annotations":{"title":"Custom"},"state":{"summary":"Auto"}})).as_deref(), Some("Custom"));
        assert_eq!(extract_agy_title(&json!({"annotations":{"title":" "},"state":{"summary":"Auto Summary"}})).as_deref(), Some("Auto Summary"));
        assert_eq!(extract_agy_title(&json!({"conversation":{"state":{"summary":"Wrapped"}}})).as_deref(), Some("Wrapped"));
        assert_eq!(extract_agy_title(&json!({})), None);
        cache_antigravity_desktop_title("");
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, hits) = (l.local_addr().unwrap().to_string(), Arc::new(AtomicUsize::new(0)));
        let hb = Arc::clone(&hits);
        let srv = std::thread::spawn(move || for i in 0..2 {
            let Ok((mut s, _)) = l.accept() else { break };
            let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let (mut req, mut buf) = (String::new(), [0u8; 4096]);
            while !req.contains('}') {
                match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])) }
            }
            assert!(req.starts_with("POST /product.v1.ConversationService/GetConversation ") && req.to_ascii_lowercase().contains("connect-protocol-version: 1") && req.to_ascii_lowercase().contains("x-antigravity-csrf-token: tok-123") && req.contains("\"conversationId\":\"conv-ttl\""));
            hb.fetch_add(1, Ordering::SeqCst);
            let body = if i == 0 { r#"{"annotations":{"title":""},"state":{"summary":"Review And Merge PRs"}}"# } else { r#"{"annotations":{"title":"Renamed"},"state":{"summary":"Old"}}"# };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        });
        let p = std::env::temp_dir().join(format!("hive-agy-titles-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Review And Merge PRs"), 1));
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        write_atomic(&p, &serde_json::to_vec(&json!({"conv-ttl":{"title":"Stale","updated":now_secs().saturating_sub(400)}})).unwrap());
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Renamed"), 2));
        let _ = srv.join(); let _ = std::fs::remove_file(&p);
    }
}
