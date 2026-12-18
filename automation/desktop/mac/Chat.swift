import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Chat

enum ChatAttachments {
    static func directory() throws -> URL {
        let url = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hive/Attachments", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    static func copy(_ source: URL) throws -> URL {
        let scoped = source.startAccessingSecurityScopedResource()
        defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appendingPathComponent(source.lastPathComponent)
        try FileManager.default.copyItem(at: source, to: target)
        return target
    }

    static func save(_ data: Data, extension ext: String) throws -> URL {
        let url = try directory().appendingPathComponent("Screenshot-\(UUID().uuidString).\(ext)")
        try data.write(to: url, options: .atomic)
        return url
    }

    static func receivePromises(_ board: NSPasteboard, attach: @escaping (URL) -> Void, failed: @escaping () -> Void) -> Bool {
        guard let promises = board.readObjects(forClasses: [NSFilePromiseReceiver.self], options: nil) as? [NSFilePromiseReceiver], !promises.isEmpty else { return false }
        do {
            let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for promise in promises {
                promise.receivePromisedFiles(atDestination: folder, options: [:], operationQueue: .main) { url, error in
                    if error == nil { attach(url) } else { failed() }
                }
            }
            return true
        } catch { failed(); return false }
    }
}

struct AttachmentPreview: View {
    let path: String
    var compact = false
    @State private var picture: NSImage?

    var body: some View {
        Group {
            if let picture {
                Image(nsImage: picture).resizable().scaledToFit()
                    .frame(maxWidth: compact ? 140 : 480, maxHeight: compact ? 96 : 320)
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .accessibilityLabel("Screenshot: \((path as NSString).lastPathComponent)")
            } else {
                Label((path as NSString).lastPathComponent, systemImage: "paperclip").font(inter(12)).lineLimit(1)
            }
        }
        .task(id: path) {
            picture = nil
            let url = URL(fileURLWithPath: path)
            let type = UTType(filenameExtension: url.pathExtension)
            guard type?.conforms(to: .image) == true else { return }
            if let image = NSImage(contentsOf: url) { picture = image; return }
            // Uploaded paths carry the file ID; fetch through the authenticated node bridge.
            let id = url.lastPathComponent.split(separator: "-", maxSplits: 1).first.flatMap { Int($0) }
            if url.deletingLastPathComponent().lastPathComponent == "files", let id,
               let data = await IdeStore.shared.apiData("GET", "/api/files/\(id)"), !Task.isCancelled {
                picture = NSImage(data: data)
            }
        }
    }
}
// The history host receives native file promises without covering the hosted scroll view
// or intercepting mouse events used for scrolling and selecting text.
final class ChatHistoryHostingView: NSHostingView<ChatView> {
    var attach: (URL) -> Void = { _ in }
    var failed: () -> Void = {}
    private func acceptsPromise(_ board: NSPasteboard) -> Bool {
        board.canReadObject(forClasses: [NSFilePromiseReceiver.self], options: nil)
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        acceptsPromise(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        acceptsPromise(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender)
    }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        acceptsPromise(sender.draggingPasteboard) || super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        ChatAttachments.receivePromises(sender.draggingPasteboard, attach: attach, failed: failed) || super.performDragOperation(sender)
    }
}

struct ChatHistoryDropHost: NSViewRepresentable {
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void
    let attach: (URL) -> Void
    let failed: () -> Void
    func makeNSView(context: Context) -> ChatHistoryHostingView {
        let view = ChatHistoryHostingView(rootView: ChatView(s: s, onQuote: onQuote))
        view.registerForDraggedTypes(NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.attach = attach; view.failed = failed
        return view
    }
    func updateNSView(_ view: ChatHistoryHostingView, context: Context) {
        view.attach = attach; view.failed = failed
    }
}

// Light Markdown: fenced code as blocks, headings and bullets tidied, the rest inline.
enum Prose {
    static func blocks(_ text: String) -> [(code: Bool, text: String)] {
        var out: [(code: Bool, text: String)] = [], cur: [String] = [], code = false
        for line in text.components(separatedBy: "\n") + ["```"] {
            guard line.trimmingCharacters(in: .whitespaces).hasPrefix("```") else { cur.append(line); continue }
            let t = cur.joined(separator: "\n").trimmingCharacters(in: .newlines)
            if !t.isEmpty { out.append((code, t)) }
            cur = []; code.toggle()
        }
        return out
    }
    static func inline(_ text: String) -> AttributedString {
        let lines = text.components(separatedBy: "\n").map { line -> String in
            let t = line.drop(while: { $0 == " " })
            if t.hasPrefix("#") { let h = t.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces); return h.isEmpty ? line : "**\(h)**" }
            if t.hasPrefix("- ") || t.hasPrefix("* ") { return String(line.prefix(line.count - t.count)) + "• " + t.dropFirst(2) }
            return line
        }
        return (try? AttributedString(markdown: lines.joined(separator: "\n"), options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
    }
    static func attributed(_ text: String, code: Bool) -> NSAttributedString {
        if code {
            return NSAttributedString(string: text, attributes: [
                .font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular),
                .foregroundColor: NSColor(Ink.muted),
            ])
        }
        let base = NSFont(name: "Inter", size: 14.5) ?? NSFont.systemFont(ofSize: 14.5)
        let bold = NSFont(name: "Inter-SemiBold", size: 14.5) ?? NSFont.systemFont(ofSize: 14.5, weight: .semibold)
        let italic = NSFontManager.shared.convert(base, toHaveTrait: .italicFontMask)
        let boldItalic = NSFontManager.shared.convert(bold, toHaveTrait: .italicFontMask)
        let monoFont = NSFont.monospacedSystemFont(ofSize: 13.5, weight: .regular)
        let para = NSMutableParagraphStyle()
        para.lineSpacing = 4
        let parsed = inline(text)
        let out = NSMutableAttributedString()
        for run in parsed.runs {
            let s = String(parsed[run.range].characters)
            let intent = run.inlinePresentationIntent ?? []
            let font: NSFont
            if intent.contains(.code) { font = monoFont }
            else if intent.contains(.stronglyEmphasized) && intent.contains(.emphasized) { font = boldItalic }
            else if intent.contains(.stronglyEmphasized) { font = bold }
            else if intent.contains(.emphasized) { font = italic }
            else { font = base }
            var attrs: [NSAttributedString.Key: Any] = [
                .font: font,
                .foregroundColor: run.link != nil ? NSColor(Ink.link) : NSColor(Ink.text),
                .paragraphStyle: para,
            ]
            if intent.contains(.code) { attrs[.backgroundColor] = NSColor(Ink.card) }
            if let link = run.link { attrs[.link] = link }
            out.append(NSAttributedString(string: s, attributes: attrs))
        }
        return out
    }
}

final class ReplyTextView: NSTextView {
    @MainActor static weak var active: ReplyTextView?
    var sourceText = ""
    var isCode = false
    var wraps = true
    var onQuote: (String) -> Void = { _ in }
    var onSelectionChange: ((String, CGRect)?) -> Void = { _ in }

    var selectedSnippet: String {
        let r = selectedRange()
        guard r.length > 0 else { return "" }
        let ns = string as NSString
        guard r.location >= 0, r.location + r.length <= ns.length else { return "" }
        return ns.substring(with: r).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func selectionRect() -> CGRect {
        let r = selectedRange()
        guard r.length > 0, let lm = layoutManager, let tc = textContainer else { return .zero }
        let gr = lm.glyphRange(forCharacterRange: r, actualCharacterRange: nil)
        var rect = lm.boundingRect(forGlyphRange: gr, in: tc)
        rect.origin.x += textContainerOrigin.x
        rect.origin.y += textContainerOrigin.y
        return rect
    }

    func clearSelection() {
        if selectedRange().length > 0 { setSelectedRange(NSRange(location: 0, length: 0)) }
        onSelectionChange(nil)
        if Self.active === self { Self.active = nil }
    }

    @objc func replyToSelection() {
        let snippet = selectedSnippet
        guard !snippet.isEmpty else { return }
        onQuote(snippet)
        clearSelection()
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = super.menu(for: event) ?? NSMenu()
        if !selectedSnippet.isEmpty {
            let item = NSMenuItem(title: "Reply to selection", action: #selector(replyToSelection), keyEquivalent: "")
            item.target = self
            menu.insertItem(.separator(), at: 0)
            menu.insertItem(item, at: 0)
        }
        return menu
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if window?.firstResponder === self,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == [.command, .shift],
           event.charactersIgnoringModifiers?.lowercased() == "r",
           !selectedSnippet.isEmpty {
            replyToSelection()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func layout() {
        super.layout()
        if wraps, let tc = textContainer, bounds.width > 0, tc.containerSize.width != bounds.width {
            tc.containerSize = NSSize(width: bounds.width, height: .greatestFiniteMagnitude)
        }
    }
}

private struct SelectableTextRepresentable: NSViewRepresentable {
    let text: String
    let code: Bool
    let wraps: Bool
    let onQuote: (String) -> Void
    let onSelectionChange: ((String, CGRect)?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> ReplyTextView {
        let view = ReplyTextView(frame: .zero)
        view.isEditable = false
        view.isSelectable = true
        view.drawsBackground = false
        view.textContainerInset = .zero
        view.textContainer?.lineFragmentPadding = 0
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        view.linkTextAttributes = [
            .foregroundColor: NSColor(Ink.link),
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .cursor: NSCursor.pointingHand,
        ]
        view.delegate = context.coordinator
        apply(view)
        return view
    }

    func updateNSView(_ view: ReplyTextView, context: Context) {
        view.onQuote = onQuote
        view.onSelectionChange = onSelectionChange
        view.wraps = wraps
        if view.sourceText != text || view.isCode != code {
            apply(view)
        }
    }

    private func apply(_ view: ReplyTextView) {
        view.sourceText = text
        view.isCode = code
        view.wraps = wraps
        view.textStorage?.setAttributedString(Prose.attributed(text, code: code))
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ReplyTextView, context: Context) -> CGSize? {
        guard let lm = nsView.layoutManager, let tc = nsView.textContainer else { return nil }
        let targetWidth = wraps ? max(1, proposal.width ?? 680) : CGFloat.greatestFiniteMagnitude
        tc.containerSize = NSSize(width: targetWidth, height: .greatestFiniteMagnitude)
        lm.ensureLayout(for: tc)
        let used = lm.usedRect(for: tc)
        return CGSize(width: wraps ? targetWidth : max(1, ceil(used.width)), height: max(18, ceil(used.height)))
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? ReplyTextView else { return }
            let snippet = view.selectedSnippet
            if snippet.isEmpty {
                view.onSelectionChange(nil)
                if ReplyTextView.active === view { ReplyTextView.active = nil }
            } else {
                if ReplyTextView.active !== view { ReplyTextView.active?.clearSelection() }
                ReplyTextView.active = view
                view.onSelectionChange((snippet, view.selectionRect()))
            }
        }
    }
}

struct SelectableText: View {
    let text: String
    var code = false
    var wraps = true
    let onQuote: (String) -> Void
    @State private var selection: (text: String, rect: CGRect)? = nil
    @State private var width: CGFloat = 0

    var body: some View {
        SelectableTextRepresentable(text: text, code: code, wraps: wraps, onQuote: {
            selection = nil
            onQuote($0)
        }, onSelectionChange: { selection = $0 })
        .background(GeometryReader { g in
            Color.clear.onAppear { width = g.size.width }.onChange(of: g.size.width) { _, w in width = w }
        })
        .overlay(alignment: .topLeading) {
            if let sel = selection {
                let x = max(0, min(sel.rect.midX - 38, max(0, width - 78)))
                let y = sel.rect.minY >= 34 ? sel.rect.minY - 32 : sel.rect.maxY + 6
                Button {
                    let snippet = sel.text
                    selection = nil
                    ReplyTextView.active?.clearSelection()
                    onQuote(snippet)
                } label: {
                    Label("Reply", systemImage: "arrowshape.turn.up.left.fill")
                        .font(inter(12, .semibold))
                        .foregroundStyle(Ink.onHoney)
                        .padding(.horizontal, 10).padding(.vertical, 5)
                        .background(Ink.honey, in: Capsule())
                        .shadow(color: .black.opacity(0.35), radius: 6, y: 2)
                }
                .buttonStyle(HandPlain())
                .help("Reply to selected text (⌘⇧R)")
                .offset(x: x, y: y)
                .zIndex(10)
            }
        }
    }
}

struct MessageView: View, Equatable {
    let e: ChatEntry
    var source = "Orchestrator"   // the task's real source, so an outside harness's lines are never labelled Orchestrator
    let openTask: (Int) -> Void
    let quoteText: (String) -> Void
    static func == (a: MessageView, b: MessageView) -> Bool { a.e == b.e && a.source == b.source }
    var body: some View {
        if e.who == "influence" {
            InfluenceDisclosureView(raw: e.text)
        } else if ["session input", "model input"].contains(e.who) {
            DisclosureGroup(e.who == "session input" ? "Worker instructions · Orchestrator" : "Worker turn input") {
                Text(e.text).font(mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.font(inter(13)).foregroundStyle(Ink.muted)
        } else if e.who == "thinking" {
            VStack(alignment: .leading, spacing: 4) {
                Text("Thinking").font(inter(11.5, .semibold)).foregroundStyle(Ink.faint)
                Text(e.text).font(inter(13).italic()).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
            }.padding(.leading, 10).overlay(alignment: .leading) {
                RoundedRectangle(cornerRadius: 1).fill(Ink.line).frame(width: 2)
            }.frame(maxWidth: .infinity, alignment: .leading)
        } else if e.who.hasPrefix("owner") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(e.text.components(separatedBy: "\n\n").enumerated()), id: \.offset) { _, part in
                    if part.hasPrefix("Attachment: ") {
                        AttachmentPreview(path: String(part.dropFirst("Attachment: ".count)))
                    } else if let quoted = Composer.extractQuote(part) {
                        HStack(alignment: .top, spacing: 8) {
                            RoundedRectangle(cornerRadius: 1.5).fill(Ink.honey).frame(width: 2.5)
                            Text(quoted).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                        }.fixedSize(horizontal: false, vertical: true).padding(.vertical, 2)
                    } else {
                        Text(part).font(inter(14.5)).lineSpacing(3).textSelection(.enabled)
                    }
                }
            }.padding(.horizontal, 14).padding(.vertical, 9)
                .background(Ink.hover, in: RoundedRectangle(cornerRadius: 18)).frame(maxWidth: 560, alignment: .trailing).frame(maxWidth: .infinity, alignment: .trailing)
        } else {
            VStack(alignment: .leading, spacing: 7) {
                if e.task > 0 || ["done", "needs you", "hive", "orchestrator"].contains(e.who) {
                    VStack(alignment: .leading, spacing: 4) {   // sender lines sit in their own block, clear of the text below
                        if e.task > 0 {
                            Button { openTask(e.task) } label: { Text(e.text.hasPrefix("New task #") ? "Open worker #\(e.task) · \(e.tag)" : e.tag).font(inter(13, .semibold)).foregroundStyle(e.who == "done" ? Ink.good : Ink.muted).lineLimit(1).contentShape(Rectangle()) }.buttonStyle(HandPlain())
                        } else if e.who == "done" { Text("Done").font(inter(13, .semibold)).foregroundStyle(Ink.good) }
                        else if e.who == "needs you" { Text("Needs your input").font(inter(13, .semibold)).foregroundStyle(Ink.honey) }
                        if ["hive", "orchestrator"].contains(e.who) { Text(source).font(inter(12, .semibold)).foregroundStyle(Ink.muted) }
                    }
                }
                ForEach(Array(Prose.blocks(e.text).enumerated()), id: \.offset) { _, b in
                    if b.code {
                        ScrollView(.horizontal, showsIndicators: false) {
                            SelectableText(text: b.text, code: true, wraps: false, onQuote: quoteText).padding(12)
                        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
                    } else {
                        SelectableText(text: b.text, onQuote: quoteText)
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct InfluenceDisclosureView: View {
    let raw: String
    @State private var open = false
    private struct Item: Identifiable { let id: String; let refId: Int; let kind, def, changed: String }
    private var items: [Item] {
        guard let d = raw.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any], let arr = (o["items"] as? [[String: Any]]) ?? (o["influences"] as? [[String: Any]]) else { return [] }
        return arr.enumerated().map { i, x in
            Item(id: "\(i)-\(x["id"] ?? 0)", refId: (x["id"] as? NSNumber)?.intValue ?? 0, kind: (x["kind"] as? String) ?? "rule", def: (x["default_action"] as? String) ?? "", changed: (x["changed_to"] as? String) ?? "")
        }.filter { !$0.def.isEmpty || !$0.changed.isEmpty }
    }
    var body: some View {
        let list = items
        if !list.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Button { open.toggle() } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "slider.horizontal.3").font(.system(size: 10)).foregroundStyle(Ink.honey)
                        Text("Adjusted by \(list.count) \(list.count == 1 ? "rule/memory" : "rules & memories")").font(inter(11.5, .medium)).foregroundStyle(Ink.muted)
                        Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(open ? 90 : 0))
                    }.padding(.horizontal, 9).padding(.vertical, 4).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                }.buttonStyle(HandPlain())
                if open {
                    VStack(alignment: .leading, spacing: 7) {
                        ForEach(list) { it in
                            HStack(alignment: .top, spacing: 8) {
                                Tag(text: it.kind == "memory" ? "Memory" : "Rule", color: Ink.honey, fill: Ink.honeyBg).fixedSize()
                                VStack(alignment: .leading, spacing: 2) {
                                    if !it.def.isEmpty { Text("Would have: \(it.def)").font(inter(11.5)).foregroundStyle(Ink.faint) }
                                    if !it.changed.isEmpty { Text("Changed to: \(it.changed)").font(inter(12)).foregroundStyle(Ink.text) }
                                }
                                Spacer(minLength: 4)
                                if it.kind != "memory" && it.refId > 0 { Button("Not useful") { IdeStore.shared.overrideRule(it.refId) }.buttonStyle(Pill()).fixedSize() }
                            }
                        }
                    }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                }
            }
        }
    }
}

// A run of tool calls reads as one quiet line that opens on a click to reveal args & outputs.
struct StepsView: View {
    let steps: [ChatEntry]
    @Binding var open: Bool
    @State private var openSteps: Set<Int> = []
    var body: some View {
        let single = steps.count == 1
        let canOpen = !single || !steps[0].detail.isEmpty
        VStack(alignment: .leading, spacing: 6) {
            if canOpen {
                Button { open.toggle() } label: {
                    HStack(spacing: 5) {
                        Text(single ? steps[0].text : "\(steps.count) steps").font(single ? mono() : inter(12.5)).lineLimit(1)
                        Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold)).rotationEffect(.degrees(open ? 90 : 0))
                    }
                    .foregroundStyle(Ink.faint).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            } else {
                Text(steps[0].text).font(mono()).foregroundStyle(Ink.faint).lineLimit(1)
            }
            if open {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                        VStack(alignment: .leading, spacing: 4) {
                            if !single {
                                if step.detail.isEmpty {
                                    Text(step.text).font(mono(12)).foregroundStyle(Ink.muted).textSelection(.enabled)
                                } else {
                                    Button {
                                        if openSteps.contains(index) { openSteps.remove(index) } else { openSteps.insert(index) }
                                    } label: {
                                        HStack(alignment: .top, spacing: 5) {
                                            Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold))
                                                .rotationEffect(.degrees(openSteps.contains(index) ? 90 : 0))
                                            Text(step.text).font(mono(12)).multilineTextAlignment(.leading)
                                        }.foregroundStyle(Ink.muted).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain())
                                }
                            }
                            if !step.detail.isEmpty && (single || openSteps.contains(index)) {
                                Text(step.detail).font(mono(11.5)).foregroundStyle(Ink.faint).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading).padding(8)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            }
                        }
                    }
                }.padding(.leading, 8)
            }
        }
    }
}

private struct ChatHistoryTop: PreferenceKey {
    static var defaultValue: CGRect = .null
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}

struct ChatScrollPosition: Equatable {
    let nearTop: Bool
    let nearBottom: Bool
    init(offset: CGFloat, content: CGFloat, viewport: CGFloat) {
        nearTop = offset <= 160
        nearBottom = offset + viewport >= content - 80
    }
}

private struct ChatScrollTracking: ViewModifier {
    @Binding var following: Bool
    let loadOlder: () -> Void
    @ViewBuilder func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.defaultScrollAnchor(.bottom, for: .initialOffset)
                .onScrollGeometryChange(for: ChatScrollPosition.self) { geometry in
                    ChatScrollPosition(offset: geometry.contentOffset.y, content: geometry.contentSize.height, viewport: geometry.containerSize.height)
                } action: { _, position in
                    following = position.nearBottom
                    if position.nearTop { loadOlder() }
                }
        } else {
            content
        }
    }
}

struct ChatView: View {
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void
    @State private var opened: Set<Int> = []
    @State private var visibleRow: Int?
    @State private var following = true

    private enum Row: Identifiable {
        case message(ChatEntry), steps(Int, [ChatEntry])
        var id: Int { switch self { case .message(let e): return e.id; case .steps(let id, _): return id } }
    }
    private var rows: [Row] {
        var out: [Row] = []
        var lastMsg = ""
        for e in s.log {
            if e.who == "worker", e.text.hasPrefix("Task #"), (e.text.contains("blocker:") || e.text.contains("needs owner:")) { continue }
            if e.who == "tool" || e.who == "progress" {
                if case .steps(let id, let list)? = out.last { out[out.count - 1] = .steps(id, list + [e]) }
                else { out.append(.steps(e.id, [e])) }
                continue
            }
            let norm = e.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !norm.isEmpty && norm == lastMsg && e.who != "owner" { continue }
            lastMsg = norm
            out.append(.message(e))
        }
        return out
    }

    private func focusTarget(in list: [Row], lid: Int) -> Int? {
        guard lid > 0 else { return nil }
        let hit = list.first { switch $0 { case .message(let e): return e.id == lid; case .steps(_, let st): return st.contains { $0.id == lid } } }
        return (hit ?? list.first { switch $0 { case .message(let e): return e.id >= lid; case .steps(_, let st): return st.contains { $0.id >= lid } } })?.id
    }

    var body: some View {
        let list = rows, focusedId = focusTarget(in: list, lid: s.focusLogId)
        ScrollViewReader { proxy in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                if s.hasOlder {
                    HStack {
                        Spacer()
                        if s.loadingOlder {
                            HStack(spacing: 6) { Spinner(); Text("Loading earlier activity…").font(inter(12)).foregroundStyle(Ink.faint) }
                        } else if s.selectedChat != nil {
                            Button("Load earlier activity") { s.loadOlder() }.buttonStyle(Pill())
                        }
                        Spacer()
                    }.padding(.bottom, 4)
                }
                ForEach(list) { row in
                    let isFocused = focusedId == row.id
                    Group { switch row {
                    case .message(let e): MessageView(e: e, source: s.sourceLabel(e.task), openTask: { s.open(task: $0) }, quoteText: onQuote).equatable()
                    case .steps(let id, let steps):
                        StepsView(steps: steps, open: Binding(get: { opened.contains(id) || isFocused }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                    } }
                    .padding(isFocused ? 8 : 0)
                    .background(isFocused ? Ink.honeyBg : Color.clear, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(isFocused ? Ink.honey.opacity(0.65) : Color.clear))
                    .id(row.id)
                }
                if s.waiting {
                    HStack(spacing: 8) {
                        Spinner()
                        if !s.activeChatStatus.isEmpty {
                            Text(s.activeChatStatus).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2)
                        }
                    }.padding(.vertical, 3)
                }
                Color.clear.frame(height: 1).id("end")
                    .onAppear { if #unavailable(macOS 15.0) { following = true } }
                    .onDisappear { if #unavailable(macOS 15.0) { following = false } }
            }.scrollTargetLayout()
            .background(GeometryReader { geometry in
                Color.clear.preference(key: ChatHistoryTop.self, value: geometry.frame(in: .named("chatScroll")))
            }).frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 14).frame(maxWidth: .infinity)
          }
          .coordinateSpace(name: "chatScroll")
          .scrollPosition(id: $visibleRow, anchor: .top)
          .modifier(ChatScrollTracking(following: $following, loadOlder: { s.loadOlder() }))
          .overlay(alignment: .bottom) {
              if !following && !list.isEmpty {
                  Button {
                      following = true
                      withAnimation { proxy.scrollTo("end", anchor: .bottom) }
                  } label: {
                      Image(systemName: "arrow.down")
                          .font(.system(size: 13, weight: .semibold))
                          .foregroundStyle(Ink.muted)
                          .padding(10)
                          .background(Ink.card, in: Circle())
                  }
                  .buttonStyle(HandPlain())
                  .help("Scroll to latest message")
                  .accessibilityLabel("Scroll to latest message")
                  .padding(.bottom, 8)
              }
          }
          .onPreferenceChange(ChatHistoryTop.self) { frame in
              guard !frame.isNull else { return }
              if #unavailable(macOS 15.0), frame.minY >= -160 { s.loadOlder() }
          }
          .onChange(of: visibleRow) { _, id in
              guard let id, let index = list.firstIndex(where: { $0.id == id }) else { return }
              if index < 5 { s.loadOlder() }
          }
          .onChange(of: s.latestRowId) { _, _ in
              if let tid = focusTarget(in: list, lid: s.focusLogId) {
                  following = false; DispatchQueue.main.async { withAnimation { proxy.scrollTo(tid, anchor: .center) } }
              } else if s.focusLogId <= 0 && following { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          }
          .onChange(of: s.focusLogId) { _, lid in
              guard let tid = focusTarget(in: list, lid: lid) else { return }
              following = false; DispatchQueue.main.async { withAnimation { proxy.scrollTo(tid, anchor: .center) } }
          }
          .onChange(of: s.ownerSendRevision) { _, _ in following = true; DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          .onChange(of: s.selectedChat) { _, _ in
              opened = []; following = s.focusLogId <= 0
              if s.focusLogId <= 0 { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          }
          .onAppear {
              if let tid = focusTarget(in: list, lid: s.focusLogId) {
                  following = false; DispatchQueue.main.async { proxy.scrollTo(tid, anchor: .center) }
              } else if s.focusLogId <= 0 { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          }
        }
        .overlay {
            if list.isEmpty {
                VStack(spacing: 10) {
                    if s.loadingChat {
                        Spinner()
                        Text("Loading activity…").font(inter(13)).foregroundStyle(Ink.faint)
                    } else if !s.chatError.isEmpty {
                        Text(s.chatError).font(inter(13)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
                        Button("Retry") { s.refreshChat() }.buttonStyle(Pill())
                    } else if !s.waiting {
                        Logo(size: 52)
                        if let t = s.task { Text(t.status == "open" ? "Waiting to start…" : t.status.capitalized).font(inter(13)).foregroundStyle(Ink.faint) }
                        else if s.direct {
                            Text("Start a new agent").font(inter(13)).foregroundStyle(Ink.faint)
                        }
                    }
                }
            }
        }
    }
}
