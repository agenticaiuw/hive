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

// MARK: - Approvals (the floating guard, and Needs you)

// Locked-down HTML renderer so outbound email/announcement/media approvals show playable media and clickable links.
struct ApprovalHTMLPreview: NSViewRepresentable {
    let html, base, token: String
    nonisolated static let csp = "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data: https: http:; media-src data: blob: https: http:; font-src data:;\"><style>html,body{margin:0;padding:10px 12px;background:#0e0f12;color:#f3f4f6;font:13px/1.5 Inter,-apple-system,BlinkMacSystemFont,sans-serif;overflow-wrap:anywhere}body>div,body>section,body>article,body>main,body>header,body>table{border:0!important;box-shadow:none!important;outline:0!important}body>div:only-child,body>section:only-child,body>article:only-child,body>main:only-child{background:transparent!important;padding:0!important;margin:0!important}img{max-width:100%;height:auto;border-radius:6px}video,audio{max-width:100%;max-height:calc(100vh - 24px);border-radius:8px;display:block}video{background:#000}a{color:#5b9bf8}</style>"
    nonisolated static func rewriteHTML(_ html: String, base: String, token: String) -> String {
        let normalized = MediaSupport.normalizeMediaHTML(html)
        guard !base.isEmpty, let re = try? NSRegularExpression(pattern: #"(?i)\b(src|href|poster)\s*=\s*(["'])((?:/api/files/|/app/)[^"']*)\2"#) else { return normalized }
        let out = NSMutableString(string: normalized)
        for m in re.matches(in: normalized, range: NSRange(location: 0, length: out.length)).reversed() {
            let attr = out.substring(with: m.range(at: 1)), q = out.substring(with: m.range(at: 2)), raw = out.substring(with: m.range(at: 3)).replacingOccurrences(of: "&amp;", with: "&")
            guard let url = IdeStore.serverFileURL(for: raw, base: base, token: raw.range(of: #"(?:\?|&)key="#, options: .regularExpression) != nil ? "" : token) else { continue }
            out.replaceCharacters(in: m.range, with: "\(attr)=\(q)\(url.absoluteString.replacingOccurrences(of: "&", with: "&amp;"))\(q)")
        }
        return out as String
    }
    func makeCoordinator() -> NavBlock { NavBlock() }
    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration(); cfg.websiteDataStore = MediaSupport.sharedMediaDataStore; cfg.mediaTypesRequiringUserActionForPlayback = []; cfg.defaultWebpagePreferences.allowsContentJavaScript = false; cfg.preferences.isElementFullscreenEnabled = true
        let wv = WKWebView(frame: .zero, configuration: cfg); wv.navigationDelegate = context.coordinator; wv.uiDelegate = context.coordinator; wv.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { wv.underPageBackgroundColor = NSColor(Ink.bg) }
        return wv
    }
    func updateNSView(_ wv: WKWebView, context: Context) {
        let doc = Self.csp + Self.rewriteHTML(html, base: base, token: token), key = "\(base)\u{0}\(doc)"
        guard context.coordinator.loaded != key else { return }
        context.coordinator.loaded = key; wv.loadHTMLString(doc, baseURL: base.isEmpty ? nil : URL(string: base))
    }
    final class NavBlock: NSObject, WKNavigationDelegate, WKUIDelegate {
        var loaded = ""
        private static func openLink(_ url: URL) {
            let sc = (url.scheme ?? "").lowercased(); guard !sc.isEmpty, !["javascript", "about", "data"].contains(sc) else { return }
            Task { @MainActor in
                let s = IdeStore.shared, pq = url.path + (url.query.map { "?\($0)" } ?? "")
                let sameServer = (sc == "http" || sc == "https") && (s.node?.base).flatMap(URL.init).map { $0.host?.lowercased() == url.host?.lowercased() && $0.port == url.port } == true
                let isApi = url.path.hasPrefix("/api/") || url.path.hasPrefix("/app/")
                let target = (isApi && (sc == "applewebdata" || (sameServer && !(url.query ?? "").contains("key=")))) ? pq : url.absoluteString
                s.openHiveTarget(target)
                if sc == "hive" { (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow() }
            }
        }
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            if action.navigationType == .linkActivated { if let url = action.request.url { Self.openLink(url) }; decisionHandler(.cancel); return }
            decisionHandler(action.navigationType == .other ? .allow : .cancel)
        }
        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let url = action.request.url { Self.openLink(url) }; return nil
        }
    }
}

// One thing waiting on you: flexible consequence-labeled decision overlay with exact rendered outbound preview when sending/publishing.
struct ApprovalCard: View {
    let a: ApprovalItem
    @ObservedObject var s: IdeStore
    @ObservedObject private var hud = ApprovalHUD.shared
    @State private var comment = ""
    @State private var sending = false
    @State private var showComment = false
    @State private var actionError = ""

    private func send(_ action: String, alwaysAllow: Bool = false) {
        let note = comment.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sending && (action != "comment" || !note.isEmpty) else { return }
        sending = true
        Task {
            actionError = ""
            if await s.decide(a, action: action, comment: note, alwaysAllow: alwaysAllow) {
                comment = ""
                if action == "comment" { showComment = false }
                hud.expandedReview = false
            } else {
                actionError = "Couldn’t reach Hive Server — try again."
                s.flash("Couldn’t send approval decision — check connection.")
            }
            sending = false
        }
    }

    var body: some View {
        let detail = a.cleanDetail, preview = a.outboundPreview, isFull = hud.expandedReview
        let mediaSource = [preview?.html ?? "", preview?.body ?? "", a.detail ?? "", a.targetUrl].joined(separator: " ")
        let hasMedia = mediaSource.range(of: #"<(?:video|audio|img|source)\b|\.(?:mp4|mov|m4v|webm|mp3|m4a|wav|png|jpe?g|webp|gif)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
        let canFullReview = preview?.hasHtml == true || (preview?.body.count ?? 0) > 200 || (detail?.count ?? 0) > 240 || hasMedia
        let basePreviewH = ApprovalHUD.htmlPreviewHeight(expanded: isFull, screenFrame: ApprovalHUD.activeScreenFrame)
        let compactHtmlH: CGFloat = !hasMedia && (preview?.html.count ?? 0) < 420 ? 96 : 170
        let htmlH = isFull ? max(220, basePreviewH - (showComment ? 44 : 0)) : compactHtmlH
        let linkedTask = a.taskId > 0 ? s.allTasks.first(where: { $0.id == a.taskId }) : nil
        let explicitProj = a.project.trimmingCharacters(in: .whitespacesAndNewlines)
        let folderBase = a.folder.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map(String.init) ?? ""
        let linkedProj = linkedTask.map { IdeStore.canonicalProjectSlug($0.project, projects: s.projects) }.flatMap { $0.isEmpty ? nil : IdeStore.projectLabel(for: $0, projects: s.projects) } ?? ""
        let projLbl = !explicitProj.isEmpty ? explicitProj : (!folderBase.isEmpty ? folderBase : (!linkedProj.isEmpty ? linkedProj : a.contextProjectLabel))
        let rawSubj = !a.taskTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? a.taskTitle.trimmingCharacters(in: .whitespacesAndNewlines) : (linkedTask.map { IdeStore.cleanTaskTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? a.agentName.trimmingCharacters(in: .whitespacesAndNewlines))
        let subjLbl = (!rawSubj.isEmpty && rawSubj.caseInsensitiveCompare(projLbl) != .orderedSame && rawSubj.caseInsensitiveCompare(a.cleanSummary) != .orderedSame) ? rawSubj : ""
        let purposeText = a.cleanPurpose
        VStack(alignment: .leading, spacing: 10) {
            if !projLbl.isEmpty || !subjLbl.isEmpty {
                HStack(spacing: 6) {
                    if !projLbl.isEmpty {
                        Text(projLbl).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.muted).lineLimit(1).fixedSize(horizontal: true, vertical: false)
                    }
                    if !projLbl.isEmpty && !subjLbl.isEmpty {
                        Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    }
                    if !subjLbl.isEmpty {
                        Text(subjLbl).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.tail)
                    }
                    Spacer(minLength: 0)
                }
            }
            HStack(alignment: .top, spacing: 8) {
                Text(a.cleanSummary).font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.text).lineLimit(3).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                if canFullReview || isFull || a.taskId > 0 { HStack(spacing: 6) {
                    if canFullReview || isFull {
                        Button { hud.expandedReview.toggle() } label: {
                            HStack(spacing: 4) { Image(systemName: isFull ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right").font(.system(size: 11.5, weight: .semibold)); Text(isFull ? "Compact" : "Expand") }
                                .font(Ink.metaFont(.medium)).foregroundStyle(isFull ? Ink.onHoney : Ink.link).padding(.horizontal, 9).padding(.vertical, 5)
                                .background(isFull ? Ink.honey : Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(isFull ? Ink.honey : Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().help(isFull ? "Return to compact popup" : "Expand preview")
                    }
                    if a.taskId > 0 {
                        Button {
                            hud.expandedReview = false
                            s.requestOpenTaskOverlay(a.taskId)
                            (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow()
                        } label: {
                            HStack(spacing: 4) { Text("Open task"); Image(systemName: "arrow.up.right").font(.system(size: 11.5, weight: .semibold)) }
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.link).padding(.horizontal, 9).padding(.vertical, 5)
                                .background(Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Inspect requesting task in Hive")
                    }
                } }
            }
            if !purposeText.isEmpty {
                Text(purposeText).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(3).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
            }
            if let preview {
                VStack(alignment: .leading, spacing: 0) {
                    if preview.hasHeaders {
                        VStack(alignment: .leading, spacing: 5) {
                            if !preview.recipients.isEmpty {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("To").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint).frame(width: 48, alignment: .leading)
                                    Text(preview.recipients).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(2).textSelection(.enabled)
                                }
                            }
                            if !preview.cc.isEmpty {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("Cc").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint).frame(width: 48, alignment: .leading)
                                    Text(preview.cc).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled)
                                }
                            }
                            if !preview.bcc.isEmpty {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("Bcc").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint).frame(width: 48, alignment: .leading)
                                    Text(preview.bcc).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled)
                                }
                            }
                            if !preview.subject.isEmpty {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("Subject").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint).frame(width: 48, alignment: .leading)
                                    Text(preview.subject).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.text).lineLimit(3).textSelection(.enabled)
                                }
                            }
                        }
                        .padding(.horizontal, 12).padding(.vertical, 9)
                        if preview.hasHtml || !preview.body.isEmpty { Hair() }
                    }
                    if preview.hasHtml {
                        ApprovalHTMLPreview(html: preview.html, base: s.node?.base ?? "", token: s.node?.token ?? "")
                            .frame(height: htmlH)
                    } else if !preview.body.isEmpty {
                        let isLongBody = preview.body.count > 220 || preview.body.filter({ $0 == "\n" }).count >= 6
                        Group {
                            if isLongBody {
                                ScrollView {
                                    Text(preview.body).font(Ink.bodyFont).foregroundStyle(Ink.text).lineSpacing(4).textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }.scrollIndicators(.never).frame(maxHeight: isFull ? min(440, htmlH) : 176).fixedSize(horizontal: false, vertical: true).clipped()
                            } else {
                                Text(preview.body).font(Ink.bodyFont).foregroundStyle(Ink.text).lineSpacing(4).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(12)
                    }
                }
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 10))
                .clipShape(RoundedRectangle(cornerRadius: 10))
            } else if let detail, !detail.isEmpty {
                ScrollView {
                    Text(detail).font(mono(12)).foregroundStyle(Ink.muted).lineSpacing(3).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                }
                .scrollIndicators(.never)
                .frame(maxHeight: isFull ? min(440, basePreviewH) : 180).fixedSize(horizontal: false, vertical: true)
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 10))
                .clipShape(RoundedRectangle(cornerRadius: 10))
            }
            if a.rescue && (!a.targetApp.isEmpty || !a.targetUrl.isEmpty) {
                Button(a.targetApp.isEmpty ? "Open page" : "Jump to \(a.targetApp)") { s.jump(a) }.buttonStyle(Pill())
            }
            HStack(spacing: 8) {
                Button(a.primaryActionLabel(hasEdits: false)) { send("approve") }
                    .buttonStyle(Pill(primary: true)).fixedSize()
                Button("Comment") {
                    showComment.toggle()
                    if showComment { ApprovalHUD.shared.focusForTyping() }
                }.buttonStyle(Pill()).fixedSize().help("Send feedback to the agent and dismiss this popup")
                Button("Ignore") { send("ignore") }.buttonStyle(Pill()).fixedSize().help("Decline this action and dismiss this popup")
                Spacer(minLength: 0)
            }
            if showComment {
                HStack(spacing: 8) {
                    Field(prompt: "Steer this task…", text: $comment) { send("comment") }
                    Button("Send") { send("comment") }.buttonStyle(Pill(primary: true))
                        .disabled(comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if !actionError.isEmpty {
                Text(actionError).font(Ink.metaFont(.medium)).foregroundStyle(Ink.alert)
            }
        }.disabled(sending)
        .padding(14).frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.strong))
    }
}

struct ApprovalStack: View {
    let items: [ApprovalItem]
    @ObservedObject private var hud = ApprovalHUD.shared
    @State private var index = 0
    var body: some View {
        let safeIdx = min(max(0, index), max(0, items.count - 1))
        let current = items.indices.contains(safeIdx) ? items[safeIdx] : nil
        let wide = current?.outboundPreview?.hasHtml == true
        let width = ApprovalHUD.sheetWidth(expanded: hud.expandedReview, hasHtml: wide, screenFrame: ApprovalHUD.activeScreenFrame)
        VStack(alignment: .trailing, spacing: 8) {
            if let current { ApprovalCard(a: current, s: IdeStore.shared).id(current.id) }
            if items.count > 1 {
                HStack(spacing: 8) {
                    Text("\(safeIdx + 1) of \(items.count) approvals").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Spacer(minLength: 4)
                    Button { index = (safeIdx - 1 + items.count) % items.count } label: { Image(systemName: "chevron.left").font(.system(size: 13.5, weight: .semibold)).frame(width: 30, height: 30).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Previous approval")
                    Button { index = (safeIdx + 1) % items.count } label: { Image(systemName: "chevron.right").font(.system(size: 13.5, weight: .semibold)).frame(width: 30, height: 30).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Next approval")
                }
                .padding(.horizontal, 12).padding(.vertical, 6)
                .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
            }
        }
        .frame(width: width).fixedSize(horizontal: false, vertical: true)
        .font(Ink.bodyFont).foregroundStyle(Ink.text).environment(\.colorScheme, .dark)
        .onChange(of: items.map(\.id)) { _, _ in if index >= items.count { index = 0 } }
        .onChange(of: current?.id ?? "") { _, newId in hud.syncActiveApproval(newId) }
        .onAppear { hud.syncActiveApproval(current?.id ?? "") }
        .onGeometryChange(for: CGSize.self) { $0.size } action: { ApprovalHUD.shared.position(size: $0) }
    }
}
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
// Nonactivating floating bar showing live work/thinking dialogue and a Take Back button + ⌃⌥⎋ hotkey.
@MainActor
final class MacControlIndicator {
    static let shared = MacControlIndicator()
    nonisolated static let revokePath = NSHomeDirectory() + "/.hive/control-revoke"
    nonisolated static let activePath = NSHomeDirectory() + "/.hive/control-active"
    private var observer: NSObjectProtocol?
    private var panel: NSPanel?
    private var expiry: Timer?
    private var dismissal: Timer?
    private var dialogueTimer: Timer?
    private var syncTimer: Timer?
    private var globalKeyMon: Any?
    private var localKeyMon: Any?
    private var isActive = false
    private var isQuiet = false
    private var activeLabel = ""
    private var currentDeadline: TimeInterval = 0
    private var lastStatusText = "You can use your Mac again"

    nonisolated static func isTakeBackShortcut(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Bool {
        keyCode == 53 && flags.intersection([.control, .option, .command, .shift]) == [.control, .option]
    }

    nonisolated static func writeRevokeMarker(at path: String = revokePath, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? "\(nowMs)\n".write(to: url, atomically: true, encoding: .utf8)
    }

    nonisolated static func parseSignal(_ raw: String?) -> (deadline: TimeInterval?, quiet: Bool, label: String) {
        let s = (raw ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return (nil, false, "") }
        let parts = s.split(separator: "|", maxSplits: 2)
        let mode = parts.count > 1 ? String(parts[1]) : ""
        let label = parts.count > 2 ? String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines) : ""
        let quiet = mode == "quiet" || mode == "app"
        return (quiet ? nil : TimeInterval(parts[0]), quiet, label)
    }

    nonisolated static func transition(wasActive: Bool, wasQuiet: Bool = false, deadline: TimeInterval?, now: TimeInterval) -> (active: Bool, showToast: Bool) {
        let active = deadline.map { $0 > now } ?? false
        return (active, active || (wasActive && !wasQuiet))
    }

    func start() {
        observer = DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.control"), object: nil, queue: .main
        ) { notification in
            let sig = Self.parseSignal(notification.object as? String)
            Task { @MainActor in self.update(sig.deadline, quiet: sig.quiet, label: sig.label) }
        }
        syncFromDisk()
        syncTimer?.invalidate()
        syncTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { _ in
            Task { @MainActor in MacControlIndicator.shared.syncFromDisk() }
        }
    }

    private func syncFromDisk() {
        let sig = Self.parseSignal(try? String(contentsOfFile: Self.activePath, encoding: .utf8))
        let now = Date().timeIntervalSince1970
        if let d = sig.deadline, d > now {
            if !isActive || abs(d - currentDeadline) > 1.5 || isQuiet != sig.quiet || activeLabel != sig.label { update(d, quiet: sig.quiet, label: sig.label) }
            else { panel?.orderFrontRegardless() }
        } else if isActive { update(nil, quiet: isQuiet) }
    }

    func refreshDialogue() {
        guard isActive else { return }
        render(active: true, statusText: lastStatusText)
    }

    func takeBackControl() {
        Self.writeRevokeMarker()
        try? FileManager.default.removeItem(atPath: Self.activePath)
        guard isActive else { panel?.orderOut(nil); return }
        isQuiet = false
        lastStatusText = "You took back control"
        update(nil, quiet: false, statusText: "You took back control")
    }

    private func stopMonitors() {
        dialogueTimer?.invalidate(); dialogueTimer = nil
        if let m = globalKeyMon { NSEvent.removeMonitor(m); globalKeyMon = nil }
        if let m = localKeyMon { NSEvent.removeMonitor(m); localKeyMon = nil }
    }

    private func startMonitors() {
        stopMonitors()
        globalKeyMon = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
            }
        }
        localKeyMon = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
                return nil
            }
            return e
        }
        dialogueTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { _ in
            Task { @MainActor in
                IdeStore.shared.refreshState()
                MacControlIndicator.shared.refreshDialogue()
            }
        }
    }

    private func render(active: Bool, statusText: String) {
        let width: CGFloat = active ? 460 : 360
        let height: CGFloat = active ? 82 : 54
        let window = panel ?? MacControlPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                                      styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel = window
        window.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.statusWindow)) + 1)
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        window.hidesOnDeactivate = false; window.canHide = false
        window.isOpaque = false; window.backgroundColor = .clear
        window.hasShadow = true; window.ignoresMouseEvents = !active
        window.setContentSize(NSSize(width: width, height: height))
        if active {
            let line = activeLabel.isEmpty ? "Controlling Mac…" : activeLabel
            window.contentView = NSHostingView(rootView:
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 10) {
                        Image(systemName: "cursorarrow").foregroundStyle(Ink.honey)
                        Text("Hive is using mouse & keyboard")
                            .font(Ink.bodyFont(.semibold)).foregroundStyle(Color.white).lineLimit(1)
                        Spacer(minLength: 6)
                        Button { [weak self] in
                            self?.takeBackControl()
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "hand.raised.fill").font(.system(size: 11, weight: .semibold))
                                Text("Take back").font(Ink.metaFont(.semibold))
                                Text("⌃⌥⎋").font(mono(10.5))
                                    .padding(.horizontal, 4.5).padding(.vertical, 1)
                                    .background(Color.black.opacity(0.24), in: RoundedRectangle(cornerRadius: 4))
                            }
                            .foregroundStyle(Color.white)
                            .padding(.horizontal, 10).padding(.vertical, 5)
                            .background(Color.red.opacity(0.88), in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Text(line)
                        .font(Ink.metaFont)
                        .foregroundStyle(Color.white.opacity(0.85))
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .frame(width: width, height: height)
                .background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        } else {
            window.contentView = NSHostingView(rootView:
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill")
                    Text(statusText).font(Ink.bodyFont(.semibold))
                }.foregroundStyle(Color.green)
                    .frame(width: width, height: height).background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        }
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(NSEvent.mouseLocation) }) ?? NSScreen.main ?? NSScreen.screens.first {
            let frame = screen.visibleFrame
            window.setFrameOrigin(NSPoint(x: frame.midX - width / 2, y: frame.maxY - height - 16))
        }
        window.orderFrontRegardless()
    }

    private func update(_ deadline: TimeInterval?, quiet: Bool = false, label: String = "", statusText: String = "You can use your Mac again") {
        expiry?.invalidate(); dismissal?.invalidate()
        let t = Self.transition(wasActive: isActive, wasQuiet: isQuiet, deadline: deadline, now: Date().timeIntervalSince1970)
        isActive = t.active
        if t.active {
            isQuiet = quiet; activeLabel = label; currentDeadline = deadline ?? 0
            lastStatusText = "You can use your Mac again"
            startMonitors()
        } else {
            isQuiet = false; activeLabel = ""; currentDeadline = 0
            stopMonitors()
            guard t.showToast else { panel?.orderOut(nil); return }
        }
        render(active: t.active, statusText: statusText)
        if let deadline, t.active {
            expiry = Timer.scheduledTimer(withTimeInterval: max(0.1, deadline - Date().timeIntervalSince1970), repeats: false) { _ in
                Task { @MainActor in self.update(nil, quiet: self.isQuiet) }
            }
        } else {
            dismissal = Timer.scheduledTimer(withTimeInterval: 4, repeats: false) { _ in
                Task { @MainActor in self.panel?.orderOut(nil) }
            }
        }
    }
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
