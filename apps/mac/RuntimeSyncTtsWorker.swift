import AppKit
import AVFoundation
import Darwin
import Foundation

@MainActor
final class MacTtsPlaybackDelegate: NSObject, AVSpeechSynthesizerDelegate, AVAudioPlayerDelegate, NSSoundDelegate {
    static let shared = MacTtsPlaybackDelegate()
    private struct Entry { let session: Int; let onStart: (() -> Void)?; let onFinish: ((Bool) -> Void)? }
    private var entries: [ObjectIdentifier: Entry] = [:]
    func bind(_ obj: AnyObject, session: Int, onStart: (() -> Void)? = nil, onFinish: ((Bool) -> Void)? = nil) { entries[ObjectIdentifier(obj)] = Entry(session: session, onStart: onStart, onFinish: onFinish) }
    func unbind(_ obj: AnyObject) { entries.removeValue(forKey: ObjectIdentifier(obj)) }
    func clearAll() { let cbs = entries.values.compactMap(\.onFinish); entries.removeAll(); cbs.forEach { $0(false) } }
    private func started(_ obj: AnyObject) { entries[ObjectIdentifier(obj)]?.onStart?() }
    private func complete(_ obj: AnyObject, ok: Bool) {
        guard let e = entries.removeValue(forKey: ObjectIdentifier(obj)) else { return }
        if let cb = e.onFinish { cb(ok) } else { IdeStore.shared.finishTtsPlayback(session: e.session) }
    }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didStart utterance: AVSpeechUtterance) { Task { @MainActor in Self.shared.started(utterance) } }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) { Task { @MainActor in Self.shared.complete(utterance, ok: true) } }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) { Task { @MainActor in Self.shared.complete(utterance, ok: false) } }
    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) { Task { @MainActor in Self.shared.complete(player, ok: flag) } }
    nonisolated func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) { Task { @MainActor in Self.shared.complete(player, ok: false) } }
    nonisolated func sound(_ sound: NSSound, didFinishPlaying flag: Bool) { Task { @MainActor in Self.shared.complete(sound, ok: flag) } }
}

/// Persistent warm Kokoro ONNX worker using POSIX poll/read, strict per-chunk deadlines, and immediate cancellation.
final class WarmKokoroWorker: @unchecked Sendable {
    static let shared = WarmKokoroWorker()
    enum SynthResult: Sendable { case wav(Data), failed(String), timedOut, cancelled, unavailable }
    private enum ReadLineStatus { case line(String), timedOut, cancelled, eof }
    private let queue = DispatchQueue(label: "hive.tts.kokoro.warm", qos: .userInitiated), stateLock = NSLock()
    private let customCommand: (executable: String, arguments: [String])?, idleShutdownSeconds: Double
    private var proc: Process?, activeProc: Process?, stdinHandle: FileHandle?, stdoutHandle: FileHandle?, errFilePath: String?
    private var buffer = Data(), ready = false, inFlightSeq: UInt64 = 0, inFlightFinish: ((SynthResult) -> Void)?, idleWork: DispatchWorkItem?

    init(executable: String? = nil, arguments: [String] = [], idleShutdownSeconds: Double = 180.0) {
        self.customCommand = executable.map { ($0, arguments) }; self.idleShutdownSeconds = idleShutdownSeconds
    }
    deinit { WarmParakeetWorker.killProcess(proc); if let p = errFilePath { try? FileManager.default.removeItem(atPath: p) } }

    static let serveScript = """
    import array, json, os, re, sys, wave, sherpa_onnx
    d, th = sys.argv[1], (int(sys.argv[2]) if len(sys.argv) > 2 and sys.argv[2] else 4)
    O = 'zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen'.split()
    T = '  twenty thirty forty fifty sixty seventy eighty ninety'.split(' '); U = {'mo':'month','yr':'year','hr':'hour','wk':'week','day':'day'}
    def iw(n):
        if n < 0: return 'minus ' + iw(-n)
        if n < 20: return O[n]
        if n < 100: return T[n//10] + ('' if n%10==0 else ' ' + O[n%10])
        if n < 1000: return O[n//100] + ' hundred' + ('' if n%100==0 else ' ' + iw(n%100))
        for sc, nm in ((10**9,'billion'),(10**6,'million'),(10**3,'thousand')):
            if n >= sc: return iw(n//sc) + ' ' + nm + ('' if n%sc==0 else ' ' + iw(n%sc))
        return ' '.join(O[int(c)] for c in str(n))
    def ns(m):
        raw, s = m.group(0), m.group(0).replace(',', '')
        if '.' in s: a, b = s.split('.', 1); return iw(int(a)) + ' point ' + ' '.join(O[int(c)] for c in b if c.isdigit())
        v = int(s)
        if ',' not in raw and len(s) == 4 and 1900 <= v <= 2099 and not (2000 <= v <= 2009):
            hi, lo = v//100, v%100; return iw(hi) + (' hundred' if lo==0 else (' oh ' if lo<10 else ' ') + iw(lo))
        return iw(v) if v < 10**12 else ' '.join(O[int(c)] for c in s)
    def norm(t):
        for a, b in (('\\u2019',"'"),('\\u2018',"'"),('\\u201c','"'),('\\u201d','"')): t = t.replace(a, b)
        num = r'([0-9]+(?:,[0-9]{3})*(?:\\.[0-9]+)?)'
        t = re.sub(r'\\$' + num + r'\\s*/\\s*(mo|yr|hr|wk|day)\\b', lambda m: f"{m.group(1)} dollars a {U[m.group(2).lower()]}", t, flags=re.I)
        t = re.sub(r'\\$' + num, lambda m: f"{m.group(1)} {'dollar' if m.group(1)=='1' else 'dollars'}", t)
        t = re.sub(num + r'%', lambda m: f'{m.group(1)} percent', t)
        t = re.sub(r'\\b([0-9]{1,2}):([0-9]{2})(?:\\s*(am|pm))?\\b', lambda m: ' '.join(x for x in (iw(int(m.group(1))), ('oh ' + iw(int(m.group(2))) if 0<int(m.group(2))<10 else ('' if int(m.group(2))==0 else iw(int(m.group(2))))), m.group(3) or '') if x), t, flags=re.I)
        t = re.sub(r'\\b[0-9]{1,3}(?:,[0-9]{3})+(?:\\.[0-9]+)?\\b|\\b[0-9]+(?:\\.[0-9]+)?\\b', ns, t)
        for k, v in (('&',' and '),('+',' plus '),('=',' equals '),('\\u2014',', '),('\\u2013',', '),('(',', '),(')',', '),('/',' ')): t = t.replace(k, v)
        return re.sub(r'\\s+', ' ', t).strip(' ,')
    kw = dict(model=f'{d}/model.onnx', voices=f'{d}/voices.bin', tokens=f'{d}/tokens.txt', data_dir=f'{d}/espeak-ng-data')
    if os.path.exists(f'{d}/lexicon-en-us.txt'): kw['lexicon'] = f'{d}/lexicon-en-us.txt'
    tts = sherpa_onnx.OfflineTts(sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(kokoro=sherpa_onnx.OfflineTtsKokoroModelConfig(**kw), num_threads=th, provider='cpu'), max_num_sentences=1))
    print('READY', flush=True)
    for line in sys.stdin:
        if not line.strip(): continue
        try:
            r = json.loads(line); out_wav = str(r.get('out', '')); text = norm(str(r.get('text', '')).strip())
            if not text or not out_wav: print(json.dumps({'ok': False, 'error': 'nothing to speak'}), flush=True); continue
            a = tts.generate(text, sid=int(r.get('sid', 0)), speed=float(r.get('speed', 1.05)))
            if not a.samples or a.sample_rate <= 0: print(json.dumps({'ok': False, 'error': 'kokoro generated empty audio'}), flush=True); continue
            if max(abs(min(a.samples)), abs(max(a.samples))) < 1e-4: print(json.dumps({'ok': False, 'error': 'kokoro generated silent audio'}), flush=True); continue
            pcm = array.array('h', (max(-32767, min(32767, int(s * 32767.0))) for s in a.samples)); tmp = out_wav + '.tmp'
            with wave.open(tmp, 'wb') as w: w.setnchannels(1); w.setsampwidth(2); w.setframerate(a.sample_rate); w.writeframes(pcm.tobytes())
            os.replace(tmp, out_wav); print(json.dumps({'ok': True, 'out': out_wav, 'pid': os.getpid()}), flush=True)
        except Exception as e: print(json.dumps({'ok': False, 'error': str(e)}), flush=True)
    """

    func cancelInFlight() {
        stateLock.lock(); inFlightSeq &+= 1; let finish = inFlightFinish; inFlightFinish = nil
        let p = (finish != nil) ? activeProc : nil; if finish != nil { activeProc = nil }; stateLock.unlock()
        if let p { WarmParakeetWorker.killProcess(p) }; finish?(.cancelled)
    }
    func shutdown() {
        cancelInFlight(); stateLock.lock(); let p = activeProc; activeProc = nil; let iw = idleWork; idleWork = nil; stateLock.unlock()
        iw?.cancel(); WarmParakeetWorker.killProcess(p); queue.async { [weak self] in self?.resetLocked() }
    }
    private func bumpIdleTimer() {
        guard idleShutdownSeconds > 0 else { return }
        let work = DispatchWorkItem { [weak self] in self?.stateLock.lock(); let busy = self?.inFlightFinish != nil; self?.stateLock.unlock(); if !busy { self?.shutdown() } }
        stateLock.lock(); idleWork?.cancel(); idleWork = work; stateLock.unlock(); DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + idleShutdownSeconds, execute: work)
    }

    func synthesize(_ text: String, outWav: String, sid: Int = 0, speed: Double = 1.05, timeoutSeconds: Double = 12.0) async -> SynthResult {
        if Task.isCancelled { return .cancelled }
        let t0 = ProcessInfo.processInfo.systemUptime, first = await synthesizeOnce(text, outWav: outWav, sid: sid, speed: speed, timeoutSeconds: timeoutSeconds)
        if case .failed = first, !Task.isCancelled, (ProcessInfo.processInfo.systemUptime - t0) < min(2.0, timeoutSeconds * 0.4) {
            return await synthesizeOnce(text, outWav: outWav, sid: sid, speed: speed, timeoutSeconds: max(2.0, timeoutSeconds - (ProcessInfo.processInfo.systemUptime - t0)))
        }
        return first
    }

    private func synthesizeOnce(_ text: String, outWav: String, sid: Int, speed: Double, timeoutSeconds: Double) async -> SynthResult {
        if Task.isCancelled { return .cancelled }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                stateLock.lock(); let early = Task.isCancelled; inFlightSeq &+= 1; let seq = inFlightSeq; stateLock.unlock()
                if early { cont.resume(returning: .cancelled); return }
                let resumeLock = NSLock(); var resumed = false
                let finish: (SynthResult) -> Void = { [weak self] val in
                    resumeLock.lock(); let go = !resumed; resumed = true; resumeLock.unlock()
                    if let self { self.stateLock.lock(); if self.inFlightSeq == seq { self.inFlightFinish = nil }; self.stateLock.unlock() }
                    if go { cont.resume(returning: val) }
                }
                stateLock.lock(); if Task.isCancelled || inFlightSeq != seq { stateLock.unlock(); finish(.cancelled); return }; inFlightFinish = finish; stateLock.unlock()
                let deadline = ProcessInfo.processInfo.systemUptime + max(0.3, timeoutSeconds)
                queue.async { [weak self] in
                    guard let self else { finish(.failed("worker deallocated")); return }
                    let alive: () -> Bool = { self.stateLock.lock(); defer { self.stateLock.unlock() }; return self.inFlightSeq == seq && self.inFlightFinish != nil }
                    if let fail = self.ensureReadyLocked(deadline: deadline, alive: alive) { if case .unavailable = fail {} else { self.resetLocked() }; finish(fail); return }
                    guard alive(), let input = self.stdinHandle, let payload = safeJSONData(["text": text, "out": outWav, "sid": sid, "speed": speed]) else { self.resetLocked(); finish(alive() ? .failed("invalid tts request") : .cancelled); return }
                    do { try input.write(contentsOf: payload + Data([0x0A])) } catch { let tail = self.readStderrTailLocked(); self.resetLocked(); finish(alive() ? .failed(tail.isEmpty ? "worker stdin closed" : tail) : .cancelled); return }
                    switch self.readLineLocked(deadline: deadline, alive: alive) {
                    case .line(let raw):
                        guard alive() else { try? FileManager.default.removeItem(atPath: outWav); finish(.cancelled); return }
                        let obj = (try? JSONSerialization.jsonObject(with: Data(raw.utf8))) as? [String: Any]; self.bumpIdleTimer()
                        if obj?["ok"] as? Bool == true, let wav = try? Data(contentsOf: URL(fileURLWithPath: outWav)), !wav.isEmpty { try? FileManager.default.removeItem(atPath: outWav); finish(.wav(wav)) }
                        else { try? FileManager.default.removeItem(atPath: outWav); finish(.failed((obj?["error"] as? String) ?? "synthesis failed")) }
                    case .timedOut: self.resetLocked(); try? FileManager.default.removeItem(atPath: outWav); finish(.timedOut)
                    case .cancelled: self.resetLocked(); try? FileManager.default.removeItem(atPath: outWav); finish(.cancelled)
                    case .eof: let tail = self.readStderrTailLocked(); self.resetLocked(); try? FileManager.default.removeItem(atPath: outWav); finish(alive() ? .failed(tail.isEmpty ? "worker exited unexpectedly" : tail) : .cancelled)
                    }
                }
            }
        } onCancel: { self.cancelInFlight() }
    }

    private func readStderrTailLocked() -> String {
        guard let p = errFilePath, let data = try? Data(contentsOf: URL(fileURLWithPath: p)), !data.isEmpty else { return "" }
        return IdeStore.summarizeTtsError(String(decoding: data.suffix(2048), as: UTF8.self), exitCode: proc?.isRunning == false ? (proc?.terminationStatus ?? 1) : 1)
    }
    private func resetLocked() {
        try? stdinHandle?.close(); try? stdoutHandle?.close(); WarmParakeetWorker.killProcess(proc); stateLock.lock(); activeProc = nil; stateLock.unlock()
        if let p = errFilePath { try? FileManager.default.removeItem(atPath: p); errFilePath = nil }; proc = nil; stdinHandle = nil; stdoutHandle = nil; buffer.removeAll(); ready = false
    }
    private func readLineLocked(deadline: TimeInterval, alive: () -> Bool) -> ReadLineStatus {
        guard let fd = stdoutHandle?.fileDescriptor, fd >= 0 else { return .eof }; var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            if let nl = buffer.firstIndex(of: 0x0a) { let lineData = buffer.subdata(in: buffer.startIndex..<nl); buffer.removeSubrange(buffer.startIndex...nl); return .line(String(decoding: lineData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)) }
            if !alive() { return .cancelled }; let rem = deadline - ProcessInfo.processInfo.systemUptime; if rem <= 0 { return .timedOut }
            var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0); let rc = Darwin.poll(&pfd, 1, Int32(max(10, min(100, Int(rem * 1000.0)))))
            if rc == 0 { continue }; if rc < 0 { if errno == EINTR { continue }; return .eof }
            if (pfd.revents & Int16(POLLIN)) != 0 { var n: ssize_t = 0; repeat { n = Darwin.read(fd, &chunk, chunk.count) } while n < 0 && errno == EINTR; if n > 0 { buffer.append(chunk, count: Int(n)); continue }; return .eof }
            if (pfd.revents & Int16(POLLHUP | POLLERR | POLLNVAL)) != 0 { return .eof }
        }
    }
    private func ensureReadyLocked(deadline: TimeInterval, alive: () -> Bool) -> SynthResult? {
        if ready, let p = proc, p.isRunning { return nil }; resetLocked(); let fm = FileManager.default, p = Process()
        if let custom = customCommand { p.executableURL = URL(fileURLWithPath: custom.executable); p.arguments = custom.arguments }
        else if IdeStore.localTtsSupportsServe() { p.executableURL = URL(fileURLWithPath: IdeStore.localTtsCmdPath); p.arguments = ["--serve"] }
        else if fm.isExecutableFile(atPath: IdeStore.localTtsVenvPythonPath), fm.fileExists(atPath: IdeStore.localTtsModelPath), fm.fileExists(atPath: IdeStore.localTtsVoicesPath), fm.fileExists(atPath: IdeStore.localTtsTokensPath) {
            p.executableURL = URL(fileURLWithPath: IdeStore.localTtsVenvPythonPath); p.arguments = ["-u", "-c", Self.serveScript, IdeStore.localTtsModelDir, "\(min(6, max(2, ProcessInfo.processInfo.activeProcessorCount - 2)))"]
        } else { return .unavailable }
        let inPipe = Pipe(), outPipe = Pipe(), errPath = NSTemporaryDirectory() + "hive-mac-tts-worker-\(UUID().uuidString.prefix(8)).err"
        fm.createFile(atPath: errPath, contents: nil); let errH = FileHandle(forWritingAtPath: errPath)
        p.standardInput = inPipe; p.standardOutput = outPipe; p.standardError = errH ?? FileHandle.nullDevice; p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
        do { try p.run() } catch { try? errH?.close(); try? fm.removeItem(atPath: errPath); return .failed(error.localizedDescription) }
        try? errH?.close(); let inH = inPipe.fileHandleForWriting, outH = outPipe.fileHandleForReading
        if inH.fileDescriptor >= 0 { _ = fcntl(inH.fileDescriptor, F_SETNOSIGPIPE, 1) }
        proc = p; stdinHandle = inH; stdoutHandle = outH; errFilePath = errPath; buffer.removeAll(); stateLock.lock(); activeProc = p; stateLock.unlock()
        while true {
            switch readLineLocked(deadline: deadline, alive: alive) {
            case .line(let line): if line == "READY" { ready = true; bumpIdleTimer(); return nil }
            case .timedOut: return .timedOut; case .cancelled: return .cancelled
            case .eof: let tail = readStderrTailLocked(); return .failed(tail.isEmpty ? "worker failed before ready" : tail)
            }
        }
    }
}
