//! Quota & scorecard prompt blocks, subagent runtime validation, and worker routing guidance.
use super::adaptive::resolve_direct_runtime;
use super::quota_buckets::{
    configured_providers, format_model_annotations, format_provider_catalog,
    format_provider_catalog_with_state,
};
use super::super::{model_family, router, Hive};
use hive_protocol::str_val as s;
use serde_json::Value;

/// Subagent routing cost bias (`fast` default, `balanced`, or `quality`).
// @synthesis: Parameterize subagent routing guidance via CostBias (fast | balanced | quality), defaulting to fast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBias { Fast, Balanced, Quality }

impl CostBias {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "balanced" => Self::Balanced,
            "quality" => Self::Quality,
            _ => Self::Fast,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Fast => "fast", Self::Balanced => "balanced", Self::Quality => "quality" }
    }
}

/// Resolves active `cost_bias` from `hive_config` (`model_cost_bias`) or `HIVE_MODEL_COST_BIAS`, defaulting to `Fast`.
pub fn resolve_cost_bias(hive: &Hive) -> CostBias {
    if let Some(v) = hive.db.get(
        "select coalesce(json_extract(data_json,'$.cost_bias'), json_extract(data_json,'$.value')) as b from objects where kind='hive_config' and scope='model_cost_bias' order by id desc limit 1",
        &[],
    ).map(|r| s(&r["b"])).filter(|x| !x.trim().is_empty()) {
        return CostBias::parse(&v);
    }
    std::env::var("HIVE_MODEL_COST_BIAS").ok().map(|v| CostBias::parse(&v)).unwrap_or(CostBias::Fast)
}

/// Builds a concise live quota + 14-day empirical model scorecard block for Orchestrator,
/// Consolidation Manager, and Lead Agents so all control-plane agents route around exhausted buckets.
pub fn build_quota_and_scorecard_summary(hive: &Hive) -> String {
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let db_drops = router::recent_db_quota_drops(hive);
    let scorecard = router::empirical_model_scorecard_14d(hive);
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
    // Allow `"auto"` for `model` and/or `effort` (routed adaptively); only reject omitted/blank values.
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
    let cur_fam = model_family(&eng, &resolved_m);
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

    let cost_bias = resolve_cost_bias(hive);
    let bias_rule = match cost_bias {
        CostBias::Fast => "Default MOST subagents to a healthy fast-tier model from the live catalog above with `low` or `medium` effort (or `\"auto\"`): Phone-control (`phone_*`, iPhone/screen recording/tapping loops), interactive GUI/browser automation (`mac_input`, `browser_click`, `browser_type`), bulk web scraping/crawling/batch extraction, read-only lookups/audits/mockups/research/triage, AND simple/bounded UI, CSS, layout, spacing, alignment, copy, button/badge, icon/SVG, or 1–2 file tweaks. Reserve flagship models (`medium` or `high`) strictly for complex multi-file architecture, concurrency/distributed state, subtle debugging, ML/math/compilers, security, or high-risk migrations — avoid `xhigh`/`max` on routine subagents.",
        CostBias::Balanced => "Use healthy fast-tier models (`low`/`medium` effort) for Phone-control (`phone_*`), GUI/browser automation, bulk web scraping, and read-only lookups/triage; use balanced mid-tier models for standard implementation and debugging; reserve flagship models (`medium`/`high`) for complex architecture, concurrency, ML/math/compilers, security, or high-risk migrations.",
        CostBias::Quality => "Prioritize quality (`medium`/`high` effort on healthy mid-tier or flagship models) for implementation, debugging, reviews, and architecture; reserve fast-tier models strictly for purely mechanical Phone-control (`phone_*`), GUI/browser click loops, or bulk web scraping unless rigor is required.",
    };

    format!(
        "\nRuntime & subagent model routing (cost_bias=`{}`):\n\
         - Your current runtime: `{prov}` · `{cur_fam}` · effort=`{cur_eff}`.\n\
         {catalog_lines}\
         - Live quota & scorecard awareness: NEVER pick models tagged `EXHAUSTED`; avoid `LOW QUOTA (<15%)` unless required. Prefer the highest-scoring healthy available provider/model (auto-routing around exhausted third-party buckets to healthy native models).\n\
         - `provider`, `model`, and `effort` are REQUIRED on every `spawn_subagent(title, prompt, provider, model, effort)` call — deliberately choose a provider, canonical model slug from the live catalog above (never parenthesized display names), and reasoning effort (or `\"auto\"` for adaptive routing) to match task complexity and conserve weekly quota instead of inheriting a flagship model blindly. {bias_rule}\n\
         - Split unrelated deliverables (e.g. website/UI edits vs long video renders or ML training) into separate disjoint subagents with minimal `writes[]` so fast tracks run in parallel instead of queueing behind slow jobs.\n\
         - To switch an already-running subagent's provider, model, or effort live as complexity or latency needs change, call `handoff(action=\"reconfigure\", task=<id>, provider=..., model=..., effort=...)`.\n",
        cost_bias.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use serde_json::json;

    #[test]
    fn cost_bias_defaults_fast_and_respects_hive_config_override() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        assert_eq!(resolve_cost_bias(&hive), CostBias::Fast);
        let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
        assert!(build_runtime_model_guidance(&hive, &parent, false).contains("cost_bias=`fast`"));
        let _ = crate::ops::put_object(&hive, &json!({"kind": "hive_config", "scope": "model_cost_bias", "status": "open", "title": "Model cost bias", "data": {"cost_bias": "quality"}}));
        assert_eq!(resolve_cost_bias(&hive), CostBias::Quality);
        let qg = build_runtime_model_guidance(&hive, &parent, false);
        assert!(qg.contains("cost_bias=`quality`") && qg.contains("Prioritize quality"));
    }
}
