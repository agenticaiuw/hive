import Darwin
import Foundation

/// Persistent in-memory NVIDIA Parakeet worker so the ~640 MB ONNX model loads once at Hive startup
/// and stays resident in RAM (~100-200ms per dictation instead of 3-4s cold reload every time).
final class WarmParakeetWorker: @unchecked Sendable {
    let queue = DispatchQueue(label: "hive.voice.warm", qos: .userInitiated)
    let customCommand: (executable: String, arguments: [String])?
    let sttCmd = NSHomeDirectory() + "/.config/hive/stt-cmd"
    let parakeetPy = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/.venv/bin/python3"
    let parakeetDir = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"
    let stateLock = NSLock()
    var proc: Process?, activeProc: Process?, stdinHandle: FileHandle?, stdoutHandle: FileHandle?
    var activeStdin: FileHandle?
    enum AttemptResult { case text(String), failed, cancelled }
    var buffer = Data(), ready = false, inFlightSeq: UInt64 = 0, inFlightFinish: ((AttemptResult) -> Void)?, inFlightTimeout: DispatchWorkItem?

    init(executable: String? = nil, arguments: [String] = []) {
        if let executable { self.customCommand = (executable, arguments) } else { self.customCommand = nil }
    }

    deinit { Self.killProcess(proc) }

    static let serveScript = """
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
}

extension WarmParakeetWorker {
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
