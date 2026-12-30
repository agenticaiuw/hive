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
    // Core default leaves English SEC_HDRS prose-header matching off while keeping Option A/B and tiered cleanup gates active.
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Recommendations\n- Add index cap", false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate("Choose rollout", "compare rollout options", "Option A: canary 10%. Option B: full rollout.", false).unwrap_err().contains("Owner-decision UI gate"));
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Recommendations\n- Add index cap", false, true).unwrap_err().contains("Waiting on you"));
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit timeline latency", "investigate slow timeline", "Found scan.\n\n## Proposed fixes\n- Tracked in [Cap scan](hive://task/1234)", false, true).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit timeline latency", "investigate slow timeline", "Fixed in `timeline.rs`.\n\n## Next steps\n- Watch p95", false, true).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit timeline latency", "investigate slow timeline", "All indexed; no action required.\n\n## Recommendations\n- Keep current indexes.", false, true).is_ok());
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
    let rule_id = ops::add_rule(&hive, "Always show Before and After screenshots for UI changes", "always show before and after screenshots", "project:demo").unwrap();
    let ck_row = hive.db.get("select * from tasks where id=?", args!(ck)).unwrap();
    assert!(!hive.has_before_after_screenshot_rule(&ck_row), "core default must not scan prose-only rule text");
    assert!(hive.has_before_after_screenshot_rule_with_policy(&ck_row, true), "opt-in personal mode must scan prose-only rule text");
    let ui_diff = "--- a/web/modal.css\n+++ b/web/modal.css\n@@ -1 +1 @@\n-.btn{padding:2px}\n+.btn{padding:8px}\n";
    // Explicit verifier_kind='require_before_after_screenshots' always enforces the gate even with HIVE_PERSONAL_GATES unset.
    hive.db.run("update rules set verifier_kind='require_before_after_screenshots' where id=?", args!(rule_id));
    assert!(hive.has_before_after_screenshot_rule(&ck_row));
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
    let aud_err = hive.tool_inner("end_tasks", &json!({"task": aud, "done": true, "outcome": tiered_audit}), aid, root).unwrap_err();
    assert!(aud_err.contains("Audit/cleanup discovery gate"), "got: {aud_err}");
    assert!(hive.tool_inner("end_tasks", &json!({"task": aud, "done": false, "why": "Audit complete; pick cleanup scope", "need": "Which dead-code tiers should I prune?", "outcome": tiered_audit, "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Prune Tier 1 + verify Tier 2"}]}), aid, root).is_ok());
    let aud2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Deep audit of unused modules to prune','audit unused modules','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    assert!(hive.tool_inner("end_tasks", &json!({"task": aud2, "done": true, "outcome": tiered_audit, "follow_up": {"question": "Which cleanup tiers should I run?", "options": [{"label": "Prune Tier 1 (Recommended)", "recommended": true}, {"label": "Keep read-only report"}]}}), aid, root).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn supersede_replaced_checklist_preserves_deliverable_outcomes_and_drops_empty_stubs() {
    let dir = std::env::temp_dir().join(format!("hive-replaces-preserve-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let orig_ts = ts - 30 * 60_000;
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','lead','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Root','render real UI options and better stub task','[]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("insert into log(at,agent_id,task_id,who,text) values(?,?,?,'owner','render real UI options and better stub task')", args!(ts, aid, root));
    let report = "Full empirical PostHog and production D1 audit report with tables and session breakdown.";
    let rich = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,why,need,at,updated,outcome_at) values(0,'demo','Empirical audit','run empirical audit','[]','normal','needs',?,'checklist',?,'awaiting choice','Pick an option',?,?,?)", args!(aid, report, orig_ts, orig_ts, orig_ts));
    let stub = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(0,'demo','Empty queued stub','empty stub','[]','normal','open',?,'checklist','',?,?)", args!(aid, ts, ts));
    let dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(0,'demo','Downstream impl','downstream','[]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(aid, rich, json!([rich]).to_string(), ts, ts));

    let raw_res = hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Render real UI options", "quote": "render real UI options", "replaces": rich, "estimated_mins": 5},
        {"title": "Replaced stub task", "quote": "better stub task", "replaces": stub, "estimated_mins": 5}
    ]}), aid, root).unwrap();
    let res: serde_json::Value = serde_json::from_str(raw_res.as_str().unwrap()).unwrap();
    let new_rich_id = res["tasks"][0]["id"].as_i64().unwrap();
    let new_stub_id = res["tasks"][1]["id"].as_i64().unwrap();

    // Rich deliverable task MUST stay visible as `done` with its full outcome AND original timestamp intact (never dropped or bumped to `just now`)
    let rich_after = hive.db.get("select status, outcome, why, need, progress, updated, completed_at, outcome_at from tasks where id=?", args!(rich)).unwrap();
    assert_eq!(rich_after["status"].as_str(), Some("done"));
    assert_eq!(rich_after["outcome"].as_str(), Some(report));
    assert_eq!(rich_after["why"].as_str(), Some(""));
    assert_eq!(rich_after["need"].as_str(), Some(""));
    assert_eq!(rich_after["completed_at"].as_i64(), Some(orig_ts));
    assert_eq!(rich_after["updated"].as_i64(), Some(orig_ts));
    assert!(rich_after["progress"].as_str().unwrap_or("").contains(&format!("hive://task/{new_rich_id}")));
    let new_rich_row = hive.db.get("select follows_up_id, thread_root_id from tasks where id=?", args!(new_rich_id)).unwrap();
    assert_eq!(new_rich_row["follows_up_id"].as_i64(), Some(rich));
    assert_eq!(new_rich_row["thread_root_id"].as_i64(), Some(rich));
    // Downstream dependent rewired to the replacement task
    let dep_after = hive.db.get("select depends_on, depends_on_json from tasks where id=?", args!(dep)).unwrap();
    assert_eq!(dep_after["depends_on"].as_i64(), Some(new_rich_id));
    assert!(dep_after["depends_on_json"].as_str().unwrap_or("").contains(&new_rich_id.to_string()));
    // Empty stub task with no outcome is still cleanly dropped
    let stub_after = hive.db.get("select status, outcome from tasks where id=?", args!(stub)).unwrap();
    assert_eq!(stub_after["status"].as_str(), Some("dropped"));
    assert!(stub_after["outcome"].as_str().unwrap_or("").contains(&format!("hive://task/{new_stub_id}")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn multi_ask_followup_does_not_bury_unrelated_sibling_in_parent_thread() {
    let dir = std::env::temp_dir().join(format!("hive-multiask-fu-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','lead','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,at,updated) values(0,'demo','Root','refine sidebar ranking order and map campus floorplans walking route','[]','normal','working',?,'direct',1,?,?)", args!(aid, ts, ts));
    let parent_ia = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Rank sidebar navigation items','rank sidebar navigation','[]','normal','done',?,'checklist',?,?)", args!(aid, ts - 10_000, ts - 10_000));
    hive.db.run("insert into log(at,agent_id,task_id,who,text) values(?,?,?,'owner','refine sidebar ranking order and map campus floorplans walking route')", args!(ts, aid, root));
    hive.with_evidence_mut(aid, |ev| ev.pending_follows_up = parent_ia);
    let raw = hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Refine sidebar ranking order", "quote": "refine sidebar ranking order", "estimated_mins": 5},
        {"title": "Map campus floorplans walking route", "quote": "map campus floorplans walking route", "estimated_mins": 10}
    ]}), aid, root).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(raw.as_str().unwrap()).unwrap();
    let related_id = parsed["tasks"][0]["id"].as_i64().unwrap();
    let sibling_id = parsed["tasks"][1]["id"].as_i64().unwrap();
    let rel = hive.db.get("select follows_up_id, thread_root_id from tasks where id=?", args!(related_id)).unwrap();
    let sib = hive.db.get("select follows_up_id, thread_root_id from tasks where id=?", args!(sibling_id)).unwrap();
    assert_eq!(rel["follows_up_id"].as_i64(), Some(parent_ia));
    assert_eq!(rel["thread_root_id"].as_i64(), Some(parent_ia));
    assert_eq!(sib["follows_up_id"].as_i64(), Some(0));
    assert_eq!(sib["thread_root_id"].as_i64(), Some(0));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unrelated_sibling_does_not_waive_audit_or_proposal_followup_gates() {
    let dir = std::env::temp_dir().join(format!("hive-audit-fu-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','lead','working',?,?)", args!(ts, ts));
    let _root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Root','audit coverage and propose simplifications','[]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    let audit_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Audit office coverage and dataset provenance','audit office coverage','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    let unrelated = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Export campus photos','export photos','[]','normal','working',?,'checklist',?,?)", args!(aid, ts + 5, ts + 5));
    let linked = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,follows_up_id,at,updated) values(0,'demo','Add lineage doc','add lineage doc','[]','normal','open',?,'checklist',?,?,?)", args!(aid, audit_tid, ts + 6, ts + 6));
    assert!(!hive.has_registered_followup(aid, unrelated, "Summary without any link."));
    assert!(hive.has_registered_followup(aid, audit_tid, "Summary without inline link."));
    assert!(hive.has_registered_followup(aid, unrelated, &format!("Tracked in [Lineage](hive://task/{linked}).")));
    let gaps_out = "Found 197 exact matches across 6,877 rows.\n\n### Concrete gaps:\n- No README.md or DATA_LINEAGE.md at repo root.\n- 209 faculty rooms missing from floor plans.";
    assert!(Hive::check_audit_recommendation_waiting_gate("Audit office coverage", "audit office coverage", gaps_out, false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit office coverage", "audit office coverage", gaps_out, false, true).is_err());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Audit office coverage", "audit office coverage", gaps_out, true, true).is_ok());
    assert!(hive_rules::verifiers::check_outcome_hygiene_for_task("Propose dramatic simplification of tabs", "simplify navigation tabs", "We can cut chrome almost in half across five areas.").is_some());
    assert!(Hive::check_audit_recommendation_waiting_gate("Propose dramatic simplification of tabs", "simplify navigation tabs", "### Concrete Simplification Options\n1. Merge surfaces\n2. Reduce tabs", false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Propose dramatic simplification of tabs", "simplify navigation tabs", "### Concrete Simplification Options\n1. Merge surfaces\n2. Reduce tabs", false, true).is_err());
    let diag_fix = "Fixed in commit abc1234. Two remaining follow-ups are still missing: client_sent_at telemetry does not exist yet.";
    assert!(Hive::check_audit_recommendation_waiting_gate("Diagnose why audits close silently and fix", "diagnose and fix", diag_fix, false).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Diagnose why audits close silently and fix", "diagnose and fix", diag_fix, false, true).unwrap_err().contains("Diagnose/fix follow-up gate"));
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Diagnose why audits close silently and fix", "diagnose and fix", diag_fix, true, true).is_ok());
    assert!(Hive::check_audit_recommendation_waiting_gate_with_policy("Diagnose why audits close silently and fix", "diagnose and fix", &format!("{diag_fix} Tracked in [Telemetry](hive://task/{linked})."), false, true).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}
