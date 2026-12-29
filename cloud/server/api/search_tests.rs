use crate::api::{handle, new_token, tests::{req, test_hive}};
use crate::args;
use serde_json::Value;
use std::sync::Arc;

fn get_search(hive: &Arc<crate::hive::Hive>, auth: &str, q: &[(&str, &str)]) -> Value {
    let res = handle(hive, req("GET", "/api/search", q, &[("authorization", auth)], &[], "127.0.0.1"));
    assert_eq!(res.status, 200, "GET /api/search failed: {}", String::from_utf8_lossy(&res.body));
    serde_json::from_slice(&res.body).unwrap()
}

#[test]
fn search_requires_auth_and_handles_empty_query() {
    let (hive, dir) = test_hive("search-auth", true);
    assert_eq!(handle(&hive, req("GET", "/api/search", &[("q", "encryption")], &[], &[], "127.0.0.1")).status, 401);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    assert_eq!(get_search(&hive, &auth, &[("q", "   ")])["results"].as_array().unwrap().len(), 0);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn search_finds_prompts_historical_tasks_outcomes_revisions_rules_and_knowledge() {
    let (hive, dir) = test_hive("search-full", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run("insert into projects(slug,title,path,updated) values('alpha-vault','Alpha Vault','/Users/you/alpha-vault',100),('beta-notes','Beta Notes','/Users/you/beta-notes',100)", &[]);

    // Insert 30 completed tasks (past the dashboard ~15 cap); #101 matches only in outcome.
    for i in 101..=130 {
        let title = match i { 101 => "Archive sealed notes", 102 => "Build timelock encryption prototype", _ => "Routine cleanup task" };
        let out = match i {
            101 => "Implemented **drand Quicknet timelock encryption** so payloads unlock automatically after the deadline.",
            102 => "Verified drand beacon round derivation and timelock encryption tests.",
            _ => "Completed routine housekeeping.",
        };
        hive.db.run("insert into tasks(id,project,title,quote,status,mode,outcome,at,updated) values(?,?,?,?,'done','worker',?,?,?)", args!(i, "alpha-vault", title, "", out, i * 1000, i * 1000));
    }
    // Dropped & subagent tasks must never appear.
    hive.db.run("insert into tasks(id,project,title,status,mode,outcome,at,updated) values(201,'alpha-vault','Timed encryption dropped','dropped','worker','drand timelock encryption',900000,900000),(202,'alpha-vault','Timed encryption subagent','done','subagent','drand timelock encryption',900000,900000)", &[]);
    // Historical outcome revision match on #150 whose current outcome no longer mentions the term.
    hive.db.run("insert into tasks(id,project,title,status,mode,outcome,at,updated) values(150,'alpha-vault','Key rotation notes','done','worker','Finalized rotation schedule.',150000,150000)", &[]);
    hive.db.run("insert into task_outcome_revisions(id,task_id,at,status,outcome) values(1,150,149000,'done','Initial draft used drand timelock encryption for escrow.')", &[]);
    // Duplicate owner prompt across `requests` and `log` within same minute must deduplicate into one result.
    hive.db.run("insert into requests(id,at,node,agent,text,context,status,reply,project) values(10,1700000010000,'mac','','Can we add timed encryption using drand?','{}','direct','','alpha-vault')", &[]);
    hive.db.run("insert into log(id,at,agent_id,task_id,request_id,who,text) values(50,1700000015000,0,102,10,'owner','Can we add timed encryption using drand?')", &[]);
    hive.db.run("insert into log(id,at,agent_id,task_id,request_id,who,text) values(51,1700000200000,0,101,0,'owner_queued','Document the drand timelock encryption recovery flow')", &[]);
    hive.db.run("insert into rules(id,text,scope,at,active) values(7,'Always verify timelock encryption round numbers before sealing.','project:alpha-vault',1700000000000,1)", &[]);
    hive.db.run("insert into memory(id,tier,key,title,value,updated) values(9,'playbook','drand-quicknet','Quicknet Timelock','Uses drand Quicknet timelock encryption on 3s rounds.',1700000000000)", &[]);

    let body = get_search(&hive, &auth, &[("q", "timed encryption"), ("limit", "40")]);
    let results = body["results"].as_array().unwrap();

    let prompts: Vec<&Value> = results.iter().filter(|r| r["kind"] == "prompt").collect();
    assert_eq!(prompts.len(), 2, "expected 2 deduplicated prompts, got {prompts:?}");
    assert!(prompts.iter().any(|p| p["id"] == "req:10" && p["task_id"] == 102));
    assert!(prompts.iter().any(|p| p["id"] == "log:51" && p["task_id"] == 101));

    let t101 = results.iter().find(|r| r["id"] == "task:101").expect("historical task:101 must match");
    assert_eq!((t101["kind"].as_str(), t101["matched_in"].as_str(), t101["project"].as_str()), (Some("outcome"), Some("outcome"), Some("alpha-vault")));
    assert!(t101["snippet"].as_str().unwrap().contains("timelock encryption"));

    assert_eq!(results.iter().filter(|r| r["task_id"] == 102 && r["kind"] != "prompt").count(), 1);
    assert_eq!(results.iter().find(|r| r["id"] == "task:102").unwrap()["matched_in"], "title+outcome");

    let t150 = results.iter().find(|r| r["id"] == "task:150").expect("revision task:150 must match");
    assert_eq!(t150["kind"], "outcome");
    assert!(t150["snippet"].as_str().unwrap().contains("timelock encryption"));

    assert!(!results.iter().any(|r| r["id"] == "task:201" || r["id"] == "task:202"));
    assert!(results.iter().any(|r| r["kind"] == "rule" && r["id"] == "rule:7"));
    assert!(results.iter().any(|r| r["kind"] == "knowledge" && r["id"] == "mem:9"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn search_stemming_avoids_midword_false_positives_and_ranks_exact_and_active_project() {
    let (hive, dir) = test_hive("search-rank", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run("insert into projects(slug,title,updated) values('alpha-vault','Alpha Vault',100),('beta-notes','Beta Notes',100)", &[]);
    hive.db.run(
        "insert into tasks(id,project,title,status,mode,outcome,at,updated) values\
         (301,'alpha-vault','Centimeter encryption spec','done','worker','Uses centimeter grid encryption',5000,5000),\
         (302,'beta-notes','Timed encryption checklist','done','worker','Exact timed encryption notes',4000,4000),\
         (303,'alpha-vault','Timed encryption checklist','done','worker','Exact timed encryption notes',4000,4000),\
         (304,'alpha-vault','Timelock encryption checklist','done','worker','Stemmed timelock encryption notes',6000,6000)",
        &[],
    );

    let body = get_search(&hive, &auth, &[("q", "timed encryption"), ("project", "alpha-vault")]);
    let ids: Vec<&str> = body["results"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert!(!ids.contains(&"task:301"), "mid-word stem false positive leaked: {ids:?}");
    assert_eq!(ids, vec!["task:303", "task:302", "task:304"]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn search_blends_cached_semantic_hits_behind_lexical_matches() {
    let (hive, dir) = test_hive("search-sem", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run(
        "insert into tasks(id,project,title,status,mode,outcome,at,updated) values\
         (401,'alpha-vault','Exact drand cipher','done','worker','Exact drand cipher implementation',1000,1000),\
         (402,'alpha-vault','Drand beacon seal','done','worker','Uses drand Quicknet round sealing',2000,2000)",
        &[],
    );
    crate::db::embeddings::index_task_summary(&hive.db, 402, "alpha-vault", "done", "Drand beacon seal", "", "Uses drand Quicknet round sealing");

    let body = get_search(&hive, &auth, &[("q", "drand quicknet cipher")]);
    let results = body["results"].as_array().unwrap();
    let sem = results.iter().find(|r| r["id"] == "task:402").expect("expected semantic hit for task:402");
    assert_eq!(sem["matched_in"], "semantic");
    std::fs::remove_dir_all(dir).ok();
}
