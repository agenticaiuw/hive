import AudioToolbox
import AVFoundation
import Foundation
import Speech
import UserNotifications

@MainActor final class LocalSpeechModel {
    static let shared = LocalSpeechModel()
    private(set) var status = "unsupported"
    private(set) var progress: Double = 0
    private(set) var lastError = ""

    func jsPayload() -> String {
        let obj: [String: Any] = ["status": status, "progress": progress.isFinite ? progress : 0, "error": lastError]
        return safeJSONString(obj) ?? "{\"status\":\"unsupported\"}"
    }

    func refresh() async {
        if status == "downloading" { return }
        if #available(iOS 26.0, *) {
            let loc = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) ?? Locale(identifier: "en-US")
            let mod = SpeechTranscriber(locale: loc, preset: .progressiveTranscription)
            switch await AssetInventory.status(forModules: [mod]) {
            case .installed: status = "installed"; progress = 1
            case .downloading: status = "downloading"
            case .supported: status = "supported"; progress = 0
            case .unsupported: status = "unsupported"
            @unknown default: status = "unsupported"
            }
        } else {
            let ok = SFSpeechRecognizer(locale: Locale(identifier: "en-US"))?.supportsOnDeviceRecognition == true
            status = ok ? "installed" : "unsupported"
        }
    }

    func download(onProgress: @escaping () -> Void) async {
        guard status != "downloading" else { return }
        lastError = ""
        guard #available(iOS 26.0, *) else {
            lastError = "On-device model download requires iOS 26 or newer."
            return
        }
        status = "downloading"; progress = 0.05; onProgress()
        do {
            let loc = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) ?? Locale(identifier: "en-US")
            let mod = SpeechTranscriber(locale: loc, preset: .progressiveTranscription)
            if let req = try await AssetInventory.assetInstallationRequest(supporting: [mod]) {
                let poller = Task { @MainActor in
                    while !Task.isCancelled && self.status == "downloading" {
                        self.progress = max(0.05, req.progress.fractionCompleted)
                        onProgress()
                        try? await Task.sleep(for: .milliseconds(350))
                    }
                }
                defer { poller.cancel() }
                try await req.downloadAndInstall()
            }
            await refresh()
        } catch {
            lastError = error.localizedDescription
            status = "supported"; progress = 0
        }
        onProgress()
    }
}

final class WakeWordListener: NSObject, ObservableObject, @unchecked Sendable {
    static let shared = WakeWordListener(), prefKey = "HiveWakeWordEnabled"
    private let engine = AVAudioEngine(), bufLock = NSLock()
    private var recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
    private var req: SFSpeechAudioBufferRecognitionRequest?, task: SFSpeechRecognitionTask?, debounce: DispatchWorkItem?, renewTimer: DispatchWorkItem?
    private var lastSent = "", tapInstalled = false, preferOnDevice = true, observersAdded = false
    @Published private(set) var active = false
    @Published private(set) var lastError = ""
    @Published private(set) var lastHeard = ""

    static func extractCommand(from transcript: String) -> String? {
        let words = transcript.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let i = words.lastIndex(where: { $0.lowercased() == "hive" }), i + 1 < words.count else { return nil }
        let cmd = words[(i + 1)...].joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cmd.count >= 3 ? cmd : nil
    }

    func setEnabled(_ on: Bool, done: @escaping (String?) -> Void) {
        UserDefaults.standard.set(on, forKey: Self.prefKey)
        if !on { stop(); done(nil); return }
        SFSpeechRecognizer.requestAuthorization { auth in
            guard auth == .authorized else { DispatchQueue.main.async { UserDefaults.standard.set(false, forKey: Self.prefKey); done("Enable Speech Recognition in iOS Settings for Hive.") }; return }
            AVAudioApplication.requestRecordPermission { ok in DispatchQueue.main.async {
                guard ok else { UserDefaults.standard.set(false, forKey: Self.prefKey); done("Enable Microphone access in iOS Settings for Hive.") ; return }
                UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
                self.lastError = ""; self.preferOnDevice = true
                self.startEngineAndRecognition()
                done(self.active ? nil : (self.lastError.isEmpty ? "Couldn't start audio session." : self.lastError))
            }}
        }
    }

    private func installObserversIfNeeded() {
        guard !observersAdded else { return }
        observersAdded = true
        let nc = NotificationCenter.default
        nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
            guard let self, self.active,
                  let raw = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let kind = AVAudioSession.InterruptionType(rawValue: raw) else { return }
            if kind == .ended { self.startEngineAndRecognition() }
        }
        nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] n in
            guard let self, self.active,
                  let raw = n.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: raw),
                  reason == .newDeviceAvailable || reason == .oldDeviceUnavailable || reason == .override else { return }
            self.startEngineAndRecognition()
        }
    }

    private func cancelTaskOnly() {
        debounce?.cancel(); debounce = nil
        renewTimer?.cancel(); renewTimer = nil
        task?.cancel(); task = nil
        bufLock.lock(); let old = req; req = nil; bufLock.unlock()
        old?.endAudio()
    }

    private func stop() {
        active = false
        cancelTaskOnly()
        if tapInstalled { engine.inputNode.removeTap(onBus: 0); tapInstalled = false }
        if engine.isRunning { engine.stop() }
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
#if !HIVE_APPSTORE
        Link.shared.syncKeepAlive()
#endif
        NotificationCenter.default.post(name: Link.changed, object: nil)
    }

    // Keep AVAudioEngine running continuously across background / screen-off states so iOS never revokes audio background mode.
    private func startEngineAndRecognition() {
        installObserversIfNeeded()
#if !HIVE_APPSTORE
        BackgroundKeepAlive.shared.setActive(false)
#endif
        cancelTaskOnly()
        do {
            let s = AVAudioSession.sharedInstance()
            try s.setCategory(.playAndRecord, mode: .spokenAudio, options: [.defaultToSpeaker, .allowBluetoothHFP, .allowBluetoothA2DP, .mixWithOthers])
            try s.setActive(true)
            let input = engine.inputNode
            let fmt = input.outputFormat(forBus: 0)
            guard fmt.sampleRate > 0, fmt.channelCount > 0 else { throw NSError(domain: "HiveVoice", code: 1, userInfo: [NSLocalizedDescriptionKey: "Microphone audio format unavailable"]) }
            if tapInstalled { input.removeTap(onBus: 0); tapInstalled = false }
            input.installTap(onBus: 0, bufferSize: 1024, format: fmt) { [weak self] buf, _ in
                guard let self else { return }
                self.bufLock.lock(); let cur = self.req; self.bufLock.unlock()
                cur?.append(buf)
            }
            tapInstalled = true
            engine.prepare()
            if !engine.isRunning { try engine.start() }
            active = true; lastError = ""
            NotificationCenter.default.post(name: Link.changed, object: nil)
            rotateRecognitionTask()
        } catch {
            active = false; lastError = error.localizedDescription
#if !HIVE_APPSTORE
            Link.shared.syncKeepAlive()
#endif
            NotificationCenter.default.post(name: Link.changed, object: nil)
        }
    }

    // Swap SFSpeechRecognizer request in-place WITHOUT stopping AVAudioEngine so background listening survives Apple's ~60s limit.
    private func rotateRecognitionTask() {
        guard active else { return }
        if !engine.isRunning { startEngineAndRecognition(); return }
        cancelTaskOnly()
        guard let rec = recognizer, rec.isAvailable else {
            lastError = "Speech recognizer temporarily unavailable — retrying…"
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in self?.rotateRecognitionTask() }
            return
        }
        let r = SFSpeechAudioBufferRecognitionRequest()
        r.shouldReportPartialResults = true
        if preferOnDevice && rec.supportsOnDeviceRecognition { r.requiresOnDeviceRecognition = true }
        bufLock.lock(); req = r; bufLock.unlock()
        // Proactively renew every 48s before Apple's 60s single-request cap fires an error.
        let renew = DispatchWorkItem { [weak self] in self?.rotateRecognitionTask() }
        renewTimer = renew
        DispatchQueue.main.asyncAfter(deadline: .now() + 48, execute: renew)
        task = rec.recognitionTask(with: r) { [weak self] res, err in
            DispatchQueue.main.async {
                guard let self, self.active else { return }
                if let txt = res?.bestTranscription.formattedString, let cmd = Self.extractCommand(from: txt), cmd != self.lastSent {
                    self.debounce?.cancel()
                    let w = DispatchWorkItem { [weak self] in
                        guard let self, self.active else { return }
                        self.lastSent = cmd; self.lastHeard = cmd; self.lastError = ""
                        AudioServicesPlaySystemSound(1113)
                        Task {
                            let reply = await Link.shared.sendVoiceRequest(cmd)
                            let c = UNMutableNotificationContent(); c.title = "Hive"; c.body = "\(reply) “\(cmd)”"
                            try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil))
                            DispatchQueue.main.async { if self.active { self.rotateRecognitionTask() } }
                        }
                    }
                    self.debounce = w; DispatchQueue.main.asyncAfter(deadline: .now() + 1.3, execute: w)
                }
                if let err {
                    if self.preferOnDevice && (err as NSError).code != 1110 { self.preferOnDevice = false }
                    self.lastError = err.localizedDescription
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.rotateRecognitionTask() }
                } else if res?.isFinal == true {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in self?.rotateRecognitionTask() }
                }
            }
        }
    }
}
