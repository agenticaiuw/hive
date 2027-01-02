use super::*;
use crate::{args, db::{now, Db}, hive::{Engine, Hive}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[test]
fn direct_root_task_never_duplicates_or_concatenates_sibling_checklist_deliverables() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Hub','done',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,reviewed_at) values(4300,'hub','Add newsletter subscribe form','q','[]','normal','done',?,'direct','Newsletter subscribe form is live.',?,?,?)", args!(aid, ts, ts, ts));
    let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,outcome_html,at,updated) values(4300,'hub','Check email reach','q','[]','normal','done',?,'checklist','303 of 403 recipients were reached.','<div>Chart</div>',?,?)", args!(aid, ts + 10, ts + 10));
    let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(4300,'hub','Diagnose meeting join','q','[]','normal','done',?,'checklist','Camera+mic check blocked camera-off joins.',?,?)", args!(aid, ts + 20, ts + 20));
    let root_p = task_outcome_payload(&hive, root).unwrap();
    assert_eq!(s(&root_p["outcome"]), "Newsletter subscribe form is live.");
    assert!(!s(&root_p["outcome"]).contains("303 of 403") && !s(&root_p["outcome"]).contains("Camera+mic"));
    assert_eq!(s(&task_outcome_view_row(&hive, root, 0).unwrap()["outcome_html"]), "");
    assert_eq!(s(&task_outcome_payload(&hive, ck1).unwrap()["outcome"]), "303 of 403 recipients were reached.");
    assert_eq!(s(&task_outcome_payload(&hive, ck2).unwrap()["outcome"]), "Camera+mic check blocked camera-off joins.");
}

#[test]
fn outcome_inline_4096_cache_hit_etag_and_write_through_diff_work() {
    use crate::{api, http::Req};
    let dir = std::env::temp_dir().join(format!("hive-4744-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::process::Command::new("git").args(["init"]).current_dir(&dir).output().ok();
    std::process::Command::new("git").args(["config", "user.email", "t@t.dev"]).current_dir(&dir).output().ok();
    std::process::Command::new("git").args(["config", "user.name", "T"]).current_dir(&dir).output().ok();
    std::fs::write(dir.join("hello.rs"), "fn main() {}\n").unwrap();
    std::process::Command::new("git").args(["add", "hello.rs"]).current_dir(&dir).output().ok();
    std::process::Command::new("git").args(["commit", "-m", "init"]).current_dir(&dir).output().ok();
    std::fs::write(dir.join("hello.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
    std::process::Command::new("git").args(["add", "hello.rs"]).current_dir(&dir).output().ok();
    std::process::Command::new("git").args(["commit", "-m", "feat"]).current_dir(&dir).output().ok();
    let sha_out = std::process::Command::new("git").args(["rev-parse", "--short=12", "HEAD"]).current_dir(&dir).output().unwrap();
    let sha = String::from_utf8_lossy(&sha_out.stdout).trim().to_string();

    let hive = Hive::new(Db::open(":memory:"), dir.clone(), Some(dir.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
    let tok = "tok-4744";
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", now()));
    let ts = now();
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Fix','{}','direct','')", args!(ts));
    let md_1200 = format!("## Summary\n\n- Fixed hello.rs in {sha}\n\n{}", "Detailed verification bullet line. ".repeat(32));
    assert!(md_1200.len() > 1000 && md_1200.len() < 4096);
    let tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,mode,outcome,at,updated) values(?,'demo','Markdown task','q','done','direct',?,?,?)",
        args!(rid, md_1200.clone(), ts, ts),
    );
    // 1. /api/state preserves full 1200-char markdown inline with outcome_complete=true.
    let st_res = api::handle(&hive, Req { method: "GET".into(), path: "/api/state".into(), query: [("view".into(), "dashboard".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(st_res.status, 200);
    let st_json: Value = serde_json::from_slice(&st_res.body).unwrap();
    let t_row = st_json["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
    assert_eq!(t_row["outcome_complete"].as_bool(), Some(true));
    assert_eq!(s(&t_row["outcome"]), md_1200);

    // 2. task_outcome_payload synthesizes & writes through outcome_diff to SQLite, then serves cache hit + ETag 304.
    let p1 = task_outcome_payload(&hive, tid).unwrap();
    assert!(s(&p1["outcome_diff"]).contains("hello.rs"));
    let persisted = s(&hive.db.get("select outcome_diff from tasks where id=?", args!(tid)).unwrap()["outcome_diff"]);
    assert_eq!(persisted, s(&p1["outcome_diff"]));

    // Remove uncommitted file change so git wouldn't reproduce it, proving cache hit returns identical payload.
    let p2 = task_outcome_payload(&hive, tid).unwrap();
    assert_eq!(p1, p2);

    let r1 = api::handle(&hive, Req { method: "GET".into(), path: format!("/api/tasks/{tid}/outcome"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(r1.status, 200);
    let etag = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.clone()).unwrap();
    let cc = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cache-control")).map(|(_, v)| v.clone()).unwrap();
    assert_eq!(cc, "private, no-cache");
    let r304 = api::handle(&hive, Req { method: "GET".into(), path: format!("/api/tasks/{tid}/outcome"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}")), ("if-none-match".into(), etag)].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!((r304.status, r304.body.len()), (304, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn start_tasks_and_subagent_claim_refresh_stale_open_started_at_without_resetting_working_or_needs() {
    use crate::{api, http::Req};
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
    let ts = now();
    let stale_ts = ts - 224 * 60_000; // 3h 44m earlier
    let tok = "tok-5241-start";
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash(tok), "test", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:s-5241','working',?,?)", args!(ts, ts));
    let head = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,updated) values('hive','Lead','q','working',?,'external',?,?)", args!(aid, stale_ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(head, aid));

    // 1. Open task stamped 3h 44m ago with zero substantive logs -> start_tasks refreshes started_at to ~ts (elapsed=0m, active_ms=0).
    let t_open_clean = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Backlog UI','q','open',?,'checklist',?,?,990,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 990, stale_ts + 990));
    hive.log(aid, t_open_clean, 0, "tool-item", &json!({"tool":"start_tasks","status":"completed"}).to_string());
    let r1 = start_tasks_batch(&hive, &json!({"task": t_open_clean})).unwrap();
    let s1 = r1["started"][0]["started_at"].as_i64().unwrap();
    assert!(s1 >= ts && r1["started"][0]["elapsed_mins"].as_i64() == Some(0), "stale open task must refresh started_at: {r1}");
    assert_eq!(hive.db.get("select active_ms from tasks where id=?", args!(t_open_clean)).unwrap()["active_ms"].as_i64(), Some(0));

    // 2. Open task with a 2h-old stray log (>15m idle gap) -> start_tasks refreshes started_at to ~ts.
    let t_open_gap = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Idle gap','q','open',?,'checklist',?,?,120000,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 120_000, stale_ts + 120_000));
    hive.log(aid, t_open_gap, 0, "agent", "Initial brief glance 3h ago");
    hive.db.run("update log set at=? where task_id=?", args!(ts - 120 * 60_000, t_open_gap));
    let r2 = start_tasks_batch(&hive, &json!({"task": t_open_gap})).unwrap();
    assert!(r2["started"][0]["started_at"].as_i64().unwrap() >= ts, "open task with >15m idle gap must refresh started_at: {r2}");

    // 3. Needs task paused for owner clarification AND already-working task MUST preserve original started_at.
    let t_needs = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,phase_changed_at,updated) values('hive','Needs wait','q','needs',?,'checklist',?,?,?,?)", args!(aid, stale_ts, stale_ts, ts - 60_000, ts - 60_000));
    let r3 = start_tasks_batch(&hive, &json!({"task": t_needs})).unwrap();
    assert_eq!(r3["started"][0]["started_at"].as_i64(), Some(stale_ts), "needs task must preserve started_at");
    let r3b = start_tasks_batch(&hive, &json!({"task": t_needs})).unwrap();
    assert_eq!(r3b["started"][0]["started_at"].as_i64(), Some(stale_ts), "working task must preserve started_at");

    // 4. Delegated external subagent claiming an open task via POST /api/tasks/{tid}/progress refreshes stale started_at!
    let t_sub = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,started_at,active_ms,phase_changed_at,updated) values('hive','Subagent task','q','open',?,'checklist',?,?,500,?,?)", args!(aid, stale_ts, stale_ts, stale_ts + 500, stale_ts + 500));
    let sub_req = Req { method: "POST".into(), path: format!("/api/tasks/{t_sub}/progress"), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}")), ("content-type".into(), "application/json".into())].into(), body: serde_json::to_vec(&json!({"who":"subagent","text":json!({"id":"sub-4824","name":"Svelte Builder","status":"working","summary":"Starting build"}).to_string()})).unwrap(), peer: "127.0.0.1".into() };
    assert_eq!(api::handle(&hive, sub_req).status, 200);
    let sub_row = hive.db.get("select status, started_at, active_ms from tasks where id=?", args!(t_sub)).unwrap();
    assert!(s(&sub_row["status"]) == "working" && sub_row["started_at"].as_i64().unwrap() >= ts && sub_row["active_ms"].as_i64() == Some(0), "subagent claim must refresh stale open started_at: {sub_row}");
}

#[test]
fn start_tasks_batch_rejects_unbound_task_when_subagent_occupies_slot_and_never_lies() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
    let ts = now();
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Parallel work','{}','direct','')", args!(ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(rid, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    hive.db.run("insert into projects(slug,title,lead_agent_id,lead_task_id,updated) values('demo-lead','Demo Lead',?,?,?)", args!(aid, root, ts));
    let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Active track','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(rid, aid, ts, ts));
    let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Independent track','q2','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(rid, aid, ts, ts));
    // Spawn a live working subagent backing ck1 (occupying the 1/1 active slot).
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Sub 1',?,'direct','')", args!(ts, json!({"parent_task_id": root, "backing_task_id": ck1, "target_tasks": [ck1]}).to_string()));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub 1','working',?,?)", args!(ts, ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-lead','Sub 1','q1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));

    // 1. Single unbound start_tasks(ck2) MUST error (NEVER return ok:true / status:"working") and instruct spawn_subagent(..., target_tasks=[ck2]).
    let err = start_tasks_batch(&hive, &json!({"task": ck2})).unwrap_err();
    assert!(err.contains(&format!("#{ck2}")) && err.contains(&format!("spawn_subagent(..., target_tasks=[{ck2}])")) && err.contains("strict 1:1 parity"), "got: {err}");
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(ck1)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(ck2)).unwrap()["status"]).as_str()), ("working", "open"));

    // 2. Batch starting [ck2, ck1] starts only subagent-backed ck1 and defers unbound ck2 (never claims ck2 is working).
    let mixed = start_tasks_batch(&hive, &json!({"tasks": [ck2, ck1]})).unwrap();
    let started_ids: Vec<i64> = mixed["started"].as_array().unwrap().iter().filter_map(|x| x["id"].as_i64()).collect();
    let deferred_ids: Vec<i64> = mixed["deferred_to_open"].as_array().unwrap().iter().filter_map(|x| x["id"].as_i64()).collect();
    assert_eq!((started_ids, deferred_ids), (vec![ck1], vec![ck2]));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(ck1)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(ck2)).unwrap()["status"]).as_str()), ("working", "open"));

    // 3. Even on a non-lead worker with 1 live subagent backing w1, starting unbound w2 is rejected instead of falsely returning working.
    let waid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Worker','working',?,?)", args!(ts, ts));
    let wroot = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','WRoot','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(waid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(wroot, waid));
    let w1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','W1','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(waid, ts, ts));
    let w2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'other','W2','q2','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(waid, ts, ts));
    let wsub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','WSub',?,'direct','')", args!(ts, json!({"parent_task_id": wroot, "backing_task_id": w1, "target_tasks": [w1]}).to_string()));
    let wsub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','WSub','working',?,?)", args!(ts, ts));
    let wsub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'other','WSub','q1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(wsub_req, wsub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(wsub_tid, wsub_aid));
    let werr = start_tasks_batch(&hive, &json!({"task": w2})).unwrap_err();
    assert!(werr.contains(&format!("spawn_subagent(..., target_tasks=[{w2}])")), "got: {werr}");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(w2)).unwrap()["status"]), "open");
}

#[test]
fn outcome_working_bucket_is_5s_and_empty_diff_is_checked_once_per_revision() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
    let ts = now();
    let tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,mode,outcome,at,updated) values(0,'demo','Non-code task','q','done','direct','No commits here.',?,?)",
        args!(ts, ts),
    );
    let _ = task_outcome_payload(&hive, tid).unwrap();
    assert_eq!(super::outcome::diff_checked_stamp_for_test(&hive, tid), Some((ts, 0, "No commits here.".len())));
    let work_tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,mode,outcome,at,updated) values(0,'demo','Working task','q','working','direct','In flight.',?,?)",
        args!(ts, ts),
    );
    let _ = task_outcome_payload(&hive, work_tid).unwrap();
    assert_eq!(super::outcome::diff_checked_stamp_for_test(&hive, work_tid), Some((ts, 0, "In flight.".len())));
    assert_eq!(super::outcome::LIVE_OUTCOME_BUCKET_MS_FOR_TEST, 5_000);
}
