use super::super::write_atomic;
use super::attachments::{
    cache_antigravity_desktop_title_at, cache_antigravity_desktop_title_from_sqlite_at,
    extract_agy_title, inbox_poll_due, intercept_remote_file_read_at,
    materialize_remote_attachments_at, parse_pbtxt_title,
};
use super::stop_gate::{desktop_wait_inbox_stop_nudge_at, evaluate_stop_gate, wait_inbox_bin_for};
use super::store::now_secs;
use super::subagents::has_waiting_bg_timer;
use super::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};

#[test]
fn agy_desktop_title_cache_fetches_and_respects_ttl() {
    assert_eq!(extract_agy_title(&json!({"annotations":{"title":"Custom"},"state":{"summary":"Auto"}})).as_deref(), Some("Custom"));
    assert_eq!(extract_agy_title(&json!({"annotations":{"title":" "},"state":{"summary":"Auto Summary"}})).as_deref(), Some("Auto Summary"));
    assert_eq!(extract_agy_title(&json!({"conversation":{"state":{"summary":"Wrapped"}}})).as_deref(), Some("Wrapped"));
    assert_eq!(extract_agy_title(&json!({})), None);
    cache_antigravity_desktop_title("");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (addr, hits) = (l.local_addr().unwrap().to_string(), Arc::new(AtomicUsize::new(0)));
    let hb = Arc::clone(&hits);
    let srv = std::thread::spawn(move || for i in 0..2 {
        let Ok((mut s, _)) = l.accept() else { break };
        let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
        let (mut req, mut buf) = (String::new(), [0u8; 4096]);
        while !req.contains('}') {
            match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])) }
        }
        assert!(req.starts_with("POST /product.v1.ConversationService/GetConversation ") && req.to_ascii_lowercase().contains("connect-protocol-version: 1") && req.to_ascii_lowercase().contains("x-antigravity-csrf-token: tok-123") && req.contains("\"conversationId\":\"conv-ttl\""));
        hb.fetch_add(1, Ordering::SeqCst);
        let body = if i == 0 { r#"{"annotations":{"title":""},"state":{"summary":"Review And Merge PRs"}}"# } else { r#"{"annotations":{"title":"Renamed"},"state":{"summary":"Old"}}"# };
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
    });
    let p = std::env::temp_dir().join(format!("hive-agy-titles-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&p);
    cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
    assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Review And Merge PRs"), 1));
    cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    write_atomic(&p, &serde_json::to_vec(&json!({"conv-ttl":{"title":"Stale","updated":now_secs().saturating_sub(400)}})).unwrap());
    cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
    assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Renamed"), 2));
    let _ = srv.join(); let _ = std::fs::remove_file(&p);
    assert_eq!(parse_pbtxt_title(r#"title:"Migrate \"Demo\" App" last_user_view_time:{seconds:1}"#).as_deref(), Some("Migrate \"Demo\" App"));
    let dirty = std::env::temp_dir().join(format!("hive-inbox-dirty-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&dirty);
    let (mut seen, mut flag) = (Vec::new(), false);
    assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1") && flag);
    assert!(!inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
    write_atomic(&dirty, br#"{"sess-1":1001}"#);
    assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
    assert!(!inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
    write_atomic(&dirty, br#"{"sess-1":1002}"#);
    assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
    let (db, cp, clr) = (std::env::temp_dir().join(format!("hive-agy-s-{}.db", std::process::id())), std::env::temp_dir().join(format!("hive-agy-s-{}.json", std::process::id())), std::env::temp_dir().join(format!("hive-clr-{}.json", std::process::id())));
    for f in [&dirty, &db, &cp, &clr] { let _ = std::fs::remove_file(f); }
    if std::process::Command::new("sqlite3").args([&db.to_string_lossy(), "create table conversation_summaries(conversation_id text, title text); insert into conversation_summaries values('conv-sql','Review And Merge Pull Requests');"]).status().is_ok_and(|s| s.success()) {
        assert!(cache_antigravity_desktop_title_from_sqlite_at(&cp, &db, "conv-sql") && read_doc(&cp)["conv-sql"]["title"].as_str() == Some("Review And Merge Pull Requests") && !cache_antigravity_desktop_title_from_sqlite_at(&cp, &db, "bad'id"));
    }
    set_pending_prompt(&clr, "s1", "Check out this link"); mark_task_recorded(&clr, "s1", false);
    set_pending_prompt(&clr, "s1", "Check out this link"); assert!(pending_prompt(&clr, "s1").is_none());
    set_pending_prompt(&clr, "s1", "Now ship the bridge fix"); assert!(pending_prompt(&clr, "s1").is_some());
    mark_prompt_cleared(&clr, "s1", "Pre-tracked ask"); set_pending_prompt(&clr, "s1", "Pre-tracked ask"); assert!(pending_prompt(&clr, "s1").is_none());
    let two = vec![json!({"id":10,"status":"open","title":"Task Alpha"}), json!({"id":11,"status":"working","title":"Task Beta"}), json!({"id":12,"status":"open","assignee":"owner","title":"Human task"}), json!({"id":13,"status":"waiting_on","title":"Dep task"}), json!({"id":14,"status":"needs","title":"Paused ask"}), json!({"id":15,"status":"idle","progress":"Paused by owner.","title":"Owner paused"})];
    assert!(independent_open_tasks(&two).len() == 2 && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_some_and(|m| m.contains("2 independent open tasks") && m.contains("#10 Task Alpha") && m.contains("#11 Task Beta")) && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_none());
    clear_parallel_nudge(&clr, "p1"); track_subagent_start(&clr, "p1", "call_1"); remember_subagent_task(&clr, "p1", &["call_1"], 10, "Alpha Worker");
    let mut three = two.clone(); three.push(json!({"id":16,"status":"working","title":"Task Gamma"}));
    assert!(active_subagent_count(&clr, "p1") == 1 && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_some_and(|m| m.contains("3 independent open tasks") && m.contains("only 1 active subagent") && m.contains("#11 Task Beta") && m.contains("#16 Task Gamma") && !m.contains("#10 Task Alpha")) && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_none());
    track_subagent_start(&clr, "p1", "call_2");
    assert!(active_subagent_count(&clr, "p1") == 2 && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_none());
    track_subagent_start(&clr, "p1", "call_3");
    assert!(active_subagent_count(&clr, "p1") == 3 && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_none());
    for cid in ["call_2", "call_3"] { track_subagent_end(&clr, "p1", cid); }
    track_subagent_rekey(&clr, "p1", "call_1", "sub-conv-1");
    assert!(uncovered_working_warning(&clr, "p1", &three, "Switch to unrelated prompt").is_some_and(|w| w.contains("#11 Task Beta") && w.contains("#16 Task Gamma") && !w.contains("#10")));
    record_prompt(&clr, "p1", "Follow-up prompt while subagent active");
    assert!(active_subagent_count(&clr, "p1") == 1 && active_pinned_task_ids(&clr, "p1").contains(&10));
    track_subagent_end(&clr, "p1", "sub-conv-1");
    assert!(active_subagent_count(&clr, "p1") == 0 && !has_waiting_bg_timer(&clr, "p1") && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_some());
    let list_out = json!({"output": "You have 3 active subagent(s):\n[{\"conversationId\":\"sub-run-1\",\"state\":\"running\"},{\"conversationId\":\"sub-wait-2\",\"state\":\"waiting_for_dependents\"},{\"conversationId\":\"sub-idle-3\",\"state\":\"idle\"}]"});
    sync_subagents_list(&clr, "p1", &[&list_out]);
    assert_eq!(active_subagent_count(&clr, "p1"), 2);
    let list_done = json!({"output": "[{\"conversationId\":\"sub-run-1\",\"state\":\"idle\"},{\"conversationId\":\"sub-wait-2\",\"state\":\"running\"}]"});
    sync_subagents_list(&clr, "p1", &[&list_done]);
    assert_eq!(active_subagent_count(&clr, "p1"), 1);
    track_subagent_end(&clr, "p1", "sub-wait-2");
    let open_only = vec![json!({"id":20,"status":"open","title":"Fix stroke distortion"}), json!({"id":21,"status":"open","title":"Benchmark SSR rewrite"}), json!({"id":22,"status":"waiting_on","title":"Follow-up"})];
    assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("#20") && r.contains("Fix stroke distortion") && r.contains("#21") && r.contains("Benchmark SSR rewrite") && r.contains("PARALLEL SUBAGENT COMMAND") && !r.contains("#22")));
    assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("SECOND STOP ATTEMPT BLOCKED")));
    assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Allow { mark_idle: true, skip_checks: true }));
    let non_act = vec![json!({"id":30,"status":"open","assignee":"owner","title":"Owner review"}), json!({"id":31,"status":"waiting_on","title":"Dep"}), json!({"id":32,"status":"needs","title":"Ask"}), json!({"id":33,"status":"idle","progress":"Paused by owner.","title":"Paused"}), json!({"id":34,"status":"queued","title":"Later"}), json!({"id":35,"status":"open","blocked_by":[30],"title":"Blocked"})];
    assert!(matches!(evaluate_stop_gate(&clr, "s-clean", true, &non_act, None, "INV"), StopDecision::Allow { mark_idle: true, skip_checks: false }));
    track_subagent_start(&clr, "s-part", "call_a");
    assert!(matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("only 1 active subagent")) && matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true }));
    track_subagent_end(&clr, "s-part", "unrekeyed-cid-1");
    assert!(matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Block(_)));
    let one_open = vec![json!({"id":29,"status":"working","title":"Solo bg task"})]; track_subagent_start(&clr, "s-wait", "call_w");
    let exp_cmd = format!("{} wait-inbox s-wait --timeout 1200", resolved_hive_bin());
    assert!(matches!(evaluate_stop_gate(&clr, "s-wait", true, &one_open, None, "INV"), StopDecision::Block(r) if r.contains(&exp_cmd)));
    let fake_mac = clr.parent().unwrap().join("fake-hive-bin"); std::fs::write(&fake_mac, b"").unwrap();
    assert_eq!((wait_inbox_bin_for(Some(&fake_mac), None), wait_inbox_bin_for(None, Some(Path::new("/usr/local/bin/hive"))), wait_inbox_bin_for(None, Some(Path::new("/tmp/deps/hive-abc123"))), wait_inbox_bin_for(None, Some(Path::new("/opt/My Hive/hive")))), (fake_mac.to_string_lossy().into_owned(), "/usr/local/bin/hive".into(), "hive".into(), "'/opt/My Hive/hive'".into()));
    let _ = std::fs::remove_file(&fake_mac);
    let wpid = clr.parent().unwrap().join("wait-inbox-s-wait-ok.pid"); std::fs::write(&wpid, std::process::id().to_string()).unwrap(); track_subagent_start(&clr, "s-wait-ok", "call_w2");
    assert!(matches!(evaluate_stop_gate(&clr, "s-wait-ok", true, &one_open, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true }));
    set_flag(&clr, "s-wait-ok", "edited");
    assert!(matches!(evaluate_stop_gate(&clr, "s-wait-ok", true, &one_open, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: false }));
    mark_waiting_bg(&clr, "s-wait-ok");
    assert!(matches!(evaluate_stop_gate(&clr, "s-wait-ok", true, &one_open, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: false }));
    let _ = std::fs::remove_file(&wpid);
    record_touched(&clr, "s-open-ed", &[("/tmp/a.swift".into(), 5)]);
    assert!(matches!(evaluate_stop_gate(&clr, "s-open-ed", true, &open_only, None, "INV"), StopDecision::Block(_)));
    assert!(matches!(evaluate_stop_gate(&clr, "s-open-ed", true, &open_only, None, "INV"), StopDecision::Block(_)));
    assert!(matches!(evaluate_stop_gate(&clr, "s-open-ed", true, &open_only, None, "INV"), StopDecision::Allow { mark_idle: true, skip_checks: false }));
    let par_tasks = vec![json!({"id":301,"status":"working","title":"Install downloaded Alpha Sans (.ttf) font on MacBook and select it in active app/document","quote":"Install font and select in Pages"}), json!({"id":302,"status":"working","title":"Design & implement instant pre-generated AlphaSans-Regular.ttf download","quote":"Make font download instant"}), json!({"id":303,"status":"working","title":"Deploy owner-approved @demo X link, post-round coffee copy, and V7 updates","quote":"Deploy V7 and coffee copy"}), json!({"id":304,"status":"working","title":"Complete Stage 2 Svelte 5 + SvelteKit 2 + TypeScript SSR migration (direct D1 + parity, verify on demo-svelte.pages.dev)","quote":"Finish stage 2 sveltekit migration"})];
    assert_eq!((best_matching_task_id(&par_tasks, "Approved Live Deploy Engineer (V7 + @demo + Coffee Copy)", "Deploy V7 updates and coffee copy"), best_matching_task_id(&par_tasks, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer", "Complete Svelte 5 SSR migration"), best_matching_task_id(&par_tasks, "Pages Font Installer", "Open Pages and select installed font on MacBook"), best_matching_task_id(&par_tasks, "Instant Download Worker", "Pre-generate AlphaSans-Regular.ttf instant download"), best_matching_task_id(&par_tasks, "Worker", "Finish #302 cleanly"), best_matching_task_id(&par_tasks, "Pages", "")), (Some(303), Some(304), Some(301), Some(302), Some(302), Some(301)));
    assert_eq!(resolve_subagent_task(&clr, "match-s", &json!({"id":"call_svelte","call_id":"call_svelte","name":"SvelteKit Stage 2 Direct-D1 & Full Parity Engineer","prompt":"Migrate to SvelteKit 2 SSR"}), &par_tasks), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into())));
    track_subagent_rekey(&clr, "match-s", "call_svelte", "sub-uuid-304");
    assert_eq!(subagent_heartbeat_payload(&clr, "", "sub-uuid-304", "edit_file", "/repo/src/App.svelte", "", 20).map(|(t, v)| (t, v["name"].as_str().unwrap().to_string(), v["summary"].as_str().unwrap().to_string())), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into(), "Editing src/App.svelte".into())));
    assert!(subagent_heartbeat_payload(&clr, "match-s", "sub-uuid-304", "edit_file", "/repo/src/App.svelte", "", 20).is_none());
    assert_eq!(resolve_subagent_task(&clr, "match-s", &json!({"id":"sub-uuid-304","status":"done","summary":"Stopped"}), &par_tasks), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into())));
    assert_eq!(select_reply_sync_target(&[], "Any reply"), None);
    assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task"})], "First answer"), Some((77, false)));
    assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task","outcome":"Saved draft"})], "Follow-up"), Some((77, true)));
    assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task","progress":"Running tests"})], "Follow-up"), Some((77, true)));
    assert_eq!(select_reply_sync_target(&par_tasks, "Completed the SvelteKit Stage 2 SSR cutover on demo-svelte.pages.dev"), Some((304, true)));
    assert_eq!(select_reply_sync_target(&par_tasks, "All set — check the results above and let me know."), None);
    let fl = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (faddr, fhits) = (fl.local_addr().unwrap().to_string(), Arc::new(AtomicUsize::new(0)));
    let fhb = Arc::clone(&fhits);
    let fsrv = std::thread::spawn(move || {
        if let Ok((mut s, _)) = fl.accept() {
            let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let (mut req, mut buf) = (String::new(), [0u8; 4096]);
            while !req.contains("\r\n\r\n") { match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])) } }
            assert!(req.starts_with("GET /api/files/10185-Screenshot%2005.51.png ") && req.to_ascii_lowercase().contains("authorization: bearer tok-file"));
            fhb.fetch_add(1, Ordering::SeqCst);
            let png = b"\x89PNG\r\n\x1a\nFAKE";
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len());
            let _ = s.write_all(png);
        }
    });
    let cdir = std::env::temp_dir().join(format!("hive-att-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cdir);
    let msg = "From owner about task #1: check this\n\nAttachment: /var/lib/hive/files/10185-Screenshot 05.51.png\nAttachment: /var/lib/hive/files/../etc/passwd";
    let (rw1, s1) = materialize_remote_attachments_at(msg, &cdir, &format!("http://{faddr}"), "tok-file");
    let exp_local = cdir.join("10185-Screenshot 05.51.png");
    assert!(s1 == vec![exp_local.to_string_lossy().into_owned()] && rw1.contains(&format!("Attachment: {}", exp_local.display())) && !rw1.contains("/var/lib/hive/files/10185-") && rw1.contains("../etc/passwd") && fhits.load(Ordering::SeqCst) == 1);
    let (rw2, s2) = materialize_remote_attachments_at(msg, &cdir, &format!("http://{faddr}"), "tok-file");
    assert!(rw2 == rw1 && s2 == s1 && fhits.load(Ordering::SeqCst) == 1);
    assert!(intercept_remote_file_read_at("read_file", "/var/lib/hive/files/10185-Screenshot 05.51.png", &cdir, &format!("http://{faddr}"), "tok-file").is_some_and(|m| m.contains(&exp_local.to_string_lossy().into_owned())));
    assert!(intercept_remote_file_read_at("edit_file", "/var/lib/hive/files/10185-Screenshot 05.51.png", &cdir, &format!("http://{faddr}"), "tok-file").is_none());
    assert!(browser_autonomy_hint("Enable SEPA Debit in Stripe Dashboard").is_some_and(|h| h.contains("hive_hive:device") && h.contains("SSO")));
    assert!(browser_autonomy_hint("Sign in to the grant portal and apply for credits").is_some_and(|h| h.contains("Google/GitHub/Apple SSO")));
    assert!(browser_autonomy_hint("Refactor the sort helper in utils.rs").is_none() && browser_autonomy_hint("Apply this diff to parser.rs").is_none());
    assert!(is_hive_wait_inbox_cmd(Some("exec /Applications/Hive.app/Contents/MacOS/hive wait-inbox sess-1 --timeout 1200")) && !is_hive_wait_inbox_cmd(Some("cargo test")) && !is_hive_wait_inbox_cmd(None));
    let (mut seen2, mut flag2) = (Vec::new(), false);
    assert!(inbox_poll_due_ttl(&mut seen2, &mut flag2, true, &dirty, "sess-ttl", 2) && !inbox_poll_due_ttl(&mut seen2, &mut flag2, true, &dirty, "sess-ttl", 2));
    let desk_brain = std::env::temp_dir().join(format!("hive-desk-brain-{}", std::process::id()));
    std::fs::create_dir_all(desk_brain.join("desk-nudge")).unwrap();
    let needs_t = vec![json!({"id":55,"status":"needs","title":"Await approval"})];
    assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some_and(|m| m.contains("wait-inbox desk-nudge --timeout 1200")));
    assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none());
    record_prompt(&clr, "desk-nudge", "Next owner turn");
    let wpid_dn = clr.parent().unwrap().join("wait-inbox-desk-nudge.pid"); std::fs::write(&wpid_dn, std::process::id().to_string()).unwrap();
    assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none());
    let _ = std::fs::remove_file(&wpid_dn);
    assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some());
    assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "cli-not-desk", &needs_t).is_none());
    mark_ownership_transferred(&clr, &["desk-nudge"]);
    assert!(is_ownership_transferred(&clr, "desk-nudge") && desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none() && matches!(evaluate_stop_gate(&clr, "desk-nudge", true, &open_only, Some("Old ask"), "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true }));
    clear_ownership_transferred(&clr, &["desk-nudge"]);
    assert!(!is_ownership_transferred(&clr, "desk-nudge") && desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some());
    for sys in ["[Notice] All your background tasks have been stopped due to server restart", "[Notice] All your subagents and background tasks have been stopped due to server restart", "<SYSTEM_MESSAGE>\n[Notice] All your background tasks have been stopped due to server restart\n</SYSTEM_MESSAGE>", "<system-reminder>keep going</system-reminder>", "All your background tasks have been stopped due to server restart"] {
        assert!(is_system_only_prompt(sys), "expected system-only: {sys}"); record_prompt(&clr, "sys-only", sys); set_pending_prompt(&clr, "sys-only", sys);
    }
    assert!(session_state(&clr, "sys-only").0.is_empty() && pending_prompt(&clr, "sys-only").is_none());
    for real in ["Fix the [Notice] server restart stop hook bug", "[Hive Seamless Continuation] Continuing Hive session \"c307d1d0\".", "ship it"] {
        assert!(!is_system_only_prompt(real), "real owner prompt must not be filtered: {real}");
    }
    assert!(inbox_ownership_transferred(&json!({"ownership_transferred":true})) && inbox_ownership_transferred(&json!({"coordinator_conflict":true,"active_coordinator":"hive:worker"})) && !inbox_ownership_transferred(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"})));
    assert!(inbox_must_stand_down(&json!({"ownership_transferred":true}), true) && inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"hive:worker"}), true) && inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"}), false) && !inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"}), true));
    set_session_alias(&clr, "rt-4c7a", "antigravity:sess-c307");
    assert_eq!((session_alias(&clr, "rt-4c7a").as_deref(), session_runtime_aliases(&clr, "sess-c307")), (Some("sess-c307"), vec!["sess-c307".into(), "rt-4c7a".into()]));
    assert_eq!(extract_continuation_session("[Hive Seamless Continuation] Continuing Hive session \"c307d1d0\" in folder \"/x\"").as_deref(), Some("c307d1d0"));
    assert_eq!(detect_continuation_alias(&json!({"toolCall":{"args":{"Arguments":{"session":"antigravity:c307d1d0"}}}}), "add_tasks", None).as_deref(), Some("c307d1d0"));
    assert_eq!(detect_continuation_alias(&json!({}), "run_command", Some("hive wait-inbox c307d1d0 --timeout 1200")).as_deref(), Some("c307d1d0"));
    assert_eq!((format_wait_inbox_cmd("hive", "rt-4c7a", "sess-c307"), format_wait_inbox_cmd("hive", "sess-c307", "sess-c307")), ("hive wait-inbox rt-4c7a sess-c307 --timeout 1200".into(), "hive wait-inbox sess-c307 --timeout 1200".into()));
    let wpid_al = clr.parent().unwrap().join("wait-inbox-rt-4c7a.pid"); std::fs::write(&wpid_al, std::process::id().to_string()).unwrap();
    assert!(wait_inbox_watcher_alive(&clr, "sess-c307")); let _ = std::fs::remove_file(&wpid_al);
    assert_eq!((detect_runtime_kind(true, "desk-nudge", true, Some(desk_brain.parent().unwrap().parent().unwrap())), detect_runtime_kind(true, "cli-only", true, Some(&desk_brain)), detect_runtime_kind(true, "desk-only", false, Some(&desk_brain))), ("cli", "cli", "desktop"));
    for (inp, exp) in [
        ("From owner about task #101: update on training???", Some("update on training???")), ("From owner about task #101: update?", Some("update?")), ("From owner: why?", Some("why?")),
        ("From owner about task #9: > Follow up on “Train”\n\nstatus?", Some("status?")), ("From owner about task #9: Clarification selected: continue, wtf? what's the progress???", Some("continue, wtf? what's the progress???")),
        ("From owner about task #9: Clarification selected: Option 2\nAdditional owner note: why did it fail?", Some("why did it fail?")),
        ("From owner: ok", None), ("From owner: continue", None), ("From owner: ?", None), ("From owner: Clarification selected: Approve & build", None), ("From worker #1 about task #5: status?", None), ("Ambient Manager advisory: check perf", None),
    ] { assert_eq!(extract_substantive_inbox_prompt(inp).as_deref(), exp, "{inp}"); }
    track_inbox_owner_prompts(&clr, "inb-s", &["From owner about task #101: update?"]); assert_eq!(pending_prompt(&clr, "inb-s").as_deref(), Some("update?"));
    let _ = std::fs::remove_dir_all(&desk_brain);
    let _ = fsrv.join(); let _ = std::fs::remove_dir_all(&cdir);
    for f in [&db, &cp, &clr] { let _ = std::fs::remove_file(f); }
}

#[test]
fn commit_reminders_prompt_tracking_and_rule_cues() {
    let p = std::env::temp_dir().join(format!("hive-hs-new-{}.json", std::process::id())); let _ = std::fs::remove_file(&p);
    let t = hive_rules::DIRTY_FILE_COMMIT_THRESHOLD;
    let (soft, hard) = (atomic_commit_reminder("/repo", t, false).unwrap(), atomic_commit_reminder("/repo", t, true).unwrap());
    assert!(atomic_commit_reminder("/repo", t - 1, false).is_none() && atomic_commit_reminder("/repo", t - 1, true).is_none());
    assert!(soft.contains(&format!("{t} uncommitted files")) && soft.contains("local `git commit`") && soft.contains("NO owner approval") && soft.contains("do NOT `git push`") && !soft.contains("commit & push") && !soft.contains("commit/push"));
    assert!(hard.contains(&format!("{t} uncommitted files")) && hard.contains("atomic local `git commit`s") && hard.contains("do NOT `git push`"));
    let old = [json!({"id":1,"status":"done","quote":"Please fix the bug in the app and check the sidebar"}), json!({"id":2,"status":"done","quote":"Can you update the homepage layout and add unit tests"}), json!({"id":3,"status":"done","quote":"run tests"}), json!({"id":4,"status":"done","quote":"Ship the sidebar animation polish and verify tests"})];
    for np in ["Please check the logs", "Can you fix the header color", "Fix the sidebar padding and also add dark mode tests", "run tests", "[Image 1: login.png] fix the login button alignment", "> Follow up on \"Old Task\"\n\nexplain the auth flow"] { assert!(!prompt_tracked_in_tasks(np, &old), "fp: {np}"); }
    assert!(prompt_tracked_in_tasks("Ship the sidebar animation polish and verify tests", &old) && prompt_tracked_in_tasks("[Image 1: shot.png] Ship the sidebar animation polish and verify tests", &old));
    let open = [json!({"id":9,"status":"open","quote":"fix the login button alignment"})];
    assert!(prompt_tracked_in_tasks("[Image 1: login.png] fix the login button alignment", &open) && prompt_tracked_in_tasks("> Follow up on \"UI\"\n\nfix the login button alignment", &open));
    assert_eq!((extract_substantive_inbox_prompt("From owner: fix bug").as_deref(), extract_substantive_inbox_prompt("From owner: [Image 1: a.png] align this").as_deref(), extract_substantive_inbox_prompt("From owner: ok"), extract_substantive_inbox_prompt("From owner: looks good")), (Some("fix bug"), Some("[Image 1: a.png] align this"), None, None));
    set_pending_prompt(&p, "si", "[Image 1: shot.png] fix padding"); set_pending_prompt(&p, "sq", "> Follow up on \"Alpha\"\n\nwhy did CI fail?");
    assert_eq!((pending_prompt(&p, "si").as_deref(), pending_prompt(&p, "sq").as_deref()), (Some("[Image 1: shot.png] fix padding"), Some("> Follow up on \"Alpha\" why did CI fail?")));
    mark_task_recorded_with(&p, "sp1", true, &["Fix 0-units bug".into()]); set_pending_prompt(&p, "sp1", "0 units spent? fix metering right now");
    mark_task_recorded_with(&p, "sp2", true, &["Fix auth redirect".into()]); set_pending_prompt(&p, "sp2", "Change the sidebar color");
    assert!(pending_prompt(&p, "sp1").is_none() && pending_prompt(&p, "sp2").is_some());
    for (pr, exp) in [("Always run cargo test", Some("always")), ("Never use mocks", Some("never")), ("From now on commit atomically", Some("from now on")), ("Make it a rule to keep diffs small", Some("make it a rule")), ("Add a project rule", Some("project rule")), ("By default scope locally", Some("by default")), ("Change default behavior", Some("default behavior")), ("Stop doing that", Some("stop doing")), ("Don't ever push", Some("don't ever")), ("Should never hide errors", Some("should never")), ("Should always test", Some("should always")), ("Make sure you always verify", Some("make sure ... always")), ("Every time add a test", Some("every time")), ("Never again skip tests", Some("never again")), ("Why does it always jump?", None), ("Is it always slow?", None), ("It never saves", None), ("Fix where it always crashes", None), ("Never mind, skip", None), ("Refactor utils.rs", None), ("[Notice] All your background tasks have been stopped due to server restart", None)] { assert_eq!(detect_durable_rule_cue(pr), exp, "{pr}"); }
    assert!(observe_prompt_rule_cue(&p, "rc1", "From now on always use atomic commits").is_some_and(|c| c.contains("Hive rule-capture trigger (from now on):") && c.contains("add_tasks.rules or add_rule")));
    assert!(stop_rule_cue_nudge(&p, "rc1").is_some_and(|m| m.contains("from now on") && m.contains("add_rule")) && stop_rule_cue_nudge(&p, "rc1").is_none());
    assert!(tool_saves_rule(&json!({"toolCall":{"args":{"Arguments":{"rule":"r","scope":"folder:/r","quote":"q"}}}}), "add_rule") && tool_saves_rule(&json!({"tool_input":{"title":"t","rules":[{"rule":"r","scope":"folder:/r","quote":"q"}]}}), "add_tasks") && !tool_saves_rule(&json!({"tool_input":{"title":"t","rules":[]}}), "add_tasks"));
    clear_pending_rule_cue(&p, "rc1"); assert!(stop_rule_cue_nudge(&p, "rc1").is_none());
    assert!(observe_prompt_rule_cue(&p, "rc2", "Never skip tests").is_some() && observe_prompt_rule_cue(&p, "rc2", "Refactor utils.rs").is_none() && stop_rule_cue_nudge(&p, "rc2").is_none());
    let _ = std::fs::remove_file(&p);
}

#[test]
fn external_hooks_surface_preedit_rationale_and_block_policy_reversals() {
    let dir = std::env::temp_dir().join(format!("hive-hs-rat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("cloud/prompts")).unwrap(); std::fs::create_dir_all(dir.join(".hive")).unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status().unwrap().success(), "git {a:?} failed");
    git(&["init", "-q"]); git(&["config", "user.email", "test@example.com"]); git(&["config", "user.name", "Test"]);
    std::fs::write(dir.join("cloud/prompts/worker.md"), "Lead delegates coding tracks.\nLead keeps short Q&A inline.\n").unwrap();
    std::fs::write(dir.join(".hive/decisions.jsonl"), r#"{"id":"D-001","date":"2026-12-27","files":["cloud/prompts/**"],"decision":"Split lead vs subagent","failure_mode_prevented":"blocking lead interruptions"}"#.to_string() + "\n").unwrap();
    git(&["add", "."]); git(&["commit", "-q", "-m", "Add lead delegation boundary"]);
    let (seen, target) = (dir.join("seen.json"), dir.join("cloud/prompts/worker.md").to_string_lossy().into_owned());
    let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/objects") { json!([{"title":"Prompt drift","invariant":"Keep lead block in worker.md","detection_pattern":"worker.md"}]) } else { json!([]) });
    let pre = super::super::hook::handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":&target,"Replacement":"ok"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
    let msg = pre["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
    assert!(msg.contains("Pre-edit rationale (cloud/prompts/worker.md):") && msg.contains("[D-001]") && msg.contains("Prompt drift"));
    assert!(super::super::hook::handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":&target,"Replacement":"ok"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none(), "rationale must fire once per (session, rel_path)");
    std::fs::write(dir.join("cloud/prompts/worker.md"), "Do everything solo.\n").unwrap();
    let stop = super::super::hook::handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &hive, Some(&seen)).unwrap();
    assert!(stop["decision"] == "continue" && stop["reason"].as_str().unwrap().contains("Oscillation warning on `cloud/prompts/worker.md`"));
    let _ = std::fs::remove_dir_all(&dir);
}
