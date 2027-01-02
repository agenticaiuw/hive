use super::coalesce::is_running_step_status;
use super::handler::{handle_project_timeline, handle_prompt_trace, TIMELINE_BUILD_COUNT};
use crate::api::s;
use crate::{args, db::Db, hive::{Engine, Hive}, http::Req};
use serde_json::{json, Value};
use std::collections::HashMap;

static TIMELINE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn system_recovery_messages_never_render_as_owner_and_timeline_cache_invalidates_on_bump() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-cache-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:tl-test','idle',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'cache-proj','Main Session','Initial owner prompt','[\"mac\"]','normal','working',?,'external',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('cache-proj','Cache Proj','active',?,?,?)", args!(aid, tid, ts));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','URGENT RECOVERY: session stalled, resume immediately')", args!(ts + 100, aid, tid));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','RECOVERY (timeout): restart worker loop')", args!(ts + 200, aid, tid));
    let post_msg = |body: Value| crate::api::handle(&hive, Req { method: "POST".into(), path: format!("/api/tasks/{tid}/message"), query: HashMap::new(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: serde_json::to_vec(&body).unwrap(), peer: "127.0.0.1".into() });
    assert_eq!(post_msg(json!({"text": "Automated recovery nudge", "sender": "system", "delivery": "desktop_ui"})).status, 200);
    assert_eq!(post_msg(json!({"text": "Hive watchdog heartbeat", "sender": "hive", "delivery": "desktop_ui"})).status, 200);
    assert_eq!(post_msg(json!({"text": "Real human prompt here", "delivery": "desktop_ui"})).status, 200);
    let get_tl = |inm: Option<&str>| { let mut h: HashMap<String, String> = [("authorization".into(), format!("Bearer {tok}"))].into(); if let Some(et) = inm { h.insert("if-none-match".into(), et.into()); } handle_project_timeline(&hive, "cache-proj", &Req { method: "GET".into(), path: "/api/projects/cache-proj/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: h, body: vec![], peer: "127.0.0.1".into() }) };
    let b0 = TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
    let r1 = get_tl(None);
    let b1 = TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!((r1.status, b1), (200, b0 + 1));
    let etag1 = r1.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).unwrap().1.clone();
    let owner_texts: Vec<String> = serde_json::from_slice::<Value>(&r1.body).unwrap()["prompts"].as_array().unwrap().iter().filter(|p| s(&p["who"]) == "owner").map(|p| s(&p["text"])).collect();
    assert!(owner_texts.iter().any(|t| t.contains("Real human prompt here")) && !owner_texts.iter().any(|t| t.contains("URGENT RECOVERY") || t.contains("RECOVERY (") || t.contains("Automated recovery") || t.contains("Hive watchdog")), "owner_texts={owner_texts:?}");
    let r2 = get_tl(None);
    assert_eq!((r2.status, TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst), r2.body == r1.body, get_tl(Some(&etag1)).status), (200, b1, true, 304));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Second real prompt after bump')", args!(ts + 5000, aid, tid));
    hive.bump();
    let r3 = get_tl(Some(&etag1));
    assert_eq!((r3.status, TIMELINE_BUILD_COUNT.load(std::sync::atomic::Ordering::SeqCst)), (200, b1 + 1));
    assert!(serde_json::from_slice::<Value>(&r3.body).unwrap()["prompts"].as_array().unwrap().iter().any(|p| s(&p["text"]).contains("Second real prompt after bump")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn derived_add_tasks_never_synthesize_fake_owner_prompts_and_attach_to_preceding_prompt() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-no-fake-you-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','DemoLead','working',?,?)", args!(ts, ts));
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Ship v2 onboarding flow',?,'direct','demo-onboard')", args!(ts - 1_800_000, json!({"project":"demo-onboard"}).to_string()));
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-onboard','Onboarding session','Ship v2 onboarding flow','[\"vm\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts - 1_800_000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_t, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-onboard','Demo Onboard','active',?,?,?)", args!(aid, root_t, ts));
    let t_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Add welcome modal','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, ts - 300_000, ts - 300_000));
    let t_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'demo-onboard','Wire analytics events','Add welcome modal; Wire analytics events','[\"vm\"]','normal','open',?,'checklist',?,?)", args!(aid, ts - 200_000, ts - 200_000));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Add welcome modal; Wire analytics events')", args!(ts - 299_000, aid, t_a));
    let res = handle_project_timeline(&hive, "demo-onboard", &Req { method: "GET".into(), path: "/api/projects/demo-onboard/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let prompts = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().clone();
    assert_eq!(prompts.len(), 1, "must not synthesize fake owner prompts from joined add_tasks titles: {prompts:?}");
    assert_eq!(s(&prompts[0]["text"]), "Ship v2 onboarding flow");
    let attached: Vec<i64> = prompts[0]["tasks"].as_array().unwrap().iter().filter_map(|t| t["id"].as_i64()).collect();
    assert!(attached.contains(&t_a) && attached.contains(&t_b), "derived tasks must attach under preceding real owner prompt: {attached:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn external_agent_handoff_renders_as_handoff_not_owner() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-ext-handoff-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','AlphaLead','working',?,?)", args!(ts, ts));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Alpha session','Real owner request','[\"mac\"]','normal','working',?,'direct',?,?)", args!(aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('alpha','Alpha','active',?,?,?)", args!(aid, tid, ts));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','External agent claude sends on the owner''s behalf: Message Hive task #42: Please verify staging build')", args!(ts + 1000, aid, tid));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Direct owner follow up')", args!(ts + 2000, aid, tid));
    let res = handle_project_timeline(&hive, "alpha", &Req { method: "GET".into(), path: "/api/projects/alpha/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let prompts = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().clone();
    let ext = prompts.iter().find(|p| s(&p["text"]).contains("Please verify staging build")).expect("handoff prompt present");
    assert_eq!((s(&ext["who"]).as_str(), s(&ext["sender_name"]).as_str()), ("handoff", "claude"));
    assert!(!s(&ext["text"]).contains("Message Hive task #42:"));
    assert!(prompts.iter().any(|p| s(&p["who"]) == "owner" && s(&p["text"]).contains("Direct owner follow up")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn legacy_trace_attachment_paths_normalize_to_api_files() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-att-trace-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','TraceLead','working',?,?)", args!(ts, ts));
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Check attached screenshot',?,'direct','trace-proj')", args!(ts, json!({"project":"trace-proj"}).to_string()));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'trace-proj','Inspect screenshot','Check attached screenshot','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('trace-proj','Trace Proj','active',?,?,?)", args!(aid, tid, ts));
    for (off, step) in [(100, json!({"tool":"read","label":"read attachments/9912-Screenshot 2026-01-01.png","path":"attachments/9912-Screenshot 2026-01-01.png","status":"completed"})), (200, json!({"tool":"read","label":"read /Users/you/.config/hive/attachments/9913-Diagram.png","path":"/Users/you/.config/hive/attachments/9913-Diagram.png","status":"completed"})), (300, json!({"tool":"read","label":"read /var/lib/hive/files/9914-Clip.mp4","path":"/var/lib/hive/files/9914-Clip.mp4","status":"completed"})), (400, json!({"tool":"read","label":"read attachments/logo.png","path":"attachments/logo.png","status":"completed"}))] {
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'tool-item',?)", args!(ts + off, aid, tid, req1, step.to_string()));
    }
    let res = handle_prompt_trace(&hive, &format!("req:{req1}"), &Req { method: "GET".into(), path: format!("/api/prompts/req:{req1}/trace"), query: [("project".into(), "trace-proj".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let steps = serde_json::from_slice::<Value>(&res.body).unwrap()["steps"].as_array().unwrap().clone();
    assert_eq!((steps.len(), s(&steps[0]["path"]).as_str(), s(&steps[0]["label"]).as_str(), s(&steps[1]["path"]).as_str(), s(&steps[2]["path"]).as_str(), s(&steps[3]["path"]).as_str()), (4, "/api/files/9912-Screenshot 2026-01-01.png", "read 9912-Screenshot 2026-01-01.png", "/api/files/9913-Diagram.png", "/api/files/9914-Clip.mp4", "attachments/logo.png"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn run_command_coalesces_truncated_twins_and_clears_stale_running() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let long_cmd = "ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec_name /tmp/demo/clip.mp4";
    let mut sp = crate::hive::runner::StreamParser::default();
    let pti = |evs: Vec<crate::hive::runner::Ev>| evs.into_iter().find_map(|e| match e { crate::hive::runner::Ev::Log("tool-item", r) => serde_json::from_str::<Value>(&r).ok(), _ => None }).unwrap();
    let st_v = pti(sp.parse(&json!({"event":"step_update","step_update":{"step_id":"cmd-1","step_type":"TOOL","state":"RUNNING","tool_info":{"name":"run_command","parameters":{"CommandLine":long_cmd}}}})));
    let dn_v = pti(sp.parse(&json!({"event":"step_update","step_update":{"step_id":"cmd-1","step_type":"TOOL","state":"DONE","tool_info":{"name":"run_command","parameters":{"CommandLine":long_cmd},"output":"ok"}}})));
    assert_eq!((s(&st_v["id"]).as_str(), s(&dn_v["id"]).as_str(), s(&st_v["status"]).as_str(), s(&dn_v["status"]).as_str()), ("cmd-1", "cmd-1", "inProgress", "completed"));
    assert_eq!(s(&st_v["arguments"]["command"]), s(&dn_v["arguments"]["command"]));
    let dir = std::env::temp_dir().join(format!("hive-tl-coalesce-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','MediaWorker','working',?,?)", args!(ts, ts));
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Probe clip',?,'direct','media-proj')", args!(ts, json!({"project":"media-proj"}).to_string()));
    let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'media-proj','Probe clip','Probe clip','[\"vm\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('media-proj','Media','active',?,?,?)", args!(aid, tid, ts));
    for (off, who, text) in [(100, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -show_entries format=duration,size,bit_rat...","status":"running"}).to_string()), (65_000, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -show_entries format=duration,size,bit_rate -show_entries stream=codec","status":"completed","output":"h264"}).to_string()), (66_000, "tool-item", json!({"tool":"run_command","label":"$ ls -la /tmp/workspace/output/work /tmp/workspace...","status":"inProgress"}).to_string()), (67_000, "command", "$ ls -la /tmp/workspace/output/work /tmp/workspace/output/final\nok".into()), (68_000, "tool-item", json!({"tool":"run_command","label":"$ ffprobe -v error -select_streams v:0 -read_intervals 38.6%3...","status":"running"}).to_string()), (69_000, "tool-item", json!({"tool":"read_file","label":"Read output/report.json","status":"completed"}).to_string()), (70_000, "tool-item", json!({"tool":"read_file","label":"Read output/a.json","status":"inProgress"}).to_string()), (70_500, "tool-item", json!({"tool":"read_file","label":"Read output/b.json","status":"inProgress"}).to_string())] {
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,?,?)", args!(ts + off, aid, tid, req1, who, text));
    }
    let get_tr = || serde_json::from_slice::<Value>(&handle_prompt_trace(&hive, &format!("req:{req1}"), &Req { method: "GET".into(), path: format!("/api/prompts/req:{req1}/trace"), query: [("project".into(), "media-proj".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() }).body).unwrap()["steps"].as_array().unwrap().clone();
    let steps = get_tr();
    assert_eq!((steps.len(), s(&steps[0]["label"]).contains("stream=codec"), is_running_step_status(&s(&steps[0]["status"])), is_running_step_status(&s(&steps[1]["status"])), is_running_step_status(&s(&steps[2]["status"])), is_running_step_status(&s(&steps[4]["status"])), is_running_step_status(&s(&steps[5]["status"]))), (6, true, false, false, false, true, true));
    hive.db.run("update tasks set status='done' where id=?", args!(tid));
    assert!(get_tr().iter().all(|st| !is_running_step_status(&s(&st["status"]))));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn handoff_tasks_multi_prompt_requests_and_clarifications_link_accurately() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-link-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:tl-link','working',?,?)", args!(ts, ts));
    let req_owner1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Audit sidebar spacing issues',?,'direct','demo-link')", args!(ts - 60_000, json!({"project":"demo-link"}).to_string()));
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-link','Lead root','Audit sidebar spacing issues','[\"mac\"]','normal','working',?,'external',?,?)", args!(req_owner1, aid, ts - 60_000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_t, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('demo-link','Demo Link','active',?,?,?)", args!(aid, root_t, ts));
    let t_owner1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-link','Fix sidebar spacing','Audit sidebar spacing issues','[\"mac\"]','normal','needs',?,'checklist',?,?)", args!(req_owner1, aid, ts - 59_000, ts - 59_000));

    // 1. Handoff request with derived checklist task (even when another prompt follows before task timestamp) must attach to the handoff prompt, NEVER req_owner1.
    let req_handoff = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'vm','','[handoff:fact from subagent #1234 (Audit Helper)]: Investigate webhook retry drift',?,'direct','demo-link')", args!(ts - 50_000, json!({"project":"demo-link"}).to_string()));
    let _t_handoff = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-link','Investigate webhook retry drift','[handoff:fact from subagent #1234]: Investigate webhook retry drift','[\"mac\"]','normal','working',?,'checklist',?,?)", args!(req_handoff, aid, ts - 35_000, ts - 35_000));

    // 2. Two distinct owner logs during compaction + semicolon-joined add_tasks request must stay 2 distinct prompt cards with each task matched by quote.
    let log_a = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Fix the broken subagents panel in project view')", args!(ts - 45_000, aid, root_t));
    let log_b = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Also repair handoff prompt task attribution cleanly')", args!(ts - 40_000, aid, root_t));
    let req_joined = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Fix the broken subagents panel in project view; Also repair handoff prompt task attribution cleanly',?,'direct','demo-link')", args!(ts - 39_000, json!({"project":"demo-link"}).to_string()));
    let t_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-link','Fix subagents panel','Fix the broken subagents panel in project view','[\"mac\"]','normal','open',?,'checklist',?,?)", args!(req_joined, aid, ts - 38_000, ts - 38_000));
    let t_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo-link','Repair handoff attribution','Also repair handoff prompt task attribution cleanly','[\"mac\"]','normal','open',?,'checklist',?,?)", args!(req_joined, aid, ts - 37_000, ts - 37_000));

    // 3. Clarification-selected log anchored to an existing task sets followup_task_id/title without duplicating the task across prompts.
    let log_clar = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Clarification selected: Allow OpenAI/Anthropic routing')", args!(ts - 10_000, aid, t_owner1));

    let res = handle_project_timeline(&hive, "demo-link", &Req { method: "GET".into(), path: "/api/projects/demo-link/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let prompts = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().clone();
    let tids_of = |p: &Value| p["tasks"].as_array().unwrap().iter().filter_map(|t| t["id"].as_i64()).collect::<Vec<_>>();
    let p_own1 = prompts.iter().find(|p| s(&p["id"]) == format!("req:{req_owner1}")).expect("owner1 prompt");
    let p_ho = prompts.iter().find(|p| s(&p["id"]) == format!("req:{req_handoff}")).expect("handoff prompt");
    let p_a = prompts.iter().find(|p| s(&p["id"]) == format!("log:{log_a}")).expect("distinct log A prompt");
    let p_b = prompts.iter().find(|p| s(&p["id"]) == format!("log:{log_b}")).expect("distinct log B prompt");
    let p_clar = prompts.iter().find(|p| s(&p["id"]) == format!("log:{log_clar}")).expect("clarification prompt");
    assert!(!prompts.iter().any(|p| s(&p["id"]) == format!("req:{req_joined}")), "concatenated multi-prompt request must not swallow distinct owner logs: {prompts:?}");
    assert_eq!(tids_of(p_own1), vec![t_owner1], "handoff task must not hijack req_owner1");
    assert_eq!((s(&p_ho["who"]).as_str(), tids_of(p_ho)), ("handoff", vec![_t_handoff]));
    assert_eq!((tids_of(p_a), tids_of(p_b)), (vec![t_a], vec![t_b]));
    assert_eq!((p_clar["followup_task_id"].as_i64(), s(&p_clar["followup_task_title"]).as_str(), tids_of(p_clar).is_empty()), (Some(t_owner1), "Fix sidebar spacing", true));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn duplicate_request_ids_with_distinct_prompts_emit_unique_timeline_ids() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-uniq-id-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let (ts, tok) = (crate::db::now(), "t".repeat(48));
    hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(crate::api::hash(&tok), "mac", ts));
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','DemoLead','working',?,?)", args!(ts, ts));
    let req_id = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','First distinct clause here; Second distinct clause here',?,'direct','uniq-proj')", args!(ts - 20_000, json!({"project":"uniq-proj"}).to_string()));
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'uniq-proj','Root','First distinct clause here','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req_id, aid, ts - 20_000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_t, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('uniq-proj','Uniq','active',?,?,?)", args!(aid, root_t, ts));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','First distinct owner prompt about routing')", args!(ts - 10_000, aid, root_t, req_id));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,?,'owner','Second distinct owner prompt about layout')", args!(ts - 9_000, aid, root_t, req_id));
    let res = handle_project_timeline(&hive, "uniq-proj", &Req { method: "GET".into(), path: "/api/projects/uniq-proj/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let ids: Vec<String> = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().iter().map(|p| s(&p["id"])).collect();
    let uniq: std::collections::HashSet<&String> = ids.iter().collect();
    assert_eq!(ids.len(), uniq.len(), "timeline prompt ids must be strictly unique: {ids:?}");
    assert!(ids.len() >= 2, "distinct owner prompts must both remain visible: {ids:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn concurrent_external_sessions_emit_session_labels_and_isolate_traces() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-ext2-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let aid_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','external','antigravity:aaaa1111-0000','working',?,?)", args!(ts, ts));
    let aid_b = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','external','antigravity:bbbb2222-0000','working',?,?)", args!(ts, ts));
    let req_a = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','antigravity:aaaa1111-0000','First session prompt',?,'direct','ext2-proj')", args!(ts - 10_000, json!({"project":"ext2-proj"}).to_string()));
    let req_b = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','antigravity:bbbb2222-0000','Second session prompt',?,'direct','ext2-proj')", args!(ts - 8_000, json!({"project":"ext2-proj"}).to_string()));
    let t_a = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'ext2-proj','Task A','First session prompt','[\"mac\"]','normal','working',?,'external',?,?)", args!(req_a, aid_a, ts - 10_000, ts));
    let t_b = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'ext2-proj','Task B','Second session prompt','[\"mac\"]','normal','working',?,'external',?,?)", args!(req_b, aid_b, ts - 8_000, ts));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'command','echo from-session-A')", args!(ts - 5_000, aid_a, t_a));
    hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'command','echo from-session-B')", args!(ts - 4_000, aid_b, t_b));
    let res = handle_project_timeline(&hive, "ext2-proj", &Req { method: "GET".into(), path: "/api/projects/ext2-proj/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: HashMap::new(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let body: Value = serde_json::from_slice(&res.body).unwrap();
    let ps = body["prompts"].as_array().unwrap();
    assert_eq!(ps.len(), 2);
    assert_eq!((s(&ps[0]["session_key"]).as_str(), s(&ps[0]["session_label"]).as_str()), ("antigravity:aaaa1111-0000", "Antigravity · aaaa1111"));
    assert_eq!((s(&ps[1]["session_key"]).as_str(), s(&ps[1]["session_label"]).as_str()), ("antigravity:bbbb2222-0000", "Antigravity · bbbb2222"));
    assert_eq!((ps[0]["trace_summary"]["steps"].as_i64(), ps[1]["trace_summary"]["steps"].as_i64()), (Some(1), Some(1)), "each session's log must attach to its own prompt even without request_id on the log");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn project_timeline_build_lock_is_scoped_per_project_slug() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-per-slug-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    hive.db.run("insert into projects(slug,title,status,updated) values('slug-a','A','active',?)", args!(ts));
    hive.db.run("insert into projects(slug,title,status,updated) values('slug-b','B','active',?)", args!(ts));
    let lock_a = super::handler::project_timeline_lock(&hive, "slug-a");
    let _held_a = lock_a.lock().unwrap();
    let start = std::time::Instant::now();
    let res_b = handle_project_timeline(&hive, "slug-b", &Req { method: "GET".into(), path: "/api/projects/slug-b/timeline".into(), query: HashMap::new(), headers: HashMap::new(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res_b.status, 200);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(super::handler::project_timeline_lock(&hive, "slug-a").try_lock().is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn extract_followup_links_plain_task_replies_and_rejects_ambiguous_or_root_links() {
    use super::parse::{extract_followup, extract_followup_explicit, find_ascii_ci};
    let tasks = vec![
        json!({"id": 10, "title": "Session Root", "mode": "external", "assignee": "agent", "quote": "Initial root prompt"}),
        json!({"id": 11, "title": "Build JSON parser", "mode": "checklist", "assignee": "agent", "quote": "Build JSON parser for logs"}),
        json!({"id": 12, "title": "Fix header layout", "mode": "checklist", "assignee": "agent", "quote": "Fix header layout"}),
        json!({"id": 13, "title": "Direct standalone task", "mode": "direct", "assignee": "agent", "quote": "Direct work"}),
        json!({"id": 14, "title": "Subagent worker", "mode": "subagent", "parent_task_id": 10, "assignee": "agent", "quote": "Child work"}),
    ];
    // Plain reply anchored to checklist log.task_id links cleanly.
    assert_eq!(extract_followup("Please also support streaming NDJSON", &tasks, 11), (11, "Build JSON parser".into(), "Please also support streaming NDJSON".into()));
    // Verbatim quote echo on checklist task must NOT self-link as follow-up.
    assert_eq!(extract_followup("Build JSON parser for logs", &tasks, 11), (0, String::new(), "Build JSON parser for logs".into()));
    // Plain prompt anchored to session root task must NOT link as follow-up.
    assert_eq!(extract_followup("New unrelated request in session", &tasks, 10), (0, String::new(), "New unrelated request in session".into()));
    // Explicit anchor (requests.follows_up_task_id) links even on a direct task.
    assert_eq!(extract_followup_explicit("Ship v2 next", &tasks, 13), (13, "Direct standalone task".into(), "Ship v2 next".into()));
    // `Message from owner about task #N:` and `From owner about task #N:` (with optional urgent steer header).
    assert_eq!(extract_followup("Message from owner about task #11: Retry on EOF", &tasks, 10), (11, "Build JSON parser".into(), "Retry on EOF".into()));
    assert_eq!(extract_followup("[URGENT LIVE OWNER MESSAGE — ADDRESS IMMEDIATELY]\nMessage from owner about task #12: Tighten padding too", &tasks, 10), (12, "Fix header layout".into(), "Tighten padding too".into()));
    assert_eq!(extract_followup("From owner about task #11: Compare against #12 please", &tasks, 0), (11, "Build JSON parser".into(), "Compare against #12 please".into()));
    // Multi-task messages stay unlinked rather than guessing a single task.
    assert_eq!(extract_followup("Message from owner about task #11: First tweak\n\nMessage from owner about task #12: Second tweak", &tasks, 0).0, 0);
    assert_eq!(extract_followup("Compare #11 and #12 before shipping", &tasks, 10).0, 0);
    // Negative cases: unknown or subagent task IDs never produce dangling/subagent links.
    assert_eq!(extract_followup("Message from owner about task #1234: Ghost reply", &tasks, 0), (0, String::new(), "Ghost reply".into()));
    assert_eq!(extract_followup("Message from owner about task #14: Should not link subagent", &tasks, 0), (0, String::new(), "Should not link subagent".into()));
    // Inline quoted Follow up on + UTF-8 non-ASCII safety.
    assert_eq!(extract_followup("> Follow up on “Fix header layout” Make it sticky", &tasks, 0), (12, "Fix header layout".into(), "Make it sticky".into()));
    assert_eq!(extract_followup("Message from owner about task #12: > Follow up on \"Fix header layout\"\nUse 8px gap", &tasks, 0), (12, "Fix header layout".into(), "Use 8px gap".into()));
    assert_eq!(find_ascii_ci("café İ FROM subagent #1", " from "), Some("café İ".len()));
}

#[test]
fn timeline_links_plain_checklist_replies_without_duplicating_task_rows() {
    let _guard = TIMELINE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hive-tl-plain-reply-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok(); std::fs::create_dir_all(&dir).unwrap();
    let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "dev".into(), String::new());
    let ts = crate::db::now();
    let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','ReplyLead','working',?,?)", args!(ts, ts));
    let req1 = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Build parser and fix layout',?,'direct','reply-proj')", args!(ts - 60_000, json!({"project":"reply-proj"}).to_string()));
    let root_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'reply-proj','Lead root','Build parser and fix layout','[\"mac\"]','normal','working',?,'direct',?,?)", args!(req1, aid, ts - 60_000, ts));
    hive.db.run("update agents set task_id=? where id=?", args!(root_t, aid));
    hive.db.run("insert into projects(slug,title,status,lead_agent_id,lead_task_id,updated) values('reply-proj','Reply Proj','active',?,?,?)", args!(aid, root_t, ts));
    let t_ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'reply-proj','Build parser','Build parser','[\"mac\"]','normal','working',?,'checklist',?,?)", args!(req1, aid, ts - 55_000, ts - 55_000));
    let log_plain = hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','Also handle escaped quotes in parser')", args!(ts - 30_000, aid, t_ck));
    let req_about = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','',?,?,'direct','reply-proj')", args!(ts - 20_000, format!("Message from owner about task #{t_ck}: Add fuzz test too"), json!({"project":"reply-proj"}).to_string()));
    let req_explicit = hive.db.run("insert into requests(at,node,agent,text,context,status,project) values(?,'mac','','Document edge cases',?,'direct','reply-proj')", args!(ts - 10_000, json!({"project":"reply-proj","follows_up_task_id":t_ck}).to_string()));
    let res = handle_project_timeline(&hive, "reply-proj", &Req { method: "GET".into(), path: "/api/projects/reply-proj/timeline".into(), query: [("limit".into(), "20".into())].into(), headers: HashMap::new(), body: vec![], peer: "127.0.0.1".into() });
    assert_eq!(res.status, 200);
    let prompts = serde_json::from_slice::<Value>(&res.body).unwrap()["prompts"].as_array().unwrap().clone();
    for (id, expected_text) in [(format!("log:{log_plain}"), "Also handle escaped quotes in parser"), (format!("req:{req_about}"), "Add fuzz test too"), (format!("req:{req_explicit}"), "Document edge cases")] {
        let p = prompts.iter().find(|p| s(&p["id"]) == id).unwrap_or_else(|| panic!("missing {id}: {prompts:?}"));
        assert_eq!((p["followup_task_id"].as_i64(), s(&p["followup_task_title"]).as_str(), s(&p["text"]).as_str(), p["tasks"].as_array().unwrap().is_empty()), (Some(t_ck), "Build parser", expected_text, true));
    }
    std::fs::remove_dir_all(&dir).ok();
}
