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
