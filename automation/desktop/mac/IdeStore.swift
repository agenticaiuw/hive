import AppKit
import Foundation
import SwiftUI
import UserNotifications
// MARK: - IdeStore
@MainActor
final class IdeStore: ObservableObject {
    static let shared = IdeStore()
    nonisolated static let pending: Set<String> = ["open", "queued", "idle", "waiting_on"]
    nonisolated static let active: Set<String> = ["working", "open", "queued", "idle", "waiting_on"]
    nonisolated static let hidden: Set<String> = ["orchestrator", "orchestrator input", "session configuration", "model input", "tool result", "monitor", "context", "check", "diff", "handoff", "state", "lease", "heartbeat"]
    @Published var searching = false
    @Published var macUpdateAvailable = false; @Published var macUpdateStaged = false; @Published var macUpdateNeedsRestart = false; @Published var macUpdateInstalling = false
    @Published var macUpdateDetail = ""; var applyingUpdateRestart = false
    var powerObserversInstalled = false
    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var loadedTask: TaskItem? = nil
    @Published var nodes: [NodeItem] = []
    @Published var now: Int64 = 0
    @Published var planning = false
    @Published var planningFolders: Set<String> = []
    @Published var rules: [RuleItem] = []
    @Published var proposedRulesCount = 0; @Published var triageClustersCount = 0
    @Published var facts: [Fact] = []
    @Published var credentials: [SavedCredential] = []
    @Published var macPasswordSaved = false
    @Published var objects: [ObjectItem] = []
    @Published var reconnecting = false
    @Published private var remoteSubagents: [SubagentItem] = []
    let derivedCache = IdeDerivedCache()
    @Published var olderDoneTasksByProject: [String: [TaskItem]] = [:]; @Published var loadingOlderDone: Set<String> = []; @Published var olderDoneHasMore: [String: Bool] = [:]
    var olderDoneNextBefore: [String: Int64] = [:]; var olderDoneTotalByProject: [String: Int] = [:]
    func children(of parent: TaskItem) -> [TaskItem] {
        let ids = Set(tasks.lazy.filter { $0.groupKey == parent.groupKey }.map(\.id))
        return tasks.filter { $0.status != "dropped" && ids.contains($0.parentTaskId) }
    }
    nonisolated static func sanitizedSubagent(_ sub: SubagentItem) -> SubagentItem {
        let st = sub.status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard st == "needs", !sub.hasPendingApproval, !sub.needsIsError, !sub.humanRequired,
              sub.why.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              sub.need.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              sub.needsKind != "parent", sub.needsKind != "harness" else { return sub }
        return SubagentItem(id: sub.id, kind: sub.kind, name: sub.name, status: sub.status, prompt: sub.prompt, summary: sub.summary, activity: sub.activity, device: sub.device, model: sub.model, effort: sub.effort, taskId: sub.taskId, updated: sub.updated, hasHistory: sub.hasHistory, needsKind: "paused", needsIsError: sub.needsIsError, why: sub.why, need: sub.need, humanRequired: false, hasPendingApproval: false, targetTaskIds: sub.targetTaskIds)
    }
    var subagents: [SubagentItem] { computeCachedSubagents(remote: remoteSubagents) }
    enum RightPanelTab: String, Equatable { case subagents, files, changes, browser, terminal }
    @Published var rightPanelOpen = false {
        didSet {
            if !rightPanelOpen && rightPanelFullscreen { rightPanelFullscreen = false }
            guard !syncingRightPanelOpen else { return }
            let scope = Self.normalizedRightPanelScope(rightPanelScopeKey)
            rightPanelOpenByScope[scope] = rightPanelOpen
            defaults.set(rightPanelOpen, forKey: Self.rightPanelOpenStorageKey(for: scope))
            defaults.set(rightPanelOpen, forKey: "hive.rightPanelOpen")
        }
    }
    @Published var rightPanelOpenByScope: [String: Bool] = [:]; var syncingRightPanelOpen = false
    @Published var rightPanelFullscreen = false
    @Published var rightPanelWidth: CGFloat = 420
    @Published var rightPanelTab: RightPanelTab = .subagents {
        didSet {
            defaults.set(rightPanelTab.rawValue, forKey: "hive.rightPanelTab")
            if !syncingRightPanelTab { syncRightPanelTabFromLegacy(rightPanelTab) }
        }
    }
    @Published var rightPanelScopeKey = "global"
    @Published var rightPanelTabsByScope: [String: [RightPanelTabItem]] = [:]
    @Published var activeRightPanelTabIdByScope: [String: String] = [:]
    var rightPanelFileModelsByTab: [String: FileViewerModel] = [:]
    var syncingRightPanelTab = false
    @Published var workspaceRouteNavSeq = 0
    var workspaceRouteNavTarget = ""
    @Published var rightPanelShowFilesList = false
    @Published var rightPanelProjectFiles: [ProjectFileEntry] = []
    @Published var rightPanelProjectArtifacts: [ProjectFileEntry] = []
    @Published var rightPanelLoadingFiles = false
    @Published var rightPanelFilesSlug = ""
    @Published var rightPanelQuickOpen = false
    @Published var rightPanelBrowserURL = ""
    let rightPanelFileModel = FileViewerModel()
    @Published var inspectedSubagent: SubagentItem? = nil
    var inspectedSubagentParentTaskId: Int = 0
    @Published var subagentLog: [ChatEntry] = []
    @Published var loadingSubagent = false
    var refreshingInspectedSubagent = false
    var seenOwnerWaitingKeys: Set<String> = []
    var seededOwnerWaitingNotifications = false
    var pendingInspectSubagentId: String? = nil
    @Published var notificationNavSeq = 0
    var notificationNavTaskId = 0
    var notificationNavSubagentId = ""
    @Published var agentNavSeq = 0
    var agentNavTaskId = 0
    func openAgentView(forTaskId tid: Int) {
        guard tid > 0 else { return }
        agentNavTaskId = tid
        agentNavSeq += 1
    }
    @Published var openTaskOverlaySeq = 0
    @Published var openTaskOverlayId = 0
    func requestOpenTaskOverlay(_ id: Int) {
        guard id > 0 else { return }
        openTaskOverlayId = id
        openTaskOverlaySeq &+= 1
    }
    @Published var taskOutcomes: [Int: TaskOutcomeDetail] = [:]
    @Published var lastOpenedTaskBySession: [String: Int] = [:]; @Published var activeOutcomeTaskId: Int? = nil
    @Published var selectedClarifyOption: ClarifyOption? = nil; @Published var answeredClarifyKey: String? = nil
    @Published var structuredReviewValues: [Int: [String: String]] = [:]
    @Published var detachedClarifyTaskIds: Set<Int> = []
    @Published var structuredReviewAttemptedIds: Set<Int> = []
    var optimisticReadAt: [Int: (ts: Int64, at: Int64)] = [:], optimisticUnreadAt: [Int: Int64] = [:], optimisticProjectReadAllAt: [String: (ts: Int64, at: Int64)] = [:]
    var optimisticClearedWaiting: [Int: (baseUpdated: Int64, at: Int64, gen: Int)] = [:]
    var optimisticDecidedApprovals: [String: (at: Int64, gen: Int)] = [:]
    var stateMutationGen = 0
    var stateRefreshQueued = false
    @Published var loadingTaskOutcomes: Set<Int> = []
    @Published var taskOutcomeErrors: Set<Int> = []
    var outcomePrefetchQueue: [Int] = [], activeOutcomePrefetches: Set<Int> = [], explicitOutcomeRequests: Set<Int> = []
    @Published var pendingRetire: (id: Int, title: String)? = nil
    @Published var pendingArchiveProject: (slug: String, title: String, hasTasks: Bool)? = nil
    @Published var lastArchivedProjectSlug = ""
    @Published var archivedProjectSeq = 0
    @Published var pendingRename: TaskItem? = nil
    @Published var renameDraft = ""
    @Published var replyTargets: [ReplyTargetChip] = []
    @Published var queuedMessages: [QueuedMessageItem] = []
    @Published var ttsSpeaking: Bool = false
    @Published var ttsLabel: String = ""
    @Published var ttsStatus = TtsStatusInfo()
    @Published var ttsInstallingLocal = false
    @Published var pendingTtsDownload: PendingTtsDownload? = nil
    var ttsAllowSystemVoiceSession = false
    var ttsSessionSeq: Int = 0
    var ttsWorkTask: Task<Void, Never>? = nil
    var ttsLocalProc: Process? = nil
    @Published var kbViewRev: Int64 = 0
    var uiDrafts: [String: String] = [:]
    var uiDraftTimestamps: [String: Int64] = [:]
    @Published var activeTaskDraftId: Int? = nil
    var dirtyDraftKeys: Set<String> = []
    var knownServerDraftKeys: Set<String> = []
    var pendingViewState: [String: [String: Any]] = [:]
    var pendingViewStateSeq: [String: Int] = [:]
    var flushingViewState = Set<String>()
    @Published var draftFiles: [String: [URL]] = [:]
    var draftSaveTasks: [String: Task<Void, Never>] = [:]
    var suppressingDraftSave = false
    @Published var draftSyncRev: Int = 0
    var draftExternalSeq: Int = 0
    var suppressingInputNotify = false
    var stateEtag = ""
    private var lastNowPublish: Date = .distantPast
    var kbViewTab = "people"
    @Published var kbFocusTarget = ""
    @Published var settingsOverlay: SettingsOverlay? = nil
    @Published var expandSavedLogins = false
    @Published var settingsTab = "general"
    @Published var idea = ""
    var lastCalendarSync: Date = .distantPast
    @Published var apps: [AppItem] = []
    @Published var market: [AppItem]? = nil
    @Published var harnesses: [HarnessItem] = []
    @Published var approvals: [ApprovalItem] = [] { didSet { if approvals != oldValue { ApprovalHUD.shared.update(approvals) } } }
    @Published var approvalPolicies: [ApprovalPolicyItem] = []
    @Published var buildNote = ""
    @Published var buildChanges: [String] = []
    var attachedPath = ""
    var transferredWorkspaces: [String: String] = [:]
    @Published var localSessions: [Int: LocalSession] = [:] { didSet { derivedCache.localRev &+= 1 } }
    var local: LocalSession? { selectedChat.flatMap { localSessions[$0] } }
    nonisolated static func isVmConnected(nodeServer: String, statusServer: String, serverOnline: Bool, nodes: [NodeItem], now: Int64) -> Bool {
        guard serverOnline else { return false }
        if nodeServer.hasPrefix("https://") || statusServer.hasPrefix("https://") { return true }
        return nodes.contains { $0.kind == "vm" && $0.isOnline(now: now) }
    }
    var vmConnected: Bool {
        Self.isVmConnected(nodeServer: Self.config("node")["server"] as? String ?? "", statusServer: serverAddress, serverOnline: serverOnline, nodes: nodes, now: now)
    }
    enum SessionTab: String { case workspace, tasks, activity }
    @Published var direct = false      // writing the first message of a new Direct Session
    @Published var sessionTab: SessionTab = .workspace
    var dashboard: Bool {
        get { sessionTab != .activity }
        set { sessionTab = newValue ? .workspace : .activity }
    }
    @Published var page = Page.agents
    @Published var providers: [ProviderInfo] = [
        .init(id: "codex", label: "Codex", detail: "Checking…"),
        .init(id: "claude", label: "Claude Code", detail: "Checking…"),
        .init(id: "antigravity", label: "Antigravity", detail: "Checking…"),
    ]
    @Published var quotas: [String: ProviderQuota] = [:]
    @Published var loadingQuotas = false
    @Published var activeAppSlug: String? = nil
    @Published var authCodes: [String: String] = [:]
    var input = "" {
        didSet {
            guard !suppressingDraftSave, input != oldValue else { return }
            saveDraft(sessionDraftKey, input)
            if !suppressingInputNotify {
                let emptyFlip = input.isEmpty != oldValue.isEmpty
                    || input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != oldValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                if emptyFlip || Self.inlineTokenSignature(input) != Self.inlineTokenSignature(oldValue) { draftSyncRev &+= 1 }
            }
        }
    }
    var draftDefaultsPersistWork: DispatchWorkItem?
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
    @Published var log: [ChatEntry] = []
    @Published var loadingChat = false
    @Published var chatError = ""
    @Published var hasOlder = false
    @Published var loadingOlder = false
    @Published var latestRowId = 0
    @Published var focusLogId = 0
    @Published var ownerSendRevision = 0
    var logCache: [Int: [[String: Any]]] = [:]
    var logHasOlderCache: [Int: Bool] = [:]
    var logCacheOrder: [Int] = []
    @Published var connectingHarnesses = false
    @Published var connectResult = ""         // what the last Connect did, shown beside the button on Devices and Accounts
    @Published var connectFailed = false
    @Published var pairTicket = ""
    @Published var composer = ""
    @Published var statusNote = ""
    @Published var termInput = ""
    @Published var termLog = ""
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
    @Published var autonomyMode = "standard"
    @Published var startingLocal = false
    @Published var localAgySignedIn = true; @Published var signingInLocalAgy = false; @Published var retryingExternalWakes = false

    @Published var searchResult = ""
    var sendQueue: Task<Void, Never>?
    var marketQuery = ""

    private var timer: Timer?
    private var stateFailures = 0
    var lastFailure = ""; var lastApiFailureWasTransient = false
    var appBuild = 0
    var privacyPane = "Privacy_Accessibility"
    private(set) var loginPath: String
    private var pollingState = false
    private var pollingProviders = false
    private var pollingChat: Int?? = nil
    private var chatRefreshQueued = false
    private var rawRows: [[String: Any]] = []
    private var rawTarget: Int? = nil
    private var rawActive = false
    private var rawLocalActive = false
    private var rawLocalOffset: UInt64 = 0
    private var rawLocalRows: [[String: Any]] = []
    private var serverOverlayRows: [[String: Any]] = []
    private var serverOverlayAfter: Int = 0
    struct PendingMessage { let id: Int; let target: Int?; let folder: String; let text: String; var createdAt: Date = Date(); var sent = false; var sentAt: Date? = nil; var createdAtMs: Int64 { Int64(createdAt.timeIntervalSince1970 * 1000) } }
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
        guard syncSelection, let value = safeJSONString(selection) else { return }
        let previous = selectionSave
        selectionSave = Task {
            await previous?.value
            _ = await api("POST", "/api/memory", body: ["action": "save_profile", "key": "chat.selection", "value": value])
        }
    }

    let syncSelection: Bool

    init(defaults: UserDefaults = .standard, startPolling: Bool = true) {
        self.defaults = defaults
        self.syncSelection = startPolling
        self.loginPath = "\(NSHomeDirectory())/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        if defaults.object(forKey: "hive.rightPanelOpen") != nil { syncingRightPanelOpen = true; rightPanelOpen = defaults.bool(forKey: "hive.rightPanelOpen"); syncingRightPanelOpen = false }
        if let rawTab = defaults.string(forKey: "hive.rightPanelTab"), let t = RightPanelTab(rawValue: rawTab) { rightPanelTab = t }
        restoreSelection(defaults.dictionary(forKey: "chat.selection") ?? [:])
        uiDrafts = (defaults.dictionary(forKey: "hive.ui_drafts") as? [String: String]) ?? [:]
        uiDraftTimestamps = (defaults.dictionary(forKey: "hive.ui_drafts_ts") as? [String: NSNumber])?.mapValues(\.int64Value) ?? [:]
        lastOpenedTaskBySession = (defaults.dictionary(forKey: "hive.last_opened_task") as? [String: NSNumber])?.mapValues(\.intValue) ?? [:]
        dirtyDraftKeys = Set((defaults.array(forKey: "hive.dirty_draft_keys") as? [String]) ?? [])
        if let rawPending = defaults.dictionary(forKey: "hive.pending_view_state") as? [String: String] {
            for (k, jsonStr) in rawPending {
                if let d = jsonStr.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any], !obj.isEmpty {
                    pendingViewState[k] = obj
                }
            }
        }
        if let rawFiles = defaults.dictionary(forKey: "hive.ui_draft_files") as? [String: [String]] {
            var restored: [String: [URL]] = [:]
            for (k, paths) in rawFiles {
                let live = paths.filter { FileManager.default.fileExists(atPath: $0) }.map { URL(fileURLWithPath: $0) }
                if !live.isEmpty { restored[k] = live }
            }
            draftFiles = restored
        }
        suppressingDraftSave = true; suppressingInputNotify = true; input = uiDrafts[sessionDraftKey] ?? ""; suppressingInputNotify = false; suppressingDraftSave = false
        guard startPolling else { return }
        refreshMacUpdateAvailability()
        installPowerObservers()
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
                me.refreshLocalAgyAuth()
            }
        }
        refreshState(); refreshChat()
        var updTick = 0
        timer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            guard let me = self else { return }
            updTick += 1; let checkUpd = updTick % 5 == 0
            Task { @MainActor in me.refreshState(); me.refreshChat(); if checkUpd { me.refreshMacUpdateAvailability() } }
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
        return cachedFile(name, path) { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
    }
    nonisolated static func parseTitles(_ data: Data) -> [String: String] {
        var names: [String: String] = [:]
        for line in data.split(separator: 10) {
            guard let row = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                  let id = row["id"] as? String, let name = (row["thread_name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !name.isEmpty else { continue }
            names[id.lowercased()] = name // Renames are appended to the index.
        }
        return names
    }
    nonisolated static func codexTitles() -> [String: String] {
        let home = ProcessInfo.processInfo.environment["CODEX_HOME"] ?? ""
        let path = (home.isEmpty ? NSHomeDirectory() + "/.codex" : home) + "/session_index.jsonl"
        return cachedFile("codex-titles", path, parseTitles) as? [String: String] ?? [:]
    }
    private nonisolated static func cachedFile(_ name: String, _ path: String, _ parse: (Data) -> [String: Any]?) -> [String: Any] {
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
              let j = parse(d) else { return [:] }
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
    private static let mediaSession: URLSession = {
        let cfg = URLSessionConfiguration.default; cfg.httpMaximumConnectionsPerHost = 6; cfg.waitsForConnectivity = false; cfg.timeoutIntervalForRequest = 10; cfg.timeoutIntervalForResource = 20; cfg.requestCachePolicy = .useProtocolCachePolicy
        cfg.urlCache = URLCache(memoryCapacity: 32 * 1024 * 1024, diskCapacity: 128 * 1024 * 1024, diskPath: "hive-media-cache")
        return URLSession(configuration: cfg)
    }()

    func apiData(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15, idempotent: Bool = false, silent: Bool = false) async -> Data? {
        lastApiFailureWasTransient = false
        let isMedia = method == "GET" && (path.hasPrefix("/api/files/") || path.hasPrefix("/api/file-preview?"))
        let effTimeout = isMedia ? min(timeout, 10) : timeout
        guard var req = request(method, path, timeout: effTimeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; lastApiFailureWasTransient = true; return nil }
        if isMedia { req.cachePolicy = .useProtocolCachePolicy }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = safeJSONData(body) }
        let session = isMedia ? Self.mediaSession : Self.apiSession
        var data: Data?, resp: URLResponse?
        let delays: [UInt64] = isMedia ? [400_000_000] : (effTimeout <= 10 ? [350_000_000] : [350_000_000, 1_000_000_000, 2_000_000_000])
        for attempt in 0...delays.count {
            do {
                let pair = try await session.data(for: req); let status = (pair.1 as? HTTPURLResponse)?.statusCode ?? 0
                if attempt < delays.count && (method == "GET" || idempotent) && Self.shouldRetryTransientHTTPStatus(status) { try? await Task.sleep(nanoseconds: delays[attempt]); continue }
                data = pair.0; resp = pair.1; break
            } catch {
                let code = (error as NSError).code, tr = [NSURLErrorCannotConnectToHost, NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorNotConnectedToInternet, NSURLErrorCannotFindHost].contains(code)
                if attempt < delays.count && (code == NSURLErrorCannotConnectToHost || ((method == "GET" || idempotent) && tr)) { try? await Task.sleep(nanoseconds: delays[attempt]); continue }
                lastApiFailureWasTransient = tr; lastFailure = error.localizedDescription; return nil
            }
        }
        guard let data, let resp else { lastApiFailureWasTransient = true; return nil }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0; if code == 200 { lastApiFailureWasTransient = false; return data }
        lastApiFailureWasTransient = Self.shouldRetryTransientHTTPStatus(code) || code == 0; let obj = try? JSONSerialization.jsonObject(with: data)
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
                let http = resp as? HTTPURLResponse
                let code = http?.statusCode ?? 0
                let nextTag = http?.value(forHTTPHeaderField: "ETag")
                if code == 304 { return (304, nextTag ?? etag, nil) }
                if code == 200 { return (200, nextTag, data) }
                let obj = try? JSONSerialization.jsonObject(with: data)
                let err = (obj as? [String: Any])?["error"] as? String ?? ""
                lastFailure = err.isEmpty ? "Hive Server answered \(code)." : err
                return (code, nil, nil)
            } catch {
                let code = (error as NSError).code
                if attempt < delays.count && [NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorCannotConnectToHost].contains(code) {
                    try? await Task.sleep(nanoseconds: delays[attempt])
                    continue
                }
                lastFailure = error.localizedDescription
                return (0, nil, nil)
            }
        }
        return (0, nil, nil)
    }

    func api(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15, idempotent: Bool = false, silent: Bool = false) async -> Any? {
        guard let data = await apiData(method, path, body: body, timeout: timeout, idempotent: idempotent, silent: silent) else { return nil }
        return try? JSONSerialization.jsonObject(with: data)
    }

    func sessionTag(for t: TaskItem) -> SessionTag? {
        let project = t.project.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawPath = localSessions[t.id]?.folder ?? projects.first { !project.isEmpty && $0.slug == project }?.path ?? ""
        let path = Self.resolveLocalPath(rawPath, slug: project)
        let folder = (path as NSString).lastPathComponent
        if !folder.isEmpty && folder != "/" {
            return SessionTag(name: folder, isFolder: true, detail: Self.displayFolderPath(path, slug: project))
        }
        if !project.isEmpty {
            return SessionTag(name: project, isFolder: t.agentRole == "external" || t.mode == "external", detail: project)
        }
        return t.topic.map { SessionTag(name: $0, isFolder: false, detail: $0) }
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

    func refreshQuotas(force: Bool = false) {
        guard !loadingQuotas else { return }
        loadingQuotas = true
        Task {
            defer { loadingQuotas = false }
            if let r = await api("GET", force ? "/api/quota?refresh=1" : "/api/quota", timeout: 12) as? [String: Any],
               let map = r["providers"] as? [String: [String: Any]] {
                var parsed: [String: ProviderQuota] = [:]
                for (k, v) in map { parsed[k] = ProviderQuota(v) }
                quotas = parsed
            }
        }
    }

    func refreshProviders() {
        guard !pollingProviders else { return }
        pollingProviders = true
        Task {
            defer { pollingProviders = false }
            applyAccounts(await api("GET", "/api/accounts"))
            if let catalog = await api("GET", "/api/models") as? [String: [String]] { models = catalog }
        }
        refreshQuotas()
    }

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
            if ok && !taskOutcomeErrors.isEmpty {
                let retryIds = Array(taskOutcomeErrors)
                for tid in retryIds where !loadingTaskOutcomes.contains(tid) {
                    fetchTaskOutcome(tid, force: true)
                }
            }
            if let tag = cond.etag, !tag.isEmpty { stateEtag = tag }
            if cond.status == 304 {
                if Date().timeIntervalSince(lastNowPublish) >= 30 {
                    now = Int64(Date().timeIntervalSince1970 * 1000)
                    lastNowPublish = Date()
                }
            }
            let parsed: ParsedDashboardState?
            if cond.status == 200, let rawData = cond.data {
                let prevTok = Dictionary(tasks.map { ($0.id, $0.tokens) }, uniquingKeysWith: max)
                parsed = await Task.detached(priority: .userInitiated) {
                    IdeStore.parseDashboardState(data: rawData, prevTok: prevTok)
                }.value
            } else {
                parsed = nil
            }
            let applyRules: ([[String: Any]]) -> Void = { [self] rs in
                let next = rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map(RuleItem.parse)
                if next != rules { rules = next }
            }
            if let p = parsed {
                if let next = p.rules, next != rules { rules = next }
                var nextProjects = p.projects ?? projects
                var nextTasks = p.tasks ?? tasks
                var nextApprovals = p.approvals ?? approvals
                if p.tasks != nil || p.projects != nil {
                    applyOptimisticReadState(to: &nextTasks, projects: &nextProjects)
                }
                if p.tasks != nil || p.approvals != nil || p.projects != nil {
                    applyOptimisticWaitingState(to: &nextTasks, approvals: &nextApprovals, projects: &nextProjects, requestGen: reqGen)
                }
                if p.projects != nil && nextProjects != projects { projects = nextProjects }
                if p.tasks != nil {
                    if nextTasks != tasks { tasks = nextTasks; pruneStaleDraftAliases() }
                    MacControlIndicator.shared.refreshDialogue()
                }
                if p.approvals != nil, nextApprovals != approvals { approvals = nextApprovals }
                if p.tasks != nil || p.approvals != nil { syncDockBadgeAndNotifications() }
                if let next = p.approvalPolicies, next != approvalPolicies { approvalPolicies = next }
                if let am = p.autonomyMode, am != autonomyMode { autonomyMode = am }
                if let next = p.objects, next != objects { objects = next }
                if let next = p.apps, next != apps { apps = next }
                if let next = p.nodes, next != nodes { nodes = next }
                if let n = p.proposedRulesCount, n != proposedRulesCount { proposedRulesCount = n }
                if let n = p.triageClustersCount, n != triageClustersCount { triageClustersCount = n }
                if p.planning != planning { planning = p.planning }
                if p.planningFolders != planningFolders { planningFolders = p.planningFolders }
                if abs(p.now - now) >= 30_000 || now == 0 {
                    now = p.now
                    lastNowPublish = Date()
                }
                if Self.shouldAutoPollInspectedSubagent(rightPanelOpen: rightPanelOpen, activeTabKind: activeRightPanelTab?.kind, sub: inspectedSubagent) {
                    refreshInspectedSubagent()
                }
            }
            if (page == .rules || searching), parsed?.rules == nil, let rs = await api("GET", "/api/rules") as? [[String: Any]] { applyRules(rs) }
            if page == .knowledge || searching, let m = await api("GET", "/api/memory") as? [String: Any] {
                var next: [Fact] = []
                for (sec, title) in [("profile", "Facts"), ("contacts", "Contacts"), ("playbooks", "Playbooks")] {
                    for r in m[sec] as? [[String: Any]] ?? [] {
                        // The app's own saved model choice isn't knowledge.
                        if sec == "profile", let k = r["key"] as? String, k == "chat.selection" || k.hasPrefix("ledger:") { continue }
                        let text = { (k: String) -> String? in (r[k] as? String).flatMap { $0.isEmpty ? nil : $0 } }
                        let key: String = text("key")?.replacingOccurrences(of: "_", with: " ") ?? text("name") ?? text("title") ?? text("host") ?? ""
                        let value: String = text("value") ?? text("steps") ?? ["relation", "email", "phone", "org", "notes"].compactMap(text).joined(separator: ", ")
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
            if page == .accounts { applyAccounts(await api("GET", "/api/accounts")) }
            if models.isEmpty || providers.allSatisfy({ $0.defaultModel.isEmpty }) { refreshProviders() }
        }
    }

    // Offline only after two misses in a row, so one slow poll never flashes the banner. The daemon's status file adds
    // the server address, its own error, and whether macOS dropped Accessibility or Screen Recording (often after an update).
    private func noteConnection(_ ok: Bool) {
        let st = Self.config("status")
        stateFailures = ok ? 0 : stateFailures + 1
        if (stateFailures < 4) != serverOnline { serverOnline = stateFailures < 4 }
        if ok && (!pendingViewState.isEmpty || DurableOutboxStore.shared.hasPending) {
            Task {
                await flushPendingViewState()
                await drainDurableOutbox()
            }
        }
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
        for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text, at: p.createdAtMs, delivery: p.sent ? "queued" : "sending")) }
        if next != log { log = next }
        let newest = pending.last?.id ?? (rawRows.last?["id"] as? Int ?? next.count)
        if newest != latestRowId { latestRowId = newest }
    }

    // Keep the underlying transcript intact for pagination and deep links.
    var workspaceReplies: [ChatEntry] {
        guard !inFolder, let t = task, t.showsRepliesInWorkspace else { return [] }
        return log.reversed().filter { $0.who == "agent" && ($0.originTask == 0 || $0.originTask == t.id) }
    }
    // Keep full two-way replies and context intact in Logs (deduplicate only exact done echoes of an agent reply).
    var executionLog: [ChatEntry] {
        let replies = workspaceReplies
        guard !replies.isEmpty else { return log }
        let texts = Set(replies.map(\.text))
        return log.filter { !($0.who == "done" && texts.contains($0.text)) }
    }

    // Keep every unread reply since the owner's last message visible in chronological order so follow-ups never bury unread text.
    /// Keep unread replies and any replies already open on screen visible in reading order so new turns never hide what you're reading.
    static func splitWorkspaceReplies(log: [ChatEntry], replies: [ChatEntry], checkedLogId: Int = 0, pinnedIds: Set<Int> = []) -> (visible: [ChatEntry], earlier: [ChatEntry]) {
        guard !replies.isEmpty else { return ([], []) }
        let lastOwnerId = log.last(where: { $0.who.hasPrefix("owner") })?.id ?? 0
        var visibleIds = pinnedIds
        if checkedLogId > 0 {
            for r in replies where r.id > checkedLogId { visibleIds.insert(r.id) }
        }
        if lastOwnerId > 0 {
            for r in replies where r.id > lastOwnerId { visibleIds.insert(r.id) }
        }
        if visibleIds.isEmpty, let latest = replies.first {
            visibleIds.insert(latest.id)
        }
        let visible = replies.filter { visibleIds.contains($0.id) }.sorted { $0.id < $1.id }
        let earlier = replies.filter { !visibleIds.contains($0.id) }
        return (visible, earlier)
    }

    static func isPanelTaskUnread(_ t: TaskItem) -> Bool {
        (t.status == "done" || t.status == "needs") && !(t.reviewedAt > 0 && t.reviewedAt >= t.updated)
    }

    /// Email-style click-out auto-read: unread done/blocked tasks mark read when leaving unless Keep unread is active.
    static func shouldAutoMarkReadOnLeave(_ t: TaskItem, keptUnread: Set<Int>) -> Bool {
        isPanelTaskUnread(t) && !keptUnread.contains(t.id)
    }

    func adjustProjectUnreadDoneCount(for task: TaskItem, delta: Int) {
        guard delta != 0, task.status == "done", !task.isOwnerTask, !task.isSubagentTask else { return }
        let canon = CalmRailModel.canonicalProjectSlug(task.project, projects: projects)
        guard !canon.isEmpty else { return }
        for i in projects.indices where projects[i].slug.caseInsensitiveCompare(canon) == .orderedSame {
            projects[i].unreadDoneCount = max(0, projects[i].unreadDoneCount + delta)
        }
    }
    func recordOptimisticUnread(_ taskId: Int, nowMs: Int64? = nil) {
        guard taskId > 0 else { return }
        optimisticReadAt.removeValue(forKey: taskId); optimisticUnreadAt[taskId] = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        if let idx = tasks.firstIndex(where: { $0.id == taskId }) {
            let wasUnread = Self.isPanelTaskUnread(tasks[idx])
            let canon = CalmRailModel.canonicalProjectSlug(tasks[idx].project, projects: projects).lowercased()
            optimisticProjectReadAllAt.removeValue(forKey: "*")
            if !canon.isEmpty { optimisticProjectReadAllAt.removeValue(forKey: canon) }
            tasks[idx].reviewedAt = 0
            if !wasUnread { adjustProjectUnreadDoneCount(for: tasks[idx], delta: 1) }
        } else { updateOlderDoneReadState(taskId: taskId, reviewedAt: 0) }
    }
    func markPanelTaskReadImmediately(_ taskId: Int, persist: Bool = true, nowMs: Int64? = nil) {
        guard taskId > 0 else { return }
        let idx = tasks.firstIndex(where: { $0.id == taskId }), targetTask = idx.map { tasks[$0] } ?? olderDoneTask(id: taskId)
        guard let targetTask, Self.isPanelTaskUnread(targetTask) else { return }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000), srvBase = max(targetTask.updated, now), ts = srvBase > 0 ? srvBase : max(wall, 1)
        if let idx { tasks[idx].reviewedAt = ts; tasks[idx].checkedAt = max(tasks[idx].checkedAt, ts); tasks[idx].unreadUpdates = 0 }
        else { updateOlderDoneReadState(taskId: taskId, reviewedAt: ts) }
        adjustProjectUnreadDoneCount(for: targetTask, delta: -1)
        if loadedTask?.id == taskId { loadedTask?.reviewedAt = ts; loadedTask?.checkedAt = max(loadedTask?.checkedAt ?? 0, ts); loadedTask?.unreadUpdates = 0 }
        optimisticUnreadAt.removeValue(forKey: taskId); optimisticReadAt[taskId] = (ts, wall)
        guard persist, syncSelection else { return }
        Task {
            let r = await api("POST", "/api/tasks/\(taskId)/review", body: ["reviewed": true], timeout: 10, idempotent: true, silent: true) as? [String: Any]
            if r?["ok"] as? Bool == true {
                if let rv = (r?["reviewed_at"] as? NSNumber)?.int64Value, rv > 0 {
                    if optimisticReadAt[taskId]?.at == wall { optimisticReadAt[taskId] = (max(ts, rv), wall) }
                    if let i = tasks.firstIndex(where: { $0.id == taskId }), optimisticUnreadAt[taskId] == nil { tasks[i].reviewedAt = max(tasks[i].reviewedAt, rv) }
                }
            } else if optimisticReadAt[taskId]?.at == wall { optimisticReadAt.removeValue(forKey: taskId); refreshState() }
        }
    }
    func applyOptimisticReadState(to next: inout [TaskItem], nowMs: Int64? = nil) {
        var ignoredProjects = projects
        applyOptimisticReadState(to: &next, projects: &ignoredProjects, nowMs: nowMs)
    }
    func applyOptimisticReadState(to next: inout [TaskItem], projects nextProjects: inout [ProjectItem], nowMs: Int64? = nil) {
        guard !optimisticReadAt.isEmpty || !optimisticUnreadAt.isEmpty || !optimisticProjectReadAllAt.isEmpty else { return }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000), ids = Set(next.map(\.id))
        optimisticReadAt = optimisticReadAt.filter { ids.contains($0.key) && (wall - $0.value.at) < 30_000 }
        optimisticUnreadAt = optimisticUnreadAt.filter { ids.contains($0.key) && (wall - $0.value) < 30_000 }
        optimisticProjectReadAllAt = optimisticProjectReadAllAt.filter { (wall - $0.value.at) < 30_000 }
        var projectDeltas: [String: Int] = [:], allowedUnreadByProject: [String: Int] = [:]
        for i in next.indices {
            let tid = next[i].id, countedDone = next[i].status == "done" && !next[i].isOwnerTask && !next[i].isSubagentTask
            let wasServerUnread = Self.isPanelTaskUnread(next[i])
            let canon = countedDone ? CalmRailModel.canonicalProjectSlug(next[i].project, projects: nextProjects).lowercased() : ""
            if let rec = optimisticReadAt[tid] {
                if (next[i].reviewedAt > 0 && next[i].reviewedAt >= next[i].updated) || next[i].updated > rec.ts { optimisticReadAt.removeValue(forKey: tid) }
                else {
                    next[i].reviewedAt = max(next[i].reviewedAt, rec.ts); next[i].checkedAt = max(next[i].checkedAt, rec.ts); next[i].unreadUpdates = 0
                    if countedDone && wasServerUnread && !canon.isEmpty { projectDeltas[canon, default: 0] -= 1 }
                }
            } else if optimisticUnreadAt[tid] != nil {
                if next[i].reviewedAt == 0 { optimisticUnreadAt.removeValue(forKey: tid) }
                else { next[i].reviewedAt = 0; if countedDone && !wasServerUnread && !canon.isEmpty { projectDeltas[canon, default: 0] += 1 } }
                if countedDone && !canon.isEmpty { allowedUnreadByProject[canon, default: 0] += 1 }
            } else if countedDone && !canon.isEmpty && Self.isPanelTaskUnread(next[i]) {
                if let cleared = optimisticProjectReadAllAt[canon] ?? optimisticProjectReadAllAt["*"], next[i].updated > cleared.ts {
                    allowedUnreadByProject[canon, default: 0] += 1
                }
            }
        }
        guard !projectDeltas.isEmpty || !optimisticProjectReadAllAt.isEmpty else { return }
        for i in nextProjects.indices {
            let key = nextProjects[i].slug.lowercased()
            if let delta = projectDeltas[key], delta != 0 { nextProjects[i].unreadDoneCount = max(0, nextProjects[i].unreadDoneCount + delta) }
            if optimisticProjectReadAllAt[key] != nil || optimisticProjectReadAllAt["*"] != nil {
                nextProjects[i].unreadDoneCount = max(0, min(nextProjects[i].unreadDoneCount, allowedUnreadByProject[key] ?? 0))
            }
        }
    }
    func rememberOpenedTask(_ taskId: Int, forSession key: String) {
        guard !key.isEmpty, taskId > 0 else { return }
        activeOutcomeTaskId = taskId; markPanelTaskReadImmediately(taskId)
        if lastOpenedTaskBySession[key] != taskId { lastOpenedTaskBySession[key] = taskId; defaults.set(lastOpenedTaskBySession, forKey: "hive.last_opened_task") }
    }

    /// Email-inbox chronological ordering: most recently updated tasks stay at the top regardless of read/unread state,
    /// so marking a task read never jumps it to the bottom while you read.
    static func sortPanelTasks(_ tasks: [TaskItem]) -> [TaskItem] {
        return tasks.sorted { a, b in
            if a.updated != b.updated { return a.updated > b.updated }
            return a.id > b.id
        }
    }

    func cacheLog(_ tid: Int, _ rows: [[String: Any]], hasOlder older: Bool) {
        guard tid > 0, !rows.isEmpty else { return }
        let trimmed = rows.count > 200
        logCache[tid] = trimmed ? Array(rows.suffix(200)) : rows
        logHasOlderCache[tid] = older || trimmed
        logCacheOrder.removeAll { $0 == tid }
        logCacheOrder.append(tid)
        while logCacheOrder.count > 16 {
            let old = logCacheOrder.removeFirst()
            logCache.removeValue(forKey: old)
            logHasOlderCache.removeValue(forKey: old)
        }
    }

    func resetRemoteChat(keepCached tid: Int? = nil) {
        if let prev = rawTarget, !rawRows.isEmpty { cacheLog(prev, rawRows, hasOlder: hasOlder) }
        rawLocalActive = false; rawLocalOffset = 0; rawLocalRows = []; serverOverlayRows = []; serverOverlayAfter = 0; remoteSubagents = []; queuedMessages = []; inspectedSubagent = nil; inspectedSubagentParentTaskId = 0; subagentLog = []; loadingSubagent = false
        hasOlder = false; loadingOlder = false; loadingChat = false; chatError = ""; latestRowId = 0; direct = false; loadedTask = nil; activeOutcomeTaskId = nil
        if let tid, focusLogId == 0, let cached = logCache[tid], !cached.isEmpty {
            rawRows = cached; rawTarget = tid; rawActive = true
            hasOlder = logHasOlderCache[tid] ?? (cached.count >= 100)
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

    nonisolated static func ownerWaitingNotificationKey(taskId: Int, updated: Int64) -> String {
        "\(taskId):\(updated)"
    }

    nonisolated static func ownerWaitingNotificationCandidates(
        tasks: [TaskItem],
        approvals: [ApprovalItem],
        seen: inout Set<String>,
        seeded: inout Bool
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
            let key = "approval:\(a.id)"
            current.append((key, a.taskId, "", "Approval needed", a.summary.isEmpty ? a.action : a.summary))
        }
        if !seeded {
            for item in current { seen.insert(item.key) }
            seeded = true
            return []
        }
        var fresh: [(key: String, taskId: Int, subagentId: String, title: String, body: String)] = []
        for item in current where seen.insert(item.key).inserted {
            fresh.append(item)
        }
        return fresh
    }

    func syncDockBadgeAndNotifications() {
        let count = Self.totalOwnerWaitingBadgeCount(tasks: tasks, approvalsCount: approvals.count, projects: projects)
        let label = count > 0 ? "\(count)" : ""
        if let app = NSApp, app.dockTile.badgeLabel != label { app.dockTile.badgeLabel = label }
        let fresh = Self.ownerWaitingNotificationCandidates(
            tasks: tasks,
            approvals: approvals,
            seen: &seenOwnerWaitingKeys,
            seeded: &seededOwnerWaitingNotifications
        )
        guard !fresh.isEmpty, Bundle.main.bundleIdentifier != nil else { return }
        let appActive = NSApp?.isActive ?? false
        let center = UNUserNotificationCenter.current()
        for item in fresh {
            if appActive && item.taskId > 0 && selectedChat == item.taskId && item.subagentId.isEmpty { continue }
            let content = UNMutableNotificationContent()
            content.title = item.title
            content.body = item.body
            content.sound = .default
            content.userInfo = ["task_id": item.taskId, "subagent_id": item.subagentId]
            let req = UNNotificationRequest(identifier: "hive-\(item.key)", content: content, trigger: nil)
            center.add(req) { _ in }
        }
    }

    func openFromNotification(taskId: Int, subagentId: String = "", focusLogId: Int = 0) {
        notificationNavTaskId = taskId
        notificationNavSubagentId = subagentId
        if !subagentId.isEmpty { pendingInspectSubagentId = subagentId }
        if taskId > 0 { open(task: taskId, focusLogId: focusLogId) }
        notificationNavSeq += 1
    }

    nonisolated static func shouldClearPendingMessage(_ p: PendingMessage, target: Int?, folder: String, pollStartedAt: Date, after: Int = 0, returnedRows: [[String: Any]] = []) -> Bool {
        guard p.target == target && p.folder == folder else { return false }
        let norm: (String) -> String = { $0.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines) }, want = norm(p.text)
        if !want.isEmpty, returnedRows.contains(where: { r in ((r["who"] as? String) ?? "").hasPrefix("owner") && norm((r["text"] as? String) ?? "") == want && (after > 0 || (((r["at"] as? NSNumber)?.int64Value ?? 0) >= p.createdAtMs - 5_000)) }) { return true }
        guard p.sent else { return false }
        return p.sentAt.map { $0 <= pollStartedAt && p.createdAt <= pollStartedAt } ?? (p.createdAt < pollStartedAt)
    }

    func refreshChat(forceFollowUp: Bool = false) {
        let target = selectedChat, folder = chatFolder, folderQuery = chatFolderQuery
        if direct || local != nil { return }
        if let busy = pollingChat, busy == target { if forceFollowUp { chatRefreshQueued = true }; return }
        pollingChat = .some(target); let pollStartedAt = Date()
        let targetTask = target.flatMap { id in tasks.first { $0.id == id } ?? (loadedTask?.id == id ? loadedTask : nil) }
        let agentName = targetTask?.agentName ?? ""
        let isLocalExternal = targetTask?.isExternalSession == true && targetTask?.executionTarget != "vm"
        if rawLocalActive && rawTarget == target && !isLocalExternal {
            rawLocalActive = false; rawLocalRows = []; rawLocalOffset = 0; serverOverlayRows = []; serverOverlayAfter = 0
            rawRows = []; rawActive = false
        }
        let isInitial = !rawActive || rawTarget != target || rawRows.isEmpty
        if isInitial { loadingChat = true; chatError = "" }
        let after = (rawActive && rawTarget == target) ? (rawRows.last?["id"] as? Int ?? 0) : 0
        let localAfter = (rawLocalActive && rawTarget == target) ? (rawLocalRows.last?["id"] as? Int ?? 0) : 0
        let overlayAfter = (rawTarget == target) ? serverOverlayAfter : 0
        let needLocal = sessionTab == .activity || (task?.showsRepliesInWorkspace ?? false)
        let tryLocal = target != nil && needLocal && isLocalExternal && (localAfter == 0 || rawLocalActive)
            && ["antigravity:", "claude:", "codex:"].contains(where: { agentName.hasPrefix($0) })
        let prevOffset = (rawLocalActive && rawTarget == target) ? rawLocalOffset : 0
        Task {
            defer {
                if let busy = pollingChat, busy == target { pollingChat = nil }
                if selectedChat == target { loadingChat = false }
                if chatRefreshQueued { chatRefreshQueued = false; refreshChat() }
            }
            var got: [[String: Any]]? = nil
            var overlayDelta: [[String: Any]] = []
            var serverDeliveryState: [String: Any]? = nil
            var serverHasOlder: Bool? = nil
            var usedLocal = false, nextOffset: UInt64 = prevOffset, resetLocal = false
            if let tid = target, tryLocal {
                let bin = Self.hiveBin
                let parsed = await Task.detached(priority: .userInitiated) { () -> (Bool, UInt64, [[String: Any]]) in
                    let rawOut = Self.runSync(bin, ["transcript", agentName, "\(localAfter)", "\(tid)", "\(prevOffset)"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: false).1
                    guard let obj = (try? JSONSerialization.jsonObject(with: Data(rawOut.utf8))) as? [String: Any],
                          obj["found"] as? Bool == true, let rows = obj["rows"] as? [[String: Any]] else { return (false, prevOffset, []) }
                    return (true, (obj["offset"] as? NSNumber)?.uint64Value ?? 0, rows)
                }.value
                if parsed.0 {
                    usedLocal = true; nextOffset = parsed.1; resetLocal = parsed.1 < prevOffset || localAfter == 0; got = parsed.2
                }
                if usedLocal, let resp = await api("GET", "/api/tasks/\(tid)?session=1&after=\(overlayAfter)", timeout: 15) as? [String: Any] {
                    overlayDelta = resp["log"] as? [[String: Any]] ?? []
                    serverDeliveryState = resp["delivery_state"] as? [String: Any]
                    let subs = (resp["subagents"] as? [[String: Any]] ?? []).map(SubagentItem.init)
                    if selectedChat == tid && subs != remoteSubagents { remoteSubagents = subs }
                    let qms = (resp["queued_messages"] as? [[String: Any]] ?? []).map(QueuedMessageItem.init)
                    if selectedChat == tid && qms != queuedMessages { queuedMessages = qms }
                }
            }
            let wantAround = (target != nil && focusLogId > 0 && !rawRows.contains(where: { ($0["id"] as? Int) == focusLogId })) ? focusLogId : 0
            if !usedLocal, let tid = target,
               let resp = await api("GET", wantAround > 0 ? "/api/tasks/\(tid)?session=1&around=\(wantAround)" : "/api/tasks/\(tid)?session=1&after=\(after)", timeout: 30) as? [String: Any] {
                got = resp["log"] as? [[String: Any]]
                serverDeliveryState = resp["delivery_state"] as? [String: Any]
                serverHasOlder = resp["has_older"] as? Bool
                let subs = (resp["subagents"] as? [[String: Any]] ?? []).map(SubagentItem.init)
                if selectedChat == tid && subs != remoteSubagents { remoteSubagents = subs }
                let qms = (resp["queued_messages"] as? [[String: Any]] ?? []).map(QueuedMessageItem.init)
                if selectedChat == tid && qms != queuedMessages { queuedMessages = qms }
                if selectedChat == tid, let r = resp["task"] as? [String: Any], !tasks.contains(where: { $0.id == tid }) {
                    var item = TaskItem(
                        id: tid, title: r["title"] as? String ?? "", status: r["status"] as? String ?? "",
                        project: r["project"] as? String ?? "", need: r["need"] as? String ?? "",
                        updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                        sessionTitle: r["session_title"] as? String ?? "", why: r["why"] as? String ?? "",
                        quote: r["quote"] as? String ?? "", outcome: r["outcome"] as? String ?? "",
                        progress: r["progress"] as? String ?? "", mode: r["mode"] as? String ?? "",
                        device: r["device"] as? String ?? "",
                        hasView: ((r["has_custom_view"] ?? r["has_view"]) as? NSNumber)?.boolValue ?? false,
                        parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                        handoffFrom: r["handoff_from"] as? String ?? "",
                        agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0, agentRole: r["agent_role"] as? String ?? "", agentKind: r["agent_kind"] as? String ?? "",
                        agentName: r["agent_name"] as? String ?? "", provider: r["provider"] as? String ?? "", agentModel: r["agent_model"] as? String ?? "", agentEffort: r["agent_effort"] as? String ?? "",
                        sessionIsExternal: (r["session_is_external"] as? Bool) ?? (((r["session_is_external"] as? NSNumber)?.intValue ?? 0) != 0),
                        executionTarget: (r["execution_target"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                        needsKind: (r["needs_kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                        subagentOwnerWaitingCount: (r["subagent_owner_waiting_count"] as? NSNumber)?.intValue ?? 0,
                        subagentWaitingCount: (r["subagent_waiting_count"] as? NSNumber)?.intValue ?? 0,
                        subagentErrorCount: (r["subagent_error_count"] as? NSNumber)?.intValue ?? 0,
                        waitingSubagentIds: (r["waiting_subagent_ids"] as? [Any] ?? []).compactMap { el in
                            if let s = el as? String, !s.isEmpty { return s }
                            if let n = el as? NSNumber { return n.stringValue }
                            return nil
                        },
                        outcomeAt: (r["outcome_at"] as? NSNumber)?.int64Value ?? 0,
                        at: (r["at"] as? NSNumber)?.int64Value ?? 0
                    )
                    if item.codexThreadID != nil { item.applyChatName(from: Self.codexTitles()) }
                    if selectedChat == tid { loadedTask = item }
                }
                if let tok = ((resp["usage"] as? [String: Any])?["total"] as? NSNumber)?.intValue, tok > 0,
                   let idx = tasks.firstIndex(where: { $0.id == tid }), tok > tasks[idx].tokens {
                    tasks[idx].tokens = tok
                }
            } else if target == nil {
                got = after > 0
                    ? await api("GET", "/api/orchestrator?after=\(after)\(folderQuery)") as? [[String: Any]]
                    : await api("GET", "/api/orchestrator?page=recent&tail=80\(folderQuery)") as? [[String: Any]]
            }
            if let tid = target, selectedChat == tid, let wantSub = pendingInspectSubagentId, !wantSub.isEmpty {
                if let hit = SubagentItem.resolveWaiting(id: wantSub, in: subagents) {
                    pendingInspectSubagentId = nil
                    rightPanelOpen = true
                    rightPanelTab = .subagents
                    openSubagentHistory(hit, parentTaskId: tid)
                }
            }
            if let tid = target, selectedChat == tid, inspectedSubagent != nil { refreshInspectedSubagent() }
            guard selectedChat == target && chatFolder == folder && !direct else { return }
            if let rows = got {
                chatError = ""
                var rowsChanged = false
                let appendFresh: (inout [[String: Any]], [[String: Any]]) -> Bool = { dst, inc in
                    guard !inc.isEmpty else { return false }
                    let seen = Set(dst.compactMap { $0["id"] as? Int })
                    let fresh = inc.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }
                    guard !fresh.isEmpty else { return false }
                    dst.append(contentsOf: fresh); return true
                }
                if usedLocal {
                    rawLocalActive = true; rawLocalOffset = nextOffset
                    var localChanged = false, overlayChanged = false
                    if !rawActive || rawTarget != target || localAfter == 0 || resetLocal { rawLocalRows = rows; localChanged = true }
                    else { localChanged = appendFresh(&rawLocalRows, rows) }
                    if rawLocalRows.count > 250 { rawLocalRows = Array(rawLocalRows.suffix(250)) }
                    if rawTarget != target || overlayAfter == 0 { serverOverlayRows = overlayDelta; overlayChanged = true }
                    else { overlayChanged = appendFresh(&serverOverlayRows, overlayDelta) }
                    if let ds = serverDeliveryState, Self.reconcileLogDelivery(&serverOverlayRows, deliveryState: ds) { overlayChanged = true }
                    if let maxSid = serverOverlayRows.compactMap({ $0["id"] as? Int }).max() { serverOverlayAfter = max(serverOverlayAfter, maxSid) }
                    rowsChanged = localChanged || overlayChanged || !rawActive || rawTarget != target
                    if rowsChanged {
                        let lSnap = rawLocalRows, sSnap = serverOverlayRows
                        let merged = await Task.detached(priority: .userInitiated) { ChatEntry.mergeLocalAndServerLogs(local: lSnap, server: sSnap) }.value
                        guard selectedChat == target && chatFolder == folder && !direct else { return }
                        rawRows = merged; rawTarget = target; rawActive = true; hasOlder = false
                    }
                } else if !rawActive || rawTarget != target || after == 0 || wantAround > 0 {
                    rawRows = rows; rawTarget = target; rawActive = true; hasOlder = serverHasOlder ?? (target == nil && rows.count >= 80); rowsChanged = true
                } else { rowsChanged = appendFresh(&rawRows, rows) }
                if !usedLocal, let ds = serverDeliveryState, Self.reconcileLogDelivery(&rawRows, deliveryState: ds) { rowsChanged = true }
                if rowsChanged, let tid = target, wantAround == 0 { cacheLog(tid, rawRows, hasOlder: hasOlder) }
                pendingMessages.removeAll { Self.shouldClearPendingMessage($0, target: target, folder: folder, pollStartedAt: pollStartedAt, after: usedLocal ? overlayAfter : after, returnedRows: usedLocal ? overlayDelta : rows) }
                let pending = pendingMessages.filter { $0.target == target && $0.folder == folder }
                let logPend = log.compactMap { $0.id < 0 ? ($0.id, $0.delivery) : nil }, nxtPend = pending.map { ($0.id, $0.sent ? "queued" : "sending") }
                let pendingChanged = logPend.count != nxtPend.count || zip(logPend, nxtPend).contains { $0.0 != $1.0 || $0.1 != $1.1 }
                if !rowsChanged && !pendingChanged { return }
                let rowsSnap = rawRows, inTask = target != nil
                let built = await Task.detached(priority: .userInitiated) { Self.entries(rowsSnap, inTask: inTask) }.value
                guard selectedChat == target && chatFolder == folder && !direct else { return }
                var next = built
                for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text, at: p.createdAtMs, delivery: p.sent ? "queued" : "sending")) }
                if next != log { log = next }
                let newest = pending.last?.id ?? (rawRows.last?["id"] as? Int ?? next.count)
                if newest != latestRowId { latestRowId = newest }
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
                if let resp = await api("GET", "/api/tasks/\(tid)?session=1&before=\(oldest)&tail=200", timeout: 30) as? [String: Any],
                   let rows = resp["log"] as? [[String: Any]], selectedChat == tid {
                    hasOlder = (resp["has_older"] as? Bool) ?? false
                    logHasOlderCache[tid] = hasOlder
                    if !rows.isEmpty {
                        let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                        let fresh = rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }
                        rawRows.insert(contentsOf: fresh, at: 0)
                        applyLog(target: tid, folder: folder)
                    } else {
                        hasOlder = false
                        logHasOlderCache[tid] = false
                    }
                }
            } else if let rows = await api("GET", "/api/orchestrator?page=recent&tail=80&before=\(oldest)\(folderQuery)") as? [[String: Any]],
               selectedChat == nil && chatFolder == folder {
                hasOlder = rows.count >= 80
                if !rows.isEmpty {
                    let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                    let fresh = rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }
                    if fresh.isEmpty {
                        hasOlder = false
                    } else {
                        rawRows.insert(contentsOf: fresh, at: 0)
                        applyLog(target: nil, folder: folder)
                    }
                } else {
                    hasOlder = false
                }
            }
        }
    }

    nonisolated static func isRawJSONPayload(_ text: String) -> Bool {
        var s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return false }
        if s.hasPrefix("```"), s.hasSuffix("```"), s.count >= 6, let nl = s.firstIndex(of: "\n") {
            let headStart = s.index(s.startIndex, offsetBy: 3)
            let bodyStart = s.index(after: nl)
            if headStart <= nl, let bodyEnd = s.index(s.endIndex, offsetBy: -3, limitedBy: bodyStart) {
                let head = s[headStart..<nl].trimmingCharacters(in: .whitespaces).lowercased()
                if head.isEmpty || head == "json" {
                    let inner = s[bodyStart..<bodyEnd].trimmingCharacters(in: .whitespacesAndNewlines)
                    if !inner.isEmpty { s = inner }
                }
            }
        }
        guard (s.hasPrefix("{") && s.hasSuffix("}")) || (s.hasPrefix("[") && s.hasSuffix("]")),
              let d = s.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: d) else { return false }
        return obj is [String: Any] || obj is [[String: Any]]
    }

    nonisolated static func stripTrailingEndTurn(_ text: String) -> String {
        var s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        // Strip trailing fenced ```json { "done": ... } ``` end_turn block if present.
        if s.hasSuffix("```"), s.count >= 6,
           let endLimit = s.index(s.endIndex, offsetBy: -3, limitedBy: s.startIndex),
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
               let d = tail.data(using: .utf8),
               let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
               (o["done"] is Bool || (o["outcome"] is String && o["reply"] is String) || (o["tool"] is String && o["arguments"] != nil)) {
                return String(s[..<open]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            idx = open
        }
        return s
    }
    func isDoneReviewed(_ t: TaskItem) -> Bool { t.status != "done" || (t.reviewedAt > 0 && t.reviewedAt >= t.updated) }
    func setPinned(_ t: TaskItem, pinned: Bool) {
        for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) {
            tasks[i].pinned = pinned
        }
        if loadedTask?.id == t.id { loadedTask?.pinned = pinned }
        Task {
            let r = await api("POST", "/api/tasks/\(t.id)/pin", body: ["pinned": pinned]) as? [String: Any]
            if r?["ok"] as? Bool != true { flash("Couldn’t update pin") }
            else { flash(pinned ? "Pinned to Home" : "Unpinned from Home") }
            refreshState()
        }
    }
    nonisolated static func summary(_ text: String) -> String {
        var sawOpenBrace = false
        for b in text.utf8 {
            if sawOpenBrace {
                if b == 0x22 { return "" }
                if b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D || b == 0x0B || b == 0x0C { continue }
                sawOpenBrace = (b == 0x7B)
            } else if b == 0x7B {
                sawOpenBrace = true
            }
        }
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
                let tn = (v["tool"] as? String ?? v["name"] as? String ?? "").lowercased()
                line = ["update_steps", "update_focus"].contains(tn) ? "" : "Running: \(stepDetail(v).label)"
            } else { line = cleaned }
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
                let s: String
                if let str = val as? String { s = str.replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespaces) }
                else if let num = val as? NSNumber { s = num.stringValue } else { return nil }
                return s.isEmpty ? nil : "\(k)=\(s.prefix(40))"
            }
            if !pairs.isEmpty { argSummary = "(\(pairs.prefix(3).joined(separator: ", ")))" }
            if let j = safeJSONString(args, options: [.sortedKeys]), j != "{}" { parts.append("Args: \(String(j.prefix(400)))") }
        }
        let status = v["status"] as? String ?? ""
        let outText = (v["output"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !outText.isEmpty { parts.append("Output:\n\(String(outText.prefix(800)))") }
        let suffix = status == "failed" ? " (failed)" : status == "inProgress" ? " (running)" : ""
        let rawLabel = "\(name)\(argSummary)"
        let label = String(rawLabel.split(separator: "\n").first ?? "").prefix(130) + suffix
        return (String(label), parts.joined(separator: "\n"))
    }

    // What people read: internals dropped, each tool call one short step with expandable details, and on Hive's own chat a task's update carries that task's name.
    nonisolated static func entries(_ rows: [[String: Any]], inTask: Bool) -> [ChatEntry] {
        var out: [ChatEntry] = [], calls: [String: Int] = [:]
        for row in rows {
            let who = row["who"] as? String ?? "", raw = row["text"] as? String ?? ""
            if hidden.contains(who) { continue }
            var text = raw.replacingOccurrences(of: "<!--[\\s\\S]*?-->", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            if ["agent", "done", "needs you", "worker", "hive"].contains(who) { text = stripTrailingEndTurn(text) }
            if text.isEmpty { continue }
            if !who.hasPrefix("owner") && who != "influence" && who != "session input" && !["tool-item", "tool", "gate", "image", "command", "subagent", "files", "edit"].contains(who) {
                if isRawJSONPayload(text) || (text.hasPrefix("{") && summary(text).isEmpty) { continue }
            }
            if who == "agent", let prev = out.last, prev.who == "agent", prev.text == text { continue }
            // These worker summaries repeat the detailed done/needs message in the task chat.
            // Older summaries may also contain the entire task brief as their title.
            if inTask && who == "worker" && text.range(of: "^Task #\\d+ \\([\\s\\S]*\\) (?:needs owner|done):", options: .regularExpression) != nil { continue }
            let rowId = (row["id"] as? Int) ?? (out.count + 1)
            if who == "image" {
                let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
                if let url = v["url"] as? String, !url.isEmpty {
                    out.append(ChatEntry(id: rowId, who: "image", text: url, originTask: row["task_id"] as? Int ?? 0))
                }
                continue
            }
            guard ["tool-item", "tool", "gate", "command", "subagent", "files", "edit"].contains(who) else {
                var e = ChatEntry(id: rowId, who: who, text: text, originTask: row["task_id"] as? Int ?? 0, truncated: row["truncated"] as? Bool ?? false, at: (row["at"] as? NSNumber)?.int64Value ?? 0, delivery: row["delivery"] as? String ?? "", needsKind: (row["needs_kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
                if e.inputLabel != nil { e.text = raw }
                if !inTask, let tid = row["task_id"] as? Int, tid > 0 {
                    let title = row["task_title"] as? String ?? "", lead = "Task #\(tid) (\(title)) "
                    if e.text.hasPrefix(lead) { e.text = String(e.text.dropFirst(lead.count)) }
                    if e.text.hasPrefix("done: ") { e.text = String(e.text.dropFirst(6)); e.who = "done" }
                    e.task = tid; e.tag = title.isEmpty ? "Task" : title
                }
                out.append(e); continue
            }
            guard let parsed = ChatEntry.fromStepRow(id: rowId, who: who, text: text) else { continue }
            var step = parsed.entry
            if isRawJSONPayload(step.text) || (step.text.hasPrefix("{") && summary(step.text).isEmpty) { continue }
            if let key = parsed.key {
                if let at = calls[key] {
                    let prev = out[at]
                    step = ChatEntry(id: prev.id, who: step.who, text: step.text.isEmpty ? prev.text : step.text, task: step.task, tag: step.tag, detail: step.detail.isEmpty ? prev.detail : step.detail, stepKind: step.stepKind.isEmpty ? prev.stepKind : step.stepKind, stepBadge: step.stepBadge, stepInput: step.stepInput.isEmpty ? prev.stepInput : step.stepInput, stepOutput: step.stepOutput.isEmpty ? prev.stepOutput : step.stepOutput, stepAdded: max(prev.stepAdded, step.stepAdded), stepRemoved: max(prev.stepRemoved, step.stepRemoved), stepDiff: step.stepDiff.isEmpty ? prev.stepDiff : step.stepDiff, originTask: step.originTask, truncated: step.truncated, at: max(prev.at, step.at))
                    out[at] = step
                    continue
                }
                calls[key] = out.count
            }
            out.append(step)
        }
        return out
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
    var allTasks: [TaskItem] { cachedAllTasks }
    var sessions: [BoardSession] { BoardSession.grouped(allTasks) }
    var task: TaskItem? { selectedChat.flatMap { id in localSessions[id]?.task ?? tasks.first { $0.id == id } ?? (loadedTask?.id == id ? loadedTask : nil) ?? olderDoneTask(id: id) } }
    var inFolder: Bool { page == .chat && runTarget == "local" }
    var folderTitle: String { (activeCwd as NSString).lastPathComponent }
    var tccNotice: Bool { (tccStale || tccMissing) && !tccDismissed }
    func sourceLabel(_ id: Int) -> String {
        if let local { return providers.first { $0.id == local.provider }?.label ?? local.provider.capitalized }
        return (id > 0 ? tasks.first { $0.id == id } : task)?.sourceLabel ?? "Hive"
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
    // Group subfolder rules cleanly under their top-level repo folder pill (e.g. ~/projects/app -> ~/projects).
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
