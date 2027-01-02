//! Thin native AppKit + adaptive light/dark WKWebView Swift shell source renderer for generated Mac apps.
use super::{design_tokens, slugify, tok_str, AppSpec};

fn swift_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r")
}

fn hex_to_rgb_floats(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        let p = |r| u8::from_str_radix(r, 16).unwrap_or(14) as f64 / 255.0;
        return (p(&h[0..2]), p(&h[2..4]), p(&h[4..6]));
    }
    (14.0 / 255.0, 15.0 / 255.0, 18.0 / 255.0)
}

const SWIFT_SHELL_BODY: &str = r##"private struct FileStamp: Equatable { let mtime: TimeInterval; let size: UInt64 }

final class HiveAppStateStore {
    static var appSupportDir: URL {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("HiveApps", isDirectory: true).appendingPathComponent(appSlug, isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }
    static var stateURL: URL { appSupportDir.appendingPathComponent("state.json") }
    static var uiDir: URL {
        let dir = appSupportDir.appendingPathComponent("ui", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }
    static func ensureUIBundle() -> URL {
        let dst = uiDir; let fm = FileManager.default
        if let src = Bundle.main.resourceURL?.appendingPathComponent("ui", isDirectory: true),
           let files = try? fm.contentsOfDirectory(at: src, includingPropertiesForKeys: nil) {
            for f in files {
                let target = dst.appendingPathComponent(f.lastPathComponent)
                if !fm.fileExists(atPath: target.path) { try? fm.copyItem(at: f, to: target) }
            }
        }
        return dst
    }
    static func loadDisk() -> [String: Any] {
        if let d = try? Data(contentsOf: stateURL), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] { return o }
        if let d = initialStateJSON.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] { return o }
        return [:]
    }
    static func writeDisk(_ obj: [String: Any]) {
        guard let d = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]) else { return }
        try? d.write(to: stateURL, options: .atomic)
    }
    static func jsonString(_ obj: Any) -> String {
        (try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }
    static func runCLI(_ args: [String]) -> Int32 {
        let cmd = args.first ?? "get"; var cur = loadDisk()
        let printJSON: (Any) -> Void = { obj in
            if let d = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]), let s = String(data: d, encoding: .utf8) { print(s) }
        }
        switch cmd {
        case "schema":
            printJSON(["name": appTitle, "slug": appSlug, "template": appTemplate, "state_file": stateURL.path, "ui_dir": uiDir.path, "commands": ["schema", "get", "set <json>", "patch <json>", "action <name> [json]"]])
            return 0
        case "get": printJSON(cur); return 0
        case "set", "patch":
            let raw = args.dropFirst().joined(separator: " ")
            guard let d = raw.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else { fputs("Pass a valid JSON object.\n", stderr); return 2 }
            if cmd == "set" { cur = obj } else { for (k, v) in obj { cur[k] = v } }
            writeDisk(cur); printJSON(cur); return 0
        case "action":
            let act = args.dropFirst().first ?? ""; let raw = args.dropFirst(2).joined(separator: " ")
            let payload = (raw.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }) ?? [:]
            if act == "add_item", let item = payload["item"] as? String, !item.isEmpty {
                var items = (cur["items"] as? [String]) ?? []; items.insert(item, at: 0); cur["items"] = items
            } else if act == "append_note", let txt = payload["text"] as? String {
                let prev = (cur["text"] as? String) ?? ""; cur["text"] = prev.isEmpty ? txt : prev + "\n" + txt
            } else if act == "set_minutes", let mins = (payload["minutes"] as? NSNumber)?.intValue {
                cur["remaining"] = max(0, mins * 60); cur["running"] = false
            } else { for (k, v) in payload { cur[k] = v } }
            writeDisk(cur); printJSON(cur); return 0
        default: fputs("Usage: --cli <schema|get|set|patch|action> [json]\n", stderr); return 2
        }
    }
}

@MainActor
final class HiveWebShellController: NSObject, NSApplicationDelegate, WKScriptMessageHandlerWithReply, WKNavigationDelegate {
    private var window: NSWindow!; private var webView: WKWebView!; private var uiDir: URL!
    private var dirSource: DispatchSourceFileSystemObject?; private var fileSources: [DispatchSourceFileSystemObject] = []
    private var pollTimer: Timer?; private var uiStamps: [String: FileStamp] = [:]
    private var stateStamp = FileStamp(mtime: 0, size: 0); private var reloadPending = false
    private static let bridgeScript = """
    window.hiveNative = {
      call: function(m, p) { return window.webkit.messageHandlers.hiveNative.postMessage({ method: m, payload: p || {} }); },
      readState: function() { return this.call("readState"); },
      writeState: function(s, r) { return this.call("writeState", { state: s || {}, replace: !!r }); },
      notify: function(t, b) { return this.call("notify", { title: t || "", body: b || "" }); },
      openURL: function(u) { return this.call("openURL", { url: u || "" }); },
      copyClipboard: function(t) { return this.call("copyClipboard", { text: t == null ? "" : String(t) }); }
    };
    """
    func applicationDidFinishLaunching(_ notification: Notification) {
        if !FileManager.default.fileExists(atPath: HiveAppStateStore.stateURL.path) { HiveAppStateStore.writeDisk(HiveAppStateStore.loadDisk()) }
        uiDir = HiveAppStateStore.ensureUIBundle()
        stateStamp = Self.stamp(HiveAppStateStore.stateURL); uiStamps = snapshotUI()
        let cfg = WKWebViewConfiguration(); cfg.websiteDataStore = .nonPersistent()
        cfg.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "hiveNative")
        cfg.userContentController.addUserScript(WKUserScript(source: Self.bridgeScript, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .page))
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.navigationDelegate = self; wv.setValue(false, forKey: "drawsBackground"); wv.underPageBackgroundColor = bgColor
        webView = wv
        let win = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 560, height: 420), styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        win.title = appTitle; win.backgroundColor = bgColor
        win.titlebarAppearsTransparent = true; win.minSize = NSSize(width: 380, height: 280)
        win.contentView = wv; win.center(); win.makeKeyAndOrderFront(nil); window = win
        NSApplication.shared.activate(ignoringOtherApps: true)
        loadUI(); armWatchers()
        pollTimer = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: true) { [weak self] _ in Task { @MainActor in self?.checkDiskChanges() } }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    private func loadUI() {
        URLCache.shared.removeAllCachedResponses()
        webView.loadFileURL(uiDir.appendingPathComponent("index.html"), allowingReadAccessTo: uiDir)
    }
    private static func stamp(_ url: URL) -> FileStamp {
        guard let a = try? FileManager.default.attributesOfItem(atPath: url.path) else { return FileStamp(mtime: 0, size: 0) }
        return FileStamp(mtime: (a[.modificationDate] as? Date)?.timeIntervalSince1970 ?? 0, size: (a[.size] as? NSNumber)?.uint64Value ?? 0)
    }
    private func snapshotUI() -> [String: FileStamp] {
        Dictionary(uniqueKeysWithValues: ["index.html", "style.css", "app.js"].map { ($0, Self.stamp(uiDir.appendingPathComponent($0))) })
    }
    private func armWatchers() {
        dirSource?.cancel(); dirSource = nil; fileSources.forEach { $0.cancel() }; fileSources.removeAll()
        let watch: (URL) -> DispatchSourceFileSystemObject? = { [weak self] url in
            let fd = open(url.path, O_EVTONLY); guard fd >= 0 else { return nil }
            let src = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: [.write, .rename, .delete, .attrib, .extend], queue: .main)
            src.setEventHandler { [weak self] in Task { @MainActor in self?.scheduleHotCheck() } }
            src.setCancelHandler { close(fd) }; src.resume(); return src
        }
        dirSource = watch(uiDir)
        for f in ["index.html", "style.css", "app.js"] { if let s = watch(uiDir.appendingPathComponent(f)) { fileSources.append(s) } }
    }
    private func scheduleHotCheck() {
        guard !reloadPending else { return }; reloadPending = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.03) { [weak self] in
            Task { @MainActor in self?.reloadPending = false; self?.checkDiskChanges(); self?.armWatchers() }
        }
    }
    private func checkDiskChanges() {
        let nextUI = snapshotUI()
        let cssChanged = nextUI["style.css"] != uiStamps["style.css"]
        let docChanged = nextUI["index.html"] != uiStamps["index.html"] || nextUI["app.js"] != uiStamps["app.js"]
        if docChanged { uiStamps = nextUI; loadUI(); armWatchers() }
        else if cssChanged { uiStamps = nextUI; hotSwapCSS(); armWatchers() }
        let nextState = Self.stamp(HiveAppStateStore.stateURL)
        if nextState != stateStamp {
            stateStamp = nextState
            webView.evaluateJavaScript("window.dispatchEvent(new CustomEvent('hive:state',{detail:\(HiveAppStateStore.jsonString(HiveAppStateStore.loadDisk()))}));", completionHandler: nil)
        }
    }
    private func hotSwapCSS() {
        guard let css = try? String(contentsOf: uiDir.appendingPathComponent("style.css"), encoding: .utf8),
              let encoded = try? JSONSerialization.data(withJSONObject: [css]), let arr = String(data: encoded, encoding: .utf8) else { return }
        let js = "(function(c){var s=document.getElementById('hive-live-style');if(!s){s=document.createElement('style');s.id='hive-live-style';document.head.appendChild(s);}s.textContent=c;var lk=document.getElementById('hive-style-link');if(lk)lk.disabled=true;window.dispatchEvent(new CustomEvent('hive:hotreload',{detail:{kind:'css'}}));})((\(arr))[0]);"
        webView.evaluateJavaScript(js, completionHandler: nil)
    }
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        if let url = action.request.url, url.scheme == "http" || url.scheme == "https" { NSWorkspace.shared.open(url); decisionHandler(.cancel); return }
        decisionHandler(.allow)
    }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage, replyHandler: @escaping (Any?, String?) -> Void) {
        guard let body = message.body as? [String: Any], let method = body["method"] as? String else { replyHandler(nil, "Expected { method, payload }"); return }
        let payload = (body["payload"] as? [String: Any]) ?? [:]
        switch method {
        case "readState": replyHandler(HiveAppStateStore.loadDisk(), nil)
        case "writeState":
            let replace = (payload["replace"] as? Bool) ?? false
            var incoming = (payload["state"] as? [String: Any]) ?? payload
            if payload["state"] == nil { incoming.removeValue(forKey: "replace") }
            var cur = replace ? [:] : HiveAppStateStore.loadDisk()
            for (k, v) in incoming { cur[k] = v }
            HiveAppStateStore.writeDisk(cur); stateStamp = Self.stamp(HiveAppStateStore.stateURL); replyHandler(cur, nil)
        case "notify":
            let title = (payload["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? appTitle
            let text = (payload["body"] as? String) ?? ""
            if Bundle.main.bundleIdentifier != nil {
                UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
                    guard granted else { return }
                    let c = UNMutableNotificationContent(); c.title = title; c.body = text; c.sound = .default
                    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil), withCompletionHandler: nil)
                }
            }
            replyHandler(["ok": true], nil)
        case "openURL":
            let raw = (payload["url"] as? String) ?? ""
            let ok = URL(string: raw).map { u in ["https", "http", "mailto", "hive"].contains(u.scheme?.lowercased() ?? "") && NSWorkspace.shared.open(u) } ?? false
            replyHandler(["ok": ok], nil)
        case "copyClipboard":
            NSPasteboard.general.clearContents()
            replyHandler(["ok": NSPasteboard.general.setString((payload["text"] as? String) ?? "", forType: .string)], nil)
        default: replyHandler(nil, "Unknown hiveNative method: \(method)")
        }
    }
}

@main
enum HiveGeneratedEntry {
    @MainActor static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        if args.first == "--cli" { exit(HiveAppStateStore.runCLI(Array(args.dropFirst()))) }
        let app = NSApplication.shared; app.setActivationPolicy(.regular)
        let delegate = HiveWebShellController(); app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }
}
"##;

/// Generates the thin native AppKit + adaptive light/dark `WKWebView` shell hosting the live hot-reloading `ui/`
/// bundle, `window.webkit.messageHandlers.hiveNative` IPC bridge, and `--cli` JSON interface.
pub fn render_swift_source(spec: &AppSpec) -> String {
    if !spec.swift_source.trim().is_empty() { return spec.swift_source.clone(); }
    let (bg_r, bg_g, bg_b) = hex_to_rgb_floats(tok_str(&design_tokens(), "colors", "bg"));
    format!(
        "import AppKit\nimport Foundation\nimport UserNotifications\nimport WebKit\n\n\
         private let appTitle = \"{}\"\nprivate let appSlug = \"{}\"\nprivate let appTemplate = \"{}\"\n\
         private let initialStateJSON = \"{}\"\n\
         private let bgColor = NSColor(name: nil) {{ $0.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? NSColor(srgbRed: {bg_r:.6}, green: {bg_g:.6}, blue: {bg_b:.6}, alpha: 1.0) : .white }}\n\n\
         {SWIFT_SHELL_BODY}",
        swift_escape(&spec.name), swift_escape(&slugify(&spec.name)),
        swift_escape(&spec.template), swift_escape(&spec.initial_state.to_string()),
    )
}
