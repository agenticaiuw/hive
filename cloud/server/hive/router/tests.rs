use super::error_classify::{classify_provider_error_at, MAX_COOLDOWN_MS};
use super::retry_parse::days_from_civil;
use super::*;
use crate::{
    args,
    db::{now, Db},
    hive::{Engine, Hive},
    ops,
};
use serde_json::json;
use std::collections::HashMap;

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

#[test]
fn calendar_date_cooldown_and_usage_limit_floor_prevent_15m_retry_loop() {
    let now_ms = days_from_civil(2026, 12, 29).unwrap() * 86_400_000 + (19 * 3600 + 25 * 60 + 55) * 1000;
    let err = "You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at Jan 25th, 2027 9:02 PM.";
    assert!(matches!(classify_provider_error_at(err, now_ms), ProviderErrorKind::Cooldown(d) if d > 26 * 86_400_000 && d <= MAX_COOLDOWN_MS));
    for sample in ["try again at jan 25, 2027", "resets 2027-01-25", "resets at 2027-01-25t21:02:00z", "try again on 25 jan 2027 9:02 pm", "try again at jan 25th 9:02 pm"] {
        let until = parse_retry_after_until_ms(sample, now_ms).unwrap_or_else(|| panic!("failed: {sample}"));
        assert!(until > now_ms + 25 * 86_400_000 && until <= now_ms + MAX_COOLDOWN_MS, "{sample}: {until}");
    }
    assert_eq!(parse_retry_after_ms_at("resets 2027-08-01", now_ms), Some(MAX_COOLDOWN_MS));
    assert_eq!(classify_provider_error_at("You've hit your usage limit. Upgrade to Plus to continue.", now_ms), ProviderErrorKind::Cooldown(6 * 3_600_000));
    assert_eq!(classify_provider_error_at("429 too many requests", now_ms), ProviderErrorKind::Cooldown(15 * 60_000));
    assert_eq!(classify_provider_error_at("Copyright 2024. 429 rate limit, try again in 10 min", now_ms), ProviderErrorKind::Cooldown(600_000));
    assert_eq!(classify_provider_error_at("429 error: you may 3 times retry in 5 min", now_ms), ProviderErrorKind::Cooldown(300_000));
    let (hive, past_upd) = (test_hive(), now() - 20 * 60_000);
    let _ = ops::put_object(&hive, &json!({"kind": "provider_health", "scope": "codex", "status": "open", "title": "Provider health: codex", "data": {"provider": "codex", "state": "cooling_down", "until_ms": past_upd + 15 * 60_000, "reason": "You’ve hit your usage limit. Upgrade to Plus to continue using Codex.", "updated_at": past_upd}}));
    let ph = provider_health(&hive, "codex");
    assert!(ph["available"] == json!(false) && ph["until_ms"].as_i64().unwrap_or(0) >= past_upd + 6 * 3_600_000, "{ph}");
}

#[test]
fn recent_db_quota_drops_never_poisons_healthy_provider_after_failover() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-4-neon-high", "gemini-helium-medium"]);
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,at,updated) values(0,'agy','worker','Worker','working','gemini-4-neon',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,provider,model,effort,mode,at,updated) values(0,'demo','UI Fix','q','[\"vm\"]','normal','done',?,'antigravity','','high','direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.log(aid, tid, 0, "hive", "Turn failed: You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at Jan 25th, 2027 9:02 PM.");
    hive.log(aid, tid, 0, "hive", "Switched to Antigravity (gemini-4-neon · high) — resuming.");
    hive.log(aid, tid, 0, "hive", "Auto-switched provider from Codex to Antigravity (gemini-4-neon) after quota/rate limit.");
    hive.log(aid, tid, 0, "hive", "Turn failed: HTTP 429 rate limit exceeded");
    hive.log(aid, tid, 0, "hive", "Auto-switched provider from Codex to Antigravity (gemini-4-neon) after quota/rate limit.");
    let drops = recent_db_quota_drops(&hive);
    assert!(drops.contains_key("codex") && !drops.contains_key("antigravity") && !drops.contains_key("antigravity:gemini-4-neon"), "{drops:?}");
    assert!(is_model_available(&hive, "antigravity", "gemini-4-neon") && is_model_available(&hive, "antigravity", "") && !is_model_available(&hive, "codex", "gpt-5.6-luna"));
}
