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
        if let wv = webView, wv.url != nil { wv.reload() }
        else if !currentURL.isEmpty { navigate(to: currentURL) }
    }

    func syncPickModeToPage() {
        let flag = pickMode ? "true" : "false"
        webView?.evaluateJavaScript("window.__hiveSetPickMode && window.__hiveSetPickMode(\(flag));", completionHandler: nil)
    }
}

private struct ProjectBrowserWebView: NSViewRepresentable {
    @ObservedObject var controller: ProjectBrowserController
    let onPickElement: (WorkspaceElementRef) -> Void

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
        let ucc = WKUserContentController()
        ucc.add(context.coordinator, name: "hiveElementPick")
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
        wv.configuration.userContentController.removeScriptMessageHandler(forName: "hiveElementPick")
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
            guard message.name == "hiveElementPick", let body = message.body as? [String: Any] else { return }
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
    let projectSlug: String
    let sessionTasks: [TaskItem]
    let onPickElement: (WorkspaceElementRef) -> Void

    enum BrowserMode: Equatable { case interactive, machineCode }

    @StateObject private var browser = ProjectBrowserController()
    @State private var urlDraft = ""
    @State private var mode: BrowserMode = .interactive
    @State private var savedLinks: [ProjectLinkItem] = []
    @State private var serverDiscovered: [ProjectLinkItem] = []
    @State private var loadingLinks = false
    @State private var machineImage: NSImage? = nil
    @State private var machineSummary = ""
    @State private var machineLoading = false
    @State private var machineError = ""
    @State private var loadedSlug = ""

    private var machineBrowserAppURL: URL? {
        let cands = [
            "/Applications/MachineBrowser.app",
            NSHomeDirectory() + "/Applications/MachineBrowser.app",
            NSHomeDirectory() + "/machine-browser/browser-macos",
        ]
        for p in cands where FileManager.default.fileExists(atPath: p) {
            return URL(fileURLWithPath: p)
        }
        return nil
    }

    private var discoveredLinks: [ProjectLinkItem] {
        var seen = Set(savedLinks.map { $0.url.lowercased() })
        var out: [ProjectLinkItem] = []
        for item in serverDiscovered where seen.insert(item.url.lowercased()).inserted {
            out.append(item)
        }
        let re = try? NSRegularExpression(pattern: #"https?://[^\s<>"'\)\]]+"#, options: [.caseInsensitive])
        for t in sessionTasks.prefix(20) {
            let blob = [t.outcome, t.progress, t.need, t.quote].joined(separator: "\n")
            for slug in FileMentionLinker.extractHiveAppSlugs(from: blob) {
                let p = "/app/\(slug)"
                if seen.insert(p.lowercased()).inserted {
                    out.append(ProjectLinkItem(id: "disc-app:\(slug)", url: p, title: "App: \(slug)", saved: false))
                }
            }
            if t.hasView {
                let p = "/api/tasks/\(t.id)/view"
                if seen.insert(p.lowercased()).inserted {
                    out.append(ProjectLinkItem(id: "disc-view:\(t.id)", url: p, title: CalmRailModel.cleanTitle(t.title), saved: false))
                }
            }
            guard let re, !blob.isEmpty else { continue }
            let ns = blob as NSString
            for m in re.matches(in: blob, range: NSRange(location: 0, length: ns.length)) {
                var u = ns.substring(with: m.range)
                while let last = u.last, ".,;:!?".contains(last) { u.removeLast() }
                if u.contains("/api/") { continue }
                if seen.insert(u.lowercased()).inserted {
                    out.append(ProjectLinkItem(id: "disc:\(u)", url: u, title: "", saved: false))
                }
            }
        }
        return Array(out.prefix(12))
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
                s.rightPanelBrowserURL = next
                if mode == .machineCode { runMachineRender() }
            }
        }
        .onChange(of: s.rightPanelBrowserURL) { _, next in
            if !next.isEmpty && next != browser.currentURL {
                urlDraft = next
                browser.navigate(to: next)
            }
        }
    }

    private var toolbar: some View {
        VStack(spacing: 6) {
            HStack(spacing: 5) {
                navIcon("chevron.left", help: "Back", disabled: !browser.canGoBack) { browser.goBack() }
                navIcon("chevron.right", help: "Forward", disabled: !browser.canGoForward) { browser.goForward() }
                navIcon("arrow.clockwise", help: "Reload", disabled: false) {
                    if mode == .machineCode { runMachineRender() } else { browser.reload() }
                }
                TextField("Enter URL…", text: $urlDraft)
                    .textFieldStyle(.plain)
                    .font(Ink.metaFont)
                    .foregroundStyle(Ink.text)
                    .onSubmit { openURL(urlDraft) }
                    .padding(.horizontal, 8).frame(height: 26)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                Button {
                    let target = ProjectBrowserController.normalizedURLString(urlDraft.isEmpty ? browser.currentURL : urlDraft)
                    guard !target.isEmpty else { return }
                    saveLink(url: target, title: browser.pageTitle)
                } label: {
                    Image(systemName: currentIsSaved ? "bookmark.fill" : "bookmark")
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(currentIsSaved ? Ink.honey : Ink.muted)
                        .frame(width: 26, height: 26)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Bookmark link to project")
                Button {
                    if mode != .interactive { mode = .interactive }
                    browser.pickMode.toggle()
                } label: {
                    Image(systemName: "scope")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(browser.pickMode ? Ink.honey : Ink.muted)
                        .frame(width: 26, height: 26)
                        .background(browser.pickMode ? Ink.honeyBg : Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(browser.pickMode ? Ink.honey.opacity(0.5) : Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help(browser.pickMode ? "Cancel element picker" : "Pick element into composer")
                Button {
                    let target = ProjectBrowserController.normalizedURLString(browser.currentURL.isEmpty ? urlDraft : browser.currentURL)
                    if let u = URL(string: target) { NSWorkspace.shared.open(u) }
                } label: {
                    Image(systemName: "arrow.up.right.square")
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(browser.currentURL.isEmpty ? Ink.faint.opacity(0.45) : Ink.muted)
                        .frame(width: 26, height: 26)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().disabled(browser.currentURL.isEmpty).help("Open in default browser")
            }
            HStack(spacing: 6) {
                HStack(spacing: 2) {
                    modePill("Interactive", on: mode == .interactive) { mode = .interactive }
                    modePill("Machine Code", on: mode == .machineCode) {
                        mode = .machineCode
                        runMachineRender()
                    }
                }.padding(2).background(Ink.bg, in: Capsule())
                Spacer(minLength: 4)
                if browser.pickMode {
                    Text("Click an element on the page").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey).lineLimit(1)
                } else if browser.isLoading || machineLoading {
                    Spinner()
                }
                if let appURL = machineBrowserAppURL {
                    Button {
                        NSWorkspace.shared.open(appURL)
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "arrow.up.forward.app").font(.system(size: 10.5))
                            Text("Open MachineBrowser").font(Ink.metaFont(.medium))
                        }
                        .foregroundStyle(Ink.muted)
                        .padding(.horizontal, 8).frame(height: 24)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Open native MachineBrowser")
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
        if mode == .machineCode {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if machineLoading {
                        HStack(spacing: 8) {
                            Spinner()
                            Text("Rendering via Machine Code…").font(Ink.metaFont).foregroundStyle(Ink.muted)
                        }.padding(.top, 24).frame(maxWidth: .infinity)
                    } else if !machineError.isEmpty {
                        VStack(spacing: 10) {
                            Text(machineError).font(Ink.bodyFont).foregroundStyle(Ink.muted).multilineTextAlignment(.center)
                            Button("Retry") { runMachineRender() }.buttonStyle(Pill(primary: true))
                        }.padding(24).frame(maxWidth: .infinity)
                    } else if machineImage == nil && machineSummary.isEmpty {
                        VStack(spacing: 10) {
                            Text(urlDraft.isEmpty ? "Enter a URL above to render in Machine Code mode." : "Click Render to fetch a Machine Code snapshot.")
                                .font(Ink.bodyFont).foregroundStyle(Ink.faint).multilineTextAlignment(.center)
                            if !urlDraft.isEmpty {
                                Button("Render page") { runMachineRender() }.buttonStyle(Pill(primary: true))
                            }
                        }.padding(28).frame(maxWidth: .infinity)
                    } else {
                        if let img = machineImage {
                            Image(nsImage: img)
                                .resizable()
                                .scaledToFit()
                                .clipShape(RoundedRectangle(cornerRadius: 8))
                                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        }
                        if !machineSummary.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                Text("Layout summary").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                Text(machineSummary)
                                    .font(mono(11.5))
                                    .foregroundStyle(Ink.text)
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(10)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                            }
                        }
                    }
                }.padding(12)
            }.scrollIndicators(.never)
        } else if browser.currentURL.isEmpty {
            VStack(spacing: 10) {
                Image(systemName: "globe").font(.system(size: 24)).foregroundStyle(Ink.faint)
                Text("Project Browser").font(Ink.subheadFont).foregroundStyle(Ink.text)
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
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(disabled ? Ink.faint.opacity(0.45) : Ink.muted)
                .frame(width: 24, height: 26)
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
        }.buttonStyle(HandPlain()).handCursor().disabled(disabled).help(help)
    }

    private func modePill(_ title: String, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(Ink.metaFont(.medium))
                .foregroundStyle(on ? Ink.text : Ink.muted)
                .padding(.horizontal, 9).frame(height: 22)
                .background(on ? Ink.on : Color.clear, in: Capsule())
        }.buttonStyle(HandPlain()).handCursor()
    }

    private func openURL(_ raw: String) {
        let norm = ProjectBrowserController.normalizedURLString(raw)
        guard !norm.isEmpty else { return }
        urlDraft = norm
        s.rightPanelBrowserURL = norm
        if mode == .machineCode {
            browser.currentURL = norm
            runMachineRender()
        } else {
            browser.navigate(to: norm)
        }
    }

    private func syncProject() {
        if !s.rightPanelBrowserURL.isEmpty && browser.currentURL != s.rightPanelBrowserURL {
            urlDraft = s.rightPanelBrowserURL
            browser.navigate(to: s.rightPanelBrowserURL)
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
            if browser.currentURL.isEmpty, let first = savedLinks.first ?? discoveredLinks.first {
                openURL(first.url)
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

    private func runMachineRender() {
        let target = ProjectBrowserController.normalizedURLString(urlDraft.isEmpty ? browser.currentURL : urlDraft)
        guard !target.isEmpty else { machineError = "Enter a URL to render."; return }
        machineLoading = true
        machineError = ""
        Task {
            defer { machineLoading = false }
            guard let res = await s.api("POST", "/api/browser/machine-render", body: ["url": target], timeout: 30, silent: true) as? [String: Any] else {
                machineError = s.lastFailure.isEmpty ? "Machine Code renderer unavailable for this URL." : s.lastFailure
                return
            }
            if res["ok"] as? Bool == false {
                machineError = (res["error"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Machine Code renderer unavailable for this URL."
                return
            }
            if let b64 = (res["image_data_url"] as? String) ?? (res["image_base64"] as? String) ?? (res["png_base64"] as? String) ?? (res["image"] as? String) {
                let cleaned = b64.components(separatedBy: ",").last ?? b64
                if let d = Data(base64Encoded: cleaned), let img = NSImage(data: d) {
                    machineImage = img
                }
            } else if let imgUrl = (res["image_url"] as? String) ?? (res["url"] as? String),
                      imgUrl.hasPrefix("/api/"),
                      let d = await s.apiData("GET", imgUrl, silent: true),
                      let img = NSImage(data: d) {
                machineImage = img
            }
            if let sum = (res["layout_summary"] as? String) ?? (res["summary"] as? String) ?? (res["layout"] as? String) ?? (res["text"] as? String) {
                machineSummary = sum
            } else if let els = res["elements"] as? [[String: Any]], !els.isEmpty {
                machineSummary = els.prefix(30).compactMap { el in
                    let tag = el["tag"] as? String ?? "node"
                    let txt = (el["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    return txt.isEmpty ? tag : "\(tag): \(txt.prefix(80))"
                }.joined(separator: "\n")
            }
        }
    }
}
