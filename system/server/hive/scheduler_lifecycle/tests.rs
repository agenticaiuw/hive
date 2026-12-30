use crate::{args, db::now, hive::{Engine, Hive}};
use hive_protocol::str_val as s;
use serde_json::json;

mod dedup_tests {
    use super::*;

    #[test]
    fn near_duplicate_active_tasks_coalesce_in_same_project_and_session() {
        let dir = std::env::temp_dir().join(format!("hive-dedup-4748-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        // 1. Overlapping titles (>=3 tokens) in same project coalesce cleanly and append new quote to log.
        let t1 = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent working parity","quote":"initial prompt"})).unwrap();
        let t2 = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent parity invariant","quote":"follow-up quote"})).unwrap();
        assert_eq!(t1, t2);
        assert!(hive.db.get("select 1 from log where task_id=? and who='owner' and text='follow-up quote'", args!(t1)).is_some());

        // 2. Short titles (<3 meaningful tokens) or unrelated tasks do NOT coalesce.
        let s1 = hive.try_add_task(0, &json!({"project":"hive","title":"Fix UI","quote":"q1"})).unwrap();
        let s2 = hive.try_add_task(0, &json!({"project":"hive","title":"Fix UI","quote":"q2"})).unwrap();
        assert_ne!(s1, s2, "short <3 token titles must not false-positive coalesce");
        let u1 = hive.try_add_task(0, &json!({"project":"hive","title":"Optimize SQLite outcome cache performance","quote":"q3"})).unwrap();
        assert_ne!(u1, t1);

        // 3. Different project does NOT coalesce; explicit replaces bypasses dedup.
        let other_proj = hive.try_add_task(0, &json!({"project":"other","title":"Enforce strict subagent parity invariant","quote":"q4"})).unwrap();
        assert_ne!(other_proj, t1);
        let rep = hive.try_add_task(0, &json!({"project":"hive","title":"Enforce strict subagent parity invariant","quote":"q5","replaces":t1})).unwrap();
        assert_ne!(rep, t1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn external_session_with_11_working_tasks_and_4_subagents_reconciles_to_4_and_drop_task_does_not_deadlock() {
        let dir = std::env::temp_dir().join(format!("hive-ext-4787-4791-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:ext-11','working',?,?)", args!(ts, ts));
        let head = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Hive External Root','q','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(head, aid));
        let cks: Vec<i64> = (0..11).map(|i| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,started_at,updated) values(0,'hive',?,'q','[\"mac\"]','normal','working',?,'checklist',?,?,?)", args!(format!("Task {i}"), aid, ts, ts, ts + i))).collect();
        for i in 0..4 {
            let sr = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub',?,'direct')", args!(ts, json!({"parent_task_id": head, "target_tasks": [cks[i]]}).to_string()));
            let sa = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'working',?,?)", args!(format!("Sub {i}"), ts, ts));
            let st = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive',?,'q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sr, format!("Sub {i}"), sa, ts, ts));
            hive.db.run("update agents set task_id=? where id=?", args!(st, sa));
        }
        assert!(hive.reconcile_subagent_task_parity());
        assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist' and status='working'", args!(aid)).unwrap()["n"].as_i64(), Some(4));

        // drop_task on a completed subagent with a dependent task must NOT deadlock on self.assignments and MUST unblock the dependent task.
        let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Parent','{}','direct')", args!(ts));
        let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
        let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Lead','q','[\"vm\"]','normal','working',?,'direct',?,?)", args!(p_req, p_aid, ts, ts));
        let s_req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Sub',?,'direct')", args!(ts, json!({"parent_task_id": p_tid}).to_string()));
        let s_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','SubDone','done',?,?)", args!(ts, ts));
        let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,completed_at,at,updated) values(?,'hive','SubDone','q','[\"vm\"]','normal','done',?,'direct',?,?,?,?)", args!(s_req, s_aid, "Verified deliverable output exceeding eighty characters so preserve_subagent_outcome_before_drop triggers cleanly.", ts, ts, ts));
        let dep_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'hive','Followup','q','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(p_req, p_aid, sub_tid, ts, ts));
        hive.drop_task(sub_tid);
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(dep_tid)).unwrap()["status"]), "working");
        std::fs::remove_dir_all(dir).ok();
    }
}
