//! Warm Linux & Apple Silicon Mac CI/Release builder daemon for Cloudflare Worker + R2.

mod config;
mod exec;
mod git;
mod linux;
mod mac;
mod runner;
mod upload;

#[cfg(test)]
mod tests;

use config::{default_builder_id, default_env_maps, parse_flag, resolve_env_or_file, Config, DEFAULT_WORKER_URL};
use runner::process_one_job;
use serde_json::json;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use upload::{api_post_json, upload_file};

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
