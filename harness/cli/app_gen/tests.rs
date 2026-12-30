use super::*;

#[test]
fn tokens_json_matches_dark_obsidian_blue_inter_schema() {
    let t = design_tokens();
    assert_eq!(t["theme"], "dark");
    for (k, v) in [
        ("bg", "#0e0f12"), ("side", "#121418"), ("surface", "#15171c"), ("surface2", "#1d2027"),
        ("surface3", "#262a34"), ("text", "#f3f4f6"), ("muted", "#9ca3af"), ("faint", "#6b7280"),
        ("line", "#23262f"), ("strong", "#353a47"), ("accent", "#5b9bf8"), ("accentHover", "#76adff"),
        ("onAccent", "#07101e"), ("accentBg", "#132036"), ("link", "#8ab8ff"), ("good", "#8fc79a"),
        ("goodBg", "#17251b"), ("alert", "#f08a6c"), ("alertBg", "#2a1814"), ("alertLine", "#553026"),
    ] {
        assert_eq!(t["colors"][k], v, "token colors.{k}");
    }
    assert_eq!(t["typography"]["sans"], "Inter");
    assert_eq!(t["typography"]["mono"], "SF Mono, Menlo, Consolas, monospace");
    assert_eq!(t["radii"]["card"], 14);
    assert_eq!(t["radii"]["control"], 10);
    assert_eq!(t["radii"]["pill"], 999);
    let lower = DESIGN_TOKENS_JSON.to_ascii_lowercase();
    for forbidden in ["#f0b43a", "#ebb852", "#e8c58c", "honey", "yellow"] {
        assert!(!lower.contains(forbidden), "tokens.json must not contain {forbidden}");
    }
}

#[test]
fn generates_wkwebview_shell_ui_bundle_hot_reload_and_cli_scaffold() {
    let tmp = std::env::temp_dir().join(format!("hive-appgen-test-{}-1", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let spec = AppSpec::from_json(&json!({
        "name": "Focus Timer!!", "summary": "25m deep work timer", "template": "timer", "launch": false
    })).expect("spec");
    assert_eq!((spec.name.as_str(), spec.bundle_id.as_str()), ("Focus Timer", "app.hive.generated.focus-timer"));
    let paths = write_app_scaffold(&tmp, &spec).expect("scaffold");
    assert!(paths.plist_path.exists() && paths.source_path.exists());
    for f in ["index.html", "style.css", "app.js", "tokens.json"] {
        assert!(paths.ui_dir.join(f).exists(), "missing ui/{f}");
    }
    assert!(!paths.ui_dir.join("inter.woff2").exists(), "inter.woff2 must not be bundled unless requested");
    let plist = std::fs::read_to_string(&paths.plist_path).unwrap();
    assert!(plist.contains("app.hive.generated.focus-timer") && plist.contains("<string>Focus Timer</string>"));
    let swift = std::fs::read_to_string(&paths.source_path).unwrap();
    assert!(swift.contains("import WebKit") && swift.contains("WKWebView") && swift.contains("NSAppearance(named: .darkAqua)"));
    assert!(swift.contains("window.webkit.messageHandlers.hiveNative") && swift.contains("underPageBackgroundColor"));
    for method in ["readState", "writeState", "notify", "openURL", "copyClipboard"] {
        assert!(swift.contains(&format!("case \"{method}\":")), "missing IPC method {method}");
    }
    assert!(swift.contains("DispatchSourceFileSystemObject") && swift.contains("O_EVTONLY"));
    assert!(swift.contains("withTimeInterval: 0.4") && swift.contains("hotSwapCSS") && swift.contains("loadFileURL"));
    assert!(swift.contains("HiveAppStateStore") && swift.contains("\"--cli\"") && swift.contains("state.json") && swift.contains("\"ui_dir\""));
    assert!(!swift.contains("0xEB") && !swift.contains("honey"));
    let html = std::fs::read_to_string(paths.ui_dir.join("index.html")).unwrap();
    assert!(html.contains("style.css") && html.contains("app.js") && html.contains("data-template=\"timer\"") && html.contains("content=\"light dark\""));
    let css = std::fs::read_to_string(paths.ui_dir.join("style.css")).unwrap();
    assert!(css.contains("color-scheme: light dark") && css.contains("@media (prefers-color-scheme: dark)") && css.contains("#0e0f12") && css.contains("#5b9bf8") && css.contains("system-ui, -apple-system, BlinkMacSystemFont, sans-serif"));
    assert!(!css.contains("inter.woff2") && !css.contains("font-family: \"Inter\""));
    assert!(css.contains("14px") && css.contains("10px") && css.contains("999px"));
    assert!(!css.to_ascii_lowercase().contains("#ebb852") && !css.to_ascii_lowercase().contains("#f0b43a"));
    let js = std::fs::read_to_string(paths.ui_dir.join("app.js")).unwrap();
    for sym in ["readState", "writeState", "notify", "openURL", "copyClipboard", "hive:state", "hive:hotreload"] {
        assert!(js.contains(sym), "ui/app.js missing {sym}");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn supports_templates_overrides_and_build_result_schema() {
    let tmp = std::env::temp_dir().join(format!("hive-appgen-test-{}-2", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(AppSpec::from_json(&json!({ "name": "!!!" })).is_err());
    let custom = AppSpec::from_json(&json!({
        "name": "Quick Notes", "template": "scratchpad",
        "ui_html": "<!doctype html><html><body>custom</body></html>",
        "ui_css": "body { color: var(--text); }", "ui_js": "console.log('ok');", "launch": false
    })).expect("custom spec");
    let res = build_and_sign(&custom, Some(&tmp)).expect("build_and_sign");
    assert_eq!(res["ok"], true);
    let ui_dir = PathBuf::from(res["ui_dir"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(ui_dir.join("index.html")).unwrap(), "<!doctype html><html><body>custom</body></html>");
    assert!(std::fs::read_to_string(ui_dir.join("style.css")).unwrap().contains("--accent: #5b9bf8"));
    assert_eq!(std::fs::read_to_string(ui_dir.join("app.js")).unwrap(), "console.log('ok');");
    let with_inter = AppSpec::from_json(&json!({ "name": "Inter App", "font": "Inter", "launch": false })).expect("inter spec");
    let inter_paths = write_app_scaffold(&tmp, &with_inter).expect("inter scaffold");
    assert!(inter_paths.ui_dir.join("inter.woff2").exists());
    assert!(std::fs::read_to_string(inter_paths.ui_dir.join("style.css")).unwrap().contains("url(\"inter.woff2\")"));
    let _ = std::fs::remove_dir_all(&tmp);
}
