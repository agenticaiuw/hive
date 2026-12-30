use crate::hive::NO_HOOKS;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn unique_tag() -> String {
    format!("{}-{}", std::process::id(), TEMP_SEQ.fetch_add(1, Ordering::Relaxed))
}

pub(super) type AgyEnvResult = Result<(Option<PathBuf>, Vec<(String, String)>), String>;

pub fn worker_hook_settings() -> String {
    if crate::hive::Hive::test_engine_isolated() || std::env::var_os("HIVE_DISABLE_HOOKS").is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false")) { return NO_HOOKS.into(); }
    let bin = if cfg!(target_os = "macos") && Path::new("/Applications/Hive.app/Contents/MacOS/hive").exists() {
        Some("/Applications/Hive.app/Contents/MacOS/hive".to_string())
    } else {
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("hive"))).filter(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned())
    };
    let Some(b) = bin else { return NO_HOOKS.into(); };
    json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":format!("\"{b}\" hook claude PreToolUse"),"timeout":15}]}]}}).to_string()
}

pub const DEFAULT_SHARED_SCCACHE_DIR: &str = "/var/cache/hive-sccache";
pub const DEFAULT_SCCACHE_CACHE_SIZE: &str = "4G";

#[derive(Debug, Clone)]
pub struct BuildEnvConfig {
    pub sccache_bin: Option<PathBuf>,
    pub shared_sccache_dir: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub cpu_count: usize,
    pub is_linux: bool,
}

fn is_exec_file(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    if !m.is_file() { return false; }
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; m.permissions().mode() & 0o111 != 0 }
    #[cfg(not(unix))]
    { true }
}

pub fn find_sccache_in(path_var: Option<&std::ffi::OsStr>, extra: &[PathBuf]) -> Option<PathBuf> {
    let bin = if cfg!(windows) { "sccache.exe" } else { "sccache" };
    if let Some(paths) = path_var {
        if let Some(found) = std::env::split_paths(paths).filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(bin)).find(|c| is_exec_file(c)) {
            return Some(found);
        }
    }
    extra.iter().find(|p| is_exec_file(p)).cloned()
}

fn detect_sccache_bin(env: &[(String, String)]) -> Option<PathBuf> {
    let get = |k: &str| env.iter().rev().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    let path = get("PATH").map(std::ffi::OsString::from);
    let home = get("HOME").or_else(|| get("USERPROFILE")).unwrap_or("");
    let mut extra: Vec<PathBuf> = if cfg!(unix) {
        ["/usr/local/bin/sccache", "/opt/homebrew/bin/sccache", "/usr/bin/sccache", "/usr/local/cargo/bin/sccache"].into_iter().map(PathBuf::from).collect()
    } else { vec![] };
    if !home.is_empty() { extra.push(PathBuf::from(home).join(if cfg!(windows) { ".cargo\\bin\\sccache.exe" } else { ".cargo/bin/sccache" })); }
    find_sccache_in(path.as_deref(), &extra)
}

fn dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() { return false; }
    let probe = dir.join(format!(".hive-sccache-probe-{}", unique_tag()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).map(|_| { let _ = std::fs::remove_file(&probe); true }).unwrap_or(false)
}

pub fn compute_build_env(existing: &[(String, String)], cfg: &BuildEnvConfig) -> Vec<(String, String)> {
    let get = |k: &str| existing.iter().rev().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
    let unset = |k: &str| get(k).is_none_or(|v| v.trim().is_empty());
    let mut out = Vec::new();
    if get("RUSTC_WRAPPER").is_none() {
        if let Some(bin) = cfg.sccache_bin.as_ref().filter(|p| is_exec_file(p)) {
            out.push(("RUSTC_WRAPPER".into(), bin.to_string_lossy().into_owned()));
            if unset("SCCACHE_DIR") {
                let dir = cfg.shared_sccache_dir.as_ref().filter(|d| dir_writable(d)).cloned().unwrap_or_else(|| {
                    let fb = cfg.state_dir.join("sccache");
                    let _ = std::fs::create_dir_all(&fb);
                    fb
                });
                out.push(("SCCACHE_DIR".into(), dir.to_string_lossy().into_owned()));
            }
            if unset("SCCACHE_CACHE_SIZE") { out.push(("SCCACHE_CACHE_SIZE".into(), DEFAULT_SCCACHE_CACHE_SIZE.into())); }
            if unset("CARGO_INCREMENTAL") { out.push(("CARGO_INCREMENTAL".into(), "0".into())); }
        }
    }
    if cfg.is_linux && (1..=2).contains(&cfg.cpu_count) && unset("CARGO_BUILD_JOBS") {
        out.push(("CARGO_BUILD_JOBS".into(), cfg.cpu_count.to_string()));
    }
    out
}

pub fn build_env_for_host(state: &Path, caller_env: &[(String, String)]) -> Vec<(String, String)> {
    let mut combined: Vec<(String, String)> = std::env::vars().collect();
    combined.extend(caller_env.iter().cloned());
    let cfg = BuildEnvConfig {
        sccache_bin: detect_sccache_bin(&combined),
        shared_sccache_dir: cfg!(unix).then(|| PathBuf::from(DEFAULT_SHARED_SCCACHE_DIR)),
        state_dir: state.to_path_buf(),
        cpu_count: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        is_linux: cfg!(target_os = "linux"),
    };
    compute_build_env(&combined, &cfg)
}

pub fn base_cmd(cmd: &str, env: &[(String, String)], cwd: &Path) -> Command {
    let mut c = Command::new(cmd);
    c.envs(env.iter().cloned()).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if crate::hive::Hive::test_engine_isolated() { c.env("HIVE_DISABLE_HOOKS", "1"); }
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    c
}

pub(super) fn worker_cmd(cmd: &str, env: &[(String, String)], src_env: &[(String, String)], cwd: &Path, state: &Path) -> Command {
    let mut c = base_cmd(cmd, env, cwd);
    c.envs(crate::hive::warm_pool::shared_for_state(state).cached_build_env(src_env));
    c
}

pub fn agy_env(
    state: &Path,
    env: &[(String, String)],
    token: &str,
    mcp_url: Option<&str>,
) -> AgyEnvResult {
    crate::hive::warm_pool::prepare_ephemeral_agy_home(state, env, token, mcp_url)
}
