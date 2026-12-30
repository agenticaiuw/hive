use super::git::{head_sha, recent_changes, run_cmd, tail, tracked_worktree_dirty};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub struct Reinstall {
    pub commit: String,
    pub previous: String,
    pub changes: Vec<String>,
    pub message: String,
}

fn run_cargo(args: &[&str], repo: &Path) -> (bool, String) {
    let mut c = if Command::new("cargo")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        Command::new("cargo")
    } else {
        let found = [
            ("/root/.cargo/bin/cargo", "/root/.cargo", "/usr/local/rustup"),
            ("/usr/local/cargo/bin/cargo", "/usr/local/cargo", "/usr/local/rustup"),
            ("/home/ubuntu/.cargo/bin/cargo", "/home/ubuntu/.cargo", "/home/ubuntu/.rustup"),
        ]
        .into_iter()
        .find(|(bin, _, _)| Path::new(bin).is_file());
        if let Some((bin, ch, rh)) = found {
            let mut cmd = if cfg!(unix) && Path::new("/usr/bin/nice").is_file() {
                let mut n = Command::new("/usr/bin/nice");
                n.args(["-n", "10", bin]);
                n
            } else {
                Command::new(bin)
            };
            if Path::new(ch).exists() {
                cmd.env("CARGO_HOME", ch);
            }
            if Path::new(rh).exists() {
                cmd.env("RUSTUP_HOME", rh);
            }
            let dir = Path::new(bin).parent().unwrap_or(Path::new("/usr/local/bin"));
            let path = std::env::var("PATH").unwrap_or_default();
            cmd.env("PATH", format!("{}:{path}", dir.display()));
            cmd
        } else {
            Command::new("cargo")
        }
    };
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    if cpus <= 4 && std::env::var_os("CARGO_BUILD_JOBS").is_none() {
        c.env("CARGO_BUILD_JOBS", cpus.saturating_sub(1).max(1).to_string());
    }
    match c.args(args).env("CARGO_TARGET_DIR", "target").current_dir(repo).output() {
        Ok(o) => (
            o.status.success(),
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        ),
        Err(e) => (false, e.to_string()),
    }
}

fn run_npm(args: &[&str], repo: &Path) -> (bool, String) {
    let candidates: &[&str] = if cfg!(windows) {
        &["npm.cmd", "npm"]
    } else {
        &["npm", "/opt/homebrew/bin/npm", "/usr/local/bin/npm", "/usr/bin/npm"]
    };
    let mut bin = "npm";
    let mut extra_path: Option<String> = None;
    for &cand in candidates {
        let mut probe = Command::new(cand);
        let p_env = Path::new(cand).parent().filter(|p| !p.as_os_str().is_empty()).map(|dir| {
            let cur = std::env::var("PATH").unwrap_or_default();
            if cur.is_empty() { dir.display().to_string() } else { format!("{}:{cur}", dir.display()) }
        });
        if let Some(ref p) = p_env { probe.env("PATH", p); }
        if probe.arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
            bin = cand;
            extra_path = p_env;
            break;
        }
    }
    let envs: Vec<(&str, &str)> = extra_path.as_deref().map(|p| vec![("PATH", p)]).unwrap_or_default();
    run_cmd(bin, args, repo, &envs)
}

pub fn reinstall_build(repo: &Path, pull: bool) -> Result<Reinstall, String> {
    let previous = head_sha(repo);
    let mut note = String::new();
    if pull {
        let (ok_b, b_out) = run_cmd("git", &["rev-parse", "--abbrev-ref", "HEAD"], repo, &[]);
        let branch = if ok_b { b_out.trim().to_string() } else { String::new() };
        let dirty = tracked_worktree_dirty(repo);
        if branch == "main" && !dirty {
            let (ok, out) = run_cmd("git", &["pull", "--ff-only", "origin", "main"], repo, &[]);
            if !ok {
                return Err(format!("git pull failed:\n{}", tail(&out, 2000)));
            }
        } else {
            let why = if !dirty { "" } else { " with uncommitted edits" };
            note = format!(" (kept local branch '{branch}'{why} without pulling)");
        }
    }
    let commit = head_sha(repo);
    let changes = recent_changes(repo, &previous, 8);
    let app_dir = repo.join("product-design/app");
    if app_dir.join("package.json").is_file() {
        if !app_dir.join("node_modules").is_dir() {
            let (ok, ci_out) = run_npm(&["--prefix", "product-design/app", "ci"], repo);
            if !ok {
                return Err(format!("Web app npm ci failed:\n{}", tail(&ci_out, 3000)));
            }
        }
        let (ok, app_out) = run_npm(&["--prefix", "product-design/app", "run", "build"], repo);
        if !ok {
            return Err(format!("Web app build failed:\n{}", tail(&app_out, 3000)));
        }
    }
    let (mut ok, mut clip_out) = run_cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "dead_code"], repo);
    if !ok && clip_out.contains("is not installed for the toolchain") {
        let _ = run_cmd("rustup", &["component", "add", "clippy"], repo, &[]);
        (ok, clip_out) = run_cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "dead_code"], repo);
    }
    if !ok {
        return Err(format!("Clippy dead-code gate failed:\n{}", tail(&clip_out, 3000)));
    }
    let (ok, test_out) = run_cargo(&["test", "--workspace"], repo);
    if !ok {
        return Err(format!("Tests failed:\n{}", tail(&test_out, 4000)));
    }
    if repo.join(".github/privacy.test.mjs").exists() {
        let (ok, p_out) = run_cmd("node", &["--test", ".github/privacy.test.mjs"], repo, &[]);
        if !ok {
            return Err(format!("Privacy gate failed:\n{}", tail(&p_out, 2000)));
        }
    }
    let bin = repo.join("target/release/hive-server");
    let prev_bin = repo.join("target/release/hive-server.prev");
    if bin.exists() {
        let _ = std::fs::copy(&bin, &prev_bin);
    }
    let (ok, build_out) = run_cargo(&["build", "--release", "-p", "hive-server"], repo);
    if !ok {
        if prev_bin.exists() { let _ = std::fs::copy(&prev_bin, &bin); }
        return Err(format!("Build failed (previous binary preserved):\n{}", tail(&build_out, 4000)));
    }
    let summary = if changes.is_empty() {
        String::new()
    } else if previous != commit && !previous.is_empty() {
        format!("\nWhat changed ({previous} → {commit}):\n- {}", changes.join("\n- "))
    } else {
        format!("\nLatest changes in this build ({commit}):\n- {}", changes.iter().take(5).cloned().collect::<Vec<_>>().join("\n- "))
    };
    Ok(Reinstall {
        commit: commit.clone(),
        previous,
        changes,
        message: format!("Verified workspace tests and rebuilt Hive ({commit}){note}.{summary}\nRestarting Hive server."),
    })
}

pub fn restart_server() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(1500));
        #[cfg(target_os = "macos")]
        {
            let uid = Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if !uid.is_empty() {
                Command::new("launchctl")
                    .args(["kickstart", "-k", &format!("gui/{uid}/app.hive.server")])
                    .status()
                    .ok();
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if !Command::new("systemctl")
                .args(["--no-block", "restart", "hive-server"])
                .status()
                .is_ok_and(|s| s.success())
            {
                Command::new("sudo").args(["-n", "systemctl", "--no-block", "restart", "hive-server"]).status().ok();
            }
        }
    });
}
