use super::*;
use crate::{args, db::{now, Db}, hive::{Engine, Hive}};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[test]
fn takeover_approval_preserves_agent_model_and_effort_without_hardcoded_override() {
    let eng = Engine::Antigravity { cmd: String::new(), env: vec![] };
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, eng.clone(), String::new(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-helium-low", "gemini-helium-medium"]);
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','w1','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,provider,model,effort,at,updated) values(0,'hive','GUI step','Click button','[]','normal','working',?,'antigravity','gemini-4-neon','xhigh',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));

    let apr = create_approval(&hive, (tid, aid), ("mac_take_over", "take_over"), ("Need mouse", "5m", "tk-1"), ("", ""));
    decide_approval(&hive, &s(&apr["id"]), &json!({"action": "approve"})).unwrap();
    let row = hive.db.get("select model, effort from tasks where id=?", args!(tid)).unwrap();
    assert_eq!((s(&row["model"]).as_str(), s(&row["effort"]).as_str()), ("gemini-4-neon", "xhigh"));
    assert_eq!(hive.resolve_worker_selection(&eng, &s(&row["model"]), &s(&row["effort"])).unwrap(), ("gemini-4-neon-xhigh".into(), "xhigh".into()));

    let apr2 = create_approval(&hive, (tid, aid), ("mac_take_over", "take_over"), ("Need mouse again", "5m", "tk-2"), ("", ""));
    expire_takeover_approvals(&hive, aid);
    assert_eq!(s(&hive.db.get("select status from approvals where id=?", args!(s(&apr2["id"]))).unwrap()["status"]), "expired");
}

#[test]
fn approvals_persist_and_surface_project_folder_task_agent_and_purpose() {
    let dir = std::env::temp_dir().join(format!("hive-apr-ctx-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply,project) values(?,'mac','Alpha Lead','Deploy release',?,'direct','','alpha-app')", args!(ts, json!({"project": "alpha-app", "folder": "/Users/owner/alpha-app"}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Alpha Lead','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha-app','Rotate staging API key','Rotate key','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req_id, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    let call = |m: &str, p: &str, body: Vec<u8>| crate::api::handle(&hive, crate::http::Req { method: m.into(), path: p.into(), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body, peer: "127.0.0.1".into() });
    let post_res = call("POST", "/api/approvals", serde_json::to_vec(&json!({"tool": "mac_shell", "action": "destructive_shell", "summary": "Run cleanup", "detail": "rm -rf /Users/owner/beta-tool/old", "folder": "/Users/owner/beta-tool", "purpose": "Clear stale release cache"})).unwrap());
    assert_eq!(post_res.status, 200);
    let ext: Value = serde_json::from_slice(&post_res.body).unwrap();
    assert_eq!((s(&ext["project"]).as_str(), s(&ext["folder"]).as_str(), s(&ext["purpose"]).as_str()), ("beta-tool", "/Users/owner/beta-tool", "Clear stale release cache"));
    let int_id = s(&create_approval(&hive, (tid, aid), ("mac_shell", "one_way_door"), ("Launch staging VM", "oci compute instance launch --shape VM", "h-ctx-1"), ("", ""))["id"]);
    let list: Vec<Value> = serde_json::from_slice(&call("GET", "/api/approvals", vec![]).body).unwrap();
    let fi = list.iter().find(|a| s(&a["id"]) == int_id).unwrap();
    assert_eq!((s(&fi["project"]).as_str(), s(&fi["folder"]).as_str(), s(&fi["task_title"]).as_str(), s(&fi["agent_name"]).as_str(), s(&fi["purpose"]).as_str()), ("alpha-app", "/Users/owner/alpha-app", "Rotate staging API key", "Alpha Lead", "Rotate staging API key"));
    let st_aprs = serde_json::from_slice::<Value>(&call("GET", "/api/state", vec![]).body).unwrap()["approvals"].as_array().unwrap().clone();
    assert!(st_aprs.iter().any(|a| s(&a["id"]) == s(&ext["id"]) && s(&a["project"]) == "beta-tool" && s(&a["purpose"]) == "Clear stale release cache"));
    assert!(st_aprs.iter().any(|a| s(&a["id"]) == int_id && s(&a["project"]) == "alpha-app" && s(&a["folder"]) == "/Users/owner/alpha-app" && s(&a["task_title"]) == "Rotate staging API key" && s(&a["agent_name"]) == "Alpha Lead"));

    // 4. Free-text POST /api/tasks/:id/message keeps open structured clarification cards (options / fields / non_blocking) visible across /api/state AND /api/tasks/:id/outcome until explicitly answered.
    hive.db.run("update approvals set status='denied', decided_at=? where status='pending'", args!(ts));
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:clar-keep','idle',?,?)", args!(ts, ts));
    let clar_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Pick deploy target','pick target','[]','normal','needs',?,'external',?,?)", args!(ext_aid, ts, ts));
    save_clarification_with_fields(&hive, clar_tid, "Need target choice", "Which target?", &json!([{"label":"Staging","recommended":true},{"label":"Prod"}]), &json!([{"key":"region","label":"Region","type":"text"}]));
    assert!(!open_clarify_for(&hive, clar_tid).is_null());
    let msg_res = call("POST", &format!("/api/tasks/{clar_tid}/message"), serde_json::to_vec(&json!({"text": "Wait, also check memory limits first", "delivery": "desktop_ui"})).unwrap());
    assert_eq!(msg_res.status, 200);
    assert!(!open_clarify_for(&hive, clar_tid).is_null(), "free-text follow-up must keep structured clarification open");
    // Verify BOTH /api/state and /api/tasks/:id/outcome STILL return the full open clarify card while task is working on the follow-up!
    let st_after: Value = serde_json::from_slice(&call("GET", "/api/state", vec![]).body).unwrap();
    let st_clar_task = st_after["tasks"].as_array().unwrap().iter().find(|t| t["id"].as_i64() == Some(clar_tid)).unwrap();
    assert_eq!(s(&st_clar_task["status"]), "working");
    assert_eq!(s(&st_clar_task["clarify"]["question"]), "Which target?");
    assert_eq!(st_clar_task["clarify"]["fields"].as_array().map(Vec::len), Some(1));
    assert_eq!(st_clar_task["clarify"]["options"].as_array().map(Vec::len), Some(2));
    let out_after: Value = serde_json::from_slice(&call("GET", &format!("/api/tasks/{clar_tid}/outcome"), vec![]).body).unwrap();
    assert_eq!(s(&out_after["clarify"]["question"]), "Which target?");
    assert_eq!(out_after["clarify"]["fields"].as_array().map(Vec::len), Some(1));
    assert_eq!(out_after["clarify"]["options"].as_array().map(Vec::len), Some(2));
    // Legacy HTML decision banner must not auto-preselect option 0 before user clicks.
    let dv = crate::hive::catchup_view::render_decision_view(clar_tid, "Pick deploy target", "Need target choice", "Which target?", &out_after["clarify"], false);
    assert!(dv.contains("let sel=-1;") && !dv.contains("let sel=Math.max(0"));

    let fu_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha-app','Audit report','audit','[]','normal','done',?,'checklist',?,?)", args!(ext_aid, ts, ts));
    save_followup_clarification(&hive, fu_tid, "Optional follow-up", "Want me to optimize cache?", &json!([{"label":"Yes, optimize","recommended":true}]), &Value::Null);
    assert_eq!(call("POST", &format!("/api/tasks/{fu_tid}/message"), serde_json::to_vec(&json!({"text": "Thanks, noted", "delivery": "desktop_ui"})).unwrap()).status, 200);
    assert!(!open_clarify_for(&hive, fu_tid).is_null(), "free-text follow-up must keep non-blocking follow-up card open");
    let fu_out: Value = serde_json::from_slice(&call("GET", &format!("/api/tasks/{fu_tid}/outcome"), vec![]).body).unwrap();
    assert_eq!(s(&fu_out["follow_up"]["question"]), "Want me to optimize cache?");
    // Explicit clarify submission resolves the card across all surfaces.
    let clar_res = call("POST", &format!("/api/tasks/{clar_tid}/clarify"), serde_json::to_vec(&json!({"choice": "Staging", "delivery": "desktop_ui"})).unwrap());
    assert_eq!(clar_res.status, 200);
    assert!(open_clarify_for(&hive, clar_tid).is_null());
    let out_resolved: Value = serde_json::from_slice(&call("GET", &format!("/api/tasks/{clar_tid}/outcome"), vec![]).body).unwrap();
    assert!(out_resolved["clarify"].is_null());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn resolve_clarify_deduplicates_structured_answers_when_answer_echoes_fields() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w1','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Clarify inputs','clarify','[]','normal','needs',?,'direct',?,?)", args!(aid, ts, ts));
    save_clarification_with_fields(
        &hive,
        tid,
        "Need config",
        "Confirm these fields",
        &json!([]),
        &json!([
            {"id":"profiles","label":"Profile IDs","type":"text"},
            {"id":"scope","label":"Scope","type":"text"}
        ]),
    );
    let summary_echo = "- Profile IDs: 123, 456\n- Scope: Staging";
    let res = answer_clarification_with_delivery(&hive, tid, &json!({
        "answers": {"profiles": "123, 456", "scope": "Staging"},
        "answer": summary_echo,
        "choice": summary_echo
    }), true);
    assert!(res.is_ok(), "resolve_clarify failed: {res:?}");
    let row = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(tid)).unwrap();
    let text = s(&row["text"]);
    assert_eq!(text.matches("Profile IDs: 123, 456").count(), 1, "must not duplicate structured answers: {text}");
    assert_eq!(text.matches("Scope: Staging").count(), 1, "must not duplicate structured answers: {text}");

    // Custom "What to do instead" alternative bypasses preset options, records custom=true, and sends unmistakable wake copy.
    let alt_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo','Audit gaps','audit gaps','[]','normal','needs',?,'direct',?,?)", args!(aid, ts, ts));
    save_clarification_with_fields(&hive, alt_tid, "Found gaps", "What should I do next?", &json!([{"label":"Fix gaps now","recommended":true},{"label":"Not now — keep report"}]), &Value::Null);
    let alt_res = answer_clarification_with_delivery(&hive, alt_tid, &json!({"choice":"Add DATA_LINEAGE.md first, skip floor plans","answer":"Add DATA_LINEAGE.md first, skip floor plans","custom":true,"option_index":null}), true).unwrap();
    assert_eq!((alt_res["custom"].as_bool(), s(&alt_res["choice"]).as_str()), (Some(true), "Add DATA_LINEAGE.md first, skip floor plans"));
    let alt_log = s(&hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(alt_tid)).unwrap()["text"]);
    assert!(alt_log.contains("custom instruction — do this instead") && alt_log.contains("Add DATA_LINEAGE.md first"), "unexpected custom log: {alt_log}");
    let traj: Value = serde_json::from_str(&s(&hive.db.get("select data_json from objects where kind='clarification_trajectory' and scope=? order by id desc limit 1", args!(format!("task:{alt_tid}"))).unwrap()["data_json"])).unwrap();
    assert_eq!((traj["custom"].as_bool(), traj["recommended"].as_bool()), (Some(true), Some(false)));
}
