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
        ("-ultra", "ultra"), ("(ultra)", "ultra"), (" ultra", "ultra"),
        ("-minimal", "minimal"), ("(minimal)", "minimal"), (" minimal", "minimal"),
        ("-none", "none"), ("(none)", "none"), (" none", "none"),
    ] {
        if low.ends_with(suffix) {
            return Some(eff);
        }
    }
    None
}

fn is_display_model_name(raw: &str) -> bool {
    raw.chars().any(|c| c.is_whitespace() || matches!(c, '(' | ')'))
}

/// Normalizes human display names like `"Gemini Helium (Medium)"` or `"Claude Sonnet 4.5 (Medium)"`
/// into a clean lowercase hyphenated family slug (`"gemini-helium"`, `"claude-sonnet-4-5"`),
/// while leaving canonical/pinned slugs untouched.
pub(crate) fn canonicalize_display_model(raw: &str) -> String {
    let trimmed = raw.trim();
    if !is_display_model_name(trimmed) {
        return trimmed.to_string();
    }
    let mut base = trimmed;
    let low = base.to_ascii_lowercase();
    for suffix in [
        "(xhigh)", "(high)", "(medium)", "(low)", "(max)", "(ultra)", "(minimal)", "(none)",
        "-xhigh", "-high", "-medium", "-low", "-max", "-ultra", "-minimal", "-none",
        " xhigh", " high", " medium", " low", " max", " ultra", " minimal", " none",
    ] {
        if low.ends_with(suffix) {
            base = base[..base.len() - suffix.len()].trim();
            break;
        }
    }
    let parts: Vec<String> = base
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if parts.is_empty() { trimmed.to_string() } else { parts.join("-") }
}

/// Matches a requested model name, display label, or natural shorthand (e.g., `"helium"`,
/// `"gemini-4-helium"`, `"Gemini Helium (Medium)"`, `"Gemini Carbon (High)"`, `"sonnet"`)
/// against the provider's live discovered catalog.
/// Returns `None` when nothing in the catalog matches an explicit raw slug so pinned/custom IDs
/// pass through untouched, while display names with spaces/parentheses always normalize cleanly.
pub fn match_catalog_model(provider: &str, raw_models: &[String], requested: &str, effort: &str) -> Option<String> {
    let req = requested.trim();
    if req.is_empty() {
        return None;
    }
    let inline_eff = extract_inline_effort(req);
    let eff = match effort.trim() {
        "" => inline_eff.unwrap_or(""),
        e if e.eq_ignore_ascii_case("default") => inline_eff.unwrap_or(""),
        e => e,
    };
    let is_display = is_display_model_name(req);
    if raw_models.is_empty() {
        if provider == "antigravity" && is_display {
            let fam = canonicalize_display_model(req);
            return Some(if !eff.is_empty() { format!("{fam}-{eff}") } else { fam });
        }
        return None;
    }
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
        // Collect unique base families and score token-subset matches (prefer exact version match, fewest extra tokens).
        let mut families: Vec<&str> = Vec::new();
        for m in raw_models {
            let f = strip_effort_suffix(m);
            if !families.contains(&f) {
                families.push(f);
            }
        }
        if let Some(best_family) = families
            .into_iter()
            .filter_map(|fam| {
                let ft = alpha_tokens(fam);
                let ver_ok = versions_compatible(req, fam);
                if (ver_ok || is_display) && req_toks.iter().all(|rt| ft.iter().any(|x| x == rt)) {
                    let extra = ft.len().saturating_sub(req_toks.len());
                    let ver_pen = usize::from(!ver_ok) * 50;
                    // Strongly prefer non-orchestrator models unless the caller asked for orchestrator.
                    let orch_pen = usize::from(ft.iter().any(|x| x == "orchestrator") && !req_toks.iter().any(|x| x == "orchestrator")) * 10;
                    Some((ver_pen + extra + orch_pen, fam))
                } else {
                    None
                }
            })
            .min_by_key(|(score, _)| *score)
            .map(|(_, fam)| fam)
        {
            if let Some(resolved) = resolve_agy_model(raw_models, best_family, eff) {
                return Some(resolved);
            }
        }
        if is_display {
            let fam = canonicalize_display_model(req);
            return Some(if !eff.is_empty() { format!("{fam}-{eff}") } else { fam });
        }
        return None;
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
            let ver_ok = versions_compatible(req, m);
            if (ver_ok || is_display) && req_toks.iter().all(|rt| mt.iter().any(|x| x == rt)) {
                let ver_pen = usize::from(!ver_ok) * 50;
                Some((ver_pen + mt.len().saturating_sub(req_toks.len()), m))
            } else {
                None
            }
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, m)| m.clone())
}

fn format_model_annotations(
    hive: &Hive,
    prov: &str,
    model: &str,
    quotas: &Value,
    db_drops: &std::collections::HashMap<String, (String, i64)>,
    scorecard: &std::collections::HashMap<(String, String), super::router::ModelScorecard>,
) -> String {
    let mut tags: Vec<String> = Vec::new();
    match super::router::model_quota_status(hive, prov, model, quotas, db_drops) {
        super::router::ModelQuotaState::Exhausted { reset_hint, .. } => {
            if reset_hint.is_empty() {
                tags.push("EXHAUSTED".into());
            } else {
                tags.push(format!("EXHAUSTED (resets in {reset_hint})"));
            }
        }
        super::router::ModelQuotaState::LowQuota { remaining_pct, reset_hint } => {
            if reset_hint.is_empty() {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%)"));
            } else {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%, resets in {reset_hint})"));
            }
        }
        super::router::ModelQuotaState::Healthy { remaining_pct } => {
            if let Some(pct) = remaining_pct {
                if pct <= 50 {
                    tags.push(format!("{pct}% quota"));
                }
            }
        }
    }
    let fam = super::strip_effort_suffix(&canonicalize_display_model(model)).to_ascii_lowercase();
    if let Some(sc) = scorecard.get(&(prov.to_ascii_lowercase(), fam)) {
        if sc.total() >= 2 || sc.quota_err_n > 0 {
            let mut bits = Vec::new();
            if sc.total() >= 2 {
                bits.push(format!("{}% done/{}", sc.done_pct(), sc.total()));
            }
            if let Some(med) = sc.median_mins {
                bits.push(format!("{med}m med"));
            }
            if sc.quota_err_n > 0 {
                bits.push(format!("{} quota err{}", sc.quota_err_n, if sc.quota_err_n == 1 { "" } else { "s" }));
            }
            if !bits.is_empty() {
                tags.push(bits.join(", "));
            }
        }
    }
    if tags.is_empty() { String::new() } else { format!(" ({})", tags.join("; ")) }
}

fn format_provider_catalog(hive: &Hive, prov: &str, limit: usize) -> String {
    let quotas = crate::api::provider_quotas(hive, false);
    let db_drops = super::router::recent_db_quota_drops(hive);
    let scorecard = super::router::empirical_model_scorecard_14d(hive);
    format_provider_catalog_with_state(hive, prov, limit, &quotas, &db_drops, &scorecard)
}

fn format_provider_catalog_with_state(
    hive: &Hive,
    prov: &str,
    limit: usize,
    quotas: &Value,
    db_drops: &std::collections::HashMap<String, (String, i64)>,
    scorecard: &std::collections::HashMap<(String, String), super::router::ModelScorecard>,
) -> String {
    let models = hive.provider_models(prov);
    let efforts_map = hive.provider_efforts(prov);
    let star_eff = efforts_map.get("*").cloned().unwrap_or_default();
    models
        .iter()
        .take(limit)
        .map(|m| {
            let effs = efforts_map.get(m).filter(|v| !v.is_empty()).unwrap_or(&star_eff);
            let ann = format_model_annotations(hive, prov, m, quotas, db_drops, scorecard);
            if effs.is_empty() {
                format!("{m}{ann}")
            } else {
                format!("{m} [{}]{ann}", effs.join("|"))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Builds a concise live quota + 14-day empirical model scorecard block for Orchestrator,
/// Consolidation Manager, and Lead Agents so all control-plane agents route around exhausted buckets.
pub fn build_quota_and_scorecard_summary(hive: &Hive) -> String {
    let quotas = crate::api::provider_quotas(hive, false);
    let db_drops = super::router::recent_db_quota_drops(hive);
    let scorecard = super::router::empirical_model_scorecard_14d(hive);
    let provs = configured_providers(hive, hive.engine_name());
    let mut lines: Vec<String> = Vec::new();
    for prov in &provs {
        let cat = format_provider_catalog_with_state(hive, prov, 10, &quotas, &db_drops, &scorecard);
        if !cat.is_empty() {
            lines.push(format!("- `{prov}`: {cat}"));
            continue;
        }
        let ann = format_model_annotations(hive, prov, "", &quotas, &db_drops, &scorecard);
        if !ann.is_empty() {
            lines.push(format!("- `{prov}`{ann}"));
        }
    }
    // Surface any live quota buckets or recent DB drops on providers outside `provs` (e.g. codex/claude snapshots).
    for (p, pval) in quotas["providers"].as_object().into_iter().flatten() {
        if provs.iter().any(|x| x.eq_ignore_ascii_case(p)) { continue; }
        let b_str: Vec<String> = pval["buckets"].as_array().into_iter().flatten().filter_map(|b| {
            let pct = b["remaining_pct"].as_i64()?;
            let lbl = s(&b["label"]);
            let tag = if pct <= 0 { "EXHAUSTED".into() } else if pct < 15 { format!("LOW QUOTA (<15%: {pct}%)") } else { format!("{pct}%") };
            Some(format!("{lbl}: {tag}"))
        }).collect();
        if !b_str.is_empty() {
            lines.push(format!("- `{p}` quotas: {}", b_str.join(", ")));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "Live provider/model quotas & 14-day empirical scorecard:\n{}\n\
         - Auto-failover routing rule: NEVER pick models tagged `EXHAUSTED`; avoid `LOW QUOTA (<15%)` unless required. Route to the highest-scoring healthy available provider/model.",
        lines.join("\n")
    )
}

fn configured_providers(hive: &Hive, primary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in [primary, hive.engine_name()] {
        if !p.is_empty() && !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    }
    let stub = hive.is_stub();
    for other in ["antigravity", "claude", "codex"] {
        if out.iter().any(|x| x == other) {
            continue;
        }
        let available = if stub {
            hive.model_cache.lock().unwrap().contains_key(other)
        } else {
            hive.resolve_engine(other).is_ok()
        };
        if available {
            out.push(other.to_string());
        }
    }
    out
}

/// Builds an actionable validation error when `spawn_subagent` omits `provider`, `model`, or `effort`,
/// listing the missing parameter(s) and live available providers/models/efforts from `hive`.
pub(crate) fn missing_subagent_runtime_error(hive: &Hive, parent_provider: &str, missing: &[&str]) -> String {
    let mut sections: Vec<String> = Vec::new();
    for prov in configured_providers(hive, parent_provider) {
        let cat = format_provider_catalog(hive, &prov, 12);
        if !cat.is_empty() {
            sections.push(format!("{prov}: {cat}"));
        } else {
            let effs = hive.provider_efforts(&prov).get("*").cloned().unwrap_or_default();
            let eff_str = if effs.is_empty() { "low|medium|high|xhigh".into() } else { effs.join("|") };
            sections.push(format!("{prov} (efforts: {eff_str})"));
        }
    }
    let catalog_hint = if sections.is_empty() {
        "Use a configured provider (antigravity|claude|codex), canonical model slug, and effort (low|medium|high|xhigh|max).".to_string()
    } else {
        format!("Live available providers/models/efforts — {}.", sections.join(" ; "))
    };
    format!(
        "spawn_subagent requires explicit non-empty `provider`, `model`, and `effort` (missing: {}). {} Retry with canonical model slugs (not display names).",
        missing.join(", "),
        catalog_hint
    )
}

pub(crate) fn validate_subagent_runtime(hive: &Hive, task: i64, a: &Value) -> Result<(), String> {
    let missing: Vec<&str> = ["provider", "model", "effort"]
        .into_iter()
        .filter(|k| s(&a[*k]).trim().is_empty())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let p_prov = hive
        .db
        .get("select provider from tasks where id=?", crate::args!(task))
        .map(|r| s(&r["provider"]))
        .unwrap_or_default();
    Err(missing_subagent_runtime_error(hive, &p_prov, &missing))
}

pub(crate) fn apply_origin_runtime(hive: &Hive, req: &mut Value, origin_task: i64) {
    let origin_row = (origin_task > 0)
        .then(|| hive.db.get("select provider, model, effort from tasks where id=?", crate::args!(origin_task)))
        .flatten();
    let (prov, mdl, eff) = resolve_direct_runtime(hive, req, origin_row.as_ref());
    if !prov.is_empty() { req["provider"] = serde_json::json!(prov); }
    if !mdl.is_empty() { req["model"] = serde_json::json!(mdl); } else if let Some(obj) = req.as_object_mut() { obj.remove("model"); }
    if !eff.is_empty() { req["effort"] = serde_json::json!(eff); } else if let Some(obj) = req.as_object_mut() { obj.remove("effort"); }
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
    let mut catalog_lines = String::new();
    let primary_cat = format_provider_catalog(hive, prov, 12);
    if !primary_cat.is_empty() {
        catalog_lines.push_str(&format!("- Live `{prov}` models & efforts: {primary_cat}.\n"));
    }
    let mut other_parts: Vec<String> = Vec::new();
    for other in configured_providers(hive, prov).into_iter().filter(|p| p != prov) {
        let cat = format_provider_catalog(hive, &other, 8);
        if !cat.is_empty() {
            other_parts.push(format!("`{other}`: {cat}"));
        }
    }
    if !other_parts.is_empty() {
        catalog_lines.push_str(&format!("- Other configured providers: {}.\n", other_parts.join("; ")));
    }

    format!(
        "\nRuntime & subagent model routing:\n\
         - Your current runtime: `{prov}` · `{cur_fam}` · effort=`{cur_eff}`.\n\
         {catalog_lines}\
         - Live quota & scorecard awareness: NEVER pick models tagged `EXHAUSTED`; avoid `LOW QUOTA (<15%)` unless required. Prefer the highest-scoring healthy available provider/model (auto-routing around exhausted buckets such as Antigravity third-party Claude quota to healthy Gemini models).\n\
         - `provider`, `model`, and `effort` are REQUIRED on every `spawn_subagent(title, prompt, provider, model, effort)` call — deliberately choose a provider, canonical model slug from the live catalog above (never parenthesized display names), and reasoning effort to match task complexity and latency needs instead of inheriting blindly. Use faster/lighter models and `low`/`medium` effort for latency-sensitive, interactive, routine coding, fetching, search, or extraction work; reserve flagship models and `high`/`xhigh`/`max` effort for complex architecture, deep debugging, or subtle reasoning.\n\
         - To switch an already-running subagent's provider, model, or effort live as complexity or latency needs change, call `handoff(action=\"reconfigure\", task=<id>, provider=..., model=..., effort=...)`.\n"
    )
}


/// Resolves (provider, model, effort) for a new direct session or child subagent.
/// Preserves parent inheritance when omitted, avoids inheriting incompatible models on provider
/// switch, normalizes display names to canonical slugs, and defaults effort to inline suffix
/// or "medium" when a different model is chosen.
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
    let Ok(eng) = hive.resolve_engine(&provider) else {
        let fallback_m = if raw_model.is_empty() { String::new() } else { canonicalize_display_model(&raw_model) };
        return (provider, fallback_m, raw_effort);
    };
    let canon_prov = if provider.is_empty() { String::new() } else { Hive::engine_id(&eng).to_string() };
    if raw_model.is_empty() && raw_effort.trim().is_empty() { return (canon_prov, String::new(), String::new()); }
    match hive.resolve_worker_selection(&eng, &raw_model, &raw_effort) {
        Ok((rm, re)) => {
            let stored_m = if raw_model.is_empty() {
                String::new()
            } else {
                canonicalize_display_model(super::model_family(&eng, &rm))
            };
            (canon_prov, stored_m, if raw_effort.trim().is_empty() { String::new() } else { re })
        }
        Err(_) => {
            let fallback_m = if raw_model.is_empty() { String::new() } else { canonicalize_display_model(&raw_model) };
            (canon_prov, fallback_m, super::normalize_effort(&eng, &raw_effort, ""))
        }
    }
}

pub(crate) fn reconfigure_subagent(hive: &std::sync::Arc<Hive>, to_tid: i64, a: &Value) -> Result<Value, String> {
    let mut cfg = serde_json::json!({"resume": true});
    let cur = hive.db.get("select provider, model, effort from tasks where id=?", crate::args!(to_tid));
    let has_any = ["provider", "model", "effort"].iter().any(|k| !s(&a[*k]).trim().is_empty());
    if has_any {
        let (prov, mdl, eff) = resolve_direct_runtime(hive, a, cur.as_ref());
        if !s(&a["provider"]).trim().is_empty() && !prov.is_empty() { cfg["provider"] = serde_json::json!(prov); }
        if !s(&a["model"]).trim().is_empty() && !mdl.is_empty() { cfg["model"] = serde_json::json!(mdl); }
        if (!s(&a["effort"]).trim().is_empty() || extract_inline_effort(&s(&a["model"])).is_some()) && !eff.is_empty() {
            cfg["effort"] = serde_json::json!(eff);
        }
    }
    hive.update_task_config(to_tid, &cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use serde_json::json;

    #[test]
    fn matches_live_catalog_shorthands_and_preserves_unknown_pinned_models() {
        let agy = vec![
            "gemini-4-neon-xhigh".into(),
            "gemini-4-neon-medium".into(),
            "gemini-4-carbon-high".into(),
            "gemini-4-carbon-medium".into(),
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
        assert_eq!(extract_inline_effort("Gemini 4 Neon (XHigh)"), Some("xhigh"));
        assert_eq!(extract_inline_effort("Gemini Carbon (High)"), Some("high"));
        assert_eq!(extract_inline_effort("Claude Sonnet 4.5 (Medium)"), Some("medium"));

        // Display names normalize to canonical catalog slugs and respect blank/matching/explicit effort.
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "medium").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "high").as_deref(), Some("gemini-helium-high"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini 4 Neon (XHigh)", "").as_deref(), Some("gemini-4-neon-xhigh"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Carbon (High)", "").as_deref(), Some("gemini-4-carbon-high"));
        assert_eq!(match_catalog_model("antigravity", &agy, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-5-5-medium"));
        let agy_with_45 = vec!["claude-sonnet-4-5-medium".into(), "claude-sonnet-5-5-medium".into()];
        assert_eq!(match_catalog_model("antigravity", &agy_with_45, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-4-5-medium"));
        // Even with an empty catalog, Antigravity display names slugify instead of leaking spaces/parentheses.
        assert_eq!(match_catalog_model("antigravity", &[], "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
        assert_eq!(canonicalize_display_model("Gemini Helium (Medium)"), "gemini-helium");
        assert_eq!(canonicalize_display_model("Gemini 4 Neon (XHigh)"), "gemini-4-neon");
        assert_eq!(canonicalize_display_model("Claude Sonnet 4.5 (Medium)"), "claude-sonnet-4-5");
        assert_eq!(canonicalize_display_model("gemini-helium"), "gemini-helium");
    }

    #[test]
    fn resolves_direct_runtime_display_names_without_leaking_parent_effort_or_parens() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&[
            "gemini-4-neon-xhigh", "gemini-4-neon-medium",
            "gemini-4-carbon-high", "gemini-4-carbon-medium",
            "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high",
            "claude-sonnet-5-5-medium",
        ]);
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"});
        // Omitting effort with a display name extracts inline effort instead of inheriting parent's xhigh.
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"model": "Gemini Helium (Medium)"}), Some(&parent)),
            ("antigravity".into(), "gemini-helium".into(), "medium".into())
        );
        // Explicit provider/model/effort with display names normalize to canonical family slugs.
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini 4 Neon (XHigh)", "effort": "xhigh"}), Some(&parent)),
            ("antigravity".into(), "gemini-4-neon".into(), "xhigh".into())
        );
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini Carbon (High)", "effort": "high"}), Some(&parent)),
            ("antigravity".into(), "gemini-4-carbon".into(), "high".into())
        );
        assert_eq!(
            resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Claude Sonnet 4.5 (Medium)", "effort": "medium"}), Some(&parent)),
            ("antigravity".into(), "claude-sonnet-5-5".into(), "medium".into())
        );
        // Guidance states provider/model/effort are required and lists live canonical slugs.
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("REQUIRED") && guidance.contains("spawn_subagent(title, prompt, provider, model, effort)"));
        assert!(guidance.contains("gemini-helium") && guidance.contains("gemini-4-carbon") && guidance.contains("gemini-4-neon"));
        // Missing runtime error lists missing fields and live catalog.
        let err = missing_subagent_runtime_error(&hive, "antigravity", &["model", "effort"]);
        assert!(err.contains("missing: model, effort") && err.contains("antigravity:") && err.contains("gemini-helium"));
    }

    #[test]
    fn quota_annotations_db_drops_and_scorecard_wire_into_lead_orchestrator_and_manager() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&[
            "claude-opus-5-5-high",
            "gemini-4-neon-high",
            "gemini-4-carbon-medium",
            "gemini-helium-low",
        ]);
        let ts = crate::db::now();
        // 1. Live quota snapshot with low-quota (<15%) Gemini Flash/Helium bucket + healthy Gemini Pro/Neon bucket.
        let _ = crate::ops::put_object(&hive, &json!({
            "kind": "quota_snapshot",
            "scope": "",
            "status": "open",
            "title": "Quota snapshot",
            "data": {
                "providers": {
                    "antigravity": {
                        "available": true,
                        "buckets": [
                            {"group": "Gemini", "id": "gemini-pro", "label": "Gemini Pro", "remaining_pct": 85, "reset_time": "6h"},
                            {"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 10, "reset_time": "2h"}
                        ]
                    },
                    "codex": {
                        "available": true,
                        "buckets": [
                            {"group": "Codex", "id": "codex-primary", "label": "Codex Primary (5h)", "remaining_pct": 0, "reset_time": "4h"}
                        ]
                    }
                }
            }
        }));
        // 2. Recent DB quota drop on Antigravity third-party model (even though quota snapshot omits a Claude bucket!).
        hive.db.run(
            "insert into tasks(title,quote,status,needs_is_error,why,provider,model,mode,at,updated) values('Sub A','q','dropped',1,'Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s.','antigravity','claude-opus-5-5','direct',?,?)",
            crate::args!(ts - 60_000, ts - 60_000),
        );
        // 3. 14-day empirical scorecard runs for gemini-4-neon (3/3 done, ~5m median).
        for i in 0..3 {
            hive.db.run(
                "insert into tasks(title,quote,status,provider,model,mode,active_ms,at,updated) values(?,'q','done','antigravity','gemini-4-neon','direct',300000,?,?)",
                crate::args!(format!("Run {i}"), ts - 3_600_000, ts - 1_000_000 + i),
            );
        }

        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        let guidance = build_runtime_model_guidance(&hive, &parent, false);
        assert!(guidance.contains("claude-opus-5-5") && guidance.contains("EXHAUSTED (resets in"), "expected EXHAUSTED tag on claude-opus-5-5:\n{guidance}");
        assert!(guidance.contains("gemini-helium") && guidance.contains("LOW QUOTA (<15%: 10%"), "expected LOW QUOTA tag on gemini-helium:\n{guidance}");
        assert!(guidance.contains("gemini-4-neon") && guidance.contains("100% done/3") && guidance.contains("5m med"), "expected 14d scorecard on gemini-4-neon:\n{guidance}");
        assert!(!guidance.contains("gemini-4-neon [high] (EXHAUSTED"), "gemini-4-neon must stay healthy when only third-party quota dropped:\n{guidance}");

        // 4. Orchestrator planner_input & Consolidation Manager build_manager_input both surface live quota & scorecard.
        let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Route next task','{}','new')", crate::args!(ts));
        let req = hive.db.get("select * from requests where id=?", crate::args!(req_id)).unwrap();
        let orch_in = hive.planner_input(&req);
        assert!(orch_in.contains("Live provider/model quotas & 14-day empirical scorecard") && orch_in.contains("EXHAUSTED") && orch_in.contains("LOW QUOTA (<15%"), "orchestrator input missing quota summary:\n{orch_in}");
        let mgr_in = crate::db::manager::build_manager_input(&hive, 0);
        let mgr_q = s(&mgr_in["quota_and_scorecard"]);
        assert!(mgr_q.contains("EXHAUSTED") && mgr_q.contains("LOW QUOTA (<15%") && mgr_q.contains("100% done/3"), "manager input missing quota summary:\n{mgr_q}");

        // 5. Failover automatically excludes exhausted claude-opus-5-5 and low-quota gemini-helium in favor of healthy gemini-4-neon.
        let next = crate::hive::router::pick_best_failover_target(&hive, "antigravity", "claude-opus-5-5", "high").unwrap();
        assert_eq!(next, ("antigravity".into(), "gemini-4-neon".into(), "high".into()));
    }
}
