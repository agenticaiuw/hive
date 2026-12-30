use super::*;
use crate::{
    args,
    db::{now, Db},
    hive::{Engine, Hive},
};
use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn mk_hive(tag: &str) -> (Arc<Hive>, std::path::PathBuf) {
    let state = std::env::temp_dir().join(format!("hive-proj-lead-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok();
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(
        Db::open(":memory:"),
        state.clone(),
        None,
        Engine::Codex { cmd: String::new(), env: vec![] },
        "dev".into(),
        String::new(),
    );
    (hive, state)
}

pub(super) fn api_get_json(hive: &Arc<Hive>, path_and_q: &str) -> Value {
    let tok = "p".repeat(48);
    hive.db.run("insert or ignore into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), now()));
    let auth = format!("Bearer {tok}");
    let (path, qs) = path_and_q.split_once('?').unwrap_or((path_and_q, ""));
    let query: std::collections::HashMap<String, String> = qs
        .split('&')
        .filter_map(|p| p.split_once('=').map(|(k, v)| (k.into(), v.into())))
        .collect();
    let res = crate::api::handle(
        hive,
        crate::http::Req {
            method: "GET".into(),
            path: path.into(),
            query,
            headers: [("authorization".into(), auth)].into(),
            body: vec![],
            peer: "127.0.0.1".into(),
        },
    );
    assert_eq!(res.status, 200, "GET {path_and_q} returned {}", res.status);
    serde_json::from_slice(&res.body).unwrap()
}

pub(super) fn get_state_json(hive: &Arc<Hive>) -> Value {
    api_get_json(hive, "/api/state")
}

#[test]
fn named_project_resolves_one_lead_surfaces_secondary_as_subagent_and_attaches_new_workers() {
    let (hive, state) = mk_hive("core");
    let ts = now();
    hive.db.run(
        "insert into projects(slug,title,path,node,updated) values('alpha','Alpha','/tmp/alpha','mac',?)",
        args!(ts),
    );
    let a_lead = hive.db.run(
        "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Alpha Lead','working','gemini-4-neon','high',?,?)",
        args!(ts, ts),
    );
    let a_sec = hive.db.run(
        "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Alpha Helper','done','gemini-helium','low',?,?)",
        args!(ts - 5000, ts - 5000),
    );
    let t_lead = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Ship core engine','q1','[]','normal','working',?,'direct',?,?)",
        args!(a_lead, ts, ts),
    );
    let t_sec = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Audit CSS spacing','q2','[]','normal','done',?,'direct',?,?)",
        args!(a_sec, ts - 5000, ts - 5000),
    );
    // Owner task inside same project & agent must never be counted as agent lead/subagent.
    let t_own = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'alpha','Review roadmap doc','q3','[]','normal','open',?,'checklist','owner',?,?)",
        args!(a_lead, ts + 1000, ts + 1000),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));
    hive.db.run("update agents set task_id=? where id=?", args!(t_sec, a_sec));
    hive.log(a_sec, t_sec, 0, "agent", "Audited 12 CSS rules.");

    assert_eq!(resolve_project_lead(&hive, "alpha"), Some((a_lead, t_lead)));
    assert_eq!(resolve_project_lead(&hive, "general"), None);
    assert_eq!(resolve_project_lead(&hive, ""), None);

    let lead_row = hive.db.get("select * from tasks where id=?", args!(t_lead)).unwrap();
    let secs = project_secondary_subagents(&hive, &lead_row, &[]);
    assert_eq!(secs.len(), 1);
    assert_eq!(secs[0]["id"], json!(format!("agent-{a_sec}")));
    assert_eq!(secs[0]["model"], json!("gemini-helium"));
    assert_eq!(secs[0]["effort"], json!("low"));
    let logs = agent_subagent_logs(&hive, a_sec);
    assert!(logs.iter().any(|l| s(&l["text"]).contains("Audited 12 CSS rules")));

    // Starting another direct session on the same named project attaches under lead_tid as a subagent.
    let spawned = hive
        .start_direct_session(&json!({"prompt": "Run perf benchmark", "project": "alpha", "folder": "/tmp/alpha"}))
        .unwrap();
    let req_ctx: Value = serde_json::from_str(&s(
        &hive.db.get("select context from requests where id=?", args!(spawned["request_id"].clone())).unwrap()["context"],
    ))
    .unwrap();
    assert_eq!(req_ctx["parent_task_id"].as_i64(), Some(t_lead));

    // Open tracked tasks prompt for lead must EXCLUDE owner task t_own!
    let instr = hive.instructions(&lead_row);
    assert!(!instr.contains(&format!("#{t_own}")), "owner task leaked into agent instructions: {instr}");

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn lead_agent_plus_five_errored_launch_agents_returns_single_lead_marks_subagents_and_surfaces_all() {
    let (hive, state) = mk_hive("five-errored");
    let ts = now();
    hive.db.run(
        "insert into projects(slug,title,path,node,updated) values('acme','Acme','/tmp/acme','mac',?)",
        args!(ts),
    );
    let a_lead = hive.db.run(
        "insert into agents(task_id,kind,role,name,status,session_title,model,effort,at,updated) values(0,'claude','external','antigravity:lead-acme','idle','Fix Store Rejections','gemini-4-neon','high',?,?)",
        args!(ts - 20_000, ts - 20_000),
    );
    let mut lead_tids = Vec::new();
    for i in 0..4 {
        let tid = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'acme',?,'lead brief','[]','normal','done',?,'checklist',?,?)",
            args!(format!("Ship release milestone {}", i + 1), a_lead, ts - 30_000 + i * 1000, ts - 25_000 + i * 1000),
        );
        lead_tids.push(tid);
    }
    let t_lead = *lead_tids.last().unwrap();
    hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));

    let mut errored_tids = Vec::new();
    for i in 0..5 {
        let err_ts = ts + (i as i64 + 1) * 1000;
        let err_aid = if i < 3 {
            Some(hive.db.run(
                "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','worker',?,'idle','gpt-5','low',?,?)",
                args!(format!("Failed helper {}", i + 1), err_ts, err_ts),
            ))
        } else {
            None
        };
        let tid = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,need,agent_id,mode,at,updated) values(0,'acme',?,?,'[]','normal','needs',1,'Provider login expired','Sign in on Accounts or choose another AI provider.',?,'direct',?,?)",
            args!(format!("Failed launch worker {}", i + 1), format!("Run check {}", i + 1), err_aid, err_ts, err_ts),
        );
        if let Some(aid) = err_aid {
            hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        }
        errored_tids.push(tid);
    }

    assert_eq!(resolve_project_lead(&hive, "acme"), Some((a_lead, t_lead)));

    let st = get_state_json(&hive);
    let acme = st["projects"].as_array().unwrap().iter().find(|p| s(&p["slug"]) == "acme").expect("acme project in /api/state");
    assert_eq!(acme["lead_agent_id"].as_i64(), Some(a_lead));
    assert_eq!(acme["lead_task_id"].as_i64(), Some(t_lead));

    let tasks = st["tasks"].as_array().unwrap();
    for &etid in &errored_tids {
        let row = tasks.iter().find(|t| t["id"].as_i64() == Some(etid)).expect("errored task present in state");
        assert_eq!(row["parent_task_id"].as_i64(), Some(t_lead), "errored task #{etid} must point to lead_task_id");
        assert_eq!(row["is_subagent"].as_bool(), Some(true), "errored task #{etid} must be flagged is_subagent=true");
    }
    let top_level_acme_agents: std::collections::HashSet<i64> = tasks
        .iter()
        .filter(|t| {
            s(&t["project"]) == "acme"
                && s(&t["assignee"]) != "owner"
                && t["is_subagent"] != true
                && t["parent_task_id"].as_i64().unwrap_or(0) == 0
        })
        .map(|t| t["agent_id"].as_i64().unwrap_or(0))
        .collect();
    assert_eq!(top_level_acme_agents.len(), 1);
    assert!(top_level_acme_agents.contains(&a_lead));

    let lead_row = hive.db.get("select * from tasks where id=?", args!(t_lead)).unwrap();
    let secs = project_secondary_subagents(&hive, &lead_row, &[]);
    assert_eq!(secs.len(), 5, "all 5 errored secondary tasks must surface in project_secondary_subagents: {secs:?}");
    for &etid in &errored_tids {
        let hit = secs.iter().find(|x| x["task_id"].as_i64() == Some(etid)).expect("errored task in secondary subagents");
        assert_eq!(s(&hit["status"]), "error");
        assert!(s(&hit["summary"]).contains("Provider login expired"));
    }

    let new_launch = hive
        .start_direct_session(&json!({"title": "Post-deploy smoke", "prompt": "Check prod health", "project": "acme"}))
        .unwrap();
    let new_ctx: Value = serde_json::from_str(&s(
        &hive.db.get("select context from requests where id=?", args!(new_launch["request_id"].clone())).unwrap()["context"],
    ))
    .unwrap();
    assert_eq!(new_ctx["parent_task_id"].as_i64(), Some(t_lead));

    std::fs::remove_dir_all(state).ok();
}
