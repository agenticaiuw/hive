//! Formal DAG, scope-isolation, citation panic-freedom, bugfix-gate, and HTTP latency invariants.

use hive_protocol::rules::{extract_rule_citations, is_protected_path};
use hive_server::{api, db::{self, Db}, hive::{self, ops, Engine, Hive}, http};
use proptest::prelude::*;
use serde_json::{json, Value};
use stateright::{Checker, Model, Property};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn mem_hive() -> Arc<Hive> {
    Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "inv".into(), String::new())
}
fn reaches(from: i64, target: i64, graph: &HashMap<i64, Vec<i64>>) -> bool {
    let (mut seen, mut stack) = (HashSet::new(), vec![from]);
    while let Some(cur) = stack.pop() {
        if cur == target { return true; }
        if seen.insert(cur) { if let Some(ds) = graph.get(&cur) { stack.extend(ds); } }
    }
    false
}
#[derive(Debug, Clone)]
enum DagStep { Link(usize, usize), Finish(usize) }
fn dag_step_strategy() -> impl Strategy<Value = DagStep> {
    prop_oneof![(0usize..12, 0usize..12).prop_map(|(u, v)| DagStep::Link(u, v)), (0usize..12).prop_map(DagStep::Finish)]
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
            for (bit, &prev) in tids.iter().enumerate() { if (mask >> (bit % 6)) & 1 == 1 && !d.contains(&prev) { d.push(prev); } }
            let tid = hive.try_add_task(0, &json!({"title": format!("T{idx}"), "mode": "external", "agent": sess, "depends_on": d})).unwrap();
            tids.push(tid); deps_map.insert(tid, d);
        }
        let next_id = hive.db.get("select coalesce(max(id),0)+1 as n from tasks", &[]).unwrap()["n"].as_i64().unwrap();
        let self_err = hive.try_add_task(0, &json!({"title":"Self","depends_on":next_id})).is_err();
        prop_assert!(self_err);
        for step in steps {
            match step {
                DagStep::Link(ui, vi) => {
                    let (u, v) = (tids[ui % tids.len()], tids[vi % tids.len()]);
                    let would_cycle = u == v || reaches(v, u, &deps_map);
                    let res = hive.update_task_depends_on(u, &json!(v));
                    if would_cycle { prop_assert!(res.is_err(), "cycle ({u} -> {v}) was accepted"); }
                    else { prop_assert!(res.is_ok(), "acyclic edge ({u} -> {v}) failed: {res:?}"); deps_map.insert(u, vec![v]); }
                }
                DagStep::Finish(idx) => {
                    let tid = tids[idx % tids.len()];
                    if !done.contains(&tid) {
                        let has_unresolved = deps_map[&tid].iter().any(|d| !done.contains(d));
                        let ok = hive.end_task(tid, &json!({"done": true, "outcome": "verified"})).is_ok();
                        prop_assert!(ok);
                        let st = hive.db.get("select status from tasks where id=?", hive_server::args!(tid)).unwrap()["status"].as_str().unwrap_or("").to_string();
                        if has_unresolved {
                            prop_assert_eq!(st.as_str(), "waiting_on", "task with unresolved deps must hold in waiting_on instead of closing done");
                        } else {
                            prop_assert_eq!(st.as_str(), "done");
                            done.insert(tid);
                        }
                    }
                    for row in ops::session_tasks(&hive, sess, false) {
                        let id = row["id"].as_i64().unwrap();
                        let blocked: Vec<i64> = row["blocked_by"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
                        let expected: Vec<i64> = deps_map[&id].iter().copied().filter(|d| !done.contains(d)).collect();
                        prop_assert!(blocked.iter().all(|b| !done.contains(b)) && blocked == expected);
                    }
                }
            }
        }
        for _ in 0..tids.len() {
            let ready: Vec<i64> = tids.iter().copied().filter(|id| !done.contains(id) && deps_map[id].iter().all(|d| done.contains(d))).collect();
            if ready.is_empty() { break; }
            for tid in ready { hive.end_task(tid, &json!({"done": true, "outcome": "verified"})).unwrap(); done.insert(tid); }
        }
        prop_assert_eq!(done.len(), tids.len(), "acyclic DAG must drain completely in topological waves");
        for row in ops::session_tasks(&hive, sess, false) { prop_assert!(row["blocked_by"].as_array().unwrap().is_empty()); }
    }

    #[test]
    fn prop_subagent_parity_invariant(ops_seq in prop::collection::vec(0u8..5, 4..18)) {
        let (hive, ts, tok) = (mem_hive(), db::now(), "inv-parity-tok");
        hive.db.run("insert into tokens(hash, node, at) values(?,?,?)", &[json!(api::hash(tok)), json!("test"), json!(ts)]);
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Lead tasks','{}','direct','')", &[json!(ts)]);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", &[json!(ts), json!(ts)]);
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'inv-proj','Root','q','[\"vm\"]','normal','working',?,'direct',?,?)", &[json!(rid), json!(aid), json!(ts), json!(ts)]);
        hive.db.run("update agents set task_id=? where id=?", &[json!(root), json!(aid)]);
        hive.db.run("insert into projects(slug,title,lead_agent_id,updated) values('inv-proj','Inv Proj',?,?)", &[json!(aid), json!(ts)]);
        let cks: Vec<i64> = (0..3).map(|i| hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'inv-proj',?,'q','[\"vm\"]','normal','open',?,'checklist',?,?)", &[json!(rid), json!(format!("CK{i}")), json!(aid), json!(ts), json!(ts)])).collect();
        let mut subs: Vec<i64> = Vec::new();
        for (step, op) in ops_seq.into_iter().enumerate() {
            let ck = cks[step % cks.len()];
            match op {
                0 => { let _ = hive::catchup_view::start_tasks_batch(&hive, &json!({"task": ck})); }
                1 => { let (ok, txt, _) = hive.run_tool("spawn_subagent", &json!({"title": format!("S{step}"), "prompt": "Work", "provider": "codex", "model": "gpt-6.1-sol", "effort": "low", "target_tasks": [ck]}), aid, root); if ok { if let Some(id) = serde_json::from_str::<Value>(&txt).ok().and_then(|v| v["task_id"].as_i64()) { subs.push(id); } } }
                2 => { if let Some(sid) = subs.pop() { let _ = hive.pause_task(sid); } }
                3 => { if let Some(sid) = subs.pop() { let _ = hive.end_task(sid, &json!({"done": false, "is_error": true, "why": "Err", "need": "Fix"})); } }
                _ => { hive.db.run("update tasks set status='working', updated=? where id=?", &[json!(db::now()), json!(ck)]); }
            }
            hive.tick(); hive.bump();
            let active_subs = hive.db.get("select count(*) as n from tasks t left join agents a on a.id=t.agent_id join requests r on r.id=t.request_id where t.status='working' and coalesce(t.mode,'worker')!='checklist' and (coalesce(t.agent_id,0)=0 or coalesce(a.status,'')='working') and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where agent_id=?)", &[json!(aid)]).unwrap()["n"].as_i64().unwrap_or(0) as usize;
            let state: Value = serde_json::from_slice(&api::handle(&hive, http::Req { method: "GET".into(), path: "/api/state".into(), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: Vec::new(), peer: "127.0.0.1".into() }).body).unwrap();
            let vis_working = state["tasks"].as_array().unwrap().iter().filter(|t| t["agent_id"].as_i64() == Some(aid) && t["mode"] == "checklist" && t["status"] == "working").count();
            prop_assert!(vis_working <= active_subs, "1:1 parity violated: vis_working={vis_working} > active_subs={active_subs}");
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
        ("add_tasks", if p { (false, false, true) } else if !c { (false, true, false) } else { (false, pr, c) }), ("task_status", if p { (false, false, true) } else { (false, pr, c) }),
        ("read_only", (p, pr, c)), ("work_tool", (p, if p { false } else { pr }, c)), ("ttl_expire", (false, false, false)),
    ], |&(p, pr, _)| !(p && pr), |&(p, ..)| !p, |&(p, pr, c)| format!("G{}{}{}", p as u8, pr as u8, c as u8)).unwrap();
    assert!(check_state_graph("bad_safety", 0u8, |&s| vec![("step", s + 1)], |&s| s < 2, |_| true, |s| format!("S{s}")).unwrap_err().contains("--step-->"));
    assert!(check_state_graph("bad_deadlock", 0u8, |&s| if s == 0 { vec![("trap", 1)] } else { vec![] }, |_| true, |&s| s == 0, |s| format!("S{s}")).unwrap_err().contains("deadlock"));
    assert!(ts >= 16 && os >= 8 && gs >= 4 && [tm, om, gm].iter().all(|g| g.starts_with("stateDiagram-v2\n") && g.contains(" --> ")));
    eprintln!("STATEGRAPH task=({ts} states,{te} edges) one_way=({os} states,{oe} edges) hook_gate=({gs} states,{ge} edges)");
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TaskSt { Open, Working, Idle, Needs, Done, Dropped }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TaskState { st: TaskSt, agent: bool, start_queued: bool, dropped_ever: bool, silent_revert: bool }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TaskAct { SpawnStart, StartAgent, Pause, Resume, NeedOwner, AnswerNeeds, Complete, Drop }
struct TaskLifecycleModel;
impl Model for TaskLifecycleModel {
    type State = TaskState;
    type Action = TaskAct;
    fn init_states(&self) -> Vec<Self::State> { vec![TaskState { st: TaskSt::Open, agent: false, start_queued: false, dropped_ever: false, silent_revert: false }] }
    fn actions(&self, s: &Self::State, out: &mut Vec<Self::Action>) {
        if s.st == TaskSt::Open && !s.start_queued { out.push(TaskAct::SpawnStart); }
        if s.start_queued { out.push(TaskAct::StartAgent); }
        if matches!(s.st, TaskSt::Open | TaskSt::Working | TaskSt::Needs) { out.push(TaskAct::Pause); }
        if s.st == TaskSt::Idle { out.push(TaskAct::Resume); }
        if s.st == TaskSt::Working { out.extend([TaskAct::NeedOwner, TaskAct::Complete]); }
        if s.st == TaskSt::Needs { out.push(TaskAct::AnswerNeeds); }
        if !matches!(s.st, TaskSt::Done | TaskSt::Dropped) { out.push(TaskAct::Drop); }
    }
    fn next_state(&self, s: &Self::State, a: Self::Action) -> Option<Self::State> {
        let mut n = s.clone();
        match a {
            TaskAct::SpawnStart => n.start_queued = true,
            TaskAct::StartAgent => {
                // Serialized under assignments.lock() + guarded by `status='open' and agent_id is null` (scheduler.rs:732).
                n.start_queued = false;
                if n.st == TaskSt::Open && !n.agent { n.st = TaskSt::Working; n.agent = true; }
            }
            TaskAct::Pause => { n.st = TaskSt::Idle; n.agent = false; }
            TaskAct::Resume => { n.st = TaskSt::Open; n.start_queued = true; }
            TaskAct::NeedOwner => n.st = TaskSt::Needs,
            TaskAct::AnswerNeeds => n.st = TaskSt::Working,
            TaskAct::Complete => { n.st = TaskSt::Done; n.start_queued = false; }
            TaskAct::Drop => { n.st = TaskSt::Dropped; n.agent = false; n.dropped_ever = true; }
        }
        if matches!(s.st, TaskSt::Idle | TaskSt::Dropped) && n.st == TaskSt::Working && a != TaskAct::Resume { n.silent_revert = true; }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always("dropped_is_terminal", |_, s: &TaskState| !s.dropped_ever || s.st == TaskSt::Dropped),
            Property::always("no_silent_revert_to_working", |_, s: &TaskState| !s.silent_revert),
            Property::always("working_requires_agent", |_, s: &TaskState| s.st != TaskSt::Working || s.agent),
            Property::sometimes("reaches_done", |_, s: &TaskState| s.st == TaskSt::Done),
            Property::sometimes("reaches_dropped", |_, s: &TaskState| s.st == TaskSt::Dropped),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum LockSt { Idle, Held, Revoked }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LockState { st: LockSt, in_flight: bool, rev_epoch: u8, held_epoch: u8, illegal_exec: bool }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum LockAct { Acquire, BeginOp, ExecOp, OwnerRevoke, HandBack, Reenable }
struct DeviceLockModel;
impl Model for DeviceLockModel {
    type State = LockState;
    type Action = LockAct;
    fn init_states(&self) -> Vec<Self::State> { vec![LockState { st: LockSt::Idle, in_flight: false, rev_epoch: 0, held_epoch: 0, illegal_exec: false }] }
    fn actions(&self, s: &Self::State, out: &mut Vec<Self::Action>) {
        match s.st {
            LockSt::Idle => out.push(LockAct::Acquire),
            LockSt::Held => { out.extend([LockAct::BeginOp, LockAct::HandBack, LockAct::OwnerRevoke]); if s.in_flight { out.push(LockAct::ExecOp); } }
            LockSt::Revoked => out.extend([LockAct::ExecOp, LockAct::Reenable]),
        }
    }
    fn next_state(&self, s: &Self::State, a: Self::Action) -> Option<Self::State> {
        let mut n = s.clone();
        match a {
            LockAct::Acquire => { n.st = LockSt::Held; n.held_epoch = n.rev_epoch; }
            LockAct::BeginOp => n.in_flight = true,
            LockAct::ExecOp => {
                if n.st == LockSt::Held && n.held_epoch == n.rev_epoch { n.in_flight = false; }
                else if n.st == LockSt::Revoked && n.in_flight { n.illegal_exec = true; }
            }
            LockAct::OwnerRevoke => { n.st = LockSt::Revoked; n.in_flight = false; n.rev_epoch = (n.rev_epoch + 1).min(2); }
            LockAct::HandBack => { n.st = LockSt::Idle; n.in_flight = false; }
            LockAct::Reenable => { n.st = LockSt::Idle; n.in_flight = false; }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always("zero_exec_after_revoke", |_, s: &LockState| !s.illegal_exec),
            Property::always("revoked_clears_inflight", |_, s: &LockState| s.st != LockSt::Revoked || !s.in_flight),
            Property::always("held_epoch_matches_owner", |_, s: &LockState| s.st != LockSt::Held || s.held_epoch == s.rev_epoch),
            Property::sometimes("owner_can_revoke", |_, s: &LockState| s.st == LockSt::Revoked),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ApprSt { None, Pending, Approved, Executed, Expired }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ApprState { st: ApprSt, nonce: u8, used: u8, approved: u8, executed: u8, replayed: bool }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ApprAct { Request, Approve, ExpireOrDeny, ExecNonce(u8), Reset }
struct ApprovalNonceModel;
impl Model for ApprovalNonceModel {
    type State = ApprState;
    type Action = ApprAct;
    fn init_states(&self) -> Vec<Self::State> { vec![ApprState { st: ApprSt::None, nonce: 0, used: 0, approved: 0, executed: 0, replayed: false }] }
    fn actions(&self, s: &Self::State, out: &mut Vec<Self::Action>) {
        if s.st == ApprSt::None && s.nonce < 2 { out.push(ApprAct::Request); }
        if s.st == ApprSt::Pending { out.extend([ApprAct::Approve, ApprAct::ExpireOrDeny]); }
        if s.st == ApprSt::Approved { out.push(ApprAct::ExpireOrDeny); }
        for k in 0..=s.nonce { out.push(ApprAct::ExecNonce(k)); }
        if matches!(s.st, ApprSt::Executed | ApprSt::Expired) { out.push(ApprAct::Reset); }
    }
    fn next_state(&self, s: &Self::State, a: Self::Action) -> Option<Self::State> {
        let mut n = s.clone();
        match a {
            ApprAct::Request => { n.nonce += 1; n.st = ApprSt::Pending; }
            ApprAct::Approve => { n.st = ApprSt::Approved; n.approved += 1; }
            ApprAct::ExpireOrDeny => { n.used |= 1 << n.nonce; n.st = ApprSt::Expired; }
            ApprAct::ExecNonce(k) => {
                let fresh = (n.used & (1 << k)) == 0;
                if n.st == ApprSt::Approved && k == n.nonce && fresh { n.used |= 1 << k; n.executed += 1; n.st = ApprSt::Executed; }
                else if n.st == ApprSt::Approved && !fresh && k == n.nonce { n.replayed = true; }
            }
            ApprAct::Reset => n.st = ApprSt::None,
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always("single_use_no_replay", |_, s: &ApprState| !s.replayed),
            Property::always("exec_le_approvals", |_, s: &ApprState| s.executed <= s.approved),
            Property::always("approved_nonce_unconsumed", |_, s: &ApprState| s.st != ApprSt::Approved || (s.used & (1 << s.nonce)) == 0),
            Property::sometimes("executes_once", |_, s: &ApprState| s.executed >= 1),
        ]
    }
}

fn count_transitions<M: Model>(m: &M) -> (usize, usize) where M::State: Clone + Eq + Hash {
    let (mut seen, mut q, mut edges) = (HashSet::new(), VecDeque::new(), 0usize);
    for init in m.init_states() { if seen.insert(init.clone()) { q.push_back(init); } }
    let mut acts = Vec::new();
    while let Some(s) = q.pop_front() {
        acts.clear(); m.actions(&s, &mut acts);
        for a in acts.drain(..) { if let Some(ns) = m.next_state(&s, a) { edges += 1; if seen.insert(ns.clone()) { q.push_back(ns); } } }
    }
    (seen.len(), edges)
}

#[test]
fn stateright_exhaustive_protocol_models_and_report() {
    let t_chk = TaskLifecycleModel.checker().spawn_bfs().join(); t_chk.assert_properties();
    let l_chk = DeviceLockModel.checker().spawn_bfs().join(); l_chk.assert_properties();
    let a_chk = ApprovalNonceModel.checker().spawn_bfs().join(); a_chk.assert_properties();
    let ((ts, te), (ls, le), (as_, ae)) = (count_transitions(&TaskLifecycleModel), count_transitions(&DeviceLockModel), count_transitions(&ApprovalNonceModel));
    assert_eq!((t_chk.unique_state_count(), l_chk.unique_state_count(), a_chk.unique_state_count()), (ts, ls, as_));
    let report = json!({
        "engine": "stateright-0.31+proptest+kani",
        "protocols": [
            {"id":"task_lifecycle","states":ts,"transitions":te,"invariants":["dropped_is_terminal","no_silent_revert_to_working","working_requires_agent"],"source":"cloud/server/hive/scheduler.rs:732,939,970,975,991"},
            {"id":"device_lock","states":ls,"transitions":le,"invariants":["zero_exec_after_revoke","revoked_clears_inflight","held_epoch_matches_owner"],"source":"automation/desktop/mac/ApprovalsHUD.swift:141,161; cloud/server/hive/tools.rs:845"},
            {"id":"approval_nonce","states":as_,"transitions":ae,"invariants":["single_use_no_replay","exec_le_approvals","approved_nonce_unconsumed"],"source":"cloud/server/db/ops.rs:278,303"}
        ],
        "proptest": ["prop_task_dag_acyclic_and_unblock_soundness (128 cases)","prop_scope_isolation_and_rule_citations (128 cases)"],
        "kani": ["cloud/server/cred.rs:222 prove_host_matches_blocks_spoofs_and_public_suffixes","cloud/rules.rs:1296 prove_protected_path_case_and_prefix_invariance"]
    });
    println!("FORMAL_VERIFICATION_JSON:{}", report);
}
