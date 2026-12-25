use super::write_atomic;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[cfg(not(test))] pub fn default_path() -> PathBuf { hive_protocol::conf_path("hook-state") }
#[cfg(test)] pub fn default_path() -> PathBuf { std::env::temp_dir().join(format!("hive-test-hook-{}-{}.json", std::process::id(), format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_alphanumeric).collect::<String>())) }
fn sid_key(session: &str) -> &str { let s = session.trim(); if s.is_empty() { "local" } else { s } }
pub(super) fn read_doc(p: &Path) -> Value { std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({})) }
fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn cap_chars(s: &str, max: usize) -> String { if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" } }
pub(super) fn fnv1a(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }
fn norm_words(s: &str) -> String { s.replace("@[Quote]", " ").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }
fn prompt_fp(s: &str) -> String { let n = norm_words(s); if n.is_empty() { String::new() } else { format!("{:016x}", fnv1a(&n)) } }
fn push_cleared(s: &mut serde_json::Map<String, Value>, fp: &str) { if fp.is_empty() { return; } let mut cur = str_list(s.get("cleared_prompts").unwrap_or(&Value::Null)); cur.retain(|x| x != fp); cur.push(fp.into()); if cur.len() > 24 { cur.drain(0..cur.len() - 24); } s.insert("cleared_prompts".into(), json!(cur)); }
fn quote_matches(q: &str, p: &str) -> bool {
    let (qn, pn) = (norm_words(q), norm_words(p));
    if qn.is_empty() || pn.is_empty() { return false; }
    if qn == pn || (qn.len() >= 10 && pn.contains(&qn)) || (pn.len() >= 10 && qn.contains(&pn)) { return true; }
    let (qw, pw): (Vec<&str>, Vec<&str>) = (qn.split_whitespace().filter(|w| w.len() >= 3).collect(), pn.split_whitespace().filter(|w| w.len() >= 3).collect());
    let ml = qw.len().min(pw.len());
    ml >= 2 && { let h = qw.iter().filter(|w| pw.contains(*w)).count(); h >= 2 && h * 2 >= ml }
}
pub fn prompt_tracked_in_tasks(prompt: &str, tasks: &[Value]) -> bool { tasks.iter().any(|t| t["quote"].as_str().is_some_and(|q| quote_matches(q, prompt))) }
fn push_capped(arr: &mut Vec<String>, item: String, max_items: usize, max_item: usize, max_total: Option<usize>) {
    let clean = cap_chars(&item.split_whitespace().collect::<Vec<_>>().join(" "), max_item);
    if clean.is_empty() { return; }
    arr.retain(|x| !x.eq_ignore_ascii_case(&clean)); arr.push(clean);
    if arr.len() > max_items { arr.drain(0..arr.len() - max_items); }
    if let Some(cap) = max_total {
        while arr.len() > 1 && arr.iter().map(|s| s.chars().count() + 3).sum::<usize>() > cap { arr.remove(0); }
        if let Some(only) = arr.first_mut().filter(|s| s.chars().count() + 3 > cap) { *only = cap_chars(only, cap.saturating_sub(3)); }
    }
}
fn str_list(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
pub(super) fn mutate(p: &Path, session: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>, u64)) {
    let mut doc = read_doc(p); if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
    let (sid, now) = (sid_key(session).to_string(), now_secs());
    let map = doc["sessions"].as_object_mut().unwrap();
    let entry = map.entry(sid).or_insert_with(|| json!({})); if !entry.is_object() { *entry = json!({}); }
    let s = entry.as_object_mut().unwrap(); s.insert("at".into(), json!(now)); f(s, now);
    if map.len() > 48 {
        let mut keys: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
        keys.sort_by_key(|(_, ts)| *ts); for (k, _) in keys.into_iter().take(map.len() - 48) { map.remove(&k); }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
}
pub fn record_prompt(p: &Path, session: &str, prompt: &str) {
    let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" "); if clean.is_empty() { return; }
    mutate(p, session, |s, _| { s.remove("rule_receipt"); s.remove("waiting_bg_at"); s.remove("active_subagents"); s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs"); let mut ps = str_list(s.get("prompts").unwrap_or(&Value::Null)); push_capped(&mut ps, clean, 6, 200, None); s.insert("prompts".into(), json!(ps)); });
}
pub fn prune_prompts(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert("prompts".into(), json!([])); }); } }
pub fn set_pending_prompt(p: &Path, session: &str, prompt: &str) {
    let clean = cap_chars(&prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" "), 140);
    if clean.is_empty() || session.trim().is_empty() { return; }
    let fp = prompt_fp(prompt);
    mutate(p, session, |s, now| {
        s.remove("waiting_bg_at");
        if !fp.is_empty() && str_list(s.get("cleared_prompts").unwrap_or(&Value::Null)).iter().any(|x| x == &fp) { return; }
        let prepaid = s.get("prepaid_at").and_then(Value::as_u64).unwrap_or(0);
        let pqs = str_list(s.get("prepaid_quotes").unwrap_or(&Value::Null));
        let hit = (!pqs.is_empty() && prepaid > 0 && now.saturating_sub(prepaid) <= 600 && pqs.iter().any(|q| quote_matches(q, prompt)))
            || (pqs.is_empty() && prepaid > 0 && now.saturating_sub(prepaid) <= 20);
        if hit { push_cleared(s, &fp); s.remove("prepaid_at"); s.remove("prepaid_quotes"); s.remove("pending_prompt"); }
        else { s.insert("pending_prompt".into(), json!({"preview": clean, "fp": fp, "at": now})); }
    });
}
pub fn pending_prompt(p: &Path, session: &str) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let doc = read_doc(p); let pp = &doc["sessions"][sid_key(session)]["pending_prompt"];
    let preview = pp["preview"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let at = pp["at"].as_u64().unwrap_or(0);
    (at == 0 || now_secs().saturating_sub(at) <= 1800).then(|| preview.into())
}
fn clear_pending_in(s: &mut serde_json::Map<String, Value>, now: u64) -> bool {
    let Some(pp) = s.remove("pending_prompt") else { return false };
    let pfp = pp["fp"].as_str().filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| prompt_fp(pp["preview"].as_str().unwrap_or("")));
    push_cleared(s, &pfp); s.insert("last_cleared_at".into(), json!(now)); s.remove("prepaid_at"); s.remove("prepaid_quotes"); true
}
pub fn mark_prompt_cleared(p: &Path, session: &str, prompt: &str) {
    if !session.trim().is_empty() { let fp = prompt_fp(prompt); mutate(p, session, |s, now| { clear_pending_in(s, now); push_cleared(s, &fp); }); }
}
pub fn mark_task_recorded(p: &Path, session: &str, allow_prepay: bool) { mark_task_recorded_with(p, session, allow_prepay, &[]); }
pub fn mark_task_recorded_with(p: &Path, session: &str, allow_prepay: bool, quotes: &[String]) {
    if session.trim().is_empty() { return; }
    mutate(p, session, |s, now| {
        if clear_pending_in(s, now) || !allow_prepay { return; }
        let vq: Vec<String> = quotes.iter().map(|q| norm_words(q)).filter(|n| n.len() >= 10 || n.split_whitespace().filter(|w| w.len() >= 3).count() >= 2).collect();
        if !vq.is_empty() {
            let mut cur = str_list(s.get("prepaid_quotes").unwrap_or(&Value::Null));
            for q in vq { push_capped(&mut cur, q, 8, 200, None); }
            s.insert("prepaid_quotes".into(), json!(cur)); s.insert("prepaid_at".into(), json!(now));
        } else if s.get("last_cleared_at").and_then(Value::as_u64).is_none_or(|c| c == 0 || now.saturating_sub(c) > 30) {
            s.remove("prepaid_quotes"); s.insert("prepaid_at".into(), json!(now));
        }
    });
}
pub fn set_session_folder(p: &Path, session: &str, folder: &str) { let f = super::canonical_folder(folder); if !session.trim().is_empty() && !f.is_empty() { mutate(p, session, |s, _| { s.insert("folder".into(), json!(f)); }); } }
pub fn session_folder(p: &Path, session: &str) -> Option<String> {
    #[cfg(not(test))]
    if !session.trim().is_empty() { cache_antigravity_desktop_title(session); }
    (!session.trim().is_empty()).then(|| read_doc(p)["sessions"][sid_key(session)]["folder"].as_str().map(super::canonical_folder)).flatten().filter(|s| !s.is_empty())
}
const SUBAGENT_TTL: u64 = 600;
fn prune_subs(m: &mut serde_json::Map<String, Value>, now: u64) {
    m.retain(|_, v| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL));
    if m.len() > 32 { let mut ks: Vec<(String, u64)> = m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect(); ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(m.len() - 32) { m.remove(&k); } }
}
fn subs_mut(s: &mut serde_json::Map<String, Value>, now: u64) -> &mut serde_json::Map<String, Value> {
    let e = s.entry("active_subagents").or_insert_with(|| json!({})); if !e.is_object() { *e = json!({}); }
    let m = e.as_object_mut().unwrap(); prune_subs(m, now); m
}
pub fn track_subagent_start(p: &Path, session: &str, id: &str) {
    if !session.trim().is_empty() { let k = id.trim(); mutate(p, session, |s, now| { s.remove("stop_blocks"); s.remove("paused_needs"); if k.is_empty() { s.insert("waiting_bg_at".into(), json!(now)); } else { subs_mut(s, now).insert(k.into(), json!(now)); } }); }
}
pub fn track_subagent_rekey(p: &Path, session: &str, old_id: &str, new_id: &str) {
    let (ok, nk) = (old_id.trim(), new_id.trim());
    if !session.trim().is_empty() && !nk.is_empty() { mutate(p, session, |s, now| { let m = subs_mut(s, now); let ts = if !ok.is_empty() { m.remove(ok).and_then(|v| v.as_u64()).unwrap_or(now) } else { now }; m.insert(nk.into(), json!(ts)); }); }
}
pub fn track_subagent_end(p: &Path, session: &str, id: &str) {
    if session.trim().is_empty() { return; }
    let key = id.trim();
    mutate(p, session, |s, now| {
        let empty = s.get_mut("active_subagents").and_then(Value::as_object_mut).is_none_or(|m| {
            prune_subs(m, now);
            if !key.is_empty() && m.remove(key).is_none() { if let Some(ph) = m.iter().filter(|(k, _)| k.starts_with("call_") || k.starts_with("toolu_") || k.starts_with("sub-")).min_by_key(|(_, v)| v.as_u64().unwrap_or(0)).map(|(k, _)| k.clone()) { m.remove(&ph); } }
            m.is_empty()
        });
        if empty { s.remove("active_subagents"); s.remove("waiting_bg_at"); s.remove("bg_parallel_sig"); }
    });
}
pub fn active_subagent_count(p: &Path, session: &str) -> usize {
    let now = now_secs();
    if session.trim().is_empty() { 0 } else { read_doc(p)["sessions"][sid_key(session)]["active_subagents"].as_object().into_iter().flatten().filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL)).count() }
}
pub fn mark_waiting_bg(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, now| { s.insert("waiting_bg_at".into(), json!(now)); s.remove("stop_blocks"); }); } }
fn has_waiting_bg_timer(p: &Path, session: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)]["waiting_bg_at"].as_u64().is_some_and(|t| t > 0 && now_secs().saturating_sub(t) <= SUBAGENT_TTL) }
pub fn is_waiting_bg(p: &Path, session: &str) -> bool { active_subagent_count(p, session) > 0 || has_waiting_bg_timer(p, session) }
pub fn invalidate_cache(p: &Path, key: &str) { let mut doc = read_doc(p); if doc["cache"].as_object_mut().and_then(|m| m.remove(key)).is_some() { if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); } } }
pub fn clear_stop_blocks(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.remove("stop_blocks"); }); } }
pub fn clear_parallel_nudge(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs"); }); } }
pub fn record_touched(p: &Path, session: &str, files: &[(String, isize)]) {
    if session.trim().is_empty() { return; }
    let ps: Vec<String> = files.iter().map(|(f, _)| super::canonical_folder(f)).filter(|s| !s.is_empty()).collect();
    if !ps.is_empty() { mutate(p, session, |s, _| { let mut cur = str_list(s.get("touched").unwrap_or(&Value::Null)); for f in ps { if !cur.contains(&f) { cur.push(f); } } if cur.len() > 128 { cur.drain(0..cur.len() - 128); } s.insert("touched".into(), json!(cur)); }); }
}
pub fn touched_files(p: &Path, session: &str) -> Vec<String> { if session.trim().is_empty() { vec![] } else { str_list(&read_doc(p)["sessions"][sid_key(session)]["touched"]) } }
pub fn cached_get(p: &Path, key: &str, ttl: u64, fetch: impl FnOnce() -> Result<Value, String>) -> Value {
    if ttl == 0 { return fetch().unwrap_or(Value::Null); }
    let (now, mut doc) = (now_secs(), read_doc(p));
    if doc["cache"][key]["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= ttl) && !doc["cache"][key]["v"].is_null() { return doc["cache"][key]["v"].clone(); }
    let Ok(v) = fetch() else { return Value::Null };
    if !doc["cache"].is_object() { doc["cache"] = json!({}); }
    doc["cache"][key] = json!({"at": now, "v": v});
    if let Some(m) = doc["cache"].as_object_mut() { if m.len() > 32 { m.retain(|_, e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= ttl); } }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); }
    v
}
pub fn session_state(p: &Path, session: &str) -> (Vec<String>, Vec<String>) { let d = read_doc(p); let s = &d["sessions"][sid_key(session)]; (str_list(&s["prompts"]), str_list(&s["constraints"])) }
pub fn session_base_head(p: &Path, folder: &str, session: &str) -> String {
    if folder.is_empty() || !Path::new(folder).is_dir() { return String::new(); }
    let (doc, key) = (read_doc(p), format!("bh:{}", super::canonical_folder(folder)));
    if let Some(h) = doc["sessions"][sid_key(session)][&key].as_str().map(str::trim).filter(|s| !s.is_empty()) { return h.into(); }
    if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) { return String::new(); }
    let Ok(o) = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output() else { return String::new() };
    if !o.status.success() { return String::new(); }
    let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if !head.is_empty() { let h = head.clone(); mutate(p, session, |s, _| { s.insert(key, json!(h)); }); }
    head
}
pub fn advance_base_head_if_clean(p: &Path, folder: &str, session: &str) {
    if folder.is_empty() || session.trim().is_empty() || !Path::new(folder).is_dir() { return; }
    if !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) || hive_protocol::rules::git_merge_in_progress(folder) { return; }
    let Ok(st) = std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output() else { return };
    if !st.status.success() || !String::from_utf8_lossy(&st.stdout).trim().is_empty() { return; }
    let Ok(o) = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output() else { return };
    if !o.status.success() { return; }
    let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if head.is_empty() { return; }
    let key = format!("bh:{}", super::canonical_folder(folder));
    let cur = read_doc(p)["sessions"][sid_key(session)][&key].as_str().map(str::trim).unwrap_or("").to_string();
    if cur != head {
        mutate(p, session, |s, _| {
            s.insert(key, json!(head));
            s.remove("touched");
        });
    }
}
pub fn check_growth(folder: &str, session: &str) -> Result<(), String> {
    let path = default_path(); let touched = touched_files(&path, session);
    if touched.is_empty() { return Ok(()); }
    if let Some(reason) = hive_protocol::rules::bloat_report_scoped(folder, &session_base_head(&path, folder, session), &[], &touched) { return Err(reason); }
    for (key, base) in read_doc(&path)["sessions"][sid_key(session)].as_object().into_iter().flatten() {
        if let (Some(dir), Some(head)) = (key.strip_prefix("bh:"), base.as_str()) { if dir != folder { if let Some(reason) = hive_protocol::rules::bloat_report_scoped(dir, head, &[], &touched) { return Err(reason); } } }
    }
    Ok(())
}
pub fn record_offline(p: &Path, session: &str, prompt: &str) { record_prompt(p, session, prompt); mutate(p, session, |s, _| { let mut it = str_list(s.get("offline_open").unwrap_or(&Value::Null)); push_capped(&mut it, prompt.trim().replace('\n', " "), 10, 220, None); s.insert("offline_open".into(), json!(it)); }); }
pub fn offline_open(p: &Path, session: &str) -> String { str_list(&read_doc(p)["sessions"][sid_key(session)]["offline_open"]).into_iter().take(10).map(|s| format!("- [ ] {s}")).collect::<Vec<_>>().join("\n") }
pub fn set_flag(p: &Path, session: &str, key: &str) { set_flag_val(p, session, key, true); }
pub fn set_flag_val(p: &Path, session: &str, key: &str, val: bool) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert(key.into(), json!(val)); }); } }
pub fn has_flag(p: &Path, session: &str, key: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)][key] == true }
pub fn is_actionable_agent_task(t: &Value) -> bool {
    let st = t["status"].as_str().unwrap_or("");
    t["assignee"].as_str() != Some("owner") && matches!(st, "open" | "working" | "idle") && !(st == "idle" && t["progress"].as_str().map(str::trim) == Some("Paused by owner.")) && t["blocked_by"].as_array().is_none_or(|b| b.is_empty())
}
pub fn actionable_open_tasks(tasks: &[Value]) -> Vec<Value> { tasks.iter().filter(|t| is_actionable_agent_task(t)).cloned().collect() }
pub fn independent_open_tasks(tasks: &[Value]) -> Vec<(i64, String)> { tasks.iter().filter(|t| is_actionable_agent_task(t)).map(|t| (t["id"].as_i64().unwrap_or(0), cap_chars(&t["title"].as_str().unwrap_or("").trim().replace('\n', " "), 90))).filter(|(id, title)| *id > 0 || !title.is_empty()).collect() }
pub fn open_task_lines(rows: &[Value]) -> String {
    rows.iter().map(|t| {
        let bl: Vec<String> = t["blocked_by"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|d| format!("#{d}")).collect();
        let suf = if bl.is_empty() { String::new() } else { format!(" (waiting on {})", bl.join(", ")) };
        format!("- [ ] #{} [{}] {}{}", t["id"], t["status"].as_str().unwrap_or("open"), t["title"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>(), suf)
    }).collect::<Vec<_>>().join("\n")
}
fn tasks_sig(indep: &[(i64, String)]) -> String { let mut p: Vec<String> = indep.iter().map(|(id, t)| if *id > 0 { format!("{id}") } else { t.clone() }).collect(); p.sort(); format!("{:016x}", fnv1a(&p.join(","))) }
pub fn parallel_subagent_gate(p: &Path, session: &str, tool: &str, tasks: &[Value]) -> Option<String> {
    let indep = (!session.trim().is_empty() && !is_waiting_bg(p, session)).then(|| independent_open_tasks(tasks)).filter(|v| v.len() >= 2)?;
    let sig = tasks_sig(&indep);
    if read_doc(p)["sessions"][sid_key(session)]["parallel_nudged_sig"].as_str() == Some(sig.as_str()) { return None; }
    mutate(p, session, |s, _| { s.insert("parallel_nudged_sig".into(), json!(sig)); });
    let list = indep.iter().take(4).map(|(id, t)| if *id > 0 { format!("#{id} {t}") } else { t.clone() }).collect::<Vec<_>>().join("; ");
    Some(format!("Parallel subagent gate: {} independent open tasks are queued with zero active subagents running ({list}). Launch parallel subagents right now via `invoke_subagent` (one per independent task/workstream) instead of serializing them in one thread — or retry `{tool}` only if these tasks share files/state and must run sequentially.", indep.len()))
}
pub enum StopDecision { Allow { mark_idle: bool, skip_checks: bool }, Block(String) }
pub fn evaluate_stop_gate(p: &Path, session: &str, open_ok: bool, tasks: &[Value], pending_untracked: Option<&str>, done_invariant: &str) -> StopDecision {
    if has_flag(p, session, "paused_needs") { set_flag_val(p, session, "paused_needs", false); return StopDecision::Allow { mark_idle: true, skip_checks: true }; }
    let agent_open = if open_ok { actionable_open_tasks(tasks) } else { Vec::new() };
    let (indep, list) = (independent_open_tasks(&agent_open), if open_ok { open_task_lines(&agent_open) } else { offline_open(p, session) });
    if list.is_empty() && pending_untracked.is_none() { clear_stop_blocks(p, session); return StopDecision::Allow { mark_idle: true, skip_checks: false }; }
    if pending_untracked.is_none() {
        let active_bg = active_subagent_count(p, session);
        if active_bg > 0 || has_waiting_bg_timer(p, session) {
            if open_ok && indep.len() >= 2 && active_bg > 0 && active_bg < indep.len() {
                let bg_sig = format!("{active_bg}:{}", tasks_sig(&indep));
                if read_doc(p)["sessions"][sid_key(session)]["bg_parallel_sig"].as_str() != Some(bg_sig.as_str()) {
                    mutate(p, session, |s, _| { s.insert("bg_parallel_sig".into(), json!(bg_sig)); });
                    return StopDecision::Block(format!("Parallel execution check: only {active_bg} active subagent(s) running while {} independent actionable tasks remain:\n{list}\nLaunch parallel subagents right now via `invoke_subagent` for any remaining independent tasks (disjoint files/scopes) instead of serializing them; stop again only if the running subagent(s) already cover every remaining task.", indep.len()));
                }
            }
            return StopDecision::Allow { mark_idle: false, skip_checks: true };
        }
    }
    let (sig, mut attempt) = (format!("{:016x}", fnv1a(&format!("{list}|{}", pending_untracked.unwrap_or("")))), 0u64);
    mutate(p, session, |s, now| {
        let cur = s.get("stop_blocks");
        let same = cur.and_then(|v| v["sig"].as_str()) == Some(sig.as_str()) && cur.and_then(|v| v["at"].as_u64()).is_some_and(|at| now.saturating_sub(at) <= 180);
        attempt = if same { cur.and_then(|v| v["count"].as_u64()).unwrap_or(0).saturating_add(1) } else { 1 };
        s.insert("stop_blocks".into(), json!({"sig": sig, "count": attempt, "at": now}));
    });
    if attempt > 2 { return StopDecision::Allow { mark_idle: true, skip_checks: true }; }
    let mut parts = Vec::new();
    if attempt >= 2 { parts.push("SECOND STOP ATTEMPT BLOCKED — actionable unfinished tasks are STILL open with zero active subagents running. Do NOT output a text-only reply; immediately call `invoke_subagent` / work tools / `end_tasks` in this turn.".into()); }
    if let Some(preview) = pending_untracked { parts.push(format!("Hive task tracker: you haven't recorded the owner's latest prompt via `add_tasks` yet (\"{preview}\"). Record it with `add_tasks` immediately.")); }
    if !list.is_empty() {
        let par = if indep.len() >= 2 { format!("\nPARALLEL SUBAGENT COMMAND: {} independent actionable tasks remain with zero active subagents — immediately launch parallel subagents via `invoke_subagent` RIGHT NOW (one per independent task/workstream on disjoint files/scopes) instead of stopping or working sequentially.", indep.len()) } else { String::new() };
        parts.push(format!("Unfinished Hive Tasks remain for this session:\n{list}{par}\nClose EVERY already-completed task immediately via `end_tasks(task=ID, done=true, outcome=...)` (or batch `end_tasks(tasks=[{{task, done:true, outcome}}, ...])`), finish remaining work, or pause cleanly via `end_tasks(task=ID, done=false, why=..., need=...)`. {done_invariant}"));
    }
    StopDecision::Block(parts.join("\n\n"))
}
pub fn live_inbox_steer_header(msgs: &[&str]) -> Option<&'static str> {
    if msgs.iter().any(|t| t.starts_with("From owner")) { Some("Live message from the owner via Hive Desktop") }
    else if msgs.iter().any(|t| t.starts_with("From ")) { Some("Live Hive A2A message") }
    else { None }
}

fn approval_key(h: &str) -> String { format!("approval:{}", h.trim()) }
pub fn pending_approval(p: &Path, session: &str, hash: &str) -> Option<String> {
    if hash.trim().is_empty() { return None; }
    let e = &read_doc(p)["sessions"][sid_key(session)][&approval_key(hash)];
    let (id, at) = (e["id"].as_str().map(str::trim).filter(|s| !s.is_empty())?, e["at"].as_u64().unwrap_or(0));
    (at == 0 || now_secs().saturating_sub(at) <= 900).then(|| id.into())
}
pub fn set_pending_approval(p: &Path, session: &str, hash: &str, id: &str) {
    if hash.trim().is_empty() || id.trim().is_empty() { return; }
    mutate(p, session, |s, now| {
        s.insert(approval_key(hash), json!({"id": id.trim(), "at": now}));
        let mut ks: Vec<(String, u64)> = s.iter().filter(|(k, _)| k.starts_with("approval:")).map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect();
        if ks.len() > 16 { let n = ks.len() - 16; ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(n) { s.remove(&k); } }
    });
}
pub fn clear_pending_approval(p: &Path, session: &str, hash: &str) { if !hash.trim().is_empty() { mutate(p, session, |s, _| { s.remove(&approval_key(hash)); }); } }
pub fn mark_approval_consumed(p: &Path, session: &str, hash: &str, id: &str) {
    let id = id.trim();
    mutate(p, session, |s, _| {
        if !hash.trim().is_empty() { s.remove(&approval_key(hash)); }
        if !id.is_empty() {
            let mut c = str_list(s.get("consumed_approvals").unwrap_or(&Value::Null));
            if !c.iter().any(|x| x == id) { c.push(id.into()); }
            if c.len() > 32 { c.drain(0..c.len() - 32); }
            s.insert("consumed_approvals".into(), json!(c));
        }
    });
}
pub fn is_approval_consumed(p: &Path, session: &str, id: &str) -> bool { !id.trim().is_empty() && str_list(&read_doc(p)["sessions"][sid_key(session)]["consumed_approvals"]).iter().any(|x| x == id.trim()) }

pub fn inbox_poll_due(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, session: &str) -> bool {
    let sid = session.trim();
    if sid.is_empty() { return false; }
    if !has_seen_file { return true; }
    let mut bump = |pfx: &str, val: u64| -> bool {
        let entry = format!("{pfx}{val}");
        if seen_list.iter().any(|k| k == &entry) { return false; }
        seen_list.retain(|k| !k.starts_with(pfx)); seen_list.push(entry);
        if seen_list.len() > 128 { seen_list.drain(0..seen_list.len() - 128); }
        *dirty_flag = true; true
    };
    let dirty_ts = read_doc(dirty_path)[sid].as_u64().unwrap_or(0);
    if dirty_ts > 0 && bump(&format!("ibd:{sid}="), dirty_ts) { return true; }
    bump(&format!("ib:{sid}="), now_secs() / 5)
}
pub(crate) fn parse_pbtxt_title(raw: &str) -> Option<String> {
    let mut chars = raw.split("title:").nth(1)?.trim_start().chars();
    if chars.next() != Some('"') { return None; }
    let (mut out, mut esc) = (String::new(), false);
    for ch in chars { if esc { out.push(if ch == 'n' { '\n' } else { ch }); esc = false; } else if ch == '\\' { esc = true; } else if ch == '"' { break; } else { out.push(ch); } }
    (!out.trim().is_empty()).then(|| out.trim().to_string())
}
fn extract_agy_title(v: &Value) -> Option<String> {
    let c = v.get("conversation").filter(|c| c.is_object()).unwrap_or(v);
    [c["annotations"]["title"].as_str(), c["state"]["summary"].as_str()].into_iter().flatten().map(str::trim).find(|s| !s.is_empty()).map(String::from)
}
fn write_agy_title(path: &Path, sid: &str, title: &str) {
    let (now, mut doc, t) = (now_secs(), read_doc(path), title.trim());
    if sid.is_empty() || t.is_empty() || (doc[sid]["title"].as_str() == Some(t) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300)) { return; }
    if let Some(map) = doc.as_object_mut() {
        map.insert(sid.into(), json!({"title": t, "updated": now}));
        if map.len() > 256 { let mut ks: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), v["updated"].as_u64().unwrap_or(0))).collect(); ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(map.len() - 256) { map.remove(&k); } }
    }
    if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(path, &jb); }
}
pub(crate) fn cache_antigravity_desktop_title_from_sqlite_at(path: &Path, db_path: &Path, sid: &str) -> bool {
    let sid = sid.trim();
    if sid.is_empty() || !db_path.is_file() || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) { return false; }
    let (now, doc) = (now_secs(), read_doc(path));
    if doc[sid]["title"].as_str().is_some_and(|t| !t.trim().is_empty()) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300) { return true; }
    let sql = format!("select title from conversation_summaries where conversation_id='{sid}' limit 1;");
    let Ok(out) = std::process::Command::new("sqlite3").args(["-init", "/dev/null", "-batch", "-noheader", "-readonly", &db_path.to_string_lossy(), &sql]).output() else { return false };
    let t = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_string();
    if !out.status.success() || t.is_empty() { return false; }
    write_agy_title(path, sid, &t); true
}
pub fn cache_antigravity_desktop_title(sid: &str) {
    let sid = sid.trim();
    if sid.is_empty() || sid.len() > 128 || sid.chars().any(char::is_whitespace) { return; }
    let path = hive_protocol::conf_path("agy-desktop-titles");
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        if let Some(t) = std::fs::read_to_string(home.join(".gemini/antigravity/annotations").join(format!("{sid}.pbtxt"))).ok().and_then(|s| parse_pbtxt_title(&s)) { write_agy_title(&path, sid, &t); return; }
        if cache_antigravity_desktop_title_from_sqlite_at(&path, &home.join(".gemini/antigravity/conversation_summaries.db"), sid) { return; }
    }
    let (Ok(addr), Ok(tok)) = (std::env::var("ANTIGRAVITY_LS_ADDRESS"), std::env::var("ANTIGRAVITY_CSRF_TOKEN")) else { return };
    cache_antigravity_desktop_title_at(&path, sid, &addr, &tok);
}
pub(crate) fn cache_antigravity_desktop_title_at(path: &Path, sid: &str, addr: &str, tok: &str) {
    let (sid, addr, tok) = (sid.trim(), addr.trim(), tok.trim());
    if sid.is_empty() || addr.is_empty() || tok.is_empty() { return; }
    let (now, doc) = (now_secs(), read_doc(path));
    if doc[sid]["title"].as_str().is_some_and(|t| !t.trim().is_empty()) && doc[sid]["updated"].as_u64().is_some_and(|u| u > 0 && now.saturating_sub(u) < 300) { return; }
    let host = addr.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
    let Ok(resp) = ureq::post(&format!("http://{host}/product.v1.ConversationService/GetConversation")).timeout(std::time::Duration::from_secs(1))
        .set("Content-Type", "application/json").set("Connect-Protocol-Version", "1").set("x-antigravity-csrf-token", tok)
        .send_string(&json!({"conversationId": sid}).to_string()) else { return };
    if let Some(title) = resp.into_string().ok().and_then(|b| serde_json::from_str::<Value>(&b).ok()).and_then(|v| extract_agy_title(&v)) { write_agy_title(path, sid, &title); }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
    #[test]
    fn agy_desktop_title_cache_fetches_and_respects_ttl() {
        assert_eq!(extract_agy_title(&json!({"annotations":{"title":"Custom"},"state":{"summary":"Auto"}})).as_deref(), Some("Custom"));
        assert_eq!(extract_agy_title(&json!({"annotations":{"title":" "},"state":{"summary":"Auto Summary"}})).as_deref(), Some("Auto Summary"));
        assert_eq!(extract_agy_title(&json!({"conversation":{"state":{"summary":"Wrapped"}}})).as_deref(), Some("Wrapped"));
        assert_eq!(extract_agy_title(&json!({})), None);
        cache_antigravity_desktop_title("");
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, hits) = (l.local_addr().unwrap().to_string(), Arc::new(AtomicUsize::new(0)));
        let hb = Arc::clone(&hits);
        let srv = std::thread::spawn(move || for i in 0..2 {
            let Ok((mut s, _)) = l.accept() else { break };
            let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let (mut req, mut buf) = (String::new(), [0u8; 4096]);
            while !req.contains('}') {
                match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])) }
            }
            assert!(req.starts_with("POST /product.v1.ConversationService/GetConversation ") && req.to_ascii_lowercase().contains("connect-protocol-version: 1") && req.to_ascii_lowercase().contains("x-antigravity-csrf-token: tok-123") && req.contains("\"conversationId\":\"conv-ttl\""));
            hb.fetch_add(1, Ordering::SeqCst);
            let body = if i == 0 { r#"{"annotations":{"title":""},"state":{"summary":"Review And Merge PRs"}}"# } else { r#"{"annotations":{"title":"Renamed"},"state":{"summary":"Old"}}"# };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        });
        let p = std::env::temp_dir().join(format!("hive-agy-titles-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Review And Merge PRs"), 1));
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        write_atomic(&p, &serde_json::to_vec(&json!({"conv-ttl":{"title":"Stale","updated":now_secs().saturating_sub(400)}})).unwrap());
        cache_antigravity_desktop_title_at(&p, "conv-ttl", &addr, "tok-123");
        assert_eq!((read_doc(&p)["conv-ttl"]["title"].as_str(), hits.load(Ordering::SeqCst)), (Some("Renamed"), 2));
        let _ = srv.join(); let _ = std::fs::remove_file(&p);
        assert_eq!(parse_pbtxt_title(r#"title:"Migrate \"Demo\" App" last_user_view_time:{seconds:1}"#).as_deref(), Some("Migrate \"Demo\" App"));
        let dirty = std::env::temp_dir().join(format!("hive-inbox-dirty-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&dirty);
        let (mut seen, mut flag) = (Vec::new(), false);
        assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1") && flag);
        assert!(!inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
        write_atomic(&dirty, br#"{"sess-1":1001}"#);
        assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
        assert!(!inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
        write_atomic(&dirty, br#"{"sess-1":1002}"#);
        assert!(inbox_poll_due(&mut seen, &mut flag, true, &dirty, "sess-1"));
        let (db, cp, clr) = (std::env::temp_dir().join(format!("hive-agy-s-{}.db", std::process::id())), std::env::temp_dir().join(format!("hive-agy-s-{}.json", std::process::id())), std::env::temp_dir().join(format!("hive-clr-{}.json", std::process::id())));
        for f in [&dirty, &db, &cp, &clr] { let _ = std::fs::remove_file(f); }
        if std::process::Command::new("sqlite3").args([&db.to_string_lossy(), "create table conversation_summaries(conversation_id text, title text); insert into conversation_summaries values('conv-sql','Review And Merge Pull Requests');"]).status().is_ok_and(|s| s.success()) {
            assert!(cache_antigravity_desktop_title_from_sqlite_at(&cp, &db, "conv-sql") && read_doc(&cp)["conv-sql"]["title"].as_str() == Some("Review And Merge Pull Requests") && !cache_antigravity_desktop_title_from_sqlite_at(&cp, &db, "bad'id"));
        }
        set_pending_prompt(&clr, "s1", "Check out this link"); mark_task_recorded(&clr, "s1", false);
        set_pending_prompt(&clr, "s1", "Check out this link"); assert!(pending_prompt(&clr, "s1").is_none());
        set_pending_prompt(&clr, "s1", "Now ship the bridge fix"); assert!(pending_prompt(&clr, "s1").is_some());
        mark_prompt_cleared(&clr, "s1", "Pre-tracked ask"); set_pending_prompt(&clr, "s1", "Pre-tracked ask"); assert!(pending_prompt(&clr, "s1").is_none());
        let two = vec![json!({"id":10,"status":"open","title":"Task Alpha"}), json!({"id":11,"status":"working","title":"Task Beta"}), json!({"id":12,"status":"open","assignee":"owner","title":"Human task"}), json!({"id":13,"status":"waiting_on","title":"Dep task"}), json!({"id":14,"status":"needs","title":"Paused ask"}), json!({"id":15,"status":"idle","progress":"Paused by owner.","title":"Owner paused"})];
        assert!(independent_open_tasks(&two).len() == 2 && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_some_and(|m| m.contains("2 independent open tasks") && m.contains("#10 Task Alpha") && m.contains("#11 Task Beta")) && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_none());
        clear_parallel_nudge(&clr, "p1"); track_subagent_start(&clr, "p1", "call_1");
        assert!(active_subagent_count(&clr, "p1") == 1 && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_none());
        track_subagent_rekey(&clr, "p1", "call_1", "sub-conv-1"); track_subagent_end(&clr, "p1", "sub-conv-1");
        assert!(active_subagent_count(&clr, "p1") == 0 && !is_waiting_bg(&clr, "p1") && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_some());
        let open_only = vec![json!({"id":20,"status":"open","title":"Fix stroke distortion"}), json!({"id":21,"status":"open","title":"Benchmark SSR rewrite"}), json!({"id":22,"status":"waiting_on","title":"Follow-up"})];
        assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("#20") && r.contains("Fix stroke distortion") && r.contains("#21") && r.contains("Benchmark SSR rewrite") && r.contains("PARALLEL SUBAGENT COMMAND") && !r.contains("#22")));
        assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("SECOND STOP ATTEMPT BLOCKED")));
        assert!(matches!(evaluate_stop_gate(&clr, "s-open", true, &open_only, None, "INV"), StopDecision::Allow { mark_idle: true, skip_checks: true }));
        let non_act = vec![json!({"id":30,"status":"open","assignee":"owner","title":"Owner review"}), json!({"id":31,"status":"waiting_on","title":"Dep"}), json!({"id":32,"status":"needs","title":"Ask"}), json!({"id":33,"status":"idle","progress":"Paused by owner.","title":"Paused"}), json!({"id":34,"status":"queued","title":"Later"}), json!({"id":35,"status":"open","blocked_by":[30],"title":"Blocked"})];
        assert!(matches!(evaluate_stop_gate(&clr, "s-clean", true, &non_act, None, "INV"), StopDecision::Allow { mark_idle: true, skip_checks: false }));
        track_subagent_start(&clr, "s-part", "call_a");
        assert!(matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Block(r) if r.contains("only 1 active subagent")) && matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true }));
        track_subagent_end(&clr, "s-part", "unrekeyed-cid-1");
        assert!(matches!(evaluate_stop_gate(&clr, "s-part", true, &open_only, None, "INV"), StopDecision::Block(_)));
        for f in [&db, &cp, &clr] { let _ = std::fs::remove_file(f); }
    }
}
