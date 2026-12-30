//! Core hook-state JSON persistence, session flags, caching, and approval tracking.
use super::super::write_atomic;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[cfg(not(test))]
pub fn default_path() -> PathBuf { hive_protocol::conf_path("hook-state") }

#[cfg(test)]
pub fn default_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "hive-test-hook-{}-{}.json",
        std::process::id(),
        format!("{:?}", std::thread::current().id())
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    ))
}

pub(super) fn sid_key(session: &str) -> &str {
    let s = session.trim();
    if s.is_empty() { "local" } else { s }
}

pub(crate) fn read_doc(p: &Path) -> Value {
    std::fs::read(p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub(super) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn cap_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" }
}

pub(crate) fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

pub(super) fn push_capped(arr: &mut Vec<String>, item: String, max_items: usize, max_item: usize, max_total: Option<usize>) {
    let clean = cap_chars(&item.split_whitespace().collect::<Vec<_>>().join(" "), max_item);
    if clean.is_empty() { return; }
    arr.retain(|x| !x.eq_ignore_ascii_case(&clean));
    arr.push(clean);
    if arr.len() > max_items { arr.drain(0..arr.len() - max_items); }
    if let Some(cap) = max_total {
        while arr.len() > 1 && arr.iter().map(|s| s.chars().count() + 3).sum::<usize>() > cap { arr.remove(0); }
        if let Some(only) = arr.first_mut().filter(|s| s.chars().count() + 3 > cap) { *only = cap_chars(only, cap.saturating_sub(3)); }
    }
}

pub(super) fn str_list(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

pub(crate) fn mutate(p: &Path, session: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>, u64)) {
    let mut doc = read_doc(p);
    if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
    let (sid, now) = (sid_key(session).to_string(), now_secs());
    let map = doc["sessions"].as_object_mut().unwrap();
    let entry = map.entry(sid).or_insert_with(|| json!({}));
    if !entry.is_object() { *entry = json!({}); }
    let s = entry.as_object_mut().unwrap();
    s.insert("at".into(), json!(now));
    f(s, now);
    if map.len() > 48 {
        let mut keys: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
        keys.sort_by_key(|(_, ts)| *ts);
        for (k, _) in keys.into_iter().take(map.len() - 48) { map.remove(&k); }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
}

pub(super) fn unique_sessions<'a>(sessions: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for s in sessions {
        let t = s.trim();
        if !t.is_empty() && !out.contains(&t) { out.push(t); }
    }
    out
}

pub fn set_session_folder(p: &Path, session: &str, folder: &str) {
    let f = super::super::canonical_folder(folder);
    if !session.trim().is_empty() && !f.is_empty() { mutate(p, session, |s, _| { s.insert("folder".into(), json!(f)); }); }
}

pub fn session_folder(p: &Path, session: &str) -> Option<String> {
    #[cfg(not(test))]
    if !session.trim().is_empty() { super::attachments::cache_antigravity_desktop_title(session); }
    (!session.trim().is_empty())
        .then(|| read_doc(p)["sessions"][sid_key(session)]["folder"].as_str().map(super::super::canonical_folder))
        .flatten()
        .filter(|s| !s.is_empty())
}

pub fn invalidate_cache(p: &Path, key: &str) {
    let mut doc = read_doc(p);
    if doc["cache"].as_object_mut().and_then(|m| m.remove(key)).is_some() {
        if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
    }
}

pub fn clear_stop_blocks(p: &Path, session: &str) {
    if !session.trim().is_empty() { mutate(p, session, |s, _| { s.remove("stop_blocks"); }); }
}

pub fn clear_parallel_nudge(p: &Path, session: &str) {
    if !session.trim().is_empty() {
        mutate(p, session, |s, _| {
            s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs");
        });
    }
}

pub fn cached_get(p: &Path, key: &str, ttl: u64, fetch: impl FnOnce() -> Result<Value, String>) -> Value {
    if ttl == 0 { return fetch().unwrap_or(Value::Null); }
    let (now, mut doc) = (now_secs(), read_doc(p));
    if doc["cache"][key]["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= ttl) && !doc["cache"][key]["v"].is_null() {
        return doc["cache"][key]["v"].clone();
    }
    let Ok(v) = fetch() else { return Value::Null };
    if !doc["cache"].is_object() { doc["cache"] = json!({}); }
    doc["cache"][key] = json!({"at": now, "v": v});
    if let Some(m) = doc["cache"].as_object_mut() {
        if m.len() > 32 { m.retain(|_, e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= ttl); }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
    v
}

pub fn session_state(p: &Path, session: &str) -> (Vec<String>, Vec<String>) {
    let d = read_doc(p);
    let s = &d["sessions"][sid_key(session)];
    (str_list(&s["prompts"]), str_list(&s["constraints"]))
}

pub fn record_offline(p: &Path, session: &str, prompt: &str) {
    super::prompts::record_prompt(p, session, prompt);
    mutate(p, session, |s, _| {
        let mut it = str_list(s.get("offline_open").unwrap_or(&Value::Null));
        push_capped(&mut it, prompt.trim().replace('\n', " "), 10, 220, None);
        s.insert("offline_open".into(), json!(it));
    });
}

pub fn offline_open(p: &Path, session: &str) -> String {
    str_list(&read_doc(p)["sessions"][sid_key(session)]["offline_open"])
        .into_iter().take(10).map(|s| format!("- [ ] {s}")).collect::<Vec<_>>().join("\n")
}

pub fn set_flag(p: &Path, session: &str, key: &str) { set_flag_val(p, session, key, true); }
pub fn set_flag_val(p: &Path, session: &str, key: &str, val: bool) {
    if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert(key.into(), json!(val)); }); }
}
pub fn has_flag(p: &Path, session: &str, key: &str) -> bool {
    !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)][key] == true
}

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
        let mut ks: Vec<(String, u64)> = s.iter()
            .filter(|(k, _)| k.starts_with("approval:"))
            .map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0)))
            .collect();
        if ks.len() > 16 {
            let n = ks.len() - 16;
            ks.sort_by_key(|(_, ts)| *ts);
            for (k, _) in ks.into_iter().take(n) { s.remove(&k); }
        }
    });
}

pub fn clear_pending_approval(p: &Path, session: &str, hash: &str) {
    if !hash.trim().is_empty() { mutate(p, session, |s, _| { s.remove(&approval_key(hash)); }); }
}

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

pub fn is_approval_consumed(p: &Path, session: &str, id: &str) -> bool {
    !id.trim().is_empty() && str_list(&read_doc(p)["sessions"][sid_key(session)]["consumed_approvals"]).iter().any(|x| x == id.trim())
}
