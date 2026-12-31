//! Top-level `hive` CLI subcommand router.
use crate::cli::{daemon, local, setup, wait_inbox};
use crate::harness::{self, connect, hook, mcp};
use crate::{app_gen, checkpoints, rootd};

fn fail(e: String) -> ! {
    eprintln!("{e}");
    std::process::exit(1)
}

pub fn dispatch(args: &[String]) {
    match args.first().map(|s| s.as_str()) {
        Some("hook") => hook::run(&args[1..]),
        Some("rootd") => {
            if args.get(1).map(String::as_str) == Some("plist") {
                let bin = args.get(2).map(String::as_str).unwrap_or("/Library/PrivilegedHelperTools/app.hive.rootd");
                println!("{}", rootd::launchdaemon_plist(bin));
            } else {
                let sock = args.get(1).map(std::path::PathBuf::from);
                if let Err(e) = rootd::serve(sock.as_deref()) { fail(e); }
            }
        }
        Some("generate-app") => run_generate_app(args),
        Some("checkpoint") => match checkpoints::cli(&args[1..]) {
            Ok(out) => if !out.is_empty() { println!("{out}"); },
            Err(e) => fail(e),
        },
        Some("check-bloat") => {
            let folder = std::env::current_dir().unwrap_or_else(|e| fail(e.to_string()));
            if let Some(reason) = harness::approvals::check_bloat_staged_cli(&folder.to_string_lossy()) { fail(reason); }
        }
        Some("mcp") => mcp::serve(),
        Some("handoff-worker") => { if let Some(spec) = args.get(1) { mcp::run_handoff_worker(spec); } }
        Some("detect") => if args.get(1).map(String::as_str) == Some("--status") { println!("{}", connect::status_json()); } else { println!("{}", connect::detect_json()); },
        Some("doctor") => println!("{}", daemon::status::doctor_json()),
        Some("wait-inbox") => wait_inbox::run_wait_inbox(args, fail),
        Some("local-start") => match local::start_headless() { Ok(c) => println!("{}", serde_json::json!({"ok":true,"server":c.server})), Err(e) => fail(e) },
        Some("reconnect-vm") => match local::reconnect_vm() { Ok(c) => println!("{}", serde_json::json!({"ok":true,"server":c.server})), Err(e) => fail(e) },
        Some("connect") => if args.get(1).map(String::as_str) == Some("--auto-connect") {
            let en = match args.get(2).map(String::as_str) { Some("on" | "true" | "1") => true, Some("off" | "false" | "0") => false, _ => fail("usage: hive connect --auto-connect <on|off>".into()) };
            match connect::set_auto_connect(en) { Ok(m) => println!("{m}"), Err(e) => fail(e) }
        } else {
            match connect::run(args.get(1).map(|s| s.as_str()).unwrap_or("all")) {
                Ok(m) => println!("{m}"),
                Err(e) => fail(e),
            }
        },
        Some("disconnect") => match connect::disconnect(args.get(1).map(|s| s.as_str()).unwrap_or("all")) {
            Ok(m) => println!("{m}"),
            Err(e) => fail(e),
        },
        Some("open") => run_open(args),
        Some("view") => {
            let (tid, file) = (args.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0), args.get(2).map(String::as_str).unwrap_or(""));
            if tid <= 0 || file.is_empty() { fail("usage: hive view <task_id> <file.html>".into()); }
            let html = std::fs::read_to_string(file).unwrap_or_else(|e| fail(format!("read {file}: {e}")));
            match mcp::call("POST", &format!("/api/tasks/{tid}/view"), Some(&serde_json::json!({"html": html, "enforce": true})), 30) {
                Ok(v) => println!("{}", v["message"].as_str().unwrap_or("Updated Workspace view.")),
                Err(e) => fail(e),
            }
        }
        Some("addon") => match args.get(1).map(|s| s.as_str()) {
            Some("install") => match hive_protocol::addon::install(args.get(2).map(|s| s.as_str()).unwrap_or("")) {
                Ok(m) => println!("{m}"),
                Err(e) => fail(e),
            },
            Some("status") => println!("{}", hive_protocol::addon::status_json(args.get(2).map(|s| s.as_str()).unwrap_or("parakeet-voice"))),
            _ => fail("usage: hive addon <install|status> <parakeet-voice|kokoro-tts>".into()),
        },
        Some("join") => match args.get(1) {
            Some(ticket) => match setup::connect_server(ticket, None) {
                Ok(c) => println!("Connected to Hive Server ({}).", c.server),
                Err(e) => fail(e),
            },
            None => fail("usage: hive join <https://...#code>".into()),
        },
        Some("sync") => run_sync(args),
        Some("transcript") => {
            let agent = args.get(1).map(String::as_str).unwrap_or("");
            let start_id = args.get(2).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let tid = args.get(3).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let off = args.get(4).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
            match hive_protocol::read_local_transcript_delta(std::path::Path::new(&home), agent, tid, start_id, off) {
                Some((offset, rows)) => println!("{}", serde_json::json!({"found": true, "offset": offset, "rows": rows})),
                None => println!("{}", serde_json::json!({"found": false, "offset": 0, "rows": []})),
            }
        }
        Some("pull") => {
            let dir = args.get(2).map(std::path::PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            let slug = args.get(1).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| hive_protocol::infer_project(&dir.to_string_lossy()));
            if slug.is_empty() { fail("usage: hive pull [project] [folder]".into()); }
            match mcp::call("GET", &format!("/api/projects/{}/sync", harness::urlencode(&slug)), None, 120).and_then(|snap| hive_protocol::sync::apply(&dir, &snap)) {
                Ok(v) => println!("Pulled `{slug}` from Hive Server into {} ({} files, {}B patch).", dir.display(), v["files_synced"], v["patch_bytes"]),
                Err(e) => fail(e),
            }
        }
        Some("wait") => wait_inbox::run_wait(args, fail),
        Some("verify") => {
            let mut dir = std::env::current_dir().unwrap_or_default();
            let mut base = String::from("HEAD");
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--base" && i + 1 < args.len() { base = args[i + 1].clone(); i += 2; }
                else if !args[i].starts_with('-') { dir = std::path::PathBuf::from(&args[i]); i += 1; }
                else { i += 1; }
            }
            match hive_rules::verifiers::run_cli_verify(&dir, &base) {
                Ok(msg) => println!("{msg}"),
                Err(e) => fail(e),
            }
        }
        Some("--version") => println!("{}", hive_protocol::VERSION),
        None | Some("daemon") => daemon::run_daemon(args),
        _ => fail("usage: hive [daemon [--background]] | hive local-start | hive doctor | hive join <ticket> | hive hook | hive mcp | hive checkpoint <snap|list|diff|restore> | hive detect [--status] | hive connect [claude|codex|gemini|antigravity|cursor|t3|all|--auto-connect <on|off>] | hive disconnect [claude|codex|gemini|antigravity|cursor|t3|all]".into()),
    }
}

fn run_generate_app(args: &[String]) {
    let (mut name, mut summary, mut template, mut swift_source, mut launch) = (String::new(), String::new(), "utility".to_string(), String::new(), true);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" if i + 1 < args.len() => { i += 1; name = args[i].clone(); }
            "--summary" | "--prompt" if i + 1 < args.len() => { i += 1; summary = args[i].clone(); }
            "--template" if i + 1 < args.len() => { i += 1; template = args[i].clone(); }
            "--swift-file" if i + 1 < args.len() => {
                i += 1;
                swift_source = std::fs::read_to_string(&args[i]).unwrap_or_else(|e| fail(format!("read {}: {e}", args[i])));
            }
            "--no-launch" => { launch = false; }
            other if name.is_empty() && !other.starts_with('-') => { name = other.to_string(); }
            _ => {}
        }
        i += 1;
    }
    let spec = app_gen::AppSpec::from_json(&serde_json::json!({
        "name": name, "summary": summary, "template": template, "swift_source": swift_source, "launch": launch
    })).unwrap_or_else(|e| fail(e));
    match app_gen::build_and_sign(&spec, None) {
        Ok(v) => println!("{v}"),
        Err(e) => fail(e),
    }
}

fn run_open(args: &[String]) {
    let arg = args.get(1).map(String::as_str).unwrap_or("tasks").trim();
    let url = if let Ok(tid) = arg.parse::<i64>() {
        format!("hive://task/{tid}")
    } else if arg == "workspace" {
        let cwd = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let proj = hive_protocol::infer_project(&cwd);
        let tid = mcp::call("GET", "/api/sessions", None, 5).ok().and_then(|v| v.as_array().and_then(|a| {
            a.iter().find(|t| !proj.is_empty() && t["project"].as_str() == Some(proj.as_str())).or_else(|| a.first()).and_then(|t| t["id"].as_i64())
        })).unwrap_or(0);
        if tid > 0 { format!("hive://task/{tid}") } else { "hive://tasks".into() }
    } else {
        format!("hive://{arg}")
    };
    setup::open(&url);
}

fn run_sync(args: &[String]) {
    let (mut dir_arg, mut slug_arg, mut i) = (None::<String>, String::new(), 1);
    while i < args.len() {
        if (args[i] == "--slug" || args[i] == "-p") && i + 1 < args.len() {
            slug_arg = args[i + 1].clone(); i += 2;
        } else if dir_arg.is_none() {
            dir_arg = Some(args[i].clone()); i += 1;
        } else { i += 1; }
    }
    let dir = dir_arg.map(std::path::PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let slug = if !slug_arg.trim().is_empty() { slug_arg.trim().to_string() } else { hive_protocol::infer_project(&dir.to_string_lossy()) };
    if slug.is_empty() { fail("Give a project folder to sync.".into()); }
    match hive_protocol::sync::pack(&dir).and_then(|snap| mcp::call("POST", &format!("/api/projects/{}/sync", harness::urlencode(&slug)), Some(&snap), 120)) {
        Ok(v) => println!("Synced `{slug}` to Hive Server ({}).", v["path"].as_str().unwrap_or("ok")),
        Err(e) => fail(e),
    }
}
