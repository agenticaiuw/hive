//! Regression tests for P0 message vaporization/Send-now, live mid-turn steer, pause_task on
//! done/idle running agents, autonomy-aware sign-in guidance, and staging deploy approval gates.
use super::*;
use crate::ops;

#[test]
fn send_now_never_vaporizes_or_requeues_and_live_lead_steer_preserves_subagents() {
    let hive = make_test_hive();
    let ts = now();
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);

    // Set up a busy native Project Lead with an active child coding subagent.
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Hive Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead session','vm','{\"project\":\"hive\"}','direct',?)", args!(ts));
    let lead_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Hive Lead','Lead session','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_tid, lead_aid));

    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Coding Subagent','working',?,?)", args!(ts, ts));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Edit server','vm',?,'direct',?)", args!(json!({"parent_task_id": lead_tid, "project": "hive"}).to_string(), ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Coding Subagent','Edit server','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));

    assert!(hive.is_native_project_lead(lead_aid, lead_tid));
    assert!(!hive.is_native_project_lead(sub_aid, sub_tid));

    let lead_slot1 = Arc::new(std::sync::Mutex::new(None));
    let sub_slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(lead_aid, lead_slot1.clone());
    hive.running.lock().unwrap().insert(sub_aid, sub_slot.clone());

    // (a1) Send now clicked <5s after queueing on busy Coding Subagent:
    // MUST NOT vaporize via `is_dup_owner_msg`, MUST NOT kill subagent, MUST NOT re-insert duplicate `queued_owner`,
    // MUST promote in-place to `kind='owner_steer', seen=0` and log immediately as `who='owner'`.
    let q_sub_fast = hive.queue_owner_message(sub_tid, "Do not touch Swift files", 0).unwrap();
    let q_sub_fast_id = q_sub_fast["id"].as_i64().unwrap();
    let sn_sub_fast = hive.send_queued_message_now(sub_tid, q_sub_fast_id).unwrap();
    assert_eq!((&sn_sub_fast["ok"], &sn_sub_fast["steered"], hive.list_queued_messages(sub_tid).len()), (&json!(true), &json!(true), 0));
    let sub_row_fast = hive.db.get("select kind, seen, text from messages where id=?", args!(q_sub_fast_id)).unwrap();
    assert_eq!((s(&sub_row_fast["kind"]).as_str(), sub_row_fast["seen"].as_i64(), s(&sub_row_fast["text"]).as_str()), ("owner_steer", Some(0), "Do not touch Swift files"));
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='queued_owner' and seen=0", args!(sub_tid)).unwrap()["c"], 0);
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text='Do not touch Swift files'", args!(sub_tid)).is_some());
    assert!(hive.running.lock().unwrap().get(&sub_aid).is_some_and(|cur| Arc::ptr_eq(cur, &sub_slot)), "coding subagent must NEVER be killed on Send now");

    // (a2) Send now clicked >5s after queueing on busy Coding Subagent:
    // MUST NOT re-insert a duplicate `queued_owner` row (no-op loop).
    hive.sent_ids.lock().unwrap().clear();
    let q_sub_slow = hive.queue_owner_message(sub_tid, "Also verify clippy clean", 0).unwrap();
    let q_sub_slow_id = q_sub_slow["id"].as_i64().unwrap();
    hive.db.run("update messages set at=? where id=?", args!(ts - 15_000, q_sub_slow_id));
    hive.sent_ids.lock().unwrap().clear();
    let sn_sub_slow = hive.send_queued_message_now(sub_tid, q_sub_slow_id).unwrap();
    assert_eq!((&sn_sub_slow["ok"], &sn_sub_slow["steered"], hive.list_queued_messages(sub_tid).len()), (&json!(true), &json!(true), 0));
    assert_eq!(hive.db.get("select kind, seen from messages where id=?", args!(q_sub_slow_id)).unwrap(), json!({"kind": "owner_steer", "seen": 0}));
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='queued_owner'", args!(sub_tid)).unwrap()["c"], 0);

    // (a3) Send now clicked <5s on busy Project Lead:
    // MUST bypass `is_dup_owner_msg`, interrupt ONLY the Lead's own turn (never touching child subagent!),
    // NEVER mark any task as red Error (`needs`), respawn Lead turn with urgent owner message at top,
    // and ONLY mark `seen=1` AFTER verified spawn delivery.
    let epoch_before = hive.runner_epoch(lead_aid);
    let q_lead_fast = hive.queue_owner_message(lead_tid, "Answer my deploy question right now", 0).unwrap();
    let q_lead_fast_id = q_lead_fast["id"].as_i64().unwrap();
    let sn_lead_fast = hive.send_queued_message_now(lead_tid, q_lead_fast_id).unwrap();
    assert_eq!((&sn_lead_fast["ok"], &sn_lead_fast["steered"], hive.list_queued_messages(lead_tid).len()), (&json!(true), &json!(true), 0));
    assert!(hive.runner_epoch(lead_aid) > epoch_before, "Lead epoch must bump cleanly on Send now");
    assert!(!hive.is_agent_running(lead_aid), "Lead old slot must be interrupted cleanly");
    assert!(hive.running.lock().unwrap().get(&sub_aid).is_some_and(|cur| Arc::ptr_eq(cur, &sub_slot)), "child subagent must remain completely untouched");
    assert_eq!((st_of(lead_tid).as_str(), st_of(sub_tid).as_str()), ("working", "working"));
    assert_eq!(hive.db.get("select coalesce(needs_is_error,0) as e from tasks where id=?", args!(lead_tid)).unwrap()["e"], 0);
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(q_lead_fast_id)).unwrap()["seen"], 1, "seen=1 set only after verified Lead respawn");
    let lead_input = s(&hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(lead_aid)).unwrap()["text"]);
    assert!(lead_input.starts_with("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]") && lead_input.contains("Answer my deploy question right now"));

    // (a4) Send now clicked >5s on busy Project Lead also delivers cleanly without re-queue loop.
    let lead_slot2 = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(lead_aid, lead_slot2);
    let q_lead_slow = hive.queue_owner_message(lead_tid, "Follow-up >5s later", 0).unwrap();
    let q_lead_slow_id = q_lead_slow["id"].as_i64().unwrap();
    hive.db.run("update messages set at=? where id=?", args!(ts - 20_000, q_lead_slow_id));
    hive.sent_ids.lock().unwrap().clear();
    hive.send_queued_message_now(lead_tid, q_lead_slow_id).unwrap();
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(q_lead_slow_id)).unwrap()["seen"], 1);
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='queued_owner' and seen=0", args!(lead_tid)).unwrap()["c"], 0);
    let lead_input2 = s(&hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(lead_aid)).unwrap()["text"]);
    assert!(lead_input2.contains("Follow-up >5s later"));
}

#[test]
fn drain_queued_messages_never_drops_via_dedup_and_marks_seen_only_after_delivery() {
    let hive = make_test_hive();
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Drain Lead','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Drain Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));

    let text = "Check production health right now";
    hive.log(aid, tid, 0, "owner", text);
    assert!(hive.is_dup_owner_msg(tid, text, "msg"), "precondition: raw HTTP dedup thinks this text is a <5s dup");

    let steer_id = hive.db.run(
        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'owner_steer',1,?,0)",
        args!(ts, aid, tid, text),
    );
    let queued_id = hive.db.run(
        "insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_owner',1,'Also check logs',0)",
        args!(ts + 1, aid, tid),
    );

    let slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(aid, slot);
    assert!(!hive.drain_queued_messages(aid, tid));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(steer_id)).unwrap()["seen"], 0);
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(queued_id)).unwrap()["seen"], 0);

    hive.running.lock().unwrap().remove(&aid);
    assert!(hive.drain_queued_messages(aid, tid));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(steer_id)).unwrap()["seen"], 1);
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(queued_id)).unwrap()["seen"], 1);
    let mi = s(&hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).unwrap()["text"]);
    assert!(mi.starts_with("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]") && mi.contains(text) && mi.contains("Also check logs"), "got model input: {mi}");
    assert_eq!(hive.db.get("select count(*) as c from log where task_id=? and who='owner' and text=?", args!(tid, text)).unwrap()["c"], 1, "already-logged owner_steer must not be duplicated in chat log");
    assert_eq!(hive.db.get("select count(*) as c from log where task_id=? and who='owner' and text='Also check logs'", args!(tid)).unwrap()["c"], 1);
}

#[test]
fn mid_turn_mcp_tool_injects_unseen_owner_steer_and_blocks_silent_end_turn() {
    let hive = make_test_hive();
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Live Worker','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Live Worker','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    let slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(aid, slot);

    let tok = "live-steer-mcp-tok";
    hive.mcp.lock().unwrap().insert(tok.into(), (aid, hive.runner_epoch(aid)));

    let resp = hive.send_owner_message(tid, "Switch target port to 8800", 0, false, false).unwrap();
    assert_eq!((&resp["queued"], &resp["steered"], &resp["delivery"]), (&json!(false), &json!(true), &json!("steer")));
    let steer1 = hive.db.get("select id, seen from messages where to_agent=? and kind='owner_steer' order by id desc limit 1", args!(aid)).unwrap();
    let steer1_id = steer1["id"].as_i64().unwrap();
    assert_eq!(steer1["seen"], 0, "owner_steer MUST stay seen=0 before MCP tool injection");

    let call1 = hive.mcp(tok, &json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "report_progress", "arguments": {"text": "Checking server config"}}
    })).unwrap().unwrap();
    let txt1 = s(&call1["result"]["content"][0]["text"]);
    assert!(txt1.contains("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]") && txt1.contains("Switch target port to 8800"), "tool response missing live steer: {txt1}");
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(steer1_id)).unwrap()["seen"], 1, "delivered steer1 must now be seen=1");

    let call2 = hive.mcp(tok, &json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "report_progress", "arguments": {"text": "Updated port to 8800"}}
    })).unwrap().unwrap();
    assert!(!s(&call2["result"]["content"][0]["text"]).contains("[URGENT LIVE OWNER MESSAGE"));

    hive.send_owner_message(tid, "Also run clippy before finishing", 0, false, false).unwrap();
    let steer2_id = hive.db.get("select id from messages where to_agent=? and kind='owner_steer' and seen=0 order by id desc limit 1", args!(aid)).unwrap()["id"].as_i64().unwrap();
    assert_ne!(steer2_id, steer1_id);
    let blocked_end = hive.mcp(tok, &json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "end_turn", "arguments": {"done": true, "outcome": "Port updated"}}
    })).unwrap().unwrap();
    assert_eq!(blocked_end["result"]["isError"], json!(true), "end_turn must reject when unseen owner_steer arrived mid-turn: {blocked_end}");
    let end_txt = s(&blocked_end["result"]["content"][0]["text"]);
    assert!(end_txt.contains("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]") && end_txt.contains("Also run clippy before finishing"));
    assert!(hive.last.lock().unwrap().get(&aid).is_none(), "blocked end_turn must NOT record self.last");
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(steer2_id)).unwrap()["seen"], 1);

    let ok_end = hive.mcp(tok, &json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "end_turn", "arguments": {"done": true, "outcome": "Port updated and clippy clean"}}
    })).unwrap().unwrap();
    assert_ne!(ok_end["result"]["isError"], json!(true));
    assert!(hive.last.lock().unwrap().get(&aid).is_some());
}

#[test]
fn autonomy_aware_signin_guidance_toggles_cleanly_with_mac_authenticate() {
    let hive = make_test_hive();
    let ts = now();
    let req_id = hive.db.run("insert into requests(text,node,context,status,at) values('Check App Store Connect','mac','{}','direct',?)", args!(ts));
    let tid = hive.add_task(req_id, &json!({"title":"Inspect App Store Connect","quote":"Check App Store Connect","nodes":["vm","mac","browser"],"mode":"direct"}));
    let task_row = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();

    assert!(!ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    assert!(hive.autonomous_signin_guidance().is_none());
    assert!(!hive.instructions(&task_row).contains("Autonomous platform sign-in (Mac password auto-allowed)"));
    let sso_el = "Sign in\nhttps://appstoreconnect.apple.com/login\nElements:\n[1] button \"Sign in with Apple\"\n[2] textbox \"Email\"";
    let default_hint = hive.auth_sso_browser_hint("browser_read", "https://appstoreconnect.apple.com/login", sso_el).unwrap();
    assert!(default_hint.contains("CAPTCHA/2FA/Passkey") && !default_hint.contains("mac_input(action=\"authenticate\", enter=true)"));

    ops::set_approval_policy(&hive, "mac_input", "mac_authenticate", true).unwrap();
    assert!(ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    let auto_inst = hive.instructions(&task_row);
    assert!(
        auto_inst.contains("Signing into a platform is NOT a one-way door")
            && auto_inst.contains("App Store Connect")
            && auto_inst.contains("type_password")
            && auto_inst.contains("hive-cred")
            && auto_inst.contains("mac_input(action=\"authenticate\", enter=true)")
            && auto_inst.contains("trusted-device 2FA popups")
            && auto_inst.contains("\"Allow\"")
            && auto_inst.contains("mac_screenshot"),
        "missing autonomous sign-in guidance: {auto_inst}"
    );
    let auto_hint = hive.auth_sso_browser_hint("browser_read", "https://appstoreconnect.apple.com/login", sso_el).unwrap();
    assert!(auto_hint.contains("NOT a one-way door") && auto_hint.contains("mac_input(action=\"authenticate\", enter=true)") && auto_hint.contains("trusted-device 2FA"));

    ops::set_approval_policy(&hive, "mac_input", "mac_authenticate", false).unwrap();
    assert!(!ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    assert!(hive.autonomous_signin_guidance().is_none());

    ops::set_autonomy_mode(&hive, "high").unwrap();
    assert!(ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    assert!(hive.instructions(&task_row).contains("Autonomous platform sign-in (Mac password auto-allowed)"));
    ops::set_autonomy_mode(&hive, "default").unwrap();
    assert!(!ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
}

#[test]
fn pause_task_stops_live_running_agent_on_done_representative_task_and_blocks_silent_drain() {
    let hive = make_test_hive();
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Lead','working',?,?)", args!(ts, ts));
    let done_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Answered item','q','[\"vm\"]','normal','done',?,'direct','Verified answer',?,?,?)", args!(aid, ts, ts, ts));
    let sib_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Follow-up checklist','q','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(done_tid, aid));

    // Simulate live running process + an older queued message before the owner clicks Pause.
    let slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(aid, slot);
    let qid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'queued_owner',1,'Old queued follow-up',0)", args!(ts - 1000, aid, done_tid));
    let epoch_before = hive.runner_epoch(aid);

    // Pausing the already-`done` representative task MUST succeed, kill the live runner, bump epoch,
    // set agents.status='idle', preserve the done task as 'done', pause working siblings to 'idle', and log "Paused by owner.".
    hive.pause_task(done_tid).expect("pause_task must stop live running agent even when representative task is done");
    assert!(!hive.is_agent_running(aid), "live runner must be killed");
    assert!(hive.runner_epoch(aid) > epoch_before, "runner epoch must bump");
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "idle");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(done_tid)).unwrap()["status"]), "done", "done task must retain done status");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(sib_tid)).unwrap()["status"]), "idle");
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(sib_tid)).unwrap()["progress"]), "Paused by owner.");
    assert!(hive.db.get("select 1 from log where agent_id=? and task_id=? and who='hive' and text='Paused by owner.'", args!(aid, done_tid)).is_some());

    // Pre-pause queued messages MUST NOT silently auto-resume the owner-paused agent.
    assert!(!hive.drain_queued_messages(aid, done_tid));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(qid)).unwrap()["seen"], 0);

    // Once a truly idle/done task has NO live agent or active siblings, pause_task still rejects cleanly.
    hive.db.run("update tasks set status='done' where id=?", args!(sib_tid));
    assert!(hive.pause_task(done_tid).unwrap_err().contains("cannot pause"));
}

#[test]
fn deploy_approval_staging_preview_urls_not_flagged_as_browser_punt_and_unfinished_siblings_stay_non_error() {
    // Staging/preview deploy approval pauses must NOT be flagged as manual browser punts,
    // while genuine manual dashboard/sign-in punts remain blocked.
    assert!(!hive_rules::verifiers::check_manual_browser_punt_with_sso(
        "Staging preview https://demo-app.pages.dev is verified. Open https://demo-app.pages.dev to inspect and click Approve to deploy to production.",
        false
    ));
    assert!(hive_rules::verifiers::check_manual_browser_punt_with_sso(
        "Please open https://dash.cloudflare.com and toggle the DNS setting manually.",
        false
    ));

    // When an already-answered done task closes with an older open checklist sibling after
    // nudge cap, after_turn must pause the OPEN sibling as a non-error harness gate (NOT turn the done task into a red Error card).
    let hive = make_test_hive();
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Lead','working',?,?)", args!(ts, ts));
    let old_open = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Older open sibling','q','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, ts - 5000, ts - 5000));
    let answered = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Answered question','q','[\"vm\"]','normal','done',?,'checklist','Answered cleanly',?,?,?)", args!(aid, ts, ts, ts));
    hive.nudges.lock().unwrap().insert(aid, 3);
    hive.after_turn(aid, answered, "completed", None);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(answered)).unwrap()["status"]), "done", "already-answered task must stay done");
    let sib_row = hive.db.get("select status, coalesce(needs_is_error,0) as is_err, needs_kind from tasks where id=?", args!(old_open)).unwrap();
    assert_eq!((s(&sib_row["status"]).as_str(), sib_row["is_err"].as_i64(), s(&sib_row["needs_kind"]).as_str()), ("needs", Some(0), "harness"));
}

#[test]
fn repeating_done_task_fires_at_most_once_per_interval_and_skips_checklist_and_working_agents() {
    let hive = make_test_hive();
    let old = now() - 120 * 60_000;
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Watchdog','done',?,?)", args!(old, old));
    let req_id = hive.db.run("insert into requests(text,node,context,status,at) values('Watchdog','direct',?,'direct',?)", args!(json!({"repeat_every_mins": 60}).to_string(), old));
    // Primary done task + secondary checklist task sharing `request_id` (regression repro:
    // `is_done_item` keeps `status='done'` on `message_task`, which previously spun forever on every `tick()`).
    let primary = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,reviewed_at,at,updated) values(?,'demo','Watchdog','q','[\"vm\"]','normal','done',?,'direct','Checked',?,?,?,?)", args!(req_id, aid, old, old, old, old));
    let secondary = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,reviewed_at,at,updated) values(?,'demo','Watchdog step','q','[\"vm\"]','normal','done',?,'checklist','Done step',?,?,?,?)", args!(req_id, aid, old, old, old, old));
    hive.db.run("update agents set task_id=? where id=?", args!(primary, aid));

    // Fire 5 consecutive ticks: primary must fire AT MOST ONCE, secondary checklist must NEVER fire,
    // and `primary.updated` must advance so subsequent ticks are no-ops.
    for _ in 0..5 {
        hive.tick();
    }
    let primary_fires = hive.db.get("select count(*) as c from log where task_id=? and who='hive' and text like 'Time for this task''s next run%'", args!(primary)).unwrap()["c"].as_i64().unwrap();
    let secondary_fires = hive.db.get("select count(*) as c from log where task_id=? and who='hive' and text like 'Time for this task''s next run%'", args!(secondary)).unwrap()["c"].as_i64().unwrap();
    assert_eq!(primary_fires, 1, "primary repeating task must fire exactly once per interval");
    assert_eq!(secondary_fires, 0, "secondary checklist task sharing request_id must never fire repeat");
    let p_row = hive.db.get("select updated, reviewed_at from tasks where id=?", args!(primary)).unwrap();
    assert!(p_row["updated"].as_i64().unwrap() > old, "primary updated timestamp must advance on repeat fire");
    assert!(p_row["reviewed_at"].as_i64().unwrap() >= p_row["updated"].as_i64().unwrap(), "already-read reviewed_at preserved");

    // If the agent is already running/working when the next interval elapses, tick() must skip without firing.
    hive.db.run("update tasks set updated=? where id=?", args!(old, primary));
    hive.db.run("update agents set status='working' where id=?", args!(aid));
    let live_slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(aid, live_slot);
    hive.tick();
    let fires_while_working = hive.db.get("select count(*) as c from log where task_id=? and who='hive' and text like 'Time for this task''s next run%'", args!(primary)).unwrap()["c"].as_i64().unwrap();
    assert_eq!(fires_while_working, 1, "must not re-fire repeat while agent is already working");
}

#[test]
fn scheduler_steer_dedup_followup_premature_done_redirect_reconcile_resume_and_spin_breaker() {
    let (hive, ts) = (make_test_hive(), now());
    let mk_a = |k: &str, st: &str| hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,?,'worker','W',?,?,?)", args!(k, st, ts, ts));
    let mk_t = |rid: i64, p: &str, st: &str, a: i64, m: &str, out: &str, comp: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(?,?,'T','q','[\"vm\"]','normal',?,?,?,?,?,?,?)", args!(rid, p, st, a, m, out, comp, ts, ts));
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
    let last_in = |a: i64| s(&hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(a)).unwrap()["text"]);
    let log_cnt = |tid: i64, txt: &str| hive.db.get("select count(*) as c from log where task_id=? and who='owner' and text=?", args!(tid, txt)).unwrap()["c"].as_i64().unwrap();
    // 1. Busy a.task_id != task_id owner msg persists unseen owner_steer and drains cleanly.
    let aid = mk_a("antigravity", "working");
    let (ta, tb) = (mk_t(0, "hive", "working", aid, "direct", "", 0), mk_t(0, "hive", "open", aid, "direct", "", 0));
    hive.db.run("update agents set task_id=? where id=?", args!(ta, aid));
    hive.message_task(tb, 0, "Clarify budget cap", "owner").unwrap();
    assert_eq!((st_of(tb).as_str(), hive.has_unseen_owner_steer(aid, tb)), ("queued", true));
    hive.db.run("update agents set status='idle' where id=?", args!(aid));
    assert!(hive.drain_queued_messages(aid, tb) && !hive.has_unseen_owner_steer(aid, tb) && log_cnt(tb, "Clarify budget cap") == 1 && last_in(aid).contains("Clarify budget cap"));
    // 2. Busy-turn approval logs ONCE (owner_steer, not queued_owner) and non-approval queues queued_event.
    hive.running.lock().unwrap().insert(aid, Arc::new(std::sync::Mutex::new(None)));
    hive.notify_agent_event(aid, ta, "approval", "Approved deploy");
    hive.notify_agent_event(aid, ta, "approval", "Approved deploy");
    hive.notify_agent_event(aid, ta, "device", "Mac online");
    assert_eq!((log_cnt(ta, "Approved deploy"), hive.has_unseen_owner_steer(aid, ta), hive.has_unseen_queued_owner(aid, ta)), (1, true, false));
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='queued_event' and seen=0 and text='[device] Mac online'", args!(ta)).unwrap()["c"], 1);
    hive.running.lock().unwrap().remove(&aid);
    hive.db.run("update agents set task_id=?, status='idle' where id=?", args!(ta, aid));
    assert!(hive.drain_queued_messages(aid, ta) && log_cnt(ta, "Approved deploy") == 1);
    // 3. Cross-project and dropped follows_up_task_id rejected by validate_follows_up_task_id.
    let (a1, a2) = (mk_a("codex", "working"), mk_a("codex", "idle"));
    let (t1, t1_live, t1_drop, t2) = (mk_t(10, "alpha", "done", a1, "checklist", "ok", ts), mk_t(10, "alpha", "working", a1, "direct", "", 0), mk_t(10, "alpha", "dropped", a1, "checklist", "", 0), mk_t(20, "beta", "done", a2, "checklist", "ok", ts));
    assert_eq!((hive.validate_follows_up_task_id(a1, 10, "alpha", t1), hive.validate_follows_up_task_id(a1, 10, "alpha", t2), hive.validate_follows_up_task_id(a1, 10, "alpha", t1_drop)), (t1, 0, 0));
    let q = hive.queue_owner_message(t1_live, "Follow up", t2).unwrap();
    assert_eq!(hive.db.get("select from_task from messages where id=?", args!(q["id"].as_i64().unwrap())).unwrap()["from_task"], 0);
    // 4. Premature Done prevention: root with active subagent or open checklist stays non-done.
    let (laid, rreq) = (mk_a("antigravity", "working"), hive.db.run("insert into requests(text,node,context,status,at) values('Ship','direct','{\"project\":\"hive\"}','direct',?)", args!(ts)));
    let rtid = mk_t(rreq, "hive", "working", laid, "direct", "", 0);
    hive.db.run("update agents set task_id=? where id=?", args!(rtid, laid));
    let _ck_done = mk_t(rreq, "hive", "done", laid, "checklist", "Done", ts);
    let sreq = hive.db.run("insert into requests(text,node,context,status,at) values('Sub','direct',?,'direct',?)", args!(json!({"parent_task_id": rtid}).to_string(), ts));
    let stid = mk_t(sreq, "hive", "working", 0, "direct", "", 0);
    hive.with_evidence_mut(laid, |ev| ev.turn_started_at = ts - 1000);
    assert!(hive.finish(laid, rtid, &json!({"done": true, "outcome": "Closed checklist", "reply": "Subagent running"})));
    assert_eq!((st_of(rtid).as_str(), hive.db.get("select coalesce(completed_at,0) as c from tasks where id=?", args!(rtid)).unwrap()["c"].as_i64()), ("working", Some(0)));
    hive.db.run("update tasks set status='done', completed_at=? where id=?", args!(ts, stid));
    let _ck_open = mk_t(rreq, "hive", "open", laid, "checklist", "", 0);
    hive.with_evidence_mut(laid, |ev| ev.turn_started_at = ts - 1000);
    assert!(hive.finish(laid, rtid, &json!({"done": true, "outcome": "Closed checklist"})));
    assert_eq!((st_of(rtid).as_str(), hive.db.get("select coalesce(completed_at,0) as c from tasks where id=?", args!(rtid)).unwrap()["c"].as_i64()), ("idle", Some(0)));
    // 5. Dropped child subagent redirects owner message to parent Lead task.
    let (p_aid, d_req) = (mk_a("antigravity", "idle"), hive.db.run("insert into requests(text,node,context,status,at) values('P','direct','{}','direct',?)", args!(ts)));
    let p_tid = mk_t(d_req, "hive", "idle", p_aid, "direct", "", 0);
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));
    let drop_req = hive.db.run("insert into requests(text,node,context,status,at) values('D','direct',?,'direct',?)", args!(json!({"parent_task_id": p_tid}).to_string(), ts));
    let drop_tid = mk_t(drop_req, "hive", "dropped", 0, "direct", "", 0);
    hive.message_task(drop_tid, 0, "Finish migration instead", "owner").unwrap();
    assert_eq!((st_of(drop_tid).as_str(), st_of(p_tid).as_str()), ("dropped", "working"));
    assert!(hive.db.get("select 1 from log where task_id=? and who='hive' and text like '%dropped subagent%'", args!(p_tid)).is_some() && last_in(p_aid).contains("Finish migration instead"));
    // 6. reconcile_statuses must NOT flip owner-paused or dep-blocked tasks with partial outcome to done.
    let (p_idle, p_q, r_done) = (mk_t(0, "hive", "idle", p_aid, "direct", "Halfway", 0), mk_t(0, "hive", "queued", p_aid, "direct", "Queued", 0), mk_t(0, "hive", "idle", p_aid, "direct", "Shipped", ts));
    hive.db.run("update tasks set progress='Paused by owner.' where id=?", args!(p_idle)); hive.db.run("update tasks set depends_on=? where id=?", args!(p_idle, p_q)); hive.reconcile_statuses();
    assert_eq!((st_of(p_idle).as_str(), st_of(p_q).as_str(), st_of(r_done).as_str()), ("idle", "queued", "done"));
    // 7. resume_working recovers working native Lead whose root task is done when it has unseen owner_steer.
    let (r_aid, r_tid) = { let a = mk_a("antigravity", "working"); let t = mk_t(0, "hive", "done", a, "direct", "Answered", ts - 5000); hive.db.run("update agents set task_id=? where id=?", args!(t, a)); (a, t) };
    let sid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'owner_steer',1,'Follow up after restart',0)", args!(ts, r_aid, r_tid));
    hive.resume_working();
    assert!(hive.db.get("select seen from messages where id=?", args!(sid)).unwrap()["seen"] == 1 && last_in(r_aid).contains("Follow up after restart"));
    // 8. Spin circuit breaker trips on automated loop turns and resets cleanly on owner message.
    let (s_aid, s_tid) = { let a = mk_a("codex", "idle"); let t = mk_t(0, "hive", "idle", a, "direct", "", 0); hive.db.run("update agents set task_id=? where id=?", args!(t, a)); (a, t) };
    let mut tripped = false;
    for i in 0..50 {
        let before = hive.db.get("select count(*) as c from log where agent_id=? and who='model input'", args!(s_aid)).unwrap()["c"].as_i64().unwrap();
        hive.message_task(s_tid, 0, &format!("Auto loop {i}"), "hive").unwrap();
        if hive.db.get("select count(*) as c from log where agent_id=? and who='model input'", args!(s_aid)).unwrap()["c"].as_i64().unwrap() == before { tripped = true; break; }
    }
    assert!(tripped && hive.check_spin_breaker(s_tid).is_err());
    hive.message_task(s_tid, 0, "Owner override", "owner").unwrap();
    assert!(hive.check_spin_breaker(s_tid).is_ok());
}

#[test]
fn end_turn_anchor_protection_and_reopen_to_waiting_on_survives_reconcile() {
    let (hive, ts) = (make_test_hive(), now());
    let mk_a = |k: &str, r: &str, nm: &str, st: &str| hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,?,?,?,?,?,?)", args!(k, r, nm, st, ts, ts));
    let mk_t = |rid: i64, p: &str, ti: &str, q: &str, st: &str, a: i64, m: &str, tr: i64, out: &str, comp: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,outcome,completed_at,at,updated) values(?,?,?,?,'[\"vm\"]','normal',?,?,?,?,?,?,?,?)", args!(rid, p, ti, q, st, a, m, tr, out, comp, ts - 10_000, ts - 10_000));
    let (aid, interim) = (mk_a("antigravity", "worker", "Studio Lead", "working"), "Track A Studio TTS 714-utterance corpus verified; background timer waiting for GPU.");
    let train_tid = mk_t(0, "tts-lab", "Build & train Track A studio TTS", "Train Track A", "working", aid, "checklist", 1, interim, 0);
    hive.db.run("update agents set task_id=? where id=?", args!(train_tid, aid)); hive.with_evidence_mut(aid, |ev| ev.turn_started_at = ts - 1_000);
    let q_tid = mk_t(0, "tts-lab", "Explain how to type phrase", "how do i say it?", "done", aid, "checklist", 1, "Full phonetic answer.", ts);
    hive.db.run("update tasks set updated=? where id=?", args!(ts, q_tid));
    hive.last.lock().unwrap().insert(aid, json!({"done": true, "reply": "", "outcome": "Answered question; Track A training still running.", "_from_mcp_end_turn": true}).to_string());
    hive.after_turn(aid, train_tid, "completed", None);
    let r1 = hive.db.get("select status, outcome, completed_at from tasks where id=?", args!(train_tid)).unwrap();
    assert!(s(&r1["status"]) != "done" && r1["completed_at"].as_i64() == Some(0) && s(&r1["outcome"]) == interim);
    hive.db.run("update tasks set status='idle' where id=?", args!(train_tid)); hive.tick();
    let r1a = hive.db.get("select status, outcome from tasks where id=?", args!(train_tid)).unwrap();
    assert!(s(&r1a["status"]) != "done" && s(&r1a["outcome"]) == interim);
    let (lead_aid, sub_aid) = (mk_a("antigravity", "worker", "Project Lead", "working"), mk_a("antigravity", "subagent", "Backend Worker", "working"));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Ship v2','vm','{\"project\":\"demo\"}','direct',?)", args!(ts));
    let lead_root = mk_t(lead_req, "demo", "Ship v2", "Ship v2", "working", lead_aid, "direct", 0, "", 0);
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Build API','vm',?,'direct',?)", args!(json!({"parent_task_id": lead_root, "project": "demo"}).to_string(), ts));
    let (sub_tid, wait_ck) = (mk_t(sub_req, "demo", "Build API", "Build API", "working", sub_aid, "direct", 0, "", 0), mk_t(lead_req, "demo", "Ship API", "Ship v2", "waiting_on", lead_aid, "checklist", 0, "", 0));
    hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(sub_tid, json!([sub_tid]).to_string(), wait_ck));
    hive.last.lock().unwrap().insert(lead_aid, json!({"done": true, "reply": "", "outcome": "Delegated API track to subagent.", "_from_mcp_end_turn": true}).to_string());
    hive.after_turn(lead_aid, lead_root, "completed", None);
    let lr = hive.db.get("select status, outcome, completed_at from tasks where id=?", args!(lead_root)).unwrap();
    assert!(s(&lr["status"]) != "done" && lr["completed_at"].as_i64() == Some(0) && s(&lr["outcome"]).is_empty());
    let premature = mk_t(lead_req, "demo", "Rename mismatched identifiers", "Rename identifiers", "done", lead_aid, "checklist", 1, "Stale premature wrap-up", ts - 500);
    hive.db.run("update tasks set reviewed_at=? where id=?", args!(ts - 400, premature));
    assert!(hive.tool_inner("end_tasks", &json!({"task": premature, "done": false, "depends_on": [sub_tid], "why": "Track 1 running"}), lead_aid, lead_root).unwrap_err().contains("already done and immutable"));
    let r2 = hive.db.get("select status, completed_at, reviewed_at, outcome from tasks where id=?", args!(premature)).unwrap();
    assert_eq!((s(&r2["status"]).as_str(), r2["completed_at"].as_i64(), r2["reviewed_at"].as_i64(), s(&r2["outcome"]).as_str()), ("done", Some(ts - 500), Some(ts - 400), "Stale premature wrap-up"));
    hive.reconcile_statuses(); hive.tick();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(premature)).unwrap()["status"]), "done");
    assert!(hive.tool_inner("end_tasks", &json!({"task": premature, "done": false, "depends_on": [sub_tid], "outcome": "Track 1 running; Track 2 queued."}), lead_aid, lead_root).unwrap_err().contains("already done and immutable"));
    let r3 = hive.db.get("select status, completed_at, outcome from tasks where id=?", args!(premature)).unwrap();
    assert_eq!((s(&r3["status"]).as_str(), r3["completed_at"].as_i64(), s(&r3["outcome"]).as_str()), ("done", Some(ts - 500), "Stale premature wrap-up"));
}

#[test]
fn backlog_prevention_unmet_deps_same_project_auth_lead_priority_and_thread_safe_wakeup() {
    let (hive, ts) = (make_test_hive(), now());
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
    let mk_a = |k: &str, r: &str, nm: &str, st: &str, th: &str| hive.db.run("insert into agents(task_id,kind,role,name,status,thread,at,updated) values(0,?,?,?,?,?,?,?)", args!(k, r, nm, st, th, ts, ts));
    let mk_t = |rid: i64, p: &str, ti: &str, q: &str, st: &str, a: i64, m: &str, dep: i64, out: &str, comp: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,outcome,completed_at,at,updated) values(?,?,?,?,'[\"vm\"]','normal',?,?,?,?,?,?,?,?)", args!(rid, p, ti, q, st, a, m, dep, out, comp, ts, ts));
    hive.db.run("insert into projects(slug,title,path,node,updated) values('alpha','Alpha','/tmp/alpha','mac',?),('beta','Beta','/tmp/beta','mac',?)", args!(ts, ts));
    let aid = mk_a("antigravity", "worker", "Lead", "working", "");
    let prereq = mk_t(0, "alpha", "Prereq", "q", "working", aid, "direct", 0, "", 0);
    let (dep_d, dep_ck) = (mk_t(0, "alpha", "Deploy", "q", "working", aid, "direct", prereq, "", 0), mk_t(0, "alpha", "Publish", "q", "working", aid, "checklist", prereq, "", 0));
    assert!(hive.finish(aid, dep_d, &json!({"done": true, "outcome": "Staging verified", "outcome_html": "<div>Preview</div>"})));
    let dr = hive.db.get("select status, completed_at, outcome, outcome_html from tasks where id=?", args!(dep_d)).unwrap();
    assert_eq!((s(&dr["status"]).as_str(), dr["completed_at"].as_i64(), s(&dr["outcome"]).as_str(), s(&dr["outcome_html"]).as_str()), ("waiting_on", Some(0), "Staging verified", ""));
    let end_ck: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task": dep_ck, "done": true, "outcome": "Pkg built"}), aid, prereq).unwrap())).unwrap();
    assert_eq!((s(&end_ck["updated"][0]["status"]).as_str(), st_of(dep_ck).as_str(), hive.db.get("select completed_at from tasks where id=?", args!(dep_ck)).unwrap()["completed_at"].as_i64()), ("waiting_on", "waiting_on", Some(0)));
    hive.db.run("update tasks set status='done', completed_at=? where id=?", args!(ts, dep_ck));
    assert!(hive.tool_inner("end_tasks", &json!({"task": dep_ck, "done": false, "why": "Need confirmation", "need": "Confirm rollout", "outcome": "Rollout plan ready with staged checks and rollback.", "options": [{"label": "Proceed", "recommended": true}]}), aid, prereq).unwrap_err().contains("already done and immutable"));
    assert_eq!(hive.db.get("select status, completed_at from tasks where id=?", args!(dep_ck)).unwrap(), json!({"status": "done", "completed_at": ts}));
    let (ck_ready, ck_tgt) = (mk_t(0, "alpha", "Ready ck", "q", "idle", aid, "checklist", 0, "Shipped", ts), mk_t(0, "alpha", "Tgt ck", "q", "idle", aid, "checklist", 0, "Shipped", ts));
    let sreq = hive.db.run("insert into requests(text,node,context,status,at) values('Sub','vm',?,'direct',?)", args!(json!({"parent_task_id": prereq, "target_tasks": [ck_tgt]}).to_string(), ts));
    mk_t(sreq, "alpha", "Sub", "q", "working", 0, "direct", 0, "", 0); hive.reconcile_statuses();
    assert_eq!((st_of(ck_ready).as_str(), st_of(ck_tgt).as_str(), st_of(dep_d).as_str()), ("done", "idle", "waiting_on"));
    let old_l = mk_a("claude", "external", "antigravity:oldlead123", "idle", "");
    for i in 0..4 { mk_t(0, "beta", &format!("Done {i}"), "q", "done", old_l, "checklist", 0, "ok", ts - 8000); }
    let old_ck = mk_t(0, "beta", "Stale beta ck", "Ship fix", "open", old_l, "checklist", 0, "", 0);
    let live_e = mk_a("claude", "external", "antigravity:liveext456", "working", "");
    let live_t = mk_t(0, "beta", "Live ext", "Ship fix and build A and B", "working", live_e, "external", 0, "", 0);
    hive.db.run("update projects set lead_agent_id=? where slug='beta'", args!(old_l)); hive.db.run("update agents set task_id=? where id=?", args!(live_t, live_e));
    assert_eq!(super::project_lead::resolve_project_lead(&hive, "beta").map(|(a, _)| a), Some(live_e));
    hive.db.run("update agents set status='working' where id=?", args!(old_l)); hive.db.run("update projects set lead_agent_id=? where slug='beta'", args!(old_l));
    assert_eq!(super::project_lead::resolve_project_lead(&hive, "beta").map(|(a, _)| a), Some(old_l));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck_tgt, "done": true, "outcome": "Cross project"}), live_e, live_t).is_err());
    assert!(hive.tool_inner("end_tasks", &json!({"task": old_ck, "done": true, "outcome": "Reconciled in beta"}), live_e, live_t).is_ok() && st_of(old_ck) == "done");
    let old_ck2 = mk_t(0, "beta", "Superseded ck", "Ship fix", "open", old_l, "checklist", 0, "", 0);
    for i in 0..6 { mk_t(0, "beta", &format!("W {i}"), "q", "waiting_on", live_e, "checklist", 0, "", 0); }
    let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [{"title": "Build A", "quote": "Ship fix", "writes": ["src/a.rs"], "replaces": old_ck2}, {"title": "Build B", "quote": "build A and B", "writes": ["src/b.rs"], "after": 0}]}), live_e, live_t).unwrap())).unwrap();
    assert!(st_of(old_ck2) == "dropped" && added["warnings"].as_array().is_some_and(|w| w.iter().any(|x| s(x).contains("do not overlap"))) && s(&added["backlog_warning"]).contains("Backlog alert"));
    let sub_r: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title": "Sub", "prompt": "Check", "provider": "codex", "model": "gpt-6.2-sol", "effort": "low", "depends_on": [old_ck]}), live_e, live_t).unwrap())).unwrap();
    assert!(s(&sub_r["warning"]).contains("depends_on"));
    let lead_a = mk_a("codex", "worker", "Native Lead", "idle", "thr-keep-99");
    let (lead_r, open_ck) = (mk_t(0, "beta", "Lead root", "q", "done", lead_a, "direct", 0, "Done", ts), mk_t(0, "beta", "Next unblocked", "q", "open", lead_a, "checklist", 0, "", 0));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_r, lead_a)); hive.tick();
    let ag = hive.db.get("select status, thread from agents where id=?", args!(lead_a)).unwrap();
    assert!(s(&ag["status"]) == "working" && s(&ag["thread"]) == "thr-keep-99" && hive.db.get("select 1 from log where agent_id=? and task_id=? and who='hive-dependency'", args!(lead_a, open_ck)).is_some());
    hive.db.run("update agents set status='idle' where id=?", args!(lead_a)); hive.start_agent(open_ck);
    assert_eq!(s(&hive.db.get("select thread from agents where id=?", args!(lead_a)).unwrap()["thread"]), "thr-keep-99");
}

#[test]
fn completed_tasks_are_never_resurrected_by_handoffs_or_implicit_anchor_pause() {
    let (hive, ts) = (make_test_hive(), now());
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Lead','idle',?,?)", args!(ts, ts));
    let done_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Shipped feature','q','[\"vm\"]','normal','done',?,'direct','Feature verified and merged',?,?,?)", args!(aid, ts - 10_000, ts - 20_000, ts - 10_000));
    hive.db.run("update agents set task_id=? where id=?", args!(done_tid, aid));

    // 1. Subagent handoff / hive-dependency on a completed task wakes lead without resurrecting the done task.
    hive.message_task(done_tid, 0, "Subagent #99 finished its cleanup", "handoff").unwrap();
    let after_hf = hive.db.get("select status, completed_at from tasks where id=?", args!(done_tid)).unwrap();
    assert_eq!((s(&after_hf["status"]).as_str(), after_hf["completed_at"].as_i64()), ("done", Some(ts - 10_000)));

    // 2. Agentless completed task ignores non-owner status flip.
    let agentless_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Done standalone','q','[]','normal','done',NULL,'direct','Completed',?,?,?)", args!(ts - 5_000, ts - 6_000, ts - 5_000));
    hive.message_task(agentless_done, 0, "Background note", "hive").unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(agentless_done)).unwrap()["status"]), "done");

    // 3. Implicit session-anchor end_turn(done=false) never flips an already-done anchor task to needs/waiting_on or wipes completed_at.
    assert!(hive.finish(aid, done_tid, &json!({"done": false, "why": "Waiting on next owner prompt", "need": "Tell me what to work on next", "reply": "All set."})));
    let after_fin = hive.db.get("select status, completed_at, outcome from tasks where id=?", args!(done_tid)).unwrap();
    assert_eq!((s(&after_fin["status"]).as_str(), after_fin["completed_at"].as_i64(), s(&after_fin["outcome"]).as_str()), ("done", Some(ts - 10_000), "Feature verified and merged"));
}

#[test]
fn done_tasks_are_strictly_immutable_across_delivery_end_tasks_finish_and_scheduler_paths() {
    let (hive, ts) = (make_test_hive(), now());
    let done_ts = ts - 50_000;
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Lead','idle',?,?)", args!(done_ts, done_ts));
    let done_nat = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,outcome_html,outcome_diff,completed_at,reviewed_at,at,updated) values(0,'hive','Done native','q','[\"vm\"]','normal','done',?,'direct','Saved v1','<div>v1</div>','diff-v1',?,?,?,?)", args!(aid, done_ts, done_ts, done_ts - 1000, done_ts));
    hive.db.run("update agents set task_id=? where id=?", args!(done_nat, aid));
    // 1. Owner message to a done native task wakes the agent and logs the message while leaving the task row untouched.
    hive.message_task_with_followup(done_nat, 0, "Follow up on saved v1", "owner", done_nat).unwrap();
    let nat_row = hive.db.get("select status, completed_at, outcome, outcome_html, outcome_diff, reviewed_at from tasks where id=?", args!(done_nat)).unwrap();
    assert_eq!(nat_row, json!({"status": "done", "completed_at": done_ts, "outcome": "Saved v1", "outcome_html": "<div>v1</div>", "outcome_diff": "diff-v1", "reviewed_at": done_ts}));
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "working");
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text='Follow up on saved v1'", args!(done_nat)).is_some());
    // 2. Owner message to an agentless done task keeps status/outcome/completed_at/reviewed_at/updated untouched.
    let agentless = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,reviewed_at,at,updated) values(0,'hive','Done solo','q','[]','normal','done',NULL,'direct','Solo v1',?,?,?,?)", args!(done_ts, done_ts, done_ts - 1000, done_ts));
    hive.message_task(agentless, 0, "Also check another case", "owner").unwrap();
    assert_eq!(hive.db.get("select status, completed_at, outcome, reviewed_at, updated from tasks where id=?", args!(agentless)).unwrap(), json!({"status": "done", "completed_at": done_ts, "outcome": "Solo v1", "reviewed_at": done_ts, "updated": done_ts}));
    // 3. end_tasks refuses overwriting outcome/html/diff or reopening/parking a done task, while allowing keep_outcome/empty.
    let ck_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,outcome_html,outcome_diff,completed_at,at,updated) values(0,'hive','Done ck','q','[\"vm\"]','normal','done',?,'checklist','Ck v1','<p>v1</p>','d1',?,?,?)", args!(aid, done_ts, done_ts - 1000, done_ts));
    for bad in [
        json!({"task": ck_done, "done": true, "outcome": "Overwrite v2"}),
        json!({"task": ck_done, "done": true, "outcome_html": "<p>v2</p>"}),
        json!({"task": ck_done, "done": true, "outcome_diff": "d2"}),
        json!({"task": ck_done, "done": false, "status": "waiting_for_owner", "why": "w", "need": "n", "options": [{"label": "Go"}]}),
        json!({"task": ck_done, "done": false, "status": "blocked", "why": "w", "need": "n"}),
        json!({"task": ck_done, "done": false, "status": "parked"}),
        json!({"task": ck_done, "done": true, "outcome": "Ck v1", "follow_up": {"question": "Pick one?", "options": [{"label": "A"}, {"label": "B"}]}}),
    ] {
        assert!(hive.tool_inner("end_tasks", &bad, aid, done_nat).unwrap_err().contains("already done and immutable"), "expected rejection for {bad}");
    }
    let kept: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task": ck_done, "done": true, "keep_outcome": true, "outcome": "Ignored"}), aid, done_nat).unwrap())).unwrap();
    assert_eq!(kept["updated"][0]["kept_outcome"], json!(true));
    assert_eq!(hive.db.get("select status, completed_at, outcome, outcome_html, outcome_diff from tasks where id=?", args!(ck_done)).unwrap(), json!({"status": "done", "completed_at": done_ts, "outcome": "Ck v1", "outcome_html": "<p>v1</p>", "outcome_diff": "d1"}));
    // 4. waiting_for_owner -> done without outcome preserves saved outcome (including when controls_json is set).
    let wfo = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,controls_json,why,need,at,updated) values(0,'hive','Wait owner','q','[\"vm\"]','normal','needs',?,'checklist','Saved proposal','[{\"id\":\"c1\"}]','Pick','Confirm',?,?)", args!(aid, done_ts, done_ts));
    hive.tool_inner("end_tasks", &json!({"task": wfo, "done": true}), aid, done_nat).unwrap();
    assert_eq!(hive.db.get("select status, outcome, controls_json from tasks where id=?", args!(wfo)).unwrap(), json!({"status": "done", "outcome": "Saved proposal", "controls_json": "[{\"id\":\"c1\"}]"}));
    let wfo2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,controls_json,why,need,at,updated) values(0,'hive','Wait owner 2','q','[\"vm\"]','normal','needs',?,'direct','Saved proposal 2','[{\"id\":\"c2\"}]','Pick','Confirm',?,?)", args!(aid, done_ts, done_ts));
    assert!(hive.finish(aid, wfo2, &json!({"done": true})));
    assert_eq!(hive.db.get("select status, outcome, controls_json from tasks where id=?", args!(wfo2)).unwrap(), json!({"status": "done", "outcome": "Saved proposal 2", "controls_json": "[{\"id\":\"c2\"}]"}));
    // 5. finish, finish_done, mark_needs_gate, resume_task_with_retry, unblock_dependents, and tick never resurrect/overwrite done tasks.
    let open_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Open prereq','q','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, done_ts, done_ts));
    hive.db.run("update tasks set depends_on=? where id=?", args!(open_dep, done_nat));
    hive.finish(aid, done_nat, &json!({"done": false, "why": "Blocked", "need": "Wait"}));
    hive.finish(aid, done_nat, &json!({"done": true, "outcome": "Overwritten v2", "outcome_html": "<div>v2</div>", "outcome_diff": "diff-v2"}));
    hive.mark_needs_gate(aid, done_nat, "gate why", "gate need");
    assert!(hive.resume_task_with_retry(done_nat, true).unwrap_err().contains("already done and immutable"));
    hive.unblock_dependents(open_dep);
    hive.tick();
    assert_eq!(hive.db.get("select status, completed_at, outcome, outcome_html, outcome_diff from tasks where id=?", args!(done_nat)).unwrap(), json!({"status": "done", "completed_at": done_ts, "outcome": "Saved v1", "outcome_html": "<div>v1</div>", "outcome_diff": "diff-v1"}));
}
