//! Regression tests for Hive restart recovery (#4429) and 24/7 agent signal hygiene (#4430).
use crate::{args, db::{now, Db}, hive::{Engine, Hive, STALL_MS}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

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
    let ((a_done, _), (a_wait, _), (a_paused, t_paused), (a_sp, _), (a_wrk, _)) = (mk("worker", "buckymatch", "done", "", "Shipped", old_ts), mk("worker", "hive", "waiting_on", "", "", 0), mk("worker", "hive", "working", "", "", 0), mk("worker", "hive", "idle", "Paused by owner.", "", 0), mk("subagent", "hive", "working", "", "", 0));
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
    let ao = crate::db::manager::always_on_agents_summary(&hive);
    assert!(hive.db.get("select 1 from log where task_id=? and who='orchestrator'", args!(t_q)).is_none() && serde_json::from_slice::<Vec<Value>>(&res.body).unwrap().iter().all(|r| r["who"] != "orchestrator") && !ao.to_string().contains("Internal chatter"));
}

#[test]
fn index_my_life_persists_durable_memory_dedups_health_gap_and_retires_legacy_planner() {
    let (hive, ts) = (Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()), now());
    // 1. Index My Life life_signal auto-persists durable contacts, commitments & preferences into `memory` (deduped, zero secrets, strict no-auto-goals).
    let sig_payload = json!({
        "kind": "life_signal", "scope": "obligations", "title": "Campus & Outreach Sync",
        "source": "Campus Outlook (student@example.edu)", "context": "Incremental Index My Life sync",
        "data": {
            "signal": "Partner replied and grant hearing pending.",
            "contacts": [
                {"name": "Jordan Lee", "relation": "Program Coordinator", "email": "jlee@example.edu", "org": "Example University", "notes": "Handles campus grant hearings"},
                {"name": "Jordan Lee", "email": "jlee@example.edu", "notes": "Duplicate entry"}
            ],
            "commitments": [
                {"key": "campus_grant_hearing", "value": "Attend Operations Grant hearing for Campus Org once scheduled"},
                {"key": "campus_grant_hearing_dup", "value": "Attend Operations Grant hearing for Campus Org once scheduled"},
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
    let brief = crate::db::brief::compile_context_brief(&hive, "", "", None);
    assert!(s(&brief["brief_text"]).contains("caffeine") || s(&brief["brief_text"]).contains("Operations Grant"));

    // 2. One-time deduplicated Apple Health export gap notice never spams across runs and propagates to known_gaps.
    let g1 = crate::ops::upsert_connector_gap_notice(&hive, "Apple Health", "export_missing", "Apple Health export not yet available", "No native Apple Health export.zip found in local/cloud folders.", "Export All Health Data in iPhone Health app when convenient.").unwrap();
    let g2 = crate::ops::upsert_connector_gap_notice(&hive, "Apple Health", "export_missing", "Apple Health export not yet available", "Repeated check.", "Export when convenient.").unwrap();
    let g3 = crate::ops::put_object(&hive, &json!({"kind": "life_signal", "scope": "obligations", "title": "Dup gap", "data": {"connector": "apple_health", "gap_kind": "export_missing", "one_time_notice": true, "signal": "Still absent"}})).unwrap();
    assert_eq!((g1["created"].as_bool(), g2["created"].as_bool(), g2["deduplicated"].as_bool(), g1["object"]["id"].as_i64(), g3["id"].as_i64()), (Some(true), Some(false), Some(true), g2["object"]["id"].as_i64(), g1["object"]["id"].as_i64()));
    assert_eq!(hive.db.get("select count(*) as n from objects where kind='life_signal' and lower(coalesce(json_extract(data_json,'$.dedup_key'),''))='connector_gap:apple_health:export_missing'", &[]).unwrap()["n"].as_i64(), Some(1));
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('m1','mac','Mac','','[]',?,'1')", args!(ts));
    crate::db::manager::save_index_life_config(&hive, &json!({"enabled":true,"last_run_at":ts - 30 * 3_600_000})).unwrap();
    let sync_tid = hive.maybe_run_continuous_index().expect("continuous sync starts");
    let sync_quote = s(&hive.db.get("select quote from tasks where id=?", args!(sync_tid)).unwrap()["quote"]);
    assert!(sync_quote.contains("connector_gap:apple_health:export_missing") && sync_quote.contains("login_hint") && sync_quote.contains("NEVER create, infer, edit, or delete `objects(kind=\"life_goal\")`"));

    // 3. Legacy Orchestrator background planner paths retired while Layer-1 Front-Door Router routes to Project Lead.
    let schema = crate::hive::planner::plan_schema(&["vm".into(), "mac".into()]);
    let props = &schema["properties"];
    assert!(props["grant"].is_null() && props["start"].is_null() && props["drop"].is_null() && props["tasks"]["items"]["properties"]["depends_on"].is_null() && props["tasks"]["items"]["properties"]["continue_worker"].is_null());
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','hive-lead','idle',?,?)", args!(ts, ts));
    let lead_tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Hive Lead','Lead','idle',?,'direct',?,?)", args!(lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_tid, lead_aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('hive','Hive','active',?,?,?)", args!(lead_aid, lead_tid, ts));
    let pre_tasks = hive.db.get("select count(*) as n from tasks where project='hive'", &[]).unwrap()["n"].as_i64().unwrap();
    let _ = hive.apply_plan(99, &json!({"id":99,"node":"mac","context":"{}"}), &json!({"reply":"Routed to Hive Lead.","tasks":[{"title":"Check CI","quote":"Check Hive CI status","nodes":["vm"],"project":"hive","provider":"","model":"","effort":""}],"messages":[],"rules":[],"projects":[]}));
    assert_eq!(hive.db.get("select count(*) as n from tasks where project='hive'", &[]).unwrap()["n"].as_i64().unwrap(), pre_tasks);
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text like '%Check Hive CI status%'", args!(lead_tid)).is_some());
}

#[test]
fn core_vs_personal_rule_separation_gates_personal_worktree_and_n_layer_rules_by_active_user_rules() {
    let state = std::env::temp_dir().join(format!("hive-rule-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Update docs','mac','{}','done',?)", args!(now()));
    let root = hive.add_task(req, &json!({"title": "Update docs", "quote": "Update docs", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Docs','working',?,?)", args!(root, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let cid1 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Document architecture','Document architecture','working',?,'checklist',1,1)", args!(req, aid));

    // Without personal rules active in DB, core Hive allows N-layer phrasing and does not hardcode git worktree bans.
    let nlayer_out = "Documented the 3-tier architecture in `docs/arch.md` with clear data flows.";
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid1, "done": true, "outcome": nlayer_out}), aid, root).is_ok());
    assert!(hive.check_end_turn_copy_gates(root, nlayer_out, "").is_ok());
    let wt_err_without_rule = hive.tool_inner("shell", &json!({"cmd": "git worktree add ../wt main"}), aid, root).unwrap_err();
    assert!(!wt_err_without_rule.contains("Blocked command by compiled rule"), "unexpected worktree block without rule: {wt_err_without_rule}");

    // Once user activates their personal no_n_layer_prose and git worktree rules, Hive enforces both deterministically.
    crate::db::rules_ops::add_rule(&hive, "Never frame proposals as arbitrary 3-layer or 4-layer taxonomies.", "never frame as 3-layer", "").unwrap();
    crate::db::rules_ops::add_rule(&hive, "Never create or use Git worktrees in any project.", "never use git worktrees", "").unwrap();
    let cid2 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Document caching','Document caching','working',?,'checklist',1,1)", args!(req, aid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid2, "done": true, "outcome": nlayer_out}), aid, root).unwrap_err().contains("N-layer"));
    assert_eq!(hive.check_end_turn_copy_gates(root, nlayer_out, "").unwrap_err().0, "n-layer taxonomy framing");
    let wt_err_with_rule = hive.tool_inner("shell", &json!({"cmd": "git -C /tmp/repo worktree add ../wt main"}), aid, root).unwrap_err();
    assert!(wt_err_with_rule.contains("Blocked command by compiled rule") && wt_err_with_rule.contains("git worktree"), "expected compiled cmd_guard block: {wt_err_with_rule}");
    let _ = std::fs::remove_dir_all(&state);
}
