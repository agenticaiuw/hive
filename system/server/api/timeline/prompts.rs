use super::handoff::{parse_from_prefix, parse_handoff, parse_handoff_tag};
use super::parse::{
    clean_body_atts, clean_owner_text, extract_followup, extract_followup_explicit,
    extract_hash_task_ids, is_internal_req, is_internal_who, is_subagent_dispatch_text, norm,
    norm_ts, strip_ids, task_ts,
};
use super::{collect_agy_transcript, Prompt, Scope};
use crate::api::s;
use crate::hive::Hive;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) fn compute_shared_rids(sc: &Scope, prompt_count: usize) -> HashSet<i64> {
    let (mut counts, mut shared) = (HashMap::<i64, usize>::new(), HashSet::new());
    for t in &sc.all_tasks {
        let rq = t["request_id"].as_i64().unwrap_or(0);
        if rq <= 0 { continue; }
        let c = counts.entry(rq).or_insert(0);
        *c += 1;
        if *c >= 2 || (prompt_count > 1 && matches!(s(&t["mode"]).as_str(), "checklist" | "external")) { shared.insert(rq); }
    }
    shared
}
pub(super) fn rid_prompt_slot(ps: &[Prompt], shared_rids: &HashSet<i64>, rid: i64, at: i64) -> Option<usize> {
    if rid <= 0 { return None; }
    let pi = ps.iter().position(|p| p.request_id == rid)?;
    (!shared_rids.contains(&rid) || ps.get(pi + 1).is_none_or(|n| at < n.at)).then_some(pi)
}
pub(super) fn ts_slot(ps: &[Prompt], at: i64, skew: i64) -> Option<usize> {
    ps.iter().enumerate().rev().find(|(_, p)| p.at <= at).or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= at + skew)).map(|(i, _)| i)
}
pub(super) fn sub_prompt_slot(ps: &[Prompt], tid_map: &HashMap<i64, usize>, shared_rids: &HashSet<i64>, dtids: &[i64], texts: &[String], fb_tid: i64, rid: i64, at: i64) -> Option<usize> {
    dtids.iter().copied().filter(|&t| t > 0).find_map(|t| tid_map.get(&t).copied()).or_else(|| texts.iter().flat_map(|tx| extract_hash_task_ids(tx)).find_map(|t| tid_map.get(&t).copied())).or_else(|| (fb_tid > 0).then(|| tid_map.get(&fb_tid).copied()).flatten()).or_else(|| rid_prompt_slot(ps, shared_rids, rid, at)).or_else(|| ts_slot(ps, at, 2_000))
}

fn is_joined_task_titles(raw: &str, titles: &HashSet<String>) -> bool {
    let t = raw.trim();
    if titles.len() < 2 || t.is_empty() { return false; }
    for sep in ["; ", "\n", " · ", " | ", " / "] {
        if !t.contains(sep) { continue; }
        let parts: Vec<String> = t.split(sep).map(|p| norm(p.trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | ' ')))).filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 && parts.iter().all(|p| titles.contains(p)) { return true; }
    }
    false
}

fn is_multi_clause_mismatch(a: &str, b: &str) -> bool {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let parts: Vec<&str> = long.split("; ").map(str::trim).filter(|p| !p.is_empty()).collect();
    parts.len() >= 2 && parts.iter().any(|p| p.len() >= 12 && !short.contains(p))
}
fn key_matches(a: &str, b: &str) -> bool { !a.is_empty() && !b.is_empty() && (a == b || (a.len() >= 14 && b.len() >= 14 && (a.contains(b) || b.contains(a)))) }
fn is_concatenated_multi_prompt(req_at: i64, req_clean: &str, atoms: &[(i64, String)]) -> bool {
    if !req_clean.contains("; ") || atoms.len() < 2 { return false; }
    let (rn, mut matched) = (norm(req_clean), HashSet::new());
    for part in req_clean.split("; ").map(norm).filter(|p| !p.is_empty()) {
        if let Some(ai) = atoms.iter().enumerate().position(|(ai, (lat, lk))| !matched.contains(&ai) && (lat - req_at).abs() <= 600_000 && *lk != rn && key_matches(lk, &part)) {
            matched.insert(ai);
            if matched.len() >= 2 { return true; }
        }
    }
    false
}

pub(super) fn build_prompts(hive: &Hive, sc: &Scope) -> Vec<Prompt> {
    let mut ps: Vec<Prompt> = Vec::new();
    let (mut by_rid, mut by_key): (HashMap<i64, usize>, HashMap<String, Vec<usize>>) = (HashMap::new(), HashMap::new());
    let mut merge = |c: Prompt| {
        let mut hit = (c.request_id > 0).then(|| by_rid.get(&c.request_id).copied()).flatten()
            .filter(|&i| ps[i].who == c.who && (ps[i].clean_key.is_empty() || c.clean_key.is_empty() || (key_matches(&ps[i].clean_key, &c.clean_key) && !is_multi_clause_mismatch(&ps[i].clean_key, &c.clean_key))));
        if hit.is_none() && !c.clean_key.is_empty() { if let Some(idxs) = by_key.get(&c.clean_key) { hit = idxs.iter().copied().rev().find(|&i| ps[i].who == c.who && (ps[i].at - c.at).abs() <= 600_000); } }
        if hit.is_none() && c.clean_key.len() >= 24 {
            hit = ps.iter().enumerate().rev().find(|(_, p)| p.who == c.who && (p.at - c.at).abs() <= 600_000 && p.clean_key.len() >= 24 && (p.clean_key.contains(&c.clean_key) || c.clean_key.contains(&p.clean_key)) && !is_multi_clause_mismatch(&p.clean_key, &c.clean_key) && !(c.anchor_log_id > 0 && p.anchor_log_id > 0 && c.anchor_log_id != p.anchor_log_id && p.clean_key != c.clean_key)).map(|(i, _)| i);
        }
        if let Some(idx) = hit {
            let ex = &mut ps[idx];
            if c.at > 0 && (ex.at == 0 || c.at < ex.at) { ex.at = c.at; }
            if ex.anchor_log_id == 0 { ex.anchor_log_id = c.anchor_log_id; }
            if ex.anchor_task_id == 0 { ex.anchor_task_id = c.anchor_task_id; }
            if ex.request_id == 0 && c.request_id > 0 { ex.request_id = c.request_id; ex.id = format!("req:{}", c.request_id); ex.num_id = c.request_id; by_rid.insert(c.request_id, idx); }
            if ex.followup_task_id == 0 && c.followup_task_id > 0 { ex.followup_task_id = c.followup_task_id; ex.followup_task_title = c.followup_task_title; }
            let mut seen: HashSet<String> = ex.attachments.iter().filter_map(|a| a["url"].as_str().or_else(|| a["path"].as_str())).map(|u| u.rsplit('/').next().unwrap_or(u).to_ascii_lowercase()).collect();
            for a in c.attachments { let u = s(&a["url"]); if seen.insert(u.rsplit('/').next().unwrap_or(&u).to_ascii_lowercase()) { ex.attachments.push(a); } }
            if c.text.len() > ex.text.len() && !c.text.contains("Attachment:") { ex.text = c.text; ex.clean_key = norm(&ex.text); by_key.entry(ex.clean_key.clone()).or_default().push(idx); }
            return;
        }
        let mut c = c;
        if c.clean_key.is_empty() { c.clean_key = norm(&c.text); }
        let idx = ps.len();
        if c.request_id > 0 { by_rid.entry(c.request_id).or_insert(idx); }
        if !c.clean_key.is_empty() { by_key.entry(c.clean_key.clone()).or_default().push(idx); }
        ps.push(c);
    };
    let mk = |id: String, num_id: i64, at: i64, text: String, who: &'static str, sn: String, sp: String, stid: i64, fuid: i64, fut: String, atts: Vec<Value>, rid: i64, lid: i64, tid: i64| Prompt {
        id, num_id, at: norm_ts(at), clean_key: norm(&text), text, who, sender_name: sn, sender_project: sp, sender_task_id: stid,
        followup_task_id: fuid, followup_task_title: fut, attachments: atts, request_id: rid, anchor_log_id: lid, anchor_task_id: tid,
        agent_id: 0, session_key: String::new(), session_label: String::new(), derived: vec![],
    };

    let derived_titles: HashSet<String> = sc.derived.iter().map(|d| norm(&s(&d["title"]))).filter(|x| !x.is_empty()).collect();
    let derived_rids: HashSet<i64> = sc.derived.iter().filter_map(|d| d["request_id"].as_i64().filter(|&n| n > 0)).collect();
    let mut owner_atoms: Vec<(i64, String)> = Vec::new();
    let mut push_atom = |at: i64, raw: &str, tid: i64, check_joined: bool| {
        if raw.is_empty() || (tid > 0 && sc.sub_tids.contains(&tid)) || is_subagent_dispatch_text(raw) { return; }
        let cl = clean_owner_text(raw);
        if cl.is_empty() || (check_joined && is_joined_task_titles(&cl, &derived_titles)) { return; }
        let k = norm(&clean_body_atts(&extract_followup(&cl, &sc.all_tasks, tid).2, vec![]).0);
        if !k.is_empty() { owner_atoms.push((at, k)); }
    };
    for row in &sc.prompt_logs { if s(&row["who"]) == "owner" || s(&row["who"]).starts_with("owner ") { push_atom(norm_ts(row["at"].as_i64().unwrap_or(0)), s(&row["text"]).trim(), row["task_id"].as_i64().unwrap_or(0), true); } }
    for m in &sc.owner_messages { push_atom(norm_ts(m["at"].as_i64().unwrap_or(0)), s(&m["text"]).trim(), m["to_task"].as_i64().filter(|&n| n > 0).or_else(|| m["from_task"].as_i64().filter(|&n| n > 0)).unwrap_or(0), false); }
    let (mut tm, mut am) = (HashMap::new(), HashMap::new());
    for r in &sc.requests {
        if is_internal_req(r) { continue; }
        let (rid, at, raw) = (r["id"].as_i64().unwrap_or(0), norm_ts(r["at"].as_i64().unwrap_or(0)), s(&r["text"]).trim().to_string());
        if rid <= 0 || raw.is_empty() { continue; }
        let ca = serde_json::from_str::<Value>(&s(&r["ctx_attachments"])).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw).or_else(|| derived_rids.contains(&rid).then(|| parse_handoff_tag(hive, sc, &mut tm, &raw, true)).flatten()) {
            let (cb, atts) = clean_body_atts(&body, ca);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("req:{rid}"), rid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, 0, 0)); }
            continue;
        }
        let cleaned = clean_owner_text(&raw);
        if cleaned.is_empty() && ca.is_empty() { continue; }
        let (fuid, fut, nf) = extract_followup_explicit(&cleaned, &sc.all_tasks, r["follows_up_task_id"].as_i64().unwrap_or(0));
        let (cb, atts) = clean_body_atts(&nf, ca);
        if atts.is_empty() && is_concatenated_multi_prompt(at, &cb, &owner_atoms) { continue; }
        if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("req:{rid}"), rid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, 0, 0)); }
    }
    for row in &sc.prompt_logs {
        let (who, lid, at, tid, rid) = (s(&row["who"]), row["id"].as_i64().unwrap_or(0), norm_ts(row["at"].as_i64().unwrap_or(0)), row["task_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
        if is_internal_who(&who) || who == "agent" { continue; }
        if who == "owner" || who.starts_with("owner ") {
            if tid > 0 && sc.sub_tids.contains(&tid) { continue; }
            let raw = s(&row["text"]).trim().to_string();
            if raw.is_empty() { continue; }
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("log:{lid}"), lid) };
            if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw) {
                let (cb, atts) = clean_body_atts(&body, vec![]);
                if !cb.is_empty() || !atts.is_empty() { merge(mk(pid, nid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid)); }
                continue;
            }
            if is_subagent_dispatch_text(&raw) { continue; }
            let cleaned = clean_owner_text(&raw);
            if cleaned.is_empty() || (rid == 0 && is_joined_task_titles(&cleaned, &derived_titles)) { continue; }
            let (fuid, fut, nf) = extract_followup(&cleaned, &sc.all_tasks, tid);
            let (cb, atts) = clean_body_atts(&nf, vec![]);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(pid, nid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, lid, tid)); }
        } else if let Some((sn, sp, stid, body)) = parse_handoff(hive, sc, &mut tm, &mut am, row) {
            let (cb, atts) = clean_body_atts(&body, vec![]);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("log:{lid}"), lid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid)); }
        }
    }
    for m in &sc.owner_messages {
        let (mid, at, raw) = (m["id"].as_i64().unwrap_or(0), norm_ts(m["at"].as_i64().unwrap_or(0)), s(&m["text"]).trim().to_string());
        let anchor_tid = m["to_task"].as_i64().filter(|&n| n > 0).or_else(|| m["from_task"].as_i64().filter(|&n| n > 0)).unwrap_or(0);
        if mid <= 0 || raw.is_empty() || (anchor_tid > 0 && sc.sub_tids.contains(&anchor_tid)) { continue; }
        if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &mut tm, &mut am, &raw) {
            let (cb, atts) = clean_body_atts(&body, vec![]);
            if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("msg:{mid}"), mid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, 0, 0, anchor_tid)); }
            continue;
        }
        if is_subagent_dispatch_text(&raw) { continue; }
        let cleaned = clean_owner_text(&raw);
        if cleaned.is_empty() { continue; }
        let (fuid, fut, nf) = extract_followup(&cleaned, &sc.all_tasks, anchor_tid);
        let (cb, atts) = clean_body_atts(&nf, vec![]);
        if !cb.is_empty() || !atts.is_empty() { merge(mk(format!("msg:{mid}"), mid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, 0, 0, anchor_tid)); }
    }
    drop(merge);
    if !ps.iter().any(|p| p.who == "owner") {
        for (i, (_, at, txt)) in collect_agy_transcript(hive, sc, None).1.into_iter().enumerate() {
            ps.push(mk(format!("ext:{}", i + 1), (i + 1) as i64, at, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], 0, 0, 0));
        }
    }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    let (shared_rids, had_real_prompts) = (compute_shared_rids(sc, ps.len()), !ps.is_empty());
    let mut owner_by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in ps.iter().enumerate() { if p.who == "owner" && !p.clean_key.is_empty() { owner_by_key.entry(p.clean_key.clone()).or_default().push(i); } }
    for (ti, t) in sc.derived.iter().enumerate() {
        let (rid, tid, tat, rqt, mode) = (t["request_id"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0), task_ts(t), s(&t["quote"]).trim().to_string(), s(&t["mode"]));
        let cleaned_qt = if rqt == "Imported session" { String::new() } else { clean_owner_text(&rqt) };
        let (cqt, _) = clean_body_atts(&extract_followup(&cleaned_qt, &sc.all_tasks, 0).2, vec![]);
        let nq = norm(&cqt);
        let hq = (!rqt.is_empty()).then(|| norm(&strip_ids(rqt.trim().strip_prefix("[handoff:").and_then(|s| s.split_once(']').map(|(_, b)| b.trim_start_matches(|c| matches!(c, ':' | '-' | ' ')))).unwrap_or(rqt.as_str())))).unwrap_or_default();
        let best = |i: usize| (u8::from(ps[i].at > tat + 15_000), (ps[i].at - tat).abs());
        let exact_owner = (!nq.is_empty()).then(|| owner_by_key.get(&nq).and_then(|idxs| idxs.iter().copied().min_by_key(|&i| best(i)))).flatten();
        let direct_rid_quote = (rid > 0).then(|| ps.iter().position(|p| p.request_id == rid && (key_matches(&p.clean_key, &nq) || key_matches(&p.clean_key, &hq)))).flatten();
        let direct_handoff_rid = (rid > 0).then(|| ps.iter().position(|p| p.request_id == rid && p.who == "handoff")).flatten();
        let handoff_quote = (!hq.is_empty()).then(|| ps.iter().enumerate().filter(|(_, p)| p.who == "handoff" && key_matches(&p.clean_key, &hq)).min_by_key(|&(i, _)| best(i)).map(|(i, _)| i)).flatten();
        let hit = exact_owner.or(direct_rid_quote).or(direct_handoff_rid).or(handoff_quote)
            .or_else(|| (rid > 0 && !shared_rids.contains(&rid)).then(|| ps.iter().position(|p| p.request_id == rid)).flatten())
            .or_else(|| (nq.len() >= 14).then(|| ps.iter().enumerate().filter(|(_, p)| p.who == "owner" && (ps.len() <= 120 || (p.at - tat).abs() <= 86_400_000) && key_matches(&p.clean_key, &nq)).min_by_key(|&(i, _)| best(i)).map(|(i, _)| i)).flatten())
            .or_else(|| rid_prompt_slot(&ps, &shared_rids, rid, tat))
            .or_else(|| ps.iter().enumerate().rev().find(|(i, p)| p.who == "owner" && p.at <= tat && tat < ps.get(i + 1).map_or(i64::MAX, |n| n.at)).map(|(i, _)| i))
            .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.who == "owner" && p.at <= tat + 5_000).map(|(i, _)| i))
            .or_else(|| (tid > 0).then(|| ps.iter().enumerate().rev().find(|(_, p)| p.anchor_task_id == tid && p.followup_task_id != tid).map(|(i, _)| i)).flatten())
            .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= tat).map(|(i, _)| i))
            .or_else(|| ps.iter().position(|p| p.who == "owner"))
            .or_else(|| had_real_prompts.then_some(0));
        if let Some(pi) = hit {
            ps[pi].derived.push(ti);
        } else if !had_real_prompts && mode != "checklist" && !is_joined_task_titles(&cqt, &derived_titles) && !is_joined_task_titles(&rqt, &derived_titles) {
            let txt = if !cqt.is_empty() { cqt } else { let tl = s(&t["title"]).trim().to_string(); if tl.is_empty() { "Task".into() } else { tl } };
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("task:{tid}"), tid) };
            let mut p = mk(pid, nid, tat, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], rid, 0, tid);
            p.derived.push(ti);
            ps.push(p);
        }
    }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    let req_agents: HashMap<i64, String> = sc.requests.iter().filter_map(|r| {
        let (rid, ag) = (r["id"].as_i64().unwrap_or(0), s(&r["agent"]).trim().to_string());
        (rid > 0 && !ag.is_empty()).then_some((rid, ag))
    }).collect();
    let log_agents: HashMap<i64, i64> = sc.prompt_logs.iter().filter_map(|r| {
        let (lid, aid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0));
        (lid > 0 && aid > 0).then_some((lid, aid))
    }).collect();
    let fmt_session = |raw: &str| -> (String, String) {
        let t = raw.trim();
        for (pfx, lbl) in [("antigravity:", "Antigravity"), ("agy:", "Antigravity"), ("claude:", "Claude"), ("codex:", "Codex"), ("cursor:", "Cursor"), ("gemini:", "Gemini")] {
            if let Some(rest) = t.strip_prefix(pfx) {
                let short_id = rest.chars().take(8).collect::<String>();
                let key = if pfx == "agy:" { format!("antigravity:{rest}") } else { t.to_string() };
                return (key, if short_id.is_empty() { lbl.into() } else { format!("{lbl} · {short_id}") });
            }
        }
        ("hive".into(), "Hive".into())
    };
    for p in &mut ps {
        let mut aid = if p.anchor_log_id > 0 { log_agents.get(&p.anchor_log_id).copied().unwrap_or(0) } else { 0 };
        let mut raw_sess = if p.request_id > 0 { req_agents.get(&p.request_id).cloned().unwrap_or_default() } else { String::new() };
        for &ti in &p.derived {
            if let Some(t) = sc.derived.get(ti) {
                if aid == 0 { aid = t["agent_id"].as_i64().unwrap_or(0); }
                if raw_sess.is_empty() && (s(&t["agent_role"]) == "external" || s(&t["mode"]) == "external") {
                    raw_sess = s(&t["agent_name"]).trim().to_string();
                }
            }
        }
        p.agent_id = aid;
        if !raw_sess.is_empty() || !p.derived.is_empty() {
            let (sk, sl) = fmt_session(&raw_sess);
            p.session_key = sk;
            p.session_label = sl;
        }
    }
    let mut seen_ids = HashSet::new();
    for p in &mut ps {
        if !seen_ids.insert(p.id.clone()) {
            let base = p.id.clone();
            let mut next = if p.anchor_log_id > 0 { format!("{base}:log:{}", p.anchor_log_id) } else if p.anchor_task_id > 0 { format!("{base}:task:{}", p.anchor_task_id) } else { format!("{base}:2") };
            let mut n = 2usize;
            while !seen_ids.insert(next.clone()) { next = format!("{base}:{n}"); n += 1; }
            p.id = next;
        }
    }
    ps
}
