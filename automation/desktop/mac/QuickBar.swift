import AppKit
import ApplicationServices
import Foundation
import ScreenCaptureKit
import SwiftUI
import UniformTypeIdentifiers
import WebKit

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

enum QuickBarAttachments {
    static func directory() throws -> URL {
        let url = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hive/Attachments", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
    static func copy(_ source: URL) throws -> URL {
        let scoped = source.startAccessingSecurityScopedResource(); defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        let resolved = source.standardizedFileURL
        let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appendingPathComponent(resolved.lastPathComponent.isEmpty ? source.lastPathComponent : resolved.lastPathComponent)
        try FileManager.default.copyItem(at: resolved, to: target)
        return target
    }
    static func save(_ data: Data, extension ext: String) throws -> URL {
        let url = try directory().appendingPathComponent("Screenshot-\(UUID().uuidString).\(ext)")
        try data.write(to: url, options: .atomic)
        return url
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
                        if let d = item as? Data { return URL(dataRepresentation: d, relativeTo: nil) ?? String(data: d, encoding: .utf8).flatMap { URL(string: $0.trimmingCharacters(in: .whitespacesAndNewlines)) } }
                        if let s = item as? String { return URL(string: s.trimmingCharacters(in: .whitespacesAndNewlines)) }
                        return nil
                    }()
                    if let url = resolved, url.isFileURL {
                        var isDir: ObjCBool = false
                        if url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue) {
                            DispatchQueue.main.async { attach(url.standardizedFileURL) }; return
                        }
                        if let saved = try? copy(url) { DispatchQueue.main.async { attach(saved) }; return }
                    }
                    DispatchQueue.main.async { failed() }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                handled = true
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    if let data, !data.isEmpty, let saved = try? save(data, extension: type.preferredFilenameExtension ?? "png") {
                        DispatchQueue.main.async { attach(saved) }; return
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

/// Runs the global `fn`/`fn+Shift`/`Esc` CGEventTap on a dedicated `.userInteractive` thread so normal keyboard
/// typing system-wide passes through in <1µs without ever blocking on Hive's SwiftUI/AppKit main runloop.
private final class QuickBarEventTapRunner: @unchecked Sendable {
    private final class TapContext {
        let runner: QuickBarEventTapRunner
        let onFnTap: @Sendable () -> Void
        let onFnShift: @Sendable () -> Void
        let onEscape: @Sendable (TimeInterval) -> Bool
        init(runner: QuickBarEventTapRunner, onFnTap: @escaping @Sendable () -> Void, onFnShift: @escaping @Sendable () -> Void, onEscape: @escaping @Sendable (TimeInterval) -> Bool) {
            self.runner = runner; self.onFnTap = onFnTap; self.onFnShift = onFnShift; self.onEscape = onEscape
        }
    }
    private let lock = NSLock()
    private var _tap: CFMachPort?
    private var _attached = false
    private var fnDown: TimeInterval = 0
    private var fnKeyHeld = false
    private var fnShiftChord = false
    var isAttached: Bool { lock.lock(); let ok = _attached; lock.unlock(); return ok }
    var isEnabled: Bool { lock.lock(); let t = _tap; lock.unlock(); return t.map { CGEvent.tapIsEnabled(tap: $0) } ?? false }
    func start(onFnTap: @escaping @Sendable () -> Void, onFnShift: @escaping @Sendable () -> Void, onEscape: @escaping @Sendable (TimeInterval) -> Bool) -> Bool {
        let sem = DispatchSemaphore(value: 0)
        final class Flag: @unchecked Sendable { var ok = false }
        let res = Flag()
        let thread = Thread { [self] in
            let mask: CGEventMask = (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.keyDown.rawValue)
            let box = TapContext(runner: self, onFnTap: onFnTap, onFnShift: onFnShift, onEscape: onEscape)
            let userInfo = Unmanaged.passRetained(box).toOpaque()
            guard let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask, callback: { _, type, event, info in
                guard let info else { return Unmanaged.passUnretained(event) }
                let ctx = Unmanaged<TapContext>.fromOpaque(info).takeUnretainedValue()
                if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                    ctx.runner.lock.lock(); let t = ctx.runner._tap; ctx.runner.lock.unlock()
                    if let t { CGEvent.tapEnable(tap: t, enable: true) }
                    return Unmanaged.passUnretained(event)
                }
                guard type == .flagsChanged || type == .keyDown else { return Unmanaged.passUnretained(event) }
                let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                if type == .keyDown && keyCode != 53 {
                    ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                    return Unmanaged.passUnretained(event)
                }
                let flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
                if type == .flagsChanged {
                    let fn = keyCode == 63 || keyCode == 179, shift = keyCode == 56 || keyCode == 60
                    if (fn || shift) && flags.intersection([.command, .option, .control]).isEmpty {
                        let st = QuickBar.shouldTriggerFnShift(keyCode: keyCode, flags: flags, fnKeyHeld: ctx.runner.fnKeyHeld)
                        ctx.runner.fnKeyHeld = st.nextFnHeld
                        if st.chordActive { ctx.runner.fnShiftChord = true; ctx.runner.fnDown = 0 }
                        else if ctx.runner.fnShiftChord { ctx.runner.fnShiftChord = false; ctx.onFnShift() }
                        else if fn && flags.contains(.function) { ctx.runner.fnDown = ProcessInfo.processInfo.systemUptime }
                        else {
                            if fn, ctx.runner.fnDown > 0, (ProcessInfo.processInfo.systemUptime - ctx.runner.fnDown) < 1.2 {
                                ctx.runner.fnDown = 0; ctx.onFnTap(); return nil
                            }
                            ctx.runner.fnDown = 0
                        }
                        return Unmanaged.passUnretained(event)
                    }
                    if !flags.contains(.function) { ctx.runner.fnKeyHeld = false }
                    ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                    return Unmanaged.passUnretained(event)
                }
                ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                if flags.intersection([.command, .option, .control]).isEmpty, ctx.onEscape(Double(event.timestamp) / 1e9) { return nil }
                return Unmanaged.passUnretained(event)
            }, userInfo: userInfo) else {
                Unmanaged<TapContext>.fromOpaque(userInfo).release()
                sem.signal(); return
            }
            self.lock.lock(); self._tap = tap; self._attached = true; self.lock.unlock()
            let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, .commonModes)
            CGEvent.tapEnable(tap: tap, enable: true)
            res.ok = true; sem.signal()
            CFRunLoopRun()
        }
        thread.name = "app.hive.mac.eventtap"
        thread.qualityOfService = .userInteractive
        thread.start()
        _ = sem.wait(timeout: .now() + 1.0)
        return res.ok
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

private struct QuickBarInputEditor: NSViewRepresentable {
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

private struct QuickBarWidgetView: NSViewRepresentable {
    let id: Int; let version: Int64; @Binding var loading: Bool; var onEmpty: (() -> Void)? = nil
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading) }
    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = MediaSupport.sharedMediaDataStore
        cfg.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { cfg.preferences.isElementFullscreenEnabled = true }
        cfg.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        cfg.userContentController.add(context.coordinator, name: "hive")
        cfg.userContentController.addUserScript(WKUserScript(source: MediaSupport.mediaScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .page))
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.navigationDelegate = context.coordinator; wv.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { wv.underPageBackgroundColor = NSColor(Ink.bg) }
        return wv
    }
    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.onEmpty = onEmpty
        context.coordinator.show(id, version, in: view)
    }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.cancel(); view.stopLoading(); view.navigationDelegate = nil
        view.configuration.userContentController.removeAllUserScripts()
        view.configuration.userContentController.removeScriptMessageHandler(forName: "hive")
    }
    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", pendingDoc = Data(), docSeq = 0, taskId = 0, fetchTask: Task<Void, Never>?
        private let loading: Binding<Bool>
        var onEmpty: (() -> Void)?
        init(loading: Binding<Bool>) { self.loading = loading }
        func cancel() { shown = ""; fetchTask?.cancel(); fetchTask = nil }
        func show(_ id: Int, _ version: Int64, in view: WKWebView) {
            let key = "\(id).\(version)"; guard key != shown else { return }; shown = key; taskId = id
            fetchTask?.cancel(); loading.wrappedValue = true
            fetchTask = Task { [weak self, weak view] in
                guard let data = await IdeStore.shared.apiData("GET", "/api/tasks/\(id)/view?composer=1"), !Task.isCancelled, let self, let view, self.shown == key else {
                    await MainActor.run { [weak self] in self?.loading.wrappedValue = false; self?.onEmpty?() }; return
                }
                guard !data.isEmpty else { self.loading.wrappedValue = false; self.onEmpty?(); return }
                self.docSeq += 1
                let node = IdeStore.shared.node
                self.pendingDoc = MediaSupport.prepareMediaDoc(data, serverBase: node?.base ?? "", token: node?.token ?? "", appMode: false)
                if let url = URL(string: "hive-view://task/__doc/\(self.docSeq)") { view.load(URLRequest(url: url)) }
            }
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { loading.wrappedValue = false }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { loading.wrappedValue = false }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.name == "hive", let m = message.body as? [String: Any], taskId > 0 else { return }
            let type = (m["type"] as? String) ?? "action", body = (m["body"] as? [String: Any]) ?? m
            Task { _ = await IdeStore.shared.api("POST", "/api/tasks/\(self.taskId)/\(type == "state" ? "state" : "action")", body: body) }
        }
        func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
            guard let url = task.request.url else { task.didFailWithError(URLError(.badURL)); return }
            if url.path.hasPrefix("/__doc/") {
                let d = pendingDoc
                if let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/html; charset=utf-8", "Content-Length": "\(d.count)"]) {
                    task.didReceive(resp); task.didReceive(d); task.didFinish()
                }
                return
            }
            if url.path == "/inter.woff2", let u = Bundle.main.url(forResource: "inter", withExtension: "woff2"), let d = try? Data(contentsOf: u),
               let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "font/woff2", "Content-Length": "\(d.count)"]) {
                task.didReceive(resp); task.didReceive(d); task.didFinish(); return
            }
            if let resp = HTTPURLResponse(url: url, statusCode: 404, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/plain"]) {
                task.didReceive(resp); task.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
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
    private static let legacySavedKeys = ["hive.quickbar.prompt", "hive.quickbar.reply", "hive.quickbar.sessionId", "hive.quickbar.viewRev"]
    private var unseenFinishedAt: Date? = nil
    private init() {}
    static func shouldClearStaleReplyOnOpen(sending: Bool, unseenFinishedAt: Date?, now: Date = Date()) -> Bool {
        if sending { return false }
        if let finished = unseenFinishedAt, now.timeIntervalSince(finished) <= 120 { return false }
        return true
    }
    private func purgeLegacySavedReply() {
        let ud = UserDefaults.standard
        for k in Self.legacySavedKeys { ud.removeObject(forKey: k) }
    }
    private func resetPreviousReply() {
        pollTask?.cancel(); pollTask = nil; unseenFinishedAt = nil
        prompt = ""; reply = ""; liveStatus = ""; tasks = []; sessionId = 0; viewRev = 0; hasCustomView = false; sharing = false; shareNote = ""
    }
    func clearReply() { resetPreviousReply(); resize(animated: true) }

    weak var textField: QuickBarTextView?
    private var panel: EscapePanel?, host: NSHostingView<QuickBarView>?, fnDown: Date?, fnKeyHeld = false, fnShiftChord = false, pollTask: Task<Void, Never>?
    var isPanelVisible: Bool { panel?.isVisible == true }
    var panelWindow: NSWindow? { panel }
    private nonisolated let tapRunner = QuickBarEventTapRunner()
    private var globalMon: Any?, localMon: Any?, outsideLocalMon: Any?, outsideGlobalMon: Any?, axTimer: Timer?

    func start() {
        guard localMon == nil else { return }
        purgeLegacySavedReply()
        let mask: NSEvent.EventTypeMask = [.flagsChanged, .keyDown]
        localMon = NSEvent.addLocalMonitorForEvents(matching: mask) { [weak self] e in
            let (t, k, m, ts) = (e.type, e.keyCode, e.modifierFlags, e.timestamp)
            if t == .keyDown && k != 53 {
                if let self, !self.tapRunner.isAttached {
                    MainActor.assumeIsolated { self.fnDown = nil; self.fnShiftChord = false }
                }
                return e
            }
            let swallow = MainActor.assumeIsolated {
                guard let self else { return false }
                if t == .flagsChanged, self.tapRunner.isAttached { return false }
                return self.handle(type: t, keyCode: k, flags: m, local: true, timestamp: ts)
            }
            return swallow ? nil : e
        }
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        if AXIsProcessTrustedWithOptions(opts) { attachGlobal() } else {
            axTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] t in
                guard AXIsProcessTrusted() else { return }; t.invalidate()
                guard let me = self else { return }; Task { @MainActor in me.attachGlobal() }
            }
        }
    }

    private func attachGlobal() {
        guard !tapRunner.isEnabled, globalMon == nil else { return }
        let started = tapRunner.start(
            onFnTap: { DispatchQueue.main.async { VoiceEngine.shared.toggle(.dictate) } },
            onFnShift: { DispatchQueue.main.async { QuickBar.shared.toggle() } },
            onEscape: { ts in
                final class SwallowBox: @unchecked Sendable { var value = false }
                let box = SwallowBox(), sem = DispatchSemaphore(value: 0)
                DispatchQueue.main.async { box.value = QuickBar.shared.handleEscapeOnly(local: false, timestamp: ts); sem.signal() }
                if sem.wait(timeout: .now() + 0.08) == .timedOut, VoiceEngine.isImmediateEscapeCancelActive {
                    VoiceEngine.abortInFlightFromEventTap(); return true
                }
                return box.value
            }
        )
        if started { return }
        globalMon = NSEvent.addGlobalMonitorForEvents(matching: [.flagsChanged, .keyDown]) { [weak self] e in
            let (t, k, m, ts) = (e.type, e.keyCode, e.modifierFlags, e.timestamp)
            guard t == .flagsChanged || k == 53 else { return }
            guard let me = self else { return }
            Task { @MainActor in _ = me.handle(type: t, keyCode: k, flags: m, local: false, timestamp: ts) }
        }
    }

    nonisolated static func shouldTriggerFnShift(keyCode: UInt16, flags: NSEvent.ModifierFlags, fnKeyHeld: Bool) -> (nextFnHeld: Bool, chordActive: Bool) {
        let isFn = keyCode == 63 || keyCode == 179
        let nextFn = isFn ? flags.contains(.function) : (fnKeyHeld && flags.contains(.function))
        let chord = nextFn && flags.contains(.shift) && flags.intersection([.command, .option, .control]).isEmpty
        return (nextFn, chord)
    }

    func handleEscapeOnly(local: Bool, timestamp: TimeInterval?) -> Bool {
        if OverlayEscapeStack.shared.dismissTopmostOverlay(
            quickBarVisible: panel?.isVisible == true, quickBarWindow: panel,
            dismissQuickBar: { self.hide() }, voiceTarget: VoiceEngine.shared.target,
            includeInAppModals: local || NSApp.isActive, eventTimestamp: timestamp
        ) { return true }
        if VoiceEngine.shared.isActive { return VoiceEngine.shared.handleEscape(includeInAppModals: local || NSApp.isActive, eventTimestamp: timestamp) }
        if panel?.isVisible == true { hide(); return true }
        return false
    }

    private func handle(type: NSEvent.EventType, keyCode: UInt16, flags: NSEvent.ModifierFlags, local: Bool, timestamp: TimeInterval? = nil) -> Bool {
        let fn = keyCode == 63 || keyCode == 179, shift = keyCode == 56 || keyCode == 60
        if type == .flagsChanged, fn || shift, flags.intersection([.command, .option, .control]).isEmpty {
            let st = Self.shouldTriggerFnShift(keyCode: keyCode, flags: flags, fnKeyHeld: fnKeyHeld)
            fnKeyHeld = st.nextFnHeld
            if st.chordActive { fnShiftChord = true; fnDown = nil }
            else if fnShiftChord { fnShiftChord = false; toggle() }
            else if fn && flags.contains(.function) { fnDown = Date() }
            else {
                if fn, let start = fnDown, Date().timeIntervalSince(start) < 1.2 { VoiceEngine.shared.toggle(.dictate); fnDown = nil; return true }
                fnDown = nil
            }
            return false
        }
        if type == .flagsChanged && !flags.contains(.function) { fnKeyHeld = false }
        fnDown = nil; fnShiftChord = false
        if type == .keyDown && VoiceEngine.isCancelKey(keyCode: keyCode, flags: flags) {
            return handleEscapeOnly(local: local, timestamp: timestamp)
        }
        return false
    }

    private func ensurePanel() -> EscapePanel {
        if let p = panel { return p }
        let p = EscapePanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 64), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.isFloatingPanel = true; p.hidesOnDeactivate = false; p.isOpaque = false
        p.backgroundColor = .clear; p.hasShadow = true; p.isMovable = true; p.isMovableByWindowBackground = true
        p.onEscape = { [weak self] in _ = self?.handleEscapeOnly(local: true, timestamp: NSApp.currentEvent?.timestamp) }
        let hv = NSHostingView(rootView: QuickBarView(b: self)); p.contentView = hv
        panel = p; host = hv; return p
    }

    func resize(animated: Bool = false) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let p = self.panel, let hv = self.host else { return }
            hv.layoutSubtreeIfNeeded()
            let sz = Self.panelSize(hasWidget: self.hasWidget, fittingHeight: hv.fittingSize.height)
            let vf = (p.screen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
            let x = min(max(vf.minX + 16, p.frame.midX - sz.width / 2), vf.maxX - sz.width - 16)
            let target = NSRect(x: x, y: max(vf.minY + 16, p.frame.maxY - sz.height), width: sz.width, height: sz.height)
            if animated { NSAnimationContext.runAnimationGroup { $0.duration = 0.22; p.animator().setFrame(target, display: true) } } else { p.setFrame(target, display: true) }
        }
    }

    func toggle() {
        let v = VoiceEngine.shared
        switch Self.resolveFnShift(visible: panel?.isVisible == true, quickBarListening: v.target == .quickBar && v.isListening, anyListening: v.isListening) {
        case .finishAndSubmit: v.finishQuickBarAndSubmit(); return
        case .stopDictation: v.toggle(.dictate); return
        case .hide: hide(); return
        case .openAndListen: break
        }
        let keepPending = !Self.shouldClearStaleReplyOnOpen(sending: sending, unseenFinishedAt: unseenFinishedAt)
        let showingUnseenReply = keepPending && !sending && unseenFinishedAt != nil
        if !keepPending { resetPreviousReply() }
        unseenFinishedAt = nil
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel(); position(panel: p); p.makeKeyAndOrderFront(nil)
        installOutsideClickDismiss()
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in if let self, let f = self.textField { self.panel?.makeFirstResponder(f) } }
        if !showingUnseenReply && !v.isActive { v.toggle(.quickBar) }
    }

    func openFromWakeWord(question: String?) {
        let q = (question ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !sending { resetPreviousReply() }
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel(); position(panel: p); p.makeKeyAndOrderFront(nil)
        installOutsideClickDismiss()
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in if let self, let f = self.textField { self.panel?.makeFirstResponder(f) } }
        if q.isEmpty { if !VoiceEngine.shared.isActive { VoiceEngine.shared.toggle(.quickBar) } }
        else { text = q; send() }
    }

    private func installOutsideClickDismiss() {
        removeOutsideClickDismiss()
        outsideLocalMon = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] ev in
            guard let self, let p = self.panel, p.isVisible else { return ev }
            if ev.window !== p && !(VoiceEngine.shared.target == .quickBar && VoiceEngine.shared.isActive) { self.hide(); return nil }
            return ev
        }
        outsideGlobalMon = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            guard let self, let p = self.panel, p.isVisible else { return }
            if !p.frame.contains(NSEvent.mouseLocation) && !(VoiceEngine.shared.target == .quickBar && VoiceEngine.shared.isActive) {
                Task { @MainActor in self.hide() }
            }
        }
    }

    private func removeOutsideClickDismiss() {
        if let m = outsideLocalMon { NSEvent.removeMonitor(m); outsideLocalMon = nil }
        if let m = outsideGlobalMon { NSEvent.removeMonitor(m); outsideGlobalMon = nil }
    }

    private func position(panel p: EscapePanel) {
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        let vf = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        host?.layoutSubtreeIfNeeded()
        let sz = Self.panelSize(hasWidget: hasWidget, fittingHeight: host?.fittingSize.height ?? 64)
        p.setFrame(NSRect(x: vf.midX - sz.width / 2, y: max(vf.minY + 16, vf.origin.y + vf.height * 0.72 - sz.height), width: sz.width, height: sz.height), display: true)
    }

    func hide() {
        removeOutsideClickDismiss()
        if VoiceEngine.shared.target == .quickBar { VoiceEngine.shared.cancel() }
        panel?.orderOut(nil)
        if !sending && (!reply.isEmpty || hasWidget) && unseenFinishedAt == nil { unseenFinishedAt = Date() }
    }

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

private final class EscapePanel: QuickBarPanel {
    var onEscape: (() -> Void)?
    private var dragDown: NSPoint?, dragOrigin: NSPoint?, dragging = false
    override func cancelOperation(_ sender: Any?) { onEscape?() }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let tv = firstResponder as? QuickBarTextView, tv.handleUndoRedoKey(event) { return true }
        return super.performKeyEquivalent(with: event)
    }
    override func keyDown(with event: NSEvent) {
        if VoiceEngine.isCancelKey(keyCode: event.keyCode, flags: event.modifierFlags) { onEscape?(); return }
        super.keyDown(with: event)
    }
    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown:
            var cur = contentView?.hitTest(event.locationInWindow), inInteractive = false
            while let v = cur { if v is NSTextView || v is NSTextField || v is WKWebView { inInteractive = true; break }; cur = v.superview }
            dragDown = inInteractive ? nil : NSEvent.mouseLocation; dragOrigin = frame.origin; dragging = false
            super.sendEvent(event)
        case .leftMouseDragged:
            if let d = dragDown, let o = dragOrigin {
                let c = NSEvent.mouseLocation, dx = c.x - d.x, dy = c.y - d.y
                if dragging || hypot(dx, dy) >= 4 { dragging = true; setFrameOrigin(NSPoint(x: o.x + dx, y: o.y + dy)); return }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let was = dragging; dragDown = nil; dragOrigin = nil; dragging = false
            if was {
                if let c = NSEvent.mouseEvent(with: .leftMouseUp, location: NSPoint(x: -1000, y: -1000), modifierFlags: event.modifierFlags, timestamp: event.timestamp, windowNumber: windowNumber, context: nil, eventNumber: event.eventNumber, clickCount: 1, pressure: 0) { super.sendEvent(c) }
                return
            }
            super.sendEvent(event)
        default: super.sendEvent(event)
        }
    }
}

struct QuickBarView: View {
    @ObservedObject var b: QuickBar
    @ObservedObject private var store = IdeStore.shared
    @ObservedObject private var wake = MacWakeWordListener.shared
    @State private var widgetLoading = false
    @State private var imeMarked = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Logo(size: 24)
                QuickBarInputEditor(
                    text: $b.text,
                    onEscape: { _ = b.handleEscapeOnly(local: true, timestamp: NSApp.currentEvent?.timestamp) },
                    onUserEdit: {
                        if VoiceEngine.shared.target == .quickBar, VoiceEngine.shared.isListening || VoiceEngine.shared.phase == .starting {
                            VoiceEngine.shared.cancel()
                        }
                    },
                    onBind: { b.textField = $0 },
                    onMarkedChange: { imeMarked = $0 },
                    submit: { b.send($0) },
                    attach: { b.queueInlineAttachment($0) }
                )
                .frame(height: 28)
                .overlay(alignment: .topLeading) {
                    if b.text.isEmpty && !imeMarked {
                        Text("Ask Hive anything…").font(inter(15.5)).foregroundStyle(Ink.faint).padding(.leading, 5).padding(.top, 2).allowsHitTesting(false)
                    }
                }
                IconButton(icon: "camera", help: "Take Screenshot", on: b.hasInlineAttachment) { b.captureScreen() }
                IconButton(icon: "waveform", help: wake.enabled ? "Wake word “Hive”: On (click to turn off)" : "Wake word “Hive”: Off (click to enable hands-free)", on: wake.enabled) { wake.setEnabled(!wake.enabled) }
                VoiceMic(target: .quickBar)
                if b.sending {
                    Spinner().padding(.horizontal, 6)
                } else {
                    let canSend = !b.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !b.pendingAttachments.isEmpty
                    Button { _ = b.send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 12, weight: .bold)).foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .frame(width: 28, height: 28).background(canSend ? Ink.honey : Ink.on, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(!canSend).help("Send to Hive (↩)")
                }
                Button { b.hide() } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            }.padding(.horizontal, 16).padding(.vertical, b.hasWidget ? 12 : 14)
            .onDrop(of: [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item], isTargeted: nil) { providers in
                QuickBarAttachments.attachFromItemProviders(providers, attach: { b.queueInlineAttachment($0) }, failed: { b.reply = "Couldn’t read dropped file." })
            }
            if !b.pendingAttachments.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 6) {
                        ForEach(b.pendingAttachments) { item in
                            HStack(spacing: 5) {
                                Image(systemName: "paperclip").font(.system(size: 10.5, weight: .medium)).foregroundStyle(Ink.honey)
                                Text(item.url.lastPathComponent).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                                Button { b.removeAttachment(item.id) } label: {
                                    Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.muted)
                                }.buttonStyle(HandPlain()).help("Remove attachment")
                            }
                            .padding(.horizontal, 8).padding(.vertical, 4)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 7))
                        }
                    }.padding(.horizontal, 16).padding(.bottom, 10)
                }.scrollIndicators(.never)
            }
            VoiceStatus(target: .quickBar)
            if b.hasWidget {
                Hair()
                HStack(spacing: 8) {
                    if b.sending || widgetLoading { Spinner() }
                    Text(b.prompt.isEmpty ? "Interactive Widget" : b.prompt).font(inter(12, .medium)).foregroundStyle(Ink.muted).lineLimit(1)
                    Spacer(minLength: 4)
                    if !b.shareNote.isEmpty {
                        let fail = b.shareNote.contains("fail")
                        Text(b.shareNote).font(inter(11, .medium)).foregroundStyle(fail ? Ink.alert : Ink.good)
                            .padding(.horizontal, 8).padding(.vertical, 3).background(fail ? Ink.alertBg : Ink.goodBg, in: Capsule()).lineLimit(1)
                    } else {
                        Button { b.shareAddon() } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "square.and.arrow.up").font(.system(size: 10, weight: .semibold))
                                Text(b.sharing ? "Sharing…" : "Share Add-on").font(inter(11.5, .medium))
                            }.foregroundStyle(Ink.text).padding(.horizontal, 9).padding(.vertical, 4)
                                .background(Ink.hover, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong))
                        }.buttonStyle(HandPlain()).disabled(b.sharing).help("Strip PII & publish reusable Add-on")
                    }
                    Button { b.openTask(b.sessionId) } label: {
                        Text("Open in Hive ↗").font(inter(11.5, .semibold)).foregroundStyle(Ink.onHoney)
                            .padding(.horizontal, 10).padding(.vertical, 4).background(Ink.honey, in: Capsule())
                    }.buttonStyle(HandPlain())
                    Button("Clear") { b.clearReply() }.font(inter(11.5, .medium)).foregroundStyle(Ink.faint).buttonStyle(HandPlain())
                }.padding(.horizontal, 14).padding(.vertical, 8)
                Hair()
                QuickBarWidgetView(id: b.sessionId, version: b.viewRev, loading: $widgetLoading, onEmpty: { b.handleEmptyWidget() })
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Ink.bg)
            } else if b.sending || !b.reply.isEmpty || !b.tasks.isEmpty || b.sessionId > 0 {
                Hair()
                ViewThatFits(in: .vertical) {
                    answerBody.fixedSize(horizontal: false, vertical: true)
                    ScrollView { answerBody }.frame(height: 300).scrollIndicators(.never)
                }
            }
        }
        .frame(width: b.hasWidget ? 560 : 600, height: b.hasWidget ? 480 : nil)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Ink.strong))
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark)
        .onChange(of: b.reply) { _, _ in b.resize() }
        .onChange(of: b.viewRev) { _, _ in b.resize(animated: true) }
        .onChange(of: b.hasCustomView) { _, _ in b.resize(animated: true) }
        .onChange(of: store.tasks.first(where: { $0.id == b.sessionId })?.viewRev) { _, rev in
            if let rev, rev > b.viewRev, b.hasCustomView { b.viewRev = rev }
        }
        .onChange(of: b.tasks.count) { _, _ in b.resize() }
        .onChange(of: b.sending) { _, _ in b.resize() }
    }

    private var answerBody: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !b.prompt.isEmpty { Text("“\(b.prompt)”").font(inter(12.5)).foregroundStyle(Ink.faint).lineLimit(2) }
            if b.sending {
                HStack(spacing: 8) {
                    Spinner(); Text(b.liveStatus.isEmpty ? "Working in Hive…" : b.liveStatus).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(1)
                    Spacer()
                    if b.sessionId > 0 { Button("Open in Hive ↗") { b.openTask(b.sessionId) }.font(inter(12, .semibold)).foregroundStyle(Ink.honey).buttonStyle(HandPlain()) }
                }
            }
            if !b.reply.isEmpty { Text(QuickBar.inlineMarkdown(b.reply)).font(inter(14)).lineSpacing(3).textSelection(.enabled).tint(Ink.link) }
            if !b.sending && (b.sessionId > 0 || !b.reply.isEmpty) {
                HStack(spacing: 8) {
                    if b.sessionId > 0 {
                        Button { b.openTask(b.sessionId) } label: {
                            Text("Open in Hive ↗").font(inter(12, .semibold)).foregroundStyle(Ink.onHoney)
                                .padding(.horizontal, 11).padding(.vertical, 6).background(Ink.honey, in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Button("Clear") { b.clearReply() }.font(inter(12, .medium)).foregroundStyle(Ink.faint).buttonStyle(HandPlain())
                    Spacer()
                }.padding(.top, 2)
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
    }
}
