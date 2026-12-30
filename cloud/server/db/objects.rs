//! Pure SQLite CRUD and indexing for structured `objects`, `objects_fts`, events, and stale decision pruning.
use crate::{
    args,
    db::{now, Db},
    domain::clean_ident,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub fn clean_kind(raw: &str) -> Result<String, String> {
    clean_ident(raw, ":", "Give an object kind (1-64 chars, e.g. fact, job_application, meta-extension).")
}

pub fn clean_object_scope(raw: &str) -> String {
    let sc = raw.trim();
    sc.strip_prefix("folder:")
        .map(|f| format!("folder:{}", crate::db::canonical_folder(f)))
        .unwrap_or_else(|| sc.into())
}

fn index_object_fts(db: &Db, id: i64, kind: &str, scope: &str, title: &str, data_json: &str) {
    db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    db.run(
        "insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)",
        args!(kind, id.to_string(), scope, title, data_json),
    );
}

fn object_summary(kind: &str, d: &Value) -> String {
    let hu = |k: &str| k.replace('_', " ");
    if kind == "transcript" { return String::new(); }
    if kind == "calendar_sync" {
        let (ev, rm) = (d["events"].as_array().map(Vec::len).unwrap_or(0), d["reminders"].as_array().map(Vec::len).unwrap_or(0));
        let nxt = d["events"].get(0).or_else(|| d["reminders"].get(0)).and_then(|x| x["title"].as_str()).unwrap_or("").trim();
        let mut s = format!("{ev} upcoming event{} · {rm} open reminder{}", if ev == 1 { "" } else { "s" }, if rm == 1 { "" } else { "s" });
        if !nxt.is_empty() { s.push_str(&format!(" · Next: {}", short(nxt, 60))); }
        return s;
    }
    if kind == "life_pulse" {
        let n = d["events"].as_array().map(Vec::len).unwrap_or(0);
        let last = d["events"].as_array().and_then(|a| a.last()).and_then(|x| x["event"].as_str()).map(hu).unwrap_or_default();
        return if last.is_empty() { format!("{n} activity events") } else { format!("{n} activity events · Latest: {last}") };
    }
    if kind == "action_default" { return crate::memory::action_default_summary(d); }
    let Some(m) = d.as_object() else { return String::new() };
    m.iter()
        .filter(|(k, _)| !matches!(k.as_str(), "at" | "ts" | "updated" | "synced_at" | "target" | "mac_synced" | "cloud_snapshots" | "_origin"))
        .filter_map(|(k, v)| match v {
            Value::String(t) if !t.trim().is_empty() => Some(format!("{}: {}", hu(k), short(t.trim(), 100))),
            Value::Number(n) => Some(format!("{}: {n}", hu(k))),
            Value::Bool(true) => Some(hu(k)),
            Value::Array(a) => Some(format!("{} {}", a.len(), hu(k))),
            Value::Object(o) => Some(format!("{} {}", o.len(), hu(k))),
            _ => None,
        })
        .take(3)
        .collect::<Vec<_>>()
        .join(" · ")
}

fn nudge_action_meta(d: &Value) -> (&'static str, String) {
    match s(&d["action"]).as_str() {
        "focus_rule" => {
            let secs = d["pause_seconds"].as_i64().or_else(|| d["delay_seconds"].as_i64()).unwrap_or(10).clamp(3, 30);
            let sites = d["sites"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .filter(|x| !x.is_empty())
                .unwrap_or_else(|| {
                    let st = s(&d["site"]);
                    if st.is_empty() { "distracting sites".into() } else { st }
                });
            ("Add Focus Rule", format!("Adds {secs}s pause + strips feeds on {sites} (editable in Rules)"))
        }
        "calendar_block" => ("Add to Calendar", "Creates a time block in your Hive calendar".into()),
        "reminder" => ("Add Reminder", "Adds a single-line reminder at that time".into()),
        "task" => ("Start Agent", "Starts a Hive agent to handle this".into()),
        "collapse_notes" => ("Merge Notes", "Combines duplicate notes into one".into()),
        _ => ("Apply", String::new()),
    }
}

pub fn hydrate_object(mut row: Value) -> Value {
    let raw_when = s(&row["when_json"]);
    row["data"] = serde_json::from_str::<Value>(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    row["when"] = if raw_when.trim().is_empty() { Value::Null } else { serde_json::from_str::<Value>(&raw_when).unwrap_or(Value::Null) };
    row["has_view"] = json!(!s(&row["view_html"]).trim().is_empty());
    let kind = s(&row["kind"]);
    row["origin"] = row["data"]["_origin"].clone();
    row["summary"] = json!(object_summary(&kind, &row["data"]));
    if kind == "nudge" {
        let (lbl, sum) = nudge_action_meta(&row["data"]);
        row["action_label"] = json!(lbl);
        row["action_summary"] = json!(sum);
    }
    if let Some(m) = row.as_object_mut() { m.remove("view_html"); }
    row
}

pub fn put_object_db(db: &Db, b: &Value) -> Result<Value, String> {
    save_object_db(db, b["id"].as_i64().filter(|&n| n > 0), b, false, None)
}

pub fn update_object_db(db: &Db, id: i64, b: &Value) -> Result<Value, String> {
    save_object_db(db, Some(id), b, false, None)
}

pub fn save_object_db(db: &Db, existing_id: Option<i64>, b: &Value, trusted: bool, fixed_updated: Option<i64>) -> Result<Value, String> {
    let cur = match existing_id { Some(id) => Some(db.get("select * from objects where id=?", args!(id)).ok_or(format!("No object #{id}."))?), None => None };
    let pick = |k: &str, def: &str| if b.get(k).is_some() { s(&b[k]) } else { cur.as_ref().map(|c| s(&c[k])).unwrap_or_else(|| def.into()) };
    let kind = clean_kind(&pick("kind", ""))?;
    if matches!(kind.as_str(), "instruction_ledger" | "instruction_ledgers" | "instructions" | "task_ledger") { return Err("Refused: track tasks with add_tasks/end_tasks, not Data objects.".into()); }
    if !trusted && (kind == "approval_allow" || cur.as_ref().is_some_and(|c| s(&c["kind"]) == "approval_allow")) { return Err("Refused: approval_allow can only be created by owner approval decisions.".into()); }
    let scope = clean_object_scope(&pick("scope", ""));
    let status = { let st = pick("status", "open"); if st.trim().is_empty() { "open".into() } else { st.trim().to_ascii_lowercase() } };
    let title = short(pick("title", "").trim(), 240);
    let when_json = if b["when"].is_object() { b["when"].to_string() } else { pick("when_json", "").trim().to_string() };
    let check_cmd = pick("check_cmd", "").trim().to_string();
    let mut data_val = if b["data"].is_object() || b["data"].is_array() { b["data"].clone() } else { serde_json::from_str::<Value>(&pick("data_json", "{}")).unwrap_or_else(|_| json!({})) };
    if crate::memory::looks_like_secret(&title, &data_val.to_string()) { return Err("Refused: looks like a secret/token/card; keep credentials in the vault, not objects.".into()); }
    if kind == "life_signal" && existing_id.is_none() {
        if let Some(eid) = crate::memory::find_or_touch_dedup_life_signal(db, &mut data_val) {
            return Ok(hydrate_object(db.get("select * from objects where id=?", args!(eid)).unwrap_or(json!({"id": eid}))));
        }
    }
    if let Some(dm) = data_val.as_object_mut() {
        let prev_o = cur.as_ref().and_then(|c| serde_json::from_str::<Value>(&s(&c["data_json"])).ok()).map(|v| v["_origin"].clone()).unwrap_or(Value::Null);
        if b["_origin_task_id"].as_i64().unwrap_or(0) > 0 || !s(&b["_origin_session"]).is_empty() || !s(&b["source"]).is_empty() || !s(&b["context"]).is_empty() {
            dm.insert("_origin".into(), crate::memory::build_origin(db, b, &prev_o, &title));
        } else if !dm.contains_key("_origin") && prev_o.is_object() {
            dm.insert("_origin".into(), prev_o);
        }
    }
    let (data_json, view_html, t) = (data_val.to_string(), pick("view_html", ""), fixed_updated.unwrap_or_else(now));
    if data_json.len() > 256 * 1024 { return Err("Object JSON data must be under 256 KB.".into()); }
    if view_html.len() > 512 * 1024 { return Err("Object view_html must be under 512 KB.".into()); }
    let id = match existing_id {
        Some(eid) => { db.run("update objects set kind=?, scope=?, status=?, title=?, when_json=?, check_cmd=?, data_json=?, view_html=?, updated=? where id=?", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, eid)); eid }
        None => db.run("insert into objects(kind,scope,status,title,when_json,check_cmd,data_json,view_html,created,updated) values(?,?,?,?,?,?,?,?,?,?)", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, t)),
    };
    index_object_fts(db, id, &kind, &scope, &title, &data_json);
    crate::memory::maybe_sync_life_signal_memory(db, &kind, &data_val, b);
    let saved_row = db.get("select * from objects where id=?", args!(id)).unwrap_or(json!({"id": id}));
    crate::db::embeddings::index_object_row(db, &saved_row);
    db.bump();
    Ok(hydrate_object(saved_row))
}

pub fn delete_object_db(db: &Db, id: i64) -> Result<(), String> {
    if db.get("select id from objects where id=?", args!(id)).is_none() { return Err(format!("No object #{id}.")); }
    db.run("delete from objects where id=?", args!(id));
    db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    let eid = format!("obj:{id}");
    crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_BUG_CLASS, &eid);
    crate::db::embeddings::delete_embedding(db, hive_protocol::embeddings::ENTITY_MEMORY, &eid);
    db.bump();
    Ok(())
}

pub fn list_objects_db(db: &Db, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> {
    let (lim, k, sc, st, q) = (limit.clamp(1, 200), kind.trim(), clean_object_scope(scope), status.trim(), query.trim());
    let rows = if !q.is_empty() {
        let fts = crate::memory::fts_query(q, true);
        if fts.is_empty() { vec![] } else { db.all("select o.* from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and (?2='' or lower(o.kind)=lower(?2)) and (?3='' or lower(o.scope)=lower(?3)) and ((?4='' and o.status not in ('deleted','archived')) or ?4='all' or lower(o.status)=lower(?4)) order by bm25(objects_fts), o.updated desc limit ?5", args!(fts, k, sc, st, lim)) }
    } else {
        db.all("select * from objects where (?1='' or lower(kind)=lower(?1)) and (?2='' or lower(scope)=lower(?2)) and ((?3='' and status not in ('deleted','archived')) or ?3='all' or lower(status)=lower(?3)) order by updated desc, id desc limit ?4", args!(k, sc, st, lim))
    };
    rows.into_iter().map(hydrate_object).collect()
}

pub fn object_kinds_summary_db(db: &Db) -> Vec<Value> {
    db.all("select kind, count(*) as count, max(updated) as updated from objects where status not in ('deleted','archived') and kind not in ('hive_event','manager_decision','approval_allow','clarification_trajectory','index_life_config') group by kind order by updated desc limit 50", &[])
}

pub fn emit_event_db(db: &Db, kind: &str, scope: &str, ref_id: i64, summary: &str) {
    let ts = now();
    let data = json!({"event_kind": kind, "ref_id": ref_id, "summary": short(summary, 240), "at": ts});
    db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'open',?,?,?,?)", args!(scope.trim(), short(&format!("{kind}: {summary}"), 120), data.to_string(), ts, ts));
    db.run("delete from objects where kind='hive_event' and id not in (select id from objects where kind='hive_event' order by id desc limit 200)", &[]);
}

fn item_active_db(db: &Db, itype: &str, id: i64) -> bool {
    id <= 0 || if itype == "memory" {
        db.get("select 1 from memory where id=? and coalesce(archived_at,0)=0", args!(id)).is_some()
    } else {
        db.get("select 1 from rules where id=? and active=1", args!(id)).is_some()
    }
}

pub fn norm_decision_title(t: &str) -> String {
    t.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !(w.is_empty() || matches!(*w, "rule" | "rules") || w.chars().all(|c| c.is_ascii_digit()) || (w.starts_with('r') && w.len() > 1 && w[1..].chars().all(|c| c.is_ascii_digit()))))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn prune_stale_decisions_db(db: &Db) -> usize {
    let (ts, mut pruned, mut seen_keys, mut seen_titles, mut seen_prop) = (now(), 0usize, BTreeSet::<String>::new(), BTreeSet::<String>::new(), Vec::<(String, String)>::new());
    for r in db.all("select id, title, created, updated, data_json from objects where kind='manager_decision' and status='open' order by id desc", &[]) {
        let (id, title, created, updated) = (r["id"].as_i64().unwrap_or(0), s(&r["title"]), r["created"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0));
        let mut d = serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let (itype, a, b, dk, dkey) = (s(&d["item_type"]), d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["decision_kind"]), s(&d["dedup_key"]).trim().to_ascii_lowercase());
        let scoped = dk == "rule_scope" && a > 0 && db.get("select scope from rules where id=? and active=1", args!(a)).is_some_and(|x| !s(&x["scope"]).trim().is_empty());
        let (age_at, nt, pscope, ptext) = (if updated > 0 { updated } else { created }, norm_decision_title(&title), s(&d["proposed_scope"]), s(&d["proposed_text"]));
        let is_dup = (!dkey.is_empty() && !seen_keys.insert(dkey.clone())) || (!nt.is_empty() && !seen_titles.insert(nt)) || (dk == "proposed_rule" && !ptext.trim().is_empty() && seen_prop.iter().any(|(sc, tx)| sc.eq_ignore_ascii_case(&pscope) && crate::db::rules_ops::is_duplicate_rule(tx, &ptext)));
        let choice = if (a > 0 && a == b) || !item_active_db(db, &itype, a) || !item_active_db(db, &itype, b) || scoped { Some("auto_pruned") }
            else if title.trim().starts_with("Overrun check:") || title.trim().starts_with("Recurring overruns") || dkey.starts_with("overrun_pattern:") { Some("auto_pruned_overrun") }
            else if age_at > 0 && ts.saturating_sub(age_at) > 14 * 86_400_000 { Some("auto_expired_14d") }
            else if is_dup { Some("auto_pruned_dup") } else { None };
        if let Some(ch) = choice {
            d["choice"] = json!(ch);
            db.run("update objects set status='dismissed', data_json=?, updated=? where id=?", args!(d.to_string(), ts, id));
            pruned += 1;
        } else if dk == "proposed_rule" && !ptext.trim().is_empty() {
            seen_prop.push((pscope, ptext));
        }
    }
    pruned
}
