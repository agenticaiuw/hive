use super::accounts::cache;
use super::cli_download::get_claude;
use super::cli_fetch::found;
use super::login::{extract_url, is_code, lines, spawn_login};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

pub use super::accounts::{accounts_status, label, probe_account, probe_account_swr, set_default_account};
pub use super::cli_download::fetch;
pub(crate) use super::cli_download::{get_codex, update_managed_clis};
#[cfg(test)]
pub(crate) use super::cli_download::version_needs_update;
pub use super::cli_fetch::{
    engine, engine_bin, engine_env, exe, find_bin, normalize_engine, pick_newer_cli,
};
pub(crate) use super::cli_fetch::home;
pub use super::login::{start_account_login, submit_account_code};
pub use super::window::{window, Closed, Window};

pub trait Ui: Sync {
    fn show(&self, step: Value);
    fn engine(&self, found: &Value) -> String;
    fn pasted(&self) -> Option<String>;
}

pub fn run(state: &Path, ui: &dyn Ui, install: &dyn Fn(&Path) -> Result<(), String>) -> Result<String, String> {
    std::fs::create_dir_all(state.join("bin")).map_err(|e| format!("Couldn't make {}: {e}", state.display()))?;
    let eng = if state.join("engine").exists() {
        engine(state)
    } else {
        let have: Vec<_> = ["claude", "codex"].iter().map(|n| (*n, found(n))).collect();
        let chosen = ui.engine(&json!(have
            .iter()
            .map(|(n, f)| (n.to_string(), json!(f.is_some())))
            .collect::<serde_json::Map<_, _>>()));
        if let Some((_, Some((bin, h)))) = have.into_iter().find(|(n, _)| *n == chosen) {
            if let Some(b) = bin {
                std::fs::write(state.join("engine-bin"), b.to_string_lossy().as_bytes()).ok();
            }
            std::fs::write(state.join("engine-home"), h).ok();
        }
        chosen
    };
    std::fs::write(state.join("engine"), &eng).map_err(|e| e.to_string())?;
    let own = state.join("engine-bin").exists();
    if eng == "claude" {
        if !own {
            get_claude(state, ui)?;
        }
        sign_in_claude(state, ui)?;
    } else {
        if !own {
            get_codex(state, ui)?;
        }
        sign_in_codex(state, ui)?;
    }
    ui.show(json!({ "step": "starting" }));
    install(state)?;
    for _ in 0..60 {
        if ureq::get(&format!("{}/health", dashboard().trim_end_matches('/'))).timeout(Duration::from_secs(1)).call().is_ok() {
            return Ok(dashboard());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(dashboard())
}

pub fn codex_signed_in(state: &Path) -> bool {
    engine_env(state, "codex")
        .first()
        .map(|(_, h)| PathBuf::from(h))
        .unwrap_or_else(|| home().join(".codex"))
        .join("auth.json")
        .exists()
}

pub fn claude_signed_in(state: &Path) -> bool {
    probe_account(state, "claude").1
}

pub(crate) fn sign_in_codex(state: &Path, ui: &dyn Ui) -> Result<(), String> {
    sign_in_ui(state, "codex", ui)
}

fn sign_in_claude(state: &Path, ui: &dyn Ui) -> Result<(), String> {
    sign_in_ui(state, "claude", ui)
}

fn sign_in_ui(state: &Path, id: &str, ui: &dyn Ui) -> Result<(), String> {
    if probe_account(state, id).1 {
        return Ok(());
    }
    let mut child = spawn_login(state, id, &engine_bin(state, id))?;
    let (mut stdin, rx, mut url, mut code) = (child.stdin.take(), lines(&mut child), String::new(), String::new());
    if id == "claude" {
        ui.show(json!({ "step": "signin", "engine": "claude" }));
    }
    while child.try_wait().ok().flatten().is_none() {
        while let Ok(l) = rx.try_recv() {
            if url.is_empty() {
                if let Some(u) = extract_url(&l) {
                    url = u;
                    if id == "claude" {
                        ui.show(json!({ "step": "signin", "engine": "claude", "url": url }));
                    }
                }
            }
            if id == "codex" && is_code(&l) {
                code = l;
            }
            if id == "codex" && !url.is_empty() && !code.is_empty() {
                ui.show(json!({ "step": "signin", "engine": "codex", "url": url, "code": code }));
            }
        }
        if let (Some(c), Some(i)) = (ui.pasted(), stdin.as_mut()) {
            writeln!(i, "{}", c.trim()).ok();
            i.flush().ok();
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
    if probe_account(state, id).1 {
        Ok(())
    } else {
        Err(format!("{} sign-in didn't finish.", label(id)))
    }
}

pub struct Terminal { pasted: Mutex<Option<mpsc::Receiver<String>>>, last: Mutex<String> }
impl Default for Terminal { fn default() -> Self { Self::new() } }
impl Terminal { pub fn new() -> Terminal { Terminal { pasted: Mutex::new(None), last: Mutex::new(String::new()) } } }
impl Ui for Terminal {
    fn show(&self, v: Value) {
        let mut last = self.last.lock().unwrap();
        let line = match (v["step"].as_str().unwrap_or(""), v["engine"].as_str()) {
            ("download", _) => format!("Downloading {} ({} MB)…", v["label"].as_str().unwrap_or(""), v["done"].as_u64().unwrap_or(0) >> 20),
            ("signin", Some("codex")) if v["code"].is_string() => format!("Sign in to ChatGPT: {} (code {})", v["url"].as_str().unwrap_or(""), v["code"].as_str().unwrap_or("")),
            ("signin", Some("claude")) if v["url"].is_string() => format!("Sign in to Claude: {}", v["url"].as_str().unwrap_or("")),
            ("starting", _) => "Signed in. Starting Hive Server…".into(),
            _ => return,
        };
        if *last != line { eprintln!("{line}"); *last = line; }
    }
    fn engine(&self, _: &Value) -> String {
        if let Ok(e) = std::env::var("HIVE_ENGINE") { return if e == "claude" { e } else { "codex".into() }; }
        eprint!("Which AI? (1=Codex, 2=Claude): ");
        let mut l = String::new(); let _ = std::io::stdin().read_line(&mut l);
        if l.trim() == "2" { "claude".into() } else { "codex".into() }
    }
    fn pasted(&self) -> Option<String> {
        self.pasted.lock().unwrap().get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || { for l in std::io::stdin().lock().lines().map_while(Result::ok) { if !l.trim().is_empty() { tx.send(l).ok(); } } });
            rx
        }).try_recv().ok()
    }
}

pub(super) fn ready(state: &Path) -> bool {
    let e = engine(state);
    engine_bin(state, &e).exists()
        && (if e == "claude" { claude_signed_in(state) } else { codex_signed_in(state) })
        && state.join("engine").exists()
}

pub fn dashboard() -> String {
    format!("http://{}/", std::env::var("HIVE_ADDR").unwrap_or_else(|_| "127.0.0.1:8790".into()))
}
