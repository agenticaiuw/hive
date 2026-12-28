use super::tests_extra::make_test_hive;
use super::*;
use crate::{db::Db, ops};
#[test]
fn outbound_browser_approvals_render_decoded_email_and_hide_raw_js() {
    let state = std::env::temp_dir().join(format!("hive-outbound-apr-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: "true".into(), env: vec![] }, "test".into(), "http://127.0.0.1:1".into());
    hive.db.run("insert into nodes(id,kind,name,notes,tools,seen,version) values('b1','browser','Safari','','[]',?,'1')", args!(now()));
    let gmail_url = "https://mail.google.com/mail/u/0/?fs=1&to=contact@example.com&su=820k%2B+handwriting+%26+CJK+dataset&body=Hi+team,%0A%0AI%27m+reaching+out+from+Lab%E2%80%93Alpha.";
    hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":91}), &format!("Gmail\n{gmail_url}\nInbox\nStarred\nElements:\n[7] button \"Send\"\n"));
    let err = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":91,"i":7}), 11, 21).unwrap_err();
    assert!(err.contains("Send email to contact@example.com — 820k+ handwriting & CJK dataset"), "got: {err}");
    let pending = ops::list_approvals(&hive, "pending");
    let ap = pending.iter().find(|a| a["task_id"] == 21).unwrap();
    assert_eq!(s(&ap["summary"]), "Send email to contact@example.com — 820k+ handwriting & CJK dataset");
    let pv: Value = serde_json::from_str(&s(&ap["detail"])).unwrap();
    assert_eq!((pv["to"].as_str(), pv["subject"].as_str()), (Some("contact@example.com"), Some("820k+ handwriting & CJK dataset")));
    assert_eq!(pv["body"].as_str(), Some("Hi team,\n\nI'm reaching out from Lab–Alpha."));
    // Typed fields on an ordinary Gmail compose tab populate the approval preview even without compose query params.
    hive.cache_ui_elements("browser_read", &json!({"browser":"b1","tab":92}), "Compose\nhttps://mail.google.com/mail/u/0/#inbox?compose=new\nElements:\n[1] textbox \"To\"\n[2] textbox \"Subject\"\n[3] textbox \"Message Body\"\n[4] button \"Send\"\n");
    hive.cache_ui_elements("browser_type", &json!({"browser":"b1","tab":92,"i":1,"text":"partners@example.org"}), "ok");
    hive.cache_ui_elements("browser_type", &json!({"browser":"b1","tab":92,"i":2,"text":"Partnership inquiry"}), "ok");
    hive.cache_ui_elements("browser_type", &json!({"browser":"b1","tab":92,"i":3,"text":"Hello partners,\nWould love to collaborate."}), "ok");
    let _ = hive.tool_inner("browser_click", &json!({"browser":"b1","tab":92,"i":4}), 11, 22).unwrap_err();
    let ap2 = ops::list_approvals(&hive, "pending").into_iter().find(|a| a["task_id"] == 22).unwrap();
    assert_eq!(s(&ap2["summary"]), "Send email to partners@example.org — Partnership inquiry");
    let pv2: Value = serde_json::from_str(&s(&ap2["detail"])).unwrap();
    assert_eq!(pv2["body"].as_str(), Some("Hello partners,\nWould love to collaborate."));
    // browser_js approval hides raw JS inside raw_detail and never puts JS code in body.
    let _ = hive.tool_inner("browser_js", &json!({"browser":"b1","tab":92,"code":"(() => { document.querySelector('[aria-label=\"Send\"]').click(); })()"}), 11, 23).unwrap_err();
    let ap3 = ops::list_approvals(&hive, "pending").into_iter().find(|a| a["task_id"] == 23).unwrap();
    let pv3: Value = serde_json::from_str(&s(&ap3["detail"])).unwrap();
    assert!(!pv3["body"].as_str().unwrap().contains("querySelector") && pv3["raw_detail"].as_str().unwrap().contains("querySelector"));
    // Legacy pending DB rows with robotic summary + raw Page: URL normalize cleanly when listed.
    hive.db.run("insert into approvals(id,at,task_id,agent_id,tool,action,summary,detail,preview_html,exec_json,payload_hash,target_app,target_url,status) values('apr-legacy',?,24,11,'browser_click','publish_action','Send or post on mail.google.com: click \"Send\"',?,'','','h','Safari',?,'pending')", args!(now(), format!("Page: {gmail_url}"), gmail_url));
    let leg = ops::list_approvals(&hive, "pending").into_iter().find(|a| a["id"] == "apr-legacy").unwrap();
    assert_eq!(s(&leg["summary"]), "Send email to contact@example.com — 820k+ handwriting & CJK dataset");
    assert_eq!(serde_json::from_str::<Value>(&s(&leg["detail"])).unwrap()["to"].as_str(), Some("contact@example.com"));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn worker_delivery_receipts_clear_stale_advisories_and_reconcile_live_turns() {
    let state = std::env::temp_dir().join(format!("hive-worker-dlv-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','CampusHub','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'campus-hub','Fix App Store Rejections','q','[]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    // Legacy orphaned inbox row on a non-external worker must be cleared by reconcile_statuses.
    hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,'Ambient Manager advisory: old',0)", args!(ts - 86_400_000, aid, tid));
    // New Ambient Manager advisory on a worker must use kind='advisory', not 'inbox'.
    let _ = crate::db::manager::apply_manager_plan(&hive, &json!({"advisories": [{"task_id": tid, "text": "Fresh worker advisory"}]}));
    assert_eq!(hive.db.get("select kind from messages where to_task=? and text like '%Fresh worker advisory%'", args!(tid)).map(|r| s(&r["kind"])), Some("advisory".into()));
    hive.reconcile_statuses();
    assert_eq!(hive.db.get("select count(*) as n from messages where to_agent=? and kind='inbox' and seen=0", args!(aid)).and_then(|r| r["n"].as_i64()), Some(0));
    let tok = "u".repeat(48);
    hive.db.run("insert into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), ts));
    let mut hdrs = std::collections::HashMap::new();
    hdrs.insert("authorization".into(), format!("Bearer {tok}"));
    let get = |p: &str| -> Value { serde_json::from_slice(&crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: p.into(), query: Default::default(), headers: hdrs.clone(), body: vec![], peer: "127.0.0.1:1".into() }).body).unwrap() };
    // Owner message logged before model input is briefly queued; once model input logs, delivery_state clears it.
    hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'owner','Change subagents to helium')", args!(aid, tid, ts));
    let inflight = get(&format!("/api/tasks/{tid}"));
    assert_eq!(inflight["log"][0]["delivery"], json!("queued"));
    assert!(inflight["delivery_state"]["queued_from_at"].as_i64().unwrap_or(0) > 0);
    hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(?,?,0,?,'model input','Message from owner: Change subagents to helium')", args!(aid, tid, ts + 50));
    let delivered = get(&format!("/api/tasks/{tid}"));
    assert!(delivered["log"].as_array().unwrap().iter().find(|r| r["who"] == "owner").unwrap()["delivery"].is_null());
    assert_eq!(delivered["delivery_state"]["queued_from_at"].as_i64(), Some(0));
    assert!(delivered["delivery_state"]["delivered_through_id"].as_i64().unwrap_or(0) > 0);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn agent_session_naming_separates_sessions_from_tasks_and_disambiguates_project_agents() {
    let state = std::env::temp_dir().join(format!("hive-sess-naming-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    hive.db.run("insert into projects(slug,title,path,node,updated) values('glyph-studio','Glyph Studio','/tmp/glyph','mac',?)", args!(ts));
    hive.db.run("insert into projects(slug,title,path,node,updated) values('hive','Hive','/tmp/hive','mac',?)", args!(ts));
    let a_ext = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:glyph-1','working',?,?)", args!(ts, ts));
    let a_wrk = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','antigravity:glyph-1','done',?,?)", args!(ts - 5000, ts - 5000));
    let a_hive = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','antigravity:hive-1','working',?,?)", args!(ts, ts));
    let t_ext = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph-studio','Fix Google Search Console Dataset structured-data warning','q','[]','normal','working',?,'external',?,?)", args!(a_ext, ts, ts));
    let t_wrk = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph-studio','Explain B2B data sample convention and evaluate','q','[]','normal','done',?,'direct',?,?)", args!(a_wrk, ts - 5000, ts - 5000));
    let t_h1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Switch iPhone MDM from Demo MDM to Hive MDM','q','[]','normal','open',?,'direct',?,?)", args!(a_hive, ts - 10_000, ts - 10_000));
    let t_h2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'hive','Fix unread green dot','q','[]','normal','working',?,'checklist',?,?)", args!(a_hive, ts, ts));
    let tok = "n".repeat(48);
    hive.db.run("insert into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), ts));
    let mut hdrs = std::collections::HashMap::new();
    hdrs.insert("authorization".into(), format!("Bearer {tok}"));
    let get = |p: &str| -> Value { serde_json::from_slice(&crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: p.into(), query: Default::default(), headers: hdrs.clone(), body: vec![], peer: "127.0.0.1:1".into() }).body).unwrap() };
    // Also verify two General (non-project) sessions with identical titles still disambiguate by harness.
    let a_g1 = hive.db.run("insert into agents(task_id,kind,role,name,status,session_title,at,updated) values(0,'claude','external','antigravity:gen-1','working','Release Prep',?,?)", args!(ts, ts));
    let a_g2 = hive.db.run("insert into agents(task_id,kind,role,name,status,session_title,at,updated) values(0,'agy','worker','antigravity:gen-2','working','Release Prep',?,?)", args!(ts - 2000, ts - 2000));
    let t_g1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'','Release Prep','q','[]','normal','working',?,'external',?,?)", args!(a_g1, ts, ts));
    let t_g2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'','Release Prep','q','[]','normal','working',?,'direct',?,?)", args!(a_g2, ts - 2000, ts - 2000));
    let st = get("/api/state");
    let tasks = st["tasks"].as_array().unwrap();
    let row_of = |id: i64| tasks.iter().find(|t| t["id"].as_i64() == Some(id)).unwrap();
    let st_of = |id: i64| row_of(id)["session_title"].as_str().unwrap().to_string();
    // Named folder-backed projects have a single Lead Agent named by exact folder basename, with secondary agents folded as subagents under the lead.
    assert_eq!(st_of(t_ext), "glyph");
    assert_eq!(row_of(t_wrk)["parent_task_id"].as_i64(), Some(t_ext));
    assert_eq!(row_of(t_wrk)["is_subagent"].as_bool(), Some(true));
    assert_eq!(st_of(t_g1), "Release Prep (Antigravity)");
    assert_eq!(st_of(t_g2), "Release Prep (Hive)");
    assert_eq!(st_of(t_h1), "hive");
    assert_eq!(st_of(t_h2), "hive");
    // Imperative task sentence is rejected by refine_initial_session_title, while clean noun phrase is saved on agents.session_title.
    assert!(!ops::refine_initial_session_title(&hive, t_h2, "Fix the unread green dot bug"));
    assert!(ops::refine_initial_session_title(&hive, t_h2, "Hive Core"));
    let st2 = get("/api/state");
    let t2s = st2["tasks"].as_array().unwrap();
    assert_eq!(t2s.iter().find(|t| t["id"].as_i64() == Some(t_h2)).unwrap()["session_title"].as_str(), Some("Hive Core"));
    // Owner rename updates session title without clobbering individual checklist task titles.
    ops::rename_task_session(&hive, t_h2, "Hive Platform", "").unwrap();
    assert_eq!(s(&hive.db.get("select title from tasks where id=?", args!(t_h2)).unwrap()["title"]), "Fix unread green dot");
    assert_eq!(s(&hive.db.get("select session_title from agents where id=?", args!(a_hive)).unwrap()["session_title"]), "Hive Platform");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn spawn_subagent_supports_model_effort_overrides_runtime_awareness_and_live_reconfigure() {
    let state = std::env::temp_dir().join(format!("hive-sub-routing-{}", std::process::id()));
    std::fs::remove_dir_all(&state).ok(); std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Antigravity { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    hive.seed_agy_models(&["gemini-4-neon-xhigh", "gemini-4-neon-medium", "gemini-4-carbon-high", "gemini-helium-low", "gemini-helium-medium", "gemini-helium-high", "claude-sonnet-5-5-medium"]);
    let parent = hive.start_direct_session(&json!({"prompt": "Enrich campus data", "provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh", "project": "campus-hub"})).unwrap();
    let p_tid = parent["id"].as_i64().unwrap();
    let p_row = hive.db.get("select * from tasks where id=?", args!(p_tid)).unwrap();
    let p_aid = p_row["agent_id"].as_i64().unwrap();
    // Lead instructions include live catalog awareness and require explicit provider/model/effort on spawn_subagent.
    let inst = hive.instructions(&p_row);
    assert!(inst.contains("gemini-helium") && inst.contains("gemini-4-neon") && inst.contains("REQUIRED") && inst.contains("spawn_subagent(title, prompt, provider, model, effort)") && inst.contains("reconfigure"), "missing runtime model awareness:\n{inst}");
    // 0. spawn_subagent rejects missing provider, model, or effort with an actionable error listing missing fields + live catalog.
    let err_all = hive.tool_inner("spawn_subagent", &json!({"title": "No Runtime", "prompt": "Work"}), p_aid, p_tid).unwrap_err();
    assert!(err_all.contains("provider") && err_all.contains("model") && err_all.contains("effort") && err_all.contains("antigravity:") && err_all.contains("gemini-helium"), "unexpected missing-all err: {err_all}");
    let err_prov = hive.tool_inner("spawn_subagent", &json!({"title": "No Prov", "prompt": "Work", "model": "gemini-helium", "effort": "low"}), p_aid, p_tid).unwrap_err();
    assert!(err_prov.contains("missing: provider") && err_prov.contains("gemini-helium"), "unexpected missing-provider err: {err_prov}");
    let err_mod = hive.tool_inner("spawn_subagent", &json!({"title": "No Mod", "prompt": "Work", "provider": "antigravity", "effort": "low"}), p_aid, p_tid).unwrap_err();
    assert!(err_mod.contains("missing: model") && err_mod.contains("gemini-4-neon"), "unexpected missing-model err: {err_mod}");
    let err_eff = hive.tool_inner("spawn_subagent", &json!({"title": "No Eff", "prompt": "Work", "provider": "antigravity", "model": "gemini-helium"}), p_aid, p_tid).unwrap_err();
    assert!(err_eff.contains("missing: effort") && err_eff.contains("low|medium|high"), "unexpected missing-effort err: {err_eff}");
    // 1. Subagent with fuzzy model shorthand + explicit provider & low effort resolves cleanly to gemini-helium / low.
    let sp_raw = hive.tool_inner("spawn_subagent", &json!({"title": "Club IG Fetch", "prompt": "Fetch club events", "provider": "antigravity", "model": "gemini-4-helium", "effort": "low"}), p_aid, p_tid).unwrap();
    let sp: Value = serde_json::from_str(&s(&sp_raw)).unwrap();
    let c1 = sp["task_id"].as_i64().unwrap();
    assert_eq!((sp["provider"].as_str(), sp["model"].as_str(), sp["effort"].as_str()), (Some("antigravity"), Some("gemini-helium"), Some("low")));
    let c1_row = hive.db.get("select provider, model, effort, agent_id from tasks where id=?", args!(c1)).unwrap();
    assert_eq!((s(&c1_row["provider"]).as_str(), s(&c1_row["model"]).as_str(), s(&c1_row["effort"]).as_str()), ("antigravity", "gemini-helium", "low"));
    // 2. Subagent with Antigravity display names normalizes to canonical family slugs with zero parentheses leakage.
    let sp2: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title": "Campus Jobs", "prompt": "Fetch jobs", "provider": "antigravity", "model": "Gemini Helium (Medium)", "effort": "medium"}), p_aid, p_tid).unwrap())).unwrap();
    let c2 = sp2["task_id"].as_i64().unwrap();
    assert_eq!((sp2["model"].as_str(), sp2["effort"].as_str()), (Some("gemini-helium"), Some("medium")));
    let c2_row = hive.db.get("select model, effort from tasks where id=?", args!(c2)).unwrap();
    assert_eq!((s(&c2_row["model"]).as_str(), s(&c2_row["effort"]).as_str()), ("gemini-helium", "medium"));
    let (agy_m, agy_e) = hive.resolve_worker_selection(&hive.engine, &s(&c2_row["model"]), &s(&c2_row["effort"])).unwrap();
    assert_eq!((agy_m.as_str(), agy_e.as_str(), super::agy_needs_effort_flag(&agy_m)), ("gemini-helium-medium", "medium", false));
    // 3. Subagent with explicit Neon XHigh display name normalizes cleanly to gemini-4-neon / xhigh.
    let sp3: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &json!({"title": "Deep Architecture", "prompt": "Design ontology", "provider": "antigravity", "model": "Gemini 4 Neon (XHigh)", "effort": "xhigh"}), p_aid, p_tid).unwrap())).unwrap();
    let c3 = sp3["task_id"].as_i64().unwrap();
    assert_eq!((sp3["model"].as_str(), sp3["effort"].as_str()), (Some("gemini-4-neon"), Some("xhigh")));
    // 3b. launch_agent with Antigravity display name & omitted effort normalizes to canonical family + inline effort (never inherits parent's xhigh or leaks parens).
    let la: Value = serde_json::from_str(&s(&hive.tool_inner("launch_agent", &json!({"title": "Standalone Helium", "prompt": "Fetch feed", "model": "Gemini Helium (Medium)"}), p_aid, p_tid).unwrap())).unwrap();
    let la_tid = la["task_id"].as_i64().unwrap();
    let la_row = hive.db.get("select provider, model, effort from tasks where id=?", args!(la_tid)).unwrap();
    assert_eq!((s(&la_row["provider"]).as_str(), s(&la_row["model"]).as_str(), s(&la_row["effort"]).as_str()), ("antigravity", "gemini-helium", "medium"));
    let la2: Value = serde_json::from_str(&s(&hive.tool_inner("launch_agent", &json!({"title": "Standalone Carbon", "prompt": "Analyze", "model": "Gemini Carbon (High)"}), p_aid, p_tid).unwrap())).unwrap();
    let la2_row = hive.db.get("select model, effort from tasks where id=?", args!(la2["task_id"].as_i64().unwrap())).unwrap();
    assert_eq!((s(&la2_row["model"]).as_str(), s(&la2_row["effort"]).as_str()), ("gemini-4-carbon", "high"));
    // 4. Live reconfigure via handoff(action='reconfigure') switches a working subagent's model/effort immediately without leaking display names.
    hive.db.run("update tasks set status='working' where id=?", args!(c3));
    let rec: Value = serde_json::from_str(&s(&hive.tool_inner("handoff", &json!({"action": "reconfigure", "task": c3, "model": "Gemini Helium (Medium)", "effort": "low"}), p_aid, p_tid).unwrap())).unwrap();
    assert_eq!((rec["ok"].as_bool(), rec["model"].as_str(), rec["effort"].as_str(), rec["resumed"].as_bool()), (Some(true), Some("gemini-helium"), Some("low"), Some(true)));
    let c3_after = hive.db.get("select model, effort from tasks where id=?", args!(c3)).unwrap();
    assert_eq!((s(&c3_after["model"]).as_str(), s(&c3_after["effort"]).as_str()), ("gemini-helium", "low"));
    // 5. Subagent internal checklist items must not duplicate as extra subagents in GET /api/tasks/:id.
    let c1_req = hive.db.get("select request_id from tasks where id=?", args!(c1)).unwrap()["request_id"].as_i64().unwrap();
    let c1_aid = c1_row["agent_id"].as_i64().unwrap();
    hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'campus-hub','Internal subagent checklist item','q','[]','normal','working',?,'checklist',?,?)", args!(c1_req, c1_aid, now(), now()));
    let tok = "s".repeat(48);
    hive.db.run("insert into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), now()));
    let mut hdrs = std::collections::HashMap::new();
    hdrs.insert("authorization".into(), format!("Bearer {tok}"));
    let detail: Value = serde_json::from_slice(&crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: format!("/api/tasks/{p_tid}"), query: Default::default(), headers: hdrs, body: vec![], peer: "127.0.0.1:1".into() }).body).unwrap();
    let subs = detail["subagents"].as_array().unwrap();
    assert_eq!(subs.len(), 3, "expected 3 real subagents without checklist duplicates, got: {subs:?}");
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn evidence_isolation_policy_gate_non_poisoning_stale_prompt_and_add_tasks_dedup() {
    let state = std::env::temp_dir().join(format!("hive-splitbrain-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), "http://127.0.0.1:8790".into());
    let ts = now();
    let rid = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','use vector deformer cuz you said it''s much better',?,'direct','')",
        args!(ts, json!({"folder": state.to_string_lossy(), "project": "sinosphere-sans"}).to_string()),
    );
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','antigravity:sino-1','working',?,?)", args!(ts, ts));
    let root_tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'sinosphere-sans','Vector deformer','use vector deformer cuz you said it''s much better','[\"vm\",\"mac\"]','normal','working',?,'direct',?,?)",
        args!(rid, aid, ts, ts),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid));

    // 1. Policy-gate errors (`Hive task tracker: call add_tasks FIRST`) must NEVER poison `last_failed`,
    //    and `add_tasks` clears both `needs_add_task` and any task-tracker `last_failed`.
    hive.with_evidence_mut(aid, |ev| ev.needs_add_task = Some("is this session now in the cloud vm???".into()));
    let (ok_blk, err_blk, _) = hive.run_tool("mac_shell", &json!({"command": "echo hi", "timeout": 5}), aid, root_tid);
    assert!(!ok_blk && err_blk.contains("Hive task tracker: call `add_tasks` FIRST"), "got: {err_blk}");
    assert!(hive.current_evidence(aid).last_failed.is_none(), "policy-gate rejection must never poison last_failed");
    // Even if a task-tracker message somehow landed in last_failed, add_tasks cleans it while preserving real errors.
    hive.log(aid, root_tid, rid, "owner", "how can i test this out? Also build parser and preview UI together.");
    hive.with_evidence_mut(aid, |ev| ev.last_failed = Some("mac_shell: Hive task tracker: call `add_tasks` FIRST".into()));
    let add1_raw = hive.tool_inner("add_tasks", &json!({"title": "Explain how to test sinosphere-sans", "quote": "how can i test this out?", "estimated_mins": 5}), aid, root_tid).unwrap();
    let add1: Value = serde_json::from_str(&s(&add1_raw)).unwrap();
    let ck1 = add1["tasks"][0]["id"].as_i64().unwrap();
    assert!(hive.current_evidence(aid).needs_add_task.is_none() && hive.current_evidence(aid).last_failed.is_none());

    // 2. Per-runner & per-epoch TurnEvidence isolation: failure on runner A never bleeds to runner B.
    hive.record_evidence(aid, false, "mac_shell", Some("mac_shell: real failure".into()));
    assert_eq!(hive.current_evidence(aid).last_failed.as_deref(), Some("mac_shell: real failure"));
    let old_ep = hive.runner_epoch(aid);
    // Switching runner owner (worker -> external) isolates evidence immediately even before epoch bump.
    hive.db.run("update agents set role='external', kind='claude' where id=?", args!(aid));
    assert!(hive.current_evidence(aid).last_failed.is_none(), "native worker failure must not bleed into external runner");
    // Restoring worker + bumping epoch also cleanly resets evidence and drops stale-epoch writes.
    hive.db.run("update agents set role='worker', kind='agy' where id=?", args!(aid));
    let new_ep = hive.bump_runner_epoch(aid);
    assert!(new_ep > old_ep && hive.current_evidence(aid).last_failed.is_none());
    hive.record_evidence_for_epoch(aid, old_ep, false, "mac_shell", Some("mac_shell: stale epoch failure".into()));
    assert!(hive.current_evidence(aid).last_failed.is_none(), "stale epoch record_evidence_for_epoch must be ignored");

    // 3. runner.rs resolve_needs_add_task_prompt: NEVER resurrects ancient task["quote"] after transfer_to_hive or thread rollover!
    let fresh_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Build glyph preview tool','{}','direct','')", args!(ts));
    let fresh_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Fresh','working',?,?)", args!(ts, ts));
    let fresh_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'sinosphere-sans','Glyph preview','Build glyph preview tool','[\"vm\"]','normal','working',?,'direct',?,?)", args!(fresh_rid, fresh_aid, ts, ts));
    let fresh_task = hive.db.get("select * from tasks where id=?", args!(fresh_tid)).unwrap();
    let fresh_req = hive.db.get("select context, text from requests where id=?", args!(fresh_rid)).unwrap();
    // Genuine brand-new initial run still picks up task["quote"].
    assert_eq!(
        hive.resolve_needs_add_task_prompt(fresh_aid, &fresh_task, &fresh_req, &json!({}), true, "Start on your task now."),
        Some("Build glyph preview tool".into())
    );
    // After transfer_to_hive (fresh=true because thread=NULL, transferred_at > 0): MUST use current follow-up text, NEVER ancient quote!
    let root_task = hive.db.get("select * from tasks where id=?", args!(root_tid)).unwrap();
    let root_req = hive.db.get("select context, text from requests where id=?", args!(rid)).unwrap();
    assert_eq!(
        hive.resolve_needs_add_task_prompt(aid, &root_task, &root_req, &json!({"transferred_at": ts}), true, "Message from owner: is this session now in the cloud vm???"),
        Some("is this session now in the cloud vm???".into()),
        "follow-up after transfer_to_hive must use current owner text, never ancient task quote"
    );
    // Trivial follow-up or transfer resume prompt must return None (never resurrect ancient quote).
    assert_eq!(hive.resolve_needs_add_task_prompt(aid, &root_task, &root_req, &json!({"transferred_at": ts}), true, "Message from owner: ok"), None);
    assert_eq!(hive.resolve_needs_add_task_prompt(aid, &root_task, &root_req, &json!({"transferred_at": ts}), true, "Session transferred cleanly into Hive. Review the handoff context and continue open tasks."), None);
    // Thread rollover (fresh && !rollover == false): follow-up uses follow-up; rollover system prompt never resurrects initial quote.
    assert_eq!(
        hive.resolve_needs_add_task_prompt(fresh_aid, &fresh_task, &fresh_req, &json!({}), false, "Message from owner: please verify the export font now"),
        Some("please verify the export font now".into())
    );
    assert_eq!(hive.resolve_needs_add_task_prompt(fresh_aid, &fresh_task, &fresh_req, &json!({}), false, "Context rolled over cleanly to a fresh thread."), None);
    // Prior agent/done log entry blocks stale quote fallback even if transferred_at == 0.
    hive.log(fresh_aid, fresh_tid, 0, "agent", "Initial response complete.");
    assert_eq!(hive.resolve_needs_add_task_prompt(fresh_aid, &fresh_task, &fresh_req, &json!({}), true, "Continue working."), None);

    // 4. Duplicate add_tasks dedup (native checklist + external POST /api/tasks), while preserving multi-task batches!
    // Exact/punctuated title duplicate returns existing ck1 idempotently.
    let dup_title: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "explain how to test sinosphere-sans!", "quote": "different note", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap();
    assert_eq!((dup_title["tasks"][0]["id"].as_i64(), dup_title["tasks"][0]["deduplicated"].as_bool()), (Some(ck1), Some(true)));
    // Paraphrased title with identical recent substantive quote returns existing ck1 idempotently.
    let dup_quote: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Answer testing instructions", "quote": "how can i test this out?", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap();
    assert_eq!((dup_quote["tasks"][0]["id"].as_i64(), dup_quote["tasks"][0]["deduplicated"].as_bool()), (Some(ck1), Some(true)));
    assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist'", args!(aid)).unwrap()["n"].as_i64(), Some(1));
    // Single multi-task batch sharing one owner quote still creates ALL distinct subtasks cleanly.
    let batch: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Implement backend parser", "quote": "Build parser and preview UI together", "estimated_mins": 10},
        {"title": "Implement preview UI", "quote": "Build parser and preview UI together", "estimated_mins": 10}
    ]}), aid, root_tid).unwrap())).unwrap();
    assert_ne!(batch["tasks"][0]["id"], batch["tasks"][1]["id"]);
    assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=? and mode='checklist'", args!(aid)).unwrap()["n"].as_i64(), Some(3));
    // External try_add_task dedups rapid duplicate title/quote on the same external session.
    let e1 = hive.try_add_task(0, &json!({"title": "Inspect build errors", "quote": "why is the build failing on mac?", "mode": "external", "agent": "antigravity:dedup-ext"})).unwrap();
    let e2 = hive.try_add_task(0, &json!({"title": "Investigate build failure", "quote": "why is the build failing on mac?", "mode": "external", "agent": "antigravity:dedup-ext"})).unwrap();
    let e3 = hive.try_add_task(0, &json!({"title": "inspect build errors!", "quote": "other", "mode": "external", "agent": "antigravity:dedup-ext"})).unwrap();
    assert_eq!((e1, e2, e3), (e1, e1, e1), "rapid duplicate external add_tasks must return existing task idempotently");
    let ext_aid = hive.db.get("select agent_id from tasks where id=?", args!(e1)).unwrap()["agent_id"].as_i64().unwrap();
    assert_eq!(hive.db.get("select count(*) as n from tasks where agent_id=?", args!(ext_aid)).unwrap()["n"].as_i64(), Some(1));

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn owner_prompt_task_grounding_and_subagent_exemption() {
    let hive = make_test_hive();
    let ts = now();
    let rid = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Fix login timeout and update dark-mode sidebar','{}','direct','')",
        args!(ts),
    );
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Lead','working',?,?)", args!(ts, ts));
    let root_tid = hive.db.run(
        "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Fix login & sidebar','Fix login timeout and update dark-mode sidebar','[\"vm\"]','normal','working',?,'direct',?,?)",
        args!(rid, aid, ts, ts),
    );
    hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid));

    // 1. Empty or missing quote is rejected.
    let err_empty = hive.tool_inner("add_tasks", &json!({"title": "Fix login timeout", "estimated_mins": 5}), aid, root_tid).unwrap_err();
    assert!(err_empty.contains("requires a non-empty verbatim `quote`"), "got: {err_empty}");

    // 2. Fabricated agent phase quote unrelated to any owner prompt is rejected.
    let err_fab = hive.tool_inner("add_tasks", &json!({"title": "Phase 1 benchmark sweep", "quote": "Run synthetic telemetry wave across staging pods", "estimated_mins": 10}), aid, root_tid).unwrap_err();
    assert!(err_fab.contains("not grounded in any owner prompt") && err_fab.contains("spawn_subagent"), "got: {err_fab}");

    // 3. Verbatim short substring (>= 2 words) and >= 45% content-word overlap pass cleanly.
    let ok1: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Fix login timeout", "quote": "login timeout", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap();
    let ok2: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Update dark-mode sidebar", "quote": "update dark-mode sidebar styling", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap();
    let t1 = ok1["tasks"][0]["id"].as_i64().unwrap();
    let t2 = ok2["tasks"][0]["id"].as_i64().unwrap();
    assert!(t1 > 0 && t2 > 0);

    // 4. assignee='owner' follow-up passes with non-empty quote, and grounded replaces passes.
    assert!(hive.tool_inner("add_tasks", &json!({"title": "Provide OAuth secret", "quote": "Need OAuth client secret for staging login", "assignee": "owner", "estimated_mins": 5}), aid, root_tid).is_ok());
    assert!(hive.tool_inner("add_tasks", &json!({"title": "Fix login timeout cleanly", "quote": "Fix login timeout", "replaces": t1, "estimated_mins": 5}), aid, root_tid).is_ok());

    // 5. Exploding one owner prompt into 3+ checklist tasks cloning the exact same quote is rejected!
    hive.log(aid, root_tid, rid, "owner", "Refactor billing webhook retries");
    let err_explode = hive.tool_inner("add_tasks", &json!({"tasks": [
        {"title": "Wave 1: inspect webhook", "quote": "Refactor billing webhook retries", "estimated_mins": 5},
        {"title": "Wave 2: rewrite retry loop", "quote": "Refactor billing webhook retries", "estimated_mins": 10},
        {"title": "Wave 3: verify webhook tests", "quote": "Refactor billing webhook retries", "estimated_mins": 5}
    ]}), aid, root_tid).unwrap_err();
    assert!(err_explode.contains("cloning the exact same quote") && err_explode.contains("spawn_subagent"), "got: {err_explode}");

    // 6. Subagents (role='subagent', parent_task_id>0, or mode='subagent') NEVER get needs_add_task set!
    let sub_rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'direct','','Inspect shader pipeline',?,'direct','')", args!(ts, json!({"parent_task_id": root_tid}).to_string()));
    let sub_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Shader Sub','working',?,?)", args!(ts, ts));
    let sub_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Shader Sub','Inspect shader pipeline','[\"vm\"]','normal','working',?,'direct',?,?)", args!(sub_rid, sub_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(sub_tid, sub_aid));
    let sub_task = hive.db.get("select * from tasks where id=?", args!(sub_tid)).unwrap();
    let sub_req = hive.db.get("select context, text from requests where id=?", args!(sub_rid)).unwrap();
    assert_eq!(hive.resolve_needs_add_task_prompt(sub_aid, &sub_task, &sub_req, &json!({"parent_task_id": root_tid}), true, "Start on your task now."), None);
    assert_eq!(hive.resolve_needs_add_task_prompt(sub_aid, &sub_task, &sub_req, &json!({}), true, "Message from owner: also check GPU memory"), None);
    assert!(hive.instructions(&sub_task).contains("ALREADY IS a single tracked task in the Subagents tab"));
    let root_row = hive.db.get("select * from tasks where id=?", args!(root_tid)).unwrap();
    assert!(hive.instructions(&root_row).contains("1:1 owner-prompt grounding"));
    assert!(super::runner::WORKER_TASK_GROUNDING_NOTE.contains("1:1"));
}

#[test]
fn handoff_task_node_cascades_to_subagents_and_new_subagents_inherit_vm_target() {
    let hive = make_test_hive();
    let ts = now();
    let p_rid = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Build backend',?,'direct','')",
        args!(ts, json!({"folder": "/Users/you/mac-only-proj", "project": "demo", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
    );
    let p_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Lead','working',?,?)", args!(ts, ts));
    let p_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Lead','Build backend','[\"mac\"]','normal','working',?,'direct',?,?)", args!(p_rid, p_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(p_tid, p_aid));

    let c1_rid = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Child 1',?,'direct','')",
        args!(ts, json!({"parent_task_id": p_tid, "folder": "/Users/you/mac-only-proj", "project": "demo", "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
    );
    let c1_aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent','Child 1','working',?,?)", args!(ts, ts));
    let c1_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Child 1','Child 1','[\"mac\"]','normal','working',?,'direct',?,?)", args!(c1_rid, c1_aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(c1_tid, c1_aid));

    // Done child must NOT be touched.
    let c_done_rid = hive.db.run(
        "insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Done child',?,'direct','')",
        args!(ts, json!({"parent_task_id": p_tid, "execution_target": "mac", "edit_on_device": "mac"}).to_string()),
    );
    let _c_done_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Done child','Done child','[\"mac\"]','normal','done',0,'direct',?,?)", args!(c_done_rid, ts, ts));

    // 1. handoff_task_node("vm") cascades to non-done child subagents and returns subagents_moved=1.
    let res_vm = hive.handoff_task_node(p_tid, "vm", "Move to Cloud").unwrap();
    assert_eq!(res_vm["subagents_moved"].as_i64(), Some(1), "got: {res_vm}");
    let ctx_of = |rid: i64| serde_json::from_str::<Value>(&s(&hive.db.get("select context from requests where id=?", args!(rid)).unwrap()["context"])).unwrap();
    assert_eq!((ctx_of(p_rid)["execution_target"].as_str(), ctx_of(p_rid)["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert_eq!((ctx_of(c1_rid)["execution_target"].as_str(), ctx_of(c1_rid)["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert_eq!(ctx_of(c_done_rid)["execution_target"].as_str(), Some("mac"));
    assert!(list(&hive.db.get("select nodes from tasks where id=?", args!(c1_tid)).unwrap()["nodes"]).iter().any(|n| n == "vm"));

    // 2. Spawning a NEW subagent under a Cloud VM parent inherits execution_target="vm", edit_on_device="", and "vm" in nodes!
    let spawned = hive.start_direct_session(&json!({"title": "New Cloud Sub", "prompt": "Run tests on VM", "parent_task": p_tid, "node": "mac"})).unwrap();
    let new_tid = spawned["id"].as_i64().unwrap();
    let new_rid = spawned["request_id"].as_i64().unwrap();
    let new_ctx = ctx_of(new_rid);
    assert_eq!((new_ctx["execution_target"].as_str(), new_ctx["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert!(list(&hive.db.get("select nodes from tasks where id=?", args!(new_tid)).unwrap()["nodes"]).iter().any(|n| n == "vm"));

    // 3. handoff_task_node("mac") cascades back to both non-done children (c1_tid + new_tid).
    let res_mac = hive.handoff_task_node(p_tid, "mac", "Back to Mac").unwrap();
    assert_eq!(res_mac["subagents_moved"].as_i64(), Some(2), "got: {res_mac}");
    assert_eq!((ctx_of(c1_rid)["execution_target"].as_str(), ctx_of(c1_rid)["edit_on_device"].as_str()), (Some("mac"), Some("mac")));
    assert_eq!((ctx_of(new_rid)["execution_target"].as_str(), ctx_of(new_rid)["edit_on_device"].as_str()), (Some("mac"), Some("mac")));
}

#[test]
fn server_end_tasks_auto_uploads_local_outcome_images_and_preserves_remote_paths() {
    let state = std::env::temp_dir().join(format!("hive-img-auto-{}", now()));
    std::fs::create_dir_all(state.join("work")).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
    let ts = now();
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'vm','','Render visual proof',?,'direct','')", args!(ts, json!({"folder": state.to_string_lossy()}).to_string()));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Visual','working',?,?)", args!(ts, ts));
    let root_tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'hive','Visual','Render visual proof','[\"vm\"]','normal','working',?,'direct',?,?)", args!(rid, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid));

    let img1 = state.join("work").join("shot_abs.png");
    let img2 = state.join("work").join("shot uri.png");
    let png1: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR-1";
    let png2: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR-2";
    std::fs::write(&img1, png1).unwrap();
    std::fs::write(&img2, png2).unwrap();

    // 1. Direct helper preserves non-existent remote paths and code-fenced examples, while uploading existing local files.
    let sample = format!(
        "![Abs]({})\n![Uri](file://{})\n![Remote](file:///Users/owner/Desktop/mac-only.png)\n`![Code]({})`",
        img1.display(),
        img2.to_string_lossy().replace(' ', "%20"),
        img1.display()
    );
    let rewritten = hive.auto_upload_outcome_images(&sample, &state.to_string_lossy());
    assert!(rewritten.contains("![Abs](/api/files/"), "abs path must be uploaded: {rewritten}");
    assert!(rewritten.contains("![Uri](/api/files/"), "file:// URI must be uploaded: {rewritten}");
    assert!(rewritten.contains("![Remote](file:///Users/owner/Desktop/mac-only.png)"), "non-local path must be preserved: {rewritten}");
    assert!(rewritten.contains(&format!("`![Code]({})`", img1.display())), "inline code must not be rewritten: {rewritten}");

    // 2. end_tasks auto-uploads existing local /abs/path.png and file:///abs/path.png images cleanly!
    let add_res: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"title": "Render visual proof", "quote": "Render visual proof", "estimated_mins": 5}), aid, root_tid).unwrap())).unwrap();
    let ck_id = add_res["tasks"][0]["id"].as_i64().unwrap();
    let outcome_in = format!(
        "Rendered both screenshots.\n\n![Abs]({})\n![Uri](file://{})",
        img1.display(),
        img2.to_string_lossy().replace(' ', "%20")
    );
    hive.tool_inner("end_tasks", &json!({"task": ck_id, "done": true, "outcome": outcome_in}), aid, root_tid).unwrap();
    let saved_out = s(&hive.db.get("select outcome from tasks where id=?", args!(ck_id)).unwrap()["outcome"]);
    assert!(!saved_out.contains(&img1.to_string_lossy().to_string()) && !saved_out.contains("file://"), "local paths must be rewritten to /api/files/<id>: {saved_out}");
    assert_eq!(saved_out.matches("/api/files/").count(), 2, "expected 2 uploaded /api/files/<id> refs: {saved_out}");
    let uploaded_files = hive.db.all("select id, name from files order by id desc limit 2", &[]);
    assert_eq!(uploaded_files.len(), 2);

    std::fs::remove_dir_all(state).ok();
}

#[test]
fn task_followup_clarification_short_question_and_done_false_gates() {
    use super::gates::{extract_owner_prompt_body, extract_substantive_owner_prompt as ex, gate_completion, is_owner_followup_turn};
    for msg in ["Message from owner about task #3863: update on training???", "From owner about task #3863: status?", "[Relevant owner rules for this follow-up:\n- R1 Keep concise\n]\n\nMessage from owner about task #3538: status?"] {
        assert!(is_owner_followup_turn(msg) && ex(msg, true).is_some(), "must detect: {msg}");
    }
    assert!(!is_owner_followup_turn("Message from orchestrator: Check-in"));
    for (inp, req, exp) in [
        ("Message from owner about task #3863: update on training???", true, Some("update on training???")),
        ("From owner about task #3863: status?", true, Some("status?")),
        ("Clarification selected: Approve & build", false, None), ("Clarification selected: continue", false, None),
        ("Clarification selected: Option 1 — Detail", false, None), ("Clarification selected: Option 2\nAdditional owner note: ok", false, None),
        ("Clarification selected: Option 2\nAdditional owner note:   ", false, None),
        ("Message from owner about task #12: Clarification selected: Approve & build", true, None),
        ("Message from owner about task #3863: Clarification selected: continue, wtf? what's the progress of training???", true, Some("continue, wtf? what's the progress of training???")),
        ("Clarification selected: Option 2\nAdditional owner note: why did step 40 fail?", false, Some("why did step 40 fail?")),
        ("Clarification selected: Option 2\nAdditional owner note: also verify dark mode layout", false, Some("also verify dark mode layout")),
        ("Clarification selected: Option 2\nAdditional owner note: update?", false, Some("update?")),
        ("Message from owner: update?", true, Some("update?")), ("Message from owner: status?", true, Some("status?")), ("Message from owner: why?", true, Some("why?")),
        ("Message from owner: progress?", true, Some("progress?")), ("Message from owner: hello???", true, Some("hello???")),
        ("Message from owner: ok", true, None), ("Message from owner: yes", true, None), ("Message from owner: thanks", true, None),
        ("Message from owner: continue", true, None), ("Message from owner: ?", true, None), ("Message from owner: ???", true, None), ("Message from owner: a?", true, None),
        ("Message from owner about task #3863: > Follow up on “Training run”\n\nupdate?", true, Some("update?")),
        ("> Follow up on \"Propose names...\" let's name it GammaScript", false, Some("let's name it GammaScript")), ("> Follow up on “X”\n\nok", false, None),
    ] { assert_eq!(ex(inp, req).as_deref(), exp, "{inp}"); }
    assert_eq!(extract_owner_prompt_body("Message from owner about task #3863: > Follow up on “X”\n\nupdate?").as_deref(), Some("update?"));

    let (hive, ts) = (make_test_hive(), now());
    let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','','Train model on Colab','{}','direct','')", args!(ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Trainer','working',?,?)", args!(ts, ts));
    let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Train model','Train model on Colab','[\"vm\"]','normal','working',?,'direct',?,?)", args!(rid, aid, ts, ts));
    let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Colab run','Run training','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(rid, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root, aid));
    hive.db.run("insert into log(agent_id,task_id,request_id,at,who,text) values(0,?,0,?,'owner',?)", args!(ck, ts, "Clarification selected: Option 1\nAdditional owner note: > Follow up on “Colab”\n\nupdate?"));
    hive.with_evidence_mut(aid, |ev| ev.needs_add_task = Some("update?".into()));
    assert!(serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title": "Report training update", "quote": "update?"}), aid, root).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap() > 0);
    assert!(hive.current_evidence(aid).needs_add_task.is_none());

    let ev_new = super::TurnEvidence { needs_add_task: Some("what is the status?".into()), ..Default::default() };
    assert!(gate_completion(&json!({"done": false, "options": [{"label": "A"}]}), &ev_new).is_none() && gate_completion(&json!({"done": false, "handled_by_ask_owner": true, "why": "w", "need": "n"}), &ev_new).is_none());
    assert_eq!((gate_completion(&json!({"done": false, "why": "Colab 503", "need": "Retry later"}), &ev_new).unwrap().0, gate_completion(&json!({"done": false, "already_paused_checklist": ck, "options": [{"label": "Retry"}]}), &ev_new).unwrap().0), ("done:false untracked prompt", "done:false untracked prompt"));
    hive.with_evidence_mut(aid, |ev| ev.needs_add_task = Some("update on training???".into()));
    hive.db.run("update tasks set status='needs', updated=? where id=?", args!(ts + 10, ck));
    hive.last.lock().unwrap().insert(aid, json!({"done": false, "already_paused_checklist": ck, "why": "Colab 503", "need": "Retry", "options": [{"label": "Retry"}]}).to_string());
    hive.after_turn(aid, root, "completed", None);
    assert!(hive.db.get("select 1 from log where agent_id=? and who='gate' and text='done:false untracked prompt'", args!(aid)).is_some());
    let (root_row, req_row) = (hive.db.get("select * from tasks where id=?", args!(root)).unwrap(), hive.db.get("select context, text from requests where id=?", args!(rid)).unwrap());
    assert_eq!((hive.resolve_needs_add_task_prompt(aid, &root_row, &req_row, &json!({}), false, "Message from owner about task #3863: update on training???"), hive.resolve_needs_add_task_prompt(aid, &root_row, &req_row, &json!({}), false, "Message from owner about task #3863: Clarification selected: Approve & build")), (Some("update on training???".into()), None));
}

#[test]
fn vitals_gated_mac_compute_offload_respects_eligibility_and_explicit_targets() {
    let state = std::env::temp_dir().join(format!("hive-mac-offload-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let parent = hive.start_direct_session(&json!({"prompt": "Lead coordinator", "project": "hive"})).unwrap();
    let p_tid = parent["id"].as_i64().unwrap();
    let p_aid = hive.db.get("select agent_id from tasks where id=?", args!(p_tid)).unwrap()["agent_id"].as_i64().unwrap();
    let ctx_of = |tid: i64| serde_json::from_str::<Value>(&s(&hive.db.get("select r.context from tasks t join requests r on r.id=t.request_id where t.id=?", args!(tid)).unwrap()["context"])).unwrap();
    let nodes_of = |tid: i64| list(&hive.db.get("select nodes from tasks where id=?", args!(tid)).unwrap()["nodes"]);
    let mac_meta = |power: &str, disk_gb: f64, load1: f64| json!({"power": power, "vitals": {"disk_free_gb": disk_gb, "disk_total_gb": 512.0, "ram_avail_gb": 14.0, "ram_total_gb": 32.0, "cpu_cores": 8, "load1": load1, "battery_pct": 95, "power_source": "AC Power", "clamshell_closed": false, "heavy_jobs_total": 0}}).to_string();
    let spawn = |extra: Value| -> (i64, Value) {
        let mut a = json!({"title": "Build crate", "prompt": "Run cargo test -p hive-server", "provider": "codex", "model": "gpt-6.1-sol", "effort": "high"});
        for (k, v) in extra.as_object().unwrap() { a[k] = v.clone(); }
        let r: Value = serde_json::from_str(&s(&hive.tool_inner("spawn_subagent", &a, p_aid, p_tid).unwrap())).unwrap();
        (r["task_id"].as_i64().unwrap(), r)
    };

    // 1. Offline / absent Mac -> execution_target="auto" stays on Cloud VM.
    let (t_off, r_off) = spawn(json!({"execution_target": "auto"}));
    assert_eq!((r_off["execution_target"].as_str(), ctx_of(t_off)["execution_target"].as_str(), ctx_of(t_off)["edit_on_device"].as_str()), (Some("vm"), Some("vm"), Some("")));

    // 2. Awake & healthy Mac -> execution_target="auto" AND omitted-target compute-heavy tasks route to Mac with auto_failover=true.
    hive.db.run("insert into nodes(id, kind, name, seen, version, meta) values('mac-1','mac','Dev MacBook',?,'1.0',?)", args!(now(), mac_meta("awake", 120.0, 1.6)));
    let _ = hive.refresh_vitals();
    let (t_auto, r_auto) = spawn(json!({"execution_target": "auto"}));
    assert_eq!((r_auto["execution_target"].as_str(), r_auto["auto_failover"].as_bool()), (Some("mac"), Some(true)));
    let c_auto = ctx_of(t_auto);
    assert_eq!((c_auto["execution_target"].as_str(), c_auto["edit_on_device"].as_str(), c_auto["auto_failover"].as_bool()), (Some("mac"), Some("mac"), Some(true)));
    assert!(nodes_of(t_auto).iter().any(|n| n == "mac"));
    let (t_omitted, _) = spawn(json!({"title": "Verify build", "prompt": "Inspect module", "verify_cmd": "cargo clippy"}));
    let c_om = ctx_of(t_omitted);
    assert_eq!((c_om["execution_target"].as_str(), c_om["edit_on_device"].as_str(), c_om["auto_failover"].as_bool()), (Some("mac"), Some("mac"), Some(true)));

    // 3. Explicit execution_target="vm" is NEVER overridden to Mac even when compute-heavy + Mac eligible.
    let (t_vm, r_vm) = spawn(json!({"execution_target": "vm"}));
    assert_eq!((r_vm["execution_target"].as_str(), ctx_of(t_vm)["execution_target"].as_str(), ctx_of(t_vm)["edit_on_device"].as_str()), (Some("vm"), Some("vm"), Some("")));

    // 4. Lightweight task with omitted execution_target does NOT offload to Mac.
    let (t_light, _) = spawn(json!({"title": "Check notes", "prompt": "Summarize README links"}));
    assert_eq!(ctx_of(t_light)["edit_on_device"].as_str(), Some(""));

    // 5. Sleeping, hot (high CPU load), low-disk, or stale-offline Mac keeps execution_target="auto" on Cloud VM.
    for (lbl, pw, df, l1, seen) in [("sleeping", "sleeping", 120.0, 1.6, now()), ("hot", "awake", 120.0, 16.0, now()), ("low_disk", "awake", 14.0, 1.6, now()), ("offline", "awake", 120.0, 1.6, now() - 180_000)] {
        hive.db.run("update nodes set seen=?, meta=? where id='mac-1'", args!(seen, mac_meta(pw, df, l1)));
        let _ = hive.refresh_vitals();
        let (tid, _) = spawn(json!({"execution_target": "auto"}));
        let c = ctx_of(tid);
        assert_eq!((c["execution_target"].as_str(), c["edit_on_device"].as_str()), (Some("vm"), Some("")), "{lbl} should stay on vm: {c}");
    }
    // Explicit execution_target="mac" with auto_failover=false is NEVER overridden even when Mac is offline.
    let (t_pin, _) = spawn(json!({"execution_target": "mac", "auto_failover": false}));
    let c_pin = ctx_of(t_pin);
    assert_eq!((c_pin["execution_target"].as_str(), c_pin["edit_on_device"].as_str(), c_pin["auto_failover"].as_bool()), (Some("mac"), Some("mac"), Some(false)));
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn periodic_tick_fails_over_auto_failover_mac_tasks_and_preserves_pinned_tasks() {
    let state = std::env::temp_dir().join(format!("hive-mac-failover-tick-{}", now()));
    std::fs::create_dir_all(&state).unwrap();
    let hive = Hive::new(Db::open(":memory:"), state.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = now();
    let mac_meta = |power: &str, disk_gb: f64| json!({"power": power, "vitals": {"disk_free_gb": disk_gb, "disk_total_gb": 512.0, "ram_avail_gb": 14.0, "ram_total_gb": 32.0, "cpu_cores": 8, "load1": 1.2, "battery_pct": 95, "power_source": "AC Power", "clamshell_closed": false, "heavy_jobs_total": 0}}).to_string();
    hive.db.run("insert into nodes(id, kind, name, seen, version, meta) values('mac-1','mac','Dev MacBook',?,'1.0',?)", args!(ts, mac_meta("awake", 120.0)));
    let _ = hive.refresh_vitals();

    let mk = |title: &str, status: &str, mode: &str, ctx: Value| -> (i64, i64) {
        let rid = hive.db.run("insert into requests(at,node,agent,text,context,status,reply) values(?,'mac','',?,?,'direct','')", args!(ts, title, ctx.to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker',?,'working',?,?)", args!(title, ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo',?,?,?,'normal',?,?,?, ?,?)", args!(rid, title, title, "[\"mac\"]", status, aid, mode, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        (tid, rid)
    };
    let (t_auto_work, r_auto_work) = mk("Auto work", "working", "direct", json!({"execution_target": "mac", "edit_on_device": "mac", "auto_failover": true}));
    let (t_auto_q, r_auto_q) = mk("Auto queued", "queued", "direct", json!({"edit_on_device": "mac", "auto_failover": true}));
    let (t_pinned, r_pinned) = mk("Pinned Mac", "working", "direct", json!({"execution_target": "mac", "edit_on_device": "mac", "auto_failover": false}));
    let (t_ck, r_ck) = mk("Checklist", "working", "checklist", json!({"execution_target": "mac", "edit_on_device": "mac", "auto_failover": true}));
    let ctx_of = |rid: i64| serde_json::from_str::<Value>(&s(&hive.db.get("select context from requests where id=?", args!(rid)).unwrap()["context"])).unwrap();

    // 1. Healthy Mac -> tick() leaves all tasks on Mac.
    hive.tick();
    assert_eq!((ctx_of(r_auto_work)["execution_target"].as_str(), ctx_of(r_auto_q)["edit_on_device"].as_str(), ctx_of(r_pinned)["execution_target"].as_str()), (Some("mac"), Some("mac"), Some("mac")));

    // 2. Mac degrades (disk < 15GB) -> tick() fails over active non-checklist auto_failover=true tasks to VM while leaving auto_failover=false and checklist untouched.
    hive.db.run("update nodes set meta=? where id='mac-1'", args!(mac_meta("awake", 12.5)));
    let _ = hive.refresh_vitals();
    hive.tick();
    assert_eq!((ctx_of(r_auto_work)["execution_target"].as_str(), ctx_of(r_auto_work)["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert_eq!((ctx_of(r_auto_q)["execution_target"].as_str(), ctx_of(r_auto_q)["edit_on_device"].as_str()), (Some("vm"), Some("")));
    assert!(list(&hive.db.get("select nodes from tasks where id=?", args!(t_auto_work)).unwrap()["nodes"]).iter().any(|n| n == "vm"));
    assert!(hive.db.get("select 1 from log where task_id=? and text like '%Automatic vitals failover:%'", args!(t_auto_work)).is_some());
    assert_eq!((ctx_of(r_pinned)["execution_target"].as_str(), ctx_of(r_pinned)["edit_on_device"].as_str(), ctx_of(r_pinned)["auto_failover"].as_bool()), (Some("mac"), Some("mac"), Some(false)));
    assert_eq!(ctx_of(r_ck)["execution_target"].as_str(), Some("mac"));
    let _ = (t_pinned, t_ck, t_auto_q);
    std::fs::remove_dir_all(state).ok();
}
