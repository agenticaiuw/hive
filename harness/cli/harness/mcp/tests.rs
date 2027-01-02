use super::local_agent::build_local_agent_cmd;
use super::session_tools::run;
use super::*;
use std::cell::RefCell;

#[test]
fn tools_call_the_servers_api() {
    let calls = RefCell::new(Vec::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        Ok(match p {
            "/api/requests" => json!({"id":7}),
            "/api/requests?wait=1" => json!({"id":8,"reply":"Phone will do it.","tasks":[{"id":13,"status":"working","title":"Book"}]}),
            "/api/requests/8" => json!({"request":{"id":8},"tasks":[{"id":13,"status":"done","outcome":"Booked"}]}),
            "/api/tasks" => if b.is_some_and(|v| v["tasks"].is_array()) { json!({"id":12,"ids":[12,13],"tasks":[{"id":12,"title":"A"},{"id":13,"title":"B"}]}) } else { json!({"id":12}) },
            "/api/tasks/12" => json!({"task":{"id":12,"status":"needs","title":"Fix","why":"no key","need":"add"},"log":[{"who":"owner","text":"old"}]}),
            p if p.starts_with("/api/tasks?") => json!([{"id":12,"status":"working","title":"Fix"}]),
            p if p == "/api/sessions" || p.starts_with("/api/sessions?") => json!([{"id":12,"title":"Fix","mode":"direct"}]),
            "/api/tasks/12/message" => json!({"ok":true}),
            "/api/tasks/12/progress" => json!({"ok":true}),
            "/api/rules" => json!({"id":9}),
            p if p.starts_with("/api/rules?") => json!([{"id":3,"text":"Use tabs","when":{"pin_workspace":true}},{"id":4,"text":"x","code":"js"},{"id":5,"text":"Unpinned"}]),
            "/api/tasks/12/end" | "/api/tasks/13/end" => json!({"ok":true}),
            "/api/tasks/12/start" => json!({"ok":true,"task":12,"started_at":1700000000000i64,"estimated_mins":b.and_then(|v| v["estimated_mins"].as_i64()).unwrap_or(0),"elapsed_mins":0}),
            "/api/tasks/13/start" => json!({"ok":true,"task":13,"started_at":1700000000500i64,"estimated_mins":b.and_then(|v| v["estimated_mins"].as_i64()).unwrap_or(0),"elapsed_mins":1}),
            "/api/tasks/12/view" => json!({"ok":true,"message":"Updated live HTML dashboard for task #12."}),
            "/api/tasks/12/view?raw=1" => json!({"task":12,"title":"Fix","html":"<div class=\"hive-stage\"></div><button>Run</button>","state":{"clip":1},"rev":2}),
            "/api/tasks/12/action" => json!({"ok":true,"state":{"clip":2}}),
            "/api/tasks/12/state" => json!({"state":{"clip":2}}),
            "/api/ui/kit-guide" => json!({"guide":"hive.viz.graph"}),
            "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"State University"}]}),
            "/api/objects" => json!({"id":19,"kind":"flight_watch","title":"PDX-SFO"}),
            p if p.starts_with("/api/objects?") => json!({"objects":[{"id":19,"kind":"flight_watch","title":"PDX-SFO"}]}),
            "/api/feedback" => json!({"id":21}),
            "/api/device/tools" => json!({"devices":[{"id":"b1","kind":"browser","name":"Safari on Mac","online":true}],"tools":[{"name":"browser_screenshot"}]}),
            "/api/device/call" => json!({"ok":true,"text":"Captured Safari tab.","images":["data:image/png;base64,iVBORw0KGgo="]}),
            "/api/tasks/12/workspace" => json!({"ok":true,"task_id":12,"project":"my-game","title":"My Game","path":"/Users/you/my-game"}),
            "/api/vitals" => json!({"status":"ok","cached":true,"vm":{"disk_free_gb":28.4},"alerts":[]}),
            "/api/vitals?refresh=1" => json!({"status":"warn","cached":false,"vm":{"disk_free_gb":9.1},"alerts":["WARN: VM disk 9.1 GB free"]}),
            "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
            _ => return Err("Hive refused".into()),
        })
    };
    let mut me = None; let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
    let init = send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}}));
    assert!(init.to_string().contains("add_tasks") && init["result"]["capabilities"]["resources"].is_object());
    let tlist = send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().clone();
    assert_eq!(tlist.len(), 17);
    let schema = &tlist.iter().find(|t| t["name"] == "add_tasks").unwrap()["inputSchema"];
    assert_eq!((&schema["required"], &schema["properties"]["tasks"]["items"]["required"]), (&json!(["rules"]), &json!(["title", "estimated_mins"])));
    assert!(schema["properties"]["estimated_mins"]["description"].as_str().unwrap_or("").contains("Required"));
    assert_eq!(tlist.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"]["properties"]["depends_on"]["type"], json!("array"));
    let ho_props = &tlist.iter().find(|t| t["name"] == "handoff").unwrap()["inputSchema"]["properties"];
    assert_eq!((&ho_props["standalone"]["type"], &ho_props["estimated_mins"]["type"]), (&json!("boolean"), &json!("number")));
    assert!(tlist.iter().all(|t| t["icons"].as_array().is_some_and(|ic| !ic.is_empty())), "every MCP tool must carry Hive icons");
    for name in ["add_tasks", "start_tasks", "task_status", "end_tasks"] { assert!(tlist.iter().find(|t| t["name"] == name).unwrap()["_meta"]["ui"].is_null()); }
    let meta = &tlist.iter().find(|t| t["name"] == "ui").unwrap()["_meta"];
    assert!(meta["ui"]["resourceUri"] == MCP_TASKS_URI && meta.get("com.google.antigravity/ui").is_none());
    for method in ["server/discover", "resources/list", "resources/templates/list", "tools/list", "resources/read"] {
        let msg = send(json!({"id":104,"method":method,"params":{"uri":MCP_TASKS_URI,"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}));
        assert_eq!((msg["result"]["ttlMs"].clone(), msg["result"]["cacheScope"].clone()), (json!(0), json!("private")));
    }
    assert!(tlist.iter().find(|t| t["name"] == "tasks_panel_action").unwrap()["_meta"]["ui"]["visibility"][0] == "app" && send(json!({"id":26,"method":"tools/call","params":{"name":"ui","arguments":{}}}))["result"]["isError"] == true);
    assert_eq!(Session::new("antigravity", "/work/my app".into()).name, Session::new("antigravity", "/work/my app".into()).name);
    let rlist = send(json!({"id":20,"method":"resources/list"}));
    assert!(rlist["result"]["resources"][0]["uri"] == "ui://hive/tasks.html" && rlist["result"]["resources"][0]["icons"].as_array().is_some_and(|ic| !ic.is_empty()));
    let rread = send(json!({"id":21,"method":"resources/read","params":{"uri":"ui://hive/tasks-deadbeef1234.html"}}));
    let rhtml = rread["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(rread["result"]["contents"][0]["mimeType"] == "text/html;profile=mcp-app" && rhtml.contains("ui/initialize") && rhtml.contains("hive-stage") && rhtml.contains("viewReqKey") && rhtml.contains("Request timed out") && rhtml.contains("white-space:nowrap") && rhtml.contains("class=\"chips\"") && !rhtml.contains("sess-pick") && rhtml.contains(ui_rev()));
    let add_raw = send(json!({"id":22,"method":"tools/call","params":{"name":"add_tasks","arguments":{"title":"Fix","quote":"fix"}}}));
    let receipt = add_raw["result"]["content"][0]["text"].as_str().unwrap();
    assert!(add_raw["result"]["isError"] == false && add_raw["result"]["structuredContent"].is_null() && receipt.contains("R3 Use tabs") && !receipt.contains("Unpinned"));
    let panel_raw = send(json!({"id":23,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"done","task":12}}}));
    let pv = send(json!({"id":24,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view","task":12}}}));
    let pa = send(json!({"id":25,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view_action","task":12,"payload":{"kind":"trim"}}}}));
    assert!(panel_raw["result"]["isError"] == false && panel_raw["result"]["structuredContent"]["tasks"].is_array() && pv["result"]["structuredContent"]["view"]["rev"] == 2 && pa["result"]["structuredContent"]["action_result"]["ok"] == true);
    let mut tool = |n: &str, a: Value| { let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}})); (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string()) };
    for dead in ["add_task", "end_task", "hand_off"] { assert!(tool(dead, json!({})).0, "legacy alias {dead} must be deleted"); }
    assert!(tool("set_project_workspace", json!({"path":"/Users/you/my-game","title":"My Game","slug":"my-game"})).1.contains("my-game"));
    assert!(tool("add_tasks", json!({"title":"Prototype board","quote":"prototype","folder":"/Users/you/.gemini/antigravity/brain/conv-1/scratch"})).1.contains("set_project_workspace"));
    for removed in ["task_view", "clear_view", "kit_guide", "use_interface"] { assert!(tool("ui", json!({"action": removed, "task": 12})).0, "removed workspace action {removed} must be rejected"); }
    let batch_res = tool("add_tasks", json!({"tasks":[{"title":"A","quote":"do a"},{"title":"B","quote":"do b"}],"rules":[{"scope":"","rule":"Use layout","quote":"make the layout intuitive","when":{"pin_workspace":true}}]}));
    assert!(!batch_res.0 && batch_res.1.contains("#12 A") && batch_res.1.contains("#13 B") && !batch_res.1.contains("R3 Use tabs") && batch_res.1.contains("Saved R9"));
    let partial = tool("add_tasks", json!({"title":"Fix","rules":[{"rule":"Missing scope"}]}));
    assert!(!partial.0 && partial.1.contains("Retry only add_rule") && tool("task_status", json!({"task":12})).1.contains("no key"));
    let st_one = tool("start_tasks", json!({"task":12,"estimated_mins":15}));
    let st_batch = tool("start_tasks", json!({"tasks":[12, 13]}));
    assert!(!st_one.0 && st_one.1.contains("#12") && st_one.1.contains("started_at=1700000000000") && st_one.1.contains("est=15m") && !st_batch.0 && st_batch.1.contains("#12") && st_batch.1.contains("#13"));
    assert!(!tool("end_tasks", json!({"task":12,"done":true,"outcome":"ok"})).0 && !tool("end_tasks", json!({"task":12,"done":false,"why":"waiting","depends_on":[9,10]})).0 && !tool("end_tasks", json!({"tasks":[{"task":12,"done":true,"outcome":"a"},{"task":13,"done":true,"outcome":"b"}]})).0 && tool("end_tasks", json!({"task":12,"done":true,"outcome":"   "})).0 && tool("end_tasks", json!({"done":true})).0);
    assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs") && tool("sessions", json!({"action":"list"})).1.contains("direct") && tool("sessions", json!({"action":"message","task":12,"text":"hi"})).1.contains("Delivered") && tool("handoff", json!({"request":"book","goal":"A table for six","open":"No time picked"})).1.contains("request #8"));
    let (cbin, cargs) = build_local_agent_cmd("codex", "gpt-6.3-astra", "high", "/tmp", "polish UI");
    assert!(cbin == "codex" && cargs.contains(&"features.hooks=false".to_string()) && cargs.contains(&"gpt-6.3-astra".to_string()));
    let tmp = std::env::temp_dir().to_string_lossy().to_string();
    let ho_local = tool("handoff", json!({"session":"codex:owner","request":"Polish board","provider":"gpt","model":"gpt-6.3-astra","effort":"high","folder":tmp,"estimated_mins":20}));
    let ho_remote = tool("handoff", json!({"session":"codex:owner","request":"Draft summary","provider":"claude","model":"claude-fable-5-2","remote":true}));
    assert!(!ho_local.0 && ho_local.1.contains("Spawned local codex (gpt-6.3-astra, high) agent as Hive task #12") && !ho_remote.0 && ho_remote.1.contains("Spawned Hive direct claude agent"));
    let vm_calls = RefCell::new(Vec::new());
    let vm_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        vm_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        match (m, p) {
            ("GET", "/api/state") => Ok(json!({"now":10000,"nodes":[{"id":"vm-1","kind":"vm","seen":9500}]})),
            ("GET", "/api/tasks?session=owner") => Ok(json!([{"id":23,"agent_name":"codex:owner"}])),
            ("POST", "/api/sessions") => Ok(json!({"id":42,"mode":"direct"})),
            _ => Ok(json!({"ok":true})),
        }
    };
    let auto_vm = run("handoff", &json!({"session":"codex:owner","request":"Solve P vs NP","provider":"codex","model":"gpt-6.3-astra","effort":"max","folder":tmp,"estimated_mins":35}), &Session::new("codex", "/tmp".into()), &vm_hive).unwrap();
    assert!(auto_vm.0.contains("Spawned Hive direct codex agent as task #42"));
    let standalone_vm = run("handoff", &json!({"session":"codex:owner","request":"Top-level job","provider":"codex","standalone":true,"folder":tmp}), &Session::new("codex", "/tmp".into()), &vm_hive).unwrap();
    assert!(standalone_vm.0.contains("Spawned Hive direct codex agent as task #42"));
    let vc = vm_calls.into_inner();
    assert!(!vc.iter().any(|c| c.0.contains("/sync")), "unexpected auto-sync: {vc:?}");
    let sbs: Vec<&Value> = vc.iter().filter(|c| c.0 == "POST /api/sessions").map(|c| &c.1).collect();
    assert_eq!((&sbs[0]["parent_task"], &sbs[0]["handoff_from"], &sbs[0]["estimated_mins"], &sbs[1]["parent_task"]), (&json!(23), &json!("codex:owner"), &json!(35), &json!(0)));
    assert_eq!((sbs[0]["edit_on_device"].as_bool(), sbs[0]["workspace_transferred"].as_bool(), &sbs[0]["nodes"]), (Some(true), Some(false), &json!(["vm", crate::os::KIND])));
    let ck_dir = std::env::temp_dir().join(format!("hive-mcp-ckpt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ck_dir); std::fs::create_dir_all(&ck_dir).unwrap();
    if std::process::Command::new("git").args(["-C", &ck_dir.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
        for i in 0..8 { std::fs::write(ck_dir.join(format!("d{i}.txt")), "x").unwrap(); }
        let ck_s = ck_dir.to_string_lossy().to_string();
        let done_msg = run("end_tasks", &json!({"task":12,"done":true,"outcome":"ok","folder":ck_s}), &Session::new("antigravity", ck_s.clone()), &hive).unwrap().0;
        assert!(done_msg.contains("Checkpoint reminder: 8 uncommitted files") && done_msg.contains("local `git commit`") && !done_msg.contains("commit & push"));
        let pause_msg = run("end_tasks", &json!({"task":12,"done":false,"why":"wait","folder":ck_s}), &Session::new("antigravity", ck_s), &hive).unwrap().0;
        assert!(!pause_msg.contains("Checkpoint reminder"));
    }
    let _ = std::fs::remove_dir_all(&ck_dir);
    assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
    assert!(tool("ask_owner", json!({"question":"","grounded_in":"checked","options":[{"label":"A"}]})).0);
    assert!(tool("ask_owner", json!({"question":"Which?","grounded_in":"checked","options":[]})).0);
    let asked = tool("ask_owner", json!({"question":"Which layout?","grounded_in":"Checked App.swift","options":[{"label":"Compact","detail":"Tighter spacing","tradeoff":"Less text","recommended":true},{"label":"Spacious"}]}));
    assert!(!asked.0 && asked.1.contains("Paused and presented options"));
    assert!(tool("ask_owner", json!({"question":"Confirm details","grounded_in":"Mapped form","fields":[{"id":"stage","label":"Stage","kind":"choice","options":[]}]})).0);
    let asked_f = tool("ask_owner", json!({"question":"Confirm details","grounded_in":"Mapped form","fields":[{"id":"org_id","label":"Org ID","kind":"text","required":true},{"id":"stage","label":"Stage","kind":"choice","options":[{"label":"Undergrad","recommended":true},{"label":"MS"}],"default":"Undergrad"}]}));
    assert!(!asked_f.0 && asked_f.1.contains("Paused and presented options"));
    assert!(!tool("end_tasks", json!({"task":12,"done":false,"why":"Need review","need":"Confirm fields","fields":[{"id":"solo","label":"Solo","kind":"toggle","default":true}]})).0);
    assert!(tlist.iter().find(|t| t["name"] == "ask_owner").unwrap()["inputSchema"]["properties"]["fields"]["items"]["properties"]["kind"].is_object());
    assert!(tlist.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"]["properties"]["fields"].is_object());
    let ar = tool("add_rule", json!({"scope":"","rule":"r","quote":"q","owner_confirmed_global":true,"check_cmd":"cargo test","when":{"event":"on_prompt","keywords":["rust"]}}));
    assert!(!ar.0 && ar.1.contains("R9") && !ar.1.contains("Scoped to folder:"));
    assert!(tool("memory", json!({"action":"search","query":"Portland"})).1.contains("State University"));
    assert!(tool("objects", json!({"action":"put","kind":"flight_watch","title":"PDX-SFO"})).1.contains("PDX-SFO"));
    assert!(tool("objects", json!({"action":"feedback","title":"Hook gap","component":"hooks"})).1.contains("#21"));
    assert!(tool("vitals", json!({})).1.contains("\"cached\":true") && tool("vitals", json!({"refresh":true})).1.contains("WARN: VM disk 9.1 GB free"));
    assert!(tool("reinstall", json!({})).1.contains("abc123"));
    assert_eq!(tlist.iter().find(|t| t["name"] == "device").unwrap()["inputSchema"]["properties"]["task"]["type"], json!("integer"));
    assert!(tool("device", json!({"action":"list"})).1.contains("Safari on Mac"));
    let shot = send(json!({"id":4,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","task":42,"args":{}}}}));
    assert_eq!((&shot["result"]["content"][1]["type"], &shot["result"]["content"][1]["mimeType"]), (&json!("image"), &json!("image/png")));
    let _ = send(json!({"id":5,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","task":0,"args":{}}}}));
    let calls = calls.into_inner();
    let dev_calls: Vec<&Value> = calls.iter().filter(|c| c.0 == "POST /api/device/call").map(|c| &c.1).collect();
    assert_eq!((dev_calls.len(), dev_calls[0]["task"].as_i64(), dev_calls[1].get("task")), (2, Some(42), None));
    assert!(calls.iter().find(|c| c.0 == "POST /api/requests").unwrap().1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
    let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
    assert_eq!((&sent["handoff"], sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:")), (&json!({"goal":"A table for six","open":"No time picked"}), true));
    assert!(calls.iter().any(|c| c.0 == format!("GET /api/rules?folder=/work/my%20app&project=my%20app&node={}", crate::os::KIND)));
    assert!(calls.iter().any(|c| c.0 == "POST /api/tasks" && c.1["title"] == "Polish board" && c.1["estimated_mins"] == json!(20)));
    assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "waiting" && c.1["depends_on"] == json!([9, 10])));
    assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "Checked App.swift" && c.1["need"] == "Which layout?" && c.1["options"][0]["detail"] == "Tighter spacing — Less text"));
    assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["fields"].as_array().map(Vec::len) == Some(2) && c.1["fields"][0]["id"] == "org_id" && c.1["options"][0]["label"] == "Approve & continue"));
    assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "Need review" && c.1["fields"][0]["id"] == "solo" && c.1["fields"][0]["default"] == "true"));
    let mut saves = calls.iter().filter(|c| c.0 == "POST /api/rules").map(|c| &c.1);
    assert_eq!(saves.next().unwrap(), &json!({"scope":"folder:/work/my app","text":"Use layout","quote":"make the layout intuitive","when":{"pin_workspace":true}}));
    let rp = saves.next().unwrap();
    assert!(saves.next().is_none() && rp["scope"] == "" && rp["check_cmd"] == "cargo test" && rp["when"]["event"] == "on_prompt");
}

#[test]
fn a_claude_code_session_keeps_the_id_its_hooks_report() {
    assert!(Session::claude(None, "/x").is_none() && Session::claude(Some(" ".into()), "/x").is_none());
    let me = Session::claude(Some("sess-1".into()), "/repo/hive").unwrap();
    assert_eq!(me.name, "claude:sess-1");
    let calls = RefCell::new(Vec::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id":7})) };
    assert!(run("add_tasks", &json!({"title":"Fix","quote":"fix"}), &me, &hive).unwrap().0.contains("get_rules"));
    run("handoff", &json!({"request":"book","done":"Found the bug"}), &me, &hive).unwrap();
    let calls = calls.into_inner();
    let ho = calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap();
    assert_eq!((&calls[0].1["agent"], &ho.1["context"]["external_agent"], &ho.1["context"]["handoff"]), (&json!("claude:sess-1"), &json!("claude:sess-1"), &json!({"done":"Found the bug"})));
    let ho_calls = RefCell::new(Vec::new());
    let ho_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { ho_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id": 9, "ok": true})) };
    let direct_msg = run("handoff", &json!({"task": 42, "project": "other-proj", "request": "Inspect font metrics", "goal": "Verify kerning"}), &me, &ho_hive).unwrap().0;
    assert!(direct_msg.contains("#42"));
    run("handoff", &json!({"project": "other-proj", "request": "Run build"}), &me, &ho_hive).unwrap();
    let hc = ho_calls.into_inner();
    assert_eq!((hc[0].0.as_str(), hc[0].1["sender"].as_str()), ("POST /api/tasks/42/message", Some("agent")));
    assert!(hc[0].1["text"].as_str().unwrap().contains("[from claude:sess-1]: Inspect font metrics") && hc[0].1["text"].as_str().unwrap().contains("goal: Verify kerning"));
    assert!(!hc.iter().any(|(c, b)| c.starts_with("POST /api/requests") && b["text"].as_str().is_some_and(|t| t.contains("42"))));
    let cp = hc.iter().find(|(c, _)| c == "POST /api/requests?wait=1").unwrap();
    assert_eq!((cp.1["context"]["project"].as_str(), cp.1["context"]["folder"].as_str(), cp.1["context"]["caller_session"].as_str()), (Some("other-proj"), Some(""), Some("claude:sess-1")));
    let sf = std::env::temp_dir().join(format!("hive-sess-map-{}.json", std::process::id()));
    std::fs::remove_file(&sf).ok();
    crate::harness::remember_session_at(&sf, "antigravity", "/tmp/hive", "conv-hive");
    crate::harness::remember_session_at(&sf, "antigravity", "/tmp/demo_project", "conv-demo");
    assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/hive"), Some(("conv-hive".into(), "antigravity:conv-hive".into(), "/tmp/hive".into())));
    assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/demo_project"), Some(("conv-demo".into(), "antigravity:conv-demo".into(), "/tmp/demo_project".into())));
    assert!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/unrelated").is_none());
    assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/"), Some(("conv-demo".into(), "antigravity:conv-demo".into(), "/tmp/demo_project".into())));
    std::fs::remove_file(&sf).ok();

    let cancel_calls = RefCell::new(Vec::new());
    let cancel_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        cancel_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        if p == "/api/device/call" { Err("timeout".into()) } else { Ok(json!({"ok": true, "cancelled": true})) }
    };
    assert!(run("device", &json!({"action":"call","tool":"browser_js","args":{"tab":1}}), &me, &cancel_hive).is_err());
    let cc = cancel_calls.into_inner();
    let call_key = cc[0].1["_call_key"].as_str().unwrap();
    assert_eq!((cc[0].0.as_str(), cc[1].0.as_str(), cc[1].1["call_key"].as_str()), ("POST /api/device/call", "POST /api/device/cancel", Some(call_key)));
}
