//! Generalized Personal-OS Engine: owner-agnostic Goal & Responsibility Graph (`life_goal`),
//! Signal Lenses (`life_signal`), Prerequisite Knowledge Tree & Quizzes (`knowledge_node`),
//! and Action-Native Opportunities (`opportunity` with inline editors & auto check-off).
use crate::{db::now, hive::{runner, Hive}, ops};
pub use crate::db::life_os_sync::{
    active_window_for, apple_overlay, available_apple_categories, checkin_plan_item,
    complete_existing_reminder, dismiss_life_plan, link_blocks_and_reminders, normalize_iso,
    passive_proofs, planner_history, reconcile_completed_reminders, record_checkin_history,
    resolve_overlaps, revert_applied_item, slippage_hints, sync_planner_proofs, title_overlap,
    undo_life_plan, update_plan_items,
};
pub(crate) use crate::db::life_os_sync::{
    apply_life_plan, apply_must_complete_to_reminders, collect_dismissed_titles,
    collect_must_complete_keys, collect_must_complete_tasks, fetch_mac_reminders,
    filter_due_soon_reminders, fmt_iso_with_offset, is_dismissed_title, matches_must_complete,
    next_local_day, online_mac_node, save_plan_object,
};
#[cfg(test)]
use crate::db::life_os_sync::sync_selection;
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

pub(crate) fn timing_constraints_digest(hive: &Hive) -> Value {
    let bm = latest_obj(hive, "behavioral_model");
    json!({"circadian": bm["circadian"]})
}

pub(crate) fn completed_work_evidence(hive: &Hive) -> Vec<Value> {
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
    let win = active_window_for(hive);
    let plan = match hive.db.get("select id, status, updated, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) {
        Some(r) => {
            let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
            d["id"] = r["id"].clone(); d["status"] = r["status"].clone(); d["updated"] = r["updated"].clone();
            let mc_keys = collect_must_complete_keys(&d);
            if d["existing_reminders"].as_array().is_none_or(|a| a.is_empty()) {
                let mut rems = cs_rems;
                apply_must_complete_to_reminders(&mut rems, &mc_keys);
                d["existing_reminders"] = json!(rems);
            } else if let Some(arr) = d["existing_reminders"].as_array_mut() {
                apply_must_complete_to_reminders(arr, &mc_keys);
            }
            if d["available_calendars"].as_array().is_none_or(|a| a.is_empty()) && !cs_cals.is_empty() { d["available_calendars"] = json!(cs_cals); }
            if d["available_reminder_lists"].as_array().is_none_or(|a| a.is_empty()) && !cs_lists.is_empty() { d["available_reminder_lists"] = json!(cs_lists); }
            Some(d)
        }
        None if !cs_rems.is_empty() || !cs_evs.is_empty() => Some(json!({"status":"empty","items":[],"existing_events":cs_evs,"existing_reminders":cs_rems,"available_calendars":cs_cals,"available_reminder_lists":cs_lists})),
        None => None,
    };
    json!({"mode": cfg["mode"], "weekly_day": cfg["weekly_day"], "interval_hours": cfg["interval_hours"], "last_run_at": cfg["last_run_at"], "last_error": cfg["last_error"], "running": PLANNER_RUNNING.load(Ordering::SeqCst), "queued_count": PENDING_STEER.lock().unwrap().len(), "pending_messages": pending_coach_messages(), "active_window": {"start_min": win.start_min, "end_min": win.end_min, "label": win.label()}, "prefs": planner_prefs(hive), "coach": coach_model(hive), "owner_tasks": open_owner_tasks(hive), "plan": plan})
}

/// Compact `life_planner` summary for `/api/state`: strips heavy Apple events/reminders/prefs,
/// while preserving full untruncated Life Coach conversation messages and latest coach reply.
pub fn planner_state_compact(hive: &Hive) -> Value {
    let cfg = planner_config(hive);
    let plan = hive.db.get("select id, status, updated, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).map(|r| {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let items: Vec<Value> = d["items"].as_array().into_iter().flatten().filter(|i| !matches!(s(&i["status"]).as_str(), "dismissed" | "undone")).take(60)
            .map(|i| json!({"id": s(&i["id"]), "kind": s(&i["kind"]), "title": short(&s(&i["title"]), 80), "start": s(&i["start"]), "end": s(&i["end"]), "due": s(&i["due"]), "list": s(&i["list"]), "category": s(&i["category"]), "status": s(&i["status"]), "priority": i["priority"].as_i64().unwrap_or(5), "must_complete": i["must_complete"].as_bool().unwrap_or(false), "external_id": s(&i["external_id"])})).collect();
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

pub fn maybe_run_planner(hive: &Arc<Hive>) -> bool {
    let cfg = planner_config(hive);
    if s(&cfg["mode"]) == "off" || PLANNER_RUNNING.load(Ordering::SeqCst) || hive.is_stub() || online_mac_node(hive).is_none() { return false; }
    let goals = hive.db.get("select count(*) as n from objects where kind='life_goal' and status not in ('deleted','archived')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let mems = hive.db.get("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    if goals == 0 && mems < 5 { return false; }
    let (ts, last) = (now(), cfg["last_run_at"].as_i64().unwrap_or(0));
    let due_ms = cfg["interval_hours"].as_i64().unwrap_or(12).max(2) * 3_600_000;
    let idx_done = hive.db.get("select coalesce(max(updated),0) as t from tasks where status='done' and lower(title) like 'index my life%'", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
    let steered_at = planner_state(hive)["plan"]["steered_at"].as_i64().unwrap_or(0);
    if steered_at > 0 && ts.saturating_sub(steered_at) < 12 * 3_600_000 { return false; }
    if last > 0 && ts.saturating_sub(last) < due_ms && !(idx_done > last && ts.saturating_sub(last) >= 4 * 3_600_000) { return false; }
    let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle(&h, false, "", ""); });
    true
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
    let skip_titles = collect_dismissed_titles(&prev);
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
    let active_constraints: Vec<Value> = cmodel["items"].as_array().into_iter().flatten().filter(|m| { let vu = s(&m["valid_until"]); vu.is_empty() || vu >= today_day }).cloned().collect();
    let active_window = crate::db::life_coach_ext::resolve_active_window(&timing_ctx["circadian"], &active_constraints);
    let today_remaining = crate::db::life_coach_ext::today_remaining_window(&local_now, &tz_off, active_window);
    let owner_wants_today = horizon_override == "today" || crate::db::life_coach_ext::owner_requests_today(steer_instruction);
    let week_days = crate::db::life_coach_ext::week_day_labels(&local_now, &tz_off, 14);
    let target_day = if owner_wants_today || !today_remaining.is_empty() { today_day.clone() } else { tomorrow_day.clone() };
    let _ = weekday;
    let prev_mc_keys = collect_must_complete_keys(&prev);
    if let Some(arr) = reminders_v.as_array_mut() { apply_must_complete_to_reminders(arr, &prev_mc_keys); }
    let must_complete_tasks = collect_must_complete_tasks(&prev, &reminders_v);
    let recent_thread: Vec<Value> = cmodel["thread"].as_array().into_iter().flatten().take(6).cloned().collect();
    let goals_ref: Vec<Value> = snap["goals"].as_array().into_iter().flatten().map(|g| json!({"id": g["id"], "title": g["title"]})).collect();
    let horizon = "horizon";
    let mut source_corpus = build_source_corpus(&reminders_v, &jotted, steer_instruction, &recent_thread, &prefs, prev["items"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let (goal_ids, source_kind) = (json!({"type":"array","items":{"type":"integer"}}), json!({"type":"string","enum":["existing_reminder","jotted_thought","owner_note","coach_message","attached_image","owner_task"]}));
    let launch_agents = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","prompt","folder","project","block_id"],"properties":{"title":{"type":"string"},"prompt":{"type":"string"},"folder":{"type":"string"},"project":{"type":"string"},"block_id":{"type":"string"}}}});
    let memory_ops = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["op","layer","scope","valid_until","domain","title","detail","supersedes_id"],"properties":{"op":{"type":"string","enum":["add","invalidate"]},"layer":{"type":"string","enum":["priority","pattern","constraint","playbook"]},"scope":{"type":"string","enum":["permanent","seasonal","override"]},"valid_until":{"type":"string"},"domain":{"type":"string"},"title":{"type":"string"},"detail":{"type":"string"},"supersedes_id":{"type":"string"}}}});
    let playbook_card = json!({"type":"object","additionalProperties":false,"required":["title","summary","steps","suggested_reminders"],"properties":{"title":{"type":"string"},"summary":{"type":"string"},"steps":{"type":"array","items":{"type":"string"}},"suggested_reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","notes","pillar"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"notes":{"type":"string"},"pillar":{"type":"string"}}}}}});
    let horizon_days = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["date","theme","focus"],"properties":{"date":{"type":"string"},"theme":{"type":"string"},"focus":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","pillar","goal_ids","source_kind","source_quote"],"properties":{"goal_ids":goal_ids,"title":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"source_kind":source_kind,"source_quote":{"type":"string"}}}}}}});
    let blocks = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","start","end","calendar","pillar","goal_ids","reminder_titles","must_complete","source_kind","source_quote"],"properties":{"title":{"type":"string"},"start":{"type":"string"},"end":{"type":"string"},"calendar":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"goal_ids":goal_ids,"reminder_titles":{"type":"array","items":{"type":"string"}},"must_complete":{"type":"boolean"},"source_kind":source_kind,"source_quote":{"type":"string"}}}});
    let reminders = json!({"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","list","priority","must_complete","pillar","rationale","notes","source_kind","source_quote"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"list":{"type":"string"},"priority":{"type":"integer"},"must_complete":{"type":"boolean"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"},"source_kind":source_kind,"source_quote":{"type":"string"}}}});
    let schema = json!({"type":"object","additionalProperties":false,"required":["coach_reply","should_update_plan","workspace_edit_request","launch_agents","extracted_image_tasks","memory_ops","playbook_card","research_gaps","completed_existing_reminders","summary","daily_budget_note","horizon_days","blocks","reminders"],"properties":{
        "coach_reply":{"type":"string"}, "should_update_plan":{"type":"boolean"}, "workspace_edit_request":{"type":"string"}, "launch_agents":launch_agents, "extracted_image_tasks":{"type":"array","items":{"type":"string"}},
        "memory_ops":memory_ops, "playbook_card":playbook_card, "horizon_days":horizon_days, "blocks":blocks, "reminders":reminders, "summary":{"type":"string"}, "daily_budget_note":{"type":"string"},
        "research_gaps":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["domain","question","requires_auth"],"properties":{"domain":{"type":"string"},"question":{"type":"string"},"requires_auth":{"type":"boolean"}}}},
        "completed_existing_reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["external_id","title","evidence"],"properties":{"external_id":{"type":"string"},"title":{"type":"string"},"evidence":{"type":"string"}}}}
    }});
    let due_soon_rems = filter_due_soon_reminders(&reminders_v, &tomorrow_day, &tz_off);
    let all_attachments: Vec<String> = steer_instruction.lines().filter_map(|l| l.trim().strip_prefix("Attachment:").map(str::trim).filter(|p| !p.is_empty()).map(String::from)).collect();
    let attached_files: Vec<String> = all_attachments.iter().filter(|p| std::path::Path::new(p).is_file()).cloned().collect();
    let missing_local_imgs = crate::db::life_coach_ext::unuploaded_local_paths(steer_instruction);
    let att_hint = if !attached_files.is_empty() { format!("ATTACHED OWNER IMAGES/FILES ({} attached — READ EVERY FILE PATH BELOW, EXTRACT EVERY SINGLE CONCRETE TASK INTO `extracted_image_tasks`, AND GIVE EVERY ONE A SCHEDULED BLOCK + REMINDER WITH `source_kind: \"attached_image\"`):\n{}\n\n", attached_files.len(), attached_files.join("\n")) } else if !missing_local_imgs.is_empty() { format!("NOTE: The owner pasted {} local Mac file path(s) ({}) that were not uploaded to the server yet — tell them clearly in `coach_reply` to re-attach those images using the paperclip or drag-and-drop in the composer so you can read every task inside them.\n\n", missing_local_imgs.len(), short(&missing_local_imgs.join(", "), 200)) } else { String::new() };
    let steer_head = if steer_instruction.trim().is_empty() { String::new() } else { format!("{att_hint}LATEST OWNER MESSAGE TO LIFE COACH (HIGHEST PRIORITY — ANSWER DIRECTLY IN `coach_reply` AND OBEY EVERY CONSTRAINT LITERALLY):\n\"\"\"\n{}\n\"\"\"\n\n", steer_instruction.trim()) };
    let prompt = format!("{steer_head}You are Hive's owner-grounded Life Coach — a full Hive agent with live Hive MCP tools (`launch_agent`, `schedule_task`, `ui`, `memory`, `objects`, `history`, `rule`, `manage_worker`, `life_coach`). Turn ONLY the owner's actual explicit commitments, attached image tasks, and stated intentions into realistic flexible dashed time blocks distributed across TODAY and the upcoming week(s), plus bundled reminders — NEVER invent activities from the Knowledge Base.\n0. **STRICT OWNER-ORIGINATED RULE (NON-NEGOTIABLE):** Every item in `blocks`, `reminders`, and `horizon_days[].focus` MUST originate strictly from `EXPLICIT_OWNER_COMMITMENTS` (`existing_reminders`, `must_complete_tasks`, `owner_jotted_thoughts`, `coach_messages`, `steer_instruction`, or `attached_files`). `TIMING_CONSTRAINTS_ONLY` (`active_constraints`, `circadian`, `active_window`, `existing_events`, `goals_for_tagging_only`) may ONLY constrain timing/windows/durations and `goal_ids` tagging — NEVER originate unrequested tasks.\n1. **STRICT HUMAN-ONLY LONG-TERM GOALS:** NEVER create, invent, infer, auto-generate, edit, or delete Long-Term Goals (`life_goal`) via any tool or action. Long-Term Goals are strictly human-authored by the owner directly in the UI (only read `goals_for_tagging_only` to tag `goal_ids`).\n2. **LAUNCH REAL HIVE AGENTS IMMEDIATELY (NEVER FAKE \"KICK OFF AGENT\" BLOCKS):** Whenever the owner asks to have agents start, do, run, scout, research, or work on tasks now, IMMEDIATELY call the core `launch_agent(title, prompt, ...)` MCP tool (once per independent task — or populate `launch_agents` if MCP is unavailable) to spawn real standalone top-level Hive agents visible immediately on Hive Home, and report each launched agent `#id` in `coach_reply`. NEVER create human calendar blocks titled `\"Kick off agent: ...\"`, `\"Start agent ...\"`, or `\"Run agent ...\"`! Leave `launch_agents` empty `[]` when no agents need launching.\n3. **MUST COMPLETE FIRST (STRICTLY OWNER-CONTROLLED) + CIRCADIAN WINDOW + MULTI-DAY SPREAD:** ALWAYS prioritize every task in `must_complete_tasks` (explicitly marked `must_complete: true` by the owner in `existing_reminders`/`previous_plan_items`) FIRST into the earliest available slots inside `active_window`. `must_complete` is strictly owner-controlled — NEVER auto-mark any task as `must_complete: true` yourself (leave `must_complete: false` unless it is already in `must_complete_tasks`). Strictly respect `active_window` (`{}`) — NEVER place routine or overflow blocks before `active_window` start. Check `today` and `today_remaining_window` first to schedule 1-3 realistic ready blocks TODAY starting after `local_now + 15m` (and never before `active_window` start) with zero overlap against `existing_events`, then spread remaining tasks across `week_days` targeting **3-5 focused blocks (~2-4 hours) per day** with **at least 15-minute gaps**.\n4. **COMPLETE COVERAGE OF EVERY ATTACHED IMAGE & TEXT TASK:** Read EVERY file in `attached_files`, list EVERY distinct actionable task in `extracted_image_tasks`, and create a scheduled block (spread across today/this week/next week) plus a staged reminder (if not already in `existing_reminders`) for EVERY ONE — never silently drop tasks.\n5. **REQUIRED VERBATIM PROVENANCE:** Every block, reminder, and focus item MUST include `source_kind` (`existing_reminder` | `jotted_thought` | `owner_note` | `coach_message` | `attached_image` | `owner_task`) and `source_quote` (exact short verbatim phrase from that source or image). Use `attached_image` ONLY for tasks read from `attached_files` or carried forward from `previous_plan_items`.\n6. **UNIFIED CHECK-IN & RESCHEDULING:** If the owner says they finished something, ran over, or want a task moved to another day/week/month, update it cleanly and include finished reminders in `completed_existing_reminders` (with `external_id`, `title`, and `evidence`).\n7. **CALENDAR INTEGRITY & NO PADDING:** NEVER duplicate any existing Apple Reminder in `reminders`, and NEVER regenerate any task listed in `skip_titles` (owner-deleted/dismissed items) unless the owner explicitly asks for it in `steer_instruction`. Leave unscheduled time open rather than padding. Pick best-matching names from `available_calendars` (fallback `\"Hive\"`) and `available_reminder_lists`. Use brief, self-contained titles (ISO-8601 with seconds + exact `tz_offset`).\n8. **`coach_reply` & SELF-EDIT WORKSPACE:** `coach_reply` is your direct, untruncated voice to the owner (shown immediately in both Workspace and Logs). Give a complete, practical, well-structured Markdown answer (never cut yourself short; when the owner asks a question, talks through priorities/mental models, or doesn't need calendar edits, answer thoroughly in `coach_reply` and set `should_update_plan: false` so you reply cleanly without churning the schedule). Keep `playbook_card.title` empty `\"\"` unless explicitly asked for a step-by-step playbook. Emit `memory_ops` only for real owner constraints/rules, and `research_gaps` only for concrete factual gaps blocking an explicit commitment. Whenever the owner asks to change, add, fix, or customize Life Coach's own UI/workspace, populate `workspace_edit_request` with the concrete UI request (empty `\"\"` otherwise).", active_window.label());
    let input = json!({"now_ms": now(), "local_now": local_now, "today": today_day, "tomorrow": tomorrow_day, "today_remaining_window": today_remaining, "active_window": {"start_min": active_window.start_min, "end_min": active_window.end_min, "label": active_window.label()}, "week_days": week_days, "target_day": target_day, "tz": tz, "tz_offset": tz_off, "horizon": horizon, "EXPLICIT_OWNER_COMMITMENTS": {"steer_instruction": steer_instruction, "attached_files": attached_files, "must_complete_tasks": must_complete_tasks, "existing_reminders": reminders_v, "existing_reminders_due_soon": due_soon_rems, "owner_jotted_thoughts": jotted, "coach_messages": recent_thread, "explicit_owner_rules": prefs}, "ALREADY_COMPLETED_EVIDENCE": {"completed_reminders": done_rems_v, "completed_work": completed_work}, "TIMING_CONSTRAINTS_ONLY": {"active_constraints": active_constraints, "circadian": timing_ctx["circadian"], "active_window": {"start_min": active_window.start_min, "end_min": active_window.end_min, "label": active_window.label()}, "coach_sources": cmodel["sources"], "existing_events": events_v, "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "goals_for_tagging_only": goals_ref, "slippage_hints": hints, "checkin_history": history.iter().take(8).collect::<Vec<_>>(), "previous_plan_items": prev["items"].clone(), "skip_titles": skip_titles}}).to_string();
    let cwd = hive.repo.as_deref().unwrap_or(&hive.state);
    struct McpGuard<'a>(&'a Arc<Hive>, String);
    impl Drop for McpGuard<'_> { fn drop(&mut self) { if !self.1.is_empty() { self.0.mcp.lock().unwrap().remove(&self.1); self.0.release_all(0); } } }
    let tok = crate::api::random(24);
    let mcp_url = (!hive.local.is_empty()).then(|| { hive.mcp.lock().unwrap().insert(tok.clone(), (0, 0)); format!("{}/mcp/{tok}", hive.local) });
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
                let mut items = materialize_plan_items(&plan, &PlanGenCtx {
                    ts, tz_off: &tz_off, local_now: &local_now, include_today: owner_wants_today || !today_remaining.is_empty(),
                    active_window, source_corpus: &source_corpus, has_images, done_rems: done_rems_all,
                    completed_work: &completed_work, auto_completed_titles: &auto_completed_titles,
                    avail_cals: &avail_cals, avail_lists: &avail_lists, prev_mc_keys: &prev_mc_keys,
                    goals: &snap["goals"], ex_evs: events_v.as_array().map(Vec::as_slice).unwrap_or(&[]),
                    ex_rems: reminders_v.as_array().map(Vec::as_slice).unwrap_or(&[]),
                    dismissed_titles: &skip_titles, steer_instruction,
                });
                let hdays: Vec<Value> = plan["horizon_days"].as_array().into_iter().flatten().take(31).enumerate().filter_map(|(di, d)| {
                    let focus: Vec<Value> = d["focus"].as_array().into_iter().flatten().take(5).enumerate().filter_map(|(fi, f)| {
                        let (src_kind, src_quote) = grounded_provenance_ext(f, &source_corpus, has_images)?;
                        let fttl = s(&f["title"]);
                        if is_dismissed_title(&fttl, &skip_titles, steer_instruction) { return None; }
                        Some(json!({"id": format!("f-{di}-{fi}"), "title": short(&fttl, 72), "pillar": s(&f["pillar"]), "goal_ids": linked_goals(f, &snap["goals"]), "source_kind": src_kind, "source_quote": src_quote}))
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
                let mut next_plan = json!({"horizon": horizon, "target_day": target_day, "summary": short(&s(&plan["summary"]), 180), "daily_budget_note": short(&s(&plan["daily_budget_note"]), 110), "tz": tz, "tz_offset": tz_off, "local_now": local_now, "generated_at": ts, "steered_at": steered_at, "applied_at": 0, "available_calendars": avail_cals, "available_reminder_lists": avail_lists, "horizon_days": hdays, "items": items, "existing_events": events_v, "existing_reminders": reminders_v, "completed_reminders": done_rems_v, "dismissed_titles": skip_titles});
                next_plan["must_complete_keys"] = json!(collect_must_complete_keys(&next_plan));
                let _ = save_plan_object(hive, "proposed", &next_plan);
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

struct PlanGenCtx<'a> {
    ts: i64, tz_off: &'a str, local_now: &'a str, include_today: bool,
    active_window: crate::db::life_coach_ext::ActiveWindow, source_corpus: &'a [String], has_images: bool,
    done_rems: &'a [Value], completed_work: &'a [Value], auto_completed_titles: &'a [String],
    avail_cals: &'a [String], avail_lists: &'a [String], prev_mc_keys: &'a [String], goals: &'a Value,
    ex_evs: &'a [Value], ex_rems: &'a [Value], dismissed_titles: &'a [String], steer_instruction: &'a str,
}

fn materialize_plan_items(plan: &Value, ctx: &PlanGenCtx<'_>) -> Vec<Value> {
    let mut items = Vec::new();
    for (i, b) in plan["blocks"].as_array().into_iter().flatten().take(80).enumerate() {
        let (title, start, end) = (s(&b["title"]).trim().to_string(), normalize_iso(&s(&b["start"]), ctx.tz_off), normalize_iso(&s(&b["end"]), ctx.tz_off));
        let Some((src_kind, src_quote)) = grounded_provenance_ext(b, ctx.source_corpus, ctx.has_images) else { continue; };
        if is_dismissed_title(&title, ctx.dismissed_titles, ctx.steer_instruction) || matches_completed_evidence(&title, ctx.done_rems, ctx.completed_work) || ctx.auto_completed_titles.iter().any(|t| title_overlap(t, &title) >= 0.72) { continue; }
        if !title.is_empty() && !start.is_empty() && !end.is_empty() {
            let raw_cal = s(&b["calendar"]).trim().to_string();
            let cal = ctx.avail_cals.iter().find(|c| c.eq_ignore_ascii_case(&raw_cal)).cloned().unwrap_or_else(|| if raw_cal.is_empty() { "Hive".into() } else { raw_cal });
            let rts: Vec<String> = b["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(|x| x.trim().to_string())).filter(|x| !x.is_empty()).collect();
            let mc = matches_must_complete(b, ctx.prev_mc_keys);
            items.push(json!({"id": format!("cal-{}-{}", ctx.ts, i + 1), "kind": "calendar", "title": short(&title, 72), "start": start, "end": end, "calendar": cal, "pillar": s(&b["pillar"]), "category": s(&b["pillar"]), "priority": if mc { 1 } else { 5 }, "must_complete": mc, "goal_ids": linked_goals(b, ctx.goals), "reminder_titles": rts, "reminder_ids": [], "source_kind": src_kind, "source_quote": src_quote, "included": true, "status": "pending", "external_id": ""}));
        }
    }
    crate::db::life_coach_ext::spread_crammed_blocks(&mut items, ctx.ex_evs, ctx.local_now, ctx.tz_off, ctx.include_today, ctx.active_window);
    resolve_overlaps(&mut items, ctx.ex_evs, ctx.tz_off);
    for (i, r) in plan["reminders"].as_array().into_iter().flatten().take(60).enumerate() {
        let title = s(&r["title"]).trim().to_string();
        let Some((src_kind, src_quote)) = grounded_provenance_ext(r, ctx.source_corpus, ctx.has_images) else { continue; };
        let clean_title = hive_protocol::strip_hive_apple_prefix(&title);
        if clean_title.is_empty() || is_dismissed_title(clean_title, ctx.dismissed_titles, ctx.steer_instruction) || matches_completed_evidence(clean_title, ctx.done_rems, ctx.completed_work) || ctx.auto_completed_titles.iter().any(|t| title_overlap(t, clean_title) >= 0.72) || ctx.ex_rems.iter().any(|er| { let raw_et = s(&er["title"]); let et = hive_protocol::strip_hive_apple_prefix(&raw_et); et.eq_ignore_ascii_case(clean_title) || title_overlap(et, clean_title) >= 0.72 }) { continue; }
        let due = { let d = s(&r["due"]); if d.trim().is_empty() { String::new() } else { normalize_iso(&d, ctx.tz_off) } };
        let raw_lst = s(&r["list"]).trim().to_string();
        let lst = ctx.avail_lists.iter().find(|l| l.eq_ignore_ascii_case(&raw_lst)).cloned().unwrap_or(raw_lst);
        let mc = matches_must_complete(r, ctx.prev_mc_keys);
        let pri = if mc { 1 } else { r["priority"].as_i64().unwrap_or(5).clamp(0, 9) };
        items.push(json!({"id": format!("rem-{}-{}", ctx.ts, i + 1), "kind": "reminder", "title": short(&title, 64), "due": due, "list": lst, "priority": pri, "must_complete": mc, "pillar": s(&r["pillar"]), "rationale": short(&s(&r["rationale"]), 160), "notes": short(&s(&r["notes"]), 320), "source_kind": src_kind, "source_quote": src_quote, "block_id": "", "included": true, "status": "pending", "external_id": ""}));
    }
    link_blocks_and_reminders(&mut items);
    items
}

fn linked_goals(item: &Value, goals: &Value) -> Vec<i64> {
    let mut links = Vec::new();
    for id in item["goal_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
        if !links.contains(&id) && goals.as_array().is_some_and(|a| a.iter().any(|g| g["id"] == id)) { links.push(id); }
        if links.len() == 2 { break; }
    }
    links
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

    #[test]
    fn materialize_plan_items_filters_deleted_titles_and_blocks_ai_must_complete() {
        let hive = test_hive();
        save_plan_object(&hive, "proposed", &json!({
            "generated_at": 500,
            "items": [
                {"id":"cal-del","kind":"calendar","title":"Organize storage closet","start":"2026-12-26T14:00:00-06:00","end":"2026-12-26T15:00:00-06:00","status":"pending","external_id":""},
                {"id":"cal-mc","kind":"calendar","title":"Submit grant application","start":"2026-12-26T15:30:00-06:00","end":"2026-12-26T16:30:00-06:00","status":"applied","external_id":"ek-mc","must_complete":true,"priority":1},
                {"id":"cal-ai","kind":"calendar","title":"Read blog post","start":"2026-12-26T17:00:00-06:00","end":"2026-12-26T17:45:00-06:00","status":"pending","external_id":"","must_complete":false}
            ],
            "dismissed_titles": []
        })).unwrap();
        // Owner deletes "Organize storage closet" via update_plan_items.
        update_plan_items(&hive, &json!({"generated_at": 500, "delete_id": "cal-del"})).unwrap();
        let prev = planner_state(&hive)["plan"].clone();
        let dismissed = collect_dismissed_titles(&prev);
        let prev_mc_keys = collect_must_complete_keys(&prev);
        assert_eq!(dismissed, vec!["Organize storage closet".to_string()]);
        assert!(!dismissed.iter().any(|t| t == "Submit grant application"), "applied item must not pollute dismissed_titles");

        let llm_plan = json!({
            "blocks": [
                {"title":"Organize storage closet","start":"2026-12-26T14:00:00-06:00","end":"2026-12-26T15:00:00-06:00","calendar":"Hive","pillar":"admin","goal_ids":[],"reminder_titles":[],"must_complete":true,"source_kind":"existing_reminder","source_quote":"Organize storage closet"},
                {"title":"Read blog post","start":"2026-12-26T16:00:00-06:00","end":"2026-12-26T16:45:00-06:00","calendar":"Hive","pillar":"learning","goal_ids":[],"reminder_titles":[],"must_complete":true,"source_kind":"existing_reminder","source_quote":"Read blog post"},
                {"title":"Submit grant application","start":"2026-12-26T18:00:00-06:00","end":"2026-12-26T19:00:00-06:00","calendar":"Hive","pillar":"club","goal_ids":[],"reminder_titles":[],"must_complete":false,"source_kind":"existing_reminder","source_quote":"Submit grant application"}
            ],
            "reminders": [
                {"title":"Organize storage closet","due":"2026-12-26T14:00:00-06:00","list":"Hive","priority":5,"must_complete":true,"pillar":"admin","rationale":"","notes":"","source_kind":"existing_reminder","source_quote":"Organize storage closet"},
                {"title":"Read blog post","due":"2026-12-26T16:00:00-06:00","list":"Hive","priority":5,"must_complete":true,"pillar":"learning","rationale":"","notes":"","source_kind":"existing_reminder","source_quote":"Read blog post"},
                {"title":"Submit grant application","due":"2026-12-26T18:00:00-06:00","list":"Hive","priority":5,"must_complete":false,"pillar":"club","rationale":"","notes":"","source_kind":"existing_reminder","source_quote":"Submit grant application"}
            ]
        });
        let corpus = vec!["organize storage closet".into(), "read blog post".into(), "submit grant application".into()];
        let win = crate::db::life_coach_ext::ActiveWindow { start_min: 760, end_min: 1530 };
        let items = materialize_plan_items(&llm_plan, &PlanGenCtx {
            ts: 600, tz_off: "-06:00", local_now: "2026-12-26T12:00:00-06:00", include_today: true, active_window: win,
            source_corpus: &corpus, has_images: false, done_rems: &[], completed_work: &[], auto_completed_titles: &[],
            avail_cals: &["Hive".into()], avail_lists: &["Hive".into()], prev_mc_keys: &prev_mc_keys,
            goals: &json!([]), ex_evs: &[], ex_rems: &[], dismissed_titles: &dismissed, steer_instruction: "",
        });
        assert!(items.iter().all(|i| !s(&i["title"]).eq_ignore_ascii_case("Organize storage closet")), "deleted item must not be regenerated");
        let ai_blk = items.iter().find(|i| i["kind"] == "calendar" && i["title"] == "Read blog post").unwrap();
        let ai_rem = items.iter().find(|i| i["kind"] == "reminder" && i["title"] == "Read blog post").unwrap();
        assert_eq!((ai_blk["must_complete"].as_bool(), ai_rem["must_complete"].as_bool()), (Some(false), Some(false)), "AI-proposed must_complete must be ignored");
        let mc_blk = items.iter().find(|i| i["kind"] == "calendar" && i["title"] == "Submit grant application").unwrap();
        let mc_rem = items.iter().find(|i| i["kind"] == "reminder" && i["title"] == "Submit grant application").unwrap();
        assert_eq!((mc_blk["must_complete"].as_bool(), mc_blk["priority"].as_i64(), mc_rem["must_complete"].as_bool(), mc_rem["priority"].as_i64()), (Some(true), Some(1), Some(true), Some(1)), "owner-toggled must_complete must be preserved");

        // Explicitly asking for the deleted item in steer_instruction allows it to be scheduled again.
        let steered = materialize_plan_items(&llm_plan, &PlanGenCtx {
            ts: 601, tz_off: "-06:00", local_now: "2026-12-26T12:00:00-06:00", include_today: true, active_window: win,
            source_corpus: &corpus, has_images: false, done_rems: &[], completed_work: &[], auto_completed_titles: &[],
            avail_cals: &["Hive".into()], avail_lists: &["Hive".into()], prev_mc_keys: &prev_mc_keys,
            goals: &json!([]), ex_evs: &[], ex_rems: &[], dismissed_titles: &dismissed,
            steer_instruction: "Actually please schedule Organize storage closet this afternoon",
        });
        assert!(steered.iter().any(|i| i["kind"] == "calendar" && i["title"] == "Organize storage closet"));
    }
}
