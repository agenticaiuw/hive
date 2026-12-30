use crate::{args, db::Db, hive::{now, Engine, Hive}, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

#[test]
fn guardrails_bug_class_gate_clean_copy_follow_up_and_subagent_backed_unfinished() {
    let base = std::env::temp_dir().join(format!("hive-guardrails-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("src")).unwrap();
    std::fs::write(base.join("src/poll.rs"), "pub fn poll() {}\n").unwrap();
    let hive = Arc::new(Hive::new(Db::open(":memory:"), base.join("state"), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new()));
    let ts = now();
    let prompt = "Fix polling race in src/poll.rs, audit layout options, and check deploy progress";
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','',?,?,'direct','')", args!(ts, prompt, json!({"project":"demo","folder":base.to_string_lossy()}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Lead',?,'[\"vm\"]','working',?,'direct',?,?)", args!(req, prompt, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    // 1. Raw internal IDs blocked on add_tasks.title, ask_owner.question, end_tasks.outcome, and end_turn.
    assert!(hive.tool_inner("add_tasks", &json!({"title":"Fix #1234 race","quote":"Fix polling race in src/poll.rs","estimated_mins":5}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
    let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Fix polling race in src/poll.rs","quote":"Fix polling race in src/poll.rs","estimated_mins":8,"writes":["src/poll.rs"]},{"title":"Audit layout options","quote":"audit layout options","estimated_mins":5},{"title":"Check deploy progress","quote":"check deploy progress","estimated_mins":4,"after":0}]}), aid, root).unwrap())).unwrap();
    let (t_fix, t_lay, t_dep) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap(), added["tasks"][2]["id"].as_i64().unwrap());
    let dep_prog = s(&hive.db.get("select progress from tasks where id=?", args!(t_dep)).unwrap()["progress"]);
    assert!(dep_prog.contains("Fix polling race") && !dep_prog.contains(&format!("#{t_fix}")), "progress leaked raw id: {dep_prog}");
    assert!(hive.tool_inner("ask_owner", &json!({"task":t_lay,"question":"Should we apply R42 globally?","grounded_in":"checked rules","options":[{"label":"Yes","recommended":true}]}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
    // 2. Mechanical bug-class gate rejects trivial/incomplete bug_class, accepts complete one, and surfaces on spawn_subagent + start_tasks.
    hive.with_evidence_mut(aid, |ev| { ev.edited = true; ev.ever_edited = true; });
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_fix,"done":true,"outcome":"Root cause: stale polling response race overwrote state; guarded with monotonic seq.","bug_class":{"title":"Stale poll","invariant":"short"}}), aid, root).unwrap_err().contains("invariant"));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_fix)).unwrap()["status"]), "open", "rejected end_tasks must not flip status to done");
    let ok_bc: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_fix,"done":true,"outcome":"Root cause: stale polling response race overwrote state because sequence checks were skipped; added monotonic sequence guard and linked [Audit layout options](hive://task/2).","bug_class":{"title":"Monotonic poll sequence invariant","invariant":"Background poll responses must never overwrite newer local mutation sequence numbers.","category":"code_pattern","upstream_source":"src/poll.rs","detection_pattern":"stalePollSeq(*","prevention_guard":"Unit test rejecting out-of-order poll responses.","applies_globally":false}}), aid, root).unwrap())).unwrap();
    assert!(ok_bc["updated"][0]["bug_class"]["id"].as_i64().unwrap() > 0);
    let st_bc: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task":t_dep}), aid, root).unwrap())).unwrap();
    assert!(st_bc["bug_classes"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["title"]).contains("Monotonic poll"))));
    let sub_res: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Fix poll edge","prompt":"Inspect src/poll.rs for stale sequence races","provider":"codex","model":"gpt-5.3-codex","effort":"low","writes":["src/poll.rs"]}), aid, root).unwrap())).unwrap();
    assert!(sub_res["bug_classes"].as_array().is_some_and(|a| !a.is_empty() && a[0]["matched_paths"].as_array().is_some_and(|p| p.iter().any(|x| x == "src/poll.rs"))));
    let sub_tid = sub_res["task_id"].as_i64().unwrap();
    let sub_req_txt = s(&hive.db.get("select r.text from tasks t join requests r on r.id=t.request_id where t.id=?", args!(sub_tid)).unwrap()["text"]);
    assert!(sub_req_txt.contains("Inherited bug-class invariants") && sub_req_txt.contains("Monotonic poll sequence invariant"));
    // 3. Structured non-blocking follow_up on end_tasks(done=true), buried decision prose gate, and widened ask_owner schema.
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited both layouts. Which layout do you prefer?\n- Option A: Compact\n- Option B: Detailed"}), aid, root).unwrap_err().contains("Buried prose decision fork"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited both layouts; see #1234 and M35."}), aid, root).unwrap_err().contains("Unexplained raw internal ID"));
    let fu_res: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_lay,"done":true,"outcome":"Audited compact vs detailed task headers across desktop and web; compact reduces vertical overflow by 40%, no further action needed until you pick a preference.","follow_up":{"question":"Which layout density should be default?","options":[{"label":"Compact (Recommended)","recommended":true},{"label":"Detailed"}]}}), aid, root).unwrap())).unwrap();
    assert_eq!((s(&fu_res["updated"][0]["status"]).as_str(), s(&fu_res["updated"][0]["needs_kind"]).as_str()), ("needs", "owner"));
    let cl = ops::open_clarify_for(&hive, t_lay);
    assert_eq!((cl["non_blocking"].as_bool(), cl["options"].as_array().map(Vec::len)), (None, Some(2)));
    let ask_desc = s(&hive.tools_for(&["vm".into()]).into_iter().find(|t| t["name"] == "ask_owner").unwrap()["description"]);
    assert!(ask_desc.contains("rule scope") && ask_desc.contains("UX/design forks") && ask_desc.contains("high-impact tradeoffs"));
    // 4. Subagent-backed working checklist task is excluded from Lead's unfinished session tasks gate.
    hive.db.run("update tasks set status='working' where id=?", args!(t_dep));
    let sub2_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Deploy sub','working',?,?)", args!(ts, ts));
    let sub2_r = hive.db.run("insert into requests(text,node,context,status,at) values('Deploy','vm',?,'direct',?)", args!(json!({"parent_task_id":root,"target_tasks":[t_dep]}).to_string(), ts));
    let sub2_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Deploy sub','Deploy','[\"vm\"]','working',?,'subagent',?,?)", args!(sub2_r, sub2_a, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub2_t, sub2_a));
    hive.with_evidence_mut(aid, |ev| { ev.edited = false; ev.ever_edited = false; });
    assert!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Delegated deploy check cleanly.","reply":""})).is_ok());
    assert_eq!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Delegated deploy check cleanly.","reply":"Waiting on #1234"})).unwrap_err().0, "raw internal id");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn mcp_schema_skew_degrades_legacy_clients_while_blocking_modern_and_native() {
    let hive = Arc::new(Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), "http://127.0.0.1:8790".into()));
    let ts = now();
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash("tok"), "t", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:skew','working',?,?)", args!(ts, ts));
    let mk = |title: &str| {
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','antigravity:skew',?,?,'external','')", args!(ts, title, json!({"project":"demo"}).to_string()));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo',?,?,'[\"mac\"]','working',?,'external',?,?)", args!(req, title, title, aid, ts, ts))
    };
    let diff = "diff --git a/src/p.rs b/src/p.rs\n+++ b/src/p.rs\n@@ -1,0 +1,1 @@\n+pub fn ok() {}\n";
    let post = |tid: i64, body: Value, hdr: Option<&str>| -> (u16, Value) {
        let mut hs: std::collections::HashMap<String, String> = [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into();
        if let Some(h) = hdr { hs.insert("x-hive-mcp-schema".into(), h.into()); }
        let r = crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: format!("/api/tasks/{tid}/end"), query: Default::default(), headers: hs, body: body.to_string().into_bytes(), peer: "127.0.0.1:1".into() });
        (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
    };
    // 1. Modern MCP client (advertises _mcp_schema_ver=2 / _mcp_end_fields) is strictly blocked when omitting bug_class.
    let t_mod = mk("Fix parser crash on empty header");
    let (st_m, b_m) = post(t_mod, json!({"done":true,"outcome":"Root cause: empty header panicked; added guard.","outcome_diff":diff,"_mcp_schema_ver":2,"_mcp_end_fields":["task","status","done","outcome","outcome_diff","bug_class","not_a_bug_class_reason"]}), None);
    assert_eq!(st_m, 400);
    assert!(s(&b_m["error"]).contains("Bug-fix generalization gate") && s(&hive.db.get("select status from tasks where id=?", args!(t_mod)).unwrap()["status"]) == "working");
    // 2. Modern client via X-Hive-MCP-Schema header is also strictly blocked.
    let (st_h, _) = post(t_mod, json!({"done":true,"outcome":"Root cause: empty header panicked; added guard.","outcome_diff":diff}), Some("2"));
    assert_eq!(st_h, 400);
    // 3. Legacy pre-Wave-5 local MCP binary (no schema version/fields/header) degrades cleanly with non-blocking warning.
    let t_leg = mk("Fix timeout crash in stream reader");
    let (st_l, b_l) = post(t_leg, json!({"done":true,"outcome":"Root cause: nil timeout crashed reader; defaulted to 15s.","outcome_diff":diff}), None);
    assert_eq!((st_l, b_l["ok"].as_bool(), b_l["schema_skew"]["min_schema_ver"].as_u64()), (200, Some(true), Some(2)));
    assert!(s(&b_l["warning"]).contains("Legacy MCP client schema skew") && s(&hive.db.get("select status from tasks where id=?", args!(t_leg)).unwrap()["status"]) == "done");
    assert!(hive.db.get("select text from log where task_id=? and who='warning' order by id desc limit 1", args!(t_leg)).is_some_and(|r| s(&r["text"]).contains("schema skew")));
    // 4. Generalized future-field check: v2 client degrades cleanly on a hypothetical v3 required field, while v3 header enforces it.
    let mut p2 = json!({"_mcp_schema_ver":2,"_mcp_end_fields":["task","bug_class"]});
    Hive::stamp_http_end_mcp_schema(&mut p2, &Default::default());
    assert!(Hive::end_task_client_supports_field(&p2, "bug_class", 2) && !Hive::end_task_client_supports_field(&p2, "future_guard", 3));
    let mut p3 = json!({});
    Hive::stamp_http_end_mcp_schema(&mut p3, &[("X-Hive-MCP-Schema".into(), "ver=3;fields=bug_class,future_guard".into())].into());
    assert!(Hive::end_task_client_supports_field(&p3, "future_guard", 3) && Hive::end_task_client_supports_field(&json!({}), "future_guard", 3));
    // 5. Post-restart stale cached MCP schema (_mcp_schema_stale=true) degrades gracefully even on a rebuilt daemon.
    let t_stale = mk("Fix stale cache crash on reconnect");
    let (st_s, b_s) = post(t_stale, json!({"done":true,"outcome":"Root cause: stale cache panicked on reconnect; guarded fallback.","outcome_diff":diff,"_mcp_schema_stale":true}), None);
    assert_eq!((st_s, b_s["ok"].as_bool(), s(&hive.db.get("select status from tasks where id=?", args!(t_stale)).unwrap()["status"]).as_str()), (200, Some(true), "done"));
    assert!(s(&b_s["warning"]).contains("Legacy MCP client schema skew"));
}
