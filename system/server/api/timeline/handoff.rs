use super::parse::{hash_id, is_chatter, is_internal_who, strip_ids};
use super::Scope;
use crate::api::s;
use crate::{args, hive::{project_lead, Hive}};
use hive_protocol::short;
use serde_json::Value;
use std::collections::HashMap;

fn resolve_sender(hive: &Hive, sc: &Scope, t_memo: &mut HashMap<i64, Option<(String, String, String, String)>>, stid: i64, fb: &str) -> (String, String, i64) {
    if stid > 0 {
        let row = t_memo.entry(stid).or_insert_with(|| {
            sc.all_tasks.iter().chain(sc.child_subs.iter()).find(|t| t["id"].as_i64() == Some(stid)).map(|st| (s(&st["project"]), s(&st["title"]), s(&st["agent_role"]), s(&st["agent_name"])))
                .or_else(|| hive.db.get("select coalesce(t.project,'') as p, coalesce(t.title,'') as t, coalesce(a.role,'') as r, coalesce(a.name,'') as an from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(stid)).map(|st| (s(&st["p"]), s(&st["t"]), s(&st["r"]), s(&st["an"]))))
        }).clone();
        if let Some((rp, rt, rr, ran)) = row {
            let sp = { let l = rp.trim().to_ascii_lowercase(); if sc.proj_titles.contains_key(&l) { l } else { project_lead::canonical_project_slug(hive, &rp) } };
            let ct = strip_ids(&rt);
            let is_s = rr == "subagent" || (!sp.is_empty() && sp.eq_ignore_ascii_case(&sc.project));
            let pl = sc.proj_titles.get(&sp.to_ascii_lowercase()).filter(|t| !t.trim().is_empty()).cloned().unwrap_or_else(|| sp.clone());
            let nm = if is_s && !ct.is_empty() { short(&ct, 70) } else if !sp.is_empty() { format!("{pl} Lead") } else if !ct.is_empty() { short(&ct, 70) } else { short(&strip_ids(&ran), 60) };
            return (if nm.is_empty() { short(&strip_ids(fb), 70) } else { nm }, if is_s { String::new() } else { sp }, stid);
        }
    }
    let f = short(&strip_ids(fb), 70); (if f.is_empty() { "Lead Agent".into() } else { f }, String::new(), stid)
}

pub(super) fn parse_handoff_tag(hive: &Hive, sc: &Scope, tm: &mut HashMap<i64, Option<(String, String, String, String)>>, raw: &str, allow_fact: bool) -> Option<(String, String, i64, String)> {
    let (trimmed, end) = (raw.trim(), raw.trim().find(']')?);
    let inner = trimmed.to_ascii_lowercase().strip_prefix("[handoff:").map(|_| trimmed["[handoff:".len()..end].trim())?;
    let kind = inner.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if kind.is_empty() || (kind == "fact" && !allow_fact) { return None; }
    let after_from = inner[inner.to_ascii_lowercase().find(" from ")? + 6..].trim();
    let role_s = ["subagent ", "worker ", "agent "].iter().find_map(|p| after_from.to_ascii_lowercase().strip_prefix(p).map(|r| after_from[after_from.len() - r.len()..].trim())).unwrap_or(after_from);
    let pn = role_s.find('(').and_then(|l| role_s[l + 1..].rfind(')').map(|r| role_s[l + 1..l + 1 + r].trim())).unwrap_or("");
    let body = trimmed[end + 1..].trim_start_matches(|c| matches!(c, ':' | '-' | ' ')).trim().to_string();
    if body.is_empty() || (!allow_fact && is_chatter(&body.to_ascii_lowercase())) { return None; }
    let (sn, sp, tid) = resolve_sender(hive, sc, tm, hash_id(role_s).unwrap_or(0), pn);
    Some((sn, sp, tid, body))
}

pub(super) fn parse_from_prefix(hive: &Hive, sc: &Scope, tm: &mut HashMap<i64, Option<(String, String, String, String)>>, am: &mut HashMap<String, Option<(i64, String, String)>>, raw: &str) -> Option<(String, String, i64, String)> {
    let mut trimmed = raw.trim();
    loop {
        if let Some(r) = trimmed.strip_prefix("[agent]").or_else(|| trimmed.strip_prefix("[Agent]")).or_else(|| trimmed.strip_prefix("[owner]")).or_else(|| trimmed.strip_prefix("[handoff]")).or_else(|| trimmed.strip_prefix("[Handoff]")) { trimmed = r.trim_start(); continue; }
        break;
    }
    if let Some(h) = parse_handoff_tag(hive, sc, tm, trimmed, false) { return Some(h); }
    let mut lookup_ag = |name: &str| am.entry(name.to_string()).or_insert_with(|| hive.db.get("select t.id, coalesce(t.project,'') as p, coalesce(t.title,'') as title from agents a join tasks t on t.agent_id=a.id where a.name=? or a.thread=? order by t.id desc limit 1", args!(name.to_string(), name.trim_start_matches("antigravity:").to_string())).map(|r| (r["id"].as_i64().unwrap_or(0), s(&r["p"]), s(&r["title"])))).clone();
    if let Some(after_ext) = trimmed.strip_prefix("External agent ") {
        let low = after_ext.to_ascii_lowercase();
        if let Some(idx) = low.find("sends on the owner's behalf:") {
            let sender_raw = after_ext[..idx].trim();
            let mut body = after_ext[idx + "sends on the owner's behalf:".len()..].trim().to_string();
            if let Some(rest) = body.strip_prefix("Message Hive task #").or_else(|| body.strip_prefix("message hive task #")) { if let Some((_, after_colon)) = rest.split_once(':') { body = after_colon.trim().to_string(); } }
            if !body.is_empty() && !is_chatter(&body.to_ascii_lowercase()) {
                if !sender_raw.is_empty() { if let Some((rtid, rp, rtitle)) = lookup_ag(sender_raw) { let (sn, sp, tid) = resolve_sender(hive, sc, tm, rtid, &rtitle); return Some((sn, if !sp.is_empty() { sp } else { project_lead::canonical_project_slug(hive, &rp) }, tid, strip_ids(&body))); } }
                let fallback = if sender_raw.is_empty() { "External Agent".into() } else if sender_raw.starts_with("antigravity:") { "Hive Session".into() } else { short(&strip_ids(sender_raw), 60) };
                return Some((fallback, String::new(), 0, strip_ids(&body)));
            }
            return None;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Message Hive task #").or_else(|| trimmed.strip_prefix("message hive task #")) {
        if let Some((_, after_colon)) = rest.split_once(':') { let body = after_colon.trim().to_string(); return (!body.is_empty() && !is_chatter(&body.to_ascii_lowercase())).then(|| ("External Agent".into(), String::new(), 0, strip_ids(&body))); }
    }
    let (who, body) = trimmed.strip_prefix("[from ")?.split_once("]:")?;
    let (w, b) = (who.trim(), strip_ids(body.trim()));
    if w.is_empty() || is_internal_who(w) || is_chatter(&b.to_ascii_lowercase()) { return None; }
    if let Some((rtid, rp, rtitle)) = lookup_ag(w) {
        let (sn, sp, tid) = resolve_sender(hive, sc, tm, rtid, &rtitle);
        return Some((sn, if !sp.is_empty() { sp } else { project_lead::canonical_project_slug(hive, &rp) }, tid, b));
    }
    Some((if w.starts_with("antigravity:") { "Hive Session".into() } else { short(&strip_ids(w), 60) }, String::new(), 0, b))
}

fn is_subagent_lifecycle_notice(rest: &str) -> bool {
    let low = rest.trim().to_ascii_lowercase();
    low.starts_with("finished") || low.starts_with("paused (") || low.starts_with("paused —") || low.starts_with("paused -") || low.starts_with("is waiting for owner input:")
}

pub(super) fn parse_handoff(hive: &Hive, sc: &Scope, tm: &mut HashMap<i64, Option<(String, String, String, String)>>, am: &mut HashMap<String, Option<(i64, String, String)>>, row: &Value) -> Option<(String, String, i64, String)> {
    let (who_raw, raw, low) = (s(&row["who"]), s(&row["text"]).trim().to_string(), s(&row["text"]).trim().to_ascii_lowercase());
    if raw.is_empty() || is_internal_who(&who_raw) || is_chatter(&low) { return None; }
    if let Some(h) = parse_from_prefix(hive, sc, tm, am, &raw) { return Some(h); }
    let who = who_raw.trim().to_ascii_lowercase();
    if who.starts_with("worker #") { let (sn, sp, tid) = resolve_sender(hive, sc, tm, hash_id(who.trim_start_matches("worker ")).unwrap_or(0), ""); return Some((sn, sp, tid, raw)); }
    if who == "handoff" || low.starts_with("[handoff]") || low.starts_with("from worker #") {
        let bt = raw.strip_prefix("[handoff]").or_else(|| raw.strip_prefix("[Handoff]")).unwrap_or(&raw).trim();
        if is_chatter(&bt.to_ascii_lowercase()) || (bt.starts_with('#') && bt.contains(" -> #")) { return None; }
        if let Some(a) = bt.strip_prefix("Subagent #").or_else(|| bt.strip_prefix("subagent #")) {
            let ids: String = a.chars().take_while(char::is_ascii_digit).collect();
            let (stid, mut rest, mut pn) = (ids.parse::<i64>().unwrap_or(0), a[ids.len()..].trim_start(), String::new());
            if rest.starts_with('(') {
                let (mut d, mut ei) = (0i32, None);
                for (i, ch) in rest.char_indices() { if ch == '(' { d += 1; } else if ch == ')' { d -= 1; if d == 0 { ei = Some(i); break; } } }
                if let Some(e) = ei { pn = rest[1..e].trim().into(); rest = rest[e + 1..].trim_start(); }
            }
            if is_subagent_lifecycle_notice(rest) { return None; }
            let (sn, sp, tid) = resolve_sender(hive, sc, tm, stid, &pn);
            let cb = rest.trim_start_matches(|c| matches!(c, ':' | '-' | ' ')).to_string();
            return Some((sn, sp, tid, if cb.is_empty() { bt.into() } else { cb }));
        }
        let stid = bt.split("worker #").nth(1).and_then(|x| x.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok()).unwrap_or(0);
        let (sn, sp, tid) = resolve_sender(hive, sc, tm, stid, "");
        return Some((sn, sp, tid, bt.into()));
    }
    None
}
