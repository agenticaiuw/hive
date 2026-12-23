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
    import array, gc, json, os, sys, wave, sherpa_onnx
    d = sys.argv[1]
    r = sherpa_onnx.OfflineRecognizer.from_transducer(
        encoder=f"{d}/encoder.int8.onnx", decoder=f"{d}/decoder.int8.onnx",
        joiner=f"{d}/joiner.int8.onnx", tokens=f"{d}/tokens.txt",
        num_threads=4, provider="cpu", decoding_method="greedy_search", model_type="nemo_transducer"
    )
    def join_chunks(parts):
        out = []
        punc = ".,!?;:'" + chr(34)
        for p in parts:
            words = p.split()
            if not words:
                continue
            if out:
                best = 0
                for k in range(min(8, len(out), len(words)), 0, -1):
                    a = [w.strip(punc).lower() for w in out[-k:]]
                    b = [w.strip(punc).lower() for w in words[:k]]
                    if a == b:
                        best = k
                        break
                words = words[best:]
            out.extend(words)
        return " ".join(out)
    def find_split(samples, sr, start, target, lo, hi):
        win = max(1, int(sr * 0.25))
        best_i, best_e = target, None
        step = max(1, int(sr * 0.1))
        for i in range(max(start + lo, start), min(start + hi, len(samples) - win), step):
            seg = samples[i:i + win]
            e = sum(x * x for x in seg)
            if best_e is None or e < best_e:
                best_e, best_i = e, i + win // 2
        return best_i
    def normalize_quiet(samples):
        if not samples:
            return samples
        peak = max((abs(x) for x in samples), default=0.0)
        if 0.0005 < peak < 0.18:
            gain = min(18.0, 0.55 / peak)
            return [max(-1.0, min(1.0, x * gain)) for x in samples]
        return samples
    def decode_full(sr, samples):
        samples = normalize_quiet(samples)
        pad_lead = [0.0] * int(sr * 0.2)
        pad_trail = [0.0] * int(sr * 0.8)
        # Parakeet TDT handles up to ~3 min in a single continuous pass with full utterance context.
        if len(samples) <= int(sr * 180.0):
            s = r.create_stream()
            s.accept_waveform(sr, pad_lead + samples + pad_trail)
            r.decode_stream(s)
            out = s.result.text.strip()
            del s
            if len(samples) > int(sr * 45.0):
                gc.collect()
            return out
        parts, i = [], 0
        overlap = int(sr * 3.0)
        while i < len(samples):
            if len(samples) - i <= int(sr * 165.0):
                seg = samples[i:]
                nxt = len(samples)
            else:
                cut = find_split(samples, sr, i, i + int(sr * 140.0), int(sr * 115.0), int(sr * 155.0))
                seg = samples[i:cut]
                nxt = max(i + int(sr * 60.0), cut - overlap)
            s = r.create_stream()
            s.accept_waveform(sr, pad_lead + seg + pad_trail)
            r.decode_stream(s)
            t = s.result.text.strip()
            del s
            if t:
                parts.append(t)
            if nxt >= len(samples):
                break
            i = nxt
        gc.collect()
        return join_chunks(parts)
    def load_samples(wav):
        try:
            with wave.open(wav, "rb") as w:
                sr, ch, n = w.getframerate(), w.getnchannels(), w.getnframes()
                raw = w.readframes(n) if n > 0 else b""
            if raw:
                pcm = array.array("h", raw)
                return sr, [pcm[i] / 32768.0 for i in range(0, len(pcm), max(1, ch))]
        except Exception:
            pass
        # Fallback for audio interrupted before WAV header finalized (e.g. abrupt kill): 16 kHz mono s16le after 44B header.
        data = open(wav, "rb").read()
        if len(data) <= 44:
            return 16000, []
        body = data[44:len(data) - ((len(data) - 44) % 2)]
        pcm = array.array("h", body)
        return 16000, [x / 32768.0 for x in pcm]
    print("READY", flush=True)
    for line in sys.stdin:
        wav = line.strip()
        if not wav:
            continue
        try:
            sr, samples = load_samples(wav)
            if not samples:
                print(json.dumps({"text": ""}), flush=True)
                continue
            print(json.dumps({"text": decode_full(sr, samples)}), flush=True)
        except Exception as e:
            print(json.dumps({"error": str(e)}), flush=True)
    """

    func warmup() { queue.async { [weak self] in self?.ensureReadyLocked() } }
    func shutdown() { queue.async { [weak self] in self?.resetLocked() } }
    func restart() { queue.async { [weak self] in self?.resetLocked(); self?.ensureReadyLocked() } }

    func transcribe(_ wavPath: String) async -> String? {
        if let first = await transcribeOnce(wavPath) { return first }
        return await transcribeOnce(wavPath)
    }

    private func transcribeOnce(_ wavPath: String) async -> String? {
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
        try? stdinHandle?.close(); try? stdoutHandle?.close()
        if let p = proc, p.isRunning { p.terminate() }
        proc = nil; stdinHandle = nil; stdoutHandle = nil; buffer.removeAll(); ready = false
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
        let inPipe = Pipe(), outPipe = Pipe()
        p.standardInput = inPipe
        p.standardOutput = outPipe
        // Never attach an undrained stderr pipe: sherpa-onnx/ONNX runtime logs can fill 64 KB and deadlock the worker.
        p.standardError = FileHandle.nullDevice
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
        case starting, listening(Date), transcribing, installing, micDenied, relaunchNeeded
        case notice(String), done(String), manual(String), retry(URL, Target)
        var hidesClose: Bool { switch self { case .done, .starting, .transcribing: true; default: false } }
    }
    @Published private(set) var target: Target?
    @Published private(set) var phase: Phase = .starting { didSet { if target == .superwhisper { pill?.updateLayout(for: phase) } } }
    @Published private(set) var lastTranscript: String = "" { didSet { if target == .superwhisper { pill?.updateLayout(for: phase) } } }
    @Published private(set) var escArmedUntil: Date? = nil
    @Published private(set) var micLevel: Float = 0
    private let stt = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let recordingsDir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings")
    private let dictatingLockURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/dictating")
    private let recoveryMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/pending-recovery.path")
    private let activeMarkerURL = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/recordings/active.path")
    private let warm = WarmParakeetWorker()
    private var settings = VoiceSettings(), route: VoiceSettings.Route = .local
    private var recorder: AVAudioRecorder?, activeWavURL: URL?, work: Task<Void, Never>?, meterTask: Task<Void, Never>?, process: Process?, pill: VoicePillPanel?
    private var escClearTask: Task<Void, Never>?, installing = false, autoSubmitQuickBar = false, composerDraftKey: String? = nil
    var localReady: Bool { FileManager.default.isExecutableFile(atPath: stt) }
    var isActive: Bool { target != nil }
    var isListening: Bool { if case .listening = phase { return true }; return false }
    static func isCancelKey(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Bool { keyCode == 53 && flags.intersection([.command, .option, .control]).isEmpty }
    enum EscapeOutcome: Equatable { case ignore, armConfirm, cancel }
    static func escapeOutcome(listeningSeconds: Double?, transcribing: Bool, armed: Bool) -> EscapeOutcome {
        if transcribing { return .ignore }
        guard let sec = listeningSeconds else { return .cancel }
        return (sec < 3.0 || armed) ? .cancel : .armConfirm
    }
    func handleEscape() -> Bool {
        guard target != nil else { return false }
        let sec: Double? = { if case .listening(let start) = phase { return Date().timeIntervalSince(start) }; return nil }()
        let armed = escArmedUntil.map { $0 > Date() } ?? false
        switch Self.escapeOutcome(listeningSeconds: sec, transcribing: phase == .transcribing, armed: armed) {
        case .ignore: return false
        case .armConfirm:
            escArmedUntil = Date().addingTimeInterval(3.5)
            escClearTask?.cancel()
            escClearTask = Task { try? await Task.sleep(for: .seconds(3.6)); if !Task.isCancelled { escArmedUntil = nil } }
            return false // Let Esc pass through to macOS (e.g., cancelling a screenshot crosshair) without losing speech.
        case .cancel:
            if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
            return true
        }
    }
    private init() { loadLastSavedTranscript() }

    private func loadLastSavedTranscript() {
        let path = NSHomeDirectory() + "/.config/hive/transcripts.jsonl"
        guard let raw = try? String(contentsOfFile: path, encoding: .utf8),
              let lastLine = raw.split(whereSeparator: \.isNewline).last,
              let data = String(lastLine).data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let text = obj["text"] as? String, !text.isEmpty else { return }
        lastTranscript = text
    }

    private func setDictatingLock(_ active: Bool) {
        if active {
            try? FileManager.default.createDirectory(at: dictatingLockURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? "\(ProcessInfo.processInfo.processIdentifier)".write(to: dictatingLockURL, atomically: true, encoding: .utf8)
        } else { try? FileManager.default.removeItem(at: dictatingLockURL) }
    }

    private func pruneOldRecordings(keeping: Set<String> = []) {
        let fm = FileManager.default
        guard let files = try? fm.contentsOfDirectory(at: recordingsDir, includingPropertiesForKeys: nil) else { return }
        let wavs = files.filter { $0.lastPathComponent.hasPrefix("rec-") && $0.pathExtension == "wav" }
            .sorted { $0.lastPathComponent > $1.lastPathComponent }
        for old in wavs.dropFirst(25) where !keeping.contains(old.path) {
            try? fm.removeItem(at: old)
        }
    }

    /// Detect if this running Hive.app bundle was replaced/unlinked on disk (which makes macOS `tccd` fail
    /// `proc_pidpath_audittoken` with ENOENT and causes CoreAudio to silently deliver all-zero mic audio).
    nonisolated static func isExecutableStaleOnDisk() -> Bool {
        var buf = [CChar](repeating: 0, count: 4096)
        let pid = ProcessInfo.processInfo.processIdentifier
        let len = buf.withUnsafeMutableBytes { ptr -> Int32 in
            guard let base = ptr.baseAddress else { return 0 }
            return hiveProcPidPath(pid, base, UInt32(4095))
        }
        guard len > 0 else { return true }
        let livePath = String(cString: buf)
        if !FileManager.default.fileExists(atPath: livePath) { return true }
        if livePath.contains(".Hive.app.staging") || livePath.contains("/.Trash/") { return true }
        return false
    }

    func relaunchInstalledApp() {
        IdeStore.shared.flushAllDraftsSynchronously(); cancel()
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "nohup /bin/sh -c 'sleep 0.4; /usr/bin/open \"/Applications/Hive.app\"' </dev/null >/dev/null 2>&1 &"]
        try? p.run(); AppDelegate.quitCompletely()
    }

    func recoverPendingOnLaunch() {
        recoverPendingRecordingIfAny()
    }

    func warmup() {
        if localReady { warm.warmup() }
        recoverPendingRecordingIfAny()
    }

    private func recoverPendingRecordingIfAny() {
        let fm = FileManager.default
        var candidatePath: String?
        for marker in [recoveryMarkerURL, activeMarkerURL] {
            if let p = try? String(contentsOf: marker, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty {
                candidatePath = candidatePath ?? p
            }
            try? fm.removeItem(at: marker)
        }
        setDictatingLock(false)
        guard let path = candidatePath, fm.fileExists(atPath: path),
              let size = (try? fm.attributesOfItem(atPath: path)[.size] as? Int), size > 16_000 else { return }
        let wav = URL(fileURLWithPath: path)
        Task { [weak self] in
            guard let self else { return }
            let raw = await self.runTranscription(wav: wav)
            let words = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            guard !words.isEmpty else { return }
            self.lastTranscript = words
            self.saveTranscript(words, target: .superwhisper)
            let ok = self.copy(words)
            if self.target == nil {
                self.target = .superwhisper
                if self.pill == nil { self.pill = VoicePillPanel() }
                self.pill?.show(for: .done(ok ? "Recovered dictation (copied)" : "Recovered dictation (saved)"))
                self.finish(ok ? "Recovered dictation (copied)" : "Recovered dictation (saved)")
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
        if case .listening = phase, let active = target { stopListeningAndTranscribe(active); return }
        if target != nil, phase == .starting || phase == .transcribing || phase == .installing { return }
        cancel()
        target = destination
        composerDraftKey = (destination == .composer) ? IdeStore.shared.activeDraftKey : nil
        if destination == .superwhisper { if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .starting) }
        work = Task { await start() }
    }
    func finishQuickBarAndSubmit() {
        guard target == .quickBar, isListening else { return }
        autoSubmitQuickBar = true; stopListeningAndTranscribe(.quickBar)
    }
    private func stopListeningAndTranscribe(_ destination: Target) {
        guard case .listening = phase else { return }
        meterTask?.cancel(); meterTask = nil; micLevel = 0
        let rec = recorder
        let wav = rec?.url ?? activeWavURL
        escClearTask?.cancel(); escArmedUntil = nil
        recorder = nil; phase = .transcribing
        work = Task {
            // Keep capturing for 500ms after stop trigger so CoreAudio's input buffer & final syllables are never clipped.
            try? await Task.sleep(for: .milliseconds(500))
            rec?.stop()
            guard !Task.isCancelled else { return }
            for _ in 0..<8 {
                if let p = wav?.path, ((try? FileManager.default.attributesOfItem(atPath: p)[.size] as? Int) ?? 0) > 4100 { break }
                try? await Task.sleep(for: .milliseconds(45))
            }
            try? await Task.sleep(for: .milliseconds(80))
            await transcribe(destination, wav: wav)
        }
    }
    func retry(_ wav: URL, destination: Target) {
        work?.cancel(); meterTask?.cancel(); meterTask = nil; target = destination; activeWavURL = wav; setDictatingLock(true); phase = .transcribing
        if destination == .superwhisper { if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .transcribing) }
        work = Task { await transcribe(destination, wav: wav) }
    }
    func cancel() {
        escClearTask?.cancel(); escClearTask = nil; escArmedUntil = nil; autoSubmitQuickBar = false
        meterTask?.cancel(); meterTask = nil; micLevel = 0
        work?.cancel(); work = nil
        if let process, process.isRunning { process.terminate() }
        process = nil; recorder?.stop(); recorder = nil; activeWavURL = nil
        try? FileManager.default.removeItem(at: activeMarkerURL)
        setDictatingLock(false); target = nil; composerDraftKey = nil; phase = .starting; pill?.hide()
        MacWakeWordListener.shared.resumeAfterDictation()
    }

    private func start() async {
        guard !Task.isCancelled else { return }
        if Self.isExecutableStaleOnDisk() {
            phase = .relaunchNeeded
            return
        }
        let wakeWasActive = MacWakeWordListener.shared.active
        MacWakeWordListener.shared.pauseForDictation()
        if wakeWasActive {
            // Give CoreAudio a moment to finish releasing CADefaultDeviceAggregate before opening BuiltInMicrophoneDevice.
            try? await Task.sleep(for: .milliseconds(160))
            guard !Task.isCancelled else { return }
        }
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
        try? FileManager.default.createDirectory(at: recordingsDir, withIntermediateDirectories: true)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let wav = recordingsDir.appendingPathComponent("rec-\(nowMs).wav")
        let format = [AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16000,
                      AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16]
        guard let mic = try? AVAudioRecorder(url: wav, settings: format), mic.prepareToRecord(), mic.record() else {
            try? FileManager.default.removeItem(at: wav)
            phase = .notice("Couldn’t start mic")
            return
        }
        mic.isMeteringEnabled = true
        recorder = mic
        activeWavURL = wav
        try? wav.path.write(to: activeMarkerURL, atomically: true, encoding: .utf8)
        setDictatingLock(true)
        pruneOldRecordings(keeping: [wav.path])
        phase = .listening(Date())
        startLiveMicWatchdog(mic: mic, wav: wav)
    }

    /// Live 200ms metering + 1.8s dead-mic watchdog: catches CoreAudio TCC silent-zero streams immediately
    /// instead of letting the user speak for minutes into a muted/revoked audio device.
    private func startLiveMicWatchdog(mic: AVAudioRecorder, wav: URL) {
        meterTask?.cancel()
        meterTask = Task { [weak self] in
            var maxPeakDB: Float = -160
            var ticks = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(200))
                guard !Task.isCancelled, let self, self.recorder === mic else { return }
                mic.updateMeters()
                let db = mic.peakPower(forChannel: 0)
                if db > maxPeakDB { maxPeakDB = db }
                self.micLevel = max(0, min(1, (db + 60) / 55))
                ticks += 1
                // Real hardware mics always produce thermal/room noise well above -115 dBFS; exact -120/-160 dBFS
                // after 1.8s means CoreAudio is feeding digital zeros (revoked TCC, unlinked app bundle, or dead virtual mic).
                if ticks == 9 && maxPeakDB <= -115 {
                    let stats = Self.wavAudioStats(wavURL: wav)
                    if stats.peak == 0 {
                        mic.stop()
                        self.recorder = nil; self.micLevel = 0
                        try? FileManager.default.removeItem(at: self.activeMarkerURL)
                        self.setDictatingLock(false)
                        if Self.isExecutableStaleOnDisk() {
                            self.phase = .relaunchNeeded
                        } else {
                            self.phase = .notice("Mic delivered silence — check Input / Mic Settings")
                        }
                        return
                    }
                }
            }
        }
    }

    /// Locate the actual RIFF `data` payload offset (AVAudioRecorder writes a 4,008-byte `FLLR` chunk before `data`,
    /// so PCM starts around byte 4,096 rather than 44).
    nonisolated static func wavDataOffset(_ data: Data) -> Int {
        guard data.count >= 12,
              data[0] == 0x52, data[1] == 0x49, data[2] == 0x46, data[3] == 0x46 else { return min(44, data.count) }
        var i = 12
        while i + 8 <= data.count {
            let b0 = data[i], b1 = data[i + 1], b2 = data[i + 2], b3 = data[i + 3]
            let csz = Int(UInt32(data[i + 4]) | (UInt32(data[i + 5]) << 8) | (UInt32(data[i + 6]) << 16) | (UInt32(data[i + 7]) << 24))
            if b0 == 0x64 && b1 == 0x61 && b2 == 0x74 && b3 == 0x61 { // "data"
                return i + 8
            }
            if csz < 0 { break }
            i += 8 + csz + (csz & 1)
        }
        return min(44, data.count)
    }

    nonisolated static func wavAudioStats(wavURL: URL) -> (sampleCount: Int, peak: Int32, activeSamples: Int) {
        guard let data = try? Data(contentsOf: wavURL), data.count > 44 else { return (0, 0, 0) }
        let start = wavDataOffset(data)
        let sampleCount = max(0, (data.count - start) / 2)
        guard sampleCount > 0 else { return (0, 0, 0) }
        var peak: Int32 = 0
        var activeSamples = 0
        data.withUnsafeBytes { raw in
            let ptr = raw.baseAddress!.advanced(by: start).assumingMemoryBound(to: Int16.self)
            for i in 0..<sampleCount {
                let v = abs(Int32(Int16(littleEndian: ptr[i])))
                if v > peak { peak = v }
                if v >= 160 { activeSamples += 1 } // ~ -46 dBFS inclusive speech floor
            }
        }
        return (sampleCount, peak, activeSamples)
    }

    /// Fast local PCM check: reject only accidental <0.6s silent taps or exact all-zero digital silence;
    /// NEVER discard real speech (even soft speech) before Parakeet's auto-gain normalizer runs.
    nonisolated static func hasSpeechEnergy(wavURL: URL) -> Bool {
        let st = wavAudioStats(wavURL: wavURL)
        guard st.sampleCount >= 800, st.peak > 0 else { return false }
        if st.sampleCount >= 12_800 { return st.peak >= 40 } // >=0.8s with any real acoustic signal -> always transcribe
        return st.peak >= 260 && st.activeSamples >= 320
    }

    /// On-device Apple SFSpeechRecognizer file fallback when both local Parakeet and server fail.
    private func appleSpeechFallback(wav: URL) async -> String? {
        guard SFSpeechRecognizer.authorizationStatus() == .authorized,
              let rec = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer(),
              rec.isAvailable else { return nil }
        return await withCheckedContinuation { cont in
            let req = SFSpeechURLRecognitionRequest(url: wav)
            if rec.supportsOnDeviceRecognition { req.requiresOnDeviceRecognition = true }
            var resumed = false
            var best = ""
            let finish: (String?) -> Void = { val in
                guard !resumed else { return }
                resumed = true
                cont.resume(returning: val)
            }
            let task = rec.recognitionTask(with: req) { res, err in
                if let t = res?.bestTranscription.formattedString, !t.isEmpty { best = t }
                if err != nil || res?.isFinal == true { finish(best.isEmpty ? nil : best) }
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + 30) {
                task.cancel()
                finish(best.isEmpty ? nil : best)
            }
        }
    }

    private func runTranscription(wav: URL) async -> String? {
        let stats = Self.wavAudioStats(wavURL: wav)
        guard stats.sampleCount >= 800, stats.peak > 0 else { return "" }
        let nonEmpty = { (s: String?) -> String? in
            let t = s?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return t.isEmpty ? nil : t
        }
        var output: String?
        switch route {
        case .local:
            // Only accept a non-empty result immediately; if warm worker returns "" on real audio, fall through to fresh stt-cmd, VM, and Apple Speech!
            if let warmText = nonEmpty(await warm.transcribe(wav.path)) {
                return warmText
            }
            let command = Process()
            process = command
            let (ok, text) = await Task.detached { [stt, path = IdeStore.shared.loginPath] in
                IdeStore.runSync(stt, [wav.path], cwd: NSHomeDirectory(), pathEnv: path, mergeStderr: false, process: command)
            }.value
            if ok, let coldText = nonEmpty(text) {
                warm.restart()
                return coldText
            }
            warm.restart()
            if IdeStore.shared.node != nil {
                output = nonEmpty(await IdeStore.shared.transcribeVoice(wav))
            }
            if output == nil {
                output = nonEmpty(await appleSpeechFallback(wav: wav))
            }
        case .vm:
            output = nonEmpty(await IdeStore.shared.transcribeVoice(wav))
            if output == nil, localReady {
                output = nonEmpty(await warm.transcribe(wav.path))
            }
            if output == nil {
                output = nonEmpty(await appleSpeechFallback(wav: wav))
            }
        }
        return output
    }

    private func transcribe(_ destination: Target, wav: URL?) async {
        guard !Task.isCancelled, let wav else { return }
        let stats = Self.wavAudioStats(wavURL: wav)
        let speechPresent = Self.hasSpeechEnergy(wavURL: wav)
        let output = speechPresent ? await runTranscription(wav: wav) : ""
        guard !Task.isCancelled else { return }
        process = nil
        try? FileManager.default.removeItem(at: activeMarkerURL)
        setDictatingLock(false)
        let words = output?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if words.isEmpty {
            if stats.peak == 0 && stats.sampleCount >= 16_000 {
                // Recording was >=1s of pure digital zero (CoreAudio denied/muted input, NOT "no speech").
                if Self.isExecutableStaleOnDisk() {
                    phase = .relaunchNeeded
                } else {
                    phase = .notice("Mic delivered digital silence — check Mic Settings")
                }
                return
            }
            if !speechPresent {
                if stats.sampleCount < 9_600 { try? FileManager.default.removeItem(at: wav) }
                showNotice("No speech detected", dismissAfter: 1.8)
                return
            }
            // NEVER delete or discard a real recording (>0.6s with audio energy): always keep the WAV and offer 1-click Retry.
            if stats.sampleCount >= 9_600 {
                phase = .retry(wav, destination)
            } else {
                showNotice("No speech detected", dismissAfter: 2.0)
            }
            return
        }
        activeWavURL = nil
        lastTranscript = words
        saveTranscript(words, target: destination)
        let submitQB = autoSubmitQuickBar; autoSubmitQuickBar = false
        let destDraftKey = composerDraftKey; composerDraftKey = nil
        switch destination {
        case .composer:
            let store = IdeStore.shared
            if let k = destDraftKey, k != store.activeDraftKey {
                var cur = store.draft(for: k)
                Self.append(words, to: &cur)
                store.saveDraft(k, cur)
            } else {
                Self.append(words, to: &store.input)
            }
        case .idea: Self.append(words, to: &IdeStore.shared.idea)
        case .quickBar:
            Self.append(words, to: &QuickBar.shared.text); target = nil
            MacWakeWordListener.shared.resumeAfterDictation()
            if submitQB { QuickBar.shared.send() }
            return
        case .superwhisper: deliver(words); return
        }
        target = nil
        MacWakeWordListener.shared.resumeAfterDictation()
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
            guard var line = safeJSONString(row) else { return }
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

    func installLocal(for requested: Target? = nil) {
        guard !installing else { return }
        installing = true
        if let requested { target = requested } else if target == nil { target = .composer }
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
            phase = .notice(ok && localReady ? (settings.runOn == "vm" ? "Ready — select Local" : "Parakeet ready & warming in RAM") : "Install failed")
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
        let label = settings.copyClipboard ? "Pasted & copied" : "Pasted"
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
            if target == nil {
                target = .superwhisper
                if pill == nil { pill = VoicePillPanel() }
                pill?.show(for: .done("Copied to clipboard"))
            }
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
    @State private var dismissedLocalBanner = false
    private var pill: Bool { target == .superwhisper }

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
        } else if voice.target == target {
            HStack(spacing: 9) {
                switch voice.phase {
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
                    Text("Transcribing…")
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
                    Text("Saved — couldn’t copy").foregroundStyle(Ink.muted)
                    Button("Copy") { voice.copyManually(words) }.foregroundStyle(Ink.honey).fixedSize()
                case .retry(let wav, let dest):
                    Text("Audio saved — retry?").foregroundStyle(Ink.muted)
                    Button("Retry") { voice.retry(wav, destination: dest) }.foregroundStyle(Ink.honey).fixedSize()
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
        super.init(contentRect: NSRect(x: 0, y: 0, width: 260, height: 44), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isFloatingPanel = true; becomesKeyOnlyIfNeeded = true; hidesOnDeactivate = false; isMovable = true; isMovableByWindowBackground = false
        isOpaque = false; backgroundColor = .clear; hasShadow = true
        contentView = FirstClickHostingView(rootView: VoiceStatus(target: .superwhisper).frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong)).preferredColorScheme(.dark))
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
        case .starting, .transcribing:
            return NSSize(width: min(195, bounds.width - 32), height: 44)
        case .listening, .retry:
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

    private var engine = AVAudioEngine(); private var configObserver: NSObjectProtocol?; private var configRestartWork: DispatchWorkItem?
    private let bufLock = NSLock()
    private var recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
    private var req: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var debounce: DispatchWorkItem?
    private var renewTimer: DispatchWorkItem?
    private var resumeWork: DispatchWorkItem?
    private var tapInstalled = false
    private var pausedForDictation = false
    private var preferOnDevice = true
    private var consecutiveErrors = 0
    private var lastTriggerAt: Date = .distantPast
    private var lastDispatched = ""

    private init() {}

    /// Pure parser for wake-word transcripts: matches whole word "hive" (never substrings like "archive" or "beehive").
    /// Returns nil if not triggered, or (triggered: true, command: trailing words if spoken after "hive").
    nonisolated static func parseWakeTranscript(_ transcript: String) -> (triggered: Bool, command: String)? {
        let words = transcript.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let idx = words.lastIndex(where: { $0.lowercased() == "hive" }) else { return nil }
        let trailing = words[(idx + 1)...].joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return (true, trailing.count >= 2 ? trailing : "")
    }

    func startIfEnabled() {
        guard enabled, !pausedForDictation, !VoiceEngine.shared.isActive else { return }
        requestAndStart()
    }

    func setEnabled(_ on: Bool) {
        enabled = on
        UserDefaults.standard.set(on, forKey: Self.prefKey)
        statusNote = ""
        if !on {
            pausedForDictation = false
            stopEngine()
            return
        }
        requestAndStart()
    }

    func pauseForDictation() {
        resumeWork?.cancel(); resumeWork = nil
        guard enabled else { return }
        pausedForDictation = true
        stopEngine()
    }

    func resumeAfterDictation() {
        resumeWork?.cancel(); resumeWork = nil
        guard enabled else { pausedForDictation = false; return }
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.pausedForDictation = false
            guard self.enabled, !VoiceEngine.shared.isActive else { return }
            self.startEngineAndRecognition()
        }
        resumeWork = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6, execute: w)
    }

    func stop() {
        resumeWork?.cancel(); resumeWork = nil
        pausedForDictation = false
        stopEngine()
    }

    private func requestAndStart() {
        SFSpeechRecognizer.requestAuthorization { auth in
            DispatchQueue.main.async {
                guard auth == .authorized else {
                    self.enabled = false
                    UserDefaults.standard.set(false, forKey: Self.prefKey)
                    self.statusNote = "Allow Speech Recognition in System Settings → Privacy & Security."
                    return
                }
                let proceed = {
                    guard self.enabled, !self.pausedForDictation, !VoiceEngine.shared.isActive else { return }
                    self.preferOnDevice = true
                    self.startEngineAndRecognition()
                }
                switch AVCaptureDevice.authorizationStatus(for: .audio) {
                case .authorized:
                    proceed()
                case .notDetermined:
                    AVCaptureDevice.requestAccess(for: .audio) { ok in
                        DispatchQueue.main.async {
                            if ok { proceed() }
                            else {
                                self.enabled = false
                                UserDefaults.standard.set(false, forKey: Self.prefKey)
                                self.statusNote = "Allow Microphone access in System Settings."
                            }
                        }
                    }
                default:
                    self.enabled = false
                    UserDefaults.standard.set(false, forKey: Self.prefKey)
                    self.statusNote = "Allow Microphone access in System Settings."
                }
            }
        }
    }

    private func cancelTaskOnly() {
        debounce?.cancel(); debounce = nil
        renewTimer?.cancel(); renewTimer = nil
        bufLock.lock(); let cur = req; req = nil; bufLock.unlock()
        cur?.endAudio()
        task?.cancel(); task = nil
    }

    private func stopEngine() {
        cancelTaskOnly(); configRestartWork?.cancel(); configRestartWork = nil
        if let obs = configObserver { NotificationCenter.default.removeObserver(obs); configObserver = nil }
        if tapInstalled { engine.inputNode.removeTap(onBus: 0); tapInstalled = false }
        if engine.isRunning { engine.stop() }; engine.reset(); active = false
    }

    /// Avoid switching Bluetooth/AirPods headphones out of A2DP stereo into mono HFP call mode:
    /// when the system default input is Bluetooth, route wake-word listening to the Mac's built-in mic instead.
    private static func preferredBuiltInInputIfDefaultIsBluetooth() -> AudioDeviceID? {
        var defID = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var defAddr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &defAddr, 0, nil, &size, &defID) == noErr, defID != 0 else { return nil }
        var transport: UInt32 = 0
        var tSize = UInt32(MemoryLayout<UInt32>.size)
        var tAddr = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyTransportType, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        guard AudioObjectGetPropertyData(defID, &tAddr, 0, nil, &tSize, &transport) == noErr else { return nil }
        guard transport == kAudioDeviceTransportTypeBluetooth || transport == kAudioDeviceTransportTypeBluetoothLE else { return nil }
        var devAddr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDevices, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var listSize: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &devAddr, 0, nil, &listSize) == noErr, listSize > 0 else { return nil }
        var devs = [AudioDeviceID](repeating: 0, count: Int(listSize) / MemoryLayout<AudioDeviceID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &devAddr, 0, nil, &listSize, &devs) == noErr else { return nil }
        for d in devs {
            var dt: UInt32 = 0; var dts = UInt32(MemoryLayout<UInt32>.size)
            guard AudioObjectGetPropertyData(d, &tAddr, 0, nil, &dts, &dt) == noErr, dt == kAudioDeviceTransportTypeBuiltIn else { continue }
            var streamAddr = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyStreams, mScope: kAudioDevicePropertyScopeInput, mElement: kAudioObjectPropertyElementMain)
            var sSize: UInt32 = 0
            if AudioObjectGetPropertyDataSize(d, &streamAddr, 0, nil, &sSize) == noErr, sSize > 0 { return d }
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
