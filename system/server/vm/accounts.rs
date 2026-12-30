use super::cli_fetch::{engine, engine_env, find_bin, no_window, normalize_engine};
use super::setup::codex_signed_in;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct PendingLogin {
    pub(super) info: Arc<Mutex<Value>>,
    pub(super) stdin: Arc<Mutex<Option<std::process::ChildStdin>>>,
}

#[derive(Clone)]
pub(super) struct ProbeEntry {
    installed: bool,
    ok: bool,
    detail: String,
    at: Instant,
    refreshing: bool,
}

pub(super) type ProbeCache = Mutex<std::collections::HashMap<(PathBuf, String), ProbeEntry>>;
const PROBE_TTL: Duration = Duration::from_secs(60);

pub(super) fn cache() -> &'static ProbeCache {
    static C: std::sync::OnceLock<ProbeCache> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(Default::default()))
}

pub(super) fn logins() -> &'static Mutex<std::collections::HashMap<String, PendingLogin>> {
    static L: std::sync::OnceLock<Mutex<std::collections::HashMap<String, PendingLogin>>> = std::sync::OnceLock::new();
    L.get_or_init(|| Mutex::new(Default::default()))
}

pub fn label(id: &str) -> &'static str {
    match id { "claude" => "Claude Code", "antigravity" => "Antigravity", _ => "Codex" }
}

fn probe_account_sync(state: &Path, id: &str) -> (bool, bool, String) {
    static PROBE_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    let _seq = PROBE_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = cache().lock().unwrap().get(&(state.to_path_buf(), id.into())).cloned() {
        if e.ok && e.at.elapsed() < PROBE_TTL { return (e.installed, e.ok, e.detail); }
    }
    let res = if let Some(bin) = find_bin(state, id) {
        let (ok, det) = match id {
            "codex" => { let s = codex_signed_in(state); (s, if s { "Signed in on server".into() } else { "Not signed in".into() }) }
            "claude" => {
                let o = no_window(Command::new(&bin).args(["auth", "status", "--json"]).envs(engine_env(state, "claude"))).stdin(Stdio::null()).output().ok();
                let v = o.as_ref().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());
                if v.as_ref().is_some_and(|v| v["loggedIn"] == true) {
                    (true, format!("Signed in on server ({})", v.as_ref().and_then(|v| v["subscriptionType"].as_str()).unwrap_or("active")))
                } else { (false, "Not signed in".into()) }
            }
            "antigravity" => {
                let mut ok = false;
                #[cfg(test)]
                let skip_probe = !bin.starts_with(state);
                #[cfg(not(test))]
                let skip_probe = false;
                if !skip_probe {
                    for attempt in 0..2 {
                        let o = no_window(Command::new(&bin).arg("usage").env("BROWSER", "/usr/bin/false")).stdin(Stdio::null()).output().ok();
                        let t = o.as_ref().map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).to_ascii_lowercase()).unwrap_or_default();
                        let auth_err = t.contains("please sign in") || t.contains("authentication required") || t.contains("not signed in") || t.contains("unauthenticated");
                        if o.as_ref().is_some_and(|o| o.status.success()) && !auth_err { ok = true; break; }
                        if auth_err || attempt == 1 { break; }
                        std::thread::sleep(Duration::from_millis(1200));
                    }
                }
                (ok, if ok { "Signed in on server".into() } else { "Not signed in".into() })
            }
            _ => (false, "Unknown provider".into()),
        };
        (true, ok, det)
    } else {
        (false, false, "Not installed on server".into())
    };
    cache().lock().unwrap().insert((state.to_path_buf(), id.into()), ProbeEntry { installed: res.0, ok: res.1, detail: res.2.clone(), at: Instant::now(), refreshing: false });
    res
}

pub fn probe_account(state: &Path, id: &str) -> (bool, bool, String) {
    if let Some(e) = cache().lock().unwrap().get(&(state.to_path_buf(), id.into())).cloned() {
        let ttl = if e.ok { PROBE_TTL } else { Duration::from_secs(3) };
        if e.at.elapsed() < ttl { return (e.installed, e.ok, e.detail); }
    }
    probe_account_sync(state, id)
}

pub fn probe_account_swr(state: &Path, id: &str) -> (bool, bool, String) {
    let cached = {
        let mut g = cache().lock().unwrap();
        g.get_mut(&(state.to_path_buf(), id.into())).map(|e| {
            let spawn = e.at.elapsed() >= PROBE_TTL && !e.refreshing;
            if spawn { e.refreshing = true; }
            (e.installed, e.ok, e.detail.clone(), spawn)
        })
    };
    if let Some((inst, ok, det, spawn)) = cached {
        if spawn {
            let (st_c, id_c) = (state.to_path_buf(), id.to_string());
            std::thread::spawn(move || { let _ = probe_account_sync(&st_c, &id_c); });
        }
        return (inst, ok, det);
    }
    probe_account_sync(state, id)
}

pub fn accounts_status(state: &Path) -> Value {
    let def = engine(state);
    let probed: Vec<(&str, (bool, bool, String))> = std::thread::scope(|sc| {
        ["codex", "claude", "antigravity"].into_iter()
            .map(|id| (id, sc.spawn(move || probe_account_swr(state, id))))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(id, j)| (id, j.join().unwrap_or((false, false, "Probe failed".into()))))
            .collect()
    });
    let accounts: Vec<Value> = probed.into_iter().map(|(id, (installed, signed_in, detail))| {
        let (dm, de) = crate::hive::provider_default(id).unwrap_or(("", ""));
        let login = logins().lock().unwrap().get(id).map(|s| s.info.lock().unwrap().clone()).filter(|l| !(signed_in && l["state"] == "pending"));
        json!({"id": id, "label": label(id), "installed": installed, "signed_in": signed_in, "default": def == id, "default_model": dm, "default_effort": de, "detail": detail, "login": login})
    }).collect();
    json!({"default": def, "accounts": accounts})
}

pub fn set_default_account(state: &Path, raw: &str) -> Result<Value, String> {
    let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
    let (inst, signed, _) = probe_account(state, id);
    if !inst {
        return Err(format!("{} is not installed on this Hive Server.", label(id)));
    }
    if !signed {
        return Err(format!("Sign in to {} on this Hive Server first.", label(id)));
    }
    std::fs::write(state.join("engine"), id).map_err(|e| e.to_string())?;
    Ok(accounts_status(state))
}
