use super::stream::{text_of, usage_obj};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

pub fn parse_json_text(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) { return Ok(v); }
    let (mut fenced, mut p) = (None, 0usize);
    while let Some(rel) = t[p..].find("```") {
        let rest = &t[p + rel + 3..];
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        let (inside, next) = match body.find("```") {
            Some(c) => (body[..c].trim(), (body.as_ptr() as usize - t.as_ptr() as usize) + c + 3),
            None => (body.trim(), t.len()),
        };
        if let Ok(v) = serde_json::from_str::<Value>(inside) { fenced = Some(v); }
        p = next;
    }
    if let Some(v) = fenced { return Ok(v); }
    if let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) {
        if b > a { if let Ok(v) = serde_json::from_str::<Value>(&t[a..=b]) { return Ok(v); } }
    }
    let (mut best, mut pos) = (None, 0usize);
    while let Some(rel) = t[pos..].find('{') {
        let idx = pos + rel;
        let mut st = serde_json::Deserializer::from_str(&t[idx..]).into_iter::<Value>();
        if let Some(Ok(v)) = st.next() {
            if v.is_object() { best = Some(v); pos = idx + st.byte_offset().max(1); continue; }
        }
        pos = idx + 1;
    }
    if let Some(v) = best { return Ok(v); }
    serde_json::from_str::<Value>(t).map_err(|e| if t.is_empty() { "empty planner answer".into() } else { format!("planner answer wasn't JSON ({e})") })
}

fn extract_plan(r: &Value, key: &str) -> Result<(Value, Option<Value>), String> {
    let usage = usage_obj(&r["usage"]);
    if r["structured_output"].is_object() {
        return Ok((r["structured_output"].clone(), usage));
    }
    let mut last_err = None;
    for k in [key, "response", "result", "output", "data", "text", "message"] {
        let v = &r[k];
        if v.is_object() {
            return Ok((v.clone(), usage));
        }
        let txt = text_of(v);
        if !txt.trim().is_empty() {
            match parse_json_text(&txt) {
                Ok(parsed) => return Ok((parsed, usage)),
                Err(e) => {
                    if last_err.is_none() { last_err = Some(e); }
                }
            }
        }
    }
    if r.is_object() && r["status"].is_null() && r["type"].is_null() && r["is_error"].is_null() && r["error"].is_null() && r.as_object().is_some_and(|o| !o.is_empty()) {
        return Ok((r.clone(), usage));
    }
    Err(last_err.unwrap_or_else(|| "empty planner answer".into()))
}

pub fn parse_agy_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    if t.is_empty() {
        return Err("empty planner answer".into());
    }
    let mut candidates: Vec<Value> = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        candidates.push(v);
    } else {
        for l in t.lines().rev() {
            if let Ok(v) = serde_json::from_str::<Value>(l.trim()) {
                candidates.push(v);
            }
        }
    }
    if candidates.is_empty() {
        candidates.push(parse_json_text(t).map_err(|_| format!("Antigravity said: {}", short(t, 240)))?);
    }
    let mut last_err = "empty planner answer".to_string();
    for r in &candidates {
        let st = s(&r["status"]);
        if !st.is_empty() && st != "SUCCESS" {
            let msg = [s(&r["error"]), s(&r["error"]["message"])].into_iter().find(|m| !m.is_empty())
                .unwrap_or_else(|| if r["error"].is_null() { String::new() } else { r["error"].to_string() });
            return Err(format!("planner error: {}", if msg.is_empty() { st } else { msg }));
        }
        match extract_plan(r, "response") {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

pub fn parse_claude_plan(out: &str) -> Result<(Value, Option<Value>), String> {
    let t = out.trim();
    if t.is_empty() {
        return Err("empty planner answer".into());
    }
    let parsed: Value = serde_json::from_str(t).or_else(|_| {
        t.lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v["type"] == "result"))
            .or_else(|| t.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()))
            .ok_or_else(|| format!("Claude Code said: {}", short(t, 240)))
    })?;
    let r = match &parsed {
        Value::Array(items) => {
            items.iter().rev().find(|v| v["type"] == "result").or_else(|| items.last()).ok_or("empty event list")?
        }
        other => other,
    };
    let sub = r["subtype"].as_str().unwrap_or("");
    if r["is_error"] == true || sub.starts_with("error") {
        let msg = text_of(&r["result"]);
        return Err(format!("planner error: {}", if msg.is_empty() { sub } else { &msg }));
    }
    extract_plan(r, "result")
}
