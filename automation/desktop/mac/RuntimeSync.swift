import AppKit
import AVFoundation
import Darwin
import Foundation
import SwiftUI
import UniformTypeIdentifiers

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

// MARK: - Updates, Local-First Path Mapping, Sleep Failover & Full Hive Setup Export/Import
extension IdeStore {
    /// Map VM-internal `/opt/<name>` paths cleanly to the owner's local Mac checkout (`~/<name>`) when present,
    /// so Mac sessions, `Open Folder`, and composer pills never show `/opt/hive` when `~/hive` is the real checkout.
    nonisolated static func resolveLocalPath(_ rawPath: String, slug: String = "", home: String = NSHomeDirectory(), exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> String {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines), cleanSlug = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("/opt/") {
            let tail = String(trimmed.dropFirst("/opt/".count)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if !tail.isEmpty { let macCand = (home as NSString).appendingPathComponent(tail); if exists(macCand) { return macCand } }
        }
        if !trimmed.isEmpty { return trimmed }
        if !cleanSlug.isEmpty { let macCand = (home as NSString).appendingPathComponent(cleanSlug); if exists(macCand) { return macCand } }
        return ""
    }

    nonisolated static func displayFolderPath(_ rawPath: String, slug: String = "", home: String = NSHomeDirectory(), exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> String {
        let resolved = resolveLocalPath(rawPath, slug: slug, home: home, exists: exists)
        guard !resolved.isEmpty else { return "" }
        return resolved == home ? "~" : (resolved.hasPrefix(home + "/") ? "~/" + String(resolved.dropFirst(home.count + 1)) : resolved)
    }

    enum MacUpdatePhase: Equatable { case upToDate, available, readyToRestart }
    enum InstallSourceChoice: Equatable { case buildLocal, stageLocalApp, staged, downloadRemote(String), none }
    enum BuildFailureFallback: Equatable { case staged, downloadRemote(String), none }
    nonisolated static var pendingUpdateBundlePath: String { NSHomeDirectory() + "/.config/hive/pending-update/Hive.app" }
    nonisolated static let latestReleaseVersionURL = URL(string: "https://hive-releases.pages.dev/latest/version")!
    nonisolated static let latestReleaseZipURL = URL(string: "https://hive-releases.pages.dev/latest/Hive-Mac.zip")!
    nonisolated static let fallbackReleaseVersionURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/version")!
    nonisolated static let fallbackReleaseZipURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.zip")!
    nonisolated static let remoteCheckInterval: TimeInterval = 120, localCheckoutCheckInterval: TimeInterval = 30
    static var remoteReleaseSha: String? = nil, localCheckoutSha: String? = nil, localCheckoutDirtyMacSwift = false, localCheckoutDirtyMacSwiftDate: Date? = nil, localCheckoutRepoDirty = false, localCheckoutIsAncestor = false, lastInstallError: String? = nil
    private static var remoteReleaseIsAncestor = false, remoteAncestorTargetSha: String? = nil, localCheckoutAncestorTargetSha: String? = nil, lastRemoteReleaseCheck: Date = .distantPast, remoteCheckInFlight = false, lastLocalCheckoutCheck: Date = .distantPast, localCheckoutCheckInFlight = false, acceptedStagedWhileDirty = false, acceptedStagedFallbackSha: String? = nil
    private static var pendingTrustKey = "", pendingTrusted = true, pendingAncKey = "", pendingIsAncestor = false, sourceTrustKey = "", sourceTrusted = false, sourceAncKey = "", sourceIsAncestor = false, trustCheckInFlight = false

    nonisolated static func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool) -> MacUpdatePhase {
        newerSourceAvailable ? .available : ((staleOnDisk || stagedPending) ? .readyToRestart : .upToDate)
    }

    nonisolated static func validGitSha(_ raw: String?) -> String? {
        guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), (7...12).contains(s.count),
              s.unicodeScalars.allSatisfy({ ($0 >= "0" && $0 <= "9") || ($0 >= "a" && $0 <= "f") }) else { return nil }
        return s
    }

    nonisolated static func sameGitSha(_ a: String?, _ b: String?) -> Bool {
        guard let x = validGitSha(a), let y = validGitSha(b) else { return false }
        let n = min(x.count, y.count); return x.prefix(n) == y.prefix(n)
    }

    nonisolated static func bundleGitSha(at bundlePath: String) -> String? {
        validGitSha(NSDictionary(contentsOfFile: (bundlePath as NSString).appendingPathComponent("Contents/Info.plist"))?["HiveGitSha"] as? String)
    }

    nonisolated static func bundleShortVersion(at bundlePath: String) -> String? {
        let p = NSDictionary(contentsOfFile: (bundlePath as NSString).appendingPathComponent("Contents/Info.plist"))
        let s = ((p?["CFBundleShortVersionString"] as? String) ?? (p?["CFBundleVersion"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return s.isEmpty ? nil : s
    }

    nonisolated static func compareBundleVersions(_ a: String?, _ b: String?) -> ComparisonResult? {
        guard let sa = a?.trimmingCharacters(in: .whitespacesAndNewlines), !sa.isEmpty,
              let sb = b?.trimmingCharacters(in: .whitespacesAndNewlines), !sb.isEmpty else { return nil }
        let rawA = sa.split(separator: "."), rawB = sb.split(separator: "."), pa = rawA.compactMap { Int($0) }, pb = rawB.compactMap { Int($0) }
        guard !pa.isEmpty, !pb.isEmpty, pa.count == rawA.count, pb.count == rawB.count else { return nil }
        for i in 0..<max(pa.count, pb.count) {
            let va = i < pa.count ? pa[i] : 0, vb = i < pb.count ? pb[i] : 0
            if va != vb { return va > vb ? .orderedDescending : .orderedAscending }
        }
        return .orderedSame
    }

    nonisolated static func effectiveReadySha(runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool) -> String? {
        if stagedPending { return validGitSha(pendingSha) ?? (staleOnDisk ? validGitSha(diskSha) : nil) ?? validGitSha(runningSha) }
        return staleOnDisk ? (validGitSha(diskSha) ?? validGitSha(runningSha)) : validGitSha(runningSha)
    }

    nonisolated static func isNotarizedAndStapled(at path: String) -> Bool {
        let spctlOk = (try? spawnTool("/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", path], wait: true)) == 0
        return spctlOk && ((try? spawnTool("/usr/bin/xcrun", ["stapler", "validate", path], wait: true)) == 0)
    }

    nonisolated private static func ensureMinExeDate(at bundlePath: String, minDate: Date) {
        let exe = bundlePath + "/Contents/MacOS/HiveIDE"
        if (((try? FileManager.default.attributesOfItem(atPath: exe)[.modificationDate]) as? Date) ?? .distantPast) < minDate { try? FileManager.default.setAttributes([.modificationDate: minDate], ofItemAtPath: exe) }
    }

    nonisolated private static func isCandidateNewer(_ candidate: String?, runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool, isAncestor: Bool) -> Bool {
        guard let cand = validGitSha(candidate), !isAncestor,
              let base = effectiveReadySha(runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending) ?? validGitSha(runningSha),
              !sameGitSha(base, cand) else { return false }
        return !sameGitSha(runningSha, cand)
    }

    nonisolated static func isLocalCheckoutNewer(runningSha: String?, checkoutSha: String?, pendingSha: String?, stagedPending: Bool, dirtyMacSwift: Bool, dirtyDate: Date?, baselineDate: Date, hasBuildScript: Bool, checkoutIsAncestor: Bool = false, diskSha: String? = nil, staleOnDisk: Bool = false) -> Bool {
        guard hasBuildScript else { return false }
        if dirtyMacSwift, let d = dirtyDate, d.timeIntervalSince(baselineDate) > 5 { return true }
        return isCandidateNewer(checkoutSha, runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending, isAncestor: checkoutIsAncestor)
    }

    nonisolated static func isRemoteReleaseNewer(runningSha: String?, remoteSha: String?, pendingSha: String?, stagedPending: Bool, staleOnDisk: Bool, newerLocalSource: Bool, remoteAlreadyAncestor: Bool = false, diskSha: String? = nil) -> Bool {
        isCandidateNewer(remoteSha, runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending, isAncestor: remoteAlreadyAncestor)
    }

    nonisolated static func isStagedPendingNewerThanInstalled(pendingValid: Bool, pendingSha: String?, pendingVersion: String?, pendingDate: Date?, installedSha: String?, installedVersion: String?, installedDate: Date?, runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, pendingIsAncestorOfInstalled: Bool = false) -> Bool {
        guard pendingValid else { return false }
        let baseVer = installedVersion ?? runningVersion, baseSha = validGitSha(installedSha) ?? validGitSha(runningSha), baseDate = installedDate ?? runningDate ?? .distantPast
        if let cmp = compareBundleVersions(pendingVersion, baseVer), cmp != .orderedSame { return cmp == .orderedDescending }
        if let pSha = validGitSha(pendingSha), let bSha = baseSha, !sameGitSha(pSha, bSha) { return !pendingIsAncestorOfInstalled }
        return pendingDate.map { $0.timeIntervalSince(baseDate) > 5 } ?? false
    }

    nonisolated static func shouldPruneStalePending(pendingExists: Bool, pendingValid: Bool, pendingSha: String?, pendingVersion: String?, pendingDate: Date?, installedSha: String?, installedVersion: String?, installedDate: Date?, runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, pendingIsAncestorOfInstalled: Bool = false) -> Bool {
        guard pendingExists else { return false }
        return !isStagedPendingNewerThanInstalled(pendingValid: pendingValid, pendingSha: pendingSha, pendingVersion: pendingVersion, pendingDate: pendingDate, installedSha: installedSha, installedVersion: installedVersion, installedDate: installedDate, runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, pendingIsAncestorOfInstalled: pendingIsAncestorOfInstalled)
    }

    nonisolated static func selectNewestInstallSource(
        effectiveReadySha: String?, baselineDate: Date, remoteSha: String?, remAncReady: Bool,
        checkoutSha: String?, headAncReady: Bool, remAncHead: Bool, headAncRem: Bool,
        dirtyDate: Date?, hasBuildScript: Bool, localAppSha: String?, localAppDate: Date?,
        remAncApp: Bool, headAncApp: Bool,
        repoIsDirty: Bool = false, stagedPendingValidNewer: Bool = false, appAncReady: Bool = false
    ) -> InstallSourceChoice {
        let rem = validGitSha(remoteSha), head = validGitSha(checkoutSha), appSha = validGitSha(localAppSha), ready = validGitSha(effectiveReadySha)
        let appNewer = localAppDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false
        let appAhead = appNewer && appSha != nil && !appAncReady && !sameGitSha(ready, appSha)
        let dirtyNewer = dirtyDate.map { $0.timeIntervalSince(baselineDate) > 5 && $0.timeIntervalSince(localAppDate ?? .distantPast) > 5 } ?? false
        let remNewer = rem.map { !remAncReady && !sameGitSha(ready, $0) } ?? false
        let isDirty = repoIsDirty || dirtyDate != nil
        if isDirty {
            if let rem, remNewer { return (appSha != nil && (sameGitSha(appSha, rem) || remAncApp) && !dirtyNewer) ? .stageLocalApp : .downloadRemote(rem) }
            if appAhead { return .stageLocalApp }
            if stagedPendingValidNewer { return .staged }
        }
        if dirtyNewer && hasBuildScript { return .buildLocal }
        let headNewer = head.map { !headAncReady && !sameGitSha(ready, $0) } ?? false
        let headAhead = head.map { h in rem.map { !sameGitSha(h, $0) && !headAncRem && remAncHead } ?? headNewer } ?? false
        if headAhead && headNewer, let head {
            if appSha != nil && (sameGitSha(appSha, head) || headAncApp) && !dirtyNewer { return .stageLocalApp }
            if hasBuildScript { return .buildLocal }
        }
        if let rem, remNewer { return (appSha != nil && (sameGitSha(appSha, rem) || remAncApp) && !dirtyNewer) ? .stageLocalApp : .downloadRemote(rem) }
        if appNewer && !appAncReady && ((dirtyDate.map { (localAppDate?.timeIntervalSince($0) ?? -.greatestFiniteMagnitude) >= -5 } ?? false) || !sameGitSha(ready, appSha)) { return .stageLocalApp }
        if stagedPendingValidNewer { return .staged }
        return .none
    }

    nonisolated static func fallbackRemoteReleaseSha(
        forceLocalBuild: Bool, failedChoice: InstallSourceChoice, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool
    ) -> String? {
        guard !forceLocalBuild, failedChoice == .buildLocal,
              let rem = validGitSha(remoteSha), !remAncReady,
              !sameGitSha(effectiveReadySha, rem) else { return nil }
        return rem
    }

    nonisolated static func fallbackAfterLocalBuildFailure(forceLocalBuild: Bool, failedChoice: InstallSourceChoice, stagedPendingValidNewer: Bool, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool) -> BuildFailureFallback {
        guard !forceLocalBuild, failedChoice == .buildLocal else { return .none }
        if stagedPendingValidNewer { return .staged }
        return fallbackRemoteReleaseSha(forceLocalBuild: forceLocalBuild, failedChoice: failedChoice, effectiveReadySha: effectiveReadySha, remoteSha: remoteSha, remAncReady: remAncReady).map(BuildFailureFallback.downloadRemote) ?? .none
    }

    nonisolated static func isUpdateFailureDetail(_ detail: String) -> Bool {
        detail.hasPrefix("Install failed") || detail.hasPrefix("Local build failed")
    }

    nonisolated static func effectiveUpdateDetail(phase: MacUpdatePhase, defaultDetail: String, lastInstallError: String?) -> String {
        if phase == .available, let err = lastInstallError, !err.isEmpty { return err }
        return defaultDetail
    }

    nonisolated static func updateInstallProgressLabel(detail: String) -> String {
        let low = detail.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if low.hasPrefix("building") || low.hasPrefix("[phase ") { return "Building local update…" }
        if low.hasPrefix("downloading") || low.contains("falling back to github release") { return "Downloading update…" }
        return "Installing…"
    }

    nonisolated static func writeUpdateBuildLog(_ output: String, to logPath: String) {
        let dir = (logPath as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        try? output.write(toFile: logPath, atomically: true, encoding: .utf8)
    }

    nonisolated static func extractBuildErrorLine(from output: String) -> String {
        let lines = output.split(whereSeparator: \.isNewline).map { String($0).replacingOccurrences(of: "\u{001B}\\[[0-9;]*[A-Za-z]", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let isCodeErr: (String) -> Bool = { $0.hasPrefix("error[E") || $0.range(of: #"^[^|"'`]+:\d+(:\d+)?: error\[E"#, options: .regularExpression) != nil }
        let isPlainErr: (String) -> Bool = { $0.lowercased().hasPrefix("error:") || $0.range(of: #"^[^|"'`\s][^|"'`]*: error:\s"#, options: [.regularExpression, .caseInsensitive]) != nil }
        let isGeneric: (String) -> Bool = { l in
            let low = l.lowercased()
            return ["error: could not compile", "error: aborting due to", "error: build failed", "error: process didn't exit successfully", "error: failed to compile"].contains { low.hasPrefix($0) } || low == "** build failed **"
        }
        let picked = lines.first { (isCodeErr($0) || isPlainErr($0)) && !isGeneric($0) } ?? lines.first { isCodeErr($0) || isPlainErr($0) } ?? lines.first { $0.lowercased().hasPrefix("fatal:") } ?? lines.last ?? "build failed"
        return picked.count > 120 ? String(picked.prefix(119)) + "…" : picked
    }

    nonisolated static func formatLocalBuildFailure(output: String, hasLocalWipEdits: Bool, writeLogTo logPath: String? = nil) -> String {
        if let logPath { writeUpdateBuildLog(output, to: logPath) }
        let summary = extractBuildErrorLine(from: output)
        let prefix = hasLocalWipEdits ? "Local build failed (~/hive has uncommitted edits)" : "Local build failed"
        return "\(prefix): \(summary) — log: ~/.config/hive/last-update-build.log"
    }

    nonisolated static func readInstallMeta(at path: String = NSHomeDirectory() + "/.config/hive/last-install-meta") -> (ver: String?, sha: String?, installedAt: Date?) {
        guard let raw = try? String(contentsOfFile: path, encoding: .utf8) else { return (nil, nil, nil) }
        var ver: String? = nil, sha: String? = nil, ts: Date? = nil
        for line in raw.split(whereSeparator: \.isNewline) {
            let p = line.split(separator: "=", maxSplits: 1); guard p.count == 2 else { continue }
            let k = p[0].trimmingCharacters(in: .whitespaces), v = p[1].trimmingCharacters(in: .whitespaces)
            if k == "ver", !v.isEmpty { ver = v } else if k == "sha" { sha = validGitSha(v) } else if k == "installed_at", let s = TimeInterval(v) { ts = Date(timeIntervalSince1970: s) }
        }
        return (ver, sha, ts)
    }

    nonisolated private static func cacheBustedURL(_ base: URL, key: String, value: String) -> URL {
        var comps = URLComponents(url: base, resolvingAgainstBaseURL: false)
        comps?.queryItems = [URLQueryItem(name: key, value: value)]
        return comps?.url ?? base
    }

    nonisolated private static func fetchLatestRemoteReleaseSha(timeout: TimeInterval = 8) async -> String? {
        for base in [latestReleaseVersionURL, fallbackReleaseVersionURL] {
            let req = URLRequest(url: cacheBustedURL(base, key: "ts", value: "\(Int(Date().timeIntervalSince1970))"), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
            if let (data, resp) = try? await URLSession.shared.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200,
               let sha = validGitSha(String(data: data, encoding: .utf8)) {
                return sha
            }
        }
        return nil
    }

    nonisolated private static func gitIsAncestor(repoDir: String, ancestor: String, descendant: String) -> Bool {
        guard let a = validGitSha(ancestor), let d = validGitSha(descendant) else { return false }
        if sameGitSha(a, d) { return true }
        return (try? spawnTool("/usr/bin/git", ["-C", repoDir, "merge-base", "--is-ancestor", a, d], wait: true)) == 0
    }

    nonisolated private static func inspectLocalCheckout(repoDir: String) -> (headSha: String?, dirty: Bool, dirtyDate: Date?, repoDirty: Bool) {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return (nil, false, nil, false) }
        let headRes = runSync("/usr/bin/git", ["-C", repoDir, "rev-parse", "--short=12", "HEAD"], cwd: repoDir, pathEnv: "")
        let headSha = headRes.0 ? validGitSha(headRes.1) : nil
        let dirtyRes = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--", "automation/desktop/mac/*.swift", "automation/browser", "automation/desktop/package.sh"], cwd: repoDir, pathEnv: "")
        let dirtyNonEmpty = dirtyRes.0 && !dirtyRes.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let dirtyDates = dirtyRes.0 ? dirtyRes.1.split(whereSeparator: \.isNewline).compactMap { line -> Date? in
            guard line.count > 3 else { return nil }
            let rel = String(line.dropFirst(3)).trimmingCharacters(in: .whitespaces).components(separatedBy: " -> ").last ?? ""
            return (try? FileManager.default.attributesOfItem(atPath: (repoDir as NSString).appendingPathComponent(rel))[.modificationDate]) as? Date
        } : []
        let repoDirty = dirtyNonEmpty || hasUncommittedRepoEdits(repoDir: repoDir)
        return (headSha, !dirtyDates.isEmpty, dirtyDates.max(), repoDirty)
    }

    nonisolated private static func isStagedPendingValidAndNewer(pendingPath: String, installedPath: String, runningSha: String?, runningVersion: String?, runningDate: Date?, repoDir: String, hasGit: Bool) -> Bool {
        let fm = FileManager.default, pendingExe = pendingPath + "/Contents/MacOS/HiveIDE"
        guard fm.fileExists(atPath: pendingPath), fm.fileExists(atPath: pendingExe), isNotarizedAndStapled(at: pendingPath) else { return false }
        let exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let pSha = bundleGitSha(at: pendingPath), dSha = bundleGitSha(at: installedPath), baseSha = validGitSha(dSha) ?? validGitSha(runningSha)
        let pAnc = hasGit && pSha != nil && baseSha != nil && !sameGitSha(pSha, baseSha) && gitIsAncestor(repoDir: repoDir, ancestor: pSha!, descendant: baseSha!)
        return isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: pSha, pendingVersion: bundleShortVersion(at: pendingPath), pendingDate: exeDate(pendingExe), installedSha: dSha, installedVersion: bundleShortVersion(at: installedPath), installedDate: exeDate(installedPath + "/Contents/MacOS/HiveIDE"), runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, pendingIsAncestorOfInstalled: pAnc)
    }

    private func refreshBundleTrustIfNeeded(pendingPath: String, pKey: String, pSha: String?, sourcePath: String, sKey: String, sSha: String?, baseSha: String?) {
        let fm = FileManager.default, repoDir = NSHomeDirectory() + "/hive", pAncKey = "\(pSha ?? "")|\(baseSha ?? "")", sAncKey = "\(sSha ?? "")|\(baseSha ?? "")"
        let needP = !pKey.isEmpty && (Self.pendingTrustKey != pKey || Self.pendingAncKey != pAncKey), needS = !sKey.isEmpty && (Self.sourceTrustKey != sKey || Self.sourceAncKey != sAncKey)
        guard (needP || needS), !Self.trustCheckInFlight else { return }
        Self.trustCheckInFlight = true
        Task.detached(priority: .utility) {
            let hasGit = fm.fileExists(atPath: repoDir + "/.git")
            let anc: (String?) -> Bool = { s in hasGit && s != nil && baseSha != nil && !Self.sameGitSha(s, baseSha) && Self.gitIsAncestor(repoDir: repoDir, ancestor: s!, descendant: baseSha!) }
            let pTrust = needP ? Self.isNotarizedAndStapled(at: pendingPath) : false, pAnc = needP ? anc(pSha) : false
            let sTrust = needS ? Self.isNotarizedAndStapled(at: sourcePath) : false, sAnc = needS ? anc(sSha) : false
            await MainActor.run { [weak self] in
                Self.trustCheckInFlight = false
                if needP { Self.pendingTrustKey = pKey; Self.pendingTrusted = pTrust; Self.pendingAncKey = pAncKey; Self.pendingIsAncestor = pAnc }
                if needS { Self.sourceTrustKey = sKey; Self.sourceTrusted = sTrust; Self.sourceAncKey = sAncKey; Self.sourceIsAncestor = sAnc }
                _ = self?.evaluateLocalAndCachedUpdate()
            }
        }
    }

    private func evaluateLocalAndCachedUpdate() -> (runDate: Date, diskDate: Date?, pendingDate: Date?, runSha: String?, effectiveReadySha: String?, baselineDate: Date, stale: Bool, stagedPending: Bool, newerLocalSource: Bool, localCheckoutNewer: Bool, remoteAvailable: Bool, remoteSha: String?) {
        let fm = FileManager.default, exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let diskPath = "/Applications/Hive.app", sourcePath = NSHomeDirectory() + "/hive/target/Hive.app", pendingPath = Self.pendingUpdateBundlePath
        let rawRunDate = exeDate(Bundle.main.executableURL?.path ?? diskPath + "/Contents/MacOS/HiveIDE") ?? .distantPast
        let runSha = Self.validGitSha(Bundle.main.object(forInfoDictionaryKey: "HiveGitSha") as? String), runVer = Self.bundleShortVersion(at: Bundle.main.bundlePath)
        let meta = Self.readInstallMeta(), metaOk = meta.installedAt != nil && (meta.ver == nil || meta.ver == runVer) && (meta.sha == nil || Self.sameGitSha(meta.sha, runSha))
        let runDate = metaOk ? max(rawRunDate, meta.installedAt!) : rawRunDate
        let diskDate = exeDate(diskPath + "/Contents/MacOS/HiveIDE"), diskSha = Self.bundleGitSha(at: diskPath), diskVer = Self.bundleShortVersion(at: diskPath)
        let pendingExe = pendingPath + "/Contents/MacOS/HiveIDE", pendingExists = fm.fileExists(atPath: pendingExe)
        let pendingDate = exeDate(pendingExe), pendingSha = Self.bundleGitSha(at: pendingPath), pendingVer = Self.bundleShortVersion(at: pendingPath)
        let sourceExe = sourcePath + "/Contents/MacOS/HiveIDE", sourceDate = exeDate(sourceExe), sourceSha = Self.bundleGitSha(at: sourcePath), sourceVer = Self.bundleShortVersion(at: sourcePath)
        let stale = VoiceEngine.isExecutableStaleOnDisk()
        let baseSha = Self.validGitSha(diskSha) ?? runSha
        let pKey = pendingExists ? "\(pendingSha ?? "")|\(pendingVer ?? "")|\(Int(pendingDate?.timeIntervalSince1970 ?? 0))" : ""
        let sKey = fm.fileExists(atPath: sourceExe) ? "\(sourceSha ?? "")|\(sourceVer ?? "")|\(Int(sourceDate?.timeIntervalSince1970 ?? 0))" : ""
        refreshBundleTrustIfNeeded(pendingPath: pendingPath, pKey: pKey, pSha: pendingSha, sourcePath: sourcePath, sKey: sKey, sSha: sourceSha, baseSha: baseSha)
        let pTrusted = pendingExists && (Self.pendingTrustKey == pKey ? Self.pendingTrusted : true)
        let pAnc = Self.pendingAncKey == "\(pendingSha ?? "")|\(baseSha ?? "")" ? Self.pendingIsAncestor : false
        let stagedPending = Self.isStagedPendingNewerThanInstalled(pendingValid: pTrusted, pendingSha: pendingSha, pendingVersion: pendingVer, pendingDate: pendingDate, installedSha: diskSha, installedVersion: diskVer, installedDate: diskDate, runningSha: runSha, runningVersion: runVer, runningDate: runDate, pendingIsAncestorOfInstalled: pAnc)
        if !macUpdateInstalling, pendingExists, Self.pendingTrustKey == pKey, Self.shouldPruneStalePending(pendingExists: true, pendingValid: Self.pendingTrusted, pendingSha: pendingSha, pendingVersion: pendingVer, pendingDate: pendingDate, installedSha: diskSha, installedVersion: diskVer, installedDate: diskDate, runningSha: runSha, runningVersion: runVer, runningDate: runDate, pendingIsAncestorOfInstalled: pAnc) {
            try? fm.removeItem(atPath: (pendingPath as NSString).deletingLastPathComponent)
        }
        let readySha = Self.effectiveReadySha(runningSha: runSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: stale, stagedPending: stagedPending)
        let readyVer = stagedPending ? (pendingVer ?? (stale ? diskVer : runVer)) : (stale ? (diskVer ?? runVer) : runVer)
        let baselineDate = max(runDate, stagedPending ? (pendingDate ?? .distantPast) : .distantPast, stale ? (diskDate ?? .distantPast) : .distantPast)
        let hasPkg = fm.fileExists(atPath: NSHomeDirectory() + "/hive/automation/desktop/package.sh"), checkoutSha = Self.localCheckoutSha
        let repoDirty = Self.localCheckoutRepoDirty || Self.localCheckoutDirtyMacSwift
        let sTrusted = Self.sourceTrustKey == sKey && Self.sourceTrusted, sAnc = Self.sourceAncKey == "\(sourceSha ?? "")|\(readySha ?? "")" && Self.sourceIsAncestor
        let sourceNewerVer = Self.compareBundleVersions(sourceVer, readyVer) == .orderedDescending
        let sourceNewerSha = sourceSha != nil && !Self.sameGitSha(sourceSha, readySha) && !sAnc
        let newerLocalSource = sTrusted && (sourceNewerVer || ((sourceDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false) && sourceNewerSha))
        let checkoutAncestor = Self.localCheckoutIsAncestor && Self.sameGitSha(Self.localCheckoutAncestorTargetSha, readySha)
        let remoteAncestor = Self.remoteReleaseIsAncestor && Self.sameGitSha(Self.remoteAncestorTargetSha, readySha)
        let localCheckoutNewer = !repoDirty && Self.isLocalCheckoutNewer(runningSha: runSha, checkoutSha: checkoutSha, pendingSha: pendingSha, stagedPending: stagedPending, dirtyMacSwift: false, dirtyDate: nil, baselineDate: baselineDate, hasBuildScript: hasPkg, checkoutIsAncestor: checkoutAncestor, diskSha: diskSha, staleOnDisk: stale)
        let remoteSha = Self.remoteReleaseSha
        let remoteAvailable = Self.isRemoteReleaseNewer(runningSha: runSha, remoteSha: remoteSha, pendingSha: pendingSha, stagedPending: stagedPending, staleOnDisk: stale, newerLocalSource: newerLocalSource, remoteAlreadyAncestor: remoteAncestor, diskSha: diskSha)
        if !stagedPending || !repoDirty { Self.acceptedStagedWhileDirty = false }
        if !stagedPending || !Self.sameGitSha(Self.acceptedStagedFallbackSha, checkoutSha) { Self.acceptedStagedFallbackSha = nil }
        let phase = Self.macUpdatePhase(staleOnDisk: stale, stagedPending: stagedPending, newerSourceAvailable: newerLocalSource || localCheckoutNewer || remoteAvailable)
        let oldAvailable = macUpdateAvailable, oldRestart = macUpdateNeedsRestart, oldStaged = macUpdateStaged, oldDetail = macUpdateDetail
        let nextAvailable = phase == .available, nextStaged = stagedPending && phase == .readyToRestart, nextRestart = phase == .readyToRestart
        if macUpdateAvailable != nextAvailable { macUpdateAvailable = nextAvailable }
        if macUpdateStaged != nextStaged { macUpdateStaged = nextStaged }
        if macUpdateNeedsRestart != nextRestart { macUpdateNeedsRestart = nextRestart }
        let defaultDetail: String
        if phase == .readyToRestart {
            Self.lastInstallError = nil
            defaultDetail = stale && !stagedPending ? "Update installed on disk — restart Hive when ready" : "Installed — restart Hive when ready (or applies on next quit)"
        } else if remoteAvailable, let sha = remoteSha, (!localCheckoutNewer || Self.sameGitSha(sha, checkoutSha)) { defaultDetail = stagedPending ? "Newer GitHub release (\(sha.prefix(7))) supersedes staged update — installs without restarting" : "New GitHub release (\(sha.prefix(7))) — installs without restarting" }
        else if localCheckoutNewer { defaultDetail = checkoutSha.map { "Local checkout (\($0.prefix(7))) is newer — builds, notarizes, and stages locally" } ?? "Local checkout has updates — builds, notarizes, and stages locally" }
        else if newerLocalSource { let fmt = DateFormatter(); fmt.dateFormat = "h:mm a"; defaultDetail = "New build ready (\(fmt.string(from: sourceDate ?? Date()))) — installs without restarting" }
        else { Self.lastInstallError = nil; defaultDetail = "Up to date" }
        if !macUpdateInstalling {
            let nextDetail = Self.effectiveUpdateDetail(phase: phase, defaultDetail: defaultDetail, lastInstallError: Self.lastInstallError)
            if macUpdateDetail != nextDetail { macUpdateDetail = nextDetail }
        }
        if oldAvailable != macUpdateAvailable || oldRestart != macUpdateNeedsRestart || oldStaged != macUpdateStaged || oldDetail != macUpdateDetail { NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
        return (runDate, diskDate, pendingDate, runSha, readySha, baselineDate, stale, stagedPending, newerLocalSource, localCheckoutNewer, remoteAvailable, remoteSha)
    }

    private func refreshLocalCheckoutStatusIfDue(targetSha: String?, force: Bool = false) {
        let repoDir = NSHomeDirectory() + "/hive", now = Date()
        let targetChanged = Self.localCheckoutSha != nil && !Self.sameGitSha(Self.localCheckoutAncestorTargetSha, targetSha)
        guard FileManager.default.fileExists(atPath: repoDir + "/.git"), !Self.localCheckoutCheckInFlight,
              force || targetChanged || now.timeIntervalSince(Self.lastLocalCheckoutCheck) >= Self.localCheckoutCheckInterval else { return }
        Self.lastLocalCheckoutCheck = now; Self.localCheckoutCheckInFlight = true
        Task.detached(priority: .utility) {
            let info = Self.inspectLocalCheckout(repoDir: repoDir)
            let isAncestor = info.headSha != nil && targetSha != nil && !Self.sameGitSha(info.headSha, targetSha)
                && Self.gitIsAncestor(repoDir: repoDir, ancestor: info.headSha!, descendant: targetSha!)
            await MainActor.run { [weak self] in
                Self.localCheckoutCheckInFlight = false; Self.lastLocalCheckoutCheck = Date()
                Self.localCheckoutSha = info.headSha; Self.localCheckoutIsAncestor = isAncestor; Self.localCheckoutAncestorTargetSha = targetSha
                Self.localCheckoutDirtyMacSwift = info.dirty; Self.localCheckoutDirtyMacSwiftDate = info.dirtyDate; Self.localCheckoutRepoDirty = info.repoDirty
                _ = self?.evaluateLocalAndCachedUpdate()
            }
        }
    }

    func refreshMacUpdateAvailability(announce: Bool = false) {
        let local = evaluateLocalAndCachedUpdate()
        let targetSha = local.effectiveReadySha ?? local.runSha
        refreshLocalCheckoutStatusIfDue(targetSha: targetSha, force: announce)
        let now = Date()
        let targetChanged = local.remoteSha != nil && !Self.sameGitSha(Self.remoteAncestorTargetSha, targetSha)
        let due = targetSha != nil && !Self.remoteCheckInFlight && (targetChanged || now.timeIntervalSince(Self.lastRemoteReleaseCheck) >= Self.remoteCheckInterval)
        guard announce || due else { return }
        if announce { flash("Checking GitHub Releases…") }
        Self.lastRemoteReleaseCheck = now; Self.remoteCheckInFlight = true
        Task.detached(priority: .utility) {
            let fetchedSha = await Self.fetchLatestRemoteReleaseSha()
            let repoDir = NSHomeDirectory() + "/hive"
            let isAncestor = (fetchedSha != nil && targetSha != nil && FileManager.default.fileExists(atPath: repoDir + "/.git"))
                && Self.gitIsAncestor(repoDir: repoDir, ancestor: fetchedSha!, descendant: targetSha!)
            await MainActor.run { [weak self] in
                Self.remoteCheckInFlight = false; Self.lastRemoteReleaseCheck = Date()
                if let rem = fetchedSha { Self.remoteReleaseSha = rem; Self.remoteReleaseIsAncestor = isAncestor; Self.remoteAncestorTargetSha = targetSha }
                guard let self else { return }
                _ = self.evaluateLocalAndCachedUpdate()
                if announce { self.flash(fetchedSha == nil && !self.macUpdateAvailable && !self.macUpdateNeedsRestart ? "Couldn’t reach GitHub Releases" : self.macUpdateDetail) }
            }
        }
    }

    /// Non-contradictory Settings subtitle for Hive for Mac: never displays "Up to date" alongside
    /// "New version available" / "Installing…" / "Restart ready", and omits redundant copy when up to date.
    nonisolated static func settingsUpdateSubtitle(available: Bool, installing: Bool, needsRestart: Bool, detail: String) -> String {
        let clean = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        let saysUpToDate = clean.lowercased().hasPrefix("up to date") || clean.lowercased() == "up to date"
        if installing { return (!clean.isEmpty && !saysUpToDate) ? clean : "Installing update…" }
        if available { return (!clean.isEmpty && !saysUpToDate) ? clean : "" }
        if needsRestart { return (!clean.isEmpty && !saysUpToDate) ? clean : "Restart Hive to finish updating" }
        return ""
    }

    func flushAllDraftsSynchronously() {
        let k = sessionDraftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if !k.isEmpty, !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { uiDrafts[k] = input; uiDraftTimestamps[k] = Int64(Date().timeIntervalSince1970 * 1000) }
        persistDraftsToDefaultsNow(); persistDraftFiles(); DurableOutboxStore.shared.persist(); defaults.synchronize()
    }

    nonisolated private static func spawnTool(_ path: String, _ args: [String], extraEnv: [String: String] = [:], wait: Bool = false) throws -> Int32 {
        let p = Process(); p.executableURL = URL(fileURLWithPath: path); p.arguments = args
        if !extraEnv.isEmpty { p.environment = ProcessInfo.processInfo.environment.merging(extraEnv) { _, n in n } }
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run()
        if wait { p.waitUntilExit(); return p.terminationStatus }; return 0
    }

    nonisolated private static func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String) -> String? {
        let fm = FileManager.default, pendingDir = (pending as NSString).deletingLastPathComponent
        do {
            guard isNotarizedAndStapled(at: source) else { return unnotarizedError }
            let tmp = pendingDir + "/.Hive.app.tmp.\(ProcessInfo.processInfo.processIdentifier)"
            try? fm.createDirectory(atPath: pendingDir, withIntermediateDirectories: true); try? fm.removeItem(atPath: tmp)
            if try spawnTool("/usr/bin/ditto", ["--noqtn", source, tmp], wait: true) != 0 { try? fm.removeItem(atPath: tmp); return "Couldn’t stage Hive.app update" }
            ensureMinExeDate(at: tmp, minDate: minExeDate)
            try? fm.removeItem(atPath: pending); try fm.moveItem(atPath: tmp, toPath: pending)
            return nil
        } catch { return "Install failed: \(error.localizedDescription)" }
    }

    nonisolated private static func standaloneInstallScript(reopen: Bool) -> String {
        let reopenCmd = reopen ? "open /Applications/Hive.app; " : ""
        let lsreg = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
        let expected = "/Applications/Hive.app/Contents/PlugIns/Safari.appex"
        let trustCheck = "/usr/sbin/spctl -a -t exec -vv \"$1\" >/dev/null 2>&1 && /usr/bin/xcrun stapler validate \"$1\" >/dev/null 2>&1 || exit 1"
        let pruneSafari = "tab=$(printf \"\\t\"); /usr/bin/pluginkit -m -v -i app.hive.mac.safari 2>/dev/null | while IFS= read -r line; do p=${line##*\"$tab\"}; case \"$p\" in /*.appex) [ \"$p\" != \"\(expected)\" ] && /usr/bin/pluginkit -r \"$p\" >/dev/null 2>&1 || true ;; esac; done"
        let regSafari = "if [ -d \"\(expected)\" ]; then /usr/bin/pluginkit -a \"\(expected)\" >/dev/null 2>&1 || true; /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true; fi"
        let metaWrite = "mkdir -p \"$HOME/.config/hive\" && printf \"ver=%s\\nsha=%s\\ninstalled_at=%s\\n\" \"$(/usr/libexec/PlistBuddy -c \"Print :CFBundleShortVersionString\" /Applications/Hive.app/Contents/Info.plist 2>/dev/null || true)\" \"$(/usr/libexec/PlistBuddy -c \"Print :HiveGitSha\" /Applications/Hive.app/Contents/Info.plist 2>/dev/null || true)\" \"$(date +%s)\" > \"$HOME/.config/hive/last-install-meta\" 2>/dev/null || true"
        // Keep zero single quotes inside this string because callers embed it inside `/bin/sh -c ...`.
        return "sleep 0.6; for _ in $(seq 1 60); do pgrep -x HiveIDE >/dev/null || break; sleep 0.1; done; pgrep -x HiveIDE >/dev/null && exit 3; \(trustCheck); staged=\"/Applications/.Hive.app.staging.$$\"; old=\"/Applications/.Hive.app.old.$$\"; rm -rf \"$staged\" \"$old\"; /usr/bin/ditto --noqtn \"$1\" \"$staged\" || exit 1; ([ ! -d /Applications/Hive.app ] || mv /Applications/Hive.app \"$old\") && mv \"$staged\" /Applications/Hive.app || { [ -d \"$old\" ] && [ ! -d /Applications/Hive.app ] && mv \"$old\" /Applications/Hive.app; rm -rf \"$staged\"; exit 1; }; \"\(lsreg)\" -u /Applications/Hive.app.new >/dev/null 2>&1 || true; \"\(lsreg)\" -u \"$1\" >/dev/null 2>&1 || true; rm -rf \"$old\" /Applications/Hive.app.new /Applications/.Hive.app.* \"$HOME/.config/hive/pending-update\"; \(metaWrite); \"\(lsreg)\" -f /Applications/Hive.app >/dev/null 2>&1 || true; \(pruneSafari); \(regSafari); \(reopenCmd)launchctl kickstart -k \"gui/$(id -u)/app.hive.daemon\" >/dev/null 2>&1 || true"
    }

    nonisolated private static func parseBuildPhaseLine(_ line: String) -> String? {
        let t = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("[phase "), let end = t.firstIndex(of: "]") else { return nil }
        let msg = t[t.index(after: end)...].trimmingCharacters(in: .whitespacesAndNewlines)
        return msg.isEmpty ? nil : "\(t[...end]) \(msg)"
    }

    nonisolated private final class BuildLineState: @unchecked Sendable {
        private let lock = NSLock()
        private var buf = "", fullLog = ""
        func append(_ text: String, parse: (String) -> String?) -> [String] {
            var emit: [String] = []
            lock.lock(); fullLog += text; buf += text
            let parts = buf.components(separatedBy: .newlines); buf = parts.last ?? ""
            for raw in parts.dropLast() { let s = raw.trimmingCharacters(in: .whitespacesAndNewlines); if !s.isEmpty, let ph = parse(s) { emit.append(ph) } }
            lock.unlock(); return emit
        }
        func finish(_ tail: String) -> String { lock.lock(); fullLog += tail; let out = fullLog; lock.unlock(); return out }
    }

    nonisolated private static func hasUncommittedRepoEdits(repoDir: String) -> Bool {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return false }
        let res = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--untracked-files=no"], cwd: repoDir, pathEnv: "")
        return res.0 && !res.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    nonisolated private static func downloadAndStageRemoteRelease(sha: String, to pending: String, minExeDate: Date) async -> String? {
        let fm = FileManager.default
        let dlDir = NSTemporaryDirectory() + "hive-release-\(UUID().uuidString)", zipPath = dlDir + "/Hive-Mac.zip", unpackDir = dlDir + "/unpacked"
        defer { try? fm.removeItem(atPath: dlDir) }
        do {
            try fm.createDirectory(atPath: unpackDir, withIntermediateDirectories: true)
            var downloadedTempURL: URL? = nil
            for base in [latestReleaseZipURL, fallbackReleaseZipURL] {
                if let (tempURL, resp) = try? await URLSession.shared.download(for: URLRequest(url: cacheBustedURL(base, key: "v", value: sha), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 180)),
                   (resp as? HTTPURLResponse)?.statusCode == 200 {
                    downloadedTempURL = tempURL
                    break
                }
            }
            guard let tempURL = downloadedTempURL else { throw NSError(domain: "HiveUpdate", code: 1, userInfo: [NSLocalizedDescriptionKey: "Couldn’t download Hive release"]) }
            try fm.moveItem(at: tempURL, to: URL(fileURLWithPath: zipPath))
            guard try spawnTool("/usr/bin/ditto", ["-x", "-k", zipPath, unpackDir], wait: true) == 0 else { throw NSError(domain: "HiveUpdate", code: 2, userInfo: [NSLocalizedDescriptionKey: "Couldn’t unpack downloaded Hive update"]) }
            let unpackedApp = unpackDir + "/Hive.app"
            guard fm.fileExists(atPath: unpackedApp) else { throw NSError(domain: "HiveUpdate", code: 3, userInfo: [NSLocalizedDescriptionKey: "Downloaded archive missing Hive.app"]) }
            return stageNotarizedApp(from: unpackedApp, to: pending, minExeDate: minExeDate, unnotarizedError: "Downloaded build failed notarization/stapler verification")
        } catch { return error.localizedDescription }
    }

    nonisolated private static func runLocalFastBuild(home: String, repoDir: String, pkg: String, pending: String, minDate: Date, onProgress: @escaping @Sendable (String) -> Void) -> String? {
        let buildPath = "\(home)/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:\(ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin")"
        let logPath = home + "/.config/hive/last-update-build.log"
        let p = Process(), pipe = Pipe(), state = BuildLineState()
        p.executableURL = URL(fileURLWithPath: "/bin/sh"); p.arguments = [pkg, "mac-fast"]
        p.currentDirectoryURL = URL(fileURLWithPath: FileManager.default.fileExists(atPath: repoDir) ? repoDir : home)
        p.environment = ProcessInfo.processInfo.environment.merging(["PATH": buildPath]) { _, n in n }
        p.standardOutput = pipe; p.standardError = pipe
        pipe.fileHandleForReading.readabilityHandler = { h in
            let chunk = h.availableData; guard !chunk.isEmpty else { return }
            for ph in state.append(String(decoding: chunk, as: UTF8.self), parse: Self.parseBuildPhaseLine) { onProgress(ph) }
        }
        do { try p.run() } catch {
            writeUpdateBuildLog("Failed to launch \(pkg): \(error.localizedDescription)\n", to: logPath)
            return "Local build failed: \(error.localizedDescription)"
        }
        p.waitUntilExit()
        pipe.fileHandleForReading.readabilityHandler = nil
        let fullLog = state.finish(String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self))
        writeUpdateBuildLog(fullLog, to: logPath)
        guard p.terminationStatus == 0 else { return formatLocalBuildFailure(output: fullLog, hasLocalWipEdits: hasUncommittedRepoEdits(repoDir: repoDir)) }
        guard FileManager.default.fileExists(atPath: pending) else { return "Local build failed: finished without staging Hive.app — log: ~/.config/hive/last-update-build.log" }
        guard isNotarizedAndStapled(at: pending) else { return "Local build failed: notarization/stapler verification failed — log: ~/.config/hive/last-update-build.log" }
        ensureMinExeDate(at: pending, minDate: minDate)
        return nil
    }

    private func setUpdateInstalling(_ on: Bool) { macUpdateInstalling = on; NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }

    /// Runs `automation/desktop/package.sh mac-fast` in background to build, notarize, staple, and stage a local update.
    func buildLocalFastMacUpdate() {
        guard FileManager.default.fileExists(atPath: NSHomeDirectory() + "/hive/automation/desktop/package.sh") else { flash("Missing local build script at ~/hive/automation/desktop/package.sh"); return }
        runMacInstall(forceLocalBuild: true)
    }

    /// Install-only: re-checks GitHub Releases and local checkout so clicking Install always stages the strictly newest notarized build.
    func installMacApp() { runMacInstall(forceLocalBuild: false) }

    private func runMacInstall(forceLocalBuild: Bool) {
        guard !macUpdateInstalling else { return }
        Self.lastInstallError = nil
        flushAllDraftsSynchronously()
        let state = evaluateLocalAndCachedUpdate()
        let home = NSHomeDirectory(), repoDir = home + "/hive", pkg = repoDir + "/automation/desktop/package.sh"
        let diskPath = "/Applications/Hive.app", source = repoDir + "/target/Hive.app", pending = Self.pendingUpdateBundlePath
        let runVer = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? (Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String)
        let minDate = max(Date(), state.baselineDate.addingTimeInterval(10)), readySha = state.effectiveReadySha ?? state.runSha
        macUpdateDetail = forceLocalBuild ? "Building and notarizing local Hive update…" : "Checking for newest Hive version…"
        setUpdateInstalling(true); flash(forceLocalBuild ? "Building and notarizing local Hive update in background (Hive will stay open)…" : "Checking for newest Hive version…")
        Task.detached(priority: .userInitiated) { [weak self] in
            let fm = FileManager.default, hasGit = fm.fileExists(atPath: repoDir + "/.git"), hasPkg = fm.fileExists(atPath: pkg)
            var freshRemoteSha: String? = nil, freshRemAncReady = false
            var localRepoDirty = false, localDirtyDate: Date? = nil
            let choice: InstallSourceChoice
            if forceLocalBuild {
                choice = .buildLocal
            } else {
                async let freshRemoteTask = Self.fetchLatestRemoteReleaseSha(timeout: 12)
                let localInfo = Self.inspectLocalCheckout(repoDir: repoDir), remoteSha = await freshRemoteTask
                localRepoDirty = localInfo.repoDirty; localDirtyDate = localInfo.dirtyDate
                let stagedValidNewer = Self.isStagedPendingValidAndNewer(pendingPath: pending, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit)
                let appValid = fm.fileExists(atPath: source) && Self.isNotarizedAndStapled(at: source)
                let appDate = appValid ? ((try? fm.attributesOfItem(atPath: source + "/Contents/MacOS/HiveIDE")[.modificationDate]) as? Date) : nil
                let appSha = appValid ? Self.bundleGitSha(at: source) : nil
                let anc: (String?, String?) -> Bool = { a, d in hasGit && a != nil && d != nil && Self.gitIsAncestor(repoDir: repoDir, ancestor: a!, descendant: d!) }
                let remAncReady = anc(remoteSha, readySha), headAncReady = anc(localInfo.headSha, readySha), appAncReady = anc(appSha, readySha)
                freshRemoteSha = remoteSha; freshRemAncReady = remAncReady
                choice = Self.selectNewestInstallSource(effectiveReadySha: readySha, baselineDate: state.baselineDate, remoteSha: remoteSha, remAncReady: remAncReady, checkoutSha: localInfo.headSha, headAncReady: headAncReady, remAncHead: anc(remoteSha, localInfo.headSha), headAncRem: anc(localInfo.headSha, remoteSha), dirtyDate: localInfo.repoDirty ? nil : (localInfo.dirty ? localInfo.dirtyDate : nil), hasBuildScript: hasPkg, localAppSha: appSha, localAppDate: appDate, remAncApp: anc(remoteSha, appSha), headAncApp: anc(localInfo.headSha, appSha), repoIsDirty: localInfo.repoDirty, stagedPendingValidNewer: stagedValidNewer, appAncReady: appAncReady)
                await MainActor.run { [weak self] in
                    if let rem = remoteSha { Self.remoteReleaseSha = rem; Self.remoteReleaseIsAncestor = remAncReady; Self.remoteAncestorTargetSha = readySha; Self.lastRemoteReleaseCheck = Date() }
                    Self.localCheckoutSha = localInfo.headSha; Self.localCheckoutIsAncestor = headAncReady; Self.localCheckoutAncestorTargetSha = readySha
                    Self.localCheckoutDirtyMacSwift = localInfo.dirty; Self.localCheckoutDirtyMacSwiftDate = localInfo.dirtyDate; Self.localCheckoutRepoDirty = localInfo.repoDirty; Self.lastLocalCheckoutCheck = Date()
                    let msg: String? = switch choice { case .buildLocal: "Building and notarizing newest local Hive update (Hive will stay open)…"; case .stageLocalApp: "Installing newest local Hive build in background (Hive will stay open)…"; case .staged: "Local repo is mid-edit; installing last verified staged update…"; case .downloadRemote(let r): "Downloading Hive \(r.prefix(7)) in background (Hive will stay open)…"; case .none: nil }
                    if let msg { self?.macUpdateDetail = msg; self?.flash(msg); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                }
            }
            let effectiveMinDate = max(minDate, (localDirtyDate ?? .distantPast).addingTimeInterval(10))
            var errMsg: String? = nil, fellBackToRemoteSha: String? = nil, fellBackToStaged = false
            switch choice {
            case .buildLocal:
                let buildErr = Self.runLocalFastBuild(home: home, repoDir: repoDir, pkg: pkg, pending: pending, minDate: effectiveMinDate) { [weak self] phase in
                    let store = self
                    Task { @MainActor in guard store?.macUpdateDetail != phase else { return }; store?.macUpdateDetail = phase; store?.flash(phase); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                }
                if let buildErr {
                    let postInfo = Self.inspectLocalCheckout(repoDir: repoDir)
                    localRepoDirty = localRepoDirty || postInfo.repoDirty
                    let postMinDate = max(effectiveMinDate, (postInfo.dirtyDate ?? .distantPast).addingTimeInterval(10))
                    let postStagedNewer = Self.isStagedPendingValidAndNewer(pendingPath: pending, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit)
                    switch Self.fallbackAfterLocalBuildFailure(forceLocalBuild: forceLocalBuild, failedChoice: choice, stagedPendingValidNewer: postStagedNewer, effectiveReadySha: readySha, remoteSha: freshRemoteSha, remAncReady: freshRemAncReady) {
                    case .staged:
                        let note = postInfo.repoDirty ? "Local repo is mid-edit; installing last verified staged update…" : "Local build failed; installing last verified staged update…"
                        await MainActor.run { [weak self] in self?.macUpdateDetail = note; self?.flash(note); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                        Self.ensureMinExeDate(at: pending, minDate: postMinDate); fellBackToStaged = true
                    case .downloadRemote(let fallbackSha):
                        let note = "Local build failed — falling back to GitHub release \(fallbackSha.prefix(7))…"
                        await MainActor.run { [weak self] in self?.macUpdateDetail = note; self?.flash(note); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                        if let dlErr = await Self.downloadAndStageRemoteRelease(sha: fallbackSha, to: pending, minExeDate: postMinDate) { errMsg = "\(buildErr); GitHub fallback failed: \(dlErr)" } else { fellBackToRemoteSha = fallbackSha }
                    case .none: errMsg = buildErr
                    }
                }
            case .stageLocalApp: errMsg = Self.stageNotarizedApp(from: source, to: pending, minExeDate: effectiveMinDate, unnotarizedError: "Can’t install unnotarized or unstapled build — run package.sh mac-fast or mac first")
            case .staged: Self.ensureMinExeDate(at: pending, minDate: effectiveMinDate)
            case .downloadRemote(let rem): errMsg = await Self.downloadAndStageRemoteRelease(sha: rem, to: pending, minExeDate: effectiveMinDate)
            case .none: break
            }
            let repoDirtyFinal = localRepoDirty, errFinal = errMsg, remoteFallbackFinal = fellBackToRemoteSha, stagedFallbackFinal = fellBackToStaged
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.setUpdateInstalling(false)
                if choice == .buildLocal { Self.lastRemoteReleaseCheck = .distantPast; Self.lastLocalCheckoutCheck = .distantPast }
                if choice == .none {
                    Self.lastInstallError = nil; _ = self.evaluateLocalAndCachedUpdate()
                    if self.macUpdateNeedsRestart { self.flash("Already staged the newest version — click Restart to Update whenever you’re ready") }
                    else { self.flash("Already up to date") }
                    return
                }
                if let errFinal {
                    let formatted = Self.isUpdateFailureDetail(errFinal) ? errFinal : "Install failed: \(errFinal)"
                    Self.lastInstallError = formatted; _ = self.evaluateLocalAndCachedUpdate()
                    if self.macUpdateDetail != formatted { self.macUpdateDetail = formatted; NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                    self.flash(formatted); return
                }
                Self.lastInstallError = nil
                if repoDirtyFinal && (choice == .staged || stagedFallbackFinal || choice != .buildLocal || remoteFallbackFinal != nil) {
                    Self.localCheckoutRepoDirty = true; Self.acceptedStagedWhileDirty = true
                } else if stagedFallbackFinal { Self.acceptedStagedFallbackSha = Self.localCheckoutSha }
                self.refreshMacUpdateAvailability()
                if choice == .staged || stagedFallbackFinal {
                    self.flash(repoDirtyFinal ? "Local repo is mid-edit — last verified staged update ready; click Restart Hive whenever you’re ready" : "Local build failed — last verified staged update ready; click Restart Hive whenever you’re ready")
                } else if let fallbackSha = remoteFallbackFinal {
                    self.flash(self.macUpdateAvailable ? "Local build failed — staged GitHub release \(fallbackSha.prefix(7)) (local checkout still has unbuilt changes)" : "Local build failed — installed GitHub release \(fallbackSha.prefix(7)); click Restart Hive whenever you’re ready")
                } else {
                    self.flash(self.macUpdateAvailable ? "A newer version appeared — click Install Update again" : "Update installed — click Restart Hive whenever you’re ready")
                }
            }
        }
    }

    /// Explicit user-triggered restart to apply an installed/staged or on-disk update.
    func restartToApplyMacUpdate() {
        guard !applyingUpdateRestart else { return }
        flushAllDraftsSynchronously(); applyingUpdateRestart = true
        let pending = Self.pendingUpdateBundlePath, src = FileManager.default.fileExists(atPath: pending) ? pending : (NSHomeDirectory() + "/hive/target/Hive.app")
        let pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        if FileManager.default.fileExists(atPath: src) {
            let hasPkg = FileManager.default.fileExists(atPath: pkg)
            flash(hasInFlightSends ? "Finishing pending send before restarting Hive…" : "Restarting Hive to apply update…")
            Task { [weak self] in
                guard let self else { return }
                if self.hasInFlightSends { _ = await self.waitForInFlightSends(maxWaitSeconds: 4.0) }
                self.flushAllDraftsSynchronously()
                _ = await self.api("POST", "/api/approvals/resolve-event", body: ["event": "restart_hive", "detail": "Owner clicked Restart Hive to apply installed update"], timeout: 3)
                do {
                    if hasPkg { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.4; HIVE_APPROVE_RESTART=1 /bin/sh \"$1\" mac-install \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, src, logPath], extraEnv: ["HIVE_APPROVE_RESTART": "1"]) }
                    else { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: true))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", src, logPath]) }
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
                } catch { self.applyingUpdateRestart = false; self.flash("Restart failed: \(error.localizedDescription)") }
            }
            return
        }
        if VoiceEngine.isExecutableStaleOnDisk(), FileManager.default.fileExists(atPath: "/Applications/Hive.app") {
            flash(hasInFlightSends ? "Finishing pending send before restarting Hive…" : "Restarting Hive…")
            Task { [weak self] in
                guard let self else { return }
                if self.hasInFlightSends { _ = await self.waitForInFlightSends(maxWaitSeconds: 4.0) }
                self.flushAllDraftsSynchronously()
                _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.5; open /Applications/Hive.app' </dev/null >/dev/null 2>&1 &"])
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
            }
            return
        }
        applyingUpdateRestart = false
    }

    func applyStagedUpdateOnQuitIfPending() {
        guard !applyingUpdateRestart else { return }
        let pending = Self.pendingUpdateBundlePath, pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        guard FileManager.default.fileExists(atPath: pending) else { return }
        if FileManager.default.fileExists(atPath: pkg) { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.8; /bin/sh \"$1\" mac-install --if-closed \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, pending, logPath]) }
        else { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: false))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", pending, logPath]) }
    }

    private static var powerReportEpoch: Int = 0

    private func reportMacAwakeWithRetry() {
        Self.powerReportEpoch &+= 1
        let epoch = Self.powerReportEpoch
        Task { @MainActor [weak self] in
            for delayNs: UInt64 in [0, 3_000_000_000, 8_000_000_000, 15_000_000_000] {
                if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                guard let self, Self.powerReportEpoch == epoch else { return }
                if let res = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "awake"], timeout: 8) as? [String: Any],
                   res["ok"] as? Bool == true { return }
            }
        }
    }

    func installPowerObservers() {
        guard !powerObserversInstalled else { return }; powerObserversInstalled = true
        let nc = NSWorkspace.shared.notificationCenter
        nc.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; Self.powerReportEpoch &+= 1; self.flushAllDraftsSynchronously(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "sleeping"], timeout: 5) }
        }
        nc.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; HiveInstance.registerSafariExtension(); await self.ensureDaemonOnWake(); self.refreshMacUpdateAvailability(); self.reportMacAwakeWithRetry(); self.refreshState(); await self.drainDurableOutbox() }
        }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.flushAllDraftsSynchronously() }
        }
        reportMacAwakeWithRetry()
        if DurableOutboxStore.shared.hasPending {
            Task { @MainActor [weak self] in try? await Task.sleep(for: .milliseconds(900)); await self?.drainDurableOutbox() }
        }
    }

    func handoffSession(taskId: Int, target: String) {
        guard taskId > 0 else { return }
        if target == "vm" { statusNote = "Syncing workspace & moving to Cloud VM…" }
        Task {
            let r = await api("POST", "/api/tasks/\(taskId)/handoff-node", body: ["target": target], timeout: 90) as? [String: Any]
            statusNote = ""
            if let r, r["ok"] as? Bool == true {
                let note = (r["note"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                flash(note.isEmpty ? (target == "vm" ? "Handed off to 24/7 Cloud VM" : "Switched to Local-First on Mac") : note)
                refreshState()
            } else {
                flash("Couldn’t switch execution node")
            }
        }
    }

    func exportHiveSetup() {
        Task { [weak self] in
            guard let self, let data = await self.apiData("GET", "/api/setup/export", timeout: 20), !data.isEmpty else {
                self?.flash("Couldn’t export Hive setup"); return
            }
            let panel = NSSavePanel()
            panel.allowedContentTypes = [.json]; panel.nameFieldStringValue = "my-hive.hive-setup.json"; panel.title = "Export Shareable Hive Setup (PII Scrubbed)"
            panel.begin { [weak self] resp in
                guard resp == .OK, let url = panel.url else { return }
                do { try data.write(to: url, options: .atomic); Task { @MainActor in self?.flash("Saved PII-scrubbed setup to \(url.lastPathComponent)") } }
                catch { Task { @MainActor in self?.flash("Save failed: \(error.localizedDescription)") } }
            }
        }
    }

    func importHiveSetup() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]; panel.allowsMultipleSelection = false; panel.title = "Import & Migrate Hive Setup (.hive-setup.json)"
        panel.begin { [weak self] resp in
            guard resp == .OK, let url = panel.url, let raw = try? Data(contentsOf: url), let obj = try? JSONSerialization.jsonObject(with: raw) as? [String: Any] else { return }
            Task { @MainActor [weak self] in
                guard let self else { return }
                if let res = await self.api("POST", "/api/setup/import", body: obj, timeout: 30) as? [String: Any], res["ok"] as? Bool == true {
                    let apps = (res["apps_installed"] as? NSNumber)?.intValue ?? 0, rules = (res["rules_imported"] as? NSNumber)?.intValue ?? 0, steps = (res["steps_applied"] as? [String])?.count ?? 0
                    self.flash("Imported \(apps) apps, \(rules) rules" + (steps > 0 ? " (\(steps) migrations applied)" : "")); self.refreshState()
                } else { self.flash("Couldn’t import Hive setup") }
            }
        }
    }

    // MARK: - Read Aloud (Warm Chunked Kokoro TTS + Verified Audio/System Voice + Immediate Stop) & Message Queue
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

    func speakTaskOutcome(_ item: TaskItem) {
        if ttsSpeaking { stopReadAloud(); return }
        let detail = taskOutcomes[item.id], body = (detail?.outcome.isEmpty == false ? detail!.outcome : item.outcome)
        playSpokenText(Self.buildTaskOutcomeSpeechText(title: item.title, outcome: body, outcomeHtml: detail?.outcomeHtml ?? "", why: detail?.why ?? "", need: detail?.need.isEmpty == false ? detail!.need : item.need), label: item.title)
    }

    func ensureDaemonOnWake() async {
        await Task.detached {
            let req = URLRequest(url: URL(string: "http://127.0.0.1:8793/health")!, timeoutInterval: 2.5)
            if (try? await URLSession.shared.data(for: req)) == nil { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1000)) }
        }.value
    }

    func cancelQueuedMessage(_ msgId: Int) {
        guard let tid = selectedChat else { return }
        queuedMessages.removeAll { $0.id == msgId }
        Task { [weak self] in
            guard let self, let r = await self.api("DELETE", "/api/tasks/\(tid)/queue/\(msgId)", timeout: 10) as? [String: Any],
                  let arr = r["queued_messages"] as? [[String: Any]], self.selectedChat == tid else { return }
            self.queuedMessages = arr.map(QueuedMessageItem.init)
        }
    }

    func sendQueuedMessageNow(_ msgId: Int) {
        guard let tid = selectedChat else { return }
        queuedMessages.removeAll { $0.id == msgId }
        Task { [weak self] in
            guard let self else { return }
            if let r = await self.api("POST", "/api/tasks/\(tid)/queue/\(msgId)/send", body: [:], timeout: 15) as? [String: Any],
               let arr = r["queued_messages"] as? [[String: Any]], self.selectedChat == tid { self.queuedMessages = arr.map(QueuedMessageItem.init) }
            self.refreshState(); self.refreshChat()
        }
    }
}
