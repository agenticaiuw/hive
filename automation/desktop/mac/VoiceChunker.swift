import Darwin
import Foundation

/// Deterministic PCM WAV chunking and word-overlap transcript stitching for long voice recordings (5–30+ minutes).
enum VoiceChunker {
    static let chunkThresholdSeconds: Double = 45.0
    static let minChunkSeconds: Double = 25.0
    static let targetChunkSeconds: Double = 35.0
    static let maxChunkSeconds: Double = 45.0
    static let overlapSeconds: Double = 1.5
    static let supportedRecordingDurationSeconds: Double = 3600.0
    static let silentValleyRmsThreshold: Double = 0.004

    struct ChunkPlan: Equatable {
        let range: Range<Int>
        let startSeconds: Double
        let endSeconds: Double
    }

    struct ExtractedChunk {
        let url: URL
        let stats: VoiceEngine.AudioStats
        let index: Int
        let total: Int
    }

    /// Splits PCM sample indices into ~45–60s segments preferring the lowest-energy silence valley near each boundary.
    /// Uses an O(1) sliding energy window so 30–60+ minute recordings (28M–57M+ samples) plan in milliseconds.
    static func planChunks(samples: [Int16], sampleRate: Int = 16_000) -> [ChunkPlan] {
        planChunks(sampleCount: samples.count, sampleRate: sampleRate) { samples[$0] }
    }

    static func planChunks(sampleCount n: Int, sampleRate: Int = 16_000, sampleAt: (Int) -> Int16) -> [ChunkPlan] {
        let sr = max(1, sampleRate)
        guard n > 0 else { return [] }
        let maxLen = Int(Double(sr) * maxChunkSeconds)
        if n <= maxLen {
            return [ChunkPlan(range: 0..<n, startSeconds: 0, endSeconds: Double(n) / Double(sr))]
        }
        let minLen = Int(Double(sr) * minChunkSeconds)
        let targetLen = Int(Double(sr) * targetChunkSeconds)
        let win = max(1, Int(Double(sr) * 0.25))
        let step = max(1, Int(Double(sr) * 0.05))
        let minAdvance = Int(Double(sr) * 18.0)
        let quietOverlap = Int(Double(sr) * 0.4)
        let speechOverlap = Int(Double(sr) * overlapSeconds)
        let inv = 1.0 / 32768.0

        var plans: [ChunkPlan] = []
        var start = 0
        while start < n {
            let remaining = n - start
            if remaining <= maxLen {
                plans.append(ChunkPlan(range: start..<n, startSeconds: Double(start) / Double(sr), endSeconds: Double(n) / Double(sr)))
                break
            }
            let searchLo = min(n - win, start + minLen)
            let searchHi = min(n - win, start + maxLen)
            var bestCut = min(n, start + targetLen)
            var bestRms = Double.greatestFiniteMagnitude
            if searchLo < searchHi {
                let bandLen = (searchHi + win) - searchLo
                var prefix = [Double](repeating: 0, count: bandLen + 1)
                for k in 0..<bandLen {
                    let f = Double(sampleAt(searchLo + k)) * inv
                    prefix[k + 1] = prefix[k] + f * f
                }
                var pos = searchLo
                while pos <= searchHi {
                    let off = pos - searchLo
                    let sumSq = prefix[off + win] - prefix[off]
                    let rms = sqrt(max(0, sumSq) / Double(win))
                    if rms < bestRms {
                        bestRms = rms
                        bestCut = pos + win / 2
                    }
                    pos += step
                }
            }
            let cut = max(start + minAdvance, min(n, bestCut))
            plans.append(ChunkPlan(range: start..<cut, startSeconds: Double(start) / Double(sr), endSeconds: Double(cut) / Double(sr)))
            if cut >= n { break }
            let overlap = bestRms < silentValleyRmsThreshold ? quietOverlap : speechOverlap
            let nextStart = max(start + minAdvance, cut - overlap)
            if nextStart >= n { break }
            start = nextStart
        }
        return plans
    }

    static func writePCM16Wav(pcmBytes: Data, sampleRate: Int, to url: URL) throws {
        let byteLen = pcmBytes.count - (pcmBytes.count % 2)
        var hdr = Data("RIFF".utf8)
        var riff = UInt32(36 + byteLen).littleEndian; hdr.append(Data(bytes: &riff, count: 4))
        hdr.append(Data("WAVEfmt ".utf8))
        var fmt = UInt32(16).littleEndian; hdr.append(Data(bytes: &fmt, count: 4))
        var pcm = UInt16(1).littleEndian, ch = UInt16(1).littleEndian
        hdr.append(Data(bytes: &pcm, count: 2)); hdr.append(Data(bytes: &ch, count: 2))
        var sr = UInt32(max(8_000, sampleRate)).littleEndian, br = UInt32(max(8_000, sampleRate) * 2).littleEndian
        hdr.append(Data(bytes: &sr, count: 4)); hdr.append(Data(bytes: &br, count: 4))
        var ba = UInt16(2).littleEndian, bps = UInt16(16).littleEndian
        hdr.append(Data(bytes: &ba, count: 2)); hdr.append(Data(bytes: &bps, count: 2))
        hdr.append(Data("data".utf8))
        var ds = UInt32(byteLen).littleEndian; hdr.append(Data(bytes: &ds, count: 4))
        var out = Data(capacity: 44 + byteLen)
        out.append(hdr)
        out.append(pcmBytes.prefix(byteLen))
        try out.write(to: url, options: .atomic)
    }

    static func writePCM16Wav(samples: ArraySlice<Int16>, sampleRate: Int, to url: URL) throws {
        let pcm = samples.withUnsafeBytes { Data($0) }
        try writePCM16Wav(pcmBytes: pcm, sampleRate: sampleRate, to: url)
    }

    static func loadMonoSamples(from wavURL: URL) -> (sampleRate: Int, samples: [Int16]) {
        guard let data = try? Data(contentsOf: wavURL, options: .mappedIfSafe), data.count > 44 else { return (16_000, []) }
        let info = VoiceEngine.wavHeaderInfo(data)
        let n = max(0, info.dataLength / 2)
        guard n > 0 else { return (info.sampleRate, []) }
        var out = [Int16](repeating: 0, count: n)
        data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            let ptr = base.advanced(by: info.dataOffset)
            for i in 0..<n { out[i] = Int16(littleEndian: ptr.loadUnaligned(fromByteOffset: i * 2, as: Int16.self)) }
        }
        return (info.sampleRate, out)
    }

    /// Memory-mapped chunk planner for arbitrarily long WAVs (30–60+ minutes) without copying the full PCM buffer into heap RAM.
    static func planWavChunks(from wavURL: URL) -> (sampleRate: Int, dataOffset: Int, plans: [ChunkPlan]) {
        guard let data = try? Data(contentsOf: wavURL, options: .mappedIfSafe), data.count > 44 else { return (16_000, 44, []) }
        let info = VoiceEngine.wavHeaderInfo(data)
        let n = max(0, info.dataLength / 2)
        guard n > 0 else { return (info.sampleRate, info.dataOffset, []) }
        let plans: [ChunkPlan] = data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return [] }
            let ptr = base.advanced(by: info.dataOffset)
            return planChunks(sampleCount: n, sampleRate: info.sampleRate) {
                Int16(littleEndian: ptr.loadUnaligned(fromByteOffset: $0 * 2, as: Int16.self))
            }
        }
        return (info.sampleRate, info.dataOffset, plans)
    }

    /// Extracts a single planned chunk directly from disk via FileHandle seek/read (O(chunkSize) RAM, supports 30–60+ min WAVs).
    static func extractSingleChunk(from wavURL: URL, dataOffset: Int, sampleRate: Int, plan: ChunkPlan, index: Int, total: Int, to segURL: URL) -> ExtractedChunk? {
        let byteStart = UInt64(dataOffset + plan.range.lowerBound * 2)
        let byteCount = plan.range.count * 2
        guard byteCount > 0, let fh = try? FileHandle(forReadingFrom: wavURL) else { return nil }
        defer { try? fh.close() }
        do {
            try fh.seek(toOffset: byteStart)
            guard let pcmBytes = try fh.read(upToCount: byteCount), pcmBytes.count >= 2 else { return nil }
            try writePCM16Wav(pcmBytes: pcmBytes, sampleRate: sampleRate, to: segURL)
            let stats = VoiceEngine.wavAudioStats(wavURL: segURL)
            return ExtractedChunk(url: segURL, stats: stats, index: index, total: total)
        } catch {
            return nil
        }
    }

    static func extractChunks(from wavURL: URL, tempDir: URL) -> [ExtractedChunk] {
        let planned = planWavChunks(from: wavURL)
        guard planned.plans.count > 1 else { return [] }
        try? FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        var chunks: [ExtractedChunk] = []
        for (idx, plan) in planned.plans.enumerated() {
            let segURL = tempDir.appendingPathComponent(String(format: "part-%03d.wav", idx + 1))
            guard let chunk = extractSingleChunk(from: wavURL, dataOffset: planned.dataOffset, sampleRate: planned.sampleRate, plan: plan, index: idx + 1, total: planned.plans.count, to: segURL) else { return [] }
            chunks.append(chunk)
        }
        return chunks
    }

    /// Joins sequential chunk transcripts while deduplicating repeated words across overlap boundaries.
    static func stitchTranscripts(_ parts: [String]) -> String {
        let punc = CharacterSet(charactersIn: ".,!?;:'\"()[]{}-—–…")
        let norm: (String) -> String = { $0.trimmingCharacters(in: punc).lowercased() }
        var out: [String] = []
        for raw in parts {
            let words = raw.split(whereSeparator: \.isWhitespace).map(String.init)
            guard !words.isEmpty else { continue }
            if !out.isEmpty {
                var best = 0
                let maxK = min(10, out.count, words.count)
                if maxK > 0 {
                    for k in stride(from: maxK, through: 1, by: -1) {
                        var match = true
                        for j in 0..<k where norm(out[out.count - k + j]) != norm(words[j]) { match = false; break }
                        if match { best = k; break }
                    }
                }
                out.append(contentsOf: words.dropFirst(best))
            } else {
                out.append(contentsOf: words)
            }
        }
        return out.joined(separator: " ")
    }

    /// Sequentially transcribes extracted chunks (>60s recordings), showing progress ("Transcribing part k/n…"),
    /// retrying a failed chunk once, skipping silent chunks, and stitching transcripts seamlessly without ever modifying the source WAV.
    @MainActor
    static func transcribeLongAudio(
        wav: URL,
        stats: VoiceEngine.AudioStats,
        isCurrent: @MainActor () -> Bool,
        onProgress: @MainActor (String) -> Void,
        onBeforeRetry: @MainActor () -> Void,
        transcribeChunk: @MainActor (URL, VoiceEngine.AudioStats, Double) async -> (text: String, failed: Bool)
    ) async -> (text: String, failed: Bool) {
        if stats.durationSeconds <= chunkThresholdSeconds {
            if isCurrent() { onProgress("") }
            return await transcribeChunk(wav, stats, VoiceEngine.perChunkTranscriptionBudget(durationSeconds: stats.durationSeconds))
        }
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("hive-voice-chunks-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let planned = await Task.detached(priority: .userInitiated) { planWavChunks(from: wav) }.value
        guard !Task.isCancelled, isCurrent() else { return ("", false) }
        guard planned.plans.count > 1 else {
            return await transcribeChunk(wav, stats, VoiceEngine.perChunkTranscriptionBudget(durationSeconds: stats.durationSeconds))
        }
        try? FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        var parts: [String] = []
        let total = planned.plans.count
        for (idx, plan) in planned.plans.enumerated() {
            guard !Task.isCancelled, isCurrent() else { return ("", false) }
            onProgress("Transcribing part \(idx + 1)/\(total)…")
            let segURL = tempDir.appendingPathComponent(String(format: "part-%03d.wav", idx + 1))
            let chunk = await Task.detached(priority: .userInitiated) {
                extractSingleChunk(from: wav, dataOffset: planned.dataOffset, sampleRate: planned.sampleRate, plan: plan, index: idx + 1, total: total, to: segURL)
            }.value
            defer { try? FileManager.default.removeItem(at: segURL) }
            guard !Task.isCancelled, isCurrent() else { return ("", false) }
            guard let chunk else { return ("", true) }
            if VoiceEngine.isSilentAudio(chunk.stats) { continue }
            let budget = VoiceEngine.perChunkTranscriptionBudget(durationSeconds: chunk.stats.durationSeconds)
            var res = await transcribeChunk(chunk.url, chunk.stats, budget)
            if res.failed && !Task.isCancelled && isCurrent() {
                onBeforeRetry()
                res = await transcribeChunk(chunk.url, chunk.stats, budget)
            }
            guard !Task.isCancelled, isCurrent() else { return ("", false) }
            if res.failed { return ("", true) }
            let clean = res.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !clean.isEmpty { parts.append(clean) }
        }
        if isCurrent() { onProgress("") }
        return (stitchTranscripts(parts), false)
    }
}

extension VoiceEngine {
    func transcribeAudio(wav: URL, stats: AudioStats, trackProgress: Bool, customBackend: (@Sendable (URL, AudioStats) async -> (text: String, failed: Bool))?) async -> (text: String, failed: Bool) {
        let stillCurrent: @MainActor () -> Bool = { [weak self] in
            guard let self, !Task.isCancelled else { return false }
            return trackProgress ? self.isTranscribing : true
        }
        return await VoiceChunker.transcribeLongAudio(
            wav: wav,
            stats: stats,
            isCurrent: stillCurrent,
            onProgress: { [weak self] msg in if trackProgress && stillCurrent() { self?.setTranscribingProgress(msg) } },
            onBeforeRetry: { [weak self] in if customBackend == nil { self?.restartWarmIfLocal() } },
            transcribeChunk: { [weak self] segWav, segStats, chunkBudget in
                if let customBackend { return await customBackend(segWav, segStats) }
                guard let self else { return ("", false) }
                return await self.runTranscription(wav: segWav, stats: segStats, budgetOverride: chunkBudget)
            }
        )
    }
}

/// Persistent in-memory NVIDIA Parakeet worker so the ~640 MB ONNX model loads once at Hive startup
/// and stays resident in RAM (~100-200ms per dictation instead of 3-4s cold reload every time).
final class WarmParakeetWorker: @unchecked Sendable {
    private let queue = DispatchQueue(label: "hive.voice.warm", qos: .userInitiated)
    private let customCommand: (executable: String, arguments: [String])?
    private let sttCmd = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let parakeetPy = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/.venv/bin/python3"
    private let parakeetDir = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"
    private let stateLock = NSLock()
    private var proc: Process?, activeProc: Process?, stdinHandle: FileHandle?, stdoutHandle: FileHandle?
    private var activeStdin: FileHandle?
    private enum AttemptResult { case text(String), failed, cancelled }
    private var buffer = Data(), ready = false, inFlightSeq: UInt64 = 0, inFlightFinish: ((AttemptResult) -> Void)?, inFlightTimeout: DispatchWorkItem?

    init(executable: String? = nil, arguments: [String] = []) {
        if let executable { self.customCommand = (executable, arguments) } else { self.customCommand = nil }
    }

    deinit { Self.killProcess(proc) }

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
        peak = max(abs(min(samples)), abs(max(samples)))
        if 0.0005 < peak < 0.18:
            gain = min(18.0, 0.55 / peak)
            return [x * gain for x in samples]
        return samples
    def decode_full(sr, samples):
        samples = normalize_quiet(samples)
        pad_lead = [0.0] * int(sr * 0.2)
        pad_trail = [0.0] * int(sr * 0.8)
        # Parakeet TDT decodes <=50s chunks cleanly in one pass; longer raw inputs are split at low-energy valleys.
        if len(samples) <= int(sr * 50.0):
            s = r.create_stream()
            s.accept_waveform(sr, pad_lead + samples + pad_trail)
            r.decode_stream(s)
            out = s.result.text.strip()
            del s
            if len(samples) > int(sr * 20.0):
                gc.collect()
            return out
        parts, i = [], 0
        overlap = int(sr * 1.5)
        while i < len(samples):
            if len(samples) - i <= int(sr * 48.0):
                seg = samples[i:]
                nxt = len(samples)
            else:
                cut = find_split(samples, sr, i, i + int(sr * 35.0), int(sr * 25.0), int(sr * 45.0))
                seg = samples[i:cut]
                nxt = max(i + int(sr * 18.0), cut - overlap)
            s = r.create_stream()
            s.accept_waveform(sr, pad_lead + seg + pad_trail)
            r.decode_stream(s)
            t = s.result.text.strip()
            del s
            if t:
                parts.append(t)
            gc.collect()
            if nxt >= len(samples):
                break
            i = nxt
        gc.collect()
        return join_chunks(parts)
    def load_samples(wav):
        inv = 1.0 / 32768.0
        try:
            with wave.open(wav, "rb") as w:
                sr, ch, n = w.getframerate(), w.getnchannels(), w.getnframes()
                raw = w.readframes(n) if n > 0 else b""
            if raw:
                pcm = array.array("h", raw)
                if ch > 1:
                    pcm = pcm[::ch]
                return sr, [x * inv for x in pcm]
        except Exception:
            pass
        # Fallback for audio interrupted before WAV header finalized (e.g. abrupt kill): 16 kHz mono s16le after 44B header.
        data = open(wav, "rb").read()
        if len(data) <= 44:
            return 16000, []
        body = data[44:len(data) - ((len(data) - 44) % 2)]
        pcm = array.array("h", body)
        return 16000, [x * inv for x in pcm]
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
    func shutdown() {
        cancelInFlight(rewarm: false)
        stateLock.lock()
        let p = activeProc, sIn = activeStdin
        activeProc = nil; activeStdin = nil
        stateLock.unlock()
        try? sIn?.close()
        Self.killProcess(p)
        queue.async { [weak self] in self?.resetLocked() }
    }
    func restart() { queue.async { [weak self] in self?.resetLocked(); self?.ensureReadyLocked() } }
    static func killProcess(_ p: Process?) {
        guard let p else { return }
        let pid = p.isRunning ? p.processIdentifier : 0
        if p.isRunning { p.terminate() }
        guard pid > 0 else { return }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 0.2) {
            if p.isRunning { kill(pid, SIGKILL) }
        }
    }

    func cancelInFlight(rewarm: Bool = false) {
        stateLock.lock(); inFlightSeq &+= 1; let cancelSeq = inFlightSeq
        let finish = inFlightFinish; inFlightFinish = nil
        let timeout = inFlightTimeout; inFlightTimeout = nil
        let p = activeProc, sIn = activeStdin
        if finish != nil { activeProc = nil; activeStdin = nil }
        stateLock.unlock()
        timeout?.cancel()
        if finish != nil {
            try? sIn?.close()
            Self.killProcess(p)
            if rewarm {
                queue.async { [weak self] in
                    guard let self else { return }
                    self.stateLock.lock(); let stillLatest = self.inFlightSeq == cancelSeq; self.stateLock.unlock()
                    if stillLatest { self.resetLocked(); self.ensureReadyLocked() }
                }
            }
        }
        finish?(.cancelled)
    }

    func transcribe(_ wavPath: String, timeoutSeconds: Double = 10.0) async -> String? {
        if Task.isCancelled { return nil }
        let t0 = ProcessInfo.processInfo.systemUptime
        switch await transcribeOnce(wavPath, timeoutSeconds: timeoutSeconds) {
        case .text(let s): return s
        case .cancelled: return nil
        case .failed:
            let elapsed = ProcessInfo.processInfo.systemUptime - t0
            guard !Task.isCancelled, elapsed < min(3.0, timeoutSeconds * 0.5) else { return nil }
            if case .text(let s) = await transcribeOnce(wavPath, timeoutSeconds: max(2.0, timeoutSeconds - elapsed)) { return s }
            return nil
        }
    }

    private func transcribeOnce(_ wavPath: String, timeoutSeconds: Double) async -> AttemptResult {
        if Task.isCancelled { return .cancelled }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                stateLock.lock(); let early = Task.isCancelled; inFlightSeq &+= 1; let seq = inFlightSeq; stateLock.unlock()
                if early { cont.resume(returning: .cancelled); return }
                let resumeLock = NSLock(); var resumed = false
                let finish: (AttemptResult) -> Void = { [weak self] val in
                    resumeLock.lock(); let go = !resumed; resumed = true; resumeLock.unlock()
                    if let self {
                        self.stateLock.lock(); var t: DispatchWorkItem?
                        if self.inFlightSeq == seq { self.inFlightFinish = nil; t = self.inFlightTimeout; self.inFlightTimeout = nil }
                        self.stateLock.unlock(); t?.cancel()
                    }
                    if go { cont.resume(returning: val) }
                }
                let timeout = DispatchWorkItem { [weak self] in
                    guard let self else { finish(.failed); return }
                    self.stateLock.lock()
                    let cur = self.inFlightSeq == seq
                    let p = cur ? self.activeProc : nil
                    let sIn = cur ? self.activeStdin : nil
                    if cur { self.activeProc = nil; self.activeStdin = nil }
                    self.stateLock.unlock()
                    if cur {
                        try? sIn?.close()
                        Self.killProcess(p)
                    }
                    finish(.failed)
                }
                stateLock.lock()
                if Task.isCancelled || inFlightSeq != seq { stateLock.unlock(); finish(.cancelled); return }
                inFlightFinish = finish; inFlightTimeout = timeout; stateLock.unlock()
                DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + max(2.0, timeoutSeconds), execute: timeout)
                queue.async { [weak self] in
                    guard let self else { finish(.failed); return }
                    let alive: () -> Bool = { self.stateLock.lock(); defer { self.stateLock.unlock() }; return self.inFlightSeq == seq && self.inFlightFinish != nil }
                    guard alive(), self.ensureReadyLocked(), alive(), let input = self.stdinHandle, let payload = (wavPath + "\n").data(using: .utf8) else {
                        if !alive() { self.resetLocked() }
                        finish(alive() ? .failed : .cancelled); return
                    }
                    do { try input.write(contentsOf: payload) } catch { self.resetLocked(); finish(alive() ? .failed : .cancelled); return }
                    guard let line = self.readLineLocked(), alive(), let data = line.data(using: .utf8),
                          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                          let text = obj["text"] as? String else { self.resetLocked(); finish(alive() ? .failed : .cancelled); return }
                    finish(.text(text))
                }
            }
        } onCancel: { self.cancelInFlight(rewarm: true) }
    }

    private func resetLocked() {
        try? stdinHandle?.close(); try? stdoutHandle?.close()
        Self.killProcess(proc)
        stateLock.lock(); activeProc = nil; activeStdin = nil; stateLock.unlock()
        proc = nil; stdinHandle = nil; stdoutHandle = nil; buffer.removeAll(); ready = false
    }

    private func readLineLocked() -> String? {
        guard let out = stdoutHandle else { return nil }
        let fd = out.fileDescriptor
        guard fd >= 0 else { return nil }
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            if let nl = buffer.firstIndex(of: 0x0a) {
                let lineData = buffer.subdata(in: buffer.startIndex..<nl)
                buffer.removeSubrange(buffer.startIndex...nl)
                return String(data: lineData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            var n: ssize_t = 0
            repeat {
                n = Darwin.read(fd, &chunk, chunk.count)
            } while n < 0 && errno == EINTR
            if n <= 0 { return nil }
            buffer.append(chunk, count: Int(n))
        }
    }

    @discardableResult
    private func ensureReadyLocked() -> Bool {
        if ready, let p = proc, p.isRunning { return true }
        resetLocked()
        let fm = FileManager.default, p = Process()
        if let custom = customCommand {
            p.executableURL = URL(fileURLWithPath: custom.executable); p.arguments = custom.arguments
        } else if fm.isExecutableFile(atPath: parakeetPy), fm.fileExists(atPath: parakeetDir + "/encoder.int8.onnx") {
            p.executableURL = URL(fileURLWithPath: parakeetPy); p.arguments = ["-u", "-c", Self.serveScript, parakeetDir]
        } else if fm.isExecutableFile(atPath: sttCmd), (try? String(contentsOfFile: sttCmd, encoding: .utf8))?.contains("--serve") == true {
            p.executableURL = URL(fileURLWithPath: sttCmd); p.arguments = ["--serve"]
        } else { return false }
        let inPipe = Pipe(), outPipe = Pipe()
        p.standardInput = inPipe; p.standardOutput = outPipe
        // Never attach an undrained stderr pipe: sherpa-onnx/ONNX runtime logs can fill 64 KB and deadlock the worker.
        p.standardError = FileHandle.nullDevice; p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
        do { try p.run() } catch { return false }
        let inH = inPipe.fileHandleForWriting, outH = outPipe.fileHandleForReading
        if inH.fileDescriptor >= 0 { _ = fcntl(inH.fileDescriptor, F_SETNOSIGPIPE, 1) }
        proc = p; stdinHandle = inH; stdoutHandle = outH; buffer.removeAll()
        stateLock.lock(); activeProc = p; activeStdin = inH; stateLock.unlock()
        while let line = readLineLocked() { if line == "READY" { ready = true; return true } }
        resetLocked(); return false
    }
}
