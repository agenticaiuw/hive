import AppKit
import ApplicationServices
import Foundation
import ScreenCaptureKit
import SwiftUI
// MARK: - Floating Quick Bar (`fn+Shift` chord; `fn` tap dictates anywhere)
extension IdeStore {
    func ask(_ text: String, context: [String: Any]) async -> (reply: String, tasks: [QuickTask]) {
        let ctx = context.merging(["provider": provider, "effort": effort, "model": model, "mode": mode]) { a, _ in a }
        let body: [String: Any] = ["text": text, "node": "mac", "context": ctx]
        defer { refreshState(); refreshChat() }
        guard let r = await api("POST", "/api/requests?wait=1", body: body, timeout: 430) as? [String: Any] else {
            return (statusNote.isEmpty ? "Can’t reach Hive." : statusNote, [])
        }
        let reply = (r["reply"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let tasks = (r["tasks"] as? [[String: Any]] ?? []).map {
            QuickTask(id: $0["id"] as? Int ?? 0, title: $0["title"] as? String ?? "", status: $0["status"] as? String ?? "")
        }
        return (reply.isEmpty && tasks.isEmpty ? "Sent to Hive." : reply, tasks)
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
            if let f = n.object as? NSTextField { parent.text = f.stringValue }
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
        f.placeholderAttributedString = NSAttributedString(
            string: placeholder,
            attributes: [.foregroundColor: NSColor(srgbRed: 0.541, green: 0.510, blue: 0.467, alpha: 1),
                         .font: f.font ?? .systemFont(ofSize: 16)]
        )
        f.delegate = context.coordinator
        onBind(f)
        return f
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
    @Published var sending = false
    @Published var continuing = false
    @Published var frontApp = ""
    @Published var screenshot: Data? = nil
    @Published var screenshotThumb: NSImage? = nil
    @Published var capturing = false

    private static let savedPromptKey = "hive.quickbar.prompt"
    private static let savedReplyKey = "hive.quickbar.reply"

    private init() { restoreSavedReply() }

    private func persistReply() {
        let ud = UserDefaults.standard
        if reply.isEmpty {
            ud.removeObject(forKey: Self.savedPromptKey); ud.removeObject(forKey: Self.savedReplyKey)
        } else {
            ud.set(prompt, forKey: Self.savedPromptKey); ud.set(reply, forKey: Self.savedReplyKey)
        }
    }

    private func restoreSavedReply() {
        guard !sending, reply.isEmpty, tasks.isEmpty else { return }
        let savedReply = UserDefaults.standard.string(forKey: Self.savedReplyKey) ?? ""
        guard !savedReply.isEmpty else { return }
        prompt = UserDefaults.standard.string(forKey: Self.savedPromptKey) ?? ""
        reply = savedReply
    }

    func clearReply() {
        prompt = ""; reply = ""; tasks = []
        persistReply(); resize()
    }

    weak var textField: NSTextField?
    private var panel: QuickBarPanel?
    private var host: NSHostingView<QuickBarView>?
    private var fnDown: Date?
    private var fnShiftChord = false
    private var globalMon: Any?
    private var localMon: Any?
    private var eventTap: CFMachPort?
    private var eventTapSource: CFRunLoopSource?
    private var axTimer: Timer?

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
        if AXIsProcessTrustedWithOptions(opts) {
            attachGlobal()
        } else {
            axTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] t in
                guard AXIsProcessTrusted() else { return }
                t.invalidate()
                guard let me = self else { return }
                Task { @MainActor in me.attachGlobal() }
            }
        }
    }

    private func attachGlobal() {
        guard eventTap == nil, globalMon == nil else { return }
        let mask: CGEventMask = (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.keyDown.rawValue)
        if let tap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: mask,
            callback: { _, type, event, _ in
                MainActor.assumeIsolated {
                    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                        if let t = QuickBar.shared.eventTap { CGEvent.tapEnable(tap: t, enable: true) }
                        return Unmanaged.passUnretained(event)
                    }
                    guard type == .flagsChanged || type == .keyDown else { return Unmanaged.passUnretained(event) }
                    let evType: NSEvent.EventType = type == .flagsChanged ? .flagsChanged : .keyDown
                    let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                    let flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
                    // Swallow bare fn tap release so macOS (AppleFnUsageType = 3) never plays the Dictation chime.
                    if QuickBar.shared.handle(type: evType, keyCode: keyCode, flags: flags, local: false) { return nil }
                    return Unmanaged.passUnretained(event)
                }
            },
            userInfo: nil
        ) {
            let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            CGEvent.tapEnable(tap: tap, enable: true)
            eventTap = tap
            eventTapSource = source
            return
        }
        globalMon = NSEvent.addGlobalMonitorForEvents(matching: [.flagsChanged, .keyDown]) { [weak self] e in
            let (t, k, m) = (e.type, e.keyCode, e.modifierFlags)
            guard let me = self else { return }
            Task { @MainActor in _ = me.handle(type: t, keyCode: k, flags: m, local: false) }
        }
    }

    private func handle(type: NSEvent.EventType, keyCode: UInt16, flags: NSEvent.ModifierFlags, local: Bool) -> Bool {
        let fn = keyCode == 63 || keyCode == 179
        let shift = keyCode == 56 || keyCode == 60
        if type == .flagsChanged, fn || shift, flags.intersection([.command, .option, .control]).isEmpty {
            if flags.contains([.function, .shift]) {
                fnShiftChord = true
                fnDown = nil
            } else if fnShiftChord {
                // Fire on the first release, in either order. Always pass modifier events through.
                fnShiftChord = false
                toggle()
            } else if fn && flags.contains(.function) {
                fnDown = Date()
            } else {
                if fn, let start = fnDown, Date().timeIntervalSince(start) < 1.2 {
                    VoiceEngine.shared.toggle(.superwhisper)
                    fnDown = nil
                    return true
                }
                fnDown = nil
            }
            return false
        }
        fnDown = nil
        fnShiftChord = false
        if local && type == .keyDown && keyCode == 53 && panel?.isVisible == true && panel?.isKeyWindow == true {
            hide(); return true
        }
        return false
    }

    private func ensurePanel() -> QuickBarPanel {
        if let p = panel { return p }
        let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 64), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.isFloatingPanel = true; p.hidesOnDeactivate = false; p.isOpaque = false
        p.backgroundColor = .clear; p.hasShadow = true; p.isMovableByWindowBackground = true
        let hv = NSHostingView(rootView: QuickBarView(b: self))
        p.contentView = hv
        panel = p; host = hv
        return p
    }

    func resize() {
        DispatchQueue.main.async { [weak self] in
            guard let self, let p = self.panel, let hv = self.host else { return }
            hv.layoutSubtreeIfNeeded()
            let top = p.frame.maxY, x = p.frame.origin.x
            let h = min(max(hv.fittingSize.height, 64), 420)
            p.setFrame(NSRect(x: x, y: top - h, width: 600, height: h), display: true)
        }
    }

    func toggle() {
        if panel?.isVisible == true { hide(); return }
        restoreSavedReply()
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel()
        position(panel: p)
        p.makeKeyAndOrderFront(nil)
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in
            if let self, let f = self.textField { self.panel?.makeFirstResponder(f) }
        }
    }

    private func position(panel p: QuickBarPanel) {
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        let vf = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        host?.layoutSubtreeIfNeeded()
        let h = min(max(host?.fittingSize.height ?? 64, 64), 420)
        p.setFrame(NSRect(x: vf.midX - 300, y: vf.origin.y + vf.height * 0.72 - h, width: 600, height: h), display: true)
    }

    private func surfaceAnswerIfHidden() {
        guard panel?.isVisible != true, (!reply.isEmpty || !tasks.isEmpty) else { return }
        let p = ensurePanel(); position(panel: p); p.orderFrontRegardless(); resize()
    }

    func hide() {
        if VoiceEngine.shared.target == .quickBar { VoiceEngine.shared.cancel() }
        panel?.orderOut(nil)
    }

    func clearScreenshot() {
        screenshot = nil
        screenshotThumb = nil
        resize()
    }

    func captureScreen() {
        guard !capturing else { return }
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess()
            reply = "Allow Screen Recording for Hive in System Settings, then click Screenshot again."
            resize()
            return
        }
        capturing = true
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        panel?.orderOut(nil)
        Task {
            defer {
                capturing = false
                panel?.makeKeyAndOrderFront(nil)
                if let f = textField { panel?.makeFirstResponder(f) }
                resize()
            }
            try? await Task.sleep(for: .milliseconds(70))
            guard let id = screen?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
                  let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
                  let display = content.displays.first(where: { $0.displayID == id }) else {
                reply = "Couldn’t capture screen."
                return
            }
            let filter = SCContentFilter(display: display, excludingWindows: [])
            let config = SCStreamConfiguration()
            let scale = screen?.backingScaleFactor ?? 2
            config.width = Int(ceil(display.frame.width * scale))
            config.height = Int(ceil(display.frame.height * scale))
            config.showsCursor = false
            guard let cg = try? await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config),
                  let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else {
                reply = "Couldn’t capture screen."
                return
            }
            screenshot = png
            screenshotThumb = NSImage(data: png)
        }
    }

    func send() {
        let q = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (!q.isEmpty || screenshot != nil), !sending else { return }
        let png = screenshot
        let label = q.isEmpty ? "Screenshot" : q
        text = ""; screenshot = nil; screenshotThumb = nil; prompt = label; reply = ""; tasks = []; sending = true; resize()
        Task {
            var body = q.isEmpty ? "Look at this screenshot." : q
            var ctx: [String: Any] = ["app": frontApp]
            if let png {
                let uploaded = await IdeStore.shared.api("POST", "/api/files?node=mac&name=screenshot.png", body: ["data": png.base64EncodedString()], timeout: 120) as? [String: Any]
                guard let path = uploaded?["path"] as? String, !path.isEmpty else {
                    reply = "Screenshot upload failed. Try again."
                    screenshot = png; screenshotThumb = NSImage(data: png)
                    if text.isEmpty { text = q }
                    sending = false; resize()
                    return
                }
                body += "\n\nAttachment: \(path)"
                ctx["screenshot"] = path
            }
            (reply, tasks) = await IdeStore.shared.ask(body, context: ctx)
            sending = false; persistReply(); resize(); surfaceAnswerIfHidden()
        }
    }

    func continueInHive() {
        guard !continuing else { return }
        let p = prompt.trimmingCharacters(in: .whitespacesAndNewlines), r = reply.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !p.isEmpty || !r.isEmpty else { return }
        continuing = true
        Task {
            defer { continuing = false }
            let store = IdeStore.shared
            let reqEff = store.effort == "default" ? "" : store.effort
            let fullPrompt = r.isEmpty ? p : "\(p)\n\nInitial Hive reply:\n\(r)\n\nContinue this work directly as an agent session."
            let body: [String: Any] = ["prompt": fullPrompt, "folder": "", "project": "", "provider": store.provider, "model": store.model, "effort": reqEff, "node": "mac", "nodes": ["vm"]]
            if let created = await store.api("POST", "/api/sessions", body: body, timeout: 30) as? [String: Any],
               let id = created["id"] as? Int, id > 0 {
                clearReply(); openTask(id); store.refreshState()
            } else {
                store.flash("Couldn’t start agent session from Quick Bar.")
            }
        }
    }

    func openTask(_ id: Int) {
        hide(); IdeStore.shared.open(task: id)
        (NSApp.delegate as? AppDelegate)?.showDesktopWindow()
    }
}

struct QuickBarView: View {
    @ObservedObject var b: QuickBar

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
                    let blank = b.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    let canSend = !blank || b.screenshot != nil
                    Button { b.send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 12, weight: .bold)).foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .frame(width: 28, height: 28).background(canSend ? Ink.honey : Ink.on, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(!canSend).help("Send to Hive (↩)")
                }
                Button { b.hide() } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            }.padding(.horizontal, 16).padding(.vertical, 16)

            if let thumb = b.screenshotThumb {
                HStack(spacing: 8) {
                    Image(nsImage: thumb).resizable().aspectRatio(contentMode: .fill)
                        .frame(width: 44, height: 28).clipShape(RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                    Text("Full-screen screenshot attached").font(inter(12, .medium)).foregroundStyle(Ink.muted)
                    Spacer()
                    Button { b.clearScreenshot() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.faint)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).help("Remove screenshot")
                }
                .padding(.horizontal, 10).padding(.vertical, 6)
                .background(Ink.hover, in: RoundedRectangle(cornerRadius: 10))
                .padding(.horizontal, 16).padding(.bottom, 12)
            }
            VoiceStatus(target: .quickBar)
            if b.sending || !b.reply.isEmpty || !b.tasks.isEmpty {
                Hair()
                ViewThatFits(in: .vertical) {
                    answerBody.fixedSize(horizontal: false, vertical: true)
                    ScrollView { answerBody }.frame(height: 300).scrollIndicators(.never)
                }
            }
        }
        .frame(width: 600)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Ink.strong))
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark)
        .onChange(of: b.reply) { _, _ in b.resize() }
        .onChange(of: b.tasks.count) { _, _ in b.resize() }
        .onChange(of: b.sending) { _, _ in b.resize() }
    }

    private var answerBody: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !b.prompt.isEmpty {
                Text("“\(b.prompt)”").font(inter(12.5)).foregroundStyle(Ink.faint).lineLimit(2)
            }
            if b.sending {
                HStack(spacing: 8) { Spinner(); Text("Thinking…").font(inter(13.5)).foregroundStyle(Ink.muted) }
            } else {
                if !b.reply.isEmpty {
                    Text(Prose.inline(b.reply)).font(inter(14)).lineSpacing(3).textSelection(.enabled).tint(Ink.link)
                    if b.tasks.isEmpty {
                        HStack(spacing: 8) {
                            Button { b.continueInHive() } label: {
                                HStack(spacing: 5) {
                                    if b.continuing { Spinner() }
                                    Text(b.continuing ? "Opening…" : "Continue as Agent Session ›").font(inter(12, .semibold))
                                }.foregroundStyle(Ink.onHoney).padding(.horizontal, 11).padding(.vertical, 6).background(Ink.honey, in: Capsule())
                            }.buttonStyle(HandPlain()).disabled(b.continuing)
                            Button("Clear") { b.clearReply() }.font(inter(12, .medium)).foregroundStyle(Ink.faint).buttonStyle(HandPlain())
                            Spacer()
                        }.padding(.top, 2)
                    }
                }
                if !b.tasks.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(b.tasks) { t in
                            Button { b.openTask(t.id) } label: {
                                HStack(spacing: 8) {
                                    Text("#\(t.id)").font(mono(11.5)).foregroundStyle(Ink.honey)
                                    Text(t.title).font(inter(13, .medium)).lineLimit(1)
                                    Spacer()
                                    Tag(text: t.status)
                                }.padding(.horizontal, 10).padding(.vertical, 7).background(Ink.hover, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                            }.buttonStyle(HandPlain())
                        }
                    }
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
    }
}
