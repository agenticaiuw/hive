import Foundation
import SwiftUI
// MARK: - IdeStore
@MainActor
final class IdeStore: ObservableObject {
    static let shared = IdeStore()
    nonisolated static let pending: Set<String> = ["open", "queued", "idle"]
    nonisolated static let active: Set<String> = ["working", "open", "queued", "idle"]
    nonisolated static let hidden: Set<String> = ["orchestrator input", "session configuration", "tool result", "monitor", "context"]
    @Published var searching = false
    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var loadedTask: TaskItem? = nil
    @Published var alwaysOnAgents: [AlwaysOnAgent] = []
    @Published var nodes: [NodeItem] = []
    @Published var now: Int64 = 0
    @Published var planning = false
    @Published var planningFolders: Set<String> = []
    @Published var rules: [RuleItem] = []
    @Published var facts: [Fact] = []
    @Published var credentials: [SavedCredential] = []
    @Published var macPasswordSaved = false
    @Published var objects: [ObjectItem] = []
    @Published var notes: [ObjectItem] = []     // Notes (objects of kind "note", cached locally for offline use)
    @Published var nudges: [ObjectItem] = []    // 1-tap actionable follow-ups from Reflect
    @Published var subagents: [SubagentItem] = []
    @Published var inspectedSubagent: SubagentItem? = nil
    @Published var subagentLog: [ChatEntry] = []
    @Published var loadingSubagent = false
    @Published var reflecting = false
    @Published var reflectNote = ""
    @Published var reflectUndo: [String: Any]? = nil
    @Published var busyNudgeIds: Set<Int> = []
    @Published var reviewedDone: [Int: Int64] = [:]
    @Published var lifeViewRev: Int64 = 0
    @Published var showIndexLife = false
    @Published var catchupTaskId: Int? = nil
    @Published var catchupRev: Int64 = 0
    var uiDrafts: [String: String] = [:]
    var draftSaveTasks: [String: Task<Void, Never>] = [:]
    var suppressingDraftSave = false
    var lifeViewTab = "goals"
    var kbViewTab = "overview"
    @Published var idea = ""
    @Published var selectedNoteId: Int? = nil
    var noteSaveTask: Task<Void, Never>? = nil
    var suppressNoteAutosave = false
    var lastCalendarSync: Date = .distantPast
    @Published var calendarConnected = false
    @Published var apps: [AppItem] = []
    @Published var market: [AppItem]? = nil
    @Published var harnesses: [HarnessItem] = []
    @Published var deferredApprovals: Set<String> = []
    @Published var approvals: [ApprovalItem] = [] { didSet { if approvals != oldValue { ApprovalHUD.shared.update(approvals) } } }
    @Published var autoAllows: [ObjectItem] = []
    @Published var buildNote = ""
    @Published var buildChanges: [String] = []
    var attachedPath = ""
    var transferredWorkspaces: [String: String] = [:]
    @Published var localSessions: [Int: LocalSession] = [:]
    var local: LocalSession? { selectedChat.flatMap { localSessions[$0] } }
    nonisolated static func isVmConnected(nodeServer: String, statusServer: String, serverOnline: Bool, nodes: [NodeItem], now: Int64) -> Bool {
        guard serverOnline else { return false }
        if nodeServer.hasPrefix("iroh://") || statusServer == "http://127.0.0.1:8791" { return true }
        return nodes.contains { $0.kind == "vm" && (now - $0.seen) < 90_000 }
    }
    var vmConnected: Bool {
        Self.isVmConnected(nodeServer: Self.config("node")["server"] as? String ?? "", statusServer: serverAddress, serverOnline: serverOnline, nodes: nodes, now: now)
    }
    enum SessionTab: String { case workspace, tasks, activity }
    @Published var direct = false      // writing the first message of a new Direct Session
    @Published var sessionTab: SessionTab = .workspace
    var dashboard: Bool {
        get { sessionTab == .workspace }
        set { sessionTab = newValue ? .workspace : .activity }
    }
    @Published var page = Page.agents
    @Published var providers: [ProviderInfo] = [
        .init(id: "codex", label: "Codex", detail: "Checking…"),
        .init(id: "claude", label: "Claude Code", detail: "Checking…"),
        .init(id: "antigravity", label: "Antigravity", detail: "Checking…"),
    ]
    @Published var authCodes: [String: String] = [:]
    @Published var input = "" {
        didSet {
            guard !suppressingDraftSave, input != oldValue else { return }
            saveDraft(activeDraftKey, input)
        }
    }
    var activeDraftKey: String {
        if let id = selectedChat { return "chat:\(id)" }
        if !attachedPath.isEmpty { return "folder:\(attachedPath)" }
        return "chat:new"
    }
    func draft(for key: String) -> String { uiDrafts[key] ?? "" }
    func saveDraft(_ key: String, _ text: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { uiDrafts.removeValue(forKey: k) } else { uiDrafts[k] = text }
        defaults.set(uiDrafts, forKey: "hive.ui_drafts")
        guard syncSelection else { return }
        draftSaveTasks[k]?.cancel()
        draftSaveTasks[k] = Task {
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled else { return }
            _ = await api("POST", "/api/drafts", body: ["key": k, "text": text])
        }
    }
    @Published var lifePlanner = LifePlannerState()
    var voiceSettings = VoiceSettings()
    @Published var selectedProject = ""
    @Published var selectedChat: Int? = nil
    @Published var runTarget = "all"
    @Published var provider = "" {
        didSet {
            guard !restoringSelection, provider != oldValue else { return }
            restoringSelection = true
            model = savedModels[provider] ?? ""
            effort = "default"
            restoringSelection = false
            saveSelection()
        }
    }
    @Published var mode = "build"
    @Published var effort = "default"
    @Published var model = "" {
        didSet { if !restoringSelection, model != oldValue { saveSelection() } }
    }
    @Published var models: [String: [String]] = [:]
    @Published var modelEfforts: [String: [String: [String]]] = [:]
    func efforts(for prov: String, model: String = "") -> [String] {
        let base = prov == "antigravity" ? Self.normalizeModel(prov, model) : model
        if let m = modelEfforts[prov]?[base], !m.isEmpty { return m }
        if let d = modelEfforts[prov]?["*"], !d.isEmpty { return d }
        return ["low", "medium", "high"]
    }
    var currentProvider: ProviderInfo? { providers.first(where: { $0.id == provider }) }
    var defaultModel: String { currentProvider?.defaultModel ?? "" }
    var defaultEffort: String { currentProvider?.defaultEffort ?? "" }
    var activeModel: String { model.isEmpty ? defaultModel : model }
    var activeEffort: String { effort == "default" ? defaultEffort : effort }
    var modelChoices: [String] {
        var list = models[provider] ?? []
        if !defaultModel.isEmpty && !list.contains(defaultModel) { list.insert(defaultModel, at: 0) }
        if !model.isEmpty && !list.contains(model) { list.append(model) }
        return list
    }
    @Published var showTerm = false
    @Published var log: [ChatEntry] = []
    @Published var loadingChat = false
    @Published var chatError = ""
    @Published var hasOlder = false
    @Published var loadingOlder = false
    @Published var latestRowId = 0
    @Published var focusLogId = 0
    @Published var ownerSendRevision = 0
    var logCache: [Int: [[String: Any]]] = [:]
    var logCacheOrder: [Int] = []
    @Published var connectingHarnesses = false
    @Published var connectResult = ""         // what the last Connect did, shown beside the button on Devices and Accounts
    @Published var connectFailed = false
    @Published var pairTicket = ""
    @Published var composer = ""
    @Published var statusNote = ""
    @Published var termInput = ""
    @Published var termLog = ""
    @Published var ruleInput = ""
    @Published var ruleCheck = ""
    @Published var auditPlan: CodebaseAuditPlan? = nil
    @Published var loadingAuditPlan = false
    @Published var knowledgeHealth: KnowledgeHealth? = nil
    @Published var usageCache: [String: [UsageEvent]] = [:]
    @Published var usageLoading: Set<String> = []
    // Whether Hive Server answers (from /api/state and the daemon's ~/.config/hive/status.json), and macOS permission resets.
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
    @Published var startingLocal = false

    @Published var searchResult = ""
    var sendQueue: Task<Void, Never>?
    var marketQuery = ""

    private var timer: Timer?
    private var stateFailures = 0
    var lastFailure = ""
    var appBuild = 0
    var privacyPane = "Privacy_Accessibility"
    private(set) var loginPath: String
    private var pollingState = false
    private var pollingProviders = false
    private var pollingChat: Int?? = nil
    private var rawRows: [[String: Any]] = []
    private var rawTarget: Int? = nil
    private var rawActive = false
    private var rawLocalActive = false
    private var rawLocalOffset: UInt64 = 0
    struct PendingMessage { let id: Int; let target: Int?; let folder: String; let text: String; var sent = false }
    var pendingMessages: [PendingMessage] = []
    var nextPendingId = -1

    let defaults: UserDefaults
    private var savedModels: [String: String] = [:]
    private var restoringSelection = false
    private var selectionRevision = 0
    private var selectionLoaded = false
    private var selectionUpdated: TimeInterval = 0
    private var selectionSave: Task<Void, Never>?

    private var selection: [String: Any] { ["provider": provider, "models": savedModels, "updated": selectionUpdated] }

    private static func normalizeModel(_ provider: String, _ model: String) -> String {
        guard provider == "antigravity" else { return model }
        for suffix in ["-xhigh", "-high", "-medium", "-low"] where model.hasSuffix(suffix) {
            return String(model.dropLast(suffix.count))
        }
        return model
    }

    private func restoreSelection(_ value: [String: Any]) {
        restoringSelection = true
        selectionUpdated = value["updated"] as? TimeInterval ?? 0
        savedModels = (value["models"] as? [String: String] ?? [:]).reduce(into: [:]) { $0[$1.key] = Self.normalizeModel($1.key, $1.value) }
        provider = value["provider"] as? String ?? ""
        model = savedModels[provider] ?? ""
        restoringSelection = false
        defaults.set(selection, forKey: "chat.selection")
    }

    private func saveSelection() {
        selectionUpdated = Date().timeIntervalSince1970
        savedModels[provider] = model
        defaults.set(selection, forKey: "chat.selection")
        selectionRevision += 1
        guard syncSelection, let data = try? JSONSerialization.data(withJSONObject: selection),
              let value = String(data: data, encoding: .utf8) else { return }
        let previous = selectionSave
        selectionSave = Task {
            await previous?.value
            _ = await api("POST", "/api/memory", body: ["action": "save_profile", "key": "chat.selection", "value": value])
        }
    }

    private let syncSelection: Bool

    init(defaults: UserDefaults = .standard, startPolling: Bool = true) {
        self.defaults = defaults
        self.syncSelection = startPolling
        self.loginPath = "\(NSHomeDirectory())/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        restoreSelection(defaults.dictionary(forKey: "chat.selection") ?? [:])
        uiDrafts = (defaults.dictionary(forKey: "hive.ui_drafts") as? [String: String]) ?? [:]
        suppressingDraftSave = true; input = uiDrafts[activeDraftKey] ?? ""; suppressingDraftSave = false
        guard startPolling else { return }
        Task {
            if let remote = await api("GET", "/api/drafts") as? [String: String] {
                for (k, v) in remote where (uiDrafts[k] ?? "").isEmpty && !v.isEmpty { uiDrafts[k] = v }
                defaults.set(uiDrafts, forKey: "hive.ui_drafts")
                if input.isEmpty, let restored = uiDrafts[activeDraftKey], !restored.isEmpty {
                    suppressingDraftSave = true; input = restored; suppressingDraftSave = false
                }
            }
        }
        Task {
            let revision = selectionRevision
            let response = await api("GET", "/api/memory?tier=profile&key=chat.selection") as? [String: Any]
            guard revision == selectionRevision else { return }
            selectionLoaded = true
            if let rows = response?["profile"] as? [[String: Any]],
               let value = rows.first?["value"] as? String, let data = value.data(using: .utf8),
               let saved = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               (saved["updated"] as? TimeInterval ?? 0) >= selectionUpdated {
                restoreSelection(saved)
            } else if !provider.isEmpty { saveSelection() }
            selectInitialProvider()
        }
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        let me = self
        Task.detached {
            let (_, p) = Self.runSync(shell, ["-lc", "echo \"$PATH\""], cwd: NSHomeDirectory(), pathEnv: "")
            let trimmed = p.trimmingCharacters(in: .whitespacesAndNewlines)
            await MainActor.run {
                if !trimmed.isEmpty { me.loginPath = trimmed }
                me.refreshProviders()
            }
        }
        refreshState(); refreshChat()
        timer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            guard let me = self else { return }
            Task { @MainActor in me.refreshState(); me.refreshChat() }
        }
    }

    var activeCwd: String {
        if runTarget == "local" && !attachedPath.isEmpty { return attachedPath }
        if let p = projects.first(where: { $0.slug == selectedProject }), !p.path.isEmpty { return p.path }
        let h = NSHomeDirectory() + "/hive"
        return FileManager.default.fileExists(atPath: h) ? h : NSHomeDirectory()
    }

    nonisolated static func findCli(_ name: String, pathEnv: String) -> String? {
        let dirs = pathEnv.split(separator: ":").map(String.init) + ["\(NSHomeDirectory())/.local/bin", "/opt/homebrew/bin", "/usr/local/bin", "\(NSHomeDirectory())/.claude/local"]
        return dirs.map { ($0 as NSString).appendingPathComponent(name) }.first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    private nonisolated static let configLock = NSLock()
    private nonisolated(unsafe) static var configCache: [String: (mtime: Date, size: Int, json: [String: Any])] = [:]
    nonisolated static func invalidateConfig(_ name: String) { configLock.lock(); configCache.removeValue(forKey: name); configLock.unlock() }

    // One of Hive's small JSON files in ~/.config/hive (node, status, …), cached by mtime/size; empty when missing.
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

    // Where this Mac reaches Hive (the local server, or this node's P2P door) and the token that opens it.
    var node: (base: String, token: String)? {
        let j = Self.config("node")
        guard let srv = j["server"] as? String, let tok = j["token"] as? String else { return nil }
        return (srv.hasPrefix("http://127.0.0.1:8790") ? "http://127.0.0.1:8790" : "http://127.0.0.1:8791", tok)
    }

    func request(_ method: String, _ path: String, timeout: TimeInterval) -> URLRequest? {
        guard let n = node, let url = URL(string: n.base + path) else { return nil }
        var req = URLRequest(url: url, timeoutInterval: timeout)
        req.httpMethod = method; req.setValue("Bearer \(n.token)", forHTTPHeaderField: "Authorization")
        return req
    }

    func apiData(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15) async -> Data? {
        guard var req = request(method, path, timeout: timeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; return nil }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = try? JSONSerialization.data(withJSONObject: body) }
        let data: Data, resp: URLResponse
        do { (data, resp) = try await URLSession.shared.data(for: req) } catch {
            let code = (error as NSError).code
            if method == "GET" && [NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorCannotConnectToHost].contains(code) {
                try? await Task.sleep(nanoseconds: 250_000_000)
                do { (data, resp) = try await URLSession.shared.data(for: req) } catch { lastFailure = error.localizedDescription; return nil }
            } else { lastFailure = error.localizedDescription; return nil }
        }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
        if code == 200 { return data }
        let obj = try? JSONSerialization.jsonObject(with: data)
        let err = (obj as? [String: Any])?["error"] as? String ?? ""
        lastFailure = err.isEmpty ? "Hive Server answered \(code)." : err
        if !err.isEmpty { flash(err) }
        return nil
    }

    func api(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15) async -> Any? {
        guard let data = await apiData(method, path, body: body, timeout: timeout) else { return nil }
        return try? JSONSerialization.jsonObject(with: data)
    }

    func refreshAll() { refreshProviders(); refreshState(); refreshChat() }

    func applyAccounts(_ v: Any?) {
        guard let j = v as? [String: Any], let arr = j["accounts"] as? [[String: Any]] else { return }
        let list: [ProviderInfo] = arr.map { a in
            let l = a["login"] as? [String: Any] ?? [:]
            return ProviderInfo(
                id: a["id"] as? String ?? "", label: a["label"] as? String ?? "",
                installed: a["installed"] as? Bool ?? false, signedIn: a["signed_in"] as? Bool ?? false,
                isDefault: a["default"] as? Bool ?? false,
                defaultModel: a["default_model"] as? String ?? "", defaultEffort: a["default_effort"] as? String ?? "",
                detail: a["detail"] as? String ?? "",
                loginUrl: l["url"] as? String ?? "", loginCode: l["code"] as? String ?? "",
                loginError: l["error"] as? String ?? "", needsCode: l["needs_code"] as? Bool ?? false,
                pending: (l["state"] as? String) == "pending"
            )
        }
        providers = list
        if let effs = j["efforts"] as? [String: [String: [String]]] { modelEfforts = effs }
        selectInitialProvider()
    }

    private func selectInitialProvider() {
        if selectionLoaded && provider.isEmpty,
           let pick = providers.first(where: { $0.isDefault && $0.signedIn }) ?? providers.first(where: \.signedIn) { provider = pick.id }
    }

    func refreshProviders() {
        guard !pollingProviders else { return }
        pollingProviders = true
        Task {
            defer { pollingProviders = false }
            applyAccounts(await api("GET", "/api/accounts"))
            if let catalog = await api("GET", "/api/models") as? [String: [String]] { models = catalog }
        }
    }

    func refreshState() {
        guard !pollingState else { return }
        pollingState = true
        Task {
            defer { pollingState = false }
            let state = await api("GET", "/api/state?view=dashboard") as? [String: Any]
            noteConnection(state != nil)
            let applyRules: ([[String: Any]]) -> Void = { [self] rs in
                let next = rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map(RuleItem.parse)
                if next != rules { rules = next }
            }
            if let v = state {
                if let rs = v["rules"] as? [[String: Any]] { applyRules(rs) }
                if let ps = v["projects"] as? [[String: Any]] {
                    let next = ps.map { ProjectItem(slug: $0["slug"] as? String ?? "", title: ($0["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? ($0["slug"] as? String ?? ""), path: $0["path"] as? String ?? "") }
                    if next != projects { projects = next }
                }
                var agentMeta: [Int: (kind: String, model: String, effort: String)] = [:]
                let usageMap = (v["agents"] as? [[String: Any]] ?? []).reduce(into: [Int: Int]()) { acc, a in
                    guard let aid = (a["id"] as? NSNumber)?.intValue, aid > 0 else { return }
                    agentMeta[aid] = (a["kind"] as? String ?? "", a["model"] as? String ?? "", a["effort"] as? String ?? "")
                    guard let raw = a["usage"] as? String, let d = raw.data(using: .utf8),
                          let obj = try? JSONSerialization.jsonObject(with: d) as? [String: [String: Any]] else { return }
                    let sum = obj.values.reduce(0) { $0 + (($1["total"] as? NSNumber)?.intValue ?? 0) }
                    if sum > 0 { acc[aid] = sum }
                }
                if let ts = v["tasks"] as? [[String: Any]] {
                    let prevTok = Dictionary(tasks.map { ($0.id, $0.tokens) }, uniquingKeysWith: max)
                    let next = ts.map { r in
                        func summary(_ key: String) -> String { Self.summary(r[key] as? String ?? "") }
                        let ci = (r["context_inject"] as? [String: Any])
                            ?? ((r["context_inject"] as? String).flatMap { $0.data(using: .utf8) }.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] })
                            ?? [:]
                        let ciRules = ((ci["rule_ids"] ?? ci["rules"]) as? [Any])?.compactMap { ($0 as? NSNumber)?.intValue }.filter { $0 > 0 } ?? []
                        let tid = r["id"] as? Int ?? 0, aid = (r["agent_id"] as? NSNumber)?.intValue ?? 0
                        let rawTok = (r["tokens"] as? NSNumber)?.intValue
                            ?? (r["total_tokens"] as? NSNumber)?.intValue
                            ?? ((r["usage"] as? [String: Any])?["total"] as? NSNumber)?.intValue
                            ?? usageMap[aid] ?? 0
                        let tok = rawTok > 0 ? rawTok : (prevTok[tid] ?? 0)
                        return TaskItem(
                            id: tid, title: r["title"] as? String ?? "",
                            status: r["status"] as? String ?? "", project: r["project"] as? String ?? "",
                            need: summary("need"), updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                            sessionTitle: r["session_title"] as? String ?? "",
                            why: summary("why"), quote: summary("quote"), outcome: summary("outcome"),
                            progress: summary("progress"), lastLog: ["tool-item", "command"].contains(r["last_log_who"] as? String ?? "") ? "" : summary("last_log"),
                            lastLogWho: r["last_log_who"] as? String ?? "", mode: r["mode"] as? String ?? "", device: r["device"] as? String ?? "",
                            hasView: (r["has_view"] as? NSNumber)?.boolValue ?? false, viewRev: (r["view_rev"] as? NSNumber)?.int64Value ?? 0,
                            parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                            agentId: aid, agentRole: r["agent_role"] as? String ?? "",
                            agentKind: r["agent_kind"] as? String ?? "", agentName: r["agent_name"] as? String ?? "",
                            provider: (r["provider"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (r["agent_kind"] as? String ?? ""),
                            agentModel: (r["agent_model"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.model ?? ""),
                            agentEffort: (r["agent_effort"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.effort ?? ""),
                            toolCalls: (r["tool_calls"] as? NSNumber)?.intValue ?? 0, toolErrors: (r["tool_errors"] as? NSNumber)?.intValue ?? 0, tokens: tok,
                            checksPassed: (r["checks_passed"] as? NSNumber)?.intValue ?? 0, checksFailed: (r["checks_failed"] as? NSNumber)?.intValue ?? 0,
                            diffStat: (r["diff_stat"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                            contextInjectTrigger: ci["trigger"] as? String ?? "", contextInjectNote: ci["note"] as? String ?? "",
                            contextInjectRules: ciRules, contextInjectCount: (ci["count"] as? NSNumber)?.intValue ?? 0,
                            clarifyOptions: ((r["clarify"] as? [String: Any])?["options"] as? [[String: Any]] ?? []).enumerated().compactMap { i, o in
                                let lbl = o["label"] as? String ?? ""; return lbl.isEmpty ? nil : ClarifyOption(index: i, label: lbl, detail: o["detail"] as? String ?? "", recommended: (o["recommended"] as? Bool) ?? false)
                            },
                            needsIsError: r["needs_is_error"] as? Bool,
                            isSystemService: (r["is_system_service"] as? Bool) ?? false,
                            reviewedAt: (r["reviewed_at"] as? NSNumber)?.int64Value ?? 0,
                            checkedAt: (r["checked_at"] as? NSNumber)?.int64Value ?? 0,
                            checkedLogId: (r["checked_log_id"] as? NSNumber)?.intValue ?? 0,
                            unreadUpdates: (r["unread_updates"] as? NSNumber)?.intValue ?? 0
                        )
                    }
                    if next != tasks { tasks = next }
                    MacControlIndicator.shared.refreshDialogue()
                }
                if let rows = v["approvals"] as? [[String: Any]] {
                    let text = { (r: [String: Any], k: String) -> String in r[k] as? String ?? "" }
                    let next = rows.map { r in
                        let canAlways = (r["can_always_allow"] as? Bool) ?? (r["can_always_allow"] as? NSNumber).map { $0.intValue != 0 }
                        return ApprovalItem(id: text(r, "id"), taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, tool: text(r, "tool"), action: text(r, "action"),
                                            summary: text(r, "summary"), targetApp: text(r, "target_app"), targetUrl: text(r, "target_url"), status: text(r, "status"),
                                            taskTitle: text(r, "task_title"), detail: r["detail"] as? String, canAlwaysAllow: canAlways)
                    }.filter { $0.status == "pending" }
                    if next != approvals { approvals = next }
                }
                if let rows = v["auto_allows"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init)
                    if next != autoAllows { autoAllows = next }
                }
                if let rows = v["objects"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init)
                    if next != objects { objects = next }
                }
                if let rows = v["notes"] as? [[String: Any]] {
                    let next = mergeServerNotes(rows.map(ObjectItem.init))
                    if next != notes { notes = next }
                    saveNotesCache()
                    if hasPendingOfflineNotes() { Task { await flushOfflineNotes() } }
                }
                if let rows = v["nudges"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init).filter { !busyNudgeIds.contains($0.id) }
                    if next != nudges { nudges = next }
                }
                if let lp = v["life_planner"] as? [String: Any] {
                    let next = LifePlannerState(lp)
                    if next != lifePlanner {
                        let refreshPlan = lifeViewTab == "plan" && (next.generatedAt != lifePlanner.generatedAt || next.running != lifePlanner.running)
                        lifePlanner = next
                        if refreshPlan { lifeViewRev += 1 }
                    }
                }
                if let rows = v["apps"] as? [[String: Any]] {
                    let next = rows.map(AppItem.init)
                    if next != apps { apps = next }
                }
                if let ns = v["nodes"] as? [[String: Any]] {
                    let next = ns.map { d -> NodeItem in
                        let meta = (d["meta"] as? String).flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
                        return NodeItem(id: d["id"] as? String ?? "", name: d["name"] as? String ?? "", kind: d["kind"] as? String ?? "", seen: (d["seen"] as? NSNumber)?.int64Value ?? 0, engine: meta?["engine"] as? String ?? "")
                    }
                    if next != nodes { nodes = next }
                }
                if let ao = v["always_on_agents"] as? [[String: Any]] {
                    let next = ao.map(AlwaysOnAgent.init).filter { !$0.id.isEmpty }
                    if next != alwaysOnAgents { alwaysOnAgents = next }
                }
                let nextPlanning = (v["planning"] as? Bool) ?? false
                if nextPlanning != planning { planning = nextPlanning }
                let nextPlanningFolders = Set((v["planning_folders"] as? [String]) ?? [])
                if nextPlanningFolders != planningFolders { planningFolders = nextPlanningFolders }
                now = (v["now"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000)
            }
            if (page == .rules || searching), (state?["rules"] as? [[String: Any]]) == nil, let rs = await api("GET", "/api/rules") as? [[String: Any]] { applyRules(rs) }
            if page == .knowledge || searching, let m = await api("GET", "/api/memory") as? [String: Any] {
                var next: [Fact] = []
                for (sec, title) in [("profile", "Facts"), ("contacts", "Contacts"), ("playbooks", "Playbooks")] {
                    for r in m[sec] as? [[String: Any]] ?? [] {
                        // The app's own saved model choice isn't knowledge.
                        if sec == "profile", let k = r["key"] as? String, k == "chat.selection" || k.hasPrefix("ledger:") { continue }
                        let text = { (k: String) -> String? in (r[k] as? String).flatMap { $0.isEmpty ? nil : $0 } }
                        let key: String = text("key")?.replacingOccurrences(of: "_", with: " ") ?? text("name") ?? text("title") ?? text("host") ?? ""
                        let value: String = text("value") ?? text("steps") ?? ["relation", "email", "phone", "org", "notes"].compactMap(text).joined(separator: " · ")
                        let grp: String = sec == "contacts" ? (text("org") ?? text("relation") ?? "Other") : (sec == "playbooks" ? (text("host") ?? "") : "")
                        next.append(Fact(id: next.count, memId: (r["id"] as? NSNumber)?.intValue ?? 0, section: title, key: key, value: value, group: grp, origin: DataOrigin(r["origin"] as? [String: Any]),
                                         category: text("category") ?? "", exposures: (r["exposures"] as? NSNumber)?.intValue ?? 0, acks: (r["acks"] as? NSNumber)?.intValue ?? 0))
                    }
                }
                if next != facts { facts = next }
            }
            if page == .knowledge {
                refreshMacPasswordStatus()
                if let c = await api("GET", "/api/credentials") as? [String: Any], let rows = c["credentials"] as? [[String: Any]] {
                    let next = rows.map(SavedCredential.init)
                    if next != credentials { credentials = next }
                }
            }
            if page == .rules || page == .knowledge, let h = await api("GET", "/api/knowledge/health") as? [String: Any] {
                let parsed = KnowledgeHealth.parse(h)
                if parsed != knowledgeHealth { knowledgeHealth = parsed }
            }
            if page == .accounts { applyAccounts(await api("GET", "/api/accounts")) }
            if models.isEmpty || providers.allSatisfy({ $0.defaultModel.isEmpty }) { refreshProviders() }
        }
    }

    // Offline only after two misses in a row, so one slow poll never flashes the banner. The daemon's status file adds
    // the server address, its own error, and whether macOS dropped Accessibility or Screen Recording (often after an update).
    private func noteConnection(_ ok: Bool) {
        let st = Self.config("status")
        stateFailures = ok ? 0 : stateFailures + 1
        if (stateFailures < 3) != serverOnline { serverOnline = stateFailures < 3 }
        let address = (st["server"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? Self.config("node")["server"] as? String ?? ""
        if address != serverAddress { serverAddress = address }
        let daemonError = (st["online"] as? Bool) == false ? st["error"] as? String ?? "" : ""
        let error = ok ? "" : daemonError.isEmpty ? lastFailure : daemonError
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

    func applyLog(target: Int?, folder: String) {
        var next = Self.entries(rawRows, inTask: target != nil)
        let pending = pendingMessages.filter { $0.target == target && $0.folder == folder }
        for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text)) }
        if next != log { log = next }
        let newest = pending.last?.id ?? (rawRows.last?["id"] as? Int ?? next.count)
        if newest != latestRowId { latestRowId = newest }
    }

    func cacheLog(_ tid: Int, _ rows: [[String: Any]]) {
        guard tid > 0, !rows.isEmpty else { return }
        logCache[tid] = rows.count > 200 ? Array(rows.suffix(200)) : rows
        logCacheOrder.removeAll { $0 == tid }
        logCacheOrder.append(tid)
        while logCacheOrder.count > 16 {
            let old = logCacheOrder.removeFirst()
            logCache.removeValue(forKey: old)
        }
    }

    func resetRemoteChat(keepCached tid: Int? = nil) {
        if let prev = rawTarget, !rawRows.isEmpty { cacheLog(prev, rawRows) }
        rawLocalActive = false; rawLocalOffset = 0; subagents = []; inspectedSubagent = nil; subagentLog = []; loadingSubagent = false
        hasOlder = false; loadingOlder = false; loadingChat = false; chatError = ""; latestRowId = 0; direct = false; loadedTask = nil
        if let tid, focusLogId == 0, let cached = logCache[tid], !cached.isEmpty {
            rawRows = cached; rawTarget = tid; rawActive = true
        } else {
            rawRows = []; rawActive = false; rawTarget = nil
        }
        applyLog(target: selectedChat, folder: chatFolder)
    }

    var chatFolder: String { runTarget == "local" ? activeCwd : "" }
    var chatFolderQuery: String {
        let encoded = chatFolder.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
        return encoded.isEmpty ? "" : "&folder=\(encoded)"
    }

    func refreshChat() {
        let target = selectedChat, folder = chatFolder, folderQuery = chatFolderQuery
        if direct || local != nil { return }
        if let busy = pollingChat, busy == target { return }
        pollingChat = .some(target)
        let isInitial = !rawActive || rawTarget != target || rawRows.isEmpty
        if isInitial { loadingChat = true; chatError = "" }
        let after = (rawActive && rawTarget == target) ? (rawRows.last?["id"] as? Int ?? 0) : 0
        let agentName = target.flatMap { id in tasks.first { $0.id == id }?.agentName } ?? ""
        let tryLocal = target != nil && (after == 0 || rawLocalActive)
            && ["antigravity:", "claude:", "codex:"].contains(where: { agentName.hasPrefix($0) })
        let prevOffset = (rawLocalActive && rawTarget == target) ? rawLocalOffset : 0
        Task {
            defer {
                if let busy = pollingChat, busy == target { pollingChat = nil }
                if selectedChat == target { loadingChat = false }
            }
            var got: [[String: Any]]? = nil
            var serverHasOlder: Bool? = nil
            var usedLocal = false, nextOffset: UInt64 = prevOffset, resetLocal = false
            if let tid = target, tryLocal {
                let bin = Self.hiveBin
                let rawOut = await Task.detached(priority: .userInitiated) {
                    Self.runSync(bin, ["transcript", agentName, "\(after)", "\(tid)", "\(prevOffset)"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: false).1
                }.value
                if let obj = (try? JSONSerialization.jsonObject(with: Data(rawOut.utf8))) as? [String: Any],
                   obj["found"] as? Bool == true, let rows = obj["rows"] as? [[String: Any]] {
                    let off = (obj["offset"] as? NSNumber)?.uint64Value ?? 0
                    usedLocal = true; nextOffset = off; resetLocal = off < prevOffset || after == 0
                    got = rows
                }
            }
            let wantAround = (target != nil && focusLogId > 0 && !rawRows.contains(where: { ($0["id"] as? Int) == focusLogId })) ? focusLogId : 0
            if !usedLocal, let tid = target,
               let resp = await api("GET", wantAround > 0 ? "/api/tasks/\(tid)?session=1&around=\(wantAround)" : "/api/tasks/\(tid)?session=1&after=\(after)", timeout: 30) as? [String: Any] {
                got = resp["log"] as? [[String: Any]]
                serverHasOlder = resp["has_older"] as? Bool
                let subs = (resp["subagents"] as? [[String: Any]] ?? []).map(SubagentItem.init)
                if selectedChat == tid && subs != subagents { subagents = subs }
                if selectedChat == tid, let r = resp["task"] as? [String: Any], !tasks.contains(where: { $0.id == tid }) {
                    loadedTask = TaskItem(
                        id: tid, title: r["title"] as? String ?? "", status: r["status"] as? String ?? "",
                        project: r["project"] as? String ?? "", need: r["need"] as? String ?? "",
                        updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                        sessionTitle: r["session_title"] as? String ?? "", why: r["why"] as? String ?? "",
                        quote: r["quote"] as? String ?? "", outcome: r["outcome"] as? String ?? "",
                        progress: r["progress"] as? String ?? "", mode: r["mode"] as? String ?? "",
                        hasView: (r["has_view"] as? NSNumber)?.boolValue ?? false,
                        parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                        agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0,
                        agentRole: r["agent_role"] as? String ?? "", agentKind: r["agent_kind"] as? String ?? "",
                        agentName: r["agent_name"] as? String ?? ""
                    )
                }
                if selectedChat == tid && inspectedSubagent != nil { refreshInspectedSubagent() }
                if let tok = ((resp["usage"] as? [String: Any])?["total"] as? NSNumber)?.intValue, tok > 0,
                   let idx = tasks.firstIndex(where: { $0.id == tid }), tok > tasks[idx].tokens {
                    tasks[idx].tokens = tok
                }
            } else if target == nil {
                got = after > 0
                    ? await api("GET", "/api/orchestrator?after=\(after)\(folderQuery)") as? [[String: Any]]
                    : await api("GET", "/api/orchestrator?page=recent\(folderQuery)") as? [[String: Any]]
            }
            guard selectedChat == target && chatFolder == folder && !direct else { return }
            if let rows = got {
                chatError = ""
                if usedLocal { rawLocalActive = true; rawLocalOffset = nextOffset }
                if !rawActive || rawTarget != target || after == 0 || resetLocal || wantAround > 0 {
                    rawRows = rows; rawTarget = target; rawActive = true
                    hasOlder = serverHasOlder ?? (target == nil && rows.count >= 25)
                } else if !rows.isEmpty {
                    let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                    rawRows.append(contentsOf: rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true })
                }
                if let tid = target, wantAround == 0 { cacheLog(tid, rawRows) }
                pendingMessages.removeAll { $0.sent && $0.target == target && $0.folder == folder }
                applyLog(target: target, folder: folder)
            } else if rawRows.isEmpty {
                chatError = lastFailure.isEmpty ? "Couldn’t load session history." : lastFailure
            }
        }
    }

    func loadOlder() {
        guard hasOlder && !loadingOlder,
              let oldest = rawRows.first?["id"] as? Int, oldest > 0 else { return }
        let target = selectedChat, folder = chatFolder, folderQuery = chatFolderQuery
        loadingOlder = true
        Task {
            defer { loadingOlder = false }
            if let tid = target {
                if let resp = await api("GET", "/api/tasks/\(tid)?session=1&before=\(oldest)&tail=120", timeout: 30) as? [String: Any],
                   let rows = resp["log"] as? [[String: Any]], selectedChat == tid {
                    hasOlder = (resp["has_older"] as? Bool) ?? false
                    if !rows.isEmpty {
                        let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                        let fresh = rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }
                        rawRows.insert(contentsOf: fresh, at: 0)
                        applyLog(target: tid, folder: folder)
                    }
                }
            } else if let rows = await api("GET", "/api/orchestrator?page=recent&before=\(oldest)\(folderQuery)") as? [[String: Any]],
               selectedChat == nil && chatFolder == folder {
                hasOlder = rows.count >= 25
                if !rows.isEmpty {
                    let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                    let fresh = rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }
                    rawRows.insert(contentsOf: fresh, at: 0)
                    applyLog(target: nil, folder: folder)
                }
            }
        }
    }

    nonisolated static func stripTrailingEndTurn(_ text: String) -> String {
        let s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard s.hasSuffix("}") else { return s }
        var idx = s.endIndex
        while let open = s[..<idx].lastIndex(of: "{") {
            let tail = String(s[open...])
            if tail.contains("\"done\""), let d = tail.data(using: .utf8),
               let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any], o["done"] is Bool {
                return String(s[..<open]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            idx = open
        }
        return s
    }
    func isDoneReviewed(_ t: TaskItem) -> Bool { t.status != "done" || max(t.reviewedAt, reviewedDone[t.id] ?? 0) >= t.updated }
    func markReviewed(_ t: TaskItem) {
        let target = max(max(t.reviewedAt, reviewedDone[t.id] ?? 0), max(t.updated, 1))
        reviewedDone[t.id] = target
        Task { _ = await api("POST", "/api/tasks/\(t.id)/review", body: ["reviewed": true]); refreshState() }
    }

    nonisolated static func summary(_ text: String) -> String {
        if text.range(of: "\\{\\s*\"", options: .regularExpression) != nil { return "" }
        return text.hasPrefix("[working] ") ? String(text.dropFirst(10)) : text
    }

    nonisolated static func liveActivity(who: String, text: String, progress: String) -> String {
        func compact(_ s: String) -> String {
            s.replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let cleaned = compact(text)
        let line: String
        switch who {
        case "thinking":
            line = cleaned.isEmpty ? "" : "Thinking: \(cleaned)"
        case "tool-item":
            if let v = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any], !v.isEmpty {
                line = "Running: \(stepDetail(v).label)"
            } else {
                line = cleaned
            }
        case "command":
            let first = text.split(separator: "\n").first.map(String.init) ?? ""
            line = compact(first).isEmpty ? "" : "Running: \(compact(first))"
        default:
            line = cleaned
        }
        let chosen = line.isEmpty ? compact(progress) : line
        return chosen.count > 160 ? String(chosen.prefix(159)) + "…" : chosen
    }

    var activeChatStatus: String {
        guard let tid = selectedChat, let t = tasks.first(where: { $0.id == tid && $0.status == "working" }) else { return "" }
        return Self.liveActivity(who: t.lastLogWho, text: t.lastLog, progress: t.progress)
    }

    nonisolated static func stepDetail(_ v: [String: Any]) -> (label: String, detail: String) {
        let name = v["tool"] as? String ?? v["command"] as? String ?? v["type"] as? String ?? ""
        var argSummary = ""
        var parts: [String] = []
        if let args = v["arguments"] as? [String: Any], !args.isEmpty {
            let pairs = args.keys.sorted().compactMap { k -> String? in
                guard let val = args[k] else { return nil }
                let s = "\(val)".replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespaces)
                return s.isEmpty ? nil : "\(k)=\(s.prefix(40))"
            }
            if !pairs.isEmpty { argSummary = "(\(pairs.prefix(3).joined(separator: ", ")))" }
            if let d = try? JSONSerialization.data(withJSONObject: args, options: [.sortedKeys]),
               let j = String(data: d, encoding: .utf8), j != "{}" {
                parts.append("Args: \(String(j.prefix(400)))")
            }
        }
        let status = v["status"] as? String ?? ""
        let outText = (v["output"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !outText.isEmpty { parts.append("Output:\n\(String(outText.prefix(800)))") }
        let suffix = status == "failed" ? " · failed" : status == "inProgress" ? " · running" : ""
        let rawLabel = "\(name)\(argSummary)"
        let label = String(rawLabel.split(separator: "\n").first ?? "").prefix(130) + suffix
        return (String(label), parts.joined(separator: "\n"))
    }

    // What people read: internals dropped, each tool call one short step with expandable details, and on Hive's own chat a task's update carries that task's name.
    nonisolated static func entries(_ rows: [[String: Any]], inTask: Bool) -> [ChatEntry] {
        var out: [ChatEntry] = [], calls: [String: Int] = [:]
        for row in rows {
            let who = row["who"] as? String ?? "", raw = row["text"] as? String ?? ""
            var text = raw.replacingOccurrences(of: "<!--[\\s\\S]*?-->", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            if who == "agent" { text = stripTrailingEndTurn(text) }
            if hidden.contains(who) || text.isEmpty { continue }
            if ["progress", "agent", "done", "needs you"].contains(who) && text.hasPrefix("{") && summary(text).isEmpty { continue }
            if who == "agent", let prev = out.last, prev.who == "agent", prev.text == text { continue }
            // These worker summaries repeat the detailed done/needs message in the task chat.
            // Older summaries may also contain the entire task brief as their title.
            if inTask && who == "worker" && text.range(of: "^Task #\\d+ \\([\\s\\S]*\\) (?:needs owner|done):", options: .regularExpression) != nil { continue }
            let rowId = (row["id"] as? Int) ?? (out.count + 1)
            guard ["tool-item", "tool", "gate", "image", "command", "subagent", "files"].contains(who) else {
                var e = ChatEntry(id: rowId, who: who, text: text)
                if !inTask, let tid = row["task_id"] as? Int, tid > 0 {
                    let title = row["task_title"] as? String ?? "", lead = "Task #\(tid) (\(title)) "
                    if e.text.hasPrefix(lead) { e.text = String(e.text.dropFirst(lead.count)) }
                    if e.text.hasPrefix("done: ") { e.text = String(e.text.dropFirst(6)); e.who = "done" }
                    e.task = tid; e.tag = title.isEmpty ? "Task #\(tid)" : title
                }
                out.append(e); continue
            }
            if who == "files" {
                let (label, detail) = formatFilesStep(text)
                if !label.isEmpty { out.append(ChatEntry(id: rowId, who: "tool", text: label, detail: detail)) }
                continue
            }
            if who == "subagent" {
                let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
                let name = (v["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Subagent"
                let st = v["status"] as? String ?? ""
                let det = [v["prompt"] as? String, v["summary"] as? String].compactMap { $0?.isEmpty == false ? $0 : nil }.joined(separator: "\n\n")
                out.append(ChatEntry(id: rowId, who: "tool", text: st.isEmpty ? "Subagent · \(name)" : "Subagent · \(name) · \(st)", detail: det))
                continue
            }
            if who == "command" {
                let first = String(text.split(separator: "\n").first ?? "").prefix(120)
                let rest = text.contains("\n") ? String(text.dropFirst(first.count)).trimmingCharacters(in: .whitespacesAndNewlines) : ""
                out.append(ChatEntry(id: rowId, who: "tool", text: String(first), detail: String(rest.prefix(800))))
                continue
            }
            let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
            let (label, detail) = v.isEmpty ? (String(text.split(separator: "\n").first ?? "").prefix(120) + "", "") : stepDetail(v)
            if label.hasPrefix("{") && summary(label).isEmpty { continue }
            if who == "tool-item", let key = v["id"].map({ "\($0)" }) {
                if let at = calls[key] { out[at].text = label; out[at].detail = detail; continue }
                calls[key] = out.count
            }
            out.append(ChatEntry(id: rowId, who: "tool", text: label, detail: detail))
        }
        return out
    }

    nonisolated static func formatFilesStep(_ text: String) -> (String, String) {
        let tail: (String) -> String = { p in
            let segs = p.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init)
            return segs.count >= 2 ? "\(segs[segs.count - 2])/\(segs[segs.count - 1])" : (segs.last ?? p)
        }
        if text.hasPrefix("{"), let v = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] {
            if let changes = v["changes"] as? [[String: Any]], !changes.isEmpty {
                let labels = changes.prefix(6).compactMap { ch -> String? in
                    guard let p = ch["path"] as? String, !p.isEmpty else { return nil }
                    let verb = switch (ch["kind"] as? String ?? "").lowercased() {
                    case "add", "create", "created": "Created"
                    case "delete", "remove", "deleted": "Deleted"
                    case "move", "rename", "renamed": "Moved"
                    default: "Updated"
                    }
                    return "\(verb) \(tail(p))"
                }
                let paths = changes.compactMap { $0["path"] as? String }.filter { !$0.isEmpty }
                let more = changes.count > 6 ? " (+\(changes.count - 6) more)" : ""
                return (labels.isEmpty ? "" : labels.joined(separator: ", ") + more, paths.joined(separator: "\n"))
            }
            if let p = (v["path"] ?? v["file_path"]) as? String, !p.isEmpty { return ("Updated \(tail(p))", p) }
            return ("", "")
        }
        let first = String(text.split(separator: "\n").first ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if first.hasPrefix("/") || first.hasPrefix("~") { return ("Updated \(tail(first))", first) }
        return (String(first.prefix(130)), "")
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
extension IdeStore {
    var allTasks: [TaskItem] { tasks + localSessions.values.map(\.task) }
    var sessions: [BoardSession] { BoardSession.grouped(allTasks) }
    var task: TaskItem? { selectedChat.flatMap { id in localSessions[id]?.task ?? tasks.first { $0.id == id } ?? (loadedTask?.id == id ? loadedTask : nil) } }
    var inFolder: Bool { page == .chat && runTarget == "local" }
    var folderTitle: String { (activeCwd as NSString).lastPathComponent }
    var tccNotice: Bool { (tccStale || tccMissing) && !tccDismissed }
    func sourceLabel(_ id: Int) -> String {
        if let local { return providers.first { $0.id == local.provider }?.label ?? local.provider.capitalized }
        return (id > 0 ? tasks.first { $0.id == id } : task)?.sourceLabel ?? "Orchestrator"
    }
    var waiting: Bool {
        if selectedChat != nil { return task?.status == "working" }
        if direct { return false }
        if chatFolder.isEmpty { return planning }
        return planningFolders.contains(chatFolder)
    }
    // Clean display name for a rule scope: Global, ~/folder/sub, or non-folder scope (site:…, app:…, node:…).
    static func scopeName(_ scope: String) -> String {
        if scope.isEmpty { return "Global" }
        guard scope.hasPrefix("folder:") else { return scope }
        let p = String(scope.dropFirst(7))
        let parts = p.split(separator: "/", omittingEmptySubsequences: true)
        if parts.count >= 3 && (parts[0] == "Users" || parts[0] == "home") {
            return "~/" + parts.dropFirst(2).joined(separator: "/")
        }
        return (p as NSString).abbreviatingWithTildeInPath
    }
    // Group subfolder rules cleanly under their top-level repo folder pill (e.g. ~/agenticaiuw/hub -> ~/agenticaiuw).
    static func rootScope(_ scope: String) -> String {
        guard scope.hasPrefix("folder:") else { return scope }
        let p = String(scope.dropFirst(7))
        let parts = p.split(separator: "/", omittingEmptySubsequences: true)
        if parts.count >= 3 && (parts[0] == "Users" || parts[0] == "home") {
            return "folder:/\(parts[0])/\(parts[1])/\(parts[2])"
        }
        return scope
    }
}
