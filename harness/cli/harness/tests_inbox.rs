use super::context::SeenCache;
use super::dispatch::{handle_with_override, handle_with_seen};
use super::stop::sync_agy_reply_with;
use super::{detect_agy_model_effort, detect_agy_model_effort_in, dirty_file_count, hook_state, parse_agy_transcript_model, parse_latest_agy_reply};
use serde_json::{json, Value};

#[test]
fn agy_pretool_peeks_inbox_surfaces_owner_steer_and_stop_delivers_unread_or_skips_waiting_on() {
    let dir = std::env::temp_dir().join(format!("hive-agy-inbox-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
    let (inbox, calls) = (std::cell::RefCell::new(vec![json!({"id":1,"text":"Ambient Manager advisory: check perf"})]), std::cell::RefCell::new(Vec::<String>::new()));
    let state_resp = std::cell::RefCell::new(json!({"autonomy_mode":"standard","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":false}]}));
    let hive = |_m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        calls.borrow_mut().push(p.to_string());
        if p == "/api/state" { return Ok(state_resp.borrow().clone()); }
        if p.starts_with("/api/tasks?") { return Ok(json!([{"id":5,"status":"waiting_on","title":"Wait for dep"}])); }
        if p.starts_with("/api/inbox?") { return Ok(json!({"messages": if p.contains("peek=1") { inbox.borrow().clone() } else { std::mem::take(&mut *inbox.borrow_mut()) }, "tasks": []})); }
        Ok(json!([]))
    };
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-adv","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    assert!(inbox.borrow().len() == 1 && calls.borrow().iter().any(|p| p.contains("peek=1")) && !calls.borrow().iter().any(|p| p.starts_with("/api/inbox?") && !p.contains("peek=1")));
    let stop_ev = json!({"hookEventName":"Stop","conversationId":"agy-adv","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
    let wake = handle_with_seen(&stop_ev, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
    assert!(wake["decision"] == "continue" && wake["reason"].as_str().unwrap().contains("Ambient Manager advisory") && !calls.borrow().iter().any(|p| p.contains("idle=1")));
    assert!(handle_with_seen(&stop_ev, "antigravity", "Stop", &hive, Some(&seen)).is_none() && calls.borrow().iter().any(|p| p.contains("idle=1")));
    *inbox.borrow_mut() = vec![json!({"id":2,"text":"From owner about task #5: Switch approach now"})];
    calls.borrow_mut().clear();
    let denied = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-steer","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
    assert!(denied["decision"] == "deny" && denied["reason"].as_str().unwrap().contains("Switch approach now") && inbox.borrow().is_empty() && calls.borrow().iter().any(|p| p.contains("peek=1")) && calls.borrow().iter().any(|p| p.starts_with("/api/inbox?") && !p.contains("peek=1")));
    *inbox.borrow_mut() = vec![json!({"id":21,"text":"From worker #1 about task #5: Enable multi-subagents now"})];
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-a2a","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"b.rs"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Live Hive A2A message"));
    let old_msgs = std::cell::RefCell::new(vec![json!({"id":3,"text":"From owner about task #9: Stop deploy"})]);
    let old_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages": std::mem::take(&mut *old_msgs.borrow_mut()), "tasks": []}) } else { json!([]) });
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-legacy","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"c.rs"}}}), "antigravity", "PreToolUse", &old_hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("Stop deploy"));
    *inbox.borrow_mut() = vec![json!({"id":4,"text":"From owner about task #5: Hold on"})];
    assert_eq!(handle_with_seen(&json!({"hook_event_name":"Stop","session_id":"c-inbox","cwd":&dir_s}), "claude", "Stop", &hive, Some(&seen)).unwrap()["decision"], "block");
    let push_ev = json!({"hookEventName":"PreToolUse","conversationId":"gp-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git push origin main"}}});
    assert_eq!(handle_with_seen(&push_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
    *state_resp.borrow_mut() = json!({"autonomy_mode":"standard","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":true}]});
    assert!(handle_with_seen(&push_ev, "antigravity", "PreToolUse", &hive, Some(&seen)).is_none());
    *state_resp.borrow_mut() = json!({"autonomy_mode":"autopilot","approval_policies":[{"tool":"mac_shell","action":"git_push","allowed":true}]});
    assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"gp-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"git push --force-with-lease origin main"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
    let sample = "truncated\"}\n{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-medium\"}\n{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-xhigh\"}\n{\"type\":\"TOOL_CALL\",\"model\":\"ignored\"}\n";
    assert_eq!((parse_agy_transcript_model(sample), parse_agy_transcript_model(r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon-high"}"#), parse_agy_transcript_model(r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon"}"#)), (Some(("gemini-4-neon".into(), "xhigh".into())), Some(("gemini-4-neon".into(), "high".into())), Some(("gemini-4-neon".into(), String::new()))));
    assert!(parse_agy_transcript_model(r#"{"type":"USER_INPUT","model":"gemini-4-neon-xhigh"}"#).is_none() && detect_agy_model_effort("../evil").is_none() && detect_agy_model_effort("a/b").is_none() && detect_agy_model_effort("").is_none());
    let tpath = dir.join(".gemini/antigravity/brain/sess-64k/.system_generated/logs/transcript.jsonl"); std::fs::create_dir_all(tpath.parent().unwrap()).unwrap();
    std::fs::write(&tpath, format!("{}\n{{\"type\":\"PLANNER_RESPONSE\",\"model\":\"gemini-4-neon-xhigh\"}}\n", "x".repeat(70_000))).unwrap();
    assert_eq!(detect_agy_model_effort_in(&dir, "sess-64k"), Some(("gemini-4-neon".into(), "xhigh".into())));
    let repo = dir.join("ckpt-repo"); std::fs::create_dir_all(&repo).unwrap(); assert_eq!(dirty_file_count(&repo.to_string_lossy()), 0);
    if std::process::Command::new("git").args(["-C", &repo.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
        std::fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
        for a in [&["add", ".gitignore"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]] { let _ = std::process::Command::new("git").arg("-C").arg(&repo).args(a).status(); }
        for i in 0..8 { let f = repo.join(format!("f{i}.txt")); std::fs::write(&f, "x\n").unwrap(); hook_state::record_touched(&seen.with_file_name("hook-state.json"), "ckpt-1", &[(f.to_string_lossy().into(), 1)]); }
        let repo_s = repo.to_string_lossy().to_string();
        let ck_stop = json!({"hookEventName":"Stop","conversationId":"ckpt-1","workspacePaths":[&repo_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
        let nudge = handle_with_seen(&ck_stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
        assert!(nudge["decision"] == "continue" && nudge["reason"].as_str().unwrap().contains("8 session-touched files"));
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn commit_staged_autonomy_push_and_agy_reply_sync() {
    let dir = std::env::temp_dir().join(format!("hive-commit-auto-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(dir.join("src")).unwrap();
    let (dir_s, seen_p) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
    std::fs::write(dir.join("src/clean.rs"), "pub fn a() {}\n").unwrap(); std::fs::write(dir.join("src/dirty.rs"), "pub fn b() {}\n").unwrap();
    git(&["init", "-q"]); git(&["add", "."]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::write(dir.join("src/clean.rs"), "pub fn a() {}\npub fn a2() {}\n").unwrap(); std::fs::write(dir.join("src/dirty.rs"), "pub fn b() {}\n".repeat(400)).unwrap();
    git(&["add", "src/clean.rs"]);
    hook_state::record_touched(&seen_p.with_file_name("hook-state.json"), "c-slice", &[(dir.join("src/dirty.rs").to_string_lossy().into_owned(), 1)]);
    let (auto_resp, calls) = (std::cell::RefCell::new(Ok(json!({"autonomy_mode":"high","approval_policies":[]}))), std::cell::RefCell::new(Vec::<(String, Value)>::new()));
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        if p == "/api/autonomy" { return auto_resp.borrow().clone(); }
        if p == "/api/state" { return Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":true}]})); }
        if p == "/api/tasks?session=s-reply" { return Ok(json!([{"id":88,"status":"done"}])); }
        Ok(json!([]))
    };
    let run_cmd = |cmd: &str| handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"c-slice","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":cmd}}}), "antigravity", "PreToolUse", &hive, Some(&seen_p));
    assert!(run_cmd("git commit -m \"slice clean\"").is_none() && run_cmd("git commit -m \"mention -a\"").is_none());
    assert_eq!((run_cmd("git commit -a -m all").unwrap()["decision"].as_str(), run_cmd("git commit --all -m all").unwrap()["decision"].as_str()), (Some("deny"), Some("deny")));
    assert!(run_cmd("git push origin main").is_none() && calls.borrow().iter().any(|(c, _)| c == "GET /api/autonomy") && !calls.borrow().iter().any(|(c, _)| c == "GET /api/state"));
    *auto_resp.borrow_mut() = Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":true}]})); assert!(run_cmd("git push origin main").is_none());
    *auto_resp.borrow_mut() = Ok(json!({"autonomy_mode":"standard","approval_policies":[{"action":"git_push","allowed":false}]})); assert_eq!(run_cmd("git push origin main").unwrap()["decision"], "deny");
    *auto_resp.borrow_mut() = Err("404".into()); assert!(run_cmd("git push origin main").is_none() && calls.borrow().iter().any(|(c, _)| c == "GET /api/state"));
    let sample = "bad\"}\n{\"step_index\":10,\"type\":\"PLANNER_RESPONSE\",\"content\":\"First answer\"}\n{\"step_index\":11,\"type\":\"PLANNER_RESPONSE\",\"content\":\"   \"}\n{\"step_index\":12,\"type\":\"PLANNER_RESPONSE\"}\n{\"step_index\":13,\"type\":\"TOOL_CALL\",\"content\":\"ignored\"}\n";
    assert_eq!(parse_latest_agy_reply(sample), Some((10, "First answer".into())));
    let mut sc = SeenCache::load(Some(&seen_p));
    sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77}]), Some((10, "First answer".into())));
    sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77}]), Some((10, "First answer".into())));
    sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([]), Some((14, "Second answer".into())));
    sync_agy_reply_with("s-reply", &mut sc, &hive, &json!([{"id":77,"title":"Diagnose coverage plateau","outcome":"Root cause found"},{"id":78,"title":"Svelte 5 cutover"}]), Some((15, "Running approved Svelte 5 cutover now.".into())));
    let posts: Vec<(String, Value)> = calls.borrow().iter().filter(|(c, _)| c.starts_with("POST /api/tasks/")).cloned().collect();
    assert_eq!((posts.len(), posts[0].0.as_str(), posts[0].1["who"].as_str(), posts[0].1["text"].as_str(), posts[0].1.get("log_only"), posts[1].0.as_str(), posts[1].1["text"].as_str(), posts[1].1["log_only"].as_bool(), posts[2].0.as_str(), posts[2].1["log_only"].as_bool()), (3, "POST /api/tasks/77/progress", Some("agent"), Some("First answer"), None, "POST /api/tasks/88/progress", Some("Second answer"), Some(true), "POST /api/tasks/78/progress", Some(true)));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn split_commits_stay_blocked_mid_turn_while_clean_milestones_advance_base_head() {
    let root = std::env::temp_dir().join(format!("hive-clean-bh-{}", std::process::id())); std::fs::remove_dir_all(&root).ok();
    let dir = root.join("repo"); std::fs::create_dir_all(dir.join("src")).unwrap();
    let (dir_s, seen_p) = (dir.to_string_lossy().to_string(), root.join("seen.json"));
    let state_p = seen_p.with_file_name("hook-state.json");
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
    let head_of = || String::from_utf8_lossy(&std::process::Command::new("git").args(["-C", &dir_s, "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
    let commit = |msg: &str| git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", msg]);
    git(&["init", "-q"]);
    for i in 0..3 { std::fs::write(dir.join(format!("src/init{i}.rs")), format!("pub fn i{i}() {{}}\n")).unwrap(); git(&["add", "."]); commit(&format!("init{i}")); }
    let sha0 = head_of();
    let hive = |_m: &str, _p: &str, _b: Option<&Value>| Ok(json!([]));
    let send = |e: &Value, ev: &str| handle_with_seen(e, "antigravity", ev, &hive, Some(&seen_p));
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Build feature slice one","invocationNum":0}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0);
    hook_state::mark_task_recorded(&state_p, "bh-1", false);
    let (part1, f_a) = ("pub fn p1() {}\n".repeat(180), dir.join("src/a.rs").to_string_lossy().into_owned());
    assert!(send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part1}}}), "PreToolUse").is_none());
    std::fs::write(dir.join("src/a.rs"), &part1).unwrap(); git(&["add", "src/a.rs"]); commit("part 1");
    let sha1 = head_of(); assert_ne!(sha0, sha1);
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Build feature slice one","invocationNum":1}), "PreInvocation").is_none() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
    let part2 = format!("{part1}{}", "pub fn p2() {}\n".repeat(150));
    let blocked = send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part2}}}), "PreToolUse").unwrap();
    assert!(blocked["decision"] == "deny" && blocked["reason"].as_str().unwrap().contains("cumulative session delta"));
    std::fs::write(dir.join("src/a.rs"), format!("{part1}pub fn dirty() {{}}\n")).unwrap();
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Next prompt on dirty tree","invocationNum":2}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha0 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
    git(&["checkout", "--", "src/a.rs"]);
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"bh-1","workspacePaths":[&dir_s],"lastUserInput":"Next day prompt on clean tree","invocationNum":3}), "PreInvocation").is_some() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha1 && hook_state::touched_files(&state_p, "bh-1").is_empty());
    hook_state::mark_task_recorded(&state_p, "bh-1", false);
    assert!(send(&json!({"hookEventName":"PreToolUse","conversationId":"bh-1","workspacePaths":[&dir_s],"toolCall":{"name":"write_file","args":{"Path":&f_a,"Content":&part2}}}), "PreToolUse").is_none());
    std::fs::write(dir.join("src/a.rs"), &part2).unwrap(); git(&["add", "src/a.rs"]); commit("part 2");
    let sha2 = head_of(); assert!(sha1 != sha2 && !hook_state::touched_files(&state_p, "bh-1").is_empty());
    assert!(send(&json!({"hookEventName":"Stop","conversationId":"bh-1","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "Stop").is_none() && hook_state::session_base_head(&state_p, &dir_s, "bh-1") == sha2 && hook_state::touched_files(&state_p, "bh-1").is_empty());
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn hive_session_override_binds_cli_wake_hooks_without_duplicating_prompt_or_hijacking_subagents() {
    let dir = std::env::temp_dir().join(format!("hive-ov-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen_p, calls) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), std::cell::RefCell::new(Vec::<String>::new()));
    let hive = |_m: &str, p: &str, _b: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { json!({"messages":[{"text":"Check embed link"}],"tasks":[{"id":77,"status":"needs","title":"Pick layout"}]}) } else { json!([]) }) };
    let out = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"[Hive Seamless Continuation]\nCheck embed link","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap();
    let txt = out["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(calls.borrow().iter().any(|c| c.contains("session=desk-parent-1") && c.contains("runtime=cli-child-9&primary=0")) && !txt.contains("Message: Check embed link") && !calls.borrow().iter().any(|c| c.contains("/api/tasks/77/progress")), "calls={calls:?} txt={txt}");
    let before = calls.borrow().len();
    let _ = handle_with_override(&json!({"hookEventName":"SessionStart","conversationId":"sub-2","rootConversationId":"cli-child-9","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
    assert!(!calls.borrow()[before..].iter().any(|c| c.contains("desk-parent-1")));
    let empty_hive = |_m: &str, p: &str, _b: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(json!([])) };
    let desk_ev = json!({"hookEventName":"PreInvocation","conversationId":"desk-parent-1","workspacePaths":[&dir_s],"lastUserInput":"Ship the bridge fix cleanly","invocationNum":1});
    assert!(handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None).is_some() && calls.borrow().iter().any(|c| c.contains("runtime=desk-parent-1&primary=1")));
    hook_state::mark_task_recorded(&seen_p.with_file_name("hook-state.json"), "desk-parent-1", false);
    let _ = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"Follow-up via CLI wake","invocationNum":1}), "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
    assert!(handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None).is_none() && hook_state::pending_prompt(&seen_p.with_file_name("hook-state.json"), "desk-parent-1").is_none());
    let _ = std::fs::remove_file(&seen_p); let _ = handle_with_override(&desk_ev, "antigravity", "PreInvocation", &empty_hive, Some(&seen_p), None);
    assert!(hook_state::pending_prompt(&seen_p.with_file_name("hook-state.json"), "desk-parent-1").is_none());
    let (c_calls, pre_cli) = (std::cell::RefCell::new(Vec::<String>::new()), json!({"hookEventName":"PreToolUse","conversationId":"cli-child-9","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"a.rs","Target":"x","Replacement":"y"}}}));
    let c_hive = |_m: &str, p: &str, _b: Option<&Value>| { c_calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { if p.contains("primary=0") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"desk-parent-1"}) } else { json!({"messages":[],"tasks":[]}) } } else if p.starts_with("/api/tasks?") { json!([{"id":1,"status":"open","title":"T1"},{"id":2,"status":"open","title":"T2"},{"id":3,"status":"open","title":"T3"}]) } else { json!([]) }) };
    let (d1, d2) = (handle_with_override(&pre_cli, "antigravity", "PreToolUse", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap(), handle_with_override(&pre_cli, "antigravity", "PreToolUse", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap());
    let pi = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cli-child-9","workspacePaths":[&dir_s],"lastUserInput":"Keep editing","invocationNum":2}), "antigravity", "PreInvocation", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1")).unwrap();
    let stop_cli = handle_with_override(&json!({"hookEventName":"Stop","conversationId":"cli-child-9","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &c_hive, Some(&seen_p), Some("antigravity:desk-parent-1"));
    let sp = seen_p.with_file_name("hook-state.json"); hook_state::set_pending_prompt(&sp, "desk-parent-1", "Untracked ask"); let wi_ok = handle_with_override(&json!({"hookEventName":"PreToolUse","conversationId":"desk-parent-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"exec /Applications/Hive.app/Contents/MacOS/hive wait-inbox desk-parent-1 --timeout 1200"}}}), "antigravity", "PreToolUse", &c_hive, Some(&seen_p), None);
    assert!(d1["decision"] == "deny" && d2["decision"] == "deny" && d1["reason"].as_str().unwrap().contains("desk-parent-1") && d1["reason"].as_str().unwrap().contains("stand down") && !c_calls.borrow().iter().take(2).any(|c| c.starts_with("/api/inbox") && !c.contains("peek=1")) && pi["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("Single-coordinator lease") && stop_cli.is_none() && hook_state::pending_prompt(&sp, "cli-child-9").is_none() && wi_ok.is_none());
    let cont_calls = std::cell::RefCell::new(Vec::<String>::new());
    let cont_hive = |_m: &str, p: &str, _b: Option<&Value>| { cont_calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox") { json!({"messages":[],"tasks":[]}) } else { json!([]) }) };
    let _ = handle_with_override(&json!({"hookEventName":"PreInvocation","conversationId":"cont-desk-4","workspacePaths":[&dir_s],"lastUserInput":"[Hive Seamless Continuation] Continuing Hive session \"desk-parent-1\".","invocationNum":0}), "antigravity", "PreInvocation", &cont_hive, Some(&seen_p), None);
    assert!(cont_calls.borrow().iter().any(|c| c.contains("session=desk-parent-1") && c.contains("runtime=cont-desk-4&primary=1&kind=desktop&continuation=1")) && hook_state::session_alias(&sp, "cont-desk-4").as_deref() == Some("desk-parent-1"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn preinvocation_never_replays_stale_or_punctuation_prompt_after_seen_eviction_or_compaction() {
    let dir = std::env::temp_dir().join(format!("hive-stale-replay-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen_p) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
    let state_p = seen_p.with_file_name("hook-state.json");
    let posts = std::cell::RefCell::new(Vec::<(String, Value)>::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p.starts_with("/api/tasks/") { posts.borrow_mut().push((p.to_string(), b.cloned().unwrap_or(Value::Null))); }
        if p.starts_with("/api/tasks?") { return Ok(json!([{"id":77,"status":"needs","title":"Pick deep-link tier"}])); }
        if p.starts_with("/api/inbox") { return Ok(json!({"messages":[],"tasks":[]})); }
        Ok(json!([]))
    };
    let send = |e: &Value, ev: &str| handle_with_seen(e, "antigravity", ev, &hive, Some(&seen_p));

    // 1. Initial punctuation-only prompt ("???") fires once and gets cleared via add_tasks / mark_task_recorded.
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-1","workspacePaths":[&dir_s],"lastUserInput":"???","invocationNum":0}), "PreInvocation").is_some());
    assert_eq!(posts.borrow().len(), 1);
    hook_state::mark_task_recorded(&state_p, "rep-1", false);
    // Punctuation-only prompt must now have a non-empty fingerprint in cleared_prompts so set_pending_prompt ignores repeats.
    hook_state::set_pending_prompt(&state_p, "rep-1", "???");
    assert!(hook_state::pending_prompt(&state_p, "rep-1").is_none());

    // 2. Overflow SeenCache beyond 256 entries, run PreCompact + <CONTEXT_SUMMARY>, and delete seen.json.
    {
        let mut sc = SeenCache::load(Some(&seen_p));
        for i in 0..300 { let _ = sc.mark_once(&format!("toolrule:rep-1:{i}")); }
    }
    let _ = send(&json!({"hookEventName":"PreCompact","conversationId":"rep-1","workspacePaths":[&dir_s]}), "PreCompact");
    let _ = send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-1","workspacePaths":[&dir_s],"lastUserInput":"<CONTEXT_SUMMARY>summary</CONTEXT_SUMMARY>","invocationNum":11}), "PreInvocation");
    let _ = std::fs::remove_file(&seen_p);
    posts.borrow_mut().clear();

    // 3. Replaying the stale "???" prompt (both continuationActive=false and true) must NEVER resume #77 or arm pending_prompt.
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-1","workspacePaths":[&dir_s],"lastUserInput":"???","invocationNum":12,"continuationActive":false}), "PreInvocation").is_none());
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-1","workspacePaths":[&dir_s],"lastUserInput":"???","invocationNum":13,"continuationActive":true}), "PreInvocation").is_none());
    assert!(posts.borrow().is_empty(), "stale replay must never resume waiting tasks: {:?}", posts.borrow());
    assert!(hook_state::pending_prompt(&state_p, "rep-1").is_none());

    // 4. Cold-state continuationActive=true on PreInvocation must never treat lastUserInput as a fresh owner message.
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-cold","workspacePaths":[&dir_s],"lastUserInput":"Old turn ask","invocationNum":4,"continuationActive":true}), "PreInvocation").is_none());
    assert!(posts.borrow().is_empty() && hook_state::pending_prompt(&state_p, "rep-cold").is_none());

    // 5. Mid-session upgrade compatibility: legacy hook-state.json without last_owner_prompt_hash still suppresses replay via prompts tail when inv > 0.
    hook_state::record_prompt(&state_p, "rep-legacy", "???");
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-legacy","workspacePaths":[&dir_s],"lastUserInput":"???","invocationNum":5}), "PreInvocation").is_none());
    assert!(posts.borrow().is_empty());

    // 6. A genuinely new owner prompt after compaction still processes normally and resumes waiting tasks.
    assert!(send(&json!({"hookEventName":"PreInvocation","conversationId":"rep-1","workspacePaths":[&dir_s],"lastUserInput":"Implement Tier 1 deep-links","invocationNum":14,"continuationActive":false}), "PreInvocation").is_some());
    assert_eq!(posts.borrow().len(), 1);
    assert_eq!(posts.borrow()[0].1["resume"], json!(true));
    assert!(hook_state::pending_prompt(&state_p, "rep-1").is_some());

    // 7. SeenCache LRU refresh retains actively matched keys past eviction pressure.
    let lru_p = dir.join("lru-seen.json");
    {
        let mut sc = SeenCache::load(Some(&lru_p));
        assert!(!sc.key_repeated("hot:", "v1"));
        for i in 0..200 { let _ = sc.mark_once(&format!("cold:{i}")); }
        assert!(sc.key_repeated("hot:", "v1")); // refreshes to tail
        for i in 200..320 { let _ = sc.mark_once(&format!("cold:{i}")); }
        assert!(sc.has("hot:v1"), "hot key refreshed via LRU must survive eviction");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn inbox_dirty_checks_override_session_and_retries_after_transient_error() {
    let dir = std::env::temp_dir().join(format!("hive-inbox-retry-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen_p, dirty_p) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), dir.join("inbox-dirty.json"));
    // 1. Only the canonical override session (not raw prompt_sid) is marked dirty.
    std::fs::write(&dirty_p, json!({"canon-s": 1000}).to_string()).unwrap();
    let (fail_next, calls) = (std::cell::Cell::new(true), std::cell::Cell::new(0usize));
    let hive = |_m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if p.starts_with("/api/inbox?") {
            calls.set(calls.get() + 1);
            if fail_next.get() { return Err("timeout".into()); }
            return Ok(json!({"messages":[{"id":7,"text":"From owner about task #1: urgent check"}],"tasks":[]}));
        }
        Ok(json!([]))
    };
    let ev = json!({"hookEventName":"PreToolUse","conversationId":"cont-rt","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"Path":"a.rs"}}});
    // First attempt sees canon-s dirty immediately, fails transiently, and defers WITHOUT swallowing ibd:canon-s=1000.
    assert!(handle_with_override(&ev, "antigravity", "PreToolUse", &hive, Some(&seen_p), Some("canon-s")).is_none());
    assert_eq!(calls.get(), 1);
    let saved: Vec<String> = serde_json::from_slice(&std::fs::read(&seen_p).unwrap()).unwrap();
    assert!(!saved.iter().any(|k| k == "ibd:canon-s=1000"), "transient error must not ack dirty marker: {saved:?}");
    assert!(saved.iter().any(|k| k.starts_with("ibf:cont-rt=") && k.ends_with(":1000")), "expected per-bucket backoff key: {saved:?}");
    // Same TTL bucket + same dirty_ts avoids a hang storm.
    assert!(handle_with_override(&ev, "antigravity", "PreToolUse", &hive, Some(&seen_p), Some("canon-s")).is_none());
    assert_eq!(calls.get(), 1);
    // A newer dirty timestamp bypasses backoff immediately and delivers cleanly on recovery.
    fail_next.set(false);
    std::fs::write(&dirty_p, json!({"canon-s": 2000}).to_string()).unwrap();
    let denied = handle_with_override(&ev, "antigravity", "PreToolUse", &hive, Some(&seen_p), Some("canon-s")).unwrap();
    assert!(denied["decision"] == "deny" && denied["reason"].as_str().unwrap().contains("urgent check"));
    let saved2: Vec<String> = serde_json::from_slice(&std::fs::read(&seen_p).unwrap()).unwrap();
    assert!(saved2.iter().any(|k| k == "ibd:canon-s=2000") && !saved2.iter().any(|k| k.starts_with("ibf:cont-rt=")), "ack must commit ibd: and clear backoff: {saved2:?}");
    // Also confirm clearing backoff via TTL advance retries the original dirty_ts=1000 (not swallowed).
    let (mut list, mut dirty) = (vec!["ibf:cont-rt=1:1000".to_string()], false);
    std::fs::write(&dirty_p, json!({"canon-s": 1000}).to_string()).unwrap();
    let (due, hits) = hook_state::inbox_poll_check_ttl(&mut list, &mut dirty, true, &dirty_p, &["cont-rt", "canon-s"], 2);
    assert!(due && hits == vec![("ibd:canon-s=".to_string(), 1000)]);
    hook_state::inbox_poll_ack(&mut list, &mut dirty, true, "cont-rt", &hits, 2);
    assert!(list.iter().any(|k| k == "ibd:canon-s=1000") && !list.iter().any(|k| k.starts_with("ibf:")));
    assert!(!hook_state::inbox_poll_check_ttl(&mut list, &mut dirty, true, &dirty_p, &["cont-rt", "canon-s"], 2).0);
    std::fs::remove_dir_all(&dir).ok();
}
