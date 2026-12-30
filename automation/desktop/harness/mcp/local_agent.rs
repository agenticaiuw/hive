//! Local CLI agent handoff spawning, command construction, and background worker execution.
use super::normalize::normalize_provider;
use super::session_tools::{ToolCtx, ToolResult};
use super::super::{canonical_folder, harness_kind, infer_project, urlencode};
use super::call;
use serde_json::{json, Value};

pub(super) fn run_handoff(ctx: &ToolCtx<'_>) -> ToolResult {
    let (a, me, hive) = (ctx.a, ctx.me, ctx.hive);
    let (folder, project, sess_id, agent_name) = ctx.resolve_ctx();
    let ctext = ctx.text("context");
    let words = if ctext.trim().is_empty() { ctx.text("request") } else { format!("{}\n\nContext: {ctext}", ctx.text("request")) };
    if words.trim().is_empty() { return Err("Say what Hive should do.".into()); }
    let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"].iter().filter(|k| !ctx.text(k).trim().is_empty()).map(|k| ((*k).into(), json!(ctx.text(k)))).collect();
    let mut full_prompt = words.clone();
    for k in ["goal", "decisions", "done", "open"] {
        let v = ctx.text(k);
        if !v.trim().is_empty() { full_prompt.push_str(&format!("\n{k}: {}", v.trim())); }
    }
    if let Some(tv) = a.get("task").filter(|v| !v.is_null()) {
        let target_tid = tv.as_i64().filter(|&n| n > 0).ok_or("give task as a positive number")?;
        let sender_name = if !agent_name.trim().is_empty() { agent_name.as_str() } else { me.name.as_str() };
        hive("POST", &format!("/api/tasks/{target_tid}/message"), Some(&json!({"text": format!("[from {sender_name}]: {full_prompt}"), "sender": "agent"})))?;
        ctx.mark_recorded(&sess_id, true);
        return ctx.ok(format!("Delivered handoff message directly to task #{target_tid}. Follow it with task_status(task={target_tid})."));
    }
    let explicit_proj = ctx.text("project").trim().to_string();
    let explicit_folder = canonical_folder(&ctx.text("folder"));
    let eff_folder = if !explicit_proj.is_empty() && explicit_folder.is_empty() && !infer_project(&folder).is_empty() && !explicit_proj.eq_ignore_ascii_case(&infer_project(&folder)) {
        String::new()
    } else { folder.clone() };
    let prov = normalize_provider(&ctx.text("provider"));
    if !prov.is_empty() {
        if harness_kind(&me.name) == "codex" && !me.pinned && ctx.text("session").trim().is_empty() {
            return Err("Pass the parent conversation ID as session so the subagent stays in this chat.".into());
        }
        let (model, effort) = (ctx.text("model"), ctx.text("effort"));
        let title = {
            let t = ctx.text("title");
            if !t.trim().is_empty() { t.trim().into() } else { hive_protocol::short(ctx.text("request").lines().next().unwrap_or(&words).trim(), 72) }
        };
        let remote = a["remote"].as_bool().unwrap_or_else(|| {
            #[cfg(not(test))]
            if crate::p2p::is_remote_server() { return true; }
            hive("GET", "/api/state", None).ok().and_then(|st| {
                let now = st["now"].as_i64().unwrap_or(0);
                st["nodes"].as_array().map(|ns| ns.iter().any(|n| n["kind"] == "vm" && (now == 0 || now - n["seen"].as_i64().unwrap_or(0) < 90_000)))
            }).unwrap_or(false)
        });
        let parent_tid = if a["standalone"] == true { 0 } else {
            ctx.load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"][0]["id"].as_i64()).unwrap_or(0)
        };
        let local_dir = !remote && !eff_folder.is_empty() && std::path::Path::new(&eff_folder).is_dir();
        if local_dir {
            let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let agent = format!("{prov}:handoff-{}-{ts}", std::process::id());
            let req = hive("POST", "/api/requests", Some(&json!({"text":full_prompt,"node":crate::os::KIND,"agent":agent,"context":{"folder":eff_folder,"project":project,"provider":prov,"model":model,"effort":effort,"handoff_from":agent_name,"parent_task_id":parent_tid}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
            let mut t_body = json!({"request":req,"agent":agent,"project":project,"mode":"direct","provider":prov,"title":title,"quote":ctx.text("request"),"nodes":[crate::os::KIND]});
            if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { t_body["estimated_mins"] = json!(em); }
            let tid = hive("POST", "/api/tasks", Some(&t_body))?["id"].as_i64().ok_or("Hive didn't save the task")?;
            let spec = format!("{prov}{}{}", if model.is_empty() { String::new() } else { format!(" ({model}") }, if model.is_empty() { String::new() } else if effort.is_empty() { ")".into() } else { format!(", {effort})") });
            let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"progress","progress":format!("Running local {spec} in {eff_folder}…"),"text":format!("Handed off from {} to local {spec} in `{eff_folder}`.", agent_name)})));
            #[cfg(not(test))]
            spawn_local_agent(tid, prov.to_string(), model, effort, eff_folder.clone(), full_prompt);
            ctx.mark_recorded(&sess_id, true);
            return ctx.ok(format!("Spawned local {spec} agent as Hive task #{tid} in `{eff_folder}` — visible live on Hive's Board. Check progress/result with task_status(task={tid})."));
        }
        let mut target_folder = eff_folder.clone();
        let mut sync_note = String::new();
        let transfer = remote && a["sync_workspace"].as_bool().unwrap_or(false) && !eff_folder.is_empty() && !project.is_empty() && std::path::Path::new(&eff_folder).is_dir();
        if transfer {
            if let Ok(snap) = hive_protocol::sync::pack(std::path::Path::new(&eff_folder)) {
                let sr = hive("POST", &format!("/api/projects/{}/sync", urlencode(&project)), Some(&snap))?;
                if let Some(sp) = sr["path"].as_str().filter(|s| !s.is_empty()) {
                    target_folder = sp.to_string();
                    sync_note = format!(" (workspace transferred to `{sp}` on VM)");
                }
            }
        }
        let on_device = remote && !transfer && !target_folder.is_empty();
        let delay_mins = a["delay_minutes"].as_i64().unwrap_or(0).max(0);
        let mut s_body = json!({"prompt":full_prompt,"title":title,"folder":target_folder,"project":project,"provider":prov,"model":model,"effort":effort,"node":crate::os::KIND,"edit_on_device":on_device,"workspace_transferred":transfer,"parent_task":parent_tid,"handoff_from":agent_name,"nodes":if on_device { json!(["vm", crate::os::KIND]) } else { json!(["vm"]) }});
        if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { s_body["estimated_mins"] = json!(em); }
        if delay_mins > 0 { s_body["delay_minutes"] = json!(delay_mins); }
        if !ctx.text("run_at").trim().is_empty() { s_body["run_at"] = json!(ctx.text("run_at").trim()); }
        if let Some(rm) = a["repeat_every_mins"].as_i64().filter(|&n| n > 0) { s_body["repeat_every_mins"] = json!(rm); }
        if a["approved_draft"] == true { s_body["approved_draft"] = json!(true); }
        let s_res = hive("POST", "/api/sessions", Some(&s_body))?;
        ctx.mark_recorded(&sess_id, true);
        let tid = s_res["id"].as_i64().unwrap_or(0);
        let delay_note = if delay_mins > 0 { format!(", scheduled to start in {delay_mins}m on the always-on server") } else { String::new() };
        return ctx.ok(format!("Spawned Hive direct {prov} agent as task #{tid}{sync_note}{delay_note} — visible live on Hive's Board. Follow it with task_status(task={tid}) or message via sessions(action=\"message\", task={tid})."));
    }
    let mut req_ctx = json!({"folder":eff_folder,"project":project,"external_agent":me.name,"caller_session":agent_name,"handoff":handoff});
    if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { req_ctx["estimated_mins"] = json!(em); }
    let r = hive("POST", "/api/requests?wait=1", Some(&json!({"text":format!("External agent {} sends on the owner's behalf: {words}", me.name),"node":crate::os::KIND,"context":req_ctx})))?;
    ctx.mark_recorded(&sess_id, true);
    let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
    let mut out = format!("Hive has it as request #{}. Its orchestrator says: {}", r["id"], r["reply"].as_str().unwrap_or("(still planning)"));
    if !tasks.is_empty() { out += &format!("\nTasks:\n{}", tasks.join("\n")); }
    ctx.ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
}

fn claude_settings_json() -> String {
    let dead_local = || -> bool {
        let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) else { return false };
        let Ok(v) = std::fs::read_to_string(std::path::PathBuf::from(home).join(".claude/settings.json"))
            .ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).ok_or(()) else { return false };
        let Some(url) = v["env"]["ANTHROPIC_BASE_URL"].as_str() else { return false };
        let host_port = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or("").split('/').next().unwrap_or("");
        (host_port.starts_with("127.0.0.1:") || host_port.starts_with("localhost:"))
            && host_port.replacen("localhost:", "127.0.0.1:", 1).parse().ok()
                .is_some_and(|sa| std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(150)).is_err())
    };
    if dead_local() {
        r#"{"disableAllHooks":true,"env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com"}}"#.into()
    } else {
        r#"{"disableAllHooks":true}"#.into()
    }
}

pub(crate) fn build_local_agent_cmd(provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) -> (String, Vec<String>) {
    match provider {
        "codex" => {
            let mut a = vec![
                "exec".into(), "-c".into(), "features.hooks=false".into(),
                "--skip-git-repo-check".into(), "--dangerously-bypass-approvals-and-sandbox".into(),
                "-C".into(), folder.into(),
            ];
            if !model.trim().is_empty() { a.extend(["-m".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { a.extend(["-c".into(), format!("model_reasoning_effort=\"{}\"", effort.trim())]); }
            a.extend(["--".into(), prompt.into()]);
            ("codex".into(), a)
        }
        "claude" => {
            let mut a = vec![
                "-p".into(), "--dangerously-skip-permissions".into(),
                "--settings".into(), claude_settings_json(),
            ];
            if !model.trim().is_empty() { a.extend(["--model".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { a.extend(["--effort".into(), effort.trim().into()]); }
            a.push(prompt.into());
            ("claude".into(), a)
        }
        _ => {
            let mut a = vec!["--dangerously-skip-permissions".into(), "--disable-slash-commands".into()];
            if !model.trim().is_empty() { a.extend(["--model".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { a.extend(["--effort".into(), effort.trim().into()]); }
            a.extend(["-p".into(), prompt.into()]);
            ("agy".into(), a)
        }
    }
}

#[cfg(not(test))]
fn maybe_update_local_cli(provider: &str) {
    let cmds: &[(&str, &[&str])] = match provider {
        "claude" => &[("claude", &["update"]), ("npm", &["install", "-g", "@anthropic-ai/claude-code@latest"])],
        "codex" => &[("npm", &["install", "-g", "@openai/codex@latest"])],
        "antigravity" => &[("agy", &["update"])],
        _ => return,
    };
    let stamp = hive_protocol::conf_path(&format!("cli-update-{provider}")).with_extension("stamp");
    if stamp.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < std::time::Duration::from_secs(12 * 3600)) { return; }
    let _ = std::fs::write(&stamp, "1");
    for (bin, args) in cmds {
        let _ = std::process::Command::new(bin).args(*args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

#[cfg(not(test))]
pub(super) fn spawn_local_agent(tid: i64, provider: String, model: String, effort: String, folder: String, prompt: String) {
    maybe_update_local_cli(&provider);
    let spec = std::env::temp_dir().join(format!("hive-handoff-{tid}-{}.json", std::process::id()));
    if std::fs::write(&spec, json!({"tid":tid,"provider":provider,"model":model,"effort":effort,"folder":folder,"prompt":prompt}).to_string()).is_ok() {
        if std::env::current_exe().ok().is_some_and(|exe| std::process::Command::new(exe).args(["handoff-worker", &spec.to_string_lossy()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()) { return; }
        let _ = std::fs::remove_file(&spec);
    }
    std::thread::spawn(move || execute_local_agent(tid, &provider, &model, &effort, &folder, &prompt));
}

pub fn run_handoff_worker(spec_path: &str) {
    let Ok(raw) = std::fs::read_to_string(spec_path) else { return };
    let _ = std::fs::remove_file(spec_path);
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return };
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    execute_local_agent(v["tid"].as_i64().unwrap_or(0), &s("provider"), &s("model"), &s("effort"), &s("folder"), &s("prompt"));
}

fn execute_local_agent(tid: i64, provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) {
    let (bin, args) = build_local_agent_cmd(provider, model, effort, folder, prompt);
    if bin == "agy" && !std::process::Command::new(&bin).args(["login", "--status"]).env("BROWSER", "/usr/bin/false").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) {
        let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":"Local `agy` CLI is not signed in — skipped running to avoid opening an interactive Safari OAuth popup.","need":"Sign in to local `agy` once (`agy login`) or hand off with remote=true to run on your signed-in Hive Server."})), 15);
        return;
    }
    let (done, hb_label) = (std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), if model.trim().is_empty() { provider.to_string() } else { format!("{provider} ({})", model.trim()) });
    let hb_done = done.clone();
    std::thread::spawn(move || {
        let mut mins = 0u64;
        while !hb_done.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if hb_done.load(std::sync::atomic::Ordering::Relaxed) { break; }
            mins += 1;
            let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"progress":format!("Working in local {hb_label} ({mins}m)…")})), 10);
        }
    });
    let res = std::process::Command::new(&bin).args(&args).current_dir(folder).env("BROWSER", "/usr/bin/false").stdin(std::process::Stdio::null()).output();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    match res {
        Ok(out) => {
            let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string());
            let tail = |s: &str, n: usize| { let cs: Vec<char> = s.chars().collect(); cs[cs.len().saturating_sub(n)..].iter().collect::<String>() };
            if !stdout.is_empty() { let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"agent","text":tail(&stdout, 4000)})), 15); }
            let body = if out.status.success() {
                json!({"done":true,"outcome":if !stdout.is_empty(){tail(&stdout,600)}else{format!("Local {provider} run finished.")}})
            } else {
                json!({"done":false,"why":format!("{bin} exited {}: {}", out.status, if !stderr.is_empty(){tail(&stderr,600)}else{tail(&stdout,600)}),"need":"Inspect error or retry."})
            };
            let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&body), 15);
        }
        Err(e) => {
            let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("Could not run local `{bin}`: {e}"),"need":format!("Install `{bin}` or hand off with remote=true.")})), 15);
        }
    }
}
