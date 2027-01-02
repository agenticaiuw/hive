use super::*;
use crate::{db::{now, Db}, hive::Engine};
use std::sync::Mutex;
static ENV_GUARD: Mutex<()> = Mutex::new(());

#[test]
fn parse_acceptance_criteria_and_fail_closed_verdict_checks() {
    assert_eq!(Hive::parse_acceptance_criteria(&Value::Null).unwrap(), Vec::<String>::new());
    for bad in [json!("str"), json!(42), json!([]), json!(["", "  "]), json!([9])] { assert!(Hive::parse_acceptance_criteria(&bad).is_err()); }
    let many: Value = Value::Array((0..15).map(|i| json!(format!("  c{i}  "))).collect());
    assert_eq!(Hive::parse_acceptance_criteria(&many).unwrap().len(), 12);
    let cap = Hive::parse_acceptance_criteria(&json!([" ", "x".repeat(400), "dup", "dup"])).unwrap();
    assert_eq!((cap.len(), cap[0].chars().count(), cap[1].as_str()), (2, 300, "dup"));
    let crits = vec!["Unit tests pass".into(), "Clippy clean".into()];
    let mk = |app: bool, sum: &str, res: Value| json!({"approve": app, "summary": sum, "results": res});
    let r1 = json!({"index":1,"criterion":"Unit tests pass","status":"pass","evidence":"ok","issue":""});
    let r2 = json!({"index":2,"criterion":"Clippy clean","status":"pass","evidence":"ok","issue":""});
    assert!(Hive::evaluate_acceptance_verdict(&mk(true, "All good", json!([r1, r2])), &crits).unwrap().0);
    let (ok_m, msg_m) = Hive::evaluate_acceptance_verdict(&mk(true, "Missing", json!([r1])), &crits).unwrap();
    assert!(!ok_m && msg_m.contains("[2] MISSING_PROOF:"));
    let (ok_f, msg_f) = Hive::evaluate_acceptance_verdict(&mk(true, "Fail", json!([{"index":1,"criterion":"Unit tests pass","status":"fail","evidence":"","issue":"test_x failed"}, r2])), &crits).unwrap();
    assert!(!ok_f && msg_f.contains("[1] FAIL: test_x failed"));
    let (ok_d, msg_d) = Hive::evaluate_acceptance_verdict(&mk(false, "Diff regression", json!([r1, r2])), &crits).unwrap();
    assert!(!ok_d && msg_d.contains("Diff regression"));
}

#[cfg(unix)]
#[test]
fn empty_diff_readonly_subagent_runs_acceptance_verifier_and_caches_pass() {
    use std::os::unix::fs::PermissionsExt;
    let _g = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-ro-acc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    let (cli, cnt) = (dir.join("fake-claude.sh"), dir.join("cnt"));
    std::fs::write(&cli, format!("#!/bin/sh\necho \"$*\" | grep -q -- '--tools Read' || exit 2\necho \"$*\" | grep -q -- '--dangerously-skip-permissions' && exit 3\nn=0; [ -f \"{0}\" ] && n=$(cat \"{0}\"); n=$((n+1)); echo \"$n\" > \"{0}\"\nif [ \"$n\" = \"1\" ]; then echo '{{\"structured_output\":{{\"approve\":false,\"summary\":\"No citations\",\"results\":[{{\"index\":1,\"criterion\":\"Cite line numbers\",\"status\":\"missing_proof\",\"evidence\":\"\",\"issue\":\"No file:line citations\"}}]}}}}'; else echo '{{\"structured_output\":{{\"approve\":true,\"summary\":\"OK\",\"results\":[{{\"index\":1,\"criterion\":\"Cite line numbers\",\"status\":\"pass\",\"evidence\":\"api.rs:42\",\"issue\":\"\"}}]}}}}'; fi\n", cnt.display())).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("HIVE_TEST_SELF_VERIFIER", "1");
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Claude { cmd: cli.to_string_lossy().into_owned(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
    let ts = now();
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Audit',?,'direct')", args!(ts, json!({"folder":dir.to_string_lossy(),"subagent_mode":"readonly","acceptance":["Cite line numbers"]}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude-agent','subagent','RO','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,acceptance_json,at,updated) values(?,'d','RO','Audit','[\"vm\"]','normal','working',?,'direct',?,?,?)", args!(req, aid, json!(["Cite line numbers"]).to_string(), ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    assert!(hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap()).contains("[Acceptance contract (verified independently read-only before done): 1. Cite line numbers]"));
    let (tag, msg) = hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Looks fine."})).unwrap_err();
    assert_eq!(tag, "acceptance verifier failed"); assert!(msg.contains("[1] MISSING_PROOF: No file:line citations"));
    hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Verified api.rs:42 enforces bearer auth on every protected endpoint with strict constant-time token checks, no action required."})).unwrap();
    assert_eq!((std::fs::read_to_string(&cnt).unwrap().trim(), hive.current_evidence(aid).acceptance_verified), ("2", true));
    hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Verified api.rs:42 enforces bearer auth on every protected endpoint with strict constant-time token checks, no action required."})).unwrap();
    assert_eq!(std::fs::read_to_string(&cnt).unwrap().trim(), "2");
    std::env::remove_var("HIVE_TEST_SELF_VERIFIER"); let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exception_only_lead_wakeup_silent_sibling_wave_complete_and_exception_escalation() {
    let dir = std::env::temp_dir().join(format!("hive-wave-wake-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
    let ts = now();
    let lead_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','Lead','idle',?,?)", args!(ts, ts));
    let lead_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Wave','{\"project\":\"wp\"}','direct')", args!(ts));
    let lead_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','Lead','Wave','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_r, lead_a, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_t, lead_a));
    let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S1','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
    let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'wp','S2','q2','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(lead_r, lead_a, ck1, ts, ts));
    let mk_sub = |nm: &str, st: &str, tgt: i64, dep: i64| -> (i64, i64) {
        let sa = if st == "working" { hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'working',?,?)", args!(nm, ts, ts)) } else { 0 };
        let sr = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','',?,?,'direct')", args!(ts, nm, json!({"parent_task_id":lead_t,"target_tasks":[tgt],"backing_task_id":tgt}).to_string()));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'wp',?,?,'[\"vm\"]','normal',?,?,'direct',?,?,?)", args!(sr, nm, nm, st, if sa > 0 { json!(sa) } else { Value::Null }, dep, ts, ts));
        if sa > 0 { hive.db.run("update agents set task_id=? where id=?", args!(tid, sa)); }
        (sa, tid)
    };
    let (s1_a, s1_t) = mk_sub("W1", "working", ck1, 0);
    let (_, s2_t) = mk_sub("W2", "waiting_on", ck2, s1_t);
    hive.tool_inner("end_tasks", &json!({"task":ck1,"done":true,"outcome":"Step 1 verified."}), s1_a, s1_t).unwrap();
    assert!(hive.finish(s1_a, s1_t, &json!({"done":true,"outcome":"Done step 1."})));
    assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(s2_t)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]).as_str()), ("working", "idle"));
    assert!(hive.db.get("select 1 from log where task_id=? and who='handoff' and text like '[wave progress]%'", args!(lead_t)).is_some());
    let s2_a = hive.db.get("select agent_id from tasks where id=?", args!(s2_t)).unwrap()["agent_id"].as_i64().unwrap();
    hive.tool_inner("end_tasks", &json!({"task":ck2,"done":true,"outcome":"Step 2 verified."}), s2_a, s2_t).unwrap();
    assert!(hive.finish(s2_a, s2_t, &json!({"done":true,"outcome":"Done step 2."})));
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]), "working");
    assert!(hive.db.get("select 1 from log where task_id=? and who='handoff' and text like 'Subagent wave complete (2 subagents finished%'", args!(lead_t)).is_some());
    hive.db.run("update agents set status='idle' where id=?", args!(lead_a));
    hive.db.run("update tasks set status='idle' where id=?", args!(lead_t));
    let ck3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S3','q3','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
    let ck4 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S4','q4','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
    let (s3_a, s3_t) = mk_sub("W3", "working", ck3, 0); let _ = mk_sub("W4", "working", ck4, 0);
    hive.mark_needs_gate(s3_a, s3_t, "Acceptance failed 3 times", "Inspect criteria");
    assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]), "working");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn verifier_failover_antigravity_gemini_and_outage_vs_genuine_rejection() {
    use std::os::unix::fs::PermissionsExt;
    let _g = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    std::env::remove_var("HIVE_TEST_SELF_VERIFIER");
    let dir = std::env::temp_dir().join(format!("hive-ver-failover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (bin, cx_home) = (dir.join("bin"), dir.join("codex"));
    std::fs::create_dir_all(&bin).unwrap(); std::fs::create_dir_all(&cx_home).unwrap();
    std::fs::write(cx_home.join("auth.json"), "{\"access_token\":\"tok\"}").unwrap();
    let (codex_hits, agy_hits, mode_file) = (dir.join("codex_hits"), dir.join("agy_hits"), dir.join("mode"));
    let (fake_codex, fake_claude, fake_agy) = (bin.join("codex"), bin.join("claude"), bin.join("agy"));
    std::fs::write(&mode_file, "quota_err").unwrap();
    std::fs::write(&fake_codex, format!("#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then exit 0; fi\necho 1 >> \"{0}\"\nm=$(cat \"{1}\")\nif [ \"$m\" = \"quota_err\" ]; then echo '{{\"type\":\"turn.failed\",\"error\":{{\"message\":\"You have hit your usage limit. Upgrade to Plus to continue using Codex.\"}}}}'; exit 1; fi\necho '{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"{{\\\"approve\\\":false,\\\"summary\\\":\\\"Unmet\\\",\\\"results\\\":[{{\\\"index\\\":1,\\\"criterion\\\":\\\"Unit test passes\\\",\\\"status\\\":\\\"fail\\\",\\\"evidence\\\":\\\"\\\",\\\"issue\\\":\\\"Missing edge test\\\"}}]}}\"}}}}'\n", codex_hits.display(), mode_file.display())).unwrap();
    std::fs::write(&fake_claude, "#!/bin/sh\necho '{\"loggedIn\":false}'\n").unwrap();
    std::fs::write(&fake_agy, format!("#!/bin/sh\nif [ \"$1\" = \"usage\" ]; then echo OK; exit 0; fi\nif [ \"$1\" = \"models\" ]; then printf 'gemini-helium-medium\\tGemini Helium (Medium)\\ngemini-4-neon-medium\\tGemini Neon (Medium)\\nclaude-opus-5-5-high\\tClaude Opus 5.5 (High)\\n'; exit 0; fi\nif [ \"$1\" = \"--help\" ]; then echo '--effort (low|medium|high)'; exit 0; fi\necho \"$*\" >> \"{}\"\nprintf '%s\\n' '{{\"conversation_id\":\"c1\",\"status\":\"SUCCESS\",\"response\":\"{{\\\"approve\\\":true,\\\"summary\\\":\\\"Verified on Gemini\\\",\\\"results\\\":[{{\\\"index\\\":1,\\\"criterion\\\":\\\"Unit test passes\\\",\\\"status\\\":\\\"pass\\\",\\\"evidence\\\":\\\"ok\\\",\\\"issue\\\":\\\"\\\"}}]}}\\n{{\\\"approve\\\": true, \\\"summary\\\": \\\"Verified on Gemini\\\", \\\"results\\\": [{{\\\"index\\\": 1, \\\"criterion\\\": \\\"Unit test passes\\\", \\\"status\\\": \\\"pass\\\", \\\"evidence\\\": \\\"ok\\\", \\\"issue\\\": \\\"\\\"}}]}}\\n\"}}'\n", agy_hits.display())).unwrap();
    for p in [&fake_codex, &fake_claude, &fake_agy] { std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: fake_codex.to_string_lossy().into_owned(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
    let ts = now();
    let lead_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','lead','Lead','idle',?,?)", args!(ts, ts));
    let lead_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Ship',?,'direct')", args!(ts, json!({"project":"demo","folder":dir.to_string_lossy()}).to_string()));
    let lead_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Lead','Ship','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_r, lead_a, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_t, lead_a));
    let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Check','check','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
    let sub_a = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','subagent','Sub','working','gemini-4-neon','medium',?,?)", args!(ts, ts));
    let sub_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Work',?,'direct')", args!(ts, json!({"parent_task_id":lead_t,"target_tasks":[ck],"folder":dir.to_string_lossy(),"acceptance":["Unit test passes"]}).to_string()));
    let sub_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,provider,model,effort,mode,acceptance_json,at,updated) values(?,'demo','Sub','Work','[\"vm\"]','normal','working',?,'antigravity','gemini-4-neon','medium','direct',?,?,?)", args!(sub_r, sub_a, json!(["Unit test passes"]).to_string(), ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_t, sub_a));
    crate::hive::router::record_provider_failure(&hive, "codex", "You've hit your usage limit. Upgrade to Plus to continue using Codex.");
    let _ = crate::ops::put_object(&hive, &json!({"kind":"quota_snapshot","scope":"","status":"open","title":"Q","data":{"providers":{"antigravity":{"available":true,"buckets":[{"group":"Gemini","id":"gemini-5h","label":"Gemini 5h","remaining_pct":80,"reset_time":"3h"},{"group":"Claude and GPT","id":"3p-weekly","label":"Claude and GPT Weekly","remaining_pct":0,"reset_time":"4d"}]}}}}));
    let cands = hive.verifier_candidate_providers("antigravity");
    assert!(!cands.contains(&"codex") && cands.first().copied() == Some("antigravity"), "cands={cands:?}");
    let vreq = AcceptanceVerifyReq { agent: sub_a, task: sub_t, target_tid: 0, cwd: &dir, base_ref: "HEAD", title: "Sub", quote: "Work", criteria: &["Unit test passes".into()], outcome: "Verified.", outcome_diff: "", outcome_html: "", scoped_files: &[], is_git: false, also_review_diff: false };
    let (ok, sum) = hive.verify_acceptance_independently(&vreq).expect("healthy Antigravity Gemini must succeed");
    let ah = std::fs::read_to_string(&agy_hits).unwrap_or_default();
    assert!(ok && sum.contains("Verified on Gemini") && !codex_hits.exists() && ah.contains("gemini-helium-medium"), "ok={ok} sum={sum:?} codex={} agy_hits={ah:?}", codex_hits.exists());
    crate::hive::router::record_provider_healthy(&hive, "codex");
    let (ok2, sum2) = hive.verify_acceptance_independently(&vreq).expect("mid-call failover should succeed on Antigravity");
    assert!(ok2 && sum2.contains("Verified on Gemini") && codex_hits.exists() && !crate::hive::router::is_provider_available(&hive, "codex"));
    crate::hive::router::record_provider_healthy(&hive, "codex");
    let _ = crate::ops::put_object(&hive, &json!({"kind":"quota_snapshot","scope":"","status":"open","title":"Q2","data":{"providers":{"codex":{"available":true,"buckets":[{"group":"Codex","id":"codex-primary","label":"Codex Primary","remaining_pct":0,"reset_time":"4h"}]},"antigravity":{"available":true,"buckets":[{"group":"Gemini","id":"gemini-5h","label":"Gemini 5h","remaining_pct":80,"reset_time":"3h"}]}}}}));
    assert!(!hive.verifier_candidate_providers("antigravity").contains(&"codex"));
    std::env::set_var("HIVE_TEST_SELF_VERIFIER", "1");
    hive.seed_agy_models(&["gemini-helium-low", "gemini-helium-medium", "gemini-4-carbon-medium", "gemini-4-carbon-high", "gemini-4-neon-medium", "gemini-4-neon-high"]);
    let ck_row = hive.db.get("select * from tasks where id=?", args!(ck)).unwrap();
    for _ in 0..3 {
        hive.with_evidence_mut(sub_a, |e| e.acceptance_verified = false);
        assert!(hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("Verified.", "", "")).is_ok());
        let sr = hive.db.get("select status, model, effort from tasks where id=?", args!(sub_t)).unwrap();
        assert_eq!((hive.current_evidence(sub_a).gate_rejections, s(&sr["status"]).as_str(), s(&sr["model"]).as_str(), s(&sr["effort"]).as_str()), (0, "working", "gemini-4-neon", "medium"));
    }
    assert!(hive.db.get("select 1 from log where task_id=? and who='check' and text like 'warn: acceptance verifier unavailable (provider/quota outage):%'", args!(sub_t)).is_some() && hive.db.get("select 1 from log where task_id=? and who='gate'", args!(sub_t)).is_none());
    hive.with_evidence_mut(sub_a, |e| e.acceptance_verified = false);
    hive.db.run("update tasks set status='done', outcome='Done.' where id=?", args!(ck));
    assert!(hive.check_completion_gates(sub_a, sub_t, &json!({"done":true,"outcome":"Verified and saved deliverable."})).is_ok() && hive.current_evidence(sub_a).gate_rejections == 0);
    hive.db.run("delete from objects where kind in ('provider_health','quota_snapshot')", &[]);
    std::fs::write(&mode_file, "genuine_reject").unwrap();
    hive.db.run("update tasks set status='working' where id=?", args!(ck));
    hive.db.run("update tasks set model='gemini-helium', effort='low' where id=?", args!(sub_t));
    hive.db.run("update agents set model='gemini-helium', effort='low' where id=?", args!(sub_a));
    hive.with_evidence_mut(sub_a, |e| { e.acceptance_verified = false; e.gate_rejections = 0; e.last_gate_tag.clear(); });
    let e1 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A1.", "", "")).unwrap_err();
    assert!(e1.contains("attempt 1/3") && e1.contains("[1] FAIL: Missing edge test") && !e1.contains("Attack the Premise"));
    let e2 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A2.", "", "")).unwrap_err();
    let a2 = hive.db.get("select status, model, effort from tasks where id=?", args!(sub_t)).unwrap();
    assert!(e2.contains("attempt 2/3") && e2.contains("Attack the Premise") && e2.contains("Auto-escalated") && (hive.current_evidence(sub_a).gate_rejections, s(&a2["model"]).as_str(), s(&a2["effort"]).as_str()) == (2, "gemini-4-carbon", "medium"));
    let e3 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A3.", "", "")).unwrap_err();
    let a3 = hive.db.get("select status, needs_kind from tasks where id=?", args!(sub_t)).unwrap();
    assert!(e3.contains("failed 3 times and escalated to Lead") && (s(&a3["status"]).as_str(), s(&a3["needs_kind"]).as_str(), s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]).as_str()) == ("needs", "harness", "working"));
    std::env::remove_var("HIVE_TEST_SELF_VERIFIER"); let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verifier_logs_include_files_target_skip_inprogress_retain_commands_and_clean_tree_commit_fallback() {
    let dir = std::env::temp_dir().join(format!("hive-ver-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub','working',?,?)", args!(ts, ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,started_at,at,updated) values(0,'d','Sub','q','[\"vm\"]','normal','working',?,'direct',?,?,?)", args!(aid, ts - 1_000, ts - 1_000, ts));
    let target_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'d','Target','q','[\"vm\"]','normal','working',0,'checklist',?,?)", args!(ts, ts));
    let long_cmd = format!("$ cargo test {}\ntest result: ok. 12 passed; 0 failed", "x".repeat(760));
    hive.log(aid, sub_tid, 0, "command", &long_cmd);
    hive.log(0, target_tid, 0, "files", "{\"path\":\"src/lib.rs\",\"added\":4,\"removed\":1}");
    hive.log(0, target_tid, 0, "diff", "--- a/src/lib.rs\n+++ b/src/lib.rs\n+ok");
    hive.log(aid, sub_tid, 0, "check", "pass: unit tests");
    hive.log(aid, sub_tid, 0, "tool-item", &json!({"id":"t-prog","tool":"run_command","status":"inProgress","arguments":{"command":"cargo test"}}).to_string());
    for i in 0..25 {
        hive.log(aid, sub_tid, 0, "tool-item", &json!({"id":format!("r-{i}"),"tool":"read_file","status":"completed","arguments":{"path":format!("f{i}.rs")}}).to_string());
    }
    let logs = hive.collect_verifier_logs(aid, sub_tid, target_tid);
    assert!(logs.contains("- [command]") && logs.contains("test result: ok. 12 passed; 0 failed"), "command row & footer >600 chars must be preserved: {logs}");
    assert!(logs.contains("- [files]") && logs.contains("src/lib.rs"), "files row from target_tid must be included: {logs}");
    assert!(logs.contains("- [diff]") && logs.contains("+ok"), "diff row from target_tid must be included: {logs}");
    assert!(logs.contains("- [check]") && logs.contains("pass: unit tests"), "check row must be retained: {logs}");
    assert!(!logs.contains("inProgress"), "noisy inProgress tool-item duplicates must be excluded: {logs}");
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success(), "git {a:?}");
    git(&["init", "-q"]); git(&["config", "user.email", "t@example.com"]); git(&["config", "user.name", "T"]);
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    git(&["add", "."]); git(&["commit", "-q", "-m", "task commit"]);
    let (stat, patch) = hive.collect_recent_task_commits_bundle(&dir, sub_tid, target_tid, &[]);
    assert!(stat.contains("task commit") && patch.contains("+hello"), "stat={stat:?} patch={patch:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
