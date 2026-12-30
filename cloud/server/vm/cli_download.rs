use super::cli_fetch::exe;
use super::setup::Ui;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn download_step<'a>(ui: &'a dyn Ui, label: &str) -> impl Fn(u64, Option<u64>) + 'a {
    let label = label.to_string();
    move |done, total| ui.show(json!({ "step": "download", "label": label, "done": done, "total": total }))
}

pub(crate) fn version_needs_update(current_out: &str, latest_tag: &str) -> bool {
    let norm = |s: &str| s.split(|c: char| !c.is_ascii_digit() && c != '.').filter(|p| p.contains('.')).last().unwrap_or("").trim_matches('.').to_string();
    let (cur, want) = (norm(current_out), norm(latest_tag));
    !want.is_empty() && cur != want
}

pub(crate) fn update_managed_clis(state: &Path) {
    let bin = state.join("bin");
    let managed = |n: &str| { let p = exe(&bin, n); p.is_file() && !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) };
    let cur_ver = |p: &Path| Command::new(p).arg("--version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let http_str = |u: &str| ureq::get(u).set("User-Agent", "hive").timeout(Duration::from_secs(20)).call().ok().and_then(|r| r.into_string().ok());
    if managed("codex") {
        let p = exe(&bin, "codex");
        let tag = http_str("https://api.github.com/repos/openai/codex/releases/latest").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["tag_name"].as_str().map(String::from)).unwrap_or_default();
        if version_needs_update(&cur_ver(&p), &tag) { let _ = fetch_codex(&bin, true, &|_, _| {}); }
    }
    if managed("claude") {
        let p = exe(&bin, "claude");
        if let Some(ver) = http_str("https://downloads.claude.ai/claude-code-releases/latest") {
            if version_needs_update(&cur_ver(&p), ver.trim()) { let _ = fetch_claude(&bin, true, &|_, _| {}); }
        }
    }
}

fn fetch_codex(bin: &Path, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    let target = match std::env::consts::OS { "macos" => format!("{arch}-apple-darwin.tar.gz"), "windows" => format!("{arch}-pc-windows-msvc.exe"), _ => format!("{arch}-unknown-linux-musl.tar.gz") };
    fetch_opt(bin, "codex", &format!("https://github.com/openai/codex/releases/latest/download/codex-{target}"), None, replace, progress)
}

fn fetch_claude(bin: &Path, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
    if !replace && exe(bin, "claude").exists() { return Ok(exe(bin, "claude")); }
    let base = "https://downloads.claude.ai/claude-code-releases";
    let get = |u: &str| ureq::get(u).timeout(Duration::from_secs(60)).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string());
    let ver = get(&format!("{base}/latest"))?.trim().to_string();
    let man: Value = serde_json::from_str(&get(&format!("{base}/{ver}/manifest.json"))?).map_err(|e| e.to_string())?;
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let plat = match std::env::consts::OS { "macos" => format!("darwin-{arch}"), "windows" => format!("win32-{arch}"), _ => format!("linux-{arch}") };
    let (sum, name) = (man["platforms"][&plat]["checksum"].as_str().unwrap_or(""), man["platforms"][&plat]["binary"].as_str().unwrap_or("claude"));
    if sum.len() != 64 { return Err(format!("no Claude Code build for {plat}")); }
    fetch_opt(bin, "claude", &format!("{base}/{ver}/{plat}/{name}"), Some(sum), replace, progress)
}

pub(crate) fn get_codex(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
    fetch_codex(&state.join("bin"), false, &download_step(ui, "Codex"))
}

pub(super) fn get_claude(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
    fetch_claude(&state.join("bin"), false, &download_step(ui, "Claude Code"))
}

pub fn fetch(bin: &Path, name: &str, url: &str, sha256: Option<&str>, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
    fetch_opt(bin, name, url, sha256, false, progress)
}

fn fetch_opt(bin: &Path, name: &str, url: &str, sha256: Option<&str>, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
    use sha2::Digest;
    let exe = exe(bin, name);
    if !replace && exe.exists() { return Ok(exe); }
    let part = bin.join(format!("{name}.part"));
    let r = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout_read(Duration::from_secs(60)).build().get(url).call().map_err(|e| format!("Couldn't download {name}: {e}"))?;
    let size = r.header("content-length").and_then(|n| n.parse::<u64>().ok());
    let (mut file, mut from, mut buf, mut done, mut hash, mut shown) = (std::fs::File::create(&part).map_err(|e| e.to_string())?, r.into_reader(), vec![0u8; 1 << 16], 0u64, sha2::Sha256::new(), u64::MAX);
    loop {
        let n = from.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        done += n as u64;
        if done >> 20 != shown { shown = done >> 20; progress(done, size); }
    }
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sha256.is_some_and(|w| w != got) { std::fs::remove_file(&part).ok(); return Err("checksum mismatch".into()); }
    let staged = bin.join(format!("{name}.new"));
    if url.ends_with("gz") {
        let unpack = bin.join(format!("{name}.unpack"));
        std::fs::create_dir_all(&unpack).ok();
        Command::new("tar").arg("-xzf").arg(&part).arg("-C").arg(&unpack).status().map_err(|e| e.to_string())?;
        let inner = std::fs::read_dir(&unpack).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).ok_or("empty archive")?;
        std::fs::rename(inner.path(), &staged).map_err(|e| e.to_string())?;
        std::fs::remove_dir_all(&unpack).ok();
        std::fs::remove_file(&part).ok();
    } else { std::fs::rename(&part, &staged).map_err(|e| e.to_string())?; }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).ok(); }
    std::fs::rename(&staged, &exe).map_err(|e| e.to_string())?;
    Ok(exe)
}
