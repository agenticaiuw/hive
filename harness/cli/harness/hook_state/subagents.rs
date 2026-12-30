//! Active subagent lifecycle tracking, task binding persistence, and heartbeat payloads.
use super::store::{cap_chars, mutate, now_secs, read_doc, sid_key};
use serde_json::{json, Value};
use std::path::Path;

const SUBAGENT_TTL: u64 = 3600;

pub(super) fn prune_subs(m: &mut serde_json::Map<String, Value>, now: u64) {
    m.retain(|_, v| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL));
    if m.len() > 32 {
        let mut ks: Vec<(String, u64)> = m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect();
        ks.sort_by_key(|(_, ts)| *ts);
        for (k, _) in ks.into_iter().take(m.len() - 32) { m.remove(&k); }
    }
}

fn subs_mut(s: &mut serde_json::Map<String, Value>, now: u64) -> &mut serde_json::Map<String, Value> {
    let e = s.entry("active_subagents").or_insert_with(|| json!({}));
    if !e.is_object() { *e = json!({}); }
    let m = e.as_object_mut().unwrap();
    prune_subs(m, now);
    m
}

pub fn track_subagent_start(p: &Path, session: &str, id: &str) {
    if !session.trim().is_empty() {
        let k = id.trim();
        mutate(p, session, |s, now| {
            s.remove("stop_blocks"); s.remove("paused_needs");
            if k.is_empty() { s.insert("waiting_bg_at".into(), json!(now)); } else { subs_mut(s, now).insert(k.into(), json!(now)); }
        });
    }
}

pub fn track_subagent_rekey(p: &Path, session: &str, old_id: &str, new_id: &str) {
    let (ok, nk) = (old_id.trim(), new_id.trim());
    if session.trim().is_empty() || nk.is_empty() { return; }
    mutate(p, session, |s, now| {
        let m = subs_mut(s, now);
        let ts = (!ok.is_empty()).then(|| m.remove(ok).and_then(|v| v.as_u64())).flatten().unwrap_or(now);
        m.insert(nk.into(), json!(ts));
        if let Some(pr) = (!ok.is_empty()).then(|| s.get("subagent_tasks").and_then(|v| v.get(ok)).cloned()).flatten().filter(|v| v["tid"].as_i64().unwrap_or(0) > 0) {
            if let Some(tm) = s.entry("subagent_tasks").or_insert_with(|| json!({})).as_object_mut() {
                tm.insert(nk.into(), json!({"tid": pr["tid"], "name": pr["name"].as_str().unwrap_or(""), "at": now, "hb_at": pr["hb_at"].as_u64().unwrap_or(0), "owned": pr["owned"].as_bool().unwrap_or(true)}));
            }
        }
    });
}

pub fn remember_subagent_task(p: &Path, session: &str, ids: &[&str], tid: i64, name: &str) { remember_subagent_task_mode(p, session, ids, tid, name, true); }
pub fn remember_subagent_task_mode(p: &Path, session: &str, ids: &[&str], tid: i64, name: &str, owned: bool) {
    let (ks, nm): (Vec<String>, String) = (ids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(String::from).collect(), name.trim().into());
    if !session.trim().is_empty() && tid > 0 && !ks.is_empty() {
        mutate(p, session, |s, now| {
            let Some(m) = s.entry("subagent_tasks").or_insert_with(|| json!({})).as_object_mut() else { return };
            m.retain(|_, v| v["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= 86_400));
            for k in ks {
                let prev = m.get(&k);
                let (pn, ph) = (prev.and_then(|v| v["name"].as_str()).unwrap_or("").to_string(), prev.and_then(|v| v["hb_at"].as_u64()).unwrap_or(0));
                let eff_owned = if prev.and_then(|v| v["tid"].as_i64()) == Some(tid) { prev.and_then(|v| v["owned"].as_bool()).unwrap_or(owned) || owned } else { owned };
                m.insert(k, json!({"tid": tid, "name": if !nm.is_empty() { nm.as_str() } else { pn.as_str() }, "at": now, "hb_at": ph, "owned": eff_owned}));
            }
            if m.len() > 64 { let mut all: Vec<_> = m.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect(); all.sort_by_key(|(_, ts)| *ts); for (k, _) in all.into_iter().take(m.len() - 64) { m.remove(&k); } }
        });
    }
}
fn find_subagent_task(p: &Path, session: &str, ids: &[&str], owned_only: bool) -> Option<(i64, String)> {
    let m = (!session.trim().is_empty()).then(|| read_doc(p))?["sessions"][sid_key(session)]["subagent_tasks"].as_object()?.clone();
    ids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).find_map(|k| m.get(k).filter(|v| !owned_only || v["owned"].as_bool().unwrap_or(true)).and_then(|v| v["tid"].as_i64().filter(|&n| n > 0).map(|tid| (tid, v["name"].as_str().unwrap_or("").into()))))
}
pub fn subagent_task(p: &Path, session: &str, ids: &[&str]) -> Option<(i64, String)> { find_subagent_task(p, session, ids, false) }
pub fn owned_subagent_task(p: &Path, session: &str, ids: &[&str]) -> Option<(i64, String)> { find_subagent_task(p, session, ids, true) }
pub fn active_subagent_ids(p: &Path, session: &str) -> Vec<String> {
    let now = now_secs();
    if session.trim().is_empty() { Vec::new() } else { read_doc(p)["sessions"][sid_key(session)]["active_subagents"].as_object().into_iter().flatten().filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL)).map(|(k, _)| k.clone()).collect() }
}

pub fn resolve_subagent_task(p: &Path, session: &str, payload: &Value, tasks: &[Value]) -> Option<(i64, String)> {
    let (id, cid, nm) = (payload["id"].as_str().unwrap_or("").trim(), payload["call_id"].as_str().unwrap_or("").trim(), payload["name"].as_str().unwrap_or("").trim());
    super::super::subagent_owner::bind_subagent_task(p, session, &[id, cid], nm, &format!("{}\n{}", payload["prompt"].as_str().unwrap_or(""), payload["summary"].as_str().unwrap_or("")), tasks)
}

pub fn resolve_subagent_owner_task(p: &Path, parent_hint: &str, sub_id: &str) -> Option<(String, i64, String)> {
    let (sid, doc) = (sub_id.trim(), read_doc(p));
    let owner = (!sid.is_empty() && !parent_hint.trim().is_empty() && doc["sessions"][sid_key(parent_hint)]["subagent_tasks"].get(sid).is_some())
        .then(|| sid_key(parent_hint).to_string())
        .or_else(|| (!sid.is_empty()).then(|| doc["sessions"].as_object()?.iter().find_map(|(k, v)| v["subagent_tasks"].get(sid).and_then(|e| e["tid"].as_i64().filter(|&n| n > 0)).map(|_| k.clone()))).flatten())?;
    let e = doc["sessions"][&owner]["subagent_tasks"].get(sid)?;
    Some((owner, e["tid"].as_i64().filter(|&n| n > 0)?, e["name"].as_str().unwrap_or("").to_string()))
}

pub fn subagent_heartbeat_payload(p: &Path, parent_hint: &str, sub_id: &str, tname: &str, target: &str, cmd: &str, interval_secs: u64) -> Option<(i64, Value)> {
    touch_subagent_active(p, parent_hint, sub_id);
    let (sid, now) = (sub_id.trim(), now_secs());
    let (owner, tid, nm) = resolve_subagent_owner_task(p, parent_hint, sid)?;
    let hb = read_doc(p)["sessions"][&owner]["subagent_tasks"][sid]["hb_at"].as_u64().unwrap_or(0);
    if hb > 0 && now.saturating_sub(hb) < interval_secs { return None; }
    mutate(p, &owner, |s, ts| {
        subs_mut(s, ts).insert(sid.into(), json!(ts));
        if let Some(m) = s.get_mut("subagent_tasks").and_then(Value::as_object_mut).and_then(|m| m.get_mut(sid)).and_then(Value::as_object_mut) {
            m.insert("hb_at".into(), json!(ts)); m.insert("at".into(), json!(ts));
        }
    });
    let base = tname.rsplit("__").next().unwrap_or(tname).trim();
    let sum = cap_chars(&if !cmd.trim().is_empty() { format!("Running: {}", cmd.trim().lines().next().unwrap_or("")) } else if !target.trim().is_empty() { format!("{} {}", if base.contains("edit") || base.contains("write") || base.contains("replace") { "Editing" } else { "Reading" }, target.trim().rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/")) } else if !base.is_empty() { format!("Running {base}") } else { "Working…".into() }, 120);
    Some((tid, json!({"id": sid, "name": nm, "status": "working", "heartbeat": true, "summary": sum})))
}

pub fn sync_subagents_list(p: &Path, session: &str, resp: &[&Value]) -> (Vec<String>, Vec<String>) {
    if session.trim().is_empty() { return (Vec::new(), Vec::new()); }
    let mut raw = String::new();
    for v in resp {
        if let Some(s) = v.as_str() { raw = s.into(); break; }
        if let Some(s) = v["output"].as_str().or(v["text"].as_str()).or(v["content"].as_str()) { raw = s.into(); break; }
    }
    let (Some(si), Some(ei)) = (raw.find('['), raw.rfind(']')) else { return (Vec::new(), Vec::new()) };
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(&raw[si..=ei]) else { return (Vec::new(), Vec::new()) };
    let (mut live, mut idle) = (Vec::<String>::new(), Vec::<String>::new());
    for item in arr {
        let Some(cid) = item["conversationId"].as_str().or(item["conversation_id"].as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != session) else { continue };
        match item["state"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
            "running" | "waiting_for_dependents" | "working" | "waiting" | "pending" => live.push(cid.into()),
            "idle" | "done" | "completed" | "error" | "failed" | "stopped" => idle.push(cid.into()),
            _ => {}
        }
    }
    if live.is_empty() && idle.is_empty() { return (live, idle); }
    mutate(p, session, |s, now| {
        if !s.get("active_subagents").is_some_and(Value::is_object) { s.insert("active_subagents".into(), json!({})); }
        let empty = s.get_mut("active_subagents").and_then(Value::as_object_mut).is_none_or(|m| {
            prune_subs(m, now);
            for id in &idle { m.remove(id); }
            for id in &live { m.insert(id.clone(), json!(now)); }
            m.is_empty()
        });
        if !live.is_empty() { s.remove("stop_blocks"); } else if empty { s.remove("active_subagents"); }
    });
    (live, idle)
}

pub fn clear_active_subagents(p: &Path, session: &str) {
    if session.trim().is_empty() { return; }
    mutate(p, session, |s, _| { s.remove("active_subagents"); s.remove("waiting_bg_at"); s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); });
}

pub fn touch_subagent_active(p: &Path, parent: &str, sub_id: &str) {
    let (par, sid) = (parent.trim(), sub_id.trim());
    if par.is_empty() || sid.is_empty() || par == sid { return; }
    if read_doc(p)["sessions"][sid_key(par)]["active_subagents"].get(sid).and_then(Value::as_u64).is_some_and(|t| now_secs().saturating_sub(t) >= 60) {
        mutate(p, par, |s, now| { subs_mut(s, now).insert(sid.into(), json!(now)); });
    }
}

pub fn track_subagent_end(p: &Path, session: &str, id: &str) {
    if session.trim().is_empty() { return; }
    let key = id.trim();
    mutate(p, session, |s, now| {
        let empty = s.get_mut("active_subagents").and_then(Value::as_object_mut).is_none_or(|m| {
            prune_subs(m, now);
            if !key.is_empty() && m.remove(key).is_none() {
                if let Some(ph) = m.iter().filter(|(k, _)| k.starts_with("call_") || k.starts_with("toolu_") || k.starts_with("sub-")).min_by_key(|(_, v)| v.as_u64().unwrap_or(0)).map(|(k, _)| k.clone()) {
                    m.remove(&ph);
                }
            }
            m.is_empty()
        });
        if empty { s.remove("active_subagents"); s.remove("waiting_bg_at"); s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); }
    });
}

pub fn active_pinned_task_ids(p: &Path, session: &str) -> std::collections::HashSet<i64> {
    let (now, doc) = (now_secs(), read_doc(p));
    let s = &doc["sessions"][sid_key(session)];
    let (Some(act), Some(tm)) = ((!session.trim().is_empty()).then(|| s["active_subagents"].as_object()).flatten(), s["subagent_tasks"].as_object()) else { return Default::default(); };
    act.iter().filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL))
        .filter_map(|(k, _)| tm.get(k).and_then(|e| e["tid"].as_i64()).filter(|&n| n > 0)).collect()
}

pub fn active_subagent_count(p: &Path, session: &str) -> usize {
    let now = now_secs();
    if session.trim().is_empty() { 0 } else {
        read_doc(p)["sessions"][sid_key(session)]["active_subagents"].as_object().into_iter().flatten()
            .filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL)).count()
    }
}

pub fn mark_waiting_bg(p: &Path, session: &str) {
    if !session.trim().is_empty() { mutate(p, session, |s, now| { s.insert("waiting_bg_at".into(), json!(now)); s.remove("stop_blocks"); }); }
}

pub(super) fn has_waiting_bg_timer(p: &Path, session: &str) -> bool {
    !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)]["waiting_bg_at"].as_u64().is_some_and(|t| t > 0 && now_secs().saturating_sub(t) <= SUBAGENT_TTL)
}
