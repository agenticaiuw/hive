use super::*;

fn test_hive(tag: &str, mem: bool) -> (Arc<Hive>, std::path::PathBuf) {
    let state = std::env::temp_dir().join(format!("hive-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&state).unwrap();
    let db = if mem { crate::db::Db::open(":memory:") } else { crate::db::Db::open(&state.join("hive.db").to_string_lossy()) };
    (Hive::new(db, state.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into()), state)
}

fn req(method: &str, path: &str, query: &[(&str, &str)], headers: &[(&str, &str)], body: &[u8], peer: &str) -> Req {
    Req {
        method: method.into(), path: path.into(),
        query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body: body.to_vec(), peer: peer.into(),
    }
}

#[test]
fn session_history_keeps_completed_tasks_beyond_120() {
    let (hive, state) = test_hive("session-history", true);
    hive.db.run("insert into agents(id,kind,name) values(1,'codex','codex:long')", &[]);
    hive.db.run("with recursive n(i) as (values(1) union all select i+1 from n where i<125) insert into tasks(id,agent_id,title,status) select i,1,'Task '||i,case when i<=110 then 'done' else 'open' end from n", &[]);
    let all = ops::session_tasks(&hive, "long", false);
    assert_eq!(all.len(), 125);
    assert_eq!(all.last().unwrap()["id"], 1);
    assert_eq!(ops::session_tasks(&hive, "long", true).len(), 15);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn antigravity_picker_and_account_defaults_use_the_same_catalog() {
    let (hive, state) = test_hive("antigravity-defaults", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let status = json!({"accounts":[{"id":"antigravity", "default_model":"gemini-4-neon", "default_effort":"medium"}]});
    for (models, picker, model, effort) in [
        (vec!["gemini-helium-medium", "gemini-4-hydrogen-low"], json!(["gemini-helium", "gemini-4-hydrogen"]), "gemini-helium", "medium"),
        (vec!["gemini-4-hydrogen-low"], json!(["gemini-4-hydrogen"]), "gemini-4-hydrogen", "low"),
        (vec![], json!([]), "", ""),
    ] {
        hive.seed_agy_models(&models);
        let res = handle(&hive, req("GET", "/api/models", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(res.status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&res.body).unwrap()["antigravity"], picker);
        let account = &with_account_defaults(&hive, status.clone())["accounts"][0];
        assert_eq!(account["default_model"], model);
        assert_eq!(account["default_effort"], effort);
    }
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn popup_task_view_returns_only_the_latest_visible_excerpt() {
    let (hive, state) = test_hive("popup-task-view", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run("insert into tasks(id,title,status,agent_id) values(1,'Fixture','working',1), (2,'Other','open',null)", &[]);
    hive.db.run("insert into agents(id,task_id,status) values(1,1,'idle')", &[]);
    let get = |path: &str, query: &[(&str, &str)]| {
        handle(&hive, req("GET", path, query, &[("authorization", &auth)], &[], "127.0.0.1"))
    };
    let popup = [("view", "popup")];
    let card = || serde_json::from_slice::<Value>(&get("/api/tasks/1", &popup).body).unwrap();
    assert_eq!(card(), json!({"task":{"id":1,"title":"Fixture","status":"idle"},"latest":null}));
    assert_eq!(get("/api/tasks/9", &popup).status, 404);

    hive.log(1, 1, 0, "agent", "Visible reply\n{\"done\":true,\"outcome\":\"private metadata\"}");
    hive.log(1, 1, 0, "tool-item", "Internal tool trace");
    hive.log(2, 2, 0, "done", "Another worker's outcome");
    assert_eq!(card()["latest"], "Visible reply");
    let detail: Value = serde_json::from_slice(&get("/api/tasks/1", &[]).body).unwrap();
    assert_eq!(detail["log"][0]["text"], card()["latest"]);
    assert_eq!(detail["log"][1]["text"], "Internal tool trace");
    for key in ["usage", "receipt", "subagents", "has_older"] {
        assert!(detail.get(key).is_some());
    }

    let excerpt = "🐝".repeat(240);
    hive.log(1, 1, 0, "needs you", &format!("{excerpt} beyond the preview"));
    assert_eq!(card()["latest"], excerpt);
    hive.log(1, 1, 0, "done", "Finished");
    for _ in 0..125 {
        hive.log(1, 1, 0, "tool-item", "Internal trace after reply");
    }
    assert_eq!(card()["latest"], "Finished");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn requested_worker_inputs_remain_available_alongside_task_context() {
    let (hive, state) = test_hive("requested-worker-inputs", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    hive.db.run("insert into requests(id,text) values(1,'Inspect attachment')", &[]);
    hive.db.run("insert into tasks(id,request_id,title,status) values(1,1,'Inspect','open')", &[]);
    hive.log(0, 0, 1, "owner via mac", "Inspect attachment");
    hive.log(0, 1, 1, "orchestrator", "Inspect the supplied file");
    hive.log(1, 1, 1, "session input", "Original full instructions");
    hive.log(1, 1, 1, "model input", "Original turn input");
    hive.log(1, 1, 1, "tool result", "Internal result");
    hive.log(2, 2, 2, "session input", "Other task instructions");
    let r = handle(&hive, req("GET", "/api/tasks/1", &[("session", "1")], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(r.status, 200);
    let body: Value = serde_json::from_slice(&r.body).unwrap();
    let rows = body["log"].as_array().unwrap();
    assert_eq!((rows.len(), &rows[0]["text"], &rows[1]["who"], &rows[2]["text"], &rows[3]["text"]), (4, &json!("Inspect attachment"), &json!("orchestrator"), &json!("Original full instructions"), &json!("Original turn input")));
    let input = format!("{}end of instructions", "長".repeat(2100));
    hive.log(1, 1, 1, "session input", &input);
    let get = |path: &str| handle(&hive, req("GET", path, &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    let page: Value = serde_json::from_slice(&get("/api/tasks/1").body).unwrap();
    let last = page["log"].as_array().unwrap().last().unwrap();
    assert_eq!(last["truncated"], true);
    assert!(!s(&last["text"]).contains("end of instructions"));
    let path = format!("/api/tasks/1/inputs/{}", last["id"]);
    let full: Value = serde_json::from_slice(&get(&path).body).unwrap();
    assert_eq!(full["text"], input);
    assert_eq!(get(&format!("/api/tasks/2/inputs/{}", last["id"])).status, 404);
    assert_eq!(get(&format!("/api/tasks/1/inputs/{}", rows[1]["id"])).status, 404);
    assert_eq!(handle(&hive, req("GET", &path, &[], &[], &[], "127.0.0.1")).status, 401);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn folder_chat_survives_restart_with_pagination_and_incremental_updates() {
    let (hive, state) = test_hive("folder-chat", false);
    let folder = "/tmp/example project";
    for i in 1..=30 {
        let rid = hive.db.run("insert into requests(text,context) values(?,?)", args!(format!("Request {i}"), json!({"folder":folder})));
        hive.log(0, 0, rid, "owner via mac", &format!("Request {i}"));
        hive.log(0, 0, rid, "hive", &format!("Reply {i}"));
    }
    let other = hive.db.run("insert into requests(text,context) values(?,?)", args!("Other folder", json!({"folder":"/tmp/other"})));
    hive.log(0, 0, other, "owner via mac", "Other folder");
    drop(hive);
    let (hive, _) = test_hive("folder-chat", false);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let fetch = |query: &[(&str, &str)]| -> Vec<Value> {
        let r = handle(&hive, req("GET", "/api/orchestrator", query, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200);
        serde_json::from_slice(&r.body).unwrap()
    };
    let recent = fetch(&[("page", "recent"), ("folder", folder)]);
    assert_eq!((recent.len(), recent.last().unwrap()["text"].as_str()), (25, Some("Reply 30")));
    let oldest = recent[0]["id"].to_string();
    let older = fetch(&[("page", "recent"), ("folder", folder), ("before", &oldest)]);
    assert!(older.len() == 25 && older.last().unwrap()["id"].as_i64() < recent[0]["id"].as_i64());
    let after = recent[recent.len() - 2]["id"].to_string();
    let incremental = fetch(&[("folder", folder), ("after", &after)]);
    assert_eq!((incremental.len(), incremental[0]["text"].as_str()), (1, Some("Reply 30")));
    let all = fetch(&[]);
    assert_eq!((all.len(), all.last().unwrap()["text"].as_str()), (61, Some("Other folder")));
    drop(hive);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn attachments_roundtrip_binary_and_json_with_safe_names() {
    let (hive, state) = test_hive("attachments", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let bytes = b"\x00\xffpicture\n";
    for (body, ctype) in [(bytes.to_vec(), "application/octet-stream"), (json!({"data":hive_protocol::b64::encode(bytes)}).to_string().into_bytes(), "application/json")] {
        let r = handle(&hive, req("POST", "/api/files", &[("name", "../photo.png")], &[("authorization", &auth), ("content-type", ctype)], &body, "127.0.0.1"));
        assert_eq!(r.status, 200);
        let value: Value = serde_json::from_slice(&r.body).unwrap();
        let path = std::path::PathBuf::from(value["path"].as_str().unwrap());
        assert_eq!((path.parent(), std::fs::read(&path).unwrap().as_slice()), (Some(state.join("files").as_path()), &bytes[..]));
    }
    assert_eq!(handle(&hive, req("POST", "/api/files", &[], &[("authorization", &auth), ("content-type", "application/json")], br#"{"data":"%%%"}"#, "127.0.0.1")).status, 400);
    assert_eq!(handle(&hive, req("POST", "/api/files", &[], &[], bytes, "192.0.2.1")).status, 401);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn historical_planner_messages_are_not_owner_replies() {
    let (hive, state) = test_hive("authors", false);
    hive.db.run("insert into log(agent_id,task_id,request_id,who,text) values(1,515,123,'owner','Pause worker')", &[]);
    hive.db.run("insert into log(agent_id,task_id,request_id,who,text) values(1,515,0,'owner','Owner reply')", &[]);
    hive.db.run("insert into log(agent_id,task_id,request_id,who,text) values(0,0,123,'owner via mac','Owner request')", &[]);
    drop(hive);
    let db = crate::db::Db::open(&state.join("hive.db").to_string_lossy());
    let rows = db.all("select who from log order by id", &[]);
    assert_eq!((&rows[0]["who"], &rows[1]["who"], &rows[2]["who"]), (&json!("orchestrator"), &json!("owner"), &json!("owner via mac")));
    drop(db);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn only_the_owners_own_devices_and_this_computer_sign_in() {
    let (hive, state) = test_hive("owners", true);
    let edge = "https://hive-edge.example.workers.dev";
    let code = crate::pairing::pair_ticket(edge, &state, true).unwrap()["code"].as_str().unwrap().to_string();
    let (body, with_code, bad_code) = (br#"{"kind":"mac","name":"Mac"}"#, json!({"kind":"android","name":"Pixel","code":code}).to_string().into_bytes(), br#"{"kind":"android","name":"Pixel","code":"wrongcode123456"}"#);
    for path in ["/api/login", "/api/pair"] {
        for here in ["127.0.0.1:8790", "localhost:8790", "[::1]:8790"] {
            assert_eq!(handle(&hive, req("POST", path, &[], &[("host", here)], body, "127.0.0.1")).status, 200);
        }
        for bad in [
            req("POST", path, &[], &[("host", "127.0.0.1:8790"), ("x-forwarded-for", "100.64.0.3")], body, "127.0.0.1"),
            req("POST", path, &[], &[("host", "evil.example")], body, "127.0.0.1"),
            req("POST", path, &[], &[("host", "127.0.0.1:9999")], body, "127.0.0.1"),
            req("POST", path, &[], &[], body, "cf-edge"),
            req("POST", path, &[], &[], bad_code, "cf-edge"),
        ] { assert_eq!(handle(&hive, bad).status, 403); }
    }
    let paired = handle(&hive, req("POST", "/api/pair", &[], &[], &with_code, "cf-edge"));
    assert_eq!(paired.status, 200);
    let pv: Value = serde_json::from_slice(&paired.body).unwrap();
    let remote_tok = pv["token"].as_str().unwrap();
    assert!(valid(&hive, remote_tok));
    let remote_login = handle(&hive, req("POST", "/api/login", &[], &[], json!({"token":remote_tok}).to_string().as_bytes(), "cf-edge"));
    assert!(remote_login.status == 200 && remote_login.headers.iter().any(|(k, v)| k == "Set-Cookie" && v.starts_with("hive=")));
    let login = handle(&hive, req("POST", "/api/login", &[], &[("host", "127.0.0.1:8790")], body, "127.0.0.1"));
    let t = login.headers.iter().find(|(k, _)| k == "Set-Cookie").unwrap().1.trim_start_matches("hive=").split(';').next().unwrap().to_string();
    assert!(valid(&hive, &t) && !valid(&hive, "nope") && !valid(&hive, ""));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn unified_control_plane_routes_projects_inspect_grant_and_tools() {
    let (hive, state) = test_hive("ops-api", true);
    hive.seed_agy_models(&["gemini-4-neon-medium"]);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, q: &[(&str, &str)], b: Value| {
        let bytes = if b.is_null() { vec![] } else { b.to_string().into_bytes() };
        let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "192.0.2.10"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    assert_eq!(call("POST", "/api/projects", &[], json!({"slug":"web","title":"Web App","summary":"Frontend"})).0, 200);
    assert_eq!(call("GET", "/api/projects", &[], Value::Null).1[0]["slug"], "web");
    let tid = hive.add_task(0, &json!({"title":"UI","project":"web","nodes":["vm"]}));
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('b1','browser','Safari','[]',?)", args!(now()));
    assert_eq!(call("POST", &format!("/api/tasks/{tid}/grant"), &[], json!({"nodes":["browser"]})).1["nodes"], json!(["vm", "browser"]));
    assert_eq!(call("GET", "/api/inspect", &[("kind", "project"), ("name", "web")], Value::Null).1["project"]["title"], "Web App");
    let tools = call("GET", "/api/tools", &[], Value::Null).1;
    let has = |node: &str, name: &str| tools.as_array().unwrap().iter().any(|g| g["node"] == node && g["tools"].as_array().unwrap().iter().any(|t| t["name"] == name));
    assert!(has("orchestrator (agent)", "inspect") && has("worker (cloud)", "handoff"));
    assert_eq!(call("GET", "/api/instructions/worker", &[], Value::Null).1["text"], call("GET", "/api/instructions/agent", &[], Value::Null).1["text"]);
    let models = call("GET", "/api/models", &[], Value::Null).1;
    for a in call("GET", "/api/accounts", &[], Value::Null).1["accounts"].as_array().unwrap() {
        let (id, dm, de) = (a["id"].as_str().unwrap(), a["default_model"].as_str().unwrap(), a["default_effort"].as_str().unwrap());
        assert!(!dm.is_empty() && !de.is_empty() && models[id].as_array().unwrap().iter().any(|m| m.as_str() == Some(dm)));
    }
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn server_backup_requires_owner_or_auth_and_hello_returns_410_when_moved() {
    let (hive, state) = test_hive("migrate-api", false);
    let auth = format!("Bearer {}", new_token(&hive, "mac:Mac"));
    assert_eq!(handle(&hive, req("GET", "/api/server/backup", &[], &[], &[], "192.0.2.10")).status, 403);
    let bak = handle(&hive, req("GET", "/api/server/backup", &[], &[("authorization", &auth)], &[], "192.0.2.10"));
    assert!(bak.status == 200 && bak.ctype == "application/vnd.sqlite3" && bak.body.starts_with(b"SQLite format 3\0"));
    let moved_id = "https://hive-next.example.workers.dev".to_string();
    *hive.moved_to.lock().unwrap() = Some(moved_id.clone());
    let moved = handle(&hive, req("POST", "/api/node/hello", &[], &[("authorization", &auth)], br#"{"id":"m1","kind":"mac","name":"Mac","tools":[]}"#, "127.0.0.1"));
    assert_eq!((moved.status, serde_json::from_slice::<Value>(&moved.body).unwrap()["moved_to"].clone()), (410, json!(moved_id)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn task_chats_keep_context_and_state_reports_planning_and_idle() {
    let (hive, state) = test_hive("task-chat-status", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get = |path: &str, query: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", path, query, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200);
        serde_json::from_slice(&r.body).unwrap()
    };
    hive.db.run("insert into requests(id,node,text,status) values(1,'mac','Fix chat','new')", &[]);
    hive.db.run("insert into tasks(id,request_id,title,status,agent_id) values(1,1,'Fix chat','working',1)", &[]);
    hive.db.run("insert into agents(id,task_id,kind,status) values(1,1,'codex','idle')", &[]);
    hive.log(0, 0, 1, "owner via mac", "Fix chat");
    hive.log(0, 1, 1, "hive", "New task #1: Fix chat");
    hive.log(1, 1, 0, "session input", "Original instructions");
    hive.log(0, 1, 0, "orchestrator", "Include original context");
    hive.log(0, 1, 0, "monitor", "Internal watchdog noise");
    hive.log(0, 2, 0, "hive", "Other task stays private");
    let chat = get("/api/tasks/1", &[]);
    let log = chat["log"].as_array().unwrap();
    assert_eq!(log.len(), 4);
    assert_eq!(log[0]["text"], "Fix chat");
    assert_eq!(log[2]["who"], "session input");
    assert_eq!(log[3]["who"], "orchestrator");
    let st = get("/api/state", &[]);
    assert_eq!(st["planning"], true);
    assert_eq!(st["planning_folders"], json!([""]));
    assert_eq!(st["tasks"][0]["status"], "idle");
    hive.db.run("update requests set status='planned' where id=1", &[]);
    hive.db.run("insert into requests(id,node,text,status) values(2,'worker:#1','Worker escalation','new')", &[]);
    hive.db.run("update agents set status='working' where id=1", &[]);
    let st2 = get("/api/state", &[]);
    assert_eq!(st2["planning"], false);
    assert_eq!(st2["planning_folders"], json!([]));
    assert_eq!(st2["tasks"][0]["status"], "working");
    let raw = r#"{"arguments":{"command":"unfinished"#;
    hive.log(1, 1, 0, "progress", "[working] Checked the folder");
    hive.log(1, 1, 0, "tool-item", raw);
    hive.db.run("update tasks set progress=? where id=1", args!(raw));
    let preview = &get("/api/state", &[])["tasks"][0];
    assert_eq!(preview["progress"], "");
    assert_eq!(preview["last_log"], "Checked the folder");
    assert_eq!(preview["last_log_who"], "progress");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn external_session_requests_stay_out_of_orchestrator_chat_and_queue() {
    let (hive, state) = test_hive("external-session", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    ops::add_rule(&hive, "Keep vm under cloud/", "move vm", "folder:/repo/hive").unwrap();
    let body = json!({
        "text": "why did vm go back to root?",
        "node": "mac",
        "agent": "claude:sess-1",
        "context": {"folder": "/repo/hive", "session": "sess-1", "harness": "claude"}
    })
    .to_string()
    .into_bytes();
    let res = handle(
        &hive,
        req("POST", "/api/requests", &[("wait", "1")], &[("authorization", &auth)], &body, "127.0.0.1"),
    );
    assert_eq!(res.status, 200);
    let got: Value = serde_json::from_slice(&res.body).unwrap();
    let rid = got["id"].as_i64().unwrap();
    assert_eq!(got["status"], "external");
    assert!(got["rules"].as_array().unwrap().iter().any(|r| r["text"] == "Keep vm under cloud/"));
    assert!(!hive.is_planning());
    assert_eq!(hive.next_request_to_plan(), None);

    // Even legacy external logs already in the DB stay hidden from the orchestrator chat feed.
    hive.log(0, 0, rid, "owner via mac", "legacy leaked prompt");
    hive.log(0, 0, rid, "hive", "legacy leaked reply");
    for q in [&[("page", "recent"), ("folder", "/repo/hive")][..], &[("folder", "/repo/hive")][..]] {
        let r = handle(&hive, req("GET", "/api/orchestrator", q, &[("authorization", &auth)], &[], "127.0.0.1"));
        assert_eq!(r.status, 200);
        let rows: Vec<Value> = serde_json::from_slice(&r.body).unwrap();
        assert!(rows.is_empty(), "expected no external session rows in orchestrator chat: {rows:?}");
    }

    // External add_tasks still attaches to the external session and records the prompt in its own task chat.
    let tid = hive.add_task(rid, &json!({"title":"Move vm folder","quote":"why did vm go back to root?","nodes":["mac"]}));
    let tchat: Value = serde_json::from_slice(
        &handle(&hive, req("GET", &format!("/api/tasks/{tid}"), &[], &[("authorization", &auth)], &[], "127.0.0.1"))
            .body,
    )
    .unwrap();
    assert!(tchat["log"].as_array().unwrap().iter().any(|l| l["who"] == "owner" && l["text"] == "why did vm go back to root?"));

    // Explicit handoff has empty agent and still queues normally for the orchestrator.
    let handoff = json!({
        "text": "External agent claude sends on the owner's behalf: check Safari\n\nContext: verified PR #25",
        "node": "mac",
        "context": {"folder": "/repo/hive", "external_agent": "claude:sess-1"}
    })
    .to_string()
    .into_bytes();
    let hres = handle(&hive, req("POST", "/api/requests", &[], &[("authorization", &auth)], &handoff, "127.0.0.1"));
    assert_eq!(hres.status, 200);
    let hrid = serde_json::from_slice::<Value>(&hres.body).unwrap()["id"].as_i64().unwrap();
    assert!(hive.is_planning());
    assert_eq!(hive.next_request_to_plan(), Some(hrid));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn instructions_symlink_rules_direct_sessions_task_views_and_p2p_apps_work_end_to_end() {
    let (hive, state) = test_hive("specs-e2e", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let real_dir = state.join("media_lab");
    std::fs::create_dir_all(&real_dir).unwrap();
    #[cfg(unix)]
    let link_dir = { let p = state.join("media_tools"); std::os::unix::fs::symlink(&real_dir, &p).unwrap(); p };
    #[cfg(not(unix))]
    let link_dir = real_dir.clone();

    // Rules scoped to symlink or project slug match both symlink and real directory.
    ops::add_rule(&hive, "Use A100 not L4", "never L4", &format!("folder:{}", link_dir.display())).unwrap();
    ops::add_rule(&hive, "Use 50% budget", "50% quota", "project:media_lab").unwrap();
    let r_res = handle(
        &hive,
        req("GET", "/api/rules", &[("folder", &real_dir.to_string_lossy())], &[("authorization", &auth)], &[], "127.0.0.1"),
    );
    assert_eq!(r_res.status, 200);
    let rules: Vec<Value> = serde_json::from_slice(&r_res.body).unwrap();
    assert!(rules.iter().any(|r| r["text"] == "Use A100 not L4"));
    assert!(rules.iter().any(|r| r["text"] == "Use 50% budget"));

    // Direct session bypasses orchestrator planning and supports per-task HTML dashboard.
    let sbody = json!({"prompt":"Build neural codec","folder":real_dir.to_string_lossy(),"title":"Codec Direct"}).to_string().into_bytes();
    let sres = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], &sbody, "127.0.0.1"));
    assert_eq!(sres.status, 200);
    let sess: Value = serde_json::from_slice(&sres.body).unwrap();
    let tid = sess["id"].as_i64().unwrap();
    assert_eq!(sess["mode"], "direct");
    assert_eq!(hive.next_request_to_plan(), None);
    // Folderless + New Agent direct session starts cleanly without hitting global orchestrator planning.
    let blank_body = json!({"prompt":"Solve P vs NP","folder":"","project":""}).to_string().into_bytes();
    let blank_res = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], &blank_body, "127.0.0.1"));
    assert_eq!(blank_res.status, 200);
    let blank_sess: Value = serde_json::from_slice(&blank_res.body).unwrap();
    assert!(blank_sess["id"].as_i64().unwrap_or(0) > 0 && blank_sess["mode"] == "direct");
    assert_eq!(hive.next_request_to_plan(), None);

    // Local Antigravity/Claude/Codex transcript streaming + incremental tail seek.
    let thome = state.join("transcript-home");
    let agy_logs = thome.join(".gemini/antigravity/brain/conv-abc/.system_generated/logs");
    std::fs::create_dir_all(&agy_logs).unwrap();
    let tf = agy_logs.join("transcript_full.jsonl");
    std::fs::write(&tf, "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\nfirst ask\\n</USER_REQUEST>\\n<ADDITIONAL_METADATA>x\"}\n{\"type\":\"GENERIC\",\"content\":\"noise\"}\n{\"type\":\"PLANNER_RESPONSE\",\"content\":\"first answer\",\"tool_calls\":[{\"name\":\"read_file\",\"args\":{\"Path\":\"a.rs\"}}]}\n").unwrap();
    let first = local_session_transcript(&thome, "antigravity:conv-abc", 118, 0).unwrap();
    assert_eq!((first.len(), first[0]["who"].as_str(), first[0]["text"].as_str(), first[1]["text"].as_str(), first[2]["who"].as_str()), (3, Some("owner"), Some("first ask"), Some("first answer"), Some("tool")));
    assert!(local_session_transcript(&thome, "antigravity:conv-abc", 118, 3).unwrap().is_empty());
    use std::io::Write;
    writeln!(std::fs::OpenOptions::new().append(true).open(&tf).unwrap(), "{{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>second ask</USER_REQUEST>\"}}").unwrap();
    let delta = local_session_transcript(&thome, "antigravity:conv-abc", 118, 3).unwrap();
    assert_eq!((delta.len(), delta[0]["id"].as_i64(), delta[0]["text"].as_str()), (1, Some(4), Some("second ask")));
    assert_eq!(handle(&hive, req("PUT", &format!("/api/tasks/{tid}/view"), &[], &[("authorization", &auth)], br#"{"html":"<h1>Live Status</h1>"}"#, "127.0.0.1")).status, 200);
    let view = handle(&hive, req("GET", &format!("/api/tasks/{tid}/view"), &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(view.status, 200);
    assert!(String::from_utf8_lossy(&view.body).contains("<h1>Live Status</h1>"));

    // Dynamic P2P app, multiplayer state versioning, and portable .hive-addon.json export/import.
    let app_body = json!({"slug":"trivia-night","title":"Trivia","description":"Club game","html":"<h1>Trivia</h1>"}).to_string().into_bytes();
    assert_eq!(handle(&hive, req("POST", "/api/apps", &[], &[("authorization", &auth)], &app_body, "127.0.0.1")).status, 200);
    let served = handle(&hive, req("GET", "/app/trivia-night", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(served.status, 200);
    assert!(String::from_utf8_lossy(&served.body).contains("<h1>Trivia</h1>"));
    let st_res = handle(&hive, req("POST", "/api/apps/trivia-night/state", &[], &[("authorization", &auth)], br#"{"round":2,"score":{"p1":10}}"#, "127.0.0.1"));
    assert_eq!(st_res.status, 200);
    let st_v: Value = serde_json::from_slice(&st_res.body).unwrap();
    assert_eq!(st_v["version"], 2);
    assert_eq!(st_v["state"]["round"], 2);
    let exp = handle(&hive, req("GET", "/api/apps/trivia-night/export", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(exp.status, 200);
    let bundle: Value = serde_json::from_slice(&exp.body).unwrap();
    assert_eq!(bundle["format"], "hive-addon-v1");
    assert_eq!(handle(&hive, req("POST", "/api/apps/import", &[], &[("authorization", &auth)], &exp.body, "127.0.0.1")).status, 200);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn live_views_carry_the_kit_keep_state_and_steer_the_agent_and_marketplace_interfaces_rank_and_hydrate() {
    let (hive, state) = test_hive("live-views", true);
    let token = new_token(&hive, "test");
    let auth = format!("Bearer {token}");
    let call = |m: &str, p: &str, extra: &[(&str, &str)], body: Value| {
        let bytes = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
        let headers = [&[("authorization", auth.as_str()), ("host", "127.0.0.1:8790")], extra].concat();
        handle(&hive, req(m, p, &[], &headers, &bytes, "127.0.0.1"))
    };
    let json = |r: &Res| serde_json::from_slice::<Value>(&r.body).unwrap();
    let text = |r: &Res| String::from_utf8_lossy(&r.body).to_string();
    let csp = |r: &Res| r.headers.iter().find(|h| h.0 == "Content-Security-Policy").map(|h| h.1.clone()).unwrap_or_default();
    let tid = hive.add_task(0, &json!({"title":"Cut the trip video"}));
    let (view, act, st) = (format!("/api/tasks/{tid}/view"), format!("/api/tasks/{tid}/action"), format!("/api/tasks/{tid}/state"));

    // A served task view: Design Kit and SDK first, told its task and saved state, and locked to Hive's files, font and this task's two endpoints.
    assert_eq!(call("PUT", &view, &[], json!({"html":"<video src=\"/api/files/7\"></video>","state":{"clips":[{"id":"a","start":0,"end":8}],"note":"</script>"}})).status, 200);
    let served = call("GET", &view, &[], Value::Null);
    let page = text(&served);
    assert!(page.starts_with("<!doctype html><style id=\"hive-kit\">") && page.contains("<script id=\"hive-sdk\">") && page.contains("window.hive = {"), "kit and SDK lead the page");
    assert!((page.contains("hive.viz") || page.contains("viz,")) && page.contains("point: setPoint") && !page.contains("point: () => {}") && page.contains("hive-toast") && page.contains("context: {"), "v2 substrate ships wired point, toast, and context.query");
    assert!(page.contains(&format!("\"task\":{tid}")) && page.contains("\"clips\":[{") && page.contains("\\u003c/script>") && !page.contains("\"note\":\"</script>"), "state rides in the SDK without breaking out of it");
    let pass = file_key(&hash(&token));
    assert!(page.contains(&format!("<video src=\"/api/files/{pass}/7\">")) && !page.contains(&token), "media links carry the file pass, never the token");
    let policy = csp(&served);
    assert!(policy.starts_with("default-src 'none';") && policy.contains("media-src data: blob: 127.0.0.1:8790/api/files/ http://127.0.0.1:* http://localhost:*;") && policy.contains("img-src data: blob: 127.0.0.1:8790/api/files/ http://127.0.0.1:* http://localhost:*;"), "got: {policy}");
    assert!(policy.contains("frame-src 'self' 127.0.0.1:8790/api/files/ http://127.0.0.1:* http://localhost:* blob:;") && policy.contains(&format!("connect-src 'self' 127.0.0.1:8790/api/tasks/{tid}/action 127.0.0.1:8790/api/tasks/{tid}/state 127.0.0.1:8790/api/tasks/{tid}/context 127.0.0.1:8790/api/drafts http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:;")) && policy.ends_with("form-action 'none'") && !policy.contains("https://"), "got: {policy}");
    assert!(wrap_live_dashboard_url("https://evil.example", "").is_err() && wrap_live_dashboard_url("http://127.0.0.1:8000", "").is_ok_and(|h| h.contains("allow=\"microphone;") && !h.contains("sandbox=")));

    // The file pass opens stored files (ranges included, for video) and nothing else; a link with the key trades it for the cookie.
    let path = hive.save_file("clip.mp4", b"0123456789", "test");
    let fid = path.file_name().unwrap().to_string_lossy().split('-').next().unwrap().to_string();
    let anon = |p: &str, headers: &[(&str, &str)]| handle(&hive, req("GET", p, &[], headers, &[], "127.0.0.1"));
    let part = anon(&format!("/api/files/{pass}/{fid}"), &[("range", "bytes=2-5")]);
    assert_eq!((part.status, part.ctype.as_str(), part.body.as_slice()), (206, "video/mp4", &b"2345"[..]));
    assert!(part.headers.contains(&("Content-Range".into(), "bytes 2-5/10".into())));
    assert_eq!(anon(&format!("/api/files/{pass}/{fid}"), &[("range", "bytes=-3")]).body, b"789");
    assert_eq!(anon(&format!("/api/files/{fid}"), &[]).status, 401);
    assert_eq!(anon(&format!("/api/files/wrong/{fid}"), &[]).status, 401);
    assert_eq!(anon(&format!("/api/tasks/{pass}/view"), &[]).status, 401);
    let traded = handle(&hive, req("GET", &view, &[("key", &token)], &[], &[], "127.0.0.1"));
    assert_eq!(traded.status, 302);
    assert!(traded.headers.contains(&("Location".into(), view.clone())) && traded.headers.iter().any(|h| h.0 == "Set-Cookie" && h.1.contains("HttpOnly")));

    // State is patched quietly; an action saves its state patch and reaches the agent with the exact values.
    assert_eq!(json(&call("POST", &st, &[], json!({"crop":"9:16","note":null})))["state"], json!({"clips":[{"id":"a","start":0,"end":8}],"crop":"9:16"}));
    let steers = || hive.db.all("select text from log where task_id=? and who='owner' order by id", args!(tid)).iter().map(|r| s(&r["text"])).collect::<Vec<_>>();
    assert!(steers().is_empty(), "saving state alone never messages the agent");
    let acted = call("POST", &act, &[], json!({"kind":"edit","engine":"ffmpeg","changes":[{"kind":"trim","clip":"a","start":1.5,"end":6}],"state":{"clips":[{"id":"a","start":1.5,"end":6}]}}));
    assert_eq!(json(&acted)["state"]["clips"][0]["start"], 1.5);
    assert_eq!(json(&call("GET", &st, &[], Value::Null))["state"]["crop"], "9:16");
    let steer = steers().pop().unwrap();
    assert!(steer.starts_with("The owner used a control in this task's live view. Do exactly this") && steer.contains(r#"Action: {"changes":[{"clip":"a","end":6,"kind":"trim","start":1.5}],"engine":"ffmpeg","kind":"edit"}"#) && steer.contains(r#"View state: {"clips":[{"end":6,"id":"a","start":1.5}],"crop":"9:16"}"#), "got: {steer}");
    assert_eq!(call("POST", &act, &[], json!({"kind":"point","selector":"#timeline > article:nth-of-type(2)","text":"Beach","rect":{"x":1,"y":2,"w":3,"h":4},"prompt":"trim 0.5s off this clip"})).status, 200);
    let pointed = steers().pop().unwrap();
    assert!(pointed.starts_with("The owner pointed at `#timeline > article:nth-of-type(2)` in this task's live view and said: \"trim 0.5s off this clip\"."), "got: {pointed}");
    assert_eq!(call("POST", "/api/tasks/99999/action", &[], json!({"kind":"x"})).status, 409);

    // Marketplace: name, tag and engine matches outrank a mention in the description, votes order the rest, and metadata defaults are filled in.
    let ranked = ops::rank_addons(vec![
        json!({"slug":"notes","description":"Keep notes on a video","votes":900}),
        json!({"slug":"parakeet-voice","kind":"system","description":"video voice","votes":9999}),
        json!({"slug":"clip-lite","tags":["video"],"votes":3}),
        json!({"slug":"studio","oss_engines":["ffmpeg"],"category":"video","kind":"interface","votes":40,"preview_url":"https://example.org/p.png","how_to_use":["Ask agent"]}),
        json!({"slug":"weather","votes":5000}),
    ], "video");
    assert_eq!(ranked.iter().map(|a| s(&a["slug"])).collect::<Vec<_>>(), ["studio", "clip-lite", "notes"]);
    assert_eq!((&ranked[0]["preview_url"], &ranked[0]["how_to_use"]), (&json!("https://example.org/p.png"), &json!(["Ask agent"])));
    assert_eq!((&ranked[0]["kind"], &ranked[1]["kind"], &ranked[1]["tweakable"]), (&json!("interface"), &json!("addon"), &json!(true)));
    assert_eq!(s(&ops::rank_addons(vec![json!({"slug":"a","votes":1}), json!({"slug":"b","votes":7})], "")[0]["slug"]), "b");

    // Interfaces install with SHA-256 hash verification, hydrate onto a task in one step with task state, and export with metadata.
    for (slug, title, html, engines) in [
        ("video-clip-studio", "Video Clip Studio", "<title>Video Clip Studio</title><main id=studio></main>", json!(["ffmpeg"])),
        ("disk-space-cleaner", "Disk Space Cleaner", "<title>Disk Space Cleaner</title><main id=disk></main>", json!(["du"])),
        ("compare-decide", "Compare & Decide", "<title>Compare & Decide</title><main id=cmp></main>", json!([])),
    ] {
        let app = json!({"slug":slug,"title":title,"description":"Test","kind":"interface","author":"Hive","tweakable":true,"oss_engines":engines,"html":html});
        assert_eq!(call("POST", "/api/apps/import", &[], json!({"sha256":hash(html),"app":app})).status, 200);
    }
    let installed = json(&call("GET", "/api/apps", &[], Value::Null));
    assert!(installed.as_array().unwrap().iter().all(|a| a["kind"] == "interface" && a["tweakable"] == true && a["author"] == "Hive" && a.get("meta").is_none()));
    assert!(hive.tool_inner("ui", &json!({"action":"use_interface","slug":"not-installed"}), 2, tid).unwrap_err().contains("isn't installed"));
    let clips = json!({"clips":[{"id":"b","name":"Beach","file":7,"duration":9,"start":0,"end":9}]});
    assert!(hive.tool_inner("ui", &json!({"action":"use_interface","slug":"video-clip-studio","state":clips}), 2, tid).unwrap().as_str().unwrap().contains("window.hive.action"));
    let studio = text(&call("GET", &view, &[], Value::Null));
    assert!(studio.contains("<title>Video Clip Studio</title>") && studio.contains("\"name\":\"Beach\"") && !studio.contains("\"crop\":\"9:16\""), "the interface shows this task's state, replacing the old one");
    assert_eq!(call("POST", &format!("/api/tasks/{tid}/use_interface"), &[], json!({"slug":"compare-decide"})).status, 200);
    assert_eq!(json(&call("GET", &st, &[], Value::Null))["state"], clips, "hydrating without state keeps what the task had");
    assert_eq!(json(&call("GET", "/api/state", &[], Value::Null))["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid).unwrap()["view_rev"], 3);
    hive.tool_inner("ui", &json!({"action":"publish_app","slug":"compare-decide","html":"<h1>mine</h1>","tags":["mine"]}), 2, tid).unwrap();
    let bundle = json(&call("GET", "/api/apps/compare-decide/export", &[], Value::Null));
    assert_eq!((&bundle["app"]["kind"], &bundle["app"]["tags"], &bundle["app"]["author"]), (&json!("interface"), &json!(["mine"]), &json!("Hive")), "a re-publish keeps the metadata it doesn't restate");

    // "Tweak with Agent" opens a session whose live view is the interface itself.
    let tweak = json(&call("POST", "/api/apps/video-clip-studio/tweak", &[], Value::Null));
    assert_eq!((s(&tweak["title"]).as_str(), s(&tweak["mode"]).as_str()), ("Tweak Video Clip Studio", "direct"));
    assert!(text(&call("GET", &format!("/api/tasks/{}/view", tweak["id"]), &[], Value::Null)).contains("<title>Video Clip Studio</title>"));
    assert_eq!(call("POST", "/api/apps/nope/tweak", &[], Value::Null).status, 404);

    // Strict task_view gate blocks external CDNs and broken tags while allowing valid inline offline HTML without substring gaming.
    assert_eq!(call("POST", &view, &[], json!({"html":"<script>unclosed","enforce":true})).status, 400);
    assert_eq!(call("POST", &view, &[], json!({"html":"<script src=\"https://cdn.example/d3.js\"></script><svg></svg><button>Go</button>","enforce":true})).status, 400);
    assert_eq!(call("POST", &view, &[], json!({"html":"<div class=\"hive-split\"><div class=\"hive-stage\" id=\"g\"></div><div class=\"hive-inspector\"><button onclick=\"hive.action({kind:'focus'})\">Focus</button></div></div><script>hive.viz.graph('#g',{nodes:[{id:'a',label:'A',status:'ok'}],edges:[]});</script>","enforce":true})).status, 200);
    let raw_v = json(&handle(&hive, req("GET", &view, &[("raw", "1")], &[("authorization", auth.as_str())], &[], "127.0.0.1")));
    assert!(raw_v["html"].as_str().unwrap_or("").contains("hive.viz.graph") && raw_v["rev"].as_i64().unwrap_or(0) >= 4);
    assert!(json(&call("GET", "/api/ui/kit-guide", &[], Value::Null))["guide"].as_str().unwrap_or("").contains("hive.viz.graph"));
    let dev_nodes = vec![json!({"id":"mac-1","kind":"mac","name":"MacBook Air"})];
    assert_eq!(task_device_label(&json!({"mode":"external","nodes":"[\"mac\"]"}), &dev_nodes), "MacBook Air");
    assert!(!task_device_label(&json!({"mode":"direct","nodes":"[\"vm\"]"}), &dev_nodes).is_empty());

    // Multi-task external sessions keep a stable founding session_title and inherit the session's live Workspace across follow-up prompts.
    let s1 = hive.add_task(0, &json!({"title":"Neural Network Codec","mode":"external","project":"codec","agent":"antigravity:conv-1"}));
    assert_eq!(call("POST", &format!("/api/tasks/{s1}/view"), &[], json!({"html":"<svg><rect width='10' height='10'/></svg><button onclick=\"hive.action({kind:'x'})\">Go</button>","enforce":true})).status, 200);
    assert_eq!(call("POST", &format!("/api/tasks/{s1}/view"), &[], json!({"html":"<h2>Status Report</h2><p>Finished backend refactor and checked tests.</p><button>Refresh</button>","enforce":true})).status, 400);
    let s2 = hive.add_task(0, &json!({"title":"Fix muffled audio","mode":"external","project":"codec","agent":"antigravity:conv-1"}));
    let st_tasks = json(&call("GET", "/api/state", &[], Value::Null))["tasks"].as_array().cloned().unwrap_or_default();
    let t2 = st_tasks.iter().find(|t| t["id"] == s2).unwrap();
    assert_eq!(t2["session_title"].as_str(), Some("Neural Network Codec"), "follow-up task keeps founding session_title");
    assert_eq!(t2["has_view"].as_i64(), Some(1), "follow-up task inherits session Workspace HTML");

    // A mini-app opened on its own gets the same kit; with no task to steer, its actions become requests for the orchestrator.
    let app = call("GET", "/app/disk-space-cleaner", &[], Value::Null);
    assert!(text(&app).contains("<script id=\"hive-sdk\">") && text(&app).contains("\"app\":\"disk-space-cleaner\""));
    let asked = json(&call("POST", "/api/apps/disk-space-cleaner/action", &[], json!({"kind":"clean","paths":["~/Library/Caches"],"state":{"selected":["~/Library/Caches"]}})));
    let request = hive.db.get("select text, node from requests where id=?", args!(asked["id"].clone())).unwrap();
    assert!(s(&request["text"]).contains("the \"disk-space-cleaner\" app") && s(&request["text"]).contains(r#""paths":["~/Library/Caches"]"#) && s(&request["node"]) == "disk-space-cleaner app");
    assert_eq!(json(&call("GET", "/api/apps/disk-space-cleaner/state", &[], Value::Null))["state"]["selected"][0], "~/Library/Caches");
    assert!(call("GET", "/inter.woff2", &[], Value::Null).headers.contains(&("Access-Control-Allow-Origin".into(), "*".into())));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn approval_guidance_reaches_only_the_requesting_session() {
    let (hive, state) = test_hive("approval-guidance", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let task = |name: &str| hive.add_task(0, &json!({"title":"Publish","mode":"external","agent":name}));
    let (first, second) = (task("codex:first"), task("codex:second"));
    let request = |task| ops::create_approval(&hive, (task, 0), ("mac_shell", "destructive_shell"), ("Force-push Git changes", "same", "hash"), ("", ""));
    let a = request(first);
    assert_ne!(a["id"], request(second)["id"]);
    let path = format!("/api/approvals/{}/decide", s(&a["id"]));
    let post = |body: &[u8]| handle(&hive, req("POST", &path, &[], &[("authorization", &auth)], body, "127.0.0.1"));
    assert_eq!(post(br#"{"action":"unknown"}"#).status, 400);
    let commented = post(br#"{"comment":"Check with me first"}"#);
    assert_eq!(commented.status, 200);
    assert_eq!(serde_json::from_slice::<Value>(&commented.body).unwrap()["status"], "commented");
    assert_eq!(ops::list_approvals(&hive, "pending").len(), 1);
    let a2 = request(first);
    let denied = handle(&hive, req("POST", &format!("/api/approvals/{}/decide", s(&a2["id"])), &[], &[("authorization", &auth)], br#"{"action":"deny","comment":"Use a branch"}"#, "127.0.0.1"));
    assert_eq!(serde_json::from_slice::<Value>(&denied.body).unwrap()["status"], "denied");
    let inbox = hive.db.all("select to_task,text from messages where kind='inbox' order by id", &[]);
    assert_eq!(inbox.len(), 2);
    assert!(inbox.iter().all(|m| m["to_task"] == first));
    assert!(s(&inbox[1]["text"]).contains("Use a branch"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn blocks_dns_rebinding_csrf_and_serves_approvals_and_receipts() {
    let (hive, state) = test_hive("sec-approvals", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    // DNS rebinding and external web Origin must be rejected with 403 on both local and Cloudflare Edge.
    assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("host", "evil.attacker.com:8790")], &[], "127.0.0.1")).status, 403);
    assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("origin", "https://evil.attacker.com")], &[], "cf-edge")).status, 403);
    assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("host", "127.0.0.1:8790"), ("origin", "http://127.0.0.1:8790")], &[], "127.0.0.1")).status, 200);
    assert_eq!(handle(&hive, req("GET", "/api/me", &[], &[("authorization", &auth), ("origin", "safari-web-extension://hive")], &[], "cf-edge")).status, 200);

    // Approvals API + deterministic task receipt.
    let tid = hive.db.run("insert into tasks(request_id,title,quote,status,at,updated) values(0,'Deploy','deploy','working',1000,6000)", &[]);
    let apr = ops::create_approval(&hive, (tid, 1), ("human_rescue", "rescue"), ("Touch ID needed on chase.com", "Safari|https://chase.com", "h1"), ("Safari", "https://chase.com"));
    let aid = apr["id"].as_str().unwrap().to_string();
    let list: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/approvals", &[("status", "pending")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["target_url"], "https://chase.com");
    assert_eq!(list[0]["task_title"], "Deploy");
    assert_eq!(list[0]["detail"], "Safari|https://chase.com");
    let td: Value = serde_json::from_slice(&handle(&hive, req("GET", &format!("/api/tasks/{tid}"), &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(td["receipt"]["elapsed_sec"], 5);
    let decide = |body: &[u8]| handle(&hive, req("POST", &format!("/api/approvals/{aid}/decide"), &[], &[("authorization", &auth)], body, "127.0.0.1"));
    assert_eq!(decide(br#"{"action":"comment","comment":" "}"#).status, 400);
    let com = decide(br#"{"action":"comment","comment":"Wait for me"}"#);
    assert_eq!(com.status, 200);
    assert_eq!(serde_json::from_slice::<Value>(&com.body).unwrap()["status"], "commented");
    assert_eq!(ops::list_approvals(&hive, "pending").len(), 0);
    assert!(hive.db.get("select id from log where task_id=? and who='owner' and text='Wait for me'", args!(tid)).is_some());
    let aid2 = s(&ops::create_approval(&hive, (tid, 0), ("request_help", "rescue"), ("Check Chase", "Safari|https://chase.com", "h2"), ("Safari", "https://chase.com"))["id"]);
    let dec = handle(&hive, req("POST", &format!("/api/approvals/{aid2}/decide"), &[], &[("authorization", &auth)], br#"{"approved":true}"#, "127.0.0.1"));
    assert_eq!(dec.status, 200);
    assert_eq!(serde_json::from_slice::<Value>(&dec.body).unwrap()["status"], "approved");
    // Add-on marketplace search + SHA-256 tamper rejection + One-Way Door gate on install_addon.
    let bad_addon = json!({"format":"hive-addon-v1","sha256":"0000","app":{"slug":"bad","title":"Bad","description":"","html":"<h1>x</h1>"}}).to_string().into_bytes();
    assert_eq!(handle(&hive, req("POST", "/api/apps/import", &[], &[("authorization", &auth)], &bad_addon, "127.0.0.1")).status, 400);
    let inst_err = hive.tool_inner("ui", &json!({"action":"install_addon","slug":"parakeet-voice"}), 2, 0).unwrap_err();
    assert!(inst_err.contains("Blocked one-way door"), "install_addon must require owner approval, got: {inst_err}");
    // Generalized structured objects (custom kinds, FTS5 search, HTML view, secret rejection) + privacy-scrubbed feedback + /api/state historical done-task cap.
    let o1 = handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"job_application","scope":"project:career","title":"Anthropic SWE","data":{"company":"Anthropic","stage":"interview"},"view_html":"<h2>Anthropic SWE</h2>"}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(o1.status, 200);
    let oid = serde_json::from_slice::<Value>(&o1.body).unwrap()["id"].as_i64().unwrap();
    let osearch: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/objects", &[("kind", "job_application"), ("q", "Anthropic")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(osearch["objects"].as_array().unwrap().len(), 1);
    assert_eq!(osearch["objects"][0]["data"]["stage"], "interview");
    let oview = handle(&hive, req("GET", &format!("/api/objects/{oid}/view"), &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(oview.status, 200);
    assert!(String::from_utf8_lossy(&oview.body).contains("Anthropic SWE"));
    assert_eq!(handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"note","title":"secret","data":{"key":"sk-1234567890abcdefghij"}}).to_string().into_bytes(), "127.0.0.1")).status, 400);
    assert_eq!(handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"instruction_ledger","title":"Task #1","data":{}}).to_string().into_bytes(), "127.0.0.1")).status, 400);
    // Passive life pulse + Apple calendar sync + 1-tap focus_rule & collapse_notes nudges.
    assert_eq!(handle(&hive, req("POST", "/api/life/sync", &[], &[("authorization", &auth)], &json!({"kind":"life_pulse","event":"wake","at":1000}).to_string().into_bytes(), "127.0.0.1")).status, 200);
    assert_eq!(handle(&hive, req("POST", "/api/life/sync", &[], &[("authorization", &auth)], &json!({"kind":"calendar_sync","data":{"events":[{"title":"Standup"}]}}).to_string().into_bytes(), "127.0.0.1")).status, 200);
    let nd = handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"nudge","title":"Strip Instagram Reels + 10s pause","data":{"why":"CHI 2022 + PNAS 2023","action":"focus_rule","site":"instagram.com","pause_seconds":10}}).to_string().into_bytes(), "127.0.0.1"));
    let nd_body: Value = serde_json::from_slice(&nd.body).unwrap();
    assert_eq!(nd_body["action_label"], json!("Add Focus Rule"));
    let nd_id = nd_body["id"].as_i64().unwrap();
    let acted: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/life/act", &[], &[("authorization", &auth)], &json!({"id":nd_id,"mode":"do"}).to_string().into_bytes(), "127.0.0.1")).body).unwrap();
    assert!(acted["rule_id"].as_i64().unwrap_or(0) > 0 && !acted["summary"].as_str().unwrap_or("").is_empty(), "focus_rule nudge must install a real site page_code rule");
    // Regression: focus_rule without explicit site (like Reflect's "distracting sites" nudge) succeeds, marks done, and never bounces back; hydrated objects expose clean human summary.
    let nd2: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/objects", &[], &[("authorization", &auth)], &json!({"kind":"nudge","title":"Pause distracting sites","data":{"action":"focus_rule","delay_seconds":10,"why":"Finals"}}).to_string().into_bytes(), "127.0.0.1")).body).unwrap();
    let r2 = handle(&hive, req("POST", "/api/life/act", &[], &[("authorization", &auth)], &json!({"id":nd2["id"],"mode":"do"}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(r2.status, 200);
    assert!(ops::list_objects(&hive, "nudge", "", "open", "", 10).iter().all(|o| o["id"] != nd2["id"]));
    let cal_sum = ops::list_objects(&hive, "calendar_sync", "", "", "", 5)[0]["summary"].as_str().unwrap().to_string();
    assert!(cal_sum.contains("1 upcoming event") && cal_sum.contains("Standup") && !cal_sum.contains('{'), "bad summary: {cal_sum}");
    let fb = handle(&hive, req("POST", "/api/feedback", &[], &[("authorization", &auth)], &json!({"category":"bug","component":"hooks","summary":"Failed in /Users/you/repo for dev@example.com with sk-1234567890abcdefghij"}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(fb.status, 200);
    let fbt = serde_json::from_slice::<Value>(&fb.body).unwrap()["title"].as_str().unwrap().to_string();
    assert!(!fbt.contains("/Users/you") && !fbt.contains("dev@example.com") && !fbt.contains("sk-1234") && fbt.contains("~/repo") && fbt.contains("[redacted-email]"));
    for i in 0..55 {
        hive.db.run("insert into tasks(request_id,title,quote,status,at,updated) values(0,?,?, 'done', ?, ?)", args!(format!("Old {i}"), "q", i, i));
    }
    let st_cap: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    let done_n = st_cap["tasks"].as_array().unwrap().iter().filter(|t| t["status"] == "done").count();
    assert_eq!(done_n, 40, "/api/state must cap historical done tasks to 40");
    assert!(st_cap["object_kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "job_application"));
    // Pointed screen-context requests match both site: (extracted from context.url) and app: rules.
    let _ = ops::add_rule(&hive, "Summarize calendar changes concisely", "q", "app:Calendar");
    let _ = ops::add_rule(&hive, "Cite row numbers for Google Sheets", "q", "site:docs.google.com");
    let pointed = json!({"text":"What changed here?","node":"mac","agent":"pointer-test","context":{"pointed":true,"app":"Calendar","url":"https://docs.google.com/spreadsheets/d/123","screen_context":{"preview":"Launch review"}}});
    let pres: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/requests", &[], &[("authorization", &auth)], &pointed.to_string().into_bytes(), "127.0.0.1")).body).unwrap();
    let prules = pres["rules"].as_array().unwrap();
    assert!(prules.iter().any(|r| r["scope"] == "app:Calendar") && prules.iter().any(|r| r["scope"] == "site:docs.google.com"), "pointed request must match app: and site: rules from context.url, got: {prules:?}");
    // Legacy /api/instructions CRUD routes are removed; active agent batch POST /api/tasks creates multiple session-isolated tasks that track cleanly until all finish.
    assert_eq!(handle(&hive, req("GET", "/api/instructions", &[], &[("authorization", &auth)], &[], "127.0.0.1")).status, 404);
    assert_eq!(handle(&hive, req("POST", "/api/instructions", &[], &[("authorization", &auth)], br#"{"text":"legacy"}"#, "127.0.0.1")).status, 404);
    let batch = json!({"agent":"antigravity:sess-a","project":"proj","mode":"external","nodes":["mac"],"tasks":[{"title":"Unify tasks and instructions","quote":"wtf is instruction and task"},{"title":"Support multi-task prompts","quote":"instruct many tasks in one prompt"}]});
    let bres: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/tasks", &[], &[("authorization", &auth)], &batch.to_string().into_bytes(), "127.0.0.1")).body).unwrap();
    let bids: Vec<i64> = bres["ids"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
    assert_eq!(bids.len(), 2);
    let _ = handle(&hive, req("POST", "/api/tasks", &[], &[("authorization", &auth)], &json!({"agent":"antigravity:sess-b","project":"proj","mode":"external","title":"Session B task","quote":"b"}).to_string().into_bytes(), "127.0.0.1"));
    let open_a: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(open_a.len(), 2, "sess-a must see its 2 tasks and zero from sess-b");
    hive.end_task(bids[0], &json!({"done": true, "outcome": "Unified"})).unwrap();
    let open_a_mid: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(open_a_mid.len(), 1);
    assert_eq!(hive.db.get("select status from agents where name='antigravity:sess-a'", &[]).unwrap()["status"], "working", "agent must stay working while sibling tasks remain open");
    hive.end_task(bids[1], &json!({"done": true, "outcome": "Batched"})).unwrap();
    let open_a_end: Vec<Value> = serde_json::from_slice(&handle(&hive, req("GET", "/api/tasks", &[("session", "sess-a"), ("open", "1")], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert!(open_a_end.is_empty());
    assert_eq!(hive.db.get("select status from agents where name='antigravity:sess-a'", &[]).unwrap()["status"], "done");
    // Parakeet voice add-on settings persist across devices (local/vm/auto/mobile) and transcribe returns 503 cleanly when uninstalled.
    let vs: Value = serde_json::from_slice(&handle(&hive, req("POST", "/api/voice/settings", &[], &[("authorization", &auth)], br#"{"run_on":"vm","auto_paste":true,"copy_clipboard":true}"#, "127.0.0.1")).body).unwrap();
    assert_eq!(vs["settings"]["run_on"], "vm");
    assert_eq!(handle(&hive, req("POST", "/api/voice/transcribe", &[], &[("authorization", &auth)], &[0u8; 64], "127.0.0.1")).status, if vs["vm_installed"].as_bool().unwrap_or(false) { 200 } else { 503 });
    // External harnesses can discover live device tools via GET /api/device/tools and reject non-device/hidden tools on POST /api/device/call.
    let dt: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/device/tools", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert!(dt["tools"].as_array().unwrap().iter().any(|t| t["name"] == "browser_devices"));
    assert_eq!(handle(&hive, req("POST", "/api/device/call", &[], &[("authorization", &auth)], br#"{"tool":"mac_type_password","args":{}}"#, "127.0.0.1")).status, 400);
    // Move-to-Server workspace sync round-trip (POST/GET /api/projects/:slug/sync) + delayed server session scheduling (delay_minutes, model/effort).
    let snap = json!({"is_git":false,"remote":"","branch":"","commit":"","patch":"","files":[{"path":"src/main.rs","b64":hive_protocol::b64::encode(b"fn main() {}\n")}]});
    let s_up = handle(&hive, req("POST", "/api/projects/demo/sync", &[], &[("authorization", &auth)], &snap.to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(s_up.status, 200);
    let s_up_v: Value = serde_json::from_slice(&s_up.body).unwrap();
    assert_eq!(s_up_v["files_synced"], 1);
    assert!(std::path::Path::new(s_up_v["path"].as_str().unwrap()).join("src/main.rs").exists());
    let s_dn = handle(&hive, req("GET", "/api/projects/demo/sync", &[], &[("authorization", &auth)], &[], "127.0.0.1"));
    assert_eq!(s_dn.status, 200);
    assert_eq!(handle(&hive, req("POST", "/api/projects/..bad/sync", &[], &[("authorization", &auth)], &snap.to_string().into_bytes(), "127.0.0.1")).status, 400);
    let sched = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], &json!({"prompt":"Continue training","project":"demo","provider":"claude","model":"claude-fable-5-2","effort":"high","delay_minutes":15}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(sched.status, 200);
    let sv: Value = serde_json::from_slice(&sched.body).unwrap();
    assert_eq!(sv["status"], "queued");
    assert_eq!(sv["delay_minutes"], 15);
    let st_row = hive.db.get("select status,model,effort,progress from tasks where id=?", args!(sv["id"].clone())).unwrap();
    assert_eq!(st_row["status"], "queued");
    assert_eq!(st_row["model"], "claude-fable-5-2");
    assert_eq!(st_row["effort"], "high");
    assert!(s(&st_row["progress"]).contains("15m"));
    // Rule telemetry, context injection, and proof fields flow from POST /api/rules/telemetry -> GET /api/state & task_receipt.
    let trule = ops::add_rule(&hive, "Run checks before stop", "always check", "").unwrap();
    let tel_tid = hive.add_task(0, &json!({"title":"Verify proof","mode":"external","agent":"claude:tel-sess"}));
    hive.log(0, tel_tid, 0, "check", "pass: cargo test");
    hive.log(0, tel_tid, 0, "check", "fail: clippy");
    hive.log(0, tel_tid, 0, "diff", "+12 -3 across 1 file");
    let tel_res = handle(&hive, req("POST", "/api/rules/telemetry", &[], &[("authorization", &auth)], &json!({"rule_ids":[trule],"passed":false,"trigger":"on_prompt","task_id":0,"session":"tel-sess","note":"matched prompt"}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(tel_res.status, 200);
    assert_eq!(serde_json::from_slice::<Value>(&tel_res.body).unwrap()["task_id"], tel_tid);
    let rrow = hive.db.get("select hits, fails, last_hit from rules where id=?", args!(trule)).unwrap();
    assert_eq!((rrow["hits"].as_i64(), rrow["fails"].as_i64()), (Some(1), Some(1)));
    assert!(rrow["last_hit"].as_i64().unwrap_or(0) > 0);
    let state_after: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    let t_entry = state_after["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tel_tid).unwrap();
    assert_eq!((&t_entry["checks_passed"], &t_entry["checks_failed"], &t_entry["diff_stat"]), (&json!(1), &json!(1), &json!("+12 -3 across 1 file")));
    assert_eq!(t_entry["context_inject"]["trigger"], "on_prompt");
    assert_eq!(t_entry["context_inject"]["rule_ids"], json!([trule]));
    let rec_v = ops::task_receipt(&hive, tel_tid);
    assert_eq!((&rec_v["checks_passed"], &rec_v["checks_failed"], &rec_v["diff_stat"]), (&json!(1), &json!(1), &json!("+12 -3 across 1 file")));
    assert_eq!(rec_v["context_inject"]["note"], "matched prompt");
    // Bi-directional GET /api/telemetry/usage returns shown & ack history with task_id, session_title, trigger, kind, and note for both rules and memories.
    let _ = crate::memory::save_profile_with_origin(&hive.db, "pref_bi", "Keep UI clean", &json!({"category":"operating_style"}));
    let mid = hive.db.get("select id from memory where key='pref_bi'", &[]).unwrap()["id"].as_i64().unwrap();
    let _ = handle(&hive, req("POST", "/api/rules/telemetry", &[], &[("authorization", &auth)], &json!({"rule_ids":[trule],"memory_ids":[mid],"kind":"ack","passed":true,"trigger":"end_turn","task_id":tel_tid,"note":"guided fix"}).to_string().into_bytes(), "127.0.0.1"));
    let r_use: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/telemetry/usage", &[("kind","rule"),("id",&trule.to_string())], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    let m_use: Value = serde_json::from_slice(&handle(&hive, req("GET", "/api/telemetry/usage", &[("kind","memory"),("id",&mid.to_string())], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    assert_eq!(r_use["events"].as_array().unwrap().len(), 2);
    assert_eq!((&r_use["events"][0]["kind"], &r_use["events"][0]["task_id"], &r_use["events"][0]["session_title"], &r_use["events"][0]["note"]), (&json!("ack"), &json!(tel_tid), &json!("Verify proof"), &json!("guided fix")));
    assert_eq!((&m_use["events"][0]["kind"], &m_use["events"][0]["task_id"], &m_use["events"][0]["trigger"]), (&json!("ack"), &json!(tel_tid), &json!("end_turn")));
    let call_j = |m: &str, p: &str, q: &[(&str, &str)], b: Value| -> Value { let bytes = if b.is_null() { vec![] } else { b.to_string().into_bytes() }; let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "127.0.0.1")); assert_eq!(r.status, 200); serde_json::from_slice(&r.body).unwrap() };
    // Proactive clarification workflow: end(done=false, reply, options) -> Decision UI -> clarify action + resolution without sibling leakage.
    call_j("POST", &format!("/api/tasks/{tel_tid}/end"), &[], json!({"done":false,"reply":"Here is why collapsible pills keep the screen clean.","why":"Two valid UI layouts","need":"Where should the drawer live?","options":[{"label":"Collapsible pill","detail":"Quiet until opened","recommended":true,"preference_key":"drawer_layout","preference_value":"Prefer quiet collapsible pills over persistent sidebars"},{"label":"Always-open banner","detail":"Visible immediately","recommended":false}]}));
    assert!(hive.db.get("select text from log where task_id=? and who='agent' order by id desc limit 1", args!(tel_tid)).is_some_and(|r| s(&r["text"]).contains("collapsible pills keep the screen clean")));
    let cl_task = call_j("GET", "/api/state", &[], Value::Null)["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tel_tid).unwrap().clone();
    assert_eq!((&cl_task["needs_is_error"], &cl_task["has_view"], &cl_task["workspace_decision"], cl_task["clarify"]["options"].as_array().unwrap().len(), &cl_task["clarify"]["options"][0]["recommended"]), (&json!(false), &json!(1), &json!(true), 2, &json!(true)));
    let cl_view = String::from_utf8(handle(&hive, req("GET", &format!("/api/tasks/{tel_tid}/view"), &[], &[("authorization", &auth)], &[], "127.0.0.1")).body).unwrap();
    let html = call_j("GET", &format!("/api/tasks/{tel_tid}/view"), &[("composer","1"),("raw","1")], Value::Null);
    assert!(cl_view.contains("id=\"hive-decision\"") && cl_view.contains("Collapsible pill") && cl_view.contains("kind:'clarify'") && !s(&html["html"]).contains("hive-decision") && cl_task["has_custom_view"] == !s(&html["html"]).trim().is_empty());
    let cl_ans_v = call_j("POST", &format!("/api/tasks/{tel_tid}/action"), &[], json!({"kind":"clarify","option_index":0,"choice":"Collapsible pill","note":"keep compact"}));
    assert_eq!((&cl_ans_v["ok"], &cl_ans_v["saved_preference"], s(&hive.db.get("select status from tasks where id=?", args!(tel_tid)).unwrap()["status"]).as_str()), (&json!(true), &json!(true), "working"));
    assert!(hive.db.get("select value from memory where tier='profile' and key='drawer_layout'", &[]).is_some_and(|r| s(&r["value"]).contains("collapsible pills")) && hive.db.get("select status from objects where kind='clarification_trajectory' and scope=?", args!(format!("task:{tel_tid}"))).is_some_and(|r| s(&r["status"]) == "resolved"));
    let (cl1, cl2) = (hive.add_task(0, &json!({"title":"C1","mode":"external","agent":"antigravity:cl-leak"})), hive.add_task(0, &json!({"title":"C2","mode":"external","agent":"antigravity:cl-leak"})));
    call_j("POST", &format!("/api/tasks/{cl1}/end"), &[], json!({"done":false,"why":"Pick","need":"Choose","options":[{"label":"A","recommended":true},{"label":"B"}]}));
    assert_eq!(handle(&hive, req("POST", &format!("/api/tasks/{cl2}/end"), &[], &[("authorization", &auth)], br#"{"done":false,"why":"Key","need":"Paste key"}"#, "127.0.0.1")).status, 400);
    hive.db.run("update tasks set status='needs', why='Key', need='Paste key' where id=?", args!(cl2));
    call_j("POST", &format!("/api/tasks/{cl1}/end"), &[], json!({"done":true,"outcome":"Done"}));
    let cl1_r = hive.db.get("select status, why, need from tasks where id=?", args!(cl1)).unwrap();
    let cl2_st = call_j("GET", "/api/state", &[], Value::Null)["tasks"].as_array().unwrap().iter().find(|t| t["id"] == cl2).unwrap().clone();
    assert_eq!((s(&cl1_r["status"]), cl1_r["why"].is_null(), cl1_r["need"].is_null(), cl2_st["clarify"].is_null(), s(&hive.db.get("select status from objects where kind='clarification_trajectory' and scope=?", args!(format!("task:{cl1}"))).unwrap()["status"])), ("done".into(), true, true, true, "resolved".into()));
    ops::save_clarification(&hive, cl1, "Stale", "Stale Q", &json!([{"label":"Old"}])); assert!(ops::open_clarify_for(&hive, cl2).is_null());
    for (i, m) in ["msg", "prog_res", "prog_own", "drop"].into_iter().enumerate() {
        let t = hive.add_task(0, &json!({"title":format!("R{i}"),"mode":"external","agent":format!("antigravity:cl-r{i}")}));
        call_j("POST", &format!("/api/tasks/{t}/end"), &[], json!({"done":false,"why":"Q","need":"Pick","options":[{"label":"X"},{"label":"Y"}]}));
        match m { "msg" => { call_j("POST", &format!("/api/tasks/{t}/message"), &[], json!({"text":"X"})); } "prog_res" => { call_j("POST", &format!("/api/tasks/{t}/progress"), &[], json!({"resume":true,"text":"Go"})); } "prog_own" => { call_j("POST", &format!("/api/tasks/{t}/progress"), &[], json!({"who":"owner","text":"Ok"})); } _ => { call_j("POST", &format!("/api/tasks/{t}/drop"), &[], Value::Null); } }
        assert_eq!(hive.db.get("select status from objects where kind='clarification_trajectory' and scope=?", args!(format!("task:{t}"))).unwrap()["status"], "resolved", "unresolved on {m}");
    }
    let child_rule = ops::add_rule(&hive, "Tightened rule inheriting usage lineage", "owner", "").unwrap();
    hive.db.run("update rules set active=0, superseded_by=? where id=?", args!(child_rule, trule));
    assert_eq!(call_j("GET", "/api/telemetry/usage", &[("kind","rule"),("id",&child_rule.to_string())], Value::Null)["events"].as_array().unwrap().len(), 2);
    assert!(!ops::is_needs_error_row(&json!({"status":"needs","needs_is_error":0,"why":"Owner choice","need":"Pick one"})) && ops::is_needs_error_row(&json!({"status":"needs","needs_is_error":1,"why":"Provider failure","need":"Retry"})) && ops::is_needs_error_row(&json!({"status":"queued","needs_is_error":0,"why":"Rate limit","need":""})) && !ops::is_needs_error_row(&json!({"status":"waiting_on","needs_is_error":1,"why":"ignored"})));
    let orch_rule = tools::orchestrator().into_iter().find(|t| t["name"] == "rule").unwrap();
    assert!(orch_rule["inputSchema"]["properties"]["check_cmd"].is_object() && orch_rule["inputSchema"]["properties"]["when"].is_object());
    let pre_id = call_j("POST", "/api/tasks", &[], json!({"title":"Build API","mode":"external","agent":"antigravity:dep-api"}))["id"].as_i64().unwrap();
    let dep_id = call_j("POST", "/api/tasks", &[], json!({"title":"Run E2E","mode":"external","agent":"antigravity:dep-api","depends_on":[pre_id]}))["id"].as_i64().unwrap();
    let dep_st = call_j("GET", "/api/state", &[], Value::Null)["tasks"].as_array().unwrap().iter().find(|t| t["id"] == dep_id).unwrap().clone();
    assert_eq!((&dep_st["status"], &dep_st["needs_is_error"], &dep_st["depends_on_titles"]), (&json!("waiting_on"), &json!(false), &json!(["Build API"])));
    assert!(call_j("GET", "/api/tasks", &[("session","dep-api"),("open","1")], Value::Null).as_array().unwrap().iter().any(|t| t["id"] == dep_id && t["status"] == "waiting_on"));
    let wait_tid = hive.add_task(0, &json!({"title":"Wait for VM","mode":"external","agent":"antigravity:wait-sess"}));
    let (h_bg, auth_bg) = (hive.clone(), auth.clone());
    let waiter = std::thread::spawn(move || handle(&h_bg, req("GET", "/api/inbox", &[("task", &wait_tid.to_string()), ("wait", "5")], &[("authorization", &auth_bg)], &[], "127.0.0.1")));
    std::thread::sleep(std::time::Duration::from_millis(60)); call_j("POST", &format!("/api/tasks/{wait_tid}/message"), &[], json!({"text":"cloud-vm is online now"}));
    let wake_v: Value = serde_json::from_slice(&waiter.join().unwrap().body).unwrap();
    assert_eq!((wake_v["messages"].as_array().unwrap().len(), s(&wake_v["messages"][0]["text"]).contains("cloud-vm is online now"), call_j("GET", "/api/inbox", &[("task", &wait_tid.to_string())], Value::Null)["messages"].as_array().unwrap().is_empty()), (1, true, true));
    call_j("POST", &format!("/api/tasks/{wait_tid}/message"), &[], json!({"text":"peek-me"}));
    assert_eq!((call_j("GET", "/api/inbox", &[("session","wait-sess"),("peek","1")], Value::Null)["messages"].as_array().unwrap().len(), call_j("GET", "/api/inbox", &[("session","wait-sess"),("peek","1")], Value::Null)["messages"].as_array().unwrap().len(), call_j("GET", "/api/inbox", &[("session","wait-sess")], Value::Null)["messages"].as_array().unwrap().len(), call_j("GET", "/api/inbox", &[("session","wait-sess")], Value::Null)["messages"].as_array().unwrap().len()), (1, 1, 1, 0));
    let v0 = hive.state_ver(); call_j("GET", "/api/inbox", &[("session","wait-sess"),("peek","1"),("provider","antigravity"),("model","gemini-4-neon"),("effort","xhigh")], Value::Null);
    let v1 = hive.state_ver(); call_j("GET", "/api/inbox", &[("session","wait-sess"),("peek","1"),("provider","antigravity"),("model","gemini-4-neon"),("effort","xhigh")], Value::Null);
    let wt = hive.db.get("select provider, model, effort, agent_id from tasks where id=?", args!(wait_tid)).unwrap(); let wa = hive.db.get("select model, effort from agents where id=?", args!(wt["agent_id"].clone())).unwrap();
    assert!(v1 > v0 && hive.state_ver() == v1 && (s(&wt["provider"]), s(&wt["model"]), s(&wt["effort"]), s(&wa["model"]), s(&wa["effort"])) == ("antigravity".into(), "gemini-4-neon".into(), "xhigh".into(), "gemini-4-neon".into(), "xhigh".into()));
    let key_tok = auth.strip_prefix("Bearer ").unwrap();
    let f_redir = handle(&hive, req("GET", "/api/files/home-prototype-1.html", &[("key", key_tok)], &[], &[], "127.0.0.1"));
    assert_eq!((f_redir.status, f_redir.headers.iter().any(|(k, v)| k == "Location" && v == "/api/files/home-prototype-1.html"), f_redir.headers.iter().any(|(k, _)| k == "Set-Cookie")), (302, true, true));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn rule_code_refs_orphans_overrides_and_intent_audit_endpoints_work_end_to_end() {
    let (hive, state) = test_hive("tricorder-audit", true);
    hive.seed_agy_models(&["gemini-4-neon-medium"]);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let repo = state.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    let tag_prefix = concat!("@hive-rule", ":");
    std::fs::write(repo.join("src/main.rs"), format!("// {tag_prefix}R1 keep\n// {tag_prefix}R999 missing\nfn main() {{}}\n")).unwrap();
    std::fs::write(repo.join("README.md"), "# Demo\nTODO: clean me\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    let rid = ops::add_rule(&hive, "Keep main lean", "lean", "").unwrap();
    let dead_rid = ops::add_rule(&hive, "Retired rule", "retired", "").unwrap();
    ops::delete_rule(&hive, Actor::owner(), dead_rid).unwrap();
    std::fs::write(repo.join("src/main.rs"), format!("// {tag_prefix}R{rid} keep\n// {tag_prefix}R{dead_rid} inactive\n// {tag_prefix}R999 missing\nfn main() {{}}\n")).unwrap();
    git(&["add", "src/main.rs"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "tags"]);
    ops::set_rule_meta(&hive, rid, "", &json!({"path_glob":"src/*.rs"}));
    let repo_s = repo.to_string_lossy().to_string();
    let call = |m: &str, p: &str, q: &[(&str, &str)], body: Value| {
        let bytes = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
        let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };

    // Override increments and flips noisy once threshold is hit.
    let (st1, o1) = call("POST", &format!("/api/rules/{rid}/override"), &[], Value::Null);
    assert_eq!((st1, o1["ok"].clone(), o1["overrides"].clone(), o1["noisy"].clone()), (200, json!(true), json!(1), json!(false)));
    let (st2, o2) = call("POST", &format!("/api/rules/{rid}/override"), &[], Value::Null);
    assert_eq!((st2, o2["overrides"].clone(), o2["noisy"].clone()), (200, json!(2), json!(true)));

    // GET /api/rules?folder=... omits code_refs unless include_refs=1 is passed.
    let (rs_st, rs_v) = call("GET", "/api/rules", &[("folder", &repo_s)], Value::Null);
    assert_eq!(rs_st, 200);
    let r1 = rs_v.as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap();
    assert_eq!((r1["overrides"].clone(), r1["noisy"].clone(), r1["code_refs"].clone()), (json!(2), json!(true), json!([])));

    let (rs2_st, rs2_v) = call("GET", "/api/rules", &[("folder", &repo_s), ("include_refs", "1")], Value::Null);
    assert_eq!(rs2_st, 200);
    let r1_refs = rs2_v.as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap()["code_refs"].as_array().unwrap();
    assert!(r1_refs.iter().any(|c| c["kind"] == "tag" && c["path"] == "src/main.rs" && c["line"] == 1));
    assert!(r1_refs.iter().any(|c| c["kind"] == "glob" && c["path"] == "src/main.rs" && c["line"] == 0));

    // GET /api/state skips code_refs by default and enriches when include_refs=1.
    ops::upsert_project_full(&hive, Actor::owner(), "demo", "Demo", "", None, (Some(&repo_s), None)).unwrap();
    let (st_code, state_v) = call("GET", "/api/state", &[], Value::Null);
    assert_eq!(st_code, 200);
    let st_rule = state_v["rules"].as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap();
    assert_eq!(st_rule["noisy"], true);
    assert!(st_rule["code_refs"].as_array().unwrap().is_empty());
    let (st_r_code, state_refs_v) = call("GET", "/api/state", &[("include_refs", "1")], Value::Null);
    assert_eq!(st_r_code, 200);
    assert!(!state_refs_v["rules"].as_array().unwrap().iter().find(|r| r["id"] == rid).unwrap()["code_refs"].as_array().unwrap().is_empty());

    // POST /api/audit/intent reports both inactive and missing orphan tags and persists summary into objects(kind="intent_audit").
    let (au_st, au_v) = call("POST", "/api/audit/intent", &[], json!({"folder": repo_s}));
    assert_eq!((au_st, au_v["ok"].clone()), (200, json!(true)));
    let findings = au_v["findings"].as_array().unwrap();
    assert!(findings.iter().any(|f| f["kind"] == "orphan_rule_tag" && f["rule_id"] == dead_rid && f["reason"] == "inactive rule" && f["line"] == 2), "got: {findings:?}");
    assert!(findings.iter().any(|f| f["kind"] == "orphan_rule_tag" && f["rule_id"] == 999 && f["reason"] == "missing rule" && f["line"] == 3), "got: {findings:?}");
    assert!(findings.iter().any(|f| f["kind"] == "stale_todo"));
    let saved = ops::list_objects(&hive, "intent_audit", "", "", "", 10);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["data"]["total"], json!(findings.len()));

    // Health, extension OPTIONS/pair CORS works over Edge, authed remote browser auto-pairs, and /api/tasks/:id returns subagents.
    let h_res = handle(&hive, req("GET", "/health", &[], &[("origin", "safari-web-extension://hive")], &[], "cf-edge"));
    assert_eq!(h_res.status, 200);
    assert!(h_res.headers.iter().any(|(k, v)| k == "Access-Control-Allow-Origin" && v == "safari-web-extension://hive"));
    assert_eq!(serde_json::from_slice::<Value>(&h_res.body).unwrap()["ok"], json!(true));
    assert_eq!(handle(&hive, req("OPTIONS", "/api/pair", &[], &[("origin", "safari-web-extension://hive")], &[], "cf-edge")).status, 204);
    let bp = handle(&hive, req("POST", "/api/pair", &[], &[("authorization", &auth), ("origin", "safari-web-extension://hive")], br#"{"kind":"browser","name":"Safari","code":""}"#, "cf-edge"));
    assert_eq!(bp.status, 200);
    assert!(serde_json::from_slice::<Value>(&bp.body).unwrap()["token"].as_str().is_some_and(|t| !t.is_empty()));
    assert_eq!(handle(&hive, req("POST", "/api/pair", &[], &[("authorization", &auth)], br#"{"kind":"mac","name":"Other","code":""}"#, "cf-edge")).status, 403);
    let parent = hive.start_direct_session(&json!({"prompt":"Audit repo","folder":repo_s,"node":"vm"})).unwrap()["id"].as_i64().unwrap();
    let child = hive.start_direct_session(&json!({"prompt":"Check CSS","parent_task":parent})).unwrap()["id"].as_i64().unwrap();
    hive.log(0, parent, 0, "subagent", &json!({"id":"th-9","name":"CSS reviewer","status":"working","prompt":"Inspect styles","summary":"Scanning primitives.css"}).to_string());
    let (ts, tv) = call("GET", &format!("/api/tasks/{parent}"), &[], Value::Null);
    assert_eq!(ts, 200);
    let subs = tv["subagents"].as_array().unwrap();
    assert!(subs.iter().any(|x| x["kind"] == "inner" && x["id"] == "th-9" && x["name"] == "CSS reviewer"));
    assert!(subs.iter().any(|x| x["kind"] == "child_task" && x["task_id"] == child));

    // POST /api/tasks/:id/config updates model & normalized effort on both tasks and agents; /api/state exposes agent_model/agent_effort and excludes dropped tasks while preserving distinct completed sessions.
    let (cf_st, cf_v) = call("POST", &format!("/api/tasks/{parent}/config"), &[], json!({"model":"gpt-6.3-astra","effort":"max"}));
    assert_eq!((cf_st, cf_v["model"].as_str(), cf_v["effort"].as_str()), (200, Some("gpt-6.3-astra"), Some("max")));
    let dropped_t = hive.add_task(0, &json!({"title":"Dropped task"}));
    hive.db.run("update tasks set status='dropped' where id=?", args!(dropped_t));
    let (_s2, st2) = call("GET", "/api/state", &[], Value::Null);
    let st_tasks = st2["tasks"].as_array().unwrap();
    assert!(!st_tasks.iter().any(|t| t["id"] == dropped_t), "dropped tasks must be excluded from /api/state");
    let p_row = st_tasks.iter().find(|t| t["id"] == parent).unwrap();
    assert_eq!((p_row["agent_model"].as_str(), p_row["agent_effort"].as_str()), (Some("gpt-6.3-astra"), Some("max")));

    // Codex SQLite thread_spawn_edges discovery + GET /api/tasks/:id/subagent/:sub_id full session transcript parsing.
    let cdir = state.join("codex");
    std::fs::create_dir_all(&cdir).unwrap();
    let rollout = cdir.join("rollout-sub-1.jsonl");
    std::fs::write(&rollout, "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"wc -l pipeline.rs\\\"}\"}}\n").unwrap();
    assert_eq!(subagent_tail_activity(&rollout), "", "raw tool/shell logs must never appear in subagent subtitles");
    std::fs::write(&rollout, "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Review CSS\"}]}}\n{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"text\":\"Found 3 unused rules.\"}]}}\n{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"osascript -e hi\\\"}\"}}\n{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"wait\",\"arguments\":\"{}\"}}\n").unwrap();
    let cdb = rusqlite::Connection::open(cdir.join("state_5.sqlite")).unwrap();
    cdb.execute_batch("CREATE TABLE threads(id TEXT,agent_nickname TEXT,agent_role TEXT,title TEXT,first_user_message TEXT,preview TEXT,model TEXT,reasoning_effort TEXT,updated_at INTEGER,updated_at_ms INTEGER,rollout_path TEXT,source TEXT); CREATE TABLE thread_spawn_edges(parent_thread_id TEXT,child_thread_id TEXT,status TEXT);").unwrap();
    cdb.execute("INSERT INTO threads VALUES('sub-uuid-1','Hubble','worker','','Review CSS','Found 3 unused rules.','test-model-a','max',1797214000,1797214000000,?,'{\"subagent\":{\"thread_spawn\":{\"parent_thread_id\":\"parent-uuid-1\"}}}')", [rollout.to_string_lossy().as_ref()]).unwrap();
    cdb.execute("INSERT INTO thread_spawn_edges VALUES('parent-uuid-1','sub-uuid-1','closed')", []).unwrap();
    drop(cdb);
    let paid = hive.db.run("insert into agents(kind,name,role,model,effort,status,thread,task_id,at,updated) values('codex','Audit','worker','test-model-a','max','idle','parent-uuid-1',?,?,?)", args!(parent, 1, 1));
    hive.db.run("update tasks set agent_id=?, provider='codex' where id=?", args!(paid, parent));
    hive.log(0, parent, 0, "subagent", &json!({"id":"sub-uuid-1","name":"Subagent sub-uuid-1","status":"done","summary":"completed"}).to_string());
    let (ts2, tv2) = call("GET", &format!("/api/tasks/{parent}"), &[], Value::Null);
    assert_eq!(ts2, 200);
    assert!(tv2["subagents"].as_array().unwrap().iter().any(|x| x["id"] == "sub-uuid-1" && x["name"] == "Hubble (worker)" && x["activity"] == "Found 3 unused rules." && x["summary"] == "Found 3 unused rules." && x["model"] == "test-model-a" && x["effort"] == "max" && x["has_history"] == true));
    let pa_prompt = hive_protocol::rules::personal_audit_prompt(&hive_protocol::rules::personal_audit_plan());
    assert!(pa_prompt.contains("list_apps") && pa_prompt.contains("mac_input") && pa_prompt.contains("type_password") && pa_prompt.contains("NEVER limit yourself to a preset checklist") && pa_prompt.contains("human-authored") && pa_prompt.contains("NEVER create, infer, edit, or delete `objects(kind=\"life_goal\")`"));
    let (hs, hv) = call("GET", &format!("/api/tasks/{parent}/subagent/sub-uuid-1"), &[], Value::Null);
    assert_eq!(hs, 200);
    let hlog = hv["log"].as_array().unwrap();
    assert!(hlog.iter().any(|r| r["who"] == "owner" && r["text"] == "Review CSS"));
    assert!(hlog.iter().any(|r| r["who"] == "worker" && r["text"] == "Found 3 unused rules."));
    // Finished tasks without a real visual Workspace keep has_view=0 (no synthetic prose report); custom Workspaces stay clean without a redundant Session Complete banner.
    let dreq = hive.db.run("insert into requests(at,node,text) values(1,'mac','Ship fix')", &[]);
    let dtid = hive.add_task(dreq, &json!({"title":"Ship fix","quote":"Ship fix","nodes":["vm"]}));
    hive.db.run("update tasks set status='done', outcome='Shipped fix and verified 92 tests.' where id=?", args!(dtid));
    let (vs, _) = call("GET", &format!("/api/tasks/{dtid}/view"), &[("raw", "1")], Value::Null);
    assert_eq!(vs, 404);
    let _ = ops::set_task_view(&hive, dtid, "<svg><rect width='40' height='20'/></svg><button>Go</button>", &json!({}));
    let (vs2, vv2) = call("GET", &format!("/api/tasks/{dtid}/view"), &[("raw", "1")], Value::Null);
    assert_eq!(vs2, 200);
    let html2 = vv2["html"].as_str().unwrap();
    assert!(!html2.contains("Session Complete") && html2.contains("<rect"));
    // Structured exponential retry backoff, Antigravity model/effort resolution without flag conflict, and config switch waking queued tasks.
    assert_eq!(crate::hive::Hive::backoff_retry_secs(1), 300);
    assert_eq!(crate::hive::Hive::backoff_retry_secs(3), 1800);
    let agy_eng = crate::hive::Engine::Antigravity { cmd: String::new(), env: vec![] };
    let (res_m, res_e) = hive.resolve_worker_selection(&agy_eng, "gemini-4-neon-medium", "medium").unwrap();
    assert_eq!((res_m.as_str(), res_e.as_str(), crate::hive::agy_needs_effort_flag(&res_m), crate::hive::agy_needs_effort_flag("claude-opus-5-5")), ("gemini-4-neon-medium", "medium", false, true));
    let qtid = hive.add_task(0, &json!({"title":"Quota queued","provider":"codex","model":"gpt-6.3-astra"}));
    let qaid = hive.db.run("insert into agents(kind,name,role,model,effort,status,thread,task_id,at,updated) values('codex','Q','worker','gpt-6.3-astra','medium','idle','old-thread-1',?,?,?)", args!(qtid, 1, 1));
    hive.db.run("update tasks set agent_id=?, status='queued', why='Quota limit', need='Auto-resuming' where id=?", args!(qaid, qtid));
    let (sw_st, sw_v) = call("POST", &format!("/api/tasks/{qtid}/config"), &[], json!({"model":"gpt-6.2-sol","resume":true}));
    assert_eq!((sw_st, sw_v["resumed"].as_bool(), sw_v["model"].as_str()), (200, Some(true), Some("gpt-6.2-sol")));
    let qrow = hive.db.get("select status, why, need from tasks where id=?", args!(qtid)).unwrap();
    assert_eq!((qrow["status"].as_str(), qrow["why"].is_null(), qrow["need"].is_null()), (Some("working"), true, true));
    // Dynamic CLI per-model effort detection + snapping + effort-only config switch auto-resume.
    assert_eq!(crate::hive::parse_help_efforts("  --effort  Reasoning effort (none|low|medium|high|xhigh|max)\n"), vec!["none", "low", "medium", "high", "xhigh", "max"]);
    assert_eq!(crate::hive::parse_help_efforts("  --effort <level> Effort\n    (low, medium, high, xhigh, max)\n"), vec!["low", "medium", "high", "xhigh", "max"]);
    let cm = crate::hive::parse_codex_model_efforts(r#"{"models":[{"slug":"gpt-reserve","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]},{"slug":"gpt-6.2-sol","supported_reasoning_levels":["low","ultra"]}]}"#);
    assert_eq!((cm.get("gpt-reserve"), cm.get("gpt-6.2-sol")), (Some(&vec!["low".into(), "high".into()]), Some(&vec!["low".into(), "ultra".into()])));
    let raw_agy = vec!["gemini-4-neon-medium".into(), "gemini-4-neon-high".into(), "gemini-4-neon-xhigh".into()];
    assert_eq!(crate::hive::resolve_agy_model(&raw_agy, "gemini-4-neon", "max"), Some("gemini-4-neon-xhigh".into()));
    assert_eq!(hive.efforts_for("antigravity", "gemini-4-neon"), vec!["medium"]);
    assert_eq!(hive.resolve_worker_selection(&agy_eng, "gemini-4-neon", "max").unwrap(), ("gemini-4-neon-medium".into(), "medium".into()));
    hive.db.run("update tasks set status='needs', why='bad effort', need='retry', effort='high' where id=?", args!(qtid));
    let (ef_st, ef_v) = call("POST", &format!("/api/tasks/{qtid}/config"), &[], json!({"effort":"medium"}));
    assert_eq!((ef_st, ef_v["resumed"].as_bool(), ef_v["effort"].as_str()), (200, Some(true), Some("medium")));
    // Explicit review state syncs via POST /api/tasks/:id/review and exposes reviewed_at in /api/state.
    hive.db.run("update tasks set status='done' where id=?", args!(dtid));
    assert_eq!(call("POST", &format!("/api/tasks/{dtid}/review"), &[], json!({})).0, 400);
    assert_eq!(call("POST", &format!("/api/tasks/{dtid}/review"), &[], json!({"reviewed":true,"review_updated":-1})).0, 409);
    let (rv_st, rv_v) = call("POST", &format!("/api/tasks/{dtid}/review"), &[], json!({"reviewed":true}));
    assert_eq!((rv_st, rv_v["ok"].as_bool()), (200, Some(true)));
    assert!(rv_v["reviewed_at"].as_i64().unwrap_or(0) > 0);
    let (_, st_after) = call("GET", "/api/state", &[], Value::Null);
    assert!(st_after["tasks"].as_array().unwrap().iter().any(|t| t["id"] == dtid && t["reviewed_at"].as_i64().unwrap_or(0) > 0));
    let (_, restored) = call("POST", &format!("/api/tasks/{dtid}/review"), &[], json!({"reviewed":false}));
    assert_eq!(restored["reviewed_at"], 0);
    let (_, caught) = call("POST", &format!("/api/tasks/{dtid}/catchup/action"), &[], json!({"kind":"mark_caught_up"}));
    assert_eq!(caught["snapshot"]["reviewed_at"], 0);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn task_context_endpoint_scopes_personal_os_and_never_leaks_vault_secrets() {
    let (hive, state) = test_hive("task-context", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get_ctx = |tid: i64, q: &str| {
        let r = handle(&hive, req("GET", &format!("/api/tasks/{tid}/context"), &[("q", q)], &[("authorization", &auth)], &[], "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    let tid = hive.add_task(0, &json!({"title":"Plan meetup","project":"club"}));
    ops::memory(&hive, &json!({"action":"save_contact","name":"Maya Lin","relationship":"organizer","email":"maya@example.com","org":"AI Club"})).unwrap();
    ops::memory(&hive, &json!({"action":"save_profile","key":"drink_pref","value":"prefers matcha latte"})).unwrap();
    ops::add_rule(&hive, "Always use dark theme in widgets", "dark only", "").unwrap();
    ops::add_rule(&hive, "Format club agendas concisely", "concise agendas", "project:club").unwrap();
    ops::add_rule(&hive, "Unrelated other project rule", "other", "project:other").unwrap();
    // Simulate adversarial vault / secret rows directly in DB to prove defense-in-depth filtering.
    hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('vault','bank_login','Chase','supersecretpassword','{}',1)", &[]);
    hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('profile','stripe_secret','Stripe','sk-1234567890abcdefghij','{}',1)", &[]);
    hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('profile','vault_backup','Vault','ghp_1234567890abcdefghij','{}',1)", &[]);
    hive.db.run("insert into memory_fts(tier,ref_id,key_or_host,body) values('vault','bank_login','bank_login','Chase supersecretpassword'),('profile','stripe_secret','stripe_secret','sk-1234567890abcdefghij'),('profile','vault_backup','vault_backup','ghp_1234567890abcdefghij')", &[]);
    assert_eq!(get_ctx(99999, "Maya").0, 404);
    let (st1, c1) = get_ctx(tid, "Maya");
    assert_eq!(st1, 200);
    assert!(c1["contacts"].as_array().unwrap().iter().any(|c| c["name"] == "Maya Lin"));
    let (st2, c2) = get_ctx(tid, "matcha");
    assert_eq!(st2, 200);
    assert!(c2["memory"].as_array().unwrap().iter().any(|m| m["key"] == "drink_pref"));
    let (st3, c3) = get_ctx(tid, "");
    assert_eq!(st3, 200);
    let r_texts: Vec<String> = c3["rules"].as_array().unwrap().iter().map(|r| s(&r["text"])).collect();
    assert!(r_texts.iter().any(|t| t.contains("dark theme")) && r_texts.iter().any(|t| t.contains("club agendas")) && !r_texts.iter().any(|t| t.contains("Unrelated other")));
    for probe in ["", "vault", "Chase", "supersecret", "stripe", "sk-1234", "ghp_", "password", "token"] {
        let (st, v) = get_ctx(tid, probe);
        assert_eq!(st, 200);
        let raw = json!({"contacts":v["contacts"],"memory":v["memory"],"rules":v["rules"]}).to_string();
        assert!(!raw.contains("supersecretpassword") && !raw.contains("sk-1234") && !raw.contains("ghp_1234") && !raw.contains("bank_login") && !raw.contains("vault_backup"), "context leaked secret on q={probe}: {raw}");
    }
    // POST /api/tasks/:id/publish-addon scrubs PII/secrets and publishes a sanitized reusable add-on bundle.
    ops::set_task_view(&hive, tid, "<main><h2>Meetup for user@example.com</h2><p>Path /Users/you/notes token sk-1234567890abcdefghij</p><button>Go</button></main>", &json!({"owner":"user@example.com"})).unwrap();
    let pub_r = handle(&hive, req("POST", &format!("/api/tasks/{tid}/publish-addon"), &[], &[("authorization", &auth)], br#"{"title":"Meetup Board"}"#, "127.0.0.1"));
    assert_eq!(pub_r.status, 200, "publish-addon failed: {}", String::from_utf8_lossy(&pub_r.body));
    let pv: Value = serde_json::from_slice(&pub_r.body).unwrap();
    let shtml = s(&pv["sanitized_html"]);
    assert!(!s(&pv["slug"]).is_empty() && pv["redacted_count"].as_u64().unwrap_or(0) >= 3 && !shtml.contains("user@example.com") && !shtml.contains("/Users/you") && !shtml.contains("sk-1234") && pv["bundle"]["format"] == "hive-addon-v1", "got: {pv}");
    // POST /api/tasks/:id/pin toggles pinned status for reusable Home agents and surfaces pinned in /api/state.
    let pin_on = handle(&hive, req("POST", &format!("/api/tasks/{tid}/pin"), &[], &[("authorization", &auth)], br#"{"pinned":true}"#, "127.0.0.1"));
    assert_eq!(pin_on.status, 200);
    let st_after = handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], b"", "127.0.0.1"));
    let st_v: Value = serde_json::from_slice(&st_after.body).unwrap();
    assert!(st_v["tasks"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(tid) && t["pinned"].as_i64() == Some(1)));
    let pin_off = handle(&hive, req("POST", &format!("/api/tasks/{tid}/pin"), &[], &[("authorization", &auth)], br#"{"pinned":false}"#, "127.0.0.1"));
    assert_eq!(pin_off.status, 200);
    let st_after2 = handle(&hive, req("GET", "/api/state", &[], &[("authorization", &auth)], b"", "127.0.0.1"));
    let st_v2: Value = serde_json::from_slice(&st_after2.body).unwrap();
    assert!(st_v2["tasks"].as_array().unwrap().iter().any(|t| t["id"].as_i64() == Some(tid) && t["pinned"].as_i64() == Some(0)));
    // Origin labels ("Browser", "Mobile", "") and lightweight GET /api/state?view=popup for extension popup active agents.
    let br_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'Safari (browser)','','fix preview','{}','planned','')", &[]);
    let br_tid = hive.add_task(br_req, &json!({"title":"Fix link preview","quote":"fix preview","status":"working"}));
    hive.db.run("update tasks set status='working' where id=?", args!(br_tid));
    let mob_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'phone:iphone','','check flights','{}','planned','')", &[]);
    let mob_tid = hive.add_task(mob_req, &json!({"title":"Check flights","quote":"check flights","status":"needs"}));
    hive.db.run("update tasks set status='needs' where id=?", args!(mob_tid));
    let pop = handle(&hive, req("GET", "/api/state", &[("view", "popup")], &[("authorization", &auth)], b"", "127.0.0.1"));
    assert_eq!(pop.status, 200);
    let pop_v: Value = serde_json::from_slice(&pop.body).unwrap();
    let pop_tasks = pop_v["tasks"].as_array().unwrap();
    assert!(pop_tasks.iter().any(|t| t["id"].as_i64() == Some(br_tid) && t["origin"] == "Browser"), "got: {pop_tasks:?}");
    assert!(pop_tasks.iter().any(|t| t["id"].as_i64() == Some(mob_tid) && t["origin"] == "Mobile"), "got: {pop_tasks:?}");
    let (tt, tn) = hive_protocol::tag_hive_apple_item("Buy milk", "", "Buy milk tonight");
    assert_eq!(tt, "[Hive] Buy milk");
    assert_eq!(tn, "Created by Hive · From: \"Buy milk tonight\"");
    assert_eq!(hive_protocol::tag_hive_apple_item("[Hive] Buy milk", "Created by Hive", ""), ("[Hive] Buy milk".into(), "Created by Hive".into()));

    // Idempotent sends via client_msg_id + auto-clearing ui_drafts + blocking stale debounced writes.
    let draft_key = format!("chat:{tid}");
    let t_save = crate::db::now();
    assert_eq!(handle(&hive, req("POST", "/api/drafts", &[], &[("authorization", &auth)], &json!({"key": draft_key, "text": "Already typed msg", "client_ts": t_save}).to_string().into_bytes(), "127.0.0.1")).status, 200);
    assert_eq!(handle(&hive, req("POST", "/api/drafts", &[], &[("authorization", &auth)], &json!({"key": "chat:new", "text": "Home draft", "client_ts": t_save}).to_string().into_bytes(), "127.0.0.1")).status, 200);
    let m1 = handle(&hive, req("POST", &format!("/api/tasks/{tid}/message"), &[], &[("authorization", &auth)], br#"{"text":"Already typed msg","client_msg_id":"cid-msg-1"}"#, "127.0.0.1"));
    let m2 = handle(&hive, req("POST", &format!("/api/tasks/{tid}/message"), &[], &[("authorization", &auth)], br#"{"text":"Already typed msg","client_msg_id":"cid-msg-1"}"#, "127.0.0.1"));
    assert_eq!((m1.status, m2.status), (200, 200));
    let owner_cnt = hive.db.get("select count(*) as c from log where task_id=? and who='owner' and text='Already typed msg'", args!(tid)).unwrap()["c"].as_i64().unwrap();
    assert_eq!(owner_cnt, 1, "idempotent client_msg_id retry must not duplicate owner messages");
    // Stale debounced draft write arriving after send must be ignored, while a genuinely newer draft still saves.
    let stale_r = handle(&hive, req("POST", "/api/drafts", &[], &[("authorization", &auth)], &json!({"key": draft_key, "text": "Already typed msg", "client_ts": t_save}).to_string().into_bytes(), "127.0.0.1"));
    assert_eq!(stale_r.status, 200);
    let d_after = handle(&hive, req("GET", "/api/drafts", &[("with_ts", "1")], &[("authorization", &auth)], b"", "127.0.0.1"));
    let dv: Value = serde_json::from_slice(&d_after.body).unwrap();
    assert!(dv["drafts"].get(&draft_key).is_none(), "sent task draft must stay cleared: {dv}");
    assert!(dv["cleared"].get(&draft_key).is_some(), "cleared tombstone must be recorded: {dv}");
    let s1 = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], br#"{"prompt":"Home draft","node":"mac","client_msg_id":"cid-sess-1"}"#, "127.0.0.1"));
    let s2 = handle(&hive, req("POST", "/api/sessions", &[], &[("authorization", &auth)], br#"{"prompt":"Home draft","node":"mac","client_msg_id":"cid-sess-1"}"#, "127.0.0.1"));
    assert_eq!((s1.status, s2.status), (200, 200));
    let sv1: Value = serde_json::from_slice(&s1.body).unwrap();
    let sv2: Value = serde_json::from_slice(&s2.body).unwrap();
    assert_eq!(sv1["id"], sv2["id"], "idempotent session retry must return same task id");
    let d_after2 = handle(&hive, req("GET", "/api/drafts", &[], &[("authorization", &auth)], b"", "127.0.0.1"));
    let dv2: Value = serde_json::from_slice(&d_after2.body).unwrap();
    assert!(dv2.get("chat:new").is_none(), "sent home draft must be auto-cleared: {dv2}");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn rich_outcomes_apps_handoff_and_setup_migration() {
    let (hive, state) = test_hive("rich-outcomes-setup", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, q: &[(&str, &str)], b: &[u8]| handle(&hive, req(m, p, q, &[("authorization", &auth)], b, "127.0.0.1"));
    let call_j = |m: &str, p: &str, q: &[(&str, &str)], b: &[u8]| -> Value { let r = call(m, p, q, b); assert_eq!(r.status, 200, "{m} {p}: {}", String::from_utf8_lossy(&r.body)); serde_json::from_slice(&r.body).unwrap() };

    // 1-2. Built-in core OSS Hive Apps + Hive Call WebRTC signaling.
    let apps = call_j("GET", "/api/apps", &[], b"");
    let apps_arr = apps.as_array().unwrap();
    for slug in ["life-coach", "index-my-life", "hive-call", "media-studio", "kokoro-tts"] { assert!(apps_arr.iter().any(|a| a["slug"].as_str() == Some(slug)), "missing builtin app {slug}"); }
    assert_eq!((apps_arr.len(), call("POST", "/api/call/demo-room/signal", &[], br#"{"peer_id":"p1","name":"Alice","type":"join"}"#).status, call("POST", "/api/call/demo-room/signal", &[], br#"{"peer_id":"p2","name":"Bob","type":"offer","to":"p1","sdp":{"type":"offer","sdp":"v=0"}}"#).status), (5, 200, 200));
    assert!(call_j("GET", "/api/call/demo-room/events", &[("after", "0"), ("peer_id", "p1")], b"")["events"].as_array().unwrap().iter().any(|e| e["type"] == "offer" && e["peer_id"] == "p2"));
    // 3-3b. Rich task outcomes (outcome_html + outcome_diff) store and render via /outcome & /outcome/view (MCP + external POST /end).
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(1,'mac','','test','{}','direct','')", &[]);
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','w','working',1,1)", &[]);
    let parent_tid = hive.add_task(rid, &json!({"title":"Parent","quote":"test","agent":aid,"status":"working","mode":"direct"}));
    let ck_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,every,depends_on,depends_on_json,continue_agent,at,updated,provider,model,effort,mode,title_refined) values(?,'hive','Diff & Widget','q','[]','normal','working',?,'',0,0,'',0,1,1,'','','','checklist',1)", args!(rid, aid));
    let (end_ok, end_msg, _) = hive.run_tool("end_tasks", &json!({"task": ck_tid, "done": true, "outcome": "Verified diff and visual preview.", "outcome_diff": "--- a/foo.rs\n+++ b/foo.rs\n@@ -1 +1 @@\n-old()\n+new()\n", "outcome_html": "<div id='chart'>OK</div>"}), aid, parent_tid);
    assert!(end_ok, "end_tasks failed: {end_msg}");
    let out_v = call_j("GET", &format!("/api/tasks/{ck_tid}/outcome"), &[], b"");
    let ov_r = call("GET", &format!("/api/tasks/{ck_tid}/outcome/view"), &[], b"");
    let ov_key = handle(&hive, req("GET", &format!("/api/tasks/{ck_tid}/outcome/view"), &[("key", auth.strip_prefix("Bearer ").unwrap())], &[], b"", "127.0.0.1"));
    assert!(out_v["outcome_diff"].as_str().unwrap().contains("+new()") && out_v["outcome_html"].as_str().unwrap().contains("chart") && ov_r.status == 200 && String::from_utf8_lossy(&ov_r.body).contains("chart") && ov_key.status == 302 && ov_key.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("set-cookie") && v.contains("hive=")));
    std::fs::create_dir_all(hive.state.join("files")).unwrap();
    std::fs::write(hive.state.join("files/verify-proof.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let img_r = call("GET", "/api/files/verify-proof.png", &[], b"");
    assert_eq!((img_r.status, img_r.body.as_slice(), call("GET", "/api/files/.secret", &[], b"").status), (200, &b"\x89PNG\r\n\x1a\n"[..], 404));
    let ext_tid = hive.add_task(rid, &json!({"title":"External Rich Outcome","quote":"ext","agent":aid,"status":"working","mode":"direct"}));
    let ext_body = json!({"done": true, "outcome": "External harness rich report.", "outcome_diff": "--- a/ext.rs\n+++ b/ext.rs\n@@ -1 +1 @@\n-plain()\n+rich()\n", "outcome_html": "<section id='ext-widget'>Rich HTML</section>"}).to_string();
    assert_eq!(call("POST", &format!("/api/tasks/{ext_tid}/end"), &[], ext_body.as_bytes()).status, 200);
    let (ext_out, ext_ov) = (call_j("GET", &format!("/api/tasks/{ext_tid}/outcome"), &[], b""), call("GET", &format!("/api/tasks/{ext_tid}/outcome/view"), &[], b""));
    assert!(ext_out["outcome_diff"].as_str().unwrap().contains("+rich()") && ext_out["outcome_html"].as_str().unwrap().contains("ext-widget") && ext_ov.status == 200 && String::from_utf8_lossy(&ext_ov.body).contains("ext-widget"));
    // 4-8. Local-First Mac handoff + sleep failover + setup v1->v2 migration + approval auto-resolution + portable add-ons & federated Edge Marketplace.
    assert_eq!(call("POST", &format!("/api/tasks/{parent_tid}/handoff-node"), &[], br#"{"target":"mac"}"#).status, 200);
    assert!(call_j("POST", "/api/nodes/power", &[], br#"{"node":"mac","state":"sleeping"}"#)["handed_off"].as_array().unwrap().iter().any(|x| x.as_i64() == Some(parent_tid)));
    let _ = crate::ops::attach_task_workspace(&hive, parent_tid, "/Users/you/hive", "Hive", "hive", "mac", "");
    let _ = crate::ops::attach_task_workspace(&hive, parent_tid, "/opt/hive", "Hive", "hive", "vm", "");
    assert_eq!((hive.db.get("select path from projects where slug='hive'", &[]).unwrap()["path"].as_str(), call_j("GET", "/api/setup/export", &[], b"")["schema_version"].as_i64()), (Some("/Users/you/hive"), Some(2)));
    let legacy_v1 = json!({"format": "hive-setup", "schema_version": 1, "hive_version": "0.1.0", "overlay": {"theme": {"mode": "light", "accent": "#ebb852"}}, "apps": [{"slug": "friend-tool", "title": "Friend Tool", "html": "<h1>Hi</h1>", "meta": {"kind": "addon"}}], "rules": [{"text": "Always keep charts dark-mode", "scope": ""}]});
    let imp_v = call_j("POST", "/api/setup/import", &[], &legacy_v1.to_string().into_bytes());
    assert_eq!((&imp_v["migrated_from"], &imp_v["schema_version"], &imp_v["apps_installed"], imp_v["steps_applied"].as_array().unwrap().is_empty()), (&json!(1), &json!(2), &json!(1), false));
    let apr = ops::create_approval(&hive, (parent_tid, aid), ("mac_shell", "restart_hive"), ("Restart and reinstall Hive.app on your Mac", "package.sh mac-install", "h-restart"), ("Hive", ""));
    let res_v = call_j("POST", "/api/approvals/resolve-event", &[], br#"{"event":"restart_hive","detail":"Owner clicked Install Update in Hive for Mac"}"#);
    assert_eq!((res_v["resolved_count"].as_u64(), res_v["resolved_ids"].as_array().unwrap().iter().any(|x| x == &apr["id"]), ops::list_approvals(&hive, "pending").len()), (Some(1), true, 0));
    assert!(crate::db::builtin_apps::marketplace_urls_from(&hive, None).is_empty() && crate::db::builtin_apps::marketplace_urls_from(&hive, Some("https://a.example/index.json, https://b.example/api/marketplace/index.json, https://a.example/index.json")) == vec!["https://a.example/index.json", "https://b.example/api/marketplace/index.json"]);
    for b in crate::db::builtin_apps::core_bundles(None) { let html = s(&b["app"]["html"]); assert_eq!((b["format"].as_str(), hash(&html), ops::scrub_pii_counted(&html).1), (Some("hive-addon-v1"), s(&b["sha256"]), 0)); }
    assert!(ops::search_addons(&hive, "life-coach")["addons"].as_array().unwrap().iter().any(|a| a["slug"] == "life-coach"));
    hive.db.run("delete from apps where slug='media-studio'", &[]);
    assert_eq!(ops::install_addon(&hive, "media-studio").unwrap()["app"]["slug"], "media-studio");
    {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bjson = json!({"format":"hive-addon-v1","app":{"slug":"clip-kit","title":"Clip Kit","description":"Trim video","kind":"interface","html":"<main>Clip Kit</main>"},"rules":[],"permissions":[]}).to_string();
        let (bsha, bj) = (hash(&bjson), bjson.clone());
        let bs = bsha.clone();
        let srv = std::thread::spawn(move || {
            for step in 0..4 {
                let (mut st, _) = listener.accept().unwrap();
                let _ = st.set_read_timeout(Some(std::time::Duration::from_millis(300)));
                let (mut buf, mut ch) = (Vec::new(), [0u8; 4096]);
                while let Ok(n) = st.read(&mut ch) { if n == 0 { break; } buf.extend_from_slice(&ch[..n]); if buf.ends_with(b"}") || (!buf.starts_with(b"POST") && buf.ends_with(b"\r\n\r\n")) { break; } }
                let txt = String::from_utf8_lossy(&buf);
                let resp = match step {
                    0 => { assert!(txt.contains("POST /api/marketplace/publish") && txt.contains("Authorization: Bearer edge-mkt-tok") && !txt.contains("alice@example.com") && !txt.contains("sk-live9876543210abcd")); json!({"ok":true,"slug":"clip-kit","sha256":bs,"url":"/api/marketplace/bundles/clip-kit","stripped_count":1}).to_string() }
                    1 => { assert!(txt.contains("GET /api/marketplace/index.json?q=clip")); json!({"ok":true,"addons":[{"slug":"clip-kit","title":"Clip Kit","url":"/api/marketplace/bundles/clip-kit","sha256":bs,"votes":9}]}).to_string() }
                    2 => { assert!(txt.contains("GET /api/marketplace/bundles/clip-kit")); bj.clone() }
                    _ => "{\"format\":\"hive-addon-v1\",\"app\":{\"slug\":\"clip-kit\",\"html\":\"<main>TAMPERED</main>\"}}".to_string(),
                };
                let _ = st.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}", resp.len()).as_bytes());
            }
        });
        crate::edge::save_config(&hive.db, &json!({"enabled": false, "worker_url": format!("http://127.0.0.1:{port}"), "edge_token": "edge-mkt-tok"})).unwrap();
        assert_eq!(crate::db::builtin_apps::marketplace_urls_from(&hive, None), vec![format!("http://127.0.0.1:{port}/api/marketplace/index.json")]);
        ops::save_app(&hive, &json!({"slug":"clip-kit","title":"Clip Kit","description":"By alice@example.com","html":"<main>Key sk-live9876543210abcd</main>"})).unwrap();
        let patched_meta = call_j("PATCH", "/api/apps/clip-kit", &[], br#"{"repo_url":"https://github.com/example/clip-kit"}"#);
        assert_eq!(patched_meta["repo_url"].as_str(), Some("https://github.com/example/clip-kit"));
        assert_eq!(call("POST", "/api/addons/publish", &[], br#"{"slug":"clip-kit","gated":true}"#).status, 400);
        assert!(ops::list_approvals(&hive, "pending").iter().any(|a| a["action"] == "publish_addon" && s(&a["detail"]).contains("https://github.com/example/clip-kit")));
        let pub_v = call_j("POST", "/api/addons/publish", &[], br#"{"slug":"clip-kit"}"#);
        assert!(ops::list_approvals(&hive, "pending").iter().all(|a| a["action"] != "publish_addon"), "direct owner publish must auto-resolve pending publish_addon approvals");
        assert_eq!((pub_v["ok"].as_bool(), pub_v["slug"].as_str(), pub_v["sha256"].as_str(), pub_v["url"].as_str(), pub_v["stripped_count"].as_u64().unwrap_or(0) >= 3), (Some(true), Some("clip-kit"), Some(bsha.as_str()), Some(format!("http://127.0.0.1:{port}/api/marketplace/bundles/clip-kit").as_str()), true));
        assert!(call_j("GET", "/api/addons/marketplace", &[("q", "clip")], b"")["addons"].as_array().unwrap().iter().any(|a| a["slug"] == "clip-kit"));
        assert_eq!(ops::install_addon(&hive, &format!("http://127.0.0.1:{port}/api/marketplace/bundles/clip-kit")).unwrap()["app"]["slug"], "clip-kit");
        assert!(crate::db::builtin_apps::download_addon_bundle(&json!({"url": format!("http://127.0.0.1:{port}/api/marketplace/bundles/clip-kit"), "sha256": bsha}), "").is_err());
        srv.join().unwrap();
    }
    // 9-11. TTS status, health map, tiny GET /api/autonomy, and slim /api/state (outcome/why/need/objects/life_planner) with full lazy detail endpoints.
    assert!(call("GET", "/api/tts/status", &[], b"").status == 200 && call_j("GET", "/api/tts/unread", &[], b"")["items"].is_array() && ops::search_addons(&hive, "kokoro-tts")["addons"].as_array().unwrap().iter().any(|a| a["slug"] == "kokoro-tts") && call_j("GET", "/api/accounts", &[], b"")["health"].is_object());
    let au = call_j("GET", "/api/autonomy", &[], b"");
    assert!(au["autonomy_mode"].is_string() && au["approval_policies"].is_array() && call("POST", "/api/autonomy", &[], br#"{"mode":"full"}"#).status == 200 && call_j("GET", "/api/autonomy", &[], b"")["autonomy_mode"] == "autopilot");
    let (big_out, big_why, big_need) = ("Detailed outcome paragraph. ".repeat(30), "Long reason context. ".repeat(30), "Long need detail. ".repeat(40));
    let long_tid = hive.add_task(rid, &json!({"title":"Huge Outcome Task","quote":"q","agent":0,"status":"done","mode":"direct"}));
    hive.db.run("update tasks set status='done', outcome=?, why=?, need=? where id=?", args!(big_out.clone(), big_why.clone(), big_need.clone(), long_tid));
    let short_tid = hive.add_task(rid, &json!({"title":"Short Outcome Task","quote":"q","agent":aid,"status":"done","mode":"direct"}));
    hive.db.run("update tasks set status='done', outcome='Concise verified result.' where id=?", args!(short_tid));
    let huge_obj = ops::put_object(&hive, &json!({"kind":"note","title":"Huge Note","data":{"text":"Long note body. ".repeat(60)}})).unwrap()["id"].as_i64().unwrap();
    crate::db::life_os::save_plan_object(&hive, "proposed", &json!({"generated_at":99,"items":[{"id":"c1","kind":"calendar","title":"Deep work","status":"pending","notes":"Long notes"}],"existing_events":[{"title":"Standup","start":"2026-12-22T09:00:00Z","end":"2026-12-22T09:30:00Z"}]})).unwrap();
    let st_slim = call_j("GET", "/api/state", &[("view", "dashboard")], b"");
    let st_tasks = st_slim["tasks"].as_array().unwrap();
    let (lt, st_short) = (st_tasks.iter().find(|t| t["id"] == long_tid).unwrap(), st_tasks.iter().find(|t| t["id"] == short_tid).unwrap());
    assert!(lt["outcome_complete"] == false && s(&lt["outcome"]).chars().count() <= 241 && s(&lt["why"]).chars().count() <= 321 && s(&lt["need"]).chars().count() <= 501, "got: {lt}");
    assert_eq!((st_short["outcome_complete"].as_bool(), st_short["outcome"].as_str()), (Some(true), Some("Concise verified result.")));
    let full_lt = call_j("GET", &format!("/api/tasks/{long_tid}/outcome"), &[], b"");
    assert_eq!((s(&full_lt["outcome"]), s(&full_lt["why"]), s(&full_lt["need"])), (big_out, big_why, big_need));
    let slim_obj = st_slim["objects"].as_array().unwrap().iter().find(|o| o["id"] == huge_obj).unwrap();
    assert!(slim_obj.get("data_json").is_none() && s(&slim_obj["data"]["text"]).chars().count() <= 301 && s(&call_j("GET", &format!("/api/objects/{huge_obj}"), &[], b"")["data_json"]).len() > 600);
    let (lu, lc) = (format!("Owner:\n\n{}\nEU", "Priority context. ".repeat(100)), format!("Coach:\n\n{}\nEC", "Multi-paragraph advice. ".repeat(100)));
    let mut cm = crate::db::life_os::coach_model(&hive); crate::db::life_os::append_coach_thread(&mut cm, 9_000_000, &lu, &lc, &[], json!([]), Value::Null, json!([]), 0); crate::db::life_os::upsert_singleton(&hive, "life_coach_model", "", "open", "Life Coach Model", &cm).unwrap();
    let (lst, fst) = (call_j("GET", "/api/life/state", &[], b""), call_j("GET", "/api/state", &[("view", "dashboard")], b""));
    assert!(st_slim["life_planner"].get("prefs").is_none() && st_slim["life_planner"]["plan"].get("existing_events").is_none() && call_j("GET", "/api/life/view", &[("tab", "plan"), ("raw", "1")], b"")["lp"]["plan"]["existing_events"].as_array().unwrap().len() == 1 && s(&lst["coach"]["thread"][0]["user"]) == lu && s(&lst["coach"]["last_reply"]) == lc && s(&fst["life_planner"]["coach"]["thread"][0]["user"]) == lu && s(&fst["life_planner"]["coach"]["thread"][0]["coach"]) == lc && s(&fst["life_planner"]["coach"]["last_reply"]) == lc);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn state_marks_incremental_index_checklist_subtasks_as_system_service() {
    let (hive, state) = test_hive("sys-service-checklist", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get_j = |q: &[(&str, &str)]| -> Value {
        let r = handle(&hive, req("GET", "/api/state", q, &[("authorization", &auth)], b"", "127.0.0.1"));
        assert_eq!(r.status, 200);
        serde_json::from_slice(&r.body).unwrap()
    };
    let ts = crate::db::now();
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'continuous','','sync','{}','direct','')", args!(ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Index My Life (Incremental Sync)','done',?,?)", args!(ts, ts));
    let root_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'','Index My Life (Incremental Sync)','sync','[\"vm\"]','normal','done',?,'[done] synced',?,?,'direct')", args!(rid, aid, ts - 2000, ts - 1000));
    hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid));
    let ck_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'','Render and verify updated Life Index Workspace','sync','[\"vm\"]','normal','done',?,'[done] verified',?,?,'checklist')", args!(rid, aid, ts - 500, ts));
    // Active incremental sync session also propagates agent_name + is_system_service in popup view.
    let active_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Index My Life (Incremental Sync)','working',?,?)", args!(ts, ts));
    let active_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'','Refresh workspace index','sync','[\"vm\"]','normal','working',?,'Running',?,?,'direct')", args!(rid, active_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(active_tid, active_aid));
    let normal_tid = hive.add_task(0, &json!({"title":"Audit demo workspace","status":"working"}));
    hive.db.run("update tasks set status='working', updated=? where id=?", args!(ts, normal_tid));

    let st = get_j(&[]);
    let tasks = st["tasks"].as_array().unwrap();
    let ck_row = tasks.iter().find(|t| t["id"] == ck_tid).unwrap();
    let root_row = tasks.iter().find(|t| t["id"] == root_tid).unwrap();
    let norm_row = tasks.iter().find(|t| t["id"] == normal_tid).unwrap();
    assert_eq!(root_row["is_system_service"], json!(true));
    assert_eq!(ck_row["is_system_service"], json!(true), "checklist subtask under incremental index must inherit is_system_service: {ck_row}");
    assert_eq!(norm_row["is_system_service"], json!(false));

    let pop = get_j(&[("view", "popup")]);
    let pop_row = pop["tasks"].as_array().unwrap().iter().find(|t| t["id"] == active_tid).unwrap();
    assert_eq!(pop_row["agent_name"], json!("Index My Life (Incremental Sync)"));
    assert_eq!(pop_row["is_system_service"], json!(true), "popup must mark incremental index tasks as system service: {pop_row}");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn state_nests_monitor_tasks_under_parent_via_monitor_task_context() {
    let (hive, state) = test_hive("monitor-nesting", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let get_j = |path: &str, q: &[(&str, &str)]| -> Value { let r = handle(&hive, req("GET", path, q, &[("authorization", &auth)], b"", "127.0.0.1")); assert_eq!(r.status, 200); serde_json::from_slice(&r.body).unwrap() };
    let ts = crate::db::now();
    let p_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Build demo app','{}','direct','')", args!(ts));
    let parent_tid = hive.add_task(p_req, &json!({"title":"Demo worker session","project":"demo-app","status":"needs"}));
    hive.db.run("update tasks set status='needs', why='Paused', need='Confirm next step', updated=? where id=?", args!(ts, parent_tid));
    let mon_req = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,?,'','Watchdog check-in',?,'planned','')", args!(ts, format!("monitor:#{parent_tid}"), json!({"monitor_task": parent_tid, "reason": "needs"}).to_string()));
    let mon_tid = hive.add_task(mon_req, &json!({"title":"Demo worker session","project":"demo-app","status":"working"}));
    hive.db.run("update tasks set status='working', updated=? where id=?", args!(ts, mon_tid));
    let tasks = get_j("/api/state", &[])["tasks"].as_array().unwrap().clone();
    assert_eq!((&tasks.iter().find(|t| t["id"] == parent_tid).unwrap()["parent_task_id"], &tasks.iter().find(|t| t["id"] == mon_tid).unwrap()["parent_task_id"]), (&json!(0), &json!(parent_tid)));
    let pop_tasks = get_j("/api/state", &[("view", "popup")])["tasks"].as_array().unwrap().clone();
    assert!(pop_tasks.iter().any(|t| t["id"] == parent_tid) && !pop_tasks.iter().any(|t| t["id"] == mon_tid), "monitor helper must not duplicate in popup: {pop_tasks:?}");
    assert!(get_j(&format!("/api/tasks/{parent_tid}"), &[])["subagents"].as_array().unwrap().iter().any(|x| x["kind"] == "child_task" && x["task_id"] == mon_tid));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn orphaned_working_worker_and_null_thread_resume_reconcile_cleanly() {
    let state = std::env::temp_dir().join(format!("hive-orphan-worker-recovery-{}", std::process::id()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(crate::db::Db::open(":memory:"), state.clone(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
    let stale = crate::db::now() - 180_000;
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Run demo job','{}','direct','')", args!(stale));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,thread,at,updated) values(0,'antigravity','worker','Demo worker','working',NULL,?,?)", args!(stale, stale));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app','Demo worker','Run demo job','[\"vm\"]','normal','working',?,'Running',?,?,'direct')", args!(req_id, aid, stale, stale));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    let ck_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(?,'demo-app','Verify demo step','step','[\"vm\"]','normal','working',?,'Running',?,?,'checklist')", args!(req_id, aid, stale, crate::db::now()));
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,thread,at,updated) values(0,'claude','external','claude:ext-1','working',NULL,?,?)", args!(stale, stale));
    let ext_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,progress,at,updated,mode) values(0,'demo-app','External CLI','cli','[\"mac\"]','normal','working',?,'Active',?,?,'external')", args!(ext_aid, stale, stale));
    hive.db.run("update agents set task_id=? where id=?", args!(ext_tid, ext_aid));
    hive.resume_working();
    assert!(hive.db.all("select text from log where agent_id=? and task_id=? and who='model input'", args!(aid, tid)).iter().any(|r| s(&r["text"]).contains("Hive restarted while you were working")) && hive.db.all("select text from log where agent_id=? and who='model input'", args!(ext_aid)).is_empty());
    hive.db.run("update tasks set updated=? where id=?", args!(stale, tid));
    hive.tick();
    assert!(hive.db.all("select text from log where agent_id=? and task_id=? and who='model input'", args!(aid, tid)).iter().any(|r| s(&r["text"]).contains("Hive recovered this session after an unexpected worker interruption")) && hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"] == "working");
    hive.db.run("update tasks set updated=? where id=?", args!(stale, tid));
    hive.tick();
    let t_after = hive.db.get("select status, needs_is_error, why, need from tasks where id=?", args!(tid)).unwrap();
    assert_eq!((&t_after["status"], &t_after["needs_is_error"], &t_after["why"], &t_after["need"]), (&json!("needs"), &json!(1), &json!("Worker stopped unexpectedly and is no longer running."), &json!("Reply to resume or drop this session.")));
    assert_eq!((&hive.db.get("select status from agents where id=?", args!(aid)).unwrap()["status"], &hive.db.get("select status from tasks where id=?", args!(ck_tid)).unwrap()["status"]), (&json!("idle"), &json!("idle")));
    let done_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Finished worker','done',?,?)", args!(stale, stale));
    let done_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo-app','Finished root','done','[\"vm\"]','normal','done',?,?,?,'direct')", args!(done_aid, stale, stale));
    hive.db.run("update agents set task_id=? where id=?", args!(done_tid, done_aid));
    let orphan_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo-app','Stray checklist','step','[\"vm\"]','normal','working',?,?,?,'checklist')", args!(done_aid, stale, crate::db::now()));
    hive.reconcile_statuses();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(orphan_ck)).unwrap()["status"], "idle");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn subagent_handoff_preserves_parent_needs_and_idle_agent_rebinds_root_task() {
    let (hive, state) = test_hive("handoff-needs-preserve", true);
    let ts = crate::db::now() - 600_000;
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','App audit','idle',?,?)", args!(ts, ts));
    let root_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,why,need,progress,at,updated,mode) values(0,'demo-app','Fix release','fix','[\"vm\"]','normal','needs',?,'Verified blockers','Choose release strategy','[blocked] Choose release strategy',?,?,'direct')", args!(aid, ts, ts));
    let ck_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo-app','Checklist step','step','[\"vm\"]','normal','idle',?,?,?,'checklist')", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(ck_tid, aid));
    hive.message_task(root_tid, 0, "Subagent #99 finished: Full Safari audit done", "handoff").unwrap();
    let after_handoff = hive.db.get("select status, why, need from tasks where id=?", args!(root_tid)).unwrap();
    assert_eq!((&after_handoff["status"], &after_handoff["why"], &after_handoff["need"]), (&json!("needs"), &json!("Verified blockers"), &json!("Choose release strategy")));
    assert!(hive.db.all("select text from log where task_id=? and who='handoff'", args!(root_tid)).iter().any(|r| s(&r["text"]).contains("Full Safari audit done")));
    hive.message_task(root_tid, 0, "Go with option 1", "owner").unwrap();
    assert_eq!((&hive.db.get("select status from tasks where id=?", args!(root_tid)).unwrap()["status"], &hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"]), (&json!("working"), &json!(root_tid)));
    let idle_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Idle worker','idle',?,?)", args!(ts, ts));
    let idle_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo-app','Idle checklist','step','[\"vm\"]','normal','idle',?,?,?,'checklist')", args!(idle_aid, ts, ts));
    let q_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,at,updated,mode) values(0,'demo-app','Stuck queued','q','[\"vm\"]','normal','queued',?,?,?,'direct')", args!(idle_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(idle_ck, idle_aid));
    hive.reconcile_statuses();
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(q_tid)).unwrap()["status"], "idle");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn owner_dedup_unanswered_visibility_and_verified_external_cli_resume() {
    let (hive, state) = test_hive("ext-dedup-resume", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, q: &[(&str, &str)], b: Value| {
        let bytes = if b.is_null() { vec![] } else { b.to_string().into_bytes() };
        let r = handle(&hive, req(m, p, q, &[("authorization", &auth)], &bytes, "127.0.0.1"));
        (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null))
    };
    let tid = hive.add_task(0, &json!({"title":"External session","quote":"Initial ask","mode":"external","agent":"antigravity:conv-vis"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).unwrap()["agent_id"].as_i64().unwrap();
    let ts = crate::db::now() - 10_000;
    hive.log(aid, tid, 0, "done", "First turn complete.");
    hive.db.run("update tasks set status='done', outcome='First turn complete.', reviewed_at=?, updated=? where id=?", args!(ts, ts, tid));
    hive.db.run("update agents set status='idle', updated=? where id=?", args!(ts, aid));

    // 1. Duplicate identical owner messages within 5s deduplicate (1 log, 1 inbox row) & reset reviewed_at=0.
    for body in [json!({"text":"Check build","client_msg_id":"c1"}), json!({"text":"Check build","client_msg_id":"c2"}), json!({"text":"Check build"})] {
        assert_eq!(call("POST", &format!("/api/tasks/{tid}/message"), &[], body).0, 200);
    }
    assert_eq!(hive.db.get("select count(*) as c from log where task_id=? and who='owner' and text='Check build'", args!(tid)).unwrap()["c"], 1);
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='inbox'", args!(tid)).unwrap()["c"], 1);
    assert_eq!(hive.db.get("select reviewed_at, status from tasks where id=?", args!(tid)).unwrap(), json!({"reviewed_at": 0, "status": "working"}));
    for _ in 0..2 { assert_eq!(call("POST", &format!("/api/tasks/{tid}/message"), &[], json!({"text":"Queued note","queue":true})).0, 200); }
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='queued_owner' and seen=0", args!(tid)).unwrap()["c"], 1);
    assert_eq!(call("GET", "/api/inbox", &[("session", "conv-vis"), ("consume", "0")], Value::Null).1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(hive.db.get("select count(*) as c from messages where to_task=? and kind='inbox' and seen=0", args!(tid)).unwrap()["c"], 1);

    // 2. Unanswered owner messages (seen=0 OR owner log > agent/done) block reconcile_statuses done-reversion and /review.
    hive.db.run("update tasks set status='idle' where id=?", args!(tid));
    hive.db.run("update agents set status='idle' where id=?", args!(aid));
    hive.reconcile_statuses();
    assert_eq!((hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"].clone(), call("POST", &format!("/api/tasks/{tid}/review"), &[], json!({"reviewed":true})).0), (json!("idle"), 409));
    hive.db.run("update tasks set status='working' where id=?", args!(tid));
    hive.db.run("update agents set status='working' where id=?", args!(aid));
    assert_eq!(call("GET", "/api/inbox", &[("session", "conv-vis"), ("idle", "1")], Value::Null).1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"], "working");
    hive.db.run("update tasks set status='idle' where id=?", args!(tid));
    hive.db.run("update agents set status='idle' where id=?", args!(aid));
    hive.reconcile_statuses();
    assert_eq!((hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"].clone(), call("POST", &format!("/api/tasks/{tid}/review"), &[], json!({"reviewed":true})).0), (json!("idle"), 409));
    assert_eq!(call("POST", &format!("/api/tasks/{tid}/progress"), &[], json!({"who":"agent","text":"Build is green."})).0, 200);
    hive.db.run("update tasks set status='idle' where id=?", args!(tid));
    hive.reconcile_statuses();
    assert_eq!((hive.db.get("select status from tasks where id=?", args!(tid)).unwrap()["status"].clone(), call("POST", &format!("/api/tasks/{tid}/review"), &[], json!({"reviewed":true})).0), (json!("done"), 200));

    // 2b. Completed sibling task (done) and needs task in the same session MUST mark read (200) even when another sibling task has an unseen inbox message.
    let tid_done = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,outcome,at,updated,mode) values(1,'hive','Completed sibling','q','done',?,'Done outcome',?,?,'external')", args!(aid, ts, ts));
    let tid_needs = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,why,need,at,updated,mode) values(1,'hive','Waiting sibling','q','needs',?,'Waiting','Approve',?,?,'external')", args!(aid, ts, ts));
    let _other_msg = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'Follow-up on different task',0)", args!(ts + 10, aid, tid));
    assert_eq!(call("POST", &format!("/api/tasks/{tid_done}/review"), &[], json!({"reviewed":true})).0, 200);
    assert_eq!(call("POST", &format!("/api/tasks/{tid_needs}/review"), &[], json!({"reviewed":true})).0, 200);
    let _needs_msg = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'Unanswered reply on needs task',0)", args!(ts + 12, aid, tid_needs));
    assert_eq!(call("POST", &format!("/api/tasks/{tid_needs}/review"), &[], json!({"reviewed":true})).0, 200);
    hive.db.run("delete from messages where to_task in (?,?) and text in ('Follow-up on different task','Unanswered reply on needs task')", args!(tid, tid_needs));

    // 3. External CLI resume never marks messages.seen=1 when launch fails (local or remote), and marks seen=1 on verified success.
    assert!(!Hive::run_local_cli_resume(std::path::Path::new("/nonexistent/hive-cli"), &[], &state));
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        let (f_sh, o_sh) = (state.join("fail.sh"), state.join("ok.sh"));
        std::fs::write(&f_sh, "#!/bin/sh\nexit 1\n").unwrap(); std::fs::write(&o_sh, "#!/bin/sh\nexit 0\n").unwrap();
        for p in [&f_sh, &o_sh] { std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        assert!(!Hive::run_local_cli_resume(&f_sh, &[], &state) && Hive::run_local_cli_resume(&o_sh, &[], &state));
    }
    let mid = hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'From owner: wake',0)", args!(crate::db::now(), aid, tid));
    hive.clear_external_active(aid);
    assert!(!hive.try_resume_external_cli("antigravity:conv-vis", tid, mid, "From owner: wake") && hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"] == 0);
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('mac-r','mac','Mac','','[]',?,'1')", args!(crate::db::now()));
    for (reply, want_ok, want_seen) in [("exit 1\ncommand not found", false, 0i64), ("exit 0\n", false, 0i64), ("exit 2\nHIVE_WAKE_BUSY\n", false, 0i64), ("exit 0\nHIVE_CLI_DELIVERED\n", true, 1i64)] {
        let h_bg = hive.clone();
        let thr = std::thread::spawn(move || {
            let c = h_bg.wait_until(3000, || h_bg.db.get("select id, args from calls where node='mac-r' and tool='mac_shell' and status='queued' order by id desc limit 1", &[])).unwrap();
            assert!(s(&c["args"]).contains("command -v") && s(&c["args"]).contains("wait"));
            h_bg.db.run("update calls set status='done', result=? where id=?", args!(json!({"text":reply}).to_string(), c["id"].clone()));
            h_bg.bump();
        });
        assert_eq!(hive.try_resume_external_cli("antigravity:conv-vis", tid, mid, "From owner: wake"), want_ok);
        thr.join().unwrap();
        assert_eq!(hive.db.get("select seen from messages where id=?", args!(mid)).unwrap()["seen"], want_seen);
    }
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn external_approval_endpoint_creates_dedups_polls_decides_and_honors_policies() {
    let (hive, state) = test_hive("ext-approvals", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| { let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() }; let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &raw, "127.0.0.1")); (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null)) };
    let tid = hive.add_task(0, &json!({"title":"Ext Approve Test","quote":"Test","mode":"external","agent":"antigravity:ext-apr-sess"}));
    assert!(tid > 0);
    let payload = json!({"session":"ext-apr-sess","tool":"shell","action":"destructive_shell","summary":"Delete /important-dir permanently","detail":"rm -rf /important-dir","payload_hash":"hash-ext-1"});
    let (st1, a1) = call("POST", "/api/approvals", payload.clone());
    assert_eq!((st1, a1["status"].clone(), a1["tool"].clone(), a1["task_id"].as_i64()), (200, json!("pending"), json!("mac_shell"), Some(tid)));
    let apr_id = s(&a1["id"]);
    let (st2, a2) = call("POST", "/api/approvals", payload);
    assert_eq!((st2, s(&a2["id"])), (200, apr_id.clone()));
    hive.reconcile_statuses();
    assert_eq!(call("GET", &format!("/api/approvals/{apr_id}"), Value::Null).1["status"], json!("pending"));
    assert_eq!(call("POST", &format!("/api/approvals/{apr_id}/decide"), json!({"action":"deny","comment":"Use Trash instead"})).0, 200);
    let (st_get2, polled2) = call("GET", &format!("/api/approvals/{apr_id}"), Value::Null);
    assert_eq!((st_get2, polled2["status"].clone(), polled2["comment"].clone()), (200, json!("denied"), json!("Use Trash instead")));
    assert_eq!(call("POST", "/api/approvals/policy", json!({"tool":"mac_shell","action":"restart_hive","allow":true})).0, 200);
    let (st_auto, auto_v) = call("POST", "/api/approvals", json!({"session":"antigravity:ext-apr-sess","tool":"shell","action":"restart_hive","summary":"Restart Hive","detail":"sh package.sh mac-install","payload_hash":"hash-restart"}));
    assert_eq!((st_auto, auto_v["status"].clone(), auto_v["always_allowed"].clone(), call("GET", "/api/approvals/apr-missing", Value::Null).0), (200, json!("approved"), json!(true), 404));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn external_end_endpoint_enforces_pause_options_saves_outcome_and_falls_back_to_agent_log() {
    let (hive, state) = test_hive("pause-parity", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| { let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() }; let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &raw, "127.0.0.1")); (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null)) };
    let (t1, t2, t3) = (hive.add_task(0, &json!({"title":"Proposal review","mode":"external","agent":"antigravity:p-parity"})), hive.add_task(0, &json!({"title":"Prereq build","mode":"external","agent":"antigravity:p-parity"})), hive.add_task(0, &json!({"title":"Downstream task","mode":"external","agent":"antigravity:p-parity"})));
    let (st_bad, err_bad) = call("POST", &format!("/api/tasks/{t1}/end"), json!({"done":false,"why":"Need sign-off","need":"Approve plan?"}));
    assert!(st_bad == 400 && s(&err_bad["error"]).contains("clickable options") && s(&err_bad["error"]).contains("outcome"));
    let full_plan = format!("## Proposal Plan\n\n{}", "Detailed migration step and verification checklist. ".repeat(70).trim());
    assert_eq!(call("POST", &format!("/api/tasks/{t1}/end"), json!({"done":false,"why":"Ready for review","need":"Approve plan?","outcome":full_plan,"options":[{"label":"Approve & proceed"},{"label":"Adjust scope"}]})).0, 200);
    let (st_out, out_v) = call("GET", &format!("/api/tasks/{t1}/outcome"), Value::Null);
    assert_eq!((st_out, s(&out_v["outcome"]), out_v["clarify"]["options"].as_array().map(Vec::len), out_v["clarify"]["options"][0]["recommended"].as_bool()), (200, full_plan, Some(2), Some(true)));
    assert_eq!(call("POST", &format!("/api/tasks/{t3}/end"), json!({"done":false,"depends_on":[t2]})).0, 200);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t3)).unwrap()["status"]), "waiting_on");
    let legacy = hive.add_task(0, &json!({"title":"Legacy paused","mode":"external","agent":"antigravity:p-legacy"}));
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(legacy)).unwrap()["agent_id"].as_i64().unwrap();
    hive.db.run("update tasks set status='needs', outcome='', why='Need choice', need='Pick', progress='<input type=\"fil' where id=?", args!(legacy));
    let long_log = format!("## Legacy Full Proposal\n\n{}", "Complete plan detail line for owner review. ".repeat(75).trim());
    hive.log(aid, legacy, 0, "agent", &long_log);
    assert_eq!(s(&call("GET", &format!("/api/tasks/{legacy}/outcome"), Value::Null).1["outcome"]), long_log);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn unified_human_agent_task_graph_timing_and_marketplace_hints_e2e() {
    let (hive, state) = test_hive("unified-task-graph", true);
    let auth = format!("Bearer {}", new_token(&hive, "test"));
    let call = |m: &str, p: &str, body: Value| { let raw = if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() }; let r = handle(&hive, req(m, p, &[], &[("authorization", &auth)], &raw, "127.0.0.1")); (r.status, serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null)) };
    let (s_a, v_a) = call("POST", "/api/tasks", json!({"title":"Draft release notes","mode":"external","agent":"antigravity:g1","project":"demo-graph","estimated_mins":10}));
    let (tid_a, (s_b, v_b)) = (v_a["id"].as_i64().unwrap(), call("POST", "/api/tasks", json!({"title":"Review release notes","assignee":"owner","estimated_mins":20,"due_at":"2026-12-28T17:00:00Z","depends_on":[v_a["id"]],"project":"demo-graph"})));
    let (tid_b, (s_c, v_c)) = (v_b["id"].as_i64().unwrap(), call("POST", "/api/tasks", json!({"title":"Publish release","assignee":"agent","depends_on":[v_b["id"]],"project":"demo-graph"})));
    let tid_c = v_c["id"].as_i64().unwrap();
    assert_eq!((s_a, s_b, s_c), (200, 200, 200));
    let b0 = hive.db.get("select status, assignee, agent_id, estimated_mins, due_at, started_at from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!((s(&b0["status"]), s(&b0["assignee"]), b0["agent_id"].is_null(), b0["estimated_mins"].as_i64(), b0["due_at"].as_i64().unwrap_or(0) > 0, b0["started_at"].as_i64()), ("waiting_on".into(), "owner".into(), true, Some(20), true, Some(0)));
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "waiting_on");
    let ot0 = call("GET", "/api/owner-tasks", Value::Null).1["tasks"].as_array().unwrap().clone();
    let ot0_b = ot0.iter().find(|t| t["id"] == tid_b).unwrap();
    assert_eq!((&ot0_b["unblocked"], &ot0_b["estimated_mins"], &ot0_b["depends_on"], &ot0_b["project"], &ot0_b["has_view"]), (&json!(false), &json!(20), &json!([tid_a]), &json!("demo-graph"), &json!(false)));
    assert!(crate::db::life_os::planner_state(&hive)["owner_tasks"].as_array().unwrap().iter().all(|t| t["task_id"] != tid_b));
    assert_eq!(call("POST", &format!("/api/tasks/{tid_a}/end"), json!({"done":true,"outcome":"Draft complete"})).0, 200);
    let a_done = hive.db.get("select status, started_at, completed_at from tasks where id=?", args!(tid_a)).unwrap();
    assert!(s(&a_done["status"]) == "done" && a_done["started_at"].as_i64().unwrap_or(0) > 0 && a_done["completed_at"].as_i64().unwrap_or(0) > 0);
    hive.tick();
    let b1 = hive.db.get("select status, agent_id from tasks where id=?", args!(tid_b)).unwrap();
    assert_eq!((s(&b1["status"]), b1["agent_id"].is_null()), ("open".into(), true));
    let ot1_b = call("GET", "/api/owner-tasks", Value::Null).1["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid_b).unwrap().clone();
    assert_eq!((&ot1_b["status"], &ot1_b["unblocked"], &ot1_b["estimated_mins"]), (&json!("open"), &json!(true), &json!(20)));
    assert!(crate::db::life_os::planner_state(&hive)["owner_tasks"].as_array().unwrap().iter().any(|t| t["task_id"] == tid_b && t["estimated_mins"] == 20));
    let st_b = call("GET", "/api/state", Value::Null).1["tasks"].as_array().unwrap().iter().find(|t| t["id"] == tid_b).unwrap().clone();
    let out_b = call("GET", &format!("/api/tasks/{tid_b}/outcome"), Value::Null).1;
    assert_eq!((&st_b["assignee"], st_b["due_at"].as_i64().unwrap_or(0) > 0, &out_b["assignee"], out_b["due_at"].as_i64().unwrap_or(0) > 0), (&json!("owner"), true, &json!("owner"), true));
    let (sc_b, comp_b) = call("POST", &format!("/api/tasks/{tid_b}/complete"), json!({"outcome":"Approved release notes"}));
    assert_eq!((sc_b, &comp_b["ok"], &comp_b["id"], &comp_b["unblocked"]), (200, &json!(true), &json!(tid_b), &json!([tid_c])));
    let b2 = hive.db.get("select status, completed_at, reviewed_at from tasks where id=?", args!(tid_b)).unwrap();
    assert!(s(&b2["status"]) == "done" && b2["completed_at"].as_i64().unwrap_or(0) > 0 && b2["reviewed_at"].as_i64().unwrap_or(0) > 0);
    assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(tid_c)).unwrap()["status"]), "open");
    assert!(hive.db.get("select 1 from log where task_id=? and who='tool-item' and text like '%complete_task%'", args!(tid_b)).is_some());
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','worker','Timing','working',1,1)", &[]);
    let root = hive.add_task(0, &json!({"title":"Timing Root","mode":"direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root));
    let ck_add: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Human check","quote":"Human check","assignee":"owner","estimated_mins":15},{"title":"Follow-up step","quote":"Follow-up step","after":0}]}), aid, root).unwrap())).unwrap();
    let (ck_o, ck_a) = (ck_add["tasks"][0]["id"].as_i64().unwrap(), ck_add["tasks"][1]["id"].as_i64().unwrap());
    assert_eq!((&ck_add["tasks"][0]["status"], hive.db.get("select started_at from tasks where id=?", args!(ck_o)).unwrap()["started_at"].as_i64()), (&json!("open"), Some(0)));
    let started_v: Value = serde_json::from_str(&s(&hive.tool_inner("start_tasks", &json!({"task":ck_o,"estimated_mins":25}), aid, root).unwrap())).unwrap();
    assert!(started_v["started"][0]["started_at"].as_i64().unwrap_or(0) > 0 && started_v["started"][0]["estimated_mins"] == 25);
    let _ = hive.tool_inner("end_tasks", &json!({"task":ck_o,"done":true,"outcome":"Verified by owner"}), aid, root).unwrap();
    let ck_done = hive.db.get("select started_at, completed_at from tasks where id=?", args!(ck_o)).unwrap();
    assert!(ck_done["started_at"].as_i64().unwrap_or(0) > 0 && ck_done["completed_at"].as_i64().unwrap_or(0) > 0 && s(&hive.db.get("select status from tasks where id=?", args!(ck_a)).unwrap()["status"]) == "working");
    let ((_, mkt_res), (_, rust_res)) = (call("POST", "/api/tasks", json!({"title":"Trim video clips in media studio","quote":"trim video and edit audio clips"})), call("POST", "/api/tasks", json!({"title":"Fix Rust parser error","quote":"fix rust compiler error in parser"})));
    assert!(s(&mkt_res["marketplace_hint"]).contains("media-studio") && rust_res.get("marketplace_hint").is_none()); std::fs::remove_dir_all(state).ok();
}
