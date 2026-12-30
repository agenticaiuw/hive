use std::path::Path;
use std::process::Command;

pub(super) fn run_cmd(prog: &str, args: &[&str], dir: &Path, envs: &[(&str, &str)]) -> (bool, String) {
    let mut c = Command::new(prog);
    c.args(args).envs(envs.iter().copied()).current_dir(dir);
    match hive_protocol::run_timed_cmd(c, 300) {
        Ok((ok, out, err)) => (ok, format!("{out}{err}")),
        Err(e) => (false, e),
    }
}

pub(super) fn tail(out: &str, n: usize) -> String {
    out.chars().rev().take(n).collect::<String>().chars().rev().collect()
}

pub fn head_sha(repo: &Path) -> String {
    let (ok, o) = run_cmd("git", &["rev-parse", "--short=12", "HEAD"], repo, &[]);
    if ok {
        o.trim().into()
    } else {
        String::new()
    }
}

pub(super) fn tracked_worktree_dirty(repo: &Path) -> bool {
    let (ok, dirty) = run_cmd("git", &["status", "--porcelain", "-uno"], repo, &[]);
    !ok || !dirty.trim().is_empty()
}

pub fn repo_behind_main(repo: &Path) -> bool {
    let (ok_b, b) = run_cmd("git", &["rev-parse", "--abbrev-ref", "HEAD"], repo, &[]);
    if !ok_b || b.trim() != "main" || tracked_worktree_dirty(repo) { return false; }
    let (ok_f, _) = run_cmd("git", &["fetch", "--quiet", "origin", "main"], repo, &[]);
    let (ok_c, out) = run_cmd("git", &["rev-list", "--count", "HEAD..origin/main"], repo, &[]);
    ok_f && ok_c && out.trim().parse::<u64>().unwrap_or(0) > 0
}

pub fn server_bin_mtime(repo: &Path) -> Option<std::time::SystemTime> {
    let target_bin = repo.join("target/release/hive-server");
    std::fs::metadata(&target_bin).and_then(|m| m.modified()).ok()
        .or_else(|| std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()))
}

pub fn server_bin_updated(repo: &Path, startup_mtime: Option<std::time::SystemTime>) -> bool {
    let target_mt = std::fs::metadata(repo.join("target/release/hive-server")).and_then(|m| m.modified()).ok();
    let exe_mt = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    [target_mt, exe_mt].into_iter().flatten().any(|mt| match startup_mtime {
        Some(base) => mt > base,
        None => target_mt == Some(mt),
    })
}

pub fn repo_needs_update(repo: &Path, startup_sha: &str) -> bool {
    if !tracked_worktree_dirty(repo) && !startup_sha.is_empty() {
        let cur = head_sha(repo);
        if !cur.is_empty() && cur != startup_sha {
            return true;
        }
    }
    repo_behind_main(repo)
}

pub fn recent_changes(repo: &Path, since: &str, limit: usize) -> Vec<String> {
    let range = if !since.is_empty() && since != head_sha(repo) {
        format!("{since}..HEAD")
    } else {
        "HEAD".into()
    };
    let (ok, out) = run_cmd("git", &["log", "--no-merges", "--pretty=format:%s", "-n", &limit.to_string(), &range], repo, &[]);
    if !ok {
        return vec![];
    }
    out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}
