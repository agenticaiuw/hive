use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

pub(crate) fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
}

pub(super) fn no_window(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

pub(super) fn discovered_cli(output: &str) -> Option<PathBuf> {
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

pub(super) fn found(name: &str) -> Option<(Option<PathBuf>, String)> {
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
