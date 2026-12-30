use super::dispatch::handle_with_seen;
use super::{canonical_folder, hook_state};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn pretooluse_enforces_task_recording_across_harnesses_and_mid_turn_prompts() {
    let dir = std::env::temp_dir().join(format!("hive-taskgate-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
    let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":94,"status":"working","title":"Existing task"}])); }
        if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([])); }
        Ok(json!({"messages":[],"tasks":[]}))
    };
    let p1 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Our target is 5x more compression on audio codecs","invocationNum":4});
    assert!(handle_with_seen(&p1, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
    for ok_ev in [
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{}}}}),
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.py"}}}),
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"grep_search","args":{"Query":"codec"}}}),
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"memory","Arguments":{"action":"search","query":"codec"}}}}),
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"objects","Arguments":{"action":"list","kind":"fact"}}}}),
        json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_rule","Arguments":{"scope":"","rule":"r","quote":"q"}}}}),
    ] { assert!(handle_with_seen(&ok_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none(), "read-only tool must be allowed before add_tasks: {ok_ev}"); }
    let edit_ev = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.py","Target":"x","Replacement":"y"}}});
    let run = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 train.py"}}});
    for bad_ev in [
        &edit_ev, &run,
        &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"memory","Arguments":{"action":"save_profile","key":"k","value":"v"}}}}),
        &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"ui","Arguments":{"action":"publish_app","slug":"demo","html":"<svg/>"}}}}),
        &json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"handoff","Arguments":{"request":"do it"}}}}),
    ] { let d = handle_with_seen(bad_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap(); assert_eq!(d["decision"], "deny"); assert!(d["reason"].as_str().unwrap().contains("add_tasks")); }
    let stop_untracked = json!({"hookEventName":"Stop","conversationId":"t-1","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
    let stop_out = handle_with_seen(&stop_untracked, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
    assert_eq!(stop_out["decision"], "continue"); assert!(stop_out["reason"].as_str().unwrap().contains("add_tasks"));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    let add = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"5x audio compression"}}}});
    assert!(handle_with_seen(&add, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&edit_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    let p2 = json!({"hookEventName":"PreInvocation","conversationId":"t-1","workspacePaths":[&dir_s],"lastUserInput":"Make sure vision model is integrated cleanly too","invocationNum":9});
    assert!(handle_with_seen(&p2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_some() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"] == "deny");
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":94}}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&run, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"] == "deny");
    let ask = json!({"hookEventName":"PreToolUse","conversationId":"t-1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"ask_owner","Arguments":{"question":"Which vision backend?","grounded_in":"Checked Cargo.toml","options":[{"label":"Local","recommended":true},{"label":"Remote"}]}}}});
    assert!(handle_with_seen(&ask, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&stop_untracked, "antigravity", "Stop", &hive, Some(&seen)).is_none());
    let pro = json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"Fix 0-units bug"}}}});
    assert!(handle_with_seen(&pro, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t-pro","workspacePaths":[&dir_s],"lastUserInput":"0 units spent? fix metering right now","invocationNum":5}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-pro","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"python3 check.py"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t-ack","workspacePaths":[&dir_s],"lastUserInput":"fix bug","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_some());
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Target":"a","Replacement":"b"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
    assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t-ack","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git status"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
    assert!(!dir.join(".hive").exists());
    std::fs::remove_dir_all(&dir).ok();
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]
    #[test]
    fn prop_task_recording_gate_state_machine_invariants(ops in proptest::collection::vec(0u8..7, 1..20)) {
        let dir = std::env::temp_dir().join(format!("hive-prop-gate-{}-{}", std::process::id(), ops.len()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
        let hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p.starts_with("/api/tasks?") { json!([{"id":9,"status":"working","title":"Open"}]) } else if m == "GET" && p.starts_with("/api/rules?") { json!([]) } else { json!({"messages":[],"tasks":[]}) });
        let (mut pending, mut prepaid, mut cleared_recently) = (false, false, false);
        for (step, op) in ops.iter().enumerate() {
            let ev = match op {
                0 => json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":format!("Build real streaming codec feature step {step}"),"invocationNum":step}),
                1 => json!({"hookEventName":"PreInvocation","conversationId":"s1","workspacePaths":[&dir_s],"lastUserInput":"<SYSTEM_MESSAGE>ping</SYSTEM_MESSAGE>","invocationNum":step}),
                2 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"t"}}}}),
                3 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"task_status","Arguments":{"task":9}}}}),
                4 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}),
                5 => json!({"hookEventName":"PreToolUse","conversationId":"s1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}}),
                _ => json!({"hookEventName":"PreToolUse","conversationId":"peer","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo check"}}}),
            };
            let out = handle_with_seen(&ev, "antigravity", if *op <= 1 { "PreInvocation" } else { "PreToolUse" }, &hive, Some(&seen));
            match op {
                0 => if prepaid { prepaid = false; pending = false; } else { pending = true; },
                1 => {}
                2 => { proptest::prop_assert!(out.is_none()); if pending { pending = false; cleared_recently = true; prepaid = false; } else if !cleared_recently { prepaid = true; } }
                3 | 4 => proptest::prop_assert!(out.is_none()),
                5 => proptest::prop_assert_eq!(out.is_some(), pending),
                _ => proptest::prop_assert!(out.is_none()),
            }
        }
        proptest::prop_assert!(!dir.join(".hive").exists()); std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn external_workspace_gate_nudges_once_after_edit() {
    let dir = std::env::temp_dir().join(format!("hive-ws-gate-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    let dir2 = std::env::temp_dir().join(format!("hive-rebind-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir2); std::fs::create_dir_all(&dir2).unwrap();
    let (dir_s, dir2_s, seen) = (dir.to_string_lossy().to_string(), dir2.to_string_lossy().to_string(), dir.join("s.json"));
    let hive = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":77,"has_view":0}]) } else { json!([]) });
    let end = json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"end_tasks","Arguments":{"task":77,"done":true,"outcome":"ok"}}}});
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Replacement":"fn a(){}"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && handle_with_seen(&end, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    let sh = |_m: &str, p: &str, _b: Option<&Value>| Ok(if p.starts_with("/api/tasks") { json!([{"id":78,"has_view":1}]) } else { json!([]) });
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ws1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"b.rs","Replacement":"fn b(){}"}}}), "antigravity", "PreToolUse", &sh, Some(&seen)).is_none() && handle_with_seen(&end, "antigravity", "PreToolUse", &sh, Some(&seen)).is_none());
    let subs_logged = std::cell::RefCell::new(Vec::<(String, Value)>::new());
    let mh = |m: &str, p: &str, b: Option<&Value>| {
        if m == "POST" && p.starts_with("/api/tasks/") && p.ends_with("/progress") { if let Some(v) = b { if v["who"] == "subagent" { subs_logged.borrow_mut().push((p.to_string(), serde_json::from_str(v["text"].as_str().unwrap_or("{}")).unwrap_or(Value::Null))); } } }
        Ok(if p.starts_with("/api/tasks") { json!([{"id":1,"status":"working","title":"Task A"},{"id":2,"status":"working","title":"Audit CSS styles"}]) } else { json!([]) })
    };
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Handle first workstream now","invocationNum":0}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("2 independent tasks are open — immediately launch parallel subagents"));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"update_focus","args":{"focus":"working"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Prompt":"x"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).unwrap()["decision"] == "deny" && subs_logged.borrow().is_empty());
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"First workstream","quote":"Handle first workstream now","folder":&dir2_s}}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hive","ToolName":"add_tasks","Arguments":{"title":"Keep quoted events inline","quote":"Also keep quoted Life Coach events inline without newlines"}}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Also keep quoted Life Coach events inline without newlines","invocationNum":2}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("Existing `working` task(s) with no active subagent"));
    assert_eq!(hook_state::session_folder(&seen.with_file_name("hook-state.json"), "q1").as_deref(), Some(canonical_folder(&dir2_s).as_str()));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"id":"toolu_1","name":"invoke_subagent","args":{"Role":"CSS Auditor","TypeName":"self","Prompt":"audit styles","Model":"flash"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"q1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &mh, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("only 1 active subagent") && handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"q1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &mh, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"id":"toolu_1","name":"invoke_subagent","args":{"Role":"CSS Auditor","Prompt":"audit styles"}},"result":{"conversationId":"sub-cid-9"}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PostToolUse","rootConversationId":"q1","conversationId":"sub-cid-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"src/app.css"}}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PostToolUse","rootConversationId":"q1","conversationId":"sub-cid-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"src/app.css"}}}), "antigravity", "PostToolUse", &mh, Some(&seen)).is_none() && { let w = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Quick mid-run steer while CSS subagent runs","invocationNum":3}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string(); w.contains("Existing `working` task(s) with no active subagent (#1 Task A)") && !w.contains("no active subagent (#1 Task A, #2") } && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"manage_subagents","args":{"Action":"kill","ConversationIds":["sub-cid-9"]}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hook_event_name":"SubagentStop","session_id":"q1","agent_id":"ag-7","agent_type":"Explore","last_assistant_message":"Found 2 bugs"}), "claude", "SubagentStop", &mh, Some(&seen)).is_none());
    let sl = subs_logged.borrow();
    assert!(sl.len() == 5 && (sl[0].0.as_str(), sl[0].1["id"].as_str(), sl[0].1["name"].as_str(), sl[0].1["status"].as_str(), sl[1].0.as_str(), sl[1].1["id"].as_str(), sl[1].1["call_id"].as_str()) == ("/api/tasks/2/progress", Some("toolu_1"), Some("CSS Auditor"), Some("working"), "/api/tasks/2/progress", Some("sub-cid-9"), Some("toolu_1")) && (sl[2].0.as_str(), sl[2].1["heartbeat"].as_bool(), sl[2].1["summary"].as_str(), sl[3].0.as_str(), sl[3].1["status"].as_str(), sl[4].1["id"].as_str(), sl[4].1["summary"].as_str()) == ("/api/tasks/2/progress", Some(true), Some("Editing src/app.css"), "/api/tasks/2/progress", Some("done"), Some("ag-7"), Some("Found 2 bugs")));
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"q1","workspacePaths":[&dir_s],"lastUserInput":"Now update the unrelated database migration script","invocationNum":4}), "antigravity", "PreInvocation", &mh, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("no active subagent (#1 Task A, #2 Audit CSS styles)") && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).is_none() && handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"q1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"b.rs","Target":"x","Replacement":"y"}}}), "antigravity", "PreToolUse", &mh, Some(&seen)).unwrap()["decision"] == "deny");
    let (cp, hits) = (seen.with_file_name("hook-state.json"), AtomicUsize::new(0));
    assert_eq!(hook_state::cached_get(&cp, "locks", 20, || { hits.fetch_add(1, Ordering::SeqCst); Ok(json!([{"lock":"x"}])) }), json!([{"lock":"x"}]));
    assert_eq!((hook_state::cached_get(&cp, "locks", 20, || { hits.fetch_add(1, Ordering::SeqCst); Ok(json!([])) }), hits.load(Ordering::SeqCst)), (json!([{"lock":"x"}]), 1));
    std::fs::remove_dir_all(&dir2).ok(); std::fs::remove_dir_all(&dir).ok();
}
