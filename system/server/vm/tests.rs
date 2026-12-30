use super::migrate::{export, restore};
use super::git::{
    head_sha, repo_behind_main, repo_needs_update, server_bin_mtime, server_bin_updated,
    tracked_worktree_dirty,
};
use crate::db::Db;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(windows)]
#[test]
fn windows_cli_uses_the_batch_launcher_after_shell_shims() {
    use super::cli_fetch::{discovered_cli, find_bin, no_window};
    let state = std::env::temp_dir().join(format!("hive cli {}", crate::util::random(12)));
    std::fs::create_dir(&state).unwrap();
    let posix = state.join("codex");
    let powershell = state.join("codex.ps1");
    let launcher = state.join("codex.cmd");
    let marker = state.join("engine-bin");
    std::fs::write(&posix, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::write(&powershell, "Write-Output 'PowerShell shim'\n").unwrap();
    std::fs::write(&launcher, "@echo off\r\necho hive-cli-fixture\r\n").unwrap();
    std::fs::write(&marker, posix.to_str().unwrap()).unwrap();

    let listing = format!("{}\r\n{}\r\n{}\r\n", posix.display(), powershell.display(), launcher.display());
    assert_eq!(discovered_cli(&listing), Some(launcher.clone()));
    let recovered = find_bin(&state, "codex").expect("saved shell shim has a Windows launcher");
    assert_eq!(recovered, launcher);
    let output = no_window(&mut Command::new(recovered)).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hive-cli-fixture");

    for file in [posix, powershell, launcher, marker] {
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir(state).unwrap();
}

#[test]
fn sqlite_backup_roundtrip_and_validation() {
    let dir = std::env::temp_dir().join(format!("hive-bak-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("src.db").to_string_lossy());
    db.run("insert into rules(text, quote, scope, at) values('Stay lean', 'Stay lean', '', 1)", &[]);
    let bytes = export(&db).unwrap();
    assert!(restore(&dir, b"not sqlite").is_err());
    restore(&dir, &bytes).unwrap();
    let restored = Db::open(&dir.join("hive.db").to_string_lossy());
    assert_eq!(restored.get("select text from rules", &[]).unwrap()["text"], "Stay lean");
    let (old_bin, new_bin) = (dir.join("old-codex"), dir.join("new-codex"));
    std::fs::write(&old_bin, b"old").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&new_bin, b"new").unwrap();
    assert_eq!(crate::setup::pick_newer_cli(Some(old_bin.clone()), Some(new_bin.clone())), Some(new_bin));
    assert_eq!(crate::setup::pick_newer_cli(Some(old_bin.clone()), None), Some(old_bin));
    assert!(crate::setup::version_needs_update("codex-cli 0.177.3\n", "rust-v0.177.4"));
    assert!(!crate::setup::version_needs_update("codex-cli 0.177.4\n", "rust-v0.177.4"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn untracked_local_dirs_do_not_block_pull_eligibility_while_tracked_edits_do() {
    let root = std::env::temp_dir().join(format!("hive-vm-git-{}", crate::hive::runner::unique_tag()));
    let (origin, local, peer) = (root.join("origin.git"), root.join("local"), root.join("peer"));
    std::fs::create_dir_all(&origin).unwrap(); git(&origin, &["init", "--bare"]); git(&origin, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    std::fs::create_dir_all(&local).unwrap(); git(&local, &["init", "-b", "main"]); git(&local, &["remote", "add", "origin", origin.to_str().unwrap()]);
    std::fs::write(local.join("README.md"), "v1\n").unwrap(); git(&local, &["add", "README.md"]); git(&local, &["commit", "-m", "initial"]); git(&local, &["push", "-u", "origin", "main"]);
    git(&root, &["clone", origin.to_str().unwrap(), peer.to_str().unwrap()]);
    std::fs::write(peer.join("README.md"), "v2\n").unwrap(); git(&peer, &["add", "README.md"]); git(&peer, &["commit", "-m", "upstream"]); git(&peer, &["push", "origin", "main"]);
    std::fs::create_dir_all(local.join(".hive")).unwrap(); std::fs::create_dir_all(local.join(".vscode")).unwrap();
    std::fs::write(local.join(".hive/state.json"), "{}").unwrap(); std::fs::write(local.join(".vscode/settings.json"), "{}").unwrap();
    assert!(!tracked_worktree_dirty(&local) && repo_behind_main(&local), "untracked .hive/.vscode must not block pull");
    std::fs::write(local.join("README.md"), "local edit\n").unwrap();
    assert!(tracked_worktree_dirty(&local) && !repo_behind_main(&local), "modified tracked file must block pull");
    git(&local, &["checkout", "--", "README.md"]); assert!(!tracked_worktree_dirty(&local) && repo_behind_main(&local));
    let start_sha = head_sha(&local);
    assert!(!repo_needs_update(&local, &start_sha) || repo_behind_main(&local));
    git(&local, &["pull", "--ff-only", "origin", "main"]);
    assert!(!repo_behind_main(&local) && repo_needs_update(&local, &start_sha), "local HEAD advanced past startup_sha must trigger update");
    let bin = local.join("target/release/hive-server");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"v1").unwrap();
    let mt0 = server_bin_mtime(&local);
    assert!(!server_bin_updated(&local, mt0));
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&bin, b"v2").unwrap();
    assert!(server_bin_updated(&local, mt0), "newer compiled binary on disk must trigger restart");
    git(&local, &["checkout", "-b", "feature-local"]); assert!(!repo_behind_main(&local));
    std::fs::remove_dir_all(&root).ok();
}
