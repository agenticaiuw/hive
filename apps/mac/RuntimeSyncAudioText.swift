import Foundation

// MARK: - Read Aloud Pure Text, Chunking & WAV Validation Helpers

extension IdeStore {
    nonisolated static var localTtsCmdPath: String { NSHomeDirectory() + "/.config/hive/tts-cmd" }
    nonisolated static var localTtsVenvPythonPath: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/.venv/bin/python3" }
    nonisolated static var localTtsModelDir: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/kokoro-en-v0_19" }
    nonisolated static var localTtsModelPath: String { localTtsModelDir + "/model.onnx" }
    nonisolated static var localTtsVoicesPath: String { localTtsModelDir + "/voices.bin" }
    nonisolated static var localTtsTokensPath: String { localTtsModelDir + "/tokens.txt" }
    nonisolated static var localTtsLexiconPath: String { localTtsModelDir + "/lexicon-en-us.txt" }
    nonisolated static func isLocalTtsLexiconReady(at path: String = localTtsLexiconPath) -> Bool { ((try? FileManager.default.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0) >= 100_000 }
    nonisolated static func isLocalTtsInstalled(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default; return (fm.isExecutableFile(atPath: cmdPath) || fm.isExecutableFile(atPath: localTtsVenvPythonPath)) && fm.fileExists(atPath: modelPath) && isLocalTtsLexiconReady(at: lexiconPath)
    }
    nonisolated static func needsLocalTtsRepair(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default; return fm.fileExists(atPath: modelPath) && (!(fm.isExecutableFile(atPath: cmdPath) || fm.isExecutableFile(atPath: localTtsVenvPythonPath)) || !isLocalTtsLexiconReady(at: lexiconPath))
    }
    nonisolated static func localTtsSupportsServe(cmdPath: String = localTtsCmdPath) -> Bool { FileManager.default.isExecutableFile(atPath: cmdPath) && (((try? String(contentsOfFile: cmdPath, encoding: .utf8)) ?? "").contains("--serve")) }
    nonisolated static func summarizeTtsError(_ stderr: String, exitCode: Int32) -> String {
        let lines = stderr.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        var clean = lines.last(where: { !$0.contains("OOV word skipped:") }) ?? lines.last ?? ""
        if let r = clean.range(of: #":\d+\s+"#, options: .regularExpression), clean[..<r.lowerBound].contains(".h:") || clean[..<r.lowerBound].contains(".cc:") { clean = String(clean[r.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines) }
        return clean.isEmpty ? (exitCode != 0 ? "exit \(exitCode)" : "empty audio") : (clean.count > 96 ? String(clean.prefix(95)) + "…" : clean)
    }

    nonisolated static func stripSpeechMarkdown(_ raw: String) -> String {
        var s = [
            (#"<(details|script|style|svg)\b[^>]*>[\s\S]*?</\1>"#, " "), (#"```[\s\S]*?```"#, " "),
            (#"!\[([^\]]*)\]\([^)]+\)"#, "$1"), (#"\[([^\]]+)\]\([^)]+\)"#, "$1"), (#"(?:https?|file|hive)://[^\s<>)\]"'`]+"#, " "),
            (#"<[^>]+>"#, " "), (#"(?m)^\s*\|?[-: ]+\|[-:| ]*$"#, " "), (#"(?m)^\s*[-*\u2022\u00b7]+\s+"#, ""), (#"(?m)^\s*#{1,6}\s+"#, ""),
            (#"[`*_~#>\[\]\u25b8\u25be\u25b6\u25bc\u25ba\u25c4\u2022\u00b7\u25a0\u2713\u2714\u2717\u2715]+"#, " "), (#"\|+"#, ", "),
        ].reduce(raw) { acc, p in (try? NSRegularExpression(pattern: p.0, options: [.caseInsensitive]))?.stringByReplacingMatches(in: acc, range: NSRange(acc.startIndex..., in: acc), withTemplate: p.1) ?? acc }
        for (e, r) in [("&amp;", " and "), ("&nbsp;", " "), ("&lt;", " "), ("&gt;", " "), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'")] { s = s.replacingOccurrences(of: e, with: r) }
        s = [(#"\s+([,.;:!?])"#, "$1"), (#"(?:,\s*){2,}"#, ", "), (#"\s+"#, " ")].reduce(s) { acc, p in (try? NSRegularExpression(pattern: p.0))?.stringByReplacingMatches(in: acc, range: NSRange(acc.startIndex..., in: acc), withTemplate: p.1) ?? acc }
        return s.trimmingCharacters(in: CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: ",")))
    }

    nonisolated static func splitTtsChunks(_ raw: String, maxChars: Int = 3600, firstMax: Int = 110, restMax: Int = 260) -> [String] {
        let clean = String(stripSpeechMarkdown(raw).prefix(maxChars)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return [] }
        let parts = clean.replacingOccurrences(of: #"(?<=[.!?])\s+"#, with: "\n", options: .regularExpression).split(separator: "\n").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        var out: [String] = [], buf = ""
        let splitLong: (String) -> String = { text in
            var slice = text
            while !slice.isEmpty {
                let lim = out.isEmpty ? firstMax : restMax; if slice.count <= lim { return slice }
                let head = String(slice.prefix(lim)), cut = head.lastIndex(where: { ",;: ".contains($0) }).flatMap { $0 > head.startIndex ? $0 : nil } ?? head.endIndex
                let piece = String(head[..<cut]).trimmingCharacters(in: .whitespacesAndNewlines); if !piece.isEmpty { out.append(piece) }
                slice = String(slice[cut...]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            return ""
        }
        for p in parts {
            let lim = out.isEmpty ? firstMax : restMax
            if buf.isEmpty { buf = splitLong(p) } else if buf.count + 1 + p.count <= lim { buf += " " + p } else { out.append(buf); buf = splitLong(p) }
        }
        return buf.isEmpty ? out : out + [buf]
    }

    nonisolated static func buildTaskOutcomeSpeechText(title: String, outcome: String, outcomeHtml: String = "", why: String = "", need: String = "") -> String {
        let t = stripSpeechMarkdown(title)
        var body = stripSpeechMarkdown(outcome); if body.isEmpty { body = stripSpeechMarkdown(outcomeHtml) }
        if body.isEmpty { body = [stripSpeechMarkdown(why), stripSpeechMarkdown(need)].filter { !$0.isEmpty }.joined(separator: ". ") }
        if body.isEmpty { return t }
        if t.isEmpty || body.lowercased().hasPrefix(t.lowercased()) { return body }
        return t + (".!?".contains(t.last ?? " ") ? " " : ". ") + body
    }

    nonisolated static func validatePlayableWav(_ data: Data) -> (ok: Bool, duration: Double, peak: Int, reason: String) {
        guard data.count > 44 else { return (false, 0, 0, "empty audio") }
        guard data.prefix(4) == Data("RIFF".utf8), data.subdata(in: 8..<12) == Data("WAVE".utf8) else { return data.count >= 128 ? (true, 0, 1, "") : (false, 0, 0, "invalid audio") }
        let info = VoiceEngine.wavHeaderInfo(data); guard info.dataLength >= 2 else { return (false, 0, 0, "empty audio") }
        let dur = Double(info.dataLength) / Double(max(1, info.sampleRate * 2)); guard dur >= 0.05 else { return (false, dur, 0, "empty audio") }
        var peak = 0
        data.withUnsafeBytes { raw in
            guard let ptr = raw.baseAddress?.advanced(by: info.dataOffset) else { return }
            for i in 0..<(info.dataLength / 2) {
                let s = Int(Int16(littleEndian: ptr.loadUnaligned(fromByteOffset: i * 2, as: Int16.self)))
                let a = s == Int(Int16.min) ? 32768 : abs(s); if a > peak { peak = a }
            }
        }
        return peak >= 16 ? (true, dur, peak, "") : (false, dur, peak, "silent audio")
    }
}
