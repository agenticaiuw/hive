import AppKit
import ApplicationServices
import Foundation
import ScreenCaptureKit
import SwiftUI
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

struct QuickTextField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let onBind: (NSTextField) -> Void
    let onSubmit: () -> Void
    let onEscape: () -> Void

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: QuickTextField
        init(_ p: QuickTextField) { parent = p }
        func controlTextDidChange(_ n: Notification) {
            if let f = n.object as? NSTextField {
                if f.stringValue != parent.text, VoiceEngine.shared.target == .quickBar, VoiceEngine.shared.isListening || VoiceEngine.shared.phase == .starting { VoiceEngine.shared.cancel() }
                parent.text = f.stringValue
            }
        }
        func controlTextDidBeginEditing(_ n: Notification) {
            if let tv = n.userInfo?["NSFieldEditor"] as? NSTextView {
                tv.insertionPointColor = NSColor(srgbRed: 0.941, green: 0.706, blue: 0.227, alpha: 1)
            }
        }
        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            if sel == #selector(NSResponder.insertNewline(_:)) { parent.onSubmit(); return true }
            if sel == #selector(NSResponder.cancelOperation(_:)) { parent.onEscape(); return true }
            return false
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSTextField {
        let f = NSTextField()
        f.isBordered = false; f.drawsBackground = false; f.focusRingType = .none
        f.font = NSFont(name: "Inter", size: 16) ?? .systemFont(ofSize: 16)
        f.textColor = NSColor(srgbRed: 0.965, green: 0.945, blue: 0.902, alpha: 1)
        f.usesSingleLineMode = true; f.lineBreakMode = .byTruncatingHead; f.cell?.isScrollable = true
        f.placeholderAttributedString = NSAttributedString(string: placeholder, attributes: [.foregroundColor: NSColor(srgbRed: 0.541, green: 0.510, blue: 0.467, alpha: 1), .font: f.font ?? .systemFont(ofSize: 16)])
        f.delegate = context.coordinator; onBind(f); return f
    }
    func updateNSView(_ f: NSTextField, context: Context) {
        context.coordinator.parent = self
        if f.placeholderString != placeholder { f.placeholderString = placeholder }
        if f.stringValue != text { f.stringValue = text }
        onBind(f)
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
    @Published var sending = false
    @Published var sharing = false
    @Published var shareNote = ""
    @Published var liveStatus = ""
    @Published var frontApp = ""
    @Published var screenshot: Data? = nil
    @Published var screenshotThumb: NSImage? = nil
    @Published var capturing = false
    var hasWidget: Bool { sessionId > 0 && viewRev > 0 }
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
    private static let savedPromptKey = "hive.quickbar.prompt", savedReplyKey = "hive.quickbar.reply", savedSessionKey = "hive.quickbar.sessionId", savedViewRevKey = "hive.quickbar.viewRev"
    private init() { restoreSavedReply() }
    private func persistReply() {
        let ud = UserDefaults.standard
        if reply.isEmpty && sessionId == 0 && viewRev == 0 {
            for k in [Self.savedPromptKey, Self.savedReplyKey, Self.savedSessionKey, Self.savedViewRevKey] { ud.removeObject(forKey: k) }
        } else {
            ud.set(prompt, forKey: Self.savedPromptKey); ud.set(reply, forKey: Self.savedReplyKey); ud.set(sessionId, forKey: Self.savedSessionKey); ud.set(Int(viewRev), forKey: Self.savedViewRevKey)
        }
    }
    private func restoreSavedReply() {
        guard !sending, reply.isEmpty, tasks.isEmpty, viewRev == 0 else { return }
        let ud = UserDefaults.standard, savedReply = ud.string(forKey: Self.savedReplyKey) ?? "", sid = ud.integer(forKey: Self.savedSessionKey), vrev = Int64(ud.integer(forKey: Self.savedViewRevKey))
        guard !savedReply.isEmpty || sid > 0 else { return }
        prompt = ud.string(forKey: Self.savedPromptKey) ?? ""; reply = savedReply; sessionId = sid; viewRev = vrev
    }
    func clearReply() { pollTask?.cancel(); pollTask = nil; prompt = ""; reply = ""; liveStatus = ""; tasks = []; sessionId = 0; viewRev = 0; sharing = false; shareNote = ""; persistReply(); resize(animated: true) }

    weak var textField: NSTextField?
    private var panel: EscapePanel?, host: NSHostingView<QuickBarView>?, fnDown: Date?, fnShiftChord = false, pollTask: Task<Void, Never>?
    private var globalMon: Any?, localMon: Any?, eventTap: CFMachPort?, eventTapSource: CFRunLoopSource?, axTimer: Timer?

    func start() {
        guard localMon == nil else { return }
        let mask: NSEvent.EventTypeMask = [.flagsChanged, .keyDown]
        localMon = NSEvent.addLocalMonitorForEvents(matching: mask) { [weak self] e in
            let (t, k, m) = (e.type, e.keyCode, e.modifierFlags)
            let swallow = MainActor.assumeIsolated {
                guard let self else { return false }
                if t == .flagsChanged, let tap = self.eventTap, CGEvent.tapIsEnabled(tap: tap) { return false }
                return self.handle(type: t, keyCode: k, flags: m, local: true)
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
        guard eventTap == nil, globalMon == nil else { return }
        let mask: CGEventMask = (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.keyDown.rawValue)
        if let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask, callback: { _, type, event, _ in
            MainActor.assumeIsolated {
                if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                    if let t = QuickBar.shared.eventTap { CGEvent.tapEnable(tap: t, enable: true) }
                    return Unmanaged.passUnretained(event)
                }
                guard type == .flagsChanged || type == .keyDown else { return Unmanaged.passUnretained(event) }
                let evType: NSEvent.EventType = type == .flagsChanged ? .flagsChanged : .keyDown
                let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                let flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
                // Swallow bare fn tap release & active Esc so macOS never plays chimes or leaks Esc behind overlays.
                if QuickBar.shared.handle(type: evType, keyCode: keyCode, flags: flags, local: false) { return nil }
                return Unmanaged.passUnretained(event)
            }
        }, userInfo: nil) {
            let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes); CGEvent.tapEnable(tap: tap, enable: true)
            eventTap = tap; eventTapSource = source; return
        }
        globalMon = NSEvent.addGlobalMonitorForEvents(matching: [.flagsChanged, .keyDown]) { [weak self] e in
            let (t, k, m) = (e.type, e.keyCode, e.modifierFlags)
            guard let me = self else { return }
            Task { @MainActor in _ = me.handle(type: t, keyCode: k, flags: m, local: false) }
        }
    }

    private func handle(type: NSEvent.EventType, keyCode: UInt16, flags: NSEvent.ModifierFlags, local: Bool) -> Bool {
        let fn = keyCode == 63 || keyCode == 179, shift = keyCode == 56 || keyCode == 60
        if type == .flagsChanged, fn || shift, flags.intersection([.command, .option, .control]).isEmpty {
            if flags.contains([.function, .shift]) { fnShiftChord = true; fnDown = nil }
            else if fnShiftChord { fnShiftChord = false; toggle() }
            else if fn && flags.contains(.function) { fnDown = Date() }
            else {
                // Bare fn tap always toggles/stops dictation and NEVER hides QuickBar.
                if fn, let start = fnDown, Date().timeIntervalSince(start) < 1.2 { VoiceEngine.shared.toggle(.superwhisper); fnDown = nil; return true }
                fnDown = nil
            }
            return false
        }
        fnDown = nil; fnShiftChord = false
        if type == .keyDown && VoiceEngine.isCancelKey(keyCode: keyCode, flags: flags) {
            if VoiceEngine.shared.isActive { return VoiceEngine.shared.handleEscape() }
            if panel?.isVisible == true { hide(); return true }
        }
        return false
    }

    private func ensurePanel() -> EscapePanel {
        if let p = panel { return p }
        let p = EscapePanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 64), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.isFloatingPanel = true; p.hidesOnDeactivate = false; p.isOpaque = false
        p.backgroundColor = .clear; p.hasShadow = true; p.isMovable = true; p.isMovableByWindowBackground = true
        p.onEscape = { [weak self] in self?.hide() }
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
        case .stopDictation: v.toggle(.superwhisper); return
        case .hide: hide(); return
        case .openAndListen: break
        }
        restoreSavedReply()
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel(); position(panel: p); p.makeKeyAndOrderFront(nil)
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in if let self, let f = self.textField { self.panel?.makeFirstResponder(f) } }
        if !v.isActive { v.toggle(.quickBar) }
    }

    private func position(panel p: EscapePanel) {
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        let vf = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        host?.layoutSubtreeIfNeeded()
        let sz = Self.panelSize(hasWidget: hasWidget, fittingHeight: host?.fittingSize.height ?? 64)
        p.setFrame(NSRect(x: vf.midX - sz.width / 2, y: max(vf.minY + 16, vf.origin.y + vf.height * 0.72 - sz.height), width: sz.width, height: sz.height), display: true)
    }

    private func surfaceAnswerIfHidden() {
        guard panel?.isVisible != true, (!reply.isEmpty || !tasks.isEmpty || hasWidget) else { return }
        let p = ensurePanel(); position(panel: p); p.orderFrontRegardless(); resize(animated: hasWidget)
    }

    func hide() {
        if VoiceEngine.shared.target == .quickBar { VoiceEngine.shared.cancel() }
        panel?.orderOut(nil)
    }
    func clearScreenshot() { screenshot = nil; screenshotThumb = nil; resize() }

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
                  let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else { reply = "Couldn’t capture screen."; return }
            screenshot = png; screenshotThumb = NSImage(data: png)
        }
    }

    func send() {
        let q = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (!q.isEmpty || screenshot != nil), !sending else { return }
        let png = screenshot, label = q.isEmpty ? "Screenshot" : q
        pollTask?.cancel(); pollTask = nil
        text = ""; screenshot = nil; screenshotThumb = nil; prompt = label; reply = ""; liveStatus = ""; tasks = []; sessionId = 0; viewRev = 0; sharing = false; shareNote = ""; sending = true; resize()
        pollTask = Task {
            var body = q.isEmpty ? "Look at this screenshot." : q
            if let png {
                let uploaded = await IdeStore.shared.api("POST", "/api/files?node=quickbar&name=screenshot.png", body: ["data": png.base64EncodedString()], timeout: 120) as? [String: Any]
                guard let path = uploaded?["path"] as? String, !path.isEmpty else {
                    reply = "Screenshot upload failed. Try again."; screenshot = png; screenshotThumb = NSImage(data: png)
                    if text.isEmpty { text = q }; sending = false; resize(); return
                }
                body += "\n\nAttachment: \(path)"
            }
            let started = await IdeStore.shared.startQuickBarSession(body, frontApp: frontApp)
            guard started.id > 0 else { reply = started.error ?? "Can’t reach Hive."; sending = false; persistReply(); resize(); return }
            sessionId = started.id; tasks = [QuickTask(id: started.id, title: started.title, status: "working")]; persistReply(); resize()
            await pollSession(started.id)
        }
    }

    private func pollSession(_ tid: Int) async {
        defer { sending = false; liveStatus = ""; persistReply(); resize(animated: hasWidget); surfaceAnswerIfHidden(); IdeStore.shared.refreshState() }
        for _ in 0..<180 {
            if Task.isCancelled { return }
            try? await Task.sleep(for: .milliseconds(900))
            if Task.isCancelled { return }
            guard let r = await IdeStore.shared.api("GET", "/api/tasks/\(tid)?session=1", timeout: 15) as? [String: Any],
                  let t = r["task"] as? [String: Any] else { continue }
            let st = t["status"] as? String ?? "working", title = (t["session_title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (t["title"] as? String ?? prompt)
            let rev = (t["view_rev"] as? NSNumber)?.int64Value ?? 0, rows = r["log"] as? [[String: Any]] ?? []
            tasks = [QuickTask(id: tid, title: title, status: st)]
            if rev > 0 && rev != viewRev {
                let grew = viewRev == 0; viewRev = rev; persistReply(); resize(animated: grew); surfaceAnswerIfHidden()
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
                if rev > 0 { viewRev = rev }
                let out = (t["outcome"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let need = [t["why"] as? String ?? "", t["need"] as? String ?? ""].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: " — ")
                reply = st == "needs" ? (need.isEmpty ? (latestAgent ?? "Needs your input in Hive.") : need) : (latestAgent ?? (out.isEmpty ? "Finished." : out))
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
            if let bundle = r["bundle"], let data = try? JSONSerialization.data(withJSONObject: bundle, options: [.prettyPrinted, .sortedKeys]),
               let txt = String(data: data, encoding: .utf8) {
                NSPasteboard.general.clearContents(); NSPasteboard.general.setString(txt, forType: .string)
            }
            IdeStore.shared.refreshState()
            shareNote = redacted > 0 ? "Shared ✓ · \(redacted) PII stripped" : "Saved to Add-ons ✓"
            Task { try? await Task.sleep(for: .seconds(4)); if self.sessionId == tid { self.shareNote = "" } }
        }
    }

    func openTask(_ id: Int) { hide(); IdeStore.shared.open(task: id); (NSApp.delegate as? AppDelegate)?.showDesktopWindow() }
}

private final class EscapePanel: QuickBarPanel {
    var onEscape: (() -> Void)?
    private var dragDown: NSPoint?, dragOrigin: NSPoint?, dragging = false
    override func cancelOperation(_ sender: Any?) { onEscape?() }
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
    @State private var widgetLoading = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Logo(size: 24)
                QuickTextField(text: $b.text, placeholder: "Ask Hive anything…", onBind: { b.textField = $0 }, onSubmit: { b.send() }, onEscape: { b.hide() })
                    .frame(height: 24)
                IconButton(icon: "camera", help: "Take Screenshot", on: b.screenshot != nil) { b.captureScreen() }
                VoiceMic(target: .quickBar)
                if b.sending {
                    Spinner().padding(.horizontal, 6)
                } else {
                    let canSend = !b.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || b.screenshot != nil
                    Button { b.send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 12, weight: .bold)).foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .frame(width: 28, height: 28).background(canSend ? Ink.honey : Ink.on, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(!canSend).help("Send to Hive (↩)")
                }
                Button { b.hide() } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            }.padding(.horizontal, 16).padding(.vertical, b.hasWidget ? 12 : 16)

            if let thumb = b.screenshotThumb {
                HStack(spacing: 8) {
                    Image(nsImage: thumb).resizable().aspectRatio(contentMode: .fill).frame(width: 44, height: 28)
                        .clipShape(RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                    Text("Full-screen screenshot attached").font(inter(12, .medium)).foregroundStyle(Ink.muted)
                    Spacer()
                    Button { b.clearScreenshot() } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.faint).frame(width: 22, height: 22).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).help("Remove screenshot")
                }.padding(.horizontal, 10).padding(.vertical, 6).background(Ink.hover, in: RoundedRectangle(cornerRadius: 10)).padding(.horizontal, 16).padding(.bottom, 10)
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
                TaskDashboard(id: b.sessionId, version: b.viewRev, loading: $widgetLoading)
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
        .onChange(of: store.tasks.first(where: { $0.id == b.sessionId })?.viewRev) { _, rev in if let rev, rev > b.viewRev { b.viewRev = rev } }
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
            if !b.reply.isEmpty { Text(Prose.inline(b.reply)).font(inter(14)).lineSpacing(3).textSelection(.enabled).tint(Ink.link) }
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
