import AppKit
import ApplicationServices
import AVFoundation
import Foundation
import SwiftUI
// MARK: - Parakeet dictation
extension IdeStore {
    func loadVoiceSettings() async -> VoiceSettings {
        // A failed status probe shouldn't overwrite chat errors or prevent offline dictation.
        if var req = request("GET", "/api/voice/status", timeout: 3) {
            req.cachePolicy = .reloadIgnoringLocalCacheData
            guard let (data, response) = try? await URLSession.shared.data(for: req), !Task.isCancelled,
                  (response as? HTTPURLResponse)?.statusCode == 200,
                  let status = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return voiceSettings }
            voiceSettings = VoiceSettings(status)
        }
        return voiceSettings
    }

    func transcribeVoice(_ wav: URL) async -> String? {
        guard var req = request("POST", "/api/voice/transcribe", timeout: 120) else { return nil }
        req.setValue("audio/wav", forHTTPHeaderField: "Content-Type")
        guard let (data, response) = try? await URLSession.shared.upload(for: req, fromFile: wav),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return result["text"] as? String
    }
}

/// Persistent in-memory NVIDIA Parakeet worker so the ~640 MB ONNX model loads once at Hive startup
/// and stays resident in RAM (~100-200ms per dictation instead of 3-4s cold reload every time).
private final class WarmParakeetWorker: @unchecked Sendable {
    private let queue = DispatchQueue(label: "hive.voice.warm", qos: .userInitiated)
    private let sttCmd = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let parakeetPy = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/.venv/bin/python3"
    private let parakeetDir = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"
    private var proc: Process?
    private var stdinHandle: FileHandle?
    private var stdoutHandle: FileHandle?
    private var buffer = Data()
    private var ready = false

    private static let serveScript = """
    import array, json, sys, wave, sherpa_onnx
    d = sys.argv[1]
    r = sherpa_onnx.OfflineRecognizer.from_transducer(
        encoder=f"{d}/encoder.int8.onnx", decoder=f"{d}/decoder.int8.onnx",
        joiner=f"{d}/joiner.int8.onnx", tokens=f"{d}/tokens.txt",
        num_threads=4, provider="cpu", decoding_method="greedy_search", model_type="nemo_transducer"
    )
    print("READY", flush=True)
    for line in sys.stdin:
        wav = line.strip()
        if not wav:
            continue
        try:
            with wave.open(wav, "rb") as w:
                sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())
            pcm = array.array("h", raw)
            s = r.create_stream()
            s.accept_waveform(sr, [pcm[i] / 32768.0 for i in range(0, len(pcm), ch)])
            r.decode_stream(s)
            print(json.dumps({"text": s.result.text.strip()}), flush=True)
        except Exception as e:
            print(json.dumps({"error": str(e)}), flush=True)
    """

    func warmup() {
        queue.async { [weak self] in
            self?.ensureReadyLocked()
        }
    }

    func shutdown() {
        queue.async { [weak self] in
            self?.resetLocked()
        }
    }

    func transcribe(_ wavPath: String) async -> String? {
        await withCheckedContinuation { cont in
            queue.async { [weak self] in
                guard let self else { cont.resume(returning: nil); return }
                guard self.ensureReadyLocked(), let input = self.stdinHandle else {
                    cont.resume(returning: nil)
                    return
                }
                guard let payload = (wavPath + "\n").data(using: .utf8) else {
                    cont.resume(returning: nil)
                    return
                }
                do {
                    try input.write(contentsOf: payload)
                } catch {
                    self.resetLocked()
                    cont.resume(returning: nil)
                    return
                }
                guard let line = self.readLineLocked(),
                      let data = line.data(using: .utf8),
                      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                      let text = obj["text"] as? String else {
                    self.resetLocked()
                    cont.resume(returning: nil)
                    return
                }
                cont.resume(returning: text)
            }
        }
    }

    private func resetLocked() {
        try? stdinHandle?.close()
        try? stdoutHandle?.close()
        if let p = proc, p.isRunning { p.terminate() }
        proc = nil
        stdinHandle = nil
        stdoutHandle = nil
        buffer.removeAll()
        ready = false
    }

    private func readLineLocked() -> String? {
        guard let out = stdoutHandle else { return nil }
        while true {
            if let nl = buffer.firstIndex(of: 0x0a) {
                let lineData = buffer.subdata(in: buffer.startIndex..<nl)
                buffer.removeSubrange(buffer.startIndex...nl)
                return String(data: lineData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let chunk = out.availableData
            if chunk.isEmpty { return nil }
            buffer.append(chunk)
        }
    }

    @discardableResult
    private func ensureReadyLocked() -> Bool {
        if ready, let p = proc, p.isRunning { return true }
        resetLocked()
        let fm = FileManager.default
        let p = Process()
        if fm.isExecutableFile(atPath: parakeetPy), fm.fileExists(atPath: parakeetDir + "/encoder.int8.onnx") {
            p.executableURL = URL(fileURLWithPath: parakeetPy)
            p.arguments = ["-u", "-c", Self.serveScript, parakeetDir]
        } else if fm.isExecutableFile(atPath: sttCmd),
                  let body = try? String(contentsOfFile: sttCmd, encoding: .utf8),
                  body.contains("--serve") {
            p.executableURL = URL(fileURLWithPath: sttCmd)
            p.arguments = ["--serve"]
        } else {
            return false
        }
        let inPipe = Pipe(), outPipe = Pipe(), errPipe = Pipe()
        p.standardInput = inPipe
        p.standardOutput = outPipe
        p.standardError = errPipe
        p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
        do {
            try p.run()
        } catch {
            return false
        }
        proc = p
        stdinHandle = inPipe.fileHandleForWriting
        stdoutHandle = outPipe.fileHandleForReading
        buffer.removeAll()
        while let line = readLineLocked() {
            if line == "READY" {
                ready = true
                return true
            }
        }
        resetLocked()
        return false
    }
}

@MainActor
final class VoiceEngine: ObservableObject {
    static let shared = VoiceEngine()
    enum Target: String { case quickBar, composer, idea, superwhisper }
    enum Phase: Equatable {
        case starting, listening(Date), transcribing, installing, micDenied
        case notice(String), done(String), manual(String)
        var hidesClose: Bool {
            switch self {
            case .done, .starting, .transcribing: return true
            default: return false
            }
        }
    }

    @Published private(set) var target: Target?
    @Published private(set) var phase: Phase = .starting
    @Published private(set) var lastTranscript: String = "" {
        didSet { if target == .superwhisper { pill?.updateLayout(for: phase) } }
    }
    private let stt = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let warm = WarmParakeetWorker()
    private var settings = VoiceSettings()
    private var route: VoiceSettings.Route = .local
    private var recorder: AVAudioRecorder?
    private var work: Task<Void, Never>?
    private var process: Process?
    private var pill: VoicePillPanel?
    private var installing = false
    var localReady: Bool { FileManager.default.isExecutableFile(atPath: stt) }

    private init() {}

    func warmup() {
        if localReady { warm.warmup() }
    }

    func shutdown() {
        cancel()
        warm.shutdown()
    }

    func toggle(_ destination: Target) {
        if target == destination {
            switch phase {
            case .listening:
                stopListeningAndTranscribe(destination)
                return
            case .starting, .transcribing, .installing: return
            default: break
            }
        }
        cancel()
        target = destination
        if destination == .superwhisper {
            if pill == nil { pill = VoicePillPanel() }
            pill?.show(for: .starting)
        }
        work = Task { await start() }
    }

    private func stopListeningAndTranscribe(_ destination: Target) {
        guard case .listening = phase else { return }
        recorder?.stop()
        phase = .transcribing
        work = Task {
            try? await Task.sleep(for: .milliseconds(80))
            await transcribe(destination)
        }
    }

    func cancel() {
        work?.cancel()
        work = nil
        if let process, process.isRunning { process.terminate() }
        process = nil
        recorder?.stop()
        discardAudio()
        target = nil
        phase = .starting
        pill?.hide()
    }

    private func discardAudio() {
        if let recorder { try? FileManager.default.removeItem(at: recorder.url) }
        recorder = nil
    }

    private func start() async {
        guard !Task.isCancelled else { return }
        let store = IdeStore.shared
        // Fast path: start recording immediately using cached settings when local Parakeet is installed
        // instead of stalling up to 3 seconds waiting on a network /api/voice/status probe.
        var status = store.voiceSettings
        if localReady, status.runOn != "vm" {
            Task { _ = await store.loadVoiceSettings() }
            warm.warmup()
        } else {
            status = await store.loadVoiceSettings()
            guard !Task.isCancelled else { return }
        }
        settings = status
        guard let selected = status.route(local: localReady, server: store.node != nil) else {
            phase = installing ? .installing : .notice(status.runOn == "vm" ? "Server voice not set up" : "Voice model needed")
            return
        }
        route = selected
        let allowed: Bool
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: allowed = true
        case .notDetermined:
            NSApp.activate(ignoringOtherApps: true)
            allowed = await AVCaptureDevice.requestAccess(for: .audio)
        default: allowed = false
        }
        guard !Task.isCancelled else { return }
        guard allowed else { phase = .micDenied; return }
        let wav = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        let format = [AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16000,
                      AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16]
        guard let mic = try? AVAudioRecorder(url: wav, settings: format), mic.prepareToRecord(), mic.record() else {
            try? FileManager.default.removeItem(at: wav)
            phase = .notice("Couldn’t start mic")
            return
        }
        recorder = mic
        phase = .listening(Date())
    }

    private func transcribe(_ destination: Target) async {
        guard !Task.isCancelled, let wav = recorder?.url else { return }
        var output: String?
        let nonEmpty = { (s: String?) -> String? in
            let t = s?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return t.isEmpty ? nil : t
        }
        switch route {
        case .local:
            if let fast = nonEmpty(await warm.transcribe(wav.path)) {
                output = fast
            } else {
                let command = Process()
                process = command
                let (ok, text) = await Task.detached { [stt, path = IdeStore.shared.loginPath] in
                    IdeStore.runSync(stt, [wav.path], cwd: NSHomeDirectory(), pathEnv: path, mergeStderr: false, process: command)
                }.value
                output = ok ? nonEmpty(text) : nil
                warm.warmup()
            }
            if output == nil, IdeStore.shared.node != nil {
                output = nonEmpty(await IdeStore.shared.transcribeVoice(wav))
            }
        case .vm:
            output = nonEmpty(await IdeStore.shared.transcribeVoice(wav))
            if output == nil, localReady {
                output = nonEmpty(await warm.transcribe(wav.path))
            }
        }
        guard !Task.isCancelled else { return }
        process = nil
        discardAudio()
        guard let words = nonEmpty(output) else {
            showNotice("No speech detected", dismissAfter: 5.0)
            return
        }
        lastTranscript = words
        saveTranscript(words, target: destination)
        switch destination {
        case .composer: Self.append(words, to: &IdeStore.shared.input)
        case .idea: Self.append(words, to: &IdeStore.shared.idea)
        case .quickBar: Self.append(words, to: &QuickBar.shared.text)
        case .superwhisper: deliver(words); return
        }
        target = nil
    }

    private func saveTranscript(_ words: String, target: Target) {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let targetName = target.rawValue
        // Persist locally first (works 100% offline) so transcripts are never lost when clipboard is overwritten.
        Task.detached(priority: .utility) {
            let dir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive")
            let file = dir.appendingPathComponent("transcripts.jsonl")
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let row: [String: Any] = ["at": nowMs, "target": targetName, "text": words]
            guard let json = try? JSONSerialization.data(withJSONObject: row), var line = String(data: json, encoding: .utf8) else { return }
            line.append("\n")
            let data = Data(line.utf8)
            if FileManager.default.fileExists(atPath: file.path), let handle = try? FileHandle(forWritingTo: file) {
                defer { try? handle.close() }
                _ = try? handle.seekToEnd()
                try? handle.write(contentsOf: data)
            } else {
                FileManager.default.createFile(atPath: file.path, contents: data, attributes: [.posixPermissions: 0o600])
            }
        }
        // Also mirror to Hive Data (objects kind="transcript") when connected so transcripts are searchable across devices.
        let firstLine = words.split(whereSeparator: \.isNewline).first.map(String.init) ?? words
        let title = String(firstLine.prefix(80))
        Task {
            let saved = await IdeStore.shared.api("POST", "/api/objects", body: [
                "kind": "transcript",
                "status": "saved",
                "title": title,
                "data": ["text": words, "target": targetName, "at": nowMs],
            ])
            if saved != nil { IdeStore.shared.refreshState() }
        }
    }

    static func append(_ words: String, to text: inout String) {
        text += (text.last?.isWhitespace == false ? " " : "") + words
    }

    func openSettings() {
        guard IdeStore.shared.node != nil else { phase = .notice("Connect Hive Server"); return }
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        IdeStore.shared.openApp("parakeet-voice")
    }

    func openMicSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") {
            NSWorkspace.shared.open(url)
        }
    }

    func installLocal() {
        guard !installing else { return }
        installing = true
        phase = .installing
        Task {
            let ok = await Task.detached { [path = IdeStore.shared.loginPath] in
                let bins = [IdeStore.hiveBin, "/Applications/Hive.app/Contents/MacOS/hive"]
                let hive = bins.first(where: FileManager.default.isExecutableFile(atPath:)) ?? "hive"
                return IdeStore.runSync("/usr/bin/env", [hive, "addon", "install", "parakeet-voice"], cwd: NSHomeDirectory(), pathEnv: path).0
            }.value
            installing = false
            if ok && localReady { warm.warmup() }
            guard phase == .installing, target != nil else { return }
            phase = .notice(ok && localReady ? (settings.runOn == "vm" ? "Ready · select Local" : "Parakeet ready & warming in RAM") : "Install failed")
        }
    }

    private static func canPasteIntoFrontApp() -> Bool {
        let sys = AXUIElementCreateSystemWide()
        var raw: CFTypeRef?
        if AXUIElementCopyAttributeValue(sys, kAXFocusedUIElementAttribute as CFString, &raw) == .success,
           let raw, CFGetTypeID(raw) == AXUIElementGetTypeID() {
            let el = raw as! AXUIElement
            var roleRef: CFTypeRef?
            let role = (AXUIElementCopyAttributeValue(el, kAXRoleAttribute as CFString, &roleRef) == .success ? roleRef as? String : nil) ?? ""
            if ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"].contains(role) { return true }
            var settable: DarwinBoolean = false
            if AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &settable) == .success && settable.boolValue { return true }
            var editableRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(el, "AXEditableAncestor" as CFString, &editableRef) == .success && editableRef != nil { return true }
        }
        // Electron/Chromium/WebView apps (Antigravity, VS Code, Chrome) return -25204/-25212 for AX focused element,
        // so fall back to the frontmost app's Edit -> Paste (⌘V) menu state (enabled when pasteable, disabled on Finder/read-only pages).
        guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier else { return true }
        let appEl = AXUIElementCreateApplication(pid)
        var mb: CFTypeRef?
        guard AXUIElementCopyAttributeValue(appEl, kAXMenuBarAttribute as CFString, &mb) == .success,
              let mb, CFGetTypeID(mb) == AXUIElementGetTypeID() else { return true }
        var menus: CFTypeRef?
        guard AXUIElementCopyAttributeValue(mb as! AXUIElement, kAXChildrenAttribute as CFString, &menus) == .success,
              let bar = menus as? [AXUIElement] else { return true }
        for m in bar {
            var sub: CFTypeRef?
            guard AXUIElementCopyAttributeValue(m, kAXChildrenAttribute as CFString, &sub) == .success,
                  let menu = (sub as? [AXUIElement])?.first else { continue }
            var items: CFTypeRef?
            guard AXUIElementCopyAttributeValue(menu, kAXChildrenAttribute as CFString, &items) == .success,
                  let arr = items as? [AXUIElement] else { continue }
            for it in arr {
                var cmd: CFTypeRef?
                guard AXUIElementCopyAttributeValue(it, kAXMenuItemCmdCharAttribute as CFString, &cmd) == .success,
                      (cmd as? String)?.uppercased() == "V" else { continue }
                var mods: CFTypeRef?
                _ = AXUIElementCopyAttributeValue(it, kAXMenuItemCmdModifiersAttribute as CFString, &mods)
                if ((mods as? Int) ?? 0) != 0 { continue }
                var en: CFTypeRef?
                if AXUIElementCopyAttributeValue(it, kAXEnabledAttribute as CFString, &en) == .success, let ok = en as? Bool {
                    return ok
                }
            }
        }
        return true
    }

    private func deliver(_ words: String) {
        guard settings.autoPaste, AXIsProcessTrusted() else {
            copyManually(words)
            return
        }
        let board = NSPasteboard.general
        let saved: [NSPasteboardItem] = settings.copyClipboard ? [] : (board.pasteboardItems ?? []).map { item in
            let snap = NSPasteboardItem()
            for type in item.types { if let data = item.data(forType: type) { snap.setData(data, forType: type) } }
            return snap
        }
        // Populate pasteboard first so macOS enables Edit -> Paste even if the clipboard started empty.
        guard copy(words) else { return }
        guard Self.canPasteIntoFrontApp() else {
            finish("Copied to clipboard")
            return
        }
        if !settings.copyClipboard {
            let count = board.changeCount
            // Keep transcript on clipboard for 15s (not 0.7s) so manual ⌘V always rescues it if an app drops synthetic paste.
            DispatchQueue.main.asyncAfter(deadline: .now() + 15.0) {
                guard board.changeCount == count else { return }
                board.clearContents()
                if !saved.isEmpty { board.writeObjects(saved) }
            }
        }
        let label = settings.copyClipboard ? "Pasted · Copied to clipboard" : "Pasted"
        finish(label)
        // Brief 45ms pasteboard settle so Chromium/Electron/Antigravity textboxes always read the new clipboard before ⌘V.
        Task {
            try? await Task.sleep(for: .milliseconds(45))
            if let down = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: true),
               let up = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: false) {
                down.flags = .maskCommand
                up.flags = .maskCommand
                down.post(tap: .cghidEventTap)
                try? await Task.sleep(for: .milliseconds(15))
                up.post(tap: .cghidEventTap)
            }
        }
    }

    func copyManually(_ words: String) {
        if copy(words) {
            finish("Copied to clipboard")
        }
    }

    private func copy(_ words: String) -> Bool {
        let board = NSPasteboard.general
        board.clearContents()
        let ok = board.setString(words, forType: .string)
        if !ok { phase = .manual(words) }
        return ok
    }

    private func showNotice(_ message: String, dismissAfter seconds: Double? = nil) {
        phase = .notice(message)
        guard let seconds else { return }
        work = Task {
            try? await Task.sleep(for: .seconds(seconds))
            if !Task.isCancelled { cancel() }
        }
    }

    private func finish(_ label: String) {
        phase = .done(label)
        work = Task {
            try? await Task.sleep(for: .seconds(2.0))
            if !Task.isCancelled { cancel() }
        }
    }
}

struct VoiceMic: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared

    var body: some View {
        let active = voice.target == target
        if active && (voice.phase == .transcribing || voice.phase == .starting) {
            Spinner().frame(width: 30)
        } else {
            let listening = active && isListening
            IconButton(icon: listening ? "stop.circle.fill" : "mic", help: listening ? "Stop dictation" : "Dictate", on: listening) {
                voice.toggle(target)
            }.disabled(active && voice.phase == .installing)
        }
    }

    private var isListening: Bool {
        if case .listening = voice.phase { return true }
        return false
    }
}

struct VoiceStatus: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared
    private var pill: Bool { target == .superwhisper }

    var body: some View {
        if voice.target == target {
            HStack(spacing: 9) {
                switch voice.phase {
                case .starting:
                    Spinner()
                    Text("Starting mic…")
                case .listening(let start):
                    Image(systemName: "circle.fill").foregroundStyle(.red).font(.system(size: 9))
                        .symbolEffect(.pulse, options: .repeating)
                    TimelineView(.periodic(from: start, by: 1)) { tick in
                        let seconds = max(0, Int(tick.date.timeIntervalSince(start)))
                        Text(String(format: "%d:%02d", seconds / 60, seconds % 60)).monospacedDigit()
                    }
                    Text(pill ? "Listening · fn to finish" : "Listening")
                case .transcribing:
                    Spinner()
                    Text("Transcribing…")
                case .installing:
                    Spinner()
                    Text("Downloading voice model (~640 MB)…")
                case .micDenied:
                    Text(pill ? "Allow mic in Settings" : "Allow mic in System Settings").foregroundStyle(Ink.muted)
                    Button(pill ? "Open Settings" : "Open Mic Settings") { voice.openMicSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .notice(let note):
                    Text(note).foregroundStyle(Ink.muted)
                    if !voice.localReady {
                        Button(pill ? "Download" : "Download (~640 MB)") { voice.installLocal() }
                            .help("Download local voice model (~640 MB)").foregroundStyle(Ink.honey).fixedSize()
                    }
                    Button(pill ? "Settings" : "Voice Settings") { voice.openSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .done(let label):
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Ink.good)
                    Text(label).fixedSize()
                case .manual(let words):
                    Text("Saved · Couldn’t copy").foregroundStyle(Ink.muted)
                    Button("Copy") { voice.copyManually(words) }.foregroundStyle(Ink.honey).fixedSize()
                }
                if !pill || !voice.phase.hidesClose {
                    Button { voice.cancel() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.muted)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.help(voice.phase == .installing ? "Hide" : "Cancel")
                }
            }
            .buttonStyle(HandPlain()).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
            .padding(.horizontal, pill ? 16 : 16).padding(.bottom, target == .quickBar ? 12 : 0)
            .onAppear { if target == .quickBar { QuickBar.shared.resize() } }
            .onDisappear { if target == .quickBar { QuickBar.shared.resize() } }
        }
    }
}

private final class VoicePillPanel: QuickBarPanel {
    override var canBecomeKey: Bool { false }
    private var draggedCenter: NSPoint?
    private var dragDownScreen: NSPoint?
    private var dragStartOrigin: NSPoint?
    private var didDrag = false

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 260, height: 44),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isFloatingPanel = true
        becomesKeyOnlyIfNeeded = true
        hidesOnDeactivate = false
        isMovable = true
        isMovableByWindowBackground = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        contentView = FirstClickHostingView(rootView: VoiceStatus(target: .superwhisper)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.card, in: Capsule())
            .overlay(Capsule().strokeBorder(Ink.strong))
            .preferredColorScheme(.dark))
    }

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown:
            dragDownScreen = NSEvent.mouseLocation
            dragStartOrigin = frame.origin
            didDrag = false
            super.sendEvent(event)
        case .leftMouseDragged:
            if let down = dragDownScreen, let origin = dragStartOrigin {
                let cur = NSEvent.mouseLocation
                let dx = cur.x - down.x
                let dy = cur.y - down.y
                if didDrag || hypot(dx, dy) >= 3 {
                    didDrag = true
                    setFrameOrigin(NSPoint(x: origin.x + dx, y: origin.y + dy))
                    draggedCenter = NSPoint(x: frame.midX, y: frame.midY)
                    return
                }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let wasDrag = didDrag
            dragDownScreen = nil
            dragStartOrigin = nil
            didDrag = false
            if wasDrag {
                if let cancel = NSEvent.mouseEvent(
                    with: .leftMouseUp,
                    location: NSPoint(x: -1000, y: -1000),
                    modifierFlags: event.modifierFlags,
                    timestamp: event.timestamp,
                    windowNumber: windowNumber,
                    context: nil,
                    eventNumber: event.eventNumber,
                    clickCount: 1,
                    pressure: 0
                ) {
                    super.sendEvent(cancel)
                }
                return
            }
            super.sendEvent(event)
        default:
            super.sendEvent(event)
        }
    }

    private func targetSize(for phase: VoiceEngine.Phase, bounds: NSRect) -> NSSize {
        switch phase {
        case .starting, .transcribing:
            return NSSize(width: min(195, bounds.width - 32), height: 44)
        case .listening:
            return NSSize(width: min(286, bounds.width - 32), height: 44)
        case .done(let label):
            return NSSize(width: min(label.count > 20 ? 280 : 215, bounds.width - 32), height: 44)
        default:
            return NSSize(width: min(370, bounds.width - 32), height: 46)
        }
    }

    func show(for phase: VoiceEngine.Phase) {
        draggedCenter = nil
        updateLayout(for: phase)
        orderFrontRegardless()
    }

    func updateLayout(for phase: VoiceEngine.Phase) {
        let screen = NSScreen.screens.first { $0.frame.contains(draggedCenter ?? NSEvent.mouseLocation) } ?? NSScreen.main
        guard let bounds = screen?.visibleFrame else { return }
        let size = targetSize(for: phase, bounds: bounds)
        let center = draggedCenter ?? NSPoint(x: bounds.midX, y: bounds.midY)
        let minX = bounds.minX + 16
        let maxX = max(minX, bounds.maxX - size.width - 16)
        let minY = bounds.minY + 24
        let maxY = max(minY, bounds.maxY - size.height - 24)
        let origin = NSPoint(
            x: min(maxX, max(minX, center.x - size.width / 2)),
            y: min(maxY, max(minY, center.y - size.height / 2))
        )
        setFrame(NSRect(origin: origin, size: size), display: true, animate: isVisible)
    }

    func hide() {
        draggedCenter = nil
        orderOut(nil)
    }
}
