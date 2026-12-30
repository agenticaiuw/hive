use super::tests_core::{api_get_json, get_state_json, mk_hive};
use super::*;
use crate::{args, db::now};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[test]
fn owner_tasks_never_pollute_agent_task_count_session_title_or_lead_selection() {
    let (hive, state) = mk_hive("owner-isolation");
    let ts = now();
    hive.db.run(
        "insert into projects(slug,title,path,node,updated) values('beacon','Beacon','/tmp/beacon','mac',?)",
        args!(ts),
    );
    let orphan_owner = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','Sign vendor contract','Sign vendor contract','[]','normal','open',0,'worker','owner',?,?)",
        args!(ts, ts),
    );
    assert_eq!(resolve_project_lead(&hive, "beacon"), None);

    let a_lead = hive.db.run(
        "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Beacon Worker','working','gemini-4-neon','medium',?,?)",
        args!(ts, ts),
    );
    let earlier_owner = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','Personal Contract Signoff','Sign off contract','[]','normal','open',?,'direct','owner',?,?)",
        args!(a_lead, ts - 2000, ts - 2000),
    );
    let t_agent = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','API Specification','API Specification','[]','normal','working',?,'direct','agent',?,?)",
        args!(a_lead, ts, ts),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(t_agent, a_lead));
    let mut owner_tids = vec![orphan_owner, earlier_owner];
    for i in 0..12 {
        let ot = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon',?,?,'[]','normal','open',?,'checklist','owner',?,?)",
            args!(format!("Owner approval step {}", i + 1), format!("Step {}", i + 1), a_lead, ts + (i as i64 + 1) * 500, ts + (i as i64 + 1) * 500),
        );
        owner_tids.push(ot);
    }

    assert_eq!(resolve_project_lead(&hive, "beacon"), Some((a_lead, t_agent)));
    assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "beacon"})), "subagent");
    assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "general"})), "worker");
    assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "fresh-proj"})), "worker");

    let st = get_state_json(&hive);
    let tasks = st["tasks"].as_array().unwrap();
    let agent_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_agent)).unwrap();
    assert_eq!(s(&agent_row["session_title"]), "API Specification");
    assert_eq!(agent_row["is_subagent"].as_bool(), Some(false));

    for &otid in &owner_tids {
        assert!(!tasks.iter().any(|t| t["id"].as_i64() == Some(otid)), "personal assignee='owner' task must be excluded from /api/state");
    }
    let tok = "p".repeat(48);
    hive.db.run("insert or ignore into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), now()));
    let owner_res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/owner-tasks".into(), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(owner_res.status, 404);
    let popup_res = api_get_json(&hive, "/api/state?view=popup");
    assert!(
        popup_res["tasks"].as_array().unwrap().iter().all(|t| s(&t["assignee"]) != "owner"),
        "owner tasks must never appear in /api/state?view=popup"
    );

    let lead_row = hive.db.get("select * from tasks where id=?", args!(t_agent)).unwrap();
    assert!(project_secondary_subagents(&hive, &lead_row, &[]).is_empty());

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn duplicate_session_agents_merge_and_healthy_external_project_tasks_stay_visible() {
    let (hive, state) = mk_hive("dedup-ext");
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('glyph','Glyph','/tmp/glyph','mac',?)", args!(ts));
    let sess = "antigravity:6cc30e38-fd29-4164-bb87-1ae6f2d4161c";
    let a_worker = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker',?,'done',?,?)", args!(sess, ts - 10_000, ts - 5000));
    let a_dup = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'done',?,?)", args!(sess, ts - 3000, ts));
    let t_old1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph','Older work 1','q','[]','normal','done',?,'checklist',?,?)", args!(a_worker, ts - 9000, ts - 9000));
    let t_old2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph','Older work 2','q','[]','normal','open',?,'checklist',?,?)", args!(a_worker, ts - 8000, ts - 8000));
    let t_brk = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(0,'glyph','Full K1 breakdown','q','[]','normal','done',?,'external','Full breakdown saved',?,?)", args!(a_dup, ts - 1000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_old2, a_worker));
    hive.db.run("update agents set task_id=? where id=?", args!(t_brk, a_dup));
    hive.log(a_dup, t_brk, 0, "done", "Full breakdown saved");

    assert_eq!(merge_duplicate_session_agents(&hive), 1);
    assert!(hive.db.get("select id from agents where id=?", args!(a_dup)).is_none());
    assert_eq!(hive.db.get("select agent_id from tasks where id=?", args!(t_brk)).unwrap()["agent_id"].as_i64(), Some(a_worker));
    assert_eq!(s(&hive.db.get("select role from agents where id=?", args!(a_worker)).unwrap()["role"]), "external");
    let t_next = hive.try_add_task(0, &json!({"title":"Follow-up profit ranking","quote":"rank","project":"glyph","mode":"external","agent":sess})).unwrap();
    assert_eq!(hive.db.get("select agent_id from tasks where id=?", args!(t_next)).unwrap()["agent_id"].as_i64(), Some(a_worker));
    assert!(t_old1 > 0);

    let a_ext2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:99999999-aaaa-bbbb-cccc-111111111111','done',?,?)", args!(ts, ts));
    let t_ext2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(0,'glyph','Second chat breakdown','q','[]','normal','done',?,'external','Saved here',?,?)", args!(a_ext2, ts, ts));
    let a_err = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Failed launch','idle',?,?)", args!(ts, ts));
    let t_err = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,agent_id,mode,at,updated) values(0,'glyph','Failed launch','q','[]','normal','needs',1,'Auth error',?,'direct',?,?)", args!(a_err, ts, ts));
    let st = get_state_json(&hive);
    let tasks = st["tasks"].as_array().unwrap();
    assert_eq!(tasks.iter().find(|t| t["id"].as_i64() == Some(t_ext2)).unwrap()["is_subagent"].as_bool(), Some(false));
    assert_eq!(tasks.iter().find(|t| t["id"].as_i64() == Some(t_err)).unwrap()["is_subagent"].as_bool(), Some(true));
    let lead_row = hive.db.get("select * from tasks where id=?", args!(t_next)).unwrap();
    let secs = project_secondary_subagents(&hive, &lead_row, &[]);
    assert!(secs.iter().any(|x| x["task_id"].as_i64() == Some(t_err)));
    assert!(!secs.iter().any(|x| x["task_id"].as_i64() == Some(t_ext2)));

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn subagent_checklist_tasks_always_carry_is_subagent_true_in_state() {
    let (hive, state) = mk_hive("subagent-checklist");
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('nova','Nova','/tmp/nova','mac',?)", args!(ts));
    let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Nova Lead','working',?,?)", args!(ts, ts));
    let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'nova','Lead work','Lead work','[\"vm\"]','normal','working',?,'direct',?,?)", args!(a_lead, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));

    let a_sub_named = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Named Sub','working',?,?)", args!(ts, ts));
    let t_sub_ck_named = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'nova','Internal sub step','Internal sub step','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(a_sub_named, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_sub_ck_named, a_sub_named));

    let a_sub_gen = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','General Sub','working',?,?)", args!(ts, ts));
    let t_sub_ck_gen = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'general','General sub step','General sub step','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(a_sub_gen, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(t_sub_ck_gen, a_sub_gen));

    let st = get_state_json(&hive);
    let tasks = st["tasks"].as_array().unwrap();
    let lead_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_lead)).unwrap();
    let sub_named_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_sub_ck_named)).unwrap();
    let sub_gen_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_sub_ck_gen)).unwrap();
    assert_eq!(lead_row["is_subagent"].as_bool(), Some(false));
    assert_eq!(sub_named_row["is_subagent"].as_bool(), Some(true), "named-project subagent checklist task must have is_subagent=true");
    assert_eq!(sub_gen_row["is_subagent"].as_bool(), Some(true), "general-project subagent checklist task must have is_subagent=true");

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn dedupe_projects_and_case_insensitive_writes_prevent_duplicate_hive_rows() {
    let (hive, state) = mk_hive("dedupe-hive");
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,status,updated) values('hive','hive','/Users/you/hive','mac','active',?)", args!(ts - 5_000));
    hive.db.run("insert into projects(slug,title,path,node,status,updated) values('Hive','Hive','','vm','active',?)", args!(ts - 1_000));
    hive.db.run("insert into projects(slug,title,path,node,status,updated) values('/opt/hive','hive','/opt/hive','vm','active',?)", args!(ts));
    let t_cap = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'Hive','Cap task','q','done',?,?)", args!(ts, ts));
    let t_path = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'/opt/hive','Path task','q','done',?,?)", args!(ts, ts));

    assert_eq!(dedupe_projects(&hive), 2);
    assert_eq!(hive.db.all("select slug from projects where lower(slug)='hive' or slug like '%hive%'", &[]).len(), 1);
    assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t_cap)).unwrap()["project"]), "hive");
    assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t_path)).unwrap()["project"]), "hive");

    crate::ops::touch_project(&hive, "Hive", &json!(["vm"]));
    crate::ops::upsert_project_full(&hive, crate::ops::Actor::owner(), "HIVE", "Hive", "Summary", None, (None, None)).unwrap();
    crate::ops::record_project_outcome(&hive, "/opt/hive", t_path, "Path task", "Done cleanly");
    let listed = crate::ops::list_projects(&hive);
    let hive_rows: Vec<&Value> = listed.iter().filter(|p| s(&p["slug"]).eq_ignore_ascii_case("hive")).collect();
    assert_eq!(hive_rows.len(), 1, "must never emit duplicate hive project rows: {listed:?}");
    assert_eq!(s(&hive_rows[0]["slug"]), "hive");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn annotate_projects_with_leads_matches_resolve_project_lead_in_batch() {
    let (hive, state) = mk_hive("batch-leads");
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('alpha','Alpha App','/tmp/alpha','mac',?)", args!(ts));
    hive.db.run("insert into projects(slug,title,path,node,updated) values('beta','Beta Tool','/tmp/beta','mac',?)", args!(ts));
    let a1 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Alpha Lead','working',?,?)", args!(ts, ts));
    let a_err = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Alpha Errored','idle',?,?)", args!(ts, ts));
    let a2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Beta Lead','idle',?,?)", args!(ts, ts));
    let a3 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Gamma Inferred','idle',?,?)", args!(ts, ts));
    let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'/tmp/alpha/','Alpha path task','q','[]','normal','working',?,'direct',?,?)", args!(a1, ts, ts));
    let _t_err = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,agent_id,mode,at,updated) values(0,'alpha','Errored launch','q','[]','normal','needs',1,'boom',?,'direct',?,?)", args!(a_err, ts + 100, ts + 100));
    let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'Beta Tool','Beta title task','q','[]','normal','open',?,'direct',?,?)", args!(a2, ts, ts));
    let t3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'gamma','Inferred task','q','[]','normal','done',?,'direct',?,?)", args!(a3, ts, ts));

    let mut projs = vec![
        json!({"slug":"alpha","title":"Alpha App","path":"/tmp/alpha"}),
        json!({"slug":"beta","title":"Beta Tool","path":"/tmp/beta"}),
        json!({"slug":"gamma","title":"gamma","path":""}),
        json!({"slug":"general","title":"General","path":""}),
    ];
    let map = annotate_projects_with_leads(&hive, &mut projs);
    assert_eq!(map.get("alpha"), Some(&(a1, t1)));
    assert_eq!(map.get("beta"), Some(&(a2, t2)));
    assert_eq!(map.get("gamma"), Some(&(a3, t3)));
    assert_eq!(map.get("general"), None);
    assert_eq!(resolve_project_lead(&hive, "alpha"), Some((a1, t1)));
    assert_eq!(resolve_project_lead(&hive, "beta"), Some((a2, t2)));
    assert_eq!(resolve_project_lead(&hive, "gamma"), Some((a3, t3)));
    assert_eq!(hive.db.get("select lead_agent_id from projects where slug='alpha'", &[]).unwrap()["lead_agent_id"].as_i64(), Some(a1));

    std::fs::remove_dir_all(state).ok();
}
