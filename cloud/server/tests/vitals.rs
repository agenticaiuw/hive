//! Deterministic integration tests for System Vitals, backpressure, spin breaker, `/api/vitals`, and Mac compute offload gates.
use hive_server::{
    api, db::{self, Db}, hive::{Engine, Hive}, http::Req,
    vitals::{backpressure_for_snapshot, backpressure_for_snapshot_with_project, evaluate_alerts_and_pressure, evaluate_mac_compute_eligibility, is_compute_heavy_hint, mac_compute_failover_reason, parse_sleep_window_policy, record_spin_attempt, BackpressureDecision, MacNodeInfo, PressureLevel},
};
use serde_json::{json, Value};
use std::{collections::{HashMap, VecDeque}, path::PathBuf, sync::{atomic::{AtomicU64, Ordering}, Arc}};

static COUNTER: AtomicU64 = AtomicU64::new(1);
struct TempState(PathBuf);
impl TempState { fn new(tag: &str) -> Self { let d = std::env::temp_dir().join(format!("hive-vitals-{tag}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed))); std::fs::create_dir_all(&d).unwrap(); Self(d) } }
impl Drop for TempState { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn stub_hive(tag: &str) -> (Arc<Hive>, TempState) { let s = TempState::new(tag); (Hive::new(Db::open(":memory:"), s.0.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "vitals-test".into(), String::new()), s) }
fn get_req(path: &str, query: &[(&str, &str)], auth: Option<&str>) -> Req {
    let mut headers = HashMap::new();
    if let Some(tok) = auth { headers.insert("authorization".into(), format!("Bearer {tok}")); }
    Req { method: "GET".into(), path: path.into(), query: query.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(), headers, body: Vec::new(), peer: "127.0.0.1".into() }
}

#[test]
fn vitals_brief_and_alerts_formatting_across_healthy_warn_and_crit() {
    let (hive, _state) = stub_hive("brief");
    assert_eq!((&hive.refresh_vitals()["pressure"], hive.vitals_alerts().as_array().map(Vec::len)), (&json!("ok"), Some(0)));
    let ok_brief = hive.vitals_brief_line();
    assert!(ok_brief.starts_with("[System Vitals | pressure=ok |") && !ok_brief.contains("Alerts:") && ok_brief.chars().count() <= 400 && hive.vitals_alerts_only_brief().is_empty(), "ok_brief={ok_brief}");

    hive.db.run("insert into nodes(id, kind, name, seen, version, meta) values(?,?,?,?,?,?)", &[json!("node-warn"), json!("mac"), json!("Workstation"), json!(db::now()), json!("1.0"), json!(json!({"vitals": {"disk": {"free_gb": 22.5, "total_gb": 256.0}, "ram": {"avail_gb": 8.0, "total_gb": 16.0}}}).to_string())]);
    hive.record_slow_http(3200, "GET /api/state");
    assert_eq!(hive.refresh_vitals()["pressure"], "warn");
    let (warn_brief, warn_alerts) = (hive.vitals_brief_line(), hive.vitals_alerts_only_brief());
    assert!(warn_brief.contains("pressure=warn") && warn_brief.contains("Alerts:") && warn_brief.chars().count() <= 400 && warn_alerts.starts_with("[SYSTEM VITALS ALERT (pressure=warn):") && warn_alerts.contains("[WARN]") && warn_alerts.contains("->"), "{warn_brief} | {warn_alerts}");

    hive.db.run("update nodes set meta=? where id='node-warn'", &[json!(json!({"vitals": {"disk": {"free_gb": 8.5, "total_gb": 256.0}, "ram": {"used_pct": 95.0}}}).to_string())]);
    hive.record_slow_http(9100, "POST /api/sync");
    assert_eq!(hive.vitals_snapshot(false)["pressure"], "warn");
    let crit_snap = hive.vitals_snapshot(true);
    assert_eq!((&crit_snap["pressure"], &crit_snap["alerts"].as_array().unwrap()[0]["severity"]), (&json!("crit"), &json!("crit")));
    let (crit_brief, crit_alerts) = (hive.vitals_brief_line(), hive.vitals_alerts_only_brief());
    assert!(crit_brief.contains("pressure=crit") && crit_brief.contains("Alerts:") && crit_brief.chars().count() <= 400 && crit_alerts.starts_with("[SYSTEM VITALS ALERT (pressure=crit):") && crit_alerts.contains("[CRIT]"));
}

#[test]
fn backpressure_gates_heavy_dispatch_on_crit_scopes_and_allows_owner_interactive() {
    let (hive, _state) = stub_hive("bp");
    assert_eq!((hive.backpressure_decision(false), hive.backpressure_decision(true)), (BackpressureDecision::Allow, BackpressureDecision::Allow));
    let warn_snap = json!({"vm": {"disk": {"free_gb": 15.0, "used_pct": 82.0}, "ram": {"avail_mb": 1500.0, "used_pct": 88.0}, "cpu": {"load_per_cpu": 1.8}}, "db": {"wal_mb": 55.0, "slow_sql": {"max_ms_15m": 2200.0}}});
    let non_bp_crit = json!({"nodes": [{"id": "n1", "kind": "mac", "name": "Laptop", "seen_age_s": 5, "disk": {"free_gb": 8.0, "total_gb": 500.0}}], "http": {"slow_http": {"max_ms_15m": 9500.0}}, "egress": {"used_pct": 95.0}, "quotas": {"providers": {"codex": {"available": true, "remaining_pct": 2.0}}}});
    assert_eq!((evaluate_alerts_and_pressure(&warn_snap).1, backpressure_for_snapshot(&warn_snap, false), evaluate_alerts_and_pressure(&non_bp_crit).1, backpressure_for_snapshot(&non_bp_crit, false)), (PressureLevel::Warn, BackpressureDecision::Allow, PressureLevel::Crit, BackpressureDecision::Allow));
    for (label, crit_snap) in [("vm_disk", json!({"vm": {"disk": {"free_gb": 10.0, "used_pct": 91.0}}})), ("vm_ram", json!({"vm": {"ram": {"avail_mb": 768.0, "used_pct": 94.0}}})), ("vm_cpu", json!({"vm": {"cpu": {"load_per_cpu": 2.8}}})), ("db_wal", json!({"db": {"wal_mb": 120.0}})), ("db_latency_sustained", json!({"db": {"slow_sql": {"max_ms_15m": 5500.0, "count_2m": 2, "count_crit_2m": 2, "max_ms_2m": 5500.0}}}))] {
        assert_eq!((evaluate_alerts_and_pressure(&crit_snap).1, backpressure_for_snapshot(&crit_snap, true)), (PressureLevel::Crit, BackpressureDecision::Allow), "{label}");
        assert!(matches!(backpressure_for_snapshot(&crit_snap, false), BackpressureDecision::Defer { ref reason, retry_ms: 60_000 } if reason.starts_with("System backpressure (crit):")), "{label}");
    }
    let stale_db_spike = json!({"db": {"slow_sql": {"max_ms_15m": 12_000.0, "count_2m": 0, "count_crit_2m": 0, "max_ms_2m": 0.0}}});
    assert_eq!((evaluate_alerts_and_pressure(&stale_db_spike).1, backpressure_for_snapshot(&stale_db_spike, false)), (PressureLevel::Crit, BackpressureDecision::Allow));
    // Transient vm_cpu spikes allow quiet 0-active-subagent projects while still deferring busy/global scopes; hard stops defer all.
    let cpu_crit = json!({"vm": {"cpu": {"load_per_cpu": 3.8}}});
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(0)), BackpressureDecision::Allow);
    assert!(matches!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(1)), BackpressureDecision::Defer { .. }));
    assert!(matches!(backpressure_for_snapshot_with_project(&cpu_crit, false, None), BackpressureDecision::Defer { .. }));
    for hard in [json!({"vm": {"ram": {"avail_mb": 768.0, "used_pct": 94.0}}}), json!({"vm": {"disk": {"free_gb": 10.0, "used_pct": 91.0}}}), json!({"db": {"wal_mb": 120.0}})] {
        assert!(matches!(backpressure_for_snapshot_with_project(&hard, false, Some(0)), BackpressureDecision::Defer { .. }), "{hard}");
    }
    let policy = r#"{"better_sleep_enabled":true,"sleep_start_hour":23,"sleep_end_hour":7,"tz_offset_mins":0}"#;
    assert_eq!((&parse_sleep_window_policy(policy, 23 * 3600 + 60)["in_sleep_window"], &parse_sleep_window_policy(policy, 2 * 3600)["in_sleep_window"], &parse_sleep_window_policy(policy, 12 * 3600)["in_sleep_window"]), (&json!(true), &json!(true), &json!(false)));
}

#[test]
fn spin_circuit_breaker_trips_latches_and_resets_cleanly() {
    let mut hist = VecDeque::new();
    for i in 0..12 { assert!(!record_spin_attempt(&mut hist, 1_000 + i * 1_000, 600_000, 12)); }
    assert!(record_spin_attempt(&mut hist, 15_000, 600_000, 12) && !record_spin_attempt(&mut hist, 621_000, 600_000, 12));
    let (hive, _state) = stub_hive("spin");
    assert!(hive.check_spin_breaker(0).is_ok() && hive.check_spin_breaker(-5).is_ok());
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Spinner','working',1,1)", &[]);
    let tid = hive.add_task(0, &json!({"title": "Spinning task", "mode": "direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", &[json!(aid), json!(tid)]);
    for _ in 0..12 { assert!(hive.check_spin_breaker(tid).is_ok()); }
    let err = hive.check_spin_breaker(tid).unwrap_err();
    assert!(!err.contains('#') && err.contains("Paused automatically: too many rapid automated turns within 10 minutes.") && hive.check_spin_breaker(tid).is_err(), "err={err}");
    hive.reset_spin_breaker(tid); assert!(hive.check_spin_breaker(tid).is_ok());
    hive.trip_spin_breaker(aid, tid, "Runaway tool loop"); assert!(hive.check_spin_breaker(tid).is_err());
    let row = hive.db.get("select status, needs_is_error, needs_kind, resume_at, why, progress from tasks where id=?", &[json!(tid)]).unwrap();
    assert_eq!((row["status"].as_str(), row["needs_is_error"].as_i64(), row["needs_kind"].as_str(), row["resume_at"].as_i64(), row["why"].as_str()), (Some("needs"), Some(1), Some("error"), Some(0), Some("Runaway tool loop")));
    assert!(row["progress"].as_str().unwrap().contains("Paused by spin breaker") && hive.db.get("select status from agents where id=?", &[json!(aid)]).unwrap()["status"] == "idle" && hive.db.get("select 1 from log where task_id=? and text like '%Spin breaker tripped%'", &[json!(tid)]).is_some());
    // Manual switch-provider / retry resets the tripped spin breaker so the resumed turn does not immediately re-trip.
    hive.update_task_config(tid, &json!({"provider": "codex", "resume": true})).unwrap();
    assert!(hive.is_spin_breaker_tripped(tid).is_none() && hive.check_spin_breaker(tid).is_ok());
    hive.trip_spin_breaker(aid, tid, "Runaway tool loop");
    assert!(hive.is_spin_breaker_tripped(tid).is_some());
    hive.resume_task(tid).unwrap();
    assert!(hive.is_spin_breaker_tripped(tid).is_none() && hive.check_spin_breaker(tid).is_ok());

    // Project Lead gets the higher 24-turn/10m ceiling and automated dispatch does not double-count turns.
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Proj Lead','idle',1,1)", &[]);
    let lead_tid = hive.add_task(0, &json!({"title": "Proj Lead", "project": "demo-lead", "mode": "direct"}));
    hive.db.run("update tasks set agent_id=? where id=?", &[json!(lead_aid), json!(lead_tid)]);
    hive.db.run("update agents set task_id=? where id=?", &[json!(lead_tid), json!(lead_aid)]);
    hive.db.run("insert or replace into projects(slug,title,lead_agent_id,lead_task_id,updated) values('demo-lead','Demo Lead',?,?,1)", &[json!(lead_aid), json!(lead_tid)]);
    for i in 0..24 {
        let _ = hive.message_task(lead_tid, 0, &format!("Subagent {i} finished"), "handoff");
        assert!(hive.is_spin_breaker_tripped(lead_tid).is_none(), "24 automated handoffs must not trip Lead spin breaker (tripped at {i})");
    }
    let _ = hive.message_task(lead_tid, 0, "Subagent 25 finished", "handoff");
    let lead_err = hive.is_spin_breaker_tripped(lead_tid).expect("25th automated turn must trip Lead spin breaker");
    assert!(!lead_err.contains('#') && lead_err.contains("too many rapid automated turns"));
}

#[test]
fn http_api_vitals_snapshot_and_brief_endpoints() {
    let (hive, _state) = stub_hive("http");
    let tok = "test-vitals-token";
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(tok)), json!("test"), json!(db::now())]);
    assert_eq!(api::handle(&hive, get_req("/api/vitals", &[], None)).status, 401);
    let res = api::handle(&hive, get_req("/api/vitals", &[], Some(tok)));
    let snap: Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!((res.status, res.ctype.as_str()), (200, "application/json"));
    assert!(snap["pressure"] == "ok" && snap["brief"].as_str().is_some_and(|b| b.starts_with("[System Vitals |")) && snap["alerts"].is_array() && snap["vm"].is_object() && snap["db"].is_object() && snap["http"].is_object());
    let brief_res = api::handle(&hive, get_req("/api/vitals", &[("format", "brief")], Some(tok)));
    let brief_json: Value = serde_json::from_slice(&brief_res.body).unwrap();
    assert_eq!((brief_res.status, &brief_json["brief"], &brief_json["alerts"]), (200, &json!(hive.vitals_brief_line()), &json!([])));
    hive.db.run("insert into approvals(id, at, tool, summary, payload_hash, status) values('apr-1',?,'bash','Run build','h1','pending')", &[json!(db::now() - 25 * 60_000)]);
    let cached: Value = serde_json::from_slice(&api::handle(&hive, get_req("/api/vitals", &[], Some(tok))).body).unwrap();
    let refreshed: Value = serde_json::from_slice(&api::handle(&hive, get_req("/api/vitals", &[("refresh", "1")], Some(tok))).body).unwrap();
    let warn_brief: Value = serde_json::from_slice(&api::handle(&hive, get_req("/api/vitals", &[("format", "brief")], Some(tok))).body).unwrap();
    assert_eq!((&cached["pressure"], &refreshed["pressure"], &refreshed["approvals"]["pending"], &warn_brief["alerts"][0]["id"]), (&json!("ok"), &json!("warn"), &json!(1), &json!("pending_approvals")));
    assert!(warn_brief["brief"].as_str().unwrap().contains("pressure=warn"));
}

#[test]
fn mac_compute_eligibility_and_failover_hysteresis_gates() {
    let mac = |id: &str, name: &str| json!({"id": id, "kind": "mac", "name": name, "online": true, "seen_age_s": 5, "power": "awake", "clamshell_closed": false, "disk": {"free_gb": 85.0, "total_gb": 512.0}, "ram": {"avail_gb": 12.0, "total_gb": 32.0, "used_pct": 62.5}, "cpu": {"cores": 10, "load1": 3.5, "load_per_cpu": 0.35}, "heavy_jobs_total": 1, "power_source": "AC Power", "battery_pct": 100});
    assert!(evaluate_mac_compute_eligibility(&[]).unwrap_err().contains("No online Mac") && mac_compute_failover_reason(&[]).is_some());
    let ok = mac("mac-pro", "Owner MacBook Pro");
    assert_eq!((evaluate_mac_compute_eligibility(std::slice::from_ref(&ok)), mac_compute_failover_reason(std::slice::from_ref(&ok))), (Ok(MacNodeInfo { id: "mac-pro".into(), name: "Owner MacBook Pro".into() }), None));
    let (mut air, mut studio, mut ac_low) = (mac("mac-air", "Air"), mac("mac-studio", "Studio"), ok.clone());
    air["disk"]["free_gb"] = json!(40.0); air["cpu"]["load_per_cpu"] = json!(0.1);
    studio["disk"]["free_gb"] = json!(85.0); studio["cpu"]["load_per_cpu"] = json!(0.9); ac_low["battery_pct"] = json!(12);
    assert_eq!(evaluate_mac_compute_eligibility(&[json!({"id": "p1", "kind": "iphone", "online": true}), air, studio, ok.clone()]), Ok(MacNodeInfo { id: "mac-pro".into(), name: "Owner MacBook Pro".into() }));
    assert!(evaluate_mac_compute_eligibility(std::slice::from_ref(&ac_low)).is_ok() && mac_compute_failover_reason(std::slice::from_ref(&ac_low)).is_none());

    let with = |f: fn(&mut Value)| { let mut v = ok.clone(); f(&mut v); v };
    for (lbl, n, d_need, f_need) in [
        ("clamshell", with(|v| v["clamshell_closed"] = json!(true)), "clamshell", "clamshell"),
        ("batt_18", with(|v| { v["power_source"] = json!("Battery Power"); v["battery_pct"] = json!(18); }), "18%", "18%"),
        ("disk_13.1", with(|v| v["disk"]["free_gb"] = json!(13.1)), "13.1GB < 20GB", "13.1GB < 15GB"),
        ("offline", with(|v| v["online"] = json!(false)), "No online Mac", "No online Mac"),
        ("stale", with(|v| v["seen_age_s"] = json!(120)), "120s", "120s"),
        ("sleeping", with(|v| v["power"] = json!("sleeping")), "sleeping", "sleeping"),
    ] {
        let (e, f) = (evaluate_mac_compute_eligibility(std::slice::from_ref(&n)).unwrap_err(), mac_compute_failover_reason(std::slice::from_ref(&n)).unwrap());
        assert!(e.contains(d_need) && f.contains(f_need), "{lbl}: e={e} f={f}");
    }
    for (lbl, n, need) in [
        ("batt_25", with(|v| { v["power_source"] = json!("Battery Power"); v["battery_pct"] = json!(25); }), "25%"),
        ("disk_17.5", with(|v| v["disk"]["free_gb"] = json!(17.5)), "17.5GB < 20GB"),
        ("load_2.0", with(|v| v["cpu"]["load_per_cpu"] = json!(2.0)), "CPU load"),
        ("heavy_4", with(|v| v["heavy_jobs_total"] = json!(4)), "4 heavy jobs"),
        ("ram_low", with(|v| v["ram"]["avail_gb"] = json!(3.2)), "RAM low"),
        ("ram_pct", with(|v| v["ram"] = json!({"used_pct": 88.0})), "RAM high"),
    ] {
        let e = evaluate_mac_compute_eligibility(std::slice::from_ref(&n)).unwrap_err();
        assert!(e.contains(need) && mac_compute_failover_reason(std::slice::from_ref(&n)).is_none(), "{lbl}: e={e}");
    }
}

#[test]
fn compute_heavy_hint_and_hive_mac_compute_eligible_end_to_end() {
    for (t, p, v) in [("Build", "cargo test", ""), ("Rust", "", "scripts/cargo-locked.sh clippy"), ("Swift", "swiftc main.swift", ""), ("Swift 🚀", "swift build -c release", ""), ("iOS", "xcodebuild -scheme Hive", ""), ("Web", "npm run build", ""), ("Py", "", "pytest -q"), ("C", "", "cd native && make -j8 test"), ("Make", "Run make release", ""), ("DMG", "", "./package.sh mac")] { assert!(is_compute_heavy_hint(t, p, v), "heavy: ({t:?},{p:?},{v:?})"); }
    for (t, p, v) in [("README typo", "Make sure link works", "git diff --stat"), ("Health", "Verify /api/health", "curl -sf http://127.0.0.1:8790/api/health"), ("Notes", "Compile a list and make a summary", ""), ("Status", "Send a swift reply", "git status -s"), ("", "", "")] { assert!(!is_compute_heavy_hint(t, p, v), "light: ({t:?},{p:?},{v:?})"); }

    let (hive, _state) = stub_hive("mac-offload");
    assert!(hive.mac_compute_eligible().is_err() && hive.mac_failover_reason().is_some());
    let meta = |pw: &str, df: f64| json!({"power": pw, "vitals": {"disk_free_gb": df, "disk_total_gb": 512.0, "ram_avail_gb": 14.0, "ram_total_gb": 32.0, "cpu_cores": 12, "load1": 2.4, "battery_pct": 95, "power_source": "AC Power", "clamshell_closed": false, "heavy_jobs_total": 1}}).to_string();
    hive.db.run("insert into nodes(id, kind, name, seen, version, meta) values(?,?,?,?,?,?)", &[json!("mac-dev"), json!("mac"), json!("Dev MacBook"), json!(db::now()), json!("1.0"), json!(meta("awake", 120.5))]);
    let _ = hive.refresh_vitals();
    assert_eq!((hive.mac_compute_eligible(), hive.mac_failover_reason()), (Ok(MacNodeInfo { id: "mac-dev".into(), name: "Dev MacBook".into() }), None));
    hive.db.run("update nodes set meta=json_set(meta, '$.power', 'sleeping') where id='mac-dev'", &[]);
    assert!(hive.mac_compute_eligible().unwrap_err().contains("sleeping") && hive.mac_failover_reason().unwrap().contains("sleeping"));
    hive.db.run("update nodes set meta=json_set(meta, '$.power', 'awake') where id='mac-dev'", &[]);
    assert_eq!((hive.mac_compute_eligible(), hive.mac_failover_reason()), (Ok(MacNodeInfo { id: "mac-dev".into(), name: "Dev MacBook".into() }), None));
    hive.db.run("update nodes set meta=? where id='mac-dev'", &[json!(meta("awake", 13.1))]);
    let _ = hive.refresh_vitals();
    assert!(hive.mac_compute_eligible().unwrap_err().contains("13.1GB < 20GB") && hive.mac_failover_reason().unwrap().contains("13.1GB < 15GB"));
}

#[test]
fn antigravity_3p_zero_quota_never_sets_global_agy_zero_when_gemini_is_healthy() {
    let (hive, _state) = stub_hive("agy-3p-quota");
    let _ = hive_server::ops::put_object(&hive, &json!({
        "kind": "quota_snapshot",
        "scope": "",
        "status": "open",
        "title": "Quota snapshot",
        "data": {
            "providers": {
                "antigravity": {
                    "available": true,
                    "buckets": [
                        {"group": "Gemini", "id": "gemini-weekly", "label": "Gemini Weekly", "remaining_pct": 58, "reset_time": "3d"},
                        {"group": "Gemini", "id": "gemini-5h", "label": "Gemini 5h", "remaining_pct": 25, "reset_time": "2h"},
                        {"group": "Claude and GPT", "id": "3p-weekly", "label": "Claude and GPT Weekly", "remaining_pct": 0, "reset_time": "4d"}
                    ]
                }
            }
        }
    }));
    let snap = hive.refresh_vitals();
    let brief = snap["brief"].as_str().unwrap_or("");
    assert!(brief.contains("agy:25%") && brief.contains("agy-3p:0%") && !brief.contains("agy:0%"), "brief must keep native Gemini separate from 3p: {brief}");
    assert_eq!(snap["pressure"], json!("warn"), "0% 3p-weekly with healthy Gemini must be warn, not crit: {snap}");
    let alerts = snap["alerts"].as_array().unwrap();
    assert!(alerts.iter().any(|a| a["id"] == "quota_3p-weekly" && a["action"].as_str().unwrap_or("").contains("native Gemini")), "alerts={alerts:?}");
}

#[test]
fn stale_sleep_flag_heals_on_live_heartbeats_while_preserving_real_sleep_and_clamshell() {
    let (hive, _state) = stub_hive("sleep-heal");
    let (ts, tok) = (db::now(), "mac-heartbeat-token");
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(tok)), json!("mac:Laptop"), json!(ts)]);
    let post_hello = |body: Value| {
        let mut h = HashMap::new(); h.insert("authorization".into(), format!("Bearer {tok}"));
        api::handle(&hive, Req { method: "POST".into(), path: "/api/node/hello".into(), query: Default::default(), headers: h, body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1:1".into() })
    };
    let meta = |pw: &str, pw_at: i64, col_at: i64, clam: bool| json!({"power": pw, "power_at": pw_at, "vitals": {"collected_at": col_at, "disk_free_gb": 120.0, "disk_total_gb": 512.0, "ram_avail_gb": 12.0, "ram_total_gb": 24.0, "cpu_cores": 8, "load1": 2.0, "battery_pct": 100, "power_source": "AC Power", "clamshell_closed": clam, "heavy_jobs_total": 1}}).to_string();
    let cur_pw = || serde_json::from_str::<Value>(hive.db.get("select meta from nodes where id='mac-1'", &[]).unwrap()["meta"].as_str().unwrap()).unwrap()["power"].as_str().map(String::from);

    // 1. Fresh sleep inside grace window stays sleeping even if an in-flight heartbeat arrives.
    hive.db.run("insert into nodes(id, kind, name, seen, version, meta) values('mac-1','mac','Laptop',?,'1.0',?)", &[json!(ts - 2_000), json!(meta("sleeping", ts - 10_000, ts - 12_000, false))]);
    let _ = hive.refresh_vitals();
    assert!(hive.mac_failover_reason().unwrap_or_default().contains("sleeping"));
    assert_eq!(post_hello(json!({"id":"mac-1","kind":"mac","name":"Laptop","tools":[],"vitals":{"collected_at":ts - 5_000,"clamshell_closed":false}})).status, 200);
    assert_eq!(cur_pw().as_deref(), Some("sleeping"));

    // 2. Stale sleep with closed clamshell stays rejected.
    hive.db.run("update nodes set seen=?, meta=? where id='mac-1'", &[json!(ts - 2_000), json!(meta("sleeping", ts - 3_600_000, ts - 5_000, true))]);
    let _ = hive.refresh_vitals();
    assert!(hive.mac_compute_eligible().is_err() && hive.mac_failover_reason().is_some());
    assert_eq!(post_hello(json!({"id":"mac-1","kind":"mac","name":"Laptop","tools":[],"vitals":{"collected_at":ts,"clamshell_closed":true}})).status, 200);
    assert_eq!(cur_pw().as_deref(), Some("sleeping"));

    // 3. Stale sleep with lid open + live vitals is treated awake by vitals and healed by /api/node/hello.
    hive.db.run("update nodes set seen=?, meta=? where id='mac-1'", &[json!(ts - 2_000), json!(meta("sleeping", ts - 3_600_000, ts - 5_000, false))]);
    let _ = hive.refresh_vitals();
    assert_eq!((hive.mac_compute_eligible(), hive.mac_failover_reason()), (Ok(MacNodeInfo { id: "mac-1".into(), name: "Laptop".into() }), None));
    assert_eq!(post_hello(json!({"id":"mac-1","kind":"mac","name":"Laptop","tools":[],"vitals":{"collected_at":ts,"clamshell_closed":false}})).status, 200);
    assert_eq!(cur_pw().as_deref(), Some("awake"));

    // 4. GET /api/node/next also heals stale sleeping after 45s grace when lid is open.
    hive.db.run("update nodes set seen=?, meta=? where id='mac-1'", &[json!(ts - 2_000), json!(meta("sleeping", ts - 120_000, ts - 125_000, false))]);
    hive.db.run("insert into calls(at,node,agent_id,tool,args,status) values(?,'mac-1',0,'mac_shell','{}','queued')", &[json!(ts)]);
    assert_eq!(api::handle(&hive, get_req("/api/node/next", &[("id", "mac-1")], Some(tok))).status, 200);
    assert_eq!(cur_pw().as_deref(), Some("awake"));
}
