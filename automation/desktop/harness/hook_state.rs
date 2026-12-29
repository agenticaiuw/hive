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
fn strip_prompt_wrappers(raw: &str) -> String {
    let mut s = raw.trim();
    while let Some(r) = s.strip_prefix("> Follow up on ").or_else(|| s.strip_prefix(">Follow up on ")) {
        let Some(after) = r.split_once('\n').map(|(_, a)| a.trim_start()).filter(|a| !a.is_empty()) else { break };
        s = after;
    }
    let (mut out, mut cur) = (String::with_capacity(s.len()), s);
    while let Some(i) = cur.find('[') {
        out.push_str(&cur[..i]);
        let tail = &cur[i..]; let low = tail.to_ascii_lowercase();
        if (low.starts_with("[image ") || low.starts_with("[attachment:")) && tail.contains(']') {
            out.push(' '); cur = &tail[tail.find(']').unwrap() + 1..];
        } else { out.push('['); cur = &tail[1..]; }
    }
    out.push_str(cur);
    let cleaned = out.trim();
    if norm_words(cleaned).is_empty() { s.into() } else { cleaned.into() }
}
// Reuse match_tokens stopwords, filtering only extra conversational filler words.
fn quote_tokens(raw: &str) -> std::collections::HashSet<String> {
    match_tokens(&strip_prompt_wrappers(raw)).into_iter().filter(|w| {
        (w.len() >= 3 || w.bytes().any(|b| b.is_ascii_digit()))
            && !matches!(w.as_str(), "you"|"has"|"had"|"would"|"could"|"bug"|"issue"|"update"|"change"|"want"|"need"|"sure"|"yes"|"more"|"some"|"like"|"very"|"still"|"pls"|"don"|"dont"|"did"|"does"|"always"|"never"|"right"|"here"|"there"|"back"|"same"|"other"|"both"|"each"|"good"|"great"|"next"|"last"|"first"|"again")
    }).collect()
}
fn quote_matches(q: &str, p: &str) -> bool {
    let (qn, pn) = (norm_words(&strip_prompt_wrappers(q)), norm_words(&strip_prompt_wrappers(p)));
    if qn.is_empty() || pn.is_empty() { return false; }
    if qn == pn || (qn.len() >= 18 && pn.contains(&qn) && qn.len() * 10 >= pn.len() * 6) || (pn.len() >= 18 && qn.contains(&pn) && pn.len() * 10 >= qn.len() * 6) { return true; }
    let (qw, pw) = (quote_tokens(q), quote_tokens(p));
    let (min_l, max_l, hit) = (qw.len().min(pw.len()), qw.len().max(pw.len()), qw.intersection(&pw).count());
    min_l >= 2 && (hit >= 3 || (hit == 2 && min_l == 2 && max_l <= 4)) && hit * 10 >= min_l * 7 && hit * 10 >= max_l * 5
}
fn sync_dirty_flag(p: &Path, session: &str, val: bool) {
    if has_flag(p, session, "dirty_commit_needed") != val { set_flag_val(p, session, "dirty_commit_needed", val); }
}
pub fn atomic_commit_reminder(folder: &str, dirty: usize, hard_gate: bool) -> Option<String> {
    if folder.trim().is_empty() || dirty < if hard_gate { 10 } else { 6 } { return None; }
    let act = if hard_gate { "run tests and make focused atomic local `git commit`s before stopping or accumulating more edits" } else { "stage and make a focused local `git commit` for this verified slice now before starting new work" };
    Some(format!("Checkpoint reminder: {dirty} uncommitted files in `{folder}` — {act}. Local `git commit` is safe, reversible, and needs NO owner approval; do NOT `git push` without approval."))
}
pub fn check_dirty_stop(p: &Path, session: &str, folder: &str, dirty: usize) -> Option<String> {
    if folder.trim().is_empty() { return None; }
    if (has_flag(p, session, "acted") && dirty >= 10) || dirty >= 20 { sync_dirty_flag(p, session, true); return atomic_commit_reminder(folder, dirty, true); }
    if dirty < 10 { sync_dirty_flag(p, session, false); }
    None
}
pub fn dirty_commit_notice_for_prompt(p: &Path, session: &str, folder: &str) -> Option<String> {
    if folder.trim().is_empty() || !has_flag(p, session, "dirty_commit_needed") { return None; }
    let dirty = super::dirty_file_count(folder);
    if dirty < 10 { sync_dirty_flag(p, session, false); None } else { atomic_commit_reminder(folder, dirty, true) }
}
pub fn pretool_dirty_commit_nudge(p: &Path, session: &str, folder: &str, is_edit: bool, is_commit_cmd: bool) -> Option<(String, String)> {
    let flagged = !is_commit_cmd && !folder.trim().is_empty() && has_flag(p, session, "dirty_commit_needed");
    if is_commit_cmd || folder.trim().is_empty() || (!is_edit && !flagged) { return None; }
    let dirty = super::dirty_file_count(folder);
    if dirty < 10 { if flagged { sync_dirty_flag(p, session, false); } return None; }
    ((flagged && dirty >= 10) || (is_edit && dirty >= 15)).then(|| atomic_commit_reminder(folder, dirty, false).map(|m| (format!("pre_ckpt:{session}:{}", now_secs() / 300), m))).flatten()
}
fn contains_phrase(low: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = low[from..].find(phrase) {
        let (st, en) = (from + rel, from + rel + phrase.len());
        if (st == 0 || !low.as_bytes()[st - 1].is_ascii_alphanumeric()) && (en == low.len() || !low.as_bytes()[en].is_ascii_alphanumeric()) { return true; }
        from = st + 1;
    }
    false
}
pub fn detect_durable_rule_cue(prompt: &str) -> Option<&'static str> {
    if is_system_only_prompt(prompt) { return None; }
    let low = strip_prompt_wrappers(prompt).to_ascii_lowercase().replace('’', "'"); let t = low.trim();
    if t.is_empty() || t.contains("never mind") || t.contains("nevermind") { return None; }
    let is_q = t.ends_with('?');
    for ph in ["from now on", "make it a rule", "project rule", "stop doing", "don't ever", "dont ever", "do not ever", "should never", "should always", "never again"] {
        if contains_phrase(t, ph) && !(is_q && matches!(ph, "should never" | "should always")) { return Some(ph); }
    }
    if is_q { return None; }
    for ph in ["default behavior", "by default"] { if contains_phrase(t, ph) { return Some(ph); } }
    if t.find("make sure").is_some_and(|i| contains_phrase(t[i + 9..].split(['.', '\n']).next().unwrap_or(""), "always")) { return Some("make sure ... always"); }
    const DEBUG: &[&str] = &["it never ", "it always ", "this never ", "this always ", "why does", "why is", "why did", "does it always", "is it always", "not always", "hardly ever", "never worked", "never fires", "never triggers", "never returns", "never loads", "never saves", "never runs", "never finishes", "never sends", "always crashes", "always fails", "always hangs", "always returns", "always throws", "where it always", "where it never"];
    if DEBUG.iter().any(|d| t.contains(d)) { return None; }
    ["every time", "always", "never"].into_iter().find(|ph| contains_phrase(t, ph))
}
pub fn clear_pending_rule_cue(p: &Path, session: &str) {
    if !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)].get("pending_rule_cue").is_some() { mutate(p, session, |s, _| { s.remove("pending_rule_cue"); }); }
}
pub fn observe_prompt_rule_cue(p: &Path, session: &str, prompt: &str) -> Option<String> {
    let Some(cue) = detect_durable_rule_cue(prompt) else { clear_pending_rule_cue(p, session); return None; };
    if !session.trim().is_empty() { mutate(p, session, |s, now| { s.insert("pending_rule_cue".into(), json!({"cue": cue, "at": now, "reminded": false})); }); }
    Some(format!("Hive rule-capture trigger ({cue}): the owner's prompt contains a standing preference/rule directive — save it durably via add_tasks.rules or add_rule (default folder:<cwd>; ask before scope='') before finishing."))
}
pub fn stop_rule_cue_nudge(p: &Path, session: &str) -> Option<String> {
    let rc = (!session.trim().is_empty()).then(|| read_doc(p)["sessions"][sid_key(session)]["pending_rule_cue"].clone())?;
    let cue = rc["cue"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    if (rc["at"].as_u64().unwrap_or(0) > 0 && now_secs().saturating_sub(rc["at"].as_u64().unwrap_or(0)) > 1800) || rc["reminded"] == true { return None; }
    mutate(p, session, |s, _| { if let Some(o) = s.get_mut("pending_rule_cue").and_then(Value::as_object_mut) { o.insert("reminded".into(), json!(true)); } });
    Some(format!("Hive rule-capture check ({cue}): the owner's prompt included a standing preference/rule directive, and no rule was saved via `add_rule` or `add_tasks.rules` yet. Save the durable rule via `add_rule` (default `folder:<cwd>`; ask before `scope=''`) or confirm it's a one-off before stopping."))
}
pub fn tool_saves_rule(e: &Value, base_tool: &str) -> bool {
    let has_rule = |o: &Value| o["rule"].as_str().is_some_and(|s| !s.trim().is_empty());
    [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e].iter().flat_map(|r| [*r, &r["Arguments"], &r["arguments"]]).any(|o| match base_tool {
        "add_rule" => has_rule(o),
        "add_tasks" => o["rules"].as_array().is_some_and(|arr| arr.iter().any(has_rule)),
        _ => false,
    })
}
pub fn is_system_only_prompt(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() { return false; }
    let low = trimmed.to_ascii_lowercase();
    const XML_PREFIXES: &[&str] = &[
        "<task-notification>",
        "<side-sessions-event>",
        "<ci-monitor-event>",
        "<cross-session-message",
        "<system_message",
        "<system-message",
        "<system-reminder",
        "<system_reminder",
        "<system-notice",
        "<system_notice",
        "<background-task-notification",
        "<subagent-notification",
        "<context_summary>",
    ];
    if XML_PREFIXES.iter().any(|p| low.starts_with(p)) { return true; }
    for tag in ["[notice]", "[system notice]", "[system]"] {
        if let Some(rest) = low.strip_prefix(tag) {
            if rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == ':') { return true; }
        }
    }
    if low.starts_with("[message] timestamp=") { return true; }
    low.starts_with("all your ") && low.contains("stopped due to server restart")
}
pub fn inbox_ownership_transferred(r: &Value) -> bool {
    r["ownership_transferred"] == true
        || (r["coordinator_conflict"] == true && r["active_coordinator"].as_str() == Some("hive:worker"))
}
pub fn inbox_must_stand_down(r: &Value, primary: bool) -> bool {
    inbox_ownership_transferred(r) || (!primary && r["coordinator_conflict"] == true)
}
pub fn conflict_notice(r: &Value) -> Option<String> {
    if inbox_ownership_transferred(r) {
        return Some("Session ownership transferred to Hive (hive:worker) — do NOT edit files, spawn subagents, claim tasks, or start wait-inbox; stand down silently immediately.".into());
    }
    (r["coordinator_conflict"] == true).then(|| format!("Single-coordinator lease: active runtime {} owns this Hive session right now — do NOT edit files, spawn subagents, or claim tasks; stand down immediately.", r["active_coordinator"].as_str().filter(|s| !s.is_empty()).unwrap_or("another runtime")))
}
pub fn sync_transfer_flag(state_path: &Path, sessions: &[&str], r: &Value) {
    if inbox_ownership_transferred(r) { mark_ownership_transferred(state_path, sessions); } else { clear_ownership_transferred(state_path, sessions); }
}
pub(super) fn agy_home() -> Option<PathBuf> { std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) }
pub(super) fn parse_agy_transcript_model(tail: &str) -> Option<(String, String)> {
    for line in tail.lines().rev().filter(|l| l.contains("PLANNER_RESPONSE")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"].as_str() != Some("PLANNER_RESPONSE") { continue; }
        let Some(raw) = v["model"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let low = raw.to_ascii_lowercase();
        for eff in ["xhigh", "high", "medium", "low", "max", "minimal", "none"] {
            if let Some(n) = low.strip_suffix(&format!("-{eff}")).map(str::len).filter(|&n| n > 0) { return Some((raw[..n].into(), eff.into())); }
        }
        return Some((raw.into(), String::new()));
    }
    None
}
fn agy_transcript_path(home: &Path, session: &str) -> Option<PathBuf> {
    let sid = session.trim();
    if sid.is_empty() || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) { return None; }
    [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"].into_iter().map(|d| home.join(d).join(sid).join(".system_generated/logs/transcript.jsonl")).find(|p| p.is_file())
}
fn read_agy_transcript_slice(home: &Path, session: &str, from_end: bool, cap: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(agy_transcript_path(home, session)?).ok()?;
    let start = if from_end { f.metadata().ok()?.len().saturating_sub(cap) } else { 0 };
    if start > 0 { f.seek(SeekFrom::Start(start)).ok()?; }
    let mut buf = Vec::new(); f.take(cap).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}
pub(super) fn detect_agy_subagent_origin(session: &str) -> Option<(String, String)> {
    let head = read_agy_transcript_slice(&agy_home()?, session, false, 8_192)?;
    head.lines().filter(|l| l.contains("sender=") && l.contains(" content=")).find_map(|line| {
        let c = serde_json::from_str::<Value>(line).ok()?["content"].as_str()?.to_string();
        let sender = c.split("sender=").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("").trim();
        let body = c.split(" content=").nth(1).map(|r| r.split("</SYSTEM_MESSAGE>").next().unwrap_or(r).trim()).unwrap_or("");
        (!sender.is_empty() || !body.is_empty()).then(|| (sender.into(), hive_protocol::short(body, 4000)))
    })
}
pub(super) fn parse_latest_agy_reply(tail: &str) -> Option<(i64, String)> {
    tail.lines().rev().filter(|l| l.contains("PLANNER_RESPONSE")).find_map(|line| {
        let v = serde_json::from_str::<Value>(line).ok()?;
        (v["type"].as_str() == Some("PLANNER_RESPONSE")).then(|| v["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|t| (v["step_index"].as_i64().unwrap_or(0), t.into()))).flatten()
    })
}
pub(super) fn detect_agy_model_effort_in(home: &Path, session: &str) -> Option<(String, String)> { read_agy_transcript_slice(home, session, true, 65_536).and_then(|t| parse_agy_transcript_model(&t)) }
pub(super) fn detect_agy_model_effort(session: &str) -> Option<(String, String)> { detect_agy_model_effort_in(&agy_home()?, session) }
pub(super) fn detect_agy_latest_reply(session: &str) -> Option<(i64, String)> { read_agy_transcript_slice(&agy_home()?, session, true, 65_536).and_then(|t| parse_latest_agy_reply(&t)) }
pub(super) fn extract_subagent_cid(v: &Value, parent: &str) -> String {
    const KEYS: &[&str] = &["conversationId", "conversation_id", "subagent_conversation_id", "agentId", "agent_id", "thread_id", "threadId"];
    if let Some(id) = KEYS.iter().filter_map(|k| v[*k].as_str().map(str::trim)).find(|s| !s.is_empty() && *s != parent) { return id.into(); }
    let from_txt = |t: &str| { let s = t.find('{')?; let e = t[s..].find('}')?; serde_json::from_str::<Value>(&t[s..=s + e]).ok().and_then(|o| KEYS.iter().filter_map(|k| o[*k].as_str().map(str::trim)).find(|x| !x.is_empty() && *x != parent).map(String::from)) };
    if let Some(id) = v.as_str().and_then(from_txt) { return id; }
    for k in ["text", "content", "output", "response", "message"] {
        if let Some(id) = v[k].as_str().and_then(from_txt) { return id; }
        if let Some(id) = v[k].as_array().and_then(|a| a.iter().map(|i| extract_subagent_cid(i, parent)).find(|s| !s.is_empty())) { return id; }
    }
    String::new()
}
pub(super) fn extract_subagent_summary(v: &Value) -> String {
    let clean = |raw: &str| { let t = raw.trim(); (!t.is_empty() && !t.starts_with('{') && !t.contains("Created the following subagent:")).then(|| hive_protocol::short(t, 2000)) };
    if let Some(s) = v.as_str().and_then(clean) { return s; }
    for k in ["summary", "message", "text", "output", "response", "content"] {
        if let Some(s) = v[k].as_str().and_then(clean).or_else(|| v[k].as_array().and_then(|a| a.iter().find_map(|i| i["text"].as_str().and_then(clean)))) { return s; }
    }
    String::new()
}
pub fn prompt_tracked_in_tasks(prompt: &str, tasks: &[Value]) -> bool {
    let pn = norm_words(&strip_prompt_wrappers(prompt));
    tasks.iter().any(|t| {
        let st = t["status"].as_str().unwrap_or("");
        if st == "dropped" { return false; }
        let Some(q) = t["quote"].as_str() else { return false };
        if st == "done" {
            let qn = norm_words(&strip_prompt_wrappers(q));
            !pn.is_empty() && qn == pn && pn.len() >= 20
        } else {
            quote_matches(q, prompt)
        }
    })
}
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
    if is_system_only_prompt(prompt) { return; }
    let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" "); if clean.is_empty() { return; }
    mutate(p, session, |s, now| { s.remove("rule_receipt"); s.remove("waiting_bg_at"); s.remove("wait_inbox_nudged_at"); if let Some(m) = s.get_mut("active_subagents").and_then(Value::as_object_mut) { prune_subs(m, now); if m.is_empty() { s.remove("active_subagents"); } } s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs"); let mut ps = str_list(s.get("prompts").unwrap_or(&Value::Null)); push_capped(&mut ps, clean, 6, 200, None); s.insert("prompts".into(), json!(ps)); });
}
pub fn prune_prompts(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert("prompts".into(), json!([])); }); } }
pub fn set_pending_prompt(p: &Path, session: &str, prompt: &str) {
    if is_system_only_prompt(prompt) { return; }
    let squashed = prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = cap_chars(&squashed, 140);
    if clean.is_empty() || session.trim().is_empty() { return; }
    let full = cap_chars(&squashed, 800);
    let fp = prompt_fp(prompt);
    mutate(p, session, |s, now| {
        s.remove("waiting_bg_at");
        if !fp.is_empty() && str_list(s.get("cleared_prompts").unwrap_or(&Value::Null)).iter().any(|x| x == &fp) { return; }
        let prepaid = s.get("prepaid_at").and_then(Value::as_u64).unwrap_or(0);
        let pqs = str_list(s.get("prepaid_quotes").unwrap_or(&Value::Null));
        let age = now.saturating_sub(prepaid);
        let hit = (!pqs.is_empty() && prepaid > 0 && age <= 600 && pqs.iter().any(|q| quote_matches(q, prompt) || (age <= 20 && !quote_tokens(q).is_disjoint(&quote_tokens(prompt)))))
            || (pqs.is_empty() && prepaid > 0 && age <= 20);
        if hit { push_cleared(s, &fp); s.remove("prepaid_at"); s.remove("prepaid_quotes"); s.remove("pending_prompt"); }
        else { s.insert("pending_prompt".into(), json!({"preview": clean, "text": full, "fp": fp, "at": now})); }
    });
}
pub fn pending_prompt_full(p: &Path, session: &str) -> Option<(String, String)> {
    if session.trim().is_empty() { return None; }
    let doc = read_doc(p); let pp = &doc["sessions"][sid_key(session)]["pending_prompt"];
    let preview = pp["preview"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let full = pp["text"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(preview);
    if is_system_only_prompt(preview) || is_system_only_prompt(full) { return None; }
    let at = pp["at"].as_u64().unwrap_or(0);
    (at == 0 || now_secs().saturating_sub(at) <= 1800).then(|| (preview.into(), full.into()))
}
#[cfg(test)]
pub fn pending_prompt(p: &Path, session: &str) -> Option<String> { pending_prompt_full(p, session).map(|(preview, _)| preview) }
pub fn mark_ownership_transferred(p: &Path, sessions: &[&str]) {
    for sid in unique_sessions(sessions) {
        mutate(p, sid, |s, now| {
            s.insert("ownership_transferred".into(), json!(true));
            clear_pending_in(s, now);
            s.insert("prompts".into(), json!([]));
            s.remove("stop_blocks");
            s.remove("offline_open");
            s.remove("active_subagents");
            s.remove("waiting_bg_at");
            s.remove("wait_inbox_nudged_at");
            s.remove("paused_needs");
        });
    }
}
pub fn clear_ownership_transferred(p: &Path, sessions: &[&str]) {
    let sids = unique_sessions(sessions);
    if sids.is_empty() { return; }
    let doc = read_doc(p);
    for sid in sids {
        if doc["sessions"][sid_key(sid)]["ownership_transferred"] == true {
            mutate(p, sid, |s, _| { s.remove("ownership_transferred"); });
        }
    }
}
pub fn is_ownership_transferred(p: &Path, session: &str) -> bool { has_flag(p, session, "ownership_transferred") }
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
const SUBAGENT_TTL: u64 = 3600;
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
    let (ok, nk) = (old_id.trim(), new_id.trim()); if session.trim().is_empty() || nk.is_empty() { return; }
    mutate(p, session, |s, now| { let m = subs_mut(s, now); let ts = (!ok.is_empty()).then(|| m.remove(ok).and_then(|v| v.as_u64())).flatten().unwrap_or(now); m.insert(nk.into(), json!(ts)); if let Some(pr) = (!ok.is_empty()).then(|| s.get("subagent_tasks").and_then(|v| v.get(ok)).cloned()).flatten().filter(|v| v["tid"].as_i64().unwrap_or(0) > 0) { if let Some(tm) = s.entry("subagent_tasks").or_insert_with(|| json!({})).as_object_mut() { tm.insert(nk.into(), json!({"tid": pr["tid"], "name": pr["name"].as_str().unwrap_or(""), "at": now, "hb_at": pr["hb_at"].as_u64().unwrap_or(0)})); } } });
}
pub(crate) fn match_tokens(text: &str) -> std::collections::HashSet<String> {
    let (stop, tld, mut out) = (|w: &str| matches!(w, "the"|"and"|"for"|"with"|"from"|"that"|"this"|"into"|"your"|"have"|"will"|"are"|"was"|"were"|"been"|"not"|"all"|"but"|"can"|"our"|"his"|"her"|"its"|"out"|"now"|"new"|"one"|"two"|"use"|"using"|"via"|"per"|"after"|"before"|"when"|"where"|"what"|"why"|"how"|"make"|"run"|"get"|"set"|"add"|"check"|"fix"|"open"|"read"|"list"|"true"|"false"|"null"|"none"|"action"|"args"|"tool"|"task"|"tasks"|"session"|"agent"|"subagent"|"working"|"done"|"status"|"error"|"output"|"input"|"text"|"json"|"data"|"file"|"files"|"path"|"code"|"work"|"engineer"|"helper"|"worker"|"please"|"should"|"must"|"only"|"also"|"just"|"then"|"than"|"over"|"onto"|"about"), |s: &str| matches!(s, "com"|"org"|"net"|"io"|"dev"|"app"|"ai"|"co"|"edu"|"gov"|"me"|"gg"|"xyz"|"site"|"cloud"), std::collections::HashSet::new());
    let push = |out: &mut std::collections::HashSet<String>, raw: &str| { let low = raw.to_ascii_lowercase(); if low.chars().count() < 2 || stop(&low) { return; } out.insert(low.clone()); if low.len() >= 4 && low.ends_with('s') && !low.ends_with("ss") && !low.ends_with("us") && !low.ends_with("is") { let st = &low[..low.len() - 1]; if st.len() >= 2 && !stop(st) { out.insert(st.into()); } } };
    let push_id = |out: &mut std::collections::HashSet<String>, piece: &str| { push(out, piece); let (ch, mut st): (Vec<char>, _) = (piece.chars().collect(), 0); for i in 1..ch.len() { if (ch[i-1].is_ascii_lowercase() && ch[i].is_ascii_uppercase()) || (ch[i-1].is_ascii_uppercase() && ch[i].is_ascii_uppercase() && ch.get(i+1).is_some_and(|c| c.is_ascii_lowercase())) { push(out, &ch[st..i].iter().collect::<String>()); st = i; } } if st > 0 { push(out, &ch[st..].iter().collect::<String>()); } };
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<'|'>'|'('|')'|'['|']'|'{'|'}'|'"'|'\''|','|';')) {
        let span = raw.trim_matches(|c: char| matches!(c, '.'|':'|'!'|'?'|'`')); if span.is_empty() { continue; }
        let rest = span.strip_prefix("https://").or_else(|| span.strip_prefix("http://")).unwrap_or(span); let (is_url, (hp, pp)) = (rest.len() != span.len(), if rest.len() != span.len() { rest.split_once('/').unwrap_or((rest, "")) } else { (span, "") }); let host = hp.split(['?','#',':']).next().unwrap_or(hp).to_ascii_lowercase(); let ls: Vec<&str> = host.split('.').collect();
        if (is_url || (!span.contains('/') && ls.len() >= 3)) && ls.len() >= 2 && ls.last().is_some_and(|t| tld(t)) && ls.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) { out.insert(host.clone()); for p in ls[0].split('-').chain(pp.split(|c: char| !c.is_alphanumeric())) { if !p.is_empty() { push_id(&mut out, p); } } } else { for p in span.split(|c: char| !c.is_alphanumeric()) { push_id(&mut out, p); } }
    }
    out
}
pub fn best_matching_task_id(tasks: &[Value], primary: &str, secondary: &str) -> Option<i64> {
    let valid: Vec<i64> = tasks.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
    let find_ref = |txt: &str| { let (bs, mut f, mut i) = (txt.as_bytes(), Vec::new(), 0); while i < bs.len() { if bs[i] == b'#' && (i == 0 || !bs[i-1].is_ascii_alphanumeric()) { let mut e = i + 1; while e < bs.len() && bs[e].is_ascii_digit() { e += 1; } if let Ok(id) = txt[i+1..e].parse::<i64>() { if valid.contains(&id) && !f.contains(&id) { f.push(id); } } i = e; } else { i += 1; } } (f.len() == 1).then(|| f[0]) };
    if valid.len() < 2 { return None; } else if let Some(id) = find_ref(primary).or_else(|| find_ref(secondary)) { return Some(id); }
    let (p_toks, mut df) = (match_tokens(primary), std::collections::HashMap::<String, usize>::new()); let s_toks: std::collections::HashSet<String> = match_tokens(secondary).into_iter().filter(|t| !p_toks.contains(t)).collect();
    let docs: Vec<_> = tasks.iter().filter_map(|t| { let id = t["id"].as_i64().filter(|&n| n > 0)?; let tt = match_tokens(t["title"].as_str().unwrap_or("")); let qt: std::collections::HashSet<String> = match_tokens(t["quote"].as_str().unwrap_or("")).into_iter().filter(|w| !tt.contains(w)).collect(); for w in tt.iter().chain(qt.iter()) { *df.entry(w.clone()).or_insert(0) += 1; } Some((id, tt, qt)) }).collect();
    let n = docs.len(); if (p_toks.is_empty() && s_toks.is_empty()) || n < 2 { return None; }
    docs.iter().filter_map(|(id, tt, qt)| { let mut sc = 0usize; for (toks, qw) in [(&p_toks, 2usize), (&s_toks, 1usize)] { for w in toks { let tw = if tt.contains(w) { 2 } else if qt.contains(w) { 1 } else { 0 }; let d = df.get(w).copied().unwrap_or(n); if tw > 0 && d < n { sc += qw * tw * ((n * 100) / d + w.len().min(12) * 5); } } } (sc > 0).then_some((sc, *id)) }).max_by_key(|(sc, _)| *sc).map(|(_, id)| id)
}
pub fn select_reply_sync_target(open: &[Value], reply: &str) -> Option<(i64, bool)> {
    let tid = if open.len() == 1 { open[0]["id"].as_i64().filter(|&n| n > 0)? } else if open.len() > 1 { best_matching_task_id(open, "", reply)? } else { return None };
    let target = open.iter().find(|t| t["id"].as_i64() == Some(tid));
    let has = |k: &str| target.and_then(|t| t[k].as_str()).is_some_and(|s| !s.trim().is_empty());
    Some((tid, open.len() != 1 || has("outcome") || has("progress")))
}
pub fn remember_subagent_task(p: &Path, session: &str, ids: &[&str], tid: i64, name: &str) {
    let (ks, nm): (Vec<String>, String) = (ids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(String::from).collect(), name.trim().into());
    if !session.trim().is_empty() && tid > 0 && !ks.is_empty() { mutate(p, session, |s, now| { let Some(m) = s.entry("subagent_tasks").or_insert_with(|| json!({})).as_object_mut() else { return }; m.retain(|_, v| v["at"].as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= 86_400)); for k in ks { let (pn, ph) = (m.get(&k).and_then(|v| v["name"].as_str()).unwrap_or("").to_string(), m.get(&k).and_then(|v| v["hb_at"].as_u64()).unwrap_or(0)); m.insert(k, json!({"tid": tid, "name": if !nm.is_empty() { nm.as_str() } else { pn.as_str() }, "at": now, "hb_at": ph})); } if m.len() > 64 { let mut all: Vec<_> = m.iter().map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect(); all.sort_by_key(|(_, ts)| *ts); for (k, _) in all.into_iter().take(m.len() - 64) { m.remove(&k); } } }); }
}
pub fn subagent_task(p: &Path, session: &str, ids: &[&str]) -> Option<(i64, String)> { let m = (!session.trim().is_empty()).then(|| read_doc(p))?["sessions"][sid_key(session)]["subagent_tasks"].as_object()?.clone(); ids.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).find_map(|k| m.get(k).and_then(|v| v["tid"].as_i64().filter(|&n| n > 0).map(|tid| (tid, v["name"].as_str().unwrap_or("").into())))) }
pub fn resolve_subagent_task(p: &Path, session: &str, payload: &Value, tasks: &[Value]) -> Option<(i64, String)> {
    let (id, cid, nm) = (payload["id"].as_str().unwrap_or("").trim(), payload["call_id"].as_str().unwrap_or("").trim(), payload["name"].as_str().unwrap_or("").trim());
    if let Some((tid, prev)) = subagent_task(p, session, &[id, cid]) { remember_subagent_task(p, session, &[id, cid], tid, nm); return Some((tid, if !nm.is_empty() { nm.into() } else { prev })); }
    let tid = best_matching_task_id(tasks, nm, &format!("{}\n{}", payload["prompt"].as_str().unwrap_or(""), payload["summary"].as_str().unwrap_or(""))).or_else(|| tasks.first().and_then(|t| t["id"].as_i64()).filter(|&n| n > 0))?; remember_subagent_task(p, session, &[id, cid], tid, nm); Some((tid, nm.into()))
}
pub fn subagent_heartbeat_payload(p: &Path, parent_hint: &str, sub_id: &str, tname: &str, target: &str, cmd: &str, interval_secs: u64) -> Option<(i64, Value)> {
    touch_subagent_active(p, parent_hint, sub_id);
    let (sid, doc, now) = (sub_id.trim(), read_doc(p), now_secs()); if sid.is_empty() { return None; }
    let owner = (!parent_hint.trim().is_empty() && doc["sessions"][sid_key(parent_hint)]["subagent_tasks"].get(sid).is_some()).then(|| sid_key(parent_hint).to_string()).or_else(|| doc["sessions"].as_object()?.iter().find_map(|(k, v)| v["subagent_tasks"].get(sid).and_then(|e| e["tid"].as_i64().filter(|&n| n > 0)).map(|_| k.clone())))?;
    let e = doc["sessions"][&owner]["subagent_tasks"].get(sid)?; let (tid, nm, hb) = (e["tid"].as_i64().filter(|&n| n > 0)?, e["name"].as_str().unwrap_or("").to_string(), e["hb_at"].as_u64().unwrap_or(0)); if hb > 0 && now.saturating_sub(hb) < interval_secs { return None; }
    mutate(p, &owner, |s, ts| { subs_mut(s, ts).insert(sid.into(), json!(ts)); if let Some(m) = s.get_mut("subagent_tasks").and_then(Value::as_object_mut).and_then(|m| m.get_mut(sid)).and_then(Value::as_object_mut) { m.insert("hb_at".into(), json!(ts)); m.insert("at".into(), json!(ts)); } });
    let base = tname.rsplit("__").next().unwrap_or(tname).trim(); let sum = cap_chars(&if !cmd.trim().is_empty() { format!("Running: {}", cmd.trim().lines().next().unwrap_or("")) } else if !target.trim().is_empty() { format!("{} {}", if base.contains("edit") || base.contains("write") || base.contains("replace") { "Editing" } else { "Reading" }, target.trim().rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/")) } else if !base.is_empty() { format!("Running {base}") } else { "Working…".into() }, 120);
    Some((tid, json!({"id": sid, "name": nm, "status": "working", "heartbeat": true, "summary": sum})))
}
pub fn sync_subagents_list(p: &Path, session: &str, resp: &[&Value]) {
    if session.trim().is_empty() { return; }
    let mut raw = String::new();
    for v in resp {
        if let Some(s) = v.as_str() { raw = s.into(); break; }
        if let Some(s) = v["output"].as_str().or(v["text"].as_str()).or(v["content"].as_str()) { raw = s.into(); break; }
    }
    let Some(si) = raw.find('[') else { return; };
    let Some(ei) = raw.rfind(']') else { return; };
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(&raw[si..=ei]) else { return; };
    let (mut live, mut idle) = (Vec::<String>::new(), Vec::<String>::new());
    for item in arr {
        let Some(cid) = item["conversationId"].as_str().or(item["conversation_id"].as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != session) else { continue };
        match item["state"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
            "running" | "waiting_for_dependents" | "working" | "waiting" | "pending" => live.push(cid.into()),
            "idle" | "done" | "completed" | "error" | "failed" | "stopped" => idle.push(cid.into()),
            _ => {}
        }
    }
    if live.is_empty() && idle.is_empty() { return; }
    mutate(p, session, |s, now| {
        if !s.get("active_subagents").is_some_and(Value::is_object) { s.insert("active_subagents".into(), json!({})); }
        let empty = s.get_mut("active_subagents").and_then(Value::as_object_mut).is_none_or(|m| {
            prune_subs(m, now);
            for id in &idle { m.remove(id); }
            for id in &live { m.insert(id.clone(), json!(now)); }
            m.is_empty()
        });
        if !live.is_empty() { s.remove("stop_blocks"); } else if empty { s.remove("active_subagents"); }
    });
}
pub fn clear_active_subagents(p: &Path, session: &str) {
    if session.trim().is_empty() { return; }
    mutate(p, session, |s, _| { s.remove("active_subagents"); s.remove("waiting_bg_at"); s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); });
}
pub fn touch_subagent_active(p: &Path, parent: &str, sub_id: &str) {
    let (par, sid) = (parent.trim(), sub_id.trim());
    if par.is_empty() || sid.is_empty() || par == sid { return; }
    if read_doc(p)["sessions"][sid_key(par)]["active_subagents"].get(sid).and_then(Value::as_u64).is_some_and(|t| now_secs().saturating_sub(t) >= 60) {
        mutate(p, par, |s, now| { subs_mut(s, now).insert(sid.into(), json!(now)); });
    }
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
        if empty { s.remove("active_subagents"); s.remove("waiting_bg_at"); s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); }
    });
}
pub fn active_pinned_task_ids(p: &Path, session: &str) -> std::collections::HashSet<i64> {
    let (now, doc) = (now_secs(), read_doc(p));
    let s = &doc["sessions"][sid_key(session)];
    let (Some(act), Some(tm)) = ((!session.trim().is_empty()).then(|| s["active_subagents"].as_object()).flatten(), s["subagent_tasks"].as_object()) else { return Default::default(); };
    act.iter().filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL)).filter_map(|(k, _)| tm.get(k).and_then(|e| e["tid"].as_i64()).filter(|&n| n > 0)).collect()
}
pub fn active_subagent_count(p: &Path, session: &str) -> usize {
    let now = now_secs();
    if session.trim().is_empty() { 0 } else { read_doc(p)["sessions"][sid_key(session)]["active_subagents"].as_object().into_iter().flatten().filter(|(_, v)| v.as_u64().is_some_and(|t| t > 0 && now.saturating_sub(t) <= SUBAGENT_TTL)).count() }
}
pub fn mark_waiting_bg(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, now| { s.insert("waiting_bg_at".into(), json!(now)); s.remove("stop_blocks"); }); } }
fn has_waiting_bg_timer(p: &Path, session: &str) -> bool { !session.trim().is_empty() && read_doc(p)["sessions"][sid_key(session)]["waiting_bg_at"].as_u64().is_some_and(|t| t > 0 && now_secs().saturating_sub(t) <= SUBAGENT_TTL) }
pub fn invalidate_cache(p: &Path, key: &str) { let mut doc = read_doc(p); if doc["cache"].as_object_mut().and_then(|m| m.remove(key)).is_some() { if let Ok(jb) = serde_json::to_vec(&doc) { write_atomic(p, &jb); } } }
pub fn clear_stop_blocks(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.remove("stop_blocks"); }); } }
pub fn clear_parallel_nudge(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs"); }); } }
pub fn record_touched(p: &Path, session: &str, files: &[(String, isize)]) {
    if session.trim().is_empty() { return; }
    let ps: Vec<String> = files.iter().map(|(f, _)| super::canonical_folder(f)).filter(|s| !s.is_empty()).collect();
    if !ps.is_empty() { mutate(p, session, |s, _| { let mut cur = str_list(s.get("touched").unwrap_or(&Value::Null)); for f in ps { if !cur.contains(&f) { cur.push(f); } } if cur.len() > 128 { cur.drain(0..cur.len() - 128); } s.insert("touched".into(), json!(cur)); }); }
}
pub fn touched_files(p: &Path, session: &str) -> Vec<String> { if session.trim().is_empty() { vec![] } else { str_list(&read_doc(p)["sessions"][sid_key(session)]["touched"]) } }
pub(super) fn normalize_path_prefix(raw: &str) -> String {
    let clean = super::canonical_folder(raw);
    if clean.is_empty() { return String::new(); }
    let mut cur = PathBuf::from(&clean);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !cur.exists() && std::fs::symlink_metadata(&cur).is_err() {
        let Some(name) = cur.file_name() else { break };
        tail.push(name.to_os_string());
        if !cur.pop() { break; }
    }
    let mut base = std::fs::canonicalize(&cur).unwrap_or(cur);
    for part in tail.into_iter().rev() { base.push(part); }
    super::canonical_folder(&base.to_string_lossy())
}
fn unique_sessions<'a>(sessions: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for s in sessions {
        let t = s.trim();
        if !t.is_empty() && !out.contains(&t) { out.push(t); }
    }
    out
}
pub fn record_created(p: &Path, sessions: &[&str], paths: &[String]) {
    let sids = unique_sessions(sessions);
    let ps: Vec<String> = paths.iter().map(|f| normalize_path_prefix(f)).filter(|s| !s.is_empty()).collect();
    if sids.is_empty() || ps.is_empty() { return; }
    for sid in sids {
        mutate(p, sid, |s, _| {
            let mut cur = str_list(s.get("created").unwrap_or(&Value::Null));
            for f in &ps { if !cur.contains(f) { cur.push(f.clone()); } }
            if cur.len() > 256 { cur.drain(0..cur.len() - 256); }
            s.insert("created".into(), json!(cur));
        });
    }
}
pub fn is_session_created(p: &Path, sessions: &[&str], target: &str) -> bool {
    let norm = normalize_path_prefix(target);
    if norm.is_empty() { return false; }
    let sids = unique_sessions(sessions);
    if sids.is_empty() { return false; }
    let doc = read_doc(p);
    sids.iter().any(|sid| {
        str_list(&doc["sessions"][sid_key(sid)]["created"]).iter().any(|c| {
            norm == *c || norm.strip_prefix(c.as_str()).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        })
    })
}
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
    let head = std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !head.is_empty() { let h = head.clone(); mutate(p, session, |s, _| { s.insert(key, json!(h)); }); }
    head
}
pub fn advance_base_head_if_clean(p: &Path, folder: &str, session: &str) {
    if folder.is_empty() || session.trim().is_empty() || !Path::new(folder).is_dir() || !Path::new(folder).ancestors().any(|a| a.join(".git").exists()) || hive_protocol::rules::git_merge_in_progress(folder) { return; }
    let clean = std::process::Command::new("git").args(["-C", folder, "status", "--porcelain"]).output().ok().is_some_and(|st| st.status.success() && String::from_utf8_lossy(&st.stdout).trim().is_empty());
    let Some(head) = clean.then(|| std::process::Command::new("git").args(["-C", folder, "rev-parse", "HEAD"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())).flatten().filter(|h| !h.is_empty()) else { return };
    let key = format!("bh:{}", super::canonical_folder(folder));
    if read_doc(p)["sessions"][sid_key(session)][&key].as_str().map(str::trim) != Some(head.as_str()) { mutate(p, session, |s, _| { s.insert(key, json!(head)); s.remove("touched"); s.remove("created"); }); }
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
fn task_footprints(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let arr: Vec<&str> = v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).or_else(|| v.as_str().map(|s| vec![s])).unwrap_or_default();
    for raw in arr {
        let t = raw.trim();
        let n = if t.is_empty() { continue } else if t == "." || t == "./" { ".".into() } else { hive_protocol::normalize_rel_path(t).to_ascii_lowercase().trim_start_matches("./").trim_end_matches('/').to_string() };
        if !n.is_empty() && !out.contains(&n) { out.push(n); }
    }
    out
}
/// Groups actionable tasks with overlapping `writes`/`reads` (or `files`) into connected workstreams.
pub fn independent_workstream_count(tasks: &[Value]) -> usize {
    let fps: Vec<(Vec<String>, Vec<String>)> = tasks.iter()
        .filter(|t| is_actionable_agent_task(t) && (t["id"].as_i64().unwrap_or(0) > 0 || !t["title"].as_str().unwrap_or("").trim().is_empty()))
        .map(|t| { let mut w = task_footprints(&t["writes"]); w.extend(task_footprints(&t["files"])); (w, task_footprints(&t["reads"])) })
        .collect();
    let n = fps.len(); if n < 2 { return n; }
    let ov = |a: usize, b: usize| fps[a].0.iter().any(|x| fps[b].0.iter().chain(&fps[b].1).any(|y| hive_protocol::rules::verifiers::footprints_overlap(x, y))) || fps[b].0.iter().any(|x| fps[a].1.iter().any(|y| hive_protocol::rules::verifiers::footprints_overlap(x, y)));
    let (mut vis, mut count) = (vec![false; n], 0usize);
    for i in 0..n {
        if vis[i] { continue; }
        count += 1; vis[i] = true; let mut st = vec![i];
        while let Some(u) = st.pop() { for (v, seen) in vis.iter_mut().enumerate() { if !*seen && ov(u, v) { *seen = true; st.push(v); } } }
    }
    count
}
pub fn open_task_lines(rows: &[Value]) -> String {
    rows.iter().map(|t| {
        let bl: Vec<String> = t["blocked_by"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|d| format!("#{d}")).collect();
        let suf = if bl.is_empty() { String::new() } else { format!(" (waiting on {})", bl.join(", ")) };
        format!("- [ ] #{} [{}] {}{}", t["id"], t["status"].as_str().unwrap_or("open"), t["title"].as_str().unwrap_or("").trim().replace('\n', " ").chars().take(220).collect::<String>(), suf)
    }).collect::<Vec<_>>().join("\n")
}
fn tasks_sig(indep: &[(i64, String)]) -> String { let mut p: Vec<String> = indep.iter().map(|(id, t)| if *id > 0 { format!("{id}") } else { t.clone() }).collect(); p.sort(); format!("{:016x}", fnv1a(&p.join(","))) }
pub fn parallel_subagent_gate(p: &Path, session: &str, tool: &str, tasks: &[Value]) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let active_bg = active_subagent_count(p, session);
    if active_bg == 0 && has_waiting_bg_timer(p, session) { return None; }
    let (indep, workstreams) = (independent_open_tasks(tasks), independent_workstream_count(tasks));
    if workstreams < 2 || active_bg >= 2 || active_bg >= workstreams { return None; }
    let sig = tasks_sig(&indep);
    if read_doc(p)["sessions"][sid_key(session)]["parallel_nudged_sig"].as_str() == Some(sig.as_str()) { return None; }
    mutate(p, session, |s, _| { s.insert("parallel_nudged_sig".into(), json!(sig)); });
    let pinned = active_pinned_task_ids(p, session);
    let shown: Vec<&(i64, String)> = { let u: Vec<_> = indep.iter().filter(|(id, _)| *id <= 0 || !pinned.contains(id)).collect(); if u.is_empty() { indep.iter().collect() } else { u } };
    let list = shown.iter().take(4).map(|(id, t)| if *id > 0 { format!("#{id} {t}") } else { t.clone() }).collect::<Vec<_>>().join("; ");
    let bg = if active_bg == 0 { "zero active subagents running".into() } else { format!("only {active_bg} active subagent(s) running") };
    let scope = if workstreams == indep.len() { format!("{workstreams} independent open tasks") } else { format!("{workstreams} independent workstreams ({} tasks)", indep.len()) };
    Some(format!("Parallel subagent gate: {scope} are queued with {bg} ({list}). Launch parallel subagents right now via `invoke_subagent` (one per independent task/workstream) instead of serializing them in one thread — or retry `{tool}` only if these tasks share files/state and must run sequentially."))
}
fn split_ro_shell_segments(cmd: &str) -> Option<Vec<Vec<String>>> {
    let joined = cmd.replace("\\\r\n", " ").replace("\\\n", " ");
    let (mut segs, mut cur, mut tok, mut q) = (Vec::new(), Vec::new(), String::new(), None::<char>);
    let mut cs = joined.chars().peekable();
    while let Some(c) = cs.next() {
        if let Some(qc) = q {
            if qc == '"' && (c == '`' || (c == '$' && cs.peek() == Some(&'('))) { return None; }
            if c == '\\' && qc == '"' { if let Some(n) = cs.next() { tok.push(n); } } else if c == qc { q = None; } else { tok.push(c); }
            continue;
        }
        match c {
            '\'' | '"' => q = Some(c),
            '`' => return None,
            '$' if cs.peek() == Some(&'(') => return None,
            '<' if cs.peek() == Some(&'<') => { cs.next(); if cs.peek() != Some(&'<') { return None; } tok.push_str("<<<"); }
            '\\' => if let Some(n) = cs.next() { tok.push(n); },
            '#' if tok.is_empty() => while cs.next().is_some_and(|n| n != '\n') {},
            ';' | '\n' | '&' | '|' => {
                if !tok.is_empty() { cur.push(std::mem::take(&mut tok)); }
                if matches!(c, '&' | '|') && cs.peek() == Some(&c) { cs.next(); } else if c == '&' { return None; }
                if !cur.is_empty() { segs.push(std::mem::take(&mut cur)); }
            }
            x if x.is_whitespace() => if !tok.is_empty() { cur.push(std::mem::take(&mut tok)); },
            _ => tok.push(c),
        }
    }
    if q.is_some() { return None; }
    if !tok.is_empty() { cur.push(tok); }
    if !cur.is_empty() { segs.push(cur); }
    Some(segs)
}
fn is_ro_python_snippet(code: &str) -> bool {
    let low = code.to_ascii_lowercase();
    if low.trim().is_empty() || [".write(", ".writelines(", ".unlink(", ".rmdir(", ".mkdir(", ".makedirs(", ".rename(", ".replace(", ".symlink_to(", ".chmod(", ".chown(", ".touch(", ".truncate(", ".dump(", ".to_csv(", ".to_parquet(", "shutil.", "os.remove", "os.unlink", "os.rmdir", "os.rename", "os.replace", "os.system", "os.popen", "os.exec", "os.spawn", "os.mkdir", "os.makedirs", "subprocess.", "pty.", "requests.post", "requests.put", "requests.delete", "requests.patch", "write_text(", "write_bytes(", "namedtemporaryfile", "mkstemp"].iter().any(|m| low.contains(m)) { return false; }
    if low.contains("sqlite3") && ["insert ", "update ", "delete ", "drop ", "alter ", "create ", "replace "].iter().any(|k| low.contains(k)) { return false; }
    let mut pos = 0;
    while let Some(rel) = low[pos..].find("open(") {
        let call = low[pos + rel + 5..].split(')').next().unwrap_or("");
        if ["'w", "\"w", "'a", "\"a", "'x", "\"x", "+'", "+\"", "mode='w", "mode=\"w", "mode='a", "mode=\"a", "mode='x", "mode=\"x"].iter().any(|m| call.contains(m)) { return false; }
        pos += rel + 5;
    }
    true
}
/// Returns true when every chained/piped segment in `cmd` is a pure read-only inspection command.
pub fn is_read_only_shell_cmd(cmd: &str) -> bool {
    let Some(segs) = split_ro_shell_segments(cmd).filter(|s| !s.is_empty()) else { return false };
    for seg in segs {
        let (mut clean, mut i) = (Vec::new(), 0usize);
        while i < seg.len() {
            let t = seg[i].as_str();
            if matches!(t, "2>&1" | "1>&2" | ">&2" | ">/dev/null" | "1>/dev/null" | "2>/dev/null" | "&>/dev/null" | ">>/dev/null" | "2>>/dev/null") { i += 1; continue; }
            if matches!(t, ">" | ">>" | "1>" | "1>>" | "2>" | "2>>" | "&>" | "&>>") { if seg.get(i + 1).map(String::as_str) == Some("/dev/null") { i += 2; continue; } return false; }
            if t.starts_with('>') || t.starts_with("1>") || t.starts_with("2>") || t.starts_with("&>") { return false; }
            clean.push(seg[i].clone()); i += 1;
        }
        let mut idx = 0usize;
        while idx < clean.len() {
            let tok = clean[idx].as_str();
            if tok.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) { idx += 1; continue; }
            if matches!(tok.to_ascii_lowercase().as_str(), "env" | "command" | "time" | "nice" | "nohup") { idx += 1; while idx < clean.len() && clean[idx].starts_with('-') { idx += 1; } continue; }
            break;
        }
        let Some(head) = clean.get(idx) else { continue };
        let (base, rest) = (head.rsplit('/').next().unwrap_or(head).to_ascii_lowercase(), &clean[idx + 1..]);
        let ok = match base.as_str() {
            "echo" | "printf" | "true" | "false" | "pwd" | "cd" | "ls" | "ll" | "la" | "dir" | "tree" | "stat" | "file" | "readlink" | "realpath" | "basename" | "dirname" | "which" | "whereis" | "type" | "whoami" | "id" | "uname" | "hostname" | "date" | "env" | "printenv" | "cat" | "head" | "tail" | "less" | "more" | "bat" | "nl" | "tac" | "rev" | "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "wc" | "uniq" | "cut" | "tr" | "diff" | "cmp" | "comm" | "du" | "df" | "ps" | "pgrep" | "lsof" | "uptime" | "free" | "vm_stat" | "sw_vers" | "shasum" | "sha256sum" | "md5" | "md5sum" | "cksum" | "jq" => true,
            "sort" => !rest.iter().any(|a| a == "-o" || a.starts_with("--output")),
            "sysctl" => !rest.iter().any(|a| a.starts_with("-w")),
            "sed" => !rest.iter().any(|a| a.starts_with("-i") || a.starts_with("--in-place")),
            "awk" => !rest.iter().any(|a| { let l = a.to_ascii_lowercase(); l.contains("system(") || l.contains('>') }),
            "find" => !rest.iter().any(|a| matches!(a.to_ascii_lowercase().as_str(), "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fls" | "-fprint" | "-fprintf")),
            "codesign" => rest.iter().any(|a| matches!(a.as_str(), "-d" | "-dv" | "-v" | "--verify" | "--display")) && !rest.iter().any(|a| matches!(a.as_str(), "-s" | "--sign" | "--remove-signature")),
            "sqlite3" => rest.iter().any(|a| a == "-readonly") || rest.iter().filter(|a| !a.starts_with('-')).nth(1).is_some_and(|q| ["select", "pragma", "explain", ".schema", ".tables", ".dump"].iter().any(|p| q.trim_start().to_ascii_lowercase().starts_with(p))),
            "git" => {
                let mut j = 0;
                while j < rest.len() { let a = rest[j].as_str(); if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { j += 2; } else if a.starts_with('-') { j += 1; } else { break; } }
                let (sub, args) = (rest.get(j).map(|s| s.to_ascii_lowercase()).unwrap_or_default(), rest.get(j + 1..).unwrap_or(&[]));
                match sub.as_str() {
                    "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "ls-tree" | "cat-file" | "blame" | "annotate" | "describe" | "shortlog" | "grep" | "fetch" | "for-each-ref" | "show-ref" | "name-rev" | "merge-base" | "check-ignore" | "count-objects" | "verify-commit" | "verify-tag" => true,
                    "branch" => !args.iter().any(|a| matches!(a.as_str(), "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "--delete" | "--move" | "--copy" | "--set-upstream-to" | "--unset-upstream" | "--edit-description") || !a.starts_with('-')),
                    "tag" => args.is_empty() || args.iter().any(|a| matches!(a.as_str(), "-l" | "--list")),
                    "remote" => args.first().is_none_or(|a| matches!(a.as_str(), "-v" | "--verbose" | "show")),
                    "stash" => args.first().is_some_and(|a| matches!(a.as_str(), "list" | "show")),
                    "config" => args.iter().any(|a| matches!(a.as_str(), "-l" | "--list" | "--get" | "--get-all")),
                    "reflog" => args.first().is_none_or(|a| a == "show" || a.starts_with('-')),
                    _ => false,
                }
            }
            "gh" => {
                let subs: Vec<&str> = rest.iter().map(String::as_str).filter(|a| !a.starts_with('-')).take(2).collect();
                match (subs.first().copied().unwrap_or(""), subs.get(1).copied().unwrap_or("")) {
                    ("run", "list" | "view" | "watch") | ("pr", "list" | "view" | "status" | "diff" | "checks") | ("issue", "list" | "view" | "status") | ("repo", "view" | "list") | ("release", "list" | "view") | ("workflow", "list" | "view") | ("auth", "status") | ("status" | "search", _) => true,
                    ("api", _) => !rest.iter().enumerate().any(|(k, a)| matches!(a.as_str(), "-f" | "-F" | "--field" | "--raw-field" | "--input") || (matches!(a.as_str(), "-X" | "--method") && rest.get(k + 1).is_some_and(|m| !m.eq_ignore_ascii_case("GET"))) || a.strip_prefix("--method=").is_some_and(|m| !m.eq_ignore_ascii_case("GET"))),
                    _ => false,
                }
            }
            "python" | "python3" => rest == ["--version"] || rest == ["-V"] || (rest.len() >= 2 && rest[0] == "-m" && rest[1] == "json.tool") || rest.iter().position(|a| a == "-c").is_some_and(|ci| rest[..ci].iter().all(|a| a.starts_with('-')) && rest.get(ci + 1).is_some_and(|c| is_ro_python_snippet(c))),
            _ => false,
        };
        if !ok { return false; }
    }
    true
}
pub fn uncovered_working_warning(p: &Path, session: &str, tasks: &[Value], prompt: &str) -> Option<String> {
    if session.trim().is_empty() { return None; }
    let pinned = active_pinned_task_ids(p, session);
    let uncovered: Vec<String> = tasks.iter()
        .filter(|t| t["status"].as_str() == Some("working") && t["assignee"].as_str() != Some("owner") && t["blocked_by"].as_array().is_none_or(|b| b.is_empty()))
        .filter(|t| !t["quote"].as_str().is_some_and(|q| quote_matches(q, prompt)))
        .filter_map(|t| {
            let id = t["id"].as_i64().filter(|&n| n > 0 && !pinned.contains(&n))?;
            let title = cap_chars(&t["title"].as_str().unwrap_or("").trim().replace('\n', " "), 70);
            Some(if title.is_empty() { format!("#{id}") } else { format!("#{id} {title}") })
        })
        .take(4).collect();
    (!uncovered.is_empty()).then(|| format!("Existing `working` task(s) with no active subagent ({}): do NOT abandon them when switching to this new prompt — spawn parallel subagents for independent tracks or pause/finish them via `end_tasks`.", uncovered.join(", ")))
}
fn wait_inbox_bin_for(mac_bundle: Option<&Path>, exe: Option<&Path>) -> String {
    let pick = mac_bundle.filter(|p| p.is_file()).or_else(|| exe.filter(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("hive")))).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "hive".into());
    if pick.contains(' ') { format!("'{pick}'") } else { pick }
}
pub fn resolved_hive_bin() -> String {
    let mac = cfg!(target_os = "macos").then(|| Path::new("/Applications/Hive.app/Contents/MacOS/hive"));
    let exe = std::env::current_exe().ok();
    wait_inbox_bin_for(mac, exe.as_deref())
}
pub fn is_hive_wait_inbox_cmd(cmd: Option<&str>) -> bool {
    cmd.is_some_and(|c| c.contains("wait-inbox"))
}
pub fn strip_session_id(raw: &str) -> String {
    let s = raw.trim(); s.split_once(':').map(|(_, r)| r).unwrap_or(s).trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(96).collect()
}
pub fn set_session_alias(p: &Path, runtime_id: &str, target_session: &str) {
    let (rt, tgt) = (strip_session_id(runtime_id), strip_session_id(target_session));
    if rt.is_empty() || tgt.is_empty() || rt == tgt { return; }
    mutate(p, &rt, |s, _| { s.insert("session_alias".into(), json!(tgt)); });
    mutate(p, &tgt, |s, _| { let mut cur = str_list(s.get("runtime_aliases").unwrap_or(&Value::Null)); cur.retain(|x| x != &rt); cur.push(rt.clone()); if cur.len() > 8 { cur.drain(0..cur.len() - 8); } s.insert("runtime_aliases".into(), json!(cur)); });
}
pub fn session_alias(p: &Path, runtime_id: &str) -> Option<String> {
    let rt = strip_session_id(runtime_id);
    (!rt.is_empty()).then(|| read_doc(p)["sessions"][&rt]["session_alias"].as_str().map(strip_session_id)).flatten().filter(|t| !t.is_empty() && t != &rt)
}
pub fn session_runtime_aliases(p: &Path, session: &str) -> Vec<String> {
    let sid = strip_session_id(session); if sid.is_empty() { return Vec::new(); }
    let (doc, mut out) = (read_doc(p), vec![sid.clone()]);
    let e = &doc["sessions"][&sid];
    for a in str_list(&e["runtime_aliases"]).into_iter().chain(e["session_alias"].as_str().map(String::from)) { let c = strip_session_id(&a); if !c.is_empty() && !out.contains(&c) { out.push(c); } }
    for (k, v) in doc["sessions"].as_object().into_iter().flatten() { if v["session_alias"].as_str().map(strip_session_id).as_deref() == Some(sid.as_str()) && !out.contains(k) { out.push(k.clone()); } }
    out
}
pub fn extract_continuation_session(prompt: &str) -> Option<String> {
    prompt.contains("[Hive Seamless Continuation]").then(|| ["Continuing Hive session \"", "session=\""].into_iter().find_map(|pat| prompt.split(pat).nth(1).map(|r| strip_session_id(r.split('"').next().unwrap_or(""))).filter(|s| s.len() >= 4))).flatten()
}
pub fn detect_continuation_alias(e: &Value, base_tool: &str, cmd: Option<&str>) -> Option<String> {
    if let Some(p) = e["lastUserInput"].as_str().or(e["prompt"].as_str()).or(e["userPrompt"].as_str()).and_then(extract_continuation_session) { return Some(p); }
    if matches!(base_tool, "add_tasks" | "end_tasks" | "start_tasks" | "task_status" | "ask_owner" | "ui" | "handoff" | "get_rules" | "add_rule" | "tasks_panel_action") {
        for r in [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"]] { for o in [r, &r["Arguments"], &r["arguments"]] { if let Some(sid) = o["session"].as_str().map(strip_session_id).filter(|s| s.len() >= 4) { return Some(sid); } } }
    }
    let mut after = cmd.filter(|c| c.contains("wait-inbox"))?.split("wait-inbox").nth(1)?.split_whitespace();
    while let Some(tok) = after.next() {
        if tok == "--timeout" { let _ = after.next(); continue; }
        if !tok.starts_with('-') && !tok.chars().all(|c| c.is_ascii_digit()) { let sid = strip_session_id(tok.trim_matches(|c| matches!(c, '"' | '\'' | ';' | '&' | '|'))); if sid.len() >= 4 { return Some(sid); } }
    }
    None
}
pub fn detect_runtime_kind(agy: bool, raw_sid: &str, has_env_override: bool, home: Option<&Path>) -> &'static str {
    if !agy { return if has_env_override { "cli" } else { "harness" }; }
    let sid = strip_session_id(raw_sid);
    if let Some(h) = home.filter(|_| !sid.is_empty()) {
        if h.join(".gemini/antigravity/brain").join(&sid).is_dir() { return "desktop"; }
        if has_env_override || h.join(".gemini/antigravity-cli/brain").join(&sid).is_dir() { return "cli"; }
    }
    if has_env_override { "cli" } else { "desktop" }
}
pub fn format_wait_inbox_cmd(bin: &str, raw_sid: &str, session: &str) -> String {
    let (rt, sid) = (raw_sid.trim(), session.trim());
    if !rt.is_empty() && rt != sid { format!("{bin} wait-inbox {rt} {sid} --timeout 1200") } else { format!("{bin} wait-inbox {sid} --timeout 1200") }
}
pub fn wait_inbox_watcher_alive(p: &Path, session: &str) -> bool {
    let Some(dir) = p.parent() else { return false; };
    session_runtime_aliases(p, session).into_iter().any(|id| {
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
        let Some(pid) = (!safe.is_empty()).then(|| std::fs::read_to_string(dir.join(format!("wait-inbox-{safe}.pid"))).ok()).flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) else { return false; };
        #[cfg(unix)] { std::process::Command::new("kill").args(["-0", &pid]).status().is_ok_and(|s| s.success()) }
        #[cfg(not(unix))] { true }
    })
}
#[cfg(test)]
pub fn desktop_wait_inbox_stop_nudge_at(p: &Path, brain_dir: &Path, session: &str, tasks: &[Value]) -> Option<String> { desktop_wait_inbox_stop_nudge_for_at(p, brain_dir, session, session, tasks) }
pub fn desktop_wait_inbox_stop_nudge_for_at(p: &Path, brain_dir: &Path, raw_sid: &str, session: &str, tasks: &[Value]) -> Option<String> {
    let (rt, sid) = (raw_sid.trim(), session.trim());
    if sid.is_empty() || is_ownership_transferred(p, sid) || (!rt.is_empty() && is_ownership_transferred(p, rt)) || !(brain_dir.join(sid).is_dir() || (!rt.is_empty() && brain_dir.join(rt).is_dir())) || wait_inbox_watcher_alive(p, sid) || (!rt.is_empty() && wait_inbox_watcher_alive(p, rt)) { return None; }
    if !tasks.iter().any(|t| matches!(t["status"].as_str().unwrap_or(""), "open" | "working" | "needs" | "waiting_on")) || now_secs().saturating_sub(read_doc(p)["sessions"][sid_key(sid)]["wait_inbox_nudged_at"].as_u64().unwrap_or(0)) <= 120 { return None; }
    mutate(p, sid, |s, now| { s.insert("wait_inbox_nudged_at".into(), json!(now)); });
    Some(format!("Before pausing with open/waiting Hive tasks, start a zero-CPU background inbox watcher via `run_command(CommandLine=\"{}\", WaitMsBeforeAsync=500, NotificationTimeoutSeconds=1200)` so Hive messages and approvals wake Antigravity Desktop in <250ms across Spaces.", format_wait_inbox_cmd(&resolved_hive_bin(), rt, sid)))
}
pub fn desktop_wait_inbox_stop_nudge_for(p: &Path, raw_sid: &str, session: &str, tasks: &[Value]) -> Option<String> {
    desktop_wait_inbox_stop_nudge_for_at(p, &std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".gemini/antigravity/brain"))?, raw_sid, session, tasks)
}
pub enum StopDecision { Allow { mark_idle: bool, skip_checks: bool }, Block(String) }
#[cfg(test)]
pub fn evaluate_stop_gate(p: &Path, session: &str, open_ok: bool, tasks: &[Value], pending_untracked: Option<&str>, done_invariant: &str) -> StopDecision { evaluate_stop_gate_for(p, session, session, open_ok, tasks, pending_untracked, done_invariant) }
pub fn evaluate_stop_gate_for(p: &Path, raw_sid: &str, session: &str, open_ok: bool, tasks: &[Value], pending_untracked: Option<&str>, done_invariant: &str) -> StopDecision {
    if is_ownership_transferred(p, session) || (!raw_sid.is_empty() && is_ownership_transferred(p, raw_sid)) { return StopDecision::Allow { mark_idle: false, skip_checks: true }; }
    if has_flag(p, session, "paused_needs") { set_flag_val(p, session, "paused_needs", false); return StopDecision::Allow { mark_idle: true, skip_checks: true }; }
    let agent_open = if open_ok { actionable_open_tasks(tasks) } else { Vec::new() };
    let (indep, workstreams, list) = (independent_open_tasks(&agent_open), independent_workstream_count(&agent_open), if open_ok { open_task_lines(&agent_open) } else { offline_open(p, session) });
    if list.is_empty() && pending_untracked.is_none() { clear_stop_blocks(p, session); return StopDecision::Allow { mark_idle: true, skip_checks: false }; }
    if pending_untracked.is_none() {
        let active_bg = active_subagent_count(p, session);
        if active_bg > 0 || has_waiting_bg_timer(p, session) {
            if has_waiting_bg_timer(p, session) { return StopDecision::Allow { mark_idle: false, skip_checks: true }; }
            if open_ok && workstreams >= 2 && active_bg < workstreams.min(3) {
                let bg_sig = tasks_sig(&indep);
                if read_doc(p)["sessions"][sid_key(session)]["bg_parallel_sig"].as_str() != Some(bg_sig.as_str()) {
                    mutate(p, session, |s, _| { s.insert("bg_parallel_sig".into(), json!(bg_sig)); });
                    return StopDecision::Block(format!("Parallel execution check: only {active_bg} active subagent(s) running while {workstreams} independent actionable tasks remain:\n{list}\nLaunch parallel subagents right now via `invoke_subagent` for any remaining independent tasks (disjoint files/scopes) instead of serializing them; stop again only if the running subagent(s) already cover every remaining task."));
                }
            }
            if !session.trim().is_empty() && workstreams.min(3) <= active_bg && !wait_inbox_watcher_alive(p, session) && !wait_inbox_watcher_alive(p, raw_sid) && now_secs().saturating_sub(read_doc(p)["sessions"][sid_key(session)]["wait_inbox_nudged_at"].as_u64().unwrap_or(0)) > 120 {
                mutate(p, session, |s, now| { s.insert("wait_inbox_nudged_at".into(), json!(now)); });
                let cmd = format_wait_inbox_cmd(&resolved_hive_bin(), raw_sid, session);
                return StopDecision::Block(format!("Before parking to wait on {active_bg} background subagent(s), start a zero-CPU background inbox watcher via `run_command(CommandLine=\"{cmd}\", WaitMsBeforeAsync=500, NotificationTimeoutSeconds=1200)` so any new owner message wakes you in <1s to delegate immediately."));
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
    let mut parts: Vec<String> = Vec::new();
    if attempt >= 2 { parts.push("SECOND STOP ATTEMPT BLOCKED — actionable unfinished tasks are STILL open with zero active subagents running. Do NOT output a text-only reply; immediately call `invoke_subagent` / work tools / `end_tasks` in this turn.".into()); }
    if let Some(preview) = pending_untracked { parts.push(format!("Hive task tracker: you haven't recorded the owner's latest prompt via `add_tasks` yet (\"{preview}\"). Record it with `add_tasks` immediately.")); }
    if !list.is_empty() {
        let par = if workstreams >= 2 { format!("\nPARALLEL SUBAGENT COMMAND: {workstreams} independent actionable tasks remain with zero active subagents — immediately launch parallel subagents via `invoke_subagent` RIGHT NOW (one per independent task/workstream on disjoint files/scopes) instead of stopping or working sequentially.") } else { String::new() };
        parts.push(format!("Unfinished Hive Tasks remain for this session:\n{list}{par}\nClose EVERY already-completed task immediately via `end_tasks(task=ID, done=true, outcome=...)` (or batch `end_tasks(tasks=[{{task, done:true, outcome}}, ...])`), finish remaining work, or pause cleanly via `end_tasks(task=ID, done=false, why=..., need=...)`. {done_invariant}"));
    }
    StopDecision::Block(parts.join("\n\n"))
}
pub fn live_inbox_steer_header<S: AsRef<str>>(msgs: &[S]) -> Option<&'static str> {
    if msgs.iter().any(|t| t.as_ref().starts_with("From owner")) { Some("Live message from the owner via Hive Desktop") }
    else if msgs.iter().any(|t| t.as_ref().starts_with("From ")) { Some("Live Hive A2A message") }
    else { None }
}

pub fn extract_substantive_inbox_prompt(raw: &str) -> Option<String> {
    let mut body = ["From owner", "Message from owner"].into_iter().find_map(|p| {
        let r = raw.trim().strip_prefix(p)?.trim_start();
        if let Some(m) = r.strip_prefix(':') { return Some(m.trim()); }
        let d_rest = r.strip_prefix("about task #")?;
        let d = d_rest.bytes().take_while(u8::is_ascii_digit).count();
        (d > 0).then(|| d_rest[d..].trim_start().strip_prefix(':').map(str::trim)).flatten()
    }).or_else(|| raw.trim().strip_prefix("Owner follow-up:").map(str::trim))?;
    while let Some(rest) = body.trim_start().strip_prefix("> Follow up on ").or_else(|| body.trim_start().strip_prefix(">Follow up on ")) {
        let end = rest.find('\n');
        let first = end.map_or(rest, |i| &rest[..i]).trim_start();
        if let Some(a) = first.strip_prefix('“').and_then(|s| s.split_once('”').map(|(_, r)| r)).or_else(|| first.strip_prefix('"').and_then(|s| s.split_once('"').map(|(_, r)| r))).map(str::trim).filter(|s| !s.is_empty()) {
            body = rest[a.as_ptr() as usize - rest.as_ptr() as usize..].trim_start(); break;
        }
        body = end.map_or("", |i| &rest[i + 1..]);
    }
    if let Some(after) = body.strip_prefix("Clarification selected:").map(str::trim) {
        body = after.split_once("\nAdditional owner note:").map(|(_, r)| r).or_else(|| after.strip_prefix("Additional owner note:")).map(str::trim).filter(|s| !s.is_empty()).or_else(|| after.contains('?').then_some(after))?;
    }
    if body.is_empty() || is_system_only_prompt(body) || ["Approved & running ", "Owner APPROVED approval ", "Owner DENIED approval ", "Owner IGNORED approval ", "Owner COMPLETED "].iter().any(|p| body.starts_with(p)) { return None; }
    let clean = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_q = clean.contains('?') && clean.split(|c: char| !c.is_alphanumeric()).any(|w| w.chars().count() >= 2);
    let is_ack = matches!(clean.to_ascii_lowercase().trim_end_matches(['.', '!']).trim(),
        "ok" | "okay" | "thanks" | "thank you" | "got it" | "sounds good" | "looks good" | "lgtm" | "go ahead" | "yes please" | "no thanks");
    if is_ack || (!is_q && clean.split_whitespace().count() < 2) { return None; }
    Some(cap_chars(&clean, 800))
}
pub fn track_inbox_owner_prompts<S: AsRef<str>>(p: &Path, session: &str, msgs: &[S]) {
    for raw in msgs { if let Some(prompt) = extract_substantive_inbox_prompt(raw.as_ref()) { set_pending_prompt(p, session, &prompt); } }
}

fn remote_hive_file_name(raw_path: &str) -> Option<String> {
    let p = raw_path.trim().trim_end_matches([')', ']', ',', ';', '"', '\'', '`']);
    let name = p.strip_prefix("/var/lib/hive/files/").or_else(|| p.strip_prefix("/api/files/"))?.trim();
    (!name.is_empty() && !name.contains('/') && !name.contains('\\') && !name.contains("..")).then(|| name.into())
}
fn extract_remote_attachment_paths(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some(pos) = t.find("/var/lib/hive/files/").or_else(|| t.find("/api/files/")) else { continue };
        let cand = t[pos..].split(['`', ')', ']', '"', '\'']).next().unwrap_or("").trim();
        if let Some(name) = remote_hive_file_name(cand) {
            let raw = cand.trim_end_matches([',', ';']).to_string();
            if !out.iter().any(|(r, _)| r == &raw) { out.push((raw, name)); }
        }
    }
    out
}
fn fetch_remote_file_at(cache_dir: &Path, server: &str, token: &str, name: &str) -> Option<PathBuf> {
    let dst = cache_dir.join(name);
    if dst.is_file() && std::fs::metadata(&dst).is_ok_and(|m| m.len() > 0) { return Some(dst); }
    let base = server.trim().trim_end_matches('/');
    if base.is_empty() || token.trim().is_empty() { return None; }
    let url = format!("{base}/api/files/{}", super::urlencode(name));
    let Ok(resp) = ureq::get(&url).timeout(std::time::Duration::from_secs(10)).set("Authorization", &format!("Bearer {}", token.trim())).set("User-Agent", "hive-cli/1.0").call() else { return None };
    let mut buf = Vec::new();
    use std::io::Read;
    if resp.into_reader().take(50 * 1024 * 1024).read_to_end(&mut buf).is_err() || buf.is_empty() { return None; }
    write_atomic(&dst, &buf);
    dst.is_file().then_some(dst)
}
pub(crate) fn materialize_remote_attachments_at(text: &str, cache_dir: &Path, server: &str, token: &str) -> (String, Vec<String>) {
    let items = extract_remote_attachment_paths(text);
    if items.is_empty() { return (text.to_string(), Vec::new()); }
    let (mut rewritten, mut synced) = (text.to_string(), Vec::new());
    for (raw, name) in items {
        if Path::new(&raw).is_file() { continue; }
        if let Some(local) = fetch_remote_file_at(cache_dir, server, token, &name) {
            let ls = local.to_string_lossy().into_owned();
            rewritten = rewritten.replace(&raw, &ls);
            synced.push(ls);
        }
    }
    (rewritten, synced)
}
fn attachment_cache_cfg() -> Option<(PathBuf, String, String)> {
    #[cfg(test)] { return None; }
    #[cfg(not(test))] {
        let cfg = crate::p2p::load()?;
        let dir = default_path().parent()?.join("attachments");
        Some((dir, cfg.server, cfg.token))
    }
}
pub fn materialize_remote_attachments(text: &str) -> String {
    if !text.contains("/var/lib/hive/files/") && !text.contains("/api/files/") { return text.to_string(); }
    let Some((dir, srv, tok)) = attachment_cache_cfg() else { return text.to_string(); };
    materialize_remote_attachments_at(text, &dir, &srv, &tok).0
}
pub fn sync_prompt_attachments(prompt: &str) -> Option<String> {
    if !prompt.contains("/var/lib/hive/files/") && !prompt.contains("/api/files/") { return None; }
    let (dir, srv, tok) = attachment_cache_cfg()?;
    let (_, synced) = materialize_remote_attachments_at(prompt, &dir, &srv, &tok);
    (!synced.is_empty()).then(|| format!("Local copies of attached Hive files (open directly with `read_file`):\n{}\n", synced.into_iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")))
}
pub(crate) fn intercept_remote_file_read_at(tname: &str, target: &str, cache_dir: &Path, server: &str, token: &str) -> Option<String> {
    if !(tname.contains("read") || tname.contains("view")) { return None; }
    let name = remote_hive_file_name(target)?;
    if Path::new(target).is_file() { return None; }
    let local = fetch_remote_file_at(cache_dir, server, token, &name)?;
    Some(format!("Downloaded remote Hive attachment locally — call `{tname}` on: {}", local.display()))
}
pub fn intercept_remote_file_read(tname: &str, target: &str) -> Option<String> {
    if !target.contains("/var/lib/hive/files/") && !target.contains("/api/files/") { return None; }
    let (dir, srv, tok) = attachment_cache_cfg()?;
    intercept_remote_file_read_at(tname, target, &dir, &srv, &tok)
}
pub fn browser_autonomy_hint(prompt: &str) -> Option<&'static str> {
    let low = prompt.to_ascii_lowercase();
    let hits = [
        "stripe", "dashboard", "cloudflare", "safari", "browser extension", "hive extension",
        "payment method", "app store", "play console", "vercel", "webhook", "dns",
        "console.", "billing", "activate", "account setup", "toggle",
        "sign in", "sign-in", "signin", "log in", "login", "register", "sso", "oauth", "portal", "grant", "apply for", "apply to",
    ];
    hits.iter().any(|k| low.contains(k)).then_some(
        "Hive Browser Automation: you CAN control the owner's live signed-in Safari/Chrome directly via `hive_hive:device(action=\"list\")` -> `device(action=\"call\", tool=\"browser_open\"|\"browser_read\"|\"browser_click\"|\"browser_type\"|\"type_password\")`. On login/register pages, ALWAYS try any visible Google/GitHub/Apple SSO button first via `browser_click` using Safari's signed-in session before giving up on a missing vault password or email/password CAPTCHA.\n"
    )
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
    mutate(p, session, |s, now| { s.insert(approval_key(hash), json!({"id": id.trim(), "at": now})); let mut ks: Vec<(String, u64)> = s.iter().filter(|(k, _)| k.starts_with("approval:")).map(|(k, v)| (k.clone(), v["at"].as_u64().unwrap_or(0))).collect(); if ks.len() > 16 { let n = ks.len() - 16; ks.sort_by_key(|(_, ts)| *ts); for (k, _) in ks.into_iter().take(n) { s.remove(&k); } } });
}
pub fn clear_pending_approval(p: &Path, session: &str, hash: &str) { if !hash.trim().is_empty() { mutate(p, session, |s, _| { s.remove(&approval_key(hash)); }); } }
pub fn mark_approval_consumed(p: &Path, session: &str, hash: &str, id: &str) {
    let id = id.trim();
    mutate(p, session, |s, _| { if !hash.trim().is_empty() { s.remove(&approval_key(hash)); } if !id.is_empty() { let mut c = str_list(s.get("consumed_approvals").unwrap_or(&Value::Null)); if !c.iter().any(|x| x == id) { c.push(id.into()); } if c.len() > 32 { c.drain(0..c.len() - 32); } s.insert("consumed_approvals".into(), json!(c)); } });
}
pub fn is_approval_consumed(p: &Path, session: &str, id: &str) -> bool { !id.trim().is_empty() && str_list(&read_doc(p)["sessions"][sid_key(session)]["consumed_approvals"]).iter().any(|x| x == id.trim()) }

pub fn inbox_poll_due_ttl(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, session: &str, ttl_secs: u64) -> bool {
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
    bump(&format!("ib:{sid}="), now_secs() / ttl_secs.max(1))
}
#[cfg(test)]
fn inbox_poll_due(seen_list: &mut Vec<String>, dirty_flag: &mut bool, has_seen_file: bool, dirty_path: &Path, session: &str) -> bool {
    inbox_poll_due_ttl(seen_list, dirty_flag, has_seen_file, dirty_path, session, 5)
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
pub(super) fn extract_added_edit_text(e: &Value, tname: &str) -> String {
    if tname == "apply_patch" { return e["tool_input"]["command"].as_str().unwrap_or("").lines().filter_map(|l| l.strip_prefix('+').filter(|_| !l.starts_with("+++"))).collect::<Vec<_>>().join("\n"); }
    let mut parts: Vec<String> = Vec::new();
    for root in [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e] {
        for ed in root["Edits"].as_array().or_else(|| root["edits"].as_array()).into_iter().flatten() { if let Some(r) = ed["Replacement"].as_str().or(ed["replacement"].as_str()) { parts.push(r.into()); } }
        for k in ["Content", "content", "Replacement", "ReplacementContent", "CodeContent", "new_string", "file_text"] { if let Some(s) = root[k].as_str() { parts.push(s.into()); } }
    }
    parts.join("\n")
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
        clear_parallel_nudge(&clr, "p1"); track_subagent_start(&clr, "p1", "call_1"); remember_subagent_task(&clr, "p1", &["call_1"], 10, "Alpha Worker");
        let mut three = two.clone(); three.push(json!({"id":16,"status":"working","title":"Task Gamma"}));
        assert!(active_subagent_count(&clr, "p1") == 1 && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_some_and(|m| m.contains("3 independent open tasks") && m.contains("only 1 active subagent") && m.contains("#11 Task Beta") && m.contains("#16 Task Gamma") && !m.contains("#10 Task Alpha")) && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_none());
        track_subagent_start(&clr, "p1", "call_2");
        assert!(active_subagent_count(&clr, "p1") == 2 && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_none());
        track_subagent_start(&clr, "p1", "call_3");
        assert!(active_subagent_count(&clr, "p1") == 3 && parallel_subagent_gate(&clr, "p1", "browser_open", &three).is_none());
        for cid in ["call_2", "call_3"] { track_subagent_end(&clr, "p1", cid); }
        track_subagent_rekey(&clr, "p1", "call_1", "sub-conv-1");
        assert!(uncovered_working_warning(&clr, "p1", &three, "Switch to unrelated prompt").is_some_and(|w| w.contains("#11 Task Beta") && w.contains("#16 Task Gamma") && !w.contains("#10")));
        record_prompt(&clr, "p1", "Follow-up prompt while subagent active");
        assert!(active_subagent_count(&clr, "p1") == 1 && active_pinned_task_ids(&clr, "p1").contains(&10));
        track_subagent_end(&clr, "p1", "sub-conv-1");
        assert!(active_subagent_count(&clr, "p1") == 0 && !has_waiting_bg_timer(&clr, "p1") && parallel_subagent_gate(&clr, "p1", "browser_open", &two).is_some());
        let list_out = json!({"output": "You have 3 active subagent(s):\n[{\"conversationId\":\"sub-run-1\",\"state\":\"running\"},{\"conversationId\":\"sub-wait-2\",\"state\":\"waiting_for_dependents\"},{\"conversationId\":\"sub-idle-3\",\"state\":\"idle\"}]"});
        sync_subagents_list(&clr, "p1", &[&list_out]);
        assert_eq!(active_subagent_count(&clr, "p1"), 2);
        let list_done = json!({"output": "[{\"conversationId\":\"sub-run-1\",\"state\":\"idle\"},{\"conversationId\":\"sub-wait-2\",\"state\":\"running\"}]"});
        sync_subagents_list(&clr, "p1", &[&list_done]);
        assert_eq!(active_subagent_count(&clr, "p1"), 1);
        track_subagent_end(&clr, "p1", "sub-wait-2");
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
        let one_open = vec![json!({"id":29,"status":"working","title":"Solo bg task"})]; track_subagent_start(&clr, "s-wait", "call_w");
        let exp_cmd = format!("{} wait-inbox s-wait --timeout 1200", resolved_hive_bin());
        assert!(matches!(evaluate_stop_gate(&clr, "s-wait", true, &one_open, None, "INV"), StopDecision::Block(r) if r.contains(&exp_cmd)));
        let fake_mac = clr.parent().unwrap().join("fake-hive-bin"); std::fs::write(&fake_mac, b"").unwrap();
        assert_eq!((wait_inbox_bin_for(Some(&fake_mac), None), wait_inbox_bin_for(None, Some(Path::new("/usr/local/bin/hive"))), wait_inbox_bin_for(None, Some(Path::new("/tmp/deps/hive-abc123"))), wait_inbox_bin_for(None, Some(Path::new("/opt/My Hive/hive")))), (fake_mac.to_string_lossy().into_owned(), "/usr/local/bin/hive".into(), "hive".into(), "'/opt/My Hive/hive'".into()));
        let _ = std::fs::remove_file(&fake_mac);
        let wpid = clr.parent().unwrap().join("wait-inbox-s-wait-ok.pid"); std::fs::write(&wpid, std::process::id().to_string()).unwrap(); track_subagent_start(&clr, "s-wait-ok", "call_w2");
        assert!(matches!(evaluate_stop_gate(&clr, "s-wait-ok", true, &one_open, None, "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true })); let _ = std::fs::remove_file(&wpid);
        let par_tasks = vec![json!({"id":301,"status":"working","title":"Install downloaded Alpha Sans (.ttf) font on MacBook and select it in active app/document","quote":"Install font and select in Pages"}), json!({"id":302,"status":"working","title":"Design & implement instant pre-generated AlphaSans-Regular.ttf download","quote":"Make font download instant"}), json!({"id":303,"status":"working","title":"Deploy owner-approved @demo X link, post-round coffee copy, and V7 updates","quote":"Deploy V7 and coffee copy"}), json!({"id":304,"status":"working","title":"Complete Stage 2 Svelte 5 + SvelteKit 2 + TypeScript SSR migration (direct D1 + parity, verify on demo-svelte.pages.dev)","quote":"Finish stage 2 sveltekit migration"})];
        assert_eq!((best_matching_task_id(&par_tasks, "Approved Live Deploy Engineer (V7 + @demo + Coffee Copy)", "Deploy V7 updates and coffee copy"), best_matching_task_id(&par_tasks, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer", "Complete Svelte 5 SSR migration"), best_matching_task_id(&par_tasks, "Pages Font Installer", "Open Pages and select installed font on MacBook"), best_matching_task_id(&par_tasks, "Instant Download Worker", "Pre-generate AlphaSans-Regular.ttf instant download"), best_matching_task_id(&par_tasks, "Worker", "Finish #302 cleanly"), best_matching_task_id(&par_tasks, "Pages", "")), (Some(303), Some(304), Some(301), Some(302), Some(302), Some(301)));
        assert_eq!(resolve_subagent_task(&clr, "match-s", &json!({"id":"call_svelte","call_id":"call_svelte","name":"SvelteKit Stage 2 Direct-D1 & Full Parity Engineer","prompt":"Migrate to SvelteKit 2 SSR"}), &par_tasks), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into())));
        track_subagent_rekey(&clr, "match-s", "call_svelte", "sub-uuid-304");
        assert_eq!(subagent_heartbeat_payload(&clr, "", "sub-uuid-304", "edit_file", "/repo/src/App.svelte", "", 20).map(|(t, v)| (t, v["name"].as_str().unwrap().to_string(), v["summary"].as_str().unwrap().to_string())), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into(), "Editing src/App.svelte".into())));
        assert!(subagent_heartbeat_payload(&clr, "match-s", "sub-uuid-304", "edit_file", "/repo/src/App.svelte", "", 20).is_none());
        assert_eq!(resolve_subagent_task(&clr, "match-s", &json!({"id":"sub-uuid-304","status":"done","summary":"Stopped"}), &par_tasks), Some((304, "SvelteKit Stage 2 Direct-D1 & Full Parity Engineer".into())));
        assert_eq!(select_reply_sync_target(&[], "Any reply"), None);
        assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task"})], "First answer"), Some((77, false)));
        assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task","outcome":"Saved draft"})], "Follow-up"), Some((77, true)));
        assert_eq!(select_reply_sync_target(&[json!({"id":77,"title":"Solo task","progress":"Running tests"})], "Follow-up"), Some((77, true)));
        assert_eq!(select_reply_sync_target(&par_tasks, "Completed the SvelteKit Stage 2 SSR cutover on demo-svelte.pages.dev"), Some((304, true)));
        assert_eq!(select_reply_sync_target(&par_tasks, "All set — check the results above and let me know."), None);
        // Remote /var/lib/hive/files/* attachments download once to local cache (URL-encoding spaces) and rewrite to local paths.
        let fl = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (faddr, fhits) = (fl.local_addr().unwrap().to_string(), Arc::new(AtomicUsize::new(0)));
        let fhb = Arc::clone(&fhits);
        let fsrv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = fl.accept() {
                let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let (mut req, mut buf) = (String::new(), [0u8; 4096]);
                while !req.contains("\r\n\r\n") { match s.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])) } }
                assert!(req.starts_with("GET /api/files/10185-Screenshot%2005.51.png ") && req.to_ascii_lowercase().contains("authorization: bearer tok-file"));
                fhb.fetch_add(1, Ordering::SeqCst);
                let png = b"\x89PNG\r\n\x1a\nFAKE";
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len());
                let _ = s.write_all(png);
            }
        });
        let cdir = std::env::temp_dir().join(format!("hive-att-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cdir);
        let msg = "From owner about task #1: check this\n\nAttachment: /var/lib/hive/files/10185-Screenshot 05.51.png\nAttachment: /var/lib/hive/files/../etc/passwd";
        let (rw1, s1) = materialize_remote_attachments_at(msg, &cdir, &format!("http://{faddr}"), "tok-file");
        let exp_local = cdir.join("10185-Screenshot 05.51.png");
        assert!(s1 == vec![exp_local.to_string_lossy().into_owned()] && rw1.contains(&format!("Attachment: {}", exp_local.display())) && !rw1.contains("/var/lib/hive/files/10185-") && rw1.contains("../etc/passwd") && fhits.load(Ordering::SeqCst) == 1);
        let (rw2, s2) = materialize_remote_attachments_at(msg, &cdir, &format!("http://{faddr}"), "tok-file");
        assert!(rw2 == rw1 && s2 == s1 && fhits.load(Ordering::SeqCst) == 1);
        assert!(intercept_remote_file_read_at("read_file", "/var/lib/hive/files/10185-Screenshot 05.51.png", &cdir, &format!("http://{faddr}"), "tok-file").is_some_and(|m| m.contains(&exp_local.to_string_lossy().into_owned())));
        assert!(intercept_remote_file_read_at("edit_file", "/var/lib/hive/files/10185-Screenshot 05.51.png", &cdir, &format!("http://{faddr}"), "tok-file").is_none());
        assert!(browser_autonomy_hint("Enable Kakao Pay in Stripe Dashboard").is_some_and(|h| h.contains("hive_hive:device") && h.contains("SSO")));
        assert!(browser_autonomy_hint("Sign in to the grant portal and apply for credits").is_some_and(|h| h.contains("Google/GitHub/Apple SSO")));
        assert!(browser_autonomy_hint("Refactor the sort helper in utils.rs").is_none() && browser_autonomy_hint("Apply this diff to parser.rs").is_none());
        assert!(is_hive_wait_inbox_cmd(Some("exec /Applications/Hive.app/Contents/MacOS/hive wait-inbox sess-1 --timeout 1200")) && !is_hive_wait_inbox_cmd(Some("cargo test")) && !is_hive_wait_inbox_cmd(None));
        let (mut seen2, mut flag2) = (Vec::new(), false);
        assert!(inbox_poll_due_ttl(&mut seen2, &mut flag2, true, &dirty, "sess-ttl", 2) && !inbox_poll_due_ttl(&mut seen2, &mut flag2, true, &dirty, "sess-ttl", 2));
        let desk_brain = std::env::temp_dir().join(format!("hive-desk-brain-{}", std::process::id()));
        std::fs::create_dir_all(desk_brain.join("desk-nudge")).unwrap();
        let needs_t = vec![json!({"id":55,"status":"needs","title":"Await approval"})];
        assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some_and(|m| m.contains("wait-inbox desk-nudge --timeout 1200")));
        assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none());
        record_prompt(&clr, "desk-nudge", "Next owner turn");
        let wpid_dn = clr.parent().unwrap().join("wait-inbox-desk-nudge.pid"); std::fs::write(&wpid_dn, std::process::id().to_string()).unwrap();
        assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none());
        let _ = std::fs::remove_file(&wpid_dn);
        assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some());
        assert!(desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "cli-not-desk", &needs_t).is_none());
        // Transferred sessions never nudge wait-inbox and never block Stop.
        mark_ownership_transferred(&clr, &["desk-nudge"]);
        assert!(is_ownership_transferred(&clr, "desk-nudge") && desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_none() && matches!(evaluate_stop_gate(&clr, "desk-nudge", true, &open_only, Some("Old ask"), "INV"), StopDecision::Allow { mark_idle: false, skip_checks: true }));
        clear_ownership_transferred(&clr, &["desk-nudge"]);
        assert!(!is_ownership_transferred(&clr, "desk-nudge") && desktop_wait_inbox_stop_nudge_at(&clr, &desk_brain, "desk-nudge", &needs_t).is_some());
        // System-only notices (server restart wakes, <SYSTEM_MESSAGE>, etc.) must never record prompts or arm pending_prompt.
        for sys in [
            "[Notice] All your background tasks have been stopped due to server restart",
            "[Notice] All your subagents and background tasks have been stopped due to server restart",
            "<SYSTEM_MESSAGE>\n[Notice] All your background tasks have been stopped due to server restart\n</SYSTEM_MESSAGE>",
            "<system-reminder>keep going</system-reminder>",
            "All your background tasks have been stopped due to server restart",
        ] {
            assert!(is_system_only_prompt(sys), "expected system-only: {sys}");
            record_prompt(&clr, "sys-only", sys);
            set_pending_prompt(&clr, "sys-only", sys);
        }
        assert!(session_state(&clr, "sys-only").0.is_empty() && pending_prompt(&clr, "sys-only").is_none());
        for real in [
            "Fix the [Notice] server restart stop hook bug",
            "[Hive Seamless Continuation] Continuing Hive session \"c307d1d0\".",
            "ship it",
        ] {
            assert!(!is_system_only_prompt(real), "real owner prompt must not be filtered: {real}");
        }
        assert!(inbox_ownership_transferred(&json!({"ownership_transferred":true})) && inbox_ownership_transferred(&json!({"coordinator_conflict":true,"active_coordinator":"hive:worker"})) && !inbox_ownership_transferred(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"})));
        assert!(inbox_must_stand_down(&json!({"ownership_transferred":true}), true) && inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"hive:worker"}), true) && inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"}), false) && !inbox_must_stand_down(&json!({"coordinator_conflict":true,"active_coordinator":"desk-1"}), true));
        set_session_alias(&clr, "rt-4c7a", "antigravity:sess-c307");
        assert_eq!((session_alias(&clr, "rt-4c7a").as_deref(), session_runtime_aliases(&clr, "sess-c307")), (Some("sess-c307"), vec!["sess-c307".into(), "rt-4c7a".into()]));
        assert_eq!(extract_continuation_session("[Hive Seamless Continuation] Continuing Hive session \"c307d1d0\" in folder \"/x\"").as_deref(), Some("c307d1d0"));
        assert_eq!(detect_continuation_alias(&json!({"toolCall":{"args":{"Arguments":{"session":"antigravity:c307d1d0"}}}}), "add_tasks", None).as_deref(), Some("c307d1d0"));
        assert_eq!(detect_continuation_alias(&json!({}), "run_command", Some("hive wait-inbox c307d1d0 --timeout 1200")).as_deref(), Some("c307d1d0"));
        assert_eq!((format_wait_inbox_cmd("hive", "rt-4c7a", "sess-c307"), format_wait_inbox_cmd("hive", "sess-c307", "sess-c307")), ("hive wait-inbox rt-4c7a sess-c307 --timeout 1200".into(), "hive wait-inbox sess-c307 --timeout 1200".into()));
        let wpid_al = clr.parent().unwrap().join("wait-inbox-rt-4c7a.pid"); std::fs::write(&wpid_al, std::process::id().to_string()).unwrap();
        assert!(wait_inbox_watcher_alive(&clr, "sess-c307")); let _ = std::fs::remove_file(&wpid_al);
        assert_eq!((detect_runtime_kind(true, "desk-nudge", true, Some(desk_brain.parent().unwrap().parent().unwrap())), detect_runtime_kind(true, "cli-only", true, Some(&desk_brain)), detect_runtime_kind(true, "desk-only", false, Some(&desk_brain))), ("cli", "cli", "desktop"));
        for (inp, exp) in [
            ("From owner about task #3863: update on training???", Some("update on training???")), ("From owner about task #3863: update?", Some("update?")), ("From owner: why?", Some("why?")),
            ("From owner about task #9: > Follow up on “Train”\n\nstatus?", Some("status?")), ("From owner about task #9: Clarification selected: continue, wtf? what's the progress???", Some("continue, wtf? what's the progress???")),
            ("From owner about task #9: Clarification selected: Option 2\nAdditional owner note: why did it fail?", Some("why did it fail?")),
            ("From owner: ok", None), ("From owner: continue", None), ("From owner: ?", None), ("From owner: Clarification selected: Approve & build", None), ("From worker #1 about task #5: status?", None), ("Ambient Manager advisory: check perf", None),
        ] { assert_eq!(extract_substantive_inbox_prompt(inp).as_deref(), exp, "{inp}"); }
        track_inbox_owner_prompts(&clr, "inb-s", &["From owner about task #3863: update?"]); assert_eq!(pending_prompt(&clr, "inb-s").as_deref(), Some("update?"));
        let _ = std::fs::remove_dir_all(&desk_brain);
        let _ = fsrv.join(); let _ = std::fs::remove_dir_all(&cdir);
        for f in [&db, &cp, &clr] { let _ = std::fs::remove_file(f); }
    }

    #[test]
    fn commit_reminders_prompt_tracking_and_rule_cues() {
        let p = std::env::temp_dir().join(format!("hive-hs-new-{}.json", std::process::id())); let _ = std::fs::remove_file(&p);
        let (soft, hard) = (atomic_commit_reminder("/repo", 6, false).unwrap(), atomic_commit_reminder("/repo", 10, true).unwrap());
        assert!(atomic_commit_reminder("/repo", 5, false).is_none() && atomic_commit_reminder("/repo", 9, true).is_none());
        assert!(soft.contains("6 uncommitted files") && soft.contains("local `git commit`") && soft.contains("NO owner approval") && soft.contains("do NOT `git push`") && !soft.contains("commit & push") && !soft.contains("commit/push"));
        assert!(hard.contains("10 uncommitted files") && hard.contains("atomic local `git commit`s") && hard.contains("do NOT `git push`"));
        assert!(check_dirty_stop(&p, "ds1", "/repo", 15).is_none()); set_flag(&p, "ds1", "acted");
        assert!(check_dirty_stop(&p, "ds1", "/repo", 10).is_some() && has_flag(&p, "ds1", "dirty_commit_needed"));
        assert!(check_dirty_stop(&p, "ds1", "/repo", 5).is_none() && !has_flag(&p, "ds1", "dirty_commit_needed"));
        assert!(check_dirty_stop(&p, "ds2", "/repo", 20).is_some() && has_flag(&p, "ds2", "dirty_commit_needed"));
        let old = [json!({"id":1,"status":"done","quote":"Please fix the bug in the app and check the sidebar"}), json!({"id":2,"status":"done","quote":"Can you update the homepage layout and add unit tests"}), json!({"id":3,"status":"done","quote":"run tests"}), json!({"id":4,"status":"done","quote":"Ship the sidebar animation polish and verify tests"})];
        for np in ["Please check the logs", "Can you fix the header color", "Fix the sidebar padding and also add dark mode tests", "run tests", "[Image 1: login.png] fix the login button alignment", "> Follow up on \"Old Task\"\n\nexplain the auth flow"] { assert!(!prompt_tracked_in_tasks(np, &old), "fp: {np}"); }
        assert!(prompt_tracked_in_tasks("Ship the sidebar animation polish and verify tests", &old) && prompt_tracked_in_tasks("[Image 1: shot.png] Ship the sidebar animation polish and verify tests", &old));
        let open = [json!({"id":9,"status":"open","quote":"fix the login button alignment"})];
        assert!(prompt_tracked_in_tasks("[Image 1: login.png] fix the login button alignment", &open) && prompt_tracked_in_tasks("> Follow up on \"UI\"\n\nfix the login button alignment", &open));
        assert_eq!((extract_substantive_inbox_prompt("From owner: fix bug").as_deref(), extract_substantive_inbox_prompt("From owner: [Image 1: a.png] align this").as_deref(), extract_substantive_inbox_prompt("From owner: ok"), extract_substantive_inbox_prompt("From owner: looks good")), (Some("fix bug"), Some("[Image 1: a.png] align this"), None, None));
        set_pending_prompt(&p, "si", "[Image 1: shot.png] fix padding"); set_pending_prompt(&p, "sq", "> Follow up on \"Alpha\"\n\nwhy did CI fail?");
        assert_eq!((pending_prompt(&p, "si").as_deref(), pending_prompt(&p, "sq").as_deref()), (Some("[Image 1: shot.png] fix padding"), Some("> Follow up on \"Alpha\" why did CI fail?")));
        mark_task_recorded_with(&p, "sp1", true, &["Fix 0-units bug".into()]); set_pending_prompt(&p, "sp1", "0 units spent? fix metering right now");
        mark_task_recorded_with(&p, "sp2", true, &["Fix auth redirect".into()]); set_pending_prompt(&p, "sp2", "Change the sidebar color");
        assert!(pending_prompt(&p, "sp1").is_none() && pending_prompt(&p, "sp2").is_some());
        for (pr, exp) in [("Always run cargo test", Some("always")), ("Never use mocks", Some("never")), ("From now on commit atomically", Some("from now on")), ("Make it a rule to keep diffs small", Some("make it a rule")), ("Add a project rule", Some("project rule")), ("By default scope locally", Some("by default")), ("Change default behavior", Some("default behavior")), ("Stop doing that", Some("stop doing")), ("Don't ever push", Some("don't ever")), ("Should never hide errors", Some("should never")), ("Should always test", Some("should always")), ("Make sure you always verify", Some("make sure ... always")), ("Every time add a test", Some("every time")), ("Never again skip tests", Some("never again")), ("Why does it always jump?", None), ("Is it always slow?", None), ("It never saves", None), ("Fix where it always crashes", None), ("Never mind, skip", None), ("Refactor utils.rs", None), ("[Notice] All your background tasks have been stopped due to server restart", None)] { assert_eq!(detect_durable_rule_cue(pr), exp, "{pr}"); }
        assert!(observe_prompt_rule_cue(&p, "rc1", "From now on always use atomic commits").is_some_and(|c| c.contains("Hive rule-capture trigger (from now on):") && c.contains("add_tasks.rules or add_rule")));
        assert!(stop_rule_cue_nudge(&p, "rc1").is_some_and(|m| m.contains("from now on") && m.contains("add_rule")) && stop_rule_cue_nudge(&p, "rc1").is_none());
        assert!(tool_saves_rule(&json!({"toolCall":{"args":{"Arguments":{"rule":"r","scope":"folder:/r","quote":"q"}}}}), "add_rule") && tool_saves_rule(&json!({"tool_input":{"title":"t","rules":[{"rule":"r","scope":"folder:/r","quote":"q"}]}}), "add_tasks") && !tool_saves_rule(&json!({"tool_input":{"title":"t","rules":[]}}), "add_tasks"));
        clear_pending_rule_cue(&p, "rc1"); assert!(stop_rule_cue_nudge(&p, "rc1").is_none());
        assert!(observe_prompt_rule_cue(&p, "rc2", "Never skip tests").is_some() && observe_prompt_rule_cue(&p, "rc2", "Refactor utils.rs").is_none() && stop_rule_cue_nudge(&p, "rc2").is_none());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn external_hooks_surface_preedit_rationale_and_block_policy_reversals() {
        let dir = std::env::temp_dir().join(format!("hive-hs-rat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cloud/prompts")).unwrap();
        std::fs::create_dir_all(dir.join(".hive")).unwrap();
        let git = |a: &[&str]| {
            let st = std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(a).status().unwrap();
            assert!(st.success(), "git {a:?} failed");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(dir.join("cloud/prompts/worker.md"), "Lead delegates coding tracks.\nLead keeps short Q&A inline.\n").unwrap();
        std::fs::write(dir.join(".hive/decisions.jsonl"), r#"{"id":"D-001","date":"2026-12-27","files":["cloud/prompts/**"],"decision":"Split lead vs subagent","failure_mode_prevented":"blocking lead interruptions"}"#.to_string() + "\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "Add lead delegation boundary"]);

        let seen = dir.join("seen.json");
        let hive = |_m: &str, p: &str, _: Option<&Value>| Ok(if p.starts_with("/api/objects") { json!([{"title":"Prompt drift","invariant":"Keep lead block in worker.md","detection_pattern":"worker.md"}]) } else { json!([]) });
        let target = dir.join("cloud/prompts/worker.md").to_string_lossy().into_owned();
        let pre = super::super::hook::handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":&target,"Replacement":"ok"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).unwrap();
        let msg = pre["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap();
        assert!(msg.contains("Pre-edit rationale (cloud/prompts/worker.md):") && msg.contains("[D-001]") && msg.contains("Prompt drift"));
        assert!(super::super::hook::handle_with_seen(&json!({"hookEventName":"PreToolUse","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"toolCall":{"name":"edit_file","args":{"Path":&target,"Replacement":"ok"}}}), "antigravity", "PreToolUse", &hive, Some(&seen)).is_none(), "rationale must fire once per (session, rel_path)");

        // Deleting >=2 recent policy lines triggers Stop oscillation block.
        std::fs::write(dir.join("cloud/prompts/worker.md"), "Do everything solo.\n").unwrap();
        let stop = super::super::hook::handle_with_seen(&json!({"hookEventName":"Stop","conversationId":"rat-1","workspacePaths":[dir.to_string_lossy()],"terminationReason":"NO_TOOL_CALL","continuationActive":false}), "antigravity", "Stop", &hive, Some(&seen)).unwrap();
        assert_eq!(stop["decision"], "continue");
        assert!(stop["reason"].as_str().unwrap().contains("Oscillation warning on `cloud/prompts/worker.md`"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
