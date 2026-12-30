use super::parking::{infer_shared_compute_writes_with_config, PARKED_PROGRESS};
use super::{Engine, Hive};
use crate::{api, args, db::{now, Db}, http, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

fn make_hive() -> (Arc<Hive>, String) {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
    hive.db.run("insert into tokens(hash,node,at) values(?,'test',1)", args!(api::hash("test-tok")));
    (hive, "Bearer test-tok".into())
}

fn call_api(hive: &Arc<Hive>, auth: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
    let bytes = if body.is_null() { vec![] } else { serde_json::to_vec(&body).unwrap() };
    let r = api::handle(hive, http::Req { method: method.into(), path: path.into(), query: HashMap::new(), headers: [("authorization".into(), auth.into())].into(), body: bytes, peer: "127.0.0.1".into() });
    (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
}

fn seed_session(hive: &Arc<Hive>, proj: &str, name: &str, prompt: &str) -> (i64, i64, i64) {
    let ts = now();
    let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','',?,?,'direct','')", args!(ts, prompt, json!({"project": proj, "folder": format!("/tmp/{proj}")}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker',?,'working',?,?)", args!(name, ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,?,?,?,'[\"vm\"]','working',?,'direct',?,?)", args!(req, proj, name, prompt, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    hive.db.run("insert or ignore into projects(slug,title,summary,default_nodes,status,path,lead_agent_id,updated) values(?,?,'','[\"vm\"]','active',?,?,?)", args!(proj, proj, format!("/tmp/{proj}"), aid, ts));
    (req, aid, root)
}

#[test]
fn passive_waiting_placeholders_blocked_while_legitimate_prompts_and_status_parked_succeed() {
    let (hive, auth) = make_hive();
    let (req, aid, root) = seed_session(&hive, "proj-a", "Worker A", "Train model on Colab, confirm deploy, and enter API key");
    let ts = now();
    let mk_ck = |title: &str| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'proj-a',?,'q','[\"vm\"]','working',?,'checklist',?,?)", args!(req, title, aid, ts, ts));
    let (t_colab, t_defer, t_legit, t_multi, t_park) = (mk_ck("Colab run"), mk_ck("Deferred job"), mk_ck("2FA login"), mk_ck("Choose compute"), mk_ck("Park cleanly"));

    // 1. Passive 1-option Waiting-on-you placeholders are rejected via end_tasks, ask_owner, and HTTP /end.
    for payload in [
        json!({"task": t_colab, "status": "waiting_for_owner", "why": "Colab GPU is currently busy with another project", "need": "Click below once Colab is free to start training", "options": [{"label": "Colab is free — start training", "recommended": true}]}),
        json!({"task": t_defer, "done": false, "why": "Parked until next week when credits replenish", "need": "Resume whenever you're ready", "options": [{"label": "Resume now", "recommended": true}]}),
        json!({"task": t_defer, "status": "waiting_for_owner", "why": "Nothing needed right now — holding this task for later", "need": "Click to unpark when ready", "options": [{"label": "Start later", "recommended": true}]}),
    ] {
        let err = hive.tool_inner("end_tasks", &payload, aid, root).unwrap_err();
        assert!(err.contains("status=\"parked\"") && err.contains("gpu:<name>") && err.contains("depends_on"), "unexpected error: {err}");
    }
    let ask_err = hive.tool_inner("ask_owner", &json!({"task": t_colab, "question": "Click below once Colab is free to start training", "grounded_in": "Colab GPU is busy running another project", "options": [{"label": "Colab is free"}]}), aid, root).unwrap_err();
    assert!(ask_err.contains("status=\"parked\""), "ask_owner error: {ask_err}");
    let ext_tid = hive.add_task(req, &json!({"title": "External Colab task", "quote": "Train model on Colab", "nodes": ["mac"], "mode": "external", "agent": "antigravity:park-ext"}));
    let (st_http, v_http) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{ext_tid}/end"), json!({"done": false, "why": "Waiting for another project's training run to finish", "need": "Click when ready to resume", "options": [{"label": "Ready to resume"}]}));
    assert_eq!(st_http, 400);
    assert!(s(&v_http["error"]).contains("status=\"parked\""), "http err: {v_http}");
    let (st_ep, _) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{ext_tid}/end"), json!({"status": "parked", "outcome": "Parked externally until Colab frees up."}));
    assert_eq!(st_ep, 200);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(ext_tid)).unwrap()["status"]), "idle");

    // 2. Legitimate 1-option human-only blockers (2FA / login / deploy) and 2+ option choices still pass.
    assert!(hive.tool_inner("end_tasks", &json!({"task": t_legit, "status": "waiting_for_owner", "why": "Google Colab Pro login expired — 2FA Passkey required", "need": "Sign in to Colab Pro and approve 2FA", "options": [{"label": "Signed in", "recommended": true}]}), aid, root).is_ok());
    assert!(hive.tool_inner("end_tasks", &json!({"task": t_multi, "status": "waiting_for_owner", "why": "Colab GPU is busy — pick execution target", "need": "Wait for Colab or run on local CPU?", "options": [{"label": "Wait for Colab", "recommended": true}, {"label": "Run on local CPU"}]}), aid, root).is_ok());

    // 3. First-class status="parked" sets idle, clears needs_kind, preserves outcome, and emits 0 Waiting badges.
    let parked: Value = serde_json::from_str(&s(&hive.tool_inner("end_tasks", &json!({"task": t_park, "status": "parked", "outcome": "Prepared notebook v2; waiting for weekend compute budget.", "why": "Deferred until weekend"}), aid, root).unwrap())).unwrap();
    assert_eq!((&parked["updated"][0]["status"], &parked["updated"][0]["parked"], &parked["updated"][0]["progress"]), (&json!("idle"), &json!(true), &json!(PARKED_PROGRESS)));
    let row = hive.db.get("select status, needs_kind, progress, outcome from tasks where id=?", args!(t_park)).unwrap();
    assert_eq!((s(&row["status"]).as_str(), s(&row["needs_kind"]).as_str(), s(&row["progress"]).as_str(), s(&row["outcome"]).as_str()), ("idle", "", PARKED_PROGRESS, "Prepared notebook v2; waiting for weekend compute budget."));
    // Parked tasks are excluded from unfinished_session_checklist_tasks and stay idle across tick().
    assert!(!hive.unfinished_session_checklist_tasks(aid, root, false).iter().any(|r| r["id"].as_i64() == Some(t_park)));
    hive.tick();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_park)).unwrap()["status"]), "idle");
}

#[test]
fn park_and_resume_api_clears_waiting_badges_preserves_history_and_respects_deps() {
    let (hive, auth) = make_hive();
    let (req, aid, root) = seed_session(&hive, "proj-a", "Lead A", "Ship feature and review plan");
    let ts = now();
    let t_sib = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'proj-a','Active sibling','q','[\"vm\"]','working',?,'checklist',?,?)", args!(req, aid, ts, ts));
    let t_wait = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,needs_kind,outcome,why,need,agent_id,mode,at,updated) values(?,'proj-a','Pending choice','q','[\"vm\"]','needs','owner','Saved draft v1','Need decision','Pick option A or B',?,'checklist',?,?)", args!(req, aid, ts, ts));
    ops::save_clarification(&hive, t_wait, "Need decision", "Pick option A or B", &json!([{"label":"A"},{"label":"B"}]));
    hive.bump();

    let (_, st_before) = call_api(&hive, &auth, "GET", "/api/state", Value::Null);
    assert_eq!((st_before["waiting_counts"]["proj-a"].as_i64(), st_before["home_waiting_count"].as_i64()), (Some(1), Some(1)));

    // 1. POST /api/tasks/:id/park silences Waiting badge, preserves outcome/need, leaves active sibling running!
    let (code_p, res_p) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{t_wait}/park"), json!({}));
    assert_eq!((code_p, res_p["ok"].as_bool(), res_p["status"].as_str(), res_p["progress"].as_str()), (200, Some(true), Some("idle"), Some(PARKED_PROGRESS)));
    let r_parked = hive.db.get("select status, needs_kind, outcome, need, progress from tasks where id=?", args!(t_wait)).unwrap();
    assert_eq!((s(&r_parked["status"]).as_str(), s(&r_parked["needs_kind"]).as_str(), s(&r_parked["outcome"]).as_str(), s(&r_parked["need"]).as_str(), s(&r_parked["progress"]).as_str()), ("idle", "", "Saved draft v1", "Pick option A or B", PARKED_PROGRESS));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_sib)).unwrap()["status"]), "working", "parking a checklist item must not halt sibling work");
    assert!(ops::open_clarify_for(&hive, t_wait).is_null());

    // 2. Even if a legacy DB row has status='idle' AND stale needs_kind='owner', /api/state never counts it as Waiting!
    hive.db.run("update tasks set needs_kind='owner' where id=?", args!(t_wait));
    hive.bump();
    let (_, st_after) = call_api(&hive, &auth, "GET", "/api/state", Value::Null);
    let tw_json = st_after["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(t_wait)).unwrap();
    assert_eq!((st_after["waiting_counts"]["proj-a"].as_i64(), st_after["home_waiting_count"].as_i64(), tw_json["human_required"].as_bool(), tw_json["needs_kind"].as_str().unwrap_or("")), (Some(0), Some(0), Some(false), ""));

    // Scheduler tick() & resume_working() never auto-requeue or drop parked tasks (even when old).
    hive.db.run("update tasks set updated=? where id=?", args!(ts - 10 * 86_400_000, t_wait));
    hive.tick();
    hive.resume_working();
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_wait)).unwrap()["status"]), "idle");

    // 3. POST /api/tasks/:id/resume with unmet depends_on transitions cleanly to waiting_on (not working/needs).
    hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(t_sib, json!([t_sib]).to_string(), t_wait));
    let (code_rw, res_rw) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{t_wait}/resume"), json!({}));
    assert_eq!((code_rw, res_rw["ok"].as_bool(), res_rw["status"].as_str()), (200, Some(true), Some("waiting_on")));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_wait)).unwrap()["status"]), "waiting_on");

    // 4. Re-park, complete dependency, then resume -> opens/wakes owning session immediately without clobbering Lead root!
    assert_eq!(call_api(&hive, &auth, "POST", &format!("/api/tasks/{t_wait}/park"), json!({})).0, 200);
    hive.db.run("update tasks set status='done', outcome='Done', completed_at=? where id=?", args!(ts, t_sib));
    hive.db.run("update agents set status='idle' where id=?", args!(aid));
    let (code_r, res_r) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{t_wait}/resume"), json!({}));
    assert_eq!((code_r, res_r["ok"].as_bool()), (200, Some(true)));
    assert!(matches!(res_r["status"].as_str(), Some("open" | "working")));
    assert_eq!(hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64(), Some(root), "resuming a checklist item must preserve the Lead's root task_id");
    assert!(hive.db.get("select 1 from log where agent_id=? and task_id=? and who='owner' and instr(text,'Resume')>0", args!(aid, t_wait)).is_some());

    // 5. Parking a done task rejects with 409.
    assert_eq!(call_api(&hive, &auth, "POST", &format!("/api/tasks/{t_sib}/park"), json!({})).0, 409);
}

#[test]
fn auto_cross_project_colab_gpu_inference_serialization_and_unblock_on_park_or_done() {
    // 1. Core default is strictly OFF; opt-in HIVE_PERSONAL_GATES=1 and generic HIVE_SHARED_RESOURCE_RULES work cleanly.
    for (title, quote) in [
        ("Train classifier v2 on Colab A100", "train classifier v2 on colab a100"),
        ("Fine-tune voice model in Colab notebook (10 epochs)", "fine-tune in colab"),
        ("Resume checkpoint training on Google Colab H100", "resume checkpoint on colab h100"),
        ("Run Colab L4 GPU benchmark and budget 5 CU", "colab l4 gpu 5 cu"),
        ("Kick off Colab G4 training run", "colab g4 training"),
        ("Execute eval.ipynb on Colab T4", "run eval.ipynb on colab t4"),
    ] {
        assert!(infer_shared_compute_writes_with_config(&[], &[], title, quote, false, false, "").is_empty(), "core default must not auto-inject gpu:colab for {title}");
        assert!(infer_shared_compute_writes_with_config(&[], &[], title, quote, false, true, "").contains(&"gpu:colab".to_string()), "expected gpu:colab when HIVE_PERSONAL_GATES=1 for {title}");
    }
    assert_eq!(infer_shared_compute_writes_with_config(&["gpu:h100".into()], &[], "Any title", "", false, false, ""), vec!["gpu:h100".to_string()]);
    assert!(infer_shared_compute_writes_with_config(&["colab:a100".into()], &[], "Any title", "", false, true, "").contains(&"gpu:colab".to_string()));
    assert!(infer_shared_compute_writes_with_config(&["gpu:h100".into()], &[], "Any title", "", false, true, "").contains(&"gpu:colab".to_string()));
    assert!(infer_shared_compute_writes_with_config(&[], &[], "Run job on lab rig", "", false, false, "gpu:cluster-a=h100|a100,device:lab=lab rig").contains(&"device:lab".to_string()));
    assert!(infer_shared_compute_writes_with_config(&[], &[], "Eval on H100", "", false, false, "gpu:cluster-a=h100|a100").contains(&"gpu:cluster-a".to_string()));
    for (title, quote, ro) in [
        ("Check Colab training status", "check colab training status", false),
        ("Audit Colab notebook cells for leaks", "audit colab notebook", false),
        ("Inspect Colab GPU compute units remaining", "inspect colab compute units", false),
        ("Monitor Colab checkpoint logs", "monitor colab logs", false),
        ("Download checkpoint from Colab Drive", "download checkpoint from colab", false),
        ("Run local CPU unit tests on Mac", "run local cpu tests on mac", false),
        ("Train tiny model locally on Mac MPS without Colab", "train locally without colab", false),
        ("Edit src/trainer.py", "edit trainer", false),
        ("Inspect Colab H100 training run", "inspect colab h100 training", true),
    ] {
        assert!(!infer_shared_compute_writes_with_config(&[], &[], title, quote, ro, true, "").contains(&"gpu:colab".to_string()), "must NOT infer gpu:colab for {title}");
    }
    assert!(infer_shared_compute_writes_with_config(&[], &["gpu:colab".into()], "Train on Colab A100", "", false, true, "").is_empty());

    // 2. Cross-project automatic deferral using user-supplied dynamic `gpu:<name>` tags (zero hardcoded ML inference).
    let (hive, auth) = make_hive();
    let (_, aid_a, root_a) = seed_session(&hive, "proj-a", "Worker A", "Train classifier v1 on shared GPU and write report");
    let (_, aid_b, root_b) = seed_session(&hive, "proj-b", "Worker B", "Fine-tune encoder v2 on shared GPU, check GPU status, and run local Mac CPU tests");

    let add_a: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Train classifier v1", "quote": "Train classifier v1 on shared GPU", "estimated_mins": 20, "writes": ["gpu:shared-a"]}), aid_a, root_a).unwrap())).unwrap();
    let tid_a = add_a["tasks"][0]["id"].as_i64().unwrap();
    assert!(add_a["tasks"][0]["writes"].as_array().unwrap().contains(&json!("gpu:shared-a")));

    // Project B's writer auto-defers into waiting_on (zero Waiting-on-you badge!) while unrelated status check & local Mac CPU tests stay open!
    let add_b: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Fine-tune encoder v2", "quote": "Fine-tune encoder v2 on shared GPU", "estimated_mins": 30, "writes": ["gpu:shared-a"]},
        {"title": "Check GPU status", "quote": "check GPU status", "estimated_mins": 3},
        {"title": "Run local Mac CPU tests", "quote": "run local Mac CPU tests", "estimated_mins": 5}
    ]}), aid_b, root_b).unwrap())).unwrap();
    let (tid_b, tid_ro, tid_mac) = (add_b["tasks"][0]["id"].as_i64().unwrap(), add_b["tasks"][1]["id"].as_i64().unwrap(), add_b["tasks"][2]["id"].as_i64().unwrap());
    assert_eq!((s(&add_b["tasks"][0]["status"]).as_str(), &add_b["tasks"][0]["auto_depends_on"]), ("waiting_on", &json!([tid_a])));
    assert_eq!((s(&add_b["tasks"][1]["status"]).as_str(), add_b["tasks"][1].get("auto_depends_on")), ("open", None));
    assert_eq!((s(&add_b["tasks"][2]["status"]).as_str(), add_b["tasks"][2].get("auto_depends_on")), ("open", None));
    let prog_b = s(&hive.db.get("select progress from tasks where id=?", args!(tid_b)).unwrap()["progress"]);
    assert!(prog_b.contains("[proj-a]") && prog_b.contains("gpu:shared-a"), "prog_b: {prog_b}");
    let (_, st0) = call_api(&hive, &auth, "GET", "/api/state", Value::Null);
    assert_eq!((st0["waiting_counts"]["proj-b"].as_i64(), st0["home_waiting_count"].as_i64()), (Some(0), Some(0)));

    // Project C direct session via start_direct_session auto-defers into waiting_on behind [tid_a, tid_b]!
    let c_res = hive.start_direct_session(&json!({"title": "Run eval job", "prompt": "Eval model v3 on shared GPU", "project": "proj-c", "writes": ["gpu:shared-a"]})).unwrap();
    let tid_c = c_res["id"].as_i64().unwrap();
    assert_eq!(s(&c_res["status"]), "waiting_on");

    // Manual explicit depends_on on tid_a must NOT be released when tid_a is parked.
    let add_manual: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Write report", "quote": "write report", "estimated_mins": 5, "depends_on": [tid_a]}), aid_a, root_a).unwrap())).unwrap();
    let tid_manual = add_manual["tasks"][0]["id"].as_i64().unwrap();

    // 3. Parking tid_a immediately releases & wakes tid_b (proj-b), keeps tid_c FIFO behind tid_b, and keeps manual dependent waiting!
    hive.db.run("update agents set status='idle' where id=?", args!(aid_b));
    let (cp, rp) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{tid_a}/park"), json!({}));
    assert_eq!((cp, rp["ok"].as_bool()), (200, Some(true)));
    assert!(rp["unblocked"].as_array().unwrap().contains(&json!(tid_b)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_b)).unwrap()["status"]), "working");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "waiting_on");
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_manual)).unwrap()["status"]), "waiting_on");

    // 4. Resuming tid_a while tid_b holds gpu:shared-a queues tid_a cleanly into waiting_on (zero collision)!
    let (cr, rr) = call_api(&hive, &auth, "POST", &format!("/api/tasks/{tid_a}/resume"), json!({}));
    assert_eq!((cr, rr["status"].as_str()), (200, Some("waiting_on")));
    assert!(rr["waiting_on"].as_array().unwrap().contains(&json!(tid_b)));

    // 5. Completing tid_b unblocks tid_c cleanly!
    hive.tool_inner("end_tasks", &json!({"task": tid_b, "done": true, "outcome": "Fine-tuned encoder v2 on shared GPU (val loss 0.14)."}), aid_b, root_b).unwrap();
    assert_ne!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "waiting_on");
    let _ = (tid_ro, tid_mac);
}

#[test]
fn subagent_checkpoint_gate_skips_untouched_untracked_dirs_and_blocks_dirty_tracked_edits() {
    let base = std::env::temp_dir().join(format!("hive-sub-ckpt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, repo) = (base.join("state"), base.join("demo-repo"));
    std::fs::create_dir_all(state.join("files")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("src/app.rs"), "pub fn run() {}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    std::fs::create_dir_all(repo.join("scratch")).unwrap();
    std::fs::write(repo.join("scratch/clip.bin"), [0u8, 1, 2, 3]).unwrap();

    // Non-stub Hive with an online Mac node so check_remote_mac_commit_checkpoint exercises real probe parsing + filtering.
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, String::new(), String::new());
    let ts = now();
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-1','mac','Mac','[]',?)", args!(ts));
    let lead_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Lead',?,'direct','')", args!(ts, json!({"project":"demo-repo","folder":"/Users/you/demo-repo","edit_on_device":"mac"}).to_string()));
    let lead_tid = hive.add_task(lead_req, &json!({"title":"Lead","quote":"Lead","nodes":["vm","mac"],"mode":"direct"}));

    let mk_sub = |name: &str| {
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','',?,?,'direct','')", args!(ts, name, json!({"parent_task_id": lead_tid, "project":"demo-repo", "folder":"/Users/you/demo-repo", "edit_on_device":"mac"}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'working',?,?)", args!(name, ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-repo',?,?,'[\"vm\",\"mac\"]','working',?,'direct',?,?)", args!(req, name, name, aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        (aid, tid)
    };
    let answer_probe = |h: Arc<Hive>, reply: String| std::thread::spawn(move || {
        for _ in 0..200 {
            if let Some(c) = h.db.get("select id from calls where tool='mac_shell' and status='queued' order by id desc limit 1", &[]) {
                h.db.run("update calls set status='done', result=? where id=?", args!(json!({"text": reply}).to_string(), c["id"].as_i64().unwrap()));
                h.bump();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("expected queued mac_shell probe call");
    });

    // 1. Subagent with zero edits inside <repo> (only read-only open() + /tmp/work mutations) is NOT blocked.
    let (sa1, st1) = mk_sub("Sub zero repo edits");
    hive.log(sa1, st1, 0, "tool-item", &json!({"tool":"mac_shell","status":"completed","arguments":{"command":"cd /Users/you/demo-repo && python3 -c \"print(open('README.md').read())\""}}).to_string());
    hive.log(sa1, st1, 0, "tool-item", &json!({"tool":"mac_shell","status":"completed","arguments":{"command":"mkdir -p /tmp/work && cp /tmp/a /tmp/work/b"}}).to_string());
    hive.log(sa1, st1, 0, "tool-item", &json!({"tool":"mac_put_file","status":"completed","arguments":{"path":"/tmp/work/helper.py"}}).to_string());
    assert!(hive.check_completion_gates(sa1, st1, &json!({"done":true,"outcome":"Verified /tmp/work artifacts cleanly with zero repo edits."})).is_ok());

    // 2. Subagent that touched <repo> via shell when repo ONLY has pre-existing untracked `?? scratch/` is NOT blocked.
    let (sa2, st2) = mk_sub("Sub only preexisting untracked");
    hive.log(sa2, st2, 0, "tool-item", &json!({"tool":"mac_shell","status":"completed","arguments":{"command":"cd /Users/you/demo-repo && touch /tmp/check.ok"}}).to_string());
    let j_untracked = answer_probe(hive.clone(), "HIVE_GIT 1 0 1700000000 0 0 1700000100\nHIVE_STATUS:?? scratch/\n".into());
    let r2 = hive.check_completion_gates(sa2, st2, &json!({"done":true,"outcome":"Verified workspace cleanly; no tracked files changed."}));
    j_untracked.join().unwrap();
    assert!(r2.is_ok(), "pre-existing untracked dir must not block subagent: {r2:?}");

    // 3. Subagent that actually edited tracked `src/app.rs` inside <repo> (even alongside `?? scratch/`) STILL blocks with exact non-empty path.
    let (sa3, st3) = mk_sub("Sub edited tracked file");
    hive.log(sa3, st3, 0, "tool-item", &json!({"tool":"mac_put_file","status":"completed","arguments":{"path":"/Users/you/demo-repo/src/app.rs"}}).to_string());
    let j_dirty = answer_probe(hive.clone(), "HIVE_GIT 2 18 1700000000 0 0 1700000100\nHIVE_STATUS: M src/app.rs\nHIVE_STATUS:?? scratch/\n".into());
    let (tag3, msg3) = hive.check_completion_gates(sa3, st3, &json!({"done":true,"outcome":"Updated src/app.rs logic."})).unwrap_err();
    j_dirty.join().unwrap();
    assert_eq!(tag3, "remote workspace commit");
    assert!(msg3.contains("Checkpoint commit required in `/Users/you/demo-repo` (1 dirty file(s)): `src/app.rs`"), "got: {msg3}");
    assert!(!msg3.contains("scratch/"), "must not blame unrelated untracked dir: {msg3}");

    // 4. Local direct worker editing only /tmp/work is NOT blocked on <repo> (with `?? scratch/`), while editing tracked `src/app.rs` (>=250 lines) IS blocked listing `src/app.rs`.
    let loc_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Local work',?,'direct','')", args!(ts, json!({"project":"demo-repo","folder":repo.to_string_lossy()}).to_string()));
    let loc_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Local','working',?,?)", args!(ts, ts));
    let loc_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,status,agent_id,mode,at,updated) values(?,'demo-repo','Local work','Local work','[\"vm\"]','working',?,'direct',?,?)", args!(loc_req, loc_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(loc_tid, loc_aid));
    hive.with_evidence_mut(loc_aid, |ev| { ev.ever_edited = true; ev.edited = false; ev.edited_files.insert("/tmp/work/note.txt".into()); });
    assert!(hive.check_completion_gates(loc_aid, loc_tid, &json!({"done":true,"outcome":"Wrote /tmp/work/note.txt cleanly."})).is_ok());

    std::fs::write(repo.join("src/app.rs"), "pub fn run() {}\n".repeat(260)).unwrap();
    let app_abs = repo.join("src/app.rs").to_string_lossy().into_owned();
    hive.with_evidence_mut(loc_aid, |ev| { ev.ever_edited = true; ev.edited = false; ev.edited_files.clear(); ev.edited_files.insert(app_abs); });
    let (ltag, lmsg) = hive.check_completion_gates(loc_aid, loc_tid, &json!({"done":true,"outcome":"Expanded src/app.rs cleanly."})).unwrap_err();
    assert_eq!(ltag, "dirty workspace commit");
    assert!(lmsg.contains("Checkpoint commit required") && lmsg.contains("`src/app.rs`") && !lmsg.contains("scratch/"), "got: {lmsg}");

    let _ = std::fs::remove_dir_all(&base);
}
