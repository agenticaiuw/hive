//! Unit tests for recycled outcome images, compiled prose rules, and remote checkpoint guards.
use super::super::{Engine, Hive};
use crate::{args, db::Db};
use hive_protocol::str_val as s;
use serde_json::json;

#[test]
fn blocks_recycled_api_files_across_project_with_safe_exemptions_and_alignment_guidance() {
    let state = std::env::temp_dir().join(format!("hive-recycled-srv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let seed_file = |name: &str| -> i64 {
        let fid = hive.db.run("insert into files(at,name,node) values(1,?,'vm')", args!(name));
        std::fs::write(state.join("files").join(format!("{fid}-{name}")), b"\x89PNG\r\n\x1a\n").unwrap();
        fid
    };
    let (f1, f2, f_own, f10) = (seed_file("shot1.png"), seed_file("shot2.png"), seed_file("owner_ref.png"), {
        for _ in 0..7 { seed_file("pad.png"); }
        seed_file("shot10.png")
    });
    let req = hive.db.run("insert into requests(text,node,context,status,at) values('UI checks','mac',?,'done',1)", args!(json!({"project":"alpha","folder":state.to_string_lossy()}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
    let mk_t = |proj: &str, title: &str, quote: &str, status: &str| {
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,?,?,?,?,?,'checklist',1,1)", args!(req, proj, title, quote, status, aid))
    };
    let t1 = mk_t("alpha", "Fix header", "fix header", "done");
    hive.db.run("update tasks set outcome=? where id=?", args!(format!("Fixed header.\n![Header](/api/files/{f1})"), t1));
    let t2 = mk_t("alpha", "Fix footer", "fix footer", "working");
    assert!(hive.tool_inner("end_tasks", &json!({"task": t2, "done": true, "outcome": format!("Fixed footer.\n![Footer](/api/files/{f1})")}), aid, t1).unwrap_err().contains("Recycled screenshot blocked:"));
    assert_eq!(hive.check_completion_gates(aid, t2, &json!({"done": true, "outcome": format!("Fixed.\n![F](/api/files/{f1})")})).unwrap_err().0, "recycled outcome image");
    assert!(hive.tool_inner("end_tasks", &json!({"task": t2, "done": true, "outcome": format!("Fixed footer.\n![Footer](/api/files/{f10})")}), aid, t1).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": t1, "done": true, "outcome": format!("Fixed header.\n![Header](/api/files/{f1})")}), aid, t1).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": t1, "done": true, "outcome": format!("Updated header.\n![Header](/api/files/{f1})")}), aid, t1).unwrap_err().contains("already done and immutable"));
    let t_beta = mk_t("beta", "Fix beta header", "fix", "working");
    assert!(hive.tool_inner("end_tasks", &json!({"task": t_beta, "done": true, "outcome": format!("Fixed beta.\n![B](/api/files/{f1})")}), aid, t1).is_ok());
    let (t_ba, t_ba_bad) = (mk_t("alpha", "Before and after navbar polish", "polish navbar", "working"), mk_t("alpha", "Before and after card polish", "polish card", "working"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": t_ba, "done": true, "outcome": format!("Comparison:\n![Before](/api/files/{f1})\n![After](/api/files/{f2})")}), aid, t1).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": t_ba_bad, "done": true, "outcome": format!("Comparison:\n![Before](/api/files/{f1})\n![After](/api/files/{f10})")}), aid, t1).is_err());
    hive.db.run("update tasks set status='done' where id=?", args!(t_ba_bad));
    hive.db.run("insert into log(task_id,who,text,at) values(?,'owner',?,1)", args!(t1, format!("Ref screenshot /api/files/{f_own}")));
    let (to1, to2) = (mk_t("alpha", "Owner ref 1", "check", "working"), mk_t("alpha", "Owner ref 2", "check", "working"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": to1, "done": true, "outcome": format!("Checked ![Ref](/api/files/{f_own})")}), aid, t1).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": to2, "done": true, "outcome": format!("Verified ![Ref](/api/files/{f_own})")}), aid, t1).is_ok());
    let t_vis = mk_t("alpha", "Capture screenshot of sidebar", "capture screenshot of sidebar", "working");
    let (_, align_err) = hive.check_completion_gates(aid, t_vis, &json!({"done": true, "outcome": "Updated sidebar layout."})).unwrap_err();
    assert!(align_err.contains("NEVER recycle a screenshot from another task"), "got: {align_err}");
    assert!(hive.check_compiled_prose_rules(t_vis, "Completed at 10:09 UTC.").is_ok());
    hive.db.run("insert into rules(scope,text,active,at) values('','Never report timestamps in UTC; always use the owner device local timezone.',1,1)", &[]);
    assert!(hive.check_compiled_prose_rules(t_vis, "Completed at 10:09 UTC.").unwrap_err().0 == "raw utc timestamp" && hive.check_compiled_prose_rules(t_vis, "Completed at 4:09 AM CST (`10:09 UTC` in log).").is_ok());
    let r_req = hive.db.run("insert into requests(text,node,context,status,at) values('Fix remote repo','vm',?,'done',1)", args!(json!({"project":"demo-app","folder":"/Users/you/demo-app","edit_on_device":"mac"}).to_string()));
    let r_tid = hive.add_task(r_req, &json!({"title":"Remote fix","quote":"Fix remote repo","nodes":["vm","mac"],"mode":"direct"}));
    let r_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Remote','working',1,1)", args!(r_tid));
    hive.db.run("update tasks set agent_id=? where id=?", args!(r_aid, r_tid));
    hive.log(r_aid, r_tid, 0, "tool-item", &json!({"tool":"mac_put_file","status":"completed","arguments":{"path":"/Users/you/demo-app/src/app.ts"}}).to_string());
    let (r_tag, r_msg) = hive.check_completion_gates(r_aid, r_tid, &json!({"done":true,"outcome":"Updated remote app."})).unwrap_err();
    assert!(r_tag == "remote workspace commit" && r_msg.contains("git -C \"/Users/you/demo-app\"") && r_msg.contains("mac_shell"), "got: {r_tag} {r_msg}");
    let mut ck_entry = json!({"id": r_tid, "status": "done"});
    hive.attach_checkpoint_reminder(r_aid, r_tid, &mut ck_entry);
    assert!(s(&ck_entry["commit_reminder"]).contains("git -C \"/Users/you/demo-app\""));
    hive.db.run("delete from log where who='hint' and text='remote workspace commit'", &[]);
    hive.log(r_aid, r_tid, 0, "tool-item", &json!({"tool":"mac_shell","status":"completed","arguments":{"command":"git -C /Users/you/demo-app add src/app.ts && git -C /Users/you/demo-app commit -m 'checkpoint'"}}).to_string());
    assert!(hive.check_completion_gates(r_aid, r_tid, &json!({"done":true,"outcome":"Updated and committed remote app."})).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn completion_gate_before_after_policy_allows_pure_backend_python_and_blocks_ui_without_shots() {
    let state = std::env::temp_dir().join(format!("hive-ba-gate-srv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.db.run(
        "insert into rules(scope,text,verifier_kind,active,at) values('','Always attach Before and After screenshots for UI changes.','require_before_after_screenshots',1,1)",
        &[],
    );
    let seed_file = |name: &str| -> i64 {
        let fid = hive.db.run("insert into files(at,name,node) values(1,?,'vm')", args!(name));
        std::fs::write(state.join("files").join(format!("{fid}-{name}")), b"\x89PNG\r\n\x1a\n").unwrap();
        fid
    };
    let (f_before, f_after) = (seed_file("before.png"), seed_file("after.png"));
    let req = hive.db.run("insert into requests(text,node,context,status,at) values('Tasks','mac',?,'done',1)", args!(json!({"project":"demo","folder":state.to_string_lossy()}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
    let mk_t = |title: &str, quote: &str| {
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'demo',?,?,'working',?,'checklist',1,1)", args!(req, title, quote, aid))
    };

    // Pure Python backend task mentioning "Do NOT touch any frontend files", "before/after IPA table",
    // and "4 screenshot utterances" must NOT be blocked by the Before & After screenshot policy.
    let py_t = mk_t(
        "Pure Python string/IPA code fix + single-threaded unittest ONLY",
        "Pure Python string/IPA code fix + single-threaded unittest ONLY! Do NOT touch any frontend files. Fix the 4 screenshot utterances and include a before/after IPA table.",
    );
    let py_out = "Fixed IPA mapping in `mapper.py` and verified all 4 utterances via unittest.\n\n| Utterance | Before | After |\n|---|---|---|\n| sample_1 | /a/ | /b/ |";
    assert!(hive.check_completion_gates(aid, py_t, &json!({"done": true, "outcome": py_out})).is_ok());
    hive.db.run("update tasks set status='done' where id=?", args!(py_t));

    // Genuine UI task under the same active policy MUST still reject without 2 distinct Before & After screenshots.
    let ui_t = mk_t("Fix modal button CSS layout", "Adjust modal button spacing and attach before/after screenshots.");
    let (tag, msg) = hive.check_completion_gates(aid, ui_t, &json!({"done": true, "outcome": "Before -> After: tightened button padding from 16px to 8px."})).unwrap_err();
    assert_eq!(tag, "task outcome alignment");
    assert!(msg.contains("Before & After visual proof required"), "got: {msg}");
    assert!(hive.check_completion_gates(aid, ui_t, &json!({"done": true, "outcome": format!("Tightened button padding.\n\n![Before](/api/files/{f_before})\n![After](/api/files/{f_after})")})).is_ok());
    hive.db.run("update tasks set status='done' where id=?", args!(ui_t));

    // Ground-truth edited UI path via TurnEvidence triggers Before & After policy even on a terse title with empty outcome_diff.
    let terse_ui = mk_t("Fix issue", "fix spacing");
    hive.record_evidence(aid, true, "Updated apps/ui/src/Modal.svelte", None);
    hive.record_evidence(aid, false, "npm test", None);
    let (t_tag, t_msg) = hive.check_completion_gates(aid, terse_ui, &json!({"done": true, "outcome": "Adjusted spacing in Modal.svelte cleanly."})).unwrap_err();
    assert_eq!(t_tag, "task outcome alignment");
    assert!(t_msg.contains("Before & After visual proof required"), "got: {t_msg}");
    let _ = std::fs::remove_dir_all(&state);
}
