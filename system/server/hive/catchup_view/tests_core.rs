use super::*;
use crate::{args, db::{now, Db}, hive::{Engine, Hive}, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[test]
fn drafts_influences_and_decision_banner_reload_work_end_to_end() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    // 1. Drafts save, retrieve, clear
    assert_eq!(get_drafts(&hive.db), json!({}));
    set_draft(&hive, "planner:steer", "Move workout to 6pm").unwrap();
    assert_eq!(s(&get_drafts(&hive.db)["planner:steer"]), "Move workout to 6pm");
    set_draft(&hive, "planner:steer", "").unwrap();
    assert!(get_drafts(&hive.db).get("planner:steer").is_none());

    // 2. Contrastive influences unify rules, memories, Chat (`items`), Usage Inspector (`influences`), and KB cards
    let rid = ops::add_rule(&hive, "Use dark mode only", "dark mode only", "").unwrap();
    let _ = crate::memory::save_profile(&hive.db, "food.dinner", "Prefers local noodle bar").unwrap();
    let mid = hive.db.get("select id from memory where key='food.dinner'", &[]).unwrap()["id"].as_i64().unwrap();
    let aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:s1','external','antigravity','working',?)", args!(now()));
    let tid = hive.db.run("insert into tasks(title,quote,status,agent_id,view_html,view_rev,why,need,at,updated) values('Podcast','Podcast','needs',?,?,1,'Need email','Pick email',?,?)", args!(aid, "<canvas></canvas><button onclick=\"hive.action({kind:'clarify',choice:'team'})\">Team</button>", now(), now()));
    let rec = record_influences(&hive, aid, tid, "end_task", &[
        json!({"kind":"rule","id":rid,"default_action":"Used light card","changed_to":"Kept pure dark #14110F"}),
        json!({"kind":"memory","id":mid,"default_action":"Random dinner","changed_to":"Noodle Bar Takeout"}),
    ]);
    assert_eq!(rec["recorded"].as_i64(), Some(2));
    let row = hive.db.get("select text from log where task_id=? and who='influence' order by id desc limit 1", args!(tid)).unwrap();
    let parsed: Value = serde_json::from_str(&s(&row["text"])).unwrap();
    assert_eq!((parsed["items"].as_array().unwrap().len(), parsed["influences"].as_array().unwrap().len()), (2, 2));
    assert_eq!(s(&ops::telemetry_usage(&hive, "rule", rid)["events"][0]["changed_to"]), "Kept pure dark #14110F");
    assert_eq!(s(&ops::telemetry_usage(&hive, "memory", mid)["events"][0]["changed_to"]), "Noodle Bar Takeout");
    assert_eq!(s(&memory_influences_map(&hive)[&mid][0]["changed_to"]), "Noodle Bar Takeout");

    // 3. Per-task clarification isolation (never leak or unlock sibling needs tasks) + custom clarify skip + no duplicate owner note
    let sib = hive.db.run("insert into tasks(title,quote,status,agent_id,why,need,at,updated) values('Sibling','Sibling','needs',?,'Need choice','Pick option',?,?)", args!(aid, now(), now()));
    ops::save_clarification(&hive, tid, "Need email", "Pick account", &json!([{"label":"Club","recommended":true},{"label":"Personal"}]));
    assert!(ops::open_clarify_for(&hive, sib).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
    assert_eq!(ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len), Some(2));
    let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
    assert!(!task_view_with_summary(&hive, &trow).contains("id=\"hive-decision\""));
    ops::save_clarification(&hive, sib, "Need choice", "Pick option", &json!([{"label":"Alpha","recommended":true},{"label":"Beta"}]));
    let _ = ops::answer_clarification(&hive, sib, &json!({"choice":"Alpha","note":"Alpha"})).unwrap();
    let owner_msg = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(sib)).map(|r| s(&r["text"])).unwrap_or_default();
    assert!(owner_msg.contains("Alpha") && !owner_msg.contains("Additional owner note:"));
    let sib_after = hive.db.get("select status, why, need from tasks where id=?", args!(sib)).unwrap();
    assert_eq!((s(&sib_after["status"]).as_str(), sib_after["why"].is_null(), sib_after["need"].is_null(), ops::open_clarify_for(&hive, sib).is_null()), ("working", true, true, true));
    // Sibling `tid` MUST remain untouched (`needs`, original why/need, open clarify options intact).
    let tid_still = hive.db.get("select status, why, need from tasks where id=?", args!(tid)).unwrap();
    assert_eq!((s(&tid_still["status"]).as_str(), s(&tid_still["why"]).as_str(), s(&tid_still["need"]).as_str(), ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len)), ("needs", "Need email", "Pick email", Some(2)));
    let _ = ops::answer_clarification(&hive, tid, &json!({"choice":"Club","note":"Club"})).unwrap();
    let trow2 = hive.db.get("select status, view_rev from tasks where id=?", args!(tid)).unwrap();
    assert_eq!(s(&trow2["status"]), "working");
    assert!(trow2["view_rev"].as_i64().unwrap_or(0) >= 2);
    let _ = ops::report_progress(&hive, ops::Actor { agent_id: aid, task_id: tid, role: ops::Role::Worker }, "blocked", "Need iPad", "Find My ON").unwrap();
    assert_eq!(hive.db.get("select count(*) as n from log where task_id=? and who='worker' and text like '%blocker:%'", args!(tid)).and_then(|r| r["n"].as_i64()), Some(0));
}

#[test]
fn end_tasks_pause_requires_options_persists_outcome_and_legacy_fallback_returns_full_proposal() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Review redesign plan, build API, deploy UI, and follow-up polish','mac','{}','done',?)", args!(now()));
    let root_tid = hive.add_task(rid, &json!({"title":"Session root","quote":"Review redesign plan, build API, deploy UI, and follow-up polish","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(root_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
    let add_t = |title: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":title,"quote":title}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let (t_pause, t_prereq, t_dep) = (add_t("Review redesign plan"), add_t("Build API"), add_t("Deploy UI"));

    // 1. Missing or empty options on done=false without depends_on is deterministically rejected.
    for bad_opts in [Value::Null, json!([]), json!([{"label": "   "}])] {
        let err = hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Need approval","need":"Approve redesign?","options":bad_opts}), aid, root_tid).unwrap_err();
        assert!(err.contains("done=false without depends_on") && err.contains("clickable options") && err.contains("outcome"), "got: {err}");
    }

    // 2. Providing outcome + options succeeds, auto-marks first recommended, and /outcome returns full proposal + clarify.options.
    let proposal = "## Full Redesign Proposal\n\n- Replace upload widget\n- Add keyboard navigation\n- Keep zero breaking changes";
    hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Ready for owner sign-off","need":"Approve this plan?","outcome":proposal,"outcome_diff":"--- a/app.js\n+++ b/app.js\n@@ -1 +1 @@\n-a()\n+b()\n","options":[{"label":"Approve & build","detail":"Start implementation"},{"label":"Request edits"}]}), aid, root_tid).unwrap();
    let out = task_outcome_payload(&hive, t_pause).unwrap();
    assert_eq!((s(&out["status"]), s(&out["outcome"]), out["clarify"]["options"].as_array().map(Vec::len), out["clarify"]["options"][0]["recommended"].as_bool()), ("needs".into(), proposal.into(), Some(2), Some(true)));
    assert!(s(&out["outcome_diff"]).contains("+b()"));

    // 3. done=false with depends_on enters waiting_on WITHOUT requiring options and unblocks to `open` (never auto-working) when prereq finishes in the same session.
    hive.tool_inner("end_tasks", &json!({"task":t_dep,"done":false,"depends_on":[t_prereq],"why":"Waiting on API"}), aid, root_tid).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "waiting_on");
    let blk = start_tasks_batch(&hive, &json!({"task": t_dep})).unwrap();
    assert_eq!(blk["skipped_blocked"].as_array().map(Vec::len), Some(1));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "waiting_on");
    hive.tool_inner("end_tasks", &json!({"task":t_prereq,"done":true,"outcome":"API ready"}), aid, root_tid).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "open");
    // Batch-starting multiple checklist tasks with 0 active subagents caps working count at 1 and defers excess to open with a dependency warning.
    let t_extra = add_t("Follow-up polish");
    let capped = start_tasks_batch(&hive, &json!({"tasks": [t_dep, t_extra]})).unwrap();
    assert_eq!((capped["started"].as_array().map(Vec::len), capped["deferred_to_open"].as_array().map(Vec::len)), (Some(1), Some(1)));
    assert!(s(&capped["warning"]).contains("depends_on"));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(t_extra)).unwrap()["status"]).as_str()), ("working", "open"));

    // 4. Legacy needs task with empty tasks.outcome + 3,000-char log(who='agent') returns the FULL 3,000-char proposal.
    let legacy_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,outcome,why,need,progress,at,updated) values(?,'Legacy Proposal','Plan','needs',?,'','Need sign-off','Approve?','<input type=\"fil',?,?)", args!(rid, aid, now(), now()));
    let long_prop = format!("## Detailed Architecture\n\n{}", "Section details for proposal review. ".repeat(85).trim());
    assert!(long_prop.len() > 3000);
    hive.log(aid, legacy_tid, 0, "agent", &format!("{long_prop}\n{{\"done\":false,\"why\":\"Need sign-off\",\"need\":\"Approve?\"}}"));
    let legacy_out = task_outcome_payload(&hive, legacy_tid).unwrap();
    assert_eq!(s(&legacy_out["outcome"]), long_prop);

    // 5. Bug 1 + Bug 3 regression: start_tasks refreshes root progress; checklist clarification mid-turn clears stale progress and wakes worker without swallowing or hijacking agents.task_id; resume_working preserves unanswered owner replies.
    hive.db.run("update tasks set status='working', progress='[working] 30m stale progress' where id=?", args!(root_tid));
    start_tasks_batch(&hive, &json!({"task": t_prereq})).unwrap();
    assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), "Working on Build API");
    ops::answer_clarification(&hive, t_pause, &json!({"option_index": 0, "choice": "Approve & build"})).unwrap();
    assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), s(&hive.db.get("select status from tasks where id=?", args!(t_pause)).unwrap()["status"]), hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64()), (String::new(), "working".into(), Some(root_tid)));
    assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
    hive.resume_working();
    assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
}

#[test]
fn answering_one_clarification_or_followup_or_approval_never_unlocks_sibling_waiting_tasks() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    // 1. External session: answering T1 leaves sibling T2 (with options) and T3 (no options) 100% intact, and open_clarify_for never leaks T2's options onto T3.
    let ext_aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:iso-1','external','antigravity','idle',?)", args!(now()));
    let t1 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task One','Q1','external','needs',?,'Need path 1','Pick route 1?','[blocked] Pick route 1?',?,?)", args!(ext_aid, now(), now()));
    let t2 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Two','Q2','external','needs',?,'Need path 2','Pick route 2?','[blocked] Pick route 2?',?,?)", args!(ext_aid, now(), now()));
    let t3 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Three','Q3','external','needs',?,'Need free reply','Paste token?','[blocked] Paste token?',?,?)", args!(ext_aid, now(), now()));
    ops::save_clarification(&hive, t1, "Need path 1", "Pick route 1?", &json!([{"label":"Route 1A","recommended":true},{"label":"Route 1B"}]));
    ops::save_clarification(&hive, t2, "Need path 2", "Pick route 2?", &json!([{"label":"Route 2A","recommended":true},{"label":"Route 2B"}]));
    assert!(ops::open_clarify_for(&hive, t3).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
    ops::answer_clarification(&hive, t1, &json!({"option_index": 0})).unwrap();
    let r1 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t1)).unwrap();
    let r2 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t2)).unwrap();
    let r3 = hive.db.get("select status, why, need from tasks where id=?", args!(t3)).unwrap();
    assert_eq!((s(&r1["status"]).as_str(), r1["why"].is_null(), r1["need"].is_null(), s(&r1["progress"]).as_str(), ops::open_clarify_for(&hive, t1).is_null()), ("working", true, true, "", true));
    assert_eq!((s(&r2["status"]).as_str(), s(&r2["why"]).as_str(), s(&r2["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
    assert_eq!((s(&r3["status"]).as_str(), s(&r3["why"]).as_str(), s(&r3["need"]).as_str()), ("needs", "Need free reply", "Paste token?"));

    // 2. Follow-up redirect on external tasks: messaging selectedChat (T2) with follow-up targeting T4 (mode='external') redirects cleanly to T4 and leaves T2 untouched in needs.
    let t4 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Deploy Staging Build','Q4','external','needs',?,'Need region','Pick region?','[blocked] Pick region?',?,?)", args!(ext_aid, now(), now()));
    ops::save_clarification(&hive, t4, "Need region", "Pick region?", &json!([{"label":"US-West","recommended":true},{"label":"EU-Central"}]));
    hive.message_task_with_followup(t2, 0, "> Follow up on \"Deploy Staging Build\"\n\nUse US-West", "owner", 0).unwrap();
    let r2_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t2)).unwrap();
    let r4_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t4)).unwrap();
    assert_eq!((s(&r2_after_fu["status"]).as_str(), s(&r2_after_fu["why"]).as_str(), s(&r2_after_fu["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
    assert_eq!((s(&r4_after_fu["status"]).as_str(), r4_after_fu["why"].is_null(), r4_after_fu["need"].is_null(), ops::open_clarify_for(&hive, t4).is_null()), ("working", true, true, false));
    assert!(hive.db.get("select to_task, text from messages where to_agent=? and kind='inbox' order by id desc limit 1", args!(ext_aid)).is_some_and(|m| m["to_task"].as_i64() == Some(t4) && s(&m["text"]).contains(&format!("task #{t4}"))));

    // 3. Internal worker: answering checklist C1 leaves BOTH sibling checklist C2 AND waiting root_tid intact in needs.
    let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Multi','mac','{}','done',?)", args!(now()));
    let root = hive.add_task(rid, &json!({"title":"Root task","quote":"Multi","nodes":["vm"],"mode":"direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Root','idle',?,?)", args!(root, now(), now()));
    hive.db.run("update tasks set agent_id=?, status='needs', why='Root wait', need='Confirm root?' where id=?", args!(aid, root));
    ops::save_clarification(&hive, root, "Root wait", "Confirm root?", &json!([{"label":"Yes root","recommended":true}]));
    let c1 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 1','C1','checklist','needs',?,'Need C1','Approve C1?',?,?)", args!(rid, aid, now(), now()));
    let c2 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 2','C2','checklist','needs',?,'Need C2','Approve C2?',?,?)", args!(rid, aid, now(), now()));
    ops::save_clarification(&hive, c1, "Need C1", "Approve C1?", &json!([{"label":"Approve C1","recommended":true}]));
    ops::save_clarification(&hive, c2, "Need C2", "Approve C2?", &json!([{"label":"Approve C2","recommended":true}]));
    ops::answer_clarification(&hive, c1, &json!({"option_index": 0})).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(c1)).unwrap()["status"]), "working");
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(root)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, root)["options"].as_array().map(Vec::len)), ("needs", Some(1)));

    // 4. Resolving a floating approval clears the approval-waiting task without unlocking unrelated sibling clarification C2.
    let apr_t = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,progress,at,updated) values(?,'Approval Step','Apr','checklist','needs',?,'','','Waiting for approval in floating window',?,?)", args!(rid, aid, now(), now()));
    ops::clear_session_waiting_on_approval(&hive, aid, apr_t, true, "approval_approved");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(apr_t)).unwrap()["status"]), "working");
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
}
