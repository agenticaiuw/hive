use super::schema::tools;
use super::session_tools::run;
use super::super::hook_state;
use super::super::outcome_media::{local_outcome_image_path, upload_local_outcome_images, upload_local_outcome_images_in};
use super::*;
use std::cell::RefCell;

#[test]
fn end_tasks_closes_cleanly_with_non_blocking_checkpoint_reminder_on_growth_warning() {
    let dir = std::env::temp_dir().join(format!("hive-end-growth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
    std::fs::write(dir.join("src/lib.rs"), "pub fn init() {}\n").unwrap();
    git(&["init", "-q"]); git(&["add", "."]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    std::fs::write(dir.join("src/big.rs"), "pub fn f() {}\n".repeat(400)).unwrap();
    let dir_s = dir.to_string_lossy().to_string();
    let sess = format!("growth-{}", std::process::id());
    let state_p = hook_state::default_path();
    hook_state::record_touched(&state_p, &sess, &[(dir.join("src/big.rs").to_string_lossy().into_owned(), 400)]);
    assert!(hook_state::check_growth(&dir_s, &sess).is_err(), "precondition: growth check must flag >350 lines");
    let ended = RefCell::new(Vec::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        ended.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        Ok(json!({"ok":true}))
    };
    let me = Session::claude(Some(sess.clone()), &dir_s).unwrap();
    let out = run("end_tasks", &json!({"task":12,"done":true,"outcome":"Verified fix","folder":dir_s,"session":sess}), &me, &hive).expect("end_tasks must not hard-fail on growth warning");
    assert!(out.0.contains("Recorded in Hive.") && out.0.contains("Checkpoint commit needed:") && out.0.contains("Stage and commit in logical slices."), "got: {}", out.0);
    assert!(ended.borrow().iter().any(|(c, b)| c == "POST /api/tasks/12/end" && b["done"] == true));
    let paused = run("end_tasks", &json!({"task":12,"done":false,"why":"waiting","folder":dir_s,"session":sess}), &me, &hive).unwrap();
    assert!(!paused.0.contains("Checkpoint commit needed:"));
    let _ = std::fs::remove_file(&state_p);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn external_add_tasks_surfaces_discover_addons_without_coding_false_positives() {
    let hive = |_: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        Ok(match p {
            "/api/requests" => json!({"id": 70}),
            "/api/tasks" => {
                let is_email = b.is_some_and(|v| v["title"].as_str().unwrap_or("").to_ascii_lowercase().contains("email"));
                if is_email {
                    json!({"id": 71, "marketplace_hint": "Matching Marketplace Discover add-on: `rich-email-editor` (Rich Email & Newsletter Editor) — install via ui(action=\"install_addon\", slug=\"rich-email-editor\") instead of rebuilding from scratch."})
                } else {
                    json!({"id": 72})
                }
            }
            p if p.starts_with("/api/rules?") => json!([]),
            other => panic!("add_tasks must rely on POST /api/tasks marketplace_hint without extra client queries, got {other}"),
        })
    };
    let me = Session::claude(Some("sess-mkt".into()), "/repo/demo").unwrap();
    let email_msg = run("add_tasks", &json!({"title": "Build an email editor", "quote": "draft a newsletter email with bullets", "rules": []}), &me, &hive).unwrap().0;
    assert!(email_msg.contains("Matching Marketplace Discover add-on: `rich-email-editor`") && email_msg.contains("ui(action=\"install_addon\", slug=\"rich-email-editor\")"), "got: {email_msg}");
    let rust_msg = run("add_tasks", &json!({"title": "Fix Rust compiler error in parser", "quote": "fix rust compiler error in parser", "rules": []}), &me, &hive).unwrap().0;
    assert!(!rust_msg.contains("Matching Marketplace") && !rust_msg.contains("Matching installed"), "unexpected false positive: {rust_msg}");
    let ui_desc = tools().into_iter().find(|t| t["name"] == "ui").unwrap()["description"].as_str().unwrap().to_string();
    assert!(ui_desc.contains("search_addons") && ui_desc.contains("install_addon") && !ui_desc.contains("use_interface") && !ui_desc.contains("task_view") && ui_desc.contains("update_app_meta") && ui_desc.contains("publish_addon"));

    let calls = RefCell::new(Vec::<(String, Value)>::new());
    let hive_meta = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
        Ok(json!({"ok": true, "slug": "demo-app", "repo_url": "https://github.com/example/demo-app"}))
    };
    let up = run("ui", &json!({"action": "update_app_meta", "slug": "demo-app", "repo_url": "https://github.com/example/demo-app"}), &me, &hive_meta).unwrap().0;
    assert!(up.contains("https://github.com/example/demo-app"));
    let pub_r = run("ui", &json!({"action": "publish_addon", "slug": "demo-app", "task": 99}), &me, &hive_meta).unwrap().0;
    assert!(pub_r.contains("demo-app"));
    let log = calls.borrow();
    assert_eq!(log[0].0, "PATCH /api/apps/demo-app");
    assert_eq!(log[0].1["repo_url"], "https://github.com/example/demo-app");
    assert_eq!(log[1].0, "POST /api/addons/publish");
    assert_eq!((&log[1].1["slug"], &log[1].1["gated"], &log[1].1["session"], &log[1].1["task"]), (&json!("demo-app"), &json!(true), &json!("claude:sess-mkt"), &json!(99)));
}

#[test]
fn upload_local_outcome_images_rewrites_local_and_mistaken_api_paths() {
    let dir = std::env::temp_dir().join(format!("hive-img-up-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (img, img2, doc) = (dir.join("shot.png"), dir.join("preview (1).png"), dir.join("notes.md"));
    std::fs::write(&img, b"\x89PNG\r\n\x1a\nfake").unwrap();
    std::fs::write(&img2, b"\x89PNG\r\n\x1a\nfake2").unwrap();
    std::fs::write(&doc, b"# notes").unwrap();
    let uploads = RefCell::new(Vec::<String>::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        assert!(m == "POST" && p.starts_with("/api/files?") && b.unwrap()["data"].as_str().is_some_and(|s| !s.is_empty()));
        uploads.borrow_mut().push(p.to_string());
        Ok(json!({"path": format!("/var/lib/hive/files/{}-shot.png", if p.contains("preview") { 9002 } else { 9001 })}))
    };
    let enc = |p: &std::path::Path| p.display().to_string().replace('/', "%2F").replace(' ', "%20").replace('(', "%28").replace(')', "%29");
    let (hive_img, hive_img2, hive_doc) = (format!("hive://file?path={}", enc(&img)), format!("hive://file?tab=1&path={}&open=1", enc(&img2)), format!("hive://file?path={}", enc(&doc)));
    let md = format!("Done [ok].\n![A](file://{0})\n![B](/api/files{0})\n![C](/api/files/77)\n![D]({0})\n![E]({hive_img})\n- [`shot.png`]({hive_img}) — before\n- [`preview (1).png`]({hive_img2}) — after\n- [notes]({hive_doc})\n- [Rules](hive://knowledge?tab=rules)", img.display());
    let out = upload_local_outcome_images(&md, &hive);
    assert_eq!(out, format!("Done [ok].\n![A](/api/files/9001)\n![B](/api/files/9001)\n![C](/api/files/77)\n![D](/api/files/9001)\n![E](/api/files/9001)\n- [`shot.png`](/api/files/9001) — before\n- [`preview (1).png`](/api/files/9002) — after\n- [notes]({hive_doc})\n- [Rules](hive://knowledge?tab=rules)"));
    assert_eq!(uploads.borrow().len(), 2, "unique local images must upload once each: {:?}", uploads.borrow());
    for (raw, exp) in [("hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png", Some("/Users/you/my shot (1).png")), ("hive://file?foo=1&path=%2FUsers%2Fyou%2Fshot.png&bar=2#top", Some("/Users/you/shot.png")), ("hive://file?other=1", None), ("hive://knowledge?tab=rules", None), ("hive:///Users/you/a%20b.png", Some("/Users/you/a b.png")), (r"/api/filesC:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/C:/Users/you/shot.png", Some("C:/Users/you/shot.png")), (r"/api/files/C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/home/you/my%20shot.png", Some("/home/you/my shot.png")), ("file:///C:/Users/you/shot.png", Some("C:/Users/you/shot.png")), (r"file://C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), (r"C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/77", None), ("https://example.com/a.png", None)] { assert_eq!(local_outcome_image_path(raw).as_deref(), exp, "raw={raw}"); }
    let (ws, br) = (dir.join("ws"), dir.join("brain"));
    let (ws_shot, br_shot) = (ws.join("shots/ui.png"), br.join("other-conv/scratch/staging_qa/01_qr.png"));
    std::fs::create_dir_all(ws_shot.parent().unwrap()).unwrap();
    std::fs::create_dir_all(br_shot.parent().unwrap()).unwrap();
    std::fs::write(&ws_shot, b"\x89PNG\r\n\x1a\nws").unwrap();
    std::fs::write(&br_shot, b"\x89PNG\r\n\x1a\nbr").unwrap();
    let md_rel = "Fixed.\n![QR](/api/files/staging_qa/01_qr.png)\n![UI](shots/ui.png)\n![Already](/api/files/77)";
    let out_rel = upload_local_outcome_images_in(md_rel, &ws.to_string_lossy(), "antigravity:main-conv", std::slice::from_ref(&br), &hive);
    assert_eq!(out_rel, "Fixed.\n![QR](/api/files/9001)\n![UI](/api/files/9001)\n![Already](/api/files/77)");
    assert_eq!(uploads.borrow().len(), 4);
    assert_eq!(upload_local_outcome_images(&md, &hive), out);
    assert_eq!(uploads.borrow().len(), 4, "retry must hit process-local upload cache");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_schema_exposes_status_and_bug_class_rejects_owner_assignee_and_essay_option_details() {
    let all = tools();
    let add_s = &all.iter().find(|t| t["name"] == "add_tasks").unwrap()["inputSchema"];
    assert!(add_s["properties"].get("assignee").is_none() && add_s["properties"]["tasks"]["items"]["properties"].get("assignee").is_none());
    let end_s = &all.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"];
    for k in ["status", "bug_class", "not_a_bug_class_reason"] {
        assert!(end_s["properties"].get(k).is_some(), "missing top-level end_tasks.{k}");
        assert!(end_s["properties"]["tasks"]["items"]["properties"].get(k).is_some(), "missing batch end_tasks.tasks[].{k}");
    }
    assert_eq!(end_s["properties"]["status"]["enum"], json!(["done", "working", "waiting_for_owner", "blocked"]));
    assert_eq!(end_s["properties"]["tasks"]["items"]["required"], json!(["task"]));

    let calls = RefCell::new(Vec::<(String, Value)>::new());
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"ok": true, "id": 12})) };
    let me = Session::claude(Some("sess-enum".into()), "/repo/demo").unwrap();
    assert!(run("add_tasks", &json!({"title": "Human step", "assignee": "owner", "rules": []}), &me, &hive).unwrap_err().contains("waiting_for_owner"));
    assert!(run("add_tasks", &json!({"tasks": [{"title": "Human step", "assignee": "owner", "estimated_mins": 5}], "rules": []}), &me, &hive).unwrap_err().contains("waiting_for_owner"));
    assert!(run("end_tasks", &json!({"task": 12, "status": "bogus", "outcome": "Done"}), &me, &hive).unwrap_err().contains("Invalid `status`"));
    assert!(run("end_tasks", &json!({"task": 12, "status": "done", "done": false, "outcome": "Done"}), &me, &hive).unwrap_err().contains("Conflicting"));
    assert!(run("ask_owner", &json!({"question": "Pick?", "grounded_in": "Checked", "options": [{"label": "A", "detail": "Line 1\nLine 2\nLine 3"}]}), &me, &hive).unwrap_err().contains("too long"));
    assert!(run("end_tasks", &json!({"task": 12, "status": "waiting_for_owner", "why": "Need choice", "need": "Pick?", "options": [{"label": "A", "detail": "x".repeat(190)}]}), &me, &hive).unwrap_err().contains("too long"));
    assert!(run("end_tasks", &json!({"task": 12, "status": "done", "outcome": "Fixed parser bug.", "bug_class": {"title": "Parser class", "invariant": "Validate bounds", "category": "state", "prevention_guard": "unit test"}}), &me, &hive).is_ok());
    assert!(run("end_tasks", &json!({"tasks": [{"task": 12, "status": "waiting_for_owner", "why": "Need choice", "need": "Pick option?", "options": [{"label": "A", "detail": "Fast path"}]}, {"task": 13, "status": "blocked", "depends_on": [12]}]}), &me, &hive).is_ok());
    assert!(run("end_tasks", &json!({"task": 12, "status": "working", "outcome": "  "}), &me, &hive).unwrap_err().contains("non-empty `outcome`"));
    assert!(run("end_tasks", &json!({"task": 12, "status": "working", "outcome": "Root cause: missed tenant key. Patching now."}), &me, &hive).unwrap().0.contains("remains in progress"));
    assert!(run("end_tasks", &json!({"task": 13, "done": false, "outcome": "Live answer via legacy done=false schema."}), &me, &hive).unwrap().0.contains("remains in progress"));
    let log = calls.borrow();
    let prog_posts: Vec<(&str, &Value)> = log.iter().filter(|(k, _)| k.ends_with("/progress")).map(|(k, v)| (k.as_str(), v)).collect();
    assert_eq!((prog_posts.len(), prog_posts[0].0, prog_posts[0].1["outcome"].as_str(), prog_posts[1].0, prog_posts[1].1["outcome"].as_str()), (2, "POST /api/tasks/12/progress", Some("Root cause: missed tenant key. Patching now."), "POST /api/tasks/13/progress", Some("Live answer via legacy done=false schema.")));
    let end_posts: Vec<&Value> = log.iter().filter(|(k, _)| k.starts_with("POST /api/tasks/") && k.ends_with("/end")).map(|(_, v)| v).collect();
    assert_eq!((end_posts.len(), &end_posts[0]["done"], &end_posts[0]["status"], &end_posts[0]["bug_class"]["title"], end_posts[0]["_mcp_schema_ver"].as_u64()), (3, &json!(true), &json!("done"), &json!("Parser class"), Some(MCP_SCHEMA_VER)));
    assert!(end_posts[0]["_mcp_end_fields"].as_array().is_some_and(|a| a.iter().any(|x| x == "bug_class") && a.iter().any(|x| x == "not_a_bug_class_reason")));
    assert_eq!((&end_posts[1]["done"], &end_posts[1]["status"], &end_posts[2]["done"], &end_posts[2]["status"], &end_posts[2]["depends_on"]), (&json!(false), &json!("waiting_for_owner"), &json!(false), &json!("blocked"), &json!([12])));
    let warn_hive = |_: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if p == "/api/rules" { assert_eq!((&b.unwrap()["status"], &b.unwrap()["path_glob"]), (&json!("proposed"), &json!("**/*.rs"))); return Ok(json!({"id": 44, "status": "proposed", "dry_run": {"summary": "Clean: 0 hits"}})); }
        Ok(json!({"ok": true, "warning": "Schema skew warning surfaced"}))
    };
    assert!(run("end_tasks", &json!({"task": 12, "done": true, "outcome": "Done"}), &me, &warn_hive).unwrap().0.contains("Schema skew warning surfaced"));
    let prop = run("add_rule", &json!({"scope": "", "rule": "Avoid legacy helper", "quote": "avoid legacy", "status": "proposed", "path_glob": "**/*.rs", "verifier_snippet": {"kind": "diff_ban", "added_literals": ["legacy_fn"]}}), &me, &warn_hive).unwrap().0;
    assert!(prop.contains("Staged non-blocking rule proposal #44") && prop.contains("Clean: 0 hits"));
    let posts = RefCell::new(Vec::<Value>::new());
    let cap_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { if m == "POST" && p.ends_with("/end") { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); } Ok(json!({"ok": true})) };
    let mut sess = Some(Session::new("antigravity", String::new()));
    let call_end = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"end_tasks","arguments":{"task":12,"done":true,"outcome":"Fixed reconnect crash."}}});
    assert!(handle(&call_end, &mut sess, "", &cap_hive).is_some() && handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}), &mut sess, "", &cap_hive).is_some() && handle(&call_end, &mut sess, "", &cap_hive).is_some());
    let ps = posts.borrow();
    assert_eq!((ps.len(), ps[0]["_mcp_schema_stale"].as_bool(), ps[0].get("_mcp_schema_ver").is_none(), ps[1]["_mcp_schema_ver"].as_u64(), ps[1].get("_mcp_schema_stale").is_none()), (2, Some(true), true, Some(MCP_SCHEMA_VER), true));
}
