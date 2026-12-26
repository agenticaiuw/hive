//! Life Coach Apple Calendar/Reminders sync, timezone/overlap resolution, check-ins,
//! `must_complete` propagation, applied-item edit/deletion persistence, and deduplication.
use crate::{db::{life_coach_ext::ActiveWindow, life_os, now}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn apple_overlay(hive: &Hive) -> (Vec<Value>, Vec<Value>) {
    let cs = life_os::latest_obj(hive, "calendar_sync");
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

pub(crate) fn save_plan_object(hive: &Hive, status: &str, data: &Value) -> Result<i64, String> {
    life_os::upsert_singleton(hive, "life_plan", "apple", status, "Life Plan", data)
}

pub(crate) fn fetch_mac_reminders(hive: &Hive, mac: &Value) -> (Option<Vec<Value>>, Vec<Value>) {
    let call = |inc: bool, lim: i64| hive.call_node(mac, "mac_apple", &json!({"action":"list_reminders","include_completed":inc,"limit":lim}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())).ok().and_then(|p| p["reminders"].as_array().cloned());
    let open = call(false, 100).map(|a| a.into_iter().filter(|r| r["completed"] != true).collect());
    let done = call(true, 100).map(|a| a.into_iter().filter(|r| r["completed"] == true).take(60).collect()).unwrap_or_default();
    (open, done)
}

pub(crate) fn fmt_iso_with_offset(epoch_ms: i64, tz_off: &str) -> String {
    let off_secs = if tz_off.len() >= 6 && matches!(tz_off.as_bytes()[0], b'+' | b'-') && tz_off.as_bytes()[3] == b':' {
        (if tz_off.starts_with('-') { -1i64 } else { 1 }) * (tz_off[1..3].parse::<i64>().unwrap_or(0) * 3600 + tz_off[4..6].parse::<i64>().unwrap_or(0) * 60)
    } else { 0 };
    let loc = epoch_ms / 1000 + off_secs;
    let (days, sod) = (loc.div_euclid(86_400), loc.rem_euclid(86_400));
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:00{}", sod / 3600, (sod % 3600) / 60, if tz_off.is_empty() { "Z" } else { tz_off })
}

pub fn resolve_overlaps(items: &mut [Value], existing: &[Value], tz_off: &str) {
    let mut busy: Vec<(i64, i64)> = existing.iter().filter(|e| e["all_day"] != true).filter_map(|e| { let (a, b) = (Hive::parse_schedule_ms(&e["start"], 0), Hive::parse_schedule_ms(&e["end"], 0)); (a > 0 && b > a).then_some((a, b)) }).collect();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (mut st, mut en) = (Hive::parse_schedule_ms(&it["start"], 0), Hive::parse_schedule_ms(&it["end"], 0));
        if st <= 0 || en <= st { continue; }
        let dur = (en - st).clamp(15 * 60_000, 6 * 3_600_000);
        en = st + dur;
        for _ in 0..24 {
            if let Some(&(_, bend)) = busy.iter().find(|&&(bs, be)| st < be && en > bs) { st = ((bend + 14 * 60_000) / (15 * 60_000)) * (15 * 60_000); en = st + dur; } else { break; }
        }
        it["start"] = json!(fmt_iso_with_offset(st, tz_off)); it["end"] = json!(fmt_iso_with_offset(en, tz_off));
        busy.push((st, en));
    }
}

pub fn planner_history(hive: &Hive) -> Vec<Value> { life_os::latest_obj(hive, "life_planner_history")["entries"].as_array().cloned().unwrap_or_default() }

pub fn record_checkin_history(hive: &Hive, item: &Value, outcome: &str, proof: &str) {
    let (mut list, id) = (planner_history(hive), s(&item["id"]));
    let start_hr = s(&item["start"]).get(11..13).and_then(|h| h.parse::<i64>().ok()).unwrap_or(-1);
    list.retain(|e| !(s(&e["id"]) == id && now().saturating_sub(e["at"].as_i64().unwrap_or(0)) < 24 * 3_600_000));
    list.insert(0, json!({"id": id, "title": short(&s(&item["title"]), 80), "pillar": s(&item["pillar"]), "start_hour": start_hr, "outcome": outcome, "proof": proof, "at": now()}));
    list.truncate(40);
    let _ = life_os::upsert_singleton(hive, "life_planner_history", "", "open", "Life Planner Check-In History", &json!({"entries": list}));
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

pub(crate) fn next_local_day(local_now: &str, tz_off: &str, add_days: i64) -> String {
    let parsed = if local_now.trim().is_empty() { 0 } else { Hive::parse_schedule_ms(&json!(local_now), now()) };
    let base_ms = if parsed > 1_000_000_000_000 { parsed } else { now() };
    fmt_iso_with_offset(base_ms + add_days * 86_400_000, tz_off).get(0..10).unwrap_or("").to_string()
}

pub fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> { hive_protocol::strip_hive_apple_prefix(t).split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(|w| w.to_ascii_lowercase()).collect() };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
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
        if let Some(arr) = cs["reminders"].as_array_mut() { let n = arr.len(); arr.retain(|r| !matches_rem(r)); if arr.len() != n { let _ = ops::update_object(hive, row["id"].as_i64().unwrap_or(0), &json!({"data": cs})); } }
    }
    hive.bump(); Ok(json!({"ok": true, "synced_apple": synced_apple}))
}

pub fn checkin_plan_item(hive: &Hive, item_id: &str, outcome: &str, obstacle: &str) -> Result<Value, String> {
    let oc = match outcome.trim() { "done" | "partial" | "moved" => outcome.trim(), _ => return Err("Use done, partial, or moved.".into()) };
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (mut matched, obs) = (None, obstacle.trim());
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["id"]) == item_id.trim() { it["checkin"] = json!(oc); it["checkin_at"] = json!(now()); if !obs.is_empty() { it["obstacle"] = json!(short(obs, 60)); } matched = Some(it.clone()); }
    }
    if let Some(it) = matched { record_checkin_history(hive, &it, oc, if obs.is_empty() { "manual" } else { obs }); }
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?; hive.bump();
    Ok(json!({"ok": true, "outcome": oc}))
}

pub fn reconcile_completed_reminders(hive: &Hive, data: &mut Value, completed: &[Value]) -> usize {
    let (completed_work, mut auto_done) = (life_os::completed_work_evidence(hive), 0usize);
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if !s(&it["checkin"]).is_empty() { continue; }
        let (ext, title) = (s(&it["external_id"]), s(&it["title"]));
        let hit_apple = completed.iter().any(|r| (!ext.is_empty() && s(&r["external_id"]) == ext) || title_overlap(&s(&r["title"]), &title) >= 0.75);
        let hit_hive = !hit_apple && life_os::matches_completed_evidence(&title, &[], &completed_work);
        if hit_apple || hit_hive {
            let proof = if hit_apple { "apple_reminders" } else { "hive_task" };
            it["checkin"] = json!("done"); it["checkin_at"] = json!(now()); it["proof"] = json!(proof);
            record_checkin_history(hive, it, "done", proof); auto_done += 1;
        }
    }
    auto_done
}

pub fn sync_planner_proofs(hive: &Arc<Hive>) -> Result<Value, String> {
    let Some(row) = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(json!({"ok": true, "auto_done": 0})); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut completed = Vec::new();
    if let Some(mac) = online_mac_node(hive) {
        let mc_keys = collect_must_complete_keys(&data);
        let (open_r, done_r) = fetch_mac_reminders(hive, &mac);
        if let Some(mut arr) = open_r { apply_must_complete_to_reminders(&mut arr, &mc_keys); data["existing_reminders"] = Value::Array(arr); }
        if !done_r.is_empty() { completed = done_r; data["completed_reminders"] = Value::Array(completed.clone()); }
    }
    let auto_done = reconcile_completed_reminders(hive, &mut data, &completed);
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?; hive.bump();
    Ok(json!({"ok": true, "auto_done": auto_done, "proofs": passive_proofs(hive)}))
}

pub fn passive_proofs(hive: &Hive) -> Value {
    let recent_pulse: Vec<Value> = life_os::latest_obj(hive, "life_pulse")["events"].as_array().cloned().unwrap_or_default().into_iter().rev().take(6).collect();
    let done_tasks = hive.db.all("select title, updated from tasks where status='done' and updated>=? and lower(title) not like 'index my life%' order by updated desc limit 8", args!(now() - 2 * 86_400_000));
    let done_rems = life_os::latest_obj(hive, "life_plan")["completed_reminders"].as_array().cloned().unwrap_or_default();
    let health_focus = hive.db.all("select title, scope, substr(data_json,1,180) as detail, updated from objects where kind='life_signal' and status not in ('deleted','archived') order by updated desc limit 4", &[]);
    let history = planner_history(hive);
    let (mut d, mut p, mut m) = (0usize, 0usize, 0usize);
    for e in &history { match s(&e["outcome"]).as_str() { "done" => d += 1, "partial" => p += 1, "moved" => m += 1, _ => {} } }
    json!({"sleep_wake": recent_pulse, "completed_work": done_tasks, "completed_reminders": done_rems, "health_focus": health_focus, "history_stats": {"done": d, "partial": p, "moved": m}, "slippage_hints": slippage_hints(&history)})
}

fn norm_mc_key(raw: &str) -> String {
    hive_protocol::strip_hive_apple_prefix(raw).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

pub(crate) fn collect_must_complete_keys(plan: &Value) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push = |k: String| { if !k.is_empty() && !keys.iter().any(|x: &String| x == &k) { keys.push(k); } };
    for k in plan["must_complete_keys"].as_array().into_iter().flatten().filter_map(Value::as_str) { push(norm_mc_key(k)); }
    for it in plan["items"].as_array().into_iter().flatten() {
        if it["must_complete"].as_bool() == Some(true) && !matches!(s(&it["status"]).as_str(), "dismissed" | "undone" | "skipped") && s(&it["checkin"]) != "done" {
            let ext = s(&it["external_id"]).trim().to_ascii_lowercase();
            if !ext.is_empty() { push(ext); }
            push(norm_mc_key(&s(&it["title"])));
        }
    }
    for r in plan["existing_reminders"].as_array().into_iter().flatten() {
        if r["must_complete"].as_bool() == Some(true) && r["completed"] != true {
            let ext = s(&r["external_id"]).trim().to_ascii_lowercase();
            if !ext.is_empty() { push(ext); }
            push(norm_mc_key(&s(&r["title"])));
        }
    }
    keys
}

pub(crate) fn matches_must_complete(item: &Value, keys: &[String]) -> bool {
    if keys.is_empty() { return false; }
    let ext = s(&item["external_id"]).trim().to_ascii_lowercase();
    if !ext.is_empty() && keys.iter().any(|k| k == &ext) { return true; }
    let (ttl, q) = (norm_mc_key(&s(&item["title"])), norm_mc_key(&s(&item["source_quote"])));
    keys.iter().any(|k| (!ttl.is_empty() && (ttl == *k || title_overlap(&ttl, k) >= 0.72)) || (!q.is_empty() && (q == *k || title_overlap(&q, k) >= 0.72)))
}

const MAX_DISMISSED_TITLES: usize = 200;

pub(crate) fn collect_dismissed_titles(plan: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let t = hive_protocol::strip_hive_apple_prefix(raw).trim();
        if !t.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(t)) { out.push(t.to_string()); }
    };
    for v in plan["dismissed_titles"].as_array().into_iter().flatten() { if let Some(t) = v.as_str() { push(t); } }
    for it in plan["items"].as_array().into_iter().flatten() {
        if s(&it["status"]) == "dismissed" { push(&s(&it["title"])); }
    }
    if out.len() > MAX_DISMISSED_TITLES { out.drain(0..out.len() - MAX_DISMISSED_TITLES); }
    out
}

fn steer_mentions_title(steer: &str, title: &str) -> bool {
    let (st, tt) = (steer.trim(), hive_protocol::strip_hive_apple_prefix(title).trim());
    if st.is_empty() || tt.is_empty() { return false; }
    let (st_low, tt_low) = (st.to_ascii_lowercase(), tt.to_ascii_lowercase());
    if tt_low.chars().count() >= 3 && st_low.contains(&tt_low) { return true; }
    let words = |raw: &str| -> std::collections::HashSet<String> {
        raw.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(|w| w.to_ascii_lowercase()).collect()
    };
    let (ws, wt) = (words(&st_low), words(&tt_low));
    !wt.is_empty() && (ws.intersection(&wt).count() as f64 / wt.len() as f64) >= 0.72
}

pub(crate) fn is_dismissed_title(title: &str, dismissed: &[String], steer_instruction: &str) -> bool {
    let clean = hive_protocol::strip_hive_apple_prefix(title).trim();
    if clean.is_empty() || dismissed.is_empty() { return false; }
    let hit = dismissed.iter().find(|d| {
        let cd = hive_protocol::strip_hive_apple_prefix(d).trim();
        !cd.is_empty() && (clean.eq_ignore_ascii_case(cd) || title_overlap(clean, cd) >= 0.72)
    });
    match hit {
        None => false,
        Some(d) => !steer_mentions_title(steer_instruction, clean) && !steer_mentions_title(steer_instruction, d),
    }
}

pub(crate) fn apply_must_complete_to_reminders(rems: &mut [Value], keys: &[String]) {
    if keys.is_empty() { return; }
    for r in rems.iter_mut() { if matches_must_complete(r, keys) { r["must_complete"] = json!(true); } }
}

pub(crate) fn collect_must_complete_tasks(prev: &Value, reminders_v: &Value) -> Vec<Value> {
    let (mut out, mut seen): (Vec<Value>, std::collections::HashSet<String>) = (Vec::new(), Default::default());
    for it in prev["items"].as_array().into_iter().flatten() {
        if it["must_complete"].as_bool() == Some(true) && !matches!(s(&it["status"]).as_str(), "dismissed" | "undone" | "skipped") && s(&it["checkin"]) != "done" {
            let nk = norm_mc_key(&s(&it["title"]));
            if !nk.is_empty() && seen.insert(nk) { out.push(json!({"id": s(&it["id"]), "kind": s(&it["kind"]), "title": s(&it["title"]), "start": s(&it["start"]), "due": s(&it["due"]), "must_complete": true})); }
        }
    }
    for r in reminders_v.as_array().into_iter().flatten() {
        if r["must_complete"].as_bool() == Some(true) && r["completed"] != true {
            let nk = norm_mc_key(&s(&r["title"]));
            if !nk.is_empty() && seen.insert(nk) { out.push(json!({"external_id": s(&r["external_id"]), "kind": "existing_reminder", "title": s(&r["title"]), "due": s(&r["due"]), "must_complete": true})); }
        }
    }
    out
}

pub(crate) fn filter_due_soon_reminders(reminders_v: &Value, tomorrow_day: &str, tz_off: &str) -> Vec<Value> {
    reminders_v.as_array().into_iter().flatten().filter(|r| {
        let d = s(&r["due"]);
        if d.is_empty() { return false; }
        let local_d = if d.len() == 10 { d } else {
            let ms = Hive::parse_schedule_ms(&json!(d), 0);
            if ms > 0 { fmt_iso_with_offset(ms, tz_off).get(0..10).unwrap_or("").to_string() } else { d.get(0..10).unwrap_or("").to_string() }
        };
        !local_d.is_empty() && local_d.as_str() <= tomorrow_day
    }).cloned().collect()
}

pub fn active_window_for(hive: &Hive) -> ActiveWindow {
    let (timing, cmodel, today) = (life_os::timing_constraints_digest(hive), life_os::coach_model(hive), next_local_day("", "-06:00", 0));
    let active_constraints: Vec<Value> = cmodel["items"].as_array().into_iter().flatten().filter(|m| { let vu = s(&m["valid_until"]); vu.is_empty() || vu >= today }).cloned().collect();
    crate::db::life_coach_ext::resolve_active_window(&timing["circadian"], &active_constraints)
}

fn verify_plan(data: &Value, generation: &Value) -> Result<(), String> {
    if !generation.is_null() && data["generated_at"] != *generation { return Err("Plan changed. Review the latest schedule.".into()); }
    Ok(())
}

fn item_editable_fields_equal(a: &Value, b: &Value) -> bool {
    const FIELDS: &[&str] = &["title", "start", "end", "due", "notes", "user_note", "calendar", "list", "pillar", "category", "priority", "must_complete", "checklist", "documents", "checkin", "obstacle"];
    FIELDS.iter().all(|k| a.get(*k).filter(|v| !v.is_null() && *v != "") == b.get(*k).filter(|v| !v.is_null() && *v != ""))
}

pub fn update_plan_items(hive: &Hive, body: &Value) -> Result<Value, String> {
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    verify_plan(&data, &body["generated_at"])?;
    let prev_items: Vec<Value> = data["items"].as_array().cloned().unwrap_or_default();
    let prev_synced: Vec<Value> = prev_items.iter().filter(|i| i["status"] == "applied" || !s(&i["external_id"]).is_empty() || !s(&i["apple_id"]).is_empty()).cloned().collect();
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
        for prev in &prev_synced {
            if let Some(cur) = items.iter_mut().find(|i| i["id"] == prev["id"]) {
                let (prev_ext, prev_apple) = (s(&prev["external_id"]), s(&prev["apple_id"]));
                let cur_missing_ids = s(&cur["external_id"]).is_empty() && s(&cur["apple_id"]).is_empty();
                let stale_presync = prev["status"] == "applied" && (!prev_ext.is_empty() || !prev_apple.is_empty()) && cur_missing_ids && s(&cur["status"]) == "pending" && item_editable_fields_equal(cur, prev);
                if stale_presync { cur["status"] = json!("applied"); }
                if s(&cur["external_id"]).is_empty() && !prev_ext.is_empty() { cur["external_id"] = json!(prev_ext); }
                if s(&cur["apple_id"]).is_empty() && !prev_apple.is_empty() { cur["apple_id"] = json!(prev_apple); }
            }
        }
        if items.iter().enumerate().any(|(n, it)| items[..n].iter().any(|other| other["id"] == it["id"])) { return Err("Duplicate plan item.".into()); }
    }
    let cur_items = data["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut dis = collect_dismissed_titles(&data);
    for prev in &prev_items {
        let pid = s(&prev["id"]);
        if !pid.is_empty() && !cur_items.iter().any(|c| s(&c["id"]) == pid) {
            let t = hive_protocol::strip_hive_apple_prefix(s(&prev["title"]).trim()).trim().to_string();
            if !t.is_empty() && !dis.iter().any(|x| x.eq_ignore_ascii_case(&t)) { dis.push(t); }
        }
    }
    for cur in cur_items {
        if matches!(s(&cur["status"]).as_str(), "dismissed" | "undone" | "skipped") { continue; }
        let raw = s(&cur["title"]);
        let t = hive_protocol::strip_hive_apple_prefix(raw.trim()).trim();
        if !t.is_empty() { dis.retain(|d| !d.eq_ignore_ascii_case(t)); }
    }
    if dis.len() > MAX_DISMISSED_TITLES { dis.drain(0..dis.len() - MAX_DISMISSED_TITLES); }
    data["dismissed_titles"] = json!(dis);
    if let Some(in_rems) = body["existing_reminders"].as_array() {
        if let Some(ex_rems) = data["existing_reminders"].as_array_mut() {
            for r in ex_rems.iter_mut() {
                let (rext, rttl) = (s(&r["external_id"]), norm_mc_key(&s(&r["title"])));
                if let Some(m) = in_rems.iter().find(|x| (!rext.is_empty() && s(&x["external_id"]) == rext) || (!rttl.is_empty() && norm_mc_key(&s(&x["title"])) == rttl)) { r["must_complete"] = json!(m["must_complete"].as_bool().unwrap_or(false)); }
            }
        }
    }
    data["must_complete_keys"] = json!([]);
    let fresh_mc = collect_must_complete_keys(&data);
    data["must_complete_keys"] = json!(fresh_mc);
    data["steered_at"] = json!(now());
    let prev_st = s(&row["status"]);
    let st = if data["items"].as_array().is_some_and(|a| a.iter().any(|x| matches!(s(&x["status"]).as_str(), "pending" | "proposed"))) { "proposed" } else { prev_st.as_str() };
    let _ = save_plan_object(hive, st, &data)?; hive.bump();
    Ok(json!({"ok": true}))
}

pub(crate) fn apply_life_plan(hive: &Arc<Hive>, selected_ids: Option<&[String]>, generation: &Value) -> Result<Value, String> {
    let _write = life_os::PLAN_WRITE.lock().unwrap();
    let mac = online_mac_node(hive).ok_or("Connect your Mac so Hive can write to Apple Calendar & Reminders.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan to apply.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    verify_plan(&data, generation)?;
    sync_selection(hive, &mut data, selected_ids, |req| hive.call_node(&mac, "mac_apple", req, 0, 25))
}

fn is_apple_not_found(err: &str) -> bool { err.to_ascii_lowercase().contains("not found") }

pub(crate) fn sync_selection(hive: &Hive, data: &mut Value, selected_ids: Option<&[String]>, mut send: impl FnMut(&Value) -> Result<Value, String>) -> Result<Value, String> {
    let (mut applied_cal, mut applied_rem, mut failed) = (0usize, 0usize, 0usize);
    let (mut replaced_cal_ids, mut replaced_rem_ids): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if !matches!(s(&it["status"]).as_str(), "pending" | "proposed") { continue; }
        if !selected_ids.map_or(it["included"] != false, |ids| ids.iter().any(|id| it["id"] == *id)) { continue; }
        let is_cal = s(&it["kind"]) == "calendar";
        let prev_ext = { let a = s(&it["external_id"]); if a.is_empty() { s(&it["apple_id"]) } else { a } };
        if !prev_ext.is_empty() {
            let del_act = if is_cal { "delete_event" } else { "delete_reminder" };
            let del_err = match send(&json!({"action": del_act, "external_id": prev_ext})) {
                Ok(r) if r["error"].is_null() && r["ok"] != false => None,
                Ok(r) => { let msg = s(&r["error"]); if is_apple_not_found(&msg) { None } else { Some(if msg.is_empty() { format!("Failed to replace previous {del_act}.") } else { msg }) } }
                Err(e) => if is_apple_not_found(&e) { None } else { Some(e) },
            };
            if let Some(err) = del_err { it["error"] = json!(short(&err, 160)); failed += 1; continue; }
            it["external_id"] = json!("");
            if it.get("apple_id").is_some() { it["apple_id"] = json!(""); }
            if is_cal { replaced_cal_ids.push(prev_ext); } else { replaced_rem_ids.push(prev_ext); }
        }
        let req = if is_cal {
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&it["title"]), &s(&it["user_note"]), &s(&it["source_quote"]));
            json!({"action":"create_event","title":tagged_title,"calendar":if s(&it["calendar"]).is_empty() { "Hive".into() } else { s(&it["calendar"]) },"start":s(&it["start"]),"end":s(&it["end"]),"notes":tagged_notes})
        } else {
            let (tagged_title, tagged_notes) = hive_protocol::tag_hive_apple_item(&s(&it["title"]), &s(&it["notes"]), &s(&it["source_quote"]));
            let list = { let l = s(&it["list"]); if l.trim().is_empty() { "Hive".into() } else { l } };
            json!({"action":"create_reminder","title":tagged_title,"list":list,"due":s(&it["due"]),"priority":it["priority"].as_i64().unwrap_or(5),"notes":tagged_notes})
        };
        match send(&req) {
            Ok(r) if r["error"].is_null() && r["ok"] != false => {
                let new_ext = s(&r["external_id"]);
                it["error"] = Value::Null; it["status"] = json!("applied"); it["external_id"] = json!(new_ext);
                if it.get("apple_id").is_some() { it["apple_id"] = json!(new_ext); }
                if is_cal { applied_cal += 1; } else { applied_rem += 1; }
            }
            Ok(r) => { it["error"] = json!(short(&s(&r["error"]), 160)); failed += 1; }
            Err(e) => { it["error"] = json!(short(&e, 160)); failed += 1; }
        }
    }
    if !replaced_cal_ids.is_empty() { if let Some(evs) = data["existing_events"].as_array_mut() { evs.retain(|e| !replaced_cal_ids.iter().any(|id| s(&e["external_id"]) == *id)); } }
    if !replaced_rem_ids.is_empty() { if let Some(rems) = data["existing_reminders"].as_array_mut() { rems.retain(|r| !replaced_rem_ids.iter().any(|id| s(&r["external_id"]) == *id)); } }
    if applied_cal + applied_rem + failed == 0 { return Err("No matching pending items.".into()); }
    if applied_cal + applied_rem > 0 { data["applied_at"] = json!(now()); }
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|i| matches!(i["status"].as_str(), Some("pending" | "proposed"))));
    save_plan_object(hive, if pending { "proposed" } else { "applied" }, data)?; hive.bump();
    Ok(json!({"ok": failed == 0, "applied_calendar": applied_cal, "applied_reminders": applied_rem, "failed": failed}))
}

pub fn revert_applied_item(it: &mut Value) { it["status"] = json!("proposed"); it["external_id"] = json!(""); if it.get("apple_id").is_some() { it["apple_id"] = json!(""); } }

pub fn undo_life_plan(hive: &Arc<Hive>, item_ids: Option<&[String]>) -> Result<Value, String> {
    let _write = life_os::PLAN_WRITE.lock().unwrap();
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
    let mut dis = collect_dismissed_titles(&data);
    let w = item_id.trim();
    for it in data["items"].as_array_mut().into_iter().flatten() { if matches!(s(&it["status"]).as_str(), "pending" | "proposed") && (w.is_empty() || s(&it["id"]) == w) { it["status"] = json!("dismissed"); let t = hive_protocol::strip_hive_apple_prefix(s(&it["title"]).trim()).trim().to_string(); if !t.is_empty() && !dis.iter().any(|x| x.eq_ignore_ascii_case(&t)) { dis.push(t); } } }
    if dis.len() > MAX_DISMISSED_TITLES { dis.drain(0..dis.len() - MAX_DISMISSED_TITLES); }
    data["dismissed_titles"] = json!(dis);
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|x| matches!(s(&x["status"]).as_str(), "pending" | "proposed")));
    let _ = save_plan_object(hive, if pending { "proposed" } else { "dismissed" }, &data)?; hive.bump(); Ok(())
}

pub fn link_blocks_and_reminders(items: &mut [Value]) {
    let rems: Vec<(String, String, String, bool)> = items.iter().filter(|i| s(&i["kind"]) == "reminder").map(|r| (s(&r["id"]), s(&r["title"]), s(&r["pillar"]), r["must_complete"].as_bool().unwrap_or(false))).collect();
    let mut rem_to_block: std::collections::HashMap<String, (String, bool)> = Default::default();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (bid, blob, bp) = (s(&it["id"]), format!("{} {}", s(&it["title"]), s(&it["notes"])), s(&it["pillar"]));
        let explicit: Vec<String> = it["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let (mut rids, mut any_mc) = (Vec::new(), it["must_complete"].as_bool().unwrap_or(false));
        for (rid, rtitle, rp, rmc) in &rems {
            if (explicit.iter().any(|et| et.eq_ignore_ascii_case(rtitle) || title_overlap(et, rtitle) >= 0.6) || title_overlap(&blob, rtitle) >= 0.5 || (!bp.is_empty() && bp == *rp && title_overlap(&blob, rtitle) >= 0.34)) && !rids.contains(rid) {
                rids.push(rid.clone()); if *rmc { any_mc = true; } rem_to_block.entry(rid.clone()).or_insert_with(|| (bid.clone(), any_mc));
            }
        }
        if any_mc { it["must_complete"] = json!(true); it["priority"] = json!(1); }
        for rid in &rids { if let Some(entry) = rem_to_block.get_mut(rid) { entry.1 = entry.1 || any_mc; } }
        it["reminder_ids"] = json!(rids);
    }
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "reminder") {
        if let Some((bid, bmc)) = rem_to_block.get(&s(&it["id"])) { it["block_id"] = json!(bid); if *bmc { it["must_complete"] = json!(true); it["priority"] = json!(1); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }

    #[test]
    fn must_complete_persists_across_synced_items_reminders_and_utc_overlaps_and_no_colon_offsets() {
        let hive = test_hive();
        let _ = ops::put_object(&hive, &json!({"kind":"behavioral_model","scope":"owner","status":"open","title":"Behavioral Model","data":{"circadian":{"active_build_window_cst":"14:00–01:30 CST"}}})).unwrap();
        let _ = life_os::apply_coach_memory_ops(&hive, &[json!({"op":"add","layer":"constraint","scope":"permanent","valid_until":"","domain":"scheduling","title":"Strict circadian active window (12:40 PM – 1:00/2:00 AM CST; never before 12:40 PM)","detail":"NEVER schedule routine tasks before 12:40 PM CST.","supersedes_id":""})]);
        save_plan_object(&hive, "proposed", &json!({"generated_at": 77, "items": [
            {"id":"cal-1","kind":"calendar","title":"Submit grant application","status":"applied","external_id":"ek-1","priority":5,"must_complete":false},
            {"id":"rem-1","kind":"reminder","title":"Submit grant application","status":"pending","priority":5,"must_complete":true}
        ], "existing_reminders": [{"external_id":"ar-1","title":"Pay tuition balance","completed":false,"must_complete":false}]})).unwrap();
        let st0 = life_os::planner_state(&hive);
        assert_eq!((st0["active_window"]["start_min"].as_i64(), st0["active_window"]["end_min"].as_i64()), (Some(760), Some(1530)));
        update_plan_items(&hive, &json!({"generated_at": 77, "items": [
            {"id":"cal-1","kind":"calendar","title":"Submit grant application","status":"applied","external_id":"ek-1","priority":1,"must_complete":true},
            {"id":"rem-1","kind":"reminder","title":"Submit grant application","status":"pending","priority":1,"must_complete":true}
        ], "existing_reminders": [{"external_id":"ar-1","title":"Pay tuition balance","completed":false,"must_complete":true}]})).unwrap();
        let st1 = life_os::planner_state(&hive);
        assert_eq!((&st1["plan"]["items"][0]["must_complete"], &st1["plan"]["existing_reminders"][0]["must_complete"], &life_os::planner_state_compact(&hive)["plan"]["items"][0]["must_complete"]), (&json!(true), &json!(true), &json!(true)));
        assert!(collect_must_complete_keys(&st1["plan"]).iter().any(|k| k == "pay tuition balance"));
        let mut pair = vec![json!({"id":"b1","kind":"calendar","title":"Submit grant application","pillar":"club","notes":"","must_complete":false}), json!({"id":"r1","kind":"reminder","title":"Submit grant application","pillar":"club","must_complete":true})];
        link_blocks_and_reminders(&mut pair);
        assert_eq!((&pair[0]["must_complete"], &pair[1]["block_id"]), (&json!(true), &json!("b1")));
        // UTC Z existing_events accurately block local -06:00 slots in resolve_overlaps, and +HHMM/-HHMM offsets match +HH:MM/-HH:MM.
        assert_eq!(Hive::parse_schedule_ms(&json!("2026-12-27T13:30:00-0600"), 0), Hive::parse_schedule_ms(&json!("2026-12-27T13:30:00-06:00"), 0));
        assert_eq!(Hive::parse_schedule_ms(&json!("2026-12-27T19:30:00+0530"), 0), Hive::parse_schedule_ms(&json!("2026-12-27T19:30:00+05:30"), 0));
        let utc_evs = vec![json!({"title":"Weekly AI Chit Chat","start":"2026-12-27T19:30:00Z","end":"2026-12-27T21:00:00Z","all_day":false}), json!({"title":"Evening Sync","start":"2026-12-28T01:00:00Z","end":"2026-12-28T02:00:00Z","all_day":false})];
        let mut tz_blks = vec![json!({"id":"c-aft","kind":"calendar","title":"Afternoon work","start":"2026-12-27T13:45:00-06:00","end":"2026-12-27T14:30:00-06:00"}), json!({"id":"c-eve","kind":"calendar","title":"Evening work","start":"2026-12-27T19:15:00-06:00","end":"2026-12-27T19:45:00-06:00"})];
        resolve_overlaps(&mut tz_blks, &utc_evs, "-06:00");
        assert_eq!((s(&tz_blks[0]["start"]).as_str(), s(&tz_blks[1]["start"]).as_str()), ("2026-12-27T15:00:00-06:00", "2026-12-27T20:00:00-06:00"));
        assert_eq!(filter_due_soon_reminders(&json!([{"title":"Eve due","due":"2026-12-28T01:00:00Z"},{"title":"Later","due":"2026-12-29T18:00:00Z"}]), "2026-12-27", "-06:00").len(), 1);
    }

    #[test]
    fn applied_block_edits_and_deletions_persist_across_apply_and_dedup_apple_sync() {
        let hive = test_hive();
        save_plan_object(&hive, "proposed", &json!({"generated_at": 901, "items": [
            {"id":"cal-fri","kind":"calendar","title":"Friday Deep Work","start":"2026-12-25T14:00:00-06:00","end":"2026-12-25T15:00:00-06:00","calendar":"Hive","user_note":"Initial note","priority":5,"must_complete":false,"status":"applied","external_id":"ek-fri-old","apple_id":"ek-fri-old"},
            {"id":"cal-draft","kind":"calendar","title":"Evening Run","start":"2026-12-25T20:00:00-06:00","end":"2026-12-25T21:00:00-06:00","calendar":"Hive","status":"pending","external_id":""},
            {"id":"rem-old","kind":"reminder","title":"Send invoice","due":"2026-12-25T17:00:00-06:00","list":"Hive","notes":"Old reminder","priority":5,"status":"applied","external_id":"","apple_id":"ap-rem-old"}
        ], "existing_events": [{"external_id":"ek-fri-old","title":"[Hive] Friday Deep Work","start":"2026-12-25T14:00:00-06:00","end":"2026-12-25T15:00:00-06:00"}], "existing_reminders": [{"external_id":"ap-rem-old","title":"[Hive] Send invoice","completed":false}]})).unwrap();
        life_os::handle_action(&hive, &json!({"kind":"planner_update_items","generated_at":901,"items":[
            {"id":"cal-fri","kind":"calendar","title":"Friday Deep Work (Moved)","start":"2026-12-25T18:00:00-06:00","end":"2026-12-25T19:30:00-06:00","calendar":"Work","user_note":"Moved to evening","priority":1,"must_complete":true,"status":"proposed"},
            {"id":"cal-draft","kind":"calendar","title":"Evening Run","start":"2026-12-25T20:00:00-06:00","end":"2026-12-25T21:00:00-06:00","calendar":"Hive","status":"pending","external_id":""},
            {"id":"rem-old","kind":"reminder","title":"Send invoice updated","due":"2026-12-26T15:00:00-06:00","list":"Finance","notes":"Updated reminder","priority":1,"status":"proposed"}
        ]})).unwrap();
        let mut after_edit = life_os::planner_state(&hive)["plan"].clone();
        assert_eq!((s(&after_edit["items"][0]["start"]).as_str(), s(&after_edit["items"][0]["status"]).as_str(), s(&after_edit["items"][0]["external_id"]).as_str(), s(&after_edit["items"][0]["apple_id"]).as_str(), s(&after_edit["items"][2]["apple_id"]).as_str()), ("2026-12-25T18:00:00-06:00", "proposed", "ek-fri-old", "ek-fri-old", "ap-rem-old"));
        assert_eq!(sync_selection(&hive, &mut after_edit, Some(&["cal-draft".into()]), |req| { assert_eq!((&req["action"], &req["title"]), (&json!("create_event"), &json!("[Hive] Evening Run"))); Ok(json!({"external_id":"ek-draft-1"})) }).unwrap()["applied_calendar"], json!(1));
        let mut plan_resync = life_os::planner_state(&hive)["plan"].clone();
        let moved = plan_resync["items"].as_array().unwrap().iter().find(|i| i["id"] == "cal-fri").unwrap();
        assert_eq!((s(&moved["start"]).as_str(), s(&moved["end"]).as_str(), s(&moved["title"]).as_str(), s(&moved["calendar"]).as_str(), s(&moved["user_note"]).as_str(), s(&moved["status"]).as_str(), s(&moved["external_id"]).as_str()), ("2026-12-25T18:00:00-06:00", "2026-12-25T19:30:00-06:00", "Friday Deep Work (Moved)", "Work", "Moved to evening", "proposed", "ek-fri-old"));
        let mut calls: Vec<(String, String)> = Vec::new();
        let resync = sync_selection(&hive, &mut plan_resync, Some(&["cal-fri".into(), "rem-old".into()]), |req| {
            let act = s(&req["action"]);
            calls.push((act.clone(), if act.starts_with("delete_") { s(&req["external_id"]) } else { s(&req["title"]) }));
            match act.as_str() { "delete_event" => Ok(json!({"ok":true})), "create_event" => Ok(json!({"external_id":"ek-fri-new"})), "delete_reminder" => Ok(json!({"error":"Reminder not found."})), "create_reminder" => Ok(json!({"external_id":"ap-rem-new"})), o => Err(format!("Unexpected {o}")) }
        }).unwrap();
        assert_eq!((resync["ok"].as_bool(), resync["applied_calendar"].as_u64(), resync["applied_reminders"].as_u64()), (Some(true), Some(1), Some(1)));
        assert_eq!(calls, vec![("delete_event".into(), "ek-fri-old".into()), ("create_event".into(), "[Hive] Friday Deep Work (Moved)".into()), ("delete_reminder".into(), "ap-rem-old".into()), ("create_reminder".into(), "[Hive] Send invoice updated".into())]);
        let synced = life_os::planner_state(&hive)["plan"].clone();
        let rc = synced["items"].as_array().unwrap().iter().find(|i| i["id"] == "cal-fri").unwrap();
        assert_eq!((s(&rc["status"]).as_str(), s(&rc["external_id"]).as_str(), s(&rc["apple_id"]).as_str()), ("applied", "ek-fri-new", "ek-fri-new"));
        assert!(synced["existing_events"].as_array().unwrap().iter().all(|e| s(&e["external_id"]) != "ek-fri-old") && synced["existing_reminders"].as_array().unwrap().iter().all(|r| s(&r["external_id"]) != "ap-rem-old"));
        let (mut fail_plan, mut saw_create) = (synced, false);
        fail_plan["items"][0]["status"] = json!("proposed");
        let fail_res = sync_selection(&hive, &mut fail_plan, Some(&["cal-fri".into()]), |req| { if req["action"] == "create_event" { saw_create = true; } Err("Mac offline".into()) }).unwrap();
        assert!(!saw_create && fail_res["failed"] == json!(1) && s(&fail_plan["items"][0]["external_id"]) == "ek-fri-new");
    }

    #[test]
    fn deleting_applied_item_via_update_plan_items_does_not_resurrect() {
        let hive = test_hive();
        save_plan_object(&hive, "proposed", &json!({"generated_at": 902, "items": [
            {"id":"cal-del-1","kind":"calendar","title":"Synced Block 1","start":"2026-12-25T14:00:00-06:00","end":"2026-12-25T15:00:00-06:00","status":"applied","external_id":"ek-1"},
            {"id":"cal-del-2","kind":"calendar","title":"Synced Block 2","start":"2026-12-25T16:00:00-06:00","end":"2026-12-25T17:00:00-06:00","status":"applied","external_id":"ek-2"},
            {"id":"cal-new","kind":"calendar","title":"Draft Block","start":"2026-12-25T18:00:00-06:00","end":"2026-12-25T19:00:00-06:00","status":"pending","external_id":""}
        ]})).unwrap();
        update_plan_items(&hive, &json!({"generated_at": 902, "items": [
            {"id":"cal-del-2","kind":"calendar","title":"Synced Block 2","start":"2026-12-25T16:00:00-06:00","end":"2026-12-25T17:00:00-06:00","status":"applied","external_id":"ek-2"},
            {"id":"cal-new","kind":"calendar","title":"Draft Block","start":"2026-12-25T18:00:00-06:00","end":"2026-12-25T19:00:00-06:00","status":"pending","external_id":""}
        ]})).unwrap();
        let after_arr = life_os::planner_state(&hive)["plan"]["items"].as_array().cloned().unwrap();
        assert!(after_arr.iter().all(|i| i["id"] != "cal-del-1") && after_arr.len() == 2);
        update_plan_items(&hive, &json!({"generated_at": 902, "delete_id": "cal-del-2"})).unwrap();
        let mut after_id = life_os::planner_state(&hive)["plan"].clone();
        assert_eq!((after_id["items"].as_array().unwrap().len(), after_id["items"][0]["id"].as_str()), (1, Some("cal-new")));
        assert_eq!(sync_selection(&hive, &mut after_id, Some(&["cal-new".into()]), |_| Ok(json!({"external_id":"ek-new"}))).unwrap()["applied_calendar"], json!(1));
        let fin = life_os::planner_state(&hive)["plan"]["items"].as_array().cloned().unwrap();
        assert_eq!((fin.len(), s(&fin[0]["id"]).as_str(), s(&fin[0]["status"]).as_str(), s(&fin[0]["external_id"]).as_str()), (1, "cal-new", "applied", "ek-new"));
        // Both deleted items were recorded in dismissed_titles, while the applied item is NOT polluted into dismissed_titles.
        let dis = collect_dismissed_titles(&life_os::planner_state(&hive)["plan"]);
        assert!(dis.iter().any(|t| t == "Synced Block 1") && dis.iter().any(|t| t == "Synced Block 2") && !dis.iter().any(|t| t == "Draft Block"));
    }

    #[test]
    fn deleted_items_record_and_restore_dismissed_titles_and_must_complete_ignores_ai_flag() {
        let hive = test_hive();
        save_plan_object(&hive, "proposed", &json!({"generated_at": 903, "items": [
            {"id":"c1","kind":"calendar","title":"Clean Garage","start":"2026-12-26T14:00:00-06:00","end":"2026-12-26T15:00:00-06:00","status":"pending","external_id":""},
            {"id":"c2","kind":"calendar","title":"Team Sync","start":"2026-12-26T16:00:00-06:00","end":"2026-12-26T17:00:00-06:00","status":"applied","external_id":"ek-sync"}
        ], "dismissed_titles": []})).unwrap();
        // Deleting via items array records title in dismissed_titles without adding applied item titles.
        update_plan_items(&hive, &json!({"generated_at": 903, "items": [
            {"id":"c2","kind":"calendar","title":"Team Sync","start":"2026-12-26T16:00:00-06:00","end":"2026-12-26T17:00:00-06:00","status":"applied","external_id":"ek-sync"}
        ]})).unwrap();
        let dis = collect_dismissed_titles(&life_os::planner_state(&hive)["plan"]);
        assert_eq!(dis, vec!["Clean Garage".to_string()]);
        assert!(is_dismissed_title("clean garage", &dis, ""));
        assert!(is_dismissed_title("Clean Garage Today", &dis, "Refresh schedule"));
        assert!(!is_dismissed_title("Clean Garage", &dis, "Please add Clean Garage back tomorrow"));
        assert!(is_dismissed_title("Refresh Resume", &["Refresh Resume".to_string()], "Refresh"));

        // Restoring via undo/re-add removes title from dismissed_titles.
        update_plan_items(&hive, &json!({"generated_at": 903, "items": [
            {"id":"c1","kind":"calendar","title":"Clean Garage","start":"2026-12-26T14:00:00-06:00","end":"2026-12-26T15:00:00-06:00","status":"pending","external_id":""},
            {"id":"c2","kind":"calendar","title":"Team Sync","start":"2026-12-26T16:00:00-06:00","end":"2026-12-26T17:00:00-06:00","status":"applied","external_id":"ek-sync"}
        ]})).unwrap();
        assert!(collect_dismissed_titles(&life_os::planner_state(&hive)["plan"]).is_empty());

        // Cap at 200 retains most recent entries.
        let many: Vec<String> = (1..=210).map(|i| format!("Old Task {i}")).collect();
        let capped = collect_dismissed_titles(&json!({"dismissed_titles": many, "items": []}));
        assert_eq!((capped.len(), capped[0].as_str(), capped[199].as_str()), (200, "Old Task 11", "Old Task 210"));

        // matches_must_complete ignores AI-supplied must_complete: true unless matched in owner keys.
        assert!(!matches_must_complete(&json!({"title":"Random AI Task","must_complete":true}), &[]));
        assert!(!matches_must_complete(&json!({"title":"Random AI Task","must_complete":true}), &["submit grant application".into()]));
        assert!(matches_must_complete(&json!({"title":"Submit grant application","must_complete":false}), &["submit grant application".into()]));
    }
}
