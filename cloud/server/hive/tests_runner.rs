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

    // Subagent saves verified deliverable directly onto parent checklist task #ck1 via end_tasks!
    let end_res: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({
        "task": ck1,
        "done": true,
        "outcome": "Removed subtitle line from Subagents sidebar rows on Mac & Web; verified 71/71 tests green."
    }), sub_aid, sub_tid).unwrap())).unwrap();
    assert_eq!(end_res["ok"], json!(true));
    let ck1_after = hive.db.get("select status, outcome from tasks where id=?", args!(ck1)).unwrap();
    assert_eq!(s(&ck1_after["status"]), "done");
    assert!(s(&ck1_after["outcome"]).contains("Removed subtitle line"));

    // Now subagent's end_turn(done=true) passes the assigned-target gate cleanly.
    assert!(hive.check_completion_gates(sub_aid, sub_tid, &json!({"done": true, "outcome": "Saved deliverable directly to target checklist task."})).is_ok());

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
