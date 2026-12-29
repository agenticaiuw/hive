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
        let resolved = source.standardizedFileURL
        let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let name = resolved.lastPathComponent.isEmpty ? source.lastPathComponent : resolved.lastPathComponent
        let target = folder.appendingPathComponent(name)
        try FileManager.default.copyItem(at: resolved, to: target)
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

    static func attachFromItemProviders(_ providers: [NSItemProvider], attach: @escaping (URL) -> Void, failed: @escaping () -> Void) -> Bool {
        var handled = false
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                handled = true
                provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                    let resolved: URL? = {
                        if let u = item as? URL { return u }
                        if let u = item as? NSURL { return u as URL }
                        if let d = item as? Data {
                            if let u = URL(dataRepresentation: d, relativeTo: nil) { return u }
                            if let s = String(data: d, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) { return URL(string: s) }
                        }
                        if let s = item as? String { return URL(string: s.trimmingCharacters(in: .whitespacesAndNewlines)) }
                        return nil
                    }()
                    if let url = resolved, url.isFileURL {
                        var isDir: ObjCBool = false
                        let dir = url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue)
                        if dir {
                            DispatchQueue.main.async { attach(url.standardizedFileURL) }
                            return
                        }
                        if let saved = try? copy(url) {
                            DispatchQueue.main.async { attach(saved) }
                            return
                        }
                    }
                    if let imgType = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                        provider.loadDataRepresentation(forTypeIdentifier: imgType.identifier) { data, _ in
                            if let data, !data.isEmpty, let saved = try? save(data, extension: imgType.preferredFilenameExtension ?? "png") {
                                DispatchQueue.main.async { attach(saved) }
                            } else { DispatchQueue.main.async { failed() } }
                        }
                    } else { DispatchQueue.main.async { failed() } }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                handled = true
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    if let data, !data.isEmpty, let saved = try? save(data, extension: type.preferredFilenameExtension ?? "png") {
                        DispatchQueue.main.async { attach(saved) }
                        return
                    }
                    provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                        if let url, let saved = try? copy(url) { DispatchQueue.main.async { attach(saved) } }
                        else { DispatchQueue.main.async { failed() } }
                    }
                }
            }
        }
        return handled
    }
}

@MainActor final class QuotePreviewPanel {
    static let shared = QuotePreviewPanel()
    private var panel: PreviewWindow?
    private var localClickMon: Any?
    private var globalClickMon: Any?

    private final class PreviewWindow: NSPanel {
        var onClose: () -> Void = {}
        override var canBecomeKey: Bool { true }
        override func cancelOperation(_ sender: Any?) { onClose() }
        override func resignKey() { super.resignKey(); onClose() }
        override func keyDown(with event: NSEvent) {
            if event.keyCode == 53 { onClose(); return }
            super.keyDown(with: event)
        }
    }

    func show(title: String, text: String) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        close()
        let screen = NSApp.keyWindow?.screen ?? NSScreen.main
        let fullBounds = screen?.frame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        let visBounds = screen?.visibleFrame ?? fullBounds
        let w: CGFloat = min(560, max(320, visBounds.width * 0.48))
        let estLines = max(2, clean.components(separatedBy: "\n").reduce(0) { $0 + max(1, Int(ceil(Double($1.count) / 62.0))) })
        let h: CGFloat = min(440, max(120, CGFloat(estLines) * 21 + 64))
        let p = PreviewWindow(contentRect: fullBounds, styleMask: [.borderless], backing: .buffered, defer: false)
        p.isFloatingPanel = true; p.level = .floating; p.isOpaque = false; p.backgroundColor = .clear
        p.hasShadow = false; p.isMovableByWindowBackground = false; p.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        p.onClose = { [weak self] in self?.close() }
        let dismiss: () -> Void = { [weak self] in self?.close() }
        let view = ZStack {
            Color(red: 0.05, green: 0.05, blue: 0.06).opacity(0.68)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture(perform: dismiss)
            VStack(alignment: .leading, spacing: 10) {
                if !title.isEmpty {
                    Text(title).font(inter(12, .semibold)).foregroundStyle(Ink.honey)
                }
                ScrollView {
                    Text(verbatim: clean)
                        .font(inter(13.5))
                        .foregroundStyle(Ink.text)
                        .lineSpacing(4)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(18)
            .frame(width: w, height: h, alignment: .topLeading)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Ink.strong))
            .shadow(color: .black.opacity(0.65), radius: 32, y: 14)
            .onTapGesture {}
        }
        .frame(width: fullBounds.width, height: fullBounds.height)
        .preferredColorScheme(.dark)
        p.contentView = FirstClickHostingView(rootView: view)
        panel = p
        p.makeKeyAndOrderFront(nil)
        localClickMon = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self, weak p] ev in
            guard let self, let p, p.isVisible else { return ev }
            if ev.window !== p {
                self.close()
                return nil
            }
            return ev
        }
        globalClickMon = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self, weak p] _ in
            guard let self, let p, p.isVisible else { return }
            if !p.frame.contains(NSEvent.mouseLocation) { Task { @MainActor in self.close() } }
        }
    }

    func close() {
        if let m = localClickMon { NSEvent.removeMonitor(m); localClickMon = nil }
        if let m = globalClickMon { NSEvent.removeMonitor(m); globalClickMon = nil }
        panel?.onClose = {}
        panel?.orderOut(nil)
        panel = nil
    }
}

struct AttachmentPreview: View {
    private static let imageCache: NSCache<NSString, NSImage> = {
        let c = NSCache<NSString, NSImage>()
        c.totalCostLimit = 64 * 1024 * 1024
        return c
    }()
    let path: String
    var compact = false
    @State private var picture: NSImage?

    init(path: String, compact: Bool = false) {
        self.path = path
        self.compact = compact
        _picture = State(initialValue: Self.imageCache.object(forKey: path as NSString))
    }

    static func resolvedSource(for rawPath: String) -> (apiPath: String?, localPath: String?, remoteURL: URL?) {
        let p = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !p.isEmpty else { return (nil, nil, nil) }
        if p.hasPrefix("https://") || p.hasPrefix("http://") {
            if let r = p.range(of: "/api/files/") { return (String(p[r.lowerBound...]), nil, nil) }
            return (nil, nil, URL(string: p))
        }
        if p.hasPrefix("file://") || p.hasPrefix("hive:///") {
            let stripped = p.hasPrefix("file://") ? String(p.dropFirst("file://".count)) : String(p.dropFirst("hive://".count))
            let decoded = stripped.removingPercentEncoding ?? stripped
            return (nil, (decoded as NSString).expandingTildeInPath, nil)
        }
        if p.hasPrefix("/api/files/") || p.hasPrefix("api/files/") {
            let apiPath = p.hasPrefix("/") ? p : "/\(p)"
            let rest = String(apiPath.dropFirst("/api/files".count))
            let localCand = (rest.hasPrefix("/Users/") || rest.hasPrefix("/var/") || rest.hasPrefix("/tmp/") || rest.hasPrefix("/private/")) ? (rest.removingPercentEncoding ?? rest) : nil
            return (apiPath, localCand, nil)
        }
        let expanded = (p as NSString).expandingTildeInPath
        return (nil, expanded, nil)
    }

    private var localURL: URL? {
        Self.resolvedSource(for: path).localPath.map { URL(fileURLWithPath: $0) }
    }
    private var displayName: String {
        let name = (path as NSString).lastPathComponent
        return name.isEmpty ? "Photo" : name
    }

    private func cache(_ img: NSImage) {
        let cost = max(1, Int(img.size.width * img.size.height * 4))
        Self.imageCache.setObject(img, forKey: path as NSString, cost: cost)
        picture = img
    }

    var body: some View {
        Group {
            if let picture {
                Button {
                    ImageLightboxPanel.shared.show(image: picture, title: displayName, localURL: localURL)
                } label: {
                    Image(nsImage: picture).resizable().scaledToFit()
                        .frame(maxWidth: compact ? 132 : 480, maxHeight: compact ? 84 : 320)
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line.opacity(0.85)))
                        .accessibilityLabel("Screenshot: \(displayName)")
                }
                .buttonStyle(HandPlain()).handCursor().help("Click to review photo")
            } else {
                Label(displayName, systemImage: "paperclip").font(inter(12)).lineLimit(1)
            }
        }
        .task(id: path) {
            if let cached = Self.imageCache.object(forKey: path as NSString) {
                picture = cached
                return
            }
            picture = nil
            let src = Self.resolvedSource(for: path)
            if let lp = src.localPath {
                let url = URL(fileURLWithPath: lp)
                if let image = NSImage(contentsOf: url), !Task.isCancelled { cache(image); return }
                if src.apiPath == nil && url.deletingLastPathComponent().lastPathComponent == "files" {
                    let name = url.lastPathComponent
                    let id = name.split(separator: "-", maxSplits: 1).first.flatMap { Int($0) }
                    let apiPath = id.map { "/api/files/\($0)" } ?? "/api/files/\(name)"
                    if let data = await IdeStore.shared.apiData("GET", apiPath), let img = NSImage(data: data), !Task.isCancelled {
                        cache(img); return
                    }
                }
            }
            if let apiPath = src.apiPath {
                if let data = await IdeStore.shared.apiData("GET", apiPath), let img = NSImage(data: data), !Task.isCancelled {
                    cache(img); return
                }
            }
            if let remote = src.remoteURL {
                if let (data, _) = try? await URLSession.shared.data(from: remote), let img = NSImage(data: data), !Task.isCancelled {
                    cache(img)
                }
            }
        }
    }
}

struct ComposerAttachmentTile: View {
    let url: URL
    let onRemove: () -> Void
    private var isImage: Bool {
        UTType(filenameExtension: url.pathExtension)?.conforms(to: .image) == true
    }

    var body: some View {
        if isImage {
            AttachmentPreview(path: url.path, compact: true)
                .fixedSize()
                .overlay(alignment: .topTrailing) {
                    Button(action: onRemove) {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(Ink.text)
                            .frame(width: 18, height: 18)
                            .background(Color.black.opacity(0.74), in: Circle())
                            .overlay(Circle().strokeBorder(Color.white.opacity(0.22), lineWidth: 0.75))
                    }
                    .buttonStyle(HandPlain()).handCursor().help("Remove attachment")
                    .padding(4)
                }
        } else {
            HStack(spacing: 6) {
                Label(url.lastPathComponent, systemImage: "paperclip").font(inter(12)).foregroundStyle(Ink.text).lineLimit(1)
                Button(action: onRemove) {
                    Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.muted)
                }.buttonStyle(HandPlain()).handCursor().help("Remove attachment")
            }
            .padding(.horizontal, 9).padding(.vertical, 5)
            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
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

struct ProseTable: Equatable {
    let headers: [String]
    let rows: [[String]]
}
enum ProseBlock: Equatable {
    case text(String), code(String), table(ProseTable)
}

// Light Markdown: fenced code, Markdown tables, headings, bullets, and inline styling.
enum Prose {
    private static let timeFmt: DateFormatter = {
        let f = DateFormatter(); f.dateFormat = "h:mm a"; return f
    }()
    private static let dateTimeFmt: DateFormatter = {
        let f = DateFormatter(); f.dateFormat = "MMM d, h:mm a"; return f
    }()
    static func formatTimestamp(_ ms: Int64) -> String {
        guard ms > 0 else { return "" }
        let d = Date(timeIntervalSince1970: Double(ms) / 1000.0)
        return Calendar.current.isDateInToday(d) ? timeFmt.string(from: d) : dateTimeFmt.string(from: d)
    }
    private static func isTableRow(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        return t.hasPrefix("|") && t.hasSuffix("|") && t.filter({ $0 == "|" }).count >= 2
    }
    private static func isTableSep(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard isTableRow(t) else { return false }
        let inner = t.trimmingCharacters(in: CharacterSet(charactersIn: "|"))
        let cells = inner.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        return !cells.isEmpty && cells.allSatisfy { !$0.isEmpty && $0.allSatisfy({ $0 == "-" || $0 == ":" }) }
    }
    private static func splitCells(_ line: String) -> [String] {
        var t = line.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("|") { t.removeFirst() }
        if t.hasSuffix("|") { t.removeLast() }
        return t.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }
    static func parsedBlocks(_ text: String) -> [ProseBlock] {
        var out: [ProseBlock] = [], cur: [String] = [], code = false
        let flushProse = {
            var buf: [String] = []
            var i = 0
            let flushBuf = {
                let s = buf.joined(separator: "\n").trimmingCharacters(in: .newlines)
                if !s.isEmpty { out.append(.text(s)) }
                buf.removeAll()
            }
            while i < cur.count {
                if i + 1 < cur.count && isTableRow(cur[i]) && isTableSep(cur[i + 1]) {
                    flushBuf()
                    let headers = splitCells(cur[i])
                    i += 2
                    var rows: [[String]] = []
                    while i < cur.count && isTableRow(cur[i]) {
                        rows.append(splitCells(cur[i]))
                        i += 1
                    }
                    out.append(.table(ProseTable(headers: headers, rows: rows)))
                    continue
                }
                buf.append(cur[i]); i += 1
            }
            flushBuf()
        }
        for line in text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n") + ["```"] {
            guard line.trimmingCharacters(in: .whitespaces).hasPrefix("```") else { cur.append(line); continue }
            if code {
                let t = cur.joined(separator: "\n").trimmingCharacters(in: .newlines)
                if !t.isEmpty { out.append(.code(t)) }
            } else {
                flushProse()
            }
            cur = []; code.toggle()
        }
        return out
    }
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
        syncWrapWidth(bounds.width); lm.ensureLayout(for: tc)
        var rect = lm.boundingRect(forGlyphRange: lm.glyphRange(forCharacterRange: r, actualCharacterRange: nil), in: tc)
        rect.origin.x += textContainerOrigin.x; rect.origin.y += textContainerOrigin.y
        return CGRect(x: rect.minX, y: rect.minY, width: max(rect.width, 4), height: max(rect.height, 14))
    }
    func clearSelection() {
        if selectedRange().length > 0 { setSelectedRange(NSRange(location: 0, length: 0)) }
        QuoteFloatingPanel.shared.hide(ifOwner: self); if Self.active === self { Self.active = nil }
    }
    @objc func replyToSelection() { let s = selectedSnippet; guard !s.isEmpty else { return }; onQuote(s); clearSelection() }
    override func viewWillMove(toWindow newWindow: NSWindow?) { super.viewWillMove(toWindow: newWindow); if newWindow == nil { QuoteFloatingPanel.shared.hide(ifOwner: self) } }
    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); if window != nil { QuoteFloatingPanel.shared.installKeyMonitor() } }
    override func mouseUp(with event: NSEvent) {
        super.mouseUp(with: event)
        let snip = selectedSnippet
        if !snip.isEmpty { if Self.active !== self { Self.active?.clearSelection() }; Self.active = self; QuoteFloatingPanel.shared.show(for: self, snippet: snip) }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = super.menu(for: event) ?? NSMenu()
        if !selectedSnippet.isEmpty {
            let item = NSMenuItem(title: "Quote selection", action: #selector(replyToSelection), keyEquivalent: "e")
            item.keyEquivalentModifierMask = .command
            item.target = self
            menu.insertItem(.separator(), at: 0)
            menu.insertItem(item, at: 0)
        }
        return menu
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if window?.firstResponder === self,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == [.command],
           event.charactersIgnoringModifiers?.lowercased() == "e",
           !selectedSnippet.isEmpty {
            replyToSelection()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    func syncWrapWidth(_ width: CGFloat) {
        guard wraps, let tc = textContainer, width > 1 else { return }
        if abs(tc.containerSize.width - width) > 0.5 {
            tc.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
            layoutManager?.ensureLayout(for: tc)
        }
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        syncWrapWidth(newSize.width)
    }

    override func layout() {
        super.layout()
        if wraps, let tc = textContainer, bounds.width > 1, abs(tc.containerSize.width - bounds.width) > 0.5 {
            syncWrapWidth(bounds.width)
            invalidateIntrinsicContentSize()
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        syncWrapWidth(bounds.width)
        super.draw(dirtyRect)
    }
}

/// Root-level floating child NSPanel for the Quote ⌘E pill so no Hair() divider, card,
/// or ScrollView boundary anywhere in Mac can ever cross over or clip it.
@MainActor final class QuoteFloatingPanel {
    static let shared = QuoteFloatingPanel()
    private var panel: FloatingPanel?; private var panelSize = NSSize(width: 132, height: 34)
    private weak var ownerView: NSView?; private var customRectInView: NSRect?
    private var currentCommit: (() -> Void)?; private var keyMonitor: Any?
    private var scrollObs: NSObjectProtocol?; private var resignObs: NSObjectProtocol?; private var closeObs: NSObjectProtocol?; private var resizeObs: NSObjectProtocol?
    private final class FloatingPanel: NSPanel, VoiceOverlayExemptPanel { override var canBecomeKey: Bool { false }; override var canBecomeMain: Bool { false } }
    private final class PointerHostingView<Content: View>: NSHostingView<Content> {
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
        override func resetCursorRects() { addCursorRect(bounds, cursor: .pointingHand) }
        override func updateTrackingAreas() { super.updateTrackingAreas(); for ta in trackingAreas { removeTrackingArea(ta) }; addTrackingArea(NSTrackingArea(rect: .zero, options: [.cursorUpdate, .mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self, userInfo: nil)) }
        override func cursorUpdate(with event: NSEvent) { NSCursor.pointingHand.set() }
        override func mouseEntered(with event: NSEvent) { NSCursor.pointingHand.set() }
        override func mouseMoved(with event: NSEvent) { NSCursor.pointingHand.set() }
    }
    func installKeyMonitor() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
            guard ev.modifierFlags.intersection([.command, .option, .control, .shift]) == .command, ev.charactersIgnoringModifiers?.lowercased() == "e" else { return ev }
            return MainActor.assumeIsolated { QuoteFloatingPanel.shared.handleCommandE() } ? nil : ev
        }
    }
    @discardableResult func handleCommandE() -> Bool {
        if let rtv = (ownerView as? ReplyTextView) ?? ReplyTextView.active ?? (NSApp.keyWindow?.firstResponder as? ReplyTextView), (rtv.window == nil || rtv.window?.isKeyWindow == true), !rtv.selectedSnippet.isEmpty { rtv.replyToSelection(); return true }
        if let commit = currentCommit, let v = ownerView, (v.window == nil || v.window?.isKeyWindow == true) { commit(); hide(ifOwner: v); return true }
        return false
    }
    func show(for view: ReplyTextView, snippet: String) {
        guard !snippet.isEmpty else { hide(ifOwner: view); return }
        present(for: view, rectInView: nil, snippet: snippet) { [weak view] in
            guard let view else { return }
            view.onQuote(view.selectedSnippet.isEmpty ? snippet : view.selectedSnippet); view.clearSelection()
        }
    }
    func show(for view: NSView, rectInView: NSRect, snippet: String, onCommit: @escaping () -> Void) {
        guard !snippet.isEmpty, !rectInView.isEmpty else { hide(ifOwner: view); return }
        present(for: view, rectInView: rectInView, snippet: snippet, onCommit: onCommit)
    }
    private func present(for view: NSView, rectInView: NSRect?, snippet: String, onCommit: @escaping () -> Void) {
        installKeyMonitor()
        guard !snippet.isEmpty, let parent = view.window, parent.isVisible else { hide(); return }
        let selRect = rectInView ?? (view as? ReplyTextView)?.selectionRect() ?? .zero
        guard !selRect.isEmpty else { hide(); return }
        ownerView = view; customRectInView = rectInView; currentCommit = onCommit
        let pill = Button { [weak self] in
            onCommit()
            self?.hide(ifOwner: view)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "quote.opening").font(.system(size: 10.5, weight: .bold))
                Text("Quote").font(inter(12, .semibold)).lineLimit(1).fixedSize()
                Text("⌘E").font(inter(10.5, .semibold)).lineLimit(1).fixedSize()
                    .padding(.horizontal, 4.5).padding(.vertical, 1)
                    .background(Ink.onHoney.opacity(0.16), in: RoundedRectangle(cornerRadius: 4))
            }
            .fixedSize().foregroundStyle(Ink.onHoney)
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(Ink.honey, in: Capsule()).contentShape(Capsule())
        }
        .buttonStyle(HandPlain()).fixedSize().handCursor()
        .help("Quote selection (⌘E)").padding(4).fixedSize().preferredColorScheme(.dark)

        let host = PointerHostingView(rootView: pill); host.sizingOptions = [.intrinsicContentSize]; host.layoutSubtreeIfNeeded()
        let fit = host.fittingSize, intr = host.intrinsicContentSize
        let sz = NSSize(width: max(132, ceil(max(fit.width, intr.width.isFinite ? intr.width : 0)) + 6), height: max(34, ceil(max(fit.height, intr.height.isFinite ? intr.height : 0))))
        host.frame = NSRect(origin: .zero, size: sz); panelSize = sz
        let p = panel ?? {
            let w = FloatingPanel(contentRect: NSRect(origin: .zero, size: sz),
                                  styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            w.isFloatingPanel = true; w.isOpaque = false; w.backgroundColor = .clear
            w.hasShadow = true; w.hidesOnDeactivate = true
            w.collectionBehavior = [.transient, .ignoresCycle, .fullScreenAuxiliary]
            return w
        }()
        p.contentView = host; panel = p
        if p.parent !== parent { p.parent?.removeChildWindow(p); parent.addChildWindow(p, ordered: .above) }
        installObservers(for: view, parent: parent); reposition()
        if view.visibleRect.isEmpty { DispatchQueue.main.async { [weak self] in self?.reposition() } }
    }
    func reposition() {
        guard let view = ownerView, let p = panel, let parent = view.window, parent.isVisible else { hide(); return }
        let sel = customRectInView ?? (view as? ReplyTextView)?.selectionRect() ?? .zero, vis = view.visibleRect.isEmpty ? view.bounds : view.visibleRect
        guard !sel.isEmpty, !vis.isEmpty, vis.intersects(sel) else { p.orderOut(nil); return }
        let winRect = view.convert(sel.intersection(vis), to: nil), scrRect = parent.convertToScreen(winRect), sz = panelSize, pf = parent.frame
        let x = max(pf.minX + 8, min(scrRect.midX - sz.width / 2, pf.maxX - sz.width - 8)), aboveY = scrRect.maxY + 4, belowY = scrRect.minY - sz.height - 4
        let y = (aboveY + sz.height <= pf.maxY - 36) ? aboveY : max(pf.minY + 8, belowY)
        p.setFrame(NSRect(x: round(x), y: round(y), width: ceil(sz.width), height: ceil(sz.height)), display: true); p.orderFront(nil)
    }
    func hide(ifOwner view: NSView? = nil) {
        if let view, ownerView !== view { return }
        removeObservers(); ownerView = nil; customRectInView = nil; currentCommit = nil
        if let p = panel { p.parent?.removeChildWindow(p); p.orderOut(nil) }
    }

    private func installObservers(for view: NSView, parent: NSWindow) {
        removeObservers()
        let nc = NotificationCenter.default
        if let clip = view.enclosingScrollView?.contentView {
            clip.postsBoundsChangedNotifications = true
            scrollObs = nc.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.reposition() }
            }
        }
        resignObs = nc.addObserver(forName: NSWindow.didResignKeyNotification, object: parent, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.hide() }
        }
        closeObs = nc.addObserver(forName: NSWindow.willCloseNotification, object: parent, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.hide() }
        }
        resizeObs = nc.addObserver(forName: NSWindow.didResizeNotification, object: parent, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.reposition() }
        }
    }

    private func removeObservers() {
        let nc = NotificationCenter.default
        for o in [scrollObs, resignObs, closeObs, resizeObs].compactMap({ $0 }) { nc.removeObserver(o) }
        scrollObs = nil; resignObs = nil; closeObs = nil; resizeObs = nil
    }
}

private struct SelectableTextRepresentable: NSViewRepresentable {
    let text: String; let code: Bool; let wraps: Bool; let onQuote: (String) -> Void
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> ReplyTextView {
        let view = ReplyTextView(frame: .zero)
        view.isEditable = false; view.isSelectable = true; view.drawsBackground = false
        view.textContainerInset = .zero; view.textContainer?.lineFragmentPadding = 0; view.textContainer?.widthTracksTextView = wraps
        view.isVerticallyResizable = false; view.isHorizontallyResizable = false
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); view.setContentHuggingPriority(.defaultLow, for: .horizontal)
        view.linkTextAttributes = [.foregroundColor: NSColor(Ink.link), .underlineStyle: NSUnderlineStyle.single.rawValue, .cursor: NSCursor.pointingHand]
        view.delegate = context.coordinator; apply(view); return view
    }
    func updateNSView(_ view: ReplyTextView, context: Context) {
        view.onQuote = onQuote; view.wraps = wraps; view.textContainer?.widthTracksTextView = wraps
        if view.sourceText != text || view.isCode != code { apply(view) }
    }
    private func apply(_ view: ReplyTextView) {
        view.sourceText = text; view.isCode = code; view.wraps = wraps
        view.textStorage?.setAttributedString(Prose.attributed(text, code: code))
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ReplyTextView, context: Context) -> CGSize? {
        guard let lm = nsView.layoutManager, let tc = nsView.textContainer else { return nil }
        if !wraps {
            tc.containerSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
            lm.ensureLayout(for: tc); let used = lm.usedRect(for: tc)
            return CGSize(width: max(1, ceil(used.width)), height: max(18, ceil(used.height)))
        }
        if let pw = proposal.width, pw <= 1 { return CGSize(width: max(0, pw), height: 18) }
        let fallback: CGFloat = nsView.bounds.width > 1 ? nsView.bounds.width : 560
        let targetWidth: CGFloat = (proposal.width?.isFinite == true) ? max(40, proposal.width!) : fallback
        tc.containerSize = NSSize(width: targetWidth, height: .greatestFiniteMagnitude)
        lm.ensureLayout(for: tc); let used = lm.usedRect(for: tc)
        if nsView.bounds.width > 1 && abs(targetWidth - nsView.bounds.width) > 0.5 {
            tc.containerSize = NSSize(width: nsView.bounds.width, height: .greatestFiniteMagnitude); lm.ensureLayout(for: tc)
        }
        let outW = (proposal.width?.isFinite == true) ? targetWidth : min(targetWidth, max(1, ceil(used.width)))
        return CGSize(width: outW, height: max(18, ceil(used.height)))
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? ReplyTextView else { return }
            let snippet = view.selectedSnippet
            if snippet.isEmpty { QuoteFloatingPanel.shared.hide(ifOwner: view); if ReplyTextView.active === view { ReplyTextView.active = nil } }
            else { if ReplyTextView.active !== view { ReplyTextView.active?.clearSelection() }; ReplyTextView.active = view; QuoteFloatingPanel.shared.show(for: view, snippet: snippet) }
        }
    }
}
struct SelectableText: View {
    let text: String; var code = false; var wraps = true; let onQuote: (String) -> Void
    var body: some View { SelectableTextRepresentable(text: text, code: code, wraps: wraps, onQuote: onQuote) }
}

struct LogInputView: View {
    let entry: ChatEntry; @Binding var open: Bool; @State private var fullText: String?; @State private var failed = false; @State private var attempt = 0
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { open.toggle() } label: {
                HStack(spacing: 7) {
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).rotationEffect(.degrees(open ? 90 : 0))
                    Text(entry.inputLabel ?? "Input").font(inter(13, .medium)); Spacer()
                    Text(open ? "Hide" : "Show").font(inter(12)).foregroundStyle(Ink.faint)
                }.foregroundStyle(Ink.muted).frame(minHeight: 28).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).accessibilityValue(open ? "Expanded" : "Collapsed")
            if open {
                Text("The task, rules and context Hive gave the agent.").font(inter(12)).foregroundStyle(Ink.muted)
                ScrollView {
                    Text(verbatim: fullText ?? entry.text).font(mono(12)).foregroundStyle(Ink.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(12)
                }.frame(maxHeight: 300).fixedSize(horizontal: false, vertical: true).background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
                if let path = entry.fullInputPath, fullText == nil {
                    if failed { Button("Retry loading full input") { failed = false; attempt += 1 }.buttonStyle(Pill()) }
                    else { Text("Loading full input…").font(inter(12)).foregroundStyle(Ink.faint).task(id: attempt) { let res = await IdeStore.shared.api("GET", path, timeout: 30) as? [String: Any]; guard !Task.isCancelled else { return }; fullText = res?["text"] as? String; failed = fullText == nil } }
                }
            }
        }
    }
}

// Renders owner messages in Logs with the exact same inline chip cells used by the Composer (quotes inline, clickable Image 1 / <filename> pills).
struct OwnerInlineMessageView: NSViewRepresentable {
    let raw: String
    var taskId: Int = 0
    var onOpenTask: ((Int) -> Void)? = nil
    static func encodedFromLog(_ text: String, taskId: Int = 0) -> String {
        let parts = text.components(separatedBy: "\n\n")
        var attachedPaths: [String] = []
        for p in parts where p.hasPrefix("Attachment: ") {
            attachedPaths.append(String(p.dropFirst("Attachment: ".count)).trimmingCharacters(in: .whitespacesAndNewlines))
        }
        let isImg: (String) -> Bool = { path in
            let ext = (path as NSString).pathExtension.lowercased()
            return ["png", "jpg", "jpeg", "webp", "gif", "heic", "tiff", "bmp"].contains(ext)
        }
        var consumedAttach: Set<Int> = []
        var pieces: [String] = []
        for p in parts {
            let trimmed = p.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if trimmed.hasPrefix("Attachment: ") { continue }
            if let quoted = Composer.extractQuote(trimmed) {
                if let fuTitle = Self.extractFollowUpTitle(quoted) {
                    pieces.append(ChatTextView.followUpToken(id: max(taskId, 1), title: fuTitle))
                } else {
                    pieces.append("\(ChatTextView.quoteStart)\(quoted)\(ChatTextView.quoteEnd)")
                }
            } else if trimmed.hasPrefix("[Image "), trimmed.hasSuffix("]"), let colon = trimmed.firstIndex(of: ":") {
                let idxStr = trimmed.dropFirst("[Image ".count).prefix { $0.isNumber }
                let n = Int(idxStr) ?? 0
                let name = String(trimmed[trimmed.index(after: colon)..<trimmed.index(before: trimmed.endIndex)]).trimmingCharacters(in: .whitespaces)
                let match = (n > 0 && n <= attachedPaths.count) ? (n - 1) : attachedPaths.firstIndex(where: { ($0 as NSString).lastPathComponent.hasSuffix(name) })
                let path = match.map { consumedAttach.insert($0); return attachedPaths[$0] } ?? name
                pieces.append("\(ChatTextView.imgStart)\(path)\(ChatTextView.imgEnd)")
            } else if trimmed.hasPrefix("[File: "), trimmed.hasSuffix("]") {
                let name = String(trimmed.dropFirst("[File: ".count).dropLast()).trimmingCharacters(in: .whitespaces)
                let match = attachedPaths.firstIndex(where: { ($0 as NSString).lastPathComponent.hasSuffix(name) })
                let path = match.map { consumedAttach.insert($0); return attachedPaths[$0] } ?? name
                pieces.append("\(ChatTextView.fileStart)\(path)\(ChatTextView.fileEnd)")
            } else {
                pieces.append(trimmed)
            }
        }
        for (i, path) in attachedPaths.enumerated() where !consumedAttach.contains(i) {
            pieces.append(isImg(path) ? "\(ChatTextView.imgStart)\(path)\(ChatTextView.imgEnd)" : "\(ChatTextView.fileStart)\(path)\(ChatTextView.fileEnd)")
        }
        return pieces.joined(separator: " ")
    }
    private static func extractFollowUpTitle(_ quoted: String) -> String? {
        let q = quoted.trimmingCharacters(in: .whitespacesAndNewlines)
        for (pre, suf) in [("Follow up on “", "”"), ("Follow up on \"", "\"")] {
            if q.hasPrefix(pre), q.hasSuffix(suf), q.count > pre.count + suf.count {
                let inner = String(q.dropFirst(pre.count).dropLast(suf.count)).trimmingCharacters(in: .whitespacesAndNewlines)
                if !inner.isEmpty { return inner }
            }
        }
        return nil
    }
    func makeNSView(context: Context) -> ChatTextView {
        let v = ChatTextView(frame: NSRect(x: 0, y: 0, width: 532, height: 22))
        v.isEditable = false; v.isSelectable = true; v.drawsBackground = false
        v.baseFontSize = 14.5
        v.font = NSFont(name: "Inter", size: 14.5) ?? NSFont.systemFont(ofSize: 14.5)
        v.textContainerInset = .zero; v.textContainer?.lineFragmentPadding = 0
        v.textContainer?.widthTracksTextView = false
        v.isVerticallyResizable = false; v.isHorizontallyResizable = false
        v.lockReadOnlyWrap = true
        v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        v.setContentHuggingPriority(.defaultLow, for: .horizontal)
        v.onOpenTask = taskId > 0 ? onOpenTask : nil
        v.setEncodedText(Self.encodedFromLog(raw, taskId: taskId))
        return v
    }
    func updateNSView(_ v: ChatTextView, context: Context) {
        v.onOpenTask = taskId > 0 ? onOpenTask : nil
        let enc = Self.encodedFromLog(raw, taskId: taskId)
        if v.encodedText != enc { v.setEncodedText(enc) }
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ChatTextView, context: Context) -> CGSize? {
        guard let tc = nsView.textContainer, let lm = nsView.layoutManager else { return CGSize(width: 240, height: 22) }
        let maxW: CGFloat
        if let pw = proposal.width, pw.isFinite {
            if pw <= 1 { return CGSize(width: max(0, pw), height: 22) }
            maxW = min(532, max(80, pw))
        } else {
            maxW = 532
        }
        tc.containerSize = NSSize(width: maxW, height: .greatestFiniteMagnitude)
        lm.ensureLayout(for: tc)
        let used = lm.usedRect(for: tc)
        let outW = min(maxW, max(44, ceil(used.width) + 2))
        if abs(outW - maxW) > 0.5 {
            tc.containerSize = NSSize(width: outW, height: .greatestFiniteMagnitude)
            lm.ensureLayout(for: tc)
        }
        let outH = max(20, ceil(lm.usedRect(for: tc).height) + 2)
        if nsView.bounds.width > 1 && abs(tc.containerSize.width - nsView.bounds.width) > 0.5 {
            tc.containerSize = NSSize(width: nsView.bounds.width, height: .greatestFiniteMagnitude)
            lm.ensureLayout(for: tc)
        }
        return CGSize(width: outW, height: outH)
    }
}

struct AgentMessage: Equatable {
    let sourceTaskId: Int, senderLabel: String, kindLabel: String, body: String, isSubagent: Bool
    private static func kindName(_ raw: String) -> String {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "fact": return "Fact"
        case "artifact": return "Artifact"
        case "question": return "Question"
        case "lock_release": return "Lock release"
        case "dependency": return "Dependency"
        case "handoff", "": return "Handoff"
        case let k: let s = k.replacingOccurrences(of: "_", with: " "); return s.prefix(1).uppercased() + s.dropFirst()
        }
    }
    private static func cap(_ pat: String, in text: String) -> [String]? {
        guard let re = try? NSRegularExpression(pattern: pat, options: [.caseInsensitive]), let m = re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<m.numberOfRanges).map { m.range(at: $0).location != NSNotFound ? (Range(m.range(at: $0), in: text).map { String(text[$0]) } ?? "") : "" }
    }
    static func parse(_ e: ChatEntry, titleForTask: (Int) -> String = { _ in "" }, isSubagentTask: (Int) -> Bool = { _ in false }) -> AgentMessage? {
        let who = e.who.trimmingCharacters(in: .whitespacesAndNewlines), whoLow = who.lowercased(), raw = e.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.isEmpty || whoLow.isEmpty || whoLow.hasPrefix("owner") || ["influence", "image", "session input", "thinking", "tool", "tool-item", "command", "files", "subagent", "progress", "gate"].contains(whoLow) { return nil }
        func label(_ id: Int, _ inline: String, _ sub: Bool, _ fb: String) -> String {
            let inl = inline.trimmingCharacters(in: .whitespacesAndNewlines); if !inl.isEmpty { return inl }
            let t = id > 0 ? titleForTask(id).trimmingCharacters(in: .whitespacesAndNewlines) : ""
            return !t.isEmpty ? t : (id > 0 ? (sub ? "Subagent #\(id)" : "Worker #\(id)") : fb)
        }
        if let g = cap(#"^\[handoff:([a-z0-9_-]+)\s+from\s+(subagent|worker|agent)\s+#(\d+)(?:\s+\(([^)\n]+)\))?\]:\s*([\s\S]*)$"#, in: raw) {
            let id = Int(g[2]) ?? 0, sub = g[1].lowercased() == "subagent" || (id > 0 && isSubagentTask(id)), b = g[4].trimmingCharacters(in: .whitespacesAndNewlines)
            return AgentMessage(sourceTaskId: id, senderLabel: label(id, g[3], sub, "Agent"), kindLabel: kindName(g[0]), body: b.isEmpty ? raw : b, isSubagent: sub)
        }
        if let g = cap(#"^Handoff\s+\[([a-z0-9_-]+)\]\s+from\s+(?:(subagent|worker)\s+)?#(\d+):\s*([\s\S]*)$"#, in: raw) {
            let id = Int(g[2]) ?? 0, sub = g[1].lowercased() == "subagent" || (id > 0 && isSubagentTask(id)), b = g[3].trimmingCharacters(in: .whitespacesAndNewlines)
            return AgentMessage(sourceTaskId: id, senderLabel: label(id, "", sub, "Agent"), kindLabel: kindName(g[0]), body: b.isEmpty ? raw : b, isSubagent: sub)
        }
        if let g = cap(#"^Message from handoff:\s*([\s\S]*)$"#, in: raw) { let b = g[0].trimmingCharacters(in: .whitespacesAndNewlines); return AgentMessage(sourceTaskId: 0, senderLabel: "Agent", kindLabel: "Handoff", body: b.isEmpty ? raw : b, isSubagent: false) }
        if whoLow == "hive-dependency" { let id = cap(#"\bDependency\s+#(\d+)"#, in: raw).flatMap { Int($0[0]) } ?? 0; return AgentMessage(sourceTaskId: id, senderLabel: label(id, "", false, "Hive dependency"), kindLabel: "Dependency", body: raw, isSubagent: false) }
        if whoLow == "handoff" || whoLow.hasPrefix("worker #") {
            let subHit = whoLow == "handoff" ? cap(#"\bSubagent\s+#(\d+)(?:\s+\(([^)\n]+)\))?"#, in: raw) : nil
            let id = cap(#"^worker\s+#(\d+)"#, in: who).flatMap { Int($0[0]) } ?? subHit.flatMap { Int($0[0]) } ?? 0
            let sub = subHit != nil || (id > 0 && isSubagentTask(id))
            return AgentMessage(sourceTaskId: id, senderLabel: label(id, subHit?[1] ?? "", sub, "Agent"), kindLabel: "Handoff", body: raw, isSubagent: sub)
        }
        return nil
    }
    @MainActor static func parseInStore(_ e: ChatEntry, projectSlug: String?) -> AgentMessage? {
        let projLow = (projectSlug ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return parse(e, titleForTask: { tid in
            if let t = IdeStore.shared.allTasks.first(where: { $0.id == tid }) {
                let sameProj = !projLow.isEmpty && t.project.lowercased() == projLow
                return (t.isSubagentTask || sameProj) ? (!t.title.isEmpty ? t.title : t.displayTitle) : (!t.sessionTitle.isEmpty ? t.sessionTitle : t.displayTitle)
            }
            return IdeStore.shared.subagents.first(where: { $0.taskId == tid })?.name ?? ""
        }, isSubagentTask: { tid in
            if let t = IdeStore.shared.allTasks.first(where: { $0.id == tid }) { return t.isSubagentTask || (!projLow.isEmpty && t.project.lowercased() == projLow && !t.title.isEmpty) }
            return IdeStore.shared.subagents.contains(where: { $0.taskId == tid })
        })
    }
}
struct AgentMessageCard: View {
    let msg: AgentMessage, at: Int64
    var baseDir: String? = nil, projectSlug: String? = nil
    var openAgent: (Int) -> Void = { IdeStore.shared.openAgentView(forTaskId: $0) }; let quoteText: (String) -> Void
    var body: some View {
        let ts = Prose.formatTimestamp(at), isQ = msg.kindLabel.lowercased() == "question", prefix = msg.isSubagent ? "From subagent" : "Message from agent"
        let headerLead = HStack(spacing: 7) { Text(prefix).font(inter(12, .medium)).foregroundStyle(Ink.muted).lineLimit(1); Text(msg.senderLabel).font(inter(12, .medium)).foregroundStyle(Ink.honey).lineLimit(1).truncationMode(.tail) }
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                if msg.sourceTaskId > 0 { Button { openAgent(msg.sourceTaskId) } label: { headerLead }.buttonStyle(HandPlain()).handCursor().help(msg.isSubagent ? "Open subagent: \(msg.senderLabel)" : "Open agent: \(msg.senderLabel)") }
                else { headerLead }
                if isQ { Text("Question").font(inter(12, .medium)).foregroundStyle(Ink.honey).lineLimit(1) }
                Spacer(minLength: 8)
                if !ts.isEmpty { Text(ts).font(inter(11.5).monospacedDigit()).foregroundStyle(Ink.faint).lineLimit(1) }
            }.padding(.horizontal, 14).padding(.vertical, 9)
            Hair()
            RichOutcomeView(markdown: msg.body, baseDir: baseDir, projectSlug: projectSlug, onQuote: quoteText, onOpenLink: { IdeStore.shared.openHiveTarget($0, projectSlug: projectSlug, baseDir: baseDir) }).padding(.horizontal, 14).padding(.vertical, 12).frame(maxWidth: .infinity, alignment: .leading)
        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).clipShape(RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line, lineWidth: 1)).frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct MessageView: View, Equatable {
    let e: ChatEntry
    var source = "Hive"
    var projectSlug: String? = nil
    var baseDir: String? = nil
    let openTask: (Int) -> Void
    let quoteText: (String) -> Void
    @State private var inputOpen = false
    static func == (a: MessageView, b: MessageView) -> Bool { a.e == b.e && a.source == b.source && a.projectSlug == b.projectSlug && a.baseDir == b.baseDir }
    var body: some View {
        if e.who == "orchestrator" { EmptyView() }
        else if e.who == "influence" {
            InfluenceDisclosureView(raw: e.text)
        } else if e.inputLabel != nil {
            LogInputView(entry: e, open: $inputOpen)
        } else if e.who == "thinking" {
            ThinkingGroupView(entries: [e], durationMs: 0, open: $inputOpen)
        } else if e.who == "image" {
            AttachmentPreview(path: e.text).frame(maxWidth: .infinity, alignment: .leading)
        } else if e.who.hasPrefix("owner") {
            VStack(alignment: .trailing, spacing: 3) {
                OwnerInlineMessageView(raw: e.text, taskId: e.task, onOpenTask: openTask)
                    .padding(.horizontal, 14).padding(.vertical, 9)
                    .background(Ink.hover, in: RoundedRectangle(cornerRadius: 18))
                    .frame(maxWidth: 560, alignment: .trailing)
                let ts = Prose.formatTimestamp(e.at), dlv = e.delivery == "queued" ? "Delivering…" : (e.delivery == "sending" ? "Sending…" : (e.delivery == "read" ? "Read" : ""))
                if !ts.isEmpty || !dlv.isEmpty {
                    HStack(spacing: 6) {
                        if !dlv.isEmpty { Text(dlv).font(inter(10.5, e.delivery == "queued" ? .medium : .regular)).foregroundStyle(e.delivery == "queued" ? Ink.honey : Ink.faint) }
                        if !ts.isEmpty { Text(ts).font(inter(10.5)).foregroundStyle(Ink.faint) }
                    }.padding(.trailing, 6)
                }
            }.frame(maxWidth: .infinity, alignment: .trailing)
        } else if let agentMsg = AgentMessage.parseInStore(e, projectSlug: projectSlug) {
            AgentMessageCard(msg: agentMsg, at: e.at, baseDir: baseDir, projectSlug: projectSlug, openAgent: { IdeStore.shared.openAgentView(forTaskId: $0) }, quoteText: quoteText)
        } else {
            VStack(alignment: .leading, spacing: 7) {
                if e.task > 0 || ["done", "needs you", "hive"].contains(e.who) {
                    VStack(alignment: .leading, spacing: 4) {   // sender lines sit in their own block, clear of the text below
                        if e.task > 0 {
                            Button { openTask(e.task) } label: {
                                HStack(spacing: 6) {
                                    if e.text.hasPrefix("New task #") {
                                        Text("Open worker #\(e.task)")
                                    }
                                    if !e.tag.isEmpty {
                                        Text(e.tag).foregroundStyle(e.text.hasPrefix("New task #") ? Ink.faint : (e.who == "done" ? Ink.good : Ink.muted))
                                    }
                                }.font(inter(13, .semibold)).foregroundStyle(e.who == "done" ? Ink.good : Ink.muted).lineLimit(1).contentShape(Rectangle())
                            }.buttonStyle(HandPlain())
                        } else if e.who == "done" { Text("Done").font(inter(13, .semibold)).foregroundStyle(Ink.good) }
                        else if e.who == "needs you" {
                            let nk = e.needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                            let label = hiveNeedsKindLabel(nk)
                            let color: Color = nk == "error" ? Ink.alert : ((nk == "parent" || nk == "harness") ? Ink.muted : Ink.honey)
                            Text(label).font(inter(13, .semibold)).foregroundStyle(color)
                        }
                        if e.who == "hive" { Text("Hive").font(inter(12, .semibold)).foregroundStyle(Ink.muted) }
                    }
                }
                RichOutcomeView(markdown: e.text, baseDir: baseDir, projectSlug: projectSlug, onQuote: quoteText, onOpenLink: { IdeStore.shared.openHiveTarget($0, projectSlug: projectSlug, baseDir: baseDir) })
                    .frame(maxWidth: .infinity, alignment: .leading)
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct InfluenceDisclosureView: View {
    let raw: String
    @State private var open = false
    @State private var expandedIds: Set<String> = []
    struct Item: Identifiable, Equatable { let id: String; let refId: Int; let kind, title, def, changed: String; var quote = "" }

    static func parseItems(_ raw: String) -> [Item] {
        guard let d = raw.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
              let arr = (o["items"] as? [[String: Any]]) ?? (o["influences"] as? [[String: Any]]) else { return [] }
        let str = { (x: [String: Any], k: String) in (x[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
        return arr.enumerated().map { i, x in
            let k = str(x, "kind").lowercased()
            return Item(id: "\(i)-\(x["id"] ?? 0)", refId: (x["id"] as? NSNumber)?.intValue ?? 0,
                        kind: k.isEmpty ? "rule" : k, title: str(x, "title"), def: str(x, "default_action"),
                        changed: str(x, "changed_to"), quote: str(x, "quote"))
        }.filter { !$0.def.isEmpty || !$0.changed.isEmpty }
    }

    static func resolveDisplay(_ item: Item, rules: [RuleItem], facts: [Fact]) -> (title: String, detail: String, quote: String, target: String) {
        let clean = { (s: String) in s.trimmingCharacters(in: .whitespacesAndNewlines) }
        let fallback = clean(item.title)
        if item.kind.lowercased() == "memory" {
            let fact = item.refId > 0 ? (facts.first { $0.memId == item.refId } ?? facts.first { $0.memId == 0 && $0.id == item.refId }) : nil
            let key = clean(fact?.key ?? "")
            let title = !key.isEmpty ? key : (!fallback.isEmpty ? fallback : "Knowledge Base entry")
            return (title, clean(fact?.value ?? ""), "", "hive://knowledge?tab=facts")
        }
        let rule = item.refId > 0 ? rules.first { $0.id == item.refId } : nil
        let text = clean(rule?.text ?? "")
        let title = !text.isEmpty ? text : (!fallback.isEmpty ? fallback : "Rule")
        let detail = rule.map { let sc = clean($0.scope); return sc.isEmpty ? "Global" : sc } ?? ""
        return (title, detail, clean(item.quote), "hive://settings?tab=rules")
    }

    var body: some View {
        let list = Self.parseItems(raw)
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
                    let rules = IdeStore.shared.rules, facts = IdeStore.shared.facts
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(list) { it in
                            let info = Self.resolveDisplay(it, rules: rules, facts: facts)
                            let expanded = expandedIds.contains(it.id)
                            let isMem = it.kind == "memory"
                            HStack(alignment: .top, spacing: 8) {
                                Tag(text: isMem ? "Memory" : "Rule", color: Ink.honey, fill: Ink.honeyBg).fixedSize()
                                VStack(alignment: .leading, spacing: 3) {
                                    Button {
                                        if expanded { expandedIds.remove(it.id) } else { expandedIds.insert(it.id) }
                                    } label: {
                                        HStack(alignment: .firstTextBaseline, spacing: 4) {
                                            Text(info.title).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(expanded ? nil : 2).multilineTextAlignment(.leading)
                                            Image(systemName: "chevron.right").font(.system(size: 8, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(expanded ? 90 : 0))
                                        }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain())
                                    if expanded {
                                        if !info.detail.isEmpty { Text(isMem ? info.detail : "Scope: \(info.detail)").font(inter(11.5)).foregroundStyle(Ink.muted).textSelection(.enabled) }
                                        if !info.quote.isEmpty { Text("“\(info.quote)”").font(inter(11)).foregroundStyle(Ink.faint).textSelection(.enabled) }
                                    }
                                    if !it.def.isEmpty { Text("Would have: \(it.def)").font(inter(11.5)).foregroundStyle(Ink.faint).textSelection(.enabled) }
                                    if !it.changed.isEmpty { Text("Changed to: \(it.changed)").font(inter(12)).foregroundStyle(Ink.text).textSelection(.enabled) }
                                }.frame(maxWidth: .infinity, alignment: .leading)
                                HStack(spacing: 6) {
                                    Button("Open") { IdeStore.shared.openHiveTarget(info.target) }.buttonStyle(Pill()).fixedSize()
                                    if !isMem && it.refId > 0 { Button("Not useful") { IdeStore.shared.overrideRule(it.refId) }.buttonStyle(Pill()).fixedSize() }
                                }
                            }
                            if it.id != list.last?.id { Hair() }
                        }
                    }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                }
            }
        }
    }
}

// A run of tool calls reads as one quiet line that opens on a click to reveal args & outputs.
struct StepsView: View {
    let steps: [ChatEntry]; var projectSlug: String? = nil; var baseDir: String? = nil
    @Binding var open: Bool; @State private var openSteps: Set<Int> = []
    private func icon(for kind: String) -> String {
        ["edit": "pencil", "read": "doc.text", "cmd": "terminal", "agent": "arrow.turn.up.right", "subagent": "person.2", "task": "checklist", "browser": "globe"][kind] ?? "wrench"
    }
    private func openFile(_ p: String) {
        if IdeStore.shared.openFileTab(path: p, projectSlug: projectSlug, baseDir: baseDir) == nil { IdeStore.shared.openHiveTarget(p, projectSlug: projectSlug, baseDir: baseDir) }
    }
    private func displayOutput(_ raw: String) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), low = t.lowercased()
        return (t.isEmpty || IdeStore.isRawJSONPayload(t) || low.hasPrefix("<!doctype html") || low.hasPrefix("<html")) ? "" : IdeStore.stripTrailingEndTurn(t)
    }
    private func hasBody(_ s: ChatEntry) -> Bool { !s.stepInput.isEmpty || !displayOutput(s.stepOutput).isEmpty || (!s.detail.isEmpty && !IdeStore.isRawJSONPayload(s.detail)) }
    static func coalesceSteps(_ raw: [ChatEntry]) -> [ChatEntry] {
        var out: [ChatEntry] = []
        let norm = { (s: String) in s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        for st in raw {
            let k = norm(st.stepKind), t = norm(st.text), inp = norm(st.stepInput)
            let hit = !t.isEmpty ? out.lastIndex(where: { p in
                norm(p.stepKind) == k && norm(p.text) == t && (p.stepBadge == "running" || norm(p.stepInput) == inp || p.stepInput.isEmpty || inp.isEmpty) && (p.at == 0 || st.at == 0 || abs(st.at - p.at) <= 30_000)
            }) : nil
            if let idx = hit {
                var prev = out[idx]
                if !st.stepInput.isEmpty { prev.stepInput = st.stepInput }
                if !st.stepOutput.isEmpty { prev.stepOutput = st.stepOutput }
                if !st.stepDiff.isEmpty { prev.stepDiff = st.stepDiff }
                if !st.detail.isEmpty { prev.detail = st.detail }
                prev.stepAdded = max(prev.stepAdded, st.stepAdded); prev.stepRemoved = max(prev.stepRemoved, st.stepRemoved)
                if st.stepBadge != "running" || prev.stepBadge.isEmpty { prev.stepBadge = st.stepBadge }
                prev.at = max(prev.at, st.at); out[idx] = prev
            } else { out.append(st) }
        }
        return out
    }
    @ViewBuilder private func terminalText(_ raw: String, fallbackColor: Color = Ink.muted) -> some View {
        Text(TraceCraftHelpers.renderAnsiTerminalOutput(raw, projectSlug: projectSlug, baseDir: baseDir))
            .font(mono(11.5)).foregroundStyle(fallbackColor).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.openURL, OpenURLAction { url in IdeStore.shared.openHiveTarget(url.absoluteString, projectSlug: projectSlug, baseDir: baseDir); return .handled })
    }
    @ViewBuilder private func stepRow(_ step: ChatEntry, expandable: Bool, expanded: Bool, toggle: @escaping () -> Void) -> some View {
        let fp = TraceCraftHelpers.stepFilePath(for: step)
        HStack(spacing: 6) {
            if expandable {
                Button(action: toggle) { Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold)).rotationEffect(.degrees(expanded ? 90 : 0)).foregroundStyle(Ink.faint).frame(width: 14, height: 18).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
            }
            if let fp {
                Button { openFile(fp) } label: { HStack(spacing: 5) { FileTypeIcon(path: fp, size: 12); Text(step.text).font(inter(12, .medium)).foregroundStyle(Ink.text).lineLimit(1) }.contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Open \(fp)")
            } else {
                Button { if expandable { toggle() } } label: {
                    HStack(spacing: 6) { Image(systemName: icon(for: step.stepKind)).font(.system(size: 10.5, weight: .medium)).foregroundStyle(Ink.muted); Text(step.text).font(step.stepKind == "cmd" ? mono(11.5) : inter(12, .medium)).foregroundStyle(Ink.muted).lineLimit(1) }.contentShape(Rectangle())
                }.buttonStyle(HandPlain()).disabled(!expandable)
            }
            if step.stepAdded > 0 { Text("+\(step.stepAdded)").font(mono(11)).foregroundStyle(Ink.good) }
            if step.stepRemoved > 0 { Text("-\(step.stepRemoved)").font(mono(11)).foregroundStyle(Ink.alert) }
            if !step.stepBadge.isEmpty { let err = step.stepBadge == "failed" || step.stepBadge == "error"; Tag(text: step.stepBadge, color: err ? Ink.alert : Ink.honey, fill: err ? Ink.alertBg : Ink.honeyBg).fixedSize() }
            Spacer(minLength: 0)
        }
    }
    @ViewBuilder private func stepBody(_ step: ChatEntry) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if !step.stepInput.isEmpty {
                VStack(alignment: .leading, spacing: 3) {
                    Text(step.stepKind == "agent" ? "Sent input" : (step.stepKind == "subagent" ? "Brief" : (step.stepKind == "task" ? "Tasks" : "Input"))).font(inter(10.5, .semibold)).foregroundStyle(Ink.faint)
                    if step.stepKind == "edit" || step.stepKind == "read" {
                        let paths = step.stepInput.components(separatedBy: "\n").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
                        ForEach(Array(paths.enumerated()), id: \.offset) { _, p in Button { openFile(p) } label: { Text(p).font(mono(11.5)).foregroundStyle(Ink.link).underline().lineLimit(1).truncationMode(.middle) }.buttonStyle(HandPlain()).handCursor().help("Open \(p)") }
                    } else {
                        Text(step.stepInput).font(["agent", "subagent", "task"].contains(step.stepKind) ? inter(12) : mono(11.5)).foregroundStyle(Ink.text).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            let cleanOut = displayOutput(step.stepOutput)
            if !cleanOut.isEmpty { VStack(alignment: .leading, spacing: 3) { Text("Output").font(inter(10.5, .semibold)).foregroundStyle(Ink.faint); terminalText(cleanOut) } }
            if step.stepInput.isEmpty && cleanOut.isEmpty && !step.detail.isEmpty && !IdeStore.isRawJSONPayload(step.detail) { terminalText(step.detail, fallbackColor: Ink.faint) }
        }.padding(.leading, 16).padding(.vertical, 3)
    }
    var body: some View {
        let list = Self.coalesceSteps(steps)
        let single = list.count == 1
        VStack(alignment: .leading, spacing: 6) {
            if single, let first = list.first { stepRow(first, expandable: hasBody(first), expanded: open) { open.toggle() } }
            else {
                Button { open.toggle() } label: {
                    HStack(spacing: 6) { Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold)).rotationEffect(.degrees(open ? 90 : 0)); Text(TraceCraftHelpers.summarizeStepGroup(list)).font(inter(12.5, .medium)); Spacer(minLength: 0) }.foregroundStyle(Ink.faint).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor()
            }
            if open {
                VStack(alignment: .leading, spacing: 7) {
                    ForEach(Array(list.enumerated()), id: \.offset) { index, step in
                        VStack(alignment: .leading, spacing: 4) {
                            if !single { stepRow(step, expandable: hasBody(step), expanded: openSteps.contains(index)) { if openSteps.contains(index) { openSteps.remove(index) } else { openSteps.insert(index) } } }
                            if hasBody(step) && (single || openSteps.contains(index)) { stepBody(step) }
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
    let offset: CGFloat
    let content: CGFloat
    let viewport: CGFloat
    let nearTop: Bool
    let nearBottom: Bool
    init(offset: CGFloat, content: CGFloat, viewport: CGFloat) {
        self.offset = offset
        self.content = content
        self.viewport = viewport
        nearTop = offset <= 160
        nearBottom = content <= viewport + 16 || offset + viewport >= content - 80
    }
    static func nextFollowing(wasFollowing: Bool, old: ChatScrollPosition, new: ChatScrollPosition) -> (following: Bool, pinToBottom: Bool) {
        if new.nearBottom { return (true, false) }
        // Initial hydration from empty/short content to full log height must stay pinned at the latest messages.
        if wasFollowing && old.content <= old.viewport + 16 && new.content > new.viewport + 16 && new.offset <= 24 {
            return (true, true)
        }
        // Content grew (e.g., async screenshot decoded or new output arrived) without the user scrolling up: stay pinned at the bottom.
        if wasFollowing && new.content > old.content + 1 && new.offset >= old.offset - 4 {
            return (true, true)
        }
        return (false, false)
    }
}

private struct ChatScrollTracking: ViewModifier {
    @Binding var following: Bool
    let loadOlder: () -> Void
    let pinToBottom: () -> Void
    @ViewBuilder func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.defaultScrollAnchor(.bottom, for: .initialOffset)
                .onScrollGeometryChange(for: ChatScrollPosition.self) { geometry in
                    ChatScrollPosition(offset: geometry.visibleRect.minY, content: geometry.contentSize.height, viewport: geometry.visibleRect.height)
                } action: { old, position in
                    let next = ChatScrollPosition.nextFollowing(wasFollowing: following, old: old, new: position)
                    following = next.following
                    if next.pinToBottom { pinToBottom() }
                    if position.nearTop && (!old.nearTop || (position.offset <= 24 && position.content != old.content)) { loadOlder() }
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
    @State private var following = true
    @State private var showAgentChatReplies = false
    @State private var visibleCount = 35

    enum Row: Identifiable, Equatable {
        case message(ChatEntry), steps(Int, [ChatEntry]), thinking(Int, [ChatEntry], Int64)
        var id: Int { switch self { case .message(let e): return e.id; case .steps(let id, _): return id; case .thinking(let id, _, _): return id } }
        var firstAt: Int64 { switch self { case .message(let e): return e.at; case .steps(_, let l): return l.first?.at ?? 0; case .thinking(_, let l, _): return l.first?.at ?? 0 } }
    }
    private var hasChecklistTasks: Bool {
        guard let gk = s.task?.groupKey else { return false }
        return s.tasks.contains { $0.status != "dropped" && !$0.isSubagentTask && $0.mode == "checklist" && $0.groupKey == gk }
    }
    private var footerStatus: String {
        guard let t = s.task, t.status == "working" else { return "" }
        let raw = t.progress.trimmingCharacters(in: .whitespacesAndNewlines), p = raw.hasPrefix("[working] ") ? String(raw.dropFirst(10)) : raw
        if !p.isEmpty && !p.hasPrefix("[done] ") && !p.hasPrefix("[blocked] ") && !p.hasPrefix("[needs] ") { return p }
        let gk = t.groupKey
        return s.tasks.lazy.filter { $0.status == "working" && !$0.isSubagentTask && $0.mode == "checklist" && $0.groupKey == gk }.max { ($0.updated, $0.id) < ($1.updated, $1.id) }.map { "Working on \($0.title)" } ?? ""
    }
    static func visibleRows(from log: [ChatEntry], hasChecklist: Bool, showRawReplies: Bool, isWaiting: Bool) -> [Row] {
        var out: [Row] = [], lastMsg = "", seenBanners = Set<String>()
        let suppressAgentWalls = hasChecklist && !showRawReplies
        let lastTurn = log.lastIndex { $0.who.hasPrefix("owner") || $0.who == "agent" || $0.who == "done" } ?? -1
        for (i, raw) in log.enumerated() {
            if raw.who == "orchestrator" { continue }
            if raw.who == "worker", raw.text.hasPrefix("Task #"), (raw.text.contains("blocker:") || raw.text.contains("needs owner:")) { continue }
            if suppressAgentWalls && raw.who == "agent" { continue }
            if raw.who == "tool" || raw.who == "progress" {
                let t = raw.text.trimmingCharacters(in: .whitespacesAndNewlines)
                if t.isEmpty || IdeStore.isRawJSONPayload(t) { continue }
                var e = raw; if e.stepBadge == "running" && (!isWaiting || i < lastTurn) { e.stepBadge = "" }
                if case .steps(let id, let list)? = out.last { out[out.count - 1] = .steps(id, list + [e]) } else { out.append(.steps(e.id, [e])) }
                continue
            }
            if raw.who == "thinking" {
                let cleaned = IdeStore.stripTrailingEndTurn(raw.text).trimmingCharacters(in: .whitespacesAndNewlines)
                if cleaned.isEmpty || IdeStore.isRawJSONPayload(cleaned) { continue }
                var e = raw; e.text = cleaned
                if case .thinking(let id, let list, _)? = out.last { out[out.count - 1] = .thinking(id, list + [e], 0) } else { out.append(.thinking(e.id, [e], 0)) }
                continue
            }
            var entry = raw
            if !entry.who.hasPrefix("owner") && entry.who != "influence" && entry.who != "image" && entry.inputLabel == nil {
                let cleaned = IdeStore.stripTrailingEndTurn(entry.text)
                if cleaned.isEmpty || IdeStore.isRawJSONPayload(cleaned) { continue }
                entry.text = cleaned
            }
            let norm = entry.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if ["hive", "system"].contains(entry.who) && !norm.isEmpty && !seenBanners.insert("\(entry.who)|\(norm)").inserted { continue }
            if !norm.isEmpty && norm == lastMsg && !entry.who.hasPrefix("owner") && entry.inputLabel == nil { continue }
            lastMsg = norm; out.append(.message(entry))
        }
        for i in out.indices {
            if case .thinking(let id, let list, _) = out[i] {
                out[i] = .thinking(id, list, TraceCraftHelpers.thoughtDurationMs(for: list, nextAt: i + 1 < out.count ? out[i + 1].firstAt : nil))
            }
        }
        return out
    }
    private var rows: [Row] { Self.visibleRows(from: s.executionLog, hasChecklist: hasChecklistTasks, showRawReplies: showAgentChatReplies, isWaiting: s.waiting) }

    private func scrollToLatest(_ proxy: ScrollViewProxy) {
        guard s.focusLogId <= 0 else { return }
        DispatchQueue.main.async {
            guard s.focusLogId <= 0 else { return }
            proxy.scrollTo("end", anchor: .bottom)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) {
            guard following && s.focusLogId <= 0 else { return }
            proxy.scrollTo("end", anchor: .bottom)
        }
    }

    private func focusTarget(in list: [Row], lid: Int) -> Int? {
        guard lid > 0 else { return nil }
        let hit = list.first { switch $0 { case .message(let e): return e.id == lid; case .steps(_, let l), .thinking(_, let l, _): return l.contains { $0.id == lid } } }
        return (hit ?? list.first { switch $0 { case .message(let e): return e.id >= lid; case .steps(_, let l), .thinking(_, let l, _): return l.contains { $0.id >= lid } } })?.id
    }

    var body: some View {
        let list = rows, focusedId = focusTarget(in: list, lid: s.focusLogId)
        let shown = (list.count > visibleCount && focusedId == nil) ? Array(list.suffix(visibleCount)) : list
        ScrollViewReader { proxy in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                if let t = s.task, !t.proofStrip.items.isEmpty {
                    HStack(spacing: 12) {
                        ForEach(Array(t.proofStrip.items.enumerated()), id: \.offset) { _, item in
                            Text(item)
                        }
                        Spacer(minLength: 8)
                        if hasChecklistTasks {
                            Button(showAgentChatReplies ? "Hide agent prose" : "Show raw replies") { showAgentChatReplies.toggle() }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(inter(11.5, .medium)).foregroundStyle(Ink.faint)
                        }
                    }
                    .font(inter(12.5).monospacedDigit())
                    .foregroundStyle(t.checksFailed > 0 || t.toolErrors > 0 ? Ink.alert : Ink.muted)
                    .help(t.proofStrip.help)
                } else if hasChecklistTasks {
                    HStack {
                        Text("Agent deliverables live in Tasks & Outcomes.").font(inter(12)).foregroundStyle(Ink.faint)
                        Spacer()
                        Button(showAgentChatReplies ? "Hide agent prose" : "Show raw replies") { showAgentChatReplies.toggle() }
                            .buttonStyle(HandPlain()).handCursor()
                            .font(inter(11.5, .medium)).foregroundStyle(Ink.muted)
                    }
                }
                if s.hasOlder || shown.count < list.count {
                    HStack {
                        Spacer()
                        if shown.count < list.count { Button("Show earlier logs (\(list.count - shown.count) more)") { visibleCount += 60 }.buttonStyle(Pill()) }
                        else if s.loadingOlder { HStack(spacing: 6) { Spinner(); Text("Loading earlier logs…").font(inter(12)).foregroundStyle(Ink.faint) } }
                        else { Button("Load earlier logs") { s.loadOlder() }.buttonStyle(Pill()) }
                        Spacer()
                    }.padding(.bottom, 4)
                }
                let pSlug = s.task.map { CalmRailModel.canonicalProjectSlug($0.project, projects: s.projects) }.flatMap { $0.isEmpty ? nil : $0 }
                let pDir = pSlug.flatMap { s.resolvedProjectBaseDir(slug: $0) }
                ForEach(shown) { row in
                    let isFocused = focusedId == row.id
                    Group { switch row {
                    case .message(let e):
                        if e.inputLabel != nil { LogInputView(entry: e, open: Binding(get: { opened.contains(e.id) }, set: { if $0 { opened.insert(e.id); following = false } else { opened.remove(e.id) } })) }
                        else { MessageView(e: e, source: s.sourceLabel(e.task), projectSlug: pSlug, baseDir: pDir, openTask: { s.open(task: $0) }, quoteText: onQuote).equatable() }
                    case .steps(let id, let steps):
                        StepsView(steps: steps, projectSlug: pSlug, baseDir: pDir, open: Binding(get: { opened.contains(id) || isFocused }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                    case .thinking(let id, let entries, let dur):
                        ThinkingGroupView(entries: entries, durationMs: dur, live: s.waiting && row.id == shown.last?.id, open: Binding(get: { opened.contains(id) || isFocused }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                    } }
                    .padding(isFocused ? 8 : 0)
                    .background(isFocused ? Ink.honeyBg : Color.clear, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(isFocused ? Ink.honey.opacity(0.65) : Color.clear))
                    .id(row.id)
                }
                if s.waiting {
                    let st = footerStatus
                    HStack(spacing: 8) { Spinner(); if !st.isEmpty { Text(st).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2) } }.padding(.vertical, 3)
                }
                Color.clear.frame(height: 1).id("end")
                    .onAppear { if #unavailable(macOS 15.0) { following = true } }
                    .onDisappear { if #unavailable(macOS 15.0) { following = false } }
            }
            .background(GeometryReader { geometry in
                Color.clear.preference(key: ChatHistoryTop.self, value: geometry.frame(in: .named("chatScroll")))
            }).frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 14).frame(maxWidth: .infinity)
          }
          .coordinateSpace(name: "chatScroll")
          .modifier(ChatScrollTracking(following: $following, loadOlder: { s.loadOlder() }, pinToBottom: {
              if s.focusLogId <= 0 { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          }))
          .overlay(alignment: .bottom) {
              if !following && !list.isEmpty {
                  Button { following = true; withAnimation { proxy.scrollTo("end", anchor: .bottom) } } label: {
                      Image(systemName: "arrow.down").font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.muted).padding(10).background(Ink.card, in: Circle())
                  }.buttonStyle(HandPlain()).help("Scroll to latest message").accessibilityLabel("Scroll to latest message").padding(.bottom, 8)
              }
          }
          .onPreferenceChange(ChatHistoryTop.self) { frame in
              guard !frame.isNull else { return }
              if #unavailable(macOS 15.0), frame.minY >= -160 { s.loadOlder() }
          }
          .onChange(of: s.latestRowId) { _, _ in
              if let tid = focusTarget(in: list, lid: s.focusLogId) { following = false; DispatchQueue.main.async { withAnimation { proxy.scrollTo(tid, anchor: .center) } } }
              else if s.focusLogId <= 0 && following { scrollToLatest(proxy) }
          }
          .onChange(of: s.loadingChat) { wasLoading, isLoading in if wasLoading && !isLoading && following && s.focusLogId <= 0 { scrollToLatest(proxy) } }
          .onChange(of: shown.count) { oldCount, newCount in if newCount > oldCount && following && s.focusLogId <= 0 { scrollToLatest(proxy) } }
          .onChange(of: s.focusLogId) { _, lid in
              guard let tid = focusTarget(in: list, lid: lid) else { return }
              following = false; DispatchQueue.main.async { withAnimation { proxy.scrollTo(tid, anchor: .center) } }
          }
          .onChange(of: s.ownerSendRevision) { _, _ in following = true; scrollToLatest(proxy) }
          .onChange(of: s.selectedChat) { _, _ in opened = []; visibleCount = 35; following = s.focusLogId <= 0; scrollToLatest(proxy) }
          .onAppear {
              if s.log.isEmpty && !s.loadingChat && s.selectedChat != nil { s.refreshChat() }
              if let tid = focusTarget(in: list, lid: s.focusLogId) { following = false; DispatchQueue.main.async { proxy.scrollTo(tid, anchor: .center) } }
              else { following = true; scrollToLatest(proxy) }
          }
        }
        .overlay {
            if list.isEmpty {
                VStack(spacing: 10) {
                    if s.loadingChat || s.waiting {
                        Spinner()
                        Text(s.loadingChat ? "Loading logs…" : (footerStatus.isEmpty ? "Working…" : footerStatus)).font(inter(13)).foregroundStyle(Ink.faint).lineLimit(2).multilineTextAlignment(.center).frame(maxWidth: 420)
                    } else if !s.chatError.isEmpty {
                        Text(s.chatError).font(inter(13)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
                        Button("Retry") { s.refreshChat() }.buttonStyle(Pill())
                    } else {
                        Logo(size: 52)
                        if let t = s.task { Text(t.status == "open" ? "Waiting to start…" : t.status.capitalized).font(inter(13)).foregroundStyle(Ink.faint) }
                        else if s.direct { Text("Start a new agent").font(inter(13)).foregroundStyle(Ink.faint) }
                    }
                }
            }
        }
    }
}
