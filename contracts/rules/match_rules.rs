//! Deterministic rule condition evaluation, category gating, JIT matching, and context selection.

use super::compiler;
use super::glob::{content_words, glob_matches, is_edit_tool, is_ui_file, keyword_matches, norm_event_eq, word_stem_eq};
use super::provenance;
use serde_json::Value;

pub fn rule_when_obj(r: &Value) -> Option<serde_json::Map<String, Value>> {
    let raw = r["when_json"].as_str().unwrap_or("").trim();
    let w = if !raw.is_empty() { serde_json::from_str::<Value>(raw).unwrap_or(Value::Null) } else { r["when"].clone() };
    w.as_object().cloned()
}

pub fn is_jit_when(obj: &serde_json::Map<String, Value>) -> bool {
    let non_star = |k: &str| obj.get(k).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty() && v.trim() != "*");
    if non_star("path_glob") || non_star("tool_glob") || non_star("cmd_prefix") || non_star("domain") {
        return true;
    }
    obj.get("event").and_then(Value::as_str).is_some_and(|ev| {
        let parts: Vec<&str> = ev.split('|').map(str::trim).filter(|s| !s.is_empty()).collect();
        !parts.is_empty() && parts.iter().all(|e| matches!(e.to_ascii_lowercase().as_str(), "pre_tool" | "pretooluse" | "before_edit" | "before_tool" | "stop"))
    })
}

pub fn is_jit_rule(r: &Value) -> bool {
    rule_when_obj(r).as_ref().is_some_and(is_jit_when)
}

pub fn when_obj_matches(obj: &serde_json::Map<String, Value>, event: &str, target_path: &str, prompt_low: &str) -> bool {
    if obj.get("workspace_only").and_then(Value::as_bool) == Some(true) && target_path.trim().is_empty() {
        return false;
    }
    if let Some(ev) = obj.get("event").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
        if !ev.split('|').any(|e| norm_event_eq(e, event)) { return false; }
    }
    if let Some(glob) = obj.get("path_glob").and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "*") {
        if !glob_matches(glob, target_path) { return false; }
    }
    if let Some(kws) = obj.get("keywords").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        if prompt_low.is_empty() || !kws.iter().filter_map(Value::as_str).any(|k| keyword_matches(prompt_low, k)) {
            return false;
        }
    }
    true
}

pub fn when_matches(r: &Value, event: &str, target_path: &str, prompt_low: &str) -> bool {
    rule_when_obj(r).as_ref().is_none_or(|o| when_obj_matches(o, event, target_path, prompt_low))
}

pub fn rule_category(r: &Value, low: &str) -> &'static str {
    if let Some(c) = rule_when_obj(r).as_ref().and_then(|o| o.get("category")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return match c { "ui" => "ui", "mac_control" => "mac_control", "comms" => "comms", "video" => "video", _ => "" };
    }
    let ns = provenance::rule_namespace(r);
    if ns == "design" || ns.starts_with("design/") { return "ui"; }
    if !r["scope"].as_str().unwrap_or("").trim().is_empty() { return ""; }
    if ["dark-mode", "dark mode", "middle-dot", "middle dot", "interpunct", "hig", "ellips", "overflow", "dropdown", "popover", "scrim", "backdrop", "keyboard shortcut", "viewport", "master-detail", "pointing-hand", "cursor: pointer", "pill/badge"].iter().any(|k| low.contains(k)) { return "ui"; }
    if ["mac computer control", "virtual display", "desktop control"].iter().any(|k| low.contains(k)) { return "mac_control"; }
    if ["video edit", "video export", "video render", "video clip", "ffmpeg", "framerate", "keyframe", "motion graphics", "audio sync", "timeline cut"].iter().any(|k| low.contains(k)) { return "video"; }
    if ["outbound email", "newsletter", "calendar", "reminder", "compose or rewrite", "never compose", "on my behalf", "behalf", "email or message", "announcement"].iter().any(|k| low.contains(k)) { return "comms"; }
    ""
}

fn has_word_or_phrase(hay: &str, needle: &str) -> bool {
    if hay.is_empty() || needle.is_empty() { return false; }
    if needle.contains(' ') || needle.contains('-') { return hay.contains(needle); }
    hay.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-').any(|w| w == needle)
}

pub fn category_matches(cat: &str, explicit: bool, target_path: &str, prompt_low: &str, tool_name: &str) -> bool {
    if cat.is_empty() { return true; }
    let has_ext = target_path.rsplit('/').next().is_some_and(|f| f.contains('.') && !f.starts_with('.'));
    if !explicit && cat != "ui" && prompt_low.is_empty() && tool_name.is_empty() && !has_ext { return true; }
    let tl = tool_name.to_ascii_lowercase();
    match cat {
        "ui" => {
            is_ui_file(target_path)
                || tl == "ui"
                || [
                    "ui", "ux", "html", "css", "scss", "svelte", "tsx", "jsx", "vue",
                    "swiftui", "frontend", "dashboard", "sidebar", "navbar", "modal",
                    "popover", "dropdown", "tooltip", "button", "layout", "stylesheet",
                    "widget", "mockup", "dark-mode", "dark mode", "tailwind",
                    "ui component", "web ui", "web page", "css styling",
                ]
                .iter()
                .any(|k| has_word_or_phrase(prompt_low, k))
        }
        "mac_control" => tl.starts_with("mac_") || tl == "device" || ["mac", "computer control", "screen", "virtual display", "desktop", "window", "click", "keyboard"].iter().any(|k| prompt_low.contains(k)),
        "video" => [".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".wav", ".mp3", ".aac", ".flac"].iter().any(|e| target_path.to_ascii_lowercase().ends_with(e)) || ["video", "audio", "music", "ffmpeg", "ffprobe", "codec", "player", "framerate", "keyframe", "timeline", "clip", "render"].iter().any(|k| prompt_low.contains(k)),
        "comms" => tl.contains("email") || tl == "mac_apple" || ["email", "mail", "message", "announcement", "newsletter", "calendar", "reminder", "discord", "send", "reply", "otp", "post", "threads", "tweet", "social", "publish", "draft", "copy", "write", "outreach", "share", "viral", "launch", "caption", "bio", "reddit", "linkedin", "instagram", "slack", "line", "wechat", "x.com"].iter().any(|k| prompt_low.contains(k)),
        _ => true,
    }
}

pub fn match_jit_rules<'a>(rows: &'a [Value], target_path: &str, tool_name: &str, cmd: &str, domain: &str) -> Vec<&'a Value> {
    let (cmd_low, dom_low) = (cmd.trim().to_ascii_lowercase(), domain.trim().trim_start_matches("www.").to_ascii_lowercase());
    let segs: Vec<&str> = cmd_low.split([';', '\n', '&', '|']).map(str::trim_start).filter(|s| !s.is_empty()).collect();
    let (editing, tl, path_low) = (is_edit_tool(tool_name), tool_name.trim().to_ascii_lowercase(), target_path.trim().to_ascii_lowercase());
    let ui_ctx = (editing && is_ui_file(target_path)) || tl == "ui";
    let has_vid = |s: &str| ["video", "ffmpeg", "ffprobe", "mp4", "codec", "player", "framerate", "keyframe", "remotion"].iter().any(|k| s.contains(k))
        || s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "frame" | "frames" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "wav" | "mp3" | "aac" | "flac" | "fps"));
    let video_ctx = [".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".wav", ".mp3", ".aac", ".flac"].iter().any(|e| path_low.ends_with(e))
        || has_vid(&path_low) || has_vid(&tl) || has_vid(&cmd_low);
    let mut hits: Vec<(usize, i64, i64, &'a Value)> = rows.iter().filter_map(|r| {
        if r["noisy"].as_bool() == Some(true) || (!r["code"].is_null() && !hive_protocol::str_val(&r["code"]).trim().is_empty()) || !hive_protocol::str_val(&r["check_cmd"]).trim().is_empty() { return None; }
        let (txt_low, obj) = (hive_protocol::str_val(&r["text"]).to_ascii_lowercase(), rule_when_obj(r));
        let get = |k: &str| obj.as_ref().and_then(|o| o.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "*");
        let (pg, tg, cp, dm) = (get("path_glob"), get("tool_glob"), get("cmd_prefix"), get("domain"));
        let has_ev = obj.as_ref().and_then(|o| o.get("event")).and_then(Value::as_str).is_some_and(|ev| ev.split('|').any(|e| norm_event_eq(e, "before_edit")));
        let preds = usize::from(pg.is_some()) + usize::from(tg.is_some()) + usize::from(cp.is_some()) + usize::from(dm.is_some());
        if has_ev && preds == 0 && !editing { return None; }
        if preds == 0 && !has_ev {
            let cat = rule_category(r, &txt_low);
            return ((cat == "ui" && ui_ctx) || (cat == "mac_control" && (tl.starts_with("mac_") || tl == "device")) || (cat == "comms" && (tl.contains("email") || tl == "mac_apple")) || (cat == "video" && video_ctx)).then(|| (1, (r["utility"].as_f64().unwrap_or(0.3) * 1000.0) as i64, r["id"].as_i64().unwrap_or(0), r));
        }
        if let Some(g) = pg { if target_path.is_empty() || !glob_matches(g, target_path) { return None; } }
        if let Some(g) = tg { if tool_name.is_empty() || !glob_matches(g, tool_name) { return None; } }
        if let Some(p) = cp { if segs.is_empty() || !p.split('|').any(|pre| { let pl = pre.trim().to_ascii_lowercase(); !pl.is_empty() && segs.iter().any(|s| s.starts_with(&pl)) }) { return None; } }
        if let Some(d) = dm { if dom_low.is_empty() || !d.split('|').any(|h| { let h = h.trim().trim_start_matches("www.").to_ascii_lowercase(); !h.is_empty() && (dom_low == h || dom_low.ends_with(&format!(".{h}"))) }) { return None; } }
        Some((preds, (r["utility"].as_f64().unwrap_or(0.2) * 1000.0) as i64, r["id"].as_i64().unwrap_or(0), r))
    }).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| b.2.cmp(&a.2)));
    hits.into_iter().take(6).map(|x| x.3).collect()
}

fn standing_prose(r: &Value) -> bool {
    (r["code"].is_null() || r["code"].as_str().is_some_and(str::is_empty))
        && r["check_cmd"].as_str().unwrap_or("").trim().is_empty()
        && r["noisy"] != true && !is_jit_rule(r)
}

fn is_neg_guardrail_low(low: &str) -> bool {
    !low.is_empty() && (low.split(|c: char| !c.is_ascii_alphabetic() && c != '\'').any(|w| matches!(w.trim_matches('\''), "never" | "don't" | "cannot" | "can't" | "strictly") || w.starts_with("forbid") || w.starts_with("prohibit"))
        || low.contains("do not ") || low.contains("must not ") || low.contains("only send ") || low.contains("without explicit") || low.contains("always confirm") || low.contains("always clearly attribute") || low.contains("must dismiss") || low.contains("must close") || low.contains("protect other users"))
}

pub fn infer_enforcement_mode(text: &str, raw_mode: &str) -> &'static str {
    match raw_mode.trim() {
        "negative_guardrail" => "negative_guardrail",
        "active_guidance" => "active_guidance",
        _ => if is_neg_guardrail_low(&text.trim().to_ascii_lowercase()) { "negative_guardrail" } else { "active_guidance" },
    }
}

pub fn is_negative_guardrail(r: &Value) -> bool {
    infer_enforcement_mode(r["text"].as_str().unwrap_or(""), r["enforcement_mode"].as_str().unwrap_or("")) == "negative_guardrail"
}

fn score_docs(docs: &[(&Value, Vec<String>)], pwords: &[String]) -> (Vec<f64>, f64) {
    let n = (docs.len().max(4)) as f64;
    let p_idfs: Vec<f64> = pwords.iter().map(|t| {
        let df = docs.iter().filter(|(_, ws)| ws.iter().any(|w| word_stem_eq(w, t))).count() as f64;
        (1.0 + (n - df + 0.5).max(0.5) / (df + 0.5)).ln()
    }).collect();
    let mut top = p_idfs.clone();
    top.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    (p_idfs, top.iter().take(6).sum::<f64>().max(1.0))
}

// An explicit pin survives ranking and missing citations, never scope, trigger, or domain-category checks.
pub fn workspace_pins<'a>(rows: &'a [Value], target_path: &str, event: &str, prompt: &str) -> Vec<&'a Value> {
    if target_path.trim().is_empty() { return Vec::new(); }
    let pl = prompt.to_ascii_lowercase();
    rows.iter().filter(|r| {
        let (w, low) = (rule_when_obj(r), r["text"].as_str().unwrap_or("").to_ascii_lowercase());
        w.as_ref().is_some_and(|o| o.get("pin_workspace") == Some(&Value::Bool(true))) && standing_prose(r) && when_matches(r, event, target_path, &pl) && category_matches(rule_category(r, &low), w.as_ref().and_then(|o| o.get("category")).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()), target_path, &pl, "")
    }).collect()
}

pub fn consequence_weight_low(low: &str, raw_mode: &str) -> f64 {
    let is_neg = match raw_mode.trim() { "negative_guardrail" => true, "active_guidance" => false, _ => is_neg_guardrail_low(low) };
    let extra = if ["approval", "confirm", "never send", "never publish", "never write", "never compose", "delete", "privacy", "restart"].iter().any(|k| low.contains(k)) { 0.55 } else { 0.0 };
    (if is_neg { 1.45 } else { 0.45 }) + extra
}

pub fn select_context_rules(rows: &[Value], event: &str, target_path: &str, prompt: &str, full: bool, max_chars: usize) -> (String, Vec<i64>) {
    if full { let m = compiler::compile_taste_manifesto(rows, event, target_path, prompt, max_chars); return (m.text, m.rule_ids); }
    let (prompt_low, rid) = (prompt.to_ascii_lowercase(), |r: &Value| r["id"].as_i64().unwrap_or(0));
    let (pwords, fmt) = (content_words(&prompt_low), |r: &Value| { let sc = r["scope"].as_str().unwrap_or("").trim(); if sc.is_empty() { format!("- R{} {}", r["id"], r["text"].as_str().unwrap_or("")) } else { format!("- R{} [{sc}] {}", r["id"], r["text"].as_str().unwrap_or("")) } });
    let docs: Vec<(&Value, bool, Vec<String>)> = rows.iter().filter_map(|r| {
        if !((r["code"].is_null() || r["code"].as_str().is_some_and(str::is_empty)) && r["check_cmd"].as_str().unwrap_or("").trim().is_empty()) || r["noisy"] == true { return None; }
        let w = rule_when_obj(r);
        if w.as_ref().is_some_and(is_jit_when) || !w.as_ref().is_none_or(|o| when_obj_matches(o, event, target_path, &prompt_low)) { return None; }
        let has_kw = w.as_ref().and_then(|o| o.get("keywords").and_then(Value::as_array)).is_some_and(|a| !a.is_empty());
        Some((r, has_kw, content_words(&format!("{} {}", r["scope"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or("")))))
    }).collect();
    let score_in: Vec<(&Value, Vec<String>)> = docs.iter().map(|(r, _, ws)| (*r, ws.clone())).collect();
    let ((p_idfs, cm), mut hits) = (score_docs(&score_in, &pwords), Vec::<(i64, i64, &Value, Vec<String>)>::new());
    for (r, has_kw, rws) in docs {
        if has_kw { hits.push((10_000, rid(r), r, rws)); continue; }
        let (mut score, mut m_cnt) = (0.0f64, 0usize);
        for (pw, idf_v) in pwords.iter().zip(&p_idfs) { if rws.iter().any(|rw| word_stem_eq(rw, pw)) { score += *idf_v; m_cnt += 1; } }
        let low = r["text"].as_str().unwrap_or("").to_ascii_lowercase();
        let (rel, cw) = (((score / cm).min(1.0) * (score / (score + 4.5))).sqrt(), consequence_weight_low(&low, r["enforcement_mode"].as_str().unwrap_or("")));
        let cat = rule_category(r, &low);
        let cat_neg = !cat.is_empty() && cw >= 1.4 && category_matches(cat, true, target_path, &prompt_low, "");
        if (m_cnt >= 2 && rel >= 0.38) || (cw >= 1.4 && ((m_cnt >= 2 && rel >= 0.25) || (m_cnt >= 1 && rel >= 0.10))) || cat_neg {
            hits.push(((((if cat_neg { rel.max(0.42) } else { rel }) * (1.0 + 0.45 * cw)) * 1000.0) as i64, rid(r), r, rws));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let (kept_idx, _) = compiler::deduplicate_prose_indices(&hits.iter().map(|(_, _, r, ws)| (*r, ws.clone())).collect::<Vec<_>>());
    let (cap, mut lines, mut ids, mut used) = (max_chars.min(2000), Vec::new(), Vec::new(), 0usize);
    for idx in kept_idx.into_iter().take(6) {
        let (_, id, r, _) = &hits[idx]; let line = fmt(r);
        if used + line.len() + 1 > cap && !lines.is_empty() { break; }
        used += line.len() + 1; if *id > 0 { ids.push(*id); } lines.push(line);
    }
    (lines.join("\n"), ids)
}
