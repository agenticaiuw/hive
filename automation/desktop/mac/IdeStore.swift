import Foundation
import SwiftUI
// MARK: - IdeStore
@MainActor
final class IdeStore: ObservableObject {
    static let shared = IdeStore()
    nonisolated static let pending: Set<String> = ["open", "queued", "idle", "waiting_on"]
    nonisolated static let active: Set<String> = ["working", "open", "queued", "idle", "waiting_on"]
    nonisolated static let hidden: Set<String> = ["orchestrator input", "session configuration", "model input", "tool result", "monitor", "context"]
    @Published var searching = false
    @Published var macUpdateAvailable = false; @Published var macUpdateStaged = false; @Published var macUpdateNeedsRestart = false; @Published var macUpdateInstalling = false
    @Published var macUpdateDetail = ""; var applyingUpdateRestart = false
    var powerObserversInstalled = false
    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var loadedTask: TaskItem? = nil
    @Published var alwaysOnAgents: [AlwaysOnAgent] = []
    @Published var specialists: [SpecialistItem] = []
    @Published var nodes: [NodeItem] = []
    @Published var now: Int64 = 0
    @Published var planning = false
    @Published var planningFolders: Set<String> = []
    @Published var rules: [RuleItem] = []
    @Published var facts: [Fact] = []
    @Published var credentials: [SavedCredential] = []
    @Published var macPasswordSaved = false
    @Published var objects: [ObjectItem] = []
    @Published var reconnecting = false
    @Published private var remoteSubagents: [SubagentItem] = []
    func children(of parent: TaskItem) -> [TaskItem] {
        let ids = Set(tasks.lazy.filter { $0.groupKey == parent.groupKey }.map(\.id))
        return tasks.filter { $0.status != "dropped" && ids.contains($0.parentTaskId) }
    }
    var subagents: [SubagentItem] {
        guard let task else { return SubagentItem.sorted(remoteSubagents) }
        // Local transcripts skip the server chat response. The board still has the child tasks.
        let known = Set(remoteSubagents.map(\.taskId))
        return SubagentItem.sorted(remoteSubagents + children(of: task).filter { !known.contains($0.id) }.map {
            SubagentItem(["id":"task:\($0.id)", "kind":"child_task", "task_id":$0.id, "name":$0.title,
                          "status":$0.status, "prompt":$0.quote, "summary":$0.homeDetail, "updated":$0.updated, "model":$0.agentModel])
        })
    }
    @Published var inspectedSubagent: SubagentItem? = nil
    var inspectedSubagentParentTaskId: Int = 0
    @Published var subagentLog: [ChatEntry] = []
    @Published var loadingSubagent = false
    @Published var taskOutcomes: [Int: TaskOutcomeDetail] = [:]
    @Published var lastOpenedTaskBySession: [String: Int] = [:]; @Published var activeOutcomeTaskId: Int? = nil
    @Published var selectedClarifyOption: ClarifyOption? = nil; @Published var answeredClarifyKey: String? = nil
    var optimisticReadAt: [Int: (ts: Int64, at: Int64)] = [:], optimisticUnreadAt: [Int: Int64] = [:]
    @Published var loadingTaskOutcomes: Set<Int> = []
    @Published var coachTab: SessionTab = .workspace
    @Published var coachSeenReplyAt: Int64 = 0
    var hasUnreadCoachReply: Bool { !lifePlanner.lastReply.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && lifePlanner.lastAt > coachSeenReplyAt }
    func markCoachReplySeen() { guard lifePlanner.lastAt > coachSeenReplyAt else { return }; coachSeenReplyAt = lifePlanner.lastAt; defaults.set(coachSeenReplyAt, forKey: "coach.seenReplyAt") }
    @Published var coachComposerFocusToken = 0
    @Published var coachPendingQuote: (id: Int, text: String)? = nil
    @Published var taskOutcomeErrors: Set<Int> = []
    @Published var pendingRetire: (id: Int, title: String)? = nil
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
    @Published var viewingOrchestrator = false
    @Published var lifeViewRev: Int64 = 0
    @Published var showIndexLife = false
    var uiDrafts: [String: String] = [:]
    var uiDraftTimestamps: [String: Int64] = [:]
    var dirtyDraftKeys: Set<String> = []
    var pendingViewState: [String: [String: Any]] = [:]
    var pendingViewStateSeq: [String: Int] = [:]
    private var flushingViewState = Set<String>()
    @Published var draftFiles: [String: [URL]] = [:]
    var draftSaveTasks: [String: Task<Void, Never>] = [:]
    var suppressingDraftSave = false
    private var stateEtag = ""
    private var lastNowPublish: Date = .distantPast
    var lifeViewTab = "goals", coachSection = "coach"
    func openCoach(_ section: String = "coach") {
        lifeViewTab = "plan"; coachSection = section; coachTab = .workspace; lifeViewRev += 1; show(.coach); loadActiveDraft()
    }
    var kbViewTab = "people"
    @Published var settingsOverlay: SettingsOverlay? = nil
    @Published var showAlwaysOnInspector = false
    @Published var alwaysOnFocus = ""
    @Published var expandSavedLogins = false
    @Published var settingsTab = "general"
    @Published var idea = ""
    var lastCalendarSync: Date = .distantPast
    @Published var apps: [AppItem] = []
    @Published var market: [AppItem]? = nil
    @Published var harnesses: [HarnessItem] = []
    @Published var approvals: [ApprovalItem] = [] { didSet { if approvals != oldValue { ApprovalHUD.shared.update(approvals) } } }
    @Published var coachPrompt: CoachNextPrompt? { didSet { if coachPrompt != oldValue { CoachNextHUD.shared.update(coachPrompt) } } }
    @Published var approvalPolicies: [ApprovalPolicyItem] = []
    @Published var buildNote = ""
    @Published var buildChanges: [String] = []
    var attachedPath = ""
    var transferredWorkspaces: [String: String] = [:]
    @Published var localSessions: [Int: LocalSession] = [:]
    var local: LocalSession? { selectedChat.flatMap { localSessions[$0] } }
    nonisolated static func isVmConnected(nodeServer: String, statusServer: String, serverOnline: Bool, nodes: [NodeItem], now: Int64) -> Bool {
        guard serverOnline else { return false }
        if nodeServer.hasPrefix("https://") || statusServer.hasPrefix("https://") { return true }
        return nodes.contains { $0.kind == "vm" && (now - $0.seen) < 90_000 }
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
    @Published var input = "" {
        didSet {
            guard !suppressingDraftSave, input != oldValue else { return }
            saveDraft(activeDraftKey, input)
        }
    }
    func draftKey(for taskId: Int) -> String {
        if let t = allTasks.first(where: { $0.id == taskId }) ?? (loadedTask?.id == taskId ? loadedTask : nil) {
            if t.agentRole == "external" && !t.agentName.isEmpty { return String("session:x:\(t.agentName)".prefix(96)) }
            if t.agentId > 0 { return "session:a:\(t.agentId)" }
        }
        return "chat:\(taskId)"
    }
    var activeDraftKey: String {
        if page == .coach { return "coach:main" }
        if let id = selectedChat { return draftKey(for: id) }
        if !attachedPath.isEmpty { return "folder:\(attachedPath)" }
        return "chat:new"
    }
    func draft(for key: String) -> String { uiDrafts[key] ?? "" }
    func files(for key: String) -> [URL] { draftFiles[key] ?? [] }
    private func persistDraftFiles() {
        let encoded = draftFiles.mapValues { $0.map(\.path) }.filter { !$0.value.isEmpty }
        defaults.set(encoded, forKey: "hive.ui_draft_files")
    }
    func setDraftFiles(_ urls: [URL], forKey key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        if urls.isEmpty { draftFiles.removeValue(forKey: k) } else { draftFiles[k] = urls }
        persistDraftFiles()
    }
    func addDraftFile(_ url: URL, forKey key: String? = nil) {
        let k = key ?? activeDraftKey; var list = draftFiles[k] ?? []
        if !list.contains(url) { list.append(url); setDraftFiles(list, forKey: k) }
    }
    func removeDraftFile(_ url: URL, forKey key: String? = nil) {
        let k = key ?? activeDraftKey; guard var list = draftFiles[k] else { return }
        list.removeAll { $0 == url }; setDraftFiles(list, forKey: k)
    }
    func restoreFailedFiles(_ batch: [URL], forKey key: String) {
        guard !batch.isEmpty else { return }
        var cur = draftFiles[key] ?? []; cur.insert(contentsOf: batch.filter { !cur.contains($0) }, at: 0); setDraftFiles(cur, forKey: key)
    }
    func filesBinding(for key: String) -> Binding<[URL]> {
        Binding(get: { self.draftFiles[key] ?? [] }, set: { self.setDraftFiles($0, forKey: key) })
    }
    var appVersionLabel: String {
        let v = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? ""
        let b = (Bundle.main.infoDictionary?["CFBundleVersion"] as? String) ?? ""
        if !v.isEmpty && !b.isEmpty && v != b { return "v\(v) (\(b))" }
        return !v.isEmpty ? "v\(v)" : (!b.isEmpty ? "build \(b)" : "local")
    }
    func loadActiveDraft() {
        suppressingDraftSave = true
        input = draft(for: activeDraftKey)
        suppressingDraftSave = false
    }
    func clearDraftNow(_ key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        let ts = Int64(Date().timeIntervalSince1970 * 1000)
        draftSaveTasks[k]?.cancel()
        draftSaveTasks.removeValue(forKey: k)
        uiDrafts.removeValue(forKey: k)
        uiDraftTimestamps[k] = ts
        defaults.set(uiDrafts, forKey: "hive.ui_drafts")
        defaults.set(uiDraftTimestamps, forKey: "hive.ui_drafts_ts")
        dirtyDraftKeys.insert(k)
        defaults.set(Array(dirtyDraftKeys), forKey: "hive.dirty_draft_keys")
        guard syncSelection else { return }
        Task {
            if await api("POST", "/api/drafts", body: ["key": k, "text": "", "client_ts": ts], idempotent: true) != nil {
                if (uiDraftTimestamps[k] ?? 0) <= ts {
                    dirtyDraftKeys.remove(k)
                    defaults.set(Array(dirtyDraftKeys), forKey: "hive.dirty_draft_keys")
                }
            }
        }
    }
    func restoreFailedDraft(_ raw: String, forKey key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty, !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        if activeDraftKey == k {
            input = Composer.mergeRestoredDraft(raw, current: input)
        } else {
            saveDraft(k, Composer.mergeRestoredDraft(raw, current: uiDrafts[k] ?? ""))
        }
    }
    private var draftDefaultsPersistWork: DispatchWorkItem?
    private func scheduleDraftDefaultsPersist() {
        draftDefaultsPersistWork?.cancel()
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.defaults.set(self.uiDrafts, forKey: "hive.ui_drafts")
            self.defaults.set(self.uiDraftTimestamps, forKey: "hive.ui_drafts_ts")
            self.defaults.set(Array(self.dirtyDraftKeys), forKey: "hive.dirty_draft_keys")
        }
        draftDefaultsPersistWork = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: w)
    }
    func saveDraft(_ key: String, _ text: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearDraftNow(k); return }
        let ts = Int64(Date().timeIntervalSince1970 * 1000)
        uiDrafts[k] = text; uiDraftTimestamps[k] = ts
        guard syncSelection else { scheduleDraftDefaultsPersist(); return }
        // Keep local-only inline attachment tokens (images/files/folders/elements) in local UserDefaults without leaking raw PUA paths to Web drafts.
        let hasLocalInline = text.contains(ChatTextView.imgStart) || text.contains(ChatTextView.fileStart) || text.contains(ChatTextView.folderStart) || text.contains(ChatTextView.elemStart) || text.contains(ChatTextView.followUpStart)
        guard !hasLocalInline else { scheduleDraftDefaultsPersist(); return }
        dirtyDraftKeys.insert(k)
        scheduleDraftDefaultsPersist()
        draftSaveTasks[k]?.cancel()
        draftSaveTasks[k] = Task {
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled else { return }
            if await api("POST", "/api/drafts", body: ["key": k, "text": text, "client_ts": ts], idempotent: true) != nil {
                if (uiDraftTimestamps[k] ?? 0) <= ts { dirtyDraftKeys.remove(k); scheduleDraftDefaultsPersist() }
            }
        }
    }
    static func deepMergeJSON(_ base: [String: Any], with patch: [String: Any]) -> [String: Any] {
        var out = base
        for (k, v) in patch {
            if let pd = v as? [String: Any], let bd = out[k] as? [String: Any] {
                out[k] = deepMergeJSON(bd, with: pd)
            } else {
                out[k] = v
            }
        }
        return out
    }
    private func persistPendingViewState() {
        var raw: [String: String] = [:]
        for (k, obj) in pendingViewState {
            if let s = safeJSONString(obj) { raw[k] = s }
        }
        defaults.set(raw, forKey: "hive.pending_view_state")
    }
    func queuePendingViewState(taskId: Int, patch: [String: Any]) {
        guard taskId > 0, !patch.isEmpty else { return }
        let k = "\(taskId)"
        pendingViewState[k] = Self.deepMergeJSON(pendingViewState[k] ?? [:], with: patch)
        pendingViewStateSeq[k, default: 0] += 1
        persistPendingViewState()
    }
    func flushPendingViewState(taskId: Int? = nil) async {
        let keys: [String] = taskId.map { ["\($0)"] } ?? Array(pendingViewState.keys)
        for k in keys {
            guard let tid = Int(k), tid > 0, let payload = pendingViewState[k], !payload.isEmpty else { continue }
            guard !flushingViewState.contains(k) else { continue }
            let seq = pendingViewStateSeq[k] ?? 0
            flushingViewState.insert(k)
            let ok = await api("POST", "/api/tasks/\(tid)/state", body: payload, idempotent: true) != nil
            flushingViewState.remove(k)
            if ok {
                if (pendingViewStateSeq[k] ?? 0) == seq {
                    pendingViewState.removeValue(forKey: k)
                    persistPendingViewState()
                } else {
                    await flushPendingViewState(taskId: tid)
                }
            }
        }
    }
    func flushDirtyDrafts() async {
        guard syncSelection, !dirtyDraftKeys.isEmpty else { return }
        for k in Array(dirtyDraftKeys) {
            let txt = uiDrafts[k] ?? ""
            let hasLocalInline = txt.contains(ChatTextView.imgStart) || txt.contains(ChatTextView.fileStart) || txt.contains(ChatTextView.folderStart) || txt.contains(ChatTextView.elemStart) || txt.contains(ChatTextView.followUpStart)
            if hasLocalInline { dirtyDraftKeys.remove(k); continue }
            let ts = uiDraftTimestamps[k] ?? Int64(Date().timeIntervalSince1970 * 1000)
            if await api("POST", "/api/drafts", body: ["key": k, "text": txt, "client_ts": ts], idempotent: true) != nil {
                if (uiDraftTimestamps[k] ?? 0) <= ts { dirtyDraftKeys.remove(k) }
            }
        }
        defaults.set(Array(dirtyDraftKeys), forKey: "hive.dirty_draft_keys")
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
    @Published var auditPlan: CodebaseAuditPlan? = nil
    @Published var loadingAuditPlan = false
    @Published var knowledgeHealth: KnowledgeHealth? = nil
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
    private var rawLocalRows: [[String: Any]] = []
    private var serverOverlayRows: [[String: Any]] = []
    private var serverOverlayAfter: Int = 0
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
        guard syncSelection, let value = safeJSONString(selection) else { return }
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
        self.coachSeenReplyAt = (defaults.object(forKey: "coach.seenReplyAt") as? NSNumber)?.int64Value ?? 0
        self.loginPath = "\(NSHomeDirectory())/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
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
        suppressingDraftSave = true; input = uiDrafts[activeDraftKey] ?? ""; suppressingDraftSave = false
        guard startPolling else { return }
        refreshMacUpdateAvailability()
        installPowerObservers()
        Task {
            if let resp = await api("GET", "/api/drafts?with_ts=1") as? [String: Any],
               let remote = resp["drafts"] as? [String: String] {
                let rTs = (resp["ts"] as? [String: NSNumber])?.mapValues(\.int64Value) ?? [:]
                let rCleared = (resp["cleared"] as? [String: NSNumber])?.mapValues(\.int64Value) ?? [:]
                for (k, clearedAt) in rCleared where clearedAt > (uiDraftTimestamps[k] ?? 0) {
                    uiDrafts.removeValue(forKey: k)
                    uiDraftTimestamps[k] = clearedAt
                    if activeDraftKey == k && !input.isEmpty { loadActiveDraft() }
                }
                for (k, v) in remote where (uiDrafts[k] ?? "").isEmpty && !v.isEmpty {
                    let localTs = uiDraftTimestamps[k] ?? 0
                    let remoteTs = rTs[k] ?? 0
                    if localTs == 0 || remoteTs > localTs {
                        uiDrafts[k] = v
                        if remoteTs > 0 { uiDraftTimestamps[k] = remoteTs }
                    }
                }
                defaults.set(uiDrafts, forKey: "hive.ui_drafts")
                defaults.set(uiDraftTimestamps, forKey: "hive.ui_drafts_ts")
                if input.isEmpty, let restored = uiDrafts[activeDraftKey], !restored.isEmpty {
                    loadActiveDraft()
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
        return req
    }

    private static let apiSession: URLSession = {
        let cfg = URLSessionConfiguration.default
        cfg.httpMaximumConnectionsPerHost = 12
        cfg.waitsForConnectivity = false
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: cfg)
    }()

    func apiData(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15, idempotent: Bool = false, silent: Bool = false) async -> Data? {
        guard var req = request(method, path, timeout: timeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; return nil }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = safeJSONData(body) }
        var data: Data?, resp: URLResponse?
        let delays: [UInt64] = timeout <= 10 ? [350_000_000] : [350_000_000, 1_000_000_000]
        for attempt in 0...delays.count {
            do {
                let pair = try await Self.apiSession.data(for: req)
                data = pair.0; resp = pair.1
                break
            } catch {
                let code = (error as NSError).code
                let canRetry = attempt < delays.count && (
                    code == NSURLErrorCannotConnectToHost
                    || ((method == "GET" || idempotent) && [NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost].contains(code))
                )
                if canRetry {
                    try? await Task.sleep(nanoseconds: delays[attempt])
                    continue
                }
                lastFailure = error.localizedDescription
                return nil
            }
        }
        guard let data, let resp else { return nil }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
        if code == 200 { return data }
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
        guard !pollingState else { return }
        pollingState = true
        Task {
            defer { pollingState = false }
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
            let state: [String: Any]? = (cond.status == 200 ? cond.data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } : nil)
            let applyRules: ([[String: Any]]) -> Void = { [self] rs in
                let next = rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map(RuleItem.parse)
                if next != rules { rules = next }
            }
            if let v = state {
                if let rs = v["rules"] as? [[String: Any]] { applyRules(rs) }
                if let ps = v["projects"] as? [[String: Any]] {
                    let next = ps.map { ProjectItem(slug: $0["slug"] as? String ?? "", title: ($0["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? ($0["slug"] as? String ?? ""), path: $0["path"] as? String ?? "", leadAgentId: ($0["lead_agent_id"] as? NSNumber)?.intValue ?? 0, leadTaskId: ($0["lead_task_id"] as? NSNumber)?.intValue ?? 0) }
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
                    var next = ts.map { r in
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
                        var depIds: [Int] = []
                        if let rawDep = r["depends_on_json"] as? String, let dData = rawDep.data(using: .utf8),
                           let arr = try? JSONSerialization.jsonObject(with: dData) as? [Any] {
                            for el in arr { if let n = (el as? NSNumber)?.intValue, n > 0, !depIds.contains(n) { depIds.append(n) } }
                        }
                        if let d0 = (r["depends_on"] as? NSNumber)?.intValue, d0 > 0, !depIds.contains(d0) { depIds.insert(d0, at: 0) }
                        let cl = ClarifyPrompt.parse(r["clarify"])
                        return TaskItem(
                            id: tid, title: r["title"] as? String ?? "",
                            status: r["status"] as? String ?? "", project: r["project"] as? String ?? "",
                            need: summary("need"), updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                            sessionTitle: r["session_title"] as? String ?? "",
                            why: summary("why"), quote: summary("quote"), outcome: summary("outcome"),
                            progress: summary("progress"), lastLog: ["tool-item", "command"].contains(r["last_log_who"] as? String ?? "") ? "" : summary("last_log"),
                            lastLogWho: r["last_log_who"] as? String ?? "", mode: r["mode"] as? String ?? "", device: r["device"] as? String ?? "",
                            sourceNode: r["source_node"] as? String ?? "", origin: r["origin"] as? String ?? "",
                            hasView: ((r["has_custom_view"] ?? r["has_view"]) as? NSNumber)?.boolValue ?? false,
                            workspaceDecision: r["workspace_decision"] as? Bool ?? false,
                            question: cl?.question ?? "",
                            viewRev: (r["view_rev"] as? NSNumber)?.int64Value ?? 0,
                            parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                            handoffFrom: r["handoff_from"] as? String ?? "",
                            agentId: aid, agentRole: r["agent_role"] as? String ?? "",
                            agentKind: r["agent_kind"] as? String ?? "", agentName: r["agent_name"] as? String ?? "",
                            provider: (r["provider"] as? String) ?? "",
                            agentModel: (r["agent_model"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.model ?? ""),
                            agentEffort: (r["agent_effort"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.effort ?? ""),
                            toolCalls: (r["tool_calls"] as? NSNumber)?.intValue ?? 0, toolErrors: (r["tool_errors"] as? NSNumber)?.intValue ?? 0, tokens: tok,
                            checksPassed: (r["checks_passed"] as? NSNumber)?.intValue ?? 0, checksFailed: (r["checks_failed"] as? NSNumber)?.intValue ?? 0,
                            diffStat: (r["diff_stat"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                            contextInjectTrigger: ci["trigger"] as? String ?? "", contextInjectNote: ci["note"] as? String ?? "",
                            contextInjectRules: ciRules, contextInjectCount: (ci["count"] as? NSNumber)?.intValue ?? 0,
                            clarifyOptions: cl?.options ?? [], clarifyTaskId: cl?.taskId ?? 0,
                            needsIsError: r["needs_is_error"] as? Bool,
                            hasPendingApproval: (r["has_pending_approval"] as? Bool) ?? ((r["has_pending_approval"] as? NSNumber)?.intValue == 1),
                            isSystemService: (r["is_system_service"] as? Bool) ?? false,
                            reviewedAt: (r["reviewed_at"] as? NSNumber)?.int64Value ?? 0,
                            checkedAt: (r["checked_at"] as? NSNumber)?.int64Value ?? 0,
                            checkedLogId: (r["checked_log_id"] as? NSNumber)?.intValue ?? 0,
                            unreadUpdates: (r["unread_updates"] as? NSNumber)?.intValue ?? 0,
                            pendingInboxCount: (r["pending_inbox_count"] as? NSNumber)?.intValue ?? 0,
                            pinned: ((r["pinned"] as? NSNumber)?.intValue ?? 0) != 0 || (r["pinned"] as? Bool) == true,
                            outcomeComplete: (r["outcome_complete"] as? Bool) == true,
                            hasOutcomeHtml: ((r["has_outcome_html"] as? NSNumber)?.intValue ?? 0) != 0 || (r["has_outcome_html"] as? Bool) == true,
                            hasOutcomeDiff: ((r["has_outcome_diff"] as? NSNumber)?.intValue ?? 0) != 0 || (r["has_outcome_diff"] as? Bool) == true,
                            dependsOn: depIds,
                            followsUpId: (r["follows_up_id"] as? NSNumber)?.intValue ?? 0,
                            threadRootId: (r["thread_root_id"] as? NSNumber)?.intValue ?? 0,
                            estimatedMins: (r["estimated_mins"] as? NSNumber)?.intValue ?? 0,
                            startedAt: (r["started_at"] as? NSNumber)?.int64Value ?? 0,
                            completedAt: (r["completed_at"] as? NSNumber)?.int64Value ?? 0,
                            assignee: (r["assignee"] as? String ?? "agent").lowercased(),
                            dueAt: (r["due_at"] as? NSNumber)?.int64Value ?? 0,
                            activeMins: (r["active_mins"] as? NSNumber)?.doubleValue ?? 0,
                            humanWaitMins: (r["human_wait_mins"] as? NSNumber)?.doubleValue ?? 0,
                            timingPaused: (r["timing_paused"] as? Bool) ?? ((r["timing_paused"] as? NSNumber)?.intValue == 1),
                            clarifyId: cl?.id ?? 0, clarifyFields: cl?.fields ?? [], clarifySubmitLabel: cl?.submitLabel ?? ""
                        )
                    }
                    if next.contains(where: { $0.codexThreadID != nil }) {
                        let names = Self.codexTitles()
                        for i in next.indices { next[i].applyChatName(from: names) }
                    }
                    applyOptimisticReadState(to: &next); if next != tasks { tasks = next }
                    MacControlIndicator.shared.refreshDialogue()
                }
                if let rows = v["approvals"] as? [[String: Any]] {
                    let text = { (r: [String: Any], k: String) -> String in r[k] as? String ?? "" }
                    let flag = { (r: [String: Any], k: String) -> Bool in (r[k] as? Bool) ?? ((r[k] as? NSNumber)?.intValue == 1) }
                    let next = rows.map { r in
                        let canAlways = (r["can_always_allow"] as? Bool) ?? (r["can_always_allow"] as? NSNumber).map { $0.intValue != 0 }
                        return ApprovalItem(id: text(r, "id"), taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0, tool: text(r, "tool"), action: text(r, "action"),
                                            summary: text(r, "summary"), targetApp: text(r, "target_app"), targetUrl: text(r, "target_url"), status: text(r, "status"),
                                            taskTitle: text(r, "task_title"), detail: r["detail"] as? String, previewHtml: text(r, "preview_html"), canAlwaysAllow: canAlways,
                                            directExec: flag(r, "direct_exec"), directExecSilent: flag(r, "direct_exec_silent"))
                    }.filter { $0.status == "pending" }
                    if next != approvals { approvals = next }
                }
                if let rows = v["approval_policies"] as? [[String: Any]] {
                    let next = rows.map(ApprovalPolicyItem.init)
                    if next != approvalPolicies { approvalPolicies = next }
                }
                if let am = v["autonomy_mode"] as? String, !am.isEmpty, am != autonomyMode {
                    autonomyMode = am
                }
                if let rows = v["objects"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init)
                    if next != objects { objects = next }
                }
                if let lp = v["life_planner"] as? [String: Any] {
                    let next = LifePlannerState(lp)
                    if next != lifePlanner {
                        let refreshPlan = lifeViewTab == "plan" && !next.running && (next.generatedAt != lifePlanner.generatedAt || next.running != lifePlanner.running || next.lastAt != lifePlanner.lastAt || next.lastReply != lifePlanner.lastReply)
                        lifePlanner = next
                        if page == .coach && coachTab == .activity { markCoachReplySeen() }
                        if refreshPlan { lifeViewRev += 1 }
                    }
                }
                let nextPrompt = CoachNextPrompt(v["coach_prompt"] as? [String: Any])
                if nextPrompt != coachPrompt { coachPrompt = nextPrompt }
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
                if let sp = v["specialists"] as? [[String: Any]] {
                    let next = sp.map(SpecialistItem.init).filter { !$0.title.isEmpty }
                    if next != specialists { specialists = next }
                }
                let nextPlanning = (v["planning"] as? Bool) ?? false
                if nextPlanning != planning { planning = nextPlanning }
                let nextPlanningFolders = Set((v["planning_folders"] as? [String]) ?? [])
                if nextPlanningFolders != planningFolders { planningFolders = nextPlanningFolders }
                let nextNow = (v["now"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000)
                if abs(nextNow - now) >= 30_000 || now == 0 {
                    now = nextNow
                    lastNowPublish = Date()
                }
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
        if (stateFailures < 4) != serverOnline { serverOnline = stateFailures < 4 }
        if ok && (!pendingViewState.isEmpty || !dirtyDraftKeys.isEmpty) {
            Task {
                await flushPendingViewState()
                await flushDirtyDrafts()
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
        for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text, at: Int64(Date().timeIntervalSince1970 * 1000), delivery: p.sent ? "queued" : "sending")) }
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

    func recordOptimisticUnread(_ taskId: Int, nowMs: Int64? = nil) {
        guard taskId > 0 else { return }
        optimisticReadAt.removeValue(forKey: taskId); optimisticUnreadAt[taskId] = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        if let idx = tasks.firstIndex(where: { $0.id == taskId }) { tasks[idx].reviewedAt = 0 }
    }
    func markPanelTaskReadImmediately(_ taskId: Int, persist: Bool = true, nowMs: Int64? = nil) {
        guard taskId > 0, let idx = tasks.firstIndex(where: { $0.id == taskId }), Self.isPanelTaskUnread(tasks[idx]) else { return }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000), srvBase = max(tasks[idx].updated, now), ts = srvBase > 0 ? srvBase : max(wall, 1)
        tasks[idx].reviewedAt = ts; tasks[idx].checkedAt = max(tasks[idx].checkedAt, ts); tasks[idx].unreadUpdates = 0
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
        guard !optimisticReadAt.isEmpty || !optimisticUnreadAt.isEmpty else { return }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000), ids = Set(next.map(\.id))
        optimisticReadAt = optimisticReadAt.filter { ids.contains($0.key) && (wall - $0.value.at) < 30_000 }
        optimisticUnreadAt = optimisticUnreadAt.filter { ids.contains($0.key) && (wall - $0.value) < 30_000 }
        for i in next.indices {
            let tid = next[i].id
            if let rec = optimisticReadAt[tid] {
                if (next[i].reviewedAt > 0 && next[i].reviewedAt >= next[i].updated) || next[i].updated > rec.ts { optimisticReadAt.removeValue(forKey: tid) }
                else { next[i].reviewedAt = max(next[i].reviewedAt, rec.ts); next[i].checkedAt = max(next[i].checkedAt, rec.ts); next[i].unreadUpdates = 0 }
            } else if optimisticUnreadAt[tid] != nil {
                if next[i].reviewedAt == 0 { optimisticUnreadAt.removeValue(forKey: tid) } else { next[i].reviewedAt = 0 }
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

    func refreshChat() {
        let target = selectedChat, folder = chatFolder, folderQuery = chatFolderQuery
        if direct || local != nil { return }
        if let busy = pollingChat, busy == target { return }
        pollingChat = .some(target)
        let isInitial = !rawActive || rawTarget != target || rawRows.isEmpty
        if isInitial { loadingChat = true; chatError = "" }
        let after = (rawActive && rawTarget == target) ? (rawRows.last?["id"] as? Int ?? 0) : 0
        let localAfter = (rawLocalActive && rawTarget == target) ? (rawLocalRows.last?["id"] as? Int ?? 0) : 0
        let overlayAfter = (rawTarget == target) ? serverOverlayAfter : 0
        let agentName = target.flatMap { id in tasks.first { $0.id == id }?.agentName } ?? ""
        let needLocal = sessionTab == .activity || (task?.showsRepliesInWorkspace ?? false)
        let tryLocal = target != nil && needLocal && (localAfter == 0 || rawLocalActive)
            && ["antigravity:", "claude:", "codex:"].contains(where: { agentName.hasPrefix($0) })
        let prevOffset = (rawLocalActive && rawTarget == target) ? rawLocalOffset : 0
        Task {
            defer {
                if let busy = pollingChat, busy == target { pollingChat = nil }
                if selectedChat == target { loadingChat = false }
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
                        hasView: ((r["has_custom_view"] ?? r["has_view"]) as? NSNumber)?.boolValue ?? false,
                        parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                        handoffFrom: r["handoff_from"] as? String ?? "",
                        agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0, agentRole: r["agent_role"] as? String ?? "", agentKind: r["agent_kind"] as? String ?? "",
                        agentName: r["agent_name"] as? String ?? "", provider: r["provider"] as? String ?? "", agentModel: r["agent_model"] as? String ?? "", agentEffort: r["agent_effort"] as? String ?? ""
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
            if let tid = target, selectedChat == tid, inspectedSubagent != nil { refreshInspectedSubagent() }
            guard selectedChat == target && chatFolder == folder && !direct else { return }
            if let rows = got {
                chatError = ""
                if usedLocal {
                    rawLocalActive = true; rawLocalOffset = nextOffset
                    if !rawActive || rawTarget != target || localAfter == 0 || resetLocal { rawLocalRows = rows }
                    else if !rows.isEmpty { let seen = Set(rawLocalRows.compactMap { $0["id"] as? Int }); rawLocalRows.append(contentsOf: rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }) }
                    if rawLocalRows.count > 120 { rawLocalRows = Array(rawLocalRows.suffix(120)) }
                    if rawTarget != target || overlayAfter == 0 { serverOverlayRows = overlayDelta }
                    else if !overlayDelta.isEmpty { let seen = Set(serverOverlayRows.compactMap { $0["id"] as? Int }); serverOverlayRows.append(contentsOf: overlayDelta.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true }) }
                    if let ds = serverDeliveryState { Self.reconcileLogDelivery(&serverOverlayRows, deliveryState: ds) }
                    if let maxSid = serverOverlayRows.compactMap({ $0["id"] as? Int }).max() { serverOverlayAfter = max(serverOverlayAfter, maxSid) }
                    let lSnap = rawLocalRows, sSnap = serverOverlayRows
                    let merged = await Task.detached(priority: .userInitiated) { ChatEntry.mergeLocalAndServerLogs(local: lSnap, server: sSnap) }.value
                    guard selectedChat == target && chatFolder == folder && !direct else { return }
                    rawRows = merged; rawTarget = target; rawActive = true; hasOlder = false
                } else if !rawActive || rawTarget != target || after == 0 || wantAround > 0 {
                    rawRows = rows; rawTarget = target; rawActive = true
                    hasOlder = serverHasOlder ?? (target == nil && rows.count >= 80)
                } else if !rows.isEmpty {
                    let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                    rawRows.append(contentsOf: rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true })
                }
                if !usedLocal, let ds = serverDeliveryState { Self.reconcileLogDelivery(&rawRows, deliveryState: ds) }
                if let tid = target, wantAround == 0 { cacheLog(tid, rawRows, hasOlder: hasOlder) }
                pendingMessages.removeAll { $0.sent && $0.target == target && $0.folder == folder }
                let rowsSnap = rawRows, inTask = target != nil
                let built = await Task.detached(priority: .userInitiated) { Self.entries(rowsSnap, inTask: inTask) }.value
                guard selectedChat == target && chatFolder == folder && !direct else { return }
                var next = built
                let pending = pendingMessages.filter { $0.target == target && $0.folder == folder }
                for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text, at: Int64(Date().timeIntervalSince1970 * 1000), delivery: p.sent ? "queued" : "sending")) }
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
    func stageThoughtToCoach(_ t: TaskItem) {
        let raw = t.quote.trimmingCharacters(in: .whitespacesAndNewlines)
        let text = raw.isEmpty ? t.displayTitle : raw
        Task {
            let r = await api("POST", "/api/life/action", body: ["kind": "stage_thought", "task_id": t.id, "title": t.displayTitle, "text": text]) as? [String: Any]
            if r?["ok"] as? Bool == true { flash("Sent to Life Coach for scheduling") }
            else { flash((r?["error"] as? String) ?? "Couldn’t send to Life Coach") }
            refreshState()
        }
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
            var text = raw.replacingOccurrences(of: "<!--[\\s\\S]*?-->", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            if who == "agent" { text = stripTrailingEndTurn(text) }
            if hidden.contains(who) || text.isEmpty { continue }
            if ["progress", "agent", "done", "needs you"].contains(who) && text.hasPrefix("{") && summary(text).isEmpty { continue }
            if who == "agent", let prev = out.last, prev.who == "agent", prev.text == text { continue }
            // These worker summaries repeat the detailed done/needs message in the task chat.
            // Older summaries may also contain the entire task brief as their title.
            if inTask && who == "worker" && text.range(of: "^Task #\\d+ \\([\\s\\S]*\\) (?:needs owner|done):", options: .regularExpression) != nil { continue }
            let rowId = (row["id"] as? Int) ?? (out.count + 1)
            if who == "image" {
                let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
                if let url = v["url"] as? String, !url.isEmpty {
                    out.append(ChatEntry(id: rowId, who: "image", text: url, originTask: row["task_id"] as? Int ?? 0))
                    continue
                }
            }
            guard ["tool-item", "tool", "gate", "image", "command", "subagent", "files"].contains(who) else {
                var e = ChatEntry(id: rowId, who: who, text: text, originTask: row["task_id"] as? Int ?? 0, truncated: row["truncated"] as? Bool ?? false, at: (row["at"] as? NSNumber)?.int64Value ?? 0, delivery: row["delivery"] as? String ?? "")
                if e.inputLabel != nil { e.text = raw }
                if !inTask, let tid = row["task_id"] as? Int, tid > 0 {
                    let title = row["task_title"] as? String ?? "", lead = "Task #\(tid) (\(title)) "
                    if e.text.hasPrefix(lead) { e.text = String(e.text.dropFirst(lead.count)) }
                    if e.text.hasPrefix("done: ") { e.text = String(e.text.dropFirst(6)); e.who = "done" }
                    e.task = tid; e.tag = title.isEmpty ? "Task #\(tid)" : title
                }
                out.append(e); continue
            }
            guard let parsed = ChatEntry.fromStepRow(id: rowId, who: who, text: text) else { continue }
            var step = parsed.entry
            if step.text.hasPrefix("{") && summary(step.text).isEmpty { continue }
            if let key = parsed.key {
                if let at = calls[key] {
                    let prevId = out[at].id
                    step = ChatEntry(id: prevId, who: step.who, text: step.text, task: step.task, tag: step.tag, detail: step.detail, stepKind: step.stepKind, stepBadge: step.stepBadge, stepInput: step.stepInput, stepOutput: step.stepOutput, stepAdded: step.stepAdded, stepRemoved: step.stepRemoved, originTask: step.originTask, truncated: step.truncated, at: step.at)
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
