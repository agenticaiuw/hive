import AppKit
import Combine
import Foundation
import ScreenCaptureKit
import UserNotifications
import WebKit

/// Native macOS JSON-RPC and push-event bridge matching `apps/ui/src/lib/bridge.ts`.
@MainActor
final class HiveWebBridge: NSObject, WKScriptMessageHandler {
    static let shared = HiveWebBridge()
    nonisolated static let handlerName = "hiveBridge"
    nonisolated static let macCapabilities: [String: Bool] = [
        "fnDictation": true, "quickBar": true, "localTts": true, "localGitDiff": true,
        "fileReveal": true, "folderPicker": true, "autoUpdater": true, "autopilotProfile": true,
        "tccCheck": true, "antigravityDeliver": true, "localServerFallback": true, "nativeNotifications": true,
    ]
    weak var webView: WKWebView?
    var onResolve: ((Int, Bool, Any?) -> Void)?
    var onEvent: ((String, [String: Any]) -> Void)?
    private var cancellables: Set<AnyCancellable> = []
    private var observing = false
    nonisolated static func bootstrapScript() -> String {
        "window.__hiveNativePlatform = \"mac\"; window.__hiveNativeCapabilities = \(safeJSONString(macCapabilities, options: [.sortedKeys]) ?? "{}");"
    }
    nonisolated static func supportedMethods() -> Set<String> {
        [
            "host.info", "host.status", "host.retryConnection", "host.runLocally", "host.reconnectToCloudVm", "host.openPrivacySettings", "host.dismissTcc", "host.restartApp",
            "update.check", "update.install", "update.buildLocalFast", "update.restartToApply",
            "voice.toggle", "voice.cancel", "voice.installLocal", "voice.openMicSettings", "voice.openInputSettings", "voice.setWakeWord",
            "tts.speak", "tts.stop", "tts.installLocal", "tts.status",
            "fs.pickFolder", "fs.revealInFileManager", "fs.openInEditor", "fs.openExternal", "fs.localGitDiff", "fs.localFileRead", "fs.downloadAutopilotProfile", "fs.exportSetup", "fs.importSetup",
            "app.setDockBadge", "app.notify", "app.deliverExternalPrompt", "app.captureScreenshot",
            "harnesses.status", "harnesses.connect", "harnesses.disconnect", "harnesses.setAutoConnect", "clipboard.writeText",
        ]
    }
    nonisolated static func encodeJSLiteral(_ value: Any?) -> String {
        guard let value, !(value is NSNull), let wrapped = safeJSONString([value]), wrapped.count >= 2 else { return "null" }
        return String(wrapped.dropFirst().dropLast()).replacingOccurrences(of: "\u{2028}", with: "\\u2028").replacingOccurrences(of: "\u{2029}", with: "\\u2029")
    }
    func attach(webView: WKWebView) { self.webView = webView; startObservingIfNeeded() }
    func detach(webView: WKWebView) { if self.webView === webView { self.webView = nil } }
    func pushEvent(_ name: String, payload: [String: Any]) {
        onEvent?(name, payload); webView?.evaluateJavaScript("window.__hiveNativeEvent?.(\(Self.encodeJSLiteral(name)), \(Self.encodeJSLiteral(payload)));", completionHandler: nil)
    }
    func resolve(id: Int, ok: Bool, value: Any?) {
        onResolve?(id, ok, value); webView?.evaluateJavaScript("window.__hiveNativeResolve?.(\(id), \(ok ? "true" : "false"), \(Self.encodeJSLiteral(value)));", completionHandler: nil)
    }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.name == Self.handlerName, let body = message.body as? [String: Any],
              let id = (body["id"] as? NSNumber)?.intValue, let method = body["method"] as? String else { return }
        dispatch(id: id, method: method, params: body["params"] as? [String: Any] ?? [:])
    }
    private func startObservingIfNeeded() {
        guard !observing else { return }; observing = true
        let v = VoiceEngine.shared, s = IdeStore.shared
        Publishers.Merge3(v.$phase.map { _ in () }, v.$micLevel.map { _ in () }, v.$escArmedUntil.map { _ in () })
            .receive(on: DispatchQueue.main).sink { [weak self] _ in guard let self else { return }; self.pushEvent("voice:state", payload: self.voiceStatePayload()) }.store(in: &cancellables)
        v.$lastTranscript.dropFirst().sink { [weak self] words in
            guard let self else { return }; let text = words.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty, let tgt = v.target, tgt == .composer || tgt == .dictate else { return }
            self.pushEvent("voice:transcript", payload: ["target": tgt.rawValue, "text": text])
        }.store(in: &cancellables)
        Publishers.Merge4(s.$ttsSpeaking.map { _ in () }, s.$ttsLabel.map { _ in () }, s.$ttsStatus.map { _ in () }, s.$ttsInstallingLocal.map { _ in () })
            .receive(on: DispatchQueue.main).sink { [weak self] _ in guard let self else { return }; self.pushEvent("tts:state", payload: self.ttsStatusPayload()) }.store(in: &cancellables)
        Publishers.MergeMany([
            s.$serverOnline.map { _ in () }.eraseToAnyPublisher(), s.$serverAddress.map { _ in () }.eraseToAnyPublisher(),
            s.$macUpdateAvailable.map { _ in () }.eraseToAnyPublisher(), s.$macUpdateNeedsRestart.map { _ in () }.eraseToAnyPublisher(),
            s.$macUpdateInstalling.map { _ in () }.eraseToAnyPublisher(), s.$macUpdateStaged.map { _ in () }.eraseToAnyPublisher(),
            s.$macUpdateDetail.map { _ in () }.eraseToAnyPublisher(), s.$tccMissing.map { _ in () }.eraseToAnyPublisher(),
            s.$tccStale.map { _ in () }.eraseToAnyPublisher(), s.$tccDismissed.map { _ in () }.eraseToAnyPublisher(), s.$statusNote.map { _ in () }.eraseToAnyPublisher(),
        ]).debounce(for: .milliseconds(50), scheduler: DispatchQueue.main)
            .sink { [weak self] _ in guard let self else { return }; self.pushEvent("host:status", payload: self.hostStatusPayload()) }.store(in: &cancellables)
        s.$notificationNavSeq.dropFirst().receive(on: DispatchQueue.main).sink { [weak self] _ in
            guard let self else { return }; var p: [String: Any] = [:]
            if s.notificationNavTaskId > 0 { p["taskId"] = s.notificationNavTaskId }; if let sid = Int(s.notificationNavSubagentId), sid > 0 { p["subagentId"] = sid }
            if !p.isEmpty { self.pushEvent("nav:open", payload: p) }
        }.store(in: &cancellables)
        for (notif, reason) in [(NSApplication.willTerminateNotification, "quit"), (NSApplication.willHideNotification, "hide")] {
            NotificationCenter.default.publisher(for: notif).sink { [weak self] _ in self?.pushEvent("app:flushDrafts", payload: ["reason": reason]) }.store(in: &cancellables)
        }
    }

    func hostInfoPayload() -> [String: Any] {
        ["platform": "mac", "capabilities": Self.macCapabilities, "appVersion": (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "1.0", "gitSha": (Bundle.main.object(forInfoDictionaryKey: "HiveGitSha") as? String) ?? ""]
    }
    func hostStatusPayload() -> [String: Any] {
        let s = IdeStore.shared, connected = s.serverOnline && s.node != nil; var tcc: [String] = []
        if s.tccNotice { if !s.tccAx { tcc.append("Accessibility") }; if !s.tccScreen { tcc.append("Screen Recording") }; if tcc.isEmpty && s.tccStale { tcc = ["Accessibility", "Screen Recording"] } }
        let updateVer = (s.macUpdateAvailable || s.macUpdateInstalling) ? "Update" : ""
        let notice = s.statusNote.isEmpty && IdeStore.isUpdateFailureDetail(s.macUpdateDetail) ? s.macUpdateDetail : s.statusNote
        return [
            "connected": connected, "mode": !connected ? "offline" : (s.isRemoteNode ? "cloud" : "local"), "baseUrl": s.node?.base ?? s.serverAddress,
            "appVersion": (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "1.0", "gitSha": (Bundle.main.object(forInfoDictionaryKey: "HiveGitSha") as? String) ?? "",
            "updateAvailable": s.macUpdateAvailable || s.macUpdateInstalling || s.macUpdateNeedsRestart, "updateVersion": updateVer, "updateInstalling": s.macUpdateInstalling, "updateDetail": s.macUpdateDetail, "tccMissing": tcc, "notice": notice,
        ]
    }
    func ttsStatusPayload() -> [String: Any] {
        let s = IdeStore.shared
        return ["speaking": s.ttsSpeaking, "label": s.ttsLabel, "localInstalled": s.ttsStatus.localInstalled || IdeStore.isLocalTtsInstalled(), "installing": s.ttsInstallingLocal]
    }
    func voiceStatePayload() -> [String: Any] {
        let v = VoiceEngine.shared; var phase = "idle", notice = "", startedAt: Int64? = nil
        switch v.phase {
        case .idle, .done: phase = "idle"
        case .starting: phase = "listening"
        case .listening(let d): phase = "listening"; startedAt = Int64(d.timeIntervalSince1970 * 1000)
        case .transcribing: phase = "transcribing"; notice = v.transcribingProgress
        case .installing: phase = "transcribing"; notice = "Downloading voice model..."
        case .micDenied: phase = "error"; notice = "Allow mic in System Settings"
        case .relaunchNeeded: phase = "error"; notice = "Relaunch Hive to restore microphone access"
        case .notice(let m), .manual(let m): phase = "error"; notice = m
        case .retry: phase = "error"; notice = "Audio saved - retry dictation"
        }
        var p: [String: Any] = ["target": v.target?.rawValue ?? "composer", "phase": phase, "micLevel": Double(v.micLevel), "escArmed": v.escArmedUntil.map { $0 > Date() } ?? false, "localReady": v.localReady]
        if let startedAt { p["startedAt"] = startedAt }; if !notice.isEmpty { p["notice"] = notice }; return p
    }

    func dispatch(id: Int, method: String, params: [String: Any]) {
        let s = IdeStore.shared, v = VoiceEngine.shared, done = { self.resolve(id: id, ok: true, value: nil) }
        switch method {
        case "host.info": resolve(id: id, ok: true, value: hostInfoPayload())
        case "host.status": resolve(id: id, ok: true, value: hostStatusPayload())
        case "host.retryConnection": s.retryConnection(); done()
        case "host.runLocally": s.runLocally(); done()
        case "host.reconnectToCloudVm": s.reconnectToCloudVM(); done()
        case "host.openPrivacySettings": s.openPrivacySettings(); done()
        case "host.dismissTcc": s.dismissTcc(); done()
        case "host.restartApp": done(); v.relaunchInstalledApp()
        case "update.check": s.refreshMacUpdateAvailability(announce: true); done()
        case "update.install": s.installMacApp(); done()
        case "update.buildLocalFast": s.buildLocalFastMacUpdate(); done()
        case "update.restartToApply": s.restartToApplyMacUpdate(); done()
        case "voice.toggle": let raw = (params["target"] as? String) ?? "composer"; v.toggle(raw == "dictate" ? .dictate : (raw == "quickBar" ? .quickBar : .composer)); done()
        case "voice.cancel": v.cancelAll(); done()
        case "voice.installLocal": v.installLocal(for: .composer); done()
        case "voice.openMicSettings": v.openMicSettings(); done()
        case "voice.openInputSettings": v.openInputSettings(); done()
        case "voice.setWakeWord": MacWakeWordListener.shared.setEnabled((params["enabled"] as? Bool) ?? false); done()
        case "tts.speak": s.playSpokenText((params["text"] as? String) ?? "", label: (params["label"] as? String) ?? "Read Aloud", forceSystemVoice: (params["forceSystem"] as? Bool) ?? false); done()
        case "tts.stop": s.stopReadAloud(); done()
        case "tts.installLocal": s.installLocalTts(); done()
        case "tts.status": resolve(id: id, ok: true, value: ttsStatusPayload())
        case "fs.pickFolder": pickFolder(id: id, prompt: params["prompt"] as? String)
        case "fs.revealInFileManager": if let p = resolveLocalPath(params["path"] as? String ?? "") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: p)]) }; done()
        case "fs.openInEditor": openInEditor(path: params["path"] as? String ?? ""); done()
        case "fs.openExternal": openExternal(params["url"] as? String ?? ""); done()
        case "fs.localGitDiff": handleLocalGitDiff(id: id, params: params)
        case "fs.localFileRead": handleLocalFileRead(id: id, params: params)
        case "fs.downloadAutopilotProfile": s.downloadAutopilotProfile((params["kind"] as? String) ?? "macos", filename: (params["filename"] as? String) ?? "Hive-Autopilot.mobileconfig", openAfter: (params["openAfter"] as? Bool) ?? false); done()
        case "fs.exportSetup": s.exportHiveSetup(); done()
        case "fs.importSetup": s.importHiveSetup(); done()
        case "app.setDockBadge": let c = (params["count"] as? NSNumber)?.intValue ?? 0; NSApp?.dockTile.badgeLabel = c > 0 ? "\(c)" : ""; done()
        case "app.notify": postNotification(params); done()
        case "app.deliverExternalPrompt": handleDeliverExternalPrompt(id: id, params: params)
        case "app.captureScreenshot": handleCaptureScreenshot(id: id)
        case "harnesses.status": handleHarnesses(id: id, actionArgs: nil)
        case "harnesses.connect": handleHarnesses(id: id, actionArgs: ["connect", (params["target"] as? String) ?? "all"])
        case "harnesses.disconnect": handleHarnesses(id: id, actionArgs: ["disconnect", (params["target"] as? String) ?? "all"])
        case "harnesses.setAutoConnect": handleHarnesses(id: id, actionArgs: ["connect", "--auto-connect", ((params["enabled"] as? Bool) ?? true) ? "on" : "off"])
        case "clipboard.writeText": NSPasteboard.general.clearContents(); NSPasteboard.general.setString((params["text"] as? String) ?? "", forType: .string); done()
        default: resolve(id: id, ok: false, value: "Unknown native method: \(method)")
        }
    }

    private func pickFolder(id: Int, prompt: String?) {
        let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; if let prompt, !prompt.isEmpty { p.prompt = prompt }
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] r in self?.resolve(id: id, ok: true, value: r == .OK ? p.url?.path : nil) }
        if let w = webView?.window { p.beginSheetModal(for: w, completionHandler: done) } else { p.begin(completionHandler: done) }
    }
    private func resolveLocalPath(_ raw: String, projectSlug: String? = nil, baseDir: String? = nil) -> String? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return nil }
        let exp = t.hasPrefix("~") ? (t as NSString).expandingTildeInPath : t, mapped = IdeStore.resolveLocalPath(exp, slug: projectSlug ?? "")
        if mapped.hasPrefix("/"), FileManager.default.fileExists(atPath: mapped) { return mapped }
        let slug = (projectSlug ?? "").trimmingCharacters(in: .whitespacesAndNewlines), proj = slug.isEmpty ? nil : IdeStore.shared.projects.first { $0.slug.caseInsensitiveCompare(slug) == .orderedSame }?.path
        let dirs = [baseDir, proj.map { IdeStore.resolveLocalPath($0, slug: slug) }, slug.isEmpty ? nil : (NSHomeDirectory() + "/" + slug)].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let rel = exp.hasPrefix("./") ? String(exp.dropFirst(2)) : exp
        return dirs.map { URL(fileURLWithPath: $0).appendingPathComponent(rel).standardizedFileURL.path }.first { FileManager.default.fileExists(atPath: $0) }
    }
    private func openInEditor(path: String) {
        guard let loc = resolveLocalPath(path) else { return }; let url = URL(fileURLWithPath: loc)
        for (bid, app) in [("com.todesktop.230313mzl4w4u92", "/Applications/Cursor.app"), ("com.microsoft.VSCode", "/Applications/Visual Studio Code.app"), ("com.apple.dt.Xcode", "/Applications/Xcode.app")] {
            if let ed = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bid) ?? (FileManager.default.fileExists(atPath: app) ? URL(fileURLWithPath: app) : nil) {
                NSWorkspace.shared.open([url], withApplicationAt: ed, configuration: NSWorkspace.OpenConfiguration()) { _, err in if err != nil { NSWorkspace.shared.open(url) } }; return
            }
        }
        NSWorkspace.shared.open(url)
    }
    private func openExternal(_ raw: String) {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }
        if (t.hasPrefix("/app/") || t.hasPrefix("/api/")), let n = IdeStore.shared.node, let u = IdeStore.serverFileURL(for: t, base: n.base, token: n.token) { NSWorkspace.shared.open(u); return }
        if let u = URL(string: t), ["http", "https", "mailto"].contains((u.scheme ?? "").lowercased()) { NSWorkspace.shared.open(u) }
    }
    private func handleLocalFileRead(id: Int, params: [String: Any]) {
        guard let loc = resolveLocalPath((params["path"] as? String) ?? "", projectSlug: params["projectSlug"] as? String, baseDir: params["baseDir"] as? String) else { resolve(id: id, ok: true, value: nil); return }
        Task { [weak self] in
            let res: [String: Any]? = await Task.detached(priority: .userInitiated) {
                var isDir: ObjCBool = false; guard FileManager.default.fileExists(atPath: loc, isDirectory: &isDir), !isDir.boolValue, let fh = try? FileHandle(forReadingFrom: URL(fileURLWithPath: loc)) else { return nil }
                defer { try? fh.close() }; let size = ((try? FileManager.default.attributesOfItem(atPath: loc))?[.size] as? NSNumber)?.intValue ?? 0, data = (try? fh.read(upToCount: 1_500_000)) ?? Data()
                return ["content": String(data: data, encoding: .utf8) ?? String(decoding: data, as: UTF8.self), "truncated": size > data.count]
            }.value; self?.resolve(id: id, ok: true, value: res)
        }
    }
    private func handleLocalGitDiff(id: Int, params: [String: Any]) {
        guard let loc = resolveLocalPath((params["path"] as? String) ?? "", projectSlug: params["projectSlug"] as? String, baseDir: params["baseDir"] as? String) else { resolve(id: id, ok: true, value: nil); return }
        Task { [weak self] in
            let diff: String = await Task.detached(priority: .userInitiated) {
                let dir = (loc as NSString).deletingLastPathComponent, nm = (loc as NSString).lastPathComponent
                for args in [["diff", "HEAD", "--", nm], ["diff", "--", nm], ["diff", "--cached", "--", nm], ["diff", "HEAD~1", "HEAD", "--", nm]] {
                    let (ok, out) = IdeStore.runSync("/usr/bin/git", args, cwd: dir, pathEnv: "", mergeStderr: false); if ok && !out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return out }
                }
                let (okP, porc) = IdeStore.runSync("/usr/bin/git", ["status", "--porcelain", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
                return (okP && porc.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("??")) ? IdeStore.runSync("/usr/bin/git", ["diff", "--no-index", "--", "/dev/null", nm], cwd: dir, pathEnv: "", mergeStderr: false).1 : ""
            }.value; self?.resolve(id: id, ok: true, value: diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : ["diff": diff])
        }
    }
    private func postNotification(_ params: [String: Any]) {
        guard Bundle.main.bundleIdentifier != nil else { return }
        let c = UNMutableNotificationContent(); c.title = (params["title"] as? String) ?? "Hive"; c.body = (params["body"] as? String) ?? ""; c.sound = .default
        var info: [String: Any] = [:]; if let tid = (params["taskId"] as? NSNumber)?.intValue { info["task_id"] = tid }; if let sid = (params["subagentId"] as? NSNumber)?.intValue { info["subagent_id"] = "\(sid)" }; c.userInfo = info
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "hive-\((params["key"] as? String) ?? UUID().uuidString)", content: c, trigger: nil)) { _ in }
    }
    private func handleDeliverExternalPrompt(id: Int, params: [String: Any]) {
        let agent = (params["agentName"] as? String) ?? "", rawText = (params["text"] as? String) ?? "", fallbacks = (params["fallbackTitles"] as? [String]) ?? [], role = (params["agentRole"] as? String) ?? "external"
        let files = ((params["localFiles"] as? [String]) ?? []).map { URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath) }
        Task { [weak self] in
            let ok = await Task.detached(priority: .userInitiated) {
                let sent = AntigravityBridge.deliverPrompt(agentName: agent, text: AntigravityBridge.appendLocalAttachmentHints(text: rawText, localFiles: files), fallbackTitles: fallbacks, agentRole: role)
                if !sent && !agent.isEmpty { AntigravityBridge.markInboxDirty(agentName: agent) }; return sent
            }.value; self?.resolve(id: id, ok: true, value: ["ok": ok, "detail": ok ? "Delivered to external desktop app" : "Queued for external inbox"])
        }
    }
    private func handleHarnesses(id: Int, actionArgs: [String]?) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            if let args = actionArgs { let _ = IdeStore.runSync(IdeStore.hiveBin, args, cwd: NSHomeDirectory(), pathEnv: "") }
            let (ok, out) = IdeStore.runSync(IdeStore.hiveBin, ["detect", "--status"], cwd: NSHomeDirectory(), pathEnv: "")
            let parsed = (ok ? out.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } : nil) ?? ["supported": true, "autoConnect": true, "harnesses": []]
            DispatchQueue.main.async { self?.resolve(id: id, ok: true, value: parsed) }
        }
    }
    private func handleCaptureScreenshot(id: Int) {
        guard CGPreflightScreenCaptureAccess() else { CGRequestScreenCaptureAccess(); resolve(id: id, ok: true, value: nil); return }
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        Task { [weak self] in
            guard let dispId = screen?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
                  let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
                  let display = content.displays.first(where: { $0.displayID == dispId }) else { self?.resolve(id: id, ok: true, value: nil); return }
            let cfg = SCStreamConfiguration(), scale = screen?.backingScaleFactor ?? 2; cfg.width = Int(ceil(display.frame.width * scale)); cfg.height = Int(ceil(display.frame.height * scale)); cfg.showsCursor = false
            guard let cg = try? await SCScreenshotManager.captureImage(contentFilter: SCContentFilter(display: display, excludingWindows: []), configuration: cfg),
                  let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else { self?.resolve(id: id, ok: true, value: nil); return }
            self?.resolve(id: id, ok: true, value: ["dataUrl": "data:image/png;base64,\(png.base64EncodedString())", "name": "screenshot-\(Int(Date().timeIntervalSince1970)).png"])
        }
    }
}
