//! Server API & scheduler regressions: dropped-prereq safety, timeline attribution,
//! canonical waiting counts & owner-task removal, personal memory isolation,
//! orchestrator removal, non-stomping lead routing, and retired legacy endpoints.
use hive_server::{api, db::{self, manager, memory, ops, Db}, hive::{Engine, Hive}, http::Req};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::{SystemTime, UNIX_EPOCH}};

fn test_hive(tag: &str) -> (Arc<Hive>, PathBuf, String) {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("hive-5b-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
    let tok = format!("tok-{tag}-{n}");
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(&tok)), json!("mac"), json!(db::now())]);
    (hive, dir, format!("Bearer {tok}"))
}
fn call(hive: &Arc<Hive>, auth: &str, method: &str, path: &str, q: &[(&str, &str)], body: Value) -> (u16, Value) {
    let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() };
    let res = api::handle(hive, Req { method: method.into(), path: path.into(), query: q.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(), headers: HashMap::from([("authorization".into(), auth.into())]), body: raw, peer: "127.0.0.1".into() });
    (res.status, serde_json::from_slice(&res.body).unwrap_or(Value::Null))
}
fn s(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_default() }

#[test]
fn dropped_prereq_never_auto_runs_downstream_and_retired_lead_never_wakes() {
    let (hive, dir, _) = test_hive("dropped-prereq");
    let ts = db::now() - 10_000;
    let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", &[json!(id)]).unwrap()["status"]);
    let active_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-new','worker','idle','lead-new',0,?,?)", &[json!(ts), json!(ts)]);
    let retired_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-old','worker','idle','lead-old',0,?,?)", &[json!(ts - 5000), json!(ts - 5000)]);
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-proj','Lead root','q','idle',?,'direct',?,?)", &[json!(active_aid), json!(ts), json!(ts)]);
    hive.db.run("update agents set task_id=? where id=?", &[json!(lead_root), json!(active_aid)]);
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-proj','Demo Proj','active',?,?,?)", &[json!(active_aid), json!(lead_root), json!(ts)]);
    let draft_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(0,'demo-proj','Draft outbound email','q','dropped',?,'checklist','',?,?)", &[json!(active_aid), json!(ts), json!(ts)]);
    let send_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Send outbound email','q','waiting_on',?,'checklist',?,'Waiting on draft',?,?)", &[json!(active_aid), json!(draft_t), json!(ts), json!(ts)]);
    let archived_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,assignee,progress,at,updated) values(0,'demo-proj','Owner archived step','q','dropped',0,'worker','owner','Archived by owner',?,?)", &[json!(ts), json!(ts)]);
    let cascade_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'demo-proj','Follow-up after archived','q','waiting_on',?,'checklist',?,?,?)", &[json!(active_aid), json!(archived_dep), json!(ts), json!(ts)]);
    let repl_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-proj','Draft v2','q','open',?,'checklist',?,?)", &[json!(active_aid), json!(ts), json!(ts)]);
    let sup_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(0,'demo-proj','Draft v1','q','dropped',?,'checklist',?,?,?)", &[json!(active_aid), json!(format!("Superseded by task #{repl_t}: Draft v2")), json!(ts), json!(ts)]);
    let repoint_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'demo-proj','Send v2','q','waiting_on',?,'checklist',?,?,?)", &[json!(active_aid), json!(sup_dep), json!(ts), json!(ts)]);
    let done_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'demo-proj','Completed dep','q','done',?,'checklist','Finished',?,?,?)", &[json!(retired_aid), json!(ts), json!(ts), json!(ts)]);
    let retired_wait = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Legacy task','q','waiting_on',?,'checklist',?,'Waiting',?,?)", &[json!(retired_aid), json!(done_dep), json!(ts), json!(ts)]);
    let w0 = hive.db.get("select count(*) as n from log where agent_id=? and who in ('scheduler','hive-dependency','model input')", &[json!(retired_aid)]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    hive.tick(); hive.tick();
    let w1 = hive.db.get("select count(*) as n from log where agent_id=? and who in ('scheduler','hive-dependency','model input')", &[json!(retired_aid)]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let sr = hive.db.get("select status, needs_kind, coalesce(need,'') as need, progress, depends_on from tasks where id=?", &[json!(send_t)]).unwrap();
    assert_eq!((s(&sr["status"]).as_str(), s(&sr["needs_kind"]).as_str(), s(&sr["need"]).as_str(), sr["depends_on"].as_i64()), ("open", "", "", Some(0)));
    assert!(s(&sr["progress"]).contains("Unblocked after dropped prerequisite"));
    let rr = hive.db.get("select status, depends_on from tasks where id=?", &[json!(repoint_t)]).unwrap();
    assert_eq!((st_of(cascade_t).as_str(), s(&rr["status"]).as_str(), rr["depends_on"].as_i64(), st_of(retired_wait).as_str(), w0), ("dropped", "waiting_on", Some(repl_t), "waiting_on", w1));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn prompt_timeline_never_synthesizes_fake_you_prompts_from_add_tasks() {
    let (hive, dir, auth) = test_hive("timeline-no-fake-you");
    let ts = db::now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','DemoLead','working',?,?)", &[json!(ts), json!(ts)]);
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Ship v2 onboarding flow',?,'direct','demo-onboard')", &[json!(ts - 1_800_000), json!(json!({"project":"demo-onboard"}).to_string())]);
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-onboard','Onboarding session','Ship v2 onboarding flow','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(req1), json!(aid), json!(ts - 1_800_000), json!(ts)]);
    hive.db.run("update agents set task_id=? where id=?", &[json!(root_t), json!(aid)]);
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-onboard','Demo Onboard','active',?,?,?)", &[json!(aid), json!(root_t), json!(ts)]);
    let t_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Add welcome modal','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(aid), json!(ts - 300_000), json!(ts - 300_000)]);
    let t_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Wire analytics events','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(aid), json!(ts - 200_000), json!(ts - 200_000)]);
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Add welcome modal; Wire analytics events')", &[json!(ts - 299_000), json!(aid), json!(t_a)]);
    let (st, v) = call(&hive, &auth, "GET", "/api/projects/demo-onboard/timeline", &[("limit", "20")], Value::Null);
    assert_eq!(st, 200);
    let prompts = v["prompts"].as_array().unwrap();
    assert_eq!((prompts.len(), s(&prompts[0]["text"]).as_str()), (1, "Ship v2 onboarding flow"));
    let attached: Vec<i64> = prompts[0]["tasks"].as_array().unwrap().iter().filter_map(|t| t["id"].as_i64()).collect();
    assert!(attached.contains(&t_a) && attached.contains(&t_b));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn canonical_waiting_counts_equal_sum_of_projects_and_owner_tasks_removed() {
    let (hive, dir, auth) = test_hive("waiting-counts");
    let ts = db::now();
    for (sl, tl) in [("proj-a", "Proj A"), ("proj-b", "Proj B"), ("proj-c", "Proj C")] {
        hive.db.run("insert into projects(slug,title,status,updated) values(?,?,'active',?)", &[json!(sl), json!(tl), json!(ts)]);
    }
    let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead A','idle',?,?)", &[json!(ts), json!(ts)]);
    let a_sub = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub A','idle',?,?)", &[json!(ts), json!(ts)]);
    let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-a','Lead ask','q','[]','normal','needs',?,'checklist','owner','Pick','Choose',?,?)", &[json!(a_lead), json!(ts), json!(ts)]);
    let sub_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub ask',?,'direct')", &[json!(ts), json!(json!({"parent_task_id": t_lead}).to_string())]);
    let sub_apr_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub owner ask','q','[]','normal','needs',?,'subagent','owner','Confirm','Approve',?,?)", &[json!(sub_req), json!(a_sub), json!(ts), json!(ts)]);
    ops::create_approval(&hive, (a_sub, sub_apr_tid), ("mac_shell", "destructive_shell"), ("Approve deploy", "", "h-sub"), ("", ""));
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(?,'proj-a','Sub internal','q','[]','normal','needs',?,'subagent','parent','Internal','Lead handle',?,?)", &[json!(sub_req), json!(a_sub), json!(ts), json!(ts)]);
    let legacy_owner_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'proj-a','Legacy owner chore','q','[]','normal','open',0,'worker','owner',?,?)", &[json!(ts), json!(ts)]);
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(0,'proj-b','Error stall','q','[]','normal','needs',0,'direct',1,'error','Crashed','Retry',?,?)", &[json!(ts), json!(ts)]);
    let b_apr = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_kind,why,need,at,updated) values(0,'proj-b','Pending approval','q','[]','normal','needs',0,'direct','owner','Approve','Send?',?,?)", &[json!(ts), json!(ts)]);
    ops::create_approval(&hive, (0, b_apr), ("browser_click", "outbound_message"), ("Send message", "", "h-b"), ("", ""));
    assert_eq!(call(&hive, &auth, "GET", "/api/owner-tasks", &[], Value::Null).0, 404);
    assert_eq!(call(&hive, &auth, "POST", "/api/tasks", &[], json!({"title":"Owner task","assignee":"owner"})).0, 400);
    let (st, v) = call(&hive, &auth, "GET", "/api/state", &[], Value::Null);
    assert_eq!((st, v.get("specialists").is_none()), (200, true));
    assert!(!v["tasks"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(legacy_owner_tid)));
    let projects = v["projects"].as_array().unwrap();
    let sum_proj: i64 = projects.iter().map(|p| p["waiting_count"].as_i64().unwrap_or(0)).sum();
    assert_eq!((v["home_waiting_count"].as_i64(), sum_proj, &v["waiting_counts"]), (Some(3), 3, &json!({"proj-a": 2, "proj-b": 1, "proj-c": 0})));
    let pa = projects.iter().find(|p| s(&p["slug"]) == "proj-a").unwrap();
    assert_eq!((pa["waiting_count"].as_i64(), pa["subagent_owner_waiting_count"].as_i64()), (Some(2), Some(1)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn personal_memory_isolation_and_deep_trim_legacy_purge() {
    let (hive, dir, auth) = test_hive("deep-trim");
    memory::save_profile_with_origin(&hive.db, "coffee_routine", "Prefers iced oat latte with coffee notes", &json!({"category":"personal_habits"})).unwrap();
    memory::exec(&hive.db, &json!({"action":"save_contact","name":"Alex Coffee","relationship":"Friend","notes":"Met at coffee shop"})).unwrap();
    memory::save_profile_with_origin(&hive.db, "workspace_coffee_fixture", "Use deterministic coffee fixture data in parser tests", &json!({"category":"engineering"})).unwrap();
    let (st_ws, ws) = call(&hive, &auth, "GET", "/api/memory", &[("q", "coffee"), ("project", "demo-repo"), ("folder", "/Users/you/demo-repo")], Value::Null);
    assert_eq!(st_ws, 200);
    let hit_body = |h: &Value| format!("{} {}", s(&h["value"]), s(&h["text"]));
    let ws_hits = ws["results"].as_array().unwrap();
    assert!(ws_hits.iter().any(|h| hit_body(h).contains("deterministic coffee fixture")) && !ws_hits.iter().any(|h| hit_body(h).contains("iced oat latte") || s(&h["tier"]) == "contact"));
    let (st_all, all) = call(&hive, &auth, "GET", "/api/memory", &[("q", "coffee")], Value::Null);
    assert!(st_all == 200 && all["results"].as_array().unwrap().iter().any(|h| hit_body(h).contains("iced oat latte")));

    let tid = hive.add_task(0, &json!({"title":"Sample task","project":"demo-app","nodes":["vm"]}));
    for (m, p) in [("GET","/api/orchestrator"),("GET","/api/instructions/worker"),("PUT","/api/instructions/worker"),("GET","/api/inspect"),("GET","/api/tools"),("GET","/api/owner-tasks"),("GET","/api/specialists"),("POST","/api/specialists"),("GET","/api/index-life/config"),("POST","/api/index-life/config"),("POST","/api/audit/plan"),("POST","/api/audit/intent"),("GET","/api/sync/peer"),("POST","/api/sync/peer"),("GET","/api/tasks/analytics"),("GET","/api/tasks/analytics/view"),("POST","/api/rules/consolidate"),("GET","/api/telemetry/tools"),("POST","/api/memory/backfill"),("POST",&format!("/api/tasks/{tid}/grant")),("POST",&format!("/api/tasks/{tid}/retry")),("POST",&format!("/api/tasks/{tid}/use_interface"))] {
        assert_eq!(call(&hive, &auth, m, p, &[], json!({})).0, 404, "retired route {m} {p} must return 404");
    }
    let (st_ext, v_ext) = call(&hive, &auth, "POST", "/api/requests", &[], json!({"text":"Check tests","node":"mac","agent":"claude:s1","context":{"project":"demo-app"}}));
    let (st_dir, v_dir) = call(&hive, &auth, "POST", "/api/requests", &[], json!({"text":"Ship API cleanup","node":"mac","context":{"project":"demo-app"}}));
    assert_eq!((st_ext, s(&v_ext["status"]).as_str(), st_dir, s(&v_dir["status"]).as_str()), (200, "external", 200, "direct"));
    assert!(v_dir["id"].as_i64().unwrap_or(0) > 0 && v_dir["task_id"].as_i64().unwrap_or(0) > 0);
    assert_eq!((s(&manager::run_manager_cycle(&hive)["mode"]).as_str(), manager::always_on_agents(&hive).as_array().unwrap().len(), manager::index_life_config(&hive)["retired"].as_bool()), ("hygiene_only", 1, Some(true)));
    for (m, p) in [("GET","/api/server/info"),("GET","/api/apps"),("GET",&format!("/api/tasks/{tid}/context")),("GET","/api/context/brief"),("GET","/api/embeddings/status")] {
        assert_eq!(call(&hive, &auth, m, p, &[], Value::Null).0, 200, "kept route {m} {p} must stay 200");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn project_lead_routing_prefers_session_root_and_never_stomps_waiting_checklist_decision() {
    let (hive, dir, auth) = test_hive("lead-routing-needs-safe");
    let ts = db::now();
    hive.db.run("insert into projects(slug,title,status,updated) values('demo-lead-safe','Demo Lead Safe','active',?)", &[json!(ts)]);
    let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead Safe','idle',?,?)", &[json!(ts), json!(ts)]);
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-lead-safe','Lead session root','q','[\"vm\"]','normal','idle',?,'direct',?,?)", &[json!(a_lead), json!(ts - 20_000), json!(ts - 20_000)]);
    hive.db.run("update agents set task_id=? where id=?", &[json!(root_t), json!(a_lead)]);
    let need_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(0,'demo-lead-safe','Deploy rollout decision','q','[\"vm\"]','normal','needs',?,'checklist',0,'owner','Pick deployment window','Confirm rollout timing',?,?)", &[json!(a_lead), json!(ts - 1_000), json!(ts - 1_000)]);
    ops::save_clarification(&hive, need_ck, "Pick deployment window", "Confirm rollout timing", &json!([{"label":"Now"},{"label":"Tonight"}]));

    // Checklist-only project: non-error `needs` still ranks LAST so `done` beats `needs`.
    hive.db.run("insert into projects(slug,title,status,updated) values('demo-ck-only','Demo CK Only','active',?)", &[json!(ts)]);
    let a_ck = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead CK','idle',?,?)", &[json!(ts), json!(ts)]);
    let ck_done = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-ck-only','Completed step','q','[\"vm\"]','normal','done',?,'checklist',?,?)", &[json!(a_ck), json!(ts - 10_000), json!(ts - 10_000)]);
    let ck_need = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,needs_is_error,needs_kind,why,need,at,updated) values(0,'demo-ck-only','Pending choice','q','[\"vm\"]','normal','needs',?,'checklist',0,'owner','Choose option','Pick A or B',?,?)", &[json!(a_ck), json!(ts - 500), json!(ts - 500)]);
    hive.db.run("update agents set task_id=? where id=?", &[json!(ck_need), json!(a_ck)]);

    assert_eq!(hive_server::hive::project_lead::resolve_project_lead(&hive, "demo-lead-safe"), Some((a_lead, root_t)));
    assert_eq!(hive_server::hive::project_lead::resolve_project_lead(&hive, "demo-ck-only"), Some((a_ck, ck_done)));

    let (st, state_v) = call(&hive, &auth, "GET", "/api/state", &[], Value::Null);
    assert_eq!(st, 200);
    let projs = state_v["projects"].as_array().unwrap();
    let p_safe = projs.iter().find(|p| s(&p["slug"]) == "demo-lead-safe").unwrap();
    let p_ck = projs.iter().find(|p| s(&p["slug"]) == "demo-ck-only").unwrap();
    assert_eq!((p_safe["lead_agent_id"].as_i64(), p_safe["lead_task_id"].as_i64()), (Some(a_lead), Some(root_t)));
    assert_eq!((p_ck["lead_agent_id"].as_i64(), p_ck["lead_task_id"].as_i64()), (Some(a_ck), Some(ck_done)));

    // Unrelated project prompts via POST /api/requests AND POST /api/tasks/{lead_task_id}/message route to root_t and leave need_ck + clarification intact.
    let (rq_st, rq_v) = call(&hive, &auth, "POST", "/api/requests", &[], json!({"text":"Check build logs for flaky unit test","node":"mac","context":{"project":"demo-lead-safe"}}));
    assert_eq!((rq_st, rq_v["task_id"].as_i64()), (200, Some(root_t)));
    let (msg_st, _) = call(&hive, &auth, "POST", &format!("/api/tasks/{root_t}/message"), &[], json!({"text":"Also check memory usage on startup"}));
    assert_eq!(msg_st, 200);
    let need_row = hive.db.get("select status, needs_kind, why, need from tasks where id=?", &[json!(need_ck)]).unwrap();
    assert_eq!((s(&need_row["status"]).as_str(), s(&need_row["needs_kind"]).as_str(), s(&need_row["why"]).as_str(), s(&need_row["need"]).as_str()), ("needs", "owner", "Pick deployment window", "Confirm rollout timing"));
    let clar = ops::open_clarify_for(&hive, need_ck);
    assert!(!clar.is_null() && s(&clar["question"]).contains("Confirm rollout timing"), "open clarification must remain intact: {clar}");
    std::fs::remove_dir_all(dir).ok();
}
