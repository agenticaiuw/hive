//! Healthy provider and model failover target selection.
use super::error_classify::{is_antigravity_third_party_model, ModelQuotaState};
use super::health::{is_provider_available, norm_model_family, recent_db_quota_drops};
use super::quota_scorecard::{
    empirical_model_scorecard_14d, model_quota_status, quarantined_models_7d,
};
use crate::{args, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn pick_healthy_failover(hive: &Hive, current: &str, candidates: &[&str]) -> Option<String> {
    let cur = current.trim().to_ascii_lowercase();
    for &p in candidates {
        let low = p.to_ascii_lowercase();
        if low == cur {
            continue;
        }
        if is_provider_available(hive, &low) {
            return Some(low);
        }
    }
    None
}

pub fn pick_best_failover_target(hive: &Hive, cur_provider: &str, cur_model: &str, cur_effort: &str) -> Option<(String, String, String)> {
    pick_best_failover_target_inner(hive, cur_provider, cur_model, cur_effort, false)
}

/// Task-aware failover target selection: routes phone-control, GUI/browser loops, bulk scraping,
/// and bounded read-only scans to a healthy fast-tier model instead of forcing heavy flagship effort.
pub fn pick_best_failover_target_for_task(hive: &Hive, task_id: i64, cur_provider: &str, cur_model: &str, cur_effort: &str) -> Option<(String, String, String)> {
    let prefer_fast = task_id > 0 && hive.db.get(
        "select t.title, t.quote, coalesce(t.mode,'worker') as mode, coalesce(a.role,'') as agent_role, coalesce(r.context,'') as ctx, coalesce(o.data_json,'') as fp_json from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id left join objects o on o.kind='hive_config' and o.scope=('task_footprint:'||t.id) where t.id=?",
        args!(task_id),
    ).is_some_and(|row| {
        let ctx: Value = serde_json::from_str(&s(&row["ctx"])).unwrap_or(Value::Null);
        let fp: Value = serde_json::from_str(&s(&row["fp_json"])).unwrap_or(Value::Null);
        let is_sub = ctx["parent_task_id"].as_i64().unwrap_or(0) > 0 || ctx["monitor_task"].as_i64().unwrap_or(0) > 0 || !s(&ctx["handoff_from"]).trim().is_empty() || s(&row["mode"]) == "subagent" || s(&row["agent_role"]) == "subagent";
        let spec = json!({"title": s(&row["title"]), "prompt": s(&row["quote"]), "mode": if !s(&fp["mode"]).is_empty() { s(&fp["mode"]) } else { s(&ctx["subagent_mode"]) }, "role": s(&row["agent_role"]), "writes": fp["writes"]});
        matches!(super::super::model_routing::classify_routing_tier(&spec, is_sub), super::super::model_routing::RoutingTier::FastDeviceControl | super::super::model_routing::RoutingTier::FastReadOnlyScan | super::super::model_routing::RoutingTier::FastBulkScrape)
    });
    pick_best_failover_target_inner(hive, cur_provider, cur_model, cur_effort, prefer_fast)
}

fn pick_best_failover_target_inner(hive: &Hive, cur_provider: &str, cur_model: &str, cur_effort: &str, prefer_fast: bool) -> Option<(String, String, String)> {
    let cur_p = cur_provider.trim().to_ascii_lowercase();
    let cur_fam = norm_model_family(cur_model);
    let cur_is_default = super::super::provider_default(&cur_p).is_some_and(|(dm, _)| cur_fam.eq_ignore_ascii_case(&norm_model_family(dm)));
    let want_heavy = !prefer_fast && (matches!(cur_effort.trim().to_ascii_lowercase().as_str(), "high" | "xhigh" | "max" | "ultra") || cur_is_default || (!cur_fam.is_empty() && !super::super::model_routing::is_fast_tier_model(&cur_fam) && matches!(cur_effort.trim().to_ascii_lowercase().as_str(), "" | "default")));
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let db_drops = recent_db_quota_drops(hive);
    let scorecard = empirical_model_scorecard_14d(hive);
    let quarantined = quarantined_models_7d(hive);
    let stub = hive.is_stub();

    let mut candidates: Vec<(i64, String, String, String)> = Vec::new();
    for prov in ["antigravity", "claude", "codex"] {
        if !is_provider_available(hive, prov) { continue; }
        let prov_ready = if stub { prov == cur_p || hive.engine_name().eq_ignore_ascii_case(prov) || hive.model_cache.lock().unwrap().contains_key(prov) }
            else { hive.resolve_engine(prov).is_ok() && crate::setup::probe_account(&hive.state, prov).1 };
        if !prov_ready { continue; }
        let mut models = hive.provider_models(prov);
        if models.is_empty() { if let Ok(eng) = hive.resolve_engine(prov) { let (dm, _) = Hive::default_for_engine(&eng); if !dm.is_empty() { models.push(dm.to_string()); } } }
        if models.is_empty() && stub { if let Some((dm, _)) = super::super::provider_default(prov) { models.push(dm.to_string()); } }
        let prov_def_fam = super::super::provider_default(prov).map(|(dm, _)| norm_model_family(dm)).unwrap_or_default();
        let mut seen_fam: HashSet<String> = HashSet::new();
        for (idx, raw_m) in models.into_iter().enumerate() {
            let fam = norm_model_family(&raw_m);
            if fam.is_empty() || !seen_fam.insert(fam.clone()) || fam.contains("orchestrator") || (prov == cur_p && (fam == cur_fam || cur_fam.is_empty())) || quarantined.contains(&(prov.to_string(), fam.clone())) { continue; }
            let quota_score: i64 = match model_quota_status(hive, prov, &fam, &quotas, &db_drops) {
                ModelQuotaState::Exhausted { .. } => continue,
                ModelQuotaState::LowQuota { remaining_pct, .. } => -120 + remaining_pct,
                ModelQuotaState::Healthy { remaining_pct } => remaining_pct.unwrap_or(80),
            };
            let same_prov_bonus = if prov == cur_p { 45 } else { 0 };
            let sc_bonus = scorecard.get(&(prov.to_string(), fam.clone())).map(|sc| (if sc.total() >= 2 { sc.done_pct() - 50 } else { 0 }) - sc.quota_err_n * 25).unwrap_or(0);
            let (is_fast, is_prov_default, is_3p) = (super::super::model_routing::is_fast_tier_model(&fam), !prov_def_fam.is_empty() && fam.eq_ignore_ascii_case(&prov_def_fam), prov == "antigravity" && is_antigravity_third_party_model(&fam));
            let tier_bonus = if prefer_fast { if is_fast { if is_3p { 26 } else { 40 } } else if is_prov_default { 10 } else { 15 } }
                else if want_heavy { if is_prov_default { 35 } else if !is_fast { 24 - (idx.min(8) as i64) } else { 5 } }
                else if is_fast { if is_3p { 22 } else { 28 } } else if is_prov_default { 18 } else { 15 };
            let eff = if prefer_fast { if cur_effort.trim().eq_ignore_ascii_case("low") { "low".into() } else { "medium".into() } }
                else if !cur_effort.trim().is_empty() { cur_effort.trim().to_string() } else if want_heavy { "high".into() } else { "medium".into() };
            candidates.push((quota_score + same_prov_bonus + sc_bonus + tier_bonus, prov.to_string(), fam, eff));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
    candidates.into_iter().next().map(|(_, p, m, e)| (p, m, e))
}
