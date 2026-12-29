use super::*;

#[test]
fn merge_end_turn_preserves_mcp_options_and_goal_cmd_ignores_quotes() {
    let mcp_end = json!({"done":false,"reply":"Pick one","outcome":"Ready","why":"Needs choice","need":"Pick","options":[{"label":"A","recommended":true}],"human_required":true}).to_string();
    let finish_json = json!({"done":false,"reply":"Pick one","outcome":"Ready","why":"Needs choice","need":"Pick"}).to_string();
    let merged: Value = serde_json::from_str(&merge_end_turn(Some(&mcp_end), &finish_json)).unwrap();
    assert_eq!(merged["options"][0]["label"], "A");
    assert_eq!(merged["human_required"], true);
    let rich_end = json!({"done":true,"outcome":"Verified fix with proof ![shot](/api/files/1) and 42/42 tests green.","outcome_html":"<div>report</div>","reply":"All verified."}).to_string();
    let short_fin = json!({"done":true,"outcome":"Done.","reply":""}).to_string();
    let merged_done: Value = serde_json::from_str(&merge_end_turn(Some(&rich_end), &short_fin)).unwrap();
    assert_eq!(merged_done["outcome"], "Verified fix with proof ![shot](/api/files/1) and 42/42 tests green.");
    assert_eq!(merged_done["outcome_html"], "<div>report</div>");
    assert_eq!(merged_done["reply"], "All verified.");
    assert!(Hive::has_goal_command("/goal ship this"));
    assert!(Hive::has_goal_command("note\n  /GOAL keep working"));
    assert!(!Hive::has_goal_command("> because gates.rs restricted failover to /goal tasks\nWe gotta fix this"));
    assert!(!Hive::has_goal_command("Can you explain how /goal works?"));
}

#[test]
fn parse_plan_handles_prose_fences_object_responses_and_trailing_events() {
    let wrapped = "Updated your schedule:\n```json\n{\"coach_reply\":\"Done\",\"blocks\":[]}\n```\nHope that helps!";
    assert_eq!(parse_json_text(wrapped).unwrap()["coach_reply"], "Done");
    let obj_resp = r#"{"status":"SUCCESS","response":{"coach_reply":"Direct object","blocks":[]}}"#;
    assert_eq!(parse_agy_plan(obj_resp).unwrap().0["coach_reply"], "Direct object");
    let ndjson = "{\"status\":\"SUCCESS\",\"response\":\"{\\\"coach_reply\\\":\\\"Earlier line\\\"}\"}\n{\"status\":\"SUCCESS\",\"usage\":{\"total_tokens\":42}}";
    assert_eq!(parse_agy_plan(ndjson).unwrap().0["coach_reply"], "Earlier line");
}

#[test]
fn extract_attachment_paths_finds_images_and_parent_dirs() {
    let dir = std::env::temp_dir().join(format!("hive-att-test-{}", unique_tag()));
    std::fs::create_dir_all(&dir).unwrap();
    let img = dir.join("note1.png");
    let txt = dir.join("notes.txt");
    std::fs::write(&img, b"png").unwrap();
    std::fs::write(&txt, b"txt").unwrap();
    let prompt = format!("Attachment: {}\nAttachment: /nonexistent/file.png", img.display());
    let input = json!({"EXPLICIT_OWNER_COMMITMENTS":{"attached_files":[img.to_string_lossy(), txt.to_string_lossy()]}}).to_string();
    let (dirs, imgs) = extract_attachment_paths(&prompt, &input);
    assert_eq!(dirs, vec![dir.clone()]);
    assert_eq!(imgs, vec![img]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn worker_selection_honors_deliberate_catalog_model_and_effort() {
    let agy = Engine::Antigravity { cmd: String::new(), env: vec![] };
    let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, agy.clone(), String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-helium-low", "gemini-helium-medium"]);
    assert_eq!(hive.resolve_worker_selection(&agy, "gemini-4-neon", "xhigh").unwrap(), ("gemini-4-neon-xhigh".into(), "xhigh".into()));
    assert_eq!(hive.resolve_worker_selection(&agy, "gemini-helium", "low").unwrap(), ("gemini-helium-low".into(), "low".into()));
    let task = json!({"provider":"antigravity","model":"gemini-4-neon","effort":"xhigh"});
    let g = crate::hive::model_routing::build_runtime_model_guidance(&hive, &task, false);
    assert!(g.contains("task complexity and latency") && g.contains("handoff(action=\"reconfigure\"") && !g.contains("computer use"));
}

#[test]
fn subagent_direct_target_tasks_and_r394_outcome_and_handoff_rollover_preservation() {
    let state = std::env::temp_dir().join(format!("hive-4275-{}", unique_tag()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        state.clone(),
        None,
        Engine::Antigravity { cmd: String::new(), env: vec![] },
        "dev".into(),
        String::new(),
    );
    hive.seed_agy_models(&["gemini-4-neon-high", "gemini-helium-low"]);

    // 1. Direct subagent-to-checklist-task `end_tasks` via `spawn_subagent(target_tasks=[...])`.
    let parent = hive.start_direct_session(&json!({
        "prompt": "Fix sidebar subtitle and fix resume button",
        "provider": "antigravity",
        "model": "gemini-4-neon",
        "effort": "high",
        "project": "hive"
    })).unwrap();
    let p_tid = parent["id"].as_i64().unwrap();
    let p_aid = hive.db.get("select agent_id from tasks where id=?", args!(p_tid)).unwrap()["agent_id"].as_i64().unwrap();
    let ck_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Fix sidebar subtitle", "quote": "Fix sidebar subtitle", "estimated_mins": 5},
        {"title": "Fix resume button", "quote": "fix resume button", "estimated_mins": 5}
    ]}), p_aid, p_tid).unwrap())).unwrap();
    let ck1 = ck_add["tasks"][0]["id"].as_i64().unwrap();
    let ck2 = ck_add["tasks"][1]["id"].as_i64().unwrap();

    let sp_raw = hive.tool_inner("spawn_subagent", &json!({
        "title": "Sidebar Specialist",
        "prompt": "Remove subtitle from sidebar rows",
        "provider": "antigravity",
        "model": "gemini-helium",
        "effort": "low",
        "target_tasks": [ck1]
    }), p_aid, p_tid).unwrap();
    let sp: Value = serde_json::from_str(&s(&sp_raw)).unwrap();
    assert_eq!(sp["target_tasks"], json!([ck1]));
    let sub_tid = sp["task_id"].as_i64().unwrap();
    let sub_row = hive.db.get("select * from tasks where id=?", args!(sub_tid)).unwrap();
    let sub_aid = sub_row["agent_id"].as_i64().unwrap();

    // Subagent instructions require saving directly onto assigned target checklist task.
    let sub_inst = hive.instructions(&sub_row);
    assert!(sub_inst.contains(&format!("#{ck1}")) && sub_inst.contains("end_tasks(task=<id>, done=true, outcome=...)"), "missing target_tasks instruction:\n{sub_inst}");

    // Subagent CANNOT close an unassigned sibling checklist task (#ck2).
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck2, "done": true, "outcome": "Unauthorized close"}), sub_aid, sub_tid).is_err());

    // Subagent calling end_turn(done=true) while assigned target #ck1 is still open is blocked by completion gate.
    let gate_err = hive.check_completion_gates(sub_aid, sub_tid, &json!({"done": true, "outcome": "Finished work."})).unwrap_err();
    assert_eq!(gate_err.0, "assigned target tasks open");

    // Subagent saves verified deliverable directly onto parent checklist task #ck1 via end_tasks,
    // even when #ck1 has depends_on=[sub_tid] (circular completion deadlock regression).
    hive.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=? where id=?", args!(sub_tid, json!([sub_tid]).to_string(), ck1));
    let end_res: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({
        "task": ck1,
        "done": true,
        "outcome": "Removed subtitle line from Subagents sidebar rows on Mac & Web; verified 71/71 tests green."
    }), sub_aid, sub_tid).unwrap())).unwrap();
    assert_eq!((&end_res["ok"], &end_res["updated"][0]["status"]), (&json!(true), &json!("done")));
    let ck1_after = hive.db.get("select status, outcome from tasks where id=?", args!(ck1)).unwrap();
    assert_eq!(s(&ck1_after["status"]), "done");
    assert!(s(&ck1_after["outcome"]).contains("Removed subtitle line"));

    // Defense-in-depth: even if #ck1 was already waiting_on ONLY [sub_tid] with a saved outcome, check_completion_gates promotes it cleanly.
    hive.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=? where id=?", args!(sub_tid, json!([sub_tid]).to_string(), ck1));
    assert!(hive.check_completion_gates(sub_aid, sub_tid, &json!({"done": true, "outcome": "Saved deliverable directly to target checklist task."})).is_ok());
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(ck1)).unwrap()["status"]), "done");

    // 2. R394 Bug 1: Built-in `finish.outcome` stub (even 18+ words!) NEVER overwrites a substantive Hive MCP `end_turn.outcome`.
    let mcp_rich = json!({
        "done": true,
        "_from_mcp_end_turn": true,
        "outcome": "Root cause: resume_task rejected stale-working/error/orphan-agent tasks with HTTP 409 and did not clear needs_is_error or fail over off exhausted buckets. Fix: hardened resume_task_with_retry across Server, Mac, and Web. Verified: 229/229 Rust tests + 71/71 Web tests green.",
        "reply": "All 5 tasks verified and pushed."
    }).to_string();
    let builtin_finish_stub = json!({
        "done": true,
        "outcome": "Completed all requested tasks cleanly and verified that all unit tests and continuous integration checks passed without any issues.",
        "reply": ""
    }).to_string();
    let merged: Value = serde_json::from_str(&merge_end_turn(Some(&mcp_rich), &builtin_finish_stub)).unwrap();
    assert!(s(&merged["outcome"]).contains("Root cause: resume_task rejected"), "MCP end_turn.outcome was overwritten: {}", s(&merged["outcome"]));
    assert_eq!(s(&merged["reply"]), "All 5 tasks verified and pushed.");

    // 3. R394 Bug 2: Pending `handoff(kind="fact")` payloads sent to parent root task #p_tid survive when parent rolls over or starts fresh thread even while agents.task_id moved to checklist task #ck2!
    let long_fact = format!("VERIFIED_DELIVERABLE_PAYLOAD: {}", "detail ".repeat(140));
    let hf_res = crate::ops::handoff(&hive, crate::ops::Actor::worker(sub_aid, sub_tid), p_tid, "fact", &long_fact).unwrap();
    assert!(hf_res.contains("Delivered fact handoff"));
    let preserved = hive.collect_pending_handoffs_for_fresh_turn(p_aid, ck2, true);
    assert!(preserved.contains("VERIFIED_DELIVERABLE_PAYLOAD:") && preserved.len() > 900, "handoff fact dropped or truncated on rollover: len={}, txt={}", preserved.len(), preserved);
    // Once injected, unseen rows are marked seen=1 so they don't duplicate infinitely on non-rollover fresh turns.
    assert!(hive.collect_pending_handoffs_for_fresh_turn(p_aid, ck2, false).is_empty());

    std::fs::remove_dir_all(&state).ok();
}

#[test]
fn wave3c_spawn_subagent_writes_lock_verify_cmd_split_wip_pools_and_double_gate_escalation() {
    use crate::{args, db::{Db, now}, hive::{Engine, Hive, s}};
    let state = std::env::temp_dir().join(format!("hive-wave3c-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let repo = state.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    hive.seed_agy_models(&["gemini-helium-low", "gemini-helium-medium", "gemini-4-carbon-medium", "gemini-4-carbon-high", "gemini-4-neon-xhigh"]);
    let ts = now();

    // 1. orchestrator.md aligns with Wave-3B pure non-blocking Lead/Subagent boundaries.
    assert!(!crate::hive::planner::PLANNER.contains("owning research, direct code work"));
    assert!(!crate::hive::planner::PLANNER.contains("Handle focused single-track work directly"));
    assert!(crate::hive::planner::PLANNER.contains("pure non-blocking Lead Coordinator") && crate::hive::planner::PLANNER.contains("<15s"));

    let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Build auth and audit docs',?,'direct','')", args!(ts, json!({"folder": repo.to_string_lossy(), "project": "demo"}).to_string()));
    let p_tid = hive.add_task(p_req, &json!({"title": "Lead", "quote": "Build auth and audit docs", "nodes": ["vm"], "provider": "antigravity", "model": "gemini-4-neon", "effort": "high", "status": "working"}));
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','worker','Lead','working',?,?)", args!(p_tid, ts, ts));
    hive.db.run("update tasks set agent_id=? where id=?", args!(p_aid, p_tid));

    // 2. mode='readonly' rejects non-empty writes[]; writes[] persists task_footprint:{tid} and auto-chains overlapping writers while keeping readonly parallel.
    let err_ro = hive.tool_inner("spawn_subagent", &json!({"title":"Bad RO","prompt":"Edit","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","writes":["src/a.rs"]}), p_aid, p_tid).unwrap_err();
    assert!(err_ro.contains("readonly"));

    let spawn = |args_v: Value| -> Value {
        serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &args_v, p_aid, p_tid).unwrap())).unwrap()
    };
    let s1 = spawn(json!({"title":"Writer 1","prompt":"Edit auth","provider":"antigravity","model":"gemini-4-neon","effort":"high","mode":"write","writes":["src/auth.rs"]}));
    let s1_id = s1["task_id"].as_i64().unwrap();
    let fp1 = hive.db.get("select data_json from objects where kind='hive_config' and scope=?", args!(format!("task_footprint:{s1_id}"))).unwrap();
    assert!(s(&fp1["data_json"]).contains("src/auth.rs") && s(&fp1["data_json"]).contains("\"mode\":\"write\""));

    let s2 = spawn(json!({"title":"Writer 2","prompt":"Edit auth too","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["src/auth.rs"]}));
    let s2_id = s2["task_id"].as_i64().unwrap();
    assert_eq!((s(&s2["status"]).as_str(), &s2["auto_depends_on"]), ("waiting_on", &json!([s1_id])));

    let s3 = spawn(json!({"title":"Writer 3","prompt":"Edit auth third","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["src/auth.rs"]}));
    let s3_id = s3["task_id"].as_i64().unwrap();
    assert_eq!(s(&s3["status"]), "waiting_on");
    assert!(s3["auto_depends_on"].as_array().unwrap().iter().any(|x| x.as_i64() == Some(s2_id)), "3rd overlapping writer must chain onto 2nd waiting writer: {s3}");

    // Readonly subagents sharing reads[] stay parallel; reading an active writer's file chains onto the writer(s).
    let r1 = spawn(json!({"title":"Reader 1","prompt":"Inspect docs","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","reads":["docs/spec.md"]}));
    let r2 = spawn(json!({"title":"Reader 2","prompt":"Inspect docs too","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","reads":["docs/spec.md"]}));
    let r3 = spawn(json!({"title":"Reader Auth","prompt":"Read auth","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","reads":["src/auth.rs"]}));
    assert_ne!(s(&r1["status"]), "waiting_on");
    assert_ne!(s(&r2["status"]), "waiting_on");
    assert_eq!((s(&r3["status"]).as_str(), &r3["auto_depends_on"]), ("waiting_on", &json!([s1_id, s2_id, s3_id])));

    // 3. Split writer (MAX_CONCURRENT_WRITERS=3) vs reader (MAX_CONCURRENT_READERS=3) WIP pools without cross-lane starvation.
    let w2 = spawn(json!({"title":"Writer Disjoint A","prompt":"Edit a.rs","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["src/a.rs"]}));
    let w3 = spawn(json!({"title":"Writer Disjoint B","prompt":"Edit b.rs","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["src/b.rs"]}));
    let w4 = spawn(json!({"title":"Writer Queued","prompt":"Edit c.rs","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["src/c.rs"]}));
    let r_third = spawn(json!({"title":"Reader 3","prompt":"Inspect ui","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","reads":["docs/ui.md"]}));
    let r4_q = spawn(json!({"title":"Reader Queued","prompt":"Inspect api","provider":"antigravity","model":"gemini-helium","effort":"low","mode":"readonly","reads":["docs/api.md"]}));
    assert_eq!((s(&w2["status"]).as_str(), s(&w3["status"]).as_str(), s(&w4["status"]).as_str()), ("open", "open", "queued"));
    assert_eq!((s(&r_third["status"]).as_str(), s(&r4_q["status"]).as_str()), ("open", "queued"));
    let pools = hive.session_subagent_pool_counts(p_tid);
    assert_eq!((pools.running_writers, pools.running_readers), (3, 3));

    // Completing a reader promotes the queued reader EVEN while all 3 writer slots are full and w4 is queued ahead!
    let r1_id = r1["task_id"].as_i64().unwrap();
    hive.db.run("update tasks set status='done' where id=?", args!(r1_id));
    hive.promote_queued_subagents(p_tid);
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
    assert!(matches!(st_of(r4_q["task_id"].as_i64().unwrap()).as_str(), "open" | "working"));
    assert_eq!(st_of(w4["task_id"].as_i64().unwrap()).as_str(), "queued");

    // Clean up pool subagents before testing verify_cmd & same_twice escalation.
    for id in [s1_id, s2_id, s3["task_id"].as_i64().unwrap(), r2["task_id"].as_i64().unwrap(), r3["task_id"].as_i64().unwrap(), w2["task_id"].as_i64().unwrap(), w3["task_id"].as_i64().unwrap(), w4["task_id"].as_i64().unwrap(), r_third["task_id"].as_i64().unwrap(), r4_q["task_id"].as_i64().unwrap()] {
        hive.db.run("update tasks set status='done' where id=?", args!(id));
    }

    // 4. verify_cmd executes deterministically on end_turn(done=true) in gates.rs before accepting completion.
    let v_sub = spawn(json!({"title":"Verify Gate Sub","prompt":"Create flag","provider":"antigravity","model":"gemini-4-neon","effort":"high","verify_cmd":"test -f ok.flag"}));
    let v_tid = v_sub["task_id"].as_i64().unwrap();
    let v_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','subagent','Verify','working',?,?)", args!(v_tid, ts, ts));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(v_aid, v_tid));
    hive.last.lock().unwrap().insert(v_aid, json!({"done": true, "outcome": "Created flag.", "reply": "Done"}).to_string());
    hive.after_turn(v_aid, v_tid, "completed", None);
    assert_eq!(st_of(v_tid), "working");
    assert!(hive.db.all("select text from log where task_id=? and who='gate'", args!(v_tid)).iter().any(|r| s(&r["text"]) == "verify_cmd failed"));
    std::fs::write(repo.join("ok.flag"), "ok").unwrap();
    hive.last.lock().unwrap().insert(v_aid, json!({"done": true, "outcome": "Created ok.flag and verified.", "reply": "Done"}).to_string());
    hive.after_turn(v_aid, v_tid, "completed", None);
    assert_eq!(st_of(v_tid), "done");

    // 5. same_twice (gate_rejections == 2) auto-escalates fast/low-effort subagent tier alongside Attack-the-Premise before 3rd-try harness pause.
    let esc_sub = spawn(json!({"title":"Fast Sub","prompt":"Fix check","provider":"antigravity","model":"gemini-helium","effort":"low","verify_cmd":"exit 1"}));
    let esc_tid = esc_sub["task_id"].as_i64().unwrap();
    let esc_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(?,'antigravity','subagent','Fast','working','gemini-helium','low',?,?)", args!(esc_tid, ts, ts));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(esc_aid, esc_tid));
    for attempt in 1..=3 {
        hive.last.lock().unwrap().insert(esc_aid, json!({"done": true, "outcome": format!("Attempt {attempt}"), "reply": "Done"}).to_string());
        hive.after_turn(esc_aid, esc_tid, "completed", None);
        if attempt == 1 {
            assert_eq!(s(&hive.db.get("select model from tasks where id=?", args!(esc_tid)).unwrap()["model"]), "gemini-helium");
        } else if attempt == 2 {
            let row = hive.db.get("select model, effort, status from tasks where id=?", args!(esc_tid)).unwrap();
            assert_eq!((s(&row["model"]).as_str(), s(&row["effort"]).as_str(), s(&row["status"]).as_str()), ("gemini-4-carbon", "medium", "working"));
            assert!(hive.db.all("select text from log where task_id=? and who='hive'", args!(esc_tid)).iter().any(|r| s(&r["text"]).contains("Auto-escalated subagent")));
        } else {
            let row = hive.db.get("select status, needs_kind from tasks where id=?", args!(esc_tid)).unwrap();
            assert_eq!((s(&row["status"]).as_str(), s(&row["needs_kind"]).as_str()), ("needs", "harness"));
        }
    }
    let _ = std::fs::remove_dir_all(&state);
}
