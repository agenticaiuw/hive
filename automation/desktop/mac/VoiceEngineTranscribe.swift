import Foundation
import Speech

// MARK: - Transcription Pipeline & Transcript History

extension VoiceEngine {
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

    func handleEmptyTranscript(wav: URL, destination: Target, stats: AudioStats, failed: Bool, silent: Bool, allowAlert: Bool = false, inputInfo: InputDeviceInfo? = nil) {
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
        composerDraftKey = nil
        switch destination {
        case .composer, .idea: resetToIdle()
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

    func transcribe(_ destination: Target, wav: URL?, generation: UInt64, stats precomputed: AudioStats? = nil, maxBudgetOverride: Double? = nil, persistHistory: Bool = true, customBackend: (@Sendable (URL, AudioStats) async -> (text: String, failed: Bool))? = nil) async {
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

    func saveTranscript(_ words: String, target: Target) {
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
}
