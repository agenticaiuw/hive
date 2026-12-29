use super::*;
use crate::{db::Db, ops};
pub(super) fn make_test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
#[test]
fn threading_step_diffs_effects_retire_and_unique_screenshots() {
    let hive = make_test_hive();
    let nt_req = hive.db.run("insert into requests(text, node, context, status, at) values('Build multi-store release, open store portals, UI A, UI B','mac','{}','done',?)", args!(now()));
    let nt_tid = hive.add_task(nt_req, &json!({"title":"Session root","quote":"Build multi-store release, open store portals, UI A, UI B","nodes":["vm"],"mode":"direct"}));
    let nt_aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(nt_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(nt_aid, nt_tid));
    let evs = super::runner::StreamParser::default().parse(&json!({"event":"step_update","step_update":{"step_id":"s-1","step_type":"TOOL","state":"DONE","tool_info":{"name":"edit_file","parameters":{"Path":"/opt/hive/cloud/rules/mod.rs","Target":"old1\nold2","Replacement":"new1\nnew2\nnew3"},"output":"Made 1 replacement in /opt/hive/cloud/rules/mod.rs (+3/-2 lines)."}}}));
    assert!(evs.iter().any(|e| matches!(e, super::runner::Ev::Log("files", raw) if serde_json::from_str::<Value>(raw).map(|v| v["path"] == "/opt/hive/cloud/rules/mod.rs" && v["added"] == 3 && v["removed"] == 2).unwrap_or(false))));
    let add_t = |t: &str, q: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":t,"quote":q}), nt_aid, nt_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let f1_id = add_t("Build multi-store release", "Build multi-store release");
    hive.tool_inner("end_tasks", &json!({"task":f1_id,"done":false,"why":"Needs Apple sign-in","need":"Sign in to App Store Connect","options":[{"label":"Signed in — continue","recommended":true}]}), nt_aid, nt_tid).unwrap();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(f1_id)).unwrap()["status"], "needs");
    hive.message_task_with_followup(nt_tid, 0, "> Follow up on \"Build multi-store release\"\n\nGo ahead and start", "owner", f1_id).unwrap();
    let (f2_id, s1_id, s2_id) = (add_t("Open store portals in Safari", "Open store portals"), add_t("UI task A", "UI A"), add_t("UI task B", "UI B"));
    let f2_row = hive.db.get("select follows_up_id, thread_root_id from tasks where id=?", args!(f2_id)).unwrap();
    assert_eq!((hive.db.get("select status from tasks where id=?", args!(f1_id)).unwrap()["status"].as_str(), f2_row["follows_up_id"].as_i64(), f2_row["thread_root_id"].as_i64(), crate::db::catchup_view::task_outcome_payload(&hive, f2_id).unwrap()["thread_chain"].as_array().unwrap().len()), (Some("working"), Some(f1_id), Some(f1_id), 0));
    let fdir = hive.state.join("files");
    std::fs::create_dir_all(&fdir).unwrap();
    std::fs::write(fdir.join("proof-a.png"), b"\x89PNG\r\n\x1a\na").unwrap();
    std::fs::write(fdir.join("proof-b.png"), b"\x89PNG\r\n\x1a\nb").unwrap();
    assert!(hive.tool_inner("end_tasks", &json!({"task":s1_id,"done":true,"outcome":"Done\n![Broken](/api/files/staging_qa_52bd6c8/01_qr_popup.png)"}), nt_aid, nt_tid).unwrap_err().contains("Broken file reference"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":s1_id,"done":true,"outcome":"Done\n![Missing](/api/files/999999)"}), nt_aid, nt_tid).unwrap_err().contains("Broken file reference"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":s1_id,"done":true,"outcome":"Done\n![Local](/tmp/never-uploaded.png)"}), nt_aid, nt_tid).unwrap_err().contains("was not uploaded to Hive"));
    hive.tool_inner("end_tasks", &json!({"task":s1_id,"done":true,"outcome":"Done (example syntax `![x](/api/files/fake.png)` ignored)\n![A](/api/files/proof-a.png)"}), nt_aid, nt_tid).unwrap();
    assert!(hive.tool_inner("end_tasks", &json!({"task":s2_id,"done":true,"outcome":"Done\n![B](/api/files/proof-a.png)"}), nt_aid, nt_tid).unwrap_err().contains("Duplicate visual proof"));
    hive.tool_inner("end_tasks", &json!({"task":s2_id,"done":true,"outcome":"Done\n![B](/api/files/proof-b.png)"}), nt_aid, nt_tid).unwrap();
    let _ = std::fs::remove_file(fdir.join("proof-a.png")); let _ = std::fs::remove_file(fdir.join("proof-b.png"));
    assert_eq!((hive_protocol::rules::classify_tool_effect("mac_shell", &json!({"command": "trash /tmp/foo"})), hive_protocol::rules::classify_tool_effect("mac_shell", &json!({"command": "rm -rf ~/Documents"}))), (hive_protocol::rules::EffectClass::ReversibleLocal, hive_protocol::rules::EffectClass::IrreversibleDestructive));
    hive.drop_task(f1_id); assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(f1_id)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(f2_id)).unwrap()["status"])), ("dropped".into(), "dropped".into()));
}
#[test]
fn message_queue_queues_while_working_cancels_and_drains_on_finish() {
    let hive = make_test_hive();
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Build app','mac','{}','done',?)", args!(now()));
    let tid = hive.add_task(req_id, &json!({"title":"Build app","quote":"Build app","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Build app','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));
    let (q1, q2) = (hive.queue_owner_message(tid, "Also update tests", 0).unwrap(), hive.queue_owner_message(tid, "And check dark mode", 0).unwrap());
    assert_eq!((&q1["queued"], &q2["queued"], hive.list_queued_messages(tid).len(), hive.cancel_queued_message(tid, q2["id"].as_i64().unwrap()).unwrap()["queued_messages"].as_array().unwrap().len()), (&json!(true), &json!(true), 2, 1));
    assert!(hive.finish(aid, tid, &json!({"done": true, "outcome": "Finished phase 1", "reply": "Done"})) && hive.list_queued_messages(tid).is_empty() && hive.db.all("select who, text from log where task_id=? order by id asc", args!(tid)).iter().any(|r| s(&r["who"]) == "owner" && s(&r["text"]).contains("Also update tests")) && hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"] == "working");
}
#[test]
fn ask_owner_and_rule_scope_guard_behavior() {
    let hive = make_test_hive(); assert!(super::tool_schema::worker(&[]).iter().any(|t| t["name"] == "ask_owner"));
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Build demo','mac',?,'done',?)", args!(json!({"folder":"/Users/you/demo_project"}).to_string(), now()));
    let tid = hive.add_task(req_id, &json!({"title":"Build demo","quote":"Build demo","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Build demo','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));
    assert!(s(&hive.tool_inner("add_rule", &json!({"text":"Bind Cmd+K to open search","quote":"make Cmd+K a global shortcut here","scope":""}), aid, tid).unwrap()).contains("Scoped to project:demo_project") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!("project:demo_project"));
    assert!(!s(&hive.tool_inner("add_rule", &json!({"text":"Keep code minimal","quote":"minimal code","scope":"","owner_confirmed_global":true}), aid, tid).unwrap()).contains("Scoped to ") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!("") && !s(&hive.tool_inner("add_rule", &json!({"text":"Never mock DB in tests","quote":"apply across all projects","scope":""}), aid, tid).unwrap()).contains("Scoped to ") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!(""));
    assert!(hive.tool_inner("ask_owner", &json!({"question":"","grounded_in":"checked","options":[{"label":"A"}]}), aid, tid).is_err() && hive.tool_inner("ask_owner", &json!({"question":"Which?","grounded_in":"checked","options":[{"label":"1"},{"label":"2"},{"label":"3"},{"label":"4"},{"label":"5"}]}), aid, tid).is_err());
    hive.evidence.lock().unwrap().entry(aid).or_default().needs_add_task = Some("ambiguous prompt".into());
    assert!(s(&hive.tool_inner("ask_owner", &json!({"question":"Use SQLite or Postgres?","grounded_in":"Checked Cargo.toml; rusqlite already bundled","options":[{"label":"SQLite","detail":"Zero setup","tradeoff":"Single-node","recommended":true},{"label":"Postgres","tradeoff":"Needs service"}]}), aid, tid).unwrap()).contains("Paused and presented options"));
    let (trow, cl) = (hive.db.get("select status, why, need from tasks where id=?", args!(tid)).unwrap(), crate::ops::open_clarify_for(&hive, tid));
    assert_eq!((&trow["status"], &trow["why"], &trow["need"], &cl["question"], &cl["options"][0]["detail"], &cl["options"][1]["detail"]), (&json!("needs"), &json!("Checked Cargo.toml; rusqlite already bundled"), &json!("Use SQLite or Postgres?"), &json!("Use SQLite or Postgres?"), &json!("Zero setup — Single-node"), &json!("Needs service")));
    hive.after_turn(aid, tid, "completed", None); assert!(hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"] == json!("needs") && hive.db.get("select 1 from log where task_id=? and who='gate' and text='done:false recheck'", args!(tid)).is_none());
}
#[test]
fn conditional_prompt_composer_and_always_on_roi_guards() {
    let hive = make_test_hive();
    let (win, mac, vm) = (hive.prompt_for("worker", &["windows".into()]), hive.prompt_for("worker", &["mac".into()]), hive.prompt_for("worker", &["vm".into()]));
    assert!(win.contains("windows_shell") && win.contains("windows_input") && ["mac_shell", "mac_input", "macOS", "Touch ID", "mac_take_over"].iter().all(|t| !win.contains(t)) && mac.contains("mac_shell") && mac.contains("list_apps") && !mac.contains("windows_shell") && ["mac_shell", "windows_shell", "phone_*", "browser_*", "list_apps"].iter().all(|t| !vm.contains(t)));
    assert!(!hive.prompt_for("orchestrator", &["vm".into()]).contains("life_coach(") && planner::WORKER.len() < 4500 && planner::PLANNER.len() < 3000 && STALL_MS == 25 * 60_000);
    let (t_wrk, ext_a) = (hive.add_task(0, &json!({"title":"Long build","project":"demo","nodes":["vm"]})), hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','claude:s1','working',1,1)", &[]));
    let t_ext = hive.add_task(0, &json!({"title":"Ext session","mode":"external","agent":"claude:s1"})); hive.db.run("update tasks set agent_id=? where id=?", args!(ext_a, t_ext));
    let (mnode, mark_done) = (format!("monitor:#{t_wrk}"), |n: &str| { hive.db.run("update requests set status='planned' where node=?", args!(n)); });
    assert!(hive.maybe_schedule_monitor(t_wrk, "stall", "s1") && !hive.maybe_schedule_monitor(t_wrk, "stall", "dup"));
    mark_done(&mnode); hive.db.run("update tasks set updated=? where id=?", args!(now() + 5000, t_wrk)); assert!(!hive.maybe_schedule_monitor(t_wrk, "stall", "within 25m"));
    hive.monitors.lock().unwrap().get_mut(&t_wrk).unwrap().0 = now() - STALL_MS - 1000; assert!(hive.maybe_schedule_monitor(t_wrk, "stall", "s2"));
    mark_done(&mnode); hive.db.run("update tasks set updated=? where id=?", args!(now() + 9000, t_wrk)); hive.monitors.lock().unwrap().get_mut(&t_wrk).unwrap().0 = now() - STALL_MS - 1000;
    assert!(!hive.maybe_schedule_monitor(t_wrk, "stall", "cap2") && !hive.maybe_schedule_monitor(t_ext, "needs", "ext") && hive.maybe_schedule_monitor(t_wrk, "needs", "Needs API token"));
    mark_done(&mnode); assert!(!hive.maybe_schedule_monitor(t_wrk, "needs", "Needs API token") && !hive.maybe_schedule_monitor(t_wrk, "needs", "Other within 60m"));
    hive.db.run("update requests set at=? where node=?", args!(now() - 65 * 60_000, &mnode));
    assert!(!hive.maybe_schedule_monitor(t_wrk, "needs", "Needs API token") && hive.maybe_schedule_monitor(t_wrk, "needs", "New blocker after 60m"));
    hive.db.run("insert into projects(slug,title,summary,status,updated) values('other-proj','Other','Unrelated secret summary','active',1)", &[]);
    hive.db.run("insert into requests(at,node,agent,text,reply,status) values(1,'mac','','Unrelated owner chat','Unrelated reply','planned')", &[]);
    for i in 0..25 { hive.log(1, t_wrk, 0, "progress", &format!("step-{i}")); }
    let mon_in = hive.planner_input(&json!({"id":999,"node":&mnode,"text":"Check task","context":"{}"}));
    assert!(mon_in.contains("Long build") && mon_in.contains("step-24") && !mon_in.contains("step-0\n") && !mon_in.contains("Unrelated secret summary") && !mon_in.contains("Unrelated owner chat"));
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('m1','mac','Mac','','[]',?,'1')", args!(now()));
    crate::db::manager::save_index_life_config(&hive, &json!({"enabled":true,"effort":"xhigh","model":"heavy-xhigh","cooldown_mins":360,"last_run_at":now() - 400 * 60_000})).unwrap();
    let _ = crate::ops::put_object(&hive, &json!({"kind":"calendar_sync","scope":"apple","title":"Cal","data":{}})); assert!(hive.maybe_run_continuous_index().is_none());
    let _ = crate::ops::put_object(&hive, &json!({"kind":"note","scope":"","title":"Fresh user note","data":{"text":"hi"}}));
    let ctid = hive.maybe_run_continuous_index().expect("fresh note past 6h triggers low-effort sync");
    assert_eq!(s(&hive.db.get("select effort from tasks where id=?", args!(ctid)).unwrap()["effort"]), "low");
    hive.drop_task(ctid); hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'continuous','','sync','{}','direct')", args!(now()));
    assert!(!hive.bg_budget_ok("continuous", 2) && hive.maybe_run_continuous_index().is_none());
    let hive_loc = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:1".into());
    let (r, t1, t2) = (hive_loc.db.run("insert into requests(at,node,agent,text,status) values(1,'mac','','two','planned')", &[]), hive_loc.add_task(1, &json!({"title":"A"})), hive_loc.add_task(1, &json!({"title":"B"})));
    assert!(r == 1 && hive_loc.finish(1, t1, &json!({"done":true,"outcome":"ok"})) && hive_loc.finish(2, t2, &json!({"done":true,"outcome":"ok"})) && hive_loc.db.get("select 1 from requests where node like 'monitor:#%'", &[]).is_none());
}
#[test]
fn external_task_with_remote_folder_skips_local_vm_bloat_and_check_cmd_gates() {
    let root = std::env::temp_dir().join(format!("hive-remote-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("opt_hive");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    std::fs::write(repo.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    // Server host's local project directory has > 300 uncommitted source lines (exceeding anti-bloat threshold).
    std::fs::write(repo.join("src/bloated.rs"), "pub fn b() {}\n".repeat(400)).unwrap();
    let hive = Hive::new(Db::open(":memory:"), root.join("state"), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    // Also register a failing Stop check_cmd rule to verify remote external folders skip host check_cmd too.
    hive.db.run("insert into rules(scope, text, quote, active, check_cmd, at) values('','Always pass','q',1,'exit 1',?)", args!(now()));
    // Local external task (whose folder exists locally) is still gated by the host repo.
    let loc_req = hive.db.run("insert into requests(text, node, context, status, at) values('Local work','mac',?,'done',?)", args!(json!({"folder": repo.to_string_lossy()}).to_string(), now()));
    let loc_tid = hive.add_task(loc_req, &json!({"title":"Local ext","quote":"Local work","nodes":["hive"],"project":"hive","mode":"external","agent":"claude:local-1"}));
    assert!(hive.end_task(loc_tid, &json!({"done": true, "outcome": "Done locally"})).is_err());
    // External task whose ctx["folder"] does not exist on the server host skips VM disk bloat + check_cmd gates and succeeds!
    let rem_req = hive.db.run("insert into requests(text, node, context, status, at) values('Remote work','mac',?,'done',?)", args!(json!({"folder":"/nonexistent/remote/mac/hive"}).to_string(), now()));
    let rem_tid = hive.add_task(rem_req, &json!({"title":"Remote ext","quote":"Remote work","nodes":["hive"],"project":"hive","mode":"external","agent":"antigravity:remote-1"}));
    hive.end_task(rem_tid, &json!({"done": true, "outcome": "Verified on remote Mac"})).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(rem_tid)).unwrap()["status"]), "done");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn direct_exec_approval_runs_bound_script_without_waking_agent() {
    let hive = make_test_hive();
    hive.db.run(
        "insert into nodes(id,kind,name,notes,tools,seen,version) values('mac-direct','mac','Mac','','[{\"name\":\"mac_shell\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}}}]',?,'1')",
        args!(now()),
    );
    let tid = hive.add_task(0, &json!({"title":"Reinstall Hive","mode":"external","agent":"antigravity:direct-sess"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();

    // 1. Standalone restart_hive script executes immediately on Approve once without sending a new prompt to the agent.
    let cmd = "cd ~/hive && HIVE_APPROVE_RESTART=1 sh automation/desktop/package.sh mac-install target/Hive.app /Applications/Hive.app";
    let err = hive.tool_inner("mac_shell", &json!({"command": cmd, "timeout": 60}), aid, tid).unwrap_err();
    assert!(err.contains("Blocked one-way door") && err.contains("execute this exact command directly"), "got: {err}");
    let apr_id = err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let pending = ops::list_approvals(&hive, "pending");
    let item = pending.iter().find(|a| a["id"] == apr_id).expect("pending approval");
    assert_eq!((item["direct_exec"].clone(), item["direct_exec_silent"].clone()), (json!(true), json!(true)));
    assert!(item.get("exec_json").is_none(), "exec_json must not leak on list_approvals");

    let dec = ops::decide_approval(&hive, &apr_id, &json!({"action":"approve"})).unwrap();
    assert_eq!((dec["status"].clone(), dec["direct_exec"].clone(), dec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(true)));
    let call = hive.wait_until(3000, || {
        hive.db.get("select id, args from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("direct approval must dispatch mac_shell call immediately");
    let call_args: Value = serde_json::from_str(&s(&call["args"])).unwrap_or(json!({}));
    assert_eq!(s(&call_args["command"]), cmd);
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"Installed notarized /Applications/Hive.app"}).to_string(), call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from log where task_id=? and who='hive' and text like '%Direct approval completed%' and text like '%Installed notarized /Applications/Hive.app%'", args!(tid))
        }).is_some(),
        "direct execution result must be logged to task"
    );
    let inbox = hive.db.all("select text from messages where to_agent=? and kind='inbox'", args!(aid));
    assert!(inbox.is_empty(), "silent direct script approval must NOT wake agent with a redundant prompt, got: {inbox:?}");
    assert!(!ops::consume_approval(&hive, &apr_id, tid, &Hive::one_way_hash("mac_shell", &json!({"command": cmd, "timeout": 60}))), "direct-executed approval cannot be replayed");

    // 2. Non-silent mid-task shell script still executes directly on click, then informs agent of the completed result (no re-run needed).
    let rm_cmd = "rm -rf ~/old-build";
    let rm_err = hive.tool_inner("mac_shell", &json!({"command": rm_cmd, "timeout": 30}), aid, tid).unwrap_err();
    let rm_apr = rm_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let rm_dec = ops::decide_approval(&hive, &rm_apr, &json!({"action":"approve"})).unwrap();
    assert_eq!((rm_dec["status"].clone(), rm_dec["direct_exec"].clone(), rm_dec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(false)));
    let rm_call = hive.wait_until(3000, || {
        hive.db.get("select id, args from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("mid-task shell approval must dispatch mac_shell directly");
    assert_eq!(s(&serde_json::from_str::<Value>(&s(&rm_call["args"])).unwrap_or(json!({}))["command"]), rm_cmd);
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"exit 0"}).to_string(), rm_call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from messages where to_agent=? and kind='inbox' and text like '%already executed it directly%'", args!(aid))
        }).is_some(),
        "non-silent direct exec must inform agent of already-executed output"
    );

    // 3. Failed silent direct script DOES wake agent with the failure output so errors are never swallowed.
    let fail_cmd = "cd ~/hive && HIVE_APPROVE_RESTART=1 sh automation/desktop/package.sh mac-install target/Missing.app /Applications/Hive.app";
    let fail_err = hive.tool_inner("mac_shell", &json!({"command": fail_cmd, "timeout": 30}), aid, tid).unwrap_err();
    let fail_apr = fail_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    ops::decide_approval(&hive, &fail_apr, &json!({"action":"approve"})).unwrap();
    let fail_call = hive.wait_until(3000, || {
        hive.db.get("select id, args from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("failed direct approval must dispatch call");
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"error":"Missing bundle: target/Missing.app"}).to_string(), fail_call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from messages where to_agent=? and kind='inbox' and text like '%ran it directly, but it failed%'", args!(aid))
        }).is_some(),
        "failed silent direct exec must notify agent so recovery can happen"
    );

    // 4. Owner Workspace edits survive agent task_view refreshes and double-quoted numeric keys are auto-repaired.
    let wt = hive.add_task(0, &json!({"title":"Wellness Grant","quote":"grant","nodes":["vm"]}));
    ops::set_task_view(&hive, wt, "<div>v1</div>", &json!({"answers":{"3982":"Initial","3997":"Old"}})).unwrap();
    ops::task_state(&hive, wt, &json!({"answers":{"3997":"Owner wrote this essay","3998":"Second essay"}})).unwrap();
    ops::set_task_view(&hive, wt, "<div>v2 taller</div>", &json!({"answers":{"\"3982\"":"Initial","\"3997\"":"Stale agent copy"}})).unwrap();
    let st: Value = serde_json::from_str(&s(&hive.db.get("select view_state from tasks where id=?", args!(wt)).unwrap()["view_state"])).unwrap();
    assert_eq!(st["answers"]["3982"], "Initial", "double-quoted numeric key must be unwrapped");
    assert_eq!(st["answers"]["3997"], "Owner wrote this essay", "owner edit must never be overwritten by agent task_view");
    assert_eq!(st["answers"]["3998"], "Second essay", "new owner key must survive agent task_view");
    assert!(st["answers"].get("\"3982\"").is_none());

    // 5. Permission-gated rename_session shows old -> new and executes silently on Approve once; derive_session_title strips dictation fillers.
    assert_eq!(hive_protocol::derive_session_title("Just for these things like repair agent to Demo Music", ""), "Repair agent to Demo Music");
    assert_eq!(hive_protocol::derive_session_title("Also, can you fix the photo drag bug in chat?", ""), "Fix the photo drag bug in chat");
    let rt = hive.add_task(0, &json!({"title":"Life Coach Lookup: club_campus","mode":"external","agent":"antigravity:rename-sess"}));
    let raid = hive.db.get("select agent_id from tasks where id=?", args!(rt)).unwrap()["agent_id"].as_i64().unwrap();
    let rerr = hive.tool_inner("rename_session", &json!({"title":"Wellness Grant Editor","reason":"Session pivoted from lookup to full grant application"}), raid, rt).unwrap_err();
    assert!(rerr.contains("Life Coach Lookup: club_campus") && rerr.contains("Wellness Grant Editor"), "got: {rerr}");
    let rapr = rerr.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let rdec = ops::decide_approval(&hive, &rapr, &json!({"action":"approve"})).unwrap();
    assert_eq!((rdec["status"].clone(), rdec["direct_exec"].clone(), rdec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(true)));
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select title from tasks where id=? and title='Wellness Grant Editor'", args!(rt))
        }).is_some(),
        "approved rename_session must update task title directly"
    );
    assert!(hive.db.all("select id from messages where to_agent=? and kind='inbox'", args!(raid)).is_empty(), "approved rename_session must not wake agent");

    // 6. Workers can bind a created/active folder as the session's project workspace via set_project_workspace without manual owner folder picking.
    let wt = hive.add_task(0, &json!({"title":"Sample desktop utility","mode":"direct"}));
    let waid = hive.db.get("select agent_id from tasks where id=?", args!(wt)).unwrap()["agent_id"].as_i64().unwrap_or(0);
    let wres = hive.tool_inner("set_project_workspace", &json!({"path":"/Users/you/demo-app","title":"Demo App","node":"mac","summary":"Desktop utility"}), waid, wt).unwrap();
    let wj: Value = serde_json::from_str(wres.as_str().unwrap()).unwrap();
    assert_eq!((wj["ok"].clone(), wj["project"].clone(), wj["title"].clone(), wj["path"].clone()), (json!(true), json!("demo-app"), json!("demo-app"), json!("/Users/you/demo-app")));
    let trow = hive.db.get("select project from tasks where id=?", args!(wt)).unwrap();
    assert_eq!(trow["project"], "demo-app");
    let prow = hive.db.get("select slug, title, path, node from projects where slug='demo-app'", &[]).unwrap();
    assert_eq!((prow["title"].clone(), prow["path"].clone(), prow["node"].clone()), (json!("demo-app"), json!("/Users/you/demo-app"), json!("mac")));
}

#[test]
fn session_naming_outbound_grants_and_native_task_gates() {
    let hive = make_test_hive();
    // 7. Initial session naming refines raw spoken prompt fragments once via report_progress without allowing silent renames afterward; negative guardrails inject on start and resumed follow-ups.
    assert_eq!(
        hive_protocol::derive_session_title("I need to be able to um like send the same announcement to Discord", ""),
        "Send the same announcement to Discord"
    );
    let spoken = hive.start_direct_session(&json!({"prompt":"I need to be able to um like send the same announcement to our email group","node":"mac"})).unwrap();
    let stid = spoken["id"].as_i64().unwrap();
    let said = hive.db.get("select agent_id from tasks where id=?", args!(stid)).unwrap()["agent_id"].as_i64().unwrap_or(0);
    let _ = hive.tool_inner("report_progress", &json!({"phase":"plan","summary":"Reviewing announcement","session_title":"Team Announcement Email"}), said, stid).unwrap();
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(stid)).unwrap()["title"]), "Team Announcement Email");
    let _ = hive.tool_inner("report_progress", &json!({"phase":"working","summary":"Continuing","session_title":"Silent Overwrite Attempt"}), said, stid).unwrap();
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(stid)).unwrap()["title"]), "Team Announcement Email");
    let no_write = ops::add_rule(&hive, "For any communication on the owner's behalf, give feedback only. Never compose or rewrite even one sentence in emails or announcements.", "never write a single sentence for me", "").unwrap();
    assert_eq!(s(&hive.db.get("select enforcement_mode from rules where id=?", args!(no_write)).unwrap()["enforcement_mode"]), "negative_guardrail");
    let stask = hive.db.get("select * from tasks where id=?", args!(stid)).unwrap();

    // 8. Approving an outbound preview grants a short-lived task+host execution token so subsequent Send clicks on the same site do not double-gate, while other hosts/tasks remain gated.
    let portal_tid = hive.add_task(0, &json!({"title":"Portal Message","nodes":["browser"]}));
    let portal_aid = hive.db.get("select agent_id from tasks where id=?", args!(portal_tid)).unwrap()["agent_id"].as_i64().unwrap_or(1);
    let portal_req = hive.tool_inner("request_help", &json!({
        "kind": "approval",
        "text": "Send 2 portal messages",
        "preview": "To: Dr. Smith\nSubject: Refill\nBody: Hi, checking in.",
        "target_app": "Safari",
        "target_url": "https://portal.example.edu/messages/compose"
    }), portal_aid, portal_tid).unwrap();
    let portal_apr_id = s(&portal_req).split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    assert!(!hive.has_recent_outbound_grant(portal_tid, "Safari", "https://portal.example.edu/messages/compose"), "pending approval must NOT grant outbound execution");
    ops::decide_approval(&hive, &portal_apr_id, &json!({"action":"approve"})).unwrap();
    assert!(hive.has_recent_outbound_grant(portal_tid, "Safari", "https://portal.example.edu/messages/reply/2"), "same task + same host must be covered by outbound execution grant");
    assert!(!hive.has_recent_outbound_grant(portal_tid, "Safari", "https://creators.spotify.com/pod/1"), "different host must still require approval");
    assert!(!hive.has_recent_outbound_grant(stid, "Safari", "https://portal.example.edu/messages/compose"), "different task must still require approval");
    hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":88}), "Portal\nhttps://portal.example.edu/messages/compose\nBody text\nElements:\n[5] button \"Send\"\n");
    let click_res = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":88,"i":5}), portal_aid, portal_tid);
    assert!(click_res.as_ref().err().is_none_or(|e| !e.contains("Blocked one-way door")), "approved outbound preview must prevent double-gating on same-host Send click: {click_res:?}");
    let inst = hive.instructions(&stask);
    assert!(inst.contains(&format!("- R{no_write} ")), "instructions must include negative guardrail R{no_write}");
    let followup_injected = hive.with_followup_rules(&stask, "Old system prompt without communication rule", "let me edit in workspace and suggest email newsletter formatting");
    assert!(followup_injected.contains(&format!("- R{no_write} ")), "resumed follow-up turn must inject missing negative guardrail: {followup_injected}");
    let followup_already = hive.with_followup_rules(&stask, &inst, "continue");
    assert_eq!(followup_already, "continue", "resumed turn must not duplicate rules already present in session input");

    // 9. Browser screenshot refusal recovered by browser_js/browser_read clears last_failed; get_rules works on native workers;
    //    Antigravity invoke_subagent emits subagent logs; bidirectional folder matching loads child-folder rules; Manager handles JSON-string data/draft.
    hive.record_evidence(portal_aid, false, "", Some("browser_screenshot: This window is fullscreen in another Space.".into()));
    assert!(hive.evidence.lock().unwrap().get(&portal_aid).unwrap().last_failed.is_some());
    hive.record_evidence(portal_aid, false, "browser_js", None);
    assert!(hive.evidence.lock().unwrap().get(&portal_aid).unwrap().last_failed.is_none(), "browser_js must clear fullscreen browser_screenshot failure");

    let got_rules = hive.tool_inner("get_rules", &json!({"query":"never compose"}), said, stid).unwrap();
    assert!(s(&got_rules).contains(&format!("R{no_write}")), "native worker get_rules must return matching active rules: {got_rules}");

    let mut sp = runner::StreamParser::default();
    let agy_evs = sp.parse(&json!({
        "event": "step_update",
        "step_update": {
            "state": "RUNNING",
            "step_type": "invoke_subagent",
            "arguments": {"Role": "UX Auditor", "Prompt": "Inspect all surfaces"},
            "result": {"conversation_id": "conv-sub-42"}
        }
    }));
    assert!(agy_evs.iter().any(|e| matches!(e, runner::Ev::Log("subagent", t) if t.contains("conv-sub-42") && t.contains("UX Auditor"))), "Antigravity invoke_subagent must emit subagent log: {agy_evs:?}");

    assert!(hive_protocol::folder_matches("/Users/you/workspace", "/Users/you/workspace/sub"), "repo root must match child-folder rules");
    assert!(!hive_protocol::folder_matches("/Users/you/workspace", "/Users/you/other"), "sibling folders must stay isolated");

    let mgr_applied = crate::db::manager::apply_manager_plan(&hive, &json!({
        "synthesize_memories": [], "archive_memory": [], "consolidate_objects": [], "retire_dup_rules": [], "decisions": [], "advisories": [], "index_gaps": [],
        "upsert_action_defaults": [{"domain":"travel","title":"String JSON default","data":"{\"seat\":\"window\"}","reason":"strict schema test","confidence":0.95}],
        "propose_opportunities": [{"domain":"club","title":"Ignored opportunity","action_kind":"note","priority":50,"rationale":"test","why_now":"now","draft":"{\"body\":\"hello\"}","confidence":0.92}],
        "compiled_personal_brief": ""
    }));
    assert_eq!((mgr_applied["upserted_defaults"].as_u64(), hive.db.get("select count(*) as n from objects where kind='opportunity'", &[]).unwrap()["n"].as_i64()), (Some(1), Some(0)));

    // 10. Read-only task (edited == false) in a dirty bloated git repo must NOT be blocked by bloat_report_from / diff_needs_review_from.
    let dirty_dir = std::env::temp_dir().join(format!("hive-readonly-dirty-{}", now()));
    std::fs::create_dir_all(&dirty_dir).unwrap();
    let git_in = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&dirty_dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    };
    git_in(&["init", "-q"]);
    git_in(&["config", "user.email", "test@example.com"]);
    git_in(&["config", "user.name", "Test"]);
    std::fs::write(dirty_dir.join("base.txt"), "hello\n").unwrap();
    git_in(&["add", "base.txt"]);
    git_in(&["commit", "-q", "-m", "init"]);
    let huge = (0..1200).map(|i| format!("pub fn line_{i}() -> i32 {{ {i} }}\n")).collect::<String>();
    std::fs::write(dirty_dir.join("concurrent_worker.rs"), huge).unwrap();
    git_in(&["add", "concurrent_worker.rs"]);
    let ro_req = hive.db.run("insert into requests(text, node, context, status, at) values('Audit codebase','mac',?,'done',?)",
        args!(json!({"folder": dirty_dir.to_string_lossy()}).to_string(), now()));
    let ro_tid = hive.add_task(ro_req, &json!({"title":"Read-only audit","quote":"Audit codebase","nodes":["vm"]}));
    let ro_aid = 999i64;
    {
        let mut ev = hive.evidence.lock().unwrap();
        let e = ev.entry(ro_aid).or_default();
        e.had_baseline_diff = true;
        e.ever_edited = false;
        e.edited = false;
    }
    let gate_res = hive.check_completion_gates(ro_aid, ro_tid, &json!({"done": true, "outcome": "Audited codebase across modules: verified auth and storage paths match spec, no action required."}));
    assert!(gate_res.is_ok(), "read-only task (edited=false) in dirty repo must not be blocked by anti-bloat/diff gates: {gate_res:?}");

    // 10b. Non-code / read-only task (ever_edited == false) must NOT be blocked when another concurrent agent commits large changes in the shared checkout.
    let base_sha = String::from_utf8_lossy(&std::process::Command::new("git").args(["-C", &dirty_dir.to_string_lossy(), "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
    git_in(&["commit", "-q", "-m", "concurrent agent commit"]);
    {
        let mut ev = hive.evidence.lock().unwrap();
        let e = ev.entry(ro_aid).or_default();
        e.base_head = Some(base_sha);
        e.had_baseline_diff = false;
        e.ever_edited = false;
        e.edited = false;
    }
    let concurrent_res = hive.check_completion_gates(ro_aid, ro_tid, &json!({"done": true, "outcome": "Audited codebase modules cleanly with zero edits required; verified invariants, no action required."}));
    std::fs::remove_dir_all(&dirty_dir).ok();
    assert!(concurrent_res.is_ok(), "non-code/read-only task must not be blocked by unrelated concurrent commit: {concurrent_res:?}");

    // 11. Native worker add_tasks/end_tasks/add_rule schema + checklist parity + completion gate + untruncated long owner messages.
    let wnames: Vec<String> = super::tool_schema::worker(&[]).into_iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    for ok_n in ["add_tasks", "end_tasks", "add_rule", "handoff"] { assert!(wnames.iter().any(|n| n == ok_n), "missing {ok_n}"); }
    for old_n in ["add_task", "end_task", "rule", "hand_off"] { assert!(!wnames.iter().any(|n| n == old_n), "stale {old_n}"); }
    let nt_req = hive.db.run("insert into requests(text, node, context, status, at) values('Multi-ask prompt: fix tasks, no default dropdown, fix left sidebar','mac','{}','done',?)", args!(now()));
    let nt_tid = hive.add_task(nt_req, &json!({"title":"Session root","quote":"Multi-ask prompt: fix tasks, no default dropdown, fix left sidebar","nodes":["vm"],"mode":"direct"}));
    let nt_aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(nt_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(nt_aid, nt_tid));
    assert!(hive.tool_inner("add_rule", &json!({"text":"Use canonical names","quote":"clean names","scope":""}), nt_aid, nt_tid).unwrap().as_str().unwrap().starts_with("Saved as R"));
    for dead in ["add_task", "end_task", "rule"] { assert!(hive.tool_inner(dead, &json!({}), nt_aid, nt_tid).is_err(), "legacy {dead} must fail"); }
    let added_raw = hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Fix Tasks panel","quote":"fix tasks"},{"title":"Fix dropdowns","quote":"no default dropdown","after":0}]}), nt_aid, nt_tid).unwrap();
    let added: Value = serde_json::from_str(&s(&added_raw)).unwrap();
    let (c1, c2) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap());
    assert!(c1 > 0 && c2 > 0 && c1 != c2 && added["tasks"][0]["status"] == "working" && added["tasks"][1]["status"] == "open" && added["tasks"][1]["depends_on"] == json!([c1]));
    let blocked = hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Trying to finish early."}));
    assert!(blocked.is_err() && blocked.unwrap_err().0 == "unfinished session tasks");
    hive.tool_inner("end_tasks", &json!({"task":c1,"done":true,"outcome":"Tasks panel fixed"}), nt_aid, nt_tid).unwrap();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"], "open");
    hive.tool_inner("end_tasks", &json!({"task":c2,"done":true,"outcome":"Dropdowns fixed"}), nt_aid, nt_tid).unwrap();
    assert!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "All tracked tasks verified."})).is_ok());
    let long_tail = "TAIL_SENTINEL_25000_CHARS";
    hive.log(nt_aid, nt_tid, nt_req, "owner", &format!("{}{}", "a".repeat(24_500), long_tail));
    let nt_row = hive.db.get("select * from tasks where id=?", args!(nt_tid)).unwrap();
    assert!(hive.instructions(&nt_row).contains(long_tail), "long owner follow-up (>20k chars) must never be truncated");
    // 12. Immediate add_tasks enforcement on native workers: blocks non-meta tools & done=true until add_tasks runs.
    assert_eq!(super::gates::extract_substantive_owner_prompt("Message from owner: Fix left sidebar", true), Some("Fix left sidebar".into()));
    assert_eq!(super::gates::extract_substantive_owner_prompt("Message from owner about task #42: update?", true), Some("update?".into()));
    assert_eq!(super::gates::extract_substantive_owner_prompt("From owner about task #42: Clarification selected: continue, why did this fail?", true), Some("continue, why did this fail?".into()));
    assert_eq!(super::gates::extract_substantive_owner_prompt("Message from owner: Clarification selected: Approve & build", true), None);
    for skip in ["You are a Hive worker executing one scoped task.", "Message from orchestrator: Check-in", "Approved & running apr-123: Run on Mac"] { assert_eq!(super::gates::extract_substantive_owner_prompt(skip, true), None); }
    assert_eq!(super::gates::extract_substantive_owner_prompt("work", false), None);
    hive.evidence.lock().unwrap().entry(nt_aid).or_default().needs_add_task = Some("Fix left sidebar".into());
    let blocked_tool = hive.tool_inner("spawn_subagent", &json!({"title":"x","prompt":"y","provider":"codex","model":"gpt-6.1-sol","effort":"medium"}), nt_aid, nt_tid).unwrap_err();
    assert!(blocked_tool.contains("add_tasks"), "expected add_tasks gate before non-meta tool, got: {blocked_tool}");
    assert_eq!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Done without tracking."})).unwrap_err().0, "done:true untracked prompt");
    let rec_raw = hive.tool_inner("add_tasks", &json!({"title":"Fix left sidebar","quote":"Fix left sidebar"}), nt_aid, nt_tid).unwrap();
    let rec_id = serde_json::from_str::<Value>(&s(&rec_raw)).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    assert!(hive.evidence.lock().unwrap().get(&nt_aid).and_then(|e| e.needs_add_task.as_ref()).is_none(), "add_tasks must clear needs_add_task");
    hive.tool_inner("end_tasks", &json!({"task":rec_id,"done":true,"outcome":"Left sidebar fixed."}), nt_aid, nt_tid).unwrap();
    assert!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Left sidebar fixed."})).is_ok());
}

#[test]
fn autonomous_marketplace_discovery_install_and_use_interface() {
    use std::io::{Read, Write};
    let hive = make_test_hive();
    assert!(hive.db.get("select slug from apps where slug='rich-email-editor'", &[]).is_none(), "precondition: rich-email-editor must be Discover-only");
    let ui_schema = super::tool_schema::worker(&[]).into_iter().find(|t| t["name"] == "ui").unwrap();
    let ui_desc = s(&ui_schema["description"]);
    assert!(ui_desc.contains("search_addons") && ui_desc.contains("install_addon") && !ui_desc.contains("task_view") && !ui_desc.contains("use_interface"));
    assert!(planner::WORKER.contains("search_addons") && planner::WORKER.contains("Conversational default") && planner::WORKER.contains("still require `add_tasks`+`end_tasks`") && planner::WORKER.contains("Full-stack feature removal") && !planner::WORKER.contains("task_view") && !planner::WORKER.contains("use_interface") && planner::WORKER.len() < 4500);

    let editor_html = r#"<!doctype html><meta charset="utf-8"><title>Rich Email & Newsletter Editor</title><div id="toolbar"><button data-cmd="ul">Bullets</button><button data-cmd="ol">Numbered</button></div><div id="editor" contenteditable="true"></div><script>window.hive.setState({ready:true});window.hive.action;</script>"#;
    let bundle_json = json!({
        "format": "hive-addon-v1",
        "app": {
            "slug": "rich-email-editor", "title": "Rich Email & Newsletter Editor",
            "description": "Reusable obsidian-dark rich email and newsletter editor with bullet lists and previews.",
            "kind": "interface", "category": "writing",
            "tags": ["email", "newsletter", "editor", "rich-text", "bullets", "composer", "draft", "writing", "mail"],
            "oss_engines": ["HTML5 ContentEditable", "Markdown/HTML Serializer"],
            "author": "Hive Community", "tweakable": true, "html": editor_html
        },
        "rules": [], "permissions": []
    }).to_string();
    let bundle_sha = crate::api::hash(&bundle_json);
    let index_json = json!({
        "ok": true,
        "addons": [{
            "slug": "rich-email-editor", "title": "Rich Email & Newsletter Editor",
            "description": "Reusable obsidian-dark rich email and newsletter editor with bullet lists and previews.",
            "kind": "interface", "category": "writing",
            "tags": ["email", "newsletter", "editor", "rich-text", "bullets", "composer", "draft", "writing", "mail"],
            "oss_engines": ["HTML5 ContentEditable", "Markdown/HTML Serializer"],
            "url": "/api/marketplace/bundles/rich-email-editor",
            "sha256": bundle_sha, "votes": 12
        }]
    }).to_string();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (idx_body, bnd_body) = (index_json.clone(), bundle_json.clone());
    let done_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_srv = done_flag.clone();
    listener.set_nonblocking(true).unwrap();
    let srv = std::thread::spawn(move || {
        while !done_srv.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut st, _)) => {
                    let _ = st.set_nonblocking(false);
                    let _ = st.set_read_timeout(Some(std::time::Duration::from_millis(400)));
                    let mut buf = [0u8; 4096];
                    let n = st.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body = if req.contains("/api/marketplace/bundles/rich-email-editor") { &bnd_body } else { &idx_body };
                    let _ = st.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                    let _ = st.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => break,
            }
        }
    });

    crate::edge::save_config(&hive.db, &json!({"enabled": false, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "tok"})).unwrap();
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Draft a newsletter email with bullets, fix Rust compiler error in parser, and compose newsletter email','mac','{}','done',?)", args!(now()));
    let tid = hive.add_task(req_id, &json!({"title":"Email session","quote":"draft a newsletter email with bullets","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Email session','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));

    // 1. Autonomous Discover suggestion on email editor / newsletter prompt.
    let email_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Build an email editor","quote":"draft a newsletter email with bullets"}), aid, tid).unwrap())).unwrap();
    let hint = s(&email_add["marketplace_hint"]);
    assert!(hint.contains("Matching Marketplace Discover add-on: `rich-email-editor`") && hint.contains("ui(action=\"install_addon\", slug=\"rich-email-editor\")") && !hint.contains("use_interface"), "expected Discover hint, got: {email_add}");

    // 2. Zero false-positive suggestions on routine unrelated coding tasks.
    let rust_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Fix Rust compiler error in parser","quote":"fix Rust compiler error in parser"}), aid, tid).unwrap())).unwrap();
    assert!(rust_add.get("marketplace_hint").is_none(), "routine coding task must not trigger add-on suggestion: {rust_add}");

    // 3. Explicit search_addons finds rich-email-editor in Discover.
    let found: Value = serde_json::from_str(&s(&hive.tool_inner("ui", &json!({"action":"search_addons","query":"email editor"}), aid, tid).unwrap())).unwrap();
    assert!(found["addons"].as_array().unwrap().iter().any(|a| a["slug"] == "rich-email-editor"), "search_addons must return rich-email-editor: {found}");

    // 4. install_addon requires 1-click approval, executes directly with SHA-256 verification once approved, and installs into apps.
    let inst_err = hive.tool_inner("ui", &json!({"action":"install_addon","slug":"rich-email-editor"}), aid, tid).unwrap_err();
    assert!(inst_err.contains("Blocked one-way door") && inst_err.contains("approval="), "got: {inst_err}");
    let apr_id = inst_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let dec = ops::decide_approval(&hive, &apr_id, &json!({"action":"approve"})).unwrap();
    assert_eq!(dec["direct_exec"], json!(true));
    assert!(
        hive.wait_until(4000, || hive.db.get("select slug from apps where slug='rich-email-editor'", &[])).is_some(),
        "approved direct_exec install_addon must install rich-email-editor into apps with SHA-256 verification"
    );

    // 5. Removed Workspace action `use_interface` is rejected; `list_apps` and `export_addon` expose the installed add-on.
    assert!(hive.tool_inner("ui", &json!({"action":"use_interface","slug":"rich-email-editor"}), aid, tid).is_err());
    let exported: Value = serde_json::from_str(&s(&hive.tool_inner("ui", &json!({"action":"export_addon","slug":"rich-email-editor"}), aid, tid).unwrap())).unwrap();
    assert!(s(&exported["app"]["html"]).contains("data-cmd=\"ul\"") && s(&exported["app"]["title"]).contains("Rich Email & Newsletter Editor"));

    // 6. Now that it's installed, future add_tasks suggests the installed add-on without mentioning use_interface.
    let reused_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Draft another newsletter email","quote":"compose newsletter email"}), aid, tid).unwrap())).unwrap();
    assert!(s(&reused_add["marketplace_hint"]).contains("Matching installed Hive add-on: `rich-email-editor`"), "expected installed hint, got: {reused_add}");

    done_flag.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = srv.join();
}

#[test]
fn history_matches_request_owner_logs_project_and_cursor() {
    let hive = make_test_hive();
    for (id, text, proj) in [(1, "Deploy Widget alpha", "alpha"), (2, "Metrics check", "alpha"), (3, "Queue refactor", "alpha"), (4, "Worker note", "alpha"), (5, "Deploy Widget beta", "beta"), (6, "Latest general", "gamma")] {
        hive.db.run("insert into requests(id,at,node,text) values(?,?,'mac',?)", args!(id, id * 1000, text));
        hive.db.run("insert into tasks(id,request_id,project,title,status) values(?,?,?,?,'done')", args!(id, id, proj, format!("Task {id}")));
    }
    for (req_id, task_id, who, text) in [(2, 0, "owner", "Direct deploy widget"), (0, 3, "owner", "Task DEPLOY WIDGET"), (4, 4, "worker", "deploy widget worker"), (999, 0, "owner", "deploy widget orphan")] {
        hive.db.run("insert into log(request_id,task_id,who,at,text) values(?,?,?,1,?)", args!(req_id, task_id, who, text));
    }
    let ids = |rows: Vec<Value>| rows.into_iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>();
    let all = hive.history("deploy widget", "", i64::MAX, 10);
    assert_eq!((all[1]["tasks"][0]["id"].as_i64(), all[1]["followups"][0]["task_id"].as_i64()), (Some(3), Some(3)));
    assert_eq!((ids(all), ids(hive.history("deploy widget", "", i64::MAX, 1))), (vec![5, 3, 2, 1], vec![5]));
    assert_eq!((ids(hive.history("DEPLOY WIDGET", "alpha", i64::MAX, 10)), ids(hive.history("deploy widget", "alpha", 3, 10))), (vec![3, 2, 1], vec![2, 1]));
    assert_eq!((ids(hive.history("", "", i64::MAX, 3)), ids(hive.history("", "alpha", 4, 10))), (vec![6, 5, 4], vec![3, 2, 1]));
    assert!(hive.history("absent", "", i64::MAX, 10).is_empty() && hive.history("deploy widget", "gamma", i64::MAX, 10).is_empty());
}

#[test]
fn broad_footprint_dependencies_and_overlapping_write_dag_wiring() {
    // 1. Schema & worker prompt coverage (within <4500B budget).
    let wtools = super::tool_schema::worker(&[]);
    let add_s = wtools.iter().find(|t| t["name"] == "add_tasks").expect("missing add_tasks");
    let end_s = wtools.iter().find(|t| t["name"] == "end_tasks").expect("missing end_tasks");
    assert!(s(&add_s["description"]).contains("writes") && s(&add_s["description"]).contains("waiting_on"));
    assert!(add_s["inputSchema"]["properties"].get("writes").is_some() && add_s["inputSchema"]["properties"].get("reads").is_some());
    let batch_props = &add_s["inputSchema"]["properties"]["tasks"]["items"]["properties"];
    assert!(batch_props.get("writes").is_some() && batch_props.get("reads").is_some());
    assert!(s(&end_s["description"]).contains("<details>"));
    assert!(planner::WORKER.len() < 4500 && planner::WORKER.contains("writes") && planner::WORKER.contains("<details>"));

    // 2. Footprint overlap normalization & boundary cases.
    assert!(Hive::footprints_overlap("cloud/server/api/mod.rs", "cloud/server/api/mod.rs"));
    assert!(Hive::footprints_overlap("cloud/server/api", "cloud/server/api/mod.rs"));
    assert!(Hive::footprints_overlap("cloud/server/api/mod.rs", "cloud/server/api"));
    assert!(!Hive::footprints_overlap("cloud/server/api", "cloud/server/api_v2/mod.rs"));
    assert!(Hive::footprints_overlap("cloud/server/api/*.rs", "cloud/server/api/mod.rs"));
    assert!(!Hive::footprints_overlap("cloud/server/api/*.rs", "cloud/server/api/readme.md"));
    assert!(Hive::footprints_overlap("schema:tasks", "schema:tasks") && !Hive::footprints_overlap("schema:tasks", "schema:users"));

    // 3. Batch add_tasks: overlapping writes auto-wire depends_on -> waiting_on; disjoint writes stay open.
    let hive = make_test_hive();
    let mk_sess = |folder: &str, name: &str| {
        let req = hive.db.run("insert into requests(text, node, context, status, at) values(?,'mac',?,'done',?)", args!(name, json!({"folder": folder}).to_string(), now()));
        let tid = hive.add_task(req, &json!({"title": name, "quote": name, "nodes": ["vm"], "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker',?,'working',?,?)", args!(tid, name, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
        (aid, tid)
    };
    // 3. Same-session batch add_tasks never self-deadlocks onto own root/agent; explicit `after` serializes within session.
    let (aid1, root1) = mk_sess("/Users/you/demo_repo", "Edit API router, refactor API dir, update docs guide, edit rules parser, follow-up rules tweak");
    let batch_raw = hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Edit API router", "quote": "Edit API router", "writes": ["./cloud/server/api/mod.rs"], "reads": ["cloud/server/db/mod.rs"]},
        {"title": "Refactor API dir", "quote": "refactor API dir", "writes": ["/Users/you/demo_repo/cloud/server/api/"]},
        {"title": "Update docs guide", "quote": "update docs guide", "writes": ["docs/guide.md"]}
    ]}), aid1, root1).unwrap();
    let batch: Value = serde_json::from_str(&s(&batch_raw)).unwrap();
    let (t0, t1, _t2) = (batch["tasks"][0]["id"].as_i64().unwrap(), batch["tasks"][1]["id"].as_i64().unwrap(), batch["tasks"][2]["id"].as_i64().unwrap());
    assert_eq!((&batch["tasks"][0]["status"], &batch["tasks"][0]["writes"], &batch["tasks"][0]["reads"]), (&json!("open"), &json!(["cloud/server/api/mod.rs"]), &json!(["cloud/server/db/mod.rs"])));
    assert_eq!((&batch["tasks"][1]["status"], batch["tasks"][1].get("auto_depends_on"), &batch["tasks"][2]["status"]), (&json!("open"), None, &json!("open")));

    // 4. Cross-session same-folder auto-wiring vs unrelated-folder isolation.
    let (aid2, root2) = mk_sess("/Users/you/demo_repo", "Peer API edit, refactor rules module");
    let peer: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Peer API edit", "quote": "Peer API edit", "writes": ["cloud/server/api/mod.rs"]}), aid2, root2).unwrap())).unwrap();
    assert_eq!((&peer["tasks"][0]["status"], &peer["tasks"][0]["depends_on"], &peer["tasks"][0]["auto_depends_on"]), (&json!("waiting_on"), &json!([t0, t1]), &json!([t0, t1])));
    assert!(s(&peer["tasks"][0]["auto_wired_reason"]).contains(&format!("#{t0}")) && peer["auto_wired"].as_array().is_some_and(|a| !a.is_empty()));
    let (aid3, root3) = mk_sess("/Users/you/other_repo", "Other repo API edit");
    let other: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Other repo API edit", "quote": "Other repo API edit", "writes": ["cloud/server/api/mod.rs"]}), aid3, root3).unwrap())).unwrap();
    assert_eq!((&other["tasks"][0]["status"], other["tasks"][0].get("depends_on")), (&json!("open"), None));

    // 5. Cross-session add_tasks against an already-open task auto-wires -> waiting_on, and end_tasks unblocks the peer session.
    let c1: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Edit rules parser", "quote": "edit rules parser", "writes": ["cloud/rules/mod.rs"]}), aid1, root1).unwrap())).unwrap();
    let tid_a = c1["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!(&c1["tasks"][0]["status"], &json!("open"));
    let c2: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Refactor rules module", "quote": "refactor rules module", "writes": ["./cloud/rules"]}), aid2, root2).unwrap())).unwrap();
    let tid_b = c2["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!((&c2["tasks"][0]["status"], &c2["tasks"][0]["depends_on"], &c2["tasks"][0]["auto_depends_on"]), (&json!("waiting_on"), &json!([tid_a]), &json!([tid_a])));
    assert!(c2["auto_wired"].as_array().is_some_and(|a| a.iter().any(|x| s(x).contains(&format!("#{tid_a}")))));
    let end_a: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task": tid_a, "done": true, "outcome": "Updated rules parser cleanly.\n<details><summary>Details</summary>Verified edge cases.</details>"}), aid1, root1).unwrap())).unwrap();
    assert_eq!(&end_a["updated"][0]["unblocked"], &json!([tid_b]));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_b)).unwrap()["status"]), "working");
    hive.tool_inner("end_tasks", &json!({"task": tid_b, "done": true, "outcome": "Refactored rules module."}), aid2, root2).unwrap();
    let c3: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Follow-up rules tweak", "quote": "follow-up rules tweak", "writes": ["cloud/rules/mod.rs"]}), aid1, root1).unwrap())).unwrap();
    assert_eq!((&c3["tasks"][0]["status"], c3["tasks"][0].get("depends_on")), (&json!("open"), None));
}

#[test]
fn idle_external_resume_failure_surfaces_needs_and_log_instead_of_fake_working() {
    let hive = make_test_hive();
    let tid = hive.add_task(0, &json!({"title":"Audit glyphs","mode":"external","agent":"antigravity:conv-wake"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(1,0,0,?,?,'inbox',1,'From owner: pick option 2',0)", args!(aid, tid));
    assert!(hive.report_external_resume_failure("antigravity:conv-wake", tid, mid, "agy_not_signed_in"));
    let t = hive.db.get("select status, needs_is_error, why, need from tasks where id=?", args!(tid)).unwrap();
    let a = hive.db.get("select status from agents where id=?", args!(aid)).unwrap();
    let lg = hive.db.get("select who, text from log where task_id=? and who='hive' order by id desc limit 1", args!(tid)).unwrap();
    assert_eq!((s(&t["status"]), t["needs_is_error"].as_i64(), s(&a["status"])), ("needs".into(), Some(1), "idle".into()));
    assert!(s(&t["need"]).contains("Sign in to Antigravity") && s(&lg["text"]).contains("Sign in to Antigravity"));
    hive.db.run("update tasks set status='working' where id=?", args!(tid));
    hive.db.run("update messages set seen=1 where id=?", args!(mid));
    assert!(!hive.report_external_resume_failure("antigravity:conv-wake", tid, mid, "agy_not_signed_in"));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]), "working");

    // Regression: replying to or failing to wake an external session MUST NEVER corrupt a waiting_on prerequisite task into needs/idle.
    let pre = hive.add_task(0, &json!({"title":"Owner draft prerequisite","mode":"checklist","agent":"antigravity:conv-wake","assignee":"owner"}));
    let dep = hive.add_task(0, &json!({"title":"Send after approval","mode":"checklist","agent":"antigravity:conv-wake","depends_on":[pre]}));
    hive.db.run("update tasks set status='waiting_on' where id=?", args!(dep));
    let dep_mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(2,0,0,?,?,'inbox',1,'From owner: quick note',0)", args!(aid, dep));
    assert!(!hive.report_external_resume_failure("antigravity:conv-wake", dep, dep_mid, "agy_not_signed_in"));
    let dep_row = hive.db.get("select status, needs_is_error, why from tasks where id=?", args!(dep)).unwrap();
    assert_eq!((s(&dep_row["status"]), dep_row["needs_is_error"].as_i64().unwrap_or(0)), ("waiting_on".into(), 0));
    assert!(hive.message_task_with_followup(dep, 0, "another note", "owner", 0).is_ok());
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(dep)).unwrap()["status"]), "waiting_on");
    let retried = hive.retry_pending_external_wakes();
    assert_eq!(retried["ok"], json!(true));
    // "busy" never marks task needs_is_error or flips agent idle; live Desktop heartbeat returns Err("busy") without consuming seen=0; sweep skips already-errored tasks.
    hive.db.run("update tasks set status='working', needs_is_error=0 where id=?", args!(tid));
    hive.db.run("update agents set status='working' where id=?", args!(aid));
    let busy_mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: live steer',0)", args!(now() - 20_000, aid, tid));
    assert!(!hive.report_external_resume_failure("antigravity:conv-wake", tid, busy_mid, "busy"));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]).as_str(), hive.db.get("select seen from messages where id=?", args!(busy_mid)).unwrap()["seen"].as_i64()), ("working", Some(0)));
    hive.external_check_in(aid);
    assert_eq!(hive.try_resume_external_cli_detail("antigravity:conv-wake", tid, busy_mid, "From owner: live steer"), Err("busy"));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(busy_mid)).unwrap()["seen"].as_i64(), Some(0));
    hive.external_idle(aid);
    assert!(!hive.is_external_recently_active(aid, 60_000));
    hive.db.run("update tasks set status='needs', needs_is_error=1, why='Saved your reply in Hive, err' where id=?", args!(tid));
    assert!(!hive.unseen_external_inbox_candidates(15_000, false).iter().any(|r| r["tid"].as_i64() == Some(tid)));
    assert!(hive.unseen_external_inbox_candidates(0, true).iter().any(|r| r["tid"].as_i64() == Some(tid)));
    // Offline/failed wake on a waiting_on task preserves seen=0, resets agent to idle, and leaves waiting_on uncorrupted.
    hive.db.run("update agents set status='working' where id=?", args!(aid));
    assert!(!hive.report_external_resume_failure("antigravity:conv-wake", dep, dep_mid, "offline"));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(dep_mid)).unwrap()["seen"], 0);
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "idle");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(dep)).unwrap()["status"]), "waiting_on");
}

#[test]
fn large_local_transcript_initial_load_seeks_tail_and_caps_rows() {
    let dir = std::env::temp_dir().join(format!("hive-tr-tail-{}", now()));
    let logs = dir.join(".gemini/antigravity/brain/conv-tail/.system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let p = logs.join("transcript.jsonl");
    let mut buf = String::new();
    let pad = "x".repeat(400);
    for i in 1..=2000usize {
        buf.push_str(&format!("{{\"type\":\"USER_INPUT\",\"content\":\"msg {i} {pad}\"}}\n"));
    }
    assert!(buf.len() > 700_000);
    std::fs::write(&p, &buf).unwrap();
    let (off, rows) = hive_protocol::read_local_transcript_delta(&dir, "antigravity:conv-tail", 1, 0, 0).expect("delta");
    // Also verify Antigravity CLI (`agy --hub` / `agy -p`) brain root resolves cleanly.
    let cli_logs = dir.join(".gemini/antigravity-cli/brain/conv-cli/.system_generated/logs");
    std::fs::create_dir_all(&cli_logs).unwrap();
    std::fs::write(cli_logs.join("transcript.jsonl"), "{\"type\":\"USER_INPUT\",\"content\":\"hello from agy cli\"}\n").unwrap();
    let (_, cli_rows) = hive_protocol::read_local_transcript_delta(&dir, "antigravity:conv-cli", 1, 0, 0).expect("cli delta");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(rows.len() <= 120 && !rows.is_empty(), "expected tail cap <= 120 rows, got {}", rows.len());
    assert_eq!(off, buf.len() as u64);
    assert!(rows.last().unwrap()["text"].as_str().unwrap().contains("msg 2000"));
    assert_eq!(cli_rows.len(), 1);
    assert_eq!(cli_rows[0]["text"], "hello from agy cli");
}

#[test]
fn metadata_only_app_updates_and_gated_marketplace_republish_work_end_to_end() {
    use std::io::{Read, Write};
    let hive = make_test_hive();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let published = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let pub_srv = published.clone();
    let done_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_srv = done_flag.clone();
    listener.set_nonblocking(true).unwrap();
    let srv = std::thread::spawn(move || {
        while !done_srv.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut st, _)) => {
                    let _ = st.set_nonblocking(false);
                    let _ = st.set_read_timeout(Some(std::time::Duration::from_millis(400)));
                    let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
                    while let Ok(n) = st.read(&mut ch) {
                        if n == 0 { break; }
                        buf.extend_from_slice(&ch[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            let cl = hdr.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
                            }).unwrap_or(0);
                            if buf.len() >= pos + 4 + cl { break; }
                        }
                    }
                    let txt = String::from_utf8_lossy(&buf).to_string();
                    pub_srv.lock().unwrap().push(txt);
                    let resp = json!({"ok":true,"slug":"demo-app","sha256":"abc123","url":"/api/marketplace/bundles/demo-app","stripped_count":0}).to_string();
                    let _ = st.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}", resp.len()).as_bytes());
                    let _ = st.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => break,
            }
        }
    });

    crate::edge::save_config(&hive.db, &json!({"enabled": false, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "edge-tok"})).unwrap();
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Fix url','mac','{}','done',?)", args!(now()));
    let tid = hive.add_task(req_id, &json!({"title":"Fix addon url","quote":"fix repo_url","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Fix addon url','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));

    // Seed app with HTML, metadata, and private state.
    let orig_html = "<!doctype html><html><body><h1>Demo App</h1></body></html>";
    ops::save_app(&hive, &json!({
        "slug": "demo-app", "title": "Demo App", "description": "Productivity workspace",
        "kind": "addon", "category": "tools", "author": "Community",
        "tags": ["tools", "demo"], "repo_url": "https://github.com/example/old-demo-app",
        "html": orig_html
    })).unwrap();
    ops::update_app_state(&hive, "demo-app", &json!({"worker_url": "https://private.example"})).unwrap();
    ops::add_rule(&hive, "Owner private positioning note", "private note", "project:demo-app").unwrap();

    // 1. Metadata-only update via update_app_meta preserves HTML, state, and unstated metadata; rejects unknown slugs.
    assert!(hive.tool_inner("ui", &json!({"action":"update_app_meta","slug":"missing-app","repo_url":"https://example.com"}), aid, tid).is_err());
    let patched: Value = serde_json::from_str(&s(&hive.tool_inner("ui", &json!({"action":"update_app_meta","slug":"demo-app","repo_url":"https://github.com/example/demo-app"}), aid, tid).unwrap())).unwrap();
    assert_eq!((&patched["repo_url"], &patched["title"], &patched["category"], &patched["author"]), (&json!("https://github.com/example/demo-app"), &json!("Demo App"), &json!("tools"), &json!("Community")));
    let row = hive.db.get("select html, state_json from apps where slug='demo-app'", &[]).unwrap();
    assert_eq!((s(&row["html"]).as_str(), s(&row["state_json"]).contains("private.example")), (orig_html, true));

    // 2. publish_app without html updates an existing app in place, while brand-new apps without html still fail.
    assert!(ops::save_app(&hive, &json!({"slug": "brand-new", "title": "Brand New"})).is_err());
    let saved2 = ops::save_app(&hive, &json!({"slug": "demo-app", "author": "Demo Maintainer"})).unwrap();
    assert_eq!((&saved2["author"], &saved2["repo_url"], &saved2["title"]), (&json!("Demo Maintainer"), &json!("https://github.com/example/demo-app"), &json!("Demo App")));
    assert_eq!(s(&hive.db.get("select html from apps where slug='demo-app'", &[]).unwrap()["html"]), orig_html);

    // 3. publish_addon is ASK_FIRST gated with rich preview (registry + repo_url) and cannot be always_allowed.
    assert!(ops::ASK_FIRST.contains(&"publish_addon"));
    assert!(ops::set_approval_policy(&hive, "ui", "publish_addon", true).is_err());
    let pub_err = hive.tool_inner("ui", &json!({"action":"publish_addon","slug":"demo-app"}), aid, tid).unwrap_err();
    assert!(pub_err.contains("Blocked one-way door") && pub_err.contains("approval="), "got: {pub_err}");
    let apr_id = pub_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let apr = ops::get_approval(&hive, &apr_id).unwrap();
    assert_eq!((&apr["action"], &apr["can_always_allow"], &apr["target_app"]), (&json!("publish_addon"), &json!(false), &json!("Hive Marketplace")));
    let det = s(&apr["detail"]);
    assert!(det.contains("https://github.com/example/demo-app") && det.contains("/api/marketplace/publish") && det.contains("SHA-256"), "unexpected preview: {det}");
    assert!(!hive.run_orchestrator_tool("ui", &json!({"action":"publish_addon","slug":"demo-app"})).0, "orchestrator publish_addon must also require approval");

    // 4. 1-click owner approval triggers direct_exec publishing the updated bundle to Edge Marketplace.
    let dec = ops::decide_approval(&hive, &apr_id, &json!({"action":"approve"})).unwrap();
    assert_eq!(dec["direct_exec"], json!(true));
    assert!(hive.wait_until(4000, || (!published.lock().unwrap().is_empty()).then_some(true)).is_some(), "direct_exec publish_addon must POST to Edge Marketplace");
    let sent = published.lock().unwrap()[0].clone();
    assert!(sent.contains("POST /api/marketplace/publish") && sent.contains("Authorization: Bearer edge-tok") && sent.contains("https://github.com/example/demo-app") && !sent.contains("private.example") && !sent.contains("Owner private positioning note"), "bad publish payload: {sent}");

    done_flag.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = srv.join();
}

#[test]
fn approval_single_surface_clears_waiting_and_prevents_race_reprompt() {
    let hive = make_test_hive();
    let req_id = hive.db.run("insert into requests(text,node,context,status,at) values('Delete old items','mac','{}','done',?)", args!(now()));
    let root_tid = hive.add_task(req_id, &json!({"title":"Cleanup items","quote":"Delete old items","nodes":["browser"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Cleanup','working',?,?)", args!(root_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
    let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Delete redundant items","quote":"Delete old items"}), aid, root_tid).unwrap())).unwrap();
    let ck_tid = added["tasks"][0]["id"].as_i64().unwrap();

    // 1. Floating approval prevents duplicate ask_owner / end_tasks options / open_clarify_for / #hive-decision.
    let rh = s(&hive.tool_inner("request_help", &json!({"kind":"approval","text":"Delete 74 old playlists","preview":"Permanent deletion preview","target_app":"Safari","target_url":"https://example.com"}), aid, root_tid).unwrap());
    let apr_id = rh.split("[approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    assert!(ops::has_pending_approval(&hive, aid, ck_tid));
    assert!(hive.tool_inner("ask_owner", &json!({"question":"Confirm?","grounded_in":"Checked","options":[{"label":"Yes"}]}), aid, root_tid).is_err());
    // end_tasks(done=false) succeeds WITHOUT forcing fake options and leaves no open clarification card.
    let paused: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":ck_tid,"done":false,"why":"Waiting for approval","need":"Approve delete"}), aid, root_tid).unwrap())).unwrap();
    assert_eq!(paused["updated"][0]["waiting_on_approval"], json!(true));
    assert!(ops::open_clarify_for(&hive, ck_tid).is_null());
    let root_row = hive.db.get("select * from tasks where id=?", args!(root_tid)).unwrap();
    assert!(!crate::db::catchup_view::task_view_with_summary(&hive, &root_row).contains("id=\"hive-decision\""));

    // 2. Race condition: owner approves in floating window WHILE worker is still mid-turn (in `running`).
    let slot = Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(aid, Arc::clone(&slot));
    let dec = ops::decide_approval(&hive, &apr_id, &json!({"action":"approve"})).unwrap();
    assert_eq!(s(&dec["status"]), "approved");
    // Checklist subtask waiting on approval was cleared immediately AND queued_owner saved the wakeup.
    let ck_after = hive.db.get("select status, why, need from tasks where id=?", args!(ck_tid)).unwrap();
    assert_eq!((s(&ck_after["status"]).as_str(), ck_after["why"].is_null(), ck_after["need"].is_null()), ("working", true, true));
    assert!(hive.db.get("select 1 from messages where kind in ('owner_steer','queued_owner') and seen=0 and to_agent=?", args!(aid)).is_some(), "mid-turn approval must queue wakeup instead of dropping");
    // Late end_tasks(done=false) or ask_owner in the same turn is rejected with ALREADY APPROVED directive.
    let late_err = hive.tool_inner("end_tasks", &json!({"task":ck_tid,"done":false,"why":"Wait","need":"Approve","options":[{"label":"Delete"}]}), aid, root_tid).unwrap_err();
    assert!(late_err.contains("ALREADY APPROVED"), "expected ALREADY APPROVED directive, got: {late_err}");
    // Late finish(done=false) does NOT strand root_tid in `needs`; removes running slot and wakes cleanly.
    hive.running.lock().unwrap().remove(&aid);
    assert!(hive.finish(aid, root_tid, &json!({"done":false,"why":"Wait","need":"Approve","options":[{"label":"Delete"}]})));
    assert_ne!(s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), "needs");

    // 3. Calling request_help(kind="approval") again for the same already-approved action reuses it without re-prompting.
    let rh2 = s(&hive.tool_inner("request_help", &json!({"kind":"approval","text":"Delete 74 old playlists","preview":"Permanent deletion preview","target_app":"Safari","target_url":"https://example.com"}), aid, root_tid).unwrap());
    assert!(rh2.contains("ALREADY APPROVED"), "expected approval reuse, got: {rh2}");

    // 4. Normal clarification returns full untruncated >160-char question and custom HTML Workspace never injects #hive-decision.
    let long_q = "Approve deleting the 74 old redundant items after verifying that every single kept item is safely organized into the 13 new topic collections while all 26 music collections and 65 saved collections remain completely untouched.";
    assert!(long_q.chars().count() > 180);
    ops::save_clarification(&hive, ck_tid, "Need choice", long_q, &json!([{"label":"Proceed","recommended":true},{"label":"Keep some"}]));
    let cl = ops::open_clarify_for(&hive, ck_tid);
    assert_eq!(s(&cl["question"]), long_q, "open_clarify_for must return untruncated question instead of 160-char title");
    hive.db.run("update tasks set status='needs', why='Need choice', need=?, view_html='<div id=\"app\">Custom</div>' where id=?", args!(long_q, ck_tid));
    let ck_row = hive.db.get("select * from tasks where id=?", args!(ck_tid)).unwrap();
    let rendered = crate::db::catchup_view::task_view_with_summary(&hive, &ck_row);
    assert!(rendered.contains("Custom") && !rendered.contains("id=\"hive-decision\""), "custom HTML Workspace must not inject duplicate #hive-decision");
}

#[test]
fn phone_device_auth_working_pending_inbox_csp_and_pid_guard() {
    let state = std::env::temp_dir().join(format!("hive-extra-fixes-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(&state).unwrap();
    let db = Db::open(":memory:");
    let hive = Hive::new(db, state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8800".into());
    std::fs::write(state.join("phone-token"), "p".repeat(64)).unwrap();
    let tok = "u".repeat(48);
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac:test", now()));
    let mk = |path: &str, h: &[(&str, &str)]| crate::http::Req {
        method: "GET".into(), path: path.into(), query: Default::default(),
        headers: h.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: vec![], peer: "127.0.0.1".into(),
    };
    // 1. /phone/device accepts valid Hive bearer token (authed) as well as phone-token, while rejecting unauthed 401.
    let unauthed = crate::api::handle(&hive, mk("/phone/device", &[("host", "127.0.0.1:8800")]));
    assert_eq!(unauthed.status, 401);
    let via_authed = crate::api::handle(&hive, mk("/phone/device", &[("host", "127.0.0.1:8800"), ("authorization", &format!("Bearer {tok}")), ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")]));
    assert_eq!(via_authed.status, 101, "valid Hive bearer token must upgrade /phone/device");
    // 2. Active working external session must NOT report pending_inbox_count > 0; idle external session DOES.
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','t','{}','direct','')", args!(now()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:sess-w','working',?,?)", args!(now(), now()));
    let tid = hive.add_task(rid, &json!({"title":"Active Ext","quote":"q","status":"working","mode":"external"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
    hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'hello',0)", args!(now(), aid, tid));
    let st_work: Value = serde_json::from_slice(&crate::api::handle(&hive, mk("/api/state", &[("host", "127.0.0.1:8800"), ("authorization", &format!("Bearer {tok}"))])).body).unwrap();
    assert_eq!(st_work["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid).unwrap()["pending_inbox_count"], json!(0));
    hive.db.run("update agents set status='idle' where id=?", args!(aid));
    hive.bump();
    let st_idle: Value = serde_json::from_slice(&crate::api::handle(&hive, mk("/api/state", &[("host", "127.0.0.1:8800"), ("authorization", &format!("Bearer {tok}"))])).body).unwrap();
    assert_eq!(st_idle["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid).unwrap()["pending_inbox_count"], json!(1));
    // 3. Task view CSP allows {host}/api/files/ in frame-src so HTML prototype galleries render inside iframes.
    hive.db.run("update tasks set view_html='<iframe src=\"/api/files/demo.html\"></iframe>' where id=?", args!(tid));
    let vw = crate::api::handle(&hive, mk(&format!("/api/tasks/{tid}/view"), &[("host", "127.0.0.1:8800"), ("authorization", &format!("Bearer {tok}"))]));
    let csp = vw.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-security-policy")).map(|(_, v)| v.as_str()).unwrap_or("");
    assert!(csp.contains("frame-src 'self' 127.0.0.1:8800/api/files/"), "missing /api/files/ in frame-src: {csp}");
    // 4. remote_agy_wake_cmd guards against duplicate concurrent CLI wakes via per-session PID file.
    let wake_sh = Hive::remote_agy_wake_cmd("sess-pid", "", "", "/tmp", "hi", "seed");
    assert!(wake_sh.contains("agy-wake-$SID.pid") && wake_sh.contains("kill -0"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn desktop_ui_delivery_logs_working_skips_inbox_and_cli_wake() {
    let state = std::env::temp_dir().join(format!("hive-desktop-ui-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8800".into());
    let tok = "d".repeat(48);
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac:test", now()));
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','t','{}','direct','')", args!(now()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:sess-desk','idle',?,?)", args!(now(), now()));
    let tid = hive.add_task(rid, &json!({"title":"Desktop Conv","quote":"q","status":"done","mode":"external"}));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("update tasks set agent_id=?, status='done', progress='Old summary', reviewed_at=? where id=?", args!(aid, now(), tid));
    let post = |path: &str, body: Value| crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: path.into(), query: Default::default(), headers: [("host".into(), "127.0.0.1:8800".into()), ("authorization".into(), format!("Bearer {tok}"))].into_iter().collect(), body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into() });
    let r = post(&format!("/api/tasks/{tid}/message"), json!({"text":"Continue in Antigravity Desktop","delivery":"desktop_ui"}));
    assert_eq!((r.status, serde_json::from_slice::<Value>(&r.body).unwrap()["delivery"].as_str()), (200, Some("desktop_ui")));
    let t = hive.db.get("select status, progress, reviewed_at from tasks where id=?", args!(tid)).unwrap();
    assert_eq!((s(&t["status"]).as_str(), s(&t["progress"]).as_str(), t["reviewed_at"].as_i64(), s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]).as_str()), ("working", "", Some(0), "working"));
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text='Continue in Antigravity Desktop'", args!(tid)).is_some());
    assert_eq!(hive.db.all("select id from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).len(), 0);
    ops::save_clarification(&hive, tid, "Pick mode", "Which mode?", &json!([{"label":"Fast","recommended":true},{"label":"Full"}]));
    hive.db.run("update tasks set status='needs', needs_kind='owner', why='Paused', need='Pick mode' where id=?", args!(tid));
    let ck_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'demo','Checklist pause','Pause','[\"vm\"]','normal','needs',?,'checklist','owner','Need choice','Pick option',?,?)", args!(rid, aid, now(), now()));
    ops::save_clarification(&hive, ck_tid, "Pick option", "Need choice", &json!([{"label":"Retry","recommended":true}]));
    assert_eq!(post(&format!("/api/tasks/{ck_tid}/clarify"), json!({"option_index":0,"choice":"Retry","delivery":"desktop_ui"})).status, 200);
    let ck_after = hive.db.get("select status, coalesce(needs_kind,'') as needs_kind, coalesce(why,'') as why, coalesce(need,'') as need from tasks where id=?", args!(ck_tid)).unwrap();
    let root_after = hive.db.get("select status, coalesce(needs_kind,'') as needs_kind, coalesce(need,'') as need from tasks where id=?", args!(tid)).unwrap();
    assert_eq!((s(&ck_after["status"]).as_str(), s(&ck_after["needs_kind"]).as_str(), s(&ck_after["need"]).as_str()), ("working", "", ""));
    assert_eq!((s(&root_after["status"]).as_str(), s(&root_after["need"]).as_str()), ("needs", "Pick mode"), "answering one checklist clarification must not unlock an unrelated waiting root clarification");
    assert_eq!(hive.db.all("select id from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).len(), 0);
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text like 'Clarification selected: Retry%'", args!(ck_tid)).is_some());
    assert_eq!(post(&format!("/api/tasks/{tid}/clarify"), json!({"option_index":0,"choice":"Fast","delivery":"desktop_ui"})).status, 200);
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]).as_str(), hive.db.all("select id from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).len()), ("working", 0));
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text like 'Clarification selected: Fast%'", args!(tid)).is_some());
    assert_eq!(post(&format!("/api/tasks/{tid}/message"), json!({"text":"Fallback via CLI wake"})).status, 200);
    assert_eq!(hive.db.all("select id from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).len(), 1);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn post_restart_resume_lists_active_children_and_handoff_list_prioritizes_own_children() {
    let state = std::env::temp_dir().join(format!("hive-restart-children-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let tok = "r".repeat(48);
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac:test", now()));
    let ts = now() - 600_000;
    let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Parent','{}','direct','')", args!(ts));
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Parent','working',?,?)", args!(ts, ts));
    let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app','Parent Build','Parent','[\"vm\"]','normal','working',?,'Running',?,?,'direct')", args!(p_req, p_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));
    let solo_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Solo','{}','direct','')", args!(ts));
    let solo_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Solo','working',?,?)", args!(ts, ts));
    let solo_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app','Solo Task','Solo','[\"vm\"]','normal','working',?,'Running',?,?,'direct')", args!(solo_req, solo_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(solo_tid, solo_aid));
    let mk_child = |title: &str, st: &str, updated: i64| -> (i64, i64, i64) {
        let cr = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','',?,?,'direct','')", args!(updated, title, json!({"parent_task_id": p_tid}).to_string()));
        let ast = match st { "done" => "done", "idle" => "idle", _ => "working" };
        let ca = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker',?,?,?,?)", args!(title, ast, updated, updated));
        let ct = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app',?,?,'[\"vm\"]','normal',?,?,'Working',?,?,'direct')", args!(cr, title, title, st, ca, updated, updated));
        hive.db.run("update agents set task_id=? where id=?", args!(ct, ca));
        (ct, cr, ca)
    };
    let (c_work, c_work_req, c_work_aid) = mk_child("Backend Subagent", "working", ts - 50_000);
    let (c_open, _, _) = mk_child("Frontend Subagent", "open", ts - 40_000);
    let (c_queued, _, _) = mk_child("Queued Subagent", "queued", ts - 35_000);
    let (c_needs, _, _) = mk_child("Blocked Subagent", "needs", ts - 32_000);
    let (c_idle, _, _) = mk_child("Paused Subagent", "idle", ts - 25_000);
    let (c_done, _, _) = mk_child("Finished Subagent", "done", ts - 30_000);
    // Child subagent's internal checklist task shares c_work_req (parent_task_id = p_tid) — must NOT masquerade as a child subagent.
    let c_work_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app','Subagent Checklist Step','Step','[\"vm\"]','normal','working',?,'Running',?,?,'checklist')", args!(c_work_req, c_work_aid, ts, ts));
    // Flood with 55 newer unrelated tasks (sessions + checklists with long progress) to verify own children never truncate away.
    for i in 0..55 {
        let mode = if i % 2 == 0 { "checklist" } else { "direct" };
        let t = now() + i;
        let ur = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Other','{}','direct','')", args!(t));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,progress,at,updated,mode) values(?,'other',?,?,'[\"vm\"]','normal','working',?,?,?,?)", args!(ur, format!("Unrelated {i}"), format!("Other {i}"), "x".repeat(260), t, t, mode));
    }
    // 1. resume_working includes live Hive children & anti-duplicate guidance for parent, omits done/idle children and child checklists, and omits boilerplate for solo worker.
    hive.resume_working();
    let p_input = hive.db.all("select text from log where agent_id=? and task_id=? and who='model input'", args!(p_aid, p_tid)).into_iter().map(|r| s(&r["text"])).collect::<Vec<_>>().join("\n");
    assert!(p_input.contains("Hive restarted while you were working")
        && p_input.contains("Active child subagents auto-resume on restart — check their status via handoff(action=\"list\") / task_status instead of spawning duplicates.")
        && p_input.contains(&format!("#{c_work} [working] Backend Subagent"))
        && p_input.contains(&format!("#{c_open} [open] Frontend Subagent"))
        && p_input.contains(&format!("#{c_queued} [queued] Queued Subagent"))
        && p_input.contains(&format!("#{c_needs} [needs] Blocked Subagent")), "got: {p_input}");
    assert!(!p_input.contains(&format!("#{c_done}")) && !p_input.contains(&format!("#{c_idle}")) && !p_input.contains(&format!("#{c_work_ck}")), "done/idle/checklist must not appear in resume prompt: {p_input}");
    let solo_input = hive.db.all("select text from log where agent_id=? and task_id=? and who='model input'", args!(solo_aid, solo_tid)).into_iter().map(|r| s(&r["text"])).collect::<Vec<_>>().join("\n");
    assert!(solo_input.contains("Hive restarted while you were working") && !solo_input.contains("Active child subagents"), "solo worker should stay concise: {solo_input}");
    // 2. handoff(action="list") sorts parent's own active child subagents first (ahead of idle child and 55 newer unrelated tasks), marks is_child=true only on real children, puts checklists after sessions, and caps progress length.
    let raw_list = s(&hive.tool_inner("handoff", &json!({"action": "list"}), p_aid, p_tid).unwrap());
    let listed: Vec<Value> = serde_json::from_str(&raw_list).unwrap();
    assert_eq!(listed.len(), 50);
    let top4: Vec<i64> = listed.iter().take(4).filter_map(|x| x["id"].as_i64()).collect();
    assert!(top4.contains(&c_work) && top4.contains(&c_open) && top4.contains(&c_queued) && top4.contains(&c_needs), "active own children must sort first, got top4={top4:?}");
    assert_eq!((listed[0]["is_child"].as_bool(), listed[0]["parent_task_id"].as_i64(), listed[4]["id"].as_i64(), listed[4]["is_child"].as_bool(), listed[5]["is_child"].is_null()), (Some(true), Some(p_tid), Some(c_idle), Some(true), true));
    assert!(!listed.iter().any(|x| x["id"].as_i64() == Some(c_work_ck) && x["is_child"].as_bool() == Some(true)), "subagent checklist must never be flagged as is_child");
    assert!(listed.iter().all(|x| s(&x["progress"]).chars().count() <= 140), "progress must be capped in list output");
    let first_ck = listed.iter().position(|x| s(&x["mode"]) == "checklist");
    let last_non_ck = listed.iter().rposition(|x| s(&x["mode"]) != "checklist");
    if let (Some(fc), Some(ln)) = (first_ck, last_non_ck) { assert!(ln < fc, "sessions must sort before unrelated checklists"); }
    // 3. GET /api/sessions?task=<parent> also prioritizes own child subagents first with is_child=true.
    let api_res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/sessions".into(), query: [("task".into(), p_tid.to_string())].into_iter().collect(), headers: [("host".into(), "127.0.0.1:8800".into()), ("authorization".into(), format!("Bearer {tok}"))].into_iter().collect(), body: vec![], peer: "127.0.0.1".into() });
    let api_rows: Vec<Value> = serde_json::from_slice(&api_res.body).unwrap();
    let api_top4: Vec<i64> = api_rows.iter().take(4).filter_map(|x| x["id"].as_i64()).collect();
    assert!(api_top4.contains(&c_work) && api_top4.contains(&c_open) && api_top4.contains(&c_queued) && api_top4.contains(&c_needs) && api_rows[0]["is_child"] == json!(true), "GET /api/sessions?task= must sort own children first: {api_top4:?}");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn browser_open_prefers_active_task_over_newer_done_task_and_type_password_rejects_mismatch_or_null() {
    let state = std::env::temp_dir().join(format!("hive-browser-reap-pw-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let btok = "b".repeat(48);
    hive.db.run("insert into tokens(hash,node,node_id,at) values(?,?,?,?)", args!(crate::api::hash(&btok), "browser:Safari", "browser-test", ts));
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('browser-test','browser','Safari','',?,?,'2.0.3','{}')",
        args!(json!([{"name":"browser_open"},{"name":"browser_read"},{"name":"browser_type"}]).to_string(), ts));
    // Session with older working task + newer done task (agents.task_id stuck on done task).
    let sess = "antigravity:sess-browser-reap";
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'working',?,?)", args!(sess, ts, ts));
    let t_open = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo','Open Task','q','[\"browser\"]','normal','open',?,?,?,'external')", args!(aid, ts - 3000, ts - 3000));
    let t_needs = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo','Needs Task','q','[\"browser\"]','normal','needs',?,?,?,'external')", args!(aid, ts - 2000, ts - 2000));
    let t_work = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo','Active Research','q','[\"browser\"]','normal','working',?,?,?,'external')", args!(aid, ts - 1000, ts - 1000));
    let t_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo','Finished Newer','q','[\"browser\"]','normal','done',?,?,?,'external')", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_done, aid));
    // 1. Session resolvers prefer working > needs > open and never bind to done.
    assert_eq!(ops::resolve_active_session_task(&hive, sess), Some((t_work, aid)));
    assert_eq!(ops::resolve_session_agent(&hive, sess), Some((aid, t_work)));
    // 2. device browser_open dispatches _task_id=t_work, _agent_id=aid, _owner_label="Active Research" (NOT t_done) and registers tab under t_work.
    let h_bg = hive.clone();
    let seen_open = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
    let seen_open_bg = seen_open.clone();
    let j1 = std::thread::spawn(move || {
        for _ in 0..200 {
            if let Some(c) = h_bg.db.get("select id, args from calls where node='browser-test' and tool='browser_open' and status='queued' order by id desc limit 1", &[]) {
                *seen_open_bg.lock().unwrap() = serde_json::from_str(&s(&c["args"])).unwrap_or(Value::Null);
                h_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"Tab 200: Login\nhttps://other.example/login"}).to_string(), c["id"]));
                h_bg.bump();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    let (open_txt, _) = hive.call_device_tool("browser_open", &json!({"url":"https://other.example/login","tab":0}), sess).unwrap();
    j1.join().unwrap();
    assert!(open_txt.contains("Tab 200:"));
    let open_args = seen_open.lock().unwrap().clone();
    assert_eq!((open_args["_task_id"].as_i64(), open_args["_agent_id"].as_i64(), open_args["_owner_label"].as_str()), (Some(t_work), Some(aid), Some("Active Research")));
    assert!(hive.agent_tabs.lock().unwrap().get(&t_work).is_some_and(|v| v.iter().any(|e| e.node_id == "browser-test" && e.tab_id == 200)));
    assert!(!hive.agent_tabs.lock().unwrap().contains_key(&t_done));
    // Verify fallback priority: working done -> needs -> open -> 0 (never done).
    hive.db.run("update tasks set status='done' where id=?", args!(t_work));
    assert_eq!(ops::resolve_session_agent(&hive, sess), Some((aid, t_needs)));
    hive.db.run("update tasks set status='done' where id=?", args!(t_needs));
    assert_eq!(ops::resolve_session_agent(&hive, sess), Some((aid, t_open)));
    hive.db.run("update tasks set status='done' where id=?", args!(t_open));
    assert_eq!(ops::resolve_session_agent(&hive, sess), Some((aid, 0)));
    // 3. type_password: same-host succeeds; explicit host-mismatch error propagates; null/empty result fails with host mismatch (never "Typed saved login ... null").
    let run_pw_call = |tab: i64, site: &str, reply: Value| -> Result<(String, Vec<String>), String> {
        let h2 = hive.clone();
        let j = std::thread::spawn(move || {
            for _ in 0..200 {
                if let Some(c) = h2.db.get("select id from calls where node='browser-test' and tool='browser_type_password' and status='queued' order by id desc limit 1", &[]) {
                    h2.db.run("update calls set status='done', result=? where id=?", args!(reply.to_string(), c["id"]));
                    h2.bump();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let res = hive.call_device_tool("type_password", &json!({"kind":"login","site":site,"tool":"browser_type","args":json!({"tab":tab,"i":3,"enter":false}).to_string()}), sess);
        j.join().unwrap();
        res
    };
    let ok_msg = run_pw_call(200, "other.example", json!({"text":"Filled the saved password."})).unwrap().0;
    assert_eq!(ok_msg, "Typed saved login for other.example with browser_type. Filled the saved password.");
    let err_direct = run_pw_call(200, "social.example", json!({"error":"Refused to type saved password for social.example on tab host other.example: host mismatch (the tab is not on the requested login site)."})).unwrap_err();
    assert!(err_direct.contains("social.example") && err_direct.contains("other.example") && err_direct.contains("host mismatch") && !err_direct.contains("Typed saved login"));
    let err_null_mismatch = run_pw_call(200, "social.example", json!({"text":"null"})).unwrap_err();
    assert!(err_null_mismatch.contains("Refused to type saved password for social.example on tab host other.example: host mismatch") && !err_null_mismatch.contains("Typed saved login"));
    let err_null_uncached = run_pw_call(999, "social.example", json!({"text":"null"})).unwrap_err();
    assert!(err_null_uncached.contains("empty/null result") && !err_null_uncached.contains("Typed saved login"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn task_log_exposes_queued_vs_read_delivery_receipts_for_owner_messages() {
    let state = std::env::temp_dir().join(format!("hive-owner-receipts-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:sess-rcpt','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Receipt test','hi','[]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'owner','Earlier message')", args!(aid, tid, ts - 10_000));
    hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'owner','Queued message')", args!(aid, tid, ts));
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'Queued message',0)", args!(ts, aid, tid));
    let tok = "t".repeat(48);
    hive.db.run("insert into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), ts));
    let mut hdrs = std::collections::HashMap::new();
    hdrs.insert("authorization".into(), format!("Bearer {tok}"));
    let req = |p: &str| crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: p.into(), query: Default::default(), headers: hdrs.clone(), body: vec![], peer: "127.0.0.1:1".into() });
    let before: Value = serde_json::from_slice(&req(&format!("/api/tasks/{tid}")).body).unwrap();
    let rows = before["log"].as_array().unwrap();
    assert_eq!(rows.iter().find(|r| r["text"] == "Earlier message").unwrap()["delivery"], json!("read"));
    assert_eq!(rows.iter().find(|r| r["text"] == "Queued message").unwrap()["delivery"], json!("queued"));
    hive.db.run("update messages set seen=1 where id=?", args!(mid));
    let after: Value = serde_json::from_slice(&req(&format!("/api/tasks/{tid}")).body).unwrap();
    assert_eq!(after["log"].as_array().unwrap().iter().find(|r| r["text"] == "Queued message").unwrap()["delivery"], json!("read"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn external_waiting_on_and_idle_abandoned_task_guards() {
    let state = std::env::temp_dir().join(format!("hive-ext-abandoned-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let sess = "antigravity:sess-guard";
    let (t1, t2) = (hive.add_task(0, &json!({"title":"Fix glyph averaging","mode":"external","agent":sess})), hive.add_task(0, &json!({"title":"Benchmark SSR rewrite","mode":"external","agent":sess})));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(t1)).unwrap()["agent_id"].as_i64().unwrap();
    let (t_dep, t_own) = (hive.add_task(0, &json!({"title":"Donations UX","mode":"external","agent":sess,"depends_on":[t1]})), hive.add_task(0, &json!({"title":"Owner review","mode":"external","agent":sess,"assignee":"owner"})));
    hive.reconcile_statuses();
    assert_eq!((s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]).as_str(), hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64(), crate::db::ops::session_tasks(&hive, sess, true).iter().find(|t| t["id"] == t_own).unwrap()["assignee"].as_str()), ("working", Some(t2), Some("owner")));
    hive.end_task(t2, &json!({"done":false,"why":"Review","need":"Approve"})).unwrap(); hive.reconcile_statuses();
    assert_eq!((s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]).as_str(), hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64()), ("working", Some(t1)));
    hive.db.run("update tasks set status='open' where id=?", args!(t2)); hive.external_idle(aid);
    let nudges = hive.db.all("select text from messages where to_agent=? and kind='inbox' and seen=0", args!(aid));
    assert!(nudges.len() == 1 && s(&nudges[0]["text"]).contains("PARALLEL SUBAGENT COMMAND") && s(&nudges[0]["text"]).contains(&format!("#{t1}")) && s(&nudges[0]["text"]).contains(&format!("#{t2}")) && !s(&nudges[0]["text"]).contains(&format!("#{t_dep}")) && !s(&nudges[0]["text"]).contains(&format!("#{t_own}")));
    hive.db.run("update messages set seen=1 where to_agent=?", args!(aid)); assert!(!hive.maybe_nudge_abandoned_external_tasks(aid));
    let c1 = hive.add_task(0, &json!({"title":"Human only","mode":"external","agent":"antigravity:sess-clean","assignee":"owner"}));
    let aid2 = hive.db.get("select agent_id from tasks where id=?", args!(c1)).unwrap()["agent_id"].as_i64().unwrap();
    let _c2 = hive.add_task(0, &json!({"title":"Wait dep","mode":"external","agent":"antigravity:sess-clean","depends_on":[c1]}));
    hive.external_idle(aid2); assert!(hive.db.all("select id from messages where to_agent=? and kind='inbox' and seen=0", args!(aid2)).is_empty());
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn orphaned_external_sibling_tasks_demote_to_open_while_active_subagents_stay_working() {
    let state = std::env::temp_dir().join(format!("hive-ext-orphan-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (sess, ts, m) = ("antigravity:sess-orphan", now(), 60_000i64);
    let t_fresh = hive.add_task(0, &json!({"title":"Untouched sibling task","mode":"external","agent":sess}));
    let t_worked = hive.add_task(0, &json!({"title":"Previously worked then abandoned","mode":"external","agent":sess}));
    let t_sub_ok = hive.add_task(0, &json!({"title":"Active subagent task","mode":"external","agent":sess}));
    let t_sub_old = hive.add_task(0, &json!({"title":"Stale vanished subagent task","mode":"external","agent":sess}));
    let t_head = hive.add_task(0, &json!({"title":"Current parent head task","mode":"external","agent":sess}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(t_head)).unwrap()["agent_id"].as_i64().unwrap();
    // Backdate creation/start timestamps and seed realistic activity & subagent logs.
    for (tid, age) in [(t_fresh, 9), (t_worked, 14), (t_sub_ok, 10), (t_sub_old, 40), (t_head, 12)] {
        hive.db.run("update tasks set at=?, started_at=?, phase_changed_at=?, active_ms=0, updated=? where id=?", args!(ts - age * m, ts - age * m, ts - age * m, ts, tid));
        hive.db.run("update log set at=? where task_id=?", args!(ts - age * m, tid));
    }
    // t_worked had real work + a subagent that finished 8m ago (no active subagent now).
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Did initial pass')", args!(ts - 10 * m, aid, t_worked));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 11 * m, aid, t_worked, json!({"id":"call_w1","call_id":"call_w1","status":"working","name":"W1"}).to_string()));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 8 * m, aid, t_worked, json!({"id":"sub-w1","call_id":"call_w1","status":"done","name":"W1"}).to_string()));
    // t_sub_ok has a live working subagent within 2m (started 45s ago).
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 45_000, aid, t_sub_ok, json!({"id":"sub-live","status":"working","name":"Live Worker"}).to_string()));
    // t_sub_old had a working subagent 3m ago (>2m stale).
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 3 * m, aid, t_sub_old, json!({"id":"sub-dead","status":"working","name":"Dead Worker"}).to_string()));
    hive.tick();
    let row = |id: i64| hive.db.get("select status, started_at, active_ms, phase_changed_at, updated from tasks where id=?", args!(id)).unwrap();
    assert_eq!(s(&row(t_head)["status"]), "working", "agent current task_id stays working");
    assert_eq!(s(&row(t_sub_ok)["status"]), "working", "sibling with active working subagent stays working");
    assert_eq!((s(&row(t_fresh)["status"]).as_str(), row(t_fresh)["started_at"].as_i64(), row(t_fresh)["active_ms"].as_i64()), ("open", Some(0), Some(0)));
    assert_eq!(s(&row(t_sub_old)["status"]), "open", "sibling with >2m stale subagent demotes to open");
    let wr = row(t_worked);
    assert_eq!(s(&wr["status"]), "open");
    assert!(wr["active_ms"].as_i64().unwrap() >= 5 * m && wr["active_ms"].as_i64().unwrap() <= 7 * m, "should freeze active_ms at last activity (~6m), got {:?}", wr);
    // Subsequent external_check_in refreshes agent + head task ONLY and NEVER flips demoted open siblings back to working!
    let prev_upd = row(t_fresh)["updated"].as_i64().unwrap();
    hive.external_check_in(aid);
    assert_eq!((s(&row(t_fresh)["status"]).as_str(), row(t_fresh)["updated"].as_i64(), s(&row(t_worked)["status"]).as_str(), s(&row(t_head)["status"]).as_str()), ("open", Some(prev_upd), "open", "working"));
    // Enriched timing stays frozen on demoted open tasks (no fake growing stopwatch).
    let mut snap = vec![wr.clone(), row(t_fresh)];
    snap[0]["id"] = json!(t_worked); snap[1]["id"] = json!(t_fresh);
    crate::db::manager_autopsy::enrich_tasks_timing(&hive, &mut snap, ts + 20 * m);
    assert_eq!((snap[0]["active_ms"].as_i64(), snap[1]["active_ms"].as_i64()), (wr["active_ms"].as_i64(), Some(0)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn agy_wake_guards_and_single_coordinator_lease_prevent_dual_race() {
    let state = std::env::temp_dir().join(format!("hive-dual-coord-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8800".into());
    let tok = "l".repeat(48);
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac:test", now()));
    let tid = hive.add_task(0, &json!({"title":"Dual coordinator test","quote":"q","mode":"external","agent":"antigravity:desk-1","project":"demo"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
    hive.db.run("update agents set thread='cli-saved-9', status='working' where id=?", args!(aid));

    // 1. try_resume_external_cli_detail returns Err("busy") when recently active EVEN WHEN agents.thread is non-empty.
    let m1 = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: wait for active turn',0)", args!(now(), aid, tid));
    hive.external_check_in(aid);
    assert_eq!(hive.try_resume_external_cli_detail("antigravity:desk-1", tid, m1, "From owner: wait for active turn"), Err("busy"));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(m1)).unwrap()["seen"].as_i64(), Some(0));
    hive.db.run("update messages set seen=1 where id=?", args!(m1));

    // 2. remote_agy_wake_cmd checks SQLite CASCADE_RUN_STATUS_RUNNING even with non-empty SAVED and uses 60s dual transcript guard.
    let wake_cmd = Hive::remote_agy_wake_cmd("desk-1", "cli-saved-9", "", &state.to_string_lossy(), "hi", "seed");
    assert!(!wake_cmd.contains("[ -z \"$SAVED\" ] && [ -f \"$DB\" ]") && wake_cmd.contains("<=60") && !wake_cmd.contains("<=20") && wake_cmd.contains(".gemini/antigravity/brain/$SID/.system_generated/logs/transcript.jsonl") && wake_cmd.contains(".gemini/antigravity-cli/brain/$SAVED/.system_generated/logs/transcript.jsonl"), "unexpected wake_cmd: {wake_cmd}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp = state.join("wake-home");
        let bin_dir = tmp.join(".local/bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let stub_agy = bin_dir.join("agy");
        std::fs::write(&stub_agy, "#!/bin/sh\nif [ \"$1\" = \"login\" ] || [ \"$1\" = \"conversations\" ]; then exit 0; fi\necho '{\"event\":\"init\",\"conversation_id\":\"stub-cli-99\"}'\n").unwrap();
        std::fs::set_permissions(&stub_agy, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desk_tf = tmp.join(".gemini/antigravity/brain/desk-1/.system_generated/logs/transcript.jsonl");
        let cli_tf = tmp.join(".gemini/antigravity-cli/brain/cli-saved-9/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(desk_tf.parent().unwrap()).unwrap();
        std::fs::create_dir_all(cli_tf.parent().unwrap()).unwrap();
        std::fs::write(&desk_tf, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"thinking\"}\n").unwrap();
        let set_age = |p: &std::path::Path, age_secs: i64| {
            let py = format!("import os,sys,time; t=time.time()-{}; os.utime(sys.argv[1],(t,t))", age_secs);
            assert!(std::process::Command::new("python3").args(["-c", &py, &p.to_string_lossy()]).status().unwrap().success());
        };
        let run_wake = || std::process::Command::new("/bin/sh").env("HOME", &tmp).args(["-c", &wake_cmd]).output().unwrap();
        // 35s-old Desktop transcript still blocks wake under 60s window.
        set_age(&desk_tf, 35);
        let o1 = run_wake();
        assert!(!o1.status.success() && String::from_utf8_lossy(&o1.stdout).contains("HIVE_WAKE_BUSY"), "expected 35s Desktop transcript busy: {:?}", o1);
        // Stale Desktop transcript (>60s) + fresh 30s CLI transcript still blocks wake.
        set_age(&desk_tf, 90);
        std::fs::write(&cli_tf, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"cli thinking\"}\n").unwrap();
        set_age(&cli_tf, 30);
        let o2 = run_wake();
        assert!(!o2.status.success() && String::from_utf8_lossy(&o2.stdout).contains("HIVE_WAKE_BUSY"), "expected 30s CLI transcript busy: {:?}", o2);
        // Both transcripts stale (>60s) -> live wait-inbox PID STILL blocks wake and bumps inbox-dirty.json!
        set_age(&cli_tf, 90);
        let wp = tmp.join(".config/hive/wait-inbox-desk-1.pid");
        std::fs::create_dir_all(wp.parent().unwrap()).unwrap();
        std::fs::write(&wp, std::process::id().to_string()).unwrap();
        let o_wi = run_wake();
        assert!(!o_wi.status.success() && String::from_utf8_lossy(&o_wi.stdout).contains("HIVE_WAKE_BUSY") && tmp.join(".config/hive/inbox-dirty.json").is_file(), "expected live wait-inbox PID busy: {:?}", o_wi);
        std::fs::remove_file(&wp).unwrap();
        let o3 = run_wake();
        assert!(o3.status.success() && String::from_utf8_lossy(&o3.stdout).contains("HIVE_CLI_THREAD:stub-cli-99"), "expected wake ok: {:?}", o3);
        // Stale transcripts + SQLite CASCADE_RUN_STATUS_RUNNING STILL blocks wake even with SAVED="cli-saved-9";
        // IDLE + stale transcripts + NO wait-inbox PID MUST proceed to wake (zero 15m stranding!).
        if std::process::Command::new("sqlite3").arg("--version").output().is_ok_and(|o| o.status.success()) {
            let db_p = tmp.join(".gemini/antigravity/conversation_summaries.db");
            let sql = "create table conversation_summaries(conversation_id text, status text, killed integer); insert into conversation_summaries values('desk-1','CASCADE_RUN_STATUS_RUNNING',0);";
            assert!(std::process::Command::new("sqlite3").args([&db_p.to_string_lossy(), sql]).status().unwrap().success());
            let stub_pgrep = bin_dir.join("pgrep");
            std::fs::write(&stub_pgrep, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&stub_pgrep, std::fs::Permissions::from_mode(0o755)).unwrap();
            let o4 = run_wake();
            assert!(!o4.status.success() && String::from_utf8_lossy(&o4.stdout).contains("HIVE_WAKE_BUSY"), "expected SQLite RUNNING busy even with non-empty SAVED: {:?}", o4);
            let sql_idle = "update conversation_summaries set status='CASCADE_RUN_STATUS_IDLE' where conversation_id='desk-1';";
            assert!(std::process::Command::new("sqlite3").args([&db_p.to_string_lossy(), sql_idle]).status().unwrap().success());
            let o5 = run_wake();
            assert!(o5.status.success() && String::from_utf8_lossy(&o5.stdout).contains("HIVE_CLI_THREAD:stub-cli-99"), "expected IDLE + stale TF + no wait-inbox wake ok: {:?}", o5);
        }
    }

    // 3. Single-coordinator lease state machine across /api/inbox, /api/tasks, /api/sessions, handoff(list), inspect.
    let get = |path: &str, qs: &[(&str, &str)]| -> Value {
        let res = crate::api::handle(&hive, crate::http::Req {
            method: "GET".into(), path: path.into(),
            query: qs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            headers: [("host".into(), "127.0.0.1:8800".into()), ("authorization".into(), format!("Bearer {tok}"))].into_iter().collect(),
            body: vec![], peer: "127.0.0.1".into(),
        });
        assert_eq!(res.status, 200, "GET {path} failed: {}", String::from_utf8_lossy(&res.body));
        serde_json::from_slice(&res.body).unwrap()
    };
    hive.external_idle(aid);
    assert!(hive.active_coordinator(aid).is_none());
    // CLI acquires when idle; competing CLI conflicts.
    let r_cli = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-1"), ("primary", "0")]);
    assert_eq!((r_cli["active_coordinator"].as_str(), r_cli.get("coordinator_conflict")), (Some("cli-1"), None));
    let r_cli2 = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-2"), ("primary", "0")]);
    assert_eq!((r_cli2["coordinator_conflict"].as_bool(), r_cli2["active_coordinator"].as_str(), r_cli2["messages"].as_array().unwrap().len()), (Some(true), Some("cli-1"), 0));
    // Desktop (primary=1) preempts CLI cleanly.
    let r_desk = get("/api/inbox", &[("session", "desk-1"), ("runtime", "desk-1"), ("primary", "1")]);
    assert_eq!((r_desk["active_coordinator"].as_str(), r_desk.get("coordinator_conflict")), (Some("desk-1"), None));
    // Owner message arrives; displaced CLI gets empty messages + conflict, leaves seen=0 intact, and cannot idle Desktop.
    let m2 = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: ship cleanly',0)", args!(now(), aid, tid));
    let r_disp = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-1"), ("primary", "0")]);
    assert_eq!((r_disp["coordinator_conflict"].as_bool(), r_disp["active_coordinator"].as_str(), r_disp["messages"].as_array().unwrap().len()), (Some(true), Some("desk-1"), 0));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(m2)).unwrap()["seen"].as_i64(), Some(0));
    let r_disp_idle = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-1"), ("primary", "0"), ("idle", "1")]);
    assert_eq!((r_disp_idle["coordinator_conflict"].as_bool(), hive.active_coordinator(aid)), (Some(true), Some(("desk-1".into(), true))));
    // Desktop drains the unread message cleanly.
    let r_drain = get("/api/inbox", &[("session", "desk-1"), ("runtime", "desk-1"), ("primary", "1")]);
    assert_eq!((r_drain["active_coordinator"].as_str(), r_drain["messages"].as_array().unwrap().len(), hive.db.get("select seen from messages where id=?", args!(m2)).unwrap()["seen"].as_i64()), (Some("desk-1"), 1, Some(1)));
    // task_status endpoints (/api/tasks/{id}, /api/tasks?session=...), /api/sessions, handoff(list), and inspect expose active_coordinator.
    let t_detail = get(&format!("/api/tasks/{tid}"), &[]);
    assert_eq!((t_detail["task"]["active_coordinator"].as_str(), t_detail["task"]["coordinator_primary"].as_bool()), (Some("desk-1"), Some(true)));
    let t_list = get("/api/tasks", &[("session", "desk-1")]);
    assert_eq!((t_list[0]["active_coordinator"].as_str(), t_list[0]["coordinator_primary"].as_bool()), (Some("desk-1"), Some(true)));
    let s_list = get("/api/sessions", &[]);
    let s_row = s_list.as_array().unwrap().iter().find(|r| r["id"].as_i64() == Some(tid)).unwrap();
    assert_eq!((s_row["active_coordinator"].as_str(), s_row["coordinator_primary"].as_bool()), (Some("desk-1"), Some(true)));
    let h_list: Vec<Value> = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action":"list"}), 0, 0).unwrap())).unwrap();
    let h_row = h_list.iter().find(|r| r["id"].as_i64() == Some(tid)).unwrap();
    assert_eq!((h_row["active_coordinator"].as_str(), h_row["coordinator_primary"].as_bool()), (Some("desk-1"), Some(true)));
    let insp: Value = serde_json::from_str(&hive.run_orchestrator_tool("inspect", &json!({"kind":"task","id":tid})).1).unwrap();
    assert_eq!((insp["task"]["active_coordinator"].as_str(), insp["task"]["coordinator_primary"].as_bool()), (Some("desk-1"), Some(true)));
    // Legacy hook without runtime= param remains backward compatible.
    assert!(get("/api/inbox", &[("session", "desk-1")]).get("coordinator_conflict").is_none());
    // Desktop goes idle -> shrinks primary=true lease to 15s handoff grace (still blocks immediate CLI wake & seen=1, then expires cleanly).
    let _ = get("/api/inbox", &[("session", "desk-1"), ("runtime", "desk-1"), ("primary", "1"), ("idle", "1")]);
    assert_eq!(hive.active_coordinator(aid), Some(("desk-1".into(), true)));
    let lease_age_ms = now().saturating_sub(hive.coordinator_leases.lock().unwrap().get(&aid).unwrap().2);
    assert!((160_000..=179_000).contains(&lease_age_ms), "expected ~15s remaining handoff grace, age={lease_age_ms}ms");
    let m3 = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: stay on desktop',0)", args!(now(), aid, tid));
    assert_eq!(hive.try_resume_external_cli_detail("antigravity:desk-1", tid, m3, "From owner: stay on desktop"), Err("busy"));
    assert_eq!(hive.db.get("select seen from messages where id=?", args!(m3)).unwrap()["seen"].as_i64(), Some(0));
    // Zero-swallow requeue: if a CLI wake marked messages seen=1 within 60s and then hits coordinator_conflict on !primary, seen resets to 0!
    let m_sw = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: never swallow',1)", args!(now(), aid, tid));
    hive.last_cli_wake_msgs.lock().unwrap().insert(aid, (now(), vec![m_sw]));
    let r_still_blocked = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-2"), ("primary", "0")]);
    assert_eq!((r_still_blocked["coordinator_conflict"].as_bool(), r_still_blocked["active_coordinator"].as_str(), hive.db.get("select seen from messages where id=?", args!(m_sw)).unwrap()["seen"].as_i64()), (Some(true), Some("desk-1"), Some(0)));
    // Once primary TTL expires naturally, cli-2 can acquire cleanly; when secondary cli-2 goes idle, its lease releases immediately.
    hive.coordinator_leases.lock().unwrap().insert(aid, ("desk-1".into(), true, now() - 200_000));
    assert!(hive.active_coordinator(aid).is_none());
    let r_next = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-2"), ("primary", "0")]);
    assert_eq!((r_next["active_coordinator"].as_str(), r_next.get("coordinator_conflict")), (Some("cli-2"), None));
    let _ = get("/api/inbox", &[("session", "desk-1"), ("runtime", "cli-2"), ("primary", "0"), ("idle", "1")]);
    assert!(hive.active_coordinator(aid).is_none());
    // Inflight wake guard serializes concurrent wakes for the same agent.
    assert!(hive.external_wake_inflight.lock().unwrap().insert(aid));
    let m4 = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: inflight',0)", args!(now(), aid, tid));
    assert_eq!(hive.try_resume_external_cli_detail("antigravity:desk-1", tid, m4, "From owner: inflight"), Err("busy"));
    hive.external_wake_inflight.lock().unwrap().remove(&aid);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn home_prompt_adopts_root_task_without_duplicates_and_closes_cleanly() {
    let hive = make_test_hive();

    // 1. Single-ask Home prompt -> adopts root task in place (1 task total, never 2) and closes cleanly via end_tasks + end_turn.
    let req1 = hive.db.run("insert into requests(text, node, context, status, at) values('Fix Home badge count','mac','{}','direct',?)", args!(now()));
    let root1 = hive.add_task(req1, &json!({"title":"Fix Home badge count","quote":"Fix Home badge count","nodes":["vm"],"mode":"direct","status":"working"}));
    let aid1 = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Home badge','working',?,?)", args!(root1, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid1, root1));
    let add1: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Fix Home unread badge count","quote":"Fix Home badge count","estimated_mins":10}), aid1, root1).unwrap())).unwrap();
    assert_eq!(add1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!((add1["tasks"][0]["id"].as_i64(), add1["tasks"][0]["adopted_root"].as_bool(), add1["tasks"][0]["status"].as_str()), (Some(root1), Some(true), Some("working")));
    let cnt1 = hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped'", args!(aid1)).unwrap()["n"].as_i64().unwrap();
    assert_eq!(cnt1, 1, "1-ask Home prompt must produce exactly 1 task total");
    let end1: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task": root1, "done": true, "outcome": "Fixed unread badge count and added regression tests."}), aid1, root1).unwrap())).unwrap();
    assert_eq!((end1["ok"].as_bool(), end1["updated"][0]["id"].as_i64(), end1["updated"][0]["status"].as_str()), (Some(true), Some(root1), Some("done")));
    // Subsequent end_turn must NOT overwrite the rich end_tasks outcome on the already-closed adopted root.
    hive.last.lock().unwrap().insert(aid1, json!({"done": true, "outcome": "Done.", "reply": "All set."}).to_string());
    hive.after_turn(aid1, root1, "completed", None);
    let r1 = hive.db.get("select status, outcome, title, title_refined from tasks where id=?", args!(root1)).unwrap();
    assert_eq!((s(&r1["status"]).as_str(), s(&r1["outcome"]).as_str(), s(&r1["title"]).as_str(), r1["title_refined"].as_i64()), ("done", "Fixed unread badge count and added regression tests.", "Fix Home unread badge count", Some(1)));

    // 2. Two-ask Home prompt -> adopts root for ask 1 and inserts 1 checklist row for ask 2 (2 tasks total, never 3).
    let req2 = hive.db.run("insert into requests(text, node, context, status, at) values('Fix sidebar width and add dark theme toggle','mac','{}','direct',?)", args!(now()));
    let root2 = hive.add_task(req2, &json!({"title":"Fix sidebar width and add dark theme toggle","quote":"Fix sidebar width and add dark theme toggle","nodes":["vm"],"mode":"direct","status":"working"}));
    let aid2 = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Sidebar & Theme','working',?,?)", args!(root2, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid2, root2));
    let add2: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[
        {"title":"Fix sidebar width","quote":"Fix sidebar width","estimated_mins":10,"writes":["ui/sidebar.css"]},
        {"title":"Add dark theme toggle","quote":"add dark theme toggle","estimated_mins":15,"after":0}
    ]}), aid2, root2).unwrap())).unwrap();
    let tasks2 = add2["tasks"].as_array().unwrap();
    assert_eq!(tasks2.len(), 2);
    assert_eq!((tasks2[0]["id"].as_i64(), tasks2[0]["adopted_root"].as_bool()), (Some(root2), Some(true)));
    let ck2 = tasks2[1]["id"].as_i64().unwrap();
    assert_ne!(ck2, root2);
    assert_eq!(tasks2[1]["depends_on"], json!([root2]));
    let cnt2 = hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped'", args!(aid2)).unwrap()["n"].as_i64().unwrap();
    assert_eq!(cnt2, 2, "2-ask Home prompt must produce exactly 2 tasks total, never 3");
    assert!(hive.tool_inner("end_tasks", &json!({"task": root2, "done": true, "outcome": "Fixed sidebar width."}), aid2, root2).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck2, "done": true, "outcome": "Added dark theme toggle."}), aid2, root2).is_ok());
    let done_cnt2 = hive.db.get("select count(*) as n from tasks where agent_id=? and status='done'", args!(aid2)).unwrap()["n"].as_i64().unwrap();
    assert_eq!(done_cnt2, 2);
}

#[test]
fn session_title_never_renames_task_and_checklist_end_turn_never_duplicates_root_outcome() {
    let hive = make_test_hive();
    let old_ts = 1_795_283_322_250i64;
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Add newsletter subscribe form','mac','{}','direct',?)", args!(old_ts));
    let root = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,mode,outcome,at,updated,completed_at,reviewed_at) values(?,'agenticaiuw','Add newsletter subscribe form','Add newsletter subscribe form','[\"vm\"]','normal','done','direct','Newsletter form is live on the Hub.',?,?,?,?)",
        args!(req, old_ts, old_ts, old_ts, old_ts),
    );
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'agy','worker','claude:hub','done',?,?)", args!(root, old_ts, old_ts));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));

    // 1. Setting/renaming session_title updates agents.session_title ONLY — NEVER overwrites tasks.title ("Agentic AI Hub" must never replace a task's title).
    assert!(crate::ops::refine_initial_session_title(&hive, root, "Agentic AI Hub"));
    assert_eq!(s(&hive.db.get("select session_title from agents where id=?", args!(aid)).unwrap()["session_title"]), "Agentic AI Hub");
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(root)).unwrap()["title"]), "Add newsletter subscribe form");
    crate::ops::rename_task_session(&hive, root, "Hub Platform", "").unwrap();
    assert_eq!(s(&hive.db.get("select session_title from agents where id=?", args!(aid)).unwrap()["session_title"]), "Hub Platform");
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(root)).unwrap()["title"]), "Add newsletter subscribe form");

    // 2. Follow-up creates checklist task, closes it via end_tasks, then ends turn via end_turn:
    //    root task must NEVER be overwritten, bumped to now, marked unread, or given a duplicate revision.
    hive.log(aid, root, 0, "owner", "how many people did my two previous emails reach and also check second ask");
    let ck1 = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":"Check recipient count of two previous emails","quote":"how many people did my two previous emails reach","estimated_mins":5}), aid, root).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let ans = "**303 of 403** recipients were reached on each of the two Winter AI Chit Chat emails because two suppressed addresses failed batches 5 and 6.";
    hive.tool_inner("end_tasks", &json!({"task": ck1, "done": true, "outcome": ans}), aid, root).unwrap();
    // Simulate legacy root temporarily set to working during a follow-up turn; finish() must still preserve root untouched.
    hive.db.run("update tasks set status='working' where id=?", args!(root));
    assert!(hive.finish(aid, root, &json!({"done": true, "outcome": ans, "reply": ans})));
    let r_after = hive.db.get("select status, outcome, updated, reviewed_at from tasks where id=?", args!(root)).unwrap();
    let rev_cnt = hive.db.get("select count(*) as c from task_outcome_revisions where task_id=?", args!(root)).unwrap()["c"].as_i64().unwrap();
    assert_eq!((s(&r_after["status"]).as_str(), s(&r_after["outcome"]).as_str(), r_after["updated"].as_i64(), rev_cnt), ("done", "Newsletter form is live on the Hub.", Some(old_ts), 0));
    assert!(r_after["reviewed_at"].as_i64().unwrap_or(0) >= old_ts, "root task must remain read");

    // 3. Repeating the exact same substantive answer in a second sibling checklist task is rejected.
    let ck2 = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":"Second task","quote":"check second ask","estimated_mins":5}), aid, root).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let dup_err = hive.tool_inner("end_tasks", &json!({"task": ck2, "done": true, "outcome": ans}), aid, root).unwrap_err();
    assert!(dup_err.contains("Duplicate outcome rejected"), "got: {dup_err}");

    // 4. end_schema() no longer tells workers to put the full answer in Workspace/reply.
    let es = super::end_schema();
    assert!(!s(&es["properties"]["reply"]["description"]).contains("Full answer shown in Workspace"));
}

#[test]
fn scheduler_unread_capacity_redirect_and_dropped_prereq_guards() {
    let hive = make_test_hive();
    let (ts, old, m) = (now(), now() - 600_000, 60_000i64);
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
    let mk_a = |st: &str, t: i64| hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','W',?,?,?)", args!(st, t, t));
    let mk_t = |aid: i64, title: &str, st: &str, mode: &str, t: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo',?,'q','[\"vm\"]','normal',?,?,?,?,?)", args!(title, st, aid, mode, t, t));
    // 1. #4017: Equivalent re-pause, turn-scoped checklist finish, and equivalent done re-close stay Read; new blockers/links mark Unread.
    let aid = mk_a("working", old);
    let root = { let id = mk_t(aid, "Push release", "needs", "direct", old); hive.db.run("update tasks set why='Need GitHub OAuth token to push release', need='Provide GitHub OAuth token', outcome='Release branch prepared and verified.', updated=?, reviewed_at=? where id=?", args!(old, old, id)); hive.db.run("update agents set task_id=? where id=?", args!(id, aid)); id };
    let revs = || hive.db.get("select count(*) as c from task_outcome_revisions where task_id=?", args!(root)).unwrap()["c"].as_i64().unwrap();
    assert!(hive.finish(aid, root, &json!({"done":false,"why":"Still waiting on GitHub OAuth token to push the release","need":"Please provide your GitHub OAuth token","outcome":"Release branch prepared and verified."})));
    let r1 = hive.db.get("select status, why, updated, reviewed_at from tasks where id=?", args!(root)).unwrap();
    assert_eq!((s(&r1["status"]).as_str(), s(&r1["why"]).as_str(), r1["updated"].as_i64(), r1["reviewed_at"].as_i64(), revs()), ("needs", "Need GitHub OAuth token to push release", Some(old), Some(old), 0));
    hive.with_evidence_mut(aid, |ev| ev.turn_started_at = ts - 1_000);
    let side = mk_t(aid, "Side check", "done", "checklist", ts);
    hive.db.run("update tasks set outcome='Checked logs.', completed_at=? where id=?", args!(ts, side));
    assert!(hive.finish(aid, root, &json!({"done":false,"why":"Root still paused","need":"Waiting on earlier question"})));
    assert_eq!((hive.db.get("select reviewed_at from tasks where id=?", args!(root)).unwrap()["reviewed_at"].as_i64(), revs()), (Some(old), 0));
    assert!(hive.finish(aid, root, &json!({"done":false,"why":"Blocked on Stripe billing webhook secret","need":"Paste Stripe webhook secret"})));
    let r3 = hive.db.get("select why, updated, reviewed_at from tasks where id=?", args!(root)).unwrap();
    assert!(s(&r3["why"]).contains("Stripe") && r3["reviewed_at"].as_i64() == Some(0) && r3["updated"].as_i64().unwrap_or(0) > old);
    let done_t = mk_t(aid, "Audit metrics", "done", "checklist", old);
    hive.db.run("update tasks set outcome='Verified latency benchmark under 120ms across all endpoints.', completed_at=?, updated=?, reviewed_at=? where id=?", args!(old, old, old, done_t));
    assert!(hive.finish(aid, done_t, &json!({"done":true,"outcome":"Verified the latency benchmark is under 120ms across all endpoints."})));
    assert_eq!(hive.db.get("select reviewed_at from tasks where id=?", args!(done_t)).unwrap()["reviewed_at"].as_i64(), Some(old));
    assert!(hive.finish(aid, done_t, &json!({"done":true,"outcome":"Verified latency benchmark under 120ms with ![chart](/api/files/bench.png)."})));
    assert_eq!(hive.db.get("select reviewed_at from tasks where id=?", args!(done_t)).unwrap()["reviewed_at"].as_i64(), Some(0));
    // 2. #4025/#4581: Direct-worker stale/over-capacity working checklists demote to open; start_tasks enforces strict 1:1 subagent parity.
    let aid2 = mk_a("working", ts);
    let root2 = mk_t(aid2, "Root2", "working", "direct", ts);
    hive.db.run("update agents set task_id=? where id=?", args!(root2, aid2));
    let mk_ck = |title: &str, st: &str, age_m: i64| { let t = mk_t(aid2, title, st, "checklist", ts - age_m * m); hive.db.run("update tasks set started_at=?, phase_changed_at=?, updated=? where id=?", args!(if st == "working" { ts - age_m * m } else { 0 }, ts - age_m * m, ts - age_m * m, t)); t };
    let (c1, c2, c3) = (mk_ck("Old 1", "working", 6), mk_ck("Old 2", "working", 5), mk_ck("Old 3", "working", 4));
    hive.tick();
    assert_eq!((st_of(c1).as_str(), st_of(c2).as_str(), st_of(c3).as_str()), ("open", "open", "working"));
    hive.db.run("update agents set status='idle' where id=?", args!(aid2));
    hive.db.run("update tasks set updated=? where id=?", args!(ts, c3));
    hive.tick();
    assert_eq!(st_of(c3), "open");
    hive.db.run("update agents set status='working' where id=?", args!(aid2));
    let (s1, s2, s3) = (mk_ck("S1", "open", 1), mk_ck("S2", "open", 1), mk_ck("S3", "open", 1));
    assert!(crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": s1})).unwrap()["demoted_to_open"].as_array().unwrap().is_empty());
    assert_eq!((crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": s2})).unwrap()["demoted_to_open"].clone(), st_of(s1).as_str(), st_of(s2).as_str()), (json!([s1]), "open", "working"));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Sub','vm',?,'direct',?)", args!(json!({"parent_task_id": root2}).to_string(), ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(?,'demo','Sub','q','[\"vm\"]','normal','working','direct',?,?)", args!(sub_req, ts, ts));
    assert_eq!(crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": s1})).unwrap()["demoted_to_open"].clone(), json!([s2]));
    let sub_req2 = hive.db.run("insert into requests(text,node,context,status,at) values('Sub2','vm',?,'direct',?)", args!(json!({"parent_task_id": root2}).to_string(), ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(?,'demo','Sub2','q','[\"vm\"]','normal','working','direct',?,?)", args!(sub_req2, ts, ts));
    assert!(crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": s3})).unwrap()["demoted_to_open"].as_array().unwrap().is_empty());
    assert_eq!((st_of(s2).as_str(), st_of(s1).as_str(), st_of(s3).as_str()), ("open", "working", "working"));
    // 3. #4191 & #4196: New owner prompt NEVER demotes active working checklists while still injecting the session task reminder; ALL dropped prereqs auto-clear to open with zero owner needs escalation.
    let aid3 = mk_a("idle", ts);
    let root3 = mk_t(aid3, "Root3", "done", "direct", ts);
    hive.db.run("update tasks set outcome='Done', completed_at=? where id=?", args!(ts, root3));
    hive.db.run("update agents set task_id=? where id=?", args!(root3, aid3));
    let (ck_w, _) = (mk_t(aid3, "Build billing export", "working", "checklist", ts), mk_t(aid3, "Update docs", "open", "checklist", ts));
    hive.message_task(root3, 0, "Now fix the login modal alignment", "owner").unwrap();
    let mi = s(&hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid3)).unwrap()["text"]);
    assert!(st_of(ck_w) == "working" && mi.contains("Active/interrupted session tasks — do NOT stop or silently abandon") && mi.contains("Build billing export") && mi.contains("Update docs"));
    let dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,at,updated) values(0,'demo','Set up staging database','q','[\"vm\"]','normal','dropped',?,?)", args!(ts, ts));
    let (w1, w2) = (hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,depends_on,at,updated) values(0,'demo','Run migrations','q','[\"vm\"]','normal','waiting_on',?,?,?)", args!(dep, ts, ts)), hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,depends_on,at,updated) values(0,'demo','Seed fixtures','q','[\"vm\"]','normal','waiting_on',?,?,?)", args!(dep, ts, ts)));
    hive.tick();
    assert!(matches!(st_of(w1).as_str(), "open" | "working") && matches!(st_of(w2).as_str(), "open" | "working"));
    assert_eq!((hive.db.get("select depends_on from tasks where id=?", args!(w1)).unwrap()["depends_on"].as_i64(), crate::ops::open_clarify_for(&hive, w1).is_null()), (Some(0), true));
    let hlog = s(&hive.db.get("select text from log where task_id=? and who='scheduler_notice' order by id desc limit 1", args!(w1)).unwrap()["text"]);
    assert!(hlog.contains("Set up staging database") && hlog.contains("Run migrations"));
    assert_eq!(hive.db.all("select id from log where who='handoff' and task_id in (?,?)", args!(w1, w2)).len(), 0);
}

#[test]
fn mac_background_window_guard_blocks_popups_and_allows_safe_or_takeover() {
    let hive = make_test_hive();
    let tools_json = json!([{"name":"mac_shell","inputSchema":{"type":"object","properties":{}}},{"name":"mac_apple","inputSchema":{"type":"object","properties":{}}}]).to_string();
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('mac-g','mac','Mac','',?,?,'1')", args!(tools_json, now()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',1,1)", &[]);
    let tid = hive.add_task(0, &json!({"title":"T","quote":"q","nodes":["mac"],"status":"working"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
    let repro = "cat << 'EOF' > /tmp/wk_repro2.swift\nimport AppKit\nimport WebKit\nlet app = NSApplication.shared\nlet win = NSWindow(contentRect: NSRect(x: -2000, y: -2000, width: 640, height: 480), styleMask: [.titled], backing: .buffered, defer: false)\nwin.orderBack(nil)\napp.run()\nEOF\nswiftc /tmp/wk_repro2.swift -o /tmp/wk_repro2 && /tmp/wk_repro2";
    for bad in [repro, "swift -e 'import AppKit; let w = NSWindow(); w.makeKeyAndOrderFront(nil); NSApplication.shared.run()'", "osascript -e 'tell application \"Safari\" to activate'", "open -a Safari", "npx playwright test --headed"] {
        let err = hive.tool_inner("mac_shell", &json!({"command": bad, "timeout": 10}), aid, tid).unwrap_err();
        assert!(err.starts_with("Blocked background macOS window launch") && Hive::is_policy_gate_error(&err), "expected block for {bad}, got: {err}");
    }
    assert!(hive.tool_inner("mac_apple", &json!({"action":"osascript","script":"tell application \"Safari\" to activate"}), aid, tid).unwrap_err().starts_with("Blocked background macOS window launch"));
    assert!(hive.db.get("select id from calls where node='mac-g'", &[]).is_none(), "blocked calls must never dispatch to Mac node");
    for safe in ["swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift", "bash automation/desktop/chat.test.sh", "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'", "rg \"NSWindow\" automation/desktop/mac/"] {
        assert!(hive.check_mac_background_window_guard("mac_shell", &json!({"command": safe}), aid).is_none(), "false positive on {safe}");
    }
    assert!(hive.check_mac_background_window_guard("mac_apple", &json!({"action":"list_reminders"}), aid).is_none());
    hive.locks.lock().unwrap().insert("mac-g input".into(), (aid, now()));
    assert!(hive.holds_mac_takeover_lock(aid) && !hive.holds_mac_takeover_lock(aid + 1));
    assert!(hive.check_mac_background_window_guard("mac_shell", &json!({"command": "open -a Safari"}), aid).is_none());
    assert!(hive.check_mac_background_window_guard("mac_shell", &json!({"command": "open -a Safari"}), aid + 1).is_some());
}

#[test]
fn mac_background_window_guard_blocks_popups_and_allows_safe_or_takeover() {
    let hive = make_test_hive();
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('mac-g','mac','Mac','',?,?,'1')", args!(json!([{"name":"mac_shell","inputSchema":{"type":"object","properties":{}}},{"name":"mac_apple","inputSchema":{"type":"object","properties":{}}}]).to_string(), now()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',1,1)", &[]);
    let tid = hive.add_task(0, &json!({"title":"T","quote":"q","nodes":["mac"],"status":"working"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
    let repro = "cat << 'EOF' > /tmp/wk_repro2.swift\nimport AppKit\nimport WebKit\nlet app = NSApplication.shared\nlet win = NSWindow(contentRect: NSRect(x: -2000, y: -2000, width: 640, height: 480), styleMask: [.titled], backing: .buffered, defer: false)\nwin.orderBack(nil)\napp.run()\nEOF\nswiftc /tmp/wk_repro2.swift -o /tmp/wk_repro2 && /tmp/wk_repro2";
    for bad in [repro, "swift -e 'import AppKit; let w = NSWindow(); w.makeKeyAndOrderFront(nil); NSApplication.shared.run()'", "osascript -e 'tell application \"Safari\" to activate'", "open -a Safari", "npx playwright test --headed"] {
        let err = hive.tool_inner("mac_shell", &json!({"command": bad, "timeout": 10}), aid, tid).unwrap_err();
        assert!(err.starts_with("Blocked background macOS window launch") && Hive::is_policy_gate_error(&err));
    }
    assert!(hive.tool_inner("mac_apple", &json!({"action":"osascript","script":"tell application \"Safari\" to activate"}), aid, tid).unwrap_err().starts_with("Blocked background macOS window launch") && hive.db.get("select id from calls where node='mac-g'", &[]).is_none());
    for safe in ["swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift", "bash automation/desktop/chat.test.sh", "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'", "rg \"NSWindow\" automation/desktop/mac/"] { assert!(hive.check_mac_background_window_guard("mac_shell", &json!({"command": safe}), aid).is_none()); }
    hive.locks.lock().unwrap().insert("mac-g input".into(), (aid, now()));
    assert!(hive.check_mac_background_window_guard("mac_apple", &json!({"action":"list_reminders"}), aid).is_none() && hive.holds_mac_takeover_lock(aid) && !hive.holds_mac_takeover_lock(aid + 1) && hive.check_mac_background_window_guard("mac_shell", &json!({"command": "open -a Safari"}), aid).is_none() && hive.check_mac_background_window_guard("mac_shell", &json!({"command": "open -a Safari"}), aid + 1).is_some());
}

#[path = "tests_recovery_hygiene.rs"]
mod recovery_hygiene_tests;

#[path = "tests_steer.rs"]
mod steer_tests;

