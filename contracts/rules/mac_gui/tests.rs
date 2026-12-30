use super::*;
use serde_json::json;

#[test]
fn blocks_repro_swift_open_osascript_and_headed_browser_launches() {
    let repro = r#"cat << 'EOF' > /tmp/wk_repro2.swift
import AppKit
import WebKit
let app = NSApplication.shared
let win = NSWindow(contentRect: NSRect(x: -2000, y: -2000, width: 640, height: 480), styleMask: [.titled], backing: .buffered, defer: false)
win.orderBack(nil)
app.run()
EOF
swiftc /tmp/wk_repro2.swift -framework AppKit -framework WebKit -o /tmp/wk_repro2 && /tmp/wk_repro2"#;
    for bad in [
        repro,
        "cat <<'EOF' > /tmp/repro.swift\nimport AppKit\nlet w = NSWindow()\nw.makeKeyAndOrderFront(nil)\nNSApplication.shared.run()\nEOF",
        "swift -e 'import AppKit; let w = NSWindow(); w.makeKeyAndOrderFront(nil); NSApplication.shared.run()'",
        "swift -e 'import AppKit; let a = NSAlert(); a.runModal()'",
        "python3 -c 'import AppKit; w = AppKit.NSWindow.alloc(); w.orderFrontRegardless(); AppKit.NSApp.run()'",
        "python3 -c 'import tkinter as tk; tk.Tk().mainloop()'",
        "open -a Safari",
        "open -g -a Safari",
        "open https://example.com",
        "open /tmp/demo.mp4",
        "open /tmp/page.html",
        "open /tmp/shot.png",
        "open /Applications/Notes.app",
        "bash -c 'open -a Safari'",
        "env FOO=1 open -a Safari",
        "qlmanage -p /tmp/shot.png",
        "osascript -e 'tell application \"Safari\" to activate'",
        "osascript -e 'tell application \"System Events\" to set frontmost of process \"Safari\" to true'",
        "osascript -e 'tell application \"Safari\" to make new window'",
        "osascript -e 'tell application \"System Events\" to keystroke \"k\" using command down'",
        "osascript -e 'tell application \"Calendar\" to tell calendar \"Work\" to make new event with properties {summary:\"Standup\"}'",
        "osascript -e 'tell application \"Reminders\" to make new reminder with properties {name:\"Buy milk\"}'",
        "echo 'tell application \"Safari\" to activate' | osascript",
        "osascript <<< 'tell application \"Mail\" to activate'",
        "npx playwright test --headed",
        "node -e 'chromium.launch({ headless: false })'",
        "python3 -c 'p.chromium.launch(headless=False)'",
        "npx cypress open",
    ] {
        let err = check_mac_background_window_cmd(bad);
        assert!(err.as_ref().is_some_and(|e| e.starts_with("Blocked background macOS window launch")), "expected block for: {bad}\ngot: {err:?}");
    }
    assert!(check_mac_apple_foreground(&json!({"action": "osascript", "script": "tell application \"Safari\" to activate"})).is_some());
    assert!(check_mac_apple_foreground(&json!({"action": "run_script", "applescript": "tell application \"System Events\" to keystroke \"a\""})).is_some());
}

#[test]
fn allows_legitimate_background_mac_shell_and_eventkit_work() {
    for safe in [
        "git status && git diff",
        "git commit -m 'Block open -a Safari and NSWindow orderBack'",
        "rg \"NSWindow\" automation/desktop/mac/",
        "grep -rn 'makeKeyAndOrderFront' automation/desktop/mac/",
        "ps aux | grep Hive",
        "lsof -i :8790",
        "log show --last 5m --predicate 'process == \"HiveIDE\"'",
        "codesign -dv --verbose=4 /Applications/Hive.app",
        "plutil -lint Info.plist",
        "defaults read com.apple.dock",
        "swiftc -parse-as-library -typecheck automation/desktop/mac/*.swift",
        "swiftc -parse-as-library -target arm64-apple-macos13 -typecheck cloud/server/ServerApp.swift",
        "bash automation/desktop/chat.test.sh",
        "bash automation/desktop/chat_static.test.sh",
        "swift test",
        "swift build",
        "cargo test --workspace",
        "cargo clippy --workspace --all-targets -- -D dead_code",
        "node --test automation/browser/chat.test.cjs",
        "gh run list --limit 5",
        "osascript -e 'tell application \"Mail\" to get sender of every message of inbox'",
        "osascript -e 'tell application \"Calendar\" to get summary of events of calendar \"Work\"'",
        "osascript -e 'tell application \"Calendar\" to tell calendar \"Work\" to make new event with properties {summary:\"[Hive] Standup\"}'",
        "osascript -e 'tell application \"Reminders\" to make new reminder with properties {name:\"[Hive] Buy milk\"}'",
        "osascript -e 'tell application \"Notes\" to get name of every note'",
        "osascript -e 'tell application \"System Events\" to get name of first application process whose frontmost is true'",
        "open -g -j -a MyHelper",
        "open -gj /Applications/Helper.app",
        "open --background --hide -a Helper",
        "open -g -n /Applications/Hive.app --args --replace --background",
        "npx playwright test",
        "node -e 'chromium.launch({ headless: true })'",
        "python3 -c 'p.chromium.launch(headless=True)'",
        "python3 -c \"s = open('automation/desktop/mac/HiveIDE.swift').read(); assert 'NSWindow' in s and 'makeKeyAndOrderFront' in s\"",
        "cat <<'EOF' > automation/desktop/mac/NewPanel.swift\nimport AppKit\nfinal class NewPanel: NSPanel { func show() { makeKeyAndOrderFront(nil) } }\nEOF",
    ] {
        let err = check_mac_background_window_cmd(safe);
        assert!(err.is_none(), "false positive on safe command: {safe}\ngot: {err:?}");
    }
    assert!(check_mac_apple_foreground(&json!({"action": "list_reminders"})).is_none());
    assert!(check_mac_apple_foreground(&json!({"action": "create_event", "title": "Activate gym pass", "start": "2026-12-29T10:00:00Z", "end": "2026-12-29T11:00:00Z"})).is_none());
}

#[test]
fn local_mode_inspects_existing_temp_swift_script_on_disk() {
    let p = std::env::temp_dir().join(format!("hive-wk-repro-{}.swift", std::process::id()));
    std::fs::write(&p, "import AppKit\nlet win = NSWindow()\nwin.orderBack(nil)\napp.run()\n").unwrap();
    let cmd = format!("swift '{}'", p.display());
    assert!(check_mac_background_window_cmd_local(&cmd).is_some());
    let ok_p = std::env::temp_dir().join(format!("hive-headless-{}.swift", std::process::id()));
    std::fs::write(&ok_p, "import Foundation\nprint(\"ok\")\n").unwrap();
    assert!(check_mac_background_window_cmd_local(&format!("swift '{}'", ok_p.display())).is_none());
    let _ = std::fs::remove_file(p);
    let _ = std::fs::remove_file(ok_p);
}
