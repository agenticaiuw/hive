use super::guidance::missing_subagent_runtime_error;
use super::*;
use crate::{
    db::Db,
    hive::{Engine, Hive},
};
use serde_json::json;

#[test]
fn matches_live_catalog_shorthands_and_preserves_unknown_pinned_models() {
    let agy = vec![
        "gemini-4-neon-xhigh".into(),
        "gemini-4-neon-medium".into(),
        "gemini-4-carbon-high".into(),
        "gemini-4-carbon-medium".into(),
        "gemini-helium-low".into(),
        "gemini-helium-medium".into(),
        "gemini-helium-high".into(),
        "gemini-pro-orchestrator-neon".into(),
        "claude-sonnet-5-5-medium".into(),
        "claude-opus-5-5-high".into(),
    ];
    assert_eq!(match_catalog_model("antigravity", &agy, "gemini-helium", "low").as_deref(), Some("gemini-helium-low"));
    assert_eq!(match_catalog_model("antigravity", &agy, "gemini-4-helium", "medium").as_deref(), Some("gemini-helium-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium", "low").as_deref(), Some("gemini-helium-low"));
    assert_eq!(match_catalog_model("antigravity", &agy, "helium", "medium").as_deref(), Some("gemini-helium-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "neon", "medium").as_deref(), Some("gemini-4-neon-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "sonnet", "medium").as_deref(), Some("claude-sonnet-5-5-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "pinned-version", "low"), None);
    assert_eq!(extract_inline_effort("gemini-helium-low"), Some("low"));
    assert_eq!(extract_inline_effort("Gemini Helium (Medium)"), Some("medium"));
    assert_eq!(extract_inline_effort("Gemini 4 Neon (XHigh)"), Some("xhigh"));
    assert_eq!(extract_inline_effort("Gemini Carbon (High)"), Some("high"));
    assert_eq!(extract_inline_effort("Claude Sonnet 4.5 (Medium)"), Some("medium"));

    // Display names normalize to canonical catalog slugs and respect blank/matching/explicit effort.
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "medium").as_deref(), Some("gemini-helium-medium"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Helium (Medium)", "high").as_deref(), Some("gemini-helium-high"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini 4 Neon (XHigh)", "").as_deref(), Some("gemini-4-neon-xhigh"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Gemini Carbon (High)", "").as_deref(), Some("gemini-4-carbon-high"));
    assert_eq!(match_catalog_model("antigravity", &agy, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-5-5-medium"));
    let agy_with_45 = vec!["claude-sonnet-4-5-medium".into(), "claude-sonnet-5-5-medium".into()];
    assert_eq!(match_catalog_model("antigravity", &agy_with_45, "Claude Sonnet 4.5 (Medium)", "").as_deref(), Some("claude-sonnet-4-5-medium"));
    // Even with an empty catalog, Antigravity display names slugify instead of leaking spaces/parentheses.
    assert_eq!(match_catalog_model("antigravity", &[], "Gemini Helium (Medium)", "").as_deref(), Some("gemini-helium-medium"));
    assert_eq!(canonicalize_display_model("Gemini Helium (Medium)"), "gemini-helium");
    assert_eq!(canonicalize_display_model("Gemini 4 Neon (XHigh)"), "gemini-4-neon");
    assert_eq!(canonicalize_display_model("Claude Sonnet 4.5 (Medium)"), "claude-sonnet-4-5");
    assert_eq!(canonicalize_display_model("gemini-helium"), "gemini-helium");
}

#[test]
fn resolves_direct_runtime_display_names_without_leaking_parent_effort_or_parens() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&[
        "gemini-4-neon-xhigh", "gemini-4-neon-medium",
        "gemini-4-carbon-high", "gemini-4-carbon-medium",
        "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high",
        "claude-sonnet-5-5-medium",
    ]);
    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"});
    // Omitting effort with a display name extracts inline effort instead of inheriting parent's xhigh.
    assert_eq!(
        resolve_direct_runtime(&hive, &json!({"model": "Gemini Helium (Medium)"}), Some(&parent)),
        ("antigravity".into(), "gemini-helium".into(), "medium".into())
    );
    // Explicit provider/model/effort with display names normalize to canonical family slugs.
    assert_eq!(
        resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini 4 Neon (XHigh)", "effort": "xhigh"}), Some(&parent)),
        ("antigravity".into(), "gemini-4-neon".into(), "xhigh".into())
    );
    assert_eq!(
        resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Gemini Carbon (High)", "effort": "high"}), Some(&parent)),
        ("antigravity".into(), "gemini-4-carbon".into(), "high".into())
    );
    assert_eq!(
        resolve_direct_runtime(&hive, &json!({"provider": "antigravity", "model": "Claude Sonnet 4.5 (Medium)", "effort": "medium"}), Some(&parent)),
        ("antigravity".into(), "claude-sonnet-5-5".into(), "medium".into())
    );
    // Guidance states provider/model/effort are required and lists live canonical slugs.
    let guidance = build_runtime_model_guidance(&hive, &parent, false);
    assert!(guidance.contains("REQUIRED") && guidance.contains("spawn_subagent(title, prompt, provider, model, effort)"));
    assert!(guidance.contains("gemini-helium") && guidance.contains("gemini-4-carbon") && guidance.contains("gemini-4-neon"));
    // Missing runtime error lists missing fields and live catalog.
    let err = missing_subagent_runtime_error(&hive, "antigravity", &["model", "effort"]);
    assert!(err.contains("missing: model, effort") && err.contains("antigravity:") && err.contains("gemini-helium"));
}

#[test]
fn quota_annotations_db_drops_and_scorecard_wire_into_lead_orchestrator_and_manager() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&[
        "claude-opus-5-5-high",
        "gemini-4-neon-high",
        "gemini-4-carbon-medium",
        "gemini-helium-low",
    ]);
    let ts = crate::db::now();
    // 1. Live quota snapshot with low-quota (<15%) Gemini Flash/Helium bucket + healthy Gemini Pro/Neon bucket.
    let _ = crate::ops::put_object(&hive, &json!({
        "kind": "quota_snapshot",
        "scope": "",
        "status": "open",
        "title": "Quota snapshot",
        "data": {
            "providers": {
                "antigravity": {
                    "available": true,
                    "buckets": [
                        {"group": "Gemini", "id": "gemini-pro", "label": "Gemini Pro", "remaining_pct": 85, "reset_time": "6h"},
                        {"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 10, "reset_time": "2h"}
                    ]
                },
                "codex": {
                    "available": true,
                    "buckets": [
                        {"group": "Codex", "id": "codex-primary", "label": "Codex Primary (5h)", "remaining_pct": 0, "reset_time": "4h"}
                    ]
                }
            }
        }
    }));
    // 2. Recent DB quota drop on Antigravity third-party model (even though quota snapshot omits a Claude bucket!).
    hive.db.run(
        "insert into tasks(title,quote,status,needs_is_error,why,provider,model,mode,at,updated) values('Sub A','q','dropped',1,'Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s.','antigravity','claude-opus-5-5','direct',?,?)",
        crate::args!(ts - 60_000, ts - 60_000),
    );
    // 3. 14-day empirical scorecard runs for gemini-4-neon (3/3 done, ~5m median).
    for i in 0..3 {
        hive.db.run(
            "insert into tasks(title,quote,status,provider,model,mode,active_ms,at,updated) values(?,'q','done','antigravity','gemini-4-neon','direct',300000,?,?)",
            crate::args!(format!("Run {i}"), ts - 3_600_000, ts - 1_000_000 + i),
        );
    }

    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
    let guidance = build_runtime_model_guidance(&hive, &parent, false);
    assert!(guidance.contains("claude-opus-5-5") && guidance.contains("EXHAUSTED (resets in"), "expected EXHAUSTED tag on claude-opus-5-5:\n{guidance}");
    assert!(guidance.contains("gemini-helium") && guidance.contains("LOW QUOTA (<15%: 10%"), "expected LOW QUOTA tag on gemini-helium:\n{guidance}");
    assert!(guidance.contains("gemini-4-neon") && guidance.contains("100% done/3") && guidance.contains("5m med"), "expected 14d scorecard on gemini-4-neon:\n{guidance}");
    assert!(!guidance.contains("gemini-4-neon [high] (EXHAUSTED"), "gemini-4-neon must stay healthy when only third-party quota dropped:\n{guidance}");

    // 4. Live quota & scorecard summary surfaces exhausted/low-quota buckets and 14d scorecard cleanly.
    let summary = build_quota_and_scorecard_summary(&hive);
    assert!(summary.contains("Live provider/model quotas & 14-day empirical scorecard") && summary.contains("EXHAUSTED") && summary.contains("LOW QUOTA (<15%") && summary.contains("100% done/3"), "quota summary missing expected fields:\n{summary}");

    // 5. Failover automatically excludes exhausted claude-opus-5-5 and low-quota gemini-helium in favor of healthy gemini-4-neon.
    let next = crate::hive::router::pick_best_failover_target(&hive, "antigravity", "claude-opus-5-5", "high").unwrap();
    assert_eq!(next, ("antigravity".into(), "gemini-4-neon".into(), "high".into()));
}
