//! Prompt fingerprinting, rule-capture cues, commit reminders, ownership transfer flags, and inbox prompt extraction.
use super::store::{cap_chars, fnv1a, has_flag, mutate, now_secs, push_capped, read_doc, sid_key, str_list, unique_sessions};
use super::subagent_match::match_tokens;
use super::subagents::prune_subs;
use serde_json::{json, Value};
use std::path::Path;

pub const HIVE_APP_CHANNEL_TAG: &str = "[Channel: Hive App — owner is reading Hive Task outcomes, NOT IDE chat. Deliver every answer/explanation directly inside a Task outcome via end_tasks (not IDE chat prose). Keep any IDE turn text minimal/empty.]";

fn norm_words(s: &str) -> String { s.replace("@[Quote]", " ").chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }
fn prompt_fp(s: &str) -> String {
    let n = norm_words(s);
    if !n.is_empty() { return format!("{:016x}", fnv1a(&n)); }
    let raw = s.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if raw.is_empty() { String::new() } else { format!("raw:{:016x}", fnv1a(&raw)) }
}
fn push_cleared(s: &mut serde_json::Map<String, Value>, fp: &str) {
    if fp.is_empty() { return; }
    let mut cur = str_list(s.get("cleared_prompts").unwrap_or(&Value::Null));
    cur.retain(|x| x != fp);
    cur.push(fp.into());
    if cur.len() > 24 { cur.drain(0..cur.len() - 24); }
    s.insert("cleared_prompts".into(), json!(cur));
}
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
fn quote_tokens(raw: &str) -> std::collections::HashSet<String> {
    match_tokens(&strip_prompt_wrappers(raw)).into_iter().filter(|w| {
        (w.len() >= 3 || w.bytes().any(|b| b.is_ascii_digit()))
            && !matches!(w.as_str(), "you"|"has"|"had"|"would"|"could"|"bug"|"issue"|"update"|"change"|"want"|"need"|"sure"|"yes"|"more"|"some"|"like"|"very"|"still"|"pls"|"don"|"dont"|"did"|"does"|"always"|"never"|"right"|"here"|"there"|"back"|"same"|"other"|"both"|"each"|"good"|"great"|"next"|"last"|"first"|"again")
    }).collect()
}
pub(super) fn quote_matches(q: &str, p: &str) -> bool {
    let (qn, pn) = (norm_words(&strip_prompt_wrappers(q)), norm_words(&strip_prompt_wrappers(p)));
    if qn.is_empty() || pn.is_empty() { return false; }
    if qn == pn || (qn.len() >= 18 && pn.contains(&qn) && qn.len() * 10 >= pn.len() * 6) || (pn.len() >= 18 && qn.contains(&pn) && pn.len() * 10 >= qn.len() * 6) { return true; }
    let (qw, pw) = (quote_tokens(q), quote_tokens(p));
    let (min_l, max_l, hit) = (qw.len().min(pw.len()), qw.len().max(pw.len()), qw.intersection(&pw).count());
    min_l >= 2 && (hit >= 3 || (hit == 2 && min_l == 2 && max_l <= 4)) && hit * 10 >= min_l * 7 && hit * 10 >= max_l * 5
}
pub fn atomic_commit_reminder(folder: &str, dirty: usize, hard_gate: bool) -> Option<String> {
    if folder.trim().is_empty() || dirty < hive_rules::DIRTY_FILE_COMMIT_THRESHOLD { return None; }
    let act = if hard_gate { "run tests and make focused atomic local `git commit`s before stopping or accumulating more edits" } else { "stage and make a focused local `git commit` for this verified slice now before starting new work" };
    Some(format!("Checkpoint reminder: {dirty} uncommitted files in `{folder}` — {act}. Local `git commit` is safe, reversible, and needs NO owner approval; do NOT `git push` without approval."))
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
    let low = prompt.trim().to_ascii_lowercase();
    if low.is_empty() { return false; }
    const XML_PREFIXES: &[&str] = &["<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message", "<system_message", "<system-message", "<system-reminder", "<system_reminder", "<system-notice", "<system_notice", "<background-task-notification", "<subagent-notification", "<context_summary>"];
    XML_PREFIXES.iter().any(|p| low.starts_with(p))
        || ["[notice]", "[system notice]", "[system]"].iter().any(|tag| low.strip_prefix(tag).is_some_and(|r| r.is_empty() || r.starts_with(|c: char| c.is_whitespace() || c == ':')))
        || low.starts_with("[message] timestamp=")
        || (low.starts_with("all your ") && low.contains("stopped due to server restart"))
}
pub fn inbox_ownership_transferred(r: &Value) -> bool { r["ownership_transferred"] == true || (r["coordinator_conflict"] == true && r["active_coordinator"].as_str() == Some("hive:worker")) }
pub fn inbox_must_stand_down(r: &Value, primary: bool) -> bool { inbox_ownership_transferred(r) || (!primary && r["coordinator_conflict"] == true) }
pub fn conflict_notice(r: &Value) -> Option<String> {
    if inbox_ownership_transferred(r) { return Some("Session ownership transferred to Hive (hive:worker) — do NOT edit files, spawn subagents, claim tasks, or start wait-inbox; stand down silently immediately.".into()); }
    (r["coordinator_conflict"] == true).then(|| format!("Single-coordinator lease: active runtime {} owns this Hive session right now — do NOT edit files, spawn subagents, or claim tasks; stand down immediately.", r["active_coordinator"].as_str().filter(|s| !s.is_empty()).unwrap_or("another runtime")))
}
pub fn sync_transfer_flag(state_path: &Path, sessions: &[&str], r: &Value) {
    if inbox_ownership_transferred(r) { mark_ownership_transferred(state_path, sessions); } else { clear_ownership_transferred(state_path, sessions); }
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
        } else { quote_matches(q, prompt) }
    })
}
pub fn is_repeated_owner_prompt(p: &Path, prompt_sid: &str, session: &str, prompt: &str, prompt_hash: &str, allow_legacy_fallback: bool) -> bool {
    if prompt_sid.trim().is_empty() || prompt_hash.is_empty() { return false; }
    let doc = read_doc(p);
    let ps = &doc["sessions"][sid_key(prompt_sid)];
    if ps["last_owner_prompt_hash"].as_str() == Some(prompt_hash) { return true; }
    if allow_legacy_fallback && ps.get("last_owner_prompt_hash").is_none() {
        let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if !clean.is_empty() {
            for sid in unique_sessions(&[prompt_sid, session]) {
                if doc["sessions"][sid_key(sid)]["prompts"].as_array().and_then(|a| a.last()).and_then(Value::as_str) == Some(clean.as_str()) {
                    return true;
                }
            }
        }
    }
    false
}
pub fn record_last_owner_prompt(p: &Path, prompt_sid: &str, prompt_hash: &str) {
    if !prompt_sid.trim().is_empty() && !prompt_hash.is_empty() {
        mutate(p, prompt_sid, |s, _| { s.insert("last_owner_prompt_hash".into(), json!(prompt_hash)); });
    }
}
pub fn record_prompt(p: &Path, session: &str, prompt: &str) {
    if is_system_only_prompt(prompt) { return; }
    let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" "); if clean.is_empty() { return; }
    mutate(p, session, |s, now| {
        s.remove("rule_receipt"); s.remove("waiting_bg_at"); s.remove("wait_inbox_nudged_at");
        if let Some(m) = s.get_mut("active_subagents").and_then(Value::as_object_mut) { prune_subs(m, now); if m.is_empty() { s.remove("active_subagents"); } }
        s.remove("parallel_nudged_sig"); s.remove("bg_parallel_sig"); s.remove("stop_blocks"); s.remove("paused_needs");
        let mut ps = str_list(s.get("prompts").unwrap_or(&Value::Null));
        push_capped(&mut ps, clean, 6, 200, None);
        s.insert("prompts".into(), json!(ps));
    });
}
pub fn prune_prompts(p: &Path, session: &str) { if !session.trim().is_empty() { mutate(p, session, |s, _| { s.insert("prompts".into(), json!([])); }); } }
pub fn set_pending_prompt(p: &Path, session: &str, prompt: &str) {
    if is_system_only_prompt(prompt) { return; }
    let squashed = prompt.replace("@[Quote]", " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = cap_chars(&squashed, 140);
    if clean.is_empty() || session.trim().is_empty() { return; }
    let (full, fp) = (cap_chars(&squashed, 800), prompt_fp(prompt));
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
fn clear_pending_in(s: &mut serde_json::Map<String, Value>, now: u64) -> bool {
    let Some(pp) = s.remove("pending_prompt") else { return false };
    let pfp = pp["fp"].as_str().filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| prompt_fp(pp["preview"].as_str().unwrap_or("")));
    push_cleared(s, &pfp); s.insert("last_cleared_at".into(), json!(now)); s.remove("prepaid_at"); s.remove("prepaid_quotes"); true
}
pub fn mark_ownership_transferred(p: &Path, sessions: &[&str]) {
    for sid in unique_sessions(sessions) {
        mutate(p, sid, |s, now| {
            s.insert("ownership_transferred".into(), json!(true)); clear_pending_in(s, now); s.insert("prompts".into(), json!([]));
            for k in ["stop_blocks", "offline_open", "active_subagents", "waiting_bg_at", "wait_inbox_nudged_at", "paused_needs"] { s.remove(k); }
        });
    }
}
pub fn clear_ownership_transferred(p: &Path, sessions: &[&str]) {
    let (sids, doc) = (unique_sessions(sessions), read_doc(p));
    for sid in sids { if doc["sessions"][sid_key(sid)]["ownership_transferred"] == true { mutate(p, sid, |s, _| { s.remove("ownership_transferred"); }); } }
}
pub fn is_ownership_transferred(p: &Path, session: &str) -> bool { has_flag(p, session, "ownership_transferred") }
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
    for raw in msgs {
        let s = raw.as_ref().trim();
        if s.starts_with("From owner") { super::store::set_flag_val(p, session, "hive_app_channel", true); }
        if let Some(prompt) = extract_substantive_inbox_prompt(s) { set_pending_prompt(p, session, &prompt); }
    }
}
