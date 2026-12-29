//! Prompt-centric Timeline, Lead Replies, Per-Prompt Trace/Thinking (`R620`, `R653`, `R349`, `R667`, `R669`), and Project Terminal API.
use super::s;
use crate::{args, hive::{project_lead, Hive}, http::{Req, Res}};
use hive_protocol::short;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::PathBuf, process::{Command, Stdio}, time::{Duration, Instant}};

const MAX_TERM: usize = 32 * 1024;
const TASK_COLS: &str = "t.id, coalesce(t.request_id,0) as request_id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.assignee,'agent') as assignee, coalesce(t.mode,'worker') as mode, case when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.completed_at,0)>0 and trim(coalesce(t.outcome,''))!='' then 'done' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' and coalesce(t.mode,'worker')='checklist' then 'open' when t.status='working' and t.agent_id>0 and coalesce(t.assignee,'agent')!='owner' and coalesce(a.status,'')!='working' then 'idle' else t.status end as status, coalesce(t.agent_id,0) as agent_id, coalesce(a.role,'') as agent_role, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread, coalesce(a.model,'') as agent_model, coalesce(a.effort,'') as agent_effort, coalesce(t.outcome,'') as outcome, coalesce(t.progress,'') as progress, coalesce(t.at,0) as at, coalesce(t.updated,0) as updated, coalesce(t.reviewed_at,0) as reviewed_at, coalesce((select coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select json_extract(r.context,'$.target_tasks') from requests r where r.id=t.request_id), '') as target_tasks, coalesce((select cast(json_extract(r.context,'$.backing_task_id') as integer) from requests r where r.id=t.request_id), 0) as backing_task_id";
const REQ_COLS: &str = "id, at, coalesce(node,'') as node, coalesce(agent,'') as agent, coalesce(text,'') as text, coalesce(context,'{}') as context, coalesce(status,'') as status";
struct Scope { project: String, project_dir: Option<PathBuf>, task_id: i64, all_tasks: Vec<Value>, derived: Vec<Value>, child_subs: Vec<Value>, requests: Vec<Value>, logs: Vec<Value>, proj_titles: HashMap<String, String> }
struct Prompt { id: String, num_id: i64, at: i64, text: String, clean_key: String, who: &'static str, sender_name: String, sender_project: String, sender_task_id: i64, followup_task_id: i64, followup_task_title: String, attachments: Vec<Value>, request_id: i64, anchor_log_id: i64, anchor_task_id: i64, derived: Vec<usize>, replies: Vec<(i64, i64, String)> }
#[derive(Default)]
struct Trace { thinking: Vec<(i64, String, i64)>, steps: Vec<Value>, step_idx: HashMap<String, usize>, sub_ord: Vec<String>, sub_map: HashMap<String, Value>, git_cache: HashMap<String, Option<(String, usize, usize)>> }
fn parse_prompt_id(raw: &str) -> (Option<&str>, i64) {
    let t = raw.trim().strip_prefix("syn:").unwrap_or(raw.trim());
    if let Some((k, rest)) = t.rsplit_once(':') { return (match k { "req" | "log" | "task" | "ext" => Some(k), "t" => Some("task"), _ => None }, rest.parse::<i64>().unwrap_or(0)); }
    (None, t.parse::<i64>().unwrap_or(0))
}

pub(super) fn handle_project_timeline(hive: &Hive, raw_slug: &str, req: &Req) -> Res {
    if raw_slug.trim().is_empty() { return Res::err(400, "Project slug is required."); }
    Res::json(&render_timeline(hive, &load_project_scope(hive, raw_slug.trim()), req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}
pub(super) fn handle_task_timeline(hive: &Hive, tid: i64, req: &Req) -> Res {
    let Some(sc) = (tid > 0).then(|| load_task_scope(hive, tid)).flatten() else { return Res::err(404, "There is no such task."); };
    Res::json(&render_timeline(hive, &sc, req.q("limit").parse().unwrap_or(40).clamp(1, 100), req.q("before_at").parse().unwrap_or(0)))
}
pub(super) fn handle_prompt_trace(hive: &Hive, raw_id: &str, req: &Req) -> Res {
    let (raw, (kind, num_id)) = (raw_id.trim(), parse_prompt_id(raw_id.trim()));
    if num_id <= 0 { return Res::err(400, "Valid prompt id is required."); }
    let (q_tid, q_at, q_next) = (req.q("task_id").parse::<i64>().unwrap_or(0), req.q("at").parse::<i64>().unwrap_or(0), req.q("next_at").parse::<i64>().unwrap_or(0));
    let Some(sc) = (if q_tid > 0 { load_task_scope(hive, q_tid) } else if !req.q("project").trim().is_empty() { Some(load_project_scope(hive, req.q("project").trim())) } else { resolve_prompt_scope(hive, kind, num_id) }) else { return Res::err(404, "Prompt not found."); };
    if q_at > 0 {
        let (mut tr, end) = (Trace::default(), if q_next > q_at { q_next } else { i64::MAX });
        for r in &sc.logs { let (at, rid) = (r["at"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0)); if (at >= q_at && at < end) || (!matches!(kind, Some("log" | "task")) && rid == num_id && at < end) { push_trace_row(hive, &sc, &mut tr, r); } }
        for (_, at, txt, dur) in collect_agy_transcript(hive, &sc).0 { if at >= q_at && at < end { add_thinking(&mut tr, at, txt, dur); } }
        for ch in &sc.child_subs { if (q_at..end).contains(&task_ts(ch)) { push_child_sub(&mut tr, ch); } }
        return Res::json(&trace_json(raw, tr));
    }
    let prompts = build_prompts(hive, &sc);
    let idx = prompts.iter().position(|p| p.id == raw).or_else(|| match kind {
        Some("req") => prompts.iter().position(|p| p.request_id == num_id),
        Some("log") => prompts.iter().position(|p| p.anchor_log_id == num_id),
        Some("task") => prompts.iter().position(|p| p.anchor_task_id == num_id || p.derived.iter().any(|&ti| sc.derived.get(ti).and_then(|t| t["id"].as_i64()) == Some(num_id))),
        _ => prompts.iter().position(|p| p.num_id == num_id || p.request_id == num_id || p.anchor_log_id == num_id || p.anchor_task_id == num_id),
    });
    let Some(idx) = idx else { return Res::err(404, "Prompt not found in timeline."); };
    Res::json(&trace_json(&prompts[idx].id, build_all_traces(hive, &sc, &prompts).swap_remove(idx)))
}
pub(super) fn handle_project_terminal(hive: &Hive, raw_slug: &str, b: &Value) -> Res {
    let (slug, cmd) = (raw_slug.trim(), { let c = s(&b["cmd"]); if !c.trim().is_empty() { c } else { s(&b["command"]) } }.trim().to_string());
    if slug.is_empty() || cmd.is_empty() { return Res::err(400, "Project slug and command are required."); }
    let (canon, _, stored) = project_lead::project_aliases(hive, slug);
    let Some(dir) = (!stored.is_empty()).then(|| PathBuf::from(&stored)).filter(|d| d.is_dir()).or_else(|| hive.project_dir(&canon).ok().filter(|d| d.is_dir())).or_else(|| canon.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten()) else { return Res::err(400, "Project folder does not exist."); };
    let cwd = std::fs::canonicalize(&dir).unwrap_or(dir);
    let Ok(mut child) = Command::new("/bin/sh").args(["-lc", &cmd]).current_dir(&cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else { return Res::err(500, "Failed to start shell."); };
    let (so, se) = (child.stdout.take(), child.stderr.take());
    let t_out = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = so { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let t_err = std::thread::spawn(move || { let mut v = Vec::new(); if let Some(r) = se { let _ = r.take((MAX_TERM + 1) as u64).read_to_end(&mut v); } v });
    let (dl, mut code, mut tout) = (Instant::now() + Duration::from_secs(15), -1i32, false);
    loop { match child.try_wait() { Ok(Some(st)) => { code = st.code().unwrap_or(-1); break; } Ok(None) if Instant::now() >= dl => { let _ = child.kill(); let _ = child.wait(); tout = true; break; } Ok(None) => std::thread::sleep(Duration::from_millis(25)), Err(_) => break } }
    let fmt = |mut v: Vec<u8>| { let tr = v.len() > MAX_TERM; if tr { v.truncate(MAX_TERM); } let mut t = String::from_utf8_lossy(&v).into_owned(); if tr { t.push_str("\n...[truncated]"); } t };
    let (stdout, mut stderr) = (fmt(t_out.join().unwrap_or_default()), fmt(t_err.join().unwrap_or_default()));
    if tout { if !stderr.is_empty() { stderr.push('\n'); } stderr.push_str("Command timed out after 15s."); }
    Res::json(&json!({"ok": !tout && code == 0, "exit_code": code, "stdout": stdout, "stderr": stderr, "cwd": cwd.to_string_lossy()}))
}
fn task_ts(t: &Value) -> i64 { t["at"].as_i64().filter(|&v| v > 0).unwrap_or_else(|| t["updated"].as_i64().unwrap_or(0)) }
fn is_sub(t: &Value) -> bool { t["parent_task_id"].as_i64().unwrap_or(0) > 0 || !s(&t["handoff_from"]).trim().is_empty() || s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent" }
fn norm(raw: &str) -> String { raw.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase() }
fn fold_key(raw: &str) -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }
fn hash_id(txt: &str) -> Option<i64> { txt.trim_start().strip_prefix('#')?.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok().filter(|&n| n > 0) }
fn strip_ids(raw: &str) -> String {
    let (b, mut out, mut i) = (raw.as_bytes(), String::with_capacity(raw.len()), 0);
    while i < b.len() {
        if b[i] == b'(' && i + 2 < b.len() && b[i + 1] == b'#' { let mut j = i + 2; while j < b.len() && (b[j].is_ascii_digit() || matches!(b[j], b',' | b' ' | b'#' | b'/')) { j += 1; } if j < b.len() && b[j] == b')' { i = j + 1; continue; } }
        if b[i] == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) { i += 1; while i < b.len() && b[i].is_ascii_digit() { i += 1; } continue; }
        let ch = raw[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c| matches!(c, ' ' | '-' | ':' | '(' | ')')).into()
}
fn is_img(p: &str) -> bool { let c = p.split('?').next().unwrap_or(p).split('#').next().unwrap_or(p).to_ascii_lowercase(); [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".svg"].iter().any(|e| c.ends_with(e)) }
fn file_url(raw: &str) -> String {
    let p = raw.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\''));
    if p.starts_with("/api/files/") || p.starts_with("http://") || p.starts_with("https://") { p.into() }
    else if let Some(r) = p.strip_prefix("/var/lib/hive/files/").or_else(|| p.strip_prefix("var/lib/hive/files/")) { format!("/api/files/{r}") }
    else if let Some((_, r)) = p.split_once("/.config/hive/attachments/") { format!("/api/files/{r}") } else { p.into() }
}
fn push_att(atts: &mut Vec<Value>, seen: &mut HashSet<String>, raw_p: &str, hint: &str) {
    let p = raw_p.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\'')); if p.is_empty() { return; }
    let u = file_url(p); let leaf = u.rsplit('/').next().unwrap_or(&u).split('?').next().unwrap_or(&u);
    if !seen.insert(leaf.to_ascii_lowercase()) { return; }
    let nm = if !hint.trim().is_empty() { hint.trim() } else { leaf };
    atts.push(json!({"name": nm, "path": u, "url": u, "is_image": is_img(&u) || is_img(nm)}));
}
fn extract_followup(raw: &str, all_tasks: &[Value], anchor_tid: i64) -> (i64, String, String) {
    let (mut fu, mut kept) = (String::new(), Vec::new());
    for l in raw.lines() {
        let t = l.trim(); let low = t.to_ascii_lowercase();
        if fu.is_empty() { if let Some(r) = low.strip_prefix("> follow up on ").or_else(|| low.strip_prefix("follow up on ")) { let o = t[t.len() - r.len()..].trim().trim_matches(|c| matches!(c, '"' | '“' | '”' | '\'' | ' ')); if !o.is_empty() { fu = o.into(); continue; } } }
        kept.push(l);
    }
    if fu.is_empty() { return (0, String::new(), raw.trim().into()); }
    let nf = norm(&strip_ids(&fu));
    let mut tid = all_tasks.iter().rev().find(|t| { let tt = norm(&strip_ids(&s(&t["title"]))); !tt.is_empty() && (tt == nf || (nf.len() >= 14 && (tt.contains(&nf) || nf.contains(&tt)))) }).and_then(|t| t["id"].as_i64()).unwrap_or(0);
    if tid == 0 && anchor_tid > 0 { tid = anchor_tid; }
    let ttl = all_tasks.iter().find(|t| t["id"].as_i64() == Some(tid)).map(|t| strip_ids(&s(&t["title"]))).filter(|x| !x.is_empty()).unwrap_or_else(|| strip_ids(&fu));
    let body = kept.join("\n").trim().to_string();
    (tid, ttl.clone(), if body.is_empty() { format!("Follow up on {ttl}") } else { body })
}
fn clean_body_atts(raw: &str, existing: Vec<Value>) -> (String, Vec<Value>) {
    let (mut atts, mut seen, mut lines, mut tags) = (Vec::new(), HashSet::new(), Vec::new(), Vec::new());
    for el in existing { if let Some(p) = el.as_str() { push_att(&mut atts, &mut seen, p, ""); } else if let Some(m) = el.as_object() { push_att(&mut atts, &mut seen, m.get("url").or_else(|| m.get("path")).and_then(Value::as_str).unwrap_or(""), m.get("name").or_else(|| m.get("title")).and_then(Value::as_str).unwrap_or("")); } }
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
fn resolve_prompt_scope(hive: &Hive, kind: Option<&str>, id: i64) -> Option<Scope> {
    let pick = |p: &str, tid: i64, aid: i64| -> Option<Scope> { let c = project_lead::canonical_project_slug(hive, p); if project_lead::is_named_project(&c) { Some(load_project_scope(hive, &c)) } else if tid > 0 { load_task_scope(hive, tid) } else { load_task_scope(hive, (aid > 0).then(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).flatten()?) } };
    let by_req = || -> Option<Scope> {
        if let Some(t) = hive.db.get("select id, coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where request_id=? and status!='dropped' order by id asc limit 1", args!(id)) { return pick(&s(&t["p"]), t["id"].as_i64().unwrap_or(0), t["a"].as_i64().unwrap_or(0)); }
        let r = hive.db.get("select coalesce(agent,'') as ag, coalesce(context,'{}') as ctx from requests where id=?", args!(id))?;
        let aid = (!s(&r["ag"]).trim().is_empty()).then(|| hive.db.get("select id from agents where name=? order by id desc limit 1", args!(s(&r["ag"]))).and_then(|x| x["id"].as_i64())).flatten().unwrap_or(0);
        pick(&s(&serde_json::from_str::<Value>(&s(&r["ctx"])).unwrap_or(json!({}))["project"]), 0, aid)
    };
    let by_log = || -> Option<Scope> {
        let l = hive.db.get("select coalesce(task_id,0) as tid, coalesce(agent_id,0) as aid, coalesce(request_id,0) as rid from log where id=?", args!(id))?;
        let (tid, aid, rid) = (l["tid"].as_i64().unwrap_or(0), l["aid"].as_i64().unwrap_or(0), l["rid"].as_i64().unwrap_or(0));
        if tid > 0 { if let Some(t) = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(tid)) { return pick(&s(&t["p"]), tid, t["a"].as_i64().unwrap_or(aid)); } }
        if rid > 0 && rid != id { if let Some(sc) = resolve_prompt_scope(hive, Some("req"), rid) { return Some(sc); } }
        pick("", 0, aid)
    };
    let by_task = || -> Option<Scope> { let t = hive.db.get("select coalesce(project,'') as p, coalesce(agent_id,0) as a from tasks where id=?", args!(id))?; pick(&s(&t["p"]), id, t["a"].as_i64().unwrap_or(0)) };
    match kind { Some("log") => by_log().or_else(by_req).or_else(by_task), Some("task") => by_task().or_else(by_req).or_else(by_log), _ => by_req().or_else(by_log).or_else(by_task) }
}
fn matches_proj(raw: &str, keys: &HashSet<String>, paths: &[String]) -> bool {
    let t = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    if t.is_empty() { return false; }
    let has = |x: &str| keys.contains(x) || { let fk = fold_key(x); fk.len() >= 3 && keys.contains(&fk) };
    has(&t) || paths.iter().any(|p| t == *p || t.starts_with(&format!("{p}/"))) || t.contains('/').then(|| t.rsplit('/').next().unwrap_or("")).is_some_and(|b| !b.is_empty() && has(b))
}
fn load_project_scope(hive: &Hive, raw_slug: &str) -> Scope {
    let (canon, pt, pp) = project_lead::project_aliases(hive, raw_slug);
    let (mut keys, mut paths) = (HashSet::new(), Vec::new());
    for c in [raw_slug, canon.as_str(), pt.as_str()] { let t = c.trim(); if !t.is_empty() { keys.insert(t.to_ascii_lowercase()); let fk = fold_key(t); if fk.len() >= 3 { keys.insert(fk); } } }
    let mut add_p = |p: &str| { let t = p.trim().trim_end_matches('/').to_ascii_lowercase(); if !t.is_empty() && !paths.contains(&t) { if let Some(b) = t.rsplit('/').next().filter(|x| !x.is_empty()) { keys.insert(b.into()); let fk = fold_key(b); if fk.len() >= 3 { keys.insert(fk); } } paths.push(t); } };
    add_p(&pp);
    if let Ok(d) = hive.project_dir(&canon) { add_p(&d.to_string_lossy()); }
    if canon.eq_ignore_ascii_case("hive") { if let Some(r) = hive.repo.as_deref() { add_p(&r.to_string_lossy()); } }
    for b in [&canon, &pt] { let t = b.trim(); if !t.is_empty() && !t.contains('/') { add_p(&format!("/opt/{t}")); add_p(&format!("/home/ubuntu/{t}")); } }
    let (laid, ltid) = project_lead::resolve_project_lead(hive, &canon).unwrap_or((0, 0));
    let mut reqs: Vec<Value> = hive.db.all(&format!("select {REQ_COLS} from requests where status!='dropped' order by at desc, id desc limit 1200"), &[]).into_iter().filter(|r| { let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({})); matches_proj(&s(&ctx["project"]), &keys, &paths) || matches_proj(&s(&ctx["folder"]), &keys, &paths) }).take(500).collect();
    reqs.reverse();
    let req_ids: HashSet<i64> = reqs.iter().filter_map(|r| r["id"].as_i64().filter(|&n| n > 0)).collect();
    let mut tasks: Vec<Value> = hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.status!='dropped' order by t.id desc limit 6000"), &[]).into_iter().filter(|t| matches_proj(&s(&t["project"]), &keys, &paths) || (laid > 0 && t["agent_id"].as_i64().unwrap_or(0) == laid) || t["request_id"].as_i64().filter(|&n| n > 0).is_some_and(|rid| req_ids.contains(&rid))).take(1500).collect();
    tasks.reverse();
    finish_scope(hive, canon, ltid, laid, tasks, reqs)
}
fn load_task_scope(hive: &Hive, tid: i64) -> Option<Scope> {
    let t = hive.db.get(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.id=?"), args!(tid))?;
    let (aid, proj) = (t["agent_id"].as_i64().unwrap_or(0), project_lead::canonical_project_slug(hive, &s(&t["project"])));
    let mut tasks = if aid > 0 { hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id where t.status!='dropped' and (t.agent_id=?1 or t.id=?2) order by t.id desc limit 1500"), args!(aid, tid)) } else { vec![t] };
    tasks.reverse();
    Some(finish_scope(hive, proj, tid, aid, tasks, vec![]))
}
fn finish_scope(hive: &Hive, project: String, task_id: i64, agent_id: i64, all_tasks: Vec<Value>, extra_reqs: Vec<Value>) -> Scope {
    let (mut agent_ids, mut names, mut tids, mut rids, mut ck_a, mut wck, mut ck_rids) = (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
    if agent_id > 0 { agent_ids.insert(agent_id); }
    for t in all_tasks.iter().filter(|t| !is_sub(t)) {
        let (tid, aid, rq) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0));
        if tid > 0 { tids.insert(tid); }
        if aid > 0 { agent_ids.insert(aid); }
        if !s(&t["agent_name"]).is_empty() { names.insert(s(&t["agent_name"])); }
        if rq > 0 { rids.insert(rq); }
        if aid > 0 && s(&t["mode"]) == "checklist" && s(&t["assignee"]) != "owner" { ck_a.insert(aid); if rq > 0 { ck_rids.insert(rq); }
            if s(&t["status"]) == "working" { wck.insert(aid); } }
    }
    let (mut derived, mut child_subs, mut seen_ch) = (Vec::new(), Vec::new(), HashSet::new());
    let skip_life = |t: &Value| s(&t["title"]).starts_with("Index My Life (Incremental") || s(&t["agent_name"]).starts_with("Index My Life (Incremental");
    for t in &all_tasks {
        if skip_life(t) { continue; }
        let (tid, aid, rq, mode) = (t["id"].as_i64().unwrap_or(0), t["agent_id"].as_i64().unwrap_or(0), t["request_id"].as_i64().unwrap_or(0), s(&t["mode"]));
        if is_sub(t) { if tid > 0 && seen_ch.insert(tid) { child_subs.push(t.clone()); } continue; }
        if s(&t["assignee"]) == "owner" || s(&t["quote"]) == "Imported session" { continue; }
        let is_root = aid > 0 && ((mode != "checklist" && rq > 0 && ck_rids.contains(&rq)) || (mode == "external" && s(&t["status"]) == "working" && wck.contains(&aid)) || (!matches!(mode.as_str(), "checklist" | "external") && ck_a.contains(&aid) && s(&t["outcome"]).trim().is_empty()));
        if !is_root { derived.push(t.clone()); }
    }
    if derived.is_empty() { for t in &all_tasks { if !is_sub(t) && !skip_life(t) && s(&t["assignee"]) != "owner" { derived.push(t.clone()); } } }
    let join = |set: &HashSet<i64>| set.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let (tid_in, aid_in) = (join(&tids), join(&agent_ids));
    if !tid_in.is_empty() { for ch in hive.db.all(&format!("select {TASK_COLS} from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and coalesce(t.mode,'worker')!='checklist' and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in ({tid_in}) order by t.id desc limit 200"), &[]) { let cid = ch["id"].as_i64().unwrap_or(0); if cid > 0 && !tids.contains(&cid) && seen_ch.insert(cid) { child_subs.push(ch); } } }
    child_subs.sort_by_key(|c| (task_ts(c), c["id"].as_i64().unwrap_or(0)));
    let mut rmap: HashMap<i64, Value> = extra_reqs.into_iter().filter_map(|r| Some((r["id"].as_i64().filter(|&n| n > 0)?, r))).collect();
    if !rids.is_empty() { for r in hive.db.all(&format!("select {REQ_COLS} from requests where id in ({}) and status!='dropped'", join(&rids)), &[]) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } } }
    for an in &names { for r in hive.db.all(&format!("select {REQ_COLS} from requests where agent=? and status!='dropped' order by id desc limit 200"), args!(an.clone())) { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rmap.insert(id, r); } } }
    let mut requests: Vec<Value> = rmap.into_values().collect();
    requests.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
    for r in &requests { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { rids.insert(id); } }
    let mut lmap: HashMap<i64, Value> = HashMap::new();
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    if !aid_in.is_empty() { put(hive.db.all(&format!("select * from log where agent_id in ({aid_in}) order by id desc limit 4000"), &[])); }
    if !tid_in.is_empty() { put(hive.db.all(&format!("select * from log where task_id in ({tid_in}) order by id desc limit 4000"), &[])); }
    if !rids.is_empty() { put(hive.db.all(&format!("select * from log where request_id in ({}) and task_id=0 order by id desc limit 1000", join(&rids)), &[])); }
    let mut logs: Vec<Value> = lmap.into_values().collect();
    logs.sort_by_key(|r| (r["at"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0)));
    let proj_titles = hive.db.all("select slug, coalesce(title,'') as title from projects", &[]).into_iter().map(|r| (s(&r["slug"]).to_ascii_lowercase(), s(&r["title"]))).collect();
    let (_, _, stored_dir) = project_lead::project_aliases(hive, &project);
    let project_dir = (!stored_dir.is_empty()).then(|| PathBuf::from(&stored_dir)).filter(|d| d.is_dir())
        .or_else(|| hive.project_dir(&project).ok().filter(|d| d.is_dir()))
        .or_else(|| project.eq_ignore_ascii_case("hive").then(|| hive.repo.as_deref().filter(|r| r.is_dir()).map(PathBuf::from)).flatten());
    Scope { project, project_dir, task_id, all_tasks, derived, child_subs, requests, logs, proj_titles }
}
fn is_internal_req(r: &Value) -> bool {
    let n = s(&r["node"]).trim().to_ascii_lowercase();
    if n.starts_with("monitor:") || n.starts_with("vitals") || n.starts_with("worker:") || n.starts_with("scheduler") || matches!(n.as_str(), "monitor" | "system" | "manager" | "cron" | "scheduler" | "scheduler_notice") { return true; }
    let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({}));
    ctx["parent_task_id"].as_i64().unwrap_or(0) > 0 || ctx["monitor_task"].as_i64().unwrap_or(0) > 0 || !s(&ctx["handoff_from"]).trim().is_empty() || ctx["internal"] == true || matches!(s(&ctx["kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal")
}
fn is_internal_who(who: &str) -> bool {
    let w = who.trim().to_ascii_lowercase();
    w == "orchestrator" || w == "scheduler" || w.starts_with("scheduler") || matches!(w.as_str(), "hive" | "hive-dependency" | "vitals" | "system")
}
fn is_chatter(low: &str) -> bool {
    if low.trim_start().starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(low) {
            if v["internal"] == true || matches!(s(&v["kind"]).as_str(), "scheduler_notice" | "scheduler" | "internal") { return true; }
        }
    }
    ["routed to lead agent", "from hive ", "from hive-dependency", "from orchestrator", "from scheduler", "scheduler_notice", "ambient manager advisory:", "dropped prerequisite ", "session went idle with unfinished actionable tasks", "[handoff] dropped prerequisite ", "[scheduler]"].iter().any(|p| low.starts_with(p))
        || (low.contains("dropped prerequisite") && low.contains("automatically cleared"))
        || (low.contains("was automatically cleared from") && low.contains("reconcile autonomously"))
}
fn resolve_sender(hive: &Hive, sc: &Scope, stid: i64, fb: &str) -> (String, String, i64) {
    if stid > 0 {
        if let Some(st) = hive.db.get("select coalesce(t.project,'') as p, coalesce(t.title,'') as t, coalesce(a.role,'') as r, coalesce(a.name,'') as an from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(stid)) {
            let (sp, ct) = (project_lead::canonical_project_slug(hive, &s(&st["p"])), strip_ids(&s(&st["t"])));
            let is_s = s(&st["r"]) == "subagent" || (!sp.is_empty() && sp.eq_ignore_ascii_case(&sc.project));
            let pl = sc.proj_titles.get(&sp.to_ascii_lowercase()).filter(|t| !t.trim().is_empty()).cloned().unwrap_or_else(|| sp.clone());
            let nm = if is_s && !ct.is_empty() { short(&ct, 70) } else if !sp.is_empty() { format!("{pl} Lead") } else if !ct.is_empty() { short(&ct, 70) } else { short(&strip_ids(&s(&st["an"])), 60) };
            return (if nm.is_empty() { short(&strip_ids(fb), 70) } else { nm }, if is_s { String::new() } else { sp }, stid);
        }
    }
    let f = short(&strip_ids(fb), 70); (if f.is_empty() { "Lead Agent".into() } else { f }, String::new(), stid)
}
fn parse_from_prefix(hive: &Hive, sc: &Scope, raw: &str) -> Option<(String, String, i64, String)> {
    let (who, body) = raw.trim().strip_prefix("[from ")?.split_once("]:")?;
    let (w, b) = (who.trim(), body.trim().to_string());
    if w.is_empty() || is_internal_who(w) || is_chatter(&b.to_ascii_lowercase()) { return None; }
    if let Some(r) = hive.db.get("select t.id, coalesce(t.project,'') as p, coalesce(t.title,'') as title from agents a join tasks t on t.agent_id=a.id where a.name=? or a.thread=? order by t.id desc limit 1", args!(w.to_string(), w.trim_start_matches("antigravity:").to_string())) {
        let (sn, sp, tid) = resolve_sender(hive, sc, r["id"].as_i64().unwrap_or(0), &s(&r["title"]));
        return Some((sn, if !sp.is_empty() { sp } else { project_lead::canonical_project_slug(hive, &s(&r["p"])) }, tid, b));
    }
    Some((if w.starts_with("antigravity:") { "Hive Session".into() } else { short(&strip_ids(w), 60) }, String::new(), 0, b))
}
fn parse_handoff(hive: &Hive, sc: &Scope, row: &Value) -> Option<(String, String, i64, String)> {
    let (who_raw, raw, low) = (s(&row["who"]), s(&row["text"]).trim().to_string(), s(&row["text"]).trim().to_ascii_lowercase());
    if raw.is_empty() || is_internal_who(&who_raw) || is_chatter(&low) { return None; }
    if let Some(h) = parse_from_prefix(hive, sc, &raw) { return Some(h); }
    let who = who_raw.trim().to_ascii_lowercase();
    if who.starts_with("worker #") { let (sn, sp, tid) = resolve_sender(hive, sc, hash_id(who.trim_start_matches("worker ")).unwrap_or(0), ""); return Some((sn, sp, tid, raw)); }
    if who == "handoff" || low.starts_with("[handoff]") || low.starts_with("from worker #") {
        let bt = raw.strip_prefix("[handoff]").or_else(|| raw.strip_prefix("[Handoff]")).unwrap_or(&raw).trim();
        if is_chatter(&bt.to_ascii_lowercase()) { return None; }
        if let Some(a) = bt.strip_prefix("Subagent #").or_else(|| bt.strip_prefix("subagent #")) {
            let ids: String = a.chars().take_while(char::is_ascii_digit).collect();
            let (stid, mut rest, mut pn) = (ids.parse::<i64>().unwrap_or(0), a[ids.len()..].trim_start(), String::new());
            if rest.starts_with('(') { let (mut d, mut ei) = (0i32, None); for (i, ch) in rest.char_indices() { if ch == '(' { d += 1; } else if ch == ')' { d -= 1; if d == 0 { ei = Some(i); break; } } } if let Some(e) = ei { pn = rest[1..e].trim().into(); rest = rest[e + 1..].trim_start(); } }
            let (sn, sp, tid) = resolve_sender(hive, sc, stid, &pn);
            let cb = rest.trim_start_matches(|c| matches!(c, ':' | '-' | ' ')).to_string();
            return Some((sn, sp, tid, if cb.is_empty() { bt.into() } else { cb }));
        }
        let stid = bt.split("worker #").nth(1).and_then(|x| x.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<i64>().ok()).unwrap_or(0);
        let (sn, sp, tid) = resolve_sender(hive, sc, stid, "");
        return Some((sn, sp, tid, bt.into()));
    }
    None
}
fn compute_shared_rids(sc: &Scope, prompt_count: usize) -> HashSet<i64> {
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
fn rid_prompt_slot(ps: &[Prompt], shared_rids: &HashSet<i64>, rid: i64, at: i64) -> Option<usize> {
    if rid <= 0 { return None; }
    let pi = ps.iter().position(|p| p.request_id == rid)?;
    (!shared_rids.contains(&rid) || ps.get(pi + 1).is_none_or(|n| at < n.at)).then_some(pi)
}
fn ts_slot(ps: &[Prompt], at: i64, skew: i64) -> Option<usize> {
    ps.iter().enumerate().rev().find(|(_, p)| p.at <= at).or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.at <= at + skew)).map(|(i, _)| i)
}
fn build_prompts(hive: &Hive, sc: &Scope) -> Vec<Prompt> {
    let mut ps: Vec<Prompt> = Vec::new();
    let merge = |ps: &mut Vec<Prompt>, mut c: Prompt| {
        if let Some(ex) = ps.iter_mut().find(|p| p.who == c.who && ((c.request_id > 0 && p.request_id == c.request_id) || (!c.clean_key.is_empty() && !p.clean_key.is_empty() && (p.clean_key == c.clean_key || (c.clean_key.len() >= 24 && p.clean_key.len() >= 24 && (p.clean_key.contains(&c.clean_key) || c.clean_key.contains(&p.clean_key)))) && (p.at - c.at).abs() <= 180_000))) {
            if ex.anchor_log_id == 0 { ex.anchor_log_id = c.anchor_log_id; }
            if ex.anchor_task_id == 0 { ex.anchor_task_id = c.anchor_task_id; }
            if ex.request_id == 0 { ex.request_id = c.request_id; }
            if ex.followup_task_id == 0 && c.followup_task_id > 0 { ex.followup_task_id = c.followup_task_id; ex.followup_task_title = c.followup_task_title; }
            let mut seen: HashSet<String> = ex.attachments.iter().filter_map(|a| a["url"].as_str().or_else(|| a["path"].as_str())).map(|u| u.rsplit('/').next().unwrap_or(u).to_ascii_lowercase()).collect();
            for a in c.attachments { let u = s(&a["url"]); if seen.insert(u.rsplit('/').next().unwrap_or(&u).to_ascii_lowercase()) { ex.attachments.push(a); } }
            if c.text.len() > ex.text.len() && !c.text.contains("Attachment:") { ex.text = c.text; }
            return;
        }
        if c.clean_key.is_empty() { c.clean_key = norm(&c.text); }
        ps.push(c);
    };
    let mk = |id: String, num_id: i64, at: i64, text: String, who: &'static str, sn: String, sp: String, stid: i64, fuid: i64, fut: String, atts: Vec<Value>, rid: i64, lid: i64, tid: i64| Prompt { id, num_id, at, clean_key: norm(&text), text, who, sender_name: sn, sender_project: sp, sender_task_id: stid, followup_task_id: fuid, followup_task_title: fut, attachments: atts, request_id: rid, anchor_log_id: lid, anchor_task_id: tid, derived: vec![], replies: vec![] };
    for r in &sc.requests {
        if is_internal_req(r) { continue; }
        let (rid, at, raw) = (r["id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0), s(&r["text"]).trim().to_string());
        if rid <= 0 || raw.is_empty() || is_chatter(&raw.to_ascii_lowercase()) { continue; }
        let ctx: Value = serde_json::from_str(&s(&r["context"])).unwrap_or(json!({}));
        let ca = ctx["attachments"].as_array().or_else(|| ctx["files"].as_array()).cloned().unwrap_or_default();
        if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &raw) { let (cb, atts) = clean_body_atts(&body, ca); merge(&mut ps, mk(format!("req:{rid}"), rid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, 0, 0)); continue; }
        let (fuid, fut, nf) = extract_followup(&raw, &sc.all_tasks, ctx["follows_up_task_id"].as_i64().unwrap_or(0));
        let (cb, atts) = clean_body_atts(&nf, ca);
        merge(&mut ps, mk(format!("req:{rid}"), rid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, 0, 0));
    }
    for row in &sc.logs {
        let (who, lid, at, tid, rid) = (s(&row["who"]), row["id"].as_i64().unwrap_or(0), row["at"].as_i64().unwrap_or(0), row["task_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
        if is_internal_who(&who) { continue; }
        if who == "owner" || who.starts_with("owner ") {
            let raw = s(&row["text"]).trim().to_string(); if raw.is_empty() || is_chatter(&raw.to_ascii_lowercase()) { continue; }
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("log:{lid}"), lid) };
            if let Some((sn, sp, stid, body)) = parse_from_prefix(hive, sc, &raw) { let (cb, atts) = clean_body_atts(&body, vec![]); merge(&mut ps, mk(pid, nid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid)); continue; }
            let (fuid, fut, nf) = extract_followup(&raw, &sc.all_tasks, tid);
            let (cb, atts) = clean_body_atts(&nf, vec![]);
            merge(&mut ps, mk(pid, nid, at, cb, "owner", String::new(), String::new(), 0, fuid, fut, atts, rid, lid, tid));
        } else if let Some((sn, sp, stid, body)) = parse_handoff(hive, sc, row) {
            let (cb, atts) = clean_body_atts(&body, vec![]);
            merge(&mut ps, mk(format!("log:{lid}"), lid, at, cb, "handoff", sn, sp, stid, 0, String::new(), atts, rid, lid, tid));
        }
    }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    let shared_rids = compute_shared_rids(sc, ps.len());
    for (ti, t) in sc.derived.iter().enumerate() {
        let (rid, tid, tat, rqt) = (t["request_id"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0), task_ts(t), s(&t["quote"]).trim().to_string());
        let (cqt, _) = clean_body_atts(&extract_followup(&rqt, &sc.all_tasks, 0).2, vec![]);
        let nq = norm(&cqt);
        let hit = (!nq.is_empty() && rqt != "Imported session").then(|| {
            ps.iter().enumerate()
                .filter(|(_, p)| p.who == "owner" && (p.clean_key == nq || (nq.len() >= 14 && p.clean_key.len() >= 14 && (p.clean_key.contains(&nq) || nq.contains(&p.clean_key)))))
                .min_by_key(|(_, p)| (u8::from(p.at > tat + 15_000), (p.at - tat).abs()))
                .map(|(i, _)| i)
        }).flatten()
            .or_else(|| rid_prompt_slot(&ps, &shared_rids, rid, tat))
            .or_else(|| ps.iter().enumerate().rev().find(|(i, p)| p.who == "owner" && p.at <= tat && tat - p.at <= 600_000 && tat < ps.get(i + 1).map_or(i64::MAX, |n| n.at)).map(|(i, _)| i))
            .or_else(|| ps.iter().enumerate().rev().find(|(i, p)| p.who == "owner" && p.at <= tat + 5_000 && tat - p.at <= 600_000 && tat < ps.get(i + 1).map_or(i64::MAX, |n| n.at)).map(|(i, _)| i))
            .or_else(|| (tid > 0).then(|| ps.iter().enumerate().rev().find(|(_, p)| p.anchor_task_id == tid && p.followup_task_id != tid).map(|(i, _)| i)).flatten());
        if let Some(pi) = hit { ps[pi].derived.push(ti); } else {
            let txt = if !cqt.is_empty() && rqt != "Imported session" { cqt } else { let tl = s(&t["title"]).trim().to_string(); if tl.is_empty() { "Task".into() } else { tl } };
            let (pid, nid) = if rid > 0 { (format!("req:{rid}"), rid) } else { (format!("task:{tid}"), tid) };
            let mut p = mk(pid, nid, tat, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], rid, 0, tid); p.derived.push(ti); ps.push(p);
        }
    }
    if ps.is_empty() { for (i, (_, at, txt)) in collect_agy_transcript(hive, sc).1.into_iter().enumerate() { ps.push(mk(format!("ext:{}", i + 1), (i + 1) as i64, at, txt, "owner", String::new(), String::new(), 0, 0, String::new(), vec![], 0, 0, 0)); } }
    ps.sort_by(|a, b| (a.at, a.num_id, &a.id).cmp(&(b.at, b.num_id, &b.id)));
    let shared_rids = compute_shared_rids(sc, ps.len());
    for row in &sc.logs {
        if s(&row["who"]) != "agent" { continue; }
        let (lid, at, rid, raw) = (row["id"].as_i64().unwrap_or(0), row["at"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0), s(&row["text"]).trim().to_string());
        if raw.is_empty() || (raw.starts_with('{') && raw.ends_with('}')) || is_chatter(&raw.to_ascii_lowercase()) { continue; }
        let slot = rid_prompt_slot(&ps, &shared_rids, rid, at).or_else(|| ts_slot(&ps, at, 2_000));
        if let Some(pi) = slot { let nt = norm(&raw); if !ps[pi].replies.iter().any(|(_, _, x)| norm(x) == nt) && ps[pi].replies.len() < 8 { ps[pi].replies.push((lid, at, short(&raw, 4000))); } }
    }
    ps
}
fn add_thinking(tr: &mut Trace, at: i64, raw: String, dur_ms: i64) {
    let txt = raw.trim().to_string(); if txt.is_empty() || tr.thinking.len() >= 60 { return; }
    let nt = norm(&txt); if !tr.thinking.iter().any(|(t, x, _)| (*t - at).abs() <= 5_000 && norm(x) == nt) { tr.thinking.push((at, short(&txt, 1600), dur_ms.max(0))); }
}
fn clean_sub_name(raw: &str) -> String { let c = strip_ids(raw); if c.is_empty() || c.eq_ignore_ascii_case("subagent") || c.eq_ignore_ascii_case("agent") { String::new() } else { short(&c, 120) } }
fn push_child_sub(tr: &mut Trace, ch: &Value) {
    let cid = ch["id"].as_i64().unwrap_or(0); if cid <= 0 { return; }
    let key = format!("task:{cid}"); if !tr.sub_map.contains_key(&key) { tr.sub_ord.push(key.clone()); }
    let nm = { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { let a = clean_sub_name(&s(&ch["agent_name"])); if !a.is_empty() { a } else { "Worker".into() } } };
    let sum = short({ let p = s(&ch["progress"]); if !p.trim().is_empty() { p } else { s(&ch["outcome"]) } }.trim(), 240);
    tr.sub_map.insert(key, json!({"id": cid.to_string(), "name": nm, "status": s(&ch["status"]), "task_id": cid, "model": s(&ch["agent_model"]), "effort": s(&ch["agent_effort"]), "summary": sum, "activity": sum, "updated": ch["updated"].as_i64().unwrap_or_else(|| task_ts(ch))}));
}
fn is_bookkeeping_step(tool: &str, label: &str, text: &str) -> bool {
    let (tl, ll, tx) = (tool.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase(), text.trim().to_ascii_lowercase());
    const TOOLS: &[&str] = &["add_tasks", "start_tasks", "end_tasks", "task_status", "report_progress"];
    let is_tool = |v: &str| TOOLS.iter().any(|k| v == *k || ['_', ':', '.'].iter().any(|sep| v.ends_with(&format!("{sep}{k}"))));
    let l0 = ll.split([' ', '(']).next().unwrap_or("");
    is_tool(&tl) || is_tool(l0) || matches!(tl.as_str(), "progress" | "update_steps" | "update_focus")
        || ["created task:", "start_tasks", "add_tasks", "end_tasks", "task_status", "report_progress", "progress working", "progress open", "progress done", "progress needs", "progress waiting", "progress idle", "started #"].iter().any(|p| ll.starts_with(p) || tx.starts_with(p))
}
fn push_trace_row(hive: &Hive, sc: &Scope, tr: &mut Trace, row: &Value) {
    let who = s(&row["who"]);
    if is_internal_who(&who) || who == "owner" || who.starts_with("owner ") || who == "agent" || who == "handoff" || who.starts_with("worker #") { return; }
    let (at, txt) = (row["at"].as_i64().unwrap_or(0), s(&row["text"]));
    if who == "thinking" { add_thinking(tr, at, txt, 0); return; }
    if who == "subagent" {
        if let Ok(o) = serde_json::from_str::<Value>(&txt) {
            let (sid, stid) = ({ let id = s(&o["id"]); if !id.is_empty() { id } else { format!("sub-{}", row["id"].as_i64().unwrap_or(0)) } }, o["task_id"].as_i64().unwrap_or(0));
            if !tr.sub_map.contains_key(&sid) { tr.sub_ord.push(sid.clone()); }
            let mut nm = [s(&o["name"]), s(&o["role"]), s(&o["title"])].into_iter().map(|x| clean_sub_name(&x)).find(|x| !x.is_empty()).unwrap_or_default();
            if nm.is_empty() && stid > 0 { nm = sc.child_subs.iter().chain(sc.all_tasks.iter()).find(|t| t["id"].as_i64() == Some(stid)).map(|t| clean_sub_name(&s(&t["title"]))).filter(|x| !x.is_empty()).or_else(|| hive.db.get("select coalesce(title,'') as t from tasks where id=?", args!(stid)).map(|r| clean_sub_name(&s(&r["t"])))).unwrap_or_default(); }
            if nm.is_empty() { let sh = clean_sub_name(&s(&o["summary"])); if !sh.is_empty() { nm = short(&sh, 60); } }
            let sum = short(s(&o["summary"]).trim(), 240);
            tr.sub_map.insert(sid.clone(), json!({"id": sid, "name": if nm.is_empty() { "Subagent".into() } else { nm }, "status": if s(&o["status"]).is_empty() { "working".into() } else { s(&o["status"]) }, "task_id": stid, "model": s(&o["model"]), "effort": s(&o["effort"]), "summary": sum, "activity": sum, "updated": at}));
        }
        return;
    }
    if matches!(who.as_str(), "tool" | "tool-item" | "command" | "files" | "edit" | "read" | "file" | "search" | "error") {
        let mut obj = json!({"id": row["id"].as_i64().unwrap_or(0), "at": at, "who": who, "text": txt});
        let mut ext_id = String::new();
        if txt.trim_start().starts_with('{') {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&txt) {
                for ik in ["item_id", "call_id", "step_id", "id"] {
                    if let Some(v) = m.get(ik) { let sv = v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())).unwrap_or_default(); if !sv.trim().is_empty() { ext_id = sv; break; } }
                }
                for k in ["tool", "kind", "label", "path", "file", "file_path", "command", "output", "status", "added", "removed", "diff", "duration_ms", "changes"] { if let Some(v) = m.get(k) { obj[k] = v.clone(); } }
            }
        }
        let (tl, lbl) = (s(&obj["tool"]), { let l = s(&obj["label"]); if !l.is_empty() { l } else { s(&obj["command"]) } });
        if is_bookkeeping_step(&tl, &lbl, &txt) { return; }
        crate::db::catchup_view::enrich_step_edit_fields(sc.project_dir.as_deref(), &mut obj, &mut tr.git_cache);
        let lbl_key = norm(if !lbl.is_empty() { &lbl } else { &txt });
        let mut hit = (!ext_id.is_empty()).then(|| tr.step_idx.get(&format!("id:{ext_id}")).copied()).flatten();
        if hit.is_none() && !lbl_key.is_empty() {
            hit = tr.steps.iter().rposition(|prev| {
                let ps = s(&prev["status"]).to_ascii_lowercase();
                let pl = norm({ let l = s(&prev["label"]); if !l.is_empty() { l } else { let c = s(&prev["command"]); if !c.is_empty() { c } else { s(&prev["text"]) } } }.as_str());
                pl == lbl_key && (matches!(ps.as_str(), "running" | "working" | "in_progress" | "inprogress") || (at - prev["at"].as_i64().unwrap_or(0)).abs() <= 15_000)
            });
        }
        if let Some(idx) = hit {
            if let Some(prev) = tr.steps.get_mut(idx) {
                let prev_at = prev["at"].as_i64().unwrap_or(at);
                if let (Some(pm), Some(nm)) = (prev.as_object_mut(), obj.as_object()) {
                    for (k, v) in nm { if !v.is_null() && v.as_str() != Some("") { pm.insert(k.clone(), v.clone()); } }
                    pm.insert("at".into(), json!(prev_at));
                }
            }
            if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
            return;
        }
        if tr.steps.len() >= 120 { return; }
        let idx = tr.steps.len();
        tr.steps.push(obj);
        if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
    }
}
fn parse_iso_ms(raw: &str) -> i64 {
    let b = raw.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' { return 0; }
    let p = |r: std::ops::Range<usize>| std::str::from_utf8(&b[r]).ok()?.parse::<i64>().ok();
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (p(0..4), p(5..7), p(8..10), p(11..13), p(14..16), p(17..19)) else { return 0; };
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (if y >= 0 { y } else { y - 399 } / 400, y - (if y >= 0 { y } else { y - 399 } / 400) * 400);
    ((era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 719469) * 86400 + h * 3600 + mi * 60 + se) * 1000
}
type AgyTranscript = (Vec<(String, i64, String, i64)>, Vec<(String, i64, String)>);
fn collect_agy_transcript(hive: &Hive, sc: &Scope) -> AgyTranscript {
    let mut threads: HashSet<String> = HashSet::new();
    for t in &sc.all_tasks {
        let th = s(&t["agent_thread"]).trim().to_string(); if !th.is_empty() { threads.insert(th); }
        if let Some(rest) = s(&t["agent_name"]).strip_prefix("antigravity:") { if !rest.trim().is_empty() { threads.insert(rest.trim().to_string()); } }
    }
    if threads.is_empty() { return (vec![], vec![]); }
    let mut roots: Vec<PathBuf> = vec![hive.state.join(".gemini/antigravity-cli/brain"), hive.state.join(".gemini/antigravity/brain")];
    if let Ok(home) = std::env::var("HOME") { let hb = PathBuf::from(home); roots.push(hb.join(".gemini/antigravity-cli/brain")); roots.push(hb.join(".gemini/antigravity/brain")); }
    let (mut thoughts, mut inputs) = (Vec::new(), Vec::new());
    for tid in threads {
        for r in &roots {
            let ld = r.join(&tid).join(".system_generated/logs");
            let Some(p) = [ld.join("transcript_full.jsonl"), ld.join("transcript.jsonl")].into_iter().find(|c| c.is_file()) else { continue };
            let Ok(mut f) = std::fs::File::open(&p) else { continue };
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len > 1_048_576 { let _ = f.seek(SeekFrom::Start(len - 1_048_576)); }
            let mut prev_at = 0i64;
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let at = v["at"].as_i64().filter(|&n| n > 0).unwrap_or_else(|| parse_iso_ms(&s(&v["created_at"])));
                if s(&v["type"]) == "USER_INPUT" { let raw = s(&v["content"]); let body = raw.split("<USER_REQUEST>").nth(1).and_then(|x| x.split("</USER_REQUEST>").next()).unwrap_or(&raw).trim().to_string(); if !body.is_empty() { inputs.push((tid.clone(), at, short(&body, 1600))); } }
                let th = s(&v["thinking"]);
                if !th.trim().is_empty() { let dur = v["duration_ms"].as_i64().or_else(|| v["thinking_duration_ms"].as_i64()).filter(|&d| d > 0).unwrap_or_else(|| if prev_at > 0 && at > prev_at && at - prev_at <= 600_000 { at - prev_at } else { 0 }); thoughts.push((tid.clone(), at, th, dur)); }
                if at > 0 { prev_at = at; }
            }
            break;
        }
    }
    (thoughts, inputs)
}
fn build_all_traces(hive: &Hive, sc: &Scope, ps: &[Prompt]) -> Vec<Trace> {
    let mut trs: Vec<Trace> = (0..ps.len()).map(|_| Trace::default()).collect();
    if ps.is_empty() { return trs; }
    let shared_rids = compute_shared_rids(sc, ps.len());
    let slot = |at: i64, rid: i64| -> Option<usize> { rid_prompt_slot(ps, &shared_rids, rid, at).or_else(|| ts_slot(ps, at, 2_000)) };
    for r in &sc.logs { if let Some(i) = slot(r["at"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0)) { push_trace_row(hive, sc, &mut trs[i], r); } }
    for (_, at, txt, dur) in collect_agy_transcript(hive, sc).0 { if let Some(i) = slot(at, 0) { add_thinking(&mut trs[i], at, txt, dur); } }
    for ch in &sc.child_subs { if let Some(i) = slot(task_ts(ch), 0) { push_child_sub(&mut trs[i], ch); } }
    trs
}
fn trace_json(prompt_id: &str, mut tr: Trace) -> Value {
    tr.thinking.sort_by_key(|(at, _, _)| *at);
    let thinking: Vec<Value> = tr.thinking.into_iter().map(|(at, text, duration_ms)| json!({"at": at, "text": text, "duration_ms": duration_ms})).collect();
    let subagents: Vec<Value> = tr.sub_ord.into_iter().filter_map(|k| tr.sub_map.remove(&k)).collect();
    json!({"prompt_id": prompt_id, "thinking": thinking, "steps": tr.steps, "subagents": subagents})
}
fn render_timeline(hive: &Hive, sc: &Scope, limit: usize, before_at: i64) -> Value {
    let (ps, mut sub_by_target) = (build_prompts(hive, sc), HashMap::<i64, (String, String)>::new());
    let trs = build_all_traces(hive, sc, &ps);
    let elig: Vec<usize> = ps.iter().enumerate().filter(|(_, p)| before_at <= 0 || p.at < before_at).map(|(i, _)| i).collect();
    let (has_more, slice) = (elig.len() > limit, &elig[elig.len().saturating_sub(limit)..]);
    let next_before_at = slice.first().map(|&i| ps[i].at).unwrap_or(0);
    for ch in &sc.child_subs {
        if s(&ch["status"]) == "working" {
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { clean_sub_name(&s(&ch["agent_name"])) } });
            let bt = ch["backing_task_id"].as_i64().unwrap_or(0);
            let primary = if bt > 0 { Some(bt) } else {
                serde_json::from_str::<Vec<i64>>(&s(&ch["target_tasks"])).ok().and_then(|arr| arr.into_iter().find(|&n| n > 0))
                    .or_else(|| ch["parent_task_id"].as_i64().filter(|&n| n > 0))
            };
            if let Some(tid) = primary { sub_by_target.entry(tid).or_insert((cid.to_string(), nm)); }
        }
    }
    let prompts: Vec<Value> = slice.iter().map(|&i| {
        let (p, tr) = (&ps[i], &trs[i]);
        let tasks: Vec<Value> = p.derived.iter().filter_map(|&ti| sc.derived.get(ti)).map(|t| {
            let (tid, st) = (t["id"].as_i64().unwrap_or(0), s(&t["status"]));
            let unread = st == "done" && t["reviewed_at"].as_i64().unwrap_or(0) == 0 && !s(&t["outcome"]).trim().is_empty();
            let (sid, snm) = sub_by_target.get(&tid).cloned().unwrap_or_default();
            json!({"id": tid, "title": s(&t["title"]), "status": st, "updated": t["updated"].as_i64().unwrap_or_else(|| task_ts(t)), "unread": unread, "active_subagent_id": sid, "active_subagent_name": snm})
        }).collect();
        let replies: Vec<Value> = p.replies.iter().map(|(id, at, text)| json!({"id": id, "at": at, "text": text})).collect();
        let (scnt, ucnt, tcnt, tdur) = (tr.steps.len(), tr.sub_ord.len(), tr.thinking.len(), tr.thinking.iter().map(|(_, _, d)| *d).sum::<i64>());
        json!({"id": p.id, "at": p.at, "text": p.text, "who": p.who, "sender_name": p.sender_name, "sender_project": p.sender_project, "sender_task_id": p.sender_task_id, "followup_task_id": p.followup_task_id, "followup_task_title": p.followup_task_title, "attachments": p.attachments, "tasks": tasks, "replies": replies, "trace_summary": {"steps": scnt, "subagents": ucnt, "thinking": tcnt, "thinking_duration_ms": tdur, "has_trace": scnt + ucnt + tcnt > 0}})
    }).collect();
    json!({"project": sc.project, "task_id": sc.task_id, "has_more": has_more, "next_before_at": next_before_at, "prompts": prompts})
}
