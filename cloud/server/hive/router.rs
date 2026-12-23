//! Deterministic provider health, quota cooldown, expired-subscription detection, and 7-day reliability routing.
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderErrorKind {
    Cooldown(i64),
    Expired,
    Other,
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
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return ProviderErrorKind::Cooldown(parse_retry_after_ms(&low).unwrap_or(15 * 60_000));
    }
    ProviderErrorKind::Other
}

fn parse_retry_after_ms(low: &str) -> Option<i64> {
    for unit in [("hour", 3_600_000i64), ("hr", 3_600_000), ("min", 60_000), ("sec", 1_000)] {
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
                    return Some((n * unit.1).clamp(60_000, 6 * 3_600_000));
                }
            }
        }
    }
    None
}

fn save_health(hive: &Hive, provider: &str, state: &str, until_ms: i64, reason: &str) {
    let prov = provider.trim().to_ascii_lowercase();
    if prov.is_empty() {
        return;
    }
    let ts = now();
    let ex = hive
        .db
        .get(
            "select id from objects where kind='provider_health' and lower(scope)=lower(?) and status!='deleted' order by id desc limit 1",
            args!(prov.clone()),
        )
        .and_then(|r| r["id"].as_i64());
    let payload = json!({
        "kind": "provider_health",
        "scope": prov,
        "status": "open",
        "title": format!("Provider health: {prov}"),
        "data": {
            "provider": prov,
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

pub fn provider_health(hive: &Hive, provider: &str) -> Value {
    let prov = provider.trim().to_ascii_lowercase();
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
}
