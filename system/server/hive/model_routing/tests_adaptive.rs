use super::quota_buckets::scoped_model_quota_status;
use super::*;
use crate::{
    db::Db,
    hive::{Engine, Hive},
};
use serde_json::json;

#[test]
fn adaptive_routing_routes_bounded_readonly_scans_to_healthy_fast_tier() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-neon-medium", "gemini-4-carbon-high", "gemini-helium-low", "gemini-helium-medium", "claude-haiku-4-5-medium"]);
    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"});
    assert!(is_fast_tier_model("gemini-helium-medium") && is_fast_tier_model("claude-haiku-4-5") && is_fast_tier_model("gpt-5-mini") && !is_fast_tier_model("gemini-4-neon-xhigh") && !is_fast_tier_model("claude-opus-5-5") && !is_fast_tier_model("gemini-pro-orchestrator-neon"));
    assert_eq!(pick_fast_catalog_model("antigravity", &["claude-haiku-4-5-medium".to_string(), "gemini-4-neon-xhigh".to_string(), "gemini-helium-medium".to_string()]).as_deref(), Some("gemini-helium"));
    assert_eq!(pick_fast_catalog_model("codex", &["gpt-6.1-sol".to_string(), "gpt-5-nano".to_string(), "gpt-5-mini".to_string()]).as_deref(), Some("gpt-5-mini"));
    for spec in [
        json!({"read_only": true, "title": "Scan config layout", "prompt": "List Cargo.toml paths", "writes": []}),
        json!({"role": "research", "title": "Lookup callers", "prompt": "Read source code to list callers of resolve_direct_runtime"}),
        json!({"kind": "triage", "title": "Categorize inbox", "prompt": "Group unread threads by topic", "writes": "[]"}),
        json!({"kind": "audit", "title": "Inventory plugins", "prompt": "Scan installed plugin directories and summarize versions"}),
    ] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
        assert_eq!((r.tier, r.provider.as_str(), r.model.as_str(), r.effort.as_str()), (RoutingTier::FastReadOnlyScan, "antigravity", "gemini-helium", "medium"), "spec={spec}");
        assert_eq!(resolve_direct_runtime(&hive, &spec, Some(&parent)), ("antigravity".into(), "gemini-helium".into(), "medium".into()));
    }
    for (is_sub, spec) in [
        (false, json!({"read_only": true, "role": "research", "title": "Scan repo", "prompt": "List files"})),
        (true, json!({"read_only": true, "title": "Scan repo", "model": "gemini-4-neon", "effort": "xhigh"})),
        (true, json!({"role": "research", "title": "Scan repo", "effort": "high"})),
        (true, json!({"role": "research", "title": "Scan repo", "owner_override": true})),
        (true, json!({"role": "research", "title": "Scan repo", "writes": ["README.md"]})),
        (true, json!({"role": "research", "read_only": false, "title": "Scan repo"})),
        (true, json!({"role": "subagent", "title": "Scan repo", "prompt": "List files"})),
        (true, json!({"read_only": true, "title": "Implement router", "prompt": "Edit model_routing.rs"})),
        (true, json!({"role": "research", "title": "Architecture design", "prompt": "Design lock protocol"})),
        (true, json!({"read_only": true, "title": "Verify build", "prompt": "Run cargo test and verify zero regressions"})),
        (true, json!({"read_only": true, "title": "Code review", "prompt": "Review runner.rs diff for correctness"})),
        (true, json!({"role": "research", "title": "Debug crash", "prompt": "Find root cause of token bloat"})),
        (true, json!({"kind": "audit", "title": "Security audit", "prompt": "Check auth handler for vulnerabilities"})),
    ] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), is_sub);
        assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for is_sub={is_sub} spec={spec}");
    }
    let _ = crate::ops::put_object(&hive, &json!({"kind": "quota_snapshot", "scope": "", "status": "open", "title": "Q", "data": {"providers": {"antigravity": {"available": true, "buckets": [{"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 8, "reset_time": "2h"}, {"group": "Claude", "id": "claude", "label": "Claude", "remaining_pct": 0, "reset_time": "4h"}]}}}}));
    let fb = select_adaptive_route(&hive, &json!({"read_only": true, "title": "Lookup endpoints"}), Some(&parent), true);
    let ch = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Claude { cmd: String::new(), env: vec![] }, String::new(), String::new());
    ch.model_cache.lock().unwrap().insert("claude".into(), (std::time::Instant::now(), vec!["claude-opus-5-5".into(), "claude-haiku-4-5".into()], std::collections::HashMap::new()));
    let cr = select_adaptive_route(&ch, &json!({"role": "lookup", "title": "List routes"}), Some(&json!({"provider": "claude", "model": "claude-opus-5-5", "effort": "high"})), true);
    let xh = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let xr = select_adaptive_route(&xh, &json!({"role": "triage", "title": "Group logs"}), Some(&json!({"provider": "codex", "model": "gpt-6.1-sol", "effort": "high"})), true);
    let top = select_adaptive_route(&xh, &json!({"title": "Implement parser", "prompt": "Edit lib.rs"}), None, false);
    assert_eq!((fb.model.as_str(), fb.effort.as_str(), cr.model.as_str(), cr.effort.as_str(), xr.model.as_str(), xr.effort.as_str(), top.tier, top.effort.as_str()), ("gemini-4-neon", "medium", "claude-haiku-4-5", "medium", "gpt-6.1-sol", "medium", RoutingTier::FullRigor, "high"));
}

#[test]
fn early_rollover_thresholds_prevent_bloat_and_preserve_structured_handoff_state() {
    assert_eq!((rollover_ratio_pct(0), rollover_ratio_pct(6), rollover_ratio_pct(12)), (55, 50, 45));
    assert_eq!((rollover_token_threshold(400_000, 1), rollover_token_threshold(400_000, 6), rollover_token_threshold(400_000, 12), rollover_token_threshold(1_000_000, 1), rollover_token_threshold(0, 1)), (220_000, 200_000, 180_000, 220_000, 220_000));
    assert!(!should_rollover_context(0, 400_000, 15) && !should_rollover_context(0, 0, 0) && should_rollover_context(u64::MAX, 1_000_000, 20) && !should_rollover_context(109_999, 200_000, 2) && should_rollover_context(110_000, 200_000, 2) && !should_rollover_context(99_999, 200_000, 6) && should_rollover_context(100_000, 200_000, 6));
    assert!(!should_rollover_context(89_999, 200_000, 12) && should_rollover_context(90_000, 200_000, 12) && !should_rollover_context(219_999, 1_000_000, 3) && should_rollover_context(220_000, 1_000_000, 3) && should_rollover_context(1_958_000, 1_000_000, 10));
    assert_eq!((default_context_window_tokens("antigravity", "gemini-4-neon"), default_context_window_tokens("antigravity", "claude-opus-5-5"), default_context_window_tokens("claude", "claude-opus-5-5-1m"), default_context_window_tokens("codex", "gpt-6.1-sol")), (1_000_000, 200_000, 1_000_000, 400_000));
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = crate::db::now();
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Ship adaptive routing','{}','direct')", crate::args!(ts));
    let aid = hive.db.run("insert into agents(kind,role,name,status,at,updated) values('antigravity','worker','lead','working',?,?)", crate::args!(ts, ts));
    let root_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Ship adaptive routing','Ship adaptive routing','working',?,'direct',?,?)", crate::args!(req_id, aid, ts, ts));
    hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Add fast router','q','done',?,'checklist',?,?)", crate::args!(req_id, aid, ts, ts));
    hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Add rollover helper','q','working',?,'checklist',?,?)", crate::args!(req_id, aid, ts, ts));
    hive.db.run("insert into messages(at,from_task,to_agent,to_task,kind,text,seen) values(?,?,?,?,'fact','Verified 220k ceiling stops 1958k bloat',0)", crate::args!(ts, root_tid, aid, root_tid));
    let dec = evaluate_context_rollover(235_000, 1_000_000, 8);
    assert!(dec.should_rollover && dec.threshold_tokens == 220_000 && dec.utilization_pct == 23);
    let prompt = build_rollover_handoff_prompt(&capture_rollover_handoff_state(&hive, aid, root_tid, dec, vec!["cloud/server/hive/model_routing.rs".into()]));
    assert!(prompt.contains("235k tokens") && prompt.contains("threshold 220k") && prompt.contains("Add fast router") && prompt.contains("Add rollover helper") && prompt.contains("cloud/server/hive/model_routing.rs") && prompt.contains("Verified 220k ceiling stops 1958k bloat"));
}

#[test]
fn fast_device_control_routes_phone_and_gui_subagents_to_healthy_fast_model() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-carbon-high", "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high"]);
    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
    assert!(validate_subagent_runtime(&hive, 0, &json!({"provider": "antigravity", "model": "auto", "effort": "auto"})).is_ok());
    assert!(validate_subagent_runtime(&hive, 0, &json!({"provider": "antigravity", "model": "", "effort": "auto"})).is_err());
    for (spec, exp_eff) in [
        (json!({"title": "Record iPhone flow", "prompt": "Use phone_open_app, phone_screenshot, phone_input to tap onboarding and record video", "mode": "write", "writes": ["device:iphone", "account:alpha-app"], "model": "gemini-4-neon", "effort": "high"}), "medium"),
        (json!({"title": "iPhone screen tap loop", "prompt": "Tap through feed with phone_screenshot and screen recording", "model": "auto", "effort": "auto"}), "low"),
        (json!({"title": "Desktop GUI clicker", "prompt": "Use mac_input and browser_click + browser_type to submit portal form", "mode": "write", "model": "gemini-4-neon", "effort": "xhigh"}), "medium"),
    ] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
        assert_eq!((r.tier, r.provider.as_str(), r.model.as_str(), r.effort.as_str()), (RoutingTier::FastDeviceControl, "antigravity", "gemini-helium", exp_eff), "spec={spec}");
        assert_eq!(resolve_direct_runtime(&hive, &spec, Some(&parent)), ("antigravity".into(), "gemini-helium".into(), exp_eff.into()));
    }
    for spec in [
        json!({"title": "Fix phone_screenshot Rust handler", "prompt": "Edit cloud/server/hive/tools.rs to fix phone_screenshot", "writes": ["cloud/server/hive/tools.rs"], "model": "gemini-4-neon", "effort": "high"}),
        json!({"title": "Compiler backend fix", "prompt": "Fix Rust compiler error in iphone bridge.rs", "model": "gemini-4-neon", "effort": "high"}),
        json!({"title": "Record iPhone flow", "prompt": "Use phone_screenshot and tap", "model": "gemini-4-neon", "effort": "xhigh", "preserve_rigor": true}),
    ] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
        assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for {spec}");
    }
    let guidance = build_runtime_model_guidance(&hive, &parent, false);
    assert!(guidance.contains("Phone-control") && guidance.contains("gemini-helium"));
}

#[test]
fn antigravity_3p_weekly_zero_never_taints_healthy_gemini_models_or_prompt_catalog() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-high", "gemini-4-carbon-medium", "gemini-helium-low", "claude-opus-5-5-high", "gpt-5-high", "o3", "o4-mini"]);
    let _ = crate::ops::put_object(&hive, &json!({
        "kind": "quota_snapshot", "scope": "", "status": "open", "title": "Quota snapshot",
        "data": {"providers": {"antigravity": {"available": true, "buckets": [
            {"group": "Gemini", "id": "gemini-weekly", "label": "Gemini Weekly", "remaining_pct": 58, "reset_time": "3d"},
            {"group": "Gemini", "id": "gemini-5h", "label": "Gemini 5h", "remaining_pct": 25, "reset_time": "2h"},
            {"group": "Claude and GPT", "id": "3p-weekly", "label": "Claude and GPT Weekly", "description": "Third-party provider Pro quota", "remaining_pct": 0, "reset_time": "4d"}
        ]}}}
    }));
    let quotas = crate::hive::quotas::provider_quotas(&hive, false);
    let drops = super::super::router::recent_db_quota_drops(&hive);
    for gem in ["gemini-4-neon", "gemini-4-carbon", "gemini-helium"] {
        assert_eq!(scoped_model_quota_status(&hive, "antigravity", gem, &quotas, &drops), super::super::router::ModelQuotaState::Healthy { remaining_pct: Some(25) }, "healthy Gemini model {gem} must not be tainted by 3p-weekly");
    }
    for tp in ["claude-opus-5-5", "gpt-5", "o3", "o4-mini"] {
        assert!(matches!(scoped_model_quota_status(&hive, "antigravity", tp, &quotas, &drops), super::super::router::ModelQuotaState::Exhausted { ref reset_hint, .. } if reset_hint == "4d"), "3P model {tp} must match 3p-weekly 0% bucket");
    }
    let bare_3p = json!({"providers": {"antigravity": {"available": true, "buckets": [{"id": "gemini-weekly", "remaining_pct": 58}, {"id": "3p-weekly", "label": "3p-weekly", "remaining_pct": 0, "reset_time": "4d"}]}}});
    assert_eq!(scoped_model_quota_status(&hive, "antigravity", "gemini-4-neon", &bare_3p, &drops), super::super::router::ModelQuotaState::Healthy { remaining_pct: Some(58) });
    assert!(matches!(scoped_model_quota_status(&hive, "antigravity", "claude-opus-5-5", &bare_3p, &drops), super::super::router::ModelQuotaState::Exhausted { .. }));

    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
    let guidance = build_runtime_model_guidance(&hive, &parent, false);
    assert!(guidance.contains("gemini-4-neon [high] (25% quota)"), "expected healthy 25% quota on gemini-4-neon:\n{guidance}");
    assert!(guidance.contains("gemini-helium [low] (25% quota)"), "expected healthy 25% quota on gemini-helium:\n{guidance}");
    assert!(!guidance.contains("gemini-4-neon [high] (EXHAUSTED") && !guidance.contains("gemini-helium [low] (EXHAUSTED"), "Gemini must never be marked EXHAUSTED by 3p-weekly:\n{guidance}");
    assert!(guidance.contains("claude-opus-5-5 [high] (EXHAUSTED (resets in 4d))") && guidance.contains("gpt-5 [high] (EXHAUSTED (resets in 4d))"), "3P models must be tagged EXHAUSTED:\n{guidance}");
    let fast = select_adaptive_route(&hive, &json!({"read_only": true, "title": "Scan files"}), Some(&parent), true);
    assert_eq!((fast.provider.as_str(), fast.model.as_str()), ("antigravity", "gemini-helium"));
}

#[test]
fn dynamic_fast_verifier_selection_and_bulk_scrape_routing() {
    let (agy, cl, cx) = (Engine::Antigravity { cmd: String::new(), env: vec![] }, Engine::Claude { cmd: String::new(), env: vec![] }, Engine::Codex { cmd: String::new(), env: vec![] });
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, agy.clone(), String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-high", "gemini-4-neon-medium", "gemini-helium-low", "gemini-helium-medium"]);
    let ch = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, cl.clone(), String::new(), String::new());
    ch.model_cache.lock().unwrap().insert("claude".into(), (std::time::Instant::now(), vec!["claude-opus-5-5".into(), "claude-haiku-4-5".into()], std::collections::HashMap::new()));
    let xh = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, cx.clone(), String::new(), String::new());
    xh.model_cache.lock().unwrap().insert("codex".into(), (std::time::Instant::now(), vec!["model-alpha".into(), "model-fast".into()], std::collections::HashMap::new()));
    assert_eq!((select_fast_verifier_model(&hive, &agy, "low").unwrap(), select_fast_verifier_model(&ch, &cl, "low").unwrap(), select_fast_verifier_model(&xh, &cx, "low").unwrap()), (("gemini-helium-low".into(), "low".into()), ("claude-haiku-4-5".into(), "low".into()), ("model-fast".into(), "low".into())));
    let g = build_runtime_model_guidance(&xh, &json!({"provider": "codex", "model": "model-alpha", "effort": "high"}), false);
    assert!(!g.contains("gemini-helium") && !g.contains("neon") && !g.contains("haiku") && g.contains("bulk web scraping"), "got: {g}");
    let parent = json!({"provider": "antigravity", "model": "gemini-4-neon", "effort": "high"});
    for (spec, exp_eff) in [(json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings from https://example.com/list.html and write to data/listings.json", "mode": "write", "writes": ["data/listings.json", "data/listings.csv"], "model": "gemini-4-neon", "effort": "high"}), "low"), (json!({"title": "Crawl docs pages", "prompt": "Crawl all pages on https://docs.example.org and batch extract tables into out/faqs.jsonl", "writes": ["out/faqs.jsonl"], "model": "auto", "effort": "auto"}), "low"), (json!({"title": "Batch extract vendor prices", "prompt": "Batch extract pricing records with auth login session and normalize output into prices.csv", "writes": ["prices.csv"], "model": "gemini-4-neon", "effort": "high"}), "medium")] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), true);
        assert!(is_bulk_scrape_intent(&spec) && (r.tier, r.model.as_str(), r.effort.as_str()) == (RoutingTier::FastBulkScrape, "gemini-helium", exp_eff) && resolve_direct_runtime(&hive, &spec, Some(&parent)) == ("antigravity".into(), "gemini-helium".into(), exp_eff.into()));
    }
    for (is_sub, spec) in [(false, json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings to listings.json", "writes": ["listings.json"]})), (true, json!({"title": "Bulk scrape directory", "prompt": "Scrape 200 listings to listings.json", "writes": ["listings.json"], "model": "gemini-4-neon", "effort": "high", "preserve_rigor": true})), (true, json!({"title": "Implement web scraper", "prompt": "Write a Python scraper in src/scraper.py", "writes": ["src/scraper.py"], "model": "gemini-4-neon", "effort": "high"})), (true, json!({"title": "Fix crawler bug", "prompt": "Fix pagination timeout in cloud/server/crawler.rs", "writes": ["cloud/server/crawler.rs"], "model": "gemini-4-neon", "effort": "high"})), (true, json!({"title": "Scrape deps", "prompt": "Scrape registry versions into package.json", "writes": ["package.json"], "model": "gemini-4-neon", "effort": "high"}))] {
        let r = select_adaptive_route(&hive, &spec, Some(&parent), is_sub);
        assert_eq!((r.tier, r.model.as_str()), (RoutingTier::FullRigor, "gemini-4-neon"), "must keep FullRigor for {spec}");
    }
    let _ = crate::ops::put_object(&hive, &json!({"kind": "quota_snapshot", "scope": "", "status": "open", "title": "Q", "data": {"providers": {"antigravity": {"available": true, "buckets": [{"group": "Gemini", "id": "gemini-flash", "label": "Gemini Flash", "remaining_pct": 0, "reset_time": "2h"}]}}}}));
    assert_eq!(select_fast_verifier_model(&hive, &agy, "low").unwrap().0, "gemini-4-neon-medium");
}
