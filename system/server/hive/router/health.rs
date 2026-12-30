//! Provider and model-bucket health persistence, cooldown checks, and recent DB quota-drop scans.
use super::error_classify::{
    classify_provider_error, classify_provider_error_at, default_cooldown_ms,
    is_antigravity_third_party_model, is_third_party_quota_error, ProviderErrorKind,
};
use super::retry_parse::{parse_calendar_reset_ms, parse_retry_after_until_ms};
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) fn norm_model_family(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canon = super::super::model_routing::canonicalize_display_model(trimmed);
    super::super::strip_effort_suffix(&canon).trim().to_ascii_lowercase()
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
    let (st, reason, ts) = (s(&d["state"]), s(&d["reason"]), now());
    let mut until = d["until_ms"].as_i64().unwrap_or(0);
    if st == "cooling_down" && !reason.is_empty() {
        let low = reason.to_ascii_lowercase();
        let upd = d["updated_at"].as_i64().unwrap_or(0);
        let inferred = if upd > 0 {
            parse_retry_after_until_ms(&low, upd).unwrap_or_else(|| upd.saturating_add(default_cooldown_ms(&low)))
        } else {
            parse_calendar_reset_ms(&low, ts).map(|dur| ts.saturating_add(dur)).unwrap_or(0)
        };
        if inferred > until { until = inferred; }
    }
    if st == "cooling_down" && until > 0 && ts >= until {
        return json!({"provider": prov, "state": "healthy", "available": true, "until_ms": 0, "reason": ""});
    }
    let avail = !matches!(st.as_str(), "cooling_down" | "expired");
    json!({"provider": prov, "state": if st.is_empty() { "healthy" } else { st.as_str() }, "available": avail, "until_ms": until, "reason": reason})
}

pub fn is_provider_available(hive: &Hive, provider: &str) -> bool {
    provider_health(hive, provider)["available"].as_bool().unwrap_or(true)
}

fn infer_error_provider(why: &str) -> Option<&'static str> {
    if is_third_party_quota_error(why) { return Some("antigravity"); }
    let low = why.to_ascii_lowercase();
    if low.contains("using codex") || low.contains("chatgpt.com/explore/plus") || low.contains("codex usage limit") || low.contains("openai") { return Some("codex"); }
    if low.contains("antigravity") { return Some("antigravity"); }
    if low.contains("anthropic") || low.contains("claude.ai") { return Some("claude"); }
    None
}

fn parse_switched_from_provider(text: &str) -> Option<&'static str> {
    let from = text.strip_prefix("Auto-switched provider from ")?.split(" to ").next()?.trim().to_ascii_lowercase();
    match from.as_str() { "codex" => Some("codex"), "claude" => Some("claude"), "antigravity" | "agy" => Some("antigravity"), _ => None }
}

/// Scans recent task failures & logs (last 6 hours) for quota/rate-limit drops so models are flagged
/// EXHAUSTED even when provider APIs omit explicit remaining percentages (e.g. "Third-party quota reached").
pub fn recent_db_quota_drops(hive: &Hive) -> HashMap<String, (String, i64)> {
    let (ts, cutoff) = (now(), now() - 6 * 3_600_000);
    let mut healthy_since: HashMap<String, i64> = HashMap::new();
    for r in hive.db.all("select lower(scope) as sc, coalesce(updated,0) as obj_upd, coalesce(cast(json_extract(data_json,'$.updated_at') as integer),0) as data_upd from objects where kind='provider_health' and status!='deleted' and lower(coalesce(json_extract(data_json,'$.state'),''))='healthy'", &[]) {
        let (sc, h_at) = (s(&r["sc"]), r["data_upd"].as_i64().unwrap_or(0).max(r["obj_upd"].as_i64().unwrap_or(0)));
        if !sc.is_empty() && h_at > 0 { healthy_since.entry(sc).and_modify(|v| *v = (*v).max(h_at)).or_insert(h_at); }
    }
    let mut out: HashMap<String, (String, i64)> = HashMap::new();
    let mut ingest = |mut prov: String, mut mdl: String, why: &str, at: i64| {
        if prov == "agy" { prov = "antigravity".into(); }
        if !matches!(classify_provider_error_at(why, at.max(1)), ProviderErrorKind::Cooldown(_) | ProviderErrorKind::Expired) { return; }
        if let Some(inferred) = infer_error_provider(why) {
            if !prov.eq_ignore_ascii_case(inferred) { prov = inferred.into(); mdl.clear(); }
        }
        if prov.is_empty() { return; }
        let (fam, low) = (norm_model_family(&mdl), why.to_ascii_lowercase());
        let until = parse_retry_after_until_ms(&low, at).unwrap_or_else(|| at.saturating_add(default_cooldown_ms(&low).max(60 * 60_000)));
        let mut record = |key: String| {
            if healthy_since.get(&key).is_some_and(|&h| h > at) || until <= ts { return; }
            out.entry(key).and_modify(|e| { if until > e.1 { *e = (short(why, 160), until); } }).or_insert_with(|| (short(why, 160), until));
        };
        if prov == "antigravity" && (is_third_party_quota_error(why) || is_antigravity_third_party_model(&fam)) {
            record("antigravity:third_party".into());
            if !fam.is_empty() { record(format!("antigravity:{fam}")); }
        } else {
            record(prov.clone());
            if !fam.is_empty() { record(format!("{prov}:{fam}")); }
        }
    };
    for r in hive.db.all("select lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, coalesce(nullif(t.model,''), nullif(a.model,''), '') as mdl, coalesce(t.why,'') as why, coalesce(t.updated,t.at,0) as at from tasks t left join agents a on a.id=t.agent_id where coalesce(t.updated,t.at,0)>=? and trim(coalesce(t.why,''))!='' and (coalesce(t.needs_is_error,0)=1 or t.status='needs') order by coalesce(t.updated,t.at,0) desc limit 60", args!(cutoff)) {
        ingest(s(&r["prov"]), s(&r["mdl"]), &s(&r["why"]), r["at"].as_i64().unwrap_or(0));
    }
    for r in hive.db.all("select l.id as lid, l.task_id, lower(coalesce(nullif(t.provider,''), nullif(a.kind,''), '')) as prov, coalesce(nullif(t.model,''), nullif(a.model,''), '') as mdl, l.text as why, l.at as at from log l join tasks t on t.id=l.task_id left join agents a on a.id=t.agent_id where l.at>=? and l.who='hive' and l.text like 'Turn failed:%' order by l.id desc limit 40", args!(cutoff)) {
        let raw_why = s(&r["why"]);
        let why = raw_why.strip_prefix("Turn failed:").unwrap_or(&raw_why).trim();
        let (lid, tid, at) = (r["lid"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0));
        let (mut prov, mut mdl) = (s(&r["prov"]), s(&r["mdl"]));
        if tid > 0 && lid > 0 {
            let sws = hive.db.all("select text from log where task_id=? and id>? and who='hive' and (text like 'Auto-switched provider from %' or text like 'Auto-switched to %' or text like 'Switched to %') order by id asc limit 2", args!(tid, lid));
            if !sws.is_empty() {
                if let Some(orig) = sws.iter().find_map(|sw| parse_switched_from_provider(&s(&sw["text"]))).or_else(|| infer_error_provider(why)) { prov = orig.into(); mdl.clear(); }
                else { continue; }
            }
        }
        ingest(prov, mdl, why, at);
    }
    out
}

pub fn health_map(hive: &Hive) -> Value {
    json!({
        "antigravity": provider_health(hive, "antigravity"),
        "claude": provider_health(hive, "claude"),
        "codex": provider_health(hive, "codex"),
    })
}
