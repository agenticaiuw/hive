//! Life Coach Extensions: dedicated Task Sessions + Marketplace Workspaces, prep agents,
//! quick block delay/earlier shifts, complete-now actual-time snap + floating Next-Task HUD prompt,
//! genuine unknown-discovery Opportunities scout, long-term Goal mastery & weaknesses analytics,
//! and Life Coach's self-editable Workspace with versioned rollback.
use crate::{db::{life_os, now}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn load_active_plan(hive: &Hive) -> Result<(String, Value), String> {
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or_else(|| "No active Life Plan.".to_string())?;
    Ok((s(&row["status"]), serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}))))
}

fn find_item_index(items: &[Value], item_id: &str, query: &str) -> Option<usize> {
    let wid = item_id.trim();
    if !wid.is_empty() { if let Some(i) = items.iter().position(|x| s(&x["id"]) == wid) { return Some(i); } }
    let q = query.trim();
    if q.is_empty() { return None; }
    let ql = q.to_ascii_lowercase();
    let score = |x: &Value| -> (i64, i64) {
        let t = s(&x["title"]);
        let tl = t.to_ascii_lowercase();
        let exact = if tl == ql || tl.contains(&ql) || ql.contains(&tl) { 100 } else { (life_os::title_overlap(&t, q) * 100.0) as i64 };
        (exact, if s(&x["kind"]) == "calendar" && s(&x["checkin"]) != "done" && s(&x["status"]) != "dismissed" { 10 } else { 0 })
    };
    items.iter().enumerate().filter_map(|(i, x)| { let (sc, b) = score(x); (sc >= 45).then_some((i, sc + b)) }).max_by_key(|&(_, tot)| tot).map(|(i, _)| i)
}

fn match_workspace_app(hive: &Hive, title: &str) -> Option<(String, String)> {
    let q = title.trim();
    if q.is_empty() { return None; }
    let mut best: Option<(f64, String, String)> = None;
    for app in ops::list_apps(hive) {
        let slug = s(&app["slug"]);
        let ov = life_os::title_overlap(q, &format!("{} {} {}", s(&app["title"]), s(&app["description"]), slug));
        if ov >= 0.34 && best.as_ref().is_none_or(|b| ov > b.0) { best = Some((ov, slug, s(&app["title"]))); }
    }
    if let Some((_, slug, t)) = best { return Some((slug, t)); }
    ops::search_addons(hive, q)["addons"].as_array().and_then(|a| a.first()).map(|top| (s(&top["slug"]), s(&top["title"]))).filter(|(sl, _)| !sl.is_empty())
}

/// Open an existing dedicated Hive session for a Life Coach block/reminder, OR launch a fresh
/// task-scoped Hive session reusing any matching Marketplace Workspace App/Interface.
pub fn open_or_start_task_session(hive: &Arc<Hive>, body: &Value, prepare: bool) -> Result<Value, String> {
    let (item_id, query) = (s(&body["item_id"]), s(&body["title"]));
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let (status, mut data) = load_active_plan(hive)?;
    let items = data["items"].as_array_mut().ok_or("Invalid plan items.")?;
    let idx = find_item_index(items, &item_id, &query).ok_or("No matching schedule item found.")?;
    let it = &items[idx];
    let existing_tid = it["linked_task_id"].as_i64().unwrap_or(0);
    if !prepare && existing_tid > 0 && hive.db.get("select id from tasks where id=? and status!='dropped'", args!(existing_tid)).is_some() {
        return Ok(json!({"ok": true, "task_id": existing_tid, "existing": true, "url": format!("hive://task/{existing_tid}")}));
    }
    let (title, start, end, quote) = (s(&it["title"]), s(&it["start"]), s(&it["end"]), s(&it["source_quote"]));
    let note = { let u = s(&it["user_note"]); if u.is_empty() { s(&it["notes"]) } else { u } };
    let folder = { let f = s(&body["project_folder"]); if f.is_empty() { s(&it["project_folder"]) } else { f } };
    let deps: Vec<String> = it["depends_on"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let docs: Vec<String> = it["documents"].as_array().into_iter().flatten().map(|d| format!("- {}: {}", s(&d["label"]), s(&d["target"]))).collect();
    let explicit_slug = s(&it["workspace_slug"]);
    let matched = if !explicit_slug.is_empty() { Some((explicit_slug, title.clone())) } else { match_workspace_app(hive, &title) };
    let ws_guidance = match &matched {
        Some((slug, label)) => format!("Reuse existing Hive Workspace/Add-on `{slug}` ({label}) via `ui(action=\"use_interface\", slug=\"{slug}\", state=...)` (or install via `ui(action=\"install_addon\")` if needed) so the owner gets a familiar interactive workspace immediately."),
        None => "Check `ui(action=\"search_addons\")` first; if none fits, publish a tailored, dark-mode interactive Workspace via `ui(action=\"task_view\")` (e.g., interactive checklist, map/route planner with prioritized stops & walking times for physical errands, editable draft/editor for docs/emails respecting owner copy rules, or code workspace if tied to a repo) with clean template/state separation so it can be shared to Marketplace.".to_string(),
    };
    let mode_line = if prepare {
        "PREPARE AHEAD MODE: Gather all necessary documents, facts, contacts, routes, or materials BEFORE the owner starts this time block, render the ready interactive Workspace via `ui(action=\"task_view\")`, and keep everything ready for instant start."
    } else {
        "DEDICATED TASK SESSION: Help the owner complete this specific task directly inside Hive Desktop."
    };
    let mut prompt = format!("{mode_line}\nTask: {title}\nScheduled window: {start} -> {end}\n");
    if !quote.is_empty() { prompt.push_str(&format!("Owner provenance: \"{quote}\"\n")); }
    if !note.is_empty() { prompt.push_str(&format!("Owner note: {note}\n")); }
    if !deps.is_empty() { prompt.push_str(&format!("Depends on: {}\n", deps.join(", "))); }
    if !docs.is_empty() { prompt.push_str(&format!("Associated documents:\n{}\n", docs.join("\n"))); }
    prompt.push_str(&ws_guidance);
    let session_title = if prepare { format!("Prep: {}", short(&title, 60)) } else { short(&title, 72) };
    let mut sreq = json!({"title": session_title, "prompt": prompt, "node": "life_os"});
    if !folder.trim().is_empty() { sreq["folder"] = json!(folder.trim()); }
    let tid = hive.start_direct_session(&sreq)?["id"].as_i64().unwrap_or(0);
    items[idx]["linked_task_id"] = json!(tid);
    if let Some((slug, _)) = &matched { items[idx]["workspace_slug"] = json!(slug); }
    items[idx]["prep_status"] = json!(if prepare { "preparing" } else { "active" });
    let _ = life_os::save_plan_object(hive, &status, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "task_id": tid, "existing": false, "prepare": prepare, "matched_addon": matched.map(|(sl, lb)| json!({"slug": sl, "title": lb})), "url": format!("hive://task/{tid}")}))
}

fn dependencies_satisfied(item: &Value, all_items: &[Value]) -> bool {
    let Some(deps) = item["depends_on"].as_array() else { return true; };
    for key in deps.iter().filter_map(Value::as_str).map(str::trim).filter(|k| !k.is_empty()) {
        if let Some(p) = all_items.iter().find(|x| s(&x["id"]) == key || s(&x["title"]).eq_ignore_ascii_case(key)) {
            if s(&p["checkin"]) != "done" && s(&p["status"]) != "done" { return false; }
        }
    }
    true
}

fn is_must_complete(v: &Value) -> bool {
    v["must_complete"].as_bool().unwrap_or(false)
}

fn pick_next_ready_block(items: &[Value], skip_id: &str) -> Option<Value> {
    let mut cands: Vec<(bool, i64, i64, &Value)> = items.iter().filter(|x| {
        s(&x["kind"]) == "calendar" && s(&x["id"]) != skip_id && s(&x["checkin"]) != "done"
            && !matches!(s(&x["status"]).as_str(), "done" | "dismissed" | "undone" | "skipped")
            && dependencies_satisfied(x, items)
    }).map(|x| (!is_must_complete(x), x["priority"].as_i64().unwrap_or(5), Hive::parse_schedule_ms(&x["start"], i64::MAX), x)).collect();
    cands.sort_by_key(|(mc, pri, t, _)| (*mc, *pri, *t));
    cands.first().map(|(_, _, _, x)| json!({"id": s(&x["id"]), "title": s(&x["title"]), "start": s(&x["start"]), "end": s(&x["end"]), "pillar": s(&x["pillar"]), "must_complete": is_must_complete(x), "linked_task_id": x["linked_task_id"].as_i64().unwrap_or(0), "workspace_slug": s(&x["workspace_slug"]), "project_folder": s(&x["project_folder"]), "documents": x["documents"].clone()}))
}

/// Mark a time block completed right now, snap it to current time, complete bundled reminders, and emit Next-Task HUD.
pub fn complete_block_and_suggest_next(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let item_id = s(&body["item_id"]);
    let query = { let q = s(&body["query"]); if q.is_empty() { s(&body["title"]) } else { q } };
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let (status, mut data) = load_active_plan(hive)?;
    let tz_off = { let t = s(&data["tz_offset"]); if t.is_empty() { "-06:00".to_string() } else { t } };
    let ts = now();
    let items = data["items"].as_array_mut().ok_or("Invalid plan items.")?;
    let idx = find_item_index(items, &item_id, &query).ok_or("No matching schedule block found to complete.")?;
    let (completed_id, completed_title) = (s(&items[idx]["id"]), s(&items[idx]["title"]));
    let (mut snapped_start, mut snapped_end) = (s(&items[idx]["start"]), s(&items[idx]["end"]));
    if s(&items[idx]["kind"]) == "calendar" {
        let (orig_st, orig_en) = (Hive::parse_schedule_ms(&items[idx]["start"], 0), Hive::parse_schedule_ms(&items[idx]["end"], 0));
        let dur_ms = if orig_st > 0 && orig_en > orig_st { (orig_en - orig_st).clamp(15 * 60_000, 120 * 60_000) } else { 30 * 60_000 };
        snapped_end = life_os::fmt_iso_with_offset(ts, &tz_off);
        snapped_start = life_os::fmt_iso_with_offset(ts - dur_ms, &tz_off);
        items[idx]["start"] = json!(snapped_start);
        items[idx]["end"] = json!(snapped_end);
    }
    items[idx]["checkin"] = json!("done");
    items[idx]["checkin_at"] = json!(ts);
    let completed_snap = items[idx].clone();
    let rem_ids: Vec<String> = items[idx]["reminder_ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let mut apple_rems: Vec<(String, String)> = Vec::new();
    for rem in items.iter_mut() {
        if s(&rem["kind"]) == "reminder" && (rem_ids.contains(&s(&rem["id"])) || s(&rem["block_id"]) == completed_id) {
            rem["checkin"] = json!("done"); rem["checkin_at"] = json!(ts);
            apple_rems.push((s(&rem["external_id"]), s(&rem["title"])));
        }
    }
    let next_block = pick_next_ready_block(items, &completed_id);
    let _ = life_os::save_plan_object(hive, &status, &data)?;
    drop(_write);
    life_os::record_checkin_history(hive, &completed_snap, "done", "completed_now");
    if let Some(mac) = life_os::online_mac_node(hive) {
        for (ext, ttl) in apple_rems {
            if !ext.is_empty() || !ttl.is_empty() { let _ = hive.call_node(&mac, "mac_apple", &json!({"action":"complete_reminder","external_id":ext,"title":ttl,"completed":true}), 0, 15); }
        }
    }
    let goal_note = completed_snap["goal_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).next()
        .and_then(|gid| hive.db.get("select title from objects where id=?", args!(gid)).map(|r| format!("Progress logged toward {}", s(&r["title"])))).unwrap_or_default();
    let prompt_data = json!({"completed_id": completed_id, "completed_title": completed_title, "completed_at": ts, "snapped_start": snapped_start, "snapped_end": snapped_end, "goal_note": goal_note, "next_block": next_block, "expires_at": ts + 15 * 60_000});
    let pid = life_os::upsert_singleton(hive, "coach_prompt", "floating", "open", &format!("Completed: {}", short(&completed_title, 56)), &prompt_data)?;
    hive.bump();
    Ok(json!({"ok": true, "prompt_id": pid, "completed": completed_title, "snapped_start": snapped_start, "snapped_end": snapped_end, "next_block": next_block, "goal_note": goal_note}))
}

pub fn shift_block_time(hive: &Hive, item_id: &str, delta_mins: i64, day_offset: i64) -> Result<Value, String> {
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let (status, mut data) = load_active_plan(hive)?;
    let tz_off = { let t = s(&data["tz_offset"]); if t.is_empty() { "-06:00".to_string() } else { t } };
    let items = data["items"].as_array_mut().ok_or("Invalid plan items.")?;
    let idx = find_item_index(items, item_id, "").ok_or("No matching block found.")?;
    let (st, en) = (Hive::parse_schedule_ms(&items[idx]["start"], 0), Hive::parse_schedule_ms(&items[idx]["end"], 0));
    if st <= 0 || en <= st { return Err("Block has no valid time range.".into()); }
    let shift_ms = delta_mins * 60_000 + day_offset * 86_400_000;
    let (ns, ne) = (life_os::fmt_iso_with_offset(st + shift_ms, &tz_off), life_os::fmt_iso_with_offset(en + shift_ms, &tz_off));
    items[idx]["start"] = json!(ns); items[idx]["end"] = json!(ne);
    if s(&items[idx]["status"]) == "applied" { items[idx]["status"] = json!("proposed"); }
    let _ = life_os::save_plan_object(hive, &status, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "item_id": item_id, "start": ns, "end": ne}))
}

pub fn active_coach_prompt(hive: &Hive) -> Value {
    let Some(row) = hive.db.get("select id, status, updated, data_json from objects where kind='coach_prompt' and status='open' order by updated desc limit 1", &[]) else { return Value::Null; };
    let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let exp = d["expires_at"].as_i64().unwrap_or(0);
    if exp > 0 && now() > exp { return Value::Null; }
    d["id"] = row["id"].clone(); d
}

pub fn handle_coach_prompt_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let (action, prompt) = (s(&body["action"]).trim().to_ascii_lowercase(), active_coach_prompt(hive));
    let next_id = { let a = s(&body["item_id"]); if !a.is_empty() { a } else { s(&prompt["next_block"]["id"]) } };
    if let Some(pid) = prompt["id"].as_i64().filter(|&x| x > 0) { let _ = ops::update_object(hive, pid, &json!({"status": "done"})); }
    hive.bump();
    match action.as_str() {
        "start" if !next_id.is_empty() => open_or_start_task_session(hive, &json!({"item_id": next_id}), false),
        "delay" if !next_id.is_empty() => shift_block_time(hive, &next_id, body["minutes"].as_i64().unwrap_or(30).clamp(15, 720), 0),
        _ => Ok(json!({"ok": true, "dismissed": true})),
    }
}

pub fn known_owner_titles(hive: &Hive) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |t: String| { let c = hive_protocol::strip_hive_apple_prefix(t.trim()).trim().to_string(); if c.chars().count() >= 4 { out.push(c); } };
    for r in life_os::apple_overlay(hive).1 { push(s(&r["title"])); }
    let plan = life_os::latest_obj(hive, "life_plan");
    for k in ["existing_reminders", "items"] { for it in plan[k].as_array().into_iter().flatten() { push(s(&it["title"])); } }
    for n in life_os::list_kind(hive, "note", 60) { push(s(&n["title"])); }
    for r in hive.db.all("select title from tasks where status in ('open','working','needs','queued') and id not in (select cast(coalesce(json_extract(data_json,'$.linked_task_id'),0) as integer) from objects where kind='opportunity' and status='in_progress') order by updated desc limit 80", &[]) { push(s(&r["title"])); }
    out
}

/// Strictly enforce the owner's Unknown Opportunities definition: genuine net-new external
/// discoveries the owner did NOT already know about (grants/funding, uncontacted industry
/// engineers/speakers/mentors, fellowships, competitions, partnerships) — NEVER chores, bills,
/// citations, court/insurance/phone errands, inbox replies, or known reminders/tasks.
pub fn is_genuine_unknown_opportunity(opp: &Value, known_titles: &[String]) -> bool {
    let title = s(&opp["title"]).trim().to_string();
    if title.chars().count() < 4 { return false; }
    let (scope, data) = (s(&opp["scope"]).trim().to_ascii_lowercase(), &opp["data"]);
    let why_new = s(&data["why_new"]).trim().to_string();
    if scope != "discovery" && why_new.chars().count() < 8 { return false; }
    let ak = s(&data["action_kind"]).trim().to_ascii_lowercase();
    if matches!(ak.as_str(), "reminder" | "calendar" | "reply_triage" | "linkedin_triage" | "message" | "message_draft" | "security_hygiene" | "ops_remediation" | "reminder_update_and_application") { return false; }
    let origin = s(&data["_origin"]["source"]).to_ascii_lowercase();
    if ["ambient manager","apple reminders","apple messages","line desktop","gmail","outlook","notification center","safari history","claude desktop","mac finder"].iter().any(|x| origin.contains(x)) { return false; }
    let tl = title.to_ascii_lowercase();
    if ["reply to ","respond to ","follow up with ","pay ","renew ","return ","call ","verify active ","rotate ","export health","export apple health","schedule next haircut","clear urgent ","clear critical ","fix hive ","stop colab","move trash","triage "].iter().any(|p| tl.starts_with(p)) { return false; }
    if ["citation","warrant","auto insurance","credit card","credit union","haircut","out of data","internet gateway","equipment return","locker","password","2fa","final grades","access card","car repair","billing","bank payment","municipal court","utility bill","phone plan","bill due","invoice","errand","chore"].iter().any(|k| tl.contains(k)) { return false; }
    !known_titles.iter().any(|k| k.eq_ignore_ascii_case(&title) || life_os::title_overlap(&title, k) >= 0.65)
}

pub fn save_unknown_opportunity(hive: &Hive, body: &Value) -> Result<Value, String> {
    let title = s(&body["title"]).trim().to_string();
    let mut data = if body["data"].is_object() { body["data"].clone() } else { json!({}) };
    for k in ["why_new", "deadline", "source_url", "contact_or_org", "action_kind", "prep_prompt"] {
        if let Some(v) = body[k].as_str().filter(|x| !x.trim().is_empty()) { data[k] = json!(v.trim()); }
    }
    if let Some(p) = body["priority"].as_i64() { data["priority"] = json!(p.clamp(1, 100)); }
    let scope = { let sc = s(&body["scope"]).trim().to_ascii_lowercase(); if sc.is_empty() { "discovery".into() } else { sc } };
    let cand = json!({"title": short(&title, 140), "scope": scope, "data": data});
    if !is_genuine_unknown_opportunity(&cand, &known_owner_titles(hive)) {
        return Err("Rejected: Unknown Opportunities only accepts genuine net-new external discoveries (grants, uncontacted speakers/engineers/mentors, fellowships, partnerships) with why_new evidence — never chores, bills, citations, inbox replies, or known reminders/tasks.".into());
    }
    let created = ops::put_object(hive, &json!({"kind": "opportunity", "scope": scope, "status": "open", "title": short(&title, 140), "data": data}))?;
    hive.bump();
    Ok(json!({"ok": true, "opportunity": created}))
}

/// Scout genuine UNKNOWN external discoveries (new grants, uncontacted industry speakers/engineers,
/// fellowships/partnerships) with advance prep materials — strictly excluding chores or known tasks.
pub fn scout_unknown_opportunities(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let focus = s(&body["focus"]).trim().to_string();
    let goals = life_os::list_kind(hive, "life_goal", 40);
    let known_opps: Vec<String> = life_os::list_kind(hive, "opportunity", 60).into_iter().map(|o| s(&o["title"])).collect();
    let known_contacts: Vec<String> = hive.db.all("select title, key from memory where tier='contact' and coalesce(archived_at,0)=0 limit 120", &[])
        .into_iter().map(|r| { let t = s(&r["title"]); if t.is_empty() { s(&r["key"]) } else { t } }).filter(|x| !x.is_empty()).collect();
    let known_items = known_owner_titles(hive);
    let goal_lines: Vec<String> = goals.iter().map(|g| format!("- {} ({})", s(&g["title"]), s(&g["scope"]))).collect();
    let prompt = format!(
        "Scout 4-6 GENUINELY UNKNOWN external opportunities the owner does NOT already know exist — new grants/funding their club or projects could apply to, uncontacted industry speakers/engineers/mentors who could help, fellowships, competitions, or partnerships.{} \n\
         STRICT EXCLUSION RULE: NEVER suggest things the owner already knows they have to do, chores, bills, legal/citations/court/insurance/phone errands, inbox/message replies, existing Apple Reminders, open tasks, notes, or contacts they already know.\n\
         Active goals:\n{}\n\
         Already known contacts to EXCLUDE (sample): {}\n\
         Already known reminders/tasks/notes/opportunities to EXCLUDE (sample): {}\n\
         For each verified net-new discovery, save it via `life_coach(action=\"save_opportunity\", title=..., data={{\"why_new\":..., \"deadline\":..., \"source_url\":..., \"contact_or_org\":..., \"action_kind\":\"grant\"|\"outreach\"|\"event\"|\"fellowship\"|\"partnership\", \"priority\":70..95, \"prep_prompt\":\"Concrete prep materials/facts to gather before owner starts\"}})` (or `objects(action=\"put\", kind=\"opportunity\", scope=\"discovery\", ...)` with mandatory `why_new` and verified `source_url`).",
        if focus.is_empty() { String::new() } else { format!("\nRequested focus: {focus}") },
        if goal_lines.is_empty() { "- General personal/club/career growth".into() } else { goal_lines.join("\n") },
        short(&known_contacts.join(", "), 700),
        short(&known_opps.into_iter().chain(known_items).collect::<Vec<_>>().join(", "), 800),
    );
    let started = hive.start_direct_session(&json!({"title": "Discover Unknown Opportunities", "prompt": prompt, "node": "life_os"}))?;
    Ok(json!({"ok": true, "task_id": started["id"], "url": format!("hive://task/{}", started["id"])}))
}

/// Direct owner UI goal creation (Long-Term Goals are strictly human-authored only).
pub fn add_life_goal(hive: &Hive, body: &Value) -> Result<Value, String> {
    let title = s(&body["title"]).trim().to_string();
    if title.is_empty() { return Err("Give the goal a short title.".into()); }
    let area = { let a = s(&body["area"]); if a.trim().is_empty() { "personal".into() } else { a.trim().to_ascii_lowercase() } };
    let target = s(&body["target"]).trim().to_string();
    let created = ops::put_object(hive, &json!({"kind": "life_goal", "scope": area, "status": "open", "title": short(&title, 96), "data": {"area": area, "target": short(&target, 220), "authored_by": "owner", "created_at": now()}}))?;
    hive.bump();
    Ok(json!({"ok": true, "goal": created, "goals_report": goals_mastery_report(hive)}))
}

pub fn update_life_goal(hive: &Hive, body: &Value) -> Result<Value, String> {
    let gid = body["id"].as_i64().or_else(|| body["goal_id"].as_i64()).or_else(|| s(&body["id"]).trim().parse().ok()).unwrap_or(0);
    let row = hive.db.get("select * from objects where id=? and kind='life_goal' and status!='deleted'", args!(gid)).ok_or("No such life goal.")?;
    let title = { let t = s(&body["title"]).trim().to_string(); if t.is_empty() { s(&row["title"]) } else { short(&t, 96) } };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let area_in = { let a = s(&body["area"]); if a.trim().is_empty() { s(&body["scope"]) } else { a } }.trim().to_ascii_lowercase();
    let area = if area_in.is_empty() { s(&row["scope"]) } else { area_in };
    if !area.is_empty() { data["area"] = json!(area); }
    if body.get("target").is_some() { data["target"] = json!(short(s(&body["target"]).trim(), 220)); }
    let updated = ops::update_object(hive, gid, &json!({"title": title, "scope": area, "data": data}))?;
    hive.bump();
    Ok(json!({"ok": true, "goal": updated, "goals_report": goals_mastery_report(hive)}))
}

pub fn delete_life_goal(hive: &Hive, body: &Value) -> Result<Value, String> {
    let gid = body["id"].as_i64().or_else(|| body["goal_id"].as_i64()).or_else(|| s(&body["id"]).trim().parse().ok()).unwrap_or(0);
    if hive.db.get("select id from objects where id=? and kind='life_goal' and status!='deleted'", args!(gid)).is_none() { return Err("No such life goal.".into()); }
    ops::update_object(hive, gid, &json!({"status": "deleted"}))?;
    hive.bump();
    Ok(json!({"ok": true, "id": gid, "deleted": true, "goals_report": goals_mastery_report(hive)}))
}

/// Deterministic long-term goal momentum, weaknesses, and concrete improvement levers across all areas.
pub fn goals_mastery_report(hive: &Hive) -> Value {
    let goals = life_os::list_kind(hive, "life_goal", 60);
    let history = life_os::planner_history(hive);
    let plan = life_os::planner_state(hive)["plan"].clone();
    let plan_items = plan["items"].as_array().cloned().unwrap_or_default();
    let knowledge = life_os::list_kind(hive, "knowledge_node", 120);
    let done_tasks = hive.db.all("select title, updated from tasks where status='done' and updated >= ? order by updated desc limit 80", args!(now() - 30 * 86_400_000));
    let mut rows = Vec::new();
    for g in &goals {
        let gid = g["id"].as_i64().unwrap_or(0);
        let title = s(&g["title"]);
        let area = { let sc = s(&g["scope"]); if sc.is_empty() { s(&g["data"]["area"]) } else { sc } };
        let linked_blocks: Vec<&Value> = plan_items.iter().filter(|it| {
            it["goal_ids"].as_array().is_some_and(|a| a.iter().any(|v| v.as_i64() == Some(gid)))
                || life_os::title_overlap(&s(&it["title"]), &title) >= 0.34
        }).collect();
        let done_blocks = linked_blocks.iter().filter(|it| s(&it["checkin"]) == "done").count()
            + history.iter().filter(|h| s(&h["outcome"]) == "done" && (life_os::title_overlap(&s(&h["title"]), &title) >= 0.34 || (!area.is_empty() && s(&h["pillar"]).eq_ignore_ascii_case(&area)))).count();
        let slipped = history.iter().filter(|h| matches!(s(&h["outcome"]).as_str(), "moved" | "partial") && (life_os::title_overlap(&s(&h["title"]), &title) >= 0.34 || (!area.is_empty() && s(&h["pillar"]).eq_ignore_ascii_case(&area)))).count();
        let open_blocks = linked_blocks.iter().filter(|it| s(&it["kind"]) == "calendar" && s(&it["checkin"]) != "done" && !matches!(s(&it["status"]).as_str(), "dismissed" | "undone")).count();
        let done_t = done_tasks.iter().filter(|t| life_os::title_overlap(&s(&t["title"]), &title) >= 0.34).count();
        let k_nodes: Vec<&Value> = knowledge.iter().filter(|k| {
            life_os::title_overlap(&format!("{} {}", s(&k["title"]), s(&k["scope"])), &format!("{title} {area}")) >= 0.3
        }).collect();
        let mastery_pct = if k_nodes.is_empty() {
            ((done_blocks + done_t).min(10) * 10) as i64
        } else {
            ((k_nodes.iter().map(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0)).sum::<f64>() / k_nodes.len() as f64) * 100.0).round() as i64
        };
        let mut weaknesses: Vec<String> = Vec::new();
        if slipped >= 2 { weaknesses.push(format!("Scheduled blocks slipped {slipped}x recently — move to a higher-energy slot or shrink block size")); }
        for kn in k_nodes.iter().filter(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0) < 0.55).take(2) {
            weaknesses.push(format!("Low mastery ({}%): {}", (kn["data"]["mastery"].as_f64().unwrap_or(0.0) * 100.0).round() as i64, s(&kn["title"])));
        }
        if done_blocks + done_t == 0 && open_blocks == 0 {
            weaknesses.push("No scheduled time blocks or completed reps in the last 30 days".into());
        }
        let improvement = if slipped >= 2 {
            "Try a shorter 30-min block at a fresh time of day".into()
        } else if open_blocks == 0 {
            "Schedule one concrete 45-min practice block this week".into()
        } else {
            format!("{open_blocks} active block{} scheduled — complete the next ready step", if open_blocks == 1 { "" } else { "s" })
        };
        rows.push(json!({
            "id": gid,
            "title": title,
            "area": if area.is_empty() { "personal" } else { area.as_str() },
            "target": s(&g["data"]["target"]),
            "completed_reps": done_blocks + done_t,
            "open_blocks": open_blocks,
            "slipped": slipped,
            "mastery_pct": mastery_pct,
            "weaknesses": weaknesses,
            "improvement": improvement
        }));
    }
    json!({"goals": rows, "slippage_hints": life_os::slippage_hints(&history)})
}

/// Self-editable Life Coach Workspace customization with automatic version history & 1-click rollback.
pub fn coach_workspace_override(hive: &Hive) -> Value {
    let d = life_os::latest_obj(hive, "life_coach_workspace");
    if d.as_object().is_none_or(|m| m.is_empty()) {
        json!({"version": 0, "customized": false, "extra_css": "", "extra_js": "", "custom_widgets_html": "", "custom_html": "", "note": ""})
    } else {
        d
    }
}

/// Look up the persistent Life Coach session task (ignoring one-off lookup/device reports).
pub fn canonical_coach_task_view(hive: &Hive) -> Option<(i64, String)> {
    let r = hive.db.get("select id, coalesce(view_html,'') as view_html from tasks where status != 'dropped' and (title = 'Life Coach' or title = 'Edit Life Coach Workspace') and length(trim(coalesce(view_html,''))) > 0 order by updated desc, id desc limit 1", &[])?;
    let (tid, html) = (r["id"].as_i64().unwrap_or(0), s(&r["view_html"]));
    if tid > 0 && !html.trim().is_empty() { Some((tid, html)) } else { None }
}

pub fn save_coach_workspace(hive: &Hive, body: &Value) -> Result<Value, String> {
    let cur = coach_workspace_override(hive);
    let ver = cur["version"].as_i64().unwrap_or(0) + 1;
    if body["reset"] == true || s(&body["action"]).eq_ignore_ascii_case("reset") {
        let reset = json!({"version": ver, "customized": false, "extra_css": "", "extra_js": "", "custom_widgets_html": "", "custom_html": "", "note": "Reset to default", "updated_at": now()});
        life_os::upsert_singleton(hive, "life_coach_workspace", "workspace", "open", "Life Coach Workspace", &reset)?;
        hive.db.run("update tasks set view_html='', view_rev=coalesce(view_rev,0)+1, updated=? where status != 'dropped' and (title = 'Life Coach' or title = 'Edit Life Coach Workspace') and length(trim(coalesce(view_html,''))) > 0", args!(now()));
        hive.bump();
        return Ok(json!({"ok": true, "reset": true, "version": ver}));
    }
    let mut hist = cur["history"].as_array().cloned().unwrap_or_default();
    if cur["customized"] == true {
        hist.insert(0, json!({"version": cur["version"], "extra_css": cur["extra_css"], "extra_js": cur["extra_js"], "custom_widgets_html": cur["custom_widgets_html"], "custom_html": cur["custom_html"], "note": cur["note"], "at": cur["updated_at"]}));
        hist.truncate(5);
    }
    let pick = |k: &str| if body.get(k).is_some() { s(&body[k]) } else { s(&cur[k]) };
    let (css, js, widgets, html) = (pick("extra_css"), pick("extra_js"), pick("custom_widgets_html"), pick("custom_html"));
    let customized = !css.trim().is_empty() || !js.trim().is_empty() || !widgets.trim().is_empty() || !html.trim().is_empty();
    let next = json!({"version": ver, "customized": customized, "extra_css": short(&css, 24_000), "extra_js": short(&js, 24_000), "custom_widgets_html": short(&widgets, 32_000), "custom_html": short(&html, 120_000), "note": short(&s(&body["note"]), 200), "updated_at": now(), "history": hist});
    life_os::upsert_singleton(hive, "life_coach_workspace", "workspace", "open", "Life Coach Workspace", &next)?;
    hive.bump();
    Ok(json!({"ok": true, "version": ver, "customized": customized}))
}

pub fn apply_workspace_override(base_html: String, ws: &Value) -> String {
    if ws["customized"] != true { return base_html; }
    let custom_html = s(&ws["custom_html"]);
    if !custom_html.trim().is_empty() {
        return format!("{custom_html}\n<button type=\"button\" onclick=\"window.hive&&window.hive.action({{direct:true,kind:'coach_reset_workspace'}})\" style=\"position:fixed;right:10px;bottom:10px;z-index:9999;padding:5px 10px;border-radius:8px;border:1px solid #3f3932;background:#191714;color:#aaa193;font:500 11px/1 system-ui,sans-serif;cursor:pointer\">Reset Life Coach UI</button>");
    }
    let mut out = base_html;
    let css = s(&ws["extra_css"]);
    if !css.trim().is_empty() { out = format!("<style data-coach-custom=\"1\">{}</style>\n{out}", css.replace("</style", "<\\/style")); }
    let widgets = s(&ws["custom_widgets_html"]);
    if !widgets.trim().is_empty() { out = out.replace("<div id=\"lp-custom\"></div>", &format!("<div id=\"lp-custom\" class=\"lp-custom\">{widgets}</div>")); }
    let js = s(&ws["extra_js"]);
    if !js.trim().is_empty() { out.push_str(&format!("\n<script data-coach-custom=\"1\">try{{{}}}catch(e){{console.warn('coach custom js',e);}}</script>", js.replace("</script", "<\\/script"))); }
    out
}

pub fn launch_workspace_self_edit(hive: &Arc<Hive>, instruction: &str) -> Result<Value, String> {
    let req_txt = if instruction.trim().is_empty() { "Customize Life Coach's own Workspace and interactive controls cleanly." } else { instruction.trim() };
    // Match ONLY canonical Life Coach workspace tasks (never one-off Life Coach Lookup reports).
    let existing_tid = hive.db.get("select id from tasks where status != 'dropped' and (title = 'Life Coach' or title = 'Edit Life Coach Workspace') order by updated desc, id desc limit 1", &[]).and_then(|r| r["id"].as_i64()).filter(|&id| id > 0);
    let prompt = format!("Customize Life Coach's live Workspace directly using incremental CSS/widgets/JS via `life_coach(action=\"edit_workspace\", extra_css=..., custom_widgets_html=..., extra_js=..., note=...)` OR full custom HTML via `ui(action=\"task_view\", html=...)` (omitting `state` so live owner edits stay untouched — Life Coach injects `window.__HIVE_LIFE_SNAPSHOT__` and a 1-click Reset button). Keep Apple HIG dark-mode restraint, zero middle-dot separators, and keep the Schedule canvas dominant. Owner request:\n{req_txt}");
    let tid = if let Some(id) = existing_tid {
        let _ = hive.message_task(id, 0, &prompt, "owner");
        id
    } else {
        hive.start_direct_session(&json!({"title": "Life Coach", "prompt": prompt, "node": "life_os"}))?["id"].as_i64().unwrap_or(0)
    };
    Ok(json!({"ok": true, "task_id": tid, "url": format!("hive://task/{tid}")}))
}

pub fn parse_tz_offset_secs(tz_off: &str) -> i64 {
    if tz_off.len() >= 6 && matches!(tz_off.as_bytes()[0], b'+' | b'-') && tz_off.as_bytes()[3] == b':' {
        (if tz_off.starts_with('-') { -1i64 } else { 1 }) * (tz_off[1..3].parse::<i64>().unwrap_or(0) * 3600 + tz_off[4..6].parse::<i64>().unwrap_or(0) * 60)
    } else { 0 }
}

fn parse_base_ms(local_now: &str) -> i64 {
    let p = if local_now.trim().is_empty() { 0 } else { Hive::parse_schedule_ms(&json!(local_now), now()) };
    if p > 1_000_000_000_000 { p } else { now() }
}

pub fn owner_requests_today(steer: &str) -> bool {
    let low = steer.to_ascii_lowercase();
    ["today", "tonight", "this evening", "later today", "right now", "rest of the day"].iter().any(|k| low.contains(k))
}

pub fn week_day_labels(local_now: &str, tz_off: &str, count: usize) -> Vec<String> {
    const WKS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let (base_ms, off) = (parse_base_ms(local_now), parse_tz_offset_secs(tz_off));
    let base_day = (base_ms / 1000 + off).div_euclid(86_400);
    (0..count).map(|i| {
        let wk = WKS[(base_day + i as i64).rem_euclid(7) as usize];
        let iso = life_os::fmt_iso_with_offset(base_ms + (i as i64) * 86_400_000, tz_off);
        let date = iso.get(0..10).unwrap_or("");
        match i { 0 => format!("{wk} {date} (TODAY)"), 1 => format!("{wk} {date} (TOMORROW)"), _ => format!("{wk} {date}") }
    }).collect()
}

/// Circadian active scheduling window in local minutes from midnight (`end_min > 1440` wraps past midnight).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveWindow { pub start_min: i64, pub end_min: i64 }
impl Default for ActiveWindow { fn default() -> Self { Self { start_min: 9 * 60, end_min: 22 * 60 } } }
impl ActiveWindow {
    pub fn normalized(start_min: i64, end_min: i64) -> Self {
        let (s, mut e) = (start_min.clamp(0, 23 * 60 + 45), end_min.clamp(0, 36 * 60));
        if e <= s { e += 24 * 60; }
        Self { start_min: s, end_min: e.clamp(s + 60, s + 20 * 60) }
    }
    pub fn fmt_hm(min: i64) -> String { let m = min.rem_euclid(1440); format!("{:02}:{:02}", m / 60, m % 60) }
    pub fn label(self) -> String { format!("{}–{}", Self::fmt_hm(self.start_min), Self::fmt_hm(self.end_min)) }
}
fn parse_clock_hm(s: &str) -> Option<(i64, i64, usize)> {
    let (b, mut i) = (s.as_bytes(), 0usize);
    while i < b.len() && i < 2 && b[i].is_ascii_digit() { i += 1; }
    if i == 0 || b.get(i) != Some(&b':') || b.len() < i + 3 || !b[i + 1].is_ascii_digit() || !b[i + 2].is_ascii_digit() || b.get(i + 3).is_some_and(u8::is_ascii_digit) { return None; }
    let (h, m): (i64, i64) = (s[..i].parse().ok()?, s[i + 1..i + 3].parse().ok()?);
    if h > 23 || m > 59 { return None; }
    let end = if b.get(i + 3) == Some(&b':') && b.get(i + 4).is_some_and(u8::is_ascii_digit) && b.get(i + 5).is_some_and(u8::is_ascii_digit) { i + 6 } else { i + 3 };
    Some((h, m, end))
}
fn parse_ampm_after(s: &str) -> Option<(bool, usize)> {
    let (mut i, b) = (0usize, s.as_bytes());
    while i < b.len() && matches!(b[i], b' ' | b'\t') { i += 1; }
    if i + 2 > b.len() || !b[i].is_ascii_alphabetic() || !b[i + 1].is_ascii_alphabetic() || b.get(i + 2).is_some_and(u8::is_ascii_alphanumeric) { return None; }
    let is_pm = if s[i..i + 2].eq_ignore_ascii_case("pm") { true } else if s[i..i + 2].eq_ignore_ascii_case("am") { false } else { return None; };
    Some((is_pm, i + 2))
}
fn apply_ampm(h: i64, m: i64, is_pm: bool) -> Option<i64> {
    (1..=12).contains(&h).then(|| match (h, is_pm) { (12, false) => 0, (12, true) => 12, (_, true) => h + 12, (_, false) => h } * 60 + m)
}
fn parse_time_token_at(s: &str) -> Option<(i64, usize)> {
    let (h1, m1, pos) = parse_clock_hm(s)?;
    if let Some((is_pm, adv)) = parse_ampm_after(&s[pos..]) { return Some((apply_ampm(h1, m1, is_pm)?, pos + adv)); }
    if s.as_bytes().get(pos) == Some(&b'/') {
        if let Some((h2, m2, adv2)) = parse_clock_hm(&s[pos + 1..]) {
            let p2 = pos + 1 + adv2;
            if let Some((is_pm, adv_ap)) = parse_ampm_after(&s[p2..]) {
                let (t1, mut t2) = (apply_ampm(h1, m1, is_pm)?, apply_ampm(h2, m2, is_pm)?);
                if t2 < t1 { t2 += 1440; }
                return Some((((t1 + t2) / 2).rem_euclid(1440), p2 + adv_ap));
            }
            return Some((((h1 * 60 + m1) + (h2 * 60 + m2)) / 2, p2));
        }
    }
    Some((h1 * 60 + m1, pos))
}
fn parse_time_range(text: &str) -> Option<(i64, i64)> {
    let (b, mut i) = (text.as_bytes(), 0usize);
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            if let Some((t1, len1)) = parse_time_token_at(&text[i..]) {
                let tr = text[i + len1..].trim_start_matches([' ', '\t']);
                let sep = tr.strip_prefix('–').or_else(|| tr.strip_prefix('—')).or_else(|| tr.strip_prefix('-'))
                    .or_else(|| { let low = tr.to_ascii_lowercase(); (low.starts_with("to ") || low.starts_with("to\t")).then(|| &tr[2..]) });
                if let Some(after) = sep { if let Some((t2, _)) = parse_time_token_at(after.trim_start_matches([' ', '\t'])) { return Some((t1, if t2 <= t1 { t2 + 1440 } else { t2 })); } }
                i += len1; continue;
            }
        }
        i += 1;
    }
    None
}
fn parse_floor_time(text: &str) -> Option<i64> {
    let low = text.to_ascii_lowercase();
    for needle in ["never schedule", "never place", "never before", "not before", "no routine", "before ", ">=", "floor"] {
        let mut from = 0usize;
        while let Some(rel) = low[from..].find(needle) {
            let start = from + rel + needle.len();
            let mut end = text.len().min(start + 72);
            while end > start && !text.is_char_boundary(end) { end -= 1; }
            let win = &text[start..end];
            for (j, ch) in win.as_bytes().iter().enumerate() {
                if ch.is_ascii_digit() && (j == 0 || !win.as_bytes()[j - 1].is_ascii_alphanumeric()) { if let Some((t, _)) = parse_time_token_at(&win[j..]) { return Some(t); } }
            }
            from = start;
        }
    }
    None
}
/// Resolve the owner's circadian active scheduling window from `behavioral_model.circadian` and active constraints.
pub fn resolve_active_window(circadian: &Value, active_constraints: &[Value]) -> ActiveWindow {
    let (mut start, mut end): (Option<i64>, Option<i64>) = (None, None);
    if let Some(obj) = circadian.as_object() {
        start = obj.get("active_start_min").or_else(|| obj.get("start_min")).and_then(Value::as_i64);
        end = obj.get("active_end_min").or_else(|| obj.get("end_min")).and_then(Value::as_i64);
        if start.is_none() || end.is_none() {
            if let Some((s, e)) = obj.iter().filter(|(k, _)| k.to_ascii_lowercase().contains("active")).find_map(|(_, v)| v.as_str().and_then(parse_time_range)) { start = start.or(Some(s)); end = end.or(Some(e)); }
        }
        if start.is_none() { start = obj.iter().filter(|(k, _)| k.to_ascii_lowercase().contains("floor")).find_map(|(_, v)| v.as_str().and_then(parse_floor_time)); }
    }
    for c in active_constraints {
        let blob = format!("{} {}", s(&c["title"]), s(&c["detail"]));
        let low = blob.to_ascii_lowercase();
        if !["circadian", "active window", "active-day", "planning anchor", "scheduling floor", "never before", "never schedule", "overflow block"].iter().any(|k| low.contains(k)) { continue; }
        let (rng, fl) = (parse_time_range(&blob), parse_floor_time(&blob));
        if let Some((cs, ce)) = rng { start = Some(fl.map_or(cs, |f| cs.max(f))); end = Some(ce); break; }
        if let Some(f) = fl { start = Some(start.map_or(f, |cur| cur.max(f))); break; }
    }
    let def = ActiveWindow::default();
    ActiveWindow::normalized(start.unwrap_or(def.start_min), end.unwrap_or(def.end_min))
}
pub fn today_remaining_window(local_now: &str, tz_off: &str, window: ActiveWindow) -> String {
    let (base_ms, off) = (parse_base_ms(local_now), parse_tz_offset_secs(tz_off));
    let loc_sec = base_ms / 1000 + off;
    let (day, min_now) = (loc_sec.div_euclid(86_400), loc_sec.rem_euclid(86_400) / 60);
    let fmt_span = |d: i64, st: i64| { let dz = (d * 86_400 - off) * 1000; format!("{} to {}", life_os::fmt_iso_with_offset(dz + st * 60_000, tz_off), life_os::fmt_iso_with_offset(dz + window.end_min * 60_000, tz_off)) };
    if window.end_min > 1440 && min_now < window.end_min - 1440 {
        let tail_start = (((min_now + 1440 + 14) / 15) * 15 + 15).max(window.start_min);
        return if tail_start + 30 <= window.end_min { fmt_span(day - 1, tail_start) } else { fmt_span(day, window.start_min) };
    }
    let start_min = (((min_now + 14) / 15) * 15 + 15).max(window.start_min);
    if start_min + 30 > window.end_min { String::new() } else { fmt_span(day, start_min) }
}

pub fn unuploaded_local_paths(steer: &str) -> Vec<String> {
    const EXTS: [&str; 6] = [".png", ".jpg", ".jpeg", ".heic", ".webp", ".pdf"];
    let mut out = Vec::new();
    for line in steer.lines().map(str::trim).filter(|t| !t.starts_with("Attachment:")) {
        let low = line.to_ascii_lowercase();
        for prefix in ["/users/", "c:\\"] {
            let mut from = 0usize;
            while let Some(rel) = low[from..].find(prefix) {
                let start = from + rel;
                let best_end = EXTS.iter().filter_map(|e| low[start..].find(e).map(|ei| start + ei + e.len())).min();
                if let Some(end) = best_end {
                    let cand = line[start..end].trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';'));
                    if !std::path::Path::new(cand).is_file() && !out.iter().any(|x| x == cand) { out.push(cand.to_string()); }
                    from = end;
                } else { from = start + prefix.len(); }
            }
        }
    }
    out
}

pub fn persist_extracted_image_tasks(hive: &Hive, tasks: &[Value]) -> Vec<String> {
    let existing = life_os::list_kind(hive, "note", 80);
    let mut out = Vec::new();
    for t in tasks.iter().filter_map(Value::as_str).map(str::trim).filter(|t| t.chars().count() >= 4).take(60) {
        out.push(t.to_lowercase());
        if !existing.iter().any(|n| { let nt = s(&n["data"]["text"]); nt.eq_ignore_ascii_case(t) || life_os::title_overlap(&nt, t) >= 0.85 }) {
            let _ = ops::put_object(hive, &json!({"kind": "note", "scope": "image_task", "status": "open", "title": short(t, 72), "data": {"text": short(t, 500), "_origin": {"source": "Life Coach attached image", "recorded_at": now()}}}));
        }
    }
    out
}

/// Deterministic anti-cramming & circadian-window-respecting safety net (<= 5 blocks & <= 4h per day, 15m gaps).
/// Prioritizes `must_complete` blocks first and never places overflow/rebalanced blocks before `window.start_min`.
pub fn spread_crammed_blocks(items: &mut [Value], existing: &[Value], local_now: &str, tz_off: &str, prefer_today: bool, window: ActiveWindow) {
    const MAX_PER_DAY: usize = 5;
    const MAX_MINS_PER_DAY: i64 = 240;
    const GAP_MS: i64 = 15 * 60_000;
    let (base_ms, off) = (parse_base_ms(local_now), parse_tz_offset_secs(tz_off));
    let loc_now_sec = base_ms / 1000 + off;
    let (today_day, now_min) = (loc_now_sec.div_euclid(86_400), loc_now_sec.rem_euclid(86_400) / 60);
    let day_zero_ms = |d: i64| (d * 86_400 - off) * 1000;
    let active_day_of_ms = |ms: i64| {
        let ls = ms / 1000 + off;
        let (d, m) = (ls.div_euclid(86_400), ls.rem_euclid(86_400) / 60);
        if window.end_min > 1440 && m < window.end_min - 1440 { d - 1 } else { d }
    };
    let in_active_window = |st_ms: i64, en_ms: i64| {
        let ad = active_day_of_ms(st_ms);
        st_ms >= day_zero_ms(ad) + window.start_min * 60_000 && en_ms <= day_zero_ms(ad) + window.end_min * 60_000
    };
    let (effective_today, today_start_min) = if window.end_min > 1440 && now_min < window.end_min - 1440 {
        let tail_start = (((now_min + 1440 + 14) / 15) * 15 + 15).max(window.start_min);
        if tail_start + 30 <= window.end_min { (today_day - 1, tail_start) } else { (today_day, window.start_min) }
    } else {
        (today_day, (((now_min + 14) / 15) * 15 + 15).max(window.start_min))
    };
    let mut busy: Vec<(i64, i64)> = existing.iter().filter(|e| e["all_day"] != true).filter_map(|e| { let (a, b) = (Hive::parse_schedule_ms(&e["start"], 0), Hive::parse_schedule_ms(&e["end"], 0)); (a > 0 && b > a).then_some((a, b)) }).collect();
    for it in items.iter().filter(|it| s(&it["kind"]) == "calendar" && s(&it["status"]) == "applied") {
        let (a, b) = (Hive::parse_schedule_ms(&it["start"], 0), Hive::parse_schedule_ms(&it["end"], 0));
        if a > 0 && b > a { busy.push((a, b)); }
    }
    let find_slot = |day: i64, start_min: i64, end_min: i64, dur_ms: i64, occ: &[(i64, i64)]| -> Option<(i64, i64)> {
        let dz = day_zero_ms(day);
        let floor_ms = dz + start_min.max(window.start_min) * 60_000;
        let limit = dz + end_min * 60_000;
        let mut st = floor_ms;
        while st + dur_ms <= limit {
            let en = st + dur_ms;
            if let Some(&(_, be)) = occ.iter().find(|&&(bs, be)| st < be + GAP_MS && en + GAP_MS > bs) {
                let next = be + GAP_MS; let rem = next.rem_euclid(15 * 60_000);
                let aligned = if rem == 0 { next } else { next + (15 * 60_000 - rem) };
                st = aligned.max(floor_ms);
            } else { return Some((st, en)); }
        }
        None
    };
    let (mut placed, mut day_load): (Vec<usize>, std::collections::BTreeMap<i64, (usize, i64)>) = (Vec::new(), Default::default());
    let mut cal_indices: Vec<usize> = items.iter().enumerate().filter(|(_, it)| s(&it["kind"]) == "calendar" && matches!(s(&it["status"]).as_str(), "pending" | "proposed" | "")).map(|(i, _)| i).collect();
    cal_indices.sort_by_key(|&i| (!is_must_complete(&items[i]), items[i]["priority"].as_i64().unwrap_or(5), Hive::parse_schedule_ms(&items[i]["start"], i64::MAX)));
    // Pass 1: always place `must_complete` blocks first into the earliest open active-window slots starting today.
    for &i in &cal_indices {
        if !is_must_complete(&items[i]) { break; }
        let (st, en) = (Hive::parse_schedule_ms(&items[i]["start"], 0), Hive::parse_schedule_ms(&items[i]["end"], 0));
        if st <= 0 || en <= st { continue; }
        let dur = (en - st).clamp(15 * 60_000, 4 * 3_600_000);
        let (dur_min, raw_day) = (dur / 60_000, active_day_of_ms(st));
        if raw_day == effective_today && st >= base_ms && in_active_window(st, st + dur) && !busy.iter().any(|&(bs, be)| st < be + GAP_MS && (st + dur) + GAP_MS > bs) {
            busy.push((st, st + dur)); let e = day_load.entry(effective_today).or_default(); e.0 += 1; e.1 += dur_min; placed.push(i); continue;
        }
        for d in 0..=14 {
            let cand_day = effective_today + d;
            let (cc, cm) = day_load.get(&cand_day).copied().unwrap_or((0, 0));
            if cc > 0 && (cc >= MAX_PER_DAY || cm + dur_min > MAX_MINS_PER_DAY) { continue; }
            let day_start = if cand_day == effective_today { today_start_min } else { window.start_min };
            if let Some((ns, ne)) = find_slot(cand_day, day_start, window.end_min, dur, &busy) {
                items[i]["start"] = json!(life_os::fmt_iso_with_offset(ns, tz_off)); items[i]["end"] = json!(life_os::fmt_iso_with_offset(ne, tz_off));
                busy.push((ns, ne)); let e = day_load.entry(cand_day).or_default(); e.0 += 1; e.1 += dur_min; placed.push(i); break;
            }
        }
    }
    let has_today = day_load.get(&effective_today).is_some_and(|&(c, _)| c > 0) || cal_indices.iter().any(|&i| {
        if placed.contains(&i) { return false; }
        let (st, en) = (Hive::parse_schedule_ms(&items[i]["start"], 0), Hive::parse_schedule_ms(&items[i]["end"], 0));
        st >= base_ms && en > st && active_day_of_ms(st) == effective_today && in_active_window(st, en)
    });
    if prefer_today && !has_today && today_start_min + 30 <= window.end_min {
        let mut cands: Vec<usize> = cal_indices.iter().copied().filter(|&i| {
            if placed.contains(&i) { return false; }
            let (st, en) = (Hive::parse_schedule_ms(&items[i]["start"], 0), Hive::parse_schedule_ms(&items[i]["end"], 0));
            st > 0 && en > st && active_day_of_ms(st) <= effective_today + 2 && (en - st) <= 60 * 60_000
        }).collect();
        cands.sort_by_key(|&i| (items[i]["priority"].as_i64().unwrap_or(5), Hive::parse_schedule_ms(&items[i]["end"], 0) - Hive::parse_schedule_ms(&items[i]["start"], 0), Hive::parse_schedule_ms(&items[i]["start"], 0)));
        let mut pulled = 0usize;
        for i in cands {
            if pulled >= 2 { break; }
            let dur = (Hive::parse_schedule_ms(&items[i]["end"], 0) - Hive::parse_schedule_ms(&items[i]["start"], 0)).clamp(15 * 60_000, 90 * 60_000);
            if let Some((ns, ne)) = find_slot(effective_today, today_start_min, window.end_min, dur, &busy) {
                items[i]["start"] = json!(life_os::fmt_iso_with_offset(ns, tz_off)); items[i]["end"] = json!(life_os::fmt_iso_with_offset(ne, tz_off));
                busy.push((ns, ne)); let e = day_load.entry(effective_today).or_default(); e.0 += 1; e.1 += dur / 60_000; placed.push(i); pulled += 1;
            }
        }
    }
    for &i in &cal_indices {
        if placed.contains(&i) { continue; }
        let (st, en) = (Hive::parse_schedule_ms(&items[i]["start"], 0), Hive::parse_schedule_ms(&items[i]["end"], 0));
        if st <= 0 || en <= st { continue; }
        let dur = (en - st).clamp(15 * 60_000, 4 * 3_600_000);
        let (dur_min, raw_day) = (dur / 60_000, active_day_of_ms(st));
        let orig_day = raw_day.max(effective_today);
        let (cnt, mins) = day_load.get(&orig_day).copied().unwrap_or((0, 0));
        let valid_existing = raw_day >= effective_today && in_active_window(st, st + dur) && (raw_day > effective_today || st >= base_ms);
        if valid_existing && (cnt == 0 || (cnt < MAX_PER_DAY && mins + dur_min <= MAX_MINS_PER_DAY)) && !busy.iter().any(|&(bs, be)| st < be + GAP_MS && (st + dur) + GAP_MS > bs) {
            busy.push((st, st + dur)); let e = day_load.entry(orig_day).or_default(); e.0 += 1; e.1 += dur_min; continue;
        }
        let mut target_days: Vec<i64> = if cnt == 0 || (cnt < MAX_PER_DAY && mins + dur_min <= MAX_MINS_PER_DAY) { vec![orig_day] } else { Vec::new() };
        target_days.extend((1..=14).map(|d| orig_day + d));
        for cand_day in target_days {
            let (cc, cm) = day_load.get(&cand_day).copied().unwrap_or((0, 0));
            if cand_day != orig_day && cc > 0 && (cc >= MAX_PER_DAY || cm + dur_min > MAX_MINS_PER_DAY) { continue; }
            let day_start = if cand_day == effective_today { today_start_min } else { window.start_min };
            if let Some((ns, ne)) = find_slot(cand_day, day_start, window.end_min, dur, &busy) {
                items[i]["start"] = json!(life_os::fmt_iso_with_offset(ns, tz_off)); items[i]["end"] = json!(life_os::fmt_iso_with_offset(ne, tz_off));
                busy.push((ns, ne)); let e = day_load.entry(cand_day).or_default(); e.0 += 1; e.1 += dur_min; break;
            }
        }
    }
}

fn find_recent_standalone_task(hive: &Hive, title: &str, prompt: &str) -> Option<(i64, String, String)> {
    let (cutoff, tl, pl) = (now() - 60_000, title.trim().to_ascii_lowercase(), prompt.trim().to_ascii_lowercase());
    for r in hive.db.all("select t.id, t.title, t.quote, t.status from tasks t left join requests r on r.id=t.request_id where t.at >= ? and t.status != 'dropped' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=0 order by t.id desc limit 20", args!(cutoff)) {
        if (!tl.is_empty() && s(&r["title"]).trim().eq_ignore_ascii_case(&tl)) || (!pl.is_empty() && s(&r["quote"]).trim().eq_ignore_ascii_case(&pl)) {
            return Some((r["id"].as_i64().unwrap_or(0), s(&r["title"]), s(&r["status"])));
        }
    }
    None
}

fn link_task_to_plan_item(hive: &Hive, item_id: &str, tid: i64) -> bool {
    if item_id.trim().is_empty() || tid <= 0 { return false; }
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let Ok((status, mut data)) = load_active_plan(hive) else { return false; };
    let Some(items) = data["items"].as_array_mut() else { return false; };
    let Some(idx) = find_item_index(items, item_id, "") else { return false; };
    items[idx]["linked_task_id"] = json!(tid); items[idx]["prep_status"] = json!("active");
    life_os::save_plan_object(hive, &status, &data).map(|_| hive.bump()).is_ok()
}

/// Shared standalone top-level Hive agent spawner (`parent_task_id = 0`, visible immediately on Hive Home).
pub fn launch_standalone_agent(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let prompt = { let p = s(&body["prompt"]); if !p.trim().is_empty() { p.trim().to_string() } else { s(&body["request"]).trim().to_string() } };
    let raw_title = s(&body["title"]).trim().to_string();
    let eff = if !prompt.is_empty() { prompt } else { raw_title.clone() };
    if eff.is_empty() { return Err("Give a `prompt` (or `request`) to launch a standalone Hive agent.".into()); }
    let title = if raw_title.is_empty() { hive_protocol::derive_session_title(&eff, &s(&body["project"])) } else { short(&raw_title, 72) };
    let link_id = ["block_id", "reminder_id", "item_id"].iter().map(|k| s(&body[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
    if let Some((eid, et, es)) = find_recent_standalone_task(hive, &title, &eff) {
        let linked = link_task_to_plan_item(hive, &link_id, eid);
        return Ok(json!({"ok": true, "task_id": eid, "parent_task_id": 0, "title": et, "status": es, "deduped": true, "linked_block": linked, "url": format!("hive://task/{eid}")}));
    }
    let node = { let n = s(&body["node"]); if n.trim().is_empty() { "life_os".into() } else { n.trim().to_string() } };
    let mut sreq = json!({"title": title, "prompt": eff, "node": node, "parent_task": 0});
    for k in ["folder", "project", "provider", "model", "effort", "run_at"] { let v = s(&body[k]); if !v.trim().is_empty() { sreq[k] = json!(v.trim()); } }
    for k in ["delay_minutes", "repeat_every_mins"] { if let Some(n) = body[k].as_i64().filter(|&x| x > 0) { sreq[k] = json!(n); } }
    if body["approved_draft"].as_bool() == Some(true) { sreq["approved_draft"] = json!(true); }
    let started = hive.start_direct_session(&sreq)?;
    let tid = started["id"].as_i64().unwrap_or(0);
    let linked = link_task_to_plan_item(hive, &link_id, tid);
    Ok(json!({"ok": true, "task_id": tid, "parent_task_id": 0, "title": started["title"], "status": started["status"], "linked_block": linked, "url": format!("hive://task/{tid}")}))
}

pub fn launch_standalone_agents(hive: &Arc<Hive>, items: &[Value]) -> Result<Value, String> {
    let launched: Vec<Value> = items.iter().take(12).filter_map(|sp| launch_standalone_agent(hive, sp).ok()).collect();
    if launched.is_empty() { return Err("Provide at least one valid agent launch spec.".into()); }
    Ok(json!({"ok": true, "count": launched.len(), "launched": launched}))
}

/// Unified MCP tool handler for Life Coach actions.
pub fn run_life_coach_tool(hive: &Arc<Hive>, a: &Value) -> Result<String, String> {
    let res = match s(&a["action"]).trim() {
        "say" | "message" | "notify" => {
            let msg = { let m = s(&a["message"]); if !m.trim().is_empty() { m } else { s(&a["text"]) } };
            life_os::say_as_coach(hive, &msg, &s(&a["title"]))?
        }
        "complete_block" => complete_block_and_suggest_next(hive, a)?,
        "open_task_session" => open_or_start_task_session(hive, a, false)?,
        "prepare_task" => open_or_start_task_session(hive, a, true)?,
        "launch_agent" => launch_standalone_agent(hive, a)?,
        "launch_agents" => launch_standalone_agents(hive, a["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]))?,
        "delay_block" => shift_block_time(hive, &s(&a["item_id"]), a["minutes"].as_i64().unwrap_or(60), a["days"].as_i64().unwrap_or(0))?,
        "edit_workspace" => save_coach_workspace(hive, a)?,
        "reset_workspace" => save_coach_workspace(hive, &json!({"reset": true}))?,
        "scout_opportunities" => scout_unknown_opportunities(hive, a)?,
        "save_opportunity" => save_unknown_opportunity(hive, a)?,
        "add_goal" | "create_goal" | "update_goal" | "delete_goal" => return Err("Refused: Long-Term Goals (life_goal) are strictly human-authored only; create or edit them directly in the Life Coach Goals UI.".into()),
        "goals_report" => goals_mastery_report(hive),
        other => return Err(format!("Unknown life_coach action '{other}'.")),
    };
    Ok(res.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }

    #[test]
    fn complete_block_snaps_to_now_respects_dependencies_and_emits_floating_prompt() {
        let hive = test_hive();
        let plan = json!({"tz_offset":"-06:00","generated_at":100,"items":[
            {"id":"b1","kind":"calendar","title":"Photo building floor plans","start":"2026-12-21T10:00:00-06:00","end":"2026-12-21T10:45:00-06:00","pillar":"club","status":"proposed","reminder_ids":["r1"]},
            {"id":"r1","kind":"reminder","title":"Upload floor plan photos","block_id":"b1","status":"proposed"},
            {"id":"b2","kind":"calendar","title":"Build interactive room map","start":"2026-12-21T11:00:00-06:00","end":"2026-12-21T12:00:00-06:00","depends_on":["b3"],"pillar":"projects","status":"proposed"},
            {"id":"b3","kind":"calendar","title":"Draft sponsor email","start":"2026-12-21T13:00:00-06:00","end":"2026-12-21T13:30:00-06:00","depends_on":["b1"],"pillar":"club","status":"proposed"}
        ]});
        life_os::save_plan_object(&hive, "proposed", &plan).unwrap();
        let res = complete_block_and_suggest_next(&hive, &json!({"query": "floor plans"})).unwrap();
        assert_eq!((&res["completed"], &res["next_block"]["id"]), (&json!("Photo building floor plans"), &json!("b3")));
        let prompt = active_coach_prompt(&hive);
        assert_eq!((&prompt["completed_id"], &prompt["next_block"]["title"]), (&json!("b1"), &json!("Draft sponsor email")));
        let ws = save_coach_workspace(&hive, &json!({"extra_css": ".lp{--honey:#f5c556}", "custom_widgets_html": "<div>Custom Streak</div>", "note": "Added streak widget"})).unwrap();
        assert_eq!(ws["customized"], true);
        let rendered = apply_workspace_override("<div id=\"lp-custom\"></div>".into(), &coach_workspace_override(&hive));
        assert!(rendered.contains("Custom Streak") && rendered.contains("--honey:#f5c556"));
        assert_eq!(save_coach_workspace(&hive, &json!({"reset": true})).unwrap()["reset"], true);
        assert_eq!(coach_workspace_override(&hive)["customized"], false);
    }

    #[test]
    fn spread_crammed_blocks_schedules_today_and_distributes_across_week() {
        let existing = vec![json!({"title":"[Hive] RSO wellness","start":"2026-12-21T18:00:00-06:00","end":"2026-12-21T18:30:00-06:00","all_day":false})];
        let mut items: Vec<Value> = (0..14).map(|i| { let sm = 13 * 60 + i * 25; json!({"id":format!("cal-{i}"),"kind":"calendar","title":format!("Task {i}"),"start":format!("2026-12-22T{:02}:{:02}:00-06:00", sm / 60, sm % 60),"end":format!("2026-12-22T{:02}:{:02}:00-06:00", (sm + 20) / 60, (sm + 20) % 60),"status":"pending"}) }).collect();
        spread_crammed_blocks(&mut items, &existing, "2026-12-21T18:22:00-06:00", "-06:00", true, ActiveWindow::default());
        let mut by_day: std::collections::BTreeMap<String, usize> = Default::default();
        for it in &items { *by_day.entry(s(&it["start"]).get(0..10).unwrap_or("").to_string()).or_default() += 1; }
        assert!(by_day.get("2026-12-21").copied().unwrap_or(0) >= 1 && by_day.get("2026-12-22").copied().unwrap_or(0) <= 5 && by_day.len() >= 3);
        let ev_end = Hive::parse_schedule_ms(&json!("2026-12-21T18:30:00-06:00"), 0);
        for it in items.iter().filter(|x| s(&x["start"]).starts_with("2026-12-21")) { assert!(Hive::parse_schedule_ms(&it["start"], 0) >= ev_end + 15 * 60_000); }
        assert!(life_os::grounded_provenance_ext(&json!({"source_kind":"attached_image","source_quote":"Build room scanner"}), &[], true).is_some());
        assert!(life_os::grounded_provenance_ext(&json!({"source_kind":"attached_image","source_quote":"Build room scanner"}), &[], false).is_none());
    }

    #[test]
    fn spread_crammed_blocks_respects_circadian_window_and_prioritizes_must_complete() {
        let circ = json!({"active_build_window_cst": "14:00–01:30 CST (core peak 19:00–00:59 CST)"});
        let constraints = vec![json!({"title": "Strict circadian active window (12:40 PM – 1:00/2:00 AM CST; never before 12:40 PM)", "detail": "Owner's circadian active window is 12:40 PM – 1:00/2:00 AM America/Chicago. NEVER schedule routine tasks or overflow blocks before 12:40 PM CST."})];
        let win = resolve_active_window(&circ, &constraints);
        assert_eq!((win, resolve_active_window(&json!({}), &[])), (ActiveWindow { start_min: 12 * 60 + 40, end_min: 25 * 60 + 30 }, ActiveWindow::default()));
        let (morning_rem, dead_night, late_eve) = (today_remaining_window("2026-12-25T10:00:00-06:00", "-06:00", win), today_remaining_window("2026-12-25T02:20:00-06:00", "-06:00", win), today_remaining_window("2026-12-25T23:30:00-06:00", "-06:00", win));
        assert!(morning_rem.starts_with("2026-12-25T12:40:00-06:00") && morning_rem.ends_with("2026-12-26T01:30:00-06:00") && dead_night.starts_with("2026-12-25T12:40:00-06:00") && late_eve.starts_with("2026-12-25T23:45:00-06:00") && late_eve.ends_with("2026-12-26T01:30:00-06:00"));
        let mut items: Vec<Value> = (0..11).map(|i| { let sm = 9 * 60 + i * 35; json!({"id":format!("cal-{i}"),"kind":"calendar","title":format!("Routine {i}"),"start":format!("2026-12-25T{:02}:{:02}:00-06:00", sm / 60, sm % 60),"end":format!("2026-12-25T{:02}:{:02}:00-06:00", (sm + 30) / 60, (sm + 30) % 60),"status":"pending","priority":5,"must_complete":false}) }).collect();
        items.push(json!({"id":"cal-2am","kind":"calendar","title":"Bad 2am slot","start":"2026-12-25T02:20:00-06:00","end":"2026-12-25T02:50:00-06:00","status":"pending","priority":5,"must_complete":false}));
        items.push(json!({"id":"cal-mc","kind":"calendar","title":"Must finish grant","start":"2026-12-28T15:00:00-06:00","end":"2026-12-28T15:45:00-06:00","status":"pending","priority":1,"must_complete":true}));
        spread_crammed_blocks(&mut items, &[], "2026-12-25T10:00:00-06:00", "-06:00", true, win);
        for it in &items {
            let st_str = s(&it["start"]);
            let start_m = st_str[11..13].parse::<i64>().unwrap() * 60 + st_str[14..16].parse::<i64>().unwrap();
            assert!(!(90..12 * 60 + 40).contains(&start_m), "block {} placed before 12:40 PM: {}", s(&it["id"]), st_str);
        }
        assert_eq!(s(&items.iter().find(|x| s(&x["id"]) == "cal-mc").unwrap()["start"]), "2026-12-25T12:40:00-06:00");
        let utc_existing = vec![json!({"title":"Weekly AI Chit Chat","start":"2026-12-27T19:30:00Z","end":"2026-12-27T21:00:00Z","all_day":false}), json!({"title":"Evening Team Call","start":"2026-12-28T01:00:00Z","end":"2026-12-28T02:00:00Z","all_day":false})];
        let mut tz_items = vec![json!({"id":"u1","kind":"calendar","title":"Conflict afternoon","start":"2026-12-27T14:00:00-06:00","end":"2026-12-27T14:45:00-06:00","status":"pending"}), json!({"id":"u2","kind":"calendar","title":"Conflict evening","start":"2026-12-27T19:15:00-06:00","end":"2026-12-27T19:45:00-06:00","status":"pending"})];
        spread_crammed_blocks(&mut tz_items, &utc_existing, "2026-12-27T13:00:00-06:00", "-06:00", false, win);
        let (ev1, ev2) = ((Hive::parse_schedule_ms(&utc_existing[0]["start"], 0), Hive::parse_schedule_ms(&utc_existing[0]["end"], 0)), (Hive::parse_schedule_ms(&utc_existing[1]["start"], 0), Hive::parse_schedule_ms(&utc_existing[1]["end"], 0)));
        for it in &tz_items {
            let (st, en) = (Hive::parse_schedule_ms(&it["start"], 0), Hive::parse_schedule_ms(&it["end"], 0));
            assert!((en + 15 * 60_000 <= ev1.0 || st >= ev1.1 + 15 * 60_000) && (en + 15 * 60_000 <= ev2.0 || st >= ev2.1 + 15 * 60_000), "UTC overlap on {}", s(&it["start"]));
        }
    }

    #[test]
    fn canonical_coach_view_and_workspace_edit_ignore_lookup_reports() {
        let hive = test_hive();
        let ts = now();
        hive.db.run("insert into tasks(id,title,status,view_html,updated) values(1146,'Life Coach Lookup: admin','done','<div>lookup</div>',?)", args!(ts));
        assert!(canonical_coach_task_view(&hive).is_none());
        let ed = launch_workspace_self_edit(&hive, "Add clickable priority toggle on tasks").unwrap();
        assert_ne!(ed["task_id"].as_i64().unwrap(), 1146, "workspace self-edit must not route to Life Coach Lookup report");
        hive.db.run("insert into tasks(id,title,status,view_html,updated) values(2000,'Life Coach','working','<div>custom coach</div>',?)", args!(ts + 1));
        assert_eq!(canonical_coach_task_view(&hive), Some((2000, "<div>custom coach</div>".into())));
    }

    #[test]
    fn goal_crud_and_unknown_opportunity_filtering_enforce_owner_rules() {
        let hive = test_hive();
        let g = add_life_goal(&hive, &json!({"title":"Music Production","area":"hobbies","target":"Finish EP"})).unwrap();
        let gid = g["goal"]["id"].as_i64().unwrap();
        let u = update_life_goal(&hive, &json!({"id":gid,"title":"Electronic Music Production","area":"music","target":"Ship 5 tracks"})).unwrap();
        assert_eq!((&u["goal"]["title"], &u["goal"]["scope"], &u["goal"]["data"]["target"]), (&json!("Electronic Music Production"), &json!("music"), &json!("Ship 5 tracks")));
        assert!(u["goals_report"]["goals"].as_array().unwrap().iter().any(|x| x["id"] == gid && x["title"] == "Electronic Music Production"));
        let d = delete_life_goal(&hive, &json!({"id":gid})).unwrap();
        assert_eq!(d["deleted"], true);
        assert!(d["goals_report"]["goals"].as_array().unwrap().is_empty());
        // Chores, bills, citations, inbox replies, and known reminders are rejected; net-new external discoveries pass.
        let known = vec!["Respond to Eric Wait".into(), "Apply for RSO wellness grant".into()];
        assert!(!is_genuine_unknown_opportunity(&json!({"title":"CRITICAL: Resolve Municipal Traffic Citation","scope":"housing_errands","data":{"action_kind":"reminder"}}), &known));
        assert!(!is_genuine_unknown_opportunity(&json!({"title":"Pay credit card bill","scope":"discovery","data":{"why_new":"Due Monday","action_kind":"grant"}}), &known));
        assert!(!is_genuine_unknown_opportunity(&json!({"title":"Apply for RSO wellness grant","scope":"discovery","data":{"why_new":"Open grant for student orgs","action_kind":"grant"}}), &known));
        assert!(is_genuine_unknown_opportunity(&json!({"title":"NSF Student Innovation Micro-Grant ($5k)","scope":"discovery","data":{"why_new":"Net-new spring funding pool not in owner notes or reminders","source_url":"https://nsf.gov/example","action_kind":"grant"}}), &known));
        assert!(save_unknown_opportunity(&hive, &json!({"title":"Schedule Next Haircut","why_new":"Overdue haircut errand"})).is_err());
        assert!(save_unknown_opportunity(&hive, &json!({"title":"ACM Student Research Competition Grant","why_new":"New student grant with Feb deadline not previously tracked","source_url":"https://src.acm.org","action_kind":"grant"})).is_ok());
        for bad_act in ["add_goal", "create_goal", "update_goal", "delete_goal"] {
            assert!(run_life_coach_tool(&hive, &json!({"action": bad_act, "id": gid, "title": "Auto-generated goal"})).unwrap_err().contains("human-authored only"));
        }
        life_os::save_plan_object(&hive, "proposed", &json!({"generated_at": 200, "items": [{"id": "blk-1", "kind": "calendar", "title": "Research news", "status": "proposed"}]})).unwrap();
        let launched = launch_standalone_agent(&hive, &json!({"title": "Scout community updates", "prompt": "Check project community channels and summarize top highlights.", "block_id": "blk-1"})).unwrap();
        let ltid = launched["task_id"].as_i64().unwrap();
        assert!(ltid > 0 && launched["parent_task_id"] == 0 && launched["linked_block"] == true);
        let row = hive.db.get("select t.title, t.quote, cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as parent_task_id from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(ltid)).unwrap();
        assert_eq!((s(&row["title"]), row["parent_task_id"].as_i64()), ("Scout community updates".into(), Some(0)));
        assert!(s(&row["quote"]).contains("Check project community channels"));
        let dup = launch_standalone_agent(&hive, &json!({"title": "Scout community updates", "prompt": "Check project community channels and summarize top highlights."})).unwrap();
        assert_eq!((dup["task_id"].as_i64(), dup["deduped"].as_bool()), (Some(ltid), Some(true)));
        let batch = launch_standalone_agents(&hive, &[json!({"title": "Audit release notes", "prompt": "Summarize recent release notes."}), json!({"title": "Draft weekly digest", "prompt": "Prepare a concise weekly digest."})]).unwrap();
        assert_eq!(batch["count"], 2);
        let say_v: Value = serde_json::from_str(&run_life_coach_tool(&hive, &json!({"action":"say","title":"Coach Note","message":format!("{}\nTAIL_OK", "Proactive coaching guidance. ".repeat(65))})).unwrap()).unwrap();
        assert!(say_v["ok"] == true && s(&say_v["message"]).contains("**Coach Note**") && s(&say_v["message"]).ends_with("TAIL_OK"));
    }
}
