//! Generalized Personal-OS Engine: owner-agnostic Goal & Responsibility Graph (`life_goal`),
//! Signal Lenses (`life_signal`), Prerequisite Knowledge Tree & Quizzes (`knowledge_node`),
//! and Action-Native Opportunities (`opportunity` with inline editors & auto check-off).
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};

// Serialize Calendar mutations across simultaneous clients and auto-apply.
pub(crate) static PLAN_WRITE: Mutex<()> = Mutex::new(());
static PLANNER_RUNNING: AtomicBool = AtomicBool::new(false);
static PENDING_STEER: Mutex<std::collections::VecDeque<(String, String)>> = Mutex::new(std::collections::VecDeque::new());
static ACTIVE_STEER: Mutex<Option<(i64, String)>> = Mutex::new(None);
const MAX_COACH_MSG_CHARS: usize = 32_000;

pub fn pending_coach_messages() -> Vec<Value> {
    let ts = now();
    let mut out: Vec<Value> = ACTIVE_STEER.lock().unwrap().iter().filter(|(_, m)| { let t = m.trim(); !t.is_empty() && !t.starts_with("Review this ") }).map(|(at, m)| json!({"at": *at, "user": m.trim(), "coach": ""})).collect();
    for (i, (_, m)) in PENDING_STEER.lock().unwrap().iter().enumerate() { let t = m.trim(); if !t.is_empty() && !t.starts_with("Review this ") { out.push(json!({"at": ts + (i as i64) + 1, "user": t, "coach": ""})); } }
    out
}

pub(crate) fn list_kind(hive: &Hive, kind: &str, limit: i64) -> Vec<Value> {
    hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind=? and status not in ('deleted','archived') order by updated desc, id desc limit ?", args!(kind, limit))
        .iter().map(|r| json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"updated":r["updated"],"data":serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}))})).collect()
}

pub fn snapshot(hive: &Hive) -> Value {
    let known = crate::db::life_coach_ext::known_owner_titles(hive);
    let (goals, signals, knowledge) = (list_kind(hive, "life_goal", 80), list_kind(hive, "life_signal", 60), list_kind(hive, "knowledge_node", 120));
    let mut opps: Vec<Value> = list_kind(hive, "opportunity", 80).into_iter().filter(|o| crate::db::life_coach_ext::is_genuine_unknown_opportunity(o, &known)).collect();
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
    let unlocked: Vec<String> = all.iter().filter(|n| { let prs: Vec<&str> = n["data"]["prerequisites"].as_array().into_iter().flatten().filter_map(Value::as_str).collect(); prs.iter().any(|p| p.eq_ignore_ascii_case(&my_cid)) && prs.iter().all(|p| m_of(p) >= 0.75) }).map(|n| s(&n["title"])).collect();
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
    let prep = s(&data["prep_prompt"]);
    let prep_line = if prep.trim().is_empty() { String::new() } else { format!("\nPrep instructions: {}", prep.trim()) };
    let prompt = match kind.as_str() {
        "email" | "outreach" => format!("Execute this owner-approved {kind} from Hive Life OS and mark object #{oid} done once sent:\nTo: {}\nSubject: {}\nBody:\n{}\nNotes: {}{prep_line}", str_d("to"), str_d("subject"), str_d("body"), str_d("notes")),
        "reminder" | "calendar" => format!("Execute this owner-approved {kind} via `mac_apple` (or connected calendar/reminders) and mark object #{oid} done:\nTitle: {title}\nDetails: {}{prep_line}", data["draft"]),
        _ => format!("Prepare materials and execute this owner-approved discovery from Hive Life OS, marking object #{oid} done once verified:\nTitle: {title}\nContext: {data}{prep_line}"),
    };
    let mut sreq = json!({"title": short(&title, 72), "prompt": prompt, "node": "life_os", "approved_draft": true});
    if !s(&body["run_at"]).trim().is_empty() { sreq["run_at"] = json!(s(&body["run_at"]).trim()); }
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
            let raw_inst = { let a = s(&body["instruction"]); if a.trim().is_empty() { s(&body["message"]) } else { a } }.trim().to_string();
            let mut atts: Vec<String> = body["attachments"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::trim).filter(|x| !x.is_empty()).map(String::from)).collect();
            for line in raw_inst.lines() {
                if let Some(p) = line.trim().strip_prefix("Attachment:").map(str::trim).filter(|x| !x.is_empty()) {
                    if !atts.iter().any(|e| e == p) { atts.push(p.to_string()); }
                }
            }
            let mut inst = raw_inst;
            for p in &atts { if !inst.contains(p) { if !inst.is_empty() { inst.push_str("\n\n"); } inst.push_str(&format!("Attachment: {p}")); } }
            if inst.is_empty() { return Err("Tell your Life Coach what's on your mind.".into()); }
            add_planner_pref(hive, &inst, "always")?;
            crate::db::manager::emit_event(hive, "coach_feedback", "life_coach", 0, &short(&inst, 200));
            let hz = s(&body["horizon"]).trim().to_ascii_lowercase();
            let mut pending = PENDING_STEER.lock().unwrap();
            let queued = PLANNER_RUNNING.swap(true, Ordering::SeqCst);
            if queued { pending.push_back((hz, inst)); }
            else { *ACTIVE_STEER.lock().unwrap() = Some((now(), inst.clone())); let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, &hz, &inst); }); }
            drop(pending); hive.bump();
            json!({"ok": true, "running": true, "queued": queued, "attachments": atts.len()})
        }
        "coach_say" | "coach_message" => say_as_coach(hive, &if !s(&body["message"]).trim().is_empty() { s(&body["message"]) } else { s(&body["text"]) }, &s(&body["title"]))?,
        "coach_open_logs" => json!({"ok": true}),
        "stage_thought" => {
            let text = s(&body["text"]).trim().to_string();
            if text.is_empty() { return Err("Nothing to stage.".into()); }
            let tid = body["task_id"].as_i64().unwrap_or(0);
            let title = { let t = s(&body["title"]).trim().to_string(); if t.is_empty() { short(&text, 72) } else { short(&t, 72) } };
            let dup = list_kind(hive, "note", 40).iter().any(|n| (tid > 0 && n["data"]["task_id"].as_i64() == Some(tid)) || s(&n["data"]["text"]).trim().eq_ignore_ascii_case(&text));
            if !dup { let _ = ops::put_object(hive, &json!({"kind": "note", "scope": "thought", "status": "open", "title": title, "data": {"text": text, "task_id": tid, "_origin": {"source": "Hive thought", "task_id": tid, "recorded_at": now()}}})); }
            let inst = format!("Review this jotted thought and ONLY if it states a concrete action I want to do, stage a matching reminder and time block with verbatim provenance for my review (do not auto-sync): \"{}\"", short(&text, 360));
            let mut pending = PENDING_STEER.lock().unwrap();
            let queued = PLANNER_RUNNING.swap(true, Ordering::SeqCst);
            if queued { pending.push_back((String::new(), inst)); }
            else { let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, "", &inst); }); }
            drop(pending); hive.bump();
            json!({"ok": true, "running": true, "queued": queued})
        }
        "coach_investigate" => {
            let (dom, q) = (s(&body["domain"]).trim().to_string(), s(&body["question"]).trim().to_string());
            if q.is_empty() { return Err("Missing research question.".into()); }
            let prompt = format!("Targeted Life Coach lookup for domain '{}': investigate and verify the answer using my local files/notes/browser/web tools, then save concise verified facts to Hive Knowledge Base (`memory` or `objects`) so Life Coach can use them immediately:\n\n{}", if dom.is_empty() { "personal" } else { &dom }, q);
            json!({"ok": true, "task_id": dispatch_life_coach_lookup(hive, if dom.is_empty() { &q } else { &dom }, &prompt, true)?})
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
            let prompt = "Read-only closed-loop check for today's Life Coach check-in: check my iPhone health / workouts & sleep (`phone_*`) and Mac screen time / focus activity (`mac_input`/`mac_shell`) without stealing focus unless needed, then record a brief `life_signal` summary of today's real activity and sleep so Life Coach reflects reality.";
            json!({"ok": true, "task_id": dispatch_life_coach_lookup(hive, "device check", prompt, true)?})
        }
        "planner_apply" => { let selected = ids().filter(|ids| !ids.is_empty()).ok_or("Select at least one item.")?; apply_life_plan(hive, Some(&selected), &body["generated_at"])? }
        "planner_undo" => undo_life_plan(hive, ids().as_deref())?,
        "planner_dismiss" => { dismiss_life_plan(hive, &s(&body["item_id"]))?; json!({"ok": true}) }
        "coach_open_task_session" => crate::db::life_coach_ext::open_or_start_task_session(hive, body, false)?,
        "coach_prepare_task" => crate::db::life_coach_ext::open_or_start_task_session(hive, body, true)?,
        "launch_agent" => crate::db::life_coach_ext::launch_standalone_agent(hive, body)?,
        "launch_agents" => crate::db::life_coach_ext::launch_standalone_agents(hive, body["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]))?,
        "coach_complete_block" => crate::db::life_coach_ext::complete_block_and_suggest_next(hive, body)?,
        "coach_shift_block" => crate::db::life_coach_ext::shift_block_time(hive, &s(&body["item_id"]), body["minutes"].as_i64().unwrap_or(60), body["days"].as_i64().unwrap_or(0))?,
        "coach_prompt_action" => crate::db::life_coach_ext::handle_coach_prompt_action(hive, body)?,
        "coach_scout_opportunities" => crate::db::life_coach_ext::scout_unknown_opportunities(hive, body)?,
        "coach_save_opportunity" => crate::db::life_coach_ext::save_unknown_opportunity(hive, body)?,
        "coach_add_goal" => crate::db::life_coach_ext::add_life_goal(hive, body)?,
        "coach_update_goal" => crate::db::life_coach_ext::update_life_goal(hive, body)?,
        "coach_delete_goal" => crate::db::life_coach_ext::delete_life_goal(hive, body)?,
        "coach_edit_workspace" => crate::db::life_coach_ext::launch_workspace_self_edit(hive, &s(&body["instruction"]))?,
        "coach_save_workspace" => crate::db::life_coach_ext::save_coach_workspace(hive, body)?,
        "coach_reset_workspace" => crate::db::life_coach_ext::save_coach_workspace(hive, &json!({"reset": true}))?,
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

pub(crate) fn latest_obj(hive: &Hive, kind: &str) -> Value {
    hive.db.get("select data_json from objects where kind=? and status not in ('deleted','archived') order by updated desc, id desc limit 1", args!(kind))
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}))
}

pub(crate) fn upsert_singleton(hive: &Hive, kind: &str, scope: &str, status: &str, title: &str, data: &Value) -> Result<i64, String> {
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

// One follow-up for consecutive notes about the same planning horizon.
fn next_steer(queue: &mut std::collections::VecDeque<(String, String)>) -> Option<(String, String)> {
    let (hz, mut text) = queue.pop_front()?;
    while queue.front().is_some_and(|(h, _)| h.is_empty() || *h == hz) {
        text.push_str("\n\n");
        text.push_str(&queue.pop_front().unwrap().1);
    }
    Some((hz, text))
}

pub fn coach_model(hive: &Hive) -> Value {
    let mut d = latest_obj(hive, "life_coach_model");
    for k in ["items", "thread", "last_saved", "last_gaps"] { if !d[k].is_array() { d[k] = json!([]); } }
    if !d["sources"].is_array() { d["sources"] = json!(["Apple Reminders", "Hive Thoughts", "Apple Notes", "Calendar", "Email"]); }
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
    ["mychart","medical","patient","doctor","therapist","counselor","counseling","clinic","prescription","pharmacy","insurance","hipaa","lab result","health portal","bank","banking","credit card","credit union","venmo","paypal","brokerage","tax","irs","payroll","bursar","tuition","statement","billing portal","loan","mortgage","401k","fidelity","schwab","login","log in","sign in","sign-in","password","2fa","mfa","auth","portal","private message","private email"," dm "," dms","grades","transcript","student portal","lms","workday","court","legal"].iter().any(|k| txt.contains(k))
}

fn dispatch_life_coach_lookup(hive: &Arc<Hive>, label: &str, prompt: &str, force_message: bool) -> Result<i64, String> {
    let title = if label.trim().is_empty() { "Life Coach".into() } else { format!("Life Coach Lookup: {}", short(label.trim(), 44)) };
    if let Some(existing) = hive.db.get(
        "select id, status from tasks where status != 'dropped' \
         and (title = 'Life Coach' or title like 'Life Coach Lookup:%' or title = 'Life Coach Device Check') \
         order by case status when 'working' then 0 when 'open' then 1 when 'queued' then 2 when 'needs' then 3 else 4 end, updated desc, id desc limit 1",
        &[],
    ) {
        let tid = existing["id"].as_i64().unwrap_or(0);
        let st = s(&existing["status"]);
        if tid > 0 {
            if matches!(st.as_str(), "working" | "open" | "queued") {
                if force_message { let _ = hive.message_task(tid, 0, prompt, "orchestrator"); }
                return Ok(tid);
            }
            hive.db.run("update tasks set title=?, updated=? where id=?", args!(title, now(), tid));
            let _ = hive.message_task(tid, 0, prompt, "orchestrator");
            return Ok(tid);
        }
    }
    let started = hive.start_direct_session(&json!({"title": title, "prompt": prompt, "node": "life_os"}))?;
    Ok(started["id"].as_i64().unwrap_or(0))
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
        if tid.is_none() && !hive.is_stub() && hive.resolve_engine("").is_ok() {
            let qs = pub_qs.iter().map(|(d, q)| format!("- [{d}] {q}")).collect::<Vec<_>>().join("\n");
            let prompt = format!("Background read-only Life Coach lookup for public/local facts. Verify via web search or local files/notes (do NOT touch auth-gated banking/medical portals) and save concise facts to Knowledge Base (`memory` or `objects`):\n{qs}");
            if let Ok(id) = dispatch_life_coach_lookup(hive, &pub_qs[0].0, &prompt, false) { if id > 0 { tid = Some(id); } }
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

fn timing_constraints_digest(hive: &Hive) -> Value {
    let bm = latest_obj(hive, "behavioral_model");
    json!({"circadian": bm["circadian"]})
}

fn completed_work_evidence(hive: &Hive) -> Vec<Value> {
    let cutoff = now() - 30 * 86_400_000;
    let mut out: Vec<Value> = hive.db.all("select id, title, substr(coalesce(outcome,''), 1, 240) as outcome, updated from tasks where status='done' and updated >= ? and length(trim(coalesce(outcome,''))) >= 6 and lower(coalesce(title,'')) not like 'index my life%' and lower(coalesce(title,'')) not like 'learn about me%' and lower(coalesce(title,'')) not like 'life coach%' order by updated desc limit 60", args!(cutoff))
        .into_iter().map(|r| json!({"source":"completed_hive_task","task_id":r["id"],"title":short(&s(&r["title"]),90),"outcome":short(&s(&r["outcome"]),240)})).collect();
    for o in hive.db.all("select id, kind, title, substr(coalesce(data_json,''), 1, 240) as detail from objects where kind in ('note','opportunity') and status='done' and updated >= ? order by updated desc limit 40", args!(cutoff)) {
        out.push(json!({"source":format!("completed_{}", s(&o["kind"])),"object_id":o["id"],"title":short(&s(&o["title"]),90),"detail":short(&s(&o["detail"]),200)}));
    }
    out
}

pub fn matches_completed_evidence(title: &str, completed_rems: &[Value], completed_work: &[Value]) -> bool {
    let clean = hive_protocol::strip_hive_apple_prefix(title).trim();
    if clean.is_empty() { return false; }
    let hits = |other: &str| { let o = hive_protocol::strip_hive_apple_prefix(other).trim(); !o.is_empty() && (o.eq_ignore_ascii_case(clean) || title_overlap(o, clean) >= 0.72) };
    if completed_rems.iter().any(|r| hits(&s(&r["title"]))) { return true; }
    completed_work.iter().any(|w| { let out = s(&w["outcome"]); let low = out.to_ascii_lowercase(); !low.starts_with("saved thought") && !low.starts_with("staged ") && (hits(&s(&w["title"])) || (!out.is_empty() && title_overlap(&out, clean) >= 0.72)) })
}

pub fn open_owner_tasks(hive: &Hive) -> Vec<Value> {
    hive.db.all(
        "select id, project, title, coalesce(quote,'') as quote, status, coalesce(estimated_mins,0) as estimated_mins, coalesce(due_at,0) as due_at, depends_on, coalesce(depends_on_json,'') as depends_on_json, updated from tasks where coalesce(assignee,'agent')='owner' and status in ('open','working','needs') order by case when coalesce(due_at,0)>0 then 0 else 1 end, coalesce(due_at,0) asc, id desc limit 60",
        &[],
    ).into_iter().filter_map(|r| {
        let deps = hive.task_deps(&r);
        if !hive.unresolved_deps(&deps).is_empty() { return None; }
        let title = short(&s(&r["title"]), 90);
        if title.trim().is_empty() { return None; }
        let q = s(&r["quote"]);
        let text = if q.trim().is_empty() { title.clone() } else { short(q.trim(), 1000) };
        Some(json!({"source_kind":"owner_task","task_id":r["id"],"project":s(&r["project"]),"title":title,"text":text,"status":s(&r["status"]),"estimated_mins":r["estimated_mins"],"due_at":r["due_at"]}))
    }).collect()
}

fn owner_jotted_thoughts(hive: &Hive) -> Vec<Value> {
    let mut out: Vec<Value> = list_kind(hive, "note", 40).into_iter().filter(|n| !matches!(s(&n["status"]).as_str(), "done" | "dismissed")).filter_map(|n| {
        let text = { let t = s(&n["data"]["text"]); if t.trim().is_empty() { s(&n["title"]) } else { t } };
        (text.trim().len() >= 4).then(|| json!({"source_kind":"owner_note","id":n["id"],"title":short(&s(&n["title"]),90),"text":short(text.trim(),4000)}))
    }).collect();
    out.extend(open_owner_tasks(hive));
    let cutoff = now() - 14 * 86_400_000;
    for r in hive.db.all("select id, title, substr(coalesce(quote,''), 1, 1000) as quote, status, substr(coalesce(outcome,''), 1, 200) as outcome, updated from tasks where (updated >= ? or (status='done' and coalesce(reviewed_at,0)=0)) and status != 'dropped' and coalesce(assignee,'agent') != 'owner' and length(trim(coalesce(quote,''))) >= 8 and lower(coalesce(title,'')) not like 'index my life%' and lower(coalesce(title,'')) not like 'learn about me%' and lower(coalesce(title,'')) not like 'life coach%' and lower(coalesce(quote,'')) not like 'background read-only life coach%' and lower(coalesce(quote,'')) not like 'index my life%' and coalesce(quote,'') != 'Imported session' order by case when status='done' and coalesce(reviewed_at,0)=0 then 0 else 1 end, updated desc limit 50", args!(cutoff)) {
        let (q, st, low_out) = (s(&r["quote"]).trim().to_string(), s(&r["status"]), s(&r["outcome"]).trim().to_ascii_lowercase());
        if q.is_empty() || (st == "done" && !low_out.is_empty() && !low_out.starts_with("saved thought") && !low_out.starts_with("staged ")) { continue; }
        out.push(json!({"source_kind":"jotted_thought","task_id":r["id"],"title":short(&s(&r["title"]),90),"text":short(&q,1000),"status":st}));
    }
    out
}

pub fn stage_note_object(hive: &Arc<Hive>, _obj_id: i64, title: &str, text: &str) -> Result<(), String> {
    let body = if text.trim().is_empty() { title.trim() } else { text.trim() };
    if body.chars().count() < 8 || hive.is_stub() || s(&planner_config(hive)["mode"]) == "off" || hive.resolve_engine("").is_err() { return Ok(()); }
    let inst = format!("Review this newly saved quick note and stage a reminder and matching time block for EVERY concrete personal action I stated I want to do (with verbatim provenance, skipping pure questions or duplicates of existing Apple Reminders): \"{}\"", short(body, 600));
    let mut pending = PENDING_STEER.lock().unwrap();
    if PLANNER_RUNNING.swap(true, Ordering::SeqCst) { pending.push_back((String::new(), inst)); }
    else { let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, "", &inst); }); }
    drop(pending); hive.bump(); Ok(())
}

fn is_valid_source_kind(k: &str) -> bool { matches!(k, "existing_reminder" | "jotted_thought" | "owner_note" | "coach_message" | "attached_image" | "owner_task") }

fn quote_matches_corpus(quote: &str, corpus: &[String]) -> bool {
    let q = quote.trim().to_lowercase();
    if q.chars().count() < 3 || corpus.is_empty() { return false; }
    let prefix: String = q.chars().take(24).collect();
    if corpus.iter().any(|c| c.contains(&q) || (prefix.chars().count() >= 6 && c.contains(&prefix))) { return true; }
    let mut non_ascii = String::new();
    for ch in q.chars() {
        if !ch.is_ascii() && ch.is_alphanumeric() { non_ascii.push(ch); }
        else { if non_ascii.chars().count() >= 2 && corpus.iter().any(|c| c.contains(&non_ascii)) { return true; } non_ascii.clear(); }
    }
    if non_ascii.chars().count() >= 2 && corpus.iter().any(|c| c.contains(&non_ascii)) { return true; }
    const STOP: &[&str] = &["the","and","for","with","that","this","from","have","want","need","should","about","into","make","sure","will","your","just","like","some","then","when","what","they","them","there","here","more","only","also","very","really","going","doing","today","tomorrow"];
    let tokens: Vec<String> = q.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3 && !STOP.contains(w)).map(String::from).collect();
    !tokens.is_empty() && tokens.iter().any(|tok| corpus.iter().any(|c| c.contains(tok.as_str())))
}

pub fn grounded_provenance(item: &Value, corpus: &[String]) -> Option<(String, String)> { grounded_provenance_ext(item, corpus, false) }

pub fn grounded_provenance_ext(item: &Value, corpus: &[String], has_attached_images: bool) -> Option<(String, String)> {
    let (kind, quote) = (s(&item["source_kind"]).trim().to_ascii_lowercase(), s(&item["source_quote"]).trim().to_string());
    if !is_valid_source_kind(&kind) || quote.chars().count() < 3 { return None; }
    if kind == "attached_image" {
        return ((has_attached_images && quote.chars().count() >= 4) || quote_matches_corpus(&quote, corpus)).then(|| (kind, short(&quote, 140)));
    }
    quote_matches_corpus(&quote, corpus).then(|| (kind, short(&quote, 140)))
}

pub fn build_source_corpus(reminders: &Value, jotted: &[Value], steer: &str, recent_thread: &[Value], prefs: &[Value], prev_items: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |x: String| { let l = x.to_lowercase(); if !l.trim().is_empty() { out.push(l); } };
    for r in reminders.as_array().into_iter().flatten() { push(format!("{} {}", s(&r["title"]), s(&r["notes"]))); }
    for j in jotted { push(format!("{} {}", s(&j["title"]), s(&j["text"]))); }
    push(steer.to_string());
    for t in recent_thread { push(s(&t["user"])); }
    for p in prefs { push(s(&p["text"])); }
    for it in prev_items { if s(&it["status"]) != "dismissed" { push(format!("{} {}", s(&it["title"]), s(&it["source_quote"]))); } }
    out
}

pub fn explicit_clear_request(steer: &str) -> bool {
    let low = steer.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "clear" | "dismiss" | "reset") { return true; }
    ["clear schedule","clear my schedule","clear the schedule","clear plan","clear my plan","clear the plan","clear all","dismiss all","dismiss drafts","dismiss plan","wipe schedule","wipe plan","reset schedule","reset my schedule","reset plan","remove all blocks","delete all blocks","empty schedule","start fresh"].iter().any(|p| low.contains(p))
}

pub fn should_block_plan_wipe(prev_items: &[Value], new_items: &[Value], steer: &str, completed_count: usize) -> Option<String> {
    if explicit_clear_request(steer) { return None; }
    let prev_active = prev_items.iter().filter(|i| !matches!(s(&i["status"]).as_str(), "dismissed" | "undone" | "skipped")).count();
    let is_pend = |i: &&Value| matches!(s(&i["status"]).as_str(), "pending" | "proposed" | "") && s(&i["checkin"]) != "done";
    let (prev_pending, new_pending) = (prev_items.iter().filter(is_pend).count(), new_items.iter().filter(is_pend).count());
    let (eff_active, eff_pend) = (prev_active.saturating_sub(completed_count), prev_pending.saturating_sub(completed_count));
    if eff_active > 0 && new_items.is_empty() {
        return Some(format!("Preserved existing schedule ({prev_active} items): Life Coach returned 0 items without an explicit clear/dismiss request."));
    }
    if eff_pend >= 2 && new_pending * 10 < eff_pend * 3 {
        return Some(format!("Preserved existing schedule ({prev_pending} pending items): Life Coach dropped >70% of pending items ({new_pending} kept) without an explicit clear/dismiss request."));
    }
    None
}

pub fn append_coach_thread(cm: &mut Value, ts: i64, user_msg: &str, coach_reply: &str, attachments: &[String], saved_mem: Value, playbook: Value, gaps: Value, ws_tid: i64) {
    let (u, c) = (short(user_msg.trim(), MAX_COACH_MSG_CHARS), short(coach_reply.trim(), MAX_COACH_MSG_CHARS));
    if !u.is_empty() || !c.is_empty() {
        let mut th = cm["thread"].as_array().cloned().unwrap_or_default();
        let mut entry = json!({"at": ts, "user": u, "coach": c, "attachments": attachments, "saved": saved_mem, "playbook": playbook, "gaps": gaps});
        if ws_tid > 0 { entry["workspace_edit_task_id"] = json!(ws_tid); }
        th.insert(0, entry);
        th.truncate(80);
        while th.len() > 4 && serde_json::to_string(&th).is_ok_and(|x| x.len() > 360_000) { th.pop(); }
        cm["thread"] = Value::Array(th);
    }
    cm["last_reply"] = json!(c);
    if ws_tid > 0 { cm["last_workspace_edit_task_id"] = json!(ws_tid); }
    cm["last_playbook"] = playbook;
    cm["last_gaps"] = gaps;
    cm["last_at"] = json!(ts);
}

/// Direct coach-to-owner message path: records an untruncated coach note without regenerating the schedule.
pub fn say_as_coach(hive: &Hive, message: &str, title: &str) -> Result<Value, String> {
    let (body, head) = (message.trim(), title.trim());
    if body.is_empty() { return Err("Message cannot be empty.".into()); }
    let full = if head.is_empty() || body.starts_with(head) { body.to_string() } else { format!("**{head}**\n\n{body}") };
    let (ts, mut cm) = (now(), coach_model(hive));
    append_coach_thread(&mut cm, ts, "", &full, &[], json!([]), Value::Null, json!([]), 0);
    save_coach_model(hive, &cm)?; hive.bump();
    Ok(json!({"ok": true, "at": ts, "message": s(&cm["last_reply"])}))
}

pub fn maybe_dispatch_workspace_edit(hive: &Arc<Hive>, ws_req: &str, reply: &mut String) -> i64 {
    let req = ws_req.trim();
    if req.is_empty() { return 0; }
    let Ok(v) = crate::db::life_coach_ext::launch_workspace_self_edit(hive, req) else { return 0; };
    let tid = v["task_id"].as_i64().unwrap_or(0);
    if tid > 0 && !reply.contains(&format!("#{tid}")) {
        if !reply.is_empty() { reply.push('\n'); }
        reply.push_str(&format!("- Started Workspace self-edit (Task #{tid}) to update Life Coach UI."));
    }
    tid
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
    json!({"mode": cfg["mode"], "weekly_day": cfg["weekly_day"], "interval_hours": cfg["interval_hours"], "last_run_at": cfg["last_run_at"], "last_error": cfg["last_error"], "running": PLANNER_RUNNING.load(Ordering::SeqCst), "queued_count": PENDING_STEER.lock().unwrap().len(), "pending_messages": pending_coach_messages(), "prefs": planner_prefs(hive), "coach": coach_model(hive), "owner_tasks": open_owner_tasks(hive), "plan": plan})
}

/// Compact `life_planner` summary for `/api/state`: strips heavy Apple events/reminders/prefs,
/// while preserving full untruncated Life Coach conversation messages and latest coach reply.
pub fn planner_state_compact(hive: &Hive) -> Value {
    let cfg = planner_config(hive);
    let plan = hive.db.get("select id, status, updated, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).map(|r| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let items: Vec<Value> = d["items"].as_array().into_iter().flatten().filter(|i| !matches!(s(&i["status"]).as_str(), "dismissed" | "undone")).take(60)
            .map(|i| json!({"id": s(&i["id"]), "kind": s(&i["kind"]), "title": short(&s(&i["title"]), 80), "start": s(&i["start"]), "end": s(&i["end"]), "due": s(&i["due"]), "list": s(&i["list"]), "category": s(&i["category"]), "status": s(&i["status"]), "external_id": s(&i["external_id"])})).collect();
        json!({"id": r["id"], "status": r["status"], "updated": r["updated"], "horizon": s(&d["horizon"]), "summary": short(&s(&d["summary"]), 180), "generated_at": d["generated_at"].as_i64().unwrap_or(0), "applied_at": d["applied_at"].as_i64().unwrap_or(0), "items": items})
    });
    let cm = coach_model(hive);
    let mut thread: Vec<Value> = cm["thread"].as_array().into_iter().flatten().take(30).map(|t| {
        let mut r = json!({"at": t["at"].as_i64().unwrap_or(0), "user": s(&t["user"]), "coach": s(&t["coach"])});
        if let Some(a) = t["attachments"].as_array().filter(|a| !a.is_empty()) { r["attachments"] = Value::Array(a.clone()); }
        if let Some(w) = t["workspace_edit_task_id"].as_i64().filter(|&n| n > 0) { r["workspace_edit_task_id"] = json!(w); }
        r
    }).collect();
    while thread.len() > 4 && serde_json::to_string(&thread).is_ok_and(|x| x.len() > 220_000) { thread.pop(); }
    let top = thread.iter().find(|t| !s(&t["coach"]).trim().is_empty());
    let last_reply = { let r = s(&cm["last_reply"]); if !r.trim().is_empty() { r } else { top.map(|t| s(&t["coach"])).unwrap_or_default() } };
    let last_at = cm["last_at"].as_i64().filter(|&n| n > 0).or_else(|| top.and_then(|t| t["at"].as_i64())).unwrap_or(0);
    json!({"mode": cfg["mode"], "weekly_day": cfg["weekly_day"], "interval_hours": cfg["interval_hours"], "last_run_at": cfg["last_run_at"], "last_error": cfg["last_error"], "running": PLANNER_RUNNING.load(Ordering::SeqCst), "queued_count": PENDING_STEER.lock().unwrap().len(), "pending_messages": pending_coach_messages(), "coach": {"thread": thread, "last_reply": last_reply, "last_at": last_at}, "plan": plan})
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

pub(crate) fn online_mac_node(hive: &Hive) -> Option<Value> {
    hive.db.get("select * from nodes where kind='mac' and seen>=? order by seen desc limit 1", args!(now() - 90_000))
}

pub(crate) fn save_plan_object(hive: &Hive, status: &str, data: &Value) -> Result<i64, String> { upsert_singleton(hive, "life_plan", "apple", status, "Life Plan", data) }

fn fetch_mac_reminders(hive: &Hive, mac: &Value) -> (Option<Vec<Value>>, Vec<Value>) {
    let call = |inc: bool, lim: i64| hive.call_node(mac, "mac_apple", &json!({"action":"list_reminders","include_completed":inc,"limit":lim}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())).ok().and_then(|p| p["reminders"].as_array().cloned());
    // Fetch ONLY unfinished reminders first so completed history never truncates tomorrow's/overdue reminders.
    let open = call(false, 100).map(|a| a.into_iter().filter(|r| r["completed"] != true).collect());
    let done = call(true, 100).map(|a| a.into_iter().filter(|r| r["completed"] == true).take(60).collect()).unwrap_or_default();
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

pub(crate) fn fmt_iso_with_offset(epoch_ms: i64, tz_off: &str) -> String {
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
    let parsed = if local_now.trim().is_empty() { 0 } else { Hive::parse_schedule_ms(&json!(local_now), now()) };
    let base_ms = if parsed > 1_000_000_000_000 { parsed } else { now() };
    fmt_iso_with_offset(base_ms + add_days * 86_400_000, tz_off).get(0..10).unwrap_or("").to_string()
}

pub fn run_planner_cycle(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    if PLANNER_RUNNING.swap(true, Ordering::SeqCst) { return json!({"ok": false, "error": "Life Planner is already running."}); }
    run_planner_cycle_claimed(hive, force, horizon_override, steer_instruction)
}

fn run_planner_cycle_claimed(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    struct Guard(bool);
    impl Drop for Guard { fn drop(&mut self) { if self.0 { *ACTIVE_STEER.lock().unwrap() = None; PLANNER_RUNNING.store(false, Ordering::SeqCst); } } }
    let (mut guard, mut hz, mut text) = (Guard(true), horizon_override.to_string(), steer_instruction.to_string());
    loop {
        { let mut a = ACTIVE_STEER.lock().unwrap(); if text.trim().is_empty() { *a = None; } else if a.as_ref().is_none_or(|(_, c)| c != &text) { *a = Some((now(), text.clone())); } }
        hive.bump();
        let result = run_planner_cycle_once(hive, force || !text.is_empty(), &hz, &text);
        let mut queue = PENDING_STEER.lock().unwrap();
        if let Some(next) = next_steer(&mut queue) { (hz, text) = next; }
        else { *ACTIVE_STEER.lock().unwrap() = None; PLANNER_RUNNING.store(false, Ordering::SeqCst); guard.0 = false; drop(queue); hive.bump(); return result; }
    }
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
    if tz == "UTC" && !s(&prev["tz"]).is_empty() { tz = s(&prev["tz"]); }
    if tz_off == "Z" && !s(&prev["tz_offset"]).is_empty() { tz_off = s(&prev["tz_offset"]); }
    if local_now.is_empty() { local_now = fmt_iso_with_offset(now(), &tz_off); }
    let snap = snapshot(hive);
    let timing_ctx = timing_constraints_digest(hive);
    let cmodel = coach_model(hive);
    let prefs = planner_prefs(hive);
    let history = planner_history(hive);
    let hints = slippage_hints(&history);
    let jotted = owner_jotted_thoughts(hive);
    let completed_work = completed_work_evidence(hive);
    let today_day = next_local_day(&local_now, &tz_off, 0);
    let tomorrow_day = next_local_day(&local_now, &tz_off, 1);
    let today_remaining = crate::db::life_coach_ext::today_remaining_window(&local_now, &tz_off);
    let owner_wants_today = horizon_override == "today" || crate::db::life_coach_ext::owner_requests_today(steer_instruction);
    let week_days = crate::db::life_coach_ext::week_day_labels(&local_now, &tz_off, 14);
    let target_day = if owner_wants_today || !today_remaining.is_empty() { today_day.clone() } else { tomorrow_day.clone() };
    let _ = weekday;
    let active_constraints: Vec<Value> = cmodel["items"].as_array().into_iter().flatten().filter(|m| { let vu = s(&m["valid_until"]); vu.is_empty() || vu >= today_day }).cloned().collect();
    let recent_thread: Vec<Value> = cmodel["thread"].as_array().into_iter().flatten().take(6).cloned().collect();
    let goals_ref: Vec<Value> = snap["goals"].as_array().into_iter().flatten().map(|g| json!({"id": g["id"], "title": g["title"]})).collect();
    let horizon = "horizon";
    let mut source_corpus = build_source_corpus(&reminders_v, &jotted, steer_instruction, &recent_thread, &prefs, prev["items"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let (goal_ids, source_kind) = (json!({"type":"array","items":{"type":"integer"}}), json!({"type":"string","enum":["existing_reminder","jotted_thought","owner_note","coach_message","attached_image","owner_task"]}));
    let launch_agents = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","prompt","folder","project","block_id"],"properties":{"title":{"type":"string"},"prompt":{"type":"string"},"folder":{"type":"string"},"project":{"type":"string"},"block_id":{"type":"string"}}}});
    let memory_ops = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["op","layer","scope","valid_until","domain","title","detail","supersedes_id"],"properties":{"op":{"type":"string","enum":["add","invalidate"]},"layer":{"type":"string","enum":["priority","pattern","constraint","playbook"]},"scope":{"type":"string","enum":["permanent","seasonal","override"]},"valid_until":{"type":"string"},"domain":{"type":"string"},"title":{"type":"string"},"detail":{"type":"string"},"supersedes_id":{"type":"string"}}}});
    let playbook_card = json!({"type":"object","additionalProperties":false,"required":["title","summary","steps","suggested_reminders"],"properties":{"title":{"type":"string"},"summary":{"type":"string"},"steps":{"type":"array","items":{"type":"string"}},"suggested_reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","notes","pillar"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"notes":{"type":"string"},"pillar":{"type":"string"}}}}}});
    let horizon_days = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["date","theme","focus"],"properties":{"date":{"type":"string"},"theme":{"type":"string"},"focus":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","pillar","goal_ids","source_kind","source_quote"],"properties":{"goal_ids":goal_ids,"title":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"source_kind":source_kind,"source_quote":{"type":"string"}}}}}}});
    let blocks = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","start","end","calendar","pillar","goal_ids","reminder_titles","source_kind","source_quote"],"properties":{"title":{"type":"string"},"start":{"type":"string"},"end":{"type":"string"},"calendar":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"goal_ids":goal_ids,"reminder_titles":{"type":"array","items":{"type":"string"}},"source_kind":source_kind,"source_quote":{"type":"string"}}}});
    let reminders = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","list","priority","pillar","rationale","notes","source_kind","source_quote"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"list":{"type":"string"},"priority":{"type":"integer"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"},"source_kind":source_kind,"source_quote":{"type":"string"}}}});
    let schema = json!({"type":"object","additionalProperties":false,"required":["coach_reply","should_update_plan","workspace_edit_request","launch_agents","extracted_image_tasks","memory_ops","playbook_card","research_gaps","completed_existing_reminders","summary","daily_budget_note","horizon_days","blocks","reminders"],"properties":{
        "coach_reply":{"type":"string"}, "should_update_plan":{"type":"boolean"}, "workspace_edit_request":{"type":"string"}, "launch_agents":launch_agents, "extracted_image_tasks":{"type":"array","items":{"type":"string"}},
        "memory_ops":memory_ops, "playbook_card":playbook_card, "horizon_days":horizon_days, "blocks":blocks, "reminders":reminders, "summary":{"type":"string"}, "daily_budget_note":{"type":"string"},
        "research_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","question","requires_auth"],"properties":{"domain":{"type":"string"},"question":{"type":"string"},"requires_auth":{"type":"boolean"}}}},
        "completed_existing_reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["external_id","title","evidence"],"properties":{"external_id":{"type":"string"},"title":{"type":"string"},"evidence":{"type":"string"}}}}
    }});
    let due_soon_rems: Vec<Value> = reminders_v.as_array().into_iter().flatten().filter(|r| { let d = s(&r["due"]); !d.is_empty() && d.get(0..10).unwrap_or("") <= tomorrow_day.as_str() }).cloned().collect();
    let all_attachments: Vec<String> = steer_instruction.lines().filter_map(|l| l.trim().strip_prefix("Attachment:").map(str::trim).filter(|p| !p.is_empty()).map(String::from)).collect();
    let attached_files: Vec<String> = all_attachments.iter().filter(|p| std::path::Path::new(p).is_file()).cloned().collect();
    let missing_local_imgs = crate::db::life_coach_ext::unuploaded_local_paths(steer_instruction);
    let att_hint = if !attached_files.is_empty() { format!("ATTACHED OWNER IMAGES/FILES ({} attached — READ EVERY FILE PATH BELOW, EXTRACT EVERY SINGLE CONCRETE TASK INTO `extracted_image_tasks`, AND GIVE EVERY ONE A SCHEDULED BLOCK + REMINDER WITH `source_kind: \"attached_image\"`):\n{}\n\n", attached_files.len(), attached_files.join("\n")) } else if !missing_local_imgs.is_empty() { format!("NOTE: The owner pasted {} local Mac file path(s) ({}) that were not uploaded to the server yet — tell them clearly in `coach_reply` to re-attach those images using the paperclip or drag-and-drop in the composer so you can read every task inside them.\n\n", missing_local_imgs.len(), short(&missing_local_imgs.join(", "), 200)) } else { String::new() };
    let steer_head = if steer_instruction.trim().is_empty() { String::new() } else { format!("{att_hint}LATEST OWNER MESSAGE TO LIFE COACH (HIGHEST PRIORITY — ANSWER DIRECTLY IN `coach_reply` AND OBEY EVERY CONSTRAINT LITERALLY):\n\"\"\"\n{}\n\"\"\"\n\n", steer_instruction.trim()) };
    let prompt = format!("{steer_head}You are Hive's owner-grounded Life Coach — a full Hive agent with live Hive MCP tools (`launch_agent`, `schedule_task`, `ui`, `memory`, `objects`, `history`, `rule`, `manage_worker`, `life_coach`). Turn ONLY the owner's actual explicit commitments, attached image tasks, and stated intentions into realistic flexible dashed time blocks distributed across TODAY and the upcoming week(s), plus bundled reminders — NEVER invent activities from the Knowledge Base.\n0. **STRICT OWNER-ORIGINATED RULE (NON-NEGOTIABLE):** Every item in `blocks`, `reminders`, and `horizon_days[].focus` MUST originate strictly from `EXPLICIT_OWNER_COMMITMENTS` (`existing_reminders`, `owner_jotted_thoughts`, `coach_messages`, `steer_instruction`, or `attached_files`). `TIMING_CONSTRAINTS_ONLY` (`active_constraints`, `circadian`, `existing_events`, `goals_for_tagging_only`) may ONLY constrain timing/windows/durations and `goal_ids` tagging — NEVER originate unrequested tasks.\n1. **STRICT HUMAN-ONLY LONG-TERM GOALS:** NEVER create, invent, infer, auto-generate, edit, or delete Long-Term Goals (`life_goal`) via any tool or action. Long-Term Goals are strictly human-authored by the owner directly in the UI (only read `goals_for_tagging_only` to tag `goal_ids`).\n2. **LAUNCH REAL HIVE AGENTS IMMEDIATELY (NEVER FAKE \"KICK OFF AGENT\" BLOCKS):** Whenever the owner asks to have agents start, do, run, scout, research, or work on tasks now, IMMEDIATELY call the core `launch_agent(title, prompt, ...)` MCP tool (once per independent task — or populate `launch_agents` if MCP is unavailable) to spawn real standalone top-level Hive agents visible immediately on Hive Home, and report each launched agent `#id` in `coach_reply`. NEVER create human calendar blocks titled `\"Kick off agent: ...\"`, `\"Start agent ...\"`, or `\"Run agent ...\"`! Leave `launch_agents` empty `[]` when no agents need launching.\n3. **TODAY FIRST + MULTI-DAY SPREAD (NEVER CRAM ONE DAY):** Check `today` and `today_remaining_window` first — whenever open awake time remains today (especially if the owner asks for today / later today), schedule 1-3 realistic ready blocks TODAY starting after `local_now + 15m` with zero overlap against `existing_events`. Then spread the remaining flexible tasks realistically across `week_days` (Tue, Wed, Thu, Fri, Sat, Sun, and next week) targeting **3-5 focused blocks (~2-4 hours) per day** with **at least 15-minute gaps** between blocks. NEVER cram 8-15 flexible tasks back-to-back onto tomorrow while Wed-Sun sit empty!\n4. **COMPLETE COVERAGE OF EVERY ATTACHED IMAGE & TEXT TASK:** Read EVERY file in `attached_files`, list EVERY distinct actionable task in `extracted_image_tasks`, and create a scheduled block (spread across today/this week/next week) plus a staged reminder (if not already in `existing_reminders`) for EVERY ONE — never silently drop tasks.\n5. **REQUIRED VERBATIM PROVENANCE:** Every block, reminder, and focus item MUST include `source_kind` (`existing_reminder` | `jotted_thought` | `owner_note` | `coach_message` | `attached_image` | `owner_task`) and `source_quote` (exact short verbatim phrase from that source or image). Use `attached_image` ONLY for tasks read from `attached_files` or carried forward from `previous_plan_items`.\n6. **UNIFIED CHECK-IN & RESCHEDULING:** If the owner says they finished something, ran over, or want a task moved to another day/week/month, update it cleanly and include finished reminders in `completed_existing_reminders` (with `external_id`, `title`, and `evidence`).\n7. **CALENDAR INTEGRITY & NO PADDING:** NEVER duplicate any existing Apple Reminder in `reminders`. Leave unscheduled time open rather than padding. Pick best-matching names from `available_calendars` (fallback `\"Hive\"`) and `available_reminder_lists`. Use brief, self-contained titles (ISO-8601 with seconds + exact `tz_offset`).\n8. **`coach_reply` & SELF-EDIT WORKSPACE:** `coach_reply` is your direct, untruncated voice to the owner (shown immediately in both Workspace and Logs). Give a complete, practical, well-structured Markdown answer (never cut yourself short; when the owner asks a question, talks through priorities/mental models, or doesn't need calendar edits, answer thoroughly in `coach_reply` and set `should_update_plan: false` so you reply cleanly without churning the schedule). Keep `playbook_card.title` empty `\"\"` unless explicitly asked for a step-by-step playbook. Emit `memory_ops` only for real owner constraints/rules, and `research_gaps` only for concrete factual gaps blocking an explicit commitment. Whenever the owner asks to change, add, fix, or customize Life Coach's own UI/workspace, populate `workspace_edit_request` with the concrete UI request (empty `\"\"` otherwise).");
    let input = json!({"now_ms": now(), "local_now": local_now, "today": today_day, "tomorrow": tomorrow_day, "today_remaining_window": today_remaining, "week_days": week_days, "target_day": target_day, "tz": tz, "tz_offset": tz_off, "horizon": horizon, "EXPLICIT_OWNER_COMMITMENTS": {"steer_instruction": steer_instruction, "attached_files": attached_files, "existing_reminders": reminders_v, "existing_reminders_due_soon": due_soon_rems, "owner_jotted_thoughts": jotted, "coach_messages": recent_thread, "explicit_owner_rules": prefs}, "ALREADY_COMPLETED_EVIDENCE": {"completed_reminders": done_rems_v, "completed_work": completed_work}, "TIMING_CONSTRAINTS_ONLY": {"active_constraints": active_constraints, "circadian": timing_ctx["circadian"], "coach_sources": cmodel["sources"], "existing_events": events_v, "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "goals_for_tagging_only": goals_ref, "slippage_hints": hints, "checkin_history": history.iter().take(8).collect::<Vec<_>>(), "previous_plan_items": prev["items"].clone(), "skip_titles": skip_titles}}).to_string();
    let cwd = hive.repo.as_deref().unwrap_or(&hive.state);
    struct McpGuard<'a>(&'a Arc<Hive>, String);
    impl Drop for McpGuard<'_> { fn drop(&mut self) { if !self.1.is_empty() { self.0.mcp.lock().unwrap().remove(&self.1); self.0.release_all(0); } } }
    let tok = crate::api::random(24);
    let mcp_url = (!hive.local.is_empty()).then(|| { hive.mcp.lock().unwrap().insert(tok.clone(), 0); format!("{}/mcp/{tok}", hive.local) });
    let _mcp_guard = McpGuard(hive, if mcp_url.is_some() { tok } else { String::new() });
    let plan_res = match runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt: &prompt, schema: &schema, input: &input, mcp_url: mcp_url.as_deref(), selection: (&sel.0, &sel.1), timeout_secs: 180, read_only: false }) {
        Ok(ok) => Ok(ok),
        Err(e) if e.contains("empty planner answer") || e.contains("wasn't JSON") => {
            let retry_prompt = format!("{prompt}\n\nIMPORTANT: Return ONLY one valid raw JSON object strictly matching the schema (no prose, no empty answer).");
            runner::plan(&eng, cwd, &hive.state, runner::PlanOpts { prompt: &retry_prompt, schema: &schema, input: &input, mcp_url: mcp_url.as_deref(), selection: (&sel.0, &sel.1), timeout_secs: 180, read_only: false })
        }
        Err(e) => Err(e),
    };
    drop(_mcp_guard);
    match plan_res {
        Ok((plan, _)) => {
            let ts = now();
            let mut reply_txt = short(s(&plan["coach_reply"]).trim(), MAX_COACH_MSG_CHARS);
            for spec in plan["launch_agents"].as_array().into_iter().flatten().take(8) {
                if let Ok(v) = crate::db::life_coach_ext::launch_standalone_agent(hive, spec) {
                    let (tid, ttl) = (v["task_id"].as_i64().unwrap_or(0), s(&v["title"]));
                    if tid > 0 && !reply_txt.contains(&format!("#{tid}")) { if !reply_txt.is_empty() { reply_txt.push('\n'); } reply_txt.push_str(&format!("- Launched standalone agent Task #{tid}: {ttl}")); }
                }
            }
            let ws_tid = maybe_dispatch_workspace_edit(hive, &s(&plan["workspace_edit_request"]), &mut reply_txt);
            let saved_mem = apply_coach_memory_ops(hive, plan["memory_ops"].as_array().map(Vec::as_slice).unwrap_or(&[]));
            let gaps = dispatch_research_gaps(hive, plan["research_gaps"].as_array().map(Vec::as_slice).unwrap_or(&[]));
            let playbook = if s(&plan["playbook_card"]["title"]).trim().is_empty() { Value::Null } else { plan["playbook_card"].clone() };
            let mut cm = coach_model(hive);
            append_coach_thread(&mut cm, ts, steer_instruction, &reply_txt, &all_attachments, json!(saved_mem), playbook, json!(gaps), ws_tid);
            let _ = save_coach_model(hive, &cm);
            let mut auto_completed_titles: Vec<String> = Vec::new();
            for done_cand in plan["completed_existing_reminders"].as_array().into_iter().flatten().take(12) {
                let (ext, ttl, ev) = (s(&done_cand["external_id"]), s(&done_cand["title"]), s(&done_cand["evidence"]));
                if (ext.is_empty() && ttl.is_empty()) || ev.trim().is_empty() { continue; }
                if let Some(arr) = reminders_v.as_array_mut() {
                    if let Some(pos) = arr.iter().position(|r| (!ext.is_empty() && s(&r["external_id"]) == ext) || (!ttl.is_empty() && title_overlap(&s(&r["title"]), &ttl) >= 0.72)) {
                        let matched = arr.remove(pos);
                        let (m_ext, m_ttl) = (s(&matched["external_id"]), s(&matched["title"]));
                        if let Some(mac) = online_mac_node(hive) { let _ = hive.call_node(&mac, "mac_apple", &json!({"action":"complete_reminder","external_id":m_ext,"title":m_ttl,"completed":true}), 0, 20); }
                        if let Some(comp) = done_rems_v.as_array_mut() { let mut c = matched.clone(); c["completed"] = json!(true); c["evidence"] = json!(short(&ev, 160)); comp.insert(0, c); }
                        auto_completed_titles.push(m_ttl);
                    }
                }
            }
            let has_images = !attached_files.is_empty();
            if has_images { source_corpus.extend(crate::db::life_coach_ext::persist_extracted_image_tasks(hive, plan["extracted_image_tasks"].as_array().map(Vec::as_slice).unwrap_or(&[]))); }
            let done_rems_all = done_rems_v.as_array().map(Vec::as_slice).unwrap_or(&[]);
            let has_prev = prev["items"].as_array().is_some_and(|a| !a.is_empty());
            let should_upd = plan["should_update_plan"].as_bool().unwrap_or(true) || !has_prev;
            let mut count = 0usize;
            if should_upd {
                let mut items = Vec::new();
                for (i, b) in plan["blocks"].as_array().into_iter().flatten().take(80).enumerate() {
                    let (title, start, end) = (s(&b["title"]).trim().to_string(), normalize_iso(&s(&b["start"]), &tz_off), normalize_iso(&s(&b["end"]), &tz_off));
                    let Some((src_kind, src_quote)) = grounded_provenance_ext(b, &source_corpus, has_images) else { continue; };
                    if matches_completed_evidence(&title, done_rems_all, &completed_work) || auto_completed_titles.iter().any(|t| title_overlap(t, &title) >= 0.72) { continue; }
                    if !title.is_empty() && !start.is_empty() && !end.is_empty() {
                        let raw_cal = s(&b["calendar"]).trim().to_string();
                        let cal = avail_cals.iter().find(|c| c.eq_ignore_ascii_case(&raw_cal)).cloned().unwrap_or_else(|| if raw_cal.is_empty() { "Hive".into() } else { raw_cal });
                        let rts: Vec<String> = b["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(|x| x.trim().to_string())).filter(|x| !x.is_empty()).collect();
                        items.push(json!({"id": format!("cal-{ts}-{}", i + 1), "kind": "calendar", "title": short(&title, 72), "start": start, "end": end, "calendar": cal, "pillar": s(&b["pillar"]), "category": s(&b["pillar"]), "goal_ids": linked_goals(b, &snap["goals"]), "reminder_titles": rts, "reminder_ids": [], "source_kind": src_kind, "source_quote": src_quote, "included": true, "status": "pending", "external_id": ""}));
                    }
                }
                let ex_evs = events_v.as_array().map(Vec::as_slice).unwrap_or(&[]);
                crate::db::life_coach_ext::spread_crammed_blocks(&mut items, ex_evs, &local_now, &tz_off, owner_wants_today || !today_remaining.is_empty());
                resolve_overlaps(&mut items, ex_evs, &tz_off);
                let ex_rems = reminders_v.as_array().map(Vec::as_slice).unwrap_or(&[]);
                for (i, r) in plan["reminders"].as_array().into_iter().flatten().take(60).enumerate() {
                    let title = s(&r["title"]).trim().to_string();
                    let Some((src_kind, src_quote)) = grounded_provenance_ext(r, &source_corpus, has_images) else { continue; };
                    let clean_title = hive_protocol::strip_hive_apple_prefix(&title);
                    if clean_title.is_empty() || matches_completed_evidence(clean_title, done_rems_all, &completed_work) || auto_completed_titles.iter().any(|t| title_overlap(t, clean_title) >= 0.72) || ex_rems.iter().any(|er| { let raw_et = s(&er["title"]); let et = hive_protocol::strip_hive_apple_prefix(&raw_et); et.eq_ignore_ascii_case(clean_title) || title_overlap(et, clean_title) >= 0.72 }) { continue; }
                    let due = { let d = s(&r["due"]); if d.trim().is_empty() { String::new() } else { normalize_iso(&d, &tz_off) } };
                    let raw_lst = s(&r["list"]).trim().to_string();
                    let lst = avail_lists.iter().find(|l| l.eq_ignore_ascii_case(&raw_lst)).cloned().unwrap_or(raw_lst);
                    items.push(json!({"id": format!("rem-{ts}-{}", i + 1), "kind": "reminder", "title": short(&title, 64), "due": due, "list": lst, "priority": r["priority"].as_i64().unwrap_or(5).clamp(0, 9), "pillar": s(&r["pillar"]), "rationale": short(&s(&r["rationale"]), 160), "notes": short(&s(&r["notes"]), 320), "source_kind": src_kind, "source_quote": src_quote, "block_id": "", "included": true, "status": "pending", "external_id": ""}));
                }
                link_blocks_and_reminders(&mut items);
                let hdays: Vec<Value> = plan["horizon_days"].as_array().into_iter().flatten().take(31).enumerate().filter_map(|(di, d)| {
                    let focus: Vec<Value> = d["focus"].as_array().into_iter().flatten().take(5).enumerate().filter_map(|(fi, f)| {
                        let (src_kind, src_quote) = grounded_provenance_ext(f, &source_corpus, has_images)?;
                        Some(json!({"id": format!("f-{di}-{fi}"), "title": short(&s(&f["title"]), 72), "pillar": s(&f["pillar"]), "goal_ids": linked_goals(f, &snap["goals"]), "source_kind": src_kind, "source_quote": src_quote}))
                    }).collect();
                    (!focus.is_empty()).then(|| json!({"date": s(&d["date"]), "theme": short(&s(&d["theme"]), 36), "focus": focus}))
                }).collect();
                let steered_at = if !steer_instruction.trim().is_empty() { ts } else { prev["steered_at"].as_i64().unwrap_or(0) };
                let write = PLAN_WRITE.lock().unwrap();
                let current = planner_state(hive)["plan"].clone();
                if current["updated"] != prev["updated"] { return json!({"ok":false,"error":"Your plan changed while Coach was working. Your changes were kept."}); }
                if current["target_day"] == target_day {
                    for synced in current["items"].as_array().into_iter().flatten().filter(|i| i["status"] == "applied") {
                        items.retain(|i| i["kind"] != synced["kind"] || i["title"] != synced["title"] || i["start"] != synced["start"] || i["due"] != synced["due"]);
                        items.push(synced.clone());
                    }
                }
                let prev_slice = current["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                if let Some(warn) = should_block_plan_wipe(prev_slice, &items, steer_instruction, auto_completed_titles.len()) {
                    drop(write);
                    let _ = save_planner_config(hive, &json!({"last_run_at": ts, "last_error": warn}));
                    if !reply_txt.contains(&warn) { if !reply_txt.is_empty() { reply_txt.push('\n'); } reply_txt.push_str(&format!("- {warn}")); cm["last_reply"] = json!(short(&reply_txt, MAX_COACH_MSG_CHARS)); if let Some(top) = cm["thread"].as_array_mut().and_then(|a| a.first_mut()) { top["coach"] = json!(short(&reply_txt, MAX_COACH_MSG_CHARS)); } let _ = save_coach_model(hive, &cm); }
                    return json!({"ok": false, "preserved_plan": true, "warning": warn, "error": warn, "count": prev_slice.len(), "updated_plan": false, "workspace_edit_task_id": ws_tid});
                }
                count = items.len();
                let _ = save_plan_object(hive, "proposed", &json!({"horizon": horizon, "target_day": target_day, "summary": short(&s(&plan["summary"]), 180), "daily_budget_note": short(&s(&plan["daily_budget_note"]), 110), "tz": tz, "tz_offset": tz_off, "local_now": local_now, "generated_at": ts, "steered_at": steered_at, "applied_at": 0, "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "horizon_days": hdays, "items": items, "existing_events": events_v, "existing_reminders": reminders_v, "completed_reminders": done_rems_v, "dismissed_titles": skip_titles}));
                drop(write);
                let auto_ok = steer_instruction.is_empty() || steer_instruction.starts_with("Review this ");
                if s(&cfg["mode"]) == "auto" && auto_ok && !items.is_empty() { let _ = apply_life_plan(hive, None, &json!(ts)); }
            }
            let _ = save_planner_config(hive, &json!({"last_run_at": ts, "last_error": ""}));
            json!({"ok": true, "count": count, "updated_plan": should_upd, "workspace_edit_task_id": ws_tid})
        }
        Err(e) => {
            let _ = save_planner_config(hive, &json!({"last_error": e}));
            if !steer_instruction.trim().is_empty() && !steer_instruction.starts_with("Review this ") {
                let mut cm = coach_model(hive);
                append_coach_thread(&mut cm, now(), steer_instruction, &format!("I couldn't finish replying because of a backend error: {e}\n\nSend again or click Retry to try again."), &all_attachments, json!([]), Value::Null, json!([]), 0);
                let _ = save_coach_model(hive, &cm);
            }
            json!({"ok": false, "error": e})
        }
    }
}

fn linked_goals(item: &Value, goals: &Value) -> Vec<i64> {
    let mut links = Vec::new();
    for id in item["goal_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
        if !links.contains(&id) && goals.as_array().is_some_and(|a| a.iter().any(|g| g["id"] == id)) { links.push(id); }
        if links.len() == 2 { break; }
    }
    links
}

fn verify_plan(data: &Value, generation: &Value) -> Result<(), String> {
    if !generation.is_null() && data["generated_at"] != *generation { return Err("Plan changed. Review the latest schedule.".into()); }
    Ok(())
}

pub fn update_plan_items(hive: &Hive, body: &Value) -> Result<Value, String> {
    let _write = PLAN_WRITE.lock().unwrap();
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    verify_plan(&data, &body["generated_at"])?;
    let synced: Vec<Value> = data["items"].as_array().into_iter().flatten().filter(|i| i["status"] == "applied").cloned().collect();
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
    if let Some(items) = data["items"].as_array_mut() {
        for it in &synced {
            if let Some(old) = items.iter_mut().find(|i| i["id"] == it["id"]) { *old = it.clone(); }
            else { items.push(it.clone()); }
        }
        if items.iter().enumerate().any(|(n,it)| items[..n].iter().any(|other| other["id"] == it["id"])) { return Err("Duplicate plan item.".into()); }
    }
    data["steered_at"] = json!(now());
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
    let completed_work = completed_work_evidence(hive);
    let mut auto_done = 0usize;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if !s(&it["checkin"]).is_empty() { continue; }
        let (ext, title) = (s(&it["external_id"]), s(&it["title"]));
        let hit_apple = completed.iter().any(|r| (!ext.is_empty() && s(&r["external_id"]) == ext) || title_overlap(&s(&r["title"]), &title) >= 0.75);
        let hit_hive = !hit_apple && matches_completed_evidence(&title, &[], &completed_work);
        if hit_apple || hit_hive {
            let proof = if hit_apple { "apple_reminders" } else { "hive_task" };
            it["checkin"] = json!("done"); it["checkin_at"] = json!(now()); it["proof"] = json!(proof);
            record_checkin_history(hive, it, "done", proof);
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

fn apply_life_plan(hive: &Arc<Hive>, selected_ids: Option<&[String]>, generation: &Value) -> Result<Value, String> {
    let _write = PLAN_WRITE.lock().unwrap();
    let mac = online_mac_node(hive).ok_or("Connect your Mac so Hive can write to Apple Calendar & Reminders.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan to apply.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    verify_plan(&data, generation)?;
    sync_selection(hive, &mut data, selected_ids, |req| hive.call_node(&mac, "mac_apple", req, 0, 25))
}

fn sync_selection(hive: &Hive, data: &mut Value, selected_ids: Option<&[String]>, mut send: impl FnMut(&Value) -> Result<Value, String>) -> Result<Value, String> {
    let (mut applied_cal, mut applied_rem, mut failed) = (0usize, 0usize, 0usize);
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if !matches!(s(&it["status"]).as_str(), "pending" | "proposed") { continue; }
        if !selected_ids.map_or(it["included"] != false, |ids| ids.iter().any(|id| it["id"] == *id)) { continue; }
        let req = if s(&it["kind"]) == "calendar" {
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&it["title"]), &s(&it["user_note"]), &s(&it["source_quote"]));
            json!({"action":"create_event","title":tagged_title,"calendar":if s(&it["calendar"]).is_empty() { "Hive".into() } else { s(&it["calendar"]) },"start":s(&it["start"]),"end":s(&it["end"]),"notes":tagged_notes})
        } else {
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&it["title"]), &s(&it["notes"]), &s(&it["source_quote"]));
            let list = { let l = s(&it["list"]); if l.trim().is_empty() { "Hive".into() } else { l } };
            json!({"action":"create_reminder","title":tagged_title,"list":list,"due":s(&it["due"]),"priority":it["priority"].as_i64().unwrap_or(5),"notes":tagged_notes})
        };
        match send(&req) {
            Ok(r) if r["error"].is_null() && r["ok"] != false => { it["error"] = Value::Null; it["status"] = json!("applied"); it["external_id"] = json!(s(&r["external_id"])); if s(&it["kind"]) == "calendar" { applied_cal += 1; } else { applied_rem += 1; } }
            Ok(r) => { it["error"] = json!(short(&s(&r["error"]), 160)); failed += 1; }
            Err(e) => { it["error"] = json!(short(&e, 160)); failed += 1; }
        }
    }
    if applied_cal + applied_rem + failed == 0 { return Err("No matching pending items.".into()); }
    if applied_cal + applied_rem > 0 { data["applied_at"] = json!(now()); }
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|i| matches!(i["status"].as_str(), Some("pending" | "proposed"))));
    save_plan_object(hive, if pending { "proposed" } else { "applied" }, data)?;
    hive.bump();
    Ok(json!({"ok": failed == 0, "applied_calendar": applied_cal, "applied_reminders": applied_rem, "failed": failed}))
}

pub fn revert_applied_item(it: &mut Value) { it["status"] = json!("proposed"); it["external_id"] = json!(""); if it.get("apple_id").is_some() { it["apple_id"] = json!(""); } }
pub fn undo_life_plan(hive: &Arc<Hive>, item_ids: Option<&[String]>) -> Result<Value, String> {
    let _write = PLAN_WRITE.lock().unwrap();
    let mac = online_mac_node(hive).ok_or("Connect your Mac to undo synced Calendar & Reminders items.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No Life Plan to undo.")?;
    let (mut data, mut deleted): (Value, usize) = (serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({})), 0);
    for it in data["items"].as_array_mut().into_iter().flatten() {
        let ext = { let a = s(&it["external_id"]); if a.is_empty() { s(&it["apple_id"]) } else { a } };
        if s(&it["status"]) != "applied" || ext.is_empty() || item_ids.is_some_and(|w| !w.iter().any(|x| x == &s(&it["id"]))) { continue; }
        let act = if s(&it["kind"]) == "calendar" { "delete_event" } else { "delete_reminder" };
        if hive.call_node(&mac, "mac_apple", &json!({"action": act, "external_id": ext}), 0, 25).is_ok() { revert_applied_item(it); deleted += 1; }
    }
    let left = data["items"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["status"]) == "applied"));
    if !left { data["applied_at"] = json!(0); }
    let _ = save_plan_object(hive, if left { "applied" } else { "proposed" }, &data)?; hive.bump();
    Ok(json!({"ok": true, "deleted": deleted}))
}
pub fn dismiss_life_plan(hive: &Hive, item_id: &str) -> Result<(), String> {
    let Some(row) = hive.db.get("select data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(()); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut dis: Vec<String> = data["dismissed_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let w = item_id.trim();
    for it in data["items"].as_array_mut().into_iter().flatten() { if matches!(s(&it["status"]).as_str(), "pending" | "proposed") && (w.is_empty() || s(&it["id"]) == w) { it["status"] = json!("dismissed"); if !s(&it["title"]).is_empty() && !dis.contains(&s(&it["title"])) { dis.push(s(&it["title"])); } } }
    dis.truncate(40); data["dismissed_titles"] = json!(dis);
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|x| matches!(s(&x["status"]).as_str(), "pending" | "proposed")));
    let _ = save_plan_object(hive, if pending { "proposed" } else { "dismissed" }, &data)?; hive.bump(); Ok(())
}
pub fn link_blocks_and_reminders(items: &mut [Value]) {
    let rems: Vec<(String, String, String)> = items.iter().filter(|i| s(&i["kind"]) == "reminder").map(|r| (s(&r["id"]), s(&r["title"]), s(&r["pillar"]))).collect();
    let mut rem_to_block: std::collections::HashMap<String, String> = Default::default();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (bid, blob, bp) = (s(&it["id"]), format!("{} {}", s(&it["title"]), s(&it["notes"])), s(&it["pillar"]));
        let explicit: Vec<String> = it["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let mut rids = Vec::new();
        for (rid, rtitle, rp) in &rems { if (explicit.iter().any(|et| et.eq_ignore_ascii_case(rtitle) || title_overlap(et, rtitle) >= 0.6) || title_overlap(&blob, rtitle) >= 0.5 || (!bp.is_empty() && bp == *rp && title_overlap(&blob, rtitle) >= 0.34)) && !rids.contains(rid) { rids.push(rid.clone()); rem_to_block.entry(rid.clone()).or_insert_with(|| bid.clone()); } }
        it["reminder_ids"] = json!(rids);
    }
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "reminder") { if let Some(bid) = rem_to_block.get(&s(&it["id"])) { it["block_id"] = json!(bid); } }
}
pub fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> { hive_protocol::strip_hive_apple_prefix(t).split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(|w| w.to_ascii_lowercase()).collect() };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }
    #[test]
    fn provenance_rejects_kb_hallucinations_and_preserves_prior_image_items() {
        let corpus = vec!["follow up email with alex rivera".into(), "i have to actually draw things out on paper how the app layouts look".into(), "買牛奶和麵包".into()];
        assert!(grounded_provenance(&json!({"source_kind": "knowledge_base", "source_quote": "Home Lower Body"}), &corpus).is_none() && grounded_provenance(&json!({"source_kind": "existing_reminder", "source_quote": ""}), &corpus).is_none() && grounded_provenance(&json!({"source_kind": "jotted_thought", "source_quote": "Egg fried rice and banana shake"}), &corpus).is_none());
        assert_eq!(grounded_provenance(&json!({"source_kind": "existing_reminder", "source_quote": "Follow Up Email with Alex Rivera"}), &corpus), Some(("existing_reminder".into(), "Follow Up Email with Alex Rivera".into())));
        assert_eq!(grounded_provenance(&json!({"source_kind": "jotted_thought", "source_quote": "draw things out on paper"}), &corpus), Some(("jotted_thought".into(), "draw things out on paper".into())));
        assert_eq!(grounded_provenance(&json!({"source_kind": "existing_reminder", "source_quote": "買牛奶和麵包"}), &corpus), Some(("existing_reminder".into(), "買牛奶和麵包".into())));
        assert_eq!((hive_protocol::strip_hive_apple_prefix("買牛奶和麵包"), hive_protocol::strip_hive_apple_prefix("[Hive] 買牛奶和麵包")), ("買牛奶和麵包", "買牛奶和麵包"));
        let (tt, tn) = hive_protocol::tag_hive_apple_item("買牛奶和麵包", "", "買牛奶和麵包");
        assert!(tt == "[Hive] 買牛奶和麵包" && tn.contains("Created by Hive"));
        let prev = vec![json!({"title":"Return keycard to front desk","status":"pending","source_kind":"attached_image","source_quote":"Return building keycard"})];
        let full_corpus = build_source_corpus(&json!([]), &[], "Move this later", &[], &[], &prev);
        assert!(grounded_provenance_ext(&json!({"source_kind":"attached_image","source_quote":"Return building keycard"}), &full_corpus, false).is_some() && grounded_provenance_ext(&json!({"source_kind":"attached_image","source_quote":"Invented unseen photo task"}), &full_corpus, false).is_none());
    }
    #[test]
    fn non_wipe_guard_thread_history_goal_crud_and_workspace_edit_dispatch() {
        let prev: Vec<Value> = (0..10).map(|i| json!({"id":format!("b{i}"),"status":"pending","title":format!("Task {i}")})).collect();
        assert!(should_block_plan_wipe(&prev, &[], "Move Task 1 later", 0).is_some() && should_block_plan_wipe(&prev, &prev[..2], "Reschedule passed blocks", 0).is_some() && should_block_plan_wipe(&prev, &prev[..3], "Trim some tasks", 0).is_none() && should_block_plan_wipe(&prev, &[], "Please clear my schedule", 0).is_none() && should_block_plan_wipe(&prev, &[], "dismiss all drafts", 0).is_none());
        let (mut cm, long_user, long_reply) = (json!({"thread": []}), format!("Long prompt: {}", "context detail ".repeat(160)), format!("Detailed reply: {}", "actionable bullet ".repeat(50)));
        for i in 0..25i64 { append_coach_thread(&mut cm, 1000 + i, &long_user, &long_reply, &["/var/lib/hive/files/img.png".into()], json!([]), Value::Null, json!([]), 42); }
        let th = cm["thread"].as_array().unwrap();
        assert!(th.len() == 25 && s(&th[0]["user"]).len() > 2000 && s(&th[0]["coach"]).len() > 800 && th[0]["attachments"][0] == "/var/lib/hive/files/img.png" && th[0]["workspace_edit_task_id"] == 42);
        let hive = test_hive();
        let gid = handle_action(&hive, &json!({"kind":"coach_add_goal","title":"Public Speaking","area":"growth","target":"Weekly talk"})).unwrap()["goal"]["id"].as_i64().unwrap();
        let upd = handle_action(&hive, &json!({"kind":"coach_update_goal","id":gid,"title":"Technical Speaking","area":"career","target":"2 talks/mo"})).unwrap();
        assert!(upd["goal"]["title"] == "Technical Speaking" && upd["goal"]["scope"] == "career" && upd["goals_report"]["goals"].as_array().unwrap().iter().any(|g| g["id"] == gid && g["title"] == "Technical Speaking"));
        let del = handle_action(&hive, &json!({"kind":"coach_delete_goal","id":gid})).unwrap();
        assert!(del["goals_report"]["goals"].as_array().unwrap().is_empty() && del["snapshot"]["goals"].as_array().unwrap().is_empty());
        let _ = ops::put_object(&hive, &json!({"kind":"opportunity","scope":"career_finance","title":"Pay credit card bill ($368.50)","data":{"action_kind":"calendar"}})).unwrap();
        let _ = ops::put_object(&hive, &json!({"kind":"opportunity","scope":"discovery","title":"New AI Hardware Fellowship","data":{"why_new":"Net-new spring fellowship not previously tracked","source_url":"https://example.org/fellow","action_kind":"fellowship"}})).unwrap();
        let snap_opps = snapshot(&hive)["opportunities"].as_array().cloned().unwrap_or_default();
        assert!(snap_opps.len() == 1 && snap_opps[0]["title"] == "New AI Hardware Fellowship");
        let mut reply = "- Rescheduled today's blocks.".to_string();
        let ws_tid = maybe_dispatch_workspace_edit(&hive, "Add clickable task priority controls", &mut reply);
        assert!(ws_tid > 0 && reply.contains(&format!("#{ws_tid}")));
    }
    #[test]
    fn next_local_day_never_falls_back_to_1970() { assert!(next_local_day("", "-06:00", 1).starts_with("20")); }
    #[test]
    fn partial_sync_keeps_drafts_and_cannot_resend_saved_items() {
        let hive = test_hive();
        let mut data = json!({"generated_at":23,"items":[{"id":"a","kind":"calendar","title":"Study","status":"pending","notes":"old paragraph","included":false},{"id":"b","kind":"calendar","title":"Lunch","status":"pending","user_note":"My own note"},{"id":"c","kind":"reminder","title":"Read","status":"pending","block_id":"a"}]});
        let stale = data.clone();
        assert!(handle_action(&hive, &json!({"kind":"planner_apply","item_ids":[]})).is_err());
        let first = sync_selection(&hive, &mut data, Some(&["a".into()]), |r| { assert_eq!((&r["action"], &r["title"], &r["notes"]), (&json!("create_event"), &json!("[Hive] Study"), &json!("Created by Hive"))); Ok(json!({"external_id":"apple-a"})) }).unwrap();
        assert_eq!((first["applied_calendar"].as_u64(), &data["items"][1], &data["items"][2], &planner_state(&hive)["plan"]["status"]), (Some(1), &stale["items"][1], &stale["items"][2], &json!("proposed")));
        assert!(update_plan_items(&hive, &json!({"generated_at":22,"items":[]})).is_err());
        let mut edits = stale; edits["items"][1]["title"] = json!("Late lunch");
        update_plan_items(&hive, &edits).unwrap();
        let mut saved = planner_state(&hive)["plan"].clone();
        assert_eq!(saved["items"][0]["external_id"], "apple-a");
        let second = sync_selection(&hive, &mut saved, Some(&["a".into(),"b".into(),"c".into()]), |r| { if r["action"] == "create_reminder" { return Err("Offline".into()); } assert_eq!((&r["title"], &r["notes"]), (&json!("[Hive] Late lunch"), &json!("My own note\nCreated by Hive"))); Ok(json!({"external_id":"apple-b"})) }).unwrap();
        assert_eq!((&second["applied_calendar"], &second["failed"], &second["ok"], &saved["items"][2]["status"]), (&json!(1), &json!(1), &json!(false), &json!("pending")));
        assert!(sync_selection(&hive, &mut saved, Some(&["a".into()]), |_| panic!("duplicate")).is_err() && linked_goals(&json!({"goal_ids":[7,999,7,3]}), &json!([{"id":3},{"id":7}])) == vec![7,3]);
        let review = super::super::planner_view::render_html(&hive, "schedule");
        assert!(review.contains("\"section\":\"schedule\"") && review.contains("Late lunch"));
    }

    #[test]
    fn goal_graph_mastery_tree_quizzes_and_action_native_opportunities_work_end_to_end() {
        let hive = test_hive();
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
        assert!(crate::memory::search(&hive.db, "Linear Algebra systems paper", "", 6).iter().any(|h| h["tier"] == "life_goal" && h["object_id"] == g["id"]));
        assert_eq!(planner_config(&hive)["mode"], json!("propose"));
        let c1 = handle_action(&hive, &json!({"kind": "planner_config", "mode": "auto", "interval_hours": 8})).unwrap();
        assert_eq!((&c1["config"]["mode"], &c1["life_planner"]["interval_hours"]), (&json!("auto"), &json!(8)));
        assert_eq!(normalize_iso("2026-12-18T08:30", "-06:00"), "2026-12-18T08:30:00-06:00");
        save_plan_object(&hive, "proposed", &json!({"summary":"Gym + bill","generated_at":now(),"applied_at":0,"items":[{"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T08:00:00-06:00","end":"2026-12-18T09:00:00-06:00","status":"pending","external_id":""}],"dismissed_titles":[]})).unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("proposed"));
        dismiss_life_plan(&hive, "cal-1").unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("dismissed"));
        assert!(title_overlap("Clear Urgent Legal, Insurance & Billing Alerts (Bank, Court)", "Clear P99 Legal, Insurance & Billing Alerts (Bank, Court)") >= 0.70);
        let mut blks = vec![json!({"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T10:00:00-06:00","end":"2026-12-18T11:00:00-06:00"})];
        resolve_overlaps(&mut blks, &[json!({"start":"2026-12-18T09:30:00-06:00","end":"2026-12-18T10:30:00-06:00"})], "-06:00");
        assert!(s(&blks[0]["start"]).starts_with("2026-12-18T10:30") || s(&blks[0]["start"]).starts_with("2026-12-18T10:45"));
        let pref = add_planner_pref(&hive, "Season ended: drop team practice, use solo gym & swim", "always").unwrap();
        assert_eq!(planner_prefs(&hive).len(), 1);
        delete_planner_pref(&hive, &s(&pref["id"])).unwrap();
        assert_eq!(planner_prefs(&hive).len(), 0);
        checkin_plan_item(&hive, "cal-1", "done", "").unwrap();
        let hints = slippage_hints(&[json!({"pillar":"health","start_hour":19,"outcome":"moved"}), json!({"pillar":"health","start_hour":19,"outcome":"partial"}), json!({"pillar":"projects","start_hour":14,"outcome":"done"})]);
        assert!(hints.len() == 1 && hints[0].contains("health around 19:00"));
        let mut pdata = json!({"items":[{"id":"rem-1","kind":"reminder","title":"Pay Credit Card","external_id":"ek-1","status":"applied"}]});
        assert_eq!(reconcile_completed_reminders(&hive, &mut pdata, &[json!({"external_id":"ek-1","title":"Pay Credit Card","completed":true})]), 1);
        assert_eq!((&pdata["items"][0]["checkin"], &pdata["items"][0]["proof"]), (&json!("done"), &json!("apple_reminders")));
        assert!(passive_proofs(&hive)["history_stats"]["done"].as_u64().unwrap_or(0) >= 1);
        let mut linked = vec![json!({"id":"cal-1","kind":"calendar","title":"Free-Window Banking & Bills","pillar":"admin","notes":"Pay Credit Card and check Bank payment letter","reminder_titles":["Pay Credit Card"]}), json!({"id":"rem-1","kind":"reminder","title":"Pay Credit Card","pillar":"admin"}), json!({"id":"rem-2","kind":"reminder","title":"Check Bank payment letter","pillar":"admin"})];
        link_blocks_and_reminders(&mut linked);
        assert_eq!((&linked[0]["reminder_ids"], &linked[1]["block_id"], &linked[2]["block_id"]), (&json!(["rem-1", "rem-2"]), &json!("cal-1"), &json!("cal-1")));
        let long_pref = "Future break plan: ".to_string() + &"record audio episodes, reach out to team leads, visit friends in town, ".repeat(5);
        assert!(s(&add_planner_pref(&hive, &long_pref, "always").unwrap()["text"]).len() > 260);
        assert!(!crate::memory::search(&hive.db, "visit friends Chicago podcast", "profile", 4).is_empty());
        let saved = apply_coach_memory_ops(&hive, &[json!({"op":"add","layer":"constraint","scope":"permanent","valid_until":"","domain":"health","title":"Nick gym closes 9pm","detail":"Plan workouts by 7:30pm","supersedes_id":""}), json!({"op":"add","layer":"priority","scope":"override","valid_until":"2026-12-18","domain":"health","title":"Skip legs today","detail":"Sore knee","supersedes_id":""})]);
        assert_eq!((saved.len(), coach_model(&hive)["items"].as_array().unwrap().len()), (1, 1));
        delete_coach_model_item(&hive, &s(&saved[0]["id"])).unwrap();
        assert!(coach_model(&hive)["items"].as_array().unwrap().is_empty());
        let mut queue = std::collections::VecDeque::from([("tomorrow".into(), "First".into()), ("".into(), "Second".into()), ("horizon".into(), "Later".into()), ("tomorrow".into(), "Last".into())]);
        assert_eq!((next_steer(&mut queue), next_steer(&mut queue).unwrap().1, next_steer(&mut queue).unwrap().1, next_steer(&mut queue)), (Some(("tomorrow".into(), "First\n\nSecond".into())), "Later".into(), "Last".into(), None));
        assert!(!gap_requires_auth("fitness", "Rec center winter break hours") && gap_requires_auth("medical", "Check MyChart counselor notes") && gap_requires_auth("finance", "Check Chase credit card statement"));
        let gaps = dispatch_research_gaps(&hive, &[json!({"domain":"fitness","question":"Rec center winter hours","requires_auth":false}), json!({"domain":"medical","question":"MyChart lab results","requires_auth":false})]);
        assert_eq!((&gaps[0]["auto_dispatched"], &gaps[1]["requires_auth"], &gaps[1]["auto_dispatched"]), (&json!(true), &json!(true), &json!(false)));
        assert!(hive.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap' and scope='fitness'", &[]).is_some() && hive.db.get("select 1 from objects where kind='hive_event' and json_extract(data_json,'$.event_kind')='index_gap' and scope='medical'", &[]).is_none());
        assert_eq!(save_coach_sources(&hive, &[json!("Apple Reminders"), json!("Discord"), json!("Past Meeting Notes")]).unwrap().len(), 3);
        assert!(!crate::memory::search(&hive.db, "Discord Past Meeting Notes", "profile", 4).is_empty());
        let _ = ops::put_object(&hive, &json!({"kind":"calendar_sync","scope":"apple","status":"open","title":"Apple","data":{"events":[{"title":"Club","calendar":"Club"},{"title":"Holiday","calendar":"US Holidays"}],"reminders":[{"external_id":"r-1","title":"Submit budget","list":"Club","due":"2026-12-19T10:00:00-06:00"}]}})).unwrap();
        let st = planner_state(&hive);
        assert_eq!((&st["plan"]["available_calendars"], &st["plan"]["available_reminder_lists"], st["plan"]["existing_reminders"].as_array().unwrap().len()), (&json!(["Club"]), &json!(["Club"]), 1));
        complete_existing_reminder(&hive, "r-1", "Submit budget").unwrap();
        assert!(planner_state(&hive)["plan"]["existing_reminders"].as_array().unwrap().is_empty());
        let mut applied_item = json!({"id":"cal-1","status":"applied","external_id":"ek-9","apple_id":"ek-9"});
        revert_applied_item(&mut applied_item);
        assert_eq!((&applied_item["status"], &applied_item["external_id"], &applied_item["apple_id"]), (&json!("proposed"), &json!(""), &json!("")));
        let lc1 = dispatch_life_coach_lookup(&hive, "club_campus", "Check winter dates", true).unwrap();
        hive.db.run("update tasks set status='needs' where id=?", args!(lc1));
        assert_eq!((lc1, hive.db.get("select count(*) as n from tasks where title like 'Life Coach%'", &[]).and_then(|r| r["n"].as_i64())), (dispatch_life_coach_lookup(&hive, "owner_clarification", "Check wake anchor", true).unwrap(), Some(1)));
        let long_tail = "Return keycard to front desk";
        let _ = ops::put_object(&hive, &json!({"kind":"note","status":"open","title":"Long note","data":{"text":format!("{} {long_tail}", "planning notes ".repeat(120))}})).unwrap();
        let ts = now();
        hive.db.run("insert into tasks(id,title,quote,status,at,updated,reviewed_at) values(9001,'Draw designs on paper','i have to sketch product wireframes on paper','done',?,?,0)", args!(ts - 200_000, ts - 200_000));
        for idx in 0..20i64 { hive.db.run("insert into tasks(id,title,quote,status,at,updated,reviewed_at) values(?,?,?,'done',?,?,?)", args!(9100 + idx, format!("Reviewed task {idx}"), format!("reviewed quote {idx} long enough"), ts - idx * 1000, ts - idx * 1000, ts)); }
        let thoughts = owner_jotted_thoughts(&hive);
        assert!(thoughts.iter().any(|t| s(&t["text"]).contains(long_tail)) && thoughts.iter().any(|t| s(&t["text"]).contains("sketch product wireframes on paper")));
        hive.db.run("insert into tasks(id,title,quote,status,outcome,at,updated,reviewed_at) values(9501,'Fix Car Underbody Panel','fix car underbody panel','done','Scheduled repair and confirmed panel fixed',?,?,0)", args!(ts, ts));
        assert!(owner_jotted_thoughts(&hive).iter().all(|t| t["task_id"] != 9501));
        let work = completed_work_evidence(&hive);
        assert!(matches_completed_evidence("Fix Car Underbody Panel", &[], &work) && matches_completed_evidence("[Hive] Pay Credit Card Bill", &[json!({"title":"Pay Credit Card Bill","completed":true})], &[]));
        let mut plan_reconcile = json!({"items":[{"id":"rem-car","kind":"reminder","title":"Fix Car Underbody Panel","external_id":"","status":"applied"}]});
        assert_eq!((reconcile_completed_reminders(&hive, &mut plan_reconcile, &[]), &plan_reconcile["items"][0]["proof"]), (1, &json!("hive_task")));
        let compact = planner_state_compact(&hive);
        assert!(compact.get("prefs").is_none() && compact["plan"].get("existing_events").is_none() && compact["plan"].get("existing_reminders").is_none());
        let (long_u, long_c) = (format!("Owner:\n\n{}\nEND_U", "Priority details and milestones. ".repeat(60)), format!("### Plan\n\n{}\nEND_C", "Structured multi-paragraph coaching guidance. ".repeat(65)));
        let mut cm_f = coach_model(&hive);
        append_coach_thread(&mut cm_f, 2_000_000, &long_u, &long_c, &[], json!([]), Value::Null, json!([]), 0);
        save_coach_model(&hive, &cm_f).unwrap();
        for st_v in [planner_state(&hive), planner_state_compact(&hive)] { assert_eq!((s(&st_v["coach"]["thread"][0]["user"]), s(&st_v["coach"]["thread"][0]["coach"]), s(&st_v["coach"]["last_reply"]), st_v["coach"]["last_at"].as_i64()), (long_u.clone(), long_c.clone(), long_c.clone(), Some(2_000_000))); }
        assert_eq!(handle_action(&hive, &json!({"kind":"coach_say","title":"Check-In","message":format!("{}\nEND_SAY", "Direct coach guidance. ".repeat(80))})).unwrap()["ok"], true);
        let after_say = planner_state_compact(&hive);
        assert!(s(&after_say["coach"]["last_reply"]).contains("**Check-In**") && s(&after_say["coach"]["last_reply"]).ends_with("END_SAY") && s(&after_say["coach"]["thread"][0]["user"]).is_empty());
        let la = handle_action(&hive, &json!({"kind": "launch_agent", "title": "Research funding options", "prompt": "List upcoming open student project grants."})).unwrap();
        let ltid = la["task_id"].as_i64().unwrap();
        assert!(ltid > 0 && la["parent_task_id"] == 0 && hive.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as p from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(ltid)).unwrap()["p"].as_i64() == Some(0));
    }
}
