use crate::{args, db::now, hive::{Engine, Hive}};
use hive_protocol::str_val as s;
use serde_json::json;

mod dropped_prereq_safety_tests {
    use super::*;

    #[test]
    fn dropping_prereq_never_auto_runs_downstream_and_retired_lead_never_wakes() {
        let dir = std::env::temp_dir().join(format!("hive-dropped-prereq-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let ts = now() - 10_000;
        let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);

        let active_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-new','worker','idle','lead-new',0,?,?)", args!(ts, ts));
        let retired_aid = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:lead-old','worker','idle','lead-old',0,?,?)", args!(ts - 5000, ts - 5000));
        let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'demo-proj','Lead root','q','idle',?,'direct',?,?)", args!(active_aid, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_root, active_aid));
        hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-proj','Demo Proj','active',?,?,?)", args!(active_aid, lead_root, ts));

        // 1. Dropped prereq with empty outcome -> downstream strips dropped dep, moves to `open` (NEVER `needs`/"Waiting on you"), and notifies active Lead via internal `scheduler`.
        let draft_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(0,'demo-proj','Draft outbound email','q','dropped',?,'checklist','',?,?)", args!(active_aid, ts, ts));
        let send_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Send outbound email','q','waiting_on',?,'checklist',?,'Waiting on draft',?,?)", args!(active_aid, draft_t, ts, ts));

        // 2. Dropped owner-assigned / archived prereq -> downstream cascade-drops with zero wakeup.
        let archived_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,assignee,progress,at,updated) values(0,'demo-proj','Owner archived step','q','dropped',0,'worker','owner','Archived by owner',?,?)", args!(ts, ts));
        let cascade_t = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'demo-proj','Follow-up after archived','q','waiting_on',?,'checklist',?,?,?)", args!(active_aid, archived_dep, ts, ts));

        // 3. Retired project agent with a completed prerequisite -> MUST NOT be unblocked or woken by tick().
        let done_dep = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'demo-proj','Completed dep','q','done',?,'checklist','Finished',?,?,?)", args!(retired_aid, ts, ts, ts));
        let retired_wait = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'demo-proj','Legacy session followup','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(retired_aid, done_dep, ts, ts));

        let retired_wakes_before = hive.db.get("select count(*) as n from log where agent_id=? and who in ('scheduler','hive-dependency','model input')", args!(retired_aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        hive.tick();
        hive.tick();
        let retired_wakes_after = hive.db.get("select count(*) as n from log where agent_id=? and who in ('scheduler','hive-dependency','model input')", args!(retired_aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0);

        let send_row = hive.db.get("select status, needs_kind, coalesce(need,'') as need, progress, depends_on from tasks where id=?", args!(send_t)).unwrap();
        assert_eq!((s(&send_row["status"]).as_str(), s(&send_row["needs_kind"]).as_str(), s(&send_row["need"]).as_str(), send_row["depends_on"].as_i64()), ("open", "", "", Some(0)));
        assert!(s(&send_row["progress"]).contains("Unblocked after dropped prerequisite"));
        assert!(hive.db.get("select 1 from log where task_id=? and who='scheduler' and text like '%Draft outbound email%'", args!(lead_root)).is_some());
        assert_eq!(st_of(cascade_t), "dropped");
        assert_eq!(st_of(retired_wait), "waiting_on", "retired project agent must never be woken or auto-unblocked");
        assert_eq!(retired_wakes_before, retired_wakes_after, "retired project agent must never wake");
        assert!(!hive.is_agent_running(retired_aid));
        std::fs::remove_dir_all(&dir).ok();
    }
}

mod stuck_task_tests {
    use super::*;

    #[test]
    fn completed_tasks_heal_and_unblock_and_tick_unblocks_waiting_checklists() {
        let dir = std::env::temp_dir().join(format!("hive-sched-stuck-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
        let st_of = |id: i64| s(&hive.db.get("select status from tasks where id=?", args!(id)).unwrap()["status"]);
        let ts = now() - 60_000;
        let a_ext = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:s1','external','working','s1',0,?,?)", args!(ts, ts));
        let t_done_w = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Done work','q','working',?,'checklist','Verified',?,?,?)", args!(a_ext, ts, ts - 10_000, ts));
        let t_dep1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Dep 1','q','waiting_on',?,'checklist',?,?,?)", args!(a_ext, t_done_w, ts, ts));
        hive.external_idle(a_ext);
        assert_eq!((st_of(t_done_w).as_str(), st_of(t_dep1).as_str()), ("done", "open"));

        let aid2 = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('codex','codex:s2','worker','idle','s2',0,?,?)", args!(ts, ts));
        let t_idle_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,outcome_at,at,updated) values(0,'hive','Idle done','q','idle',?,'checklist','Shipped',?,?,?,?)", args!(aid2, ts + 2000, ts + 2000, ts, ts + 2000));
        let t_q_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,outcome_at,at,updated) values(0,'hive','Queued done','q','queued',?,'checklist','Shipped q',?,?,?,?)", args!(aid2, ts + 2000, ts + 2000, ts, ts + 2000));
        let t_dep2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Dep 2','q','waiting_on',?,'checklist',?,?,?)", args!(aid2, t_idle_d, ts, ts));
        hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'owner','Pre'),(?,?,0,?,'owner','Routed')", args!(aid2, t_idle_d, ts + 1000, aid2, t_idle_d, ts + 5000));
        let t_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,reviewed_at,at,updated) values(0,'hive','Root','q','idle',?,'direct','Old root',?,0,?,?)", args!(aid2, ts, ts - 5000, ts));
        let _newer_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Newer ck','q','open',?,'checklist',?,?)", args!(aid2, ts + 7000, ts + 7000));
        assert!(!hive.has_unanswered_owner_messages(t_idle_d, aid2));
        hive.reconcile_statuses();
        let r_root = hive.db.get("select status, reviewed_at, updated from tasks where id=?", args!(t_root)).unwrap();
        assert_eq!((st_of(t_idle_d).as_str(), st_of(t_q_d).as_str(), st_of(t_dep2).as_str(), s(&r_root["status"]).as_str()), ("done", "done", "open", "done"));
        assert!(r_root["reviewed_at"].as_i64().unwrap_or(0) >= r_root["updated"].as_i64().unwrap_or(0) && r_root["reviewed_at"].as_i64().unwrap_or(0) > 0);
        let t_comp_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Done ck','q','working',?,'checklist','Finished',?,?,?)", args!(aid2, ts, ts, ts));
        let t_live_ck = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Open ck','q','working',?,'checklist',?,?)", args!(aid2, ts, ts));
        hive.pause_orphaned_worker(aid2, t_root, "Stopped", "Resume");
        assert_eq!((st_of(t_comp_ck).as_str(), st_of(t_live_ck).as_str()), ("done", "idle"));

        let (now_ts, old) = (now(), now() - 9 * 86_400_000);
        let a_work = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:w','external','working','w',0,?,?)", args!(now_ts, now_ts));
        let a_idle = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','antigravity:i','external','idle','i',0,?,?)", args!(now_ts, now_ts));
        let a_stale = hive.db.run("insert into agents(kind,name,role,status,thread,task_id,at,updated) values('claude','claude:st','external','working','st',0,?,?)", args!(old, old));
        let dep_ok = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Prereq','q','done',?,'checklist','Done',?,?,?)", args!(a_work, now_ts, now_ts, now_ts));
        let wait_w = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'hive','W','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(a_work, dep_ok, now_ts, now_ts));
        let wait_i = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,progress,at,updated) values(0,'hive','I','q','waiting_on',?,'checklist',?,'Waiting',?,?)", args!(a_idle, dep_ok, now_ts, now_ts));
        let stale_d = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(0,'hive','Stale','q','working',?,'external','All done',?,?,?)", args!(a_stale, old, old, old));
        let future_q = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,resume_at,at,updated) values(0,'hive','Future retry','q','queued',?,'direct','Prev run',?,?,?,?)", args!(aid2, now_ts - 5000, now_ts + 600_000, now_ts, now_ts));
        let wait_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,depends_on,at,updated) values(0,'hive','Wait done','q','waiting_on',?,'checklist','Finished',?,?,?,?)", args!(a_idle, now_ts - 5000, dep_ok, now_ts, now_ts));
        let cyc_a = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(0,'hive','Cyc A','q','waiting_on',?,'checklist',?,?)", args!(a_work, now_ts, now_ts));
        let cyc_b = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(0,'hive','Cyc B','q','waiting_on',?,'checklist',?,?,?)", args!(a_work, cyc_a, now_ts, now_ts));
        hive.db.run("update tasks set depends_on=?, depends_on_json=? where id=?", args!(cyc_b, json!([cyc_b]).to_string(), cyc_a));
        hive.tick();
        assert_eq!((st_of(wait_w).as_str(), st_of(wait_i).as_str(), st_of(stale_d).as_str(), st_of(future_q).as_str(), st_of(wait_done).as_str(), st_of(cyc_b).as_str()), ("working", "open", "done", "queued", "done", "open"));
        std::fs::remove_dir_all(dir).ok();
    }
}
