use super::{followup::uniform_followup_id, format_owner_device_clock_at};
use crate::{args, hive::{Engine, Hive}};
use serde_json::json;

mod owner_tz_tests {
    use super::*;

    #[test]
    fn owner_timezone_sync_clock_injection_and_compiled_utc_gate_respect_d019_purity() {
        let dir = std::env::temp_dir().join(format!("hive-tz-test-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(crate::db::Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        assert_eq!((format_owner_device_clock_at("America/Chicago", -360, 1_798_547_400_000), format_owner_device_clock_at("America/Chicago", -360, 1_709_255_700_000), format_owner_device_clock_at("Asia/Kolkata", 330, 1_798_574_400_000)), ("Owner device time: 2026-12-29 06:30 UTC-6 (America/Chicago)".into(), "Owner device time: 2024-02-29 19:15 UTC-6 (America/Chicago)".into(), "Owner device time: 2026-12-30 01:30 UTC+5:30 (Asia/Kolkata)".into()));
        assert!(!hive.sync_owner_timezone(Some("America/Chicago; bad"), Some("-360")) && !hive.sync_owner_timezone(Some("America/Chicago"), Some("999")) && hive.owner_timezone_info().is_none() && hive.sync_owner_timezone(Some("America/Chicago"), Some("-360")));
        let (ver1, upd1) = (hive.state_ver(), hive.db.get("select updated from objects where kind='hive_config' and scope='owner_tz'", &[]).unwrap()["updated"].as_i64().unwrap());
        assert_eq!((hive.owner_timezone_info(), hive.sync_owner_timezone(Some("America/Chicago"), Some("-360")), hive.state_ver()), (Some(("America/Chicago".into(), -360, "America/Chicago (UTC-6)".into())), false, ver1));
        assert_eq!(hive.db.get("select updated from objects where kind='hive_config' and scope='owner_tz'", &[]).unwrap()["updated"].as_i64().unwrap(), upd1);
        let req = hive.db.run("insert into requests(text,node,context,status,at) values('Check status','mac','{}','done',1)", &[]);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',1,1)", &[]);
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Check status','Check status','working',?,'checklist',1,1)", args!(req, aid));
        let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        let fup = hive.with_followup_rules(&trow, "", "Message from owner: What time did the run finish?");
        assert!(hive.instructions(&trow).contains("UTC-6 (America/Chicago)") && fup.contains("[Owner device time:") && crate::hive::gates::is_owner_followup_turn(&fup) && crate::hive::gates::extract_substantive_owner_prompt(&fup, true) == Some("What time did the run finish?".into()));
        // Default-on local-timezone enforcement when synced offset != 0 (no explicit rule needed).
        assert!(hive.check_raw_utc_rule("No change since 10:09 UTC.").unwrap_err().contains("America/Chicago (UTC-6)"));
        assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": "No change since 10:09 UTC."})).unwrap_err().0, "raw utc timestamp");
        assert!(hive.check_deferred_work_tracked(aid, tid, "No change since 10:09 UTC.").unwrap_err().contains("America/Chicago (UTC-6)") && hive.prepare_pause_outcome(tid, "", "Last ping at 10:09 UTC.", "Retry?", false).unwrap_err().contains("America/Chicago (UTC-6)") && hive.check_raw_utc_rule("No change since 4:09 AM CST.").is_ok());
        // Settings opt-out disables default-on enforcement when no explicit compiled rule is active.
        crate::hive::settings_catalog::set_local_timezone_timestamps(&hive, false).unwrap();
        assert!(hive.check_raw_utc_rule("No change since 10:09 UTC.").is_ok());
        // An explicit compiled rule still enforces even when the default setting is opted out.
        let utc_rule = "Never report timestamps, timelines, or ETAs in UTC; always display times in the local timezone of the device the owner is currently accessing from.";
        hive.db.run("insert into rules(text,quote,scope,active,at) values(?,?,?,1,1)", args!(utc_rule, utc_rule, ""));
        assert_eq!(hive.check_completion_gates(aid, tid, &json!({"done": true, "outcome": "No change since 10:09 UTC."})).unwrap_err().0, "raw utc timestamp");
        assert!(hive.check_raw_utc_rule("No change since 4:09 AM CST.").is_ok());
        crate::hive::settings_catalog::set_local_timezone_timestamps(&hive, true).unwrap();
        assert!(hive.sync_owner_timezone(Some("Europe/London"), Some("0")) && hive.state_ver() > ver1 && hive.check_raw_utc_rule("No change since 10:09 UTC.").is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }
}

mod followup_thread_tests {
    use super::*;

    #[test]
    fn tasks_agent_thread_index_and_multihop_subversion_threads() {
        let hive = Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let idx = hive.db.get("select name from sqlite_master where type='index' and name='tasks_agent_thread'", &[]);
        assert!(idx.is_some(), "tasks_agent_thread(agent_id, thread_root_id, id) index must exist");
        assert_eq!((uniform_followup_id(&[]), uniform_followup_id(&[10]), uniform_followup_id(&[10, 10]), uniform_followup_id(&[10, 0]), uniform_followup_id(&[10, 20])), (0, 10, 10, 0, 0));

        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','hive','idle',1,1)", &[]);
        let other_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','other','idle',1,1)", &[]);
        let root_id = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,at,updated) values(1,'hive','Calm Rail mockup v3','q','done',?,'checklist','Rendered dark sidebar layout cleanly',1,1)", args!(aid));
        let _other_root = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(2,'other','Other app v3','q','done',?,'checklist',1,1)", args!(other_aid));
        // Only explicit `> Follow up on “<Title>”` / `> Follow up on "<Title>"` matches; prose, blockquotes, and version tags return 0.
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on “Calm Rail mockup v3”\n\nPolish spacing"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on \"Calm Rail mockup v3\"\n\nPolish spacing"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Follow up on “Calm Rail mockup...”\n\nPolish"), root_id);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "v3.1 Float unread items\nowner quote"), 0);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "Can we follow up on Calm Rail mockup v3?"), 0);
        assert_eq!(hive.resolve_followup_task_id(1, aid, "> Rendered dark sidebar layout cleanly\n\nMake another page"), 0);

        let hop1 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,follows_up_id,thread_root_id,at,updated) values(1,'hive','v3.1 step','q','done',?,'checklist',?,0,2,2)", args!(aid, root_id));
        let hop2 = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,follows_up_id,thread_root_id,at,updated) values(1,'hive','v3.2 step','q','done',?,'checklist',?,?,3,3)", args!(aid, hop1, hop1));
        assert_eq!(hive.resolve_thread_root_id(0), 0);
        assert_eq!(hive.resolve_thread_root_id(root_id), root_id);
        assert_eq!(hive.resolve_thread_root_id(hop1), hop1, "1-hop follow-up on hop1 must group under hop1, not walk back to root_id");
        assert_eq!(hive.resolve_thread_root_id(hop2), hop2, "1-hop follow-up on hop2 must group strictly under hop2");
    }
}
