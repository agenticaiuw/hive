use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_PATCH: usize = 2 * 1024 * 1024;
const MAX_BUNDLE: usize = 4 * 1024 * 1024;
const MAX_FILE: usize = 256 * 1024;
const MAX_FILES_TOTAL: usize = 2 * 1024 * 1024;
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn is_safe_rel(rel: &str) -> bool {
    let r = rel.trim();
    if r.is_empty() || r.starts_with('/') || r.starts_with('\\') || r.contains('\\') || r.contains(':') || r.contains('\0') {
        return false;
    }
    let low = r.to_ascii_lowercase();
    for seg in low.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg == ".git" || seg == ".hive" {
            return false;
        }
        if seg == ".env"
            || seg.starts_with(".env.")
            || seg.ends_with(".pem")
            || seg.ends_with(".key")
            || seg.ends_with(".p12")
            || seg.starts_with("id_rsa")
            || seg.starts_with("id_ed25519")
            || seg.contains("secret")
            || seg.contains("credential")
        {
            return false;
        }
    }
    true
}

fn is_skip_dir_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git" | ".hive" | "node_modules" | "target" | ".venv" | "venv" | "dist" | "build" | ".next" | "__pycache__" | ".cache"
    )
}

fn git_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.env("GIT_TERMINAL_PROMPT", "0").arg("-C").arg(dir).args(args);
    c
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let o = git_cmd(dir, args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn temp_bundle_path(tag: &str) -> std::path::PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("hive-sync-{tag}-{}-{seq}.bundle", std::process::id()))
}

fn walk_plain_files(base: &Path, cur: &Path, out: &mut Vec<Value>, total: &mut usize) {
    if out.len() >= 200 || *total >= MAX_FILES_TOTAL { return; }
    let Ok(rd) = std::fs::read_dir(cur) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for ent in entries {
        if out.len() >= 200 || *total >= MAX_FILES_TOTAL { break; }
        let p = ent.path();
        let Ok(ft) = ent.file_type() else { continue };
        if ft.is_symlink() { continue; }
        let name = ent.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            if !is_skip_dir_name(&name) { walk_plain_files(base, &p, out, total); }
            continue;
        }
        if !ft.is_file() { continue; }
        let Ok(rel_p) = p.strip_prefix(base) else { continue };
        let rel = rel_p.to_string_lossy().replace('\\', "/");
        if !is_safe_rel(&rel) { continue; }
        let Ok(meta) = std::fs::metadata(&p) else { continue };
        if meta.len() as usize > MAX_FILE { continue; }
        let Ok(bytes) = std::fs::read(&p) else { continue };
        if *total + bytes.len() > MAX_FILES_TOTAL { continue; }
        *total += bytes.len();
        out.push(json!({"path": rel, "b64": crate::b64::encode(&bytes)}));
    }
}

pub fn pack(dir: &Path) -> Result<Value, String> {
    if !dir.is_dir() {
        return Err(format!("Folder does not exist: {}", dir.display()));
    }
    let is_git = git_out(dir, &["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true");
    let remote = if is_git { git_out(dir, &["remote", "get-url", "origin"]).unwrap_or_default() } else { String::new() };
    let branch = if is_git { git_out(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default() } else { String::new() };
    let commit = if is_git { git_out(dir, &["rev-parse", "HEAD"]).unwrap_or_default() } else { String::new() };
    let (mut bundle_b64, mut unpushed_commits, mut unpushed_too_large) = (String::new(), 0u64, false);
    if is_git && !commit.is_empty() {
        let on_remote = git_out(dir, &["branch", "-r", "--contains", "HEAD"]).is_some_and(|s| !s.trim().is_empty());
        if !on_remote {
            let has_remotes = git_out(dir, &["for-each-ref", "--count=1", "refs/remotes"]).is_some_and(|s| !s.trim().is_empty());
            unpushed_commits = if has_remotes {
                git_out(dir, &["rev-list", "--count", "HEAD", "--not", "--remotes"]).and_then(|s| s.parse().ok()).unwrap_or(1)
            } else {
                git_out(dir, &["rev-list", "--count", "HEAD"]).and_then(|s| s.parse().ok()).unwrap_or(1)
            };
            let bpath = temp_bundle_path("pack");
            let b_str = bpath.to_string_lossy().into_owned();
            let mut created = false;
            if has_remotes {
                created = git_cmd(dir, &["bundle", "create", &b_str, "HEAD", "--not", "--remotes"])
                    .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            }
            if !created {
                created = git_cmd(dir, &["bundle", "create", &b_str, "HEAD"])
                    .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            }
            if created {
                if let Ok(bytes) = std::fs::read(&bpath) {
                    if bytes.len() <= MAX_BUNDLE {
                        bundle_b64 = crate::b64::encode(&bytes);
                    } else {
                        unpushed_too_large = true;
                    }
                }
            }
            let _ = std::fs::remove_file(&bpath);
        }
    }
    let patch = if is_git {
        let out = git_cmd(dir, &["diff", "HEAD", "--binary"]).output().ok().filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default();
        if out.len() > MAX_PATCH {
            return Err("Uncommitted diff exceeds 2 MB limit; commit large changes first.".into());
        }
        String::from_utf8_lossy(&out).into_owned()
    } else {
        String::new()
    };
    let mut files = Vec::new();
    let mut total = 0usize;
    if is_git {
        if let Some(list) = git_out(dir, &["ls-files", "--others", "--exclude-standard"]) {
            for rel in list.lines().take(200) {
                if !is_safe_rel(rel) { continue; }
                let p = dir.join(rel);
                let Ok(meta) = std::fs::metadata(&p) else { continue };
                if !meta.is_file() || meta.len() as usize > MAX_FILE { continue; }
                let Ok(bytes) = std::fs::read(&p) else { continue };
                if total + bytes.len() > MAX_FILES_TOTAL { break; }
                total += bytes.len();
                files.push(json!({"path": rel, "b64": crate::b64::encode(&bytes)}));
            }
        }
    } else {
        walk_plain_files(dir, dir, &mut files, &mut total);
    }
    Ok(json!({
        "is_git": is_git,
        "remote": remote,
        "branch": branch,
        "commit": commit,
        "bundle_b64": bundle_b64,
        "unpushed_commits": unpushed_commits,
        "unpushed_too_large": unpushed_too_large,
        "patch": patch,
        "files": files
    }))
}

fn is_safe_git_ref(r: &str) -> bool {
    let s = r.trim();
    !s.is_empty() && !s.starts_with('-') && !s.contains("..") && !s.contains("@{")
        && s.bytes().all(|b| b > 0x20 && b < 0x7f && !b"~^:?*[\\".contains(&b))
}

pub fn apply(dir: &Path, snap: &Value) -> Result<Value, String> {
    let remote = snap["remote"].as_str().unwrap_or("").trim();
    let branch = snap["branch"].as_str().unwrap_or("").trim();
    let commit = snap["commit"].as_str().unwrap_or("").trim();
    let unpushed_commits = snap["unpushed_commits"].as_u64().unwrap_or(0);
    let unpushed_too_large = snap["unpushed_too_large"].as_bool().unwrap_or(false);
    if !remote.is_empty() && (remote.starts_with('-') || remote.bytes().any(|b| b < 0x20)) {
        return Err("Invalid git remote URL.".into());
    }
    if !branch.is_empty() && branch != "HEAD" && !is_safe_git_ref(branch) {
        return Err("Invalid git branch ref.".into());
    }
    if !commit.is_empty() && !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid git commit SHA.".into());
    }
    let bundle_bytes_vec = snap["bundle_b64"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| crate::b64::decode(s.trim()))
        .filter(|b| !b.is_empty() && b.len() <= MAX_BUNDLE + 1024);
    let bundle_len = bundle_bytes_vec.as_ref().map_or(0, Vec::len);
    let bundle_path = bundle_bytes_vec.and_then(|bytes| {
        let p = temp_bundle_path("apply");
        std::fs::write(&p, bytes).ok().map(|()| p)
    });
    struct CleanFile(Option<std::path::PathBuf>);
    impl Drop for CleanFile {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() { let _ = std::fs::remove_file(p); }
        }
    }
    let _guard = CleanFile(bundle_path.clone());

    if !dir.exists() {
        if let Some(parent) = dir.parent() { std::fs::create_dir_all(parent).ok(); }
        let mut cloned = false;
        if !remote.is_empty() {
            cloned = Command::new("git").env("GIT_TERMINAL_PROMPT", "0")
                .args(["clone", "--", remote]).arg(dir)
                .status().is_ok_and(|s| s.success());
        }
        if !cloned {
            if let Some(ref bp) = bundle_path {
                cloned = Command::new("git").env("GIT_TERMINAL_PROMPT", "0")
                    .arg("clone").arg(bp).arg(dir)
                    .status().is_ok_and(|s| s.success());
                if cloned && !remote.is_empty() {
                    let _ = git_cmd(dir, &["remote", "set-url", "origin", remote]).status();
                }
            }
        }
        if !cloned {
            if !remote.is_empty() && bundle_path.is_none() {
                return Err(format!("git clone {remote} failed"));
            }
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
    }
    if dir.join(".git").exists() {
        if !remote.is_empty() {
            let _ = git_cmd(dir, &["fetch", "--all", "--prune"]).status();
        }
        if let Some(ref bp) = bundle_path {
            let _ = git_cmd(dir, &["fetch", &bp.to_string_lossy(), "HEAD:refs/hive-sync/head"]).status();
        }
        let has_commit = !commit.is_empty() && git_out(dir, &["cat-file", "-t", commit]).as_deref() == Some("commit");
        if has_commit {
            if !branch.is_empty() && branch != "HEAD" {
                let _ = git_cmd(dir, &["checkout", "-B", branch, commit]).status();
            } else {
                let _ = git_cmd(dir, &["checkout", "--detach", commit]).status();
            }
            let _ = git_cmd(dir, &["reset", "--hard", commit]).status();
        } else {
            let target = if !branch.is_empty() && branch != "HEAD" { branch } else { commit };
            if !target.is_empty() {
                let ok = git_cmd(dir, &["checkout", target, "--"]).status().is_ok_and(|s| s.success())
                    || git_cmd(dir, &["checkout", target]).status().is_ok_and(|s| s.success());
                if !ok && !branch.is_empty() && branch != "HEAD" {
                    let _ = git_cmd(dir, &["checkout", "-B", branch, &format!("origin/{branch}")]).status();
                }
            }
        }
    }
    let patch = snap["patch"].as_str().unwrap_or("");
    if !patch.trim().is_empty() && dir.join(".git").exists() {
        let apply_args = |extra: &[&str]| -> bool {
            let Ok(mut child) = git_cmd(dir, &["apply"]).args(extra).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() else { return false };
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(patch.as_bytes());
            }
            child.wait().is_ok_and(|s| s.success())
        };
        if !apply_args(&["--allow-empty", "--whitespace=nowarn"]) && !apply_args(&["--3way", "--whitespace=nowarn"]) {
            return Err("Could not apply uncommitted patch cleanly onto server checkout.".into());
        }
    }
    let mut files_synced = 0usize;
    for f in snap["files"].as_array().into_iter().flatten() {
        let rel = f["path"].as_str().unwrap_or("");
        if !is_safe_rel(rel) { continue; }
        let Some(bytes) = f["b64"].as_str().and_then(crate::b64::decode) else { continue };
        let dst = dir.join(rel);
        if let Some(parent) = dst.parent() { std::fs::create_dir_all(parent).ok(); }
        if std::fs::write(&dst, bytes).is_ok() { files_synced += 1; }
    }
    let head_now = if dir.join(".git").exists() { git_out(dir, &["rev-parse", "HEAD"]).unwrap_or_default() } else { String::new() };
    let commit_synced = commit.is_empty() || head_now == commit;
    Ok(json!({
        "ok": true,
        "path": dir.to_string_lossy(),
        "branch": branch,
        "commit": commit,
        "head": head_now,
        "commit_synced": commit_synced,
        "unpushed_commits": unpushed_commits,
        "unpushed_too_large": unpushed_too_large,
        "bundle_bytes": bundle_len,
        "files_synced": files_synced,
        "patch_bytes": patch.len()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_applies_git_diff_and_untracked_while_skipping_secrets() {
        let root = std::env::temp_dir().join(format!("hive-sync-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let (src, dst) = (root.join("src"), root.join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        let run = |d: &Path, a: &[&str]| assert!(Command::new("git").arg("-C").arg(d).args(a).status().unwrap().success());
        run(&src, &["init", "-q"]);
        std::fs::write(src.join("app.txt"), "v1\n").unwrap();
        run(&src, &["add", "app.txt"]);
        run(&src, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        assert!(Command::new("git").args(["clone", "-q"]).arg(&src).arg(&dst).status().unwrap().success());
        std::fs::write(src.join("app.txt"), "v2-uncommitted\n").unwrap();
        std::fs::write(src.join("new_note.txt"), "hello world").unwrap();
        std::fs::write(src.join(".env"), "SECRET=123").unwrap();
        let mut snap = pack(&src).unwrap();
        assert_eq!(snap["files"].as_array().unwrap().len(), 1);
        snap["files"].as_array_mut().unwrap().push(json!({"path":"../escape.txt","b64":"aGk="}));
        let res = apply(&dst, &snap).unwrap();
        assert_eq!(res["files_synced"], 1);
        assert_eq!(std::fs::read_to_string(dst.join("app.txt")).unwrap().replace("\r\n", "\n"), "v2-uncommitted\n");
        assert_eq!(std::fs::read_to_string(dst.join("new_note.txt")).unwrap(), "hello world");
        assert!(!dst.join(".env").exists() && !root.join("escape.txt").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn packs_and_applies_unpushed_local_branch_commits_and_non_git_folders() {
        let root = std::env::temp_dir().join(format!("hive-sync-unpushed-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let (bare, mac_repo, vm_repo) = (root.join("origin.git"), root.join("mac"), root.join("vm"));
        let run = |d: &Path, a: &[&str]| assert!(Command::new("git").arg("-C").arg(d).args(a).status().unwrap().success());
        std::fs::create_dir_all(&bare).unwrap();
        run(&bare, &["init", "--bare", "-q"]);
        std::fs::create_dir_all(&mac_repo).unwrap();
        run(&mac_repo, &["init", "-q"]);
        run(&mac_repo, &["remote", "add", "origin", &bare.to_string_lossy()]);
        std::fs::write(mac_repo.join("base.txt"), "base\n").unwrap();
        run(&mac_repo, &["add", "base.txt"]);
        run(&mac_repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"]);
        run(&mac_repo, &["push", "-q", "-u", "origin", "HEAD"]);
        // Create an unpushed local feature branch with a new commit + uncommitted edit + untracked file.
        run(&mac_repo, &["checkout", "-qb", "staging/local-only"]);
        std::fs::write(mac_repo.join("feature.txt"), "unpushed commit content\n").unwrap();
        run(&mac_repo, &["add", "feature.txt"]);
        run(&mac_repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "unpushed feature"]);
        std::fs::write(mac_repo.join("base.txt"), "base + dirty\n").unwrap();
        std::fs::write(mac_repo.join("notes.md"), "untracked note").unwrap();

        let snap = pack(&mac_repo).unwrap();
        assert_eq!(snap["branch"], "staging/local-only");
        assert_eq!(snap["unpushed_commits"], 1);
        assert!(!snap["bundle_b64"].as_str().unwrap_or("").is_empty());
        let applied = apply(&vm_repo, &snap).unwrap();
        assert_eq!(applied["commit_synced"], true);
        assert_eq!(git_out(&vm_repo, &["rev-parse", "--abbrev-ref", "HEAD"]).as_deref(), Some("staging/local-only"));
        assert_eq!(std::fs::read_to_string(vm_repo.join("feature.txt")).unwrap().replace("\r\n", "\n"), "unpushed commit content\n");
        assert_eq!(std::fs::read_to_string(vm_repo.join("base.txt")).unwrap().replace("\r\n", "\n"), "base + dirty\n");
        assert_eq!(std::fs::read_to_string(vm_repo.join("notes.md")).unwrap(), "untracked note");

        // Non-git plain folder sync skips node_modules and .env while transferring real source files.
        let (plain_src, plain_dst) = (root.join("plain-src"), root.join("plain-dst"));
        std::fs::create_dir_all(plain_src.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(plain_src.join("src")).unwrap();
        std::fs::write(plain_src.join("src/main.py"), "print('hi')\n").unwrap();
        std::fs::write(plain_src.join("node_modules/pkg/index.js"), "ignored").unwrap();
        std::fs::write(plain_src.join(".env"), "TOKEN=secret").unwrap();
        let plain_snap = pack(&plain_src).unwrap();
        assert_eq!(plain_snap["is_git"], false);
        let plain_res = apply(&plain_dst, &plain_snap).unwrap();
        assert_eq!(plain_res["files_synced"], 1);
        assert_eq!(std::fs::read_to_string(plain_dst.join("src/main.py")).unwrap(), "print('hi')\n");
        assert!(!plain_dst.join("node_modules").exists() && !plain_dst.join(".env").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    proptest::proptest! {
        #[test]
        fn prop_b64_roundtrip_and_safe_rel_and_glob_never_panic(
            raw in proptest::collection::vec(proptest::num::u8::ANY, 0..256),
            rel in ".*",
            glob in "[a-zA-Z0-9_./*{},|?-]{0,40}",
            path in "[a-zA-Z0-9_./-]{0,40}",
        ) {
            let enc = crate::b64::encode(&raw);
            proptest::prop_assert_eq!(crate::b64::decode(&enc), Some(raw));
            if is_safe_rel(&rel) {
                let r = rel.trim();
                proptest::prop_assert!(!r.is_empty() && !r.starts_with('/') && !r.starts_with('\\') && !r.split('/').any(|s| s == "..") && !r.contains('\0'));
            }
            let _ = crate::rules::glob_matches(&glob, &path);
            if !path.is_empty() {
                proptest::prop_assert!(crate::rules::glob_matches(&path, &path));
            }
        }
    }

    #[test]
    fn glob_handles_nested_braces_pipes_utf8_and_exponential_cap() {
        assert!(crate::rules::glob_matches("{a,{b,c}}", "a"));
        assert!(crate::rules::glob_matches("{a,{b,c}}", "c"));
        assert!(crate::rules::glob_matches("{a|b,c}", "a"));
        assert!(crate::rules::glob_matches("{a|b,c}", "b"));
        assert!(crate::rules::glob_matches("?", "é"));
        assert!(!crate::rules::glob_matches("{a,b}".repeat(20).as_str(), "z"));
        assert_eq!(crate::normalize_rel_path("file cloud//../cloud/./lib.rs"), "cloud/lib.rs");
        assert_eq!(crate::normalize_host("https://WWW.Example.com:8443/a?b=1"), "example.com");
        assert!(apply(Path::new("/tmp"), &json!({"branch": "--upload-pack=evil"})).is_err());
        assert!(apply(Path::new("/tmp"), &json!({"commit": "--hard"})).is_err());
    }

    #[test]
    fn derive_session_title_strips_leading_attachment_markers() {
        assert_eq!(crate::derive_session_title("[Image 1: Screenshot 2026-12-23 at 20.56.04.png]\n\nHelp me review the weekly architecture slides", "demo"), "Review the weekly architecture slides");
        assert_eq!(crate::derive_session_title("[Image 1: a.png] [Image 2: b.png] Compare these layouts", ""), "Compare these layouts");
        assert_eq!(crate::derive_session_title("[File 1: spec.pdf]\n\nSummarize section three", ""), "Summarize section three");
        assert_eq!(crate::derive_session_title("[Attachment: /var/lib/hive/files/9-pic.png]\n\nFix header contrast", ""), "Fix header contrast");
        assert_eq!(crate::derive_session_title("Attachment: /var/lib/hive/files/9-pic.png\n\nUpdate footer spacing", ""), "Update footer spacing");
        assert_eq!(crate::derive_session_title("[Image 1: Screenshot 2026-12-23 at 20.56.04.png]", "demo"), "Image attachment");
        assert_eq!(crate::derive_session_title("[Image 1: Screenshot 2026-12-23 at 20.56.04 PM", "demo"), "Image attachment");
        assert_eq!(crate::derive_session_title("[File: quarterly-notes.pdf]", ""), "File attachment");
        assert_eq!(crate::derive_session_title("Attachment: /var/lib/hive/files/9-pic.png", ""), "Image attachment");
        assert_eq!(crate::derive_session_title("[ImageMagick] crash on large png", ""), "[ImageMagick] crash on large png");
    }
}
