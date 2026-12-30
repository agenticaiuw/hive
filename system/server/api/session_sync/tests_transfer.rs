use super::tests::{call, mk};
use super::*;

#[test]
fn dual_runner_transfer_fences_external_api_and_stale_native_mcp_tokens() {
    let (hive, tok, dir) = mk("fence");
    let sid = "6cc30e38-fd29-4164-bb87-1ae6f2d4161c";
    let ext_agent = format!("antigravity:{sid}");
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external','')", args!(now(), "mac", &ext_agent, "use vector deformer cuz you said it's much better", json!({"folder": dir.to_string_lossy(), "project": "demo-app"}).to_string()));
    let t1 = hive.add_task(rid, &json!({"title":"Vector deformer","quote":"use vector deformer cuz you said it's much better","mode":"external","agent":&ext_agent,"project":"demo-app"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(t1)).unwrap()["agent_id"].as_i64().unwrap();
    let _ = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("kind", "desktop")], None);
    assert!(hive.active_coordinator(aid).is_some());
    hive.record_evidence(aid, false, "mac_shell", Some("mac_shell: old external failure".into()));
    let ep0 = hive.runner_epoch(aid);

    let (st_tx, rx) = call(&hive, &tok, "POST", &format!("/api/sessions/{t1}/transfer"), &[], Some(json!({"target": "hive", "resume": true})));
    assert_eq!((st_tx, rx["ok"].as_bool(), rx["role"].as_str()), (200, Some(true), Some("worker")));
    let ep1 = hive.runner_epoch(aid);
    assert!(ep1 > ep0, "transfer_to_hive must bump runner_epoch");
    assert!(hive.active_coordinator(aid).is_none());
    let before_count = hive.db.get("select count(*) as n from tasks where agent_id=?", args!(aid)).unwrap()["n"].as_i64().unwrap();

    let (s_req, r_req) = call(&hive, &tok, "POST", "/api/requests", &[], Some(json!({"text":"how can i test this out?","node":"mac","agent":&ext_agent,"context":{"project":"demo-app"}})));
    let (s_add, r_add) = call(&hive, &tok, "POST", "/api/tasks", &[], Some(json!({"title":"Explain testing","quote":"how can i test this out?","mode":"external","agent":&ext_agent,"project":"demo-app"})));
    let (s_end, r_end) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/end"), &[], Some(json!({"done":true,"outcome":"Stale external finish"})));
    let (s_prg, r_prg) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/progress"), &[], Some(json!({"who":"agent","text":"Stale progress"})));
    let (s_st, r_st) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/start"), &[], Some(json!({})));
    let (s_vw, r_vw) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/view"), &[], Some(json!({"html":"<div>stale</div>"})));
    let (s_dev, r_dev) = call(&hive, &tok, "POST", "/api/device/call", &[], Some(json!({"tool":"mac_shell","args":{"command":"echo hi","timeout":5},"session":&ext_agent})));
    let (s_apr, r_apr) = call(&hive, &tok, "POST", "/api/approvals", &[], Some(json!({"session":sid,"tool":"shell","action":"destructive_shell","summary":"rm","detail":"rm -rf /tmp/x"})));
    for (lbl, st, body) in [("requests", s_req, r_req), ("tasks", s_add, r_add), ("end", s_end, r_end), ("progress", s_prg, r_prg), ("start", s_st, r_st), ("view", s_vw, r_vw), ("device", s_dev, r_dev), ("approvals", s_apr, r_apr)] {
        assert_eq!(st, 409, "stale external {lbl} must be fenced with 409, got {st}: {body}");
        assert!(s(&body["error"]).contains("Fenced stale external runner"), "{lbl} error must explain fencing: {body}");
    }
    assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=?", args!(aid)).unwrap()["n"].as_i64(), Some(before_count), "fenced add_tasks must insert zero rows");
    assert_eq!(s(&hive.db.get("select role from agents where id=?", args!(aid)).unwrap()["role"]), "worker", "fenced external calls must never hijack agents.role back to external");

    let (s_inb, r_inb) = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1")], None);
    assert_eq!((s_inb, r_inb["coordinator_conflict"].as_bool(), r_inb["ownership_transferred"].as_bool(), r_inb["active_coordinator"].as_str(), r_inb["tasks"].as_array().map(Vec::len)), (200, Some(true), Some(true), Some("hive:worker"), Some(0)));
    let (s_open, r_open) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
    let (s_ext, r_ext) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("external", "1")], None);
    let (s_all, r_all) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid)], None);
    assert_eq!((s_open, r_open.as_array().map(Vec::len), s_ext, r_ext.as_array().map(Vec::len), s_all, r_all.as_array().map(Vec::len)), (200, Some(0), 200, Some(0), 200, Some(1)));
    assert!(hive.db.get("select 1 from log where agent_id=? and who='hive' and text like '%external runners fenced%'", args!(aid)).is_some(), "transfer_to_hive must log that external runners are fenced");
    assert!(hive.active_coordinator(aid).is_none(), "fenced /api/inbox must never acquire an external lease");
    hive.external_idle(aid);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t1)).unwrap()["status"]), "working", "stale external_idle must never flip Hive worker task to idle");
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: stale',0)", args!(now(), aid, t1));
    assert_eq!(hive.try_resume_external_cli_detail(&ext_agent, t1, mid, "From owner: stale"), Err("transferred"));

    let mcp_tok = "native-worker-tok-ep1";
    hive.mcp.lock().unwrap().insert(mcp_tok.into(), (aid, ep1));
    let (sm_ok, _) = call(&hive, &tok, "POST", &format!("/mcp/{mcp_tok}"), &[], Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})));
    assert_eq!(sm_ok, 200, "current-epoch native worker MCP token must work");
    hive.record_evidence(aid, false, "mac_shell", Some("mac_shell: native worker fail".into()));

    let (st_ex, rex) = call(&hive, &tok, "POST", &format!("/api/sessions/{t1}/transfer"), &[], Some(json!({"target": "external", "harness": "antigravity"})));
    assert_eq!((st_ex, rex["ok"].as_bool(), rex["role"].as_str()), (200, Some(true), Some("external")));
    let ep2 = hive.runner_epoch(aid);
    assert!(ep2 > ep1, "transfer_to_external must bump runner_epoch");
    let (sm_fenced, rm_fenced) = call(&hive, &tok, "POST", &format!("/mcp/{mcp_tok}"), &[], Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_tasks","arguments":{"title":"Zombie task","estimated_mins":5}}})));
    assert_eq!(sm_fenced, 409, "stale native worker MCP token must be fenced with 409: {rm_fenced}");
    assert!(s(&rm_fenced["error"]).contains("Fenced stale Hive worker"), "got: {rm_fenced}");
    hive.record_evidence_for_epoch(aid, ep1, false, "mac_shell", Some("late zombie fail".into()));
    let (s_open_back, r_open_back) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
    assert_eq!((s_open_back, r_open_back.as_array().map(Vec::len)), (200, Some(1)), "after transfer back to external, GET /api/tasks?open=1 must return open tasks again");
    let (s_end_ok, r_end_ok) = call(&hive, &tok, "POST", &format!("/api/tasks/{t1}/end"), &[], Some(json!({"done":true,"outcome":"Verified cleanly after transfer back to external."})));
    assert_eq!(s_end_ok, 200, "external end_tasks must succeed without native failure bleed: {r_end_ok}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn transfer_to_hive_sets_vm_target_and_cascades_to_all_non_done_subagents() {
    let (hive, tok, dir) = mk("cascade-cloud");
    let ts = now();
    let sid = "aa11bb22-3344-4555-8666-77889900aabb";
    let ext_agent = format!("antigravity:{sid}");
    let req_id = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac',?,'Ship project',?,'external','')",
        args!(ts, &ext_agent, json!({"folder": "/Users/you/nonexistent-mac-only-repo", "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
    );
    let parent_tid = hive.add_task(req_id, &json!({"title":"Parent Lead","quote":"Ship project","mode":"external","agent":&ext_agent,"project":"cloud-proj","nodes":["mac"]}));
    let parent_aid = hive.db.get("select agent_id from tasks where id=?", args!(parent_tid)).unwrap()["agent_id"].as_i64().unwrap();

    let c1_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Subagent 1',?,'direct','')", args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()));
    let c1_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub 1','working',?,?)", args!(ts, ts));
    let c1_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Sub 1','Sub 1','[\"mac\"]','normal','working',?,'direct',?,?)", args!(c1_rid, c1_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(c1_tid, c1_aid));

    let c2_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','antigravity:child-ext-9999','Subagent 2',?,'external','')", args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()));
    let c2_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:child-ext-9999','working',?,?)", args!(ts, ts));
    let c2_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Sub 2','Sub 2','[\"mac\"]','normal','working',?,'external',?,?)", args!(c2_rid, c2_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(c2_tid, c2_aid));

    let c3_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Done sub',?,'direct','')", args!(ts, json!({"parent_task_id": parent_tid, "project": "cloud-proj", "execution_target": "mac", "edit_on_device": "mac"}).to_string()));
    let c3_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'cloud-proj','Done Sub','Done Sub','[\"mac\"]','normal','done',0,'direct',?,?)", args!(c3_rid, ts, ts));

    let (st, resp) = call(&hive, &tok, "POST", &format!("/api/sessions/{parent_tid}/transfer"), &[], Some(json!({"target": "hive"})));
    assert_eq!(st, 200);
    assert_eq!(resp["subagents_moved"].as_i64(), Some(2), "got: {resp}");
    assert!(s(&resp["message"]).contains("and 2 subagent(s) moved to Cloud"), "got: {resp}");

    let ctx_of = |rid: i64| serde_json::from_str::<Value>(&s(&hive.db.get("select context from requests where id=?", args!(rid)).unwrap()["context"])).unwrap();
    let (p_ctx, c1_ctx, c2_ctx, c3_ctx) = (ctx_of(req_id), ctx_of(c1_rid), ctx_of(c2_rid), ctx_of(c3_rid));
    assert_eq!((p_ctx["execution_target"].as_str(), p_ctx["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert_eq!((c1_ctx["execution_target"].as_str(), c1_ctx["edit_on_device"].as_str(), c1_ctx["transferred_to"].as_str()), (Some("vm"), Some(""), Some("hive")));
    assert_eq!((c2_ctx["execution_target"].as_str(), c2_ctx["edit_on_device"].as_str(), c2_ctx["transferred_to"].as_str()), (Some("vm"), Some(""), Some("hive")));
    assert_eq!(c3_ctx["execution_target"].as_str(), Some("mac"), "done child subagent must stay untouched");

    assert!(crate::hive::list(&hive.db.get("select nodes from tasks where id=?", args!(c1_tid)).unwrap()["nodes"]).iter().any(|n| n == "vm"));
    let c2_task = hive.db.get("select mode, nodes from tasks where id=?", args!(c2_tid)).unwrap();
    let c2_ag = hive.db.get("select role, kind from agents where id=?", args!(c2_aid)).unwrap();
    assert_eq!((s(&c2_task["mode"]).as_str(), s(&c2_ag["role"]).as_str()), ("direct", "subagent"));
    assert_ne!(s(&c2_ag["kind"]), "claude");
    assert!(crate::hive::list(&c2_task["nodes"]).iter().any(|n| n == "vm"));
    assert!(hive.db.get("select 1 from log where task_id=? and who='hive' and text like '%Cloud VM%'", args!(c1_tid)).is_some());
    assert!(hive.db.get("select 1 from log where task_id=? and who='hive' and text like '%Cloud VM%'", args!(c2_tid)).is_some());
    assert!(parent_aid > 0 && c3_tid > 0);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn transfer_to_hive_updates_project_vm_node_clears_external_wake_state_and_fences_open_tasks() {
    let (hive, tok, dir) = mk("demo-tx");
    let ts = now();
    let sid = "bb22cc33-4455-4666-8777-889900aabbcc";
    let ext_agent = format!("antigravity:{sid}");
    hive.db.run("insert into projects(slug,title,summary,path,node,default_nodes,updated) values('demo-app','Demo App','','/Users/you/demo-app','mac','[\"mac\"]',?)", args!(ts));
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac',?,'Ship demo app',?,'external','')", args!(ts, &ext_agent, json!({"folder": "/Users/you/demo-app", "project": "demo-app", "execution_target": "mac"}).to_string()));
    let tid = hive.add_task(req_id, &json!({"title":"Demo app feature","quote":"Ship demo app","mode":"external","agent":&ext_agent,"project":"demo-app","nodes":["mac"]}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
    hive.external_wake_inflight.lock().unwrap().insert(aid);
    hive.last_cli_wake_msgs.lock().unwrap().insert(aid, (ts, vec![999]));
    hive.sent_ids.lock().unwrap().insert(format!("ext_sweep:{aid}"), (std::time::Instant::now(), json!(999)));
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: keep going',0)", args!(ts, aid, tid));
    hive.db.run("update tasks set status='needs', needs_is_error=1, needs_kind='error', why='Saved your reply in Hive, but Mac was offline', need='Deliver now' where id=?", args!(tid));

    let (st, resp) = call(&hive, &tok, "POST", &format!("/api/sessions/{tid}/transfer"), &[], Some(json!({"target": "hive"})));
    assert_eq!((st, resp["ok"].as_bool()), (200, Some(true)));
    let proj = hive.db.get("select node, default_nodes from projects where slug='demo-app'", &[]).unwrap();
    assert_eq!((s(&proj["node"]).as_str(), s(&proj["default_nodes"]).as_str()), ("vm", "[\"vm\"]"));
    assert!(!hive.external_wake_inflight.lock().unwrap().contains(&aid));
    assert!(!hive.last_cli_wake_msgs.lock().unwrap().contains_key(&aid));
    assert!(!hive.sent_ids.lock().unwrap().contains_key(&format!("ext_sweep:{aid}")));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"].as_i64(), Some(1));
    assert!(hive.db.get("select 1 from log where agent_id=? and who='hive' and text like '%external runners fenced%'", args!(aid)).is_some());
    let (st_open, open_rows) = call(&hive, &tok, "GET", "/api/tasks", &[("session", sid), ("open", "1")], None);
    let (st_inb, inb) = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("peek", "1")], None);
    assert_eq!((st_open, open_rows.as_array().map(Vec::len), st_inb, inb["ownership_transferred"].as_bool(), inb["tasks"].as_array().map(Vec::len)), (200, Some(0), 200, Some(true), Some(0)));
    assert_eq!(resp["workspace_sync"]["status"].as_str(), Some("mac_offline"));
    assert!(!resp["warnings"].as_array().unwrap().is_empty());

    let vm_checkout = hive.project_dir("demo-app").unwrap();
    std::fs::create_dir_all(&vm_checkout).unwrap();
    let (st_h, h_vm) = call(&hive, &tok, "POST", &format!("/api/tasks/{tid}/handoff-node"), &[], Some(json!({"target": "vm"})));
    assert_eq!((st_h, h_vm["ok"].as_bool()), (200, Some(true)));
    assert_eq!(h_vm["folder"].as_str(), Some(vm_checkout.to_string_lossy().as_ref()));
    let ctx_vm: Value = serde_json::from_str(&s(&hive.db.get("select context from requests where id=?", args!(req_id)).unwrap()["context"])).unwrap();
    assert_eq!((ctx_vm["folder"].as_str(), ctx_vm["local_folder"].as_str()), (Some(vm_checkout.to_string_lossy().as_ref()), Some("/Users/you/demo-app")));
    assert_eq!(s(&hive.db.get("select path from projects where slug='demo-app'", &[]).unwrap()["path"]), vm_checkout.to_string_lossy());
    let (st_m, _) = call(&hive, &tok, "POST", &format!("/api/tasks/{tid}/handoff-node"), &[], Some(json!({"target": "mac"})));
    assert_eq!(st_m, 200);
    let ctx_mac: Value = serde_json::from_str(&s(&hive.db.get("select context from requests where id=?", args!(req_id)).unwrap()["context"])).unwrap();
    assert_eq!(ctx_mac["folder"].as_str(), Some("/Users/you/demo-app"));
    assert_eq!(s(&hive.db.get("select path from projects where slug='demo-app'", &[]).unwrap()["path"]), "/Users/you/demo-app");
    std::fs::remove_dir_all(dir).ok();
}
