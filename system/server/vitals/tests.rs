use super::*;
use crate::{args, db::{now, Db}, hive::Hive};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

#[test]
fn db_latency_backpressure_ignores_stale_15m_spike_defers_sustained_recent_and_recovers() {
    let t0: i64 = 1_800_000_000_000;
    let stale_spike = json!({
        "collected_at": t0,
        "db": {
            "slow_sql": {
                "count_15m": 1,
                "max_ms_15m": 12_400,
                "count_2m": 0,
                "count_crit_2m": 0,
                "max_ms_2m": 0,
                "recent": [{"at": t0 - 600_000, "ms": 12_400, "sql": "write: update tasks ..."}]
            }
        }
    });
    let (alerts, pressure) = evaluate_alerts_and_pressure(&stale_spike);
    assert_eq!(pressure, PressureLevel::Crit, "15m max alert visibility must remain crit");
    assert!(alerts.iter().any(|a| a["id"] == "db_slow_sql" && a["severity"] == "crit"));
    assert_eq!(recent_db_contention_summary(&stale_spike), None);
    assert_eq!(backpressure_for_snapshot(&stale_spike, false), BackpressureDecision::Allow);
    assert_eq!(backpressure_for_snapshot_with_project(&stale_spike, false, Some(2)), BackpressureDecision::Allow);

    let single_recent = json!({
        "collected_at": t0,
        "db": {
            "slow_sql": {
                "count_15m": 1,
                "max_ms_15m": 11_000,
                "recent": [{"at": t0 - 15_000, "ms": 11_000, "sql": "write: pragma wal_checkpoint"}]
            }
        }
    });
    assert_eq!(backpressure_for_snapshot(&single_recent, false), BackpressureDecision::Allow);

    let sustained_crit = json!({
        "collected_at": t0,
        "db": {
            "slow_sql": {
                "count_15m": 2,
                "max_ms_15m": 6_400,
                "recent": [
                    {"at": t0 - 10_000, "ms": 6_400, "sql": "write: insert into log"},
                    {"at": t0 - 45_000, "ms": 5_300, "sql": "write: update tasks"}
                ]
            }
        }
    });
    assert!(matches!(
        backpressure_for_snapshot(&sustained_crit, false),
        BackpressureDecision::Defer { ref reason, retry_ms: 60_000 } if reason.contains("DB slow SQL sustained contention")
    ));
    assert!(matches!(
        backpressure_for_snapshot_with_project(&sustained_crit, false, Some(1)),
        BackpressureDecision::Defer { .. }
    ));
    assert_eq!(backpressure_for_snapshot_with_project(&sustained_crit, false, Some(0)), BackpressureDecision::Allow);
    assert_eq!(backpressure_for_snapshot(&sustained_crit, true), BackpressureDecision::Allow);

    let sustained_burst = json!({
        "collected_at": t0,
        "db": {
            "slow_sql": {
                "count_15m": 3,
                "max_ms_15m": 3_400,
                "recent": [
                    {"at": t0 - 5_000, "ms": 3_400, "sql": "select ..."},
                    {"at": t0 - 25_000, "ms": 2_100, "sql": "select ..."},
                    {"at": t0 - 50_000, "ms": 1_900, "sql": "select ..."}
                ]
            }
        }
    });
    assert!(matches!(backpressure_for_snapshot(&sustained_burst, false), BackpressureDecision::Defer { .. }));

    for hard in [
        json!({"vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}}),
        json!({"vm": {"disk": {"free_gb": 8.0, "used_pct": 92.0}}}),
        json!({"db": {"wal_mb": 120.0}}),
    ] {
        assert!(matches!(backpressure_for_snapshot_with_project(&hard, false, Some(0)), BackpressureDecision::Defer { .. }), "hard stop must defer 0-active project: {hard}");
    }
    let cpu_crit = json!({"vm": {"cpu": {"load_per_cpu": 3.6}}});
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(0)), BackpressureDecision::Allow);
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, Some(1)), BackpressureDecision::Allow);
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, None), BackpressureDecision::Allow);

    let recovered = json!({
        "collected_at": t0 + 130_000,
        "db": {
            "slow_sql": {
                "count_15m": 2,
                "max_ms_15m": 6_400,
                "recent": [
                    {"at": t0 - 10_000, "ms": 6_400, "sql": "write: insert into log"},
                    {"at": t0 - 45_000, "ms": 5_300, "sql": "write: update tasks"}
                ]
            }
        }
    });
    assert_eq!(evaluate_alerts_and_pressure(&recovered).1, PressureLevel::Crit);
    assert_eq!(backpressure_for_snapshot(&recovered, false), BackpressureDecision::Allow);
}

#[test]
fn project_active_subagents_prevents_db_latency_starvation_while_keeping_hard_stops() {
    let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Lead','vm','{\"project\":\"alpha\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Alpha Lead','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    assert_eq!((hive.project_active_subagents("alpha"), hive.project_active_subagents("beta")), (Some(0), Some(0)));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Sub1','working',?,?)", args!(ts, ts));
    let sub_req = hive.db.run("insert into requests(text,node,context,status,at) values('Sub1','vm',?,'direct',?)", args!(json!({"project": "alpha", "parent_task_id": lead_root}).to_string(), ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'alpha','Sub1','Sub1','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_req, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));
    assert_eq!((hive.project_active_subagents("alpha"), hive.project_active_subagents("beta")), (Some(1), Some(0)));
    let db_contention = json!({"collected_at": ts, "db": {"slow_sql": {"max_ms_15m": 6200, "count_2m": 2, "count_crit_2m": 2, "max_ms_2m": 6200}}});
    assert!(matches!(backpressure_for_snapshot_with_project(&db_contention, false, hive.project_active_subagents("alpha")), BackpressureDecision::Defer { .. }));
    assert_eq!(backpressure_for_snapshot_with_project(&db_contention, false, hive.project_active_subagents("beta")), BackpressureDecision::Allow);
    let oom = json!({"vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}});
    assert!(matches!(backpressure_for_snapshot_with_project(&oom, false, hive.project_active_subagents("beta")), BackpressureDecision::Defer { .. }));
    let cpu_crit = json!({"vm": {"cpu": {"load_per_cpu": 3.8}}});
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, hive.project_active_subagents("alpha")), BackpressureDecision::Allow);
    assert_eq!(backpressure_for_snapshot_with_project(&cpu_crit, false, hive.project_active_subagents("beta")), BackpressureDecision::Allow);
}

#[test]
fn spawn_subagent_backpressure_sets_resume_at_and_never_fakes_slot_saturation() {
    let dir = std::env::temp_dir().join(format!("hive-bp-spawn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, crate::hive::Engine::Codex { cmd: "/usr/bin/true".into(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let lead_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','Quiet Lead','working',?,?)", args!(ts, ts));
    let lead_req = hive.db.run("insert into requests(text,node,context,status,at) values('Quiet Lead','vm','{\"project\":\"quiet-app\"}','direct',?)", args!(ts));
    let lead_root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'quiet-app','Quiet Lead','Lead','[\"vm\"]','normal','working',?,'direct',?,?)", args!(lead_req, lead_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(lead_root, lead_aid));
    let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'quiet-app','Ship independent track','Ship independent track','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(lead_req, lead_aid, ts, ts));
    let mut oom_snap = json!({"collected_at": ts, "vm": {"ram": {"avail_mb": 512.0, "used_pct": 95.0}}});
    let (alerts, pressure) = evaluate_alerts_and_pressure(&oom_snap);
    oom_snap["alerts"] = json!(alerts);
    oom_snap["pressure"] = json!(pressure.as_str());
    {
        let mut g = hive.vitals.lock().unwrap();
        g.snapshot = oom_snap;
        g.refreshed_at = ts;
    }
    let (ok, raw, _) = hive.run_tool("spawn_subagent", &json!({
        "title": "Independent Worker",
        "prompt": "Execute independent feature cleanly.",
        "provider": "codex",
        "model": "gpt-6.1-sol",
        "effort": "low",
        "target_tasks": [ck],
        "writes": ["src/feature.rs"]
    }), lead_aid, lead_root);
    assert!(ok, "spawn_subagent failed: {raw}");
    let resp: Value = serde_json::from_str(&raw).unwrap();
    let sub_id = resp["task_id"].as_i64().unwrap();
    let note = s(&resp["note"]);
    assert_eq!(s(&resp["status"]), "queued");
    assert!(note.contains("backpressure") && note.contains("0/3") && !note.contains("3/3 active writer"), "note={note}");
    let row = hive.db.get("select status, progress, coalesce(resume_at,0) as resume_at from tasks where id=?", args!(sub_id)).unwrap();
    let (st_db, prog_db, resume_at) = (s(&row["status"]), s(&row["progress"]), row["resume_at"].as_i64().unwrap_or(0));
    assert_eq!(st_db, "queued");
    assert!(prog_db.starts_with("[backpressure]") && !prog_db.contains("3/3 active writer"), "progress={prog_db}");
    assert!(resume_at > ts, "backpressure deferral must set future resume_at (ts={ts}, resume_at={resume_at})");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn vm_disk_hygiene_covers_ci_target_cli_conversations_sccache_cap_and_triggers_before_crit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let install = std::fs::read_to_string(root.join("system/vm/install.sh")).unwrap();
    let builder_linux = std::fs::read_to_string(root.join("system/builder/src/linux.rs")).unwrap();
    let remediation = std::fs::read_to_string(root.join("system/server/vitals/remediation.rs")).unwrap();
    assert!(install.contains("/var/cache/hive-ci-target/debug"), "Tier 3 hygiene must clean CI debug target");
    assert!(install.contains("/root/.gemini/antigravity-cli/conversations"), "hygiene must prune headless CLI conversations");
    assert!(install.contains("/root/.gemini/antigravity-cli/log"), "hygiene must prune headless CLI log dir");
    assert!(install.contains("\"$g\" -lt 16"), "Tier 3 must trigger before 88%/12G crit backpressure wall");
    assert!(install.contains("\"$g\" -lt 22"), "Tier 2 must trigger before 80%/20G warn threshold");
    assert!(builder_linux.contains("SCCACHE_CACHE_SIZE"), "Linux CI builder must cap SCCACHE_CACHE_SIZE");
    assert!(remediation.contains("u >= 78.0") && remediation.contains("v < 22.0"), "closed-loop remediation must trigger before 80%/20G warn & 88%/12G crit");
}
