use super::{tests::{req, test_hive}, *};

#[test]
fn external_end_endpoint_enforces_pause_options_saves_outcome_and_falls_back_to_agent_log() {
    let (hive, state) = test_hive("pause-parity", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| { let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() }; let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &raw, "127.0.0.1")); (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null)) };
    let (t1, t2, t3) = (hive.add_task(0, &json!({"title":"Proposal review","mode":"external","agent":"antigravity:p-parity"})), hive.add_task(0, &json!({"title":"Prereq build","mode":"external","agent":"antigravity:p-parity"})), hive.add_task(0, &json!({"title":"Downstream task","mode":"external","agent":"antigravity:p-parity"})));
    let (st_bad, err_bad) = call("POST", &format!("/api/tasks/{t1}/end"), json!({"done":false,"why":"Need sign-off","need":"Approve plan?"}));
    assert!(st_bad == 400 && s(&err_bad["error"]).contains("clickable options") && s(&err_bad["error"]).contains("outcome"));
    let full_plan = format!("## Proposal Plan\n\n{}", "Detailed migration step and verification checklist. ".repeat(70).trim());
    assert_eq!(call("POST", &format!("/api/tasks/{t1}/end"), json!({"done":false,"why":"Ready for review","need":"Approve plan?","outcome":full_plan,"options":[{"label":"Approve & proceed"},{"label":"Adjust scope"}]})).0, 200);
    let (st_out, out_v) = call("GET", &format!("/api/tasks/{t1}/outcome"), Value::Null);
    assert_eq!((st_out, s(&out_v["outcome"]), out_v["clarify"]["options"].as_array().map(Vec::len), out_v["clarify"]["options"][0]["recommended"].as_bool()), (200, full_plan, Some(2), Some(true)));
    assert_eq!(call("POST", &format!("/api/tasks/{t3}/end"), json!({"done":false,"depends_on":[t2]})).0, 200);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t3)).unwrap()["status"]), "waiting_on");
    let legacy = hive.add_task(0, &json!({"title":"Legacy paused","mode":"external","agent":"antigravity:p-legacy"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(legacy)).unwrap()["agent_id"].as_i64().unwrap();
    hive.db.run("update tasks set status='needs', outcome='', why='Need choice', need='Pick', progress='<input type=\"fil' where id=?", args!(legacy));
    let long_log = format!("## Legacy Full Proposal\n\n{}", "Complete plan detail line for owner review. ".repeat(75).trim());
    hive.log(aid, legacy, 0, "agent", &long_log);
    assert_eq!(s(&call("GET", &format!("/api/tasks/{legacy}/outcome"), Value::Null).1["outcome"]), long_log);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn unified_human_agent_task_graph_timing_and_marketplace_hints_e2e() {
    let (hive, state) = test_hive("unified-task-graph", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| { let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() }; let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &raw, "127.0.0.1")); (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null)) };
    let (s_a, v_a) = call("POST", "/api/tasks", json!({"title":"Draft release notes","mode":"external","agent":"antigravity:g1","project":"demo-graph","estimated_mins":10}));
    let (tid_a, (s_b, v_b)) = (v_a["id"].as_i64().unwrap(), call("POST", "/api/tasks", json!({"title":"Review release notes","assignee":"owner","estimated_mins":20,"due_at":"2026-12-28T17:00:00Z","depends_on":[v_a["id"]],"project":"demo-graph"})));
    let (tid_b, (s_c, v_c)) = (v_b["id"].as_i64().unwrap(), call("POST", "/api/tasks", json!({"title":"Publish release","assignee":"agent","depends_on":[v_b["id"]],"project":"demo-graph"})));
    let tid_c = v_c["id"].as_i64().unwrap();
    assert_eq!((s_a, s_b, s_c), (200, 200, 200));
    let b0 = hive.db.get("select status, assignee, agent_id, estimated_mins, due_at, started_at from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!((s(&b0["status"]), s(&b0["assignee"]), b0["agent_id"].is_null(), b0["estimated_mins"].as_i64(), b0["due_at"].as_i64().unwrap_or(0) > 0, b0["started_at"].as_i64()), ("waiting_on".into(), "owner".into(), true, Some(20), true, Some(0)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "waiting_on");
    let ot0 = call("GET", "/api/owner-tasks", Value::Null).1["tasks"].as_array().unwrap().clone();
    let ot0_b = ot0.iter().find(|t| t["id"] == tid_b).unwrap();
    assert_eq!((&ot0_b["unblocked"], &ot0_b["estimated_mins"], &ot0_b["depends_on"], &ot0_b["project"], &ot0_b["has_view"]), (&json!(false), &json!(20), &json!([tid_a]), &json!("demo-graph"), &json!(false)));
    assert_eq!(call("POST", &format!("/api/tasks/{tid_a}/end"), json!({"done":true,"outcome":"Draft complete"})).0, 200);
    let a_done = hive.db.get("select status, started_at, completed_at from tasks where id=?", args!(tid_a)).unwrap();
    assert!(s(&a_done["status"]) == "done" && a_done["started_at"].as_i64().unwrap_or(0) > 0 && a_done["completed_at"].as_i64().unwrap_or(0) > 0);
    hive.tick();
    let b1 = hive.db.get("select status, agent_id from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!((s(&b1["status"]), b1["agent_id"].is_null()), ("open".into(), true));
    let ot1_b = call("GET", "/api/owner-tasks", Value::Null).1["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid_b).unwrap().clone();
    assert_eq!((&ot1_b["status"], &ot1_b["unblocked"], &ot1_b["estimated_mins"]), (&json!("open"), &json!(true), &json!(20)));
    let st_b = call("GET", "/api/state", Value::Null).1["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid_b).unwrap().clone();
    let out_b = call("GET", &format!("/api/tasks/{tid_b}/outcome"), Value::Null).1;
    assert_eq!((&st_b["assignee"], st_b["due_at"].as_i64().unwrap_or(0) > 0, &out_b["assignee"], out_b["due_at"].as_i64().unwrap_or(0) > 0), (&json!("owner"), true, &json!("owner"), true));
    let (sc_b, comp_b) = call("POST", &format!("/api/tasks/{tid_b}/complete"), json!({"outcome":"Approved release notes"}));
    assert_eq!((sc_b, &comp_b["ok"], &comp_b["id"], &comp_b["unblocked"]), (200, &json!(true), &json!(tid_b), &json!([tid_c])));
    let b2 = hive.db.get("select status, completed_at, reviewed_at from tasks where id=?", args!(tid_b)).unwrap();
    assert!(s(&b2["status"]) == "done" && b2["completed_at"].as_i64().unwrap_or(0) > 0 && b2["reviewed_at"].as_i64().unwrap_or(0) > 0);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "open");
    assert!(hive.db.get("select 1 from log where task_id=? and who='tool-item' and text like '%complete_task%'", args!(tid_b)).is_some());
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Timing','working',1,1)", &[]);
    let root = hive.add_task(0, &json!({"title":"Timing Root","mode":"direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let ck_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Human check","quote":"Human check","assignee":"owner","estimated_mins":15},{"title":"Follow-up step","quote":"Follow-up step","after":0}]}), aid, root).unwrap())).unwrap();
    let (ck_o, ck_a) = (ck_add["tasks"][0]["id"].as_i64().unwrap(), ck_add["tasks"][1]["id"].as_i64().unwrap());
    assert_eq!((&ck_add["tasks"][0]["status"], hive.db.get("select started_at from tasks where id=?", args!(ck_o)).unwrap()["started_at"].as_i64()), (&json!("open"), Some(0)));
    let started_v: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task":ck_o,"estimated_mins":25}), aid, root).unwrap())).unwrap();
    assert!(started_v["started"][0]["started_at"].as_i64().unwrap_or(0) > 0 && started_v["started"][0]["estimated_mins"] == 25);
    let _ = hive.tool_inner("end_tasks", &json!({"task":ck_o,"done":true,"outcome":"Verified by owner"}), aid, root).unwrap();
    let ck_done = hive.db.get("select started_at, completed_at from tasks where id=?", args!(ck_o)).unwrap();
    assert!(ck_done["started_at"].as_i64().unwrap_or(0) > 0 && ck_done["completed_at"].as_i64().unwrap_or(0) > 0 && s(&hive.db.get("select status from tasks where id=?", args!(ck_a)).unwrap()["status"]) == "working");
    ops::save_app(&hive, &json!({"slug":"clip-editor","title":"Clip Editor","description":"Trim video and edit audio clips","tags":["video","audio","trim"],"html":"<main>Clip</main>"})).unwrap();
    let ((_, mkt_res), (_, rust_res)) = (call("POST", "/api/tasks", json!({"title":"Trim video clips in clip editor","quote":"trim video and edit audio clips"})), call("POST", "/api/tasks", json!({"title":"Fix Rust parser error","quote":"fix rust compiler error in parser"})));
    assert!(s(&mkt_res["marketplace_hint"]).contains("clip-editor") && rust_res.get("marketplace_hint").is_none()); std::fs::remove_dir_all(state).ok();
}
