//! Shared helpers for resolving transfer targets, summarizing handoff context, and cascading subagents.

use super::clear_lease_hard;
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn new_uuid_v4() -> String {
    let h = crate::api::random(16);
    if h.len() < 32 { return format!("hive-{}", now()); }
    format!("{}-{}-4{}-{:02x}{}-{}", &h[0..8], &h[8..12], &h[13..16], (u8::from_str_radix(&h[16..18], 16).unwrap_or(0x80) & 0x3f) | 0x80, &h[18..20], &h[20..32])
}

pub(super) fn norm_harness(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "antigravity" | "agy" => Some("antigravity"),
        "claude" | "claude-code" | "claude_code" => Some("claude"),
        "codex" => Some("codex"),
        _ => None,
    }
}

pub(super) fn extract_uuid(a: &str, b: &str) -> Option<String> {
    [a, b].into_iter().find_map(|c| {
        let (p, r) = c.trim().split_once(':')?;
        let sid = r.trim();
        (matches!(p.to_ascii_lowercase().as_str(), "antigravity" | "claude" | "codex" | "cursor" | "gemini")
            && !sid.is_empty() && sid.len() <= 96
            && sid.bytes().all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_')))
            .then(|| sid.to_string())
    })
}

pub(super) fn counts(hive: &Hive, aid: i64, tid: i64) -> (i64, i64) {
    (
        hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0),
        hive.db.get("select count(*) as n from log where agent_id=? or task_id=?", args!(aid, tid)).and_then(|r| r["n"].as_i64()).unwrap_or(0),
    )
}

pub(super) fn resolve_target(hive: &Hive, raw_id: &str, b: &Value) -> Result<(i64, i64), String> {
    let raw = raw_id.trim();
    if let Some(n) = raw.parse::<i64>().ok().filter(|&n| n > 0) {
        if let Some(t) = hive.db.get("select id, coalesce(agent_id,0) as aid from tasks where id=?", args!(n)) {
            return Ok((t["aid"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(n)));
        }
        if let Some(a) = hive.db.get("select id, coalesce(task_id,0) as tid from agents where id=?", args!(n)) {
            let aid = a["id"].as_i64().unwrap_or(n);
            return Ok((aid, a["tid"].as_i64().filter(|&x| x > 0).or_else(|| hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id desc limit 1", args!(aid)).and_then(|r| r["id"].as_i64())).unwrap_or(0)));
        }
    }
    if let Some(aid) = b["agent_id"].as_i64().filter(|&n| n > 0) {
        if let Some(a) = hive.db.get("select id, coalesce(task_id,0) as tid from agents where id=?", args!(aid)) {
            return Ok((aid, a["tid"].as_i64().unwrap_or(0)));
        }
    }
    if !raw.is_empty() {
        let (ra, bare) = crate::ops::session_args(raw);
        let sql = format!("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status!='dropped' order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1), coalesce(a.task_id,0)) as tid from agents a where {} order by a.id desc limit 1", crate::ops::SESSION_NAME_SQL);
        if let Some(r) = hive.db.get(&sql, args!(ra, bare)) {
            return Ok((r["id"].as_i64().unwrap_or(0), r["tid"].as_i64().unwrap_or(0)));
        }
    }
    Err("Session not found.".into())
}

pub(super) fn session_meta(hive: &Hive, aid: i64, tid: i64, req_folder: &str) -> (String, String, String) {
    let (mut folder, mut proj, mut orig) = (crate::db::canonical_folder(req_folder), String::new(), String::new());
    for r in hive.db.all("select t.project, r.context from tasks t left join requests r on r.id=t.request_id where (?1>0 and t.agent_id=?1) or t.id=?2 order by case when t.id=?2 then 0 else 1 end, t.id desc limit 12", args!(aid, tid)) {
        if proj.is_empty() { let p = s(&r["project"]).trim().to_string(); if !p.is_empty() { proj = p; } }
        if let Ok(ctx) = serde_json::from_str::<Value>(&s(&r["context"])) {
            if folder.is_empty() { let f = crate::db::canonical_folder(&s(&ctx["folder"])); if !f.is_empty() { folder = f; } }
            if orig.is_empty() { let o = s(&ctx["original_external_agent"]).trim().to_string(); if !o.is_empty() { orig = o; } }
        }
    }
    if folder.is_empty() && !proj.is_empty() {
        if let Some(p) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(proj.clone())) {
            folder = crate::db::canonical_folder(&s(&p["path"]));
        }
    }
    if proj.is_empty() && !folder.is_empty() { proj = ops::resolve_project(hive, &folder, ""); }
    if !proj.is_empty() {
        let canon = crate::hive::project_lead::canonical_project_slug(hive, &proj);
        if !canon.is_empty() { proj = canon; }
    }
    (folder, proj, orig)
}

pub(super) fn handoff_summary(hive: &Hive, aid: i64, tid: i64, header: &str, pending: &[String]) -> String {
    let mut out = format!("{header}\n");
    let tasks = hive.db.all("select id, status, title, substr(coalesce(nullif(outcome,''),nullif(need,''),progress,''),1,200) as note from tasks where ((?1>0 and agent_id=?1) or id=?2) and status!='dropped' and coalesce(quote,'')!='Imported session' order by id asc", args!(aid, tid));
    let fmt = |t: &Value| { let n = s(&t["note"]).replace('\n', " "); format!("- #{} [{}] {}{}\n", t["id"], s(&t["status"]), short(s(&t["title"]).trim(), 120), if n.trim().is_empty() { String::new() } else { format!(" — {}", short(n.trim(), 160)) }) };
    let (open, done): (Vec<_>, Vec<_>) = tasks.iter().partition(|t| s(&t["status"]) != "done");
    if !open.is_empty() { out += "\nOpen / active tasks:\n"; for t in open.iter().take(12) { out += &fmt(t); } }
    if !done.is_empty() { out += "\nRecently completed tasks:\n"; for t in done.iter().rev().take(8).rev() { out += &fmt(t); } }
    let mut logs = hive.db.all("select who, text from log where (agent_id=? or task_id=?) and who in ('owner','agent','done','needs you') order by id desc limit 6", args!(aid, tid));
    logs.reverse();
    if !logs.is_empty() { out += "\nRecent conversation:\n"; for l in &logs { let t = s(&l["text"]).replace('\n', " "); if !t.trim().is_empty() { out += &format!("- {}: {}\n", s(&l["who"]), short(t.trim(), 240)); } } }
    if !pending.is_empty() { out += "\nPending messages received during transfer:\n"; for m in pending { out += &format!("- {}\n", short(m.trim(), 400)); } }
    out
}

pub(super) fn cascade_subagents_to_hive_cloud(
    hive: &Arc<Hive>,
    aid: i64,
    tid: i64,
    (wk, prov, mdl, eff): (&str, &str, &str, &str),
    edit_dev: &str,
    ts: i64,
) -> usize {
    let children = hive.non_done_child_subagents(tid, aid, true);
    let mut moved = 0usize;
    for ch in &children {
        let (ctid, crid, caid) = (ch["id"].as_i64().unwrap_or(0), ch["request_id"].as_i64().unwrap_or(0), ch["agent_id"].as_i64().unwrap_or(0));
        if ctid <= 0 { continue; }
        let mut cnodes = crate::hive::list(&ch["nodes"]);
        if !cnodes.iter().any(|n| n == "vm") { cnodes.insert(0, "vm".into()); }
        if !edit_dev.is_empty() && !cnodes.iter().any(|n| n == edit_dev) { cnodes.push(edit_dev.to_string()); }
        let cnj = json!(cnodes).to_string();
        let is_ext = s(&ch["agent_role"]) == "external" || s(&ch["agent_kind"]) == "claude" || s(&ch["mode"]) == "external";
        if is_ext {
            if caid > 0 {
                hive.kill_running(caid);
                clear_lease_hard(hive, caid);
                hive.bump_runner_epoch(caid);
                hive.db.run("update agents set role='subagent', kind=?, model=case when trim(coalesce(model,''))='' then ? else model end, effort=case when trim(coalesce(effort,''))='' then ? else effort end, thread=NULL, tools='', updated=? where id=?", args!(wk, mdl, eff, ts, caid));
            }
            hive.db.run("update tasks set mode='direct', provider=?, model=case when trim(coalesce(model,''))='' then ? else model end, effort=case when trim(coalesce(effort,''))='' then ? else effort end, nodes=?, updated=? where id=?", args!(prov, mdl, eff, cnj, ts, ctid));
        } else {
            hive.db.run("update tasks set nodes=?, updated=? where id=?", args!(cnj, ts, ctid));
        }
        if crid > 0 {
            if let Some(rrow) = hive.db.get("select context from requests where id=?", args!(crid)) {
                let mut ctx: Value = serde_json::from_str(&s(&rrow["context"])).unwrap_or_else(|_| json!({}));
                if !ctx.is_object() { ctx = json!({}); }
                if let Some(m) = ctx.as_object_mut() {
                    m.insert("execution_target".into(), json!("vm"));
                    m.insert("edit_on_device".into(), json!(edit_dev));
                    m.insert("transferred_to".into(), json!("hive"));
                    m.insert("transferred_at".into(), json!(ts));
                }
                hive.db.run("update requests set agent='', context=? where id=?", args!(ctx.to_string(), crid));
            }
        }
        hive.log(caid, ctid, 0, "hive", "Moved subagent to 24/7 Cloud VM with parent session.");
        moved += 1;
    }
    moved
}

pub(super) fn preserve_session_title(hive: &Hive, aid: i64, tid: i64, proj: &str, ts: i64) {
    if aid <= 0 { return; }
    let existing = hive.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid)).map(|r| s(&r["st"])).unwrap_or_default();
    if !existing.trim().is_empty() { return; }
    let raw_title = hive.db.get(
        "select title from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status!='dropped' and title is not null and trim(title)!='' order by case when lower(trim(title)) not like 'acknowledge server-restart%' and lower(trim(title)) not like 'acknowledge restart%' then 0 else 1 end, case when title not like '%??%' and substr(trim(title),-1)!='?' then 0 else 1 end, coalesce(nullif(at,0), id) asc, id asc limit 1",
        args!(aid),
    ).or_else(|| (tid > 0).then(|| hive.db.get("select title from tasks where id=?", args!(tid))).flatten())
        .map(|r| s(&r["title"])).unwrap_or_default();
    if raw_title.trim().is_empty() { return; }
    let task_count = hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid))
        .and_then(|r| r["n"].as_i64()).unwrap_or(1);
    let p_lbl = if proj.trim().is_empty() { String::new() } else {
        hive.db.get("select title from projects where lower(slug)=lower(?)", args!(proj)).map(|r| s(&r["title"])).unwrap_or_default()
    };
    let canon = crate::hive::session_naming::resolve_agent_session_title("", &raw_title, proj, &p_lbl, task_count);
    if !canon.trim().is_empty() && canon != "Agent Session" {
        hive.db.run("update agents set session_title=?, updated=? where id=? and trim(coalesce(session_title,''))=''", args!(canon, ts, aid));
    }
}
