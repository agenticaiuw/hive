import AppKit
import ApplicationServices
import AudioToolbox
import AVFoundation
import CoreAudio
import Foundation
import Speech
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

    func transcribeVoice(_ wav: URL, timeout: TimeInterval = 15) async -> String? {
        guard !Task.isCancelled, var req = request("POST", "/api/voice/transcribe", timeout: max(2, timeout)) else { return nil }
        req.setValue("audio/wav", forHTTPHeaderField: "Content-Type")
        final class St: @unchecked Sendable { let lock = NSLock(); var task: URLSessionUploadTask?; var wd: DispatchWorkItem?; var abort: (() -> Void)?; var done = false, cancelled = false }
        let st = St()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                let finish: @Sendable (String?) -> Void = { val in
                    st.lock.lock(); let go = !st.done; st.done = true; let wd = st.wd; st.wd = nil; st.abort = nil; st.task = nil; st.lock.unlock()
                    wd?.cancel(); if go { cont.resume(returning: val) }
                }
                let t = URLSession.shared.uploadTask(with: req, fromFile: wav) { data, response, _ in
                    guard (response as? HTTPURLResponse)?.statusCode == 200, let data,
                          let r = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { finish(nil); return }
                    finish(r["text"] as? String)
                }
                let wd = DispatchWorkItem { t.cancel(); finish(nil) }
                st.lock.lock()
                if st.cancelled || Task.isCancelled { st.lock.unlock(); t.cancel(); finish(nil); return }
                st.task = t; st.wd = wd; st.abort = { t.cancel(); finish(nil) }
                st.lock.unlock()
                DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + max(2, timeout), execute: wd)
                t.resume()
            }
        } onCancel: {
            st.lock.lock(); st.cancelled = true; let fn = st.abort; let t = st.task; st.abort = nil; st.task = nil; st.lock.unlock()
            t?.cancel(); fn?()
        }
    }
}

@MainActor
final class VoiceEngine: ObservableObject {
    static let shared = VoiceEngine()
    enum Target: String { case quickBar, composer, idea, dictate }
    enum Phase: Equatable {
        case idle, starting, listening(Date), transcribing, installing, micDenied, relaunchNeeded
        case notice(String), done(String), manual(String), retry(URL, Target)
        var hidesClose: Bool { switch self { case .done, .idle: true; default: false } }
    }
    struct AudioStats: Equatable {
        let sampleCount, sampleRate: Int; let durationSeconds: Double; let peak: Int32; let rms: Double
        let activeSamples, speechFrames, maxSpeechRun: Int; let noiseFloorRms, p90FrameRms, maxFrameRms: Double
    }
    struct InputDeviceInfo: Equatable, Sendable {
        let id: AudioDeviceID; let name: String; let isVirtual, isMuted: Bool; let volume: Float?
        var isZeroVolume: Bool { volume.map { $0 <= 0.005 } ?? false }
    }
    enum DeadMicDecision: Equatable { case ok, retry, fail }
    private nonisolated static let sharedWarm = WarmParakeetWorker()
    private nonisolated static let escapeSnapshotLock = NSLock()
    private nonisolated(unsafe) static var _immediateEscapeCancelActive = false
    nonisolated static var isImmediateEscapeCancelActive: Bool {
        escapeSnapshotLock.withLock { _immediateEscapeCancelActive }
    }
    nonisolated static func abortInFlightFromEventTap() { sharedWarm.cancelInFlight(rewarm: true) }
    @Published private(set) var target: Target? { didSet { syncEscapeState() } }
    @Published private(set) var phase: Phase = .idle {
        didSet {
            syncEscapeState()
            scheduleTransientPhaseAutoReset()
            if target == .dictate { pill?.updateLayout(for: phase) }
        }
    }
    @Published private(set) var lastTranscript: String = "" { didSet { if target == .dictate { pill?.updateLayout(for: phase) } } }
    @Published private(set) var transcribingProgress: String = "" { didSet { if target == .dictate { pill?.updateLayout(for: phase) } } }
    @Published private(set) var escArmedUntil: Date? = nil
    @Published private(set) var micLevel: Float = 0
    private(set) var sessionGeneration: UInt64 = 0
    private let stt = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let recordingsDir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings")
    private let dictatingLockURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/dictating")
    private let recoveryMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/pending-recovery.path")
    private let activeMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/active.path")
    private nonisolated var warm: WarmParakeetWorker { Self.sharedWarm }
    private var settings = VoiceSettings(), route: VoiceSettings.Route = .local
    private var recorder: AVAudioRecorder?, activeWavURL: URL?, work: Task<Void, Never>?, meterTask: Task<Void, Never>?, deliverTask: Task<Void, Never>?, statusDismissTask: Task<Void, Never>?, process: Process?, pill: VoicePillPanel?
    private var speechTask: SFSpeechRecognitionTask?, speechFinish: (@MainActor (String?) -> Void)?, activeTimeouts: [DispatchWorkItem] = []
    private var escLocalMon: Any?, escGlobalMon: Any?, escArmedAt: TimeInterval = 0, escArmedEventTimestamp: TimeInterval = -1, maxSessionPeakDB: Float = -160, minSessionAvgDB: Float = 0
    private var escClearTask: Task<Void, Never>?, installing = false, autoSubmitQuickBar = false, composerDraftKey: String? = nil
    private(set) var noticeIsInputIssue = false
    private var stopping = false { didSet { syncEscapeState() } }
    var localReady: Bool { FileManager.default.isExecutableFile(atPath: stt) }
    var isActive: Bool { target != nil || phase != .idle }
    var isListening: Bool { if case .listening = phase { return true }; return false }
    var isRecording: Bool { isListening || phase == .starting }
    var isTranscribing: Bool { phase == .transcribing }
    var isStopping: Bool { stopping }
    static func isCancelKey(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Bool { keyCode == 53 && flags.intersection([.command, .option, .control]).isEmpty }
    enum EscapeOutcome: Equatable { case dismissOverlay, ignore, armConfirm, cancel }
    static func escapeOutcome(listeningSeconds: Double?, transcribing: Bool, armed: Bool, hasFloatingOverlay: Bool = false) -> EscapeOutcome {
        if hasFloatingOverlay { return .dismissOverlay }
        if transcribing { return .cancel }
        guard let sec = listeningSeconds else { return .cancel }
        return (sec < 3.0 || armed) ? .cancel : .armConfirm
    }
    private func syncEscapeState() {
        guard self === VoiceEngine.shared else { return }
        if isActive { installEscMonitors() } else { removeEscMonitors() }
        let immediate: Bool = {
            guard isActive else { return false }
            if phase == .transcribing || stopping { return true }
            if case .listening(let s) = phase { return Date().timeIntervalSince(s) < 3.0 || (escArmedUntil.map { $0 > Date() } ?? false) }
            return true
        }()
        Self.escapeSnapshotLock.lock(); Self._immediateEscapeCancelActive = immediate; Self.escapeSnapshotLock.unlock()
    }
    private func scheduleTransientPhaseAutoReset() {
        statusDismissTask?.cancel(); statusDismissTask = nil
        let delay: Double? = switch phase { case .notice: noticeIsInputIssue ? 9.0 : 6.0; case .retry: 300.0; default: nil }
        guard let delay else { return }
        let gen = sessionGeneration
        statusDismissTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard !Task.isCancelled, let self, self.sessionGeneration == gen else { return }
            self.resetToIdle()
        }
    }
    func handleEscape(includeInAppModals: Bool = true, eventTimestamp: TimeInterval? = nil) -> Bool {
        if OverlayEscapeStack.shared.dismissTopmostOverlay(
            quickBarVisible: QuickBar.shared.isPanelVisible, quickBarWindow: QuickBar.shared.panelWindow,
            dismissQuickBar: { QuickBar.shared.hide() }, voiceTarget: target,
            includeInAppModals: includeInAppModals, eventTimestamp: eventTimestamp
        ) { return true }
        guard isActive else { return false }
        let now = ProcessInfo.processInfo.systemUptime, transcribingNow = phase == .transcribing || stopping
        let sec: Double? = transcribingNow ? nil : { if case .listening(let start) = phase { return Date().timeIntervalSince(start) }; return nil }()
        let armed = !transcribingNow && (escArmedUntil.map { $0 > Date() } ?? false)
        if armed {
            if let ts = eventTimestamp, ts > 0, escArmedEventTimestamp > 0, abs(ts - escArmedEventTimestamp) < 0.002 { return false }
            if (now - escArmedAt) < 0.08 { return false }
        }
        switch Self.escapeOutcome(listeningSeconds: sec, transcribing: transcribingNow, armed: armed) {
        case .dismissOverlay: return true
        case .ignore: return false
        case .armConfirm:
            escArmedAt = now; escArmedEventTimestamp = eventTimestamp ?? -1; escArmedUntil = Date().addingTimeInterval(3.5)
            syncEscapeState()
            escClearTask?.cancel(); escClearTask = Task { try? await Task.sleep(for: .seconds(3.6)); if !Task.isCancelled { escArmedUntil = nil; syncEscapeState() } }
            return false // Let Esc pass through to macOS (e.g., cancelling a screenshot crosshair) without losing speech.
        case .cancel:
            OverlayEscapeStack.shared.markEventConsumed(eventTimestamp)
            let wasTranscribing = transcribingNow
            let qbHasDraft = !QuickBar.shared.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !QuickBar.shared.pendingAttachments.isEmpty || QuickBar.shared.sending
            let hideQB = target == .quickBar && self === VoiceEngine.shared && !(wasTranscribing && qbHasDraft)
            cancelAll()
            if hideQB { QuickBar.shared.hide() }
            return true
        }
    }
    init(loadHistory: Bool = true) { if loadHistory { loadLastSavedTranscript() } }
    func setPhaseForControl(target: Target?, phase: Phase, pendingTimeout: DispatchWorkItem? = nil) {
        self.target = target; self.phase = phase
        if let pendingTimeout { activeTimeouts.append(pendingTimeout) }
    }
    private func installEscMonitors() {
        guard escLocalMon == nil else { return }
        escLocalMon = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
            let (k, f, ts) = (e.keyCode, e.modifierFlags, e.timestamp)
            let hit = MainActor.assumeIsolated {
                guard let self, self.isActive, Self.isCancelKey(keyCode: k, flags: f) else { return false }
                return self.handleEscape(includeInAppModals: true, eventTimestamp: ts)
            }
            return hit ? nil : e
        }
        escGlobalMon = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] e in
            let (k, f, ts) = (e.keyCode, e.modifierFlags, e.timestamp)
            Task { @MainActor [weak self] in
                guard let self, self.isActive, Self.isCancelKey(keyCode: k, flags: f) else { return }
                _ = self.handleEscape(includeInAppModals: NSApp.isActive, eventTimestamp: ts)
            }
        }
    }
    private func removeEscMonitors() {
        if let m = escLocalMon { NSEvent.removeMonitor(m); escLocalMon = nil }
        if let m = escGlobalMon { NSEvent.removeMonitor(m); escGlobalMon = nil }
    }
    private func invalidateTimeouts() { for w in activeTimeouts { w.cancel() }; activeTimeouts.removeAll() }
    private func cancelActiveSpeechTask() { invalidateTimeouts(); speechTask?.cancel(); speechTask = nil; let fin = speechFinish; speechFinish = nil; fin?(nil) }

    private func loadLastSavedTranscript() {
        let path = NSHomeDirectory() + "/.config/hive/transcripts.jsonl"
        guard let raw = try? String(contentsOfFile: path, encoding: .utf8),
              let lastLine = raw.split(whereSeparator: \.isNewline).last,
              let data = String(lastLine).data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let text = obj["text"] as? String, !text.isEmpty else { return }
        lastTranscript = text
    }

    func setTranscribingProgress(_ text: String) { transcribingProgress = text }
    func restartWarmIfLocal() { if localReady { warm.restart() } }
    private func setDictatingLock(_ active: Bool) {
        if active {
            try? FileManager.default.createDirectory(at: dictatingLockURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? "\(ProcessInfo.processInfo.processIdentifier)".write(to: dictatingLockURL, atomically: true, encoding: .utf8)
        } else { try? FileManager.default.removeItem(at: dictatingLockURL) }
    }

    private func pruneOldRecordings(keeping: Set<String> = []) {
        let fm = FileManager.default
        guard let files = try? fm.contentsOfDirectory(at: recordingsDir, includingPropertiesForKeys: nil) else { return }
        var protected = keeping
        if case .retry(let retryWav, _) = phase { protected.insert(retryWav.path) }
        let wavs = files.filter { $0.lastPathComponent.hasPrefix("rec-") && $0.pathExtension == "wav" }.sorted { $0.lastPathComponent > $1.lastPathComponent }
        for old in wavs.dropFirst(25) where !protected.contains(old.path) { try? fm.removeItem(at: old) }
    }

    /// Detect if this running Hive.app bundle was replaced/unlinked on disk (which makes macOS `tccd` fail
    /// `proc_pidpath_audittoken` with ENOENT and causes CoreAudio to silently deliver all-zero mic audio).
    nonisolated static func isExecutableStaleOnDisk() -> Bool {
        var buf = [CChar](repeating: 0, count: 4096)
        let len = buf.withUnsafeMutableBytes { $0.baseAddress.map { hiveProcPidPath(ProcessInfo.processInfo.processIdentifier, $0, 4095) } ?? 0 }
        guard len > 0 else { return true }
        let p = String(cString: buf)
        return !FileManager.default.fileExists(atPath: p) || p.contains(".Hive.app.staging") || p.contains("/.Trash/")
    }

    func relaunchInstalledApp() {
        IdeStore.shared.flushAllDraftsSynchronously(); cancel()
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "nohup /bin/sh -c 'sleep 0.4; /usr/bin/open \"/Applications/Hive.app\"' </dev/null >/dev/null 2>&1 &"]
        try? p.run(); AppDelegate.quitCompletely()
    }
    func recoverPendingOnLaunch() { recoverPendingRecordingIfAny() }
    func warmup() { if localReady { warm.warmup() }; recoverPendingRecordingIfAny() }

    private func recoverPendingRecordingIfAny() {
        let fm = FileManager.default
        var candidatePath: String?
        for marker in [recoveryMarkerURL, activeMarkerURL] {
            if let p = try? String(contentsOf: marker, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty { candidatePath = candidatePath ?? p }
            try? fm.removeItem(at: marker)
        }
        setDictatingLock(false)
        guard let path = candidatePath, fm.fileExists(atPath: path),
              let size = (try? fm.attributesOfItem(atPath: path)[.size] as? Int), size > 16_000 else { return }
        let wav = URL(fileURLWithPath: path), stats = Self.wavAudioStats(wavURL: wav)
        guard !Self.isSilentAudio(stats) else { return }
        Task { [weak self] in
            guard let self else { return }
            let words = (await self.transcribeAudio(wav: wav, stats: stats, trackProgress: false, customBackend: nil)).text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !words.isEmpty else { return }
            self.lastTranscript = words; self.saveTranscript(words, target: .dictate)
            let ok = self.copy(words), msg = ok ? "Recovered dictation (copied)" : "Recovered dictation (saved)"
            if self.target == nil {
                self.target = .dictate; if self.pill == nil { self.pill = VoicePillPanel() }
                self.pill?.show(for: .done(msg)); self.finish(msg)
            }
        }
    }

    func shutdown() {
        MacWakeWordListener.shared.stop()
        escClearTask?.cancel(); escArmedUntil = nil
        if case .listening = phase, let wav = recorder?.url ?? activeWavURL {
            recorder?.stop(); recorder = nil
            try? FileManager.default.createDirectory(at: recordingsDir, withIntermediateDirectories: true)
            try? wav.path.write(to: recoveryMarkerURL, atomically: true, encoding: .utf8)
            try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false); warm.shutdown(); return
        }
        cancel(); warm.shutdown()
    }
    func toggle(_ destination: Target) {
        // Never discard an active dictation when tapping fn or clicking any mic button: finish & transcribe it.
        if case .listening = phase, let active = target, !stopping { stopListeningAndTranscribe(active); return }
        if stopping || (target != nil && (phase == .starting || phase == .transcribing || phase == .installing)) { return }
        cancelAll(); sessionGeneration &+= 1; let gen = sessionGeneration
        target = destination; phase = .starting; installEscMonitors()
        composerDraftKey = (destination == .composer) ? IdeStore.shared.activeDraftKey : nil
        if destination == .dictate { if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .starting) }
        work = Task { await start(generation: gen) }
    }
    func finishQuickBarAndSubmit() { guard target == .quickBar, isListening, !stopping else { return }; autoSubmitQuickBar = true; stopListeningAndTranscribe(.quickBar) }
    private func stopListeningAndTranscribe(_ destination: Target) {
        guard case .listening(let startedAt) = phase, !stopping else { return }
        stopping = true; meterTask?.cancel(); meterTask = nil; micLevel = 0
        let rec = recorder, wav = rec?.url ?? activeWavURL, listened = Date().timeIntervalSince(startedAt)
        rec?.updateMeters()
        let peakDB = max(maxSessionPeakDB, rec?.peakPower(forChannel: 0) ?? -160)
        let avgDB = rec?.averagePower(forChannel: 0) ?? -160
        let floorDB = minSessionAvgDB < 0 ? min(minSessionAvgDB, avgDB) : avgDB
        escClearTask?.cancel(); escArmedUntil = nil; escArmedAt = 0; escArmedEventTimestamp = -1
        if listened < 0.35 {
            rec?.stop(); if recorder === rec { recorder = nil }
            if let wav { try? FileManager.default.removeItem(at: wav) }
            resetToIdle(); return
        }
        let likelySilent = peakDB < -44 || (listened >= 0.8 && peakDB < -22 && (peakDB - floorDB) < 6.5)
        work?.cancel(); sessionGeneration &+= 1; let gen = sessionGeneration
        if !likelySilent { phase = .transcribing }
        work = Task {
            // Keep `self.recorder` alive through brief tail flush so Esc during this window stops the mic cleanly.
            if !likelySilent { try? await Task.sleep(for: .milliseconds(150)); guard !Task.isCancelled, self.sessionGeneration == gen else { return } }
            rec?.stop(); if self.recorder === rec { self.recorder = nil }
            guard !Task.isCancelled, self.sessionGeneration == gen else { return }
            let pollCount = likelySilent ? 2 : 8
            for _ in 0..<pollCount {
                if let p = wav?.path, ((try? FileManager.default.attributesOfItem(atPath: p)[.size] as? Int) ?? 0) > 4100 { break }
                try? await Task.sleep(for: .milliseconds(15)); guard !Task.isCancelled, self.sessionGeneration == gen else { return }
            }
            if !likelySilent { try? await Task.sleep(for: .milliseconds(20)); guard !Task.isCancelled, self.sessionGeneration == gen else { return } }
            self.stopping = false
            guard let wav else { self.resetToIdle(); return }
            let stats = await Self.loadWavAudioStats(wav)
            guard !Task.isCancelled, self.sessionGeneration == gen else { return }
            if Self.isSilentAudio(stats) {
                let info: InputDeviceInfo? = (stats.peak == 0 && stats.sampleCount >= 16_000) ? await Task.detached(priority: .userInitiated) { Self.currentInputDeviceInfo() }.value : nil
                guard !Task.isCancelled, self.sessionGeneration == gen else { return }
                self.handleEmptyTranscript(wav: wav, destination: destination, stats: stats, failed: false, silent: true, allowAlert: true, inputInfo: info); return
            }
            if self.phase != .transcribing { self.phase = .transcribing }
            await self.transcribe(destination, wav: wav, generation: gen, stats: stats)
        }
    }
    func retry(_ wav: URL, destination: Target) {
        work?.cancel(); work = nil; cancelTranscriptionWork(); sessionGeneration &+= 1; let gen = sessionGeneration
        meterTask?.cancel(); meterTask = nil; stopping = false; target = destination; activeWavURL = wav; setDictatingLock(true); phase = .transcribing; installEscMonitors()
        if destination == .dictate { if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .transcribing) }
        work = Task { await transcribe(destination, wav: wav, generation: gen) }
    }
    private func cancelTranscriptionWork() { cancelActiveSpeechTask(); warm.cancelInFlight(rewarm: localReady); WarmParakeetWorker.killProcess(process); process = nil }
    private func resetToIdle() {
        sessionGeneration &+= 1; statusDismissTask?.cancel(); statusDismissTask = nil; deliverTask?.cancel(); deliverTask = nil; stopping = false
        removeEscMonitors(); escClearTask?.cancel(); escClearTask = nil; escArmedUntil = nil; escArmedAt = 0; escArmedEventTimestamp = -1; autoSubmitQuickBar = false
        meterTask?.cancel(); meterTask = nil; micLevel = 0; maxSessionPeakDB = -160; minSessionAvgDB = 0; activeWavURL = nil; composerDraftKey = nil; noticeIsInputIssue = false; transcribingProgress = ""
        try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false); target = nil; phase = .idle; pill?.hide()
        MacWakeWordListener.shared.resumeAfterDictation()
    }
    func cancelTranscription() { cancelAll() }
    func cancelAll() { sessionGeneration &+= 1; work?.cancel(); work = nil; statusDismissTask?.cancel(); statusDismissTask = nil; deliverTask?.cancel(); deliverTask = nil; cancelTranscriptionWork(); recorder?.stop(); recorder = nil; resetToIdle() }
    func cancel() { cancelAll() }

    private func start(generation: UInt64) async {
        guard !Task.isCancelled, sessionGeneration == generation else { return }
        if Self.isExecutableStaleOnDisk() { phase = .relaunchNeeded; return }
        if MacWakeWordListener.shared.pauseForDictation() {
            // Give CoreAudio a moment to finish releasing CADefaultDeviceAggregate before opening BuiltInMicrophoneDevice.
            try? await Task.sleep(for: .milliseconds(160)); guard !Task.isCancelled, sessionGeneration == generation else { return }
        }
        let store = IdeStore.shared
        // Fast path: start recording immediately using cached settings when local Parakeet is installed.
        var status = store.voiceSettings
        if localReady, status.runOn != "vm" { Task { _ = await store.loadVoiceSettings() }; warm.warmup() }
        else { status = await store.loadVoiceSettings(); guard !Task.isCancelled, sessionGeneration == generation else { return } }
        settings = status
        guard let selected = status.route(local: localReady, server: store.node != nil) else {
            phase = installing ? .installing : .notice(status.runOn == "vm" ? "Server voice not set up" : "Voice model needed"); return
        }
        route = selected
        let allowed: Bool
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: allowed = true
        case .notDetermined: NSApp.activate(ignoringOtherApps: true); allowed = await AVCaptureDevice.requestAccess(for: .audio)
        default: allowed = false
        }
        guard !Task.isCancelled, sessionGeneration == generation else { return }
        guard allowed else { phase = .micDenied; return }
        try? FileManager.default.createDirectory(at: recordingsDir, withIntermediateDirectories: true)
        let wav = recordingsDir.appendingPathComponent("rec-\(Int64(Date().timeIntervalSince1970 * 1000)).wav")
        guard let mic = makeRecorder(for: wav) else { try? FileManager.default.removeItem(at: wav); phase = .notice("Couldn’t start mic"); return }
        recorder = mic; activeWavURL = wav; noticeIsInputIssue = false
        try? wav.path.write(to: activeMarkerURL, atomically: true, encoding: .utf8)
        setDictatingLock(true); pruneOldRecordings(keeping: [wav.path]); phase = .listening(Date())
        startLiveMicWatchdog(mic: mic, wav: wav, generation: generation)
    }

    private func makeRecorder(for wav: URL) -> AVAudioRecorder? {
        let fmt = [AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16000, AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16]
        guard let mic = try? AVAudioRecorder(url: wav, settings: fmt), mic.prepareToRecord(), mic.record() else { return nil }
        mic.isMeteringEnabled = true; return mic
    }

    nonisolated static func audioProp<T>(_ id: AudioObjectID, _ sel: AudioObjectPropertySelector, scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal, elem: AudioObjectPropertyElement = kAudioObjectPropertyElementMain, into val: inout T) -> Bool {
        var a = AudioObjectPropertyAddress(mSelector: sel, mScope: scope, mElement: elem), sz = UInt32(MemoryLayout<T>.size)
        guard AudioObjectHasProperty(id, &a) else { return false }
        return withUnsafeMutablePointer(to: &val) { AudioObjectGetPropertyData(id, &a, 0, nil, &sz, $0) == noErr }
    }

    nonisolated static func currentInputDeviceInfo() -> InputDeviceInfo? {
        var defID = AudioDeviceID(0)
        guard audioProp(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultInputDevice, into: &defID), defID != 0 else { return nil }
        var nameRef: Unmanaged<CFString>?; let name = audioProp(defID, kAudioObjectPropertyName, into: &nameRef) ? (nameRef?.takeRetainedValue() as String? ?? "") : ""
        var tr: UInt32 = 0; _ = audioProp(defID, kAudioDevicePropertyTransportType, into: &tr)
        let isVirt = tr == kAudioDeviceTransportTypeVirtual || tr == kAudioDeviceTransportTypeAggregate
        let inS = kAudioDevicePropertyScopeInput, main = kAudioObjectPropertyElementMain
        var mVal: UInt32 = 0
        let hasMute = audioProp(defID, kAudioDevicePropertyMute, scope: inS, elem: main, into: &mVal) || audioProp(defID, kAudioDevicePropertyMute, scope: inS, elem: 1, into: &mVal)
        var vol: Float32 = -1
        let hasVol = audioProp(defID, kAudioHardwareServiceDeviceProperty_VirtualMainVolume, scope: inS, elem: main, into: &vol)
            || audioProp(defID, kAudioDevicePropertyVolumeScalar, scope: inS, elem: main, into: &vol)
            || audioProp(defID, kAudioDevicePropertyVolumeScalar, scope: inS, elem: 1, into: &vol)
        return InputDeviceInfo(id: defID, name: name, isVirtual: isVirt, isMuted: hasMute && mVal != 0, volume: hasVol ? vol : nil)
    }

    nonisolated static func deadMicNotice(for info: InputDeviceInfo?) -> String {
        guard let info, !info.name.isEmpty else { return "No audio from mic — check Input / Mic Settings" }
        if info.isMuted || info.isZeroVolume { return "\(info.name) is muted (0% input)" }
        return info.isVirtual ? "No audio from \(info.name) (virtual) — check Input / Mic Settings" : "No audio from \(info.name) — check Input / Mic Settings"
    }

    nonisolated static func deadMicWatchdogDecision(ticks: Int, retried: Bool, maxPeakDB: Float, wavPeak: Int32) -> DeadMicDecision {
        guard maxPeakDB <= -115 && wavPeak == 0 else { return .ok }
        if !retried && ticks == 5 { return .retry }
        return (retried && ticks == 7) ? .fail : .ok
    }

    private static func playDeadMicAlert() { if NSSound(named: "Basso")?.play() != true { NSSound.beep() } }

    private func failDeadMic(curMic: AVAudioRecorder?, inputInfo: InputDeviceInfo?) {
        curMic?.stop(); if curMic == nil || recorder === curMic { recorder = nil }; micLevel = 0
        try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false); Self.playDeadMicAlert()
        if Self.isExecutableStaleOnDisk() { phase = .relaunchNeeded }
        else { noticeIsInputIssue = true; phase = .notice(Self.deadMicNotice(for: inputInfo)) }
    }

    /// Live 200ms metering + dead-mic watchdog: auto-recovers once at 1.0s, alerts audibly + names input device if still dead at +1.4s.
    private func startLiveMicWatchdog(mic: AVAudioRecorder, wav: URL, generation: UInt64) {
        meterTask?.cancel(); maxSessionPeakDB = -160; minSessionAvgDB = 0
        meterTask = Task { [weak self] in
            var curMic = mic, curWav = wav, ticks = 0, retried = false
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(200))
                guard !Task.isCancelled, let self, self.sessionGeneration == generation, !self.stopping, self.recorder === curMic else { return }
                curMic.updateMeters()
                let db = curMic.peakPower(forChannel: 0), avg = curMic.averagePower(forChannel: 0)
                if db > self.maxSessionPeakDB { self.maxSessionPeakDB = db }
                if self.minSessionAvgDB >= 0 || avg < self.minSessionAvgDB { self.minSessionAvgDB = avg }
                self.micLevel = max(0, min(1, (db + 60) / 55)); ticks += 1
                guard ((!retried && ticks == 5) || (retried && ticks == 7)), self.maxSessionPeakDB <= -115 else { continue }
                if !retried && Self.isExecutableStaleOnDisk() { self.failDeadMic(curMic: curMic, inputInfo: nil); return }
                switch Self.deadMicWatchdogDecision(ticks: ticks, retried: retried, maxPeakDB: self.maxSessionPeakDB, wavPeak: Self.wavAudioStats(wavURL: curWav).peak) {
                case .ok: continue
                case .retry:
                    retried = true; ticks = 0; let prevWav = curWav
                    curMic.stop(); if self.recorder === curMic { self.recorder = nil }
                    _ = MacWakeWordListener.shared.pauseForDictation()
                    try? await Task.sleep(for: .milliseconds(120))
                    guard !Task.isCancelled, self.sessionGeneration == generation, !self.stopping, self.isListening else { return }
                    let nextWav = self.recordingsDir.appendingPathComponent("rec-\(Int64(Date().timeIntervalSince1970 * 1000)).wav")
                    guard let nextMic = self.makeRecorder(for: nextWav) else {
                        try? FileManager.default.removeItem(at: nextWav)
                        let info = await Task.detached(priority: .userInitiated) { Self.currentInputDeviceInfo() }.value
                        guard !Task.isCancelled, self.sessionGeneration == generation else { return }
                        self.failDeadMic(curMic: nil, inputInfo: info); return
                    }
                    curMic = nextMic; curWav = nextWav; self.recorder = nextMic; self.activeWavURL = nextWav
                    self.maxSessionPeakDB = -160; self.minSessionAvgDB = 0
                    try? nextWav.path.write(to: self.activeMarkerURL, atomically: true, encoding: .utf8)
                    if Self.wavAudioStats(wavURL: prevWav).peak == 0 { try? FileManager.default.removeItem(at: prevWav) }
                case .fail:
                    curMic.stop(); if self.recorder === curMic { self.recorder = nil }
                    let info = await Task.detached(priority: .userInitiated) { Self.currentInputDeviceInfo() }.value
                    guard !Task.isCancelled, self.sessionGeneration == generation else { return }
                    self.failDeadMic(curMic: nil, inputInfo: info); return
                }
            }
        }
    }

    /// Parse RIFF `fmt ` sample rate and `data` chunk bounds (AVAudioRecorder writes a 4,008-byte `FLLR` chunk before `data`).
    nonisolated static func wavHeaderInfo(_ data: Data) -> (dataOffset: Int, dataLength: Int, sampleRate: Int) {
        guard data.count >= 12, data[0] == 0x52, data[1] == 0x49, data[2] == 0x46, data[3] == 0x46 else {
            let off = min(44, data.count); return (off, max(0, data.count - off), 16_000)
        }
        var sampleRate = 16_000, i = 12
        while i + 8 <= data.count {
            let b0 = data[i], b1 = data[i + 1], b2 = data[i + 2], b3 = data[i + 3]
            let csz = Int(UInt32(data[i + 4]) | (UInt32(data[i + 5]) << 8) | (UInt32(data[i + 6]) << 16) | (UInt32(data[i + 7]) << 24))
            if b0 == 0x66 && b1 == 0x6d && b2 == 0x74 && b3 == 0x20, i + 16 <= data.count {
                let sr = Int(UInt32(data[i + 12]) | (UInt32(data[i + 13]) << 8) | (UInt32(data[i + 14]) << 16) | (UInt32(data[i + 15]) << 24))
                if sr >= 8_000 && sr <= 96_000 { sampleRate = sr }
            } else if b0 == 0x64 && b1 == 0x61 && b2 == 0x74 && b3 == 0x61 {
                let rem = max(0, data.count - (i + 8)); return (i + 8, csz > 0 ? min(csz, rem) : rem, sampleRate)
            }
            if csz < 0 { break }; i += 8 + csz + (csz & 1)
        }
        let off = min(44, data.count); return (off, max(0, data.count - off), sampleRate)
    }
    nonisolated static func wavDataOffset(_ data: Data) -> Int { wavHeaderInfo(data).dataOffset }

    private nonisolated static func computeAudioStats(count: Int, sampleRate: Int, sampleAt: (Int) -> Int16) -> AudioStats {
        let sr = max(1, sampleRate)
        let empty = AudioStats(sampleCount: 0, sampleRate: sr, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0)
        guard count > 0 else { return empty }
        var sum: Int64 = 0; for i in 0..<count { sum += Int64(sampleAt(i)) }
        let mean = Double(sum) / Double(count), frameLen = max(1, sr / 50), inv = 1.0 / 32768.0
        var peak: Int32 = 0, sumSq = 0.0, activeSamples = 0, speechFrames = 0, curRun = 0, maxRun = 0, fSq = 0.0, fPeak: Int32 = 0, fCount = 0
        var frameRms: [Double] = []; frameRms.reserveCapacity(count / frameLen + 1)
        for i in 0..<count {
            let dv = abs(Double(sampleAt(i)) - mean), v = Int32(dv.rounded())
            if v > peak { peak = v }; if v >= 160 { activeSamples += 1 }
            let f = dv * inv, sq = f * f; sumSq += sq; fSq += sq; if v > fPeak { fPeak = v }; fCount += 1
            if fCount == frameLen {
                let fr = sqrt(fSq / Double(fCount)); frameRms.append(fr)
                if fr >= 0.0055 && fPeak >= 420 { speechFrames += 1; curRun += 1; if curRun > maxRun { maxRun = curRun } } else { curRun = 0 }
                fSq = 0; fPeak = 0; fCount = 0
            }
        }
        if fCount >= max(1, frameLen / 2) {
            let fr = sqrt(fSq / Double(fCount)); frameRms.append(fr)
            if fr >= 0.0055 && fPeak >= 420 { speechFrames += 1; curRun += 1; if curRun > maxRun { maxRun = curRun } }
        }
        var floorRms = 0.0, p90Rms = 0.0, topRms = 0.0
        if !frameRms.isEmpty {
            let sorted = frameRms.sorted()
            floorRms = sorted[min(sorted.count - 1, sorted.count * 15 / 100)]
            p90Rms = sorted[min(sorted.count - 1, sorted.count * 90 / 100)]
            topRms = sorted[sorted.count - 1]
        }
        return AudioStats(sampleCount: count, sampleRate: sr, durationSeconds: Double(count) / Double(sr), peak: peak, rms: sqrt(sumSq / Double(count)), activeSamples: activeSamples, speechFrames: speechFrames, maxSpeechRun: maxRun, noiseFloorRms: floorRms, p90FrameRms: p90Rms, maxFrameRms: topRms)
    }
    nonisolated static func analyzePCM(samples: [Int16], sampleRate: Int = 16_000) -> AudioStats { computeAudioStats(count: samples.count, sampleRate: sampleRate) { samples[$0] } }
    nonisolated static func wavAudioStats(wavURL: URL) -> AudioStats {
        let zero = AudioStats(sampleCount: 0, sampleRate: 16_000, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0)
        guard let data = try? Data(contentsOf: wavURL, options: .mappedIfSafe), data.count > 44 else { return zero }
        let info = wavHeaderInfo(data), n = max(0, info.dataLength / 2)
        guard n > 0 else { return AudioStats(sampleCount: 0, sampleRate: info.sampleRate, durationSeconds: 0, peak: 0, rms: 0, activeSamples: 0, speechFrames: 0, maxSpeechRun: 0, noiseFloorRms: 0, p90FrameRms: 0, maxFrameRms: 0) }
        return data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return zero }
            let ptr = base.advanced(by: info.dataOffset)
            return computeAudioStats(count: n, sampleRate: info.sampleRate) { Int16(littleEndian: ptr.loadUnaligned(fromByteOffset: $0 * 2, as: Int16.self)) }
        }
    }
    nonisolated static func isSilentAudio(_ stats: AudioStats) -> Bool {
        if stats.durationSeconds < 0.35 || stats.peak < 420 || stats.speechFrames < 4 || stats.maxSpeechRun < 4 || (stats.rms < 0.0022 && stats.speechFrames < 6) { return true }
        let crest = Double(stats.peak) / max(1.0, stats.rms * 32768.0)
        if stats.durationSeconds >= 0.8 && stats.rms < 0.045 && crest >= 2.3
            && stats.p90FrameRms < max(0.0055, stats.noiseFloorRms * 1.65)
            && stats.maxFrameRms < max(0.008, stats.noiseFloorRms * 2.2) { return true }
        return false
    }
    nonisolated static func isSilentAudio(samples: [Int16], sampleRate: Int = 16_000) -> Bool { isSilentAudio(analyzePCM(samples: samples, sampleRate: sampleRate)) }
    nonisolated static func isSilentAudio(wavURL: URL) -> Bool { isSilentAudio(wavAudioStats(wavURL: wavURL)) }
    nonisolated static func hasSpeechEnergy(wavURL: URL) -> Bool { !isSilentAudio(wavURL: wavURL) }
    private nonisolated static func loadWavAudioStats(_ wav: URL) async -> AudioStats {
        let size = (try? FileManager.default.attributesOfItem(atPath: wav.path)[.size] as? Int) ?? 0
        return size <= 524_288 ? wavAudioStats(wavURL: wav) : await Task.detached(priority: .userInitiated) { wavAudioStats(wavURL: wav) }.value
    }
    nonisolated static func transcriptionTimeouts(durationSeconds: Double) -> (noPartialSeconds: Double, maxSeconds: Double) {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return (6.0, 28.0) }
        if dur <= VoiceChunker.chunkThresholdSeconds {
            return (min(10.0, max(6.0, dur * 0.2)), min(75.0, max(30.0, dur * 1.4 + 14.0)))
        }
        return (10.0, 75.0)
    }

    nonisolated static func perChunkTranscriptionBudget(durationSeconds: Double) -> Double {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return 35.0 }
        return min(95.0, max(45.0, dur * 1.6 + 22.0))
    }

    nonisolated static func overallTranscriptionBudget(durationSeconds: Double) -> Double {
        let dur = max(0, durationSeconds)
        if dur <= 15.0 { return 35.0 }
        if dur <= VoiceChunker.chunkThresholdSeconds {
            return perChunkTranscriptionBudget(durationSeconds: dur)
        }
        let estimatedChunks = max(2, Int(ceil(dur / VoiceChunker.targetChunkSeconds)))
        return Double(estimatedChunks) * 95.0 + 30.0
    }

    /// On-device Apple SFSpeechRecognizer file fallback with capped no-partial/overall timeouts and instant Esc cancellation.
    private func appleSpeechFallback(wav: URL, durationSeconds: Double, maxSeconds: Double? = nil) async -> String? {
        guard !Task.isCancelled, SFSpeechRecognizer.authorizationStatus() == .authorized,
              let rec = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer(), rec.isAvailable else { return nil }
        let caps = Self.transcriptionTimeouts(durationSeconds: durationSeconds)
        let capMax = max(2.0, min(caps.maxSeconds, maxSeconds ?? caps.maxSeconds)), capNoPartial = min(4.0, caps.noPartialSeconds, capMax)
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (cont: CheckedContinuation<String?, Never>) in
                guard !Task.isCancelled else { cont.resume(returning: nil); return }
                let req = SFSpeechURLRecognitionRequest(url: wav); req.shouldReportPartialResults = true
                if rec.supportsOnDeviceRecognition { req.requiresOnDeviceRecognition = true }
                var resumed = false, best = "", noPartialWork: DispatchWorkItem?, maxWork: DispatchWorkItem?
                let finish: @MainActor (String?) -> Void = { [weak self] val in
                    guard !resumed else { return }; resumed = true
                    noPartialWork?.cancel(); noPartialWork = nil; maxWork?.cancel(); maxWork = nil
                    self?.invalidateTimeouts(); self?.speechTask = nil; self?.speechFinish = nil
                    cont.resume(returning: val)
                }
                self.speechFinish = finish
                self.speechTask = rec.recognitionTask(with: req) { res, err in
                    let text = res?.bestTranscription.formattedString ?? "", done = err != nil || res?.isFinal == true
                    DispatchQueue.main.async { MainActor.assumeIsolated {
                        if !text.isEmpty { best = text; noPartialWork?.cancel(); noPartialWork = nil }
                        if done { finish(best.isEmpty ? nil : best) }
                    } }
                }
                let noPartial = DispatchWorkItem { [weak self] in MainActor.assumeIsolated { self?.speechTask?.cancel(); finish(best.isEmpty ? nil : best) } }
                let maxCap = DispatchWorkItem { [weak self] in MainActor.assumeIsolated { self?.speechTask?.cancel(); finish(best.isEmpty ? nil : best) } }
                noPartialWork = noPartial; maxWork = maxCap; self.activeTimeouts.append(contentsOf: [noPartial, maxCap])
                DispatchQueue.main.asyncAfter(deadline: .now() + capNoPartial, execute: noPartial)
                DispatchQueue.main.asyncAfter(deadline: .now() + capMax, execute: maxCap)
            }
        } onCancel: { Task { @MainActor [weak self] in self?.cancelActiveSpeechTask() } }
    }

    private func runColdStt(wav: URL, timeoutSeconds: Double) async -> (Bool, String) {
        guard !Task.isCancelled else { return (false, "") }
        let command = Process(); process = command
        final class Guard: @unchecked Sendable { let lock = NSLock(); var cancelled = false; var isDead: Bool { lock.withLock { cancelled } }; func markDead() { lock.withLock { cancelled = true } } }
        let g = Guard(), killCmd: @Sendable () -> Void = { g.markDead(); WarmParakeetWorker.killProcess(command) }
        let cmdTimeout = DispatchWorkItem(block: killCmd)
        activeTimeouts.append(cmdTimeout); DispatchQueue.main.asyncAfter(deadline: .now() + max(2.0, timeoutSeconds), execute: cmdTimeout)
        defer { cmdTimeout.cancel(); if process === command { process = nil } }
        let path = IdeStore.shared.loginPath, sttExe = stt, wavPath = wav.path
        return await withTaskCancellationHandler {
            await Task.detached {
                guard !g.isDead else { return (false, "") }
                return IdeStore.runSync(sttExe, [wavPath], cwd: NSHomeDirectory(), pathEnv: path, mergeStderr: false, process: command)
            }.value
        } onCancel: { killCmd() }
    }

    func runTranscription(wav: URL, stats: AudioStats, budgetOverride: Double? = nil) async -> (text: String, failed: Bool) {
        guard !Self.isSilentAudio(stats), !Task.isCancelled else { return ("", false) }
        let caps = Self.transcriptionTimeouts(durationSeconds: stats.durationSeconds)
        let budget = max(2.0, budgetOverride ?? Self.perChunkTranscriptionBudget(durationSeconds: stats.durationSeconds))
        let deadline = ProcessInfo.processInfo.systemUptime + budget
        let rem: () -> Double = { max(0, deadline - ProcessInfo.processInfo.systemUptime) }
        let nonEmpty = { (s: String?) -> String? in let t = s?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""; return t.isEmpty ? nil : t }
        var hadError = false
        switch route {
        case .local:
            let warmCap = min(caps.maxSeconds, max(16.0, budget * 0.65), rem())
            let warmRes = await warm.transcribe(wav.path, timeoutSeconds: warmCap)
            guard !Task.isCancelled else { return ("", false) }
            if let warmText = nonEmpty(warmRes) { return (warmText, false) }
            if warmRes != nil { return ("", false) } // Clean empty decode from primary Parakeet: never cascade.
            hadError = true
            warm.cancelInFlight(rewarm: false)
            if !Task.isCancelled {
                let coldBudget = min(caps.maxSeconds, max(18.0, rem()))
                let (ok, text) = await runColdStt(wav: wav, timeoutSeconds: coldBudget)
                guard !Task.isCancelled else { return ("", false) }
                warm.restart(); if ok { return (nonEmpty(text) ?? "", false) }
            }
            if IdeStore.shared.node != nil, settings.vmInstalled != false, rem() >= 2.0, !Task.isCancelled {
                let vmRes = await IdeStore.shared.transcribeVoice(wav, timeout: min(45.0, rem()))
                guard !Task.isCancelled else { return ("", false) }
                if let vmText = nonEmpty(vmRes) { return (vmText, false) }; if vmRes != nil { return ("", false) }; hadError = true
            }
            if rem() >= 1.5, !Task.isCancelled, let appleText = nonEmpty(await appleSpeechFallback(wav: wav, durationSeconds: stats.durationSeconds, maxSeconds: rem())) { return (appleText, false) }
            return ("", hadError)
        case .vm:
            let vmRes = await IdeStore.shared.transcribeVoice(wav, timeout: min(caps.maxSeconds, rem()))
            guard !Task.isCancelled else { return ("", false) }
            if let vmText = nonEmpty(vmRes) { return (vmText, false) }; if vmRes != nil { return ("", false) }; hadError = true
            if localReady, rem() >= 2.0, !Task.isCancelled {
                let localRes = await warm.transcribe(wav.path, timeoutSeconds: min(caps.maxSeconds, rem()))
                guard !Task.isCancelled else { return ("", false) }
                if let localText = nonEmpty(localRes) { return (localText, false) }; if localRes != nil { return ("", false) }; hadError = true
            }
            if rem() >= 1.5, !Task.isCancelled, let appleText = nonEmpty(await appleSpeechFallback(wav: wav, durationSeconds: stats.durationSeconds, maxSeconds: rem())) { return (appleText, false) }
            return ("", hadError)
        }
    }

    private func handleEmptyTranscript(wav: URL, destination: Target, stats: AudioStats, failed: Bool, silent: Bool, allowAlert: Bool = false, inputInfo: InputDeviceInfo? = nil) {
        stopping = false; process = nil; transcribingProgress = ""; invalidateTimeouts(); try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false)
        if failed { warm.cancelInFlight(rewarm: localReady) }
        if stats.peak == 0 && stats.sampleCount >= 16_000 {
            if allowAlert { Self.playDeadMicAlert() }
            if Self.isExecutableStaleOnDisk() { phase = .relaunchNeeded }
            else {
                noticeIsInputIssue = true; phase = .notice(Self.deadMicNotice(for: inputInfo))
                if inputInfo == nil {
                    let gen = sessionGeneration
                    Task { [weak self] in
                        let live = await Task.detached(priority: .utility) { Self.currentInputDeviceInfo() }.value
                        guard let self, self.sessionGeneration == gen, case .notice = self.phase, self.noticeIsInputIssue else { return }
                        self.phase = .notice(Self.deadMicNotice(for: live))
                    }
                }
            }
            return
        }
        if !silent && failed && (stats.sampleCount >= 9_600 || stats.durationSeconds >= 0.6) { phase = .retry(wav, destination) }
        else { if stats.sampleCount < 9_600 && stats.durationSeconds < 0.6 { try? FileManager.default.removeItem(at: wav) }; resetToIdle() }
    }

    @discardableResult
    func applyTranscriptionResultIfCurrent(_ rawText: String, destination: Target, generation: UInt64, persistHistory: Bool = true) -> Bool {
        guard sessionGeneration == generation else { return false }
        let words = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { resetToIdle(); return false }
        activeWavURL = nil; lastTranscript = words
        if persistHistory { saveTranscript(words, target: destination) }
        let submitQB = autoSubmitQuickBar; autoSubmitQuickBar = false
        let destDraftKey = composerDraftKey; composerDraftKey = nil
        switch destination {
        case .composer: IdeStore.shared.appendDictatedText(words, forKey: destDraftKey); resetToIdle()
        case .idea: Self.append(words, to: &IdeStore.shared.idea); resetToIdle()
        case .quickBar: Self.append(words, to: &QuickBar.shared.text); resetToIdle(); if submitQB { QuickBar.shared.send() }
        case .dictate: deliver(words)
        }
        return true
    }

    func transcribeFileForControl(_ wav: URL, destination: Target, maxBudgetOverride: Double? = nil, persistHistory: Bool = false, backend: (@Sendable (URL, AudioStats) async -> (text: String, failed: Bool))? = nil) async {
        work?.cancel(); cancelTranscriptionWork(); sessionGeneration &+= 1; let gen = sessionGeneration
        stopping = false; target = destination; activeWavURL = wav
        let stats = await Self.loadWavAudioStats(wav)
        guard !Task.isCancelled, sessionGeneration == gen else { return }
        if Self.isSilentAudio(stats) { handleEmptyTranscript(wav: wav, destination: destination, stats: stats, failed: false, silent: true, allowAlert: false); return }
        phase = .transcribing
        let job: Task<Void, Never> = Task { [weak self] in _ = await self?.transcribe(destination, wav: wav, generation: gen, stats: stats, maxBudgetOverride: maxBudgetOverride, persistHistory: persistHistory, customBackend: backend) }
        work = job; await job.value
    }

    private func transcribe(_ destination: Target, wav: URL?, generation: UInt64, stats precomputed: AudioStats? = nil, maxBudgetOverride: Double? = nil, persistHistory: Bool = true, customBackend: (@Sendable (URL, AudioStats) async -> (text: String, failed: Bool))? = nil) async {
        guard !Task.isCancelled, sessionGeneration == generation else { return }
        guard let wav else { resetToIdle(); return }
        let stats: AudioStats
        if let precomputed { stats = precomputed } else {
            stats = await Task.detached(priority: .userInitiated) { Self.wavAudioStats(wavURL: wav) }.value
            guard !Task.isCancelled, sessionGeneration == generation else { return }
        }
        if Self.isSilentAudio(stats) { handleEmptyTranscript(wav: wav, destination: destination, stats: stats, failed: false, silent: true, allowAlert: customBackend == nil && persistHistory); return }
        let budget = max(0.05, maxBudgetOverride ?? Self.overallTranscriptionBudget(durationSeconds: stats.durationSeconds))
        final class TimeoutFlag: @unchecked Sendable { let lock = NSLock(); var fired = false; var didFire: Bool { lock.withLock { fired } }; func mark() { lock.withLock { fired = true } } }
        let tf = TimeoutFlag()
        let hardCap = DispatchWorkItem { [weak self] in
            tf.mark()
            MainActor.assumeIsolated { guard let self, self.sessionGeneration == generation else { return }; self.cancelTranscriptionWork(); self.work?.cancel() }
        }
        activeTimeouts.append(hardCap); DispatchQueue.main.asyncAfter(deadline: .now() + budget, execute: hardCap)
        let result = await transcribeAudio(wav: wav, stats: stats, trackProgress: true, customBackend: customBackend)
        hardCap.cancel(); activeTimeouts.removeAll { $0 === hardCap }
        let timedOut = tf.didFire
        guard sessionGeneration == generation else { return }
        if timedOut { handleEmptyTranscript(wav: wav, destination: destination, stats: stats, failed: true, silent: false); return }
        guard !Task.isCancelled else { return }
        process = nil; transcribingProgress = ""; try? FileManager.default.removeItem(at: activeMarkerURL); setDictatingLock(false)
        let words = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if words.isEmpty { handleEmptyTranscript(wav: wav, destination: destination, stats: stats, failed: result.failed, silent: false); return }
        _ = applyTranscriptionResultIfCurrent(words, destination: destination, generation: generation, persistHistory: persistHistory)
    }

    private func saveTranscript(_ words: String, target: Target) {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000), targetName = target.rawValue
        // Persist locally first (works 100% offline) so transcripts are never lost when clipboard is overwritten.
        Task.detached(priority: .utility) {
            let dir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive"), file = dir.appendingPathComponent("transcripts.jsonl")
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            guard var line = safeJSONString(["at": nowMs, "target": targetName, "text": words]) else { return }
            line.append("\n"); let data = Data(line.utf8)
            if FileManager.default.fileExists(atPath: file.path), let handle = try? FileHandle(forWritingTo: file) {
                defer { try? handle.close() }; _ = try? handle.seekToEnd(); try? handle.write(contentsOf: data)
            } else { FileManager.default.createFile(atPath: file.path, contents: data, attributes: [.posixPermissions: 0o600]) }
        }
        let title = String((words.split(whereSeparator: \.isNewline).first.map(String.init) ?? words).prefix(80))
        Task {
            if await IdeStore.shared.api("POST", "/api/objects", body: ["kind": "transcript", "status": "saved", "title": title, "data": ["text": words, "target": targetName, "at": nowMs]]) != nil {
                IdeStore.shared.refreshState()
            }
        }
    }

    static func append(_ words: String, to text: inout String) { text += (text.last?.isWhitespace == false ? " " : "") + words }

    func openSettings() {
        guard IdeStore.shared.node != nil else { phase = .notice("Connect Hive Server"); return }
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }; IdeStore.shared.openApp("parakeet-voice")
    }

    func openMicSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") { NSWorkspace.shared.open(u) }
    }
    func openInputSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let u = URL(string: "x-apple.systempreferences:com.apple.Sound-Settings.extension"), NSWorkspace.shared.open(u) { return }
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") { NSWorkspace.shared.open(u) }
    }

    func installLocal(for requested: Target? = nil) {
        guard !installing else { return }
        installing = true
        if let requested { target = requested } else if target == nil { target = .composer }
        phase = .installing; installEscMonitors()
        Task {
            let ok = await Task.detached { [path = IdeStore.shared.loginPath] in
                let bins = [IdeStore.hiveBin, "/Applications/Hive.app/Contents/MacOS/hive"]
                let hive = bins.first(where: FileManager.default.isExecutableFile(atPath:)) ?? "hive"
                return IdeStore.runSync("/usr/bin/env", [hive, "addon", "install", "parakeet-voice"], cwd: NSHomeDirectory(), pathEnv: path).0
            }.value
            installing = false
            if ok && localReady { warm.warmup() }
            guard phase == .installing, target != nil else { return }
            phase = .notice(ok && localReady ? (settings.runOn == "vm" ? "Ready — select Local" : "Parakeet ready & warming in RAM") : "Install failed")
        }
    }

    private static func canPasteIntoFrontApp() -> Bool {
        func ax(_ el: AXUIElement, _ attr: String) -> CFTypeRef? { var v: CFTypeRef?; return AXUIElementCopyAttributeValue(el, attr as CFString, &v) == .success ? v : nil }
        if let raw = ax(AXUIElementCreateSystemWide(), kAXFocusedUIElementAttribute), CFGetTypeID(raw) == AXUIElementGetTypeID() {
            let el = raw as! AXUIElement
            if ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"].contains((ax(el, kAXRoleAttribute) as? String) ?? "") { return true }
            var settable: DarwinBoolean = false
            if (AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &settable) == .success && settable.boolValue) || ax(el, "AXEditableAncestor") != nil { return true }
        }
        // Electron/Chromium/WebView apps (Antigravity, VS Code, Chrome) return -25204/-25212 for AX focused element,
        // so fall back to the frontmost app's Edit -> Paste (⌘V) menu state (enabled when pasteable, disabled on Finder/read-only pages).
        guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
              let mb = ax(AXUIElementCreateApplication(pid), kAXMenuBarAttribute), CFGetTypeID(mb) == AXUIElementGetTypeID(),
              let bar = ax(mb as! AXUIElement, kAXChildrenAttribute) as? [AXUIElement] else { return true }
        for m in bar {
            guard let menu = (ax(m, kAXChildrenAttribute) as? [AXUIElement])?.first, let arr = ax(menu, kAXChildrenAttribute) as? [AXUIElement] else { continue }
            for it in arr where (ax(it, kAXMenuItemCmdCharAttribute) as? String)?.uppercased() == "V" && ((ax(it, kAXMenuItemCmdModifiersAttribute) as? Int) ?? 0) == 0 {
                if let ok = ax(it, kAXEnabledAttribute) as? Bool { return ok }
            }
        }
        return true
    }

    private func deliver(_ words: String) {
        guard settings.autoPaste, AXIsProcessTrusted() else { copyManually(words); return }
        let board = NSPasteboard.general
        let saved: [NSPasteboardItem] = settings.copyClipboard ? [] : (board.pasteboardItems ?? []).map { item in
            let snap = NSPasteboardItem()
            for type in item.types { if let data = item.data(forType: type) { snap.setData(data, forType: type) } }
            return snap
        }
        // Populate pasteboard first so macOS enables Edit -> Paste even if the clipboard started empty.
        guard copy(words) else { return }
        guard Self.canPasteIntoFrontApp() else { finish("Copied to clipboard"); return }
        if !settings.copyClipboard {
            let count = board.changeCount
            // Keep transcript on clipboard for 15s (not 0.7s) so manual ⌘V always rescues it if an app drops synthetic paste.
            DispatchQueue.main.asyncAfter(deadline: .now() + 15.0) {
                guard board.changeCount == count else { return }; board.clearContents(); if !saved.isEmpty { board.writeObjects(saved) }
            }
        }
        let gen = sessionGeneration; finish(settings.copyClipboard ? "Pasted & copied" : "Pasted")
        // Brief 45ms pasteboard settle so Chromium/Electron/Antigravity textboxes always read the new clipboard before ⌘V.
        deliverTask?.cancel()
        deliverTask = Task {
            try? await Task.sleep(for: .milliseconds(45)); guard !Task.isCancelled, self.sessionGeneration == gen else { return }
            if let down = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: true), let up = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: false) {
                down.flags = .maskCommand; up.flags = .maskCommand
                down.post(tap: .cghidEventTap); try? await Task.sleep(for: .milliseconds(15)); up.post(tap: .cghidEventTap)
            }
        }
    }

    func copyManually(_ words: String) {
        if copy(words) {
            if target == nil { target = .dictate; if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .done("Copied to clipboard")) }
            finish("Copied to clipboard")
        }
    }

    private func copy(_ words: String) -> Bool {
        let board = NSPasteboard.general; board.clearContents()
        let ok = board.setString(words, forType: .string); if !ok { phase = .manual(words) }; return ok
    }

    private func finish(_ label: String) {
        phase = .done(label); let gen = sessionGeneration
        work = Task { try? await Task.sleep(for: .seconds(2.0)); if !Task.isCancelled, self.sessionGeneration == gen { cancel() } }
    }
}

struct VoiceMic: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared
    var body: some View {
        let active = voice.target == target
        if active && (voice.phase == .transcribing || voice.phase == .starting) {
            Button { voice.cancelTranscription() } label: { Spinner().frame(width: 30, height: 30).contentShape(Rectangle()) }
                .buttonStyle(HandPlain()).handCursor().help("Cancel transcription (Esc)")
        } else {
            let listening = active && voice.isListening
            IconButton(icon: listening ? "stop.circle.fill" : "mic", help: listening ? "Stop dictation" : "Dictate", on: listening) { voice.toggle(target) }
                .disabled(active && voice.phase == .installing)
        }
    }
}

struct VoiceStatus: View {
    let target: VoiceEngine.Target
    var docked = false
    @ObservedObject private var voice = VoiceEngine.shared
    @State private var dismissedLocalBanner = false
    private var pill: Bool { target == .dictate }

    var body: some View {
        if target == .composer && voice.target != target && !voice.localReady && !dismissedLocalBanner {
            HStack(spacing: 8) {
                Image(systemName: "arrow.down.circle").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.honey)
                Text("Dictate offline on this Mac").font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                Button("Download local transcription model (~640 MB)") { voice.installLocal(for: .composer) }
                    .font(inter(12, .semibold)).foregroundStyle(Ink.honey).buttonStyle(HandPlain()).handCursor()
                Spacer(minLength: 0)
                Button { dismissedLocalBanner = true } label: {
                    Image(systemName: "xmark").font(.system(size: 9.5, weight: .bold)).foregroundStyle(Ink.faint)
                        .frame(width: 20, height: 20).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).help("Hide")
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
            .padding(.horizontal, docked ? 18 : 0).padding(.top, docked ? 8 : 0)
        } else if voice.target == target && voice.phase != .idle {
            HStack(spacing: 9) {
                switch voice.phase {
                case .idle: EmptyView()
                case .starting:
                    Spinner()
                    Text("Starting mic…")
                case .listening(let start):
                    HStack(spacing: 2) {
                        let lvl = CGFloat(voice.micLevel)
                        ForEach(0..<3, id: \.self) { i in
                            let h = max(4, min(14, 4 + lvl * (i == 1 ? 12 : 8)))
                            RoundedRectangle(cornerRadius: 1.5).fill(lvl > 0.04 ? Color.red : Ink.faint).frame(width: 2.5, height: h)
                        }
                    }.frame(height: 14).animation(.easeOut(duration: 0.15), value: voice.micLevel)
                    TimelineView(.periodic(from: start, by: 1)) { tick in
                        let seconds = max(0, Int(tick.date.timeIntervalSince(start)))
                        Text(String(format: "%d:%02d", seconds / 60, seconds % 60)).monospacedDigit()
                    }
                    let armed = voice.escArmedUntil.map { $0 > Date() } ?? false
                    Text(armed ? "Esc again to discard" : (pill ? "Listening (fn)" : target == .quickBar ? "Listening (fn+Shift to send)" : "Listening"))
                        .foregroundStyle(armed ? Ink.honey : Ink.text)
                case .transcribing:
                    Spinner()
                    Text(voice.transcribingProgress.isEmpty ? "Transcribing…" : voice.transcribingProgress)
                    Button { voice.cancelTranscription() } label: {
                        Text("Esc").font(mono(10.5)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 2)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Cancel transcription (Esc)")
                case .installing:
                    Spinner()
                    Text("Downloading voice model (~640 MB)…")
                case .micDenied:
                    Text(pill ? "Allow mic in Settings" : "Allow mic in System Settings").foregroundStyle(Ink.muted)
                    Button(pill ? "Open Settings" : "Open Mic Settings") { voice.openMicSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .relaunchNeeded:
                    Text("Hive updated — relaunch for mic").foregroundStyle(Ink.muted)
                    Button("Relaunch") { voice.relaunchInstalledApp() }.foregroundStyle(Ink.honey).fixedSize()
                case .notice(let note):
                    Text(note).foregroundStyle(Ink.muted)
                    if !voice.noticeIsInputIssue && !voice.localReady {
                        Button(pill ? "Download" : "Download (~640 MB)") { voice.installLocal() }
                            .help("Download local voice model (~640 MB)").foregroundStyle(Ink.honey).fixedSize()
                    }
                    Button(voice.noticeIsInputIssue ? (pill ? "Input Settings" : "Sound Input") : (pill ? "Settings" : "Voice Settings")) {
                        if voice.noticeIsInputIssue { voice.openInputSettings() } else { voice.openSettings() }
                    }.foregroundStyle(Ink.honey).fixedSize()
                case .done(let label):
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Ink.good)
                    Text(label).fixedSize()
                case .manual(let words):
                    Text("Saved — couldn’t copy").foregroundStyle(Ink.muted)
                    Button("Copy") { voice.copyManually(words) }.foregroundStyle(Ink.honey).fixedSize()
                case .retry(let wav, let dest):
                    Text("Audio saved — retry?").foregroundStyle(Ink.muted)
                    Button("Retry") { voice.retry(wav, destination: dest) }.foregroundStyle(Ink.honey).fixedSize()
                }
                if !pill || !voice.phase.hidesClose {
                    Button { voice.cancelAll() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.muted)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.help(voice.phase == .installing ? "Hide" : "Cancel (Esc)")
                }
            }
            .buttonStyle(HandPlain()).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
            .padding(.horizontal, pill ? 16 : (docked ? 18 : 16)).padding(.top, docked ? 8 : 0).padding(.bottom, target == .quickBar ? 12 : 0)
            .onAppear { if target == .quickBar { QuickBar.shared.resize() } }
            .onDisappear { if target == .quickBar { QuickBar.shared.resize() } }
        }
    }
}

private final class VoicePillPanel: QuickBarPanel, VoiceOverlayExemptPanel {
    override var canBecomeKey: Bool { false }
    private var draggedCenter: NSPoint?
    private var dragDownScreen: NSPoint?
    private var dragStartOrigin: NSPoint?
    private var didDrag = false

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 260, height: 44), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isFloatingPanel = true; becomesKeyOnlyIfNeeded = true; hidesOnDeactivate = false; isMovable = true; isMovableByWindowBackground = false
        isOpaque = false; backgroundColor = .clear; hasShadow = true
        contentView = FirstClickHostingView(rootView: VoiceStatus(target: .dictate).frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong)).preferredColorScheme(.dark))
    }

    override func cancelOperation(_ sender: Any?) { _ = VoiceEngine.shared.handleEscape(eventTimestamp: NSApp.currentEvent?.timestamp) }
    override func keyDown(with event: NSEvent) {
        if VoiceEngine.isCancelKey(keyCode: event.keyCode, flags: event.modifierFlags),
           VoiceEngine.shared.handleEscape(eventTimestamp: event.timestamp) { return }
        super.keyDown(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown: dragDownScreen = NSEvent.mouseLocation; dragStartOrigin = frame.origin; didDrag = false; super.sendEvent(event)
        case .leftMouseDragged:
            if let down = dragDownScreen, let origin = dragStartOrigin {
                let cur = NSEvent.mouseLocation, dx = cur.x - down.x, dy = cur.y - down.y
                if didDrag || hypot(dx, dy) >= 3 { didDrag = true; setFrameOrigin(NSPoint(x: origin.x + dx, y: origin.y + dy)); draggedCenter = NSPoint(x: frame.midX, y: frame.midY); return }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let wasDrag = didDrag; dragDownScreen = nil; dragStartOrigin = nil; didDrag = false
            if wasDrag {
                if let c = NSEvent.mouseEvent(with: .leftMouseUp, location: NSPoint(x: -1000, y: -1000), modifierFlags: event.modifierFlags, timestamp: event.timestamp, windowNumber: windowNumber, context: nil, eventNumber: event.eventNumber, clickCount: 1, pressure: 0) { super.sendEvent(c) }
                return
            }
            super.sendEvent(event)
        default: super.sendEvent(event)
        }
    }

    private func targetSize(for phase: VoiceEngine.Phase, bounds: NSRect) -> NSSize {
        switch phase {
        case .idle, .starting: NSSize(width: min(215, bounds.width - 32), height: 44)
        case .transcribing: NSSize(width: min(VoiceEngine.shared.transcribingProgress.isEmpty ? 244 : 292, bounds.width - 32), height: 44)
        case .listening, .retry: NSSize(width: min(286, bounds.width - 32), height: 44)
        case .done(let label): NSSize(width: min(label.count > 20 ? 280 : 215, bounds.width - 32), height: 44)
        case .notice(let note): NSSize(width: min(max(370, CGFloat(note.count) * 7.2 + 150), min(580, bounds.width - 32)), height: 46)
        default: NSSize(width: min(370, bounds.width - 32), height: 46)
        }
    }

    func show(for phase: VoiceEngine.Phase) { draggedCenter = nil; updateLayout(for: phase); orderFrontRegardless() }

    func updateLayout(for phase: VoiceEngine.Phase) {
        let screen = NSScreen.screens.first { $0.frame.contains(draggedCenter ?? NSEvent.mouseLocation) } ?? NSScreen.main
        guard let bounds = screen?.visibleFrame else { return }
        let size = targetSize(for: phase, bounds: bounds), center = draggedCenter ?? NSPoint(x: bounds.midX, y: bounds.midY)
        let minX = bounds.minX + 16, maxX = max(minX, bounds.maxX - size.width - 16), minY = bounds.minY + 24, maxY = max(minY, bounds.maxY - size.height - 24)
        let origin = NSPoint(x: min(maxX, max(minX, center.x - size.width / 2)), y: min(maxY, max(minY, center.y - size.height / 2)))
        setFrame(NSRect(origin: origin, size: size), display: true, animate: isVisible)
    }

    func hide() { draggedCenter = nil; orderOut(nil) }
}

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
