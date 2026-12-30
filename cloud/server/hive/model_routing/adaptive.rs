//! Fast-tier catalog discovery, adaptive routing selection, and direct runtime resolution.
use super::catalog_match::{canonicalize_display_model, extract_inline_effort};
use super::quota_buckets::scoped_model_quota_status;
use super::tier_classify::{
    classify_routing_tier, classify_routing_tier_with_reason, is_unset_runtime,
    spec_role_kind_text, AdaptiveRoute, RoutingTier, SIMPLE_DEVICE_LOOP_TERMS,
};
use super::super::{model_family, normalize_effort, router, strip_effort_suffix, Hive};
use hive_protocol::str_val as s;
use serde_json::Value;

pub(super) fn fast_tier_rank(provider: &str, model: &str) -> Option<u8> {
    let low = model.trim().to_ascii_lowercase();
    let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    if toks.is_empty() || toks.iter().any(|t| matches!(*t, "orchestrator" | "opus" | "neon" | "pro"))
        || !toks.iter().any(|t| matches!(*t, "helium" | "flash" | "haiku" | "mini" | "nano" | "lite" | "fast" | "small" | "spark")) { return None; }
    if provider.eq_ignore_ascii_case("antigravity") {
        return Some(if router::is_antigravity_third_party_model(&low) { 3 } else if toks.iter().any(|t| matches!(*t, "helium" | "flash")) { 0 } else { 1 });
    }
    Some(if toks.iter().any(|t| matches!(*t, "flash" | "helium" | "haiku" | "mini")) { 0 } else { 1 })
}

pub fn is_fast_tier_model(model: &str) -> bool { fast_tier_rank("", model).is_some() }

fn ranked_fast_families(provider: &str, raw_models: &[String]) -> Vec<String> {
    let prov = provider.trim().to_ascii_lowercase();
    let (mut seen, mut out): (Vec<String>, Vec<(u8, usize, String)>) = (Vec::new(), Vec::new());
    for (idx, raw) in raw_models.iter().enumerate() {
        let fam = canonicalize_display_model(if prov == "antigravity" { strip_effort_suffix(raw) } else { raw.as_str() });
        if !fam.is_empty() && !seen.iter().any(|x| x.eq_ignore_ascii_case(&fam)) { seen.push(fam.clone()); if let Some(rank) = fast_tier_rank(&prov, &fam) { out.push((rank, idx, fam)); } }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, fam)| fam).collect()
}

pub fn pick_fast_catalog_model(provider: &str, raw_models: &[String]) -> Option<String> {
    ranked_fast_families(provider, raw_models).into_iter().next()
}

fn pick_healthy_fast_model(hive: &Hive, provider: &str) -> Option<String> {
    let prov = provider.trim().to_ascii_lowercase();
    let fams = ranked_fast_families(&prov, &hive.provider_models(&prov));
    if prov.is_empty() || fams.is_empty() { return None; }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), router::recent_db_quota_drops(hive), router::quarantined_models_7d(hive));
    fams.into_iter().find(|fam| !quarantined.contains(&(prov.clone(), fam.to_ascii_lowercase())) && matches!(scoped_model_quota_status(hive, &prov, fam, &quotas, &db_drops), router::ModelQuotaState::Healthy { .. }))
}

/// Principled adaptive router: healthy fast catalog tier + `medium` ONLY for bounded read-only/research/triage subagents; full rigor otherwise.
pub fn select_adaptive_route(hive: &Hive, spec: &Value, parent_row: Option<&Value>, is_subagent: bool) -> AdaptiveRoute {
    let (tier, reason) = classify_routing_tier_with_reason(spec, is_subagent);
    if tier == RoutingTier::FullRigor {
        let (mut prov, mut mdl, mut eff) = resolve_direct_runtime_base(hive, spec, parent_row);
        if prov.is_empty() { prov = hive.engine_name().into(); }
        let exp_eff = !is_unset_runtime(&s(&spec["effort"])) || extract_inline_effort(&s(&spec["model"])).is_some();
        if let Ok(eng) = hive.resolve_engine(&prov) {
            prov = Hive::engine_id(&eng).into();
            if !exp_eff && eff.trim().is_empty() { eff = normalize_effort(&eng, "high", "high"); }
            if mdl.trim().is_empty() { if let Ok((rm, re)) = hive.resolve_worker_selection(&eng, "", &eff) { mdl = canonicalize_display_model(model_family(&eng, &rm)); if !exp_eff { eff = re; } } }
        } else if !exp_eff && eff.trim().is_empty() { eff = "high".into(); }
        return AdaptiveRoute { tier, provider: prov, model: mdl, effort: eff, reason };
    }
    let (p_prov, p_mod, p_eff) = parent_row.map(|r| (s(&r["provider"]), s(&r["model"]), s(&r["effort"]))).unwrap_or_default();
    let exp_prov = s(&spec["provider"]).trim().to_string();
    let raw_prov = if !is_unset_runtime(&exp_prov) { exp_prov.clone() } else if !p_prov.trim().is_empty() { p_prov.clone() } else { hive.engine_name().into() };
    let target_eff = match tier {
        RoutingTier::FastDeviceControl => match s(&spec["effort"]).trim().to_ascii_lowercase().as_str() {
            "low" => "low",
            e if is_unset_runtime(e) => {
                let (_, _, combined) = spec_role_kind_text(spec);
                if SIMPLE_DEVICE_LOOP_TERMS.iter().any(|t| combined.contains(t)) && !["login", "signup", "checkout", "payment", "oauth", "form", "browser_type", "credential", "multi-step"].iter().any(|c| combined.contains(c)) { "low" } else { "medium" }
            }
            _ => "medium",
        },
        RoutingTier::FastBulkScrape => match s(&spec["effort"]).trim().to_ascii_lowercase().as_str() {
            "low" => "low",
            "medium" => "medium",
            _ => if spec_role_kind_text(spec).2.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| matches!(t, "login" | "auth" | "oauth" | "session" | "normalize" | "dedup")) { "medium" } else { "low" },
        },
        _ => if p_eff.trim().eq_ignore_ascii_case("low") { "low" } else { "medium" },
    };
    let (canon_prov, eng_opt) = match hive.resolve_engine(&raw_prov) { Ok(eng) => (Hive::engine_id(&eng).into(), Some(eng)), Err(_) => (raw_prov, None) };
    let resolve_pair = |base_m: &str| eng_opt.as_ref().map(|eng| {
        hive.resolve_worker_selection(eng, base_m, target_eff).map(|(rm, re)| (canonicalize_display_model(model_family(eng, &rm)), re))
            .unwrap_or_else(|_| (if base_m.is_empty() { String::new() } else { canonicalize_display_model(base_m) }, normalize_effort(eng, target_eff, target_eff)))
    }).unwrap_or_else(|| (if base_m.is_empty() { String::new() } else { canonicalize_display_model(base_m) }, target_eff.into()));
    if let Some(fast_fam) = pick_healthy_fast_model(hive, &canon_prov) {
        let (model, effort) = resolve_pair(&fast_fam);
        let fast_reason = match tier { RoutingTier::FastDeviceControl => "interactive phone/GUI/browser control -> healthy fast catalog tier", RoutingTier::FastBulkScrape => "bulk scraping/crawling/batch extraction -> healthy fast catalog tier", RoutingTier::FastBoundedUiWrite => "simple bounded UI/CSS/copy tweak -> healthy fast catalog tier", _ => "bounded read-only/research scan -> healthy fast catalog tier" };
        return AdaptiveRoute { tier, provider: canon_prov, model, effort, reason: fast_reason };
    }
    let prov_changed = !is_unset_runtime(&exp_prov) && !p_prov.trim().is_empty() && !exp_prov.eq_ignore_ascii_case(&p_prov);
    let (model, effort) = resolve_pair(if prov_changed { "" } else { &p_mod });
    let fb_reason = match tier { RoutingTier::FastDeviceControl => "interactive phone/GUI/browser control -> medium/low effort on primary model", RoutingTier::FastBulkScrape => "bulk scraping/crawling/batch extraction -> low/medium effort on primary model", _ => "bounded read-only/research scan -> medium effort on primary model" };
    AdaptiveRoute { tier, provider: canon_prov, model, effort, reason: fb_reason }
}

fn resolve_direct_runtime_base(hive: &Hive, b: &Value, parent_row: Option<&Value>) -> (String, String, String) {
    let p_prov = parent_row.map(|r| s(&r["provider"])).unwrap_or_default();
    let p_mod = parent_row.map(|r| s(&r["model"])).unwrap_or_default();
    let p_eff = parent_row.map(|r| s(&r["effort"])).unwrap_or_default();
    let clean_arg = |raw: &str| { let t = raw.trim(); if is_unset_runtime(t) { String::new() } else { t.to_string() } };
    let (exp_prov, exp_mod, exp_eff) = (clean_arg(&s(&b["provider"])), clean_arg(&s(&b["model"])), clean_arg(&s(&b["effort"])));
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
                canonicalize_display_model(model_family(&eng, &rm))
            };
            (canon_prov, stored_m, if raw_effort.trim().is_empty() { String::new() } else { re })
        }
        Err(_) => {
            let fallback_m = if raw_model.is_empty() { String::new() } else { canonicalize_display_model(&raw_model) };
            (canon_prov, fallback_m, normalize_effort(&eng, &raw_effort, ""))
        }
    }
}

/// Resolves (provider, model, effort) for a new direct session or child subagent.
/// Preserves parent inheritance when omitted, routes strictly bounded read-only/research/triage
/// subagent scans to a healthy fast tier when no explicit override is set,
/// avoids inheriting incompatible models on provider switch, normalizes display names to
/// canonical slugs, and defaults effort to inline suffix or "medium" when a different model is chosen.
pub(crate) fn resolve_direct_runtime(hive: &Hive, b: &Value, parent_row: Option<&Value>) -> (String, String, String) {
    if parent_row.is_some() && matches!(classify_routing_tier(b, true), RoutingTier::FastReadOnlyScan | RoutingTier::FastDeviceControl | RoutingTier::FastBulkScrape) {
        let route = select_adaptive_route(hive, b, parent_row, true);
        return (route.provider, route.model, route.effort);
    }
    resolve_direct_runtime_base(hive, b, parent_row)
}
