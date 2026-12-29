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
    assert!(!hive.maybe_schedule_monitor(t_sub, "stall", "skip subagent")); hive.tick();
    assert!(hive.db.get("select 1 from requests where node like 'monitor:#%'", &[]).is_none() && hive.db.get("select 1 from log where task_id=? and who='handoff' and text like '%routed directly to lead%'", args!(t_sub)).is_some());
    assert!(hive.finish(a_lead, t_lead, &json!({"done":false,"why":"Pick","need":"Choose A or B","options":[{"label":"A","recommended":true},{"label":"B"}]})) && hive.db.get("select 1 from requests where node like 'monitor:#%'", &[]).is_none());
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('br-1','browser','Safari','','[]',?,'1')", args!(ts));
    let (t_cap, t_q) = (hive.add_task(0, &json!({"title":"Check","project":"demo","nodes":["vm"]})), hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,resume_at,at,updated) values(0,'hive','Quota','q','queued',?,'direct',?,?,?)", args!(a_lead, ts - 1000, ts - 5000, ts - 5000)));
    let actor = crate::ops::Actor { role: crate::ops::Role::Worker, agent_id: a_lead, task_id: t_cap };
    assert!(crate::ops::request_help(&hive, actor, "capability", "Need browser", "browser").unwrap().contains("Granted 'browser'") && crate::ops::request_help(&hive, actor, "capability", "Need browser", "browser").unwrap().contains("already granted") && hive.db.get("select 1 from requests where node like 'worker:#%'", &[]).is_none());
    hive.tick(); hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok-orch"), "t", ts)); hive.log(0, t_lead, 0, "orchestrator", "Internal chatter");
    let res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/orchestrator".into(), query: Default::default(), headers: [("authorization".into(), "Bearer tok-orch".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: vec![], peer: "127.0.0.1:1".into() });
    assert!(hive.db.get("select 1 from log where task_id=? and who='orchestrator'", args!(t_q)).is_none() && serde_json::from_slice::<Vec<Value>>(&res.body).unwrap().iter().all(|r| r["who"] != "orchestrator"));
}
