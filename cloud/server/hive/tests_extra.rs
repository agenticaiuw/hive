use super::*;
use crate::db::Db;
fn make_test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
#[test]
fn threading_step_diffs_effects_retire_and_unique_screenshots() {
    let hive = make_test_hive();
    let nt_req = hive.db.run("insert into requests(text, node, context, status, at) values('Session prompt','mac','{}','done',?)", args!(now()));
    let nt_tid = hive.add_task(nt_req, &json!({"title":"Session root","quote":"Session prompt","nodes":["vm"],"mode":"direct"}));
    let nt_aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(nt_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(nt_aid, nt_tid));
    let evs = super::runner::StreamParser::default().parse(&json!({"event":"step_update","step_update":{"step_id":"s-1","step_type":"TOOL","state":"DONE","tool_info":{"name":"edit_file","parameters":{"Path":"/opt/hive/cloud/rules/mod.rs","Target":"old1\nold2","Replacement":"new1\nnew2\nnew3"},"output":"Made 1 replacement in /opt/hive/cloud/rules/mod.rs (+3/-2 lines)."}}}));
    assert!(evs.iter().any(|e| matches!(e, super::runner::Ev::Log("files", raw) if serde_json::from_str::<Value>(raw).map(|v| v["path"] == "/opt/hive/cloud/rules/mod.rs" && v["added"] == 3 && v["removed"] == 2).unwrap_or(false))));
    let add_t = |t: &str, q: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":t,"quote":q}), nt_aid, nt_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let f1_id = add_t("Build multi-store release", "Build multi-store release");
    hive.tool_inner("end_tasks", &json!({"task":f1_id,"done":false,"why":"Needs Apple sign-in","need":"Sign in to App Store Connect"}), nt_aid, nt_tid).unwrap();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(f1_id)).unwrap()["status"], "needs");
    hive.message_task_with_followup(nt_tid, 0, "> Follow up on \"Build multi-store release\"\n\nGo ahead and start", "owner", f1_id).unwrap();
    let (f2_id, s1_id, s2_id) = (add_t("Open store portals in Safari", "Open store portals"), add_t("UI task A", "UI A"), add_t("UI task B", "UI B"));
    let f2_row = hive.db.get("select follows_up_id, thread_root_id from tasks where id=?", args!(f2_id)).unwrap();
    assert_eq!((hive.db.get("select status from tasks where id=?", args!(f1_id)).unwrap()["status"].as_str(), f2_row["follows_up_id"].as_i64(), f2_row["thread_root_id"].as_i64(), crate::db::catchup_view::task_outcome_payload(&hive, f2_id).unwrap()["thread_chain"].as_array().unwrap().len()), (Some("working"), Some(f1_id), Some(f1_id), 2));
    hive.tool_inner("end_tasks", &json!({"task":s1_id,"done":true,"outcome":"Done\n![A](/api/files/proof-a.png)"}), nt_aid, nt_tid).unwrap();
    assert!(hive.tool_inner("end_tasks", &json!({"task":s2_id,"done":true,"outcome":"Done\n![B](/api/files/proof-a.png)"}), nt_aid, nt_tid).unwrap_err().contains("Duplicate visual proof"));
    hive.tool_inner("end_tasks", &json!({"task":s2_id,"done":true,"outcome":"Done\n![B](/api/files/proof-b.png)"}), nt_aid, nt_tid).unwrap();
    assert_eq!((hive_protocol::rules::classify_tool_effect("mac_shell", &json!({"command": "trash /tmp/foo"})), hive_protocol::rules::classify_tool_effect("mac_shell", &json!({"command": "rm -rf ~/Documents"})), crate::db::life_coach_ext::unuploaded_local_paths("notes. /Users/you/Library/Group Containers/shared/IMG_0018.jpeg\n/Users/you/Library/Group Containers/shared/IMG_0019.jpeg").len()), (hive_protocol::rules::EffectClass::ReversibleLocal, hive_protocol::rules::EffectClass::IrreversibleDestructive, 2));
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
    assert!(s(&hive.tool_inner("add_rule", &json!({"text":"Bind Cmd+K to open search","quote":"make Cmd+K a global shortcut here","scope":""}), aid, tid).unwrap()).contains("Scoped to folder:/Users/you/demo_project") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!("folder:/Users/you/demo_project"));
    assert!(!s(&hive.tool_inner("add_rule", &json!({"text":"Keep code minimal","quote":"minimal code","scope":"","owner_confirmed_global":true}), aid, tid).unwrap()).contains("Scoped to folder:") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!("") && !s(&hive.tool_inner("add_rule", &json!({"text":"Never mock DB in tests","quote":"apply across all projects","scope":""}), aid, tid).unwrap()).contains("Scoped to folder:") && hive.db.get("select scope from rules order by id desc limit 1", &[]).unwrap()["scope"] == json!(""));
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
    assert!(hive.prompt_for("orchestrator", &["vm".into()]).contains("life_coach(")); hive.db.run("delete from apps where slug='life-coach'", &[]);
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
