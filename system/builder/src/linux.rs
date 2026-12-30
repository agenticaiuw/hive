//! Linux CI verification and cross-compiled release build pipeline.

use crate::config::Config;
use crate::exec::{run_cmd_captured, tool_exists};
use crate::upload::upload_out_dir;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

pub(crate) fn execute_linux_job(
    cfg: &Config,
    stage: &Path,
    sha: &str,
    run_mode: &str,
    phase: &Arc<Mutex<String>>,
    log_buf: &Arc<Mutex<String>>,
) -> Result<(String, Vec<String>), String> {
    let target_dir = std::env::var("HIVE_CI_CARGO_TARGET_DIR").unwrap_or_else(|_| "/var/cache/hive-ci-target".into());
    let _ = fs::create_dir_all(&target_dir);
    let sccache_dir = std::env::var("SCCACHE_DIR").unwrap_or_else(|_| "/var/cache/hive-sccache".into());
    let sccache_size = std::env::var("SCCACHE_CACHE_SIZE").unwrap_or_else(|_| "4G".into());
    let _ = fs::create_dir_all(&sccache_dir);

    let mut envs: Vec<(String, String)> = vec![
        ("CARGO_TARGET_DIR".into(), target_dir.clone()),
        ("HIVE_CARGO_LOCK".into(), "/tmp/hive-ci-cargo.lock".into()),
        ("SCCACHE_DIR".into(), sccache_dir),
        ("SCCACHE_CACHE_SIZE".into(), sccache_size),
        ("CARGO_INCREMENTAL".into(), "0".into()),
        ("CARGO_BUILD_JOBS".into(), std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "2".into())),
    ];
    if tool_exists("sccache") {
        envs.push(("RUSTC_WRAPPER".into(), "sccache".into()));
    }
    let env_refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

    *phase.lock().unwrap() = "verify-ci".into();
    run_cmd_captured("bash", &["scripts/verify-ci.sh", "HEAD~1"], stage, &env_refs, log_buf)?;
    if stage.join("system/edge/cf-releases/tests/releases.test.mjs").exists() {
        run_cmd_captured("npm", &["--prefix", "system/edge/cf-releases", "test"], stage, &env_refs, log_buf)?;
    }
    if stage.join("system/edge/cf-edge/tests/edge.test.mjs").exists() {
        run_cmd_captured("npm", &["--prefix", "system/edge/cf-edge", "test"], stage, &env_refs, log_buf)?;
    }

    if run_mode != "release" {
        return Ok(("Linux CI checks passed".into(), Vec::new()));
    }

    let out = stage.join("out");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let host_arch = Command::new("uname")
        .arg("-m")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "aarch64".into());

    *phase.lock().unwrap() = "build-linux-native".into();
    run_cmd_captured("cargo", &["build", "--release", "-p", "hive-server"], stage, &env_refs, log_buf)?;
    fs::copy(
        Path::new(&target_dir).join("release/hive-server"),
        out.join(format!("hive-server-linux-{host_arch}")),
    )
    .map_err(|e| e.to_string())?;

    if host_arch == "aarch64" && tool_exists("x86_64-linux-gnu-gcc") {
        *phase.lock().unwrap() = "build-linux-x86_64".into();
        let mut xenvs = envs.clone();
        xenvs.push(("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER".into(), "x86_64-linux-gnu-gcc".into()));
        xenvs.push(("CC_x86_64_unknown_linux_gnu".into(), "x86_64-linux-gnu-gcc".into()));
        xenvs.push(("AR_x86_64_unknown_linux_gnu".into(), "x86_64-linux-gnu-ar".into()));
        let xrefs: Vec<(&str, &str)> = xenvs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        if run_cmd_captured(
            "cargo",
            &["build", "--release", "-p", "hive-server", "--target", "x86_64-unknown-linux-gnu"],
            stage,
            &xrefs,
            log_buf,
        )
        .is_ok()
        {
            let _ = fs::copy(
                Path::new(&target_dir).join("x86_64-unknown-linux-gnu/release/hive-server"),
                out.join("hive-server-linux-x86_64"),
            );
        }
    }

    if tool_exists("x86_64-w64-mingw32-gcc") {
        *phase.lock().unwrap() = "build-windows-rust".into();
        let mut wenvs = envs.clone();
        wenvs.push(("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER".into(), "x86_64-w64-mingw32-gcc".into()));
        wenvs.push(("CC_x86_64_pc_windows_gnu".into(), "x86_64-w64-mingw32-gcc".into()));
        wenvs.push(("AR_x86_64_pc_windows_gnu".into(), "x86_64-w64-mingw32-ar".into()));
        let wrefs: Vec<(&str, &str)> = wenvs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        if run_cmd_captured(
            "cargo",
            &["build", "--release", "-p", "hive", "-p", "hive-server", "--target", "x86_64-pc-windows-gnu"],
            stage,
            &wrefs,
            log_buf,
        )
        .is_ok()
        {
            let _ = fs::copy(
                Path::new(&target_dir).join("x86_64-pc-windows-gnu/release/hive.exe"),
                out.join("hive-windows.exe"),
            );
            let _ = fs::copy(
                Path::new(&target_dir).join("x86_64-pc-windows-gnu/release/hive-server.exe"),
                out.join("hive-server-windows.exe"),
            );
        }
    }

    if stage.join("system/vm/terraform/main.tf").exists() && tool_exists("zip") {
        let _ = run_cmd_captured(
            "sh",
            &["-c", "cd system/vm/terraform && zip -qr ../../../out/hive-oracle-stack.zip main.tf schema.yaml"],
            stage,
            &env_refs,
            log_buf,
        );
    }

    *phase.lock().unwrap() = "upload-r2".into();
    let uploaded = upload_out_dir(cfg, sha, &out, false, true, false, log_buf)?; // never advance Mac latest/version from Linux CI
    Ok((format!("Linux verify + release uploaded {} artifact(s)", uploaded.len()), uploaded))
}
