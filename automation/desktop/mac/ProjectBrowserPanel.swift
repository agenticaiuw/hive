import AppKit
import Foundation
import SwiftUI
import WebKit

struct ProjectLinkItem: Identifiable, Equatable {
    let id: String
    let url: String
    let title: String
    let saved: Bool

    var displayLabel: String {
        let t = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !t.isEmpty { return t }
        if let u = URL(string: url), let h = u.host, !h.isEmpty {
            let p = u.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            return p.isEmpty ? h : "\(h)/\(p.prefix(24))"
        }
        return url
    }
}

@MainActor final class ProjectBrowserController: ObservableObject {
    weak var webView: WKWebView?
    @Published var currentURL: String = ""
    @Published var pageTitle: String = ""
    @Published var canGoBack: Bool = false
    @Published var canGoForward: Bool = false
    @Published var isLoading: Bool = false
    @Published var consoleErrors: [String] = []
    @Published var pickMode: Bool = false {
        didSet { syncPickModeToPage() }
    }

    static func normalizedURLString(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let low = trimmed.lowercased()
        if low.hasPrefix("/app/") || low.hasPrefix("/api/") {
            if let n = IdeStore.shared.node, let u = IdeStore.serverFileURL(for: trimmed, base: n.base, token: n.token) {
                return u.absoluteString
            }
            return trimmed
        }
        if low.hasPrefix("http://") || low.hasPrefix("https://") { return trimmed }
        if low.hasPrefix("localhost") || low.hasPrefix("127.0.0.1") || low.hasPrefix("0.0.0.0") || low.hasPrefix("[::1]") {
            return "http://\(trimmed)"
        }
        return "https://\(trimmed)"
    }

    func navigate(to raw: String) {
        let norm = Self.normalizedURLString(raw)
        guard !norm.isEmpty, let url = URL(string: norm) else { return }
        currentURL = norm
        consoleErrors.removeAll()
        var req = URLRequest(url: url)
        if let n = IdeStore.shared.node, !n.token.isEmpty,
           let baseHost = URL(string: n.base)?.host?.lowercased(), url.host?.lowercased() == baseHost {
            req.setValue("Bearer \(n.token)", forHTTPHeaderField: "Authorization")
        }
        webView?.load(req)
    }

    func goBack() { webView?.goBack() }
    func goForward() { webView?.goForward() }
    func reload() {
        consoleErrors.removeAll()
        if let wv = webView, wv.url != nil { wv.reload() }
        else if !currentURL.isEmpty { navigate(to: currentURL) }
    }

    func recordConsoleError(_ raw: String) {
        let clean = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let clipped = String(clean.prefix(240))
        if consoleErrors.last == clipped { return }
        consoleErrors.append(clipped)
        if consoleErrors.count > 30 { consoleErrors.removeFirst(consoleErrors.count - 30) }
    }

    func clearConsoleErrors() { consoleErrors.removeAll() }

    func formatConsoleErrorsQuote() -> String {
        let src = currentURL.isEmpty ? "browser preview" : currentURL
        let lines = consoleErrors.prefix(12).map { "- \($0)" }.joined(separator: "\n")
        return "> Console errors from `\(src)`\n\(lines)"
    }

    func syncPickModeToPage() {
        let flag = pickMode ? "true" : "false"
        webView?.evaluateJavaScript("window.__hiveSetPickMode && window.__hiveSetPickMode(\(flag));", completionHandler: nil)
    }
}

private struct ProjectBrowserWebView: NSViewRepresentable {
    @ObservedObject var controller: ProjectBrowserController
    let onPickElement: (WorkspaceElementRef) -> Void

    static let consoleCaptureScript: String = #"""
    (() => {
      if (window.__hiveConsoleInstalled) return;
      window.__hiveConsoleInstalled = true;
      function emit(msg) {
        try {
          if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.hiveConsoleError) {
            window.webkit.messageHandlers.hiveConsoleError.postMessage({ message: String(msg || '').slice(0, 240) });
          }
        } catch {}
      }
      function fmt(args) {
        return Array.prototype.slice.call(args).map(function(a) {
          if (a && typeof a === 'object') {
            if (a.stack || a.message) return a.stack || a.message;
            try { return JSON.stringify(a); } catch { return String(a); }
          }
          return String(a);
        }).join(' ');
      }
      const origErr = console.error;
      console.error = function() {
        emit(fmt(arguments));
        return origErr ? origErr.apply(console, arguments) : undefined;
      };
      window.addEventListener('error', function(e) {
        const loc = e.filename ? (' (' + e.filename.split('/').pop() + (e.lineno ? ':' + e.lineno : '') + ')') : '';
        emit((e.message || 'Script error') + loc);
      }, true);
      window.addEventListener('unhandledrejection', function(e) {
        const r = e.reason;
        emit('Unhandled rejection: ' + (r && (r.message || String(r)) || 'unknown'));
      });
    })();
    """#

    static let pickerScript: String = #"""
    (() => {
      if (window.__hivePickerInstalled) return;
      window.__hivePickerInstalled = true;
      let active = false, box = null, badge = null, curEl = null;
      function ensureUI() {
        if (!box) {
          box = document.createElement('div');
          Object.assign(box.style, {
            position: 'fixed', pointerEvents: 'none', zIndex: '2147483646',
            border: '2px solid #5B9BF8', background: 'rgba(91,155,248,0.12)',
            borderRadius: '4px', display: 'none', boxSizing: 'border-box'
          });
          document.documentElement.appendChild(box);
        }
        if (!badge) {
          badge = document.createElement('div');
          Object.assign(badge.style, {
            position: 'fixed', pointerEvents: 'none', zIndex: '2147483647',
            background: '#15171C', color: '#F3F4F6', border: '1px solid #5B9BF8',
            font: '500 11px/1.3 -apple-system, ui-monospace, monospace',
            padding: '2px 6px', borderRadius: '4px', display: 'none',
            maxWidth: '260px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'
          });
          document.documentElement.appendChild(badge);
        }
      }
      function hideUI() {
        if (box) box.style.display = 'none';
        if (badge) badge.style.display = 'none';
        curEl = null;
      }
      function describe(el) {
        const tag = (el.tagName || 'div').toLowerCase();
        const id = el.id ? '#' + el.id : '';
        const cls = (typeof el.className === 'string' ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).map(c => '.' + c).join('') : '');
        return tag + id + cls;
      }
      function cssSelector(el) {
        if (!el || el.nodeType !== 1) return '';
        if (el.id) return '#' + CSS.escape(el.id);
        const parts = [];
        let cur = el;
        while (cur && cur.nodeType === 1 && parts.length < 4) {
          let seg = cur.tagName.toLowerCase();
          if (cur.id) { parts.unshift('#' + CSS.escape(cur.id)); break; }
          if (typeof cur.className === 'string') {
            const cs = cur.className.trim().split(/\s+/).filter(Boolean).slice(0, 2);
            if (cs.length) seg += '.' + cs.map(c => CSS.escape(c)).join('.');
          }
          parts.unshift(seg);
          cur = cur.parentElement;
        }
        return parts.join(' > ');
      }
      function onMove(e) {
        if (!active) return;
        const el = document.elementFromPoint(e.clientX, e.clientY);
        if (!el || el === box || el === badge) return;
        curEl = el;
        ensureUI();
        const r = el.getBoundingClientRect();
        Object.assign(box.style, {
          left: r.left + 'px', top: r.top + 'px', width: r.width + 'px', height: r.height + 'px', display: 'block'
        });
        badge.textContent = '<' + describe(el) + '>';
        const top = Math.max(4, r.top - 22);
        Object.assign(badge.style, { left: Math.max(4, r.left) + 'px', top: top + 'px', display: 'block' });
      }
      function onClick(e) {
        if (!active) return;
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        const el = curEl || document.elementFromPoint(e.clientX, e.clientY);
        window.__hiveSetPickMode(false);
        if (!el) return;
        const payload = {
          label: describe(el),
          selector: cssSelector(el),
          tag: (el.tagName || '').toLowerCase(),
          text: (el.innerText || el.textContent || '').trim().slice(0, 200),
          frameHref: window.location.href || ''
        };
        if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.hiveElementPick) {
          window.webkit.messageHandlers.hiveElementPick.postMessage(payload);
        }
      }
      document.addEventListener('mousemove', onMove, true);
      document.addEventListener('click', onClick, true);
      window.__hiveSetPickMode = function(on) {
        active = !!on;
        document.documentElement.style.cursor = active ? 'crosshair' : '';
        if (!active) hideUI();
      };
    })();
    """#

    func makeCoordinator() -> Coordinator { Coordinator(controller: controller, onPickElement: onPickElement) }

    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        if #available(macOS 12.3, *) { cfg.preferences.isElementFullscreenEnabled = true }
        let ucc = WKUserContentController()
        ucc.add(context.coordinator, name: "hiveElementPick")
        ucc.add(context.coordinator, name: "hiveConsoleError")
        ucc.addUserScript(WKUserScript(source: Self.consoleCaptureScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        ucc.addUserScript(WKUserScript(source: Self.pickerScript, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        cfg.userContentController = ucc
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.setValue(false, forKey: "drawsBackground")
        wv.navigationDelegate = context.coordinator
        controller.webView = wv
        if !controller.currentURL.isEmpty, let u = URL(string: ProjectBrowserController.normalizedURLString(controller.currentURL)) {
            wv.load(URLRequest(url: u))
        }
        return wv
    }

    func updateNSView(_ wv: WKWebView, context: Context) {
        context.coordinator.onPickElement = onPickElement
        if controller.webView !== wv { controller.webView = wv }
        controller.syncPickModeToPage()
    }

    static func dismantleNSView(_ wv: WKWebView, coordinator: Coordinator) {
        let ucc = wv.configuration.userContentController
        ucc.removeScriptMessageHandler(forName: "hiveElementPick")
        ucc.removeScriptMessageHandler(forName: "hiveConsoleError")
        wv.navigationDelegate = nil
    }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        let controller: ProjectBrowserController
        var onPickElement: (WorkspaceElementRef) -> Void

        init(controller: ProjectBrowserController, onPickElement: @escaping (WorkspaceElementRef) -> Void) {
            self.controller = controller
            self.onPickElement = onPickElement
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any] else { return }
            if message.name == "hiveConsoleError" {
                let msg = body["message"] as? String ?? ""
                Task { @MainActor in controller.recordConsoleError(msg) }
                return
            }
            guard message.name == "hiveElementPick" else { return }
            let ref = WorkspaceElementRef(
                label: body["label"] as? String ?? "",
                selector: body["selector"] as? String ?? "",
                tag: body["tag"] as? String ?? "",
                text: body["text"] as? String ?? "",
                frameHref: body["frameHref"] as? String ?? "",
                cropPath: ""
            )
            Task { @MainActor in
                controller.pickMode = false
                onPickElement(ref)
            }
        }

        func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
            Task { @MainActor in
                controller.isLoading = true
                controller.clearConsoleErrors()
                if let s = webView.url?.absoluteString, !s.isEmpty { controller.currentURL = s }
            }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            Task { @MainActor in
                controller.isLoading = false
                controller.canGoBack = webView.canGoBack
                controller.canGoForward = webView.canGoForward
                if let s = webView.url?.absoluteString, !s.isEmpty { controller.currentURL = s }
                controller.pageTitle = webView.title ?? ""
                controller.syncPickModeToPage()
            }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            Task { @MainActor in
                controller.isLoading = false
                controller.canGoBack = webView.canGoBack
                controller.canGoForward = webView.canGoForward
            }
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            Task { @MainActor in
                controller.isLoading = false
                controller.canGoBack = webView.canGoBack
                controller.canGoForward = webView.canGoForward
            }
        }
    }
}

struct ProjectBrowserPanel: View {
    @ObservedObject var s: IdeStore
    var tabId: String = ""
    var initialURL: String = ""
    let projectSlug: String
    let sessionTasks: [TaskItem]
    let onPickElement: (WorkspaceElementRef) -> Void
    var onURLChanged: ((String, String) -> Void)? = nil
    var onSendConsoleErrors: ((String) -> Void)? = nil
    var onBackToNewTab: (() -> Void)? = nil

    @StateObject private var browser = ProjectBrowserController()
    @State private var urlDraft = ""
    @State private var savedLinks: [ProjectLinkItem] = []
    @State private var serverDiscovered: [ProjectLinkItem] = []
    @State private var loadingLinks = false
    @State private var loadedSlug = ""

    private var discoveredLinks: [ProjectLinkItem] {
        var seen = Set(savedLinks.map { $0.url.lowercased() })
        var primary: [ProjectLinkItem] = []
        var taskViews: [ProjectLinkItem] = []
        func appendLink(_ item: ProjectLinkItem) {
            guard seen.insert(item.url.lowercased()).inserted else { return }
            let low = item.url.lowercased()
            if low.contains("/api/tasks/") && low.hasSuffix("/view") { taskViews.append(item) }
            else { primary.append(item) }
        }
        for item in serverDiscovered { appendLink(item) }
        let re = try? NSRegularExpression(pattern: #"https?://[^\s<>"'\)\]]+"#, options: [.caseInsensitive])
        for t in sessionTasks.prefix(20) {
            let blob = [t.outcome, t.progress, t.need, t.quote].joined(separator: "\n")
            if let re, !blob.isEmpty {
                let ns = blob as NSString
                for m in re.matches(in: blob, range: NSRange(location: 0, length: ns.length)) {
                    var u = ns.substring(with: m.range)
                    while let last = u.last, ".,;:!?".contains(last) { u.removeLast() }
                    if u.contains("/api/") { continue }
                    appendLink(ProjectLinkItem(id: "disc:\(u)", url: u, title: "", saved: false))
                }
            }
            for slug in FileMentionLinker.extractHiveAppSlugs(from: blob) {
                appendLink(ProjectLinkItem(id: "disc-app:\(slug)", url: "/app/\(slug)", title: "App: \(slug)", saved: false))
            }
            if t.hasView {
                appendLink(ProjectLinkItem(id: "disc-view:\(t.id)", url: "/api/tasks/\(t.id)/view", title: CalmRailModel.cleanTitle(t.title), saved: false))
            }
        }
        return Array((primary + taskViews).prefix(12))
    }

    private var currentIsSaved: Bool {
        let cur = browser.currentURL.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !cur.isEmpty && savedLinks.contains { $0.url.lowercased() == cur }
    }

    var body: some View {
        VStack(spacing: 0) {
            toolbar
            Hair()
            if !savedLinks.isEmpty || !discoveredLinks.isEmpty {
                linksStrip
                Hair()
            }
            contentArea
        }
        .background(Ink.bg)
        .onAppear { syncProject() }
        .onChange(of: projectSlug) { _, _ in syncProject() }
        .onChange(of: browser.currentURL) { _, next in
            if !next.isEmpty {
                urlDraft = next
                if tabId.isEmpty { s.rightPanelBrowserURL = next }
                onURLChanged?(next, browser.pageTitle)
            }
        }
        .onChange(of: browser.pageTitle) { _, title in
            if !browser.currentURL.isEmpty { onURLChanged?(browser.currentURL, title) }
        }
        .onChange(of: s.rightPanelBrowserURL) { _, next in
            if tabId.isEmpty && !next.isEmpty && next != browser.currentURL {
                urlDraft = next
                browser.navigate(to: next)
            }
        }
    }

    private var toolbar: some View {
        VStack(spacing: 6) {
            HStack(spacing: 5) {
                navIcon("chevron.left", help: browser.canGoBack ? "Back" : (onBackToNewTab != nil ? "Back to New Tab" : "Back"), disabled: !(browser.canGoBack || onBackToNewTab != nil)) {
                    if browser.canGoBack { browser.goBack() } else { onBackToNewTab?() }
                }
                navIcon("chevron.right", help: "Forward", disabled: !browser.canGoForward) { browser.goForward() }
                navIcon("arrow.clockwise", help: "Reload", disabled: false) { browser.reload() }
                TextField("Enter URL…", text: $urlDraft)
                    .textFieldStyle(.plain)
                    .font(Ink.metaFont)
                    .foregroundStyle(Ink.text)
                    .onSubmit { openURL(urlDraft) }
                    .padding(.horizontal, 9).frame(height: 30)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                    .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                if browser.isLoading { Spinner() }
                Button {
                    let target = ProjectBrowserController.normalizedURLString(urlDraft.isEmpty ? browser.currentURL : urlDraft)
                    guard !target.isEmpty else { return }
                    saveLink(url: target, title: browser.pageTitle)
                } label: {
                    Image(systemName: currentIsSaved ? "bookmark.fill" : "bookmark")
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(currentIsSaved ? Ink.honey : Ink.muted)
                        .frame(width: 30, height: 30)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Bookmark link to project")
                Button {
                    browser.pickMode.toggle()
                } label: {
                    Image(systemName: "scope")
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(browser.pickMode ? Ink.honey : Ink.muted)
                        .frame(width: 30, height: 30)
                        .background(browser.pickMode ? Ink.honeyBg : Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(browser.pickMode ? Ink.honey.opacity(0.5) : Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help(browser.pickMode ? "Cancel element picker" : "Pick element into composer")
                Button {
                    let target = ProjectBrowserController.normalizedURLString(browser.currentURL.isEmpty ? urlDraft : browser.currentURL)
                    if let u = URL(string: target) { NSWorkspace.shared.open(u) }
                } label: {
                    Image(systemName: "arrow.up.right.square")
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(browser.currentURL.isEmpty ? Ink.faint.opacity(0.45) : Ink.muted)
                        .frame(width: 30, height: 30)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().disabled(browser.currentURL.isEmpty).help("Open in default browser")
            }
            if browser.pickMode || !browser.consoleErrors.isEmpty {
                HStack(spacing: 8) {
                    if browser.pickMode {
                        Text("Click an element on the page").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    if !browser.consoleErrors.isEmpty {
                        let count = browser.consoleErrors.count
                        Button {
                            let quote = browser.formatConsoleErrorsQuote()
                            if let onSendConsoleErrors { onSendConsoleErrors(quote) }
                            else {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(quote, forType: .string)
                                s.flash("Copied console errors")
                            }
                            browser.clearConsoleErrors()
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "exclamationmark.triangle").font(.system(size: 10.5, weight: .medium))
                                Text("Send \(count) \(count == 1 ? "error" : "errors")").font(Ink.metaFont(.medium).monospacedDigit())
                            }
                            .foregroundStyle(Ink.alert)
                            .padding(.horizontal, 8).frame(height: 22)
                            .background(Ink.alertBg, in: Capsule())
                            .overlay(Capsule().strokeBorder(Ink.alertLine))
                        }
                        .buttonStyle(HandPlain()).handCursor()
                        .help("Send captured browser console errors to composer and clear")
                    }
                }
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background(Ink.card)
    }

    private var linksStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(savedLinks) { item in
                    HStack(spacing: 4) {
                        Button { openURL(item.url) } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "bookmark.fill").font(.system(size: 9.5)).foregroundStyle(Ink.honey)
                                Text(item.displayLabel).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                            }
                        }.buttonStyle(HandPlain()).handCursor().help(item.url)
                        Button { deleteLink(item) } label: {
                            Image(systemName: "xmark").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.faint)
                        }.buttonStyle(HandPlain()).handCursor().help("Remove saved link")
                    }
                    .padding(.horizontal, 8).frame(height: 24)
                    .background(Ink.card, in: Capsule())
                    .overlay(Capsule().strokeBorder(Ink.line))
                }
                ForEach(discoveredLinks) { item in
                    HStack(spacing: 4) {
                        Button { openURL(item.url) } label: {
                            Text(item.displayLabel).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1)
                        }.buttonStyle(HandPlain()).handCursor().help(item.url)
                        Button { saveLink(url: item.url, title: item.title) } label: {
                            Image(systemName: "pin").font(.system(size: 9.5)).foregroundStyle(Ink.faint)
                        }.buttonStyle(HandPlain()).handCursor().help("Save link to project")
                    }
                    .padding(.horizontal, 8).frame(height: 24)
                    .background(Ink.bg, in: Capsule())
                    .overlay(Capsule().strokeBorder(Ink.line))
                }
            }.padding(.horizontal, 10).padding(.vertical, 6)
        }
        .background(Ink.side)
    }

    @ViewBuilder private var contentArea: some View {
        if browser.currentURL.isEmpty {
            VStack(spacing: 10) {
                Image(systemName: "globe").font(.system(size: 24)).foregroundStyle(Ink.faint)
                Text("Browser").font(Ink.subheadFont).foregroundStyle(Ink.text)
                Text("Enter a URL above or pick a project link to browse and pick elements into your composer.")
                    .font(Ink.metaFont).foregroundStyle(Ink.faint).multilineTextAlignment(.center).frame(maxWidth: 280)
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ProjectBrowserWebView(controller: browser, onPickElement: onPickElement)
        }
    }

    private func navIcon(_ icon: String, help: String, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(disabled ? Ink.faint.opacity(0.45) : Ink.muted)
                .frame(width: 30, height: 30)
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
        }.buttonStyle(HandPlain()).handCursor().disabled(disabled).help(help)
    }

    private func openURL(_ raw: String) {
        let norm = ProjectBrowserController.normalizedURLString(raw)
        guard !norm.isEmpty else { return }
        urlDraft = norm
        if tabId.isEmpty { s.rightPanelBrowserURL = norm }
        onURLChanged?(norm, browser.pageTitle)
        browser.navigate(to: norm)
    }

    private func syncProject() {
        let seed = !tabId.isEmpty ? initialURL : s.rightPanelBrowserURL
        if !seed.isEmpty && browser.currentURL != seed {
            urlDraft = seed
            browser.navigate(to: seed)
        }
        guard !projectSlug.isEmpty, projectSlug != loadedSlug else { return }
        loadedSlug = projectSlug
        loadProjectLinks()
    }

    private func loadProjectLinks() {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !slug.isEmpty else { savedLinks = []; serverDiscovered = []; return }
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        loadingLinks = true
        Task {
            defer { loadingLinks = false }
            guard let res = await s.api("GET", "/api/projects/\(enc)/links", timeout: 10, idempotent: true, silent: true) else { return }
            guard projectSlug == slug else { return }
            func parseRows(_ arr: [[String: Any]]?, saved: Bool) -> [ProjectLinkItem] {
                (arr ?? []).compactMap { d in
                    let u = (d["url"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !u.isEmpty else { return nil }
                    let id = (d["id"] as? String) ?? (d["id"] as? NSNumber)?.stringValue ?? u
                    let title = d["title"] as? String ?? ""
                    let isSaved = (d["saved"] as? Bool) ?? (d["pinned"] as? Bool) ?? saved
                    return ProjectLinkItem(id: id, url: u, title: title, saved: isSaved)
                }
            }
            if let dict = res as? [String: Any] {
                let sArr = parseRows((dict["saved"] as? [[String: Any]]) ?? (dict["pinned"] as? [[String: Any]]), saved: true)
                let dArr = parseRows(dict["discovered"] as? [[String: Any]], saved: false)
                if !sArr.isEmpty || !dArr.isEmpty {
                    savedLinks = sArr
                    serverDiscovered = dArr
                } else if let all = dict["links"] as? [[String: Any]] {
                    let parsed = parseRows(all, saved: true)
                    savedLinks = parsed.filter(\.saved)
                    serverDiscovered = parsed.filter { !$0.saved }
                }
            } else if let arr = res as? [[String: Any]] {
                let parsed = parseRows(arr, saved: true)
                savedLinks = parsed.filter(\.saved)
                serverDiscovered = parsed.filter { !$0.saved }
            }
        }
    }

    private func saveLink(url: String, title: String) {
        let norm = ProjectBrowserController.normalizedURLString(url)
        guard !norm.isEmpty else { return }
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !savedLinks.contains(where: { $0.url.lowercased() == norm.lowercased() }) {
            savedLinks.insert(ProjectLinkItem(id: "local:\(norm)", url: norm, title: cleanTitle, saved: true), at: 0)
        }
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !slug.isEmpty else { s.flash("Saved link"); return }
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        Task {
            if await s.api("POST", "/api/projects/\(enc)/links", body: ["url": norm, "title": cleanTitle], timeout: 10) != nil {
                s.flash("Saved project link")
                loadProjectLinks()
            }
        }
    }

    private func deleteLink(_ item: ProjectLinkItem) {
        savedLinks.removeAll { $0.id == item.id || $0.url == item.url }
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !slug.isEmpty else { return }
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        let idEnc = item.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? item.id
        Task {
            if item.id.hasPrefix("local:") || item.id.contains("://") {
                _ = await s.api("DELETE", "/api/projects/\(enc)/links", body: ["url": item.url], timeout: 10, silent: true)
            } else {
                let res = await s.api("DELETE", "/api/projects/\(enc)/links/\(idEnc)", timeout: 10, silent: true)
                if res == nil {
                    _ = await s.api("DELETE", "/api/projects/\(enc)/links", body: ["url": item.url], timeout: 10, silent: true)
                }
            }
        }
    }
}
