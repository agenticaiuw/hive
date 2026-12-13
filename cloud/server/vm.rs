//! VM helpers: screen capture, encrypted credentials vault, self-reinstall, first-run onboarding, and SQLite backup.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn x_env() -> [(&'static str, &'static str); 2] {
    [("DISPLAY", ":99"), ("XAUTHORITY", "/home/ubuntu/.Xauthority-99")]
}

pub fn screen() -> Option<Vec<u8>> {
    Command::new("vm-shot").output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
}

fn xdotool_type(secret: &str) -> Result<(), String> {
    let mut c = Command::new("xdotool")
        .args(["type", "--delay", "40", "--file", "-"])
        .envs(x_env())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run xdotool: {e}"))?;
    c.stdin.take().unwrap().write_all(secret.as_bytes()).ok();
    c.wait().is_ok_and(|s| s.success()).then_some(()).ok_or_else(|| "xdotool failed".into())
}

pub fn type_password(site: &str, username: &str) -> Result<String, String> {
    let login = crate::cred::pick(site, username)?;
    xdotool_type(login["password"].as_str().ok_or(format!("No saved password for {site}"))?)?;
    Ok(format!(
        "Typed the password for {} ({}) into the focused field.",
        login["url"].as_str().unwrap_or(site),
        login["username"].as_str().unwrap_or("")
    ))
}

pub fn type_card_field(label: &str, field: &str) -> Result<String, String> {
    xdotool_type(&crate::cred::pick_card(label, field)?)?;
    Ok(format!("Typed saved card '{}' field '{field}'.", if label.is_empty() { "default" } else { label }))
}

fn run_cmd(prog: &str, args: &[&str], dir: &Path, envs: &[(&str, &str)]) -> (bool, String) {
    let mut c = Command::new(prog);
    c.args(args).envs(envs.iter().copied()).current_dir(dir);
    match hive_protocol::run_timed_cmd(c, 300) {
        Ok((ok, out, err)) => (ok, format!("{out}{err}")),
        Err(e) => (false, e),
    }
}

fn tail(out: &str, n: usize) -> String {
    out.chars().rev().take(n).collect::<String>().chars().rev().collect()
}

pub fn head_sha(repo: &Path) -> String {
    let (ok, o) = run_cmd("git", &["rev-parse", "--short=12", "HEAD"], repo, &[]);
    if ok {
        o.trim().into()
    } else {
        String::new()
    }
}

pub fn repo_behind_main(repo: &Path) -> bool {
    let (ok_b, b) = run_cmd("git", &["rev-parse", "--abbrev-ref", "HEAD"], repo, &[]);
    let (_, dirty) = run_cmd("git", &["status", "--porcelain"], repo, &[]);
    if !ok_b || b.trim() != "main" || !dirty.trim().is_empty() { return false; }
    let (ok_f, _) = run_cmd("git", &["fetch", "--quiet", "origin", "main"], repo, &[]);
    let (ok_c, out) = run_cmd("git", &["rev-list", "--count", "HEAD..origin/main"], repo, &[]);
    ok_f && ok_c && out.trim().parse::<u64>().unwrap_or(0) > 0
}

pub struct Reinstall {
    pub commit: String,
    pub previous: String,
    pub changes: Vec<String>,
    pub message: String,
}

pub fn recent_changes(repo: &Path, since: &str, limit: usize) -> Vec<String> {
    let range = if !since.is_empty() && since != head_sha(repo) {
        format!("{since}..HEAD")
    } else {
        "HEAD".into()
    };
    let (ok, out) = run_cmd("git", &["log", "--no-merges", "--pretty=format:%s", "-n", &limit.to_string(), &range], repo, &[]);
    if !ok {
        return vec![];
    }
    out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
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
            let mut cmd = Command::new(bin);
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
    match c.args(args).env("CARGO_TARGET_DIR", "target").current_dir(repo).output() {
        Ok(o) => (
            o.status.success(),
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        ),
        Err(e) => (false, e.to_string()),
    }
}

pub fn reinstall_build(repo: &Path, pull: bool) -> Result<Reinstall, String> {
    let previous = head_sha(repo);
    let mut note = String::new();
    if pull {
        let (ok_b, b_out) = run_cmd("git", &["rev-parse", "--abbrev-ref", "HEAD"], repo, &[]);
        let branch = if ok_b { b_out.trim().to_string() } else { String::new() };
        let (_, dirty) = run_cmd("git", &["status", "--porcelain"], repo, &[]);
        if branch == "main" && dirty.trim().is_empty() {
            let (ok, out) = run_cmd("git", &["pull", "--ff-only", "origin", "main"], repo, &[]);
            if !ok {
                return Err(format!("git pull failed:\n{}", tail(&out, 2000)));
            }
        } else {
            let why = if dirty.trim().is_empty() { "" } else { " with uncommitted edits" };
            note = format!(" (kept local branch '{branch}'{why} without pulling)");
        }
    }
    let commit = head_sha(repo);
    let changes = recent_changes(repo, &previous, 8);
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

pub mod cred {
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    const DIR: &str = "/var/lib/hive-credentials";
    const NAME: &str = "hive-logins";
    fn store() -> String {
        format!("{DIR}/store.cred")
    }
    fn s(v: &Value) -> &str {
        v.as_str().unwrap_or("").trim()
    }
    fn is_card(v: &Value) -> bool {
        s(&v["kind"]) == "card"
    }

    fn host(url: &str) -> String {
        crate::memory::normalize_host(url)
    }

    fn load() -> Result<Vec<Value>, String> {
        if !std::path::Path::new(&store()).exists() {
            return Ok(vec![]);
        }
        let o = Command::new("systemd-creds")
            .args(["decrypt", &format!("--name={NAME}"), &store(), "-"])
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!("couldn't open credentials: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        serde_json::from_slice(&o.stdout).map_err(|e| e.to_string())
    }

    fn save(entries: &[Value]) -> Result<(), String> {
        std::fs::create_dir_all(DIR).and_then(|_| private(DIR, 0o700)).map_err(|e| e.to_string())?;
        let part = format!("{}.part", store());
        let mut c = Command::new("systemd-creds")
            .args(["encrypt", &format!("--name={NAME}"), "-", &part])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        c.stdin
            .take()
            .unwrap()
            .write_all(serde_json::to_string(entries).unwrap().as_bytes())
            .map_err(|e| e.to_string())?;
        if !c.wait().is_ok_and(|st| st.success()) {
            return Err("systemd-creds couldn't encrypt".into());
        }
        std::fs::rename(&part, store()).and_then(|_| private(&store(), 0o600)).map_err(|e| e.to_string())
    }

    pub fn pick(site: &str, username: &str) -> Result<Value, String> {
        select(&load()?, site, username)
    }
    pub fn pick_card(label: &str, field: &str) -> Result<String, String> {
        select_card(&load()?, label, field)
    }

    fn select(entries: &[Value], site: &str, username: &str) -> Result<Value, String> {
        let h = host(site);
        if h.is_empty() {
            return Err("Give the login's site.".into());
        }
        let found: Vec<&Value> = entries
            .iter()
            .filter(|l| {
                !is_card(l) && host(s(&l["url"])) == h && (username.is_empty() || s(&l["username"]) == username)
            })
            .collect();
        match found.len() {
            1 => Ok(found[0].clone()),
            0 => Err(format!("No saved login for {site}")),
            _ => Err(format!("{site} has several logins; give username.")),
        }
    }

    fn select_card(entries: &[Value], label: &str, field: &str) -> Result<String, String> {
        let (field, label) = (field.trim().to_ascii_lowercase(), label.trim());
        if !matches!(field.as_str(), "number" | "exp" | "cvv" | "zip" | "cardholder") {
            return Err("Card field must be: number, exp, cvv, zip, cardholder.".into());
        }
        let cards: Vec<&Value> = entries
            .iter()
            .filter(|e| is_card(e) && (label.is_empty() || s(&e["label"]).eq_ignore_ascii_case(label)))
            .collect();
        let card = match cards.len() {
            1 => cards[0],
            0 => return Err(format!("No saved payment card '{}'", if label.is_empty() { "(any)" } else { label })),
            _ => return Err("Several saved cards; give label.".into()),
        };
        let val = s(&card[&field]);
        if val.is_empty() {
            Err(format!("Saved card has no {field}."))
        } else {
            Ok(val.into())
        }
    }

    fn prompt_secret(prompt: &str) -> String {
        eprint!("{prompt}");
        let echo = |on: &str| {
            Command::new("stty").arg(on).stdin(Stdio::inherit()).stderr(Stdio::null()).status().ok();
        };
        echo("-echo");
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).ok();
        echo("echo");
        eprintln!();
        line.trim_end_matches(['\r', '\n']).trim().into()
    }

    pub fn main(args: &[String]) -> Result<(), String> {
        let arg = |i: usize| args.get(i).map(|a| a.trim()).unwrap_or("");
        match arg(0) {
            "list" => {
                let entries = load()?;
                for l in entries.iter().filter(|e| !is_card(e)) {
                    println!("{}\t{}", host(s(&l["url"])), s(&l["username"]));
                }
                for c in entries.iter().filter(|e| is_card(e)) {
                    println!("card:{}\t{} ****{}", s(&c["label"]), s(&c["brand"]), s(&c["last4"]));
                }
            }
            "add" if !arg(1).is_empty() => {
                let pw = prompt_secret(&format!("Password for {} at {}: ", arg(2), host(arg(1))));
                if pw.is_empty() { return Err("no password given".into()); }
                let mut e: Vec<Value> = load()?.into_iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == host(arg(1)) && s(&l["username"]) == arg(2))).collect();
                e.push(json!({"kind":"login","title":host(arg(1)),"url":arg(1),"username":arg(2),"password":pw}));
                save(&e)?;
                println!("Saved login for {}.", host(arg(1)));
            }
            "add-card" if !arg(1).is_empty() => {
                let (label, brand) = (arg(1), if arg(2).is_empty() { "card" } else { arg(2) });
                let num: String = prompt_secret(&format!("Card number for {label}: ")).chars().filter(|c| c.is_ascii_digit()).collect();
                if num.len() < 12 { return Err("card number too short".into()); }
                let last4 = num[num.len() - 4..].to_string();
                let (exp, cvv, zip, holder) = (prompt_secret("Expiry (MM/YY): "), prompt_secret("CVV: "), prompt_secret("Billing ZIP: "), prompt_secret("Cardholder: "));
                let mut e: Vec<Value> = load()?.into_iter().filter(|e| !(is_card(e) && s(&e["label"]).eq_ignore_ascii_case(label))).collect();
                e.push(json!({"kind":"card","label":label,"brand":brand,"last4":last4,"number":num,"exp":exp,"cvv":cvv,"zip":zip,"cardholder":holder}));
                save(&e)?;
                println!("Saved card '{label}' ({brand} ****{last4}).");
            }
            "remove" if !arg(1).is_empty() => {
                let e = load()?;
                let k: Vec<Value> = e.iter().filter(|l| !(!is_card(l) && host(s(&l["url"])) == host(arg(1)) && (arg(2).is_empty() || s(&l["username"]) == arg(2)))).cloned().collect();
                save(&k)?;
                println!("Removed {} login(s).", e.len() - k.len());
            }
            "remove-card" if !arg(1).is_empty() => {
                let e = load()?;
                let k: Vec<Value> = e.iter().filter(|x| !(is_card(x) && s(&x["label"]).eq_ignore_ascii_case(arg(1)))).cloned().collect();
                save(&k)?;
                println!("Removed {} card(s).", e.len() - k.len());
            }
            _ => return Err("usage: hive-cred list | add <site> [user] | remove <site> [user] | add-card <label> [brand] | remove-card <label>".into()),
        }
        Ok(())
    }

    #[cfg(unix)]
    fn private(path: &str, mode: u32) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    fn private(_: &str, _: u32) -> std::io::Result<()> {
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn selects_only_the_requested_host_and_login() {
            let logins = vec![
                serde_json::json!({"url":"login.example.com","username":"a","password":"test"}),
                serde_json::json!({"url":"login.example.com","username":"b","password":"test2"}),
                serde_json::json!({"kind":"card","label":"personal","brand":"visa","last4":"4242","number":"4242424242424242","exp":"12/29","cvv":"123","zip":"53703","cardholder":"Owner"}),
            ];
            assert!(super::select(&logins, "example.com", "a").is_err());
            assert!(super::select(&logins, "evil.login.example.com", "a").is_err());
            assert!(super::select(&logins, "login.example.com", "").is_err());
            assert_eq!(super::select(&logins, "https://login.example.com/", "b").unwrap()["password"], "test2");
            assert_eq!(super::select_card(&logins, "personal", "exp").unwrap(), "12/29");
            assert!(super::select_card(&logins, "personal", "unknown").is_err());
        }
    }
}

pub mod setup {
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{mpsc, Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub trait Ui: Sync {
        fn show(&self, step: Value);
        fn engine(&self, found: &Value) -> String;
        fn pasted(&self) -> Option<String>;
    }

    pub fn exe(bin: &Path, name: &str) -> PathBuf {
        bin.join(if cfg!(windows) { format!("{name}.exe") } else { name.into() })
    }

    pub fn normalize_engine(raw: &str) -> Option<&'static str> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "codex" => Some("codex"),
            "claude" | "claude-code" | "claude code" => Some("claude"),
            "antigravity" | "agy" => Some("antigravity"),
            _ => None,
        }
    }

    pub fn engine(state: &Path) -> String {
        normalize_engine(&std::fs::read_to_string(state.join("engine")).unwrap_or_default()).unwrap_or("codex").into()
    }

    const WINDOWS_CLI_EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];

    fn is_cli_file(path: &Path) -> bool {
        if cfg!(windows) {
            let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
            if !WINDOWS_CLI_EXTENSIONS.iter().any(|ext| extension.eq_ignore_ascii_case(ext)) {
                return false;
            }
        }
        path.is_file()
    }

    fn saved_cli(path: PathBuf) -> Option<PathBuf> {
        if is_cli_file(&path) {
            return Some(path);
        }
        // Older Windows setups may have saved the shell shim from a mixed CLI install.
        if cfg!(windows) && path.is_file() {
            return WINDOWS_CLI_EXTENSIONS.into_iter().map(|ext| path.with_extension(ext)).find(|p| is_cli_file(p));
        }
        None
    }

    pub fn pick_newer_cli(managed: Option<PathBuf>, system: Option<PathBuf>) -> Option<PathBuf> {
        match (managed, system) {
            (Some(m), Some(s)) => {
                let mt = |p: &Path| std::fs::metadata(p).and_then(|x| x.modified()).ok();
                if mt(&s) > mt(&m) { Some(s) } else { Some(m) }
            }
            (Some(m), None) => Some(m),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        }
    }

    pub fn find_bin(state: &Path, name: &str) -> Option<PathBuf> {
        let cli = if name == "antigravity" { "agy" } else { name };
        let b = exe(&state.join("bin"), cli);
        let managed = b.is_file().then_some(b);
        let sys = installed(cli);
        if let Some(p) = pick_newer_cli(managed, sys) {
            return Some(p);
        }
        if name == engine(state) {
            if let Some(p) = std::fs::read_to_string(state.join("engine-bin"))
                .ok()
                .map(|s| PathBuf::from(s.trim()))
                .and_then(saved_cli)
            {
                return Some(p);
            }
        }
        None
    }

    pub fn engine_bin(state: &Path, name: &str) -> PathBuf {
        find_bin(state, name)
            .unwrap_or_else(|| exe(&state.join("bin"), if name == "antigravity" { "agy" } else { name }))
    }

    pub fn engine_env(state: &Path, name: &str) -> Vec<(String, String)> {
        match name {
            "codex" => {
                if let Ok(h) = std::fs::read_to_string(state.join("engine-home")) {
                    return if h.trim().is_empty() { vec![] } else { vec![("CODEX_HOME".into(), h.trim().into())] };
                }
                let d = state.join("codex");
                if d.join("auth.json").exists() || !home().join(".codex/auth.json").exists() {
                    vec![("CODEX_HOME".into(), d.to_string_lossy().into_owned())]
                } else {
                    vec![]
                }
            }
            "claude" => {
                let d = state.join("claude");
                if d.exists() {
                    vec![("CLAUDE_CONFIG_DIR".into(), d.to_string_lossy().into_owned())]
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    fn home() -> PathBuf {
        PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
    }

    fn no_window(c: &mut Command) -> &mut Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c
    }

    fn discovered_cli(output: &str) -> Option<PathBuf> {
        let mut paths = output.lines().map(|line| PathBuf::from(line.trim()));
        if cfg!(windows) {
            // `where.exe` lists shell shims alongside Windows launchers.
            paths.find(|path| is_cli_file(path))
        } else {
            paths.next().filter(|path| path.is_file())
        }
    }

    fn installed(name: &str) -> Option<PathBuf> {
        let h = home();
        let places = if cfg!(windows) {
            vec![h.join(format!(".local/bin/{name}.exe")), h.join(format!("AppData/Roaming/npm/{name}.cmd"))]
        } else {
            vec![
                h.join(format!(".local/bin/{name}")),
                PathBuf::from(format!("/root/.local/bin/{name}")),
                PathBuf::from(format!("/opt/homebrew/bin/{name}")),
                PathBuf::from(format!("/usr/local/bin/{name}")),
            ]
        };
        let shell = if cfg!(windows) {
            Command::new("where.exe").arg(name).output()
        } else {
            Command::new(std::env::var("SHELL").unwrap_or("/bin/zsh".into()))
                .args(["-lc", &format!("command -v {name}")])
                .output()
        };
        shell.ok()
            .and_then(|output| discovered_cli(&String::from_utf8_lossy(&output.stdout)))
            .or_else(|| places.into_iter().find(|path| is_cli_file(path)))
    }

    #[cfg(all(test, windows))]
    #[test]
    fn windows_cli_uses_the_batch_launcher_after_shell_shims() {
        let state = std::env::temp_dir().join(format!("hive cli {}", crate::api::random(12)));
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

    fn found(name: &str) -> Option<(Option<PathBuf>, String)> {
        if name == "codex" {
            let h = std::env::var("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".codex"));
            if !h.join("auth.json").exists() {
                return None;
            }
            return Some((installed("codex"), h.to_string_lossy().into_owned()));
        }
        let bin = installed("claude")?;
        let out = no_window(Command::new(&bin).args(["auth", "status", "--json"]).env_remove("CLAUDE_CONFIG_DIR"))
            .stdin(Stdio::null())
            .output()
            .ok()?;
        serde_json::from_slice::<Value>(&out.stdout)
            .is_ok_and(|v| v["loggedIn"] == true)
            .then(|| (Some(bin), String::new()))
    }

    pub fn run(state: &Path, ui: &dyn Ui, install: &dyn Fn(&Path) -> Result<(), String>) -> Result<String, String> {
        std::fs::create_dir_all(state.join("bin")).map_err(|e| format!("Couldn't make {}: {e}", state.display()))?;
        let eng = if state.join("engine").exists() {
            engine(state)
        } else {
            let have: Vec<_> = ["claude", "codex"].iter().map(|n| (*n, found(n))).collect();
            let chosen = ui.engine(&json!(have
                .iter()
                .map(|(n, f)| (n.to_string(), json!(f.is_some())))
                .collect::<serde_json::Map<_, _>>()));
            if let Some((_, Some((bin, h)))) = have.into_iter().find(|(n, _)| *n == chosen) {
                if let Some(b) = bin {
                    std::fs::write(state.join("engine-bin"), b.to_string_lossy().as_bytes()).ok();
                }
                std::fs::write(state.join("engine-home"), h).ok();
            }
            chosen
        };
        std::fs::write(state.join("engine"), &eng).map_err(|e| e.to_string())?;
        let own = state.join("engine-bin").exists();
        if eng == "claude" {
            if !own {
                get_claude(state, ui)?;
            }
            sign_in_claude(state, ui)?;
        } else {
            if !own {
                get_codex(state, ui)?;
            }
            sign_in_codex(state, ui)?;
        }
        ui.show(json!({ "step": "starting" }));
        install(state)?;
        let mut failing = 0;
        for _ in 0..120 {
            let v = crate::p2p::status(state);
            if v["address"].is_string() {
                return Ok(dashboard());
            }
            match crate::p2p::why(state) {
                Some(e) if failing > 20 => return Err(e),
                Some(_) => failing += 1,
                None => failing = 0,
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(dashboard())
    }

    fn download_step<'a>(ui: &'a dyn Ui, label: &str) -> impl Fn(u64, Option<u64>) + 'a {
        let label = label.to_string();
        move |done, total| ui.show(json!({ "step": "download", "label": label, "done": done, "total": total }))
    }

    pub(crate) fn version_needs_update(current_out: &str, latest_tag: &str) -> bool {
        let norm = |s: &str| s.split(|c: char| !c.is_ascii_digit() && c != '.').filter(|p| p.contains('.')).last().unwrap_or("").trim_matches('.').to_string();
        let (cur, want) = (norm(current_out), norm(latest_tag));
        !want.is_empty() && cur != want
    }

    pub(crate) fn update_managed_clis(state: &Path) {
        let bin = state.join("bin");
        let managed = |n: &str| { let p = exe(&bin, n); p.is_file() && !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) };
        let cur_ver = |p: &Path| Command::new(p).arg("--version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let http_str = |u: &str| ureq::get(u).set("User-Agent", "hive").timeout(Duration::from_secs(20)).call().ok().and_then(|r| r.into_string().ok());
        if managed("codex") {
            let p = exe(&bin, "codex");
            let tag = http_str("https://api.github.com/repos/openai/codex/releases/latest").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["tag_name"].as_str().map(String::from)).unwrap_or_default();
            if version_needs_update(&cur_ver(&p), &tag) { let _ = fetch_codex(&bin, true, &|_, _| {}); }
        }
        if managed("claude") {
            let p = exe(&bin, "claude");
            if let Some(ver) = http_str("https://downloads.claude.ai/claude-code-releases/latest") {
                if version_needs_update(&cur_ver(&p), ver.trim()) { let _ = fetch_claude(&bin, true, &|_, _| {}); }
            }
        }
    }

    fn fetch_codex(bin: &Path, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
        let target = match std::env::consts::OS { "macos" => format!("{arch}-apple-darwin.tar.gz"), "windows" => format!("{arch}-pc-windows-msvc.exe"), _ => format!("{arch}-unknown-linux-musl.tar.gz") };
        fetch_opt(bin, "codex", &format!("https://github.com/openai/codex/releases/latest/download/codex-{target}"), None, replace, progress)
    }

    fn fetch_claude(bin: &Path, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        if !replace && exe(bin, "claude").exists() { return Ok(exe(bin, "claude")); }
        let base = "https://downloads.claude.ai/claude-code-releases";
        let get = |u: &str| ureq::get(u).timeout(Duration::from_secs(60)).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string());
        let ver = get(&format!("{base}/latest"))?.trim().to_string();
        let man: Value = serde_json::from_str(&get(&format!("{base}/{ver}/manifest.json"))?).map_err(|e| e.to_string())?;
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let plat = match std::env::consts::OS { "macos" => format!("darwin-{arch}"), "windows" => format!("win32-{arch}"), _ => format!("linux-{arch}") };
        let (sum, name) = (man["platforms"][&plat]["checksum"].as_str().unwrap_or(""), man["platforms"][&plat]["binary"].as_str().unwrap_or("claude"));
        if sum.len() != 64 { return Err(format!("no Claude Code build for {plat}")); }
        fetch_opt(bin, "claude", &format!("{base}/{ver}/{plat}/{name}"), Some(sum), replace, progress)
    }

    pub(crate) fn get_codex(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> { fetch_codex(&state.join("bin"), false, &download_step(ui, "Codex")) }
    fn get_claude(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> { fetch_claude(&state.join("bin"), false, &download_step(ui, "Claude Code")) }

    pub fn fetch(bin: &Path, name: &str, url: &str, sha256: Option<&str>, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        fetch_opt(bin, name, url, sha256, false, progress)
    }

    fn fetch_opt(bin: &Path, name: &str, url: &str, sha256: Option<&str>, replace: bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<PathBuf, String> {
        use sha2::Digest;
        let exe = exe(bin, name);
        if !replace && exe.exists() { return Ok(exe); }
        let part = bin.join(format!("{name}.part"));
        let r = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout_read(Duration::from_secs(60)).build().get(url).call().map_err(|e| format!("Couldn't download {name}: {e}"))?;
        let size = r.header("content-length").and_then(|n| n.parse::<u64>().ok());
        let (mut file, mut from, mut buf, mut done, mut hash, mut shown) = (std::fs::File::create(&part).map_err(|e| e.to_string())?, r.into_reader(), vec![0u8; 1 << 16], 0u64, sha2::Sha256::new(), u64::MAX);
        loop {
            let n = from.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 { break; }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            hash.update(&buf[..n]);
            done += n as u64;
            if done >> 20 != shown { shown = done >> 20; progress(done, size); }
        }
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if sha256.is_some_and(|w| w != got) { std::fs::remove_file(&part).ok(); return Err("checksum mismatch".into()); }
        let staged = bin.join(format!("{name}.new"));
        if url.ends_with("gz") {
            let unpack = bin.join(format!("{name}.unpack"));
            std::fs::create_dir_all(&unpack).ok();
            Command::new("tar").arg("-xzf").arg(&part).arg("-C").arg(&unpack).status().map_err(|e| e.to_string())?;
            let inner = std::fs::read_dir(&unpack).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).ok_or("empty archive")?;
            std::fs::rename(inner.path(), &staged).map_err(|e| e.to_string())?;
            std::fs::remove_dir_all(&unpack).ok();
            std::fs::remove_file(&part).ok();
        } else { std::fs::rename(&part, &staged).map_err(|e| e.to_string())?; }
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).ok(); }
        std::fs::rename(&staged, &exe).map_err(|e| e.to_string())?;
        Ok(exe)
    }

    fn lines(child: &mut std::process::Child) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel();
        for out in [
            child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
            child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(out).lines().map_while(Result::ok) {
                    tx.send(plain(&l)).ok();
                }
            });
        }
        rx
    }

    fn plain(line: &str) -> String {
        let (mut out, mut chars) = (String::new(), line.chars());
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out.trim().to_string()
    }

    pub fn codex_signed_in(state: &Path) -> bool {
        engine_env(state, "codex")
            .first()
            .map(|(_, h)| PathBuf::from(h))
            .unwrap_or_else(|| home().join(".codex"))
            .join("auth.json")
            .exists()
    }

    pub fn claude_signed_in(state: &Path) -> bool {
        probe_account(state, "claude").1
    }

    fn is_code(l: &str) -> bool {
        l.len() <= 12 && l.contains('-') && l.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
    }

    fn spawn_login(state: &Path, id: &str, bin: &Path) -> Result<std::process::Child, String> {
        for (_, h) in engine_env(state, id) {
            std::fs::create_dir_all(h).ok();
        }
        let mut c = match id {
            "codex" => {
                let mut c = Command::new(bin);
                c.args(["login", "--device-auth"]).envs(engine_env(state, "codex")).stdin(Stdio::null());
                c
            }
            "claude" => {
                let mut c = Command::new(bin);
                c.args(["auth", "login"]).envs(engine_env(state, "claude")).stdin(Stdio::piped());
                c
            }
            _ => {
                let py = "import os,pty,re,select,sys,time\npid,fd=pty.fork()\nif pid==0: os.environ['TERM']='xterm'; os.execv(sys.argv[1],[sys.argv[1]])\nbuf=''; sent=url=False; t0=time.time(); sfd=sys.stdin.fileno()\nwhile time.time()-t0<300:\n r,_,_=select.select([fd,sfd],[],[],0.25)\n if fd in r:\n  try: ch=os.read(fd,4096)\n  except OSError: break\n  if not ch: break\n  buf+=ch.decode('utf-8','ignore')\n  if not sent and 'Google OAuth' in buf: time.sleep(0.25); os.write(fd,b'\\r'); sent=True\n  if not url:\n   m=re.search(r'https://accounts\\.google\\.com/[^\\s\\x07\\x1b\"\\x27]+',buf)\n   if m: print('HIVE_OAUTH_URL '+m.group(0),flush=True); url=True\n if sfd in r:\n  ln=sys.stdin.readline()\n  if not ln: break\n  os.write(fd,(ln.strip()+'\\r').encode())\n try:\n  if os.waitpid(pid,os.WNOHANG)[0]==pid: break\n except ChildProcessError: break\n";
                let mut c = Command::new("python3");
                c.args(["-u", "-c", py, &bin.to_string_lossy()]).stdin(Stdio::piped());
                c
            }
        };
        no_window(&mut c)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start {} login: {e}", label(id)))
    }

    pub(crate) fn sign_in_codex(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        sign_in_ui(state, "codex", ui)
    }

    fn sign_in_claude(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        sign_in_ui(state, "claude", ui)
    }

    fn sign_in_ui(state: &Path, id: &str, ui: &dyn Ui) -> Result<(), String> {
        if probe_account(state, id).1 {
            return Ok(());
        }
        let mut child = spawn_login(state, id, &engine_bin(state, id))?;
        let (mut stdin, rx, mut url, mut code) = (child.stdin.take(), lines(&mut child), String::new(), String::new());
        if id == "claude" {
            ui.show(json!({ "step": "signin", "engine": "claude" }));
        }
        while child.try_wait().ok().flatten().is_none() {
            while let Ok(l) = rx.try_recv() {
                if url.is_empty() {
                    if let Some(u) = extract_url(&l) {
                        url = u;
                        if id == "claude" {
                            ui.show(json!({ "step": "signin", "engine": "claude", "url": url }));
                        }
                    }
                }
                if id == "codex" && is_code(&l) {
                    code = l;
                }
                if id == "codex" && !url.is_empty() && !code.is_empty() {
                    ui.show(json!({ "step": "signin", "engine": "codex", "url": url, "code": code }));
                }
            }
            if let (Some(c), Some(i)) = (ui.pasted(), stdin.as_mut()) {
                writeln!(i, "{}", c.trim()).ok();
                i.flush().ok();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
        if probe_account(state, id).1 {
            Ok(())
        } else {
            Err(format!("{} sign-in didn't finish.", label(id)))
        }
    }

    pub struct Terminal {
        pasted: Mutex<Option<mpsc::Receiver<String>>>,
        last: Mutex<String>,
    }
    impl Default for Terminal {
        fn default() -> Self { Self::new() }
    }
    impl Terminal {
        pub fn new() -> Terminal {
            Terminal { pasted: Mutex::new(None), last: Mutex::new(String::new()) }
        }
    }
    impl Ui for Terminal {
        fn show(&self, v: Value) {
            let mut last = self.last.lock().unwrap();
            let line = match (v["step"].as_str().unwrap_or(""), v["engine"].as_str()) {
                ("download", _) => format!(
                    "Downloading {} ({} MB)…",
                    v["label"].as_str().unwrap_or(""),
                    v["done"].as_u64().unwrap_or(0) >> 20
                ),
                ("signin", Some("codex")) if v["code"].is_string() => format!(
                    "Sign in to ChatGPT: {} (code {})",
                    v["url"].as_str().unwrap_or(""),
                    v["code"].as_str().unwrap_or("")
                ),
                ("signin", Some("claude")) if v["url"].is_string() => {
                    format!("Sign in to Claude: {}", v["url"].as_str().unwrap_or(""))
                }
                ("starting", _) => "Signed in. Starting Hive Server…".into(),
                _ => return,
            };
            if *last != line {
                eprintln!("{line}");
                *last = line;
            }
        }
        fn engine(&self, _: &Value) -> String {
            if let Ok(e) = std::env::var("HIVE_ENGINE") {
                return if e == "claude" { e } else { "codex".into() };
            }
            eprint!("Which AI? (1=Codex, 2=Claude): ");
            let mut l = String::new();
            let _ = std::io::stdin().read_line(&mut l);
            if l.trim() == "2" {
                "claude".into()
            } else {
                "codex".into()
            }
        }
        fn pasted(&self) -> Option<String> {
            self.pasted
                .lock()
                .unwrap()
                .get_or_insert_with(|| {
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
                            if !l.trim().is_empty() {
                                tx.send(l).ok();
                            }
                        }
                    });
                    rx
                })
                .try_recv()
                .ok()
        }
    }

    const PAGE: &str = include_str!("../../product-design/web/setup.html");
    pub struct Window {
        step: Mutex<Value>,
        engine: (Mutex<Option<String>>, Condvar),
        pasted: Mutex<Option<String>>,
        token: String,
        polled: Mutex<Instant>,
    }
    impl Ui for Window {
        fn show(&self, v: Value) {
            *self.step.lock().unwrap() = v;
        }
        fn engine(&self, found: &Value) -> String {
            self.show(json!({ "step": "choose", "found": found, "joinable": joinable() }));
            let mut g = self.engine.0.lock().unwrap();
            while g.is_none() {
                g = self.engine.1.wait(g).unwrap();
            }
            g.take().unwrap()
        }
        fn pasted(&self) -> Option<String> {
            self.pasted.lock().unwrap().take()
        }
    }

    fn joinable() -> bool {
        std::env::var_os("HIVE_JOINABLE").is_some()
    }
    #[derive(Debug, PartialEq)]
    pub enum Closed {
        Done,
        Elsewhere(String),
    }

    pub fn window(
        state: &Path,
        install: &'static (dyn Fn(&Path) -> Result<(), String> + Sync),
        opened: &dyn Fn(&str),
    ) -> Closed {
        let ui = Arc::new(Window {
            step: Mutex::new(json!({ "step": "checking" })),
            engine: (Mutex::new(None), Condvar::new()),
            pasted: Mutex::new(None),
            token: crate::api::random(16),
            polled: Mutex::new(Instant::now()),
        });
        let (quit_tx, quit_rx) = mpsc::channel::<Closed>();
        let flow = Arc::new({
            let (ui, state) = (ui.clone(), state.to_path_buf());
            move || {
                let done = if ready(&state) { Ok(dashboard()) } else { run(&state, &*ui, install) };
                ui.show(match done {
                    Ok(link) => json!({ "step": "done", "dashboard": link, "os": std::env::consts::OS, "devices": crate::p2p::pair_ticket(&state, false).ok().and_then(|v| v["ticket"].as_str().map(String::from)).or_else(|| crate::p2p::address(&state)), "app": joinable() }),
                    Err(e) => json!({ "step": "error", "message": e }),
                });
            }
        });
        {
            let f = flow.clone();
            std::thread::spawn(move || f());
        }
        let port =
            std::net::TcpListener::bind("127.0.0.1:0").expect("local port").local_addr().map(|a| a.port()).unwrap_or(0);
        let handler: Arc<dyn Fn(crate::http::Req) -> crate::http::Res + Send + Sync> = {
            let (ui, flow) = (ui.clone(), flow.clone());
            Arc::new(move |req| {
                use crate::http::Res;
                let ok = req.headers.get("x-hive-setup").is_some_and(|t| *t == ui.token)
                    || req.query.contains_key(&ui.token);
                match (req.method.as_str(), req.path.as_str()) {
                    ("GET", "/") => Res::new(200, "text/html; charset=utf-8", PAGE),
                    ("GET", "/icon.png") => {
                        Res::new(200, "image/png", include_bytes!("../../product-design/icon.png").as_slice())
                    }
                    ("GET", "/inter.woff2") => {
                        Res::new(200, "font/woff2", include_bytes!("../../product-design/inter.woff2").as_slice())
                    }
                    (_, _) if !ok => Res::err(403, "Forbidden"),
                    ("GET", "/step") => {
                        *ui.polled.lock().unwrap() = Instant::now();
                        Res::json(&ui.step.lock().unwrap())
                    }
                    ("POST", "/engine") => {
                        let e = req.json()["engine"].as_str().unwrap_or("codex").to_string();
                        *ui.engine.0.lock().unwrap() = Some(if e == "claude" { e } else { "codex".into() });
                        ui.engine.1.notify_all();
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/paste") => {
                        *ui.pasted.lock().unwrap() = req.json()["code"].as_str().map(String::from);
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/retry") => {
                        if ui.step.lock().unwrap()["step"] == "error" {
                            ui.show(json!({ "step": "checking" }));
                            let f = flow.clone();
                            std::thread::spawn(move || f());
                        }
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/closed") => {
                        quit_tx.send(Closed::Done).ok();
                        Res::json(&json!({ "ok": true }))
                    }
                    ("POST", "/elsewhere") if joinable() && ui.step.lock().unwrap()["step"] == "choose" => {
                        let ticket = req.json()["ticket"].as_str().unwrap_or("").trim().to_string();
                        quit_tx.send(Closed::Elsewhere(ticket)).ok();
                        Res::json(&json!({ "ok": true }))
                    }
                    _ => Res::err(404, "not here"),
                }
            })
        };
        std::thread::spawn(move || crate::http::serve(&format!("127.0.0.1:{port}"), handler).ok());
        opened(&format!("http://127.0.0.1:{port}/#{}", ui.token));
        while let Ok(why) = quit_rx.recv() {
            if matches!(why, Closed::Elsewhere(_)) {
                return why;
            }
            let closed = Instant::now();
            std::thread::sleep(Duration::from_secs(4));
            if *ui.polled.lock().unwrap() < closed {
                return why;
            }
        }
        Closed::Done
    }

    fn ready(state: &Path) -> bool {
        let e = engine(state);
        engine_bin(state, &e).exists()
            && (if e == "claude" { claude_signed_in(state) } else { codex_signed_in(state) })
            && state.join("engine").exists()
            && crate::p2p::address(state).is_some()
    }

    pub fn dashboard() -> String {
        format!("http://{}/", std::env::var("HIVE_ADDR").unwrap_or_else(|_| "127.0.0.1:8790".into()))
    }

    // --- Live Server Account Status & Headless Sign-In (Codex / Claude Code / Antigravity) ---

    struct PendingLogin {
        info: Arc<Mutex<Value>>,
        stdin: Arc<Mutex<Option<std::process::ChildStdin>>>,
    }
    #[derive(Clone)]
    struct ProbeEntry { installed: bool, ok: bool, detail: String, at: Instant, refreshing: bool }
    type ProbeCache = Mutex<std::collections::HashMap<(PathBuf, String), ProbeEntry>>;
    const PROBE_TTL: Duration = Duration::from_secs(60);

    fn cache() -> &'static ProbeCache {
        static C: std::sync::OnceLock<ProbeCache> = std::sync::OnceLock::new();
        C.get_or_init(|| Mutex::new(Default::default()))
    }
    fn logins() -> &'static Mutex<std::collections::HashMap<String, PendingLogin>> {
        static L: std::sync::OnceLock<Mutex<std::collections::HashMap<String, PendingLogin>>> = std::sync::OnceLock::new();
        L.get_or_init(|| Mutex::new(Default::default()))
    }
    pub fn label(id: &str) -> &'static str {
        match id { "claude" => "Claude Code", "antigravity" => "Antigravity", _ => "Codex" }
    }

    fn probe_account_sync(state: &Path, id: &str) -> (bool, bool, String) {
        let res = if let Some(bin) = find_bin(state, id) {
            let (ok, det) = match id {
                "codex" => { let s = codex_signed_in(state); (s, if s { "Signed in on server".into() } else { "Not signed in".into() }) }
                "claude" => {
                    let o = no_window(Command::new(&bin).args(["auth", "status", "--json"]).envs(engine_env(state, "claude"))).stdin(Stdio::null()).output().ok();
                    let v = o.as_ref().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());
                    if v.as_ref().is_some_and(|v| v["loggedIn"] == true) {
                        (true, format!("Signed in on server ({})", v.as_ref().and_then(|v| v["subscriptionType"].as_str()).unwrap_or("active")))
                    } else { (false, "Not signed in".into()) }
                }
                "antigravity" => {
                    let o = no_window(Command::new(&bin).arg("usage")).stdin(Stdio::null()).output().ok();
                    let s = o.as_ref().is_some_and(|o| {
                        let t = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).to_ascii_lowercase();
                        o.status.success() && !t.contains("please sign in") && !t.contains("authentication required")
                    });
                    (s, if s { "Signed in on server".into() } else { "Not signed in".into() })
                }
                _ => (false, "Unknown provider".into()),
            };
            (true, ok, det)
        } else {
            (false, false, "Not installed on server".into())
        };
        cache().lock().unwrap().insert((state.to_path_buf(), id.into()), ProbeEntry { installed: res.0, ok: res.1, detail: res.2.clone(), at: Instant::now(), refreshing: false });
        res
    }

    pub fn probe_account(state: &Path, id: &str) -> (bool, bool, String) {
        if let Some(e) = cache().lock().unwrap().get(&(state.to_path_buf(), id.into())).cloned() {
            if e.at.elapsed() < PROBE_TTL { return (e.installed, e.ok, e.detail); }
        }
        probe_account_sync(state, id)
    }

    fn probe_account_swr(state: &Path, id: &str) -> (bool, bool, String) {
        let cached = {
            let mut g = cache().lock().unwrap();
            g.get_mut(&(state.to_path_buf(), id.into())).map(|e| {
                let spawn = e.at.elapsed() >= PROBE_TTL && !e.refreshing;
                if spawn { e.refreshing = true; }
                (e.installed, e.ok, e.detail.clone(), spawn)
            })
        };
        if let Some((inst, ok, det, spawn)) = cached {
            if spawn {
                let (st_c, id_c) = (state.to_path_buf(), id.to_string());
                std::thread::spawn(move || { let _ = probe_account_sync(&st_c, &id_c); });
            }
            return (inst, ok, det);
        }
        probe_account_sync(state, id)
    }

    pub fn accounts_status(state: &Path) -> Value {
        let def = engine(state);
        let probed: Vec<(&str, (bool, bool, String))> = std::thread::scope(|sc| {
            ["codex", "claude", "antigravity"].into_iter()
                .map(|id| (id, sc.spawn(move || probe_account_swr(state, id))))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|(id, j)| (id, j.join().unwrap_or((false, false, "Probe failed".into()))))
                .collect()
        });
        let accounts: Vec<Value> = probed.into_iter().map(|(id, (installed, signed_in, detail))| {
            let (dm, de) = crate::hive::provider_default(id).unwrap_or(("", ""));
            let login = logins().lock().unwrap().get(id).map(|s| s.info.lock().unwrap().clone()).filter(|l| !(signed_in && l["state"] == "pending"));
            json!({"id": id, "label": label(id), "installed": installed, "signed_in": signed_in, "default": def == id, "default_model": dm, "default_effort": de, "detail": detail, "login": login})
        }).collect();
        json!({"default": def, "accounts": accounts})
    }

    pub fn set_default_account(state: &Path, raw: &str) -> Result<Value, String> {
        let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
        let (inst, signed, _) = probe_account(state, id);
        if !inst {
            return Err(format!("{} is not installed on this Hive Server.", label(id)));
        }
        if !signed {
            return Err(format!("Sign in to {} on this Hive Server first.", label(id)));
        }
        std::fs::write(state.join("engine"), id).map_err(|e| e.to_string())?;
        Ok(accounts_status(state))
    }

    fn extract_url(line: &str) -> Option<String> {
        let s = &line[line.find("https://")?..];
        let e = s.find(|c: char| c.is_whitespace() || matches!(c, '\x07' | '\x1b' | '"' | '\'')).unwrap_or(s.len());
        let u = s[..e].trim_end_matches([')', '.', ',']);
        (u.len() > 12).then(|| u.into())
    }

    pub fn start_account_login(state: &Path, raw: &str) -> Result<Value, String> {
        let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
        let bin = find_bin(state, id).ok_or_else(|| format!("{} is not installed on this Hive Server.", label(id)))?;
        cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
        if probe_account(state, id).1 {
            return Ok(accounts_status(state));
        }
        let mut child = spawn_login(state, id, &bin)?;
        let info =
            Arc::new(Mutex::new(json!({"state":"pending","url":"","code":"","needs_code":id!="codex","error":""})));
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let rx = lines(&mut child);
        logins().lock().unwrap().insert(id.into(), PendingLogin { info: info.clone(), stdin: stdin.clone() });
        let (st_c, id_c, info_c, in_c) = (state.to_path_buf(), id.to_string(), info.clone(), stdin);
        std::thread::spawn(move || {
            while let Ok(l) = rx.recv() {
                let mut g = info_c.lock().unwrap();
                if g["url"].as_str().unwrap_or("").is_empty() {
                    if let Some(u) =
                        l.strip_prefix("HIVE_OAUTH_URL ").map(str::trim).map(String::from).or_else(|| extract_url(&l))
                    {
                        g["url"] = json!(u);
                    }
                }
                if is_code(&l) && g["code"].as_str().unwrap_or("").is_empty() {
                    g["code"] = json!(l);
                }
            }
            let _ = child.wait();
            in_c.lock().unwrap().take();
            cache().lock().unwrap().remove(&(st_c.clone(), id_c.clone()));
            let ok = probe_account(&st_c, &id_c).1;
            let mut g = info_c.lock().unwrap();
            g["state"] = json!(if ok { "signed_in" } else { "failed" });
            if !ok {
                g["error"] = json!("Sign-in did not complete.");
            }
        });
        let end = Instant::now() + Duration::from_secs(7);
        while Instant::now() < end
            && info.lock().unwrap()["url"].as_str().unwrap_or("").is_empty()
            && info.lock().unwrap()["state"] == "pending"
        {
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(accounts_status(state))
    }

    pub fn submit_account_code(state: &Path, raw: &str, code: &str) -> Result<Value, String> {
        let id = normalize_engine(raw).ok_or_else(|| format!("Unknown provider '{raw}'"))?;
        let code = code.trim();
        if code.is_empty() {
            return Err("Paste the sign-in code or callback URL.".into());
        }
        let stdin = logins()
            .lock()
            .unwrap()
            .get(id)
            .map(|s| s.stdin.clone())
            .ok_or_else(|| format!("Start {} sign-in first.", label(id)))?;
        if let Some(ref mut w) = *stdin.lock().unwrap() {
            writeln!(w, "{code}").map_err(|e| e.to_string())?;
            w.flush().ok();
        } else {
            return Err("Sign-in session ended; click Sign in again.".into());
        }
        std::thread::sleep(Duration::from_secs(2));
        cache().lock().unwrap().remove(&(state.to_path_buf(), id.into()));
        Ok(accounts_status(state))
    }
}

pub mod migrate {
    use crate::db::Db;
    use std::path::Path;

    pub fn export(db: &Db) -> Result<Vec<u8>, String> {
        let snap = std::env::temp_dir().join(format!("hive-snap-{}.db", crate::hive::runner::unique_tag()));
        std::fs::remove_file(&snap).ok();
        db.vacuum_into(&snap)?;
        let bytes = std::fs::read(&snap).map_err(|e| format!("Couldn't read DB snapshot: {e}"));
        std::fs::remove_file(&snap).ok();
        bytes
    }

    pub fn restore(state: &Path, bytes: &[u8]) -> Result<(), String> {
        if !bytes.starts_with(b"SQLite format 3\0") {
            return Err("Invalid SQLite backup file.".into());
        }
        std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
        let dst = state.join("hive.db");
        let tmp = state.join(format!(".hive-restore-{}.db", std::process::id()));
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        for suf in ["hive.db-wal", "hive.db-shm"] {
            std::fs::remove_file(state.join(suf)).ok();
        }
        std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())
    }

    pub fn export_file(state: &Path, dest: &Path) -> Result<(), String> {
        let db_path = state.join("hive.db");
        if !db_path.exists() {
            return Err(format!("No Hive database in {}.", state.display()));
        }
        let bytes = export(&Db::open(&db_path.to_string_lossy()))?;
        let target = if dest.parent().is_some_and(|p| p.as_os_str().is_empty()) {
            std::path::Path::new(".").join(dest)
        } else {
            dest.to_path_buf()
        };
        hive_protocol::write_private_atomic(&target, &bytes).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn import_file(state: &Path, src: &Path) -> Result<(), String> {
        restore(state, &std::fs::read(src).map_err(|e| e.to_string())?)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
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
    }
}
