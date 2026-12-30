use std::path::Path;

pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

pub fn normalize_host(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or(host).trim_start_matches('[') } else { host.split(':').next().unwrap_or(host) };
    host.trim_start_matches("www.").trim().into()
}

pub fn normalize_rel_path(raw: &str) -> String {
    let mut cur = raw.trim().to_string();
    loop {
        while let Some(rest) = cur.strip_prefix("file ") {
            cur = rest.trim().to_string();
        }
        let stripped = cur.replace('\\', "/");
        let abs = stripped.starts_with('/');
        let mut parts: Vec<&str> = Vec::new();
        for seg in stripped.split('/') {
            match seg {
                "" | "." => {}
                ".." => { parts.pop(); }
                other => parts.push(other),
            }
        }
        let next_raw = if abs { format!("/{}", parts.join("/")) } else { parts.join("/") };
        let next = next_raw.trim().to_string();
        if next == cur {
            return next;
        }
        cur = next;
    }
}

pub fn canonical_folder(raw: &str) -> String {
    let t = raw.trim().trim_end_matches(&['/', '\\'][..]);
    if t.is_empty() || t == "/" { return String::new(); }
    std::fs::canonicalize(t).map(|p| p.to_string_lossy().trim_end_matches(&['/', '\\'][..]).into()).unwrap_or_else(|_| t.into())
}

pub fn is_ephemeral_workspace_dir(folder: &str) -> bool {
    let raw_low = folder.trim().trim_matches(&['/', '\\'][..]).to_ascii_lowercase();
    if raw_low.is_empty() || matches!(raw_low.as_str(), "scratch" | "general" | "_general") {
        return true;
    }
    let low = canonical_folder(folder).replace('\\', "/").trim().trim_end_matches('/').to_ascii_lowercase();
    let segs: Vec<&str> = low.split('/').filter(|s| !s.is_empty()).collect();
    let last = *segs.last().unwrap_or(&"");
    low.is_empty() || low == "/" || matches!(low.as_str(), "/tmp" | "/private/tmp" | "/var/tmp" | "/private/var/tmp")
        || segs.iter().any(|s| s.starts_with("hive-e2e-")) || low.contains("/state/work/")
        || ((low.starts_with("/var/folders/") || low.starts_with("/private/var/folders/")) && (low.ends_with("/t") || last.chars().all(|c| c.is_ascii_digit()) || segs.iter().any(|s| matches!(*s, "work" | "state" | "scratch" | "temp" | "tmp"))))
        || (segs.len() == 2 && matches!(segs[0], "users" | "home"))
        || (segs.len() == 3 && matches!(segs[0], "users" | "home") && matches!(last, "desktop" | "downloads"))
        || low.contains("/.gemini/antigravity/brain/") || low.contains("/.gemini/antigravity-cli/brain/")
        || low.contains("/.t3/scratch/") || low.contains("/scratch-workspaces/") || low.contains("/scratchpad/") || low.contains("/documents/codex/")
        || (last == "scratch" && (segs.iter().any(|s| matches!(*s, ".gemini" | ".claude" | ".codex" | ".cursor" | ".t3" | "brain" | "tmp" | "temp")) || low.starts_with("/tmp/") || low.starts_with("/private/tmp/") || low.starts_with("/var/tmp/")))
}

pub fn infer_project(folder: &str) -> String {
    let canon = canonical_folder(folder);
    if is_ephemeral_workspace_dir(&canon) { return String::new(); }
    Path::new(&canon).file_name().and_then(|n| n.to_str())
        .map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty() && s != "/" && s != ".").unwrap_or_default()
}

pub fn folder_matches(folder: &str, scope_folder: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(&['/', '\\'][..]).to_string();
    let (fr, vr, fc, vc) = (norm(folder), norm(scope_folder), canonical_folder(folder), canonical_folder(scope_folder));
    let within = |a: &str, b: &str| !a.is_empty() && !b.is_empty() && (a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('/') || r.starts_with('\\')));
    // Bidirectional ancestor/descendant match so opening a repo root also loads child-folder rules while keeping sibling folders isolated.
    within(&fr, &vr) || within(&vr, &fr) || within(&fc, &vc) || within(&vc, &fc) || within(&fc, &vr) || within(&vr, &fc) || within(&fr, &vc) || within(&vc, &fr)
}

pub fn short(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        t.into()
    } else {
        t.chars().take(n).collect::<String>() + "…"
    }
}
