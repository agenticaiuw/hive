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
    nonisolated static let defaultWindow: TimeInterval = 2.0
    static var inFlight: Set<String> = [], recent: [String: TimeInterval] = [:]
    static func begin(_ fp: String, window: TimeInterval = defaultWindow) -> Bool {
        let now = ProcessInfo.processInfo.systemUptime
        recent = recent.filter { now - $0.value < max(window, defaultWindow) }
        if inFlight.contains(fp) || (window > 0 && recent[fp].map({ now - $0 < window }) == true) { return false }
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
    func isTaskOutcomeCached(_ id: Int) -> Bool {
        guard id > 0, let cur = taskOutcomes[id] else { return false }
        guard let item = allTasks.first(where: { $0.id == id }) ?? (loadedTask?.id == id ? loadedTask : nil) else { return cur.updated > 0 }
        let wantTs = max(item.updated, CalmRailModel.activeBackingSubagentItem(for: item, allTasks: allTasks, subagents: subagents, projects: projects)?.updated ?? 0)
        return max(cur.updated, cur.activeSubagent?.updated ?? 0) >= wantTs && max(cur.updated, cur.activeSubagent?.updated ?? 0) > 0
    }
    func prefetchTopTasks(from list: [TaskItem], limit: Int = 8) { prefetchTaskOutcomes(CalmRailModel.topPrefetchTaskIds(from: list, limit: limit)) }
    func prefetchTaskOutcomes(_ taskIds: [Int]) {
        let lookup = Dictionary(allTasks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        for id in taskIds where id > 0 && !isTaskOutcomeCached(id) && !loadingTaskOutcomes.contains(id) && !activeOutcomePrefetches.contains(id) && !outcomePrefetchQueue.contains(id) && (lookup[id] ?? (loadedTask?.id == id ? loadedTask : nil))?.outcomeComplete != true {
            outcomePrefetchQueue.append(id)
        }
        pumpOutcomePrefetchQueue()
    }
    private func pumpOutcomePrefetchQueue() {
        while activeOutcomePrefetches.count < 3, !outcomePrefetchQueue.isEmpty {
            let id = outcomePrefetchQueue.removeFirst()
            guard !isTaskOutcomeCached(id), !loadingTaskOutcomes.contains(id), !activeOutcomePrefetches.contains(id),
                  (allTasks.first(where: { $0.id == id }) ?? (loadedTask?.id == id ? loadedTask : nil))?.outcomeComplete != true else { continue }
            activeOutcomePrefetches.insert(id); fetchTaskOutcome(id, isPrefetch: true)
        }
    }
    func fetchTaskOutcome(_ id: Int, force: Bool = false, retryCount: Int = 0, isPrefetch: Bool = false) {
        guard id > 0 else { return }
        if !isPrefetch {
            explicitOutcomeRequests.insert(id); outcomePrefetchQueue.removeAll { $0 == id }
            prefetchTaskOutcomes(CalmRailModel.adjacentPrefetchTaskIds(around: id, allTasks: allTasks, projects: projects, loadedTask: loadedTask))
        }
        if !force, isTaskOutcomeCached(id) { if isPrefetch { activeOutcomePrefetches.remove(id); pumpOutcomePrefetchQueue() }; return }
        if loadingTaskOutcomes.contains(id) { return }
        loadingTaskOutcomes.insert(id); if !isPrefetch { taskOutcomeErrors.remove(id) }; let _ = retryCount
        Task {
            var fetchFailed = false
            defer {
                loadingTaskOutcomes.remove(id)
                let wasExplicit = explicitOutcomeRequests.remove(id) != nil, wasPrefetch = activeOutcomePrefetches.remove(id) != nil
                if fetchFailed && (!isPrefetch || wasExplicit) { taskOutcomeErrors.insert(id) }
                if wasPrefetch { pumpOutcomePrefetchQueue() }
            }
            guard let r = await api("GET", "/api/tasks/\(id)/outcome", timeout: 5, idempotent: true, silent: isPrefetch) as? [String: Any] else { fetchFailed = true; return }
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
                    id: (m["id"] as? NSNumber)?.intValue ?? 0, at: (m["at"] as? NSNumber)?.int64Value ?? 0,
                    who: m["who"] as? String ?? "tool", text: m["text"] as? String ?? "",
                    subagentName: m["subagent_name"] as? String ?? "", source: m["source"] as? String ?? "",
                    filePath: m["file_path"] as? String ?? m["path"] as? String ?? "",
                    diff: m["diff"] as? String ?? m["patch"] as? String ?? "",
                    added: (m["added"] as? NSNumber)?.intValue ?? 0, removed: (m["removed"] as? NSNumber)?.intValue ?? 0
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
                    for key in ["depends_on_ids", "blocked_by"] {
                        for el in (r[key] as? [Any]) ?? [] { if let n = (el as? Int) ?? (el as? NSNumber)?.intValue, n > 0, !ids.contains(n) { ids.append(n) } }
                    }
                    if let d0 = (r["depends_on"] as? NSNumber)?.intValue, d0 > 0, !ids.contains(d0) { ids.insert(d0, at: 0) }
                    return ids
                }(),
                dependsOnTitles: (r["depends_on_titles"] as? [String]) ?? [],
                followsUpId: (r["follows_up_id"] as? NSNumber)?.intValue ?? 0,
                threadRootId: (r["thread_root_id"] as? NSNumber)?.intValue ?? 0,
                threadChain: parseThread(r["thread_chain"] as? [[String: Any]] ?? []),
                followUps: parseThread(r["follow_ups"] as? [[String: Any]] ?? []),
                controls: controlRows, recalled: recalledRows,
                steps: stepRows, outcomeHistory: TaskOutcomeRevision.parseList(r["outcome_history"]),
                activeSubagent: (r["active_subagent"] as? [String: Any]).map(SubagentItem.init),
                activeMs: (r["active_ms"] as? NSNumber)?.int64Value ?? 0,
                timingPaused: (r["timing_paused"] as? Bool) ?? (((r["timing_paused"] as? NSNumber)?.intValue ?? 0) != 0)
            )
        }
    }
    func isFollowUpQueued(_ taskId: Int) -> Bool {
        let txt = activeDraftKey.hasPrefix("task:") ? draft(for: activeDraftKey) : input
        return Composer.extractFollowUpIds(txt).contains(taskId) || replyTargets.contains { $0.id == taskId }
    }
    func toggleFollowUp(task item: TaskItem) {
        let key = activeDraftKey
        let isTask = key.hasPrefix("task:")
        let cur = isTask ? draft(for: key) : input
        let token = ChatTextView.followUpToken(id: item.id, title: item.title)
        let next: String
        if cur.contains(token) {
            next = cur.replacingOccurrences(of: "\(token) ", with: "").replacingOccurrences(of: token, with: "").trimmingCharacters(in: .whitespaces)
        } else {
            let trimmed = cur.trimmingCharacters(in: .whitespaces)
            next = trimmed.isEmpty ? "\(token) " : "\(trimmed) \(token) "
            NotificationCenter.default.post(name: .init("hive.focusComposer"), object: nil)
        }
        if isTask { saveDraft(key, next); objectWillChange.send() } else { input = next }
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
    func openHiveTarget(_ target: String, projectSlug: String? = nil, baseDir: String? = nil) {
        if target == "hive://orchestrator" { openOrchestrator(); return }
        if target == "hive://apps" { show(.apps); return }
        if target == "hive://devices" || target == "hive://settings" || target.hasPrefix("hive://settings?") {
            if let q = target.split(separator: "?", maxSplits: 1).dropFirst().first,
               let tab = q.split(separator: "&").first(where: { $0.hasPrefix("tab=") }) {
                settingsTab = String(tab.dropFirst(4))
            }
            show(.devices); return
        }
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
                default: kbViewTab = t; kbViewRev += 1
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
        let trimmedTarget = target.trimmingCharacters(in: .whitespacesAndNewlines)
        let lowTarget = trimmedTarget.lowercased()
        let interactivePath: String? = {
            if lowTarget.hasPrefix("hive://app/") {
                let slug = String(trimmedTarget.dropFirst("hive://app/".count)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                return slug.isEmpty ? nil : "/app/\(slug)"
            }
            if lowTarget.hasPrefix("/app/") { return trimmedTarget }
            if lowTarget.hasPrefix("hive://task-view/") {
                let tid = String(trimmedTarget.dropFirst("hive://task-view/".count)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                return Int(tid).map { "/api/tasks/\($0)/view" }
            }
            if lowTarget.hasPrefix("/api/tasks/") && lowTarget.hasSuffix("/view") { return trimmedTarget }
            return nil
        }()
        if let ipath = interactivePath, let n = node, let srvURL = Self.serverFileURL(for: ipath, base: n.base, token: n.token) {
            _ = openBrowserTab(url: srvURL.absoluteString, projectSlug: projectSlug ?? "")
            NotificationCenter.default.post(name: FileMentionLinker.dismissOverlayNotification, object: nil)
            return
        }
        if FileViewerTarget.parse(target, baseDir: baseDir, projectSlug: projectSlug) != nil {
            FileViewerPanel.shared.open(target: target, baseDir: baseDir, projectSlug: projectSlug)
            return
        }
        if let n = node, let srvURL = Self.serverFileURL(for: target, base: n.base, token: n.token) { NSWorkspace.shared.open(srvURL); return }
    }
    nonisolated static func serverFileURL(for target: String, base: String, token: String) -> URL? {
        let t = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (t.hasPrefix("/api/") || t.hasPrefix("/app/")), !base.isEmpty else { return nil }
        let cleanBase = base.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let fragParts = t.split(separator: "#", maxSplits: 1)
        let noFrag = String(fragParts[0]), frag = fragParts.count > 1 ? "#\(fragParts[1])" : ""
        let parts = noFrag.split(separator: "?", maxSplits: 1)
        let encPath = String(parts[0]).contains("%") ? String(parts[0]) : (String(parts[0]).addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? String(parts[0]))
        let full = parts.count > 1 ? "\(encPath)?\(parts[1])" : encPath, sep = parts.count > 1 ? "&" : "?"
        let keyAllowed = CharacterSet.urlQueryAllowed.subtracting(CharacterSet(charactersIn: "&=+"))
        let encKey = token.addingPercentEncoding(withAllowedCharacters: keyAllowed) ?? token
        return URL(string: "\(cleanBase)\(full)\(token.isEmpty ? "" : "\(sep)key=\(encKey)")\(frag)")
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
        if t.hasPrefix("hive:///") {
            let raw = String(t.dropFirst("hive://".count))
            let noFrag = String(raw.split(separator: "#", maxSplits: 1).first ?? raw[...])
            return URL(fileURLWithPath: ((noFrag.removingPercentEncoding ?? noFrag) as NSString).expandingTildeInPath)
        }
        if t.hasPrefix("file://") {
            if let u = URL(string: t), u.isFileURL { return u }
            let raw = String(t.dropFirst("file://".count))
            let noFrag = String(raw.split(separator: "#", maxSplits: 1).first ?? raw[...])
            return URL(fileURLWithPath: ((noFrag.removingPercentEncoding ?? noFrag) as NSString).expandingTildeInPath)
        }
        if (t.hasPrefix("/") && !t.hasPrefix("/api/") && !t.hasPrefix("/app/")) || t.hasPrefix("~") {
            let noFrag = String(t.split(separator: "#", maxSplits: 1).first ?? t[...])
            return URL(fileURLWithPath: (noFrag as NSString).expandingTildeInPath)
        }
        return nil
    }
    func open(task id: Int, focusLogId: Int = 0) {
        self.focusLogId = focusLogId
        openSession(id, preferActivity: focusLogId > 0)
    }
    private func openSession(_ id: Int?, project: String = "", path: String = "", direct fresh: Bool = false, preferActivity: Bool = false) {
        let prevDraftKey = sessionDraftKey
        page = .chat; selectedChat = id; viewingOrchestrator = false
        selectedProject = local?.task.project ?? project; attachedPath = local?.folder ?? path
        runTarget = attachedPath.isEmpty ? "all" : "local"
        showTerm = false; termLog = ""; termInput = ""; auditPlan = nil
        resetRemoteChat(keepCached: id); direct = fresh || (id == nil && inFolder)
        let openTasks = id.flatMap { tid in sessions.first { $0.focus.id == tid || $0.tasks.contains { $0.id == tid } }?.tasks }.map(BoardSession.visiblePanelTasks) ?? []
        sessionTab = (fresh || inFolder || preferActivity) ? .activity : (!openTasks.isEmpty ? .tasks : .workspace)
        if sessionDraftKey != prevDraftKey {
            let canon = sessionDraftKey
            var resolved = draft(for: canon)
            if resolved.isEmpty, let tid = id {
                let legacyKey = "chat:\(tid)"
                if legacyKey != canon {
                    let legacyText = draft(for: legacyKey)
                    if !legacyText.isEmpty {
                        let canonTs = uiDraftTimestamps[canon] ?? 0
                        let legacyTs = uiDraftTimestamps[legacyKey] ?? 0
                        if canonTs <= legacyTs {
                            resolved = legacyText
                            saveDraft(canon, legacyText)
                        } else {
                            clearDraftAlias(legacyKey, ts: max(canonTs, Int64(Date().timeIntervalSince1970 * 1000)), syncRemote: true, persistImmediately: true)
                        }
                    }
                }
            }
            suppressingDraftSave = true; input = resolved; suppressingDraftSave = false
        }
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
        let prevKey = sessionDraftKey; searchResult = result
        if p != .chat { viewingOrchestrator = false }
        if p == .agents && (selectedChat != nil || direct || !attachedPath.isEmpty) { selectedChat = nil; direct = false; attachedPath = ""; runTarget = "all" }
        if p == .rules { settingsOverlay = .rules; page = .devices; if sessionDraftKey != prevKey { loadActiveDraft() }; refreshState(); return }
        page = p
        if sessionDraftKey != prevKey { loadActiveDraft() }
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

    func runTerminalCommand(cwd cwdOverride: String? = nil) {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; if cmd == "clear" { termLog = ""; return }
        termLog += "$ \(cmd)\n"
        let cwd = (cwdOverride?.isEmpty == false ? cwdOverride! : activeCwd), pe = loginPath, me = self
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
    nonisolated static func newSessionRequestBody(
        prompt: String,
        project: String,
        folder: String,
        provider: String,
        model: String,
        effort: String,
        mode: String,
        onMac: Bool,
        workspaceTransferred: Bool,
        clientMsgId: String,
        auditPlan: [String: Any]? = nil
    ) -> [String: Any] {
        var sb: [String: Any] = [
            "prompt": prompt,
            "folder": folder,
            "project": project,
            "provider": provider,
            "model": model,
            "effort": effort,
            "node": "mac",
            "edit_on_device": onMac,
            "workspace_transferred": workspaceTransferred,
            "nodes": onMac ? ["vm", "mac"] : ["vm"],
            "client_msg_id": clientMsgId,
        ]
        if mode == "plan" { sb["mode"] = "plan" }
        if let auditPlan { sb["audit_plan"] = auditPlan }
        return sb
    }
    func send(_ draft: String, files: [URL], auditPlan: [String: Any]? = nil, option: ClarifyOption? = nil, queue: Bool = false, clarifyTaskId: Int? = nil, followUpIds: [Int] = [], targetTaskId: Int? = nil, draftKeyOverride: String? = nil, projectOverride: String? = nil, folderOverride: String? = nil, forceNewSession: Bool = false, deduplicatedByUI: Bool = false) async -> Bool {
        lastApiFailureWasTransient = false
        let uiChat = forceNewSession ? nil : selectedChat, tid = forceNewSession ? nil : (targetTaskId ?? selectedChat), proj = projectOverride ?? selectedProject, cwd = activeCwd, folder = folderOverride ?? chatFolder, m = mode, eff = effort, prov = provider, mod = model, fresh = forceNewSession || (tid == nil && (direct || !folder.isEmpty))
        let draftKey = draftKeyOverride ?? (tid.map { self.draftKey(for: $0) } ?? (folder.isEmpty ? "chat:new" : "folder:\(folder)"))
        let clientMsgId = DurableOutboxStore.shared.activeClientMsgId(forDraftKey: draftKey) ?? UUID().uuidString
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var previewParts = trimmed.isEmpty ? [] : [trimmed]
        if let option { previewParts.insert(option.label, at: 0) }
        for url in files { previewParts.append("Attachment: \(url.path)") }
        let previewText = previewParts.joined(separator: "\n\n")
        guard !previewText.isEmpty else { return false }
        let sendFingerprint = "api:\(tid ?? -999)|\(proj)|\(folder)|\(queue)|\(option?.label ?? "")|\(previewText)"
        guard RecentSendDedup.begin(sendFingerprint, window: deduplicatedByUI ? 0 : 2.0) else { return false }
        if (!vmConnected || (!forceNewSession && local != nil)), !folder.isEmpty && FileManager.default.fileExists(atPath: folder),
           let exe = localExecutable((forceNewSession ? nil : local?.provider) ?? prov) {
            if forceNewSession { selectedChat = nil; selectedProject = proj }
            let localOk = runLocal(exe, previewText, folder: folder)
            RecentSendDedup.finish(sendFingerprint, ok: localOk)
            return localOk
        }
        if !forceNewSession && local != nil { RecentSendDedup.finish(sendFingerprint, ok: false); flash("Local CLI or folder unavailable."); return false }
        let transferredPath = transferredWorkspaces[folder], sessionFolder = transferredPath ?? folder, onMac = vmConnected && !folder.isEmpty && transferredPath == nil
        let rawProj = !proj.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? proj : (tid.flatMap { id in (tasks.first(where: { $0.id == id }) ?? loadedTask)?.project } ?? task?.project ?? "")
        let canonProj = CalmRailModel.canonicalProjectSlug(rawProj, projects: projects)
        let optProj = (CalmRailModel.isNamedProject(canonProj) && (CalmRailModel.projectHasFolder(canonProj, projects: projects) || !projects.contains { $0.slug.caseInsensitiveCompare(canonProj) == .orderedSame })) ? canonProj : ""
        let fuIdSnap = followUpIds.first ?? replyTargets.first?.id ?? 0
        let fuTitleSnap = (fuIdSnap > 0 ? (tasks.first(where: { $0.id == fuIdSnap })?.title ?? replyTargets.first?.title) : nil) ?? ""
        let optBody = option.map { trimmed.isEmpty ? $0.label : "\($0.label)\n\n\(trimmed)" } ?? trimmed
        let optMsg = (!replyTargets.isEmpty && !optBody.contains("Follow up on ")) ? "\(replyTargets.map { "> Follow up on “\($0.title)”" }.joined(separator: "\n"))\n\n\(optBody)" : optBody
        PromptTimelineStore.shared.appendOptimistic(clientMsgId: clientMsgId, projectSlug: optProj, taskId: tid ?? uiChat, text: optMsg, attachmentPaths: files.map(\.path), followUpTaskId: fuIdSnap, followUpTaskTitle: fuTitleSnap)
        let pid = nextPendingId; nextPendingId -= 1
        if !queue {
            pendingMessages.append(PendingMessage(id: pid, target: uiChat ?? tid, folder: folder, text: previewText, createdAt: Date()))
            if selectedChat == (uiChat ?? tid) && chatFolder == folder { ownerSendRevision &+= 1; applyLog(target: uiChat ?? tid, folder: folder) }
        }
        return await DurableOutboxStore.shared.queues.enqueue(scope: draftKey) { [self] in
            var parts = [trimmed]
            for url in files {
                guard let encoded = await Task.detached(priority: .userInitiated, operation: { () -> String? in
                    let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 25 * 1024 * 1024, let data = try? Data(contentsOf: url) else { return nil }
                    return data.base64EncodedString()
                }).value, let name = url.lastPathComponent.addingPercentEncoding(withAllowedCharacters: .alphanumerics),
                      let result = await api("POST", "/api/files?node=mac&name=\(name)", body: ["data": encoded], timeout: 60, idempotent: true) as? [String: Any],
                      let path = result["path"] as? String else {
                    PromptTimelineStore.shared.removeOptimistic(clientMsgId: clientMsgId); pendingMessages.removeAll { $0.id == pid }
                    if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                    RecentSendDedup.finish(sendFingerprint, ok: false)
                    flash("Couldn't attach \(url.lastPathComponent). Files must be readable and 25 MB or smaller."); return false
                }
                parts.append("Attachment: \(path)")
            }
            let text = parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
            guard !text.isEmpty || option != nil else {
                PromptTimelineStore.shared.removeOptimistic(clientMsgId: clientMsgId); pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                RecentSendDedup.finish(sendFingerprint, ok: false); return false
            }
            statusNote = ""; let reqEff = eff == "default" ? "" : eff; let ok: Any?; var wasQueued = false; var waitGuardGen = 0
            if let cid = (clarifyTaskId ?? tid), cid > 0, let option {
                waitGuardGen = markWaitingClearedOptimistically(taskIds: [cid])
                var cb: [String: Any] = ["option_index": option.index, "choice": option.label, "detail": option.detail, "note": text, "client_msg_id": clientMsgId]
                let ch = option.label.trimmingCharacters(in: .whitespacesAndNewlines), det = option.detail.trimmingCharacters(in: .whitespacesAndNewlines)
                var reply = det.isEmpty ? "Clarification selected: \(ch)" : "Clarification selected: \(ch) — \(det)"
                if !text.isEmpty && text.caseInsensitiveCompare(ch) != .orderedSame { reply += "\nAdditional owner note: \(text)" }
                if !queue, await tryDeliverToAntigravityDesktop(taskId: cid, text: reply, files: files) { cb["delivery"] = "desktop_ui" }
                ok = await api("POST", "/api/tasks/\(cid)/clarify", body: cb, timeout: 30, idempotent: true)
            } else if let tid {
                let fus = replyTargets, fuId = followUpIds.first ?? fus.first?.id ?? 0, prefix = fus.map { "> Follow up on “\($0.title)”" }.joined(separator: "\n")
                let msgText = (!fus.isEmpty && !text.contains("Follow up on ")) ? "\(prefix)\n\n\(text)" : text
                var mb: [String: Any] = ["text": msgText, "client_msg_id": clientMsgId]; if m == "plan" { mb["mode"] = "plan" }; if queue { mb["queue"] = true }
                if fuId > 0 { mb["follows_up_task_id"] = fuId }
                let clearIds = ([tid] + followUpIds + fus.map(\.id)).filter { id in tasks.first(where: { $0.id == id })?.status == "needs" || (loadedTask?.id == id && loadedTask?.status == "needs") }
                if !queue && !clearIds.isEmpty { waitGuardGen = markWaitingClearedOptimistically(taskIds: clearIds) }
                if !fus.isEmpty { clearFollowUp() }
                let deliverText = m == "plan" ? "[PLAN MODE: outline a plan and wait before editing]\n\(msgText)" : msgText
                if !queue, await tryDeliverToAntigravityDesktop(taskId: tid, text: deliverText, files: files) { mb["delivery"] = "desktop_ui" }
                ok = await api("POST", "/api/tasks/\(tid)/message", body: mb, timeout: 30, idempotent: true)
                if let resp = ok as? [String: Any] {
                    if let qarr = resp["queued_messages"] as? [[String: Any]], selectedChat == tid { queuedMessages = qarr.map(QueuedMessageItem.init) }
                    if resp["queued"] as? Bool == true { wasQueued = true; flash("Queued for next turn") }
                }
            } else if fresh {
                let reqProj = projectOverride != nil ? proj : (folder.isEmpty ? "" : proj)
                let sb = Self.newSessionRequestBody(prompt: text, project: reqProj, folder: sessionFolder, provider: prov, model: mod, effort: reqEff, mode: m, onMac: onMac, workspaceTransferred: transferredPath != nil, clientMsgId: clientMsgId, auditPlan: auditPlan)
                ok = await api("POST", "/api/sessions", body: sb, timeout: 30, idempotent: true)
            } else { ok = await api("POST", "/api/requests", body: ["text": text, "node": "mac", "client_msg_id": clientMsgId, "context": ["project": proj, "folder": cwd, "mode": m, "effort": reqEff, "provider": prov, "model": mod]], timeout: 30, idempotent: true) }
            let createdId = (ok as? [String: Any])?["id"] as? Int ?? ((ok as? [String: Any])?["id"] as? NSNumber)?.intValue
            if ok == nil {
                PromptTimelineStore.shared.removeOptimistic(clientMsgId: clientMsgId)
                if waitGuardGen != 0 { rollbackOptimisticWaiting(gen: waitGuardGen) }
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                if statusNote.isEmpty && !lastApiFailureWasTransient { flash("Can’t reach Hive; your draft is saved") }
            } else if fresh {
                if (uiDrafts[draftKey] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearDraftNow(draftKey) }
                pendingMessages.removeAll { $0.id == pid }
                if let id = createdId, id > 0 {
                    if optProj.isEmpty { PromptTimelineStore.shared.reassignOptimistic(clientMsgId: clientMsgId, projectSlug: optProj, taskId: id) }
                    if forceNewSession || (selectedChat == nil && chatFolder == folder) { open(task: id); if forceNewSession { activeOutcomeTaskId = nil; sessionTab = .tasks } }
                }
            } else if wasQueued {
                if (uiDrafts[draftKey] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearDraftNow(draftKey) }
                pendingMessages.removeAll { $0.id == pid }; if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
            } else {
                if (uiDrafts[draftKey] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearDraftNow(draftKey) }
                if let idx = pendingMessages.firstIndex(where: { $0.id == pid }) { pendingMessages[idx].sent = true; pendingMessages[idx].sentAt = Date() }
            }
            RecentSendDedup.finish(sendFingerprint, ok: ok != nil)
            refreshState(); refreshChat(forceFollowUp: true)
            if ok != nil { fetchPromptTimeline(projectSlug: optProj, taskId: tid ?? createdId, silent: true) }
            return ok != nil
        }.value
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
        let wg = markWaitingClearedOptimistically(taskIds: [id])
        Task {
            if await api("POST", "/api/tasks/\(id)/resume", body: [:]) != nil { flash("Resumed.") } else { rollbackOptimisticWaiting(gen: wg) }
            refreshState(); refreshChat()
        }
    }
    func replyToSubagent(taskId: Int, text: String, onDone: ((Bool) -> Void)? = nil) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard taskId > 0, !clean.isEmpty else { onDone?(false); return }
        let wg = markWaitingClearedOptimistically(taskIds: [taskId]), cmid = UUID().uuidString
        Task {
            let ok = await api("POST", "/api/tasks/\(taskId)/message", body: ["text": clean, "client_msg_id": cmid], timeout: 20, idempotent: true) != nil
            if !ok { rollbackOptimisticWaiting(gen: wg) }
            flash(ok ? "Sent reply to subagent." : "Couldn’t send reply to subagent.")
            refreshState(); refreshChat(); refreshInspectedSubagent()
            onDone?(ok)
        }
    }
    func retrySubagent(taskId: Int, onDone: ((Bool) -> Void)? = nil) {
        guard taskId > 0 else { onDone?(false); return }
        Task {
            let res = await api("POST", "/api/tasks/\(taskId)/resume", body: ["retry": true], timeout: 20, silent: true) as? [String: Any]
            let ok = res != nil && (res?["ok"] as? Bool != false)
            if ok {
                let switched = res?["switched"] as? Bool == true
                let mdl = (res?["model"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                flash(switched && !mdl.isEmpty ? "Resumed subagent on \(mdl)." : "Retrying subagent.")
            } else {
                let detail = lastFailure.trimmingCharacters(in: .whitespacesAndNewlines)
                flash(detail.isEmpty ? "Couldn’t retry subagent." : "Couldn’t retry subagent: \(detail)")
            }
            refreshState(); refreshChat(); refreshInspectedSubagent()
            onDone?(ok)
        }
    }
    func dismissSubagent(taskId: Int, onDone: ((Bool) -> Void)? = nil) {
        guard taskId > 0 else { onDone?(false); return }
        Task {
            let ok = await api("POST", "/api/tasks/\(taskId)/drop", body: [:], timeout: 20) != nil
            if ok { inspectedSubagent = nil }
            flash(ok ? "Dismissed subagent." : "Couldn’t dismiss subagent.")
            refreshState(); refreshChat()
            onDone?(ok)
        }
    }
    func resumePausedSubagents(parentTaskId: Int, fallbackSubIds: [Int], onDone: ((Bool) -> Void)? = nil) {
        let fallback = Array(Set(fallbackSubIds.filter { $0 > 0 })).sorted()
        guard parentTaskId > 0 || !fallback.isEmpty else { onDone?(false); return }
        Task {
            var ok = false
            if parentTaskId > 0 {
                let res = await api("POST", "/api/tasks/\(parentTaskId)/subagents/resume-paused", body: [:], timeout: 20, silent: true) as? [String: Any]
                ok = res != nil && (res?["ok"] as? Bool != false)
            }
            if !ok && !fallback.isEmpty {
                var resumed = 0
                for sid in fallback {
                    if await api("POST", "/api/tasks/\(sid)/resume", body: [:], timeout: 15, silent: true) != nil { resumed += 1 }
                }
                ok = resumed > 0
            }
            flash(ok ? "Resumed paused subagents." : "Couldn’t resume paused subagents.")
            refreshState(); refreshChat(); refreshInspectedSubagent()
            onDone?(ok)
        }
    }
    func dismissPausedSubagents(parentTaskId: Int, fallbackSubIds: [Int], onDone: ((Bool) -> Void)? = nil) {
        let fallback = Array(Set(fallbackSubIds.filter { $0 > 0 })).sorted()
        guard parentTaskId > 0 || !fallback.isEmpty else { onDone?(false); return }
        Task {
            var ok = false
            if parentTaskId > 0 {
                let res = await api("POST", "/api/tasks/\(parentTaskId)/subagents/dismiss-paused", body: [:], timeout: 20, silent: true) as? [String: Any]
                ok = res != nil && (res?["ok"] as? Bool != false)
            }
            if !ok && !fallback.isEmpty {
                var dismissed = 0
                for sid in fallback {
                    if await api("POST", "/api/tasks/\(sid)/drop", body: [:], timeout: 15, silent: true) != nil { dismissed += 1 }
                }
                ok = dismissed > 0
            }
            if ok, let cur = inspectedSubagent, fallback.contains(cur.taskId) { inspectedSubagent = nil }
            flash(ok ? "Dismissed paused subagents." : "Couldn’t dismiss paused subagents.")
            refreshState(); refreshChat()
            onDone?(ok)
        }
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
    nonisolated static func encodedProjectSlugPathSegment(_ slug: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/?#%")
        return slug.addingPercentEncoding(withAllowedCharacters: allowed) ?? slug
    }
    func archiveProject(slug: String, title: String = "", hasTasks: Bool = false, confirm: Bool = true) {
        let rawSlug = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawSlug.isEmpty else { return }
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let label = cleanTitle.isEmpty ? CalmRailModel.projectLabel(for: rawSlug, projects: projects) : cleanTitle
        if hasTasks && confirm {
            pendingArchiveProject = (rawSlug, label, hasTasks)
            return
        }
        pendingArchiveProject = nil
        let prevProjects = projects
        let canon = CalmRailModel.canonicalProjectSlug(rawSlug, projects: prevProjects)
        let matchesProject: (String) -> Bool = { candidate in
            let c = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !c.isEmpty else { return false }
            if c.caseInsensitiveCompare(rawSlug) == .orderedSame || c.caseInsensitiveCompare(canon) == .orderedSame { return true }
            let resolved = CalmRailModel.canonicalProjectSlug(c, projects: prevProjects)
            return !resolved.isEmpty && (resolved.caseInsensitiveCompare(rawSlug) == .orderedSame || resolved.caseInsensitiveCompare(canon) == .orderedSame)
        }
        let viewingArchived = matchesProject(selectedProject)
            || (loadedTask.map { matchesProject($0.project) } ?? false)
            || (task.map { matchesProject($0.project) } ?? false)
        projects.removeAll { $0.slug.caseInsensitiveCompare(rawSlug) == .orderedSame || $0.slug.caseInsensitiveCompare(canon) == .orderedSame }
        tasks.removeAll { matchesProject($0.project) }
        if viewingArchived {
            loadedTask = nil
            selectedProject = ""
            openHive()
        }
        lastArchivedProjectSlug = canon.isEmpty ? rawSlug : canon
        archivedProjectSeq += 1
        flash("Archived \(label).")
        guard syncSelection else { return }
        let enc = Self.encodedProjectSlugPathSegment(rawSlug)
        Task {
            _ = await api("POST", "/api/projects/\(enc)/archive", body: ["slug": rawSlug])
            refreshState()
        }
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
    func viewMessage(_ task: Int, _ type: String, _ body: [String: Any]) {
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
        if task == -1 {
            if type == "state" {
                if let t = body["tab"] as? String, !t.isEmpty { kbViewTab = t }
                return
            }
            let silent = body["silent"] as? Bool == true
            Task {
                let result = await api("POST", "/api/knowledge/action", body: body, timeout: 60) as? [String: Any]
                if let r = result, let tid = (r["task_id"] as? NSNumber)?.intValue, tid > 0 {
                    open(task: tid); refreshState()
                } else { if !silent { kbViewRev += 1 }; refreshState() }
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
        if let url = URL(string: "https://hive-releases.pages.dev/latest/Hive-Browser.zip") { NSWorkspace.shared.open(url) }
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

    func decide(_ a: ApprovalItem, action: String, comment: String, alwaysAllow: Bool = false) async -> Bool {
        var body: [String: Any] = ["action": action, "decision": action, "approved": action == "approve", "comment": comment]
        if alwaysAllow && action == "approve" { body["always_allow"] = true }
        let wg = markWaitingClearedOptimistically(taskIds: a.taskId > 0 ? [a.taskId] : [], approvalId: a.id)
        guard let result = await api("POST", "/api/approvals/\(a.id)/decide", body: body) as? [String: Any] else { rollbackOptimisticWaiting(gen: wg); refreshState(); return false }
        if result["status"] as? String == "pending" { rollbackOptimisticWaiting(gen: wg) }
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
    func saveVoiceSettings(runOn: String? = nil, autoPaste: Bool? = nil) async -> VoiceSettings {
        var body: [String: Any] = [:]
        if let runOn { body["run_on"] = runOn }
        if let autoPaste { body["auto_paste"] = autoPaste }
        if let status = await api("POST", "/api/voice/settings", body: body) as? [String: Any] {
            voiceSettings = VoiceSettings(status)
        }
        return voiceSettings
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
    func markAllDoneTasksRead(projectSlug: String? = nil, agentId: Int? = nil, taskIds: [Int]? = nil, nowMs: Int64? = nil) {
        let cleanProj = (projectSlug ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let canonProj = cleanProj.isEmpty ? "" : CalmRailModel.canonicalProjectSlug(cleanProj, projects: projects)
        let aid = agentId ?? 0
        let idSet = taskIds.map { Set($0) }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        var markedIds: [Int] = [], maxTs = now
        for i in tasks.indices {
            let t = tasks[i]
            guard t.status == "done", Self.isPanelTaskUnread(t) else { continue }
            let matched: Bool = {
                if let idSet, idSet.contains(t.id) { return true }
                if idSet != nil && canonProj.isEmpty && aid <= 0 { return false }
                if !canonProj.isEmpty && CalmRailModel.canonicalProjectSlug(t.project, projects: projects).caseInsensitiveCompare(canonProj) != .orderedSame { return false }
                if aid > 0 && t.agentId != aid { return false }
                return true
            }()
            guard matched else { continue }
            let ts = max(t.updated, now) > 0 ? max(t.updated, now) : max(wall, 1)
            maxTs = max(maxTs, ts)
            tasks[i].reviewedAt = ts; tasks[i].checkedAt = max(tasks[i].checkedAt, ts); tasks[i].unreadUpdates = 0
            if loadedTask?.id == t.id {
                loadedTask?.reviewedAt = ts; loadedTask?.checkedAt = max(loadedTask?.checkedAt ?? 0, ts); loadedTask?.unreadUpdates = 0
            }
            optimisticUnreadAt.removeValue(forKey: t.id)
            optimisticReadAt[t.id] = (ts, wall)
            markedIds.append(t.id)
        }
        if !canonProj.isEmpty {
            for i in projects.indices where projects[i].slug.caseInsensitiveCompare(canonProj) == .orderedSame {
                if aid <= 0 || projects[i].leadAgentId == aid {
                    projects[i].unreadDoneCount = 0
                    optimisticProjectReadAllAt[canonProj.lowercased()] = (maxTs, wall)
                }
            }
        } else if aid <= 0 && idSet == nil {
            optimisticProjectReadAllAt["*"] = (maxTs, wall)
            for i in projects.indices { projects[i].unreadDoneCount = 0 }
        }
        guard syncSelection else { return }
        var body: [String: Any] = [:]
        if !canonProj.isEmpty { body["project"] = canonProj }
        if aid > 0 { body["agent_id"] = aid }
        if let idSet, !idSet.isEmpty { body["task_ids"] = Array(idSet).sorted() }
        let localCount = markedIds.count
        Task {
            let res = await api("POST", "/api/tasks/mark-all-read", body: body, timeout: 15, idempotent: true) as? [String: Any]
            if res?["ok"] as? Bool == true {
                let count = (res?["updated"] as? NSNumber)?.intValue ?? localCount
                if count > 0 { flash("Marked \(count) completed \(count == 1 ? "task" : "tasks") read") }
            } else if !markedIds.isEmpty {
                for tid in markedIds.prefix(60) {
                    _ = await api("POST", "/api/tasks/\(tid)/review", body: ["reviewed": true], timeout: 10, idempotent: true, silent: true)
                }
                flash("Marked \(localCount) completed \(localCount == 1 ? "task" : "tasks") read")
            }
            refreshState()
        }
    }
}
