use super::dispatch::{handle_with_seen, is_abs_path, touched_path};
use super::hook_state;
use super::pretool_util::write_payload_lines;
use hive_rules::run_check_cmd;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn antigravity_hooks_track_unified_tasks_emit_protojson_and_guard_stop() {
    let dir = std::env::temp_dir().join(format!("hive-agy-hook-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let seen = dir.join("seen.json");
    let (reqs, rules_n) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p.starts_with("/api/requests") { reqs.fetch_add(1, Ordering::SeqCst); }
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([{"id":42,"status":"working","title":"Fix color shift"}])); }
        if m == "GET" && p.starts_with("/api/rules?") { rules_n.fetch_add(1, Ordering::SeqCst); return Ok(json!([{"id":11,"text":"Answer first","scope":"","code":null}])); }
        Ok(json!({"messages":[],"tasks":[]}))
    };
    let ev = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"fix color shift","invocationNum":0});
    let first = handle_with_seen(&ev, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
    let sys = first["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(sys.contains("R11 Answer first") && sys.contains("[R<id>]") && sys.contains("#42") && sys.contains("add_tasks") && first.get("hookSpecificOutput").is_none());
    assert!(!dir.join(".hive").exists());
    let mut ev2 = ev.clone(); ev2["invocationNum"] = json!(1);
    assert!(handle_with_seen(&ev2, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
    assert_eq!((reqs.load(Ordering::SeqCst), rules_n.load(Ordering::SeqCst)), (0, 1));
    let ev_mid = json!({"hookEventName":"PreInvocation","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"lastUserInput":"also fix reinstall button","invocationNum":7});
    let mid = handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap();
    assert!(mid["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("#42"));
    assert!(handle_with_seen(&ev_mid, "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
    let stop = json!({"hookEventName":"Stop","conversationId":"conv-1","terminationReason":"NO_TOOL_CALL","continuationActive":false});
    let sout = handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap();
    assert_eq!(sout["decision"], "continue");
    assert!(sout["reason"].as_str().unwrap().contains("#42"));
    assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).unwrap()["reason"].as_str().unwrap().contains("SECOND STOP ATTEMPT"));
    assert!(handle_with_seen(&stop, "antigravity", "Stop", &hive, Some(&seen)).is_none());
    let mut stop2 = stop.clone(); stop2["continuationActive"] = json!(true);
    assert!(handle_with_seen(&stop2, "antigravity", "Stop", &hive, Some(&seen)).is_none());
    let exec_hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
        if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":99,"text":"Must pass","scope":"","check_cmd":"exit 1"}])); }
        Ok(json!({}))
    };
    hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "conv-1", false);
    let blocked = handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &exec_hive, Some(&seen)).unwrap();
    assert!(blocked["decision"] == "continue" && blocked["reason"].as_str().unwrap().contains("R99"));
    let big = "const x = 1;\n".repeat(360);
    let pre_out = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"write_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Content":big}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
    assert!(pre_out["decision"] == "deny" && pre_out["reason"].as_str().unwrap().contains("anti-bloat guard"));
    assert_eq!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("archive.ts").to_string_lossy(),"Edits":[{"Target":"a","Replacement":big}]}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["decision"], "deny");
    if std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
        std::fs::write(dir.join("base.ts"), "a\nb\nc\nd\ne\nf\n").unwrap();
        for a in [&["add", "base.ts"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]] { let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status(); }
        std::fs::write(dir.join("base.ts"), "a\n").unwrap(); std::fs::write(dir.join("archive.ts"), &big).unwrap();
        let rep = hive_rules::bloat_report(&dir.to_string_lossy()).expect("must flag untracked bloat despite deletions");
        assert!(rep.contains("archive.ts") && rep.contains("-5"));
        let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "archive.ts"]).status();
        let blocked_commit = handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"conv-1","cwd":&dir.to_string_lossy(),"tool_name":"Bash","tool_input":{"command":"git commit -m bloat"}}), "claude", "PreToolUse", &hive, None).unwrap();
        assert!(blocked_commit["decision"] == "block" && blocked_commit["reason"].as_str().unwrap().contains("staged source lines"));
        std::fs::write(dir.join("huge.ts"), "let a = 1;\n".repeat(1500)).unwrap();
        let tiny_add = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":dir.join("huge.ts").to_string_lossy(),"Edits":[{"Target":"let a = 1;","Replacement":"let a = 1;\nlet b = 2;\nlet c = 3;"}]}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
        assert!(tiny_add["decision"] == "deny" && tiny_add["reason"].as_str().unwrap().contains("1,500"));
        assert_eq!(touched_path(&json!({"toolCall":{"args":{"Path":r"C:\repo\huge.ts"}}}), r"C:\repo"), r"C:\repo\huge.ts");
        let locked_hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "GET" && p == "/api/locks" { json!([{"lock":"file base.ts","agent":99}]) } else { json!([]) });
        let lock_hit = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"conv-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":format!("{}/./base.ts", dir.to_string_lossy()),"Edits":[{"Target":"a","Replacement":"b"}]}}}), "antigravity", "PreToolUse", &locked_hive, Some(&seen)).unwrap();
        assert!(lock_hit["decision"] == "deny" && lock_hit["reason"].as_str().unwrap().contains("locked file"));
        let _ = std::process::Command::new("git").args(["-C", &dir.to_string_lossy(), "reset", "-q", "HEAD", "archive.ts"]).status();
        let _ = std::fs::remove_file(dir.join("archive.ts")); let _ = std::fs::remove_file(dir.join("huge.ts"));
    }
    let off_dir = std::env::temp_dir().join(format!("hive-agy-off-{}", std::process::id()));
    std::fs::remove_dir_all(&off_dir).ok(); std::fs::create_dir_all(&off_dir).unwrap();
    let offline = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { Err("offline".into()) };
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"lastUserInput":"finish offline task","invocationNum":0}), "antigravity", "PreInvocation", &offline, Some(&seen)).is_some());
    let off_stop = json!({"hookEventName":"Stop","conversationId":"conv-off","workspacePaths":[off_dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
    let ob = handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).unwrap();
    assert!(ob["decision"] == "continue" && ob["reason"].as_str().unwrap().contains("finish offline task") && handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).is_some() && handle_with_seen(&off_stop, "antigravity", "Stop", &offline, Some(&seen)).is_none());
    std::fs::remove_dir_all(&off_dir).ok(); std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rules_injection_is_token_budgeted_skips_check_cmd_and_reinjects_after_compaction() {
    let dir = std::env::temp_dir().join(format!("hive-hook-budget-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let seen = dir.join("seen.json");
    let hive = |m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
        if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":1,"text":"Answer first before running tools","scope":"","code":null},{"id":2,"text":"Never use fallback codecs for audio","scope":"","code":null,"when_json":"{\"keywords\":[\"audio\",\"codec\"]}"},{"id":3,"text":"Executable privacy gate","scope":"","code":null,"check_cmd":"node --test .github/privacy.test.mjs"},{"id":4,"text":"Only inside repo alpha","scope":"","code":null,"when_json":"{\"path_glob\":\"/other/**\"}"}])); }
        Ok(json!({"messages":[],"tasks":[]}))
    };
    let c1 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"hello audio"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
    assert!(c1.contains("R1 Answer first") && c1.contains("R2 Never use fallback") && !c1.contains("R3 Executable") && !c1.contains("R4 Only inside"));
    let c2 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"check audio codecs"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
    assert!(c2.contains("R2 Never use fallback") && !c2.contains("R1 Answer first") && handle_with_seen(&json!({"hook_event_name":"PreCompact","session_id":"s-b","cwd":"/repo"}), "", "", &hive, Some(&seen)).is_some());
    let c3 = handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":"status update"}), "", "", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
    assert!(c3.contains("R1 Answer first") && !c3.contains("R4 Only inside"));
    for pr in ["continue", "next step", "continue"] { assert!(handle_with_seen(&json!({"hook_event_name":"UserPromptSubmit","session_id":"s-b","cwd":"/repo","prompt":pr}), "", "", &hive, Some(&seen)).is_some()); }
    assert!(handle_with_seen(&json!({"hook_event_name":"BeforeAgent","session_id":"g-1","cwd":"/repo","prompt":"hello"}), "gemini", "UserPromptSubmit", &hive, Some(&seen)).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("add_tasks"));
    hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "g-1", false);
    assert!(is_abs_path("/other/foo.rs") && is_abs_path("C:\\repo\\a.rs") && !is_abs_path("src/lib.rs"));
    let shrink_f = std::env::temp_dir().join(format!("hive-shrink-{}.rs", std::process::id())); std::fs::write(&shrink_f, "a\nb\nc\nd\ne\n").unwrap();
    assert_eq!(write_payload_lines(&json!({"Content":"a\nb\n","Overwrite":true}), &shrink_f.to_string_lossy()), 0); std::fs::remove_file(&shrink_f).ok();
    let gtool = handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).unwrap();
    assert!(gtool["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("R4 Only inside") && handle_with_seen(&json!({"hook_event_name":"BeforeTool","session_id":"g-1","cwd":"/repo","tool_input":{"file_path":"/other/foo.rs"}}), "gemini", "PreToolUse", &hive, Some(&seen)).is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pretooluse_blocks_protected_files_and_destructive_shell_and_stop_runs_check_cmd() {
    let dir = std::env::temp_dir().join(format!("hive-guard-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, telem, pass_flag) = (dir.to_string_lossy().to_string(), std::cell::RefCell::new(Vec::<Value>::new()), std::cell::Cell::new(false));
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p == "/api/rules/telemetry" { telem.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"ok":true})); }
        if m == "GET" && p.starts_with("/api/tasks?") { return Ok(json!([])); }
        if m == "GET" && p.starts_with("/api/rules?") { return Ok(json!([{"id":88,"text":"Gate","scope":"","check_cmd": if pass_flag.get() { "true" } else { "false" }}])); }
        Ok(json!({}))
    };
    for (cli, expected, payload) in [
        ("antigravity", "deny", json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"TargetFile":dir.join("SPECS.md").to_string_lossy()}}})),
        ("claude", "block", json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Write","tool_input":{"file_path":dir.join("AGENTS.md").to_string_lossy(),"content":"x"}})),
    ] { assert_eq!(handle_with_seen(&payload, cli, "PreToolUse", &hive, None).unwrap()["decision"], expected); }
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"g1","workspacePaths":[&dir_s],"toolCall":{"name":"read_file","args":{"AbsolutePath":dir.join("SPECS.md").to_string_lossy()}}}), "antigravity", "PreToolUse", &hive, None).is_none());
    assert_eq!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"git push --force origin main"}}), "claude", "PreToolUse", &hive, None).unwrap()["decision"], "block");
    assert!(handle_with_seen(&json!({"hook_event_name":"PreToolUse","session_id":"g2","cwd":&dir_s,"tool_name":"Bash","tool_input":{"command":"cargo test -p hive"}}), "claude", "PreToolUse", &hive, None).is_none());
    let stop = json!({"hook_event_name":"Stop","session_id":"g2","cwd":&dir_s});
    let fail_out = handle_with_seen(&stop, "claude", "Stop", &hive, None).unwrap();
    assert_eq!((fail_out["decision"].as_str(), fail_out["reason"].as_str().unwrap().contains("R88")), (Some("block"), true));
    pass_flag.set(true); assert!(handle_with_seen(&stop, "claude", "Stop", &hive, None).is_none());
    let oks: Vec<Option<bool>> = telem.borrow().iter().map(|v| v["passed"].as_bool()).collect();
    assert_eq!((oks, &telem.borrow()[0]["rule_ids"]), (vec![Some(false), Some(true)], &json!([88])));
    std::fs::remove_dir_all(&dir).ok(); pass_flag.set(false);
    assert!(handle_with_seen(&stop, "claude", "Stop", &hive, None).is_none() && run_check_cmd("exit 1", &dir, 5).is_ok());
}
