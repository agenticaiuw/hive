//! External-harness PreToolUse floating 1-click Approval HUD gate (`POST /api/approvals` + poll).
use super::{hook::{deny_pretool, PRETOOL_CACHE_TTL}, hook_state, mcp::Hive, urlencode};
use hive_protocol::rules::{destructive_rm_targets, git_push_target, has_sql_drop, is_destructive_shell, is_hive_restart_shell, is_one_way_shell};
use serde_json::{json, Value};
use std::{path::Path, time::{Duration, Instant}};

#[cfg(not(test))] const POLL: (Duration, Duration, usize) = (Duration::from_millis(500), Duration::from_secs(12), 32);
#[cfg(test)] const POLL: (Duration, Duration, usize) = (Duration::from_millis(0), Duration::from_millis(0), 2);
const K: [u32; 64] = [
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
];
fn sha256_hex(input: &[u8]) -> String {
    let mut h: [u32; 8] = [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];
    let (mut m, bits) = (input.to_vec(), (input.len() as u64).wrapping_mul(8));
    m.push(0x80); while m.len() % 64 != 56 { m.push(0); } m.extend_from_slice(&bits.to_be_bytes());
    for c in m.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 { w[i] = u32::from_be_bytes([c[i*4], c[i*4+1], c[i*4+2], c[i*4+3]]); }
        for i in 16..64 { w[i] = w[i-16].wrapping_add(w[i-15].rotate_right(7)^w[i-15].rotate_right(18)^(w[i-15]>>3)).wrapping_add(w[i-7]).wrapping_add(w[i-2].rotate_right(17)^w[i-2].rotate_right(19)^(w[i-2]>>10)); }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let t1 = hh.wrapping_add(e.rotate_right(6)^e.rotate_right(11)^e.rotate_right(25)).wrapping_add((e&f)^((!e)&g)).wrapping_add(K[i]).wrapping_add(w[i]);
            let t2 = (a.rotate_right(2)^a.rotate_right(13)^a.rotate_right(22)).wrapping_add((a&b)^(a&c)^(b&c));
            hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (s, x) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) { *s = s.wrapping_add(x); }
    }
    h.iter().map(|w| format!("{w:08x}")).collect()
}
fn payload_hash(session: &str, cmd: &str) -> String { sha256_hex(format!("shell\0{}\0{}", session.trim(), cmd.replace("\\\r\n", " ").replace("\\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ")).as_bytes()) }
fn harness_label(h: &str) -> &str { match h.trim().to_ascii_lowercase().as_str() { "antigravity" => "Antigravity", "claude" => "Claude Code", "codex" => "Codex", "cursor" => "Cursor", "gemini" => "Gemini CLI", _ if !h.trim().is_empty() => h.trim(), _ => "External Agent" } }
fn session_ref(h: &str, s: &str) -> String { let s = s.trim(); if s.is_empty() || s.contains(':') || h.trim().is_empty() { s.into() } else { format!("{}:{s}", h.trim()) } }
fn action_auto_allowed(state_path: &Path, hive: Hive, action: &str) -> bool {
    if matches!(action, "destructive_shell" | "outbound_message" | "one_way_door") { return false; }
    let st = hook_state::cached_get(state_path, "autonomy_policies", PRETOOL_CACHE_TTL, || {
        let v = match hive("GET", "/api/autonomy", None) { Ok(v) if v.get("autonomy_mode").is_some() || v.get("approval_policies").is_some() => v, _ => hive("GET", "/api/state", None)? };
        Ok(json!({"autonomy_mode": v["autonomy_mode"], "approval_policies": v["approval_policies"]}))
    });
    matches!((action, st["autonomy_mode"].as_str().unwrap_or("standard")), ("git_push", "high" | "autopilot") | ("restart_hive", "autopilot"))
        || st["approval_policies"].as_array().into_iter().flatten().any(|p| { let a = p["action"].as_str().unwrap_or(""); (a == action || (action == "git_push" && a == "non_force_git_push")) && (p["allowed"] == true || p["allow"] == true) })
}
fn classify_gated_shell(state_path: &Path, hive: Hive, cmd: &str) -> Option<(&'static str, String, String)> {
    if let Some(why) = is_destructive_shell(cmd) {
        let rm = destructive_rm_targets(cmd);
        let sum = if !rm.is_empty() { format!("Delete {} permanently (bypasses Trash)", hive_protocol::short(&rm.join(", "), 90)) }
            else if git_push_target(cmd).is_some_and(|(f, _)| f) { "Force-push Git changes (overwrites remote history)".into() }
            else if has_sql_drop(cmd).1 { "Drop a database (deletes all tables and records)".into() }
            else if has_sql_drop(cmd).0 { "Drop a database table (deletes its records)".into() }
            else { format!("Run destructive shell command ({why})") };
        return Some(("destructive_shell", why.into(), sum));
    }
    if let Some((false, dest)) = git_push_target(cmd) {
        if action_auto_allowed(state_path, hive, "git_push") { return None; }
        let suf = if dest.is_empty() { String::new() } else { format!(" ({dest})") };
        return Some(("git_push", format!("non-force git push{suf}"), format!("Push Git commits to remote{suf}")));
    }
    let why = is_one_way_shell(cmd)?;
    if why.contains("git push") && action_auto_allowed(state_path, hive, "git_push") { return None; }
    if is_hive_restart_shell(cmd).is_some() { return (!action_auto_allowed(state_path, hive, "restart_hive")).then(|| ("restart_hive", why.into(), why.into())); }
    Some((if why.starts_with("outbound email/message") { "outbound_message" } else { "one_way_door" }, why.into(), why.into()))
}
enum PollRow { Found(Value), Missing, Unreachable }
fn fetch_approval(hive: Hive, aid: &str) -> PollRow {
    if let Ok(v) = hive("GET", &format!("/api/approvals/{}", urlencode(aid)), None) { if v.is_object() && (v["id"].as_str() == Some(aid) || v["status"].is_string()) { return PollRow::Found(v); } }
    match hive("GET", "/api/approvals", None) {
        Ok(list) => if let Some(arr) = list.as_array() { arr.iter().find(|r| r["id"].as_str() == Some(aid)).cloned().map_or(PollRow::Missing, PollRow::Found) }
            else if list.is_object() && list["id"].as_str() == Some(aid) { PollRow::Found(list) } else { PollRow::Unreachable },
        Err(_) => PollRow::Unreachable,
    }
}
enum Decision { Allow, Deny(Value), Pending }
fn waiting_deny(agy: bool, why: &str) -> Value { deny_pretool(agy, format!("Waiting for your 1-click approval in Hive's floating HUD ({why}) — click Approve there and retry, or confirm here.")) }
fn interpret_row(state_path: &Path, session: &str, hash: &str, aid: &str, row: &Value, agy: bool) -> Decision {
    let note = ["comment", "note", "reason"].into_iter().find_map(|k| row[k].as_str().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("");
    let fmt = |base: &str| if note.is_empty() { format!("{base}.") } else { format!("{base}: {note}") };
    match row["status"].as_str().unwrap_or("pending").trim().to_ascii_lowercase().as_str() {
        "approved" | "used" if !hook_state::is_approval_consumed(state_path, session, aid) => { hook_state::mark_approval_consumed(state_path, session, hash, aid); Decision::Allow }
        "approved" | "used" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Pending }
        "denied" | "dismissed" | "expired" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner denied in Hive Approval HUD"))) }
        "commented" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner commented in Hive Approval HUD"))) }
        "resolved_by_owner" => { hook_state::clear_pending_approval(state_path, session, hash); Decision::Deny(deny_pretool(agy, fmt("Owner already completed this action directly in Hive — do not re-run it"))) }
        _ => Decision::Pending,
    }
}
// @hive-rule:R297
pub(super) fn gate_shell_command(state_path: &Path, hive: Hive, agy: bool, harness: &str, session: &str, cmd: &str) -> Option<Value> {
    gate_shell_command_with(state_path, hive, agy, harness, session, cmd, POLL)
}
pub(super) fn gate_shell_command_with(state_path: &Path, hive: Hive, agy: bool, harness: &str, session: &str, cmd: &str, poll: (Duration, Duration, usize)) -> Option<Value> {
    let (interval, budget, max_polls) = poll;
    let (action, why, summary) = classify_gated_shell(state_path, hive, cmd)?;
    let hash = payload_hash(session, cmd);
    let mut aid = hook_state::pending_approval(state_path, session, &hash).filter(|id| !hook_state::is_approval_consumed(state_path, session, id));
    if let Some(existing) = aid.clone() {
        match fetch_approval(hive, &existing) {
            PollRow::Found(row) => match interpret_row(state_path, session, &hash, &existing, &row, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => {} }
            PollRow::Missing => { hook_state::clear_pending_approval(state_path, session, &hash); aid = None; }
            PollRow::Unreachable => return Some(waiting_deny(agy, &why)),
        }
    }
    let aid = match aid {
        Some(existing) => existing,
        None => {
            let body = json!({"session": session_ref(harness, session), "tool": "shell", "action": action, "summary": summary, "detail": cmd.trim(), "payload_hash": hash, "target_app": harness_label(harness), "target_url": ""});
            let Ok(res) = hive("POST", "/api/approvals", Some(&body)) else { return Some(waiting_deny(agy, &why)); };
            if res["allowed"] == true || res["always_allowed"] == true { return None; }
            let Some(id) = res["id"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from) else { return Some(waiting_deny(agy, &why)); };
            match interpret_row(state_path, session, &hash, &id, &res, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => { hook_state::set_pending_approval(state_path, session, &hash, &id); id } }
        }
    };
    let (deadline, mut polls) = (Instant::now() + budget, 0usize);
    while let PollRow::Found(row) = fetch_approval(hive, &aid) {
        match interpret_row(state_path, session, &hash, &aid, &row, agy) { Decision::Allow => return None, Decision::Deny(v) => return Some(v), Decision::Pending => {} }
        polls += 1;
        if polls >= max_polls || Instant::now() >= deadline { break; }
        if !interval.is_zero() { std::thread::sleep(interval.min(deadline.saturating_duration_since(Instant::now()))); }
    }
    Some(waiting_deny(agy, &why))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, io::{Read, Write}, net::TcpListener, sync::{Arc, Mutex}};
    #[test]
    fn approval_gate_covers_sha256_approve_deny_replay_cache_and_http_server() {
        assert_eq!((sha256_hex(b"").as_str(), sha256_hex(b"abc").as_str()), ("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(payload_hash("s1", "git   push \\\n --force"), payload_hash("s1", "git push --force"));
        let st = std::env::temp_dir().join(format!("hive-apr-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&st);
        let (polls, posts) = (RefCell::new(0usize), RefCell::new(Vec::<Value>::new()));
        let approve_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if m == "POST" && p == "/api/approvals" { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); return Ok(json!({"id": format!("apr-{}", posts.borrow().len()), "status": "pending"})); }
            if p == "/api/approvals/apr-1" { *polls.borrow_mut() += 1; return Ok(json!({"id": "apr-1", "status": if *polls.borrow() >= 2 { "approved" } else { "pending" }})); }
            Ok(if p == "/api/approvals/apr-2" { json!({"id": "apr-2", "status": "pending"}) } else { json!([]) })
        };
        assert!(gate_shell_command_with(&st, &approve_hive, true, "antigravity", "s-ok", "git push --force origin main", (Duration::ZERO, Duration::from_secs(1), 3)).is_none());
        assert_eq!((posts.borrow().len(), posts.borrow()[0]["tool"].as_str(), posts.borrow()[0]["action"].as_str(), posts.borrow()[0]["payload_hash"].as_str().unwrap().len()), (1, Some("shell"), Some("destructive_shell"), 64));
        assert!(gate_shell_command_with(&st, &approve_hive, true, "antigravity", "s-ok", "git push --force origin main", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Hive's floating HUD") && posts.borrow().len() == 2);
        let (state, rposts) = (RefCell::new("pending"), RefCell::new(0usize));
        let retry_hive = |m: &str, p: &str, _: Option<&Value>| Ok(if m == "POST" { *rposts.borrow_mut() += 1; json!({"id":"apr-c","status":"pending"}) } else if p == "/api/approvals/apr-c" { json!({"id":"apr-c","status": *state.borrow()}) } else { json!([]) });
        assert!(gate_shell_command_with(&st, &retry_hive, true, "antigravity", "s-r", "killall HiveIDE", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
        *state.borrow_mut() = "approved";
        assert!(gate_shell_command_with(&st, &retry_hive, true, "antigravity", "s-r", "killall HiveIDE", (Duration::ZERO, Duration::ZERO, 1)).is_none() && *rposts.borrow() == 1);
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-cm","status":"commented","comment":"Try dry-run"})), true, "antigravity", "s-cm", "rm -rf ~/Documents", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Try dry-run"));
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"apr-ro","status":"resolved_by_owner"})), true, "antigravity", "s-ro", "killall HiveIDE", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("already completed"));
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Ok(json!({"id":"","status":"approved","always_allowed":true})), true, "antigravity", "s-aa", "killall HiveIDE", (Duration::ZERO, Duration::ZERO, 1)).is_none());
        assert!(gate_shell_command_with(&st, &|_: &str, _: &str, _: Option<&Value>| Err("offline".into()), true, "antigravity", "s-off", "rm -rf ~/Documents", (Duration::ZERO, Duration::ZERO, 1)).unwrap()["reason"].as_str().unwrap().contains("Waiting for your 1-click approval"));
        let (listener, log) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(Mutex::new(Vec::<(String, String, Value)>::new())));
        let (addr, log_s) = (listener.local_addr().unwrap(), Arc::clone(&log));
        let srv = std::thread::spawn(move || {
            let mut n_get = 0usize;
            for stream in listener.incoming().take(7) {
                let Ok(mut s) = stream else { break };
                let (mut buf, mut raw) = ([0u8; 4096], String::new()); let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                while let Ok(n) = s.read(&mut buf) { if n == 0 { break; } raw.push_str(&String::from_utf8_lossy(&buf[..n])); if let Some((h, b)) = raw.split_once("\r\n\r\n") { if b.len() >= h.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok())).unwrap_or(0) { break; } } }
                let mut it = raw.lines().next().unwrap_or("").split_whitespace();
                let (m, p, body): (String, String, Value) = (it.next().unwrap_or("").into(), it.next().unwrap_or("").into(), serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null));
                log_s.lock().unwrap().push((m.clone(), p.clone(), body.clone()));
                let (code, resp) = match (m.as_str(), p.as_str()) {
                    ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("force") => ("200 OK", json!({"id":"apr-h1","status":"pending"})),
                    ("GET", "/api/approvals/apr-h1") => { n_get += 1; ("200 OK", json!({"id":"apr-h1","status": if n_get >= 2 { "approved" } else { "pending" }})) }
                    ("POST", "/api/approvals") if body["detail"].as_str().unwrap_or("").contains("src") => ("200 OK", json!({"id":"apr-h2","status":"denied","comment":"Keep src intact"})),
                    ("POST", "/api/approvals") => ("200 OK", json!({"id":"apr-h3","status":"pending"})),
                    ("GET", "/api/approvals/apr-h3") => ("404 Not Found", json!({"error":"no such route"})),
                    ("GET", "/api/approvals") => ("200 OK", json!([{"id":"apr-h3","status":"used"}])),
                    _ => ("404 Not Found", json!({"error":"not found"})),
                };
                let out = resp.to_string();
                let _ = s.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes());
            }
        });
        let conf = hive_protocol::Conf { server: format!("http://{addr}"), token: "tok".into(), id: "n1".into() };
        let http_hive = |m: &str, p: &str, b: Option<&Value>| match hive_protocol::call(&conf, m, p, b, 2)? { (200, v) => Ok(v), (_, v) => Err(v["error"].as_str().unwrap_or("err").into()) };
        assert!(gate_shell_command_with(&st, &http_hive, true, "antigravity", "h1", "git push --force origin main", (Duration::from_millis(5), Duration::from_secs(2), 4)).is_none());
        let d = gate_shell_command_with(&st, &http_hive, false, "claude", "h2", "rm -rf ./src", (Duration::from_millis(5), Duration::from_secs(2), 2)).unwrap();
        assert_eq!((d["decision"].as_str(), d["reason"].as_str().unwrap().contains("Keep src intact")), (Some("block"), true));
        assert!(gate_shell_command_with(&st, &http_hive, true, "antigravity", "h3", "sendmail boss@example.com", (Duration::from_millis(5), Duration::from_secs(2), 2)).is_none());
        let _ = srv.join();
        let reqs = log.lock().unwrap();
        assert!(reqs.iter().any(|(m, p, b)| m == "POST" && p == "/api/approvals" && b["tool"] == "shell") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals/apr-h1") && reqs.iter().any(|(m, p, _)| m == "GET" && p == "/api/approvals"));
        let _ = std::fs::remove_file(&st);
    }
}
