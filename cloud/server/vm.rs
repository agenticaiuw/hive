//! VM helpers: screen capture, Tier 0 encrypted credentials, self-reinstall, first-run onboarding, and SQLite backup.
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
    match Command::new(prog).args(args).envs(envs.iter().copied()).current_dir(dir).output() {
        Ok(o) => (
            o.status.success(),
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        ),
        Err(e) => (false, e.to_string()),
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

pub struct Reinstall {
    pub commit: String,
    pub message: String,
}

pub fn reinstall(repo: &Path) -> Result<Reinstall, String> {
    let _ = run_cmd("bash", &["-c", "git pull -q --rebase --autostash origin main || git rebase --abort"], repo, &[]);
    let (commit, env) = (head_sha(repo), [("CARGO_TARGET_DIR", "target")]);
    let (ok, test_out) = run_cmd("cargo", &["test", "-p", "hive-server", "-p", "hive-protocol"], repo, &env);
    if !ok {
        return Err(format!("Tests failed:\n{}", tail(&test_out, 4000)));
    }
    let (ok, build_out) = run_cmd("cargo", &["build", "--release", "-p", "hive-server"], repo, &env);
    if !ok {
        return Err(format!("Build failed:\n{}", tail(&build_out, 4000)));
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(2));
        Command::new("systemctl").args(["--no-block", "restart", "hive-server"]).status().ok();
    });
    Ok(Reinstall {
        commit: commit.clone(),
        message: format!("Verified tests and built at {commit}. Restarting Hive server."),
    })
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
        let t = url.trim().to_lowercase();
        let h = t.split_once("://").map(|(_, r)| r).unwrap_or(&t).split(['/', '?', '#']).next().unwrap_or("");
        h.rsplit('@').next().unwrap_or(h).split(':').next().unwrap_or("").into()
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

    pub fn engine(state: &Path) -> String {
        if std::fs::read_to_string(state.join("engine")).unwrap_or_default().trim() == "claude" {
            "claude".into()
        } else {
            "codex".into()
        }
    }

    pub fn engine_bin(state: &Path, name: &str) -> PathBuf {
        std::fs::read_to_string(state.join("engine-bin"))
            .ok()
            .map(|p| PathBuf::from(p.trim()))
            .filter(|p| p.exists())
            .unwrap_or_else(|| exe(&state.join("bin"), name))
    }

    pub fn engine_env(state: &Path, name: &str) -> Vec<(String, String)> {
        let var = if name == "claude" { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" };
        match std::fs::read_to_string(state.join("engine-home")) {
            Ok(h) if h.trim().is_empty() => vec![],
            Ok(h) => vec![(var.into(), h.trim().into())],
            Err(_) => vec![(var.into(), state.join(name).to_string_lossy().into_owned())],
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

    fn installed(name: &str) -> Option<PathBuf> {
        let h = home();
        let mut places = if cfg!(windows) {
            vec![h.join(format!(".local/bin/{name}.exe")), h.join(format!("AppData/Roaming/npm/{name}.cmd"))]
        } else {
            vec![
                h.join(format!(".local/bin/{name}")),
                PathBuf::from(format!("/opt/homebrew/bin/{name}")),
                PathBuf::from(format!("/usr/local/bin/{name}")),
            ]
        };
        let shell = if cfg!(windows) {
            Command::new("where").arg(name).output()
        } else {
            Command::new(std::env::var("SHELL").unwrap_or("/bin/zsh".into()))
                .args(["-lc", &format!("command -v {name}")])
                .output()
        };
        if let Some(p) =
            shell.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next().map(|l| PathBuf::from(l.trim())))
        {
            places.insert(0, p);
        }
        places.into_iter().find(|p| p.is_file())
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
        crate::tailnet::get(state, &download_step(ui, "Tailscale"))?;
        ui.show(json!({ "step": "starting" }));
        install(state)?;
        let mut failing = 0;
        for _ in 0..3600 {
            let v = crate::tailnet::status(state);
            if v["address"].is_string() {
                return Ok(dashboard());
            }
            match crate::tailnet::why(state) {
                Some(e) if failing > 60 => return Err(e),
                Some(_) => failing += 1,
                None => failing = 0,
            }
            if let Some(u) = v["login"].as_str() {
                ui.show(json!({ "step": "tailscale", "url": u }));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err("Tailscale sign-in didn't finish. Open Hive Server again to carry on.".into())
    }

    fn download_step<'a>(ui: &'a dyn Ui, label: &str) -> impl Fn(u64, Option<u64>) + 'a {
        let label = label.to_string();
        move |done, total| ui.show(json!({ "step": "download", "label": label, "done": done, "total": total }))
    }

    pub(crate) fn get_codex(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
        let (bin, arch) = (state.join("bin"), if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" });
        let target = match std::env::consts::OS {
            "macos" => format!("{arch}-apple-darwin.tar.gz"),
            "windows" => format!("{arch}-pc-windows-msvc.exe"),
            _ => format!("{arch}-unknown-linux-musl.tar.gz"),
        };
        let show = download_step(ui, "Codex");
        fetch(
            &bin,
            "codex",
            &format!("https://github.com/openai/codex/releases/latest/download/codex-{target}"),
            None,
            &show,
        )
    }

    fn get_claude(state: &Path, ui: &dyn Ui) -> Result<PathBuf, String> {
        let bin = state.join("bin");
        if exe(&bin, "claude").exists() {
            return Ok(exe(&bin, "claude"));
        }
        let base = "https://downloads.claude.ai/claude-code-releases";
        let get = |u: &str| {
            ureq::get(u)
                .timeout(Duration::from_secs(60))
                .call()
                .map_err(|e| e.to_string())?
                .into_string()
                .map_err(|e| e.to_string())
        };
        let ver = get(&format!("{base}/latest"))?.trim().to_string();
        let man: Value =
            serde_json::from_str(&get(&format!("{base}/{ver}/manifest.json"))?).map_err(|e| e.to_string())?;
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let plat = match std::env::consts::OS {
            "macos" => format!("darwin-{arch}"),
            "windows" => format!("win32-{arch}"),
            _ => format!("linux-{arch}"),
        };
        let (sum, name) = (
            man["platforms"][&plat]["checksum"].as_str().unwrap_or(""),
            man["platforms"][&plat]["binary"].as_str().unwrap_or("claude"),
        );
        if sum.len() != 64 {
            return Err(format!("no Claude Code build for {plat}"));
        }
        fetch(&bin, "claude", &format!("{base}/{ver}/{plat}/{name}"), Some(sum), &download_step(ui, "Claude Code"))
    }

    pub fn fetch(
        bin: &Path,
        name: &str,
        url: &str,
        sha256: Option<&str>,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<PathBuf, String> {
        use sha2::Digest;
        let exe = exe(bin, name);
        if exe.exists() {
            return Ok(exe);
        }
        let part = bin.join(format!("{name}.part"));
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(60))
            .build();
        let r = agent.get(url).call().map_err(|e| format!("Couldn't download {name}: {e}"))?;
        let size = r.header("content-length").and_then(|n| n.parse::<u64>().ok());
        let (mut file, mut from, mut buf, mut done, mut hash, mut shown) = (
            std::fs::File::create(&part).map_err(|e| e.to_string())?,
            r.into_reader(),
            vec![0u8; 1 << 16],
            0u64,
            sha2::Sha256::new(),
            u64::MAX,
        );
        loop {
            let n = from.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            hash.update(&buf[..n]);
            done += n as u64;
            if done >> 20 != shown {
                shown = done >> 20;
                progress(done, size);
            }
        }
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if sha256.is_some_and(|w| w != got) {
            std::fs::remove_file(&part).ok();
            return Err("checksum mismatch".into());
        }
        if url.ends_with("gz") {
            let unpack = bin.join(format!("{name}.unpack"));
            std::fs::create_dir_all(&unpack).ok();
            Command::new("tar").arg("-xzf").arg(&part).arg("-C").arg(&unpack).status().map_err(|e| e.to_string())?;
            let inner = std::fs::read_dir(&unpack)
                .ok()
                .and_then(|mut d| d.next())
                .and_then(|e| e.ok())
                .ok_or("empty archive")?;
            std::fs::rename(inner.path(), &exe).map_err(|e| e.to_string())?;
            std::fs::remove_dir_all(&unpack).ok();
            std::fs::remove_file(&part).ok();
        } else {
            std::fs::rename(&part, &exe).map_err(|e| e.to_string())?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).ok();
        }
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

    fn is_code(l: &str) -> bool {
        l.len() <= 12 && l.contains('-') && l.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
    }

    pub(crate) fn sign_in_codex(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        if codex_signed_in(state) {
            return Ok(());
        }
        for (_, h) in engine_env(state, "codex") {
            std::fs::create_dir_all(h).ok();
        }
        let mut child = no_window(
            Command::new(engine_bin(state, "codex")).args(["login", "--device-auth"]).envs(engine_env(state, "codex")),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start Codex: {e}"))?;
        let (rx, mut url, mut code) = (lines(&mut child), String::new(), String::new());
        while child.try_wait().ok().flatten().is_none() {
            while let Ok(l) = rx.try_recv() {
                if l.starts_with("https://") && url.is_empty() {
                    url = l.clone();
                }
                if is_code(&l) {
                    code = l.clone();
                }
                if !url.is_empty() && !code.is_empty() {
                    ui.show(json!({ "step": "signin", "engine": "codex", "url": url, "code": code }));
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if codex_signed_in(state) {
            Ok(())
        } else {
            Err("ChatGPT sign-in didn't finish.".into())
        }
    }

    pub fn claude_signed_in(state: &Path) -> bool {
        no_window(
            Command::new(engine_bin(state, "claude"))
                .args(["auth", "status", "--json"])
                .envs(engine_env(state, "claude")),
        )
        .stdin(Stdio::null())
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .is_some_and(|v| v["loggedIn"] == true)
    }

    fn sign_in_claude(state: &Path, ui: &dyn Ui) -> Result<(), String> {
        if claude_signed_in(state) {
            return Ok(());
        }
        for (_, h) in engine_env(state, "claude") {
            std::fs::create_dir_all(h).ok();
        }
        let mut child = no_window(
            Command::new(engine_bin(state, "claude")).args(["auth", "login"]).envs(engine_env(state, "claude")),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
        let (mut stdin, rx, mut url) = (child.stdin.take(), lines(&mut child), String::new());
        ui.show(json!({ "step": "signin", "engine": "claude" }));
        while child.try_wait().ok().flatten().is_none() {
            while let Ok(l) = rx.try_recv() {
                if l.starts_with("https://") && url.is_empty() {
                    url = l;
                    ui.show(json!({ "step": "signin", "engine": "claude", "url": url }));
                }
            }
            if let (Some(c), Some(i)) = (ui.pasted(), stdin.as_mut()) {
                writeln!(i, "{}", c.trim()).ok();
                i.flush().ok();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if claude_signed_in(state) {
            Ok(())
        } else {
            Err("Claude sign-in didn't finish.".into())
        }
    }

    pub struct Terminal {
        pasted: Mutex<Option<mpsc::Receiver<String>>>,
        last: Mutex<String>,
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
                ("tailscale", _) => format!("Sign in to Tailscale: {}", v["url"].as_str().unwrap_or("")),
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
        Elsewhere,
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
                    Ok(link) => json!({ "step": "done", "dashboard": link, "os": std::env::consts::OS, "devices": crate::tailnet::address(&state), "app": joinable() }),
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
                        quit_tx.send(Closed::Elsewhere).ok();
                        Res::json(&json!({ "ok": true }))
                    }
                    _ => Res::err(404, "not here"),
                }
            })
        };
        std::thread::spawn(move || crate::http::serve(&format!("127.0.0.1:{port}"), handler).ok());
        opened(&format!("http://127.0.0.1:{port}/#{}", ui.token));
        while let Ok(why) = quit_rx.recv() {
            if why == Closed::Elsewhere {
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
            && crate::tailnet::address(state).is_some()
    }

    pub fn dashboard() -> String {
        format!("http://{}/", std::env::var("HIVE_ADDR").unwrap_or_else(|_| "127.0.0.1:8790".into()))
    }
}

pub mod migrate {
    use crate::db::{now, Db};
    use std::path::Path;

    pub fn export(db: &Db) -> Result<Vec<u8>, String> {
        let snap = std::env::temp_dir().join(format!("hive-snap-{}-{}.db", std::process::id(), now()));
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
        crate::private(dest, &bytes);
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
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}
