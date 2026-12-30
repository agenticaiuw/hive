use super::env::worker_cmd;
use super::plan_parse::{parse_agy_plan, parse_claude_plan, parse_json_text};
use super::stream::{Ev, StreamParser};
use crate::hive::{Engine, NO_HOOKS};
use hive_protocol::short;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

fn plan_err(who: &str, out: &str, err: &str, e: String) -> String {
    let err_t = err.trim();
    if !err_t.is_empty() && (out.trim().is_empty() || e == "empty planner answer") {
        format!("{who} failed: {}", short(err_t, 200))
    } else {
        e
    }
}

pub struct PlanOpts<'a> {
    pub prompt: &'a str,
    pub schema: &'a Value,
    pub input: &'a str,
    pub mcp_url: Option<&'a str>,
    pub selection: (&'a str, &'a str),
    pub timeout_secs: u64,
    pub read_only: bool,
}

pub(super) fn extract_attachment_paths(prompt: &str, input: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut imgs: Vec<PathBuf> = Vec::new();
    let mut add = |raw: &str| {
        let p = PathBuf::from(raw.trim().trim_matches('"').trim_matches('\''));
        if !p.is_file() { return; }
        if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
            let pb = parent.to_path_buf();
            if !dirs.contains(&pb) { dirs.push(pb); }
        }
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "heic" | "heif" | "bmp") && !imgs.contains(&p) {
            imgs.push(p);
        }
    };
    for text in [prompt, input] {
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("Attachment:") { add(rest); }
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(input) {
        for path in v["EXPLICIT_OWNER_COMMITMENTS"]["attached_files"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            add(path);
        }
    }
    (dirs, imgs)
}

pub(in crate::hive) fn agy_model_args(cmd: &mut Command, model: &str, effort: &str) {
    let clean = crate::hive::model_routing::canonicalize_display_model(model);
    let eff = crate::hive::model_routing::extract_inline_effort(model).unwrap_or(effort);
    let final_model = if clean != model && !eff.is_empty() && crate::hive::agy_needs_effort_flag(&clean) {
        format!("{clean}-{eff}")
    } else {
        clean
    };
    cmd.args(["--model", &final_model]);
    if crate::hive::agy_needs_effort_flag(&final_model) {
        cmd.args(["--effort", eff]);
    }
}

pub fn plan(eng: &Engine, cwd: &Path, state: &Path, o: PlanOpts<'_>) -> Result<(Value, Option<Value>), String> {
    let (prompt, schema, input, mcp_url, selection, timeout_secs, read_only) =
        (o.prompt, o.schema, o.input, o.mcp_url, o.selection, o.timeout_secs, o.read_only);
    let (att_dirs, att_imgs) = extract_attachment_paths(prompt, input);
    match eng {
        Engine::Claude { cmd, env } => {
            let mut c = worker_cmd(cmd, env, env, cwd, state);
            c.args([
                "-p",
                "--output-format",
                "json",
                "--json-schema",
                &schema.to_string(),
                "--model",
                selection.0,
                "--effort",
                selection.1,
                "--append-system-prompt",
                prompt,
                "--strict-mcp-config",
                "--no-session-persistence",
                "--settings",
                NO_HOOKS,
            ]);
            if read_only {
                let needs_read = !att_dirs.is_empty()
                    || input.contains("Attachment:")
                    || prompt.contains("ATTACHED OWNER IMAGES/FILES")
                    || prompt.contains("inspect the listed changed files")
                    || prompt.contains("read_file")
                    || prompt.contains("inspect files");
                c.args(["--tools", if needs_read { "Read" } else { "" }]);
            } else {
                c.args(["--permission-mode", "bypassPermissions", "--dangerously-skip-permissions"]);
            }
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
            if let Some(u) = mcp_url {
                c.args(["--mcp-config", &json!({"mcpServers":{"hive":{"type":"http","url":u}}}).to_string()]);
            }
            let (out, err) = run_timed(c, input, timeout_secs)?;
            parse_claude_plan(&out).map_err(|e| plan_err("Claude Code", &out, &err, e))
        }
        Engine::Codex { cmd, env } => {
            let pool = crate::hive::warm_pool::shared_for_state(state);
            let sf = pool.cached_schema("plan", &schema.to_string())?;
            let mut c = worker_cmd(cmd, env, env, cwd, state);
            c.args([
                "exec",
                "--json",
                "--ignore-user-config",
                "--ephemeral",
                "--skip-git-repo-check",
                "-C",
                &cwd.to_string_lossy(),
                "-m",
                selection.0,
                "-c",
                &format!("model_reasoning_effort=\"{}\"", selection.1),
                "--output-schema",
                &sf.to_string_lossy(),
            ]);
            if read_only {
                c.args(["--sandbox", "read-only"]);
            } else {
                c.arg("--dangerously-bypass-approvals-and-sandbox");
            }
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
            for img in &att_imgs {
                c.args(["-i", &img.to_string_lossy()]);
            }
            if let Some(u) = mcp_url {
                c.args([
                    "-c",
                    &format!("mcp_servers.hive.url=\"{u}\""),
                    "-c",
                    "mcp_servers.hive.tool_timeout_sec=1200",
                ]);
            }
            c.arg("-");
            let (out, err) = run_timed(c, &format!("{prompt}\n\n{input}"), timeout_secs)?;
            let (mut p, mut last, mut usage, mut fail) = (StreamParser::default(), String::new(), None, None);
            for ev in out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).flat_map(|v| p.parse(&v)) {
                match ev {
                    Ev::Text(t) => last = t,
                    Ev::Usage(_, u) => usage = Some(u),
                    Ev::Error(e) => fail = Some(e),
                    _ => {}
                }
            }
            if let Some(e) = fail {
                return Err(format!("planner error: {e}"));
            }
            parse_json_text(&last).map(|v| (v, usage)).map_err(|e| plan_err("Codex", &last, &err, e))
        }
        Engine::Antigravity { cmd, env } => {
            let pool = crate::hive::warm_pool::shared_for_state(state);
            let sf = pool.cached_schema("plan", &schema.to_string())?;
            let (_agy_lease, e) = pool.acquire_agy_home(env, &crate::util::random(12), mcp_url)?;
            let mut c = worker_cmd(cmd, &e, env, cwd, state);
            c.env("BROWSER", "/usr/bin/false");
            c.args(["--output-format", "json", "--json-schema", &sf.to_string_lossy(), "--disable-slash-commands"]);
            agy_model_args(&mut c, selection.0, selection.1);
            for d in &att_dirs {
                c.args(["--add-dir", &d.to_string_lossy()]);
            }
            c.args(["--print", &short(&format!("{prompt}\n\n{input}"), 110_000)]);
            if !read_only {
                c.arg("--dangerously-skip-permissions");
            }
            let (out, err) = run_timed(c, "", timeout_secs)?;
            parse_agy_plan(&out).map_err(|e| plan_err("Antigravity", &out, &err, e))
        }
    }
}

fn run_timed(c: Command, input: &str, secs: u64) -> Result<(String, String), String> {
    if input.is_empty() {
        return hive_protocol::run_timed_cmd(c, secs)
            .map(|(_, o, e)| (o, e))
            .map_err(|e| if e.starts_with("timed out") { "the planner took too long".into() } else { format!("couldn't spawn planner: {e}") });
    }
    let mut guard = hive_protocol::process::ProcessGroupGuard::spawn(c)
        .map_err(|e| format!("couldn't spawn planner: {e}"))?;
    let (mut stdin, mut stdout, mut stderr) = {
        let child = guard.child_mut().unwrap();
        (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap())
    };
    let data = input.to_string();
    std::thread::spawn(move || {
        if !data.is_empty() {
            stdin.write_all(data.as_bytes()).ok();
        }
    });
    let ((tx, rx), (etx, erx)) = (mpsc::channel(), mpsc::channel());
    std::thread::spawn(move || {
        let mut s = String::new();
        stdout.read_to_string(&mut s).ok();
        tx.send(s).ok();
    });
    std::thread::spawn(move || {
        let mut s = String::new();
        stderr.read_to_string(&mut s).ok();
        etx.send(s).ok();
    });
    let got = rx.recv_timeout(Duration::from_secs(secs));
    guard.terminate_now();
    Ok((
        got.map_err(|_| "the planner took too long".to_string())?,
        erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default(),
    ))
}
