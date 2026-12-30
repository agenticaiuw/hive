use super::context::is_heavy_tool_or_cmd;
use super::dispatch::{dispatch_hook, handle_with_override, handle_with_seen, hooks_disabled_env};
use super::{canonical_folder, hook_state, urlencode};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn system_restart_wake_and_transferred_primary_stop_never_falsely_block() {
    let dir = std::env::temp_dir().join(format!("hive-sys-tx-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen) = (dir.to_string_lossy().to_string(), dir.join("seen.json"));
    let (state, done_p) = (seen.with_file_name("hook-state.json"), "Ship the sidebar animation polish and verify tests");
    let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/tasks?") && p.contains("open=1") { json!([]) } else if p.starts_with("/api/tasks?") { json!([{"id":56,"status":"done","title":"Sidebar animation polish","quote":done_p}]) } else if p.starts_with("/api/rules?") { json!([]) } else { json!({"messages":[],"tasks":[]}) });
    let stop_ev = |cid: &str| json!({"hookEventName":"Stop","conversationId":cid,"workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false});
    for notice in ["[Notice] All your background tasks have been stopped due to server restart", "[Notice] All your subagents and background tasks have been stopped due to server restart", "<SYSTEM_MESSAGE>\n[Notice] All your background tasks have been stopped due to server restart\n</SYSTEM_MESSAGE>"] {
        assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"wake-1","workspacePaths":[&dir_s],"lastUserInput":notice,"invocationNum":12}), "antigravity", "PreInvocation", &hive, Some(&seen)).is_none());
        assert!(hook_state::pending_prompt(&state, "wake-1").is_none() && hook_state::session_state(&state, "wake-1").0.is_empty() && handle_with_seen(&stop_ev("wake-1"), "antigravity", "Stop", &hive, Some(&seen)).is_none());
    }
    let _ = std::fs::remove_file(&seen);
    let _ = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"wake-2","workspacePaths":[&dir_s],"lastUserInput":done_p,"invocationNum":58}), "antigravity", "PreInvocation", &hive, Some(&seen));
    assert!(hook_state::pending_prompt(&state, "wake-2").is_none() && handle_with_seen(&stop_ev("wake-2"), "antigravity", "Stop", &hive, Some(&seen)).is_none());
    hook_state::set_pending_prompt(&state, "wake-3", done_p);
    assert!(handle_with_seen(&stop_ev("wake-3"), "antigravity", "Stop", &hive, Some(&seen)).is_none() && hook_state::pending_prompt(&state, "wake-3").is_none());
    hook_state::set_pending_prompt(&state, "wake-4", done_p);
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"wake-4","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo test"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && hook_state::pending_prompt(&state, "wake-4").is_none());
    let calls = std::cell::RefCell::new(Vec::<String>::new());
    hook_state::record_prompt(&state, "demo-1", "Continue building demo app"); hook_state::set_pending_prompt(&state, "demo-1", "Continue building demo app");
    let tx_hive = |_m: &str, p: &str, _: Option<&Value>| { calls.borrow_mut().push(p.to_string()); Ok(if p.starts_with("/api/inbox?") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker","ownership_transferred":true}) } else if p.starts_with("/api/tasks?") { json!([{"id":901,"status":"working","title":"Hive worker active task"}]) } else { json!([]) }) };
    assert!(handle_with_override(&stop_ev("demo-1"), "antigravity", "Stop", &tx_hive, Some(&seen), None).is_none() && hook_state::pending_prompt(&state, "demo-1").is_none() && hook_state::session_state(&state, "demo-1").0.is_empty() && hook_state::is_ownership_transferred(&state, "demo-1"));
    assert!(calls.borrow().iter().any(|c| c.starts_with("/api/inbox?") && c.contains("peek=1") && c.contains("primary=1")) && !calls.borrow().iter().any(|c| c.starts_with("/api/tasks?") || c.contains("idle=1")));
    hook_state::set_pending_prompt(&state, "demo-2", "Old ask");
    let legacy_tx = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[],"tasks":[],"coordinator_conflict":true,"active_coordinator":"hive:worker"}) } else { json!([{"id":902,"status":"open","title":"Worker task"}]) });
    assert!(handle_with_override(&stop_ev("demo-2"), "antigravity", "Stop", &legacy_tx, Some(&seen), None).is_none() && hook_state::pending_prompt(&state, "demo-2").is_none() && hook_state::is_ownership_transferred(&state, "demo-2"));
    let jit_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/rules?") { json!([{"id":21,"text":"Use obsidian dark popover","scope":"","when_json":"{\"path_glob\":\"**/*.html\"}"},{"id":22,"text":"Never add dependency `lodash`","scope":""}]) } else { json!([]) });
    let agy_jit = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"web/index.html","Replacement":"<div>ok</div>"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).unwrap();
    assert!(agy_jit.get("decision").is_none() && agy_jit["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("R21 Use obsidian dark popover"));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"edit_file","args":{"Path":"web/index.html","Replacement":"<div>ok</div>"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).is_none());
    let agy_ban = handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"agy-jit-1","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"npm install lodash"}}}), "antigravity", "PreToolUse", &jit_hive, Some(&seen)).unwrap();
    assert!(agy_ban["decision"] == "deny" && agy_ban["reason"].as_str().unwrap().contains("R22"));
    let inb_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From owner about task #101: update?"}],"tasks":[]}) } else { json!([]) });
    let inb_pre = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"agy-inb-q","workspacePaths":[&dir_s],"lastUserInput":"","invocationNum":0}), "antigravity", "PreInvocation", &inb_hive, Some(&seen)).unwrap();
    assert!(inb_pre["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("update?") && hook_state::pending_prompt(&state, "agy-inb-q").as_deref() == Some("update?"));
    assert_eq!(handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"agy-inb-q","workspacePaths":[&dir_s],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &hive, Some(&seen)).unwrap()["decision"], "continue");
    let pure_hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/inbox?") { json!({"messages":[{"text":"From owner about task #101: Clarification selected: continue"}],"tasks":[]}) } else { json!([]) });
    let _ = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"agy-inb-pure","workspacePaths":[&dir_s],"lastUserInput":"","invocationNum":0}), "antigravity", "PreInvocation", &pure_hive, Some(&seen));
    assert!(hook_state::pending_prompt(&state, "agy-inb-pure").is_none());
    let ss = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"agy-ss-q","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(ss.contains("still log them via `add_tasks`"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn session_start_non_poisoning_subagent_folder_fallback_and_vitals_injection() {
    let dir = std::env::temp_dir().join(format!("hive-t2-hook-{}", std::process::id())); std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let (dir_s, seen, vit_hits) = (dir.to_string_lossy().to_string(), dir.join("seen.json"), AtomicUsize::new(0));
    let (alerts_val, rule_urls) = (std::cell::RefCell::new(json!({"alerts":["INFO: healthy","WARN: Mac disk 9.2 GB free"]})), std::cell::RefCell::new(Vec::<String>::new()));
    let hive = |_m: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        if p.starts_with("/api/context/brief?") { return Ok(json!({"brief_text":"Brief body","vitals_brief":"Vitals: VM 28G free | Mac 20G free"})); }
        if p.starts_with("/api/vitals") { vit_hits.fetch_add(1, Ordering::SeqCst); return Ok(alerts_val.borrow().clone()); }
        if p.starts_with("/api/rules?") {
            rule_urls.borrow_mut().push(p.to_string());
            return Ok(json!([{"id":1,"text":"Universal baseline rule","scope":""},{"id":2,"text":"Audio codec strict zero fallback rule for audio streams","scope":"","when_json":"{\"keywords\":[\"audio\",\"codec\"]}"},{"id":3,"text":"Telemetry retention cap alpha: ".to_string() + &"alpha ".repeat(42),"scope":"","when_json":"{\"keywords\":[\"budget\"]}"},{"id":4,"text":"Checkpoint compaction guard beta: ".to_string() + &"beta ".repeat(42),"scope":"","when_json":"{\"keywords\":[\"budget\"]}"},{"id":5,"text":"Scoped workspace rule for subagent","scope":format!("folder:{dir_s}")}]));
        }
        Ok(json!([]))
    };
    let ss = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"t2-s","workspacePaths":[&dir_s]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(ss.contains("R1 Universal baseline") && ss.contains("Vitals: VM 28G free") && !ss.contains("R2 Audio codec"));
    let p1 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Fix audio codec decoder","invocationNum":0}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(p1.contains("R2 Audio codec") && p1.contains("WARN: Mac disk 9.2 GB free") && !p1.contains("Vitals: VM 28G free"));
    let p2 = handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Check budget rules now","invocationNum":1}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(p2.contains("R3 Telemetry retention cap alpha") && p2.contains("R4 Checkpoint compaction guard beta") && !p2.contains("WARN: Mac disk 9.2 GB free"));
    hook_state::invalidate_cache(&seen.with_file_name("hook-state.json"), "vitals_brief");
    *alerts_val.borrow_mut() = json!({"alerts":["CRIT: VM disk 4.0 GB free"]});
    assert!(handle_with_seen(&json!({"hookEventName":"PreInvocation","conversationId":"t2-s","workspacePaths":[&dir_s],"lastUserInput":"Check updated alerts","invocationNum":2}), "antigravity", "PreInvocation", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
    hook_state::mark_task_recorded(&seen.with_file_name("hook-state.json"), "t2-s", false);
    let before_vit = vit_hits.load(Ordering::SeqCst);
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"cargo test -p hive"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"invoke_subagent","args":{"Prompt":"work"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("CRIT: VM disk 4.0 GB free"));
    assert!(handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"t2-s","workspacePaths":[&dir_s],"toolCall":{"name":"run_command","args":{"CommandLine":"ls -la"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none() && vit_hits.load(Ordering::SeqCst) == before_vit);
    assert!(is_heavy_tool_or_cmd("bash", "swift build") && is_heavy_tool_or_cmd("run_command", "python3 scripts/train.py") && is_heavy_tool_or_cmd("spawn_subagent", "") && !is_heavy_tool_or_cmd("bash", "cat Cargo.toml"));
    let sub = handle_with_seen(&json!({"hookEventName":"SessionStart","conversationId":"sub-empty","rootConversationId":"t2-s","workspacePaths":[]}), "antigravity", "SessionStart", &hive, Some(&seen)).unwrap()["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().to_string();
    assert!(sub.contains("R5 [folder:") && sub.contains("Scoped workspace rule") && rule_urls.borrow().last().is_some_and(|u| u.contains(&urlencode(&canonical_folder(&dir_s)))));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn disable_hooks_env_and_test_temp_workspace_short_circuit_without_server_calls() {
    struct ClearEnv(&'static str);
    impl Drop for ClearEnv { fn drop(&mut self) { std::env::remove_var(self.0); } }
    let calls = AtomicUsize::new(0);
    let hive = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { calls.fetch_add(1, Ordering::SeqCst); Ok(json!([])) };
    let ev_real = json!({"hookEventName":"SessionStart","conversationId":"iso-1","workspacePaths":["/Users/you/my-app"]});
    let ev_e2e = json!({"hookEventName":"SessionStart","conversationId":"iso-2","workspacePaths":["/private/var/folders/6j/abc/T/hive-e2e-acceptance-e2e-123/state/work/1"]});
    assert!(dispatch_hook(&ev_e2e, "antigravity", "SessionStart", &hive, None).is_none() && handle_with_seen(&ev_e2e, "antigravity", "SessionStart", &hive, None).is_none() && calls.load(Ordering::SeqCst) == 0);
    for var in ["HIVE_DISABLE_HOOKS", "HIVE_TEST_NO_HOOKS"] {
        std::env::set_var(var, "1"); let _g = ClearEnv(var);
        assert!(hooks_disabled_env() && dispatch_hook(&ev_real, "antigravity", "SessionStart", &hive, None).is_none() && calls.load(Ordering::SeqCst) == 0);
    }
    assert!(!hooks_disabled_env() && dispatch_hook(&ev_real, "antigravity", "SessionStart", &hive, None).is_some() && calls.load(Ordering::SeqCst) > 0);
}
