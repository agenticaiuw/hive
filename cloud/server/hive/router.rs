//! Deterministic provider health, model-bucket quota cooldown, expired-subscription detection,
//! 14-day empirical scorecard, and healthy failover routing.
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderErrorKind {
    Cooldown(i64),
    Expired,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelQuotaState {
    Healthy { remaining_pct: Option<i64> },
    LowQuota { remaining_pct: i64, reset_hint: String },
    Exhausted { reason: String, reset_hint: String },
}

#[derive(Debug, Clone, Default)]
pub struct ModelScorecard {
    pub done_n: i64,
    pub fail_n: i64,
    pub quota_err_n: i64,
    pub median_mins: Option<i64>,
}

impl ModelScorecard {
    pub fn total(&self) -> i64 { self.done_n + self.fail_n }
    pub fn done_pct(&self) -> i64 {
        let t = self.total();
        if t <= 0 { 100 } else { (self.done_n * 100 + t / 2) / t }
    }
}

pub fn is_third_party_quota_error(err: &str) -> bool {
    let low = err.to_ascii_lowercase();
    low.contains("third-party quota")
        || low.contains("third party quota")
        || low.contains("switch to gemini")
}

pub fn is_antigravity_third_party_model(model: &str) -> bool {
    let low = model.trim().to_ascii_lowercase();
    if low.is_empty() || low.contains("gemini") {
        return false;
    }
    ["claude", "opus", "sonnet", "haiku", "gpt", "o1-", "o3-", "o4-"]
        .iter()
        .any(|k| low.contains(k))
        || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| matches!(t, "o1" | "o3" | "o4"))
}

pub fn classify_provider_error(err: &str) -> ProviderErrorKind {
    let low = err.to_ascii_lowercase();
    if [
        "subscription expired",
        "subscription inactive",
        "plan inactive",
        "payment required",
        "402 ",
        "http 402",
        "billing",
        "invalid_grant",
        "token expired",
        "refresh token",
        "re-authenticate",
        "reauthenticate",
        "not logged in",
        "not authenticated",
        "unauthorized",
        "401 ",
        "http 401",
        "sign in again",
        "account expired",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return ProviderErrorKind::Expired;
    }
    if [
        "429",
        "rate limit",
        "rate_limit",
        "quota",
        "usage limit",
        "too many requests",
        "resource_exhausted",
        "capacity",
        "overloaded",
        "try again in",
        "try again at",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return ProviderErrorKind::Cooldown(parse_retry_after_ms(&low).unwrap_or(15 * 60_000));
    }
    ProviderErrorKind::Other
}

fn parse_compact_hms_ms(low: &str) -> Option<i64> {
    // Matches strings like "143h10m51s", "2h30m", "45m12s", "24h"
    let bytes = low.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut total_ms = 0i64;
            let mut matched = false;
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                let d_start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() { j += 1; }
                let Ok(n) = low[d_start..j].parse::<i64>() else { break; };
                if j >= bytes.len() { break; }
                let unit = bytes[j] as char;
                let mult = match unit {
                    'd' => 86_400_000i64,
                    'h' => 3_600_000,
                    'm' => 60_000,
                    's' => 1_000,
                    _ => 0,
                };
                if mult == 0 { break; }
                // Avoid matching words like "10mb" or "5ms" or "3d" inside model names unless followed by delimiter or digit.
                let next_ok = j + 1 >= bytes.len()
                    || !bytes[j + 1].is_ascii_alphabetic()
                    || matches!(bytes[j + 1] as char, 'h' | 'm' | 's');
                if !next_ok || (unit == 'd' && j + 1 < bytes.len() && bytes[j + 1].is_ascii_alphabetic()) {
                    break;
                }
                total_ms = total_ms.saturating_add(n.saturating_mul(mult));
                matched = true;
                j += 1;
            }
            if matched && total_ms > 0 {
                // Ensure preceding char wasn't alphanumeric (avoid "gpt4h" or hex).
                let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                if prev_ok {
                    return Some(total_ms.clamp(60_000, 14 * 86_400_000));
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

fn parse_retry_after_ms(low: &str) -> Option<i64> {
    if let Some(ms) = parse_compact_hms_ms(low) {
        return Some(ms);
    }
    for unit in [("day", 86_400_000i64), ("hour", 3_600_000i64), ("hr", 3_600_000), ("min", 60_000), ("sec", 1_000)] {
        if let Some(pos) = low.find(unit.0) {
            let num: String = low[..pos]
                .chars()
                .rev()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if let Ok(n) = num.parse::<i64>() {
                if n > 0 {
                    return Some((n * unit.1).clamp(60_000, 14 * 86_400_000));
                }
            }
        }
    }
    None
}

pub fn format_reset_duration(rem_ms: i64) -> String {
    if rem_ms <= 0 {
        return String::new();
    }
    let mins = (rem_ms + 59_999) / 60_000;
    if mins < 60 {
        format!("{mins}m")
    } else if mins < 48 * 60 {
        let hrs = mins / 60;
        let rm = mins % 60;
        if rm >= 10 { format!("{hrs}h{rm}m") } else { format!("{hrs}h") }
    } else {
        let days = (mins + 720) / 1440;
        format!("{days}d")
    }
}

fn norm_model_family(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canon = super::model_routing::canonicalize_display_model(trimmed);
    super::strip_effort_suffix(&canon).trim().to_ascii_lowercase()
}

fn save_health(hive: &Hive, scope: &str, state: &str, until_ms: i64, reason: &str) {
    let sc = scope.trim().to_ascii_lowercase();
    if sc.is_empty() {
        return;
    }
    let ts = now();
    let ex = hive
        .db
        .get(
            "select id from objects where kind='provider_health' and lower(scope)=lower(?) and status!='deleted' order by id desc limit 1",
            args!(sc.clone()),
        )
        .and_then(|r| r["id"].as_i64());
    let payload = json!({
        "kind": "provider_health",
        "scope": sc,
        "status": "open",
        "title": format!("Provider health: {sc}"),
        "data": {
            "provider": sc,
            "state": state,
            "until_ms": until_ms,
            "reason": short(reason.trim(), 220),
            "updated_at": ts,
        }
    });
    match ex {
        Some(id) => { let _ = ops::update_object(hive, id, &payload); }
        None => { let _ = ops::put_object(hive, &payload); }
    }
}

pub fn record_provider_failure(hive: &Hive, provider: &str, err: &str) -> ProviderErrorKind {
    let kind = classify_provider_error(err);
    match kind {
        ProviderErrorKind::Cooldown(ms) => save_health(hive, provider, "cooling_down", now() + ms, err),
        ProviderErrorKind::Expired => save_health(hive, provider, "expired", 0, err),
        ProviderErrorKind::Other => {}
    }
    kind
}

/// Records provider or model-bucket failure without falsely blacklisting healthy Antigravity Gemini models
/// when only Antigravity's third-party model quota (e.g. `claude-opus-5-5`) is exhausted.
pub fn record_model_failure(hive: &Hive, provider: &str, model: &str, err: &str) -> ProviderErrorKind {
    let prov = provider.trim().to_ascii_lowercase();
    let fam = norm_model_family(model);
    let kind = classify_provider_error(err);
    match kind {
        ProviderErrorKind::Cooldown(ms) => {
            let until = now() + ms;
            if prov == "antigravity" && (is_third_party_quota_error(err) || is_antigravity_third_party_model(&fam)) {
                save_health(hive, "antigravity:third_party", "cooling_down", until, err);
                if !fam.is_empty() {
                    save_health(hive, &format!("antigravity:{fam}"), "cooling_down", until, err);
                }
            } else {
                save_health(hive, &prov, "cooling_down", until, err);
                if !fam.is_empty() {
                    save_health(hive, &format!("{prov}:{fam}"), "cooling_down", until, err);
                }
            }
        }
        ProviderErrorKind::Expired => save_health(hive, &prov, "expired", 0, err),
        ProviderErrorKind::Other => {}
    }
    kind
}

pub fn record_provider_healthy(hive: &Hive, provider: &str) {
    let prov = provider.trim().to_ascii_lowercase();
    if prov.is_empty() {
        return;
    }
    let has_issue = hive
        .db
        .get(
            "select json_extract(data_json,'$.state') as st from objects where kind='provider_health' and lower(scope)=lower(?) and status!='deleted' order by id desc limit 1",
            args!(prov.clone()),
        )
        .is_some_and(|r| matches!(s(&r["st"]).as_str(), "cooling_down" | "expired"));
    if has_issue {
        save_health(hive, &prov, "healthy", 0, "");
    }
}

pub fn provider_health(hive: &Hive, scope: &str) -> Value {
    let prov = scope.trim().to_ascii_lowercase();
    let Some(row) = hive.db.get(
        "select data_json from objects where kind='provider_health' and lower(scope)=lower(?) and status!='deleted' order by id desc limit 1",
        args!(prov.clone()),
    ) else {
        return json!({"provider": prov, "state": "healthy", "available": true, "until_ms": 0, "reason": ""});
    };
    let d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let st = s(&d["state"]);
    let until = d["until_ms"].as_i64().unwrap_or(0);
    let ts = now();
    if st == "cooling_down" && until > 0 && ts >= until {
        return json!({"provider": prov, "state": "healthy", "available": true, "until_ms": 0, "reason": ""});
    }
    let avail = !matches!(st.as_str(), "cooling_down" | "expired");
    json!({
        "provider": prov,
        "state": if st.is_empty() { "healthy" } else { st.as_str() },
        "available": avail,
        "until_ms": until,
        "reason": s(&d["reason"]),
    })
}

pub fn is_provider_available(hive: &Hive, provider: &str) -> bool {
    provider_health(hive, provider)["available"].as_bool().unwrap_or(true)
}

/// Scans recent task failures & logs (last 6 hours) for quota/rate-limit drops so models are flagged
/// EXHAUSTED even when provider APIs omit explicit remaining percentages (e.g. "Third-party quota reached").
pub fn recent_db_quota_drops(hive: &Hive) -> HashMap<String, (String, i64)> {
    let ts = now();
    let cutoff = ts - 6 * 3_600_000;
    let mut out: HashMap<String, (String, i64)> = HashMap::new();
    let mut ingest = |mut prov: String, mdl: &str, why: &str, at: i64| {
        if prov == "agy" { prov = "antigravity".into(); }
        if prov.is_empty() || !matches!(classify_provider_error(why), ProviderErrorKind::Cooldown(_) | ProviderErrorKind::Expired) { return; }
        let fam = norm_model_family(mdl);
        let mut record = |key: String| {
            let until = at.saturating_add(parse_retry_after_ms(&why.to_ascii_lowercase()).unwrap_or(60 * 60_000));
            if until > ts { out.entry(key).and_modify(|e| { if until > e.1 { *e = (short(why, 160), until); } }).or_insert_with(|| (short(why, 160), until)); }
        };
        if prov == "antigravity" && (is_third_party_quota_error(why) || is_antigravity_third_party_model(&fam)) {
            record("antigravity:third_party".into());
            if !fam.is_empty() { record(format!("antigravity:{fam}")); }
        } else {
            record(prov.clone());
            if !fam.is_empty() { record(format!("{prov}:{fam}")); }
        }
    };
    for r in hive.db.all("select lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, coalesce(nullif(t.model,''), nullif(a.model,''), '') as mdl, coalesce(t.why,'') as why, coalesce(t.updated,t.at,0) as at from tasks t left join agents a on a.id=t.agent_id where coalesce(t.updated,t.at,0)>=? and trim(coalesce(t.why,''))!='' and (coalesce(t.needs_is_error,0)=1 or t.status in ('needs','dropped')) order by coalesce(t.updated,t.at,0) desc limit 60", args!(cutoff)) {
        ingest(s(&r["prov"]), &s(&r["mdl"]), &s(&r["why"]), r["at"].as_i64().unwrap_or(0));
    }
    for r in hive.db.all("select lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, coalesce(nullif(t.model,''), nullif(a.model,''), '') as mdl, l.text as why, l.at as at from log l join tasks t on t.id=l.task_id left join agents a on a.id=t.agent_id where l.at>=? and l.who='hive' and l.text like 'Turn failed:%' order by l.id desc limit 40", args!(cutoff)) {
        let raw_why = s(&r["why"]);
        ingest(s(&r["prov"]), &s(&r["mdl"]), raw_why.strip_prefix("Turn failed:").unwrap_or(&raw_why).trim(), r["at"].as_i64().unwrap_or(0));
    }
    out
}

fn bucket_matches_model(provider: &str, model_fam: &str, bucket: &Value) -> bool {
    if bucket["disabled"] == true {
        return false;
    }
    let prov = provider.trim().to_ascii_lowercase();
    if prov != "antigravity" {
        return true;
    }
    super::model_routing::bucket_matches_antigravity_model(model_fam, bucket)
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

    // 4. Recent DB quota-drop detection (even when provider APIs omit explicit remaining %)
    let mut drop_keys = scopes;
    drop_keys.push(prov.clone());
    for k in &drop_keys {
        if let Some((reason, until)) = db_drops.get(k) {
            if *until > ts {
                return ModelQuotaState::Exhausted {
                    reason: reason.clone(),
                    reset_hint: format_reset_duration(until.saturating_sub(ts)),
                };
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
    let quotas = crate::api::provider_quotas(hive, false);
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
        matches!(super::model_routing::classify_routing_tier(&spec, is_sub), super::model_routing::RoutingTier::FastDeviceControl | super::model_routing::RoutingTier::FastReadOnlyScan | super::model_routing::RoutingTier::FastBulkScrape)
    });
    pick_best_failover_target_inner(hive, cur_provider, cur_model, cur_effort, prefer_fast)
}

fn pick_best_failover_target_inner(hive: &Hive, cur_provider: &str, cur_model: &str, cur_effort: &str, prefer_fast: bool) -> Option<(String, String, String)> {
    let cur_p = cur_provider.trim().to_ascii_lowercase();
    let cur_fam = norm_model_family(cur_model);
    let cur_is_default = super::provider_default(&cur_p).is_some_and(|(dm, _)| cur_fam.eq_ignore_ascii_case(&norm_model_family(dm)));
    let want_heavy = !prefer_fast && (matches!(cur_effort.trim().to_ascii_lowercase().as_str(), "high" | "xhigh" | "max" | "ultra") || cur_is_default || (!cur_fam.is_empty() && !super::model_routing::is_fast_tier_model(&cur_fam) && matches!(cur_effort.trim().to_ascii_lowercase().as_str(), "" | "default")));
    let quotas = crate::api::provider_quotas(hive, false);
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
        if models.is_empty() && stub { if let Some((dm, _)) = super::provider_default(prov) { models.push(dm.to_string()); } }
        let prov_def_fam = super::provider_default(prov).map(|(dm, _)| norm_model_family(dm)).unwrap_or_default();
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
            let (is_fast, is_prov_default, is_3p) = (super::model_routing::is_fast_tier_model(&fam), !prov_def_fam.is_empty() && fam.eq_ignore_ascii_case(&prov_def_fam), prov == "antigravity" && is_antigravity_third_party_model(&fam));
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

pub fn health_map(hive: &Hive) -> Value {
    json!({
        "antigravity": provider_health(hive, "antigravity"),
        "claude": provider_health(hive, "claude"),
        "codex": provider_health(hive, "codex"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    fn test_hive() -> std::sync::Arc<Hive> {
        Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new())
    }

    #[test]
    fn classifies_and_routes_around_cooldown_and_expired_subscriptions() {
        let hive = test_hive();
        assert_eq!(classify_provider_error("HTTP 402 subscription expired — please renew"), ProviderErrorKind::Expired);
        assert!(matches!(classify_provider_error("429 rate limit exceeded, try again in 10 min"), ProviderErrorKind::Cooldown(600_000)));
        assert!(matches!(classify_provider_error("Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s."), ProviderErrorKind::Cooldown(ms) if ms > 140 * 3_600_000));
        assert_eq!(classify_provider_error("syntax error in main.rs"), ProviderErrorKind::Other);

        record_provider_failure(&hive, "codex", "HTTP 401 unauthorized: token expired");
        assert!(!is_provider_available(&hive, "codex"));
        assert_eq!(provider_health(&hive, "codex")["state"], "expired");

        record_provider_failure(&hive, "claude", "429 quota exceeded, try again in 5 min");
        assert!(!is_provider_available(&hive, "claude"));
        assert_eq!(provider_health(&hive, "claude")["state"], "cooling_down");

        assert_eq!(pick_healthy_failover(&hive, "codex", &["claude", "antigravity", "codex"]).as_deref(), Some("antigravity"));
        record_provider_healthy(&hive, "codex");
        assert!(is_provider_available(&hive, "codex"));
    }

    #[test]
    fn third_party_quota_on_antigravity_fails_over_to_gemini_without_blacklisting_provider() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-4-neon-high", "gemini-4-carbon-medium", "gemini-helium-low"]);
        let kind = record_model_failure(
            &hive,
            "antigravity",
            "claude-opus-5-5",
            "Third-party quota reached. Please switch to Gemini models or upgrade your subscription to increase your limits. Resets in 143h10m51s.",
        );
        assert!(matches!(kind, ProviderErrorKind::Cooldown(_)));
        // Provider-wide Antigravity stays healthy while third-party bucket is exhausted!
        assert!(is_provider_available(&hive, "antigravity"));
        assert!(!is_model_available(&hive, "antigravity", "claude-opus-5-5"));
        assert!(is_model_available(&hive, "antigravity", "gemini-4-neon"));

        let target = pick_best_failover_target(&hive, "antigravity", "claude-opus-5-5", "high").expect("should pick gemini-4-neon");
        assert_eq!(target, ("antigravity".into(), "gemini-4-neon".into(), "high".into()));
    }

    #[test]
    fn quarantines_models_exceeding_20_percent_7d_drop_rate() {
        let hive = test_hive();
        let ts = now();
        for i in 0..7 {
            hive.db.run("insert into tasks(title,quote,status,provider,model,mode,at,updated) values('ok','q','done','codex','gpt-bad','worker',?,?)", args!(ts, ts + i));
        }
        for i in 0..3 {
            hive.db.run("insert into tasks(title,quote,status,provider,model,mode,at,updated) values('bad','q','dropped','codex','gpt-bad','worker',?,?)", args!(ts, ts + 20 + i));
        }
        let bad = quarantined_models_7d(&hive);
        assert!(bad.contains(&("codex".into(), "gpt-bad".into())));
    }

    #[test]
    fn failover_for_phone_control_task_prefers_healthy_fast_helium_over_heavy_neon() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-4-neon-high", "gemini-4-carbon-medium", "gemini-helium-low", "gemini-helium-medium"]);
        let ts = now();
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Record iPhone AlphaApp onboarding',?, 'direct')", args!(ts, json!({"parent_task_id": 1}).to_string()));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,provider,model,effort,mode,at,updated) values(?,'alpha-app','Record iPhone video','Use phone_open_app and phone_screenshot to tap onboarding','[\"phone\"]','normal','working','antigravity','claude-opus-5-5','high','direct',?,?)", args!(req, ts, ts));
        record_model_failure(&hive, "antigravity", "claude-opus-5-5", "Third-party quota reached. Resets in 10h.");
        assert_eq!(
            pick_best_failover_target_for_task(&hive, tid, "antigravity", "claude-opus-5-5", "high"),
            Some(("antigravity".into(), "gemini-helium".into(), "medium".into()))
        );
    }

    #[test]
    fn antigravity_3p_weekly_bucket_never_taints_gemini_availability_or_failover() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["claude-opus-5-5-high", "gpt-5-high", "o3", "o4-mini", "gemini-4-neon-high", "gemini-4-carbon-medium", "gemini-helium-low"]);
        let _ = ops::put_object(&hive, &json!({
            "kind": "quota_snapshot",
            "scope": "",
            "status": "open",
            "title": "Quota snapshot",
            "data": {
                "providers": {
                    "antigravity": {
                        "available": true,
                        "buckets": [
                            {"group": "Gemini", "id": "gemini-weekly", "label": "Gemini Weekly", "remaining_pct": 58, "reset_time": "3d"},
                            {"group": "Gemini", "id": "gemini-5h", "label": "Gemini 5h", "remaining_pct": 25, "reset_time": "2h"},
                            {"group": "Claude and GPT", "id": "3p-weekly", "label": "Claude and GPT Weekly", "description": "Third-party provider Pro quota", "remaining_pct": 0, "reset_time": "4d"}
                        ]
                    }
                }
            }
        }));
        assert!(is_model_available(&hive, "antigravity", "gemini-4-neon"));
        assert!(is_model_available(&hive, "antigravity", "gemini-4-carbon"));
        assert!(is_model_available(&hive, "antigravity", "gemini-helium"));
        for tp in ["claude-opus-5-5", "gpt-5", "o3", "o4-mini"] {
            assert!(!is_model_available(&hive, "antigravity", tp), "3P model {tp} must be exhausted by 3p-weekly");
        }
        assert_eq!(
            pick_best_failover_target(&hive, "antigravity", "claude-opus-5-5", "high"),
            Some(("antigravity".into(), "gemini-4-neon".into(), "high".into()))
        );
        // Bare `3p-weekly` without "Claude"/"GPT" words also isolates 3P vs Gemini cleanly.
        let bare = json!({"providers": {"antigravity": {"available": true, "buckets": [{"id": "gemini-weekly", "remaining_pct": 58}, {"id": "3p-weekly", "label": "3p-weekly", "remaining_pct": 0, "reset_time": "4d"}]}}});
        let drops = HashMap::new();
        assert_eq!(model_quota_status(&hive, "antigravity", "gemini-4-neon", &bare, &drops), ModelQuotaState::Healthy { remaining_pct: Some(58) });
        assert!(matches!(model_quota_status(&hive, "antigravity", "claude-opus-5-5", &bare, &drops), ModelQuotaState::Exhausted { ref reset_hint, .. } if reset_hint == "4d"));
    }

    #[test]
    fn failover_uses_dynamic_fast_tier_and_provider_default_for_bulk_scrape_and_future_slugs() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
        hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-next-fast-low", "gemini-next-fast-medium", "gemini-next-heavy-high"]);
        let ts = now();
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Bulk scrape directory',?, 'direct')", args!(ts, json!({"parent_task_id": 1}).to_string()));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,provider,model,effort,mode,at,updated) values(?,'demo','Bulk scrape listings','Scrape 150 vendor pages into data/vendors.json','[\"vm\"]','normal','working','antigravity','claude-opus-5-5','high','direct',?,?)", args!(req, ts, ts));
        hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_config',?,'open','fp',?,?,?)", args!(format!("task_footprint:{tid}"), json!({"writes": ["data/vendors.json"]}).to_string(), ts, ts));
        record_model_failure(&hive, "antigravity", "claude-opus-5-5", "Third-party quota reached. Resets in 8h.");
        assert_eq!(pick_best_failover_target_for_task(&hive, tid, "antigravity", "claude-opus-5-5", "high"), Some(("antigravity".into(), "gemini-next-fast".into(), "medium".into())));
    }
}
