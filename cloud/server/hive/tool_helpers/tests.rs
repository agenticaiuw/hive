//! Unit tests for population-coverage, audit-recommendation, and before/after screenshot gates.
use super::super::Hive;
use crate::{args, ops};
use serde_json::json;

#[test]
fn population_audit_and_before_after_gates_enforce_policy() {
    assert!(Hive::check_population_coverage_gate("Convert all prose rules to deterministic verifiers", "make rules deterministic", "Converted 3/259 rules as a sample.", "", "").unwrap_err().contains("sample closure (3/259)"));
    assert!(Hive::check_population_coverage_gate("Backfill metadata across all projects", "backfill all projects", "Updated the migration helper.", "", "").unwrap_err().contains("concrete quantitative coverage"));
    assert!(Hive::check_population_coverage_gate("Convert all prose rules to deterministic verifiers", "make rules deterministic", "Converted 259/259 rules (0 remaining).", "", "").is_ok());
    assert!(Hive::check_population_coverage_gate("Backfill slugs across all projects", "backfill", "Fixed in commit abc1234 — 42 projects migrated, 0 remaining.", "", "").is_ok());
    assert!(Hive::check_population_coverage_gate("Fix button alignment", "align login button", "Adjusted padding.", "", "").is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Recommendations\n- Add index cap", false).unwrap_err().contains("Waiting on you"));
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Proposed fixes\n- Tracked in [Cap scan](hive://task/1234)", false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Fixed in `timeline.rs`.\n\n## Next steps\n- Watch p95", false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "All indexed; no action required.\n\n## Recommendations\n- Keep current indexes.", false).is_ok());
    let tiered_audit = "Audit complete (read-only, zero edits): Found ~4,056 LOC of zero-risk dead code (Tier 1) — 20 unreachable frontend files (2,423 LOC) and 12 dead backend handlers (~1,134 LOC).\n• Tier 2 (verify clients first): 57 uncalled legacy backend route aliases, 13 unmounted endpoints (~357 LOC).";
    assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", tiered_audit, false).unwrap_err().contains("Waiting on you"));
    assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", &format!("{tiered_audit}\nTracked in [Consolidate](hive://task/99)."), false).is_err());
    assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", tiered_audit, true).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", "Pruned 20 unreachable frontend files and 12 dead backend handlers removed in commit abc1234; build passes.", false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Deep audit of legacy backend code and dead unrendered frontend files to prune", "audit dead code to prune", "Audited frontend and backend: 0 dead files and 0 orphaned handlers found; no action required.", false).is_ok());

    let dir = std::env::temp_dir().join(format!("hive-ba-gate-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(dir.join("files")).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let f1 = hive.save_file("before.png", b"\x89PNG\r\n\x1a\n1", "outcome");
    let f2 = hive.save_file("after.png", b"\x89PNG\r\n\x1a\n2", "outcome");
    let id_of = |p: &std::path::Path| p.file_name().unwrap().to_str().unwrap().split_once('-').unwrap().0.to_string();
    let (u_before, u_after) = (format!("/api/files/{}", id_of(&f1)), format!("/api/files/{}", id_of(&f2)));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Root','q','[]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Adjust button padding in modal','adjust button padding','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    ops::add_rule(&hive, "Always show Before and After screenshots for UI changes", "always show before and after screenshots", "project:demo").unwrap();
    let ui_diff = "--- a/web/modal.css\n+++ b/web/modal.css\n@@ -1 +1 @@\n-.btn{padding:2px}\n+.btn{padding:8px}\n";
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": "Before -> After: increased modal button padding from 2px to 8px.", "outcome_diff": ui_diff}), aid, root).unwrap_err().contains("Before & After"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": format!("Updated modal padding.\n\n![After]({u_after})"), "outcome_diff": ui_diff}), aid, root).unwrap_err().contains("Before"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck, "done": true, "outcome": format!("Updated modal padding.\n\n![Before]({u_before})\n![After]({u_after})"), "outcome_diff": ui_diff}), aid, root).is_ok());

    let repo = dir.join("ext-repo"); std::fs::create_dir_all(&repo).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]); git(&["config", "user.email", "t@e.com"]); git(&["config", "user.name", "t"]);
    std::fs::write(repo.join("rules.json"), r#"{"version":1,"rules":[{"id":"no-ban","severity":"block","summary":"Ban FORBIDDEN_TOK","when":{"events":["stop"],"diff_glob":"*.rs"},"check":{"kind":"diff_ban","added_literals":["FORBIDDEN_TOK"]}}]}"#).unwrap();
    std::fs::write(repo.join("a.rs"), "fn ok() {}\n").unwrap();
    git(&["add", "."]); git(&["commit", "-q", "-m", "init"]);
    std::fs::write(repo.join("a.rs"), "fn ok() { let _ = \"FORBIDDEN_TOK\"; }\n").unwrap();
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-parity','working',?,?)", args!(ts, ts));
    let ext_req = hive.db.run("insert into requests(text,node,context,status,at) values('Edit a.rs','vm',?,'direct',?)", args!(json!({"folder": repo.to_string_lossy()}).to_string(), ts));
    let ext_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'ext-repo','Edit a.rs','edit a.rs','[]','normal','working',?,'external',?,?)", args!(ext_req, ext_aid, ts, ts));
    let ext_err = hive.check_completion_gates(ext_aid, ext_tid, &json!({"done": true, "outcome": "Updated a.rs cleanly."})).unwrap_err();
    assert_eq!(ext_err.0, "rules.json verifier failed", "external agent must run rules.json parity check: {ext_err:?}");

    let aud = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Deep audit of legacy backend and dead frontend files to prune','audit legacy code to prune','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    let _dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on_json,at,updated) values(0,'demo','Consolidate cleanup','consolidate','[]','normal','waiting_on',?,'checklist',?,?,?)", args!(aid, json!([aud]).to_string(), ts + 1, ts + 1));
    assert!(hive.tool_inner("end_tasks", &json!({"task": aud, "done": true, "outcome": tiered_audit}), aid, root).unwrap_err().contains("Audit/cleanup discovery gate"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": aud, "done": false, "why": "Audit complete; pick cleanup scope", "need": "Which dead-code tiers should I prune?", "outcome": tiered_audit, "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Prune Tier 1 + verify Tier 2"}]}), aid, root).is_ok());
    let aud2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Deep audit of unused modules to prune','audit unused modules','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    assert!(hive.tool_inner("end_tasks", &json!({"task": aud2, "done": true, "outcome": tiered_audit, "follow_up": {"question": "Which cleanup tiers should I run?", "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Keep read-only report"}]}}), aid, root).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}
