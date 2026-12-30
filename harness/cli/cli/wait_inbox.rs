//! `hive wait-inbox` and `hive wait` subcommand implementations and dirty-file heartbeat watcher.
use crate::harness::{self, mcp};

#[derive(Debug, PartialEq, Eq)]
pub enum WaitHeartbeat { Continue, Messages, Conflict, Transferred }

#[derive(Debug, PartialEq, Eq)]
pub enum WaitOutcome { Dirty(String, i64), Messages, Conflict, Transferred, Timeout }

pub fn classify_inbox_poll(v: &serde_json::Value, primary: bool) -> WaitHeartbeat {
    if harness::hook_state::inbox_ownership_transferred(v) {
        WaitHeartbeat::Transferred
    } else if !primary && v["coordinator_conflict"] == true {
        WaitHeartbeat::Conflict
    } else if v["messages"].as_array().is_some_and(|m| !m.is_empty()) {
        WaitHeartbeat::Messages
    } else {
        WaitHeartbeat::Continue
    }
}

struct PidFileGuard(Vec<std::path::PathBuf>);
impl Drop for PidFileGuard {
    fn drop(&mut self) {
        for p in &self.0 { let _ = std::fs::remove_file(p); }
    }
}

fn write_wait_inbox_pids(sids: &[String]) -> PidFileGuard {
    let Some(dir) = hive_protocol::conf_path("inbox-dirty").parent().map(std::path::Path::to_path_buf) else {
        return PidFileGuard(Vec::new());
    };
    let _ = std::fs::create_dir_all(&dir);
    let pid = std::process::id().to_string();
    PidFileGuard(sids.iter().filter_map(|s| {
        let safe: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
        (!safe.is_empty()).then(|| dir.join(format!("wait-inbox-{safe}.pid"))).filter(|p| std::fs::write(p, &pid).is_ok())
    }).collect())
}

fn read_inbox_dirty_ts(path: &std::path::Path, sid: &str) -> i64 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get(sid).and_then(|x| x.as_i64()))
        .unwrap_or(0)
}

#[cfg(test)]
pub fn wait_for_inbox_dirty_any(path: &std::path::Path, sids: &[String], timeout_secs: u64) -> Option<(String, i64)> {
    match wait_for_inbox_dirty_with_heartbeat(path, sids, timeout_secs, 45, || WaitHeartbeat::Continue) {
        WaitOutcome::Dirty(sid, ts) => Some((sid, ts)),
        _ => None,
    }
}

pub fn wait_for_inbox_dirty_with_heartbeat(
    path: &std::path::Path,
    sids: &[String],
    timeout_secs: u64,
    hb_secs: u64,
    mut on_hb: impl FnMut() -> WaitHeartbeat,
) -> WaitOutcome {
    let bases: Vec<(String, i64)> = sids.iter().map(|s| (s.clone(), read_inbox_dirty_ts(path, s))).collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    let hb_every = std::time::Duration::from_secs(hb_secs.max(1));
    let mut next_hb = std::time::Instant::now();
    while std::time::Instant::now() < deadline {
        for (sid, base) in &bases {
            let cur = read_inbox_dirty_ts(path, sid);
            if cur > *base { return WaitOutcome::Dirty(sid.clone(), cur); }
        }
        if std::time::Instant::now() >= next_hb {
            match on_hb() {
                WaitHeartbeat::Conflict => return WaitOutcome::Conflict,
                WaitHeartbeat::Transferred => return WaitOutcome::Transferred,
                WaitHeartbeat::Messages => return WaitOutcome::Messages,
                WaitHeartbeat::Continue => {}
            }
            next_hb = std::time::Instant::now() + hb_every;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    WaitOutcome::Timeout
}

pub fn run_wait_inbox(args: &[String], fail: fn(String) -> !) {
    let mut sids: Vec<String> = args.iter().skip(1)
        .filter(|s| !s.starts_with('-') && !s.chars().all(|c| c.is_ascii_digit()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let ov = std::env::var("HIVE_SESSION_OVERRIDE").ok()
        .map(|v| { let t = v.trim(); t.split_once(':').map(|(_, r)| r).unwrap_or(t).trim().to_string() })
        .filter(|s| !s.is_empty());
    if let Some(ref parent) = ov {
        if !sids.iter().any(|x| x == parent) { sids.push(parent.clone()); }
    }
    if sids.is_empty() { fail("usage: hive wait-inbox <session-id> [alias-id...] [--timeout <secs>]".into()); }
    let timeout = args.windows(2).find(|w| w[0] == "--timeout").and_then(|w| w[1].parse::<u64>().ok()).unwrap_or(1200).clamp(1, 3600);
    let (primary, lease_sid, lease_rt) = match &ov {
        Some(parent) => (false, parent.clone(), sids[0].clone()),
        None => (true, sids[0].clone(), sids[0].clone()),
    };
    let hb_url = format!("/api/inbox?session={}&runtime={}&primary={}&peek=1", harness::urlencode(&lease_sid), harness::urlencode(&lease_rt), u8::from(primary));
    let lp_url = format!("{hb_url}&wait=25");
    let dirty = hive_protocol::conf_path("inbox-dirty");
    let _guards = write_wait_inbox_pids(&sids);
    let stop_lp = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel::<WaitHeartbeat>();
    {
        let (stop, url) = (stop_lp.clone(), lp_url);
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                match mcp::call("GET", &url, None, 32) {
                    Ok(v) => match classify_inbox_poll(&v, primary) {
                        WaitHeartbeat::Continue => {}
                        hb => { let _ = tx.send(hb); break; }
                    },
                    Err(_) => { std::thread::sleep(std::time::Duration::from_secs(2)); }
                }
            }
        });
    }
    let outcome = wait_for_inbox_dirty_with_heartbeat(&dirty, &sids, timeout, 1, || match rx.try_recv() {
        Ok(hb) => hb,
        Err(_) => WaitHeartbeat::Continue,
    });
    stop_lp.store(true, std::sync::atomic::Ordering::Relaxed);
    match outcome {
        WaitOutcome::Dirty(sid, ts) => println!("HIVE_INBOX_NEW:{sid} {ts}"),
        WaitOutcome::Messages => println!("HIVE_INBOX_NEW:{lease_sid} 0"),
        WaitOutcome::Conflict => println!("HIVE_INBOX_CONFLICT:{lease_sid}"),
        WaitOutcome::Transferred => {
            harness::hook_state::mark_ownership_transferred(&harness::hook_state::default_path(), &[lease_sid.as_str(), lease_rt.as_str()]);
            println!("HIVE_INBOX_TRANSFERRED:{lease_sid}");
        }
        WaitOutcome::Timeout => println!("HIVE_INBOX_TIMEOUT:{}", sids[0]),
    }
}

pub fn run_wait(args: &[String], fail: fn(String) -> !) {
    let (mut task_id, mut session, mut timeout_secs) = (String::new(), String::new(), 3600u64);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--task" | "-t" if i + 1 < args.len() => { task_id = args[i + 1].clone(); i += 2; }
            "--session" | "-s" if i + 1 < args.len() => { session = args[i + 1].clone(); i += 2; }
            "--timeout" if i + 1 < args.len() => { timeout_secs = args[i + 1].parse().unwrap_or(3600); i += 2; }
            v if task_id.is_empty() && v.chars().all(|c| c.is_ascii_digit()) => { task_id = v.into(); i += 1; }
            _ => { i += 1; }
        }
    }
    if task_id.is_empty() && session.is_empty() {
        fail("usage: hive wait --task <ID> | --session <SESSION_ID> [--timeout <secs>]".into());
    }
    let query = if !task_id.is_empty() {
        format!("/api/inbox?task={}&wait=25", harness::urlencode(&task_id))
    } else {
        format!("/api/inbox?session={}&wait=25", harness::urlencode(&session))
    };
    let start = std::time::Instant::now();
    loop {
        match mcp::call("GET", &query, None, 35) {
            Ok(v) => {
                if harness::hook_state::inbox_ownership_transferred(&v) {
                    println!("HIVE_INBOX_TRANSFERRED:{}", if !session.is_empty() { &session } else { &task_id });
                    return;
                }
                let msgs = v["messages"].as_array().cloned().unwrap_or_default();
                if !msgs.is_empty() {
                    for m in msgs {
                        if let Some(txt) = m["text"].as_str() { println!("[Hive A2A] {txt}"); }
                    }
                    return;
                }
            }
            Err(e) => {
                eprintln!("Hive wait retrying: {e}");
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
        if timeout_secs > 0 && start.elapsed().as_secs() >= timeout_secs {
            eprintln!("Timed out waiting for Hive A2A message.");
            std::process::exit(124);
        }
    }
}
