use super::*;
use crate::{db::Db, hive::Engine};

pub(super) fn mk(tag: &str) -> (Arc<Hive>, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("hive-sync-{tag}-{}", now()));
    std::fs::create_dir_all(&dir).unwrap();
    let h = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
    let tok = "sync-tok-123";
    h.db.run("insert into tokens(hash, node, at) values(?,?,?)", args!(crate::api::hash(tok), "test", now()));
    (h, tok.into(), dir)
}

pub(super) fn call(h: &Arc<Hive>, tok: &str, m: &str, p: &str, qs: &[(&str, &str)], b: Option<Value>) -> (u16, Value) {
    let r = crate::api::handle(h, Req {
        method: m.into(),
        path: p.into(),
        query: qs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        headers: [("host".into(), "127.0.0.1:8800".into()), ("authorization".into(), format!("Bearer {tok}"))].into_iter().collect(),
        body: b.map(|v| v.to_string().into_bytes()).unwrap_or_default(),
        peer: "127.0.0.1".into(),
    });
    (r.status, serde_json::from_slice(&r.body).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&r.body)})))
}

#[test]
fn seamless_continuation_and_wait_inbox_never_collide_while_competing_cli_conflicts_and_requeues() {
    let (hive, tok, dir) = mk("lease");
    let tid = hive.add_task(0, &json!({"title":"Live sync","quote":"q","mode":"external","agent":"antigravity:c307d1d0-parent","project":"hive"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
    hive.external_idle(aid);
    // Bare wait-inbox heartbeat FIRST, then Desktop Seamless Continuation -> adopts lease, NO conflict!
    let (s0, r0) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("peek", "1")], None);
    assert_eq!((s0, r0.get("coordinator_conflict"), r0["active_coordinator"].as_str()), (200, None, Some("c307d1d0-parent")));
    let (s1, r1) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "4c7ad3f4-cont"), ("primary", "1"), ("kind", "desktop"), ("continuation", "1"), ("provider", "antigravity"), ("peek", "1")], None);
    assert_eq!((s1, r1.get("coordinator_conflict"), r1["active_coordinator"].as_str(), hive.db.get("select thread from agents where id=?", args!(aid)).unwrap()["thread"].as_str()), (200, None, Some("4c7ad3f4-cont"), Some("4c7ad3f4-cont")));
    // Follow-up bare wait-inbox heartbeat & MCP /api/tasks call -> NO conflict, holder stays 4c7ad3f4-cont!
    let (_, r2) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("peek", "1")], None);
    let (_, tv) = call(&hive, &tok, "GET", "/api/tasks", &[("session", "c307d1d0-parent")], None);
    assert_eq!((r2.get("coordinator_conflict"), r2["active_coordinator"].as_str(), tv[0]["active_coordinator"].as_str(), tv[0]["coordinator_kind"].as_str()), (None, Some("4c7ad3f4-cont"), Some("4c7ad3f4-cont"), Some("desktop")));
    // Competing headless CLI (`cli-xyz`, primary=0, kind=cli) MUST conflict AND zero-swallow requeue seen=1 -> seen=0!
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: keep desktop',1)", args!(now(), aid, tid));
    hive.last_cli_wake_msgs.lock().unwrap().insert(aid, (now(), vec![mid]));
    let (_, rc) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "cli-xyz"), ("primary", "0"), ("kind", "cli"), ("provider", "antigravity")], None);
    assert_eq!((rc["coordinator_conflict"].as_bool(), rc["active_coordinator"].as_str(), rc["messages"].as_array().unwrap().len(), hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"].as_i64()), (Some(true), Some("4c7ad3f4-cont"), 0, Some(0)));
    // Direct Desktop Seamless Continuation takeover from active parent Desktop session -> NO conflict; unrelated Desktop -> CONFLICT!
    clear_lease_hard(&hive, aid);
    let (_, ro) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "c307d1d0-parent"), ("primary", "1"), ("kind", "desktop"), ("provider", "antigravity")], None);
    let (_, rn) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "4c7ad3f4-cont"), ("primary", "1"), ("kind", "desktop"), ("continuation", "1"), ("provider", "antigravity")], None);
    let (_, rx) = call(&hive, &tok, "GET", "/api/inbox", &[("session", "c307d1d0-parent"), ("runtime", "other-desk-9"), ("primary", "1"), ("kind", "desktop"), ("provider", "antigravity")], None);
    assert_eq!((ro["active_coordinator"].as_str(), rn.get("coordinator_conflict"), rn["active_coordinator"].as_str(), rx["coordinator_conflict"].as_bool()), (Some("c307d1d0-parent"), None, Some("4c7ad3f4-cont"), Some(true)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn two_way_session_transfer_preserves_agent_tasks_outcomes_logs_and_clears_leases() {
    let (hive, tok, dir) = mk("transfer");
    let repo = dir.join("my-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let folder = crate::db::canonical_folder(&repo.to_string_lossy());
    let sid = "c307d1d0-1111-4222-8333-444455556666";
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,?,?,?,'external','')", args!(now(), "mac", format!("antigravity:{sid}"), "Ship sync", json!({"folder": folder, "project": "my-repo"}).to_string()));
    let t1 = hive.add_task(req_id, &json!({"title":"Fix lease bug","quote":"Fix lease","mode":"external","agent":format!("antigravity:{sid}"),"project":"my-repo"}));
    let t2 = hive.add_task(req_id, &json!({"title":"Add transfer API","quote":"Add transfer","mode":"external","agent":format!("antigravity:{sid}"),"project":"my-repo"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(t1)).unwrap()["agent_id"].as_i64().unwrap();
    hive.end_task(t1, &json!({"done": true, "outcome": "Verified lease fix."})).unwrap();
    hive.log(aid, t2, req_id, "owner", "Transfer this into Hive.");
    let umid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: finish tests',0)", args!(now(), aid, t2));
    let _ = call(&hive, &tok, "GET", "/api/inbox", &[("session", sid), ("runtime", sid), ("primary", "1"), ("kind", "desktop"), ("peek", "1")], None);
    assert!(hive.active_coordinator(aid).is_some());
    // 1. External -> Hive: preserves exact agent_id, name, folder, ALL tasks/outcomes/logs, clears lease, runs natively in Hive!
    let (sh, rh) = call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "hive"})));
    assert_eq!((sh, rh["ok"].as_bool(), rh["agent_id"].as_i64(), rh["role"].as_str(), rh["name"].as_str(), rh["folder"].as_str(), rh["tasks_preserved"].as_i64(), rh["resumed"].as_bool()), (200, Some(true), Some(aid), Some("worker"), Some(&format!("antigravity:{sid}") as &str), Some(folder.as_str()), Some(2), Some(true)));
    assert!(hive.active_coordinator(aid).is_none() && hive.db.get("select seen from messages where id=?", args!(umid)).unwrap()["seen"].as_i64() == Some(1) && rh["handoff_summary"].as_str().unwrap().contains("Verified lease fix.") && rh["handoff_summary"].as_str().unwrap().contains("finish tests"));
    let (ag_h, t1_r, t2_r) = (hive.db.get("select role, kind, name from agents where id=?", args!(aid)).unwrap(), hive.db.get("select agent_id, status, outcome, mode from tasks where id=?", args!(t1)).unwrap(), hive.db.get("select agent_id, mode from tasks where id=?", args!(t2)).unwrap());
    assert_eq!((ag_h["role"].as_str(), t1_r["agent_id"].as_i64(), t1_r["outcome"].as_str(), t1_r["mode"].as_str(), t2_r["mode"].as_str()), (Some("worker"), Some(aid), Some("Verified lease fix."), Some("checklist"), Some("direct")));
    assert_ne!(ag_h["kind"].as_str(), Some("claude"));
    assert_eq!(call(&hive, &tok, "POST", &format!("/api/tasks/{t2}/message"), &[], Some(json!({"text": "Run cargo test now"}))).0, 200);
    assert!(hive.db.get("select 1 from log where agent_id=? and who='model input' and instr(text,'Run cargo test now')>0", args!(aid)).is_some() && hive.db.get("select 1 from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).is_none());
    assert_eq!(call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "hive"}))).1["already"].as_bool(), Some(true));
    // 2. Hive -> External (round-trip to Claude): preserves exact agent_id, UUID, tasks, logs; returns resume_prompt + cli_command!
    let (se, re) = call(&hive, &tok, "POST", &format!("/api/sessions/{t2}/transfer"), &[], Some(json!({"target": "external", "harness": "claude"})));
    assert_eq!((se, re["ok"].as_bool(), re["agent_id"].as_i64(), re["role"].as_str(), re["session"].as_str(), re["name"].as_str(), re["tasks_preserved"].as_i64()), (200, Some(true), Some(aid), Some("external"), Some(sid), Some(&format!("claude:{sid}") as &str), Some(2)));
    assert!(re["resume_prompt"].as_str().unwrap().contains(sid) && re["resume_prompt"].as_str().unwrap().contains(&folder) && re["cli_command"].as_str().unwrap().contains(&format!("HIVE_SESSION_OVERRIDE='claude:{sid}'")) && ops::resolve_session_agent(&hive, sid).map(|(a, _)| a) == Some(aid));
    assert_eq!(call(&hive, &tok, "GET", "/api/tasks", &[("session", sid)], None).1.as_array().unwrap().len(), 2);
    // 3. Hive-native session (no prior external UUID) -> External Antigravity mints valid 36-char UUID + validation errors!
    let ntid = hive.start_direct_session(&json!({"prompt": "Build UI", "folder": folder, "node": "mac"})).unwrap()["id"].as_i64().unwrap();
    let (sne, rne) = call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"direction": "to_external", "harness": "antigravity"})));
    assert!(sne == 200 && rne["session"].as_str().unwrap().len() == 36 && rne["cli_command"].as_str().unwrap().contains("agy") && rne["message"].as_str().is_some_and(|m| !m.is_empty()) && ops::resolve_session_agent(&hive, rne["session"].as_str().unwrap()).is_some());
    assert_eq!((call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"target": "mars"}))).0, call(&hive, &tok, "POST", &format!("/api/sessions/{ntid}/transfer"), &[], Some(json!({"target": "external", "harness": "bogus"}))).0, call(&hive, &tok, "POST", "/api/sessions/999999/transfer", &[], Some(json!({"target": "hive"}))).0), (400, 400, 404));
    std::fs::remove_dir_all(dir).ok();
}
