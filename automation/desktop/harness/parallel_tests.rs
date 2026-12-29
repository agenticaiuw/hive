//! Regression tests for parallel-execution pre-tool and stop hook fixes.
use super::{hook::handle_with_seen, hook_state};
use serde_json::{json, Value};

fn tmp(name: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("hive-par-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    (dir.join("seen.json"), dir.join("hook-state.json"), dir)
}

#[test]
fn stop_gate_blocks_zero_bg_never_refires_on_decrement_and_yields_with_timer() {
    let (_seen, st, dir) = tmp("latch");
    let four = vec![json!({"id":101,"status":"open","title":"A"}), json!({"id":102,"status":"open","title":"B"}), json!({"id":103,"status":"open","title":"C"}), json!({"id":104,"status":"open","title":"D"})];
    // (a) active_bg == 0 with open tasks STILL blocks Stop.
    assert!(matches!(hook_state::evaluate_stop_gate(&st, "s0", true, &four, None, "INV"), hook_state::StopDecision::Block(r) if r.contains("zero active subagents")));

    // (b) Latch keyed on tasks_sig does NOT re-trigger when active_bg decrements (3 -> 2 -> 1); active_bg >= 2 never blocks parallel_subagent_gate.
    assert!(hook_state::parallel_subagent_gate(&st, "s1", "edit_file", &four).is_some() && hook_state::parallel_subagent_gate(&st, "s1", "edit_file", &four).is_none());
    hook_state::track_subagent_start(&st, "s1", "c1"); assert!(hook_state::parallel_subagent_gate(&st, "s1", "edit_file", &four).is_none());
    hook_state::track_subagent_start(&st, "s1", "c2"); hook_state::track_subagent_start(&st, "s1", "c3");
    let mut five = four.clone(); five.push(json!({"id":105,"status":"open","title":"E"}));
    assert_eq!(hook_state::active_subagent_count(&st, "s1"), 3);
    assert!(hook_state::parallel_subagent_gate(&st, "s1", "edit_file", &five).is_none());
    for cid in ["c3", "c2"] { hook_state::track_subagent_end(&st, "s1", cid); assert!(hook_state::parallel_subagent_gate(&st, "s1", "edit_file", &four).is_none()); }

    let wpid = st.parent().unwrap().join("wait-inbox-s2.pid"); std::fs::write(&wpid, std::process::id().to_string()).unwrap();
    hook_state::track_subagent_start(&st, "s2", "w1");
    assert!(matches!(hook_state::evaluate_stop_gate(&st, "s2", true, &four, None, "INV"), hook_state::StopDecision::Block(r) if r.contains("Parallel execution check")));
    hook_state::track_subagent_start(&st, "s2", "w2"); hook_state::track_subagent_start(&st, "s2", "w3");
    for cid in ["w3", "w2"] {
        hook_state::track_subagent_end(&st, "s2", cid);
        assert!(matches!(hook_state::evaluate_stop_gate(&st, "s2", true, &four, None, "INV"), hook_state::StopDecision::Allow { mark_idle: false, skip_checks: true }));
    }
    let _ = std::fs::remove_file(&wpid);

    // (c) active_bg >= 1 && has_waiting_bg_timer allows clean Stop yield.
    hook_state::track_subagent_start(&st, "s-timer", "sub-a"); hook_state::mark_waiting_bg(&st, "s-timer");
    assert!(matches!(hook_state::evaluate_stop_gate(&st, "s-timer", true, &four, None, "INV"), hook_state::StopDecision::Allow { mark_idle: false, skip_checks: true }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn send_message_resumes_subagent_overlapping_files_collapse_and_readonly_skips_gate() {
    let (seen, st, dir) = tmp("ro");
    let dir_s = dir.to_string_lossy().to_string();
    let tasks = vec![json!({"id":201,"status":"working","title":"T1","writes":["src/api.rs"]}), json!({"id":202,"status":"open","title":"T2","writes":["src/ui.svelte"]}), json!({"id":203,"status":"open","title":"T3","writes":["src/db.rs"]})];
    let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/tasks?") { json!(tasks) } else { json!({"messages":[],"tasks":[]}) });

    // (d) invoke_subagent -> Stop -> send_message marks active again -> schedule + Stop yields cleanly.
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"id":"call_1","name":"invoke_subagent","args":{"Role":"W","TypeName":"self","Prompt":"p"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"id":"call_1","name":"invoke_subagent","args":{"Role":"W","Prompt":"p"}},"result":{"conversationId":"sub-w1"}}), "antigravity", "PostToolUse", &hive, Some(&seen)).is_none());
    assert_eq!(hook_state::active_subagent_count(&st, "lead"), 1);
    assert!(handle_with_seen(&json!({"hookEventName":"Stop","rootConversationId":"lead","conversationId":"sub-w1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &hive, Some(&seen)).is_none());
    assert_eq!(hook_state::active_subagent_count(&st, "lead"), 0);
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"name":"send_message","args":{"Recipient":"sub-w1","Message":"Next step"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert_eq!(hook_state::active_subagent_count(&st, "lead"), 1);
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"name":"schedule","args":{"DurationSeconds":300,"Prompt":"wake"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"lead","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &hive, Some(&seen)).is_none());
    hook_state::sync_subagents_list(&st, "lead-wait", &[&json!({"output":"[{\"conversationId\":\"sub-wait\",\"state\":\"waiting_for_dependents\"}]"})]);
    assert_eq!(hook_state::active_subagent_count(&st, "lead-wait"), 1);

    // (e) Overlapping-file tasks collapse into one workstream; read-only commands/tools skip parallel_subagent_gate.
    let same = vec![json!({"id":301,"status":"open","title":"A","writes":["src/app.rs"]}), json!({"id":302,"status":"open","title":"B","writes":["./src/app.rs"]})];
    let mixed = vec![json!({"id":311,"status":"open","title":"A","writes":["src/a.rs"]}), json!({"id":312,"status":"open","title":"B","reads":["src/a.rs"],"writes":["src/b.rs"]}), json!({"id":313,"status":"open","title":"C","writes":["src/b.rs"]}), json!({"id":314,"status":"open","title":"D","writes":["src/c.rs"]})];
    let ro_only = vec![json!({"id":321,"status":"open","title":"R1","reads":["docs/spec.md"]}), json!({"id":322,"status":"open","title":"R2","reads":["docs/spec.md"]})];
    assert_eq!((hook_state::independent_workstream_count(&same), hook_state::independent_workstream_count(&mixed), hook_state::independent_workstream_count(&ro_only)), (1, 2, 2));
    assert!(hook_state::parallel_subagent_gate(&st, "s-ov", "edit_file", &same).is_none());

    for ro in ["git status", "git -C /tmp diff --stat", "git log -n 5", "git fetch origin", "gh run list", "gh run view 99", "ls -la", "cat Cargo.toml | head -n 10", "tail -n 10 README.md", "sed -n '1,10p' Cargo.toml", "grep -rn foo src/ && wc -l Cargo.toml", "rg fn src/ 2>/dev/null", "du -sh . && df -h && ps aux | grep hive", "python3 -c \"import json; print(len(json.load(open('rules.json'))))\""] {
        assert!(hook_state::is_read_only_shell_cmd(ro), "expected read-only: {ro}");
        assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ro-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":ro}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none(), "ro blocked: {ro}");
    }
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ro-s","workspacePaths":[&dir_s],"toolCall":{"name":"browser_read","args":{}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    for rw in ["cargo test -p hive", "git commit -m x", "sed -i '' 's/a/b/' f", "python3 -c \"open('x','w').write('y')\"", "python3 train.py", "echo hi > out.txt"] {
        assert!(!hook_state::is_read_only_shell_cmd(rw), "expected mutating: {rw}");
    }
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"ro-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo test -p hive"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Parallel subagent gate"));
    let _ = std::fs::remove_dir_all(&dir);
}
