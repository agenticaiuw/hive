//! Clean isolated shared-clone commit checkout for CI/Release jobs (zero git worktrees).

use crate::exec::run_cmd_captured;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub(crate) fn build_fetch_refspecs(sha: &str, ref_name: &str, pr_number: i64) -> Vec<String> {
    let mut specs = Vec::new();
    if pr_number > 0 {
        specs.push(format!("+refs/pull/{pr_number}/head:refs/remotes/origin/pr-{pr_number}"));
    } else if !ref_name.is_empty() && !ref_name.starts_with("refs/pull/") {
        specs.push(ref_name.to_string());
    }
    if !specs.iter().any(|s| s == "refs/heads/main") {
        specs.push("refs/heads/main".to_string());
    }
    if !sha.is_empty() && !specs.iter().any(|s| s == sha) {
        specs.push(sha.to_string());
    }
    specs
}

pub(crate) fn build_fetch_remotes(origin_url: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let trimmed = origin_url.trim();
    if !trimmed.is_empty() {
        let is_ssh = trimmed.starts_with("git@") || trimmed.starts_with("ssh://");
        out.push((trimmed.to_string(), is_ssh));
        if let Some(rest) = trimmed.strip_prefix("git@github.com:") {
            out.push((format!("https://github.com/{rest}"), false));
        }
    }
    out
}

fn commit_exists_in(dir: &Path, sha: &str) -> bool {
    Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "cat-file", "-e", &format!("{sha}^{{commit}}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Creates a clean isolated checkout in `/tmp` via a shared clone (without git worktrees).
pub(crate) fn clone_isolated_commit(
    repo_dir: &Path,
    stage_dir: &Path,
    sha: &str,
    ref_name: &str,
    pr_number: i64,
    log_buf: &Arc<Mutex<String>>,
) -> Result<(), String> {
    if !repo_dir.exists() {
        return Err(format!("repo_dir does not exist: {}", repo_dir.display()));
    }
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(stage_dir);
    }
    if let Some(p) = stage_dir.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    run_cmd_captured(
        "git",
        &[
            "clone",
            "--quiet",
            "--shared",
            "--no-checkout",
            &repo_dir.to_string_lossy(),
            &stage_dir.to_string_lossy(),
        ],
        repo_dir,
        &[],
        log_buf,
    )?;
    if !commit_exists_in(stage_dir, sha) {
        let origin_url = Command::new("git")
            .args(["-C", &repo_dir.to_string_lossy(), "remote", "get-url", "origin"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let ssh_cmd = std::env::var("GIT_SSH_COMMAND").unwrap_or_else(|_| {
            if Path::new("/root/.ssh/hive-github").exists() {
                "ssh -i /root/.ssh/hive-github -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new".into()
            } else {
                "ssh".into()
            }
        });
        let git_envs = [("GIT_SSH_COMMAND", ssh_cmd.as_str())];
        let stage_str = stage_dir.to_string_lossy().to_string();
        let refspecs = build_fetch_refspecs(sha, ref_name, pr_number);
        let remotes = build_fetch_remotes(&origin_url);
        'fetch_remotes: for (remote, use_ssh) in &remotes {
            let renv: &[(&str, &str)] = if *use_ssh { &git_envs } else { &[] };
            for spec in &refspecs {
                let _ = run_cmd_captured("git", &["-C", &stage_str, "fetch", "--quiet", remote, spec], stage_dir, renv, log_buf);
                if commit_exists_in(stage_dir, sha) {
                    break 'fetch_remotes;
                }
            }
        }
    }
    run_cmd_captured(
        "git",
        &["-C", &stage_dir.to_string_lossy(), "checkout", "--force", "--quiet", sha],
        stage_dir,
        &[],
        log_buf,
    )
}
