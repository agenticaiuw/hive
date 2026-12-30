//! Structured clarification field normalization, storage, lookup, and resolution helpers.

use super::policies::has_pending_approval;
use crate::hive::ops::put_object;
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

fn parse_clarify_options(raw: &Value, _need: &str) -> Vec<Value> {
    raw.as_array().into_iter().flatten().filter_map(|o| {
        if let Some(txt) = o.as_str().map(str::trim).filter(|t| !t.is_empty()) {
            return Some(json!({"label": short(txt, 180), "detail": "", "recommended": false}));
        }
        let lbl = s(&o["label"]);
        (!lbl.trim().is_empty()).then(|| json!({
            "label": short(lbl.trim(), 180),
            "detail": short(s(&o["detail"]).trim(), 600),
            "recommended": o["recommended"] == true,
            "preference_key": s(&o["preference_key"]).trim(),
            "preference_value": s(&o["preference_value"]).trim()
        }))
    }).take(5).collect()
}

pub(super) fn format_field_answer(kind: &str, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "Yes".into() } else { "No".into() },
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(|x| format_field_answer("", x)).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "),
        Value::String(txt) => match (matches!(kind, "toggle" | "confirm"), txt.trim().to_ascii_lowercase().as_str()) {
            (true, "true" | "yes" | "on" | "1") => "Yes".into(),
            (true, "false" | "no" | "off" | "0") => "No".into(),
            _ => txt.trim().into(),
        },
        Value::Object(_) => v.to_string(),
    }
}

pub fn normalize_clarify_fields(raw: &Value) -> Result<Vec<Value>, String> {
    if raw.is_null() { return Ok(vec![]); }
    let arr = raw.as_array().ok_or("`fields` must be an array of structured field objects.")?;
    if arr.len() > 24 { return Err("At most 24 structured `fields` are allowed per clarification.".into()); }
    let (mut out, mut seen) = (Vec::with_capacity(arr.len()), std::collections::HashSet::new());
    for (idx, f) in arr.iter().enumerate() {
        let label = s(&f["label"]).trim().to_string();
        if !f.is_object() || label.is_empty() { return Err("Each entry in `fields` must be an object with a non-empty `label`.".into()); }
        let opts: Vec<Value> = f["options"].as_array().into_iter().flatten().take(20).filter_map(|o| {
            let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if lbl.is_empty() { return None; }
            let (det, tr) = (s(&o["detail"]).trim().to_string(), s(&o["tradeoff"]).trim().to_string());
            let detail = if det.is_empty() { tr } else if tr.is_empty() { det } else { format!("{det} — {tr}") };
            Some(json!({"label": short(lbl, 180), "detail": short(&detail, 600), "recommended": o["recommended"] == true}))
        }).collect();
        let rk = { let k = s(&f["kind"]); if !k.trim().is_empty() { k } else { s(&f["type"]) } }.trim().to_ascii_lowercase();
        let kind = match rk.as_str() {
            "choice" | "select" | "radio" => "choice", "multi" | "multiselect" | "multi_choice" => "multi",
            "text" | "input" | "string" | "url" | "email" => "text", "textarea" | "long_text" | "draft" => "textarea",
            "toggle" | "bool" | "boolean" | "switch" => "toggle", "confirm" | "checkbox" => "confirm",
            "" => if !opts.is_empty() { "choice" } else if f["default"].is_boolean() { "toggle" } else { "text" },
            other => return Err(format!("Unsupported field kind '{other}' for field '{label}' (use choice, text, toggle, confirm, multi, or textarea).")),
        };
        if matches!(kind, "choice" | "multi") && opts.is_empty() { return Err(format!("Field '{label}' (kind='{kind}') requires at least one option in `options`.")); }
        let src_id = { let r = s(&f["id"]); if r.trim().is_empty() { label.clone() } else { r } };
        let (mut slug, mut sep) = (String::new(), false);
        for ch in src_id.trim().chars() {
            if ch.is_ascii_alphanumeric() { slug.push(ch.to_ascii_lowercase()); sep = false; }
            else if !slug.is_empty() && !sep { slug.push(if ch == '-' { '-' } else { '_' }); sep = true; }
        }
        let base_id = { let c = slug.trim_matches(|c| c == '_' || c == '-'); if c.is_empty() { format!("field_{}", idx + 1) } else { short(c, 64) } };
        let (mut fid, mut suf) = (base_id.clone(), 2usize);
        while !seen.insert(fid.clone()) { fid = format!("{base_id}_{suf}"); suf += 1; }
        let mut def_val = match f.get("default").or_else(|| f.get("value")) {
            Some(Value::String(t)) => short(t.trim(), 8_000),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::trim).filter(|t| !t.is_empty())).collect::<Vec<_>>().join(", "),
            _ => String::new(),
        };
        if def_val.is_empty() && kind == "choice" {
            if let Some(rec) = opts.iter().find(|o| o["recommended"] == true) { def_val = s(&rec["label"]); }
        } else if def_val.is_empty() && kind == "multi" {
            def_val = opts.iter().filter(|o| o["recommended"] == true).map(|o| s(&o["label"])).collect::<Vec<_>>().join(", ");
        }
        out.push(json!({"id": fid, "label": short(&label, 240), "kind": kind, "options": opts, "default": def_val, "placeholder": short(s(&f["placeholder"]).trim(), 240), "hint": short(s(&f["hint"]).trim(), 400), "required": f["required"].as_bool().unwrap_or(false)}));
    }
    Ok(out)
}

pub(super) fn open_clarify_row(hive: &Hive, task_id: i64) -> Option<Value> {
    if task_id <= 0 { return None; }
    hive.db.get("select id, title, data_json from objects where kind='clarification_trajectory' and scope=? and status='open' order by id desc limit 1", args!(format!("task:{task_id}")))
}

pub fn resolve_open_clarifications(hive: &Hive, task_id: i64, agent_id: i64, reason: &str) {
    let ts = now();
    let why = short(reason.trim(), 120);
    let preserve_structured = if why == "owner_reply" {
        " and coalesce(json_extract(data_json,'$.non_blocking'),0)!=1 and coalesce(json_array_length(json_extract(data_json,'$.options')),0)=0 and coalesce(json_array_length(json_extract(data_json,'$.fields')),0)=0"
    } else { "" };
    if task_id > 0 {
        let scope = format!("task:{task_id}");
        hive.db.run(
            &format!("update objects set status='resolved', data_json=case when json_valid(data_json) then json_set(data_json, '$.resolved_reason', ?, '$.resolved_at', ?) else data_json end, updated=? where kind='clarification_trajectory' and scope=? and status='open'{preserve_structured}"),
            args!(why.clone(), ts, ts, scope),
        );
    }
    if agent_id > 0 {
        hive.db.run(
            &format!("update objects set status='resolved', data_json=case when json_valid(data_json) then json_set(data_json, '$.resolved_reason', ?, '$.resolved_at', ?) else data_json end, updated=? where kind='clarification_trajectory' and status='open' and coalesce(json_extract(data_json,'$.non_blocking'),0)!=1 and scope in (select 'task:' || id from tasks where agent_id=? and status!='needs'){preserve_structured}"),
            args!(why, ts, ts, agent_id),
        );
    }
}

pub fn open_clarify_for(hive: &Hive, task_id: i64) -> Value {
    if task_id <= 0 { return Value::Null; }
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
    if has_pending_approval(hive, aid, task_id) { return Value::Null; }
    if let Some(row) = open_clarify_row(hive, task_id) {
        let d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
        let (has_opts, has_fields) = (d["options"].as_array().is_some_and(|a| !a.is_empty()), d["fields"].as_array().is_some_and(|a| !a.is_empty()));
        if has_opts || has_fields {
            let full_q = { let q = s(&d["question"]); if !q.trim().is_empty() { q } else { s(&row["title"]) } };
            let mut out = json!({"id": row["id"], "task_id": d["task_id"].as_i64().unwrap_or(task_id), "question": full_q, "why": s(&d["why"]), "options": if has_opts { d["options"].clone() } else { json!([]) }});
            if has_fields { out["fields"] = d["fields"].clone(); }
            if d["non_blocking"] == true { out["non_blocking"] = json!(true); }
            return out;
        }
    }
    Value::Null
}

pub fn batch_open_non_blocking_followups(hive: &Hive) -> std::collections::HashMap<i64, Value> {
    let mut out = std::collections::HashMap::new();
    for row in hive.db.all("select id, scope, title, data_json from objects where kind='clarification_trajectory' and status='open' and json_extract(data_json,'$.non_blocking')=1 order by id desc limit 200", &[]) {
        let tid = s(&row["scope"]).strip_prefix("task:").and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        if tid <= 0 || out.contains_key(&tid) { continue; }
        let d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
        let (has_opts, has_fields) = (d["options"].as_array().is_some_and(|a| !a.is_empty()), d["fields"].as_array().is_some_and(|a| !a.is_empty()));
        if !has_opts && !has_fields { continue; }
        let full_q = { let q = s(&d["question"]); if !q.trim().is_empty() { q } else { s(&row["title"]) } };
        let mut val = json!({"id": row["id"], "task_id": d["task_id"].as_i64().unwrap_or(tid), "question": full_q, "why": s(&d["why"]), "options": if has_opts { d["options"].clone() } else { json!([]) }, "non_blocking": true});
        if has_fields { val["fields"] = d["fields"].clone(); }
        out.insert(tid, val);
    }
    out
}

pub fn save_clarification(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value) {
    save_clarification_with_fields(hive, task_id, why, need, options, &Value::Null);
}

pub fn save_clarification_with_fields(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value, fields: &Value) {
    save_clarification_opts(hive, task_id, why, need, options, fields, false);
}

pub fn save_followup_clarification(hive: &Hive, task_id: i64, why: &str, question: &str, options: &Value, fields: &Value) {
    save_clarification_opts(hive, task_id, why, question, options, fields, true);
}

fn save_clarification_opts(hive: &Hive, task_id: i64, why: &str, need: &str, options: &Value, fields: &Value, non_blocking: bool) {
    let (opts, flds) = (parse_clarify_options(options, need), normalize_clarify_fields(fields).unwrap_or_default());
    if task_id <= 0 || (opts.is_empty() && flds.is_empty()) { return; }
    let (ts, scope) = (now(), format!("task:{task_id}"));
    let mut data = json!({"task_id": task_id, "why": short(why.trim(), 400), "question": short(need.trim(), 600), "options": opts});
    if !flds.is_empty() { data["fields"] = json!(flds); }
    if non_blocking { data["non_blocking"] = json!(true); }
    if let Some(ex) = open_clarify_row(hive, task_id) {
        if let Ok(prev) = serde_json::from_str::<Value>(&s(&ex["data_json"])) {
            if prev["task_id"] == data["task_id"] && prev["why"] == data["why"] && prev["question"] == data["question"] && prev["options"] == data["options"] && prev.get("fields") == data.get("fields") && prev["non_blocking"] == data["non_blocking"] {
                return;
            }
        }
    }
    hive.db.run("update objects set status='superseded', updated=? where kind='clarification_trajectory' and scope=? and status='open'", args!(ts, &scope));
    let _ = put_object(hive, &json!({"kind": "clarification_trajectory", "scope": scope, "status": "open", "title": short(need.trim(), 160), "data": data}));
}
