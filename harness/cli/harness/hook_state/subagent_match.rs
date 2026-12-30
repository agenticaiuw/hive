//! Token-based task matching, reply sync targeting, and uncovered working-task warnings.
use super::prompts::quote_matches;
use super::store::cap_chars;
use super::subagents::active_pinned_task_ids;
use serde_json::Value;
use std::path::Path;

pub(crate) fn match_tokens(text: &str) -> std::collections::HashSet<String> {
    let stop = |w: &str| matches!(w, "the"|"and"|"for"|"with"|"from"|"that"|"this"|"into"|"your"|"have"|"will"|"are"|"was"|"were"|"been"|"not"|"all"|"but"|"can"|"our"|"his"|"her"|"its"|"out"|"now"|"new"|"one"|"two"|"use"|"using"|"via"|"per"|"after"|"before"|"when"|"where"|"what"|"why"|"how"|"make"|"run"|"get"|"set"|"add"|"check"|"fix"|"open"|"read"|"list"|"true"|"false"|"null"|"none"|"action"|"args"|"tool"|"task"|"tasks"|"session"|"agent"|"subagent"|"working"|"done"|"status"|"error"|"output"|"input"|"text"|"json"|"data"|"file"|"files"|"path"|"code"|"work"|"engineer"|"helper"|"worker"|"please"|"should"|"must"|"only"|"also"|"just"|"then"|"than"|"over"|"onto"|"about");
    let tld = |s: &str| matches!(s, "com"|"org"|"net"|"io"|"dev"|"app"|"ai"|"co"|"edu"|"gov"|"me"|"gg"|"xyz"|"site"|"cloud");
    let mut out = std::collections::HashSet::new();
    let push = |out: &mut std::collections::HashSet<String>, raw: &str| {
        let low = raw.to_ascii_lowercase();
        if low.chars().count() < 2 || stop(&low) { return; }
        out.insert(low.clone());
        if low.len() >= 4 && low.ends_with('s') && !low.ends_with("ss") && !low.ends_with("us") && !low.ends_with("is") {
            let st = &low[..low.len() - 1];
            if st.len() >= 2 && !stop(st) { out.insert(st.into()); }
        }
    };
    let push_id = |out: &mut std::collections::HashSet<String>, piece: &str| {
        push(out, piece);
        let (ch, mut st): (Vec<char>, _) = (piece.chars().collect(), 0);
        for i in 1..ch.len() {
            if (ch[i-1].is_ascii_lowercase() && ch[i].is_ascii_uppercase()) || (ch[i-1].is_ascii_uppercase() && ch[i].is_ascii_uppercase() && ch.get(i+1).is_some_and(|c| c.is_ascii_lowercase())) {
                push(out, &ch[st..i].iter().collect::<String>()); st = i;
            }
        }
        if st > 0 { push(out, &ch[st..].iter().collect::<String>()); }
    };
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<'|'>'|'('|')'|'['|']'|'{'|'}'|'"'|'\''|','|';')) {
        let span = raw.trim_matches(|c: char| matches!(c, '.'|':'|'!'|'?'|'`'));
        if span.is_empty() { continue; }
        let rest = span.strip_prefix("https://").or_else(|| span.strip_prefix("http://")).unwrap_or(span);
        let (is_url, (hp, pp)) = (rest.len() != span.len(), if rest.len() != span.len() { rest.split_once('/').unwrap_or((rest, "")) } else { (span, "") });
        let host = hp.split(['?','#',':']).next().unwrap_or(hp).to_ascii_lowercase();
        let ls: Vec<&str> = host.split('.').collect();
        if (is_url || (!span.contains('/') && ls.len() >= 3)) && ls.len() >= 2 && ls.last().is_some_and(|t| tld(t)) && ls.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
            out.insert(host.clone());
            for p in ls[0].split('-').chain(pp.split(|c: char| !c.is_alphanumeric())) { if !p.is_empty() { push_id(&mut out, p); } }
        } else {
            for p in span.split(|c: char| !c.is_alphanumeric()) { push_id(&mut out, p); }
        }
    }
    out
}

pub fn best_matching_task_id(tasks: &[Value], primary: &str, secondary: &str) -> Option<i64> {
    let valid: Vec<i64> = tasks.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
    let find_ref = |txt: &str| {
        let (bs, mut f, mut i) = (txt.as_bytes(), Vec::new(), 0);
        while i < bs.len() {
            if bs[i] == b'#' && (i == 0 || !bs[i-1].is_ascii_alphanumeric()) {
                let mut e = i + 1; while e < bs.len() && bs[e].is_ascii_digit() { e += 1; }
                if let Ok(id) = txt[i+1..e].parse::<i64>() { if valid.contains(&id) && !f.contains(&id) { f.push(id); } }
                i = e;
            } else { i += 1; }
        }
        (f.len() == 1).then(|| f[0])
    };
    if valid.len() < 2 { return None; }
    if let Some(id) = find_ref(primary).or_else(|| find_ref(secondary)) { return Some(id); }
    let (p_toks, mut df) = (match_tokens(primary), std::collections::HashMap::<String, usize>::new());
    let s_toks: std::collections::HashSet<String> = match_tokens(secondary).into_iter().filter(|t| !p_toks.contains(t)).collect();
    let docs: Vec<_> = tasks.iter().filter_map(|t| {
        let id = t["id"].as_i64().filter(|&n| n > 0)?;
        let tt = match_tokens(t["title"].as_str().unwrap_or(""));
        let qt: std::collections::HashSet<String> = match_tokens(t["quote"].as_str().unwrap_or("")).into_iter().filter(|w| !tt.contains(w)).collect();
        for w in tt.iter().chain(qt.iter()) { *df.entry(w.clone()).or_insert(0) += 1; }
        Some((id, tt, qt))
    }).collect();
    let n = docs.len();
    if (p_toks.is_empty() && s_toks.is_empty()) || n < 2 { return None; }
    docs.iter().filter_map(|(id, tt, qt)| {
        let mut sc = 0usize;
        for (toks, qw) in [(&p_toks, 2usize), (&s_toks, 1usize)] {
            for w in toks {
                let tw = if tt.contains(w) { 2 } else if qt.contains(w) { 1 } else { 0 };
                let d = df.get(w).copied().unwrap_or(n);
                if tw > 0 && d < n { sc += qw * tw * ((n * 100) / d + w.len().min(12) * 5); }
            }
        }
        (sc > 0).then_some((sc, *id))
    }).max_by_key(|(sc, _)| *sc).map(|(_, id)| id)
}

pub fn select_reply_sync_target(open: &[Value], reply: &str) -> Option<(i64, bool)> {
    let tid = if open.len() == 1 { open[0]["id"].as_i64().filter(|&n| n > 0)? } else if open.len() > 1 { best_matching_task_id(open, "", reply)? } else { return None };
    let target = open.iter().find(|t| t["id"].as_i64() == Some(tid));
    let has = |k: &str| target.and_then(|t| t[k].as_str()).is_some_and(|s| !s.trim().is_empty());
    Some((tid, open.len() != 1 || has("outcome") || has("progress")))
}

pub fn uncovered_working_warning(p: &Path, session: &str, tasks: &[Value], prompt: &str) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let pinned = active_pinned_task_ids(p, session);
    let uncovered: Vec<String> = tasks.iter()
        .filter(|t| t["status"].as_str() == Some("working") && t["assignee"].as_str() != Some("owner") && t["blocked_by"].as_array().is_none_or(|b| b.is_empty()))
        .filter(|t| !t["quote"].as_str().is_some_and(|q| quote_matches(q, prompt)))
        .filter_map(|t| {
            let id = t["id"].as_i64().filter(|&n| n > 0 && !pinned.contains(&n))?;
            let title = cap_chars(&t["title"].as_str().unwrap_or("").trim().replace('\n', " "), 70);
            Some(if title.is_empty() { format!("#{id}") } else { format!("#{id} {title}") })
        })
        .take(4).collect();
    (!uncovered.is_empty()).then(|| format!("Existing `working` task(s) with no active subagent ({}): do NOT abandon them when switching to this new prompt — spawn parallel subagents for independent tracks or pause/finish them via `end_tasks`.", uncovered.join(", ")))
}
