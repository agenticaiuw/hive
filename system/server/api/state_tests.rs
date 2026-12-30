use super::*;
#[test]
fn agy_desktop_brain_and_logged_subagents_merge_cleanly() {
    let dir = std::env::temp_dir().join(format!("hive-state-sub-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
    let brain = dir.join(".gemini/antigravity/brain");
    let (ptx, ctx) = (brain.join("parent-1/.system_generated/logs/transcript.jsonl"), brain.join("child-uuid-9/.system_generated/logs/transcript.jsonl"));
    std::fs::create_dir_all(ptx.parent().unwrap()).unwrap(); std::fs::create_dir_all(ctx.parent().unwrap()).unwrap();
    std::fs::write(&ptx, "{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{\"name\":\"invoke_subagent\",\"args\":{\"Role\":\"\\\"UX Auditor\\\"\",\"Prompt\":\"\\\"Inspect live sidebar layout\\\"\",\"Model\":\"\\\"flash\\\"\"}}]}\n{\"type\":\"GENERIC\",\"content\":\"Created At: now\\nCreated the following subagent:\\n{\\n  \\\"conversationId\\\": \\\"child-uuid-9\\\"\\n}\"}\n").unwrap();
    std::fs::write(&ctx, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"Fixed sidebar truncation.\"}\n").unwrap();
    let found = agy_subagents_in_dirs(&[brain], "parent-1", "Mac", false);
    assert_eq!((found.len(), found[0].0["id"].as_str(), found[0].0["name"].as_str(), found[0].0["model"].as_str(), found[0].0["summary"].as_str(), found[0].0["has_history"].as_bool()), (1, Some("child-uuid-9"), Some("UX Auditor"), Some("flash"), Some("Fixed sidebar truncation."), Some(true)));
    let (hive, ts) = (Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()), now());
    let task = json!({"id":1,"status":"idle","agent_kind":"claude","agent_name":"antigravity:parent-1","agent_thread":""});
    let logs = vec![
        json!({"id":1,"at":ts,"who":"subagent","text":json!({"id":"toolu_1","call_id":"toolu_1","name":"UX Auditor","status":"working","prompt":"Inspect live sidebar layout and spacing"}).to_string()}),
        json!({"id":2,"at":ts+500,"who":"subagent","text":json!({"id":"child-uuid-9","name":"","status":"done","model":"gemini-4-neon","prompt":"Inspect live sidebar layout and spacing","summary":"Fixed sidebar truncation."}).to_string()}),
        json!({"id":3,"at":ts+600,"who":"subagent","text":json!({"id":"toolu_2","call_id":"toolu_2","name":"Mobile Fixer","status":"working","prompt":"Audit iPhone composer alignment"}).to_string()}),
    ];
    let subs = task_subagents(&hive, Some(&task), &logs, &[]);
    let (done, live) = (subs.iter().find(|x| x["id"] == "child-uuid-9").unwrap(), subs.iter().find(|x| x["id"] == "toolu_2").unwrap());
    assert_eq!((subs.len(), done["name"].as_str(), done["status"].as_str(), done["summary"].as_str(), live["status"].as_str()), (2, Some("UX Auditor"), Some("done"), Some("Fixed sidebar truncation."), Some("working")));
    assert_eq!(subs[0]["id"].as_str(), Some("toolu_2"), "working subagent must always sort above done subagent");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn subagents_sort_and_history_parse_full_agy_transcript_and_db_fallback() {
    let dir = std::env::temp_dir().join(format!("hive-state-sub-hist-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
    let (agy_home, ts) = (dir.join("agy-home-1"), now());
    let brain = agy_home.join(".gemini/antigravity-cli/brain");
    let (ptx, ctx) = (brain.join("parent-99/.system_generated/logs/transcript_full.jsonl"), brain.join("child-uuid-42/.system_generated/logs/transcript_full.jsonl"));
    std::fs::create_dir_all(ptx.parent().unwrap()).unwrap(); std::fs::create_dir_all(ctx.parent().unwrap()).unwrap();
    let full_prompt = format!("Verify the deployed donations UX and mobile grid across all breakpoints: {}", "detail ".repeat(90));
    std::fs::write(&ptx, format!("{}\n{}\n{}\n",
        json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nFix donations UX\n</USER_REQUEST>"}),
        json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"invoke_subagent","args":{"Role":"Live Donations QA Verifier","Prompt":full_prompt,"Model":"flash"}}]}),
        json!({"type":"GENERIC","content":"Created At: now\nCreated the following subagent:\n{\n  \"conversationId\": \"child-uuid-42\"\n}"}),
    )).unwrap();
    std::fs::write(&ctx, format!("{}\n{}\n{}\n{}\n{}\n{}\n",
        json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM_SDK","content":"SessionStart hook rules"}),
        json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:00:00Z sender=parent-99 priority=HIGH content={full_prompt}\n</SYSTEM_MESSAGE>")}),
        json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"read_file","args":{"Path":"\"src/App.svelte\""}},{"name":"run_command","args":{"CommandLine":"npm test"}}]}),
        json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":"<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:01:00Z sender=child-uuid-42/task-9 priority=NORMAL content=Command exited 0\n</SYSTEM_MESSAGE>"}),
        json!({"type":"PLANNER_RESPONSE","tool_calls":[{"name":"send_message","args":{"Recipient":"parent-99","Message":"Verified 0px horizontal overflow and all 99 tests passing."}}]}),
        json!({"type":"PLANNER_RESPONSE","content":"Done — reported verification to parent."}),
    )).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let (st_task, mk) = (json!({"id":9,"status":"working","agent_kind":"antigravity","agent_name":"antigravity:p-sort","agent_thread":""}), |id: &str, at: i64, st: &str, p: &str| json!({"id":1,"at":at,"who":"subagent","text":json!({"id":id,"name":id,"status":st,"prompt":p}).to_string()}));
    assert_eq!(task_subagents(&hive, Some(&st_task), &[mk("w-old", ts-50_000, "working", "A"), mk("w-new", ts-10_000, "running", "B"), mk("d-newest", ts-1_000, "done", "C"), mk("e-fail", ts-2_000, "error", "D"), mk("q-wait", ts-20_000, "queued", "E")], &[]).iter().filter_map(|x| x["id"].as_str()).collect::<Vec<_>>(), vec!["w-new", "w-old", "q-wait", "d-newest", "e-fail"]);
    let (aid, tid) = (hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:parent-99','external','working','parent-99',0,1,1)", &[]), hive.add_task(0, &json!({"title":"Parent session","provider":"antigravity"})));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));
    hive.log(aid, tid, 0, "subagent", &json!({"id":"sub-deadbeef1234","name":"Live Donations QA Verifier","status":"working","model":"flash","prompt":hive_protocol::short(&full_prompt, 400),"summary":""}).to_string());
    let task = hive.db.get("select t.*, coalesce(a.kind,'') as agent_kind, coalesce(a.name,'') as agent_name, coalesce(a.thread,'') as agent_thread from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(tid)).unwrap();
    let subs = task_subagents(&hive, Some(&task), &hive.db.all("select id, at, who, text from log where who='subagent' and task_id=?", args!(tid)), &[]);
    assert_eq!((subs.len(), subs[0]["id"].as_str(), subs[0]["prompt"].as_str().unwrap().len() > 600), (1, Some("child-uuid-42"), true));
    for qid in ["sub-deadbeef1234", "child-uuid-42"] {
        let rows = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, qid).body).unwrap()["log"].as_array().unwrap().clone();
        let owners: Vec<&str> = rows.iter().filter(|r| r["who"] == "owner").filter_map(|r| r["text"].as_str()).collect();
        assert_eq!((owners.len(), owners[0].len() > 600 && !owners[0].ends_with('…')), (1, true));
        assert!(rows.iter().any(|r| r["who"] == "tool" && r["text"].as_str().unwrap_or("").contains("src/App.svelte") && !r["text"].as_str().unwrap_or("").contains("\\\"src/App.svelte\\\"")) && rows.iter().any(|r| r["who"] == "worker" && r["text"].as_str().unwrap_or("").contains("0px horizontal overflow")));
    }
    use std::io::Write;
    writeln!(std::fs::OpenOptions::new().append(true).open(&ptx).unwrap(), "{}", json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","content":"<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-25T08:02:00Z sender=child-uuid-42 priority=HIGH content=Child report\n</SYSTEM_MESSAGE>"})).unwrap();
    assert!(!hive_protocol::read_local_transcript_delta(&agy_home, "antigravity:parent-99", tid, 0, 0).unwrap().1.iter().any(|r| r["who"] == "owner" && r["text"].as_str().unwrap_or("").contains("Child report")));
    hive.log(aid, tid, 0, "subagent", &json!({"id":"db-sub-1","name":"Remote Worker","status":"working","prompt":"Short"}).to_string());
    hive.log(aid, tid, 0, "subagent", &json!({"id":"db-sub-1","name":"Remote Worker","status":"done","prompt":"Much longer untruncated prompt for remote worker","summary":"Finished DB audit"}).to_string());
    let db_log = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, "db-sub-1").body).unwrap()["log"].as_array().unwrap().clone();
    assert_eq!((db_log.len(), db_log[0]["text"].as_str(), db_log[1]["text"].as_str()), (2, Some("Much longer untruncated prompt for remote worker"), Some("Finished DB audit")));
    let child_tid = hive.add_task(0, &json!({"title":"Child Hive task","quote":"Full child Hive brief"}));
    hive.log(0, child_tid, 0, "agent", "Child completed work");
    let ch_log = serde_json::from_slice::<Value>(&subagent_history(&hive, tid, &format!("task:{child_tid}")).body).unwrap()["log"].as_array().unwrap().clone();
    assert!(ch_log.iter().any(|r| r["who"] == "owner" && r["text"] == "Full child Hive brief") && ch_log.iter().any(|r| r["who"] == "agent" && r["text"] == "Child completed work"));
    let (t_out, t_sib) = (hive.add_task(0, &json!({"title":"Diagnose plateau","provider":"antigravity"})), hive.add_task(0, &json!({"title":"Complete Svelte 5 cutover","provider":"antigravity"})));
    hive.db.run("update tasks set agent_id=?, status='working', outcome='Real diagnosis outcome', progress='Original progress' where id=?", args!(aid, t_out)); hive.db.run("update tasks set agent_id=?, status='working', progress='' where id=?", args!(aid, t_sib));
    assert_eq!((handle_task_progress(&hive, t_out, &json!({"who":"agent","text":"Unrelated session wrap-up"})).status, handle_task_progress(&hive, t_sib, &json!({"who":"agent","text":"Unrelated session wrap-up"})).status), (200, 200));
    let r_out = hive.db.get("select outcome, progress from tasks where id=?", args!(t_out)).unwrap();
    assert_eq!((s(&r_out["outcome"]).as_str(), s(&r_out["progress"]).as_str(), s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str()), ("Real diagnosis outcome", "Original progress", ""));
    assert_eq!((handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","name":"SvelteKit Engineer","status":"working","prompt":"Finish SSR"}).to_string()})).status, handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","status":"working","heartbeat":true,"summary":"Editing src/App.svelte"}).to_string()})).status), (200, 200));
    assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str(), hive.db.all("select id from log where task_id=? and who='subagent'", args!(t_sib)).len()), ("Subagent (SvelteKit Engineer): Editing src/App.svelte", 1));
    assert_eq!(handle_task_progress(&hive, t_sib, &json!({"who":"subagent","text":json!({"id":"sub-hb-1","status":"done","summary":"Stopped"}).to_string()})).status, 200);
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_sib)).unwrap()["progress"]).as_str(), "");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn read_done_and_needs_tasks_stay_read_across_heartbeats_logs_and_metadata_touches() {
    let dir = std::env::temp_dir().join(format!("hive-state-read-sticky-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
    let hive = Arc::new(Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()));
    let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
    let api = |m: &str, p: &str, body: Value| -> (u16, Value) {
        let bytes = if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() };
        let r = crate::api::handle(&hive, crate::api::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: bytes, peer: "127.0.0.1".into() });
        (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
    };
    let aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:sess-read','external','working','sess-read',0,1,1)", &[]);
    let old = now() - 120_000;
    let t_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,progress,at,updated,mode) values(1,'demo','Build parser','Build parser','done',?,'Verified parser output.','[done] Verified parser output.',?,?,'checklist')", args!(aid, old, old));
    let t_needs = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,why,need,progress,at,updated,mode) values(1,'demo','Confirm release scope','Confirm scope','needs',?,'Initial scope proposal.','Need direction','Pick option A or B','[blocked] Pick option A or B',?,?,'checklist')", args!(aid, old, old));
    let t_work = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Active worker','Run suite','working',?,'Running suite',?,?,'checklist')", args!(aid, old, old));
    hive.log(aid, t_done, 0, "done", "Verified parser output.");
    hive.log(aid, t_needs, 0, "needs you", "Pick option A or B");

    // 1. Marking done & needs read persists reviewed_at >= max(updated, completed_at, outcome_at), advances checked_log_id, and clears unread_updates.
    for tid in [t_done, t_needs] {
        let (st, v) = api("POST", &format!("/api/tasks/{tid}/review"), json!({"reviewed": true}));
        assert_eq!((st, v["ok"].as_bool(), v["reviewed_at"].as_i64()), (200, Some(true), Some(old)));
    }
    // 1b. When completed_at > updated (e.g. preserved-timestamp finish_done), both /review and /mark-all-read MUST advance reviewed_at >= completed_at so the task never reverts to unread.
    let later = old + 27_000;
    let t_lag = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,progress,at,updated,completed_at,outcome_at,reviewed_at,mode) values(1,'demo','Lagging completed_at','q','done',?,'Done','[done] Done',?,?,?,?,?,'checklist')", args!(aid, old, old, later, old, old));
    let (st_lag, v_lag) = api("POST", &format!("/api/tasks/{t_lag}/review"), json!({"reviewed": true}));
    assert_eq!((st_lag, v_lag["ok"].as_bool(), v_lag["reviewed_at"].as_i64()), (200, Some(true), Some(later)));
    let t_lag2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,progress,at,updated,completed_at,outcome_at,reviewed_at,mode) values(1,'demo','Lagging completed_at mark-all','q','done',?,'Done','[done] Done',?,?,?,?,?,'checklist')", args!(aid, old, old, later, old, old));
    let (st_mar, v_mar) = api("POST", "/api/tasks/mark-all-read", json!({"project": "demo"}));
    assert_eq!((st_mar, v_mar["ok"].as_bool(), v_mar["updated"].as_i64()), (200, Some(true), Some(1)));
    assert!(hive.db.get("select reviewed_at from tasks where id=?", args!(t_lag2)).unwrap()["reviewed_at"].as_i64().unwrap() >= later);
    let (_, st0) = api("GET", "/api/state", Value::Null);
    let find_t = |st: &Value, id: i64| st["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap().clone();
    for tid in [t_done, t_needs] {
        let t = find_t(&st0, tid);
        assert!(t["reviewed_at"].as_i64().unwrap() >= t["updated"].as_i64().unwrap() && t["checked_at"].as_i64().unwrap() > 0 && t["checked_log_id"].as_i64().unwrap() > 0 && t["unread_updates"].as_i64() == Some(0), "task {tid} must be read with 0 unread_updates: {t}");
    }

    // 2. Background subagent heartbeats, log_only posts, tool logs, sibling view sync, start_tasks, metadata edits, and identical end_tasks retries must NOT bump updated or flip read tasks back to unread.
    for tid in [t_done, t_needs] {
        assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"subagent","text":json!({"id":"sub-bg-1","name":"Background Worker","status":"working","heartbeat":true,"summary":"Running checks"}).to_string()})).status, 200);
        assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"subagent","text":json!({"id":"sub-bg-1","name":"Background Worker","status":"done","summary":"Finished"}).to_string()})).status, 200);
        assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"agent","text":"Trailing log line","log_only":true})).status, 200);
        assert_eq!(handle_task_progress(&hive, tid, &json!({"who":"tool-item","text":"{\"tool\":\"shell\",\"status\":\"completed\"}"})).status, 200);
        assert!(ops::report_progress(&hive, crate::ops::Actor { agent_id: aid, task_id: tid, role: crate::ops::Role::Worker }, "working", "Stray progress", "").is_ok());
        assert!(ops::grant_nodes(&hive, crate::ops::Actor { agent_id: 0, task_id: 0, role: crate::ops::Role::Owner }, tid, &["mac".into()]).is_ok());
        assert!(hive.update_task_depends_on(tid, &json!([])).is_ok());
        assert!(hive.handoff_task_node(tid, "vm", "test").is_ok());
    }
    // Sibling canvas broadcast updates view_rev on sibling `needs` task WITHOUT bumping updated or flipping it unread.
    assert!(ops::set_task_view(&hive, t_work, "<main><h2>Live Board</h2></main>", &json!({})).is_ok());
    // No-op clear_view on done task and start_tasks on already-done task must also leave updated untouched.
    assert!(ops::set_task_view(&hive, t_done, "", &Value::Null).is_ok());
    assert!(crate::hive::catchup_view::start_tasks_batch(&hive, &json!({"task": t_done, "estimated_mins": 5})).is_ok());
    // Idempotent duplicate end_tasks with identical outcome/need must preserve read state.
    let opts2 = json!([{"label":"Option A"},{"label":"Option B"}]);
    hive.tool_inner("end_tasks", &json!({"tasks":[{"task":t_done,"done":true,"outcome":"Verified parser output."},{"task":t_needs,"done":false,"outcome":"Initial scope proposal.","why":"Need direction","need":"Pick option A or B","options":opts2}]}), aid, t_work).unwrap();

    for tid in [t_done, t_needs] {
        let row = hive.db.get("select status, updated, reviewed_at, progress, view_rev from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((row["updated"].as_i64(), row["reviewed_at"].as_i64()), (Some(old), Some(old)), "non-substantive touches must never bump updated or un-read task {tid}: {row}");
    }
    assert!(hive.db.get("select view_rev from tasks where id=?", args!(t_needs)).unwrap()["view_rev"].as_i64().unwrap_or(0) >= 1, "sibling needs task still receives view_rev");
    assert!(s(&hive.db.get("select progress from tasks where id=?", args!(t_needs)).unwrap()["progress"]).contains("Pick option A or B"));

    // Subagent heartbeat on active `working` task STILL updates progress and updated.
    assert_eq!(handle_task_progress(&hive, t_work, &json!({"who":"subagent","text":json!({"id":"sub-act-1","name":"Active Worker","status":"working","heartbeat":true,"summary":"Compiling"}).to_string()})).status, 200);
    let w_row = hive.db.get("select updated, progress from tasks where id=?", args!(t_work)).unwrap();
    assert!(w_row["updated"].as_i64().unwrap() > old && s(&w_row["progress"]).contains("Compiling"));

    // Owner manual "Mark done" marks task done AND already read.
    let aid_m = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:manual','worker','working','manual',0,1,1)", &[]);
    let t_man = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(1,'demo','Manual close','q','working',?,?,?,'direct')", args!(aid_m, old, old));
    hive.end_task(t_man, &json!({"done":true,"manual":true,"outcome":"Closed from Board"})).unwrap();
    let m_row = hive.db.get("select status, updated, reviewed_at from tasks where id=?", args!(t_man)).unwrap();
    assert!(s(&m_row["status"]) == "done" && m_row["reviewed_at"].as_i64().unwrap() >= m_row["updated"].as_i64().unwrap() && m_row["reviewed_at"].as_i64().unwrap() > 0);

    // 3. Genuinely NEW substantive outcome/need updates on open/needs tasks mark unread; done tasks stay immutable.
    let opts3 = json!([{"label":"Option A"},{"label":"Option B"},{"label":"Option C"}]);
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_done,"done":true,"outcome":"Verified parser output + added edge-case benchmarks."}), aid, t_work).unwrap_err().contains("already done and immutable"));
    let d_row = hive.db.get("select status, updated, reviewed_at from tasks where id=?", args!(t_done)).unwrap();
    assert_eq!((s(&d_row["status"]).as_str(), d_row["updated"].as_i64(), d_row["reviewed_at"].as_i64()), ("done", Some(old), Some(old)));
    hive.tool_inner("end_tasks", &json!({"tasks":[{"task":t_needs,"done":false,"outcome":"Expanded scope proposal.","why":"Updated options","need":"Pick option A, B, or C","options":opts3}]}), aid, t_work).unwrap();
    let n_row = hive.db.get("select updated, reviewed_at from tasks where id=?", args!(t_needs)).unwrap();
    assert!(n_row["updated"].as_i64().unwrap() > old && n_row["reviewed_at"].as_i64() == Some(0), "new substantive update must mark task {t_needs} unread: {n_row}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_reports_outcome_revisions_and_guards_agent_progress_attribution() {
    let dir = std::env::temp_dir().join(format!("hive-state-rev-prog-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok();
    let hive = Arc::new(Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into()));
    let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
    let get_task = |tid: i64| -> Value {
        let r = crate::api::handle(&hive, crate::api::Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: vec![], peer: "127.0.0.1".into() });
        serde_json::from_slice::<Value>(&r.body).unwrap()["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(tid)).unwrap().clone()
    };
    let (aid_s, aid_m, ts) = (
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:solo','external','working','solo',0,1,1)", &[]),
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('antigravity','antigravity:multi','external','working','multi',0,1,1)", &[]),
        now(),
    );
    // 1. Short outcome with 0 archived revisions -> outcome_rev_count=0, outcome_complete=true; after update archives rev 1 -> outcome_rev_count=1, outcome_complete=false.
    let t_rev = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,at,updated,mode) values(1,'demo','Rev track','Rev track','done',?,'v1 short outcome',?,?,'external')", args!(aid_s, ts, ts));
    let st0 = get_task(t_rev);
    assert_eq!((st0["outcome_rev_count"].as_i64(), st0["outcome_complete"].as_bool()), (Some(0), Some(true)));
    hive.db.run("update tasks set outcome='v2 short outcome', updated=? where id=?", args!(ts + 1000, t_rev));
    let st1 = get_task(t_rev);
    assert_eq!((st1["outcome_rev_count"].as_i64(), st1["outcome_complete"].as_bool()), (Some(1), Some(false)));

    // 2. handle_task_progress: who=='agent' updates single active task without outcome, NEVER overwrites on log_only, settled, has_out, or multi() (even with explicit progress field).
    let t_solo = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Solo active','q','working',?,'',?,?,'external')", args!(aid_s, ts, ts));
    assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Log only note","progress":"Ignored","log_only":true})).status, 200);
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "");
    assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Compiling release binary"})).status, 200);
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "Compiling release binary");
    hive.db.run("update tasks set outcome='Saved draft' where id=?", args!(t_solo));
    assert_eq!(handle_task_progress(&hive, t_solo, &json!({"who":"agent","text":"Wrap-up","progress":"Overwritten progress"})).status, 200);
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_solo)).unwrap()["progress"]), "Compiling release binary");
    assert_eq!(handle_task_progress(&hive, t_rev, &json!({"who":"agent","text":"Late reply","progress":"Should not stamp done"})).status, 200);
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(t_rev)).unwrap()["progress"]), "");
    let t_m1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Multi A','q','working',?,'Keep A',?,?,'external')", args!(aid_m, ts, ts));
    let t_m2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,progress,at,updated,mode) values(1,'demo','Multi B','q','working',?,'Keep B',?,?,'external')", args!(aid_m, ts, ts));
    assert_eq!(handle_task_progress(&hive, t_m1, &json!({"who":"agent","text":"Multi wrap-up","progress":"Clobber A"})).status, 200);
    assert_eq!(handle_task_progress(&hive, t_m2, &json!({"who":"agent","text":"Multi wrap-up","progress":"Clobber B"})).status, 200);
    assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(t_m1)).unwrap()["progress"]).as_str(), s(&hive.db.get("select progress from tasks where id=?", args!(t_m2)).unwrap()["progress"]).as_str()), ("Keep A", "Keep B"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn child_task_subagent_history_includes_dedicated_agent_checklist_logs() {
    let dir = std::env::temp_dir().join(format!("hive-sub-hist-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let hive = crate::hive::Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let parent = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'demo','Lead','Lead','working',10,1,1,'direct')", &[]);
    let sub_aid = hive.db.run("insert into agents(kind,name,role,status,task_id,at,updated) values('agy','CSS worker','subagent','working',0,1,1)", &[]);
    let child = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,at,updated,mode) values(0,'demo','Check CSS','Check CSS','working',?,2,2,'direct')", args!(sub_aid));
    let sub_ck = hive.db.run("insert into tasks(request_id,project,title,status,agent_id,mode,at,updated) values(0,'demo','Inspect CSS step','done',?,'checklist',3,3)", args!(sub_aid));
    hive.log(sub_aid, child, 0, "agent", "Scanning stylesheet rules.");
    hive.log(sub_aid, sub_ck, 0, "done", "Finished CSS audit step.");
    hive.log(10, parent, 0, "agent", "Parent-only log must not leak.");
    let res = subagent_history(&hive, parent, &format!("task-{child}"));
    assert_eq!(res.status, 200);
    let body: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((body["subagent"]["kind"].as_str(), body["subagent"]["task_id"].as_i64(), body["subagent"]["name"].as_str()), (Some("child_task"), Some(child), Some("Check CSS")));
    let rows = body["log"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["text"] == "Scanning stylesheet rules.") && rows.iter().any(|r| r["text"] == "Finished CSS audit step.") && !rows.iter().any(|r| r["text"] == "Parent-only log must not leak."));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_batches_joins_caps_done_checklists_keeps_project_counts_and_caches() {
    let dir = std::env::temp_dir().join(format!("hive-state-perf-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db = crate::db::Db::open(&dir.join("hive.db").to_string_lossy());
    let hive = Hive::new(db, dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
    let call_state = |q: &[(&str, &str)]| -> crate::http::Res {
        crate::api::handle(&hive, crate::api::Req {
            method: "GET".into(), path: "/api/state".into(),
            query: q.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
            headers: [("authorization".into(), auth.clone())].into(), body: vec![], peer: "127.0.0.1".into(),
        })
    };
    ops::upsert_project_full(&hive, ops::Actor::owner(), "PerfDemo", "Perf Demo", "", None, (None, None)).unwrap();
    let ts = now();
    let aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:perf','external','working','perf',0,?,?)", args!(ts, ts));
    let aid2 = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:title','external','working','title',0,?,?)", args!(ts, ts));
    let t_q = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Run perf audit','q','working',?,'direct',?,?)", args!(aid, ts - 5000, ts - 5000));
    let t_q2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','Should we optimize?','q','working',?,'direct',?,?)", args!(aid2, ts - 5000, ts - 5000));
    let t_clean2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','State Perf Engine','q','working',?,'direct',?,?)", args!(aid2, ts - 4000, ts - 4000));
    let t_work_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Active checklist step','q','working',?,'checklist',?,?)", args!(aid, ts - 3000, ts - 3000));
    let t_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'perfdemo','Blocked step','q','waiting_on',?,'checklist',?,?,?)", args!(aid, t_work_ck, ts - 2000, ts - 2000));
    // 70 done checklist items: 9 oldest read (pruned), 1 very old pinned read (kept), 5 older unread (kept first), 55 newest read (kept).
    let pinned_id = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,pinned,reviewed_at,at,updated) values(0,'perfdemo','Old pinned done','q','done',?,'checklist',1,?,?,?)", args!(aid, ts - 200_000, ts - 200_000, ts - 200_000));
    let mut pruned_ids = Vec::new();
    for i in 0..9 {
        let u = ts - 150_000 + i * 100;
        pruned_ids.push(hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',?,?,?)", args!(format!("Old read {i}"), aid, u, u, u)));
    }
    let mut unread_ids = Vec::new();
    for i in 0..5 {
        let u = ts - 90_000 + i * 100;
        unread_ids.push(hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',0,?,?)", args!(format!("Older unread {i}"), aid, u, u)));
    }
    for i in 0..55 {
        let u = ts - 10_000 + i * 100;
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'perfdemo',?,'q','done',?,'checklist',?,?,?)", args!(format!("Recent read {i}"), aid, u, u, u));
    }
    // Excluded from project done_count: owner task and Imported session.
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,assignee,mode,at,updated) values(0,'perfdemo','Owner done','q','done',0,'owner','direct',?,?)", args!(ts, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'perfdemo','Imported done','Imported session','done',?,'external',?,?)", args!(aid, ts, ts));
    for st in ["done", "done", "failed", "done"] {
        hive.db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('vm','shell','{}',?,'ok',?,?)", args!(st, aid, ts));
    }
    hive.bump();

    let res1 = call_state(&[]);
    assert_eq!(res1.status, 200);
    let st1: Value = serde_json::from_slice(&res1.body).unwrap();
    let proj = st1["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "PerfDemo").unwrap();
    assert_eq!((proj["done_count"].as_i64(), proj["unread_done_count"].as_i64()), (Some(70), Some(5)));

    let tasks = st1["tasks"].as_array().unwrap();
    let done_ck: Vec<&Value> = tasks.iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && s(&t["mode"]) == "checklist" && s(&t["status"]) == "done").collect();
    let unpinned_done_ck = done_ck.iter().filter(|t| t["pinned"].as_i64().unwrap_or(0) == 0).count();
    assert_eq!(unpinned_done_ck, 20, "unpinned done checklist rows must keep 5 unread + 15 newest read per agent");
    assert!(done_ck.iter().any(|t| t["id"].as_i64() == Some(pinned_id)), "old pinned done checklist row must stay");
    for uid in &unread_ids { assert!(done_ck.iter().any(|t| t["id"].as_i64() == Some(*uid)), "unread done row {uid} must be prioritized"); }
    for pid in &pruned_ids { assert!(!done_ck.iter().any(|t| t["id"].as_i64() == Some(*pid)), "old read row {pid} must be capped"); }
    assert!(tasks.iter().any(|t| t["id"].as_i64() == Some(t_work_ck)), "non-done checklist task must stay");

    let q_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_q)).unwrap();
    let q2_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_q2)).unwrap();
    let dep_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_dep)).unwrap();
    assert_eq!((s(&q_row["session_title"]).as_str(), q_row["tool_calls"].as_i64(), q_row["tool_errors"].as_i64()), ("Perf Demo", Some(4), Some(1)));
    assert_eq!((s(&q2_row["session_title"]).as_str(), q2_row["tool_calls"].as_i64(), q2_row["tool_errors"].as_i64()), ("State Perf Engine", Some(0), Some(0)));
    assert!(["depends_on_ids", "blocked_by", "depends_on_titles", "depends_on_json"].iter().all(|k| q_row.get(*k).is_none()));
    assert_eq!((&dep_row["depends_on_ids"], &dep_row["blocked_by"], &dep_row["depends_on_titles"], dep_row.get("depends_on_json").is_none()), (&json!([t_work_ck]), &json!([t_work_ck]), &json!(["Active checklist step"]), true));

    // Popup endpoint also uses batch session_title & agent_task_count lookups cleanly.
    let pop: Value = serde_json::from_slice(&call_state(&[("view", "popup")]).body).unwrap();
    let pop_row = pop["tasks"].as_array().unwrap().iter().find(|t| t["agent_id"].as_i64() == Some(aid2)).unwrap();
    assert_eq!((s(&pop_row["session_title"]).as_str(), pop_row["id"].as_i64().is_some_and(|id| id == t_clean2 || id == t_q2)), ("State Perf Engine", true));

    // In-memory STATE_CACHE returns identical cached bytes on unchanged state_ver and invalidates on hive.bump().
    let res2 = call_state(&[]);
    assert_eq!((res2.status, res2.body == res1.body, res2.headers == res1.headers), (200, true, true));
    hive.db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('vm','shell','{}','failed','err',?,?)", args!(aid, ts));
    let res_cached = call_state(&[]);
    assert_eq!(res_cached.body, res1.body, "unchanged state_ver must serve cached bytes with 0 SQL queries");
    hive.bump();
    let st_fresh: Value = serde_json::from_slice(&call_state(&[]).body).unwrap();
    let q_fresh = st_fresh["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_q)).unwrap();
    assert_eq!((q_fresh["tool_calls"].as_i64(), q_fresh["tool_errors"].as_i64()), (Some(5), Some(2)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_caps_external_done_per_agent_and_matches_visible_unread_excluding_subagents() {
    let dir = std::env::temp_dir().join(format!("hive-state-ext-unread-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db = crate::db::Db::open(&dir.join("hive.db").to_string_lossy());
    let hive = Hive::new(db, dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let auth = format!("Bearer {}", crate::api::new_token(&hive, "test"));
    let api = |m: &str, p: &str, body: Value| -> Value {
        let bytes = if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() };
        let r = crate::api::handle(&hive, crate::api::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), auth.clone())].into(), body: bytes, peer: "127.0.0.1".into() });
        assert_eq!(r.status, 200);
        serde_json::from_slice(&r.body).unwrap()
    };
    ops::upsert_project_full(&hive, ops::Actor::owner(), "alpha-ext", "Alpha Ext", "", None, (Some("/tmp/alpha-ext"), None)).unwrap();
    ops::upsert_project_full(&hive, ops::Actor::owner(), "beta-ext", "Beta Ext", "", None, (Some("/tmp/beta-ext"), None)).unwrap();
    let ts = now();
    let aid_a = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:alpha','external','working','alpha',0,?,?)", args!(ts, ts));
    let aid_b = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:beta','external','working','beta',0,?,?)", args!(ts, ts));
    let aid_sec = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:secondary','worker','done','sec',0,?,?)", args!(ts, ts));
    let aid_sys = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','Index My Life (Incremental Sync)','worker','done','sys',0,?,?)", args!(ts, ts));
    let root_a = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'alpha-ext','Active Alpha','q','working',?,'external',?,?)", args!(aid_a, ts, ts));
    // Alpha has 20 older unread + 50 read external done tasks (incl. alias path project value); Beta has 70 newer read external done tasks.
    for i in 0..20 {
        let u = ts - 120_000 + i * 100;
        let p = if i == 0 { "/tmp/alpha-ext" } else { "alpha-ext" };
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,?,?,'q','done',?,'external',0,?,?)", args!(p, format!("Alpha unread {i}"), aid_a, u, u));
    }
    for i in 0..50 {
        let u = ts - 40_000 + i * 100;
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext',?,'q','done',?,'external',?,?,?)", args!(format!("Alpha read {i}"), aid_a, u, u, u));
    }
    for i in 0..70 {
        let u = ts - 10_000 + i * 100;
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'beta-ext',?,'q','done',?,'external',?,?,?)", args!(format!("Beta read {i}"), aid_b, u, u, u));
    }
    // Hidden unread done tasks in alpha-ext: explicit subagent, secondary non-lead worker, and system service must NOT inflate done_count or unread_done_count.
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','sub',?,'direct','')", args!(ts, json!({"parent_task_id": root_a}).to_string()));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(?,'alpha-ext','Subagent done','q','done',?,'direct',0,?,?)", args!(sub_req, aid_sec, ts, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext','Secondary worker done','q','done',?,'checklist',0,?,?)", args!(aid_sec, ts, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'alpha-ext','Index My Life (Incremental Sync)','q','done',?,'direct',0,?,?)", args!(aid_sys, ts, ts));
    hive.bump();

    let st = api("GET", "/api/state", Value::Null);
    let alpha = st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-ext").unwrap();
    let beta = st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "beta-ext").unwrap();
    let visible_alpha_unread = st["tasks"].as_array().unwrap().iter().filter(|t| {
        let p = s(&t["project"]);
        (p == "alpha-ext" || p == "/tmp/alpha-ext") && s(&t["status"]) == "done" && t["is_subagent"] != true && t["is_system_service"] != true && !(t["reviewed_at"].as_i64().unwrap_or(0) > 0 && t["reviewed_at"].as_i64().unwrap_or(0) >= t["updated"].as_i64().unwrap_or(0))
    }).count();
    assert_eq!(visible_alpha_unread, 20, "all 20 unread external tasks must survive per-agent capping despite 70 newer external tasks in another project");
    assert_eq!((alpha["done_count"].as_i64(), alpha["unread_done_count"].as_i64()), (Some(70), Some(20)));
    assert_eq!((beta["done_count"].as_i64(), beta["unread_done_count"].as_i64()), (Some(70), Some(0)));

    // Mark-all-read on project lead clears canonical slug + path alias tasks cleanly.
    let mar = api("POST", "/api/tasks/mark-all-read", json!({"project": "alpha-ext", "agent_id": aid_a}));
    assert!(mar["ok"] == true && mar["updated"].as_i64().unwrap_or(0) >= 20);
    let st2 = api("GET", "/api/state", Value::Null);
    let alpha2 = st2["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-ext").unwrap();
    assert_eq!(alpha2["unread_done_count"].as_i64(), Some(0));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_filters_ephemeral_projects_keeps_agent_titles_consistent_and_marks_session_roots() {
    let dir = std::env::temp_dir().join(format!("hive-state-root-scratch-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let (auth, ts) = (format!("Bearer {}", crate::api::new_token(&hive, "test")), now());
    hive.db.run("insert into projects(slug,title,summary,default_nodes,path,status,updated) values('scratch','scratch','','[]','','active',?),('general','general','','[]','','active',?),('_general','_general','','[]','','active',?),('real-proj','Real Proj','','[]','','active',?)", args!(ts, ts, ts, ts));
    let (a_g, a_m, a_r, a_s) = (
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:595','external','idle','595',0,?,?)", args!(ts, ts)),
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:601','external','idle','601',0,?,?)", args!(ts, ts)),
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:root','worker','working','root',0,?,?)", args!(ts, ts)),
        hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:solo','worker','working','solo',0,?,?)", args!(ts, ts)),
    );
    let t_g1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'scratch','Build camera-tracked board game recorder and replay UI','q','done',?,'external',?,?)", args!(a_g, ts - 5000, ts - 5000));
    let t_g2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'','Refine occlusion tracking','q','done',?,'external',?,?)", args!(a_g, ts - 2000, ts - 2000));
    let t_m = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'scratch','Local Model 30B','q','done',?,'external',?,?)", args!(a_m, ts - 3000, ts - 3000));
    let t_r = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'real-proj','Session Root Anchor','q','done',?,'direct',0,?,?)", args!(a_r, ts - 4000, ts - 4000));
    let t_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,reviewed_at,at,updated) values(0,'real-proj','Actual deliverable','q','done',?,'checklist',?,?,?)", args!(a_r, ts - 1000, ts - 1000, ts - 1000));
    let t_s = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'real-proj','Solo direct','q','working',?,'direct',?,?)", args!(a_s, ts - 1000, ts - 1000));
    let t_o = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,assignee,mode,at,updated) values(0,'real-proj','Owner action','q','open',?,'owner','direct',?,?)", args!(a_r, ts - 1000, ts - 1000));
    assert!(ops::list_projects(&hive).iter().all(|p| !matches!(s(&p["slug"]).to_ascii_lowercase().as_str(), "scratch" | "general" | "_general")));
    let st: Value = serde_json::from_slice(&crate::api::handle(&hive, crate::api::Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), auth)].into(), body: vec![], peer: "127.0.0.1".into() }).body).unwrap();
    let find_t = |id: i64| st["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap();
    assert_eq!((s(&find_t(t_g1)["session_title"]).as_str(), s(&find_t(t_g2)["session_title"]).as_str(), s(&find_t(t_m)["session_title"]).as_str()), ("Camera-tracked board game recorder", "Camera-tracked board game recorder", "Local Model 30B"));
    assert_eq!((&find_t(t_r)["is_session_root"], &find_t(t_ck)["is_session_root"], &find_t(t_s)["is_session_root"], &find_t(t_m)["is_session_root"]), (&json!(true), &json!(false), &json!(false), &json!(false)));
    assert!(!st["tasks"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(t_o)), "personal assignee='owner' tasks must be excluded from /api/state");
    assert_eq!(st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "real-proj").unwrap()["unread_done_count"].as_i64(), Some(0));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mcp_token_routes_are_classified_as_long_poll_and_batch_deps_match_single_enrich() {
    let mk_req = |method: &str, path: &str| crate::api::Req {
        method: method.into(),
        path: path.into(),
        query: Default::default(),
        headers: Default::default(),
        body: vec![],
        peer: "127.0.0.1".into(),
    };
    assert!(crate::api::is_long_poll_request(&mk_req("POST", "/mcp/5ff76aa336df6c462f638cb075bed544d67556f5c44cc639")));
    assert!(crate::api::is_long_poll_request(&mk_req("POST", "/api/mcp")));
    assert!(!crate::api::is_long_poll_request(&mk_req("GET", "/api/state")));
    assert!(!crate::api::is_long_poll_request(&mk_req("POST", "/api/tasks")));

    let dir = std::env::temp_dir().join(format!("hive-batch-deps-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let ts = now();
    let t_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'hive','Done dep','q','done',?,?)", args!(ts, ts));
    let t_open = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'hive','Open dep','q','open',?,?)", args!(ts, ts));
    let t_drop = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'hive','Dropped dep','q','dropped',?,?)", args!(ts, ts));
    let mut batch_rows = vec![
        json!({"id": 9001, "depends_on": t_done, "depends_on_json": format!("[{t_open},{t_drop},999999]")}),
        json!({"id": 9002, "depends_on": 0, "depends_on_json": "[]"}),
    ];
    let mut single_rows = batch_rows.clone();
    enrich_tasks_deps_batch(&hive, &mut batch_rows);
    for r in &mut single_rows { ops::enrich_task_deps(&hive, r); }
    assert_eq!(batch_rows, single_rows);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_cache_coalesces_waiters_across_mid_build_bumps_and_caches_done_timing() {
    let dir = std::env::temp_dir().join(format!("hive-state-coalesce-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let db = crate::db::Db::open(&dir.join("hive.db").to_string_lossy());
    let hive = Hive::new(db, dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), "http://127.0.0.1:8790".into());
    let key: StateCacheKey = (hive.state.as_os_str().len() + 999_999, dir.clone(), false, false, false, false);
    let t_waiter = now();
    let t_finish = t_waiter + 5;
    store_state_cache(key.clone(), 10, t_finish, "\"s-10-0-0-0\"".into(), Arc::from(b"{\"ok\":10}".as_slice()), None);
    // Fast path without waiter timestamp requires exact state_ver match.
    assert!(lookup_state_cache(&key, 11, None).is_none());
    assert_eq!(lookup_state_cache(&key, 10, None).map(|(e, _, _)| e), Some("\"s-10-0-0-0\"".into()));
    // Waiter that arrived BEFORE the in-flight build finished coalesces even if state_ver bumped to 11.
    assert_eq!(lookup_state_cache(&key, 11, Some(t_waiter)).map(|(e, b, _)| (e, b.to_vec())), Some(("\"s-10-0-0-0\"".into(), b"{\"ok\":10}".to_vec())));
    // Sequential caller arriving AFTER the build finished invalidates on bump (ver=11).
    assert!(lookup_state_cache(&key, 11, Some(t_finish + 1)).is_none());

    // Done-task timing cache matches uncached enrich_tasks_timing and invalidates when updated changes.
    let t0 = now() - 600_000;
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,started_at,completed_at,at,updated) values(0,'hive','Done timed','q','done',?,?,?,?)", args!(t0, t0 + 300_000, t0, t0 + 300_000));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'needs you','Approve?')", args!(t0 + 60_000, tid));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'owner','Approved')", args!(t0 + 180_000, tid));
    let mut cached_rows = vec![json!({"id": tid, "status": "done", "started_at": t0, "completed_at": t0 + 300_000, "updated": t0 + 300_000, "active_ms": 0, "human_wait_ms": 0, "phase_changed_at": 0})];
    let mut direct_rows = cached_rows.clone();
    enrich_tasks_timing_cached(&hive, &mut cached_rows, t0 + 400_000, true);
    crate::hive::manager_autopsy::enrich_tasks_timing(&hive, &mut direct_rows, t0 + 400_000);
    assert_eq!(cached_rows, direct_rows);
    assert_eq!((cached_rows[0]["active_ms"].as_i64(), cached_rows[0]["human_wait_ms"].as_i64()), (Some(180_000), Some(120_000)));
    // Second call serves from DONE_TIMING_CACHE even if log rows are deleted, until updated stamp changes.
    hive.db.run("delete from log where task_id=?", args!(tid));
    let mut cached_rows2 = vec![json!({"id": tid, "status": "done", "started_at": t0, "completed_at": t0 + 300_000, "updated": t0 + 300_000, "active_ms": 0, "human_wait_ms": 0, "phase_changed_at": 0})];
    enrich_tasks_timing_cached(&hive, &mut cached_rows2, t0 + 400_000, true);
    assert_eq!((cached_rows2[0]["active_ms"].as_i64(), cached_rows2[0]["human_wait_ms"].as_i64()), (Some(180_000), Some(120_000)));
    let mut invalidated = vec![json!({"id": tid, "status": "done", "started_at": t0, "completed_at": t0 + 300_000, "updated": t0 + 301_000, "active_ms": 0, "human_wait_ms": 0, "phase_changed_at": 0})];
    enrich_tasks_timing_cached(&hive, &mut invalidated, t0 + 400_000, true);
    assert_eq!((invalidated[0]["active_ms"].as_i64(), invalidated[0]["human_wait_ms"].as_i64()), (Some(300_000), Some(0)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn project_unread_done_count_stays_consistent_with_primary_session_and_exposes_anti_slop_setting() {
    let dir = std::env::temp_dir().join(format!("hive-split-unread-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8790".into());
    let (tok, ts) = ("t".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));

    // Primary lead session for project `alpha-app` has 0 unread Done tasks (1 reviewed).
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Alpha Lead','idle',?,?)", args!(ts, ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Alpha Lead','Lead session','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('alpha-app','Alpha App','active',?,?,?)", args!(lead_aid, lead_root, ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,completed_at,reviewed_at) values(0,'alpha-app','Reviewed lead task','q','[\"vm\"]','normal','done',?,'checklist','Done',?,?,?,?)", args!(lead_aid, ts, ts, ts, ts));

    // Background sibling external session in the same project finishes 15 unread Done tasks.
    let sib_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:sib-ext','idle',?,?)", args!(ts + 10, ts + 10));
    let sib_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Sibling Ext','Sibling','[\"mac\"]','normal','idle',?,'external',?,?)", args!(sib_aid, ts + 10, ts + 10));
    hive.db.run("update agents set task_id=? where id=?", args!(sib_root, sib_aid));
    for i in 0..15 {
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,completed_at,reviewed_at) values(0,'alpha-app',?,'q','[\"mac\"]','normal','done',?,'checklist','Done',?,?,?,0)", args!(format!("Sibling done {i}"), sib_aid, ts + 20 + i, ts + 20 + i, ts + 20 + i));
    }

    let get_state = || -> Value {
        let res = handle_state(&hive, &Req {
            method: "GET".into(), path: "/api/state".into(), query: HashMap::new(),
            headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into(),
        });
        assert_eq!(res.status, 200);
        serde_json::from_slice(&res.body).unwrap()
    };

    let st1 = get_state();
    // Anti-slop UI verification is ON by default on /api/state.
    assert_eq!(st1["anti_slop_ui_verification"], json!(true));
    let proj1 = st1["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-app").unwrap();
    assert_eq!(proj1["primary_agent_id"].as_i64(), Some(lead_aid));
    assert_eq!(proj1["unread_done_count"].as_i64(), Some(0), "sibling session must NOT spike project unread_done_count: {proj1}");
    assert_eq!(proj1["done_count"].as_i64(), Some(1), "done_count must stay aligned with primary session: {proj1}");

    // When primary session completes a new unread task, unread_done_count increments cleanly to 1.
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,completed_at,reviewed_at) values(0,'alpha-app','New primary done','q','[\"vm\"]','normal','done',?,'checklist','Shipped',?,?,?,0)", args!(lead_aid, ts + 100, ts + 100, ts + 100));
    crate::hive::settings_catalog::set_anti_slop_ui_verification(&hive, false).unwrap();
    let st2 = get_state();
    assert_eq!(st2["anti_slop_ui_verification"], json!(false));
    let proj2 = st2["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "alpha-app").unwrap();
    assert_eq!((proj2["unread_done_count"].as_i64(), proj2["done_count"].as_i64()), (Some(1), Some(2)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn state_skips_triage_recompute_on_unrelated_bumps_caps_dashboard_done_outcomes_and_flips_done_immediately() {
    let dir = std::env::temp_dir().join(format!("hive-st-perf-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("hive.db");
    let hive = Hive::new(crate::db::Db::open(&db_path.to_string_lossy()), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8790".into());
    let (tok, ts) = ("p".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    hive.db.run("insert into rules(text,quote,scope,at,active,status) values('Always verify desktop build before deploy','q','',?,1,'active'),('Always verify desktop builds before deploy','q','',?,1,'active')", args!(ts, ts + 1));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','PerfLead','working',?,?)", args!(ts, ts));
    let long_out = "Verified end-to-end staging metrics and captured before/after screenshots. ".repeat(30);
    let t_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,completed_at,reviewed_at) values(0,'perf-proj','Long read done','q','[]','normal','done',?,'checklist',?,?,?,?,?)", args!(aid, long_out.as_str(), ts, ts, ts, ts));
    let t_unread = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,completed_at,reviewed_at) values(0,'perf-proj','Long unread done','q','[]','normal','done',?,'checklist',?,?,?,?,0)", args!(aid, long_out.as_str(), ts, ts, ts));
    let t_work = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'perf-proj','Active work','q','[]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    let call = |dash: bool| -> Value {
        let mut q = HashMap::new();
        if dash { q.insert("view".into(), "dashboard".into()); }
        let res = handle_state(&hive, &Req { method: "GET".into(), path: "/api/state".into(), query: q, headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(res.status, 200);
        serde_json::from_slice(&res.body).unwrap()
    };
    let c0 = crate::hive::rule_triage::triage_compute_count_for_test(&hive);
    let v1 = call(true);
    let c1 = crate::hive::rule_triage::triage_compute_count_for_test(&hive);
    assert!(c1 > c0 && v1["rules_review_counts"]["triage"].as_u64().unwrap_or(0) >= 1);
    // Dashboard view caps long already-reviewed done outcomes to 320 chars (`outcome_complete=false`),
    // while keeping unread done outcomes inline up to 4096 chars (`outcome_complete=true`) for instant open.
    let d_row = v1["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_done)).unwrap();
    let u_row = v1["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_unread)).unwrap();
    assert!(s(&d_row["outcome"]).chars().count() <= DASH_DONE_OUTCOME_CAP + 4 && d_row["outcome_complete"] == false);
    assert_eq!((u_row["outcome_complete"].as_bool(), s(&u_row["outcome"]) == long_out), (Some(true), true));
    let v_full = call(false);
    let f_row = v_full["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_done)).unwrap();
    assert_eq!(f_row["outcome_complete"], json!(true));
    assert_eq!(crate::hive::rule_triage::triage_compute_count_for_test(&hive), c1, "cached triage must not recompute across dashboard/full /api/state");
    // Unrelated task completion + hive.bump() immediately flips status='done' in /api/state WITHOUT re-running rule_triage clustering!
    hive.db.run("update tasks set status='done', outcome='Completed cleanly', completed_at=?, updated=? where id=?", args!(ts + 50, ts + 50, t_work));
    hive.bump();
    let v2 = call(true);
    let w_row = v2["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_work)).unwrap();
    assert_eq!((w_row["status"].as_str(), w_row["outcome_complete"].as_bool()), (Some("done"), Some(true)));
    assert_eq!(crate::hive::rule_triage::triage_compute_count_for_test(&hive), c1, "unrelated task/log hive.bump() must NEVER re-run rule_triage clustering");
    // Mutating a rule invalidates the triage fingerprint and recomputes accurately.
    hive.db.run("insert into rules(text,quote,scope,at,active,status) values('Prefer dark glass panels for modal sheets','q','',?,1,'active'),('Prefer dark glass panels for modal sheet','q','',?,1,'active')", args!(ts + 60, ts + 61));
    hive.bump();
    let v3 = call(true);
    assert!(crate::hive::rule_triage::triage_compute_count_for_test(&hive) > c1 && v3["rules_review_counts"]["triage"].as_u64().unwrap_or(0) >= 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn handoff_target_task_and_cross_project_routing_deliver_as_agent_and_never_bounce_to_caller() {
    let dir = std::env::temp_dir().join(format!("hive-handoff-iso-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), "http://127.0.0.1:8790".into());
    let (tok, ts) = ("t".repeat(48), now());
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let call = |method: &str, path: &str, body: Value| -> (u16, Value) {
        let res = crate::api::handle(&hive, Req {
            method: method.into(), path: path.into(), query: HashMap::new(),
            headers: [("authorization".into(), format!("Bearer {tok}"))].into(),
            body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into(),
        });
        (res.status, serde_json::from_slice(&res.body).unwrap_or(Value::Null))
    };

    // Caller external session owns project `proj-a`; target session owns project `proj-b`.
    let caller_aid = hive.db.run("insert into agents(task_id,kind,role,name,thread,status,at,updated) values(0,'claude','external','antigravity:caller-1','caller-1','working',?,?)", args!(ts, ts));
    let caller_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'proj-a','Caller Root','Caller work','[\"mac\"]','normal','working',?,'external',?,?)", args!(caller_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(caller_tid, caller_aid));
    hive.db.run("insert into projects(slug,title,status,path,lead_agent_id,lead_task_id,updated) values('proj-a','Proj A','active','/tmp/proj-a',?,?,?)", args!(caller_aid, caller_tid, ts));

    let target_aid = hive.db.run("insert into agents(task_id,kind,role,name,thread,status,at,updated) values(0,'claude','external','antigravity:target-2','target-2','idle',?,?)", args!(ts, ts));
    let target_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'proj-b','Target Root','Target work','[\"mac\"]','normal','working',?,'external',?,?)", args!(target_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(target_tid, target_aid));
    hive.db.run("insert into projects(slug,title,status,path,lead_agent_id,lead_task_id,updated) values('proj-b','Proj B','active','/tmp/proj-b',?,?,?)", args!(target_aid, target_tid, ts));

    // 1. Direct POST /api/tasks/<target_tid>/message with sender="agent" logs who="agent" (NEVER "owner") and delivers to target inbox only.
    let (st1, _) = call("POST", &format!("/api/tasks/{target_tid}/message"), json!({"text": "[from antigravity:caller-1]: Verify build", "sender": "agent"}));
    assert_eq!(st1, 200);
    assert!(hive.db.get("select 1 from log where task_id=? and who='agent' and instr(text,'Verify build')>0", args!(target_tid)).is_some());
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and instr(text,'Verify build')>0", args!(target_tid)).is_none());
    assert!(hive.db.get("select 1 from messages where to_task=? and instr(text,'From agent about task')>0", args!(target_tid)).is_some());
    assert!(hive.db.get("select 1 from messages where to_task=?", args!(caller_tid)).is_none());

    // 2. Legacy POST /api/requests with explicit target_task delivers directly to target_tid as who="agent", NEVER bouncing back to caller's proj-a task!
    let (st2, r2) = call("POST", "/api/requests", json!({
        "text": "External agent antigravity:caller-1 sends on the owner's behalf: Check typography",
        "node": "mac",
        "context": {"folder": "/tmp/proj-a", "external_agent": "antigravity:caller-1", "target_task": target_tid, "handoff": {"goal": "Check typography"}}
    }));
    assert_eq!((st2, r2["task_id"].as_i64()), (200, Some(target_tid)));
    assert!(hive.db.get("select 1 from log where task_id=? and who='agent' and instr(text,'Check typography')>0", args!(target_tid)).is_some());
    assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and instr(text,'Check typography')>0", args!(target_tid)).is_none());
    assert!(hive.db.get("select 1 from log where task_id=? and instr(text,'Check typography')>0", args!(caller_tid)).is_none());
    assert!(hive.db.get("select 1 from messages where to_task=?", args!(caller_tid)).is_none());

    // 3. Cross-project POST /api/requests with project="proj-b" routes to proj-b's Lead as who="agent" even if caller's folder is passed.
    let (st3, r3) = call("POST", "/api/requests", json!({
        "text": "External agent antigravity:caller-1 sends on the owner's behalf: Run export",
        "node": "mac",
        "context": {"folder": "/tmp/proj-a", "project": "proj-b", "external_agent": "antigravity:caller-1", "caller_session": "antigravity:caller-1"}
    }));
    assert_eq!((st3, r3["task_id"].as_i64()), (200, Some(target_tid)));
    assert!(hive.db.get("select 1 from log where task_id=? and who='agent' and instr(text,'Run export')>0", args!(target_tid)).is_some());
    assert!(hive.db.get("select 1 from messages where to_task=?", args!(caller_tid)).is_none());

    // 4. Same-project external handoff without target_task NEVER bounces back into caller's own session inbox.
    let (st4, r4) = call("POST", "/api/requests", json!({
        "text": "External agent antigravity:caller-1 sends on the owner's behalf: Delegate check",
        "node": "mac",
        "context": {"folder": "/tmp/proj-a", "project": "proj-a", "external_agent": "antigravity:caller-1", "caller_session": "antigravity:caller-1"}
    }));
    assert_eq!(st4, 200);
    assert_ne!(r4["task_id"].as_i64(), Some(caller_tid), "external handoff must never bounce back into caller session");
    assert!(hive.db.get("select 1 from messages where to_task=?", args!(caller_tid)).is_none());
    std::fs::remove_dir_all(&dir).ok();
}
