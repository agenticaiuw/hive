import AppKit
import ApplicationServices
import Foundation

// MARK: - Recording Persistence, Crash Recovery, Paste Delivery & Settings

extension VoiceEngine {
    func loadLastSavedTranscript() {
        let path = NSHomeDirectory() + "/.config/hive/transcripts.jsonl"
        guard let raw = try? String(contentsOfFile: path, encoding: .utf8),
              let lastLine = raw.split(whereSeparator: \.isNewline).last,
              let data = String(lastLine).data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let text = obj["text"] as? String, !text.isEmpty else { return }
        lastTranscript = text
    }

    func setTranscribingProgress(_ text: String) { transcribingProgress = text }
    func restartWarmIfLocal() { if localReady { warm.restart() } }
    func setDictatingLock(_ active: Bool) {
        if active {
            try? FileManager.default.createDirectory(at: dictatingLockURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? "\(ProcessInfo.processInfo.processIdentifier)".write(to: dictatingLockURL, atomically: true, encoding: .utf8)
        } else { try? FileManager.default.removeItem(at: dictatingLockURL) }
    }

    func pruneOldRecordings(keeping: Set<String> = []) {
        let fm = FileManager.default
        guard let files = try? fm.contentsOfDirectory(at: recordingsDir, includingPropertiesForKeys: nil) else { return }
        var protected = keeping
        if case .retry(let retryWav, _) = phase { protected.insert(retryWav.path) }
        let wavs = files.filter { $0.lastPathComponent.hasPrefix("rec-") && $0.pathExtension == "wav" }.sorted { $0.lastPathComponent > $1.lastPathComponent }
        for old in wavs.dropFirst(25) where !protected.contains(old.path) { try? fm.removeItem(at: old) }
    }

    /// Detect if this running Hive.app bundle was replaced/unlinked on disk (which makes macOS `tccd` fail
    /// `proc_pidpath_audittoken` with ENOENT and causes CoreAudio to silently deliver all-zero mic audio).
    nonisolated static func isExecutableStaleOnDisk() -> Bool {
        var buf = [CChar](repeating: 0, count: 4096)
        let len = buf.withUnsafeMutableBytes { $0.baseAddress.map { hiveProcPidPath(ProcessInfo.processInfo.processIdentifier, $0, 4095) } ?? 0 }
        guard len > 0 else { return true }
        let p = String(cString: buf)
        return !FileManager.default.fileExists(atPath: p) || p.contains(".Hive.app.staging") || p.contains("/.Trash/")
    }

    func relaunchInstalledApp() {
        IdeStore.shared.flushAllDraftsSynchronously(); cancel()
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "nohup /bin/sh -c 'sleep 0.4; /usr/bin/open \"/Applications/Hive.app\"' </dev/null >/dev/null 2>&1 &"]
        try? p.run(); AppDelegate.quitCompletely()
    }
    func recoverPendingOnLaunch() { recoverPendingRecordingIfAny() }
    func warmup() { if localReady { warm.warmup() }; recoverPendingRecordingIfAny() }

    private func recoverPendingRecordingIfAny() {
        let fm = FileManager.default
        var candidatePath: String?
        for marker in [recoveryMarkerURL, activeMarkerURL] {
            if let p = try? String(contentsOf: marker, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty { candidatePath = candidatePath ?? p }
            try? fm.removeItem(at: marker)
        }
        setDictatingLock(false)
        guard let path = candidatePath, fm.fileExists(atPath: path),
              let size = (try? fm.attributesOfItem(atPath: path)[.size] as? Int), size > 16_000 else { return }
        let wav = URL(fileURLWithPath: path), stats = Self.wavAudioStats(wavURL: wav)
        guard !Self.isSilentAudio(stats) else { return }
        Task { [weak self] in
            guard let self else { return }
            let words = (await self.transcribeAudio(wav: wav, stats: stats, trackProgress: false, customBackend: nil)).text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !words.isEmpty else { return }
            self.lastTranscript = words; self.saveTranscript(words, target: .dictate)
            let ok = self.copy(words), msg = ok ? "Recovered dictation (copied)" : "Recovered dictation (saved)"
            if self.target == nil {
                self.target = .dictate; if self.pill == nil { self.pill = VoicePillPanel() }
                self.pill?.show(for: .done(msg)); self.finish(msg)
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

    func openSettings() {
        guard IdeStore.shared.node != nil else { phase = .notice("Connect Hive Server"); return }
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        (AppDelegate.shared ?? (NSApp.delegate as? AppDelegate))?.showDesktopWindow()
        HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "settings"])
    }

    func openMicSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") { NSWorkspace.shared.open(u) }
    }
    func openInputSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let u = URL(string: "x-apple.systempreferences:com.apple.Sound-Settings.extension"), NSWorkspace.shared.open(u) { return }
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") { NSWorkspace.shared.open(u) }
    }

    func installLocal(for requested: Target? = nil) {
        guard !installing else { return }
        installing = true
        if let requested { target = requested } else if target == nil { target = .composer }
        phase = .installing; installEscMonitors()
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
        func ax(_ el: AXUIElement, _ attr: String) -> CFTypeRef? { var v: CFTypeRef?; return AXUIElementCopyAttributeValue(el, attr as CFString, &v) == .success ? v : nil }
        if let raw = ax(AXUIElementCreateSystemWide(), kAXFocusedUIElementAttribute), CFGetTypeID(raw) == AXUIElementGetTypeID() {
            let el = raw as! AXUIElement
            if ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"].contains((ax(el, kAXRoleAttribute) as? String) ?? "") { return true }
            var settable: DarwinBoolean = false
            if (AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &settable) == .success && settable.boolValue) || ax(el, "AXEditableAncestor") != nil { return true }
        }
        // Electron/Chromium/WebView apps (Antigravity, VS Code, Chrome) return -25204/-25212 for AX focused element,
        // so fall back to the frontmost app's Edit -> Paste (⌘V) menu state (enabled when pasteable, disabled on Finder/read-only pages).
        guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
              let mb = ax(AXUIElementCreateApplication(pid), kAXMenuBarAttribute), CFGetTypeID(mb) == AXUIElementGetTypeID(),
              let bar = ax(mb as! AXUIElement, kAXChildrenAttribute) as? [AXUIElement] else { return true }
        for m in bar {
            guard let menu = (ax(m, kAXChildrenAttribute) as? [AXUIElement])?.first, let arr = ax(menu, kAXChildrenAttribute) as? [AXUIElement] else { continue }
            for it in arr where (ax(it, kAXMenuItemCmdCharAttribute) as? String)?.uppercased() == "V" && ((ax(it, kAXMenuItemCmdModifiersAttribute) as? Int) ?? 0) == 0 {
                if let ok = ax(it, kAXEnabledAttribute) as? Bool { return ok }
            }
        }
        return true
    }

    func deliver(_ words: String) {
        guard settings.autoPaste, AXIsProcessTrusted() else { copyManually(words); return }
        let board = NSPasteboard.general
        let saved: [NSPasteboardItem] = settings.copyClipboard ? [] : (board.pasteboardItems ?? []).map { item in
            let snap = NSPasteboardItem()
            for type in item.types { if let data = item.data(forType: type) { snap.setData(data, forType: type) } }
            return snap
        }
        // Populate pasteboard first so macOS enables Edit -> Paste even if the clipboard started empty.
        guard copy(words) else { return }
        guard Self.canPasteIntoFrontApp() else { finish("Copied to clipboard"); return }
        if !settings.copyClipboard {
            let count = board.changeCount
            // Keep transcript on clipboard for 15s (not 0.7s) so manual ⌘V always rescues it if an app drops synthetic paste.
            DispatchQueue.main.asyncAfter(deadline: .now() + 15.0) {
                guard board.changeCount == count else { return }; board.clearContents(); if !saved.isEmpty { board.writeObjects(saved) }
            }
        }
        let gen = sessionGeneration; finish(settings.copyClipboard ? "Pasted & copied" : "Pasted")
        // Brief 45ms pasteboard settle so Chromium/Electron/Antigravity textboxes always read the new clipboard before ⌘V.
        deliverTask?.cancel()
        deliverTask = Task {
            try? await Task.sleep(for: .milliseconds(45)); guard !Task.isCancelled, self.sessionGeneration == gen else { return }
            if let down = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: true), let up = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: false) {
                down.flags = .maskCommand; up.flags = .maskCommand
                down.post(tap: .cghidEventTap); try? await Task.sleep(for: .milliseconds(15)); up.post(tap: .cghidEventTap)
            }
        }
    }

    func copyManually(_ words: String) {
        if copy(words) {
            if target == nil { target = .dictate; if pill == nil { pill = VoicePillPanel() }; pill?.show(for: .done("Copied to clipboard")) }
            finish("Copied to clipboard")
        }
    }

    func copy(_ words: String) -> Bool {
        let board = NSPasteboard.general; board.clearContents()
        let ok = board.setString(words, forType: .string); if !ok { phase = .manual(words) }; return ok
    }

    func finish(_ label: String) {
        phase = .done(label); let gen = sessionGeneration
        work = Task { try? await Task.sleep(for: .seconds(2.0)); if !Task.isCancelled, self.sessionGeneration == gen { cancel() } }
    }
}
