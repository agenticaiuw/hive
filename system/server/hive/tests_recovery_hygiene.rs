//! Regression tests for Hive restart recovery and 24/7 agent signal hygiene.
use crate::{args, db::{now, Db}, hive::{Engine, Hive, STALL_MS}};
use hive_protocol::str_val as s;
use serde_json::json;

#[test]
fn restart_recovery_resumes_cutoff_leads_preserves_paused_avoids_double_spawn_and_uses_disk_catalog() {
    let dir = std::env::temp_dir().join(format!("hive-restart-rec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    let (hive, old_ts) = (Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()), now() - 300_000);
    let mk = |role: &str, proj: &str, tst: &str, prog: &str, out: &str, comp: i64| {
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy',?,?,'working',?,?)", args!(role, format!("{role}-{proj}-{tst}"), old_ts, old_ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,progress,agent_id,mode,outcome,completed_at,at,updated) values(0,?,?,'q',?,?,?,'direct',?,?,?,?)", args!(proj, tst, tst, prog, aid, out, comp, old_ts, old_ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid)); (aid, tid)
    };
    let ((a_done, _), (a_wait, _), (a_paused, t_paused), (a_sp, _), (a_wrk, _)) = (mk("worker", "alpha-app", "done", "", "Shipped", old_ts), mk("worker", "hive", "waiting_on", "", "", 0), mk("worker", "hive", "working", "", "", 0), mk("worker", "hive", "idle", "Paused by owner.", "", 0), mk("subagent", "hive", "working", "", "", 0));
    hive.pause_task(t_paused).unwrap(); hive.resume_working();
    for aid in [a_done, a_wait, a_wrk] { hive.running.lock().unwrap().insert(aid, std::sync::Arc::new(std::sync::Mutex::new(None))); }
    hive.reconcile_statuses(); hive.tick();
    let mi = |aid: i64| hive.db.get("select count(*) as n from log where agent_id=? and who='model input'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let ast = |aid: i64| s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]);
    assert_eq!((mi(a_done), mi(a_wait), mi(a_paused), mi(a_sp), mi(a_wrk), ast(a_done).as_str(), ast(a_wait).as_str(), ast(a_paused).as_str()), (1, 1, 0, 0, 1, "working", "working", "idle"));
    let cdir = dir.join("disk-cat"); std::fs::create_dir_all(&cdir).unwrap();
    std::fs::write(cdir.join("provider-catalog-cache.json"), json!({"antigravity":{"updated_ms":now(),"models":["gemini-4-neon-high","gemini-4-neon-low"],"efforts":{"*":["low","high"]}}}).to_string()).unwrap();
    let live = Hive::new(Db::open(":memory:"), cdir, None, Engine::Antigravity { cmd: "/nonexistent-agy".into(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into());
    let t0 = std::time::Instant::now();
    assert_eq!(live.raw_provider_models("antigravity"), vec!["gemini-4-neon-high", "gemini-4-neon-low"]);
    assert!(t0.elapsed() < std::time::Duration::from_millis(500));
    live.invalidate_model_catalog("antigravity"); assert!(live.raw_provider_models("antigravity").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn subagent_stalls_route_to_project_lead_capability_grants_are_deterministic_and_orchestrator_logs_stay_hidden() {
    let (hive, ts) = (Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()), now());
    let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','lead','idle',?,?)", args!(ts, ts));
    let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Hive Lead','q','working',?,'direct',?,?)", args!(a_lead, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));
    let sub_ts = ts - STALL_MS - 60_000;
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Sub',?,'direct','')", args!(sub_ts, json!({"parent_task_id": t_lead}).to_string()));
    let a_sub = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','sub-1','working',?,?)", args!(sub_ts, sub_ts));
    let t_sub = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Sub Build','q','working',?,'direct',?,?)", args!(sub_req, a_sub, sub_ts, sub_ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_sub, a_sub));
    hive.running.lock().unwrap().insert(a_sub, std::sync::Arc::new(std::sync::Mutex::new(None)));
    hive.tick();
    assert!(hive.db.get("select 1 from requests where node like 'monitor:#%'", &[]).is_none() && hive.db.get("select 1 from log where task_id=? and who='handoff' and text like '%routed directly to lead%'", args!(t_sub)).is_some());
    assert!(hive.finish(a_lead, t_lead, &json!({"done":false,"is_error":true,"why":"Build failed","need":"Inspect logs"})) && hive.db.get("select 1 from requests where node like 'monitor:#%'", &[]).is_none());
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('br-1','browser','Safari','','[]',?,'1')", args!(ts));
    let (t_cap, t_q) = (hive.add_task(0, &json!({"title":"Check","project":"demo","nodes":["vm"]})), hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,resume_at,at,updated) values(0,'hive','Quota','q','queued',?,'direct',?,?,?)", args!(a_lead, ts - 1000, ts - 5000, ts - 5000)));
    let actor = crate::ops::Actor { role: crate::ops::Role::Worker, agent_id: a_lead, task_id: t_cap };
    assert!(crate::ops::request_help(&hive, actor, "capability", "Need browser", "browser").unwrap().contains("Granted 'browser'") && crate::ops::request_help(&hive, actor, "capability", "Need browser", "browser").unwrap().contains("already granted") && crate::ops::request_help(&hive, actor, "capability", "Need hive repo", "hive").is_err() && hive.db.get("select 1 from requests where node like 'worker:#%'", &[]).is_none());
    let sub_actor = crate::ops::Actor { role: crate::ops::Role::Worker, agent_id: a_sub, task_id: t_sub };
    assert!(crate::ops::request_help(&hive, sub_actor, "orchestrator", "Need lead decision", "").unwrap().contains("owning Project Lead") && hive.db.get("select 1 from requests where node like 'worker:#%'", &[]).is_none());
    assert!(crate::ops::request_help(&hive, actor, "orchestrator", "Old escalation", "").unwrap().contains("retired") && hive.db.get("select 1 from requests where node like 'worker:#%'", &[]).is_none());
    hive.tick(); hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok-orch"), "t", ts)); hive.log(0, t_lead, 0, "orchestrator", "Internal chatter");
    let res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/orchestrator".into(), query: Default::default(), headers: [("authorization".into(), "Bearer tok-orch".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: vec![], peer: "127.0.0.1:1".into() });
    let ao = crate::hive::manager::always_on_agents_summary(&hive);
    assert!(hive.db.get("select 1 from log where task_id=? and who='orchestrator'", args!(t_q)).is_none() && res.status == 404 && !ao.to_string().contains("Internal chatter"));
}

#[test]
fn index_my_life_persists_durable_memory_dedups_health_gap_and_retires_legacy_planner() {
    let (hive, _ts) = (Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()), now());
    // 1. Index My Life life_signal auto-persists durable contacts, commitments & preferences into `memory` (deduped, zero secrets, strict no-auto-goals).
    let sig_payload = json!({
        "kind": "life_signal", "scope": "obligations", "title": "Team & Outreach Sync",
        "source": "Work Mail (member@example.org)", "context": "Incremental Index My Life sync",
        "data": {
            "signal": "Partner replied and grant hearing pending.",
            "contacts": [
                {"name": "Jordan Lee", "relation": "Program Coordinator", "email": "jlee@example.org", "org": "Example Org", "notes": "Handles program grant hearings"},
                {"name": "Jordan Lee", "email": "jlee@example.org", "notes": "Duplicate entry"}
            ],
            "commitments": [
                {"key": "program_grant_hearing", "value": "Attend Operations Grant hearing for Community Org once scheduled"},
                {"key": "program_grant_hearing_dup", "value": "Attend Operations Grant hearing for Community Org once scheduled"},
                {"key": "life_goal_auto", "value": "Unauthorized auto long-term goal", "kind": "life_goal"}
            ],
            "preferences": [
                {"key": "caffeine_cutoff", "value": "Respects 4 PM caffeine cutoff with iced oat matcha"}
            ]
        }
    });
    assert!(crate::ops::put_object(&hive, &json!({"kind": "life_signal", "scope": "obligations", "title": "Secret leak", "data": {"preferences": [{"key": "api_key", "value": "sk-abcdefghijklmnopqrstuvwxyz1234"}]}})).is_err());
    crate::ops::put_object(&hive, &sig_payload).unwrap();
    let mut secret_and_dup = sig_payload["data"].clone();
    secret_and_dup["preferences"].as_array_mut().unwrap().push(json!({"key": "api_key", "value": "sk-abcdefghijklmnopqrstuvwxyz1234"}));
    let again = crate::memory::persist_durable_life_changes(&hive.db, &secret_and_dup, &json!({"source": "Index My Life"}));
    assert_eq!((again["profiles_saved"].as_u64(), again["skipped_goals"].as_u64(), again["skipped_secrets"].as_u64()), (Some(0), Some(1), Some(1)));
    assert!(again["skipped_dups"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(hive.db.get("select count(*) as n from objects where kind='life_goal'", &[]).unwrap()["n"].as_i64(), Some(0));
    assert!(crate::memory::search(&hive.db, "Jordan Lee grant", "", 10).iter().any(|r| r["tier"] == "contact" && r["name"] == "Jordan Lee"));
    assert!(crate::memory::search(&hive.db, "caffeine cutoff matcha", "profile", 10).iter().any(|r| r["key"] == "caffeine_cutoff"));
    let brief = crate::hive::brief::compile_context_brief(&hive, "", "", None);
    assert!(s(&brief["brief_text"]).contains("caffeine") || s(&brief["brief_text"]).contains("Operations Grant"));

    // 2. One-time deduplicated Health Export gap notice never spams across runs and propagates to known_gaps.
    let g1 = crate::ops::upsert_connector_gap_notice(&hive, "Health Export", "export_missing", "Health Export archive not yet available", "No local health export archive found in local/cloud folders.", "Export health data from your mobile app when convenient.").unwrap();
    let g2 = crate::ops::upsert_connector_gap_notice(&hive, "Health Export", "export_missing", "Health Export archive not yet available", "Repeated check.", "Export when convenient.").unwrap();
    let g3 = crate::ops::put_object(&hive, &json!({"kind": "life_signal", "scope": "obligations", "title": "Dup gap", "data": {"connector": "health_export", "gap_kind": "export_missing", "one_time_notice": true, "signal": "Still absent"}})).unwrap();
    assert_eq!((g1["created"].as_bool(), g2["created"].as_bool(), g2["deduplicated"].as_bool(), g1["object"]["id"].as_i64(), g3["id"].as_i64()), (Some(true), Some(false), Some(true), g2["object"]["id"].as_i64(), g1["object"]["id"].as_i64()));
    assert_eq!(hive.db.get("select count(*) as n from objects where kind='life_signal' and lower(coalesce(json_extract(data_json,'$.dedup_key'),''))='connector_gap:health_export:export_missing'", &[]).unwrap()["n"].as_i64(), Some(1));
}

#[test]
fn core_vs_personal_rule_separation_gates_personal_worktree_and_utc_rules_by_active_user_rules() {
    let state = std::env::temp_dir().join(format!("hive-rule-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Update docs','mac','{}','done',?)", args!(now()));
    let root = hive.add_task(req, &json!({"title": "Update docs", "quote": "Update docs", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Docs','working',?,?)", args!(root, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let cid1 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Document architecture','Document architecture','working',?,'checklist',1,1)", args!(req, aid));

    // Without personal rules active in DB, core Hive allows UTC timestamps and does not hardcode git worktree bans.
    let utc_out = "Documented the 3-tier sync schedule in `docs/arch.md` (last verified at 10:09 UTC).";
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid1, "done": true, "outcome": utc_out}), aid, root).is_ok());
    assert!(hive.check_end_turn_copy_gates(root, utc_out, "").is_ok());
    let wt_err_without_rule = hive.tool_inner("shell", &json!({"cmd": "git worktree add ../wt main"}), aid, root).unwrap_err();
    assert!(!wt_err_without_rule.contains("Blocked command by compiled rule"), "unexpected worktree block without rule: {wt_err_without_rule}");

    // Once user activates their personal local-timezone and git worktree rules, Hive enforces both deterministically.
    crate::ops::add_rule(&hive, "Never report timestamps, timelines, or ETAs in UTC; always display times in the local timezone of the device.", "never report timestamps in UTC", "").unwrap();
    crate::ops::add_rule(&hive, "Never create or use Git worktrees in any project.", "never use git worktrees", "").unwrap();
    let cid2 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Document caching','Document caching','working',?,'checklist',1,1)", args!(req, aid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid2, "done": true, "outcome": utc_out}), aid, root).unwrap_err().contains("UTC"));
    assert_eq!(hive.check_end_turn_copy_gates(root, utc_out, "").unwrap_err().0, "raw utc timestamp");
    let wt_err_with_rule = hive.tool_inner("shell", &json!({"cmd": "git -C /tmp/repo worktree add ../wt main"}), aid, root).unwrap_err();
    assert!(wt_err_with_rule.contains("Blocked command by compiled rule") && wt_err_with_rule.contains("git worktree"), "expected compiled cmd_guard block: {wt_err_with_rule}");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn cross_project_wildcard_footprints_never_auto_wire_unrelated_projects_while_same_project_and_global_tags_serialize() {
    for tag in ["gpu:colab", "compute:a100", "deploy:prod", "lock:db", "device:mac", "phone:iphone", "mac:studio", "vm:builder", "browser:safari"] {
        assert!(Hive::is_global_resource_footprint(tag), "expected global resource tag: {tag}");
        assert!(!Hive::footprints_overlap("**", tag) && !Hive::footprints_overlap("*", tag) && !Hive::footprints_overlap(".", tag), "wildcard must never overlap global tag {tag}");
    }
    for local in ["**", "*", ".", "./", "/tmp/proj-a/**", "src/app.rs", "gpu:.", "deploy:/etc", "colab:a100"] {
        assert!(!Hive::is_global_resource_footprint(local), "expected local footprint: {local}");
    }
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let mk_sess = |proj: &str, folder: &str, name: &str, prompt: &str| -> (i64, i64) {
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,?,'direct','')", args!(prompt, json!({"project": proj, "folder": folder}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker',?,'working',1,1)", args!(name));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,?,?,?,'[\"vm\"]','working',?,'direct',1,1)", args!(req, proj, name, prompt, aid));
        hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
        (aid, root)
    };
    let (aid_b, root_b) = mk_sess("proj-b", "/tmp/proj-b", "Worker B", "Deploy prod and edit src/app.rs and run gpu colab");
    let (aid_a, root_a) = mk_sess("proj-a", "/tmp/proj-a", "Worker A", "Audit proj-a repo, edit local files, and run colab eval");
    let (aid_a2, root_a2) = mk_sess("proj-a", "/tmp/proj-a", "Worker A2", "Refactor proj-a core module");
    let (aid_empty, root_empty) = mk_sess("", "/tmp", "Worker Empty", "Scratch audit");

    // Project B has active tasks holding BOTH local file writes AND explicit global tags (`deploy:proj-b`, `device:mac`, `gpu:colab`).
    let b_add: serde_json::Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Deploy proj-b", "quote": "Deploy prod", "writes": ["src/app.rs", "deploy:proj-b", "device:mac"]},
        {"title": "Train on colab", "quote": "run gpu colab", "writes": ["gpu:colab"]}
    ]}), aid_b, root_b).unwrap())).unwrap();
    let b_gpu_tid = b_add["tasks"][1]["id"].as_i64().unwrap();

    // Project A passing `reads: ["/tmp/proj-a/**"]` (plus "*", "./") normalizes to "**" and MUST have ZERO cross-project depends_on!
    let a_scan: serde_json::Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({
        "title": "Audit proj-a repo", "quote": "Audit proj-a repo",
        "reads": ["/tmp/proj-a/**", "*", "./"]
    }), aid_a, root_a).unwrap())).unwrap();
    assert_eq!((s(&a_scan["tasks"][0]["status"]).as_str(), a_scan["tasks"][0].get("auto_depends_on"), a_scan["tasks"][0].get("depends_on")), ("working", None, None), "cross-project wildcard leak: {a_scan}");

    // Empty project / ephemeral `/tmp` parent folder NEVER wildcard-matches proj-a or proj-b!
    let emp_scan: serde_json::Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({
        "title": "Scratch audit", "quote": "Scratch audit", "reads": ["**"]
    }), aid_empty, root_empty).unwrap())).unwrap();
    assert_eq!((s(&emp_scan["tasks"][0]["status"]).as_str(), emp_scan["tasks"][0].get("auto_depends_on")), ("working", None), "empty/ephemeral scope leak: {emp_scan}");

    // Same-project overlap STILL serializes (`proj-a` writer overlaps `proj-a` reader with normalized "**").
    let a_scan_tid = a_scan["tasks"][0]["id"].as_i64().unwrap();
    let a2_write: serde_json::Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({
        "title": "Refactor proj-a core module", "quote": "Refactor proj-a core module",
        "writes": ["/tmp/proj-a/src/core.rs"]
    }), aid_a2, root_a2).unwrap())).unwrap();
    assert_eq!((s(&a2_write["tasks"][0]["status"]).as_str(), &a2_write["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([a_scan_tid])));

    // Explicit cross-project global resource tag `gpu:colab` STILL serializes onto `b_gpu_tid`!
    let a_gpu: serde_json::Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({
        "title": "Run colab eval", "quote": "run colab eval", "writes": ["gpu:colab"]
    }), aid_a, root_a).unwrap())).unwrap();
    assert_eq!((s(&a_gpu["tasks"][0]["status"]).as_str(), &a_gpu["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([b_gpu_tid])));
}
