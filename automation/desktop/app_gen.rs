//! On-demand native macOS `.app` generator: compiles a thin dark-mode AppKit + `WKWebView` shell
//! into `~/Applications/` via `swiftc`, writes a live hot-reloading `ui/` bundle styled from
//! `product-design/tokens.json`, bridges native IPC (`window.webkit.messageHandlers.hiveNative`),
//! and preserves the `--cli` interface, deterministic `state.json`, and `~/.local/bin/hive-app-<slug>`.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Single source of truth for Hive dark-mode design tokens (`product-design/tokens.json`).
pub const DESIGN_TOKENS_JSON: &str = include_str!("../../product-design/tokens.json");
const INTER_WOFF2: &[u8] = include_bytes!("../../product-design/inter.woff2");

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
        Ok(Self {
            name,
            summary: v["summary"].as_str().or_else(|| v["prompt"].as_str()).unwrap_or("").trim().to_string(),
            template: v["template"].as_str().unwrap_or("utility").trim().to_ascii_lowercase(),
            swift_source: v["swift_source"].as_str().unwrap_or("").to_string(),
            ui_html: v["ui_html"].as_str().unwrap_or("").to_string(),
            ui_css: v["ui_css"].as_str().unwrap_or("").to_string(),
            ui_js: v["ui_js"].as_str().unwrap_or("").to_string(),
            bundle_id,
            initial_state,
            launch: v["launch"].as_bool().unwrap_or(true),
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

fn swift_escape(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r") }
fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }
fn html_escape(s: &str) -> String { xml_escape(s).replace('\'', "&#39;") }
fn tok_str<'a>(root: &'a Value, group: &str, key: &str) -> &'a str { root[group][key].as_str().unwrap_or("") }
fn tok_num(root: &Value, group: &str, key: &str, fallback: u64) -> u64 { root[group][key].as_u64().unwrap_or(fallback) }

fn hex_to_rgb_floats(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        let p = |r| u8::from_str_radix(r, 16).unwrap_or(14) as f64 / 255.0;
        return (p(&h[0..2]), p(&h[2..4]), p(&h[4..6]));
    }
    (14.0 / 255.0, 15.0 / 255.0, 18.0 / 255.0)
}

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

#[derive(Clone, Debug)]
pub struct UiBundle {
    pub index_html: String,
    pub style_css: String,
    pub app_js: String,
}

pub fn render_tokens_css(tokens: &Value) -> String {
    let (sans, mono) = (tok_str(tokens, "typography", "sans"), tok_str(tokens, "typography", "mono"));
    let mut css = format!(
        "@font-face {{ font-family: \"{sans}\"; src: local(\"{sans}\"), url(\"inter.woff2\") format(\"woff2\"); font-weight: 100 900; font-display: swap; }}\n\
         :root {{\n  color-scheme: dark;\n"
    );
    for (k, var) in [
        ("bg", "--bg"), ("side", "--side"), ("surface", "--surface"), ("surface2", "--surface2"),
        ("surface3", "--surface3"), ("text", "--text"), ("muted", "--muted"), ("faint", "--faint"),
        ("line", "--line"), ("strong", "--strong"), ("accent", "--accent"), ("accentHover", "--accent-hover"),
        ("onAccent", "--on-accent"), ("accentBg", "--accent-bg"), ("link", "--link"), ("good", "--good"),
        ("goodBg", "--good-bg"), ("alert", "--alert"), ("alertBg", "--alert-bg"), ("alertLine", "--alert-line"),
    ] {
        css.push_str(&format!("  {var}: {};\n", tok_str(tokens, "colors", k)));
    }
    css.push_str(&format!(
        "  --sans: \"{sans}\", -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif;\n  \
           --mono: {mono};\n  --radius-card: {}px;\n  --radius-control: {}px;\n  --radius-pill: {}px;\n}}\n",
        tok_num(tokens, "radii", "card", 14),
        tok_num(tokens, "radii", "control", 10),
        tok_num(tokens, "radii", "pill", 999),
    ));
    css
}

const DEFAULT_APP_CSS: &str = r##"
* { box-sizing: border-box; }
html, body { height: 100%; margin: 0; background: var(--bg); color: var(--text); font: 14px/1.5 var(--sans); -webkit-font-smoothing: antialiased; }
.shell { height: 100%; display: flex; flex-direction: column; padding: 18px 22px 14px; gap: 14px; }
.topbar { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; padding-bottom: 10px; border-bottom: 1px solid var(--line); }
.title { margin: 0; font-size: 16px; font-weight: 600; letter-spacing: -0.01em; }
.summary { margin: 2px 0 0; font-size: 12.5px; color: var(--muted); }
.status { font-size: 11.5px; color: var(--muted); white-space: nowrap; }
.status.ok { color: var(--good); }
.stage { flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 12px; }
.compose { display: flex; gap: 8px; }
.input, .editor { width: 100%; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--surface); color: var(--text); outline: none; transition: border-color .12s; }
.input { height: 34px; padding: 0 12px; font: 13.5px var(--sans); }
.input:focus, .editor:focus { border-color: var(--accent); }
.editor { flex: 1; min-height: 180px; padding: 12px 14px; resize: none; font: 13.5px/1.55 var(--mono); }
.btn { height: 34px; padding: 0 14px; border-radius: var(--radius-control); border: 1px solid var(--strong); background: var(--surface2); color: var(--text); font: 500 13px var(--sans); cursor: pointer; transition: background .12s; }
.btn:hover { background: var(--surface3); }
.btn.primary { border-color: transparent; background: var(--accent); color: var(--on-accent); font-weight: 600; }
.btn.primary:hover { background: var(--accent-hover); }
.btn.ghost { border-color: transparent; background: transparent; color: var(--muted); height: 28px; padding: 0 8px; font-size: 12.5px; }
.btn.ghost:hover { color: var(--text); background: var(--surface2); }
.list { flex: 1; overflow-y: auto; list-style: none; margin: 0; padding: 0; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 9px 2px; border-bottom: 1px solid var(--line); }
.row-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.empty { padding: 18px 2px; font-size: 13px; color: var(--faint); }
.timer-wrap { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 16px; }
.clock { font: 700 54px/1 var(--mono); letter-spacing: -0.03em; color: var(--accent); font-variant-numeric: tabular-nums; }
.controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; justify-content: center; }
.foot { display: flex; align-items: center; padding-top: 8px; border-top: 1px solid var(--line); font: 11px var(--mono); color: var(--faint); }
.cli-btn { border: 0; background: transparent; color: var(--faint); font: inherit; cursor: pointer; padding: 2px 4px; border-radius: 6px; text-align: left; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cli-btn:hover { color: var(--link); background: var(--surface2); }
"##;

const DEFAULT_APP_JS: &str = r##"(() => {
  const bridge = window.hiveNative || {
    call: (method, payload) => window.webkit?.messageHandlers?.hiveNative
      ? window.webkit.messageHandlers.hiveNative.postMessage({ method, payload: payload || {} })
      : Promise.resolve({}),
    readState() { return this.call("readState"); },
    writeState(state, replace) { return this.call("writeState", { state: state || {}, replace: !!replace }); },
    notify(title, body) { return this.call("notify", { title, body }); },
    openURL(url) { return this.call("openURL", { url }); },
    copyClipboard(text) { return this.call("copyClipboard", { text }); }
  };
  const meta = document.body.dataset, root = document.getElementById("app"), statusEl = document.getElementById("status");
  let state = {}, timerHandle = null, noteTimer = null;
  const setStatus = (txt, ok) => { statusEl.textContent = txt; statusEl.className = ok ? "status ok" : "status"; };
  const patch = async (updates) => {
    state = Object.assign({}, state, updates);
    const next = await bridge.writeState(updates, false);
    if (next && typeof next === "object") state = next;
    setStatus("Saved", true); render();
  };
  function renderTimer() {
    const rem = Number.isFinite(Number(state.remaining)) ? Math.max(0, Number(state.remaining)) : 1500;
    const running = Boolean(state.running);
    if (!root.querySelector(".timer-wrap")) {
      root.innerHTML = `<div class="timer-wrap"><div class="clock" id="clk"></div><div class="controls" id="presets"></div><div class="controls"><button class="btn primary" id="toggle"></button><button class="btn" id="reset">Reset</button></div></div>`;
      [15, 25, 45].forEach((m) => {
        const b = Object.assign(document.createElement("button"), { className: "btn", textContent: `${m}m` });
        b.onclick = () => patch({ remaining: m * 60, running: false });
        root.querySelector("#presets").appendChild(b);
      });
      root.querySelector("#toggle").onclick = () => patch({ running: !Boolean(state.running) });
      root.querySelector("#reset").onclick = () => patch({ running: false, remaining: 1500 });
    }
    root.querySelector("#clk").textContent = `${String(Math.floor(rem / 60)).padStart(2, "0")}:${String(rem % 60).padStart(2, "0")}`;
    root.querySelector("#toggle").textContent = running ? "Pause" : "Start";
    clearInterval(timerHandle);
    if (running && rem > 0) timerHandle = setInterval(() => {
      const nextRem = Math.max(0, (Number(state.remaining) || 0) - 1), done = nextRem === 0;
      patch({ remaining: nextRem, running: !done });
      if (done) bridge.notify(meta.title || "Timer", "Session complete.");
    }, 1000);
  }
  function renderScratchpad() {
    let ta = root.querySelector("textarea.editor");
    if (!ta) {
      root.innerHTML = "";
      ta = Object.assign(document.createElement("textarea"), { className: "editor", placeholder: "Write notes..." });
      ta.oninput = () => { clearTimeout(noteTimer); noteTimer = setTimeout(() => patch({ text: ta.value }), 160); };
      root.appendChild(ta);
    }
    const latest = typeof state.text === "string" ? state.text : "";
    if (ta.value !== latest && document.activeElement !== ta) ta.value = latest;
  }
  function renderUtility() {
    let list = root.querySelector("ul.list");
    if (!list) {
      root.innerHTML = "";
      const form = Object.assign(document.createElement("form"), { className: "compose" });
      const inp = Object.assign(document.createElement("input"), { className: "input", placeholder: "Add item..." });
      const btn = Object.assign(document.createElement("button"), { className: "btn primary", type: "submit", textContent: "Add" });
      form.append(inp, btn);
      form.onsubmit = (e) => {
        e.preventDefault(); const t = inp.value.trim(); if (!t) return;
        const items = Array.isArray(state.items) ? state.items.slice() : [];
        items.unshift(t); inp.value = ""; patch({ items });
      };
      list = Object.assign(document.createElement("ul"), { className: "list" });
      root.append(form, list);
    }
    const items = Array.isArray(state.items) ? state.items : [];
    list.innerHTML = "";
    if (!items.length) { list.appendChild(Object.assign(document.createElement("li"), { className: "empty", textContent: "No items yet." })); return; }
    items.forEach((item, idx) => {
      const li = Object.assign(document.createElement("li"), { className: "row" });
      const span = Object.assign(document.createElement("span"), { className: "row-text", textContent: String(item) });
      const done = Object.assign(document.createElement("button"), { className: "btn ghost", type: "button", textContent: "Done" });
      done.onclick = () => { const next = items.slice(); next.splice(idx, 1); patch({ items: next }); };
      li.append(span, done); list.appendChild(li);
    });
  }
  const render = () => meta.template === "timer" ? renderTimer() : (meta.template === "scratchpad" || meta.template === "notes") ? renderScratchpad() : renderUtility();
  document.getElementById("cli-copy")?.addEventListener("click", async () => { await bridge.copyClipboard(`hive-app-${meta.slug} --cli get`); setStatus("Copied CLI", true); });
  window.addEventListener("hive:state", (e) => { if (e.detail && typeof e.detail === "object") { state = e.detail; setStatus("Updated via CLI", true); render(); } });
  window.addEventListener("hive:hotreload", () => setStatus("Reloaded", true));
  bridge.readState().then((s) => { state = (s && typeof s === "object") ? s : {}; render(); });
})();
"##;

pub fn render_ui_bundle(spec: &AppSpec) -> UiBundle {
    let tokens_css = render_tokens_css(&design_tokens());
    let slug = slugify(&spec.name);
    let (h_title, h_slug, h_tmpl) = (html_escape(&spec.name), html_escape(&slug), html_escape(&spec.template));
    let summary_html = if spec.summary.is_empty() { String::new() } else { format!("\n        <p class=\"summary\">{}</p>", html_escape(&spec.summary)) };
    let index_html = if !spec.ui_html.trim().is_empty() {
        spec.ui_html.clone()
    } else {
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  \
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n  \
             <meta name=\"color-scheme\" content=\"dark\">\n  <title>{h_title}</title>\n  \
             <link id=\"hive-style-link\" rel=\"stylesheet\" href=\"style.css\">\n</head>\n\
             <body data-template=\"{h_tmpl}\" data-slug=\"{h_slug}\" data-title=\"{h_title}\">\n  \
             <div class=\"shell\">\n    <header class=\"topbar\">\n      <div>\n        \
             <h1 class=\"title\">{h_title}</h1>{summary_html}\n      </div>\n      \
             <span id=\"status\" class=\"status\">Synced</span>\n    </header>\n    \
             <main id=\"app\" class=\"stage\"></main>\n    <footer class=\"foot\">\n      \
             <button id=\"cli-copy\" class=\"cli-btn\" type=\"button\" title=\"Copy CLI command\">hive-app-{h_slug} --cli get</button>\n    \
             </footer>\n  </div>\n  <script src=\"app.js\" defer></script>\n</body>\n</html>\n"
        )
    };
    let style_css = if !spec.ui_css.trim().is_empty() {
        if spec.ui_css.contains(":root") { spec.ui_css.clone() } else { format!("{tokens_css}\n{}", spec.ui_css) }
    } else {
        format!("{tokens_css}{DEFAULT_APP_CSS}")
    };
    let app_js = if !spec.ui_js.trim().is_empty() { spec.ui_js.clone() } else { DEFAULT_APP_JS.to_string() };
    UiBundle { index_html, style_css, app_js }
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
        win.title = appTitle; win.appearance = NSAppearance(named: .darkAqua); win.backgroundColor = bgColor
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

/// Generates the thin native AppKit + dark `WKWebView` shell hosting the live hot-reloading `ui/`
/// bundle, `window.webkit.messageHandlers.hiveNative` IPC bridge, and `--cli` JSON interface.
pub fn render_swift_source(spec: &AppSpec) -> String {
    if !spec.swift_source.trim().is_empty() { return spec.swift_source.clone(); }
    let (bg_r, bg_g, bg_b) = hex_to_rgb_floats(tok_str(&design_tokens(), "colors", "bg"));
    format!(
        "import AppKit\nimport Foundation\nimport UserNotifications\nimport WebKit\n\n\
         private let appTitle = \"{}\"\nprivate let appSlug = \"{}\"\nprivate let appTemplate = \"{}\"\n\
         private let initialStateJSON = \"{}\"\n\
         private let bgColor = NSColor(srgbRed: {bg_r:.6}, green: {bg_g:.6}, blue: {bg_b:.6}, alpha: 1.0)\n\n\
         {SWIFT_SHELL_BODY}",
        swift_escape(&spec.name), swift_escape(&slugify(&spec.name)),
        swift_escape(&spec.template), swift_escape(&spec.initial_state.to_string()),
    )
}

pub struct ScaffoldPaths {
    pub app_dir: PathBuf,
    pub exec_path: PathBuf,
    pub plist_path: PathBuf,
    pub source_path: PathBuf,
    pub ui_dir: PathBuf,
}

fn write_ui_dir(ui_dir: &Path, ui: &UiBundle) -> Result<(), String> {
    std::fs::create_dir_all(ui_dir).map_err(|e| e.to_string())?;
    for (name, bytes) in [
        ("index.html", ui.index_html.as_bytes()),
        ("style.css", ui.style_css.as_bytes()),
        ("app.js", ui.app_js.as_bytes()),
        ("tokens.json", DESIGN_TOKENS_JSON.as_bytes()),
        ("inter.woff2", INTER_WOFF2),
    ] {
        std::fs::write(ui_dir.join(name), bytes).map_err(|e| e.to_string())?;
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
    write_ui_dir(&ui_dir, &render_ui_bundle(spec))?;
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
    let ui_out = if base_dir_override.is_none() { let d = support_dir.join("ui"); write_ui_dir(&d, &render_ui_bundle(spec))?; d } else { paths.ui_dir.clone() };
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

#[cfg(test)]
mod tests {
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
        for f in ["index.html", "style.css", "app.js", "tokens.json", "inter.woff2"] {
            assert!(paths.ui_dir.join(f).exists(), "missing ui/{f}");
        }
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
        assert!(html.contains("style.css") && html.contains("app.js") && html.contains("data-template=\"timer\""));
        let css = std::fs::read_to_string(paths.ui_dir.join("style.css")).unwrap();
        assert!(css.contains("color-scheme: dark") && css.contains("#0e0f12") && css.contains("#5b9bf8") && css.contains("Inter"));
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
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
