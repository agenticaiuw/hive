//! Live-catalog model resolution and runtime model/effort awareness for agents spawning subagents.
//! Follows the Bitter Lesson: driven entirely by each provider's live discovered model catalog,
//! with zero hardcoded stale model tables.

use super::{resolve_agy_model, strip_effort_suffix, Hive};
use hive_protocol::str_val as s;
use serde_json::Value;

const EFFORT_WORDS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "fast", "deep"];
const VENDOR_FILLER: &[&str] = &["google", "anthropic", "openai"];

fn alpha_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| {
            !t.is_empty()
                && !t.chars().all(|c| c.is_ascii_digit())
                && !EFFORT_WORDS.contains(&t.as_str())
                && !VENDOR_FILLER.contains(&t.as_str())
        })
        .collect()
}

fn num_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()))
        .map(|t| t.to_string())
        .collect()
}

fn versions_compatible(req: &str, cand: &str) -> bool {
    let (rn, cn) = (num_tokens(req), num_tokens(cand));
    rn.is_empty() || cn.is_empty() || rn == cn
}

/// Extracts an explicit effort suffix embedded in a requested model string
/// (e.g., `"gemini-helium-low"` -> `Some("low")`, `"Gemini Helium (Medium)"` -> `Some("medium")`).
pub fn extract_inline_effort(raw_model: &str) -> Option<&'static str> {
    let low = raw_model.trim().to_ascii_lowercase();
    for (suffix, eff) in [
        ("-xhigh", "xhigh"), ("(xhigh)", "xhigh"), (" xhigh", "xhigh"),
        ("-high", "high"), ("(high)", "high"), (" high", "high"),
        ("-medium", "medium"), ("(medium)", "medium"), (" medium", "medium"),
        ("-low", "low"), ("(low)", "low"), (" low", "low"),
        ("-max", "max"), ("(max)", "max"), (" max", "max"),
        ("-minimal", "minimal"), ("(minimal)", "minimal"),
        ("-none", "none"), ("(none)", "none"),
    ] {
        if low.ends_with(suffix) {
            return Some(eff);
        }
    }
    None
}

/// Matches a requested model name or natural shorthand (e.g., `"helium"`, `"gemini-4-helium"`,
/// `"Gemini Helium"`, `"sonnet"`, `"carbon"`) against the provider's live discovered catalog.
/// Returns `None` when nothing in the catalog matches so explicit pinned/custom IDs pass through untouched.
pub fn match_catalog_model(provider: &str, raw_models: &[String], requested: &str, effort: &str) -> Option<String> {
    let req = requested.trim();
    if req.is_empty() || raw_models.is_empty() {
        return None;
    }
    let eff = extract_inline_effort(req).unwrap_or(effort);
    if provider == "antigravity" {
        let base_req = strip_effort_suffix(req);
        if let Some(exact) = resolve_agy_model(raw_models, base_req, eff) {
            return Some(exact);
        }
        // Exact case-insensitive match on raw model slug.
        if let Some(exact_ci) = raw_models.iter().find(|m| m.eq_ignore_ascii_case(req)) {
            return resolve_agy_model(raw_models, strip_effort_suffix(exact_ci), eff).or_else(|| Some(exact_ci.clone()));
        }
        let req_toks = alpha_tokens(req);
        if req_toks.is_empty() {
            return None;
        }
        // Collect unique base families and score token-subset matches (prefer fewest extra tokens).
        let mut families: Vec<&str> = Vec::new();
        for m in raw_models {
            let f = strip_effort_suffix(m);
            if !families.contains(&f) {
                families.push(f);
            }
        }
        let best_family = families
            .into_iter()
            .filter_map(|fam| {
                let ft = alpha_tokens(fam);
                if versions_compatible(req, fam) && req_toks.iter().all(|rt| ft.iter().any(|x| x == rt)) {
                    let extra = ft.len().saturating_sub(req_toks.len());
                    // Strongly prefer non-orchestrator models unless the caller asked for orchestrator.
                    let orch_pen = usize::from(ft.iter().any(|x| x == "orchestrator") && !req_toks.iter().any(|x| x == "orchestrator")) * 10;
                    Some((extra + orch_pen, fam))
                } else {
                    None
                }
            })
            .min_by_key(|(score, _)| *score)
            .map(|(_, fam)| fam)?;
        return resolve_agy_model(raw_models, best_family, eff);
    }

    if let Some(exact) = raw_models.iter().find(|m| m.eq_ignore_ascii_case(req)) {
        return Some(exact.clone());
    }
    let req_toks = alpha_tokens(req);
    if req_toks.is_empty() {
        return None;
    }
    raw_models
        .iter()
        .filter_map(|m| {
            let mt = alpha_tokens(m);
            if versions_compatible(req, m) && req_toks.iter().all(|rt| mt.iter().any(|x| x == rt)) {
                Some((mt.len().saturating_sub(req_toks.len()), m))
            } else {
                None
            }
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, m)| m.clone())
}

/// Builds a concise, live-catalog-grounded model & effort awareness block for worker instructions.
/// Skips leaf subagents to preserve prompt budget.
pub fn build_runtime_model_guidance(hive: &Hive, task: &Value, is_subagent: bool) -> String {
    if is_subagent {
        return String::new();
    }
    let req_prov = s(&task["provider"]);
    let Ok(eng) = hive.resolve_engine(&req_prov) else {
        return String::new();
    };
    let prov = Hive::engine_id(&eng);
    let (resolved_m, cur_eff) = hive
        .resolve_worker_selection(&eng, &s(&task["model"]), &s(&task["effort"]))
        .unwrap_or_else(|_| {
            let (dm, de) = Hive::default_for_engine(&eng);
            (dm.to_string(), de.to_string())
        });
    let cur_fam = super::model_family(&eng, &resolved_m);
    let models = hive.provider_models(prov);
    let efforts_map = hive.provider_efforts(prov);
    let star_eff = efforts_map.get("*").cloned().unwrap_or_default();

    let catalog_items: Vec<String> = models
        .iter()
        .take(10)
        .map(|m| {
            let effs = efforts_map.get(m).filter(|v| !v.is_empty()).unwrap_or(&star_eff);
            if effs.is_empty() {
                m.clone()
            } else {
                format!("{m} [{}]", effs.join("|"))
            }
        })
        .collect();
    let catalog_line = if catalog_items.is_empty() {
        String::new()
    } else {
        format!("- Live `{prov}` models & efforts: {}.\n", catalog_items.join(", "))
    };

    format!(
        "\nRuntime & subagent model routing:\n\
         - Your current runtime: `{prov}` · `{cur_fam}` · effort=`{cur_eff}`.\n\
         {catalog_line}\
         - Be deliberate about cost & latency when calling `spawn_subagent(title, prompt, model?, effort?, provider?)` or `launch_agent`: omitting `model`/`effort` inherits your own (`{cur_fam}` / `{cur_eff}`), which is wasteful for simple tasks! Explicitly choose a faster/lighter model + `low`/`medium` effort for web fetching, scraping, data collection, file/log search, and routine extraction; mid-tier + `medium`/`high` for standard coding & analysis; reserve flagship + `high`/`xhigh`/`max` for complex architecture, hard debugging, or subtle reasoning.\n\
         - To switch an already-running subagent's model or effort live, call `handoff(action=\"reconfigure\", task=<id>, model=..., effort=...)`.\n"
    )
}


/// Resolves (provider, model, effort) for a new direct session or child subagent.
/// Preserves parent inheritance when omitted, avoids inheriting incompatible models on provider
/// switch, and defaults effort to inline suffix or "medium" when a different model is chosen.
pub(crate) fn resolve_direct_runtime(hive: &Hive, b: &Value, parent_row: Option<&Value>) -> (String, String, String) {
    let p_prov = parent_row.map(|r| s(&r["provider"])).unwrap_or_default();
    let p_mod = parent_row.map(|r| s(&r["model"])).unwrap_or_default();
    let p_eff = parent_row.map(|r| s(&r["effort"])).unwrap_or_default();
    let (exp_prov, exp_mod, exp_eff) = (s(&b["provider"]).trim().to_string(), s(&b["model"]).trim().to_string(), s(&b["effort"]).trim().to_string());
    let prov_changed = !exp_prov.is_empty() && !p_prov.is_empty() && !exp_prov.eq_ignore_ascii_case(&p_prov);
    let provider = if !exp_prov.is_empty() { exp_prov } else { p_prov };
    let raw_model = if !exp_mod.is_empty() { exp_mod.clone() } else if prov_changed { String::new() } else { p_mod.clone() };
    let mod_overridden = !exp_mod.is_empty() && !exp_mod.eq_ignore_ascii_case(&p_mod);
    let inline_eff = if exp_eff.is_empty() { extract_inline_effort(&raw_model).unwrap_or("").to_string() } else { String::new() };
    let raw_effort = if !exp_eff.is_empty() { exp_eff } else if !inline_eff.is_empty() { inline_eff } else if prov_changed || mod_overridden { "medium".into() } else { p_eff };
    let Ok(eng) = hive.resolve_engine(&provider) else { return (provider, raw_model, raw_effort); };
    if raw_model.is_empty() && raw_effort.trim().is_empty() { return (provider, String::new(), String::new()); }
    match hive.resolve_worker_selection(&eng, &raw_model, &raw_effort) {
        Ok((rm, re)) => {
            let stored_m = if raw_model.is_empty() { String::new() } else { super::model_family(&eng, &rm).to_owned() };
            (provider, stored_m, if raw_effort.trim().is_empty() { String::new() } else { re })
        }
        Err(_) => (provider, raw_model, super::normalize_effort(&eng, &raw_effort, "")),
    }
}

pub(crate) fn reconfigure_subagent(hive: &std::sync::Arc<Hive>, to_tid: i64, a: &Value) -> Result<Value, String> {
    let mut cfg = serde_json::json!({"resume": true});
    for k in ["provider", "model", "effort"] { if !s(&a[k]).trim().is_empty() { cfg[k] = serde_json::json!(s(&a[k]).trim()); } }
    hive.update_task_config(to_tid, &cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_live_catalog_shorthands_and_preserves_unknown_pinned_models() {
        let agy = vec![
            "gemini-4-neon-xhigh".into(),
            "gemini-4-neon-medium".into(),
            "gemini-helium-low".into(),
            "gemini-helium-medium".into(),
            "gemini-helium-high".into(),
            "gemini-pro-orchestrator-neon".into(),
            "claude-sonnet-5-5-medium".into(),
            "claude-opus-5-5-high".into(),
        ];
        assert_eq!(match_catalog_model("antigravity", &agy, "gemini-helium", "low").as_deref(), Some("gemini-helium-low"));
        assert_eq!(match_catalog_model("antigravity", &agy, "gemini-4-helium", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium", "low").as_deref(), Some("gemini-helium-low"));
        assert_eq!(match_catalog_model("antigravity", &agy, "helium", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "neon", "medium").as_deref(), Some("gemini-4-neon-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "sonnet", "medium").as_deref(), Some("claude-sonnet-5-5-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "pinned-version", "low"), None);
        assert_eq!(extract_inline_effort("gemini-helium-low"), Some("low"));
        assert_eq!(extract_inline_effort("Gemini Helium (Medium)"), Some("medium"));
    }
}
