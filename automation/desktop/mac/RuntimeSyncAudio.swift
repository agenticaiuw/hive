import AppKit
import AVFoundation
import Foundation

// MARK: - Read Aloud Playback Pipeline (Kokoro TTS + System Voice Fallback + Immediate Stop)

extension IdeStore {
    static var ttsLocalWorkerOverride: WarmKokoroWorker? = nil
    static var ttsLocalSynthOverride: (@Sendable (String, Int, Double) async -> WarmKokoroWorker.SynthResult)? = nil
    static var ttsAudioPlayerOverride: (@MainActor (Data, Int) async -> Bool)? = nil
    static var ttsSystemVoiceOverride: (@MainActor (String, Int) async -> Bool)? = nil
    static var ttsFirstChunkTimeoutSeconds: Double = 12.0, ttsNextChunkTimeoutSeconds: Double = 18.0, ttsForceLocalInstalledOverride: Bool? = nil
    private static let macTtsSynth: AVSpeechSynthesizer = { let s = AVSpeechSynthesizer(); s.delegate = MacTtsPlaybackDelegate.shared; return s }()
    private static var macTtsSound: NSSound? = nil, macTtsPlayer: AVAudioPlayer? = nil

    private func awaitPlaybackWithWatchdog(_ obj: AnyObject, session: Int, expectedDuration: Double, isPlayingNow: @escaping @MainActor () -> Bool, hasProgressed: @escaping @MainActor () -> Bool, stopObj: @escaping @MainActor () -> Void, play: () -> Bool) async -> Bool {
        let ok = await withCheckedContinuation { (cont: CheckedContinuation<Bool, Never>) in
            var done = false, sc: DispatchWorkItem?, ec: DispatchWorkItem?
            let finish: (Bool) -> Void = { res in guard !done else { return }; done = true; sc?.cancel(); ec?.cancel(); MacTtsPlaybackDelegate.shared.unbind(obj); cont.resume(returning: res) }
            MacTtsPlaybackDelegate.shared.bind(obj, session: session, onFinish: { finish($0) })
            guard play() else { finish(false); return }
            sc = DispatchWorkItem { [weak self] in Task { @MainActor in guard !done else { return }; if self?.ttsSessionSeq != session || (!isPlayingNow() && !hasProgressed()) { stopObj(); finish(false) } } }
            ec = DispatchWorkItem { [weak self] in Task { @MainActor in guard !done else { return }; let prog = hasProgressed(); stopObj(); finish(prog && self?.ttsSessionSeq == session) } }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.65, execute: sc!); DispatchQueue.main.asyncAfter(deadline: .now() + max(4.0, expectedDuration + 4.5), execute: ec!)
        }
        return ok && session == ttsSessionSeq
    }

    private func runBoundedSubprocess(_ executable: String, arguments: [String], session: Int, timeoutSeconds: Double) async -> (ok: Bool, exitCode: Int32, stderr: String, timedOut: Bool) {
        let errPath = NSTemporaryDirectory() + "hive-mac-tts-proc-\(UUID().uuidString.prefix(8)).err"
        return await Task.detached(priority: .userInitiated) { () -> (Bool, Int32, String, Bool) in
            let fm = FileManager.default; fm.createFile(atPath: errPath, contents: nil); let errH = FileHandle(forWritingAtPath: errPath); defer { try? errH?.close(); try? fm.removeItem(atPath: errPath) }
            let p = Process(); p.executableURL = URL(fileURLWithPath: executable); p.arguments = arguments; p.standardOutput = FileHandle.nullDevice; p.standardError = errH ?? FileHandle.nullDevice
            guard await MainActor.run(body: { guard !Task.isCancelled, IdeStore.shared.ttsSessionSeq == session else { return false }; IdeStore.shared.ttsLocalProc = p; return true }) else { return (false, -2, "cancelled", false) }
            defer { Task { @MainActor in if IdeStore.shared.ttsLocalProc === p { IdeStore.shared.ttsLocalProc = nil } } }
            do { try p.run() } catch { return (false, -1, error.localizedDescription, false) }
            try? errH?.close(); let deadline = ProcessInfo.processInfo.systemUptime + max(0.3, timeoutSeconds); var timedOut = false
            while p.isRunning {
                if await MainActor.run(body: { Task.isCancelled || IdeStore.shared.ttsSessionSeq != session }) { WarmParakeetWorker.killProcess(p); return (false, -2, "cancelled", false) }
                if ProcessInfo.processInfo.systemUptime >= deadline { timedOut = true; WarmParakeetWorker.killProcess(p); break }
                try? await Task.sleep(for: .milliseconds(50))
            }
            if !timedOut { p.waitUntilExit() }
            return (!timedOut && p.terminationStatus == 0, timedOut ? -3 : p.terminationStatus, (try? String(contentsOfFile: errPath, encoding: .utf8)) ?? "", timedOut)
        }.value
    }

    private func playTtsAudioAndWait(_ data: Data, session: Int) async -> Bool {
        guard session == ttsSessionSeq, !Task.isCancelled else { return false }
        let check = Self.validatePlayableWav(data); guard check.ok else { NSLog("[Hive TTS] Rejected audio (%@, bytes=%d, peak=%d)", check.reason, data.count, check.peak); return false }
        if let customPlay = Self.ttsAudioPlayerOverride { return await customPlay(data, session) && session == ttsSessionSeq }
        if let p = try? AVAudioPlayer(data: data), p.prepareToPlay() {
            p.delegate = MacTtsPlaybackDelegate.shared; Self.macTtsPlayer = p
            let ok = await awaitPlaybackWithWatchdog(p, session: session, expectedDuration: max(check.duration, p.duration), isPlayingNow: { p.isPlaying }, hasProgressed: { p.currentTime > 0.02 }, stopObj: { p.delegate = nil; p.stop() }) { p.play() }
            if Self.macTtsPlayer === p { Self.macTtsPlayer = nil }; if ok || session != ttsSessionSeq { return ok }
        }
        if session == ttsSessionSeq, let snd = NSSound(data: data) {
            snd.delegate = MacTtsPlaybackDelegate.shared; Self.macTtsSound = snd
            let ok = await awaitPlaybackWithWatchdog(snd, session: session, expectedDuration: max(check.duration, snd.duration), isPlayingNow: { snd.isPlaying }, hasProgressed: { snd.currentTime > 0.02 }, stopObj: { snd.delegate = nil; snd.stop() }) { snd.play() }
            if Self.macTtsSound === snd { Self.macTtsSound = nil }; if ok || session != ttsSessionSeq { return ok }
        }
        guard session == ttsSessionSeq else { return false }
        let wavPath = NSTemporaryDirectory() + "hive-mac-afplay-\(session)-\(UUID().uuidString.prefix(8)).wav"
        guard (try? data.write(to: URL(fileURLWithPath: wavPath), options: .atomic)) != nil else { return false }; defer { try? FileManager.default.removeItem(atPath: wavPath) }
        return await runBoundedSubprocess("/usr/bin/afplay", arguments: [wavPath], session: session, timeoutSeconds: max(6.0, check.duration + 6.0)).ok && session == ttsSessionSeq
    }

    private func speakWithSystemVoice(_ text: String, session: Int) async -> Bool {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines); guard !clean.isEmpty, session == ttsSessionSeq, !Task.isCancelled else { return false }
        if let customSys = Self.ttsSystemVoiceOverride { return await customSys(clean, session) && session == ttsSessionSeq }
        Self.macTtsSynth.delegate = MacTtsPlaybackDelegate.shared; let utt = AVSpeechUtterance(string: clean); utt.rate = AVSpeechUtteranceDefaultSpeechRate * 1.05
        if let voice = AVSpeechSynthesisVoice(language: "en-US") { utt.voice = voice }
        let avOk = await withCheckedContinuation { (cont: CheckedContinuation<Bool, Never>) in
            var done = false, started = false, sw: DispatchWorkItem?, ew: DispatchWorkItem?
            let finish: (Bool) -> Void = { ok in guard !done else { return }; done = true; sw?.cancel(); ew?.cancel(); MacTtsPlaybackDelegate.shared.unbind(utt); cont.resume(returning: ok) }
            MacTtsPlaybackDelegate.shared.bind(utt, session: session, onStart: { started = true; sw?.cancel() }) { finish($0) }; Self.macTtsSynth.speak(utt)
            sw = DispatchWorkItem { [weak self] in Task { @MainActor in guard !done, !started else { return }; if self?.ttsSessionSeq != session || !Self.macTtsSynth.isSpeaking { Self.macTtsSynth.stopSpeaking(at: .immediate); finish(false) } } }
            ew = DispatchWorkItem { Task { @MainActor in guard !done else { return }; Self.macTtsSynth.stopSpeaking(at: .immediate); finish(started) } }
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.5, execute: sw!); DispatchQueue.main.asyncAfter(deadline: .now() + max(15.0, Double(clean.count) / 5.0 + 18.0), execute: ew!)
        }
        if avOk || session != ttsSessionSeq || Task.isCancelled { return avOk }
        let txtPath = NSTemporaryDirectory() + "hive-mac-say-\(session)-\(UUID().uuidString.prefix(8)).txt"
        guard (try? clean.write(toFile: txtPath, atomically: true, encoding: .utf8)) != nil else { return false }; defer { try? FileManager.default.removeItem(atPath: txtPath) }
        return await runBoundedSubprocess("/usr/bin/say", arguments: ["-r", "195", "-f", txtPath], session: session, timeoutSeconds: max(15.0, Double(clean.count) / 5.0 + 18.0)).ok && session == ttsSessionSeq
    }

    private func synthLocalChunk(_ text: String, idx: Int, session: Int, timeoutSeconds: Double) async -> WarmKokoroWorker.SynthResult {
        if let customSynth = Self.ttsLocalSynthOverride { return await customSynth(text, idx, timeoutSeconds) }
        let wavPath = NSTemporaryDirectory() + "hive-mac-tts-\(session)-\(idx)-\(UUID().uuidString.prefix(6)).wav"
        let res = await (Self.ttsLocalWorkerOverride ?? WarmKokoroWorker.shared).synthesize(text, outWav: wavPath, sid: 0, speed: 1.05, timeoutSeconds: timeoutSeconds)
        if case .unavailable = res, FileManager.default.isExecutableFile(atPath: Self.localTtsCmdPath) {
            let txtPath = NSTemporaryDirectory() + "hive-mac-tts-\(session)-\(idx)-\(UUID().uuidString.prefix(6)).txt"; try? text.write(toFile: txtPath, atomically: true, encoding: .utf8)
            defer { try? FileManager.default.removeItem(atPath: txtPath); try? FileManager.default.removeItem(atPath: wavPath) }
            let one = await runBoundedSubprocess(Self.localTtsCmdPath, arguments: [txtPath, wavPath, "0", "1.05"], session: session, timeoutSeconds: timeoutSeconds)
            if one.timedOut { return .timedOut }; if one.exitCode == -2 { return .cancelled }
            return one.ok ? ((try? Data(contentsOf: URL(fileURLWithPath: wavPath))).map { .wav($0) } ?? .failed("empty audio")) : .failed(Self.summarizeTtsError(one.stderr, exitCode: one.exitCode))
        }
        return res
    }

    private func playVmChunks(_ chunks: [String], start: Int, session: Int) async -> Int {
        var idx = start
        while idx < chunks.count {
            guard !Task.isCancelled && ttsSessionSeq == session, let data = await apiData("POST", "/api/tts/speak", body: ["text": chunks[idx]], timeout: 15), !Task.isCancelled && ttsSessionSeq == session, await playTtsAudioAndWait(data, session: session) else { break }
            idx += 1
        }
        return idx
    }

    func refreshTtsStatus() {
        var next = ttsStatus; next.localInstalled = Self.isLocalTtsInstalled(); ttsStatus = next
        Task { [weak self] in
            guard let self, let r = await self.api("GET", "/api/tts/status", timeout: 8, idempotent: true) as? [String: Any] else { return }
            var st = self.ttsStatus; st.localInstalled = Self.isLocalTtsInstalled(); st.vmInstalled = r["vm_installed"] as? Bool ?? false; st.sizeMb = (r["size_mb"] as? NSNumber)?.intValue ?? 310; st.model = r["model"] as? String ?? st.model
            if let set = r["settings"] as? [String: Any], let runOn = set["run_on"] as? String, !runOn.isEmpty { st.runOn = runOn }; self.ttsStatus = st
        }
    }
    func setTtsRunOn(_ runOn: String) { var st = ttsStatus; st.runOn = runOn; ttsStatus = st; Task { [weak self] in _ = await self?.api("POST", "/api/tts/settings", body: ["run_on": runOn], timeout: 10); self?.refreshTtsStatus() } }
    func installLocalTts(thenSpeak: (text: String, label: String)? = nil) {
        guard !ttsInstallingLocal else { return }
        let repairing = Self.needsLocalTtsRepair(); ttsInstallingLocal = true; flash(repairing ? "Updating Kokoro TTS lexicon (~6 MB)…" : "Downloading Kokoro TTS (~310 MB, one-time)…"); let bin = Self.hiveBin
        Task.detached(priority: .userInitiated) { [weak self] in
            let res = Self.runSync(bin, ["addon", "install", "kokoro-tts"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: true); WarmKokoroWorker.shared.shutdown()
            await MainActor.run { [weak self] in
                guard let self else { return }; self.ttsInstallingLocal = false; self.refreshTtsStatus()
                if res.0 && Self.isLocalTtsInstalled() { self.flash("Kokoro TTS voice is ready."); if let p = thenSpeak { self.playSpokenText(p.text, label: p.label) } }
                else if repairing, let p = thenSpeak { self.flash("Kokoro TTS failed (\(Self.summarizeTtsError(res.1, exitCode: 1))) — using system voice"); self.playSpokenText(p.text, label: p.label, forceSystemVoice: true) }
                else { let msg = res.1.trimmingCharacters(in: .whitespacesAndNewlines); self.flash(msg.isEmpty ? "Kokoro TTS install failed." : String(msg.prefix(160))) }
            }
        }
    }
    func finishTtsPlayback(session: Int) { guard session == ttsSessionSeq else { return }; Self.macTtsPlayer = nil; Self.macTtsSound = nil; ttsSpeaking = false; ttsLabel = "" }
    func stopReadAloud() {
        ttsSessionSeq &+= 1; ttsWorkTask?.cancel(); ttsWorkTask = nil; (Self.ttsLocalWorkerOverride ?? WarmKokoroWorker.shared).cancelInFlight()
        if let p = ttsLocalProc { WarmParakeetWorker.killProcess(p) }; ttsLocalProc = nil
        Self.macTtsPlayer?.delegate = nil; Self.macTtsPlayer?.stop(); Self.macTtsPlayer = nil; Self.macTtsSound?.delegate = nil; Self.macTtsSound?.stop(); Self.macTtsSound = nil
        MacTtsPlaybackDelegate.shared.clearAll(); if Self.macTtsSynth.isSpeaking || Self.macTtsSynth.isPaused { Self.macTtsSynth.stopSpeaking(at: .immediate) }
        ttsSpeaking = false; ttsLabel = ""
    }
    func downloadTtsAndSpeak() { guard let req = pendingTtsDownload else { return }; pendingTtsDownload = nil; installLocalTts(thenSpeak: (req.text, req.label)) }
    func useSystemVoiceAndSpeak() { guard let req = pendingTtsDownload else { return }; pendingTtsDownload = nil; ttsAllowSystemVoiceSession = true; playSpokenText(req.text, label: req.label, forceSystemVoice: true) }

    func playSpokenText(_ text: String, label: String = "Read Aloud", forceSystemVoice: Bool = false) {
        var chunks = Self.splitTtsChunks(text); if chunks.isEmpty { chunks = Self.splitTtsChunks(label) }; guard !chunks.isEmpty else { return }
        let clean = chunks.joined(separator: " "), localOk = Self.ttsForceLocalInstalledOverride ?? Self.isLocalTtsInstalled()
        if ttsStatus.localInstalled != localOk { var st = ttsStatus; st.localInstalled = localOk; ttsStatus = st }
        let forceSys = forceSystemVoice || ttsStatus.runOn == "browser"
        if !forceSys && !localOk && Self.ttsForceLocalInstalledOverride == nil && Self.needsLocalTtsRepair() && ttsStatus.runOn != "vm" { if ttsInstallingLocal { flash("Updating Kokoro TTS lexicon…"); return }; installLocalTts(thenSpeak: (clean, label)); return }
        if !forceSys && !localOk && !ttsStatus.vmInstalled && !ttsAllowSystemVoiceSession { pendingTtsDownload = PendingTtsDownload(text: clean, label: label, sizeMb: ttsStatus.sizeMb); return }
        stopReadAloud(); let mySeq = ttsSessionSeq; ttsSpeaking = true; ttsLabel = label
        let preferVmFirst = ttsStatus.runOn == "vm" && ttsStatus.vmInstalled, preferLocal = localOk && !preferVmFirst, preferVm = ttsStatus.vmInstalled
        ttsWorkTask = Task { [weak self] in
            guard let self else { return }; defer { if self.ttsSessionSeq == mySeq { self.finishTtsPlayback(session: mySeq) } }
            var localFailureReason: String? = nil, remainingIdx = 0
            if !forceSys && preferVmFirst {
                remainingIdx = await self.playVmChunks(chunks, start: 0, session: mySeq)
                if remainingIdx >= chunks.count { return }; if remainingIdx > 0 { localFailureReason = "server voice interrupted" }
            }
            if !forceSys && (preferLocal || (preferVmFirst && localOk && remainingIdx == 0)) {
                var nextTask: Task<WarmKokoroWorker.SynthResult, Never>? = nil; defer { nextTask?.cancel() }
                let startIdx = remainingIdx, firstT = Self.ttsFirstChunkTimeoutSeconds, nextT = Self.ttsNextChunkTimeoutSeconds
                nextTask = Task { [weak self] in guard let self else { return .cancelled }; return await self.synthLocalChunk(chunks[startIdx], idx: startIdx, session: mySeq, timeoutSeconds: firstT) }
                for idx in startIdx..<chunks.count {
                    guard let pending = nextTask else { break }; let res = await pending.value; nextTask = nil
                    guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { return }
                    let wavData: Data?
                    switch res {
                    case .wav(let d): let v = Self.validatePlayableWav(d); if v.ok { wavData = d } else { wavData = nil; localFailureReason = v.reason; NSLog("[Hive TTS] Kokoro chunk %d invalid (%@)", idx, v.reason) }
                    case .timedOut: wavData = nil; localFailureReason = "timed out"; NSLog("[Hive TTS] Kokoro chunk %d timed out", idx)
                    case .cancelled: return
                    case .failed(let msg): wavData = nil; localFailureReason = msg; NSLog("[Hive TTS] Kokoro chunk %d failed: %@", idx, msg)
                    case .unavailable: wavData = nil; localFailureReason = "local voice unavailable"
                    }
                    guard let wavData else { remainingIdx = idx; break }
                    if idx + 1 < chunks.count { let nt = chunks[idx + 1], ni = idx + 1; nextTask = Task { [weak self] in guard let self else { return .cancelled }; return await self.synthLocalChunk(nt, idx: ni, session: mySeq, timeoutSeconds: nextT) } }
                    guard await self.playTtsAudioAndWait(wavData, session: mySeq) else { guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { return }; localFailureReason = "audio output failed"; remainingIdx = idx; break }
                    guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { return }; remainingIdx = idx + 1
                }
                if remainingIdx >= chunks.count { return }
            }
            if !forceSys && preferVm && !preferVmFirst && remainingIdx == 0 {
                remainingIdx = await self.playVmChunks(chunks, start: 0, session: mySeq)
                if remainingIdx >= chunks.count { if let r = localFailureReason { self.flash("Kokoro TTS failed (\(r)) — used server voice") }; return }
            }
            guard !Task.isCancelled && self.ttsSessionSeq == mySeq, remainingIdx < chunks.count else { return }
            if let r = localFailureReason { self.flash("Kokoro TTS failed (\(r)) — using system voice") }
            if !(await self.speakWithSystemVoice(chunks[remainingIdx...].joined(separator: " "), session: mySeq)), !Task.isCancelled && self.ttsSessionSeq == mySeq { self.flash("Couldn’t play Read Aloud audio — check Mac Sound output") }
        }
    }
}
