//! On-demand native macOS `.app` generator: compiles a thin AppKit + `WKWebView` shell
//! into `~/Applications/` via `swiftc`, writes a live hot-reloading adaptive light/dark `ui/` bundle,
//! bridges native IPC (`window.webkit.messageHandlers.hiveNative`),
//! and preserves the `--cli` interface, deterministic `state.json`, and `~/.local/bin/hive-app-<slug>`.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

mod swift_shell;
#[cfg(test)]
mod tests;
mod ui;

pub use swift_shell::render_swift_source;
pub use ui::{render_ui_bundle, UiBundle};

/// Single source of truth for Hive dark-mode design tokens (`product-design/tokens.json`).
pub const DESIGN_TOKENS_JSON: &str = include_str!("../../apps/ui/tokens.json");
const INTER_WOFF2: &[u8] = include_bytes!("../../apps/ui/inter.woff2");

#[derive(Clone, Debug)]
pub struct AppSpec {
    pub name: String,
    pub summary: String,
    pub template: String,
    pub swift_source: String,
    pub ui_html: String,
    pub ui_css: String,
    pub ui_js: String,
    pub bundle_id: String,
    pub initial_state: Value,
    pub launch: bool,
    pub bundle_inter: bool,
}

impl AppSpec {
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let name = sanitize_app_name(v["name"].as_str().unwrap_or("").trim());
        if name.is_empty() { return Err("Give an app `name` (letters/numbers/spaces).".into()); }
        let slug = slugify(&name);
        let bundle_id = v["bundle_id"].as_str().map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .map(String::from)
            .unwrap_or_else(|| format!("app.hive.generated.{slug}"));
        let initial_state = if v["initial_state"].is_object() { v["initial_state"].clone() } else { json!({}) };
        let ui_css = v["ui_css"].as_str().unwrap_or("").to_string();
        let bundle_inter = v["bundle_inter"].as_bool().unwrap_or(false)
            || v["font"].as_str().is_some_and(|f| f.trim().eq_ignore_ascii_case("inter"))
            || ui_css.to_ascii_lowercase().contains("inter.woff2");
        Ok(Self {
            name,
            summary: v["summary"].as_str().or_else(|| v["prompt"].as_str()).unwrap_or("").trim().to_string(),
            template: v["template"].as_str().unwrap_or("utility").trim().to_ascii_lowercase(),
            swift_source: v["swift_source"].as_str().unwrap_or("").to_string(),
            ui_html: v["ui_html"].as_str().unwrap_or("").to_string(),
            ui_css,
            ui_js: v["ui_js"].as_str().unwrap_or("").to_string(),
            bundle_id,
            initial_state,
            launch: v["launch"].as_bool().unwrap_or(true),
            bundle_inter,
        })
    }
}

pub fn design_tokens() -> Value {
    serde_json::from_str(DESIGN_TOKENS_JSON).expect("product-design/tokens.json must be valid JSON")
}

pub fn sanitize_app_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect()
}

pub fn slugify(raw: &str) -> String {
    let s: String = raw.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let trimmed = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if trimmed.is_empty() { "hive-app".into() } else { trimmed }
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }
pub(super) fn html_escape(s: &str) -> String { xml_escape(s).replace('\'', "&#39;") }
pub(super) fn tok_str<'a>(root: &'a Value, group: &str, key: &str) -> &'a str { root[group][key].as_str().unwrap_or("") }
pub(super) fn tok_num(root: &Value, group: &str, key: &str, fallback: u64) -> u64 { root[group][key].as_u64().unwrap_or(fallback) }

pub fn render_info_plist(name: &str, bundle_id: &str, exec_name: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         <key>CFBundleIdentifier</key><string>{}</string>\n\
         <key>CFBundleName</key><string>{}</string>\n\
         <key>CFBundleDisplayName</key><string>{}</string>\n\
         <key>CFBundleExecutable</key><string>{}</string>\n\
         <key>CFBundlePackageType</key><string>APPL</string>\n\
         <key>CFBundleShortVersionString</key><string>1.0</string>\n\
         <key>CFBundleVersion</key><string>1</string>\n\
         <key>LSMinimumSystemVersion</key><string>14.0</string>\n\
         <key>NSPrincipalClass</key><string>NSApplication</string>\n\
         </dict></plist>\n",
        xml_escape(bundle_id), xml_escape(name), xml_escape(name), xml_escape(exec_name),
    )
}

pub struct ScaffoldPaths {
    pub app_dir: PathBuf,
    pub exec_path: PathBuf,
    pub plist_path: PathBuf,
    pub source_path: PathBuf,
    pub ui_dir: PathBuf,
}

fn write_ui_dir(ui_dir: &Path, ui: &UiBundle, bundle_inter: bool) -> Result<(), String> {
    std::fs::create_dir_all(ui_dir).map_err(|e| e.to_string())?;
    for (name, bytes) in [
        ("index.html", ui.index_html.as_bytes()),
        ("style.css", ui.style_css.as_bytes()),
        ("app.js", ui.app_js.as_bytes()),
        ("tokens.json", DESIGN_TOKENS_JSON.as_bytes()),
    ] {
        std::fs::write(ui_dir.join(name), bytes).map_err(|e| e.to_string())?;
    }
    if bundle_inter {
        std::fs::write(ui_dir.join("inter.woff2"), INTER_WOFF2).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn write_app_scaffold(base_dir: &Path, spec: &AppSpec) -> Result<ScaffoldPaths, String> {
    let exec_name = slugify(&spec.name).replace('-', "");
    let exec_name = if exec_name.is_empty() { "HiveApp".into() } else { exec_name };
    let app_dir = base_dir.join(format!("{}.app", spec.name));
    let (macos_dir, res_dir) = (app_dir.join("Contents/MacOS"), app_dir.join("Contents/Resources"));
    let ui_dir = res_dir.join("ui");
    std::fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;
    let (plist_path, source_path, exec_path) = (app_dir.join("Contents/Info.plist"), res_dir.join("App.swift"), macos_dir.join(&exec_name));
    std::fs::write(&plist_path, render_info_plist(&spec.name, &spec.bundle_id, &exec_name)).map_err(|e| e.to_string())?;
    std::fs::write(&source_path, render_swift_source(spec)).map_err(|e| e.to_string())?;
    write_ui_dir(&ui_dir, &render_ui_bundle(spec), spec.bundle_inter)?;
    Ok(ScaffoldPaths { app_dir, exec_path, plist_path, source_path, ui_dir })
}

#[cfg(target_os = "macos")]
pub fn build_and_sign(spec: &AppSpec, base_dir_override: Option<&Path>) -> Result<Value, String> {
    use std::process::Command;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let base = base_dir_override.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&home).join("Applications"));
    let paths = write_app_scaffold(&base, spec)?;
    let target = if std::env::consts::ARCH == "aarch64" { "arm64-apple-macos14" } else { "x86_64-apple-macos14" };
    let compile = Command::new("swiftc")
        .args(["-O", "-parse-as-library", "-target", target, "-framework", "AppKit", "-framework", "WebKit", "-framework", "UserNotifications", "-framework", "SwiftUI"])
        .arg(&paths.source_path).arg("-o").arg(&paths.exec_path).output()
        .map_err(|e| format!("Failed to invoke swiftc (install Xcode Command Line Tools): {e}"))?;
    if !compile.status.success() {
        return Err(format!("swiftc failed:\n{}", String::from_utf8_lossy(&compile.stderr).trim()));
    }
    let sign_id = Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]).output().ok().and_then(|o| {
        String::from_utf8_lossy(&o.stdout).lines().find(|l| l.contains("Developer ID Application"))
            .and_then(|l| l.split_whitespace().nth(1)).map(String::from)
    });
    let mut sign_cmd = Command::new("codesign");
    sign_cmd.args(["-f", "-s"]);
    if let Some(id) = sign_id.as_deref() { sign_cmd.args([id, "-o", "runtime", "--timestamp=none"]); } else { sign_cmd.arg("-"); }
    let _ = sign_cmd.arg(&paths.app_dir).output();
    let cdhash = Command::new("codesign").args(["-dvvv"]).arg(&paths.app_dir).output().ok().and_then(|o| {
        String::from_utf8_lossy(&o.stderr).lines().find_map(|l| l.strip_prefix("CDHash=").map(|s| s.trim().to_string()))
    }).unwrap_or_default();
    let slug = slugify(&spec.name);
    let cli_link = PathBuf::from(&home).join(".local/bin").join(format!("hive-app-{slug}"));
    if base_dir_override.is_none() {
        let _ = std::fs::create_dir_all(cli_link.parent().unwrap());
        let _ = std::fs::remove_file(&cli_link);
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(&paths.exec_path, &cli_link);
    }
    let support_dir = PathBuf::from(&home).join("Library/Application Support/HiveApps").join(&slug);
    let ui_out = if base_dir_override.is_none() { let d = support_dir.join("ui"); write_ui_dir(&d, &render_ui_bundle(spec), spec.bundle_inter)?; d } else { paths.ui_dir.clone() };
    let state_file = support_dir.join("state.json");
    if spec.launch { let _ = Command::new("open").arg(&paths.app_dir).status(); }
    Ok(json!({
        "ok": true, "name": spec.name, "bundle_id": spec.bundle_id, "template": spec.template,
        "app_path": paths.app_dir.to_string_lossy(), "plist_path": paths.plist_path.to_string_lossy(),
        "source_path": paths.source_path.to_string_lossy(), "ui_dir": ui_out.to_string_lossy(),
        "bundle_ui_dir": paths.ui_dir.to_string_lossy(), "cli_path": cli_link.to_string_lossy(),
        "state_file": state_file.to_string_lossy(), "cdhash": cdhash, "launched": spec.launch,
    }))
}

#[cfg(not(target_os = "macos"))]
pub fn build_and_sign(spec: &AppSpec, base_dir_override: Option<&Path>) -> Result<Value, String> {
    let base = base_dir_override.map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("hive-generated-mac-apps"));
    let paths = write_app_scaffold(&base, spec)?;
    Ok(json!({
        "ok": true, "name": spec.name, "bundle_id": spec.bundle_id, "template": spec.template,
        "app_path": paths.app_dir.to_string_lossy(), "exec_path": paths.exec_path.to_string_lossy(),
        "plist_path": paths.plist_path.to_string_lossy(), "source_path": paths.source_path.to_string_lossy(),
        "ui_dir": paths.ui_dir.to_string_lossy(), "compiled": false, "launched": false,
        "launch_requested": spec.launch,
        "note": "Scaffolded native WKWebView .app bundle with live ui/; compile on macOS with swiftc (or run via connected Mac node).",
    }))
}
