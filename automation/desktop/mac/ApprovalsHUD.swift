import AppKit
import Foundation
import SwiftUI
import WebKit
// MARK: - Approvals (the floating guard, and Needs you)

// Locked-down HTML renderer so outbound email/announcement approvals show the exact message being sent out.
private struct ApprovalHTMLPreview: NSViewRepresentable {
    let html: String
    private static let csp = "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data: https: http:; font-src data:;\"><style>html,body{margin:0;padding:10px 12px;background:#0e0f12;color:#f3f4f6;font:13px/1.5 Inter,-apple-system,BlinkMacSystemFont,sans-serif;overflow-wrap:anywhere}img{max-width:100%;height:auto}a{color:#5b9bf8}</style>"
    func makeCoordinator() -> NavBlock { NavBlock() }
    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = .nonPersistent()
        cfg.defaultWebpagePreferences.allowsContentJavaScript = false
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.navigationDelegate = context.coordinator
        wv.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { wv.underPageBackgroundColor = NSColor(Ink.bg) }
        return wv
    }
    func updateNSView(_ wv: WKWebView, context: Context) {
        guard context.coordinator.loaded != html else { return }
        context.coordinator.loaded = html
        wv.loadHTMLString(Self.csp + html, baseURL: nil)
    }
    final class NavBlock: NSObject, WKNavigationDelegate {
        var loaded = ""
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            decisionHandler(action.navigationType == .other ? .allow : .cancel)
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
            } else {
                actionError = "Couldn’t reach Hive Server — try again."
                s.flash("Couldn’t send approval decision — check connection.")
            }
            sending = false
        }
    }

    nonisolated static func extractRefs(detail: String?, targetUrl: String, preview: OutboundPreview? = nil) -> [ApprovalRef] {
        let pat = #"https?://[^\s<>"'`)\]]+|(?<![A-Za-z0-9_./])/api/files/[A-Za-z0-9_./-]+|(?<![A-Za-z0-9_./])(?:file://)?(?:~/|/(?!/))[A-Za-z0-9_./-]+\.(?:mp4|mov|m4v|png|jpg|jpeg|webp|gif|pdf|html|md|txt|json|csv|zip)\b"#
        guard let re = try? NSRegularExpression(pattern: pat, options: .caseInsensitive) else { return [] }
        let vids: Set<String> = ["mp4", "mov", "m4v"], imgs: Set<String> = ["png", "jpg", "jpeg", "webp", "gif"], exts = vids.union(imgs).union(["pdf", "html", "md", "txt", "json", "csv", "zip"]), trim = CharacterSet(charactersIn: ".,;:!?)'\"")
        var seen = Set<String>(), out: [ApprovalRef] = []
        for src in (preview.map { [$0.body, $0.html, targetUrl] } ?? [detail ?? "", targetUrl]) where !src.isEmpty {
            for m in re.matches(in: src, range: NSRange(location: 0, length: (src as NSString).length)) {
                var raw = (src as NSString).substring(with: m.range).trimmingCharacters(in: trim); if raw.lowercased().hasPrefix("file://") { raw = String(raw.dropFirst(7)) }
                let low = raw.lowercased(), isUrl = low.hasPrefix("http://") || low.hasPrefix("https://"), isSrv = low.hasPrefix("/api/files/"), isLocal = !isUrl && !isSrv
                let key = isLocal ? (raw as NSString).expandingTildeInPath : (isUrl ? raw.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased() : raw)
                guard !raw.isEmpty, seen.insert(key).inserted else { continue }
                let u = isUrl ? URL(string: raw) : URL(fileURLWithPath: raw), ext = (u?.pathExtension ?? "").lowercased(), last = u?.lastPathComponent ?? raw
                let icon = vids.contains(ext) ? "play.fill" : imgs.contains(ext) ? "photo" : (isUrl && !exts.contains(ext) ? "globe" : "doc.text")
                let label = isUrl ? (exts.contains(ext) && !last.isEmpty ? last : (u?.host ?? raw).replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression)) : (isSrv && !last.isEmpty && last.allSatisfy(\.isNumber) ? "File #\(last)" : last)
                out.append(.init(target: raw, label: label, icon: icon, isLocal: isLocal)); if out.count >= 4 { return out }
            }
        }
        return out
    }
    private func openRef(_ ref: ApprovalRef) {
        guard ref.isLocal else { s.openHiveTarget(ref.target); return }
        let u = URL(fileURLWithPath: (ref.target as NSString).expandingTildeInPath)
        guard FileManager.default.fileExists(atPath: u.path) else { s.flash("File not found: \(ref.label)"); return }
        if u.pathExtension.lowercased() == "zip" { NSWorkspace.shared.activateFileViewerSelecting([u]) } else { NSWorkspace.shared.open(u) }
    }

    var body: some View {
        let detail = a.cleanDetail, preview = a.outboundPreview, ctx = a.contextLabel, refs = Self.extractRefs(detail: a.detail, targetUrl: a.targetUrl, preview: preview)
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 8) {
                Text(a.cleanSummary).font(inter(14, .semibold)).foregroundStyle(Ink.text).lineLimit(3).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                if a.rescue || a.taskId > 0 { VStack(alignment: .trailing, spacing: 4) {
                    if a.rescue { Tag(text: "Ready for you", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                    if a.taskId > 0 { Button { s.open(task: a.taskId); NSApp.activate(ignoringOtherApps: true); (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow() } label: { HStack(spacing: 3) { Text("Open task"); Image(systemName: "arrow.up.right").font(.system(size: 9.5, weight: .semibold)) }.font(inter(11.5, .medium)).foregroundStyle(Ink.link).padding(.horizontal, 8).padding(.vertical, 3).background(Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Inspect requesting task in Hive") }
                } }
            }
            if !ctx.isEmpty || detail != nil {
                HStack(spacing: 8) {
                    if !ctx.isEmpty {
                        Text(ctx).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                    }
                    if detail != nil {
                        Button(showDetails ? "Hide details" : "Details") { showDetails.toggle() }
                            .buttonStyle(HandPlain()).font(inter(12, .medium)).foregroundStyle(Ink.link)
                    }
                    Spacer(minLength: 0)
                }
            }
            if let preview {
                VStack(alignment: .leading, spacing: 6) {
                    if !preview.recipients.isEmpty {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("To").font(inter(11.5, .semibold)).foregroundStyle(Ink.faint)
                            Text(preview.recipients).font(inter(12)).foregroundStyle(Ink.text).lineLimit(2).textSelection(.enabled)
                        }
                    }
                    if !preview.subject.isEmpty || editingPreview {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("Subject").font(inter(11.5, .semibold)).foregroundStyle(Ink.faint)
                            if editingPreview {
                                TextField("Subject", text: $editedSubject)
                                    .textFieldStyle(.plain).font(inter(12.5, .semibold)).foregroundStyle(Ink.text)
                                    .padding(.horizontal, 6).padding(.vertical, 3)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                            } else {
                                Text(editedSubject.isEmpty ? preview.subject : editedSubject).font(inter(12.5, .semibold)).foregroundStyle(Ink.text).lineLimit(2).textSelection(.enabled)
                            }
                        }
                    }
                    if !preview.recipients.isEmpty || !preview.subject.isEmpty { Hair() }
                    if preview.hasHtml && !editingPreview {
                        ApprovalHTMLPreview(html: preview.html)
                            .frame(height: expandPreview ? 320 : 170)
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        HStack(spacing: 10) {
                            if hasInlineEdits { Text("Edited").font(inter(11, .medium)).foregroundStyle(Ink.honey) }
                            Spacer()
                            Button("Edit") {
                                if editedSubject.isEmpty { editedSubject = preview.subject }
                                if editedBody.isEmpty { editedBody = Self.editablePlainText(preview) }
                                editingPreview = true
                                ApprovalHUD.shared.focusForTyping()
                            }.buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                            Button(expandPreview ? "Compact preview" : "Expand preview") { expandPreview.toggle() }
                                .buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                        }
                    } else if editingPreview {
                        TextEditor(text: $editedBody)
                            .font(inter(12.5)).foregroundStyle(Ink.text).scrollContentBackground(.hidden)
                            .padding(6).frame(height: expandPreview ? 260 : 165)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.honey.opacity(0.45)))
                        HStack(spacing: 10) {
                            Text(hasInlineEdits ? "Edited — Approve sends your text" : "Editing inline").font(inter(11)).foregroundStyle(hasInlineEdits ? Ink.honey : Ink.faint)
                            Spacer()
                            Button("Done editing") { editingPreview = false }
                                .buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                        }
                    } else if !preview.body.isEmpty {
                        let shownBody = editedBody.isEmpty ? preview.body : editedBody
                        ScrollView {
                            Text(shownBody).font(inter(12.5)).foregroundStyle(Ink.text).lineSpacing(3).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8)
                        }.frame(maxHeight: expandPreview ? 220 : 148).clipped()
                        Hair()
                        HStack(spacing: 10) {
                            if hasInlineEdits { Text("Edited").font(inter(11, .medium)).foregroundStyle(Ink.honey) }
                            Spacer()
                            Button("Edit") {
                                if editedSubject.isEmpty { editedSubject = preview.subject }
                                if editedBody.isEmpty { editedBody = preview.body }
                                editingPreview = true
                                ApprovalHUD.shared.focusForTyping()
                            }.buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                            if shownBody.count > 240 {
                                Button(expandPreview ? "Show less" : "Expand") { expandPreview.toggle() }
                                    .buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                            }
                        }.padding(.top, 2)
                    }
                }.padding(10).background(Ink.bg, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
            if showDetails, let detail {
                ScrollView { Text(detail).font(mono(11.5)).foregroundStyle(Ink.text).lineSpacing(2).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8) }
                    .frame(maxHeight: 220).clipped().padding(8).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
            }
            if !refs.isEmpty { ChipWrap { ForEach(refs, id: \.self) { ref in
                Button { openRef(ref) } label: { HStack(spacing: 5) { Image(systemName: ref.icon).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.honey); Text(ref.label).font(inter(11.5, .medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle) }.padding(.horizontal, 9).padding(.vertical, 4).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor().help(ref.target)
            } } }
            if a.rescue && (!a.targetApp.isEmpty || !a.targetUrl.isEmpty) {
                Button(a.targetApp.isEmpty ? "Open page" : "Jump to \(a.targetApp)") { s.jump(a) }.buttonStyle(Pill())
            }
            Text(a.primaryConsequence(hasEdits: hasInlineEdits))
                .font(inter(11.5)).foregroundStyle(Ink.muted).lineLimit(2).fixedSize(horizontal: false, vertical: true)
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
                Text(actionError).font(inter(11.5, .medium)).foregroundStyle(Ink.alert)
            }
            if !a.rescue && a.canAlwaysAllow {
                HStack(spacing: 12) {
                    Button("Always allow") { send("approve", alwaysAllow: true) }
                        .buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.muted)
                    Button("Manage in Rules") { NSApp.activate(); s.openHive(); s.show(.rules) }
                        .buttonStyle(HandPlain()).font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                }
            }
        }.disabled(sending)
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.strong))
    }
}

struct ApprovalStack: View {
    let items: [ApprovalItem]
    @State private var index = 0
    var body: some View {
        let safeIdx = min(max(0, index), max(0, items.count - 1))
        let current = items.indices.contains(safeIdx) ? items[safeIdx] : nil
        let wide = current?.outboundPreview?.hasHtml == true
        VStack(alignment: .trailing, spacing: 8) {
            if let current { ApprovalCard(a: current, s: IdeStore.shared) }
            if items.count > 1 {
                HStack(spacing: 8) {
                    Text("\(safeIdx + 1) of \(items.count) approvals").font(inter(11.5, .medium)).foregroundStyle(Ink.muted)
                    Spacer(minLength: 4)
                    Button { index = (safeIdx - 1 + items.count) % items.count } label: { Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold)).frame(width: 22, height: 22) }.buttonStyle(HandPlain()).handCursor().help("Previous approval")
                    Button { index = (safeIdx + 1) % items.count } label: { Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).frame(width: 22, height: 22) }.buttonStyle(HandPlain()).handCursor().help("Next approval")
                }
                .padding(.horizontal, 12).padding(.vertical, 6)
                .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
            }
        }
        .frame(width: wide ? 480 : 420).fixedSize(horizontal: false, vertical: true)
        .font(inter(13)).foregroundStyle(Ink.text).environment(\.colorScheme, .dark)
        .onChange(of: items.map(\.id)) { _, _ in if index >= items.count { index = 0 } }
        .onGeometryChange(for: CGSize.self) { $0.size } action: { ApprovalHUD.shared.resize($0) }
    }
}
// Top-right, above every app and without taking focus, whenever something is waiting on you.
@MainActor
final class ApprovalHUD {
    static let shared = ApprovalHUD()
    private var panel: NSPanel?
    private var host: FirstClickHostingView<ApprovalStack>?

    func update(_ pending: [ApprovalItem]) {
        guard !pending.isEmpty else { panel?.orderOut(nil); return }
        if let host { host.rootView = ApprovalStack(items: pending) } else {
            let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 420, height: 160), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = true; p.hidesOnDeactivate = false
            let h = FirstClickHostingView(rootView: ApprovalStack(items: pending))
            p.contentView = h; panel = p; host = h
        }
        guard let panel, let host else { return }
        resize(host.fittingSize)
        panel.orderFrontRegardless()
    }
    func focusForTyping() {
        guard let panel, panel.isVisible else { return }
        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
    }
    func resize(_ size: CGSize) {
        guard let panel else { return }
        if let f = NSScreen.main?.visibleFrame { panel.setFrame(NSRect(x: f.maxX - size.width - 16, y: f.maxY - size.height - 16, width: size.width, height: size.height), display: true) }
    }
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
                Text("Completed \(prompt.completedTitle)").font(inter(12.5, .medium)).foregroundStyle(Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                Button { act("dismiss") } label: {
                    Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.faint)
                        .frame(width: 20, height: 20).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).help("Dismiss")
            }
            if !prompt.nextTitle.isEmpty {
                Text("Start \(prompt.nextTitle) now?").font(inter(14, .semibold)).foregroundStyle(Ink.text).lineLimit(2)
            }
            if !prompt.goalNote.isEmpty {
                Text(prompt.goalNote).font(inter(12)).foregroundStyle(Ink.good).lineLimit(1)
            }
            HStack(spacing: 8) {
                if !prompt.nextTitle.isEmpty {
                    Button(busy ? "Opening…" : "Start & Open Workspace") { act("start") }
                        .buttonStyle(HandPlain()).font(inter(12.5, .semibold)).foregroundStyle(Color(hex: 0x14110F))
                        .padding(.horizontal, 12).padding(.vertical, 6).background(Ink.honey, in: RoundedRectangle(cornerRadius: 8))
                        .disabled(busy)
                    Button("Delay +30m") { act("delay", minutes: 30) }
                        .buttonStyle(HandPlain()).font(inter(12, .medium)).foregroundStyle(Ink.text)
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
                            .font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color.white).lineLimit(1)
                        Spacer(minLength: 6)
                        Button { [weak self] in
                            self?.takeBackControl()
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "hand.raised.fill").font(.system(size: 11, weight: .semibold))
                                Text("Take back").font(.system(size: 12, weight: .semibold))
                                Text("⌃⌥⎋").font(.system(size: 10.5, weight: .semibold))
                                    .padding(.horizontal, 4.5).padding(.vertical, 1)
                                    .background(Color.black.opacity(0.24), in: RoundedRectangle(cornerRadius: 4))
                            }
                            .foregroundStyle(Color.white)
                            .padding(.horizontal, 10).padding(.vertical, 5)
                            .background(Color.red.opacity(0.88), in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Text(line)
                        .font(.system(size: 12.5))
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
                    Text(statusText).font(.system(size: 14, weight: .semibold))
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
        window.isOpaque = false; window.backgroundColor = .clear
        window.hasShadow = true; window.ignoresMouseEvents = false
        window.contentView = NSHostingView(rootView:
            HStack(spacing: 12) {
                Image(systemName: "arrow.down.circle.fill").foregroundStyle(Ink.honey)
                Text("Hive \(version) is ready").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color.white)
                Spacer(minLength: 4)
                Button("Later") { [weak self] in
                    self?.dismissedVersion = version
                    self?.hide()
                }.buttonStyle(HandPlain()).font(.system(size: 12.5, weight: .medium)).foregroundStyle(Color.white.opacity(0.75))
                Button("Restart to Update") { [weak self] in
                    self?.relaunch()
                }.buttonStyle(HandPlain()).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Color.black)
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
