use crate::api::s;
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn norm_ts(ts: i64) -> i64 { if ts > 1_000_000_000 && ts < 100_000_000_000 { ts * 1000 } else { ts } }
pub(super) fn parse_prompt_id(raw: &str) -> (Option<&str>, i64) {
    let t = raw.trim().strip_prefix("syn:").unwrap_or(raw.trim());
    if let Some((k, rest)) = t.rsplit_once(':') {
        return (match k { "req" | "log" | "task" | "msg" | "ext" => Some(k), "t" => Some("task"), _ => None }, rest.parse::<i64>().unwrap_or(0));
    }
    (None, t.parse::<i64>().unwrap_or(0))
}
pub(super) fn task_ts(t: &Value) -> i64 { norm_ts(t["at"].as_i64().filter(|&v| v > 0).unwrap_or_else(|| t["updated"].as_i64().unwrap_or(0))) }
pub(super) fn is_sub(t: &Value) -> bool { t["parent_task_id"].as_i64().unwrap_or(0) > 0 || !s(&t["handoff_from"]).trim().is_empty() || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent" }
pub(super) fn norm(raw: &str) -> String { raw.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase() }
pub(super) fn fold_key(raw: &str) -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }
pub(super) fn hash_id(txt: &str) -> Option<i64> { txt.trim_start().strip_prefix('#')?.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok().filter(|&n| n > 0) }
pub(super) fn sql_quote(val: &str) -> String { format!("'{}'", val.replace('\'', "''")) }
pub(super) fn strip_ascii_prefix<'a>(raw: &'a str, pfx: &str) -> Option<&'a str> {
    raw.get(..pfx.len()).is_some_and(|p| p.eq_ignore_ascii_case(pfx)).then(|| &raw[pfx.len()..])
}
pub(super) fn find_ascii_ci(hay: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    if n.is_empty() { return Some(0); }
    hay.as_bytes().windows(n.len()).position(|w| w.eq_ignore_ascii_case(n)).filter(|&pos| hay.is_char_boundary(pos))
}
pub(super) fn join_i64(set: &HashSet<i64>) -> String { set.iter().filter(|&&n| n > 0).map(i64::to_string).collect::<Vec<_>>().join(",") }
pub(super) fn extract_hash_task_ids(raw: &str) -> Vec<i64> { raw.match_indices('#').filter(|&(i, _)| i == 0 || (!raw.as_bytes()[i - 1].is_ascii_alphanumeric() && !matches!(raw.as_bytes()[i - 1], b'/' | b'&'))).filter_map(|(i, _)| hash_id(&raw[i..])).collect() }
pub(super) fn parse_i64_list(val: &Value) -> Vec<i64> {
    match val {
        Value::Number(n) => n.as_i64().filter(|&v| v > 0).into_iter().collect(),
        Value::Array(a) => a.iter().filter_map(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|&n| n > 0).collect(),
        Value::String(st) => serde_json::from_str::<Value>(st.trim()).ok().filter(|v| !v.is_string()).map_or_else(|| st.split(|c: char| !c.is_ascii_digit()).filter_map(|t| t.parse::<i64>().ok()).filter(|&n| n > 0).collect(), |v| parse_i64_list(&v)),
        _ => vec![],
    }
}

pub(super) fn strip_ids(raw: &str) -> String {
    let (b, mut out, mut i) = (raw.as_bytes(), String::with_capacity(raw.len()), 0);
    while i < b.len() {
        if b[i] == b'(' && i + 2 < b.len() && b[i + 1] == b'#' { let mut j = i + 2; while j < b.len() && (b[j].is_ascii_digit() || matches!(b[j], b',' | b' ' | b'#' | b'/')) { j += 1; } if j < b.len() && b[j] == b')' { i = j + 1; continue; } }
        if b[i] == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) { i += 1; while i < b.len() && b[i].is_ascii_digit() { i += 1; } continue; }
        let ch = raw[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c| matches!(c, ' ' | '-' | ':' | '(' | ')')).into()
}

fn is_img(p: &str) -> bool { let c = p.split('?').next().unwrap_or(p).split('#').next().unwrap_or(p).to_ascii_lowercase(); [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".svg"].iter().any(|e| c.ends_with(e)) }
fn is_hive_id_leaf(rest: &str) -> bool {
    let leaf = rest.trim_start_matches('/');
    let d = leaf.bytes().take_while(u8::is_ascii_digit).count();
    !leaf.is_empty() && !leaf.contains(['/', '\\']) && d > 0 && leaf.as_bytes().get(d) == Some(&b'-') && leaf.len() > d + 1
}

pub(super) fn normalize_trace_path(raw: &str, project_dir: Option<&std::path::Path>) -> String {
    let p = raw.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\''));
    if p.is_empty() || p.starts_with("/api/files/") || p.starts_with("http://") || p.starts_with("https://") { return p.into(); }
    if let Some(r) = p.strip_prefix("api/files/").map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) { return format!("/api/files/{r}"); }
    let np = p.replace('\\', "/");
    if let Some(r) = np.strip_prefix("/var/lib/hive/files/").or_else(|| np.strip_prefix("var/lib/hive/files/")).or_else(|| np.strip_prefix(".config/hive/attachments/")).or_else(|| np.split_once("/.config/hive/attachments/").map(|(_, r)| r)).map(|s| s.trim_start_matches('/')).filter(|s| !s.is_empty()) {
        return format!("/api/files/{r}");
    }
    let rel = np.strip_prefix("./").unwrap_or(&np);
    if let Some(r) = rel.strip_prefix("attachments/").or_else(|| rel.strip_prefix("files/")).filter(|r| is_hive_id_leaf(r) && !project_dir.is_some_and(|d| d.join(rel).is_file())) {
        return format!("/api/files/{}", r.trim_start_matches('/'));
    }
    p.into()
}

fn file_url(raw: &str) -> String { normalize_trace_path(raw, None) }

pub(super) fn normalize_trace_step_paths(obj: &mut Value, project_dir: Option<&std::path::Path>) {
    let mut api_leaf: Option<(String, String)> = None;
    for k in ["path", "file", "file_path"] {
        if let Some(raw) = obj.get(k).and_then(Value::as_str).map(str::to_string).filter(|r| !r.trim().is_empty()) {
            let np = normalize_trace_path(&raw, project_dir);
            if np != raw {
                if api_leaf.is_none() { if let Some(l) = np.strip_prefix("/api/files/") { api_leaf = Some((raw.trim().into(), l.into())); } }
                obj[k] = json!(np);
            }
        }
    }
    if let Some(arr) = obj.get_mut("changes").and_then(Value::as_array_mut) {
        for ch in arr.iter_mut() { for k in ["path", "file"] { if let Some(raw) = ch.get(k).and_then(Value::as_str).map(str::to_string).filter(|r| !r.trim().is_empty()) { let np = normalize_trace_path(&raw, project_dir); if np != raw { ch[k] = json!(np); } } } }
    }
    if !["path", "file", "file_path"].iter().any(|k| !s(&obj[*k]).trim().is_empty()) {
        let probe = { let l = s(&obj["label"]); if !l.trim().is_empty() { l } else { let tx = s(&obj["text"]); if tx.trim_start().starts_with('{') { String::new() } else { tx } } };
        if let Some((v, r)) = probe.trim().lines().next().unwrap_or("").trim().split_once(char::is_whitespace) {
            if matches!(v.to_ascii_lowercase().as_str(), "read" | "edit" | "write" | "patch" | "create" | "update" | "open" | "view" | "modified" | "edited" | "wrote") {
                let np = normalize_trace_path(r.trim(), project_dir);
                if let Some(l) = np.strip_prefix("/api/files/") { obj["path"] = json!(np); api_leaf = Some((r.trim().into(), l.into())); }
            }
        }
    }
    if let Some((raw_orig, leaf)) = api_leaf {
        if let Some(lbl) = obj.get("label").and_then(Value::as_str).map(str::to_string) {
            let (fa, ff) = (format!("attachments/{leaf}"), format!("files/{leaf}"));
            let pfx = [raw_orig.as_str(), fa.as_str(), ff.as_str()].into_iter().find_map(|sf| lbl.strip_suffix(sf)).filter(|p| !p.is_empty() && p.ends_with(char::is_whitespace)).map(str::to_string);
            if let Some(pfx) = pfx { obj["label"] = json!(format!("{pfx}{leaf}")); }
        }
    }
}

fn push_att(atts: &mut Vec<Value>, seen: &mut HashSet<String>, raw_p: &str, hint: &str) {
    let p = raw_p.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\'')); if p.is_empty() { return; }
    let u = file_url(p); let leaf = u.rsplit('/').next().unwrap_or(&u).split('?').next().unwrap_or(&u);
    if !seen.insert(leaf.to_ascii_lowercase()) { return; }
    let nm = if !hint.trim().is_empty() { hint.trim() } else { leaf };
    atts.push(json!({"name": nm, "path": u, "url": u, "is_image": is_img(&u) || is_img(nm)}));
}

pub(super) fn clean_owner_text(raw: &str) -> String {
    let mut t = raw.replace("\r\n", "\n").trim().to_string();
    if t.is_empty() { return String::new(); }
    let low0 = t.to_ascii_lowercase();
    if low0.starts_with("<cross-session-message") || low0.starts_with("<task-notification") || low0.starts_with("<local-command-") || low0.starts_with("<command-name>") { return String::new(); }
    loop {
        let low = t.to_ascii_lowercase();
        let Some(st) = low.find("<system-reminder>") else { break };
        if let Some(en) = low[st..].find("</system-reminder>") { t.replace_range(st..st + en + "</system-reminder>".len(), ""); } else { t.truncate(st); break; }
    }
    t = t.trim().to_string();
    loop {
        let low = t.to_ascii_lowercase();
        let Some(st) = low.find("<pasted_content") else { break };
        let Some(gt) = t[st..].find('>') else { break };
        t.replace_range(st..st + gt + 1, "");
    }
    if t.to_ascii_lowercase().contains("</pasted_content>") {
        let (mut out, mut rest) = (String::with_capacity(t.len()), t.as_str());
        while let Some(idx) = find_ascii_ci(rest, "</pasted_content>") { out.push_str(&rest[..idx]); rest = &rest[idx + "</pasted_content>".len()..]; }
        out.push_str(rest);
        t = out.trim().to_string();
    }
    if t.starts_with("<!-- reply ") {
        let mut lines = t.lines().peekable();
        lines.next();
        while let Some(l) = lines.peek() { let tr = l.trim(); if tr.is_empty() || tr.starts_with('>') { lines.next(); } else { break; } }
        t = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    }
    if t.starts_with("External agent ") && t.to_ascii_lowercase().contains("sends on the owner's behalf:") { return String::new(); }
    if t.contains("[System Vitals") { t = t.lines().filter(|l| !l.trim_start().starts_with("[System Vitals")).collect::<Vec<_>>().join("\n").trim().to_string(); }
    if t.is_empty() { return String::new(); }
    let low = t.to_ascii_lowercase();
    let trimmed_rec = low.trim_start_matches(|c: char| matches!(c, '*' | '[' | '_' | ' ' | '\t'));
    if trimmed_rec.starts_with("urgent recovery") || trimmed_rec.starts_with("recovery (") || is_chatter(&low)
        || ["hook check from the mac:", "watchdog:", "run a harness retrospective", "owner approved approval ", "owner already approved approval ", "owner ignored approval ", "approved approval ", "approved & running apr-", "ignored approval ", "rejected approval "].iter().any(|p| low.starts_with(p))
    { return String::new(); }
    t
}

pub(super) fn is_subagent_dispatch_text(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    low.starts_with("you own task #") || low.starts_with("you own **stage ") || low.starts_with("you are a hive specialist subagent")
        || low.starts_with("implement and verify task #") || low.starts_with("own and complete task #")
        || (low.starts_with("you are the ") && (low.contains(" specialist for ") || low.contains(" engineer owning task #")))
}

fn parse_owner_about_task_prefix(line: &str) -> Option<(i64, &str)> {
    let t = line.trim_start();
    let rest = strip_ascii_prefix(t, "message from owner about task #")
        .or_else(|| strip_ascii_prefix(t, "from owner about task #"))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 { return None; }
    let tid = rest[..digits].parse::<i64>().ok().filter(|&n| n > 0)?;
    let after = rest[digits..].trim_start().strip_prefix(':')?;
    Some((tid, after.trim_start()))
}

fn parse_inline_followup(raw: &str) -> Option<(String, String)> {
    let rest = strip_ascii_prefix(raw, "> follow up on ").or_else(|| strip_ascii_prefix(raw, "follow up on "))?.trim_start();
    let (open, close) = match rest.chars().next()? {
        '“' => ('“', '”'),
        '"' => ('"', '"'),
        _ => {
            let title = rest.trim().trim_matches(|c| matches!(c, '"' | '“' | '”' | '\'' | ' '));
            return (!title.is_empty()).then(|| (title.to_string(), String::new()));
        }
    };
    let inner = &rest[open.len_utf8()..];
    let Some((title, tail)) = inner.split_once(close) else {
        let title = inner.trim().trim_matches(|c| matches!(c, '"' | '“' | '”' | '\'' | ' '));
        return (!title.is_empty()).then(|| (title.to_string(), String::new()));
    };
    let title = title.trim();
    (!title.is_empty()).then(|| (title.to_string(), tail.trim().to_string()))
}

fn task_followup_title(all_tasks: &[Value], tid: i64) -> Option<String> {
    (tid > 0).then(|| all_tasks.iter().find(|t| t["id"].as_i64() == Some(tid) && !is_sub(t)).map(|t| strip_ids(&s(&t["title"]))).filter(|x| !x.is_empty())).flatten()
}

pub(super) fn extract_followup(raw: &str, all_tasks: &[Value], anchor_tid: i64) -> (i64, String, String) {
    extract_followup_inner(raw, all_tasks, anchor_tid, false)
}

pub(super) fn extract_followup_explicit(raw: &str, all_tasks: &[Value], anchor_tid: i64) -> (i64, String, String) {
    extract_followup_inner(raw, all_tasks, anchor_tid, true)
}

fn extract_followup_inner(raw: &str, all_tasks: &[Value], anchor_tid: i64, explicit_anchor: bool) -> (i64, String, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return (0, String::new(), String::new()); }
    let work = if trimmed.starts_with("[URGENT LIVE OWNER MESSAGE") {
        trimmed.split_once('\n').map_or(trimmed, |(_, r)| r.trim_start())
    } else {
        trimmed
    };
    let about_tids: HashSet<i64> = work.lines().filter_map(|l| parse_owner_about_task_prefix(l).map(|(id, _)| id)).collect();
    if about_tids.len() >= 2 {
        return (0, String::new(), trimmed.into());
    }
    let (mut msg_tid, mut fu, mut kept) = (0i64, String::new(), Vec::new());
    for l in work.lines() {
        let mut t = l.trim();
        if let Some((id, after)) = parse_owner_about_task_prefix(t) {
            if msg_tid == 0 { msg_tid = id; }
            t = after;
            if t.is_empty() { continue; }
            if fu.is_empty() {
                if let Some((ft, tail)) = parse_inline_followup(t) {
                    fu = ft;
                    if !tail.is_empty() { kept.push(tail); }
                    continue;
                }
            }
            kept.push(t.to_string());
            continue;
        }
        if fu.is_empty() {
            if let Some((ft, tail)) = parse_inline_followup(t) {
                fu = ft;
                if !tail.is_empty() { kept.push(tail); }
                continue;
            }
        }
        kept.push(l.to_string());
    }
    let body = kept.join("\n").trim().to_string();
    if fu.is_empty() {
        if msg_tid > 0 {
            let eff_body = if body.is_empty() { trimmed.into() } else { body };
            if let Some(ttl) = task_followup_title(all_tasks, msg_tid) {
                return (msg_tid, ttl.clone(), if body_is_empty(&eff_body, trimmed) { format!("Follow up on {ttl}") } else { eff_body });
            }
            return (0, String::new(), eff_body);
        }
        if anchor_tid > 0 {
            if let Some(t) = all_tasks.iter().find(|t| t["id"].as_i64() == Some(anchor_tid) && !is_sub(t)) {
                let ttl = strip_ids(&s(&t["title"]));
                if !ttl.is_empty() {
                    let is_clar = body.to_ascii_lowercase().starts_with("clarification selected:");
                    let is_plain_ck_reply = s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" && norm(&body) != norm(&s(&t["quote"]));
                    if is_clar || explicit_anchor || is_plain_ck_reply {
                        return (anchor_tid, ttl, body);
                    }
                }
            }
        }
        return (0, String::new(), body);
    }
    let nf = norm(&strip_ids(&fu));
    let match_title = |skip_sub: bool| all_tasks.iter().rev().find(|t| (!skip_sub || !is_sub(t)) && { let tt = norm(&strip_ids(&s(&t["title"]))); !tt.is_empty() && (tt == nf || (nf.len() >= 14 && (tt.contains(&nf) || nf.contains(&tt)))) }).and_then(|t| t["id"].as_i64());
    let mut tid = match_title(true).or_else(|| match_title(false)).unwrap_or(0);
    if tid == 0 {
        tid = if msg_tid > 0 && task_followup_title(all_tasks, msg_tid).is_some() { msg_tid } else if anchor_tid > 0 { anchor_tid } else { 0 };
    }
    let ttl = task_followup_title(all_tasks, tid)
        .or_else(|| all_tasks.iter().find(|t| t["id"].as_i64() == Some(tid)).map(|t| strip_ids(&s(&t["title"]))).filter(|x| !x.is_empty()))
        .unwrap_or_else(|| strip_ids(&fu));
    (tid, ttl.clone(), if body.is_empty() { format!("Follow up on {ttl}") } else { body })
}

fn body_is_empty(eff: &str, trimmed: &str) -> bool {
    eff.is_empty() || (eff == trimmed && parse_owner_about_task_prefix(trimmed).is_some_and(|(_, r)| r.is_empty()))
}

pub(super) fn clean_body_atts(raw: &str, existing: Vec<Value>) -> (String, Vec<Value>) {
    let (mut atts, mut seen, mut lines, mut tags) = (Vec::new(), HashSet::new(), Vec::new(), Vec::new());
    for el in existing {
        if let Some(p) = el.as_str() { push_att(&mut atts, &mut seen, p, ""); }
        else if let Some(m) = el.as_object() { push_att(&mut atts, &mut seen, m.get("url").or_else(|| m.get("path")).and_then(Value::as_str).unwrap_or(""), m.get("name").or_else(|| m.get("title")).and_then(Value::as_str).unwrap_or("")); }
    }
    for l in raw.replace("\r\n", "\n").lines() {
        let t = l.trim();
        if let Some(r) = t.strip_prefix("Attachment:").or_else(|| t.strip_prefix("attachment:")) { push_att(&mut atts, &mut seen, r, ""); continue; }
        if t.starts_with("[Image ") && t.ends_with(']') { tags.push(lines.len()); lines.push(t.to_string()); continue; }
        let mut sl = l.to_string();
        while let Some(st) = sl.find("![") {
            let after = &sl[st + 2..]; let Some(mid) = after.find("](") else { break }; let rest = &after[mid + 2..]; let Some(end) = rest.find(')') else { break };
            let url = rest[..end].trim();
            if url.starts_with("/api/files/") || url.contains("/var/lib/hive/files/") || is_img(url) { push_att(&mut atts, &mut seen, url, &after[..mid]); sl.replace_range(st..st + 2 + mid + 2 + end + 1, ""); } else { break; }
        }
        let tr = sl.trim_end(); if !tr.is_empty() || !lines.last().is_some_and(String::is_empty) { lines.push(tr.to_string()); }
    }
    if !atts.is_empty() && !tags.is_empty() { let ds: HashSet<usize> = tags.into_iter().collect(); lines = lines.into_iter().enumerate().filter(|(i, _)| !ds.contains(i)).map(|(_, l)| l).collect(); }
    let mut paras: Vec<String> = Vec::new();
    for c in lines.join("\n").split("\n\n").map(str::trim).filter(|c| !c.is_empty()) { if !paras.last().is_some_and(|p| norm(p) == norm(c)) { paras.push(c.into()); } }
    (paras.join("\n\n").trim().into(), atts)
}

pub(super) fn is_internal_req(r: &Value) -> bool {
    let n = s(&r["node"]).trim().to_ascii_lowercase();
    if n.starts_with("monitor:") || n.starts_with("vitals") || n.starts_with("worker:") || n.starts_with("scheduler")
        || matches!(n.as_str(), "monitor" | "system" | "manager" | "cron" | "scheduler" | "scheduler_notice" | "continuous" | "life_os")
    { return true; }
    if r["parent_task_id"].as_i64().unwrap_or(0) > 0 || r["monitor_task"].as_i64().unwrap_or(0) > 0 || r["backing_task_id"].as_i64().unwrap_or(0) > 0
        || !s(&r["handoff_from"]).trim().is_empty() || r["is_internal"].as_i64().unwrap_or(0) != 0
        || matches!(s(&r["ctx_kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal")
    { return true; }
    n == "direct" && is_subagent_dispatch_text(&s(&r["text"]))
}

pub(super) fn is_internal_who(who: &str) -> bool {
    let w = who.trim().to_ascii_lowercase();
    w == "orchestrator" || w == "scheduler" || w.starts_with("scheduler") || matches!(w.as_str(), "hive" | "hive-dependency" | "vitals" | "system")
}

pub(super) fn is_chatter(low: &str) -> bool {
    if low.trim_start().starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(low) {
            if v["internal"] == true || matches!(s(&v["kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal") { return true; }
        }
    }
    ["routed to lead agent", "from hive ", "from hive-dependency", "from orchestrator", "from scheduler", "scheduler_notice", "ambient manager advisory:", "dropped prerequisite ", "session went idle with unfinished actionable tasks", "[handoff] dropped prerequisite ", "[scheduler]", "[wave progress]"].iter().any(|p| low.starts_with(p))
        || (low.contains("dropped prerequisite") && low.contains("automatically cleared"))
        || (low.contains("was automatically cleared from") && low.contains("reconcile autonomously"))
        || low.contains("[fact hop ")
        || low.contains("[handoff:fact ")
}
