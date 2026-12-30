use super::parse::is_windows_drive_path;
use crate::http::Res;
use serde_json::json;
use std::path::PathBuf;

fn lexically_normalize(path: &str) -> String {
    let slash = path.replace('\\', "/");
    let leading_slash = slash.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in slash.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if !leading_slash {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if leading_slash { format!("/{}", parts.join("/")) } else { parts.join("/") }
}

fn matches_blocked_rules(normalized: &str) -> bool {
    let low = normalized.to_ascii_lowercase();
    if low == "/proc" || low.starts_with("/proc/") || low == "/sys" || low.starts_with("/sys/") || low == "/dev" || low.starts_with("/dev/") {
        return true;
    }
    if low.contains("/.ssh/id_")
        || low.starts_with("~/.ssh/id_")
        || low.contains("/.ssh/authorized_keys")
        || low.starts_with("~/.ssh/authorized_keys")
        || low.contains("hive-github")
    {
        return true;
    }
    if low == "/var/lib/hive/tokens" || low.starts_with("/var/lib/hive/tokens/") {
        return true;
    }
    let fname = low.rsplit('/').next().unwrap_or("");
    if matches!(
        fname,
        "hive.db" | "hive.db-wal" | "hive.db-shm" | "creds.json" | "phone-token" | "pair-code.json" | ".env" | ".env.local"
    ) {
        return true;
    }
    if fname.starts_with(".env.") && !matches!(fname, ".env.example" | ".env.sample" | ".env.template") {
        return true;
    }
    false
}

pub(in crate::api) fn is_blocked_fs_path(path: &str) -> bool {
    let raw_slash = path.replace('\\', "/");
    let norm = lexically_normalize(&raw_slash);
    matches_blocked_rules(&raw_slash) || matches_blocked_rules(&norm)
}

pub(super) fn check_security(clean_path: &str) -> Result<(), (u16, &'static str)> {
    if clean_path.contains('\0') {
        return Err((400, "Invalid path."));
    }
    if let Some(rest) = clean_path.strip_prefix("/api/files/") {
        if rest.is_empty() || rest.contains('\\') {
            return Err((400, "Invalid /api/files path."));
        }
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() > 2 || segs.iter().any(|seg| seg.is_empty() || *seg == "." || *seg == ".." || seg.starts_with('.')) {
            return Err((400, "Invalid /api/files path."));
        }
        return Ok(());
    }
    if is_blocked_fs_path(clean_path) {
        return Err((403, "Access to this sensitive or restricted path is blocked."));
    }
    Ok(())
}

pub(super) fn normalize_safe_relative(rel: &str) -> Result<String, (u16, &'static str)> {
    let slash = rel.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in slash.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err((403, "Path traversal outside root is blocked."));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err((400, "Invalid relative path."));
    }
    let norm = parts.join("/");
    if is_blocked_fs_path(&norm) {
        return Err((403, "Access to this sensitive or restricted path is blocked."));
    }
    Ok(norm)
}

pub(super) fn expand_local_path(clean_path: &str) -> PathBuf {
    if let Some(rest) = clean_path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(rest);
            }
        }
    }
    PathBuf::from(clean_path)
}

pub(super) fn join_root_rel(root: &str, norm_rel: &str) -> String {
    if is_windows_drive_path(root) && root.contains('\\') {
        format!("{}\\{}", root.trim_end_matches(['\\', '/']), norm_rel.replace('/', "\\"))
    } else {
        format!("{}/{}", root.trim_end_matches('/'), norm_rel)
    }
}

pub(super) fn err_with_path(status: u16, msg: &str, path: &str) -> Res {
    Res::new(status, "application/json", json!({ "error": msg, "path": path }).to_string())
}
