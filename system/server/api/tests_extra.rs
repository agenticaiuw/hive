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
    let tid_a = v_a["id"].as_i64().unwrap();
    // Personal assignee='owner' tasks are retired and rejected; /api/owner-tasks returns 404.
    assert_eq!(call("POST", "/api/tasks", json!({"title":"Review release notes","assignee":"owner","project":"demo-graph"})).0, 400);
    assert_eq!(call("GET", "/api/owner-tasks", Value::Null).0, 404);
    let (s_b, v_b) = call("POST", "/api/tasks", json!({"title":"Verify release notes","assignee":"agent","estimated_mins":20,"due_at":"2026-12-28T17:00:00Z","depends_on":[tid_a],"project":"demo-graph"}));
    let (tid_b, (s_c, v_c)) = (v_b["id"].as_i64().unwrap(), call("POST", "/api/tasks", json!({"title":"Publish release","assignee":"agent","depends_on":[v_b["id"]],"project":"demo-graph"})));
    let tid_c = v_c["id"].as_i64().unwrap();
    assert_eq!((s_a, s_b, s_c), (200, 200, 200));
    let b0 = hive.db.get("select status, assignee, agent_id, estimated_mins, due_at, started_at from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!((s(&b0["status"]), s(&b0["assignee"]), b0["agent_id"].is_null(), b0["estimated_mins"].as_i64(), b0["due_at"].as_i64().unwrap_or(0) > 0, b0["started_at"].as_i64()), ("waiting_on".into(), "agent".into(), true, Some(20), true, Some(0)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "waiting_on");
    assert_eq!(call("POST", &format!("/api/tasks/{tid_a}/end"), json!({"done":true,"outcome":"Draft complete"})).0, 200);
    let a_done = hive.db.get("select status, started_at, completed_at from tasks where id=?", args!(tid_a)).unwrap();
    assert!(s(&a_done["status"]) == "done" && a_done["started_at"].as_i64().unwrap_or(0) > 0 && a_done["completed_at"].as_i64().unwrap_or(0) > 0);
    let st_b = call("GET", "/api/state", Value::Null).1["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid_b).unwrap().clone();
    let out_b = call("GET", &format!("/api/tasks/{tid_b}/outcome"), Value::Null).1;
    assert_eq!((&st_b["assignee"], st_b["due_at"].as_i64().unwrap_or(0) > 0, &out_b["assignee"], out_b["due_at"].as_i64().unwrap_or(0) > 0), (&json!("agent"), true, &json!("agent"), true));
    let (sc_b, comp_b) = call("POST", &format!("/api/tasks/{tid_b}/complete"), json!({"outcome":"Approved release notes"}));
    assert_eq!((sc_b, &comp_b["ok"], &comp_b["id"], &comp_b["unblocked"]), (200, &json!(true), &json!(tid_b), &json!([tid_c])));
    let b2 = hive.db.get("select status, completed_at, reviewed_at from tasks where id=?", args!(tid_b)).unwrap();
    assert!(s(&b2["status"]) == "done" && b2["completed_at"].as_i64().unwrap_or(0) > 0 && b2["reviewed_at"].as_i64().unwrap_or(0) > 0);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "open");
    assert!(hive.db.get("select 1 from log where task_id=? and who='tool-item' and text like '%complete_task%'", args!(tid_b)).is_some());
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Timing','working',1,1)", &[]);
    let root = hive.add_task(0, &json!({"title":"Timing Root","mode":"direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let ck_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Verification check","quote":"Verification check","estimated_mins":15},{"title":"Follow-up step","quote":"Follow-up step","after":0}]}), aid, root).unwrap())).unwrap();
    let (ck_o, ck_a) = (ck_add["tasks"][0]["id"].as_i64().unwrap(), ck_add["tasks"][1]["id"].as_i64().unwrap());
    let started_v: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task":ck_o,"estimated_mins":25}), aid, root).unwrap())).unwrap();
    assert!(started_v["started"][0]["started_at"].as_i64().unwrap_or(0) > 0 && started_v["started"][0]["estimated_mins"] == 25);
    let _ = hive.tool_inner("end_tasks", &json!({"task":ck_o,"done":true,"outcome":"Verified"}), aid, root).unwrap();
    let ck_done = hive.db.get("select started_at, completed_at from tasks where id=?", args!(ck_o)).unwrap();
    assert!(ck_done["started_at"].as_i64().unwrap_or(0) > 0 && ck_done["completed_at"].as_i64().unwrap_or(0) > 0 && s(&hive.db.get("select status from tasks where id=?", args!(ck_a)).unwrap()["status"]) == "open");
    ops::save_app(&hive, &json!({"slug":"clip-editor","title":"Clip Editor","description":"Trim video and edit audio clips","tags":["video","audio","trim"],"html":"<main>Clip</main>"})).unwrap();
    let ((_, mkt_res), (_, rust_res)) = (call("POST", "/api/tasks", json!({"title":"Trim video clips in clip editor","quote":"trim video and edit audio clips"})), call("POST", "/api/tasks", json!({"title":"Fix Rust parser error","quote":"fix rust compiler error in parser"})));
    assert!(s(&mkt_res["marketplace_hint"]).contains("clip-editor") && rust_res.get("marketplace_hint").is_none()); std::fs::remove_dir_all(state).ok();
}

#[test]
fn session_log_window_anchors_conversation_turns_across_tool_noise_and_sibling_tasks() {
    let (hive, state) = test_hive("conv-log-window", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |p: &str, q: &[(&str, &str)]| -> (u16, Value) {
        let r = handle(&hive, req("GET", p, q, &[("authorization", &auth)], &[], "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'mac','','Root','{\"execution_target\":\"vm\"}','direct','')", &[]);
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','antigravity:transferred-sess','working',1,1)", &[]);
    let t_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Root task','Root','working',?,'checklist',1,1)", args!(rid, aid));
    let t_sib = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Sibling task','Sib','working',?,'checklist',2,2)", args!(rid, aid));
    hive.db.run("update agents set task_id=? where id=?", args!(t_root, aid));

    // Yesterday's message, then 30 tool rows, then today's messages on sibling & root + orphan task_id=0 row, then 160 pure tool/command noise rows.
    hive.log(aid, t_root, 0, "owner", "Yesterday owner prompt");
    for i in 0..30 { hive.log(aid, t_root, 0, "tool-item", &json!({"tool":"read_file","i":i}).to_string()); }
    hive.log(aid, t_sib, 0, "owner", "Today sibling prompt");
    hive.log(aid, 0, 0, "progress", "[working] Orphan agent_id progress row");
    hive.log(aid, t_root, 0, "owner", "Today latest owner prompt");
    hive.log(aid, t_root, 0, "agent", "Today agent reply");
    for i in 0..160 {
        hive.log(aid, t_root, 0, if i % 2 == 0 { "tool-item" } else { "command" }, &format!("noise step #{i}"));
    }

    // 1. Initial load (after=0, default tail=120): despite 160 trailing noise rows, all recent conversation rows across sibling/agent_id are anchored & sorted ascending!
    let (st0, v0) = get(&format!("/api/tasks/{t_root}"), &[("session", "1"), ("after", "0")]);
    assert_eq!((st0, v0["task"]["session_is_external"].as_bool(), v0["task"]["execution_target"].as_str()), (200, Some(false), Some("vm")));
    let rows0 = v0["log"].as_array().unwrap();
    let ids0: Vec<i64> = rows0.iter().filter_map(|r| r["id"].as_i64()).collect();
    assert!(ids0.windows(2).all(|w| w[0] < w[1]), "rows must be strictly ascending and deduplicated");
    let has_txt = |rows: &[Value], needle: &str| rows.iter().any(|r| s(&r["text"]).contains(needle));
    assert!(has_txt(rows0, "Today latest owner prompt") && has_txt(rows0, "Today agent reply") && has_txt(rows0, "Today sibling prompt") && has_txt(rows0, "Orphan agent_id progress row"));
    assert!(has_txt(rows0, "noise step #159"), "latest live tail rows must remain intact");

    // 2. Load older (before=...) through pure noise still surfaces older conversation rows.
    let mid_id = rows0.iter().find(|r| s(&r["text"]).contains("Today sibling prompt")).unwrap()["id"].as_i64().unwrap();
    let (stb, vb) = get(&format!("/api/tasks/{t_root}"), &[("session", "1"), ("before", &mid_id.to_string()), ("tail", "15")]);
    assert_eq!(stb, 200);
    let rows_b = vb["log"].as_array().unwrap();
    assert!(has_txt(rows_b, "Yesterday owner prompt"), "before pagination must anchor older conversation rows past tool noise");
    assert!(rows_b.iter().all(|r| r["id"].as_i64().unwrap() < mid_id));

    // 3. Large-gap incremental poll (after=1, tail=20): jumps cleanly to latest window + recent conversation turns instead of getting stuck on old noise.
    let first_id = ids0[0];
    let (sta, va) = get(&format!("/api/tasks/{t_root}"), &[("session", "1"), ("after", &first_id.to_string()), ("tail", "20")]);
    assert_eq!(sta, 200);
    let rows_a = va["log"].as_array().unwrap();
    assert!(has_txt(rows_a, "Today latest owner prompt") && has_txt(rows_a, "noise step #159"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn state_preserves_cloud_execution_target_across_sibling_tasks_and_transfer_updates_project() {
    let (hive, state) = test_hive("cloud-proj-persist", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Option<Value>| -> (u16, Value) {
        let b = body.map(|v| v.to_string().into_bytes()).unwrap_or_default();
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &b, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    hive.db.run("insert into projects(slug,title,path,node,default_nodes,status,updated) values('demo-cloud','demo-cloud','/Users/you/demo-cloud','mac','[]','active',1)", &[]);
    let r_vm = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(10,'mac','antigravity:sess-c','T1','{\"execution_target\":\"vm\",\"folder\":\"/Users/you/demo-cloud\",\"project\":\"demo-cloud\"}','external','')", &[]);
    let r_plain = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(20,'mac','antigravity:sess-c','T2','{\"folder\":\"/Users/you/demo-cloud\",\"project\":\"demo-cloud\"}','external','')", &[]);
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:sess-c','working',10,20)", &[]);
    let t_vm = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-cloud','Old VM task','T1','[\"mac\",\"vm\"]','working',?,'external',10,10)", args!(r_vm, aid));
    let t_new = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-cloud','Newer sibling task','T2','[\"mac\"]','working',?,'external',20,20)", args!(r_plain, aid));
    hive.db.run("update agents set task_id=? where id=?", args!(t_new, aid));

    // Even before full transfer, /api/state must preserve execution_target='vm' across all tasks of the agent instead of dropping it for the newer sibling lacking execution_target.
    let (st1, v1) = call("GET", "/api/state", None);
    assert_eq!(st1, 200);
    let tasks1 = v1["tasks"].as_array().unwrap();
    let row_new = tasks1.iter().find(|t| t["id"].as_i64() == Some(t_new)).unwrap();
    assert_eq!(row_new["execution_target"].as_str(), Some("vm"), "newer sibling task must inherit agent's non-empty execution_target='vm'");

    // Transferring via handoff-node(vm) converts external session to Hive Cloud AND persists projects.node='vm' / default_nodes='["vm"]'.
    let (st2, v2) = call("POST", &format!("/api/tasks/{t_vm}/handoff-node"), Some(json!({"target": "vm"})));
    assert_eq!((st2, v2["ok"].as_bool(), v2["target"].as_str()), (200, Some(true), Some("hive")));
    let prow = hive.db.get("select node, default_nodes from projects where slug='demo-cloud'", &[]).unwrap();
    assert_eq!((prow["node"].as_str(), prow["default_nodes"].as_str()), (Some("vm"), Some("[\"vm\"]")));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn transferred_worker_with_legacy_external_mode_is_not_external_and_repairs_on_open() {
    assert!(!is_external_session_row(10, "worker", "external"));
    assert!(!is_external_session_row(10, "subagent", "external"));
    assert!(!is_external_session_row(10, "orchestrator", "external"));
    assert!(is_external_session_row(10, "external", "direct"));
    assert!(is_external_session_row(0, "", "external"));
    assert!(is_external_session_row(10, "", "external"));

    let (hive, state) = test_hive("transferred-not-ext", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Option<Value>| -> (u16, Value) {
        let b = body.map(|v| v.to_string().into_bytes()).unwrap_or_default();
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &b, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };

    // Simulate a transferred native Hive worker (role='worker') still carrying a historical mode='external' task row.
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','antigravity:demo-legacy-1','working',100,200)", &[]);
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo-app','Legacy external row','Legacy','[\"vm\"]','working',?,'external',100,200)", args!(aid));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));

    let (st_state, st_v) = call("GET", "/api/state", None);
    let (st_task, tk_v) = call("GET", &format!("/api/tasks/{tid}"), None);
    let (st_sess, ss_v) = call("GET", "/api/sessions", None);
    assert_eq!((st_state, st_task, st_sess), (200, 200, 200));
    let state_row = st_v["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
    let sess_row = ss_v.as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap();
    assert_eq!(state_row["session_is_external"].as_bool(), Some(false));
    assert_eq!(tk_v["task"]["session_is_external"].as_bool(), Some(false));
    assert_eq!(tk_v["task"]["can_transfer_to_hive"].as_bool(), Some(false));
    assert_eq!(tk_v["task"]["can_transfer_to_external"].as_bool(), Some(true));
    assert_eq!(sess_row["can_transfer_to_hive"].as_bool(), Some(false));

    // Re-calling transfer_to_hive on already-native session also normalizes stale mode='external' -> 'direct'.
    let (st_tx, tx_v) = call("POST", &format!("/api/sessions/{tid}/transfer"), Some(json!({"target": "hive"})));
    assert_eq!((st_tx, tx_v["already"].as_bool(), tx_v["can_transfer_to_hive"].as_bool()), (200, Some(true), Some(false)));
    assert_eq!(s(&hive.db.get("select mode from tasks where id=?", args!(tid)).unwrap()["mode"]), "direct");

    // Verify Db::open startup repair normalizes stale mode='external' on native agents.
    let db_file = state.join("repair.db");
    {
        let db1 = crate::db::Db::open(&db_file.to_string_lossy());
        let a1 = db1.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','demo-w','idle',1,1)", &[]);
        let a_ext = db1.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-1','idle',1,1)", &[]);
        db1.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-app','Native stale','q','done',?,'external',1,1)", args!(a1));
        db1.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-app','Real external','q','working',?,'external',1,1)", args!(a_ext));
    }
    let db2 = crate::db::Db::open(&db_file.to_string_lossy());
    assert_eq!(s(&db2.get("select mode from tasks where title='Native stale'", &[]).unwrap()["mode"]), "direct");
    assert_eq!(s(&db2.get("select mode from tasks where title='Real external'", &[]).unwrap()["mode"]), "external");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn batch_subagent_resume_respects_concurrency_cap_and_dismiss_drops_paused() {
    let (hive, state) = test_hive("batch-subagent-wake", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| -> (u16, Value) {
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &serde_json::to_vec(&body).unwrap(), "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
    let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'proj-a','Lead','Lead','[\"vm\"]','working',?,'direct',1,1)", args!(p_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));

    // Create 6 paused child subagents (`status='needs'`) with existing subagent agent rows.
    let mut sub_ids = Vec::new();
    for i in 0..6 {
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Sub',?,'direct','')", args!(json!({"parent_task_id": p_tid, "project": "proj-a"}).to_string()));
        let said = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'idle',1,1)", args!(format!("Sub {i}")));
        let stid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,needs_kind,why,need,agent_id,mode,at,updated) values(?,'proj-a',?,'Sub','[\"vm\"]','needs',1,'error','transient fail','Retry',?,'direct',1,1)", args!(rid, format!("Sub {i}"), said));
        hive.db.run("update agents set task_id=? where id=?", args!(stid, said));
        sub_ids.push(stid);
    }

    // Resume all 6 paused writer subagents: at most MAX_CONCURRENT_WRITERS (3) start immediately; remaining 3 queue cleanly!
    let (st_r, res_r) = call("POST", &format!("/api/tasks/{p_tid}/subagents/resume-paused"), json!({}));
    assert_eq!((st_r, res_r["ok"].as_bool(), res_r["count"].as_i64(), res_r["started"].as_i64(), res_r["queued"].as_i64()), (200, Some(true), Some(6), Some(3), Some(3)));
    let queued_cnt = sub_ids.iter().filter(|&&id| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]) == "queued").count();
    assert_eq!(queued_cnt, 3, "excess paused writer subagents must queue instead of bypassing writer cap");

    // A paused readonly subagent resumes immediately in the reader swimlane even while all 3 writer slots are active!
    let ro_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Read',?,'direct','')", args!(json!({"parent_task_id": p_tid, "project": "proj-a", "subagent_mode": "readonly"}).to_string()));
    let ro_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','ReadSub','idle',1,1)", &[]);
    let ro_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,needs_kind,why,need,agent_id,mode,at,updated) values(?,'proj-a','ReadSub','Read','[\"vm\"]','needs',1,'error','transient fail','Retry',?,'direct',1,1)", args!(ro_rid, ro_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(ro_tid, ro_aid));
    let (st_ro, res_ro) = call("POST", &format!("/api/tasks/{p_tid}/subagents/resume-paused"), json!({"ids": [ro_tid]}));
    assert_eq!((st_ro, res_ro["started"].as_i64(), res_ro["queued"].as_i64()), (200, Some(1), Some(0)));
    let _ = hive.pause_task(ro_tid);

    // Stop resumed stub runners cleanly (keep queued sub_ids[3..6] out of the drain path first),
    // then put sub_ids[0..3] back into `needs` and test selective + bulk dismiss-paused.
    for &id in &sub_ids[3..6] {
        hive.db.run("update tasks set status='done', updated=2 where id=?", args!(id));
    }
    for &id in &sub_ids[0..3] { let _ = hive.pause_task(id); }
    for &id in &sub_ids[0..3] {
        hive.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error' where id=?", args!(id));
    }
    let (st_d1, res_d1) = call("POST", &format!("/api/tasks/{p_tid}/subagents/dismiss-paused"), json!({"ids": [sub_ids[0]]}));
    assert_eq!((st_d1, res_d1["count"].as_i64(), res_d1["dismissed"].clone()), (200, Some(1), json!([sub_ids[0]])));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(sub_ids[0])).unwrap()["status"]), "dropped");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(sub_ids[1])).unwrap()["status"]), "needs");

    let (st_d2, res_d2) = call("POST", &format!("/api/tasks/{p_tid}/subagents/dismiss-paused"), json!({}));
    assert_eq!((st_d2, res_d2["count"].as_i64()), (200, Some(2)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(sub_ids[1])).unwrap()["status"]), "dropped");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(sub_ids[2])).unwrap()["status"]), "dropped");

    // Sibling shift-left boilerplate guard on external /api/tasks/:id/end closure.
    let ext_t = hive.add_task(0, &json!({"title":"Propose theme","quote":"Propose theme","mode":"external","agent":"antigravity:ext-recap","project":"proj-a"}));
    let proposal = "Proposed 3 obsidian theme variants:\n1. Obsidian Blue (Recommended)\n2. Graphite Slate\n3. Carbon Mono\nReply with your pick.";
    assert_eq!(call("POST", &format!("/api/tasks/{ext_t}/end"), json!({"done":false,"outcome":proposal,"why":"Need choice","need":"Pick variant","options":[{"label":"Obsidian Blue","recommended":true},{"label":"Graphite Slate"}]})).0, 200);
    let upd0 = hive.db.get("select updated from tasks where id=?", args!(ext_t)).unwrap()["updated"].as_i64().unwrap();
    hive.db.run("update tasks set reviewed_at=? where id=?", args!(upd0, ext_t));
    hive.message_task(ext_t, 0, "Go with Obsidian Blue", "owner").unwrap();
    assert_eq!(call("POST", &format!("/api/tasks/{ext_t}/end"), json!({"done":true,"outcome":"Proposed obsidian variants; owner chose Obsidian Blue and saved as a standing project rule."})).0, 200);
    let ext_row = hive.db.get("select status, outcome, reviewed_at, updated from tasks where id=?", args!(ext_t)).unwrap();
    let rev_cnt = hive.db.get("select count(*) as c from task_outcome_revisions where task_id=?", args!(ext_t)).unwrap()["c"].as_i64().unwrap();
    assert_eq!((s(&ext_row["status"]).as_str(), s(&ext_row["outcome"]).as_str(), rev_cnt), ("done", proposal, 0));
    assert!(ext_row["reviewed_at"].as_i64().unwrap() >= ext_row["updated"].as_i64().unwrap());
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn outcome_at_stays_stable_on_mark_read_and_progress_and_projects_expose_last_outcome_at() {
    let (hive, state) = test_hive("outcome-at-order", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Option<Value>| -> (u16, Value) {
        let b = body.map(|v| v.to_string().into_bytes()).unwrap_or_default();
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &b, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    hive.db.run("insert into projects(slug,title,summary,path,status,updated) values('proj-a','proj-a','','/tmp/proj-a','active',5000)", &[]);
    hive.db.run("insert into projects(slug,title,summary,path,status,updated) values('proj-b','proj-b','','/tmp/proj-b','active',1000)", &[]);
    let aid_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','A','idle',1000,1000)", &[]);
    let tid_a = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated,completed_at) values(0,'proj-a','Ship A','q','done',?,'direct','Delivered A',1000,2000,2000)", args!(aid_a));
    hive.db.run("update agents set task_id=? where id=?", args!(tid_a, aid_a));
    let oa0 = hive.db.get("select outcome_at from tasks where id=?", args!(tid_a)).unwrap()["outcome_at"].as_i64().unwrap();
    assert_eq!(oa0, 2000);

    // Mark-read (`reviewed_at`), `progress`, and `status='working'` MUST NOT change `outcome_at`.
    assert_eq!(call("POST", &format!("/api/tasks/{tid_a}/review"), Some(json!({"reviewed": true}))).0, 200);
    hive.db.run("update tasks set progress='heartbeat', updated=9000 where id=?", args!(tid_a));
    hive.db.run("update tasks set status='working', updated=9500 where id=?", args!(tid_a));
    assert_eq!(hive.db.get("select outcome_at from tasks where id=?", args!(tid_a)).unwrap()["outcome_at"].as_i64(), Some(2000));

    // Writing a genuinely new non-empty outcome DOES bump `outcome_at` to NEW.updated.
    hive.db.run("update tasks set outcome='Delivered A v2', status='done', updated=12000 where id=?", args!(tid_a));
    assert_eq!(hive.db.get("select outcome_at from tasks where id=?", args!(tid_a)).unwrap()["outcome_at"].as_i64(), Some(12000));

    // /api/state exposes outcome_at on tasks and last_outcome_at + created_at on every project.
    let (st, v) = call("GET", "/api/state", None);
    assert_eq!(st, 200);
    let ta = v["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid_a)).unwrap();
    assert_eq!(ta["outcome_at"].as_i64(), Some(12000));
    let projs = v["projects"].as_array().unwrap();
    let pa = projs.iter().find(|p| s(&p["slug"]) == "proj-a").unwrap();
    let pb = projs.iter().find(|p| s(&p["slug"]) == "proj-b").unwrap();
    assert_eq!((pa["last_outcome_at"].as_i64(), pa["created_at"].as_i64()), (Some(12000), Some(1000)));
    assert_eq!((pb["last_outcome_at"].as_i64(), pb["created_at"].as_i64()), (Some(0), Some(1000)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn transferred_external_session_preserves_founding_checklist_title_over_restart_notice_and_mark_all_read_bumps() {
    let (hive, state) = test_hive("transfer-founding-title", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Option<Value>| -> (u16, Value) {
        let b = body.map(|v| v.to_string().into_bytes()).unwrap_or_default();
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &b, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    let sid = "cc595000-1111-4222-8333-444455556666";
    let aid = hive.db.run(
        "insert into agents(task_id,kind,role,name,session_title,status,at,updated) values(0,'claude','external',?,'','idle',1000,9000)",
        args!(format!("antigravity:{sid}")),
    );
    let r1 = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1000,'mac',?,'Build Chinese Checkers','{}','external','')", args!(format!("antigravity:{sid}")));
    let t_founding = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,outcome,at,updated,completed_at) values(?,'','Build camera-tracked Chinese Checkers game recorder and replay UI','Build Chinese Checkers','[\"mac\"]','done',?,'checklist','Recorded board.',1000,1500,1500)",
        args!(r1, aid),
    );
    let _t_mid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,outcome,at,updated,completed_at) values(?,'','Improve marble occlusion tracking','Improve tracking','[\"mac\"]','done',?,'checklist','Improved.',2000,2500,2500)",
        args!(r1, aid),
    );
    let t_restart = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,outcome,at,updated,completed_at) values(?,'','Acknowledge server-restart notice and confirm session continuity','Acknowledge restart','[\"mac\"]','done',?,'external','Acknowledged.',9000,9500,9500)",
        args!(r1, aid),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(t_restart, aid));

    // Transfer the late Stop-hook task to Hive (which converts t_restart to mode='direct').
    let (st_tr, res_tr) = call("POST", &format!("/api/sessions/{t_restart}/transfer"), Some(json!({"target": "hive"})));
    assert_eq!((st_tr, res_tr["ok"].as_bool()), (200, Some(true)));
    let saved_st = s(&hive.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid)).unwrap()["st"]);
    assert!(saved_st.to_ascii_lowercase().contains("chinese checkers"), "transfer_to_hive must persist canonical founding title, got: {saved_st:?}");
    assert!(!saved_st.to_ascii_lowercase().contains("acknowledge"));

    // /api/state and /api/tasks/:id both report the founding Chinese Checkers title.
    let (st1, state1) = call("GET", "/api/state", None);
    assert_eq!(st1, 200);
    let row_after = state1["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_restart)).unwrap();
    assert!(s(&row_after["session_title"]).to_ascii_lowercase().contains("chinese checkers"), "got: {}", row_after["session_title"]);

    // Even if agents.session_title is empty (already-transferred legacy DB rows), batch_agent_session_titles and GET /api/tasks/:id still prefer earliest real checklist task over late direct restart notice!
    hive.db.run("update agents set session_title='' where id=?", args!(aid));
    hive.bump();
    let (st2, state2) = call("GET", "/api/state", None);
    assert_eq!(st2, 200);
    let row_legacy = state2["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_restart)).unwrap();
    assert!(s(&row_legacy["session_title"]).to_ascii_lowercase().contains("chinese checkers"), "batch_agent_session_titles must pick founding checklist task #{t_founding}, got: {}", row_legacy["session_title"]);
    let (st3, detail) = call("GET", &format!("/api/tasks/{t_restart}"), None);
    assert_eq!(st3, 200);
    assert!(s(&detail["task"]["session_title"]).to_ascii_lowercase().contains("chinese checkers"), "GET /api/tasks/:id must pick founding checklist task, got: {}", detail["task"]["session_title"]);

    // Verify mark_all_done_read bumps state_ver for instant unread sync.
    let ver_before = hive.state_ver();
    let (st_mr, mr) = call("POST", "/api/tasks/mark-all-read", Some(json!({"agent_id": aid})));
    assert_eq!((st_mr, mr["ok"].as_bool()), (200, Some(true)));
    assert!(mr["updated"].as_i64().unwrap_or(0) >= 1 && hive.state_ver() > ver_before, "mark_all_done_read must bump state_ver");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn video_head_range_outcome_csp_and_removed_legacy_routes() {
    let (hive, state) = test_hive("video-csp-clean", true);
    let token = new_token(&hive, "test");
    let auth = format!("Bearer {token}");
    let pass = file_key(&hash(&token));

    // /api/files/* supports HEAD + Range (206 & 416) with both file_pass and Bearer auth
    let saved = hive.save_file("clip.mp4", b"0123456789ABCDEF", "test");
    let fid = saved.file_name().unwrap().to_string_lossy().split('-').next().unwrap().to_string();

    let h_full = handle(&hive, req("HEAD", &format!("/api/files/{pass}/{fid}"), &[], &[], &[], "127.0.0.1"));
    assert_eq!((h_full.status, h_full.ctype.as_str(), h_full.body.len()), (200, "video/mp4", 0));
    assert!(h_full.headers.contains(&("Content-Length".into(), "16".into())));
    assert!(h_full.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

    let h_part = handle(&hive, req("HEAD", &format!("/api/files/{pass}/{fid}"), &[], &[("range", "bytes=4-7")], &[], "127.0.0.1"));
    assert_eq!((h_part.status, h_part.body.len()), (206, 0));
    assert!(h_part.headers.contains(&("Content-Length".into(), "4".into())));
    assert!(h_part.headers.contains(&("Content-Range".into(), "bytes 4-7/16".into())));

    let r416 = handle(&hive, req("GET", &format!("/api/files/{pass}/{fid}"), &[], &[("range", "bytes=99-100")], &[], "127.0.0.1"));
    assert_eq!(r416.status, 416);
    assert!(r416.headers.contains(&("Content-Range".into(), "bytes */16".into())));
    assert!(r416.headers.contains(&("Accept-Ranges".into(), "bytes".into())));

    let r_bad_range = handle(&hive, req("GET", &format!("/api/files/{pass}/{fid}"), &[], &[("range", "bytes=abc-def")], &[], "127.0.0.1"));
    assert_eq!(r_bad_range.status, 416);

    // HEAD with wrong file_pass is still rejected with 401
    assert_eq!(handle(&hive, req("HEAD", &format!("/api/files/badkey/{fid}"), &[], &[], &[], "127.0.0.1")).status, 401);

    // /api/files/:id?key=:token must serve 206 Partial Content directly (no 302 redirect breaking Range probes or stripping Authorization)
    let r_key_range = handle(&hive, req("GET", &format!("/api/files/{fid}"), &[("key", &token)], &[("range", "bytes=0-3")], &[], "127.0.0.1"));
    assert_eq!((r_key_range.status, r_key_range.body.as_slice()), (206, b"0123".as_slice()));
    assert!(r_key_range.headers.contains(&("Content-Range".into(), "bytes 0-3/16".into())));
    assert!(r_key_range.headers.contains(&("Accept-Ranges".into(), "bytes".into())));
    let r_key_auth_range = handle(&hive, req("GET", &format!("/api/files/{fid}"), &[("key", &token)], &[("authorization", &auth), ("range", "bytes=4-7")], &[], "127.0.0.1"));
    assert_eq!((r_key_auth_range.status, r_key_auth_range.body.as_slice()), (206, b"4567".as_slice()));

    // /api/tasks/:id/outcome/view is removed (404) even for legacy tasks with outcome_html
    let tid = hive.add_task(0, &json!({"title":"Video outcome"}));
    hive.db.run(
        "update tasks set outcome_html=? where id=?",
        args!(format!("<video controls src=\"/api/files/{fid}\"></video>"), tid),
    );
    let out_view = handle(
        &hive,
        req("GET", &format!("/api/tasks/{tid}/outcome/view"), &[], &[("authorization", &auth), ("host", "127.0.0.1:8790")], &[], "127.0.0.1"),
    );
    assert_eq!(out_view.status, 404);

    // Machine Browser render endpoint is removed (404)
    let mr = handle(&hive, req("POST", "/api/browser/machine-render", &[], &[("authorization", &auth)], br#"{"url":"https://example.com"}"#, "127.0.0.1"));
    assert!(matches!(mr.status, 404 | 405), "expected 404/405 for removed machine-render route, got {}", mr.status);

    // Live App URL wrapper is removed (400)
    let lv = handle(&hive, req("POST", &format!("/api/tasks/{tid}/view"), &[], &[("authorization", &auth)], br#"{"url":"http://127.0.0.1:8080"}"#, "127.0.0.1"));
    assert_eq!(lv.status, 400);

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn subagent_resume_succeeds_across_paused_errored_quota_stale_working_and_missing_agent_states() {
    let state = std::env::temp_dir().join(format!("hive-sub-resume-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        state.clone(),
        None,
        crate::hive::Engine::Antigravity { cmd: String::new(), env: vec![] },
        "dev".into(),
        String::new(),
    );
    hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-4-neon-high", "gemini-helium-low"]);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| -> (u16, Value) {
        let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &serde_json::to_vec(&body).unwrap(), "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };

    // 1. Usage-limited subagent (`needs`, `needs_is_error=1`, third-party quota exhausted):
    //    clicking Resume succeeds with 200, clears needs_is_error, and auto-switches off exhausted claude-opus-5-5 to gemini-4-neon!
    let a1 = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','subagent','Sub Quota','idle','claude-opus-5-5','high',1,1)", &[]);
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,needs_kind,why,need,provider,model,effort,agent_id,mode,at,updated) values(0,'hive','Sub Quota','q','[\"vm\"]','needs',1,'error','Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s.','Retry','antigravity','claude-opus-5-5','high',?,'direct',1,1)", args!(a1));
    hive.db.run("update agents set task_id=? where id=?", args!(t1, a1));
    let (st1, v1) = call("POST", &format!("/api/tasks/{t1}/resume"), json!({"retry": true}));
    assert_eq!((st1, v1["ok"].as_bool(), v1["switched"].as_bool(), v1["model"].as_str()), (200, Some(true), Some(true), Some("gemini-4-neon")));
    let r1 = hive.db.get("select status, needs_is_error, needs_kind, model from tasks where id=?", args!(t1)).unwrap();
    assert_eq!((s(&r1["status"]).as_str(), r1["needs_is_error"].as_i64(), s(&r1["needs_kind"]).as_str(), s(&r1["model"]).as_str()), ("working", Some(0), "", "gemini-4-neon"));

    // 2. Stale-working subagent (DB status='working', agent idle/dead, needs_is_error=1): Resume must succeed cleanly (no 409!).
    let a2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Sub Stale','idle',1,1)", &[]);
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,why,provider,model,effort,agent_id,mode,at,updated) values(0,'hive','Sub Stale','q','[\"vm\"]','working',1,'crash','antigravity','gemini-4-neon','high',?,'direct',1,1)", args!(a2));
    hive.db.run("update agents set task_id=? where id=?", args!(t2, a2));
    let (st2, v2) = call("POST", &format!("/api/tasks/{t2}/resume"), json!({"retry": true}));
    assert_eq!((st2, v2["ok"].as_bool()), (200, Some(true)));
    assert_eq!(hive.db.get("select needs_is_error from tasks where id=?", args!(t2)).unwrap()["needs_is_error"].as_i64(), Some(0));

    // 3. Subagent with orphaned/deleted agent_id row: Resume repairs agent_id and starts fresh cleanly (no 409 "no such agent"!).
    let t3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,needs_kind,why,provider,model,effort,agent_id,mode,at,updated) values(0,'hive','Sub Orphan','q','[\"vm\"]','needs',1,'error','stale','antigravity','gemini-helium','low',999999,'direct',1,1)", &[]);
    let (st3, v3) = call("POST", &format!("/api/tasks/{t3}/resume"), json!({"retry": true}));
    assert_eq!((st3, v3["ok"].as_bool()), (200, Some(true)));
    let r3 = hive.db.get("select status, needs_is_error, agent_id from tasks where id=?", args!(t3)).unwrap();
    assert_eq!((s(&r3["status"]).as_str(), r3["needs_is_error"].as_i64()), ("working", Some(0)));
    assert!(r3["agent_id"].as_i64().unwrap_or(0) > 0 && r3["agent_id"].as_i64() != Some(999999));

    // 4. Legacy /retry route returns 404; /resume with retry=true refuses to resurrect a done subagent.
    let a4 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Sub Done','done',1,1)", &[]);
    let t4 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,provider,model,effort,agent_id,mode,at,updated) values(0,'hive','Sub Done','q','[\"vm\"]','done','antigravity','gemini-helium','low',?,'direct',1,1)", args!(a4));
    hive.db.run("update agents set task_id=? where id=?", args!(t4, a4));
    assert_eq!(call("POST", &format!("/api/tasks/{t4}/retry"), json!({})).0, 404);
    let (st4, v4) = call("POST", &format!("/api/tasks/{t4}/resume"), json!({"retry": true}));
    assert_eq!(st4, 409);
    assert!(s(&v4["error"]).contains("already done and immutable"), "unexpected resume error: {v4}");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t4)).unwrap()["status"]), "done");

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn subagent_auto_recovers_on_usage_limit_failover_and_transient_backoff_without_owner_clicks() {
    let state = std::env::temp_dir().join(format!("hive-sub-autorecov-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        state.clone(),
        None,
        crate::hive::Engine::Antigravity { cmd: String::new(), env: vec![] },
        "dev".into(),
        String::new(),
    );
    hive.seed_agy_models(&["claude-opus-5-5-high", "gemini-4-neon-high", "gemini-helium-low"]);

    // Parent session
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Lead','working',1,1)", &[]);
    let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'hive','Lead','Lead','[\"vm\"]','working',?,'direct',1,1)", args!(p_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));

    // Case 1: Subagent hits Antigravity third-party quota on claude-opus-5-5 -> auto-fails over to gemini-4-neon and stays working!
    let r1 = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Sub 1',?,'direct','')", args!(json!({"parent_task_id": p_tid, "project": "hive"}).to_string()));
    let a1 = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','subagent','Sub 1','working','claude-opus-5-5','high',1,1)", &[]);
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,provider,model,effort,agent_id,mode,at,updated) values(?,'hive','Sub 1','Sub 1','[\"vm\"]','working','antigravity','claude-opus-5-5','high',?,'direct',1,1)", args!(r1, a1));
    hive.db.run("update agents set task_id=? where id=?", args!(t1, a1));

    hive.after_turn(a1, t1, "completed", Some("Third-party quota reached. Please switch to Gemini models. Resets in 143h10m51s."));
    let after1 = hive.db.get("select status, needs_is_error, provider, model, effort, progress from tasks where id=?", args!(t1)).unwrap();
    assert_eq!((s(&after1["status"]).as_str(), after1["needs_is_error"].as_i64(), s(&after1["provider"]).as_str(), s(&after1["model"]).as_str()), ("working", Some(0), "antigravity", "gemini-4-neon"));
    assert!(s(&after1["progress"]).contains("[failover]"), "progress={}", s(&after1["progress"]));

    // Case 2: Subagent hits transient 503 overloaded error (no failover needed) -> auto-queues with backoff (`resume_at > 0`, `needs_is_error=0`, NOT paused in `needs`!).
    let r2 = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Sub 2',?,'direct','')", args!(json!({"parent_task_id": p_tid, "project": "hive"}).to_string()));
    let a2 = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','subagent','Sub 2','working','gemini-helium','low',1,1)", &[]);
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,provider,model,effort,agent_id,mode,at,updated) values(?,'hive','Sub 2','Sub 2','[\"vm\"]','working','antigravity','gemini-helium','low',?,'direct',1,1)", args!(r2, a2));
    hive.db.run("update agents set task_id=? where id=?", args!(t2, a2));

    hive.after_turn(a2, t2, "completed", Some("HTTP 503 service temporarily unavailable"));
    let after2 = hive.db.get("select status, needs_is_error, resume_at, progress from tasks where id=?", args!(t2)).unwrap();
    assert_eq!((s(&after2["status"]).as_str(), after2["needs_is_error"].as_i64()), ("queued", Some(0)));
    assert!(after2["resume_at"].as_i64().unwrap_or(0) > 0 && s(&after2["progress"]).contains("Auto-retrying"));

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn db_open_preserves_and_repairs_owner_attribution_adds_indexes_and_prunes_ephemeral() {
    let dir = std::env::temp_dir().join(format!("hive-track3-db-open-{}", now()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("hive.db");
    let db_str = db_path.to_string_lossy().to_string();
    {
        let db = crate::db::Db::open(&db_str);
        assert!(db.get("select 1 from sqlite_master where type='index' and name='log_request_id'", &[]).is_some());
        assert!(db.get("select 1 from sqlite_master where type='index' and name='tasks_agent_id'", &[]).is_some());
        let ss = db.slow_sql_stats();
        assert_eq!((ss["count_15m"].as_u64(), ss["max_ms_15m"].as_u64(), ss["recent"].as_array().map(Vec::len)), (Some(0), Some(0), Some(0)));

        let r_owner = db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'mac','','Build dark mode toggle','{}','done','')", &[]);
        let r_worker = db.run("insert into requests(at,node,agent,text,context,status,reply) values(2,'worker:#5','','Worker escalation text','{}','done','')", &[]);
        let r_mon = db.run("insert into requests(at,node,agent,text,context,status,reply) values(3,'monitor:#5','','Monitor check text','{}','done','')", &[]);
        let t_owner = db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(?,'hive','Dark mode','Build dark mode toggle','working',1,1,1)", args!(r_owner));
        let t_quote = db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(?,'hive','Contrast','Follow up on contrast','working',1,2,2)", args!(r_owner));

        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(1,1,?,?,'owner','Build dark mode toggle')", args!(t_owner, r_owner));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(2,1,?,?,'orchestrator','Build dark mode toggle')", args!(t_owner, r_owner));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(3,1,?,?,'orchestrator','Follow up on contrast')", args!(t_quote, r_owner));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(4,1,?,?,'orchestrator','Internal orchestrator directive')", args!(t_owner, r_owner));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(5,1,?,?,'orchestrator','Worker escalation text')", args!(t_owner, r_worker));
        db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(6,1,?,?,'orchestrator','Monitor check text')", args!(t_owner, r_mon));
    }
    for _ in 0..2 {
        let db = crate::db::Db::open(&db_str);
        let whos: Vec<String> = db.all("select who from log order by id", &[]).into_iter().map(|r| s(&r["who"])).collect();
        assert_eq!(whos, vec!["owner", "owner", "owner", "orchestrator", "orchestrator", "orchestrator"]);
    }
    let db = crate::db::Db::open(&db_str);
    let (ts, big) = (now(), "z".repeat(20_000));
    let id_big_cmd = db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,0,'command',?)", args!(ts - 7 * 3_600_000, big));
    let id_ctx = db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,0,'context','old ctx')", args!(ts - 8 * 86_400_000));
    let id_jit = db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,0,'jit','old jit')", args!(ts - 8 * 86_400_000));
    let id_inf = db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,0,'influence','old inf')", args!(ts - 8 * 86_400_000));
    let id_keep = db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,0,'owner','keep forever')", args!(ts - 30 * 86_400_000));
    let (_, logs_del) = db.prune_ephemeral();
    assert_eq!(logs_del, 3);
    let pruned_cmd = s(&db.get("select text from log where id=?", args!(id_big_cmd)).unwrap()["text"]);
    assert!(pruned_cmd.len() < 4200 && pruned_cmd.ends_with("...[pruned]"));
    assert!(db.get("select 1 from log where id in (?,?,?)", args!(id_ctx, id_jit, id_inf)).is_none());
    assert!(db.get("select 1 from log where id=?", args!(id_keep)).is_some());
    drop(db);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn fetch_task_log_window_hides_orchestrator_returns_restored_owner_and_handles_all_modes() {
    let (hive, state) = test_hive("track3-log-window", true);
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'mac','','Initial request prompt','{}','direct','')", &[]);
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','W1','working',1,1)", &[]);
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','T1','Initial request prompt','working',?,'direct',1,1)", args!(rid, aid));
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','T2','Sibling','working',?,'checklist',2,2)", args!(rid, aid));
    hive.db.run("update agents set task_id=? where id=?", args!(t1, aid));

    let l_req = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(1,0,0,?,'owner via mac','Initial request prompt')", args!(rid));
    let l_orch = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(2,?,?,?,'orchestrator','Internal hidden planner steer')", args!(aid, t1, rid));
    let l_owner = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(3,?,?,?,'owner','Restored owner prompt')", args!(aid, t1, rid));
    for i in 0..8 { hive.log(aid, t1, 0, "tool-item", &format!("early tool #{i}")); }
    let l_sib = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(20,0,?,0,'owner','Sibling task owner note')", args!(t2));
    let l_agent = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(21,?,?,0,'agent','Latest agent reply')", args!(aid, t1));
    for i in 0..12 { hive.log(aid, t1, 0, "command", &format!("late cmd #{i}")); }

    let has = |rows: &[Value], id: i64| rows.iter().any(|r| r["id"].as_i64() == Some(id));
    let asc = |rows: &[Value]| rows.windows(2).all(|w| w[0]["id"].as_i64().unwrap() < w[1]["id"].as_i64().unwrap());

    // 1. Initial window (after=0)
    let (w0, _) = fetch_task_log_window(&hive, true, aid, t1, (0, 0, 0, false, 10));
    assert!(asc(&w0) && !has(&w0, l_orch) && has(&w0, l_req) && has(&w0, l_owner) && has(&w0, l_sib) && has(&w0, l_agent));

    // 2. Older pagination (before=l_agent)
    let (wb, _) = fetch_task_log_window(&hive, true, aid, t1, (0, l_agent, 0, false, 10));
    assert!(asc(&wb) && !has(&wb, l_orch) && has(&wb, l_owner) && has(&wb, l_sib) && wb.iter().all(|r| r["id"].as_i64().unwrap() < l_agent));

    // 3. Jump window (around=l_sib)
    let (wa, _) = fetch_task_log_window(&hive, true, aid, t1, (0, 0, l_sib, false, 60));
    assert!(asc(&wa) && !has(&wa, l_orch) && has(&wa, l_sib) && has(&wa, l_owner) && has(&wa, l_agent));

    // 4. Incremental poll (after=l_owner), both normal & overflowed tail
    let (wi, _) = fetch_task_log_window(&hive, true, aid, t1, (l_owner, 0, 0, false, 50));
    assert!(asc(&wi) && !has(&wi, l_orch) && has(&wi, l_sib) && has(&wi, l_agent) && wi.iter().all(|r| r["id"].as_i64().unwrap() > l_owner));
    let (wo, _) = fetch_task_log_window(&hive, true, aid, t1, (l_owner, 0, 0, false, 5));
    assert!(asc(&wo) && !has(&wo, l_orch) && has(&wo, l_sib) && has(&wo, l_agent));

    // 5. Single-task mode (is_sess=false) keeps request owner row and hides orchestrator & sibling-only rows
    let (ws, _) = fetch_task_log_window(&hive, false, aid, t1, (0, 0, 0, false, 50));
    assert!(asc(&ws) && !has(&ws, l_orch) && !has(&ws, l_sib) && has(&ws, l_req) && has(&ws, l_owner) && has(&ws, l_agent));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn node_hello_preserves_power_and_merges_vitals_via_json_patch() {
    let (hive, state) = test_hive("track3-node-hello-patch", true);
    let auth = format!("Bearer {}", new_token(&hive, "mac:Mac"));
    let hello = |body: Value| handle(&hive, req("POST", "/api/node/hello", &[], &[("authorization", &auth)], &serde_json::to_vec(&body).unwrap(), "127.0.0.1"));

    assert_eq!(hello(json!({"id":"mac-1","kind":"mac","name":"Mac","engine":"antigravity","platform":"darwin","tools":[],"locks":[]})).status, 200);
    hive.db.run("update nodes set meta=json_set(meta, '$.power', 'awake', '$.power_at', 1700000000) where id='mac-1'", &[]);

    assert_eq!(hello(json!({"id":"mac-1","kind":"mac","name":"Mac","tools":[],"vitals":{"cpu_pct":14.5,"mem_free_mb":8192}})).status, 200);
    let m1: Value = serde_json::from_str(&s(&hive.db.get("select meta from nodes where id='mac-1'", &[]).unwrap()["meta"])).unwrap();
    assert_eq!((m1["power"].as_str(), m1["power_at"].as_i64(), m1["engine"].as_str(), m1["platform"].as_str(), m1["vitals"]["cpu_pct"].as_f64()), (Some("awake"), Some(1700000000), Some("antigravity"), Some("darwin"), Some(14.5)));

    // Subsequent 60s keepalive without vitals/power must never wipe power, power_at, or vitals.
    assert_eq!(hello(json!({"id":"mac-1","kind":"mac","name":"Mac","tools":[]})).status, 200);
    let m2: Value = serde_json::from_str(&s(&hive.db.get("select meta from nodes where id='mac-1'", &[]).unwrap()["meta"])).unwrap();
    assert_eq!((m2["power"].as_str(), m2["power_at"].as_i64(), m2["vitals"]["mem_free_mb"].as_i64()), (Some("awake"), Some(1700000000), Some(8192)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn project_slug_canonicalization_cross_machine_rules_noisy_hydration_and_needs_error_guard() {
    let (hive, state) = test_hive("track3-proj-rules", true);

    assert!(!ops::is_named_project("/Users/you/acme") && !ops::is_named_project("C:\\Users\\you\\acme") && ops::is_named_project("acme"));
    assert_eq!(ops::resolve_project(&hive, "", "/Users/you/acme"), "acme");
    assert_eq!(ops::resolve_project(&hive, "/Users/you/acme", "/Users/you/acme"), "acme");
    ops::touch_project(&hive, "/Users/you/acme", &json!([]));
    assert!(hive.db.get("select 1 from projects where slug='/Users/you/acme'", &[]).is_none());

    ops::upsert_project_full(&hive, Actor::owner(), "acme-hub", "AcmeHub", "", None, (Some("/Users/you/acme"), None)).unwrap();
    assert_eq!(ops::resolve_project(&hive, "", "/Users/you/acme"), "acme-hub");

    // Cross-machine folder:<mac-path> rule matches VM clone path by inferred project slug.
    let r_match = ops::add_rule(&hive, "Preserve Han glyph metrics", "Preserve metrics", "folder:/Users/you/demo-font").unwrap();
    let r_other = ops::add_rule(&hive, "Other repo rule", "Other repo", "folder:/Users/you/other-font").unwrap();
    let vm_rules = ops::rules_for(&hive, &[], "", "", "/var/lib/hive/work/demo-font", "");
    assert!(vm_rules.iter().any(|r| r["id"].as_i64() == Some(r_match)));
    assert!(!vm_rules.iter().any(|r| r["id"].as_i64() == Some(r_other)));

    // hydrate_rule uses exposures (not just acks) so 20 exposures + 2 overrides + 0 acks is NOT noisy.
    assert_eq!(ops::hydrate_rule(json!({"id": 1, "text": "Use Svelte 5", "hits": 0, "exposures": 20, "acks": 0, "overrides": 2}))["noisy"], json!(false));
    assert_eq!(ops::hydrate_rule(json!({"id": 2, "text": "Actually noisy", "hits": 0, "exposures": 2, "acks": 0, "overrides": 2}))["noisy"], json!(true));

    // is_needs_error_row returns false for non-error/active/settled task statuses even if stale needs_is_error=1.
    for st in ["working", "open", "done", "dropped", "waiting_on"] {
        assert!(!ops::is_needs_error_row(&json!({"status": st, "needs_is_error": 1, "why": "stale"})));
    }
    assert!(ops::is_needs_error_row(&json!({"status": "needs", "needs_is_error": 1, "why": "real error"})));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn agy_subagents_in_dirs_deduplicates_symlinked_dirs_and_hides_orchestrator_in_subagent_history() {
    let dir = std::env::temp_dir().join(format!("hive-track3-sym-dedup-{}", now()));
    std::fs::remove_dir_all(&dir).ok();
    let real_brain = dir.join("real-brain");
    let ptx = real_brain.join("p-sym/.system_generated/logs/transcript.jsonl");
    let ctx = real_brain.join("c-sym/.system_generated/logs/transcript.jsonl");
    std::fs::create_dir_all(ptx.parent().unwrap()).unwrap();
    std::fs::create_dir_all(ctx.parent().unwrap()).unwrap();
    std::fs::write(&ptx, "{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{\"name\":\"invoke_subagent\",\"args\":{\"Role\":\"\\\"Perf Auditor\\\"\",\"Prompt\":\"\\\"Check symlink dedup\\\"\",\"Model\":\"\\\"flash\\\"\"}}]}\n{\"type\":\"GENERIC\",\"content\":\"Created At: now\\nCreated the following subagent:\\n{\\n  \\\"conversationId\\\": \\\"c-sym\\\"\\n}\"}\n").unwrap();
    std::fs::write(&ctx, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"Verified dedup.\"}\n").unwrap();

    let mut dirs = vec![real_brain.clone()];
    #[cfg(unix)]
    for i in 0..3 {
        let sym = dir.join(format!("agy-home-{i}-brain"));
        std::os::unix::fs::symlink(&real_brain, &sym).unwrap();
        dirs.insert(0, sym);
    }
    let found = state::agy_subagents_in_dirs(&dirs, "p-sym", "Mac", false);
    assert_eq!((found.len(), found[0].0["id"].as_str(), found[0].0["name"].as_str(), found[0].0["summary"].as_str(), found[0].0["device"].as_str()), (1, Some("c-sym"), Some("Perf Auditor"), Some("Verified dedup."), Some("Mac")));
    let cached = state::agy_subagents_in_dirs(&dirs, "p-sym", "VM", false);
    assert_eq!((cached.len(), cached[0].0["id"].as_str(), cached[0].0["device"].as_str()), (1, Some("c-sym"), Some("VM")));

    // subagent_history excludes who='orchestrator'.
    let (hive, state_dir) = test_hive("track3-sub-hist-orch", true);
    let parent = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'hive','Lead','Lead','working',10,1,1,'direct')", &[]);
    let sub_aid = hive.db.run("insert into agents(kind,name,role,status,task_id,at,updated) values('agy','Sub','subagent','working',0,1,1)", &[]);
    let child = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'hive','Child','Child prompt','working',?,2,2,'direct')", args!(sub_aid));
    hive.log(sub_aid, child, 0, "orchestrator", "Internal orchestrator steer");
    hive.log(sub_aid, child, 0, "agent", "Visible child reply");
    let res = subagent_history(&hive, parent, &format!("task-{child}"));
    assert_eq!(res.status, 200);
    let rows = serde_json::from_slice::<Value>(&res.body).unwrap()["log"].as_array().unwrap().clone();
    assert!(rows.iter().any(|r| r["text"] == "Visible child reply") && !rows.iter().any(|r| r["who"] == "orchestrator"));

    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn state_reports_honest_iphone_online_status_when_ws_disconnected() {
    let t0 = std::time::Instant::now();
    while hive_protocol::phone::connected() && t0.elapsed() < std::time::Duration::from_secs(2) { std::thread::sleep(std::time::Duration::from_millis(10)); }
    assert!(!hive_protocol::phone::connected());
    let (hive, state_dir) = test_hive("phone-online-honest", true);
    let (auth, ts) = (format!("Bearer {}", new_token(&hive, "test")), now());
    for (id, kind, name, seen) in [("phone-iphone", "phone", "iPhone", ts), ("mac-live", "mac", "MacBook", ts), ("mac-stale", "mac", "OldMac", ts - 180_000)] {
        hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values(?,?,?,'','[]',?,'dev','{}')", args!(id, kind, name, seen));
    }
    let r = handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(r.status, 200);
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    let online = |id: &str| v["nodes"].as_array().unwrap().iter().find(|n| n["id"] == id).unwrap()["online"].as_bool();
    assert_eq!((online("phone-iphone"), online("mac-live"), online("mac-stale")), (Some(false), Some(true), Some(false)));
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn state_dashboard_slims_payload_while_preserving_compat_fields_and_exact_done_counts() {
    let (hive, state_dir) = test_hive("state-slim-4534", true);
    let (auth, ts) = (format!("Bearer {}", new_token(&hive, "test")), now());
    let get = |p: &str, q: &[(&str, &str)]| -> Value { let r = handle(&hive, req("GET", p, q, &[("authorization", &auth)], &[], "127.0.0.1")); assert_eq!(r.status, 200); serde_json::from_slice(&r.body).unwrap() };
    let node_meta = json!({"engine":"antigravity","platform":"darwin","power":"awake","power_at":ts,"vitals":{"cpu_pct":22.5,"blob":"x".repeat(2000)}}).to_string();
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('mac-slim','mac','Owner Mac','','[]',?,'dev',?)", args!(ts, node_meta));
    let rid = ops::add_rule(&hive, "Keep dashboard state lean", &"long owner quote ".repeat(20), "folder:/tmp/demo").unwrap();
    hive.db.run("update rules set check_cmd='cargo test', when_json='{\"event\":\"pre_tool\"}', verifier_kind='shell', verifier_config=?, hits=7, fails=1, acks=3, exposures=9, overrides=1, last_hit=?, last_ack=? where id=?", args!("v".repeat(300), ts, ts, rid));
    let ms = json!({"status":"idle","last_run_at":ts,"last_summary":{"retired_rules":1,"changes":[{"kind":"rule","title":"r"}]},"history":[{"at":ts,"summary":{"retired_rules":1,"llm_error":"","changes":[{"kind":"playbook","title":"Verbose"}]}}]});
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('manager_status','','open','Consolidation Manager',?,?,?)", args!(ms.to_string(), ts, ts));
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('note','','open','Architecture note','{\"text\":\"Keep state clean\"}',?,?)", args!(ts, ts));
    hive.db.run("insert into projects(slug,title,path,status,updated) values('slim-proj','Slim Proj','/tmp/slim-proj','active',?)", args!(ts));
    let multi_usage = json!({"t1":{"input":1000,"total":1250,"blob":"a".repeat(800)},"t2":{"input":4000,"total":4750,"blob":"b".repeat(800)}}).to_string();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated,usage) values(0,'agy','worker','Lead','working',?,?,?)", args!(ts, ts, multi_usage));
    let long_title = format!("Working title {}", "detail ".repeat(50));
    let t_work = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'slim-proj',?,'','[\"vm\"]','working',?,'direct',?,?)", args!(long_title.clone(), aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_work, aid));
    hive.log(aid, t_work, 0, "context", &json!({"trigger":"on_prompt","note":"n".repeat(260),"rule_ids":[rid],"count":1,"raw_prompt":"p".repeat(800)}).to_string());
    let t_pin = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,depends_on_json,at,updated,completed_at,reviewed_at,pinned) values(0,'slim-proj','Pinned old','','[\"vm\"]','done',?,'checklist',?,?,?,?,?,1)", args!(aid, format!("[{t_work}]"), ts - 90_000, ts - 90_000, ts - 90_000, ts - 90_000));
    for i in 1..=25i64 { let u = ts - 50_000 + i * 100; hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated,completed_at,reviewed_at) values(0,'slim-proj',?,'','[\"vm\"]','done',?,'checklist',?,?,?,?)", args!(format!("Read {i}"), aid, u, u, u, u)); }
    let unread_ids: Vec<i64> = (1..=3i64).map(|i| { let u = ts - 2_000 + i * 100; hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated,completed_at,reviewed_at) values(0,'slim-proj',?,'','[\"vm\"]','done',?,'checklist',?,?,?,0)", args!(format!("Unread {i}"), aid, u, u, u)) }).collect();

    let dash = get("/api/state", &[("view", "dashboard")]);
    assert!(dash.get("notes").is_none() && dash["objects"].as_array().unwrap().iter().any(|o| o["kind"] == "note"));
    let node = dash["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "mac-slim").unwrap();
    assert_eq!((node["online"].as_bool(), node["engine"].as_str(), node["platform"].as_str(), node["power"].as_str(), node.get("meta").is_none(), node.get("vitals").is_none()), (Some(true), Some("antigravity"), Some("darwin"), Some("awake"), true, true));
    let ag = dash["agents"].as_array().unwrap().iter().find(|a| a["id"] == aid).unwrap();
    assert_eq!((ag["tokens"].as_i64(), ag.get("usage").is_none()), (Some(6000), true));
    let rule = dash["rules"].as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap();
    assert!(["quote", "verifier_kind", "verifier_config", "last_hit", "last_ack", "at", "archived_at", "superseded_by", "active", "code_refs"].iter().all(|k| rule.get(*k).is_none()));
    assert_eq!((rule["text"].as_str(), rule["check_cmd"].as_str(), rule["hits"].as_i64(), rule["acks"].as_i64(), rule["exposures"].as_i64(), rule["overrides"].as_i64(), rule["noisy"].as_bool()), (Some("Keep dashboard state lean"), Some("cargo test"), Some(7), Some(3), Some(9), Some(1), Some(false)));
    assert!(get("/api/state", &[("view", "dashboard"), ("include_refs", "1")])["rules"].as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap().get("code_refs").is_some());
    let tasks = dash["tasks"].as_array().unwrap();
    let done_rows: Vec<&Value> = tasks.iter().filter(|t| t["project"] == "slim-proj" && t["status"] == "done").collect();
    assert_eq!(done_rows.len(), 19, "15 read + 3 unread + 1 pinned");
    assert!(done_rows.iter().any(|t| t["id"] == t_pin) && unread_ids.iter().all(|u| done_rows.iter().any(|t| t["id"] == *u)));
    let proj = dash["projects"].as_array().unwrap().iter().find(|p| p["slug"] == "slim-proj").unwrap();
    assert_eq!((proj["done_count"].as_i64(), proj["unread_done_count"].as_i64()), (Some(29), Some(3)));
    let wrow = tasks.iter().find(|t| t["id"] == t_work).unwrap();
    assert!(s(&wrow["title"]).chars().count() <= 241 && s(&get(&format!("/api/tasks/{t_work}"), &[])["task"]["title"]) == long_title);
    assert_eq!((wrow["context_inject"]["trigger"].as_str(), wrow["context_inject"]["rule_ids"].clone(), wrow["context_inject"]["count"].as_i64(), wrow["context_inject"].get("raw_prompt").is_none()), (Some("on_prompt"), json!([rid]), Some(1), true));
    let pin_row = tasks.iter().find(|t| t["id"] == t_pin).unwrap();
    assert_eq!((&pin_row["depends_on_ids"], &pin_row["blocked_by"], pin_row.get("depends_on_json").is_none()), (&json!([t_work]), &json!([t_work]), true));
    assert!(s(&wrow["context_inject"]["note"]).chars().count() <= 161 && ["blocked_by", "depends_on_ids", "depends_on_titles", "dropped_prereq_titles", "depends_on_json"].iter().all(|k| wrow.get(*k).is_none()));
    let cm_d = dash["always_on_agents"].as_array().unwrap().iter().find(|a| a["id"] == "consolidation_manager").unwrap();
    assert!(["live_overruns", "friction_themes", "workflow_preferences", "adaptation_scorecard", "spare_quota_suggestions"].iter().all(|k| cm_d.get(*k).is_none()) && cm_d["history"][0].get("changes").is_none() && cm_d["history"][0].get("summary_text").is_some());
    let health = get("/api/knowledge/health", &[]);
    let cm_f = health["always_on_agents"].as_array().unwrap().iter().find(|a| a["id"] == "consolidation_manager").unwrap().clone();
    assert!(["live_overruns", "friction_themes", "workflow_preferences", "adaptation_scorecard"].iter().all(|k| cm_f.get(*k).is_some()) && health.get("spare_quota_suggestions").is_some() && cm_f["history"][0].get("changes").is_some());
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn state_cache_serves_hits_past_3s_precompressed_gzip_etag_304_and_invalidates_on_bump() {
    use std::io::Read;
    let (hive, state_dir) = test_hive("state-cache-test", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let tid = hive.add_task(0, &json!({"title":"Cache initial","project":"cache-proj","status":"open"}));
    for i in 0..12 { hive.add_task(0, &json!({"title":format!("Padding task {i} to ensure response exceeds gzip threshold"),"project":"cache-proj","status":"open"})); }
    let hdr = |r: &Res, k: &str| r.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
    let gunzip = |b: &[u8]| -> Value { let mut out = Vec::new(); flate2::read::GzDecoder::new(b).read_to_end(&mut out).unwrap(); serde_json::from_slice(&out).unwrap() };
    let title_of = |v: &Value| s(&v["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid).unwrap()["title"]);

    let r1 = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth), ("accept-encoding", "gzip")], &[], "127.0.0.1"));
    let etag1 = hdr(&r1, "ETag").unwrap();
    assert_eq!((r1.status, hdr(&r1, "Content-Encoding").as_deref(), hdr(&r1, "Vary").as_deref(), title_of(&gunzip(&r1.body)).as_str()), (200, Some("gzip"), Some("Accept-Encoding"), "Cache initial"));
    let r304 = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth), ("if-none-match", &etag1)], &[], "127.0.0.1"));
    assert_eq!((r304.status, r304.body.len(), hdr(&r304, "ETag").as_deref()), (304, 0, Some(etag1.as_str())));

    // Past 3s old cap (5s < 30s): same state_ver hits STATE_CACHE (both pre-compressed gzip and raw for cf-edge).
    hive.db.run("update tasks set title='Unbumped edit' where id=?", args!(tid));
    state::shift_state_cache_timestamp_for_test(&hive, 5_000);
    let r_hit = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth), ("accept-encoding", "gzip")], &[], "127.0.0.1"));
    assert_eq!((r_hit.status, hdr(&r_hit, "Content-Encoding").as_deref(), hdr(&r_hit, "ETag").as_deref(), title_of(&gunzip(&r_hit.body)).as_str()), (200, Some("gzip"), Some(etag1.as_str()), "Cache initial"));
    let r_edge = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth), ("accept-encoding", "gzip")], &[], "cf-edge"));
    assert_eq!((r_edge.status, hdr(&r_edge, "Content-Encoding"), title_of(&serde_json::from_slice(&r_edge.body).unwrap()).as_str()), (200, None, "Cache initial"));

    // hive.bump() invalidates ETag + cache immediately; 31s safety cap also expires cache without bump.
    hive.bump();
    let r_bump = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth), ("if-none-match", &etag1), ("accept-encoding", "gzip")], &[], "127.0.0.1"));
    assert_eq!((r_bump.status, hdr(&r_bump, "Content-Encoding").as_deref(), title_of(&gunzip(&r_bump.body)).as_str()), (200, Some("gzip"), "Unbumped edit"));
    assert_ne!(hdr(&r_bump, "ETag").unwrap(), etag1);
    hive.db.run("update tasks set title='After 30s cap' where id=?", args!(tid));
    state::shift_state_cache_timestamp_for_test(&hive, 31_000);
    let r_exp = handle(&hive, req("GET", "/api/state", &[("view", "dashboard")], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!((r_exp.status, title_of(&serde_json::from_slice(&r_exp.body).unwrap()).as_str()), (200, "After 30s cap"));
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn prompt_timeline_backfills_aliases_prevents_id_collisions_and_parses_agy_thinking_and_files() {
    let (hive, state_dir) = test_hive("timeline-4564", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |path: &str, q: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", path, q, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200, "GET {path} failed: {}", String::from_utf8_lossy(&r.body));
        serde_json::from_slice(&r.body).unwrap()
    };
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('demo-app','DemoApp','/Users/you/DemoApp','mac',?)", args!(ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,thread,model,effort,at,updated) values(0,'agy','worker','DemoLead','working','conv-da-1','gemini-4-neon','high',?,?)", args!(ts, ts));
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Ship DemoApp feed filter',?,'done')", args!(ts - 10_000, json!({"project":"DemoApp"}).to_string()));
    let ck_id = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'demoapp','Build feed filter','Ship DemoApp feed filter','working',?,'checklist',?,?)", args!(rid, aid, ts - 9_500, ts - 1_000));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','subagent','Feed Sub','working','gpt-6.2-sol','medium',?,?)", args!(ts - 8_000, ts));
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Implement filter',?,'direct')", args!(ts - 8_000, json!({"parent_task_id":ck_id,"target_tasks":[ck_id]}).to_string()));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,progress,at,updated) values(?,'demo-app','Feed Sub','Implement filter','working',?,'direct','Editing feed.ts',?,?)", args!(sub_req, sub_aid, ts - 8_000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'files',?)", args!(ts - 7_000, aid, ck_id, rid, json!({"path":"src/feed.ts","kind":"edit","added":18,"removed":4}).to_string()));
    let log_prompt_id = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Also add unit tests for filter')", args!(ts - 2_000, aid, ck_id));
    let brain_logs = state_dir.join(".gemini/antigravity-cli/brain/conv-da-1/.system_generated/logs");
    std::fs::create_dir_all(&brain_logs).unwrap();
    std::fs::write(brain_logs.join("transcript_full.jsonl"), format!("{}\n{}\n",
        json!({"type":"USER_INPUT","at":ts - 9_900,"content":"<USER_REQUEST>Ship DemoApp feed filter</USER_REQUEST>"}),
        json!({"type":"PLANNER_RESPONSE","at":ts - 6_900,"thinking":"Checking filter edge cases before editing src/feed.ts"})
    )).unwrap();

    // Alias-tolerant project timeline returns both req & log prompts with typed IDs and 1:1 subagent link.
    let tl = get("/api/projects/demo-app/timeline", &[]);
    let prompts = tl["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 2, "got prompts: {prompts:?}");
    assert_eq!(s(&prompts[0]["id"]), format!("req:{rid}"));
    assert_eq!(s(&prompts[1]["id"]), format!("log:{log_prompt_id}"));
    assert_eq!(prompts[0]["tasks"][0]["id"].as_i64(), Some(ck_id));
    assert_eq!(s(&prompts[0]["tasks"][0]["active_subagent_id"]), sub_tid.to_string());
    assert!(prompts[0]["trace_summary"]["thinking_duration_ms"].as_i64().unwrap_or(0) >= 3_000);

    // Per-prompt trace resolves cleanly by typed ID with zero query params, unpacking `files` + Antigravity thinking + subagent model.
    let tr = get(&format!("/api/prompts/req:{rid}/trace"), &[]);
    assert_eq!(s(&tr["prompt_id"]), format!("req:{rid}"));
    assert!(tr["thinking"].as_array().unwrap().iter().any(|t| s(&t["text"]).contains("Checking filter edge cases") && t["duration_ms"].as_i64().unwrap_or(0) >= 3_000));
    assert!(tr["steps"].as_array().unwrap().iter().any(|st| s(&st["who"]) == "files" && s(&st["path"]) == "src/feed.ts" && st["added"].as_i64() == Some(18)));
    assert!(tr["subagents"].as_array().unwrap().iter().any(|su| su["task_id"].as_i64() == Some(sub_tid) && s(&su["model"]) == "gpt-6.2-sol"));

    // Historical fallback: project with only a root task (zero requests/owner logs) is NEVER empty.
    hive.db.run("insert into projects(slug,title,path,node,updated) values('legacy-hive','Hive','/opt/hive','vm',?)", args!(ts));
    let legacy_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,at,updated) values(0,'/opt/hive','Shipped v1','Imported session','done','Shipped',?,?)", args!(ts - 5_000, ts - 4_000));
    let leg_tl = get("/api/projects/legacy-hive/timeline", &[]);
    assert_eq!(leg_tl["prompts"].as_array().unwrap().len(), 1);
    assert_eq!(s(&leg_tl["prompts"][0]["id"]), format!("task:{legacy_t}"));
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn prompt_timeline_surfaces_lead_replies_followup_links_images_real_senders_and_coalesces_steps() {
    let (hive, state_dir) = test_hive("timeline-polish-4610", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |path: &str, q: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", path, q, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200, "GET {path} failed: {}", String::from_utf8_lossy(&r.body));
        serde_json::from_slice(&r.body).unwrap()
    };
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('lead-tl','Lead Timeline','/Users/you/LeadTL','mac',?)", args!(ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','LeadTL','working','gemini-4-neon','high',?,?)", args!(ts, ts));

    // (a) Long-lived Lead session: req1 is copied onto later add_tasks checklist tasks + stale logs.
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Set up initial API',?,'done')", args!(ts - 30_000, json!({"project":"lead-tl"}).to_string()));
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,agent_id,mode,at,updated) values(?,'lead-tl','Initial API setup','Set up initial API','done','Ready',?,'checklist',?,?)", args!(req1, aid, ts - 28_000, ts - 25_000));
    let req2 = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Add timeline filters and polish',?,'done')", args!(ts - 10_000, json!({"project":"lead-tl"}).to_string()));
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'lead-tl','Add timeline filters','Implement filters','working',?,'checklist',?,?)", args!(req1, aid, ts - 8_000, ts - 7_000));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'agent','Filters and polish are live.')", args!(ts - 7_000, aid, t2, req1));

    // (b) Follow-up link + (c) Image attachment + raw-vs-stripped dedupe.
    let req3 = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','',?,?,'done')", args!(ts - 5_000, "> Follow up on “Add timeline filters”\nPlease add edge-case coverage", json!({"project":"lead-tl"}).to_string()));
    let req4 = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','',?,?,'done')", args!(ts - 3_000, "Check header alignment\nAttachment: /var/lib/hive/files/123-shot.png\n[Image 1: shot.png]", json!({"project":"lead-tl"}).to_string()));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Check header alignment')", args!(ts - 2_900, aid, t2));

    // (d) Real subagent sender name stripped of #N, plus chatter and orchestrator suppression.
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'handoff','[handoff] Subagent #999 (Specific Worker): Done')", args!(ts - 2_000, aid, t2));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'handoff','[handoff] Dropped prerequisite #12 was automatically cleared from #34 — reconcile autonomously')", args!(ts - 1_500, aid, t2));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'orchestrator','Internal orchestrator routing note')", args!(ts - 1_400, aid, t2, req2));

    // (e) Bookkeeping step suppression + running->done coalescing (by call_id with stale req1, and by label within 15s).
    for (dt, rid, who, text) in [
        (7_800, req1, "tool-item", json!({"tool":"mcp__hive_hive__add_tasks","label":"mcp__hive_hive__add_tasks","status":"done"}).to_string()),
        (7_700, req2, "tool", format!("Created task: #{t2} Add timeline filters")),
        (7_600, req2, "tool-item", json!({"tool":"hive:start_tasks","label":"start_tasks","status":"done"}).to_string()),
        (7_550, req2, "tool-item", json!({"tool":"mcp__hive__report_progress","label":"report_progress","status":"done"}).to_string()),
        (7_520, req2, "tool", "Progress working — updating filters".to_string()),
        (7_500, req1, "tool-item", json!({"call_id":"call_p2","tool":"edit","label":"Edit timeline.rs","status":"running"}).to_string()),
        (7_200, req1, "tool-item", json!({"call_id":"call_p2","tool":"edit","label":"Edit timeline.rs","status":"done","output":"updated"}).to_string()),
        (7_000, req2, "tool-item", json!({"tool":"bash","label":"cargo test timeline","status":"running"}).to_string()),
        (6_500, req2, "tool-item", json!({"tool":"bash","label":"cargo test timeline","status":"done","output":"pass"}).to_string()),
        (6_400, req2, "orchestrator", "Orchestrator trace noise".to_string()),
    ] {
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,?,?)", args!(ts - dt, aid, t2, rid, who, text));
    }

    let tl = get("/api/projects/lead-tl/timeline", &[]);
    let prompts = tl["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 5, "expected 5 prompts (req1..req4 + handoff), got: {prompts:?}");
    let by_id = |id: String| prompts.iter().find(|p| s(&p["id"]) == id).unwrap().clone();
    let (p1, p2, p3, p4, p5) = (by_id(format!("req:{req1}")), by_id(format!("req:{req2}")), by_id(format!("req:{req3}")), by_id(format!("req:{req4}")), prompts[4].clone());

    assert_eq!(p1["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![t1]);
    assert!(p1["replies"].as_array().unwrap().is_empty());
    assert_eq!(p2["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![t2]);
    assert!(p2["replies"].as_array().unwrap().is_empty(), "Prompt Timeline must omit Lead prose replies");

    assert_eq!((p3["followup_task_id"].as_i64(), s(&p3["followup_task_title"]).as_str(), s(&p3["text"]).as_str()), (Some(t2), "Add timeline filters", "Please add edge-case coverage"));
    assert_eq!(s(&p4["text"]), "Check header alignment");
    assert_eq!((p4["attachments"].as_array().unwrap().len(), s(&p4["attachments"][0]["url"]).as_str(), p4["attachments"][0]["is_image"].as_bool()), (1, "/api/files/123-shot.png", Some(true)));
    assert_eq!((s(&p5["who"]).as_str(), s(&p5["sender_name"]).as_str(), s(&p5["text"]).as_str()), ("handoff", "Specific Worker", "Done"));

    let tr1 = get(&format!("/api/prompts/req:{req1}/trace"), &[]);
    assert!(tr1["steps"].as_array().unwrap().is_empty(), "stale req1 steps must not leak onto Prompt 1: {tr1:?}");
    let tr2 = get(&format!("/api/prompts/req:{req2}/trace"), &[]);
    let steps = tr2["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2, "expected 2 coalesced steps, got: {steps:?}");
    assert_eq!((s(&steps[0]["label"]).as_str(), s(&steps[0]["status"]).as_str(), s(&steps[0]["output"]).as_str()), ("Edit timeline.rs", "done", "updated"));
    assert_eq!((steps[1]["label"].as_str(), steps[1]["status"].as_str(), steps[1]["output"].as_str()), (Some("cargo test timeline"), Some("done"), Some("pass")));
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn edit_diffs_file_preview_diff_and_dropped_prereq_suppression() {
    let (hive, state_dir) = test_hive("edit-diff-4687", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |path: &str, q: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", path, q, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200, "GET {path}: {}", String::from_utf8_lossy(&r.body)); serde_json::from_slice(&r.body).unwrap()
    };
    let repo_dir = state_dir.join("repo"); std::fs::create_dir_all(repo_dir.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").args(a).current_dir(&repo_dir).status().unwrap().success());
    git(&["init", "-q"]); git(&["config", "user.email", "t@example.com"]); git(&["config", "user.name", "Test"]);
    let app_rs = repo_dir.join("src/app.rs"); std::fs::write(&app_rs, "fn main() {\n    println!(\"v1\");\n}\n").unwrap();
    git(&["add", "src/app.rs"]); git(&["commit", "-qm", "init"]);
    std::fs::write(&app_rs, "fn main() {\n    println!(\"v2\");\n    println!(\"extra\");\n}\n").unwrap();
    let mut sp = crate::hive::runner::StreamParser::default();
    let evs = sp.parse(&json!({"event":"step_update","step_update":{"step_id":"s-e1","step_type":"TOOL","state":"DONE","tool_info":{"name":"replace_file_content","parameters":{"TargetFile":"src/lib.rs","TargetContent":"let a = 1;","ReplacementContent":"let a = 2;\nlet b = 3;"},"output":"ok"}}}));
    let fj: Value = evs.iter().find_map(|e| match e { crate::hive::runner::Ev::Log("files", raw) => serde_json::from_str(raw).ok(), _ => None }).unwrap();
    assert_eq!((s(&fj["file_path"]).as_str(), fj["added"].as_i64(), fj["removed"].as_i64()), ("src/lib.rs", Some(2), Some(1)));
    assert!(s(&fj["diff"]).contains("-let a = 1;") && s(&fj["diff"]).contains("+let b = 3;"));
    let nb_evs = sp.parse(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"nb-1","name":"NotebookEdit","input":{"notebook_path":"nb.ipynb","old_string":"x = 1","new_source":"x = 2"}}]}}));
    let nbj: Value = nb_evs.iter().find_map(|e| match e { crate::hive::runner::Ev::Log("files", raw) => serde_json::from_str(raw).ok(), _ => None }).unwrap();
    assert_eq!((s(&nbj["file_path"]).as_str(), nbj["added"].as_i64(), nbj["removed"].as_i64()), ("nb.ipynb", Some(1), Some(1)));
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('diff-proj','DiffProj',?,'mac',?)", args!(repo_dir.to_string_lossy().to_string(), ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','DiffLead','working',?,?)", args!(ts, ts));
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Edit app.rs',?,'done')", args!(ts - 5_000, json!({"project":"diff-proj","folder":repo_dir.to_string_lossy()}).to_string()));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'diff-proj','Edit app.rs','Edit app.rs','working',?,'checklist',?,?)", args!(rid, aid, ts - 4_000, ts));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'files','Updated src/app.rs'),(?,?,?,?,'tool-item',?)", args!(ts - 3_000, aid, tid, rid, ts - 2_000, aid, tid, rid, json!({"call_id":"c-ed","tool":"edit_file","status":"completed","arguments":{"Path":"src/other.rs","Target":"old_line","Replacement":"new_line_1\nnew_line_2"}}).to_string()));
    let tr = get(&format!("/api/prompts/req:{rid}/trace"), &[]); let tr_steps = tr["steps"].as_array().unwrap();
    let app_step = tr_steps.iter().find(|st| s(&st["file_path"]) == "src/app.rs").unwrap();
    let other_step = tr_steps.iter().find(|st| s(&st["file_path"]) == "src/other.rs").unwrap();
    assert_eq!((app_step["added"].as_i64(), app_step["removed"].as_i64(), other_step["added"].as_i64(), other_step["removed"].as_i64()), (Some(2), Some(1), Some(2), Some(1)));
    assert!(s(&app_step["diff"]).contains("+    println!(\"v2\");") && s(&other_step["diff"]).contains("-old_line") && s(&other_step["diff"]).contains("+new_line_2"));
    assert!(get(&format!("/api/tasks/{tid}/outcome"), &[])["steps"].as_array().unwrap().iter().any(|st| s(&st["file_path"]) == "src/app.rs" && st["added"].as_i64() == Some(2) && s(&st["diff"]).contains("+    println!(\"extra\");")));
    let fp_res = get("/api/file-preview", &[("path", &app_rs.to_string_lossy()), ("diff", "1")]);
    assert_eq!((fp_res["added"].as_i64(), fp_res["removed"].as_i64()), (Some(2), Some(1)));
    assert!(s(&fp_res["diff"]).contains("-    println!(\"v1\");") && s(&fp_res["file_content"]).contains("println!(\"extra\")"));
    git(&["add", "src/app.rs"]); git(&["commit", "-qm", "update app"]);
    let fp_com = get("/api/file-preview", &[("path", "src/app.rs"), ("project", "diff-proj"), ("diff", "1")]);
    assert_eq!((fp_com["added"].as_i64(), fp_com["removed"].as_i64(), s(&fp_com["file_content"]) == s(&fp_com["content"])), (Some(2), Some(1), true));
    assert!(s(&fp_com["diff"]).contains("+    println!(\"v2\");"));
    let drop_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(0,'diff-proj','Execute Deep Pass','q','[\"vm\"]','normal','dropped','direct',?,?)", args!(ts, ts));
    for i in 0..6 { hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'diff-proj',?,'q','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(rid, format!("Dependent {i}"), aid, drop_dep, ts, ts)); }
    hive.tick();
    assert_eq!((hive.db.all("select id from log where who='handoff' and agent_id=?", args!(aid)).len(), hive.db.all("select id from messages where kind='handoff' and to_agent=?", args!(aid)).len()), (0, 0));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'handoff','Dropped prerequisite (Execute Deep Pass) was automatically cleared from \"Task\" (#99) — reconcile autonomously'),(?,?,?,0,'owner','[from Lead]: Dropped prerequisite #12 was automatically cleared'),(?,?,?,0,'scheduler','Cleared dropped prerequisite(s) from #1 — reconcile autonomously')", args!(ts + 10, aid, tid, ts + 20, aid, tid, ts + 30, aid, tid));
    assert!(get("/api/projects/diff-proj/timeline", &[])["prompts"].as_array().unwrap().iter().all(|p| s(&p["who"]) == "owner" && !s(&p["text"]).to_ascii_lowercase().contains("dropped prerequisite")));
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn historical_prompt_backfill_messages_unwrapping_dedup_noise_and_pagination() {
    let (hive, state_dir) = test_hive("timeline-backfill-test", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |path: &str, q: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", path, q, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200, "GET {path} failed: {}", String::from_utf8_lossy(&r.body));
        serde_json::from_slice(&r.body).unwrap()
    };
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('alpha-app','AlphaApp','/Users/you/alpha-app','mac',?),('pnp','pnp','/Users/you/pnp','mac',?)", args!(ts, ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','AlphaLead','working','gemini-4-neon','high',?,?)", args!(ts, ts));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','subagent','Landing Sub','done','gpt-6.2-sol','high',?,?)", args!(ts, ts));

    // (1) Legacy 10-digit Unix-second timestamp + subfolder path attribution + <pasted_content> unwrapping.
    let sec_ts = (ts - 120_000) / 1000;
    let r_pasted = hive.db.run(
        "insert into requests(at,node,agent,text,context,status) values(?,'mac','',?,?,'planned')",
        args!(sec_ts, "<pasted_content id=\"c9e5\">\nFix course specialization badges\n</pasted_content>", json!({"folder":"/Users/you/alpha-app/backend_rs"}).to_string()),
    );
    let t1 = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,outcome,agent_id,mode,at,updated) values(?,'/Users/you/alpha-app','Fix course specialization badges','Fix course specialization badges','done','Fixed',?,'checklist',?,?)",
        args!(r_pasted, aid, sec_ts, ts - 100_000),
    );
    // (2) Claude Desktop `<!-- reply 1 -->` quoted reply unwrapping + empty-context request linked via agent name.
    let r_reply = hive.db.run(
        "insert into requests(at,node,agent,text,context,status) values(?,'mac','AlphaLead',?,'{}','planned')",
        args!(ts - 80_000, "<!-- reply 1 -->\n> Previous assistant response\n> Second quoted line\n\nKeep the single-column layout"),
    );
    let t2 = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,outcome,agent_id,mode,at,updated) values(?,'alpha-app','Keep single-column layout','Keep the single-column layout','done','Kept',?,'checklist',?,?)",
        args!(r_reply, aid, ts - 79_000, ts - 75_000),
    );
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'agent','Single-column layout preserved.')", args!(ts - 74_000, aid, t2, r_reply));

    // (3) Historical prompt ONLY in `messages` (`queued_owner`) + echoed duplicate in `log` for `r_reply`.
    let m_only = hive.db.run(
        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,text) values(?,0,0,?,?,'queued_owner','Put no reviews yet into reviews (0)')",
        args!(ts - 50_000, aid, t2),
    );
    // Echo of r_reply in messages + log must dedup to one prompt keeping the earliest timestamp.
    hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,text) values(?,0,0,?,?,'owner_steer','Keep the single-column layout')", args!(ts - 79_500, aid, t2));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Keep the single-column layout')", args!(ts - 79_200, aid, t2));

    // (4) Noise & boilerplate that MUST be filtered out: system tags, approvals, subagent dispatch, subagent lifecycle spam.
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','You own Task #999: Build landing',?,'direct')", args!(ts - 60_000, json!({"project":"alpha-app","backing_task_id":t2,"parent_task_id":t2}).to_string()));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,outcome,agent_id,mode,at,updated) values(?,'alpha-app','Landing Sub','You own Task #999','done','Shipped',?,'direct',?,?)", args!(sub_req, sub_aid, ts - 60_000, ts - 55_000));
    assert!(sub_tid > 0);
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','You own Task #999: Build landing')", args!(ts - 59_900, sub_aid, sub_tid));
    for noisy in [
        "<cross-session-message from=\"local_1\">Internal sync</cross-session-message>",
        "<system-reminder>Linked sessions now</system-reminder>",
        "<task-notification><task-id>abc</task-id></task-notification>",
        "Hook check from the Mac: nothing to do, just reply ok.",
        "Owner APPROVED approval apr-12345 (publish): Deploy",
    ] {
        hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','',?,?,'planned')", args!(ts - 40_000, noisy, json!({"project":"alpha-app"}).to_string()));
    }
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'handoff','Subagent #81 (Redesign Landing) finished: Live on staging'),(?,?,?,0,'handoff','Subagent #82 (Fix Layout) paused (harness) — Paused because a final verification check did not pass')", args!(ts - 30_000, aid, t2, ts - 20_000, aid, t2));

    // (5) Dropped-only project (`pnp`): must still show its historical owner request instead of empty "No prompts".
    let r_pnp = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','','Solve P vs NP',?,'direct')", args!(ts - 90_000, json!({"project":"pnp","folder":"/Users/you/pnp"}).to_string()));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(?,'pnp','Solve P vs NP','Solve P vs NP','dropped',?,?)", args!(r_pnp, ts - 89_000, ts - 88_000));

    // Run idempotent backfill twice: first fixes timestamps + backfills requests.project, second is a 0-row no-op.
    let bf1 = crate::db::Db::backfill_historical_prompt_provenance(&hive.db);
    assert!(bf1["ts_fixed"].as_u64().unwrap_or(0) >= 2, "expected 10-digit seconds normalized: {bf1}");
    assert!(bf1["requests_backfilled"].as_u64().unwrap_or(0) >= 3, "expected requests.project backfilled: {bf1}");
    let bf2 = crate::db::Db::backfill_historical_prompt_provenance(&hive.db);
    assert_eq!((bf2["ts_fixed"].as_u64(), bf2["requests_backfilled"].as_u64()), (Some(0), Some(0)), "backfill must be idempotent: {bf2}");

    // Verify AlphaApp timeline: exactly 3 clean historical owner prompts in chronological order, zero noise/dups.
    let tl_all = get("/api/projects/alpha-app/timeline", &[("limit", "10")]);
    let ps = tl_all["prompts"].as_array().unwrap();
    assert_eq!(tl_all["total_prompts"].as_u64(), Some(3), "expected 3 clean prompts, got: {ps:?}");
    assert_eq!(ps.len(), 3);
    assert_eq!(s(&ps[0]["text"]), "Fix course specialization badges");
    assert!(ps[0]["at"].as_i64().unwrap_or(0) >= 100_000_000_000, "timestamp must be normalized to ms");
    assert_eq!(ps[0]["tasks"][0]["id"].as_i64(), Some(t1));
    assert_eq!(s(&ps[1]["text"]), "Keep the single-column layout");
    assert_eq!(ps[1]["at"].as_i64(), Some(ts - 80_000), "dedup must preserve earliest original timestamp");
    assert!(ps[1]["replies"].as_array().unwrap().is_empty(), "Prompt Timeline must omit Lead prose replies");
    assert_eq!(s(&ps[2]["id"]), format!("msg:{m_only}"));
    assert_eq!(s(&ps[2]["text"]), "Put no reviews yet into reviews (0)");

    // Verify pagination (`limit=2` + `before_at=next_before_at`) walks cleanly to older prompts.
    let page1 = get("/api/projects/alpha-app/timeline", &[("limit", "2")]);
    assert_eq!((page1["has_more"].as_bool(), page1["prompts"].as_array().unwrap().len()), (Some(true), 2));
    let before = page1["next_before_at"].as_i64().unwrap();
    let page2 = get("/api/projects/alpha-app/timeline", &[("limit", "2"), ("before_at", &before.to_string())]);
    assert_eq!((page2["has_more"].as_bool(), page2["prompts"].as_array().unwrap().len(), s(&page2["prompts"][0]["text"]).as_str()), (Some(false), 1, "Fix course specialization badges"));

    // Verify message-backed prompt trace resolves cleanly by `msg:<id>`.
    let mtr = get(&format!("/api/prompts/msg:{m_only}/trace"), &[]);
    assert_eq!(s(&mtr["prompt_id"]), format!("msg:{m_only}"));

    // Verify dropped-only project `pnp` is NOT falsely empty.
    let pnp_tl = get("/api/projects/pnp/timeline", &[]);
    assert_eq!(pnp_tl["prompts"].as_array().unwrap().len(), 1);
    assert_eq!(s(&pnp_tl["prompts"][0]["text"]), "Solve P vs NP");

    // Verify cross-project agent isolation: another project's Lead agent that created 1 task in `pnp`
    // must NEVER leak its unrelated `alpha-app` prompts into `pnp`.
    let r_cross = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','AlphaLead','Cross-project pnp task ask',?,'done','pnp')", args!(ts - 45_000, json!({"project":"pnp"}).to_string()));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'pnp','Cross-project pnp task','Cross-project pnp task ask','open',?,'checklist',?,?)", args!(r_cross, aid, ts - 44_000, ts - 43_000));
    hive.bump();
    let pnp_iso = get("/api/projects/pnp/timeline", &[]);
    let pnp_texts: Vec<String> = pnp_iso["prompts"].as_array().unwrap().iter().map(|p| s(&p["text"])).collect();
    assert!(pnp_texts.iter().any(|t| t == "Solve P vs NP") && pnp_texts.iter().any(|t| t == "Cross-project pnp task ask"));
    assert!(pnp_texts.iter().all(|t| !t.contains("single-column layout") && !t.contains("reviews (0)")), "other project's lead logs must not leak into pnp: {pnp_texts:?}");

    // (6) Legacy pre-migration DB upgrade regression: an existing DB whose `requests` table lacks `project`
    // MUST open cleanly via Db::open without panicking on SCHEMA index creation, add `project`, create
    // `requests_project_at`, and backfill historical rows.
    let legacy_path = state_dir.join("legacy-pre-project.db");
    {
        let raw = rusqlite::Connection::open(&legacy_path).unwrap();
        raw.execute_batch(
            "create table requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text);
             create table projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', status text default 'active', updated integer default 0, path text default '', node text default '');
             insert into projects(slug,title,path,updated) values('alpha-app','AlphaApp','/Users/you/alpha-app',1798000000000);
             insert into requests(id,at,node,agent,text,context,status,reply) values(40,1795286527,'mac','','Legacy prompt before project col','{\"folder\":\"/Users/you/alpha-app\"}','planned','');",
        ).unwrap();
    }
    let upgraded = crate::db::Db::open(&legacy_path.to_string_lossy());
    let row = upgraded.get("select at, project from requests where id=40", &[]).unwrap();
    assert_eq!(s(&row["project"]), "alpha-app", "legacy DB upgrade must backfill requests.project");
    assert_eq!(row["at"].as_i64(), Some(1795286527000), "legacy DB upgrade must normalize 10-digit seconds to ms");
    let idx = upgraded.get("select name from sqlite_master where type='index' and name='requests_project_at'", &[]);
    assert!(idx.is_some(), "post-ALTER migration must create requests_project_at index on upgraded DB");
    std::fs::remove_dir_all(state_dir).ok();
}

#[test]
fn retired_immune_endpoints_return_200_tombstones() {
    let (hive, state) = test_hive("immune-tombstone", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let r_get = handle(&hive, req("GET", "/api/immune/bundle", &[("project", "hive")], &[("authorization", &auth)], &[], "127.0.0.1"));
    let v_get: Value = serde_json::from_slice(&r_get.body).unwrap();
    assert_eq!((r_get.status, v_get["guards"].clone(), v_get["retired"].as_bool()), (200, json!([]), Some(true)));
    let r_post = handle(&hive, req("POST", "/api/immune/events", &[], &[("authorization", &auth)], br#"{"event_kind":"caught"}"#, "127.0.0.1"));
    let v_post: Value = serde_json::from_slice(&r_post.body).unwrap();
    assert_eq!((r_post.status, v_post["ok"].as_bool(), v_post["retired"].as_bool()), (200, Some(true), Some(true)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn archive_task_only_drops_target_and_preserves_siblings() {
    let (hive, state) = test_hive("archive-single-task", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Lead','working',?,?)", args!(ts, ts));
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'mac','Lead','Multi task','{}','planned')", args!(ts));
    let t_keep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Keep sibling','q','done',?,'checklist',?,?)", args!(rid, aid, ts, ts));
    let t_arch = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Archive me','q','working',?,'checklist',?,?)", args!(rid, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_arch, aid));
    hive.db.run("insert into approvals(id,task_id,agent_id,tool,action,summary,payload_hash,status,at) values('ap-arch',?,?,'mac','act','s','h1','pending',?),('ap-keep',?,?,'mac','act','s','h2','pending',?)", args!(t_arch, aid, ts, t_keep, aid, ts));

    let r_miss = handle(&hive, req("POST", "/api/tasks/999999/archive", &[], &[("authorization", &auth)], b"{}", "127.0.0.1"));
    assert_eq!(r_miss.status, 404);

    let r_ok = handle(&hive, req("POST", &format!("/api/tasks/{t_arch}/archive"), &[], &[("authorization", &auth)], b"{}", "127.0.0.1"));
    assert_eq!(r_ok.status, 200);
    let v_ok: Value = serde_json::from_slice(&r_ok.body).unwrap();
    assert_eq!((v_ok["ok"].as_bool(), v_ok["archived"].as_bool()), (Some(true), Some(true)));

    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_arch)).unwrap()["status"]), "dropped");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_keep)).unwrap()["status"]), "done");
    assert_eq!(s(&hive.db.get("select status from approvals where id='ap-arch'", &[]).unwrap()["status"]), "expired");
    assert_eq!(s(&hive.db.get("select status from approvals where id='ap-keep'", &[]).unwrap()["status"]), "pending");
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "idle");
    std::fs::remove_dir_all(state).ok();
}
