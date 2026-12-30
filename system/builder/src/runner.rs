//! Single-job claim, heartbeat loop, isolated execution, and completion reporting.

use crate::config::Config;
use crate::exec::tail_log;
use crate::git::clone_isolated_commit;
use crate::linux::execute_linux_job;
use crate::mac::execute_mac_job;
use crate::upload::api_post_json;
use serde_json::json;
use std::fs;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

pub(crate) fn process_one_job(cfg: &Config) -> Result<bool, String> {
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
