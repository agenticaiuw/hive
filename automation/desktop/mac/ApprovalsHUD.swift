import AppKit
import Foundation
import SwiftUI
import WebKit
// MARK: - Approvals (the floating guard, and Needs you)

// Locked-down HTML renderer so outbound email/announcement/media approvals show playable media and clickable links.
struct ApprovalHTMLPreview: NSViewRepresentable {
    let html, base, token: String
    nonisolated static let csp = "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data: https: http:; media-src data: blob: https: http:; font-src data:;\"><style>html,body{margin:0;padding:10px 12px;background:#0e0f12;color:#f3f4f6;font:13px/1.5 Inter,-apple-system,BlinkMacSystemFont,sans-serif;overflow-wrap:anywhere}img{max-width:100%;height:auto}video,audio{max-width:100%;max-height:100%;max-height:calc(100vh - 24px);border-radius:8px;background:#000;display:block}a{color:#5b9bf8}</style>"
    nonisolated static func rewriteHTML(_ html: String, base: String, token: String) -> String {
        guard !base.isEmpty, let re = try? NSRegularExpression(pattern: #"(?i)\b(src|href|poster)\s*=\s*(["'])((?:/api/files/|/app/)[^"']*)\2"#) else { return html }
        let out = NSMutableString(string: html)
        for m in re.matches(in: html, range: NSRange(location: 0, length: out.length)).reversed() {
            let attr = out.substring(with: m.range(at: 1)), q = out.substring(with: m.range(at: 2)), raw = out.substring(with: m.range(at: 3)).replacingOccurrences(of: "&amp;", with: "&")
            guard let url = IdeStore.serverFileURL(for: raw, base: base, token: raw.range(of: #"(?:\?|&)key="#, options: .regularExpression) != nil ? "" : token) else { continue }
            out.replaceCharacters(in: m.range, with: "\(attr)=\(q)\(url.absoluteString.replacingOccurrences(of: "&", with: "&amp;"))\(q)")
        }
        return out as String
    }
    func makeCoordinator() -> NavBlock { NavBlock() }
    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration(); cfg.websiteDataStore = .nonPersistent(); cfg.defaultWebpagePreferences.allowsContentJavaScript = false; cfg.preferences.isElementFullscreenEnabled = true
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

struct ApprovalRef: Equatable, Hashable { let target, label, icon: String; let isLocal: Bool }
private struct ChipWrap: Layout {
    private func rows(_ w: CGFloat, _ sub: Subviews) -> (CGSize, [CGPoint]) {
        var x: CGFloat = 0, y: CGFloat = 0, h: CGFloat = 0, mw: CGFloat = 0, pts: [CGPoint] = []
        for v in sub { let s = v.sizeThatFits(.init(width: w, height: nil)); if x > 0 && x + s.width > w { y += h + 6; x = 0; h = 0 }; pts.append(.init(x: x, y: y)); mw = max(mw, x + s.width); x += s.width + 6; h = max(h, s.height) }
        return (.init(width: min(w, mw), height: y + h), pts)
    }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize { rows(proposal.width ?? .infinity, subviews).0 }
    func placeSubviews(in b: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) { for (v, p) in zip(subviews, rows(b.width, subviews).1) { v.place(at: .init(x: b.minX + p.x, y: b.minY + p.y), proposal: .init(width: b.width, height: nil)) } }
}

// One thing waiting on you: flexible consequence-labeled decision overlay with exact rendered outbound preview when sending/publishing.
struct ApprovalCard: View {
    let a: ApprovalItem
    @ObservedObject var s: IdeStore
    @ObservedObject private var hud = ApprovalHUD.shared
    @State private var comment = ""
    @State private var sending = false
    @State private var showDetails = false
    @State private var showComment = false
    @State private var expandPreview = false
    @State private var editingPreview = false
    @State private var editedSubject = ""
    @State private var editedBody = ""
    @State private var actionError = ""

    private static func editablePlainText(_ preview: OutboundPreview) -> String {
        if !preview.body.isEmpty { return preview.body }
        guard preview.hasHtml else { return "" }
        let spaced = preview.html
            .replacingOccurrences(of: #"(?i)<\s*br\s*/?\s*>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"(?i)</\s*(p|div|li|tr|h[1-6])\s*>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"<[^>]+>"#, with: "", options: .regularExpression)
        return spaced
            .replacingOccurrences(of: "&nbsp;", with: " ")
            .replacingOccurrences(of: "&amp;", with: "&")
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&#39;", with: "'")
            .replacingOccurrences(of: #"\n{3,}"#, with: "\n\n", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var hasInlineEdits: Bool {
        guard let p = a.outboundPreview, editingPreview || !editedBody.isEmpty || !editedSubject.isEmpty else { return false }
        let baseBody = Self.editablePlainText(p)
        let sChanged = !editedSubject.isEmpty && editedSubject.trimmingCharacters(in: .whitespacesAndNewlines) != p.subject.trimmingCharacters(in: .whitespacesAndNewlines)
        let bChanged = !editedBody.isEmpty && editedBody.trimmingCharacters(in: .whitespacesAndNewlines) != baseBody.trimmingCharacters(in: .whitespacesAndNewlines)
        return sChanged || bChanged
    }

    private func send(_ action: String, alwaysAllow: Bool = false) {
        let note = comment.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sending && (action != "comment" || !note.isEmpty) else { return }
        sending = true
        let sub = (action == "approve" && hasInlineEdits) ? editedSubject : ""
        let bod = (action == "approve" && hasInlineEdits) ? editedBody : ""
        Task {
            actionError = ""
            if await s.decide(a, action: action, comment: note, alwaysAllow: alwaysAllow, editedSubject: sub, editedBody: bod) {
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

    nonisolated static func extractRefs(detail: String?, targetUrl: String, preview: OutboundPreview? = nil) -> [ApprovalRef] {
        let vids: Set<String> = ["mp4", "mov", "m4v", "webm"], auds: Set<String> = ["mp3", "m4a", "wav"], imgs: Set<String> = ["png", "jpg", "jpeg", "webp", "gif"]
        let exts = vids.union(auds).union(imgs).union(["pdf", "html", "md", "txt", "json", "csv", "zip"]), trim = CharacterSet(charactersIn: ".,;:!?)'\"\\")
        var seen: [String: Int] = [:], out: [ApprovalRef] = []
        let addRef: (String, String?, String?) -> Void = { cand, hint, ico in
            var raw = cand.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "&amp;", with: "&").trimmingCharacters(in: trim)
            let l0 = raw.lowercased(); guard !raw.isEmpty, !["#", "javascript:", "mailto:", "data:", "blob:"].contains(where: { l0.hasPrefix($0) }) else { return }
            if l0.hasPrefix("file://") { raw = (URL(string: raw).flatMap { $0.isFileURL ? $0.path : nil }) ?? (String(raw.dropFirst(7)).removingPercentEncoding ?? String(raw.dropFirst(7))) }
            let low = raw.lowercased(), isUrl = low.hasPrefix("http://") || low.hasPrefix("https://"), isHive = low.hasPrefix("hive://"), isSrv = low.hasPrefix("/api/files/") || low.hasPrefix("/app/"), isLocal = !isUrl && !isSrv && !isHive
            let key = isLocal ? ((raw.hasPrefix("/") || raw.hasPrefix("~")) ? (raw as NSString).expandingTildeInPath : raw.lowercased()) : (isUrl ? raw.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased() : raw)
            let u = (isUrl || isHive) ? URL(string: raw) : URL(fileURLWithPath: raw), pathPart = (u?.path ?? raw).split(separator: "?").first.map(String.init) ?? raw
            let ext = (pathPart as NSString).pathExtension.lowercased(), hExt = ((hint ?? "") as NSString).pathExtension.lowercased(), eff = exts.contains(ext) ? ext : (exts.contains(hExt) ? hExt : ext), last = (pathPart as NSString).lastPathComponent
            let icon = vids.contains(eff) ? "play.fill" : auds.contains(eff) ? "waveform" : imgs.contains(eff) ? "photo" : (ico ?? (isUrl && !exts.contains(eff) ? "globe" : "doc.text"))
            let cleanHint = (hint ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if let idx = seen[key] {
                let p = out[idx], gen = p.label.hasPrefix("File #") || p.label.hasPrefix("Video #") || p.label.hasPrefix("Audio #")
                out[idx] = .init(target: p.target, label: (gen && !cleanHint.isEmpty && cleanHint.count <= 42) ? cleanHint : p.label, icon: (p.icon == "doc.text" && icon != "doc.text") ? icon : p.icon, isLocal: p.isLocal); return
            }
            guard out.count < 6 else { return }
            let fb = isUrl ? (exts.contains(ext) && !last.isEmpty ? last : (u?.host ?? raw).replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression))
                : (isSrv && !last.isEmpty && last.allSatisfy(\.isNumber) ? (icon == "play.fill" ? "Video #\(last)" : (icon == "waveform" ? "Audio #\(last)" : "File #\(last)")) : (last.isEmpty ? raw : last))
            seen[key] = out.count; out.append(.init(target: raw, label: (!cleanHint.isEmpty && cleanHint.count <= 42) ? cleanHint : fb, icon: icon, isLocal: isLocal))
        }
        if let mediaRe = try? NSRegularExpression(pattern: #"(?i)<(video|audio|source)\b[^>]*\bsrc\s*=\s*(["'])([^"']+)\2"#), let linkRe = try? NSRegularExpression(pattern: #"(?i)<a\b[^>]*\bhref\s*=\s*(["'])([^"']+)\1[^>]*>([\s\S]*?)</a>"#) {
            for h in [preview?.html ?? "", (detail ?? "").contains("<") ? (detail ?? "") : ""] where !h.isEmpty {
                let ns = h as NSString, full = NSRange(location: 0, length: ns.length)
                for m in mediaRe.matches(in: h, range: full) { addRef(ns.substring(with: m.range(at: 3)), nil, ns.substring(with: m.range(at: 1)).lowercased() == "audio" ? "waveform" : "play.fill") }
                for m in linkRe.matches(in: h, range: full) {
                    let txt = ns.substring(with: m.range(at: 3)).replacingOccurrences(of: #"<[^>]+>"#, with: " ", options: .regularExpression).replacingOccurrences(of: "&amp;", with: "&").replacingOccurrences(of: "&nbsp;", with: " ").replacingOccurrences(of: "&#39;", with: "'").replacingOccurrences(of: "&quot;", with: "\"").replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
                    addRef(ns.substring(with: m.range(at: 2)), txt.isEmpty ? nil : txt, nil)
                }
            }
        }
        let pat = #"https?://[^\s<>"'`)\]\\]+|(?<![A-Za-z0-9_./])/api/files/[A-Za-z0-9_./-]+|(?<![A-Za-z0-9_./])(?:file://)?(?:~/|/(?!/))[A-Za-z0-9_./-]+\.(?:mp4|mov|m4v|webm|mp3|m4a|wav|png|jpg|jpeg|webp|gif|pdf|html|md|txt|json|csv|zip)\b"#
        if let re = try? NSRegularExpression(pattern: pat, options: .caseInsensitive) {
            let det = (detail ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            for src in (preview.map { [$0.body, $0.html, targetUrl] } ?? [det, targetUrl]) where !src.isEmpty {
                let ns = src as NSString; for m in re.matches(in: src, range: NSRange(location: 0, length: ns.length)) { addRef(ns.substring(with: m.range), nil, nil) }
            }
        }
        return out
    }
    private func openRef(_ ref: ApprovalRef) {
        guard ref.isLocal else { s.openHiveTarget(ref.target); return }
        let exp = (ref.target as NSString).expandingTildeInPath
        let list = exp.hasPrefix("/") ? [URL(fileURLWithPath: exp)] : ["Downloads", "Desktop", "Movies", "Documents"].map { URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent($0).appendingPathComponent(exp) }
        if let u = list.first(where: { FileManager.default.fileExists(atPath: $0.path) }) {
            if u.pathExtension.lowercased() == "zip" { NSWorkspace.shared.activateFileViewerSelecting([u]) } else { NSWorkspace.shared.open(u) }; return
        }
        if !exp.hasPrefix("/"), let srv = IdeStore.serverFileURL(for: "/api/files/\(exp)", base: s.node?.base ?? "", token: s.node?.token ?? "") { NSWorkspace.shared.open(srv); return }
        s.flash("File not found: \(ref.label)")
    }

    var body: some View {
        let detail = a.cleanDetail, techDetail = a.technicalDetail, inspectDetail = detail ?? techDetail, preview = a.outboundPreview, ctx = a.contextLabel, refs = Self.extractRefs(detail: a.detail, targetUrl: a.targetUrl, preview: preview), isFull = hud.expandedReview
        let canFullReview = preview?.hasHtml == true || (preview?.body.count ?? 0) > 200 || (detail?.count ?? 0) > 240 || refs.contains { $0.icon == "play.fill" || $0.icon == "photo" || $0.icon == "waveform" }
        let basePreviewH = ApprovalHUD.htmlPreviewHeight(expanded: isFull, screenFrame: ApprovalHUD.activeScreenFrame)
        let htmlH = isFull ? max(240, basePreviewH - (showComment ? 44 : 0) - (showDetails ? 140 : 0)) : 170
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 8) {
                Text(a.cleanSummary).font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.text).lineLimit(3).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                if canFullReview || isFull || a.taskId > 0 { HStack(spacing: 6) {
                    if canFullReview || isFull {
                        Button { hud.expandedReview.toggle(); if hud.expandedReview && preview == nil && detail != nil { showDetails = true } } label: {
                            HStack(spacing: 4) { Image(systemName: isFull ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right").font(.system(size: 10, weight: .semibold)); Text(isFull ? "Compact" : "Full review") }
                                .font(Ink.metaFont(.medium)).foregroundStyle(isFull ? Ink.onHoney : Ink.link).padding(.horizontal, 8).padding(.vertical, 3)
                                .background(isFull ? Ink.honey : Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(isFull ? Ink.honey : Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().help(isFull ? "Return to compact corner popup" : "Expand to centered review sheet")
                    }
                    if a.taskId > 0 { Button { s.open(task: a.taskId); (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow() } label: { HStack(spacing: 3) { Text("Open task"); Image(systemName: "arrow.up.right").font(.system(size: 10, weight: .semibold)) }.font(Ink.metaFont(.medium)).foregroundStyle(Ink.link).padding(.horizontal, 8).padding(.vertical, 3).background(Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Inspect requesting task in Hive") }
                } }
            }
            if !ctx.isEmpty || inspectDetail != nil {
                HStack(spacing: 8) {
                    if !ctx.isEmpty {
                        Text(ctx).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(1)
                    }
                    if inspectDetail != nil {
                        Button(showDetails ? "Hide details" : (preview != nil ? "Technical details" : "Details")) { showDetails.toggle() }
                            .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(preview != nil ? Ink.faint : Ink.link)
                    }
                    Spacer(minLength: 0)
                }
            }
            if let preview {
                VStack(alignment: .leading, spacing: 8) {
                    if preview.hasHeaders || editingPreview {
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
                            if !preview.subject.isEmpty || editingPreview {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("Subject").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint).frame(width: 48, alignment: .leading)
                                    if editingPreview {
                                        TextField("Subject", text: $editedSubject)
                                            .textFieldStyle(.plain).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.text)
                                            .padding(.horizontal, 6).padding(.vertical, 3)
                                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                                            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                                    } else {
                                        Text(editedSubject.isEmpty ? preview.subject : editedSubject).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.text).lineLimit(3).textSelection(.enabled)
                                    }
                                }
                            }
                        }
                        Hair()
                    }
                    if preview.hasHtml && !editingPreview {
                        ApprovalHTMLPreview(html: preview.html, base: s.node?.base ?? "", token: s.node?.token ?? "")
                            .frame(height: htmlH)
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        HStack(spacing: 10) {
                            if hasInlineEdits { Text("Edited").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey) }
                            Spacer()
                            Button("Edit") {
                                if editedSubject.isEmpty { editedSubject = preview.subject }
                                if editedBody.isEmpty { editedBody = Self.editablePlainText(preview) }
                                editingPreview = true
                                ApprovalHUD.shared.focusForTyping()
                            }.buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                            Button(isFull ? "Compact preview" : "Expand preview") { hud.expandedReview.toggle() }
                                .buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                        }
                    } else if editingPreview {
                        TextEditor(text: $editedBody)
                            .font(Ink.bodyFont).foregroundStyle(Ink.text).scrollContentBackground(.hidden)
                            .padding(6).frame(height: isFull ? min(360, htmlH) : (expandPreview ? 260 : 165))
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.honey.opacity(0.45)))
                        HStack(spacing: 10) {
                            Text(hasInlineEdits ? "Edited — Approve sends your text" : "Editing inline").font(Ink.metaFont).foregroundStyle(hasInlineEdits ? Ink.honey : Ink.faint)
                            Spacer()
                            Button("Done editing") { editingPreview = false }
                                .buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                        }
                    } else if !preview.body.isEmpty {
                        let shownBody = editedBody.isEmpty ? preview.body : editedBody
                        let isLongBody = shownBody.count > 220 || shownBody.filter({ $0 == "\n" }).count >= 6
                        if isLongBody {
                            ScrollView {
                                Text(shownBody).font(Ink.bodyFont).foregroundStyle(Ink.text).lineSpacing(4).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 6)
                            }.scrollIndicators(.never).frame(height: isFull ? min(440, htmlH) : (expandPreview ? 260 : 176)).clipped()
                        } else {
                            Text(shownBody).font(Ink.bodyFont).foregroundStyle(Ink.text).lineSpacing(4).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                        }
                        Hair()
                        HStack(spacing: 10) {
                            if hasInlineEdits { Text("Edited").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey) }
                            Spacer()
                            Button("Edit") {
                                if editedSubject.isEmpty { editedSubject = preview.subject }
                                if editedBody.isEmpty { editedBody = preview.body }
                                editingPreview = true
                                ApprovalHUD.shared.focusForTyping()
                            }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                            if isLongBody {
                                Button(expandPreview ? "Show less" : "Expand") { expandPreview.toggle() }
                                    .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                            }
                        }.padding(.top, 2)
                    }
                }.padding(12).background(Ink.bg, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
            if showDetails, let inspectDetail {
                ScrollView { Text(inspectDetail).font(mono(12)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8) }
                    .scrollIndicators(.never)
                    .frame(maxHeight: isFull ? (preview == nil ? min(420, basePreviewH) : 130) : 180).clipped().padding(8).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
            }
            if !refs.isEmpty { ChipWrap { ForEach(refs, id: \.self) { ref in
                Button { openRef(ref) } label: { HStack(spacing: 5) { Image(systemName: ref.icon).font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.honey); Text(ref.label).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle) }.padding(.horizontal, 9).padding(.vertical, 4).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor().help(ref.target)
            } } }
            if a.rescue && (!a.targetApp.isEmpty || !a.targetUrl.isEmpty) {
                Button(a.targetApp.isEmpty ? "Open page" : "Jump to \(a.targetApp)") { s.jump(a) }.buttonStyle(Pill())
            }
            Text(a.primaryConsequence(hasEdits: hasInlineEdits))
                .font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button(a.primaryActionLabel(hasEdits: hasInlineEdits)) { send("approve") }
                    .buttonStyle(Pill(primary: true)).fixedSize()
                    .help(a.primaryConsequence(hasEdits: hasInlineEdits))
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
            if !a.rescue && a.canAlwaysAllow {
                HStack(spacing: 12) {
                    Button("Always allow") { send("approve", alwaysAllow: true) }
                        .buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Button("Manage in Rules") { NSApp.activate(); s.openHive(); s.show(.rules) }
                        .buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                }
            }
        }.disabled(sending)
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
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
                    Button { index = (safeIdx - 1 + items.count) % items.count } label: { Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold)).frame(width: 22, height: 22) }.buttonStyle(HandPlain()).handCursor().help("Previous approval")
                    Button { index = (safeIdx + 1) % items.count } label: { Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).frame(width: 22, height: 22) }.buttonStyle(HandPlain()).handCursor().help("Next approval")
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
            let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 420, height: 160), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = true; p.hidesOnDeactivate = false
            let h = FirstClickHostingView(rootView: ApprovalStack(items: pending)); p.contentView = h; panel = p; host = h
        }
        guard let panel, let host else { return }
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
// Nonactivating floating Next-Task prompt shown above all apps when the owner completes a scheduled block.
private struct CoachNextCard: View {
    let prompt: CoachNextPrompt
    @State private var busy = false
    private func act(_ action: String, minutes: Int = 30) {
        guard !busy else { return }
        busy = true
        Task {
            let store = IdeStore.shared
            var body: [String: Any] = ["kind": "coach_prompt_action", "action": action, "item_id": prompt.nextId]
            if action == "delay" { body["minutes"] = minutes }
            let res = await store.api("POST", "/api/life/action", body: body, timeout: 15) as? [String: Any]
            store.coachPrompt = nil
            if action == "start", let tid = (res?["task_id"] as? NSNumber)?.intValue, tid > 0 {
                store.open(task: tid)
                NSApp.activate(ignoringOtherApps: true)
            }
            store.refreshState()
            busy = false
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(Ink.good).font(.system(size: 13))
                Text("Completed \(prompt.completedTitle)").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                Button { act("dismiss") } label: {
                    Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.faint)
                        .frame(width: 20, height: 20).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).help("Dismiss")
            }
            if !prompt.nextTitle.isEmpty {
                Text("Start \(prompt.nextTitle) now?").font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.text).lineLimit(2)
            }
            if !prompt.goalNote.isEmpty {
                Text(prompt.goalNote).font(Ink.metaFont).foregroundStyle(Ink.good).lineLimit(1)
            }
            HStack(spacing: 8) {
                if !prompt.nextTitle.isEmpty {
                    Button(busy ? "Opening…" : "Start & Open Workspace") { act("start") }
                        .buttonStyle(HandPlain()).font(Ink.metaFont(.semibold)).foregroundStyle(Color(hex: 0x14110F))
                        .padding(.horizontal, 12).padding(.vertical, 6).background(Ink.honey, in: RoundedRectangle(cornerRadius: 8))
                        .disabled(busy)
                    Button("Delay +30m") { act("delay", minutes: 30) }
                        .buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text)
                        .padding(.horizontal, 10).padding(.vertical, 6).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.strong))
                        .disabled(busy)
                }
                Spacer(minLength: 0)
            }
        }
        .padding(14).frame(width: 390)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.strong))
        .shadow(color: .black.opacity(0.45), radius: 18, y: 6)
        .preferredColorScheme(.dark)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { CoachNextHUD.shared.resize($0) }
    }
}
@MainActor
final class CoachNextHUD {
    static let shared = CoachNextHUD()
    private var panel: NSPanel?
    private var host: FirstClickHostingView<CoachNextCard>?
    func update(_ prompt: CoachNextPrompt?) {
        guard let prompt else { panel?.orderOut(nil); return }
        if let host { host.rootView = CoachNextCard(prompt: prompt) } else {
            let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 390, height: 132), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = true; p.hidesOnDeactivate = false
            let h = FirstClickHostingView(rootView: CoachNextCard(prompt: prompt))
            p.contentView = h; panel = p; host = h
        }
        guard let panel, let host else { return }
        resize(host.fittingSize)
        panel.orderFrontRegardless()
    }
    func resize(_ size: CGSize) {
        guard let panel, let f = NSScreen.main?.visibleFrame else { return }
        panel.setFrame(NSRect(x: f.maxX - size.width - 16, y: f.minY + 24, width: size.width, height: size.height), display: true)
    }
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
        let window = panel ?? NSPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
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
    private var shownVersion = ""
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

    nonisolated static func shouldAutoRelaunch(appActive: Bool, hasKeyWindow: Bool, voiceBusy: Bool, hasOpenWindow: Bool = false) -> Bool {
        !appActive && !hasKeyWindow && !hasOpenWindow && !voiceBusy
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
                let hasKey = NSApp.windows.contains { $0.isVisible && $0.isKeyWindow && $0 !== self.panel }
                let hasOpen = NSApp.windows.contains { ($0.isVisible || $0.isMiniaturized) && $0 !== self.panel && $0.canBecomeMain }
                if Self.shouldAutoRelaunch(appActive: NSApp.isActive, hasKeyWindow: hasKey, voiceBusy: VoiceEngine.shared.target != nil, hasOpenWindow: hasOpen) {
                    if self.pendingAutoRelaunch == nil {
                        let work = DispatchWorkItem { [weak self] in
                            Task { @MainActor in
                                guard let self, !self.relaunching else { return }
                                self.pendingAutoRelaunch = nil
                                let stillKey = NSApp.windows.contains { $0.isVisible && $0.isKeyWindow && $0 !== self.panel }
                                let stillOpen = NSApp.windows.contains { ($0.isVisible || $0.isMiniaturized) && $0 !== self.panel && $0.canBecomeMain }
                                if Self.shouldAutoRelaunch(appActive: NSApp.isActive, hasKeyWindow: stillKey, voiceBusy: VoiceEngine.shared.target != nil, hasOpenWindow: stillOpen) {
                                    self.relaunch()
                                }
                            }
                        }
                        self.pendingAutoRelaunch = work
                        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5, execute: work)
                    }
                } else {
                    self.pendingAutoRelaunch?.cancel()
                    self.pendingAutoRelaunch = nil
                    self.show(version: version)
                }
            } else if disk == running {
                self.pendingAutoRelaunch?.cancel()
                self.pendingAutoRelaunch = nil
                self.hide()
            }
        }
        observers.append(DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("com.agenticaiuw.hive.quitForReplace"), object: nil, queue: .main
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

    private func show(version: String) {
        guard shownVersion != version || panel?.isVisible != true else { return }
        shownVersion = version
        let window = panel ?? NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 420, height: 56),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false
        )
        panel = window
        window.level = .floating
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.isOpaque = false; window.backgroundColor = .clear; window.hidesOnDeactivate = false
        window.hasShadow = true; window.ignoresMouseEvents = false
        window.contentView = NSHostingView(rootView:
            HStack(spacing: 12) {
                Image(systemName: "arrow.down.circle.fill").foregroundStyle(Ink.honey)
                Text("Hive \(version) is ready").font(Ink.bodyFont(.semibold)).foregroundStyle(Color.white)
                Spacer(minLength: 4)
                Button("Later") { [weak self] in
                    self?.dismissedVersion = version
                    self?.hide()
                }.buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Color.white.opacity(0.75))
                Button("Restart to Update") { [weak self] in
                    self?.relaunch()
                }.buttonStyle(HandPlain()).font(Ink.metaFont(.semibold)).foregroundStyle(Color.black)
                    .padding(.horizontal, 10).padding(.vertical, 5).background(Ink.honey, in: Capsule())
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
        shownVersion = ""
        panel?.orderOut(nil)
    }

    private func relaunch() {
        guard !relaunching else { return }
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
