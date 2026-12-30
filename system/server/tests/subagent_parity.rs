//! End-to-end invariant tests for 1:1 subagent == In progress parity, Vitals auto-repair, and live subagent outcome logs.
use hive_server::{api, db::{self, Db}, hive::{catchup_view, Engine, Hive}, http::Req};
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
    let st0_err = catchup_view::start_tasks_batch(&h, &json!({"task": ck1})).unwrap_err();
    assert!(st0_err.contains("active concurrency cap is 0") && st0_err.contains("spawn_subagent") && st(&h, ck1) == "open", "got: {st0_err}");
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
    assert_eq!(out["active_subagent"]["started_at"].as_i64(), Some(ts - 90_000));
    assert!(out["started_at"].as_i64().unwrap_or(0) > 0 && out["started_at"].as_i64().unwrap_or(i64::MAX) <= ts - 90_000, "outcome started_at must reflect earliest backing subagent start");
    let root_subs = get(&h, &tok, &format!("/api/tasks/{root}"))["subagents"].as_array().unwrap().clone();
    let s1_sub = root_subs.iter().find(|s| s["task_id"].as_i64() == Some(s1)).unwrap();
    assert_eq!(s1_sub["started_at"].as_i64(), Some(ts - 90_000), "/api/tasks subagents must expose started_at");
    assert!(steps.iter().any(|s| s["text"].as_str().unwrap_or("").contains("cargo test --test subagent_parity") && s["subagent_name"] == "Logs Specialist" && s["source"] == "subagent"));
    assert!(steps.iter().any(|s| s["text"].as_str().unwrap_or("").contains("npm run lint") && s["subagent_name"] == "Prior Specialist" && s["source"] == "subagent"));
    assert!(steps.iter().all(|s| s["who"] != "orchestrator" && !s["text"].as_str().unwrap_or("").contains("1-hour-old Lead")));
    let st_ck2 = get(&h, &tok, "/api/state")["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(ck2)).unwrap().clone();
    assert_eq!(st_ck2["timing_paused"].as_bool(), Some(false), "/api/state must not mark subagent-backed waiting_on task as timing_paused");
    assert!(st_ck2["active_ms"].as_i64().unwrap_or(0) > 174_856, "/api/state active_ms must include live subagent time");
    assert!(st_ck2["started_at"].as_i64().unwrap_or(0) > 0 && st_ck2["started_at"].as_i64().unwrap_or(i64::MAX) <= ts - 90_000, "/api/state started_at must reflect earliest backing subagent start");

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
    let sub1_id = h.start_direct_session(&json!({"title":"Flatten Group Nesting & Audit Siblings","prompt":"Work","provider":"codex","model":"gpt-6.1-sol","effort":"low","parent_task":root,"target_tasks":[cks[0],cks[1],cks[2],cks[3],cks[4]]})).unwrap()["id"].as_i64().unwrap();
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

fn mk_wait_sub(h: &Hive, (proj, title): (&str, &str), ctx: Value, aid: Value, dep: i64, (out, prog): (&str, &str)) -> i64 {
    let ts = db::now();
    let r = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','',?,?,'direct','')", &[json!(ts), json!(title), json!(ctx.to_string())]);
    h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,outcome,progress,at,updated) values(?,?,?,?,'[\"vm\"]','normal','waiting_on',?,'direct',?,?,?,?,?)", &[json!(r), json!(proj), json!(title), json!(title), aid, json!(dep), json!(out), json!(prog), json!(ts), json!(ts)])
}

#[test]
fn finished_subagent_never_demotes_to_waiting_on_releases_write_lock_and_wakes_peer() {
    let (h, _, _t) = setup("no-demote");
    let (aid, root, ck1, ck2, stale_dep) = seed(&h, "demo-pool");
    let ts = db::now();
    let (ok1, raw1, _) = h.run_tool("spawn_subagent", &json!({"title":"Deploy Worker 1","prompt":"Ship staging","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck1],"writes":["deploy:demo-staging"]}), aid, root);
    let sub1 = serde_json::from_str::<Value>(&raw1).unwrap()["task_id"].as_i64().unwrap();
    let sub1_aid = h.db.get("select agent_id from tasks where id=?", &[json!(sub1)]).unwrap()["agent_id"].as_i64().unwrap();
    let (ok2, raw2, _) = h.run_tool("spawn_subagent", &json!({"title":"Deploy Worker 2","prompt":"Followup deploy","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck2],"writes":["deploy:demo-staging"],"depends_on":[sub1]}), aid, root);
    let sub2 = serde_json::from_str::<Value>(&raw2).unwrap()["task_id"].as_i64().unwrap();
    assert!(ok1 && ok2 && st(&h, sub2) == "waiting_on" && h.db.get("select 1 from objects where kind='hive_config' and scope=?", &[json!(format!("task_footprint:{sub1}"))]).is_some());

    h.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", &[json!(stale_dep), json!(format!("[{stale_dep}]")), json!(sub1)]);
    assert!(h.run_tool("end_tasks", &json!({"task":ck1,"done":true,"outcome":"Verified staging deployment with zero errors."}), sub1_aid, sub1).0);
    h.end_task(sub1, &json!({"done":true,"outcome":"Staging deployed and target task closed."})).unwrap();
    let s1 = h.db.get("select status, coalesce(completed_at,0) as ca, coalesce(depends_on,0) as dep, coalesce(progress,'') as p from tasks where id=?", &[json!(sub1)]).unwrap();
    let s2 = h.db.get("select status, coalesce(agent_id,0) as aid from tasks where id=?", &[json!(sub2)]).unwrap();
    assert_eq!((s1["status"].as_str(), s1["dep"].as_i64(), st(&h, ck1).as_str(), s2["status"].as_str(), st(&h, ck2).as_str()), (Some("done"), Some(0), "done", Some("working"), "working"));
    assert!(s1["ca"].as_i64().unwrap_or(0) > 0 && s2["aid"].as_i64().unwrap_or(0) > 0 && !s1["p"].as_str().unwrap_or("").to_ascii_lowercase().contains("waiting on prerequisites"));
    assert!(h.db.get("select 1 from objects where kind='hive_config' and scope=?", &[json!(format!("task_footprint:{sub1}"))]).is_none());

    // Pre-existing legacy demoted subagent self-heals on tick(), releases lock, and wakes waiting peer.
    let leg_aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Legacy Sub','idle',?,?)", &[json!(ts), json!(ts)]);
    let leg_sub = mk_wait_sub(&h, ("demo-pool", "Legacy Sub"), json!({"parent_task_id":root}), json!(leg_aid), stale_dep, ("Shipped release", "Deliverable saved — waiting on prerequisites"));
    h.db.run("update agents set task_id=? where id=?", &[json!(leg_sub), json!(leg_aid)]);
    h.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_config',?,'open','fp',?,?,?)", &[json!(format!("task_footprint:{leg_sub}")), json!(json!({"task_id":leg_sub,"writes":["deploy:demo-legacy"]}).to_string()), json!(ts), json!(ts)]);
    let peer_sub = mk_wait_sub(&h, ("demo-pool", "Peer Sub"), json!({"parent_task_id":root}), Value::Null, leg_sub, ("", "Waiting on Legacy Sub"));
    h.tick();
    assert_eq!((st(&h, leg_sub).as_str(), st(&h, peer_sub).as_str()), ("done", "working"));
    assert!(h.db.get("select 1 from objects where kind='hive_config' and scope=?", &[json!(format!("task_footprint:{leg_sub}"))]).is_none());
}

#[test]
fn prereq_completion_auto_promotes_prespawned_waiting_subagents_without_manual_resume() {
    let (h, _, _t) = setup("auto-promote");
    let (aid, root, prereq, ck_a, ck_b) = seed(&h, "demo-wave");
    let (ts, rid) = (db::now(), h.db.get("select request_id from tasks where id=?", &[json!(root)]).unwrap()["request_id"].as_i64().unwrap());
    let ck_c = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,progress,at,updated) values(?,'demo-wave','Task C','c','[\"vm\"]','normal','waiting_on',?,'checklist',?,'Waiting on prereq',?,?)", &[json!(rid), json!(aid), json!(prereq), json!(ts), json!(ts)]);
    h.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=?, progress='Waiting on prereq' where id in (?,?)", &[json!(prereq), json!(format!("[{prereq}]")), json!(ck_a), json!(ck_b)]);
    for &ck in &[ck_a, ck_b] { h.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_config',?,'open','fp',?,?,?)", &[json!(format!("task_footprint:{ck}")), json!(json!({"task_id":ck,"writes":["deploy:demo-wave-staging"]}).to_string()), json!(ts), json!(ts)]); }

    let (oka, rawa, _) = h.run_tool("spawn_subagent", &json!({"title":"Wave Worker A","prompt":"Ship A","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck_a],"depends_on":[prereq],"writes":["deploy:demo-wave-staging"]}), aid, root);
    let sub_a = serde_json::from_str::<Value>(&rawa).unwrap()["task_id"].as_i64().unwrap();
    assert!(oka && !h.db.get("select coalesce(depends_on_json,'') as dj from tasks where id=?", &[json!(sub_a)]).unwrap()["dj"].as_str().unwrap_or("").contains(&ck_b.to_string()));
    let sub_b = mk_wait_sub(&h, ("demo-wave", "Wave Worker B"), json!({"parent_task_id":root,"target_tasks":[ck_b],"backing_task_id":ck_b}), json!(0), 0, ("", "Waiting on prereq"));
    let sub_c = mk_wait_sub(&h, ("demo-wave", "Wave Worker C"), json!({"parent_task_id":root,"target_tasks":[ck_c],"backing_task_id":ck_c}), Value::Null, ck_c, ("", "Waiting on Task C"));
    h.tick();
    assert_eq!((st(&h, sub_a).as_str(), st(&h, sub_b).as_str(), st(&h, sub_c).as_str()), ("waiting_on", "waiting_on", "waiting_on"));
    assert!(h.run_tool("end_tasks", &json!({"task":prereq,"done":true,"outcome":"Base prerequisite complete and verified."}), aid, root).0);
    for (sid, ck) in [(sub_a, ck_a), (sub_b, ck_b), (sub_c, ck_c)] {
        let r = h.db.get("select status, coalesce(agent_id,0) as aid, coalesce(progress,'') as p from tasks where id=?", &[json!(sid)]).unwrap();
        assert_eq!((r["status"].as_str(), r["aid"].as_i64().unwrap_or(0) > 0, st(&h, ck).as_str()), (Some("working"), true, "working"), "{r}");
        assert!(!r["p"].as_str().unwrap_or("").to_ascii_lowercase().starts_with("waiting"), "{r}");
    }
}

#[test]
fn cycle_guard_and_running_subagent_dep_guard_prevent_deadlocks() {
    let (h, _, _t) = setup("cycle-guard");
    let (aid, root, a, b, c) = seed(&h, "demo-dag");
    assert!(h.update_task_depends_on(b, &json!([a])).is_ok() && h.update_task_depends_on(c, &json!([b])).is_ok());
    assert!(h.update_task_depends_on(a, &json!([b])).is_err() && h.update_task_depends_on(a, &json!([c])).is_err() && h.update_task_depends_on(a, &json!([a])).is_err());
    let (ok, raw, _) = h.run_tool("spawn_subagent", &json!({"title":"Active Worker","prompt":"Execute task A","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[a]}), aid, root);
    let sub = serde_json::from_str::<Value>(&raw).unwrap()["task_id"].as_i64().unwrap();
    let sub_aid = h.db.get("select agent_id from tasks where id=?", &[json!(sub)]).unwrap()["agent_id"].as_i64().unwrap();
    assert!(ok && h.update_task_depends_on(sub, &json!([b])).is_err() && h.update_task_depends_on(sub, &json!([a])).is_err() && h.run_tool("end_tasks", &json!({"task":a,"done":true,"outcome":"Verified task A deliverable."}), sub_aid, sub).0);
    h.end_task(sub, &json!({"done":true,"outcome":"Completed cleanly."})).unwrap();
    assert!(st(&h, sub) == "done" && h.update_task_depends_on(sub, &json!([b])).is_err());
    let (ts, rid) = (db::now(), h.db.get("select request_id from tasks where id=?", &[json!(root)]).unwrap()["request_id"].as_i64().unwrap());
    let x = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-dag','Cycle X','x','[\"vm\"]','normal','waiting_on',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    let y = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'demo-dag','Cycle Y','y','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", &[json!(rid), json!(aid), json!(x), json!(format!("[{x}]")), json!(ts), json!(ts)]);
    h.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", &[json!(y), json!(format!("[{y}]")), json!(x)]);
    h.tick(); assert_eq!(st(&h, y), "open");
    // Indirect cycle through a subagent's target checklist task: sub -> downstream -> target <-[backing]- sub.
    let target = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-dag','Target Feature','t','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    let downstream = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,at,updated) values(?,'demo-dag','Downstream Cleanup','d','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?,?)", &[json!(rid), json!(aid), json!(target), json!(format!("[{target}]")), json!(ts), json!(ts)]);
    // @synthesis: seed empty outcome so deadlocked subagent promotes cleanly instead of closing as done.
    let dead_sub = mk_wait_sub(&h, ("demo-dag", "Deadlocked Subagent"), json!({"parent_task_id":root,"target_tasks":[target],"backing_task_id":target}), json!(0), downstream, ("", "Waiting on Downstream Cleanup"));
    h.db.run("update tasks set status='working', depends_on_json=? where id=?", &[json!(format!("[{downstream}]")), json!(dead_sub)]);
    h.tick();
    let dr = h.db.get("select status, coalesce(depends_on,0) as d, coalesce(progress,'') as p, coalesce(agent_id,0) as aid from tasks where id=?", &[json!(dead_sub)]).unwrap();
    assert_eq!((dr["status"].as_str(), dr["d"].as_i64(), dr["aid"].as_i64().unwrap_or(0) > 0), (Some("working"), Some(0), true), "{dr}");
    assert!(!dr["p"].as_str().unwrap_or("").to_ascii_lowercase().starts_with("waiting"), "{dr}");
}

#[test]
fn legacy_working_subagent_with_open_checklist_self_heals_across_state_timeline_vitals_and_tick() {
    let (h, tok, _t) = setup("legacy-heal");
    let ts = db::now();
    let rid = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Edit and master launch demo video',?,'direct','')", &[json!(ts - 60_000), json!(json!({"project":"demo-launch"}).to_string())]);
    let aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','DemoLead','idle',?,?)", &[json!(ts - 60_000), json!(ts)]);
    let root = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-launch','DemoLead','Edit and master launch demo video','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(rid), json!(aid), json!(ts - 60_000), json!(ts)]);
    h.db.run("update agents set task_id=? where id=?", &[json!(root), json!(aid)]);
    h.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-launch','Demo Launch','active',?,?,?)", &[json!(aid), json!(root), json!(ts)]);
    let ck = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-launch','Edit and master launch demo video','Edit and master launch demo video','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts - 50_000), json!(ts - 50_000)]);
    let mk_sub = |title: &str, st: &str, ast: &str, dep: &str| {
        let r = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','',?,?,'direct','')", &[json!(ts - 40_000), json!(title), json!(json!({"parent_task_id":root,"project":"demo-launch"}).to_string())]);
        let sa = if ast.is_empty() { 0 } else { h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,?,?,?)", &[json!(title), json!(ast), json!(ts - 40_000), json!(ts)]) };
        let tid = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on_json,at,updated) values(?,'demo-launch',?,?,'[\"vm\"]','normal',?,?,'direct',?,?,?)", &[json!(r), json!(title), json!(title), json!(st), json!(sa), json!(dep), json!(ts - 40_000), json!(ts)]);
        if sa > 0 { h.db.run("update agents set task_id=? where id=?", &[json!(tid), json!(sa)]); }
        tid
    };
    let s_work = mk_sub("Ingest transcribe & build demo EDL", "working", "working", "");
    let s_done = mk_sub("Build demo visual asset kit", "done", "done", "");
    let s_wait = mk_sub("Assemble master & export demo", "waiting_on", "", &format!("[{s_work},{s_done}]"));
    // Stale working log row for already-completed subagent must be overridden by authoritative DB status.
    h.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'subagent',?)", &[json!(ts - 10_000), json!(aid), json!(root), json!(rid), json!(json!({"id":format!("task:{s_done}"),"task_id":s_done,"name":"Build demo visual asset kit","status":"working"}).to_string())]);
    h.bump();

    // 1. Read-time projection immediately fixes `/api/state` and `/api/projects/<slug>/timeline` before any tick().
    let st_api = get(&h, &tok, "/api/state");
    let ck_st = st_api["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(ck)).unwrap();
    assert_eq!(ck_st["status"].as_str(), Some("working"), "state must project open checklist as working when subagent runs: {ck_st}");
    let subs_api = get(&h, &tok, &format!("/api/tasks/{root}"))["subagents"].as_array().unwrap().clone();
    let sub_st = |id: i64| subs_api.iter().find(|s| s["task_id"].as_i64() == Some(id)).and_then(|s| s["status"].as_str());
    assert_eq!((sub_st(s_work), sub_st(s_done), sub_st(s_wait)), (Some("working"), Some("done"), Some("waiting_on")));

    let tl = get(&h, &tok, "/api/projects/demo-launch/timeline");
    let pr = tl["prompts"].as_array().unwrap().iter().find(|p| p["tasks"].as_array().is_some_and(|a| a.iter().any(|t| t["id"].as_i64() == Some(ck)))).expect("timeline prompt with checklist");
    let tl_ck = pr["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(ck)).unwrap();
    assert_eq!((tl_ck["status"].as_str(), tl_ck["active_subagent_id"].as_str(), pr["trace_summary"]["active_subagents"].as_u64()), (Some("working"), Some(s_work.to_string().as_str()), Some(1)), "timeline={pr}");

    // 2. Vitals detects missing In-progress drift and closed-loop remediation persists DB heal + binding.
    let vit = h.refresh_vitals();
    assert_eq!((vit["subagent_parity"]["drift_agents"].as_i64(), vit["subagent_parity"]["missing_working"].as_i64()), (Some(1), Some(1)));
    assert!(vit["alerts"].as_array().unwrap().iter().any(|a| a["id"] == "subagent_parity_drift" && a["summary"].as_str().unwrap_or("").contains("missing")), "alerts={}", vit["alerts"]);
    h.maybe_run_closed_loop_remediation();
    let ck_row = h.db.get("select status, coalesce(started_at,0) as sa from tasks where id=?", &[json!(ck)]).unwrap();
    assert_eq!((ck_row["status"].as_str(), ck_row["sa"].as_i64().unwrap_or(0) > 0, h.assigned_target_tasks(s_work)), (Some("working"), true, vec![ck]));
    assert_eq!((h.refresh_vitals()["subagent_parity"]["drift_agents"].as_i64(), h.refresh_vitals()["subagent_parity"]["missing_working"].as_i64()), (Some(0), Some(0)));

    // 3. Intermediate legacy subagent completes cleanly without deadlock, wakes downstream waiting subagent, and keeps checklist working.
    h.end_task(s_work, &json!({"done":true,"outcome":"EDL built and verified with timecodes."})).unwrap();
    assert_eq!((st(&h, s_work).as_str(), st(&h, s_wait).as_str(), st(&h, ck).as_str()), ("done", "working", "working"));
}

#[test]
fn spawn_subagent_autobinds_single_fails_fast_on_multiple_and_keeps_shared_pipeline_in_progress() {
    let (h, tok, _t) = setup("autobind-pipe");
    let (aid, root, ck1, ck2, ck3) = seed(&h, "demo-pipe");
    let ts = db::now();
    h.db.run("update tasks set status='done', outcome='Closed', completed_at=? where id=?", &[json!(ts), json!(ck3)]);
    // 1. Omitting target_tasks with 2+ unbound open checklist tasks fails fast listing their IDs.
    let (ok_amb, err_amb, _) = h.run_tool("spawn_subagent", &json!({"title":"Stage 1","prompt":"Do work","provider":"codex","model":"gpt-6.1-sol","effort":"low"}), aid, root);
    assert!(!ok_amb && err_amb.contains(&format!("#{ck1}")) && err_amb.contains(&format!("#{ck2}")) && err_amb.contains("target_tasks"), "got: {err_amb}");

    // 2. Closing ck2 leaves 1 unambiguous open checklist task (ck1): omitting target_tasks auto-binds & promotes to working.
    h.db.run("update tasks set status='done', outcome='Closed', completed_at=? where id=?", &[json!(ts), json!(ck2)]);
    let (ok1, raw1, _) = h.run_tool("spawn_subagent", &json!({"title":"Pipeline Stage A","prompt":"Ingest media","provider":"codex","model":"gpt-6.1-sol","effort":"low"}), aid, root);
    assert!(ok1, "{raw1}");
    let p1 = serde_json::from_str::<Value>(&raw1).unwrap()["task_id"].as_i64().unwrap();
    assert_eq!((h.assigned_target_tasks(p1), st(&h, ck1).as_str()), (vec![ck1], "working"));
    assert!(h.db.get("select coalesce(started_at,0) as sa from tasks where id=?", &[json!(ck1)]).unwrap()["sa"].as_i64().unwrap_or(0) > 0);

    // 3. Parallel + downstream pipeline subagents serving that sole checklist task share ck1 seamlessly.
    let (ok2, raw2, _) = h.run_tool("spawn_subagent", &json!({"title":"Pipeline Stage B","prompt":"Build assets","provider":"codex","model":"gpt-6.1-sol","effort":"low"}), aid, root);
    assert!(ok2, "{raw2}");
    let p2 = serde_json::from_str::<Value>(&raw2).unwrap()["task_id"].as_i64().unwrap();
    let (ok3, raw3, _) = h.run_tool("spawn_subagent", &json!({"title":"Pipeline Stage C","prompt":"Assemble final","provider":"codex","model":"gpt-6.1-sol","effort":"low","depends_on":[p1,p2]}), aid, root);
    assert!(ok3, "{raw3}");
    let p3 = serde_json::from_str::<Value>(&raw3).unwrap()["task_id"].as_i64().unwrap();
    assert_eq!((h.assigned_target_tasks(p2), h.assigned_target_tasks(p3), st(&h, p3).as_str()), (vec![ck1], vec![ck1], "waiting_on"));

    // Yielded Lead (a.status='idle') still shows ck1 as working in Prompt Timeline.
    h.db.run("update agents set status='idle' where id=?", &[json!(aid)]); h.bump();
    let tl = get(&h, &tok, "/api/projects/demo-pipe/timeline");
    let tl_st = tl["prompts"].as_array().unwrap().iter().flat_map(|p| p["tasks"].as_array().into_iter().flatten()).find(|t| t["id"].as_i64() == Some(ck1)).unwrap()["status"].as_str().unwrap().to_string();
    assert_eq!(tl_st, "working");

    // Stage A finishes -> excused from closing ck1; ck1 stays working because Stage B runs.
    h.end_task(p1, &json!({"done":true,"outcome":"Stage A output saved."})).unwrap();
    assert_eq!((st(&h, p1).as_str(), st(&h, ck1).as_str()), ("done", "working"));
    // Pausing Stage B leaves 0 active subagents -> ck1 demotes cleanly to open; resuming promotes back to working.
    h.pause_task(p2).unwrap(); assert_eq!(st(&h, ck1).as_str(), "open");
    h.resume_task(p2).unwrap(); assert_eq!(st(&h, ck1).as_str(), "working");
    // Stage B finishes -> wakes Stage C, keeps ck1 working.
    h.end_task(p2, &json!({"done":true,"outcome":"Stage B assets saved."})).unwrap();
    assert_eq!((st(&h, p3).as_str(), st(&h, ck1).as_str()), ("working", "working"));
    // Final Stage C cannot close without closing ck1 first.
    assert!(h.end_task(p3, &json!({"done":true,"outcome":"All done."})).is_err());
    let p3_aid = h.db.get("select agent_id from tasks where id=?", &[json!(p3)]).unwrap()["agent_id"].as_i64().unwrap();
    assert!(h.run_tool("end_tasks", &json!({"task":ck1,"done":true,"outcome":"Final deliverable assembled and verified."}), p3_aid, p3).0);
    h.end_task(p3, &json!({"done":true,"outcome":"Final stage complete."})).unwrap();
    assert_eq!((st(&h, ck1).as_str(), st(&h, p3).as_str()), ("done", "done"));
}

#[test]
fn dropped_prerequisite_never_enters_needs_replaces_rewires_and_sibling_guards_hold() {
    let (h, tok, _t) = setup("no-false-waiting");
    let (aid, root, _ck_unused, p_live, ck_solo) = seed(&h, "demo-wait");
    let ts = db::now();
    let rid = h.db.get("select request_id from tasks where id=?", &[json!(root)]).unwrap()["request_id"].as_i64().unwrap();
    h.db.run("update agents set status='idle' where id=?", &[json!(aid)]);
    h.db.run("update tasks set status='idle' where id=?", &[json!(root)]);
    h.db.run("update tasks set status='working' where id=?", &[json!(p_live)]);
    let p_drop_req = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Dropped prereq',?,'direct','')", &[json!(ts), json!(json!({"parent_task_id": root, "project": "demo-wait"}).to_string())]);
    let p_drop_aid = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Dropped Sub','working',?,?)", &[json!(ts), json!(ts)]);
    let p_drop = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-wait','Fix planner border','Fix parity','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(p_drop_req), json!(p_drop_aid), json!(ts), json!(ts)]);
    h.db.run("update agents set task_id=? where id=?", &[json!(p_drop), json!(p_drop_aid)]);
    h.db.run("update tasks set status='waiting_on', depends_on=?, depends_on_json=?, progress='Waiting on p_drop' where id=?", &[json!(p_drop), json!(format!("[{p_drop}]")), json!(ck_solo)]);
    let ck_mixed = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,progress,at,updated) values(?,'demo-wait','Mixed dep task','Fix parity','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,'Waiting',?,?)", &[json!(rid), json!(aid), json!(p_drop), json!(format!("[{p_drop},{p_live}]")), json!(ts), json!(ts)]);
    let sub_req = h.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Sub wait',?,'direct','')", &[json!(ts), json!(json!({"parent_task_id": root, "project": "demo-wait"}).to_string())]);
    let sub_dep = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,mode,depends_on,depends_on_json,progress,at,updated) values(?,'demo-wait','Direct sub dep','q','[\"vm\"]','normal','waiting_on','direct',?,?,'Waiting',?,?)", &[json!(sub_req), json!(p_drop), json!(format!("[{p_drop}]")), json!(ts), json!(ts)]);

    // 1. drop_task immediately strips dropped prereq and moves dependents to open/queued/waiting_on (NEVER needs/"Waiting on you") and notifies Lead.
    h.drop_task(p_drop);
    let r_solo = h.db.get("select status, needs_kind, depends_on, progress from tasks where id=?", &[json!(ck_solo)]).unwrap();
    let r_mixed = h.db.get("select status, needs_kind, depends_on, depends_on_json from tasks where id=?", &[json!(ck_mixed)]).unwrap();
    let r_sub = h.db.get("select status, needs_kind, depends_on from tasks where id=?", &[json!(sub_dep)]).unwrap();
    assert_eq!((r_solo["status"].as_str(), r_solo["needs_kind"].as_str(), r_solo["depends_on"].as_i64()), (Some("open"), Some(""), Some(0)));
    assert!(r_solo["progress"].as_str().unwrap_or("").contains("Unblocked after dropped prerequisite"));
    assert_eq!((r_mixed["status"].as_str(), r_mixed["needs_kind"].as_str(), r_mixed["depends_on"].as_i64(), r_mixed["depends_on_json"].as_str()), (Some("waiting_on"), Some(""), Some(p_live), Some(format!("[{p_live}]").as_str())));
    assert!(matches!(r_sub["status"].as_str(), Some("queued" | "working")) && r_sub["needs_kind"].as_str() == Some("") && r_sub["depends_on"].as_i64() == Some(0));
    assert!(h.db.get("select 1 from log where task_id=? and who='scheduler'", &[json!(root)]).is_some());
    assert_eq!(h.db.all("select id from log where task_id=? and who='handoff'", &[json!(root)]).len(), 0);
    let st0 = get(&h, &tok, "/api/state");
    assert_eq!((st0["home_waiting_count"].as_i64(), st0["waiting_counts"]["demo-wait"].as_i64()), (Some(0), Some(0)));

    // 2. add_tasks(replaces=...) immediately rewires dependent tasks to the replacement task ID cleanly without ever hitting status='needs'.
    let v1 = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-wait','Stream logs v1','logs','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    let after_v1 = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,depends_on_json,progress,at,updated) values(?,'demo-wait','Verify logs','tests','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,'Waiting on v1',?,?)", &[json!(rid), json!(aid), json!(v1), json!(format!("[{v1}]")), json!(ts), json!(ts)]);
    let (ok_rep, raw_rep, _) = h.run_tool("add_tasks", &json!({"title":"Stream logs v2","quote":"logs","replaces":v1,"estimated_mins":5}), aid, root);
    assert!(ok_rep, "{raw_rep}");
    let v2 = serde_json::from_str::<Value>(&raw_rep).unwrap()["tasks"][0]["id"].as_i64().unwrap();
    let av1 = h.db.get("select status, depends_on, depends_on_json, progress from tasks where id=?", &[json!(after_v1)]).unwrap();
    assert_eq!((st(&h, v1).as_str(), av1["status"].as_str(), av1["depends_on"].as_i64(), av1["depends_on_json"].as_str()), ("dropped", Some("waiting_on"), Some(v2), Some(format!("[{v2}]").as_str())));
    assert!(av1["progress"].as_str().unwrap_or("").contains("Stream logs v2"));
    h.tick();
    assert_eq!((st(&h, after_v1).as_str(), h.db.get("select depends_on from tasks where id=?", &[json!(after_v1)]).unwrap()["depends_on"].as_i64()), ("waiting_on", Some(v2)));

    // 3. Pre-existing poisoned "Prerequisite was dropped without completing" row never counts as Waiting on you and self-heals on tick().
    let poisoned = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,depends_on,at,updated) values(?,'demo-wait','Poisoned downstream','Add tests','[\"vm\"]','normal','needs',?,'checklist',0,'owner','Prerequisite (Fix parity) was dropped without completing.','Prerequisite was dropped without completing — confirm whether to drop or run anyway',?,?,?)", &[json!(rid), json!(aid), json!(p_drop), json!(ts), json!(ts)]);
    h.bump();
    let st_pre = get(&h, &tok, "/api/state");
    let p_pre = st_pre["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(poisoned)).unwrap();
    assert_eq!((p_pre["human_required"].as_bool(), st_pre["waiting_counts"]["demo-wait"].as_i64()), (Some(false), Some(0)));
    h.tick();
    let p_post = h.db.get("select status, needs_kind, coalesce(why,'') as why, coalesce(need,'') as need, depends_on from tasks where id=?", &[json!(poisoned)]).unwrap();
    assert_eq!((p_post["status"].as_str(), p_post["needs_kind"].as_str(), p_post["why"].as_str(), p_post["need"].as_str(), p_post["depends_on"].as_i64()), (Some("open"), Some(""), Some(""), Some(""), Some(0)));

    // 4. Sibling false Waiting-on-you guards: blocked w/o options, empty why/need, worker launch crash, and genuine owner ask / pending approval.
    let ck_blk = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-wait','External API cooldown','Add tests','[\"vm\"]','normal','working',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    assert!(h.run_tool("end_tasks", &json!({"task":ck_blk,"status":"blocked","why":"Rate limited upstream","need":"Retry once window clears"}), aid, root).0);
    let ck_own = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-wait','Choose rollout window','Add tests','[\"vm\"]','normal','working',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    assert!(h.run_tool("end_tasks", &json!({"task":ck_own,"status":"waiting_for_owner","why":"Need timing pick","need":"Pick window","options":[{"label":"Now","recommended":true}]}), aid, root).0);
    let ck_empty = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(?,'demo-wait','Blank stale pause','Add tests','[\"vm\"]','normal','needs',?,'checklist',0,'owner','','',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    let ck_crash = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(?,'demo-wait','Worker spawn fail','Add tests','[\"vm\"]','normal','needs',?,'checklist',0,'','Hive couldn''t run worker: binary missing','Send a message to retry.',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    h.tick(); h.bump();
    let st_sib = get(&h, &tok, "/api/state");
    let task_of = |id: i64| st_sib["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(id)).unwrap();
    assert_eq!((task_of(ck_blk)["needs_kind"].as_str(), task_of(ck_blk)["human_required"].as_bool()), (Some("harness"), Some(false)));
    assert_eq!((task_of(ck_empty)["needs_kind"].as_str(), task_of(ck_empty)["human_required"].as_bool()), (Some("harness"), Some(false)));
    assert_eq!((task_of(ck_crash)["needs_kind"].as_str(), task_of(ck_crash)["needs_is_error"].as_bool(), task_of(ck_crash)["human_required"].as_bool()), (Some("error"), Some(true), Some(false)));
    assert_eq!((task_of(ck_own)["needs_kind"].as_str(), task_of(ck_own)["human_required"].as_bool(), st_sib["waiting_counts"]["demo-wait"].as_i64()), (Some("owner"), Some(true), Some(1)));

    // 5. Subagent spin circuit breaker wakes its owning Project Lead and demotes its target checklist task.
    let ck_spin = h.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-wait','Spin target','Add tests','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
    let (ok_sp, raw_sp, _) = h.run_tool("spawn_subagent", &json!({"title":"Spinning Sub","prompt":"Run loop","provider":"codex","model":"gpt-6.1-sol","effort":"low","target_tasks":[ck_spin]}), aid, root);
    assert!(ok_sp, "{raw_sp}");
    let sp_tid = serde_json::from_str::<Value>(&raw_sp).unwrap()["task_id"].as_i64().unwrap();
    let sp_aid = h.db.get("select agent_id from tasks where id=?", &[json!(sp_tid)]).unwrap()["agent_id"].as_i64().unwrap();
    h.trip_spin_breaker(sp_aid, sp_tid, "Too many rapid automated turns");
    assert_eq!((st(&h, sp_tid).as_str(), st(&h, ck_spin).as_str()), ("needs", "open"));
    assert!(h.db.get("select 1 from log where task_id=? and who='handoff' and text like '%Spinning Sub%'", &[json!(root)]).is_some());
}
