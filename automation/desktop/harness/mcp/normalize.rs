//! Argument normalization and validation helpers for MCP task outcomes, structured fields, rule scopes, and providers.
use super::super::canonical_folder;
use serde_json::{json, Value};

pub(super) fn is_mcp_live_working(item: &Value) -> bool {
    let st = item["status"].as_str().unwrap_or("").trim();
    if st.eq_ignore_ascii_case("working") { return true; }
    st.is_empty() && item["done"] != true && !item["outcome"].as_str().unwrap_or("").trim().is_empty()
        && item["why"].as_str().unwrap_or("").trim().is_empty() && item["need"].as_str().unwrap_or("").trim().is_empty()
        && item["options"].as_array().is_none_or(Vec::is_empty) && item["fields"].as_array().is_none_or(Vec::is_empty)
        && item["depends_on"].as_array().is_none_or(Vec::is_empty) && item["depends_on"].as_i64().is_none_or(|n| n <= 0)
}

pub(super) fn normalize_mcp_end_item(item: &Value, top_status: &str) -> Result<Value, String> {
    let mut out = if item.is_object() { item.clone() } else { json!({}) };
    if out["outcome"].as_str().unwrap_or("").trim().is_empty() {
        if let Some(alt) = ["live_answer", "working_outcome"].into_iter().find_map(|k| out[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)) {
            if let Some(m) = out.as_object_mut() { m.insert("outcome".into(), json!(alt)); }
        }
    }
    let raw_st = out["status"].as_str().unwrap_or("").trim();
    let eff_raw = if !raw_st.is_empty() { raw_st } else if out.get("done").is_none() { top_status } else { "" };
    let done_opt = out.get("done").and_then(Value::as_bool);
    if !eff_raw.is_empty() {
        let (st, implied_done) = match eff_raw.to_ascii_lowercase().as_str() {
            "done" => ("done", true),
            "working" => ("working", false),
            "waiting_for_owner" => ("waiting_for_owner", false),
            "blocked" => ("blocked", false),
            other => return Err(format!("Invalid `status` '{other}': expected \"done\", \"working\", \"waiting_for_owner\", or \"blocked\".")),
        };
        if let Some(d) = done_opt {
            if d != implied_done { return Err(format!("Conflicting `status=\"{st}\"` and `done={d}`: omit `done` or pass matching values.")); }
        }
        if st == "working" && out["outcome"].as_str().unwrap_or("").trim().is_empty() {
            return Err("Give non-empty `outcome` when publishing a live `status=\"working\"` update.".into());
        }
        if let Some(m) = out.as_object_mut() { m.insert("done".into(), json!(implied_done)); m.insert("status".into(), json!(st)); }
    }
    if let Some(opts) = out["options"].as_array() {
        for o in opts {
            let lbl = o.as_str().unwrap_or_else(|| o["label"].as_str().unwrap_or(""));
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, o["detail"].as_str().unwrap_or("")) {
                return Err(err);
            }
        }
    }
    Ok(out)
}

pub(super) fn normalize_mcp_fields(raw: &Value) -> Result<Vec<Value>, String> {
    if raw.is_null() { return Ok(vec![]); }
    let arr = raw.as_array().ok_or("`fields` must be an array of structured field objects.")?;
    if arr.len() > 24 { return Err("At most 24 structured `fields` are allowed.".into()); }
    let mut out = Vec::with_capacity(arr.len());
    for (idx, f) in arr.iter().enumerate() {
        let lbl = f["label"].as_str().unwrap_or("").trim();
        if lbl.is_empty() { return Err("Each entry in `fields` needs a non-empty `label`.".into()); }
        let mut opts = Vec::new();
        for o in f["options"].as_array().into_iter().flatten().take(20) {
            let l = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if l.is_empty() { continue; }
            let d = o["detail"].as_str().unwrap_or("").trim();
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(l, d) { return Err(err); }
            opts.push(json!({"label": hive_protocol::short(l, 180), "detail": hive_protocol::short(d, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true}));
        }
        let kind = match f["kind"].as_str().or(f["type"].as_str()).unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "choice" | "select" | "radio" => "choice",
            "multi" | "multiselect" | "multi_choice" => "multi",
            "text" | "input" | "string" | "url" | "email" => "text",
            "textarea" | "long_text" | "draft" => "textarea",
            "toggle" | "bool" | "boolean" | "switch" => "toggle",
            "confirm" | "checkbox" => "confirm",
            "" => if !opts.is_empty() { "choice" } else if f["default"].is_boolean() { "toggle" } else { "text" },
            other => return Err(format!("Unsupported field kind '{other}' for '{lbl}'.")),
        };
        if matches!(kind, "choice" | "multi") && opts.is_empty() {
            return Err(format!("Field '{lbl}' (kind='{kind}') requires at least one option."));
        }
        let id_raw = f["id"].as_str().unwrap_or("").trim();
        let raw_fid: String = (if id_raw.is_empty() { lbl } else { id_raw }).chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else if c == '-' { '-' } else { '_' })
            .collect();
        let fid = {
            let t = raw_fid.trim_matches(|c| c == '_' || c == '-');
            if t.is_empty() { format!("field_{}", idx + 1) } else { hive_protocol::short(t, 64) }
        };
        let def = match f.get("default").or_else(|| f.get("value")) {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        out.push(json!({
            "id": fid, "label": hive_protocol::short(lbl, 240), "kind": kind, "options": opts,
            "default": def,
            "placeholder": hive_protocol::short(f["placeholder"].as_str().unwrap_or("").trim(), 240),
            "hint": hive_protocol::short(f["hint"].as_str().unwrap_or("").trim(), 400),
            "required": f["required"].as_bool().unwrap_or(false)
        }));
    }
    Ok(out)
}

pub(super) fn resolve_rule_scope(requested: &str, folder: &str, quote: &str, confirmed_global: bool) -> (String, Option<String>) {
    let req = requested.trim();
    if !req.is_empty() { return (req.into(), None); }
    let canon = canonical_folder(folder);
    let low = quote.to_ascii_lowercase();
    let gw = low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "global" | "globally" | "everywhere"))
        && !["global variable", "global state", "global css", "global style", "global hotkey", "global shortcut"].iter().any(|p| low.contains(p));
    let gp = ["all projects", "every project", "across all", "every repo", "all repos", "across projects"].iter().any(|p| low.contains(p));
    if canon.is_empty() || confirmed_global || gw || gp { return (String::new(), None); }
    let scoped = format!("folder:{canon}");
    (scoped.clone(), Some(format!("Scoped to {scoped} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects.")))
}

pub(super) fn normalize_provider(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "codex" | "gpt" | "openai" => "codex",
        "claude" | "anthropic" | "claude-code" => "claude",
        "antigravity" | "agy" | "gemini" => "antigravity",
        _ => "",
    }
}
