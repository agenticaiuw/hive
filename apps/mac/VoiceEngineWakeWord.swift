import AudioToolbox
import AVFoundation
import CoreAudio
import Foundation
import Speech

/// Optional on-device macOS wake-word listener ("Hive" / "Hey Hive") that opens the floating Quick Bar
/// hands-free and either starts listening or immediately submits a spoken quick question.
/// Automatically pauses whenever Parakeet dictation or any in-app mic is active so audio input never conflicts.
@MainActor
final class MacWakeWordListener: ObservableObject {
    static let shared = MacWakeWordListener()
    static let prefKey = "hive.mac.wakeword"
    @Published private(set) var enabled: Bool = UserDefaults.standard.bool(forKey: MacWakeWordListener.prefKey)
    @Published private(set) var active = false
    @Published private(set) var statusNote = ""
    @Published private(set) var lastHeard = ""
    private var engine = AVAudioEngine(), configObserver: NSObjectProtocol?, configRestartWork: DispatchWorkItem?
    private let bufLock = NSLock()
    private var recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
    private var req: SFSpeechAudioBufferRecognitionRequest?, task: SFSpeechRecognitionTask?
    private var debounce: DispatchWorkItem?, renewTimer: DispatchWorkItem?, resumeWork: DispatchWorkItem?
    private var tapInstalled = false, pausedForDictation = false, preferOnDevice = true, consecutiveErrors = 0
    private var lastTriggerAt: Date = .distantPast, lastDispatched = ""
    private init() {}

    nonisolated static func parseWakeTranscript(_ transcript: String) -> (triggered: Bool, command: String)? {
        let words = transcript.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let idx = words.lastIndex(where: { $0.lowercased() == "hive" }) else { return nil }
        let trailing = words[(idx + 1)...].joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return (true, trailing.count >= 2 ? trailing : "")
    }

    func startIfEnabled() { guard enabled, !pausedForDictation, !VoiceEngine.shared.isActive else { return }; requestAndStart() }

    func setEnabled(_ on: Bool) {
        enabled = on; UserDefaults.standard.set(on, forKey: Self.prefKey); statusNote = ""
        guard on else { pausedForDictation = false; stopEngine(); return }
        requestAndStart()
    }

    @discardableResult
    func pauseForDictation() -> Bool {
        resumeWork?.cancel(); resumeWork = nil
        let hadAudio = active || tapInstalled || engine.isRunning
        guard enabled || hadAudio else { return false }
        pausedForDictation = true; stopEngine(); return hadAudio
    }

    func resumeAfterDictation() {
        resumeWork?.cancel(); resumeWork = nil; guard enabled else { pausedForDictation = false; return }
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.pausedForDictation = false; guard self.enabled, !VoiceEngine.shared.isActive else { return }
            self.startEngineAndRecognition()
        }
        resumeWork = w; DispatchQueue.main.asyncAfter(deadline: .now() + 0.6, execute: w)
    }

    func stop() { resumeWork?.cancel(); resumeWork = nil; pausedForDictation = false; stopEngine() }

    private func requestAndStart() {
        SFSpeechRecognizer.requestAuthorization { auth in
            DispatchQueue.main.async {
                guard auth == .authorized else {
                    self.enabled = false; UserDefaults.standard.set(false, forKey: Self.prefKey)
                    self.statusNote = "Allow Speech Recognition in System Settings → Privacy & Security."; return
                }
                let proceed = {
                    guard self.enabled, !self.pausedForDictation, !VoiceEngine.shared.isActive else { return }
                    self.preferOnDevice = true; self.startEngineAndRecognition()
                }
                switch AVCaptureDevice.authorizationStatus(for: .audio) {
                case .authorized: proceed()
                case .notDetermined:
                    AVCaptureDevice.requestAccess(for: .audio) { ok in
                        DispatchQueue.main.async {
                            if ok { proceed() } else { self.enabled = false; UserDefaults.standard.set(false, forKey: Self.prefKey); self.statusNote = "Allow Microphone access in System Settings." }
                        }
                    }
                default: self.enabled = false; UserDefaults.standard.set(false, forKey: Self.prefKey); self.statusNote = "Allow Microphone access in System Settings."
                }
            }
        }
    }

    private func cancelTaskOnly() {
        debounce?.cancel(); debounce = nil; renewTimer?.cancel(); renewTimer = nil
        bufLock.lock(); let cur = req; req = nil; bufLock.unlock(); cur?.endAudio(); task?.cancel(); task = nil
    }

    private func stopEngine() {
        cancelTaskOnly(); configRestartWork?.cancel(); configRestartWork = nil
        if let obs = configObserver { NotificationCenter.default.removeObserver(obs); configObserver = nil }
        let hadAudio = tapInstalled || engine.isRunning || active
        if tapInstalled { engine.inputNode.removeTap(onBus: 0); tapInstalled = false }
        if engine.isRunning { engine.stop() }
        engine.reset(); if hadAudio { engine = AVAudioEngine() }
        active = false
    }

    /// Avoid switching Bluetooth/AirPods headphones out of A2DP stereo into mono HFP call mode:
    /// when the system default input is Bluetooth, route wake-word listening to the Mac's built-in mic instead.
    private static func preferredBuiltInInputIfDefaultIsBluetooth() -> AudioDeviceID? {
        var defID = AudioDeviceID(0), transport: UInt32 = 0
        guard VoiceEngine.audioProp(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultInputDevice, into: &defID), defID != 0,
              VoiceEngine.audioProp(defID, kAudioDevicePropertyTransportType, into: &transport),
              transport == kAudioDeviceTransportTypeBluetooth || transport == kAudioDeviceTransportTypeBluetoothLE else { return nil }
        var devAddr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDevices, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain), listSize: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &devAddr, 0, nil, &listSize) == noErr, listSize > 0 else { return nil }
        var devs = [AudioDeviceID](repeating: 0, count: Int(listSize) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &devAddr, 0, nil, &listSize, &devs) == noErr else { return nil }
        for d in devs {
            var dt: UInt32 = 0
            guard VoiceEngine.audioProp(d, kAudioDevicePropertyTransportType, into: &dt), dt == kAudioDeviceTransportTypeBuiltIn else { continue }
            var sAddr = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyStreams, mScope: kAudioDevicePropertyScopeInput, mElement: kAudioObjectPropertyElementMain), sSize: UInt32 = 0
            if AudioObjectGetPropertyDataSize(d, &sAddr, 0, nil, &sSize) == noErr, sSize > 0 { return d }
        }
        return nil
    }

    private func startEngineAndRecognition() {
        guard enabled, !pausedForDictation, !VoiceEngine.shared.isActive else { return }
        if engine.isRunning && tapInstalled { active = true; rotateRecognitionTask(); return }
        stopEngine(); engine = AVAudioEngine()
        let input = engine.inputNode
        if var builtIn = Self.preferredBuiltInInputIfDefaultIsBluetooth(), let unit = input.audioUnit {
            AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &builtIn, UInt32(MemoryLayout<AudioDeviceID>.size))
            engine.reset()
        }
        let hwFmt = input.inputFormat(forBus: 0)
        guard hwFmt.sampleRate > 0, hwFmt.channelCount > 0 else { statusNote = "Microphone unavailable"; return }
        // Passing format: nil adopts the live hardware format and prevents AVAudioEngineGraph format-mismatch NSException crashes.
        input.installTap(onBus: 0, bufferSize: 1024, format: nil) { [weak self] buf, _ in
            guard let self else { return }
            self.bufLock.lock(); let cur = self.req; self.bufLock.unlock(); cur?.append(buf)
        }
        tapInstalled = true
        configObserver = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.enabled, !self.pausedForDictation else { return }
                self.stopEngine()
                let w = DispatchWorkItem { [weak self] in Task { @MainActor [weak self] in self?.startEngineAndRecognition() } }
                self.configRestartWork = w; DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: w)
            }
        }
        engine.prepare()
        do { try engine.start(); active = true; statusNote = ""; rotateRecognitionTask() }
        catch { stopEngine(); statusNote = error.localizedDescription }
    }

    private func rotateRecognitionTask() {
        guard active, enabled, !pausedForDictation, !VoiceEngine.shared.isActive else { return }
        if VoiceEngine.isExecutableStaleOnDisk() {
            stopEngine()
            statusNote = "Hive was updated on disk — relaunch Hive to restore microphone access."
            return
        }
        if !engine.isRunning { startEngineAndRecognition(); return }
        cancelTaskOnly()
        guard let rec = recognizer, rec.isAvailable else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in self?.rotateRecognitionTask() }
            return
        }
        let r = SFSpeechAudioBufferRecognitionRequest()
        r.shouldReportPartialResults = true
        if preferOnDevice && rec.supportsOnDeviceRecognition { r.requiresOnDeviceRecognition = true }
        bufLock.lock(); req = r; bufLock.unlock()
        let renew = DispatchWorkItem { [weak self] in self?.rotateRecognitionTask() }
        renewTimer = renew
        DispatchQueue.main.asyncAfter(deadline: .now() + 48, execute: renew)
        task = rec.recognitionTask(with: r) { [weak self] res, err in
            DispatchQueue.main.async {
                guard let self, self.active, self.enabled, !self.pausedForDictation else { return }
                if let txt = res?.bestTranscription.formattedString, !txt.isEmpty { self.consecutiveErrors = 0 }
                if let txt = res?.bestTranscription.formattedString,
                   let parsed = Self.parseWakeTranscript(txt), parsed.triggered {
                    let cmd = parsed.command
                    let sig = cmd.isEmpty ? "__wake__" : cmd.lowercased()
                    if sig != self.lastDispatched || Date().timeIntervalSince(self.lastTriggerAt) > 3.0 {
                        self.debounce?.cancel()
                        let delay: Double = cmd.isEmpty ? 0.75 : 1.05
                        let w = DispatchWorkItem { [weak self] in
                            guard let self, self.active, self.enabled, !self.pausedForDictation else { return }
                            self.lastTriggerAt = Date()
                            self.lastDispatched = sig
                            self.lastHeard = cmd.isEmpty ? "Hive" : cmd
                            self.cancelTaskOnly()
                            if cmd.isEmpty {
                                QuickBar.shared.openFromWakeWord(question: nil)
                            } else {
                                QuickBar.shared.openFromWakeWord(question: cmd)
                                DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
                                    guard let self, self.active, self.enabled, !self.pausedForDictation else { return }
                                    self.lastDispatched = ""
                                    self.rotateRecognitionTask()
                                }
                            }
                        }
                        self.debounce = w
                        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: w)
                    }
                }
                if let err {
                    self.consecutiveErrors += 1
                    if self.preferOnDevice && (err as NSError).code != 1110 { self.preferOnDevice = false }
                    let backoff = min(60.0, 0.6 * pow(2.2, Double(min(self.consecutiveErrors - 1, 6))))
                    DispatchQueue.main.asyncAfter(deadline: .now() + backoff) { [weak self] in self?.rotateRecognitionTask() }
                } else if res?.isFinal == true {
                    self.consecutiveErrors = 0
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in self?.rotateRecognitionTask() }
                }
            }
        }
    }
}
