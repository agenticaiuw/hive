//! Unit tests for one-way-door classification, upload guards, and direct approval execution.
use super::super::Hive;
use crate::{args, ops};
use hive_protocol::str_val as s;
use serde_json::json;

#[test]
fn exec_direct_approval_bypasses_add_tasks_gate_and_restores_evidence() {
    let state = std::env::temp_dir().join(format!("hive-oneway-{}", std::process::id()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        state.clone(),
        None,
        crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
        "test".into(),
        "http://127.0.0.1:8790".into(),
    );
    let aid = hive.db.run(
        "insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','working',1,1)",
        &[],
    );
    let tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,status,agent_id,at,updated) values(0,'','T1','q','working',?,1,1)",
        args!(aid),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.with_evidence_mut(aid, |ev| ev.needs_add_task = Some("pending owner ask".into()));

    // Without the bypass, tool_dispatch rejects non-meta tools with `call add_tasks FIRST`.
    let blocked = hive.tool_dispatch("mac_shell", &json!({"command": "echo hi"}), aid, tid, false).unwrap_err();
    assert!(blocked.contains("add_tasks"), "expected add_tasks gate error, got: {blocked}");

    // Direct approval execution bypasses the pre-gate (fails only because no Mac node is registered)
    // and leaves the agent's pending `needs_add_task` intact for its next normal turn.
    hive.exec_direct_approval("apr-1", tid, aid, "mac_shell", &json!({"command": "echo hi"}), "Run echo", false, "");
    let logged = hive
        .db
        .get("select text from log where task_id=? and who='hive' order by id desc limit 1", args!(tid))
        .unwrap();
    let log_text = s(&logged["text"]);
    assert!(!log_text.contains("add_tasks"), "direct approval must not trip add_tasks gate: {log_text}");
    assert!(log_text.contains("Hive has no tool called mac_shell"), "expected dispatch past gate, got: {log_text}");
    assert_eq!(hive.current_evidence(aid).needs_add_task.as_deref(), Some("pending owner ask"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn browser_localhost_upload_guard_blocks_cross_origin_file_fetch_and_file_pickers() {
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        std::env::temp_dir(),
        None,
        crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
        "test".into(),
        String::new(),
    );
    hive.cache_ui_elements(
        "browser_read",
        &json!({"browser":"b1","tab":41}),
        "Portal\nhttps://portal.example.com/upload\n\nElements:\n[1] input \"Title\" (text)\n[2] input \"\" (file)\n[3] input \"Choose File\" (file)\n[4] button \"Continue\"\n",
    );
    hive.cache_ui_elements(
        "browser_read",
        &json!({"browser":"b1","tab":42}),
        "Local\nhttp://127.0.0.1:8790/app\n\nElements:\n[1] button \"Save\"\n",
    );
    for bad_js in [
        "fetch('http://localhost:8790/api/files/1')",
        "fetch('http://127.0.0.1:8000/img.png')",
        "const x = new XMLHttpRequest(); x.open('GET', 'http://[::1]:8790/a.bin'); x.send();",
        "fetch('file:///Users/you/photo.png')",
        "await window.showOpenFilePicker()",
        "document.querySelector('input[type=\"file\"]').click()",
        "const i = document.createElement('input'); i.type = 'file'; i.click();",
    ] {
        assert!(
            hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":41,"code":bad_js}))
                .is_some_and(|e| e.contains("Blocked `browser_js`")),
            "must block {bad_js}"
        );
    }
    assert!(hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":42,"code":"fetch('http://127.0.0.1:8790/api/state')"})).is_none());
    assert!(hive.check_browser_localhost_upload_guard("browser_js", &json!({"browser":"b1","tab":41,"code":"const f = document.querySelector('input[type=\"file\"]'); const dt = new DataTransfer(); dt.items.add(new File(['ok'], 'a.txt')); f.files = dt.files; f.dispatchEvent(new Event('change', {bubbles:true}));"})).is_none());
    assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":2})).is_some_and(|e| e.contains("input type=\"file\"")));
    assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":3})).is_some());
    assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":1})).is_none());
    assert!(hive.check_browser_localhost_upload_guard("browser_click", &json!({"browser":"b1","tab":41,"i":4})).is_none());
}

#[test]
fn production_deploy_shell_classifies_as_mandatory_publish_action() {
    for (tool, pfx, cmd) in [
        ("mac_shell", "Run on Mac:", "npx wrangler deploy"),
        ("vm_shell", "Run on VM:", "HOME=/root npx wrangler deploy"),
        ("windows_shell", "Run on Windows:", "npm run deploy"),
        ("mac_shell", "Run on Mac:", "git push origin staging && npx wrangler deploy"),
        ("mac_shell", "Run on Mac:", "npx wrangler pages deploy dist --project-name app"),
        ("mac_shell", "Run on Mac:", "npx wrangler d1 migrations apply app --remote"),
        ("mac_shell", "Run on Mac:", "vercel --prod"),
        ("mac_shell", "Run on Mac:", "cargo publish"),
    ] {
        let (act, msg) = Hive::classify_one_way_door(tool, &json!({"command": cmd}))
            .unwrap_or_else(|| panic!("must gate {tool}: {cmd}"));
        assert_eq!(act, "publish_action");
        assert!(msg.starts_with(pfx) && msg.contains("(requires explicit owner approval)."), "msg={msg}");
    }
    for safe in [
        "HOME=/root npx wrangler deploy --env staging",
        "npx wrangler deploy -e preview",
        "npx wrangler deploy --dry-run",
        "npm run deploy:staging",
        "npx wrangler pages deploy dist --branch preview",
        "npx wrangler deployments list",
        "npx wrangler d1 migrations apply app --local",
        "echo \"wrangler deploy\"",
        "vercel",
    ] {
        assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": safe})), None, "unexpected gate: {safe}");
    }
    let hive = Hive::new(
        crate::db::Db::open(":memory:"),
        std::env::temp_dir(),
        None,
        crate::hive::Engine::Codex { cmd: String::new(), env: vec![] },
        "test".into(),
        String::new(),
    );
    assert!(ops::ASK_FIRST.contains(&"publish_action") && ops::set_autonomy_mode(&hive, "autopilot").is_ok());
    assert!(
        !ops::is_always_allowed(&hive, "mac_shell", "publish_action")
            && !ops::is_always_allowed(&hive, "vm_shell", "publish_action")
            && ops::set_approval_policy(&hive, "mac_shell", "publish_action", true).is_err()
    );
}
