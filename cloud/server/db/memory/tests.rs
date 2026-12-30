use super::*;

#[test]
fn blocks_secrets_and_payment_cards() {
    assert!(looks_like_secret("password", "x") && looks_like_secret("wifi_passcode", "1234") && looks_like_secret("token", "sk-abcdefghijklmnopqrstuvwxyz1234") && looks_like_secret("note", "my card is 4111 1111 1111 1111") && looks_like_secret("note", "amex 3782-822463-10005") && looks_like_secret("note", "mc 5555-5555-5555-4444"));
    assert!(!looks_like_secret("phone", "555-0199") && !looks_like_secret("home_address", "123 Main St, Example City ST 10001") && !looks_like_secret("meta", r#"{"recorded_at":1797346375009}"#) && !looks_like_secret("note", "https://www.linkedin.com/feed/update/urn:li:activity:1000000000000000001/"));
}

#[test]
fn fts_search_across_all_kinds_and_stale_playbook_suppression() {
    let db = Db::open(":memory:");
    save_profile(&db, "home_address", "123 Oak St, Example City").unwrap();
    assert!(save_profile(&db, "api_key", "sk-abcdefghijklmnopqrstuvwxyz1234").is_err());
    assert_eq!(
        save_contact(
            &db,
            &json!({"name":"Alex Chen","relation":"advisor","email":"alex@example.edu","org":"Example University"})
        )
        .unwrap()["relation"],
        "advisor"
    );
    assert!(save_playbook(
        &db,
        &json!({"host":"lms.example.edu","title":"Submit","steps":"click [data-hive=4]"})
    )
    .is_err());
    let p = save_playbook(&db, &json!({"host":"https://www.lms.example.edu/courses","title":"Check assignments","steps":"Open /courses then Upcoming","selectors":"a[href*='/assignments']"})).unwrap();
    let pid = p["id"].as_i64().unwrap();
    assert_eq!(p["host"], "lms.example.edu");
    let hits = search(&db, "Example", "", 10);
    assert!(
        hits.iter().any(|h| h["tier"] == "profile" && h["key"] == "home_address")
            && hits.iter().any(|h| h["tier"] == "contact" && h["name"] == "Alex Chen")
    );
    assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 1);
    assert_eq!(playbooks_for_host(&db, "https://sub.lms.example.edu/x").len(), 1);
    report_playbook(&db, pid, false).unwrap();
    assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 1);
    report_playbook(&db, pid, false).unwrap();
    assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 0);
    assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 0);
    report_playbook(&db, pid, true).unwrap();
    assert_eq!(playbooks_for_host(&db, "lms.example.edu").len(), 1);
    assert_eq!(search(&db, "assignments lms", "playbook", 10).len(), 1);
    db.run("update memory set value='999 Oak Rd, Example City' where tier='profile' and key='home_address'", &[]);
    sync_fts(&db);
    assert!(search(&db, "999 Oak", "profile", 5).iter().any(|h| h["key"] == "home_address"));
}

#[test]
fn captures_and_backfills_data_provenance_origins() {
    let db = Db::open(":memory:");
    let ts = now();
    let tid = db.run("insert into tasks(request_id,project,title,quote,nodes,status,at,updated) values(0,'demo','Learn About Me — Personal Audit','Inspect ~/demo_app and contacts','[\"vm\"]','working',?,?)", args!(ts, ts));
    db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,?,0,'agent','Checked ~/demo_app README and saved profile')", args!(ts, tid));
    exec(&db, &json!({"action":"save_profile","key":"app_goal","value":"High quality compression","source":"Mac ~/demo_app README","context":"Verified from README","_origin_task_id":tid})).unwrap();
    let got = exec(&db, &json!({"action":"get","tier":"profile","key":"app_goal"})).unwrap();
    assert_eq!((got["profile"][0]["origin"]["task_id"].as_i64(), got["profile"][0]["origin"]["source"].as_str(), got["profile"][0]["origin"]["session_title"].as_str()), (Some(tid), Some("Mac ~/demo_app README"), Some("Learn About Me — Personal Audit")));
    db.run("insert into memory(tier,key,value,meta,updated) values('profile','legacy_note','Works on app. Source: Mac ~/demo_app README.','{}',?)", args!(ts));
    db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('calendar_sync','apple','open','Apple Calendar','{}',?,?)", args!(ts, ts));
    let res = backfill_origins(&db);
    assert!(res["memory_updated"].as_i64().unwrap_or(0) >= 1 && res["objects_updated"].as_i64().unwrap_or(0) >= 1);
    let leg = exec(&db, &json!({"action":"get","tier":"profile","key":"legacy_note"})).unwrap();
    assert_eq!((leg["profile"][0]["origin"]["task_id"].as_i64(), leg["profile"][0]["origin"]["source"].as_str()), (Some(tid), Some("Project: demo")));
    let obj_d: Value = serde_json::from_str(&s(&db.get("select data_json from objects where kind='calendar_sync'", &[]).unwrap()["data_json"])).unwrap();
    assert_eq!(obj_d["_origin"]["source"].as_str(), Some("Apple Calendar & Reminders"));
}

#[test]
fn normalizes_freeform_categories_separates_exposures_from_acks_and_restores_archives() {
    assert_eq!(normalize_category("environment"), "environment");
    assert_eq!(normalize_category("Custom Tag"), "custom_tag");
    assert_eq!(normalize_category(""), "general");
    let db = Db::open(":memory:");
    exec(&db, &json!({"action":"save_profile","key":"approval_style","value":"Show exact recipient before outbound approval","category":"operating_style"})).unwrap();
    let row = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
    let mid = row["id"].as_i64().unwrap();
    assert_eq!((row["category"].as_str(), row["exposures"].as_i64(), row["acks"].as_i64()), (Some("operating_style"), Some(0), Some(0)));
    record_exposures(&db, &[mid, mid, mid]);
    let after_exp = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
    assert_eq!((after_exp["exposures"].as_i64(), after_exp["acks"].as_i64()), (Some(3), Some(0)));
    let idx_req = db.run("insert into requests(at,node,agent,text,context,status) values(1,'continuous','','sync','{\"personal_audit_mode\":\"sync\"}','direct')", &[]);
    let idx_tid = db.run("insert into tasks(request_id,title,status,at,updated) values(?,'Index My Life (Incremental Sync)','working',1,1)", args!(idx_req));
    let wrk_tid = db.run("insert into tasks(request_id,title,status,at,updated) values(0,'Book flight','working',1,1)", &[]);
    let sa = exec(&db, &json!({"action":"ack","ids":[mid],"helpful":true,"_origin_task_id":idx_tid})).unwrap();
    assert_eq!((&sa["ok"], &sa["acknowledged"], &sa["self_ack_ignored"], exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0]["acks"].as_i64()), (&json!(true), &json!(0), &json!(true), Some(0)));
    assert_eq!(exec(&db, &json!({"action":"ack","ids":[mid],"helpful":true,"_origin_task_id":wrk_tid})).unwrap()["acknowledged"], json!(1));
    let after_ack = exec(&db, &json!({"action":"get","tier":"profile","key":"approval_style"})).unwrap()["profile"][0].clone();
    assert_eq!((after_ack["exposures"].as_i64(), after_ack["acks"].as_i64()), (Some(3), Some(1)));
    assert!(after_ack["utility"].as_f64().unwrap() > after_exp["utility"].as_f64().unwrap());
    exec(&db, &json!({"action":"archive","id":mid,"reason":"duplicate"})).unwrap();
    assert!(search(&db, "recipient approval", "profile", 5).is_empty());
    exec(&db, &json!({"action":"restore","id":mid})).unwrap();
    assert_eq!(search(&db, "recipient approval", "profile", 5).len(), 1);
    update_entry(&db, mid, &json!({"hidden": true})).unwrap();
    assert!(search(&db, "recipient approval", "profile", 5).is_empty());
}
