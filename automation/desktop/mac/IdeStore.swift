import AppKit
import Foundation
import SwiftUI
import UserNotifications

// MARK: - Lightweight Native Background Host Store
// Maintains node discovery, /api/state background polling for floating ApprovalHUD/QuickBar/dock badge/macOS notifications,
// TCC permission status, auto-updater state, and native Kokoro TTS state even while the main window is closed to Menu Bar.

@MainActor
final class IdeStore: ObservableObject {
    static let shared = IdeStore()
    nonisolated static let pending: Set<String> = ["open", "queued", "idle", "waiting_on"]

    @Published var macUpdateAvailable = false
    @Published var macUpdateStaged = false
    @Published var macUpdateNeedsRestart = false
    @Published var macUpdateInstalling = false
    @Published var macUpdateDetail = ""
    var applyingUpdateRestart = false
    var powerObserversInstalled = false

    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var nodes: [NodeItem] = []
    @Published var now: Int64 = 0
    @Published var approvals: [ApprovalItem] = [] { didSet { if approvals != oldValue { ApprovalHUD.shared.update(approvals) } } }

    @Published var reconnecting = false
    @Published var startingLocal = false
    @Published var statusNote = ""
    @Published var serverOnline = true
    @Published var connectionError = ""
    @Published var serverAddress = ""
    @Published var tccStale = false
    @Published var tccMissing = false
    @Published var tccDismissed = false
    @Published var tccAx = true
    @Published var tccScreen = true
    @Published var tccFda = false
    @Published var developerMode = false

    @Published var ttsSpeaking: Bool = false
    @Published var ttsLabel: String = ""
    @Published var ttsStatus = TtsStatusInfo()
    @Published var ttsInstallingLocal = false
    @Published var pendingTtsDownload: PendingTtsDownload? = nil
    var ttsAllowSystemVoiceSession = false
    var ttsSessionSeq: Int = 0
    var ttsWorkTask: Task<Void, Never>? = nil
    var ttsLocalProc: Process? = nil

    @Published var notificationNavSeq = 0
    var notificationNavTaskId = 0
    var notificationNavSubagentId = ""
    @Published var openTaskOverlaySeq = 0
    @Published var openTaskOverlayId = 0

    var voiceSettings = VoiceSettings()
    var provider = ""
    var model = ""
    var effort = "default"
    var mode = "build"

    var seenOwnerWaitingKeys: Set<String> = []
    var seededOwnerWaitingNotifications = false
    var optimisticDecidedApprovals: [String: (at: Int64, gen: Int)] = [:]
    var stateMutationGen = 0
    var stateRefreshQueued = false
    var stateEtag = ""
    private var lastNowPublish: Date = .distantPast
    private var timer: Timer?
    private var stateFailures = 0
    private var pollingState = false
    var lastFailure = ""
    var lastApiFailureWasTransient = false
    var appBuild = 0
    var privacyPane = "Privacy_Accessibility"
    private(set) var loginPath: String
    let defaults: UserDefaults
    let syncSelection: Bool

    var allTasks: [TaskItem] { tasks }
    var tccNotice: Bool { (tccStale || tccMissing) && !tccDismissed }

    nonisolated static func isVmConnected(nodeServer: String, statusServer: String, serverOnline: Bool, nodes: [NodeItem], now: Int64) -> Bool {
        guard serverOnline else { return false }
        if nodeServer.hasPrefix("https://") || statusServer.hasPrefix("https://") { return true }
        return nodes.contains { $0.kind == "vm" && $0.isOnline(now: now) }
    }
    var vmConnected: Bool {
        Self.isVmConnected(nodeServer: Self.config("node")["server"] as? String ?? "", statusServer: serverAddress, serverOnline: serverOnline, nodes: nodes, now: now)
    }

    init(defaults: UserDefaults = .standard, startPolling: Bool = true) {
        self.defaults = defaults
        self.syncSelection = startPolling
        self.loginPath = "\(NSHomeDirectory())/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        if let sel = defaults.dictionary(forKey: "chat.selection") {
            provider = sel["provider"] as? String ?? ""
            model = (sel["models"] as? [String: String])?[provider] ?? ""
        }
        guard startPolling else { return }
        refreshMacUpdateAvailability()
        installPowerObservers()
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        let me = self
        Task.detached {
            let (_, p) = Self.runSync(shell, ["-lc", "echo \"$PATH\""], cwd: NSHomeDirectory(), pathEnv: "")
            let trimmed = p.trimmingCharacters(in: .whitespacesAndNewlines)
            await MainActor.run { if !trimmed.isEmpty { me.loginPath = trimmed } }
        }
        refreshState()
        var updTick = 0
        timer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            guard let me = self else { return }
            updTick += 1; let checkUpd = updTick % 5 == 0
            Task { @MainActor in me.refreshState(); if checkUpd { me.refreshMacUpdateAvailability() } }
        }
    }

    private nonisolated static let configLock = NSLock()
    private nonisolated(unsafe) static var configCache: [String: (mtime: Date, size: Int, json: [String: Any])] = [:]
    nonisolated static func invalidateConfig(_ name: String) { configLock.lock(); configCache.removeValue(forKey: name); configLock.unlock() }

    nonisolated static func config(_ name: String) -> [String: Any] {
        let path = NSHomeDirectory() + "/.config/hive/\(name).json"
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: path),
              let mtime = attrs[.modificationDate] as? Date,
              let size = (attrs[.size] as? NSNumber)?.intValue else {
            configLock.lock(); configCache.removeValue(forKey: name); configLock.unlock()
            return [:]
        }
        configLock.lock()
        if let hit = configCache[name], hit.mtime == mtime, hit.size == size { configLock.unlock(); return hit.json }
        configLock.unlock()
        guard let d = try? Data(contentsOf: URL(fileURLWithPath: path)),
              let j = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else { return [:] }
        configLock.lock(); configCache[name] = (mtime, size, j); configLock.unlock()
        return j
    }

    var node: (base: String, token: String)? {
        let j = Self.config("node")
        guard let raw = j["server"] as? String, !raw.isEmpty, let tok = j["token"] as? String else { return nil }
        let srv = raw.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard srv.hasPrefix("https://") || srv.hasPrefix("http://") else { return nil }
        return (srv, tok)
    }

    func request(_ method: String, _ path: String, timeout: TimeInterval) -> URLRequest? {
        guard let n = node, let url = URL(string: n.base + path) else { return nil }
        var req = URLRequest(url: url, timeoutInterval: timeout)
        req.httpMethod = method; req.setValue("Bearer \(n.token)", forHTTPHeaderField: "Authorization")
        req.setValue(TimeZone.current.identifier, forHTTPHeaderField: "X-Hive-Tz")
        req.setValue("\(TimeZone.current.secondsFromGMT() / 60)", forHTTPHeaderField: "X-Hive-Tz-Offset")
        return req
    }

    private static let apiSession: URLSession = {
        let cfg = URLSessionConfiguration.default; cfg.httpMaximumConnectionsPerHost = 12; cfg.waitsForConnectivity = false; cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: cfg)
    }()

    func apiData(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15, idempotent: Bool = false, silent: Bool = false) async -> Data? {
        lastApiFailureWasTransient = false
        guard var req = request(method, path, timeout: timeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; lastApiFailureWasTransient = true; return nil }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = safeJSONData(body) }
        var data: Data?, resp: URLResponse?
        let delays: [UInt64] = timeout <= 10 ? [350_000_000] : [350_000_000, 1_000_000_000, 2_000_000_000]
        for attempt in 0...delays.count {
            do {
                let pair = try await Self.apiSession.data(for: req); let status = (pair.1 as? HTTPURLResponse)?.statusCode ?? 0
                if attempt < delays.count && (method == "GET" || idempotent) && Self.shouldRetryTransientHTTPStatus(status) { try? await Task.sleep(nanoseconds: delays[attempt]); continue }
                data = pair.0; resp = pair.1; break
            } catch {
                let code = (error as NSError).code, tr = [NSURLErrorCannotConnectToHost, NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorNotConnectedToInternet, NSURLErrorCannotFindHost].contains(code)
                if attempt < delays.count && (code == NSURLErrorCannotConnectToHost || ((method == "GET" || idempotent) && tr)) { try? await Task.sleep(nanoseconds: delays[attempt]); continue }
                lastApiFailureWasTransient = tr; lastFailure = error.localizedDescription; return nil
            }
        }
        guard let data, let resp else { lastApiFailureWasTransient = true; return nil }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
        if code == 200 { lastApiFailureWasTransient = false; return data }
        lastApiFailureWasTransient = Self.shouldRetryTransientHTTPStatus(code) || code == 0
        let obj = try? JSONSerialization.jsonObject(with: data)
        let err = (obj as? [String: Any])?["error"] as? String ?? ""
        lastFailure = err.isEmpty ? "Hive Server answered \(code)." : err
        if !err.isEmpty && !silent { flash(err) }
        return nil
    }

    func apiConditional(_ path: String, etag: String?, timeout: TimeInterval = 15) async -> (status: Int, etag: String?, data: Data?) {
        guard var req = request("GET", path, timeout: timeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; return (0, nil, nil) }
        if let etag, !etag.isEmpty { req.setValue(etag, forHTTPHeaderField: "If-None-Match") }
        let delays: [UInt64] = [350_000_000, 900_000_000]
        for attempt in 0...delays.count {
            do {
                let (data, resp) = try await Self.apiSession.data(for: req)
                let http = resp as? HTTPURLResponse, code = http?.statusCode ?? 0, nextTag = http?.value(forHTTPHeaderField: "ETag")
                if code == 304 { return (304, nextTag ?? etag, nil) }
                if code == 200 { return (200, nextTag, data) }
                let obj = try? JSONSerialization.jsonObject(with: data)
                let err = (obj as? [String: Any])?["error"] as? String ?? ""
                lastFailure = err.isEmpty ? "Hive Server answered \(code)." : err
                return (code, nil, nil)
            } catch {
                let code = (error as NSError).code
                if attempt < delays.count && [NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorCannotConnectToHost].contains(code) { try? await Task.sleep(nanoseconds: delays[attempt]); continue }
                lastFailure = error.localizedDescription; return (0, nil, nil)
            }
        }
        return (0, nil, nil)
    }

    func api(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15, idempotent: Bool = false, silent: Bool = false) async -> Any? {
        guard let data = await apiData(method, path, body: body, timeout: timeout, idempotent: idempotent, silent: silent) else { return nil }
        return try? JSONSerialization.jsonObject(with: data)
    }

    func refreshAll() { refreshState() }

    func refreshState() {
        if pollingState { stateRefreshQueued = true; return }
        pollingState = true
        let reqGen = stateMutationGen
        Task {
            defer {
                pollingState = false
                if stateRefreshQueued { stateRefreshQueued = false; refreshState() }
            }
            let cond = await apiConditional("/api/state?view=dashboard", etag: stateEtag.isEmpty ? nil : stateEtag)
            let ok = cond.status == 200 || cond.status == 304
            noteConnection(ok)
            if let tag = cond.etag, !tag.isEmpty { stateEtag = tag }
            if cond.status == 304, Date().timeIntervalSince(lastNowPublish) >= 30 {
                now = Int64(Date().timeIntervalSince1970 * 1000); lastNowPublish = Date()
            }
            guard cond.status == 200, let rawData = cond.data else { return }
            let parsed = await Task.detached(priority: .userInitiated) { IdeStore.parseDashboardState(data: rawData) }.value
            guard let p = parsed else { return }
            if let next = p.projects, next != projects { projects = next }
            if let next = p.tasks, next != tasks {
                tasks = next
                MacControlIndicator.shared.refreshDialogue()
            }
            if var nextApprovals = p.approvals {
                applyOptimisticApprovals(&nextApprovals, requestGen: reqGen)
                if nextApprovals != approvals { approvals = nextApprovals }
            }
            if p.tasks != nil || p.approvals != nil { syncDockBadgeAndNotifications() }
            if let next = p.nodes, next != nodes { nodes = next }
            if abs(p.now - now) >= 30_000 || now == 0 { now = p.now; lastNowPublish = Date() }
        }
    }

    private func applyOptimisticApprovals(_ nextApprovals: inout [ApprovalItem], requestGen: Int) {
        guard !optimisticDecidedApprovals.isEmpty else { return }
        let wall = Int64(Date().timeIntervalSince1970 * 1000), grace: Int64 = 15_000
        optimisticDecidedApprovals = optimisticDecidedApprovals.filter { (wall - $0.value.at) < grace }
        let liveIds = Set(nextApprovals.map(\.id))
        for (aid, rec) in optimisticDecidedApprovals {
            if !liveIds.contains(aid) { optimisticDecidedApprovals.removeValue(forKey: aid) }
            else if requestGen < rec.gen || (wall - rec.at) < grace { nextApprovals.removeAll { $0.id == aid } }
        }
    }

    private func noteConnection(_ ok: Bool) {
        let st = Self.config("status")
        stateFailures = ok ? 0 : stateFailures + 1
        if (stateFailures < 4) != serverOnline { serverOnline = stateFailures < 4 }
        if ok && DurableOutboxStore.shared.hasPending {
            Task { await drainDurableOutbox() }
        }
        let address = (st["server"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? Self.config("node")["server"] as? String ?? ""
        if address != serverAddress { serverAddress = address }
        let daemonError = (st["online"] as? Bool) == false ? st["error"] as? String ?? "" : ""
        let error = ok ? "" : (daemonError.isEmpty ? lastFailure : daemonError)
        if error != connectionError { connectionError = error }
        let ax = st["tcc_ax"] as? Bool ?? true, screen = st["tcc_screen"] as? Bool ?? true, fda = st["tcc_fda"] as? Bool ?? false, stale = st["tcc_stale"] as? Bool ?? false
        if ax != tccAx { tccAx = ax }; if screen != tccScreen { tccScreen = screen }; if fda != tccFda { tccFda = fda }
        let localDev = (Self.config("developer")["enabled"] as? Bool) ?? (st["dev_mode"] as? Bool) ?? false
        if localDev != developerMode { developerMode = localDev }
        if stale != tccStale { tccStale = stale }
        if (!ax || !screen) != tccMissing { tccMissing = !ax || !screen }
        privacyPane = ax ? "Privacy_ScreenCapture" : "Privacy_Accessibility"
        appBuild = (st["app_mtime"] as? NSNumber)?.intValue ?? 0
        let dismissed = appBuild != 0 && defaults.integer(forKey: "tcc.dismissed") == appBuild
        if appBuild != 0 && dismissed != tccDismissed { tccDismissed = dismissed }
    }

    func requestOpenTaskOverlay(_ id: Int) {
        guard id > 0 else { return }
        openTaskOverlayId = id
        openTaskOverlaySeq &+= 1
        HiveWebBridge.shared.pushEvent("nav:open", payload: ["taskId": id])
    }

    func openFromNotification(taskId: Int, subagentId: String = "", focusLogId: Int = 0) {
        notificationNavTaskId = taskId
        notificationNavSubagentId = subagentId
        notificationNavSeq += 1
        var p: [String: Any] = [:]
        if taskId > 0 { p["taskId"] = taskId }
        if let sid = Int(subagentId), sid > 0 { p["subagentId"] = sid }
        if focusLogId > 0 { p["logId"] = focusLogId }
        if !p.isEmpty { HiveWebBridge.shared.pushEvent("nav:open", payload: p) }
    }

    nonisolated static func totalOwnerWaitingBadgeCount(tasks: [TaskItem], approvalsCount: Int, projects: [ProjectItem] = []) -> Int {
        let archivedSlugs = Set(projects.filter { $0.status.lowercased() == "archived" }.map { $0.slug.lowercased() })
        let topLevel = tasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && !archivedSlugs.contains($0.project.lowercased()) }
        let serverWaitBySlug: [String: Int] = Dictionary(projects.filter { $0.status.lowercased() != "archived" }.compactMap { p in
            p.serverWaitingCount.map { (p.slug.lowercased(), max(0, $0)) }
        }, uniquingKeysWith: max)
        let serverSum = serverWaitBySlug.values.reduce(0, +)
        let uncountedTop = topLevel.filter { serverWaitBySlug[$0.project.lowercased()] == nil }
        let ownerTasks = uncountedTop.filter { $0.isOwnerWaitingTask }.count
        let subWaiting = uncountedTop.reduce(0) { $0 + max(0, $1.subagentOwnerWaitingCount) }
        return max(0, serverSum + ownerTasks + subWaiting + max(0, approvalsCount))
    }

    nonisolated static func ownerWaitingNotificationKey(taskId: Int, updated: Int64) -> String { "\(taskId):\(updated)" }

    nonisolated static func ownerWaitingNotificationCandidates(
        tasks: [TaskItem], approvals: [ApprovalItem], seen: inout Set<String>, seeded: inout Bool
    ) -> [(key: String, taskId: Int, subagentId: String, title: String, body: String)] {
        var current: [(key: String, taskId: Int, subagentId: String, title: String, body: String)] = []
        for t in tasks where t.status != "dropped" && !t.isSubagentTask && !t.isOwnerTask {
            let proj = t.project.isEmpty ? "Hive" : t.project
            if t.isOwnerWaitingTask {
                current.append((ownerWaitingNotificationKey(taskId: t.id, updated: t.updated), t.id, t.waitingSubagentIds.first ?? "", "Waiting on you in \(proj)", t.decisionPrompt.isEmpty ? "Waiting for your input." : t.decisionPrompt))
            } else if t.subagentOwnerWaitingCount > 0 {
                let n = t.subagentOwnerWaitingCount
                current.append((ownerWaitingNotificationKey(taskId: t.id, updated: t.updated), t.id, t.waitingSubagentIds.first ?? "", "Subagent waiting in \(proj)", n == 1 ? "1 subagent waiting for your reply in \(t.displayTitle)" : "\(n) subagents waiting for your reply in \(t.displayTitle)"))
            }
        }
        for a in approvals where a.status == "pending" {
            current.append(("approval:\(a.id)", a.taskId, "", "Approval needed", a.summary.isEmpty ? a.action : a.summary))
        }
        if !seeded {
            for item in current { seen.insert(item.key) }
            seeded = true
            return []
        }
        var fresh: [(key: String, taskId: Int, subagentId: String, title: String, body: String)] = []
        for item in current where seen.insert(item.key).inserted { fresh.append(item) }
        return fresh
    }

    func syncDockBadgeAndNotifications() {
        let count = Self.totalOwnerWaitingBadgeCount(tasks: tasks, approvalsCount: approvals.count, projects: projects)
        let label = count > 0 ? "\(count)" : ""
        if let app = NSApp, app.dockTile.badgeLabel != label { app.dockTile.badgeLabel = label }
        let fresh = Self.ownerWaitingNotificationCandidates(tasks: tasks, approvals: approvals, seen: &seenOwnerWaitingKeys, seeded: &seededOwnerWaitingNotifications)
        guard !fresh.isEmpty, Bundle.main.bundleIdentifier != nil else { return }
        let center = UNUserNotificationCenter.current()
        for item in fresh {
            let content = UNMutableNotificationContent()
            content.title = item.title; content.body = item.body; content.sound = .default
            content.userInfo = ["task_id": item.taskId, "subagent_id": item.subagentId]
            center.add(UNNotificationRequest(identifier: "hive-\(item.key)", content: content, trigger: nil)) { _ in }
        }
    }

    nonisolated static func summary(_ text: String) -> String {
        var sawOpenBrace = false
        for b in text.utf8 {
            if sawOpenBrace {
                if b == 0x22 { return "" }
                if b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D || b == 0x0B || b == 0x0C { continue }
                sawOpenBrace = (b == 0x7B)
            } else if b == 0x7B { sawOpenBrace = true }
        }
        return text.hasPrefix("[working] ") ? String(text.dropFirst(10)) : text
    }

    nonisolated static func isRawJSONPayload(_ text: String) -> Bool {
        var s = text.trimmingCharacters(in: .whitespacesAndNewlines); guard !s.isEmpty else { return false }
        if s.hasPrefix("```"), s.hasSuffix("```"), s.count >= 6, let nl = s.firstIndex(of: "\n") {
            let headStart = s.index(s.startIndex, offsetBy: 3), bodyStart = s.index(after: nl)
            if headStart <= nl, let bodyEnd = s.index(s.endIndex, offsetBy: -3, limitedBy: bodyStart) {
                let head = s[headStart..<nl].trimmingCharacters(in: .whitespaces).lowercased()
                if head.isEmpty || head == "json" { let inner = s[bodyStart..<bodyEnd].trimmingCharacters(in: .whitespacesAndNewlines); if !inner.isEmpty { s = inner } }
            }
        }
        guard (s.hasPrefix("{") && s.hasSuffix("}")) || (s.hasPrefix("[") && s.hasSuffix("]")),
              let d = s.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: d) else { return false }
        return obj is [String: Any] || obj is [[String: Any]]
    }

    nonisolated static func stripTrailingEndTurn(_ text: String) -> String {
        var s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasSuffix("```"), s.count >= 6, let endLimit = s.index(s.endIndex, offsetBy: -3, limitedBy: s.startIndex),
           let fenceRange = s.range(of: "```", options: .backwards, range: s.startIndex..<endLimit) {
            let candidate = String(s[fenceRange.lowerBound...])
            if isRawJSONPayload(candidate), let nl = candidate.firstIndex(of: "\n") {
                let bodyStart = candidate.index(after: nl)
                if let bodyEnd = candidate.index(candidate.endIndex, offsetBy: -3, limitedBy: bodyStart) {
                    let inner = String(candidate[bodyStart..<bodyEnd]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if let d = inner.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
                       (o["done"] is Bool || (o["outcome"] is String && o["reply"] is String) || (o["tool"] is String && o["arguments"] != nil)) {
                        s = String(s[..<fenceRange.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
            }
        }
        guard s.hasSuffix("}") else { return s }
        var idx = s.endIndex
        while let open = s[..<idx].lastIndex(of: "{") {
            let tail = String(s[open...])
            if (tail.contains("\"done\"") || tail.contains("\"outcome\"") || tail.contains("\"call_id\"") || tail.contains("\"arguments\"")),
               let d = tail.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
               (o["done"] is Bool || (o["outcome"] is String && o["reply"] is String) || (o["tool"] is String && o["arguments"] != nil)) {
                return String(s[..<open]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            idx = open
        }
        return s
    }

    nonisolated static func liveActivity(who: String, text: String, progress: String) -> String {
        func compact(_ s: String) -> String { s.replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines) }
        let cleaned = compact(text)
        let line: String
        switch who {
        case "thinking": line = cleaned.isEmpty ? "" : "Thinking: \(cleaned)"
        case "tool-item":
            if let v = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any], !v.isEmpty {
                let tn = (v["tool"] as? String ?? v["name"] as? String ?? "").lowercased()
                let name = v["tool"] as? String ?? v["command"] as? String ?? v["type"] as? String ?? ""
                var argSummary = ""
                if let args = v["arguments"] as? [String: Any], !args.isEmpty {
                    let pairs = args.keys.sorted().compactMap { k -> String? in
                        guard let val = args[k] else { return nil }
                        let s: String = (val as? String)?.replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespaces) ?? (val as? NSNumber)?.stringValue ?? ""
                        return s.isEmpty ? nil : "\(k)=\(s.prefix(40))"
                    }
                    if !pairs.isEmpty { argSummary = "(\(pairs.prefix(3).joined(separator: ", ")))" }
                }
                line = ["update_steps", "update_focus"].contains(tn) ? "" : "Running: \(String("\(name)\(argSummary)".prefix(130)))"
            } else { line = cleaned }
        case "command":
            let first = text.split(separator: "\n").first.map(String.init) ?? ""
            line = compact(first).isEmpty ? "" : "Running: \(compact(first))"
        default: line = cleaned
        }
        let chosen = line.isEmpty ? compact(progress) : line
        return chosen.count > 160 ? String(chosen.prefix(159)) + "…" : chosen
    }

    nonisolated static var hiveBin: String { ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "/Applications/Hive.app/Contents/MacOS") + "/hive" }

    nonisolated static func runSync(_ exe: String, _ args: [String], cwd: String, pathEnv: String, mergeStderr: Bool = true, process p: Process = Process()) -> (Bool, String) {
        let pipe = Pipe()
        p.executableURL = URL(fileURLWithPath: exe); p.arguments = args; p.currentDirectoryURL = URL(fileURLWithPath: cwd)
        if !pathEnv.isEmpty { var e = ProcessInfo.processInfo.environment; e["PATH"] = pathEnv; p.environment = e }
        p.standardInput = FileHandle.nullDevice; p.standardOutput = pipe
        if mergeStderr { p.standardError = pipe }
        do { try p.run() } catch { return (false, error.localizedDescription) }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return (p.terminationStatus == 0, String(decoding: data, as: UTF8.self))
    }
}
