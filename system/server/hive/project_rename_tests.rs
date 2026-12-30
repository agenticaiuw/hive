use super::*;
use crate::{args, 
    db::Db,
    hive::{ops, Engine},
    http::Req,
};
use std::{collections::HashMap, sync::Arc};

fn test_hive() -> Arc<Hive> {
    Hive::new(
        Db::open(":memory:"),
        std::env::temp_dir(),
        None,
        Engine::Codex { cmd: String::new(), env: vec![] },
        "test".into(),
        "http://127.0.0.1:8790".into(),
    )
}

fn seed_proj(h: &Hive, slug: &str, title: &str, path: &str, laid: i64, ltid: i64) {
    h.db.run(
        "insert or replace into projects(slug,title,summary,default_nodes,path,node,status,updated,lead_agent_id,lead_task_id) values(?,?,'Original summary','[\"mac\"]',?,'mac','active',1000,?,?)",
        args!(slug, title, path, laid, ltid),
    );
}

#[test]
fn rename_project_migrates_all_tables_atomically() {
    let h = test_hive();
    let lead = h.db.run(
        "insert into agents(task_id,kind,role,name,status,at,updated,session_title) values(0,'codex','worker','lead-alpha','idle',100,200,'Alpha App')",
        &[],
    );
    let r1 = h.db.run(
        "insert into requests(at,node,agent,text,context,status,reply,project) values(100,'mac','','Build',?,'direct','','alpha-app')",
        args!(json!({"project":"alpha-app","folder":"/Users/you/alpha-app"}).to_string()),
    );
    let r2 = h.db.run(
        "insert into requests(at,node,agent,text,context,status,reply,project) values(101,'mac','','Sub',?,'direct','','Alpha-App')",
        args!(json!({"project":"Alpha-App","folder":"/Users/you/alpha-app/ui"}).to_string()),
    );
    let t1 = h.add_task(r1, &json!({"title":"Lead task","project":"alpha-app","agent":lead,"status":"working"}));
    let t2 = h.add_task(r2, &json!({"title":"Sibling task","project":"Alpha-App","agent":lead,"status":"done"}));
    h.db.run("update agents set task_id=? where id=?", args!(t1, lead));
    seed_proj(&h, "alpha-app", "Alpha App", "/Users/you/alpha-app", lead, t1);
    h.db.run(
        "insert into approvals(id,at,task_id,agent_id,tool,action,summary,payload_hash,project,folder,status) values('apr-1',100,?,?,'mac_shell','run','Run build','h1','alpha-app','/Users/you/alpha-app','pending')",
        args!(t1, lead),
    );
    let ru1 = h.db.run("insert into rules(text,quote,scope,at,active) values('Clean cards','clean','project:Alpha-App',100,1)", &[]);
    let ru2 = h.db.run("insert into rules(text,quote,scope,at,active) values('Fast scripts','fast','folder:/Users/you/alpha-app',101,1)", &[]);
    let ru3 = h.db.run("insert into rules(text,quote,scope,at,active) values('Other','other','project:alpha-app-extra',102,1)", &[]);
    let oid = ops::put_object(
        &h,
        &json!({"kind":"note","scope":"project:alpha-app","title":"Design spec","data":{"topic":"telemetry-token"}}),
    )
    .unwrap()["id"]
        .as_i64()
        .unwrap();
    h.db.run(
        "insert into semantic_embeddings(entity_kind,entity_id,project,content_hash,model_id,dims,scale,vec_blob,updated_at) values('task_summary','task:1','alpha-app','h1','lexsem-v1',4,1.0,x'01020304',100),('rule','rule:1','Alpha-App','h2','lexsem-v1',4,1.0,x'01020304',101),('task_summary','task:99','beta-app','h9','lexsem-v1',4,1.0,x'05060708',99)",
        &[],
    );
    let _ = crate::db::embeddings::cached_entity_vectors(&h.db, "task_summary", "lexsem-v1");
    h.db.run(
        "insert into project_links(project_slug,url,title,pinned,created_at,updated_at) values('alpha-app','https://example.com/docs','Alpha Docs',1,10,20),('alpha-app','https://example.com/shared','Shared Link',1,10,20),('beta-app','https://example.com/shared','Stale Stub',0,5,5)",
        &[],
    );

    let res = rename_project(&h, "alpha-app", "beta-app", "Beta App", "/Users/you/beta-app", "mac", "Rebranded").unwrap();
    assert_eq!(
        (res["ok"].clone(), res["renamed"].clone(), res["from_slug"].clone(), res["project"].clone(), res["title"].clone(), res["path"].clone()),
        (json!(true), json!(true), json!("alpha-app"), json!("beta-app"), json!("Beta App"), json!("/Users/you/beta-app"))
    );
    assert_eq!(
        res["migrated"],
        json!({"tasks":2,"requests":2,"approvals":1,"rules":2,"objects":1,"embeddings":3,"links":2})
    );
    assert!(h.db.get("select 1 from projects where lower(slug)='alpha-app'", &[]).is_none());
    let p = h.db.get("select * from projects where slug='beta-app'", &[]).unwrap();
    assert_eq!(
        (p["lead_agent_id"].as_i64(), p["lead_task_id"].as_i64(), s(&p["path"]), s(&p["title"]), s(&p["default_nodes"])),
        (Some(lead), Some(t1), "/Users/you/beta-app".into(), "Beta App".into(), "[\"mac\"]".into())
    );
    assert!(s(&p["summary"]).contains("Rebranded") && s(&p["summary"]).contains("Original summary"));
    assert_eq!(h.db.all("select id from tasks where lower(project)='alpha-app'", &[]).len(), 0);
    assert_eq!(h.db.all("select id from tasks where project='beta-app'", &[]).len(), 2);
    assert_eq!(s(&h.db.get("select project from tasks where id=?", args!(t2)).unwrap()["project"]), "beta-app");
    let c1: Value = serde_json::from_str(&s(&h.db.get("select context from requests where id=?", args!(r1)).unwrap()["context"])).unwrap();
    let c2: Value = serde_json::from_str(&s(&h.db.get("select context from requests where id=?", args!(r2)).unwrap()["context"])).unwrap();
    assert_eq!((s(&c1["project"]), s(&c1["folder"]), s(&c2["folder"])), ("beta-app".into(), "/Users/you/beta-app".into(), "/Users/you/beta-app/ui".into()));
    let apr = h.db.get("select project, folder from approvals where id='apr-1'", &[]).unwrap();
    assert_eq!((s(&apr["project"]), s(&apr["folder"])), ("beta-app".into(), "/Users/you/beta-app".into()));
    assert_eq!(s(&h.db.get("select scope from rules where id=?", args!(ru1)).unwrap()["scope"]), "project:beta-app");
    assert_eq!(s(&h.db.get("select scope from rules where id=?", args!(ru2)).unwrap()["scope"]), "folder:/Users/you/beta-app");
    assert_eq!(s(&h.db.get("select scope from rules where id=?", args!(ru3)).unwrap()["scope"]), "project:alpha-app-extra");
    assert_eq!(s(&h.db.get("select scope from objects where id=?", args!(oid)).unwrap()["scope"]), "project:beta-app");
    assert_eq!(ops::list_objects(&h, "note", "project:beta-app", "", "telemetry", 10).len(), 1);
    assert!(ops::list_objects(&h, "note", "project:alpha-app", "", "telemetry", 10).is_empty());
    assert_eq!(h.db.all("select entity_id from semantic_embeddings where project='beta-app'", &[]).len(), 4);
    assert_eq!(h.db.all("select entity_id from semantic_embeddings where lower(project)='alpha-app'", &[]).len(), 0);
    assert_eq!(h.db.all("select id from project_links where project_slug='beta-app'", &[]).len(), 2);
    assert_eq!(s(&h.db.get("select title from project_links where project_slug='beta-app' and url='https://example.com/shared'", &[]).unwrap()["title"]), "Shared Link");
    assert_eq!(s(&h.db.get("select session_title from agents where id=?", args!(lead)).unwrap()["session_title"]), "Beta App");
    assert!(rename_project(&h, "scratch", "gamma-app", "", "", "", "").is_err());
    assert!(rename_project(&h, "general", "gamma-app", "", "", "", "").is_err());
    assert!(rename_project(&h, "beta-app", "BETA-APP", "", "", "", "").is_err());
    assert!(rename_project(&h, "missing-app", "gamma-app", "", "", "", "").is_err());
}

#[test]
fn rename_project_refuses_clobbering_live_target_project() {
    let h = test_hive();
    let la = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','la','idle',10,10)", &[]);
    let lb = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','lb','idle',10,10)", &[]);
    let ta = h.add_task(0, &json!({"title":"Alpha task","project":"alpha-app","agent":la}));
    seed_proj(&h, "alpha-app", "Alpha App", "/Users/you/alpha-app", la, ta);
    seed_proj(&h, "live-app", "Live App", "/Users/you/live-app", lb, 99);
    let err = rename_project(&h, "alpha-app", "live-app", "Live App", "/Users/you/live-app", "", "").unwrap_err();
    assert!(err.contains("Lead agent"), "expected clear lead conflict error, got: {err}");
    assert!(h.db.get("select 1 from projects where slug='alpha-app' and lead_agent_id=?", args!(la)).is_some());
    assert!(h.db.get("select 1 from projects where slug='live-app' and lead_agent_id=?", args!(lb)).is_some());
    assert_eq!(h.db.all("select id from tasks where project='alpha-app'", &[]).len(), 1);
}

#[test]
fn rename_project_merges_into_empty_stub_target() {
    let h = test_hive();
    let la = h.db.run(
        "insert into agents(task_id,kind,role,name,status,at,updated,session_title) values(0,'codex','worker','la','idle',10,10,'alpha-app')",
        &[],
    );
    let ta = h.add_task(0, &json!({"title":"Alpha task","project":"alpha-app","agent":la}));
    seed_proj(&h, "alpha-app", "Alpha App", "/Users/you/alpha-app", la, ta);
    h.db.run(
        "insert into projects(slug,title,summary,default_nodes,path,node,status,updated,lead_agent_id,lead_task_id) values('stub-app','Stub','Stub note','[\"vm\"]','/Users/you/stub-app','vm','active',2000,0,0)",
        &[],
    );
    h.add_task(0, &json!({"title":"Stub task","project":"stub-app"}));
    let res = rename_project(&h, "alpha-app", "stub-app", "Merged App", "/Users/you/stub-app", "", "").unwrap();
    assert_eq!(res["ok"], json!(true));
    assert!(h.db.get("select 1 from projects where slug='alpha-app'", &[]).is_none());
    let m = h.db.get("select * from projects where slug='stub-app'", &[]).unwrap();
    assert_eq!((m["lead_agent_id"].as_i64(), m["lead_task_id"].as_i64()), (Some(la), Some(ta)));
    assert!(s(&m["summary"]).contains("Original summary") && s(&m["summary"]).contains("Stub note"));
    assert_eq!(h.db.all("select id from tasks where project='stub-app'", &[]).len(), 2);
    assert_eq!(s(&h.db.get("select session_title from agents where id=?", args!(la)).unwrap()["session_title"]), "Merged App");
}

#[test]
fn subagent_attach_task_workspace_migrates_entire_project_without_duplicate() {
    let h = test_hive();
    let lead = h.db.run(
        "insert into agents(task_id,kind,role,name,status,at,updated,session_title) values(0,'codex','worker','lead-alpha','working',100,200,'Alpha App')",
        &[],
    );
    let sub = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','sub-rename','working',150,200)", &[]);
    let req = h.db.run(
        "insert into requests(at,node,agent,text,context,status,reply,project) values(100,'mac','','Rename alpha to beta',?,'direct','','alpha-app')",
        args!(json!({"project":"alpha-app","folder":"/Users/you/alpha-app"}).to_string()),
    );
    let t_lead = h.add_task(req, &json!({"title":"Lead feature","project":"alpha-app","agent":lead,"status":"working"}));
    let t_sib = h.add_task(req, &json!({"title":"Sibling task","project":"alpha-app","agent":lead,"status":"open"}));
    let t_sub = h.add_task(req, &json!({"title":"Rename workspace folder","quote":"rename alpha-app to beta-app","project":"alpha-app","agent":sub,"status":"working","mode":"subagent"}));
    seed_proj(&h, "alpha-app", "Alpha App", "/Users/you/alpha-app", lead, t_lead);
    let ru = h.db.run("insert into rules(text,quote,scope,at,active) values('Rule','r','project:alpha-app',100,1)", &[]);

    let out = ops::attach_task_workspace(&h, t_sub, "/Users/you/beta-app", "Beta App", "beta-app", "mac", "").unwrap();
    assert_eq!((out["ok"].clone(), out["renamed"].clone(), out["from_slug"].clone(), out["project"].clone()), (json!(true), json!(true), json!("alpha-app"), json!("beta-app")));
    assert!(h.db.get("select 1 from projects where lower(slug)='alpha-app'", &[]).is_none());
    assert_eq!(h.db.get("select lead_agent_id from projects where slug='beta-app'", &[]).unwrap()["lead_agent_id"].as_i64(), Some(lead));
    assert_eq!(h.db.all("select id from tasks where project='beta-app'", &[]).len(), 3);
    assert_eq!(s(&h.db.get("select project from tasks where id=?", args!(t_sib)).unwrap()["project"]), "beta-app");
    assert_eq!(s(&h.db.get("select scope from rules where id=?", args!(ru)).unwrap()["scope"]), "project:beta-app");
    let rr = h.db.get("select project, context from requests where id=?", args!(req)).unwrap();
    let ctx: Value = serde_json::from_str(&s(&rr["context"])).unwrap();
    assert_eq!((s(&rr["project"]), s(&ctx["project"]), s(&ctx["folder"])), ("beta-app".into(), "beta-app".into(), "/Users/you/beta-app".into()));
    assert!(h.db.get("select 1 from log where task_id=? and who='hive' and text like 'Renamed project workspace: alpha-app -> beta-app%'", args!(t_sub)).is_some());

    // Lead moving to a different parent directory also triggers full migration.
    let out_lead = ops::attach_task_workspace(&h, t_lead, "/Users/you/archive/gamma-app", "Gamma App", "gamma-app", "mac", "").unwrap();
    assert_eq!((out_lead["renamed"].clone(), out_lead["from_slug"].clone(), out_lead["project"].clone()), (json!(true), json!("beta-app"), json!("gamma-app")));
    assert_eq!(h.db.all("select id from tasks where project='gamma-app'", &[]).len(), 3);
}

#[test]
fn scratch_session_attach_task_workspace_creates_fresh_project() {
    let h = test_hive();
    let lead_other = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','other','idle',10,10)", &[]);
    seed_proj(&h, "existing-app", "Existing App", "/Users/you/existing-app", lead_other, 1);
    h.add_task(0, &json!({"title":"Existing task","project":"existing-app","agent":lead_other}));

    let sc_req = h.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(200,'mac','','Build fresh','{}','direct','','scratch')", &[]);
    let sc_t = h.add_task(sc_req, &json!({"title":"Fresh tool","project":"scratch","mode":"direct"}));
    let out = ops::attach_task_workspace(&h, sc_t, "/Users/you/fresh-app", "Fresh App", "", "mac", "New").unwrap();
    assert_eq!((out["ok"].clone(), out.get("renamed").is_none(), out["project"].clone(), out["path"].clone()), (json!(true), true, json!("fresh-app"), json!("/Users/you/fresh-app")));
    assert_eq!(s(&h.db.get("select project from tasks where id=?", args!(sc_t)).unwrap()["project"]), "fresh-app");
    assert!(h.db.get("select 1 from projects where slug='existing-app' and lead_agent_id=?", args!(lead_other)).is_some());
    assert_eq!(h.db.all("select id from tasks where project='existing-app'", &[]).len(), 1);
}

#[test]
fn http_api_project_rename_routes_end_to_end() {
    let h = test_hive();
    let tok = crate::api::random(16);
    h.db.run("insert into tokens(hash,node,at) values(?,'test',?)", args!(crate::api::hash(&tok), now()));
    let post = |path: &str, body: Value| {
        let mut headers = HashMap::new();
        headers.insert("authorization".into(), format!("Bearer {tok}"));
        headers.insert("content-type".into(), "application/json".into());
        crate::api::handle(&h, Req { method: "POST".into(), path: path.into(), query: HashMap::new(), headers, body: body.to_string().into_bytes(), peer: "127.0.0.1".into() })
    };
    let lead = h.db.run("insert into agents(task_id,kind,role,name,status,at,updated,session_title) values(0,'codex','worker','lead','idle',10,10,'Alpha App')", &[]);
    let t1 = h.add_task(0, &json!({"title":"Task 1","project":"alpha-app","agent":lead}));
    seed_proj(&h, "alpha-app", "Alpha App", "/Users/you/alpha-app", lead, t1);

    let r1 = post("/api/projects/alpha-app/rename", json!({"to_slug":"beta-app","title":"Beta App","path":"/Users/you/beta-app","node":"mac"}));
    assert_eq!(r1.status, 200);
    let b1: Value = serde_json::from_slice(&r1.body).unwrap();
    assert_eq!((b1["ok"].clone(), b1["renamed"].clone(), b1["from_slug"].clone(), b1["project"].clone()), (json!(true), json!(true), json!("alpha-app"), json!("beta-app")));
    assert!(h.db.get("select 1 from projects where slug='alpha-app'", &[]).is_none());
    assert_eq!(s(&h.db.get("select project from tasks where id=?", args!(t1)).unwrap()["project"]), "beta-app");

    let r2 = post("/api/projects", json!({"from_slug":"beta-app","slug":"gamma-app","title":"Gamma App","path":"/Users/you/gamma-app"}));
    assert_eq!(r2.status, 200);
    let b2: Value = serde_json::from_slice(&r2.body).unwrap();
    assert_eq!((b2["renamed"].clone(), b2["from_slug"].clone(), b2["project"].clone()), (json!(true), json!("beta-app"), json!("gamma-app")));
    assert!(h.db.get("select 1 from projects where slug='beta-app'", &[]).is_none());
    assert_eq!(s(&h.db.get("select project from tasks where id=?", args!(t1)).unwrap()["project"]), "gamma-app");
    assert_eq!(s(&h.db.get("select session_title from agents where id=?", args!(lead)).unwrap()["session_title"]), "Gamma App");
}
