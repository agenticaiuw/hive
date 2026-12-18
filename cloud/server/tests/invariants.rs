//! Formal DAG, scope-isolation, citation panic-freedom, bugfix-gate, and HTTP latency invariants.

use hive_protocol::rules::{extract_rule_citations, is_protected_path};
use hive_server::{
    api,
    db::{self, ops, Db},
    hive::{Engine, Hive},
    http,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn mem_hive() -> Arc<Hive> {
    Hive::new(
        Db::open(":memory:"),
        std::env::temp_dir(),
        None,
        Engine::Codex { cmd: String::new(), env: vec![] },
        "inv".into(),
        String::new(),
    )
}

fn reaches(from: i64, target: i64, graph: &HashMap<i64, Vec<i64>>) -> bool {
    let (mut seen, mut stack) = (HashSet::new(), vec![from]);
    while let Some(cur) = stack.pop() {
        if cur == target {
            return true;
        }
        if seen.insert(cur) {
            if let Some(ds) = graph.get(&cur) {
                stack.extend(ds);
            }
        }
    }
    false
}

#[derive(Debug, Clone)]
enum DagStep {
    Link(usize, usize),
    Finish(usize),
}

fn dag_step_strategy() -> impl Strategy<Value = DagStep> {
    prop_oneof![
        (0usize..12, 0usize..12).prop_map(|(u, v)| DagStep::Link(u, v)),
        (0usize..12).prop_map(DagStep::Finish),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 128, ..ProptestConfig::default() })]

    #[test]
    fn prop_task_dag_acyclic_and_unblock_soundness(
        init_masks in prop::collection::vec(0u16..64, 3..9),
        steps in prop::collection::vec(dag_step_strategy(), 4..20),
    ) {
        let hive = mem_hive();
        let sess = "claude:dag-fuzz";
        let mut tids: Vec<i64> = Vec::new();
        let mut deps_map: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut done: HashSet<i64> = HashSet::new();

        for (idx, mask) in init_masks.iter().enumerate() {
            let mut d = Vec::new();
            for (bit, &prev) in tids.iter().enumerate() {
                if (mask >> (bit % 6)) & 1 == 1 && !d.contains(&prev) {
                    d.push(prev);
                }
            }
            let tid = hive
                .try_add_task(0, &json!({"title": format!("T{idx}"), "mode": "external", "agent": sess, "depends_on": d}))
                .unwrap();
            tids.push(tid);
            deps_map.insert(tid, d);
        }

        // Self-cycle on try_add_task is always rejected.
        let next_id = hive.db.get("select coalesce(max(id),0)+1 as n from tasks", &[]).unwrap()["n"].as_i64().unwrap();
        let self_res = hive.try_add_task(0, &json!({"title":"Self","depends_on":next_id}));
        prop_assert!(self_res.is_err());

        for step in steps {
            match step {
                DagStep::Link(ui, vi) => {
                    let (u, v) = (tids[ui % tids.len()], tids[vi % tids.len()]);
                    let would_cycle = u == v || reaches(v, u, &deps_map);
                    let res = hive.update_task_depends_on(u, &json!(v));
                    if would_cycle {
                        prop_assert!(res.is_err(), "cycle ({u} -> {v}) was accepted");
                    } else {
                        prop_assert!(res.is_ok(), "acyclic edge ({u} -> {v}) failed: {res:?}");
                        deps_map.insert(u, vec![v]);
                    }
                }
                DagStep::Finish(idx) => {
                    let tid = tids[idx % tids.len()];
                    if !done.contains(&tid) {
                        let ok = hive.end_task(tid, &json!({"done": true, "outcome": "verified"}));
                        prop_assert!(ok.is_ok(), "end_task({tid}) failed: {ok:?}");
                        done.insert(tid);
                    }
                    let rows = ops::session_tasks(&hive, sess, false);
                    for row in rows {
                        let id = row["id"].as_i64().unwrap();
                        let blocked: Vec<i64> = row["blocked_by"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
                        prop_assert!(blocked.iter().all(|b| !done.contains(b)), "completed task remained in blocked_by: {blocked:?}");
                        let expected: Vec<i64> = deps_map[&id].iter().copied().filter(|d| !done.contains(d)).collect();
                        if expected.is_empty() {
                            prop_assert!(blocked.is_empty(), "task #{id} still blocked after prerequisites finished: {blocked:?}");
                        }
                        prop_assert_eq!(blocked, expected);
                    }
                }
            }
        }
        for &tid in &tids {
            if !done.contains(&tid) {
                hive.end_task(tid, &json!({"done": true, "outcome": "verified"})).unwrap();
                done.insert(tid);
            }
        }
        for row in ops::session_tasks(&hive, sess, false) {
            prop_assert!(row["blocked_by"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn prop_scope_isolation_and_rule_citations(
        slug_a in "[a-z][a-z0-9]{2,8}",
        slug_b in "[a-z][a-z0-9]{2,8}",
        kind in prop_oneof![Just("folder"), Just("project"), Just("node"), Just("site"), Just("app")],
        arb_val in ".*",
        arb_cite in ".*",
    ) {
        prop_assume!(slug_a != slug_b);
        let hive = mem_hive();
        let (fa, fb) = (format!("/tmp/hive-a/{slug_a}"), format!("/tmp/hive-b/{slug_b}"));
        let (pa, pb) = (format!("pa_{slug_a}"), format!("pb_{slug_b}"));
        let (sa, sb) = (format!("{slug_a}.example.com"), format!("{slug_b}.other.org"));
        let (aa, ab) = (format!("AppA_{slug_a}"), format!("AppB_{slug_b}"));

        let mut a_ids = Vec::new();
        let mut b_ids = Vec::new();
        for (i, (sc_a, sc_b)) in [
            (format!("folder:{fa}"), format!("folder:{fb}")),
            (format!("project:{pa}"), format!("project:{pb}")),
            ("node:vm".into(), "node:mac".into()),
            (format!("site:{sa}"), format!("site:{sb}")),
            (format!("app:{aa}"), format!("app:{ab}")),
        ].into_iter().enumerate() {
            a_ids.push(ops::add_rule(&hive, &format!("Alpha unique rule {i} {slug_a}"), "q", &sc_a).unwrap());
            b_ids.push(ops::add_rule(&hive, &format!("Beta distinct rule {i} {slug_b}"), "q", &sc_b).unwrap());
        }
        let g_id = ops::add_rule(&hive, "Global baseline rule", "q", "").unwrap();

        let got: HashSet<i64> = ops::rules_for(&hive, &["vm".into()], &sa, &aa, &fa, &pa)
            .into_iter()
            .filter_map(|r| r["id"].as_i64())
            .collect();
        for id in &a_ids { prop_assert!(got.contains(id), "missing A rule {id}"); }
        prop_assert!(got.contains(&g_id));
        for id in &b_ids { prop_assert!(!got.contains(id), "cross-scope leak of B rule {id}"); }

        let _ = db::scope_applies(&format!("{kind}:{arb_val}"), &["vm".into()], &sa, &aa, &fa, &pa);
        let cited = extract_rule_citations(&arb_cite);
        let uniq: HashSet<i64> = cited.iter().copied().collect();
        prop_assert!(cited.iter().all(|&id| id > 0) && uniq.len() == cited.len());
        let _ = is_protected_path(&arb_val);
    }
}

#[test]
fn perf_api_state_and_rules_within_budget() {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("hive-inv-perf-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("hive.db").to_string_lossy());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hive = Hive::new(db, dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "inv".into(), base.clone());
    let h = hive.clone();
    std::thread::spawn(move || http::serve_listener(listener, Arc::new(move |req| api::handle(&h, req))));
    let tok = format!("inv-tok-{n}");
    hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(&tok)), json!("mac"), json!(db::now())]);
    let auth = format!("Bearer {tok}");

    for i in 0..100 {
        hive.add_task(0, &json!({"title": format!("Seed task #{i}"), "quote": "bench", "project": "hive", "nodes": ["vm"]}));
    }
    for i in 0..50 {
        let rid = ops::add_rule(&hive, &format!("Rule number {i} for perf"), "quote", if i % 2 == 0 { "project:hive" } else { "" }).unwrap();
        if i % 3 == 0 { ops::set_rule_meta(&hive, rid, "", &json!({"path_glob": "**/*.rs"})); }
    }

    let t_200 = Instant::now();
    let r200 = ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).call().unwrap();
    let d_200 = t_200.elapsed();
    assert_eq!(r200.status(), 200);
    let etag = r200.header("ETag").unwrap().to_string();
    let budget_200 = Duration::from_millis(if cfg!(debug_assertions) { 350 } else { 100 });
    assert!(d_200 < budget_200, "/api/state 200 rebuild took {d_200:?} (budget {budget_200:?})");

    let _ = ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).set("If-None-Match", &etag).call().unwrap();
    let t_304 = Instant::now();
    for _ in 0..20 {
        let r304 = ureq::get(&format!("{base}/api/state")).set("Authorization", &auth).set("If-None-Match", &etag).call().unwrap();
        assert_eq!(r304.status(), 304);
    }
    let avg_304 = t_304.elapsed() / 20;
    let budget_304 = Duration::from_millis(if cfg!(debug_assertions) { 25 } else { 10 });
    assert!(avg_304 < budget_304, "warm /api/state 304 took {avg_304:?} (budget {budget_304:?})");
    eprintln!("PERF server: state_200={d_200:?} warm_304_avg={}us", avg_304.as_micros());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn completion_gate_blocks_lint_suppression_and_allows_clean_fix() {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("hive-inv-gate-{}-{n}", std::process::id()));
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(a).status().unwrap().success());
    git(&["init", "-q"]);
    std::fs::write(repo.join("src/lib.rs"), "pub fn f(x: i32) -> i32 { x + 1 }\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

    let hive = Hive::new(Db::open(":memory:"), root.join("state"), Some(repo.clone()), Engine::Codex { cmd: String::new(), env: vec![] }, "inv".into(), String::new());
    let tid = hive.add_task(0, &json!({"title":"Fix integer overflow crash","quote":"fix crash","nodes":["hive"],"mode":"external","agent":"claude:inv"}));
    std::fs::write(repo.join("src/lib.rs"), concat!("#[allow(", "dead_", "code)]\npub fn f(x: i32) -> i32 { x.saturating_add(1) }\n")).unwrap();
    let err = hive.end_task(tid, &json!({"done": true, "outcome": "Fixed overflow"})).unwrap_err();
    assert!(err.contains("dead-code") || err.contains("suppression"), "unexpected error: {err}");

    std::fs::write(repo.join("src/lib.rs"), "pub fn f(x: i32) -> i32 { x.saturating_add(1) }\n#[test]\nfn reg() { assert_eq!(f(i32::MAX), i32::MAX); }\n").unwrap();
    // Human-owned uncommitted edits to AGENTS.md/SPECS.md in the live repo must NOT block external end_task (PreToolUse guards agent edits directly).
    std::fs::write(repo.join("AGENTS.md"), "# Human edit\n").unwrap();
    hive.end_task(tid, &json!({"done": true, "outcome": "Fixed overflow with regression test"})).unwrap();
    std::fs::remove_dir_all(&root).ok();
}

fn check_state_graph<S: Clone + Eq + Hash + std::fmt::Debug>(
    name: &str, init: S, next: impl Fn(&S) -> Vec<(&'static str, S)>,
    inv: impl Fn(&S) -> bool, accept: impl Fn(&S) -> bool, lbl: impl Fn(&S) -> String,
) -> Result<(usize, usize, String), String> {
    let (mut seen, mut q, mut par, mut rev, mut edges) = (HashSet::from([init.clone()]), VecDeque::from([init]), HashMap::new(), HashMap::<S, Vec<S>>::new(), BTreeSet::new());
    let trace = |mut cur: S, par: &HashMap<S, (S, &'static str)>| {
        let mut hops = Vec::new();
        while let Some((p, act)) = par.get(&cur) { hops.push(format!("--{act}--> {cur:?}")); cur = p.clone(); }
        hops.reverse();
        format!("{cur:?} {}", hops.join(" "))
    };
    while let Some(s) = q.pop_front() {
        if !inv(&s) { return Err(format!("{name} safety violation: {}", trace(s, &par))); }
        for (act, ns) in next(&s) {
            edges.insert((lbl(&s), act, lbl(&ns)));
            rev.entry(ns.clone()).or_default().push(s.clone());
            if seen.insert(ns.clone()) { par.insert(ns.clone(), (s.clone(), act)); q.push_back(ns); }
        }
    }
    let mut rq: VecDeque<S> = seen.iter().filter(|s| accept(s)).cloned().collect();
    let mut live: HashSet<S> = rq.iter().cloned().collect();
    while let Some(s) = rq.pop_front() { for p in rev.get(&s).into_iter().flatten() { if live.insert(p.clone()) { rq.push_back(p.clone()); } } }
    for s in &seen { if !live.contains(s) { return Err(format!("{name} deadlock: {}", trace(s.clone(), &par))); } }
    let mmd = edges.iter().fold(String::from("stateDiagram-v2\n"), |mut o, (a, act, b)| { o += &format!("  {a} --> {b}: {act}\n"); o });
    Ok((seen.len(), edges.len(), mmd))
}

#[test]
fn state_graph_model_checks_core_hive_machines() {
    let (ts, te, tm) = check_state_graph("task_lifecycle", (0u8, false, false, false, false), |&(ph, ed, fl, ok, ir)| match ph {
        0 => {
            let mut o = vec![("edit", (0, true, fl, ok, ir)), ("tool_fail", (0, ed, true, ok, ir)), ("verify", (0, false, false, ok, ir)), ("set_outcome", (0, ed, fl, true, ir)), ("interrupt", (0, ed, fl, ok, true)), ("resume", (0, ed, fl, ok, false)), ("block", (1, ed, fl, ok, false))];
            if !ed && !fl && ok && !ir { o.push(("end_done", (2, false, false, true, false))); }
            o
        }
        1 => vec![("reopen", (0, ed, fl, ok, false))],
        _ => vec![],
    }, |&(ph, ed, fl, ok, ir)| ph != 2 || (!ed && !fl && ok && !ir), |&(ph, ..)| ph == 2, |&(ph, ed, fl, ok, ir)| format!("P{ph}_{}{}{}{}", ed as u8, fl as u8, ok as u8, ir as u8)).unwrap();
    let (os, oe, om) = check_state_graph("one_way_door", (0u8, 0u8, 0u8), |&(d, app, ex)| match d {
        0 => if app < 2 { vec![("request", (1, app, ex)), ("replay_stale", (0, app, ex))] } else { vec![("replay_stale", (0, app, ex))] },
        1 => vec![("owner_approve", (2, app + 1, ex)), ("owner_deny", (3, app, ex))],
        2 => vec![("exec_nonce", (0, app, ex + 1)), ("owner_deny", (3, app, ex))],
        _ => vec![("reset", (0, app, ex)), ("replay_stale", (3, app, ex))],
    }, |&(d, app, ex)| ex <= app && (d != 2 || ex < app), |&(d, ..)| d == 0, |&(d, app, ex)| format!("D{d}_a{app}_e{ex}")).unwrap();
    let (gs, ge, gm) = check_state_graph("task_recording_gate", (false, false, false), |&(p, pr, c)| vec![
        ("substantive_prompt", if pr { (false, false, c) } else { (true, false, c) }), ("trivial_ack", if p { (false, false, true) } else { (false, pr, c) }),
        ("add_task", if p { (false, false, true) } else if !c { (false, true, false) } else { (false, pr, c) }), ("task_status", if p { (false, false, true) } else { (false, pr, c) }),
        ("read_only", (p, pr, c)), ("work_tool", (p, if p { false } else { pr }, c)), ("ttl_expire", (false, false, false)),
    ], |&(p, pr, _)| !(p && pr), |&(p, ..)| !p, |&(p, pr, c)| format!("G{}{}{}", p as u8, pr as u8, c as u8)).unwrap();
    assert!(check_state_graph("bad_safety", 0u8, |&s| vec![("step", s + 1)], |&s| s < 2, |_| true, |s| format!("S{s}")).unwrap_err().contains("--step-->"));
    assert!(check_state_graph("bad_deadlock", 0u8, |&s| if s == 0 { vec![("trap", 1)] } else { vec![] }, |_| true, |&s| s == 0, |s| format!("S{s}")).unwrap_err().contains("deadlock"));
    assert!(ts >= 16 && os >= 8 && gs >= 4 && [tm, om, gm].iter().all(|g| g.starts_with("stateDiagram-v2\n") && g.contains(" --> ")));
    eprintln!("STATEGRAPH task=({ts} states,{te} edges) one_way=({os} states,{oe} edges) hook_gate=({gs} states,{ge} edges)");
}
