//! Model quota bucket matching, 14-day empirical scorecard, and 7-day drop-rate quarantine.
use super::error_classify::{
    classify_provider_error, is_antigravity_third_party_model, ModelQuotaState, ModelScorecard,
    ProviderErrorKind,
};
use super::health::{norm_model_family, provider_health, recent_db_quota_drops};
use super::retry_parse::{format_reset_duration, parse_retry_after_ms};
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn bucket_matches_model(provider: &str, model_fam: &str, bucket: &Value) -> bool {
    if bucket["disabled"] == true {
        return false;
    }
    let prov = provider.trim().to_ascii_lowercase();
    if prov != "antigravity" {
        return true;
    }
    super::super::model_routing::bucket_matches_antigravity_model(model_fam, bucket)
}

fn parse_bucket_reset_hint(bucket: &Value, ts: i64) -> String {
    if let Some(ra) = bucket["resets_at"].as_i64().filter(|&x| x > 0) {
        let ms = if ra > 10_000_000_000 { ra } else { ra * 1000 };
        if ms > ts { return format_reset_duration(ms - ts); }
    }
    let rt = s(&bucket["reset_time"]);
    if !rt.trim().is_empty() {
        if let Some(ms) = parse_retry_after_ms(&rt.to_ascii_lowercase()) {
            return format_reset_duration(ms);
        }
        return short(rt.trim(), 24);
    }
    String::new()
}

pub fn model_quota_status(
    hive: &Hive,
    provider: &str,
    model: &str,
    quotas: &Value,
    db_drops: &HashMap<String, (String, i64)>,
) -> ModelQuotaState {
    let prov = provider.trim().to_ascii_lowercase();
    let fam = norm_model_family(model);
    let ts = now();

    // 1. Provider-wide health (expired or cooling_down)
    let ph = provider_health(hive, &prov);
    if ph["available"].as_bool() == Some(false) {
        let until = ph["until_ms"].as_i64().unwrap_or(0);
        let reset_hint = if s(&ph["state"]) == "expired" { "re-sign in".into() } else { format_reset_duration(until.saturating_sub(ts)) };
        return ModelQuotaState::Exhausted { reason: s(&ph["reason"]), reset_hint };
    }

    // 2. Model/bucket-specific health (e.g. antigravity:third_party or antigravity:claude-opus-5-5)
    let mut scopes = Vec::new();
    if prov == "antigravity" && is_antigravity_third_party_model(&fam) {
        scopes.push("antigravity:third_party".to_string());
    }
    if !fam.is_empty() {
        scopes.push(format!("{prov}:{fam}"));
    }
    for sc in &scopes {
        let mh = provider_health(hive, sc);
        if mh["available"].as_bool() == Some(false) {
            let until = mh["until_ms"].as_i64().unwrap_or(0);
            return ModelQuotaState::Exhausted {
                reason: s(&mh["reason"]),
                reset_hint: format_reset_duration(until.saturating_sub(ts)),
            };
        }
    }

    // 3. Live provider_quotas buckets
    let mut min_pct: Option<i64> = None;
    let mut min_reset = String::new();
    if let Some(buckets) = quotas["providers"][&prov]["buckets"].as_array() {
        for b in buckets {
            if !bucket_matches_model(&prov, &fam, b) { continue; }
            if let Some(pct) = b["remaining_pct"].as_i64() {
                if min_pct.is_none_or(|cur| pct < cur) {
                    min_pct = Some(pct);
                    min_reset = parse_bucket_reset_hint(b, ts);
                }
            }
        }
    }
    if let Some(pct) = min_pct {
        if pct <= 0 {
            return ModelQuotaState::Exhausted {
                reason: "quota bucket at 0%".into(),
                reset_hint: min_reset,
            };
        }
    }

    // 4. Recent DB quota-drop fallback (only when provider API omits live healthy >=15% remaining % for this model)
    let live_healthy = min_pct.is_some_and(|p| p >= 15);
    if !live_healthy {
        let mut drop_keys = scopes;
        drop_keys.push(prov.clone());
        for k in &drop_keys {
            if let Some((reason, until)) = db_drops.get(k) {
                if *until > ts {
                    return ModelQuotaState::Exhausted { reason: reason.clone(), reset_hint: format_reset_duration(until.saturating_sub(ts)) };
                }
            }
        }
    }

    if let Some(pct) = min_pct {
        if pct < 15 {
            return ModelQuotaState::LowQuota { remaining_pct: pct, reset_hint: min_reset };
        }
    }
    ModelQuotaState::Healthy { remaining_pct: min_pct }
}

pub fn is_model_available(hive: &Hive, provider: &str, model: &str) -> bool {
    let quotas = crate::hive::quotas::provider_quotas(hive, false);
    let drops = recent_db_quota_drops(hive);
    !matches!(model_quota_status(hive, provider, model, &quotas, &drops), ModelQuotaState::Exhausted { .. })
}

/// Rolling 14-day empirical scorecard (`done%`, median duration in minutes, recent quota errors) per `(provider, model_family)`.
pub fn empirical_model_scorecard_14d(hive: &Hive) -> HashMap<(String, String), ModelScorecard> {
    let cutoff = now() - 14 * 86_400_000;
    let rows = hive.db.all(
        "select lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, \
                coalesce(nullif(t.model,''), nullif(a.model,''), '') as mdl, \
                t.status, coalesce(t.needs_is_error,0) as is_err, coalesce(t.why,'') as why, \
                coalesce(t.active_ms,0) as active_ms, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at \
         from tasks t left join agents a on a.id=t.agent_id \
         where coalesce(t.mode,'worker')!='checklist' and coalesce(t.updated,t.at,0)>=? \
           and (t.status in ('done','dropped') or coalesce(t.needs_is_error,0)=1)",
        args!(cutoff),
    );
    let mut acc: HashMap<(String, String), (i64, i64, i64, Vec<i64>)> = HashMap::new();
    for r in rows {
        let mut p = s(&r["prov"]);
        if p == "agy" { p = "antigravity".into(); }
        let m = norm_model_family(&s(&r["mdl"]));
        if p.is_empty() || m.is_empty() { continue; }
        let entry = acc.entry((p, m)).or_insert_with(|| (0, 0, 0, Vec::new()));
        let st = s(&r["status"]);
        let why = s(&r["why"]);
        if matches!(classify_provider_error(&why), ProviderErrorKind::Cooldown(_) | ProviderErrorKind::Expired) {
            entry.2 += 1;
        }
        if st == "done" {
            entry.0 += 1;
            let active = r["active_ms"].as_i64().unwrap_or(0);
            let wall = {
                let sa = r["started_at"].as_i64().unwrap_or(0);
                let ca = r["completed_at"].as_i64().unwrap_or(0);
                if sa > 0 && ca > sa { ca - sa } else { 0 }
            };
            let dur_ms = if active > 0 { active } else { wall };
            if dur_ms > 0 {
                entry.3.push(((dur_ms + 30_000) / 60_000).max(1));
            }
        } else {
            entry.1 += 1;
        }
    }
    acc.into_iter()
        .map(|(k, (done_n, fail_n, quota_err_n, mut durs))| {
            let median_mins = if durs.is_empty() {
                None
            } else {
                durs.sort_unstable();
                Some(durs[durs.len() / 2])
            };
            (k, ModelScorecard { done_n, fail_n, quota_err_n, median_mins })
        })
        .collect()
}

/// Models with >=8 completed/dropped runs in the last 7 days and >20% drop rate are auto-quarantined from default routing.
pub fn quarantined_models_7d(hive: &Hive) -> HashSet<(String, String)> {
    let cutoff = now() - 7 * 86_400_000;
    let rows = hive.db.all(
        "select lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, \
                lower(coalesce(nullif(t.model,''), nullif(a.model,''), '')) as mdl, \
                sum(case when t.status='done' then 1 else 0 end) as done_n, \
                sum(case when t.status='dropped' then 1 else 0 end) as drop_n \
         from tasks t left join agents a on a.id=t.agent_id \
         where coalesce(t.mode,'worker')!='checklist' and t.updated>=? and t.status in ('done','dropped') \
         group by prov, mdl",
        args!(cutoff),
    );
    let mut bad = HashSet::new();
    for r in rows {
        let (p, m) = (s(&r["prov"]), s(&r["mdl"]));
        let done_n = r["done_n"].as_i64().unwrap_or(0);
        let drop_n = r["drop_n"].as_i64().unwrap_or(0);
        let total = done_n + drop_n;
        if !p.is_empty() && !m.is_empty() && total >= 8 && drop_n * 5 > total {
            bad.insert((p, m));
        }
    }
    bad
}
