import AppKit
import Foundation
import SwiftUI
import WebKit

// MARK: - Approvals Views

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
                                .background(isFull ? Ink.honey : Ink.hover, in: Capsule())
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
                                .background(Ink.hover, in: Capsule())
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
