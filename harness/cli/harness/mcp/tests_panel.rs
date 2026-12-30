use super::http_daemon::handle_http_conn;
use super::schema::tools;
use super::session_tools::run;
use super::super::hook_state;
use super::*;
use std::cell::RefCell;

#[test]
fn only_one_tool_registers_sidebar_and_aux_pane_entrypoints() {
    let all = tools();
    let with_ep: Vec<String> = all.iter().filter(|t| {
        t["_meta"]["com.google.antigravity/ui"]["entrypoints"].as_array().is_some_and(|a| !a.is_empty())
    }).filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert_eq!(with_ep, vec!["tasks_panel_action".to_string()], "only app-only tasks_panel_action may register aux_pane: {with_ep:?}");
    let panel_tool = all.iter().find(|t| t["name"] == "tasks_panel_action").unwrap();
    assert_eq!(panel_tool["_meta"]["ui"]["visibility"], json!(["app"]));
    assert_eq!(panel_tool["_meta"]["ui"]["resourceUri"], MCP_TASKS_URI);
    assert_eq!(panel_tool["inputSchema"]["required"], json!([]));
    for model_tool in ["add_tasks", "start_tasks", "end_tasks", "ask_owner", "task_status", "ui", "device", "handoff", "vitals"] {
        let t = all.iter().find(|t| t["name"] == model_tool).unwrap();
        assert!(t["_meta"].is_null(), "{model_tool} must not attach UI entrypoints that hijack Antigravity's right sidebar");
    }
}

#[test]
fn codex_reload_uses_the_callers_thread_even_for_an_old_panel_in_a_shared_folder() {
    let mut client = None;
    let hive = |_: &str, path: &str, _: Option<&Value>| {
        match path {
            "/api/tasks?session=first" => Ok(json!([{"id":7,"agent_name":"codex:first","status":"idle"},{"id":6,"status":"done"},{"id":5,"status":"dropped"}])),
            "/api/tasks?session=second" => Ok(json!([{"id":43,"agent_name":"codex:second"}])),
            "/api/tasks?session=offline" => Err("Offline".to_string()),
            _ => panic!("unexpected request {path}"),
        }
    };
    let mut call = |thread: &str, name: &str, args: Value| {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":name,"arguments":args,"_meta":{"threadId":thread,"io.modelcontextprotocol/clientInfo":{"name":"codex-mcp-client"}}
        }});
        handle(&msg, &mut client, "/same/folder", &hive).unwrap()["result"].clone()
    };
    for (thread, expected, session) in [("first",7,""),("second",43,"dir-old"),("first",7,"second")] {
        let inline = call(thread, "task_status", json!({}));
        let reload = call(thread, "tasks_panel_action", json!({"action":"list","session":session}));
        assert_eq!(inline["structuredContent"], reload["structuredContent"]);
        let panel = &reload["structuredContent"];
        assert_eq!(panel["threadId"], thread);
        assert_eq!(panel["session"], thread);
        assert_eq!(panel["tasks"][0]["id"], expected);
        if thread == "first" { assert!(inline["content"][0]["text"].as_str().unwrap().starts_with("2 total · 1 open · 1 completed")); }
    }
    assert_eq!(call("first","tasks_panel_action",json!({"session":"second","action":"done","task":43}))["isError"], true);
    assert_eq!(call("offline","tasks_panel_action",json!({"action":"list"}))["isError"], true);
}

#[test]
fn panel_isolates_sessions_and_resumes_blocked_tasks() {
    let me = Session::claude(Some("sess-empty".into()), "/repo/hive").unwrap();
    let calls = RefCell::new(Vec::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        Ok(match p {
            p if p.starts_with("/api/tasks?session=sess-empty") => json!([]),
            "/api/sessions" => json!([{"id": 99, "project": "other", "agent_name": "antigravity:other-conv", "title": "Other agent"}]),
            "/api/tasks/12/message" => json!({"ok": true}),
            _ => json!({"ok": true}),
        })
    };
    let p = run("tasks_panel_action", &json!({"action": "list"}), &me, &hive).unwrap().2.unwrap();
    assert_eq!((&p["session"], &p["ui_rev"], &p["sessions"], p["tasks"].as_array().unwrap().len()), (&json!("sess-empty"), &json!(ui_rev()), &json!([]), 0));
    hook_state::set_pending_prompt(&hook_state::default_path(), "sess-empty", "Build something ambiguous");
    let ask_new = run("ask_owner", &json!({"question":"Pick storage?","grounded_in":"Checked repo","options":[{"label":"SQLite","recommended":true}]}), &me, &|m, p, b| { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(match p { "/api/requests" => json!({"id":5}), "/api/tasks" => json!({"id":33}), p if p.starts_with("/api/tasks?") => json!([]), _ => json!({"ok":true}) }) }).unwrap();
    assert!(ask_new.0.contains("Paused and presented options") && hook_state::pending_prompt(&hook_state::default_path(), "sess-empty").is_none() && hook_state::has_flag(&hook_state::default_path(), "sess-empty", "paused_needs") && calls.borrow().iter().any(|(c, b)| c == "POST /api/tasks/33/end" && b["done"] == false && b["need"] == "Pick storage?"));
    hook_state::set_pending_prompt(&hook_state::default_path(), "sess-empty", "Also implement telemetry filter");
    let saved_r = run("add_rule", &json!({"scope":"folder:/repo/hive","rule":"Always keep filters pure","quote":"always keep filters pure"}), &me, &|_, p, _| Ok(if p == "/api/rules" { json!({"id":19}) } else { json!({"ok":true}) })).unwrap();
    assert!(saved_r.0.contains("Saved R19") && hook_state::pending_prompt(&hook_state::default_path(), "sess-empty").as_deref() == Some("Also implement telemetry filter"));
    hook_state::mark_task_recorded(&hook_state::default_path(), "sess-empty", false);
    let hive_task = |_: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
        Ok(match p {
            "/api/tasks/50" => json!({"task":{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"},"log":[]}),
            "/api/tasks?session=conv-hive" => json!([{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"}]),
            _ => json!([]),
        })
    };
    let tp = run("task_status", &json!({"task": 50}), &Session::new("antigravity", String::new()), &hive_task).unwrap().2.unwrap();
    assert_eq!((&tp["session"], &tp["project"], tp["tasks"].as_array().unwrap().len()), (&json!("conv-hive"), &json!("hive"), 1));
    assert!(run("task_status", &json!({"task": 50, "session": "my-other-sess"}), &me, &hive_task).unwrap().2.is_none());
    let (msg, _, _) = run("tasks_panel_action", &json!({"action": "resume", "task": 12, "payload": {"text": "Use option A"}}), &me, &hive).unwrap();
    assert!(msg.contains("Unblocked") && calls.borrow().iter().any(|(c, b)| c == "POST /api/tasks/12/message" && b["text"] == "Use option A"));
    let up = run("tasks_panel_action", &json!({"action": "ui_html"}), &me, &hive).unwrap().2.unwrap();
    let html = up["html"].as_str().unwrap_or("");
    assert!(up["ui_rev"] == json!(ui_rev()) && html.contains("hotUpgrade") && html.contains("document.open()") && html.contains("(function(){") && html.contains("needs-bar") && html.contains(ui_rev()) && !html.contains("close &amp; reopen"));
}

#[test]
fn streamable_http_mcp_serves_favicon_and_blocks_external_origin() {
    use std::io::Read;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let round = |raw: &[u8]| -> Vec<u8> {
        let mut c = std::net::TcpStream::connect(addr).unwrap();
        c.write_all(raw).unwrap();
        let (s, _) = l.accept().unwrap();
        let hive = |_: &str, _: &str, _: Option<&Value>| Ok(json!({"ok":true}));
        handle_http_conn(s, &hive);
        let mut out = Vec::new();
        c.read_to_end(&mut out).unwrap();
        out
    };
    let fav = round(format!("GET /favicon.ico HTTP/1.1\r\nHost: {addr}\r\nOrigin: vscode-webview://test\r\n\r\n").as_bytes());
    assert!(String::from_utf8_lossy(&fav).starts_with("HTTP/1.1 200 OK") && String::from_utf8_lossy(&fav).contains("Access-Control-Allow-Origin: *") && fav.windows(4).any(|w| w == b"\x89PNG"));
    let svg = round(format!("GET /favicon.svg HTTP/1.1\r\nHost: {addr}\r\nOrigin: vscode-webview://test\r\n\r\n").as_bytes());
    let svg_s = String::from_utf8_lossy(&svg);
    assert!(svg_s.starts_with("HTTP/1.1 200 OK") && svg_s.contains("image/svg+xml") && svg_s.contains("Access-Control-Allow-Origin: *") && svg_s.contains("<svg"));
    let evil = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{{}}").as_bytes());
    assert!(String::from_utf8_lossy(&evil).starts_with("HTTP/1.1 403 Forbidden"));
    let panel = round(format!("GET /panel HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes());
    assert!(String::from_utf8_lossy(&panel).contains("Hive Tasks &amp; Workspace"));
    let app = round(format!("GET /panel/app HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes());
    assert!(String::from_utf8_lossy(&app).contains("sandbox allow-scripts; default-src 'none'"));
    let denied = round(b"GET /panel HTTP/1.1\r\nHost: localhost.example.org\r\n\r\n");
    assert!(String::from_utf8_lossy(&denied).starts_with("HTTP/1.1 403"));
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"antigravity"}}}"#;
    let init = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
    let init_s = String::from_utf8_lossy(&init);
    assert!(init_s.contains("Mcp-Session-Id: hs-") && init_s.contains("\"serverInfo\""));
    let ping = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
    let rpc = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{ping}", ping.len()).as_bytes());
    assert!(String::from_utf8_lossy(&rpc).contains("\"result\":{"));
}
