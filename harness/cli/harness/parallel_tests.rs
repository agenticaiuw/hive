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
    let tasks = std::cell::RefCell::new(vec![json!({"id":201,"status":"working","title":"T1","writes":["src/api.rs"]}), json!({"id":202,"status":"open","title":"T2","writes":["src/ui.svelte"]}), json!({"id":203,"status":"open","title":"T3","writes":["src/db.rs"]})]);
    let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/tasks?") { json!(*tasks.borrow()) } else { json!({"messages":[],"tasks":[]}) });

    // (d) invoke_subagent -> Stop blocks until #201 closed -> send_message marks active again -> schedule + Stop yields cleanly.
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"id":"call_1","name":"invoke_subagent","args":{"Role":"W","TypeName":"self","Prompt":"Fix #201"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"lead","workspacePaths":[&dir_s],"toolCall":{"id":"call_1","name":"invoke_subagent","args":{"Role":"W","Prompt":"Fix #201"}},"result":{"conversationId":"sub-w1"}}), "antigravity", "PostToolUse", &hive, Some(&seen)).is_none());
    assert_eq!(hook_state::active_subagent_count(&st, "lead"), 1);
    assert!(handle_with_seen(&json!({"hookEventName":"Stop","rootConversationId":"lead","conversationId":"sub-w1","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("end_tasks(task=201"));
    tasks.borrow_mut()[0]["status"] = json!("done");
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

#[test]
fn prompt_hook_eliminates_boilerplate_and_cuts_steady_state_tokens_by_over_74_percent() {
    let (seen, _st, dir) = tmp("tok");
    let (dir_s, tasks) = (dir.to_string_lossy().to_string(), std::cell::RefCell::new(vec![json!({"id":501,"status":"working","title":"Ship hook delta cleanup","quote":"Clean up hook delta bloat"})]));
    let hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p.starts_with("/api/tasks?") { json!(*tasks.borrow()) } else if m == "GET" && p.starts_with("/api/rules?") { json!([{"id":1,"text":"Answer directly first","scope":""}]) } else { json!({"messages":[],"tasks":[]}) });
    let send = |pr: &str, inv: i64| handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"tok-1","workspacePaths":[&dir_s],"lastUserInput":pr,"invocationNum":inv}), "antigravity", "PreInvocation", &hive, Some(&seen)).map(|v| v["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    let tok_est = |s: &str| s.len().div_ceil(4);
    let (init, clean_steady, untracked_steady) = (send("Clean up hook delta bloat", 0), send("Clean up hook delta bloat right now", 1), send("Add regression unit tests for billing", 2));
    let (t0, t1, t2) = (tok_est(&init), tok_est(&clean_steady), tok_est(&untracked_steady));
    eprintln!("token_metrics init={t0} clean_steady={t1} untracked_steady={t2} chars=({},{},{})", init.len(), clean_steady.len(), untracked_steady.len());
    assert!(t0 >= 250 && t1 == 0 && t2 <= 350 && t2 * 100 <= t0 * 32, "t0={t0} t1={t1} t2={t2}");
    tasks.borrow_mut().push(json!({"id":502,"status":"open","title":"Verify metric","quote":"Verify metric"}));
    let changed = send("Verify metric now", 3);
    assert!(changed.contains("#502") && !changed.contains("Hive defaults:"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stop_hook_executes_file_globbed_check_cmd_for_dirty_and_touched_files() {
    let (seen, st, dir) = tmp("stop-glob");
    let repo = dir.join("repo"); std::fs::create_dir_all(repo.join("src")).unwrap();
    let repo_s = repo.to_string_lossy().to_string();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &repo_s]).args(a).status().unwrap().success());
    git(&["init", "-q"]); git(&["config", "user.email", "t@t"]); git(&["config", "user.name", "t"]);
    std::fs::write(repo.join("src/app.css"), "body { color: #fff; }\n").unwrap();
    std::fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&["add", "."]); git(&["commit", "-qm", "init"]);

    let rules = json!([
        {"id": 31, "text": "CSS check", "scope": "", "when_json": "{\"path_glob\":\"**/*.{css,swift}\"}", "check_cmd": "exit 1"}
    ]);
    let open_tasks = std::cell::RefCell::new(json!([]));
    let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p.starts_with("/api/rules?") { return Ok(rules.clone()); }
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(open_tasks.borrow().clone()); }
        Ok(json!({"messages": [], "tasks": []}))
    };
    let stop = |sid: &str| json!({"hook_event_name":"Stop","session_id":sid,"cwd":&repo_s});

    // 1. Clean repo (only non-matching .rs dirty) -> **/*.{css,swift} check_cmd does NOT run.
    std::fs::write(repo.join("src/main.rs"), "fn main() { let _ = 1; }\n").unwrap();
    assert!(handle_with_seen(&stop("s-clean-rs"), "claude", "Stop", &hive, Some(&seen)).is_none());

    // 2. Dirty .css file in git diff HEAD -> **/*.{css,swift} check_cmd MUST execute and block Stop!
    std::fs::write(repo.join("src/app.css"), "body { color: #000; }\n").unwrap();
    let blk_css = handle_with_seen(&stop("s-dirty-css"), "claude", "Stop", &hive, Some(&seen)).unwrap();
    assert_eq!(blk_css["decision"], "block");
    assert!(blk_css["reason"].as_str().unwrap().contains("R31"), "got: {blk_css}");

    // 3. Even with open tasks + attempt > 2, edited session NEVER skips Stop check_cmd!
    *open_tasks.borrow_mut() = json!([{"id": 44, "status": "working", "title": "Fix styles"}]);
    hook_state::set_flag(&st, "s-esc", "edited");
    assert!(handle_with_seen(&stop("s-esc"), "claude", "Stop", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Unfinished Hive Tasks"));
    assert!(handle_with_seen(&stop("s-esc"), "claude", "Stop", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("SECOND STOP ATTEMPT"));
    let third = handle_with_seen(&stop("s-esc"), "claude", "Stop", &hive, Some(&seen)).unwrap();
    assert!(third["decision"] == "block" && third["reason"].as_str().unwrap().contains("R31"), "attempt > 2 on edited session must still run Stop check_cmd: {third}");

    // 4. Touched .swift file recorded in hook_state triggers **/*.{css,swift} even after git clean.
    git(&["checkout", "--", "src/app.css", "src/main.rs"]);
    *open_tasks.borrow_mut() = json!([]);
    hook_state::record_touched(&st, "s-touched-swift", &[(repo.join("src/View.swift").to_string_lossy().into_owned(), 2)]);
    let blk_swift = handle_with_seen(&stop("s-touched-swift"), "claude", "Stop", &hive, Some(&seen)).unwrap();
    assert!(blk_swift["decision"] == "block" && blk_swift["reason"].as_str().unwrap().contains("R31"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn relocated_harness_hook_core_and_track_7b_gates() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (seen, state, dir) = tmp("core7b");
    let dir_s = dir.to_string_lossy().to_string();
    // 1. Full-access Codex tracking + apply_patch checks (relocated from harness/mod.rs).
    let codex_hive = |_: &str, path: &str, _: Option<&Value>| Ok(if path.starts_with("/api/rules?") { json!([{"id":8,"text":"Keep it simple","when":{"pin_workspace":true}}]) } else { json!([]) });
    let mut ev = json!({"hook_event_name":"UserPromptSubmit","session_id":"main","cwd":&dir,"prompt":"Fix the sidebar","permission_mode":"bypassPermissions"});
    let send = |e: &Value| handle_with_seen(e, "codex", "", &codex_hive, Some(&seen));
    assert!(send(&ev).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("add_tasks"));
    let cmd = json!({"hook_event_name":"PreToolUse","session_id":"main","cwd":&dir,"tool_name":"Bash"});
    for key in ["agent_id", "agent_type"] {
        let mut child = cmd.clone(); child[key] = json!("worker"); assert!(send(&child).is_none());
        child["tool_input"] = json!({"command":"git push --force origin main"}); assert_eq!(send(&child).unwrap()["decision"], "block");
        child["hook_event_name"] = json!("Stop"); assert!(send(&child).is_none());
    }
    assert_eq!(send(&cmd).unwrap()["decision"], "block");
    hook_state::mark_task_recorded(&state, "main", true); assert!(send(&cmd).is_none());
    let patch = |body: &str| send(&json!({"hook_event_name":"PreToolUse","session_id":"main","cwd":&dir,"tool_name":"apply_patch","tool_input":{"command":format!("*** Begin Patch\n{body}*** End Patch")}}));
    let add = "+x\n".repeat(126);
    assert!(patch(&format!("*** Add File: a.rs\n{add}*** Add File: b.rs\n{add}")).unwrap()["reason"].as_str().unwrap().contains("250"));
    let edit = "*** Add File: Menu.svelte\n+x\n";
    assert!(patch(edit).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R8 Keep it simple") && patch(edit).is_none());
    send(&json!({"hook_event_name":"PreCompact","session_id":"main","cwd":&dir}));
    assert!(patch(edit).is_some() && patch(&format!("*** Update File: a.rs\n@@\n{}{add}", "-y\n".repeat(126))).is_none());
    assert!(patch("*** Add File: a.rs\n+x\n*** Delete File: AGENTS.md\n").unwrap()["reason"].as_str().unwrap().contains("protected"));
    ev["agent_type"] = json!("explorer"); ev["session_id"] = json!("child"); let _ = send(&ev);
    assert!(hook_state::pending_prompt(&state, "child").is_none());

    // 2. Claude dedup + compaction recovery + telemetry (relocated from harness/mod.rs).
    let (posts, rule_gets, telem) = (AtomicUsize::new(0), AtomicUsize::new(0), std::cell::RefCell::new(Vec::<Value>::new()));
    let c_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
        if m == "POST" && p.starts_with("/api/requests") { posts.fetch_add(1, Ordering::SeqCst); return Ok(json!({"id":77})); }
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":55,"status":"working","title":"Ship auth fix"}])); }
        if m == "GET" && p.starts_with("/api/context/brief?") { return Ok(json!({"mode":"workspace","brief_text":"- [M7] stack: Rust","memory_ids":[7]})); }
        if m == "GET" && p.starts_with("/api/rules?") { rule_gets.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":1,"text":"Answer first","scope":""},{"id":2,"text":"Follow Rust style","scope":"","when_json":"{\"path_glob\":\"**/*.rs\"}"}])); }
        Ok(json!({"messages":[],"tasks":[]}))
    };
    let cev = json!({"hook_event_name":"UserPromptSubmit","session_id":"c-1","cwd":&dir_s,"prompt":"Fix auth in src/auth.rs"});
    let ctx = handle_with_seen(&cev, "", "", &c_hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
    assert!(ctx.contains("R1 Answer first") && ctx.contains("#55") && handle_with_seen(&cev, "", "", &c_hive, Some(&seen)).is_none() && (posts.load(Ordering::SeqCst), rule_gets.load(Ordering::SeqCst)) == (0, 1));
    let rs = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"c-1","workspacePaths":[&dir_s],"lastUserInput":format!("<CONTEXT_SUMMARY>\n{}", "s ".repeat(400)),"invocationNum":3}), "antigravity", "PreInvocation", &c_hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(rs.contains("R1 Answer first") && rs.contains("#55 [working] Ship auth fix") && telem.borrow().iter().any(|v| v["trigger"] == "after_compact"));

    // 3. Repo rules.json + secret_guard stop gate (relocated & expanded) + PreToolUse external MCP outbound + PostToolUse Lead advisory.
    let repo = dir.join("repo"); std::fs::create_dir_all(repo.join("src")).unwrap();
    let repo_s = repo.to_string_lossy().to_string();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    std::fs::write(repo.join("rules.json"), r#"{"version":1,"rules":[{"id":"no-ban","severity":"block","summary":"No banned token","when":{"events":["stop"],"diff_glob":"**/*.rs"},"check":{"kind":"diff_ban","added_literals":["FORBIDDEN_TOKEN"]}}]}"#).unwrap();
    std::fs::write(repo.join("src/a.rs"), "pub fn ok() {}\n").unwrap();
    git(&["init", "-q"]); git(&["add", "."]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::write(repo.join("src/a.rs"), "pub fn ok() { let _ = \"FORBIDDEN_TOKEN\"; }\n").unwrap();
    hook_state::record_touched(&state, "rj-1", &[(repo.join("src/a.rs").to_string_lossy().into(), 1)]);
    let empty_hive = |_m: &str, _p: &str, _: Option<&Value>| Ok(json!([]));
    let rres = handle_with_seen(&json!({"hook_event_name":"Stop","session_id":"rj-1","cwd":&repo_s}), "claude", "Stop", &empty_hive, Some(&seen)).unwrap();
    assert!(rres["decision"] == "block" && rres["reason"].as_str().unwrap().contains("no-ban") && rres["reason"].as_str().unwrap().contains("rules.json"));

    let apr_hive = |m: &str, p: &str, b: Option<&Value>| Ok(if m == "POST" && p == "/api/approvals" { assert_eq!(b.unwrap()["action"], "outbound_message"); json!({"id":"apr-m1","status":"pending"}) } else if p.starts_with("/api/tasks?") { json!([{"id":1,"status":"open","title":"T1"},{"id":2,"status":"working","title":"T2"}]) } else { json!([]) });
    let out_blk = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"m-1","workspacePaths":[&repo_s],"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"hub","ToolName":"send_email","Arguments":{"to":"x@example.com","subject":"Hi","body":"Hello"}}}}), "antigravity", "PreToolUse", &apr_hive, Some(&seen)).unwrap();
    assert_eq!(out_blk["decision"], "deny");
    std::fs::write(repo.join("src/f1.rs"), "pub fn f1() {}\n").unwrap(); std::fs::write(repo.join("src/f2.rs"), "pub fn f2() {}\n").unwrap();
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"ld-1","workspacePaths":[&repo_s],"toolCall":{"name":"edit_file","args":{"Path":repo.join("src/f1.rs").to_string_lossy()}}}), "antigravity", "PostToolUse", &apr_hive, Some(&seen)).is_none());
    let adv = handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"ld-1","workspacePaths":[&repo_s],"toolCall":{"name":"edit_file","args":{"Path":repo.join("src/f2.rs").to_string_lossy()}}}), "antigravity", "PostToolUse", &apr_hive, Some(&seen)).unwrap();
    assert!(adv.get("decision").is_none() && adv["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("Lead direct-write advisory"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hive_app_channel_tag_distinguishes_inbox_from_ide_prompts_and_delegated_subagents_log_tool_steps() {
    let (seen, state, dir) = tmp("ch-sub");
    let dir_s = dir.to_string_lossy().to_string();
    let tag = "[Channel: Hive App — owner is reading Hive Task outcomes, NOT IDE chat. Deliver every answer/explanation directly inside a Task outcome via end_tasks (not IDE chat prose). Keep any IDE turn text minimal/empty.]";

    // 1. Direct IDE prompt MUST NOT carry the Hive App channel tag.
    let ide_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[],"tasks":[]}) } else { json!([]) });
    let ide_out = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"ide-direct","workspacePaths":[&dir_s],"lastUserInput":"Explain how caching works here","invocationNum":0}), "antigravity", "PreInvocation", &ide_hive, Some(&seen)).unwrap();
    let ide_msg = ide_out["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(!ide_msg.contains("[Channel: Hive App"), "direct IDE prompt must not include Hive App channel tag: {ide_msg}");
    assert!(ide_msg.contains("respond directly inside the chat") && !ide_msg.contains("keep your visible chat reply to at most 1"), "direct IDE prompt must instruct direct chat reply: {ide_msg}");

    // 2. Hive App owner messages via PreInvocation, PreToolUse, and Stop MUST carry explicit [Channel: Hive App ...] tag; A2A messages must not.
    let owner_inb = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From owner about task #77: what is the ETA?"}],"tasks":[]}) } else { json!([]) });
    let pre_inv = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"app-inv","workspacePaths":[&dir_s],"lastUserInput":"","invocationNum":0}), "antigravity", "PreInvocation", &owner_inb, Some(&seen)).unwrap();
    assert!(pre_inv["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains(tag));

    let pre_tool = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"app-tool","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &owner_inb, Some(&seen)).unwrap();
    assert!(pre_tool["decision"] == "deny" && pre_tool["reason"].as_str().unwrap().contains(tag));

    let stop_wake = handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"app-stop","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &owner_inb, Some(&seen)).unwrap();
    assert!(stop_wake["decision"] == "continue" && stop_wake["reason"].as_str().unwrap().contains(tag));

    let a2a_inb = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From worker #2 about task #77: done"}],"tasks":[]}) } else { json!([]) });
    let a2a_tool = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"app-a2a","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &a2a_inb, Some(&seen)).unwrap();
    assert!(!a2a_tool["reason"].as_str().unwrap().contains("[Channel: Hive App"));

    // 3. Delegated Antigravity subagent emits unthrottled tool-item logs on PreToolUse (deduped on PostToolUse) and records touched files under subagent ID.
    let posts = std::cell::RefCell::new(Vec::<(String, Value)>::new());
    let sub_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" { posts.borrow_mut().push((p.to_string(), b.cloned().unwrap_or(Value::Null))); }
        Ok(json!({"ok": true}))
    };
    hook_state::remember_subagent_task(&state, "lead-par", &["sub-child"], 4824, "UI Specialist");
    let f1 = dir.join("src/A.svelte"); let f2 = dir.join("src/B.svelte");
    let mk_write = |ev: &str, p: &std::path::Path| json!({"hookEventName":ev,"rootConversationId":"lead-par","conversationId":"sub-child","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":p.to_string_lossy(),"Content":"<div/>\n"}}});
    assert!(handle_with_seen(&mk_write("PreToolUse", &f1), "antigravity", "PreToolUse", &sub_hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&mk_write("PostToolUse", &f1), "antigravity", "PostToolUse", &sub_hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&mk_write("PreToolUse", &f2), "antigravity", "PreToolUse", &sub_hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","rootConversationId":"lead-par","conversationId":"sub-child","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"npm test"}}}), "antigravity", "PreToolUse", &sub_hive, Some(&seen)).is_none());
    let tool_posts: Vec<Value> = posts.borrow().iter().filter(|(p, b)| p == "/api/tasks/4824/progress" && b["who"] == "tool-item").map(|(_, b)| serde_json::from_str::<Value>(b["text"].as_str().unwrap()).unwrap()).collect();
    assert_eq!(tool_posts.len(), 3, "expected 2 write_file + 1 run_command without PostToolUse duplicate: {tool_posts:?}");
    assert_eq!((tool_posts[0]["tool"].as_str(), tool_posts[0]["path"].as_str(), tool_posts[1]["path"].as_str(), tool_posts[2]["command"].as_str()), (Some("write_file"), Some("src/A.svelte"), Some("src/B.svelte"), Some("npm test")));
    let (touched, from_sub) = hook_state::touched_files_for_task(&state, "sub-child", 4824);
    assert!(from_sub && touched.len() == 2, "subagent direct lookup must resolve touched files: from_sub={from_sub} touched={touched:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn check_bloat_waiver_and_wrangler_staging_config_verify_via_live_harness_paths() {
    let (_seen, st, dir) = tmp("bloat-wrangler");
    let ds = dir.to_string_lossy().into_owned();
    let repo_name = dir.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &ds]).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    for i in 0..3 {
        std::fs::write(dir.join(format!("src/s{i}.rs")), format!("pub fn s{i}() {{}}\n")).unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", &format!("s{i}")]);
    }
    std::fs::write(dir.join("src/s0.rs"), "pub fn s0() {}\npub mod f;\n").unwrap();
    std::fs::write(dir.join("src/f1.rs"), "pub fn a() {}\n".repeat(220)).unwrap();
    std::fs::write(dir.join("src/f2.rs"), "pub fn b() {}\n".repeat(220)).unwrap();
    git(&["add", "src/s0.rs", "src/f1.rs", "src/f2.rs"]);

    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let mock_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p == "/api/approvals/apr-ok" {
            return Ok(json!({"id": "apr-ok", "status": "approved", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 5_000}));
        }
        if m == "GET" && p == "/api/approvals/apr-pend" {
            return Ok(json!({"id": "apr-pend", "status": "pending", "action": "bloat_waiver", "project": repo_name, "decided_at": now_ms - 5_000}));
        }
        if m == "GET" && p == "/api/approvals/apr-wrong" {
            return Ok(json!({"id": "apr-wrong", "status": "approved", "action": "publish_action", "project": repo_name, "decided_at": now_ms - 5_000}));
        }
        Err("404 not found".into())
    };
    assert!(super::approvals::check_bloat_staged_with_hive(&mock_hive, &ds, None).is_some());
    assert!(super::approvals::check_bloat_staged_with_hive(&mock_hive, &ds, Some("apr-ok")).is_none());
    assert!(super::approvals::check_bloat_staged_with_hive(&mock_hive, &ds, Some("apr-pend")).is_some());
    assert!(super::approvals::check_bloat_staged_with_hive(&mock_hive, &ds, Some("apr-wrong")).is_some());
    assert!(super::approvals::check_bloat_staged_with_hive(&mock_hive, &ds, Some("apr-missing")).is_some());
    assert!(super::approvals::check_bloat_staged_for_cmd(&mock_hive, &ds, "HIVE_BLOAT_APPROVAL=apr-ok git commit -m 'port'").is_none());
    assert!(super::approvals::check_bloat_staged_for_cmd(&mock_hive, &ds, "HIVE_BLOAT_APPROVAL=apr-pend git commit -m 'port'").is_some());
    assert_eq!(super::approvals::extract_shell_env_var("git commit -m 'HIVE_BLOAT_APPROVAL=apr-ok'", "HIVE_BLOAT_APPROVAL"), None);

    // Staging-only relative wrangler --config passes approval gate; prod-route config stays gated.
    std::fs::write(dir.join("wrangler.staging.toml"), "name = \"demo-web-staging\"\nmain = \"src/index.ts\"\n").unwrap();
    std::fs::write(dir.join("wrangler.prod.toml"), "name = \"demo-web-staging\"\nroutes = [{ pattern = \"example.com/*\" }]\n").unwrap();
    let pend_hive = |_: &str, _: &str, _: Option<&Value>| Ok(json!({"id": "apr-w", "status": "pending"}));
    assert!(super::approvals::gate_shell_command_with(&st, &pend_hive, true, ("antigravity", &["s-w1"], &ds), "npx wrangler deploy --config wrangler.staging.toml", "Deploy staging", (std::time::Duration::ZERO, std::time::Duration::ZERO, 1)).is_none());
    assert_eq!(super::approvals::gate_shell_command_with(&st, &pend_hive, true, ("antigravity", &["s-w2"], &ds), "npx wrangler deploy --config wrangler.prod.toml", "Deploy prod", (std::time::Duration::ZERO, std::time::Duration::ZERO, 1)).unwrap()["decision"], "deny");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn external_subagent_hooks_report_pinned_fallback_rekey_manage_list_kill_all_and_rootless_stop() {
    let (seen, st, dir) = tmp("ext-sub-report");
    let (dir_s, posts) = (dir.to_string_lossy().to_string(), std::cell::RefCell::new(Vec::<(String, Value)>::new()));
    let tasks = vec![json!({"id":55,"status":"working","title":"Ship state projection"})];
    let hive = |m: &str, p: &str, b: Option<&Value>| {
        if m == "POST" { posts.borrow_mut().push((p.into(), b.cloned().unwrap_or(Value::Null))); }
        Ok(if m == "GET" && p.starts_with("/api/tasks?") { json!(tasks) } else { json!({"messages":[],"tasks":[]}) })
    };
    // 1. Subagent 1 owns #55 (no call_id -> PostToolUse rekeys using pre_id as call_id & emits target_task_ids=[55]).
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Role":"Server Fixer","Prompt":"Fix #55"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Role":"Server Fixer","Prompt":"Fix #55"}},"toolResponse":{"text":"Created the following subagent: {\"conversationId\":\"uuid-s1\",\"meta\":{\"ok\":true}}"}}), "antigravity", "PostToolUse", &hive, Some(&seen)).is_none());
    // 2. Subagent 2 launches while #55 is pinned -> STILL posts who='subagent' (non-owned fallback) and stops cleanly without rootConversationId!
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"id":"c-ro","name":"invoke_subagent","args":{"Role":"Researcher","Prompt":"Inspect logs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"id":"c-ro","name":"invoke_subagent","args":{"Role":"Researcher","Prompt":"Inspect logs"}},"result":{"conversationId":"uuid-s2"}}), "antigravity", "PostToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"uuid-s2","terminationReason":"NO_TOOL_CALL"}), "antigravity", "Stop", &hive, Some(&seen)).is_none());
    // 3. manage_subagents(list) posts heartbeat for running uuid-s1 and done for newly idle uuid-s3; kill_all posts done for remaining active subagents.
    hook_state::track_subagent_start(&st, "lead-x", "uuid-s3");
    hook_state::remember_subagent_task(&st, "lead-x", &["uuid-s3"], 55, "Helper 3");
    assert!(handle_with_seen(&json!({"hookEventName":"PostToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"name":"manage_subagents","args":{"Action":"list"}},"tool_response":{"output":"[{\"conversationId\":\"uuid-s1\",\"state\":\"running\"},{\"conversationId\":\"uuid-s3\",\"state\":\"idle\"}]"}}), "antigravity", "PostToolUse", &hive, Some(&seen)).is_none());
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"lead-x","workspacePaths":[&dir_s],"toolCall":{"name":"manage_subagents","args":{"Action":"kill_all"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    let payloads: Vec<Value> = posts.borrow().iter().filter(|(p, b)| p == "/api/tasks/55/progress" && b["who"] == "subagent").map(|(_, b)| serde_json::from_str(b["text"].as_str().unwrap()).unwrap()).collect();
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s1" && v["call_id"].as_str().is_some_and(|c| c.starts_with("sub-")) && v["target_task_ids"] == json!([55])), "payloads={payloads:?}");
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s2" && v["status"] == "working" && v.get("target_task_ids").is_none()), "payloads={payloads:?}");
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s2" && v["status"] == "done"), "payloads={payloads:?}");
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s3" && v["status"] == "done"), "payloads={payloads:?}");
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s1" && v["heartbeat"] == true && v["status"] == "working"), "payloads={payloads:?}");
    assert!(payloads.iter().any(|v| v["id"] == "uuid-s1" && v["status"] == "done" && v["summary"] == "Stopped"), "payloads={payloads:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
