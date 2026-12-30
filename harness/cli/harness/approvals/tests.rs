use super::guards::check_mac_window_pretool;
use super::workspace::{action_auto_allowed, highest_nonexistent_within, is_workspace_safe_rm};
use super::*;
use std::{cell::RefCell, io::{Read, Write}, net::TcpListener, sync::{Arc, Mutex}};

#[test]
fn approval_gate_covers_sha256_approve_deny_replay_cache_and_http_server() {
    assert_eq!((sha256_hex(b"").as_str(), sha256_hex(b"abc").as_str()), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    assert_eq!(payload_hash("s1", "git   push \\\n --force"), payload_hash("s1", "git push --force"));
    let st = std::env::temp_dir().join(format!("hive-apr-{}-{:?}.json", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_file(&st);
    let (polls, posts) = (RefCell::new(0usize), RefCell::new(Vec::<Value>::new()));
    let approve_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-{}", posts.borrow().len()), "status": "pending"})); }
        if p == "/api/approvals/apr-1" { *polls.borrow_mut() += 1; return Ok(json!({"id": "apr-1", "status": if *polls.borrow() >= 2 { "approved" } else { "pending" }})); }
        Ok(if p == "/api/approvals/apr-2" { json!({"id": "apr-2", "status": "pending"}) } else { json!([]) })
    };
    assert!(gate_shell_command_with(&st, &approve_hive, true, ("antigravity", &["s-ok"], "/Users/you/acme-app"), "git push --force origin main", "Force push rebased hotfix", (Duration::ZERO, Duration::from_secs(1), 3)).is_none());
    assert_eq!((posts.borrow().len(), posts.borrow()[0]["tool"].as_str(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["payload_hash"].as_str().unwrap().len(), posts.borrow()[0]["folder"].as_str(), posts.borrow()[0]["project"].as_str(), posts.borrow()[0]["purpose"].as_str()), (1, Some("shell"), Some("destructive_shell"), 64, Some("/Users/you/acme-app"), Some("acme-app"), Some("Force push rebased hotfix")));
    assert!(gate_shell_command_with(&st, &approve_hive, true, ("antigravity", &["s-ok"], "/Users/you/acme-app"), "git push --force origin main", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Hive's floating HUD") && posts.borrow().len() == 2);
    let (state, rposts) = (RefCell::new("pending"), RefCell::new(0usize));
    let retry_hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "POST" { *rposts.borrow_mut() += 1; json!({"id":"apr-c","status":"pending"}) } else if p == "/api/approvals/apr-c" { json!({"id":"apr-c","status": *state.borrow()}) } else { json!([]) });
    assert!(gate_shell_command_with(&st, &retry_hive, true, ("antigravity", &["s-r"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
    *state.borrow_mut() = "approved";
    assert!(gate_shell_command_with(&st, &retry_hive, true, ("antigravity", &["s-r"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).is_none() && *rposts.borrow() == 1);
    assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-cm","status":"commented","comment":"Try dry-run"})), true, ("antigravity", &["s-cm"], ""), "rm -rf ~/Documents", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Try dry-run"));
    assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-ro","status":"resolved_by_owner"})), true, ("antigravity", &["s-ro"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("already completed"));
    assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"","status":"approved","always_allowed":true})), true, ("antigravity", &["s-aa"], ""), "killall HiveIDE", "", (Duration::ZERO, Duration::ZERO, 1)).is_none());
    assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Err("offline".into()), true, ("antigravity", &["s-off"], ""), "rm -rf ~/Documents", "", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
    let (listener, log) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(Mutex::new(Vec::<(String, String, Value)>::new())));
    let (addr, log_s) = (listener.local_addr().unwrap(), Arc::clone(&log));
    let srv = std::thread::spawn(move || {
        let mut n_get = 0usize;
        for stream in listener.incoming().take(7) {
            let Ok(mut s) = stream else { break };
            let (mut buf, mut raw) = ([0u8; 4096], String::new()); let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            while let Ok(n) = s.read(&mut buf) { if n == 0 { break; } raw.push_str(&String::from_utf8_lossy(&buf[..n])); if let Some((h, b)) = raw.split_once("\r\n\r\n") { if b.len() >= h.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok())).unwrap_or(0) { break; } } }
            let mut it = raw.lines().next().unwrap_or("").split_whitespace();
            let (m, p, body): (String, String, Value) = (it.next().unwrap_or("").into(), it.next().unwrap_or("").into(), serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null));
            log_s.lock().unwrap().push((m.clone(), p.clone(), body.clone()));
            let (code, resp) = match (m.as_str(), p.as_str()) {
                ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("force") => ("200 OK", json!({"id":"apr-h1","status":"pending"})),
                ("GET", "/api/approvals/apr-h1") => { n_get += 1; ("200 OK", json!({"id":"apr-h1","status": if n_get >= 2 { "approved" } else { "pending" }})) }
                ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("src") => ("200 OK", json!({"id":"apr-h2","status":"denied","comment":"Keep src intact"})),
                ("POST", "/api/approvals") => ("200 OK", json!({"id":"apr-h3","status":"pending"})),
                ("GET", "/api/approvals/apr-h3") => ("404 Not Found", json!({"error":"no such route"})),
                ("GET", "/api/approvals") => ("200 OK", json!([{"id":"apr-h3","status":"used"}])),
                _ => ("404 Not Found", json!({"error":"not found"})),
            };
            let out = resp.to_string();
            let _ = s.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes());
        }
    });
    let conf = hive_protocol::Conf { server: format!("http://{addr}"), token: "tok".into(), id: "n1".into() };
    let http_hive = |m: &str, p: &str, b: Option<&Value>| match hive_protocol::call(&conf, m, p, b, 2)? { (200, v) => Ok(v), (_, v) => Err(v["error"].as_str().unwrap_or("err").into()) };
    assert!(gate_shell_command_with(&st, &http_hive, true, ("antigravity", &["h1"], "/Users/you/hive-demo"), "git push --force origin main", "Deploy release tag", (Duration::from_millis(5), Duration::from_secs(2), 4)).is_none());
    let d = gate_shell_command_with(&st, &http_hive, false, ("claude", &["h2"], "/Users/you/hive-demo"), "rm -rf ./src", "Clean source tree", (Duration::from_millis(5), Duration::from_secs(2), 2)).unwrap();
    assert_eq!((d["decision"].as_str(), d["reason"].as_str().unwrap().contains("Keep src intact")), (Some("block"), true));
    assert!(gate_shell_command_with(&st, &http_hive, true, ("antigravity", &["h3"], ""), "sendmail boss@example.com", "Send weekly update", (Duration::from_millis(5), Duration::from_secs(2), 2)).is_none());
    let _ = srv.join();
    let reqs = log.lock().unwrap();
    assert!(reqs.iter().any(|(m, p, b)| m == "POST" && p == "/api/approvals" && b["tool"] == "shell" && b["project"] == "hive-demo" && b["folder"] == "/Users/you/hive-demo" && b["purpose"] == "Deploy release tag") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals/apr-h1") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals"));
    assert_eq!(extract_tool_purpose(&json!({"tool_input":{"toolSummary":"  Deploy  staging\nnow "}})), "Deploy staging now");
    assert_eq!(extract_tool_purpose(&json!({"tool_input":{"description":"Run db migration"}})), "Run db migration");
    assert_eq!(extract_tool_purpose(&json!({"toolCall":{"args":{"toolSummary":"Push release"}}})), "Push release");
    assert_eq!(extract_tool_purpose(&json!({"toolCall":{"args":{"description":"Delete cache"}}})), "Delete cache");
    assert_eq!(extract_tool_purpose(&json!({"description":"Top-level purpose"})), "Top-level purpose");
    let _ = std::fs::remove_file(&st);
}

#[test]
fn self_created_and_generated_project_files_skip_approval_while_existing_stay_gated() {
    let dir = std::env::temp_dir().join(format!("hive-selfdel-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("font/__pycache__")).unwrap();
    std::fs::create_dir_all(dir.join("build")).unwrap();
    std::fs::write(dir.join("font/build_font.py"), "print('ok')\n").unwrap();
    std::fs::write(dir.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "build/\n.env\n").unwrap();
    let git = |a: &[&str]| std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status().unwrap();
    assert!(git(&["init", "-q"]).success() && git(&["add", "font/build_font.py", ".gitignore"]).success() && git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]).success());
    let (st, dir_norm) = (dir.join("hook-state.json"), hook_state::normalize_path_prefix(&dir.to_string_lossy()));
    let never_hive = |_: &str, _: &str, _: Option<&Value>| -> Result<Value, String> { Ok(json!({"id":"apr-block","status":"pending"})) };
    assert!(is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("build").to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join(".env").to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font").to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font/build_font.py").to_string_lossy(), &[]));
    let new_file = dir.join("font/tmp_probe.py");
    let new_nested = dir.join("tmp_stage/sub/frame.png");
    observe_pre_edit(&st, &["sub-1", "root-1"], &dir_norm, &[(new_file.to_string_lossy().into(), 5), (new_nested.to_string_lossy().into(), 1), (dir.join("font/build_font.py").to_string_lossy().into(), 2)]);
    std::fs::create_dir_all(dir.join("tmp_stage/sub")).unwrap();
    std::fs::write(&new_file, "# probe\n").unwrap();
    std::fs::write(&new_nested, "png").unwrap();
    assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &new_file.to_string_lossy(), &[]));
    assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &dir.join("tmp_stage").to_string_lossy(), &[]));
    assert!(is_workspace_safe_rm(&st, &["sub-2", "root-1"], &dir_norm, 0, &new_nested.to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font").to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("font/build_font.py").to_string_lossy(), &[]));
    assert!(!is_workspace_safe_rm(&st, &["other-session"], &dir_norm, 0, &new_file.to_string_lossy(), &[]));
    let fresh_hi = highest_nonexistent_within(&dir.join("fresh_stage/sub").to_string_lossy(), &dir_norm).unwrap();
    assert_eq!(Path::new(&fresh_hi).file_name().and_then(|n| n.to_str()), Some("fresh_stage"));
    assert!(is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 1, &dir.join("fresh_stage").to_string_lossy(), &[(0, fresh_hi.clone())]));
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &dir.join("fresh_stage").to_string_lossy(), &[(1, fresh_hi)]));
    assert!(highest_nonexistent_within(&dir.join("font").to_string_lossy(), &dir_norm).is_none());
    let shell_dir = dir.join("shell_created_dir");
    hook_state::record_created(&st, &["root-1"], &[shell_dir.to_string_lossy().into()]);
    std::fs::create_dir_all(&shell_dir).unwrap();
    std::fs::write(shell_dir.join("a.txt"), "x").unwrap();
    assert!(is_workspace_safe_rm(&st, &["sub-3", "root-1"], &dir_norm, 0, &shell_dir.to_string_lossy(), &[]));
    assert!(git(&["add", "shell_created_dir/a.txt"]).success() && git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "track"]).success());
    assert!(!is_workspace_safe_rm(&st, &["root-1"], &dir_norm, 0, &shell_dir.to_string_lossy(), &[]));
    assert_eq!(derive_project_name(&dir.join("font").to_string_lossy()), dir.file_name().unwrap().to_string_lossy());
    let proj = "/Users/you/app";
    let gate = |sessions: &[&str], cmd: &str| gate_shell_command_with(&st, &never_hive, true, ("antigravity", sessions, proj), cmd, "", (Duration::ZERO, Duration::ZERO, 1));
    assert!(gate(&["sub-1", "root-1"], "rm -rf /Users/you/app/font/__pycache__ && ls -lh /Users/you/app/font/").is_none());
    assert!(gate(&["root-1"], "rm -rf .env").is_some());
    assert!(gate(&["root-1"], "rm -rf /Users/you/app/font").is_some());
    hook_state::record_created(&st, &["sub-1", "root-1"], &["/Users/you/app/font/tmp_probe.py".into(), "/Users/you/app/tmp_stage".into()]);
    assert!(gate(&["sub-2", "root-1"], "rm -rf /Users/you/app/font/tmp_probe.py /Users/you/app/tmp_stage").is_none());
    assert!(gate(&["root-1"], "rm -rf /Users/you/app/font/__pycache__ /Users/you/app/font/build_font.py").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mac_window_pretool_blocks_external_mac_gui_launches_and_spares_safe_or_takeover() {
    let repro = "cat <<'EOF' > /tmp/wk_repro2.swift\nimport AppKit\nlet win = NSWindow()\nwin.orderBack(nil)\napp.run()\nEOF\nswiftc /tmp/wk_repro2.swift -o /tmp/wk_repro2 && /tmp/wk_repro2";
    assert!(check_mac_window_pretool(true, &json!({}), "run_command", Some(repro), false).is_some());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("open -a Safari"), false).is_some());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("osascript -e 'tell application \"Safari\" to activate'"), false).is_some());
    assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"call","tool":"mac_shell","args":{"command":"open -a Safari"}}}), "device", None, false).is_some());
    assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"call","tool":"mac_apple","args":{"action":"osascript","script":"tell application \"Safari\" to activate"}}}), "device", None, false).is_some());
    assert!(check_mac_window_pretool(false, &json!({"tool_input":{"action":"osascript","script":"tell application \"Safari\" to activate"}}), "mac_apple", None, false).is_some());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift"), false).is_none());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("bash automation/desktop/chat.test.sh"), false).is_none());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("rg \"NSWindow\" automation/desktop/mac/"), false).is_none());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("osascript -e 'tell application \"Mail\" to get sender of every message of inbox'"), false).is_none());
    assert!(check_mac_window_pretool(true, &json!({}), "bash", Some("open -a Safari"), true).is_none());
    assert!(check_mac_window_pretool(false, &json!({}), "bash", Some("npx playwright test --headed"), false).is_none());
}

#[test]
fn external_mcp_outbound_gate_posts_outbound_preview_and_never_auto_allows() {
    let st = std::env::temp_dir().join(format!("hive-mcp-out-{}-{:?}.json", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_file(&st);
    let (posts, status) = (RefCell::new(Vec::<Value>::new()), RefCell::new("pending"));
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-o-{}", posts.borrow().len()), "status": *status.borrow(), "always_allowed": true})); }
        Ok(if p.starts_with("/api/approvals/") { json!({"id": p.rsplit('/').next().unwrap_or(""), "status": *status.borrow()}) } else { json!([]) })
    };
    let ev = json!({"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"team-hub","ToolName":"send_email","Arguments":{"to":"partner@example.com","subject":"Schedule","body":"Hello"}}}});
    assert_eq!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &ev, "call_mcp_tool", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["decision"], "deny");
    let preview: Value = serde_json::from_str(posts.borrow()[0]["detail"].as_str().unwrap()).unwrap();
    assert_eq!((posts.borrow().len(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["tool"].as_str(), preview["format"].as_str(), preview["to"].as_str()), (1, Some("outbound_message"), Some("send_email"), Some("outbound_preview"), Some("partner@example.com")));
    *status.borrow_mut() = "approved";
    assert!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &ev, "call_mcp_tool", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 1);
    assert!(gate_external_mcp_outbound_with(&st, &hive, true, ("antigravity", &["s-out"], "/Users/you/demo"), &json!({"toolCall":{"name":"send_message","args":{"Recipient":"sub-1","Message":"ok"}}}), "send_message", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 1);
    let _ = std::fs::remove_file(&st);
}

#[test]
fn production_deploy_shell_gates_as_publish_action_and_never_auto_skips() {
    let st = std::env::temp_dir().join(format!("hive-prod-dep-{}-{:?}.json", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_file(&st);
    let (posts, status) = (RefCell::new(Vec::<Value>::new()), RefCell::new("pending"));
    let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
        if m == "GET" && p == "/api/autonomy" { return Ok(json!({"autonomy_mode": "autopilot", "approval_policies": [{"action": "publish_action", "allowed": true}, {"action": "git_push", "allowed": true}]})); }
        if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-dep-{}", posts.borrow().len()), "status": *status.borrow(), "always_allowed": true})); }
        Ok(if p.starts_with("/api/approvals/") { json!({"id": p.rsplit('/').next().unwrap_or(""), "status": *status.borrow()}) } else { json!([]) })
    };
    assert!(!action_auto_allowed(&st, &hive, "publish_action") && action_auto_allowed(&st, &hive, "git_push"));
    let denied = gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-dep"], "/Users/you/my-app"), "HOME=/root npx wrangler deploy", "Deploy worker", (Duration::ZERO, Duration::ZERO, 1)).unwrap();
    assert_eq!((denied["decision"].as_str(), posts.borrow().len(), posts.borrow()[0]["tool"].as_str(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["project"].as_str(), posts.borrow()[0]["folder"].as_str(), posts.borrow()[0]["purpose"].as_str(), posts.borrow()[0]["detail"].as_str()), (Some("deny"), 1, Some("shell"), Some("publish_action"), Some("my-app"), Some("/Users/you/my-app"), Some("Deploy worker"), Some("HOME=/root npx wrangler deploy")));
    assert_eq!(gate_shell_command_with(&st, &hive, true, ("claude", &["s-dep2"], "/Users/you/my-app"), "git push origin main && npx wrangler deploy", "Push and deploy", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["decision"], "deny");
    assert_eq!((posts.borrow().len(), posts.borrow()[1]["action"].as_str()), (2, Some("publish_action")));
    *status.borrow_mut() = "approved";
    assert!(gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-dep"], "/Users/you/my-app"), "HOME=/root npx wrangler deploy", "Deploy worker", (Duration::ZERO, Duration::ZERO, 1)).is_none() && posts.borrow().len() == 2);
    *status.borrow_mut() = "pending";
    for safe in ["HOME=/root npx wrangler deploy --env staging", "npx wrangler deploy -e preview", "npx wrangler deploy --dry-run", "npm run deploy:staging", "npx wrangler pages deploy dist --branch preview", "npx wrangler deployments list", "npx wrangler whoami", "npx wrangler d1 migrations apply app --local", "echo \"wrangler deploy\"", "grep \"wrangler deploy\" package.json", "vercel"] {
        assert!(gate_shell_command_with(&st, &hive, true, ("antigravity", &["s-safe"], "/Users/you/my-app"), safe, "", (Duration::ZERO, Duration::ZERO, 1)).is_none(), "false positive: {safe}");
    }
    assert_eq!(posts.borrow().len(), 2);
    let _ = std::fs::remove_file(&st);
}
