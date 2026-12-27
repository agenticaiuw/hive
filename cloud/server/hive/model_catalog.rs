//! Provider model catalog discovery, parsing, effort ordering and automatic model selection.
use super::*;

pub fn strip_effort_suffix(model: &str) -> &str {
    ["-xhigh", "-high", "-medium", "-low", "-max", "-minimal", "-none"]
        .into_iter()
        .find_map(|s| model.strip_suffix(s))
        .unwrap_or(model)
}
pub(crate) fn agy_needs_effort_flag(model: &str) -> bool { strip_effort_suffix(model) == model && model_routing::extract_inline_effort(model).is_none() }

pub(super) fn discover_agy_models(cmd: &mut Command) -> Vec<String> {
    cmd.arg("models").env("BROWSER", "/usr/bin/false")
        .output().ok().filter(|res| res.status.success())
        .map(|res| parse_agy_models(&String::from_utf8_lossy(&res.stdout)))
        .unwrap_or_default()
}

pub(super) type ModelCatalog = (Instant, Vec<String>, HashMap<String, Vec<String>>);

pub(super) fn push_unique(out: &mut Vec<String>, item: impl Into<String>) {
    let s = item.into();
    if !s.is_empty() && !out.iter().any(|x| x == &s) {
        out.push(s);
    }
}

pub fn parse_agy_models(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        // agy can include headings and status messages before its model list.
        let (id, label) = line.split_at(line.find(char::is_whitespace).unwrap_or(line.len()));
        if label.starts_with(' ') && !label.starts_with("  ") && !id.contains(['-', '_', '.']) {
            continue;
        }
        if id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            push_unique(&mut out, id);
        }
    }
    out
}

pub fn parse_codex_models(json_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(json_text) else { return out };
    let Some(models) = v["models"].as_array() else { return out };
    for m in models {
        if m["visibility"].as_str() == Some("hide") {
            continue;
        }
        if let Some(slug) = m["slug"].as_str().or_else(|| m["id"].as_str()) {
            push_unique(&mut out, slug.trim());
        }
    }
    out
}

pub(super) const EFFORT_ORDER: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];
pub(super) const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

pub(super) fn sort_efforts(list: &mut Vec<String>) {
    list.sort_by_key(|e| EFFORT_ORDER.iter().position(|&k| k == e.as_str()).unwrap_or(99));
    list.dedup();
}

pub fn parse_help_efforts(help: &str) -> Vec<String> {
    let lines: Vec<&str> = help.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.contains("--effort") { continue; }
        let chunk = format!("{} {}", line, lines.get(i + 1).copied().unwrap_or(""));
        if let Some(open) = chunk.find('(') {
            if let Some(close) = chunk[open + 1..].find(')') {
                for tok in chunk[open + 1..open + 1 + close].split(|c: char| matches!(c, '|' | ',' | '/' | ' ')) {
                    let t = tok.trim().to_ascii_lowercase();
                    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase()) && t != "default" { push_unique(&mut out, t); }
                }
            }
        }
        if !out.is_empty() { break; }
    }
    sort_efforts(&mut out);
    out
}

pub fn parse_codex_model_efforts(json_text: &str) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    let Ok(v) = serde_json::from_str::<Value>(json_text) else { return map };
    for m in v["models"].as_array().into_iter().flatten() {
        if m["visibility"].as_str() == Some("hide") { continue; }
        let Some(slug) = m["slug"].as_str().or_else(|| m["id"].as_str()) else { continue };
        let mut lvls: Vec<String> = m["supported_reasoning_levels"].as_array().into_iter().flatten()
            .filter_map(|x| x.as_str().or_else(|| x["effort"].as_str())).map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty()).collect();
        sort_efforts(&mut lvls);
        if !lvls.is_empty() { map.insert(slug.to_string(), lvls); }
    }
    map
}

pub(super) fn static_raw_models(provider: &str) -> Vec<String> {
    match provider {
        "codex" => vec![PLANNER_MODEL.0.into()],
        "claude" => vec![CLAUDE_PLANNER.0.into()],
        "antigravity" => vec![AGY_PLANNER.0.into()],
        _ => vec![],
    }
}

pub(super) fn display_models(provider: &str, raw: &[String]) -> Vec<String> {
    let strip = provider == "antigravity";
    let mut models = Vec::new();
    for m in raw {
        push_unique(&mut models, if strip { strip_effort_suffix(m) } else { m.as_str() });
    }
    models
}

pub fn provider_default(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "codex" => Some(PLANNER_MODEL),
        "claude" => Some(CLAUDE_PLANNER),
        "antigravity" => Some((strip_effort_suffix(AGY_PLANNER.0), AGY_PLANNER.1)),
        _ => None,
    }
}

pub(crate) fn resolve_agy_model(raw_models: &[String], base: &str, effort: &str) -> Option<String> {
    if !raw_models.iter().any(|m| strip_effort_suffix(m) == base) { return None; }
    let mut cands = vec![format!("{base}-{effort}")];
    if matches!(effort, "xhigh" | "ultra" | "max") { cands.push(format!("{base}-xhigh")); cands.push(format!("{base}-high")); }
    cands.push(base.to_string());
    cands.push(format!("{base}-medium"));
    cands.into_iter().find(|c| raw_models.iter().any(|m| m == c)).or_else(|| raw_models.iter().find(|m| strip_effort_suffix(m) == base).cloned())
}

// Keep a supported preference, then follow catalog order. Version numbers and
// product names are not reliable indicators of availability or capability.
pub(super) fn automatic_model(provider: &str, models: &[String], effort: &str) -> Result<(String, String), String> {
    let (preferred, _) = provider_default(provider).ok_or("Unknown model provider.")?;
    if provider == "antigravity" {
        let model = resolve_agy_model(models, preferred, effort)
            .or_else(|| resolve_agy_model(models, strip_effort_suffix(models.first()?), effort))
            .ok_or("No Antigravity models are available. Check Accounts or choose another provider.")?;
        let actual = agy_effort(&model, effort);
        return Ok((model, actual));
    }
    // Claude settings put the configured model first. Codex's cache can also
    // contain other visible families ahead of Hive's preferred model.
    let model = if provider == "codex" && models.iter().any(|m| m == preferred) {
        preferred
    } else {
        models.first().map(String::as_str).unwrap_or(preferred)
    };
    Ok((model.into(), effort.into()))
}

pub(super) fn agy_effort(model: &str, fallback: &str) -> String {
    let suffix = &model[strip_effort_suffix(model).len()..];
    suffix.strip_prefix('-').unwrap_or(fallback).to_owned()
}

// The picker and persisted agent metadata use a family and effort separately.
pub(crate) fn model_family<'a>(eng: &Engine, model: &'a str) -> &'a str {
    if matches!(eng, Engine::Antigravity { .. }) { strip_effort_suffix(model) } else { model }
}

pub(crate) fn normalize_effort(eng: &Engine, raw: &str, fallback: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    let eff = match low.as_str() { "" | "default" => fallback, "fast" => "low", "deep" => "high", x @ ("none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra") => x, _ => fallback };
    match eng {
        Engine::Codex { .. } => match eff { "none" | "minimal" => "low", _ => eff }.into(),
        Engine::Claude { .. } => match eff { "ultra" => "max", "none" | "minimal" => "low", _ => eff }.into(),
        Engine::Antigravity { .. } => match eff { "ultra" => "max", "minimal" => "low", _ => eff }.into(),
    }
}

pub fn chat_selection_with_models(eng: &Engine, context: &Value, raw_models: &[String]) -> Result<(String, String), String> {
    let default = Hive::default_for_engine(eng);
    let raw_eff = context["effort"].as_str().unwrap_or("default");
    let effort = normalize_effort(eng, raw_eff, default.1);
    let Some(requested) = context["model"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return automatic_model(Hive::engine_id(eng), raw_models, &effort);
    };
    let prov = Hive::engine_id(eng);
    if matches!(eng, Engine::Antigravity { .. }) {
        let inline_eff = model_routing::extract_inline_effort(requested);
        if matches!(raw_eff, "" | "default") && (!agy_needs_effort_flag(requested) || inline_eff.is_some()) {
            let eff = inline_eff.map(str::to_string).unwrap_or_else(|| agy_effort(requested, &effort));
            let resolved = model_routing::match_catalog_model(prov, raw_models, requested, &eff).unwrap_or_else(|| requested.to_string());
            let actual = model_routing::extract_inline_effort(&resolved).map(str::to_string).unwrap_or_else(|| agy_effort(&resolved, &eff));
            return Ok((resolved, actual));
        }
        let resolved = model_routing::match_catalog_model(prov, raw_models, requested, &effort)
            .or_else(|| resolve_agy_model(raw_models, strip_effort_suffix(requested), &effort))
            .unwrap_or_else(|| requested.to_string());
        return Ok((resolved, effort));
    }
    let resolved = model_routing::match_catalog_model(prov, raw_models, requested, &effort).unwrap_or_else(|| requested.to_string());
    Ok((resolved, effort))
}
