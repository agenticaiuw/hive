//! Generalized Personal-OS Engine: owner-agnostic Goal & Responsibility Graph (`life_goal`),
//! Signal Lenses (`life_signal`), Prerequisite Knowledge Tree & Quizzes (`knowledge_node`),
//! and Action-Native Opportunities (`opportunity` with inline editors & auto check-off).
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};

static PLANNER_RUNNING: AtomicBool = AtomicBool::new(false);
static PENDING_STEER: Mutex<Option<(String, String)>> = Mutex::new(None);

fn list_kind(hive: &Hive, kind: &str, limit: i64) -> Vec<Value> {
    hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind=? and status not in ('deleted','archived') order by updated desc, id desc limit ?", args!(kind, limit))
        .iter().map(|r| json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"updated":r["updated"],"data":serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}))})).collect()
}

pub fn snapshot(hive: &Hive) -> Value {
    let (goals, signals, knowledge, mut opps) = (list_kind(hive, "life_goal", 80), list_kind(hive, "life_signal", 60), list_kind(hive, "knowledge_node", 120), list_kind(hive, "opportunity", 80));
    opps.sort_by(|a, b| (s(&a["status"]) == "done").cmp(&(s(&b["status"]) == "done")).then_with(|| b["data"]["priority"].as_i64().unwrap_or(50).cmp(&a["data"]["priority"].as_i64().unwrap_or(50))));
    let open_opps = opps.iter().filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "dismissed")).count();
    let mastered = knowledge.iter().filter(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0) >= 0.75).count();
    let avg_m = if knowledge.is_empty() { 0.0 } else { knowledge.iter().map(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0)).sum::<f64>() / (knowledge.len() as f64) };
    json!({"goals":goals,"signals":signals,"knowledge":knowledge,"opportunities":opps,"summary":{"goals":goals.len(),"signals":signals.len(),"concepts":knowledge.len(),"mastered":mastered,"avg_mastery":(avg_m*100.0).round(),"open_opportunities":open_opps}})
}

pub fn record_quiz_attempt(hive: &Hive, body: &Value) -> Result<Value, String> {
    let nid = body["node_id"].as_i64().or_else(|| body["id"].as_i64()).unwrap_or(0);
    let row = hive.db.get("select * from objects where id=? and kind='knowledge_node'", args!(nid)).ok_or("No such knowledge node.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (cur_m, cur_s) = (data["mastery"].as_f64().unwrap_or(0.3).clamp(0.0, 1.0), data["stability_days"].as_f64().unwrap_or(2.0).max(0.5));
    let (new_m, new_s) = match s(&body["outcome"]).trim().to_ascii_lowercase().as_str() {
        "missed" | "again" | "wrong" => ((cur_m * 0.45).max(0.10), 1.0),
        "shaky" | "hard" | "partial" => ((cur_m * 0.75 + 0.12).clamp(0.25, 0.72), (cur_s * 1.1).clamp(1.0, 7.0)),
        "effortless" | "easy" => ((cur_m + (1.0 - cur_m) * 0.68).clamp(0.82, 0.99), (cur_s * 3.0).clamp(7.0, 180.0)),
        "solid" | "good" | "correct" | "" => ((cur_m + (1.0 - cur_m) * 0.42).clamp(0.55, 0.94), (cur_s * 2.1).clamp(3.0, 90.0)),
        other => return Err(format!("Unknown quiz outcome '{other}' (use missed|shaky|solid|effortless).")),
    };
    data["mastery"] = json!((new_m * 1000.0).round() / 1000.0); data["stability_days"] = json!((new_s * 10.0).round() / 10.0);
    data["last_tested_at"] = json!(now()); data["attempts"] = json!(data["attempts"].as_i64().unwrap_or(0) + 1);
    let ans = s(&body["answer"]).trim().to_string();
    if !ans.is_empty() { data["last_answer"] = json!(short(&ans, 400)); }
    ops::update_object(hive, nid, &json!({"data": data}))?;
    let all = list_kind(hive, "knowledge_node", 120);
    let m_of = |cid: &str| all.iter().find(|n| s(&n["data"]["concept_id"]).eq_ignore_ascii_case(cid) || s(&n["title"]).eq_ignore_ascii_case(cid)).map(|n| n["data"]["mastery"].as_f64().unwrap_or(0.0)).unwrap_or(0.0);
    let my_cid = { let c = s(&data["concept_id"]); if c.is_empty() { s(&row["title"]) } else { c } };
    let unlocked: Vec<String> = all.iter().filter(|n| {
        let prs: Vec<&str> = n["data"]["prerequisites"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        prs.iter().any(|p| p.eq_ignore_ascii_case(&my_cid)) && prs.iter().all(|p| m_of(p) >= 0.75)
    }).map(|n| s(&n["title"])).collect();
    hive.bump();
    Ok(json!({"ok":true,"node_id":nid,"mastery":data["mastery"],"stability_days":data["stability_days"],"unlocked":unlocked}))
}

pub fn execute_opportunity(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let oid = body["id"].as_i64().or_else(|| body["opportunity_id"].as_i64()).unwrap_or(0);
    let row = hive.db.get("select * from objects where id=? and kind='opportunity'", args!(oid)).ok_or("No such opportunity.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mode = s(&body["mode"]).trim().to_ascii_lowercase();
    if matches!(mode.as_str(), "complete" | "done" | "dismiss") {
        let st = if mode == "dismiss" { "dismissed" } else { "done" };
        data["completed_at"] = json!(now()); ops::update_object(hive, oid, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "id": oid, "status": st}));
    }
    let kind = { let k = s(&body["action_kind"]); if k.is_empty() { s(&data["action_kind"]) } else { k } }.to_ascii_lowercase();
    let title = { let t = s(&body["title"]); if t.trim().is_empty() { s(&row["title"]) } else { t.trim().into() } };
    let mut draft = data["draft"].as_object().cloned().unwrap_or_default();
    for k in ["to", "subject", "body", "due", "start", "end", "list", "calendar", "notes"] { if let Some(v) = body[k].as_str() { draft.insert(k.into(), json!(v.trim())); } }
    data["draft"] = Value::Object(draft.clone());
    let str_d = |k: &str| draft.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let apple = match kind.as_str() {
        "reminder" => Some(json!({"action":"create_reminder","title":title,"list":str_d("list"),"due":str_d("due"),"notes":str_d("notes")})),
        "calendar" => Some(json!({"action":"create_event","title":title,"calendar":str_d("calendar"),"start":str_d("start"),"end":str_d("end"),"notes":str_d("notes")})),
        _ => None,
    };
    if let Some(a) = apple {
        if let Ok((txt, _)) = hive.call_device_tool("mac_apple", &a, "life_os") {
            data["receipt"] = json!(short(&txt, 240)); data["completed_at"] = json!(now());
            ops::update_object(hive, oid, &json!({"status": "done", "data": data}))?; hive.bump();
            return Ok(json!({"ok": true, "id": oid, "status": "done", "executed": "mac_apple", "receipt": txt}));
        }
    }
    let prompt = match kind.as_str() {
        "email" | "outreach" => format!("Execute this owner-approved {kind} from Hive Life OS and mark object #{oid} done once sent:\nTo: {}\nSubject: {}\nBody:\n{}\nNotes: {}", str_d("to"), str_d("subject"), str_d("body"), str_d("notes")),
        "reminder" | "calendar" => format!("Execute this owner-approved {kind} via `mac_apple` (or connected calendar/reminders) and mark object #{oid} done:\nTitle: {title}\nDetails: {}", data["draft"]),
        _ => format!("Execute this owner-approved action from Hive Life OS and mark object #{oid} done once verified:\nTitle: {title}\nContext: {data}"),
    };
    let mut sreq = json!({"title": short(&title, 72), "prompt": prompt, "node": "life_os", "approved_draft": true});
    let run_at = s(&body["run_at"]);
    if !run_at.trim().is_empty() { sreq["run_at"] = json!(run_at.trim()); }
    if let Some(rm) = body["repeat_every_mins"].as_i64().filter(|&n| n > 0) { sreq["repeat_every_mins"] = json!(rm); }
    let tid = hive.start_direct_session(&sreq)?["id"].as_i64().unwrap_or(0);
    data["linked_task_id"] = json!(tid); ops::update_object(hive, oid, &json!({"status": "in_progress", "data": data}))?; hive.bump();
    Ok(json!({"ok": true, "id": oid, "status": "in_progress", "task_id": tid}))
}

pub fn complete_linked_opportunity(hive: &Hive, task_id: i64, outcome: &str) {
    if task_id <= 0 { return; }
    for row in hive.db.all("select id, data_json from objects where kind='opportunity' and status='in_progress' and cast(coalesce(json_extract(data_json,'$.linked_task_id'),0) as integer)=?", args!(task_id)) {
        let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        data["completed_at"] = json!(now()); data["receipt"] = json!(short(outcome, 240));
        let _ = ops::update_object(hive, row["id"].as_i64().unwrap_or(0), &json!({"status": "done", "data": data}));
    }
}

const LIFE_OS_HTML: &str = include_str!("../../../product-design/web/life-os.html");

pub fn render_workspace_html(snap: &Value) -> String {
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    LIFE_OS_HTML.replace("/*life_os*/{}", &init)
}

pub fn handle_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let ids = || body["item_ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    let mut res = match s(&body["kind"]).trim() {
        "life_quiz" => record_quiz_attempt(hive, body)?,
        "life_act" => execute_opportunity(hive, body)?,
        "planner_config" => { let cfg = save_planner_config(hive, body)?; hive.bump(); json!({"ok": true, "config": cfg}) }
        "planner_run" | "plan_week" => {
            let hz = if s(&body["kind"]).trim() == "plan_week" { "week".to_string() } else { s(&body["horizon"]).trim().to_ascii_lowercase() };
            if !PLANNER_RUNNING.swap(true, Ordering::SeqCst) { hive.bump(); let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, &hz, ""); }); }
            json!({"ok": true, "running": true})
        }
        "planner_steer" | "coach_turn" => {
            let inst = { let a = s(&body["instruction"]); if a.trim().is_empty() { s(&body["message"]) } else { a } }.trim().to_string();
            if inst.is_empty() { return Err("Tell your Life Coach what's on your mind.".into()); }
            // Always remember by default (zero manual Remember toggle); LLM also distills permanent/seasonal/override into life_coach_model.
            let _ = add_planner_pref(hive, &inst, "always");
            crate::db::manager::emit_event(hive, "coach_feedback", "life_coach", 0, &short(&inst, 200));
            let hz = s(&body["horizon"]).trim().to_ascii_lowercase();
            if !PLANNER_RUNNING.swap(true, Ordering::SeqCst) {
                hive.bump();
                let h = hive.clone();
                std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, &hz, &inst); });
                json!({"ok": true, "running": true, "queued": false})
            } else {
                queue_pending_steer(hz, inst);
                hive.bump();
                json!({"ok": true, "running": true, "queued": true})
            }
        }
        "coach_investigate" => {
            let (dom, q) = (s(&body["domain"]).trim().to_string(), s(&body["question"]).trim().to_string());
            if q.is_empty() { return Err("Missing research question.".into()); }
            let prompt = format!("Targeted Life Coach lookup for domain '{}': investigate and verify the answer using my local files/notes/browser/web tools, then save concise verified facts to Hive Knowledge Base (`memory` or `objects`) so Life Coach can use them immediately:\n\n{}", if dom.is_empty() { "personal" } else { &dom }, q);
            let started = hive.start_direct_session(&json!({"title": format!("Life Coach Lookup: {}", short(if dom.is_empty() { &q } else { &dom }, 44)), "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        "coach_model_delete" => { delete_coach_model_item(hive, &s(&body["id"]))?; json!({"ok": true}) }
        "coach_add_reminder" => add_coach_reminder(hive, body)?,
        "coach_sources" => { let srcs = save_coach_sources(hive, body["sources"].as_array().map(Vec::as_slice).unwrap_or(&[]))?; json!({"ok": true, "sources": srcs}) }
        "coach_complete_reminder" => complete_existing_reminder(hive, &s(&body["external_id"]), &s(&body["title"]))?,
        "planner_update_items" => update_plan_items(hive, body)?,
        "planner_pref" => match s(&body["action"]).trim() {
            "delete" => { delete_planner_pref(hive, &s(&body["id"]))?; json!({"ok": true}) }
            _ => { let p = add_planner_pref(hive, &s(&body["text"]), &s(&body["scope"]))?; json!({"ok": true, "pref": p}) }
        },
        "planner_checkin" => checkin_plan_item(hive, &s(&body["item_id"]), &s(&body["outcome"]), &s(&body["obstacle"]))?,
        "planner_sync_proofs" => sync_planner_proofs(hive)?,
        "planner_verify_devices" => {
            let prompt = "Read-only closed-loop check for today's Life Coach check-in: check my iPhone Apple Health / workouts & sleep (`phone_*`) and Mac Focus Fortress / Screen Time activity (`mac_input`/`mac_shell`) without stealing focus unless needed, then record a brief `life_signal` summary of today's real activity and sleep so Life Coach reflects reality.";
            let started = hive.start_direct_session(&json!({"title": "Life Coach Device Check", "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        "planner_apply" => apply_life_plan(hive, ids().as_deref())?,
        "planner_undo" => undo_life_plan(hive, ids().as_deref())?,
        "planner_dismiss" => { dismiss_life_plan(hive, &s(&body["item_id"]))?; json!({"ok": true}) }
        k @ ("scout_life" | "generate_probes") => {
            let prompt = s(&body["prompt"]);
            if prompt.trim().is_empty() { return Err("Missing action prompt.".into()); }
            let title = if k == "scout_life" { "Life OS Opportunity Scout" } else { "Knowledge Tree Probes" };
            let started = hive.start_direct_session(&json!({"title": title, "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        other => return Err(format!("Unknown Life OS action '{other}'.")),
    };
    res["snapshot"] = snapshot(hive);
    res["life_planner"] = planner_state(hive);
    Ok(res)
}

fn latest_obj(hive: &Hive, kind: &str) -> Value {
    hive.db.get("select data_json from objects where kind=? and status not in ('deleted','archived') order by updated desc, id desc limit 1", args!(kind))
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}))
}

fn upsert_singleton(hive: &Hive, kind: &str, scope: &str, status: &str, title: &str, data: &Value) -> Result<i64, String> {
    let pay = json!({"kind":kind,"scope":scope,"status":status,"title":title,"data":data});
    let v = match hive.db.get("select id from objects where kind=? and status!='deleted' order by id desc limit 1", args!(kind)).and_then(|r| r["id"].as_i64()) {
        Some(id) => ops::update_object(hive, id, &pay)?,
        None => ops::put_object(hive, &pay)?,
    };
    Ok(v["id"].as_i64().unwrap_or(0))
}

pub fn planner_config(hive: &Hive) -> Value {
    let cur = latest_obj(hive, "life_planner_config");
    let mode = match s(&cur["mode"]).trim().to_ascii_lowercase().as_str() { "off" => "off", "auto" => "auto", _ => "propose" };
    json!({"mode": mode, "weekly_day": cur["weekly_day"].as_i64().unwrap_or(1).clamp(1, 7), "evening_hour": cur["evening_hour"].as_i64().unwrap_or(20).clamp(17, 23), "interval_hours": cur["interval_hours"].as_i64().unwrap_or(12).clamp(2, 168), "last_run_at": cur["last_run_at"].as_i64().unwrap_or(0), "last_error": s(&cur["last_error"])})
}

pub fn save_planner_config(hive: &Hive, patch: &Value) -> Result<Value, String> {
    let mut cfg = planner_config(hive);
    let m = s(&patch["mode"]).trim().to_ascii_lowercase();
    if matches!(m.as_str(), "off" | "propose" | "auto") { cfg["mode"] = json!(m); }
    for (k, lo, hi) in [("weekly_day", 1, 7), ("evening_hour", 17, 23), ("interval_hours", 2, 168)] { if let Some(v) = patch[k].as_i64() { cfg[k] = json!(v.clamp(lo, hi)); } }
    if let Some(t) = patch["last_run_at"].as_i64() { cfg["last_run_at"] = json!(t.max(0)); }
    if let Some(e) = patch["last_error"].as_str() { cfg["last_error"] = json!(short(e, 240)); }
    upsert_singleton(hive, "life_planner_config", "", "open", "Life Planner", &cfg)?;
    Ok(cfg)
}

pub fn planner_prefs(hive: &Hive) -> Vec<Value> { latest_obj(hive, "life_planner_prefs")["prefs"].as_array().cloned().unwrap_or_default() }

pub fn add_planner_pref(hive: &Hive, text: &str, scope: &str) -> Result<Value, String> {
    let t = short(text.trim(), 4000);
    if t.is_empty() { return Err("Preference text is empty.".into()); }
    let (mut list, pid) = (planner_prefs(hive), format!("p-{}", now()));
    if !list.iter().any(|p| s(&p["text"]).eq_ignore_ascii_case(&t)) {
        let sc = if scope == "week" { "week" } else { "always" };
        list.insert(0, json!({"id": pid, "text": t, "scope": sc, "at": now()}));
        list.truncate(50);
        if sc == "always" { let _ = crate::memory::save_profile_with_origin(&hive.db, &format!("planner:{pid}"), &t, &json!({"category":"life_planner","source":"Life Planner steering"})); }
    }
    upsert_singleton(hive, "life_planner_prefs", "", "open", "Life Planner Preferences", &json!({"prefs": list}))?;
    hive.bump();
    Ok(list.into_iter().next().unwrap_or(json!({})))
}

pub fn delete_planner_pref(hive: &Hive, id: &str) -> Result<(), String> {
    let mut list = planner_prefs(hive);
    list.retain(|p| s(&p["id"]) != id.trim());
    upsert_singleton(hive, "life_planner_prefs", "", "open", "Life Planner Preferences", &json!({"prefs": list}))?;
    hive.bump(); Ok(())
}

fn queue_pending_steer(hz: String, inst: String) {
    let mut g = PENDING_STEER.lock().unwrap();
    match g.as_mut() {
        Some((ph, pi)) => { if !hz.is_empty() { *ph = hz; } pi.push_str("\n\n"); pi.push_str(&inst); }
        None => *g = Some((hz, inst)),
    }
}

pub fn coach_model(hive: &Hive) -> Value {
    let mut d = latest_obj(hive, "life_coach_model");
    for k in ["items", "thread", "last_saved", "last_gaps"] { if !d[k].is_array() { d[k] = json!([]); } }
    if !d["sources"].is_array() { d["sources"] = json!(["Apple Reminders", "Apple Notes", "Calendar", "Email"]); }
    d
}

fn save_coach_model(hive: &Hive, data: &Value) -> Result<(), String> { upsert_singleton(hive, "life_coach_model", "", "open", "Life Coach Model", data).map(|_| ()) }

pub fn save_coach_sources(hive: &Hive, raw: &[Value]) -> Result<Vec<String>, String> {
    let mut model = coach_model(hive);
    let prev: Vec<String> = model["sources"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let mut out = Vec::new();
    for v in raw {
        let t = short(v.as_str().unwrap_or("").trim(), 64);
        if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&t)) { out.push(t); }
        if out.len() >= 20 { break; }
    }
    let added: Vec<String> = out.iter().filter(|x| !prev.iter().any(|p| p.eq_ignore_ascii_case(x))).cloned().collect();
    model["sources"] = json!(out);
    save_coach_model(hive, &model)?;
    let desc = if out.is_empty() { "No custom sources configured.".into() } else { format!("Owner-specified sources for Life Coach & Index My Life: {}", out.join(", ")) };
    let _ = crate::memory::save_profile_with_origin(&hive.db, "coach:watched_sources", &desc, &json!({"category":"index_sources","source":"Life Coach Sources"}));
    if !added.is_empty() { crate::db::manager::emit_event(hive, "index_gap", "sources", 0, &format!("Check newly added sources: {}", added.join(", "))); }
    hive.bump(); Ok(out)
}

pub fn gap_requires_auth(domain: &str, question: &str) -> bool {
    let txt = format!("{domain} {question}").to_ascii_lowercase();
    ["mychart","medical","patient","doctor","therapist","counselor","counseling","clinic","prescription","pharmacy","insurance","hipaa","lab result","health portal","uhs","bank","banking","credit card","uwcu","chase","venmo","paypal","brokerage","tax","irs","payroll","bursar","tuition","statement","billing portal","loan","mortgage","401k","fidelity","schwab","login","log in","sign in","sign-in","password","2fa","mfa","auth","portal","private message","private email"," dm "," dms","grades","transcript","canvas","myuw","workday","court","legal"].iter().any(|k| txt.contains(k))
}

pub fn dispatch_research_gaps(hive: &Arc<Hive>, raw_gaps: &[Value]) -> Vec<Value> {
    let (mut out, mut pub_qs) = (Vec::new(), Vec::new());
    for g in raw_gaps.iter().take(4) {
        let (d, q) = (s(&g["domain"]).trim().to_string(), s(&g["question"]).trim().to_string());
        if q.is_empty() { continue; }
        let dom = if d.is_empty() { "personal".into() } else { d };
        let req_auth = g["requires_auth"].as_bool().unwrap_or(false) || gap_requires_auth(&dom, &q);
        if !req_auth { crate::db::manager::emit_event(hive, "index_gap", &dom, 0, &q); pub_qs.push((dom.clone(), short(&q, 180))); }
        out.push(json!({"domain": dom, "question": short(&q, 180), "requires_auth": req_auth, "auto_dispatched": !req_auth, "task_id": 0}));
    }
    if !pub_qs.is_empty() {
        let mut tid = hive.maybe_run_continuous_index();
        if tid.is_none() && !hive.is_stub() && hive.resolve_engine("").is_ok() && hive.db.get("select 1 from tasks where status in ('open','working','queued') and title like 'Life Coach Lookup:%' limit 1", &[]).is_none() {
            let qs = pub_qs.iter().map(|(d, q)| format!("- [{d}] {q}")).collect::<Vec<_>>().join("\n");
            let prompt = format!("Background read-only Life Coach lookup for public/local facts. Verify via web search or local files/notes (do NOT touch auth-gated banking/medical portals) and save concise facts to Knowledge Base (`memory` or `objects`):\n{qs}");
            if let Ok(started) = hive.start_direct_session(&json!({"title": format!("Life Coach Lookup: {}", short(&pub_qs[0].0, 40)), "prompt": prompt, "node": "life_os"})) { tid = started["id"].as_i64(); }
        }
        if let Some(t) = tid { for item in &mut out { if item["auto_dispatched"] == true { item["task_id"] = json!(t); } } }
    }
    out
}

pub fn apple_overlay(hive: &Hive) -> (Vec<Value>, Vec<Value>) {
    let cs = latest_obj(hive, "calendar_sync");
    (cs["events"].as_array().cloned().unwrap_or_default(), cs["reminders"].as_array().cloned().unwrap_or_default())
}

pub fn available_apple_categories(events: &[Value], rems: &[Value], done_rems: &[Value]) -> (Vec<String>, Vec<String>) {
    let (mut cals, mut lists) = (Vec::new(), Vec::new());
    for e in events {
        let c = s(&e["calendar"]).trim().to_string();
        if !c.is_empty() && !matches!(c.to_ascii_lowercase().as_str(), "us holidays"|"holidays in united states"|"birthdays"|"siri suggestions"|"found in natural language") && !cals.iter().any(|x: &String| x.eq_ignore_ascii_case(&c)) { cals.push(c); }
    }
    for r in rems.iter().chain(done_rems.iter()) {
        let l = s(&r["list"]).trim().to_string();
        if !l.is_empty() && !lists.iter().any(|x: &String| x.eq_ignore_ascii_case(&l)) { lists.push(l); }
    }
    (cals, lists)
}

pub fn complete_existing_reminder(hive: &Arc<Hive>, external_id: &str, title: &str) -> Result<Value, String> {
    let (ext, ttl) = (external_id.trim(), title.trim());
    if ext.is_empty() && ttl.is_empty() { return Err("Missing reminder identifier.".into()); }
    let synced_apple = online_mac_node(hive).and_then(|mac| hive.call_node(&mac, "mac_apple", &json!({"action":"complete_reminder","external_id":ext,"title":ttl,"completed":true}), 0, 20).ok()).is_some_and(|r| r["error"].is_null());
    let matches_rem = |r: &Value| (!ext.is_empty() && s(&r["external_id"]) == ext) || (!ttl.is_empty() && s(&r["title"]).trim().eq_ignore_ascii_case(ttl));
    if let Some(row) = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) {
        let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        let mut done_one = json!({"external_id": ext, "title": ttl, "completed": true});
        if let Some(arr) = data["existing_reminders"].as_array_mut() { if let Some(pos) = arr.iter().position(&matches_rem) { done_one = arr.remove(pos); done_one["completed"] = json!(true); } }
        if let Some(comp) = data["completed_reminders"].as_array_mut() { comp.insert(0, done_one.clone()); comp.truncate(24); } else { data["completed_reminders"] = json!([done_one.clone()]); }
        reconcile_completed_reminders(hive, &mut data, &[done_one]);
        let _ = save_plan_object(hive, &s(&row["status"]), &data);
    }
    if let Some(row) = hive.db.get("select id, data_json from objects where kind='calendar_sync' and status!='deleted' order by updated desc limit 1", &[]) {
        let mut cs: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        if let Some(arr) = cs["reminders"].as_array_mut() {
            let n = arr.len(); arr.retain(|r| !matches_rem(r));
            if arr.len() != n { let _ = ops::update_object(hive, row["id"].as_i64().unwrap_or(0), &json!({"data": cs})); }
        }
    }
    hive.bump(); Ok(json!({"ok": true, "synced_apple": synced_apple}))
}

pub fn apply_coach_memory_ops(hive: &Hive, ops_list: &[Value]) -> Vec<Value> {
    let mut model = coach_model(hive);
    let (mut items, mut saved, ts) = (model["items"].as_array().cloned().unwrap_or_default(), Vec::new(), now());
    for (idx, op) in ops_list.iter().enumerate() {
        let (kind, scope, layer, title, detail, sup) = (s(&op["op"]), s(&op["scope"]), s(&op["layer"]), s(&op["title"]).trim().to_string(), s(&op["detail"]).trim().to_string(), s(&op["supersedes_id"]).trim().to_string());
        if !sup.is_empty() { items.retain(|x| s(&x["id"]) != sup); }
        if kind == "invalidate" { if !title.is_empty() { items.retain(|x| title_overlap(&s(&x["title"]), &title) < 0.65); } continue; }
        if scope == "override" || title.is_empty() { continue; }
        let (lay, sc, vu, cid) = (match layer.as_str() { "priority"|"pattern"|"constraint"|"playbook" => layer.as_str(), _ => "priority" }, if scope == "seasonal" { "seasonal" } else { "permanent" }, s(&op["valid_until"]).trim().to_string(), format!("cm-{ts}-{idx}"));
        items.retain(|x| !(s(&x["layer"]) == lay && (s(&x["title"]).eq_ignore_ascii_case(&title) || title_overlap(&s(&x["title"]), &title) >= 0.72)));
        items.insert(0, json!({"id": cid, "layer": lay, "scope": sc, "valid_until": vu, "domain": s(&op["domain"]).trim().to_ascii_lowercase(), "title": short(&title, 120), "detail": short(&detail, 360), "at": ts}));
        saved.push(json!({"id": cid, "title": short(&title, 80), "layer": lay, "scope": sc, "valid_until": vu}));
        let mem_val = if detail.is_empty() { title } else { format!("{title}: {detail}") };
        let _ = crate::memory::save_profile_with_origin(&hive.db, &format!("coach:{cid}"), &short(&mem_val, 500), &json!({"category": "life_coach", "source": "Life Coach"}));
    }
    items.truncate(60); model["items"] = Value::Array(items); model["last_saved"] = Value::Array(saved.clone());
    let _ = save_coach_model(hive, &model); saved
}

pub fn delete_coach_model_item(hive: &Hive, id: &str) -> Result<(), String> {
    let (mut model, w) = (coach_model(hive), id.trim());
    for k in ["items", "last_saved"] { if let Some(arr) = model[k].as_array_mut() { arr.retain(|x| s(&x["id"]) != w); } }
    save_coach_model(hive, &model)?; hive.bump(); Ok(())
}

pub fn add_coach_reminder(hive: &Hive, body: &Value) -> Result<Value, String> {
    let title = s(&body["title"]).trim().to_string();
    if title.is_empty() { return Err("Missing reminder title.".into()); }
    let row = hive.db.get("select data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (tz_off, due_raw, nid, pillar) = (s(&data["tz_offset"]), { let d = s(&body["due"]); if d.trim().is_empty() { s(&data["target_day"]) } else { d } }, format!("rem-c{}", now()), { let p = s(&body["pillar"]); if p.is_empty() { "health".into() } else { p } });
    data["items"].as_array_mut().ok_or("Invalid plan items.")?.push(json!({"id": nid, "kind": "reminder", "title": short(&title, 64), "due": normalize_iso(&due_raw, &tz_off), "list": s(&body["list"]), "priority": 5, "pillar": pillar, "rationale": "Added from Life Coach", "notes": short(&s(&body["notes"]), 320), "block_id": "", "included": true, "status": "pending", "external_id": ""}));
    let _ = save_plan_object(hive, "proposed", &data)?; hive.bump(); Ok(json!({"ok": true, "id": nid}))
}

fn person_context_digest(hive: &Hive) -> Value {
    let (pp, bm) = (latest_obj(hive, "person_profile"), latest_obj(hive, "behavioral_model"));
    let sections: Vec<Value> = pp["sections"].as_array().into_iter().flatten().take(6).map(|sec| json!({"name": sec["name"], "summary": short(&s(&sec["summary"]), 1100)})).collect();
    json!({"owner": pp["owner"], "life_goals_index": pp["life_goals_index"], "profile_sections": sections, "circadian": bm["circadian"], "bottlenecks": bm["bottlenecks"], "revealed_vs_stated": bm["revealed_vs_stated"]})
}

pub fn planner_state(hive: &Hive) -> Value {
    let (cfg, (cs_evs, cs_rems)) = (planner_config(hive), apple_overlay(hive));
    let (cs_cals, cs_lists) = available_apple_categories(&cs_evs, &cs_rems, &[]);
    let plan = match hive.db.get("select id, status, updated, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) {
        Some(r) => {
            let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
            d["id"] = r["id"].clone(); d["status"] = r["status"].clone(); d["updated"] = r["updated"].clone();
            if d["existing_reminders"].as_array().is_none_or(|a| a.is_empty()) { d["existing_reminders"] = json!(cs_rems); }
            if d["available_calendars"].as_array().is_none_or(|a| a.is_empty()) && !cs_cals.is_empty() { d["available_calendars"] = json!(cs_cals); }
            if d["available_reminder_lists"].as_array().is_none_or(|a| a.is_empty()) && !cs_lists.is_empty() { d["available_reminder_lists"] = json!(cs_lists); }
            Some(d)
        }
        None if !cs_rems.is_empty() || !cs_evs.is_empty() => Some(json!({"status":"empty","items":[],"existing_events":cs_evs,"existing_reminders":cs_rems,"available_calendars":cs_cals,"available_reminder_lists":cs_lists})),
        None => None,
    };
    json!({"mode": cfg["mode"], "weekly_day": cfg["weekly_day"], "interval_hours": cfg["interval_hours"], "last_run_at": cfg["last_run_at"], "last_error": cfg["last_error"], "running": PLANNER_RUNNING.load(Ordering::SeqCst), "prefs": planner_prefs(hive), "coach": coach_model(hive), "plan": plan})
}

pub fn normalize_iso(raw: &str, tz_off: &str) -> String {
    let mut t = raw.trim().replace(' ', "T");
    if t.is_empty() { return t; }
    if t.len() == 10 { t.push_str("T09:00:00"); }
    if t.len() >= 16 && t.as_bytes().get(10) == Some(&b'T') && t.as_bytes().get(13) == Some(&b':')
        && matches!(t.as_bytes().get(16), None | Some(b'Z' | b'z' | b'+' | b'-')) { t.insert_str(16, ":00"); }
    let tail = t.get(11..).unwrap_or("");
    if !tail.ends_with('Z') && !tail.ends_with('z') && !tail.contains('+') && !tail.contains('-') { t.push_str(if tz_off.is_empty() { "Z" } else { tz_off }); }
    t
}

fn online_mac_node(hive: &Hive) -> Option<Value> {
    hive.db.get("select * from nodes where kind='mac' and seen>=? order by seen desc limit 1", args!(now() - 90_000))
}

fn save_plan_object(hive: &Hive, status: &str, data: &Value) -> Result<i64, String> { upsert_singleton(hive, "life_plan", "apple", status, "Life Plan", data) }

fn fetch_mac_reminders(hive: &Hive, mac: &Value) -> (Option<Vec<Value>>, Vec<Value>) {
    let call = |inc: bool, lim: i64| hive.call_node(mac, "mac_apple", &json!({"action":"list_reminders","include_completed":inc,"limit":lim}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())).ok().and_then(|p| p["reminders"].as_array().cloned());
    // Fetch ONLY unfinished reminders first so completed history never truncates tomorrow's/overdue reminders.
    let open = call(false, 100).map(|a| a.into_iter().filter(|r| r["completed"] != true).collect());
    let done = call(true, 40).map(|a| a.into_iter().filter(|r| r["completed"] == true).take(16).collect()).unwrap_or_default();
    (open, done)
}

pub fn maybe_run_planner(hive: &Arc<Hive>) -> bool {
    let cfg = planner_config(hive);
    if s(&cfg["mode"]) == "off" || PLANNER_RUNNING.load(Ordering::SeqCst) || hive.is_stub() || online_mac_node(hive).is_none() { return false; }
    let goals = hive.db.get("select count(*) as n from objects where kind='life_goal' and status not in ('deleted','archived')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let mems = hive.db.get("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    if goals == 0 && mems < 5 { return false; }
    let (ts, last) = (now(), cfg["last_run_at"].as_i64().unwrap_or(0));
    let due_ms = cfg["interval_hours"].as_i64().unwrap_or(12).max(2) * 3_600_000;
    let idx_done = hive.db.get("select coalesce(max(updated),0) as t from tasks where status='done' and lower(title) like 'index my life%'", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
    // Never let an unguided background timer wipe out a freshly user-steered plan (within 12h),
    // and never re-run just because prefs updated (coach_turn / planner_steer runs or queues directly).
    let steered_at = planner_state(hive)["plan"]["steered_at"].as_i64().unwrap_or(0);
    if steered_at > 0 && ts.saturating_sub(steered_at) < 12 * 3_600_000 { return false; }
    if last > 0 && ts.saturating_sub(last) < due_ms && !(idx_done > last && ts.saturating_sub(last) >= 4 * 3_600_000) { return false; }
    let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle(&h, false, "", ""); });
    true
}

pub fn balance_opportunities(opps: &[Value], max_admin: usize, limit: usize) -> Vec<Value> {
    let is_admin = |sc: &str, t: &str| matches!(sc, "finance_subs" | "housing_errands" | "obligations" | "travel_mobility" | "career_finance") || ["bill", "visa", "chase", "uwcu", "at&t", "citation", "insurance", "locker", "access card"].iter().any(|k| t.contains(k));
    let (mut out, mut admin_n) = (Vec::new(), 0usize);
    for o in opps.iter().filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "dismissed")) {
        let (sc, tl) = (s(&o["scope"]).to_ascii_lowercase(), s(&o["title"]).to_ascii_lowercase());
        if out.iter().any(|u: &Value| title_overlap(&s(&u["title"]), &s(&o["title"])) >= 0.65) { continue; }
        if is_admin(&sc, &tl) { if admin_n >= max_admin { continue; } admin_n += 1; }
        out.push(json!({"title": o["title"], "scope": o["scope"], "action_kind": o["data"]["action_kind"], "why_now": o["data"]["why_now"], "rationale": o["data"]["rationale"]}));
        if out.len() >= limit { break; }
    }
    out
}

fn fmt_iso_with_offset(epoch_ms: i64, tz_off: &str) -> String {
    let off_secs = if tz_off.len() >= 6 && matches!(tz_off.as_bytes()[0], b'+' | b'-') && tz_off.as_bytes()[3] == b':' {
        let sgn = if tz_off.starts_with('-') { -1i64 } else { 1 };
        sgn * (tz_off[1..3].parse::<i64>().unwrap_or(0) * 3600 + tz_off[4..6].parse::<i64>().unwrap_or(0) * 60)
    } else { 0 };
    let loc = epoch_ms / 1000 + off_secs;
    let (days, sod) = (loc.div_euclid(86_400), loc.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:00{}", sod / 3600, (sod % 3600) / 60, if tz_off.is_empty() { "Z" } else { tz_off })
}

pub fn resolve_overlaps(items: &mut [Value], existing: &[Value], tz_off: &str) {
    let mut busy: Vec<(i64, i64)> = existing.iter().filter(|e| e["all_day"] != true).filter_map(|e| {
        let (a, b) = (Hive::parse_schedule_ms(&e["start"], 0), Hive::parse_schedule_ms(&e["end"], 0));
        (a > 0 && b > a).then_some((a, b))
    }).collect();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (mut st, mut en) = (Hive::parse_schedule_ms(&it["start"], 0), Hive::parse_schedule_ms(&it["end"], 0));
        if st <= 0 || en <= st { continue; }
        let dur = (en - st).clamp(15 * 60_000, 6 * 3_600_000);
        en = st + dur;
        for _ in 0..24 {
            if let Some(&(_, bend)) = busy.iter().find(|&&(bs, be)| st < be && en > bs) {
                st = ((bend + 14 * 60_000) / (15 * 60_000)) * (15 * 60_000);
                en = st + dur;
            } else { break; }
        }
        it["start"] = json!(fmt_iso_with_offset(st, tz_off));
        it["end"] = json!(fmt_iso_with_offset(en, tz_off));
        busy.push((st, en));
    }
}

pub fn planner_history(hive: &Hive) -> Vec<Value> { latest_obj(hive, "life_planner_history")["entries"].as_array().cloned().unwrap_or_default() }

pub fn record_checkin_history(hive: &Hive, item: &Value, outcome: &str, proof: &str) {
    let (mut list, id) = (planner_history(hive), s(&item["id"]));
    let start_hr = s(&item["start"]).get(11..13).and_then(|h| h.parse::<i64>().ok()).unwrap_or(-1);
    list.retain(|e| !(s(&e["id"]) == id && now().saturating_sub(e["at"].as_i64().unwrap_or(0)) < 24 * 3_600_000));
    list.insert(0, json!({"id": id, "title": short(&s(&item["title"]), 80), "pillar": s(&item["pillar"]), "start_hour": start_hr, "outcome": outcome, "proof": proof, "at": now()}));
    list.truncate(40);
    let _ = upsert_singleton(hive, "life_planner_history", "", "open", "Life Planner Check-In History", &json!({"entries": list}));
}

pub fn slippage_hints(history: &[Value]) -> Vec<String> {
    let mut buckets: std::collections::BTreeMap<(String, i64), (usize, usize)> = Default::default();
    for e in history {
        let (p, hr, oc) = (s(&e["pillar"]), e["start_hour"].as_i64().unwrap_or(-1), s(&e["outcome"]));
        if p.is_empty() || hr < 0 { continue; }
        let slot = buckets.entry((p, hr)).or_default();
        if oc == "done" { slot.0 += 1; } else if matches!(oc.as_str(), "moved" | "partial") { slot.1 += 1; }
    }
    buckets.into_iter().filter(|&(_, (d, slip))| slip >= 2 && slip > d)
        .map(|((p, hr), (d, slip))| format!("{p} around {hr:02}:00 slipped {slip}x ({d} done) — try a different time window")).collect()
}

fn next_local_day(local_now: &str, tz_off: &str, add_days: i64) -> String {
    let base_ms = Hive::parse_schedule_ms(&json!(local_now), now());
    fmt_iso_with_offset(base_ms + add_days * 86_400_000, tz_off).get(0..10).unwrap_or("").to_string()
}

pub fn run_planner_cycle(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    if PLANNER_RUNNING.swap(true, Ordering::SeqCst) { return json!({"ok": false, "error": "Life Planner is already running."}); }
    run_planner_cycle_claimed(hive, force, horizon_override, steer_instruction)
}

fn run_planner_cycle_claimed(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    struct Guard<'a>(&'a Hive);
    impl Drop for Guard<'_> { fn drop(&mut self) { PLANNER_RUNNING.store(false, Ordering::SeqCst); self.0.bump(); } }
    let _g = Guard(hive); hive.bump();
    let (mut cur_hz, mut cur_steer, mut last_res) = (horizon_override.to_string(), steer_instruction.to_string(), json!({"ok": false}));
    for _ in 0..4 {
        last_res = run_planner_cycle_once(hive, force || !cur_steer.is_empty(), &cur_hz, &cur_steer);
        if let Some((nhz, ninst)) = PENDING_STEER.lock().unwrap().take() {
            cur_hz = nhz; cur_steer = ninst; hive.bump(); continue;
        }
        break;
    }
    last_res
}

fn run_planner_cycle_once(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    let cfg = planner_config(hive);
    if !force && s(&cfg["mode"]) == "off" { return json!({"ok": false, "skipped": "off"}); }
    let Ok(eng) = hive.resolve_engine("") else { let _ = save_planner_config(hive, &json!({"last_error":"No AI provider signed in."})); return json!({"ok":false}); };
    let Ok(sel) = crate::hive::chat_selection_with_models(&eng, &json!({"effort":"medium"}), &hive.raw_provider_models(Hive::engine_id(&eng))) else { return json!({"ok":false}); };
    let (cs_evs, cs_rems) = apple_overlay(hive);
    let (mut events_v, mut reminders_v, mut done_rems_v, mut tz, mut tz_off, mut local_now, mut weekday) = (json!([]), json!([]), json!([]), "UTC".to_string(), "Z".to_string(), String::new(), 0i64);
    if let Some(mac) = online_mac_node(hive) {
        if let Ok(p) = hive.call_node(&mac, "mac_apple", &json!({"action":"list_events","limit":80}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())) {
            if p["events"].is_array() { events_v = p["events"].clone(); }
            if !s(&p["tz"]).is_empty() { tz = s(&p["tz"]); }
            if let Some(off) = p["tz_offset_secs"].as_i64() { let a = off.unsigned_abs(); tz_off = format!("{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, a / 3600, (a % 3600) / 60); }
            if !s(&p["local_now"]).is_empty() { local_now = s(&p["local_now"]); }
            weekday = p["weekday"].as_i64().unwrap_or(0);
        }
        let (open_r, done_r) = fetch_mac_reminders(hive, &mac);
        if let Some(arr) = open_r { reminders_v = Value::Array(arr); }
        done_rems_v = Value::Array(done_r);
    }
    if events_v.as_array().is_none_or(|a| a.is_empty()) && !cs_evs.is_empty() { events_v = json!(cs_evs); }
    if reminders_v.as_array().is_none_or(|a| a.is_empty()) && !cs_rems.is_empty() { reminders_v = json!(cs_rems); }
    let mut all_ev_for_cats = events_v.as_array().cloned().unwrap_or_default(); all_ev_for_cats.extend(cs_evs);
    let mut all_rem_for_cats = reminders_v.as_array().cloned().unwrap_or_default(); all_rem_for_cats.extend(cs_rems);
    let (avail_cals, avail_lists) = available_apple_categories(&all_ev_for_cats, &all_rem_for_cats, done_rems_v.as_array().map(Vec::as_slice).unwrap_or(&[]));
    let prev = planner_state(hive)["plan"].clone();
    let mut skip_titles: Vec<String> = prev["dismissed_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    for it in prev["items"].as_array().into_iter().flatten() {
        if matches!(s(&it["status"]).as_str(), "applied" | "dismissed") && !s(&it["title"]).is_empty() && !skip_titles.contains(&s(&it["title"])) { skip_titles.push(s(&it["title"])); }
    }
    skip_titles.truncate(40);
    let snap = snapshot(hive);
    let brief = crate::db::brief::compile_context_brief(hive, "", "", Some(2600));
    let person_ctx = person_context_digest(hive);
    let cmodel = coach_model(hive);
    let contacts = hive.db.all("select title as name, substr(value,1,140) as info from memory where tier='contact' and coalesce(archived_at,0)=0 order by coalesce(acks,0) desc, updated desc limit 24", &[]);
    let learning: Vec<Value> = snap["knowledge"].as_array().into_iter().flatten().take(14).map(|k| json!({"title": k["title"], "scope": k["scope"], "mastery": k["data"]["mastery"]})).collect();
    let bal_opps = balance_opportunities(snap["opportunities"].as_array().map(Vec::as_slice).unwrap_or(&[]), 3, 18);
    let prefs = planner_prefs(hive);
    let history = planner_history(hive);
    let hints = slippage_hints(&history);
    let local_hr = local_now.get(11..13).and_then(|h| h.parse::<i64>().ok()).unwrap_or(18);
    let target_day = if horizon_override == "today" || (horizon_override.is_empty() && local_hr < 11) { next_local_day(&local_now, &tz_off, 0) } else { next_local_day(&local_now, &tz_off, 1) };
    let active_model_items: Vec<Value> = cmodel["items"].as_array().into_iter().flatten()
        .filter(|m| { let vu = s(&m["valid_until"]); vu.is_empty() || vu >= target_day }).cloned().collect();
    let recent_thread: Vec<Value> = cmodel["thread"].as_array().into_iter().flatten().take(6).cloned().collect();
    let horizon = if horizon_override == "week" || horizon_override == "horizon" || (horizon_override.is_empty() && weekday > 0 && weekday == cfg["weekly_day"].as_i64().unwrap_or(1)) { "horizon" } else { "tomorrow" };
    let schema = json!({"type":"object","additionalProperties":false,"required":["coach_reply","should_update_plan","memory_ops","playbook_card","research_gaps","summary","daily_budget_note","horizon_days","blocks","reminders"],"properties":{
        "coach_reply":{"type":"string"}, "should_update_plan":{"type":"boolean"},
        "memory_ops":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["op","layer","scope","valid_until","domain","title","detail","supersedes_id"],"properties":{"op":{"type":"string","enum":["add","invalidate"]},"layer":{"type":"string","enum":["priority","pattern","constraint","playbook"]},"scope":{"type":"string","enum":["permanent","seasonal","override"]},"valid_until":{"type":"string"},"domain":{"type":"string"},"title":{"type":"string"},"detail":{"type":"string"},"supersedes_id":{"type":"string"}}}},
        "playbook_card":{"type":"object","additionalProperties":false,"required":["title","summary","steps","suggested_reminders"],"properties":{"title":{"type":"string"},"summary":{"type":"string"},"steps":{"type":"array","items":{"type":"string"}},"suggested_reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","notes","pillar"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"notes":{"type":"string"},"pillar":{"type":"string"}}}}}},
        "research_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","question","requires_auth"],"properties":{"domain":{"type":"string"},"question":{"type":"string"},"requires_auth":{"type":"boolean"}}}},
        "summary":{"type":"string"}, "daily_budget_note":{"type":"string"},
        "horizon_days":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["date","theme","focus"],"properties":{"date":{"type":"string"},"theme":{"type":"string"},"focus":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","pillar","notes"],"properties":{"title":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"notes":{"type":"string"}}}}}}},
        "blocks":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","start","end","calendar","pillar","rationale","notes","reminder_titles"],"properties":{"title":{"type":"string"},"start":{"type":"string"},"end":{"type":"string"},"calendar":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"},"reminder_titles":{"type":"array","items":{"type":"string"}}}}},
        "reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","list","priority","pillar","rationale","notes"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"list":{"type":"string"},"priority":{"type":"integer"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"}}}}
    }});
    let due_soon_rems: Vec<Value> = reminders_v.as_array().into_iter().flatten().filter(|r| { let d = s(&r["due"]); !d.is_empty() && d.get(0..10).unwrap_or("") <= target_day.as_str() }).cloned().collect();
    let steer_head = if steer_instruction.trim().is_empty() { String::new() } else { format!("LATEST OWNER MESSAGE TO LIFE COACH (HIGHEST PRIORITY — ANSWER DIRECTLY IN `coach_reply` AND OBEY EVERY CONSTRAINT LITERALLY):\n\"\"\"\n{}\n\"\"\"\n\n", steer_instruction.trim()) };
    let prompt = format!("{steer_head}You are Hive's holistic Personal Life Coach (Motivational Interviewing, WOOP/coping planning, COM-B real-world constraints — calendar blocks & reminders are downstream outputs, NOT the whole relationship):\n0. **DEEP KNOWLEDGE & OBEDIENCE:** Read `person_profile`, `behavioral_model`, `coach_model`, `coach_sources`, `recent_thread`, `existing_reminders`, and `HARD_OWNER_RULES` carefully! Obey EVERY duration, timing, removal, and focus constraint literally.\n1. **`coach_reply` (ultra-crisp, <= 45 words / <= 320 chars, 2-3 short `- ` bullets ONLY, ZERO prose walls):** Answer directly with practical low-friction steps and guilt-free bounce-back.\n2. **`memory_ops`:** Distill durable facts/priorities/weaknesses/constraints (`permanent`, `seasonal` with `valid_until`, or `override` for today/tomorrow only; `invalidate` to supersede).\n3. **`playbook_card`:** Populate 3-5 crisp actionable `steps` + optional `suggested_reminders` when advising on a concrete lifestyle/logistics routine (else `title:\"\"`).\n4. **`research_gaps`:** Emit concise `{{domain, question, requires_auth}}` for missing real-world facts. Set `requires_auth: true` ONLY for medical/banking/login-gated private portals; set `requires_auth: false` for public/local domains (rec center hours, local notes/books) so Hive looks them up automatically.\n5. **Schedule, Categories & Existing Reminders (`should_update_plan`):** Account for ALL `existing_reminders` (especially `existing_reminders_due_soon` already due on `{target_day}` or overdue) and NEVER duplicate any existing reminder! For every block in `blocks`, pick the best-matching existing calendar name from `available_calendars` (fall back to `\"Hive\"` only if none fits). For every reminder in `reminders`, pick the best-matching existing list from `available_reminder_lists`. Emit 4-5 `horizon_days`, 5-8 breathable `blocks` for `{target_day}` (zero overlap with `existing_events`, ISO-8601 with seconds + exact `tz_offset`), and 3-6 crisp `reminders` linked via `reminder_titles`.");
    let input = json!({"now_ms": now(), "local_now": local_now, "target_day": target_day, "tz": tz, "tz_offset": tz_off, "horizon": horizon, "steer_instruction": steer_instruction, "HARD_OWNER_RULES": prefs, "coach_model": active_model_items, "coach_sources": cmodel["sources"], "recent_thread": recent_thread, "person_profile": person_ctx, "slippage_hints": hints, "checkin_history": history.iter().take(12).collect::<Vec<_>>(), "owner_notes_highest_priority": list_kind(hive, "note", 15), "personal_brief": brief["brief_text"], "goals": snap["goals"], "signals": snap["signals"], "learning_tree": learning, "contacts": contacts, "balanced_opportunities": bal_opps, "action_defaults": list_kind(hive, "action_default", 24), "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "existing_events": events_v, "existing_reminders": reminders_v, "existing_reminders_due_soon": due_soon_rems, "previous_plan_items": prev["items"].clone(), "skip_titles": skip_titles}).to_string();
    match runner::plan(&eng, hive.repo.as_deref().unwrap_or(&hive.state), &hive.state, runner::PlanOpts { prompt: &prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 180, read_only: true }) {
        Ok((plan, _)) => {
            let ts = now();
            let reply_txt = short(&s(&plan["coach_reply"]), 420);
            let saved_mem = apply_coach_memory_ops(hive, plan["memory_ops"].as_array().map(Vec::as_slice).unwrap_or(&[]));
            let gaps = dispatch_research_gaps(hive, plan["research_gaps"].as_array().map(Vec::as_slice).unwrap_or(&[]));
            let pb_title = s(&plan["playbook_card"]["title"]).trim().to_string();
            let playbook = if pb_title.is_empty() { Value::Null } else { plan["playbook_card"].clone() };
            let mut cm = coach_model(hive);
            if !reply_txt.is_empty() || !steer_instruction.is_empty() {
                let mut th = cm["thread"].as_array().cloned().unwrap_or_default();
                th.insert(0, json!({"at": ts, "user": short(steer_instruction.trim(), 600), "coach": reply_txt, "saved": saved_mem, "playbook": playbook, "gaps": gaps}));
                th.truncate(12);
                cm["thread"] = Value::Array(th);
            }
            cm["last_reply"] = json!(reply_txt);
            cm["last_playbook"] = playbook;
            cm["last_gaps"] = Value::Array(gaps);
            cm["last_at"] = json!(ts);
            let _ = save_coach_model(hive, &cm);
            let has_prev = prev["items"].as_array().is_some_and(|a| !a.is_empty());
            let should_upd = plan["should_update_plan"].as_bool().unwrap_or(true) || !has_prev;
            let mut count = 0usize;
            if should_upd {
                let mut items = Vec::new();
                for (i, b) in plan["blocks"].as_array().into_iter().flatten().take(10).enumerate() {
                    let (title, start, end) = (s(&b["title"]).trim().to_string(), normalize_iso(&s(&b["start"]), &tz_off), normalize_iso(&s(&b["end"]), &tz_off));
                    if !title.is_empty() && !start.is_empty() && !end.is_empty() {
                        let raw_cal = s(&b["calendar"]).trim().to_string();
                        let cal = avail_cals.iter().find(|c| c.eq_ignore_ascii_case(&raw_cal)).cloned().unwrap_or_else(|| if raw_cal.is_empty() { "Hive".into() } else { raw_cal });
                        let rts: Vec<String> = b["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(|x| x.trim().to_string())).filter(|x| !x.is_empty()).collect();
                        items.push(json!({"id": format!("cal-{}", i + 1), "kind": "calendar", "title": short(&title, 72), "start": start, "end": end, "calendar": cal, "pillar": s(&b["pillar"]), "category": s(&b["pillar"]), "rationale": short(&s(&b["rationale"]), 160), "notes": short(&s(&b["notes"]), 320), "reminder_titles": rts, "reminder_ids": [], "included": true, "status": "pending", "external_id": ""}));
                    }
                }
                resolve_overlaps(&mut items, events_v.as_array().map(Vec::as_slice).unwrap_or(&[]), &tz_off);
                let ex_rems = reminders_v.as_array().map(Vec::as_slice).unwrap_or(&[]);
                for (i, r) in plan["reminders"].as_array().into_iter().flatten().take(8).enumerate() {
                    let title = s(&r["title"]).trim().to_string();
                    if title.is_empty() || ex_rems.iter().any(|er| s(&er["title"]).trim().eq_ignore_ascii_case(&title) || title_overlap(&s(&er["title"]), &title) >= 0.72) { continue; }
                    let due = { let d = s(&r["due"]); if d.trim().is_empty() { String::new() } else { normalize_iso(&d, &tz_off) } };
                    let raw_lst = s(&r["list"]).trim().to_string();
                    let lst = avail_lists.iter().find(|l| l.eq_ignore_ascii_case(&raw_lst)).cloned().unwrap_or(raw_lst);
                    items.push(json!({"id": format!("rem-{}", i + 1), "kind": "reminder", "title": short(&title, 64), "due": due, "list": lst, "priority": r["priority"].as_i64().unwrap_or(5).clamp(0, 9), "pillar": s(&r["pillar"]), "rationale": short(&s(&r["rationale"]), 160), "notes": short(&s(&r["notes"]), 320), "block_id": "", "included": true, "status": "pending", "external_id": ""}));
                }
                link_blocks_and_reminders(&mut items);
                let hdays: Vec<Value> = plan["horizon_days"].as_array().into_iter().flatten().take(7).enumerate().map(|(di, d)| {
                    let focus: Vec<Value> = d["focus"].as_array().into_iter().flatten().take(5).enumerate().map(|(fi, f)| json!({"id": format!("f-{di}-{fi}"), "title": short(&s(&f["title"]), 72), "pillar": s(&f["pillar"]), "notes": short(&s(&f["notes"]), 240)})).collect();
                    json!({"date": s(&d["date"]), "theme": short(&s(&d["theme"]), 36), "focus": focus})
                }).collect();
                count = items.len();
                let steered_at = if !steer_instruction.trim().is_empty() { ts } else { prev["steered_at"].as_i64().unwrap_or(0) };
                let _ = save_plan_object(hive, "proposed", &json!({"horizon": horizon, "target_day": target_day, "summary": short(&s(&plan["summary"]), 180), "daily_budget_note": short(&s(&plan["daily_budget_note"]), 110), "tz": tz, "tz_offset": tz_off, "local_now": local_now, "generated_at": ts, "steered_at": steered_at, "applied_at": 0, "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "horizon_days": hdays, "items": items, "existing_events": events_v, "existing_reminders": reminders_v, "completed_reminders": done_rems_v, "dismissed_titles": skip_titles}));
                if s(&cfg["mode"]) == "auto" && steer_instruction.is_empty() && !items.is_empty() { let _ = apply_life_plan(hive, None); }
            }
            let _ = save_planner_config(hive, &json!({"last_run_at": ts, "last_error": ""}));
            json!({"ok": true, "count": count, "updated_plan": should_upd})
        }
        Err(e) => { let _ = save_planner_config(hive, &json!({"last_error": e})); json!({"ok": false, "error": e}) }
    }
}

pub fn update_plan_items(hive: &Hive, body: &Value) -> Result<Value, String> {
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if let Some(hdays) = body["horizon_days"].as_array() { data["horizon_days"] = Value::Array(hdays.clone()); }
    if let Some(items) = body["items"].as_array() { data["items"] = Value::Array(items.clone()); }
    else if let Some(it) = body["item"].as_object() {
        let id = it.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let arr = data["items"].as_array_mut().ok_or("Invalid plan items.")?;
        if let Some(ex) = arr.iter_mut().find(|x| s(&x["id"]) == id) { *ex = Value::Object(it.clone()); } else { arr.push(Value::Object(it.clone())); }
    } else if !s(&body["delete_id"]).is_empty() {
        let did = s(&body["delete_id"]);
        if let Some(arr) = data["items"].as_array_mut() { arr.retain(|x| s(&x["id"]) != did); }
    }
    let prev_st = s(&row["status"]);
    let st = if data["items"].as_array().is_some_and(|a| a.iter().any(|x| matches!(s(&x["status"]).as_str(), "pending" | "proposed"))) { "proposed" } else { prev_st.as_str() };
    let _ = save_plan_object(hive, st, &data)?;
    hive.bump();
    Ok(json!({"ok": true}))
}

pub fn checkin_plan_item(hive: &Hive, item_id: &str, outcome: &str, obstacle: &str) -> Result<Value, String> {
    let oc = match outcome.trim() { "done" | "partial" | "moved" => outcome.trim(), _ => return Err("Use done, partial, or moved.".into()) };
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut matched = None;
    let obs = obstacle.trim();
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["id"]) == item_id.trim() {
            it["checkin"] = json!(oc); it["checkin_at"] = json!(now());
            if !obs.is_empty() { it["obstacle"] = json!(short(obs, 60)); }
            matched = Some(it.clone());
        }
    }
    if let Some(it) = matched { record_checkin_history(hive, &it, oc, if obs.is_empty() { "manual" } else { obs }); }
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?;
    hive.bump();
    Ok(json!({"ok": true, "outcome": oc}))
}

pub fn reconcile_completed_reminders(hive: &Hive, data: &mut Value, completed: &[Value]) -> usize {
    let mut auto_done = 0usize;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["kind"]) != "reminder" || !s(&it["checkin"]).is_empty() { continue; }
        let (ext, title) = (s(&it["external_id"]), s(&it["title"]));
        let hit = completed.iter().any(|r| (!ext.is_empty() && s(&r["external_id"]) == ext) || title_overlap(&s(&r["title"]), &title) >= 0.75);
        if hit {
            it["checkin"] = json!("done"); it["checkin_at"] = json!(now()); it["proof"] = json!("apple_reminders");
            record_checkin_history(hive, it, "done", "apple_reminders");
            auto_done += 1;
        }
    }
    auto_done
}

pub fn sync_planner_proofs(hive: &Arc<Hive>) -> Result<Value, String> {
    let Some(row) = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(json!({"ok": true, "auto_done": 0})); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut completed = Vec::new();
    if let Some(mac) = online_mac_node(hive) {
        let (open_r, done_r) = fetch_mac_reminders(hive, &mac);
        if let Some(arr) = open_r { data["existing_reminders"] = Value::Array(arr); }
        if !done_r.is_empty() { completed = done_r; data["completed_reminders"] = Value::Array(completed.clone()); }
    }
    let auto_done = reconcile_completed_reminders(hive, &mut data, &completed);
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?;
    hive.bump();
    Ok(json!({"ok": true, "auto_done": auto_done, "proofs": passive_proofs(hive)}))
}

pub fn passive_proofs(hive: &Hive) -> Value {
    let recent_pulse: Vec<Value> = latest_obj(hive, "life_pulse")["events"].as_array().cloned().unwrap_or_default().into_iter().rev().take(6).collect();
    let done_tasks = hive.db.all("select title, updated from tasks where status='done' and updated>=? and lower(title) not like 'index my life%' order by updated desc limit 8", args!(now() - 2 * 86_400_000));
    let done_rems = latest_obj(hive, "life_plan")["completed_reminders"].as_array().cloned().unwrap_or_default();
    let health_focus = hive.db.all("select title, scope, substr(data_json,1,180) as detail, updated from objects where kind='life_signal' and status not in ('deleted','archived') order by updated desc limit 4", &[]);
    let history = planner_history(hive);
    let (mut d, mut p, mut m) = (0usize, 0usize, 0usize);
    for e in &history { match s(&e["outcome"]).as_str() { "done" => d += 1, "partial" => p += 1, "moved" => m += 1, _ => {} } }
    json!({"sleep_wake": recent_pulse, "completed_work": done_tasks, "completed_reminders": done_rems, "health_focus": health_focus, "history_stats": {"done": d, "partial": p, "moved": m}, "slippage_hints": slippage_hints(&history)})
}

pub fn apply_life_plan(hive: &Arc<Hive>, selected_ids: Option<&[String]>) -> Result<Value, String> {
    let mac = online_mac_node(hive).ok_or("Connect your Mac so Hive can write to Apple Calendar & Reminders.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan to apply.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (mut applied_cal, mut applied_rem, mut failed) = (0usize, 0usize, 0usize);
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if !matches!(s(&it["status"]).as_str(), "pending" | "proposed") || it["included"] == false { continue; }
        if selected_ids.is_some_and(|w| !w.iter().any(|x| x == &s(&it["id"]))) { it["status"] = json!("skipped"); continue; }
        let req = if s(&it["kind"]) == "calendar" {
            json!({"action":"create_event","title":s(&it["title"]),"calendar":if s(&it["calendar"]).is_empty() { "Hive".into() } else { s(&it["calendar"]) },"start":s(&it["start"]),"end":s(&it["end"]),"notes":s(&it["notes"])})
        } else {
            json!({"action":"create_reminder","title":s(&it["title"]),"list":s(&it["list"]),"due":s(&it["due"]),"priority":it["priority"].as_i64().unwrap_or(5),"notes":s(&it["notes"])})
        };
        match hive.call_node(&mac, "mac_apple", &req, 0, 25) {
            Ok(r) if r["error"].is_null() => { it["status"] = json!("applied"); it["external_id"] = json!(s(&r["external_id"])); if s(&it["kind"]) == "calendar" { applied_cal += 1; } else { applied_rem += 1; } }
            Ok(r) => { it["error"] = json!(short(&s(&r["error"]), 160)); failed += 1; }
            Err(e) => { it["error"] = json!(short(&e, 160)); failed += 1; }
        }
    }
    data["applied_at"] = json!(now());
    let _ = save_plan_object(hive, if applied_cal + applied_rem > 0 { "applied" } else { "proposed" }, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "applied_calendar": applied_cal, "applied_reminders": applied_rem, "failed": failed}))
}

pub fn revert_applied_item(it: &mut Value) {
    it["status"] = json!("proposed"); it["external_id"] = json!("");
    if it.get("apple_id").is_some() { it["apple_id"] = json!(""); }
}

pub fn undo_life_plan(hive: &Arc<Hive>, item_ids: Option<&[String]>) -> Result<Value, String> {
    let mac = online_mac_node(hive).ok_or("Connect your Mac to undo synced Calendar & Reminders items.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No Life Plan to undo.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut deleted = 0usize;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        let ext = { let a = s(&it["external_id"]); if a.is_empty() { s(&it["apple_id"]) } else { a } };
        if s(&it["status"]) != "applied" || ext.is_empty() || item_ids.is_some_and(|w| !w.iter().any(|x| x == &s(&it["id"]))) { continue; }
        let act = if s(&it["kind"]) == "calendar" { "delete_event" } else { "delete_reminder" };
        if hive.call_node(&mac, "mac_apple", &json!({"action": act, "external_id": ext}), 0, 25).is_ok() { revert_applied_item(it); deleted += 1; }
    }
    let left = data["items"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["status"]) == "applied"));
    if !left { data["applied_at"] = json!(0); }
    let _ = save_plan_object(hive, if left { "applied" } else { "proposed" }, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "deleted": deleted}))
}

pub fn dismiss_life_plan(hive: &Hive, item_id: &str) -> Result<(), String> {
    let Some(row) = hive.db.get("select data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(()); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut dis: Vec<String> = data["dismissed_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let w = item_id.trim();
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if matches!(s(&it["status"]).as_str(), "pending" | "proposed") && (w.is_empty() || s(&it["id"]) == w) {
            it["status"] = json!("dismissed");
            if !s(&it["title"]).is_empty() && !dis.contains(&s(&it["title"])) { dis.push(s(&it["title"])); }
        }
    }
    dis.truncate(40); data["dismissed_titles"] = json!(dis);
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|x| matches!(s(&x["status"]).as_str(), "pending" | "proposed")));
    let _ = save_plan_object(hive, if pending { "proposed" } else { "dismissed" }, &data)?;
    hive.bump();
    Ok(())
}

pub fn link_blocks_and_reminders(items: &mut [Value]) {
    let rems: Vec<(String, String, String)> = items.iter().filter(|i| s(&i["kind"]) == "reminder")
        .map(|r| (s(&r["id"]), s(&r["title"]), s(&r["pillar"]))).collect();
    let mut rem_to_block: std::collections::HashMap<String, String> = Default::default();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (bid, blob, bp) = (s(&it["id"]), format!("{} {}", s(&it["title"]), s(&it["notes"])), s(&it["pillar"]));
        let explicit: Vec<String> = it["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let mut rids = Vec::new();
        for (rid, rtitle, rp) in &rems {
            let hit = explicit.iter().any(|et| et.eq_ignore_ascii_case(rtitle) || title_overlap(et, rtitle) >= 0.6)
                || title_overlap(&blob, rtitle) >= 0.5
                || (!bp.is_empty() && bp == *rp && title_overlap(&blob, rtitle) >= 0.34);
            if hit && !rids.contains(rid) { rids.push(rid.clone()); rem_to_block.entry(rid.clone()).or_insert_with(|| bid.clone()); }
        }
        it["reminder_ids"] = json!(rids);
    }
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "reminder") {
        if let Some(bid) = rem_to_block.get(&s(&it["id"])) { it["block_id"] = json!(bid); }
    }
}

pub fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(|w| w.to_ascii_lowercase()).collect() };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn goal_graph_mastery_tree_quizzes_and_action_native_opportunities_work_end_to_end() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let g = ops::put_object(&hive, &json!({"kind":"life_goal","scope":"research","title":"Publish systems paper","data":{"horizon":"medium","commitments":["Draft eval section","Find travel funding"]}})).unwrap();
        let _sig = ops::put_object(&hive, &json!({"kind":"life_signal","scope":"time_energy","title":"Weekly focus allocation","data":{"summary":"14h deep work vs 20h target"}})).unwrap();
        let k1 = ops::put_object(&hive, &json!({"kind":"knowledge_node","scope":"math","title":"Linear Algebra","data":{"concept_id":"lin_alg","prerequisites":[],"mastery":0.6,"stability_days":2.0,"probes":[{"q":"When is A^T A positive definite?","answer_hint":"Full column rank"}]}})).unwrap();
        let _k2 = ops::put_object(&hive, &json!({"kind":"knowledge_node","scope":"ml","title":"Spectral Methods","data":{"concept_id":"spectral","prerequisites":["lin_alg"],"mastery":0.2}})).unwrap();
        let opp = ops::put_object(&hive, &json!({"kind":"opportunity","scope":"research","title":"Follow up on travel funding","data":{"action_kind":"email","priority":90,"rationale":"Deadline next week","draft":{"to":"grants@example.org","subject":"Travel funding inquiry","body":"Hello..."}}})).unwrap();
        let q1 = record_quiz_attempt(&hive, &json!({"node_id": k1["id"], "outcome": "effortless", "answer": "When columns are linearly independent"})).unwrap();
        assert!(q1["mastery"].as_f64().unwrap() >= 0.82 && q1["unlocked"].as_array().unwrap().iter().any(|v| v == "Spectral Methods"));
        let q2 = record_quiz_attempt(&hive, &json!({"node_id": k1["id"], "outcome": "missed"})).unwrap();
        assert!(q2["mastery"].as_f64().unwrap() < 0.5 && q2["stability_days"].as_f64().unwrap() == 1.0);
        let ex = execute_opportunity(&hive, &json!({"id": opp["id"], "action_kind": "email", "to": "grants@example.org", "subject": "Updated subject", "body": "Edited body"})).unwrap();
        let ltid = ex["task_id"].as_i64().unwrap();
        assert!(ltid > 0 && ex["status"] == "in_progress");
        complete_linked_opportunity(&hive, ltid, "Email sent cleanly");
        assert_eq!(s(&hive.db.get("select status from objects where id=?", args!(opp["id"].clone())).unwrap()["status"]), "done");
        let act = handle_action(&hive, &json!({"kind": "life_quiz", "node_id": k1["id"], "outcome": "solid"})).unwrap();
        assert!(act["ok"] == true && act["snapshot"]["summary"]["goals"] == 1);
        assert_eq!(hive.db.get("select count(*) as n from tasks where title='Life OS'", &[]).and_then(|r| r["n"].as_i64()), Some(0));
        let html = render_workspace_html(&snapshot(&hive));
        assert!(html.contains("Multi-Horizon Goal Graph") && html.contains("Prerequisite Mastery Tree") && html.contains("Action Queue") && html.contains("life_quiz") && html.contains("life_act") && !html.contains("#fff"));
        let hits = crate::memory::search(&hive.db, "Linear Algebra systems paper", "", 6);
        assert!(hits.iter().any(|h| h["tier"] == "life_goal" && h["object_id"] == g["id"]));
        assert_eq!(planner_config(&hive)["mode"], json!("propose"));
        let c1 = handle_action(&hive, &json!({"kind": "planner_config", "mode": "auto", "interval_hours": 8})).unwrap();
        assert_eq!((&c1["config"]["mode"], &c1["life_planner"]["interval_hours"]), (&json!("auto"), &json!(8)));
        assert_eq!(normalize_iso("2026-12-18T08:30", "-06:00"), "2026-12-18T08:30:00-06:00");
        save_plan_object(&hive, "proposed", &json!({"summary":"Gym + bill","generated_at":now(),"applied_at":0,"items":[{"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T08:00:00-06:00","end":"2026-12-18T09:00:00-06:00","status":"pending","external_id":""}],"dismissed_titles":[]})).unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("proposed"));
        dismiss_life_plan(&hive, "cal-1").unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("dismissed"));
        assert!(title_overlap("Clear Urgent Legal, Insurance & Billing Alerts (UWCU, PA MDJ)", "Clear P99 Legal, Insurance & Billing Alerts (UWCU, PA MDJ)") >= 0.70);
        // Deterministic conflict solver shifts colliding blocks cleanly past existing Apple Calendar events.
        let mut blks = vec![json!({"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T10:00:00-06:00","end":"2026-12-18T11:00:00-06:00"})];
        resolve_overlaps(&mut blks, &[json!({"start":"2026-12-18T09:30:00-06:00","end":"2026-12-18T10:30:00-06:00"})], "-06:00");
        assert!(s(&blks[0]["start"]).starts_with("2026-12-18T10:30") || s(&blks[0]["start"]).starts_with("2026-12-18T10:45"), "got {}", blks[0]["start"]);
        // Anti-urgency-hijack: admin alerts capped so club & health stay visible.
        let raw_opps = vec![json!({"status":"open","scope":"finance_subs","title":"Pay bill A","data":{}}), json!({"status":"open","scope":"finance_subs","title":"Pay bill B","data":{}}), json!({"status":"open","scope":"club_campus","title":"Post winter club kickoff","data":{}})];
        let bal = balance_opportunities(&raw_opps, 1, 10);
        assert_eq!(bal.len(), 2);
        assert!(bal.iter().any(|o| s(&o["scope"]) == "club_campus"));
        let pref = add_planner_pref(&hive, "Semester ended: drop WiTri, use solo gym & swim", "always").unwrap();
        assert_eq!(planner_prefs(&hive).len(), 1);
        delete_planner_pref(&hive, &s(&pref["id"])).unwrap();
        assert_eq!(planner_prefs(&hive).len(), 0);
        checkin_plan_item(&hive, "cal-1", "done", "").unwrap();
        // Slippage feedback loop learns recurring moved/partial slots and feeds hints into future plans.
        let hist = vec![
            json!({"pillar":"health","start_hour":19,"outcome":"moved"}),
            json!({"pillar":"health","start_hour":19,"outcome":"partial"}),
            json!({"pillar":"club","start_hour":14,"outcome":"done"}),
        ];
        let hints = slippage_hints(&hist);
        assert_eq!(hints.len(), 1);
        assert!(hints[0].contains("health around 19:00"));
        // Passive triangulation reconciles completed Apple Reminders automatically.
        let mut pdata = json!({"items":[{"id":"rem-1","kind":"reminder","title":"Pay UWCU Visa","external_id":"ek-1","status":"applied"}]});
        assert_eq!(reconcile_completed_reminders(&hive, &mut pdata, &[json!({"external_id":"ek-1","title":"Pay UWCU Visa","completed":true})]), 1);
        assert_eq!((&pdata["items"][0]["checkin"], &pdata["items"][0]["proof"]), (&json!("done"), &json!("apple_reminders")));
        assert!(passive_proofs(&hive)["history_stats"]["done"].as_u64().unwrap_or(0) >= 1);
        // Bidirectional block <-> reminder linking resolves both explicit reminder_titles and text/pillar overlap.
        let mut linked = vec![
            json!({"id":"cal-1","kind":"calendar","title":"Free-Window Banking & Bills","pillar":"admin","notes":"Pay UWCU Visa and check Chase payment letter","reminder_titles":["Pay UWCU Visa"]}),
            json!({"id":"rem-1","kind":"reminder","title":"Pay UWCU Visa","pillar":"admin"}),
            json!({"id":"rem-2","kind":"reminder","title":"Check Chase payment letter","pillar":"admin"}),
        ];
        link_blocks_and_reminders(&mut linked);
        assert_eq!(linked[0]["reminder_ids"], json!(["rem-1", "rem-2"]));
        assert_eq!((&linked[1]["block_id"], &linked[2]["block_id"]), (&json!("cal-1"), &json!("cal-1")));
        // Durable planner pref saves untruncated (>240 chars) AND syncs into Knowledge Base profile memory.
        let long_pref = "Future break plan: ".to_string() + &"record podcast episodes, reach out to club leads, visit friends in Chicago, ".repeat(5);
        let saved_p = add_planner_pref(&hive, &long_pref, "always").unwrap();
        assert!(s(&saved_p["text"]).len() > 260);
        assert!(!crate::memory::search(&hive.db, "visit friends Chicago podcast", "profile", 4).is_empty());
        // Automatic bi-temporal coach memory skips one-day overrides, saves permanent/seasonal, and supports 1-click Undo.
        let saved = apply_coach_memory_ops(&hive, &[
            json!({"op":"add","layer":"constraint","scope":"permanent","valid_until":"","domain":"health","title":"Nick gym closes 9pm","detail":"Plan workouts by 7:30pm","supersedes_id":""}),
            json!({"op":"add","layer":"priority","scope":"override","valid_until":"2026-12-18","domain":"health","title":"Skip legs today","detail":"Sore knee","supersedes_id":""}),
        ]);
        assert_eq!(saved.len(), 1);
        assert_eq!(coach_model(&hive)["items"].as_array().unwrap().len(), 1);
        delete_coach_model_item(&hive, &s(&saved[0]["id"])).unwrap();
        assert!(coach_model(&hive)["items"].as_array().unwrap().is_empty());
        // Concurrent steering queues instead of dropping when a cycle is already running.
        queue_pending_steer("tomorrow".into(), "Keep podcast upload to 20 min".into());
        queue_pending_steer("".into(), "Add grocery prep ideas".into());
        let queued = PENDING_STEER.lock().unwrap().take().unwrap();
        assert!(queued.1.contains("20 min") && queued.1.contains("grocery prep"));
        // Public/local lookup gaps auto-dispatch index_gap while private/medical/banking portals stay manual.
        assert!(!gap_requires_auth("fitness", "Rec center winter break hours") && gap_requires_auth("medical", "Check MyChart counselor notes") && gap_requires_auth("finance", "Check Chase credit card statement"));
        let gaps = dispatch_research_gaps(&hive, &[json!({"domain":"fitness","question":"Rec center winter hours","requires_auth":false}), json!({"domain":"medical","question":"MyChart lab results","requires_auth":false})]);
        assert_eq!((&gaps[0]["auto_dispatched"], &gaps[1]["requires_auth"], &gaps[1]["auto_dispatched"]), (&json!(true), &json!(true), &json!(false)));
        assert!(hive.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap' and scope='fitness'", &[]).is_some());
        assert!(hive.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap' and scope='medical'", &[]).is_none());
        // Editable Coach sources persist in coach_model, mirror into KB memory, and hydrate calendar_sync categories/reminders.
        let srcs = save_coach_sources(&hive, &[json!("Apple Reminders"), json!("Discord"), json!("Past Meeting Notes")]).unwrap();
        assert_eq!(srcs.len(), 3);
        assert!(!crate::memory::search(&hive.db, "Discord Past Meeting Notes", "profile", 4).is_empty());
        let _ = ops::put_object(&hive, &json!({"kind":"calendar_sync","scope":"apple","status":"open","title":"Apple","data":{"events":[{"title":"Club","calendar":"Club"},{"title":"Holiday","calendar":"US Holidays"}],"reminders":[{"external_id":"r-1","title":"Submit budget","list":"Club","due":"2026-12-19T10:00:00-06:00"}]}})).unwrap();
        let st = planner_state(&hive);
        assert_eq!(st["plan"]["available_calendars"], json!(["Club"]));
        assert_eq!(st["plan"]["available_reminder_lists"], json!(["Club"]));
        assert_eq!(st["plan"]["existing_reminders"].as_array().unwrap().len(), 1);
        complete_existing_reminder(&hive, "r-1", "Submit budget").unwrap();
        assert!(planner_state(&hive)["plan"]["existing_reminders"].as_array().unwrap().is_empty());
        // Undo Sync reverts synced items back to proposed (clearing external_id/apple_id) instead of deleting the draft.
        let mut applied_item = json!({"id":"cal-1","status":"applied","external_id":"ek-9","apple_id":"ek-9"});
        revert_applied_item(&mut applied_item);
        assert_eq!((&applied_item["status"], &applied_item["external_id"], &applied_item["apple_id"]), (&json!("proposed"), &json!(""), &json!("")));
    }
}
