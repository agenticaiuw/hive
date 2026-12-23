import AppKit
import AVFoundation
import Foundation
import SwiftUI
import UniformTypeIdentifiers

@MainActor
final class MacTtsPlaybackDelegate: NSObject, AVSpeechSynthesizerDelegate, NSSoundDelegate {
    static let shared = MacTtsPlaybackDelegate()
    var activeSession: Int = 0
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
    }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
    }
    nonisolated func sound(_ sound: NSSound, didFinishPlaying flag: Bool) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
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
    nonisolated static var pendingUpdateBundlePath: String { NSHomeDirectory() + "/.config/hive/pending-update/Hive.app" }
    nonisolated static func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool) -> MacUpdatePhase {
        staleOnDisk ? .readyToRestart : (newerSourceAvailable ? .available : (stagedPending ? .readyToRestart : .upToDate))
    }

    func refreshMacUpdateAvailability(announce: Bool = false) {
        let fm = FileManager.default, exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let runDate = exeDate(Bundle.main.executableURL?.path ?? "/Applications/Hive.app/Contents/MacOS/HiveIDE") ?? .distantPast
        let pendingDate = exeDate(Self.pendingUpdateBundlePath + "/Contents/MacOS/HiveIDE"), sourceDate = exeDate(NSHomeDirectory() + "/hive/target/Hive.app/Contents/MacOS/HiveIDE")
        let stale = VoiceEngine.isExecutableStaleOnDisk(), stagedPending = pendingDate.map { $0.timeIntervalSince(runDate) > 5 } ?? false
        let newerSource = sourceDate.map { $0.timeIntervalSince(stagedPending ? max(runDate, pendingDate ?? runDate) : runDate) > 5 } ?? false
        let phase = Self.macUpdatePhase(staleOnDisk: stale, stagedPending: stagedPending, newerSourceAvailable: newerSource)
        macUpdateAvailable = phase == .available; macUpdateStaged = stagedPending && phase == .readyToRestart; macUpdateNeedsRestart = phase == .readyToRestart
        if phase == .readyToRestart { macUpdateDetail = stale ? "Update installed on disk — restart Hive when ready" : "Installed — restart Hive when ready (or applies on next quit)" }
        else if phase == .available { let fmt = DateFormatter(); fmt.dateFormat = "h:mm a"; macUpdateDetail = "New build ready (\(fmt.string(from: sourceDate ?? Date()))) — installs without restarting" }
        else { macUpdateDetail = "Up to date" }
        if announce { flash(macUpdateDetail) }
    }

    func flushAllDraftsSynchronously() {
        let k = activeDraftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if !k.isEmpty, !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { uiDrafts[k] = input; uiDraftTimestamps[k] = Int64(Date().timeIntervalSince1970 * 1000) }
        defaults.set(uiDrafts, forKey: "hive.ui_drafts"); defaults.set(uiDraftTimestamps, forKey: "hive.ui_drafts_ts"); defaults.set(Array(dirtyDraftKeys), forKey: "hive.dirty_draft_keys"); defaults.synchronize()
    }

    nonisolated private static func spawnTool(_ path: String, _ args: [String], extraEnv: [String: String] = [:], wait: Bool = false) throws -> Int32 {
        let p = Process(); p.executableURL = URL(fileURLWithPath: path); p.arguments = args
        if !extraEnv.isEmpty { p.environment = ProcessInfo.processInfo.environment.merging(extraEnv) { _, n in n } }
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run()
        if wait { p.waitUntilExit(); return p.terminationStatus }; return 0
    }

    /// Install-only: verifies notarization and stages the update without quitting or restarting Hive.
    func installMacApp() {
        guard !macUpdateInstalling else { return }
        flushAllDraftsSynchronously()
        let source = NSHomeDirectory() + "/hive/target/Hive.app", pending = Self.pendingUpdateBundlePath, pendingDir = (pending as NSString).deletingLastPathComponent, fm = FileManager.default
        guard fm.fileExists(atPath: source) else {
            if let u = URL(string: "https://github.com/agenticaiuw/hive/releases/latest") { NSWorkspace.shared.open(u); flash("Opened latest Hive release") }
            return
        }
        macUpdateInstalling = true; flash("Installing update in background (Hive will stay open)…")
        Task.detached(priority: .userInitiated) {
            var errMsg: String? = nil
            do {
                if try Self.spawnTool("/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", source], wait: true) != 0 {
                    errMsg = "Can’t install unnotarized build — run package.sh mac first"
                } else {
                    let tmp = pendingDir + "/.Hive.app.tmp.\(ProcessInfo.processInfo.processIdentifier)"
                    try? fm.createDirectory(atPath: pendingDir, withIntermediateDirectories: true); try? fm.removeItem(atPath: tmp)
                    if try Self.spawnTool("/usr/bin/ditto", ["--noqtn", source, tmp], wait: true) != 0 { try? fm.removeItem(atPath: tmp); errMsg = "Couldn’t stage Hive.app update" }
                    else { try? fm.removeItem(atPath: pending); try fm.moveItem(atPath: tmp, toPath: pending) }
                }
            } catch { errMsg = "Install failed: \(error.localizedDescription)" }
            let finalErr = errMsg; await MainActor.run {
                self.macUpdateInstalling = false
                if let finalErr { self.flash(finalErr); return }
                self.refreshMacUpdateAvailability(); self.flash("Update installed — click Restart Hive whenever you’re ready")
            }
        }
    }

    /// Explicit user-triggered restart to apply an installed/staged or on-disk update.
    func restartToApplyMacUpdate() {
        flushAllDraftsSynchronously(); applyingUpdateRestart = true
        let pending = Self.pendingUpdateBundlePath, src = FileManager.default.fileExists(atPath: pending) ? pending : (NSHomeDirectory() + "/hive/target/Hive.app")
        let pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        if FileManager.default.fileExists(atPath: src) && FileManager.default.fileExists(atPath: pkg) {
            flash("Restarting Hive to apply update…")
            Task { [weak self] in
                _ = await self?.api("POST", "/api/approvals/resolve-event", body: ["event": "restart_hive", "detail": "Owner clicked Restart Hive to apply installed update"], timeout: 3)
                do {
                    _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.4; HIVE_APPROVE_RESTART=1 /bin/sh \"$1\" mac-install \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, src, logPath], extraEnv: ["HIVE_APPROVE_RESTART": "1"])
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
                } catch { self?.applyingUpdateRestart = false; self?.flash("Restart failed: \(error.localizedDescription)") }
            }
            return
        }
        if VoiceEngine.isExecutableStaleOnDisk(), FileManager.default.fileExists(atPath: "/Applications/Hive.app") {
            flash("Restarting Hive…"); _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.5; open /Applications/Hive.app' </dev/null >/dev/null 2>&1 &"])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
        }
    }

    func applyStagedUpdateOnQuitIfPending() {
        guard !applyingUpdateRestart else { return }
        let pending = Self.pendingUpdateBundlePath, pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        guard FileManager.default.fileExists(atPath: pending), FileManager.default.fileExists(atPath: pkg) else { return }
        _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.8; /bin/sh \"$1\" mac-install --if-closed \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, pending, logPath])
    }

    func installPowerObservers() {
        guard !powerObserversInstalled else { return }; powerObserversInstalled = true
        let nc = NSWorkspace.shared.notificationCenter
        nc.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; self.flushAllDraftsSynchronously(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "sleeping"], timeout: 5) }
        }
        nc.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; await self.ensureDaemonOnWake(); self.refreshMacUpdateAvailability(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "awake"], timeout: 8); self.refreshState() }
        }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.flushAllDraftsSynchronously() }
        }
    }

    func handoffSession(taskId: Int, target: String) {
        guard taskId > 0 else { return }
        Task {
            if let r = await api("POST", "/api/tasks/\(taskId)/handoff-node", body: ["target": target], timeout: 15) as? [String: Any],
               r["ok"] as? Bool == true {
                flash(target == "vm" ? "Handed off to 24/7 Cloud VM" : "Switched to Local-First on Mac")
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

    // MARK: - Read Aloud (Kokoro TTS + System Voice + Immediate Stop) & Message Queue
    nonisolated static var localTtsCmdPath: String { NSHomeDirectory() + "/.config/hive/tts-cmd" }
    nonisolated static var localTtsModelPath: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/kokoro-en-v0_19/model.onnx" }
    nonisolated static var localTtsLexiconPath: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/kokoro-en-v0_19/lexicon-en-us.txt" }
    nonisolated static func isLocalTtsLexiconReady(at path: String = localTtsLexiconPath) -> Bool {
        ((try? FileManager.default.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0) >= 100_000
    }
    nonisolated static func isLocalTtsInstalled(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default
        return fm.isExecutableFile(atPath: cmdPath) && fm.fileExists(atPath: modelPath) && isLocalTtsLexiconReady(at: lexiconPath)
    }
    nonisolated static func needsLocalTtsRepair(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default
        return fm.fileExists(atPath: modelPath) && (!fm.isExecutableFile(atPath: cmdPath) || !isLocalTtsLexiconReady(at: lexiconPath))
    }
    nonisolated static func summarizeTtsError(_ stderr: String, exitCode: Int32) -> String {
        let lines = stderr.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        var clean = lines.last(where: { !$0.contains("OOV word skipped:") }) ?? lines.last ?? ""
        if let r = clean.range(of: #":\d+\s+"#, options: .regularExpression), clean[..<r.lowerBound].contains(".h:") || clean[..<r.lowerBound].contains(".cc:") {
            clean = String(clean[r.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if clean.isEmpty { return exitCode != 0 ? "exit \(exitCode)" : "empty audio" }
        return clean.count > 96 ? String(clean.prefix(95)) + "…" : clean
    }

    private static let macTtsSynth: AVSpeechSynthesizer = { let s = AVSpeechSynthesizer(); s.delegate = MacTtsPlaybackDelegate.shared; return s }()
    private static var macTtsSound: NSSound? = nil

    private func playTtsAudio(_ data: Data, session: Int) -> Bool {
        guard data.count > 44, let snd = NSSound(data: data) else { return false }
        snd.delegate = MacTtsPlaybackDelegate.shared; Self.macTtsSound = snd
        if !snd.play() { finishTtsPlayback(session: session) }
        return true
    }

    func refreshTtsStatus() {
        var next = ttsStatus; next.localInstalled = Self.isLocalTtsInstalled(); ttsStatus = next
        Task { [weak self] in
            guard let self, let r = await self.api("GET", "/api/tts/status", timeout: 8, idempotent: true) as? [String: Any] else { return }
            var st = self.ttsStatus
            st.localInstalled = Self.isLocalTtsInstalled(); st.vmInstalled = r["vm_installed"] as? Bool ?? false
            st.sizeMb = (r["size_mb"] as? NSNumber)?.intValue ?? 310; st.model = r["model"] as? String ?? st.model
            if let set = r["settings"] as? [String: Any], let runOn = set["run_on"] as? String, !runOn.isEmpty { st.runOn = runOn }
            self.ttsStatus = st
        }
    }

    func setTtsRunOn(_ runOn: String) {
        var st = ttsStatus; st.runOn = runOn; ttsStatus = st
        Task { [weak self] in _ = await self?.api("POST", "/api/tts/settings", body: ["run_on": runOn], timeout: 10); self?.refreshTtsStatus() }
    }

    func installLocalTts(thenSpeak: (text: String, label: String)? = nil) {
        guard !ttsInstallingLocal else { return }
        let repairing = Self.needsLocalTtsRepair()
        ttsInstallingLocal = true
        flash(repairing ? "Updating Kokoro TTS lexicon (~6 MB)…" : "Downloading Kokoro TTS (~310 MB, one-time)…")
        let bin = Self.hiveBin
        Task.detached(priority: .userInitiated) {
            let res = Self.runSync(bin, ["addon", "install", "kokoro-tts"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: true)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.ttsInstallingLocal = false; self.refreshTtsStatus()
                if res.0 && Self.isLocalTtsInstalled() {
                    self.flash("Kokoro TTS voice is ready.")
                    if let pending = thenSpeak { self.playSpokenText(pending.text, label: pending.label) }
                } else if repairing, let pending = thenSpeak {
                    self.flash("Kokoro TTS failed (\(Self.summarizeTtsError(res.1, exitCode: 1))) — using system voice")
                    self.playSpokenText(pending.text, label: pending.label, forceSystemVoice: true)
                } else {
                    let msg = res.1.trimmingCharacters(in: .whitespacesAndNewlines)
                    self.flash(msg.isEmpty ? "Kokoro TTS install failed." : String(msg.prefix(160)))
                }
            }
        }
    }

    func installServerTts(thenSpeak: (text: String, label: String)? = nil) {
        guard !ttsInstallingServer else { return }
        ttsInstallingServer = true; flash("Installing Kokoro TTS on Hive Server (~310 MB)…")
        Task { [weak self] in
            guard let self else { return }
            let r = await self.api("POST", "/api/tts/install", body: [:], timeout: 300) as? [String: Any]
            self.ttsInstallingServer = false; self.refreshTtsStatus()
            if r?["ok"] as? Bool == true {
                self.flash("Server Kokoro TTS is ready.")
                if let pending = thenSpeak { self.playSpokenText(pending.text, label: pending.label) }
            } else { self.flash(self.lastFailure.isEmpty ? "Couldn’t install server TTS." : self.lastFailure) }
        }
    }

    func finishTtsPlayback(session: Int) {
        guard session == ttsSessionSeq else { return }
        Self.macTtsSound = nil; ttsSpeaking = false; ttsLabel = ""
    }

    func stopReadAloud() {
        ttsSessionSeq &+= 1; ttsWorkTask?.cancel(); ttsWorkTask = nil
        if let p = ttsLocalProc, p.isRunning { p.terminate() }; ttsLocalProc = nil
        Self.macTtsSound?.delegate = nil; Self.macTtsSound?.stop(); Self.macTtsSound = nil
        if Self.macTtsSynth.isSpeaking || Self.macTtsSynth.isPaused { Self.macTtsSynth.stopSpeaking(at: .immediate) }
        ttsSpeaking = false; ttsLabel = ""
    }

    func downloadTtsAndSpeak() {
        guard let req = pendingTtsDownload else { return }
        pendingTtsDownload = nil; installLocalTts(thenSpeak: (req.text, req.label))
    }

    func useSystemVoiceAndSpeak() {
        guard let req = pendingTtsDownload else { return }
        pendingTtsDownload = nil; ttsAllowSystemVoiceSession = true
        playSpokenText(req.text, label: req.label, forceSystemVoice: true)
    }

    func playSpokenText(_ text: String, label: String = "Read Aloud", forceSystemVoice: Bool = false) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let localOk = Self.isLocalTtsInstalled()
        if ttsStatus.localInstalled != localOk { var st = ttsStatus; st.localInstalled = localOk; ttsStatus = st }
        if !forceSystemVoice && !localOk && Self.needsLocalTtsRepair() && ttsStatus.runOn != "vm" {
            if ttsInstallingLocal { flash("Updating Kokoro TTS lexicon…"); return }
            installLocalTts(thenSpeak: (clean, label)); return
        }
        if !forceSystemVoice && !localOk && !ttsStatus.vmInstalled && !ttsAllowSystemVoiceSession {
            pendingTtsDownload = PendingTtsDownload(text: clean, label: label, sizeMb: ttsStatus.sizeMb); return
        }
        stopReadAloud()
        let mySeq = ttsSessionSeq
        MacTtsPlaybackDelegate.shared.activeSession = mySeq; ttsSpeaking = true; ttsLabel = label
        let preferLocal = localOk && ttsStatus.runOn != "vm", preferVm = ttsStatus.vmInstalled
        ttsWorkTask = Task { [weak self] in
            guard let self else { return }
            var localFailureReason: String? = nil
            if !forceSystemVoice && preferLocal {
                let wavPath = NSTemporaryDirectory() + "hive-mac-tts-\(mySeq).wav", txtPath = NSTemporaryDirectory() + "hive-mac-tts-\(mySeq).txt"
                try? String(clean.prefix(3200)).write(toFile: txtPath, atomically: true, encoding: .utf8)
                let res = await Task.detached(priority: .userInitiated) { () -> (ok: Bool, exitCode: Int32, stderr: String) in
                    let p = Process(), errPipe = Pipe()
                    p.executableURL = URL(fileURLWithPath: Self.localTtsCmdPath); p.arguments = [txtPath, wavPath, "0", "1.05"]
                    p.standardOutput = FileHandle.nullDevice; p.standardError = errPipe
                    await MainActor.run { IdeStore.shared.ttsLocalProc = p }
                    defer { try? FileManager.default.removeItem(atPath: txtPath) }
                    do { try p.run() } catch {
                        await MainActor.run { if IdeStore.shared.ttsLocalProc === p { IdeStore.shared.ttsLocalProc = nil } }
                        return (false, -1, error.localizedDescription)
                    }
                    let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
                    p.waitUntilExit()
                    await MainActor.run { if IdeStore.shared.ttsLocalProc === p { IdeStore.shared.ttsLocalProc = nil } }
                    return (p.terminationStatus == 0 && FileManager.default.fileExists(atPath: wavPath), p.terminationStatus, String(decoding: errData, as: UTF8.self))
                }.value
                guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { try? FileManager.default.removeItem(atPath: wavPath); return }
                let wavData = res.ok ? (try? Data(contentsOf: URL(fileURLWithPath: wavPath))) : nil
                try? FileManager.default.removeItem(atPath: wavPath)
                if let wavData, self.playTtsAudio(wavData, session: mySeq) { return }
                let reason = Self.summarizeTtsError(res.stderr, exitCode: res.exitCode)
                NSLog("[Hive TTS] Kokoro local failed (exit %d): %@", res.exitCode, res.stderr.trimmingCharacters(in: .whitespacesAndNewlines))
                localFailureReason = reason
            }
            if !forceSystemVoice && preferVm, let data = await self.apiData("POST", "/api/tts/speak", body: ["text": clean]),
               !Task.isCancelled && self.ttsSessionSeq == mySeq, self.playTtsAudio(data, session: mySeq) {
                if let reason = localFailureReason { self.flash("Kokoro TTS failed (\(reason)) — using server voice") }
                return
            }
            guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { return }
            if let reason = localFailureReason { self.flash("Kokoro TTS failed (\(reason)) — using system voice") }
            Self.macTtsSynth.delegate = MacTtsPlaybackDelegate.shared
            let utt = AVSpeechUtterance(string: String(clean.prefix(3200)))
            utt.rate = AVSpeechUtteranceDefaultSpeechRate * 1.05
            Self.macTtsSynth.speak(utt)
        }
    }

    func speakTaskOutcome(_ item: TaskItem) {
        if ttsSpeaking { stopReadAloud(); return }
        let body = (taskOutcomes[item.id]?.outcome.isEmpty == false ? taskOutcomes[item.id]!.outcome : item.outcome)
        playSpokenText(body.isEmpty ? item.title : "\(item.title). \(body)", label: item.title)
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
