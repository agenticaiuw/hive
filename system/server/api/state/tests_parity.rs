use super::*;

#[test]
fn state_caps_external_working_1_to_1_and_marks_unblocked_owner_human_required() {
    let dir = std::env::temp_dir().join(format!("hive-st-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (tok, ts) = ("t".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-state','working',?,?)", args!(ts, ts));
    let head = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Ext Head','q','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(head, aid));
    for i in 0..11 { hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,started_at,updated) values(0,'hive',?,'q','[\"mac\"]','normal','working',?,'checklist',?,?,?)", args!(format!("CK {i}"), aid, ts, ts, ts + i)); }
    for i in 0..4 { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts, aid, head, json!({"id": format!("sub-{i}"), "status": "working", "name": format!("S{i}")}).to_string())); }
    let ow_open = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'hive','Sign DNS','q','[]','normal','open',0,'worker','owner',?,?)", args!(ts, ts));
    let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let v: Value = serde_json::from_slice(&res.body).unwrap();
    let tasks = v["tasks"].as_array().unwrap();
    assert_eq!(tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && t["is_session_root"] != true && t["status"] == "working").count(), 4);
    assert!(!tasks.iter().any(|t| t["id"].as_i64() == Some(ow_open)), "personal assignee='owner' tasks must be excluded from /api/state");
    assert_eq!(handle_post_tasks(&hive, &json!({"title":"Owner chore","assignee":"owner"})).status, 400);
    let mk_tz = |tz: &str, off: &str, inm: Option<&str>| { let mut h: HashMap<String, String> = [("authorization".into(), format!("Bearer {tok}")), ("x-hive-tz".into(), tz.into()), ("x-hive-tz-offset".into(), off.into())].into(); if let Some(e) = inm { h.insert("if-none-match".into(), e.into()); } Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: h, body: vec![], peer: "127.0.0.1".into() } };
    let r1 = handle_state(&hive, &mk_tz("America/Chicago", "-360", None));
    let et1 = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).unwrap().1.clone();
    assert_eq!(serde_json::from_slice::<Value>(&r1.body).unwrap()["owner_tz"], json!({"iana": "America/Chicago", "offset_mins": -360, "label": "America/Chicago (UTC-6)"}));
    assert_eq!(handle_state(&hive, &mk_tz("America/Chicago", "-360", Some(&et1))).status, 304);
    let r3 = handle_state(&hive, &mk_tz("Asia/Taipei", "480", Some(&et1)));
    assert_eq!((r3.status, &serde_json::from_slice::<Value>(&r3.body).unwrap()["owner_tz"]), (200, &json!({"iana": "Asia/Taipei", "offset_mins": 480, "label": "Asia/Taipei (UTC+8)"})));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn canonical_waiting_counts_equal_sum_of_listed_projects_and_exclude_owner_tasks() {
    let dir = std::env::temp_dir().join(format!("hive-st-wait-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (tok, ts) = ("w".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    for (sl, tl) in [("proj-a", "Proj A"), ("proj-b", "Proj B"), ("proj-c", "Proj C")] {
        hive.db.run("insert into projects(slug,title,status,updated) values(?,?,'active',?)", args!(sl, tl, ts));
    }
    let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead A','idle',?,?)", args!(ts, ts));
    let a_sub = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub A','idle',?,?)", args!(ts, ts));
    let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-a','Lead ask','q','[]','normal','needs',?,'checklist','owner','Pick option','Choose A or B',?,?)", args!(a_lead, ts, ts));
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub ask',?,'direct')", args!(ts, json!({"parent_task_id": t_lead}).to_string()));
    let sub_apr_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub owner ask','q','[]','normal','needs',?,'subagent','owner','Confirm deploy','Approve deploy',?,?)", args!(sub_req, a_sub, ts, ts));
    ops::create_approval(&hive, (a_sub, sub_apr_tid), ("mac_shell", "destructive_shell"), ("Approve deploy", "", "h-sub"), ("", ""));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub internal','q','[]','normal','needs',?,'subagent','parent','Internal block','Lead handle',?,?)", args!(sub_req, a_sub, ts, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'proj-a','Legacy owner task','q','[]','normal','open',0,'worker','owner',?,?)", args!(ts, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(0,'proj-b','Error stall','q','[]','normal','needs',0,'direct',1,'error','Crashed','Retry',?,?)", args!(ts, ts));
    let b_apr = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-b','Pending approval','q','[]','normal','needs',0,'direct','owner','Approve send','Send?',?,?)", args!(ts, ts));
    ops::create_approval(&hive, (0, b_apr), ("browser_click", "outbound_message"), ("Send message", "", "h-b"), ("", ""));
    let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let v: Value = serde_json::from_slice(&res.body).unwrap();
    let projects = v["projects"].as_array().unwrap();
    let sum_proj: i64 = projects.iter().map(|p| p["waiting_count"].as_i64().unwrap_or(0)).sum();
    assert_eq!((v["home_waiting_count"].as_i64(), v["home_waiting_count"].as_i64()), (Some(3), Some(sum_proj)));
    assert_eq!(v["waiting_counts"], json!({"proj-a": 2, "proj-b": 1, "proj-c": 0}));
    let pa = projects.iter().find(|p| s(&p["slug"]) == "proj-a").unwrap();
    assert_eq!((pa["waiting_count"].as_i64(), pa["subagent_owner_waiting_count"].as_i64()), (Some(2), Some(1)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn state_exposes_top_level_subagents_for_child_tasks_external_logs_and_transcripts() {
    let dir = std::env::temp_dir().join(format!("hive-st-subs-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let agy_tx = dir.join("agy-home-s1/.gemini/antigravity/brain/ext-root-1/.system_generated/logs/transcript.jsonl");
    let child_tx = dir.join("agy-home-s1/.gemini/antigravity/brain/agy-tx-sub-1/.system_generated/logs/transcript.jsonl");
    std::fs::create_dir_all(agy_tx.parent().unwrap()).unwrap(); std::fs::create_dir_all(child_tx.parent().unwrap()).unwrap();
    std::fs::write(&agy_tx, "{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{\"name\":\"invoke_subagent\",\"args\":{\"Role\":\"\\\"Transcript Auditor\\\"\",\"Prompt\":\"\\\"Check transcript projection\\\"\",\"Model\":\"\\\"flash\\\"\"}}]}\n{\"type\":\"GENERIC\",\"content\":\"Created the following subagent:\\n{\\n  \\\"conversationId\\\": \\\"agy-tx-sub-1\\\"\\n}\"}\n").unwrap();
    std::fs::write(&child_tx, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"Audited live routes.\"}\n").unwrap();

    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (tok, ts) = ("s".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    for (sl, tl, st) in [("alpha", "Alpha", "active"), ("beta", "Beta", "active"), ("old-arch", "Old", "archived")] {
        hive.db.run("insert into projects(slug,title,status,updated) values(?,?,?,?)", args!(sl, tl, st, ts));
    }
    let a_ext = hive.db.run("insert into agents(task_id,kind,role,name,thread,status,at,updated) values(0,'antigravity','external','antigravity:ext-root-1','ext-root-1','working',?,?)", args!(ts, ts));
    let lead_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'Alpha','Alpha Lead','q','[\"mac\"]','normal','working',?,'external',?,?)", args!(a_ext, ts, ts));
    let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Fix right panel','q','[\"mac\"]','normal','working',?,'checklist',?,?)", args!(a_ext, ts, ts));
    let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Wire external hooks','q','[\"mac\"]','normal','working',?,'checklist',?,?)", args!(a_ext, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_a, a_ext));
    let a_sub = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','subagent','Backend Worker','working','gpt-6','high',?,?)", args!(ts, ts));
    let r_sub = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'vm','','Build API',?,'direct','alpha')", args!(ts, json!({"parent_task_id": lead_a, "backing_task_id": ck1, "target_tasks": [ck1]}).to_string()));
    let sub_work = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,started_at,at,updated) values(?,'Alpha','Backend Worker','Build API','[\"vm\"]','normal','working',?,'subagent',?,?,?)", args!(r_sub, a_sub, ts - 10_000, ts - 10_000, ts));
    let r_err = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'vm','','Err Sub',?,'direct','beta')", args!(ts, json!({"parent_task_id": lead_a}).to_string()));
    let sub_err = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(?,'beta','Errored Worker','q','[\"vm\"]','normal','needs',0,'subagent',1,'error','Crashed','Retry',?,?)", args!(r_err, ts, ts));
    let r_done = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'vm','','Done Sub',?,'direct','alpha')", args!(ts, json!({"parent_task_id": lead_a}).to_string()));
    let sub_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(?,'alpha','Finished Worker','q','[\"vm\"]','normal','done',0,'subagent','Done',?,?,?)", args!(r_done, ts, ts, ts));
    let _sub_drop = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Dropped Worker','q','[\"vm\"]','normal','dropped',0,'subagent',?,?)", args!(r_done, ts, ts));
    let arch_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'old-arch','Archived Root','q','[\"mac\"]','normal','working',0,'external',?,?)", args!(ts, ts));
    // External IDE subagent lifecycle via /api/tasks/:id/progress (pre -> post rekey -> heartbeat) + stale + duplicate child log + archived log.
    assert_eq!(handle_task_progress(&hive, ck2, &json!({"who":"subagent","text":json!({"id":"call_ext_1","call_id":"call_ext_1","name":"Mac IDE Helper","status":"working","model":"flash","prompt":"Implement external subagent reporting","target_task_ids":[ck2]}).to_string()})).status, 200);
    assert_eq!(handle_task_progress(&hive, ck2, &json!({"who":"subagent","text":json!({"id":"uuid-ext-1","call_id":"call_ext_1","name":"Mac IDE Helper","status":"working","model":"flash","prompt":"Implement external subagent reporting","target_task_ids":[ck2]}).to_string()})).status, 200);
    assert_eq!(handle_task_progress(&hive, ck2, &json!({"who":"subagent","text":json!({"id":"uuid-ext-1","status":"working","heartbeat":true,"summary":"Editing subagent_owner.rs"}).to_string()})).status, 200);
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 150_000, a_ext, ck2, json!({"id":"uuid-stale","name":"Stale Helper","status":"working"}).to_string()));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts, a_ext, lead_a, json!({"id":format!("task-{sub_done}"),"task_id":sub_done,"name":"Finished Worker","status":"working"}).to_string()));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,0,?,0,'subagent',?)", args!(ts, arch_t, json!({"id":"uuid-arch","name":"Arch Helper","status":"working"}).to_string()));

    let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let subs = serde_json::from_slice::<Value>(&res.body).unwrap()["subagents"].as_array().unwrap().clone();
    let by_id = |id: &str| subs.iter().find(|x| s(&x["id"]) == id).cloned();
    let ch = by_id(&format!("task-{sub_work}")).expect("child task subagent present");
    assert_eq!((s(&ch["kind"]).as_str(), ch["task_id"].as_i64(), ch["parent_task_id"].as_i64(), ch["agent_id"].as_i64(), s(&ch["project"]).as_str(), s(&ch["name"]).as_str(), s(&ch["status"]).as_str(), s(&ch["model"]).as_str(), s(&ch["effort"]).as_str()), ("child_task", Some(sub_work), Some(lead_a), Some(a_sub), "alpha", "Backend Worker", "working", "gpt-6", "high"));
    assert_eq!(ch["target_task_ids"], json!([ck1]));
    let er = by_id(&format!("task-{sub_err}")).expect("errored child subagent present");
    assert_eq!((s(&er["status"]).as_str(), er["needs_is_error"].as_bool(), s(&er["project"]).as_str()), ("error", Some(true), "beta"));
    let dn = by_id(&format!("task-{sub_done}")).expect("done child subagent present");
    assert_eq!((s(&dn["status"]).as_str(), subs.iter().filter(|x| x["task_id"].as_i64() == Some(sub_done) || s(&x["id"]) == format!("task-{sub_done}")).count()), ("done", 1));
    let ext = by_id("uuid-ext-1").expect("external IDE subagent coalesced under real UUID");
    assert_eq!((s(&ext["kind"]).as_str(), ext["parent_task_id"].as_i64(), s(&ext["project"]).as_str(), s(&ext["status"]).as_str(), s(&ext["summary"]).as_str(), &ext["target_task_ids"]), ("inner", Some(ck2), "alpha", "working", "Editing subagent_owner.rs", &json!([ck2])));
    assert!(ext["started_at"].as_i64().unwrap_or(0) > 0 && by_id("call_ext_1").is_none());
    assert_eq!(s(&by_id("uuid-stale").expect("stale inner present")["status"]), "done");
    let tx_sub = by_id("agy-tx-sub-1").expect("live transcript subagent present");
    assert_eq!((s(&tx_sub["project"]).as_str(), tx_sub["parent_task_id"].as_i64(), s(&tx_sub["status"]).as_str()), ("alpha", Some(lead_a), "working"));
    assert!(by_id("uuid-arch").is_none() && !subs.iter().any(|x| s(&x["name"]) == "Dropped Worker"));
    std::fs::remove_dir_all(dir).ok();
}
