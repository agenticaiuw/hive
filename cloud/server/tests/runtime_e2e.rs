//! Real runtime E2E tests (real TCP HTTP/WebSocket + on-disk SQLite WAL + real fake-CLI subprocess)
//! plus formal `proptest` state-machine & parser/security boundary invariants.

use hive_server::{
    api,
    db::{self, memory, ops::{self, Actor}, Db},
    hive::{Engine, Hive},
    http,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn tmp_dir(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("hive-e2e-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn parse_json(resp: ureq::Response) -> Value {
    serde_json::from_str(&resp.into_string().unwrap()).unwrap()
}

fn spawn_real_server(state: PathBuf, repo: Option<PathBuf>, engine: Engine) -> (Arc<Hive>, String, String) {
    let db = Db::open(&state.join("hive.db").to_string_lossy());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let hive = Hive::new(db, state, repo, engine, "e2e-test".into(), base.clone());
    let h = hive.clone();
    let handler: Arc<dyn Fn(http::Req) -> http::Res + Send + Sync> = Arc::new(move |req| api::handle(&h, req));
    std::thread::spawn(move || http::serve_listener(listener, handler));
    let tok = format!("e2e-tok-{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    hive.db.run(
        "insert into tokens(hash, node, at) values(?,?,?)",
        &[json!(api::hash(&tok)), json!("mac"), json!(db::now())],
    );
    (hive, base, format!("Bearer {tok}"))
}

#[test]
fn real_tcp_http_wal_db_approvals_eggbot_sync_and_websocket_upgrade() {
    let dir = tmp_dir("tcp");
    let (hive, base, auth) = spawn_real_server(dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] });

    // 1. Real TCP /health + authenticated /api/state + malformed HTTP rejection.
    let health = parse_json(ureq::get(&format!("{base}/health")).call().unwrap());
    assert_eq!(health["ok"], true);
    let state = parse_json(ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).call().unwrap());
    assert!(state["rules"].is_array() && state["tasks"].is_array());
    assert!(ureq::get(&format!("{base}/api/state")).call().is_err());

    let mut bad = TcpStream::connect(base.trim_start_matches("http://")).unwrap();
    bad.set_read_timeout(Some(Duration::from_secs(2))).ok();
    bad.write_all(b"GARBAGE\r\n\r\n").unwrap();
    let mut resp = String::new();
    let _ = bad.read_to_string(&mut resp);
    assert!(resp.contains("400 Bad Request"));

    // 2. Real TCP task + Always-allow vs ASK_FIRST + EggBot + Peer Sync round-trip.
    let egg = parse_json(ureq::get(&format!("{base}/api/audit/eggbot")).set("Authorization", &auth).call().unwrap());
    assert_eq!(egg["ok"], true);
    let card = ops::create_approval(&hive, (0, 0), ("type_password", "payment_card"), ("Card", "", "h1"), ("", ""));
    let dec_card = parse_json(
        ureq::post(&format!("{base}/api/approvals/{}/decide", card["id"].as_str().unwrap()))
            .set("Authorization", &auth)
            .set("Content-Type", "application/json")
            .send_string(&json!({"decision": "approve", "always_allow": true}).to_string())
            .unwrap(),
    );
    assert_eq!(dec_card["always_allow_saved"], false);

    let exported = parse_json(ureq::get(&format!("{base}/api/sync/peer?since=0")).set("Authorization", &auth).call().unwrap());
    assert_eq!(exported["ok"], true);
    let imp = parse_json(
        ureq::post(&format!("{base}/api/sync/peer"))
            .set("Authorization", &auth)
            .set("Content-Type", "application/json")
            .send_string(&exported.to_string())
            .unwrap(),
    );
    assert_eq!(imp["ok"], true);

    // 3. Real TCP /phone/device WebSocket upgrade handshake check (unauthorized rejects 401 cleanly).
    let mut ws = TcpStream::connect(base.trim_start_matches("http://")).unwrap();
    ws.set_read_timeout(Some(Duration::from_secs(2))).ok();
    ws.write_all(b"GET /phone/device HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").unwrap();
    let mut ws_buf = [0u8; 256];
    let n = ws.read(&mut ws_buf).unwrap_or(0);
    let ws_hdr = String::from_utf8_lossy(&ws_buf[..n]);
    assert!(ws_hdr.contains("401"), "unexpected WS handshake without phone token: {ws_hdr}");

    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
#[test]
fn real_subprocess_fail_closed_read_only_tier2_verifier_rejects_then_approves() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp_dir("verifier");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    std::fs::write(repo.join("db.rs"), "pub fn v1() {}\n").unwrap();
    git(&["add", "db.rs"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
    // Sensitive Tier-2 modification to db.rs
    std::fs::write(repo.join("db.rs"), "pub fn v2() {}\n").unwrap();

    // Real executable fake Claude CLI that enforces `--tools ""` (read-only) and rejects attempt 1, approves attempt 2.
    let counter = dir.join("count");
    let fake_cli = dir.join("fake-claude.sh");
    let script = format!(
        "#!/bin/sh\n\
         echo \"$*\" | grep -q -- '--tools ' || {{ echo 'MISSING_READ_ONLY_TOOLS_FLAG' >&2; exit 2; }}\n\
         if echo \"$*\" | grep -q -- '--dangerously-skip-permissions'; then echo 'UNSAFE_SKIP_PERMS' >&2; exit 3; fi\n\
         n=0; [ -f \"{0}\" ] && n=$(cat \"{0}\"); n=$((n+1)); echo \"$n\" > \"{0}\"\n\
         if [ \"$n\" = \"1\" ]; then\n\
           echo '{{\"structured_output\":{{\"approve\":false,\"issues\":\"Missing edge check\"}}}}'\n\
         else\n\
           echo '{{\"structured_output\":{{\"approve\":true,\"issues\":\"\"}}}}'\n\
         fi\n",
        counter.display()
    );
    std::fs::write(&fake_cli, script).unwrap();
    std::fs::set_permissions(&fake_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

    std::env::set_var("HIVE_TEST_SELF_VERIFIER", "1");
    let (hive, _, _) = spawn_real_server(
        dir.join("state"),
        Some(repo.clone()),
        Engine::Claude { cmd: fake_cli.to_string_lossy().into_owned(), env: vec![] },
    );
    let tid = hive.add_task(0, &json!({"title":"Update db.rs","quote":"update db","nodes":["hive"],"mode":"external","agent":"claude:e2e"}));

    // Attempt 1: MUST fail-closed on real subprocess verifier rejection (verifier_done must stay false!).
    let e1 = hive.end_task(tid, &json!({"done": true, "outcome": "Updated db.rs"})).unwrap_err();
    assert!(e1.contains("Missing edge check"), "expected real verifier rejection, got: {e1}");

    // Attempt 2: real subprocess runs AGAIN (not skipped!) and approves cleanly.
    hive.end_task(tid, &json!({"done": true, "outcome": "Updated db.rs with edge check"})).unwrap();
    assert_eq!(std::fs::read_to_string(&counter).unwrap().trim(), "2");
    std::env::remove_var("HIVE_TEST_SELF_VERIFIER");
    std::fs::remove_dir_all(&dir).ok();
}

#[derive(Debug, Clone)]
enum Op {
    AddTask(bool),
    FinishTask(usize, bool),
    DropTask(usize),
    CreateApproval(bool),
    ApproveAndConsume(usize),
    LockAndRelease(i64, u8),
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        any::<bool>().prop_map(Op::AddTask),
        (0usize..6, any::<bool>()).prop_map(|(i, ok)| Op::FinishTask(i, ok)),
        (0usize..6).prop_map(Op::DropTask),
        any::<bool>().prop_map(Op::CreateApproval),
        (0usize..6).prop_map(Op::ApproveAndConsume),
        (1i64..4, 0u8..4).prop_map(|(a, f)| Op::LockAndRelease(a, f)),
    ]
}

fn make_luhn_16(prefix15: [u8; 15]) -> String {
    let mut digits = [0u8; 16];
    digits[0] = 4; // Visa-style 16-digit PAN
    for i in 1..15 { digits[i] = prefix15[i] % 10; }
    let mut sum = 0u32;
    for i in 0..15 {
        let mut d = digits[14 - i] as u32;
        if i % 2 == 0 { d *= 2; if d > 9 { d -= 9; } }
        sum += d;
    }
    digits[15] = ((10 - (sum % 10)) % 10) as u8;
    digits.iter().map(|d| (b'0' + *d) as char).collect()
}

fn parse_json_bytes(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn prop_hive_state_machine_and_security_invariants(
        ops_seq in prop::collection::vec(op_strategy(), 1..20),
        raw_http in prop::collection::vec(any::<u8>(), 0..256),
        pan_seed in any::<[u8; 15]>(),
        tok_suffix in "[a-zA-Z0-9]{12,18}",
        bad_port in 65536u32..99999,
        bad_site_tail in "[a-zA-Z0-9`$\"\\\\<>{};\\n]{1,24}",
        ts_a in 100i64..5000,
        ts_b in 100i64..5000,
    ) {
        // 1. HTTP parser + Range overflow + Host/CSP injection fuzzing + focus_page_code escaping.
        let mut cursor = std::io::Cursor::new(&raw_http);
        let _ = http::parse(&mut cursor, 4096);
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
        hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash("t1")), json!("mac"), json!(db::now())]);
        for bad_host in [
            format!("127.0.0.1:{bad_port}"),
            "127.0.0.1:8790; script-src *".into(),
            "127.0.0.1:8790 evil.com".into(),
            "[::1]evil".into(),
            "127.0.0.1:".into(),
        ] {
            let mut headers = std::collections::HashMap::new();
            headers.insert("host".into(), bad_host);
            headers.insert("authorization".into(), "Bearer t1".into());
            let res = api::handle(&hive, http::Req { method: "GET".into(), path: "/api/me".into(), query: Default::default(), headers, body: vec![], peer: "127.0.0.1".into() });
            prop_assert_eq!(res.status, 403);
        }
        for bad_orig in ["http://localhost.evil.com", "http://127.0.0.1.evil.com"] {
            let mut headers = std::collections::HashMap::new();
            headers.insert("origin".into(), bad_orig.into());
            headers.insert("authorization".into(), "Bearer t1".into());
            let res = api::handle(&hive, http::Req { method: "GET".into(), path: "/api/me".into(), query: Default::default(), headers, body: vec![], peer: "127.0.0.1".into() });
            prop_assert_eq!(res.status, 403);
        }

        // Range u64::MAX must never panic.
        let fp = hive.save_file("v.bin", b"0123456789", "test");
        let fid = fp.file_name().unwrap().to_string_lossy().split('-').next().unwrap().to_string();
        let mut rh = std::collections::HashMap::new();
        rh.insert("authorization".into(), "Bearer t1".into());
        rh.insert("range".into(), format!("bytes=0-{}", u64::MAX));
        let rr = api::handle(&hive, http::Req { method: "GET".into(), path: format!("/api/files/{fid}"), query: Default::default(), headers: rh, body: vec![], peer: "127.0.0.1".into() });
        prop_assert!(rr.status == 200 || rr.status == 206);
        std::fs::remove_file(fp).ok();

        // focus_page_code safely JSON-escapes adversarial site strings (including quotes, backslashes, `</script>`, backticks).
        let bad_site = format!("evil.com`${{alert(1)}}</script>\\\"\n{bad_site_tail}x");
        let nd = ops::put_object(&hive, &json!({"kind":"nudge","title":"Focus","data":{"action":"focus_rule","site":bad_site,"pause_seconds":5}})).unwrap();
        let mut ah = std::collections::HashMap::new();
        ah.insert("authorization".into(), "Bearer t1".into());
        let act_res = api::handle(&hive, http::Req { method: "POST".into(), path: "/api/life/act".into(), query: Default::default(), headers: ah, body: json!({"id":nd["id"],"mode":"do"}).to_string().into_bytes(), peer: "127.0.0.1".into() });
        prop_assert_eq!(act_res.status, 200);
        let rid = parse_json_bytes(&act_res.body)["rule_id"].as_i64().unwrap();
        let code_raw = hive.db.get("select code from rules where id=?", &[json!(rid)]).unwrap()["code"].as_str().unwrap().to_string();
        let js = serde_json::from_str::<Value>(&code_raw).unwrap()["js"].as_str().unwrap().to_string();
        let site_lit = js.split("const site=").nth(1).unwrap().split("; const d=").next().unwrap();
        prop_assert!(!site_lit.contains("</"));
        prop_assert_eq!(serde_json::from_str::<String>(site_lit).unwrap(), bad_site.trim());

        // 2. Secret/Luhn/Privacy scrubbing across delimiters, dotted PANs, year+PAN, URL creds, and paths.
        let pan = make_luhn_16(pan_seed);
        let dotted = format!("{}.{}.{}.{}", &pan[0..4], &pan[4..8], &pan[8..12], &pan[12..16]);
        for sample in [
            format!("key=sk-{tok_suffix}"),
            format!("token=\"ghp_{tok_suffix}\""),
            format!("auth:xoxb-{tok_suffix}"),
            dotted.clone(),
            format!("2026 {pan}"),
            format!("2026 {}-{}-{}-{}", &pan[0..4], &pan[4..8], &pan[8..12], &pan[12..16]),
            "http://u:p@e.com/path".into(),
        ] {
            prop_assert!(memory::looks_like_secret("note", &sample), "missed secret: {sample}");
            let scrubbed = ops::scrub_privacy(&sample);
            prop_assert!(!scrubbed.contains(&tok_suffix) && !scrubbed.contains(&dotted) && !scrubbed.contains("u:p@"), "leaked in {scrubbed}");
        }
        prop_assert!(!memory::looks_like_secret("note", "2026 608-555-0199"));
        let path_scrub = ops::scrub_privacy(r#"err at "/Users/user/secret/a.rs" and C:\Users\owner\docs\b.txt"#);
        prop_assert!(!path_scrub.contains("/Users/user") && !path_scrub.contains("\\Users\\owner") && path_scrub.contains("~/secret") && path_scrub.contains("~\\docs"));

        // 3. Peer sync convergence & LWW timestamp idempotency across all tiers + objects.
        let h2 = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
        let mut h1_mem = json!([
            {"tier":"profile","key":"city","title":"","value":"Madison","meta":"{}","updated":ts_a},
            {"tier":"contact","key":"Sam","title":"lead","value":"notes","meta":"{\"email\":\"sam@example.com\"}","updated":ts_a},
            {"tier":"playbook","key":"example.com","title":"Login","value":"click #go","meta":"{\"selectors\":\"#go\"}","uses":1,"fails":0,"verified_at":ts_a,"updated":ts_a}
        ]);
        let obj_a = json!([{"kind":"note","scope":"project:p","status":"open","title":"Note1","when_json":"","check_cmd":"","data_json":"{\"text\":\"v1\"}","updated":ts_a}]);
        let imp1 = ops::sync_peer_import(&h2, &json!({"rules":[],"memory":h1_mem,"objects":obj_a}));
        prop_assert_eq!((&imp1["added_memory"], &imp1["added_objects"]), (&json!(3), &json!(1)));
        let exp_back = ops::sync_peer_export(&h2, 0);
        let reimp = ops::sync_peer_import(&h2, &exp_back);
        prop_assert_eq!((&reimp["added_memory"], &reimp["added_objects"]), (&json!(0), &json!(0)));
        h1_mem[0]["value"] = json!("Chicago");
        h1_mem[0]["updated"] = json!(ts_b);
        let obj_b = json!([{"kind":"note","scope":"project:p","status":"open","title":"Note1","when_json":"","check_cmd":"","data_json":"{\"text\":\"v2\"}","updated":ts_b}]);
        let imp2 = ops::sync_peer_import(&h2, &json!({"rules":[],"memory":[h1_mem[0].clone()],"objects":obj_b}));
        let expected_city = if ts_b > ts_a { "Chicago" } else { "Madison" };
        let expected_note = if ts_b > ts_a { "v2" } else { "v1" };
        prop_assert_eq!(imp2["added_memory"].as_u64(), Some(u64::from(ts_b > ts_a)));
        prop_assert_eq!(imp2["added_objects"].as_u64(), Some(u64::from(ts_b > ts_a)));
        let city_row = h2.db.get("select value from memory where tier='profile' and key='city'", &[]).unwrap();
        let note_row = h2.db.get("select data_json from objects where kind='note' and title='Note1'", &[]).unwrap();
        prop_assert_eq!(city_row["value"].as_str(), Some(expected_city));
        prop_assert!(note_row["data_json"].as_str().unwrap().contains(expected_note));

        // 4. Randomized stateful Hive transition invariants (approvals, locks, DAG).
        let mut tasks = Vec::<i64>::new();
        let mut approvals = Vec::<(String, String, bool)>::new();
        for op in ops_seq {
            match op {
                Op::AddTask(with_dep) => {
                    let dep = if with_dep { tasks.last().copied().unwrap_or(0) } else { 0 };
                    let tid = hive.add_task(0, &json!({"title":"T","quote":"q","nodes":["vm"],"depends_on":dep}));
                    tasks.push(tid);
                    if dep > 0 { prop_assert!(hive.update_task_depends_on(dep, &json!(tid)).is_err()); }
                }
                Op::FinishTask(idx, done) => {
                    if let Some(&tid) = tasks.get(idx % tasks.len().max(1)) {
                        let body = if done { json!({"done":true,"outcome":"verified"}) } else { json!({"done":false,"why":"blocked","need":"owner"}) };
                        let _ = hive.end_task(tid, &body);
                    }
                }
                Op::DropTask(idx) => {
                    if let Some(&tid) = tasks.get(idx % tasks.len().max(1)) { hive.drop_task(tid); }
                }
                Op::CreateApproval(ask_first) => {
                    let act = if ask_first { "one_way_door" } else { "delete_apple" };
                    let ph = format!("h{}", approvals.len());
                    let a = ops::create_approval(&hive, (0, 0), ("tool", act), ("sum", "", &ph), ("", ""));
                    approvals.push((a["id"].as_str().unwrap_or("").into(), ph, ask_first));
                }
                Op::ApproveAndConsume(idx) => {
                    if let Some((aid, ph, ask_first)) = approvals.get(idx % approvals.len().max(1)).cloned() {
                        if let Ok(dec) = ops::decide_approval(&hive, &aid, &json!({"decision":"approve","always_allow":true})) {
                            if ask_first {
                                prop_assert_ne!(dec["always_allow_saved"].as_bool(), Some(true));
                                prop_assert!(!ops::is_always_allowed(&hive, "tool", "one_way_door"));
                            }
                            let _ = ops::consume_approval(&hive, &aid, 0, &ph);
                            prop_assert!(!ops::consume_approval(&hive, &aid, 0, &ph), "replayed approval {aid}");
                        }
                    }
                }
                Op::LockAndRelease(aid, fid) => {
                    let _ = hive.lock_files(&[format!("./dir/../file_{fid}.rs")], aid);
                    hive.release_all(aid);
                    let still_held = hive.locks().as_array().into_iter().flatten().any(|l| l["agent"].as_i64() == Some(aid));
                    prop_assert!(!still_held, "release_all({aid}) leaked lock");
                }
            }
        }
    }
}

#[test]
fn security_concurrency_dag_locks_tokens_notes_and_latency_benchmarks() {
    let dir = tmp_dir("bench");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    std::fs::write(repo.join("src/main.rs"), "// @hive-rule:R1 keep\nfn main() {}\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    let (hive, base, auth) = spawn_real_server(dir.join("state"), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] });
    let tok = auth.trim_start_matches("Bearer ");
    let rid = ops::add_rule(&hive, "Keep fast", "fast", "").unwrap();
    ops::set_rule_meta(&hive, rid, "", &json!({"path_glob":"src/*.rs"}));
    ops::upsert_project_full(&hive, Actor::owner(), "bench", "Bench", "", None, (Some(&repo.to_string_lossy()), None)).unwrap();

    // 1. Approval forgery resistance & one_way_door non-bypassability.
    assert!(ops::put_object(&hive, &json!({"kind":"approval_allow","scope":"mac_shell","title":"destructive_shell"})).is_err());
    let benign = ops::put_object(&hive, &json!({"kind":"note","title":"Ok"})).unwrap();
    assert!(ops::update_object(&hive, benign["id"].as_i64().unwrap(), &json!({"kind":"approval_allow"})).is_err());
    let owd = hive.call_device_tool("mac_shell", &json!({"command":"echo hi","one_way_door":true}), "lock-s").unwrap_err();
    let aid = owd.split("approval=").nth(1).unwrap().split(']').next().unwrap();
    let dec = ops::decide_approval(&hive, aid, &json!({"action":"approve","always_allow":true})).unwrap();
    assert_eq!((dec["can_always_allow"].clone(), dec["always_allow_saved"].clone()), (json!(false), json!(false)));
    let owd2 = hive.call_device_tool("mac_shell", &json!({"command":"echo hi","one_way_door":true}), "lock-s").unwrap_err();
    assert!(owd2.contains("one-way door") && !ops::is_always_allowed(&hive, "mac_shell", "one_way_door"));

    // 2. DAG cycles, no stranded (open, Some(agent_id)), message_task clearing depends_on_json.
    let t1 = hive.add_task(0, &json!({"title":"T1"}));
    let t2 = hive.add_task(0, &json!({"title":"T2","depends_on":t1}));
    let t3 = hive.add_task(0, &json!({"title":"T3","depends_on":t2}));
    assert!(hive.update_task_depends_on(t1, &json!(t3)).is_err(), "transitive cycle must fail");
    assert!(hive.update_task_depends_on(t1, &json!(t1)).is_err(), "self cycle must fail");
    let next_id = hive.db.get("select coalesce(max(id),0)+1 as n from tasks", &[]).unwrap()["n"].as_i64().unwrap();
    assert!(hive.try_add_task(0, &json!({"title":"Self","depends_on":next_id})).is_err());

    hive.db.run("insert into agents(id,task_id,kind,status) values(50,?, 'codex','working')", &[json!(t1)]);
    let wq = hive.add_task(0, &json!({"title":"Wait queued","depends_on":t1}));
    hive.db.run("update tasks set agent_id=50, status='queued' where id=?", &[json!(wq)]);
    hive.db.run("update tasks set status='done', agent_id=50 where id=?", &[json!(t1)]);
    hive.end_task(t1, &json!({"done":true,"outcome":"T1 done"})).unwrap();
    assert_eq!(hive.db.get("select status from tasks where id=?", &[json!(wq)]).unwrap()["status"], "queued");

    let dp = hive.add_task(0, &json!({"title":"Dropped prereq"}));
    hive.drop_task(dp);
    let td = hive.add_task(0, &json!({"title":"Blocked by dropped","depends_on":[dp, t2]}));
    hive.db.run("update tasks set status='needs', why='dropped', need='act' where id=?", &[json!(td)]);
    hive.message_task(td, 0, "proceed anyway", "owner").unwrap();
    let td_row = hive.db.get("select status, depends_on, depends_on_json from tasks where id=?", &[json!(td)]).unwrap();
    assert_eq!((td_row["status"].as_str(), td_row["depends_on"].as_i64(), td_row["depends_on_json"].as_str()), (Some("open"), Some(0), Some("")));

    // 3. File lock normalization + hand_back preserves file locks + total_agent_tokens + collapse_notes kind scoping.
    hive.db.run("insert into nodes(id,kind,name,tools,seen) values('mac-1','mac','Mac','[{\"name\":\"mac_hand_back\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}}}]',?)", &[json!(db::now())]);
    let ext_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','claude:lock-s','idle',0,0)", &[]);
    hive.lock_files(&["./cloud/server/../server/api.rs".into()], ext_aid).unwrap();
    assert!(hive.lock_files(&["cloud/server/api.rs".into()], 999).is_err());
    hive.take_lock("mac-1 input", ext_aid).unwrap();
    let _ = hive.call_device_tool("mac_input", &json!({"action":"hand_back"}), "lock-s");
    let locks_after = hive.locks();
    let held = locks_after.as_array().unwrap();
    assert!(held.iter().any(|l| l["lock"] == "file cloud/server/api.rs" && l["agent"] == ext_aid), "hand_back must preserve file locks");
    assert!(!held.iter().any(|l| l["lock"] == "mac-1 input"), "hand_back must release device lock");

    hive.db.save_usage("thr-a", 50, &json!({"totalTokens": 1200, "inputTokens": 900, "outputTokens": 300}));
    hive.db.save_usage("thr-b", 50, &json!({"totalTokens": 800, "inputTokens": 600, "outputTokens": 200}));
    assert!(ops::eggbot_report(&hive)["total_agent_tokens"].as_i64().unwrap() >= 2000);

    let n1 = ops::put_object(&hive, &json!({"kind":"note","title":"N1","data":{"text":"a"}})).unwrap()["id"].as_i64().unwrap();
    let ss = ops::put_object(&hive, &json!({"kind":"session_state","title":"Keep","data":{}})).unwrap()["id"].as_i64().unwrap();
    let cn = ops::put_object(&hive, &json!({"kind":"nudge","title":"Collapse","data":{"action":"collapse_notes","merged_text":"ab","note_ids":[n1, ss]}})).unwrap()["id"].as_i64().unwrap();
    let act_cn = ureq::post(&format!("{base}/api/life/act")).set("Authorization", &auth).set("Content-Type", "application/json")
        .send_string(&json!({"id":cn,"mode":"do"}).to_string()).unwrap();
    assert_eq!(act_cn.status(), 200);
    assert_eq!(hive.db.get("select status from objects where id=?", &[json!(n1)]).unwrap()["status"], "done");
    assert_eq!(hive.db.get("select status from objects where id=?", &[json!(ss)]).unwrap()["status"], "open");

    // 4. Latency benchmarks + include_refs=1 caching proof.
    let r_state = ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).call().unwrap();
    let etag = r_state.header("ETag").unwrap().to_string();
    let r_304 = ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).set("If-None-Match", &etag).call().unwrap();
    assert_eq!(r_304.status(), 304);
    let mk_req = |inm: Option<&str>, extra: Option<(&str, &str)>| {
        let mut h = std::collections::HashMap::new();
        h.insert("authorization".into(), format!("Bearer {tok}"));
        if let Some(e) = inm { h.insert("if-none-match".into(), e.into()); }
        let mut q = std::collections::HashMap::new();
        if let Some((k, v)) = extra { q.insert(k.into(), v.into()); }
        let p = if extra.is_some() { "/api/rules" } else { "/api/state" };
        if p == "/api/rules" { q.insert("folder".into(), repo.to_string_lossy().into_owned()); }
        http::Req { method: "GET".into(), path: p.into(), query: q, headers: h, body: vec![], peer: "127.0.0.1".into() }
    };
    let t0 = std::time::Instant::now();
    for _ in 0..50 {
        assert_eq!(api::handle(&hive, mk_req(Some(&etag), None)).status, 304);
    }
    let avg_304 = t0.elapsed() / 50;
    assert!(avg_304 < Duration::from_millis(1), "304 poll took {avg_304:?}/req");

    let t1_start = std::time::Instant::now();
    for _ in 0..50 {
        let res = api::handle(&hive, mk_req(None, Some(("", ""))));
        assert_eq!(res.status, 200);
        assert!(parse_json_bytes(&res.body)[0]["code_refs"].as_array().unwrap().is_empty());
    }
    let avg_rules = t1_start.elapsed() / 50;
    assert!(avg_rules < Duration::from_millis(1), "/api/rules without include_refs took {avg_rules:?}/req");

    let with_refs = parse_json_bytes(&api::handle(&hive, mk_req(None, Some(("include_refs", "1")))).body);
    assert!(!with_refs[0]["code_refs"].as_array().unwrap().is_empty());
    let t2_start = std::time::Instant::now();
    for _ in 0..50 {
        assert!(!parse_json_bytes(&api::handle(&hive, mk_req(None, Some(("include_refs", "1")))).body)[0]["code_refs"].as_array().unwrap().is_empty());
    }
    let avg_refs_cached = t2_start.elapsed() / 50;
    assert!(avg_refs_cached < Duration::from_millis(1), "cached include_refs=1 took {avg_refs_cached:?}/req");
    eprintln!("BENCH: avg_state_304={avg_304:?} avg_rules_no_refs={avg_rules:?} avg_refs_cached={avg_refs_cached:?}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn repo_hygiene_dark_css_loc_cap_no_dead_code_allow_and_no_tailnet() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for ent in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = ent.path();
            let name = ent.file_name().to_string_lossy().to_string();
            if matches!(name.as_str(), "target" | "node_modules" | ".git") { continue; }
            if p.is_dir() { walk(&p, out); } else { out.push(p); }
        }
    }
    let mut files = Vec::new();
    for sub in ["cloud", "automation", "product-design"] {
        let d = root.join(sub);
        if d.is_dir() { walk(&d, &mut files); }
    }
    let dc = ["dead", "code"].join("_");
    let dead_attr = format!("#[{}{dc})]", "allow(");
    let tailnet_tok = concat!("hive-", "tailnet");
    for p in files {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        let Ok(txt) = std::fs::read_to_string(&p) else { continue };
        if ext == "html" {
            let low = txt.to_ascii_lowercase();
            assert!(!low.contains("prefers-color-scheme: light") && !low.contains("color-scheme:light") && !low.contains("color-scheme: light") && !low.contains("data-theme=\"light\"") && !low.contains("light-mode"), "light CSS in {}", p.display());
        }
        if ext == "rs" {
            assert!(txt.lines().count() <= 1850, "{} exceeded 1850 LOC", p.display());
            if p.starts_with(root.join("cloud/server")) {
                assert!(!txt.contains(&dead_attr), "dead_code attr in {}", p.display());
            }
        }
        if matches!(ext, "rs" | "js" | "mjs" | "cjs" | "ts" | "swift" | "cs" | "html") {
            assert!(!txt.contains(tailnet_tok), "stale {tailnet_tok} ref in {}", p.display());
        }
    }
}
