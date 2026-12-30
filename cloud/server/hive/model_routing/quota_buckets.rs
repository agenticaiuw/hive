//! Antigravity/third-party quota bucket isolation and live catalog annotation formatting.
use super::catalog_match::canonicalize_display_model;
use super::super::{router, strip_effort_suffix, Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::HashMap;

fn quota_bucket_tokens(bucket: &Value) -> Vec<String> {
    format!("{} {} {} {}", s(&bucket["group"]), s(&bucket["id"]), s(&bucket["label"]), s(&bucket["description"]))
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

pub(crate) fn is_third_party_quota_bucket(bucket: &Value) -> bool {
    let toks = quota_bucket_tokens(bucket);
    let hay = toks.join(" ");
    hay.contains("third party")
        || toks.iter().any(|t| {
            matches!(t.as_str(), "3p" | "thirdparty" | "claude" | "anthropic" | "gpt" | "openai" | "o1" | "o3" | "o4")
                || t.starts_with("gpt")
                || t.starts_with("claude")
                || t.starts_with("3p")
        })
}

pub(crate) fn is_third_party_model_slug(model: &str) -> bool {
    let fam = strip_effort_suffix(&canonicalize_display_model(model)).trim().to_ascii_lowercase();
    if fam.is_empty() || fam.contains("gemini") { return false; }
    router::is_antigravity_third_party_model(&fam)
        || fam.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| {
            matches!(t, "claude" | "opus" | "sonnet" | "haiku" | "gpt" | "o1" | "o3" | "o4")
                || t.starts_with("gpt")
                || t.starts_with("claude")
        })
}

pub(crate) fn bucket_matches_antigravity_model(model: &str, bucket: &Value) -> bool {
    let fam = strip_effort_suffix(&canonicalize_display_model(model)).trim().to_ascii_lowercase();
    let is_3p_bucket = is_third_party_quota_bucket(bucket);
    if fam.is_empty() { return !is_3p_bucket; }
    if is_third_party_model_slug(&fam) { return is_3p_bucket; }
    if is_3p_bucket { return false; }
    let toks = quota_bucket_tokens(bucket);
    let is_flash_model = fam.contains("flash") || fam.contains("helium");
    let is_pro_model = fam.contains("neon") || fam.contains("carbon") || fam.contains("pro");
    let mentions_flash = toks.iter().any(|t| matches!(t.as_str(), "flash" | "helium"));
    let mentions_pro = toks.iter().any(|t| matches!(t.as_str(), "pro" | "neon" | "carbon"));
    if mentions_flash && !mentions_pro && is_pro_model { return false; }
    if mentions_pro && !mentions_flash && is_flash_model { return false; }
    toks.iter().any(|t| matches!(t.as_str(), "gemini" | "google" | "neon" | "carbon" | "helium" | "flash" | "pro")) || (!mentions_flash && !mentions_pro)
}

pub(crate) fn scoped_model_quota_status(
    hive: &Hive,
    prov: &str,
    model: &str,
    quotas: &Value,
    db_drops: &HashMap<String, (String, i64)>,
) -> router::ModelQuotaState {
    router::model_quota_status(hive, prov, model, quotas, db_drops)
}

pub(super) fn format_model_annotations(
    hive: &Hive,
    prov: &str,
    model: &str,
    quotas: &Value,
    db_drops: &HashMap<String, (String, i64)>,
    scorecard: &HashMap<(String, String), router::ModelScorecard>,
) -> String {
    let mut tags: Vec<String> = Vec::new();
    match scoped_model_quota_status(hive, prov, model, quotas, db_drops) {
        router::ModelQuotaState::Exhausted { reset_hint, .. } => {
            if reset_hint.is_empty() {
                tags.push("EXHAUSTED".into());
            } else {
                tags.push(format!("EXHAUSTED (resets in {reset_hint})"));
            }
        }
        router::ModelQuotaState::LowQuota { remaining_pct, reset_hint } => {
            if reset_hint.is_empty() {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%)"));
            } else {
                tags.push(format!("LOW QUOTA (<15%: {remaining_pct}%, resets in {reset_hint})"));
            }
        }
        router::ModelQuotaState::Healthy { remaining_pct } => {
            if let Some(pct) = remaining_pct {
                if pct <= 50 {
                    tags.push(format!("{pct}% quota"));
                }
            }
        }
    }
    let fam = strip_effort_suffix(&canonicalize_display_model(model)).to_ascii_lowercase();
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

pub(super) fn format_provider_catalog(hive: &Hive, prov: &str, limit: usize) -> String {
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let db_drops = router::recent_db_quota_drops(hive);
    let scorecard = router::empirical_model_scorecard_14d(hive);
    format_provider_catalog_with_state(hive, prov, limit, &quotas, &db_drops, &scorecard)
}

pub(super) fn format_provider_catalog_with_state(
    hive: &Hive,
    prov: &str,
    limit: usize,
    quotas: &Value,
    db_drops: &HashMap<String, (String, i64)>,
    scorecard: &HashMap<(String, String), router::ModelScorecard>,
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

pub(super) fn configured_providers(hive: &Hive, primary: &str) -> Vec<String> {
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
