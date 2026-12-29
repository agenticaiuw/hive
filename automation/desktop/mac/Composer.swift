import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Inline Composer Chips & Composer

final class InlinePillAttachmentCell: NSTextAttachmentCell {
    enum Style { case quote, element, image, folder, file }
    let style: Style
    var prefix: String
    var body: String
    let maxWidth: CGFloat

    private static let honey = NSColor(srgbRed: 0.357, green: 0.608, blue: 0.973, alpha: 1)
    private static let bodyColor = NSColor(srgbRed: 0.95, green: 0.96, blue: 0.97, alpha: 0.95)
    private static let quoteBody = NSColor(srgbRed: 0.78, green: 0.82, blue: 0.88, alpha: 0.92)
    private static let fileFill = NSColor(srgbRed: 0.12, green: 0.14, blue: 0.17, alpha: 0.95)
    private static let fileStroke = NSColor(srgbRed: 0.23, green: 0.26, blue: 0.32, alpha: 0.9)

    init(style: Style, prefix: String = "", body: String, maxWidth: CGFloat = 260) {
        self.style = style; self.prefix = prefix; self.body = body; self.maxWidth = maxWidth
        super.init(textCell: "")
    }
    required init(coder: NSCoder) { self.style = .file; self.prefix = ""; self.body = ""; self.maxWidth = 260; super.init(coder: coder) }

    var displayText: String {
        if prefix.isEmpty { return body }
        if body.isEmpty { return prefix }
        return "\(prefix) \(body)"
    }

    private var label: NSAttributedString {
        if style == .image {
            return NSAttributedString(string: body, attributes: [.font: NSFont.systemFont(ofSize: 12, weight: .semibold), .foregroundColor: Self.honey])
        }
        let out = NSMutableAttributedString()
        if !prefix.isEmpty {
            let pf = NSFont.systemFont(ofSize: style == .folder ? 11.5 : 12, weight: .semibold)
            out.append(NSAttributedString(string: prefix, attributes: [.font: pf, .foregroundColor: Self.honey]))
            if !body.isEmpty {
                out.append(NSAttributedString(string: " ", attributes: [.font: pf, .foregroundColor: Self.bodyColor]))
            }
        }
        if !body.isEmpty {
            let bf = NSFont.systemFont(ofSize: 12, weight: (style == .file || style == .folder) ? .medium : .regular)
            out.append(NSAttributedString(string: body, attributes: [.font: bf, .foregroundColor: style == .quote ? Self.quoteBody : Self.bodyColor]))
        }
        return out
    }

    override func cellSize() -> NSSize { NSSize(width: min(maxWidth, ceil(label.size().width) + 16), height: 20) }
    override func cellBaselineOffset() -> NSPoint { NSPoint(x: 0, y: -4.5) }
    override func draw(withFrame cellFrame: NSRect, in controlView: NSView?) {
        let box = cellFrame.insetBy(dx: 1, dy: 0.5), path = NSBezierPath(roundedRect: box, xRadius: 6, yRadius: 6)
        let fill: NSColor = style == .file ? Self.fileFill : Self.honey.withAlphaComponent(style == .element ? 0.18 : 0.14)
        let stroke: NSColor = style == .file ? Self.fileStroke : Self.honey.withAlphaComponent(style == .element ? 0.52 : 0.42)
        fill.setFill(); path.fill(); stroke.setStroke(); path.lineWidth = 1; path.stroke()
        label.draw(with: box.insetBy(dx: 7, dy: 2.5), options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
    }
}

final class QuoteAttachment: NSTextAttachment {
    let quotedText: String
    init(quotedText: String) {
        self.quotedText = quotedText
        super.init(data: nil, ofType: nil)
        let preview = QuotePreviewFormat.middleEllipsis(quotedText, maxChars: 28)
        attachmentCell = InlinePillAttachmentCell(style: .quote, body: preview.isEmpty ? "Quote" : preview, maxWidth: 230)
    }
    required init?(coder: NSCoder) { self.quotedText = ""; super.init(coder: coder) }
}

final class ElementAttachment: NSTextAttachment {
    let ref: WorkspaceElementRef
    init(ref: WorkspaceElementRef) {
        self.ref = ref
        super.init(data: nil, ofType: nil)
        attachmentCell = InlinePillAttachmentCell(style: .element, prefix: "⌖", body: ref.displayLabel, maxWidth: 250)
    }
    required init?(coder: NSCoder) { self.ref = WorkspaceElementRef(label: "", selector: "", tag: "", text: "", frameHref: "", cropPath: ""); super.init(coder: coder) }
}

final class InlineImageAttachment: NSTextAttachment {
    let path: String
    var index: Int {
        didSet { (attachmentCell as? InlinePillAttachmentCell)?.body = "Image \(index)" }
    }
    init(path: String, index: Int = 1) {
        self.path = path; self.index = max(1, index)
        super.init(data: nil, ofType: nil)
        attachmentCell = InlinePillAttachmentCell(style: .image, body: "Image \(self.index)", maxWidth: 140)
    }
    required init?(coder: NSCoder) { self.path = ""; self.index = 1; super.init(coder: coder) }
}

final class InlineFileAttachment: NSTextAttachment {
    let path: String; let isFolder: Bool
    init(path: String, isFolder: Bool) {
        self.path = path; self.isFolder = isFolder
        super.init(data: nil, ofType: nil)
        let shown = isFolder ? (path as NSString).abbreviatingWithTildeInPath : (path as NSString).lastPathComponent
        let preview = shown.count > 32 ? "\(shown.prefix(16))…\(shown.suffix(13))" : shown
        attachmentCell = InlinePillAttachmentCell(style: isFolder ? .folder : .file, prefix: isFolder ? "Folder" : "", body: preview.isEmpty ? (isFolder ? "" : "File") : preview, maxWidth: 260)
    }
    required init?(coder: NSCoder) { self.path = ""; self.isFolder = false; super.init(coder: coder) }
}

final class FollowUpAttachment: NSTextAttachment {
    let taskId: Int; let title: String
    init(taskId: Int, title: String) {
        self.taskId = taskId; self.title = title
        super.init(data: nil, ofType: nil)
        let shown = title.isEmpty ? "Task" : QuotePreviewFormat.middleEllipsis(title, maxChars: 28)
        attachmentCell = InlinePillAttachmentCell(style: .element, prefix: "↩", body: shown, maxWidth: 240)
    }
    required init?(coder: NSCoder) { self.taskId = 0; self.title = ""; super.init(coder: coder) }
}

final class ChatTextView: NSTextView {
    static let quoteStart: Character = "\u{E000}", quoteEnd: Character = "\u{E001}"
    static let elemStart: Character = "\u{E002}", elemEnd: Character = "\u{E003}"
    static let imgStart: Character = "\u{E004}", imgEnd: Character = "\u{E005}"
    static let fileStart: Character = "\u{E006}", fileEnd: Character = "\u{E007}"
    static let folderStart: Character = "\u{E008}", folderEnd: Character = "\u{E009}"
    static let followUpStart: Character = "\u{E00A}", followUpEnd: Character = "\u{E00B}"
    static func followUpToken(id: Int, title: String) -> String {
        let clean = title.replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: String(followUpStart), with: "").replacingOccurrences(of: String(followUpEnd), with: "").trimmingCharacters(in: .whitespacesAndNewlines)
        return "\(followUpStart)\(id)|\(clean)\(followUpEnd)"
    }
    static func parseFollowUpPayload(_ raw: String) -> (id: Int, title: String)? {
        let parts = raw.split(separator: "|", maxSplits: 1, omittingEmptySubsequences: false)
        guard let first = parts.first, let id = Int(first), id > 0 else { return nil }
        let ttl = parts.count > 1 ? String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines) : ""
        return (id, ttl.isEmpty ? "Task" : ttl)
    }
    var submit: (String) -> Bool = { _ in false }, queueSubmit: ((String) -> Bool)? = nil, attach: (URL) -> Void = { _ in }, attachmentError: () -> Void = {}
    var onEscape: (() -> Void)? = nil; var onKeyDown: ((NSEvent) -> Bool)? = nil; var onUserEdit: (() -> Void)? = nil; var onMarkedChange: ((Bool) -> Void)? = nil
    var onOpenTask: ((Int) -> Void)? = nil; var onBeforeSubmit: (() -> Void)? = nil; var onDidClearLiveText: (() -> Void)? = nil
    var minEditorHeight: CGFloat = 28, maxEditorHeight: CGFloat = 160; var onHeightChange: ((CGFloat) -> Void)?
    private var lastReportedHeight: CGFloat = 0; private var lastReportedVisualContent = false
    private var lastSubmitAt: TimeInterval = 0; private var lastSubmitEncoded = ""
    private var cachedAttrFontSize: CGFloat = -1; private var cachedBaseAttrs: [NSAttributedString.Key: Any] = [:]
    private final class UndoTargetBox: NSObject { weak var view: ChatTextView?; init(_ view: ChatTextView) { self.view = view } }
    private lazy var undoBox = UndoTargetBox(self)
    private(set) lazy var editorUndoManager = UndoManager()
    private var activeUndoManager: UndoManager { undoManager ?? editorUndoManager }
    var baseFontSize: CGFloat = 15; var lockReadOnlyWrap = false
    var hasVisualText: Bool { hasMarkedText() || (textStorage?.length ?? 0) > 0 }
    func reportMarkedState(deferCallback: Bool = false) {
        let active = hasVisualText; guard active != lastReportedVisualContent else { return }
        lastReportedVisualContent = active; guard onMarkedChange != nil else { return }
        if deferCallback {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                let live = self.hasVisualText
                self.lastReportedVisualContent = live
                self.onMarkedChange?(live)
            }
        } else {
            onMarkedChange?(active)
        }
    }
    static let lightTextColor = NSColor(Ink.text)
    private static func containsAttachmentChar(_ s: String) -> Bool {
        (s as NSString).range(of: "\u{FFFC}").location != NSNotFound
    }
    private func syncReadOnlyWrapWidth(_ width: CGFloat) {
        guard lockReadOnlyWrap, let tc = textContainer, width > 1 else { return }
        if abs(tc.containerSize.width - width) > 0.5 {
            tc.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
            layoutManager?.ensureLayout(for: tc)
        }
    }
    override func setFrameSize(_ newSize: NSSize) { super.setFrameSize(newSize); syncReadOnlyWrapWidth(newSize.width); if !lockReadOnlyWrap && newSize.width > 1 { recalcHeight() } }
    override func layout() {
        super.layout()
        syncReadOnlyWrapWidth(bounds.width)
    }
    override func draw(_ dirtyRect: NSRect) {
        syncReadOnlyWrapWidth(bounds.width)
        super.draw(dirtyRect)
    }
    var baseAttributes: [NSAttributedString.Key: Any] {
        if cachedAttrFontSize != baseFontSize || cachedBaseAttrs.isEmpty {
            cachedAttrFontSize = baseFontSize
            cachedBaseAttrs = [.font: NSFont.systemFont(ofSize: baseFontSize), .foregroundColor: Self.lightTextColor]
        }
        return cachedBaseAttrs
    }
    private func enforceDarkModeTextStyle(fullDocument: Bool = false) {
        // Never mutate textStorage or typingAttributes mid-IME composition (corrupts marked text / inline prediction).
        guard !hasMarkedText() else { return }
        typingAttributes = baseAttributes
        guard let ts = textStorage, ts.length > 0 else { return }
        if !fullDocument {
            let sel = selectedRange()
            let probeIdx = min(ts.length - 1, max(0, sel.location > 0 ? sel.location - 1 : 0))
            if ts.attribute(.attachment, at: probeIdx, effectiveRange: nil) == nil,
               let fg = ts.attribute(.foregroundColor, at: probeIdx, effectiveRange: nil) as? NSColor,
               fg === Self.lightTextColor {
                return
            }
        }
        let full = NSRange(location: 0, length: ts.length)
        var fixes: [NSRange] = []
        ts.enumerateAttributes(in: full, options: []) { attrs, range, _ in
            if attrs[.attachment] != nil { return }
            if let fg = attrs[.foregroundColor] as? NSColor, fg === Self.lightTextColor { return }
            let col = (attrs[.foregroundColor] as? NSColor)?.usingColorSpace(.sRGB)
            let tooDark = col == nil || (col!.redComponent * 0.299 + col!.greenComponent * 0.587 + col!.blueComponent * 0.114) < 0.65
            if tooDark { fixes.append(range) }
        }
        if !fixes.isEmpty {
            ts.beginEditing()
            for r in fixes { ts.addAttributes(baseAttributes, range: r) }
            ts.endEditing()
        }
    }
    static let hiveChipPasteboardType = NSPasteboard.PasteboardType("app.hive.composer.encoded")
    private func encodedSubtext(in range: NSRange) -> String {
        guard let ts = textStorage, range.length > 0, range.location >= 0, range.location + range.length <= ts.length else { return "" }
        if !Self.containsAttachmentChar(ts.string) {
            return (range.location == 0 && range.length == ts.length) ? ts.string : (ts.string as NSString).substring(with: range)
        }
        var out = ""
        ts.enumerateAttributes(in: range, options: []) { attrs, sub, _ in
            if let att = attrs[.attachment] as? QuoteAttachment { out += "\(Self.quoteStart)\(att.quotedText)\(Self.quoteEnd)" }
            else if let el = attrs[.attachment] as? ElementAttachment { out += "\(Self.elemStart)\(el.ref.encodedPayload)\(Self.elemEnd)" }
            else if let im = attrs[.attachment] as? InlineImageAttachment { out += "\(Self.imgStart)\(im.path)\(Self.imgEnd)" }
            else if let fi = attrs[.attachment] as? InlineFileAttachment { out += fi.isFolder ? "\(Self.folderStart)\(fi.path)\(Self.folderEnd)" : "\(Self.fileStart)\(fi.path)\(Self.fileEnd)" }
            else if let fu = attrs[.attachment] as? FollowUpAttachment { out += Self.followUpToken(id: fu.taskId, title: fu.title) }
            else { out += (ts.string as NSString).substring(with: sub).replacingOccurrences(of: "\u{FFFC}", with: "") }
        }
        return out
    }
    func plainSubtext(in range: NSRange) -> String {
        guard let ts = textStorage, range.length > 0, range.location >= 0, range.location + range.length <= ts.length else { return "" }
        var out = ""
        ts.enumerateAttributes(in: range, options: []) { attrs, sub, _ in
            if let att = attrs[.attachment] as? QuoteAttachment {
                out += att.quotedText.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n")
            } else if let el = attrs[.attachment] as? ElementAttachment {
                out += el.ref.markdownQuote
            } else if let im = attrs[.attachment] as? InlineImageAttachment {
                out += "[Image \(im.index): \((im.path as NSString).lastPathComponent)]"
            } else if let fi = attrs[.attachment] as? InlineFileAttachment {
                out += fi.path
            } else if let fu = attrs[.attachment] as? FollowUpAttachment {
                out += "> Follow up on “\(fu.title)”"
            } else {
                out += (ts.string as NSString).substring(with: sub).replacingOccurrences(of: "\u{FFFC}", with: "")
            }
        }
        return out
    }
    var encodedText: String {
        guard let ts = textStorage else { return string }
        return encodedSubtext(in: NSRange(location: 0, length: ts.length))
    }
    static let tokenPairs: [Character: Character] = [quoteStart: quoteEnd, elemStart: elemEnd, imgStart: imgEnd, fileStart: fileEnd, folderStart: folderEnd, followUpStart: followUpEnd]
    static func scanEncoded(_ encoded: String, onToken: (Character, String) -> Void, onText: (String) -> Void) {
        var i = encoded.startIndex
        while i < encoded.endIndex {
            let ch = encoded[i]
            if let endCh = tokenPairs[ch], let end = encoded[encoded.index(after: i)...].firstIndex(of: endCh) {
                onToken(ch, String(encoded[encoded.index(after: i)..<end])); i = encoded.index(after: end)
            } else {
                var next = encoded.index(after: i)
                while next < encoded.endIndex && tokenPairs[encoded[next]] == nil { next = encoded.index(after: next) }
                onText(String(encoded[i..<next])); i = next
            }
        }
    }
    private func attributedFromEncoded(_ encoded: String) -> NSMutableAttributedString {
        let attr = NSMutableAttributedString()
        Self.scanEncoded(encoded, onToken: { ch, val in
            switch ch {
            case Self.quoteStart where !val.isEmpty: attr.append(Self.quoteAttributed(val, base: baseAttributes))
            case Self.elemStart: if let ref = WorkspaceElementRef.decode(val) { attr.append(Self.elementAttributed(ref, base: baseAttributes)) }
            case Self.imgStart where !val.isEmpty: attr.append(Self.imageAttributed(val, base: baseAttributes))
            case Self.fileStart where !val.isEmpty: attr.append(Self.fileAttributed(val, isFolder: false, base: baseAttributes))
            case Self.folderStart where !val.isEmpty: attr.append(Self.fileAttributed(val, isFolder: true, base: baseAttributes))
            case Self.followUpStart: if let fu = Self.parseFollowUpPayload(val) { attr.append(Self.followUpAttributed(id: fu.id, title: fu.title, base: baseAttributes)) }
            default: break
            }
        }, onText: { attr.append(NSAttributedString(string: $0, attributes: baseAttributes)) })
        return attr
    }
    func invalidateAndEnsureLayout() {
        guard let lm = layoutManager, let tc = textContainer, let ts = textStorage else { return }
        if ts.length > 0 { lm.invalidateLayout(forCharacterRange: NSRange(location: 0, length: ts.length), actualCharacterRange: nil) }
        lm.ensureLayout(for: tc)
    }
    func measuredContentHeight() -> CGFloat {
        guard let lm = layoutManager, let tc = textContainer, tc.containerSize.width > 1 else { return minEditorHeight }
        lm.ensureLayout(for: tc)
        return min(maxEditorHeight, max(minEditorHeight, ceil(lm.usedRect(for: tc).height + textContainerInset.height * 2 + 4)))
    }
    func recalcHeight() {
        guard onHeightChange != nil else { return }
        let next = measuredContentHeight(); guard abs(next - lastReportedHeight) > 0.5 else { return }
        lastReportedHeight = next
        DispatchQueue.main.async { [weak self] in guard let self, let cb = self.onHeightChange else { return }; let live = self.measuredContentHeight(); self.lastReportedHeight = live; cb(live) }
    }
    func setEncodedText(_ encoded: String, recordUndo: Bool = false) {
        if recordUndo, isEditable { let prev = encodedText; if prev != encoded { recordEncodedSnapshotUndo(from: prev, to: encoded) } }
        textStorage?.setAttributedString(attributedFromEncoded(encoded)); typingAttributes = baseAttributes
        renumberInlineImages(); invalidateAndEnsureLayout(); recalcHeight(); reportMarkedState(deferCallback: true)
    }
    func resetUndoHistory() { editorUndoManager.removeAllActions() }
    private func recordEncodedSnapshotUndo(from prev: String, to next: String) {
        guard isEditable, prev != next else { return }
        let um = activeUndoManager
        breakUndoCoalescing()
        let grouped = !um.isUndoing && !um.isRedoing
        if grouped { um.beginUndoGrouping() }
        um.registerUndo(withTarget: undoBox) { $0.view?.applyEncodedSnapshot(prev, inverse: next) }
        if grouped { um.endUndoGrouping() }
    }
    private func applyEncodedSnapshot(_ encoded: String, inverse: String) {
        activeUndoManager.registerUndo(withTarget: undoBox) { $0.view?.applyEncodedSnapshot(inverse, inverse: encoded) }
        setEncodedText(encoded)
        let end = NSRange(location: textStorage?.length ?? 0, length: 0)
        setSelectedRange(end); scrollRangeToVisible(end); didChangeText()
    }
    @discardableResult private func runHistory(redo: Bool) -> Bool {
        guard isEditable else { return false }
        let um = activeUndoManager; guard (redo ? um.canRedo : um.canUndo) else { return false }
        if hasMarkedText() { inputContext?.discardMarkedText() }
        if redo { um.redo() } else { um.undo() }; return true
    }
    func handleUndoRedoKey(_ event: NSEvent) -> Bool {
        guard isEditable, window?.firstResponder === self, event.charactersIgnoringModifiers?.lowercased() == "z" else { return false }
        let mods = event.modifierFlags.intersection([.command, .shift, .option, .control])
        if mods == .command { _ = runHistory(redo: false); return true }
        if mods == [.command, .shift] { _ = runHistory(redo: true); return true }
        return false
    }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if isEditable && !allowsUndo { allowsUndo = true }
    }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if handleUndoRedoKey(event) { return true }
        return super.performKeyEquivalent(with: event)
    }
    func copySelectionToPasteboard(_ board: NSPasteboard) -> Bool {
        let range = selectedRange()
        guard let ts = textStorage, range.length > 0, range.location + range.length <= ts.length else { return false }
        let encoded = encodedSubtext(in: range)
        let plain = plainSubtext(in: range)
        board.clearContents()
        var singleImage: InlineImageAttachment? = nil
        var chipCount = 0
        ts.enumerateAttributes(in: range, options: []) { attrs, _, _ in
            if let im = attrs[.attachment] as? InlineImageAttachment { singleImage = im; chipCount += 1 }
            else if attrs[.attachment] != nil { chipCount += 1 }
        }
        let item = NSPasteboardItem()
        item.setString(encoded, forType: Self.hiveChipPasteboardType)
        item.setString(plain, forType: .string)
        if chipCount == 1, range.length == 1, let im = singleImage,
           let img = NSImage(contentsOfFile: im.path), let tiff = img.tiffRepresentation,
           let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
            item.setData(png, forType: .png)
        }
        board.writeObjects([item])
        return true
    }
    @discardableResult func pasteEncodedFromPasteboard(_ board: NSPasteboard) -> Bool {
        guard let encoded = board.string(forType: Self.hiveChipPasteboardType), !encoded.isEmpty, let ts = textStorage else { return false }
        let sel = selectedRange()
        let loc = min(max(0, sel.location), ts.length)
        let replaceRange = NSRange(location: loc, length: min(sel.length, ts.length - loc))
        let insert = attributedFromEncoded(encoded)
        guard shouldChangeText(in: replaceRange, replacementString: nil) else { return true }
        ts.replaceCharacters(in: replaceRange, with: insert)
        didChangeText()
        typingAttributes = baseAttributes
        let next = NSRange(location: loc + insert.length, length: 0)
        setSelectedRange(next)
        scrollRangeToVisible(next)
        return true
    }
    override func copy(_ sender: Any?) {
        if !copySelectionToPasteboard(.general) { super.copy(sender) }
    }
    override func cut(_ sender: Any?) {
        let range = selectedRange()
        guard range.length > 0, copySelectionToPasteboard(.general), let ts = textStorage else { super.cut(sender); return }
        if shouldChangeText(in: range, replacementString: "") {
            ts.replaceCharacters(in: range, with: "")
            didChangeText()
            setSelectedRange(NSRange(location: range.location, length: 0))
        }
    }
    func renumberInlineImages() {
        guard let ts = textStorage, ts.length > 0, Self.containsAttachmentChar(ts.string) else { return }
        var n = 0, changed = false
        var tipUpdates: [(NSRange, String)] = []
        ts.enumerateAttribute(.attachment, in: NSRange(location: 0, length: ts.length), options: []) { val, range, _ in
            guard let im = val as? InlineImageAttachment else { return }
            n += 1
            if im.index != n {
                im.index = n
                changed = true
            }
            let tip = "Image \(n) — \((im.path as NSString).lastPathComponent) (Click to view)"
            if (ts.attribute(.toolTip, at: range.location, effectiveRange: nil) as? String) != tip {
                tipUpdates.append((range, tip))
            }
        }
        if !tipUpdates.isEmpty {
            ts.beginEditing()
            for (range, tip) in tipUpdates { ts.addAttribute(.toolTip, value: tip, range: range) }
            ts.endEditing()
        }
        if changed {
            layoutManager?.invalidateLayout(forCharacterRange: NSRange(location: 0, length: ts.length), actualCharacterRange: nil)
            needsDisplay = true
        }
    }
    var inlineImageLabels: [String] {
        guard let ts = textStorage, ts.length > 0 else { return [] }
        var out: [String] = []
        ts.enumerateAttribute(.attachment, in: NSRange(location: 0, length: ts.length), options: []) { val, _, _ in
            if let im = val as? InlineImageAttachment, let cell = im.attachmentCell as? InlinePillAttachmentCell {
                out.append(cell.displayText)
            }
        }
        return out
    }
    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) { super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange); reportMarkedState() }
    override func unmarkText() { super.unmarkText(); reportMarkedState() }
    override func insertText(_ string: Any, replacementRange: NSRange) { super.insertText(string, replacementRange: replacementRange); reportMarkedState() }
    private func sanitizeUnexpectedAttachments() {
        guard isEditable, let ts = textStorage, ts.length > 0, Self.containsAttachmentChar(ts.string) else { return }
        var bad: [(NSRange, NSTextAttachment)] = []
        ts.enumerateAttribute(.attachment, in: NSRange(location: 0, length: ts.length), options: []) { val, r, _ in
            if let att = val as? NSTextAttachment, !(att is QuoteAttachment || att is ElementAttachment || att is InlineImageAttachment || att is InlineFileAttachment || att is FollowUpAttachment) { bad.append((r, att)) }
        }
        guard !bad.isEmpty else { return }
        ts.beginEditing()
        for (r, att) in bad.reversed() {
            if let img = att.image ?? att.fileWrapper?.regularFileContents.flatMap(NSImage.init(data:)), let tiff = img.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]), let u = try? ChatAttachments.save(png, extension: "png") {
                ts.replaceCharacters(in: r, with: Self.imageAttributed(u.path, base: baseAttributes)); attach(u)
            } else { ts.replaceCharacters(in: r, with: "") }
        }
        ts.endEditing()
    }
    override func didChangeText() {
        sanitizeUnexpectedAttachments(); renumberInlineImages(); enforceDarkModeTextStyle()
        if Self.containsAttachmentChar(textStorage?.string ?? "") { invalidateAndEnsureLayout() }
        recalcHeight(); super.didChangeText(); reportMarkedState()
        if isEditable, let sv = enclosingScrollView, sv.documentVisibleRect.height > 0 { scrollRangeToVisible(selectedRange()) }
    }
    override func setSelectedRange(_ charRange: NSRange, affinity: NSSelectionAffinity, stillSelecting stillSelectingFlag: Bool) {
        super.setSelectedRange(charRange, affinity: affinity, stillSelecting: stillSelectingFlag)
        if !hasMarkedText() { typingAttributes = baseAttributes }
    }
    private static func chipAttributed(_ att: NSTextAttachment, tip: String, base: [NSAttributedString.Key: Any]) -> NSAttributedString {
        let s = NSMutableAttributedString(attachment: att)
        s.addAttributes([.toolTip: tip, .font: base[.font] ?? NSFont.systemFont(ofSize: 15), .foregroundColor: Self.lightTextColor], range: NSRange(location: 0, length: s.length))
        return s
    }
    private static func quoteAttributed(_ text: String, base: [NSAttributedString.Key: Any]) -> NSAttributedString { chipAttributed(QuoteAttachment(quotedText: text), tip: "Click to view full quote", base: base) }
    private static func elementAttributed(_ ref: WorkspaceElementRef, base: [NSAttributedString.Key: Any]) -> NSAttributedString {
        let tip = [ref.selector, ref.text].filter { !$0.isEmpty }.joined(separator: " — ")
        return chipAttributed(ElementAttachment(ref: ref), tip: tip.isEmpty ? ref.displayLabel : tip, base: base)
    }
    private static func imageAttributed(_ path: String, index: Int = 1, base: [NSAttributedString.Key: Any]) -> NSAttributedString { chipAttributed(InlineImageAttachment(path: path, index: index), tip: "Image \(index) — \((path as NSString).lastPathComponent) (Click to view)", base: base) }
    static func fileAttributed(_ path: String, isFolder: Bool, base: [NSAttributedString.Key: Any], maxUploadBytes: Int64 = PendingAttachment.defaultMaxUploadBytes) -> NSAttributedString {
        let resolved = isFolder ? path : (PendingAttachment.extractLocalPath(fromTag: path) ?? path), tip = (!isFolder ? PendingAttachment.from(url: URL(fileURLWithPath: resolved), maxUploadBytes: maxUploadBytes) : nil).flatMap { $0.isLocalPathRef ? "\($0.localPath) (\(PendingAttachment.formattedByteSize($0.fileSize)) — linked by local path)" : nil } ?? resolved
        return chipAttributed(InlineFileAttachment(path: resolved, isFolder: isFolder), tip: tip, base: base)
    }
    private static func followUpAttributed(id: Int, title: String, base: [NSAttributedString.Key: Any]) -> NSAttributedString { chipAttributed(FollowUpAttachment(taskId: id, title: title), tip: "Follow up on “\(title)”", base: base) }
    private func attachmentAt(_ windowPoint: NSPoint) -> NSTextAttachment? {
        guard let lm = layoutManager, let tc = textContainer, let ts = textStorage, ts.length > 0 else { return nil }
        let pt = convert(windowPoint, from: nil)
        let local = NSPoint(x: pt.x - textContainerOrigin.x, y: pt.y - textContainerOrigin.y)
        var frac: CGFloat = 0
        let idx = lm.characterIndex(for: local, in: tc, fractionOfDistanceBetweenInsertionPoints: &frac)
        guard idx < ts.length else { return nil }
        let glyphRect = lm.boundingRect(forGlyphRange: NSRange(location: idx, length: 1), in: tc)
        guard glyphRect.insetBy(dx: -2, dy: -2).contains(local) else { return nil }
        return ts.attribute(.attachment, at: idx, effectiveRange: nil) as? NSTextAttachment
    }
    override func mouseMoved(with event: NSEvent) {
        if attachmentAt(event.locationInWindow) != nil {
            NSCursor.pointingHand.set()
            return
        }
        super.mouseMoved(with: event)
    }
    private func insertInlineAttachment(_ attachment: NSAttributedString, atEnd: Bool = false) {
        guard let ts = textStorage else { return }
        let sel = selectedRange()
        let loc = atEnd ? ts.length : min(max(0, sel.location), ts.length)
        let replaceRange = atEnd ? NSRange(location: loc, length: 0) : NSRange(location: loc, length: min(sel.length, ts.length - loc))
        let insert = NSMutableAttributedString()
        if loc > 0, (ts.string as NSString).substring(with: NSRange(location: loc - 1, length: 1)).rangeOfCharacter(from: .whitespacesAndNewlines) == nil {
            insert.append(NSAttributedString(string: " ", attributes: baseAttributes))
        }
        insert.append(attachment); insert.append(NSAttributedString(string: " ", attributes: baseAttributes))
        if shouldChangeText(in: replaceRange, replacementString: insert.string) {
            ts.replaceCharacters(in: replaceRange, with: insert); didChangeText(); typingAttributes = baseAttributes
            let nextRange = NSRange(location: loc + insert.length, length: 0)
            setSelectedRange(nextRange); scrollRangeToVisible(nextRange); if atEnd { scrollToEndOfDocument(nil) }
            DispatchQueue.main.async { [weak self] in guard let self else { return }; self.scrollRangeToVisible(nextRange); if atEnd { self.scrollToEndOfDocument(nil) } }
        }
    }
    func insertQuote(_ raw: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        insertInlineAttachment(Self.quoteAttributed(trimmed, base: baseAttributes), atEnd: false)
    }
    func insertElement(_ ref: WorkspaceElementRef) {
        insertInlineAttachment(Self.elementAttributed(ref, base: baseAttributes))
    }
    func insertAttachmentURL(_ url: URL, atEnd: Bool = false, maxUploadBytes: Int64 = PendingAttachment.defaultMaxUploadBytes) {
        var isDir: ObjCBool = false
        let isFolder = url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue)
        if isFolder {
            insertInlineAttachment(Self.fileAttributed(url.path, isFolder: true, base: baseAttributes), atEnd: atEnd)
            return
        }
        let isImage = PendingAttachment.from(url: url, maxUploadBytes: maxUploadBytes)?.isLocalPathRef != true && UTType(filenameExtension: url.pathExtension)?.conforms(to: .image) == true
        if isImage {
            insertInlineAttachment(Self.imageAttributed(url.path, base: baseAttributes), atEnd: atEnd)
        } else {
            insertInlineAttachment(Self.fileAttributed(url.path, isFolder: false, base: baseAttributes, maxUploadBytes: maxUploadBytes), atEnd: atEnd)
        }
    }
    override func mouseDown(with event: NSEvent) {
        if let att = attachmentAt(event.locationInWindow) {
            if let im = att as? InlineImageAttachment {
                let title = "Image \(im.index) — \((im.path as NSString).lastPathComponent)"
                if let img = NSImage(contentsOfFile: im.path) {
                    ImageLightboxPanel.shared.show(image: img, title: title, localURL: URL(fileURLWithPath: im.path))
                } else {
                    ImageLightboxPanel.shared.openSource(im.path, title: title)
                }
                return
            }
            if let fu = att as? FollowUpAttachment {
                if fu.taskId > 0, let onOpenTask { onOpenTask(fu.taskId) }
                else { QuotePreviewPanel.shared.show(title: "Associated task", text: fu.title) }
                return
            }
            if let q = att as? QuoteAttachment {
                QuotePreviewPanel.shared.show(title: "Quoted text", text: q.quotedText)
                return
            }
            if let el = att as? ElementAttachment {
                if !el.ref.cropPath.isEmpty, let img = NSImage(contentsOfFile: el.ref.cropPath) {
                    ImageLightboxPanel.shared.show(image: img, title: el.ref.displayLabel, localURL: URL(fileURLWithPath: el.ref.cropPath))
                } else {
                    let details = [el.ref.selector, el.ref.text].filter { !$0.isEmpty }.joined(separator: "\n\n")
                    QuotePreviewPanel.shared.show(title: el.ref.displayLabel, text: details.isEmpty ? el.ref.displayLabel : details)
                }
                return
            }
            if let fi = att as? InlineFileAttachment {
                if FileManager.default.fileExists(atPath: fi.path) {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: fi.path)])
                } else {
                    QuotePreviewPanel.shared.show(title: fi.isFolder ? "Folder" : "File", text: fi.path)
                }
                return
            }
        }
        super.mouseDown(with: event)
    }
    private static let imagePasteTypes: [NSPasteboard.PasteboardType] = [.png, .tiff, NSPasteboard.PasteboardType("public.jpeg"), NSPasteboard.PasteboardType("public.heic"), NSPasteboard.PasteboardType("org.webmproject.webp"), NSPasteboard.PasteboardType("com.compuserve.gif")]
    private static func hasImagePasteType(_ board: NSPasteboard) -> Bool { board.availableType(from: imagePasteTypes) != nil || (board.types?.contains { UTType($0.rawValue)?.conforms(to: .image) == true } == true) }
    static func shouldAttachImage(from board: NSPasteboard, forPaste: Bool) -> Bool {
        guard hasImagePasteType(board) || board.canReadObject(forClasses: [NSImage.self], options: nil) else { return false }
        guard forPaste else { return true }
        let text = (board.string(forType: .string) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return true }
        if board.availableType(from: [.rtf, .rtfd, .tabularText]) != nil { return false }
        return text.hasPrefix("http://") || text.hasPrefix("https://")
    }
    func accepts(_ pasteboard: NSPasteboard) -> Bool { Self.hasImagePasteType(pasteboard) || pasteboard.canReadObject(forClasses: [NSFilePromiseReceiver.self, NSImage.self], options: nil) || pasteboard.canReadObject(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) }
    @discardableResult func attachFromPasteboard(_ board: NSPasteboard, forPaste: Bool) -> Bool {
        let appendAtEnd = !forPaste
        do {
            if let urls = (board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]), !urls.isEmpty {
                for url in urls {
                    var isDir: ObjCBool = false
                    if url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue) {
                        insertAttachmentURL(url, atEnd: appendAtEnd); attach(url)
                    } else {
                        let staged = try PendingAttachment.stageForComposer(url, copySmall: ChatAttachments.copy)
                        insertAttachmentURL(staged.url, atEnd: appendAtEnd); attach(staged.url)
                    }
                }
                return true
            }
            if ChatAttachments.receivePromises(board, attach: { [weak self] u in self?.insertAttachmentURL(u, atEnd: appendAtEnd); self?.attach(u) }, failed: { [weak self] in self?.attachmentError() }) { return true }
            guard Self.shouldAttachImage(from: board, forPaste: forPaste) else { return false }
            if let png = board.data(forType: .png), !png.isEmpty { let u = try ChatAttachments.save(png, extension: "png"); insertAttachmentURL(u, atEnd: appendAtEnd); attach(u); return true }
            if let jpg = board.data(forType: NSPasteboard.PasteboardType("public.jpeg")), !jpg.isEmpty { let u = try ChatAttachments.save(jpg, extension: "jpg"); insertAttachmentURL(u, atEnd: appendAtEnd); attach(u); return true }
            if let heic = board.data(forType: NSPasteboard.PasteboardType("public.heic")), !heic.isEmpty { let u = try ChatAttachments.save(heic, extension: "heic"); insertAttachmentURL(u, atEnd: appendAtEnd); attach(u); return true }
            if let image = NSImage(pasteboard: board), let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                let u = try ChatAttachments.save(png, extension: "png"); insertAttachmentURL(u, atEnd: appendAtEnd); attach(u); return true
            }
        } catch { attachmentError(); return true }
        return false
    }
    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(paste(_:)), (NSPasteboard.general.string(forType: Self.hiveChipPasteboardType) != nil || accepts(.general)) { return true }
        return super.validateUserInterfaceItem(item)
    }
    override func paste(_ sender: Any?) {
        if pasteEncodedFromPasteboard(.general) { return }
        if !attachFromPasteboard(.general, forPaste: true) {
            pasteAsPlainText(sender)
            enforceDarkModeTextStyle(fullDocument: true)
        }
    }
    override func readSelection(from pboard: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        if pasteEncodedFromPasteboard(pboard) || attachFromPasteboard(pboard, forPaste: true) { return true }
        if UTType(type.rawValue)?.conforms(to: .image) == true || type == .rtfd || type == .fileURL { return true }
        return super.readSelection(from: pboard, type: type)
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { accepts(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender) }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { accepts(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender) }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool { accepts(sender.draggingPasteboard) || super.prepareForDragOperation(sender) }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool { attachFromPasteboard(sender.draggingPasteboard, forPaste: false) || accepts(sender.draggingPasteboard) || super.performDragOperation(sender) }
    override func becomeFirstResponder() -> Bool { ReplyTextView.active?.clearSelection(); return super.becomeFirstResponder() }
    @discardableResult func triggerSubmit(queue: Bool = false) -> Bool {
        onBeforeSubmit?()
        let live = encodedText, now = ProcessInfo.processInfo.systemUptime
        if !live.isEmpty && live == lastSubmitEncoded && (now - lastSubmitAt) < 0.4 { return false }
        let ok = queue ? (queueSubmit?(live) ?? submit(live)) : submit(live)
        guard ok else { return false }
        lastSubmitAt = now; lastSubmitEncoded = live
        clearLiveText(); return true
    }
    func clearLiveText(recordUndo: Bool = true) {
        let prev = encodedText
        inputContext?.discardMarkedText()
        if recordUndo, isEditable, !prev.isEmpty { recordEncodedSnapshotUndo(from: prev, to: "") }
        textStorage?.setAttributedString(NSAttributedString()); typingAttributes = baseAttributes
        setSelectedRange(NSRange(location: 0, length: 0)); invalidateAndEnsureLayout(); recalcHeight(); reportMarkedState(); onDidClearLiveText?()
    }
    override func cancelOperation(_ sender: Any?) {
        if VoiceEngine.shared.isActive, VoiceEngine.shared.handleEscape(eventTimestamp: NSApp.currentEvent?.timestamp) { return }
        if let onEscape { onEscape(); return }
        super.cancelOperation(sender)
    }
    override func keyDown(with event: NSEvent) {
        if handleUndoRedoKey(event) { return }
        if !hasMarkedText(), onKeyDown?(event) == true { return }
        if event.keyCode == 53 && !hasMarkedText() {
            if VoiceEngine.shared.isActive, VoiceEngine.shared.handleEscape(eventTimestamp: event.timestamp) { return }
            if let onEscape { onEscape(); return }
        }
        if (event.keyCode == 36 || event.keyCode == 76) && !hasMarkedText() {
            if event.modifierFlags.contains(.shift) { insertNewline(nil) }
            else if event.isARepeat { return }
            else if event.modifierFlags.contains(.option), queueSubmit != nil { _ = triggerSubmit(queue: true) }
            else { _ = triggerSubmit() }
            return
        }
        super.keyDown(with: event)
    }
}
struct ChatEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    var focusToken = 0, fontSize: CGFloat = 15, contextKey = ""; var minHeight: CGFloat = 28, maxHeight: CGFloat = 160; var onHeightChange: ((CGFloat) -> Void)? = nil
    var onEscape: (() -> Void)? = nil; var onKeyDown: ((NSEvent) -> Bool)? = nil; var onUserEdit: (() -> Void)? = nil; var onBind: ((ChatTextView) -> Void)? = nil
    var onMarkedChange: ((Bool) -> Void)? = nil; var queueSubmit: ((String) -> Bool)? = nil
    let submit: (String) -> Bool, attach: (URL) -> Void, attachmentError: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(); let view = ChatTextView()
        view.appearance = NSAppearance(named: .darkAqua)
        view.allowsUndo = true
        view.baseFontSize = fontSize; view.minEditorHeight = minHeight; view.maxEditorHeight = maxHeight; view.onHeightChange = onHeightChange
        view.isRichText = true; view.importsGraphics = false; view.allowsImageEditing = false; view.usesFontPanel = false
        view.drawsBackground = false; view.font = .systemFont(ofSize: fontSize); view.textColor = ChatTextView.lightTextColor; view.insertionPointColor = ChatTextView.lightTextColor; view.typingAttributes = view.baseAttributes
        view.registerForDraggedTypes([.fileURL, .png, .tiff, NSPasteboard.PasteboardType("public.jpeg"), NSPasteboard.PasteboardType("public.heic"), NSPasteboard.PasteboardType("public.image")] + NSImage.imageTypes.map { NSPasteboard.PasteboardType($0) } + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.isVerticallyResizable = true; view.isHorizontallyResizable = false; view.autoresizingMask = [.width]
        view.minSize = NSSize(width: 0, height: 0); view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        view.layoutManager?.allowsNonContiguousLayout = true
        view.textContainer?.widthTracksTextView = true; view.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        view.setAccessibilityLabel("Message"); view.delegate = context.coordinator; view.submit = submit; view.queueSubmit = queueSubmit; view.attach = attach; view.attachmentError = attachmentError
        view.onEscape = onEscape; view.onKeyDown = onKeyDown; view.onUserEdit = onUserEdit; view.onMarkedChange = onMarkedChange
        view.onBeforeSubmit = { [weak coord = context.coordinator] in coord?.flushPendingSync() }
        view.onDidClearLiveText = { [weak coord = context.coordinator] in coord?.markCleared() }
        context.coordinator.bind(view)
        context.coordinator.lastContextKey = contextKey
        if !text.isEmpty {
            view.setEncodedText(text)
            view.setSelectedRange(NSRange(location: view.textStorage?.length ?? 0, length: 0))
            context.coordinator.lastSyncedText = text
        }
        onBind?(view); scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.autohidesScrollers = true; scroll.documentView = view; return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self; guard let view = scroll.documentView as? ChatTextView else { return }
        view.baseFontSize = fontSize; view.minEditorHeight = minHeight; view.maxEditorHeight = maxHeight; view.onHeightChange = onHeightChange
        view.onEscape = onEscape; view.onKeyDown = onKeyDown; view.onUserEdit = onUserEdit; view.onMarkedChange = onMarkedChange; onBind?(view); view.recalcHeight()
        if !contextKey.isEmpty, contextKey != context.coordinator.lastContextKey {
            context.coordinator.lastContextKey = contextKey; view.resetUndoHistory()
            context.coordinator.reconcileExternalText(text, into: view, contextSwitch: true)
        } else {
            context.coordinator.reconcileExternalText(text, into: view)
        }
        if let pq = pendingQuote, context.coordinator.lastQuoteId != pq.id {
            context.coordinator.lastQuoteId = pq.id; let coord = context.coordinator, txt = pq.text
            DispatchQueue.main.async { view.insertQuote(txt); coord.pushToBinding(view.encodedText); pendingQuote = nil }
        }
        if let pe = pendingElement, context.coordinator.lastElementId != pe.id {
            context.coordinator.lastElementId = pe.id; let coord = context.coordinator, ref = pe.ref
            DispatchQueue.main.async { view.insertElement(ref); coord.pushToBinding(view.encodedText); pendingElement = nil }
        }
        let freshAttachments = pendingAttachments.filter { $0.id > context.coordinator.lastAttachId }
        if !freshAttachments.isEmpty {
            for pa in freshAttachments { context.coordinator.lastAttachId = max(context.coordinator.lastAttachId, pa.id) }
            let coord = context.coordinator, consumedMax = context.coordinator.lastAttachId
            DispatchQueue.main.async { for pa in freshAttachments { view.insertAttachmentURL(pa.url, atEnd: true) }; coord.pushToBinding(view.encodedText); pendingAttachments.removeAll { $0.id <= consumedMax } }
        }
        if context.coordinator.lastFocusToken != focusToken { context.coordinator.lastFocusToken = focusToken; DispatchQueue.main.async { view.window?.makeFirstResponder(view) } }
        view.submit = submit; view.queueSubmit = queueSubmit; view.attach = attach; view.attachmentError = attachmentError
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        static let burstWindowSeconds: TimeInterval = 0.14
        static let coalesceDelaySeconds: TimeInterval = 0.08
        static let maxCoalesceDelaySeconds: TimeInterval = 0.25
        var parent: ChatEditor; var lastFocusToken = 0, lastQuoteId = 0, lastElementId = 0, lastAttachId = 0; var syncingFromTextView = false
        var lastSyncedText = ""
        var lastContextKey = ""
        private var pendingSyncWork: DispatchWorkItem?
        private var pendingLocalText: String?
        private var lastEditAt: TimeInterval = 0
        private var firstDeferredEditAt: TimeInterval = 0
        private weak var boundView: ChatTextView?
        private var flushMouseMon: Any?
        private var lifecycleObservers: [NSObjectProtocol] = []
        init(_ parent: ChatEditor) {
            self.parent = parent
            super.init()
            let nc = NotificationCenter.default
            for name in [NSApplication.willResignActiveNotification, NSApplication.willTerminateNotification] {
                lifecycleObservers.append(nc.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    self?.flushPendingSync()
                })
            }
        }
        deinit {
            pendingSyncWork?.cancel()
            if let m = flushMouseMon { NSEvent.removeMonitor(m) }
            for o in lifecycleObservers { NotificationCenter.default.removeObserver(o) }
            boundView?.resetUndoHistory()
        }
        func undoManager(for view: NSTextView) -> UndoManager? { (view as? ChatTextView)?.editorUndoManager }
        func bind(_ view: ChatTextView) { boundView = view }
        private static func attachmentTokenCount(_ s: String) -> Int {
            var n = 0
            for ch in s where ChatTextView.tokenPairs[ch] != nil { n += 1 }
            return n
        }
        static func shouldSyncImmediately(previousSynced: String, next: String, elapsedSinceLastEdit: TimeInterval, deferredDuration: TimeInterval) -> Bool {
            if previousSynced.isEmpty != next.isEmpty { return true }
            if previousSynced.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != next.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
            if attachmentTokenCount(previousSynced) != attachmentTokenCount(next) { return true }
            if elapsedSinceLastEdit >= burstWindowSeconds { return true }
            if deferredDuration >= maxCoalesceDelaySeconds { return true }
            return false
        }
        private func cancelPendingSync() {
            pendingSyncWork?.cancel(); pendingSyncWork = nil
            pendingLocalText = nil; firstDeferredEditAt = 0
            if let m = flushMouseMon { NSEvent.removeMonitor(m); flushMouseMon = nil }
        }
        func markCleared() { cancelPendingSync(); lastSyncedText = "" }
        func pushToBinding(_ next: String) {
            cancelPendingSync(); syncingFromTextView = true; defer { syncingFromTextView = false }
            lastSyncedText = next; if parent.text != next { parent.text = next }
        }
        func flushPendingSync() {
            guard pendingLocalText != nil || pendingSyncWork != nil else { return }
            let live = boundView?.encodedText ?? pendingLocalText ?? lastSyncedText
            pushToBinding(live)
        }
        private func applyEncodedAtEnd(_ value: String, into view: ChatTextView, recordUndo: Bool) {
            view.setEncodedText(value, recordUndo: recordUndo)
            let end = NSRange(location: view.textStorage?.length ?? 0, length: 0)
            view.setSelectedRange(end); view.scrollRangeToVisible(end)
        }
        func reconcileExternalText(_ incoming: String, into view: ChatTextView, contextSwitch: Bool = false) {
            boundView = view
            if contextSwitch {
                cancelPendingSync(); lastSyncedText = incoming
                if view.encodedText != incoming { applyEncodedAtEnd(incoming, into: view, recordUndo: false) }
                return
            }
            guard !syncingFromTextView, incoming != lastSyncedText else { return }
            if view.hasMarkedText() {
                guard incoming.isEmpty else { return }
                cancelPendingSync(); lastSyncedText = ""; view.clearLiveText(); return
            }
            if pendingLocalText != nil, !incoming.isEmpty, !lastSyncedText.isEmpty, incoming.hasPrefix(lastSyncedText) {
                let merged = view.encodedText + String(incoming.dropFirst(lastSyncedText.count))
                cancelPendingSync(); lastSyncedText = incoming
                applyEncodedAtEnd(merged, into: view, recordUndo: true)
                DispatchQueue.main.async { [weak self] in guard let self else { return }; self.pushToBinding(self.boundView?.encodedText ?? merged) }
                return
            }
            cancelPendingSync(); lastSyncedText = incoming
            if view.encodedText != incoming { applyEncodedAtEnd(incoming, into: view, recordUndo: true) }
        }
        func textDidChange(_ notification: Notification) {
            guard let view = notification.object as? ChatTextView else { return }
            boundView = view
            let now = ProcessInfo.processInfo.systemUptime
            let elapsed = lastEditAt > 0 ? (now - lastEditAt) : Self.burstWindowSeconds
            lastEditAt = now
            let next = view.encodedText
            if next != (pendingLocalText ?? lastSyncedText) { view.onUserEdit?() }
            let deferred = firstDeferredEditAt > 0 ? (now - firstDeferredEditAt) : 0
            if Self.shouldSyncImmediately(previousSynced: lastSyncedText, next: next, elapsedSinceLastEdit: elapsed, deferredDuration: deferred) {
                pushToBinding(next)
            } else {
                if firstDeferredEditAt == 0 { firstDeferredEditAt = now }
                pendingLocalText = next
                if flushMouseMon == nil {
                    flushMouseMon = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak self] ev in
                        self?.flushPendingSync()
                        return ev
                    }
                }
                pendingSyncWork?.cancel()
                let work = DispatchWorkItem { [weak self] in self?.flushPendingSync() }
                pendingSyncWork = work
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.coalesceDelaySeconds, execute: work)
            }
        }
        func textDidEndEditing(_ notification: Notification) { flushPendingSync() }
        func textView(_ textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
                if VoiceEngine.shared.isActive, VoiceEngine.shared.handleEscape(eventTimestamp: NSApp.currentEvent?.timestamp) { return true }
                if let cv = textView as? ChatTextView, let onEscape = cv.onEscape { onEscape(); return true }
            }
            if commandSelector == #selector(NSResponder.insertNewline(_:)), let cv = textView as? ChatTextView, !cv.hasMarkedText(), !(NSApp.currentEvent?.modifierFlags.contains(.shift) ?? false) {
                pushToBinding(cv.encodedText)
                _ = cv.triggerSubmit(); return true
            }
            return false
        }
    }
}

/// Full-width stacked clarification card with scannable single-line option rows and zero duplicated outcome prose.
struct ComposerDecisionCard: View {
    let task: TaskItem; @Binding var selection: ClarifyOption?; var inline = false; var hasOutcomeAbove = false; @State private var expanded = false
    static func compactOptionDetail(_ rawDetail: String, label: String) -> String {
        let collapsed = rawDetail.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
        let lbl = label.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !collapsed.isEmpty else { return "" }
        let lowD = collapsed.lowercased(), lowL = lbl.lowercased()
        if !lowL.isEmpty && (lowD == lowL || lowL.contains(lowD) || (lowD.hasPrefix(lowL) && collapsed.count <= lbl.count + 16)) { return "" }
        let firstSentence: String = {
            if let r = collapsed.range(of: #"(?<=[.!?])\s+"#, options: .regularExpression) {
                let head = String(collapsed[..<r.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                if head.count >= 16 && head.count <= 115 { return head }
            }
            return collapsed
        }()
        guard firstSentence.count > 110 else { return firstSentence }
        let cut = firstSentence.prefix(108)
        let clean = cut.lastIndex(of: " ").map { String(cut[..<$0]) } ?? String(cut)
        return clean.trimmingCharacters(in: CharacterSet(charactersIn: " ,;:-—")) + "…"
    }
    private var distinctWhy: String {
        guard !hasOutcomeAbove else { return "" }
        let w = task.why.trimmingCharacters(in: .whitespacesAndNewlines), p = task.decisionPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
        return (!w.isEmpty && !p.localizedCaseInsensitiveContains(w.prefix(24)) && !w.localizedCaseInsensitiveContains(p.prefix(24))) ? w : ""
    }
    private var hasExtra: Bool { !distinctWhy.isEmpty || task.decisionPrompt.count > 92 }

    var body: some View {
        if task.clarifyOptions.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                if inline {
                    HStack(spacing: 6) { Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5); Text("Waiting on your reply").font(inter(11.5, .semibold)).foregroundStyle(Ink.honey) }
                    Text(task.decisionPrompt).font(inter(13.5, .semibold)).foregroundStyle(Ink.text).lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    if !distinctWhy.isEmpty { Text(distinctWhy).font(inter(12.5)).foregroundStyle(Ink.muted).lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) }
                } else {
                    HStack(alignment: .top, spacing: 8) {
                        Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5).padding(.top, 5)
                        Text(task.decisionPrompt).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(expanded ? nil : 2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        if hasExtra {
                            Button { expanded.toggle() } label: { Image(systemName: "chevron.down").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.muted).rotationEffect(.degrees(expanded ? 180 : 0)).frame(width: 22, height: 22).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help(expanded ? "Collapse" : "Show details")
                        }
                    }
                    if expanded && !distinctWhy.isEmpty { Text(distinctWhy).font(inter(12.5)).foregroundStyle(Ink.muted).lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).padding(.leading, 14) }
                }
            }.padding(inline ? 14 : 10).background(Ink.card, in: RoundedRectangle(cornerRadius: inline ? 14 : 12)).overlay(RoundedRectangle(cornerRadius: inline ? 14 : 12).strokeBorder(Ink.honey.opacity(inline ? 0.42 : 0.38))).onChange(of: task.id) { _, _ in expanded = false }
        } else if inline {
            optionsContent.padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.honey.opacity(0.42)))
        } else {
            ViewThatFits(in: .vertical) {
                optionsContent.fixedSize(horizontal: false, vertical: true)
                ScrollView(.vertical, showsIndicators: true) { optionsContent.fixedSize(horizontal: false, vertical: true) }.frame(height: 240)
            }.frame(maxHeight: 240).padding(12).background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.honey.opacity(0.42)))
        }
    }
    private var optionsContent: some View {
        VStack(alignment: .leading, spacing: 8) {
            if inline {
                HStack(spacing: 6) { Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5); Text("Waiting on your decision").font(inter(11.5, .semibold)).foregroundStyle(Ink.honey) }
            }
            Text(task.decisionPrompt).font(inter(13.5, .semibold)).foregroundStyle(Ink.text).lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if !distinctWhy.isEmpty { Text(distinctWhy).font(inter(12.5)).foregroundStyle(Ink.muted).lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled) }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(task.clarifyOptions) { option in
                    let on = selection == option
                    let sub = Self.compactOptionDetail(option.detail, label: option.label)
                    Button { selection = on ? nil : option } label: {
                        HStack(alignment: .center, spacing: 8) {
                            Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.system(size: 13)).foregroundStyle(on ? Ink.honey : Ink.muted)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(option.label).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                                    if option.recommended { Text("Recommended").font(inter(11, .semibold)).foregroundStyle(Ink.honey).fixedSize() }
                                }
                                if !sub.isEmpty { Text(sub).font(inter(11.5)).foregroundStyle(Ink.muted).lineLimit(1) }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10).padding(.vertical, 8).background(on ? Ink.honeyBg : Ink.hover, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(on ? Ink.honey : Ink.line)).contentShape(RoundedRectangle(cornerRadius: 10))
                    }.buttonStyle(HandPlain()).handCursor().help(option.detail.isEmpty ? option.label : option.detail).accessibilityValue(on ? "Selected" : "Unselected")
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct Composer: View {
    @ObservedObject var s: IdeStore
    @Binding var files: [URL]
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    var focusToken = 0
    var fullWidth = false
    var sessionLevel = false
    var associatedTask: TaskItem? = nil
    var docked = false
    private final class EditorRef { weak var view: ChatTextView? }
    @State private var localAttachSeq = 0
    @State private var editorRef = EditorRef()
    @State private var showModelPopover = false; @State private var showEffortPopover = false
    @State private var sentPulse = false; @State private var imeMarked = false; @State private var dismissedMention = ""; @State private var composerHeight: CGFloat = 28
    @State private var localText = ""; @State private var syncedDraftKey = ""; @State private var syncedExternalSeq = -1; @State private var localTextReady = false
    @StateObject private var mentionController = ComposerMentionController()
    @FocusState private var focus: Bool

    private var home: Bool { s.selectedChat == nil && s.runTarget == "all" && !s.direct }
    @State private var expandDecisionOverCanvas = false
    static func clarifyKey(for t: TaskItem) -> String { "\(t.id)|\(t.decisionPrompt)|\(t.clarifyOptions.map(\.label).joined(separator: "\u{1F}"))" }
    static func hasMatchingApproval(_ t: TaskItem, in approvals: [ApprovalItem]) -> Bool {
        t.hasPendingApproval || approvals.contains { a in
            a.status == "pending" && ((a.taskId > 0 && a.taskId == t.id) || (t.agentId > 0 && a.agentId > 0 && a.agentId == t.agentId))
        }
    }
    static func activeDecision(dashboard: Bool, sessionTask: TaskItem?, selectedOutcomeTask: TaskItem?, allTasks: [TaskItem], answeredKey: String?, pendingApprovals: [ApprovalItem] = []) -> TaskItem? {
        guard dashboard, let t = selectedOutcomeTask ?? sessionTask, t.status == "needs", t.workspaceDecision, !t.effectiveNeedsIsError else { return nil }
        if hasMatchingApproval(t, in: pendingApprovals) { return nil }
        if t.clarifyTaskId > 0 && t.clarifyTaskId != t.id { return nil }
        return answeredKey == clarifyKey(for: t) ? nil : t
    }
    static func shouldCollapseDecisionOverCanvas(dashboard: Bool, sessionHasView: Bool, activeOutcomeTaskId: Int?) -> Bool {
        dashboard && sessionHasView && activeOutcomeTaskId == nil
    }
    static func rendersDecisionInline(dashboard: Bool, sessionHasView: Bool, activeOutcomeTaskId: Int?, inFolder: Bool = false) -> Bool {
        guard dashboard && !inFolder else { return false }
        return activeOutcomeTaskId != nil || !sessionHasView
    }
    private var collapseDecisionOverCanvas: Bool { Self.shouldCollapseDecisionOverCanvas(dashboard: s.dashboard, sessionHasView: s.task?.hasView ?? false, activeOutcomeTaskId: s.activeOutcomeTaskId) }
    private var decisionInline: Bool { Self.rendersDecisionInline(dashboard: s.dashboard, sessionHasView: s.task?.hasView ?? false, activeOutcomeTaskId: s.activeOutcomeTaskId, inFolder: s.inFolder) }
    private var selectedOutcomeTask: TaskItem? { sessionLevel ? nil : s.activeOutcomeTaskId.flatMap { oid in s.tasks.first(where: { $0.id == oid }) } }
    private var focusedTask: TaskItem? { sessionLevel ? nil : (s.sessionTab == .tasks ? selectedOutcomeTask : (selectedOutcomeTask ?? s.task)) }
    private var decision: TaskItem? { sessionLevel ? nil : Self.activeDecision(dashboard: s.dashboard, sessionTask: s.sessionTab == .tasks ? nil : s.task, selectedOutcomeTask: selectedOutcomeTask, allTasks: s.tasks, answeredKey: s.answeredClarifyKey, pendingApprovals: s.approvals) }
    private var choice: ClarifyOption? {
        let holder = associatedTask ?? decision
        guard let opt = s.selectedClarifyOption, holder?.clarifyOptions.contains(opt) == true else { return nil }
        return opt
    }
    private var clarifyTargetTask: TaskItem? { associatedTask ?? focusedTask }
    private var attachedClarifyChip: (label: String, hint: String, isStructured: Bool)? { s.activeClarifyChip(for: clarifyTargetTask) }
    private var isTaskDraft: Bool { associatedTask.map { $0.id > 0 && !$0.isOwnerTask } ?? false }
    private var draftKey: String { isTaskDraft ? IdeStore.taskDetailDraftKey(for: associatedTask!.id) : s.sessionDraftKey }
    private var storedText: String { isTaskDraft ? s.draft(for: draftKey) : s.input }
    private var currentText: String { (localTextReady && syncedDraftKey == draftKey && syncedExternalSeq == s.draftExternalSeq) ? localText : storedText }
    private var textBinding: Binding<String> { Binding(get: { currentText }, set: { next in guard currentText != next else { return }; localText = next; syncedDraftKey = draftKey; syncedExternalSeq = s.draftExternalSeq; localTextReady = true; if isTaskDraft { s.saveDraftSilently(draftKey, next) } else { s.setSessionDraftSilently(draftKey, next) } }) }
    private var blank: Bool { currentText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty && choice == nil && attachedClarifyChip == nil }
    private var prompt: String {
        if attachedClarifyChip != nil { return "Add an optional note or question…" }
        if let decision {
            if choice != nil { return "Add optional details or send your choice…" }
            return decision.clarifyOptions.isEmpty ? "Type your reply…" : "Choose above or type your own answer…"
        }
        if associatedTask != nil { return "Follow up on this task…" }
        if sessionLevel { return "Message this agent…" }
        return s.selectedChat != nil ? "Steer or reply…" : (s.inFolder ? "Ask or delegate in \(s.folderTitle)…" : "Ask or delegate anything…") }
    private var choices: [ProviderInfo] { if s.inFolder { return s.providers }; let ready = s.providers.filter(\.signedIn); return ready.isEmpty ? s.providers : ready }
    private var editingTask: Bool { (s.selectedChat ?? 0) > 0 && s.task != nil }
    static func normalizeProvider(_ raw: String) -> String {
        let p = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return p == "agy" ? "antigravity" : (p == "claude-agent" ? "claude" : p)
    }
    static func inferredProvider(for t: TaskItem) -> String {
        let explicit = normalizeProvider(t.provider); if !explicit.isEmpty { return explicit }
        let name = t.agentName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let hit = [("antigravity:", "antigravity"), ("agy:", "antigravity"), ("codex:", "codex"), ("claude:", "claude"), ("cursor:", "cursor"), ("gemini:", "gemini")].first(where: { name.hasPrefix($0.0) }) { return hit.1 }
        return normalizeProvider(t.agentKind)
    }
    static func shownModel(for t: TaskItem?, editingTask: Bool, defaultModel: String, activeModel: String) -> String {
        if let t { let m = t.agentModel.trimmingCharacters(in: .whitespacesAndNewlines); if !m.isEmpty { return m }; if t.isExternalSession { return "" }; if editingTask { return defaultModel } }
        return activeModel
    }
    static func shownEffort(for t: TaskItem?, editingTask: Bool, defaultEffort: String, activeEffort: String) -> String {
        if let t { let e = t.agentEffort.trimmingCharacters(in: .whitespacesAndNewlines); if !e.isEmpty && e != "default" { return e }; if t.isExternalSession { return "" } }
        return editingTask ? defaultEffort : activeEffort
    }
    private var shownProviderId: String { if let t = s.task { let p = Self.inferredProvider(for: t); if !p.isEmpty { return p } }; return s.provider }
    private var shownProviderInfo: ProviderInfo? { s.providers.first { $0.id == shownProviderId } }
    private var shownDefaultModel: String { shownProviderInfo?.defaultModel ?? s.defaultModel }
    private var shownDefaultEffort: String { shownProviderInfo?.defaultEffort ?? s.defaultEffort }
    private var shownModel: String { Self.shownModel(for: s.task, editingTask: editingTask, defaultModel: shownDefaultModel, activeModel: s.activeModel) }
    private var shownEffort: String { Self.shownEffort(for: s.task, editingTask: editingTask, defaultEffort: shownDefaultEffort, activeEffort: s.activeEffort) }
    private var shownModelChoices: [String] {
        var list = s.models[shownProviderId] ?? []
        if !shownDefaultModel.isEmpty && !list.contains(shownDefaultModel) { list.insert(shownDefaultModel, at: 0) }
        if !shownModel.isEmpty && !list.contains(shownModel) { list.append(shownModel) }
        return list
    }
    private var modelSummary: String { [shownProviderInfo?.label ?? (shownProviderId.isEmpty ? nil : shownProviderId.capitalized), shownModel.isEmpty ? nil : shownModel, s.mode == "plan" ? "Plan" : nil].compactMap { $0 }.joined(separator: " ") }
    static func effortLabel(_ id: String) -> String { id == "" || id == "default" ? "Effort" : (id == "xhigh" ? "Extra high" : id.prefix(1).uppercased() + id.dropFirst()) }
    static func modelOptionLabel(_ model: String, defaultModel: String) -> String { model == defaultModel && !defaultModel.isEmpty ? "\(model) (default)" : model }
    static func effortOptionLabel(_ id: String, defaultEffort: String) -> String { let l = effortLabel(id); return id == defaultEffort && !defaultEffort.isEmpty ? "\(l) (default)" : l }
    private var effortSummary: String { Self.effortLabel(shownEffort) }
    static func mergeRestoredDraft(_ failed: String, current: String) -> String { failed.isEmpty ? current : (current.isEmpty ? failed : "\(failed)\n\(current)") }
    static func extractInlineAttachments(_ encoded: String, maxUploadBytes: Int64 = PendingAttachment.defaultMaxUploadBytes) -> (text: String, files: [URL], folder: String?) {
        var sections: [String] = [], urls: [URL] = [], folder: String? = nil, imgCount = 0
        let addURL: (String) -> Void = { path in
            let p = path.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !p.isEmpty, FileManager.default.fileExists(atPath: p) else { return }
            let u = URL(fileURLWithPath: p); if !urls.contains(u) { urls.append(u) }
        }
        ChatTextView.scanEncoded(encoded, onToken: { ch, raw in
            let v = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            switch ch {
            case ChatTextView.quoteStart where !v.isEmpty: sections.append(v.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n"))
            case ChatTextView.elemStart: if let ref = WorkspaceElementRef.decode(raw) { sections.append(ref.markdownQuote); addURL(ref.cropPath) }
            case ChatTextView.imgStart:
                if let att = PendingAttachment.from(url: URL(fileURLWithPath: v), maxUploadBytes: maxUploadBytes), att.isLocalPathRef { sections.append(att.inlineReferenceText) }
                else { addURL(v); imgCount += 1; sections.append("[Image \(imgCount): \((v as NSString).lastPathComponent)]") }
            case ChatTextView.fileStart:
                if let att = PendingAttachment.from(url: URL(fileURLWithPath: v), maxUploadBytes: maxUploadBytes), att.isLocalPathRef { sections.append(att.inlineReferenceText) }
                else { addURL(v); sections.append("[File: \((v as NSString).lastPathComponent)]") }
            case ChatTextView.folderStart where !v.isEmpty: folder = v
            case ChatTextView.followUpStart: if let fu = ChatTextView.parseFollowUpPayload(raw) { sections.append("> Follow up on “\(fu.title)”") }
            default: break
            }
        }, onText: { let body = $0.trimmingCharacters(in: .whitespacesAndNewlines); if !body.isEmpty { sections.append(body) } })
        return (sections.joined(separator: "\n\n"), urls, folder)
    }
    static func extractFollowUpIds(_ encoded: String) -> [Int] {
        var ids: [Int] = []
        ChatTextView.scanEncoded(encoded, onToken: { ch, raw in
            if ch == ChatTextView.followUpStart, let fu = ChatTextView.parseFollowUpPayload(raw), !ids.contains(fu.id) { ids.append(fu.id) }
        }, onText: { _ in })
        return ids
    }
    static func formatInlineMessage(_ encoded: String) -> String { extractInlineAttachments(encoded).text }
    static func formatMessage(draft: String, quotes: [String]) -> String {
        let prefix = quotes.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.map { "\(ChatTextView.quoteStart)\($0)\(ChatTextView.quoteEnd)" }.joined(separator: " ")
        return formatInlineMessage(prefix.isEmpty ? draft : "\(prefix) \(draft)")
    }
    static func extractQuote(_ part: String) -> String? {
        let lines = part.components(separatedBy: "\n")
        guard !lines.isEmpty, lines.allSatisfy({ $0 == ">" || $0.hasPrefix("> ") }) else { return nil }
        return lines.map { $0.hasPrefix("> ") ? String($0.dropFirst(2)) : "" }.joined(separator: "\n")
    }
    static func composeTaskAssociatedSend(composed: String, followUpIds: [Int], associatedTask: TaskItem?) -> (text: String, followUpIds: [Int], targetTaskId: Int?) {
        guard let task = associatedTask, task.id > 0, !task.isOwnerTask else { return (composed, followUpIds, nil) }
        var ids = followUpIds
        if !ids.contains(task.id) { ids.insert(task.id, at: 0) }
        let rawTitle = task.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? task.displayTitle : task.title
        let cleanTitle = CalmRailModel.cleanTitle(rawTitle)
        let label = cleanTitle.isEmpty ? "Task #\(task.id)" : cleanTitle
        let trimmed = composed.trimmingCharacters(in: .whitespacesAndNewlines)
        let out = trimmed.contains("Follow up on ")
            ? composed
            : (trimmed.isEmpty ? "> Follow up on “\(label)”" : "> Follow up on “\(label)”\n\n\(composed)")
        return (out, ids, task.id)
    }
    @discardableResult private func send(_ overrideText: String? = nil, queue: Bool = false) -> Bool {
        let raw = overrideText ?? editorRef.view?.encodedText ?? currentText, batch = files, parsed = Self.extractInlineAttachments(raw), parsedFuIds = Self.extractFollowUpIds(raw), option = choice, activeDec = decision, target = associatedTask?.id ?? s.selectedChat, dk = draftKey
        let uploadFiles = batch + parsed.files.filter { !batch.contains($0) }
        var composed = parsed.text
        if let dir = parsed.folder, !dir.isEmpty {
            if s.selectedChat == nil {
                let slug = s.projects.first { $0.path == dir }?.slug ?? (dir as NSString).lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
                s.selectedProject = slug; s.attachedPath = dir; s.runTarget = "local"
            } else { composed = composed.isEmpty ? "Folder: \(dir)" : "\(composed)\n\nFolder: \(dir)" }
        }
        guard !composed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !uploadFiles.isEmpty || option != nil || attachedClarifyChip != nil else { return false }
        if !queue, let cTask = clarifyTargetTask, attachedClarifyChip != nil {
            let noteText = composed.trimmingCharacters(in: .whitespacesAndNewlines)
            let sendId = s.beginOptimisticSend(draftKey: dk, raw: raw, draftFiles: [], text: noteText, uploadFiles: [], taskId: cTask.id, projectSlug: cTask.project, persistOutbox: false)
            localText = ""; syncedDraftKey = dk; syncedExternalSeq = s.draftExternalSeq; localTextReady = true; editorRef.view?.clearLiveText(); imeMarked = false
            Task {
                let ok = await s.submitAttachedClarify(for: cTask, note: noteText)
                s.finishOptimisticSend(clientMsgId: sendId, draftKey: dk, raw: raw, draftFiles: [], ok: ok)
                if !ok { sentPulse = false }
                else { sentPulse = true; try? await Task.sleep(for: .seconds(2.2)); sentPulse = false }
            }
            return true
        }
        let assoc = Self.composeTaskAssociatedSend(composed: composed, followUpIds: parsedFuIds, associatedTask: option == nil ? associatedTask : nil)
        let sendText = assoc.text, fuIds = assoc.followUpIds, targetTaskId = assoc.targetTaskId
        let sendSig = "ui:\(target ?? -999)|\(queue)|\(option?.label ?? "")|\(sendText)|\(uploadFiles.map(\.path).joined(separator: "\u{1F}"))"
        guard RecentSendDedup.begin(sendSig, window: 2.0) else { return false }
        let prevAnswered = s.answeredClarifyKey, submittedKey = activeDec.map { Self.clarifyKey(for: $0) }
        if let submittedKey { s.answeredClarifyKey = submittedKey }
        let outboxText = option.map { opt in sendText.isEmpty ? opt.label : "\(opt.label)\n\n\(sendText)" } ?? sendText
        let outboxTaskId = targetTaskId ?? s.selectedChat
        let sendId = s.beginOptimisticSend(draftKey: dk, raw: raw, draftFiles: batch, text: outboxText, uploadFiles: uploadFiles, taskId: outboxTaskId, projectSlug: s.task?.project ?? s.selectedProject, folder: s.chatFolder, forceNewSession: outboxTaskId == nil && (s.direct || !s.chatFolder.isEmpty), queue: queue)
        localText = ""; syncedDraftKey = dk; syncedExternalSeq = s.draftExternalSeq; localTextReady = true; editorRef.view?.clearLiveText()
        s.selectedClarifyOption = nil; imeMarked = false; files.removeAll { batch.contains($0) }; pendingAttachments.removeAll(); pendingQuote = nil; pendingElement = nil
        Task {
            let ok = await s.send(sendText, files: uploadFiles, option: option, queue: queue, clarifyTaskId: activeDec?.id, followUpIds: fuIds, targetTaskId: targetTaskId, draftKeyOverride: dk, deduplicatedByUI: true)
            RecentSendDedup.finish(sendSig, ok: ok)
            s.finishOptimisticSend(clientMsgId: sendId, draftKey: dk, raw: raw, draftFiles: batch, ok: ok)
            if !ok {
                sentPulse = false; if s.answeredClarifyKey == submittedKey { s.answeredClarifyKey = prevAnswered }
                if !s.lastApiFailureWasTransient && target == s.selectedChat && s.selectedClarifyOption == nil { s.selectedClarifyOption = option }
            } else if !queue { sentPulse = true; try? await Task.sleep(for: .seconds(2.2)); sentPulse = false }
        }
        return true
    }
    private var canQueueMessage: Bool { s.selectedChat != nil && s.task?.status == "working" && choice == nil }
    private var queuedBanner: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text("Queued for next turn (\(s.queuedMessages.count))").font(inter(11, .semibold)).foregroundStyle(Ink.honey)
            ForEach(s.queuedMessages) { item in
                HStack(spacing: 8) {
                    Text(item.text.replacingOccurrences(of: "\n", with: " ")).font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(1).help(item.text)
                    Spacer(minLength: 6)
                    Button("Send now") { s.sendQueuedMessageNow(item.id) }.font(inter(11.5, .medium)).foregroundStyle(Ink.text).padding(.horizontal, 8).frame(height: 22).background(Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)).buttonStyle(HandPlain()).handCursor()
                    Button { s.cancelQueuedMessage(item.id) } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 18, height: 18) }.buttonStyle(HandPlain()).handCursor().help("Remove queued message")
                }
            }
        }.padding(.horizontal, 12).padding(.vertical, 8).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
    }
    static func attachFromItemProviders(_ providers: [NSItemProvider], attach: @escaping (URL) -> Void, failed: @escaping () -> Void) -> Bool {
        var rest: [NSItemProvider] = [], handled = false
        for p in providers {
            guard p.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) else { rest.append(p); continue }
            handled = true
            p.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                let url = (item as? URL) ?? (item as? NSURL as URL?) ?? (item as? Data).flatMap { URL(dataRepresentation: $0, relativeTo: nil) ?? String(data: $0, encoding: .utf8).flatMap { URL(string: $0.trimmingCharacters(in: .whitespacesAndNewlines)) } } ?? (item as? String).flatMap { URL(string: $0.trimmingCharacters(in: .whitespacesAndNewlines)) }
                var isDir: ObjCBool = false
                if let url, url.isFileURL, url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue) { DispatchQueue.main.async { attach(url.standardizedFileURL) }; return }
                if let url, url.isFileURL, let staged = try? PendingAttachment.stageForComposer(url, copySmall: ChatAttachments.copy) { DispatchQueue.main.async { attach(staged.url) }; return }
                DispatchQueue.main.async { if !ChatAttachments.attachFromItemProviders([p], attach: attach, failed: failed) { failed() } }
            }
        }
        return rest.isEmpty ? handled : (ChatAttachments.attachFromItemProviders(rest, attach: attach, failed: failed) || handled)
    }
    private func queueInlineURL(_ url: URL) { localAttachSeq += 1; pendingAttachments.append(PendingAttachmentItem(id: 100_000 + localAttachSeq, url: url)) }
    private func chooseFiles() {
        let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.canChooseDirectories = true; panel.allowsMultipleSelection = true; panel.prompt = "Attach"
        panel.begin { response in
            guard response == .OK else { return }
            for url in panel.urls {
                var isDir: ObjCBool = false
                if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue { queueInlineURL(url) }
                else if let staged = try? PendingAttachment.stageForComposer(url, copySmall: ChatAttachments.copy) { queueInlineURL(staged.url) }
                else { s.flash("Couldn't attach \(url.lastPathComponent). File must exist and be readable.") }
            }
        }
    }

    static func externalWakeActionKind(for t: TaskItem, localAgySignedIn: Bool) -> String {
        guard t.agentRole == "external", t.effectiveNeedsIsError else { return "" }
        let combined = "\(t.why) \(t.need)"
        let mentionsAgy = t.agentName.hasPrefix("antigravity:") || combined.localizedCaseInsensitiveContains("antigravity") || combined.localizedCaseInsensitiveContains("agy")
        let mentionsWake = combined.localizedCaseInsensitiveContains("Saved your reply in Hive") || combined.localizedCaseInsensitiveContains("Deliver now") || combined.localizedCaseInsensitiveContains("Retry wake") || combined.localizedCaseInsensitiveContains("wake this idle")
        if mentionsAgy && (!localAgySignedIn || combined.localizedCaseInsensitiveContains("signed in") || combined.localizedCaseInsensitiveContains("Sign in to Antigravity")) {
            return "agy_sign_in"
        }
        return mentionsWake ? "retry_wake" : ""
    }

    var body: some View {
        if !sessionLevel, !s.dashboard, let task = focusedTask, task.status == "needs", !task.effectiveNeedsIsError, !Self.hasMatchingApproval(task, in: s.approvals), s.answeredClarifyKey != Self.clarifyKey(for: task), !s.inFolder {
            Button("Reply in Workspace") { s.sessionTab = .workspace }.buttonStyle(Pill(primary: true))
                .padding(.vertical, 16).frame(maxWidth: .infinity)
        } else {
            replyBody
        }
    }

    private var replyBody: some View {
        VStack(spacing: docked ? 0 : 8) {
            // On Hive's own chat, whatever is waiting on you sits right above the box: one click to answer it.
            if home && !s.dashboard {
                ForEach(s.sessions.map(\.focus).filter { $0.status == "needs" && !Self.hasMatchingApproval($0, in: s.approvals) }.prefix(2)) { t in
                    let isErr = t.effectiveNeedsIsError
                    Button { s.open(task: t.id) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack { Tag(text: t.harness); Text(t.title).font(inter(13.5, .semibold)).lineLimit(1).textSelection(.enabled) }
                            Text(t.needsSummary.isEmpty ? "Waiting for your choice" : t.needsSummary).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                        .background(isErr ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(isErr ? Ink.alertLine : Ink.honey.opacity(0.42))).contentShape(Rectangle())
                    }.buttonStyle(HandPlain())
                }
            } else if let t = decision {
                if decisionInline {
                    if let picked = choice {
                        HStack(spacing: 8) {
                            Image(systemName: "checkmark.circle.fill").font(.system(size: 12)).foregroundStyle(Ink.honey)
                            Text("Selected: \(picked.label)").font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                            Spacer(minLength: 6)
                            Button { s.selectedClarifyOption = nil } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 20, height: 20).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Clear selection")
                        }.padding(.horizontal, 12).padding(.vertical, 6).background(Ink.honeyBg, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.honey.opacity(0.45)))
                    }
                } else if collapseDecisionOverCanvas && !expandDecisionOverCanvas {
                    Button { expandDecisionOverCanvas = true } label: {
                        HStack(spacing: 8) {
                            Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5)
                            Text(t.decisionPrompt).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                            Spacer(minLength: 6)
                            Text(t.clarifyOptions.isEmpty ? "Reply" : "Options (\(t.clarifyOptions.count))").font(inter(11.5, .semibold)).foregroundStyle(Ink.honey)
                            Image(systemName: "chevron.up").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.muted)
                        }
                        .padding(.horizontal, 12).padding(.vertical, 7)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
                        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.honey.opacity(0.38)))
                        .contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                } else {
                    VStack(alignment: .trailing, spacing: 4) {
                        if collapseDecisionOverCanvas {
                            Button { expandDecisionOverCanvas = false } label: {
                                HStack(spacing: 4) { Text("Hide options").font(inter(11.5, .medium)); Image(systemName: "chevron.down").font(.system(size: 9.5, weight: .semibold)) }
                                    .foregroundStyle(Ink.muted).padding(.horizontal, 8).padding(.vertical, 3)
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                        ComposerDecisionCard(task: t, selection: $s.selectedClarifyOption, inline: false)
                    }
                }
            } else if let t = focusedTask, (t.status == "needs" || (t.status == "queued" && !t.why.isEmpty)), !Self.hasMatchingApproval(t, in: s.approvals), s.answeredClarifyKey != Self.clarifyKey(for: t), !t.needsSummary.isEmpty, !(s.dashboard && t.hasView && !t.effectiveNeedsIsError), !(decisionInline && s.activeOutcomeTaskId != nil && !t.effectiveNeedsIsError) {
                let isErr = t.effectiveNeedsIsError
                VStack(alignment: .leading, spacing: 6) {
                    if isErr {
                        let errText = VStack(alignment: .leading, spacing: 4) {
                            if !t.why.isEmpty { Text(t.why).font(inter(13.5, .medium)).foregroundStyle(Ink.text).lineSpacing(3).fixedSize(horizontal: false, vertical: true) }
                            if !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24))) {
                                Text(t.need).font(inter(13)).foregroundStyle(t.why.isEmpty ? Ink.text : Ink.muted).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                        ViewThatFits(in: .vertical) {
                            errText
                            ScrollView(.vertical, showsIndicators: true) { errText }.frame(height: 140)
                        }.frame(maxHeight: 140)
                        if t.agentRole != "external" {
                            if t.isProviderError {
                                let alts = s.providers.filter { $0.signedIn }.sorted { $0.id == shownProviderId && $1.id != shownProviderId }
                                if !alts.isEmpty {
                                    HStack(spacing: 6) {
                                        ForEach(alts) { alt in
                                            Button(alt.id == shownProviderId ? "Retry with \(alt.label)" : "Switch to \(alt.label) & retry") { s.updateTaskConfig(provider: alt.id, resume: true) }
                                                .buttonStyle(Pill(primary: alt.id == shownProviderId))
                                        }
                                    }.padding(.top, 2)
                                }
                            } else {
                                HStack(spacing: 6) {
                                    Button("Continue") { s.updateTaskConfig(provider: shownProviderId, resume: true) }.buttonStyle(Pill(primary: true))
                                }.padding(.top, 2)
                            }
                        } else {
                            let ext = Self.externalWakeActionKind(for: t, localAgySignedIn: s.localAgySignedIn)
                            if !ext.isEmpty {
                                HStack(spacing: 8) {
                                    if ext == "agy_sign_in" || !s.localAgySignedIn {
                                        Button { s.signInLocalAgyCli() } label: { HStack(spacing: 6) { if s.signingInLocalAgy { Spinner() }; Text(s.signingInLocalAgy ? "Waiting for browser sign-in…" : "Sign in to Antigravity") } }
                                            .buttonStyle(Pill(primary: true)).disabled(s.signingInLocalAgy)
                                    }
                                    Button { s.retryExternalWakes() } label: { HStack(spacing: 6) { if s.retryingExternalWakes { Spinner() }; Text(s.retryingExternalWakes ? "Delivering…" : "Deliver now") } }
                                        .buttonStyle(Pill(primary: ext == "retry_wake" && s.localAgySignedIn)).disabled(s.retryingExternalWakes || s.signingInLocalAgy)
                                }.padding(.top, 2)
                            }
                        }
                    } else {
                        HStack(alignment: .top, spacing: 8) {
                            Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5).padding(.top, 5)
                            Text(t.decisionPrompt).font(inter(13, .medium)).foregroundStyle(Ink.text).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.vertical, 8)
                    .background(isErr ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(isErr ? Ink.alertLine : Ink.honey.opacity(0.38)))
            }
            VoiceStatus(target: .composer, docked: docked)
            if let t = s.task, t.agentRole == "external", t.status != "working", t.pendingInboxCount > 0, !t.effectiveNeedsIsError {
                HStack(spacing: 10) {
                    Circle().fill(Ink.honey).frame(width: 6.5, height: 6.5)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(t.pendingInboxCount) queued message\(t.pendingInboxCount == 1 ? "" : "s") for \(t.harness)").font(inter(12.5, .semibold)).foregroundStyle(Ink.text)
                        Text("Hive delivers these automatically once \(t.harness) is free. Keep \(t.harness) out of fullscreen on the same Space to post directly into its prompt box.").font(inter(12)).foregroundStyle(Ink.muted)
                    }
                    Spacer(minLength: 6)
                    Button { s.retryExternalWakes() } label: { HStack(spacing: 5) { if s.retryingExternalWakes { Spinner() }; Text(s.retryingExternalWakes ? "Delivering…" : "Deliver now") } }.buttonStyle(Pill(primary: true)).disabled(s.retryingExternalWakes).fixedSize().help("Deliver queued Hive messages to \(t.harness) now")
                    Button("Open \(t.harness)") { s.openExternalApp(for: t.agentName, harness: t.harness) }.buttonStyle(Pill()).fixedSize().help("Bring \(t.harness) to the front")
                }.padding(.horizontal, 12).padding(.vertical, 8).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.honey.opacity(0.38)))
                    .padding(.horizontal, docked ? 18 : 0).padding(.top, docked ? 8 : 0)
            }
            if !s.queuedMessages.isEmpty { queuedBanner.padding(.horizontal, docked ? 18 : 0).padding(.top, docked ? 8 : 0) }
            ComposerMentionPopover(s: s, text: currentText, editor: editorRef.view, docked: docked, controller: mentionController, dismissed: $dismissedMention)
            VStack(spacing: 4) {
                if let chip = attachedClarifyChip, let cTask = clarifyTargetTask {
                    HStack(spacing: 8) {
                        HStack(spacing: 6) {
                            Text(chip.label).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                            Button { s.detachClarifyChoices(for: cTask.id) } label: {
                                Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 16, height: 16).contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor().help("Clear choices to ask a plain follow-up")
                        }
                        .padding(.horizontal, 9).frame(height: 24)
                        .background(Ink.honeyBg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.honey.opacity(0.45)))
                        if !chip.hint.isEmpty {
                            Text(chip.hint).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.tail)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.bottom, 4)
                }
                if !files.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(files, id: \.self) { url in
                                ComposerAttachmentTile(url: url) { files.removeAll { $0 == url } }
                            }
                        }
                    }
                }
                ChatEditor(text: textBinding, pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, contextKey: draftKey, minHeight: 28, maxHeight: 160, onHeightChange: { composerHeight = $0 }, onEscape: { ComposerMentionResolver.dismissIfActive(s: s, text: currentText, editor: editorRef.view, dismissed: &dismissedMention) }, onKeyDown: { mentionController.handleKeyDown($0) }, onBind: { editorRef.view = $0 }, onMarkedChange: { imeMarked = $0 }, queueSubmit: canQueueMessage ? { send($0, queue: true) } : nil, submit: { send($0) }, attach: { _ in }, attachmentError: { s.statusNote = "Couldn't read attachment" }).frame(height: composerHeight).clipped().overlay(alignment: .topLeading) { if currentText.isEmpty && !imeMarked { Text(prompt).font(inter(15)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false) } }
                HStack(spacing: 8) {
                    Button(action: chooseFiles) { Image(systemName: "paperclip") }.buttonStyle(HandPlain()).fixedSize().layoutPriority(2).help("Attach images, files, or a folder inline")
                    VoiceMic(target: .composer).fixedSize().layoutPriority(2)
                    folderPill
                    if s.developerMode { modelMenu; effortMenu }
                    Spacer(minLength: 4)
                    if sentPulse { Text("Sent ✓").font(inter(12, .semibold)).foregroundStyle(Ink.good).fixedSize().layoutPriority(1).transition(.opacity) }
                    else if !blank { HStack(spacing: 4) { Image(systemName: "checkmark.circle").font(.system(size: 11, weight: .semibold)); Text("Draft saved").font(inter(11.5, .medium)).lineLimit(1) }.foregroundStyle(Ink.faint).layoutPriority(0).help("Saved locally — safe across app restarts and updates") }
                    if canQueueMessage {
                        Button { _ = send(queue: true) } label: {
                            HStack(spacing: 4) { Text("Queue").font(inter(12, .medium)); Text("⌥↵").font(mono(9.5)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.vertical, 1).background(Ink.hover, in: RoundedRectangle(cornerRadius: 4)) }
                                .foregroundStyle(blank ? Ink.faint : Ink.text).padding(.horizontal, 10).frame(height: 30).background(Ink.hover.opacity(0.6), in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().layoutPriority(1.5).disabled(blank).help("Queue for after this turn finishes (⌥↵)")
                    }
                    Button { _ = send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.honey : Ink.onHoney).frame(width: 30, height: 30).background(blank ? Ink.honey.opacity(0.28) : Ink.honey, in: Circle())
                    }.buttonStyle(HandPlain()).fixedSize().layoutPriority(2).disabled(blank).help(canQueueMessage ? "Send now (steers active run)" : "Send")
                }
            }
            .padding(.leading, docked ? 18 : 16).padding(.trailing, docked ? 16 : 9).padding(.top, docked ? 10 : 13).padding(.bottom, docked ? 12 : 9)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: docked ? 0 : 22))
            .overlay { if !docked { RoundedRectangle(cornerRadius: 22).strokeBorder(Ink.strong) } }
            .onDrop(of: [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item], isTargeted: nil) { Self.attachFromItemProviders($0, attach: { queueInlineURL($0) }, failed: { s.statusNote = "Couldn't read dropped file" }) }
        }
        .frame(maxWidth: (fullWidth || docked) ? .infinity : 760).padding(.horizontal, docked ? 0 : (fullWidth ? 24 : 28)).padding(.top, docked ? 0 : 8).padding(.bottom, docked ? 0 : 16).frame(maxWidth: .infinity)
        .background(docked ? Ink.card : Color.clear)
        .onAppear { focus = true; localText = storedText; syncedDraftKey = draftKey; syncedExternalSeq = s.draftExternalSeq; localTextReady = true }
        .onChange(of: s.selectedChat) { _, _ in focus = true; s.selectedClarifyOption = nil; s.answeredClarifyKey = nil; expandDecisionOverCanvas = false; dismissedMention = ""; localText = storedText; syncedDraftKey = draftKey; syncedExternalSeq = s.draftExternalSeq; localTextReady = true; imeMarked = editorRef.view?.hasVisualText ?? !localText.isEmpty }
        .onChange(of: draftKey) { _, _ in dismissedMention = ""; localText = storedText; syncedDraftKey = draftKey; syncedExternalSeq = s.draftExternalSeq; localTextReady = true; imeMarked = editorRef.view?.hasVisualText ?? !localText.isEmpty }
        .onChange(of: s.draftSyncRev) { _, _ in let ext = storedText; if ext != localText || syncedExternalSeq != s.draftExternalSeq { localText = ext; syncedDraftKey = draftKey; syncedExternalSeq = s.draftExternalSeq; localTextReady = true } }
        .onDisappear { if let live = editorRef.view?.encodedText, (!live.isEmpty || !DurableOutboxStore.shared.hasInFlightDraft(forKey: draftKey)) { if isTaskDraft { s.saveDraftSilently(draftKey, live) } else { s.setSessionDraftSilently(draftKey, live) } } }
        .onChange(of: focusedTask?.id) { _, _ in s.selectedClarifyOption = nil; expandDecisionOverCanvas = false }
        .onChange(of: focusedTask?.status) { _, st in if st != "needs" { s.answeredClarifyKey = nil } }
        .onChange(of: focusedTask?.decisionPrompt) { _, _ in s.selectedClarifyOption = nil }
    }

    // Optional folder attachment right on the unified Home composer (defaults to no folder; attaching one runs directly in that repo).
    @ViewBuilder private var folderPill: some View {
        let starting = s.selectedChat == nil, canRebind = !starting && (s.task?.id ?? 0) > 0
        let rawFolder = s.inFolder ? s.activeCwd : s.task.flatMap { t in s.projects.first { $0.slug == t.project }?.path } ?? ""
        let slug = s.task?.project ?? s.selectedProject
        let folder = IdeStore.resolveLocalPath(rawFolder, slug: slug), path = IdeStore.displayFolderPath(rawFolder, slug: slug)
        let shown = !path.isEmpty ? path : slug
        if starting || !shown.isEmpty {
            HStack(spacing: 6) {
                Button { if starting { s.addProjectFolder() } else if let t = s.task, t.id > 0 { s.rebindSessionFolder(t) } } label: {
                    HStack(spacing: 5) {
                        Image(systemName: shown.isEmpty ? "plus" : "folder").font(.system(size: 11, weight: .semibold)).fixedSize()
                        Text(shown.isEmpty ? "Folder" : shown).font(inter(12.5)).lineLimit(1).truncationMode(.middle)
                    }.contentShape(Rectangle())
                }.buttonStyle(HandPlain()).disabled(!starting && !canRebind).handCursor()
                .help(starting ? "Attach a folder for direct coding" : "Change session folder (\(folder.isEmpty ? slug : folder))")
                if starting && !folder.isEmpty {
                    Button { s.newAgent() } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).fixedSize().contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Detach folder")
                }
            }
            .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 26).frame(maxWidth: 165).background(Ink.hover, in: Capsule()).layoutPriority(-1)
        }
    }

    private var modelMenu: some View {
        Button { showModelPopover.toggle() } label: {
            HStack(spacing: 5) { Image(systemName: "slider.horizontal.3").font(.system(size: 12, weight: .medium)).fixedSize(); if !modelSummary.isEmpty { Text(modelSummary).font(inter(12.5)).lineLimit(1).truncationMode(.tail) } }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).layoutPriority(0).handCursor().help("AI and model\(modelSummary.isEmpty ? "" : " (\(modelSummary))")")
        .popover(isPresented: $showModelPopover, arrowEdge: .top) {
            VStack(alignment: .leading, spacing: 4) {
                Text("AI").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.top, 4)
                ForEach(choices) { p in
                    DarkPopoverRow(title: p.label, selected: p.id == shownProviderId, disabled: (s.selectedChat ?? 0) < 0) {
                        if editingTask { s.updateTaskConfig(provider: p.id) } else { s.provider = p.id; if p.id != "codex" && s.effort == "ultra" { s.effort = "max" } }
                        showModelPopover = false
                    }
                }
                Hair().padding(.vertical, 4)
                Text("Model").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10)
                if shownModelChoices.isEmpty { Text("Loading models…").font(inter(12)).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.vertical, 6) }
                else {
                    ForEach(shownModelChoices, id: \.self) { m in
                        DarkPopoverRow(title: Self.modelOptionLabel(m, defaultModel: shownDefaultModel), selected: m == shownModel) {
                            if editingTask { s.updateTaskConfig(model: m) } else { s.model = (m == s.defaultModel ? "" : m) }; showModelPopover = false
                        }
                    }
                }
            }.padding(8).frame(minWidth: 230).background(Ink.card).preferredColorScheme(.dark)
        }
    }
    private var effortMenu: some View {
        let opts = s.efforts(for: shownProviderId, model: shownModel), cur = shownEffort.isEmpty ? "default" : shownEffort
        return Button { showEffortPopover.toggle() } label: {
            HStack(spacing: 4) { Image(systemName: "gauge.medium").font(.system(size: 12, weight: .medium)); Text(effortSummary).font(inter(12.5)) }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).fixedSize().layoutPriority(2).handCursor().help("Reasoning effort")
        .popover(isPresented: $showEffortPopover, arrowEdge: .top) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Effort").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.top, 4)
                if shownDefaultEffort.isEmpty {
                    DarkPopoverRow(title: "Default", selected: cur == "default") {
                        if editingTask { s.updateTaskConfig(effort: "default", resume: s.task?.status == "needs" || s.task?.status == "queued") } else { s.effort = "default" }; showEffortPopover = false
                    }
                }
                ForEach(opts, id: \.self) { id in
                    DarkPopoverRow(title: Self.effortOptionLabel(id, defaultEffort: shownDefaultEffort), selected: cur == id) {
                        if editingTask { s.updateTaskConfig(effort: id, resume: s.task?.status == "needs" || s.task?.status == "queued") } else { s.effort = (id == s.defaultEffort ? "default" : id) }; showEffortPopover = false
                    }
                }
            }.padding(8).frame(minWidth: 170).background(Ink.card).preferredColorScheme(.dark)
        }
    }
}
