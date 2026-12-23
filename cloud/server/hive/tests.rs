use super::{
    chat_selection_with_models, display_models, gates::gate_completion, parse_agy_models,
    planner, runner, Engine, Hive, TurnEvidence,
};
use crate::{args, db::{now, Db}, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

fn mk(repo: Option<PathBuf>) -> Arc<Hive> {
    Hive::new(
        Db::open(":memory:"),
        std::env::temp_dir(),
        repo,
        Engine::Codex { cmd: String::new(), env: vec![] },
        String::new(),
        String::new(),
    )
}

#[test]
fn chat_model_and_effort_selection_validates_provider_and_defaults() {
    let agy = Engine::Antigravity { cmd: String::new(), env: vec![] };
    let parsed_agy = parse_agy_models(
        "gemini-4-neon-medium\tGemini 4 Neon (Medium)\ngemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\ngemini-pro-orchestrator-neon\tOrchestrator (Neon)\nclaude-opus-5-5-high\tClaude Opus 5.5 (High)\n",
    );
    assert_eq!(
        display_models("antigravity", &parsed_agy),
        vec!["gemini-4-neon", "gemini-4-hydrogen", "gemini-pro-orchestrator-neon", "claude-opus-5-5"]
    );
    assert_eq!(
        chat_selection_with_models(&agy, &json!({"model":"gemini-pro-orchestrator-neon","effort":"high"}), &parsed_agy).unwrap(),
        ("gemini-pro-orchestrator-neon".into(), "high".into())
    );
    assert_eq!(
        chat_selection_with_models(&agy, &json!({"model":"claude-opus-5-5","effort":"xhigh"}), &parsed_agy).unwrap(),
        ("claude-opus-5-5-high".into(), "xhigh".into())
    );
    // Future/unlisted models pass through cleanly instead of being blocked by a static allowlist.
    let codex = Engine::Codex { cmd: String::new(), env: vec![] };
    let claude = Engine::Claude { cmd: String::new(), env: vec![] };
    assert_eq!(chat_selection_with_models(&claude, &json!({"model":"claude-future-9","effort":"high"}), &[]).unwrap(), ("claude-future-9".into(), "high".into()));
    assert_eq!(chat_selection_with_models(&codex, &json!({"model":"gpt-future-9","effort":"xhigh"}), &[]).unwrap(), ("gpt-future-9".into(), "xhigh".into()));
    assert_eq!(chat_selection_with_models(&agy, &json!({"model":"gemini-future-9","effort":"high"}), &parsed_agy).unwrap(), ("gemini-future-9".into(), "high".into()));
    assert_eq!(super::normalize_effort(&codex, "default", "medium"), "medium");
    assert_eq!(super::normalize_effort(&codex, "ultra", "medium"), "ultra");
    assert_eq!(super::normalize_effort(&claude, "ultra", "medium"), "max");
    assert_eq!(super::normalize_effort(&agy, "ultra", "medium"), "max");
    assert_eq!((Hive::backoff_retry_secs(1), Hive::backoff_retry_secs(2), Hive::backoff_retry_secs(3)), (300, 900, 1800));

    let hive = mk(None);
    std::fs::create_dir_all(hive.state.join("codex")).unwrap();
    std::fs::write(
        hive.state.join("codex/models_cache.json"),
        r#"{"models":[{"slug":"gpt-6.2-sol","visibility":"list"},{"slug":"gpt-reserve","visibility":"hide"}]}"#,
    )
    .unwrap();
    let codex_models = hive.provider_models("codex");
    assert_eq!(codex_models[0], "gpt-6.2-sol");
    assert!(!codex_models.iter().any(|m| m == "gpt-reserve"));
    assert!(codex_models.iter().any(|m| m == "gpt-6.1-sol"));
}

#[test]
fn orchestrator_messages_keep_their_author_in_logs_inbox_and_resumed_context() {
    let hive = mk(None);
    hive.db.run("insert into requests(id,text) values(1,'Please inspect')", &[]);
    hive.db.run("insert into agents(id,kind,task_id) values(1,'claude',1)", &[]);
    hive.db.run("insert into tasks(id,request_id,agent_id,title) values(1,1,1,'Inspect')", &[]);
    hive.apply_plan(1, &json!({}), &json!({"messages":[{"task":1,"text":"Pause while connectivity is repaired"}]}));
    let row = hive.db.get("select who,text from log where task_id=1", &[]).unwrap();
    assert_eq!(row["who"], "orchestrator");
    let inbox = hive.db.get("select text from messages where to_task=1", &[]).unwrap();
    assert!(s(&inbox["text"]).starts_with("From orchestrator"));
    let task = hive.db.get("select * from tasks where id=1", &[]).unwrap();
    assert!(hive.instructions(&task).contains("Orchestrator follow-up: Pause"));
    assert!(!hive.instructions(&task).contains("Owner follow-up: Pause"));
    hive.message_task(1, 0, "My direct reply", "owner").unwrap();
    assert!(hive.instructions(&task).contains("Owner follow-up: My direct reply"));
}

#[test]
fn messaging_pending_or_unassigned_task_saves_followup_and_reopens_needs() {
    let hive = mk(None);
    hive.db.run("insert into requests(id,text) values(1,'Restore Safari extension')", &[]);
    hive.db.run("insert into tasks(id,request_id,title,status) values(1,1,'Prereq','working')", &[]);
    hive.db.run(
        "insert into tasks(id,request_id,title,status,depends_on) values(2,1,'Pending task','open',1)",
        &[],
    );
    hive.message_task(2, 0, "continue", "owner").unwrap();
    let row = hive.db.get("select who,text from log where task_id=2", &[]).unwrap();
    assert_eq!(row["who"], "owner");
    assert_eq!(row["text"], "continue");
    let t2 = hive.db.get("select * from tasks where id=2", &[]).unwrap();
    assert_eq!(t2["status"], "open");
    assert!(hive.instructions(&t2).contains("Owner follow-up: continue"));

    // If prerequisite was dropped and the unassigned task moved to needs, messaging clears depends_on and reopens it.
    hive.db.run("update tasks set status='dropped' where id=1", &[]);
    hive.db.run(
        "update tasks set status='needs', why='Prerequisite task #1 was dropped.', need='Drop or proceed.' where id=2",
        &[],
    );
    hive.message_task(2, 0, "go ahead anyway", "owner").unwrap();
    let t2 = hive.db.get("select status,depends_on,why,need from tasks where id=2", &[]).unwrap();
    assert_eq!(t2["status"], "open");
    assert_eq!(t2["depends_on"], 0);
    assert!(t2["why"].is_null());
    assert!(t2["need"].is_null());

    // Messaging an assigned worker clears `rechecked` alongside `nudges`.
    hive.db.run("insert into agents(id,task_id,status) values(20,20,'needs')", &[]);
    hive.db.run("insert into tasks(id,agent_id,status) values(20,20,'needs')", &[]);
    hive.rechecked.lock().unwrap().insert(20);
    hive.message_task(20, 0, "try again", "owner").unwrap();
    assert!(!hive.rechecked.lock().unwrap().contains(&20));
}

#[test]
fn history_matches_request_and_owner_followups_with_indexed_lookups() {
    let hive = mk(None);
    for (id, text, project) in [
        (1, "needle in request", "alpha"),
        (2, "direct followup", "alpha"),
        (3, "task followup", "alpha"),
        (4, "worker only", "alpha"),
        (5, "needle elsewhere", "beta"),
    ] {
        hive.db.run("insert into requests(id,text) values(?,?)", args!(id, text));
        hive.db.run("insert into tasks(id,request_id,project) values(?,?,?)", args!(id, id, project));
    }
    for (request, task, who) in [(2, 2, "owner"), (99, 3, "owner"), (4, 4, "worker")] {
        hive.db.run(
            "insert into log(request_id,task_id,who,text) values(?,?,?,'Needle followup')",
            args!(request, task, who),
        );
    }
    let rows = hive.history("NEEDLE", "alpha", i64::MAX, 10);
    assert_eq!(rows.iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![3, 2, 1]);
    assert_eq!(rows[0]["followups"][0]["task_id"], 3);
    assert_eq!(rows[1]["followups"].as_array().unwrap().len(), 1);
    assert_eq!(hive.history("needle", "alpha", 3, 1)[0]["id"], 2);
    assert!(hive.history("absent", "", i64::MAX, 10).is_empty());
    for sql in [
        "explain query plan select 1 from log where request_id=2 and who='owner'",
        "explain query plan select 1 from tasks t join log l on l.task_id=t.id where t.request_id=3 and l.who='owner'",
        "explain query plan select id,task_id,at,text from log where request_id=3 and who='owner' union select l.id,l.task_id,l.at,l.text from tasks t join log l on l.task_id=t.id where t.request_id=3 and l.who='owner' order by id desc limit 20",
    ] {
        let plan = hive.db.all(sql, &[]);
        assert!(plan.iter().all(|r| !s(&r["detail"]).starts_with("SCAN")), "{plan:?}");
    }
}

#[test]
fn device_lock_waits_for_release_and_hands_mac_back() {
    let hive = mk(None);
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-t','mac','Mac','[]',?)", args!(now()));
    hive.locks.lock().unwrap().insert("mac-t input".into(), (1, now() - 1000));
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| hive.take_lock("mac-t input", 2));
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(hive.locks()[0]["agent"], 1);
        hive.release_all(1);
        let call = hive
            .wait_until(5000, || {
                hive.db.get("select id from calls where tool='mac_hand_back' and node='mac-t' and agent_id=1", &[])
            })
            .unwrap();
        hive.db.run("update calls set status='done', result='{}' where id=?", args!(call["id"].clone()));
        hive.bump();
        waiter.join().unwrap().unwrap();
    });
    assert_eq!(hive.locks()[0]["agent"], 2);
}

#[test]
fn browser_selection_never_falls_back_to_another_device() {
    let hive = mk(None);
    let decl = json!([{"name":"browser_tabs","inputSchema":{"type":"object","properties":{}},"timeout":0}]);
    for (id, name) in [("mac-browser", "Safari"), ("phone-browser", "Safari on iPhone")] {
        hive.db.run(
            "insert into nodes(id,kind,name,tools,seen) values(?,'browser',?,?,?)",
            args!(id, name, decl.to_string(), now()),
        );
    }
    assert!(hive.tool_inner("browser_tabs", &json!({}), 1, 0).unwrap_err().contains("Choose"));
    assert!(hive.tool_inner("browser_tabs", &json!({"browser":"missing"}), 1, 0).is_err());
    assert_eq!(hive.db.get("select count(*) as n from calls", &[]).unwrap()["n"], 0);
    hive.tool_inner("browser_tabs", &json!({"browser":"phone-browser"}), 1, 0).unwrap_err();
    assert_eq!(hive.db.get("select node from calls", &[]).unwrap()["node"], "phone-browser");
}

#[test]
fn scoped_rules_projects_and_role_boundaries_are_enforced() {
    let hive = mk(None);
    ops::add_rule(&hive, "Global tone rule", "be concise", "").unwrap();
    ops::add_rule(&hive, "Alpha-only rule", "use bun in alpha", "project:alpha").unwrap();
    ops::add_rule(&hive, "Mac-only rule", "ask before closing tabs", "node:mac").unwrap();
    let p_in = hive.planner_input(&json!({"id": 1, "node": "dashboard", "text": "hello", "context": "{}"}));
    assert!(
        p_in.contains("Global tone rule") && !p_in.contains("Alpha-only rule") && p_in.contains("+2 scoped rules")
    );
    let instr = hive.instructions(&json!({"id": 1, "request_id": 0, "project": "alpha", "title": "Build", "quote": "build", "nodes": "[\"vm\"]"}));
    assert!(
        instr.contains("Global tone rule") && instr.contains("Alpha-only rule") && !instr.contains("Mac-only rule")
    );
    assert!(hive
        .tool_inner("mac_screenshot", &json!({}), 0, 0)
        .unwrap_err()
        .contains("Orchestrator agent cannot invoke"));
    let tid = hive.add_task(0, &json!({"title":"VM only", "project":"alpha", "nodes":["vm"]}));
    assert!(hive
        .tool_inner("inspect", &json!({"kind":"rules"}), 1, tid)
        .unwrap_err()
        .contains("Only the orchestrator"));
    assert!(hive
        .tool_inner("browser_devices", &json!({}), 1, tid)
        .unwrap_err()
        .contains("not granted node 'browser'"));
}

#[test]
fn completion_gate_enforces_verify_commands_outcome_and_circuit_breaker() {
    let empty = json!({ "done": true, "outcome": "  ", "why": "", "need": "" });
    assert_eq!(gate_completion(&empty, &TurnEvidence::default()).unwrap().0, "done:true empty outcome");
    let done = json!({ "done": true, "outcome": "fixed", "why": "", "need": "" });
    assert!(gate_completion(&done, &TurnEvidence::default()).is_none());

    // Non-verify commands/tools (ls, cat, report_progress, memory) never clear edited or last_failed.
    let hive = mk(None);
    hive.record_evidence(1, true, "", None);
    hive.record_evidence(1, false, "ls -la", None);
    hive.record_evidence(1, false, "report_progress", None);
    hive.record_evidence(1, false, "memory", None);
    assert_eq!(
        gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).unwrap().0,
        "done:true unverified edit"
    );
    hive.record_evidence(1, false, "cat foo.rs", Some("exit 1".into()));
    hive.record_evidence(1, false, "ls", None);
    assert_eq!(
        gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).unwrap().0,
        "done:true unrecovered failure"
    );
    hive.record_evidence(1, false, "cargo test -p hive-server", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_none());
    // Same-tool recovery (e.g. mac_get_file offline -> online) and python check/test scripts clear stale failures.
    hive.record_evidence(1, false, "mac_get_file", Some("mac_get_file: offline".into()));
    hive.record_evidence(1, false, "ls", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_some());
    hive.record_evidence(1, false, "mac_get_file", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_none());
    hive.record_evidence(1, true, "", None);
    hive.record_evidence(1, false, "git status && rg foo src/", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_some());
    hive.record_evidence(1, false, "cd ~/pnp && python3 check_switches.py", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_none());
    hive.record_evidence(1, true, "", None);
    hive.record_evidence(1, false, "zig build test", None);
    assert!(gate_completion(&done, hive.evidence.lock().unwrap().get(&1).unwrap()).is_none());
    // Oversized tool-item log blobs compact cleanly while preserving tool metadata.
    let mut big_row = json!({"who":"tool-item","text":json!({"id":"t1","tool":"ui","arguments":{"html":"x".repeat(5000)},"output":"y".repeat(5000)}).to_string()});
    hive_protocol::compact_log_row(&mut big_row);
    assert!(s(&big_row["text"]).len() < 2400 && s(&big_row["text"]).contains("\"tool\":\"ui\""));

    // check_cmd execution + Attack-the-Premise on 2nd consecutive same-gate failure + 3-retry circuit breaker.
    let r_fail = ops::add_rule(&hive, "Run failing check", "fail check", "project:gatep").unwrap();
    ops::set_rule_meta(&hive, r_fail, "echo broken_predicate >&2 && exit 1", &Value::Null);
    hive.db.run("insert into agents(id,task_id,status) values(10,10,'working')", &[]);
    hive.db.run("insert into tasks(id,agent_id,project,title,quote,status) values(10,10,'gatep','Gate test','test','working')", &[]);
    let complete_json = json!({"done":true,"outcome":"Claimed fixed","why":"","need":""}).to_string();
    for attempt in 1..=3 {
        hive.last.lock().unwrap().insert(10, complete_json.clone());
        hive.after_turn(10, 10, "completed", None);
        let st = s(&hive.db.get("select status from tasks where id=10", &[]).unwrap()["status"]);
        if attempt < 3 {
            assert_eq!(st, "working");
            let prompt_back = s(&hive.db.get("select text from log where task_id=10 and who='model input' order by id desc limit 1", &[]).unwrap()["text"]);
            assert_eq!(prompt_back.contains("Attack the Premise"), attempt == 2, "attempt {attempt}: {prompt_back}");
        } else {
            assert_eq!(st, "needs");
            let row = hive.db.get("select why from tasks where id=10", &[]).unwrap();
            assert!(s(&row["why"]).contains("broken_predicate"), "expected exact failing output: {row}");
        }
    }
    let r_stats = hive.db.get("select hits, fails from rules where id=?", args!(r_fail)).unwrap();
    assert_eq!((r_stats["hits"].as_i64(), r_stats["fails"].as_i64()), (Some(3), Some(3)));
    assert_eq!(hive.db.all("select id from log where task_id=10 and who='check'", &[]).len(), 3);

    // Cached tokens & prior dead-thread tokens must NOT falsely trip the gate token breaker.
    hive.db.run("insert into agents(id,task_id,status,thread) values(12,12,'working','cur-t12')", &[]);
    hive.db.run("insert into tasks(id,agent_id,project,title,quote,status) values(12,12,'gatep','Cached token test','test','working')", &[]);
    hive.db.save_usage("old-t12", 12, &json!({"totalTokens": 2_000_000, "inputTokens": 1_900_000, "outputTokens": 100_000, "cachedInputTokens": 1_800_000}));
    hive.db.save_usage("cur-t12", 12, &json!({"totalTokens": 1_400_000, "inputTokens": 1_390_000, "outputTokens": 10_000, "cachedInputTokens": 1_250_000}));
    assert_eq!(hive.db.active_thread_tokens(12), 150_000);
    hive.last.lock().unwrap().insert(12, complete_json.clone());
    hive.after_turn(12, 12, "completed", None);
    assert_eq!(s(&hive.db.get("select status from tasks where id=12", &[]).unwrap()["status"]), "working");

    // Genuine >600k uncached active-thread tokens stops auto-retrying with clear non-quota message.
    hive.db.run("insert into agents(id,task_id,status) values(11,11,'working')", &[]);
    hive.db.run("insert into tasks(id,agent_id,project,title,quote,status) values(11,11,'gatep','Token cap','test','working')", &[]);
    hive.db.save_usage("t11", 11, &json!({"totalTokens": 600_001, "inputTokens": 500_000, "outputTokens": 100_001}));
    hive.last.lock().unwrap().insert(11, complete_json);
    hive.after_turn(11, 11, "completed", None);
    let r11 = hive.db.get("select status, need from tasks where id=11", &[]).unwrap();
    assert_eq!(s(&r11["status"]), "needs");
    assert!(!s(&r11["need"]).contains("600k") && s(&r11["need"]).contains("not your provider quota"));
}

#[test]
fn db_open_creates_parent_dir_and_gates_block_protected_paths_and_verify_sensitive_diffs() {
    let root = std::env::temp_dir().join(format!("hive-review-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    let db_path = root.join("nested/fresh/hive.db");
    let db = Db::open(&db_path.to_string_lossy());
    assert!(db_path.exists());
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("cloud/server")).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    std::fs::write(repo.join("SPECS.md"), "north star\n").unwrap();
    std::fs::write(repo.join("cloud/server/auth.rs"), "// v1\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    let hive = Hive::new(db, root.join("state"), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.db.run("insert into agents(id,task_id,status) values(1,1,'working')", &[]);
    hive.db.run("insert into tasks(id,agent_id,title,quote,nodes,status) values(1,1,'Edit db','edit','[\"hive\"]','working')", &[]);

    // Protected path SPECS.md modified by worker must block completion.
    std::fs::write(repo.join("SPECS.md"), "tampered\n").unwrap();
    hive.last.lock().unwrap().insert(1, json!({"done":true,"outcome":"edited","why":"","need":""}).to_string());
    hive.after_turn(1, 1, "completed", None);
    assert_eq!(s(&hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"]), "working");
    assert_eq!(s(&hive.db.get("select text from log where task_id=1 and who='gate' order by id desc limit 1", &[]).unwrap()["text"]), "protected path modified");

    // Preexisting human-owned dirty SPECS.md snapshotted in baseline must NOT block completion when untouched,
    // while modifying it further after baseline STILL blocks completion.
    {
        let mut ev = hive.evidence.lock().unwrap();
        let e = ev.entry(1).or_default();
        e.protected_baseline = Some(Hive::snapshot_protected_files(&repo, "HEAD"));
    }
    assert!(hive.check_completion_gates(1, 1, &json!({"done":true,"outcome":"ok","why":"","need":""})).is_ok());
    std::fs::write(repo.join("SPECS.md"), "tampered again by worker\n").unwrap();
    assert_eq!(hive.check_completion_gates(1, 1, &json!({"done":true,"outcome":"ok","why":"","need":""})).unwrap_err().0, "protected path modified");
    hive.evidence.lock().unwrap().remove(&1);

    // Revert SPECS.md, modify auth.rs (sensitive path), verify independent check + diff_stat + provenance warning + citation log.
    let r_db = ops::add_rule(&hive, "Keep DB migrations safe", "safe migrations", "").unwrap();
    ops::record_context_inject(&hive, 1, 1, "task_start", &[r_db], "db rule");
    git(&["checkout", "--", "SPECS.md"]);
    std::fs::write(repo.join("cloud/server/auth.rs"), "// v2\n").unwrap();
    hive.last.lock().unwrap().insert(1, json!({"done":true,"outcome":"Updated auth.rs safely","why":"","need":""}).to_string());
    hive.after_turn(1, 1, "completed", None);
    assert_eq!(s(&hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"]), "done");
    assert_eq!(s(&hive.db.get("select text from log where task_id=1 and who='check' order by id desc limit 1", &[]).unwrap()["text"]), "pass: verifier");
    assert!(s(&hive.db.get("select text from log where task_id=1 and who='diff' order by id desc limit 1", &[]).unwrap()["text"]).contains("across 1 file"));
    assert!(s(&hive.db.get("select text from log where task_id=1 and who='cite' order by id desc limit 1", &[]).unwrap()["text"]).contains("warn: sensitive diff cited no [R<id>]"));
    // Explicit [R<id>] citation in outcome logs cited provenance cleanly.
    hive.db.run("update tasks set status='working' where id=1", &[]);
    hive.db.run("update agents set status='working' where id=1", &[]);
    hive.last.lock().unwrap().insert(1, json!({"done":true,"outcome":format!("Updated db.rs safely [R{r_db}]"),"why":"","need":""}).to_string());
    hive.after_turn(1, 1, "completed", None);
    assert_eq!(s(&hive.db.get("select text from log where task_id=1 and who='cite' order by id desc limit 1", &[]).unwrap()["text"]), format!("Acknowledged rules: [R{r_db}]"));
    assert_eq!(hive.db.get("select acks from rules where id=?", args!(r_db)).unwrap()["acks"], 1);

    // Cumulative multi-commit diff exceeding bloat threshold triggers bloat_report_from in check_completion_gates.
    let base_sha = String::from_utf8_lossy(&Command::new("git").args(["-C", &repo.to_string_lossy(), "rev-parse", "HEAD"]).output().unwrap().stdout).trim().to_string();
    let big_body: String = (0..370).map(|i| format!("pub fn f_{i}() -> i32 {{ {i} }}\n")).collect();
    std::fs::write(repo.join("cloud/server/bloat.rs"), big_body).unwrap();
    git(&["add", "cloud/server/bloat.rs"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "bloat"]);
    {
        let mut ev = hive.evidence.lock().unwrap();
        let e = ev.entry(1).or_default();
        e.edited = false;
        e.last_failed = None;
        e.base_head = Some(base_sha);
    }
    let gate_err = hive.check_completion_gates(1, 1, &json!({"done":true,"outcome":"ok","why":"","need":""})).unwrap_err();
    assert_eq!(gate_err.0, "anti-bloat guard");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn worker_and_planner_prompts_filter_rules_and_inject_memory_and_session_state() {
    let hive = mk(None);
    let r_keep = ops::add_rule(&hive, "Keep codec lossless", "lossless", "").unwrap();
    ops::set_rule_meta(&hive, r_keep, "", &json!({"keywords":["codec"]}));
    let r_pre = ops::add_rule(&hive, "PreToolUse only warning", "pretool", "").unwrap();
    ops::set_rule_meta(&hive, r_pre, "", &json!({"event":"PreToolUse"}));
    let r_cmd = ops::add_rule(&hive, "Check cmd only", "check", "").unwrap();
    ops::set_rule_meta(&hive, r_cmd, "cargo test", &Value::Null);
    assert!(hive.run_orchestrator_tool("rule", &json!({"action":"add","text":"Orch rule","quote":"q","scope":"","check_cmd":"true","when":{"event":"Stop"}})).0);

    hive.tool_inner("memory", &json!({"action":"save_profile","key":"codec_target","value":"Prefer AV1 lossless codec preset"}), 1, 0).unwrap();
    ops::put_object(&hive, &json!({"kind":"session_state","title":"Never drop baseline tests","data":{"branch":"feat/codec"}})).unwrap();
    let tid = hive.add_task(0, &json!({"title":"Tune codec","quote":"improve codec","nodes":["vm"]}));
    let task = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
    let instr = hive.instructions(&task);
    assert!(instr.contains("Keep codec lossless") && !instr.contains("PreToolUse only warning") && !instr.contains("Check cmd only"));
    assert!(instr.contains("Prefer AV1 lossless codec preset") && instr.contains("Never drop baseline tests"));
    let r_row = hive.db.get("select exposures, acks from rules where id=?", args!(r_keep)).unwrap();
    assert_eq!((&r_row["exposures"], &r_row["acks"]), (&json!(1), &json!(0)));
    assert_eq!(hive.db.get("select exposures from rules where id=?", args!(r_pre)).unwrap()["exposures"], 0);
    let m_row = hive.db.get("select exposures, acks from memory where tier='profile' and key='codec_target'", &[]).unwrap();
    assert_eq!((&m_row["exposures"], &m_row["acks"]), (&json!(1), &json!(0)));
    let ctx_log: Value = serde_json::from_str(&s(&hive.db.get("select text from log where task_id=? and who='context'", args!(tid)).unwrap()["text"])).unwrap();
    assert_eq!(ctx_log["trigger"], "task_start");
    assert!(ctx_log["rule_ids"].as_array().unwrap().contains(&json!(r_keep)));

    let p_in = hive.planner_input(&json!({"id": 99, "node": "dashboard", "text": "check codec", "context": "{}"}));
    assert!(p_in.contains("Never drop baseline tests") && p_in.contains("Prefer AV1 lossless codec preset"));
}

#[test]
fn worker_status_does_not_repeat_a_long_task_brief() {
    let hive = mk(None);
    let title = "A detailed worker instruction ".repeat(100);
    let task = hive.add_task(0, &json!({"title": title, "nodes": ["vm"]}));
    assert!(hive.finish(1, task, &json!({"done": false, "why": "Waiting", "need": "Approval"})));
    let summary = hive.db.get("select text from log where task_id=? and who='worker' order by id desc limit 1", args!(task)).unwrap();
    let text = s(&summary["text"]);
    assert!(text.contains("needs owner: Approval"));
    assert!(text.len() < 250, "worker summary must not include the full task brief");
    let need = hive.db.get("select text from log where task_id=? and who='needs you' order by id desc limit 1", args!(task)).unwrap();
    assert!(s(&need["text"]).contains("Waiting Needs: Approval"));
}

#[test]
fn encrypted_vault_secret_guards_and_card_confirmation_gate() {
    let hive = mk(Some(std::env::temp_dir()));
    hive.tool_inner("memory", &json!({"action":"save_profile","key":"school","value":"Example University"}), 1, 0).unwrap();
    hive.tool_inner("memory", &json!({"action":"save_playbook","host":"lms.example.edu","title":"Grades","steps":"Open /grades","selectors":"table.grades"}), 1, 0).unwrap();
    assert!(hive
        .tool_inner("memory", &json!({"action":"save_profile","key":"visa","value":"4111 1111 1111 1111"}), 1, 0)
        .is_err());
    assert!(hive
        .tool_inner("memory", &json!({"action":"search","query":"Example"}), 1, 0)
        .unwrap()
        .as_str()
        .unwrap()
        .contains("Example University"));
    assert!(hive
        .tool_inner(
            "type_password",
            &json!({"kind":"card","site":"personal","field":"number","username":"","tool":"","args":""}),
            1,
            0
        )
        .unwrap_err()
        .contains("one-way door"));
    let rid = hive.db.run("insert into requests(at, node, agent, text, context) values(?, 'dashboard', '', 'check lms.example.edu grades', '{\"site\":\"lms.example.edu\"}')", args!(now()));
    let tid = hive.db.run("insert into tasks(request_id, title, quote, nodes, status, at, updated) values(?, 'Check grades', 'check lms.example.edu', '[\"browser\",\"hive\"]', 'open', ?, ?)", args!(rid, now(), now()));
    let prompt = hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap());
    assert!(
        prompt.contains("Verified site playbook(s)")
            && prompt.contains("Open /grades")
            && prompt.contains("lock files before editing, verify tests, then reinstall")
    );
}

#[test]
fn codex_worker_schema_requires_every_property() {
    let schema = super::end_schema();
    let props = schema["properties"].as_object().unwrap();
    let required = schema["required"].as_array().unwrap();
    assert_eq!(schema["additionalProperties"], false);
    assert!(props.contains_key("reply"));
    assert_eq!(required.len(), props.len());
    for key in props.keys() {
        assert!(required.iter().any(|v| v == key), "missing required property {key}");
    }
}

#[test]
fn codex_errors_retain_plain_text_and_unwrap_provider_messages() {
    let mut parser = runner::StreamParser::default();
    let message = "Invalid schema for response_format. Missing 'reply'.";
    let wrapped = json!({"type":"error","error":{"code":"invalid_json_schema","message":message},"status":400}).to_string();
    for (raw, expected) in [(wrapped.as_str(), message), ("Usage limit reached", "Usage limit reached")] {
        let events = parser.parse(&json!({"type":"turn.failed","error":{"message":raw}}));
        assert_eq!(events, vec![runner::Ev::Error(expected.into())]);
    }
}

#[test]
fn unified_stream_and_planner_parsers_handle_codex_and_claude() {
    let mut p = runner::StreamParser::default();
    let events: Vec<_> = [
        json!({"type":"thread.started","thread_id":"t1"}),
        json!({"type":"item.completed","item":{"type":"reasoning","text":"Checking Outlook preferences"}}),
        json!({"type":"item.completed","item":{"type":"agent_message","text":"Done"}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5,"cached_input_tokens":2}}),
        json!({"type":"system","subtype":"init","session_id":"s1"}),
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"thinking","thinking":"Inspecting the plist next"},{"type":"tool_use","id":"b1","name":"Bash","input":{"command":"ls"}}]}}),
        json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"b1","content":"ok","is_error":false}]}}),
    ].iter().flat_map(|v| p.parse(v)).collect();
    assert!(
        events.contains(&runner::Ev::Session("t1".into()))
            && events.contains(&runner::Ev::Text("Done".into()))
            && events.contains(&runner::Ev::Log("thinking", "Checking Outlook preferences".into()))
            && events.contains(&runner::Ev::Log("thinking", "Inspecting the plist next".into()))
    );
    assert!(events.contains(&runner::Ev::Command { text: "$ ls\nok".into(), failed: false }));
    let (plan, usage) = runner::parse_claude_plan(r#"[{"type":"result","subtype":"success","is_error":false,"structured_output":{"reply":"hi"},"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}]"#).unwrap();
    assert_eq!((plan, usage.unwrap()["totalTokens"].as_i64()), (json!({"reply":"hi"}), Some(115)));
    let agy_evs: Vec<_> = [
        json!({"event":"init","conversation_id":"c1"}),
        json!({"event":"step_update","step_update":{"state":"DONE","step_type":"thinking","thought":"Verifying menu bar"}}),
        json!({"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"Santa replaces Cold Turkey Pro for $0.","structured_output":{"done":false,"reply":"Santa replaces Cold Turkey Pro for $0.","outcome":"","why":"Need option pick","need":"Choose stack"},"usage":{"input_tokens":40,"output_tokens":10,"total_tokens":50}}}),
    ].iter().flat_map(|v| p.parse(v)).collect();
    assert!(
        agy_evs.contains(&runner::Ev::Session("c1".into()))
            && agy_evs.contains(&runner::Ev::Log("thinking", "Verifying menu bar".into()))
            && agy_evs.contains(&runner::Ev::Text("Santa replaces Cold Turkey Pro for $0.".into()))
            && agy_evs.iter().any(|e| matches!(e, runner::Ev::Text(t) if t.contains("\"done\":false"))),
        "Antigravity spoken response MUST NOT be swallowed when structured_output is present: {agy_evs:?}"
    );
    let (ap, au) = runner::parse_agy_plan(r#"{"conversation_id":"c1","status":"SUCCESS","structured_output":{"reply":"ok"},"usage":{"input_tokens":40,"output_tokens":10,"total_tokens":50}}"#).unwrap();
    assert_eq!((ap, au.unwrap()["totalTokens"].as_i64()), (json!({"reply":"ok"}), Some(50)));
    let (clean, ej) = crate::hive::split_trailing_end_turn("Short answer: ready.\n{\"done\":false,\"need\":\"Pick A\",\"outcome\":\"\",\"reply\":\"Short answer: ready.\"}");
    assert_eq!(clean, "Short answer: ready.");
    assert!(ej.is_some_and(|j| j.contains("\"done\":false")));
    assert_eq!(crate::hive::split_trailing_end_turn("Normal prose with {code: 1} inside"), ("Normal prose with {code: 1} inside", None));
}

#[test]
fn active_orchestrator_supervision_telemetry_and_provider_strictness() {
    let hive = mk(Some(std::env::temp_dir()));
    hive.tool_inner(
        "memory",
        &json!({"action":"save_profile","key":"stack","value":"Rust + SQLite"}),
        0,
        0,
    )
    .unwrap();
    let rid = hive.db.run("insert into requests(at,node,agent,text,reply,status) values(?,'dashboard','','Long preceding request body','Orchestrator prior answer','planned')", args!(now()));
    let tid = hive.add_task(rid, &json!({"title":"Task A","project":"hive","nodes":["vm"]}));
    assert!(hive
        .tool_inner("report_progress", &json!({"phase":"working","summary":"Running tests","blocker":""}), 1, tid)
        .is_ok());
    let p_in =
        hive.planner_input(&json!({"id": rid + 1, "node": "dashboard", "text": "Continue Rust", "context": "{}"}));
    assert!(
        !p_in.contains("Active ledger")
            && p_in.contains("Rust + SQLite")
            && p_in.contains("Running tests")
            && p_in.contains("Long preceding request body")
            && p_in.contains("Orchestrator prior answer")
    );
    assert!(
        hive.run_orchestrator_tool(
            "rule",
            &json!({"action":"add","text":"Check workers","quote":"check","scope":"project:hive"})
        )
        .0
    );
    assert!(hive.run_orchestrator_tool("lock", &json!({"files":["cloud/server/hive.rs"]})).0);
    assert!(hive.run_orchestrator_tool("manage_worker", &json!({"action":"drop","task":tid})).0);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"]), "dropped");
    assert!(hive.maybe_schedule_monitor(tid, "stall", "check"));
    assert!(!hive.maybe_schedule_monitor(tid, "stall", "dup"));
    assert!(hive.resolve_engine("bogus").is_err());
}

#[test]
fn idle_workers_and_completed_external_sessions_do_not_claim_to_be_working() {
    let hive = mk(None);
    for (id, kind, worker_status, task_status) in [
        (1, "codex", "idle", "working"),
        (2, "claude", "working", "done"),
        (3, "codex", "working", "working"),
        (4, "claude", "working", "needs"),
    ] {
        hive.db
            .run("insert into agents(id,task_id,kind,status) values(?,?,?,?)", args!(id, id, kind, worker_status));
        hive.db.run(
            "insert into tasks(id,agent_id,status,updated) values(?,?,?,?)",
            args!(id, id, task_status, now() - 300_000),
        );
    }
    hive.reconcile_statuses();
    assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "idle");
    assert_eq!(hive.db.get("select status from agents where id=2", &[]).unwrap()["status"], "done");
    assert_eq!(hive.db.get("select status from tasks where id=3", &[]).unwrap()["status"], "working");
    assert_eq!(hive.db.get("select status from agents where id=4", &[]).unwrap()["status"], "idle");
    hive.external_check_in(2);
    assert_eq!(hive.db.get("select status from agents where id=2", &[]).unwrap()["status"], "done");
    hive.db.run("update agents set kind='claude' where id=1", &[]);
    hive.external_check_in(1);
    assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "working");
    hive.db.run("update agents set status='idle' where id=3", &[]);
    hive.db.run("update tasks set updated=? where id=3", args!(now()));
    hive.reconcile_statuses();
    assert_eq!(hive.db.get("select status from tasks where id=3", &[]).unwrap()["status"], "working");
}

#[test]
fn interrupted_turn_cannot_idle_its_replacement_or_consume_its_completion() {
    let hive = mk(None);
    hive.db.run("insert into agents(id,task_id,status) values(1,1,'working')", &[]);
    hive.db.run("insert into tasks(id,agent_id,status) values(1,1,'working')", &[]);
    let completion = json!({"done":true,"outcome":"Replacement completed"}).to_string();
    hive.last.lock().unwrap().insert(1, completion.clone());
    hive.after_turn(1, 1, "interrupted", None);
    assert_eq!(hive.db.get("select status from agents where id=1", &[]).unwrap()["status"], "working");
    assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "working");
    assert_eq!(hive.last.lock().unwrap().get(&1), Some(&completion));
    hive.after_turn(1, 1, "completed", None);
    assert_eq!(hive.db.get("select status from tasks where id=1", &[]).unwrap()["status"], "done");

    // Hard provider errors surface immediately with structured needs_is_error=1 and actionable why + need.
    hive.db.run("update tasks set status='working', why=null, need=null, needs_is_error=0 where id=1", &[]);
    hive.db.run("update agents set status='working' where id=1", &[]);
    hive.after_turn(1, 1, "completed", Some("429 quota limit reached"));
    let err_t = hive.db.get("select status, needs_is_error, why, need from tasks where id=1", &[]).unwrap();
    assert_eq!((err_t["status"].as_str(), err_t["needs_is_error"].as_i64()), (Some("needs"), Some(1)));
    assert!(s(&err_t["why"]).contains("429 quota"));

    // /goal tasks auto-queue on quota limits with structured resume_at column (no prose '(at:...)' encoding).
    assert!(hive_protocol::rules::is_verify_command("lake build"));
    hive.db.run("insert into agents(id,task_id,status) values(2,2,'working')", &[]);
    hive.db.run("insert into tasks(id,agent_id,title,quote,status) values(2,2,'/goal Solve P vs NP in Lean 4','/goal','working')", &[]);
    hive.after_turn(2, 2, "completed", Some("429 quota limit reached"));
    let goal_t = hive.db.get("select status, needs_is_error, resume_at, need, progress from tasks where id=2", &[]).unwrap();
    assert_eq!((goal_t["status"].as_str(), goal_t["needs_is_error"].as_i64()), (Some("queued"), Some(1)));
    assert!(goal_t["resume_at"].as_i64().unwrap_or(0) > 0 && !s(&goal_t["need"]).contains("(at:") && s(&goal_t["progress"]).contains("Auto-retrying"));
}

#[test]
fn a_burst_to_one_chat_takes_one_turn_and_nothing_is_dropped() {
    let hive = mk(None);
    let add = |text: &str, ctx: &str| {
        hive.db.run(
            "insert into requests(at,node,text,context,status) values(?,'mac',?,?,'new')",
            args!(now(), text, ctx),
        )
    };
    let status = |id: i64| s(&hive.db.get("select status from requests where id=?", args!(id)).unwrap()["status"]);
    let (one, other, two) =
        (add("first ask", "{}"), add("folder ask", r#"{"folder":"/x"}"#), add("second ask", "{}"));
    let help =
        hive.db.run("insert into requests(at,node,text,status) values(?,'worker:#1','help','new')", args!(now()));
    assert_eq!(hive.start_turn(), Some(two));
    assert_eq!(
        (status(one), status(two), status(other), status(help)),
        ("planning".into(), "planning".into(), "new".into(), "new".into())
    );
    let input = hive.planner_input(&hive.db.get("select * from requests where id=?", args!(two)).unwrap());
    assert!(input.contains(&format!("- #{one}: first ask")) && !input.contains(&format!("- #{other}:")));
    // A failed turn puts the message that rode along back in line; an answered one closes it with a pointer.
    hive.settle_burst(two, false);
    assert_eq!(status(one), "new");
    hive.db.run("update requests set status='failed' where id=?", args!(two));
    assert_eq!(hive.start_turn(), Some(one));
    hive.db.run("update requests set status='planned' where id=?", args!(one));
    assert_eq!(hive.start_turn(), Some(other));
    hive.db.run("update requests set status='planned' where id=?", args!(other));
    // Worker and monitor requests are never bundled.
    assert_eq!(hive.start_turn(), Some(help));
    let (three, four) = (add("third ask", "{}"), add("fourth ask", "{}"));
    hive.db.run("update requests set status='planned' where id=?", args!(help));
    assert_eq!(hive.start_turn(), Some(four));
    hive.settle_burst(four, true);
    let closed = hive.db.get("select status,reply from requests where id=?", args!(three)).unwrap();
    assert_eq!(
        (s(&closed["status"]), s(&closed["reply"])),
        ("planned".into(), format!("Answered together with request #{four}."))
    );
}

#[test]
fn orchestrator_queue_prioritizes_owner_and_agy_mcp_uses_server_url() {
    let hive = mk(None);
    assert!(!hive.is_planning());
    let m =
        hive.db.run("insert into requests(at,node,text,status) values(?,'monitor:#1','check','new')", args!(now()));
    assert!(!hive.is_planning());
    let ext = hive.db.run(
        "insert into requests(at,node,agent,text,status) values(?,'mac','claude:sess-1','bare prompt','new')",
        args!(now()),
    );
    assert!(!hive.is_planning());
    assert_eq!(hive.next_request_to_plan(), Some(m));
    let p_in = hive.planner_input(&json!({"id": ext + 1, "node": "mac", "text": "real", "context": "{}"}));
    assert!(!p_in.contains("bare prompt"));
    let w =
        hive.db.run("insert into requests(at,node,text,status) values(?,'worker:#1','help','new')", args!(now()));
    assert!(!hive.is_planning());
    assert!(hive.planning_folders().is_empty());
    let o = hive.db.run(
        "insert into requests(at,node,text,context,status) values(?,'mac','fix hive',?,'new')",
        args!(now(), r#"{"folder":"/repo/hive"}"#),
    );
    assert!(hive.is_planning());
    assert_eq!(hive.planning_folders(), vec!["/repo/hive".to_string()]);
    assert_eq!(hive.next_request_to_plan(), Some(o));
    hive.db.run("update requests set status='planned' where id=?", args!(o));
    assert!(!hive.is_planning());
    assert_eq!(hive.next_request_to_plan(), Some(w));
    hive.db.run("update requests set status='planned' where id=?", args!(w));
    assert!(!hive.is_planning());
    assert_eq!(hive.next_request_to_plan(), Some(m));

    let tmp = std::env::temp_dir().join(format!("hive-agy-mcp-{}", std::process::id()));
    let fake_home = tmp.join("home");
    std::fs::create_dir_all(fake_home.join(".gemini/config")).unwrap();
    std::fs::write(fake_home.join(".gemini/config/config.json"), r#"{"ok":true}"#).unwrap();
    let (dir, _) = runner::agy_env(
        &tmp,
        &[("HOME".into(), fake_home.to_string_lossy().into())],
        "tok1",
        Some("http://127.0.0.1:8800/mcp/tok1"),
    )
    .unwrap();
    for rel in [".gemini/config/mcp_config.json", ".gemini/antigravity/mcp_config.json"] {
        let cfg: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.as_ref().unwrap().join(rel)).unwrap()).unwrap();
        assert_eq!(cfg["mcpServers"]["hive"]["url"], "http://127.0.0.1:8800/mcp/tok1");
        assert_eq!(cfg["mcpServers"]["hive"]["serverUrl"], "http://127.0.0.1:8800/mcp/tok1");
    }
    #[cfg(unix)]
    assert_eq!(
        std::fs::read_to_string(dir.as_ref().unwrap().join(".gemini/config/config.json")).unwrap(),
        r#"{"ok":true}"#
    );
    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn approval_explains_effects_and_keeps_the_full_script_in_details() {
    let hive = mk(None);
    let cmd = format!("STUDIO={}\nrm -rf \"$HOME/old clips\" && git push --force", "x".repeat(240));
    let args = json!({"command":cmd});
    hive.tool_inner("mac_shell", &args, 9, 0).unwrap_err();
    let approval = &ops::list_approvals(&hive, "pending")[0];
    assert_eq!(approval["detail"], cmd);
    let summary = s(&approval["summary"]);
    assert!(summary.contains("Run on Mac:") && summary.contains("$HOME/old clips") && summary.contains("Force-push") && !summary.contains("STUDIO"));
    // Regression: read-only Mail AppleScript reading `sender of m` must NOT trigger outbound-send approval, and reconcile clears stale false-positive & finished-task approvals.
    let read_mail = json!({"command":"osascript -e 'tell application \"Mail\" to return sender of first message of inbox'"});
    let err = hive.tool_inner("mac_shell", &read_mail, 9, 0).unwrap_err();
    assert!(!err.contains("Blocked one-way door"), "read-only Mail sender query falsely blocked: {err}");
    ops::create_approval(&hive, (0, 9), ("mac_shell", "destructive_shell"), ("Old false positive", "osascript -e 'tell application \"Mail\" to return sender of m'", "h-fp"), ("", ""));
    let tid = hive.db.run("insert into tasks(request_id,agent_id,title,status,at,updated) values(0,9,'Done task','done',1,1)", &[]);
    ops::create_approval(&hive, (tid, 9), ("mac_shell", "destructive_shell"), ("Leftover", "rm -rf ~/old", "h-done"), ("", ""));
    hive.reconcile_statuses();
    assert!(ops::list_approvals(&hive, "pending").iter().all(|a| a["payload_hash"] != "h-fp" && a["payload_hash"] != "h-done"));
}

#[test]
fn one_way_door_requires_owner_nonce_and_loop_breaker_halts_repeats() {
    let hive = mk(None);
    // Even passing confirmed=true in JSON cannot bypass a one-way door without a server-minted owner approval nonce.
    let card = json!({"kind":"card","site":"personal","field":"number","username":"","tool":"","args":"","confirmed":true});
    let err = hive.tool_inner("type_password", &card, 9, 0).unwrap_err();
    assert!(err.contains("one-way door") && err.contains("approval=apr-"), "got: {err}");
    let aid = err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    // Owner approves -> single-use consumption succeeds once, then replay is rejected!
    ops::decide_approval(&hive, &aid, &json!({"action":"approve"})).unwrap();
    assert!(!ops::consume_approval(&hive, &aid, 42, &Hive::one_way_hash("type_password", &card)));
    let mut with_apr = card.clone();
    with_apr["approval_id"] = json!(aid.clone());
    let err2 = hive.tool_inner("type_password", &with_apr, 9, 0).unwrap_err();
    assert!(!err2.contains("Blocked one-way door"), "approved nonce should pass gate, got: {err2}");
    let replay = hive.tool_inner("type_password", &with_apr, 9, 0).unwrap_err();
    assert!(replay.contains("Blocked one-way door"), "replayed nonce must be rejected: {replay}");

    // Destructive shell command is also blocked programmatically.
    let bad_sh = hive.tool_inner("mac_shell", &json!({"command":"rm -rf ~/Documents","timeout":5}), 9, 0).unwrap_err();
    assert!(bad_sh.contains("Blocked one-way door"));

    // Touch ID human rescue creates clickable approval with target_app & target_url.
    let rescue = hive.tool_inner("request_help", &json!({"kind":"rescue","text":"Touch ID required","target_app":"Safari","target_url":"https://secure.chase.com"}), 9, 1).unwrap();
    assert!(rescue.as_str().unwrap().contains("Human rescue popup shown"));
    let aprs = ops::list_approvals(&hive, "pending");
    assert!(aprs.iter().any(|r| r["tool"] == "human_rescue" && r["target_url"] == "https://secure.chase.com"));

    // Loop circuit breaker halts after 3 identical failing calls from the same agent.
    let bad = json!({"action":"bogus_action"});
    for _ in 0..3 {
        assert!(hive.tool_inner("memory", &bad, 77, 0).is_err());
    }
    let tripped = hive.tool_inner("memory", &bad, 77, 0).unwrap_err();
    assert!(tripped.contains("LOOP_CIRCUIT_BREAKER"), "expected loop breaker, got: {tripped}");
}

#[test]
fn tasks_infer_provider_honor_model_override_and_supersede_via_replaces() {
    let hive = mk(None);
    let schema = planner::plan_schema(&["vm".into(), "mac".into()]);
    let props = &schema["properties"]["tasks"]["items"]["properties"];
    assert!(props["provider"].is_object() && props["model"].is_object() && props["effort"].is_object() && props["level"].is_null());
    let old = hive.add_task(0, &json!({"title":"Train 50% budget","quote":"50%","model":"claude-sonnet-5-5","effort":"high"}));
    let row = hive.db.get("select provider, model, effort, status from tasks where id=?", args!(old)).unwrap();
    assert_eq!((s(&row["provider"]), s(&row["model"]), s(&row["effort"])), ("claude".into(), "claude-sonnet-5-5".into(), "high".into()));
    let newer = hive.add_task(0, &json!({"title":"Train 75% budget","quote":"75%","model":"gpt-6.1-sol","replaces":old}));
    let old_after = hive.db.get("select status, outcome from tasks where id=?", args!(old)).unwrap();
    let new_row = hive.db.get("select provider, model from tasks where id=?", args!(newer)).unwrap();
    assert_eq!(s(&old_after["status"]), "dropped");
    assert!(s(&old_after["outcome"]).contains(&format!("Superseded by task #{newer}")));
    assert_eq!((s(&new_row["provider"]), s(&new_row["model"])), ("codex".into(), "gpt-6.1-sol".into()));
    // External CLI auto-resume builds safe args for claude/codex/antigravity and rejects non-CLI or flag-injection IDs.
    assert_eq!((Hive::cli_resume_args("claude:abc-123", "ping"), Hive::cli_resume_args("codex:xyz_9", "go")), (Some(("claude", vec!["--resume".into(), "abc-123".into(), "-p".into(), "ping".into()])), Some(("codex", vec!["exec".into(), "resume".into(), "xyz_9".into(), "go".into()]))));
    assert_eq!((Hive::cli_resume_args("antigravity:conv-1", "hi"), Hive::cli_resume_args("unknown:uuid", "hi"), Hive::cli_resume_args("claude:--evil", "hi")), (Some(("agy", vec!["--conversation".into(), "conv-1".into(), "--print".into(), "hi".into()])), None, None));
    let rcmd = Hive::remote_cli_resume_cmd("agy", &["--conversation".into(), "conv-1".into(), "--print".into(), "it's ok".into()], "/Users/owner/my proj");
    assert!(rcmd.contains("cd '/Users/owner/my proj'") && rcmd.contains("'agy' '--conversation' 'conv-1' '--print' 'it'\\''s ok'"));
    // One-way shell blocker catches paid LLM API keys, direct API curls, and cloud VM launches while allowing CLI OAuth sub.
    assert!(hive_protocol::rules::is_one_way_shell("ANTHROPIC_API_KEY=sk-ant-123 claude -p hi").is_some() && hive_protocol::rules::is_one_way_shell("curl https://api.anthropic.com/v1/messages -d '{}'").is_some() && hive_protocol::rules::is_one_way_shell("oci compute instance launch --shape VM").is_some() && hive_protocol::rules::is_one_way_shell("claude --settings '{\"env\":{\"ANTHROPIC_BASE_URL\":\"https://api.anthropic.com\"}}' --model claude-fable-5-2").is_none());
    // Multi-task dependencies: dedicated `waiting_on` status until ALL prerequisites finish + external provider/model/effort sync.
    let p1 = hive.add_task(0, &json!({"title":"Build backend","mode":"external","agent":"antigravity:dep-a","model":"gemini-4-neon","effort":"xhigh"}));
    let p1_r = hive.db.get("select provider, agent_id from tasks where id=?", args!(p1)).unwrap();
    let p1_a = hive.db.get("select model, effort from agents where id=?", args!(p1_r["agent_id"].clone())).unwrap();
    assert_eq!((s(&p1_r["provider"]), s(&p1_a["model"]), s(&p1_a["effort"])), ("antigravity".into(), "gemini-4-neon".into(), "xhigh".into()));
    let p2 = hive.add_task(0, &json!({"title":"Build UI","mode":"external","agent":"antigravity:dep-a"}));
    let child = hive.add_task(0, &json!({"title":"Run E2E & ship","mode":"external","agent":"antigravity:dep-b","depends_on":[p1, p2]}));
    let w_dep = hive.add_task(0, &json!({"title":"Worker downstream","depends_on":[p2]}));
    let mid = hive.add_task(0, &json!({"title":"Mid wait","mode":"external","agent":"cursor:dep-c"}));
    hive.end_task(mid, &json!({"done":false,"depends_on":[p2]})).unwrap();
    let mid_r = hive.db.get("select status, provider, progress, needs_is_error from tasks where id=?", args!(mid)).unwrap();
    assert_eq!((s(&mid_r["status"]), s(&mid_r["provider"]), mid_r["needs_is_error"].as_i64(), s(&mid_r["progress"]).contains("[blocked]")), ("waiting_on".into(), "cursor".into(), Some(0), false));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(child)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(w_dep)).unwrap()["status"])), ("waiting_on".into(), "waiting_on".into()));
    hive.end_task(p1, &json!({"done":true,"outcome":"Backend ready"})).unwrap();
    let child_aid = hive.db.get("select agent_id from tasks where id=?", args!(child)).unwrap()["agent_id"].as_i64().unwrap();
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(child)).unwrap()["status"]), hive.db.all("select id from messages where to_agent=? and kind='inbox'", args!(child_aid)).len()), ("waiting_on".into(), 0));
    hive.end_task(p2, &json!({"done":true,"outcome":"UI verified"})).unwrap();
    let msgs = hive.db.all("select text from messages where to_agent=? and kind='inbox'", args!(child_aid));
    assert_eq!((msgs.len(), s(&hive.db.get("select status from tasks where id=?", args!(child)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(w_dep)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(mid)).unwrap()["status"])), (1, "working".into(), "open".into(), "working".into()));
    assert!(s(&msgs[0]["text"]).contains("UNBLOCKED") && s(&msgs[0]["text"]).contains("UI verified"));

    // Direct VM sessions edit the owner's device directly by default unless workspace_transferred=true.
    let d1 = hive.start_direct_session(&json!({"prompt":"Fix app","folder":"/Users/owner/pnp","node":"mac","edit_on_device":true})).unwrap();
    let t1 = hive.db.get("select * from tasks where id=?", args!(d1["id"].clone())).unwrap();
    assert!(s(&t1["nodes"]).contains("mac") && hive.instructions(&t1).contains("via `mac_shell`, `mac_get_file`, and `mac_put_file`"));
    let d2 = hive.start_direct_session(&json!({"prompt":"Fix app","folder":"/var/lib/hive/projects/pnp","node":"mac","workspace_transferred":true})).unwrap();
    let t2 = hive.db.get("select * from tasks where id=?", args!(d2["id"].clone())).unwrap();
    assert!(!s(&t2["nodes"]).contains("mac") && !hive.instructions(&t2).contains("mac_put_file"));

    // Auto-update blocks while a non-external worker task is working, and allows when idle (even with external tasks).
    hive.db.run("update tasks set status='working' where id=?", args!(d2["id"].clone()));
    assert!(!hive.can_auto_update());
    hive.db.run("update tasks set status='done' where coalesce(mode,'')!='external'", &[]);
    assert!(hive.can_auto_update());

    // ActiveTurnOutputSchemaMismatch on a resumed Codex thread clears thread and spawns clean retry instead of marking needs.
    let d3 = hive.start_direct_session(&json!({"prompt":"Resume test","folder":"/tmp","node":"vm"})).unwrap();
    let tid3 = d3["id"].as_i64().unwrap();
    hive.start_agent(tid3);
    let aid3 = hive.db.get("select agent_id from tasks where id=?", args!(tid3)).unwrap()["agent_id"].as_i64().unwrap();
    hive.db.run("update agents set thread='stale-thread-1' where id=?", args!(aid3));
    hive.after_turn(aid3, tid3, "completed", Some("Error: turn/start: failed to submit turn input: ActiveTurnOutputSchemaMismatch (code -32603)"));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid3)).unwrap()["status"]), "working");
    assert!(hive.db.get("select thread from agents where id=?", args!(aid3)).unwrap()["thread"].is_null());

    // Audit sessions with audit_plan publish an immediate interactive Workspace HTML on creation;
    // child subagents inherit parent VM + edit_on_device + model/effort; reconcile settles dead self-queued tasks.
    let audit = hive.start_direct_session(&json!({
        "prompt": "Audit codebase: demo", "folder": "/Users/owner/demo", "node": "mac", "edit_on_device": true,
        "provider": "codex", "model": "gpt-6.3-astra", "effort": "max",
        "audit_plan": {"name": "demo", "code_files": 12, "total_loc": 2400, "test_files": 3, "git_commits": 40, "findings_total": 5, "has_property_tests": false, "hotspots": [{"path": "src/big.rs", "loc": 900}], "steps": [{"id": "dead_code", "title": "Prune dead code", "detail": "src/big.rs", "enabled": true}]}
    })).unwrap();
    let aid_t = audit["id"].as_i64().unwrap();
    let arow = hive.db.get("select view_html, view_rev, quote from tasks where id=?", args!(aid_t)).unwrap();
    assert!(s(&arow["view_html"]).contains("hive-kpis") && arow["view_rev"].as_i64() == Some(1));
    assert!(s(&arow["quote"]).contains("Parallel Deep Review") && s(&arow["quote"]).contains("NEVER run `git push`"));
    let sub = hive.start_direct_session(&json!({"prompt": "Review CSS", "parent_task": aid_t})).unwrap();
    let srow = hive.db.get("select * from tasks where id=?", args!(sub["id"].clone())).unwrap();
    assert_eq!((s(&srow["model"]), s(&srow["effort"])), ("gpt-6.3-astra".into(), "max".into()));
    assert!(s(&srow["nodes"]).contains("mac") && hive.instructions(&srow).contains("mac_shell"));
    let old_ts = crate::db::now() - 600_000;
    hive.db.run("update tasks set status='queued', outcome='', progress='[verifying] ok', updated=? where id=?", args!(old_ts, tid3));
    hive.db.run("update agents set status='idle', task_id=? where id=?", args!(tid3, aid3));
    hive.reconcile_statuses();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid3)).unwrap()["status"]), "idle");
    hive.db.run("update tasks set status='queued', outcome='Verified and finished', updated=? where id=?", args!(old_ts, tid3));
    hive.reconcile_statuses();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid3)).unwrap()["status"]), "done");

    // StreamParser captures Codex collab_agent_tool_call & Claude Agent subagents as structured subagent events,
    // and formats Codex file_change items as readable file actions (never raw JSON).
    let mut sp = runner::StreamParser::default();
    let evs = sp.parse(&json!({"type":"item.completed","item":{"type":"collab_agent_tool_call","tool":"spawn_agent","prompt":"Audit CSS","agents_states":{"th-1":{"status":"running","message":"Checking styles"}}}}));
    assert!(evs.iter().any(|e| matches!(e, runner::Ev::Log("subagent", t) if t.contains("th-1") && t.contains("Checking styles"))));
    let fevs = sp.parse(&json!({"type":"item.completed","item":{"id":"item_112","type":"file_change","status":"completed","changes":[{"kind":"update","path":"/var/lib/hive/work/pnp/lean/PnpLean/PortTour.lean"}]}}));
    assert!(fevs.iter().any(|e| matches!(e, runner::Ev::Log("files", t) if t == "Updated PnpLean/PortTour.lean")), "got: {fevs:?}");
    let cevs = sp.parse(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"tu-9","name":"Agent","input":{"description":"Test reviewer","prompt":"Check tests"}}]}}));
    assert!(cevs.iter().any(|e| matches!(e, runner::Ev::Log("subagent", t) if t.contains("tu-9") && t.contains("Test reviewer"))));

    // Ordinary git push is gated by default in Standard autonomy (configurable in Settings), while force push & outbound messages stay hard-locked in ASK_FIRST.
    let gp = Hive::classify_one_way_door("mac_shell", &json!({"command": "cd /repo && git push origin audit/demo"}));
    assert!(gp.as_ref().is_some_and(|(a, s)| *a == "git_push" && s.contains("origin audit/demo")), "got: {gp:?}");
    assert!(!ops::is_always_allowed(&hive, "mac_shell", "git_push"));
    assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": "git push --dry-run origin main"})), None);
    let fp = Hive::classify_one_way_door("mac_shell", &json!({"command": "git push --force origin main"}));
    assert!(fp.as_ref().is_some_and(|(a, _)| *a == "destructive_shell"), "got: {fp:?}");
    assert!(ops::ASK_FIRST.contains(&"destructive_shell"));
    let em = Hive::classify_one_way_door("mac_shell", &json!({"command": "curl -X POST https://api.resend.com/emails -d '{}'"}));
    assert!(em.as_ref().is_some_and(|(a, _)| *a == "outbound_message"), "got: {em:?}");
    assert!(ops::ASK_FIRST.contains(&"outbound_message"));
    assert!(Hive::classify_one_way_door("send_email", &json!({"to":"a@b.com"})).is_some_and(|(a, _)| a == "outbound_message"));
    assert_eq!(Hive::classify_one_way_door("type_password", &json!({"kind":"login","site":"apple.com","tool":"mac_input"})), None);
    // mac_input(action="authenticate") asks by default (safe default), supports one-click Always allow, and revoking restores prompts.
    let auth_call = json!({"action":"authenticate","app":"Installer","enter":true});
    let auth_err = hive.tool_inner("mac_input", &auth_call, 9, 0).unwrap_err();
    assert!(auth_err.contains("Blocked one-way door") && auth_err.contains("approval=apr-"), "got: {auth_err}");
    let auth_aid = auth_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let auth_dec = ops::decide_approval(&hive, &auth_aid, &json!({"action":"approve","always_allow":true})).unwrap();
    assert_eq!((auth_dec["can_always_allow"].clone(), auth_dec["always_allow_saved"].clone()), (json!(true), json!(true)));
    assert!(ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    let allows = ops::list_objects(&hive, "approval_allow", "", "open", "", 20);
    let allow_id = allows.iter().find(|o| o["title"] == "mac_authenticate").unwrap()["id"].as_i64().unwrap();
    ops::delete_object(&hive, allow_id).unwrap();
    assert!(!ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));

    // Temp-file cleanup & grep commands must NOT trigger approvals; restarting open Hive & publishing podcasts MUST trigger floating approvals.
    assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": "rm -rf /tmp/hive-verify-1325 /tmp/hive-verify-1325.tar.gz"})), None);
    assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": "TMPD=$(mktemp -d) && curl -o \"$HOME/Desktop/x.pkg\" https://x && rm -rf \"$TMPD\""})), None);
    assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": "cd ~/hive && rg -n \"approval|rm -rf|reinstall\" cloud/"})), None);
    assert_eq!(Hive::classify_one_way_door("mac_shell", &json!({"command": "sh automation/desktop/package.sh mac-install --if-closed target/Hive.app /Applications/Hive.app"})), None);
    let restart_gate = Hive::classify_one_way_door("mac_shell", &json!({"command": "sh automation/desktop/package.sh mac-install target/Hive.app /Applications/Hive.app"}));
    assert!(restart_gate.as_ref().is_some_and(|(a, _)| *a == "restart_hive"), "got: {restart_gate:?}");
    assert!(!ops::is_always_allowed(&hive, "mac_shell", "restart_hive") && ops::ASK_FIRST.contains(&"publish_action"));

    // Browser publish click (after browser_read) & explicit request_help(kind='approval') trigger floating approval HUD; 'ignore' dismisses cleanly.
    hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":77}), "Spotify for Creators\nhttps://creators.spotify.com/pod/show/1/wizard\n\nElements:\n[1] tab \"Published\"\n[2] button \"Save draft\"\n[3] button \"Publish\"\n");
    let pub_err = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":77,"i":3}), 9, 1).unwrap_err();
    assert!(pub_err.contains("Blocked one-way door") && pub_err.contains("Publish") && pub_err.contains("creators.spotify.com"), "got: {pub_err}");
    let pub_aid = pub_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let ign = ops::decide_approval(&hive, &pub_aid, &json!({"action":"ignore"})).unwrap();
    assert_eq!(ign["status"], "denied");
    let tab_err = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":77,"i":1}), 9, 1).unwrap_err();
    assert!(!tab_err.contains("Blocked one-way door"), "Published filter tab must not trigger approval: {tab_err}");
    let draft_err = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":77,"i":2}), 9, 1).unwrap_err();
    assert!(!draft_err.contains("Blocked one-way door"), "Save draft button must not trigger approval: {draft_err}");
    let js_err = hive.tool_inner("browser_js", &json!({"browser":"b1","tab":77,"code":"fetch('/api/publish', {method: 'POST'})"}), 9, 1).unwrap_err();
    assert!(js_err.contains("Blocked one-way door"), "JS publish mutation must trigger approval: {js_err}");
    let req_apr = hive.tool_inner("request_help", &json!({"kind":"approval","text":"Publish EP4 on Spotify","target_app":"Safari","target_url":"https://creators.spotify.com/pod/show/1/wizard"}), 9, 1).unwrap();
    assert!(req_apr.as_str().unwrap().contains("Floating approval popup shown"));

    // Rules approval_policies exposes configurable toggles + rejects disabling irreversible safeguards.
    let pols = ops::approval_policies(&hive);
    assert!(pols.iter().any(|p| p["action"] == "mac_authenticate" && p["configurable"] == true));
    assert!(pols.iter().any(|p| p["action"] == "publish_action" && p["configurable"] == false));
    ops::set_approval_policy(&hive, "mac_input", "mac_authenticate", true).unwrap();
    assert!(ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    ops::set_approval_policy(&hive, "mac_input", "mac_authenticate", false).unwrap();
    assert!(!ops::is_always_allowed(&hive, "mac_input", "mac_authenticate"));
    assert!(ops::set_approval_policy(&hive, "browser_click", "publish_action", true).is_err());

    // "Index My Life" auto-attaches paired browser/desktop/phone nodes, publishes an immediate Workspace, and configures continuous delta sync.
    for (nid, kind, name) in [("b1", "browser", "Safari"), ("m1", "mac", "Mac"), ("p1", "phone", "iPhone")] {
        hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values(?,?,?,'','[]',?,'1')", args!(nid, kind, name, now()));
    }
    let pa = hive.start_direct_session(&json!({"personal_audit": {"mode": "full", "focus": "focus on research & classes"}})).unwrap();
    let parow = hive.db.get("select nodes, quote, effort, view_html, view_rev from tasks where id=?", args!(pa["id"].clone())).unwrap();
    let panodes = s(&parow["nodes"]);
    assert!(panodes.contains("browser") && panodes.contains("mac") && panodes.contains("phone") && panodes.contains("vm"), "nodes={panodes}");
    assert!(s(&parow["quote"]).contains("Index My Life") && s(&parow["quote"]).contains("Full index") && !s(&parow["quote"]).contains("Layer 1") && s(&parow["quote"]).contains("NEVER limit yourself to a preset checklist") && s(&parow["quote"]).contains("action_default") && s(&parow["quote"]).contains("STRICTLY READ-ONLY") && s(&parow["quote"]).contains("focus on research & classes"));
    assert!(s(&parow["view_html"]).contains("Full index") && s(&parow["view_html"]).contains("1-sentence delegation") && parow["view_rev"].as_i64() == Some(1));
    assert!(hive.is_goal_task(pa["id"].as_i64().unwrap()), "Index My Life must run in /goal mode");
    let pa_legacy = hive.start_direct_session(&json!({"personal_audit": {"depth": "thorough"}})).unwrap();
    assert!(hive.is_goal_task(pa_legacy["id"].as_i64().unwrap()), "legacy depth param must still map cleanly");
    // Continuous sync: blocked while an Index My Life session is active, and runs an incremental sync once idle + gap/interval due.
    assert!(hive.maybe_run_continuous_index().is_none(), "must not double-spawn while active");
    hive.drop_task(pa["id"].as_i64().unwrap());
    hive.drop_task(pa_legacy["id"].as_i64().unwrap());
    crate::db::manager::save_index_life_config(&hive, &json!({"enabled": true, "cooldown_mins": 20, "last_run_at": now() - 30 * 60_000})).unwrap();
    assert!(hive.maybe_run_continuous_index().is_none(), "must enforce >=360m anti-spam cooldown floor");
    crate::db::manager::save_index_life_config(&hive, &json!({"enabled": true, "cooldown_mins": 360, "last_run_at": now() - 370 * 60_000})).unwrap();
    crate::db::manager::emit_event(&hive, "index_gap", "dining", 0, "Missing usual restaurant orders");
    let delta_tid = hive.maybe_run_continuous_index().expect("gap past 360m cooldown must spawn incremental sync");
    assert!(s(&hive.db.get("select title, quote from tasks where id=?", args!(delta_tid)).unwrap()["quote"]).contains("Incremental sync"));
    hive.db.run("update tasks set status='done', updated=? where id=?", args!(now(), delta_tid));
    // Completing an Index My Life sync itself must NEVER trigger another sync loop on the next tick.
    assert!(hive.maybe_run_continuous_index().is_none(), "completed Index My Life sync must not self-trigger another sync");
    // Pause & Resume: pausing a working task sets it idle without dropping or losing its agent, and resume returns it to working.
    let pr = hive.start_direct_session(&json!({"prompt": "Long computation", "delay_minutes": 60})).unwrap();
    let pr_id = pr["id"].as_i64().unwrap();
    hive.db.run("update tasks set status='working' where id=?", args!(pr_id));
    let pr_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','w','working',1,1)", args!(pr_id));
    hive.db.run("update tasks set agent_id=? where id=?", args!(pr_aid, pr_id));
    hive.pause_task(pr_id).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(pr_id)).unwrap()["status"]), "idle");
    assert_eq!(hive.db.get("select agent_id from tasks where id=?", args!(pr_id)).unwrap()["agent_id"].as_i64(), Some(pr_aid));
    hive.resume_task(pr_id).unwrap();
    assert!(matches!(s(&hive.db.get("select status from tasks where id=?", args!(pr_id)).unwrap()["status"]).as_str(), "working" | "done" | "needs"));
    hive.drop_task(pr_id);
    crate::db::manager::save_index_life_config(&hive, &json!({"enabled": true, "last_run_at": now() - 30 * 3_600_000})).unwrap();
    hive.db.run("update nodes set seen=0", &[]);
    assert!(hive.maybe_run_continuous_index().is_none(), "must not spawn delta sync when all devices are offline");
    // Normal direct sessions also inherit connected device kinds (browser/mac/phone) by default so agents can open & use apps out of the box.
    let ds = hive.start_direct_session(&json!({"prompt": "Check LINE and Safari"})).unwrap();
    let dsnodes = s(&hive.db.get("select nodes from tasks where id=?", args!(ds["id"].clone())).unwrap()["nodes"]);
    assert!(dsnodes.contains("browser") && dsnodes.contains("mac") && dsnodes.contains("phone"), "direct nodes={dsnodes}");
    // External MCP device(action="call") is NOT blocked by require_node even when the external task only listed ["mac"].
    let ext_req = hive.db.run("insert into requests(at,node,agent,text) values(1,'mac','antigravity:s1','hi')", &[]);
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:s1','idle',1,1)", &[]);
    let ext_tid = hive.add_task(ext_req, &json!({"title":"Ext","nodes":["mac"],"mode":"external"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(ext_aid, ext_tid));
    hive.db.run("update nodes set tools='[{\"name\":\"browser_tabs\"}]', seen=0 where id='b1'", &[]);
    let err = hive.call_device_tool("browser_tabs", &json!({}), "antigravity:s1").unwrap_err();
    assert!(err.contains("offline") && !err.contains("not granted node"), "external device call must bypass require_node: {err}");
    // Non-verify typo failure clears on next succeeding command, while verify failure stays sticky until verified.
    hive.record_evidence(91, false, "cat /tmp/missing.", Some("cat /tmp/missing.: No such file".into()));
    hive.record_evidence(91, false, "cat /tmp/real.txt", None);
    assert!(hive.evidence.lock().unwrap().get(&91).unwrap().last_failed.is_none());
    hive.record_evidence(91, false, "cargo test", Some("cargo test: failed".into()));
    hive.record_evidence(91, false, "ls", None);
    assert!(hive.evidence.lock().unwrap().get(&91).unwrap().last_failed.is_some());
    hive.record_evidence(91, false, "cargo test", None);
    assert!(hive.evidence.lock().unwrap().get(&91).unwrap().last_failed.is_none());
    // Persistent scheduled retry recovery: an overdue queued /goal task with structured resume_at auto-resumes on tick().
    let q_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','/goal Solve P vs NP','{\"goal\":true}','direct','')", &[]);
    let q_tid = hive.add_task(q_req, &json!({"title":"/goal Solve P vs NP","quote":"/goal","nodes":["vm"],"status":"queued"}));
    let q_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','PnP','idle',1,1)", args!(q_tid));
    hive.db.run("update tasks set agent_id=?, status='queued', resume_at=1000, need='Auto-retrying in 3m' where id=?", args!(q_aid, q_tid));
    hive.tick();
    let q_after = hive.db.get("select status, resume_at, coalesce(need,'') as need from tasks where id=?", args!(q_tid)).unwrap();
    assert_eq!((s(&q_after["status"]).as_str(), q_after["resume_at"].as_i64()), ("working", Some(0)), "overdue queued /goal task with resume_at must flip to working and clear resume_at on tick()");
    assert!(s(&q_after["need"]).is_empty(), "overdue queued /goal task must clear need on resume");
    // Dropped task must cascade to active child subagents and ignore non-owner revival messages (e.g. late orchestrator replies).
    let d_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','audit','{}','direct','')", &[]);
    let d_parent = hive.add_task(d_req, &json!({"title":"Parent Audit","quote":"audit","nodes":["vm"],"status":"working"}));
    let dc_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','wave',?,'direct','')", args!(json!({"parent_task_id": d_parent}).to_string()));
    let d_child = hive.add_task(dc_req, &json!({"title":"Child Wave","quote":"wave","nodes":["vm"],"status":"working"}));
    let d_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Audit','working',1,1)", args!(d_parent));
    hive.db.run("update tasks set agent_id=? where id=?", args!(d_aid, d_parent));
    hive.drop_task(d_parent);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(d_parent)).unwrap()["status"]), "dropped");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(d_child)).unwrap()["status"]), "dropped", "dropping parent must cascade to active child tasks");
    hive.message_task(d_parent, 0, "Late orchestrator check", "orchestrator").unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(d_parent)).unwrap()["status"]), "dropped", "non-owner messages must never revive a dropped task");
    hive.message_task(d_parent, 0, "Resume it", "owner").unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(d_parent)).unwrap()["status"]), "working", "explicit owner message may still revive a dropped task");
    // Background mac_screenshot must release Mac input lock after the call so it never starves mac_take_over or other agents.
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-bg','mac','Mac','[{\"name\":\"mac_screenshot\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}},\"lock\":\"input\"}]',?)", args!(now()));
    let _ = hive.run_tool("mac_screenshot", &json!({"app":"Photos"}), d_aid, d_parent);
    assert!(!hive.locks.lock().unwrap().contains_key("mac-bg input"), "transient mac_screenshot must release mac input lock after call");
    // Approving a permission card must trigger a reactive inbox wakeup event for external sessions and wake paused workers; external_idle must release Mac input locks.
    let ext_tid = hive.add_task(0, &json!({"title":"Ext approval test","mode":"external","agent":"antigravity:apr-sess"}));
    let ext_aid = hive.db.get("select agent_id from tasks where id=?", args!(ext_tid)).unwrap()["agent_id"].as_i64().unwrap();
    let apr = ops::create_approval(&hive, (ext_tid, ext_aid), ("mac_take_over", "take_over"), ("Need mouse", "5m", "ph-1"), ("", ""));
    ops::decide_approval(&hive, &s(&apr["id"]), &json!({"action":"approve"})).unwrap();
    let inbox = hive.db.all("select text from messages where to_agent=? and kind='inbox' and seen=0", args!(ext_aid));
    assert!(inbox.iter().any(|m| s(&m["text"]).contains("[approval]") && s(&m["text"]).contains("APPROVED")), "decide_approval must trigger reactive inbox event for external session");
    hive.locks.lock().unwrap().insert("mac-bg input".into(), (ext_aid, now() - 500));
    hive.external_idle(ext_aid);
    let hb = hive.wait_until(3000, || hive.db.get("select id from calls where tool='mac_hand_back' and node='mac-bg' and agent_id=?", args!(ext_aid))).expect("external_idle must dispatch mac_hand_back");
    hive.db.run("update calls set status='done', result='{}' where id=?", args!(hb["id"].clone()));
    hive.bump();
    assert!(hive.wait_until(3000, || (!hive.locks.lock().unwrap().contains_key("mac-bg input")).then_some(())).is_some(), "external_idle must release Mac input lock after hand_back");
    // Pending mac_take_over approvals must auto-expire when owner is away (>90s) or when agent goes idle/releases control.
    let stale_apr = ops::create_approval(&hive, (ext_tid, ext_aid), ("mac_take_over", "take_over"), ("Need mouse", "5m", "ph-stale"), ("", ""));
    hive.db.run("update approvals set at=? where id=?", args!(now() - 120_000, stale_apr["id"]));
    assert!(ops::list_approvals(&hive, "pending").iter().all(|a| a["id"] != stale_apr["id"]), "unanswered >90s mac_take_over approval must auto-expire");
    let away_apr = ops::create_approval(&hive, (ext_tid, ext_aid), ("mac_take_over", "take_over"), ("Need mouse again", "5m", "ph-away"), ("", ""));
    hive.external_idle(ext_aid);
    assert!(ops::list_approvals(&hive, "pending").iter().all(|a| a["id"] != away_apr["id"]), "agent going idle/moving on must expire pending mac_take_over approval");
    assert!(hive_protocol::is_noisy_question_title("it's still here and 8080 is not available???"));
    assert_eq!(hive_protocol::derive_session_title("it's still here and 8080 is not available???", "demo_project"), "Demo Project");
    assert_eq!(hive_protocol::derive_session_title("/goal Solve P vs NP (formalized and kernel-verified in Lean 4 on this VM...", "pnp"), "Solve P vs NP");
    assert_eq!(hive_protocol::derive_session_title("focus on computers and with my electronic device...", ""), "Focus on computers and with my electronic device");
    assert_eq!(hive_protocol::derive_session_title("Index My Life", ""), "Index My Life");
    assert!(super::tool_schema::worker(&[]).iter().any(|t| t["name"] == "spawn_subagent"));
    let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','index','{\"folder\":\"/tmp\",\"project\":\"life\"}','direct','')", &[]);
    let p_tid = hive.add_task(p_req, &json!({"title":"Index My Life","quote":"index","project":"life","nodes":["vm","mac"],"provider":"antigravity","model":"gemini-4-neon","effort":"xhigh","status":"working"}));
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','worker','Index','working',1,1)", args!(p_tid));
    hive.db.run("update tasks set agent_id=? where id=?", args!(p_aid, p_tid));
    let sp: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Receipt & Spend Miner","prompt":"Inspect receipts"}), p_aid, p_tid).unwrap())).unwrap();
    let c_tid = sp["task_id"].as_i64().unwrap();
    let crow = hive.db.get("select t.project,t.model,t.effort,r.context from tasks t join requests r on r.id=t.request_id where t.id=?", args!(c_tid)).unwrap();
    assert_eq!((s(&crow["project"]), s(&crow["model"]), s(&crow["effort"])), ("life".into(), "gemini-4-neon".into(), "xhigh".into()));
    assert!(s(&crow["context"]).contains(&format!("\"parent_task_id\":{p_tid}")));
    let gc: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Grandchild","prompt":"Dive deeper"}), p_aid, c_tid).unwrap())).unwrap();
    assert!(hive.tool_inner("spawn_subagent", &json!({"title":"Too Deep","prompt":"Depth 3"}), p_aid, gc["task_id"].as_i64().unwrap()).is_err());
    let c_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','worker','Miner','working',1,1)", args!(c_tid));
    hive.db.run("update tasks set agent_id=? where id=?", args!(c_aid, c_tid));
    assert!(hive.finish(c_aid, c_tid, &json!({"done":true,"outcome":"Indexed 42 recurring defaults"})));
    assert!(hive.db.all("select text from log where task_id=? and who='handoff'", args!(p_tid)).iter().any(|r| s(&r["text"]).contains("Indexed 42 recurring defaults")));
    // Mid-turn Workspace freshness reminder skips tasks with no Workspace, fires only when a live Workspace exists, and resets after task_view.
    hive.evidence.lock().unwrap().entry(p_aid).or_default().calls_since_view = 24;
    let (_, msg_no_view, _) = hive.run_tool("history", &json!({"query":"x","project":"","before":0}), p_aid, p_tid);
    assert!(!msg_no_view.contains("25 tool calls since your last Workspace refresh"), "must not nag agents with no Workspace");
    let _ = hive.tool_inner("ui", &json!({"action":"task_view","html":"<svg><rect width='20' height='20'/></svg><button>ok</button>"}), p_aid, p_tid);
    assert_eq!(hive.evidence.lock().unwrap().get(&p_aid).unwrap().calls_since_view, 0);
    hive.evidence.lock().unwrap().entry(p_aid).or_default().calls_since_view = 24;
    let (_, msg25, _) = hive.run_tool("history", &json!({"query":"x","project":"","before":0}), p_aid, p_tid);
    assert!(msg25.contains("25 tool calls since your last Workspace refresh"));
    // Answering a one-shot clarify decision view auto-clears the ephemeral clarify HTML so dead decision cards never linger.
    let cl_tid = hive.add_task(p_req, &json!({"title":"Pick rollout","quote":"rollout","status":"needs","need":"Pick one"}));
    let _ = crate::db::ops::set_task_view_checked(&hive, cl_tid, r#"<svg><rect width="12" height="12"/></svg><button onclick="hive.action({kind:'clarify',choice:'A'})">A</button>"#, &Value::Null, true);
    assert!(!s(&hive.db.get("select view_html from tasks where id=?", args!(cl_tid)).unwrap()["view_html"]).is_empty());
    let _ = crate::db::approvals::answer_clarification(&hive, cl_tid, &json!({"choice":"A"})).unwrap();
    assert!(s(&hive.db.get("select coalesce(view_html,'') as v from tasks where id=?", args!(cl_tid)).unwrap()["v"]).is_empty(), "clarify-only view_html must auto-clear once answered");
    // API 400 / INVALID_ARGUMENT clears corrupted provider thread and auto-recovers cleanly (up to 2 attempts, then stops).
    let a400_tid = hive.add_task(p_req, &json!({"title":"Subagent 400 recovery","quote":"work","nodes":["vm"]}));
    let a400_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,thread,at,updated) values(?,'antigravity','worker','Sub400','working','corrupt-thr',1,1)", args!(a400_tid));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(a400_aid, a400_tid));
    hive.after_turn(a400_aid, a400_tid, "completed", Some("INVALID_ARGUMENT (code 400): Request contains an invalid argument."));
    assert_ne!(s(&hive.db.get("select coalesce(thread,'') as t from agents where id=?", args!(a400_aid)).unwrap()["t"]), "corrupt-thr", "400 recovery must clear corrupted provider thread");
    assert!(hive.db.all("select text from log where task_id=? and who='hive'", args!(a400_tid)).iter().any(|r| s(&r["text"]).contains("auto-recovering cleanly in a fresh thread")));
    // Direct VM sessions still attach connected browser/mac nodes even when caller passes nodes:["vm"] (#884).
    hive.db.run("insert or replace into nodes(id,kind,name,tools,seen) values('br-1','browser','Safari','[]',?),('mac-1','mac','Mac','[]',?)", args!(crate::db::now(), crate::db::now()));
    let vm_s = hive.start_direct_session(&json!({"prompt":"Download APNs cert","nodes":["vm"]})).unwrap();
    let vm_nodes = s(&hive.db.get("select nodes from tasks where id=?", args!(vm_s["id"].clone())).unwrap()["nodes"]);
    assert!(vm_nodes.contains("browser") && vm_nodes.contains("mac"), "direct vm session must keep browser+mac nodes: {vm_nodes}");
    // Scheduled & write-only delegated tasks (#886) + dependent subagent chaining (depends_on).
    let base_now = 1_800_000_000_000i64;
    assert_eq!(Hive::parse_schedule_ms(&json!("+2h"), base_now), base_now + 7_200_000);
    assert!(Hive::parse_schedule_ms(&json!("2026-12-17T10:00Z"), base_now) > 1_790_000_000_000);
    let sch = hive.start_direct_session(&json!({"title":"Publish club post","prompt":"Post approved club announcement on X","run_at":"+30m","repeat_every_mins":1440,"approved_draft":true})).unwrap();
    let sch_id = sch["id"].as_i64().unwrap();
    assert_eq!((&sch["status"], &sch["approved_draft"], &sch["repeat_every_mins"]), (&json!("queued"), &json!(true), &json!(1440)));
    let sch_row = hive.db.get("select * from tasks where id=?", args!(sch_id)).unwrap();
    assert!(hive.instructions(&sch_row).contains("Write-only delegated execution"));
    hive.db.run("update requests set context=json_set(context,'$.run_at',?) where id=?", args!(crate::db::now() - 1000, sch_row["request_id"].clone()));
    assert_eq!(hive.dispatch_due_scheduled(), 1);
    let dep_sub: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Wave 4 Verifier","prompt":"Verify","depends_on":[sch_id]}), p_aid, p_tid).unwrap())).unwrap();
    assert_eq!(hive.db.get("select depends_on from tasks where id=?", args!(dep_sub["task_id"].clone())).unwrap()["depends_on"], json!(sch_id));
    // Agent schedule_task tool (prompt-driven only, no hardcoded UI): rejects missing future time, queues standalone task when requested.
    assert!(super::tool_schema::worker(&[]).iter().any(|t| t["name"] == "schedule_task"));
    assert!(super::tool_schema::orchestrator().iter().any(|t| t["name"] == "schedule_task"));
    assert!(hive.tool_inner("schedule_task", &json!({"title":"No time","prompt":"Do later"}), p_aid, p_tid).is_err());
    let tool_sch: Value = serde_json::from_str(&s(&hive.tool_inner("schedule_task", &json!({"title":"Remind review","prompt":"Review draft","run_at":"+2h"}), p_aid, p_tid).unwrap())).unwrap();
    let ts_id = tool_sch["task_id"].as_i64().unwrap();
    assert_eq!(tool_sch["status"], json!("queued"));
    assert!(tool_sch["run_at"].as_i64().unwrap_or(0) > crate::db::now());
    let ts_parent = hive.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as p from tasks t join requests r on r.id=t.request_id where t.id=?", args!(ts_id)).unwrap()["p"].as_i64().unwrap();
    assert_eq!(ts_parent, 0, "schedule_task must create a standalone scheduled task independent of parent session");
}

#[test]
fn grant_and_message_race_never_spawns_duplicate_worker_and_gates_outbound_html_preview() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("hive-launch-race-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake-codex.sh");
    let done_log = dir.join("done.log");
    let pid_log = dir.join("pids.log");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ >> \"{}\"\nsleep 0.25\necho $$ >> \"{}\"\ncat <<'JSON'\n{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"{{\\\"done\\\":true,\\\"reply\\\":\\\"Verified cleanly.\\\",\\\"outcome\\\":\\\"Verified single surviving worker with zero duplicate processes.\\\",\\\"why\\\":\\\"\\\",\\\"need\\\":\\\"\\\"}}\"}}}}\nJSON\n",
            pid_log.display(),
            done_log.display()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    let hive = Hive::new(
        Db::open(":memory:"),
        dir.clone(),
        None,
        Engine::Codex { cmd: script.to_string_lossy().into(), env: vec![] },
        "test".into(),
        "http://127.0.0.1:1".into(),
    );
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'mac','','work','{}','planned','')", &[]);
    let tid = hive.add_task(rid, &json!({"title":"Race test","quote":"work","nodes":["vm"],"provider":""}));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Race','working',1,1)", args!(tid));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(aid, tid));

    // Fire rapid overlapping grant + message calls concurrently (the exact orchestrator race).
    let mut handles = Vec::new();
    for i in 0..4 {
        let h = hive.clone();
        handles.push(std::thread::spawn(move || {
            if i % 2 == 0 {
                let _ = h.run_orchestrator_tool("manage_worker", &json!({"action":"grant","task":tid,"nodes":["mac","hive"]}));
            } else {
                let _ = h.message_task(tid, 0, &format!("Follow-up {i}"), "orchestrator");
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    // Wait until the single surviving worker completes and clears `running`.
    assert!(
        hive.wait_until(4000, || hive.running.lock().unwrap().is_empty().then_some(())).is_some(),
        "surviving worker did not finish and clear running slot"
    );
    std::thread::sleep(std::time::Duration::from_millis(320));
    let finished: Vec<String> = std::fs::read_to_string(&done_log)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    assert_eq!(finished.len(), 1, "expected exactly 1 surviving worker completion, got {finished:?}");
    // Verify browser_js /announce is blocked with cached tab URL context and request_help(kind='approval') stores preview_html.
    hive.ui_elements.lock().unwrap().insert(
        "browser:br-1:587731".into(),
        ("https://hub.example.org/meetings/122".into(), "Weekly Team Sync — Email everyone".into(), Default::default()),
    );
    let blk = hive.tool_inner("browser_js", &json!({"browser":"br-1","tab":587731,"code":"fetch('/meetings/122?/announce',{method:'POST',body:new FormData()})"}), aid, tid).unwrap_err();
    assert!(blk.contains("Blocked one-way door") && blk.contains("hub.example.org"), "got: {blk}");
    let help = hive.tool_inner("request_help", &json!({"kind":"approval","text":"Send announcement email to 82 members","preview":"To: All 82 Hub members\nSubject: Weekly Team Sync","preview_html":"<h1>Weekly Team Sync</h1><p>Dec 27</p>","target_app":"Safari","target_url":"https://hub.example.org/meetings/122"}), aid, tid).unwrap();
    assert!(s(&help).contains("Floating approval popup shown"));
    let pending = ops::list_approvals(&hive, "pending");
    assert!(pending.iter().any(|a| s(&a["preview_html"]).contains("<h1>Weekly Team Sync</h1>")), "missing preview_html in {pending:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn direct_exec_approval_runs_bound_script_without_waking_agent() {
    let hive = mk(None);
    hive.db.run(
        "insert into nodes(id,kind,name,notes,tools,seen,version) values('mac-direct','mac','Mac','','[{\"name\":\"mac_shell\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}}}]',?,'1')",
        args!(now()),
    );
    let tid = hive.add_task(0, &json!({"title":"Reinstall Hive","mode":"external","agent":"antigravity:direct-sess"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();

    // 1. Standalone restart_hive script executes immediately on Approve once without sending a new prompt to the agent.
    let cmd = "cd ~/hive && HIVE_APPROVE_RESTART=1 sh automation/desktop/package.sh mac-install target/Hive.app /Applications/Hive.app";
    let err = hive.tool_inner("mac_shell", &json!({"command": cmd, "timeout": 60}), aid, tid).unwrap_err();
    assert!(err.contains("Blocked one-way door") && err.contains("execute this exact command directly"), "got: {err}");
    let apr_id = err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let pending = ops::list_approvals(&hive, "pending");
    let item = pending.iter().find(|a| a["id"] == apr_id).expect("pending approval");
    assert_eq!((item["direct_exec"].clone(), item["direct_exec_silent"].clone()), (json!(true), json!(true)));
    assert!(item.get("exec_json").is_none(), "exec_json must not leak on list_approvals");

    let dec = ops::decide_approval(&hive, &apr_id, &json!({"action":"approve"})).unwrap();
    assert_eq!((dec["status"].clone(), dec["direct_exec"].clone(), dec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(true)));
    // Wait for background direct execution to dispatch mac_shell directly to the Mac node.
    let call = hive.wait_until(3000, || {
        hive.db.get("select id, args from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("direct approval must dispatch mac_shell call immediately");
    let call_args: Value = serde_json::from_str(&s(&call["args"])).unwrap_or(json!({}));
    assert_eq!(s(&call_args["command"]), cmd);
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"Installed notarized /Applications/Hive.app"}).to_string(), call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from log where task_id=? and who='hive' and text like '%Direct approval completed%' and text like '%Installed notarized /Applications/Hive.app%'", args!(tid))
        }).is_some(),
        "direct execution result must be logged to task"
    );
    let inbox = hive.db.all("select text from messages where to_agent=? and kind='inbox'", args!(aid));
    assert!(inbox.is_empty(), "silent direct script approval must NOT wake agent with a redundant prompt, got: {inbox:?}");
    assert!(!ops::consume_approval(&hive, &apr_id, tid, &Hive::one_way_hash("mac_shell", &json!({"command": cmd, "timeout": 60}))), "direct-executed approval cannot be replayed");

    // 2. Non-silent mid-task shell script still executes directly on click, then informs agent of the completed result (no re-run needed).
    let rm_cmd = "rm -rf ~/old-build";
    let rm_err = hive.tool_inner("mac_shell", &json!({"command": rm_cmd, "timeout": 30}), aid, tid).unwrap_err();
    let rm_apr = rm_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let rm_dec = ops::decide_approval(&hive, &rm_apr, &json!({"action":"approve"})).unwrap();
    assert_eq!((rm_dec["status"].clone(), rm_dec["direct_exec"].clone(), rm_dec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(false)));
    let rm_call = hive.wait_until(3000, || {
        hive.db.get("select id, args from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("mid-task shell approval must dispatch mac_shell directly");
    assert_eq!(s(&serde_json::from_str::<Value>(&s(&rm_call["args"])).unwrap_or(json!({}))["command"]), rm_cmd);
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":"exit 0"}).to_string(), rm_call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from messages where to_agent=? and kind='inbox' and text like '%already executed it directly%'", args!(aid))
        }).is_some(),
        "non-silent direct exec must inform agent of already-executed output"
    );

    // 3. Failed silent direct script DOES wake agent with the failure output so errors are never swallowed.
    let fail_cmd = "cd ~/hive && HIVE_APPROVE_RESTART=1 sh automation/desktop/package.sh mac-install target/Missing.app /Applications/Hive.app";
    let fail_err = hive.tool_inner("mac_shell", &json!({"command": fail_cmd, "timeout": 30}), aid, tid).unwrap_err();
    let fail_apr = fail_err.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    ops::decide_approval(&hive, &fail_apr, &json!({"action":"approve"})).unwrap();
    let fail_call = hive.wait_until(3000, || {
        hive.db.get("select id from calls where node='mac-direct' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])
    }).expect("failed direct approval must dispatch call");
    hive.db.run("update calls set status='done', result=? where id=?", args!(json!({"error":"Missing bundle: target/Missing.app"}).to_string(), fail_call["id"].clone()));
    hive.bump();
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select id from messages where to_agent=? and kind='inbox' and text like '%ran it directly, but it failed%'", args!(aid))
        }).is_some(),
        "failed silent direct exec must notify agent so recovery can happen"
    );

    // 4. Owner Workspace edits survive agent task_view refreshes and double-quoted numeric keys are auto-repaired.
    let wt = hive.add_task(0, &json!({"title":"Wellness Grant","quote":"grant","nodes":["vm"]}));
    ops::set_task_view(&hive, wt, "<div>v1</div>", &json!({"answers":{"3982":"Initial","3997":"Old"}})).unwrap();
    ops::task_state(&hive, wt, &json!({"answers":{"3997":"Owner wrote this essay","3998":"Second essay"}})).unwrap();
    // Agent refreshes HTML and passes corrupted double-quoted numeric keys + stale answers: owner edits MUST win!
    ops::set_task_view(&hive, wt, "<div>v2 taller</div>", &json!({"answers":{"\"3982\"":"Initial","\"3997\"":"Stale agent copy"}})).unwrap();
    let st: Value = serde_json::from_str(&s(&hive.db.get("select view_state from tasks where id=?", args!(wt)).unwrap()["view_state"])).unwrap();
    assert_eq!(st["answers"]["3982"], "Initial", "double-quoted numeric key must be unwrapped");
    assert_eq!(st["answers"]["3997"], "Owner wrote this essay", "owner edit must never be overwritten by agent task_view");
    assert_eq!(st["answers"]["3998"], "Second essay", "new owner key must survive agent task_view");
    assert!(st["answers"].get("\"3982\"").is_none());

    // 5. Permission-gated rename_session shows old -> new and executes silently on Approve once; derive_session_title strips dictation fillers.
    assert_eq!(hive_protocol::derive_session_title("Just for these things like repair agent to Demo Music", ""), "Repair agent to Demo Music");
    assert_eq!(hive_protocol::derive_session_title("Also, can you fix the photo drag bug in chat?", ""), "Fix the photo drag bug in chat");
    let rt = hive.add_task(0, &json!({"title":"Life Coach Lookup: club_campus","mode":"external","agent":"antigravity:rename-sess"}));
    let raid = hive.db.get("select agent_id from tasks where id=?", args!(rt)).unwrap()["agent_id"].as_i64().unwrap();
    let rerr = hive.tool_inner("rename_session", &json!({"title":"Wellness Grant Editor","reason":"Session pivoted from lookup to full grant application"}), raid, rt).unwrap_err();
    assert!(rerr.contains("Life Coach Lookup: club_campus") && rerr.contains("Wellness Grant Editor"), "got: {rerr}");
    let rapr = rerr.split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    let rdec = ops::decide_approval(&hive, &rapr, &json!({"action":"approve"})).unwrap();
    assert_eq!((rdec["status"].clone(), rdec["direct_exec"].clone(), rdec["direct_exec_silent"].clone()), (json!("used"), json!(true), json!(true)));
    assert!(
        hive.wait_until(3000, || {
            hive.db.get("select title from tasks where id=? and title='Wellness Grant Editor'", args!(rt))
        }).is_some(),
        "approved rename_session must update task title directly"
    );
    assert!(hive.db.all("select id from messages where to_agent=? and kind='inbox'", args!(raid)).is_empty(), "approved rename_session must not wake agent");

    // 6. Workers can bind a created/active folder as the session's project workspace via set_project_workspace without manual owner folder picking.
    let wt = hive.add_task(0, &json!({"title":"Sample desktop utility","mode":"direct"}));
    let waid = hive.db.get("select agent_id from tasks where id=?", args!(wt)).unwrap()["agent_id"].as_i64().unwrap_or(0);
    let wres = hive.tool_inner("set_project_workspace", &json!({"path":"/Users/you/demo-app","title":"Demo App","node":"mac","summary":"Desktop utility"}), waid, wt).unwrap();
    let wj: Value = serde_json::from_str(wres.as_str().unwrap()).unwrap();
    assert_eq!((wj["ok"].clone(), wj["project"].clone(), wj["title"].clone(), wj["path"].clone()), (json!(true), json!("demo-app"), json!("Demo App"), json!("/Users/you/demo-app")));
    let trow = hive.db.get("select project from tasks where id=?", args!(wt)).unwrap();
    assert_eq!(trow["project"], "demo-app");
    let prow = hive.db.get("select slug, title, path, node from projects where slug='demo-app'", &[]).unwrap();
    assert_eq!((prow["title"].clone(), prow["path"].clone(), prow["node"].clone()), (json!("Demo App"), json!("/Users/you/demo-app"), json!("mac")));

    // 7. Initial session naming refines raw spoken prompt fragments once via report_progress without allowing silent renames afterward; negative guardrails inject on start and resumed follow-ups.
    assert_eq!(
        hive_protocol::derive_session_title("I need to be able to um like send the same announcement to Discord", ""),
        "Send the same announcement to Discord"
    );
    let spoken = hive.start_direct_session(&json!({"prompt":"I need to be able to um like send the same announcement to our email group","node":"mac"})).unwrap();
    let stid = spoken["id"].as_i64().unwrap();
    let said = hive.db.get("select agent_id from tasks where id=?", args!(stid)).unwrap()["agent_id"].as_i64().unwrap_or(0);
    let _ = hive.tool_inner("report_progress", &json!({"phase":"plan","summary":"Reviewing announcement","session_title":"Team Announcement Email"}), said, stid).unwrap();
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(stid)).unwrap()["title"]), "Team Announcement Email");
    // Second silent session_title attempt must be ignored once refined (later pivots must use approval-gated rename_session).
    let _ = hive.tool_inner("report_progress", &json!({"phase":"working","summary":"Continuing","session_title":"Silent Overwrite Attempt"}), said, stid).unwrap();
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(stid)).unwrap()["title"]), "Team Announcement Email");
    // Strict prohibition rule is stored as negative_guardrail, injected into task instructions AND into resumed follow-up turns missing it.
    let no_write = ops::add_rule(&hive, "For any communication on the owner's behalf, give feedback only. Never compose or rewrite even one sentence in emails or announcements.", "never write a single sentence for me", "").unwrap();
    assert_eq!(s(&hive.db.get("select enforcement_mode from rules where id=?", args!(no_write)).unwrap()["enforcement_mode"]), "negative_guardrail");
    let stask = hive.db.get("select * from tasks where id=?", args!(stid)).unwrap();

    // 8. Approving an outbound preview grants a short-lived task+host execution token so subsequent Send clicks on the same site do not double-gate, while other hosts/tasks remain gated.
    let portal_tid = hive.add_task(0, &json!({"title":"Portal Message","nodes":["browser"]}));
    let portal_aid = hive.db.get("select agent_id from tasks where id=?", args!(portal_tid)).unwrap()["agent_id"].as_i64().unwrap_or(1);
    let portal_req = hive.tool_inner("request_help", &json!({
        "kind": "approval",
        "text": "Send 2 portal messages",
        "preview": "To: Dr. Smith\nSubject: Refill\nBody: Hi, checking in.",
        "target_app": "Safari",
        "target_url": "https://portal.example.edu/messages/compose"
    }), portal_aid, portal_tid).unwrap();
    let portal_apr_id = s(&portal_req).split("approval=").nth(1).unwrap().split(']').next().unwrap().to_string();
    assert!(!hive.has_recent_outbound_grant(portal_tid, "Safari", "https://portal.example.edu/messages/compose"), "pending approval must NOT grant outbound execution");
    ops::decide_approval(&hive, &portal_apr_id, &json!({"action":"approve"})).unwrap();
    assert!(hive.has_recent_outbound_grant(portal_tid, "Safari", "https://portal.example.edu/messages/reply/2"), "same task + same host must be covered by outbound execution grant");
    assert!(!hive.has_recent_outbound_grant(portal_tid, "Safari", "https://creators.spotify.com/pod/1"), "different host must still require approval");
    assert!(!hive.has_recent_outbound_grant(stid, "Safari", "https://portal.example.edu/messages/compose"), "different task must still require approval");
    hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":88}), "Portal\nhttps://portal.example.edu/messages/compose\nBody text\nElements:\n[5] button \"Send\"\n");
    // Must pass one-way-door guard cleanly (only failing at missing browser node, NOT 'Blocked one-way door').
    let click_res = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":88,"i":5}), portal_aid, portal_tid);
    assert!(click_res.as_ref().err().is_none_or(|e| !e.contains("Blocked one-way door")), "approved outbound preview must prevent double-gating on same-host Send click: {click_res:?}");
    let inst = hive.instructions(&stask);
    assert!(inst.contains(&format!("- R{no_write} ")), "instructions must include negative guardrail R{no_write}");
    let followup_injected = hive.with_followup_rules(&stask, "Old system prompt without communication rule", "let me edit in workspace and suggest email newsletter formatting");
    assert!(followup_injected.contains(&format!("- R{no_write} ")), "resumed follow-up turn must inject missing negative guardrail: {followup_injected}");
    let followup_already = hive.with_followup_rules(&stask, &inst, "continue");
    assert_eq!(followup_already, "continue", "resumed turn must not duplicate rules already present in session input");

    // 9. Browser screenshot refusal recovered by browser_js/browser_read clears last_failed; get_rules works on native workers;
    //    Antigravity invoke_subagent emits subagent logs; bidirectional folder matching loads child-folder rules; Manager handles JSON-string data/draft.
    hive.record_evidence(portal_aid, false, "", Some("browser_screenshot: This window is fullscreen in another Space.".into()));
    assert!(hive.evidence.lock().unwrap().get(&portal_aid).unwrap().last_failed.is_some());
    hive.record_evidence(portal_aid, false, "browser_js", None);
    assert!(hive.evidence.lock().unwrap().get(&portal_aid).unwrap().last_failed.is_none(), "browser_js must clear fullscreen browser_screenshot failure");

    let got_rules = hive.tool_inner("get_rules", &json!({"query":"never compose"}), said, stid).unwrap();
    assert!(s(&got_rules).contains(&format!("R{no_write}")), "native worker get_rules must return matching active rules: {got_rules}");

    let mut sp = runner::StreamParser::default();
    let agy_evs = sp.parse(&json!({
        "event": "step_update",
        "step_update": {
            "state": "RUNNING",
            "step_type": "invoke_subagent",
            "arguments": {"Role": "UX Auditor", "Prompt": "Inspect all surfaces"},
            "result": {"conversation_id": "conv-sub-42"}
        }
    }));
    assert!(agy_evs.iter().any(|e| matches!(e, runner::Ev::Log("subagent", t) if t.contains("conv-sub-42") && t.contains("UX Auditor"))), "Antigravity invoke_subagent must emit subagent log: {agy_evs:?}");

    assert!(hive_protocol::folder_matches("/Users/you/workspace", "/Users/you/workspace/sub"), "repo root must match child-folder rules");
    assert!(!hive_protocol::folder_matches("/Users/you/workspace", "/Users/you/other"), "sibling folders must stay isolated");

    let mgr_applied = crate::db::manager::apply_manager_plan(&hive, &json!({
        "synthesize_memories": [], "archive_memory": [], "consolidate_objects": [], "retire_dup_rules": [], "decisions": [], "advisories": [], "index_gaps": [],
        "upsert_action_defaults": [{"domain":"travel","title":"String JSON default","data":"{\"seat\":\"window\"}","reason":"strict schema test","confidence":0.95}],
        "propose_opportunities": [{"domain":"club","title":"Ignored opportunity","action_kind":"note","priority":50,"rationale":"test","why_now":"now","draft":"{\"body\":\"hello\"}","confidence":0.92}],
        "compiled_personal_brief": ""
    }));
    assert_eq!((mgr_applied["upserted_defaults"].as_u64(), hive.db.get("select count(*) as n from objects where kind='opportunity'", &[]).unwrap()["n"].as_i64()), (Some(1), Some(0)));

    // 10. Read-only task (edited == false) in a dirty bloated git repo must NOT be blocked by bloat_report_from / diff_needs_review_from.
    let dirty_dir = std::env::temp_dir().join(format!("hive-readonly-dirty-{}", now()));
    std::fs::create_dir_all(&dirty_dir).unwrap();
    let git_in = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&dirty_dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    };
    git_in(&["init", "-q"]);
    git_in(&["config", "user.email", "test@example.com"]);
    git_in(&["config", "user.name", "Test"]);
    std::fs::write(dirty_dir.join("base.txt"), "hello\n").unwrap();
    git_in(&["add", "base.txt"]);
    git_in(&["commit", "-q", "-m", "init"]);
    // Create a massive pre-existing uncommitted diff from another concurrent worker (well past bloat threshold).
    let huge = (0..1200).map(|i| format!("pub fn line_{i}() -> i32 {{ {i} }}\n")).collect::<String>();
    std::fs::write(dirty_dir.join("concurrent_worker.rs"), huge).unwrap();
    git_in(&["add", "concurrent_worker.rs"]);
    let ro_req = hive.db.run("insert into requests(text, node, context, status, at) values('Audit codebase','mac',?,'done',?)",
        args!(json!({"folder": dirty_dir.to_string_lossy()}).to_string(), now()));
    let ro_tid = hive.add_task(ro_req, &json!({"title":"Read-only audit","quote":"Audit codebase","nodes":["vm"]}));
    let ro_aid = 999i64;
    {
        let mut ev = hive.evidence.lock().unwrap();
        let e = ev.entry(ro_aid).or_default();
        e.had_baseline_diff = true;
        e.ever_edited = false;
        e.edited = false;
    }
    let gate_res = hive.check_completion_gates(ro_aid, ro_tid, &json!({"done": true, "outcome": "Completed read-only audit with zero edits."}));
    std::fs::remove_dir_all(&dirty_dir).ok();
    assert!(gate_res.is_ok(), "read-only task (edited=false) in dirty repo must not be blocked by anti-bloat/diff gates: {gate_res:?}");

    // 11. Native worker add_tasks/end_tasks/add_rule schema + checklist parity + completion gate + untruncated long owner messages.
    let wnames: Vec<String> = super::tool_schema::worker(&[]).into_iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    for ok_n in ["add_tasks", "end_tasks", "add_rule", "handoff"] { assert!(wnames.iter().any(|n| n == ok_n), "missing {ok_n}"); }
    for old_n in ["add_task", "end_task", "rule", "hand_off"] { assert!(!wnames.iter().any(|n| n == old_n), "stale {old_n}"); }
    let nt_req = hive.db.run("insert into requests(text, node, context, status, at) values('Multi-ask prompt','mac','{}','done',?)", args!(now()));
    let nt_tid = hive.add_task(nt_req, &json!({"title":"Session root","quote":"Multi-ask prompt","nodes":["vm"],"mode":"direct"}));
    let nt_aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(nt_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(nt_aid, nt_tid));
    assert!(hive.tool_inner("add_rule", &json!({"text":"Use canonical names","quote":"clean names","scope":""}), nt_aid, nt_tid).unwrap().as_str().unwrap().starts_with("Saved as R"));
    for dead in ["add_task", "end_task", "rule"] { assert!(hive.tool_inner(dead, &json!({}), nt_aid, nt_tid).is_err(), "legacy {dead} must fail"); }
    let added_raw = hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Fix Tasks panel","quote":"fix tasks"},{"title":"Fix dropdowns","quote":"no default dropdown","after":0}]}), nt_aid, nt_tid).unwrap();
    let added: Value = serde_json::from_str(&s(&added_raw)).unwrap();
    let (c1, c2) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap());
    assert!(c1 > 0 && c2 > 0 && c1 != c2 && added["tasks"][0]["status"] == "working" && added["tasks"][1]["status"] == "open" && added["tasks"][1]["depends_on"] == json!([c1]));
    let blocked = hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Trying to finish early."}));
    assert!(blocked.is_err() && blocked.unwrap_err().0 == "unfinished session tasks");
    hive.tool_inner("end_tasks", &json!({"task":c1,"done":true,"outcome":"Tasks panel fixed"}), nt_aid, nt_tid).unwrap();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"], "working");
    hive.tool_inner("end_tasks", &json!({"task":c2,"done":true,"outcome":"Dropdowns fixed"}), nt_aid, nt_tid).unwrap();
    assert!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "All tracked tasks verified."})).is_ok());
    let long_tail = "TAIL_SENTINEL_25000_CHARS";
    hive.log(nt_aid, nt_tid, nt_req, "owner", &format!("{}{}", "a".repeat(24_500), long_tail));
    let nt_row = hive.db.get("select * from tasks where id=?", args!(nt_tid)).unwrap();
    assert!(hive.instructions(&nt_row).contains(long_tail), "long owner follow-up (>20k chars) must never be truncated");
    // 12. Immediate add_tasks enforcement on native workers: blocks non-meta tools & done=true until add_tasks runs.
    assert_eq!(super::gates::extract_substantive_owner_prompt("Message from owner: Fix left sidebar", true), Some("Fix left sidebar".into()));
    for skip in ["You are a Hive worker executing one scoped task.", "Message from orchestrator: Check-in", "Approved & running apr-123: Run on Mac"] { assert_eq!(super::gates::extract_substantive_owner_prompt(skip, true), None); }
    assert_eq!(super::gates::extract_substantive_owner_prompt("work", false), None);
    hive.evidence.lock().unwrap().entry(nt_aid).or_default().needs_add_task = Some("Fix left sidebar".into());
    let blocked_tool = hive.tool_inner("spawn_subagent", &json!({"title":"x","prompt":"y"}), nt_aid, nt_tid).unwrap_err();
    assert!(blocked_tool.contains("add_tasks"), "expected add_tasks gate before non-meta tool, got: {blocked_tool}");
    assert_eq!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Done without tracking."})).unwrap_err().0, "done:true untracked prompt");
    let rec_raw = hive.tool_inner("add_tasks", &json!({"title":"Fix left sidebar","quote":"Fix left sidebar"}), nt_aid, nt_tid).unwrap();
    let rec_id = serde_json::from_str::<Value>(&s(&rec_raw)).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    assert!(hive.evidence.lock().unwrap().get(&nt_aid).and_then(|e| e.needs_add_task.as_ref()).is_none(), "add_tasks must clear needs_add_task");
    hive.tool_inner("end_tasks", &json!({"task":rec_id,"done":true,"outcome":"Left sidebar fixed."}), nt_aid, nt_tid).unwrap();
    assert!(hive.check_completion_gates(nt_aid, nt_tid, &json!({"done": true, "outcome": "Left sidebar fixed."})).is_ok());
}
