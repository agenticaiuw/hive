//! End-to-end invariant tests for 1:1 subagent == In progress parity, Vitals auto-repair, and live subagent outcome logs.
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
