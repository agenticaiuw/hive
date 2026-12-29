//! Warm Linux & Apple Silicon Mac CI/Release builder daemon for Cloudflare Worker + R2.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

const DEFAULT_WORKER_URL: &str = "https://hive-releases.pages.dev";
const MULTIPART_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;
const MULTIPART_CHUNK_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Config {
    worker_url: String,
    builder_token: String,
    repo_dir: PathBuf,
    builder_id: String,
    platform: String,
    poll_secs: u64,
}

fn load_env_file(path: &Path) -> HashMap<String, String> {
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

fn resolve_env_or_file(key: &str, files: &[HashMap<String, String>]) -> String {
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

fn default_env_maps() -> Vec<HashMap<String, String>> {
    let mut maps = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        maps.push(load_env_file(&PathBuf::from(home).join(".config/hive/ci-builder.env")));
    }
    maps.push(load_env_file(Path::new("/var/lib/hive/ci-builder.env")));
    maps
}

fn default_builder_id(platform: &str) -> String {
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

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(300))
        .timeout_write(Duration::from_secs(300))
        .build()
}

fn api_post_json(url: &str, token: &str, body: &Value) -> Result<Value, String> {
    let resp = http_agent()
        .post(url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| format!("POST {url} failed: {e}"))?;
    let txt = resp.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&txt).map_err(|e| format!("Invalid JSON from {url}: {e}"))
}

fn upload_file(worker_url: &str, token: &str, r2_key: &str, path: &Path) -> Result<(u64, String), String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let size = bytes.len() as u64;
    let sha_hex = hex::encode(Sha256::digest(&bytes));
    let base = worker_url.trim_end_matches('/');

    if size <= MULTIPART_THRESHOLD_BYTES {
        let url = format!("{base}/api/upload/{r2_key}");
        http_agent()
            .put(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("X-Hive-Sha256", &sha_hex)
            .send_bytes(&bytes)
            .map_err(|e| format!("PUT {url} failed: {e}"))?;
        return Ok((size, sha_hex));
    }

    let start = api_post_json(
        &format!("{base}/api/upload/multipart/start"),
        token,
        &json!({ "key": r2_key }),
    )?;
    let upload_id = start["uploadId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing uploadId from multipart/start".to_string())?
        .to_string();

    let mut parts = Vec::new();
    for (idx, chunk) in bytes.chunks(MULTIPART_CHUNK_BYTES).enumerate() {
        let part_num = idx + 1;
        let part_url = format!(
            "{base}/api/upload/multipart/part?key={}&uploadId={}&partNumber={part_num}",
            urlencoding_minimal(r2_key),
            urlencoding_minimal(&upload_id)
        );
        let res = http_agent()
            .put(&part_url)
            .set("Authorization", &format!("Bearer {token}"))
            .send_bytes(chunk)
            .map_err(|e| format!("Multipart part {part_num} failed: {e}"))?;
        let pj: Value = serde_json::from_str(&res.into_string().unwrap_or_default()).unwrap_or(Value::Null);
        parts.push(json!({
            "partNumber": part_num,
            "etag": pj["etag"].as_str().unwrap_or("")
        }));
    }

    api_post_json(
        &format!("{base}/api/upload/multipart/complete"),
        token,
        &json!({ "key": r2_key, "uploadId": upload_id, "parts": parts }),
    )?;
    Ok((size, sha_hex))
}

fn urlencoding_minimal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn run_cmd_captured(
    cmd: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &str)],
    log_buf: &Arc<Mutex<String>>,
) -> Result<(), String> {
    let mut c = Command::new(cmd);
    c.args(args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().map_err(|e| format!("spawn {cmd}: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();

    let buf_err = Arc::clone(log_buf);
    let err_thread = std::thread::spawn(move || {
        if let Some(ref mut r) = err_pipe {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                append_log(&buf_err, &String::from_utf8_lossy(&chunk[..n]));
            }
        }
    });

    if let Some(ref mut r) = out_pipe {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            append_log(log_buf, &String::from_utf8_lossy(&chunk[..n]));
        }
    }
    let _ = err_thread.join();
    let status = child.wait().map_err(|e| format!("wait {cmd}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd} {} exited with {}", args.join(" "), status))
    }
}

fn append_log(log_buf: &Arc<Mutex<String>>, text: &str) {
    if let Ok(mut g) = log_buf.lock() {
        g.push_str(text);
        if g.len() > 64_000 {
            let cut = g.len() - 48_000;
            let safe_cut = g.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| i).unwrap_or(cut);
            g.drain(..safe_cut);
        }
    }
}

fn tail_log(log_buf: &Arc<Mutex<String>>, max_bytes: usize) -> String {
    let Ok(g) = log_buf.lock() else { return String::new() };
    if g.len() <= max_bytes {
        g.clone()
    } else {
        let cut = g.len() - max_bytes;
        let safe = g.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| i).unwrap_or(cut);
        g[safe..].to_string()
    }
}

fn tool_exists(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

fn build_fetch_refspecs(sha: &str, ref_name: &str, pr_number: i64) -> Vec<String> {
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

fn build_fetch_remotes(origin_url: &str) -> Vec<(String, bool)> {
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
fn clone_isolated_commit(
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

fn upload_out_dir(
    cfg: &Config,
    sha: &str,
    out_dir: &Path,
    ios_updated: bool,
    promote_latest: bool,
    write_version: bool,
    log_buf: &Arc<Mutex<String>>,
) -> Result<Vec<String>, String> {
    let mut uploaded = Vec::new();
    let short_sha = &sha[..sha.len().min(12)];
    let mut entries: Vec<PathBuf> = fs::read_dir(out_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();

    for file in entries {
        let Some(name) = file.file_name().and_then(|s| s.to_str()) else { continue };
        let key = format!("v/{short_sha}/{name}");
        let (sz, _) = upload_file(&cfg.worker_url, &cfg.builder_token, &key, &file)?;
        append_log(log_buf, &format!("Uploaded {key} ({sz} bytes)\n"));
        uploaded.push(name.to_string());
    }
    if promote_latest && !uploaded.is_empty() {
        let promo = api_post_json(
            &format!("{}/api/releases/promote", cfg.worker_url.trim_end_matches('/')),
            &cfg.builder_token,
            &json!({
                "sha": short_sha,
                "tag": "latest",
                "assets": uploaded,
                "write_version": write_version,
                "ios_updated": ios_updated
            }),
        )?;
        append_log(log_buf, &format!("Promoted latest for {short_sha}: {promo}\n"));
    }
    Ok(uploaded)
}

fn execute_linux_job(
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
    let _ = fs::create_dir_all(&sccache_dir);

    let mut envs: Vec<(String, String)> = vec![
        ("CARGO_TARGET_DIR".into(), target_dir.clone()),
        ("HIVE_CARGO_LOCK".into(), "/tmp/hive-ci-cargo.lock".into()),
        ("SCCACHE_DIR".into(), sccache_dir),
        ("CARGO_INCREMENTAL".into(), "0".into()),
        ("CARGO_BUILD_JOBS".into(), std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "2".into())),
    ];
    if tool_exists("sccache") {
        envs.push(("RUSTC_WRAPPER".into(), "sccache".into()));
    }
    let env_refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

    *phase.lock().unwrap() = "verify-ci".into();
    run_cmd_captured("bash", &["scripts/verify-ci.sh", "HEAD~1"], stage, &env_refs, log_buf)?;
    if stage.join("cloud/cf-releases/tests/releases.test.mjs").exists() {
        run_cmd_captured("npm", &["--prefix", "cloud/cf-releases", "test"], stage, &env_refs, log_buf)?;
    }
    if stage.join("cloud/cf-edge/tests/edge.test.mjs").exists() {
        run_cmd_captured("npm", &["--prefix", "cloud/cf-edge", "test"], stage, &env_refs, log_buf)?;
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

    if stage.join("cloud/vm/terraform/main.tf").exists() && tool_exists("zip") {
        let _ = run_cmd_captured(
            "sh",
            &["-c", "cd cloud/vm/terraform && zip -qr ../../../out/hive-oracle-stack.zip main.tf schema.yaml"],
            stage,
            &env_refs,
            log_buf,
        );
    }

    *phase.lock().unwrap() = "upload-r2".into();
    let uploaded = upload_out_dir(cfg, sha, &out, false, true, true, log_buf)?;
    Ok((format!("Linux verify + release uploaded {} artifact(s)", uploaded.len()), uploaded))
}

fn execute_mac_job(
    cfg: &Config,
    stage: &Path,
    sha: &str,
    run_mode: &str,
    changed_files: &[String],
    phase: &Arc<Mutex<String>>,
    log_buf: &Arc<Mutex<String>>,
) -> Result<(String, Vec<String>), String> {
    // Share warm Cargo target dir and Xcode DerivedData on disk without modifying /Applications/Hive.app.
    let target_dir = std::env::var("HIVE_CI_CARGO_TARGET_DIR")
        .unwrap_or_else(|_| cfg.repo_dir.join("target").to_string_lossy().to_string());
    let _ = fs::create_dir_all(&target_dir);
    let ios_derived = std::env::var("HIVE_IOS_DERIVED_DATA")
        .unwrap_or_else(|_| Path::new(&target_dir).join("HivePhone/derived").to_string_lossy().to_string());
    let _ = fs::create_dir_all(&ios_derived);
    let envs = [
        ("CARGO_TARGET_DIR", target_dir.as_str()),
        ("HIVE_IOS_DERIVED_DATA", ios_derived.as_str()),
        ("CARGO_INCREMENTAL", "0"),
        ("LANG", "en_US.UTF-8"),
        ("LC_ALL", "en_US.UTF-8"),
    ];

    *phase.lock().unwrap() = "mac-verify".into();
    if run_mode == "phone" {
        run_cmd_captured(
            "bash",
            &[
                "-c",
                "scripts/cargo-locked.sh test -p hive-phone && scripts/cargo-locked.sh test --manifest-path automation/phone/ios/Cargo.toml",
            ],
            stage,
            &envs,
            log_buf,
        )?;
    } else {
        run_cmd_captured(
            "bash",
            &[
                "-c",
                "scripts/cargo-locked.sh clippy --workspace --all-targets -- -D dead_code && scripts/cargo-locked.sh test --workspace && scripts/cargo-locked.sh test --manifest-path automation/phone/ios/Cargo.toml && bash automation/desktop/chat.test.sh && swiftc -parse-as-library -target $(uname -m)-apple-macos13 -typecheck cloud/server/ServerApp.swift",
            ],
            stage,
            &envs,
            log_buf,
        )?;
    }

    if run_mode != "release" && run_mode != "phone" {
        return Ok(("Mac CI checks passed".into(), Vec::new()));
    }

    let out = stage.join("out");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let worker_url = cfg.worker_url.trim_end_matches('/');
    let notary_profile = std::env::var("HIVE_NOTARY_PROFILE").unwrap_or_else(|_| "hive".into());

    if run_mode == "release" {
        *phase.lock().unwrap() = "mac-universal-build".into();
        let build_script = format!(
            r#"set -euo pipefail
scripts/cargo-locked.sh build --release -p hive -p hive-server --target aarch64-apple-darwin
scripts/cargo-locked.sh build --release -p hive -p hive-server --target x86_64-apple-darwin
mkdir -p out
for p in hive hive-server; do
  lipo -create -output "out/$p-macos" "{td}/aarch64-apple-darwin/release/$p" "{td}/x86_64-apple-darwin/release/$p"
done
id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ {{ print $2; exit }}')
[ -n "$id" ] || {{ echo "Missing Developer ID Application certificate"; exit 1; }}
CI=1 HIVE_SKIP_NOTARIZE=1 automation/desktop/package.sh mac out/Hive.app out/hive-macos out/hive-server-macos
ditto -c -k --keepParent out/Hive.app out/app.zip
codesign -f -s "$id" -o runtime --timestamp out/hive-server-macos
cloud/server/package.sh mac "out/Hive Server.app" out/hive-server-macos
mkdir -p out/s && cp -R out/hive-server-macos "out/Hive Server.app" out/s/ && ditto -c -k out/s out/server.zip
notarize() {{
  local attempt rc=1
  for attempt in 1 2 3; do
    rc=0
    xcrun notarytool submit "$1" --keychain-profile "{np}" --wait >"$2" 2>&1 || rc=$?
    cat "$2"
    if [ "$rc" -eq 0 ] && grep -q "status: Accepted" "$2"; then return 0; fi
    [ "$attempt" -lt 3 ] && sleep 10
  done
  return 1
}}
staple_retry() {{
  local attempt
  for attempt in 1 2 3 4; do
    if xcrun stapler staple "$1"; then return 0; fi
    [ "$attempt" -lt 4 ] && sleep 5
  done
  return 1
}}
notarize out/app.zip out/notary-app.log & p1=$!
notarize out/server.zip out/notary-server.log & p2=$!
wait "$p1"
wait "$p2"
staple_retry out/Hive.app
ditto -c -k --keepParent out/Hive.app out/Hive-Mac.zip
staple_retry "out/Hive Server.app"
ditto -c -k --keepParent "out/Hive Server.app" out/hive-server-macos.zip
mkdmg() {{ for i in 1 2 3; do rm -f "$3" && hdiutil create -volname "$1" -srcfolder "$2" -format UDZO "$3" && return 0; sleep 3; done; return 1; }}
mkdir -p out/sdmg
mv "out/Hive Server.app" out/sdmg/
mkdmg "Install Hive Server" out/sdmg out/Hive-Server.dmg
mkdir -p out/dmg
mv out/Hive.app out/dmg/
mkdmg "Install Hive" out/dmg out/Hive-Mac.dmg
codesign -f -s "$id" --timestamp out/Hive-Server.dmg
codesign -f -s "$id" --timestamp out/Hive-Mac.dmg
notarize out/Hive-Server.dmg out/notary-server-dmg.log & p1=$!
notarize out/Hive-Mac.dmg out/notary-mac-dmg.log & p2=$!
wait "$p1"
wait "$p2"
staple_retry out/Hive-Server.dmg
xcrun stapler validate out/Hive-Server.dmg
staple_retry out/Hive-Mac.dmg
xcrun stapler validate out/Hive-Mac.dmg
spctl -a -vv -t open --context context:primary-signature out/Hive-Mac.dmg
spctl -a -vv -t open --context context:primary-signature out/Hive-Server.dmg
rm -rf out/app.zip out/server.zip out/notary-*.log out/s out/dmg out/sdmg
cp product-design/web/chat.js product-design/inter.woff2 automation/browser/
(cd automation/browser && zip -qr ../../out/Hive-Browser.zip . -x '.*' 'browser.test.cjs' 'chat.test.cjs' 'SPECS.md')
"#,
            td = target_dir,
            np = notary_profile
        );
        run_cmd_captured("bash", &["-c", &build_script], stage, &envs, log_buf)?;
    }

    let touches_phone = run_mode == "phone"
        || std::env::var("HIVE_BUILD_PHONE").is_ok_and(|v| v == "1")
        || changed_files.is_empty()
        || changed_files.iter().any(|f| {
            f.starts_with("automation/phone/ios/")
                || f == "automation/phone/provision.rs"
                || f.starts_with("automation/browser/")
                || f == "product-design/web/chat.js"
                || f == "product-design/icon.png"
        });

    let mut ios_updated = false;
    if touches_phone {
        *phase.lock().unwrap() = "ios-build".into();
        let phone_script = format!(
            r#"set -euo pipefail
mkdir -p target/HivePhone/profiles
ios_id=$(security find-identity -v -p codesigning 2>/dev/null | awk '/Apple Development|iPhone Developer/ {{ print $2; exit }}')
if [ -n "$ios_id" ] && [ -n "${{ASC_KEY_P8:-}}" ] && [ -n "${{ASC_KEY_ID:-}}" ] && [ -n "${{ASC_ISSUER_ID:-}}" ]; then
  HIVE_IOS_IDENTITY="$ios_id" CARGO_TARGET_DIR="{td}/provision" scripts/cargo-locked.sh run --locked --release -q -p hive-phone --bin hive-provision -- target/HivePhone/profiles app.hive.xctrunner app.hive.xctrunner.loopback app.hive.xctrunner.safari
elif [ -n "$ios_id" ]; then
  python3 - <<'PYPROF'
import glob, os, plistlib, re, subprocess
out = "target/HivePhone/profiles"
os.makedirs(out, exist_ok=True)
devices = set()
for bid in ("app.hive.xctrunner", "app.hive.xctrunner.loopback", "app.hive.xctrunner.safari"):
    best = None
    for p in sorted(glob.glob(os.path.expanduser("~/Library/Developer/Xcode/UserData/Provisioning Profiles/*.mobileprovision")), key=os.path.getmtime, reverse=True):
        raw = subprocess.run(["security", "cms", "-D", "-i", p], capture_output=True).stdout
        m = re.search(rb"<\?xml.*?</plist>", raw, re.S)
        if not m: continue
        doc = plistlib.loads(m.group(0))
        ent = doc.get("Entitlements", {{}})
        app_id = ent.get("application-identifier", "")
        if app_id.endswith("." + bid):
            best = (p, ent, doc.get("ProvisionedDevices", []))
            break
    if best:
        p, ent, devs = best
        open(f"{{out}}/{{bid}}.mobileprovision", "wb").write(open(p, "rb").read())
        with open(f"{{out}}/{{bid}}.entitlements", "wb") as f:
            plistlib.dump(ent, f, fmt=plistlib.FMT_XML)
        for d in devs:
            devices.add(d.replace("-", "").upper())
import hashlib, json
listed = [hashlib.sha256(d.encode()).hexdigest() for d in sorted(devices)]
open(f"{{out}}/devices.json", "w").write(json.dumps(listed))
PYPROF
fi
CARGO_TARGET_DIR="{td}/phone-launcher" scripts/cargo-locked.sh build --locked --release --target aarch64-apple-ios --manifest-path automation/phone/ios/Cargo.toml
export CARGO_TARGET_DIR="{td}/phone-launcher" HIVE_OTA_SITE="{wurl}"
[ -f target/HivePhone/profiles/app.hive.xctrunner.mobileprovision ] && export HIVE_IOS_IDENTITY="$ios_id" || true
automation/phone/ios/build.sh
[ -f target/Hive.ipa ] && cp target/Hive.ipa out/Hive.ipa || true
[ -f target/Hive-Unsigned.ipa ] && cp target/Hive-Unsigned.ipa out/Hive-Unsigned.ipa || true
if [ -d target/pages ]; then
  for f in manifest.plist phone.json source.json icon.png index.html; do
    [ -f "target/pages/$f" ] && cp "target/pages/$f" "out/$f" || true
  done
fi
printf '%s\n' "{sha}" > out/phone-version
"#,
            td = target_dir,
            wurl = worker_url,
            sha = sha
        );
        run_cmd_captured("bash", &["-c", &phone_script], stage, &envs, log_buf)?;
        ios_updated = true;
    }

    *phase.lock().unwrap() = "upload-r2".into();
    let uploaded = upload_out_dir(cfg, sha, &out, ios_updated, true, run_mode == "release", log_buf)?;
    Ok((format!("Mac verify + {run_mode} uploaded {} artifact(s)", uploaded.len()), uploaded))
}

fn process_one_job(cfg: &Config) -> Result<bool, String> {
    let base = cfg.worker_url.trim_end_matches('/');
    let arch = Command::new("uname")
        .arg("-m")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let claim = api_post_json(
        &format!("{base}/api/builders/claim"),
        &cfg.builder_token,
        &json!({
            "builder_id": cfg.builder_id,
            "platform": cfg.platform,
            "arch": arch,
            "capabilities": [cfg.platform, "verify", "release"]
        }),
    )?;
    let Some(job) = claim["job"].as_object() else {
        return Ok(false);
    };
    let job_id = job["id"].as_i64().unwrap_or(0);
    let sha = job["sha"].as_str().unwrap_or("").to_string();
    let ref_name = job["ref"].as_str().unwrap_or("").to_string();
    let pr_number = job["pr_number"].as_i64().unwrap_or(0);
    let run_mode = job["run_mode"].as_str().unwrap_or("check").to_string();
    let changed_files: Vec<String> = job["changed_files"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();

    let log_buf = Arc::new(Mutex::new(String::new()));
    let phase = Arc::new(Mutex::new("cloning".to_string()));
    let stop_hb = Arc::new(AtomicBool::new(false));
    let hb_stop = Arc::clone(&stop_hb);
    let hb_phase = Arc::clone(&phase);
    let hb_log = Arc::clone(&log_buf);
    let hb_url = format!("{base}/api/builders/heartbeat");
    let hb_tok = cfg.builder_token.clone();
    let hb_bid = cfg.builder_id.clone();

    let hb_handle = std::thread::spawn(move || {
        while !hb_stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(20));
            if hb_stop.load(Ordering::Relaxed) {
                break;
            }
            let cur_phase = hb_phase.lock().map(|g| g.clone()).unwrap_or_default();
            let _ = api_post_json(
                &hb_url,
                &hb_tok,
                &json!({
                    "builder_id": hb_bid,
                    "job_id": job_id,
                    "phase": cur_phase,
                    "log_tail": tail_log(&hb_log, 10_000)
                }),
            );
        }
    });

    let stage_dir = std::env::temp_dir().join(format!("hive-ci-{}", cfg.platform)).join(&sha[..sha.len().min(12)]);
    let res = clone_isolated_commit(&cfg.repo_dir, &stage_dir, &sha, &ref_name, pr_number, &log_buf).and_then(|()| {
        if cfg.platform == "mac" {
            execute_mac_job(cfg, &stage_dir, &sha, &run_mode, &changed_files, &phase, &log_buf)
        } else {
            execute_linux_job(cfg, &stage_dir, &sha, &run_mode, &phase, &log_buf)
        }
    });
    let _ = fs::remove_dir_all(&stage_dir);

    stop_hb.store(true, Ordering::Relaxed);
    let _ = hb_handle.join();

    let (conclusion, summary, artifacts) = match res {
        Ok((msg, arts)) => ("success", msg, arts),
        Err(err) => ("failure", err, Vec::new()),
    };
    let _ = api_post_json(
        &format!("{base}/api/builders/complete"),
        &cfg.builder_token,
        &json!({
            "builder_id": cfg.builder_id,
            "job_id": job_id,
            "conclusion": conclusion,
            "summary": summary,
            "log_tail": tail_log(&log_buf, 14_000),
            "artifacts": artifacts
        }),
    );
    Ok(true)
}

fn parse_flag(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("usage: hive-builder <run|upload|dispatch> ...");
        std::process::exit(2);
    };
    let env_maps = default_env_maps();
    let worker_url = parse_flag(&args, "--worker-url")
        .or_else(|| {
            let v = resolve_env_or_file("HIVE_RELEASES_URL", &env_maps);
            (!v.is_empty()).then_some(v)
        })
        .unwrap_or_else(|| DEFAULT_WORKER_URL.into());
    let token = parse_flag(&args, "--token").unwrap_or_else(|| resolve_env_or_file("HIVE_BUILDER_TOKEN", &env_maps));
    if token.is_empty() {
        eprintln!("HIVE_BUILDER_TOKEN is required (env or ci-builder.env)");
        std::process::exit(1);
    }

    match cmd {
        "upload" => {
            let prefix = parse_flag(&args, "--prefix").unwrap_or_else(|| "latest".into());
            let mut skip_next = false;
            let mut files = Vec::new();
            for a in args.iter().skip(1) {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if matches!(a.as_str(), "--worker-url" | "--token" | "--prefix") {
                    skip_next = true;
                    continue;
                }
                files.push(PathBuf::from(a));
            }
            for f in files {
                let name = f.file_name().and_then(|s| s.to_str()).unwrap_or("artifact");
                let key = format!("{}/{name}", prefix.trim_matches('/'));
                match upload_file(&worker_url, &token, &key, &f) {
                    Ok((sz, sha)) => println!("Uploaded {key} ({sz} bytes, sha256={sha})"),
                    Err(e) => {
                        eprintln!("Upload error for {key}: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
        "dispatch" => {
            let raw_sha = parse_flag(&args, "--sha").unwrap_or_else(|| "HEAD".into());
            let sha = Command::new("git")
                .args(["rev-parse", &raw_sha])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(raw_sha);
            let mode = parse_flag(&args, "--mode").unwrap_or_else(|| "release".into());
            let plats: Vec<String> = parse_flag(&args, "--platforms")
                .unwrap_or_else(|| "linux,mac".into())
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            match api_post_json(
                &format!("{}/api/jobs/dispatch", worker_url.trim_end_matches('/')),
                &token,
                &json!({ "sha": sha, "mode": mode, "platforms": plats }),
            ) {
                Ok(v) => println!("{v}"),
                Err(e) => {
                    eprintln!("Dispatch failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        "run" => {
            let platform = parse_flag(&args, "--platform").unwrap_or_else(|| {
                if cfg!(target_os = "macos") { "mac".into() } else { "linux".into() }
            });
            let repo_dir = PathBuf::from(parse_flag(&args, "--repo-dir").unwrap_or_else(|| "/opt/hive".into()));
            let builder_id = parse_flag(&args, "--builder-id").unwrap_or_else(|| default_builder_id(&platform));
            let once = args.iter().any(|a| a == "--once");
            let poll_secs = parse_flag(&args, "--poll-secs").and_then(|s| s.parse().ok()).unwrap_or(10);
            let cfg = Config { worker_url, builder_token: token, repo_dir, builder_id, platform, poll_secs };
            loop {
                match process_one_job(&cfg) {
                    Ok(true) if once => break,
                    Ok(true) => continue,
                    Ok(false) if once => break,
                    Ok(false) => {}
                    Err(e) => eprintln!("[hive-builder] poll error: {e}"),
                }
                std::thread::sleep(Duration::from_secs(cfg.poll_secs));
            }
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_loader_parses_comments_and_quotes() {
        let dir = std::env::temp_dir().join(format!("hive-builder-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("test.env");
        fs::write(&p, "# comment\nHIVE_BUILDER_TOKEN=\"tok123\"\nHIVE_RELEASES_URL=https://hive-releases.pages.dev\n").unwrap();
        let m = load_env_file(&p);
        assert_eq!(m.get("HIVE_BUILDER_TOKEN").map(String::as_str), Some("tok123"));
        assert_eq!(m.get("HIVE_RELEASES_URL").map(String::as_str), Some("https://hive-releases.pages.dev"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn urlencoding_encodes_slashes_and_spaces() {
        assert_eq!(urlencoding_minimal("v/abc/Hive Mac.dmg"), "v%2Fabc%2FHive%20Mac.dmg");
    }

    #[test]
    fn build_fetch_refspecs_handles_pr_and_branch() {
        assert_eq!(
            build_fetch_refspecs("deadbeef", "refs/heads/main", 0),
            vec!["refs/heads/main", "deadbeef"]
        );
        assert_eq!(
            build_fetch_refspecs("deadbeef", "refs/pull/42/merge", 42),
            vec!["+refs/pull/42/head:refs/remotes/origin/pr-42", "refs/heads/main", "deadbeef"]
        );
    }

    #[test]
    fn build_fetch_remotes_uses_real_origin_url_not_local_clone_alias() {
        assert_eq!(
            build_fetch_remotes("https://github.com/agenticaiuw/hive.git"),
            vec![("https://github.com/agenticaiuw/hive.git".to_string(), false)]
        );
        assert_eq!(
            build_fetch_remotes("git@github.com:agenticaiuw/hive.git"),
            vec![
                ("git@github.com:agenticaiuw/hive.git".to_string(), true),
                ("https://github.com/agenticaiuw/hive.git".to_string(), false),
            ]
        );
    }
}
