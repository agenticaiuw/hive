//! Real runtime E2E tests (real TCP HTTP/WebSocket + on-disk SQLite WAL + real fake-CLI subprocess)
//! plus formal `proptest` state-machine & parser/security boundary invariants.

use hive_server::{
    api,
    db::{self, memory, ops, Db},
    hive::{Engine, Hive},
    http,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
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
    let card = ops::create_approval(&hive, 0, 0, "type_password", "payment_card", "Card", "", "h1", "", "");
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

proptest! {
    #[test]
    fn prop_hive_state_machine_and_security_invariants(
        ops_seq in prop::collection::vec(op_strategy(), 1..25),
        raw_http in prop::collection::vec(any::<u8>(), 0..256),
        pan_seed in any::<[u8; 15]>(),
    ) {
        // 1. HTTP parser never panics on arbitrary fuzz bytes.
        let mut cursor = std::io::Cursor::new(&raw_http);
        let _ = http::parse(&mut cursor, 4096);

        // 2. Valid 16-digit Luhn payment card is ALWAYS rejected by looks_like_secret.
        let pan = make_luhn_16(pan_seed);
        prop_assert!(memory::looks_like_secret("note", &format!("card {pan}")), "failed to catch Luhn PAN {pan}");

        // 3. Randomized stateful Hive transition invariants.
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
        let mut tasks = Vec::<i64>::new();
        let mut approvals = Vec::<(String, String, bool)>::new();
        for op in ops_seq {
            match op {
                Op::AddTask(with_dep) => {
                    let dep = if with_dep { tasks.last().copied().unwrap_or(0) } else { 0 };
                    let tid = hive.add_task(0, &json!({"title":"T","quote":"q","nodes":["vm"],"depends_on":dep}));
                    tasks.push(tid);
                }
                Op::FinishTask(idx, done) => {
                    if let Some(&tid) = tasks.get(idx % tasks.len().max(1)) {
                        let body = if done { json!({"done":true,"outcome":"verified"}) } else { json!({"done":false,"why":"blocked","need":"owner"}) };
                        let _ = hive.end_task(tid, &body);
                    }
                }
                Op::DropTask(idx) => {
                    if let Some(&tid) = tasks.get(idx % tasks.len().max(1)) {
                        hive.drop_task(tid);
                    }
                }
                Op::CreateApproval(ask_first) => {
                    let act = if ask_first { "payment_card" } else { "delete_apple" };
                    let ph = format!("h{}", approvals.len());
                    let a = ops::create_approval(&hive, 0, 0, "tool", act, "sum", "", &ph, "", "");
                    approvals.push((a["id"].as_str().unwrap_or("").into(), ph, ask_first));
                }
                Op::ApproveAndConsume(idx) => {
                    if let Some((aid, ph, ask_first)) = approvals.get(idx % approvals.len().max(1)).cloned() {
                        if let Ok(dec) = ops::decide_approval(&hive, &aid, &json!({"decision":"approve","always_allow":true})) {
                            if ask_first {
                                prop_assert_ne!(dec["always_allow_saved"].as_bool(), Some(true));
                                prop_assert!(!ops::is_always_allowed(&hive, "tool", "payment_card"));
                            }
                            let first = ops::consume_approval(&hive, &aid, 0, &ph);
                            let second = ops::consume_approval(&hive, &aid, 0, &ph);
                            prop_assert!(!second, "single-use approval nonce {aid} consumed twice!");
                            let _ = first;
                        }
                    }
                }
                Op::LockAndRelease(aid, fid) => {
                    let fname = format!("file_{fid}.rs");
                    let _ = hive.lock_files(&[fname], aid);
                    hive.release_all(aid);
                    let remaining = hive.locks();
                    let still_held = remaining.as_array().into_iter().flatten().any(|l| l["agent"].as_i64() == Some(aid));
                    prop_assert!(!still_held, "release_all({aid}) leaked lock");
                }
            }
        }
    }
}
