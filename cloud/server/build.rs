use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

fn mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn collect_inputs(dir: &Path, newest: &mut Option<SystemTime>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_inputs(&path, newest);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            if let Some(t) = mtime(&path) {
                if newest.is_none_or(|cur| t > cur) {
                    *newest = Some(t);
                }
            }
        }
    }
}

fn resolve_npm() -> Option<(String, Option<String>)> {
    let candidates: &[&str] = if cfg!(windows) {
        &["npm.cmd", "npm"]
    } else {
        &["npm", "/opt/homebrew/bin/npm", "/usr/local/bin/npm", "/usr/bin/npm"]
    };
    for &bin in candidates {
        let mut cmd = Command::new(bin);
        let extra_path = Path::new(bin).parent().filter(|p| !p.as_os_str().is_empty()).map(|dir| {
            let cur = env::var("PATH").unwrap_or_default();
            if cur.is_empty() { dir.display().to_string() } else { format!("{}:{cur}", dir.display()) }
        });
        if let Some(ref p) = extra_path {
            cmd.env("PATH", p);
        }
        if cmd.arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
            return Some((bin.to_string(), extra_path));
        }
    }
    None
}

fn run_npm(bin: &str, extra_path: Option<&str>, app_dir: &Path, args: &[&str]) {
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(app_dir);
    if let Some(p) = extra_path {
        cmd.env("PATH", p);
    }
    let out = cmd.output().unwrap_or_else(|e| panic!("failed to spawn {bin} {}: {e}", args.join(" ")));
    if !out.status.success() {
        panic!(
            "product-design/app build failed (`{bin} {}` exited with {}):\n{}{}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=HIVE_SKIP_APP_BUILD");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.join("../..");
    let app_dir = repo_root.join("product-design/app");
    let tokens_path = repo_root.join("product-design/tokens.json");

    let mut newest_input: Option<SystemTime> = None;
    for rel in ["index.html", "package.json", "package-lock.json", "vite.config.ts", "tsconfig.json"] {
        let p = app_dir.join(rel);
        if p.exists() {
            println!("cargo:rerun-if-changed={}", p.display());
            if let Some(t) = mtime(&p) {
                if newest_input.is_none_or(|cur| t > cur) {
                    newest_input = Some(t);
                }
            }
        }
    }
    if tokens_path.exists() {
        println!("cargo:rerun-if-changed={}", tokens_path.display());
        if let Some(t) = mtime(&tokens_path) {
            if newest_input.is_none_or(|cur| t > cur) {
                newest_input = Some(t);
            }
        }
    }
    let src_dir = app_dir.join("src");
    if src_dir.is_dir() {
        collect_inputs(&src_dir, &mut newest_input);
    }

    if env::var("HIVE_SKIP_APP_BUILD").as_deref() == Ok("1") {
        return;
    }

    let outputs = [
        app_dir.join("dist/index.html"),
        app_dir.join("dist/assets/app.js"),
        app_dir.join("dist/assets/style.css"),
    ];
    let mut oldest_output: Option<SystemTime> = None;
    let mut all_present = true;
    for out in &outputs {
        match fs::metadata(out) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {
                if let Ok(t) = meta.modified() {
                    if oldest_output.is_none_or(|cur| t < cur) {
                        oldest_output = Some(t);
                    }
                } else {
                    all_present = false;
                }
            }
            _ => {
                all_present = false;
            }
        }
    }

    let stale = match (oldest_output, newest_input) {
        (Some(out_t), Some(in_t)) => out_t < in_t,
        _ => true,
    };
    if all_present && !stale {
        return;
    }

    let (npm_bin, extra_path) = resolve_npm().unwrap_or_else(|| {
        panic!("npm was not found on PATH; install Node.js/npm to build product-design/app (or prebuild dist/ and set HIVE_SKIP_APP_BUILD=1)")
    });
    if !app_dir.join("node_modules").is_dir() {
        run_npm(&npm_bin, extra_path.as_deref(), &app_dir, &["ci"]);
    }
    run_npm(&npm_bin, extra_path.as_deref(), &app_dir, &["run", "build"]);

    for out in &outputs {
        let ok = fs::metadata(out).is_ok_and(|m| m.is_file() && m.len() > 0);
        assert!(ok, "expected built asset at {} after `npm run build`", out.display());
    }
}
