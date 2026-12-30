import AppKit
import Foundation
import ScreenCaptureKit
import SwiftUI

// MARK: - Floating Quick Bar (`fn+Shift` voice-first toggle; `fn` tap dictates anywhere)

extension IdeStore {
    func startQuickBarSession(_ prompt: String, frontApp: String) async -> (id: Int, title: String, error: String?) {
        let eff = effort == "default" ? "" : effort
        let body = QuickBar.sessionPayload(prompt: prompt, frontApp: frontApp, provider: provider, model: model, effort: eff, mode: mode)
        defer { refreshState() }
        guard let r = await api("POST", "/api/sessions", body: body, timeout: 30) as? [String: Any],
              let id = r["id"] as? Int, id > 0 else {
            return (0, "", statusNote.isEmpty ? "Can’t reach Hive." : statusNote)
        }
        return (id, (r["title"] as? String ?? "").isEmpty ? prompt : (r["title"] as? String ?? prompt), nil)
    }
}

final class QuickBarTextView: NSTextView {
    var submit: (String) -> Bool = { _ in false }
    var attach: (URL) -> Void = { _ in }
    var onEscape: (() -> Void)?
    var onUserEdit: (() -> Void)?
    var onMarkedChange: ((Bool) -> Void)?
    private(set) lazy var editorUndoManager = UndoManager()
    private var activeUndoManager: UndoManager { undoManager ?? editorUndoManager }

    func handleUndoRedoKey(_ event: NSEvent) -> Bool {
        let mods = event.modifierFlags.intersection([.command, .option, .control, .shift])
        let ch = event.charactersIgnoringModifiers?.lowercased() ?? ""
        if mods == .command && ch == "z" {
            if activeUndoManager.canUndo { activeUndoManager.undo(); didChangeText() }
            return true
        }
        if (mods == [.command, .shift] && ch == "z") || (mods == .command && ch == "y") {
            if activeUndoManager.canRedo { activeUndoManager.redo(); didChangeText() }
            return true
        }
        return false
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if handleUndoRedoKey(event) { return true }
        return super.performKeyEquivalent(with: event)
    }

    override func keyDown(with event: NSEvent) {
        if handleUndoRedoKey(event) { return }
        if VoiceEngine.isCancelKey(keyCode: event.keyCode, flags: event.modifierFlags) { onEscape?(); return }
        let isReturn = event.keyCode == 36 || event.keyCode == 76
        if isReturn && !hasMarkedText() && event.modifierFlags.intersection([.shift, .command, .option, .control]).isEmpty {
            let live = string
            if submit(live) { clearLiveText() }
            return
        }
        onUserEdit?()
        super.keyDown(with: event)
        onMarkedChange?(hasMarkedText() || !string.isEmpty)
    }

    static func shouldAttachImage(from board: NSPasteboard) -> Bool {
        let hasPng = (board.data(forType: .png)?.isEmpty == false)
        let hasTiff = (board.data(forType: .tiff)?.isEmpty == false)
        guard hasPng || hasTiff else { return false }
        if hasPng { return true }
        return board.data(forType: .rtf) == nil && board.string(forType: .string)?.isEmpty != false
    }

    override func paste(_ sender: Any?) {
        let board = NSPasteboard.general
        if Self.shouldAttachImage(from: board) {
            if let png = board.data(forType: .png), !png.isEmpty, let saved = try? QuickBarAttachments.save(png, extension: "png") { attach(saved); return }
            if let tiff = board.data(forType: .tiff), !tiff.isEmpty, let img = NSImage(data: tiff), let rep = img.tiffRepresentation, let png = NSBitmapImageRep(data: rep)?.representation(using: .png, properties: [:]), let saved = try? QuickBarAttachments.save(png, extension: "png") { attach(saved); return }
        }
        pasteAsPlainText(sender)
    }

    func clearLiveText() {
        string = ""
        didChangeText()
        onMarkedChange?(false)
    }
}

struct QuickBarInputEditor: NSViewRepresentable {
    @Binding var text: String
    var onEscape: () -> Void
    var onUserEdit: () -> Void
    var onBind: (QuickBarTextView) -> Void
    var onMarkedChange: (Bool) -> Void
    var submit: (String) -> Bool
    var attach: (URL) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false; scroll.hasVerticalScroller = false; scroll.borderType = .noBorder
        let tv = QuickBarTextView()
        tv.drawsBackground = false; tv.isRichText = false; tv.allowsUndo = true
        tv.isAutomaticQuoteSubstitutionEnabled = false; tv.isAutomaticDashSubstitutionEnabled = false
        tv.font = NSFont.systemFont(ofSize: 15.5); tv.textColor = NSColor(Ink.text); tv.insertionPointColor = NSColor(Ink.honey)
        tv.textContainerInset = NSSize(width: 0, height: 3)
        tv.isVerticallyResizable = true; tv.isHorizontallyResizable = false
        tv.textContainer?.widthTracksTextView = true
        tv.delegate = context.coordinator
        tv.submit = submit; tv.attach = attach; tv.onEscape = onEscape; tv.onUserEdit = onUserEdit; tv.onMarkedChange = onMarkedChange
        tv.string = text
        scroll.documentView = tv
        onBind(tv)
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let tv = scroll.documentView as? QuickBarTextView else { return }
        tv.submit = submit; tv.attach = attach; tv.onEscape = onEscape; tv.onUserEdit = onUserEdit; tv.onMarkedChange = onMarkedChange
        if !tv.hasMarkedText(), tv.string != text {
            tv.string = text
            onMarkedChange(!text.isEmpty)
        }
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: QuickBarInputEditor
        init(parent: QuickBarInputEditor) { self.parent = parent }
        func undoManager(for view: NSTextView) -> UndoManager? { (view as? QuickBarTextView)?.editorUndoManager }
        func textDidChange(_ notification: Notification) {
            guard let tv = notification.object as? QuickBarTextView else { return }
            if parent.text != tv.string { parent.text = tv.string }
            parent.onMarkedChange(tv.hasMarkedText() || !tv.string.isEmpty)
        }
    }
}

@MainActor
final class QuickBar: ObservableObject {
    static let shared = QuickBar()
    @Published var text = ""
    @Published var prompt = ""
    @Published var reply = ""
    @Published var tasks: [QuickTask] = []
    @Published var sessionId = 0
    @Published var viewRev: Int64 = 0
    @Published var hasCustomView = false
    @Published var sending = false
    @Published var sharing = false
    @Published var shareNote = ""
    @Published var liveStatus = ""
    @Published var frontApp = ""
    @Published var pendingAttachments: [PendingAttachmentItem] = []
    @Published var capturing = false
    private var attachSeq = 0

    var hasInlineAttachment: Bool { !pendingAttachments.isEmpty }
    func queueInlineAttachment(_ url: URL) {
        attachSeq += 1
        pendingAttachments.append(PendingAttachmentItem(id: attachSeq, url: url))
        resize()
    }
    func removeAttachment(_ id: Int) {
        pendingAttachments.removeAll { $0.id == id }
        resize()
    }

    static func inlineMarkdown(_ raw: String) -> AttributedString {
        (try? AttributedString(markdown: raw, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(raw)
    }

    var hasWidget: Bool { Self.shouldShowWidget(sessionId: sessionId, viewRev: viewRev, hasCustomView: hasCustomView) }
    static func shouldShowWidget(sessionId: Int, viewRev: Int64, hasCustomView: Bool) -> Bool { sessionId > 0 && viewRev > 0 && hasCustomView }
    func handleEmptyWidget() {
        guard hasCustomView else { return }
        hasCustomView = false; viewRev = 0
        if panel?.isVisible == true { resize(animated: true) }
    }
    static func panelSize(hasWidget: Bool, fittingHeight: CGFloat) -> NSSize {
        hasWidget ? NSSize(width: 560, height: 480) : NSSize(width: 600, height: min(max(fittingHeight, 64), 420))
    }

    enum FnShiftAction: Equatable { case openAndListen, finishAndSubmit, stopDictation, hide }
    static func resolveFnShift(visible: Bool, quickBarListening: Bool, anyListening: Bool) -> FnShiftAction {
        if !visible { return .openAndListen }
        if quickBarListening { return .finishAndSubmit }
        return anyListening ? .stopDictation : .hide
    }
    static let sessionEndpoint = "/api/sessions"
    static func sessionPayload(prompt: String, frontApp: String, provider: String, model: String, effort: String, mode: String) -> [String: Any] {
        var b: [String: Any] = ["prompt": prompt, "node": "quickbar", "provider": provider, "model": model, "effort": effort, "mode": mode, "nodes": ["vm"]]
        if !frontApp.isEmpty { b["app"] = frontApp }
        return b
    }
    static let legacySavedKeys = ["hive.quickbar.prompt", "hive.quickbar.reply", "hive.quickbar.sessionId", "hive.quickbar.viewRev"]
    var unseenFinishedAt: Date? = nil
    private init() {}
    static func shouldClearStaleReplyOnOpen(sending: Bool, unseenFinishedAt: Date?, now: Date = Date()) -> Bool {
        if sending { return false }
        if let finished = unseenFinishedAt, now.timeIntervalSince(finished) <= 120 { return false }
        return true
    }
    func purgeLegacySavedReply() {
        let ud = UserDefaults.standard
        for k in Self.legacySavedKeys { ud.removeObject(forKey: k) }
    }
    func resetPreviousReply() {
        pollTask?.cancel(); pollTask = nil; unseenFinishedAt = nil
        prompt = ""; reply = ""; liveStatus = ""; tasks = []; sessionId = 0; viewRev = 0; hasCustomView = false; sharing = false; shareNote = ""
    }
    func clearReply() { resetPreviousReply(); resize(animated: true) }

    weak var textField: QuickBarTextView?
    var panel: EscapePanel?, host: NSHostingView<QuickBarView>?, fnDown: Date?, fnKeyHeld = false, fnShiftChord = false, pollTask: Task<Void, Never>?
    var isPanelVisible: Bool { panel?.isVisible == true }
    var panelWindow: NSWindow? { panel }
    nonisolated let tapRunner = QuickBarEventTapRunner()
    var globalMon: Any?, localMon: Any?, outsideLocalMon: Any?, outsideGlobalMon: Any?, axTimer: Timer?

    func captureScreen() {
        guard !capturing else { return }
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess()
            reply = "Allow Screen Recording for Hive in System Settings, then click Screenshot again."; resize(); return
        }
        capturing = true
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        panel?.orderOut(nil)
        Task {
            defer { capturing = false; panel?.makeKeyAndOrderFront(nil); if let f = textField { panel?.makeFirstResponder(f) }; resize() }
            try? await Task.sleep(for: .milliseconds(70))
            guard let id = screen?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
                  let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
                  let display = content.displays.first(where: { $0.displayID == id }) else { reply = "Couldn’t capture screen."; return }
            let filter = SCContentFilter(display: display, excludingWindows: []), config = SCStreamConfiguration(), scale = screen?.backingScaleFactor ?? 2
            config.width = Int(ceil(display.frame.width * scale)); config.height = Int(ceil(display.frame.height * scale)); config.showsCursor = false
            guard let cg = try? await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config),
                  let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]),
                  let saved = try? QuickBarAttachments.save(png, extension: "png") else { reply = "Couldn’t capture screen."; return }
            queueInlineAttachment(saved)
        }
    }

    @discardableResult
    func send(_ overrideText: String? = nil) -> Bool {
        let raw = overrideText ?? textField?.string ?? text
        let q = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let batch = pendingAttachments
        var files: [URL] = [], folder: String? = nil
        for item in batch {
            var isDir: ObjCBool = false
            if item.url.hasDirectoryPath || (FileManager.default.fileExists(atPath: item.url.path, isDirectory: &isDir) && isDir.boolValue) {
                folder = item.url.path
            } else { files.append(item.url) }
        }
        guard (!q.isEmpty || !files.isEmpty || folder != nil), !sending else { return false }
        let label = q.isEmpty ? (files.first?.lastPathComponent ?? "Screenshot") : q
        pollTask?.cancel(); pollTask = nil
        text = ""; pendingAttachments.removeAll(); if overrideText == nil { textField?.clearLiveText() }
        prompt = label; reply = ""; liveStatus = ""; tasks = []; sessionId = 0; viewRev = 0; hasCustomView = false; sharing = false; shareNote = ""; sending = true; resize()
        pollTask = Task {
            var seed = q.isEmpty ? "Look at this attachment." : q
            if let dir = folder, !dir.isEmpty { seed += "\n\nFolder: \(dir)" }
            let resolved = await IdeStore.resolveAttachmentsForSend(draft: seed, files: files) { att, data in
                let safeName = att.name.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? "attachment.png"
                let uploaded = await IdeStore.shared.api("POST", "/api/files?node=quickbar&name=\(safeName)", body: ["data": data.base64EncodedString()], timeout: 120) as? [String: Any]
                return uploaded?["path"] as? String
            }
            let body: String
            switch resolved {
            case .resolved(let parts): body = parts.joined(separator: "\n\n")
            case .failed(_, let msg):
                reply = msg; if text.isEmpty { text = raw }; pendingAttachments = batch; sending = false; resize(); return
            }
            let started = await IdeStore.shared.startQuickBarSession(body, frontApp: frontApp)
            guard started.id > 0 else {
                reply = started.error ?? "Can’t reach Hive."; if text.isEmpty { text = raw }; pendingAttachments = batch; sending = false; resize(); return
            }
            sessionId = started.id; tasks = [QuickTask(id: started.id, title: started.title, status: "working")]; resize()
            await pollSession(started.id)
        }
        return true
    }

    private func pollSession(_ tid: Int) async {
        defer {
            sending = false; liveStatus = ""
            if panel?.isVisible == true { resize(animated: hasWidget) }
            else if !reply.isEmpty || hasWidget { unseenFinishedAt = Date() }
            IdeStore.shared.refreshState()
        }
        for _ in 0..<180 {
            if Task.isCancelled { return }
            try? await Task.sleep(for: .milliseconds(900))
            if Task.isCancelled { return }
            guard let r = await IdeStore.shared.api("GET", "/api/tasks/\(tid)?session=1", timeout: 15) as? [String: Any],
                  let t = r["task"] as? [String: Any] else { continue }
            let st = t["status"] as? String ?? "working", title = (t["session_title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (t["title"] as? String ?? prompt)
            let rev = (t["view_rev"] as? NSNumber)?.int64Value ?? 0, rows = r["log"] as? [[String: Any]] ?? []
            let customView = (t["has_custom_view"] as? Bool) ?? ((t["has_view"] as? NSNumber)?.intValue == 1)
            tasks = [QuickTask(id: tid, title: title, status: st)]
            if customView && rev > 0 && (rev != viewRev || !hasCustomView) {
                let grew = !hasWidget; hasCustomView = true; viewRev = rev; if panel?.isVisible == true { resize(animated: grew) }
            } else if !customView && hasCustomView {
                hasCustomView = false; viewRev = 0; if panel?.isVisible == true { resize(animated: true) }
            }
            let latestAgent = rows.reversed().compactMap { row -> String? in
                guard ["agent", "done", "needs you"].contains(row["who"] as? String ?? "") else { return nil }
                let clean = IdeStore.stripTrailingEndTurn(row["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                return clean.isEmpty || clean.hasPrefix("{") ? nil : clean
            }.first
            if let last = rows.last {
                let act = IdeStore.liveActivity(who: last["who"] as? String ?? "", text: last["text"] as? String ?? "", progress: t["progress"] as? String ?? "")
                if !act.isEmpty { liveStatus = act }
            }
            if st == "done" || st == "needs" || st == "idle" || st == "dropped" {
                if customView && rev > 0 { hasCustomView = true; viewRev = rev }
                let out = (t["outcome"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let need = [t["why"] as? String ?? "", t["need"] as? String ?? ""].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: " — ")
                reply = st == "needs" ? (need.isEmpty ? (latestAgent ?? "Waiting on your input in Hive.") : need) : (latestAgent ?? (out.isEmpty ? "Finished." : out))
                return
            }
            if let latestAgent, !latestAgent.isEmpty, viewRev == 0 { reply = latestAgent; resize() }
        }
        if reply.isEmpty && viewRev == 0 { reply = "Still working in Hive — click Open in Hive to follow live." }
    }

    func shareAddon() {
        guard sessionId > 0, !sharing else { return }
        let tid = sessionId, title = prompt
        sharing = true; shareNote = ""
        Task {
            defer { sharing = false }
            guard let r = await IdeStore.shared.api("POST", "/api/tasks/\(tid)/publish-addon", body: ["title": title], timeout: 20) as? [String: Any],
                  let slug = r["slug"] as? String, !slug.isEmpty else { shareNote = "Share failed"; return }
            let redacted = (r["redacted_count"] as? NSNumber)?.intValue ?? 0
            if let bundle = r["bundle"], let txt = safeJSONString(bundle, options: [.prettyPrinted, .sortedKeys]) {
                NSPasteboard.general.clearContents(); NSPasteboard.general.setString(txt, forType: .string)
            }
            IdeStore.shared.refreshState()
            shareNote = redacted > 0 ? "Shared ✓ (\(redacted) PII stripped)" : "Saved to Apps ✓"
            Task { try? await Task.sleep(for: .seconds(4)); if self.sessionId == tid { self.shareNote = "" } }
        }
    }

    func openTask(_ id: Int) {
        hide()
        HiveWebBridge.shared.pushEvent("nav:open", payload: ["taskId": id])
        (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow()
    }
}
