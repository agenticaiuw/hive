//! End-to-end invariant tests for #4581/R652 (1:1 subagent == In progress), Vitals auto-repair, and live subagent outcome logs.
use hive_server::{api, db::{self, catchup_view, Db}, hive::{Engine, Hive}, http::Req};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{atomic::{AtomicU64, Ordering}, Arc}};

static SEQ: AtomicU64 = AtomicU64::new(1);
struct Tmp(PathBuf);
impl Drop for Tmp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn setup(tag: &str) -> (Arc<Hive>, String, Tmp) {
    let d = std::env::temp_dir().join(format!("hive-parity-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    let hive = Hive::new(Db::open(":memory:"), d.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "p".into(), String::new());
    let tok = format!("tok-{tag}");
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(&tok)), json!("test"), json!(db::now())]);
    (hive, tok, Tmp(d))
}
fn get(h: &Arc<Hive>, tok: &str, path: &str) -> Value {
    let r = api::handle(h, Req { method: "GET".into(), path: path.into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(r.status, 200, "GET {path}: {}", String::from_utf8_lossy(&r.body)); serde_json::from_slice(&r.body).unwrap()
}
fn st(h: &Hive, id: i64) -> String { h.db.get("select status from tasks where id=?", &[json!(id)]).unwrap()["status"].as_str().unwrap_or("").into() }
fn seed(h: &Arc<Hive>, slug: &str) -> (i64, i64, i64, i64, i64) {
    let ts = db::now();
    let rid = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Fix parity, logs, tests','{}','direct','')", &[json!(ts)]);
    let aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", &[json!(ts), json!(ts)]);
    let root = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,?,'Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(rid), json!(slug), json!(aid), json!(ts), json!(ts)]);
    h.db.run("update agents set task_id=? where id=?", &[json!(root), json!(aid)]);
    h.db.run("insert into projects(slug,title,lead_agent_id,updated) values(?,?,?,?)", &[json!(slug), json!(slug), json!(aid), json!(ts)]);
    let mk = |t: &str| h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,?,?,?,'[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(slug), json!(t), json!(t), json!(aid), json!(ts), json!(ts)]);
    (aid, root, mk("Fix parity"), mk("Stream live logs"), mk("Add tests"))
}

#[test]
fn subagent_parity_binding_exit_demotion_vitals_and_live_outcome_logs() {
    let (h, tok, _t) = setup("e2e");
    let (aid, root, ck1, ck2, ck3) = seed(&h, "parity-proj");
    let ts = db::now();
    let st0 = catchup_view::start_tasks_batch(&h, &json!({"task": ck1})).unwrap();
    assert_eq!((st0["started"].as_array().unwrap().len(), st0["deferred_to_open"].as_array().unwrap().len(), st(&h, ck1).as_str()), (0, 1, "open"));
    h.db.run("update tasks set status='working', updated=? where id in (?,?)", &[json!(ts), json!(ck1), json!(ck2)]); h.bump();
    let vis_w = |v: &Value| v["tasks"].as_array().unwrap().iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && t["mode"] == "checklist" && t["status"] == "working").count();
    assert_eq!(vis_w(&get(&h, &tok, "/api/state")), 0);
    let vit = h.refresh_vitals();
    assert!(vit["subagent_parity"]["drift_agents"].as_i64().unwrap_or(0) >= 1 && vit["alerts"].as_array().unwrap().iter().any(|a| a["id"] == "subagent_parity_drift" && a["severity"] == "warn"));
    h.maybe_run_closed_loop_remediation();
    assert_eq!((st(&h, ck1).as_str(), st(&h, ck2).as_str(), h.refresh_vitals()["subagent_parity"]["drift_agents"].as_i64()), ("open", "open", Some(0)));

    assert!(!h.run_tool("spawn_subagent", &json!({"title":"M","prompt":"Two","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck1,ck2]}), aid, root).0);
    let (ok1, t1, _) = h.run_tool("spawn_subagent", &json!({"title":"Logs Specialist","prompt":"Work","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck1]}), aid, root);
    assert!(ok1, "{t1}");
    let sp1: Value = serde_json::from_str(&t1).unwrap(); let s1 = sp1["task_id"].as_i64().unwrap();
    let s1_aid = h.db.get("select agent_id from tasks where id=?", &[json!(s1)]).unwrap()["agent_id"].as_i64().unwrap();
    assert_eq!((sp1["backing_task_id"].as_i64(), st(&h, ck1).as_str()), (Some(ck1), "working"));
    assert!(!h.run_tool("spawn_subagent", &json!({"title":"Dup","prompt":"Dup","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck1]}), aid, root).0);
    h.db.run("update agents set status='idle' where id=?", &[json!(aid)]); h.db.run("update tasks set status='working', updated=? where id=?", &[json!(ts), json!(ck2)]); h.bump();
    assert_eq!(get(&h, &tok, &format!("/api/tasks/{root}"))["subagents"].as_array().unwrap().iter().find(|s| s["task_id"].as_i64() == Some(s1)).unwrap()["target_task_ids"], json!([ck1]));
    let s_api = get(&h, &tok, "/api/state");
    let vs = |id: i64| s_api["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap()["status"].as_str().unwrap();
    assert_eq!((vis_w(&s_api), vs(ck1), vs(ck2)), (1, "working", "open"));
    h.tick(); assert_eq!((st(&h, ck1).as_str(), st(&h, ck2).as_str()), ("working", "open"));

    h.db.run("update tasks set status='working' where id=?", &[json!(ck2)]);
    let (ok0, t0, _) = h.run_tool("spawn_subagent", &json!({"title":"Prior Specialist","prompt":"Prior step","provider":"codex","model":"gpt-6.1-sol","effort":"low"}), aid, root);
    assert!(ok0, "{t0}");
    let s0 = serde_json::from_str::<Value>(&t0).unwrap()["task_id"].as_i64().unwrap();
    let s0_aid = h.db.get("select agent_id from tasks where id=?", &[json!(s0)]).unwrap()["agent_id"].as_i64().unwrap();
    h.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'command','npm run lint')", &[json!(ts - 180_000), json!(s0_aid), json!(s0)]);
    h.end_task(s0, &json!({"done":true,"outcome":"Lint clean"})).unwrap();
    h.db.run("update tasks set status='working', active_ms=174856, human_wait_ms=13698 where id=?", &[json!(ck2)]);
    assert!(h.run_tool("end_tasks", &json!({"task":ck2,"done":false,"depends_on":[s0, s1],"why":"Waiting on subagent"}), aid, root).0);
    assert_eq!(st(&h, ck2).as_str(), "waiting_on");
    let hr = ts - 3_600_000;
    h.db.run("update tasks set at=?, updated=? where id=?", &[json!(hr), json!(hr + 1_000), json!(ck2)]);
    h.db.run("update tasks set started_at=?, phase_changed_at=?, active_ms=60000 where id=?", &[json!(ts - 90_000), json!(ts - 30_000), json!(s1)]);
    h.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'progress','1-hour-old Lead triage'),(?,?,?,0,'command','cargo test --test subagent_parity'),(?,?,?,0,'orchestrator','Internal orchestrator')", &[json!(hr + 500), json!(aid), json!(root), json!(ts - 2_000), json!(s1_aid), json!(s1), json!(ts - 500), json!(s1_aid), json!(s1)]);
    h.bump();
    let out = get(&h, &tok, &format!("/api/tasks/{ck2}/outcome"));
    let steps = out["steps"].as_array().unwrap();
    assert_eq!((out["active_subagent"]["task_id"].as_i64(), out["active_subagent"]["name"].as_str(), out["active_subagent"]["status"].as_str(), out["timing_paused"].as_bool()), (Some(s1), Some("Logs Specialist"), Some("working"), Some(false)));
    assert!(out["active_ms"].as_i64().unwrap_or(0) > 174_856, "subagent-backed waiting_on task must include active subagent time");
    assert!(out["active_subagent"]["active_ms"].as_i64().unwrap_or(0) > 0);
    assert!(steps.iter().any(|s| s["text"].as_str().unwrap_or("").contains("cargo test --test subagent_parity") && s["subagent_name"] == "Logs Specialist" && s["source"] == "subagent"));
    assert!(steps.iter().any(|s| s["text"].as_str().unwrap_or("").contains("npm run lint") && s["subagent_name"] == "Prior Specialist" && s["source"] == "subagent"));
    assert!(steps.iter().all(|s| s["who"] != "orchestrator" && !s["text"].as_str().unwrap_or("").contains("1-hour-old Lead")));
    let st_ck2 = get(&h, &tok, "/api/state")["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(ck2)).unwrap().clone();
    assert_eq!(st_ck2["timing_paused"].as_bool(), Some(false), "/api/state must not mark subagent-backed waiting_on task as timing_paused");
    assert!(st_ck2["active_ms"].as_i64().unwrap_or(0) > 174_856, "/api/state active_ms must include live subagent time");

    h.pause_task(s1).unwrap(); assert_eq!(st(&h, ck1).as_str(), "open");
    h.resume_task(s1).unwrap(); assert_eq!(st(&h, ck1).as_str(), "working");
    h.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", &[json!(ck3), json!(format!("[{ck3}]")), json!(ck1)]);
    h.pause_task(s1).unwrap(); assert_eq!(st(&h, ck1).as_str(), "waiting_on");
    let (ok2, t2, _) = h.run_tool("spawn_subagent", &json!({"title":"Err","prompt":"Check","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck3]}), aid, root);
    assert!(ok2, "{t2}");
    h.end_task(serde_json::from_str::<Value>(&t2).unwrap()["task_id"].as_i64().unwrap(), &json!({"done":false,"is_error":true,"why":"Err","need":"Fix"})).unwrap();
    assert_eq!(st(&h, ck3).as_str(), "open");
    h.db.run("update tasks set status='idle' where id=?", &[json!(ck3)]); let _ = h.message_task(ck3, 0, "Nudge", "handoff"); assert_ne!(st(&h, ck3).as_str(), "working");

    let solo = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:s120','working',?,?)", &[json!(ts), json!(ts)]);
    let head = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'','Head','q','[\"vm\"]','normal','working',?,'external',?,?)", &[json!(solo), json!(ts), json!(ts)]);
    h.db.run("update agents set task_id=? where id=?", &[json!(head), json!(solo)]);
    let stale = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,started_at,phase_changed_at,updated) values(0,'','Stale','q','[\"vm\"]','normal','working',?,'checklist',?,?,?,?)", &[json!(solo), json!(ts - 300_000), json!(ts - 300_000), json!(ts - 300_000), json!(ts - 200_000)]);
    h.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'subagent',?)", &[json!(ts - 150_000), json!(solo), json!(stale), json!(json!({"id":"sub-150s","status":"working","name":"Old"}).to_string())]);
    h.tick();
    assert_eq!((st(&h, stale).as_str(), get(&h, &tok, &format!("/api/tasks/{stale}"))["subagents"][0]["status"].as_str()), ("open", Some("done")));
}

#[test]
fn multi_target_and_duplicate_subagent_bindings_collapse_to_strict_1_to_1_parity() {
    let (h, tok, _t) = setup("multi-1to1");
    let ts = db::now();
    let rid = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Audit 6 tasks','{}','direct','')", &[json!(ts)]);
    let aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','Lead','working',?,?)", &[json!(ts), json!(ts)]);
    let root = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'parity-6','Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    h.db.run("update agents set task_id=? where id=?", &[json!(root), json!(aid)]);
    h.db.run("insert into projects(slug,title,lead_agent_id,updated) values('parity-6','Parity 6',?,?)", &[json!(aid), json!(ts)]);
    let cks: Vec<i64> = (1..=6).map(|i| h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'parity-6',?,?,'[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(format!("Task {i}")), json!(format!("Task {i}")), json!(aid), json!(ts), json!(ts)])).collect();
    let sub1_id = h.start_direct_session(&json!({"title":"Flatten Campus Grouping & Audit Siblings","prompt":"Work","provider":"codex","model":"gpt-6.1-sol","effort":"low","parent_task":root,"target_tasks":[cks[0],cks[1],cks[2],cks[3],cks[4]]})).unwrap()["id"].as_i64().unwrap();
    assert_eq!(h.assigned_target_tasks(sub1_id), vec![cks[0]]);
    let sub1_rid = h.db.get("select request_id from tasks where id=?", &[json!(sub1_id)]).unwrap()["request_id"].as_i64().unwrap();
    let s1_aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','subagent','Sub1','working',?,?)", &[json!(sub1_id), json!(ts), json!(ts)]);
    h.db.run("update tasks set agent_id=?, status='working' where id=?", &[json!(s1_aid), json!(sub1_id)]);
    h.db.run("update requests set context=? where id=?", &[json!(json!({"parent_task_id":root,"target_tasks":[cks[0],cks[1],cks[2],cks[3],cks[4]]}).to_string()), json!(sub1_rid)]);
    let sub2_id = h.start_direct_session(&json!({"title":"Second Subagent","prompt":"Work 2","provider":"codex","model":"gpt-6.1-sol","effort":"low","parent_task":root,"target_tasks":[cks[5]]})).unwrap()["id"].as_i64().unwrap();
    let s2_aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'codex','subagent','Sub2','working',?,?)", &[json!(sub2_id), json!(ts), json!(ts)]);
    h.db.run("update tasks set agent_id=?, status='working' where id=?", &[json!(s2_aid), json!(sub2_id)]);
    h.db.run("update tasks set status='working', updated=? where id in (?,?,?,?,?,?)", &[json!(ts), json!(cks[0]), json!(cks[1]), json!(cks[2]), json!(cks[3]), json!(cks[4]), json!(cks[5])]);
    h.bump();
    let vis_working: Vec<i64> = get(&h, &tok, "/api/state")["tasks"].as_array().unwrap().iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && t["mode"] == "checklist" && t["status"] == "working").filter_map(|t| t["id"].as_i64()).collect();
    assert_eq!(vis_working.len(), 2, "expected 2 working tasks for 2 subagents, got {vis_working:?}");
    for sub in get(&h, &tok, &format!("/api/tasks/{root}"))["subagents"].as_array().unwrap() { assert!(sub["target_task_ids"].as_array().unwrap().len() <= 1); }
    let tl_bound: usize = get(&h, &tok, "/api/projects/parity-6/timeline")["prompts"].as_array().unwrap().iter().flat_map(|p| p["tasks"].as_array().into_iter().flatten()).filter(|t| !t["active_subagent_id"].as_str().unwrap_or("").is_empty()).count();
    assert!(tl_bound <= 2, "timeline bound {tl_bound} tasks to 2 subagents");
    h.tick();
    assert_eq!(cks.iter().copied().filter(|&id| st(&h, id) == "working").count(), 2);
    assert_eq!(h.refresh_vitals()["subagent_parity"]["drift_agents"].as_i64(), Some(0));
}
