import AppKit
import Foundation
import SwiftUI
import WebKit

// MARK: - Media Readiness Support (First-Play Audio/Video Normalization & Sandboxed Media Store)

enum MediaSupport {
    static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    static let appLock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: https: wss: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    private static let keyedFileRegex = try? NSRegularExpression(pattern: #"^/api/files/[0-9a-fA-F]{64}/.+?"#)
    private static let mediaAttrRegex = try? NSRegularExpression(pattern: #"(?i)\b(src|poster|href)\s*=\s*(["'])(/api/files/[^"']*)\2"#)
    nonisolated private static let mediaTagRegex = try? NSRegularExpression(pattern: #"(?is)<(video|audio)(?=[\s>/])([^>]*)>"#)
    nonisolated private static let preloadAttrRegex = try? NSRegularExpression(pattern: #"(?is)(?:^|\s)\bpreload(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?(?=$|\s)"#)

    /// Upgrade `<video>`/`<audio>` tags to `preload="auto"` (+ `playsinline` on `<video>`) so WebKit builds the
    /// AudioRenderPipeline/AudioQueue before the user clicks Play instead of racing cold session arbitration inside play().
    nonisolated static func normalizeMediaHTML(_ html: String) -> String {
        guard let re = mediaTagRegex else { return html }
        let out = NSMutableString(string: html)
        for m in re.matches(in: html, range: NSRange(location: 0, length: out.length)).reversed() {
            let tag = out.substring(with: m.range(at: 1))
            var attrs = out.substring(with: m.range(at: 2))
            let selfClosed = attrs.hasSuffix("/")
            if selfClosed { attrs.removeLast() }
            if let pm = preloadAttrRegex?.firstMatch(in: attrs, range: NSRange(attrs.startIndex..., in: attrs)) {
                var val = ""
                for gi in 1...3 {
                    if let r = Range(pm.range(at: gi), in: attrs) { val = String(attrs[r]).trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); break }
                }
                if val.isEmpty || val == "metadata" || val == "none", let fullR = Range(pm.range, in: attrs) {
                    let lead = attrs[fullR].first?.isWhitespace == true ? " " : ""
                    attrs.replaceSubrange(fullR, with: "\(lead)preload=\"auto\"")
                }
            } else {
                attrs += " preload=\"auto\""
            }
            if tag.lowercased() == "video" && attrs.range(of: #"(?is)\bplaysinline\b"#, options: .regularExpression) == nil {
                attrs += " playsinline"
            }
            out.replaceCharacters(in: m.range, with: "<\(tag)\(attrs)\(selfClosed ? "/" : "")>")
        }
        return out as String
    }

    private static func exactOrigin(from serverBase: String) -> String {
        guard let comps = URLComponents(string: serverBase.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = comps.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = comps.host, !host.isEmpty else { return "" }
        let hostFmt = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
        if let port = comps.port { return "\(scheme)://\(hostFmt):\(port)" }
        return "\(scheme)://\(hostFmt)"
    }

    /// Rewrite relative `/api/files/...` media/links to direct server URLs so AVFoundation can stream
    /// `<video>`/`<audio>` natively over HTTP/HTTPS Range/206 instead of failing on custom schemes.
    static func prepareMediaDoc(_ raw: Data, serverBase: String, token: String, appMode: Bool) -> Data {
        var csp = appMode ? appLock : lock
        let cleanBase = serverBase.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let origin = exactOrigin(from: cleanBase)
        if !origin.isEmpty {
            let allowFiles = "\(origin)/api/files/"
            for directive in ["frame-src hive-view:", "img-src data: blob: https: hive-view:", "img-src data: blob: hive-view:", "media-src data: blob: https: hive-view:", "media-src data: blob: hive-view:"] {
                if csp.contains(directive) {
                    csp = csp.replacingOccurrences(of: directive, with: "\(directive) \(allowFiles)")
                }
            }
        }
        guard var html = String(data: raw, encoding: .utf8) else { return Data(csp.utf8) + raw }
        html = normalizeMediaHTML(html)
        if !cleanBase.isEmpty, let attrRe = mediaAttrRegex {
            let matches = attrRe.matches(in: html, range: NSRange(html.startIndex..., in: html))
            for m in matches.reversed() {
                guard let pathR = Range(m.range(at: 3), in: html) else { continue }
                let rawPath = String(html[pathR])
                let hasFileKey = keyedFileRegex?.firstMatch(in: rawPath, range: NSRange(rawPath.startIndex..., in: rawPath)) != nil
                let replacement: String? = hasFileKey ? "\(cleanBase)\(rawPath)" : IdeStore.serverFileURL(for: rawPath, base: cleanBase, token: token)?.absoluteString
                if let replacement { html.replaceSubrange(pathR, with: replacement) }
            }
        }
        return Data((csp + html).utf8)
    }

    static let mediaScript = #"""
    (()=>{if(window.__hiveMediaReady)return;window.__hiveMediaReady=1;const prime=el=>{if(!el||el.nodeType!==1)return;const t=el.tagName;if(t!=='VIDEO'&&t!=='AUDIO'){el.querySelectorAll?.('video,audio').forEach(prime);return;}const p=(el.getAttribute('preload')||'').toLowerCase();if(!p||p==='metadata'||p==='none'){el.setAttribute('preload','auto');el.preload='auto';if(el.readyState===0&&el.networkState===0&&(el.currentSrc||el.getAttribute('src')||el.querySelector('source')))try{el.load();}catch{}}if(t==='VIDEO'&&!el.hasAttribute('playsinline')){el.setAttribute('playsinline','');el.playsInline=true;}};const run=()=>document.querySelectorAll('video,audio').forEach(prime);if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',run,{once:true});else run();new MutationObserver(ms=>{for(const m of ms)for(const n of m.addedNodes)prime(n);}).observe(document.documentElement||document,{childList:true,subtree:true});document.addEventListener('play',e=>{const el=e.target;if(!el||(el.tagName!=='VIDEO'&&el.tagName!=='AUDIO'))return;if((el.getAttribute('preload')||'').toLowerCase()!=='auto'){el.setAttribute('preload','auto');el.preload='auto';}},true);})();
    """#
}

// MARK: - Floating Approval & Update HUD Controllers

final class ApprovalHUDPanel: QuickBarPanel, VoiceOverlayExemptPanel {}
final class UpdateIndicatorPanel: NSPanel, VoiceOverlayExemptPanel {}
final class MacControlPanel: NSPanel, VoiceOverlayExemptPanel {}

// Top-right by default without taking focus, with optional centered Full review sheet inside this single canonical surface.
@MainActor
final class ApprovalHUD: ObservableObject {
    static let shared = ApprovalHUD()
    @Published var expandedReview = false { didSet { guard oldValue != expandedReview else { return }; animateNext = true; DispatchQueue.main.async { [weak self] in guard let self, self.animateNext, let host = self.host else { return }; self.position(size: host.fittingSize) } } }
    private var panel: NSPanel?; private var host: FirstClickHostingView<ApprovalStack>?; private var activeId = ""; private var animateNext = false

    static var activeScreenFrame: NSRect { shared.panel?.screen?.visibleFrame ?? NSScreen.main?.visibleFrame ?? NSScreen.screens.first?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900) }
    nonisolated static func sheetWidth(expanded: Bool, hasHtml: Bool, screenFrame f: NSRect) -> CGFloat { expanded ? max(480, min(780, f.width - 64)) : (hasHtml ? 480 : 420) }
    nonisolated static func htmlPreviewHeight(expanded: Bool, screenFrame f: NSRect) -> CGFloat { expanded ? max(280, min(540, floor(f.height * 0.56))) : 170 }
    nonisolated static func panelFrame(size: CGSize, expanded: Bool, screenFrame f: NSRect) -> NSRect {
        let w = min(size.width, max(320, f.width - 32)), h = min(size.height, max(240, floor(f.height * (expanded ? 0.82 : 0.90))))
        return expanded ? NSRect(x: round(f.midX - w / 2), y: round(f.midY - h / 2), width: w, height: h) : NSRect(x: round(f.maxX - w - 16), y: round(f.maxY - h - 16), width: w, height: h)
    }
    func syncActiveApproval(_ id: String) { if !activeId.isEmpty && activeId != id { expandedReview = false }; activeId = id }
    func update(_ pending: [ApprovalItem]) {
        guard !pending.isEmpty else { expandedReview = false; activeId = ""; panel?.orderOut(nil); return }
        if !activeId.isEmpty && !pending.contains(where: { $0.id == activeId }) { expandedReview = false }
        if let host { host.rootView = ApprovalStack(items: pending) } else {
            let p = ApprovalHUDPanel(contentRect: NSRect(x: 0, y: 0, width: 420, height: 160), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = true; p.hidesOnDeactivate = false
            let h = FirstClickHostingView(rootView: ApprovalStack(items: pending)); p.contentView = h; panel = p; host = h
        }
        guard let panel, let host else { return }
        host.layoutSubtreeIfNeeded()
        position(size: host.fittingSize); panel.orderFrontRegardless()
    }
    func focusForTyping() { guard let panel, panel.isVisible else { return }; NSApp.activate(ignoringOtherApps: true); panel.makeKeyAndOrderFront(nil) }
    func position(size: CGSize) {
        guard let panel, size.width > 0, size.height > 0 else { return }
        let target = Self.panelFrame(size: size, expanded: expandedReview, screenFrame: Self.activeScreenFrame), anim = animateNext; animateNext = false
        if anim { NSAnimationContext.runAnimationGroup { ctx in ctx.duration = 0.18; ctx.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut); panel.animator().setFrame(target, display: true) } } else { panel.setFrame(target, display: true) }
    }
    func resize(_ size: CGSize) { position(size: size) }
}

// Built-in floating prompt when a newer Hive.app is installed on disk, matching the Mac control overlay.
@MainActor
final class AppUpdateIndicator {
    static let shared = AppUpdateIndicator()
    private var panel: NSPanel?
    private var timer: Timer?
    private var observers: [NSObjectProtocol] = []
    private var dismissedVersion = ""
    private var shownStateKey = ""
    private var relaunching = false
    private var pendingAutoRelaunch: DispatchWorkItem?

    nonisolated static func pendingVersion(running: String, disk: String, dismissed: String) -> String? {
        let r = running.trimmingCharacters(in: .whitespacesAndNewlines)
        let d = disk.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !r.isEmpty, !d.isEmpty, d != r, d != dismissed else { return nil }
        return d
    }

    nonisolated static func readBundleVersion(at appPath: String) -> String {
        let plist = URL(fileURLWithPath: appPath).appendingPathComponent("Contents/Info.plist")
        guard let dict = NSDictionary(contentsOf: plist) else { return "" }
        return (dict["CFBundleShortVersionString"] as? String) ?? (dict["CFBundleVersion"] as? String) ?? ""
    }

    nonisolated static func shouldAutoRelaunch(appActive: Bool, hasKeyWindow: Bool, voiceBusy: Bool, hasOpenWindow: Bool = false, newerAvailable: Bool = false) -> Bool {
        !appActive && !hasKeyWindow && !hasOpenWindow && !voiceBusy && !newerAvailable
    }

    nonisolated static func primaryActionTitle(newerAvailable: Bool, installing: Bool) -> String {
        installing ? "Installing…" : (newerAvailable ? "Install to Update" : "Restart to Update")
    }

    nonisolated static func headlineText(version: String, newerAvailable: Bool, installing: Bool, stagedPending: Bool = false) -> String {
        if installing { return "Installing newest Hive update…" }
        if newerAvailable { return "Newer Hive update available" }
        return stagedPending ? "Hive update is ready" : "Hive \(version) is ready"
    }

    nonisolated static func transition(wasActive: Bool, deadline: TimeInterval?, now: TimeInterval) -> (active: Bool, showToast: Bool) {
        let active = deadline.map { $0 > now } ?? false
        return (active, active || wasActive)
    }

    func start() {
        let bundlePath = Bundle.main.bundleURL.standardizedFileURL.path
        guard bundlePath == HiveInstance.installedApp else { return }
        let running = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
            ?? (Bundle.main.infoDictionary?["CFBundleVersion"] as? String) ?? ""
        let check: @MainActor () -> Void = { [weak self] in
            guard let self, !self.relaunching else { return }
            let disk = Self.readBundleVersion(at: HiveInstance.installedApp)
            if let version = Self.pendingVersion(running: running, disk: disk, dismissed: self.dismissedVersion) {
                let canAuto = {
                    let newer = IdeStore.shared.macUpdateAvailable || IdeStore.shared.macUpdateInstalling
                    let hasKey = NSApp.windows.contains { $0.isVisible && $0.isKeyWindow && $0 !== self.panel }
                    let hasOpen = NSApp.windows.contains { ($0.isVisible || $0.isMiniaturized) && $0 !== self.panel && $0.canBecomeMain }
                    return Self.shouldAutoRelaunch(appActive: NSApp.isActive, hasKeyWindow: hasKey, voiceBusy: VoiceEngine.shared.target != nil, hasOpenWindow: hasOpen, newerAvailable: newer)
                }
                if canAuto() {
                    if self.pendingAutoRelaunch == nil {
                        let work = DispatchWorkItem { [weak self] in
                            Task { @MainActor in
                                guard let self, !self.relaunching else { return }
                                self.pendingAutoRelaunch = nil
                                if canAuto() { self.relaunch() }
                            }
                        }
                        self.pendingAutoRelaunch = work
                        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5, execute: work)
                    }
                } else {
                    self.pendingAutoRelaunch?.cancel(); self.pendingAutoRelaunch = nil
                    let newer = IdeStore.shared.macUpdateAvailable || IdeStore.shared.macUpdateInstalling
                    self.show(version: version, newerAvailable: newer, installing: IdeStore.shared.macUpdateInstalling, stagedPending: IdeStore.shared.macUpdateStaged)
                }
            } else if disk == running {
                self.pendingAutoRelaunch?.cancel()
                self.pendingAutoRelaunch = nil
                self.hide()
            }
        }
        observers.append(DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.quitForReplace"), object: nil, queue: .main
        ) { [weak self] note in
            if let sender = note.object as? String, sender == "\(ProcessInfo.processInfo.processIdentifier)" { return }
            Task { @MainActor in
                self?.relaunching = true
                self?.pendingAutoRelaunch?.cancel()
                self?.pendingAutoRelaunch = nil
                self?.hide()
            }
        })
        observers.append(DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.update"), object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        observers.append(NotificationCenter.default.addObserver(
            forName: Notification.Name("app.hive.mac.updateState"), object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        observers.append(NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        observers.append(NotificationCenter.default.addObserver(
            forName: NSApplication.didResignActiveNotification, object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        timer = Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { _ in
            Task { @MainActor in check() }
        }
        check()
    }

    private func show(version: String, newerAvailable: Bool = false, installing: Bool = false, stagedPending: Bool = false) {
        let stateKey = "\(version)|\(newerAvailable)|\(installing)|\(stagedPending)"
        guard shownStateKey != stateKey || panel?.isVisible != true else { return }
        shownStateKey = stateKey
        let window = panel ?? UpdateIndicatorPanel(
            contentRect: NSRect(x: 0, y: 0, width: 420, height: 56),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false
        )
        panel = window
        window.level = .floating
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.isOpaque = false; window.backgroundColor = .clear; window.hidesOnDeactivate = false
        window.hasShadow = true; window.ignoresMouseEvents = false
        let actionTitle = Self.primaryActionTitle(newerAvailable: newerAvailable, installing: installing)
        let headline = Self.headlineText(version: version, newerAvailable: newerAvailable, installing: installing, stagedPending: stagedPending)
        window.contentView = NSHostingView(rootView:
            HStack(spacing: 12) {
                Image(systemName: "arrow.down.circle.fill").foregroundStyle(Ink.honey)
                Text(headline).font(Ink.bodyFont(.semibold)).foregroundStyle(Color.white).lineLimit(1)
                Spacer(minLength: 4)
                Button("Later") { [weak self] in
                    self?.dismissedVersion = version
                    self?.hide()
                }.buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Color.white.opacity(0.75))
                Button(actionTitle) { [weak self] in
                    if newerAvailable || installing {
                        IdeStore.shared.installMacApp()
                        self?.show(version: version, newerAvailable: true, installing: IdeStore.shared.macUpdateInstalling, stagedPending: IdeStore.shared.macUpdateStaged)
                    } else {
                        self?.relaunch()
                    }
                }.buttonStyle(HandPlain()).font(Ink.metaFont(.semibold)).foregroundStyle(Color.black)
                    .padding(.horizontal, 10).padding(.vertical, 5).background(Ink.honey, in: Capsule())
                    .disabled(installing)
            }.padding(.horizontal, 14)
                .frame(width: 420, height: 56).background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
        )
        if let screen = NSScreen.main {
            let frame = screen.visibleFrame
            window.setFrameOrigin(NSPoint(x: frame.midX - 210, y: frame.maxY - 72))
        }
        window.orderFrontRegardless()
    }

    private func hide() {
        shownStateKey = ""
        panel?.orderOut(nil)
    }

    private func relaunch() {
        guard !relaunching else { return }
        if IdeStore.shared.macUpdateStaged {
            relaunching = true
            pendingAutoRelaunch?.cancel()
            pendingAutoRelaunch = nil
            hide()
            IdeStore.shared.restartToApplyMacUpdate()
            return
        }
        relaunching = true
        pendingAutoRelaunch?.cancel()
        pendingAutoRelaunch = nil
        hide()
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        p.arguments = ["-g", "-n", HiveInstance.installedApp, "--args", "--replace", "--background"]
        try? p.run()
    }
}
