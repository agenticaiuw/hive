use super::*;
use crate::{db::Db, hive::Engine};

#[test]
fn completion_gates_and_end_tasks_enforce_outcome_hygiene_and_broad_deps() {
    let state = std::env::temp_dir().join(format!("hive-gates-test-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    std::fs::write(state.join("files").join("preview.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Outcome Hygiene: install font, update schema, verify schema, read docs A and B, rewrite docs, deploy prod, global deploy audit, second prod deploy, toggle Kakao Pay in Stripe Dashboard','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let tid = hive.add_task(req, &json!({"title": "Outcome Hygiene", "quote": "Outcome Hygiene: install font, update schema, verify schema, read docs A and B, rewrite docs, deploy prod, global deploy audit, second prod deploy", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Outcome Hygiene','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
    let (hidden, inverted, broken, good) = ("Installed font.\n<details><summary>Render</summary>![Sample](/api/files/preview.png)</details>", format!("{}\n<details><summary>Details</summary>Four brief bullets.</details>", "Long verbose setup narrative explaining every step ".repeat(16)), "Fixed modal.\n\n![QR](/api/files/staging_qa/01_qr.png)", "Installed font and opened ready-to-type sample.\n\n![Sample](/api/files/preview.png)");
    assert!(gate_completion(&json!({"done": true, "outcome": "Done cleanly."}), &TurnEvidence::default()).is_none() && hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap()).contains("visible screenshots/links above `<details>`"));
    assert_eq!((hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": hidden})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": inverted})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": broken})).unwrap_err().0, hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": good})).is_ok()), ("outcome hygiene", "outcome hygiene", "broken outcome file reference", true));
    let cid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Install font", "quote": "install font", "estimated_mins": 5}), aid, tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": hidden}), aid, tid).unwrap_err().contains("Do not hide screenshots or images") && hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": inverted}), aid, tid).unwrap_err().contains("Outcome is inverted") && hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": good}), aid, tid).is_ok());
    // Unresolved owner secret/key prerequisite blocks done=true until paused (needs) or tracked via an open assignee='owner' task.
    let unmet = "Route deployed (falling back to fixed link until the secret STRIPE_SECRET_KEY is added via `npx wrangler secret put STRIPE_SECRET_KEY`).";
    assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": unmet})).unwrap_err().0, "unmet owner prerequisite");
    let sec_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Wire Stripe checkout','Wire checkout','working',?,'checklist',1,1)", args!(req, aid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": sec_tid, "done": true, "outcome": unmet}), aid, tid).unwrap_err().contains("Unresolved owner"));
    let _own_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,assignee,at,updated) values(?,'Add STRIPE_SECRET_KEY to Worker','Add key','open',?,'checklist','owner',1,1)", args!(req, aid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": sec_tid, "done": true, "outcome": unmet}), aid, tid).is_ok());
    let b1: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [{"title": "Update schema", "quote": "update schema", "estimated_mins": 5, "writes": ["src/schema.ts"]}, {"title": "Read docs A", "quote": "read docs A", "estimated_mins": 3, "reads": ["docs/spec.md"]}, {"title": "Read docs B", "quote": "read docs B", "estimated_mins": 3, "reads": ["docs/spec.md"]}, {"title": "Deploy prod", "quote": "deploy prod", "estimated_mins": 5, "writes": ["deploy:prod"]}]}), aid, tid).unwrap())).unwrap();
    let ts = b1["tasks"].as_array().unwrap();
    let (t_schema, t_r1, t_r2, t_dep) = (ts[0]["id"].as_i64().unwrap(), ts[1]["id"].as_i64().unwrap(), ts[2]["id"].as_i64().unwrap(), ts[3]["id"].as_i64().unwrap());
    assert!(s(&b1["tip"]).contains("delegate a balanced batch"));
    let req2 = hive.db.run("insert into requests(text, node, context, status, at) values('Verify schema, read docs B, rewrite docs, global deploy audit','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let tid2 = hive.add_task(req2, &json!({"title": "Peer worker", "quote": "Verify schema, read docs B, rewrite docs, global deploy audit", "nodes": ["vm"], "mode": "direct"}));
    let aid2 = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Peer worker','working',?,?)", args!(tid2, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid2, tid2));
    let b2: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [{"title": "Verify schema", "quote": "verify schema", "estimated_mins": 4, "reads": ["src/schema.ts"], "writes": ["tests/schema.test.ts"]}, {"title": "Read docs peer", "quote": "read docs B", "estimated_mins": 3, "reads": ["docs/spec.md"]}, {"title": "Rewrite docs", "quote": "rewrite docs", "estimated_mins": 4, "writes": ["docs/spec.md"]}, {"title": "Global deploy audit", "quote": "global deploy audit", "estimated_mins": 4, "writes": ["deploy"]}]}), aid2, tid2).unwrap())).unwrap();
    let ts2 = b2["tasks"].as_array().unwrap();
    let t_dep2 = ts2[3]["id"].as_i64().unwrap();
    assert_eq!((&ts2[0]["status"], &ts2[0]["depends_on"], &ts2[1]["status"], ts2[1].get("depends_on"), &ts2[2]["status"], &ts2[2]["depends_on"], &ts2[3]["status"], &ts2[3]["depends_on"]), (&json!("waiting_on"), &json!([t_schema]), &json!("open"), None, &json!("waiting_on"), &json!([t_r1, t_r2]), &json!("waiting_on"), &json!([t_dep])));
    hive.tool_inner("end_tasks", &json!({"task": t_dep, "done": false, "why": "Need deploy approval", "need": "Approve deploy?", "options": [{"label": "Approve", "recommended": true}]}), aid, tid).unwrap();
    let req3 = hive.db.run("insert into requests(text, node, context, status, at) values('Second prod deploy','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let tid3 = hive.add_task(req3, &json!({"title": "Peer deploy", "quote": "second prod deploy", "nodes": ["vm"], "mode": "direct"}));
    let aid3 = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Peer deploy','working',?,?)", args!(tid3, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid3, tid3));
    let after_needs: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Second prod deploy", "quote": "second prod deploy", "estimated_mins": 3, "writes": ["deploy:prod"]}), aid3, tid3).unwrap())).unwrap();
    assert_eq!((&after_needs["tasks"][0]["status"], &after_needs["tasks"][0]["depends_on"]), (&json!("waiting_on"), &json!([t_dep, t_dep2])));
    // Online Hive Safari extension blocks punting Stripe Dashboard steps to the owner until browser_* is attempted or a human-only gate is hit.
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('browser-safari','browser','Safari','[]',?)", args!(now()));
    let stripe_punt = "Toggle Kakao Pay ON inside https://dashboard.stripe.com/settings/payment_methods — we do not have your Stripe login.";
    let punt_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Enable Stripe wallets','Enable wallets','working',?,'checklist',1,1)", args!(req, aid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": punt_tid, "done": false, "why": "Need dashboard toggle", "need": stripe_punt, "options": [{"label": "I'll do it", "recommended": true}]}), aid, tid).unwrap_err().contains("hive_hive:device"));
    assert!(hive.tool_inner("add_tasks", &json!({"title": "Toggle Kakao Pay in Stripe Dashboard", "quote": "toggle Kakao Pay in Stripe Dashboard", "assignee": "owner", "estimated_mins": 5}), aid, tid).unwrap_err().contains("Safari"));
    assert!(hive.end_task(punt_tid, &json!({"done": false, "why": "Need dashboard", "need": stripe_punt, "options": [{"label": "OK"}]})).unwrap_err().contains("hive_hive:device"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": punt_tid, "done": false, "why": "Stripe 2FA Passkey required", "need": "Approve Stripe Passkey 2FA on dashboard.stripe.com", "options": [{"label": "Approved 2FA", "recommended": true}]}), aid, tid).is_ok());
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":1,\"i\":4}','{\"text\":\"Clicked on https://dashboard.stripe.com/settings/payment_methods\"}','done',?,?)", args!(aid, now()));
    assert!(hive.check_browser_autonomy_before_punt(aid, punt_tid, stripe_punt).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn deferred_work_gate_blocks_untracked_roadmap_and_allows_tracked_waiting_on_tasks() {
    let state = std::env::temp_dir().join(format!("hive-deferred-gate-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Ship ingestion pipeline, rotate staging TLS certificate, build Parquet export pipeline for nightly snapshots, and publish benchmark report and dataset paper','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let root_tid = hive.add_task(req, &json!({"title": "Ingestion pipeline", "quote": "Ship ingestion pipeline", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Ingestion pipeline','working',?,?)", args!(root_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
    let add = |a: Value| -> Value { serde_json::from_str(&s(&hive.tool_inner("add_tasks", &a, aid, root_tid).unwrap())).unwrap() };
    let work_tid = add(json!({"title": "Ship ingestion worker", "quote": "Ship ingestion pipeline", "estimated_mins": 10}))["tasks"][0]["id"].as_i64().unwrap();
    let def_out = "Shipped ingestion worker and verified 48 tests.\n\n### Future Roadmap (Deferred)\n1. Build Parquet export pipeline for nightly snapshots\n2. Publish benchmark report and dataset paper\n";
    assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).unwrap_err().contains("deferred/future work not tracked as Hive tasks"));
    hive.db.run("update tasks set status='done' where id=?", args!(work_tid));
    let (tag_root, err_root) = hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": def_out})).unwrap_err();
    assert_eq!(tag_root, "untracked deferred work");
    assert!(err_root.contains("deferred/future work not tracked as Hive tasks"));
    hive.db.run("update tasks set status='working' where id=?", args!(work_tid));
    // Even with an UNRELATED waiting_on task, untracked deferred items are still rejected.
    let prereq_tid = add(json!({"title": "Collect 30 days of nightly snapshots", "quote": "nightly snapshots", "assignee": "owner", "estimated_mins": 10}))["tasks"][0]["id"].as_i64().unwrap();
    let _unrelated = add(json!({"title": "Rotate staging TLS certificate", "quote": "rotate staging TLS certificate", "estimated_mins": 5, "depends_on": [prereq_tid]}));
    assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).unwrap_err().contains("deferred/future work not tracked as Hive tasks"));
    // Adding matching waiting_on tasks via depends_on=[prereq_tid] lets done=true pass both with and without #<id> citations.
    let added = add(json!({"tasks": [
        {"title": "Build Parquet export pipeline for nightly snapshots", "quote": "build Parquet export pipeline for nightly snapshots", "estimated_mins": 15, "depends_on": [prereq_tid]},
        {"title": "Publish benchmark report and dataset paper", "quote": "publish benchmark report and dataset paper", "estimated_mins": 20, "depends_on": [prereq_tid]}
    ]}));
    let (d1, d2) = (added["tasks"][0]["id"].as_i64().unwrap(), added["tasks"][1]["id"].as_i64().unwrap());
    assert_eq!((&added["tasks"][0]["status"], &added["tasks"][1]["status"]), (&json!("waiting_on"), &json!("waiting_on")));
    assert!(hive.tool_inner("end_tasks", &json!({"task": work_tid, "done": true, "outcome": def_out}), aid, root_tid).is_ok());
    assert!(hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": def_out})).is_ok());
    let cited = format!("Shipped ingestion worker.\n\n### Future Roadmap (Deferred)\n1. Build Parquet export pipeline (#{d1})\n2. Publish benchmark report (#{d2})\n");
    assert!(hive.check_completion_gates(aid, root_tid, &json!({"done": true, "outcome": cited})).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn pause_outcome_rejects_dangling_pointers_and_preserves_rich_prior_drafts() {
    let state = std::env::temp_dir().join(format!("hive-pause-preserve-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into());
    hive.db.run("insert into tokens(hash,node,at) values(?,'test',1)", args!(crate::api::hash("test")));
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Grant drafts','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let ext_tid = hive.add_task(req_id, &json!({"title": "Grant drafts", "quote": "Draft applications", "nodes": ["mac"], "mode": "external", "agent": "antigravity:grant-ext"}));
    let root_tid = hive.add_task(req_id, &json!({"title": "Grant drafts worker", "quote": "Draft applications", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Grant drafts','working',?,?)", args!(root_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
    let rich = format!("### Draft A\n{}\n\n### Draft B\n{}", "Complete application draft covering architecture, impact, and timeline. ".repeat(6), "Detailed research grant section ready for submission. ".repeat(5));
    let post_end = |tid: i64, body: Value| crate::api::handle(&hive, crate::http::Req { method: "POST".into(), path: format!("/api/tasks/{tid}/end"), query: Default::default(), headers: [("authorization".into(), "Bearer test".into())].into_iter().collect(), body: body.to_string().into_bytes(), peer: "127.0.0.1".into() });
    assert_eq!(post_end(root_tid, json!({"done": true, "outcome": "Stale external close"})).status, 409);
    hive.db.run("update tasks set outcome=?, status='working' where id=?", args!(rich.clone(), ext_tid));
    let bad_stub = "1. First form submitted. (See full Drafts A–C in the prior grant report above — ready once you approve.)";
    assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Need approval", "need": "Approve remaining drafts", "outcome": bad_stub, "options": [{"label": "Approve", "recommended": true}]})).status, 400);
    let after_bad = hive.db.get("select status, outcome from tasks where id=?", args!(ext_tid)).unwrap();
    assert_eq!((s(&after_bad["status"]), s(&after_bad["outcome"])), ("working".into(), rich.clone()));
    let delta = "1. First form submitted.\n2. Remaining application drafts are ready for approval.";
    assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Ready for review", "need": "Review the full drafts below and approve.", "outcome": delta, "outcome_html": "<div>v2 chart</div>", "options": [{"label": "Approve", "recommended": true}]})).status, 200);
    let p1 = crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap();
    let h1 = p1["outcome_history"].as_array().unwrap();
    assert_eq!((s(&p1["outcome"]).as_str(), h1.len(), p1["outcome_rev_count"].as_i64()), (delta, 2, Some(2)));
    assert_eq!((s(&h1[0]["outcome"]).as_str(), h1[0]["rev"].as_i64(), h1[0]["is_current"].as_bool()), (rich.as_str(), Some(1), Some(false)));
    assert_eq!((s(&h1[1]["outcome"]).as_str(), h1[1]["rev"].as_i64(), h1[1]["is_current"].as_bool()), (delta, Some(2), Some(true)));
    // Idempotent repeat of identical outcome must NOT create a duplicate archived revision.
    assert_eq!(post_end(ext_tid, json!({"done": false, "why": "Ready for review", "need": "Review the full drafts below and approve.", "outcome": delta, "outcome_html": "<div>v2 chart</div>", "options": [{"label": "Approve", "recommended": true}]})).status, 200);
    assert_eq!(crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap()["outcome_history"].as_array().unwrap().len(), 2);
    // Completing the task archives v2 (with its outcome_html) and serves archived HTML via ?rev=<id>.
    assert_eq!(post_end(ext_tid, json!({"done": true, "outcome": "All applications submitted.", "outcome_html": "<div>v3 final</div>"})).status, 200);
    let p2 = crate::db::catchup_view::task_outcome_payload(&hive, ext_tid).unwrap();
    let h2 = p2["outcome_history"].as_array().unwrap();
    assert_eq!((h2.len(), s(&h2[0]["outcome"]).as_str(), s(&h2[1]["outcome"]).as_str(), s(&h2[2]["outcome"]).as_str()), (3, rich.as_str(), delta, "All applications submitted."));
    let v2_id = h2[1]["id"].as_i64().unwrap();
    assert!(v2_id > 0);
    let rev_view = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: format!("/api/tasks/{ext_tid}/outcome/view"), query: [("rev".into(), v2_id.to_string())].into_iter().collect(), headers: [("authorization".into(), "Bearer test".into())].into_iter().collect(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(rev_view.status, 200);
    assert!(String::from_utf8_lossy(&rev_view.body).contains("<div>v2 chart</div>"));
    let sub_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Review grant drafts", "quote": "Grant drafts", "estimated_mins": 10}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    hive.db.run("update tasks set outcome=? where id=?", args!(rich.clone(), sub_tid));
    hive.tool_inner("end_tasks", &json!({"task": sub_tid, "done": false, "why": "Updated status", "need": "Approve Draft B", "outcome": "Second status note: budget line verified.", "options": [{"label": "Approve Draft B", "recommended": true}]}), aid, root_tid).unwrap();
    let sub_p = crate::db::catchup_view::task_outcome_payload(&hive, sub_tid).unwrap();
    let sub_h = sub_p["outcome_history"].as_array().unwrap();
    assert_eq!((sub_h.len(), s(&sub_h[0]["outcome"]).as_str(), s(&sub_h[1]["outcome"]).as_str()), (2, rich.as_str(), "Second status note: budget line verified."));
    let empty_tid = hive.add_task(req_id, &json!({"title": "Email outreach", "quote": "Draft outreach", "nodes": ["vm"], "mode": "direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, empty_tid));
    assert!(hive.tool_inner("ask_owner", &json!({"question": "Review the draft emails above and pick one", "grounded_in": "Checked inbox", "options": [{"label": "Send A", "recommended": true}]}), aid, empty_tid).is_err());
    assert!(hive.tool_inner("ask_owner", &json!({"question": "Use SQLite or Postgres?", "grounded_in": "Checked db.rs", "options": [{"label": "SQLite", "recommended": true}, {"label": "Postgres"}]}), aid, empty_tid).is_ok());
    hive.db.run("update tasks set outcome=?, status='working' where id=?", args!(rich, empty_tid));
    assert!(hive.tool_inner("ask_owner", &json!({"question": "Review the draft emails above and confirm", "grounded_in": "Drafted options", "options": [{"label": "Send", "recommended": true}]}), aid, empty_tid).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn untried_sso_and_host_scoped_browser_autonomy_gate_blocks_passive_and_unrelated_bypasses() {
    let state = std::env::temp_dir().join(format!("hive-sso-gate-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('browser-safari','browser','Safari','[]',?)", args!(now()));
    let req_id = hive.db.run("insert into requests(text, node, context, status, at) values('Apply portal','mac','{\"folder\":\"/Users/you/demo_app\"}','done',?)", args!(now()));
    let tid = hive.add_task(req_id, &json!({"title": "Apply portal", "quote": "Submit form", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Apply portal','working',?,?)", args!(tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
    let t0 = now();
    let read_out = "Sign In\nhttps://portal.example.org/acc/l\nSign in to your account\nElements:\n[1] input \"Email\"\n[2] input \"Password\"\n[6] button \"google signin\"\n";
    assert!(hive.auth_sso_browser_hint("browser_read", "", read_out).unwrap().contains("google signin"));
    assert!(hive.auth_sso_browser_hint("browser_open", "https://portal.example.org/acc/l", "").unwrap().contains("browser_read"));
    hive.cache_ui_elements("browser_read", &json!({"browser":"browser-safari","tab":5}), read_out);
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_open','{\"url\":\"https://portal.example.org/acc/l\",\"keep_open\":true}','{\"text\":\"Tab 5: Sign In\\nhttps://portal.example.org/acc/l\"}','done',?,?)", args!(aid, t0 - 3000));
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_read','{\"tab\":5}',?,'done',?,?)", args!(json!({"text": read_out}).to_string(), aid, t0 - 2000));
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_close','{\"tab\":9}','{\"text\":\"Closed https://other.example.com\"}','done',?,?)", args!(aid, t0 - 1000));
    let punt_need = "I opened portal.example.org in Safari — sign in with Google SSO or password + reCAPTCHA so I can continue.";
    let err = hive.end_task(tid, &json!({"done": false, "why": "Portal login needed", "need": punt_need, "options": [{"label": "Signed in", "recommended": true}]})).unwrap_err();
    assert!(err.contains("google signin") && err.contains("portal.example.org"), "got: {err}");
    // Native worker ask_owner also enforces browser/SSO autonomy before punting.
    let ask_err = hive.tool_inner("ask_owner", &json!({"question": punt_need, "grounded_in": "Opened portal.example.org", "options": [{"label": "Signed in", "recommended": true}]}), aid, tid).unwrap_err();
    assert!(ask_err.contains("google signin"), "got: {ask_err}");
    // Unrelated browser_click on other.example.com does NOT unblock portal.example.org.
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":9,\"i\":2}','{\"text\":\"Clicked on https://other.example.com\"}','done',?,?)", args!(aid, t0 - 500));
    assert!(hive.check_browser_autonomy_before_punt(aid, tid, punt_need).is_err());
    // Once the agent actually clicks on portal.example.org after seeing SSO, genuine post-click reCAPTCHA/2FA pause is allowed.
    hive.db.run("insert into calls(node,tool,args,result,status,agent_id,at) values('browser-safari','browser_click','{\"tab\":5,\"i\":6}','{\"text\":\"Clicked google signin on https://portal.example.org/acc/l\"}','done',?,?)", args!(aid, t0));
    assert!(hive.check_browser_autonomy_before_punt(aid, tid, punt_need).is_ok());
    assert!(hive.end_task(tid, &json!({"done": false, "why": "Post-SSO reCAPTCHA challenge", "need": punt_need, "options": [{"label": "Solved challenge", "recommended": true}]})).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn native_ask_owner_and_end_tasks_support_structured_fields_and_backwards_compat() {
    let state = std::env::temp_dir().join(format!("hive-fields-gate-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Structured review: confirm WASM scope and classic options task','mac','{}','done',?)", args!(now()));
    let root_tid = hive.add_task(req, &json!({"title": "OpenAI Grant", "quote": "Submit grant", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','OpenAI Grant','working',?,?)", args!(root_tid, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));

    // 1. Native ask_owner with structured fields (no explicit options needed) persists fields and exposes clarify.fields
    assert!(ops::normalize_clarify_fields(&json!("bad")).is_err() && ops::normalize_clarify_fields(&json!([{"label":"","kind":"text"}])).is_err() && ops::normalize_clarify_fields(&json!([{"label":"Stage","kind":"choice","options":[]}])).is_err() && ops::normalize_clarify_fields(&json!([{"label":"Stage","kind":"bogus"}])).is_err());
    let fields = json!([
        {"id": "org_id", "label": "Organization ID", "kind": "text", "placeholder": "org-...", "hint": "Find in Org Settings", "required": true},
        {"id": "timeline", "label": "Timeline", "kind": "choice", "options": [{"label": "6 months"}, {"label": "12 months", "recommended": true}], "required": true},
        {"id": "solo", "label": "Solo project", "kind": "toggle", "default": "true"},
        {"id": "confirm_submit", "label": "Submit live form", "kind": "confirm", "default": "true", "required": true}
    ]);
    let ask_res = hive.tool_inner("ask_owner", &json!({"question": "Confirm application details", "grounded_in": "Mapped 20 SMApply fields", "fields": fields}), aid, root_tid).unwrap();
    assert!(s(&ask_res).contains("Paused and presented options"));
    let root_cl = ops::open_clarify_for(&hive, root_tid);
    let root_out = crate::db::catchup_view::task_outcome_payload(&hive, root_tid).unwrap();
    assert_eq!((root_cl["fields"].as_array().map(Vec::len), s(&root_cl["fields"][1]["default"]), root_cl["options"].as_array().map(Vec::len), root_out["clarify"]["fields"].as_array().map(Vec::len)), (Some(4), "12 months".into(), Some(1), Some(4)));

    // 2. Native end_tasks(done=false, fields=...) on a checklist sibling isolates per-task clarify payloads
    let sub_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Confirm WASM scope", "quote": "confirm WASM scope", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let classic_tid = serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Classic options task", "quote": "classic options task", "estimated_mins": 3}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let sub_fields = json!([{"id": "wasm", "label": "Compile to WASM", "kind": "toggle", "default": "true", "hint": "4ms p95 vs 19ms JS"}]);
    assert!(hive.tool_inner("end_tasks", &json!({"task": sub_tid, "done": false, "why": "Checked benchmarks", "need": "Confirm WASM scope", "fields": sub_fields}), aid, root_tid).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": classic_tid, "done": false, "why": "Need route", "need": "Pick storage?", "options": [{"label": "SQLite", "recommended": true}, {"label": "Postgres"}]}), aid, root_tid).is_ok());
    assert_eq!((ops::open_clarify_for(&hive, sub_tid)["fields"].as_array().map(Vec::len), ops::open_clarify_for(&hive, classic_tid).get("fields").is_none()), (Some(1), true));

    // Required field validation rejects missing or blank required fields without mutating task status
    assert!(ops::answer_clarification(&hive, root_tid, &json!({"answers": {"timeline": "6 months"}})).unwrap_err().contains("Organization ID"));
    assert!(ops::answer_clarification(&hive, root_tid, &json!({"answers": {"org_id": "   "}})).is_err());
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), "needs");

    // Answering sub_tid unlocks ONLY sub_tid; root_tid and classic_tid remain untouched in needs
    let sub_ans = ops::answer_clarification(&hive, sub_tid, &json!({"answers": {"wasm": true}})).unwrap();
    assert_eq!(s(&sub_ans["answer"]), "Compile to WASM: Yes");
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(sub_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"]), ops::open_clarify_for(&hive, root_tid)["fields"].as_array().map(Vec::len)), ("working".into(), "needs".into(), "needs".into(), Some(4)));

    // Answering root_tid merges defaults, formats clean lines, persists resolved answers, delivers message, and unlocks ONLY root_tid
    let root_ans = ops::answer_clarification(&hive, root_tid, &json!({"answers": {"org_id": "org-abc123", "solo": false}, "note": "Keep Q11 brief"})).unwrap();
    let ans_s = s(&root_ans["answer"]);
    assert!(ans_s.contains("Organization ID: org-abc123") && ans_s.contains("Timeline: 12 months") && ans_s.contains("Solo project: No") && ans_s.contains("Submit live form: Yes"), "got: {ans_s}");
    let delivered = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(root_tid)).map(|r| s(&r["text"])).unwrap_or_default();
    assert!(delivered.contains("Organization ID: org-abc123") && delivered.contains("Solo project: No") && delivered.contains("Keep Q11 brief"));
    let traj: Value = serde_json::from_str(&s(&hive.db.get("select data_json from objects where kind='clarification_trajectory' and scope=? order by id desc limit 1", args!(format!("task:{root_tid}"))).unwrap()["data_json"])).unwrap();
    assert_eq!((&traj["answers"]["org_id"], &traj["answers"]["solo"], &traj["answers"]["timeline"], traj["fields"].as_array().map(Vec::len)), (&json!("org-abc123"), &json!(false), &json!("12 months"), Some(4)));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"]), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"])), ("working".into(), "needs".into()));

    // Backwards compatibility: classic options-only ask/clarify still works identically
    let classic_ans = ops::answer_clarification(&hive, classic_tid, &json!({"option_index": 0})).unwrap();
    assert_eq!((&classic_ans["ok"], s(&classic_ans["choice"]), classic_ans.get("answers").is_none(), s(&hive.db.get("select status from tasks where id=?", args!(classic_tid)).unwrap()["status"])), (&json!(true), "SQLite".into(), true, "working".into()));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn verify_diff_input_includes_stat_truncation_notice_and_code_first_guidance() {
    let lock_chunk = format!("diff --git a/Cargo.lock b/Cargo.lock\n{}", "+lockline\n".repeat(400));
    let code_chunk = format!("diff --git a/cloud/server/hive/gates.rs b/cloud/server/hive/gates.rs\n+fn real_fix() {{}}\n{}", "+code\n".repeat(120));
    let full_diff = format!("{lock_chunk}\n{code_chunk}");
    let stat = " Cargo.lock               | 400 ++++\n cloud/server/hive/gates.rs | 121 ++++\n 2 files changed, 521 insertions(+)";
    let formatted = Hive::format_verifier_input("HEAD~1", "Ship large refactor", "Fix verifier truncation", stat, &full_diff, &["cloud/server/new.rs".into()], 1_500);
    assert!(formatted.contains("Git diff --stat (HEAD~1):"));
    assert!(formatted.contains("cloud/server/hive/gates.rs | 121"));
    assert!(formatted.contains("Untracked new files (1): cloud/server/new.rs"));
    assert!(formatted.contains("Diff excerpt truncated:"));
    assert!(formatted.contains("do NOT reject solely due to inline diff truncation"));
    assert!(formatted.contains("fn real_fix()"), "code diff must be prioritized ahead of Cargo.lock when truncating");
    assert!(Hive::VERIFIER_PROMPT.contains("inspect the listed changed files directly in cwd"));
    assert!(Hive::VERIFIER_PROMPT.contains("NEVER reject solely because the inline diff excerpt was truncated"));
}

#[test]
fn after_turn_logs_done_and_continues_open_checklists_when_end_tasks_closes_active_checklist() {
    let state = std::env::temp_dir().join(format!("hive-after-turn-ck-{}", std::process::id()));
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Build explainer and verify','mac','{}','done',?)", args!(now()));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(0,'antigravity','worker','Quantum Research','working',?,?)", args!(now(), now()));
    let t1 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,outcome,at,updated) values(?,'Build explainer','Build explainer','done',?,'checklist','Mounted live 3b1b explainer.',1,1)", args!(req, aid));
    let t2 = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Verify suite','Verify suite','working',?,'checklist',2,2)", args!(req, aid));
    hive.db.run("update agents set task_id=? where id=?", args!(t1, aid));
    hive.last.lock().unwrap().insert(aid, json!({"done": true, "outcome": "Closed explainer.", "reply": "Explainer ready."}).to_string());
    // With t2 still working, closing t1 via end_tasks must re-anchor and nudge instead of silently stopping.
    hive.after_turn(aid, t1, "completed", None);
    let ag_after_open = hive.db.get("select task_id, status from agents where id=?", args!(aid)).unwrap();
    assert_eq!((ag_after_open["task_id"].as_i64(), s(&ag_after_open["status"]).as_str()), (Some(t2), "working"));
    assert!(hive.db.get("select text from log where agent_id=? and who='gate' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]) == "unfinished session tasks"));
    // Once t2 is also closed via end_tasks, end_turn must still log who='done' and who='agent' instead of dropping silently.
    hive.db.run("update tasks set status='done', outcome='Zero-cache verify passed 560/560.' where id=?", args!(t2));
    hive.last.lock().unwrap().insert(aid, json!({"done": true, "outcome": "All tasks verified and live.", "reply": "Done — see live explainer and 560/560 verification."}).to_string());
    hive.after_turn(aid, t2, "completed", None);
    let ag_final = hive.db.get("select status from agents where id=?", args!(aid)).unwrap();
    let done_log = hive.db.get("select text from log where task_id=? and who='done' order by id desc limit 1", args!(t2)).map(|r| s(&r["text"])).unwrap_or_default();
    let agent_log = hive.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(t2)).map(|r| s(&r["text"])).unwrap_or_default();
    assert_eq!((s(&ag_final["status"]).as_str(), done_log.as_str(), agent_log.as_str()), ("done", "All tasks verified and live.", "Done — see live explainer and 560/560 verification."));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn verifier_candidate_providers_failover_and_edited_paths_scope_anti_bloat() {
    let state = std::env::temp_dir().join(format!("hive-verifier-scope-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, String::new(), String::new());
    // Healthy default puts cross-provider candidates (claude, codex) ahead of self (antigravity).
    let init_cands = hive.verifier_candidate_providers("antigravity");
    assert_eq!(init_cands.len(), 3);
    assert_eq!(init_cands.last().copied(), Some("antigravity"));
    // When codex hits usage limit and claude is expired, healthy antigravity moves to the front ahead of unavailable providers.
    crate::hive::router::record_provider_failure(&hive, "codex", "You’ve hit your usage limit. Try again in 2 hours.");
    crate::hive::router::record_provider_failure(&hive, "claude", "HTTP 401 unauthorized: token expired");
    let fail_cands = hive.verifier_candidate_providers("antigravity");
    assert_eq!(fail_cands.first().copied(), Some("antigravity"));
    // Path extraction handles both JSON tool payloads and Codex file_change summaries.
    assert_eq!(Hive::extract_edited_paths(r#"{"path":"/opt/hive/cloud/server/hive/gates.rs","kind":"edit"}"#), vec!["/opt/hive/cloud/server/hive/gates.rs"]);
    assert_eq!(Hive::extract_edited_paths("Updated src/a.rs, Created src/b.rs"), vec!["src/a.rs", "src/b.rs"]);
    hive.record_evidence(42, true, r#"{"path":"/repo/src/mine.rs","kind":"edit"}"#, None);
    assert!(hive.current_evidence(42).edited_files.contains("/repo/src/mine.rs"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn subagent_needs_kind_inference_and_parent_notification_on_gate_pause() {
    let state = std::env::temp_dir().join(format!("hive-subagent-needs-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    // 1. Principled needs_kind classification (R268): subagents route all non-error/non-harness pauses to their parent lead agent (no keyword hacks).
    assert_eq!(ops::infer_needs_kind("", false, "Paused because the diff exceeded Hive's file-size or diff-growth guard: Anti-bloat guard: +793 / -0", "Auto-retry paused to save session tokens.", true), "harness");
    assert_eq!(ops::infer_needs_kind("", false, "Independent Codex verifier hit its usage limit", "Switch verifier provider.", true), "harness");
    assert_eq!(ops::infer_needs_kind("", true, "5-hour usage limit reached", "Retry later", true), "error");
    assert_eq!(ops::infer_needs_kind("", false, "File-size gate hit", "Have the web worker split chat.test.mjs, or confirm I may edit product-design/.", true), "parent");
    assert_eq!(ops::infer_needs_kind("owner", false, "Legacy misclassified subagent pause", "Choose option A or B", true), "parent");
    assert_eq!(ops::infer_needs_kind("", false, "Only part of the requested removal was completed.", "Continue the scoped cleanup across remaining files.", true), "parent");
    assert_eq!(ops::infer_needs_kind("owner", false, "Need owner preference", "Choose option A or B", false), "owner");
    // 2. When a subagent pauses via mark_needs_gate, it tags needs_kind='harness', wakes parent via handoff, and frees its slot.
    let preq = hive.db.run("insert into requests(text, node, context, status, at) values('Parent work','mac','{\"folder\":\"/Users/you/hive\"}','done',?)", args!(now()));
    let pid = hive.add_task(preq, &json!({"title": "Parent session", "quote": "Parent work", "nodes": ["vm"], "mode": "direct"}));
    let paid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Parent session','idle',?,?)", args!(pid, now(), now()));
    hive.db.run("update tasks set agent_id=?, status='idle' where id=?", args!(paid, pid));
    let creq = hive.db.run("insert into requests(text, node, context, status, at) values('Child edit','vm',?,'done',?)", args!(json!({"parent_task_id": pid}).to_string(), now()));
    let cid = hive.add_task(creq, &json!({"title": "Child Web UI", "quote": "Child edit", "nodes": ["vm"], "mode": "direct"}));
    let caid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','subagent','Child Web UI','working',?,?)", args!(cid, now(), now()));
    hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(caid, cid));
    hive.mark_needs_gate(caid, cid, "Paused because the diff exceeded Hive's file-size or diff-growth guard.", "Verification failed 3 times.");
    let child_row = hive.db.get("select status, needs_is_error, needs_kind from tasks where id=?", args!(cid)).unwrap();
    assert_eq!((s(&child_row["status"]).as_str(), child_row["needs_is_error"].as_i64(), s(&child_row["needs_kind"]).as_str()), ("needs", Some(0), "harness"));
    let parent_handoff = hive.db.get("select text from log where task_id=? and who='handoff' order by id desc limit 1", args!(pid)).map(|r| s(&r["text"])).unwrap_or_default();
    assert!(parent_handoff.contains("Child Web UI") && parent_handoff.contains("paused (harness)"), "got: {parent_handoff}");
    // 3. Subagent calling ask_owner or end_turn(done=false, options=[...]) routes strictly to parent lead agent (never creates owner clarification).
    hive.db.run("update tasks set status='working', needs_kind='', why=null, need=null where id=?", args!(cid));
    hive.db.run("update agents set status='working' where id=?", args!(caid));
    let ask_msg = s(&hive.tool_inner("ask_owner", &json!({"question": "Confirm I may edit product-design/.", "grounded_in": "Web worker owns chat.test.mjs", "options": [{"label": "Edit it", "recommended": true}]}), caid, cid).unwrap());
    assert!(ask_msg.contains("parent lead agent"), "got: {ask_msg}");
    let after_ask = hive.db.get("select status, needs_kind from tasks where id=?", args!(cid)).unwrap();
    assert_eq!((s(&after_ask["status"]).as_str(), s(&after_ask["needs_kind"]).as_str()), ("needs", "parent"));
    assert!(ops::open_clarify_for(&hive, cid).is_null(), "subagent ask_owner must not create an owner clarification card");
    let parent_handoff2 = hive.db.get("select text from log where task_id=? and who='handoff' order by id desc limit 1", args!(pid)).map(|r| s(&r["text"])).unwrap_or_default();
    assert!(parent_handoff2.contains("Confirm I may edit product-design/"), "got: {parent_handoff2}");
    // 4. Startup reconcile heals legacy misclassified subagent needs_kind='owner' rows without live pending approvals into 'parent'.
    hive.db.run("update tasks set status='needs', needs_kind='owner' where id=?", args!(cid));
    hive.reconcile_statuses();
    assert_eq!(s(&hive.db.get("select needs_kind from tasks where id=?", args!(cid)).unwrap()["needs_kind"]), "parent");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn completed_checklist_and_external_tasks_never_reopen_or_stay_stuck_working() {
    let state = std::env::temp_dir().join(format!("hive-completed-running-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Visitor counts','mac','{}','done',?)", args!(ts));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(0,'agy','worker','Sinosphere','working',?,?)", args!(ts, ts));
    let t_done_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated,completed_at) values(?,'sinosphere-sans','Compare visitor counts','visitor counts','done',?,'checklist','Peak 50k vs current 13k.',?,?,?)", args!(req, aid, ts, ts, ts));
    let t_active_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'sinosphere-sans','Fix audio','audio','working',?,'checklist',?,?)", args!(req, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_done_ck, aid));

    // 1. Follow-up message targeting a completed checklist task must NOT reopen it to working (nor wake done anchor).
    hive.message_task_with_followup(t_done_ck, 0, "> Follow up on \"Compare visitor counts\"\n\nWhat about mobile?", "owner", t_done_ck).unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_done_ck)).unwrap()["status"]), "done");
    hive.message_task(t_active_ck, 0, "Check staging too", "owner").unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_done_ck)).unwrap()["status"]), "done");

    // 2. Follow-up message targeting a completed external task in a multi-task session must NOT reopen it to working.
    let ext_tid = hive.add_task(0, &json!({"title":"Fix drop-zone UX","quote":"drop-zone","mode":"external","agent":"antigravity:ext-done-1"}));
    let ext_aid = hive.db.get("select agent_id from tasks where id=?", args!(ext_tid)).unwrap()["agent_id"].as_i64().unwrap();
    hive.end_task(ext_tid, &json!({"done":true,"outcome":"Drop-zone fixed."})).unwrap();
    let _ext_new = hive.add_task(0, &json!({"title":"1080p decode speed","quote":"1080p","mode":"external","agent":"antigravity:ext-done-1"}));
    hive.message_task(ext_tid, 0, "Also check 1080p decode", "owner").unwrap();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(ext_tid)).unwrap()["status"]), "done");

    // 3. Reconcile heals ANY stuck completed checklist or external task (even the newest one while agent is working),
    // and external_check_in never flips a completed task back to working.
    hive.db.run("update tasks set status='working' where id in (?,?)", args!(t_done_ck, ext_tid));
    hive.reconcile_statuses();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_done_ck)).unwrap()["status"]), "done");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(ext_tid)).unwrap()["status"]), "done");
    hive.db.run("update tasks set status='idle' where id=?", args!(ext_tid));
    hive.external_check_in(ext_aid);
    assert_ne!(s(&hive.db.get("select status from tasks where id=?", args!(ext_tid)).unwrap()["status"]), "working");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn ask_owner_and_end_turn_require_or_preserve_exact_task_without_clobbering_siblings() {
    let state = std::env::temp_dir().join(format!("hive-ask-target-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Fix Small Seal, fix audio, evaluate V5 scale','mac','{}','done',?)", args!(ts));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(0,'agy','worker','Sinosphere','working',?,?)", args!(ts, ts));
    let t_seal = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'sinosphere-sans','Fix Small Seal legibility','Fix Small Seal','working',?,'checklist',?,?)", args!(req, aid, ts, ts));
    let t_audio = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'sinosphere-sans','Fix modal audio','fix audio','working',?,'checklist',?,?)", args!(req, aid, ts, ts));
    let t_v5 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated,completed_at) values(?,'sinosphere-sans','Evaluate V5 scale','evaluate V5 scale','done',?,'checklist','Measured 45M-50M knee.',?,?,?)", args!(req, aid, ts, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_seal, aid));

    // 1. Schema exposes explicit `task` parameter on ask_owner.
    let ask_schema = crate::hive::tool_schema::worker(&[]).into_iter().find(|t| t["name"] == "ask_owner").unwrap();
    assert!(ask_schema["inputSchema"]["properties"].get("task").is_some());

    // 2. With 2+ open checklist tasks, ask_owner WITHOUT `task` is rejected and does NOT touch t_seal.
    let err = hive.tool_inner("ask_owner", &json!({"question":"Lock in 45M V5 recipe?","grounded_in":"Checked writer depth","options":[{"label":"Yes","recommended":true}]}), aid, t_seal).unwrap_err();
    assert!(err.contains("Ambiguous target task") && err.contains(&format!("#{t_seal}")) && err.contains(&format!("#{t_audio}")), "got: {err}");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_seal)).unwrap()["status"]), "working");

    // 3. Explicit `task=t_v5` routes ask_owner ONLY to t_v5, and subsequent after_turn(t_seal) does NOT clobber t_seal!
    let other_tid = hive.db.run("insert into tasks(request_id,title,status,agent_id,mode,at,updated) values(0,'Other session','working',999,'direct',?,?)", args!(ts, ts));
    assert!(hive.tool_inner("ask_owner", &json!({"task":other_tid,"question":"Cross-session?","grounded_in":"x","options":[{"label":"No"}]}), aid, t_seal).unwrap_err().contains("does not belong"));
    let ok = hive.tool_inner("ask_owner", &json!({"task":t_v5,"question":"Lock in 45M V5 recipe?","grounded_in":"Checked writer depth","options":[{"label":"Lock in 45M V5","recommended":true},{"label":"Stay on V4"}]}), aid, t_seal).unwrap();
    assert!(s(&ok).contains(&format!("#{t_v5}")));
    hive.after_turn(aid, t_seal, "completed", None);
    let seal_row = hive.db.get("select status, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where id=?", args!(t_seal)).unwrap();
    let v5_row = hive.db.get("select status, coalesce(need,'') as need from tasks where id=?", args!(t_v5)).unwrap();
    assert_eq!((s(&seal_row["status"]).as_str(), s(&seal_row["need"]).as_str(), s(&seal_row["outcome"]).as_str()), ("working", "", ""));
    assert_eq!((s(&v5_row["status"]).as_str(), s(&v5_row["need"]).as_str(), ops::open_clarify_for(&hive, t_v5)["options"].as_array().map(Vec::len)), ("needs", "Lock in 45M V5 recipe?", Some(2)));
    assert!(ops::open_clarify_for(&hive, t_seal).is_null());

    // 4. end_tasks(task=t_audio, done=false) followed by end_turn(done=false) parks cleanly without clobbering t_seal!
    hive.db.run("update tasks set status='done' where id=?", args!(t_v5));
    hive.with_evidence_mut(aid, |ev| ev.turn_started_at = now());
    hive.tool_inner("end_tasks", &json!({"task":t_audio,"done":false,"why":"Audio asset missing","need":"Use edge TTS or MP3?","options":[{"label":"MP3","recommended":true}]}), aid, t_seal).unwrap();
    hive.last.lock().unwrap().insert(aid, json!({"done":false,"reply":"Asked about audio format.","why":"Audio asset missing","need":"Use edge TTS or MP3?","options":[{"label":"MP3","recommended":true}],"human_required":true}).to_string());
    hive.after_turn(aid, t_seal, "completed", None);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_seal)).unwrap()["status"]), "working");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_audio)).unwrap()["status"]), "needs");
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "idle");

    // 5. Explicit `task` on end_turn(done=false) routes directly to that target task without clobbering t_seal.
    hive.db.run("update tasks set status='working' where id=?", args!(t_audio));
    hive.last.lock().unwrap().insert(aid, json!({"done":false,"task":t_audio,"reply":"Confirm audio","why":"Checked staging","need":"Ship audio fix?","options":[{"label":"Ship","recommended":true}],"human_required":true}).to_string());
    hive.after_turn(aid, t_seal, "completed", None);
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(t_seal)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from tasks where id=?", args!(t_audio)).unwrap()["status"]).as_str()), ("working", "needs"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn end_tasks_preserves_existing_outcome_when_omitted_or_keep_outcome_set() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let prompt = "Check fresh item, propose script names, and draft outline.";
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,'{\"project\":\"demo\"}','direct','')", args!(prompt));
    let root = hive.add_task(req, &json!({"title":"Script naming","quote":prompt,"project":"demo","nodes":["vm"],"status":"working"}));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Naming','working',1,1)", args!(root));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let add = |t: &str, q: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":t,"quote":q,"estimated_mins":5}), aid, root).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let rev_cnt = |tid: i64| hive.db.get("select count(*) as c from task_outcome_revisions where task_id=?", args!(tid)).unwrap()["c"].as_i64().unwrap();
    let end_t = crate::hive::tool_schema::worker(&[]).into_iter().find(|t| t["name"] == "end_tasks").unwrap();
    assert!(end_t["inputSchema"]["properties"].get("keep_outcome").is_some() && end_t["inputSchema"]["properties"]["tasks"]["items"]["properties"].get("keep_outcome").is_some() && s(&end_t["description"]).contains("keep_outcome: true"));

    // 1. Fresh task with no saved outcome rejects omitted outcome.
    assert!(hive.tool_inner("end_tasks", &json!({"task": add("Fresh item", "Check fresh item"), "done": true}), aid, root).is_err());

    // 2. Saved proposal + owner review/reply closes cleanly with omitted outcome (0 revisions, stays read).
    let (t_prop, proposal) = (add("Propose names for new script", "propose script names"), "Proposed 4 name candidates:\n1. AlphaScript\n2. BetaScript\n3. GammaScript (Recommended)\n4. DeltaScript");
    hive.tool_inner("end_tasks", &json!({"task":t_prop,"done":false,"outcome":proposal,"why":"Need owner choice","need":"Pick a name","options":[{"label":"GammaScript","recommended":true},{"label":"AlphaScript"}]}), aid, root).unwrap();
    let old_upd = hive.db.get("select updated from tasks where id=?", args!(t_prop)).unwrap()["updated"].as_i64().unwrap();
    hive.db.run("update tasks set reviewed_at=? where id=?", args!(old_upd, t_prop));
    hive.message_task(t_prop, 0, "Let's name it GammaScript", "owner").unwrap();
    let res: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_prop,"done":true}), aid, root).unwrap())).unwrap();
    let row = hive.db.get("select status, outcome, reviewed_at, updated from tasks where id=?", args!(t_prop)).unwrap();
    assert_eq!((&res["updated"][0]["kept_outcome"], s(&row["status"]).as_str(), s(&row["outcome"]).as_str(), rev_cnt(t_prop)), (&json!(true), "done", proposal, 0));
    assert!(row["reviewed_at"].as_i64().unwrap() > 0 && row["reviewed_at"].as_i64().unwrap() >= row["updated"].as_i64().unwrap());

    // 3. Explicit keep_outcome on unreviewed, unanswered sibling preserves outcome (0 revisions) while keeping reviewed_at == 0.
    let (t_unseen, unseen_out) = (add("Unseen draft", "draft outline"), "Completed outline draft with 3 sections ready for review.");
    hive.tool_inner("end_tasks", &json!({"task":t_unseen,"done":false,"outcome":unseen_out,"why":"Waiting","need":"Review outline","options":[{"label":"Looks good","recommended":true}]}), aid, root).unwrap();
    hive.tool_inner("end_tasks", &json!({"task":t_unseen,"done":true,"keep_outcome":true,"outcome":"Ignored housekeeping text"}), aid, root).unwrap();
    let urow = hive.db.get("select status, outcome, reviewed_at from tasks where id=?", args!(t_unseen)).unwrap();
    assert_eq!((s(&urow["status"]).as_str(), s(&urow["outcome"]).as_str(), urow["reviewed_at"].as_i64(), rev_cnt(t_unseen)), ("done", unseen_out, Some(0), 0));
}

#[test]
fn end_tasks_suppresses_boilerplate_recap_closures_and_keeps_substantive_updates() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let prompt = "Propose names for script, add index migration, and ship theme patch.";
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,'{\"project\":\"demo\"}','direct','')", args!(prompt));
    let root = hive.add_task(req, &json!({"title":"Script naming","quote":prompt,"project":"demo","nodes":["vm"],"status":"working"}));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Naming','working',1,1)", args!(root));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let add = |t: &str, q: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":t,"quote":q,"estimated_mins":10}), aid, root).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let rev_cnt = |tid: i64| hive.db.get("select count(*) as c from task_outcome_revisions where task_id=?", args!(tid)).unwrap()["c"].as_i64().unwrap();

    // 1. Answered decision task + follow-up sibling closed with housekeeping recap keeps original proposal, 0 revisions, and stays read.
    let (t_dec, orig_proposal) = (add("Propose names for this new script", "Propose names for script"), "Proposed 4 name candidates:\n1. AlphaScript\n2. BetaScript\n3. GammaScript (Recommended)\n4. DeltaScript\n\nReply with your pick.");
    hive.tool_inner("end_tasks", &json!({"task":t_dec,"done":false,"outcome":orig_proposal,"why":"Need name selection","need":"Choose script name","options":[{"label":"GammaScript","recommended":true},{"label":"AlphaScript"}]}), aid, root).unwrap();
    hive.message_task(t_dec, 0, "> Follow up on \"Propose names...\" let's just name it GammaScript", "owner").unwrap();
    assert!(add("Rename the script to GammaScript", "let's just name it GammaScript") > t_dec);
    let r1: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_dec,"done":true,"outcome":"Proposed 4 script names; owner chose GammaScript, saved as a standing project naming rule, and cleared the one-off decision view."}), aid, root).unwrap())).unwrap();
    let dec = hive.db.get("select status, outcome, reviewed_at, updated from tasks where id=?", args!(t_dec)).unwrap();
    assert_eq!((&r1["updated"][0]["kept_outcome"], s(&dec["status"]).as_str(), s(&dec["outcome"]).as_str(), rev_cnt(t_dec)), (&json!(true), "done", orig_proposal, 0));
    assert!(dec["reviewed_at"].as_i64().unwrap() > 0 && dec["reviewed_at"].as_i64().unwrap() >= dec["updated"].as_i64().unwrap());

    // 2. Genuine substantive execution deliverable updates outcome, archives v1, and marks unread (reviewed_at == 0).
    let (t_exec, plan_v1, exec_v2) = (add("Add search index migration", "add index migration"), "Proposed migration plan:\n1. Add composite index on orders\n2. Update pagination\n3. Run suite.", "Implemented composite index in migrations/014_orders_idx.sql, updated src/orders.rs, and verified all 48 tests pass (p95 420ms -> 11ms).");
    hive.tool_inner("end_tasks", &json!({"task":t_exec,"done":false,"outcome":plan_v1,"why":"Need go-ahead","need":"Approve migration plan","options":[{"label":"Approve & build","recommended":true},{"label":"Skip"}]}), aid, root).unwrap();
    hive.message_task(t_exec, 0, "Approved, go ahead and implement it.", "owner").unwrap();
    let r2: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_exec,"done":true,"outcome":exec_v2}), aid, root).unwrap())).unwrap();
    let ex = hive.db.get("select status, outcome, reviewed_at from tasks where id=?", args!(t_exec)).unwrap();
    assert_eq!((r2["updated"][0].get("kept_outcome").is_none(), s(&ex["status"]).as_str(), s(&ex["outcome"]).as_str(), ex["reviewed_at"].as_i64(), rev_cnt(t_exec)), (true, "done", exec_v2, Some(0), 1));

    // 3. New rich deliverable (outcome_diff) always updates outcome, archives v1, and marks unread.
    let (t_rich, diff) = (add("Ship theme patch", "ship theme patch"), "--- a/theme.css\n+++ b/theme.css\n@@ -1 +1 @@\n-color: #fff;\n+color: #e5e7eb;\n");
    hive.tool_inner("end_tasks", &json!({"task":t_rich,"done":false,"outcome":"Proposed dark mode palettes A and B.","why":"Need palette","need":"Pick A or B","options":[{"label":"A","recommended":true},{"label":"B"}]}), aid, root).unwrap();
    hive.message_task(t_rich, 0, "Go with A", "owner").unwrap();
    hive.tool_inner("end_tasks", &json!({"task":t_rich,"done":true,"outcome":"Owner chose A; applied palette patch.","outcome_diff":diff}), aid, root).unwrap();
    let rr = hive.db.get("select outcome_diff, reviewed_at from tasks where id=?", args!(t_rich)).unwrap();
    assert_eq!((s(&rr["outcome_diff"]).as_str(), rr["reviewed_at"].as_i64(), rev_cnt(t_rich)), (diff.trim(), Some(0), 1));
}

#[test]
fn verifier_prompt_forbids_shell_and_handoff_resume_drop_manage_only_child_subagents() {
    // 1. Read-only independent verifier prompt explicitly bans shell commands and file edits while allowing read_file.
    let vp = Hive::VERIFIER_PROMPT;
    assert!(vp.contains("run_command") && vp.contains("bash") && vp.contains("read_file") && vp.contains("NEVER modify files"));

    // 2. handoff schema exposes send|list|reconfigure|resume|drop.
    let h_schema = crate::hive::tool_schema::worker(&[]).into_iter().find(|t| t["name"] == "handoff").unwrap();
    let act_desc = s(&h_schema["inputSchema"]["properties"]["action"]["description"]);
    assert!(act_desc.contains("resume") && act_desc.contains("drop"));

    // 3. Parent can resume (with optional model/effort + text) and drop its own child subagent, but NOT an unrelated project's task.
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','ParentA','working',1,1)", &[]);
    let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'proj-a','Parent A','Parent A','[\"vm\"]','working',?,'direct',1,1)", args!(p_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));

    let c_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Child',?,'direct','')", args!(json!({"parent_task_id": p_tid, "project": "proj-a"}).to_string()));
    let c_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','ChildA','idle',1,1)", &[]);
    let c_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_is_error,needs_kind,why,need,agent_id,mode,provider,effort,at,updated) values(?,'proj-a','Child A','Child A','[\"vm\"]','needs',1,'error','Failed turn','Retry',?,'direct','codex','medium',1,1)", args!(c_rid, c_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(c_tid, c_aid));

    let o_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','OtherB','idle',1,1)", &[]);
    let o_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'proj-b','Other B','Other B','[\"vm\"]','needs',?,'direct',1,1)", args!(o_aid));
    hive.db.run("update agents set task_id=? where id=?", args!(o_tid, o_aid));

    // Unrelated project task is denied for both resume and drop.
    assert!(hive.tool_inner("handoff", &json!({"action":"resume","task":o_tid}), p_aid, p_tid).is_err());
    assert!(hive.tool_inner("handoff", &json!({"action":"drop","task":o_tid}), p_aid, p_tid).is_err());

    // Parent resumes its own child subagent with effort override + recovery text.
    let res_r: Value = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action":"resume","task":c_tid,"effort":"high","text":"Retry using read-only check"}), p_aid, p_tid).unwrap())).unwrap();
    assert_eq!((res_r["ok"].as_bool(), res_r["resumed"].as_i64(), res_r["reconfigured"].as_bool()), (Some(true), Some(c_tid), Some(true)));
    let c_row = hive.db.get("select status, effort from tasks where id=?", args!(c_tid)).unwrap();
    assert_eq!(s(&c_row["effort"]), "high");
    assert!(hive.db.get("select 1 from log where task_id=? and instr(text,'Retry using read-only check')>0", args!(c_tid)).is_some());

    // Parent drops superseded child subagent.
    let res_d: Value = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action":"drop","task":c_tid}), p_aid, p_tid).unwrap())).unwrap();
    assert_eq!((res_d["ok"].as_bool(), res_d["dropped"].as_i64()), (Some(true), Some(c_tid)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(c_tid)).unwrap()["status"]), "dropped");
}

#[test]
fn cross_project_global_resource_queue_discovery_and_native_cloud_worker_autowake() {
    // 1. Global resource footprint classification.
    for tag in ["gpu:colab", "quota:gemini", "compute:a100", "resource:tpu-v5", "provider:openai", "device:mac", "account:main", "deploy:prod", "env:staging", "service:api", "lock:db"] {
        assert!(Hive::is_global_resource_footprint(tag), "expected global: {tag}");
    }
    for local in ["src/main.rs", "c:\\code\\app.rs", "c:/code/app.rs", "schema:users", "build:web", "gpu:", "gpu:/tmp", ""] {
        assert!(!Hive::is_global_resource_footprint(local), "expected local: {local}");
    }

    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let mk_session = |proj: &str, folder: &str, name: &str, prompt: &str| -> (i64, i64) {
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,?,'direct','')", args!(prompt, json!({"project": proj, "folder": folder}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker',?,'working',1,1)", args!(name));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,?,?,?,'[\"vm\"]','working',?,'direct',1,1)", args!(req, proj, name, prompt, aid));
        hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
        (aid, root)
    };
    let (aid_a, root_a) = mk_session("proj-a", "/tmp/proj-a", "Worker A", "Train model on colab and edit src/app.rs");
    let (aid_b, root_b) = mk_session("proj-b", "/tmp/proj-b", "Worker B", "Edit src/app.rs and run colab eval");
    let (aid_c, root_c) = mk_session("proj-c", "/tmp/proj-c", "Worker C", "Run colab benchmark");

    // Project A holds `gpu:colab` and local file `src/app.rs`.
    let add_a: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Train model","quote":"Train model on colab","estimated_mins":15,"writes":["gpu:colab","src/app.rs"]}), aid_a, root_a).unwrap())).unwrap();
    let tid_a = add_a["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!(s(&add_a["tasks"][0]["status"]), "open");

    // Project B editing its own `src/app.rs` does NOT serialize against Project A's file footprint.
    let add_b_file: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Edit local app","quote":"Edit src/app.rs","estimated_mins":5,"writes":["src/app.rs"]}), aid_b, root_b).unwrap())).unwrap();
    assert_eq!(s(&add_b_file["tasks"][0]["status"]), "open");
    assert!(add_b_file["tasks"][0].get("auto_depends_on").is_none());

    // Project B requesting shared `gpu:colab` auto-serializes after Project A with `[proj-a]` + `gpu:colab` label!
    let add_b_gpu: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Eval model","quote":"run colab eval","estimated_mins":10,"writes":["gpu:colab"]}), aid_b, root_b).unwrap())).unwrap();
    let tid_b = add_b_gpu["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!((s(&add_b_gpu["tasks"][0]["status"]).as_str(), &add_b_gpu["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([tid_a])));
    let prog_b = s(&hive.db.get("select progress from tasks where id=?", args!(tid_b)).unwrap()["progress"]);
    assert!(prog_b.contains("[proj-a]") && prog_b.contains("Train model") && prog_b.contains("gpu:colab"), "got: {prog_b}");

    // Project C requesting `gpu:colab` chains FIFO after Project B even while Agent B is idle waiting_on!
    hive.db.run("update agents set status='idle' where id=?", args!(aid_b));
    let add_c_gpu: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Benchmark model","quote":"Run colab benchmark","estimated_mins":10,"writes":["gpu:colab"]}), aid_c, root_c).unwrap())).unwrap();
    let deps_c = add_c_gpu["tasks"][0]["auto_depends_on"].as_array().unwrap();
    assert!(deps_c.contains(&json!(tid_a)) && deps_c.contains(&json!(tid_b)), "expected FIFO chain [A, B], got {deps_c:?}");

    // handoff(action="list") from Project B discovers Project A's active_tasks and shared resource `gpu:colab`.
    let hlist: Vec<Value> = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action":"list"}), aid_b, root_b).unwrap())).unwrap();
    let pa_row = hlist.iter().find(|r| s(&r["project"]) == "proj-a").expect("proj-a session in handoff list");
    assert!(pa_row["resources"].as_array().unwrap().contains(&json!("gpu:colab")));
    assert!(pa_row["active_tasks"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(tid_a)));

    // dep_wait_label includes `[proj-a]` for cross-project dep and omits it for same-project dep.
    assert!(hive.dep_wait_label(&[tid_a], "proj-b").unwrap().contains("[proj-a] Train model"));
    assert!(!hive.dep_wait_label(&[tid_a], "proj-a").unwrap().contains("[proj-a]"));

    // When Project A's task finishes, native Hive Cloud worker B (idle on `waiting_on` checklist task) is immediately woken via `hive-dependency`!
    hive.tool_inner("end_tasks", &json!({"task":tid_a,"done":true,"outcome":"Trained checkpoint v1 on colab."}), aid_a, root_a).unwrap();
    let row_b = hive.db.get("select status from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!(s(&row_b["status"]), "working");
    assert!(hive.db.get("select 1 from log where agent_id=? and task_id=? and who='hive-dependency' and instr(text,'UNBLOCKED')>0", args!(aid_b, tid_b)).is_some());
    assert!(hive.db.get("select 1 from log where agent_id=? and who='model input' and instr(text,'UNBLOCKED')>0", args!(aid_b)).is_some());
}

#[test]
fn bug_class_end_tasks_dedup_cross_project_sweep_surfacing_and_nudge() {
    let base = std::env::temp_dir().join(format!("hive-bug-class-test-{}", std::process::id()));
    let (state, dir_a, dir_b, dir_c) = (base.join("state"), base.join("alpha-app"), base.join("beta-app"), base.join("gamma-app"));
    std::fs::remove_dir_all(&base).ok();
    for d in [state.join("files"), dir_a.join("src"), dir_b.join("src"), dir_b.join("node_modules/pkg"), dir_b.join(".git/hooks"), dir_b.join("target/debug"), dir_c.join("src")] { std::fs::create_dir_all(d).unwrap(); }
    for (p, c) in [(dir_a.join("src/poll.ts"), "stalePollOverwrite(state);\n"), (dir_b.join("src/poller.ts"), "// sib\nstalePollOverwrite(next);\n"), (dir_b.join("node_modules/pkg/index.js"), "stalePollOverwrite(ign);\n"), (dir_b.join(".git/hooks/pre-commit"), "stalePollOverwrite(ign);\n"), (dir_b.join("target/debug/out.rs"), "stalePollOverwrite(ign);\n"), (dir_c.join("src/clean.ts"), "export const ok = 1;\n")] { std::fs::write(p, c).unwrap(); }
    std::fs::write(dir_b.join("src/blob.dat"), b"\x00\x01stalePollOverwrite(bin)\n").unwrap();
    let hive = Hive::new(Db::open(":memory:"), state, None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let w = hive.tools_for(&["vm".into()]); let et = w.iter().find(|t| t["name"] == "end_tasks").unwrap();
    assert!(et["inputSchema"]["properties"].get("bug_class").is_some() && et["inputSchema"]["properties"]["tasks"]["items"]["properties"].get("bug_class").is_some() && s(&et["description"]).contains("bug_class") && s(&w.iter().find(|t| t["name"] == "objects").unwrap()["description"]).contains("bug_class"));
    for (sl, p) in [("alpha-app", &dir_a), ("beta-app", &dir_b), ("gamma-app", &dir_c)] { hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values(?,?,'','[]','active',?,10)", args!(sl, sl, p.to_string_lossy().as_ref())); }
    let mk = |proj: &str, dir: &std::path::Path, name: &str, pr: &str| { let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,?,'direct','')", args!(pr, json!({"project":proj,"folder":dir.to_string_lossy()}).to_string())); let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker',?,'working',1,1)", args!(name)); let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,?,?,?,'[\"vm\"]','working',?,'direct',1,1)", args!(req, proj, name, pr, aid)); hive.db.run("update agents set task_id=? where id=?", args!(root, aid)); (aid, root) };
    let (((aid_a, root_a), (aid_b, root_b), (aid_c, root_c)), call) = ((mk("alpha-app", &dir_a, "Alpha", "Fix stale poll overwrite, fix cache race, and summarize roadmap"), mk("beta-app", &dir_b, "Beta", "Audit poller state handling"), mk("gamma-app", &dir_c, "Gamma", "Check poller sync")), |name: &str, a: Value, aid: i64, r: i64| serde_json::from_str::<Value>(&s(&hive.tool_inner(name, &a, aid, r).unwrap())).unwrap());
    let tid_a = call("add_tasks", json!({"title":"Fix stale poll overwrite","quote":"Fix stale poll overwrite","estimated_mins":10}), aid_a, root_a)["tasks"][0]["id"].as_i64().unwrap();
    let end_res = call("end_tasks", json!({"task":tid_a,"done":true,"outcome":"Guarded poll responses with monotonic sequence check.","bug_class":{"title":"Stale background poll overwrites optimistic UI","invariant":"Background state polls must ignore responses older than the latest local mutation sequence.","detection_pattern":"stalePollOverwrite(*","stack_layers":["web","desktop"],"sibling_sweep":["alpha-app/src/poll.ts"],"prevention_guard":"Add monotonic sequence unit test rejecting stale poll snapshots.","applies_globally":true}}), aid_a, root_a);
    let (bc_id, aff) = (end_res["updated"][0]["bug_class"]["id"].as_i64().unwrap(), end_res["updated"][0]["bug_class"]["affected_projects"].as_array().unwrap());
    assert_eq!((bc_id > 0, s(&end_res["updated"][0]["bug_class"]["scope"]).as_str(), end_res["updated"][0]["bug_class"]["deduplicated"].as_bool(), aff.len(), s(&aff[0]["project"]).as_str(), &aff[0]["matches"], hive.db.all("select text from messages where to_task=? and kind='advisory'", args!(root_b)).iter().any(|m| s(&m["text"]).contains("src/poller.ts:2"))), (true, "global", Some(false), 1, "beta-app", &json!(["src/poller.ts:2"]), true));
    let dup = call("objects", json!({"action":"put","kind":"bug_class","scope":"global","title":"Stale background poll overwrites optimistic UI!","data":{"invariant":"Background state polls must ignore responses older than the latest local mutation sequence.","detection_pattern":"stalePollOverwrite(*","stack_layers":["mobile"],"applies_globally":true}}), aid_a, root_a);
    assert_eq!((dup["id"].as_i64(), dup["deduplicated"].as_bool(), dup["data"]["occurrences"].as_i64(), ops::list_objects(&hive, "bug_class", "", "open", "", 20).len(), hive.db.all("select id from messages where to_task=? and kind='advisory'", args!(root_b)).len()), (Some(bc_id), Some(true), Some(2), 1, 1));
    hive.upsert_bug_class(&json!({"title":"Alpha local parser edge","invariant":"Alpha parser must reject trailing commas."}), "alpha-app", "", tid_a, "test", false).unwrap();
    let (add_b, add_c) = (call("add_tasks", json!({"title":"Audit poller state handling","quote":"Audit poller state handling","estimated_mins":8}), aid_b, root_b), call("add_tasks", json!({"title":"Check poller sync","quote":"Check poller sync","estimated_mins":5}), aid_c, root_c));
    assert_eq!((add_b["bug_classes"].as_array().unwrap().len(), add_b["bug_classes"][0]["id"].as_i64(), &add_b["bug_classes"][0]["matched_in_project"], add_c["bug_classes"].as_array().unwrap().len(), add_c["bug_classes"][0]["id"].as_i64(), add_c["bug_classes"][0].get("matched_in_project").is_none()), (1, Some(bc_id), &json!(["src/poller.ts:2"]), 1, Some(bc_id), true));
    let start_b = call("start_tasks", json!({"task": add_b["tasks"][0]["id"]}), aid_b, root_b);
    assert_eq!((start_b["bug_classes"][0]["id"].as_i64(), &start_b["bug_classes"][0]["matched_in_project"]), (Some(bc_id), &json!(["src/poller.ts:2"])));
    assert!(Hive::validate_bug_class_pattern("error").is_none() && Hive::validate_bug_class_pattern("***").is_none() && Hive::validate_bug_class_pattern("(?i)stalePollOverwrite(*|rawTokenEcho").is_some());
    let (tid_qa, tid_b2, tid_b3) = (call("add_tasks", json!({"title":"Summarize roadmap","quote":"summarize roadmap","estimated_mins":3}), aid_a, root_a)["tasks"][0]["id"].as_i64().unwrap(), call("add_tasks", json!({"title":"Fix cache race","quote":"fix cache race","estimated_mins":8}), aid_a, root_a)["tasks"][0]["id"].as_i64().unwrap(), call("add_tasks", json!({"title":"Fix batch poll leak","quote":"Fix stale poll overwrite","estimated_mins":6}), aid_a, root_a)["tasks"][0]["id"].as_i64().unwrap());
    assert!(call("end_tasks", json!({"task":tid_qa,"done":true,"outcome":"Summarized Q3 milestones."}), aid_a, root_a)["updated"][0].get("bug_class_hint").is_none());
    hive.with_evidence_mut(aid_a, |ev| { ev.edited = true; ev.turn_started_at = now() + 10_000; });
    assert!(hive.tool_inner("end_tasks", &json!({"task":tid_b2,"done":true,"outcome":"Fixed cache race with mutex guard."}), aid_a, root_a).unwrap_err().contains("Bug-fix generalization gate"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":tid_b2,"done":true,"outcome":"Fixed cache race with mutex guard.","not_a_bug_class_reason":"one-off"}), aid_a, root_a).unwrap_err().contains("not_a_bug_class_reason"));
    assert!(s(&call("end_tasks", json!({"task":tid_b2,"done":true,"outcome":"Fixed cache race with mutex guard.","not_a_bug_class_reason":"One-off stale staging cache key purged on single test host"}), aid_a, root_a)["updated"][0]["not_a_bug_class_reason"]).contains("staging cache"));
    let batch_res = call("end_tasks", json!({"tasks":[{"task":tid_b3,"done":true,"outcome":"Audited batch poller."}], "bug_class":{"title":"Stale background poll overwrites optimistic UI","invariant":"Background state polls must ignore responses older than the latest local mutation sequence.","applies_globally":true}}), aid_a, root_a);
    assert_eq!((batch_res["updated"][0]["bug_class"]["id"].as_i64(), batch_res["updated"][0]["bug_class"]["deduplicated"].as_bool(), batch_res["updated"][0].get("bug_class_hint").is_none()), (Some(bc_id), Some(true), true));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn task_outcome_alignment_generalization_protocol_open_add_tasks_and_repause_symmetry() {
    let state = std::env::temp_dir().join(format!("hive-align-gen-test-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(state.join("files")).unwrap(); std::fs::write(state.join("files").join("card.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let prompt = "Capture screenshots of billing modal, fix wrong pronunciation audio for entry #42, fix validation rule for phone filter, check latency regression across runs, and review deploy checklist.";
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','',?,'{\"project\":\"demo-app\",\"folder\":\"/tmp/demo-app\"}','direct','')", args!(prompt));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Demo','working',1,1)", &[]);
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-app','Demo root',?,'[\"vm\"]','working',?,'direct',1,1)", args!(req, prompt, aid));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    let call = |name: &str, a: Value| serde_json::from_str::<Value>(&s(&hive.tool_inner(name, &a, aid, root).unwrap())).unwrap();
    let et_p = &hive.tools_for(&["vm".into()]).into_iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"]["properties"]["bug_class"]["properties"];
    assert!(["category", "upstream_source", "population_audit_cmd", "affected_count"].iter().all(|k| et_p.get(*k).is_some()));
    assert_eq!(s(&call("objects", json!({"action":"put","kind":"project_lineage","title":"Generated audio pipeline","data":{"surface":"entry_audio_player","upstream_generator":"scripts/synth_audio.py","sibling_surfaces":["review_card","mobile_sheet"],"audit_cmd":"python3 scripts/audit_audio.py --dry-run"}}))["scope"]), "project:demo-app");
    let b = call("add_tasks", json!({"tasks":[{"title":"Capture screenshots of billing modal","quote":"Capture screenshots of billing modal","estimated_mins":5},{"title":"Fix wrong pronunciation audio for entry #42","quote":"fix wrong pronunciation audio for entry #42","estimated_mins":8},{"title":"Check latency regression across runs","quote":"check latency regression across runs","estimated_mins":4},{"title":"Review deploy checklist","quote":"review deploy checklist","estimated_mins":4}]}));
    let ts = b["tasks"].as_array().unwrap();
    let (t_shot, t_audio, t_lat, t_dep) = (ts[0]["id"].as_i64().unwrap(), ts[1]["id"].as_i64().unwrap(), ts[2]["id"].as_i64().unwrap(), ts[3]["id"].as_i64().unwrap());
    let st = call("start_tasks", json!({"task": t_audio}));
    assert_eq!((t_shot, s(&ts[0]["status"]).as_str(), s(&ts[1]["status"]).as_str(), s(&ts[2]["status"]).as_str(), s(&ts[3]["status"]).as_str(), hive.db.get("select started_at from tasks where id=?", args!(t_audio)).unwrap()["started_at"].as_i64().unwrap() > 0, s(&b["generalization_protocol"]["category"]).as_str(), b["generalization_protocol"]["scope_card_template"]["options"].as_array().unwrap().len(), s(&b["project_lineage"][0]["upstream_generator"]).as_str(), s(&st["generalization_protocol"]["category"]).as_str(), s(&st["project_lineage"][0]["surface"]).as_str()), (root, "working", "open", "open", "open", true, "upstream_generator", 3, "scripts/synth_audio.py", "upstream_generator", "entry_audio_player"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_shot,"done":true,"outcome":"Updated billing modal layout cleanly."}), aid, root).unwrap_err().contains("visual proof") && hive.tool_inner("end_tasks", &json!({"task":t_lat,"done":true,"outcome":"Done."}), aid, root).unwrap_err().contains("generic filler") && hive.tool_inner("end_tasks", &json!({"task":t_lat,"done":true,"outcome":"Updated footer palette colors and pushed stylesheet adjustments to staging."}), aid, root).unwrap_err().contains("does not appear to address"));
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_lat,"done":true,"outcome":"Yes — 42ms p99 across 3 runs."}), aid, root).is_ok() && hive.tool_inner("end_tasks", &json!({"task":t_shot,"done":true,"outcome":"Captured billing modal preview.\n\n![Billing](/api/files/card.png)"}), aid, root).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task":t_audio,"done":true,"outcome":"Patched pronunciation audio synthesis for entry #42.","outcome_diff":"diff --git a/src/audio.py b/src/audio.py\n+++ b/src/audio.py\n@@ -1,0 +2,2 @@\n+if entry_id == 42:\n+    return 'override.mp3'\n"}), aid, root).unwrap_err().contains("Bug-fix generalization gate"));
    assert!(s(&call("end_tasks", json!({"task":t_audio,"done":true,"outcome":"Patched pronunciation audio synthesis for entry #42.","outcome_diff":"diff --git a/src/audio.py b/src/audio.py\n+++ b/src/audio.py\n@@ -1,0 +2,2 @@\n+if entry_id == 42:\n+    return 'override.mp3'\n","not_a_bug_class_reason":"Legacy override probe verified only on single fixture test"}))["updated"][0]["not_a_bug_class_reason"]).contains("fixture"));
    let t_val = call("add_tasks", json!({"title":"Fix validation rule for phone filter","quote":"fix validation rule for phone filter","estimated_mins":6}))["tasks"][0]["id"].as_i64().unwrap();
    let end_bc = call("end_tasks", json!({"task":t_val,"done":true,"outcome":"Fixed phone validation rule across all international formats.","bug_class":{"title":"Phone filter rejects country code prefix","invariant":"Validation rules must normalize E.164 prefixes before length checks.","category":"algorithmic_rule","upstream_source":"src/validators/phone.rs","population_audit_cmd":"cargo test phone_validation","affected_count":17,"applies_globally":false}}));
    let bcs = hive.matching_bug_classes_for_project("demo-app", "/tmp/demo-app", &["phone validation".into()], 5);
    assert_eq!((end_bc["updated"][0]["bug_class"]["id"].as_i64().unwrap() > 0, s(&bcs[0]["category"]).as_str(), s(&bcs[0]["upstream_source"]).as_str(), s(&bcs[0]["population_audit_cmd"]).as_str(), bcs[0]["affected_count"].as_i64()), (true, "algorithmic_rule", "src/validators/phone.rs", "cargo test phone_validation", Some(17)));
    let old_ts = 1_700_000_000_000i64;
    call("end_tasks", json!({"task":t_dep,"done":false,"why":"Need owner confirmation for staging deploy checklist","need":"Approve staging deploy checklist","outcome":"Prepared staging deploy checklist summary.","options":[{"label":"Approve","recommended":true}]}));
    hive.db.run("update tasks set reviewed_at=?, updated=? where id=?", args!(old_ts, old_ts, t_dep));
    call("end_tasks", json!({"task":t_dep,"done":false,"why":"Need owner confirmation for staging deploy checklist.","need":"Please approve staging deploy checklist","outcome":"Prepared staging deploy checklist summary","options":[{"label":"Approve","recommended":true}]}));
    let r_same = hive.db.get("select reviewed_at, updated from tasks where id=?", args!(t_dep)).unwrap();
    call("end_tasks", json!({"task":t_dep,"done":false,"why":"Database migration rollback failed during preflight","need":"Confirm emergency rollback window","options":[{"label":"Confirm rollback","recommended":true}]}));
    let r_diff = hive.db.get("select reviewed_at, updated from tasks where id=?", args!(t_dep)).unwrap();
    let sreq = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Capture screenshot of dashboard','{}','direct','')", &[]);
    let stid = hive.add_task(sreq, &json!({"title":"Capture screenshot of dashboard","quote":"Capture screenshot of dashboard","nodes":["vm"],"mode":"direct"}));
    let said = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','worker','Shot','working',1,1)", args!(stid));
    hive.db.run("update tasks set agent_id=? where id=?", args!(said, stid));
    assert_eq!((r_same["reviewed_at"].as_i64(), r_same["updated"].as_i64(), r_diff["reviewed_at"].as_i64(), r_diff["updated"].as_i64().unwrap() > old_ts, hive.check_completion_gates(said, stid, &json!({"done":true,"outcome":"Checked dashboard layout and looks great."})).unwrap_err().0, hive.check_completion_gates(said, stid, &json!({"done":true,"outcome":"Captured dashboard.\n\n![Dashboard](/api/files/card.png)"})).is_ok()), (Some(old_ts), Some(old_ts), Some(0), true, "task outcome alignment", true));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn bug_4049_root_not_hijacked_no_self_deadlock_writes_and_waiting_on_pause_persists_outcome() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);

    // 4049a: Messaging an unrelated checklist task MUST NOT flip a stale idle/needs/done/dropped/queued session root back to 'working'.
    for root_st in ["idle", "needs", "done", "dropped", "queued"] {
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Root prompt','{\"project\":\"demo\"}','direct','')", &[]);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Session','idle',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Stale root','Root prompt','[\"vm\"]',?,?,'direct',?,?)", args!(req, root_st, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
        let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo','Checklist follow-up','follow-up','[\"vm\"]','needs',?,'checklist',?,?)", args!(req, aid, ts, ts));
        hive.message_task(ck, 0, "Continue this checklist item", "owner").unwrap();
        assert_eq!(st_of(root), root_st, "root in status '{root_st}' must NOT be hijacked to working");
        assert_eq!(st_of(ck), "working");
        assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"]), "working");
    }
    // Messaging root itself OR keeping an already-working root stays 'working'.
    let aid_w = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Active','idle',?,?)", args!(ts, ts));
    let root_w = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo','Active root','Active root','[\"vm\"]','idle',?,'direct',?,?)", args!(aid_w, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_w, aid_w));
    hive.message_task(root_w, 0, "Resume root directly", "owner").unwrap();
    assert_eq!(st_of(root_w), "working");
    let ck_w = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo','Child ck','Child ck','[\"vm\"]','needs',?,'checklist',?,?)", args!(aid_w, ts, ts));
    hive.message_task(ck_w, 0, "Continue child", "owner").unwrap();
    assert_eq!((st_of(root_w).as_str(), st_of(ck_w).as_str()), ("working", "working"));

    // 4049b: add_tasks with writes never self-deadlocks onto own root or same agent_id; prune_deadlocked_deps unblocks legacy root-deadlocked tasks (both direct and external roots).
    let req_b = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'direct','','Fix auth handler and fix login page','{\"project\":\"demo\",\"folder\":\"/tmp/demo-4049\"}','direct','')", &[]);
    let aid_b = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Auth','working',?,?)", args!(ts, ts));
    let root_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,title_refined,outcome,at,updated) values(?,'demo','Auth root','Fix auth handler and fix login page','[\"vm\"]','working',?,'direct',1,'Prior root work',?,?)", args!(req_b, aid_b, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_b, aid_b));
    hive.save_task_footprint((root_b, aid_b, ts), ("demo", "/tmp/demo-4049"), (&["src/auth.rs".into()], &[]));
    let added_b: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Fix auth handler", "quote": "Fix auth handler", "estimated_mins": 8, "writes": ["src/auth.rs"]},
        {"title": "Fix login page", "quote": "fix login page", "estimated_mins": 6, "writes": ["src/auth.rs"]}
    ]}), aid_b, root_b).unwrap())).unwrap();
    let (tb1, tb2) = (added_b["tasks"][0]["id"].as_i64().unwrap(), added_b["tasks"][1]["id"].as_i64().unwrap());
    assert_ne!(tb1, root_b);
    assert_eq!((&added_b["tasks"][0]["status"], added_b["tasks"][0].get("auto_depends_on"), &added_b["tasks"][1]["status"], added_b["tasks"][1].get("auto_depends_on")), (&json!("open"), None, &json!("open"), None));
    // Legacy self-deadlock onto external root (mode='external'), direct root (mode='direct'), and self-dep on direct task are pruned and unblocked by tick().
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:root-deadlock','working',?,?)", args!(ts, ts));
    let ext_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo','Old external root','Old root','[\"vm\"]','needs',?,'external',?,?)", args!(ext_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(ext_root, ext_aid));
    let stuck_ext = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(0,'demo','Stuck downstream','q','[\"vm\"]','waiting_on',?,'checklist',?,?,?,?)", args!(ext_aid, ext_root, json!([ext_root]).to_string(), ts, ts));
    hive.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=? where id=?", args!(root_b, json!([root_b]).to_string(), tb1));
    let self_direct = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo','Self direct','q','[\"vm\"]','waiting_on',?,'direct',?,?)", args!(aid_b, ts, ts));
    hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(self_direct, json!([self_direct]).to_string(), self_direct));
    hive.tick();
    assert_eq!((hive.db.get("select depends_on from tasks where id=?", args!(stuck_ext)).unwrap()["depends_on"].as_i64(), st_of(stuck_ext).as_str(), hive.db.get("select depends_on from tasks where id=?", args!(tb1)).unwrap()["depends_on"].as_i64(), st_of(tb1).as_str(), hive.db.get("select depends_on from tasks where id=?", args!(self_direct)).unwrap()["depends_on"].as_i64(), st_of(self_direct).as_str()), (Some(0), "open", Some(0), "working", Some(0), "open"));

    // 4049c: end_tasks(done=false) on a waiting_on task clears deps (with depends_on:[] OR omitted + why/need/options/fields), transitions waiting_on -> needs, and persists outcome + options/fields.
    let blocker = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,mode,at,updated) values(0,'demo','External blocker','q','[\"vm\"]','working','direct',?,?)", args!(ts, ts));
    hive.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=? where id=?", args!(blocker, json!([blocker]).to_string(), tb1));
    let p1: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({
        "task": tb1, "done": false, "depends_on": [],
        "outcome": "Auth migration proposal with concrete schema diff and rollback plan.",
        "why": "Need owner sign-off on auth migration", "need": "Approve migration approach?",
        "options": [{"label": "Approve migration", "recommended": true}, {"label": "Defer"}]
    }), aid_b, root_b).unwrap())).unwrap();
    let r_tb1 = hive.db.get("select status, depends_on, depends_on_json, outcome, why, need from tasks where id=?", args!(tb1)).unwrap();
    let cl_tb1 = ops::open_clarify_for(&hive, tb1);
    assert_eq!((&p1["updated"][0]["status"], s(&r_tb1["status"]).as_str(), r_tb1["depends_on"].as_i64(), s(&r_tb1["depends_on_json"]).as_str(), s(&r_tb1["outcome"]).as_str(), cl_tb1["options"].as_array().map(Vec::len)), (&json!("needs"), "needs", Some(0), "", "Auth migration proposal with concrete schema diff and rollback plan.", Some(2)));

    // Same transition when depends_on is OMITTED while why/need/fields are supplied.
    hive.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=? where id=?", args!(blocker, json!([blocker]).to_string(), tb2));
    let p2: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({
        "task": tb2, "done": false,
        "outcome": "Login layout variants A and B prepared for review.",
        "why": "Two viable login layouts", "need": "Pick layout parameters",
        "fields": [{"id": "variant", "label": "Layout variant", "kind": "choice", "options": [{"label": "Variant A", "recommended": true}, {"label": "Variant B"}]}]
    }), aid_b, root_b).unwrap())).unwrap();
    let r_tb2 = hive.db.get("select status, depends_on, outcome from tasks where id=?", args!(tb2)).unwrap();
    let cl_tb2 = ops::open_clarify_for(&hive, tb2);
    assert_eq!((&p2["updated"][0]["status"], s(&r_tb2["status"]).as_str(), r_tb2["depends_on"].as_i64(), s(&r_tb2["outcome"]).as_str(), cl_tb2["fields"].as_array().map(Vec::len)), (&json!("needs"), "needs", Some(0), "Login layout variants A and B prepared for review.", Some(1)));
}

#[test]
fn server_guards_commit_reminder_rollover_image_prompt_rule_cue_and_takeover_fast_mode() {
    let base = std::env::temp_dir().join(format!("hive-server-guards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, repo) = (base.join("state"), base.join("repo"));
    std::fs::create_dir_all(state.join("files")).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| { assert!(Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success(), "git {args:?}"); };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("README.md"), "init\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);

    let eng = Engine::Antigravity { cmd: String::new(), env: vec![] };
    let hive = Hive::new(Db::open(":memory:"), state.clone(), Some(repo.clone()), eng.clone(), String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-helium-low", "gemini-helium-medium"]);
    let ts = now();
    let ctx_json = json!({"project": "demo-app", "folder": repo.to_string_lossy()}).to_string();
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','From now on always use atomic commits, check clean slice, check dirty slice, and check rule save',?,'direct','')", args!(ts, ctx_json));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Guards','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,provider,model,effort,at,updated) values(?,'demo-app','Guards root','check clean slice, check dirty slice, and check rule save','[\"vm\",\"mac\"]','working',?,'direct','antigravity','gemini-4-neon','xhigh',?,?)", args!(req, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));

    // #4037: end_tasks(done=true) omits commit_reminder below 6 dirty files and attaches it at >=6 dirty files.
    let add_clean: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Check clean slice","quote":"check clean slice","estimated_mins":5}), aid, root).unwrap())).unwrap();
    let t_clean = add_clean["tasks"][0]["id"].as_i64().unwrap();
    let end_clean: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_clean,"done":true,"outcome":"Verified clean slice."}), aid, root).unwrap())).unwrap();
    assert!(end_clean["updated"][0].get("commit_reminder").is_none());
    for i in 0..7 { std::fs::write(repo.join(format!("dirty_{i}.txt")), format!("v{i}\n")).unwrap(); }
    let add_dirty: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Check dirty slice","quote":"check dirty slice","estimated_mins":5}), aid, root).unwrap())).unwrap();
    let t_dirty = add_dirty["tasks"][0]["id"].as_i64().unwrap();
    let end_dirty: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task":t_dirty,"done":true,"outcome":"Verified dirty slice."}), aid, root).unwrap())).unwrap();
    assert!(s(&end_dirty["updated"][0]["commit_reminder"]).contains("7 uncommitted files in workspace"));

    // #4037: check_completion_gates warns ONCE on edited+dirty>=6 for lead workers, passes 2nd time, warns ONCE on dirty>=15 even without edited flag, and NEVER blocks subagents.
    hive.with_evidence_mut(aid, |ev| { ev.ever_edited = true; ev.edited = false; });
    let g1 = hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Verified all slices cleanly."}));
    assert_eq!(g1.unwrap_err().0, "dirty workspace commit");
    assert!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Verified all slices cleanly."})).is_ok());
    for i in 7..16 { std::fs::write(repo.join(format!("dirty_{i}.txt")), format!("v{i}\n")).unwrap(); }
    hive.db.run("delete from log where who='hint' and text='dirty workspace commit'", &[]);
    hive.with_evidence_mut(aid, |ev| { ev.ever_edited = false; ev.edited = false; });
    assert_eq!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Verified all slices cleanly."})).unwrap_err().0, "dirty workspace commit");
    assert!(hive.check_completion_gates(aid, root, &json!({"done":true,"outcome":"Verified all slices cleanly."})).is_ok());
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Sub work',?,'direct','')", args!(ts, json!({"parent_task_id": root, "folder": repo.to_string_lossy()}).to_string()));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Sub','working',?,?)", args!(ts, ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-app','Sub work','Sub work','[\"vm\"]','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));
    hive.with_evidence_mut(sub_aid, |ev| { ev.ever_edited = true; ev.edited = false; });
    assert!(hive.check_completion_gates(sub_aid, sub_tid, &json!({"done":true,"outcome":"Subagent slice verified cleanly."})).is_ok());

    // #4044: rollover (fresh_initial=false) + image-prefixed owner prompts STILL arm resolve_needs_add_task_prompt; image-only returns None.
    let task_row = hive.db.get("select * from tasks where id=?", args!(root)).unwrap();
    let req_row = hive.db.get("select context, text from requests where id=?", args!(req)).unwrap();
    let ctx_val: Value = serde_json::from_str(&s(&req_row["context"])).unwrap();
    assert_eq!(
        hive.resolve_needs_add_task_prompt(aid, &task_row, &req_row, &ctx_val, false, "Message from owner: [Image 1: /var/lib/hive/files/99-shot.png]\nWhy is this header clipped?"),
        Some("Why is this header clipped?".into())
    );
    assert_eq!(
        hive.resolve_needs_add_task_prompt(aid, &task_row, &req_row, &ctx_val, false, "Context rolled over cleanly to a fresh thread — continue.\n\nMessage from owner: [Image 1: /tmp/a.png]\n[Image 2: /tmp/b.png]\nFix sidebar spacing"),
        Some("Fix sidebar spacing".into())
    );
    assert_eq!(
        hive.resolve_needs_add_task_prompt(aid, &task_row, &req_row, &ctx_val, false, "Message from owner: [Image 1: /tmp/only-shot.png]"),
        None
    );

    // #4045: durable rule cue injected in instructions & with_followup_rules without breaking owner prompt parsing; add_tasks.rules persists R<id>s.
    assert!(hive.instructions(&task_row).contains("Durable rule cue detected (from now on)"));
    let fup = { hive.log(aid, root, 0, "owner", "From now on always run clippy before finishing"); hive.with_followup_rules(&task_row, "", "Message from owner: From now on always run clippy before finishing") };
    assert!(fup.contains("[Durable rule cue detected (from now on):") && is_owner_followup_turn(&fup));
    assert_eq!(extract_substantive_owner_prompt(&fup, true), Some("From now on always run clippy before finishing".into()));
    let add_r: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({
        "title": "Check rule save", "quote": "check rule save", "estimated_mins": 4,
        "rules": [{"scope": "", "rule": "Always run clippy before finishing", "quote": "From now on always run clippy before finishing"}]
    }), aid, root).unwrap())).unwrap();
    assert!(add_r["rules"].as_array().is_some_and(|a| !a.is_empty() && s(&a[0]).starts_with('R')), "expected saved R<id>: {add_r}");

    // #4139: mac_take_over has no hardcoded fast-model override or injected `goal` fast-subturn; deliberate model/effort stays intact & handoff(action='reconfigure') works generally.
    let mac_tools = json!([
        {"name": "mac_take_over", "description": "Ask for native mouse/keyboard.", "inputSchema": {"type": "object", "properties": {"why": {"type": "string"}, "minutes": {"type": "integer"}}, "required": ["why", "minutes"]}},
        {"name": "mac_input", "description": "Drive mac UI.", "inputSchema": {"type": "object", "properties": {"action": {"type": "string"}}, "required": ["action"]}}
    ]).to_string();
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-1','mac','Mac',?,?)", args!(mac_tools, now()));
    let tlist = hive.tools_for(&["vm".into(), "mac".into()]);
    let tk_schema = tlist.iter().find(|t| t["name"] == "mac_take_over").expect("mac_take_over schema");
    assert!(tk_schema["inputSchema"]["properties"].get("goal").is_none());
    let answer_next_call = |h: Arc<Hive>, resp: Value| std::thread::spawn(move || {
        for _ in 0..200 {
            if let Some(c) = h.db.get("select id from calls where status='queued' order by id desc limit 1", &[]) {
                h.db.run("update calls set status='done', result=? where id=?", args!(resp.to_string(), c["id"].as_i64().unwrap()));
                h.bump();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    let j1 = answer_next_call(hive.clone(), json!({"text": "Approved for 4m.", "lease_minutes": 4}));
    let r_tk = hive.tool_inner("mac_take_over", &json!({"why": "Click Allow", "minutes": 4}), aid, root).unwrap();
    j1.join().unwrap();
    assert!(s(&r_tk["text"]).contains("Approved") && !s(&r_tk["text"]).contains("Fast takeover subturn"));
    let row_after_tk = hive.db.get("select model, effort from tasks where id=?", args!(root)).unwrap();
    assert_eq!((s(&row_after_tk["model"]).as_str(), s(&row_after_tk["effort"]).as_str()), ("gemini-4-neon", "xhigh"));
    let j2 = answer_next_call(hive.clone(), json!({"text": "Handed Mac back.", "handed_back": true}));
    hive.tool_inner("mac_input", &json!({"action": "hand_back"}), aid, root).unwrap();
    j2.join().unwrap();
    let sub_req = hive.db.run("insert into requests(text, node, context, status, at) values('Child','vm',?,'direct',?)", args!(json!({"parent_task_id": root}).to_string(), ts));
    let sub_tid = hive.add_task(sub_req, &json!({"title":"Child worker","quote":"Child","nodes":["vm"],"provider":"antigravity","model":"gemini-4-neon","effort":"high","mode":"direct"}));
    let reconf: Value = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action":"reconfigure","task":sub_tid,"model":"gemini-helium","effort":"low"}), aid, root).unwrap())).unwrap();
    assert_eq!((reconf["ok"].as_bool(), s(&hive.db.get("select effort from tasks where id=?", args!(sub_tid)).unwrap()["effort"]).as_str()), (Some(true), "low"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn demote_stale_working_keeps_only_live_logging_and_subagent_backed_tasks_in_progress() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let (ts, m) = (now(), 60_000i64);
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);

    // 1. Native session: 4 working checklist tasks (1 actively logging now, 1 with zero own work logs, 2 with stale logs 2m+ ago) + 1 backed by a live subagent.
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','LiveSession','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(0,'demo','Root','q','[\"vm\"]','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    let mk_ck = |title: &str, started_at: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,started_at,phase_changed_at,updated) values(0,'demo',?,'q','[\"vm\"]','working',?,'checklist',?,?,?,?)", args!(title, aid, started_at, started_at, started_at, ts));
    let t_live = mk_ck("Actively logging task", ts - 2 * m);
    let t_zero = mk_ck("Zero own logs task", ts); // started_at == now, ZERO work logs (la == 0)
    let t_stale2m = mk_ck("Stale 2m ago task", ts - 4 * m);
    let t_stale3m = mk_ck("Stale 3m ago task", ts - 5 * m);
    let t_sub = mk_ck("Subagent-backed task", ts - 5 * m);
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Running check right now')", args!(ts - 5_000, aid, t_live));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Old step 2m ago')", args!(ts - 2 * m, aid, t_stale2m));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Old step 3m ago')", args!(ts - 3 * m, aid, t_stale3m));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", args!(ts - 45_000, aid, t_sub, json!({"id":"sub-1","status":"working","name":"Worker"}).to_string()));

    hive.tick();
    assert_eq!(
        (st_of(t_live).as_str(), st_of(t_zero).as_str(), st_of(t_stale2m).as_str(), st_of(t_stale3m).as_str(), st_of(t_sub).as_str()),
        ("working", "open", "open", "open", "working"),
    );

    // 2. External session with 4 working tasks (only 1 logging now, 1 with zero own logs, 2 stale 2m+ ago) -> only the 1 live task stays working.
    let eaid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:live-4','working',?,?)", args!(ts, ts));
    let mk_ext = |title: &str, mode: &str, started_at: i64| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,started_at,phase_changed_at,updated) values(0,'demo',?,'q','[\"vm\"]','working',?,?,?, ?,?,?)", args!(title, eaid, mode, started_at, started_at, started_at, ts));
    let e_head_zero = mk_ext("External head zero logs", "external", ts);
    hive.db.run("update agents set task_id=? where id=?", args!(e_head_zero, eaid));
    let e_live = mk_ext("External live task", "checklist", ts - m);
    let e_stale1 = mk_ext("External stale 2m", "checklist", ts - 3 * m);
    let e_stale2 = mk_ext("External stale 3m", "checklist", ts - 4 * m);
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Live edit now')", args!(ts - 3_000, eaid, e_live));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Old 2m')", args!(ts - 2 * m, eaid, e_stale1));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Old 3m')", args!(ts - 3 * m, eaid, e_stale2));

    hive.tick();
    assert_eq!(
        (st_of(e_live).as_str(), st_of(e_head_zero).as_str(), st_of(e_stale1).as_str(), st_of(e_stale2).as_str()),
        ("working", "open", "open", "open"),
    );
}

#[test]
fn recurring_implicit_workflow_preference_detection_across_sessions_and_rule_suppression() {
    let state = std::env::temp_dir().join(format!("hive-implicit-pref-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let mk = |prompt: &str, proj: &str, at: i64| {
        let rid = hive.db.run("insert into requests(text, node, context, status, at) values(?,'mac',?,'done',?)", args!(prompt, json!({"folder": format!("/workspace/{proj}"), "project": proj}).to_string(), at));
        let tid = hive.add_task(rid, &json!({"title": proj, "quote": prompt, "nodes": ["vm"], "project": proj, "mode": "direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker',?,'working',?,?)", args!(tid, proj, ts, ts));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, tid));
        (rid, tid, aid, hive.db.get("select * from requests where id=?", args!(rid)).unwrap(), hive.db.get("select * from tasks where id=?", args!(tid)).unwrap())
    };
    let (p1, p2) = ("show me some images first before building the landing page", "let me see a preview frame before rendering the intro clip");
    let (r1, t1, a1, r1_row, t1_row) = mk(p1, "site-alpha", ts - 10_000);
    assert!(!hive.instructions(&t1_row).contains("Recurring workflow preference noticed") && !hive.with_followup_rules(&t1_row, "", &format!("Message from owner: {p1}")).contains("Recurring workflow preference noticed") && !hive.planner_input(&r1_row).contains("Recurring workflow preference noticed"));
    assert_eq!(hive.db.get("select count(*) as n from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='workflow_preference_signal'", &[]).unwrap()["n"].as_i64(), Some(0));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','give me mockups before coding the hero')", args!(ts - 5_000, a1, t1, r1));
    assert!(!hive.instructions(&t1_row).contains("Recurring workflow preference noticed"));
    let (_, _, _, r2_row, t2_row) = mk(p2, "video-beta", ts);
    let fup2 = hive.with_followup_rules(&t2_row, "", &format!("Message from owner: {p2}"));
    assert!(hive.instructions(&t2_row).contains("Recurring workflow preference noticed across 2 sessions (visual preview before building)") && fup2.contains("[Recurring workflow preference noticed across 2 sessions (visual preview before building)") && is_owner_followup_turn(&fup2) && extract_substantive_owner_prompt(&fup2, true) == Some(p2.to_string()) && hive.planner_input(&r2_row).contains("Recurring workflow preference noticed across 2 sessions (visual preview before building)"));
    let evs = hive.db.all("select data_json from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='workflow_preference_signal' and json_extract(data_json,'$.cue_kind')='visual_preview_before_build'", &[]);
    let ev: Value = serde_json::from_str(&s(&evs[0]["data_json"])).unwrap();
    let projs: Vec<String> = ev["projects"].as_array().unwrap().iter().map(s).collect();
    assert!(evs.len() == 1 && ev["session_count"].as_i64() == Some(2) && projs.contains(&"site-alpha".to_string()) && projs.contains(&"video-beta".to_string()));
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('manager_decision','','open','Visual previews first',?,?,?)", args!(json!({"habit_kind":"workflow_preference","summary":"Share visual samples before full builds."}).to_string(), ts, ts));
    assert!(hive.planner_input(&r2_row).contains("Pending recurring workflow preferences"));
    ops::add_rule(&hive, "Show visual previews before building or rendering", "owner preference", "").unwrap();
    assert!(!hive.instructions(&t2_row).contains("Recurring workflow preference noticed") && !hive.with_followup_rules(&t2_row, "", &format!("Message from owner: {p2}")).contains("Recurring workflow preference noticed") && !hive.planner_input(&r2_row).contains("Recurring workflow preference noticed"));
    let (_, _, _, _, tc1_row) = mk("prefer parquet over csv for exports", "data-one", ts - 20_000);
    assert!(!hive.instructions(&tc1_row).contains("Recurring owner workflow directive noticed"));
    let (_, _, _, rc2_row, tc2_row) = mk("use parquet instead of csv for exports", "data-two", ts);
    assert!(hive.instructions(&tc2_row).contains("Recurring owner workflow directive noticed across 2 sessions (\"parquet csv exports\")") && hive.planner_input(&rc2_row).contains("Recurring owner workflow directive noticed across 2 sessions (\"parquet csv exports\")"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn dropped_internal_prereqs_auto_reconcile_live_agent_working_cap_and_concise_done_hygiene() {
    let state = std::env::temp_dir().join(format!("hive-core-fixes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), "http://127.0.0.1:8790".into());
    let (ts, st_of) = (now(), |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]));

    // 1. #4196 & #3001: ALL dropped prerequisites (subagent, auto write-lock, AND explicit/owner-assigned) auto-clear + notify lead agent with ZERO owner `needs` escalation.
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead work','vm','{\"project\":\"demo\",\"folder\":\"/tmp/demo-4153\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Lead Root','Lead work','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Sub work','vm',?,'direct',?)", args!(json!({"parent_task_id": lead_root, "project": "demo"}).to_string(), ts));
    let sub_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(?,'demo','Implicit Pref Subagent','q','[\"vm\"]','normal','dropped','direct',?,?)", args!(sub_req, ts, ts));
    let downstream_sub = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'demo','Merge preference miner','q','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(lead_req, lead_aid, sub_dep, json!([sub_dep]).to_string(), ts, ts));
    // Auto write-lock dep from another agent that got dropped:
    let other_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Other','working',?,?)", args!(ts, ts));
    let wl_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Concurrent writer','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(other_aid, ts, ts));
    hive.save_task_footprint((wl_dep, other_aid, ts), ("demo", "/tmp/demo-4153"), (&["src/shared.rs".into()], &[]));
    let added_wl: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Update shared module","quote":"Lead work","estimated_mins":4,"writes":["src/shared.rs"]}]}), lead_aid, lead_root).unwrap())).unwrap();
    let wl_child = added_wl["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!((st_of(wl_child).as_str(), &added_wl["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([wl_dep])));
    hive.db.run("update tasks set status='dropped' where id=?", args!(wl_dep));
    // Explicit owner-assigned dropped dep (previously escalated to needs_kind='owner'):
    let user_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,assignee,at,updated) values(0,'demo','Provision prod bucket','q','[\"vm\"]','normal','dropped','owner',?,?)", args!(ts, ts));
    let user_wait = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,depends_on,at,updated) values(0,'demo','Upload release assets','q','[\"vm\"]','normal','waiting_on',?,?,?)", args!(user_dep, ts, ts));
    hive.tick();
    assert_eq!((st_of(downstream_sub).as_str(), hive.db.get("select depends_on from tasks where id=?", args!(downstream_sub)).unwrap()["depends_on"].as_i64()), ("open", Some(0)));
    assert_eq!((st_of(wl_child).as_str(), hive.db.get("select depends_on from tasks where id=?", args!(wl_child)).unwrap()["depends_on"].as_i64()), ("open", Some(0)));
    assert!(matches!(st_of(user_wait).as_str(), "open" | "working"));
    assert_eq!((hive.db.get("select depends_on from tasks where id=?", args!(user_wait)).unwrap()["depends_on"].as_i64(), ops::open_clarify_for(&hive, user_wait).is_null()), (Some(0), true));
    let lead_handoffs = hive.db.all("select text from log where task_id=? and who='handoff' order by id desc", args!(lead_root));
    assert!(lead_handoffs.is_empty(), "dropped prerequisite must not emit user-visible handoff spam: {lead_handoffs:?}");
    let lead_sched = hive.db.all("select text from log where task_id=? and who='scheduler' order by id desc", args!(lead_root));
    assert_eq!(lead_sched.len(), 1, "lead must receive one batched internal scheduler wakeup: {lead_sched:?}");
    assert!(s(&lead_sched[0]["text"]).contains("Provision prod bucket") && s(&lead_sched[0]["text"]).contains("Upload release assets"));

    // 2. #4155: Strict live-agent In-progress invariant (start_tasks queued_overflow, zero grace lag on excess working, open subagents excluded, /api/state cap).
    let cap_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','CapAgent','working',?,?)", args!(ts, ts));
    let cap_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','CapRoot','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(cap_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(cap_root, cap_aid));
    // An 'open' (not yet working) subagent must NOT increase live-agent slots; keep it blocked on cap_root so tick() doesn't spawn it yet.
    let open_sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('OpenSub','vm',?,'direct',?)", args!(json!({"parent_task_id": cap_root}).to_string(), ts));
    let sub_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,depends_on,at,updated) values(?,'demo','OpenSub','q','[\"vm\"]','normal','open','direct',?,?,?)", args!(open_sub_req, cap_root, ts, ts));
    let mk_ck = |title: &str| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo',?,'q','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(title, cap_aid, ts, ts));
    let (k1, k2, k3) = (mk_ck("Step 1"), mk_ck("Step 2"), mk_ck("Step 3"));
    let st_batch = crate::db::catchup_view::start_tasks_batch(&hive, &json!({"tasks": [k1, k2, k3]})).unwrap();
    assert_eq!((st_of(k1).as_str(), st_of(k2).as_str(), st_of(k3).as_str(), st_batch["queued_overflow"].as_array().unwrap().len()), ("working", "open", "open", 2));
    // Even if k1 logged 1 second ago, starting k2 immediately demotes k1 with zero 120s lag.
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'agent','Working right now')", args!(ts - 1_000, cap_aid, k1));
    let st_swap = crate::db::catchup_view::start_tasks_batch(&hive, &json!({"task": k2})).unwrap();
    assert_eq!((st_of(k1).as_str(), st_of(k2).as_str(), &st_swap["demoted_to_open"]), ("open", "working", &json!([k1])));
    // Force 3 fresh working tasks (2s old) -> tick() immediately demotes 2 without waiting 180s.
    hive.db.run("update tasks set status='working', started_at=?, phase_changed_at=?, updated=? where id in (?,?,?)", args!(ts - 2_000, ts - 2_000, ts - 2_000, k1, k2, k3));
    hive.tick();
    let working_cnt = [k1, k2, k3].iter().filter(|&&id| st_of(id) == "working").count();
    assert_eq!(working_cnt, 1, "strict live-agent cap must leave exactly 1 working checklist immediately");
    // /api/state projection caps visible working tasks to live agents (1 when 0 working subagents, 2 when 1 working subagent).
    hive.db.run("update tasks set status='working', updated=? where id in (?,?,?)", args!(ts, k1, k2, k3));
    hive.db.run("insert into tokens(hash, node, at) values(?,'test',?)", args!(crate::api::hash("tok"), ts));
    let count_vis_working = || -> usize {
        hive.bump();
        let st_json: Value = serde_json::from_slice(&crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), "Bearer tok".into())].into(), body: vec![], peer: "127.0.0.1".into() }).body).unwrap();
        st_json["tasks"].as_array().unwrap().iter().filter(|t| t["agent_id"].as_i64() == Some(cap_aid) && s(&t["status"]) == "working" && t["is_session_root"] != true && t["is_subagent"] != true).count()
    };
    assert_eq!(count_vis_working(), 1, "/api/state must cap working tasks to 1 when 0 subagents are working");
    hive.db.run("update tasks set status='working' where id=?", args!(sub_t));
    assert_eq!(count_vis_working(), 1, "/api/state must enforce strict 1:1 parity (1 working task for 1 active subagent, no +1 lead slot)");
    let sub_req2 = hive.db.run("insert into requests(text,node,context,status,at) values('Sub2','vm',?,'direct',?)", args!(json!({"parent_task_id": cap_root}).to_string(), ts));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(?,'demo','Sub2','q','[\"vm\"]','normal','working','direct',?,?)", args!(sub_req2, ts, ts));
    assert_eq!(count_vis_working(), 2, "/api/state must allow 2 working tasks when 2 subagents are working");

    // 3. #4133, #4137, #4138 wired into end_tasks: straightforward Done passes; hollow diagnosis & hidden root cause in <details> fail; concrete root cause passes.
    let ck_simple = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Rename sidebar tab to Sessions','Rename sidebar tab to Sessions','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(cap_aid, ts, ts));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck_simple, "done": true, "outcome": "Done"}), cap_aid, cap_root).is_ok());
    let ck_diag = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Diagnose why uncommitted trees accumulated','why did uncommitted trees keep accumulating?','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(cap_aid, ts, ts));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck_diag, "done": true, "outcome": "Diagnosed uncommitted trees and enforced atomic commits."}), cap_aid, cap_root).unwrap_err().contains("hollow diagnosis/fix"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck_diag, "done": true, "outcome": "Done. See details below.\n<details><summary>Details</summary>Root cause: no dirty file count check existed on stop or end_turn.</details>"}), cap_aid, cap_root).unwrap_err().contains("Do not hide primary answers"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck_diag, "done": true, "outcome": "Root cause: neither the harness nor server checked dirty file counts on stop/end_turn. Fix: added dirty-file commit guards in verifiers.rs, gates.rs, and hook_state.rs."}), cap_aid, cap_root).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn dropped_prerequisites_all_auto_reconcile_to_lead_without_owner_needs() {
    let state = std::env::temp_dir().join(format!("hive-4196-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let (ts, st_of) = (now(), |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]));

    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead Orch','idle',?,?)", args!(ts, ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'acme','Acme Lead','q','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    hive.db.run("insert into projects(slug,title,lead_agent_id,updated) values('acme','Acme',?,?)", args!(lead_aid, ts));

    // 1. Explicit non-subagent dropped dep + still-active dep -> prunes dropped ID, stays waiting_on only for active dep, notifies lead.
    let dropped_explicit = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(0,'acme','Audit legacy billing','q','[\"vm\"]','normal','dropped','direct',?,?)", args!(ts, ts));
    let active_dep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(0,'acme','Migrate auth schema','q','[\"vm\"]','normal','working','direct',?,?)", args!(ts, ts));
    let mixed_wait = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(0,'acme','Cut production release','q','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(lead_aid, dropped_explicit, json!([dropped_explicit, active_dep]).to_string(), ts, ts));
    // 2. Legacy `needs` task from an older dropped-prerequisite escalation -> auto-heals to `open` and resolves clarification.
    let legacy_needs = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,needs_kind,why,need,agent_id,mode,depends_on,at,updated) values(0,'acme','Publish SDK','q','[\"vm\"]','normal','needs','owner','Prerequisite “Audit legacy billing” was dropped.','Proceed without it or drop this task.',?,'checklist',?,?,?)", args!(lead_aid, dropped_explicit, ts, ts));
    ops::save_clarification_with_fields(&hive, legacy_needs, "Prerequisite “Audit legacy billing” was dropped.", "Proceed without it or drop this task.", &json!([{"label":"Proceed without prerequisite","recommended":true}]), &Value::Null);

    hive.tick();
    let mixed_row = hive.db.get("select status, depends_on, depends_on_json from tasks where id=?", args!(mixed_wait)).unwrap();
    assert_eq!((s(&mixed_row["status"]).as_str(), mixed_row["depends_on"].as_i64(), s(&mixed_row["depends_on_json"]).as_str()), ("waiting_on", Some(active_dep), format!("[{active_dep}]").as_str()));
    assert_eq!((st_of(legacy_needs).as_str(), hive.db.get("select depends_on, coalesce(needs_kind,'') as nk from tasks where id=?", args!(legacy_needs)).map(|r| (r["depends_on"].as_i64(), s(&r["nk"]))).unwrap(), ops::open_clarify_for(&hive, legacy_needs).is_null()), ("open", (Some(0), String::new()), true));
    let handoffs: Vec<String> = hive.db.all("select text from log where task_id=? and who='handoff' order by id asc", args!(lead_root)).into_iter().map(|r| s(&r["text"])).collect();
    assert!(handoffs.is_empty(), "dropped prerequisites must never emit user-visible handoff cards: {handoffs:?}");
    let sched_wakes: Vec<String> = hive.db.all("select text from log where task_id=? and who='scheduler' order by id asc", args!(lead_root)).into_iter().map(|r| s(&r["text"])).collect();
    assert_eq!(sched_wakes.len(), 1, "expected 1 batched scheduler wakeup for mixed_wait + legacy_needs: {sched_wakes:?}");
    assert!(sched_wakes[0].contains("Audit legacy billing") && sched_wakes[0].contains("Cut production release") && sched_wakes[0].contains("Publish SDK"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn browser_tabs_deterministic_registry_and_auto_close_on_finish_drop_crash_and_sweep() {
    let state = std::env::temp_dir().join(format!("hive-4189-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    hive.db.run(
        "insert into nodes(id,kind,name,notes,tools,seen,version,meta) values('browser-safari','browser','Safari','',?,?,'2.0.4','{}')",
        args!(json!([{"name":"browser_open"},{"name":"browser_close"}]).to_string(), ts),
    );
    let wait_close_call = |tab_id: i64| -> bool {
        for _ in 0..200 {
            if let Some(c) = hive.db.get("select id, args from calls where node='browser-safari' and tool='browser_close' and status='queued' order by id desc limit 10", &[])
                .filter(|r| serde_json::from_str::<Value>(&s(&r["args"])).ok().and_then(|v| v["tab"].as_i64()) == Some(tab_id))
            {
                hive.db.run("update calls set status='done', result='{\"text\":\"Closed\"}' where id=?", args!(c["id"].as_i64().unwrap()));
                hive.bump();
                return true;
            }
            if hive.db.all("select id, args from calls where node='browser-safari' and tool='browser_close'", &[]).into_iter().any(|r| serde_json::from_str::<Value>(&s(&r["args"])).ok().and_then(|v| v["tab"].as_i64()) == Some(tab_id)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    };
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','BrowserWorker','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Root','q','[\"vm\",\"browser\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Check site A','Check site A','[\"vm\",\"browser\"]','normal','working',?,'checklist',?,?)", args!(aid, ts, ts));
    let _ck2_open = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Check site B','Check site B','[\"vm\",\"browser\"]','normal','open',?,'checklist',?,?)", args!(aid, ts, ts));

    // 1. Tab extraction supports both text ("Tab N: ...") and JSON ({"tab": N}).
    assert_eq!(Hive::extract_browser_tab_id(&json!({"text": "Tab 301: Docs\nhttps://example.com"})), Some(301));
    assert_eq!(Hive::extract_browser_tab_id(&json!({"tab": 302})), Some(302));

    // 2. Register normal tab + explicitly closed tab + keep_open tab on ck1; closing ck1 via end_tasks auto-closes ONLY the normal tab even though _ck2_open is still open!
    hive.register_agent_tab(ck1, "browser-safari", 301, false);
    hive.register_agent_tab(ck1, "browser-safari", 302, false);
    hive.register_agent_tab(ck1, "browser-safari", 303, true);
    hive.unregister_agent_tab("browser-safari", 302);
    assert!(hive.tool_inner("end_tasks", &json!({"task": ck1, "done": true, "outcome": "Verified site A."}), aid, root).is_ok());
    assert!(wait_close_call(301), "end_tasks must deterministically close tab 301 even with sibling open tasks");
    let closed_tabs = || -> Vec<i64> {
        hive.db.all("select args from calls where node='browser-safari' and tool='browser_close'", &[])
            .into_iter().filter_map(|r| serde_json::from_str::<Value>(&s(&r["args"])).ok().and_then(|v| v["tab"].as_i64())).collect()
    };
    assert!(!closed_tabs().contains(&302), "already-closed tab 302 must not be closed twice");
    assert!(!closed_tabs().contains(&303), "keep_open tab 303 must NOT be auto-closed");

    // 3. drop_task deterministically closes tracked tabs.
    let t_drop = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(0,'demo','Drop me','q','[\"browser\"]','normal','working','direct',?,?)", args!(ts, ts));
    hive.register_agent_tab(t_drop, "browser-safari", 304, false);
    hive.drop_task(t_drop);
    assert!(wait_close_call(304), "drop_task must auto-close tab 304");

    // 4. finish(done=true) closes tracked tabs on task completion.
    let t_fin = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Finish me','q','[\"browser\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.register_agent_tab(t_fin, "browser-safari", 305, false);
    assert!(hive.finish(aid, t_fin, &json!({"done": true, "outcome": "Done"})));
    assert!(wait_close_call(305), "finish(done=true) must auto-close tab 305");

    // 5. scheduler tick() sweep closes tabs leaked by a task that transitioned to idle/done/dropped outside tool hooks (e.g. crash/restart).
    let t_sweep = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,at,updated) values(0,'demo','Crashed task','q','[\"browser\"]','normal','idle','direct',?,?)", args!(ts, ts));
    hive.register_agent_tab(t_sweep, "browser-safari", 306, false);
    hive.tick();
    assert!(wait_close_call(306), "scheduler sweep must auto-close leaked tab 306 on idle task");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn non_blocking_project_lead_never_stops_subagents_or_active_tasks_on_new_prompt() {
    let state = std::env::temp_dir().join(format!("hive-4191-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    let (ts, st_of) = (now(), |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]));
    hive.db.run("insert into tokens(hash, node, at) values(?,'test',?)", args!(crate::api::hash("tok"), ts));

    // Lead session with 1 active working checklist + 1 running child subagent (`mode='direct'`).
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Project Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead','vm','{\"project\":\"alpha\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Alpha Lead','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let lead_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','In-flight feature','q','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));

    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub Worker','working',?,?)", args!(ts, ts));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Sub work','vm',?,'direct',?)", args!(json!({"parent_task_id": lead_root, "project": "alpha"}).to_string(), ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Parallel Subagent','Sub work','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));

    // Simulate both lead and child subagent actively running live processes in `hive.running`.
    let lead_slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sub_slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    hive.running.lock().unwrap().insert(lead_aid, lead_slot.clone());
    hive.running.lock().unwrap().insert(sub_aid, sub_slot.clone());

    // 1. Explicit queued prompt arrives via POST /api/tasks/:lead/message (queue=true) while lead & subagent are running.
    let res = crate::api::handle(&hive, crate::http::Req {
        method: "POST".into(),
        path: format!("/api/tasks/{lead_root}/message"),
        query: Default::default(),
        headers: [("authorization".into(), "Bearer tok".into()), ("content-type".into(), "application/json".into())].into(),
        body: json!({"text": "Also check dark mode contrast when you get a chance", "queue": true}).to_string().into_bytes(),
        peer: "127.0.0.1".into(),
    });
    assert_eq!(res.status, 200);
    let body: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(body["queued"], json!(true), "explicit queue=true prompt to live running lead must queue non-destructively: {body}");
    // Neither the lead's live running slot nor the child subagent's live slot was killed/evicted!
    assert!(hive.running.lock().unwrap().get(&lead_aid).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &lead_slot)));
    assert!(hive.running.lock().unwrap().get(&sub_aid).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &sub_slot)));
    // Active working tasks & child subagent stay strictly `working` (NEVER stopped or demoted!).
    assert_eq!((st_of(lead_root).as_str(), st_of(lead_ck).as_str(), st_of(sub_tid).as_str()), ("working", "working", "working"));

    // 1b. Immediate Send (queue omitted / false) creates live `owner_steer` without touching child subagent or demoting tasks.
    let steer_res = crate::api::handle(&hive, crate::http::Req {
        method: "POST".into(),
        path: format!("/api/tasks/{lead_root}/message"),
        query: Default::default(),
        headers: [("authorization".into(), "Bearer tok".into()), ("content-type".into(), "application/json".into())].into(),
        body: json!({"text": "Quick status check on alpha"}).to_string().into_bytes(),
        peer: "127.0.0.1".into(),
    });
    assert_eq!(steer_res.status, 200);
    let steer_body: Value = serde_json::from_slice(&steer_res.body).unwrap();
    assert_eq!((&steer_body["queued"], &steer_body["steered"], &steer_body["delivery"]), (&json!(false), &json!(true), &json!("steer")));
    assert!(hive.running.lock().unwrap().get(&sub_aid).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &sub_slot)));
    assert_eq!((st_of(lead_root).as_str(), st_of(lead_ck).as_str(), st_of(sub_tid).as_str()), ("working", "working", "working"));

    // 2. Internal subagent handoff arriving while lead is running ALSO queues without killing lead!
    hive.message_task(lead_root, 0, "Subagent progress note", "handoff").unwrap();
    assert!(hive.running.lock().unwrap().get(&lead_aid).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &lead_slot)));

    // 3. Once the lead finishes its current turn and clears `running`, queued prompt + event drain cleanly while child subagent keeps running untouched.
    hive.running.lock().unwrap().remove(&lead_aid);
    assert!(hive.finish(lead_aid, lead_root, &json!({"done": true, "outcome": "Triaged"})));
    assert!(hive.list_queued_messages(lead_root).is_empty(), "queued owner prompt must drain after lead turn finishes");
    assert!(hive.db.all("select who, text from log where agent_id=? order by id asc", args!(lead_aid)).iter().any(|r| s(&r["who"]) == "owner" && s(&r["text"]).contains("dark mode contrast")));
    assert!(hive.running.lock().unwrap().get(&sub_aid).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &sub_slot)));
    assert_eq!(st_of(sub_tid), "working");

    // 4. External session with active working checklist keeps it `working` on new owner prompt (never demoted).
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:lead-ext','working',?,?)", args!(ts, ts));
    let ext_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'beta','Beta Ext','q','[\"vm\"]','normal','working',?,'external',?,?)", args!(ext_aid, ts, ts));
    let ext_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'beta','Active build','q','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(ext_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(ext_root, ext_aid));
    hive.message_task(ext_root, 0, "New follow-up ask", "owner").unwrap();
    assert_eq!((st_of(ext_root).as_str(), st_of(ext_ck).as_str()), ("working", "working"));

    // 5. Prompt framing establishes pure non-blocking Project Lead Manager & stays within byte budget (< 4500 bytes, including Windows CRLF).
    let worker_crlf_len = crate::hive::planner::WORKER.len() + crate::hive::planner::WORKER.lines().count();
    assert!(worker_crlf_len < 4500, "worker.md CRLF byte cap exceeded: {worker_crlf_len}");
    assert!(crate::hive::planner::WORKER.contains("Pure non-blocking lead manager"));
    let lead_task_row = hive.db.get("select * from tasks where id=?", args!(lead_root)).unwrap();
    let sub_task_row = hive.db.get("select * from tasks where id=?", args!(sub_tid)).unwrap();
    let lead_instr = hive.instructions(&lead_task_row);
    let sub_instr = hive.instructions(&sub_task_row);
    assert!(lead_instr.contains("Project Lead Manager (strict pure non-blocking orchestrator)") && lead_instr.contains("Hive Project Lead Manager") && !lead_instr.contains("Hive Specialist Subagent"));
    assert!(!sub_instr.contains("Project Lead Manager (strict pure non-blocking orchestrator)") && sub_instr.contains("Hive Specialist Subagent") && !sub_instr.contains("Hive Project Lead Manager"));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn rule_rationale_jit_injection_writes_rationale_and_lead_subagent_split() {
    let state = std::env::temp_dir().join(format!("hive-w3b-rationale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let repo = state.join("repo");
    std::fs::create_dir_all(repo.join("cloud/prompts")).unwrap();
    std::fs::create_dir_all(repo.join(".hive")).unwrap();
    let run_git = |a: &[&str]| {
        let st = std::process::Command::new("git").args(["-C", &repo.to_string_lossy()]).args(a).status().unwrap();
        assert!(st.success(), "git {a:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("cloud/prompts/worker.md"), "Lead delegates edits.\n").unwrap();
    std::fs::write(repo.join(".hive/decisions.jsonl"), r#"{"id":"D-001","date":"2026-12-28","files":["cloud/prompts/**"],"decision":"Split lead and subagent","failure_mode_prevented":"blocking lead interruptions"}"#.to_string() + "\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "Seed worker prompt rationale"]);

    let hive = Hive::new(Db::open(":memory:"), state.clone(), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let req = hive.db.run("insert into requests(text,node,context,status,at) values('Update prompts and keep prompt short','vm',?,'direct',?)", args!(json!({"folder": repo.to_string_lossy(), "project": "hive"}).to_string(), ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Update prompts','Update prompts','[\"vm\"]','normal','working',?,'direct',?,?)", args!(req, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));

    // add_rule saves rationale/failure_mode/tradeoff/origin_task_id, hides (why:) from baseline manifesto, surfaces it in get_rules & JIT.
    let ar_res = s(&hive.tool_inner("add_rule", &json!({"text":"Keep prompt short","quote":"keep prompt short","scope":"folder:/Users/you/hive","rationale":"Prompt budget","failure_mode":"CRLF cap overflow","tradeoff":"Compact wording","when":{"path_glob":"cloud/prompts/**"}}), aid, tid).unwrap());
    assert!(ar_res.starts_with("Saved as R"));
    let rrow = hive.db.get("select rationale, origin_task_id, failure_mode, tradeoff from rules order by id desc limit 1", &[]).unwrap();
    assert_eq!((rrow["rationale"].as_str(), rrow["origin_task_id"].as_i64(), rrow["failure_mode"].as_str(), rrow["tradeoff"].as_str()), (Some("Prompt budget"), Some(tid), Some("CRLF cap overflow"), Some("Compact wording")));
    let gr = s(&hive.tool_inner("get_rules", &json!({"folder": "/Users/you/hive"}), aid, tid).unwrap());
    assert!(gr.contains("(why: CRLF cap overflow)"), "get_rules must surface why: {gr}");
    let baseline = hive_protocol::rules::compile_taste_manifesto(&[json!({"id": 1, "scope": "", "text": "Keep prompt short", "failure_mode": "CRLF cap overflow"})], "session_start", "/Users/you/hive", "", 1600);
    assert!(!baseline.text.contains("(why:"), "baseline manifesto must stay bloat-free");

    // add_tasks with writes surfaces file_rationale once per session; start_tasks does not re-emit already-seen path.
    let add_out: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Update worker prompt","quote":"Update prompts","estimated_mins":10,"writes":["cloud/prompts/worker.md"]}), aid, tid).unwrap())).unwrap();
    let rats = add_out["file_rationale"].as_array().expect("file_rationale expected on add_tasks");
    assert!(rats[0].as_str().unwrap().contains("[D-001]") && rats[0].as_str().unwrap().contains("blocking lead interruptions"));
    let ck_id = add_out["tasks"][0]["id"].as_i64().unwrap();
    let start_out: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task": ck_id}), aid, tid).unwrap())).unwrap();
    assert!(start_out.get("file_rationale").is_none(), "seen rationale path must deduplicate per session");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn handoff_blocks_self_messaging_and_attributes_subagents_clearly() {
    let state = std::env::temp_dir().join(format!("hive-handoff-self-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    let ts = now();

    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead','vm','{\"project\":\"alpha\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','alpha','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    let lead_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Checklist item','Lead','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));

    let actor_root = ops::Actor { role: ops::Role::Worker, agent_id: lead_aid, task_id: lead_root };
    let actor_ck = ops::Actor { role: ops::Role::Worker, agent_id: lead_aid, task_id: lead_ck };
    assert!(ops::handoff(&hive, actor_root, lead_root, "fact", "echo").is_err(), "same task_id handoff must fail");
    assert!(ops::handoff(&hive, actor_ck, lead_root, "fact", "echo").is_err(), "same agent_id checklist->root handoff must fail");

    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub','working',?,?)", args!(ts, ts));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Mockups','vm',?,'direct',?)", args!(json!({"parent_task_id": lead_root, "project": "alpha"}).to_string(), ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Render Visual Mockups','Mockups','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));

    let sub_actor = ops::Actor { role: ops::Role::Worker, agent_id: sub_aid, task_id: sub_tid };
    let ok = ops::handoff(&hive, sub_actor, lead_root, "artifact", "Saved mockup.png").unwrap();
    assert!(ok.contains("Delivered artifact handoff"));
    let delivered = hive.db.all("select text from log where task_id=? order by id desc limit 4", args!(lead_root));
    assert!(delivered.iter().any(|r| s(&r["text"]).starts_with(&format!("[handoff:artifact from subagent #{sub_tid} (Render Visual Mockups)]: Saved mockup.png"))), "subagent handoff must carry explicit subagent role + title: {delivered:?}");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn browser_open_url_dedup_and_scoped_verifier_isolate_shared_checkouts() {
    let state = std::env::temp_dir().join(format!("hive-dedup-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new());

    // #4238: URL normalization & server-side reusable tab lookup.
    assert_eq!(
        crate::hive::browser_tabs::normalize_browser_url("HTTPS://Example.COM:443/docs/api/#section-2"),
        "https://example.com/docs/api"
    );
    assert_eq!(
        crate::hive::browser_tabs::normalize_browser_url("https://app.example.com/#/settings"),
        "https://app.example.com/#/settings"
    );
    hive.register_agent_tab_with_url(401, "browser-safari", 88, "https://example.com/docs/api/", false);
    assert_eq!(hive.find_reusable_agent_tab_for_url("browser-safari", "https://EXAMPLE.COM/docs/api#top"), Some(88));
    assert_eq!(hive.find_reusable_agent_tab_for_url("browser-safari", "https://example.com/other"), None);
    assert_eq!(hive.find_reusable_agent_tab_for_url("browser-chrome", "https://example.com/docs/api"), None);

    // #4230: scoped diff_needs_review_scoped ignores unrelated sibling dirty files in shared checkouts.
    let repo = state.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let run_git = |args: &[&str]| {
        let st = std::process::Command::new("git").args(["-C", &repo.to_string_lossy()]).args(args).status().unwrap();
        assert!(st.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("auth.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(repo.join("readme.txt"), "hello\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);
    // Sibling modifies sensitive auth.rs while this subagent only edits readme.txt.
    std::fs::write(repo.join("auth.rs"), "pub fn a() { /* changed */ }\n").unwrap();
    std::fs::write(repo.join("readme.txt"), "hello world\n").unwrap();
    let (unscoped_rev, _, _) = hive_protocol::rules::diff_needs_review_from(&repo.to_string_lossy(), "HEAD");
    let (scoped_rev, _, scoped_files) = hive_protocol::rules::diff_needs_review_scoped(&repo.to_string_lossy(), "HEAD", &["readme.txt".into()]);
    assert!(unscoped_rev && !scoped_rev && scoped_files == vec!["readme.txt".to_string()]);
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn say_it_once_guards_subagent_death_drop_preservation_and_research_gates() {
    let state = std::env::temp_dir().join(format!("hive-4697-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    let (ts, st_of) = (now(), |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]));
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','idle',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead','vm','{\"project\":\"acme\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'acme','Lead','Lead','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let mk_sub = |nm: &str, ag_st: &str, t_st: &str, ctx: Value, out: &str| -> (i64, i64) {
        let a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,?,?,?)", args!(nm, ag_st, ts, ts));
        let r = hive.db.run("insert into requests(text,node,context,status,at) values(?,'vm',?,'direct',?)", args!(nm, ctx.to_string(), ts));
        let t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(?,'acme',?,?,'[\"vm\"]','normal',?,?,'direct',?,?,?)", args!(r, nm, nm, t_st, a, out, ts, ts - 180_000));
        hive.db.run("update agents set task_id=? where id=?", args!(t, a)); (a, t)
    };
    let (s1_a, s1_t) = mk_sub("Investigate leak", "idle", "idle", json!({"parent_task_id": lead_root}), "");
    hive.escalate_stranded_idle_subagent(s1_a, s1_t);
    let (s2_a, s2_t) = mk_sub("Audit crash", "working", "working", json!({"parent_task_id": lead_root}), "");
    hive.nudges.lock().unwrap().insert(s2_a, 1); hive.tick();
    assert_eq!((st_of(s1_t).as_str(), st_of(s2_t).as_str()), ("needs", "needs"));
    let logs = hive.db.all("select text from log where task_id=? and who='handoff'", args!(lead_root));
    assert!(logs.iter().any(|r| s(&r["text"]).contains(&format!("Subagent #{s1_t}"))) && logs.iter().any(|r| s(&r["text"]).contains(&format!("Subagent #{s2_t}"))));
    let tgt = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'acme','Audit target','Audit auth','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_aid, ts, ts));
    let deliv = "Audited all auth refresh handlers and verified mutex locking prevents concurrent refresh deadlocks across desktop and web.";
    let (_, s3_t) = mk_sub("Audit auth", "done", "needs", json!({"parent_task_id": lead_root, "target_tasks": [tgt]}), deliv);
    hive.handoff_drop_subagent(ops::Actor { role: ops::Role::Worker, agent_id: lead_aid, task_id: lead_root }, s3_t).unwrap();
    assert_eq!((st_of(s3_t).as_str(), st_of(tgt).as_str(), s(&hive.db.get("select outcome from tasks where id=?", args!(tgt)).unwrap()["outcome"]).as_str()), ("done", "done", deliv));
    assert!(hive.db.all("select text from log where task_id=? and who='handoff'", args!(lead_root)).iter().any(|r| s(&r["text"]).contains(&format!("[handoff:preserved from subagent #{s3_t}"))));
    let rt = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'acme','Audit token expiry paths','Audit token expiry paths across workers','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));
    assert_eq!(hive.check_completion_gates(lead_aid, rt, &json!({"done": true, "outcome": "Submitted via end_turn"})).unwrap_err().0, "outcome hygiene");
    assert_eq!(hive.check_completion_gates(lead_aid, rt, &json!({"done": true, "outcome": "Audited token expiry paths across workers and found three unguarded background refresh loops."})).unwrap_err().0, "outcome hygiene");
    assert!(hive.check_completion_gates(lead_aid, rt, &json!({"done": true, "outcome": "Audited token expiry paths and verified every worker already uses token mutex, no action required."})).is_ok());
    let fu_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,follows_up_id,at,updated) values(?,'acme','Guard workers','Fix','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(lead_req, lead_aid, rt, ts + 1, ts + 1));
    assert!(hive.check_completion_gates(lead_aid, rt, &json!({"done": true, "outcome": "Audited token expiry paths across workers and found three unguarded background refresh loops."})).is_ok());
    hive.db.run("update tasks set status='open', agent_id=0 where id=?", args!(fu_tid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": rt, "done": true, "outcome": "Audited token expiry paths across workers and found three unguarded background refresh loops."}), lead_aid, lead_root).is_ok());
    // Remote external session passing its own non-local folder in end_tasks bypasses server-side checkout bloat checks.
    let ext_req = hive.db.run("insert into requests(text,node,context,status,at) values('Fix UI','windows','{}','done',?)", args!(ts));
    let ext_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'acme','Ship UI','Fix UI','[\"windows\"]','normal','open',0,'external',?,?)", args!(ext_req, ts, ts));
    assert!(hive.check_completion_gates(0, ext_tid, &json!({"done": true, "folder": "/nonexistent/remote-mac-checkout/acme", "outcome": "Verified UI updates cleanly across desktop and mobile."})).is_ok());
    if !cfg!(target_os = "windows") { assert!(hive.check_completion_gates(0, ext_tid, &json!({"done": true, "outcome": "Verified UI updates cleanly across desktop and mobile."})).is_ok()); }
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn write_footprint_auto_deps_never_invert_urgent_tasks_behind_deferred_waiting_on_chains() {
    let state = std::env::temp_dir().join(format!("hive-4612-inv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(state.join("files")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, "tok".into(), String::new());
    hive.seed_agy_models(&["gemini-helium-low", "gemini-4-neon-high"]);
    let (ts, st_of) = (now(), |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]));
    let deps_of = |id: i64| hive.task_deps(&hive.db.get("select depends_on, coalesce(depends_on_json,'') as depends_on_json from tasks where id=?", args!(id)).unwrap());
    // 3-deep unrelated frontend chain (F1->F2->F3) + broad codebase consolidation (`refactor_tid`) parked in `waiting_on`.
    let lead_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Ship backend fix and post editor',?,'direct','')", args!(ts, json!({"project": "buckymatch", "folder": "/tmp/buckymatch"}).to_string()));
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','BM Lead','working',?,?)", args!(ts, ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'buckymatch','BM Lead','Ship backend fix and post editor','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let f1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'buckymatch','Frontend Step 1','f1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.save_task_footprint((f1, lead_aid, ts), ("buckymatch", "/tmp/buckymatch"), (&["svelte_frontend/src/Nav.svelte".into()], &[]));
    let f2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'buckymatch','Frontend Step 2','f2','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(lead_req, lead_aid, f1, json!([f1]).to_string(), ts, ts));
    hive.save_task_footprint((f2, lead_aid, ts), ("buckymatch", "/tmp/buckymatch"), (&["svelte_frontend/src/Header.svelte".into()], &[]));
    let f3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'buckymatch','Frontend Step 3','f3','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(lead_req, lead_aid, f2, json!([f2]).to_string(), ts, ts));
    hive.save_task_footprint((f3, lead_aid, ts), ("buckymatch", "/tmp/buckymatch"), (&["svelte_frontend/src/Footer.svelte".into()], &[]));
    let refactor_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'buckymatch','Codebase folder consolidation','consolidate','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", args!(lead_req, lead_aid, f3, json!([f3]).to_string(), ts, ts));
    hive.save_task_footprint((refactor_tid, lead_aid, ts), ("buckymatch", "/tmp/buckymatch"), (&["backend_rs".into(), "svelte_frontend".into()], &[]));
    // 1. Spawning an urgent backend subagent never inverts behind `refactor_tid`; `refactor_tid` serializes after it.
    let sub: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title":"Urgent backend validation fix","prompt":"Fix backend_rs/src/posts.rs","provider":"antigravity","model":"gemini-4-neon","effort":"high","writes":["backend_rs/src/posts.rs"]}), lead_aid, lead_root).unwrap())).unwrap();
    let sub_id = sub["task_id"].as_i64().unwrap();
    assert_ne!(s(&sub["status"]), "waiting_on", "urgent backend subagent must not invert: {sub}");
    assert!(!deps_of(sub_id).contains(&refactor_tid) && deps_of(refactor_tid).contains(&sub_id));
    assert!(!hive.has_dep_cycle(sub_id, &deps_of(sub_id)) && !hive.has_dep_cycle(refactor_tid, &deps_of(refactor_tid)));
    // 2. Peer session `add_tasks` overlapping `refactor_tid` starts immediately (`open`) and serializes `refactor_tid` after it.
    let peer_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Fix explore telemetry, post editor, and update posts handler',?,'direct','')", args!(ts, json!({"project": "buckymatch", "folder": "/tmp/buckymatch"}).to_string()));
    let peer_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Peer','working',?,?)", args!(ts, ts));
    let peer_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,title_refined,outcome,at,updated) values(?,'buckymatch','Peer','Fix explore telemetry, post editor, and update posts handler','[\"vm\"]','normal','working',?,'direct',1,'prior',?,?)", args!(peer_req, peer_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(peer_root, peer_aid));
    let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Fix explore telemetry","quote":"Fix explore telemetry","writes":["backend_rs/src/telemetry.rs"]}), peer_aid, peer_root).unwrap())).unwrap();
    let urgent_tid = added["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!((s(&added["tasks"][0]["status"]).as_str(), added["tasks"][0].get("auto_depends_on")), ("open", None));
    assert!(deps_of(refactor_tid).contains(&urgent_tid));
    // 3. Explicit dependency on `refactor_tid` is honored cleanly and never introduces a cycle.
    let after_ref: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Post-consolidation cleanup","quote":"post editor","depends_on":[refactor_tid],"writes":["backend_rs/src/cleanup.rs"]}), peer_aid, peer_root).unwrap())).unwrap();
    let after_tid = after_ref["tasks"][0]["id"].as_i64().unwrap();
    assert_eq!(st_of(after_tid), "waiting_on");
    assert!(deps_of(after_tid).contains(&refactor_tid) && !deps_of(refactor_tid).contains(&after_tid));
    assert!(!hive.has_dep_cycle(after_tid, &deps_of(after_tid)) && !hive.has_dep_cycle(refactor_tid, &deps_of(refactor_tid)));
    // 4. Actively running overlapping writer (`sub_id`) STILL serializes new overlapping writers.
    hive.db.run("update tasks set status='working' where id=?", args!(sub_id));
    let active_overlap: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title":"Second posts edit","quote":"update posts handler","writes":["backend_rs/src/posts.rs"]}), peer_aid, peer_root).unwrap())).unwrap();
    assert_eq!((s(&active_overlap["tasks"][0]["status"]).as_str(), &active_overlap["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([sub_id])));
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn tangible_deliverable_gate_blocks_empty_details_only_and_hollow_summaries_on_end_tasks_and_end_turn() {
    let state = std::env::temp_dir().join(format!("hive-tangible-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state); std::fs::create_dir_all(state.join("files")).unwrap();
    std::fs::write(state.join("files").join("preview.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let req = hive.db.run("insert into requests(text, node, context, status, at) values('Compile active rules deterministically as executable verifiers and guards','mac','{}','done',?)", args!(now()));
    let root = hive.add_task(req, &json!({"title": "Compile active rules deterministically as executable verifiers", "quote": "make more of them deterministic", "nodes": ["vm"], "mode": "direct"}));
    let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Rules','working',?,?)", args!(root, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let cid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,mode,at,updated) values(?,'Compile active rules deterministically as executable verifiers','make more of them deterministic','working',?,'checklist',1,1)", args!(req, aid));
    let details_only = "<details><summary>Details</summary>Shipped abc123.</details>";
    let hollow = "Compiled active rules into DOM (`ui-verify.mjs`), pixel (`mockup-verify.mjs`), and AST (`.hive/check-structure.mjs`) verifiers wired into `scripts/verify-ci.sh`.\n\nShipped to `origin/main` with all 8 local CI checks passing.\n\n<details><summary>Details</summary>- Commits: `731abb91`</details>";
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": ""}), aid, root).is_err());
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": details_only}), aid, root).unwrap_err().contains("above `<details>`"));
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": hollow}), aid, root).unwrap_err().contains("abstract engineering meta-summary"));
    hive.db.run("update tasks set outcome=? where id=?", args!(details_only, cid));
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "keep_outcome": true}), aid, root).unwrap_err().contains("above `<details>`"));
    let concrete = "Compiled active rules into executable checks:\n\n| Rule | Before | After |\n|---|---|---|\n| Yellow ban | Prompt text | `ui-verify.mjs` rejects `#eab308` |\n| Phrase lists | Prompt text | `.hive/check-structure.mjs` fails CI |";
    assert!(hive.tool_inner("end_tasks", &json!({"task": cid, "done": true, "outcome": concrete}), aid, root).is_ok());
    assert_eq!(hive.check_completion_gates(aid, root, &json!({"done": true, "outcome": details_only})).unwrap_err().0, "tangible deliverable required");
    assert!(hive.check_completion_gates(aid, root, &json!({"done": true, "outcome": "Saved verified rule compilation examples."})).is_ok());
    let single = hive.add_task(req, &json!({"title": "Compile active rules deterministically as executable verifiers", "quote": "make more of them deterministic", "nodes": ["vm"], "mode": "direct"}));
    let said = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'codex','worker','Single','working',?,?)", args!(single, now(), now()));
    hive.db.run("update tasks set agent_id=? where id=?", args!(said, single));
    assert_eq!(hive.check_completion_gates(said, single, &json!({"done": true, "outcome": hollow})).unwrap_err().0, "tangible deliverable required");
    assert!(hive.check_completion_gates(said, single, &json!({"done": true, "outcome": "Rendered preview.\n\n![Preview](/api/files/preview.png)"})).is_ok());
    let _ = std::fs::remove_dir_all(&state);
}
