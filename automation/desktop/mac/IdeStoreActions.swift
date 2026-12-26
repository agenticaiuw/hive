import AVFoundation
import AppKit
import EventKit
import Foundation
import SafariServices
import Security
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Store Actions
@MainActor enum RecentSendDedup {
    static var inFlight: Set<String> = [], recent: [String: TimeInterval] = [:]
    static func begin(_ fp: String, window: TimeInterval = 3.0) -> Bool {
        let now = ProcessInfo.processInfo.systemUptime
        recent = recent.filter { now - $0.value < max(window, 3.0) }
        if inFlight.contains(fp) || recent[fp].map({ now - $0 < window }) == true { return false }
        inFlight.insert(fp); recent[fp] = now; return true
    }
    static func finish(_ fp: String, ok: Bool) { inFlight.remove(fp); if !ok { recent.removeValue(forKey: fp) } }
}

extension IdeStore {
    // Moving between chats and pages.
    func openHive() {
        selectedChat = nil; direct = false; viewingOrchestrator = false; attachedPath = ""; runTarget = "all"
        loadActiveDraft()
        show(.agents)
    }
    func openOrchestrator() {
        focusLogId = 0; viewingOrchestrator = true
        selectedChat = nil; direct = false; attachedPath = ""; runTarget = "all"
        page = .chat; sessionTab = .activity
        resetRemoteChat(keepCached: nil)
        refreshChat()
    }
    func fetchTaskOutcome(_ id: Int, force: Bool = false, retryCount: Int = 0) {
        guard id > 0 else { return }
        if !force, let cur = taskOutcomes[id], let item = tasks.first(where: { $0.id == id }), cur.updated >= item.updated && cur.updated > 0 {
            return
        }
        if loadingTaskOutcomes.contains(id) { return }
        loadingTaskOutcomes.insert(id)
        taskOutcomeErrors.remove(id)
        let _ = retryCount
        Task {
            defer { loadingTaskOutcomes.remove(id) }
            // timeout=5 with idempotent=true performs 1 attempt + 1 automatic retry (~10s max total).
            guard let r = await api("GET", "/api/tasks/\(id)/outcome", timeout: 5, idempotent: true) as? [String: Any] else {
                taskOutcomeErrors.insert(id)
                return
            }
            let parseThread: ([[String: Any]]) -> [TaskThreadItem] = { arr in
                arr.compactMap { m in
                    let tid = (m["id"] as? NSNumber)?.intValue ?? 0
                    guard tid > 0 else { return nil }
                    return TaskThreadItem(
                        id: tid,
                        title: m["title"] as? String ?? "",
                        status: m["status"] as? String ?? "",
                        updated: (m["updated"] as? NSNumber)?.int64Value ?? 0,
                        outcome: m["outcome"] as? String ?? ""
                    )
                }
            }
            let recalledRows: [TaskRecalledItem] = (r["recalled"] as? [[String: Any]] ?? []).map { m in
                TaskRecalledItem(
                    kind: m["kind"] as? String ?? "rule",
                    itemId: (m["id"] as? NSNumber)?.intValue ?? 0,
                    title: m["title"] as? String ?? "",
                    detail: m["detail"] as? String ?? "",
                    quote: m["quote"] as? String ?? "",
                    defaultAction: m["default_action"] as? String ?? "",
                    changedTo: m["changed_to"] as? String ?? "",
                    createdAt: (m["created_at"] as? NSNumber)?.int64Value ?? 0,
                    source: m["source"] as? String ?? "recalled"
                )
            }
            let controlRows: [TaskSettingControl] = (r["controls"] as? [[String: Any]] ?? []).map { m in
                let tv = m["target_value"]
                let uv = m["undo_value"]
                let cur = m["current"]
                let stringify: (Any?) -> String = { v in
                    if let b = v as? Bool { return b ? "true" : "false" }
                    if let n = v as? NSNumber { return n.stringValue }
                    return v as? String ?? ""
                }
                let extraStr: String = {
                    if let e = m["extra"] as? [String: Any], !e.isEmpty, let s = safeJSONString(e) { return s }
                    return ""
                }()
                return TaskSettingControl(
                    key: m["key"] as? String ?? "",
                    title: m["title"] as? String ?? "",
                    detail: m["detail"] as? String ?? "",
                    consequence: m["consequence"] as? String ?? "",
                    section: m["section"] as? String ?? "general",
                    kind: m["kind"] as? String ?? "toggle",
                    currentText: stringify(cur),
                    targetValue: stringify(tv),
                    undoValue: stringify(uv),
                    active: (m["active"] as? Bool) ?? false,
                    buttonLabel: m["button_label"] as? String ?? "Apply",
                    extraJson: extraStr
                )
            }
            let stepRows: [TaskLogStep] = (r["steps"] as? [[String: Any]] ?? []).map { m in
                TaskLogStep(
                    id: (m["id"] as? NSNumber)?.intValue ?? 0,
                    at: (m["at"] as? NSNumber)?.int64Value ?? 0,
                    who: m["who"] as? String ?? "tool",
                    text: m["text"] as? String ?? ""
                )
            }
            taskOutcomes[id] = TaskOutcomeDetail(
                id: id,
                title: r["title"] as? String ?? "",
                status: r["status"] as? String ?? "",
                quote: r["quote"] as? String ?? "",
                outcome: r["outcome"] as? String ?? "",
                outcomeHtml: r["outcome_html"] as? String ?? "",
                outcomeDiff: r["outcome_diff"] as? String ?? "",
                why: r["why"] as? String ?? "",
                need: r["need"] as? String ?? "",
                updated: (r["updated"] as? NSNumber)?.int64Value ?? 0,
                reviewedAt: (r["reviewed_at"] as? NSNumber)?.int64Value ?? 0,
                dependsOn: {
                    var ids: [Int] = []
                    if let raw = r["depends_on_json"] as? String, let data = raw.data(using: .utf8),
                       let arr = try? JSONSerialization.jsonObject(with: data) as? [Any] {
                        for el in arr { if let n = (el as? NSNumber)?.intValue, n > 0, !ids.contains(n) { ids.append(n) } }
                    }
                    if let d0 = (r["depends_on"] as? NSNumber)?.intValue, d0 > 0, !ids.contains(d0) { ids.insert(d0, at: 0) }
                    return ids
                }(),
                followsUpId: (r["follows_up_id"] as? NSNumber)?.intValue ?? 0,
                threadRootId: (r["thread_root_id"] as? NSNumber)?.intValue ?? 0,
                threadChain: parseThread(r["thread_chain"] as? [[String: Any]] ?? []),
                followUps: parseThread(r["follow_ups"] as? [[String: Any]] ?? []),
                controls: controlRows, recalled: recalledRows,
                steps: stepRows, outcomeHistory: TaskOutcomeRevision.parseList(r["outcome_history"])
            )
        }
    }
    func isFollowUpQueued(_ taskId: Int) -> Bool {
        Composer.extractFollowUpIds(input).contains(taskId) || replyTargets.contains { $0.id == taskId }
    }
    func toggleFollowUp(task item: TaskItem) {
        let token = ChatTextView.followUpToken(id: item.id, title: item.title)
        if input.contains(token) {
            input = input.replacingOccurrences(of: "\(token) ", with: "").replacingOccurrences(of: token, with: "").trimmingCharacters(in: .whitespaces)
        } else {
            let trimmed = input.trimmingCharacters(in: .whitespaces)
            input = trimmed.isEmpty ? "\(token) " : "\(trimmed) \(token) "
            NotificationCenter.default.post(name: .init("hive.focusComposer"), object: nil)
        }
        replyTargets.removeAll { $0.id == item.id }
    }
    func clearFollowUp() {
        replyTargets.removeAll()
    }
    func applyTaskSetting(key: String, value: String, extraJson: String = "", taskId: Int = 0) {
        let parsedVal: Any = value == "true" ? (true as Any) : (value == "false" ? (false as Any) : (value as Any))
        var body: [String: Any] = ["key": key, "value": parsedVal]
        if !extraJson.isEmpty, let d = extraJson.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: d) {
            body["extra"] = obj
        }
        Task {
            if let r = await api("POST", "/api/settings/apply", body: body, timeout: 10) as? [String: Any] {
                if let sum = r["summary"] as? String, !sum.isEmpty { statusNote = sum }
                refreshState()
                if taskId > 0 { fetchTaskOutcome(taskId, force: true) }
            }
        }
    }
    func removeTaskRecalled(_ item: TaskRecalledItem, taskId: Int) {
        Task {
            if item.kind == "memory" {
                _ = await api("POST", "/api/memory", body: ["action": "archive", "id": item.itemId, "reason": "Removed inline from Task Workspace"], timeout: 10)
                statusNote = "Removed context item"
            } else {
                _ = await api("DELETE", "/api/rules/\(item.itemId)", timeout: 10)
                statusNote = "Removed rule"
            }
            refreshState()
            if taskId > 0 { fetchTaskOutcome(taskId, force: true) }
        }
    }
    func openHiveTarget(_ target: String) {
        if target == "hive://catchup-close" { refreshState(); return }
        if target == "hive://orchestrator" { openOrchestrator(); return }
        if target == "hive://apps" { show(.apps); return }
        if target == "hive://devices" || target == "hive://settings" || target.hasPrefix("hive://settings?") {
            if let q = target.split(separator: "?", maxSplits: 1).dropFirst().first,
               let tab = q.split(separator: "&").first(where: { $0.hasPrefix("tab=") }) {
                settingsTab = String(tab.dropFirst(4))
            }
            show(.devices); return
        }
        if target == "hive://coach" { openCoach(); return }
        if target == "hive://memory/vault" { expandSavedLogins = true; show(.devices); return }
        if target == "hive://memory/index" { showIndexLife.toggle(); return }
        if target.hasPrefix("hive://knowledge") {
            if let q = target.split(separator: "?", maxSplits: 1).dropFirst().first,
               let tab = q.split(separator: "&").first(where: { $0.hasPrefix("tab=") }) {
                let t = String(tab.dropFirst(4))
                switch t {
                case "rules": settingsOverlay = .rules; show(.devices); return
                case "brief": settingsOverlay = .brief; show(.devices); return
                case "playbooks": settingsOverlay = .playbooks; show(.devices); return
                case "diagnostics": settingsOverlay = .diagnostics; show(.devices); return
                case "agents": showAlwaysOnInspector = true; show(.agents); return
                default: kbViewTab = t; lifeViewRev += 1
                }
            }
            show(.knowledge); return
        }
        if target.hasPrefix("hive://task/") {
            let tail = String(target.dropFirst("hive://task/".count))
            let parts = tail.split(separator: "?", maxSplits: 1)
            if let tid = Int(parts.first ?? ""), tid > 0 {
                var lid = 0
                if parts.count > 1, let q = parts[1].split(separator: "&").first(where: { $0.hasPrefix("log=") }) {
                    lid = Int(q.dropFirst(4)) ?? 0
                }
                open(task: tid, focusLogId: lid); return
            }
        }
        if RichOutcomeParser.isImageLink(isBang: false, label: "", href: target) { ImageLightboxPanel.shared.openSource(target); return }
        if let url = URL(string: target), ["http", "https", "mailto"].contains(url.scheme?.lowercased() ?? "") { NSWorkspace.shared.open(url); return }
        if let n = node, let srvURL = Self.serverFileURL(for: target, base: n.base, token: n.token) { NSWorkspace.shared.open(srvURL); return }
        if let fileURL = Self.localFileURL(for: target), FileManager.default.fileExists(atPath: fileURL.path) {
            let ext = fileURL.pathExtension.lowercased()
            let openDirectly: Set<String> = ["html", "htm", "png", "jpg", "jpeg", "webp", "gif", "svg", "pdf", "mp4", "mov", "m4a", "wav", "mp3", "md", "txt", "json"]
            if openDirectly.contains(ext) { NSWorkspace.shared.open(fileURL) }
            else { NSWorkspace.shared.activateFileViewerSelecting([fileURL]) }
            return
        }
    }
    nonisolated static func serverFileURL(for target: String, base: String, token: String) -> URL? {
        let t = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (t.hasPrefix("/api/") || t.hasPrefix("/app/")), !base.isEmpty else { return nil }
        let cleanBase = base.trimmingCharacters(in: CharacterSet(charactersIn: "/")), parts = t.split(separator: "?", maxSplits: 1)
        let encPath = String(parts[0]).contains("%") ? String(parts[0]) : (String(parts[0]).addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? String(parts[0]))
        let full = parts.count > 1 ? "\(encPath)?\(parts[1])" : encPath, sep = parts.count > 1 ? "&" : "?"
        let encKey = token.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? token
        return URL(string: "\(cleanBase)\(full)\(token.isEmpty ? "" : "\(sep)key=\(encKey)")")
    }
    func openExternalApp(for agentName: String, harness: String = "") {
        let low = "\(agentName) \(harness)".lowercased()
        let targets: [(String, String)] = low.contains("antigravity") ? [("com.google.antigravity", "/Applications/Antigravity.app")]
            : low.contains("claude") ? [("com.anthropic.claudefordesktop", "/Applications/Claude.app"), ("com.apple.Terminal", "/System/Applications/Utilities/Terminal.app")]
            : [("com.openai.codex", "/Applications/Codex.app"), ("com.apple.Terminal", "/System/Applications/Utilities/Terminal.app")]
        for (bid, path) in targets {
            let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bid) ?? (FileManager.default.fileExists(atPath: path) ? URL(fileURLWithPath: path) : nil)
            if let running = NSRunningApplication.runningApplications(withBundleIdentifier: bid).first(where: { !$0.isTerminated }) {
                if #available(macOS 14.0, *) { NSApp.yieldActivation(to: running) }
                running.unhide(); running.activate(options: [.activateAllWindows])
                if let appURL { let cfg = NSWorkspace.OpenConfiguration(); cfg.activates = true; NSWorkspace.shared.openApplication(at: appURL, configuration: cfg) { _, _ in } }
                return
            }
            if let appURL {
                let cfg = NSWorkspace.OpenConfiguration(); cfg.activates = true
                NSWorkspace.shared.openApplication(at: appURL, configuration: cfg) { _, err in if err != nil { let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/open"); p.arguments = ["-a", appURL.path]; try? p.run() } }
                return
            }
        }
        flash("Open your external app to continue this session.")
    }
    nonisolated static func localFileURL(for target: String) -> URL? {
        let t = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return nil }
        if t.lowercased().hasPrefix("hive://file?") {
            let raw = URLComponents(string: t)?.queryItems?.first(where: { $0.name == "path" })?.value
                ?? t.split(separator: "?", maxSplits: 1).dropFirst().first.flatMap { String($0.split(separator: "#", maxSplits: 1).first ?? $0).split(separator: "&").first(where: { $0.hasPrefix("path=") }) }.map { let v = String($0.dropFirst(5)); return v.removingPercentEncoding ?? v }
            guard let p = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty else { return nil }
            return URL(fileURLWithPath: (p as NSString).expandingTildeInPath)
        }
        if t.hasPrefix("hive:///") { let r = String(t.dropFirst("hive://".count)); return URL(fileURLWithPath: ((r.removingPercentEncoding ?? r) as NSString).expandingTildeInPath) }
        if t.hasPrefix("file://") {
            if let u = URL(string: t), u.isFileURL { return u }
            let r = String(t.dropFirst("file://".count))
            return URL(fileURLWithPath: ((r.removingPercentEncoding ?? r) as NSString).expandingTildeInPath)
        }
        if (t.hasPrefix("/") && !t.hasPrefix("/api/") && !t.hasPrefix("/app/")) || t.hasPrefix("~") { return URL(fileURLWithPath: (t as NSString).expandingTildeInPath) }
        return nil
    }
    func open(task id: Int, focusLogId: Int = 0) {
        self.focusLogId = focusLogId
        openSession(id, preferActivity: focusLogId > 0)
    }
    var catchupQueue: [TaskItem] {
        let user = sessions.filter { !$0.focus.isBackgroundService && !$0.focus.isSubagentTask }
        return user.compactMap { sess -> TaskItem? in
            let t = sess.focus
            let maxChecked = sess.tasks.map(\.checkedAt).max() ?? t.checkedAt
            let unread = sess.tasks.map(\.unreadUpdates).reduce(0, +)
            if t.status == "done" { return isDoneReviewed(t) ? nil : t }
            if t.status == "needs" { return (maxChecked == 0 || unread > 0 || t.updated > maxChecked) ? t : nil }
            if IdeStore.active.contains(t.status) { return (maxChecked == 0 || unread > 0) ? t : nil }
            return nil
        }.sorted { a, b in
            let pa = a.status == "needs" ? 0 : (a.status == "done" ? 2 : 1)
            let pb = b.status == "needs" ? 0 : (b.status == "done" ? 2 : 1)
            return pa != pb ? pa < pb : a.updated > b.updated
        }
    }
    private func openSession(_ id: Int?, project: String = "", path: String = "", direct fresh: Bool = false, preferActivity: Bool = false) {
        let prevDraftKey = activeDraftKey
        page = .chat; selectedChat = id; viewingOrchestrator = false
        selectedProject = local?.task.project ?? project; attachedPath = local?.folder ?? path
        runTarget = attachedPath.isEmpty ? "all" : "local"
        showTerm = false; termLog = ""; termInput = ""; auditPlan = nil
        resetRemoteChat(keepCached: id); direct = fresh || (id == nil && inFolder)
        let openTasks = id.flatMap { tid in sessions.first { $0.focus.id == tid || $0.tasks.contains { $0.id == tid } }?.tasks }.map(BoardSession.visiblePanelTasks) ?? []
        sessionTab = (fresh || inFolder || preferActivity) ? .activity : (!openTasks.isEmpty ? .tasks : .workspace)
        if activeDraftKey != prevDraftKey { let d = draft(for: activeDraftKey); suppressingDraftSave = true; input = d.isEmpty && id != nil ? draft(for: "chat:\(id!)") : d; suppressingDraftSave = false }
        if let local { provider = local.provider; log = local.entries; latestRowId = log.count }
        if inFolder && provider.isEmpty { provider = providers.first { localExecutable($0.id) != nil }?.id ?? "" }
        refreshChat()
    }
    // A note in the top bar that clears itself.
    func flash(_ text: String) {
        statusNote = text
        Task { try? await Task.sleep(nanoseconds: 8_000_000_000); if statusNote == text { statusNote = "" } }
    }
    func show(_ p: Page, result: String = "") {
        let prevKey = activeDraftKey; searchResult = result
        if p != .chat { viewingOrchestrator = false }
        if p == .agents && (selectedChat != nil || direct || !attachedPath.isEmpty) { selectedChat = nil; direct = false; attachedPath = ""; runTarget = "all" }
        if p == .rules { settingsOverlay = .rules; page = .devices; if activeDraftKey != prevKey { loadActiveDraft() }; refreshState(); return }
        page = p
        if activeDraftKey != prevKey { loadActiveDraft() }
        refreshState()
    }
    static func ago(_ now: Int64, _ at: Int64) -> String {
        let m = (now - at) / 60_000
        return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? "\(m)m" : m < 1440 ? "\(m / 60)h" : "\(m / 1440)d"
    }

    func addProjectFolder() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.prompt = "Attach"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let slug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        openSession(nil, project: slug, path: url.path)
    }

    func runTerminalCommand() {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; if cmd == "clear" { termLog = ""; return }
        termLog += "$ \(cmd)\n"
        let cwd = activeCwd, pe = loginPath, me = self
        Task.detached {
            let (_, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.termLog += out + (out.hasSuffix("\n") ? "" : "\n") }
        }
    }

    func loginProvider(_ id: String) {
        statusNote = "Starting server sign-in…"
        Task {
            let v = await api("POST", "/api/accounts/login", body: ["provider": id], timeout: 20)
            statusNote = ""
            applyAccounts(v)
            if let u = providers.first(where: { $0.id == id })?.loginUrl, !u.isEmpty, let url = URL(string: u) {
                NSWorkspace.shared.open(url)
            }
        }
    }

    func submitAccountCode(_ id: String) {
        let code = (authCodes[id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty else { return }
        authCodes[id] = ""
        statusNote = "Completing sign-in…"
        Task {
            let v = await api("POST", "/api/accounts/code", body: ["provider": id, "code": code], timeout: 20)
            statusNote = ""
            applyAccounts(v)
        }
    }

    func setDefaultProvider(_ id: String) {
        Task {
            if let v = await api("POST", "/api/accounts/default", body: ["provider": id]) {
                applyAccounts(v)
                provider = id
            }
        }
    }
    // The coding tools on this Mac and whether Hive's MCP and hooks reach them; `connect` first wires one in ("all": every tool).
    // The result lands in `connectResult` beside the Connect buttons, not the top bar (a Reinstall may be holding that).
    func scanHarnesses(connect id: String? = nil) {
        if id != nil {
            guard !connectingHarnesses else { return }
            connectingHarnesses = true; connectResult = ""; connectFailed = false
        }
        let bin = Self.hiveBin, me = self
        Task.detached {
            let wired = id.map { Self.runSync(bin, ["connect", $0], cwd: NSHomeDirectory(), pathEnv: "") }
            let (_, out) = Self.runSync(bin, ["detect"], cwd: NSHomeDirectory(), pathEnv: "")
            let found = ((try? JSONSerialization.jsonObject(with: Data(out.utf8))) as? [[String: Any]] ?? []).map {
                HarnessItem(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", installed: $0["installed"] as? Bool ?? false, mcp: $0["mcp"] as? Bool ?? false, hooks: $0["hooks"] as? Bool ?? false)
            }
            if wired != nil { try? await Task.sleep(nanoseconds: 500_000_000) }   // wiring takes milliseconds; let the click visibly register
            await MainActor.run {
                if !found.isEmpty { me.harnesses = found }
                guard let id, let wired else { return }
                let ok = wired.0, why = wired.1.trimmingCharacters(in: .whitespacesAndNewlines)
                let names = me.harnesses.filter { $0.installed && $0.mcp && (id == "all" || $0.id == id) }.map(\.name)
                me.connectingHarnesses = false
                me.connectFailed = !ok || names.isEmpty
                me.connectResult = !ok ? (why.isEmpty ? "Couldn’t connect your coding tools." : "Couldn’t connect: \(why)")
                    : !names.isEmpty ? "Connected: \(names.joined(separator: ", "))"
                    : id == "all" ? "No coding tools found on this Mac yet." : "Couldn’t confirm the connection."
                me.refreshProviders()
            }
        }
    }
    private func displayLocal(_ thread: LocalSession) {
        objectWillChange.send()
        if local === thread { log = thread.entries; latestRowId = log.count }
    }
    private func runLocal(_ exe: String, _ text: String, folder: String) -> Bool {
        let id = selectedChat ?? -(localSessions.count + 1)
        let thread = local ?? LocalSession(TaskItem(id: id, title: String(text.prefix(90)), status: "working", project: selectedProject, need: "", updated: 0, mode: "direct", device: Host.current().localizedName ?? "This Mac"), folder: folder, provider: provider)
        guard thread.process == nil else { flash("Wait for the current turn to finish."); return false }
        if URL(fileURLWithPath: exe).lastPathComponent == "agy" && !Self.runSync(exe, ["login", "--status"], cwd: folder, pathEnv: loginPath).0 {
            flash("Sign in to local agy CLI first (`agy login`) or reconnect to your Cloud VM.")
            return false
        }
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: exe); process.currentDirectoryURL = URL(fileURLWithPath: folder)
        process.arguments = Self.localCliArgs(prov: thread.provider, text: text, cwd: folder, mode: mode, effort: effort, sid: thread.sid, model: model)
        process.environment = ProcessInfo.processInfo.environment.merging(["PATH": loginPath]) { _, path in path }
        process.standardInput = FileHandle.nullDevice; process.standardOutput = pipe; process.standardError = pipe
        do { try process.run() } catch { flash(error.localizedDescription); return false }
        thread.process = process; thread.task.status = "working"; thread.task.updated = Int64(Date().timeIntervalSince1970 * 1000)
        thread.append("owner", text)
        localSessions[id] = thread; selectedChat = id; direct = false; dashboard = false; ownerSendRevision &+= 1
        displayLocal(thread)
        Task {
            do {
                for try await line in pipe.fileHandleForReading.bytes.lines {
                    thread.consume(line); displayLocal(thread)
                }
            } catch { thread.append("hive", error.localizedDescription) }
            await Task.detached { process.waitUntilExit() }.value
            thread.process = nil
            if thread.task.status != "dropped" {
                thread.task.status = process.terminationStatus == 0 ? "done" : "needs"
                if process.terminationStatus != 0 {
                    thread.task.progress = "CLI exited with status \(process.terminationStatus)."
                    thread.append("hive", thread.task.progress)
                }
            }
            thread.task.updated = Int64(Date().timeIntervalSince1970 * 1000)
            displayLocal(thread)
        }
        return true
    }

    private func localExecutable(_ provider: String) -> String? {
        let name = provider == "antigravity" ? "agy" : provider
        return ["codex", "claude", "agy"].contains(name) ? Self.findCli(name, pathEnv: loginPath) : nil
    }
    func tryDeliverToAntigravityDesktop(taskId: Int, text: String, files: [URL] = []) async -> Bool {
        guard let t = tasks.first(where: { $0.id == taskId }), !t.agentName.isEmpty, t.isExternalSession else { return false }
        let agent = t.agentName, role = t.agentRole
        guard agent.hasPrefix("antigravity:") else {
            AntigravityBridge.markInboxDirty(agentName: agent)
            return false
        }
        let ext = tasks.first(where: { $0.agentName == agent && $0.mode == "external" })
        let fallbacks = [t.sessionTitle, ext?.sessionTitle ?? "", ext?.title ?? "", t.title]
        let payload = AntigravityBridge.appendLocalAttachmentHints(text: text, localFiles: files)
        let ok = await Task.detached(priority: .userInitiated) { AntigravityBridge.deliverPrompt(agentName: agent, text: payload, fallbackTitles: fallbacks, agentRole: role) }.value
        if ok { flash("Sent directly to Antigravity Desktop") }
        else { AntigravityBridge.markInboxDirty(agentName: agent) }
        return ok
    }
    func send(_ draft: String, files: [URL], auditPlan: [String: Any]? = nil, option: ClarifyOption? = nil, queue: Bool = false, clarifyTaskId: Int? = nil, followUpIds: [Int] = []) async -> Bool {
        if page == .coach {
            return await sendToCoach(draft, files: files)
        }
        let tid = selectedChat, proj = selectedProject, cwd = activeCwd, folder = chatFolder, m = mode, eff = effort, prov = provider, mod = model, fresh = selectedChat == nil && (direct || !folder.isEmpty)
        let draftKey = tid.map { self.draftKey(for: $0) } ?? (folder.isEmpty ? "chat:new" : "folder:\(folder)")
        let clientMsgId = UUID().uuidString
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var previewParts = trimmed.isEmpty ? [] : [trimmed]
        if let option { previewParts.insert(option.label, at: 0) }
        for url in files { previewParts.append("Attachment: \(url.path)") }
        let previewText = previewParts.joined(separator: "\n\n")
        guard !previewText.isEmpty else { return false }
        let sendFingerprint = "api:\(tid ?? -999)|\(folder)|\(queue)|\(option?.label ?? "")|\(previewText)"
        guard RecentSendDedup.begin(sendFingerprint) else { return true }
        if (!vmConnected || local != nil), !folder.isEmpty && FileManager.default.fileExists(atPath: folder),
           let exe = localExecutable(local?.provider ?? prov) {
            let localOk = runLocal(exe, previewText, folder: folder)
            RecentSendDedup.finish(sendFingerprint, ok: localOk)
            return localOk
        }
        if local != nil { RecentSendDedup.finish(sendFingerprint, ok: false); flash("Local CLI or folder unavailable."); return false }
        let transferredPath = transferredWorkspaces[folder]
        let sessionFolder = transferredPath ?? folder
        let onMac = vmConnected && !folder.isEmpty && transferredPath == nil
        let pid = nextPendingId; nextPendingId -= 1
        if !queue {
            pendingMessages.append(PendingMessage(id: pid, target: tid, folder: folder, text: previewText))
            if selectedChat == tid && chatFolder == folder {
                ownerSendRevision &+= 1
                applyLog(target: tid, folder: folder)
            }
        }
        let previous = sendQueue
        let task = Task<Bool, Never> {
            await previous?.value
            var parts = [trimmed]
            for url in files {
                guard let encoded = await Task.detached(priority: .userInitiated, operation: { () -> String? in
                    let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 25 * 1024 * 1024,
                          let data = try? Data(contentsOf: url) else { return nil }
                    return data.base64EncodedString()
                }).value,
                      let name = url.lastPathComponent.addingPercentEncoding(withAllowedCharacters: .alphanumerics),
                      let result = await api("POST", "/api/files?node=mac&name=\(name)", body: ["data": encoded], timeout: 120) as? [String: Any],
                      let path = result["path"] as? String else {
                    pendingMessages.removeAll { $0.id == pid }
                    if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                    RecentSendDedup.finish(sendFingerprint, ok: false)
                    flash("Couldn't attach \(url.lastPathComponent). Files must be readable and 25 MB or smaller."); return false
                }
                parts.append("Attachment: \(path)")
            }
            let text = parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
            guard !text.isEmpty || option != nil else {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                RecentSendDedup.finish(sendFingerprint, ok: false)
                return false
            }
            statusNote = ""
            let reqEff = eff == "default" ? "" : eff
            let ok: Any?
            if let cid = (clarifyTaskId ?? tid), cid > 0, let option {
                var cb: [String: Any] = ["option_index": option.index, "choice": option.label, "detail": option.detail, "note": text, "client_msg_id": clientMsgId]
                let ch = option.label.trimmingCharacters(in: .whitespacesAndNewlines), det = option.detail.trimmingCharacters(in: .whitespacesAndNewlines)
                var reply = det.isEmpty ? "Clarification selected: \(ch)" : "Clarification selected: \(ch) — \(det)"
                if !text.isEmpty && text.caseInsensitiveCompare(ch) != .orderedSame { reply += "\nAdditional owner note: \(text)" }
                if !queue, await tryDeliverToAntigravityDesktop(taskId: cid, text: reply, files: files) { cb["delivery"] = "desktop_ui" }
                ok = await api("POST", "/api/tasks/\(cid)/clarify", body: cb, timeout: 30, idempotent: true)
            } else if let tid {
                let fus = replyTargets
                let fuId = followUpIds.first ?? fus.first?.id ?? 0
                let prefix = fus.map { "> Follow up on “\($0.title)”" }.joined(separator: "\n")
                let msgText = (!fus.isEmpty && !text.contains("Follow up on ")) ? "\(prefix)\n\n\(text)" : text
                var mb: [String: Any] = ["text": msgText, "client_msg_id": clientMsgId]; if m == "plan" { mb["mode"] = "plan" }; if queue { mb["queue"] = true }
                if fuId > 0 { mb["follows_up_task_id"] = fuId }
                for fid in followUpIds { if let idx = tasks.firstIndex(where: { $0.id == fid && $0.status == "needs" }) { tasks[idx].status = "working" } }
                if !fus.isEmpty {
                    for target in fus {
                        if let idx = tasks.firstIndex(where: { $0.id == target.id && $0.status == "needs" }) { tasks[idx].status = "working" }
                    }
                    clearFollowUp()
                }
                let deliverText = m == "plan" ? "[PLAN MODE: outline a plan and wait before editing]\n\(msgText)" : msgText
                if !queue, await tryDeliverToAntigravityDesktop(taskId: tid, text: deliverText, files: files) { mb["delivery"] = "desktop_ui" }
                ok = await api("POST", "/api/tasks/\(tid)/message", body: mb, timeout: 30, idempotent: true)
                if let resp = ok as? [String: Any], let qarr = resp["queued_messages"] as? [[String: Any]], selectedChat == tid {
                    queuedMessages = qarr.map(QueuedMessageItem.init)
                }
                if (ok as? [String: Any])?["queued"] as? Bool == true { flash("Queued for next turn") }
            } else if fresh {
                var sb: [String: Any] = ["prompt": text, "folder": sessionFolder, "project": folder.isEmpty ? "" : proj, "provider": prov, "model": mod, "effort": reqEff, "node": "mac", "edit_on_device": onMac, "workspace_transferred": transferredPath != nil, "nodes": onMac ? ["vm", "mac"] : ["vm"], "client_msg_id": clientMsgId]
                if m == "plan" { sb["mode"] = "plan" }
                if let auditPlan { sb["audit_plan"] = auditPlan }
                ok = await api("POST", "/api/sessions", body: sb, timeout: 30, idempotent: true)
            } else { ok = await api("POST", "/api/requests", body: ["text": text, "node": "mac", "client_msg_id": clientMsgId, "context": ["project": proj, "folder": cwd, "mode": m, "effort": reqEff, "provider": prov, "model": mod]], timeout: 30, idempotent: true) }
            if ok == nil {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                if statusNote.isEmpty { flash("Can’t reach Hive; your draft is saved") }
            } else if fresh {
                clearDraftNow(draftKey)
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == nil, chatFolder == folder, let id = (ok as? [String: Any])?["id"] as? Int { open(task: id) }
            } else {
                clearDraftNow(draftKey)
                if let idx = pendingMessages.firstIndex(where: { $0.id == pid }) {
                    pendingMessages[idx].sent = true
                }
            }
            RecentSendDedup.finish(sendFingerprint, ok: ok != nil)
            refreshState(); refreshChat(); return ok != nil
        }
        sendQueue = Task { _ = await task.value }
        return await task.value
    }

    func sendToCoach(_ draft: String, files: [URL]) async -> Bool {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var extraFiles: [URL] = [], keptLines: [String] = []
        let pathRe = try? NSRegularExpression(pattern: #"(/(?:Users|Volumes|tmp|var|private)/[^\r\n]+?\.(?:png|jpe?g|heic|webp|gif|pdf))"#, options: [.caseInsensitive])
        for line in trimmed.components(separatedBy: .newlines) {
            let p = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if p.isEmpty { if keptLines.last != "" { keptLines.append("") }; continue }
            if p.hasPrefix("/"), FileManager.default.fileExists(atPath: p) {
                let u = URL(fileURLWithPath: p); if !files.contains(u) && !extraFiles.contains(u) { extraFiles.append(u) }; continue
            }
            var remainder = line
            if let pathRe {
                let ns = line as NSString
                for m in pathRe.matches(in: line, range: NSRange(location: 0, length: ns.length)).reversed() {
                    let cand = ns.substring(with: m.range(at: 1)).trimmingCharacters(in: .whitespacesAndNewlines)
                    if FileManager.default.fileExists(atPath: cand) {
                        let u = URL(fileURLWithPath: cand); if !files.contains(u) && !extraFiles.contains(u) { extraFiles.insert(u, at: 0) }
                        if let r = Range(m.range(at: 1), in: remainder) { remainder.removeSubrange(r) }
                    }
                }
            }
            let cleanedLine = remainder.trimmingCharacters(in: .whitespaces)
            if !cleanedLine.isEmpty { keptLines.append(cleanedLine) }
        }
        let cleanText = keptLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines), allFiles = files + extraFiles
        guard !cleanText.isEmpty || !allFiles.isEmpty else { return false }
        var parts = cleanText.isEmpty ? [] : [cleanText]
        var uploaded: [String] = []
        for url in allFiles {
            guard let encoded = await Task.detached(priority: .userInitiated, operation: { () -> String? in
                let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 25 * 1024 * 1024,
                      let data = try? Data(contentsOf: url) else { return nil }
                return data.base64EncodedString()
            }).value,
                  let name = url.lastPathComponent.addingPercentEncoding(withAllowedCharacters: .alphanumerics),
                  let result = await api("POST", "/api/files?node=mac&name=\(name)", body: ["data": encoded], timeout: 120) as? [String: Any],
                  let path = result["path"] as? String else {
                flash("Couldn't attach \(url.lastPathComponent). Files must be readable and 25 MB or smaller.")
                return false
            }
            uploaded.append(path)
            parts.append("Attachment: \(path)")
        }
        let text = parts.joined(separator: "\n\n")
        guard let r = await api("POST", "/api/life/action", body: ["kind": "coach_turn", "instruction": text, "attachments": uploaded, "horizon": "horizon"], timeout: 45) as? [String: Any],
              r["ok"] as? Bool == true else {
            if statusNote.isEmpty { flash("Can’t reach Life Coach; your draft is saved") }
            return false
        }
        clearDraftNow("coach:main")
        if let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
        lifeViewRev += 1
        refreshState()
        return true
    }

    nonisolated static func localCliArgs(prov: String, text: String, cwd: String, mode: String, effort: String, sid: String?, model: String = "") -> [String] {
        switch prov {
        case "codex":
            var config: [String] = model.isEmpty ? [] : ["--model", model]
            if effort != "default" { config += ["-c", "model_reasoning_effort=\"\(effort)\""] }
            if let s = sid { return ["exec", "resume", s, "--json"] + config + [text] }
            var a = ["exec", "--json", "--skip-git-repo-check", "--cd", cwd] + config
            a += mode == "plan" ? ["-s", "read-only", text] : ["--dangerously-bypass-approvals-and-sandbox", text]
            return a
        case "claude":
            var a = ["-p", text, "--output-format", "stream-json", "--verbose", "--permission-mode", mode == "plan" ? "plan" : "bypassPermissions"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default", !["-low", "-medium", "-high", "-xhigh", "-max", "-minimal", "-none"].contains(where: { model.hasSuffix($0) }) { a += ["--effort", effort] }
            if let s = sid { a += ["--resume", s] }
            return a
        default:
            var a = ["--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default", !["-low", "-medium", "-high", "-xhigh", "-max", "-minimal", "-none"].contains(where: { model.hasSuffix($0) }) { a += ["--effort", effort] }
            if let s = sid { a += ["--conversation", s] }
            return a + ["--print", text]
        }
    }

    func deleteRule(_ id: Int) { Task { _ = await api("DELETE", "/api/rules/\(id)"); refreshState() } }
    func setAutonomyMode(_ mode: String) {
        autonomyMode = mode
        Task {
            if let v = await api("POST", "/api/autonomy", body: ["mode": mode]) as? [String: Any] {
                if let m = v["autonomy_mode"] as? String { autonomyMode = m }
                if let rows = v["approval_policies"] as? [[String: Any]] { approvalPolicies = rows.map(ApprovalPolicyItem.init) }
            }
            refreshState()
        }
    }
    func setApprovalPolicy(tool: String, action: String, allow: Bool) {
        Task {
            if let v = await api("POST", "/api/approvals/policy", body: ["tool": tool, "action": action, "allow": allow]) as? [String: Any] {
                if let rows = v["approval_policies"] as? [[String: Any]] { approvalPolicies = rows.map(ApprovalPolicyItem.init) }
            }
            refreshState()
        }
    }
    func overrideRule(_ id: Int) {
        Task {
            if let r = await api("POST", "/api/rules/\(id)/override", body: [:]) as? [String: Any] {
                let ov = (r["overrides"] as? NSNumber)?.intValue, noisy = (r["noisy"] as? Bool) ?? ((r["noisy"] as? NSNumber).map { $0.intValue != 0 })
                if let i = rules.firstIndex(where: { $0.id == id }) {
                    if let ov { rules[i].overrides = ov }; if let noisy { rules[i].noisy = noisy }
                }
                if noisy == false, let ov { flash("Flagged rule (\(ov) override\(ov == 1 ? "" : "s"))") }
            }
            refreshState()
        }
    }
    func dismissAuditPlan() { auditPlan = nil }
    func toggleAuditStep(_ id: String) {
        guard var plan = auditPlan, let i = plan.steps.firstIndex(where: { $0.id == id }) else { return }
        plan.steps[i].enabled.toggle(); auditPlan = plan
    }
    func loadAuditPlan() {
        guard inFolder, !loadingAuditPlan else { return }
        loadingAuditPlan = true
        let cwd = activeCwd, proj = selectedProject, bin = Self.hiveBin, pe = loginPath, me = self
        Task {
            defer { me.loadingAuditPlan = false }
            if FileManager.default.fileExists(atPath: cwd) {
                let raw = await Task.detached { Self.runSync(bin, ["audit", cwd], cwd: cwd, pathEnv: pe) }.value
                if raw.0, let obj = try? JSONSerialization.jsonObject(with: Data(raw.1.utf8)) as? [String: Any] {
                    me.auditPlan = CodebaseAuditPlan.parse(obj); return
                }
            }
            if let obj = await me.api("POST", "/api/audit/plan", body: ["folder": cwd, "project": proj], timeout: 30) as? [String: Any] {
                me.auditPlan = CodebaseAuditPlan.parse(obj)
            } else {
                me.flash("Couldn’t scan this folder for an audit plan.")
            }
        }
    }
    func startCodebaseAudit() {
        guard let plan = auditPlan else { return }
        guard plan.steps.contains(where: \.enabled) else { flash("Select at least one audit step."); return }
        let prompt = "Audit codebase: \(plan.name)", payload = plan.payload
        auditPlan = nil
        Task { _ = await send(prompt, files: [], auditPlan: payload) }
    }
    func startPersonalAudit(exclude: [String], focus: String, continuous: Bool = true, provider chosenProvider: String? = nil, model chosenModel: String? = nil, effort chosenEffort: String? = nil) {
        let p = (chosenProvider?.isEmpty == false ? chosenProvider : nil) ?? provider
        let m = chosenModel ?? (chosenProvider == nil ? activeModel : "")
        let e = chosenEffort ?? (chosenProvider == nil ? activeEffort : "")
        var body: [String: Any] = [
            "title": "Index My Life",
            "node": "mac",
            "personal_audit": ["exclude": exclude, "mode": "full", "focus": focus.trimmingCharacters(in: .whitespacesAndNewlines), "continuous": continuous],
        ]
        if !p.isEmpty { body["provider"] = p }
        if !m.isEmpty { body["model"] = m }
        if !e.isEmpty && e != "default" { body["effort"] = e }
        Task {
            guard let r = await api("POST", "/api/sessions", body: body, timeout: 30) as? [String: Any],
                  let tid = (r["id"] as? NSNumber)?.intValue, tid > 0 else { return }
            flash("Started Index My Life")
            open(task: tid)
            refreshState()
        }
    }
    func setIndexLifeContinuous(_ enabled: Bool) {
        Task { _ = await api("POST", "/api/index-life/config", body: ["enabled": enabled]); refreshState() }
    }
    func refreshMacPasswordStatus() {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        let saved = SecItemCopyMatching(q as CFDictionary, nil) == errSecSuccess
        if saved != macPasswordSaved { macPasswordSaved = saved }
    }
    func saveMacPassword(_ pw: String) -> Bool {
        let data = Data(pw.utf8)
        guard !data.isEmpty else { return false }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
        ]
        var st = SecItemUpdate(query as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if st == errSecItemNotFound {
            var add = query; add[kSecValueData as String] = data
            st = SecItemAdd(add as CFDictionary, nil)
        }
        refreshMacPasswordStatus()
        if st == errSecSuccess { flash("Saved Mac password in Keychain."); return true }
        flash("Couldn’t save Mac password (status \(st))."); return false
    }
    func deleteMacPassword() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
        ]
        _ = SecItemDelete(query as CFDictionary)
        refreshMacPasswordStatus(); flash("Removed Mac password from Keychain.")
    }
    func addCredential(site: String, username: String, password: String) async -> Bool {
        guard await api("POST", "/api/credentials", body: ["site": site, "username": username, "password": password]) != nil else { return false }
        flash("Saved login for \(site)")
        if let c = await api("GET", "/api/credentials") as? [String: Any], let rows = c["credentials"] as? [[String: Any]] {
            credentials = rows.map(SavedCredential.init)
        }
        return true
    }
    func removeCredential(_ cred: SavedCredential) {
        Task {
            guard await api("DELETE", "/api/credentials", body: ["site": cred.site, "username": cred.username]) != nil else { return }
            credentials.removeAll { $0.id == cred.id }
            flash("Removed saved login for \(cred.site)")
        }
    }
    func updateTaskConfig(provider: String? = nil, model: String? = nil, effort: String? = nil, resume: Bool = false) {
        guard let tid = selectedChat, tid > 0 else { return }
        var body: [String: Any] = [:]
        if let provider, !provider.isEmpty { body["provider"] = provider }
        if let model { body["model"] = model }
        if let effort { body["effort"] = effort }
        if resume { body["resume"] = true }
        guard !body.isEmpty else { return }
        Task {
            guard let res = await api("POST", "/api/tasks/\(tid)/config", body: body, timeout: 15, idempotent: true) as? [String: Any] else {
                if !lastFailure.isEmpty { flash("Couldn’t update model/effort: \(lastFailure)") }
                return
            }
            let resumed = res["resumed"] as? Bool ?? false
            if let idx = tasks.firstIndex(where: { $0.id == tid }) {
                if let p = res["provider"] as? String, !p.isEmpty { tasks[idx].provider = p; tasks[idx].agentKind = p }
                if let m = res["model"] as? String { tasks[idx].agentModel = m }
                if let e = res["effort"] as? String { tasks[idx].agentEffort = e }
                if resumed { tasks[idx].status = "working"; tasks[idx].why = ""; tasks[idx].need = ""; flash("Switched — resuming now") }
                else if tasks[idx].status == "working" { flash("Updated — applies on next turn") }
            }
            refreshState(); if resumed { refreshChat() }
        }
    }
    nonisolated static func resolveLocalSubagent(_ sub: SubagentItem, parentAgent: String, home: String = NSHomeDirectory()) -> (kind: String, id: String, prompt: String) {
        let parts = parentAgent.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
        let rawK = parts.first?.lowercased() ?? "", pSid = parts.count > 1 ? parts[1] : ""
        let kind = rawK == "agy" ? "antigravity" : (["antigravity", "claude", "codex"].contains(rawK) ? rawK : "antigravity")
        let norm: (String) -> String = { String($0.split(whereSeparator: \.isWhitespace).joined(separator: " ").prefix(64)) }
        let unq: (Any?) -> String = { v in let r = (v as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines); return (r.hasPrefix("\"") ? (try? JSONDecoder().decode(String.self, from: Data(r.utf8))) : nil) ?? r }
        var bestId = sub.id, bestPrompt = sub.prompt
        guard kind == "antigravity", !pSid.isEmpty, !pSid.contains("/"), !pSid.contains("..") else { return (kind, bestId, bestPrompt) }
        let np = norm(sub.prompt)
        for root in ["/.gemini/antigravity/brain/", "/.gemini/antigravity-cli/brain/"] {
            let logs = home + root + pSid + "/.system_generated/logs/"
            let path = FileManager.default.fileExists(atPath: logs + "transcript_full.jsonl") ? logs + "transcript_full.jsonl" : logs + "transcript.jsonl"
            guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)) else { continue }
            var pending: [(String, String)] = [], found: [(cid: String, role: String, prompt: String)] = []
            for line in String(decoding: data, as: UTF8.self).split(separator: "\n") {
                if line.contains("invoke_subagent"), let v = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any], (v["type"] as? String) == "PLANNER_RESPONSE" {
                    pending = ((v["tool_calls"] as? [[String: Any]]) ?? []).filter { ($0["name"] as? String) == "invoke_subagent" }.map { let a = ($0["args"] as? [String: Any]) ?? [:]; return (unq(a["Role"] ?? a["role"] ?? a["TypeName"]), unq(a["Prompt"] ?? a["prompt"])) }
                } else if line.contains("Created the following subagent:"), let v = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any],
                          let after = (v["content"] as? String)?.components(separatedBy: "Created the following subagent:").dropFirst().first,
                          let si = after.firstIndex(of: "{"), let ei = after[si...].firstIndex(of: "}"),
                          let o = (try? JSONSerialization.jsonObject(with: Data(String(after[si...ei]).utf8))) as? [String: Any],
                          let cid = (o["conversationId"] as? String) ?? (o["conversation_id"] as? String), !cid.isEmpty {
                    let m = pending.isEmpty ? ("", "") : pending.removeFirst(); found.append((cid, m.0, m.1))
                }
            }
            if let hit = found.first(where: { $0.cid == sub.id }) ?? (np.count >= 16 ? found.first(where: { norm($0.prompt) == np }) : nil) ?? (!sub.name.isEmpty ? { let ms = found.filter { $0.role == sub.name }; return ms.count == 1 ? ms[0] : nil }() : nil) {
                bestId = hit.cid; if hit.prompt.count > bestPrompt.count { bestPrompt = hit.prompt }; break
            }
        }
        return (kind, bestId, bestPrompt)
    }
    nonisolated static func mergeSubagentLog(local: [[String: Any]], server: [[String: Any]], sub: SubagentItem, extraPrompt: String = "") -> [[String: Any]] {
        var rows = (local.count > server.count || (!local.isEmpty && server.count <= 2)) ? local : server
        let prompt = extraPrompt.count > sub.prompt.count ? extraPrompt : sub.prompt
        if !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if let i = rows.firstIndex(where: { ($0["who"] as? String) == "owner" }) { if let cur = rows[i]["text"] as? String, prompt.count > cur.count { rows[i]["text"] = prompt } }
            else { rows.insert(["id": 0, "who": "owner", "text": prompt], at: 0) }
        }
        if !rows.contains(where: { ["agent", "worker"].contains(($0["who"] as? String) ?? "") }) && !sub.summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { rows.append(["id": (rows.last?["id"] as? Int ?? rows.count) + 1, "who": "agent", "text": sub.summary]) }
        return rows
    }
    private func fetchLocalSubagent(_ sub: SubagentItem, tid: Int) async -> (String, [[String: Any]]) {
        let sib = task.flatMap { cur in cur.agentName.contains(":") ? cur : (cur.agentId > 0 ? tasks.first(where: { $0.agentId == cur.agentId && $0.agentName.contains(":") }) : nil) }
        let pAgent = (sib?.agentName.contains(":") == true ? sib?.agentName : nil) ?? "\((task?.agentKind.isEmpty == false ? task?.agentKind : task?.provider) ?? ""):"
        let bin = Self.hiveBin
        return await Task.detached(priority: .userInitiated) { () -> (String, [[String: Any]]) in
            let r = Self.resolveLocalSubagent(sub, parentAgent: pAgent)
            guard !r.id.isEmpty, !r.id.hasPrefix("sub-"), !r.id.hasPrefix("toolu_"), !r.id.hasPrefix("call_") else { return (r.prompt, []) }
            let obj = (try? JSONSerialization.jsonObject(with: Data(Self.runSync(bin, ["transcript", "\(r.kind):\(r.id)", "0", "\(tid)", "0"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: false).1.utf8))) as? [String: Any]
            return (r.prompt, (obj?["found"] as? Bool == true ? obj?["rows"] as? [[String: Any]] : nil) ?? [])
        }.value
    }
    func openSubagentHistory(_ sub: SubagentItem) {
        if sub.kind == "child_task" && sub.taskId > 0 { open(task: sub.taskId); return }
        guard let tid = selectedChat, tid > 0 else { return }
        let live = subagents.first(where: { $0.id == sub.id }) ?? sub
        inspectedSubagent = live; subagentLog = []; loadingSubagent = true
        Task {
            defer { if inspectedSubagent?.id == live.id { loadingSubagent = false } }
            let local = await fetchLocalSubagent(live, tid: tid)
            if inspectedSubagent?.id == live.id && !local.1.isEmpty {
                subagentLog = Self.entries(Self.mergeSubagentLog(local: local.1, server: [], sub: live, extraPrompt: local.0), inTask: true)
                loadingSubagent = false
            }
            let enc = live.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? live.id
            let resp = (await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30)) as? [String: Any]
            let srvPrompt = (resp?["subagent"] as? [String: Any])?["prompt"] as? String ?? ""
            let merged = Self.entries(Self.mergeSubagentLog(local: local.1, server: resp?["log"] as? [[String: Any]] ?? [], sub: live, extraPrompt: local.0.count >= srvPrompt.count ? local.0 : srvPrompt), inTask: true)
            if inspectedSubagent?.id == live.id && merged != subagentLog { subagentLog = merged }
        }
    }
    func refreshInspectedSubagent() {
        guard let sub = inspectedSubagent, sub.kind != "child_task", let tid = selectedChat, tid > 0 else { return }
        let live = subagents.first(where: { $0.id == sub.id }) ?? sub
        if live != sub { inspectedSubagent = live }
        Task {
            let local = await fetchLocalSubagent(live, tid: tid)
            let enc = live.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? live.id
            let resp = (await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30)) as? [String: Any]
            let srvPrompt = (resp?["subagent"] as? [String: Any])?["prompt"] as? String ?? ""
            let next = Self.entries(Self.mergeSubagentLog(local: local.1, server: resp?["log"] as? [[String: Any]] ?? [], sub: live, extraPrompt: local.0.count >= srvPrompt.count ? local.0 : srvPrompt), inTask: true)
            if inspectedSubagent?.id == live.id && next != subagentLog { subagentLog = next }
        }
    }
    func settleTask(_ id: Int) { Task { _ = await api("POST", "/api/tasks/\(id)/end", body: ["done": true, "manual": true, "outcome": "Closed from Board"]); refreshState() } }
    func setTaskReviewed(_ t: TaskItem, reviewed: Bool, silent: Bool = false) {
        if reviewed && t.status == "working" { return }
        let prevVal = t.reviewedAt, wall = Int64(Date().timeIntervalSince1970 * 1000)
        if reviewed {
            let srvBase = max(t.updated, now), nextVal: Int64 = srvBase > 0 ? srvBase : max(wall, 1)
            optimisticUnreadAt.removeValue(forKey: t.id); optimisticReadAt[t.id] = (nextVal, wall)
            if let idx = tasks.firstIndex(where: { $0.id == t.id }) { tasks[idx].reviewedAt = nextVal; tasks[idx].checkedAt = max(tasks[idx].checkedAt, nextVal); tasks[idx].unreadUpdates = 0 }
        } else { recordOptimisticUnread(t.id, nowMs: wall) }
        Task {
            let r = await api("POST", "/api/tasks/\(t.id)/review", body: ["reviewed": reviewed], timeout: 10, idempotent: true, silent: silent) as? [String: Any]
            if r?["ok"] as? Bool == true {
                if reviewed, let rv = (r?["reviewed_at"] as? NSNumber)?.int64Value, rv > 0, optimisticReadAt[t.id]?.at == wall { optimisticReadAt[t.id] = (max(optimisticReadAt[t.id]?.ts ?? 0, rv), wall) }
            } else {
                let stale = reviewed ? (optimisticReadAt[t.id]?.at != wall) : (optimisticUnreadAt[t.id] != wall)
                if !stale {
                    if reviewed { optimisticReadAt.removeValue(forKey: t.id) } else { optimisticUnreadAt.removeValue(forKey: t.id) }
                    if let idx = tasks.firstIndex(where: { $0.id == t.id }) { tasks[idx].reviewedAt = prevVal }
                }
                if !silent { flash(reviewed ? "Couldn’t mark read" : "Couldn’t mark unread") }
            }
            refreshState()
        }
    }
    func refreshLocalAgyAuth() {
        let pe = loginPath, me = self
        Task.detached(priority: .utility) {
            let ok = Self.findCli("agy", pathEnv: pe).map { Self.runSync($0, ["login", "--status"], cwd: NSHomeDirectory(), pathEnv: pe).0 } ?? true
            await MainActor.run { if me.localAgySignedIn != ok { me.localAgySignedIn = ok } }
        }
    }
    func signInLocalAgyCli() {
        guard !signingInLocalAgy else { return }
        let pe = loginPath, me = self
        guard let agy = Self.findCli("agy", pathEnv: pe) else { flash("Antigravity CLI wasn’t found on this Mac."); return }
        signingInLocalAgy = true; statusNote = "Opening Antigravity sign-in in your browser…"
        Task.detached(priority: .userInitiated) {
            let p = Process(); p.executableURL = URL(fileURLWithPath: agy); p.arguments = ["login"]; p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
            p.environment = ProcessInfo.processInfo.environment.merging(["PATH": pe]) { _, v in v }
            p.standardInput = FileHandle.nullDevice; p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
            guard (try? p.run()) != nil else {
                await MainActor.run { me.signingInLocalAgy = false; me.statusNote = ""; me.flash("Couldn’t launch Antigravity sign-in.") }; return
            }
            var ok = false
            for _ in 0..<100 {
                try? await Task.sleep(for: .milliseconds(1200))
                ok = Self.runSync(agy, ["login", "--status"], cwd: NSHomeDirectory(), pathEnv: pe).0
                if ok || !p.isRunning { break }
            }
            if p.isRunning { p.terminate() }
            let signedIn = ok
            await MainActor.run {
                me.signingInLocalAgy = false; me.localAgySignedIn = signedIn; me.statusNote = ""
                if signedIn { me.flash("Antigravity signed in — delivering queued messages…"); me.retryExternalWakes() }
                else { me.flash("Antigravity sign-in didn’t finish yet. Try again when ready.") }
            }
        }
    }
    func retryExternalWakes() {
        guard !retryingExternalWakes else { return }
        retryingExternalWakes = true; statusNote = "Delivering queued messages…"
        Task {
            defer { retryingExternalWakes = false }
            refreshLocalAgyAuth()
            let r = await api("POST", "/api/external/retry-wakes", body: [:], timeout: 30) as? [String: Any]
            statusNote = ""
            let woken = (r?["woken"] as? NSNumber)?.intValue ?? 0, pending = (r?["pending"] as? NSNumber)?.intValue ?? 0
            flash(woken > 0 ? "Delivered to \(woken) session\(woken == 1 ? "" : "s")." : (pending > 0 ? (!localAgySignedIn ? "Sign in to Antigravity first." : "Couldn’t deliver yet — check Mac connection.") : "No queued messages left."))
            refreshState(); refreshChat()
        }
    }
    func pauseTask(_ id: Int) {
        if let local, local.task.id == id { if let p = local.process, p.isRunning { p.terminate() }; local.task.status = "idle"; flash("Paused."); return }
        guard id > 0 else { return }
        Task { if await api("POST", "/api/tasks/\(id)/pause", body: [:]) != nil { flash("Paused.") }; refreshState(); refreshChat() }
    }
    func resumeTask(_ id: Int) {
        guard id > 0 else { return }
        Task { if await api("POST", "/api/tasks/\(id)/resume", body: [:]) != nil { flash("Resumed.") }; refreshState(); refreshChat() }
    }
    func retireTask(_ id: Int, title: String = "", confirm: Bool = true) {
        if confirm {
            pendingRetire = (id, title.isEmpty ? "this session" : title)
            return
        }
        pendingRetire = nil
        if let local, local.task.id == id { local.task.status = "dropped"; if let p = local.process, p.isRunning { p.terminate() }; openHive(); flash("Retired."); return }
        guard id > 0 else { return }
        let targetAid = tasks.first(where: { $0.id == id })?.agentId ?? 0
        let inCurrentSession = selectedChat == id || loadedTask?.id == id || (targetAid > 0 && (task?.agentId == targetAid || loadedTask?.agentId == targetAid))
        tasks.removeAll { $0.id == id || (targetAid > 0 && $0.agentId == targetAid) }
        if inCurrentSession { loadedTask = nil; openHive() }
        Task { _ = await api("POST", "/api/tasks/\(id)/drop"); flash("Retired."); refreshState() }
    }
    func promptRenameTask(_ t: TaskItem) { guard t.id > 0 else { return }; renameDraft = t.displayTitle; pendingRename = t }
    func commitRenameTask() {
        guard let t = pendingRename else { return }; let next = renameDraft.trimmingCharacters(in: .whitespacesAndNewlines); pendingRename = nil
        guard !next.isEmpty, next != t.displayTitle else { return }
        for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) { tasks[i].sessionTitle = next; if tasks[i].id == t.id { tasks[i].title = next } }
        if loadedTask?.id == t.id { loadedTask?.title = next; loadedTask?.sessionTitle = next }
        Task { let r = await api("POST", "/api/tasks/\(t.id)/rename", body: ["title": next]) as? [String: Any]; flash(r?["ok"] as? Bool == true ? "Renamed session" : "Couldn’t rename session"); refreshState() }
    }
    func rebindSessionFolder(_ t: TaskItem) {
        guard t.id > 0 else { return }
        let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; p.prompt = "Set Folder"
        guard p.runModal() == .OK, let url = p.url else { return }
        let slug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        Task {
            let r = await api("POST", "/api/tasks/\(t.id)/workspace", body: ["path": url.path, "node": "mac"]) as? [String: Any]
            let next = (r?["project"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? slug
            if r?["ok"] as? Bool == true { for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) { tasks[i].project = next }; if loadedTask?.id == t.id { loadedTask?.project = next }; flash("Updated folder to \(url.lastPathComponent)") }
            else { flash("Couldn’t update session folder") }; refreshState()
        }
    }
    func loadPairTicket(rotate: Bool = false) {
        Task {
            if let r = await api(rotate ? "POST" : "GET", "/api/pair/ticket", body: rotate ? [:] : nil) as? [String: Any],
               let t = r["ticket"] as? String {
                pairTicket = t
                if rotate { flash("Generated a new pairing code.") }
            }
        }
    }
    func copyPairTicket() {
        guard !pairTicket.isEmpty else { return }
        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(pairTicket, forType: .string)
        flash("Copied pairing link to clipboard.")
    }
    func loadChangelog() { Task { if let r = await api("GET", "/api/changelog") as? [String: Any] { showBuild("What’s in this build", r) } } }
    private func showBuild(_ note: String, _ r: [String: Any]) { buildNote = note; buildChanges = r["changes"] as? [String] ?? [] }

    func openApp(_ slug: String) {
        activeAppSlug = slug
        if page != .apps { show(.apps) }
    }
    func openAppInBrowser(_ slug: String) { if let n = node, let url = URL(string: "\(n.base)/app/\(slug)?key=\(n.token)") { NSWorkspace.shared.open(url) } }
    func exportApp(_ slug: String) {
        Task {
            guard let data = await apiData("GET", "/api/apps/\(slug)/export") else { return }
            let panel = NSSavePanel(); panel.nameFieldStringValue = "\(slug).hive-addon.json"
            guard panel.runModal() == .OK, let url = panel.url else { return }
            do { try data.write(to: url); flash("Exported \(url.lastPathComponent)") } catch { flash(error.localizedDescription) }
        }
    }
    func importApp() {
        let panel = NSOpenPanel(); panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let data = try? Data(contentsOf: url), let addon = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { flash("That file isn’t a Hive add-on."); return }
        Task { if await api("POST", "/api/apps/import", body: addon) != nil { flash("Added \(url.lastPathComponent)") }; refreshState() }
    }
    // The community Marketplace, best match and most votes first. A slower answer to an older search never replaces a newer one.
    func searchMarket(_ query: String) {
        marketQuery = query
        Task {
            let r = await api("GET", "/api/addons/marketplace?q=\(query.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")") as? [String: Any]
            if query == marketQuery { market = (r?["addons"] as? [[String: Any]] ?? []).map(AppItem.init) }
        }
    }
    func installAddon(_ slug: String) { Task { if await api("POST", "/api/addons/install", body: ["slug": slug], timeout: 60) != nil { flash("Installed") }; refreshState() } }
    // Opens a session whose live view is the interface itself: point at any part of it (⌖) and say what to change.
    func tweakApp(_ slug: String) {
        Task { if let r = await api("POST", "/api/apps/\(slug)/tweak", body: [:]) as? [String: Any], let id = r["id"] as? Int { refreshState(); open(task: id) } }
    }
    // What the person did inside a task's live view goes to that task's agent. A link opens here, and so does a
    // file or folder this Mac has (shown in Finder, never launched); any other target is the agent's to open.
    func viewMessage(_ task: Int, _ type: String, _ body: [String: Any], coachReceipt: ((Bool, Bool) -> Void)? = nil) {
        if type == "draft", let key = body["key"] as? String {
            saveDraft(key, body["text"] as? String ?? "")
            return
        }
        if type == "openNative", let target = body["target"] as? String {
            openHiveTarget(target)
            return
        }
        if type == "applySetting", let key = body["key"] as? String {
            let val: String = {
                if let b = body["value"] as? Bool { return b ? "true" : "false" }
                if let n = body["value"] as? NSNumber { return n.stringValue }
                return body["value"] as? String ?? ""
            }()
            let extraStr: String = {
                if let e = body["extra"] as? [String: Any], let s = safeJSONString(e) { return s }
                return ""
            }()
            applyTaskSetting(key: key, value: val, extraJson: extraStr, taskId: task)
            return
        }
        if task == -2 {
            let tid = (body["task_id"] as? NSNumber)?.intValue ?? selectedChat ?? 0
            guard tid > 0, type == "action" else { return }
            Task {
                if let r = await api("POST", "/api/tasks/\(tid)/catchup/action", body: body, timeout: 30) as? [String: Any] {
                    if r["close"] as? Bool == true { show(.agents) }
                    else if let nid = (r["next_task_id"] as? NSNumber)?.intValue, nid > 0, nid != tid { open(task: nid) }
                }
                refreshState()
            }
            return
        }
        if task == -1 || task == 0 {
            if task == 0, body["kind"] as? String == "open_task", let tid = (body["task_id"] as? NSNumber)?.intValue, tid > 0 {
                open(task: tid); refreshState(); return
            }
            if task == 0, body["kind"] as? String == "coach_open_logs" {
                coachTab = .activity; markCoachReplySeen(); return
            }
            if task == 0, body["kind"] as? String == "coach_focus_composer" {
                let rawText = body["text"] as? String ?? ""
                let isQuote = (body["quote"] as? Bool == true) || ((body["quote"] as? NSNumber)?.boolValue == true) || rawText.contains(ChatTextView.quoteStart)
                if isQuote {
                    let raw = (body["quote_text"] as? String ?? rawText).replacingOccurrences(of: String(ChatTextView.quoteStart), with: "").replacingOccurrences(of: String(ChatTextView.quoteEnd), with: "")
                        .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
                    if !raw.isEmpty { coachComposerFocusToken += 1; coachPendingQuote = (id: coachComposerFocusToken, text: raw); return }
                }
                let prefix = rawText.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
                if !prefix.isEmpty && !input.contains(prefix) {
                    let cur = input.trimmingCharacters(in: .whitespacesAndNewlines)
                    input = cur.isEmpty ? prefix : "\(cur) \(prefix)"
                }
                coachComposerFocusToken += 1; return
            }
            let ep = task == -1 ? "/api/knowledge/action" : "/api/life/action"
            if task == 0 {
                if let st = body["state"] as? [String: Any], let t = st["tab"] as? String, !t.isEmpty { lifeViewTab = t }
                else if type == "state", let t = body["tab"] as? String, !t.isEmpty { lifeViewTab = t; return }
            } else if task == -1, type == "state" {
                if let t = body["tab"] as? String, !t.isEmpty { kbViewTab = t }
                return
            } else if type == "state" { return }
            let silent = body["silent"] as? Bool == true
            Task {
                let result = await api("POST", ep, body: body, timeout: 60) as? [String: Any]
                if task == 0, body["receipt"] is String {
                    coachReceipt?(result?["ok"] as? Bool == true, result?["queued"] as? Bool == true)
                }
                if let r = result, let tid = (r["task_id"] as? NSNumber)?.intValue, tid > 0 {
                    open(task: tid); refreshState()
                } else { if !silent { lifeViewRev += 1 }; refreshState() }
            }
            return
        }
        if task == -3, let slug = activeAppSlug, !slug.isEmpty {
            let ep = "/api/apps/\(slug)/\(type == "state" ? "state" : "action")"
            Task {
                if let r = await api("POST", ep, body: body, timeout: 30) as? [String: Any],
                   type != "state", let tid = (r["id"] as? NSNumber)?.intValue, tid > 0 {
                    activeAppSlug = nil; open(task: tid); refreshState()
                } else if type != "state" {
                    refreshState()
                }
            }
            return
        }
        if type == "state", task > 0 {
            queuePendingViewState(taskId: task, patch: body)
            Task { await flushPendingViewState(taskId: task) }
            return
        }
        Task { _ = await api("POST", "/api/tasks/\(task)/\(type == "state" ? "state" : "action")", body: body) }
    }
    func deleteApp(_ slug: String) { apps.removeAll { $0.slug == slug }; Task { _ = await api("DELETE", "/api/apps/\(slug)"); refreshState() } }
    func enableSafariExtension() {
        Task {
            if let appex = Bundle.main.builtInPlugInsURL?.appendingPathComponent("Safari.appex").path, FileManager.default.fileExists(atPath: appex) {
                _ = await Task.detached { Self.runSync("/usr/bin/pluginkit", ["-a", appex], cwd: NSHomeDirectory(), pathEnv: "") }.value
            }
            do { try await SFSafariApplication.showPreferencesForExtension(withIdentifier: "app.hive.mac.safari") }
            catch { flash("Open Safari → Settings → Extensions and turn on Hive.") }
        }
    }
    func getChromeExtension() {
        let dest = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/browser-extension")
        if let src = Bundle.main.resourceURL?.appendingPathComponent("browser-ext"), FileManager.default.fileExists(atPath: src.path) {
            try? FileManager.default.removeItem(at: dest)
            try? FileManager.default.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? FileManager.default.copyItem(at: src, to: dest)
            NSWorkspace.shared.activateFileViewerSelecting([dest])
            for app in ["Google Chrome", "Brave Browser", "Microsoft Edge"] {
                if NSWorkspace.shared.runningApplications.contains(where: { $0.localizedName == app }) {
                    let s = "tell application \"\(app)\" to open location \"chrome://extensions\""
                    Task.detached { _ = Self.runSync("/usr/bin/osascript", ["-e", s], cwd: NSHomeDirectory(), pathEnv: "") }
                    break
                }
            }
            flash("Extension folder revealed — click Load unpacked in Chrome (auto-connects).")
            return
        }
        if let url = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip") { NSWorkspace.shared.open(url) }
    }

    func openPrivacyPane(_ pane: String) {
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") { NSWorkspace.shared.open(u) }
    }
    func setDeveloperMode(_ on: Bool) {
        developerMode = on
        let p = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/developer.json")
        try? FileManager.default.createDirectory(at: p.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? Data("{\"enabled\":\(on ? "true" : "false")}".utf8).write(to: p, options: .atomic)
        Self.invalidateConfig("developer")
        Task { _ = await api("POST", "/api/dev-mode", body: ["enabled": on]); refreshState() }
        flash(on ? "Developer Mode ON — agents can control apps automatically (⌃⌥⎋ always reclaims control)." : "Developer Mode OFF.")
    }
    func runLocally() {
        guard !startingLocal else { return }
        startingLocal = true; statusNote = "Starting Hive on this Mac…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["local-start"], cwd: NSHomeDirectory(), pathEnv: "")
            Self.invalidateConfig("node"); Self.invalidateConfig("node-vm-backup"); Self.invalidateConfig("status")
            await MainActor.run {
                me.startingLocal = false; me.statusNote = ""
                if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110))) }
                me.refreshAll()
            }
        }
    }
    func dismissTcc() { tccDismissed = true; if appBuild != 0 { defaults.set(appBuild, forKey: "tcc.dismissed") } }
    func openPrivacySettings() { if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") { NSWorkspace.shared.open(url) } }

    func decide(_ a: ApprovalItem, action: String, comment: String, alwaysAllow: Bool = false, editedSubject: String = "", editedBody: String = "") async -> Bool {
        var body: [String: Any] = ["action": action, "decision": action, "approved": action == "approve", "comment": comment]
        if alwaysAllow && action == "approve" { body["always_allow"] = true }
        if !editedSubject.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { body["edited_subject"] = editedSubject }
        if !editedBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { body["edited_body"] = editedBody }
        guard let result = await api("POST", "/api/approvals/\(a.id)/decide", body: body) as? [String: Any] else { return false }
        if result["status"] as? String != "pending" { approvals.removeAll { $0.id == a.id } }
        refreshState()
        return true
    }
    // Bring forward what needs you: the exact browser tab when it's open, else the page in that app (or your browser), else the app.
    func jump(_ a: ApprovalItem) {
        let app = a.targetApp.trimmingCharacters(in: .whitespacesAndNewlines), page = a.targetUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        let script = Self.jumpScript(app: app, url: page)
        Task.detached {
            let (ran, out) = script.isEmpty ? (false, "") : Self.runSync("/usr/bin/osascript", ["-e", script], cwd: NSHomeDirectory(), pathEnv: "")
            if ran && out.trimmingCharacters(in: .whitespacesAndNewlines) == "ok" { return }
            await MainActor.run {
                let at = NSWorkspace.shared.runningApplications.first { $0.localizedName?.caseInsensitiveCompare(app) == .orderedSame }?.bundleURL
                let link = URL(string: page).flatMap { $0.scheme == nil ? nil : $0 }
                if let link, let at { NSWorkspace.shared.open([link], withApplicationAt: at, configuration: NSWorkspace.OpenConfiguration()) }
                else if let link { NSWorkspace.shared.open(link) }
                else if let at { NSWorkspace.shared.openApplication(at: at, configuration: NSWorkspace.OpenConfiguration()) }
            }
        }
    }
    // AppleScript that activates `app` and, in Safari or a Chromium browser, selects the tab showing the URL's site ("ok"), or "none".
    nonisolated static func jumpScript(app: String, url: String) -> String {
        guard !app.isEmpty else { return "" }
        let q = { (s: String) in "\"" + s.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\"" }
        let name = app.lowercased()
        var host = URL(string: url)?.host ?? url
        if host.hasPrefix("www.") { host = String(host.dropFirst(4)) }
        let pick = name.contains("safari") ? "set current tab of w to t" : ["chrome", "brave", "edge", "chromium", "vivaldi"].contains { name.contains($0) } ? "set active tab index of w to i" : ""
        if pick.isEmpty || host.isEmpty { return "tell application \(q(app)) to activate\nreturn \"ok\"" }
        return """
        tell application \(q(app))
            activate
            repeat with w in windows
                try
                    set i to 0
                    repeat with t in tabs of w
                        set i to i + 1
                        if (URL of t as text) contains \(q(host)) then
                            \(pick)
                            set index of w to 1
                            return "ok"
                        end if
                    end repeat
                end try
            end repeat
        end tell
        return "none"
        """
    }
}
extension IdeStore {
    var onHome: Bool { page == .agents }
    nonisolated static func isRemoteServer(_ s: String) -> Bool {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return !t.isEmpty && !t.hasPrefix("http://127.0.0.1:8790") && !t.hasPrefix("http://localhost:8790")
    }
    nonisolated static func shouldOfferRunLocally(nodeServer: String) -> Bool { !isRemoteServer(nodeServer) }
    nonisolated static func savedVmBackupServer(nodeServer: String, backupServer: String) -> String? {
        !isRemoteServer(nodeServer) && isRemoteServer(backupServer) ? backupServer.trimmingCharacters(in: .whitespacesAndNewlines) : nil
    }
    var configuredNodeServer: String { Self.config("node")["server"] as? String ?? "" }
    var isRemoteNode: Bool { Self.isRemoteServer(configuredNodeServer) }
    var savedVmBackup: String? { Self.savedVmBackupServer(nodeServer: configuredNodeServer, backupServer: Self.config("node-vm-backup")["server"] as? String ?? "") }
    nonisolated static func kickstartDaemonSync() {
        _ = runSync("/bin/launchctl", ["kickstart", "-k", "gui/\(getuid())/app.hive.daemon"], cwd: NSHomeDirectory(), pathEnv: "")
    }
    func retryConnection() {
        guard !reconnecting else { return }
        reconnecting = true; statusNote = "Reconnecting to Hive Server…"
        let remote = isRemoteNode, me = self
        Task.detached {
            if remote { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1200)) }
            Self.invalidateConfig("node"); Self.invalidateConfig("status")
            await MainActor.run { me.reconnecting = false; me.statusNote = ""; me.refreshAll() }
        }
    }
    func reconnectToCloudVM() {
        guard !reconnecting else { return }
        reconnecting = true; statusNote = "Reconnecting to Cloud VM…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["reconnect-vm"], cwd: NSHomeDirectory(), pathEnv: "")
            if ok { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1200)) }
            Self.invalidateConfig("node"); Self.invalidateConfig("node-vm-backup"); Self.invalidateConfig("status")
            await MainActor.run {
                me.reconnecting = false; me.statusNote = ""
                me.flash(ok ? "Reconnected to Cloud VM." : String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110)))
                me.refreshAll()
            }
        }
    }
    func recordLifePulse(_ event: String) {
        Task { _ = await api("POST", "/api/life/sync", body: ["kind": "life_pulse", "event": event, "at": Int64(Date().timeIntervalSince1970 * 1000)]) }
    }
    func saveVoiceSettings(runOn: String? = nil, autoPaste: Bool? = nil) async -> VoiceSettings {
        var body: [String: Any] = [:]
        if let runOn { body["run_on"] = runOn }
        if let autoPaste { body["auto_paste"] = autoPaste }
        if let status = await api("POST", "/api/voice/settings", body: body) as? [String: Any] {
            voiceSettings = VoiceSettings(status)
        }
        return voiceSettings
    }
    func syncAppleCalendarOverlay() {
        let evOk = EKEventStore.authorizationStatus(for: .event) == .fullAccess
        let remOk = EKEventStore.authorizationStatus(for: .reminder) == .fullAccess
        guard evOk || remOk else { return }
        guard Date().timeIntervalSince(lastCalendarSync) > 300 else { return }
        lastCalendarSync = Date()
        Task.detached(priority: .utility) {
            let store = EKEventStore(), iso = ISO8601DateFormatter(), now = Date()
            var events: [[String: Any]] = [], reminders: [[String: Any]] = []
            if evOk {
                let end = now.addingTimeInterval(7 * 86400)
                events = store.events(matching: store.predicateForEvents(withStart: now, end: end, calendars: nil)).prefix(60).map {
                    ["title": $0.title ?? "", "start": iso.string(from: $0.startDate), "end": iso.string(from: $0.endDate), "calendar": $0.calendar.title, "all_day": $0.isAllDay]
                }
            }
            if remOk {
                let raw: [EKReminder] = await withCheckedContinuation { cont in
                    store.fetchReminders(matching: store.predicateForReminders(in: nil)) { cont.resume(returning: ($0 ?? []).filter { !$0.isCompleted }) }
                }
                reminders = raw.prefix(40).map { r in
                    let due = r.dueDateComponents.flatMap { Calendar.current.date(from: $0) }.map { iso.string(from: $0) } ?? ""
                    return ["title": r.title ?? "", "list": r.calendar.title, "due": due]
                }
            }
            let payload: [String: Any] = ["kind": "calendar_sync", "data": ["events": events, "reminders": reminders, "synced_at": Int64(Date().timeIntervalSince1970 * 1000)]]
            let jsonData = safeJSONData(payload)
            await MainActor.run {
                guard let jsonData, let body = try? JSONSerialization.jsonObject(with: jsonData) as? [String: Any] else { return }
                Task { _ = await IdeStore.shared.api("POST", "/api/life/sync", body: body) }
            }
        }
    }
    func setLifePlannerMode(_ mode: String) {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_config", "mode": mode]) as? [String: Any], let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
            flash("Life Coach: \(mode == "auto" ? "Auto-sync" : mode == "off" ? "Off" : "Propose").")
            refreshState()
        }
    }
    func undoLifePlan() {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_undo"], timeout: 60) as? [String: Any] {
                if let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
                let n = (r["deleted"] as? NSNumber)?.intValue ?? 0
                flash("Undid \(n) synced item\(n == 1 ? "" : "s") from Calendar & Reminders.")
            }
            refreshState()
        }
    }
    func dismissLifePlan(_ itemId: String = "") {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_dismiss", "item_id": itemId]) as? [String: Any], let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
            refreshState()
        }
    }
    // + New Agent: clean blank agent conversation (never dumps the global Orchestrator activity feed).
    func newAgent() { openSession(nil, direct: true) }
    func loadAutopilotStatus() async -> ([String: Any]?, [String: Any]?) {
        async let st = api("GET", "/api/autopilot/status", timeout: 10) as? [String: Any]
        async let lan = api("GET", "/api/lan/status", timeout: 5) as? [String: Any]
        return await (st, lan)
    }
    func saveAutopilotConfig(_ body: [String: Any]) async -> Bool {
        guard await api("POST", "/api/autopilot/config", body: body, timeout: 15) != nil else { return false }
        flash("Saved Autopilot configuration.")
        return true
    }
    func downloadAutopilotProfile(_ kind: String, filename: String, openAfter: Bool = false) {
        Task {
            guard let req = request("GET", "/api/autopilot/profile/\(kind)", timeout: 20),
                  let (data, resp) = try? await URLSession.shared.data(for: req),
                  (resp as? HTTPURLResponse)?.statusCode == 200 else {
                flash("Couldn’t download \(filename).")
                return
            }
            let dir = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first ?? URL(fileURLWithPath: NSTemporaryDirectory())
            let dst = dir.appendingPathComponent(filename)
            do {
                try data.write(to: dst, options: .atomic)
                if openAfter { NSWorkspace.shared.open(dst) } else { NSWorkspace.shared.activateFileViewerSelecting([dst]) }
                flash("Saved \(filename) to Downloads.")
            } catch { flash("Couldn’t save \(filename).") }
        }
    }
    func generateMacApp(name: String, summary: String, template: String) async -> (Bool, String) {
        let payload: [String: Any] = ["name": name, "summary": summary, "template": template, "launch": true]
        if let r = await api("POST", "/api/apps/generate-mac", body: payload, timeout: 90) as? [String: Any],
           r["ok"] as? Bool == true {
            let app = r["app"] as? [String: Any] ?? [:]
            let p = (app["app_path"] as? String) ?? "\(name).app"
            let santa = (r["santa_allowlisted"] as? Bool == true) ? " (Santa allowlisted)" : ""
            flash("Built & launched \(name).app")
            return (true, "Built & launched \(p)\(santa)")
        }
        let bin = Self.hiveBin
        let (ok, out) = await Task.detached {
            Self.runSync(bin, ["generate-app", "--name", name, "--summary", summary, "--template", template], cwd: NSHomeDirectory(), pathEnv: "")
        }.value
        if ok { flash("Built & launched \(name).app"); return (true, "Built & launched ~/Applications/\(name).app") }
        return (false, out.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Could not compile Mac app (check swiftc)." : out)
    }
    func transferWorkspaceToVm() {
        let folder = activeCwd
        guard vmConnected, !folder.isEmpty, FileManager.default.fileExists(atPath: folder) else { return }
        let bin = Self.hiveBin, me = self
        statusNote = "Transferring workspace to VM…"
        Task.detached {
            let (ok, out) = Self.runSync(bin, ["sync", folder], cwd: folder, pathEnv: "")
            let vmPath = out.split(separator: "(").last?.split(separator: ")").first.map(String.init) ?? ""
            await MainActor.run {
                me.statusNote = ""
                if ok {
                    me.transferredWorkspaces[folder] = vmPath.isEmpty ? folder : vmPath
                    me.flash("Transferred workspace to VM.")
                    me.refreshState()
                } else {
                    me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(90)))
                }
            }
        }
    }
    func summonSpecialist(_ sp: SpecialistItem) {
        if sp.taskId > 0 {
            open(task: sp.taskId)
            if sp.id > 0 { Task { _ = await api("POST", "/api/specialists/\(sp.id)/state", body: ["status": "active", "task_id": sp.taskId]); refreshState() } }
            return
        }
        Task {
            let prompt = sp.prompt.isEmpty ? (sp.description.isEmpty ? sp.title : sp.description) : sp.prompt
            guard let r = await api("POST", "/api/tasks", body: ["title": sp.title, "quote": prompt, "mode": "specialist"]) as? [String: Any],
                  let tid = (r["id"] as? NSNumber)?.intValue, tid > 0 else { flash("Could not summon \(sp.title)"); return }
            if sp.id > 0 { _ = await api("POST", "/api/specialists/\(sp.id)/state", body: ["status": "active", "task_id": tid]) }
            refreshState(); open(task: tid)
        }
    }
    func setSpecialistState(_ sp: SpecialistItem, status: String) {
        guard sp.id > 0 else { return }
        Task {
            if await api("POST", "/api/specialists/\(sp.id)/state", body: ["status": status]) != nil {
                flash(status == "archived" ? "Archived \(sp.title)" : (status == "dormant" ? "Marked \(sp.title) dormant" : "Activated \(sp.title)"))
                refreshState()
            }
        }
    }
}
