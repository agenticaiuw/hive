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
