use super::redaction::meta_obj;
use crate::db::{now, Db};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

pub fn task_origin_info(db: &Db, task_id: i64) -> Option<(String, String, String)> {
    if task_id <= 0 { return None; }
    let r = db.get("select t.title, t.quote, t.project, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' order by ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(task_id))?;
    let st = hive_protocol::derive_session_title(&{ let x = s(&r["session_title"]); if x.trim().is_empty() { s(&r["title"]) } else { x } }, &s(&r["project"]));
    let base = { let q = s(&r["quote"]); if !q.trim().is_empty() && q.trim() != "Imported session" { q } else { s(&r["title"]) } };
    let ctx = short(base.lines().next().unwrap_or(&base).trim(), 200);
    let src = { let p = s(&r["project"]); if !p.is_empty() { format!("Project: {p}") } else { s(&r["agent_name"]) } };
    Some((short(st.trim(), 140), src, ctx))
}

pub fn build_origin(db: &Db, a: &Value, prev: &Value, _fallback_text: &str) -> Value {
    let prev_o = if prev.is_object() { prev } else { &Value::Null };
    let mut tid = a["_origin_task_id"].as_i64().unwrap_or(0);
    if tid <= 0 && !s(&a["_origin_session"]).trim().is_empty() {
        tid = db.get("select t.id from tasks t join agents a on a.id=t.agent_id where a.name=? order by t.updated desc, t.id desc limit 1", args!(s(&a["_origin_session"]).trim()))
            .and_then(|r| r["id"].as_i64()).unwrap_or(0);
    }
    if tid <= 0 { tid = prev_o["task_id"].as_i64().unwrap_or(0); }
    let tinfo = task_origin_info(db, tid);
    let session_title = tinfo.as_ref().map(|x| x.0.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| s(&prev_o["session_title"]));
    let source = [short(s(&a["source"]).trim(), 160), s(&prev_o["source"]), tinfo.as_ref().map(|x| x.1.clone()).unwrap_or_default()]
        .into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let context = [short(s(&a["context"]).trim(), 240), tinfo.as_ref().map(|x| x.2.clone()).unwrap_or_default(), s(&prev_o["context"])]
        .into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    json!({"task_id": tid, "session_title": session_title, "source": source, "context": context, "recorded_at": now()})
}

fn match_task_for_timestamp(db: &Db, ts: i64, terms: &[String]) -> Option<(i64, String, String, String)> {
    let kws: Vec<String> = terms.iter().flat_map(|t| t.split(|c: char| !c.is_ascii_alphanumeric()))
        .map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).take(12).collect();
    if ts > 0 {
        let logs = db.all("select task_id, text, at from log where task_id>0 and at between ?1 and ?2 order by abs(at - ?3) limit 40", args!(ts - 600_000, ts + 120_000, ts));
        let mut best: Option<(usize, i64, String)> = None;
        for l in &logs {
            let (tid, lt) = (l["task_id"].as_i64().unwrap_or(0), s(&l["text"]).to_ascii_lowercase());
            let sc = kws.iter().filter(|k| lt.contains(k.as_str())).count();
            if best.as_ref().is_none_or(|b| sc > b.0) { best = Some((sc, tid, short(s(&l["text"]).lines().next().unwrap_or("").trim(), 180))); }
        }
        if let Some((sc, tid, snip)) = best {
            if sc > 0 || logs.first().is_some_and(|l| (l["at"].as_i64().unwrap_or(0) - ts).abs() <= 180_000) {
                if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, if !ctx.is_empty() { ctx } else { snip })); }
            }
        }
        let tasks = db.all("select id, title, quote, outcome from tasks where coalesce(quote,'')!='Imported session' and status!='dropped' and at <= ?1 + 60000 and coalesce(nullif(updated,0), at) >= ?1 - 900000 order by abs(coalesce(nullif(updated,0), at) - ?1) limit 12", args!(ts));
        if let Some((_, tid)) = tasks.iter().map(|t| {
            let blob = format!("{} {} {}", s(&t["title"]), s(&t["quote"]), s(&t["outcome"])).to_ascii_lowercase();
            (kws.iter().filter(|k| blob.contains(k.as_str())).count(), t["id"].as_i64().unwrap_or(0))
        }).max_by_key(|x| x.0) {
            if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, ctx)); }
        }
    }
    for kw in kws.iter().take(4) {
        if let Some(tid) = db.get("select id from tasks where coalesce(quote,'')!='Imported session' and status!='dropped' and (lower(title) like ?1 or lower(quote) like ?1 or lower(coalesce(outcome,'')) like ?1) order by updated desc limit 1", args!(format!("%{kw}%"))).and_then(|r| r["id"].as_i64()) {
            if let Some((st, src, ctx)) = task_origin_info(db, tid) { return Some((tid, st, src, ctx)); }
        }
    }
    None
}

pub fn backfill_origins(db: &Db) -> Value {
    let (mut mem_upd, mut obj_upd) = (0usize, 0usize);
    let mems = db.all("select * from memory where not (tier='profile' and key='chat.selection')", &[]);
    for r in &mems {
        let mut m = meta_obj(r);
        let (cur, key, title, val, upd) = (&m["_origin"].clone(), s(&r["key"]), s(&r["title"]), s(&r["value"]), r["updated"].as_i64().unwrap_or(0));
        let mut dirty = false;
        if s(&r["tier"]) == "profile" && m["category"].as_str().unwrap_or("").trim().is_empty() {
            if !m.is_object() { m = json!({}); }
            m["category"] = json!("general");
            dirty = true;
        }
        if !(cur["task_id"].as_i64().unwrap_or(0) > 0 && (!s(&cur["source"]).is_empty() || !s(&cur["session_title"]).is_empty())) {
            let hint = s(&m["email"]);
            let matched = if cur["task_id"].as_i64().unwrap_or(0) > 0 { task_origin_info(db, cur["task_id"].as_i64().unwrap_or(0)).map(|(st, sr, cx)| (cur["task_id"].as_i64().unwrap_or(0), st, sr, cx)) } else { match_task_for_timestamp(db, upd, &[key, title, val]) };
            let (tid, st, m_src, m_ctx) = matched.unwrap_or((0, String::new(), String::new(), String::new()));
            let src = [s(&cur["source"]), hint, m_src, st.clone(), "Saved owner memory".into()].into_iter().find(|x| !x.is_empty()).unwrap();
            let ctx = [s(&cur["context"]), m_ctx, format!("Recorded in Hive {} memory", s(&r["tier"]))].into_iter().find(|x| !x.is_empty()).unwrap();
            let origin = json!({"task_id": tid, "session_title": if !s(&cur["session_title"]).is_empty() { s(&cur["session_title"]) } else { st }, "source": src, "context": ctx, "recorded_at": if upd > 0 { upd } else { now() }});
            if cur != &origin { if !m.is_object() { m = json!({}); } m["_origin"] = origin; dirty = true; }
        }
        if dirty { db.run("update memory set meta=? where id=?", args!(m.to_string(), r["id"].clone())); mem_upd += 1; }
    }
    let objs = db.all("select id, kind, title, data_json, created, updated from objects where kind!='approval_allow'", &[]);
    for r in &objs {
        let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let Some(dm) = d.as_object() else { continue };
        let cur = dm.get("_origin").cloned().unwrap_or(Value::Null);
        let (kind, title, ts) = (s(&r["kind"]), s(&r["title"]), r["created"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| r["updated"].as_i64().unwrap_or(0)));
        if !s(&cur["source"]).is_empty() && (cur["task_id"].as_i64().unwrap_or(0) > 0 || matches!(kind.as_str(), "calendar_sync" | "life_pulse" | "transcript" | "note" | "intent_audit" | "calendar_pending")) { continue; }
        let (mut tid, mut st, mut src, mut ctx) = (cur["task_id"].as_i64().filter(|&x| x > 0).unwrap_or_else(|| d["task_id"].as_i64().unwrap_or(0)), s(&cur["session_title"]), s(&cur["source"]), s(&cur["context"]));
        let native = match kind.as_str() {
            "calendar_sync" => Some(("Apple Calendar & Reminders", "Automatic macOS EventKit overlay sync")),
            "life_pulse" => Some(("Hive Desktop", "Passive wake, sleep, and app session signals")),
            "transcript" => Some(("Hive Voice Dictation", "Recorded via quick voice dictation")),
            "intent_audit" => Some(("Codebase Audit", "Deterministic repository intent scan")),
            "calendar_pending" => Some(("Hive Reflect", "Queued calendar/reminder action awaiting Mac sync")),
            "note" => Some((if !s(&d["url"]).is_empty() { "Browser Clip" } else { "Hive Ideas / Notes" }, if !s(&d["url"]).is_empty() { "Clipped from browser extension into Ideas" } else { "Written directly in Ideas / Notes" })),
            _ => None,
        };
        if let Some((ns, nc)) = native {
            if src.is_empty() { src = if kind == "note" && !s(&d["url"]).is_empty() { s(&d["url"]) } else if kind == "intent_audit" && !s(&d["folder"]).is_empty() { s(&d["folder"]) } else { ns.into() }; }
            if ctx.is_empty() { ctx = nc.into(); }
            if tid > 0 && st.is_empty() { if let Some((t_st, _, _)) = task_origin_info(db, tid) { st = t_st; } }
        } else {
            let matched = if tid > 0 { task_origin_info(db, tid).map(|(a, b, c)| (tid, a, b, c)) } else { match_task_for_timestamp(db, ts, &[title.clone(), kind.clone(), s(&d["why"]), s(&d["text"])]) };
            if let Some((mtid, mst, msrc, mctx)) = matched {
                tid = mtid;
                if st.is_empty() { st = mst; }
                if src.is_empty() { src = if !msrc.is_empty() { msrc } else { st.clone() }; }
                if ctx.is_empty() { ctx = mctx; }
            }
            if src.is_empty() { src = if kind == "nudge" { "Hive Reflect".into() } else { format!("Hive {kind}") }; }
            if ctx.is_empty() { ctx = if kind == "nudge" { "Suggested by Reflect over notes & rhythm".into() } else { short(&title, 180) }; }
        }
        let origin = json!({"task_id": tid, "session_title": st, "source": src, "context": ctx, "recorded_at": if ts > 0 { ts } else { now() }});
        if cur != origin {
            d["_origin"] = origin;
            db.run("update objects set data_json=? where id=?", args!(d.to_string(), r["id"].clone()));
            obj_upd += 1;
        }
    }
    json!({"memory_updated": mem_upd, "objects_updated": obj_upd, "total_memory": mems.len(), "total_objects": objs.len()})
}
