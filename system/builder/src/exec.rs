//! Subprocess execution with captured rolling logs and PATH tool probing.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub(crate) fn run_cmd_captured(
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

pub(crate) fn append_log(log_buf: &Arc<Mutex<String>>, text: &str) {
    if let Ok(mut g) = log_buf.lock() {
        g.push_str(text);
        if g.len() > 64_000 {
            let cut = g.len() - 48_000;
            let safe_cut = g.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| i).unwrap_or(cut);
            g.drain(..safe_cut);
        }
    }
}

pub(crate) fn tail_log(log_buf: &Arc<Mutex<String>>, max_bytes: usize) -> String {
    let Ok(g) = log_buf.lock() else { return String::new() };
    if g.len() <= max_bytes {
        g.clone()
    } else {
        let cut = g.len() - max_bytes;
        let safe = g.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| i).unwrap_or(cut);
        g[safe..].to_string()
    }
}

pub(crate) fn tool_exists(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}
