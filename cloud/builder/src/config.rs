//! CLI flags, environment/config file loading, and builder identity defaults.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const DEFAULT_WORKER_URL: &str = "https://hive-releases.pages.dev";

#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(crate) worker_url: String,
    pub(crate) builder_token: String,
    pub(crate) repo_dir: PathBuf,
    pub(crate) builder_id: String,
    pub(crate) platform: String,
    pub(crate) poll_secs: u64,
}

pub(crate) fn load_env_file(path: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read_to_string(path) else { return out };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            out.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
        }
    }
    out
}

pub(crate) fn resolve_env_or_file(key: &str, files: &[HashMap<String, String>]) -> String {
    if let Ok(v) = std::env::var(key) {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    for f in files {
        if let Some(v) = f.get(key) {
            if !v.trim().is_empty() {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

pub(crate) fn default_env_maps() -> Vec<HashMap<String, String>> {
    let mut maps = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        maps.push(load_env_file(&PathBuf::from(home).join(".config/hive/ci-builder.env")));
    }
    maps.push(load_env_file(Path::new("/var/lib/hive/ci-builder.env")));
    maps
}

pub(crate) fn default_builder_id(platform: &str) -> String {
    let host = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("hostname")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .unwrap_or_else(|| "node".into());
    format!("{host}-{platform}")
}

pub(crate) fn parse_flag(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}
