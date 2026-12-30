//! Verifier model selection, subagent capability step-up, and live reconfiguration.
use super::adaptive::{fast_tier_rank, is_fast_tier_model, resolve_direct_runtime};
use super::catalog_match::{canonicalize_display_model, extract_inline_effort};
use super::quota_buckets::{is_third_party_model_slug, scoped_model_quota_status};
use super::super::{model_family, normalize_effort, provider_default, router, strip_effort_suffix, Engine, Hive};
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn ranked_available_verifier_models(hive: &Hive, prov: &str, quotas: &Value, db_drops: &HashMap<String, (String, i64)>, quarantined: Option<&HashSet<(String, String)>>) -> Vec<String> {
    if prov.is_empty() || !router::is_provider_available(hive, prov) { return Vec::new(); }
    let def_fam = provider_default(prov).map(|(dm, _)| canonicalize_display_model(strip_effort_suffix(dm)).to_ascii_lowercase()).unwrap_or_default();
    let (mut seen, mut ranked): (Vec<String>, Vec<(u16, usize, String)>) = (Vec::new(), Vec::new());
    for (idx, raw) in hive.provider_models(prov).iter().enumerate() {
        let fam = canonicalize_display_model(if prov == "antigravity" { strip_effort_suffix(raw) } else { raw.as_str() });
        let fl = fam.to_ascii_lowercase();
        if fam.is_empty() || fl.contains("orchestrator") || seen.contains(&fl) || quarantined.is_some_and(|q| q.contains(&(prov.to_string(), fl.clone()))) { continue; }
        seen.push(fl.clone());
        let q_pen: u16 = match scoped_model_quota_status(hive, prov, &fam, quotas, db_drops) { router::ModelQuotaState::Exhausted { .. } => continue, router::ModelQuotaState::LowQuota { .. } => 100, router::ModelQuotaState::Healthy { .. } => 0 };
        let tp_pen = if prov == "antigravity" && is_third_party_model_slug(&fl) { 50 } else { 0 };
        let tier_pen: u16 = if q_pen == 0 && fast_tier_rank(prov, &fam).is_some() { fast_tier_rank(prov, &fam).unwrap() as u16 }
            else if !def_fam.is_empty() && fl == def_fam { 10 } else if fl.contains("carbon") || fl.contains("sonnet") { 11 }
            else if fl.contains("neon") || fl.contains("pro") || fl.contains("opus") { 12 } else { 14 };
        ranked.push((q_pen + tp_pen + tier_pen, idx, fam));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, f)| f).collect()
}

pub(crate) fn provider_has_available_verifier_model(hive: &Hive, provider: &str, quotas: &Value, db_drops: &HashMap<String, (String, i64)>) -> bool {
    let prov = provider.trim().to_ascii_lowercase();
    router::is_provider_available(hive, &prov) && (!ranked_available_verifier_models(hive, &prov, quotas, db_drops, None).is_empty()
        || (hive.provider_models(&prov).is_empty() && provider_default(&prov).is_some_and(|(dm, _)| !matches!(scoped_model_quota_status(hive, &prov, dm, quotas, db_drops), router::ModelQuotaState::Exhausted { .. }))))
}

pub(crate) fn select_fast_verifier_model(hive: &Hive, eng: &Engine, effort: &str) -> Result<(String, String), String> {
    let prov = Hive::engine_id(eng);
    if !router::is_provider_available(hive, prov) {
        let r = s(&router::provider_health(hive, prov)["reason"]);
        return Err(if r.is_empty() { format!("{prov} provider is unavailable") } else { format!("{prov} provider unavailable: {r}") });
    }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), router::recent_db_quota_drops(hive), router::quarantined_models_7d(hive));
    for fam in ranked_available_verifier_models(hive, prov, &quotas, &db_drops, Some(&quarantined)) {
        if let Ok(sel) = hive.resolve_worker_selection(eng, &fam, effort) { return Ok(sel); }
    }
    if hive.provider_models(prov).is_empty() {
        let (dm, de) = Hive::default_for_engine(eng);
        if !matches!(scoped_model_quota_status(hive, prov, dm, &quotas, &db_drops), router::ModelQuotaState::Exhausted { .. }) { return Ok((dm.to_string(), normalize_effort(eng, effort, de))); }
    }
    Err(format!("{prov} has no available non-exhausted verifier model"))
}

/// Steps up a subagent running a fast/lighter model or low/medium effort by one capability/effort tier
/// when `same_twice` triggers (`gate_rejections == 2`), staying within healthy live-catalog models.
pub(crate) fn step_up_subagent_tier(hive: &Hive, cur_prov: &str, cur_model: &str, cur_effort: &str) -> Option<(String, String, String)> {
    let cur_fast = is_fast_tier_model(cur_model);
    let eff_low = cur_effort.trim().to_ascii_lowercase();
    let next_effort = match eff_low.as_str() { "" | "none" | "minimal" | "low" => "medium", "medium" => "high", _ => "" };
    if !cur_fast && next_effort.is_empty() { return None; }
    let target_eff = if !next_effort.is_empty() { next_effort.to_string() } else { eff_low };
    if !cur_fast { return Some((cur_prov.to_string(), cur_model.to_string(), target_eff)); }
    let (quotas, db_drops, quarantined) = (crate::hive::quotas::provider_quotas(hive, false), router::recent_db_quota_drops(hive), router::quarantined_models_7d(hive));
    let cur_fam = canonicalize_display_model(strip_effort_suffix(cur_model)).to_ascii_lowercase();
    let mut seen = Vec::<String>::new();
    let mut best: Option<(u8, usize, String)> = None;
    for (idx, raw) in hive.provider_models(cur_prov).into_iter().enumerate() {
        let fam = canonicalize_display_model(if cur_prov.eq_ignore_ascii_case("antigravity") { strip_effort_suffix(&raw) } else { raw.as_str() });
        let fl = fam.to_ascii_lowercase();
        if fam.is_empty() || fl == cur_fam || fl.contains("orchestrator") || is_fast_tier_model(&fam) || seen.contains(&fl) { continue; }
        seen.push(fl.clone());
        if quarantined.contains(&(cur_prov.to_ascii_lowercase(), fl.clone())) { continue; }
        let q_pen = match scoped_model_quota_status(hive, cur_prov, &fam, &quotas, &db_drops) {
            router::ModelQuotaState::Exhausted { .. } => continue,
            router::ModelQuotaState::LowQuota { .. } => 10u8,
            router::ModelQuotaState::Healthy { .. } => 0u8,
        };
        let tier_rank = if fl.contains("carbon") || fl.contains("sonnet") { 0u8 } else if fl.contains("neon") || fl.contains("opus") || fl.contains("pro") { 1 } else { 2 };
        let cand = (q_pen + tier_rank, idx, fam);
        if best.as_ref().is_none_or(|b| (cand.0, cand.1) < (b.0, b.1)) { best = Some(cand); }
    }
    if let Some((_, _, fam)) = best { return Some((cur_prov.to_string(), fam, target_eff)); }
    if let Some((fp, fm, fe)) = router::pick_best_failover_target(hive, cur_prov, cur_model, &target_eff) {
        if !is_fast_tier_model(&fm) { return Some((fp, fm, fe)); }
    }
    if let Ok(eng) = hive.resolve_engine(cur_prov) {
        let (dm, de) = Hive::default_for_engine(&eng);
        let dfam = canonicalize_display_model(model_family(&eng, dm));
        if !dfam.is_empty() && !dfam.eq_ignore_ascii_case(&cur_fam) && !is_fast_tier_model(&dfam) {
            return Some((cur_prov.to_string(), dfam, if target_eff.is_empty() { de.to_string() } else { target_eff }));
        }
    }
    (!next_effort.is_empty()).then(|| (cur_prov.to_string(), cur_model.to_string(), target_eff))
}

pub(crate) fn reconfigure_subagent(hive: &Arc<Hive>, to_tid: i64, a: &Value) -> Result<Value, String> {
    let mut cfg = serde_json::json!({"resume": a["resume"].as_bool().unwrap_or(true)});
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

/// Automatically escalates a subagent running a fast/lighter model or low/medium effort
/// on its 2nd consecutive same-gate rejection (`same_twice`) and returns a log/prompt note.
pub(crate) fn escalate_subagent_on_double_rejection(hive: &Arc<Hive>, agent: i64, task: i64, tag: &str) -> String {
    let Some(tr) = hive.db.get("select t.provider, t.model, t.effort, coalesce(a.kind,'') as akind, coalesce(a.model,'') as amod, coalesce(a.effort,'') as aeff from tasks t left join agents a on a.id=t.agent_id where t.id=?", crate::args!(task)) else { return String::new(); };
    let cur_p = { let p = s(&tr["provider"]); if !p.trim().is_empty() { p } else { s(&tr["akind"]) } };
    let cur_m = { let m = s(&tr["model"]); if !m.trim().is_empty() { m } else { s(&tr["amod"]) } };
    let cur_e = { let e = s(&tr["effort"]); if !e.trim().is_empty() { e } else { s(&tr["aeff"]) } };
    let Some((np, nm, ne)) = step_up_subagent_tier(hive, &cur_p, &cur_m, &cur_e) else { return String::new(); };
    let Ok(res) = reconfigure_subagent(hive, task, &serde_json::json!({"provider": np, "model": nm, "effort": ne, "resume": false})) else { return String::new(); };
    let note = format!("Auto-escalated subagent #{task} tier from {cur_m}/{cur_e} to {}/{} after 2nd same-gate rejection ({tag}).", s(&res["model"]), s(&res["effort"]));
    hive.log(agent, task, 0, "hive", &note);
    format!("[{note}]\n")
}
