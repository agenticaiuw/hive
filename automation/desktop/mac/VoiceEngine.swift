import AppKit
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
    @Published var target: Target? { didSet { syncEscapeState() } }
    @Published var phase: Phase = .idle {
        didSet {
            syncEscapeState()
            scheduleTransientPhaseAutoReset()
            if target == .dictate { pill?.updateLayout(for: phase) }
        }
    }
    @Published var lastTranscript: String = "" { didSet { if target == .dictate { pill?.updateLayout(for: phase) } } }
    @Published var transcribingProgress: String = "" { didSet { if target == .dictate { pill?.updateLayout(for: phase) } } }
    @Published var escArmedUntil: Date? = nil
    @Published var micLevel: Float = 0
    var sessionGeneration: UInt64 = 0
    let stt = NSHomeDirectory() + "/.config/hive/stt-cmd"
    let recordingsDir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings")
    let dictatingLockURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/dictating")
    let recoveryMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/pending-recovery.path")
    let activeMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/active.path")
    nonisolated var warm: WarmParakeetWorker { Self.sharedWarm }
    var settings = VoiceSettings(), route: VoiceSettings.Route = .local
    var recorder: AVAudioRecorder?, activeWavURL: URL?, work: Task<Void, Never>?, meterTask: Task<Void, Never>?, deliverTask: Task<Void, Never>?, statusDismissTask: Task<Void, Never>?, process: Process?, pill: VoicePillPanel?
    var speechTask: SFSpeechRecognitionTask?, speechFinish: (@MainActor (String?) -> Void)?, activeTimeouts: [DispatchWorkItem] = []
    var escLocalMon: Any?, escGlobalMon: Any?, escArmedAt: TimeInterval = 0, escArmedEventTimestamp: TimeInterval = -1, maxSessionPeakDB: Float = -160, minSessionAvgDB: Float = 0
    var escClearTask: Task<Void, Never>?, installing = false, autoSubmitQuickBar = false, composerDraftKey: String? = nil
    var noticeIsInputIssue = false
    var stopping = false { didSet { syncEscapeState() } }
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
    func installEscMonitors() {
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
    func invalidateTimeouts() { for w in activeTimeouts { w.cancel() }; activeTimeouts.removeAll() }
    func cancelActiveSpeechTask() { invalidateTimeouts(); speechTask?.cancel(); speechTask = nil; let fin = speechFinish; speechFinish = nil; fin?(nil) }

    func toggle(_ destination: Target) {
        // Never discard an active dictation when tapping fn or clicking any mic button: finish & transcribe it.
        if case .listening = phase, let active = target, !stopping { stopListeningAndTranscribe(active); return }
        if stopping || (target != nil && (phase == .starting || phase == .transcribing || phase == .installing)) { return }
        cancelAll(); sessionGeneration &+= 1; let gen = sessionGeneration
        target = destination; phase = .starting; installEscMonitors()
        composerDraftKey = nil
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
    func cancelTranscriptionWork() { cancelActiveSpeechTask(); warm.cancelInFlight(rewarm: localReady); WarmParakeetWorker.killProcess(process); process = nil }
    func resetToIdle() {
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
}
